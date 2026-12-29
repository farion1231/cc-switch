//! 用量统计与请求日志导出（CSV / XLSX）
//!
//! 导出复用现有用量查询与统计口径：
//! - 请求日志复用 `get_request_logs` 的筛选、跨源去重与字段投影，但不分页、不写库；
//! - 总览 / 供应商 / 模型 / 每日统计直接复用 Dashboard 的查询方法；
//! - CSV 仅含请求日志，UTF-8 带 BOM，文本字段做公式注入防护；
//! - XLSX 是原生 Open XML 工作簿（`zip` + 手写最小 OOXML），包含多个工作表。

use std::io::{BufWriter, Seek, Write};
use std::path::Path;
use std::sync::LazyLock;

use chrono::{DateTime, Local, NaiveDate, NaiveDateTime, NaiveTime, TimeZone};
use regex::Regex;
use serde::{Deserialize, Serialize};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipWriter};

use crate::database::Database;
use crate::error::AppError;
use crate::services::sql_helpers::{
    is_cache_inclusive_app, INPUT_TOKEN_SEMANTICS_FRESH, INPUT_TOKEN_SEMANTICS_TOTAL,
};
use crate::services::usage_stats::{
    DailyStats, LogFilters, ModelStats, ProviderStats, RequestLogDetail, UsageFilter, UsageSummary,
    FIRST_TOKEN_DEDUCTIBLE_SOURCES, SPEED_ESTIMATE_MIN_DURATION_MS,
    SPEED_ESTIMATE_MIN_OUTPUT_TOKENS, SPEED_MAX_TPS, SPEED_MIN_GENERATION_MS,
    SPEED_MIN_OUTPUT_TOKENS,
};

/// Excel 单工作表最大数据行数（含表头共 1,048,576 行）。
const MAX_XLSX_DATA_ROWS: u64 = 1_048_575;

/// 导出格式。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UsageExportFormat {
    Xlsx,
    Csv,
}

impl UsageExportFormat {
    pub fn parse(raw: &str) -> Result<Self, AppError> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "xlsx" | "excel" => Ok(Self::Xlsx),
            "csv" => Ok(Self::Csv),
            other => Err(AppError::Message(format!("不支持的导出格式: {other}"))),
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Xlsx => "xlsx",
            Self::Csv => "csv",
        }
    }

    pub fn extension(self) -> &'static str {
        match self {
            Self::Xlsx => "xlsx",
            Self::Csv => "csv",
        }
    }

    pub fn dialog_label(self) -> &'static str {
        match self {
            Self::Xlsx => "Excel Workbook",
            Self::Csv => "CSV",
        }
    }
}

/// 导出范围：当前筛选，或忽略筛选导出全部本地可用记录。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UsageExportScope {
    Filtered,
    All,
}

impl UsageExportScope {
    pub fn parse(raw: &str) -> Result<Self, AppError> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "filtered" | "current" => Ok(Self::Filtered),
            "all" => Ok(Self::All),
            other => Err(AppError::Message(format!("不支持的导出范围: {other}"))),
        }
    }
}

/// 已校验的导出请求（在弹保存对话框前构造）。
#[derive(Debug, Clone)]
pub struct UsageExportSpec {
    pub format: UsageExportFormat,
    pub scope: UsageExportScope,
    /// 已归一化的筛选条件：`all` 范围下为空；`0` 起点视为未指定。
    pub filters: LogFilters,
}

impl UsageExportSpec {
    pub fn new(format: &str, scope: &str, filters: Option<LogFilters>) -> Result<Self, AppError> {
        let format = UsageExportFormat::parse(format)?;
        let scope = UsageExportScope::parse(scope)?;
        let mut filters = match scope {
            UsageExportScope::All => LogFilters::default(),
            UsageExportScope::Filtered => filters.unwrap_or_default(),
        };
        // 前端「全部」用 0 表示最早；对统计与导出而言等同于不设下限。
        if filters.start_date.is_some_and(|ts| ts <= 0) {
            filters.start_date = None;
        }
        if filters.end_date.is_some_and(|ts| ts <= 0) {
            filters.end_date = None;
        }
        Ok(Self {
            format,
            scope,
            filters,
        })
    }

    /// 默认文件名，例如 `CC-Switch-Usage-20261201-20261207.xlsx`。
    pub fn default_file_name(&self, now: DateTime<Local>) -> String {
        let end_ts = self.filters.end_date.unwrap_or_else(|| now.timestamp());
        let end = format_file_date(end_ts).unwrap_or_else(|| now.format("%Y%m%d").to_string());
        let start = self.filters.start_date.and_then(format_file_date);
        let range = match start {
            Some(start) => format!("{start}-{end}"),
            None => format!("All-{end}"),
        };
        let prefix = match self.format {
            UsageExportFormat::Xlsx => "CC-Switch-Usage",
            UsageExportFormat::Csv => "CC-Switch-Request-Logs",
        };
        format!("{prefix}-{range}.{}", self.format.extension())
    }
}

/// 导出完成后的返回值（前端用于提示记录数与路径）。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageExportResult {
    pub file_path: String,
    pub format: String,
    pub record_count: u64,
}

/// 导出入口：按格式写文件并返回结果。
pub fn export_usage_data(
    db: &Database,
    path: &Path,
    spec: &UsageExportSpec,
) -> Result<UsageExportResult, AppError> {
    let now = Local::now();
    // Fix the upper bound at export start so every sheet and query sees the same
    // window, including "all history" exports and CSV on an active database.
    let mut filters = spec.filters.clone();
    if filters.end_date.is_none() {
        filters.end_date = Some(now.timestamp());
    }
    let meta = ExportMeta {
        exported_at: now,
        // 所有工作表和分批读取的日志都用导出开始时的定价设置。
        include_long_context: db.get_codex_long_context_pricing()?,
        scope_all: spec.scope == UsageExportScope::All,
        filters: &filters,
    };
    // Validate before creating any file so an over-limit/erroring export never
    // truncates the destination the user picked.
    let log_count = db.count_request_logs_for_export(&filters)?;
    if spec.format == UsageExportFormat::Xlsx {
        ensure_xlsx_row_limit(log_count)?;
    }
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let mut temp = tempfile::NamedTempFile::new_in(parent).map_err(|e| AppError::io(path, e))?;
    let record_count = match spec.format {
        UsageExportFormat::Xlsx => {
            let writer = BufWriter::new(temp.as_file_mut());
            write_xlsx(writer, db, &meta, log_count)?
        }
        UsageExportFormat::Csv => {
            let mut writer = BufWriter::new(temp.as_file_mut());
            let count = write_csv(&mut writer, db, &meta)?;
            writer.flush().map_err(write_failure)?;
            count
        }
    };
    temp.as_file()
        .sync_all()
        .map_err(|error| AppError::io(path, error))?;
    temp.persist(path)
        .map_err(|error| AppError::io(path, error.error))?;
    Ok(UsageExportResult {
        file_path: path.to_string_lossy().into_owned(),
        format: spec.format.as_str().to_string(),
        record_count,
    })
}

