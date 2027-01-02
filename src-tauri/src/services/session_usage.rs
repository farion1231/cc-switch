//! Claude Code 会话日志使用追踪
//!
//! 从 ~/.claude/projects/ 下的 JSONL 会话文件中提取 token 使用数据，
//! 实现无代理模式下的使用统计。
//!
//! ## 数据流
//! ```text
//! ~/.claude/projects/*/*.jsonl → 增量解析 → 去重 → 费用计算 → proxy_request_logs 表
//! ```

use crate::app_config::AppType;
use crate::config::get_claude_config_dir;
use crate::database::{lock_conn, Database};
use crate::error::AppError;
use crate::proxy::model_mapper::strip_one_m_suffix_for_upstream;
use crate::proxy::usage::calculator::{CostCalculator, ModelPricing};
use crate::proxy::usage::parser::TokenUsage;
use crate::services::usage_stats::{
    find_model_pricing, has_matching_proxy_usage_log, is_placeholder_pricing_model, DedupKey,
};
use rusqlite::OptionalExtension;
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::fs;
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::OnceLock;
use std::time::SystemTime;

/// 同步结果
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionSyncResult {
    pub imported: u32,
    pub skipped: u32,
    pub files_scanned: u32,
    pub suspected_duplicates: u32,
    pub deferred_files: u32,
    pub errors: Vec<String>,
}

impl SessionSyncResult {
    pub fn merge(&mut self, other: SessionSyncResult) {
        self.imported = self.imported.saturating_add(other.imported);
        self.skipped = self.skipped.saturating_add(other.skipped);
        self.files_scanned = self.files_scanned.saturating_add(other.files_scanned);
        self.suspected_duplicates = self
            .suspected_duplicates
            .saturating_add(other.suspected_duplicates);
        self.deferred_files = self.deferred_files.saturating_add(other.deferred_files);
        self.errors.extend(other.errors);
    }
}

pub fn session_sync_mutex() -> &'static tokio::sync::Mutex<()> {
    static LOCK: OnceLock<tokio::sync::Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| tokio::sync::Mutex::new(()))
}

/// 最近一次完整扫描（[`sync_all_unlocked`]，后台定时和手动同步都走它）完成的时间，
/// 毫秒时间戳；0 表示本次启动后还没扫过。只在内存里：启动时会立刻扫一轮。
static LAST_SYNC_COMPLETED_AT_MS: AtomicI64 = AtomicI64::new(0);

/// 记下一次扫描完成的时间；只会往后走（并发调用时不会被较早的时间覆盖）。
pub(crate) fn record_sync_completed(at_ms: i64) {
    LAST_SYNC_COMPLETED_AT_MS.fetch_max(at_ms, Ordering::Relaxed);
}

/// 最近一次完整扫描完成的时间（毫秒时间戳）；本次启动后还没扫过时为 `None`。
pub fn last_sync_completed_at() -> Option<i64> {
    let value = LAST_SYNC_COMPLETED_AT_MS.load(Ordering::Relaxed);
    (value > 0).then_some(value)
}

/// session_log_sync 表一行的内存快照。
///
/// 完整扫描在顶层用 [`load_sync_cursors`] 预取一次，各解析器借用同一快照，替代
/// 逐文件的单行查询（文件数随历史只增不减，逐文件查询意味着每轮上千次
/// 取锁）。`last_synced_at` 对 Pi 路径是编码后的 revision，其余路径是
/// 真实同步时间戳。
#[derive(Debug, Clone, Default)]
pub(crate) struct SyncCursor {
    pub last_modified: i64,
    pub last_line_offset: i64,
    pub last_byte_offset: Option<i64>,
    /// 游标边界前尾部字节的指纹（仅 Claude 路径写入），用于识别文件被
    /// 外部重写；NULL 表示无指纹可校验。
    pub last_tail_fingerprint: Option<i64>,
    /// Parser context or generation at the byte offset (DSH's unfinished steps and effort,
    /// Kimi's usage-parser and ZCode's effort-rule generations, Pi's reasoning checkpoint). Committed with the cursor.
    pub parser_state: Option<String>,
    /// Claude 从文件头到字节游标的模型线索。NULL 表示前缀未知，不能推断。
    pub model_hints: Option<String>,
    pub last_synced_at: i64,
    pub reasoning_effort_synced: bool,
}

pub(crate) type SyncCursors = HashMap<String, SyncCursor>;

/// 一次性预取 session_log_sync 全表游标。
///
/// 失败必须中止本轮同步，不能回退空表当新库处理：`rollup_and_prune` 会把
/// 30 天前的明细汇总后删除，request_id 去重只查明细表，对已剪条目失明——
/// 空表回退意味着全量重导，被剪的旧条目会在下次 rollup 时再次累加进汇总，
/// 永久放大统计。
pub(crate) fn load_sync_cursors(db: &Database) -> Result<SyncCursors, AppError> {
    let conn = lock_conn!(db.conn);
    let mut stmt = conn
        .prepare(
            "SELECT file_path, last_modified, last_line_offset, last_synced_at, last_byte_offset,
                    last_tail_fingerprint, parser_state, reasoning_effort_synced, model_hints
             FROM session_log_sync",
        )
        .map_err(|e| AppError::Database(format!("预取同步游标失败: {e}")))?;
    let rows = stmt.query_map([], |row| {
        Ok((
            row.get::<_, String>(0)?,
            SyncCursor {
                last_modified: row.get(1)?,
                last_line_offset: row.get(2)?,
                last_synced_at: row.get(3)?,
                last_byte_offset: row.get(4)?,
                last_tail_fingerprint: row.get(5)?,
                parser_state: row.get(6)?,
                reasoning_effort_synced: row.get(7)?,
                model_hints: row.get(8)?,
            },
        ))
    });
    rows.and_then(|rows| rows.collect::<Result<HashMap<_, _>, _>>())
        .map_err(|e| AppError::Database(format!("预取同步游标失败: {e}")))
}

fn merge_sync_step(
    aggregate: &mut SessionSyncResult,
    name: &str,
    step: Result<SessionSyncResult, AppError>,
) {
    match step {
        Ok(result) => aggregate.merge(result),
        Err(error) => aggregate.errors.push(format!("{name} 同步失败: {error}")),
    }
}

type SyncStepFn = fn(&Database, &SyncCursors) -> Result<SessionSyncResult, AppError>;
type SyncStep = (&'static str, SyncStepFn);

/// 调用方必须持有 [`session_sync_mutex`]。此函数是同步内核，供后台任务、
/// 手动同步和 Codex 重建共享，避免 tokio Mutex 重入。
pub fn sync_all_unlocked(db: &Database) -> SessionSyncResult {
    // 每一步读一个应用的会话日志；停用的应用不读，用量统计功能关着时一步都不跑。
    let steps: [(AppType, &'static str, SyncStepFn); 19] = [
        (AppType::Claude, "Claude", sync_claude_session_logs),
        (
            AppType::Codex,
            "Codex",
            crate::services::session_usage_codex::sync_codex_usage_with_cursors,
        ),
        (
            AppType::Gemini,
            "Gemini",
            crate::services::session_usage_gemini::sync_gemini_usage,
        ),
        (
            AppType::OpenCode,
            "OpenCode",
            crate::services::session_usage_opencode::sync_opencode_usage,
        ),
        (
            AppType::GrokBuild,
            "Grok Build",
            crate::services::session_usage_grokbuild::sync_grokbuild_usage,
        ),
        (AppType::GrokBuild, "Grok Build Desktop", |db, _cursors| {
            crate::services::session_usage_grokbuild_desktop::sync_grok_desktop_usage(db)
        }),
        (
            AppType::Pi,
            "Pi",
            crate::services::session_usage_pi::sync_pi_usage_with_cursors,
        ),
        (
            AppType::Omp,
            "Oh My Pi",
            crate::services::session_usage_omp::sync_omp_usage,
        ),
        (
            AppType::StepCode,
            "Step Code",
            crate::services::session_usage_stepcode::sync_stepcode_usage,
        ),
        (AppType::Mcode, "MCode", |db, _cursors| {
            crate::services::session_usage_mcode::sync_mcode_usage(db)
        }),
        (
            AppType::Agy,
            "Antigravity",
            crate::services::session_usage_agy::sync_agy_usage_with_cursors,
        ),
        (
            AppType::Kimi,
            "Kimi Code",
            crate::services::session_usage_kimi::sync_kimi_usage,
        ),
        (
            AppType::ZCode,
            "ZCode",
            crate::services::session_usage_zcode::sync_zcode_usage_with_cursors,
        ),
        (
            AppType::Qoder,
            "Qoder CLI",
            crate::services::session_usage_qoder::sync_qoder_usage,
        ),
        (
            AppType::Copilot,
            "GitHub Copilot CLI",
            crate::services::session_usage_copilot::sync_copilot_usage,
        ),
        (
            AppType::WorkBuddy,
            "WorkBuddy",
            crate::services::session_usage_workbuddy::sync_workbuddy_usage,
        ),
        (
            AppType::Codebuddy,
            "WorkBuddy Code",
            crate::services::session_usage_codebuddy::sync_codebuddy_usage,
        ),
        (
            AppType::Codebuddy,
            "WorkBuddy Code IDE",
            crate::services::session_usage_codebuddy_ide::sync_codebuddy_ide_usage,
        ),
        (
            AppType::Dsh,
            "DeepSeek Harness",
            crate::services::session_usage_dsh::sync_dsh_usage,
        ),
    ];
    let steps: Vec<SyncStep> = steps
        .into_iter()
        .filter(|(app, _, _)| crate::scope::Feature::Usage.enabled_for(app))
        .map(|(_, name, sync)| (name, sync))
        .collect();
    let result = run_sync_steps(db, &steps);
    notify_sync_result(&result);
    record_sync_completed(chrono::Utc::now().timestamp_millis());
    crate::services::agent_activity::sync(db);
    result
}

fn run_sync_steps(db: &Database, steps: &[SyncStep]) -> SessionSyncResult {
    // Never substitute an empty snapshot: pruned records would be billed again.
    let cursors = match load_sync_cursors(db) {
        Ok(cursors) => cursors,
        Err(error) => {
            return SessionSyncResult {
                errors: vec![format!("预取同步游标失败: {error}")],
                ..Default::default()
            }
        }
    };
    std::thread::scope(|scope| {
        // Borrow one snapshot rather than allocating a full table per source. File IO
        // and parsing overlap; each importer still atomically commits records + cursor.
        let workers: Vec<_> = steps
            .iter()
            .map(|&(name, sync)| {
                let cursors = &cursors;
                (
                    name,
                    std::thread::Builder::new()
                        .name(format!("usage-{name}"))
                        .spawn_scoped(scope, move || sync(db, cursors)),
                )
            })
            .collect();
        let mut result = SessionSyncResult::default();
        for (name, worker) in workers {
            let step = match worker {
                Ok(worker) => worker
                    .join()
                    .unwrap_or_else(|_| Err(AppError::Message("同步线程异常退出".into()))),
                Err(error) => Err(AppError::Message(format!("无法启动同步线程: {error}"))),
            };
            merge_sync_step(&mut result, name, step);
        }
        result
    })
}

pub(crate) fn notify_sync_result(result: &SessionSyncResult) {
    if result.imported > 0 {
        crate::usage_events::notify_log_recorded();
    }
}

/// 从 JSONL 中解析出的 assistant 消息使用数据
#[derive(Debug)]
struct ParsedAssistantUsage {
    message_id: String,
    model: String,
    model_hint_source: Option<String>,
    reasoning_effort: Option<String>,
    // 网关会在末块修正首块的输入与缓存分摊，显式 0 与省略字段含义不同。
    input_tokens: Option<u32>,
    output_tokens: Option<u32>,
    cache_read_tokens: Option<u32>,
    cache_creation_tokens: Option<u32>,
    cache_creation_1h_tokens: Option<u32>,
    stop_reason: Option<String>,
    timestamp: Option<String>,
    session_id: Option<String>,
}

impl ParsedAssistantUsage {
    fn has_billable_tokens(&self) -> bool {
        self.output_tokens.unwrap_or_default() > 0
            || self.input_tokens.unwrap_or_default() > 0
            || self.cache_read_tokens.unwrap_or_default() > 0
            || self.cache_creation_tokens.unwrap_or_default() > 0
    }
}

fn is_placeholder_session_model(model: &str) -> bool {
    let model = strip_one_m_suffix_for_upstream(model.trim());
    is_placeholder_pricing_model(model) || model.eq_ignore_ascii_case("<synthetic>")
}

/// 同一文件里出现两个不同模型后就无法归因，不再收集。保留首次出现的大小写。
#[derive(Serialize, Deserialize)]
struct SessionModelHints {
    // 子代理可共享 sessionId。按游标分配标识，文件重写或换代后不能认领旧明细。
    source: String,
    models: Vec<String>,
}

impl SessionModelHints {
    fn new() -> Self {
        Self {
            source: uuid::Uuid::new_v4().to_string(),
            models: Vec::new(),
        }
    }

    fn observe(&mut self, raw: &str) {
        let model = strip_one_m_suffix_for_upstream(raw.trim());
        if self.models.len() < 2
            && !is_placeholder_session_model(model)
            && !self.models.iter().any(|m| m.eq_ignore_ascii_case(model))
        {
            self.models.push(model.to_owned());
        }
    }

    fn unique(&self) -> Option<&str> {
        match self.models.as_slice() {
            [model] if !is_placeholder_session_model(model) => Some(model),
            _ => None,
        }
    }
}

/// Claude 的逐轮覆盖优先于请求默认值；不读取当前配置或 thinking token 数。
fn claude_reasoning_effort(value: &serde_json::Value) -> Option<String> {
    ["perTurnEffort", "effort"]
        .iter()
        .filter_map(|key| value.get(key).and_then(serde_json::Value::as_str))
        .map(str::trim)
        .find(|effort| !effort.is_empty())
        .map(str::to_owned)
}

/// 仅补已有会话明细的缺失字段，不能创建已被 rollup 清理的请求，也不覆盖路由记录。
pub(crate) fn backfill_reasoning_effort_on_conn(
    conn: &rusqlite::Connection,
    request_id: &str,
    data_source: &str,
    effort: Option<&str>,
) -> Result<usize, AppError> {
    let Some(effort) = effort else { return Ok(0) };
    conn.prepare_cached(
        "UPDATE proxy_request_logs SET reasoning_effort = ?1
         WHERE request_id = ?2 AND data_source = ?3 AND reasoning_effort IS NULL",
    )?
    .execute(rusqlite::params![effort, request_id, data_source])
    .map_err(|e| AppError::Database(format!("补录会话思考强度失败: {e}")))
}

pub(crate) fn mark_reasoning_effort_synced(
    conn: &rusqlite::Connection,
    file_path: &str,
) -> Result<(), AppError> {
    conn.execute(
        "UPDATE session_log_sync SET reasoning_effort_synced = 1 WHERE file_path = ?1",
        [file_path],
    )?;
    Ok(())
}

fn backfill_claude_reasoning_effort(db: &Database, file_path: &Path) -> Result<(), AppError> {
    let file = fs::File::open(file_path)
        .map_err(|e| AppError::Config(format!("无法打开 Claude 会话: {e}")))?;
    let mut reader = BufReader::new(file);
    let mut buf = Vec::new();
    let mut efforts = HashMap::new();
    loop {
        buf.clear();
        reader
            .read_until(b'\n', &mut buf)
            .map_err(|e| AppError::Config(format!("读取 Claude 会话失败: {e}")))?;
        if buf.is_empty() {
            break;
        }
        let Ok(value) = serde_json::from_slice::<serde_json::Value>(&buf) else {
            continue;
        };
        if value.get("type").and_then(serde_json::Value::as_str) != Some("assistant") {
            continue;
        }
        if let (Some(id), Some(effort)) = (
            value
                .pointer("/message/id")
                .and_then(serde_json::Value::as_str),
            claude_reasoning_effort(&value),
        ) {
            efforts.insert(id.to_owned(), effort);
        }
    }
    let conn = lock_conn!(db.conn);
    let tx = conn.unchecked_transaction()?;
    let mut updated = 0;
    for (id, effort) in efforts {
        let request_id = format!(
            "{}{id}",
            crate::proxy::usage::parser::SESSION_REQUEST_ID_PREFIX
        );
        updated +=
            backfill_reasoning_effort_on_conn(&tx, &request_id, "session_log", Some(&effort))?;
    }
    mark_reasoning_effort_synced(&tx, &file_path.to_string_lossy())?;
    tx.commit()?;
    if updated > 0 {
        crate::usage_events::notify_log_recorded();
    }
    Ok(())
}

/// 估算出的请求耗时短于这个毫秒数就不要：真实请求不可能这么快，多半是起点取错了。
const MIN_PLAUSIBLE_LATENCY_MS: i64 = 100;

/// 估算出的请求耗时长于这个毫秒数也不要：中间多半夹了休眠或长时间的重试等待。
const MAX_PLAUSIBLE_LATENCY_MS: i64 = 60 * 60 * 1000;

/// 会话日志没有请求计时，耗时只能拿两个时间戳相减估出来（含首字等待）。
/// 落在合理范围之外的返回 None，入库时写 0，表示没有计时。
///
/// Shared by the Claude and Codex session parsers.
pub(crate) fn estimated_latency_ms(start_ms: i64, end_ms: i64) -> Option<i64> {
    let latency = end_ms.checked_sub(start_ms)?;
    (MIN_PLAUSIBLE_LATENCY_MS..=MAX_PLAUSIBLE_LATENCY_MS)
        .contains(&latency)
        .then_some(latency)
}

pub(crate) fn parse_timestamp_millis(timestamp: &str) -> Option<i64> {
    chrono::DateTime::parse_from_rfc3339(timestamp)
        .ok()
        .map(|dt| dt.timestamp_millis())
}

/// 一行日志在对话链上的位置，只留估算请求耗时用得到的三样。
struct ChainNode {
    parent: Option<uuid::Uuid>,
    timestamp_ms: Option<i64>,
    /// `attachment` 行的时间戳不可靠（有的是回复开始后才补记的），找请求起点时跳过。
    is_attachment: bool,
}

type ChainNodes = HashMap<uuid::Uuid, ChainNode>;

/// 新版 Claude Code 每发一次 API 请求就写一行 `api-request`（不在对话链上），
/// 回复的块用 `requestRef` 指向它。这里按 id 记下发出的时刻。
type ApiRequests = HashMap<String, i64>;

fn record_api_request(api_requests: &mut ApiRequests, value: &serde_json::Value) {
    if value.get("type").and_then(|t| t.as_str()) != Some("api-request") {
        return;
    }
    let Some(id) = value.get("id").and_then(|v| v.as_str()) else {
        return;
    };
    if let Some(sent_ms) = value
        .get("timestamp")
        .and_then(|v| v.as_str())
        .and_then(parse_timestamp_millis)
    {
        api_requests.insert(id.to_string(), sent_ms);
    }
}

fn parse_line_uuid(value: &serde_json::Value, key: &str) -> Option<uuid::Uuid> {
    value
        .get(key)
        .and_then(|v| v.as_str())
        .and_then(|s| uuid::Uuid::parse_str(s).ok())
}

fn record_chain_node(chain: &mut ChainNodes, value: &serde_json::Value) {
    let Some(uuid) = parse_line_uuid(value, "uuid") else {
        return;
    };
    chain.insert(
        uuid,
        ChainNode {
            parent: parse_line_uuid(value, "parentUuid"),
            timestamp_ms: value
                .get("timestamp")
                .and_then(|v| v.as_str())
                .and_then(parse_timestamp_millis),
            is_attachment: value.get("type").and_then(|t| t.as_str()) == Some("attachment"),
        },
    );
}

/// 增量读取时往游标前回看的字节数。回复的第一块常常紧跟在游标后面，而它的
/// 起点行（用户消息、工具结果）在游标前面：工具结果先落盘，回复要等整条
/// 结束才一次写完。
const CHAIN_SEED_BYTES: i64 = 256 * 1024;
/// 只有正常窗口找不到请求起点时，才用更大的窗口重试一次。
const MAX_CHAIN_SEED_BYTES: i64 = 1024 * 1024;

/// 读取游标前窗口里的完整记录。返回后文件位置停在 `offset`。
/// 回看读不出来不算错，只是少估几条耗时。
fn read_chain_seed(
    file: &mut fs::File,
    offset: i64,
    max_bytes: i64,
    mut record: impl FnMut(&serde_json::Value),
) -> Result<(), AppError> {
    let len = offset.clamp(0, max_bytes);
    if len == 0 {
        return Ok(());
    }
    let mut window = vec![0u8; len as usize];
    let read_ok = file
        .seek(SeekFrom::Start((offset - len) as u64))
        .and_then(|_| file.read_exact(&mut window))
        .is_ok();
    file.seek(SeekFrom::Start(offset as u64))
        .map_err(|e| AppError::Config(format!("无法定位文件偏移: {e}")))?;
    if !read_ok {
        return Ok(());
    }

    let mut lines = window.split(|b| *b == b'\n');
    if offset > len {
        // 窗口不是从文件头开始，第一段多半是半行
        lines.next();
    }
    for line in lines {
        if let Ok(value) = serde_json::from_slice::<serde_json::Value>(line) {
            record(&value);
        }
    }
    Ok(())
}

/// assistant 行的 `message.id`；别的行返回 None。
fn assistant_message_id(value: &serde_json::Value) -> Option<&str> {
    if value.get("type").and_then(|t| t.as_str()) != Some("assistant") {
        return None;
    }
    value.get("message")?.get("id")?.as_str()
}

/// 一条回复（同一个 message.id 的所有内容块）的计时线索。
struct MessageTiming {
    /// 文件里最先出现的那一块的父行，请求起点沿它往上找。
    first_parent: Option<uuid::Uuid>,
    /// 最先出现的那一块的 `requestRef`：产出这条回复的那次 API 请求（`api-request` 行的 id）。
    /// 旧版日志没有。
    request_ref: Option<String>,
    /// 最先出现的那一块是不是这条回复的第一块。不是的话（前面的块在回看窗口
    /// 之外）起点会取晚、速度偏高，宁可不估。旧版日志没有 `apiBlockIndex`，按是处理。
    starts_at_first_block: bool,
    /// 回复开始输出的时刻，即首字：第一块是思考块时，用它写完的时刻减去 Claude Code
    /// 记的 `thinkingDurationMs`（从这一块的 content_block_start 计到 content_block_stop）。
    /// 第一块是文字或工具调用时，块的时间戳只是它写完的时刻，推不出首字，为 None。
    first_output_ms: Option<i64>,
    /// 各块时间戳（块写完的时刻）里最晚的一个，即回复结束。
    end_ms: Option<i64>,
}

/// 把一个内容块记进它所属回复的计时：最先出现的块定起点，各块里最晚的定结束。
fn record_block_timing(
    timings: &mut HashMap<String, MessageTiming>,
    value: &serde_json::Value,
    msg_id: &str,
) {
    let block_end_ms = value
        .get("timestamp")
        .and_then(|v| v.as_str())
        .and_then(parse_timestamp_millis);
    let timing = timings.entry(msg_id.to_string()).or_insert_with(|| {
        let starts_at_first_block = value
            .get("apiBlockIndex")
            .is_none_or(|index| index.as_u64() == Some(0));
        MessageTiming {
            first_parent: parse_line_uuid(value, "parentUuid"),
            request_ref: value
                .get("requestRef")
                .and_then(|v| v.as_str())
                .map(str::to_string),
            starts_at_first_block,
            first_output_ms: starts_at_first_block
                .then(|| thinking_block_start_ms(value, block_end_ms?))
                .flatten(),
            end_ms: None,
        }
    });
    timing.end_ms = timing.end_ms.max(block_end_ms);
}

/// 思考块开始的时刻：块写完的时刻减去 `thinkingDurationMs`。不是思考块、
/// 没有这个字段（旧版 Claude Code）时返回 None。
fn thinking_block_start_ms(value: &serde_json::Value, block_end_ms: i64) -> Option<i64> {
    let duration_ms = value.get("thinkingDurationMs")?.as_i64()?;
    let first_block_type = value
        .get("message")?
        .get("content")?
        .get(0)?
        .get("type")?
        .as_str()?;
    (first_block_type == "thinking" && duration_ms > 0).then(|| block_end_ms - duration_ms)
}

/// 首字时间：起点到开始输出。必须落在 (0, 耗时] 之间，否则说明起点或首字取错了。
pub(crate) fn estimated_first_token_ms(
    start_ms: i64,
    first_output_ms: i64,
    latency_ms: i64,
) -> Option<i64> {
    let first_token = first_output_ms.checked_sub(start_ms)?;
    (first_token > 0 && first_token <= latency_ms).then_some(first_token)
}

/// 沿父链往上最多走这么多行。
const MAX_CHAIN_HOPS: usize = 32;

/// 请求起点。对话链上的起点是请求该发出的时刻；第一次请求挂住、Claude Code
/// 原样重发时，链上起点还停在第一次之前，挂住的时间（常见十几分钟）会全算进
/// 这条回复的耗时和首字，估算速度被拉低一截。所以回复指向的那行 `api-request`
/// 对得上、又比链上起点晚时，改从它发出的时刻算。
fn resolve_request_start_ms<'a>(
    find_node: impl FnMut(&uuid::Uuid) -> Option<&'a ChainNode>,
    api_requests: &ApiRequests,
    timing: &MessageTiming,
) -> Option<i64> {
    let chain_start = resolve_chain_start_ms(find_node, timing.first_parent);
    let sent_ms = timing
        .request_ref
        .as_deref()
        .and_then(|id| api_requests.get(id).copied());
    match (chain_start, sent_ms) {
        (Some(chain_start), Some(sent_ms)) => Some(chain_start.max(sent_ms)),
        (chain_start, sent_ms) => chain_start.or(sent_ms),
    }
}

/// 对话链上的起点：从回复第一块的父行往上，跳过 `attachment`，第一个别的行（用户
/// 消息、工具结果、出错重试的 system 行）的时间戳。
fn resolve_chain_start_ms<'a>(
    mut find_node: impl FnMut(&uuid::Uuid) -> Option<&'a ChainNode>,
    first_parent: Option<uuid::Uuid>,
) -> Option<i64> {
    let mut cursor = first_parent?;
    for _ in 0..MAX_CHAIN_HOPS {
        let node = find_node(&cursor)?;
        if !node.is_attachment {
            return node.timestamp_ms;
        }
        cursor = node.parent?;
    }
    None
}

