//! Grok Build (Grok CLI) 会话用量追踪
//!
//! 从 `~/.grok/{sessions,archived_sessions}/<enc-cwd>/<session-id>/updates.jsonl`
//! 的 `turn_completed` 事件中提取用量，写入 proxy_request_logs，实现官方
//! OAuth 直连态（无代理数据）下的用量统计。
//!
//! ## 数据流
//! ```text
//! 1.x: updates.jsonl（逐轮 turn_completed） → 沉降窗/接管守卫 → 费用计算 → proxy_request_logs
//! 2.0: agent-host/sessions/<id>/usage.json（逐轮 turns[]） → 沉降窗/接管守卫 → 费用计算 → proxy_request_logs
//! ```
//!
//! ## Grok Build 2.0（unified / agent-host）
//! 2.0 把会话改存 `~/.grok/agent-host{,-daemon}/sessions/<uuid>/usage.json`（官方结构化逐轮用量，
//! 字段口径与 1.x 的 `turn_completed` 相同：`inputTokens` 含 `cachedReadTokens`，可选
//! `costUsdTicks`/`costIsPartial`）。两路数据源共用同一幂等键前缀（`grok_session:`）、
//! 沉降窗、接管守卫与费用计算；已入账（或按接管守卫跳过）的轮次都写 `session_usage_dedup`
//! 永久收据，明细被 rollup 剪掉后重读文件不会重复入账。
//!
//! 2.0 的 `usage.json` 是整份重写而非追加，且两类会话的 `turns[]` 会包含不属于 2.0 新流量的
//! 轮次（实测 2.0.21）：
//! - 导入会话（`grok-imported-*` 标记或 `meta.json` 的 `origin` 非原生来源，如旧版 Grok Build /
//!   Cursor CLI 导入副本）：`meta.json.createdAtMs` 是导入时刻，此前轮次属于旧存储、由旧
//!   `updates.jsonl` 导入器记账；之后的续聊轮次只写这份 `usage.json`，必须计入。
//!   `grok-imported-created-at` 文件内容是被导入旧会话的创建时间，不是导入时间，不能当截止。
//! - 分叉会话（`grok-fork`/`grok-fork-created-at`，以及 `/btw` 的 `grok-side-question`）：Grok 会把
//!   源会话 `usage.json` 的全部轮次原样抄进分叉，`turnId`/`endedAt` 与源相同；只计分叉时刻
//!   （`grok-fork-created-at`，缺失时 `meta.json.createdAtMs`）之后的轮次，否则与源会话双算。
//!   分叉一个导入会话时子目录会继承 `grok-imported-model`，此时截止取分叉时刻而非整会话跳过。
//!
//! 没有任何时间依据的导入/分叉副本仍整会话跳过。
//!
//! ## 事件口径（2026-07-23 单进程双 prompt 实测 + CLI 二进制逆向双重确证）
//! - `sessionUpdate == "turn_completed"` 事件的 usage 是【该 user prompt 一轮
//!   的独立总量】：轮内跨 inference loop 累加（`modelCalls`/`numTurns` = 本轮
//!   loop 数），下一轮从零起算。【不是】进程或会话累计——进程累计走 CLI 内
//!   另一条独立通道（`GetSessionUsage`，"since start or last resume"），不落
//!   updates.jsonl。🔴 勿改回相邻事件差分：那是把每轮总量误当累计快照，会把
//!   第二轮记成两轮之差造成巨量漏记（曾犯，实测单进程双 prompt 证伪）。
//! - 逐事件按面值入账即为正确的逐轮记录；两轮数值完全相同 = 两笔真实用量，
//!   照常都入账。
//! - `reasoningTokens` ⊂ `outputTokens`（totalTokens = input + output，且
//!   costUsdTicks 反推 output 未加计 reasoning），不参与计费。
//! - `costUsdTicks`（1 tick = 1e-10 USD）是 CLI 自报的本轮精确成本，6 个实测
//!   样本与本地定价 grok-4.5-build 2/6/0.30 分毫不差。**有自报且完整时
//!   total_cost 以自报为准**（回填只补 total<=0 的行、不修正错价，入账后无
//!   修复路径，所以定价漂移窗口不能押在本地价上）；本地定价负责分项成本与
//!   漂移告警。`costIsPartial` 标记自报为下界：有本地价回退本地全额复算并
//!   抑制漂移告警，无价才用下界入账（分项记 0）。
//! - 防接管态双算不用指纹去重：接管态下 CLI 照写 updates.jsonl，但轮事件是
//!   聚合值（多 loop 求和），与代理逐请求行结构性不相等。改用「沉降窗 +
//!   接管活动时间窗守卫」：只导入足够旧的事件（届时接管态的代理行必已
//!   落库），插入前按事件时刻查询附近是否存在代理直录行（见
//!   `has_recent_grokbuild_proxy_activity`）。

use crate::database::{lock_conn, Database};
use crate::error::AppError;
use crate::proxy::usage::calculator::CostCalculator;
use crate::proxy::usage::parser::TokenUsage;
use crate::services::session_usage::{
    metadata_modified_nanos, update_byte_sync_state, SessionSyncResult,
};
use crate::services::sql_helpers::INPUT_TOKEN_SEMANTICS_TOTAL;
use crate::services::usage_stats::{
    find_model_pricing, has_recent_grokbuild_proxy_activity, SESSION_PROXY_DEDUP_WINDOW_SECONDS,
};
use rusqlite::OptionalExtension;
use rust_decimal::Decimal;
use std::fs;
use std::io::{self, BufRead, BufReader, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// 事件沉降窗：只导入早于「现在 − 窗口」的事件。
///
/// 接管态下 CLI 照写 updates.jsonl，同一请求代理已逐请求记账；代理行与
/// 会话事件几乎同时产生，若导入抢在代理行落库前运行，接管守卫会因查不到
/// 代理行而放行，双算永久留存。让事件先「沉降」再导入后，守卫查询必然
/// 能看到已落库的代理行，竞态从源头消除。代价：官方态用量最多延迟约一个
/// 窗口 + 一次后台同步周期（60s）上屏。
///
/// 窗口只需盖住「代理行落库比 turn_completed 写盘晚」的那几秒：本轮每个
/// 请求的代理行都在响应结束时写入，而 turn_completed 要等最后一个请求结束
/// 才写。🔴 勿再与守卫的 ±`SESSION_PROXY_DEDUP_WINDOW_SECONDS` 绑成同一
/// 常量——两者语义不同，绑定曾让官方态用量平白延迟 10 分钟以上。
const SETTLE_WINDOW_SECONDS: i64 = 60;

// 沉降期间落库的代理行，时刻最多比事件晚一个沉降窗，必须仍落在守卫窗口内。
const _: () = assert!(SETTLE_WINDOW_SECONDS < SESSION_PROXY_DEDUP_WINDOW_SECONDS);

/// `proxy_request_logs.data_source` 与 `session_usage_dedup.data_source` 的来源标识。
const GROK_DATA_SOURCE: &str = "grok_session";

/// 单个模型的本轮用量（从 `modelUsage` 或顶层 usage 提取，均为逐轮口径）
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct GrokCounters {
    input: u64,
    output: u64,
    cached: u64,
    api_ms: u64,
    model_calls: u64,
    /// CLI 自报本轮成本，1 tick = 1e-10 USD；0 = 上游未提供
    cost_ticks: u64,
    /// 上游标记 cost_ticks 只是部分费用（`costIsPartial`）：此时它是下界
    cost_partial: bool,
}

impl GrokCounters {
    fn is_zero(&self) -> bool {
        self.input == 0 && self.output == 0 && self.cached == 0
    }

    fn reported_cost_usd(&self) -> Option<Decimal> {
        (self.cost_ticks > 0)
            .then(|| Decimal::from(self.cost_ticks) / Decimal::from(10_000_000_000u64))
    }
}

/// 一条 `turn_completed` 用量事件
#[derive(Debug)]
struct GrokUsageEvent {
    created_at: i64,
    /// 毫秒精度的事件时刻；1.x 只有秒级时间戳，补 ×1000。
    /// 导入/分叉截止（毫秒）与轮次比较时必须用它，秒级截断会把紧挨截止的轮次判错。
    created_at_ms: i64,
    prompt_id: String,
    /// 事件级 `costIsPartial`（顶层 usage 上观测到的位置；对本事件全部模型生效）
    cost_is_partial: bool,
    per_model: Vec<(String, GrokCounters)>,
}

/// 同步 Grok Build 使用数据（1.x 的 updates.jsonl 会话日志 + 2.0 的 usage.json）
pub(crate) fn sync_grokbuild_usage(
    db: &Database,
    cursors: &crate::services::session_usage::SyncCursors,
) -> Result<SessionSyncResult, AppError> {
    let files = collect_grok_updates_files();

    let mut result = SessionSyncResult {
        files_scanned: files.len() as u32,
        ..Default::default()
    };

    for file_path in &files {
        match sync_single_grok_file(db, file_path, cursors) {
            Ok(file_result) => result.merge(file_result),
            Err(e) => {
                let msg = format!("Grok Build 会话文件解析失败 {}: {e}", file_path.display());
                log::warn!("[GROK-SYNC] {msg}");
                result.errors.push(msg);
            }
        }
    }

    let host_files = collect_host_usage_files();
    for file_path in &host_files {
        match sync_single_host_usage_file(db, file_path, cursors) {
            Ok(file_result) => result.merge(file_result),
            Err(e) => {
                let msg = format!(
                    "Grok Build 2.0 会话用量文件解析失败 {}: {e}",
                    file_path.display()
                );
                log::warn!("[GROK-SYNC] {msg}");
                result.errors.push(msg);
            }
        }
    }

    if result.imported > 0 {
        log::info!(
            "[GROK-SYNC] 同步完成: 导入 {} 条, 跳过 {} 条, 扫描 {} 个文件, 延后 {} 个文件",
            result.imported,
            result.skipped,
            result.files_scanned,
            result.deferred_files
        );
    }

    Ok(result)
}

/// 收集所有 Grok 会话的 updates.jsonl（含归档会话，与会话浏览器同根）
fn collect_grok_updates_files() -> Vec<PathBuf> {
    let mut files = Vec::new();
    for root in crate::session_manager::providers::grokbuild::session_roots() {
        collect_files_named(&root, "updates.jsonl", &mut files, 0);
    }
    files
}

/// 2.0（unified / agent-host）存储根目录名：CLI 用 `agent-host`，桌面版用 `agent-host-daemon`。
const HOST_STORAGE_ROOTS: [&str; 2] = ["agent-host", "agent-host-daemon"];
/// 2.0 会话用量文件上限。usage.json 只有逐轮计数，正常远小于此值；封顶防异常大文件。
const MAX_HOST_USAGE_FILE_BYTES: u64 = 8 * 1024 * 1024;

/// 收集 Grok Build 2.0 的 `usage.json`：`<grok home>/{agent-host,agent-host-daemon}/sessions/<id>/usage.json`
fn collect_host_usage_files() -> Vec<PathBuf> {
    let mut files = Vec::new();
    for root in host_usage_roots() {
        collect_host_usage_files_in(&root, &mut files);
    }
    files
}

fn host_usage_roots() -> Vec<PathBuf> {
    let config_dir = crate::grok_config::get_grok_config_dir();
    HOST_STORAGE_ROOTS
        .iter()
        .map(|name| config_dir.join(name).join("sessions"))
        .collect()
}

/// 这个会话有没有 2.0 的 `usage.json`：有就由本模块按它记账，桌面端 hook 的记录要跳过。
pub(crate) fn host_session_has_usage_file(session_id: &str) -> bool {
    host_usage_roots()
        .iter()
        .any(|root| root.join(session_id).join("usage.json").is_file())
}

/// 固定深度收集：`<sessions>/<session-id>/usage.json`。跳过 symlink（不跟随）。
fn collect_host_usage_files_in(sessions_dir: &Path, files: &mut Vec<PathBuf>) {
    let entries = match fs::read_dir(sessions_dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return,
        Err(e) => {
            log::warn!(
                "[GROK-SYNC] 读取 2.0 会话目录失败 {}: {e}",
                sessions_dir.display()
            );
            return;
        }
    };
    for entry in entries.flatten() {
        let session_dir = entry.path();
        let metadata = entry.metadata();
        if metadata.as_ref().map(|m| m.is_symlink()).unwrap_or(false) {
            log::info!(
                "[GROK-SYNC] 跳过符号链接会话目录（不跟随）: {}",
                session_dir.display()
            );
            continue;
        }
        if !metadata.as_ref().map(|m| m.is_dir()).unwrap_or(false) {
            continue;
        }
        let usage_path = session_dir.join("usage.json");
        let Ok(usage_meta) = fs::symlink_metadata(&usage_path) else {
            continue;
        };
        if usage_meta.file_type().is_symlink() || !usage_meta.is_file() {
            continue;
        }
        if usage_meta.len() > MAX_HOST_USAGE_FILE_BYTES {
            log::warn!(
                "[GROK-SYNC] 跳过超过 {} 字节的 usage.json: {}",
                MAX_HOST_USAGE_FILE_BYTES,
                usage_path.display()
            );
            continue;
        }
        files.push(usage_path);
    }
}

/// 2.0 `usage.json` 的数值字段宽松解析：缺失、`null`、浮点、字符串化数字都按可转换值处理，
/// 单个字段类型异常不得让整个会话的所有轮次丢失。
fn host_json_u64(value: Option<&serde_json::Value>) -> u64 {
    let number = |n: &serde_json::Number| {
        n.as_u64().or_else(|| {
            n.as_f64()
                .filter(|f| f.is_finite() && *f >= 0.0)
                .map(|f| f as u64)
        })
    };
    match value {
        Some(serde_json::Value::Number(n)) => number(n).unwrap_or(0),
        Some(serde_json::Value::String(s)) => {
            let s = s.trim();
            s.parse::<u64>()
                .ok()
                .or_else(|| {
                    s.parse::<f64>()
                        .ok()
                        .filter(|f| f.is_finite() && *f >= 0.0)
                        .map(|f| f as u64)
                })
                .unwrap_or(0)
        }
        _ => 0,
    }
}

fn host_json_bool(value: Option<&serde_json::Value>) -> bool {
    match value {
        Some(serde_json::Value::Bool(b)) => *b,
        Some(serde_json::Value::String(s)) => matches!(s.trim(), "true" | "1"),
        Some(serde_json::Value::Number(n)) => n.as_i64() == Some(1),
        _ => false,
    }
}

fn host_json_string(value: Option<&serde_json::Value>) -> Option<String> {
    match value? {
        serde_json::Value::String(s) => {
            let trimmed = s.trim();
            (!trimmed.is_empty()).then(|| trimmed.to_string())
        }
        _ => None,
    }
}

/// `endedAt`：标准为 RFC3339 字符串；容忍数字形式的时间戳（秒或毫秒）。
fn host_turn_ended_at_ms(value: Option<&serde_json::Value>) -> Option<i64> {
    match value? {
        serde_json::Value::String(s) => chrono::DateTime::parse_from_rfc3339(s.trim())
            .ok()
            .map(|dt| dt.timestamp_millis()),
        serde_json::Value::Number(n) => n.as_i64().filter(|raw| *raw > 0).map(|raw| {
            if raw >= 100_000_000_000 {
                raw
            } else {
                raw.saturating_mul(1000)
            }
        }),
        _ => None,
    }
}

fn host_counters_from_value(value: &serde_json::Value) -> GrokCounters {
    GrokCounters {
        input: host_json_u64(value.get("inputTokens")),
        output: host_json_u64(value.get("outputTokens")),
        cached: host_json_u64(value.get("cachedReadTokens")),
        api_ms: host_json_u64(value.get("apiDurationMs")),
        model_calls: host_json_u64(value.get("modelCalls")),
        cost_ticks: host_json_u64(value.get("costUsdTicks")),
        cost_partial: host_json_bool(value.get("costIsPartial")),
    }
}

/// `meta.json` 里 `origin` 为这些值时表示会话是从旧版 Grok Build / Cursor CLI 导入的副本，
/// 导入前的用量已由旧 `updates.jsonl` 导入器记账。`migrated-from-renderer-cas` 是 2.0 自身旧格式
/// 的迁移来源，也是分叉会话的 `origin`（实测 2.0.21），旧导入器从未读过它，不作导入信号。
const IMPORTED_HOST_ORIGINS: [&str; 3] = ["legacy-grok", "cursor-cli", "agent-host-registry"];

/// 2.0 导入旧会话时在会话目录留下的标记文件（`grok-imported-*`）。
/// 有标记即表示该会话由旧版 Grok Build / Cursor CLI 导入（分叉导入会话时子目录会继承
/// `grok-imported-model`）。注意 `grok-imported-created-at` 的内容是旧会话的创建时间，
/// 不是导入时间——导入时刻取 `meta.json.createdAtMs`。
const HOST_IMPORT_MARKERS: [&str; 3] = [
    "grok-imported-created-at",
    "grok-imported-updated-at",
    "grok-imported-model",
];

/// 分叉会话的标记：`grok-fork`（内容为源会话 ID）、`grok-fork-created-at`（RFC3339 分叉时刻），
/// 以及 `/btw` 侧问分叉的 `grok-side-question`（未实测其配套时间标记，缺失时回退 createdAtMs）。
const HOST_FORK_MARKERS: [&str; 3] = ["grok-fork", "grok-fork-created-at", "grok-side-question"];

/// 2.0 `usage.json` 中哪些轮次计入本机 2.0 流量。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HostTurnGate {
    /// 原生会话：全部轮次都可计入。
    All,
    /// 导入或分叉副本：只计 `ended_at_ms` 严格晚于截止时刻的轮次；不晚于截止的属于
    /// 源存储/源会话，已由对应导入器或源会话记账。
    AfterMs(i64),
    /// 没有任何时间依据的导入/分叉副本：整会话跳过。
    SkipAll,
}