fn ensure_xlsx_row_limit(log_count: u64) -> Result<(), AppError> {
    if log_count > MAX_XLSX_DATA_ROWS {
        return Err(AppError::Message(format!(
            "请求日志共 {log_count} 行，超过 Excel 单工作表上限（{MAX_XLSX_DATA_ROWS} 行）；请缩小时间范围，或改用 CSV 导出"
        )));
    }
    Ok(())
}

pub(crate) struct ExportMeta<'a> {
    include_long_context: bool,
    exported_at: DateTime<Local>,
    scope_all: bool,
    filters: &'a LogFilters,
}

/// 单元格的导出类型；CSV 与 XLSX 共用同一份行数据。
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum ExportCell {
    Empty,
    Text(String),
    Integer(u64),
    Decimal(f64),
    /// 倍率 / 速度等以两位小数展示的数值。
    Decimal2(f64),
    /// 0–1 的比例，Excel 里以百分比格式显示，CSV 里写小数。
    Percent(f64),
    Bool(bool),
    /// 本地时间（Unix 秒）：Excel 里是真正的日期单元格，CSV 里写带时区的 ISO 8601。
    DateTime(i64),
    Date(NaiveDate),
}

type ExportRow = Vec<ExportCell>;

// ─── 请求日志列 ──────────────────────────────────────────────

const REQUEST_LOG_HEADERS: &[&str] = &[
    "Timestamp",
    "Application",
    "Provider Name",
    "Provider ID",
    "Request ID",
    "Data Source",
    "Is Streaming",
    "Requested Model",
    "Actual Model",
    "Pricing Model",
    "Pricing Tier",
    "Reasoning Effort",
    "Cost Multiplier",
    "Input Tokens",
    "Input Token Semantics",
    "Fresh Input Tokens",
    "Output Tokens",
    "Cache Read Tokens",
    "Cache Write Tokens",
    "Cache Hit Rate",
    "Real Total Tokens",
    "Input Cost (USD)",
    "Output Cost (USD)",
    "Cache Read Cost (USD)",
    "Cache Write Cost (USD)",
    "Total Cost (USD)",
    "Latency (ms)",
    "Request Duration (ms)",
    "Time to First Token (ms)",
    "Output Speed (tokens/s)",
    "Performance Estimated",
    "HTTP Status Code",
    "Request Status",
    "Error Message",
];

const REQUEST_LOG_WIDTHS: &[f64] = &[
    24.0, 14.0, 22.0, 22.0, 26.0, 16.0, 12.0, 24.0, 26.0, 22.0, 18.0, 16.0, 14.0, 14.0, 20.0, 16.0,
    14.0, 16.0, 16.0, 14.0, 16.0, 14.0, 14.0, 16.0, 16.0, 14.0, 14.0, 16.0, 16.0, 18.0, 18.0, 16.0,
    14.0, 48.0,
];

// ─── CSV ─────────────────────────────────────────────────────

/// 写 CSV 到任意 writer：UTF-8 BOM + CRLF，文本字段防公式注入并正确转义。
pub(crate) fn write_csv<W: Write>(
    writer: &mut W,
    db: &Database,
    meta: &ExportMeta,
) -> Result<u64, AppError> {
    writer.write_all(b"\xEF\xBB\xBF").map_err(write_failure)?;
    let mut line = String::new();
    let headers: ExportRow = REQUEST_LOG_HEADERS
        .iter()
        .map(|header| ExportCell::Text((*header).to_string()))
        .collect();
    write_csv_row(&mut line, &headers);
    writer.write_all(line.as_bytes()).map_err(write_failure)?;

    let mut count = 0u64;
    db.visit_request_logs_for_export(meta.filters, meta.include_long_context, |log| {
        line.clear();
        write_csv_row(&mut line, &request_log_cells(&log));
        writer.write_all(line.as_bytes()).map_err(write_failure)?;
        count += 1;
        Ok(())
    })?;
    Ok(count)
}

fn write_failure(error: std::io::Error) -> AppError {
    AppError::Message(format!("写入导出文件失败: {error}"))
}

fn write_csv_row(out: &mut String, cells: &[ExportCell]) {
    for (index, cell) in cells.iter().enumerate() {
        if index > 0 {
            out.push(',');
        }
        match cell {
            ExportCell::Empty => {}
            ExportCell::Text(text) => out.push_str(&csv_text_field(text)),
            ExportCell::Integer(value) => out.push_str(&value.to_string()),
            ExportCell::Decimal(value) => out.push_str(&format_number(*value)),
            ExportCell::Decimal2(value) => out.push_str(&format_number(*value)),
            ExportCell::Percent(value) => out.push_str(&format!("{value:.6}")),
            ExportCell::Bool(value) => out.push_str(if *value { "true" } else { "false" }),
            ExportCell::DateTime(ts) => out.push_str(&format_local_timestamp(*ts)),
            ExportCell::Date(date) => out.push_str(&date.to_string()),
        }
    }
    out.push_str("\r\n");
}

/// CSV 文本单元格：先中和公式前缀，再按 RFC 4180 在需要时加引号。
fn csv_text_field(text: &str) -> String {
    let safe = neutralize_formula(text);
    if !safe.contains([',', '"', '\n', '\r']) {
        return safe;
    }
    let mut escaped = String::with_capacity(safe.len() + 2);
    escaped.push('"');
    for ch in safe.chars() {
        if ch == '"' {
            escaped.push('"');
        }
        escaped.push(ch);
    }
    escaped.push('"');
    escaped
}

/// 以 `= + - @`、Tab 或回车开头的文本在电子表格里可能被当公式执行。
fn neutralize_formula(text: &str) -> String {
    match text.chars().next() {
        Some('=' | '+' | '-' | '@' | '\t' | '\r') => format!("'{text}"),
        _ => text.to_string(),
    }
}

fn format_number(value: f64) -> String {
    if !value.is_finite() {
        return String::new();
    }
    if value == 0.0 {
        return "0".to_string();
    }
    let text = value.to_string();
    if !text.contains(['e', 'E']) {
        return text;
    }
    let mut fixed = format!("{value:.10}");
    while fixed.ends_with('0') {
        fixed.pop();
    }
    if fixed.ends_with('.') {
        fixed.pop();
    }
    if fixed.is_empty() || fixed == "-0" {
        "0".to_string()
    } else {
        fixed
    }
}

// ─── 行数据构造 ──────────────────────────────────────────────