/// 同步 Claude Code 会话日志到使用统计数据库
pub(crate) fn sync_claude_session_logs(
    db: &Database,
    cursors: &crate::services::session_usage::SyncCursors,
) -> Result<SessionSyncResult, AppError> {
    let projects_dir = get_claude_config_dir().join("projects");
    if !projects_dir.exists() {
        return Ok(SessionSyncResult {
            imported: 0,
            skipped: 0,
            files_scanned: 0,
            suspected_duplicates: 0,
            deferred_files: 0,
            errors: vec![],
        });
    }

    let mut result = SessionSyncResult {
        imported: 0,
        skipped: 0,
        files_scanned: 0,
        suspected_duplicates: 0,
        deferred_files: 0,
        errors: vec![],
    };

    // 收集所有 .jsonl 文件
    let jsonl_files = collect_jsonl_files(&projects_dir);

    for file_path in &jsonl_files {
        result.files_scanned += 1;

        let cursor = cursors.get(file_path.to_string_lossy().as_ref());
        match sync_single_file(db, file_path, cursor) {
            Ok(file_sync) => {
                result.imported += file_sync.imported;
                result.skipped += file_sync.skipped;
                if file_sync.incomplete_tail || file_sync.read_error.is_some() {
                    result.deferred_files += 1;
                }
                if let Some(err) = file_sync.read_error {
                    let msg = format!(
                        "{}: 读取中断，已入库部分保留、下轮从断点续读: {err}",
                        file_path.display()
                    );
                    log::warn!("[SESSION-SYNC] {msg}");
                    result.errors.push(msg);
                }
                if let Some(reason) = file_sync.pinned_rewrite {
                    // 永久跳过（防已剪明细双算），不会有下轮重试——须让
                    // 手动同步的用户看到，不能显示为无事发生的成功
                    result.errors.push(format!(
                        "{}: 检测到文件被外部{reason}，改写区间已跳过以防重复计数（不会再导入）",
                        file_path.display()
                    ));
                }
            }
            Err(e) => {
                let msg = format!("{}: {e}", file_path.display());
                log::warn!("[SESSION-SYNC] 文件解析失败: {msg}");
                result.errors.push(msg);
            }
        }
    }

    if result.imported > 0 {
        log::info!(
            "[SESSION-SYNC] 同步完成: 导入 {} 条, 跳过 {} 条, 扫描 {} 个文件",
            result.imported,
            result.skipped,
            result.files_scanned
        );
    }

    Ok(result)
}