/// 判定 2.0 会话的轮次门槛。
///
/// - 导入信号：`grok-imported-*` 标记，或 `meta.json.origin` 在 [`IMPORTED_HOST_ORIGINS`]；
/// - 分叉信号：`grok-fork*` / `grok-side-question` 标记；
/// - 截止时刻：分叉取 `grok-fork-created-at`，缺失取 `meta.json.createdAtMs`；导入取
///   `meta.json.createdAtMs`（实测 2.0.21 为导入时刻，续聊只更新 `updatedAtMs`）；
///   `createdAtMs` 缺失的旧 `meta.json` 若有 ISO 字符串 `createdAt` 则兜底解析；
/// - `meta.json` 存在但读不出来/解析失败时无法确认 origin 与时间依据，按保守整会话
///   跳过，且调用方不推进游标（见 [`HostGateDecision::meta_read_failed`]）；
/// - 两者都不是按原生会话处理（无 `meta.json` 也可）。
fn host_session_turn_gate(session_dir: &Path) -> HostGateDecision {
    let is_imported = HOST_IMPORT_MARKERS
        .iter()
        .any(|marker| session_dir.join(marker).exists());
    let is_fork = HOST_FORK_MARKERS
        .iter()
        .any(|marker| session_dir.join(marker).exists());

    let meta_path = session_dir.join("meta.json");
    let (meta, meta_read_failed) = match fs::read(&meta_path) {
        Ok(raw) => match serde_json::from_slice::<serde_json::Value>(&raw) {
            Ok(value) => (Some(value), false),
            Err(e) => {
                log::warn!(
                    "[GROK-SYNC] meta.json 解析失败 {}: {e}",
                    meta_path.display()
                );
                (None, true)
            }
        },
        Err(e) if e.kind() == io::ErrorKind::NotFound => (None, false),
        Err(e) => {
            log::warn!(
                "[GROK-SYNC] 读取 meta.json 失败 {}: {e}",
                meta_path.display()
            );
            (None, true)
        }
    };
    let meta_read_failed = meta_read_failed && meta_path.exists();
    let is_imported = is_imported
        || meta
            .as_ref()
            .and_then(|m| m.get("origin").and_then(|v| v.as_str()))
            .is_some_and(|origin| IMPORTED_HOST_ORIGINS.contains(&origin));

    if !is_imported && !is_fork {
        // meta.json 存在却读不出来/解析失败时无法确认它是否写了非原生 origin：
        // 保守按整会话跳过，且不推进游标，等文件恢复可读后再判定。
        return HostGateDecision {
            gate: if meta_read_failed {
                HostTurnGate::SkipAll
            } else {
                HostTurnGate::All
            },
            meta_read_failed,
        };
    }

    let cutoff_ms = if is_fork {
        fs::read_to_string(session_dir.join("grok-fork-created-at"))
            .ok()
            .and_then(|text| chrono::DateTime::parse_from_rfc3339(text.trim()).ok())
            .map(|dt| dt.timestamp_millis())
    } else {
        None
    }
    .or_else(|| meta.as_ref().and_then(host_meta_created_at_ms));

    HostGateDecision {
        gate: cutoff_ms.map_or(HostTurnGate::SkipAll, HostTurnGate::AfterMs),
        meta_read_failed,
    }
}

/// [`host_session_turn_gate`] 的结果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct HostGateDecision {
    gate: HostTurnGate,
    /// `meta.json` 存在但读取/解析失败：此时跳过是临时性的，不能推进游标。
    meta_read_failed: bool,
}

/// 合法截止时刻的最早值（2020-01-01）：低于此值说明写入的是秒级时间戳或占位值，
/// 不能当作可信截止（否则会得到 1970 年的截止并静默关闭门控）。
const MIN_HOST_CUTOFF_MS: i64 = 1_577_836_800_000;

/// `meta.json` 的创建时间（毫秒）：优先数字 `createdAtMs`，回退 RFC3339 字符串 `createdAt`。
/// 秒级时间戳（< 1e11）按 ×1000 解释；仍低于 [`MIN_HOST_CUTOFF_MS`] 的值视为缺失
/// （占位 0/小正数不是可信的截止时刻，会把全部轮次放行 → 走 `SkipAll`）。
fn host_meta_created_at_ms(meta: &serde_json::Value) -> Option<i64> {
    let raw = meta
        .get("createdAtMs")
        .and_then(|v| {
            v.as_i64()
                .or_else(|| v.as_f64().map(|f| f as i64))
                .or_else(|| v.as_str().and_then(|s| s.trim().parse().ok()))
        })
        .or_else(|| {
            meta.get("createdAt")
                .and_then(|v| v.as_str())
                .and_then(|ts| chrono::DateTime::parse_from_rfc3339(ts).ok())
                .map(|dt| dt.timestamp_millis())
        })?;
    let ms = if raw > 0 && raw < 100_000_000_000 {
        raw.saturating_mul(1000)
    } else {
        raw
    };
    (ms >= MIN_HOST_CUTOFF_MS).then_some(ms)
}

/// 参与 2.0 轮次门槛判定的同目录 sibling 文件（marker 与时间依据）。
/// 它们不在 `usage.json` 的 mtime 游标里，但实测分叉/导入时 `meta.json` 可晚于
/// `usage.json` 落盘且后续 marker 可能补写；把这些文件的存在性+大小+mtime 指纹随游标
/// 保存，任一变化都触发重扫（否则 `SkipAll` 推进游标会永久漏记，或降级 native 双算）。
const HOST_GATE_SIBLINGS: [&str; 7] = [
    "grok-imported-created-at",
    "grok-imported-updated-at",
    "grok-imported-model",
    "grok-fork",
    "grok-fork-created-at",
    "grok-side-question",
    "meta.json",
];

/// 计算 gate sibling 指纹（`<name>:<len>:<mtime_nanos>` 用 `|` 连接；缺失记 `-`）。
/// 文件不存在与不可读都视为缺失（与 gate 的 `exists()`/读取语义一致）。
fn host_gate_siblings_fingerprint(session_dir: &Path) -> String {
    let mut parts = Vec::with_capacity(HOST_GATE_SIBLINGS.len());
    for name in HOST_GATE_SIBLINGS {
        let path = session_dir.join(name);
        match fs::symlink_metadata(&path) {
            Ok(meta) => parts.push(format!(
                "{name}:{}:{}",
                meta.len(),
                metadata_modified_nanos(&meta)
            )),
            Err(_) => parts.push(format!("{name}:-")),
        }
    }
    parts.join("|")
}

/// 2.0 的思考强度存同目录 `grok-session-effort`（两行：`<model>\n<effort>`），只在新轮次导入时读取。
fn host_session_reasoning_effort(session_dir: &Path) -> Option<String> {
    let text = fs::read_to_string(session_dir.join("grok-session-effort")).ok()?;
    let effort = text.lines().nth(1)?.trim().to_ascii_lowercase();
    (!effort.is_empty()).then_some(effort)
}

/// 解析 2.0 `usage.json` 为逐轮用量事件（字段口径与 1.x `turn_completed` 相同）。
///
/// 逐 turn 容错：顶层 JSON 必须合法，`turns` 必须是数组；单个 turn/字段类型异常
/// （null、浮点、字符串化数字、数字时间戳）只跳过该 turn 或按宽松规则取值，
/// 不让整份文件的所有轮次一起丢失。
fn parse_host_usage_events(
    session_id: &str,
    content: &str,
) -> Result<Vec<(String, GrokUsageEvent)>, AppError> {
    let file: serde_json::Value = serde_json::from_str(content)
        .map_err(|e| AppError::Config(format!("usage.json 解析失败: {e}")))?;
    let session_id =
        host_json_string(file.get("sessionId")).unwrap_or_else(|| session_id.to_string());
    let Some(turns) = file.get("turns").and_then(|v| v.as_array()) else {
        log::warn!(
            "[GROK-SYNC] usage.json 缺少 turns 数组（或类型异常），按空会话处理: session={session_id}"
        );
        return Ok(Vec::new());
    };
    let mut events = Vec::new();
    let mut used_fallback_keys = std::collections::HashSet::new();
    for (idx, turn) in turns.iter().enumerate() {
        if !turn.is_object() {
            log::warn!(
                "[GROK-SYNC] usage.json turns[{idx}] 不是对象，已跳过: session={session_id}"
            );
            continue;
        }
        let Some(ended_ms) = host_turn_ended_at_ms(turn.get("endedAt")) else {
            continue;
        };
        let created_at = ended_ms.div_euclid(1000);
        let mut per_model: Vec<(String, GrokCounters)> = Vec::new();
        if let Some(model_usage) = turn.get("modelUsage").and_then(|v| v.as_object()) {
            for (model, counters) in model_usage {
                if !counters.is_object() {
                    continue;
                }
                per_model.push((model.clone(), host_counters_from_value(counters)));
            }
        }
        if per_model.is_empty() {
            per_model.push(("unknown".to_string(), host_counters_from_value(turn)));
        }
        per_model.retain(|(_, counters)| !counters.is_zero());
        if per_model.is_empty() {
            continue;
        }
        per_model.sort_by(|a, b| a.0.cmp(&b.0));
        // 缺 turnId 时回退键 = `turn{N}`（与历史行兼容），同号首次之后的重复轮次补
        // 文件内位置索引 `turn{N}#{idx}`：既不让同号轮次 UPSERT 互相覆盖，也不让
        // 之前已入账的 `turn{N}` 行因换键在重扫时再插一份。
        let turn_key = match host_json_string(turn.get("turnId")) {
            Some(id) => id,
            None => {
                let turn_number = host_json_u64(turn.get("turnNumber"));
                let base = format!("turn{turn_number}");
                if used_fallback_keys.insert(base.clone()) {
                    base
                } else {
                    format!("turn{turn_number}#{idx}")
                }
            }
        };
        events.push((
            session_id.clone(),
            GrokUsageEvent {
                created_at,
                created_at_ms: ended_ms,
                prompt_id: turn_key,
                cost_is_partial: host_json_bool(turn.get("costIsPartial")),
                per_model,
            },
        ));
    }
    Ok(events)
}

/// 同步单个 2.0 `usage.json`。使用 mtime 游标：文件被整体重写，mtime 变化即重读，
/// 逐轮 UPSERT 保证幂等。同目录的 gate sibling 文件（meta/marker）指纹保存在
/// `parser_state`，任一变化都触发重评；单个文件的所有轮次在一个事务内批量写入，
/// 单轮失败只回滚该轮的 savepoint，不影响其它轮次与游标。
fn sync_single_host_usage_file(
    db: &Database,
    file_path: &Path,
    cursors: &std::collections::HashMap<String, crate::services::session_usage::SyncCursor>,
) -> Result<SessionSyncResult, AppError> {
    let file_path_str = file_path.to_string_lossy().to_string();
    let metadata = fs::metadata(file_path)
        .map_err(|e| AppError::Config(format!("无法读取文件元数据: {e}")))?;
    let file_modified = metadata_modified_nanos(&metadata);
    let session_dir = file_path.parent().unwrap_or(file_path);
    let sibling_fp = host_gate_siblings_fingerprint(session_dir);
    let cursor = cursors.get(&file_path_str);
    if cursor.is_some_and(|c| {
        file_modified <= c.last_modified && c.parser_state.as_deref() == Some(sibling_fp.as_str())
    }) {
        return Ok(SessionSyncResult::default());
    }

    let decision = host_session_turn_gate(session_dir);
    if decision.gate == HostTurnGate::SkipAll {
        if decision.meta_read_failed {
            // meta.json 存在但暂不可读：可能是写入中的瞬时状态，不推进游标，
            // 下一轮再判定（sibling 指纹变化也会触发重扫）。
            let result = SessionSyncResult {
                deferred_files: 1,
                ..Default::default()
            };
            return Ok(result);
        }
        // 无时间依据的导入/分叉副本：无法区分旧轮次与新轮次，整体跳过并推进游标
        update_host_sync_state(db, &file_path_str, file_modified, Some(&sibling_fp))?;
        return Ok(SessionSyncResult::default());
    }

    let content = fs::read_to_string(file_path)
        .map_err(|e| AppError::Config(format!("无法读取 usage.json: {e}")))?;
    let session_dir_name = session_dir
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("unknown");
    let events = parse_host_usage_events(session_dir_name, &content)?;
    let reasoning_effort = host_session_reasoning_effort(session_dir);
    let turn_gate = decision.gate;

    let mut result = SessionSyncResult {
        files_scanned: 1,
        ..Default::default()
    };
    let now = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let mut deferred = false;

    let conn = lock_conn!(db.conn);
    let mut tx = conn
        .unchecked_transaction()
        .map_err(|e| AppError::Database(format!("开启 Grok Build 2.0 批量事务失败: {e}")))?;

    for (session_id, event) in &events {
        // 导入/分叉截止：不晚于截止的轮次属于旧存储或源会话，不计入也不记收据。
        // 与沉降窗一致，进跳过计数的是仍可能存在的新轮/模型行。
        if let HostTurnGate::AfterMs(cutoff_ms) = turn_gate {
            if event.created_at_ms <= cutoff_ms {
                let cutoff_secs = cutoff_ms.div_euclid(1000);
                if now.saturating_sub(cutoff_secs) >= SETTLE_WINDOW_SECONDS {
                    result.skipped += event.per_model.len() as u32;
                }
                continue;
            }
        }
        // 沉降窗：有未沉降的轮次时本轮不推进游标、整文件下轮重读（未沉降轮不导入，
        // 已沉降轮 UPSERT 无变化计入 skipped）
        if now.saturating_sub(event.created_at) < SETTLE_WINDOW_SECONDS {
            deferred = true;
            continue;
        }
        let takeover_active = has_recent_grokbuild_proxy_activity(&tx, event.created_at)?;
        for (model, turn) in &event.per_model {
            let request_id = format!("grok_session:{session_id}:{}:{model}", event.prompt_id);
            if takeover_active {
                // 已由代理行记账：写永久收据，明细被 rollup 剪掉后重读不再补插
                record_grok_dedup_tombstone(&tx, &request_id)?;
                result.skipped += 1;
                continue;
            }
            if grok_turn_pruned_and_recorded(&tx, &request_id)? {
                // 明细已被 rollup 剪掉且收据已在：直接跳过，不建 savepoint、不查定价
                result.skipped += 1;
                continue;
            }
            let sp = tx
                .savepoint()
                .map_err(|e| AppError::Database(format!("创建 Grok Build 2.0 保存点失败: {e}")))?;
            match insert_grok_session_entry_on_conn(
                &sp,
                &request_id,
                turn,
                event.cost_is_partial || turn.cost_partial,
                model,
                reasoning_effort.as_deref(),
                session_id,
                event.created_at,
            ) {
                Ok(inserted) => {
                    sp.commit().map_err(|e| {
                        AppError::Database(format!("提交 Grok Build 2.0 保存点失败: {e}"))
                    })?;
                    if inserted {
                        result.imported += 1;
                    } else {
                        result.skipped += 1;
                    }
                }
                Err(e) => {
                    drop(sp);
                    log::warn!("[GROK-SYNC] 插入失败 ({request_id}): {e}");
                    result.skipped += 1;
                }
            }
        }
    }

    if deferred {
        result.deferred_files += 1;
    } else {
        update_host_sync_state_on_conn(&tx, &file_path_str, file_modified, Some(&sibling_fp))?;
    }
    tx.commit()
        .map_err(|e| AppError::Database(format!("提交 Grok Build 2.0 批量事务失败: {e}")))?;

    Ok(result)
}

/// 2.0 的同步状态写入：连同 gate sibling 指纹一起保存。
fn update_host_sync_state(
    db: &Database,
    file_path: &str,
    last_modified: i64,
    parser_state: Option<&str>,
) -> Result<(), AppError> {
    let conn = lock_conn!(db.conn);
    update_host_sync_state_on_conn(&conn, file_path, last_modified, parser_state)
}

fn update_host_sync_state_on_conn(
    conn: &rusqlite::Connection,
    file_path: &str,
    last_modified: i64,
    parser_state: Option<&str>,
) -> Result<(), AppError> {
    let now = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    conn.prepare_cached(
        "INSERT INTO session_log_sync
         (file_path, last_modified, last_line_offset, last_synced_at, parser_state)
         VALUES (?1, ?2, 0, ?3, ?4)
         ON CONFLICT(file_path) DO UPDATE SET
             last_modified = excluded.last_modified,
             last_line_offset = 0,
             last_synced_at = excluded.last_synced_at,
             last_byte_offset = NULL,
             last_tail_fingerprint = NULL,
             parser_state = excluded.parser_state",
    )
    .and_then(|mut stmt| {
        stmt.execute(rusqlite::params![
            file_path,
            last_modified,
            now,
            parser_state
        ])
    })
    .map_err(|e| AppError::Database(format!("更新 Grok Build 2.0 同步状态失败: {e}")))?;
    Ok(())
}

/// 明细已被 rollup 剪掉、但永久收据已在：该轮早已入账（或由代理行记账），可跳过。
fn grok_turn_pruned_and_recorded(
    conn: &rusqlite::Connection,
    request_id: &str,
) -> Result<bool, AppError> {
    let detail_exists: bool = conn
        .prepare_cached("SELECT EXISTS(SELECT 1 FROM proxy_request_logs WHERE request_id = ?1)")
        .and_then(|mut stmt| stmt.query_row(rusqlite::params![request_id], |row| row.get(0)))
        .map_err(|e| AppError::Database(format!("查询 Grok Build 会话明细失败: {e}")))?;
    if detail_exists {
        return Ok(false);
    }
    grok_dedup_receipt_exists(conn, request_id)
}

/// 单行上限。turn_completed 用量事件只有几 KiB；超限的是工具结果/正文
/// 载荷行，跳过不解析。禁止整文件 `read_to_string`——Grok 活跃会话的
/// updates.jsonl 几天就能到几十～上百 MiB，50 MiB 整文件封顶会把后续
/// token 全部漏记。
const MAX_GROK_LINE_BYTES: usize = 8 * 1024 * 1024;
/// 递归收集 session 日志时的最大目录深度，防止 symlink 循环导致栈溢出。
const MAX_COLLECT_DEPTH: usize = 16;

/// 递归收集目录下指定文件名的文件（容忍布局深度变化，对齐会话浏览器的做法）
fn collect_files_named(root: &Path, name: &str, files: &mut Vec<PathBuf>, depth: usize) {
    if depth > MAX_COLLECT_DEPTH {
        log::warn!(
            "Grok session directory traversal exceeded max depth {} at {}",
            MAX_COLLECT_DEPTH,
            root.display()
        );
        return;
    }
    let Ok(entries) = fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        // `entry.metadata()` 不跟随符号链接（不同于 `path.is_dir()`），这里据此
        // **无条件跳过一切 symlink**：目录 symlink 不递归（避免循环），文件
        // symlink 也不收集——同名文件若经 symlink 指向 sessions 根之外，会把用户
        // 意料之外的内容当作会话日志读入。代价：把 sessions 目录整体做成 symlink
        // 的用户会同步不到数据，所以跳过必须留日志，便于排查"用量数据静默缺失"。
        let metadata = entry.metadata();
        if metadata.as_ref().map(|m| m.is_symlink()).unwrap_or(false) {
            log::info!("[GROK-SYNC] 跳过符号链接（不跟随）: {}", path.display());
            continue;
        }
        let is_dir = metadata.as_ref().map(|m| m.is_dir()).unwrap_or(false);
        if is_dir {
            collect_files_named(&path, name, files, depth + 1);
        } else if path.file_name().and_then(|n| n.to_str()) == Some(name) {
            files.push(path);
        }
    }
}