fn optional_text(value: Option<&str>) -> ExportCell {
    match value {
        Some(text) if !text.is_empty() => ExportCell::Text(text.to_string()),
        _ => ExportCell::Empty,
    }
}

fn decimal_cell(raw: &str) -> ExportCell {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return ExportCell::Empty;
    }
    match trimmed.parse::<f64>() {
        Ok(value) if value.is_finite() => ExportCell::Decimal(value),
        _ => ExportCell::Text(raw.to_string()),
    }
}

/// 解析数值并标记为 Excel 两位小数展示（CSV 仍写原始数值）。
fn decimal2_cell(raw: &str) -> ExportCell {
    match decimal_cell(raw) {
        ExportCell::Decimal(value) => ExportCell::Decimal2(value),
        other => other,
    }
}

fn is_success_status(status_code: u16) -> bool {
    (200..300).contains(&status_code)
}

/// 会话日志导入的行（`data_source` 非空且不是 `proxy`）。
fn is_session_log(log: &RequestLogDetail) -> bool {
    log.data_source
        .as_deref()
        .is_some_and(|source| !source.is_empty() && source != "proxy")
}

fn input_token_semantics_label(log: &RequestLogDetail) -> &'static str {
    match log.input_token_semantics {
        INPUT_TOKEN_SEMANTICS_FRESH => "fresh",
        INPUT_TOKEN_SEMANTICS_TOTAL => "cache-inclusive",
        _ if is_cache_inclusive_app(&log.app_type) => "cache-inclusive (legacy)",
        _ => "fresh",
    }
}

/// 与前端 `omitsCacheWrites` 同口径：这些应用不单报缓存写入，0 表示「未上报」。
fn cache_write_unknown(app_type: &str) -> bool {
    matches!(app_type, "gemini" | "grokbuild")
}

/// 与前端 `format.ts` / 后端统计 SQL 同口径的单条请求输出速度。
fn output_speed(log: &RequestLogDetail) -> Option<f64> {
    if !is_success_status(log.status_code) {
        return None;
    }
    let output = u64::from(log.output_tokens);
    if is_session_log(log) {
        let latency = log.latency_ms;
        if output < SPEED_ESTIMATE_MIN_OUTPUT_TOKENS as u64
            || latency < SPEED_ESTIMATE_MIN_DURATION_MS as u64
            || u128::from(output) * 1000 > u128::from(SPEED_MAX_TPS as u64) * u128::from(latency)
        {
            return None;
        }
        // 和前端 `getEstimatedGenerationMs` 同口径：推得出首字的减掉首字，否则用整段耗时
        let generation_ms = log
            .first_token_ms
            .filter(|_| {
                log.data_source
                    .as_deref()
                    .is_some_and(|source| FIRST_TOKEN_DEDUCTIBLE_SOURCES.contains(&source))
            })
            .and_then(|first_token_ms| latency.checked_sub(first_token_ms))
            .filter(|ms| {
                *ms >= SPEED_MIN_GENERATION_MS as u64
                    && u128::from(output) * 1000
                        <= u128::from(SPEED_MAX_TPS as u64) * u128::from(*ms)
            });
        let tps = output as f64 / (generation_ms.unwrap_or(latency) as f64 / 1000.0);
        return (tps.is_finite() && tps > 0.0).then_some(tps);
    }

    let first_token_ms = log.first_token_ms?;
    if output < SPEED_MIN_OUTPUT_TOKENS as u64 {
        return None;
    }
    let generation_ms = i128::from(log.latency_ms) - i128::from(first_token_ms);
    if generation_ms < i128::from(SPEED_MIN_GENERATION_MS) {
        return None;
    }
    if i128::from(output) * 1000 > i128::from(SPEED_MAX_TPS) * generation_ms {
        return None;
    }
    let tps = output as f64 / (generation_ms as f64 / 1000.0);
    (tps.is_finite() && tps > 0.0).then_some(tps)
}

fn request_log_cells(log: &RequestLogDetail) -> ExportRow {
    let cacheable = u64::from(log.fresh_input_tokens)
        + u64::from(log.cache_creation_tokens)
        + u64::from(log.cache_read_tokens);
    let real_total = cacheable + u64::from(log.output_tokens);
    let cache_hit_rate = if cacheable > 0 {
        ExportCell::Percent(f64::from(log.cache_read_tokens) / cacheable as f64)
    } else {
        ExportCell::Empty
    };
    let data_source = log
        .data_source
        .as_deref()
        .filter(|source| !source.is_empty())
        .unwrap_or("proxy");

    vec![
        ExportCell::DateTime(log.created_at),
        ExportCell::Text(log.app_type.clone()),
        ExportCell::Text(
            log.provider_name
                .clone()
                .unwrap_or_else(|| log.provider_id.clone()),
        ),
        ExportCell::Text(log.provider_id.clone()),
        ExportCell::Text(log.request_id.clone()),
        ExportCell::Text(data_source.to_string()),
        ExportCell::Bool(log.is_streaming),
        optional_text(log.request_model.as_deref()),
        ExportCell::Text(log.model.clone()),
        optional_text(log.pricing_model.as_deref()),
        optional_text(log.pricing_tier.as_deref()),
        optional_text(log.reasoning_effort.as_deref()),
        decimal2_cell(&log.cost_multiplier),
        ExportCell::Integer(u64::from(log.input_tokens)),
        ExportCell::Text(input_token_semantics_label(log).to_string()),
        ExportCell::Integer(u64::from(log.fresh_input_tokens)),
        ExportCell::Integer(u64::from(log.output_tokens)),
        ExportCell::Integer(u64::from(log.cache_read_tokens)),
        if cache_write_unknown(&log.app_type) {
            ExportCell::Empty
        } else {
            ExportCell::Integer(u64::from(log.cache_creation_tokens))
        },
        cache_hit_rate,
        ExportCell::Integer(real_total),
        decimal_cell(&log.input_cost_usd),
        decimal_cell(&log.output_cost_usd),
        decimal_cell(&log.cache_read_cost_usd),
        decimal_cell(&log.cache_creation_cost_usd),
        decimal_cell(&log.total_cost_usd),
        if log.latency_ms > 0 {
            ExportCell::Integer(log.latency_ms)
        } else {
            ExportCell::Empty
        },
        log.duration_ms
            .map(ExportCell::Integer)
            .unwrap_or(ExportCell::Empty),
        log.first_token_ms
            .map(ExportCell::Integer)
            .unwrap_or(ExportCell::Empty),
        output_speed(log)
            .map(ExportCell::Decimal2)
            .unwrap_or(ExportCell::Empty),
        ExportCell::Bool(is_session_log(log)),
        ExportCell::Integer(u64::from(log.status_code)),
        ExportCell::Text(
            if is_success_status(log.status_code) {
                "Success"
            } else {
                "Failed"
            }
            .to_string(),
        ),
        redact_error_message(log.error_message.as_deref())
            .map(ExportCell::Text)
            .unwrap_or(ExportCell::Empty),
    ]
}