/// 收集目录下所有 .jsonl 文件（含子 agent 文件）
///
/// 扫描固定深度，不使用递归，避免死循环：
///   projects_dir/项目目录/*.jsonl                                      (主会话)
///   projects_dir/项目目录/SESSION_ID/subagents/*.jsonl                  (Task/Agent 子 agent)
///   projects_dir/项目目录/SESSION_ID/subagents/workflows/wf_*/*.jsonl   (Workflow 子 agent)
///
/// 最后一层是 Claude Code Workflow 功能产生的子 agent transcript，比普通子
/// agent 多嵌套一层 `workflows/wf_<ID>/`。漏掉这一层会让 Workflow 的 token
/// 用量完全不计入统计；`journal.jsonl` 不含 `type=="assistant"` 行，解析时
/// 会被 `sync_single_file` 天然跳过，因此这里无需按文件名过滤。
fn collect_jsonl_files(projects_dir: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();

    let entries = match fs::read_dir(projects_dir) {
        Ok(e) => e,
        Err(_) => return files,
    };

    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        // 每个项目目录下的 .jsonl 文件
        if let Ok(sub_entries) = fs::read_dir(&path) {
            for sub_entry in sub_entries.flatten() {
                let sub_path = sub_entry.path();
                if sub_path.extension().and_then(|e| e.to_str()) == Some("jsonl") {
                    // 主会话 JSONL 文件
                    files.push(sub_path);
                } else if sub_path.is_dir() {
                    // 扫描子 agent 目录: 项目/SESSION_ID/subagents/*.jsonl
                    let subagents_dir = sub_path.join("subagents");
                    if subagents_dir.is_dir() {
                        push_jsonl_children(&subagents_dir, &mut files);

                        // 额外下探 Workflow 子 agent:
                        // 项目/SESSION_ID/subagents/workflows/wf_<ID>/*.jsonl
                        let workflows_dir = subagents_dir.join("workflows");
                        if workflows_dir.is_dir() {
                            if let Ok(wf_entries) = fs::read_dir(&workflows_dir) {
                                for wf_entry in wf_entries.flatten() {
                                    let wf_path = wf_entry.path();
                                    if wf_path.is_dir() {
                                        push_jsonl_children(&wf_path, &mut files);
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    files
}

/// 将 `dir` 下直接子层的所有 `.jsonl` 文件追加到 `files`（不递归）。
fn push_jsonl_children(dir: &Path, files: &mut Vec<PathBuf>) {
    if let Ok(entries) = fs::read_dir(dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) == Some("jsonl") {
                files.push(path);
            }
        }
    }
}

/// 单文件同步结果
#[derive(Debug, Default)]
struct ClaudeFileSync {
    imported: u32,
    skipped: u32,
    /// 文件尾部有未以 `\n` 终结的残段（写入方可能正在追加）。残段若能
    /// 解析成功仍会导入（request_id 去重防重复），但游标不越过它，
    /// 待下轮补全后重新确认。
    incomplete_tail: bool,
    /// 解析中途 IO 读错误。已提交部分照常入库、游标盖旧 mtime 让下轮
    /// 续读，但必须向上层报告：手动同步没有"下一轮"，静默返回会让用户
    /// 把未读完的文件当成同步成功。
    read_error: Option<String>,
    /// 检测到外部截断/重写、游标已钉至当前 EOF（值为原因描述）。旧区间
    /// 被永久跳过以防已剪明细双算——这不是 deferred（下轮不会重试），
    /// 必须走 errors 上报让用户知道发生了不可恢复的跳过。
    pinned_rewrite: Option<&'static str>,
}

/// 游标边界指纹覆盖的尾部字节数（与 Pi 的 `REVISION_TAIL_BYTES` 同值）。
const TAIL_FINGERPRINT_BYTES: i64 = 4096;

/// 游标边界前尾部字节的指纹。域标签防止与其他用途的哈希混淆。
fn claude_tail_fingerprint(tail: &[u8]) -> i64 {
    let mut hasher = Sha256::new();
    hasher.update(b"claude-session-tail-v1");
    hasher.update(tail);
    let digest = hasher.finalize();
    i64::from(u32::from_be_bytes(
        digest[..4].try_into().unwrap_or_default(),
    ))
}

/// 读取 `end` 之前最多 [`TAIL_FINGERPRINT_BYTES`] 字节；返回后文件位置
/// 恰好停在 `end`，增量路径可直接从这里继续读。
fn read_tail_before(file: &mut fs::File, end: i64) -> Result<Vec<u8>, AppError> {
    let len = end.clamp(0, TAIL_FINGERPRINT_BYTES);
    let mut tail = vec![0u8; len as usize];
    file.seek(SeekFrom::Start((end - len) as u64))
        .map_err(|e| AppError::Config(format!("无法定位文件偏移: {e}")))?;
    if len > 0 {
        file.read_exact(&mut tail)
            .map_err(|e| AppError::Config(format!("无法读取游标边界尾部: {e}")))?;
    }
    Ok(tail)
}

/// 向滚动尾部缓冲追加已提交的行字节，只保留末尾指纹窗口大小。
fn push_committed_tail(tail_buf: &mut Vec<u8>, bytes: &[u8]) {
    tail_buf.extend_from_slice(bytes);
    let max = TAIL_FINGERPRINT_BYTES as usize;
    if tail_buf.len() > max {
        tail_buf.drain(..tail_buf.len() - max);
    }
}

/// 同步单个 JSONL 文件。
///
/// 增量语义：游标是字节偏移（`last_byte_offset`），文件追加时 seek 到
/// 游标只读新增尾部，避免活跃会话文件每轮被整文件重读。游标只推进到
/// 最后一个完整行（以 `\n` 结尾）之后——按行号计数的旧游标会把未写完
/// 的半行也计入，导致该行补全后被跳过、记录永久丢失。
///
/// `last_byte_offset` 为 NULL（升级前的行号游标）时按旧行号跳过前 L 行、
/// 转换为字节位置后继续增量。不能回退全量重读：`rollup_and_prune` 会把
/// 30 天前的明细汇总后删除，request_id 去重只查明细表、对已剪条目失明，
/// 重导会在下次 rollup 时二次累加、永久放大统计。代价是旧行号游标半行
/// bug 吞掉的历史行无法找回（无持久账本时与已剪条目不可区分，双算比
/// 丢行更糟）。
///
/// 同一双算风险决定了对非追加变化（Claude Code 正常路径纯追加，此情形
/// 只来自外部干预）的处理：截断（游标超过文件大小）与重写（游标边界前
/// 尾部指纹失配——同尺寸/更大的替换靠 size 检测不出来）都把游标钉到
/// 当前 EOF、不重放任何旧区间，之后的追加恢复正常增量。
fn sync_single_file(
    db: &Database,
    file_path: &Path,
    cursor: Option<&SyncCursor>,
) -> Result<ClaudeFileSync, AppError> {
    let file_path_str = file_path.to_string_lossy().to_string();

    // 获取文件元数据
    let metadata = fs::metadata(file_path)
        .map_err(|e| AppError::Config(format!("无法读取文件元数据: {e}")))?;
    let file_modified = metadata_modified_nanos(&metadata);
    let file_size = metadata.len() as i64;

    let last_modified = cursor.map_or(0, |c| c.last_modified);
    let last_byte_offset = cursor.and_then(|c| c.last_byte_offset);
    let last_fingerprint = cursor.and_then(|c| c.last_tail_fingerprint);

    // 升级补录只 UPDATE 明细，不重置游标：被汇总删除的旧请求绝不能重新导入。
    if cursor.is_some_and(|c| !c.reasoning_effort_synced) {
        backfill_claude_reasoning_effort(db, file_path)?;
    }

    // 文件未变化则跳过
    if file_modified <= last_modified {
        return Ok(ClaudeFileSync::default());
    }

    let mut file =
        fs::File::open(file_path).map_err(|e| AppError::Config(format!("无法打开文件: {e}")))?;

    // 非追加变化检测（仅字节游标路径）。检出后游标钉到当前 EOF、旧偏移
    // 一概不重放（见函数文档：重放会把已剪明细双算进汇总）。指纹为 NULL
    // （升级存量行转换后的首轮之前）时无从校验，按纯追加处理——这是旧
    // 行号游标本就存在的暴露面，首轮写入后即有指纹。
    let mut chain = ChainNodes::new();
    let mut api_requests = ApiRequests::new();
    let mut timings: HashMap<String, MessageTiming> = HashMap::new();
    let (start_byte, legacy_lines, mut tail_buf) = match last_byte_offset {
        Some(offset) => {
            let truncated = !(0..=file_size).contains(&offset);
            // seed 同时用于指纹校验与滚动尾部缓冲；读取后文件位置恰好
            // 停在 offset，无需再显式 seek
            let seed = if truncated {
                None
            } else {
                Some(read_tail_before(&mut file, offset)?)
            };
            let rewritten = match (&seed, last_fingerprint) {
                (Some(seed), Some(expected)) => claude_tail_fingerprint(seed) != expected,
                _ => false,
            };
            if truncated || rewritten {
                let reason = if truncated { "截断" } else { "重写" };
                log::warn!(
                    "[SESSION-SYNC] 文件被外部{reason}，游标钉至 EOF、不重放旧区间: {}",
                    file_path.display()
                );
                let tail = read_tail_before(&mut file, file_size)?;
                let fingerprint = claude_tail_fingerprint(&tail);
                let conn = lock_conn!(db.conn);
                update_claude_sync_state_on_conn(
                    &conn,
                    &file_path_str,
                    file_modified,
                    file_size,
                    Some(fingerprint),
                    None,
                )?;
                return Ok(ClaudeFileSync {
                    pinned_rewrite: Some(reason),
                    ..Default::default()
                });
            }
            read_chain_seed(&mut file, offset, CHAIN_SEED_BYTES, |value| {
                record_chain_node(&mut chain, value);
                record_api_request(&mut api_requests, value);
                if let Some(msg_id) = assistant_message_id(value) {
                    record_block_timing(&mut timings, value, msg_id);
                }
            })?;
            (offset, 0, seed.unwrap_or_default())
        }
        // 旧行号游标：从头按行转换（下方转换段），tail 缓冲从空积累
        None => (
            0,
            cursor.map_or(0, |c| c.last_line_offset.max(0)),
            Vec::new(),
        ),
    };

    let mut reader = BufReader::new(file);

    // 游标只推进到最后一个完整行之后
    let mut committed_offset = start_byte;
    let mut incomplete_tail = false;
    let mut buf: Vec<u8> = Vec::new();

    // 旧行号 → 字节位置转换：只数字节不解析不导入。旧 `lines()` 把无换行
    // 的尾段也计入行号，这里 read_until 的每次返回同样计一行，字节位置与
    // 旧游标精确对齐。文件行数不足 L（截断）时停在 EOF，等价旧游标对
    // 截断文件的"新内容行号偏小被跳过"语义。转换必须完整走完才能写游标：
    // 中途读错误若照常落库，last_line_offset 会被清 0、剩余待跳行数丢失，
    // 下轮会把旧代码已导入过的行当新行重导——所以这里出错直接整文件失败。
    let mut skipped_legacy_lines: i64 = 0;
    while skipped_legacy_lines < legacy_lines {
        buf.clear();
        let read = reader
            .read_until(b'\n', &mut buf)
            .map_err(|e| AppError::Config(format!("转换旧行号游标失败: {e}")))?;
        if read == 0 {
            break;
        }
        push_committed_tail(&mut tail_buf, &buf);
        committed_offset += read as i64;
        skipped_legacy_lines += 1;
    }

    let mut read_error: Option<String> = None;
    let mut messages = HashMap::<String, (ParsedAssistantUsage, Option<EstimatedTiming>)>::new();
    let mut current_session_id: Option<String> = None;
    // 不能只凭本轮追加的片段推断。升级前的游标、跳过的行、损坏的线索均不可信。
    let mut model_hints: Option<SessionModelHints> = cursor
        .and_then(|c| c.model_hints.as_deref())
        .and_then(|raw| serde_json::from_str(raw).ok())
        .or_else(|| (start_byte == 0 && legacy_lines == 0).then(SessionModelHints::new));
    let had_unique_model = model_hints
        .as_ref()
        .and_then(SessionModelHints::unique)
        .is_some();

    loop {
        buf.clear();
        let read = match reader.read_until(b'\n', &mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) => {
                // IO 错误：已提交的部分照常入库；游标写旧 mtime 让下轮
                // mtime 门放行、从 committed_offset 续读（见写入处）。
                // 错误消息带回上层：手动同步没有下一轮，须让用户看到
                read_error = Some(e.to_string());
                break;
            }
        };
        if buf.ends_with(b"\n") {
            push_committed_tail(&mut tail_buf, &buf);
            committed_offset += read as i64;
        } else {
            incomplete_tail = true;
        }

        if buf.iter().all(u8::is_ascii_whitespace) {
            continue;
        }

        let value: serde_json::Value = match serde_json::from_slice(&buf) {
            Ok(v) => v,
            Err(_) => continue,
        };

        // 提取 session ID (从 system 或首条消息)
        if current_session_id.is_none() {
            if let Some(sid) = value.get("sessionId").and_then(|v| v.as_str()) {
                current_session_id = Some(sid.to_string());
            }
        }

        // 每一行都记进对话链，估算请求耗时时沿它找起点；请求发出记录另记一份
        record_chain_node(&mut chain, &value);
        record_api_request(&mut api_requests, &value);

        // 未换行的尾段还在游标之外，下轮补齐再采信。
        let hints = model_hints.as_mut().filter(|_| !incomplete_tail);
        match value.get("type").and_then(|t| t.as_str()) {
            Some("cost-state") => {
                if let (Some(hints), Some(usage)) =
                    (hints, value.get("modelUsage").and_then(|v| v.as_object()))
                {
                    for model in usage.keys() {
                        hints.observe(model);
                    }
                }
                continue;
            }
            Some("assistant") => {}
            _ => continue,
        }

        let message = match value.get("message") {
            Some(m) => m,
            None => continue,
        };
        let model = message
            .get("model")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|model| !is_placeholder_session_model(model))
            .unwrap_or("unknown");
        if let Some(hints) = hints {
            hints.observe(model);
        }

        let msg_id = match message.get("id").and_then(|v| v.as_str()) {
            Some(id) => id.to_string(),
            None => continue,
        };

        record_block_timing(&mut timings, &value, &msg_id);

        let usage = match message.get("usage") {
            Some(u) => u,
            None => continue,
        };

        let tokens = |path: &str| {
            usage
                .pointer(path)
                .and_then(|v| v.as_u64())
                .map(|n| n as u32)
        };
        let mut parsed = ParsedAssistantUsage {
            message_id: msg_id.clone(),
            reasoning_effort: claude_reasoning_effort(&value),
            model: model.to_owned(),
            model_hint_source: None,
            input_tokens: tokens("/input_tokens"),
            output_tokens: tokens("/output_tokens"),
            cache_read_tokens: tokens("/cache_read_input_tokens"),
            cache_creation_tokens: tokens("/cache_creation_input_tokens"),
            cache_creation_1h_tokens: tokens("/cache_creation/ephemeral_1h_input_tokens"),
            stop_reason: message
                .get("stop_reason")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string()),
            timestamp: value
                .get("timestamp")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string()),
            session_id: current_session_id.clone(),
        };

        // 同一回复的块共享模型和请求设置。保留最先明确的模型，即使只出现在中间块。
        if let Some((existing, _)) = messages.get_mut(&msg_id) {
            if parsed.model != existing.model {
                if existing.model == "unknown" {
                    existing.model.clone_from(&parsed.model);
                } else {
                    parsed.model.clone_from(&existing.model);
                }
            }
            let older =
                parsed.output_tokens.is_some() && parsed.output_tokens < existing.output_tokens;
            parsed.input_tokens = parsed.input_tokens.or(existing.input_tokens);
            parsed.output_tokens = parsed.output_tokens.or(existing.output_tokens);
            parsed.cache_read_tokens = parsed.cache_read_tokens.or(existing.cache_read_tokens);
            parsed.cache_creation_tokens = parsed
                .cache_creation_tokens
                .or(existing.cache_creation_tokens);
            parsed.cache_creation_1h_tokens = parsed
                .cache_creation_1h_tokens
                .or(existing.cache_creation_1h_tokens);
            if parsed.reasoning_effort.is_none() {
                parsed.reasoning_effort = existing.reasoning_effort.clone();
            } else if existing.reasoning_effort.is_none() {
                existing.reasoning_effort = parsed.reasoning_effort.clone();
            }
            if older || (existing.stop_reason.is_some() && parsed.stop_reason.is_none()) {
                continue;
            }
        }

        // 输出相同时后一个块也可能修正输入与缓存的分摊。
        messages.insert(msg_id, (parsed, None));
    }

    // 先估算每条回复的计时，普通窗口只查一次。需要时在取数据库锁前按需回看一次。
    let mut wider_seed = None;
    messages.retain(|_, (msg, estimate)| {
        // 只要产生了真实计费 token 就导入，不再强制要求 stop_reason 或 output>0。
        //
        // Anthropic 在受理请求时即对 input + cache_read + cache_creation 计费
        // （这些在请求开始就确定），output 按实际生成量计。Workflow / 子 agent 的
        // 并行短命请求经常只写了 message_start 快照（output=1、stop_reason=None）
        // 却没有写最终块，但其 cache/input 成本已被真实计费。旧逻辑用 stop_reason
        // 非空 + output>0 双重过滤，会把这类请求整条丢弃，实测系统性低估约 4.1%，
        // 且 92% 集中在 workflow/subagent。这里改为「任一计费维度 > 0 即导入」。
        //
        // 增量块可能只有一项修正成零，先与已入库的用量合并再判断。
        if start_byte == 0 && !msg.has_billable_tokens() {
            return false;
        }

        // 耗时估算：只给写完整了的回复算（有 stop_reason），而且要看得到它的第一块
        // （这一批里，或游标前的回看窗口里），否则起点对不上
        *estimate = timings
            .get(&msg.message_id)
            .filter(|timing| msg.stop_reason.is_some() && timing.starts_at_first_block)
            .and_then(|timing| {
                let end_ms = timing.end_ms?;
                let start_ms = resolve_request_start_ms(|id| chain.get(id), &api_requests, timing)
                    .or_else(|| {
                        if start_byte <= CHAIN_SEED_BYTES
                            || (timing.first_parent.is_none() && timing.request_ref.is_none())
                        {
                            return None;
                        }
                        let (wider_chain, wider_requests) = wider_seed.get_or_insert_with(|| {
                            let mut wider_chain = ChainNodes::new();
                            let mut wider_requests = ApiRequests::new();
                            let _ = read_chain_seed(
                                reader.get_mut(),
                                start_byte,
                                MAX_CHAIN_SEED_BYTES,
                                |value| {
                                    record_chain_node(&mut wider_chain, value);
                                    record_api_request(&mut wider_requests, value);
                                },
                            );
                            (wider_chain, wider_requests)
                        });
                        resolve_request_start_ms(
                            |id| chain.get(id).or_else(|| wider_chain.get(id)),
                            wider_requests,
                            timing,
                        )
                    })?;
                let latency_ms = estimated_latency_ms(start_ms, end_ms)?;
                let first_token_ms = timing.first_output_ms.and_then(|first_output_ms| {
                    estimated_first_token_ms(start_ms, first_output_ms, latency_ms)
                });
                Some(EstimatedTiming {
                    latency_ms,
                    first_token_ms,
                })
            });
        true
    });

    // 写入数据库：单次取锁 + 事务，插入与游标推进原子提交，
    // 避免逐条插入时反复抢占连接锁
    let mut imported: u32 = 0;
    let mut skipped: u32 = 0;

    let conn = lock_conn!(db.conn);
    let tx = conn
        .unchecked_transaction()
        .map_err(|e| AppError::Database(format!("启动会话用量导入事务失败: {e}")))?;
    // 只在这次持有连接锁的文件事务内复用定价（含未找到的模型）。
    // 下一文件/下一轮新建缓存，事务之间的定价更新或新增立即可见。
    let mut pricing_cache = SessionPricingCache::default();

    for (msg, timing) in messages.into_values() {
        let request_id = format!(
            "{}{}",
            crate::proxy::usage::parser::SESSION_REQUEST_ID_PREFIX,
            msg.message_id
        );

        match upsert_session_log_entry_on_conn(
            &tx,
            &request_id,
            msg,
            timing,
            model_hints.as_ref(),
            cursor.is_none(),
            &mut pricing_cache,
        ) {
            // 补全已有的行也算进 imported：数据变了，界面要跟着刷新
            Ok(SessionRowOutcome::Inserted | SessionRowOutcome::Updated) => imported += 1,
            Ok(SessionRowOutcome::Skipped) => skipped += 1,
            Err(e) => {
                log::warn!("[SESSION-SYNC] 插入失败 ({request_id}): {e}");
                skipped += 1;
            }
        }
    }

    // 线索只会从无到唯一，再从唯一到冲突。以本批新收到的明确模型为准。
    if let Some(hints) = model_hints
        .as_ref()
        .filter(|h| cursor.is_some() && h.unique().is_some() != had_unique_model)
    {
        imported += reconcile_session_models(&tx, hints, &mut pricing_cache)?;
    }

    // 更新同步状态（字节游标）。读错误时盖旧 mtime 而非当前值：盖当前值
    // 会让下轮在 mtime 门被跳过，未读完的完整行要等文件再次变化才有机会。
    // incomplete_tail 无需此处理——半行补全必然伴随 append 抬高 mtime。
    let stamped_modified = if read_error.is_some() {
        last_modified
    } else {
        file_modified
    };
    // tail_buf 始终恰好是 committed_offset 前的末段字节：增量路径以边界
    // seed 起始，之后只在游标推进（完整行）时追加
    let fingerprint = claude_tail_fingerprint(&tail_buf);
    update_claude_sync_state_on_conn(
        &tx,
        &file_path_str,
        stamped_modified,
        committed_offset,
        Some(fingerprint),
        model_hints.as_ref(),
    )?;
    tx.commit()
        .map_err(|e| AppError::Database(format!("提交会话用量导入事务失败: {e}")))?;

    Ok(ClaudeFileSync {
        imported,
        skipped,
        incomplete_tail,
        read_error,
        pinned_rewrite: None,
    })
}

/// 写入 Claude 路径的字节游标。`last_line_offset` 固定写 0：字节游标语义
/// 下行号不再维护，置 0 明确表示"行号游标不可用"。
fn update_claude_sync_state_on_conn(
    conn: &rusqlite::Connection,
    file_path: &str,
    last_modified: i64,
    byte_offset: i64,
    tail_fingerprint: Option<i64>,
    model_hints: Option<&SessionModelHints>,
) -> Result<(), AppError> {
    let now = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);

    let hints = model_hints
        .map(serde_json::to_string)
        .transpose()
        .map_err(|source| AppError::JsonSerialize { source })?;
    conn.prepare_cached(
        "INSERT OR REPLACE INTO session_log_sync
             (file_path, last_modified, last_line_offset, last_synced_at, last_byte_offset,
              last_tail_fingerprint, reasoning_effort_synced, model_hints)
         VALUES (?1, ?2, 0, ?3, ?4, ?5, 1, ?6)",
    )
    .and_then(|mut stmt| {
        stmt.execute(rusqlite::params![
            file_path,
            last_modified,
            now,
            byte_offset,
            tail_fingerprint,
            hints
        ])
    })
    .map_err(|e| AppError::Database(format!("更新同步状态失败: {e}")))?;
    Ok(())
}

/// 获取 session_log_sync 表中某条目的同步进度。
///
/// 生产路径已改为 [`load_sync_cursors`] 批量预取；保留此单行查询给测试
/// 断言游标状态用。
#[cfg(test)]
pub(crate) fn get_sync_state(db: &Database, file_path: &str) -> Result<(i64, i64), AppError> {
    let conn = lock_conn!(db.conn);
    let result = conn.query_row(
        "SELECT last_modified, last_line_offset FROM session_log_sync WHERE file_path = ?1",
        rusqlite::params![file_path],
        |row| Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?)),
    );
    Ok(result.unwrap_or((0, 0)))
}

/// 返回文件 mtime 的纳秒时间戳。
///
/// `session_log_sync.last_modified` 旧数据是秒级时间戳；新写入纳秒值不需要
/// schema 迁移，旧值会自然触发一次增量重扫，并继续依赖行 offset 避免重复导入。
pub(crate) fn metadata_modified_nanos(metadata: &fs::Metadata) -> i64 {
    metadata
        .modified()
        .ok()
        .and_then(|t| t.duration_since(SystemTime::UNIX_EPOCH).ok())
        .map(|d| d.as_nanos().min(i64::MAX as u128) as i64)
        .unwrap_or(0)
}

/// 更新 session_log_sync 表中某条目的同步进度。
///
/// Shared by all session_usage_* parsers.
pub(crate) fn update_sync_state(
    db: &Database,
    file_path: &str,
    last_modified: i64,
    last_offset: i64,
) -> Result<(), AppError> {
    let conn = lock_conn!(db.conn);
    update_sync_state_on_conn(&conn, file_path, last_modified, last_offset)
}

/// [`update_sync_state`] 的免锁版本，供调用方在已持锁的事务内把游标推进
/// 与数据插入绑成原子提交。
pub(crate) fn update_sync_state_on_conn(
    conn: &rusqlite::Connection,
    file_path: &str,
    last_modified: i64,
    last_offset: i64,
) -> Result<(), AppError> {
    let now = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);

    conn.prepare_cached(
        "INSERT INTO session_log_sync (file_path, last_modified, last_line_offset, last_synced_at)
         VALUES (?1, ?2, ?3, ?4)
         ON CONFLICT(file_path) DO UPDATE SET last_modified = excluded.last_modified,
             last_line_offset = excluded.last_line_offset, last_synced_at = excluded.last_synced_at,
             last_byte_offset = NULL, last_tail_fingerprint = NULL, parser_state = NULL,
             model_hints = NULL",
    )
    .and_then(|mut stmt| {
        stmt.execute(rusqlite::params![
            file_path,
            last_modified,
            last_offset,
            now
        ])
    })
    .map_err(|e| AppError::Database(format!("更新同步状态失败: {e}")))?;
    Ok(())
}

/// 写入字节游标（Grok 等按行流式扫描）。`last_line_offset` 置 0，表示
/// 行号/事件计数游标已退役；存量 Grok 行的事件计数只在 `last_byte_offset`
/// 仍为 NULL 时用一次，转换成字节位置后不再读取。
pub(crate) fn update_byte_sync_state(
    db: &Database,
    file_path: &str,
    last_modified: i64,
    byte_offset: i64,
) -> Result<(), AppError> {
    let conn = lock_conn!(db.conn);
    let now = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);

    conn.prepare_cached(
        "INSERT OR REPLACE INTO session_log_sync
         (file_path, last_modified, last_line_offset, last_synced_at, last_byte_offset)
         VALUES (?1, ?2, 0, ?3, ?4)",
    )
    .and_then(|mut stmt| {
        stmt.execute(rusqlite::params![
            file_path,
            last_modified,
            now,
            byte_offset
        ])
    })
    .map_err(|e| AppError::Database(format!("更新同步状态失败: {e}")))?;
    Ok(())
}

/// 一条回复写库的结果。
#[derive(Debug, PartialEq, Eq)]
enum SessionRowOutcome {
    Inserted,
    /// 这条回复早先按中间块入过库，这次补全了用量或耗时；或者补全后发现它和
    /// 路由服务记的是同一次请求，把先前那一行删了。
    Updated,
    Skipped,
}

/// 按日志时间戳估出来的计时：耗时（含首字等待）和首字时间（推不出来为 None）。
/// Claude 和 Codex 的会话日志导入共用。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct EstimatedTiming {
    pub(crate) latency_ms: i64,
    pub(crate) first_token_ms: Option<i64>,
}

/// 已经在库里的那一行里，判断要不要补全用得到的几样。
struct StoredSessionRow {
    data_source: String,
    input_tokens: u32,
    output_tokens: u32,
    cache_read_tokens: u32,
    cache_creation_tokens: u32,
    cache_creation_1h_tokens: u32,
    latency_ms: i64,
    first_token_ms: Option<i64>,
    model: String,
    model_hint_source: Option<String>,
}

fn find_stored_session_row(
    conn: &rusqlite::Connection,
    request_id: &str,
) -> Result<Option<StoredSessionRow>, AppError> {
    conn.prepare_cached(
        "SELECT COALESCE(data_source, 'proxy'), output_tokens, latency_ms, first_token_ms,
                model, model_hint_source, input_tokens, cache_read_tokens, cache_creation_tokens,
                cache_creation_1h_tokens
         FROM proxy_request_logs WHERE request_id = ?1",
    )
    .and_then(|mut stmt| {
        stmt.query_row([request_id], |row| {
            Ok(StoredSessionRow {
                data_source: row.get(0)?,
                output_tokens: row.get(1)?,
                latency_ms: row.get(2)?,
                first_token_ms: row.get(3)?,
                model: row.get(4)?,
                model_hint_source: row.get(5)?,
                input_tokens: row.get(6)?,
                cache_read_tokens: row.get(7)?,
                cache_creation_tokens: row.get(8)?,
                cache_creation_1h_tokens: row.get(9)?,
            })
        })
        .optional()
    })
    .map_err(|e| AppError::Database(format!("查询已入库的会话日志失败: {e}")))
}

/// 单个文件导入事务的定价缓存；连接锁释放时一起丢弃，不跨事务缓存旧价或未命中。
#[derive(Default)]
struct SessionPricingCache {
    entries: HashMap<String, Option<ModelPricing>>,
    #[cfg(test)]
    lookup_count: usize,
}

impl SessionPricingCache {
    fn get(&mut self, conn: &rusqlite::Connection, model: &str) -> Option<&ModelPricing> {
        let Self {
            entries,
            #[cfg(test)]
            lookup_count,
        } = self;
        entries
            .entry(model.to_string())
            .or_insert_with(|| {
                #[cfg(test)]
                {
                    *lookup_count += 1;
                }
                find_model_pricing_for_session(conn, model)
            })
            .as_ref()
    }
}

/// 一条回复按定价算出来的五项成本：输入、输出、缓存读、缓存写、合计。
fn session_costs(
    conn: &rusqlite::Connection,
    msg: &ParsedAssistantUsage,
    pricing_cache: &mut SessionPricingCache,
) -> [String; 5] {
    let usage = TokenUsage {
        input_tokens: msg.input_tokens.unwrap_or_default(),
        output_tokens: msg.output_tokens.unwrap_or_default(),
        cache_read_tokens: msg.cache_read_tokens.unwrap_or_default(),
        cache_creation_tokens: msg.cache_creation_tokens.unwrap_or_default(),
        cache_creation_1h_tokens: msg.cache_creation_1h_tokens.unwrap_or_default(),
        model: Some(msg.model.clone()),
        message_id: None,
    };
    cost_columns(
        "claude",
        &usage,
        pricing_cache.get(conn, &msg.model),
        Decimal::ONE,
    )
}