/// 同步单个 updates.jsonl 文件。游标来自调用方批量预取。
fn sync_single_grok_file(
    db: &Database,
    file_path: &Path,
    cursors: &std::collections::HashMap<String, crate::services::session_usage::SyncCursor>,
) -> Result<SessionSyncResult, AppError> {
    let file_path_str = file_path.to_string_lossy().to_string();

    let metadata = fs::metadata(file_path)
        .map_err(|e| AppError::Config(format!("无法读取文件元数据: {e}")))?;
    let file_modified = metadata_modified_nanos(&metadata);
    let file_size = metadata.len() as i64;

    let cursor = cursors.get(&file_path_str);
    let last_modified = cursor.map_or(0, |c| c.last_modified);
    if file_modified <= last_modified {
        return Ok(SessionSyncResult::default());
    }

    // 会话 ID = 会话目录名（与 summary.json 的 info.id 一致）。request_id
    // 唯一性押在该 UUIDv7 全局唯一上：同 ID 的归档/活跃副本经 UPSERT 幂等
    // 收敛（有意），不同 <enc-cwd> 下撞 ID 视为不可能。
    let session_id = file_path
        .parent()
        .and_then(|dir| dir.file_name())
        .and_then(|n| n.to_str())
        .unwrap_or("unknown")
        .to_string();
    let reasoning_effort = grok_session_reasoning_effort(file_path);

    let last_byte_offset = cursor.and_then(|c| c.last_byte_offset);
    // 升级前 Grok 把 last_line_offset 写成「已解析事件数」而不是行号/字节。
    // 有字节游标后不再读它。NULL 时跳过前 N 个 turn_completed，补进 50 MiB
    // 封顶漏掉的后续轮次；不能从头重导——rollup 剪掉明细后会双算。
    let skip_events = if last_byte_offset.is_some() {
        0
    } else {
        cursor.map_or(0, |c| c.last_line_offset.max(0))
    };

    let start_byte = last_byte_offset.unwrap_or(0);
    if start_byte > file_size {
        log::warn!(
            "[GROK-SYNC] 文件被截断，游标钉至 EOF、不重放旧区间: {}",
            file_path.display()
        );
        update_byte_sync_state(db, &file_path_str, file_modified, file_size)?;
        return Ok(SessionSyncResult::default());
    }

    let mut file =
        fs::File::open(file_path).map_err(|e| AppError::Config(format!("无法打开文件: {e}")))?;
    if start_byte > 0 {
        file.seek(SeekFrom::Start(start_byte as u64))
            .map_err(|e| AppError::Config(format!("无法定位会话日志: {e}")))?;
    }
    let mut reader = BufReader::new(file);

    let now = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);

    let mut result = SessionSyncResult::default();
    let mut deferred = false;
    let mut committed_offset = start_byte;
    let mut event_idx: i64 = 0;

    loop {
        let line_start = committed_offset;
        let line = match read_capped_jsonl_line(&mut reader, MAX_GROK_LINE_BYTES) {
            Ok(GrokLine::Eof) => break,
            Ok(line) => line,
            Err(e) => {
                log::warn!(
                    "[GROK-SYNC] 读取中断 {} @{}: {e}",
                    file_path.display(),
                    line_start
                );
                break;
            }
        };

        let consumed = match &line {
            GrokLine::Complete(buf) => buf.len() as i64,
            GrokLine::Oversized { consumed } => *consumed,
            GrokLine::Eof => 0,
        };

        let buf = match line {
            GrokLine::Oversized { .. } => {
                committed_offset = line_start + consumed;
                continue;
            }
            GrokLine::Complete(buf) => buf,
            GrokLine::Eof => break,
        };

        if !buf.ends_with(b"\n") {
            // 未写完的尾行：游标停在行首，下一轮补全后再解析。
            break;
        }

        let event = std::str::from_utf8(&buf)
            .ok()
            .and_then(parse_grok_usage_event_line);
        let Some(event) = event else {
            committed_offset = line_start + consumed;
            continue;
        };

        event_idx += 1;
        if event_idx <= skip_events {
            committed_offset = line_start + consumed;
            continue;
        }

        // 沉降窗：事件按 append 顺序时间单调，遇到第一条未沉降的事件即停，
        // 后续事件与它一起等下一轮（保持"文件前缀已导入"的简单不变量）。
        // 游标不越过该行，下一轮从这里续读，不再整文件重扫。
        if now.saturating_sub(event.created_at) < SETTLE_WINDOW_SECONDS {
            deferred = true;
            break;
        }

        // 接管守卫按事件时刻判定一次，整条事件的所有模型行同进退；
        // 被守卫跳过的 token 已由代理行记账，跳过即终态（同步状态照常
        // 推进）。已知局限：守卫无 session 维度，见 usage_stats.rs 注释。
        let takeover_active = {
            let conn = lock_conn!(db.conn);
            has_recent_grokbuild_proxy_activity(&conn, event.created_at)?
        };

        for (model, turn) in &event.per_model {
            if turn.is_zero() {
                continue;
            }

            // 幂等键锚定上游稳定 ID（prompt_id 是每轮唯一的 UUID），不含文件
            // 内序号：updates.jsonl 前缀被改写（如 rewind 截断）导致事件序号
            // 前移时，幸存轮次仍命中原行不会双算；被移除轮次的行保留——
            // rewind 不退还已消耗的 token，留存即正确记账。若上游对同一
            // prompt_id 写多条 turn_completed（未观测到），UPSERT 取后者，
            // 方向是少记不双算。prompt_id 缺失时回退 "idx{N}"（UUID 形态的
            // prompt_id 不可能与之撞名）。增量续读时全局序号未知，改用行首
            // 字节偏移，避免与文件前部的 idx 撞键。
            let turn_key = if event.prompt_id.is_empty() {
                if start_byte == 0 {
                    format!("idx{}", event_idx - 1)
                } else {
                    format!("off{line_start}")
                }
            } else {
                event.prompt_id.clone()
            };
            let request_id = format!("grok_session:{session_id}:{turn_key}:{model}");
            if takeover_active {
                // 计入 skipped（对齐 gemini 指纹去重跳过的语义：未入账，代理
                // 行权威）。勿改用 suspected_duplicates——codex 对它的语义相反
                // （已入账待查），而 merge() 会把两义直接求和。
                // 写永久收据：明细被 rollup 剪掉后若文件重读（如游标丢失），
                // 不得把这轮当新轮次补插。
                let conn = lock_conn!(db.conn);
                record_grok_dedup_tombstone(&conn, &request_id)?;
                result.skipped += 1;
                continue;
            }
            match insert_grok_session_entry(
                db,
                &request_id,
                turn,
                event.cost_is_partial || turn.cost_partial,
                model,
                reasoning_effort.as_deref(),
                &session_id,
                event.created_at,
            ) {
                Ok(true) => result.imported += 1,
                Ok(false) => result.skipped += 1,
                Err(e) => {
                    log::warn!("[GROK-SYNC] 插入失败 ({request_id}): {e}");
                    result.skipped += 1;
                }
            }
        }

        committed_offset = line_start + consumed;
    }

    if deferred {
        result.deferred_files += 1;
        // 推进字节游标、保留旧 mtime：文件不再增长时沉降窗到期仍能续读。
        update_byte_sync_state(db, &file_path_str, last_modified, committed_offset)?;
    } else {
        update_byte_sync_state(db, &file_path_str, file_modified, committed_offset)?;
    }

    Ok(result)
}

/// Grok Build 不逐轮记录思考强度，只有 summary.json 的会话当前档位。只在
/// 新轮次导入时读取：活跃会话里与刚结束的轮次一致，已入库的轮次不再改写。
fn grok_session_reasoning_effort(file_path: &Path) -> Option<String> {
    let summary = fs::read(file_path.parent()?.join("summary.json")).ok()?;
    let summary: serde_json::Value = serde_json::from_slice(&summary).ok()?;
    let effort = summary
        .get("reasoning_effort")?
        .as_str()?
        .trim()
        .to_ascii_lowercase();
    (!effort.is_empty()).then_some(effort)
}

enum GrokLine {
    Eof,
    Complete(Vec<u8>),
    Oversized { consumed: i64 },
}

/// 读一行，超长则丢弃内容只计消耗字节，避免工具载荷把进程内存打满。
fn read_capped_jsonl_line<R: BufRead>(reader: &mut R, max: usize) -> io::Result<GrokLine> {
    let mut buf = Vec::new();
    loop {
        let available = reader.fill_buf()?;
        if available.is_empty() {
            return Ok(if buf.is_empty() {
                GrokLine::Eof
            } else {
                GrokLine::Complete(buf)
            });
        }
        if let Some(nl) = available.iter().position(|&b| b == b'\n') {
            let take = nl + 1;
            let total = buf.len() + take;
            if total > max {
                reader.consume(take);
                return Ok(GrokLine::Oversized {
                    consumed: total as i64,
                });
            }
            buf.extend_from_slice(&available[..take]);
            reader.consume(take);
            return Ok(GrokLine::Complete(buf));
        }
        if buf.len() + available.len() > max {
            let mut consumed = (buf.len() + available.len()) as i64;
            let n = available.len();
            reader.consume(n);
            loop {
                let available = reader.fill_buf()?;
                if available.is_empty() {
                    return Ok(GrokLine::Oversized { consumed });
                }
                if let Some(nl) = available.iter().position(|&b| b == b'\n') {
                    let take = nl + 1;
                    reader.consume(take);
                    consumed += take as i64;
                    return Ok(GrokLine::Oversized { consumed });
                }
                let n = available.len();
                reader.consume(n);
                consumed += n as i64;
            }
        }
        let n = available.len();
        buf.extend_from_slice(available);
        reader.consume(n);
    }
}

/// 从 updates.jsonl 内容解析出全部逐轮用量事件（保持文件顺序）
#[cfg(test)]
fn parse_grok_usage_events(content: &str) -> Vec<GrokUsageEvent> {
    content
        .lines()
        .filter_map(parse_grok_usage_event_line)
        .collect()
}

fn parse_grok_usage_event_line(line: &str) -> Option<GrokUsageEvent> {
    let line = line.trim();
    if line.is_empty() {
        return None;
    }
    let record = serde_json::from_str::<serde_json::Value>(line).ok()?;
    if record.get("method").and_then(|v| v.as_str()) != Some("_x.ai/session/update") {
        return None;
    }
    let update = record.get("params").and_then(|p| p.get("update"));
    // 只认 turn_completed（实测全体带 usage 的事件均为此类；判别字段是
    // sessionUpdate，serde internally-tagged）。字段缺失时向后兼容放行，
    // 但显式标为其它类型的事件即使带 usage 也不导入——中途快照若与轮末
    // 事件并存，双导会双算。
    let kind = update
        .and_then(|u| u.get("sessionUpdate"))
        .and_then(|v| v.as_str());
    if kind.is_some() && kind != Some("turn_completed") {
        return None;
    }
    let usage = update
        .and_then(|u| u.get("usage"))
        .filter(|u| u.is_object())?;
    // 沉降窗与接管守卫都依赖事件时刻，没有时间戳的事件无法安全导入。
    let created_at = parse_event_timestamp(record.get("timestamp"))?;

    let prompt_id = update
        .and_then(|u| u.get("prompt_id"))
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();

    let mut per_model: Vec<(String, GrokCounters)> = usage
        .get("modelUsage")
        .and_then(|m| m.as_object())
        .map(|map| {
            map.iter()
                .map(|(model, counters)| (model.clone(), parse_grok_counters(counters)))
                .collect()
        })
        .unwrap_or_default();
    if per_model.is_empty() {
        // 缺 modelUsage 时退回顶层逐轮值；模型名未知，交由查价层兜底。
        per_model.push(("unknown".to_string(), parse_grok_counters(usage)));
    }
    // modelUsage 是 JSON object，遍历序不保证稳定；排序保证插入顺序
    // 与日志在多次重扫间确定。
    per_model.sort_by(|a, b| a.0.cmp(&b.0));

    Some(GrokUsageEvent {
        created_at,
        created_at_ms: created_at.saturating_mul(1000),
        prompt_id,
        cost_is_partial: usage
            .get("costIsPartial")
            .and_then(|v| v.as_bool())
            .unwrap_or(false),
        per_model,
    })
}

fn parse_grok_counters(value: &serde_json::Value) -> GrokCounters {
    let get = |key: &str| value.get(key).and_then(|v| v.as_u64()).unwrap_or(0);
    GrokCounters {
        input: get("inputTokens"),
        output: get("outputTokens"),
        cached: get("cachedReadTokens"),
        api_ms: get("apiDurationMs"),
        model_calls: get("modelCalls"),
        cost_ticks: get("costUsdTicks"),
        cost_partial: value
            .get("costIsPartial")
            .and_then(|v| v.as_bool())
            .unwrap_or(false),
    }
}

/// updates.jsonl 顶层 `timestamp` 实测为数字 epoch 秒（勿与 summary.json 的
/// RFC3339 字符串混淆）；字符串形态仅作防御性兜底。
fn parse_event_timestamp(value: Option<&serde_json::Value>) -> Option<i64> {
    let value = value?;
    if let Some(n) = value.as_i64() {
        // 防未来毫秒形态：超过 1e11 视作毫秒
        return Some(if n > 100_000_000_000 { n / 1000 } else { n });
    }
    value
        .as_str()
        .and_then(|ts| chrono::DateTime::parse_from_rfc3339(ts).ok())
        .map(|dt| dt.timestamp())
}

/// 插入单条 Grok 会话记录到 proxy_request_logs（1.x 路径用：自带事务）。
#[allow(clippy::too_many_arguments)]
fn insert_grok_session_entry(
    db: &Database,
    request_id: &str,
    turn: &GrokCounters,
    cost_is_partial: bool,
    model: &str,
    reasoning_effort: Option<&str>,
    session_id: &str,
    created_at: i64,
) -> Result<bool, AppError> {
    let mut conn = lock_conn!(db.conn);
    let tx = conn
        .transaction()
        .map_err(|e| AppError::Database(format!("开启 Grok Build 会话日志事务失败: {e}")))?;
    let changed = insert_grok_session_entry_on_conn(
        &tx,
        request_id,
        turn,
        cost_is_partial,
        model,
        reasoning_effort,
        session_id,
        created_at,
    )?;
    tx.commit()
        .map_err(|e| AppError::Database(format!("提交 Grok Build 会话日志事务失败: {e}")))?;
    Ok(changed)
}

/// 在调用方已开启的事务/savepoint 连接上插入单条 Grok 会话记录。
/// 不 commit：调用方负责提交（2.0 路径用 savepoint 隔离单轮失败）。
#[allow(clippy::too_many_arguments)]
fn insert_grok_session_entry_on_conn(
    conn: &rusqlite::Connection,
    request_id: &str,
    turn: &GrokCounters,
    cost_is_partial: bool,
    model: &str,
    reasoning_effort: Option<&str>,
    session_id: &str,
    created_at: i64,
) -> Result<bool, AppError> {
    let clamp = |v: u64| v.min(u32::MAX as u64) as u32;
    let usage = TokenUsage {
        input_tokens: clamp(turn.input),
        output_tokens: clamp(turn.output),
        cache_read_tokens: clamp(turn.cached),
        cache_creation_tokens: 0,
        cache_creation_1h_tokens: 0,
        model: Some(model.to_string()),
        message_id: None,
    };
    let latency_ms = turn.api_ms.min(i64::MAX as u64) as i64;

    // 明细仍在（未到 rollup 剪枝）：只允许更新本导入器自己的行。同值重扫直接
    // 早退；不同来源撞键绝不改写。顺带补写永久收据，供明细被剪掉后判重。
    let existing: Option<(String, String, i64, i64, i64, i64)> = conn
        .prepare_cached(
            "SELECT COALESCE(data_source, 'proxy'), model, input_tokens, output_tokens,
                    cache_read_tokens, latency_ms
             FROM proxy_request_logs WHERE request_id = ?1",
        )
        .and_then(|mut stmt| {
            stmt.query_row(rusqlite::params![request_id], |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                    row.get(5)?,
                ))
            })
        })
        .optional()
        .map_err(|e| AppError::Database(format!("查询 Grok Build 会话日志失败: {e}")))?;
    if let Some((existing_source, old_model, old_input, old_output, old_cached, old_latency)) =
        existing
    {
        if existing_source != GROK_DATA_SOURCE {
            return Ok(false);
        }
        record_grok_dedup_tombstone(conn, request_id)?;
        if old_model == model
            && old_input == i64::from(usage.input_tokens)
            && old_output == i64::from(usage.output_tokens)
            && old_cached == i64::from(usage.cache_read_tokens)
            && old_latency == latency_ms
        {
            return Ok(false);
        }
    } else {
        // 明细已被 rollup_and_prune 汇总删除：收据在就说明这轮早已入账（或按接管
        // 守卫跳过/由代理行记账），不得补插，否则下次汇总再次累加。
        if grok_dedup_receipt_exists(conn, request_id)? {
            return Ok(false);
        }
    }
    record_grok_dedup_tombstone(conn, request_id)?;

    let pricing = find_model_pricing(conn, model);
    let multiplier = Decimal::from(1);
    let reported = turn.reported_cost_usd();
    // 插入成功（changed）后才发，避免重扫时重复刷日志
    let mut deferred_warn: Option<String> = None;

    // total_cost 取值优先级（🔴 回填机制只补 total<=0 的行、从不修正已有正值，
    // 见 backfill_missing_usage_costs；本导入器 UPSERT 也不因 cost 单独变化而
    // 更新——所以入账时就必须写对，事后没有修复路径）：
    // 1. 有自报且完整 → 以自报为准（上游 ground truth，定价漂移窗口内也准确；
    //    本地定价负责分项与漂移告警，漂移时分项与 total 允许暂不自洽）；
    // 2. 自报不完整（costIsPartial）→ 有本地价用本地全额复算（token 数完整），
    //    并抑制此时无意义的漂移告警；无价则仍用自报下界（好过记 0）；
    // 3. 无自报 → 本地复算；彻底无价才整单记 0。
    let (input_cost, output_cost, cache_read_cost, cache_creation_cost, total_cost) = match pricing
    {
        Some(p) => {
            let cost = CostCalculator::calculate_for_app("grokbuild", &usage, &p, multiplier);
            let total = match reported {
                Some(reported) if !cost_is_partial => {
                    // 偏差超 1%（微额下限 1e-6）即本地定价漂移——xAI 调价时
                    // 最早的可观测信号，提醒更新 seed/repair。
                    let tolerance = (reported * Decimal::new(1, 2)).max(Decimal::new(1, 6));
                    if (cost.total_cost - reported).abs() > tolerance {
                        deferred_warn = Some(format!(
                            "本地定价与 CLI 自报成本偏差超阈值，total 已以自报为准，请更新本地定价: model={model} local={} reported={reported} request_id={request_id}",
                            cost.total_cost
                        ));
                    }
                    reported
                }
                _ => cost.total_cost,
            };
            (
                cost.input_cost.to_string(),
                cost.output_cost.to_string(),
                cost.cache_read_cost.to_string(),
                cost.cache_creation_cost.to_string(),
                total.to_string(),
            )
        }
        None => {
            // 未 seed 的新别名：token 照常入账；有自报成本时直接采用（分项
            // 记 0），彻底无价才整单记 0。xAI 内部别名会周期性变动
            // （grok-4.5-build 即先例），两种情况都要留下可排查的痕迹。
            let total = match reported {
                Some(reported) => {
                    if model != "unknown" {
                        let partial_note = if cost_is_partial {
                            "（上游标记为部分费用，实际为下界）"
                        } else {
                            ""
                        };
                        deferred_warn = Some(format!(
                            "模型定价未找到，采用 CLI 自报成本入账{partial_note}: model={model} total={reported} request_id={request_id}"
                        ));
                    }
                    reported.to_string()
                }
                None => {
                    if model != "unknown" {
                        deferred_warn = Some(format!(
                            "模型定价未找到且无自报成本，成本记 0: model={model} request_id={request_id}"
                        ));
                    }
                    "0".to_string()
                }
            };
            (
                "0".to_string(),
                "0".to_string(),
                "0".to_string(),
                "0".to_string(),
                total,
            )
        }
    };

    // UPSERT：重扫幂等；解析口径修正后重扫时更新既有行（token/成本/
    // latency；created_at 保持首插值不动，避免行在沉降窗与 rollup 边界间漂移）。
    // WHERE 的 data_source 守卫是纵深防御：request_id 前缀命名空间已隔离，
    // 万一撞上非本导入器的行也绝不改写它。
    // input_token_semantics 显式写 TOTAL——xAI 口径 inputTokens 含 cache read，
    // 与代理路径的 grokbuild 行（logger）保持同一语义，勿依赖列默认值。
    conn.execute(
        "INSERT INTO proxy_request_logs (
            request_id, provider_id, app_type, model, request_model,
            input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
            input_cost_usd, output_cost_usd, cache_read_cost_usd, cache_creation_cost_usd, total_cost_usd,
            latency_ms, first_token_ms, status_code, error_message, session_id,
            provider_type, is_streaming, cost_multiplier, created_at, data_source,
            input_token_semantics, reasoning_effort
        ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21, ?22, ?23, ?24, ?25, ?26)
        ON CONFLICT(request_id) DO UPDATE SET
            model = excluded.model,
            input_tokens = excluded.input_tokens,
            output_tokens = excluded.output_tokens,
            cache_read_tokens = excluded.cache_read_tokens,
            input_cost_usd = excluded.input_cost_usd,
            output_cost_usd = excluded.output_cost_usd,
            cache_read_cost_usd = excluded.cache_read_cost_usd,
            cache_creation_cost_usd = excluded.cache_creation_cost_usd,
            total_cost_usd = excluded.total_cost_usd,
            latency_ms = excluded.latency_ms
        WHERE data_source = 'grok_session'
          AND (input_tokens != excluded.input_tokens
           OR output_tokens != excluded.output_tokens
           OR cache_read_tokens != excluded.cache_read_tokens
           OR latency_ms != excluded.latency_ms
           OR model != excluded.model)",
        rusqlite::params![
            request_id,
            "_grok_session",     // provider_id
            "grokbuild",         // app_type
            model,
            model,               // request_model = model
            usage.input_tokens,
            usage.output_tokens,
            usage.cache_read_tokens,
            0i64,                // cache_creation_tokens
            input_cost,
            output_cost,
            cache_read_cost,
            cache_creation_cost,
            total_cost,
            latency_ms,
            Option::<i64>::None, // first_token_ms
            200i64,              // status_code
            Option::<String>::None, // error_message
            session_id,
            Some(GROK_DATA_SOURCE), // provider_type
            1i64,                // is_streaming
            "1.0",               // cost_multiplier
            created_at,
            GROK_DATA_SOURCE,    // data_source
            INPUT_TOKEN_SEMANTICS_TOTAL,
            reasoning_effort,
        ],
    )
    .map_err(|e| AppError::Database(format!("插入 Grok Build 会话日志失败: {e}")))?;

    // changes() > 0 表示新插入或已更新，== 0 表示值完全相同（无实际变更）
    let changed = conn.changes() > 0;
    if changed {
        if reported.is_none() {
            Database::apply_session_peak_pricing(conn, request_id, model, None, None)?;
        }
        if let Some(msg) = deferred_warn {
            log::warn!("[GROK-SYNC] {msg}");
        }
    }
    Ok(changed)
}