// ─── 错误信息脱敏 ────────────────────────────────────────────

static SECRET_PATTERNS: LazyLock<Vec<(Regex, &'static str)>> = LazyLock::new(|| {
    vec![
        (
            Regex::new(r"(?i)(bearer\s+)[A-Za-z0-9._~+/=-]{6,}").expect("valid bearer regex"),
            "${1}[REDACTED]",
        ),
        (
            Regex::new(r"(?i)\bsk-[A-Za-z0-9_-]{6,}\b").expect("valid sk regex"),
            "[REDACTED]",
        ),
        (
            Regex::new(r"\bAIza[0-9A-Za-z_-]{20,}\b").expect("valid gemini key regex"),
            "[REDACTED]",
        ),
        (
            Regex::new(
                r#"(?i)((?:proxy-)?authorization["']?\s*[:=]\s*["']?(?:(?:bearer|basic|token|digest|negotiate)\s+)?)[^\r\n"',;}]+"#,
            )
                .expect("valid authorization regex"),
            "${1}[REDACTED]",
        ),
        (
            Regex::new(
                r#"(?i)(["']?\b(?:api[_-]?key|access[_-]?token|refresh[_-]?token|x-api-key|client[_-]?secret|id[_-]?token|token|secret|password|key)\b["']?\s*[=:]\s*["']?)[^\s"',;&}]+"#,
            )
            .expect("valid credential regex"),
            "${1}[REDACTED]",
        ),
    ]
});

static URL_PATTERN: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"https?://[^\s"'<>]+"#).expect("valid url regex"));

/// 对错误信息做必要脱敏：去掉可能携带的 Bearer / sk- 密钥与常见凭据参数。
fn redact_error_message(message: Option<&str>) -> Option<String> {
    let message = message.filter(|text| !text.is_empty())?;
    let mut redacted = message.to_string();
    for (pattern, replacement) in SECRET_PATTERNS.iter() {
        redacted = pattern.replace_all(&redacted, *replacement).into_owned();
    }
    redacted = URL_PATTERN
        .replace_all(&redacted, |captures: &regex::Captures| {
            crate::redact_url_for_log(&captures[0])
        })
        .into_owned();
    Some(redacted)
}

// ─── 时间与数值格式化 ────────────────────────────────────────

fn local_datetime(ts: i64) -> Option<DateTime<Local>> {
    match Local.timestamp_opt(ts, 0) {
        chrono::LocalResult::Single(dt) => Some(dt),
        chrono::LocalResult::Ambiguous(earliest, _) => Some(earliest),
        chrono::LocalResult::None => None,
    }
}

/// 本地时间 ISO 8601（含时区偏移），如 `2026-12-01T14:21:05+08:00`。
pub(crate) fn format_local_timestamp(ts: i64) -> String {
    local_datetime(ts)
        .map(|dt| dt.format("%Y-%m-%dT%H:%M:%S%:z").to_string())
        .unwrap_or_else(|| ts.to_string())
}

/// Excel 的日期序列号：1899-12-30 起的天数，按本地时间算（Excel 没有时区概念）。
fn excel_serial(local: NaiveDateTime) -> f64 {
    let epoch = NaiveDate::from_ymd_opt(1899, 12, 30)
        .unwrap_or_default()
        .and_time(NaiveTime::MIN);
    local.signed_duration_since(epoch).num_seconds() as f64 / 86_400.0
}

fn format_file_date(ts: i64) -> Option<String> {
    local_datetime(ts).map(|dt| dt.format("%Y%m%d").to_string())
}

fn utc_offset_label(dt: DateTime<Local>) -> String {
    let seconds = dt.offset().local_minus_utc();
    let sign = if seconds < 0 { '-' } else { '+' };
    let abs = seconds.abs();
    format!("UTC{sign}{:02}:{:02}", abs / 3600, (abs % 3600) / 60)
}

// ─── XLSX ────────────────────────────────────────────────────

struct SheetTable {
    headers: &'static [&'static str],
    widths: &'static [f64],
    rows: Vec<ExportRow>,
}

const SHEET_NAMES: [&str; 6] = [
    "Overview",
    "Request Logs",
    "Provider Statistics",
    "Model Statistics",
    "Daily Statistics",
    "Export Information",
];

/// 写原生 XLSX 到任意可 seek writer。
pub(crate) fn write_xlsx<W: Write + Seek>(
    writer: W,
    db: &Database,
    meta: &ExportMeta,
    log_count: u64,
) -> Result<u64, AppError> {
    ensure_xlsx_row_limit(log_count)?;

    let filters = meta.filters;
    let filter = UsageFilter::new(
        filters.app_type.as_deref(),
        filters.provider_name.as_deref(),
        filters.model.as_deref(),
    );
    let start = filters.start_date;
    let end = filters.end_date;
    let summary = db.usage_summary_with_pricing(start, end, &filter, meta.include_long_context)?;
    let providers =
        db.provider_stats_with_pricing(start, end, &filter, meta.include_long_context)?;
    let models = db.model_stats_with_pricing(start, end, &filter, meta.include_long_context)?;
    let daily = collect_daily_stats(db, meta, &filter)?;

    let options = SimpleFileOptions::default()
        .compression_method(CompressionMethod::Deflated)
        .last_modified_time(zip::DateTime::default());
    let mut zip = ZipWriter::new(writer);
    write_static_entry(
        &mut zip,
        "[Content_Types].xml",
        &content_types_xml(SHEET_NAMES.len()),
        options,
    )?;
    write_static_entry(&mut zip, "_rels/.rels", ROOT_RELS_XML, options)?;
    write_static_entry(
        &mut zip,
        "xl/workbook.xml",
        &workbook_xml(&SHEET_NAMES),
        options,
    )?;
    write_static_entry(
        &mut zip,
        "xl/_rels/workbook.xml.rels",
        &workbook_rels_xml(SHEET_NAMES.len()),
        options,
    )?;
    write_static_entry(&mut zip, "xl/styles.xml", STYLES_XML, options)?;

    write_table_sheet(&mut zip, 1, &overview_table(&summary), options)?;
    let actual_log_count = write_request_logs_sheet(&mut zip, 2, db, meta, options)?;
    write_table_sheet(&mut zip, 3, &provider_table(&providers), options)?;
    write_table_sheet(&mut zip, 4, &model_table(&models), options)?;
    write_table_sheet(&mut zip, 5, &daily_table(&daily), options)?;
    write_table_sheet(
        &mut zip,
        6,
        &export_info_table(meta, actual_log_count),
        options,
    )?;
    let mut finished = zip
        .finish()
        .map_err(|error| AppError::Message(format!("写入导出文件失败: {error}")))?;
    finished.flush().map_err(write_failure)?;
    Ok(actual_log_count)
}