/// 五个金额列（输入、输出、缓存读、缓存写、合计）。查不到价格的全记 "0"，
/// 表示没有定价，不代表免费。
pub(crate) fn cost_columns(
    app_type: &str,
    usage: &TokenUsage,
    pricing: Option<&ModelPricing>,
    multiplier: Decimal,
) -> [String; 5] {
    let Some(pricing) = pricing else {
        return std::array::from_fn(|_| "0".to_string());
    };
    let cost = CostCalculator::calculate_for_app(app_type, usage, pricing, multiplier);
    [
        cost.input_cost,
        cost.output_cost,
        cost.cache_read_cost,
        cost.cache_creation_cost,
        cost.total_cost,
    ]
    .map(|value| value.to_string())
}

/// cost-state 可能单独追加。只改这个文件仍在明细表里的缺名回复，不重放日志或改动汇总。
fn reconcile_session_models(
    conn: &rusqlite::Connection,
    hints: &SessionModelHints,
    pricing_cache: &mut SessionPricingCache,
) -> Result<u32, AppError> {
    let model = hints.unique().unwrap_or("unknown");
    let rows = conn
        .prepare_cached(
            "SELECT request_id, input_tokens, output_tokens, cache_read_tokens,
                cache_creation_tokens, cache_creation_1h_tokens
         FROM proxy_request_logs
         WHERE model_hint_source = ?1 AND model <> ?2
           AND app_type = 'claude' AND data_source = 'session_log'",
        )?
        .query_map([hints.source.as_str(), model], |row| {
            Ok((
                row.get::<_, String>(0)?,
                TokenUsage {
                    input_tokens: row.get(1)?,
                    output_tokens: row.get(2)?,
                    cache_read_tokens: row.get(3)?,
                    cache_creation_tokens: row.get(4)?,
                    cache_creation_1h_tokens: row.get(5)?,
                    ..Default::default()
                },
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    if rows.is_empty() {
        return Ok(0);
    }

    let pricing = pricing_cache.get(conn, model);
    let mut update = conn.prepare_cached(
        "UPDATE proxy_request_logs SET model = ?2, request_model = ?2, pricing_tier = NULL,
            input_cost_usd = ?3, output_cost_usd = ?4, cache_read_cost_usd = ?5,
            cache_creation_cost_usd = ?6, total_cost_usd = ?7 WHERE request_id = ?1",
    )?;
    for (id, usage) in &rows {
        let [input, output, read, write, total] =
            cost_columns("claude", usage, pricing, Decimal::ONE);
        update.execute(rusqlite::params![
            id, model, input, output, read, write, total
        ])?;
        Database::apply_session_peak_pricing(conn, id, model, None, None)?;
    }
    Ok(rows.len() as u32)
}

/// 补全一条已经入库的回复。
///
/// 子代理的日志是逐块写的，前面的块只带当时的中间用量（输出 token 只有个位数）。
/// 同步恰好落在一条回复写到一半的时候，就会按中间值入库；最终块到了以后要把
/// 输出 token、成本和耗时补上。部分网关在末块才会把缓存命中从输入中扣除。
///
/// 只动会话日志导入的明细行。30 天前的明细已经汇总后删除，但一条回复的各块
/// 不会隔这么久才写完，所以不存在「补全一条已汇总的回复」的情况。
fn refresh_session_log_entry_on_conn(
    conn: &rusqlite::Connection,
    request_id: &str,
    msg: &ParsedAssistantUsage,
    timing: Option<EstimatedTiming>,
    stored: &StoredSessionRow,
    dedup_key: &DedupKey,
    pricing_cache: &mut SessionPricingCache,
) -> Result<SessionRowOutcome, AppError> {
    if stored.data_source != "session_log" {
        return Ok(SessionRowOutcome::Skipped);
    }
    let effort_updated = backfill_reasoning_effort_on_conn(
        conn,
        request_id,
        "session_log",
        msg.reasoning_effort.as_deref(),
    )? > 0;
    let usage_changed = dedup_key.output_tokens != stored.output_tokens
        || dedup_key.input_tokens != stored.input_tokens
        || dedup_key.cache_read_tokens != stored.cache_read_tokens
        || dedup_key.cache_creation_tokens != stored.cache_creation_tokens
        || msg.cache_creation_1h_tokens != Some(stored.cache_creation_1h_tokens);
    let model_changed = msg.model_hint_source != stored.model_hint_source
        || (msg.model != stored.model
            && (msg.model != "unknown" || !is_placeholder_session_model(&stored.model)));
    let latency_ms = timing.map_or(stored.latency_ms, |timing| {
        timing.latency_ms.max(stored.latency_ms)
    });
    // 峰谷计价会按结束时间减去耗时推算起点。末块补全耗时时也要同步结束时间。
    let completed_at = msg
        .timestamp
        .as_deref()
        .filter(|_| latency_ms > stored.latency_ms)
        .and_then(parse_timestamp_millis)
        .map(|ms| ms / 1000);
    // 推断行在首块没有耗时时只能暂按首块时间判档。拿到真实起点后再确认一次。
    let recheck_tier = stored.latency_ms == 0
        && completed_at.is_some()
        && stored.model_hint_source.is_some()
        && crate::proxy::usage::peak_pricing::has_peak_hours(&msg.model);
    // 首字只看第一块，后面的块补进来不会变；先前没推出来的才补
    let first_token_ms = stored
        .first_token_ms
        .or(timing.and_then(|timing| timing.first_token_ms));
    if !usage_changed
        && !model_changed
        && latency_ms == stored.latency_ms
        && first_token_ms == stored.first_token_ms
    {
        return Ok(if effort_updated {
            SessionRowOutcome::Updated
        } else {
            SessionRowOutcome::Skipped
        });
    }

    if !usage_changed && !model_changed && !recheck_tier {
        conn.execute(
            "UPDATE proxy_request_logs SET latency_ms = ?1, first_token_ms = ?2,
                 created_at = COALESCE(?4, created_at) WHERE request_id = ?3",
            rusqlite::params![latency_ms, first_token_ms, request_id, completed_at],
        )
        .map_err(|e| AppError::Database(format!("更新会话日志耗时失败: {e}")))?;
        return Ok(SessionRowOutcome::Updated);
    }

    // 中间值修正为全零，或补全后才对上路由记录，都不再单独保留会话行。
    if !msg.has_billable_tokens() || has_matching_proxy_usage_log(conn, dedup_key)? {
        conn.execute(
            "DELETE FROM proxy_request_logs WHERE request_id = ?1",
            [request_id],
        )
        .map_err(|e| AppError::Database(format!("删除多余的会话日志失败: {e}")))?;
        return Ok(SessionRowOutcome::Updated);
    }

    let [input_cost, output_cost, cache_read_cost, cache_creation_cost, total_cost] =
        session_costs(conn, msg, pricing_cache);
    conn.execute(
        "UPDATE proxy_request_logs SET
            input_tokens = ?1, output_tokens = ?2, cache_read_tokens = ?3,
            cache_creation_tokens = ?4, input_cost_usd = ?5, output_cost_usd = ?6,
            cache_read_cost_usd = ?7, cache_creation_cost_usd = ?8, total_cost_usd = ?9,
            latency_ms = ?10, first_token_ms = ?11, created_at = COALESCE(?16, created_at),
            model = ?13, request_model = ?13, model_hint_source = ?14, cache_creation_1h_tokens = ?15,
            pricing_tier = CASE WHEN model = ?13 AND NOT ?17 THEN pricing_tier END
         WHERE request_id = ?12",
        rusqlite::params![
            dedup_key.input_tokens,
            dedup_key.output_tokens,
            dedup_key.cache_read_tokens,
            dedup_key.cache_creation_tokens,
            input_cost,
            output_cost,
            cache_read_cost,
            cache_creation_cost,
            total_cost,
            latency_ms,
            first_token_ms,
            request_id,
            msg.model,
            msg.model_hint_source,
            msg.cache_creation_1h_tokens,
            completed_at,
            recheck_tier,
        ],
    )
    .map_err(|e| AppError::Database(format!("补全会话日志失败: {e}")))?;
    Database::apply_session_peak_pricing(conn, request_id, &msg.model, None, None)?;
    Ok(SessionRowOutcome::Updated)
}

/// 把一条回复写进 proxy_request_logs：没入过库就插入，入过库就按需补全
/// （见 [`refresh_session_log_entry_on_conn`]）。
///
/// 调用方持有连接锁（通常在事务内）。`timing` 是按日志时间戳估出来的
/// 请求耗时（含首字等待）和首字时间，估不出来传 None。
fn upsert_session_log_entry_on_conn(
    conn: &rusqlite::Connection,
    request_id: &str,
    mut msg: ParsedAssistantUsage,
    mut timing: Option<EstimatedTiming>,
    model_hints: Option<&SessionModelHints>,
    first_scan: bool,
    pricing_cache: &mut SessionPricingCache,
) -> Result<SessionRowOutcome, AppError> {
    let created_at = msg
        .timestamp
        .as_ref()
        .and_then(|ts| {
            chrono::DateTime::parse_from_rfc3339(ts)
                .ok()
                .map(|dt| dt.timestamp())
        })
        .unwrap_or_else(|| {
            SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .map(|d| d.as_secs() as i64)
                .unwrap_or(0)
        });

    let stored = find_stored_session_row(conn, request_id)?;
    if let Some(row) = &stored {
        // 先前块有真实模型时不能被空值覆盖；若之前也是推断的，要重新看整个前缀。
        if row.model_hint_source.is_none() && !is_placeholder_session_model(&row.model) {
            msg.model.clone_from(&row.model);
        }
        // 回放的旧块不能把已修正的输入/缓存改回首块值。只补报输入时可能没有输出字段。
        let copied = first_scan
            || row.model_hint_source.as_deref().is_some_and(|source| {
                Some(source) != model_hints.map(|hints| hints.source.as_str())
            });
        let replay = msg.output_tokens.is_some_and(|n| n < row.output_tokens)
            || (copied && msg.output_tokens.unwrap_or_default() <= row.output_tokens);
        if replay {
            timing = None;
        }
        let merge =
            |value: Option<u32>, previous| Some(value.filter(|_| !replay).unwrap_or(previous));
        msg.input_tokens = merge(msg.input_tokens, row.input_tokens);
        msg.output_tokens = merge(msg.output_tokens, row.output_tokens);
        msg.cache_read_tokens = merge(msg.cache_read_tokens, row.cache_read_tokens);
        msg.cache_creation_tokens = merge(msg.cache_creation_tokens, row.cache_creation_tokens);
        msg.cache_creation_1h_tokens =
            merge(msg.cache_creation_1h_tokens, row.cache_creation_1h_tokens);
    } else if !msg.has_billable_tokens() {
        return Ok(SessionRowOutcome::Skipped);
    }
    // 1 小时写入是缓存写入总量的子集，总量修正后不能留下过大的旧值。
    if let Some(one_hour) = &mut msg.cache_creation_1h_tokens {
        *one_hour = (*one_hour).min(msg.cache_creation_tokens.unwrap_or_default());
    }
    if msg.model == "unknown" {
        // 分叉会复制同一 message.id。空回显只能跟随首次入库的文件，明确回显可独立补全。
        let source = model_hints.map(|h| h.source.as_str());
        if let Some(row) = stored
            .as_ref()
            .filter(|r| r.model_hint_source.as_deref() != source)
        {
            msg.model_hint_source.clone_from(&row.model_hint_source);
            if !is_placeholder_session_model(&row.model) {
                msg.model.clone_from(&row.model);
            }
        } else if let Some(hints) = model_hints {
            msg.model_hint_source = Some(hints.source.clone());
            if let Some(model) = hints.unique() {
                msg.model = model.to_owned();
            }
        }
    }
    // 路由日志记录的是映射后的上游模型，不能用推断出的客户端名称做去重。
    let dedup_key = DedupKey {
        app_type: "claude",
        data_source: "session_log",
        model: if msg.model_hint_source.is_some() {
            "unknown"
        } else {
            &msg.model
        },
        input_tokens: msg.input_tokens.unwrap_or_default(),
        output_tokens: msg.output_tokens.unwrap_or_default(),
        cache_read_tokens: msg.cache_read_tokens.unwrap_or_default(),
        cache_creation_tokens: msg.cache_creation_tokens.unwrap_or_default(),
        created_at,
    };
    if let Some(stored) = stored {
        return refresh_session_log_entry_on_conn(
            conn,
            request_id,
            &msg,
            timing,
            &stored,
            &dedup_key,
            pricing_cache,
        );
    }
    if has_matching_proxy_usage_log(conn, &dedup_key)? {
        return Ok(SessionRowOutcome::Skipped);
    }

    let [input_cost, output_cost, cache_read_cost, cache_creation_cost, total_cost] =
        session_costs(conn, &msg, pricing_cache);

    let inserted_rows = conn
        .execute(
            "INSERT OR IGNORE INTO proxy_request_logs (
            request_id, provider_id, app_type, model, request_model,
            input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
            input_cost_usd, output_cost_usd, cache_read_cost_usd, cache_creation_cost_usd, total_cost_usd,
            latency_ms, first_token_ms, status_code, error_message, session_id,
            provider_type, is_streaming, cost_multiplier, created_at, data_source, reasoning_effort, model_hint_source,
            cache_creation_1h_tokens
        ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21, ?22, ?23, ?24, ?25, ?26, ?27)",
            rusqlite::params![
                request_id,
                "_session",         // provider_id: 标记为会话来源
                "claude",           // app_type
                msg.model,
                msg.model,          // request_model = model
                dedup_key.input_tokens,
                dedup_key.output_tokens,
                dedup_key.cache_read_tokens,
                dedup_key.cache_creation_tokens,
                input_cost,
                output_cost,
                cache_read_cost,
                cache_creation_cost,
                total_cost,
                timing.map_or(0, |t| t.latency_ms), // latency_ms: 按时间戳估算，0 = 没有计时
                timing.and_then(|t| t.first_token_ms), // first_token_ms: 按时间戳估算，推不出来为 NULL
                200i64,             // status_code: 会话日志中的请求只要产生计费 token 即视为成功
                Option::<String>::None, // error_message
                msg.session_id,
                Some("session_log"), // provider_type
                1i64,               // is_streaming: Claude Code 通常使用流式
                "1.0",              // cost_multiplier
                created_at,
                "session_log",      // data_source
                msg.reasoning_effort,
                msg.model_hint_source,
                msg.cache_creation_1h_tokens.unwrap_or_default(),
            ],
        )
        .map_err(|e| AppError::Database(format!("插入会话日志失败: {e}")))?;
    if inserted_rows > 0 {
        Database::apply_session_peak_pricing(conn, request_id, &msg.model, None, None)?;
    }

    Ok(if inserted_rows > 0 {
        SessionRowOutcome::Inserted
    } else {
        SessionRowOutcome::Skipped
    })
}

/// 从 model_pricing 表查找模型定价（支持模糊匹配）
fn find_model_pricing_for_session(
    conn: &rusqlite::Connection,
    model_id: &str,
) -> Option<ModelPricing> {
    find_model_pricing(conn, model_id)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pricing_test_message(model: &str) -> ParsedAssistantUsage {
        ParsedAssistantUsage {
            message_id: "pricing-test".to_string(),
            model: model.to_string(),
            model_hint_source: None,
            input_tokens: Some(100),
            output_tokens: Some(20),
            cache_read_tokens: Some(10),
            cache_creation_tokens: Some(5),
            cache_creation_1h_tokens: Some(2),
            stop_reason: Some("end_turn".to_string()),
            timestamp: Some("2026-06-07T13:01:23Z".to_string()),
            session_id: Some("pricing-session".to_string()),
            reasoning_effort: None,
        }
    }

    fn seed_test_pricing(conn: &rusqlite::Connection, model: &str, factor: u32) {
        conn.execute(
            "INSERT OR REPLACE INTO model_pricing (
                model_id, display_name, input_cost_per_million, output_cost_per_million,
                cache_read_cost_per_million, cache_creation_cost_per_million
             ) VALUES (?1, ?1, ?2, ?3, ?4, ?5)",
            rusqlite::params![
                model,
                factor.to_string(),
                (2 * factor).to_string(),
                (3 * factor).to_string(),
                (4 * factor).to_string(),
            ],
        )
        .unwrap();
    }

    fn assert_test_costs(costs: &[String; 5], factor: u32, output_tokens: u32) {
        let output = Decimal::from(output_tokens * 2 * factor) / Decimal::from(1_000_000);
        let expected = [
            Decimal::new(100 * i64::from(factor), 6),
            output,
            Decimal::new(30 * i64::from(factor), 6),
            // 3 five-minute tokens + 2 one-hour tokens at 1.6x the write rate.
            Decimal::new(248 * i64::from(factor), 7),
            Decimal::new(1548 * i64::from(factor), 7) + output,
        ];
        let actual: [Decimal; 5] = std::array::from_fn(|index| costs[index].parse().unwrap());
        assert_eq!(actual, expected);
    }

    #[test]
    fn parallel_sync_steps_share_one_snapshot_and_merge_failures() {
        use std::sync::{Condvar, Mutex};
        static GATE: (Mutex<usize>, Condvar) = (Mutex::new(0), Condvar::new());
        fn scanner(db: &Database, cursors: &SyncCursors) -> Result<SessionSyncResult, AppError> {
            assert_eq!(cursors.len(), 1);
            assert!(cursors.contains_key("seed"));
            // If the second worker reloads cursors instead of sharing the first
            // snapshot it will see this new key.
            update_sync_state(db, "written-during-pass", 1, 1)?;
            let (lock, wake) = &GATE;
            let mut ready = lock.lock().unwrap();
            *ready += 1;
            wake.notify_all();
            let (ready, timeout) = wake
                .wait_timeout_while(ready, std::time::Duration::from_secs(5), |n| *n < 2)
                .unwrap();
            assert!(!timeout.timed_out(), "session scanners ran serially");
            assert_eq!(*ready, 2);
            Ok(SessionSyncResult {
                imported: 2,
                files_scanned: 1,
                ..Default::default()
            })
        }
        let db = Database::memory().unwrap();
        update_sync_state(&db, "seed", 1, 1).unwrap();
        let result = run_sync_steps(
            &db,
            &[
                ("a", scanner),
                ("b", scanner),
                ("broken", |_, _| {
                    Err(AppError::Message("fixture failure".into()))
                }),
            ],
        );
        assert_eq!(result.imported, 4);
        assert_eq!(result.files_scanned, 2);
        assert_eq!(result.errors.len(), 1);
        assert!(result.errors[0].contains("broken"));
    }

    #[test]
    fn unreadable_cursor_table_aborts_before_starting_any_scanner() {
        let db = Database::memory().unwrap();
        db.conn
            .lock()
            .unwrap()
            .execute("DROP TABLE session_log_sync", [])
            .unwrap();
        let result = run_sync_steps(
            &db,
            &[("must not run", |_, _| panic!("cursor load failed"))],
        );
        assert_eq!(result.imported, 0);
        assert_eq!(result.errors.len(), 1);
        assert!(result.errors[0].contains("预取同步游标失败"));
    }

    #[test]
    fn test_transaction_pricing_cache_reuses_hits_misses_and_streamed_updates(
    ) -> Result<(), AppError> {
        let db = Database::memory()?;
        let conn = lock_conn!(db.conn);
        let tx = conn.unchecked_transaction()?;
        let models = [
            "pricing-model-a",
            "pricing-model-b",
            "pricing-model-missing",
        ];
        seed_test_pricing(&tx, models[0], 1);
        seed_test_pricing(&tx, models[1], 2);
        let mut cache = SessionPricingCache::default();
        let mut uncached_lookups = 0;

        for index in 0..100 {
            for (model_index, model) in models.iter().enumerate() {
                let msg = pricing_test_message(model);
                // A fresh cache per response reproduces the old lookup frequency.
                let mut uncached = SessionPricingCache::default();
                let expected = session_costs(&tx, &msg, &mut uncached);
                uncached_lookups += uncached.lookup_count;
                if model_index < 2 {
                    assert_test_costs(
                        &expected,
                        model_index as u32 + 1,
                        msg.output_tokens.unwrap(),
                    );
                } else {
                    assert_eq!(expected, std::array::from_fn(|_| "0".to_string()));
                }
                let id = format!("session:pricing-{model_index}-{index}");
                assert_eq!(
                    upsert_session_log_entry_on_conn(&tx, &id, msg, None, None, true, &mut cache)?,
                    SessionRowOutcome::Inserted
                );
                let stored: [String; 5] = tx.query_row(
                    "SELECT input_cost_usd, output_cost_usd, cache_read_cost_usd,
                            cache_creation_cost_usd, total_cost_usd
                     FROM proxy_request_logs WHERE request_id = ?1",
                    [&id],
                    |row| {
                        Ok([
                            row.get(0)?,
                            row.get(1)?,
                            row.get(2)?,
                            row.get(3)?,
                            row.get(4)?,
                        ])
                    },
                )?;
                assert_eq!(stored, expected);
            }
        }
        assert_eq!(uncached_lookups, 300);
        assert_eq!(cache.lookup_count, 3);

        // Completing a partial reply shares the same model lookup with inserts.
        let mut completed = pricing_test_message(models[0]);
        completed.output_tokens = Some(40);
        assert_eq!(
            upsert_session_log_entry_on_conn(
                &tx,
                "session:pricing-0-0",
                completed,
                None,
                None,
                false,
                &mut cache,
            )?,
            SessionRowOutcome::Updated
        );
        let total: String = tx.query_row(
            "SELECT total_cost_usd FROM proxy_request_logs WHERE request_id = ?1",
            ["session:pricing-0-0"],
            |row| row.get(0),
        )?;
        assert_eq!(total.parse::<Decimal>().unwrap(), Decimal::new(2348, 7));
        assert_eq!(cache.lookup_count, 3);
        tx.commit()?;
        Ok(())
    }

    #[test]
    fn test_new_transaction_observes_updated_and_previously_missing_pricing() -> Result<(), AppError>
    {
        let db = Database::memory()?;
        let conn = lock_conn!(db.conn);
        let priced = pricing_test_message("pricing-model-existing");
        let missing = pricing_test_message("pricing-model-new");
        seed_test_pricing(&conn, &priced.model, 1);
        {
            let tx = conn.unchecked_transaction()?;
            let mut cache = SessionPricingCache::default();
            for _ in 0..2 {
                assert_test_costs(&session_costs(&tx, &priced, &mut cache), 1, 20);
                assert_eq!(
                    session_costs(&tx, &missing, &mut cache),
                    std::array::from_fn(|_| "0".to_string())
                );
            }
            assert_eq!(cache.lookup_count, 2);
            tx.commit()?;
        }
        seed_test_pricing(&conn, &priced.model, 2);
        seed_test_pricing(&conn, &missing.model, 3);
        {
            let tx = conn.unchecked_transaction()?;
            let mut cache = SessionPricingCache::default();
            assert_test_costs(&session_costs(&tx, &priced, &mut cache), 2, 20);
            assert_test_costs(&session_costs(&tx, &missing, &mut cache), 3, 20);
            assert_eq!(cache.lookup_count, 2);
            tx.commit()?;
        }
        Ok(())
    }

    #[test]
    fn sync_result_notification_is_coalesced_to_one_call() {
        crate::usage_events::take_test_notify_count();
        notify_sync_result(&SessionSyncResult::default());
        let result = SessionSyncResult {
            imported: 25,
            ..SessionSyncResult::default()
        };
        notify_sync_result(&result);
        assert_eq!(crate::usage_events::take_test_notify_count(), 1);
    }

    #[test]
    fn last_sync_completed_at_only_moves_forward() {
        // 别的测试会跑 sync_all_unlocked 记下「现在」，这里用一小时后的时间避开它们
        let later = chrono::Utc::now().timestamp_millis() + 3_600_000;
        record_sync_completed(later);
        assert_eq!(last_sync_completed_at(), Some(later));

        record_sync_completed(later - 1_000);
        assert_eq!(last_sync_completed_at(), Some(later));
    }

    #[tokio::test]
    async fn session_sync_mutex_serializes_callers() {
        let first = session_sync_mutex().lock().await;
        assert!(session_sync_mutex().try_lock().is_err());
        drop(first);
        assert!(session_sync_mutex().try_lock().is_ok());
    }

    #[test]
    fn test_parse_usage_from_jsonl_line() {
        let line = r#"{"type":"assistant","message":{"id":"msg_test123","model":"claude-opus-4-6","usage":{"input_tokens":3,"output_tokens":150,"cache_read_input_tokens":5000,"cache_creation_input_tokens":10000},"stop_reason":"end_turn"},"timestamp":"2026-04-05T12:00:00Z","sessionId":"session-abc"}"#;

        let value: serde_json::Value = serde_json::from_str(line).unwrap();
        assert_eq!(
            value.get("type").and_then(|t| t.as_str()),
            Some("assistant")
        );

        let message = value.get("message").unwrap();
        let usage = message.get("usage").unwrap();

        assert_eq!(usage.get("input_tokens").unwrap().as_u64().unwrap(), 3);
        assert_eq!(usage.get("output_tokens").unwrap().as_u64().unwrap(), 150);
        assert_eq!(
            usage
                .get("cache_read_input_tokens")
                .unwrap()
                .as_u64()
                .unwrap(),
            5000
        );
        assert_eq!(
            usage
                .get("cache_creation_input_tokens")
                .unwrap()
                .as_u64()
                .unwrap(),
            10000
        );
        assert_eq!(
            message.get("stop_reason").unwrap().as_str().unwrap(),
            "end_turn"
        );
    }

    #[test]
    fn test_dedup_by_message_id() {
        // 同一个 message.id 有多条，应该取 stop_reason 有值的那条
        let mut messages: HashMap<String, ParsedAssistantUsage> = HashMap::new();

        // 中间条目（无 stop_reason）
        let intermediate = ParsedAssistantUsage {
            reasoning_effort: None,
            model_hint_source: None,
            message_id: "msg_1".to_string(),
            model: "claude-opus-4-6".to_string(),
            input_tokens: Some(3),
            output_tokens: Some(26),
            cache_read_tokens: Some(5000),
            cache_creation_tokens: Some(10000),
            cache_creation_1h_tokens: Some(0),
            stop_reason: None,
            timestamp: Some("2026-04-05T12:00:00Z".to_string()),
            session_id: None,
        };
        messages.insert("msg_1".to_string(), intermediate);

        // 最终条目（有 stop_reason）
        let final_entry = ParsedAssistantUsage {
            reasoning_effort: None,
            model_hint_source: None,
            message_id: "msg_1".to_string(),
            model: "claude-opus-4-6".to_string(),
            input_tokens: Some(3),
            output_tokens: Some(1349),
            cache_read_tokens: Some(5000),
            cache_creation_tokens: Some(10000),
            cache_creation_1h_tokens: Some(0),
            stop_reason: Some("end_turn".to_string()),
            timestamp: Some("2026-04-05T12:00:00Z".to_string()),
            session_id: None,
        };

        // 应该替换
        let should_replace = final_entry.stop_reason.is_some()
            && messages.get("msg_1").unwrap().stop_reason.is_none();
        assert!(should_replace);

        messages.insert("msg_1".to_string(), final_entry);
        assert_eq!(messages.get("msg_1").unwrap().output_tokens, Some(1349));
    }

    #[test]
    fn test_insert_claude_session_skips_matching_proxy_log() -> Result<(), AppError> {
        let db = Database::memory()?;
        {
            let conn = lock_conn!(db.conn);
            conn.execute(
                "INSERT INTO proxy_request_logs (
                    request_id, provider_id, app_type, model, request_model,
                    input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
                    total_cost_usd, latency_ms, status_code, created_at, data_source
                ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
                rusqlite::params![
                    "proxy-different-id",
                    "openai-compatible",
                    "claude",
                    "claude-sonnet-4-5",
                    "claude-sonnet-4-5",
                    100,
                    20,
                    10,
                    5,
                    "0.10",
                    100,
                    200,
                    1000,
                    "proxy"
                ],
            )?;
        }

        let msg = ParsedAssistantUsage {
            reasoning_effort: None,
            model_hint_source: None,
            message_id: "msg_1".to_string(),
            model: "claude-sonnet-4-5".to_string(),
            input_tokens: Some(100),
            output_tokens: Some(20),
            cache_read_tokens: Some(10),
            cache_creation_tokens: Some(5),
            cache_creation_1h_tokens: Some(0),
            stop_reason: Some("end_turn".to_string()),
            timestamp: Some("1970-01-01T00:16:45Z".to_string()),
            session_id: Some("session-1".to_string()),
        };

        let outcome = {
            let conn = lock_conn!(db.conn);
            upsert_session_log_entry_on_conn(
                &conn,
                "session:msg_1",
                msg,
                None,
                None,
                true,
                &mut SessionPricingCache::default(),
            )?
        };
        assert_eq!(outcome, SessionRowOutcome::Skipped);

        let conn = lock_conn!(db.conn);
        let count: i64 = conn.query_row("SELECT COUNT(*) FROM proxy_request_logs", [], |row| {
            row.get(0)
        })?;
        assert_eq!(count, 1);

        Ok(())
    }

    #[test]
    fn test_insert_claude_session_skips_matching_proxy_log_via_request_model(
    ) -> Result<(), AppError> {
        let db = Database::memory()?;
        {
            let conn = lock_conn!(db.conn);
            conn.execute(
                "INSERT INTO proxy_request_logs (
                    request_id, provider_id, app_type, model, request_model,
                    input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
                    total_cost_usd, latency_ms, status_code, created_at, data_source
                ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
                rusqlite::params![
                    "proxy-rewritten-model-id",
                    "cpa-provider",
                    "claude",
                    "grok-4.5-build-free",
                    "claude-fable-5",
                    100,
                    20,
                    10,
                    5,
                    "0.02",
                    100,
                    200,
                    1000,
                    "proxy"
                ],
            )?;
        }

        // 响应 model 被代理回写为客户端请求模型后，Claude Code jsonl 记录的是 claude-fable-5
        let msg = ParsedAssistantUsage {
            message_id: "msg_rewritten_1".to_string(),
            model_hint_source: None,
            model: "claude-fable-5".to_string(),
            input_tokens: Some(100),
            output_tokens: Some(20),
            cache_read_tokens: Some(10),
            cache_creation_tokens: Some(5),
            cache_creation_1h_tokens: Some(0),
            stop_reason: Some("end_turn".to_string()),
            reasoning_effort: None,
            timestamp: Some("1970-01-01T00:16:45Z".to_string()),
            session_id: Some("session-1".to_string()),
        };

        let outcome = {
            let conn = lock_conn!(db.conn);
            upsert_session_log_entry_on_conn(
                &conn,
                "session:msg_rewritten_1",
                msg,
                None,
                None,
                true,
                &mut SessionPricingCache::default(),
            )?
        };
        assert_eq!(outcome, SessionRowOutcome::Skipped);

        let conn = lock_conn!(db.conn);
        let count: i64 = conn.query_row("SELECT COUNT(*) FROM proxy_request_logs", [], |row| {
            row.get(0)
        })?;
        assert_eq!(count, 1);

        Ok(())
    }

    #[test]
    fn test_collect_jsonl_files_includes_subagents() {
        let tmp = std::env::temp_dir().join(format!("cc-switch-test-{}", uuid::Uuid::new_v4()));
        let project = tmp.join("project");
        let session_dir = project.join("test-session");
        let subagents_dir = session_dir.join("subagents");
        fs::create_dir_all(&subagents_dir).unwrap();

        fs::write(project.join("main.jsonl"), "{}").unwrap();
        fs::write(subagents_dir.join("agent-abc.jsonl"), "{}").unwrap();

        let files = collect_jsonl_files(&tmp);
        assert_eq!(files.len(), 2);
        let paths: Vec<String> = files
            .iter()
            .map(|p| p.to_string_lossy().to_string())
            .collect();
        assert!(paths.iter().any(|p| p.contains("main.jsonl")));
        assert!(paths.iter().any(|p| p.contains("agent-abc.jsonl")));

        fs::remove_dir_all(&tmp).ok();
    }

    #[test]
    fn test_collect_jsonl_files_includes_workflow_subagents() {
        // Claude Code Workflow 把子 agent transcript 嵌在
        // 项目/SESSION_ID/subagents/workflows/wf_<ID>/ 下，比普通子 agent 深一层。
        let tmp = std::env::temp_dir().join(format!("cc-switch-test-{}", uuid::Uuid::new_v4()));
        let project = tmp.join("project");
        let session_dir = project.join("test-session");
        let subagents_dir = session_dir.join("subagents");
        let wf_dir = subagents_dir.join("workflows").join("wf_test123");
        fs::create_dir_all(&wf_dir).unwrap();

        fs::write(project.join("main.jsonl"), "{}").unwrap();
        fs::write(subagents_dir.join("agent-plain.jsonl"), "{}").unwrap();
        fs::write(wf_dir.join("agent-wf.jsonl"), "{}").unwrap();
        // journal.jsonl 也会被收集，但解析时因无 assistant 行而产出 0 条
        fs::write(wf_dir.join("journal.jsonl"), "{}").unwrap();

        let files = collect_jsonl_files(&tmp);
        let paths: Vec<String> = files
            .iter()
            .map(|p| p.to_string_lossy().to_string())
            .collect();

        // 主会话 + 普通子 agent + Workflow 子 agent(agent-wf + journal) = 4
        assert_eq!(files.len(), 4);
        assert!(paths.iter().any(|p| p.contains("main.jsonl")));
        assert!(paths.iter().any(|p| p.contains("agent-plain.jsonl")));
        assert!(
            paths.iter().any(|p| p.contains("agent-wf.jsonl")),
            "Workflow 子 agent transcript 必须被收集"
        );

        fs::remove_dir_all(&tmp).ok();
    }

    /// 构造一行带计费 token 的 assistant JSONL
    fn assistant_line(msg_id: &str, output_tokens: u32) -> String {
        format!(
            r#"{{"type":"assistant","message":{{"id":"{msg_id}","model":"claude-opus-4-8","usage":{{"input_tokens":10,"output_tokens":{output_tokens},"cache_read_input_tokens":100,"cache_creation_input_tokens":50}},"stop_reason":"end_turn"}},"timestamp":"2026-06-07T13:01:23Z","sessionId":"session-x"}}"#
        )
    }

    fn byte_cursor(db: &Database, path: &Path) -> Option<i64> {
        load_sync_cursors(db)
            .unwrap()
            .get(path.to_string_lossy().as_ref())
            .and_then(|c| c.last_byte_offset)
    }

    fn sync_with_cursor(db: &Database, path: &Path) -> Result<ClaudeFileSync, AppError> {
        let cursors = load_sync_cursors(db)?;
        let cursor = cursors.get(path.to_string_lossy().as_ref()).cloned();
        sync_single_file(db, path, cursor.as_ref())
    }

    fn bump_mtime(path: &Path) {
        // 测试内两次写入可能落在文件系统 mtime 精度的同一 tick 里，
        // 显式后移 mtime 确保第二轮扫描不被 mtime 门挡住
        let later = SystemTime::now() + std::time::Duration::from_secs(2);
        let file = fs::OpenOptions::new().append(true).open(path).unwrap();
        file.set_times(fs::FileTimes::new().set_modified(later))
            .unwrap();
    }

    #[test]
    fn test_sync_treats_blank_model_as_unknown_in_mixed_session() -> Result<(), AppError> {
        let db = Database::memory()?;
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("session.jsonl");
        let line = |msg_id: &str, output_tokens: u32, model: &str| {
            assistant_line(msg_id, output_tokens).replace("claude-opus-4-8", model)
        };
        // 路由服务已经记过 "routed" 这次请求，空模型名的会话行不能再记一遍
        {
            let conn = lock_conn!(db.conn);
            conn.execute(
                "INSERT INTO proxy_request_logs (
                    request_id, provider_id, app_type, model, request_model,
                    input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
                    total_cost_usd, latency_ms, status_code, created_at, data_source
                ) VALUES ('proxy-id', 'p1', 'claude', 'glm-5.3', 'claude-sonnet-5',
                    10, 40, 100, 50, '0.10', 100, 200, ?1, 'proxy')",
                [parse_timestamp_millis("2026-06-07T13:01:23Z").unwrap() / 1000],
            )?;
        }
        fs::write(
            &file,
            format!(
                "{}\n{}\n{}\n{}\n{}\n{}\n",
                line("empty", 10, ""),
                line("blank", 20, "  "),
                line("named", 1, "glm-5.3"),
                line("named", 30, ""),
                line("routed", 40, ""),
                r#"{"type":"cost-state","modelUsage":{"second-model":{}}}"#
            ),
        )
        .unwrap();
        let first = sync_with_cursor(&db, &file)?;
        assert_eq!((first.imported, first.skipped), (3, 1));
        for (id, model) in [
            ("session:empty", "unknown"),
            ("session:blank", "unknown"),
            ("session:named", "glm-5.3"),
        ] {
            let row = db.get_request_detail(id)?.unwrap();
            assert_eq!(row.model, model, "{id}");
            assert_eq!(row.request_model.as_deref(), Some(model), "{id}");
        }
        assert!(db.get_request_detail("session:routed")?.is_none());

        // 升级前按空串入库的行：同一条回复再次出现时仍按 request_id 认出，不会再记一行
        {
            let conn = lock_conn!(db.conn);
            conn.execute(
                "UPDATE proxy_request_logs SET model = '', request_model = ''
                 WHERE request_id = 'session:empty'",
                [],
            )?;
        }
        append_lines(&file, &[line("empty", 10, "")]);
        let second = sync_with_cursor(&db, &file)?;
        assert_eq!((second.imported, second.skipped), (0, 1));
        let conn = lock_conn!(db.conn);
        let count: i64 = conn.query_row("SELECT COUNT(*) FROM proxy_request_logs", [], |row| {
            row.get(0)
        })?;
        assert_eq!(count, 4);
        Ok(())
    }

    #[test]
    fn claude_model_hints_price_new_and_completed_rows() -> Result<(), AppError> {
        let db = Database::memory()?;
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("session.jsonl");
        lock_conn!(db.conn).execute(
            r#"INSERT INTO providers (id, app_type, name, settings_config)
               VALUES ('official', 'claude', 'DeepSeek', '{"url":"https://api.deepseek.com"}')"#,
            [],
        )?;
        let line = |id, output, model: &str| {
            assistant_line(id, output)
                .replace("claude-opus-4-8", model)
                .replace("2026-06-07T13:01:23Z", "2026-12-21T10:00:00+08:00")
        };
        append_lines(&file, &[line("partial", 20, "  ")]);
        sync_with_cursor(&db, &file)?;
        assert_eq!(
            db.get_request_detail("session:partial")?.unwrap().model,
            "unknown"
        );

        // 补全模型时输出量不能倒退，计价和峰谷档位要一起补上。
        let mut partial: serde_json::Value = serde_json::from_str(&line("partial", 5, "")).unwrap();
        partial["message"]["usage"] = serde_json::json!({"output_tokens":5});
        append_lines(
            &file,
            &[
                partial.to_string(),
                line("new", 20, "<synthetic>"),
                r#"{"type":"cost-state","modelUsage":{"deepseek-v4.1-flash[1M]":{},"null":{}}}"#
                    .into(),
            ],
        );
        assert_eq!(sync_with_cursor(&db, &file)?.imported, 2);
        for id in ["partial", "new"] {
            let (output, cost, _) = stored_row(&db, id).unwrap();
            assert_eq!(output, 20);
            assert!(cost.parse::<Decimal>().unwrap() > Decimal::ZERO);
            let row = db.get_request_detail(&format!("session:{id}"))?.unwrap();
            assert_eq!(
                (
                    row.input_tokens,
                    row.cache_read_tokens,
                    row.cache_creation_tokens
                ),
                (10, 100, 50)
            );
            assert_eq!(row.model, "deepseek-v4.1-flash");
            assert_eq!(row.request_model.as_deref(), Some(row.model.as_str()));
            assert_eq!(row.pricing_tier.as_deref(), Some("peak"));
        }
        let cursor = &load_sync_cursors(&db)?[file.to_string_lossy().as_ref()];
        assert!(cursor.reasoning_effort_synced);
        append_lines(
            &file,
            &[
                line("explicit", 25, "DeepSeek-V4.1-Flash"),
                line("continued", 30, "NONE"),
            ],
        );
        sync_with_cursor(&db, &file)?;
        assert_eq!(
            db.get_request_detail("session:continued")?.unwrap().model,
            "deepseek-v4.1-flash"
        );

        // 与上轮前缀冲突后，不能仅凭这一轮的唯一模型推断。
        append_lines(
            &file,
            &[
                line("other", 40, "other-model"),
                line("continued", 45, ""),
                line("explicit", 50, "other-model"),
            ],
        );
        sync_with_cursor(&db, &file)?;
        let mixed = db.get_request_detail("session:continued")?.unwrap();
        assert_eq!(mixed.model, "unknown");
        assert_eq!(mixed.pricing_tier, None);
        assert_eq!(mixed.total_cost_usd, "0");
        assert_eq!(
            db.get_request_detail("session:explicit")?.unwrap().model,
            "DeepSeek-V4.1-Flash"
        );
        Ok(())
    }

    #[test]
    fn claude_model_hints_do_not_weaken_proxy_dedup() -> Result<(), AppError> {
        use crate::services::usage_stats::{effective_usage_log_filter, LogFilters};
        let db = Database::memory()?;
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("session.jsonl");
        let blank = |id, output| assistant_line(id, output).replace("claude-opus-4-8", "");
        append_lines(
            &file,
            &[
                assistant_line("named", 1),
                blank("before", 20),
                blank("partial", 1),
            ],
        );
        sync_with_cursor(&db, &file)?;
        assert_eq!(
            db.get_request_detail("session:before")?.unwrap().model,
            "claude-opus-4-8"
        );

        // 同一条代理记录在首次导入后、末块导入前到达，真实名称与推断名称均不匹配。
        lock_conn!(db.conn).execute(
            "INSERT INTO proxy_request_logs (
                request_id, provider_id, app_type, model, request_model,
                input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
                latency_ms, status_code, created_at, data_source
             ) VALUES ('proxy-id', 'p', 'claude', 'glm-5.3', 'client-alias',
                       10, 20, 100, 50, 100, 200, ?1, 'proxy')",
            [parse_timestamp_millis("2026-06-07T13:01:23Z").unwrap() / 1000],
        )?;
        append_lines(
            &file,
            &[blank("after", 20), blank("partial", 20), blank("named", 20)],
        );
        sync_with_cursor(&db, &file)?;
        assert!(stored_row(&db, "partial").is_none());
        assert!(stored_row(&db, "after").is_none());
        assert_eq!(stored_row(&db, "named").unwrap().0, 20);
        let logs = db.get_request_logs(&LogFilters::default(), 0, 10)?;
        assert_eq!(logs.total, 2);
        assert!(logs
            .data
            .iter()
            .any(|row| row.request_id == "session:named"));
        let filter = effective_usage_log_filter("l");
        let count: i64 = lock_conn!(db.conn).query_row(
            &format!("SELECT COUNT(*) FROM proxy_request_logs l WHERE {filter}"),
            [],
            |row| row.get(0),
        )?;
        assert_eq!(count, 2);
        Ok(())
    }

    #[test]
    fn late_model_hints_reprice_only_retained_missing_rows_from_the_same_file(
    ) -> Result<(), AppError> {
        let db = Database::memory()?;
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("session.jsonl");
        let sibling = dir.path().join("subagent.jsonl");
        // 子代理共享 sessionId，不能借用父文件的模型。
        let blank = |id| assistant_line(id, 20).replace("claude-opus-4-8", "");
        append_lines(&sibling, &[blank("sibling")]);
        sync_with_cursor(&db, &sibling)?;
        let mut pending: serde_json::Value = serde_json::from_str(&blank("pending")).unwrap();
        pending["message"]["usage"]["cache_creation"] =
            serde_json::json!({"ephemeral_1h_input_tokens": 20});
        append_lines(
            &file,
            &[pending.to_string(), blank("confirmed"), blank("pruned")],
        );
        sync_with_cursor(&db, &file)?;
        lock_conn!(db.conn).execute(
            "DELETE FROM proxy_request_logs WHERE request_id = 'session:pruned'",
            [],
        )?;

        append_lines(
            &file,
            &[r#"{"type":"cost-state","modelUsage":{"claude-opus-4-8[1m]":{}}}"#.into()],
        );
        assert_eq!(sync_with_cursor(&db, &file)?.imported, 2);
        let row = db.get_request_detail("session:pending")?.unwrap();
        assert_eq!(row.model, "claude-opus-4-8");
        // 30 个 5 分钟写入和 20 个 1 小时写入，分别按 $6.25/M 和 $10/M 计费。
        assert_eq!(
            row.cache_creation_cost_usd.parse::<Decimal>().unwrap(),
            Decimal::new(3875, 7)
        );
        assert_eq!(
            db.get_request_detail("session:sibling")?.unwrap().model,
            "unknown"
        );
        assert!(stored_row(&db, "pruned").is_none());

        // 同一回复后来明确给出模型，后续文件级冲突不能撤销它。
        append_lines(&file, &[assistant_line("confirmed", 20)]);
        sync_with_cursor(&db, &file)?;
        append_lines(
            &file,
            &[r#"{"type":"cost-state","modelUsage":{"claude-opus-4-8":{},"glm-5.3":{}}}"#.into()],
        );
        assert_eq!(sync_with_cursor(&db, &file)?.imported, 1);
        let row = db.get_request_detail("session:pending")?.unwrap();
        assert_eq!(row.model, "unknown");
        assert_eq!(row.request_model.as_deref(), Some("unknown"));
        assert_eq!(row.total_cost_usd, "0");
        let confirmed = db.get_request_detail("session:confirmed")?.unwrap();
        assert_eq!(confirmed.model, "claude-opus-4-8");
        assert!(confirmed.total_cost_usd.parse::<Decimal>().unwrap() > Decimal::ZERO);
        Ok(())
    }

    #[test]
    fn inferred_model_peak_pricing_uses_the_request_start_across_syncs() -> Result<(), AppError> {
        let hints = r#"{"type":"cost-state","modelUsage":{"deepseek-v4.1-flash":{}}}"#;
        for (start, early_hint, expected) in [
            ("2026-12-21T09:00:10+08:00", false, "peak"),
            ("2026-12-21T08:59:50+08:00", true, "off_peak"),
        ] {
            let db = Database::memory()?;
            lock_conn!(db.conn).execute(
                r#"INSERT INTO providers (id, app_type, name, settings_config)
                   VALUES ('official', 'claude', 'DeepSeek', '{"url":"https://api.deepseek.com"}')"#,
                [],
            )?;
            let dir = tempfile::tempdir().unwrap();
            let file = dir.path().join("session.jsonl");
            let block = |n: u8, time, output, done| {
                assistant_block_with("stream", n + 2, n + 1, u32::from(n), time, output, done)
                    .replace("claude-opus-4-8", "")
            };
            if early_hint {
                append_lines(&file, &[hints.into()]);
            }
            append_lines(
                &file,
                &[
                    chain_line("user", 1, None, start),
                    block(0, "2026-12-21T09:00:15+08:00", 1, false),
                ],
            );
            sync_with_cursor(&db, &file)?;
            append_lines(&file, &[block(1, "2026-12-21T09:00:45+08:00", 500, true)]);
            sync_with_cursor(&db, &file)?;
            if !early_hint {
                append_lines(&file, &[hints.into()]);
                sync_with_cursor(&db, &file)?;
            }
            let row = db.get_request_detail("session:stream")?.unwrap();
            assert_eq!(row.pricing_tier.as_deref(), Some(expected));
        }
        Ok(())
    }

    #[test]
    fn forked_session_cannot_take_over_a_copied_reply() -> Result<(), AppError> {
        let db = Database::memory()?;
        let dir = tempfile::tempdir().unwrap();
        let original = dir.path().join("original.jsonl");
        let fork = dir.path().join("fork.jsonl");
        let blank = assistant_line("shared", 20).replace("claude-opus-4-8", "");
        let row = || db.get_request_detail("session:shared").unwrap().unwrap();
        append_lines(
            &original,
            &[
                blank.clone(),
                r#"{"type":"cost-state","modelUsage":{"glm-5.3":{}}}"#.into(),
            ],
        );
        sync_with_cursor(&db, &original)?;
        let before = row();
        assert_eq!(before.model, "glm-5.3");

        // 续聊先复制历史，随后才用另一个模型发请求。两次同步都不能改写原请求。
        append_lines(&fork, std::slice::from_ref(&blank));
        sync_with_cursor(&db, &fork)?;
        assert_eq!(row().model, before.model);
        append_lines(&fork, &[blank.clone(), assistant_line("other", 30)]);
        sync_with_cursor(&db, &fork)?;
        assert_eq!(row().model, before.model);
        assert_eq!(row().total_cost_usd, before.total_cost_usd);

        // 只有原文件的线索能撤回推断。分叉里的明确回显仍可补全这条回复。
        append_lines(&original, &[assistant_line("conflict", 30)]);
        sync_with_cursor(&db, &original)?;
        assert_eq!(row().model, "unknown");
        append_lines(&fork, &[blank]);
        sync_with_cursor(&db, &fork)?;
        assert_eq!(row().model, "unknown");
        append_lines(&fork, &[assistant_line("shared", 20)]);
        sync_with_cursor(&db, &fork)?;
        assert_eq!(row().model, "claude-opus-4-8");
        assert!(row().total_cost_usd.parse::<Decimal>().unwrap() > Decimal::ZERO);
        Ok(())
    }

    #[test]
    fn replaced_file_cannot_reprice_previous_missing_rows() -> Result<(), AppError> {
        let db = Database::memory()?;
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("session.jsonl");
        append_lines(
            &file,
            &[assistant_line("old", 20).replace("claude-opus-4-8", "")],
        );
        sync_with_cursor(&db, &file)?;
        fs::write(&file, "").unwrap();
        bump_mtime(&file);
        assert!(sync_with_cursor(&db, &file)?.pinned_rewrite.is_some());
        append_lines(&file, &[assistant_line("new", 20)]);
        assert_eq!(sync_with_cursor(&db, &file)?.imported, 1);
        assert_eq!(
            db.get_request_detail("session:old")?.unwrap().model,
            "unknown"
        );
        Ok(())
    }

    #[test]
    fn claude_model_hints_never_guess_from_an_incomplete_prefix() -> Result<(), AppError> {
        let db = Database::memory()?;
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("session.jsonl");
        append_lines(&file, &[assistant_line("old", 1)]);
        sync_with_cursor(&db, &file)?;
        // 旧版本的字节游标没有线索；模拟明细已汇总，不能从头重导。
        lock_conn!(db.conn).execute_batch(
            "UPDATE session_log_sync SET model_hints = NULL;
             DELETE FROM proxy_request_logs;",
        )?;
        append_lines(
            &file,
            &[
                assistant_line("second", 2).replace("claude-opus-4-8", "another"),
                assistant_line("blank", 3).replace("claude-opus-4-8", ""),
            ],
        );
        assert_eq!(sync_with_cursor(&db, &file)?.imported, 2);
        assert!(stored_row(&db, "old").is_none());
        assert_eq!(
            db.get_request_detail("session:blank")?.unwrap().model,
            "unknown"
        );
        assert!(load_sync_cursors(&db)?[file.to_string_lossy().as_ref()]
            .model_hints
            .is_none());
        Ok(())
    }

    #[test]
    fn test_claude_reasoning_effort_per_request_and_streaming_blocks() -> Result<(), AppError> {
        let db = Database::memory()?;
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("session.jsonl");
        let mut first: serde_json::Value = serde_json::from_str(&assistant_line("a", 1)).unwrap();
        first["effort"] = serde_json::json!("high");
        first["perTurnEffort"] = serde_json::json!("max");
        first["message"]["stop_reason"] = serde_json::Value::Null;
        fs::write(
            &file,
            format!(
                "{first}\n{}\n{}\n",
                assistant_line("a", 20),
                assistant_line("b", 30)
            ),
        )
        .unwrap();
        assert_eq!(sync_with_cursor(&db, &file)?.imported, 2);
        let a = db.get_request_detail("session:a")?.unwrap();
        assert_eq!(a.reasoning_effort.as_deref(), Some("max"));
        assert_eq!(a.output_tokens, 20);
        assert_eq!(
            db.get_request_detail("session:b")?
                .unwrap()
                .reasoning_effort,
            None
        );

        // 同一请求稍后补元数据，即使 tokens 不增长也应补录并刷新 UI。
        let mut last: serde_json::Value = serde_json::from_str(&assistant_line("b", 30)).unwrap();
        last["effort"] = serde_json::json!("low");
        last["perTurnEffort"] = serde_json::Value::Null;
        use std::io::Write;
        writeln!(
            fs::OpenOptions::new().append(true).open(&file).unwrap(),
            "{last}"
        )
        .unwrap();
        bump_mtime(&file);
        assert_eq!(sync_with_cursor(&db, &file)?.imported, 1);
        assert_eq!(
            db.get_request_detail("session:b")?
                .unwrap()
                .reasoning_effort
                .as_deref(),
            Some("low")
        );
        assert_eq!(
            claude_reasoning_effort(
                &serde_json::json!({"thinkingMetadata": {"maxThinkingTokens": 10000}, "effort": " "})
            ),
            None
        );
        Ok(())
    }

    #[test]
    fn test_claude_reasoning_effort_backfill_keeps_cursor_and_pruned_rows() -> Result<(), AppError>
    {
        let db = Database::memory()?;
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("session.jsonl");
        let mut lines = Vec::new();
        for id in ["kept", "pruned", "known", "proxy"] {
            let mut value: serde_json::Value =
                serde_json::from_str(&assistant_line(id, 10)).unwrap();
            value["effort"] = serde_json::json!("high");
            lines.push(value.to_string());
        }
        fs::write(&file, format!("{}\n", lines.join("\n"))).unwrap();
        assert_eq!(sync_with_cursor(&db, &file)?.imported, 4);
        let before = db.get_request_detail("session:kept")?.unwrap();
        let cursor = load_sync_cursors(&db)?[file.to_string_lossy().as_ref()].clone();
        {
            let conn = lock_conn!(db.conn);
            conn.execute_batch("UPDATE proxy_request_logs SET reasoning_effort = NULL;
                DELETE FROM proxy_request_logs WHERE request_id = 'session:pruned';
                UPDATE proxy_request_logs SET reasoning_effort = 'low' WHERE request_id = 'session:known';
                UPDATE proxy_request_logs SET data_source = 'proxy' WHERE request_id = 'session:proxy';
                UPDATE session_log_sync SET reasoning_effort_synced = 0;")?;
        }
        for _ in 0..2 {
            assert_eq!(sync_with_cursor(&db, &file)?.imported, 0);
        }
        let after = db.get_request_detail("session:kept")?.unwrap();
        assert_eq!(after.reasoning_effort.as_deref(), Some("high"));
        assert_eq!(after.total_cost_usd, before.total_cost_usd);
        assert_eq!(after.output_tokens, before.output_tokens);
        assert!(db.get_request_detail("session:pruned")?.is_none());
        assert_eq!(
            db.get_request_detail("session:known")?
                .unwrap()
                .reasoning_effort
                .as_deref(),
            Some("low")
        );
        assert_eq!(
            db.get_request_detail("session:proxy")?
                .unwrap()
                .reasoning_effort,
            None
        );
        let after_cursor = load_sync_cursors(&db)?[file.to_string_lossy().as_ref()].clone();
        assert!(after_cursor.reasoning_effort_synced);
        assert_eq!(after_cursor.last_modified, cursor.last_modified);
        assert_eq!(after_cursor.last_byte_offset, cursor.last_byte_offset);
        assert_eq!(
            after_cursor.last_tail_fingerprint,
            cursor.last_tail_fingerprint
        );
        Ok(())
    }

    #[test]
    fn test_incremental_append_advances_byte_cursor() -> Result<(), AppError> {
        let db = Database::memory()?;
        let tmp = std::env::temp_dir().join(format!("cc-switch-test-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&tmp).unwrap();
        let file = tmp.join("session.jsonl");

        fs::write(
            &file,
            format!(
                "{}\n{}\n",
                assistant_line("msg_a", 5),
                assistant_line("msg_b", 6)
            ),
        )
        .unwrap();
        let first = sync_with_cursor(&db, &file)?;
        assert_eq!(first.imported, 2);
        assert!(!first.incomplete_tail);
        let size_after_first = fs::metadata(&file).unwrap().len() as i64;
        assert_eq!(byte_cursor(&db, &file), Some(size_after_first));

        // 追加两行后只导入新增，游标推进到新末尾
        let mut content = fs::read(&file).unwrap();
        content.extend_from_slice(format!("{}\n", assistant_line("msg_c", 7)).as_bytes());
        fs::write(&file, &content).unwrap();
        bump_mtime(&file);
        let second = sync_with_cursor(&db, &file)?;
        assert_eq!((second.imported, second.skipped), (1, 0));
        let size_after_second = fs::metadata(&file).unwrap().len() as i64;
        assert_eq!(byte_cursor(&db, &file), Some(size_after_second));

        fs::remove_dir_all(&tmp).ok();
        Ok(())
    }

    #[test]
    fn test_complete_tail_without_newline_imports_but_holds_cursor() -> Result<(), AppError> {
        // 尾段是完整 JSON 但没有换行符：应当导入（不丢数据），但游标停在
        // 上一个完整行末尾；补全换行后重扫靠 request_id 去重不双算
        let db = Database::memory()?;
        let tmp = std::env::temp_dir().join(format!("cc-switch-test-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&tmp).unwrap();
        let file = tmp.join("session.jsonl");

        let first_line = format!("{}\n", assistant_line("msg_a", 5));
        fs::write(
            &file,
            format!("{first_line}{}", assistant_line("msg_tail", 6)),
        )
        .unwrap();
        let first = sync_with_cursor(&db, &file)?;
        assert_eq!(first.imported, 2, "无换行的完整尾段也必须导入");
        assert!(first.incomplete_tail);
        assert_eq!(
            byte_cursor(&db, &file),
            Some(first_line.len() as i64),
            "游标不得越过未终结的尾段"
        );

        // 补全换行 + 追加新行：尾段被重扫但去重，只导入新行
        let mut content = fs::read(&file).unwrap();
        content.extend_from_slice(format!("\n{}\n", assistant_line("msg_c", 7)).as_bytes());
        fs::write(&file, &content).unwrap();
        bump_mtime(&file);
        let second = sync_with_cursor(&db, &file)?;
        assert_eq!((second.imported, second.skipped), (1, 1));
        assert!(!second.incomplete_tail);

        fs::remove_dir_all(&tmp).ok();
        Ok(())
    }

    #[test]
    fn test_partial_line_completed_later_is_not_lost() -> Result<(), AppError> {
        // 回归（行号游标的数据丢失 bug）：写入方掉在半行时，旧实现把半行
        // 计入行号游标，补全后该行因 line_offset 已计数被永久跳过。字节
        // 游标只推进到最后一个完整行，补全后必须导入
        let db = Database::memory()?;
        let tmp = std::env::temp_dir().join(format!("cc-switch-test-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&tmp).unwrap();
        let file = tmp.join("session.jsonl");

        let first_line = format!("{}\n", assistant_line("msg_a", 5));
        let full_second = assistant_line("msg_partial", 6);
        let (head, rest) = full_second.split_at(full_second.len() / 2);
        fs::write(&file, format!("{first_line}{head}")).unwrap();
        let first = sync_with_cursor(&db, &file)?;
        assert_eq!(first.imported, 1, "半行不可解析，只导入完整行");
        assert!(first.incomplete_tail);
        assert_eq!(byte_cursor(&db, &file), Some(first_line.len() as i64));

        let mut content = fs::read(&file).unwrap();
        content.extend_from_slice(format!("{rest}\n").as_bytes());
        fs::write(&file, &content).unwrap();
        bump_mtime(&file);
        let second = sync_with_cursor(&db, &file)?;
        assert_eq!(second.imported, 1, "补全后的行必须被导入，不得因游标丢失");

        let conn = lock_conn!(db.conn);
        let exists: bool = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM proxy_request_logs WHERE request_id = 'session:msg_partial')",
            [],
            |row| row.get(0),
        )?;
        assert!(exists);
        drop(conn);

        fs::remove_dir_all(&tmp).ok();
        Ok(())
    }

    #[test]
    fn test_truncated_file_pins_cursor_at_eof_without_replay() -> Result<(), AppError> {
        // 文件被外部截断（游标超过新大小）：游标钉到当前 EOF、不重放旧
        // 区间。关键场景：明细已被 rollup_and_prune 剪掉（这里导入后删掉
        // 模拟），request_id 去重失明——若回退从头重扫，截断文件里残留的
        // msg_a 会重导并在下次 rollup 二次累加。代价（刻意）：msg_a 也
        // 不再重放，丢行优于双算
        let db = Database::memory()?;
        let tmp = std::env::temp_dir().join(format!("cc-switch-test-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&tmp).unwrap();
        let file = tmp.join("session.jsonl");

        fs::write(
            &file,
            format!(
                "{}\n{}\n",
                assistant_line("msg_a", 5),
                assistant_line("msg_b", 6)
            ),
        )
        .unwrap();
        assert_eq!(sync_with_cursor(&db, &file)?.imported, 2);

        // 模拟 rollup 剪掉明细
        {
            let conn = lock_conn!(db.conn);
            conn.execute("DELETE FROM proxy_request_logs", [])?;
        }

        fs::write(&file, format!("{}\n", assistant_line("msg_a", 5))).unwrap();
        bump_mtime(&file);
        let rescan = sync_with_cursor(&db, &file)?;
        assert_eq!(
            (rescan.imported, rescan.skipped),
            (0, 0),
            "截断后不重放任何旧区间"
        );
        assert_eq!(
            rescan.pinned_rewrite,
            Some("截断"),
            "永久跳过必须上报，不得静默成功"
        );
        let size = fs::metadata(&file).unwrap().len() as i64;
        assert_eq!(byte_cursor(&db, &file), Some(size), "游标钉在当前 EOF");
        {
            let conn = lock_conn!(db.conn);
            let rows: i64 =
                conn.query_row("SELECT COUNT(*) FROM proxy_request_logs", [], |r| r.get(0))?;
            assert_eq!(rows, 0, "已剪明细不得被重导");
        }

        // 钉住后追加恢复正常增量
        let mut content = fs::read(&file).unwrap();
        content.extend_from_slice(format!("{}\n", assistant_line("msg_c", 7)).as_bytes());
        fs::write(&file, &content).unwrap();
        bump_mtime(&file);
        let after = sync_with_cursor(&db, &file)?;
        assert_eq!((after.imported, after.skipped), (1, 0), "追加恢复增量");

        fs::remove_dir_all(&tmp).ok();
        Ok(())
    }

    #[test]
    fn test_same_size_rewrite_detected_by_tail_fingerprint() -> Result<(), AppError> {
        // 同尺寸重写靠 size 检测不出来（游标仍在范围内），只有游标边界前
        // 的尾部指纹能发现。检出后同样钉 EOF 不重放：重写内容里可能混着
        // 已剪的旧事件，从旧偏移切入或回头重扫都会双算
        let db = Database::memory()?;
        let tmp = std::env::temp_dir().join(format!("cc-switch-test-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&tmp).unwrap();
        let file = tmp.join("session.jsonl");

        fs::write(&file, format!("{}\n", assistant_line("msg_a", 5))).unwrap();
        assert_eq!(sync_with_cursor(&db, &file)?.imported, 1);
        let original_size = fs::metadata(&file).unwrap().len() as i64;

        // 等长不同内容的重写（msg_x 与 msg_a 同字节数）
        fs::write(&file, format!("{}\n", assistant_line("msg_x", 5))).unwrap();
        bump_mtime(&file);
        assert_eq!(
            fs::metadata(&file).unwrap().len() as i64,
            original_size,
            "前置条件：重写后文件大小不变"
        );
        let rescan = sync_with_cursor(&db, &file)?;
        assert_eq!(
            (rescan.imported, rescan.skipped),
            (0, 0),
            "指纹失配后不重放重写内容"
        );
        assert_eq!(
            rescan.pinned_rewrite,
            Some("重写"),
            "永久跳过必须上报，不得静默成功"
        );
        {
            let conn = lock_conn!(db.conn);
            let msg_x_rows: i64 = conn.query_row(
                "SELECT COUNT(*) FROM proxy_request_logs WHERE request_id = ?1",
                rusqlite::params![format!(
                    "{}msg_x",
                    crate::proxy::usage::parser::SESSION_REQUEST_ID_PREFIX
                )],
                |row| row.get(0),
            )?;
            assert_eq!(msg_x_rows, 0, "重写内容不得入库");
        }
        assert_eq!(byte_cursor(&db, &file), Some(original_size));

        // 指纹已按新内容更新：之后的追加恢复正常增量
        let mut content = fs::read(&file).unwrap();
        content.extend_from_slice(format!("{}\n", assistant_line("msg_c", 7)).as_bytes());
        fs::write(&file, &content).unwrap();
        bump_mtime(&file);
        let after = sync_with_cursor(&db, &file)?;
        assert_eq!((after.imported, after.skipped), (1, 0), "追加恢复增量");

        fs::remove_dir_all(&tmp).ok();
        Ok(())
    }

    #[test]
    fn test_legacy_line_cursor_converts_without_reimport() -> Result<(), AppError> {
        // 升级路径：存量行只有行号游标（last_byte_offset 为 NULL）→ 按行号
        // 跳过前 L 行转换为字节位置，只导入其后的新行。关键场景：msg_a 的
        // 明细行已被 rollup_and_prune 剪掉（这里刻意不预插），request_id
        // 去重对它失明——若退化为全量重读，msg_a 会被重导并在下次 rollup
        // 时二次累加
        let db = Database::memory()?;
        let tmp = std::env::temp_dir().join(format!("cc-switch-test-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&tmp).unwrap();
        let file = tmp.join("session.jsonl");
        let file_path_str = file.to_string_lossy().to_string();

        fs::write(
            &file,
            format!(
                "{}\n{}\n",
                assistant_line("msg_a", 5),
                assistant_line("msg_b", 6)
            ),
        )
        .unwrap();

        // 旧版本游标：行号=1（msg_a 旧代码导入过、明细已剪），无字节游标，mtime 旧值
        {
            let conn = lock_conn!(db.conn);
            conn.execute(
                "INSERT INTO session_log_sync (file_path, last_modified, last_line_offset, last_synced_at)
                 VALUES (?1, 1, 1, 1)",
                rusqlite::params![file_path_str],
            )?;
        }

        let result = sync_with_cursor(&db, &file)?;
        assert_eq!(
            (result.imported, result.skipped),
            (1, 0),
            "只导入行号游标之后的 msg_b，已剪的 msg_a 不重导"
        );
        let conn = lock_conn!(db.conn);
        let msg_a_rows: i64 = conn.query_row(
            "SELECT COUNT(*) FROM proxy_request_logs WHERE request_id = ?1",
            rusqlite::params![format!(
                "{}msg_a",
                crate::proxy::usage::parser::SESSION_REQUEST_ID_PREFIX
            )],
            |row| row.get(0),
        )?;
        drop(conn);
        assert_eq!(msg_a_rows, 0, "msg_a 不得被重导");
        let size = fs::metadata(&file).unwrap().len() as i64;
        assert_eq!(byte_cursor(&db, &file), Some(size), "转换后写入字节游标");

        fs::remove_dir_all(&tmp).ok();
        Ok(())
    }

    #[test]
    fn test_legacy_line_cursor_beyond_eof_imports_nothing() -> Result<(), AppError> {
        // 行号游标超过文件行数（截断/重写后变短）：转换停在 EOF，不导入
        // 任何行——等价旧行号游标对截断文件的"新内容行号偏小被跳过"语义
        let db = Database::memory()?;
        let tmp = std::env::temp_dir().join(format!("cc-switch-test-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&tmp).unwrap();
        let file = tmp.join("session.jsonl");
        let file_path_str = file.to_string_lossy().to_string();

        fs::write(&file, format!("{}\n", assistant_line("msg_a", 5))).unwrap();
        {
            let conn = lock_conn!(db.conn);
            conn.execute(
                "INSERT INTO session_log_sync (file_path, last_modified, last_line_offset, last_synced_at)
                 VALUES (?1, 1, 5, 1)",
                rusqlite::params![file_path_str],
            )?;
        }

        let result = sync_with_cursor(&db, &file)?;
        assert_eq!((result.imported, result.skipped), (0, 0));
        let size = fs::metadata(&file).unwrap().len() as i64;
        assert_eq!(byte_cursor(&db, &file), Some(size), "游标停在 EOF");

        fs::remove_dir_all(&tmp).ok();
        Ok(())
    }

    #[test]
    fn test_sync_imports_billable_message_without_stop_reason() -> Result<(), AppError> {
        // 回归：stop_reason 缺失但有真实 cache/input 成本的 message（Workflow /
        // 子 agent 常见的「只有 message_start 快照、没写最终块」形态）必须被计入，
        // 不能因缺 stop_reason 或 output==0 而整条丢弃；全 0 token 的占位行仍应跳过。
        let db = Database::memory()?;
        let tmp = std::env::temp_dir().join(format!("cc-switch-test-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&tmp).unwrap();
        let file = tmp.join("agent-wf.jsonl");

        // 第一行：无 stop_reason、output=1，但 cache_read/cache_creation 很大 → 应导入
        // 第二行：全部 token 为 0 → 应跳过（无计费意义）
        let billable = r#"{"type":"assistant","message":{"id":"msg_nostop","model":"claude-opus-4-8","usage":{"input_tokens":2,"output_tokens":1,"cache_read_input_tokens":48719,"cache_creation_input_tokens":2061}},"timestamp":"2026-06-07T13:01:23Z","sessionId":"session-wf"}"#;
        let empty = r#"{"type":"assistant","message":{"id":"msg_empty","model":"claude-opus-4-8","usage":{"input_tokens":0,"output_tokens":0,"cache_read_input_tokens":0,"cache_creation_input_tokens":0}},"timestamp":"2026-06-07T13:01:24Z","sessionId":"session-wf"}"#;
        fs::write(&file, format!("{billable}\n{empty}\n")).unwrap();

        let file_sync = sync_single_file(&db, &file, None)?;
        assert_eq!(
            file_sync.imported, 1,
            "有 cache 成本但无 stop_reason 的 message 必须被导入"
        );

        let conn = lock_conn!(db.conn);
        let cache_read: i64 = conn.query_row(
            "SELECT cache_read_tokens FROM proxy_request_logs WHERE request_id = 'session:msg_nostop'",
            [],
            |row| row.get(0),
        )?;
        assert_eq!(cache_read, 48719, "cache_read 必须被完整记录");
        let empty_exists: bool = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM proxy_request_logs WHERE request_id = 'session:msg_empty')",
            [],
            |row| row.get(0),
        )?;
        assert!(!empty_exists, "全 0 token 的 message 应被跳过");
        drop(conn);

        fs::remove_dir_all(&tmp).ok();
        Ok(())
    }

    #[test]
    fn claude_corrected_input_and_cache_replace_earlier_counts_before_pricing_and_dedup(
    ) -> Result<(), AppError> {
        use serde_json::json;
        let line = |id: &str, usage| {
            json!({
                "type": "assistant", "timestamp": "2026-06-07T13:01:23Z",
                "message": {"id": id, "model": "claude-opus-4-8", "usage": usage}
            })
            .to_string()
        };
        let initial = |id, output| line(id, json!({"input_tokens":12000, "output_tokens":output}));
        let corrected = |id, output| {
            line(
                id,
                json!({
                    "input_tokens":1000, "cache_read_input_tokens":11000, "output_tokens":output
                }),
            )
        };
        let with_writes = |id| {
            line(
                id,
                json!({
                    "input_tokens":2, "output_tokens":1, "cache_read_input_tokens":20,
                    "cache_creation_input_tokens":1000, "cache_creation":{"ephemeral_1h_input_tokens":600}
                }),
            )
        };
        for split in [false, true] {
            let db = Database::memory()?;
            let dir = tempfile::tempdir().unwrap();
            let file = dir.path().join("session.jsonl");
            append_lines(
                &file,
                &[
                    initial("growing", 1),
                    initial("steady", 500),
                    initial("no-charge", 0),
                    initial("routed", 499),
                    with_writes("omitted"),
                    with_writes("zero"),
                ],
            );
            if split {
                sync_with_cursor(&db, &file)?;
            }
            lock_conn!(db.conn).execute(
                "INSERT INTO proxy_request_logs (
                    request_id, provider_id, app_type, model, input_tokens, output_tokens,
                    cache_read_tokens, latency_ms, status_code, created_at, data_source
                 ) VALUES ('proxy-id', 'p', 'claude', 'claude-opus-4-8', 1000, 499,
                           11000, 100, 200, ?1, 'proxy')",
                [parse_timestamp_millis("2026-06-07T13:01:23Z").unwrap() / 1000],
            )?;
            append_lines(
                &file,
                &[
                    corrected("growing", 500),
                    corrected("steady", 500),
                    line("no-charge", json!({"input_tokens":0})),
                    corrected("routed", 499),
                    line("omitted", json!({"output_tokens":2})),
                    line(
                        "zero",
                        json!({
                            "input_tokens":0, "cache_read_input_tokens":0, "cache_creation_input_tokens":0
                        }),
                    ),
                ],
            );
            sync_with_cursor(&db, &file)?;
            for id in ["growing", "steady"] {
                let row = db.get_request_detail(&format!("session:{id}"))?.unwrap();
                assert_eq!((row.input_tokens, row.cache_read_tokens), (1000, 11000));
                assert_eq!(
                    row.total_cost_usd.parse::<Decimal>().unwrap(),
                    Decimal::new(23, 3)
                );
            }
            assert!(stored_row(&db, "routed").is_none());
            // 分叉可能只复制到首块，不应把已修正的输入与缓存分摊改回去。
            let fork = dir.path().join("fork.jsonl");
            append_lines(&fork, &[initial("growing", 1), initial("steady", 500)]);
            sync_with_cursor(&db, &fork)?;
            for id in ["growing", "steady"] {
                let replayed = db.get_request_detail(&format!("session:{id}"))?.unwrap();
                assert_eq!(
                    (replayed.input_tokens, replayed.cache_read_tokens),
                    (1000, 11000),
                    "{id}"
                );
            }
            assert!(stored_row(&db, "no-charge").is_none());
            let omitted = db.get_request_detail("session:omitted")?.unwrap();
            assert_eq!((omitted.input_tokens, omitted.cache_read_tokens), (2, 20));
            assert_eq!(
                omitted.cache_creation_cost_usd.parse::<Decimal>().unwrap(),
                Decimal::new(85, 4)
            );
            let zero = db.get_request_detail("session:zero")?.unwrap();
            assert_eq!(
                (
                    zero.input_tokens,
                    zero.cache_read_tokens,
                    zero.cache_creation_tokens,
                    zero.output_tokens
                ),
                (0, 0, 0, 1)
            );
        }
        Ok(())
    }

    #[test]
    fn test_sync_bills_1h_cache_writes_at_1h_rate() -> Result<(), AppError> {
        let db = Database::memory()?;
        let tmp = std::env::temp_dir().join(format!("cc-switch-test-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&tmp).unwrap();
        let file = tmp.join("session.jsonl");

        // cache_creation_input_tokens = 5m 写入 + 1h 写入
        let line = r#"{"type":"assistant","message":{"id":"msg_1h","model":"claude-opus-4-8","usage":{"input_tokens":2,"output_tokens":1,"cache_read_input_tokens":0,"cache_creation_input_tokens":1000,"cache_creation":{"ephemeral_5m_input_tokens":400,"ephemeral_1h_input_tokens":600}},"stop_reason":"end_turn"},"timestamp":"2026-06-07T13:01:23Z","sessionId":"session-1h"}"#;
        fs::write(&file, format!("{line}\n")).unwrap();
        assert_eq!(sync_single_file(&db, &file, None)?.imported, 1);

        let conn = lock_conn!(db.conn);
        let cache_creation_cost: String = conn.query_row(
            "SELECT cache_creation_cost_usd FROM proxy_request_logs WHERE request_id = 'session:msg_1h'",
            [],
            |row| row.get(0),
        )?;
        // claude-opus-4-8：400 × $6.25/M + 600 × $10/M = 0.0085
        assert_eq!(
            cache_creation_cost.parse::<Decimal>().unwrap(),
            Decimal::new(85, 4)
        );
        drop(conn);

        fs::remove_dir_all(&tmp).ok();
        Ok(())
    }

    fn chain_uuid(n: u8) -> String {
        format!("00000000-0000-4000-8000-0000000000{n:02x}")
    }

    /// 一行不带用量的日志（用户消息、工具结果、attachment），只有链信息
    fn chain_line(kind: &str, uuid: u8, parent: Option<u8>, timestamp: &str) -> String {
        let parent = parent.map_or("null".to_string(), |p| format!("\"{}\"", chain_uuid(p)));
        format!(
            r#"{{"parentUuid":{parent},"type":"{kind}","uuid":"{}","timestamp":"{timestamp}","sessionId":"session-t"}}"#,
            chain_uuid(uuid)
        )
    }

    /// 一条回复里的一个内容块；同一条回复的各块共用 message.id 和最终用量
    /// （主会话的写法：整条回复结束时一次写完）
    fn assistant_block(
        msg_id: &str,
        uuid: u8,
        parent: u8,
        block_index: u32,
        timestamp: &str,
    ) -> String {
        assistant_block_with(msg_id, uuid, parent, block_index, timestamp, 900, true)
    }

    /// 子代理的写法是逐块写：非末块只带当时的输出 token，也没有 stop_reason
    fn assistant_block_with(
        msg_id: &str,
        uuid: u8,
        parent: u8,
        block_index: u32,
        timestamp: &str,
        output_tokens: u32,
        finished: bool,
    ) -> String {
        let stop_reason = if finished { "\"tool_use\"" } else { "null" };
        format!(
            r#"{{"parentUuid":"{}","type":"assistant","uuid":"{}","apiBlockIndex":{block_index},"message":{{"id":"{msg_id}","model":"claude-opus-4-8","usage":{{"input_tokens":10,"output_tokens":{output_tokens},"cache_read_input_tokens":0,"cache_creation_input_tokens":0}},"stop_reason":{stop_reason}}},"timestamp":"{timestamp}","sessionId":"session-t"}}"#,
            chain_uuid(parent),
            chain_uuid(uuid)
        )
    }

    /// 回复的第一块是思考块：带 Claude Code 记的 `thinkingDurationMs`
    fn thinking_block(
        msg_id: &str,
        uuid: u8,
        parent: u8,
        timestamp: &str,
        thinking_duration_ms: i64,
        finished: bool,
    ) -> String {
        let stop_reason = if finished { "\"tool_use\"" } else { "null" };
        format!(
            r#"{{"parentUuid":"{}","type":"assistant","uuid":"{}","message":{{"id":"{msg_id}","model":"claude-opus-4-8","content":[{{"type":"thinking","thinking":""}}],"usage":{{"input_tokens":10,"output_tokens":900,"cache_read_input_tokens":0,"cache_creation_input_tokens":0}},"stop_reason":{stop_reason}}},"thinkingDurationMs":{thinking_duration_ms},"apiBlockIndex":0,"timestamp":"{timestamp}","sessionId":"session-t"}}"#,
            chain_uuid(parent),
            chain_uuid(uuid)
        )
    }

    /// 新版 Claude Code 每发一次 API 请求写的一行（不在对话链上）
    fn api_request_line(id: &str, timestamp: &str) -> String {
        format!(
            r#"{{"type":"api-request","sessionId":"session-t","id":"{id}","timestamp":"{timestamp}","querySource":"sdk","requestDigest":"digest-same"}}"#
        )
    }

    /// 给回复块加上指向那次 API 请求的 `requestRef`
    fn with_request_ref(block: String, request_id: &str) -> String {
        block.replacen('{', &format!(r#"{{"requestRef":"{request_id}","#), 1)
    }

    fn first_token_of(db: &Database, msg_id: &str) -> Option<i64> {
        let conn = db.conn.lock().unwrap();
        conn.query_row(
            "SELECT first_token_ms FROM proxy_request_logs WHERE request_id = ?1",
            [format!("session:{msg_id}")],
            |row| row.get(0),
        )
        .unwrap()
    }

    fn append_lines(file: &Path, lines: &[String]) {
        let mut content = fs::read(file).unwrap_or_default();
        content.extend_from_slice((lines.join("\n") + "\n").as_bytes());
        fs::write(file, &content).unwrap();
        bump_mtime(file);
    }

    /// (输出 token, 合计成本, 耗时)
    fn stored_row(db: &Database, msg_id: &str) -> Option<(i64, String, i64)> {
        let conn = db.conn.lock().unwrap();
        conn.query_row(
            "SELECT output_tokens, total_cost_usd, latency_ms FROM proxy_request_logs
             WHERE request_id = ?1",
            [format!("session:{msg_id}")],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()
        .unwrap()
    }

    fn latency_of(db: &Database, msg_id: &str) -> i64 {
        let conn = db.conn.lock().unwrap();
        conn.query_row(
            "SELECT latency_ms FROM proxy_request_logs WHERE request_id = ?1",
            [format!("session:{msg_id}")],
            |row| row.get(0),
        )
        .unwrap()
    }

    fn temp_session_file() -> (PathBuf, PathBuf) {
        let tmp = std::env::temp_dir().join(format!("cc-switch-test-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&tmp).unwrap();
        let file = tmp.join("session.jsonl");
        (tmp, file)
    }

    #[test]
    fn test_latency_spans_from_tool_result_to_last_block() -> Result<(), AppError> {
        let db = Database::memory()?;
        let (tmp, file) = temp_session_file();
        let lines = [
            // 起点：工具结果
            chain_line("user", 1, None, "2026-06-07T13:00:00.000Z"),
            chain_line("attachment", 2, Some(1), "2026-06-07T13:00:00.003Z"),
            // 回复开始后才补记的 attachment，时间戳比第一块还晚，不能当起点
            chain_line("attachment", 3, Some(2), "2026-06-07T13:00:05.001Z"),
            assistant_block("msg_t", 4, 3, 0, "2026-06-07T13:00:05.000Z"),
            assistant_block("msg_t", 5, 4, 1, "2026-06-07T13:00:07.000Z"),
            // 并行工具调用：前一个工具的结果插在同一条回复的两块中间
            chain_line("user", 6, Some(5), "2026-06-07T13:00:08.000Z"),
            assistant_block("msg_t", 7, 6, 2, "2026-06-07T13:00:12.500Z"),
        ];
        fs::write(&file, lines.join("\n") + "\n").unwrap();

        let file_sync = sync_single_file(&db, &file, None)?;
        assert_eq!(file_sync.imported, 1);
        assert_eq!(latency_of(&db, "msg_t"), 12_500);

        fs::remove_dir_all(&tmp).ok();
        Ok(())
    }

    #[test]
    fn test_first_token_is_derived_from_a_leading_thinking_block() -> Result<(), AppError> {
        let db = Database::memory()?;
        let (tmp, file) = temp_session_file();
        let lines = [
            // 思考 3 秒、5 秒时写完：首字在 2 秒
            chain_line("user", 1, None, "2026-06-07T13:00:00.000Z"),
            thinking_block("msg_think", 2, 1, "2026-06-07T13:00:05.000Z", 3_000, true),
            assistant_block("msg_think", 3, 2, 1, "2026-06-07T13:00:09.000Z"),
            // 第一块是工具调用：块的时间戳只是它写完的时刻，推不出首字
            chain_line("user", 4, Some(3), "2026-06-07T13:00:10.000Z"),
            assistant_block("msg_tool", 5, 4, 0, "2026-06-07T13:00:14.000Z"),
            // 思考时长比整段还长，起点对不上，不要
            chain_line("user", 6, Some(5), "2026-06-07T13:00:20.000Z"),
            thinking_block("msg_bad", 7, 6, "2026-06-07T13:00:22.000Z", 5_000, true),
        ];
        fs::write(&file, lines.join("\n") + "\n").unwrap();

        sync_single_file(&db, &file, None)?;
        assert_eq!(latency_of(&db, "msg_think"), 9_000);
        assert_eq!(first_token_of(&db, "msg_think"), Some(2_000));
        assert_eq!(latency_of(&db, "msg_tool"), 4_000);
        assert_eq!(first_token_of(&db, "msg_tool"), None);
        assert_eq!(latency_of(&db, "msg_bad"), 2_000);
        assert_eq!(first_token_of(&db, "msg_bad"), None);

        fs::remove_dir_all(&tmp).ok();
        Ok(())
    }

    #[test]
    fn test_first_token_is_filled_in_when_a_partial_reply_completes() -> Result<(), AppError> {
        let db = Database::memory()?;
        let (tmp, file) = temp_session_file();
        // 子代理逐块写：同步落在第一块之后，这时还没有 stop_reason，不估计时
        fs::write(
            &file,
            [
                chain_line("user", 1, None, "2026-06-07T13:00:00.000Z"),
                thinking_block("msg_sub", 2, 1, "2026-06-07T13:00:04.000Z", 2_500, false),
            ]
            .join("\n")
                + "\n",
        )
        .unwrap();
        sync_with_cursor(&db, &file)?;
        assert_eq!(first_token_of(&db, "msg_sub"), None);

        // 最后一块到了：耗时和首字一起补上（首字靠游标前回看到的第一块）
        append_lines(
            &file,
            &[assistant_block_with(
                "msg_sub",
                3,
                2,
                1,
                "2026-06-07T13:00:08.000Z",
                900,
                true,
            )],
        );
        sync_with_cursor(&db, &file)?;
        assert_eq!(latency_of(&db, "msg_sub"), 8_000);
        assert_eq!(first_token_of(&db, "msg_sub"), Some(1_500));

        fs::remove_dir_all(&tmp).ok();
        Ok(())
    }

    #[test]
    fn test_latency_start_is_found_before_the_cursor() -> Result<(), AppError> {
        // 工具结果先落盘、被上一轮同步读走；回复结束时才整条写出，
        // 它的起点行在游标前面
        let db = Database::memory()?;
        let (tmp, file) = temp_session_file();
        let before = [
            chain_line("user", 1, None, "2026-06-07T13:00:00.000Z"),
            chain_line("attachment", 2, Some(1), "2026-06-07T13:00:00.003Z"),
        ];
        fs::write(&file, before.join("\n") + "\n").unwrap();
        let first = sync_with_cursor(&db, &file)?;
        assert_eq!(first.imported, 0);

        let mut content = fs::read(&file).unwrap();
        content.extend_from_slice(
            format!(
                "{}\n",
                assistant_block("msg_t", 3, 2, 0, "2026-06-07T13:00:09.000Z")
            )
            .as_bytes(),
        );
        fs::write(&file, &content).unwrap();
        bump_mtime(&file);
        let second = sync_with_cursor(&db, &file)?;
        assert_eq!(second.imported, 1);
        assert_eq!(latency_of(&db, "msg_t"), 9_000);

        fs::remove_dir_all(&tmp).ok();
        Ok(())
    }

    #[test]
    fn test_long_attachment_chain_has_same_timing_after_incremental_sync() -> Result<(), AppError> {
        let mut observed = Vec::new();
        for (attachment_kib, should_match) in
            [(250, true), (260, true), (350, true), (1_100, false)]
        {
            let tmp = tempfile::tempdir().unwrap();
            let file = tmp.path().join("session.jsonl");
            let db = Database::memory()?;
            let whole_db = Database::memory()?;
            let pad = "x".repeat(attachment_kib * 1024 / 16);
            // Keep the cursor past the normal seed size even for the in-window case.
            let unrelated = "x".repeat(32 * 1024);
            let mut prefix = vec![
                format!(r#"{{"type":"attachment","content":"{unrelated}"}}"#),
                chain_line("user", 1, None, "2026-11-23T22:53:48.882Z"),
            ];
            for uuid in 2..=17 {
                prefix.push(
                    chain_line(
                        "attachment",
                        uuid,
                        Some(uuid - 1),
                        "2026-11-23T22:53:48.900Z",
                    )
                    .replacen('{', &format!(r#"{{"content":"{pad}","#), 1),
                );
            }

            let msg_id = "msg_long";
            append_lines(&file, &prefix);
            assert_eq!(sync_with_cursor(&db, &file)?.imported, 0);
            assert_eq!(
                byte_cursor(&db, &file),
                Some(fs::metadata(&file).unwrap().len() as i64)
            );
            append_lines(
                &file,
                &[
                    thinking_block(msg_id, 30, 17, "2026-11-23T23:05:11.452Z", 679_875, true),
                    assistant_block(msg_id, 31, 30, 1, "2026-11-23T23:05:12.673Z"),
                    assistant_block(msg_id, 32, 31, 2, "2026-11-23T23:05:13.102Z"),
                ],
            );
            assert_eq!(sync_with_cursor(&db, &file)?.imported, 1);
            assert_eq!(sync_single_file(&whole_db, &file, None)?.imported, 1);
            let incremental = (latency_of(&db, msg_id), first_token_of(&db, msg_id));
            let whole = (
                latency_of(&whole_db, msg_id),
                first_token_of(&whole_db, msg_id),
            );
            assert_eq!(whole, (684_220, Some(2_695)));
            let expected = if should_match { whole } else { (0, None) };
            observed.push((attachment_kib, incremental, expected));
        }
        assert!(
            observed
                .iter()
                .all(|(_, incremental, expected)| incremental == expected),
            "attachment KiB, incremental timings, expected timings: {observed:?}"
        );
        Ok(())
    }

    #[test]
    fn test_latency_starts_at_the_request_that_produced_the_reply() -> Result<(), AppError> {
        let db = Database::memory()?;
        let (tmp, file) = temp_session_file();
        let lines = [
            // 第一次请求挂住 15 分钟后原样重发，重发的那次 5 秒出结果：
            // 耗时和首字只算重发那次
            chain_line("user", 1, None, "2026-06-07T13:00:00.000Z"),
            api_request_line("req-1", "2026-06-07T13:00:00.010Z"),
            api_request_line("req-2", "2026-06-07T13:15:00.000Z"),
            with_request_ref(
                thinking_block("msg_retry", 2, 1, "2026-06-07T13:15:04.000Z", 3_000, false),
                "req-2",
            ),
            with_request_ref(
                assistant_block("msg_retry", 3, 2, 1, "2026-06-07T13:15:05.000Z"),
                "req-2",
            ),
            // 没重发：起点仍是链上的工具结果（请求比它晚几毫秒发出）
            chain_line("user", 4, Some(3), "2026-06-07T13:16:00.000Z"),
            api_request_line("req-3", "2026-06-07T13:16:00.020Z"),
            with_request_ref(
                assistant_block("msg_plain", 5, 4, 0, "2026-06-07T13:16:04.000Z"),
                "req-3",
            ),
            // requestRef 对不上，或指向比链上起点还早的请求：按链上起点算
            chain_line("user", 6, Some(5), "2026-06-07T13:17:00.000Z"),
            with_request_ref(
                assistant_block("msg_unknown_ref", 7, 6, 0, "2026-06-07T13:17:03.000Z"),
                "req-missing",
            ),
            chain_line("user", 8, Some(7), "2026-06-07T13:18:00.000Z"),
            with_request_ref(
                assistant_block("msg_stale_ref", 9, 8, 0, "2026-06-07T13:18:06.000Z"),
                "req-1",
            ),
        ];
        fs::write(&file, lines.join("\n") + "\n").unwrap();

        sync_single_file(&db, &file, None)?;
        assert_eq!(latency_of(&db, "msg_retry"), 5_000);
        assert_eq!(first_token_of(&db, "msg_retry"), Some(1_000));
        assert_eq!(latency_of(&db, "msg_plain"), 3_980);
        assert_eq!(latency_of(&db, "msg_unknown_ref"), 3_000);
        assert_eq!(latency_of(&db, "msg_stale_ref"), 6_000);

        fs::remove_dir_all(&tmp).ok();
        Ok(())
    }

    #[test]
    fn test_resent_request_is_found_before_the_cursor() -> Result<(), AppError> {
        // 重发记录被上一轮同步读走，回复结束时才整条写出
        let db = Database::memory()?;
        let (tmp, file) = temp_session_file();
        let before = [
            chain_line("user", 1, None, "2026-06-07T13:00:00.000Z"),
            api_request_line("req-1", "2026-06-07T13:00:00.010Z"),
            api_request_line("req-2", "2026-06-07T13:10:00.000Z"),
        ];
        fs::write(&file, before.join("\n") + "\n").unwrap();
        sync_with_cursor(&db, &file)?;

        append_lines(
            &file,
            &[with_request_ref(
                assistant_block("msg_t", 2, 1, 0, "2026-06-07T13:10:07.000Z"),
                "req-2",
            )],
        );
        let second = sync_with_cursor(&db, &file)?;
        assert_eq!(second.imported, 1);
        assert_eq!(latency_of(&db, "msg_t"), 7_000);

        fs::remove_dir_all(&tmp).ok();
        Ok(())
    }

    #[test]
    fn test_latency_is_not_estimated_without_a_reliable_start() -> Result<(), AppError> {
        let db = Database::memory()?;
        let (tmp, file) = temp_session_file();
        let lines = [
            chain_line("user", 1, None, "2026-06-07T13:00:00.000Z"),
            // 看不到第一块：最先出现的是第 2 块，它的父行是插进来的工具结果
            assistant_block("msg_no_first", 2, 1, 2, "2026-06-07T13:00:09.000Z"),
            // 父行不在文件里
            assistant_block("msg_orphan", 3, 9, 0, "2026-06-07T13:00:20.000Z"),
            // 起点和结束挨得太近，不像一次真实请求
            chain_line("user", 4, None, "2026-06-07T13:01:00.000Z"),
            assistant_block("msg_instant", 5, 4, 0, "2026-06-07T13:01:00.020Z"),
        ];
        fs::write(&file, lines.join("\n") + "\n").unwrap();

        let file_sync = sync_single_file(&db, &file, None)?;
        assert_eq!(file_sync.imported, 3);
        assert_eq!(latency_of(&db, "msg_no_first"), 0);
        assert_eq!(latency_of(&db, "msg_orphan"), 0);
        assert_eq!(latency_of(&db, "msg_instant"), 0);

        fs::remove_dir_all(&tmp).ok();
        Ok(())
    }

    #[test]
    fn test_partial_subagent_reply_is_completed_by_its_final_block() -> Result<(), AppError> {
        let first_block = [
            chain_line("user", 1, None, "2026-06-07T13:00:00.000Z"),
            // 逐块写：第一块落盘时输出 token 还只是开头的几个
            assistant_block_with("msg_s", 2, 1, 0, "2026-06-07T13:00:02.000Z", 5, false),
        ];
        let final_block = [assistant_block_with(
            "msg_s",
            3,
            2,
            1,
            "2026-06-07T13:00:30.000Z",
            4_660,
            true,
        )];

        // 同步恰好落在两块之间
        let db = Database::memory()?;
        let (tmp, file) = temp_session_file();
        append_lines(&file, &first_block);
        assert_eq!(sync_with_cursor(&db, &file)?.imported, 1);
        assert_eq!(
            stored_row(&db, "msg_s").map(|row| (row.0, row.2)),
            Some((5, 0))
        );
        append_lines(&file, &final_block);
        let second = sync_with_cursor(&db, &file)?;
        assert_eq!((second.imported, second.skipped), (1, 0));

        // 对照：整条回复在一轮同步里读到
        let whole_db = Database::memory()?;
        let (whole_tmp, whole_file) = temp_session_file();
        append_lines(&whole_file, &first_block);
        append_lines(&whole_file, &final_block);
        sync_with_cursor(&whole_db, &whole_file)?;

        let completed = stored_row(&db, "msg_s");
        assert_eq!(completed, stored_row(&whole_db, "msg_s"));
        assert_eq!(completed.map(|row| (row.0, row.2)), Some((4_660, 30_000)));

        // 再同步一轮不会重复补
        bump_mtime(&file);
        let third = sync_with_cursor(&db, &file)?;
        assert_eq!((third.imported, third.skipped), (0, 0));

        fs::remove_dir_all(&tmp).ok();
        fs::remove_dir_all(&whole_tmp).ok();
        Ok(())
    }

    #[test]
    fn test_latency_is_extended_when_later_blocks_arrive() -> Result<(), AppError> {
        // 主会话的各块都带最终用量；同步读在一次写入的中途时，先按前几块算了
        // 较短的耗时，后面的块到了要补上
        let db = Database::memory()?;
        let (tmp, file) = temp_session_file();
        append_lines(
            &file,
            &[
                chain_line("user", 1, None, "2026-06-07T13:00:00.000Z"),
                assistant_block("msg_t", 2, 1, 0, "2026-06-07T13:00:05.000Z"),
            ],
        );
        sync_with_cursor(&db, &file)?;
        assert_eq!(latency_of(&db, "msg_t"), 5_000);

        append_lines(
            &file,
            &[
                chain_line("user", 3, Some(2), "2026-06-07T13:00:06.000Z"),
                assistant_block("msg_t", 4, 3, 1, "2026-06-07T13:00:12.500Z"),
            ],
        );
        let second = sync_with_cursor(&db, &file)?;
        assert_eq!(second.imported, 1);
        assert_eq!(latency_of(&db, "msg_t"), 12_500);

        fs::remove_dir_all(&tmp).ok();
        Ok(())
    }

    #[test]
    fn test_completed_reply_matching_a_proxy_log_is_removed() -> Result<(), AppError> {
        let db = Database::memory()?;
        let (tmp, file) = temp_session_file();
        append_lines(
            &file,
            &[
                chain_line("user", 1, None, "2026-06-07T13:00:00.000Z"),
                assistant_block_with("msg_p", 2, 1, 0, "2026-06-07T13:00:02.000Z", 5, false),
            ],
        );
        // 中间值对不上路由服务记的那一行，先入了库
        sync_with_cursor(&db, &file)?;
        assert!(stored_row(&db, "msg_p").is_some());

        // 请求结束后路由服务记下了同一次请求
        {
            let conn = lock_conn!(db.conn);
            conn.execute(
                "INSERT INTO proxy_request_logs (
                    request_id, provider_id, app_type, model, request_model,
                    input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
                    total_cost_usd, latency_ms, status_code, created_at, data_source
                ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
                rusqlite::params![
                    "proxy-id",
                    "p1",
                    "claude",
                    "claude-opus-4-8",
                    "claude-opus-4-8",
                    10,
                    4_660,
                    0,
                    0,
                    "0.10",
                    30_000,
                    200,
                    parse_timestamp_millis("2026-06-07T13:00:30.000Z").unwrap() / 1000,
                    "proxy"
                ],
            )?;
        }
        append_lines(
            &file,
            &[assistant_block_with(
                "msg_p",
                3,
                2,
                1,
                "2026-06-07T13:00:30.000Z",
                4_660,
                true,
            )],
        );
        sync_with_cursor(&db, &file)?;

        assert_eq!(stored_row(&db, "msg_p"), None);
        let conn = lock_conn!(db.conn);
        let count: i64 = conn.query_row("SELECT COUNT(*) FROM proxy_request_logs", [], |row| {
            row.get(0)
        })?;
        assert_eq!(count, 1);
        drop(conn);

        fs::remove_dir_all(&tmp).ok();
        Ok(())
    }
}