/// 查询本轮次是否已有永久去重收据（`session_usage_dedup`）。
fn grok_dedup_receipt_exists(
    conn: &rusqlite::Connection,
    request_id: &str,
) -> Result<bool, AppError> {
    conn.prepare_cached(
        "SELECT EXISTS(SELECT 1 FROM session_usage_dedup
                       WHERE data_source = ?1 AND request_id = ?2)",
    )
    .and_then(|mut stmt| {
        stmt.query_row(rusqlite::params![GROK_DATA_SOURCE, request_id], |row| {
            row.get(0)
        })
    })
    .map_err(|e| AppError::Database(format!("查询 Grok Build 会话去重收据失败: {e}")))
}

/// 写一条永久去重收据（幂等）。明细被 `rollup_and_prune` 删除后，收据是唯一能
/// 证明该轮已入账（或已按接管守卫跳过）的依据。
fn record_grok_dedup_tombstone(
    conn: &rusqlite::Connection,
    request_id: &str,
) -> Result<(), AppError> {
    conn.prepare_cached(
        "INSERT OR IGNORE INTO session_usage_dedup (data_source, request_id, semantic_id, has_entry_id)
         VALUES (?1, ?2, ?2, 1)",
    )
    .and_then(|mut stmt| {
        stmt.execute(rusqlite::params![GROK_DATA_SOURCE, request_id])
    })
    .map_err(|e| AppError::Database(format!("记录 Grok Build 会话去重收据失败: {e}")))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::session_usage::get_sync_state;
    use std::io::Write;
    use tempfile::tempdir;

    /// 早于沉降窗的固定基准时刻（2023-11-14T22:13:20Z）
    const OLD_EPOCH: i64 = 1_700_000_000;

    fn epoch_to_rfc3339(epoch: i64) -> String {
        chrono::DateTime::from_timestamp(epoch, 0)
            .expect("valid epoch")
            .to_rfc3339()
    }

    /// 顶层 timestamp 用真实的数字 epoch 秒格式（RFC3339 兜底见 parses 测试）
    fn usage_event_line(epoch: i64, prompt_id: &str, model_usage: &str) -> String {
        format!(
            r#"{{"timestamp":{epoch},"method":"_x.ai/session/update","params":{{"update":{{"sessionUpdate":"turn_completed","prompt_id":"{prompt_id}","stop_reason":"end_turn","usage":{{"modelUsage":{{{model_usage}}}}}}}}}}}"#
        )
    }

    /// 带事件级 costIsPartial 标记的变体
    fn usage_event_line_partial(epoch: i64, prompt_id: &str, model_usage: &str) -> String {
        format!(
            r#"{{"timestamp":{epoch},"method":"_x.ai/session/update","params":{{"update":{{"sessionUpdate":"turn_completed","prompt_id":"{prompt_id}","stop_reason":"end_turn","usage":{{"costIsPartial":true,"modelUsage":{{{model_usage}}}}}}}}}}}"#
        )
    }

    fn model_counters(model: &str, input: u64, output: u64, cached: u64, calls: u64) -> String {
        model_counters_with_ticks(model, input, output, cached, calls, 0)
    }

    fn model_counters_with_ticks(
        model: &str,
        input: u64,
        output: u64,
        cached: u64,
        calls: u64,
        ticks: u64,
    ) -> String {
        format!(
            r#""{model}":{{"inputTokens":{input},"outputTokens":{output},"cachedReadTokens":{cached},"reasoningTokens":0,"modelCalls":{calls},"apiDurationMs":1000,"costUsdTicks":{ticks}}}"#
        )
    }

    fn write_session_file(dir: &Path, session_id: &str, lines: &[String]) -> PathBuf {
        let session_dir = dir.join("sessions").join("enc-project").join(session_id);
        std::fs::create_dir_all(&session_dir).expect("create session dir");
        let path = session_dir.join("updates.jsonl");
        let mut file = std::fs::File::create(&path).expect("create updates.jsonl");
        for line in lines {
            writeln!(file, "{line}").expect("write line");
        }
        path
    }

    /// (request_id, input, output, cache_read, input_token_semantics)
    type GrokSessionRow = (String, u32, u32, u32, i64);

    fn query_rows(db: &Database) -> Result<Vec<GrokSessionRow>, AppError> {
        let conn = lock_conn!(db.conn);
        let mut stmt = conn
            .prepare(
                "SELECT request_id, input_tokens, output_tokens, cache_read_tokens, input_token_semantics
                 FROM proxy_request_logs WHERE data_source = 'grok_session' ORDER BY request_id",
            )
            .expect("prepare");
        let rows = stmt
            .query_map([], |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                ))
            })
            .expect("query")
            .filter_map(Result::ok)
            .collect();
        Ok(rows)
    }

    fn query_costs(db: &Database) -> Result<Vec<(String, String)>, AppError> {
        let conn = lock_conn!(db.conn);
        let mut stmt = conn
            .prepare(
                "SELECT request_id, total_cost_usd FROM proxy_request_logs
                 WHERE data_source = 'grok_session' ORDER BY created_at, request_id",
            )
            .expect("prepare");
        let rows = stmt
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .expect("query")
            .filter_map(Result::ok)
            .collect();
        Ok(rows)
    }

    #[test]
    fn parses_turn_completed_and_ignores_noise_and_other_kinds() {
        let content = concat!(
            "{\"timestamp\":\"2026-07-20T13:26:10Z\",\"method\":\"session/update\",\"params\":{\"update\":{\"sessionUpdate\":\"agent_message_chunk\",\"content\":{}}}}\n",
            "not json at all\n",
            // 显式标为非 turn_completed 却带 usage：防中途快照双算，不得导入
            "{\"timestamp\":\"2026-07-20T13:26:20Z\",\"method\":\"_x.ai/session/update\",\"params\":{\"update\":{\"sessionUpdate\":\"usage_snapshot\",\"prompt_id\":\"px\",\"usage\":{\"inputTokens\":9999,\"outputTokens\":9,\"cachedReadTokens\":0}}}}\n",
            "{\"timestamp\":\"2026-07-20T13:26:24Z\",\"method\":\"_x.ai/session/update\",\"params\":{\"update\":{\"sessionUpdate\":\"turn_completed\",\"prompt_id\":\"p1\",\"usage\":{\"inputTokens\":16632,\"outputTokens\":104,\"cachedReadTokens\":0,\"modelUsage\":{\"grok-4.5-build\":{\"inputTokens\":16632,\"outputTokens\":104,\"cachedReadTokens\":0,\"apiDurationMs\":5342,\"costUsdTicks\":338880000}}}}}}\n",
        );
        let events = parse_grok_usage_events(content);
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].prompt_id, "p1");
        assert_eq!(events[0].per_model.len(), 1);
        assert_eq!(events[0].per_model[0].0, "grok-4.5-build");
        assert_eq!(
            events[0].per_model[0].1,
            GrokCounters {
                input: 16632,
                output: 104,
                cached: 0,
                api_ms: 5342,
                model_calls: 0,
                cost_ticks: 338_880_000,
                cost_partial: false,
            }
        );
    }

    #[test]
    fn missing_model_usage_falls_back_to_top_level_counters() {
        // 同时覆盖：sessionUpdate 字段缺失时向后兼容放行
        let line = format!(
            r#"{{"timestamp":"{}","method":"_x.ai/session/update","params":{{"update":{{"prompt_id":"p1","usage":{{"inputTokens":100,"outputTokens":10,"cachedReadTokens":5}}}}}}}}"#,
            epoch_to_rfc3339(OLD_EPOCH)
        );
        let events = parse_grok_usage_events(&line);
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].per_model[0].0, "unknown");
        assert_eq!(events[0].per_model[0].1.input, 100);
    }

    #[test]
    fn two_turns_import_at_face_value_matching_reported_ticks() -> Result<(), AppError> {
        use std::str::FromStr;
        // 2026-07-23 单进程双 prompt 实测原值：turn_completed 是逐轮独立总量。
        // 若误用相邻差分，第二轮会被记成 53/28/6144 的假增量（曾犯）。
        // 每轮 ticks 同时钉死逐轮口径与 2/6/0.30 定价：
        //   轮1 (17294-11136)×2 + 11136×0.30 + 28×6 = 15824.8 µUSD = 158248000 ticks
        //   轮2 (17347-17280)×2 + 17280×0.30 + 56×6 =  5654.0 µUSD =  56540000 ticks
        let db = Database::memory()?;
        let temp = tempdir().expect("tempdir");
        let lines = vec![
            usage_event_line(
                OLD_EPOCH,
                "p1",
                &model_counters_with_ticks("grok-4.5-build", 17294, 28, 11136, 1, 158_248_000),
            ),
            usage_event_line(
                OLD_EPOCH + 60,
                "p2",
                &model_counters_with_ticks("grok-4.5-build", 17347, 56, 17280, 1, 56_540_000),
            ),
        ];
        let path = write_session_file(temp.path(), "sess-two-turns", &lines);

        let result = sync_single_grok_file(
            &db,
            &path,
            &crate::services::session_usage::load_sync_cursors(&db).unwrap(),
        )?;
        assert_eq!(result.imported, 2);
        assert_eq!(result.deferred_files, 0);

        let rows = query_rows(&db)?;
        assert_eq!(rows.len(), 2);
        assert_eq!((rows[0].1, rows[0].2, rows[0].3), (17294, 28, 11136));
        assert_eq!((rows[1].1, rows[1].2, rows[1].3), (17347, 56, 17280));
        // 语义列显式为 TOTAL，与代理路径一致
        assert!(rows.iter().all(|r| r.4 == INPUT_TOKEN_SEMANTICS_TOTAL));

        // 本地定价复算须与 CLI 自报 ticks 分毫不差（漂移告警在此阈值内静默）
        let costs = query_costs(&db)?;
        let expected1 = Decimal::from(158_248_000u64) / Decimal::from(10_000_000_000u64);
        let expected2 = Decimal::from(56_540_000u64) / Decimal::from(10_000_000_000u64);
        assert_eq!(Decimal::from_str(&costs[0].1).expect("decimal"), expected1);
        assert_eq!(Decimal::from_str(&costs[1].1).expect("decimal"), expected2);
        Ok(())
    }

    #[test]
    fn session_reasoning_effort_is_recorded_on_insert_and_never_rewritten() -> Result<(), AppError>
    {
        let db = Database::memory()?;
        let temp = tempdir().unwrap();
        let path = write_session_file(
            temp.path(),
            "sess-effort",
            &[usage_event_line(
                OLD_EPOCH,
                "p1",
                &model_counters("grok-4.5-build", 100, 10, 0, 1),
            )],
        );
        let summary = path.with_file_name("summary.json");
        std::fs::write(&summary, r#"{"reasoning_effort":" High "}"#).unwrap();
        let sync = |db: &Database| {
            sync_single_grok_file(
                db,
                &path,
                &crate::services::session_usage::load_sync_cursors(db).unwrap(),
            )
        };
        let efforts = |db: &Database| -> Vec<Option<String>> {
            let conn = db.conn.lock().unwrap();
            let mut stmt = conn
                .prepare("SELECT reasoning_effort FROM proxy_request_logs ORDER BY created_at")
                .unwrap();
            let rows = stmt
                .query_map([], |row| row.get(0))
                .unwrap()
                .collect::<Result<_, _>>()
                .unwrap();
            rows
        };
        assert_eq!(sync(&db)?.imported, 1);
        assert_eq!(efforts(&db), vec![Some("high".to_string())]);

        // 中途换档：新轮次记录新档位，已入库的轮次不被 summary 改写。
        std::fs::write(&summary, r#"{"reasoning_effort":"low"}"#).unwrap();
        let line = usage_event_line(
            OLD_EPOCH + 60,
            "p2",
            &model_counters("grok-4.5-build", 200, 20, 0, 1),
        );
        writeln!(
            std::fs::OpenOptions::new()
                .append(true)
                .open(&path)
                .unwrap(),
            "{line}"
        )
        .unwrap();
        lock_conn!(db.conn).execute("UPDATE session_log_sync SET last_modified = 0", [])?;
        assert_eq!(sync(&db)?.imported, 1);
        assert_eq!(
            efforts(&db),
            vec![Some("high".to_string()), Some("low".to_string())]
        );

        // 重扫既有行（重置游标）：缺失的强度保持缺失，费用不被当前价格重写。
        lock_conn!(db.conn).execute_batch(
            "UPDATE proxy_request_logs SET reasoning_effort = NULL, total_cost_usd = '0.42';
             DELETE FROM session_log_sync;",
        )?;
        assert_eq!(sync(&db)?.imported, 0);
        assert_eq!(efforts(&db), vec![None, None]);
        assert!(query_costs(&db)?.iter().all(|(_, cost)| cost == "0.42"));
        Ok(())
    }

    #[test]
    fn second_turn_with_smaller_counters_imports_at_face_value() -> Result<(), AppError> {
        // 2026-07-23 跨进程实测原值（进程 A 单轮 27386/74/15360，--resume 的
        // 进程 B 单轮 13793/21/13696）。逐轮口径下"第二轮更小"是常态，
        // 与是否跨进程无关，一律按面值入账。
        let db = Database::memory()?;
        let temp = tempdir().expect("tempdir");
        let lines = vec![
            usage_event_line(
                OLD_EPOCH,
                "p1",
                &model_counters("grok-4.5-build", 27386, 74, 15360, 2),
            ),
            usage_event_line(
                OLD_EPOCH + 15,
                "p2",
                &model_counters("grok-4.5-build", 13793, 21, 13696, 1),
            ),
        ];
        let path = write_session_file(temp.path(), "sess-resume", &lines);

        let result = sync_single_grok_file(
            &db,
            &path,
            &crate::services::session_usage::load_sync_cursors(&db).unwrap(),
        )?;
        assert_eq!(result.imported, 2);

        let rows = query_rows(&db)?;
        assert_eq!(rows.len(), 2);
        assert_eq!((rows[0].1, rows[0].2, rows[0].3), (27386, 74, 15360));
        assert_eq!((rows[1].1, rows[1].2, rows[1].3), (13793, 21, 13696));
        Ok(())
    }

    #[test]
    fn identical_turns_both_import() -> Result<(), AppError> {
        // 回归（逐轮口径）：两轮数值完全相同 = 两笔真实用量，都必须入账。
        // 差分口径会把第二轮当零增量整轮跳过——那正是被证伪的旧行为。
        let db = Database::memory()?;
        let temp = tempdir().expect("tempdir");
        let lines = vec![
            usage_event_line(
                OLD_EPOCH,
                "p1",
                &model_counters("grok-4.5-build", 100, 10, 0, 1),
            ),
            usage_event_line(
                OLD_EPOCH + 60,
                "p2",
                &model_counters("grok-4.5-build", 100, 10, 0, 1),
            ),
        ];
        let path = write_session_file(temp.path(), "sess-identical", &lines);

        let result = sync_single_grok_file(
            &db,
            &path,
            &crate::services::session_usage::load_sync_cursors(&db).unwrap(),
        )?;
        assert_eq!(result.imported, 2, "相同数值的两轮都是真实用量");
        assert_eq!(query_rows(&db)?.len(), 2);
        Ok(())
    }

    #[test]
    fn multi_model_event_produces_row_per_model() -> Result<(), AppError> {
        let db = Database::memory()?;
        let temp = tempdir().expect("tempdir");
        let both = format!(
            "{},{}",
            model_counters("grok-4.5-build", 100, 10, 0, 1),
            model_counters("grok-4.3", 30, 3, 0, 1)
        );
        let lines = vec![usage_event_line(OLD_EPOCH, "p1", &both)];
        let path = write_session_file(temp.path(), "sess-multi", &lines);

        let result = sync_single_grok_file(
            &db,
            &path,
            &crate::services::session_usage::load_sync_cursors(&db).unwrap(),
        )?;
        assert_eq!(result.imported, 2);
        let rows = query_rows(&db)?;
        assert!(rows[0].0.ends_with(":grok-4.3"));
        assert!(rows[1].0.ends_with(":grok-4.5-build"));
        Ok(())
    }

    #[test]
    fn settle_window_defers_recent_events_without_recording_sync_state() -> Result<(), AppError> {
        let db = Database::memory()?;
        let temp = tempdir().expect("tempdir");
        let now = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .expect("now")
            .as_secs() as i64;
        let lines = vec![
            usage_event_line(
                OLD_EPOCH,
                "p1",
                &model_counters("grok-4.5-build", 100, 10, 0, 1),
            ),
            // 未沉降的新事件：本轮延后，且不落同步状态以便下一轮重读
            usage_event_line(now, "p2", &model_counters("grok-4.5-build", 250, 30, 0, 1)),
        ];
        let path = write_session_file(temp.path(), "sess-settle", &lines);

        let result = sync_single_grok_file(
            &db,
            &path,
            &crate::services::session_usage::load_sync_cursors(&db).unwrap(),
        )?;
        assert_eq!(result.imported, 1);
        assert_eq!(result.deferred_files, 1);
        assert_eq!(query_rows(&db)?.len(), 1);

        let (last_modified, _) = get_sync_state(&db, &path.to_string_lossy())?;
        assert_eq!(last_modified, 0, "延后时不得记录同步状态");

        // 下一轮：字节游标停在 p2 行首，p1 不再经过；p2 仍未沉降继续延后
        let rerun = sync_single_grok_file(
            &db,
            &path,
            &crate::services::session_usage::load_sync_cursors(&db).unwrap(),
        )?;
        assert_eq!(rerun.imported, 0);
        assert_eq!(rerun.skipped, 0);
        assert_eq!(rerun.deferred_files, 1);
        assert_eq!(query_rows(&db)?.len(), 1);

        // 模拟 p2 沉降：换成等长的旧时间戳（同为 10 位秒数），p1 那一行不动。
        // 从游标续读应只补入 p2，且不再重扫 p1。
        let settled = vec![
            lines[0].clone(),
            usage_event_line(
                OLD_EPOCH + 120,
                "p2",
                &model_counters("grok-4.5-build", 250, 30, 0, 1),
            ),
        ];
        assert_eq!(settled[1].len(), lines[1].len());
        write_session_file(temp.path(), "sess-settle", &settled);
        let settled_run = sync_single_grok_file(
            &db,
            &path,
            &crate::services::session_usage::load_sync_cursors(&db).unwrap(),
        )?;
        assert_eq!(settled_run.imported, 1);
        assert_eq!(settled_run.skipped, 0);
        assert_eq!(settled_run.deferred_files, 0);
        let rows = query_rows(&db)?;
        assert_eq!(rows.len(), 2);
        assert!(rows.iter().any(|row| row.0.contains(":p2:")));
        Ok(())
    }

    fn unix_now() -> i64 {
        SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .expect("now")
            .as_secs() as i64
    }

    #[test]
    fn settled_event_imports_without_waiting_for_dedup_window() -> Result<(), AppError> {
        let db = Database::memory()?;
        let temp = tempdir().expect("tempdir");
        // 一分半钟前结束的一轮（远未到守卫窗口的 10 分钟）应当已经导入；
        // 用固定偏移而非沉降窗推算，沉降窗被调回大值时本测试才会失败
        let event_at = unix_now() - 90;
        let lines = vec![usage_event_line(
            event_at,
            "p1",
            &model_counters("grok-4.5-build", 100, 10, 0, 1),
        )];
        let path = write_session_file(temp.path(), "sess-settled", &lines);

        let result = sync_single_grok_file(
            &db,
            &path,
            &crate::services::session_usage::load_sync_cursors(&db).unwrap(),
        )?;
        assert_eq!(result.imported, 1);
        assert_eq!(result.deferred_files, 0);
        assert_eq!(query_rows(&db)?.len(), 1);
        Ok(())
    }

    #[test]
    fn proxy_row_landing_after_event_still_blocks_import() -> Result<(), AppError> {
        let db = Database::memory()?;
        let event_at = unix_now() - SETTLE_WINDOW_SECONDS - 5;
        {
            // 接管态：代理行比 turn_completed 晚几秒落库
            let conn = lock_conn!(db.conn);
            conn.execute(
                "INSERT INTO proxy_request_logs (
                    request_id, provider_id, app_type, model, request_model,
                    input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
                    total_cost_usd, latency_ms, status_code, created_at, data_source
                ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
                rusqlite::params![
                    "grok-proxy-late",
                    "some-provider",
                    "grokbuild",
                    "grok-4.5",
                    "grok-4.5",
                    100,
                    10,
                    0,
                    0,
                    "0.01",
                    100,
                    200,
                    event_at + 3,
                    "proxy"
                ],
            )?;
        }
        let temp = tempdir().expect("tempdir");
        let lines = vec![usage_event_line(
            event_at,
            "p1",
            &model_counters("grok-4.5-build", 100, 10, 0, 1),
        )];
        let path = write_session_file(temp.path(), "sess-late-proxy", &lines);

        let result = sync_single_grok_file(
            &db,
            &path,
            &crate::services::session_usage::load_sync_cursors(&db).unwrap(),
        )?;
        assert_eq!(result.imported, 0);
        assert_eq!(result.skipped, 1, "代理行已记账，会话事件不得再入账");
        assert!(query_rows(&db)?.is_empty());
        Ok(())
    }

    #[test]
    fn takeover_guard_skips_events_near_proxy_activity() -> Result<(), AppError> {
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
                    "grok-proxy-req",
                    "some-provider",
                    "grokbuild",
                    "grok-4.5",
                    "grok-4.5",
                    999,
                    88,
                    0,
                    0,
                    "0.01",
                    100,
                    200,
                    OLD_EPOCH + 30,
                    "proxy"
                ],
            )?;
        }
        let temp = tempdir().expect("tempdir");
        let lines = vec![
            // 事件时刻落在代理行 ±窗口内 → 接管态，跳过（代理行权威）
            usage_event_line(
                OLD_EPOCH,
                "p1",
                &model_counters("grok-4.5-build", 100, 10, 0, 1),
            ),
            // 远离接管窗口的后续事件按面值正常导入
            usage_event_line(
                OLD_EPOCH + SESSION_PROXY_DEDUP_WINDOW_SECONDS + 3600,
                "p2",
                &model_counters("grok-4.5-build", 250, 30, 0, 1),
            ),
        ];
        let path = write_session_file(temp.path(), "sess-guard", &lines);

        let result = sync_single_grok_file(
            &db,
            &path,
            &crate::services::session_usage::load_sync_cursors(&db).unwrap(),
        )?;
        assert_eq!(result.skipped, 1, "守卫跳过计入 skipped（未入账）");
        assert_eq!(result.imported, 1);

        let rows = query_rows(&db)?;
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].1, 250, "守卫外事件按本轮面值入账");
        Ok(())
    }

    #[test]
    fn rescan_is_idempotent() -> Result<(), AppError> {
        let db = Database::memory()?;
        let temp = tempdir().expect("tempdir");
        let lines = vec![
            usage_event_line(
                OLD_EPOCH,
                "p1",
                &model_counters("grok-4.5-build", 100, 10, 0, 1),
            ),
            usage_event_line(
                OLD_EPOCH + 60,
                "p2",
                &model_counters("grok-4.5-build", 250, 30, 50, 1),
            ),
        ];
        let path = write_session_file(temp.path(), "sess-idem", &lines);

        let first = sync_single_grok_file(
            &db,
            &path,
            &crate::services::session_usage::load_sync_cursors(&db).unwrap(),
        )?;
        assert_eq!(first.imported, 2);

        // mtime 未变 → 短路
        let second = sync_single_grok_file(
            &db,
            &path,
            &crate::services::session_usage::load_sync_cursors(&db).unwrap(),
        )?;
        assert_eq!(second.imported + second.skipped, 0);

        // 强制重读（清同步状态）→ UPSERT 全部无变化
        {
            let conn = lock_conn!(db.conn);
            conn.execute("DELETE FROM session_log_sync", [])?;
        }
        let third = sync_single_grok_file(
            &db,
            &path,
            &crate::services::session_usage::load_sync_cursors(&db).unwrap(),
        )?;
        assert_eq!(third.imported, 0);
        assert_eq!(third.skipped, 2);
        assert_eq!(query_rows(&db)?.len(), 2);
        Ok(())
    }

    #[test]
    fn rewind_truncation_does_not_double_count() -> Result<(), AppError> {
        // 回归（对比评审发现）：幂等键若含文件内序号，updates.jsonl 前缀被
        // 改写（rewind 截断）后幸存事件序号前移会生成新 request_id 造成双算。
        // prompt_id 锚定键下：幸存轮命中原行；被移除轮的行保留（rewind 不
        // 退还已消耗 token，留存即正确）。
        let db = Database::memory()?;
        let temp = tempdir().expect("tempdir");
        let full = vec![
            usage_event_line(
                OLD_EPOCH,
                "p1",
                &model_counters("grok-4.5-build", 100, 10, 0, 1),
            ),
            usage_event_line(
                OLD_EPOCH + 60,
                "p2",
                &model_counters("grok-4.5-build", 200, 20, 0, 1),
            ),
            usage_event_line(
                OLD_EPOCH + 120,
                "p3",
                &model_counters("grok-4.5-build", 300, 30, 0, 1),
            ),
        ];
        let path = write_session_file(temp.path(), "sess-rewind", &full);
        assert_eq!(
            sync_single_grok_file(
                &db,
                &path,
                &crate::services::session_usage::load_sync_cursors(&db).unwrap()
            )?
            .imported,
            3
        );

        // 模拟 rewind 截掉 p2：p3 从 idx2 前移到 idx1
        let truncated = vec![full[0].clone(), full[2].clone()];
        write_session_file(temp.path(), "sess-rewind", &truncated);
        {
            let conn = lock_conn!(db.conn);
            conn.execute("DELETE FROM session_log_sync", [])?;
        }

        let rescan = sync_single_grok_file(
            &db,
            &path,
            &crate::services::session_usage::load_sync_cursors(&db).unwrap(),
        )?;
        assert_eq!(rescan.imported, 0, "幸存轮不得因序号前移重新入账");

        let rows = query_rows(&db)?;
        assert_eq!(rows.len(), 3, "被截掉轮次的行保留（token 已实际消耗）");
        let p3: Vec<_> = rows.iter().filter(|r| r.0.contains(":p3:")).collect();
        assert_eq!(p3.len(), 1);
        assert_eq!(p3[0].1, 300);
        Ok(())
    }

    #[test]
    fn empty_prompt_id_falls_back_to_index_key() -> Result<(), AppError> {
        let db = Database::memory()?;
        let temp = tempdir().expect("tempdir");
        let lines = vec![usage_event_line(
            OLD_EPOCH,
            "",
            &model_counters("grok-4.5-build", 100, 10, 0, 1),
        )];
        let path = write_session_file(temp.path(), "sess-noprompt", &lines);

        assert_eq!(
            sync_single_grok_file(
                &db,
                &path,
                &crate::services::session_usage::load_sync_cursors(&db).unwrap()
            )?
            .imported,
            1
        );
        let rows = query_rows(&db)?;
        assert!(rows[0].0.contains(":idx0:"), "空 prompt_id 回退序号键");
        Ok(())
    }

    #[test]
    fn cost_matches_cli_reported_ticks_for_seeded_grok45_build() -> Result<(), AppError> {
        use std::str::FromStr;
        // 真实样本：inputTokens=16632, outputTokens=104, cache=0,
        // costUsdTicks=338880000（1 tick = 1e-10 USD）。seed 的 grok-4.5-build
        // 定价（2/6）应精确复现 CLI 自报成本。fixture 故意不带 ticks，
        // 验证的是本地定价独立复算。
        let db = Database::memory()?;
        let temp = tempdir().expect("tempdir");
        let lines = vec![usage_event_line(
            OLD_EPOCH,
            "p1",
            &model_counters("grok-4.5-build", 16632, 104, 0, 1),
        )];
        let path = write_session_file(temp.path(), "sess-ticks", &lines);

        let result = sync_single_grok_file(
            &db,
            &path,
            &crate::services::session_usage::load_sync_cursors(&db).unwrap(),
        )?;
        assert_eq!(result.imported, 1);

        let conn = lock_conn!(db.conn);
        let total: String = conn.query_row(
            "SELECT total_cost_usd FROM proxy_request_logs WHERE data_source = 'grok_session'",
            [],
            |row| row.get(0),
        )?;
        let expected = Decimal::from(338_880_000u64) / Decimal::from(10_000_000_000u64);
        assert_eq!(Decimal::from_str(&total).expect("decimal"), expected);
        Ok(())
    }

    #[test]
    fn cost_matches_cli_reported_ticks_with_cache_reads() -> Result<(), AppError> {
        use std::str::FromStr;
        // 2026-07-23 实测带缓存样本：13793/21/13696，costUsdTicks=44288000。
        // 钉死 cache read 实测单价 0.30：billable_input=(13793-13696)×2/1M
        // + 21×6/1M + 13696×0.30/1M = 0.0044288。seed 若改回 0.50 此测试即红。
        let db = Database::memory()?;
        let temp = tempdir().expect("tempdir");
        let lines = vec![usage_event_line(
            OLD_EPOCH,
            "p1",
            &model_counters("grok-4.5-build", 13793, 21, 13696, 1),
        )];
        let path = write_session_file(temp.path(), "sess-ticks-cache", &lines);

        let result = sync_single_grok_file(
            &db,
            &path,
            &crate::services::session_usage::load_sync_cursors(&db).unwrap(),
        )?;
        assert_eq!(result.imported, 1);

        let conn = lock_conn!(db.conn);
        let total: String = conn.query_row(
            "SELECT total_cost_usd FROM proxy_request_logs WHERE data_source = 'grok_session'",
            [],
            |row| row.get(0),
        )?;
        let expected = Decimal::from(44_288_000u64) / Decimal::from(10_000_000_000u64);
        assert_eq!(Decimal::from_str(&total).expect("decimal"), expected);
        Ok(())
    }

    #[test]
    fn reported_ticks_override_stale_local_pricing() -> Result<(), AppError> {
        use std::str::FromStr;
        // 定价漂移窗口：CLI 自报为本地复算（338880000 ticks）的两倍，模拟
        // xAI 调价而 seed 未更新。total 必须以自报为准（回填不修正正值行，
        // 本地价错就永久错）；分项仍按本地价（暂不自洽，有漂移告警提示）。
        let db = Database::memory()?;
        let temp = tempdir().expect("tempdir");
        let lines = vec![usage_event_line(
            OLD_EPOCH,
            "p1",
            &model_counters_with_ticks("grok-4.5-build", 16632, 104, 0, 1, 677_760_000),
        )];
        let path = write_session_file(temp.path(), "sess-drift", &lines);

        let result = sync_single_grok_file(
            &db,
            &path,
            &crate::services::session_usage::load_sync_cursors(&db).unwrap(),
        )?;
        assert_eq!(result.imported, 1);

        let conn = lock_conn!(db.conn);
        let (input_cost, total): (String, String) = conn.query_row(
            "SELECT input_cost_usd, total_cost_usd FROM proxy_request_logs
             WHERE data_source = 'grok_session'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        let expected_total = Decimal::from(677_760_000u64) / Decimal::from(10_000_000_000u64);
        assert_eq!(
            Decimal::from_str(&total).expect("decimal"),
            expected_total,
            "total 以自报为准"
        );
        assert!(
            Decimal::from_str(&input_cost).expect("decimal") > Decimal::ZERO,
            "分项仍按本地定价"
        );
        Ok(())
    }

    #[test]
    fn partial_reported_cost_prefers_local_pricing_when_priced() -> Result<(), AppError> {
        use std::str::FromStr;
        // costIsPartial=true：自报只是下界，不可作 total。token 数是完整的，
        // 有本地价时用本地全额复算（此处应得 338880000 ticks 等值）。
        let db = Database::memory()?;
        let temp = tempdir().expect("tempdir");
        let lines = vec![usage_event_line_partial(
            OLD_EPOCH,
            "p1",
            &model_counters_with_ticks("grok-4.5-build", 16632, 104, 0, 1, 1_000),
        )];
        let path = write_session_file(temp.path(), "sess-partial", &lines);

        let result = sync_single_grok_file(
            &db,
            &path,
            &crate::services::session_usage::load_sync_cursors(&db).unwrap(),
        )?;
        assert_eq!(result.imported, 1);

        let conn = lock_conn!(db.conn);
        let total: String = conn.query_row(
            "SELECT total_cost_usd FROM proxy_request_logs WHERE data_source = 'grok_session'",
            [],
            |row| row.get(0),
        )?;
        let expected = Decimal::from(338_880_000u64) / Decimal::from(10_000_000_000u64);
        assert_eq!(Decimal::from_str(&total).expect("decimal"), expected);
        Ok(())
    }

    #[test]
    fn unpriced_model_falls_back_to_reported_ticks() -> Result<(), AppError> {
        use std::str::FromStr;
        // 未 seed 的新别名：total_cost 采用 CLI 自报 ticks（分项记 0），
        // 不再整单记 0。
        let db = Database::memory()?;
        let temp = tempdir().expect("tempdir");
        let lines = vec![usage_event_line(
            OLD_EPOCH,
            "p1",
            &model_counters_with_ticks("grok-6-future-alias", 1000, 100, 0, 1, 56_540_000),
        )];
        let path = write_session_file(temp.path(), "sess-unpriced", &lines);

        let result = sync_single_grok_file(
            &db,
            &path,
            &crate::services::session_usage::load_sync_cursors(&db).unwrap(),
        )?;
        assert_eq!(result.imported, 1);

        let conn = lock_conn!(db.conn);
        let (input_cost, total): (String, String) = conn.query_row(
            "SELECT input_cost_usd, total_cost_usd FROM proxy_request_logs
             WHERE data_source = 'grok_session'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        assert_eq!(
            Decimal::from_str(&input_cost).expect("decimal"),
            Decimal::ZERO
        );
        let expected = Decimal::from(56_540_000u64) / Decimal::from(10_000_000_000u64);
        assert_eq!(Decimal::from_str(&total).expect("decimal"), expected);
        Ok(())
    }

    #[test]
    fn oversized_line_is_skipped_and_following_event_is_imported() -> Result<(), AppError> {
        let db = Database::memory()?;
        let temp = tempdir().expect("tempdir");
        let session_dir = temp
            .path()
            .join("sessions")
            .join("enc-project")
            .join("sess-huge-line");
        std::fs::create_dir_all(&session_dir).expect("create session dir");
        let path = session_dir.join("updates.jsonl");
        let mut file = std::fs::File::create(&path).expect("create");
        // 超长工具载荷行：不得整行读入内存，也不得挡住后面的用量事件。
        let junk = vec![b'x'; MAX_GROK_LINE_BYTES + 1];
        file.write_all(&junk).expect("junk");
        file.write_all(b"\n").expect("nl");
        writeln!(
            file,
            "{}",
            usage_event_line(
                OLD_EPOCH,
                "p-after-junk",
                &model_counters("grok-4.5-build", 100, 10, 0, 1),
            )
        )
        .expect("event");
        drop(file);

        let result = sync_single_grok_file(
            &db,
            &path,
            &crate::services::session_usage::load_sync_cursors(&db).unwrap(),
        )?;
        assert_eq!(result.imported, 1);
        assert_eq!(query_rows(&db)?.len(), 1);
        Ok(())
    }

    #[test]
    fn sparse_no_newline_file_does_not_load_entire_file() -> Result<(), AppError> {
        let db = Database::memory()?;
        let temp = tempdir().expect("tempdir");
        let path = write_session_file(temp.path(), "sess-sparse", &[]);
        let huge = std::fs::OpenOptions::new()
            .write(true)
            .truncate(true)
            .open(&path)
            .expect("open");
        huge.set_len((MAX_GROK_LINE_BYTES as u64) * 4)
            .expect("set_len");
        drop(huge);

        let result = sync_single_grok_file(
            &db,
            &path,
            &crate::services::session_usage::load_sync_cursors(&db).unwrap(),
        )?;
        assert_eq!(result.imported, 0);
        assert_eq!(result.skipped, 0);
        Ok(())
    }

    #[test]
    fn legacy_event_count_cursor_imports_turns_after_skip() -> Result<(), AppError> {
        let db = Database::memory()?;
        let temp = tempdir().expect("tempdir");
        let lines = vec![
            usage_event_line(
                OLD_EPOCH,
                "p1",
                &model_counters("grok-4.5-build", 100, 10, 0, 1),
            ),
            usage_event_line(
                OLD_EPOCH + 60,
                "p2",
                &model_counters("grok-4.5-build", 200, 20, 0, 1),
            ),
        ];
        let path = write_session_file(temp.path(), "sess-legacy", &lines);
        {
            let conn = lock_conn!(db.conn);
            conn.execute(
                "INSERT INTO session_log_sync (file_path, last_modified, last_line_offset, last_synced_at)
                 VALUES (?1, 0, 1, 0)",
                rusqlite::params![path.to_string_lossy().as_ref()],
            )?;
        }

        let result = sync_single_grok_file(
            &db,
            &path,
            &crate::services::session_usage::load_sync_cursors(&db).unwrap(),
        )?;
        assert_eq!(result.imported, 1, "只补事件计数游标之后的轮次");
        let rows = query_rows(&db)?;
        assert_eq!(rows.len(), 1);
        assert!(rows[0].0.contains(":p2:"));
        Ok(())
    }

    #[test]
    fn grok46_build_uses_seeded_pricing_for_itemized_cost() -> Result<(), AppError> {
        use std::str::FromStr;
        let db = Database::memory()?;
        let temp = tempdir().expect("tempdir");
        let lines = vec![usage_event_line(
            OLD_EPOCH,
            "p1",
            &model_counters("grok-4.6-build", 16632, 104, 0, 1),
        )];
        let path = write_session_file(temp.path(), "sess-46", &lines);
        assert_eq!(
            sync_single_grok_file(
                &db,
                &path,
                &crate::services::session_usage::load_sync_cursors(&db).unwrap()
            )?
            .imported,
            1
        );
        let conn = lock_conn!(db.conn);
        let (input_cost, total): (String, String) = conn.query_row(
            "SELECT input_cost_usd, total_cost_usd FROM proxy_request_logs
             WHERE data_source = 'grok_session'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        assert_ne!(
            Decimal::from_str(&input_cost).expect("decimal"),
            Decimal::ZERO,
            "grok-4.6-build 必须命中定价，分项不能为 0"
        );
        let expected = Decimal::from(338_880_000u64) / Decimal::from(10_000_000_000u64);
        assert_eq!(Decimal::from_str(&total).expect("decimal"), expected);
        Ok(())
    }

    #[test]
    fn symlink_cycle_does_not_cause_stack_overflow() {
        let temp = tempdir().expect("tempdir");
        let sessions = temp.path().join("sessions");
        let enc = sessions.join("enc-project");
        let sub = enc.join("sub");
        std::fs::create_dir_all(&sub).expect("create dirs");

        // 构造循环：sub/cycle -> enc 父目录
        #[cfg(unix)]
        let linked = std::os::unix::fs::symlink(&enc, sub.join("cycle"));
        #[cfg(windows)]
        let linked = std::os::windows::fs::symlink_dir(&enc, sub.join("cycle"));
        if let Err(err) = linked {
            // Windows 在 \\wsl.localhost 上建不了符号链接（Incorrect function），夹具无从构造
            assert!(crate::config::is_wsl_path(temp.path()), "symlink: {err}");
            eprintln!("cannot create symlinks on WSL share ({err}); skipping");
            return;
        }

        // 也放一个真实的目标文件，确认正常遍历仍工作
        std::fs::write(enc.join("updates.jsonl"), b"{}\n").expect("write real file");

        let mut files = Vec::new();
        collect_files_named(&sessions, "updates.jsonl", &mut files, 0);

        assert_eq!(
            files.len(),
            1,
            "only the real updates.jsonl should be collected; symlink cycle must not crash"
        );
    }

    // ---- Grok Build 2.0 (agent-host) usage.json ----

    fn host_usage_json(session_id: &str, turns: &[(&str, i64, &str, u64, u64, u64)]) -> String {
        // turns: (turn_id, epoch, model, input, output, cached)
        let turn_objs: Vec<String> = turns
            .iter()
            .enumerate()
            .map(|(idx, (turn_id, epoch, model, input, output, cached))| {
                let ended = epoch_to_rfc3339(*epoch);
                format!(
                    r#"{{"turnNumber":{},"turnId":"{turn_id}","endedAt":"{ended}","inputTokens":{input},"outputTokens":{output},"cachedReadTokens":{cached},"cacheCreationTokens":0,"reasoningTokens":0,"totalTokens":{},"modelCalls":1,"turnCount":1,"primaryModelId":"{model}","modelUsage":{{"{model}":{{"inputTokens":{input},"outputTokens":{output},"cachedReadTokens":{cached},"cacheCreationTokens":0,"reasoningTokens":0,"totalTokens":{},"modelCalls":1}}}}}}"#,
                    idx + 1,
                    input + output,
                    input + output
                )
            })
            .collect();
        format!(
            r#"{{"sessionId":"{session_id}","updatedAt":"{}","session":{{"inputTokens":0,"outputTokens":0,"cachedReadTokens":0,"modelCalls":1,"turnCount":{},"modelUsage":{{}}}},"turns":[{}]}}"#,
            epoch_to_rfc3339(OLD_EPOCH),
            turns.len(),
            turn_objs.join(",")
        )
    }

    /// 写 `<root>/sessions/<session_id>/usage.json`，返回 usage.json 路径
    fn write_host_usage_file(root: &Path, session_id: &str, content: &str) -> PathBuf {
        let session_dir = root.join("sessions").join(session_id);
        std::fs::create_dir_all(&session_dir).expect("create host session dir");
        let path = session_dir.join("usage.json");
        std::fs::write(&path, content).expect("write usage.json");
        path
    }

    #[test]
    fn host_usage_json_imports_turns_with_total_semantics() -> Result<(), AppError> {
        use std::str::FromStr;
        let db = Database::memory()?;
        let temp = tempdir().expect("tempdir");
        let session_id = "019f6af2-18b0-7673-958e-d25be650e172";
        let content = host_usage_json(
            session_id,
            &[
                ("t1", OLD_EPOCH, "grok-4.5-build", 17294, 28, 11136),
                ("t2", OLD_EPOCH + 60, "grok-4.5-build", 17347, 56, 17280),
            ],
        );
        let path = write_host_usage_file(temp.path(), session_id, &content);

        let result = sync_single_host_usage_file(
            &db,
            &path,
            &crate::services::session_usage::load_sync_cursors(&db).unwrap(),
        )?;
        assert_eq!(result.imported, 2);
        assert_eq!(result.files_scanned, 1);

        let rows = query_rows(&db)?;
        assert_eq!(rows.len(), 2);
        assert_eq!((rows[0].1, rows[0].2, rows[0].3), (17294, 28, 11136));
        assert_eq!((rows[1].1, rows[1].2, rows[1].3), (17347, 56, 17280));
        assert!(rows.iter().all(|r| r.4 == INPUT_TOKEN_SEMANTICS_TOTAL));
        assert!(rows[0].0.ends_with(":t1:grok-4.5-build"));
        assert!(rows[1].0.ends_with(":t2:grok-4.5-build"));

        // 本地定价复算（grok-4.5-build 2/6/0.30）：input=(in-cached)×2/1M + cached×0.30/1M + out×6/1M
        let cost = query_costs(&db)?;
        let expected1 = Decimal::from(158_248_000u64) / Decimal::from(10_000_000_000u64);
        let expected2 = Decimal::from(56_540_000u64) / Decimal::from(10_000_000_000u64);
        assert_eq!(Decimal::from_str(&cost[0].1).expect("decimal"), expected1);
        assert_eq!(Decimal::from_str(&cost[1].1).expect("decimal"), expected2);
        Ok(())
    }

    #[test]
    fn host_usage_json_reported_ticks_override_local_pricing() -> Result<(), AppError> {
        use std::str::FromStr;
        let db = Database::memory()?;
        let temp = tempdir().expect("tempdir");
        let session_id = "sess-host-ticks";
        let content = format!(
            r#"{{"sessionId":"{session_id}","turns":[{{"turnNumber":1,"turnId":"t1","endedAt":"{ended}","inputTokens":100,"outputTokens":10,"cachedReadTokens":0,"modelUsage":{{"grok-4.5-build":{{"inputTokens":100,"outputTokens":10,"cachedReadTokens":0,"modelCalls":1,"costUsdTicks":10000000000}}}}}}]}}"#,
            ended = epoch_to_rfc3339(OLD_EPOCH)
        );
        let path = write_host_usage_file(temp.path(), session_id, &content);
        assert_eq!(
            sync_single_host_usage_file(
                &db,
                &path,
                &crate::services::session_usage::load_sync_cursors(&db).unwrap()
            )?
            .imported,
            1
        );
        let conn = lock_conn!(db.conn);
        let (input_cost, total): (String, String) = conn.query_row(
            "SELECT input_cost_usd, total_cost_usd FROM proxy_request_logs
             WHERE data_source = 'grok_session'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        // 自报成本 $1.00 优先于本地定价（本地约 $0.00026）
        assert_eq!(
            Decimal::from_str(&total).expect("decimal"),
            Decimal::ONE,
            "total 以自报 costUsdTicks 为准"
        );
        assert_ne!(
            Decimal::from_str(&input_cost).expect("decimal"),
            Decimal::ZERO,
            "分项仍由本地定价计算"
        );
        Ok(())
    }

    #[test]
    fn host_usage_json_unpriced_model_without_ticks_records_zero_cost() -> Result<(), AppError> {
        let db = Database::memory()?;
        let temp = tempdir().expect("tempdir");
        let session_id = "sess-host-unpriced";
        // 2.0.21 输出带 modelUsage、无 costUsdTicks（与真实样本一致）；用未 seed 的模型名验证无自报成本路径
        let content = host_usage_json(
            session_id,
            &[("t1", OLD_EPOCH, "unpriced-local-alias-xyz", 100, 10, 0)],
        );
        let path = write_host_usage_file(temp.path(), session_id, &content);
        assert_eq!(
            sync_single_host_usage_file(
                &db,
                &path,
                &crate::services::session_usage::load_sync_cursors(&db).unwrap()
            )?
            .imported,
            1
        );
        let rows = query_rows(&db)?;
        assert_eq!(rows.len(), 1);
        assert!(rows[0].0.ends_with(":t1:unpriced-local-alias-xyz"));
        let conn = lock_conn!(db.conn);
        let total: String = conn.query_row(
            "SELECT total_cost_usd FROM proxy_request_logs WHERE data_source = 'grok_session'",
            [],
            |row| row.get(0),
        )?;
        assert_eq!(total, "0", "无定价且无自报成本时 token 照常入账、成本记 0");
        Ok(())
    }

    #[test]
    fn host_usage_json_skips_zero_turns_and_falls_back_without_model_usage() -> Result<(), AppError>
    {
        let db = Database::memory()?;
        let temp = tempdir().expect("tempdir");
        let session_id = "sess-host-zero";
        let content = format!(
            r#"{{"sessionId":"{session_id}","turns":[
                {{"turnNumber":1,"turnId":"z1","endedAt":"{ended}","inputTokens":0,"outputTokens":0,"cachedReadTokens":0}},
                {{"turnNumber":2,"turnId":"t1","endedAt":"{ended}","inputTokens":100,"outputTokens":10,"cachedReadTokens":5}}
            ]}}"#,
            ended = epoch_to_rfc3339(OLD_EPOCH)
        );
        let path = write_host_usage_file(temp.path(), session_id, &content);
        let result = sync_single_host_usage_file(
            &db,
            &path,
            &crate::services::session_usage::load_sync_cursors(&db).unwrap(),
        )?;
        assert_eq!(result.imported, 1, "零用量 turn 不进库");
        let rows = query_rows(&db)?;
        assert_eq!(rows.len(), 1);
        assert!(
            rows[0].0.ends_with(":t1:unknown"),
            "缺 modelUsage 回退 unknown"
        );
        assert_eq!((rows[0].1, rows[0].2, rows[0].3), (100, 10, 5));
        Ok(())
    }

    #[test]
    fn host_usage_json_mtime_cursor_short_circuits_unchanged_file() -> Result<(), AppError> {
        let db = Database::memory()?;
        let temp = tempdir().expect("tempdir");
        let session_id = "sess-host-cursor";
        let content = host_usage_json(
            session_id,
            &[("t1", OLD_EPOCH, "grok-4.5-build", 100, 10, 0)],
        );
        let path = write_host_usage_file(temp.path(), session_id, &content);
        assert_eq!(
            sync_single_host_usage_file(
                &db,
                &path,
                &crate::services::session_usage::load_sync_cursors(&db).unwrap()
            )?
            .imported,
            1
        );

        let second = sync_single_host_usage_file(
            &db,
            &path,
            &crate::services::session_usage::load_sync_cursors(&db).unwrap(),
        )?;
        assert_eq!(second.files_scanned, 0, "mtime 未变直接短路");
        assert_eq!(second.imported + second.skipped, 0);

        // mtime 变化但内容相同（重写）：重读靠 UPSERT 幂等，imported 为 0
        let rewritten = host_usage_json(
            session_id,
            &[("t1", OLD_EPOCH, "grok-4.5-build", 100, 10, 0)],
        );
        std::fs::write(&path, rewritten).expect("rewrite");
        {
            let conn = lock_conn!(db.conn);
            conn.execute(
                "UPDATE session_log_sync SET last_modified = 0 WHERE file_path = ?1",
                rusqlite::params![path.to_string_lossy().as_ref()],
            )?;
        }
        let third = sync_single_host_usage_file(
            &db,
            &path,
            &crate::services::session_usage::load_sync_cursors(&db).unwrap(),
        )?;
        assert_eq!(third.imported, 0);
        assert_eq!(third.skipped, 1);
        assert_eq!(query_rows(&db)?.len(), 1);
        Ok(())
    }

    #[test]
    fn host_usage_json_mtime_change_imports_only_new_turn() -> Result<(), AppError> {
        let db = Database::memory()?;
        let temp = tempdir().expect("tempdir");
        let session_id = "sess-host-grow";
        let first = host_usage_json(
            session_id,
            &[("t1", OLD_EPOCH, "grok-4.5-build", 100, 10, 0)],
        );
        let path = write_host_usage_file(temp.path(), session_id, &first);
        assert_eq!(
            sync_single_host_usage_file(
                &db,
                &path,
                &crate::services::session_usage::load_sync_cursors(&db).unwrap()
            )?
            .imported,
            1
        );

        let second = host_usage_json(
            session_id,
            &[
                ("t1", OLD_EPOCH, "grok-4.5-build", 100, 10, 0),
                ("t2", OLD_EPOCH + 60, "grok-4.5-build", 200, 20, 0),
            ],
        );
        std::fs::write(&path, second).expect("rewrite");
        {
            let conn = lock_conn!(db.conn);
            conn.execute(
                "UPDATE session_log_sync SET last_modified = 0 WHERE file_path = ?1",
                rusqlite::params![path.to_string_lossy().as_ref()],
            )?;
        }
        let result = sync_single_host_usage_file(
            &db,
            &path,
            &crate::services::session_usage::load_sync_cursors(&db).unwrap(),
        )?;
        assert_eq!(result.imported, 1, "只补新轮次");
        assert_eq!(result.skipped, 1, "旧轮 UPSERT 无变化");
        assert_eq!(query_rows(&db)?.len(), 2);
        Ok(())
    }

    #[test]
    fn host_usage_json_defers_recent_turn_without_recording_cursor() -> Result<(), AppError> {
        let db = Database::memory()?;
        let temp = tempdir().expect("tempdir");
        let session_id = "sess-host-settle";
        let now = unix_now();
        let content = host_usage_json(
            session_id,
            &[
                ("t1", OLD_EPOCH, "grok-4.5-build", 100, 10, 0),
                ("t2", now, "grok-4.5-build", 250, 30, 0),
            ],
        );
        let path = write_host_usage_file(temp.path(), session_id, &content);
        let result = sync_single_host_usage_file(
            &db,
            &path,
            &crate::services::session_usage::load_sync_cursors(&db).unwrap(),
        )?;
        assert_eq!(result.imported, 1, "已沉降轮照常导入");
        assert_eq!(result.deferred_files, 1, "未沉降轮延后");
        assert_eq!(query_rows(&db)?.len(), 1);
        let (last_modified, _) = get_sync_state(&db, &path.to_string_lossy())?;
        assert_eq!(last_modified, 0, "延后时不得记录同步状态");

        // 沉降后（改写为旧时间）补入 t2
        let settled = host_usage_json(
            session_id,
            &[
                ("t1", OLD_EPOCH, "grok-4.5-build", 100, 10, 0),
                ("t2", OLD_EPOCH + 120, "grok-4.5-build", 250, 30, 0),
            ],
        );
        std::fs::write(&path, settled).expect("rewrite");
        let rerun = sync_single_host_usage_file(
            &db,
            &path,
            &crate::services::session_usage::load_sync_cursors(&db).unwrap(),
        )?;
        assert_eq!(rerun.imported, 1);
        assert_eq!(rerun.deferred_files, 0);
        assert_eq!(query_rows(&db)?.len(), 2);
        Ok(())
    }

    #[test]
    fn host_usage_json_takeover_guard_skips_turns_near_proxy_activity() -> Result<(), AppError> {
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
                    "grok-proxy-host",
                    "some-provider",
                    "grokbuild",
                    "grok-4.5",
                    "grok-4.5",
                    999,
                    88,
                    0,
                    0,
                    "0.01",
                    100,
                    200,
                    OLD_EPOCH + 30,
                    "proxy"
                ],
            )?;
        }
        let temp = tempdir().expect("tempdir");
        let session_id = "sess-host-guard";
        let content = host_usage_json(
            session_id,
            &[
                ("t1", OLD_EPOCH, "grok-4.5-build", 100, 10, 0),
                (
                    "t2",
                    OLD_EPOCH + SESSION_PROXY_DEDUP_WINDOW_SECONDS + 3600,
                    "grok-4.5-build",
                    250,
                    30,
                    0,
                ),
            ],
        );
        let path = write_host_usage_file(temp.path(), session_id, &content);
        let result = sync_single_host_usage_file(
            &db,
            &path,
            &crate::services::session_usage::load_sync_cursors(&db).unwrap(),
        )?;
        assert_eq!(result.skipped, 1, "守卫跳过计入 skipped");
        assert_eq!(result.imported, 1);
        assert_eq!(query_rows(&db)?.len(), 1);
        Ok(())
    }

    #[test]
    fn host_usage_json_skips_imported_sessions() -> Result<(), AppError> {
        for (label, marker, meta) in [
            (
                "legacy marker file",
                Some("grok-imported-created-at"),
                r#"{"origin":"host-native"}"#,
            ),
            ("legacy origin", None, r#"{"origin":"legacy-grok"}"#),
            ("cursor-cli origin", None, r#"{"origin":"cursor-cli"}"#),
            (
                "registry origin",
                None,
                r#"{"origin":"agent-host-registry"}"#,
            ),
        ] {
            let db = Database::memory()?;
            let temp = tempdir().expect("tempdir");
            let session_id = "sess-host-imported";
            let content = host_usage_json(
                session_id,
                &[("t1", OLD_EPOCH, "grok-4.5-build", 100, 10, 0)],
            );
            let path = write_host_usage_file(temp.path(), session_id, &content);
            let session_dir = path.parent().unwrap();
            std::fs::write(session_dir.join("meta.json"), meta).expect("meta");
            if let Some(marker) = marker {
                std::fs::write(session_dir.join(marker), b"").expect("marker");
            }
            let result = sync_single_host_usage_file(
                &db,
                &path,
                &crate::services::session_usage::load_sync_cursors(&db).unwrap(),
            )?;
            assert_eq!(result.imported, 0, "{label}: 导入副本不得入账");
            assert!(
                query_rows(&db)?.is_empty(),
                "{label}: 导入副本不得写 proxy_request_logs"
            );
        }
        Ok(())
    }

    #[test]
    fn host_usage_json_reads_reasoning_effort_from_session_file() -> Result<(), AppError> {
        let db = Database::memory()?;
        let temp = tempdir().expect("tempdir");
        let session_id = "sess-host-effort";
        let content = host_usage_json(
            session_id,
            &[("t1", OLD_EPOCH, "grok-4.5-build", 100, 10, 0)],
        );
        let path = write_host_usage_file(temp.path(), session_id, &content);
        std::fs::write(
            path.parent().unwrap().join("grok-session-effort"),
            "grok-4.5-build\nxhigh",
        )
        .expect("effort file");
        assert_eq!(
            sync_single_host_usage_file(
                &db,
                &path,
                &crate::services::session_usage::load_sync_cursors(&db).unwrap()
            )?
            .imported,
            1
        );
        let conn = lock_conn!(db.conn);
        let effort: Option<String> = conn.query_row(
            "SELECT reasoning_effort FROM proxy_request_logs
             WHERE data_source = 'grok_session'",
            [],
            |row| row.get(0),
        )?;
        assert_eq!(effort.as_deref(), Some("xhigh"));
        Ok(())
    }

    #[test]
    fn collect_host_usage_files_finds_both_storage_layouts() {
        let temp = tempdir().expect("tempdir");
        for root_name in ["agent-host", "agent-host-daemon"] {
            let root = temp.path().join(root_name);
            write_host_usage_file(&root, "s1", &host_usage_json("s1", &[]));
        }
        let mut files = Vec::new();
        for root_name in ["agent-host", "agent-host-daemon"] {
            let sessions = temp.path().join(root_name).join("sessions");
            collect_host_usage_files_in(&sessions, &mut files);
        }
        assert_eq!(files.len(), 2);
        assert!(files.iter().all(|p| p.ends_with("usage.json")));
    }

    #[test]
    fn host_usage_json_keeps_legacy_updates_import_working() -> Result<(), AppError> {
        // 旧版 updates.jsonl 与新版 usage.json 并存：两路互不影响，旧链路仍按原逻辑导入。
        let db = Database::memory()?;
        let temp = tempdir().expect("tempdir");
        let lines = vec![usage_event_line(
            OLD_EPOCH,
            "p1",
            &model_counters("grok-4.5-build", 100, 10, 0, 1),
        )];
        let legacy_path = write_session_file(temp.path(), "sess-legacy-coexist", &lines);
        assert_eq!(
            sync_single_grok_file(
                &db,
                &legacy_path,
                &crate::services::session_usage::load_sync_cursors(&db).unwrap()
            )?
            .imported,
            1
        );

        let session_id = "sess-host-coexist";
        let content = host_usage_json(
            session_id,
            &[("t1", OLD_EPOCH, "grok-4.5-build", 200, 20, 0)],
        );
        let host_path = write_host_usage_file(temp.path(), session_id, &content);
        assert_eq!(
            sync_single_host_usage_file(
                &db,
                &host_path,
                &crate::services::session_usage::load_sync_cursors(&db).unwrap()
            )?
            .imported,
            1
        );
        assert_eq!(query_rows(&db)?.len(), 2);
        Ok(())
    }

    fn rollup_grok_output(db: &Database) -> Result<(i64, i64), AppError> {
        let conn = lock_conn!(db.conn);
        conn.query_row(
            "SELECT COALESCE(SUM(request_count), 0), COALESCE(SUM(output_tokens), 0)
             FROM usage_daily_rollups WHERE app_type = 'grokbuild'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .map_err(Into::into)
    }

    fn grok_receipt_count(db: &Database) -> Result<i64, AppError> {
        let conn = lock_conn!(db.conn);
        conn.query_row(
            "SELECT COUNT(*) FROM session_usage_dedup WHERE data_source = 'grok_session'",
            [],
            |r| r.get(0),
        )
        .map_err(Into::into)
    }

    fn force_rescan_host(db: &Database, path: &Path) -> Result<(), AppError> {
        let conn = lock_conn!(db.conn);
        conn.execute(
            "UPDATE session_log_sync SET last_modified = 0 WHERE file_path = ?1",
            rusqlite::params![path.to_string_lossy().as_ref()],
        )?;
        Ok(())
    }

    #[test]
    fn host_usage_json_resume_after_rollup_does_not_recount_pruned_turns() -> Result<(), AppError> {
        // 评审复现：40 天前一导入即入账并汇总剪掉明细；一个多月后同一会话续聊两轮，
        // usage.json 整份重写带回旧轮。旧轮必须靠收据跳过，只计新轮。
        let db = Database::memory()?;
        let temp = tempdir().expect("tempdir");
        let session_id = "sess-host-rollup-resume";
        let old_turn = unix_now() - 40 * 86400;
        let first = host_usage_json(
            session_id,
            &[("t-old", old_turn, "grok-4.5-build", 100, 20, 0)],
        );
        let path = write_host_usage_file(temp.path(), session_id, &first);
        let cursors = crate::services::session_usage::load_sync_cursors(&db).unwrap();
        assert_eq!(
            sync_single_host_usage_file(&db, &path, &cursors)?.imported,
            1
        );
        assert_eq!(db.rollup_and_prune(30)?, 1);
        assert!(query_rows(&db)?.is_empty());

        for (turn_id, output) in [("t-new-1", 15u64), ("t-new-2", 25u64)] {
            let content = host_usage_json(
                session_id,
                &[
                    ("t-old", old_turn, "grok-4.5-build", 100, 20, 0),
                    (turn_id, old_turn + 3600, "grok-4.5-build", 200, output, 0),
                ],
            );
            std::fs::write(&path, content).expect("rewrite");
            force_rescan_host(&db, &path)?;
            let cursors = crate::services::session_usage::load_sync_cursors(&db).unwrap();
            let result = sync_single_host_usage_file(&db, &path, &cursors)?;
            assert_eq!(result.imported, 1, "{turn_id}: 只计新轮");
        }

        assert_eq!(db.rollup_and_prune(30)?, 2);
        let (reqs, out) = rollup_grok_output(&db)?;
        assert_eq!((reqs, out), (3, 60), "旧轮不得重复汇总");
        Ok(())
    }

    #[test]
    fn host_usage_json_takeover_skipped_turn_is_not_reimported_after_prune() -> Result<(), AppError>
    {
        // 评审提到的第二面：接管守卫跳过的轮次（代理行已记账）不落明细，
        // 若收据缺失，明细清理后重读文件会把这一轮补插一遍。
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
                    "grok-proxy-old",
                    "some-provider",
                    "grokbuild",
                    "grok-4.5",
                    "grok-4.5",
                    999,
                    88,
                    0,
                    0,
                    "0.01",
                    100,
                    200,
                    OLD_EPOCH + 30,
                    "proxy"
                ],
            )?;
        }
        let temp = tempdir().expect("tempdir");
        let session_id = "sess-host-guard-prune";
        let content = host_usage_json(
            session_id,
            &[("t-guarded", OLD_EPOCH, "grok-4.5-build", 100, 10, 0)],
        );
        let path = write_host_usage_file(temp.path(), session_id, &content);
        let cursors = crate::services::session_usage::load_sync_cursors(&db).unwrap();
        let result = sync_single_host_usage_file(&db, &path, &cursors)?;
        assert_eq!(result.skipped, 1);
        assert!(query_rows(&db)?.is_empty());
        assert_eq!(grok_receipt_count(&db)?, 1, "守卫跳过也写永久收据");

        // 代理行与旧记录都超过 30 天被清掉；文件重写带回同一轮
        assert!(db.rollup_and_prune(30)? >= 1);
        let rewritten = host_usage_json(
            session_id,
            &[
                ("t-guarded", OLD_EPOCH, "grok-4.5-build", 100, 10, 0),
                ("t-new", OLD_EPOCH + 7200, "grok-4.5-build", 50, 5, 0),
            ],
        );
        std::fs::write(&path, rewritten).expect("rewrite");
        force_rescan_host(&db, &path)?;
        let cursors = crate::services::session_usage::load_sync_cursors(&db).unwrap();
        let result = sync_single_host_usage_file(&db, &path, &cursors)?;
        assert_eq!(result.imported, 1, "守卫跳过的旧轮不得补插，只计新轮");
        let rows = query_rows(&db)?;
        assert_eq!(rows.len(), 1);
        assert!(rows[0].0.contains(":t-new:"));
        Ok(())
    }

    #[test]
    fn host_usage_json_imported_session_counts_only_turns_after_import() -> Result<(), AppError> {
        // 2.0.21 实测：导入会话 meta.json.createdAtMs 是导入时刻，usage.json 只含导入后
        // 的续聊轮次；grok-imported-created-at 文件内容是旧会话创建时间，不是截止。
        let db = Database::memory()?;
        let temp = tempdir().expect("tempdir");
        let session_id = "sess-host-imported-resumed";
        let import_ms = OLD_EPOCH * 1000 + 500;
        let content = host_usage_json(
            session_id,
            &[
                ("t-before", OLD_EPOCH, "grok-4.5-build", 100, 10, 0),
                ("t-after", OLD_EPOCH + 60, "grok-4.5-build", 200, 20, 0),
            ],
        );
        let path = write_host_usage_file(temp.path(), session_id, &content);
        let session_dir = path.parent().unwrap();
        std::fs::write(
            session_dir.join("meta.json"),
            format!(r#"{{"origin":"host-native","createdAtMs":{import_ms}}}"#),
        )
        .expect("meta");
        // 标记文件内容故意写得比任何轮次都晚：不得拿它当截止
        std::fs::write(
            session_dir.join("grok-imported-created-at"),
            "2026-12-25T00:00:00+00:00",
        )
        .expect("marker");

        let cursors = crate::services::session_usage::load_sync_cursors(&db).unwrap();
        let result = sync_single_host_usage_file(&db, &path, &cursors)?;
        assert_eq!(result.imported, 1, "导入后续聊的轮次必须计入");
        assert_eq!(result.skipped, 1, "导入前的旧轮跳过");
        let rows = query_rows(&db)?;
        assert_eq!(rows.len(), 1);
        assert!(rows[0].0.contains(":t-after:"));
        assert_eq!(
            grok_receipt_count(&db)?,
            1,
            "导入前的轮次不写收据（不算本轮次）"
        );

        // 再次续聊：旧轮依旧跳过，新轮入账
        let resumed = host_usage_json(
            session_id,
            &[
                ("t-before", OLD_EPOCH, "grok-4.5-build", 100, 10, 0),
                ("t-after", OLD_EPOCH + 60, "grok-4.5-build", 200, 20, 0),
                ("t-resumed", OLD_EPOCH + 120, "grok-4.5-build", 300, 30, 0),
            ],
        );
        std::fs::write(&path, resumed).expect("rewrite");
        force_rescan_host(&db, &path)?;
        let cursors = crate::services::session_usage::load_sync_cursors(&db).unwrap();
        let result = sync_single_host_usage_file(&db, &path, &cursors)?;
        assert_eq!(result.imported, 1, "重写文件只补新轮");
        assert_eq!(query_rows(&db)?.len(), 2);
        Ok(())
    }

    #[test]
    fn host_usage_json_imported_session_without_created_at_is_skipped_whole() -> Result<(), AppError>
    {
        // 没有任何时间依据的导入副本：无法区分导入前/后轮次，保留旧行为整会话跳过。
        let db = Database::memory()?;
        let temp = tempdir().expect("tempdir");
        let session_id = "sess-host-imported-no-time";
        let content = host_usage_json(
            session_id,
            &[("t1", OLD_EPOCH, "grok-4.5-build", 100, 10, 0)],
        );
        let path = write_host_usage_file(temp.path(), session_id, &content);
        std::fs::write(path.parent().unwrap().join("grok-imported-model"), b"{}").expect("marker");
        let cursors = crate::services::session_usage::load_sync_cursors(&db).unwrap();
        let result = sync_single_host_usage_file(&db, &path, &cursors)?;
        assert_eq!(result.imported, 0);
        assert!(query_rows(&db)?.is_empty());
        assert_eq!(grok_receipt_count(&db)?, 0);
        Ok(())
    }

    #[test]
    fn host_usage_json_forked_session_counts_only_turns_after_fork() -> Result<(), AppError> {
        // 2.0.21 实测：分叉会把源会话 usage.json 的所有轮次原样抄进分叉（turnId/endedAt
        // 相同），分叉时刻之后的轮次才属于分叉自己。源会话与分叉都同步时父轮只算一次。
        let db = Database::memory()?;
        let temp = tempdir().expect("tempdir");
        let parent_id = "sess-host-parent";
        let parent_content = host_usage_json(
            parent_id,
            &[("t-shared", OLD_EPOCH, "grok-4.5-build", 100, 10, 0)],
        );
        let parent_path = write_host_usage_file(temp.path(), parent_id, &parent_content);
        let cursors = crate::services::session_usage::load_sync_cursors(&db).unwrap();
        assert_eq!(
            sync_single_host_usage_file(&db, &parent_path, &cursors)?.imported,
            1
        );

        let fork_id = "sess-host-fork";
        let fork_ms = OLD_EPOCH * 1000 + 500;
        let fork_content = host_usage_json(
            fork_id,
            &[
                ("t-shared", OLD_EPOCH, "grok-4.5-build", 100, 10, 0),
                ("t-fork-own", OLD_EPOCH + 120, "grok-4.5-build", 300, 30, 0),
            ],
        );
        let fork_path = write_host_usage_file(temp.path(), fork_id, &fork_content);
        let fork_dir = fork_path.parent().unwrap();
        std::fs::write(
            fork_dir.join("grok-fork-created-at"),
            chrono::DateTime::from_timestamp_millis(fork_ms)
                .expect("valid fork time")
                .to_rfc3339(),
        )
        .expect("fork time");
        std::fs::write(fork_dir.join("grok-fork"), parent_id).expect("fork mark");
        std::fs::write(
            fork_dir.join("meta.json"),
            r#"{"origin":"migrated-from-renderer-cas","createdAtMs":0}"#,
        )
        .expect("meta");

        let cursors = crate::services::session_usage::load_sync_cursors(&db).unwrap();
        let result = sync_single_host_usage_file(&db, &fork_path, &cursors)?;
        assert_eq!(result.imported, 1, "只计分叉后新轮");
        assert_eq!(result.skipped, 1, "抄自源会话的旧轮跳过（不记收据）");
        let rows = query_rows(&db)?;
        assert_eq!(rows.len(), 2);
        assert!(rows
            .iter()
            .any(|r| r.0.contains(":t-shared:") && r.0.contains(parent_id)));
        assert!(rows
            .iter()
            .any(|r| r.0.contains(":t-fork-own:") && r.0.contains(fork_id)));
        Ok(())
    }

    #[test]
    fn host_usage_json_fork_without_timestamp_is_skipped_whole() -> Result<(), AppError> {
        let db = Database::memory()?;
        let temp = tempdir().expect("tempdir");
        let session_id = "sess-host-fork-no-time";
        let content = host_usage_json(
            session_id,
            &[("t1", OLD_EPOCH, "grok-4.5-build", 100, 10, 0)],
        );
        let path = write_host_usage_file(temp.path(), session_id, &content);
        std::fs::write(path.parent().unwrap().join("grok-fork"), "parent").expect("fork mark");
        let cursors = crate::services::session_usage::load_sync_cursors(&db).unwrap();
        let result = sync_single_host_usage_file(&db, &path, &cursors)?;
        assert_eq!(result.imported, 0);
        assert!(query_rows(&db)?.is_empty());
        Ok(())
    }

    #[test]
    fn host_usage_json_fork_of_imported_session_uses_fork_time() -> Result<(), AppError> {
        // 实测：分叉导入会话时子目录继承 grok-imported-model。截止应取分叉时刻
        // （这里用回退的 meta.createdAtMs 验证），不能因导入标记整会话跳过。
        let db = Database::memory()?;
        let temp = tempdir().expect("tempdir");
        let session_id = "sess-host-fork-of-imported";
        let fork_ms = OLD_EPOCH * 1000 + 500;
        let content = host_usage_json(
            session_id,
            &[
                ("t-before", OLD_EPOCH, "grok-4.5-build", 100, 10, 0),
                ("t-own", OLD_EPOCH + 180, "grok-4.5-build", 400, 40, 0),
            ],
        );
        let path = write_host_usage_file(temp.path(), session_id, &content);
        let dir = path.parent().unwrap();
        std::fs::write(dir.join("grok-imported-model"), b"{}").expect("inherited marker");
        std::fs::write(dir.join("grok-fork"), "parent").expect("fork mark");
        std::fs::write(
            dir.join("meta.json"),
            format!(r#"{{"origin":"migrated-from-renderer-cas","createdAtMs":{fork_ms}}}"#),
        )
        .expect("meta");

        let cursors = crate::services::session_usage::load_sync_cursors(&db).unwrap();
        let result = sync_single_host_usage_file(&db, &path, &cursors)?;
        assert_eq!(result.imported, 1);
        let rows = query_rows(&db)?;
        assert_eq!(rows.len(), 1);
        assert!(rows[0].0.contains(":t-own:"));
        Ok(())
    }

    #[test]
    fn host_usage_json_side_question_fork_is_gated() -> Result<(), AppError> {
        let db = Database::memory()?;
        let temp = tempdir().expect("tempdir");
        let session_id = "sess-host-side-question";
        let fork_ms = OLD_EPOCH * 1000 + 500;
        let content = host_usage_json(
            session_id,
            &[
                ("t-before", OLD_EPOCH, "grok-4.5-build", 100, 10, 0),
                ("t-own", OLD_EPOCH + 30, "grok-4.5-build", 50, 5, 0),
            ],
        );
        let path = write_host_usage_file(temp.path(), session_id, &content);
        let dir = path.parent().unwrap();
        std::fs::write(dir.join("grok-side-question"), b"").expect("side-question mark");
        std::fs::write(
            dir.join("meta.json"),
            format!(r#"{{"createdAtMs":{fork_ms}}}"#),
        )
        .expect("meta");
        let cursors = crate::services::session_usage::load_sync_cursors(&db).unwrap();
        let result = sync_single_host_usage_file(&db, &path, &cursors)?;
        assert_eq!(result.imported, 1);
        assert!(query_rows(&db)?[0].0.contains(":t-own:"));
        Ok(())
    }

    #[test]
    fn legacy_updates_import_is_protected_after_rollup() -> Result<(), AppError> {
        // 1.x 导入器复用同一去重收据：明细汇总剪掉后，同一 updates.jsonl 换新路径/清游标
        // 重读（如归档副本）也不得把已入账轮次再插一次。
        let db = Database::memory()?;
        let temp = tempdir().expect("tempdir");
        let old_epoch = unix_now() - 40 * 86400;
        let lines = vec![usage_event_line(
            old_epoch,
            "p-old",
            &model_counters("grok-4.5-build", 100, 20, 0, 1),
        )];
        let path = write_session_file(temp.path(), "sess-legacy-rollup", &lines);
        let cursors = crate::services::session_usage::load_sync_cursors(&db).unwrap();
        assert_eq!(sync_single_grok_file(&db, &path, &cursors)?.imported, 1);
        assert_eq!(db.rollup_and_prune(30)?, 1);

        {
            let conn = lock_conn!(db.conn);
            conn.execute("DELETE FROM session_log_sync", [])?;
        }
        let cursors = crate::services::session_usage::load_sync_cursors(&db).unwrap();
        let again = sync_single_grok_file(&db, &path, &cursors)?;
        assert_eq!(again.imported, 0, "已汇总轮次不得重新入账");
        assert!(query_rows(&db)?.is_empty());
        assert_eq!(grok_receipt_count(&db)?, 1);
        Ok(())
    }

    #[test]
    fn insert_grok_entry_never_overwrites_foreign_source() -> Result<(), AppError> {
        let db = Database::memory()?;
        let request_id = "grok_session:sess-x:collision:grok-4.5-build";
        {
            let conn = lock_conn!(db.conn);
            conn.execute(
                "INSERT INTO proxy_request_logs (
                    request_id, provider_id, app_type, model, request_model,
                    input_tokens, output_tokens, total_cost_usd, latency_ms, status_code,
                    created_at, data_source
                ) VALUES (?1, 'p', 'grokbuild', 'grok-4.5-build', 'grok-4.5-build',
                          50, 5, '0.01', 10, 200, ?2, 'proxy')",
                rusqlite::params![request_id, OLD_EPOCH],
            )?;
        }
        let turn = GrokCounters {
            input: 999,
            output: 99,
            ..Default::default()
        };
        assert!(!insert_grok_session_entry(
            &db,
            request_id,
            &turn,
            false,
            "grok-4.5-build",
            None,
            "sess-x",
            OLD_EPOCH,
        )?);
        let conn = lock_conn!(db.conn);
        let (inp, source): (i64, String) = conn.query_row(
            "SELECT input_tokens, data_source FROM proxy_request_logs WHERE request_id = ?1",
            [request_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        assert_eq!(inp, 50);
        assert_eq!(source, "proxy");
        Ok(())
    }

    #[test]
    fn host_usage_json_marker_added_after_skip_all_triggers_rescan() -> Result<(), AppError> {
        // 分叉/导入标记可能晚于 usage.json 落盘。首次扫描因缺时间依据 SkipAll 并推进
        // 游标；随后 meta.json 出现（usage.json 未变）必须靠 sibling 指纹触发重评，
        // 否则该会话永久漏记。
        let db = Database::memory()?;
        let temp = tempdir().expect("tempdir");
        let session_id = "sess-host-late-meta";
        let fork_ms = OLD_EPOCH * 1000 + 500;
        let content = host_usage_json(
            session_id,
            &[
                ("t-shared", OLD_EPOCH, "grok-4.5-build", 100, 10, 0),
                ("t-own", OLD_EPOCH + 120, "grok-4.5-build", 300, 30, 0),
            ],
        );
        let path = write_host_usage_file(temp.path(), session_id, &content);
        let dir = path.parent().unwrap();
        std::fs::write(dir.join("grok-fork"), "parent").expect("fork mark");

        let cursors = crate::services::session_usage::load_sync_cursors(&db).unwrap();
        let first = sync_single_host_usage_file(&db, &path, &cursors)?;
        assert_eq!(first.imported, 0, "无时间依据先整会话跳过");
        assert!(query_rows(&db)?.is_empty());

        // meta.json 晚到（usage.json 未改）：分叉时刻应让 t-own 被计入
        std::fs::write(
            dir.join("meta.json"),
            format!(r#"{{"origin":"migrated-from-renderer-cas","createdAtMs":{fork_ms}}}"#),
        )
        .expect("meta");
        let cursors = crate::services::session_usage::load_sync_cursors(&db).unwrap();
        let second = sync_single_host_usage_file(&db, &path, &cursors)?;
        assert_eq!(second.imported, 1, "sibling 变化必须触发重评");
        let rows = query_rows(&db)?;
        assert_eq!(rows.len(), 1);
        assert!(rows[0].0.contains(":t-own:"));
        Ok(())
    }

    #[test]
    fn host_usage_json_unreadable_meta_defers_without_advancing_cursor() -> Result<(), AppError> {
        // meta.json 存在但内容坏掉：无法确认 origin/时间依据，必须保守跳过且不推进游标；
        // 修复后下一轮能正常导入。
        let db = Database::memory()?;
        let temp = tempdir().expect("tempdir");
        let session_id = "sess-host-bad-meta";
        let content = host_usage_json(
            session_id,
            &[("t1", OLD_EPOCH, "grok-4.5-build", 100, 10, 0)],
        );
        let path = write_host_usage_file(temp.path(), session_id, &content);
        let dir = path.parent().unwrap();
        std::fs::write(dir.join("meta.json"), b"{not json").expect("bad meta");

        let cursors = crate::services::session_usage::load_sync_cursors(&db).unwrap();
        let first = sync_single_host_usage_file(&db, &path, &cursors)?;
        assert_eq!(first.imported, 0);
        assert_eq!(first.deferred_files, 1);
        assert!(query_rows(&db)?.is_empty());
        let (last_modified, _) = get_sync_state(&db, &path.to_string_lossy())?;
        assert_eq!(last_modified, 0, "meta 暂不可读时不得推进游标");

        std::fs::write(
            dir.join("meta.json"),
            r#"{"origin":"host-native","createdAtMs":1700000000000}"#,
        )
        .expect("fixed meta");
        let cursors = crate::services::session_usage::load_sync_cursors(&db).unwrap();
        let second = sync_single_host_usage_file(&db, &path, &cursors)?;
        assert_eq!(second.imported, 1, "meta 恢复后照常导入");
        Ok(())
    }

    #[test]
    fn host_usage_json_tolerates_malformed_fields_per_turn() -> Result<(), AppError> {
        // 单字段类型异常（null/浮点/字符串数字/数字时间戳/坏 turn 条目）不得丢整个会话。
        let db = Database::memory()?;
        let temp = tempdir().expect("tempdir");
        let session_id = "sess-host-tolerant";
        let old_ms = OLD_EPOCH * 1000;
        let content = format!(
            r#"{{"sessionId":"{session_id}","turns":[
                {{"turnNumber":1,"turnId":"good","endedAt":"{ended}","inputTokens":100,"outputTokens":10,"cachedReadTokens":0,"modelUsage":{{"grok-4.5-build":{{"inputTokens":100,"outputTokens":10,"cachedReadTokens":0,"modelCalls":1}}}}}},
                "not-an-object",
                {{"turnNumber":7,"endedAt":{old_ms},"inputTokens":"200","outputTokens":2.9,"cachedReadTokens":null,"modelCalls":1.0,"costIsPartial":"true"}},
                {{"turnNumber":7,"endedAt":{old_secs},"inputTokens":300,"outputTokens":30,"cachedReadTokens":0,"modelUsage":{{"grok-4.5-build":{{"inputTokens":300,"outputTokens":30,"cachedReadTokens":0,"modelCalls":1}},"bad":"x"}}}},
                {{"turnNumber":9,"turnId":"","endedAt":"not-a-date","inputTokens":999,"outputTokens":99,"cachedReadTokens":0}}
            ]}}"#,
            ended = epoch_to_rfc3339(OLD_EPOCH),
            old_ms = old_ms,
            old_secs = OLD_EPOCH + 60
        );
        let path = write_host_usage_file(temp.path(), session_id, &content);
        let cursors = crate::services::session_usage::load_sync_cursors(&db).unwrap();
        let result = sync_single_host_usage_file(&db, &path, &cursors)?;
        assert_eq!(result.imported, 3, "三个可用 turn 均应入账");

        let rows = query_rows(&db)?;
        assert_eq!(rows.len(), 3);
        // 缺 turnId 的两轮都叫 7：首轮沿用 `turn7`（兼容旧行），第二轮补位置索引不撞键
        assert!(rows.iter().any(|r| r.0.contains(":good:")));
        assert!(rows.iter().any(|r| r.0.contains(":turn7:")));
        assert!(rows.iter().any(|r| r.0.contains(":turn7#3:")));
        let first_seven = rows.iter().find(|r| r.0.contains(":turn7:")).unwrap();
        assert_eq!((first_seven.1, first_seven.2), (200, 2));
        let second_seven = rows.iter().find(|r| r.0.contains(":turn7#3:")).unwrap();
        assert_eq!((second_seven.1, second_seven.2), (300, 30));
        Ok(())
    }

    #[test]
    fn host_usage_json_turn_id_fallback_does_not_collide() -> Result<(), AppError> {
        // 两轮都缺 turnId 且 turnNumber 相同：位置索引保证不撞键、不互相覆盖。
        let db = Database::memory()?;
        let temp = tempdir().expect("tempdir");
        let session_id = "sess-host-no-turn-id";
        let content = format!(
            r#"{{"sessionId":"{session_id}","turns":[
                {{"turnNumber":1,"endedAt":"{ended}","inputTokens":100,"outputTokens":10,"cachedReadTokens":0}},
                {{"turnNumber":1,"endedAt":"{ended2}","inputTokens":200,"outputTokens":20,"cachedReadTokens":0}}
            ]}}"#,
            ended = epoch_to_rfc3339(OLD_EPOCH),
            ended2 = epoch_to_rfc3339(OLD_EPOCH + 60)
        );
        let path = write_host_usage_file(temp.path(), session_id, &content);
        let cursors = crate::services::session_usage::load_sync_cursors(&db).unwrap();
        let result = sync_single_host_usage_file(&db, &path, &cursors)?;
        assert_eq!(result.imported, 2, "缺失 turnId 的两轮都必须入账");
        let rows = query_rows(&db)?;
        assert_eq!(rows.len(), 2);
        let first = rows
            .iter()
            .find(|r| r.0.contains(":turn1:"))
            .expect("首轮键");
        let second = rows
            .iter()
            .find(|r| r.0.contains(":turn1#1:"))
            .expect("次轮键");
        assert_eq!((first.1, first.2), (100, 10));
        assert_eq!((second.1, second.2), (200, 20));
        Ok(())
    }

    #[test]
    fn host_meta_created_at_ms_handles_seconds_and_rejects_placeholders() {
        let seconds = serde_json::json!({"createdAtMs": 1_700_000_060u64});
        assert_eq!(
            host_meta_created_at_ms(&seconds),
            Some(1_700_000_060_000),
            "秒级时间戳应按 ×1000 解释"
        );
        let millis = serde_json::json!({"createdAtMs": 1_700_000_060_000u64});
        assert_eq!(host_meta_created_at_ms(&millis), Some(1_700_000_060_000));
        assert_eq!(
            host_meta_created_at_ms(&serde_json::json!({"createdAtMs": 5})),
            None,
            "占位小正数不能当截止"
        );
        assert_eq!(
            host_meta_created_at_ms(&serde_json::json!({"createdAtMs": 0})),
            None
        );
        assert_eq!(
            host_meta_created_at_ms(&serde_json::json!({"createdAtMs": 12345})),
            None,
            "明显无效的值视为缺失"
        );
        assert_eq!(
            host_meta_created_at_ms(&serde_json::json!({"createdAt": "2023-11-14T22:13:20Z"})),
            Some(OLD_EPOCH * 1000)
        );
    }

    #[test]
    fn host_usage_json_single_turn_failure_is_isolated_by_savepoint() -> Result<(), AppError> {
        // 单文件多轮在一个事务里写入；其中一轮中途失败只回滚该轮的 savepoint，
        // 其余轮次照常入账、游标照常推进，失败轮下一轮重试仍可导入。
        let db = Database::memory()?;
        let session_id = "sess-host-savepoint";
        let fail_id = format!("grok_session:{session_id}:t-fail:grok-4.5-build");
        {
            let conn = lock_conn!(db.conn);
            conn.execute_batch(&format!(
                "CREATE TEMP TRIGGER grok_fail_one_turn
                 BEFORE INSERT ON proxy_request_logs
                 WHEN NEW.request_id = '{fail_id}'
                 BEGIN SELECT RAISE(ABORT, 'boom'); END;"
            ))?;
        }
        let temp = tempdir().expect("tempdir");
        let content = host_usage_json(
            session_id,
            &[
                ("t-ok-1", OLD_EPOCH, "grok-4.5-build", 100, 10, 0),
                ("t-fail", OLD_EPOCH + 60, "grok-4.5-build", 200, 20, 0),
                ("t-ok-2", OLD_EPOCH + 120, "grok-4.5-build", 300, 30, 0),
            ],
        );
        let path = write_host_usage_file(temp.path(), session_id, &content);
        let cursors = crate::services::session_usage::load_sync_cursors(&db).unwrap();
        let first = sync_single_host_usage_file(&db, &path, &cursors)?;
        assert_eq!(first.imported, 2, "失败轮之外的轮次照常入账");
        assert_eq!(first.skipped, 1);
        let rows = query_rows(&db)?;
        assert_eq!(rows.len(), 2);
        assert!(rows.iter().all(|r| !r.0.contains(":t-fail:")));

        // 撤掉故障触发器并重写触发重扫：失败轮补上，已入账两轮不重复
        {
            let conn = lock_conn!(db.conn);
            conn.execute_batch("DROP TRIGGER grok_fail_one_turn;")?;
        }
        force_rescan_host(&db, &path)?;
        let cursors = crate::services::session_usage::load_sync_cursors(&db).unwrap();
        let second = sync_single_host_usage_file(&db, &path, &cursors)?;
        assert_eq!(second.imported, 1);
        let rows = query_rows(&db)?;
        assert_eq!(rows.len(), 3);
        assert!(rows.iter().any(|r| r.0.contains(":t-fail:")));
        Ok(())
    }

    #[test]
    fn host_usage_json_placeholder_cutoff_falls_back_to_skip_all() -> Result<(), AppError> {
        // createdAtMs 为占位小正数：视为缺失 → 导入会话走 SkipAll，不能把 1970 当截止放行。
        let db = Database::memory()?;
        let temp = tempdir().expect("tempdir");
        let session_id = "sess-host-placeholder-cutoff";
        let content = host_usage_json(
            session_id,
            &[("t1", OLD_EPOCH, "grok-4.5-build", 100, 10, 0)],
        );
        let path = write_host_usage_file(temp.path(), session_id, &content);
        let dir = path.parent().unwrap();
        std::fs::write(dir.join("grok-imported-model"), b"{}").expect("marker");
        std::fs::write(dir.join("meta.json"), r#"{"createdAtMs":5}"#).expect("meta");
        let cursors = crate::services::session_usage::load_sync_cursors(&db).unwrap();
        let result = sync_single_host_usage_file(&db, &path, &cursors)?;
        assert_eq!(result.imported, 0);
        assert!(query_rows(&db)?.is_empty());
        Ok(())
    }
}