fn write_static_entry<W: Write + Seek>(
    zip: &mut ZipWriter<W>,
    name: &str,
    body: &str,
    options: SimpleFileOptions,
) -> Result<(), AppError> {
    zip.start_file(name, options)
        .map_err(|error| AppError::Message(format!("写入导出文件失败: {error}")))?;
    zip.write_all(body.as_bytes()).map_err(write_failure)
}

fn write_table_sheet<W: Write + Seek>(
    zip: &mut ZipWriter<W>,
    sheet_number: usize,
    table: &SheetTable,
    options: SimpleFileOptions,
) -> Result<(), AppError> {
    let entry = format!("xl/worksheets/sheet{sheet_number}.xml");
    zip.start_file(entry, options)
        .map_err(|error| AppError::Message(format!("写入导出文件失败: {error}")))?;
    let row_count = table.rows.len() as u64 + 1;
    zip.write_all(worksheet_prefix(table.headers.len(), table.widths, Some(row_count)).as_bytes())
        .map_err(write_failure)?;
    let headers: ExportRow = table
        .headers
        .iter()
        .map(|header| ExportCell::Text((*header).to_string()))
        .collect();
    write_row_xml(zip, 1, &headers, true).map_err(write_failure)?;
    for (index, row) in table.rows.iter().enumerate() {
        write_row_xml(zip, index as u64 + 2, row, false).map_err(write_failure)?;
    }
    let tail = format!(
        "</sheetData><autoFilter ref=\"A1:{}{}\"/></worksheet>",
        col_letter(table.headers.len()),
        row_count
    );
    zip.write_all(tail.as_bytes()).map_err(write_failure)
}

fn write_request_logs_sheet<W: Write + Seek>(
    zip: &mut ZipWriter<W>,
    sheet_number: usize,
    db: &Database,
    meta: &ExportMeta,
    options: SimpleFileOptions,
) -> Result<u64, AppError> {
    let entry = format!("xl/worksheets/sheet{sheet_number}.xml");
    zip.start_file(entry, options)
        .map_err(|error| AppError::Message(format!("写入导出文件失败: {error}")))?;
    // Streaming sheets omit the optional <dimension> so it cannot disagree with
    // rows written while the database changes concurrently.
    zip.write_all(worksheet_prefix(REQUEST_LOG_HEADERS.len(), REQUEST_LOG_WIDTHS, None).as_bytes())
        .map_err(write_failure)?;
    let headers: ExportRow = REQUEST_LOG_HEADERS
        .iter()
        .map(|header| ExportCell::Text((*header).to_string()))
        .collect();
    write_row_xml(zip, 1, &headers, true).map_err(write_failure)?;

    let mut actual = 0u64;
    db.visit_request_logs_for_export(meta.filters, meta.include_long_context, |log| {
        let next = actual + 1;
        ensure_xlsx_row_limit(next)?;
        actual = next;
        write_row_xml(&mut *zip, actual + 1, &request_log_cells(&log), false).map_err(write_failure)
    })?;
    let tail = format!(
        "</sheetData><autoFilter ref=\"A1:{}{}\"/></worksheet>",
        col_letter(REQUEST_LOG_HEADERS.len()),
        actual + 1
    );
    zip.write_all(tail.as_bytes()).map_err(write_failure)?;
    Ok(actual)
}

fn worksheet_prefix(col_count: usize, widths: &[f64], row_count: Option<u64>) -> String {
    let mut xml = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<worksheet xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\">",
    );
    if let Some(row_count) = row_count {
        xml.push_str(&format!(
            "<dimension ref=\"A1:{}{}\"/>",
            col_letter(col_count),
            row_count.max(1)
        ));
    }
    xml.push_str(
        "<sheetViews><sheetView workbookViewId=\"0\"><pane ySplit=\"1\" topLeftCell=\"A2\" activePane=\"bottomLeft\" state=\"frozen\"/></sheetView></sheetViews>",
    );
    xml.push_str("<cols>");
    for (index, width) in widths.iter().enumerate() {
        xml.push_str(&format!(
            "<col min=\"{0}\" max=\"{0}\" width=\"{width}\" customWidth=\"1\"/>",
            index + 1
        ));
    }
    xml.push_str("</cols><sheetData>");
    xml
}

fn write_row_xml<W: Write>(
    writer: &mut W,
    row_number: u64,
    cells: &[ExportCell],
    header: bool,
) -> std::io::Result<()> {
    write!(writer, "<row r=\"{row_number}\">")?;
    for (index, cell) in cells.iter().enumerate() {
        let reference = format!("{}{}", col_letter(index + 1), row_number);
        match cell {
            ExportCell::Empty => {
                write!(writer, "<c r=\"{reference}\"/>")?;
            }
            ExportCell::Text(text) => {
                let style = if header { " s=\"1\"" } else { "" };
                write!(
                    writer,
                    "<c r=\"{reference}\" t=\"inlineStr\"{style}><is><t xml:space=\"preserve\">{}</t></is></c>",
                    escape_xml_text(text)
                )?;
            }
            ExportCell::Integer(value) => {
                let style = if header { " s=\"1\"" } else { " s=\"2\"" };
                write!(writer, "<c r=\"{reference}\"{style}><v>{value}</v></c>")?;
            }
            ExportCell::Decimal(value) => {
                let style = if header { " s=\"1\"" } else { " s=\"3\"" };
                write!(
                    writer,
                    "<c r=\"{reference}\"{style}><v>{}</v></c>",
                    format_number(*value)
                )?;
            }
            ExportCell::Decimal2(value) => {
                let style = if header { " s=\"1\"" } else { " s=\"5\"" };
                write!(
                    writer,
                    "<c r=\"{reference}\"{style}><v>{}</v></c>",
                    format_number(*value)
                )?;
            }
            ExportCell::Percent(value) => {
                let style = if header { " s=\"1\"" } else { " s=\"4\"" };
                write!(
                    writer,
                    "<c r=\"{reference}\"{style}><v>{}</v></c>",
                    format_number(*value)
                )?;
            }
            ExportCell::DateTime(ts) => match local_datetime(*ts) {
                Some(local) => write!(
                    writer,
                    "<c r=\"{reference}\" s=\"6\"><v>{}</v></c>",
                    excel_serial(local.naive_local())
                )?,
                None => write!(writer, "<c r=\"{reference}\"><v>{ts}</v></c>")?,
            },
            ExportCell::Date(date) => {
                write!(
                    writer,
                    "<c r=\"{reference}\" s=\"7\"><v>{}</v></c>",
                    excel_serial(date.and_time(NaiveTime::MIN))
                )?;
            }
            ExportCell::Bool(value) => {
                write!(
                    writer,
                    "<c r=\"{reference}\" t=\"b\"><v>{}</v></c>",
                    if *value { 1 } else { 0 }
                )?;
            }
        }
    }
    writer.write_all(b"</row>")
}

fn col_letter(index: usize) -> String {
    let mut index = index.max(1);
    let mut letters = Vec::new();
    while index > 0 {
        let remainder = (index - 1) % 26;
        letters.push((b'A' + remainder as u8) as char);
        index = (index - 1) / 26;
    }
    letters.into_iter().rev().collect()
}

/// 去掉 XML 1.0 不允许的控制字符并转义；单元格文本上限 32767 字符。
fn escape_xml_text(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for ch in text.chars().take(32_767) {
        match ch {
            '&' => escaped.push_str("&amp;"),
            '<' => escaped.push_str("&lt;"),
            '>' => escaped.push_str("&gt;"),
            '"' => escaped.push_str("&quot;"),
            '\'' => escaped.push_str("&apos;"),
            '\t' | '\n' | '\r' => escaped.push(ch),
            c if (c as u32) < 0x20 => {}
            c => escaped.push(c),
        }
    }
    escaped
}

fn content_types_xml(sheet_count: usize) -> String {
    let mut xml = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<Types xmlns=\"http://schemas.openxmlformats.org/package/2006/content-types\"><Default Extension=\"rels\" ContentType=\"application/vnd.openxmlformats-package.relationships+xml\"/><Default Extension=\"xml\" ContentType=\"application/xml\"/><Override PartName=\"/xl/workbook.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml\"/><Override PartName=\"/xl/styles.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.spreadsheetml.styles+xml\"/>",
    );
    for index in 1..=sheet_count {
        xml.push_str(&format!(
            "<Override PartName=\"/xl/worksheets/sheet{index}.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml\"/>"
        ));
    }
    xml.push_str("</Types>");
    xml
}

fn workbook_xml(sheet_names: &[&str]) -> String {
    let mut xml = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<workbook xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\" xmlns:r=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships\"><sheets>",
    );
    for (index, name) in sheet_names.iter().enumerate() {
        xml.push_str(&format!(
            "<sheet name=\"{}\" sheetId=\"{}\" r:id=\"rId{}\"/>",
            escape_xml_text(name),
            index + 1,
            index + 1
        ));
    }
    xml.push_str("</sheets></workbook>");
    xml
}

fn workbook_rels_xml(sheet_count: usize) -> String {
    let mut xml = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\">",
    );
    for index in 1..=sheet_count {
        xml.push_str(&format!(
            "<Relationship Id=\"rId{index}\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet\" Target=\"worksheets/sheet{index}.xml\"/>"
        ));
    }
    xml.push_str(&format!(
        "<Relationship Id=\"rId{}\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles\" Target=\"styles.xml\"/>",
        sheet_count + 1
    ));
    xml.push_str("</Relationships>");
    xml
}

const ROOT_RELS_XML: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\"><Relationship Id=\"rId1\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument\" Target=\"xl/workbook.xml\"/></Relationships>";

const STYLES_XML: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<styleSheet xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\"><numFmts count=\"3\"><numFmt numFmtId=\"164\" formatCode=\"0.000000\"/><numFmt numFmtId=\"165\" formatCode=\"yyyy-mm-dd hh:mm:ss\"/><numFmt numFmtId=\"166\" formatCode=\"yyyy-mm-dd\"/></numFmts><fonts count=\"2\"><font><sz val=\"11\"/><name val=\"Calibri\"/></font><font><b/><sz val=\"11\"/><name val=\"Calibri\"/></font></fonts><fills count=\"3\"><fill><patternFill patternType=\"none\"/></fill><fill><patternFill patternType=\"gray125\"/></fill><fill><patternFill patternType=\"solid\"><fgColor rgb=\"FFE8E8E8\"/><bgColor indexed=\"64\"/></patternFill></fill></fills><borders count=\"1\"><border><left/><right/><top/><bottom/><diagonal/></border></borders><cellStyleXfs count=\"1\"><xf numFmtId=\"0\" fontId=\"0\" fillId=\"0\" borderId=\"0\"/></cellStyleXfs><cellXfs count=\"8\"><xf numFmtId=\"0\" fontId=\"0\" fillId=\"0\" borderId=\"0\" xfId=\"0\"/><xf numFmtId=\"0\" fontId=\"1\" fillId=\"2\" borderId=\"0\" xfId=\"0\" applyFont=\"1\" applyFill=\"1\"/><xf numFmtId=\"3\" fontId=\"0\" fillId=\"0\" borderId=\"0\" xfId=\"0\" applyNumberFormat=\"1\"/><xf numFmtId=\"164\" fontId=\"0\" fillId=\"0\" borderId=\"0\" xfId=\"0\" applyNumberFormat=\"1\"/><xf numFmtId=\"10\" fontId=\"0\" fillId=\"0\" borderId=\"0\" xfId=\"0\" applyNumberFormat=\"1\"/><xf numFmtId=\"2\" fontId=\"0\" fillId=\"0\" borderId=\"0\" xfId=\"0\" applyNumberFormat=\"1\"/><xf numFmtId=\"165\" fontId=\"0\" fillId=\"0\" borderId=\"0\" xfId=\"0\" applyNumberFormat=\"1\"/><xf numFmtId=\"166\" fontId=\"0\" fillId=\"0\" borderId=\"0\" xfId=\"0\" applyNumberFormat=\"1\"/></cellXfs><cellStyles count=\"1\"><cellStyle name=\"Normal\" xfId=\"0\" builtinId=\"0\"/></cellStyles></styleSheet>";

// ─── 各工作表 ────────────────────────────────────────────────

fn overview_table(summary: &UsageSummary) -> SheetTable {
    let cacheable = summary.total_input_tokens
        + summary.total_cache_creation_tokens
        + summary.total_cache_read_tokens;
    let success_rate = if summary.total_requests > 0 {
        ExportCell::Percent(f64::from(summary.success_rate) / 100.0)
    } else {
        ExportCell::Empty
    };
    let cache_hit_rate = if cacheable > 0 {
        ExportCell::Percent(summary.cache_hit_rate)
    } else {
        ExportCell::Empty
    };
    SheetTable {
        headers: &["Metric", "Value", "Unit"],
        widths: &[34.0, 18.0, 14.0],
        rows: vec![
            vec![
                ExportCell::Text("Total Requests".into()),
                ExportCell::Integer(summary.total_requests),
                ExportCell::Text("requests".into()),
            ],
            vec![
                ExportCell::Text("Input Tokens (Fresh)".into()),
                ExportCell::Integer(summary.total_input_tokens),
                ExportCell::Text("tokens".into()),
            ],
            vec![
                ExportCell::Text("Output Tokens".into()),
                ExportCell::Integer(summary.total_output_tokens),
                ExportCell::Text("tokens".into()),
            ],
            vec![
                ExportCell::Text("Cache Write Tokens".into()),
                ExportCell::Integer(summary.total_cache_creation_tokens),
                ExportCell::Text("tokens".into()),
            ],
            vec![
                ExportCell::Text("Cache Read Tokens".into()),
                ExportCell::Integer(summary.total_cache_read_tokens),
                ExportCell::Text("tokens".into()),
            ],
            vec![
                ExportCell::Text("Real Total Tokens".into()),
                ExportCell::Integer(summary.real_total_tokens),
                ExportCell::Text("tokens".into()),
            ],
            vec![
                ExportCell::Text("Total Cost".into()),
                decimal_cell(&summary.total_cost),
                ExportCell::Text("USD".into()),
            ],
            vec![
                ExportCell::Text("Success Rate".into()),
                success_rate,
                ExportCell::Text("percent".into()),
            ],
            vec![
                ExportCell::Text("Cache Hit Rate".into()),
                cache_hit_rate,
                ExportCell::Text("percent".into()),
            ],
        ],
    }
}

fn aggregate_speed(output_tokens: u64, duration_ms: u64) -> ExportCell {
    if output_tokens == 0 || duration_ms == 0 {
        return ExportCell::Empty;
    }
    ExportCell::Decimal2(output_tokens as f64 / (duration_ms as f64 / 1000.0))
}

fn rate_cell(numerator: u64, denominator: u64) -> ExportCell {
    if denominator == 0 {
        ExportCell::Empty
    } else {
        ExportCell::Percent(numerator as f64 / denominator as f64)
    }
}

fn provider_table(stats: &[ProviderStats]) -> SheetTable {
    let rows = stats
        .iter()
        .map(|stat| {
            let total_cost = stat.total_cost.parse::<f64>().unwrap_or(0.0);
            let avg_cost = if stat.request_count > 0 {
                ExportCell::Decimal(total_cost / stat.request_count as f64)
            } else {
                ExportCell::Empty
            };
            let success_rate = if stat.request_count > 0 {
                ExportCell::Percent(f64::from(stat.success_rate) / 100.0)
            } else {
                ExportCell::Empty
            };
            vec![
                ExportCell::Text(stat.provider_name.clone()),
                ExportCell::Text(stat.provider_id.clone()),
                ExportCell::Text(stat.app_type.clone()),
                ExportCell::Integer(stat.request_count),
                ExportCell::Integer(stat.total_tokens),
                ExportCell::Integer(stat.cache_read_tokens),
                ExportCell::Integer(stat.cacheable_input_tokens),
                decimal_cell(&stat.total_cost),
                avg_cost,
                success_rate,
                rate_cell(stat.cache_read_tokens, stat.cacheable_input_tokens),
                if stat.request_count > 0 && stat.avg_latency_ms > 0 {
                    ExportCell::Integer(stat.avg_latency_ms)
                } else {
                    ExportCell::Empty
                },
                aggregate_speed(stat.speed_output_tokens, stat.speed_generation_ms),
                aggregate_speed(stat.est_speed_output_tokens, stat.est_speed_duration_ms),
                stat.first_token_median_ms
                    .map(ExportCell::Integer)
                    .unwrap_or(ExportCell::Empty),
                stat.est_first_token_median_ms
                    .map(ExportCell::Integer)
                    .unwrap_or(ExportCell::Empty),
            ]
        })
        .collect();
    SheetTable {
        headers: &[
            "Provider Name",
            "Provider ID",
            "Application",
            "Request Count",
            "Real Total Tokens",
            "Cache Read Tokens",
            "Cacheable Input Tokens",
            "Total Cost (USD)",
            "Avg Cost per Request (USD)",
            "Success Rate",
            "Cache Hit Rate",
            "Avg Latency (ms)",
            "Output Speed (tokens/s)",
            "Estimated Output Speed (tokens/s)",
            "First Token Median (ms)",
            "Estimated First Token Median (ms)",
        ],
        widths: &[
            24.0, 24.0, 14.0, 14.0, 18.0, 16.0, 20.0, 16.0, 22.0, 14.0, 14.0, 16.0, 20.0, 26.0,
            20.0, 28.0,
        ],
        rows,
    }
}

fn model_table(stats: &[ModelStats]) -> SheetTable {
    let rows = stats
        .iter()
        .map(|stat| {
            let success_rate = if stat.request_count > 0 {
                ExportCell::Percent(f64::from(stat.success_rate) / 100.0)
            } else {
                ExportCell::Empty
            };
            vec![
                ExportCell::Text(stat.model.clone()),
                ExportCell::Integer(stat.request_count),
                ExportCell::Integer(stat.total_tokens),
                ExportCell::Integer(stat.cache_read_tokens),
                ExportCell::Integer(stat.cacheable_input_tokens),
                decimal_cell(&stat.total_cost),
                decimal_cell(&stat.avg_cost_per_request),
                success_rate,
                rate_cell(stat.cache_read_tokens, stat.cacheable_input_tokens),
                aggregate_speed(stat.speed_output_tokens, stat.speed_generation_ms),
                aggregate_speed(stat.est_speed_output_tokens, stat.est_speed_duration_ms),
                stat.first_token_median_ms
                    .map(ExportCell::Integer)
                    .unwrap_or(ExportCell::Empty),
                stat.est_first_token_median_ms
                    .map(ExportCell::Integer)
                    .unwrap_or(ExportCell::Empty),
            ]
        })
        .collect();
    SheetTable {
        headers: &[
            "Model",
            "Request Count",
            "Real Total Tokens",
            "Cache Read Tokens",
            "Cacheable Input Tokens",
            "Total Cost (USD)",
            "Avg Cost per Request (USD)",
            "Success Rate",
            "Cache Hit Rate",
            "Output Speed (tokens/s)",
            "Estimated Output Speed (tokens/s)",
            "First Token Median (ms)",
            "Estimated First Token Median (ms)",
        ],
        widths: &[
            28.0, 14.0, 18.0, 16.0, 20.0, 16.0, 22.0, 14.0, 14.0, 20.0, 26.0, 20.0, 28.0,
        ],
        rows,
    }
}

fn daily_table(stats: &[DailyStats]) -> SheetTable {
    let rows = stats
        .iter()
        .map(|stat| {
            let real_total = stat.total_input_tokens
                + stat.total_output_tokens
                + stat.total_cache_creation_tokens
                + stat.total_cache_read_tokens;
            vec![
                DateTime::parse_from_rfc3339(&stat.date)
                    .map(|day| ExportCell::Date(day.date_naive()))
                    .unwrap_or_else(|_| ExportCell::Text(stat.date.clone())),
                ExportCell::Integer(stat.request_count),
                ExportCell::Integer(stat.total_input_tokens),
                ExportCell::Integer(stat.total_output_tokens),
                ExportCell::Integer(stat.total_cache_read_tokens),
                ExportCell::Integer(stat.total_cache_creation_tokens),
                ExportCell::Integer(real_total),
                decimal_cell(&stat.total_cost),
            ]
        })
        .collect();
    SheetTable {
        headers: &[
            "Date",
            "Request Count",
            "Input Tokens (Fresh)",
            "Output Tokens",
            "Cache Read Tokens",
            "Cache Write Tokens",
            "Real Total Tokens",
            "Total Cost (USD)",
        ],
        widths: &[14.0, 14.0, 18.0, 16.0, 16.0, 16.0, 18.0, 16.0],
        rows,
    }
}

fn export_info_table(meta: &ExportMeta<'_>, log_count: u64) -> SheetTable {
    let filters = meta.filters;
    let local_value = |value: Option<&str>| {
        value
            .filter(|text| !text.is_empty())
            .unwrap_or("All")
            .to_string()
    };
    let range_start = filters
        .start_date
        .map(format_local_timestamp)
        .unwrap_or_else(|| "All available history".to_string());
    let range_end = filters
        .end_date
        .map(format_local_timestamp)
        .unwrap_or_else(|| format_local_timestamp(meta.exported_at.timestamp()));
    let scope = if meta.scope_all {
        "All available historical records (current filters ignored)"
    } else {
        "Records matching the current filters"
    };
    let info_rows: Vec<(&str, String)> = vec![
        ("Application", "CC Switch".to_string()),
        ("Version", env!("CARGO_PKG_VERSION").to_string()),
        (
            "Export Time",
            format_local_timestamp(meta.exported_at.timestamp()),
        ),
        ("Timezone", utc_offset_label(meta.exported_at)),
        (
            "Date Cells",
            "Timestamp and Date cells hold local time in the timezone above; Date groups by local calendar day".to_string(),
        ),
        ("Export Scope", scope.to_string()),
        ("Range Start", range_start),
        ("Range End", range_end),
        (
            "Application Filter",
            local_value(filters.app_type.as_deref()),
        ),
        (
            "Provider Filter",
            local_value(filters.provider_name.as_deref()),
        ),
        ("Model Filter", local_value(filters.model.as_deref())),
        (
            "Status Code Filter",
            filters
                .status_code
                .map(|code| code.to_string())
                .unwrap_or_else(|| "All".to_string()),
        ),
        (
            "Status Code Notes",
            "Status Code Filter applies only to Request Logs; Overview, Provider, Model and Daily statistics follow the usage page and ignore it".to_string(),
        ),
        ("Currency", "USD".to_string()),
        (
            "Time Units",
            "Milliseconds (ms); output speed in tokens per second (tokens/s)".to_string(),
        ),
        (
            "Cost Source",
            "Stored per-request cost values (CC Switch estimate, not provider billing)".to_string(),
        ),
        (
            "Token Semantics",
            "Input Tokens is the raw recorded value; Fresh Input Tokens is cache-normalized. Real Total Tokens = Fresh Input + Output + Cache Write + Cache Read".to_string(),
        ),
        (
            "Rate Semantics",
            "Success Rate and Cache Hit Rate are stored as fractions (0-1); Excel formats them as percentages".to_string(),
        ),
        (
            "Performance Notes",
            "Rows with Performance Estimated = true have timing derived from session log timestamps; as on the usage page, their speed excludes the first-token wait when it is known (Claude Code and Codex); exact and estimated speeds stay separate in statistics".to_string(),
        ),
        (
            "Cache Write Notes",
            "Cache Write Tokens is blank for apps that do not report cache writes (gemini, grokbuild); cache-write coverage is partial for pi, omp, stepcode, mcode, kimi, workbuddy and codebuddy".to_string(),
        ),
        (
            "Application Notes",
            "Application uses CC Switch app type identifiers such as claude, claude-desktop, codex, or gemini".to_string(),
        ),
        (
            "Pricing Tier Notes",
            "Pricing Tier lists Codex surcharges (fast, ultrafast_x3, ultrafast_x6, long_context) and DeepSeek time-of-day pricing (peak, off_peak) when recorded or derivable from the row".to_string(),
        ),
        (
            "Coverage Notes",
            "Request Logs contains individual stored request records. Historical records already pruned into daily rollups appear in Overview, Provider, Model and Daily statistics but cannot appear in Request Logs".to_string(),
        ),
        (
            "Sensitive Data",
            "API keys, prompts and request bodies are never exported; Error Message holds the error text returned by the provider with credentials removed".to_string(),
        ),
    ];
    let mut rows: Vec<ExportRow> = info_rows
        .into_iter()
        .map(|(item, value)| vec![ExportCell::Text(item.to_string()), ExportCell::Text(value)])
        .collect();
    rows.push(vec![
        ExportCell::Text("Exported Request Records".to_string()),
        ExportCell::Integer(log_count),
    ]);
    SheetTable {
        headers: &["Item", "Value"],
        widths: &[30.0, 110.0],
        rows,
    }
}

fn collect_daily_stats(
    db: &Database,
    meta: &ExportMeta,
    filter: &UsageFilter<'_>,
) -> Result<Vec<DailyStats>, AppError> {
    let filters = meta.filters;
    let end_ts = filters
        .end_date
        .unwrap_or_else(|| meta.exported_at.timestamp());
    let start_ts = match filters.start_date {
        Some(start) => Some(start),
        None => earliest_data_day_start(db, filters)?,
    };
    let Some(start_ts) = start_ts else {
        return Ok(Vec::new());
    };
    db.get_calendar_day_stats(start_ts, end_ts, filter, meta.include_long_context)
}

fn earliest_data_day_start(db: &Database, filters: &LogFilters) -> Result<Option<i64>, AppError> {
    let Some(date) = db.get_first_usage_date(
        filters.app_type.as_deref(),
        filters.provider_name.as_deref(),
        filters.model.as_deref(),
    )?
    else {
        return Ok(None);
    };
    let day = NaiveDate::parse_from_str(&date, "%Y-%m-%d")
        .map_err(|error| AppError::Database(format!("解析最早用量日期失败: {error}")))?;
    let midnight = day
        .and_hms_opt(0, 0, 0)
        .ok_or_else(|| AppError::Message("无效的用量日期".to_string()))?;
    Ok(match Local.from_local_datetime(&midnight) {
        chrono::LocalResult::Single(dt) => Some(dt.timestamp()),
        chrono::LocalResult::Ambiguous(earliest, _) => Some(earliest.timestamp()),
        chrono::LocalResult::None => None,
    })
}

#[cfg(test)]
mod tests;
