//! 使用统计服务
//!
//! 提供使用量数据的聚合查询功能

use crate::database::{lock_conn, Database};
use crate::error::AppError;
use crate::proxy::usage::calculator::ModelPricing;
use crate::proxy::usage::codex_pricing::{self, SpeedTier};
use crate::proxy::usage::peak_pricing::{self, PeakTier};
use crate::services::sql_helpers::{
    fresh_input_sql, real_total_tokens_sql, INPUT_TOKEN_SEMANTICS_FRESH,
    INPUT_TOKEN_SEMANTICS_LEGACY, INPUT_TOKEN_SEMANTICS_TOTAL,
};
use chrono::{Local, NaiveDate, TimeZone, Timelike};
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use std::cell::OnceCell;
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::str::FromStr;
use std::sync::LazyLock;

/// 使用量汇总
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageSummary {
    pub total_requests: u64,
    pub total_cost: String,
    pub total_input_tokens: u64,
    pub total_output_tokens: u64,
    pub total_cache_creation_tokens: u64,
    pub total_cache_read_tokens: u64,
    pub success_rate: f32,
    /// input + output + cache_creation + cache_read — the total tokens
    /// actually processed by the model (including cache hits). Used as the
    /// headline "real consumption" number in the usage hero.
    pub real_total_tokens: u64,
    /// cache_read / (input + cache_creation + cache_read). Range 0.0–1.0.
    /// Reported as a fraction; multiply by 100 in UI for percentage display.
    pub cache_hit_rate: f64,
}

/// Per-app-type usage summary used by the dashboard breakdown rail.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageSummaryByApp {
    pub app_type: String,
    pub summary: UsageSummary,
}

/// Helper: compute (real_total, hit_rate) from the four token counters.
/// All inputs must already be cache-normalized (i.e. input excludes cache).
fn derive_real_total_and_hit_rate(
    fresh_input: u64,
    output: u64,
    cache_creation: u64,
    cache_read: u64,
) -> (u64, f64) {
    let real_total = fresh_input + output + cache_creation + cache_read;
    let cacheable_input = fresh_input + cache_creation + cache_read;
    let hit_rate = if cacheable_input > 0 {
        cache_read as f64 / cacheable_input as f64
    } else {
        0.0
    };
    (real_total, hit_rate)
}

/// 汇总查询的一行（请求数、花费、四类 Token、成功数）转成 [`UsageSummary`]。
/// 列顺序须与 `get_usage_summary` / `get_session_usage_summary` 的 SELECT 一致。
fn usage_summary_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<UsageSummary> {
    let total_requests: i64 = row.get(0)?;
    let total_cost: f64 = row.get(1)?;
    let total_input_tokens: i64 = row.get(2)?;
    let total_output_tokens: i64 = row.get(3)?;
    let total_cache_creation_tokens: i64 = row.get(4)?;
    let total_cache_read_tokens: i64 = row.get(5)?;
    let success_count: i64 = row.get(6)?;

    let success_rate = if total_requests > 0 {
        (success_count as f32 / total_requests as f32) * 100.0
    } else {
        0.0
    };

    let (real_total_tokens, cache_hit_rate) = derive_real_total_and_hit_rate(
        total_input_tokens as u64,
        total_output_tokens as u64,
        total_cache_creation_tokens as u64,
        total_cache_read_tokens as u64,
    );

    Ok(UsageSummary {
        total_requests: total_requests as u64,
        total_cost: format!("{total_cost:.6}"),
        total_input_tokens: total_input_tokens as u64,
        total_output_tokens: total_output_tokens as u64,
        total_cache_creation_tokens: total_cache_creation_tokens as u64,
        total_cache_read_tokens: total_cache_read_tokens as u64,
        success_rate,
        real_total_tokens,
        cache_hit_rate,
    })
}

/// 每日统计
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DailyStats {
    pub date: String,
    pub request_count: u64,
    pub total_cost: String,
    pub total_tokens: u64,
    pub total_input_tokens: u64,
    pub total_output_tokens: u64,
    pub total_cache_creation_tokens: u64,
    pub total_cache_read_tokens: u64,
    /// Usage by display app type; omitted for empty buckets.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub runtime_stats: Vec<TrendRuntimeStats>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub model_stats: Vec<TrendModelStats>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TrendRuntimeStats {
    pub app_type: String,
    pub request_count: u64,
    pub total_cost: String,
    pub total_input_tokens: u64,
    pub total_output_tokens: u64,
    pub total_cache_creation_tokens: u64,
    pub total_cache_read_tokens: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TrendModelStats {
    pub model: String,
    pub request_count: u64,
    pub total_cost: f64,
    pub total_tokens: u64,
}

#[derive(Default)]
struct TrendTotals {
    request_count: u64,
    cost: f64,
    input: u64,
    output: u64,
    cache_creation: u64,
    cache_read: u64,
}

impl TrendTotals {
    fn add(&mut self, other: &Self) {
        self.request_count += other.request_count;
        self.cost += other.cost;
        self.input += other.input;
        self.output += other.output;
        self.cache_creation += other.cache_creation;
        self.cache_read += other.cache_read;
    }
}

/// Trend queries return one aggregate per (bucket, display app type, optional model).
fn trend_row<K: rusqlite::types::FromSql>(
    row: &rusqlite::Row<'_>,
) -> rusqlite::Result<TrendRow<K>> {
    Ok((
        row.get(0)?,
        row.get(1)?,
        row.get(8)?,
        TrendTotals {
            request_count: row.get::<_, i64>(2)? as u64,
            cost: row.get(3)?,
            input: row.get::<_, i64>(4)? as u64,
            output: row.get::<_, i64>(5)? as u64,
            cache_creation: row.get::<_, i64>(6)? as u64,
            cache_read: row.get::<_, i64>(7)? as u64,
        },
    ))
}

#[derive(Default)]
struct TrendBucket {
    runtimes: BTreeMap<String, TrendTotals>,
    models: BTreeMap<String, TrendTotals>,
}

impl TrendBucket {
    fn add(&mut self, app_type: String, model: Option<String>, totals: TrendTotals) {
        self.runtimes.entry(app_type).or_default().add(&totals);
        if let Some(model) = model {
            self.models.entry(model).or_default().add(&totals);
        }
    }

    fn into_stats(self, date: String) -> DailyStats {
        let mut totals = TrendTotals::default();
        let mut runtime_stats = Vec::with_capacity(self.runtimes.len());
        for (app_type, runtime) in self.runtimes {
            totals.add(&runtime);
            runtime_stats.push(TrendRuntimeStats {
                app_type,
                request_count: runtime.request_count,
                total_cost: format!("{:.6}", runtime.cost),
                total_input_tokens: runtime.input,
                total_output_tokens: runtime.output,
                total_cache_creation_tokens: runtime.cache_creation,
                total_cache_read_tokens: runtime.cache_read,
            });
        }
        DailyStats {
            date,
            request_count: totals.request_count,
            total_cost: format!("{:.6}", totals.cost),
            total_tokens: totals.input + totals.output,
            total_input_tokens: totals.input,
            total_output_tokens: totals.output,
            total_cache_creation_tokens: totals.cache_creation,
            total_cache_read_tokens: totals.cache_read,
            runtime_stats,
            model_stats: self
                .models
                .into_iter()
                .map(|(model, stats)| TrendModelStats {
                    model,
                    request_count: stats.request_count,
                    total_cost: stats.cost,
                    total_tokens: stats.input
                        + stats.output
                        + stats.cache_creation
                        + stats.cache_read,
                })
                .collect(),
        }
    }
}

fn trend_model_sql(alias: &str, include_models: bool) -> String {
    if include_models {
        effective_model_sql(alias)
    } else {
        "NULL".to_string()
    }
}

/// Reuses the model table's merge rules across detail and rollup rows.
#[derive(Default)]
struct TrendModelNames(HashMap<String, String>);

impl TrendModelNames {
    fn resolve(
        &mut self,
        conn: &Connection,
        filter: &UsageFilter<'_>,
        raw: Option<String>,
    ) -> Result<Option<String>, AppError> {
        let Some(raw) = raw else {
            return Ok(None);
        };
        if let Some(name) = self.0.get(&raw) {
            return Ok(Some(name.clone()));
        }
        let name = statistics_model_with(filter.pricing(conn)?, &raw)?;
        self.0.insert(raw, name.clone());
        Ok(Some(name))
    }
}

type TrendRow<K> = (K, String, Option<String>, TrendTotals);

fn trend_detail_rows<K: rusqlite::types::FromSql>(
    conn: &Connection,
    filter: &UsageFilter<'_>,
    bucket_expr: &str,
    start_ts: i64,
    end_ts: i64,
    include_models: bool,
) -> Result<Vec<TrendRow<K>>, AppError> {
    let mut extra = SqlWhere::default();
    filter.push_to(conn, &mut extra, "l", "p")?;
    let (extra_filter, extra_params) = extra.into_and();
    let detail_join = filter.join("l", "p");
    let effective_filter =
        effective_usage_log_filter_for_range(conn, "l", Some(start_ts), Some(end_ts))?;
    let fresh_input = fresh_input_sql("l");
    let detail_app_type = folded_app_type_sql("l.app_type");
    let detail_model = trend_model_sql("l", include_models);
    let sql = format!(
        "SELECT
            {bucket_expr} AS bucket,
            {detail_app_type} AS display_app,
            COUNT(*),
            COALESCE(SUM(CAST(l.total_cost_usd AS REAL)), 0),
            COALESCE(SUM({fresh_input}), 0),
            COALESCE(SUM(l.output_tokens), 0),
            COALESCE(SUM(l.cache_creation_tokens), 0),
            COALESCE(SUM(l.cache_read_tokens), 0),
            {detail_model} AS trend_model
         FROM proxy_request_logs l {detail_join}
         WHERE l.created_at >= ?1 AND l.created_at <= ?2
           AND {effective_filter} {extra_filter}
         GROUP BY bucket, display_app, trend_model"
    );
    let mut params: Vec<Box<dyn rusqlite::ToSql>> = vec![Box::new(start_ts), Box::new(end_ts)];
    params.extend(extra_params);
    let refs: Vec<&dyn rusqlite::ToSql> = params.iter().map(|param| param.as_ref()).collect();
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt
        .query_map(refs.as_slice(), trend_row::<K>)?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows)
}

/// 某个小时（本机时区 0–23）的用量
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HourUsage {
    pub hour: u32,
    /// 四项 Token 之和，与指标卡同口径
    pub tokens: u64,
    pub requests: u64,
}

/// 用量按一天中的小时分布
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageHourDistribution {
    /// 查询范围内最早有小时数据的本地日期 `YYYY-MM-DD`；没有时为 `None`
    pub from: Option<String>,
    /// 固定 24 项，按小时升序
    pub hours: Vec<HourUsage>,
    /// 每天 0–5 点（不含 5 点）的用量，只列大于 0 的日子，按日期升序
    pub nights: Vec<NightUsage>,
}

/// 某天深夜的用量
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct NightUsage {
    /// 本地日期 `YYYY-MM-DD`
    pub date: String,
    /// 四项 Token 之和
    pub tokens: u64,
}

/// Provider 统计
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderStats {
    pub provider_id: String,
    pub app_type: String,
    pub provider_name: String,
    pub request_count: u64,
    /// 真实消耗 Tokens（新增输入 + 输出 + 缓存写入 + 缓存命中），与指标卡同口径。
    pub total_tokens: u64,
    pub total_cost: String,
    pub success_rate: f32,
    pub avg_latency_ms: u64,
    /// 缓存命中 Tokens：命中率的分子。
    pub cache_read_tokens: u64,
    /// 可缓存输入（新增输入 + 缓存写入 + 缓存命中）：命中率的分母，与指标卡同口径。
    pub cacheable_input_tokens: u64,
    /// 速度的分子：满足条件（有首字、输出 >= 100 token、耗时 > 首字）的明细请求的输出 token 之和。
    /// 汇总速度 = speed_output_tokens / (speed_generation_ms / 1000)，不是逐条平均。
    /// 日汇总（rollup）没有逐条计时，不计入。
    pub speed_output_tokens: u64,
    /// 速度的分母：同一批请求的 (latency_ms - first_token_ms) 之和，单位毫秒。
    pub speed_generation_ms: u64,
    /// 估算速度的分子：会话日志导入的请求里，有估算耗时、输出 >= 200 token 的那些的输出之和。
    /// 和上面那组分开累计：计时是按日志时间戳估的，口径不同，不能加在一起。
    pub est_speed_output_tokens: u64,
    /// 估算速度的分母，单位毫秒：同一批请求的耗时之和。Claude Code / Codex 有推得出首字的
    /// 请求时，分子分母都只算这些请求，耗时减去首字（见 [`EstimatedSpeedSums`]）。
    pub est_speed_duration_ms: u64,
    /// 首字时间中位数（毫秒）：经路由服务、成功的流式明细请求；没有这样的请求时为 None。
    pub first_token_median_ms: Option<u64>,
    /// 估算首字中位数（毫秒）：会话日志导入、按时间戳推出了首字的明细请求。
    /// 和上面分开：口径不同，界面上只在没有精确值时显示，带 ≈。
    pub est_first_token_median_ms: Option<u64>,
}

/// 计速度的门槛：输出少于这个数的请求（工具调用这类）不算速度，避免 0.1 秒回 15 个 token 算出离谱的数。
pub const SPEED_MIN_OUTPUT_TOKENS: i64 = 100;

/// 生成窗口（耗时 − 首字）短于这个毫秒数时不算速度：中转站缓冲后一次性吐出、
/// 或短回复整段落在同一个网络包里，算出来的是传输突发而不是生成速度。
pub const SPEED_MIN_GENERATION_MS: i64 = 100;

/// 速度上限（tok/s）：超过该值的样本属于整包突发或异常计时（如整段工具调用末帧一次吐出），
/// 不应计入速度或拉高汇总。
pub const SPEED_MAX_TPS: i64 = 10_000;

/// 明细行能不能计速度的 SQL 条件（和前端 `isSpeedEligible` 同口径）。会话日志导入的行
/// 也可能有首字（按时间戳推出来的），所以先按来源分开，不能只看有没有首字。
fn speed_eligible_sql(alias: &str) -> String {
    let data_source = data_source_expr(alias);
    format!(
        "{data_source} = 'proxy' \
         AND {alias}.status_code >= 200 AND {alias}.status_code < 300 \
         AND {alias}.first_token_ms IS NOT NULL \
         AND {alias}.first_token_ms >= 0 \
         AND {alias}.output_tokens >= {SPEED_MIN_OUTPUT_TOKENS} \
         AND ({alias}.latency_ms - {alias}.first_token_ms) >= {SPEED_MIN_GENERATION_MS} \
         AND {alias}.output_tokens * 1000 <= {SPEED_MAX_TPS} * ({alias}.latency_ms - {alias}.first_token_ms)"
    )
}

/// 估算速度的输出门槛：估算的耗时含首字等待，输出越少首字占比越大、算出来越偏低，
/// 所以比精确口径的门槛高。实测 200–300 token 的请求比长请求低约四分之一，
/// 100–200 的低约四成；而 Codex 的请求只有四分之一超过 500，门槛再高大半行都是空的。
pub const SPEED_ESTIMATE_MIN_OUTPUT_TOKENS: i64 = 200;

/// 估算耗时短于这个毫秒数时不估速度：输出 200 token 以上却不到 1 秒，多半是起点取晚了。
pub const SPEED_ESTIMATE_MIN_DURATION_MS: i64 = 1000;

/// 明细行能不能估速度的 SQL 条件（和前端 `isSpeedEstimateEligible` 同口径）：
/// 会话日志导入的行，耗时是导入时按日志时间戳估的（含首字等待）。
fn speed_estimate_eligible_sql(alias: &str) -> String {
    let data_source = data_source_expr(alias);
    format!(
        "{data_source} <> 'proxy' \
         AND {alias}.status_code >= 200 AND {alias}.status_code < 300 \
         AND {alias}.output_tokens >= {SPEED_ESTIMATE_MIN_OUTPUT_TOKENS} \
         AND {alias}.latency_ms >= {SPEED_ESTIMATE_MIN_DURATION_MS} \
         AND {alias}.output_tokens * 1000 <= {SPEED_MAX_TPS} * {alias}.latency_ms"
    )
}

/// 估算速度能减首字的来源。只限 Claude Code 和 Codex：它们的首字从思考开始算，减掉的只是等待。
/// 🔴 别的来源没核实过之前不要加进来：Antigravity 的首字含整段隐藏思考，而输出 token
/// 也含思考，减了会虚高几十倍。
pub const FIRST_TOKEN_DEDUCTIBLE_SOURCES: [&str; 2] = ["session_log", "codex_session"];

/// 能减首字的估算行（和前端 `getEstimatedGenerationMs` 同口径）：在上面的条件之外，还要
/// 推得出首字，且来源在 [`FIRST_TOKEN_DEDUCTIBLE_SOURCES`] 里。
fn speed_estimate_generation_sql(alias: &str) -> String {
    let data_source = data_source_expr(alias);
    let eligible = speed_estimate_eligible_sql(alias);
    let [claude, codex] = FIRST_TOKEN_DEDUCTIBLE_SOURCES;
    format!(
        "{eligible} \
         AND {data_source} IN ('{claude}', '{codex}') \
         AND {alias}.first_token_ms >= 0 \
         AND ({alias}.latency_ms - {alias}.first_token_ms) >= {SPEED_MIN_GENERATION_MS} \
         AND {alias}.output_tokens * 1000 <= {SPEED_MAX_TPS} * ({alias}.latency_ms - {alias}.first_token_ms)"
    )
}

/// 估算速度的两组累计。只有一部分请求推得出首字，一个汇总里不能混两种算法，所以
/// 分开累计、最后二选一：有能减首字的请求就只用它们，一条都没有才用整段耗时。
#[derive(Debug, Clone, Copy, Default)]
struct EstimatedSpeedSums {
    whole_output: u64,
    whole_ms: u64,
    generation_output: u64,
    generation_ms: u64,
}

impl EstimatedSpeedSums {
    /// 两组累计的 SELECT 列，顺序和 [`Self::from_row`] 对应。
    fn columns_sql(alias: &str) -> String {
        let whole = speed_estimate_eligible_sql(alias);
        let generation = speed_estimate_generation_sql(alias);
        format!(
            "COALESCE(SUM(CASE WHEN {whole} THEN {alias}.output_tokens ELSE 0 END), 0) as est_output,
             COALESCE(SUM(CASE WHEN {whole} THEN {alias}.latency_ms ELSE 0 END), 0) as est_ms,
             COALESCE(SUM(CASE WHEN {generation} THEN {alias}.output_tokens ELSE 0 END), 0) as est_gen_output,
             COALESCE(SUM(CASE WHEN {generation} THEN {alias}.latency_ms - {alias}.first_token_ms ELSE 0 END), 0) as est_gen_ms"
        )
    }

    /// 从 `first` 列起连续读四列。
    fn from_row(row: &rusqlite::Row, first: usize) -> rusqlite::Result<Self> {
        let read =
            |at: usize| Ok::<_, rusqlite::Error>(row.get::<_, i64>(first + at)?.max(0) as u64);
        Ok(Self {
            whole_output: read(0)?,
            whole_ms: read(1)?,
            generation_output: read(2)?,
            generation_ms: read(3)?,
        })
    }

    fn add(&mut self, other: Self) {
        self.whole_output += other.whole_output;
        self.whole_ms += other.whole_ms;
        self.generation_output += other.generation_output;
        self.generation_ms += other.generation_ms;
    }

    /// 最终采用的（输出 token，毫秒）。
    fn totals(self) -> (u64, u64) {
        if self.generation_ms > 0 {
            (self.generation_output, self.generation_ms)
        } else {
            (self.whole_output, self.whole_ms)
        }
    }
}

/// 明细行能不能计首字时间的 SQL 条件：经路由服务、成功、有首字计时（流式请求）。
fn first_token_eligible_sql(alias: &str) -> String {
    let data_source = data_source_expr(alias);
    format!(
        "{data_source} = 'proxy' AND {alias}.first_token_ms IS NOT NULL \
         AND {alias}.status_code >= 200 AND {alias}.status_code < 300"
    )
}

/// 估算首字的 SQL 条件：会话日志导入、导入时按时间戳推出了首字的行。
/// 和路由的精确首字分开取中位数：估算的起点是上一条日志写盘的时刻，含客户端
/// 组装请求的时间，系统性偏高。
fn est_first_token_eligible_sql(alias: &str) -> String {
    let data_source = data_source_expr(alias);
    format!(
        "{data_source} <> 'proxy' AND {alias}.first_token_ms IS NOT NULL \
         AND {alias}.status_code >= 200 AND {alias}.status_code < 300"
    )
}

/// Grouping key expression for [`first_token_medians`].
/// `Pair` selects two columns separately and formats them into a reused scratch
/// buffer with `\u{1f}` instead of doing SQLite `|| char(31) ||` per row.
enum MedianKey<'a> {
    Single(&'a str),
    Pair(&'a str, &'a str),
}

/// Read exact and estimated samples together, then select each median in O(n).
/// SQL need not sort either population or scan the same detail rows twice.
/// Borrows the grouping key directly from SQLite and only allocates a `String`
/// the first time each distinct group is seen, avoiding tens of thousands of
/// per-row heap allocations on large request logs.
type MedianGroups = HashMap<String, u64>;
fn first_token_medians(
    conn: &Connection,
    key: MedianKey<'_>,
    from_sql: &str,
    detail_where: &str,
    params: &[&dyn rusqlite::ToSql],
) -> Result<(MedianGroups, MedianGroups), AppError> {
    let connector = if detail_where.is_empty() {
        "WHERE"
    } else {
        "AND"
    };
    let exact = first_token_eligible_sql("l");
    let estimated = est_first_token_eligible_sql("l");
    let sql = match key {
        MedianKey::Single(col_sql) => format!(
            "SELECT {col_sql}, l.first_token_ms, ({exact}) {from_sql} {detail_where}
             {connector} (({exact}) OR ({estimated}))"
        ),
        MedianKey::Pair(col1_sql, col2_sql) => format!(
            "SELECT {col1_sql}, {col2_sql}, l.first_token_ms, ({exact}) {from_sql} {detail_where}
             {connector} (({exact}) OR ({estimated}))"
        ),
    };
    let mut stmt = conn.prepare(&sql)?;
    let mut rows = stmt.query(params)?;
    let mut exact_groups: HashMap<String, Vec<u64>> = HashMap::new();
    let mut estimated_groups: HashMap<String, Vec<u64>> = HashMap::new();
    let mut scratch = String::new();
    while let Some(row) = rows.next()? {
        let (group_key, ms, is_exact) = match key {
            MedianKey::Single(_) => {
                let k = row.get_ref(0)?.as_str().map_err(rusqlite::Error::from)?;
                let ms = row.get::<_, i64>(1)?.max(0) as u64;
                let is_exact = row.get::<_, bool>(2)?;
                (k, ms, is_exact)
            }
            MedianKey::Pair(_, _) => {
                let part1 = row.get_ref(0)?.as_str().map_err(rusqlite::Error::from)?;
                let part2 = row.get_ref(1)?.as_str().map_err(rusqlite::Error::from)?;
                let ms = row.get::<_, i64>(2)?.max(0) as u64;
                let is_exact = row.get::<_, bool>(3)?;
                scratch.clear();
                scratch.push_str(part1);
                scratch.push('\u{1f}');
                scratch.push_str(part2);
                (scratch.as_str(), ms, is_exact)
            }
        };
        let groups = if is_exact {
            &mut exact_groups
        } else {
            &mut estimated_groups
        };
        if let Some(bucket) = groups.get_mut(group_key) {
            bucket.push(ms);
        } else {
            groups.insert(group_key.to_owned(), vec![ms]);
        }
    }
    let medians = |groups: HashMap<String, Vec<u64>>| {
        groups
            .into_iter()
            .map(|(key, mut values)| (key, select_median(&mut values)))
            .collect()
    };
    Ok((medians(exact_groups), medians(estimated_groups)))
}

fn select_median(values: &mut [u64]) -> u64 {
    let mid = values.len() / 2;
    let even = values.len() % 2 == 0;
    let (lower, middle, _) = values.select_nth_unstable(mid);
    if even {
        let low = *lower.iter().max().expect("nonempty lower half");
        low + (*middle - low) / 2
    } else {
        *middle
    }
}

/// 分档沿用模型汇总的四个计数，路由计时和会话估算各自累计。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct TierSpeed {
    pub speed_output_tokens: u64,
    pub speed_generation_ms: u64,
    pub est_speed_output_tokens: u64,
    pub est_speed_duration_ms: u64,
}

#[derive(Default)]
struct ModelSpeedSums {
    estimated: EstimatedSpeedSums,
    by_tier: BTreeMap<SpeedTier, (TierSpeed, EstimatedSpeedSums)>,
}

/// 模型统计
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelStats {
    pub model: String,
    pub request_count: u64,
    /// 真实消耗 Tokens（新增输入 + 输出 + 缓存写入 + 缓存命中），与指标卡同口径。
    pub total_tokens: u64,
    pub total_cost: String,
    pub avg_cost_per_request: String,
    pub success_rate: f32,
    /// 缓存命中 Tokens：命中率的分子。
    pub cache_read_tokens: u64,
    /// 可缓存输入（新增输入 + 缓存写入 + 缓存命中）：命中率的分母，与指标卡同口径。
    pub cacheable_input_tokens: u64,
    /// 速度的分子分母，口径同 [`ProviderStats::speed_output_tokens`] 那四个字段。
    pub speed_output_tokens: u64,
    pub speed_generation_ms: u64,
    pub est_speed_output_tokens: u64,
    pub est_speed_duration_ms: u64,
    /// 仅包含有可用计时的 Codex 档位；模型的整体速度仍用于排序。
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub(crate) codex_speeds: BTreeMap<SpeedTier, TierSpeed>,
    /// 首字时间中位数，口径同 [`ProviderStats`] 的那两个字段。
    pub first_token_median_ms: Option<u64>,
    pub est_first_token_median_ms: Option<u64>,
}

/// 请求日志过滤器
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LogFilters {
    pub app_type: Option<String>,
    pub provider_name: Option<String>,
    pub model: Option<String>,
    pub status_code: Option<u16>,
    pub start_date: Option<i64>,
    pub end_date: Option<i64>,
}

/// 分页请求日志响应
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PaginatedLogs {
    pub data: Vec<RequestLogDetail>,
    pub total: u32,
    pub page: u32,
    pub page_size: u32,
}

/// 请求日志详情
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RequestLogDetail {
    pub request_id: String,
    pub provider_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub provider_name: Option<String>,
    pub app_type: String,
    pub model: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub request_model: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reasoning_effort: Option<String>,
    /// Codex 加价档位：`fast` / `ultrafast_x3` / `ultrafast_x6` / `long_context`，逗号分隔；DeepSeek 峰谷：`peak` / `off_peak`
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pricing_tier: Option<String>,
    pub cost_multiplier: String,
    pub input_tokens: u32,
    pub output_tokens: u32,
    pub cache_read_tokens: u32,
    pub cache_creation_tokens: u32,
    /// Internal storage semantics; omitted from the UI/API payload.
    #[serde(skip)]
    pub input_token_semantics: i64,
    pub fresh_input_tokens: u32,
    pub input_cost_usd: String,
    pub output_cost_usd: String,
    pub cache_read_cost_usd: String,
    pub cache_creation_cost_usd: String,
    pub total_cost_usd: String,
    pub is_streaming: bool,
    pub latency_ms: u64,
    pub first_token_ms: Option<u64>,
    pub duration_ms: Option<u64>,
    pub status_code: u16,
    pub error_message: Option<String>,
    pub created_at: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub data_source: Option<String>,
    /// 写入时实际用于计价的模型名。None = v11 前的历史行，"" = 未计价的错误行。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pricing_model: Option<String>,
}

/// 把 29 列的查询结果映射为 `RequestLogDetail`。
///
/// 调用方的 SELECT **必须**按以下顺序返回 29 列：
/// `request_id, provider_id, provider_name, app_type, model, request_model,
///  cost_multiplier, input_tokens, output_tokens, cache_read_tokens,
///  cache_creation_tokens, input_cost_usd, output_cost_usd, cache_read_cost_usd,
///  cache_creation_cost_usd, total_cost_usd, is_streaming, latency_ms,
///  first_token_ms, duration_ms, status_code, error_message, created_at,
///  data_source, pricing_model, input_token_semantics, fresh_input_sql(..),
///  reasoning_effort, pricing_tier`
///
/// 不需要 provider_name 时（如 backfill）SELECT `NULL AS provider_name` 占位即可。
fn row_to_request_log_detail(row: &rusqlite::Row<'_>) -> rusqlite::Result<RequestLogDetail> {
    Ok(with_codex_persistent_effort(with_agy_model_effort(
        with_legacy_pricing_tier(RequestLogDetail {
            request_id: row.get(0)?,
            provider_id: row.get(1)?,
            provider_name: row.get(2)?,
            app_type: row.get(3)?,
            model: row.get(4)?,
            request_model: row.get(5)?,
            cost_multiplier: row
                .get::<_, Option<String>>(6)?
                .unwrap_or_else(|| "1".to_string()),
            input_tokens: row.get::<_, i64>(7)? as u32,
            output_tokens: row.get::<_, i64>(8)? as u32,
            cache_read_tokens: row.get::<_, i64>(9)? as u32,
            cache_creation_tokens: row.get::<_, i64>(10)? as u32,
            input_cost_usd: row.get(11)?,
            output_cost_usd: row.get(12)?,
            cache_read_cost_usd: row.get(13)?,
            cache_creation_cost_usd: row.get(14)?,
            total_cost_usd: row.get(15)?,
            is_streaming: row.get::<_, i64>(16)? != 0,
            latency_ms: row.get::<_, i64>(17)? as u64,
            first_token_ms: row.get::<_, Option<i64>>(18)?.map(|v| v as u64),
            duration_ms: row.get::<_, Option<i64>>(19)?.map(|v| v as u64),
            status_code: row.get::<_, i64>(20)? as u16,
            error_message: row.get(21)?,
            created_at: row.get(22)?,
            data_source: row.get(23)?,
            pricing_model: row.get(24)?,
            input_token_semantics: row.get::<_, i64>(25)?,
            fresh_input_tokens: row.get::<_, i64>(26)? as u32,
            reasoning_effort: row.get(27)?,
            pricing_tier: row.get(28)?,
        }),
    )))
}

/// 重算费用时的 SELECT 列：同 [`row_to_request_log_detail`] 的顺序，不联查供应商。
fn backfill_columns(fresh_input: &str) -> String {
    format!(
        "request_id, provider_id, NULL AS provider_name, app_type, model, request_model,
         cost_multiplier, input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
         input_cost_usd, output_cost_usd, cache_read_cost_usd, cache_creation_cost_usd,
         total_cost_usd, is_streaming, latency_ms, first_token_ms, duration_ms, status_code,
         error_message, created_at, data_source, pricing_model, input_token_semantics,
         {fresh_input} AS fresh_input_tokens, reasoning_effort, pricing_tier"
    )
}

/// 档位列出现之前导入的 Codex 会话行没有标签，按同样的条件补出来：会话导入的倍率
/// 只来自 Fast（×2），长上下文只看模型和含缓存的输入量。路由的旧行分不清 Fast
/// 和供应商倍率，也不能确定写入时已按长上下文计价，不推断。
fn with_legacy_pricing_tier(mut detail: RequestLogDetail) -> RequestLogDetail {
    if detail.pricing_tier.is_none() && detail.data_source.as_deref() == Some("codex_session") {
        let speed = if detail.cost_multiplier.parse::<f64>().ok() == Some(2.0) {
            SpeedTier::Fast
        } else {
            SpeedTier::Standard
        };
        detail.pricing_tier = crate::proxy::usage::codex_pricing::pricing_tier(
            &detail.app_type,
            &detail.model,
            speed,
            detail.created_at,
            detail.input_tokens,
        )
        .map(str::to_string);
    }
    detail
}

/// Codex 的持续模式（persistent）发给上游时写成 `disabled`，路由记下的是这个值；会话日志里仍是
/// `persistent`。显示时换回用户选的档位，历史行也一起生效。
fn with_codex_persistent_effort(mut detail: RequestLogDetail) -> RequestLogDetail {
    if detail.app_type == "codex" && detail.reasoning_effort.as_deref() == Some("disabled") {
        detail.reasoning_effort = Some("persistent".to_string());
    }
    detail
}

/// agy 不单独记思考强度，档位写在模型名里；没有记录时从名字里补出来，历史行也能显示。
fn with_agy_model_effort(mut detail: RequestLogDetail) -> RequestLogDetail {
    if detail.reasoning_effort.is_none() && detail.app_type == "agy" {
        detail.reasoning_effort =
            agy_model_effort(&detail.model, detail.request_model.as_deref()).map(str::to_string);
    }
    detail
}

/// `@档位` 是 CC Switch 发布的变体标记，只留在 `request_model` 里，任何模型都认。`-档位` 是 agy
/// 自己的写法（`gemini-4-neon-high`），只认这几个系列：`devstral-medium` 这类是型号名本身。
fn agy_model_effort(model: &str, request_model: Option<&str>) -> Option<&'static str> {
    if let Some((_, level)) = request_model.and_then(crate::live::project::agy::split_effort_marker)
    {
        return Some(level);
    }
    let name = model.rsplit('/').next().unwrap_or(model);
    if !["gemini-", "claude-", "gpt-"]
        .iter()
        .any(|family| name.starts_with(family))
    {
        return None;
    }
    REASONING_EFFORT_SUFFIXES
        .iter()
        .find(|suffix| name.ends_with(**suffix))
        .map(|suffix| &suffix[1..])
}

/// SQL fragment: resolve provider_name with fallback for session-based entries.
/// Session logs use placeholder provider_ids (e.g., `_session`, `_<app>_session`)
/// that don't exist in the providers table — the CASE expression below is the
/// authoritative mapping from placeholder to readable name.
fn provider_name_coalesce(log_alias: &str, provider_alias: &str) -> String {
    format!(
        "COALESCE({provider_alias}.name, CASE {log_alias}.provider_id \
         WHEN '_session' THEN 'Claude (Session)' \
         WHEN '_codex_session' THEN 'Codex (Session)' \
         WHEN '_gemini_session' THEN 'Gemini (Session)' \
         WHEN '_opencode_session' THEN 'OpenCode (Session)' \
         WHEN '_grok_session' THEN 'Grok Build (Session)' \
         WHEN '_grok_desktop_session' THEN 'Grok Build Desktop' \
         WHEN '_agy_session' THEN 'Antigravity (Session)' \
         WHEN '_kimi_session' THEN 'Kimi Code (Session)' \
         WHEN '_copilot_session' THEN 'Copilot CLI (Session)' \
         WHEN '_workbuddy_session' THEN 'WorkBuddy (Session)' \
         WHEN '_codebuddy_session' THEN 'CodeBuddy (Session)' \
         WHEN '_dsh_session' THEN 'DeepSeek Harness (Session)' \
         WHEN '_dsh_account_session' THEN 'DeepSeek Harness (OAuth)' \
         WHEN '_qoder_session' THEN 'Qoder CLI (Session)' \
         WHEN '_qoder_cn_session' THEN 'Qoder CLI CN (Session)' \
         WHEN '_mcode_session' THEN 'MiniMax Code (Session)' \
         WHEN '_mcode_advisor' THEN 'MiniMax Code (Advisor)' \
         WHEN '_pi_session' THEN 'Pi (Session)' \
         WHEN '_zcode_session' THEN 'ZCode (Session)' \
         WHEN '_omp_session' THEN 'Oh My Pi (Session)' \
         WHEN '_stepcode_session' THEN 'Step Code (Session)' \
         ELSE {log_alias}.provider_id END)"
    )
}

pub(crate) const SESSION_PROXY_DEDUP_WINDOW_SECONDS: i64 = 10 * 60;

/// SQL 片段：把指定别名的 `data_source` 包成 COALESCE，NULL 视作 'proxy'。
///
/// 防御 schema v9 之前可能写入的 NULL data_source 行（见
/// `tests::create_legacy_nullable_logs_table`）。所有用到 data_source 的查询
/// 都应通过此 helper 生成片段，避免遗漏。
fn data_source_expr(log_alias: &str) -> String {
    format!("COALESCE({log_alias}.data_source, 'proxy')")
}

fn dedup_app_type_match_sql(left: &str, right: &str) -> String {
    format!(
        "{left} IN ({right}, CASE WHEN {right} = 'claude' THEN 'claude-desktop' ELSE {right} END)"
    )
}

/// SQL 标量表达式：把 Claude Desktop 网关的 `claude-desktop` app_type 在“展示口径”
/// 上折叠进 `claude`，其余 app_type 原样返回。
///
/// 背景：Desktop 网关流量在记账层按各自入口写为 `app_type='claude-desktop'`，
/// 以保留路由接管的账单审计精度（不要回退这一点）。但 Dashboard 把它当作
/// Claude Code 呈现——它本质就是跑在 Desktop 壳里的内嵌 Claude Code 运行时，
/// 且 Desktop 聊天用量永远不经过本软件，单列只会让用户误以为是“桌面版全部用量”。
///
/// 用法：把任一参与“按应用筛选/分组”的 `app_type` 列包进此表达式即可，
/// 这样 `= 'claude'` 过滤会同时命中 `claude-desktop`、`GROUP BY` 会把两者合并，
/// 而不改动任何已存储的行（详情面板仍读原始 `app_type`）。
///
/// 注意：包裹后该列上的索引在此比较中失效，但这些都是已带时间过滤的聚合扫描，
/// app_type 本就不是主访问路径，可接受。仅用于读侧；跨源去重使用更窄的
/// [`dedup_app_type_match_sql`]。
fn folded_app_type_sql(column: &str) -> String {
    format!("CASE WHEN {column} = 'claude-desktop' THEN 'claude' ELSE {column} END")
}

/// SQL 片段：把日志/汇总行 LEFT JOIN 到 providers 表以取得供应商名称。
/// `proxy_request_logs` 与 `usage_daily_rollups` 的 (provider_id, app_type)
/// 形状相同，两者皆可作为 `log_alias`。providers 主键即 (id, app_type)，
/// 连接至多 1:1，不会放大行数。
fn providers_join(log_alias: &str, provider_alias: &str) -> String {
    format!(
        "LEFT JOIN providers {provider_alias} \
         ON {log_alias}.provider_id = {provider_alias}.id \
         AND {log_alias}.app_type = {provider_alias}.app_type"
    )
}

/// SQL 标量表达式：行的「有效计价模型」—— pricing_model 非空优先，NULL/'' 回落
/// model。统计展示可合并同价的推理档位，原始请求仍保留此计价基准。
fn effective_model_sql(alias: &str) -> String {
    format!("COALESCE(NULLIF({alias}.pricing_model, ''), {alias}.model)")
}

/// 一条查询的 `WHERE` 条件和按 `?` 出现顺序绑定的参数，两者一起追加，顺序不会错开。
#[derive(Default)]
struct SqlWhere {
    conditions: Vec<String>,
    params: Vec<Box<dyn rusqlite::ToSql>>,
}

impl SqlWhere {
    fn push_condition(&mut self, condition: impl Into<String>) {
        self.conditions.push(condition.into());
    }

    fn push(&mut self, condition: impl Into<String>, param: impl rusqlite::ToSql + 'static) {
        self.conditions.push(condition.into());
        self.params.push(Box::new(param));
    }

    /// `WHERE a AND b`；没有条件时是空串。
    fn into_where(self) -> (String, Vec<Box<dyn rusqlite::ToSql>>) {
        let clause = if self.conditions.is_empty() {
            String::new()
        } else {
            format!("WHERE {}", self.conditions.join(" AND "))
        };
        (clause, self.params)
    }

    /// 接在已有 `WHERE` 后面的 `AND a AND b`；没有条件时是空串。
    fn into_and(self) -> (String, Vec<Box<dyn rusqlite::ToSql>>) {
        let clause = self
            .conditions
            .iter()
            .map(|c| format!("AND {c}"))
            .collect::<Vec<_>>()
            .join(" ");
        (clause, self.params)
    }
}

/// Dashboard 顶部的筛选：应用、Provider、模型。
///
/// 应用按 [`folded_app_type_sql`] 匹配（claude-desktop 算 claude）；Provider 按展示名
/// 精确匹配（复用 [`provider_name_coalesce`]，会话占位行的可读名如 "Claude (Session)"
/// 也能选中）；模型按 [`effective_model_sql`] 匹配。
struct UsageFilter<'a> {
    app_type: Option<&'a str>,
    provider_name: Option<&'a str>,
    model: Option<&'a str>,
    pricing: OnceCell<PricingCatalog>,
}

impl UsageFilter<'_> {
    fn pricing(&self, conn: &Connection) -> Result<&PricingCatalog, AppError> {
        if self.pricing.get().is_none() {
            let _ = self.pricing.set(PricingCatalog::load(conn)?);
        }
        Ok(self.pricing.get().expect("loaded above"))
    }

    /// 追加筛选条件。传了 `provider_name` 时 FROM 里必须有 [`Self::join`]（或同样的
    /// `LEFT JOIN providers`），否则 `{provider_alias}.name` 无法解析。
    fn push_to(
        &self,
        conn: &Connection,
        conditions: &mut SqlWhere,
        log_alias: &str,
        provider_alias: &str,
    ) -> Result<(), AppError> {
        if let Some(app_type) = self.app_type {
            let column = format!("{log_alias}.app_type");
            // Keep the indexed column bare; CASE remains only in grouping.
            if app_type == "claude" {
                conditions.push_condition(format!("{column} IN ('claude', 'claude-desktop')"));
            } else if app_type == "claude-desktop" {
                // This UI filter names folded apps; Desktop is part of Claude.
                conditions.push_condition("0");
            } else {
                conditions.push(format!("{column} = ?"), app_type.to_string());
            }
        }
        if let Some(name) = self.provider_name {
            conditions.push(
                format!("{} = ?", provider_name_coalesce(log_alias, provider_alias)),
                name.to_string(),
            );
        }
        if let Some(model) = self.model {
            let expr = effective_model_sql(log_alias);
            let suffixes = merged_reasoning_suffixes_for_filter(self.pricing(conn)?, model)?;
            if suffixes.is_empty() {
                conditions.push(format!("{expr} = ?"), model.to_string());
            } else {
                let char_len = i64::try_from(model.chars().count()).unwrap_or(i64::MAX);
                let placeholders = vec!["?"; suffixes.len()].join(", ");
                conditions.push_condition(format!(
                    "({expr} = ? OR (SUBSTR({expr}, 1, ?) = ? AND LOWER(SUBSTR({expr}, ?)) IN ({placeholders})))"
                ));
                conditions.params.push(Box::new(model.to_string()));
                conditions.params.push(Box::new(char_len));
                conditions.params.push(Box::new(model.to_string()));
                conditions.params.push(Box::new(char_len.saturating_add(1)));
                for suffix in suffixes {
                    conditions.params.push(Box::new(suffix));
                }
            }
        }
        Ok(())
    }

    /// 只有按 Provider 筛选时才需要连 providers 表。
    fn join(&self, log_alias: &str, provider_alias: &str) -> String {
        if self.provider_name.is_some() {
            providers_join(log_alias, provider_alias)
        } else {
            String::new()
        }
    }

    /// 明细表 `l`（providers 别名 `p`）：跨源去重、时间范围、筛选。
    fn detail_where(
        &self,
        conn: &Connection,
        start_date: Option<i64>,
        end_date: Option<i64>,
    ) -> Result<SqlWhere, AppError> {
        let mut conditions = SqlWhere::default();
        conditions.push_condition(effective_usage_log_filter_for_range(
            conn, "l", start_date, end_date,
        )?);
        if let Some(start) = start_date {
            conditions.push("l.created_at >= ?", start);
        }
        if let Some(end) = end_date {
            conditions.push("l.created_at <= ?", end);
        }
        self.push_to(conn, &mut conditions, "l", "p")?;
        Ok(conditions)
    }

    /// 汇总表 `r`（providers 别名 `p2`）：只算被范围完整覆盖的本地自然日，再加筛选。
    fn rollup_where(
        &self,
        conn: &Connection,
        bounds: &RollupDateBounds,
    ) -> Result<SqlWhere, AppError> {
        let mut conditions = SqlWhere::default();
        push_rollup_date_filters(&mut conditions, "r.date", bounds);
        self.push_to(conn, &mut conditions, "r", "p2")?;
        Ok(conditions)
    }
}

/// 仅合并四项 token 单价完全一致且基础模型本身有明确价格的推理档位；
/// 缺失基础定价、或任意一项存在自定义差价时保持独立。
fn statistics_model_with(conn: &impl PricingLookup, model: &str) -> Result<String, AppError> {
    let targets = reasoning_tier_merge_targets(model);
    if targets.is_empty() {
        return Ok(model.to_string());
    }
    let parse = |row: (String, String, String, String)| {
        ModelPricing::from_strings(&row.0, &row.1, &row.2, &row.3).ok()
    };
    let Some(pricing) = lookup_model_pricing(conn, model)?.and_then(parse) else {
        return Ok(model.to_string());
    };
    for target in targets {
        if let Some(base_pricing) = find_direct_model_pricing_row(conn, target)?.and_then(parse) {
            if pricing.input_cost_per_million == base_pricing.input_cost_per_million
                && pricing.output_cost_per_million == base_pricing.output_cost_per_million
                && pricing.cache_read_cost_per_million == base_pricing.cache_read_cost_per_million
                && pricing.cache_creation_cost_per_million
                    == base_pricing.cache_creation_cost_per_million
            {
                return Ok(target.to_string());
            }
        }
    }
    Ok(model.to_string())
}

fn merged_reasoning_suffixes_for_filter(
    conn: &impl PricingLookup,
    model: &str,
) -> Result<Vec<String>, AppError> {
    if statistics_model_with(conn, model)? != model {
        return Ok(Vec::new());
    }
    let mut candidate_suffixes: Vec<String> = REASONING_EFFORT_SUFFIXES
        .iter()
        .map(|s| (*s).to_string())
        .collect();
    let tiered_probe = format!("{model}-tiered");
    if strip_statistics_tiered_suffix(&tiered_probe).is_some() {
        candidate_suffixes.push("-tiered".to_string());
        for effort in REASONING_EFFORT_SUFFIXES {
            candidate_suffixes.push(format!("-tiered{effort}"));
        }
    }
    let mut matched = Vec::new();
    for suffix in candidate_suffixes {
        let variant = format!("{model}{suffix}");
        if statistics_model_with(conn, &variant)? == model {
            matched.push(suffix);
        }
    }
    Ok(matched)
}

fn strip_model_prefix_sql(expr: &str) -> String {
    format!("REPLACE(TRIM({expr}), RTRIM(TRIM({expr}), REPLACE(TRIM({expr}), '/', '')), '')")
}

/// 跨来源去重的模型匹配条件。
///
/// 常规路径按上游回显模型匹配（支持剥离 `provider/` 等命名空间前缀，如 `antigravity/`）。
/// Codex 和 Claude 会话还允许匹配代理记录的请求模型（`request_model`）：
/// - Codex rollout 保留客户端别名，而代理 `model` 可能已被映射为实际上游模型；
/// - Claude 代理会把响应里的 `model` 回写为客户端请求模型（避免客户端丢弃带 signature 的
///   thinking 块），会话 jsonl 随之记录客户端模型名，而代理日志的 `model` 仍记录上游真实模型。
///   若 Claude 代理行本身已带 `session:{message_id}` 主键，则同一请求会直接命中主键去重，
///   此时不再放宽别名启发式匹配，避免把不同 `message_id` 的独立请求误判为重复。
///
/// 空白或 `unknown` 请求模型不能放宽匹配，避免无有效别名时扩大启发式去重范围。
fn session_proxy_model_match_sql(
    proxy_request_id: &str,
    proxy_model: &str,
    proxy_request_model: &str,
    session_model: &str,
    session_app_type: &str,
    session_data_source: &str,
) -> String {
    let p_model = strip_model_prefix_sql(proxy_model);
    let s_model = strip_model_prefix_sql(session_model);
    let p_req_model = strip_model_prefix_sql(proxy_request_model);
    format!(
        "(
            (
                NULLIF({p_model}, '') IS NOT NULL
                AND NULLIF({s_model}, '') IS NOT NULL
                AND LOWER({p_model}) = LOWER({s_model})
            )
            OR LOWER(TRIM({proxy_model})) = 'unknown'
            OR LOWER(TRIM({session_model})) = 'unknown'
            OR (
                (
                    ({session_app_type} = 'codex' AND {session_data_source} = 'codex_session')
                    OR (
                        {session_app_type} = 'claude'
                        AND {session_data_source} = 'session_log'
                        AND {proxy_request_id} NOT LIKE 'session:%'
                    )
                )
                AND NULLIF({p_req_model}, '') IS NOT NULL
                AND LOWER({p_req_model}) <> 'unknown'
                AND NULLIF({s_model}, '') IS NOT NULL
                AND LOWER({p_req_model}) = LOWER({s_model})
            )
        )"
    )
}

pub(crate) fn effective_usage_log_filter(log_alias: &str) -> String {
    let data_source = data_source_expr(log_alias);
    let proxy_data_source = data_source_expr("proxy_dedup");
    let app_type_match =
        dedup_app_type_match_sql("proxy_dedup.app_type", &format!("{log_alias}.app_type"));
    let model_match = session_proxy_model_match_sql(
        "proxy_dedup.request_id",
        "proxy_dedup.model",
        "proxy_dedup.request_model",
        &format!("{log_alias}.model"),
        &format!("{log_alias}.app_type"),
        &data_source,
    );
    format!(
        "NOT (
            {data_source} IN ('session_log', 'codex_session', 'gemini_session', 'opencode_session')
            AND EXISTS (
                SELECT 1
                FROM proxy_request_logs proxy_dedup
                WHERE {proxy_data_source} = 'proxy'
                  AND {app_type_match}
                  AND proxy_dedup.status_code >= 200
                  AND proxy_dedup.status_code < 300
                  AND proxy_dedup.input_tokens = {log_alias}.input_tokens
                  AND proxy_dedup.output_tokens = {log_alias}.output_tokens
                  AND proxy_dedup.cache_read_tokens = {log_alias}.cache_read_tokens
                  AND (
                      proxy_dedup.cache_creation_tokens = {log_alias}.cache_creation_tokens
                      OR (
                          {log_alias}.cache_creation_tokens = 0
                          AND {data_source} IN ('codex_session', 'gemini_session', 'opencode_session')
                      )
                      OR (
                          proxy_dedup.cache_creation_tokens = 0
                          AND proxy_dedup.input_token_semantics = {INPUT_TOKEN_SEMANTICS_LEGACY}
                          AND {data_source} = 'codex_session'
                      )
                  )
                  AND proxy_dedup.created_at BETWEEN
                      {log_alias}.created_at - {SESSION_PROXY_DEDUP_WINDOW_SECONDS}
                      AND {log_alias}.created_at + {SESSION_PROXY_DEDUP_WINDOW_SECONDS}
                  AND {model_match}
            )
        )"
    )
}

/// 参与跨源去重的会话日志来源（和 [`effective_usage_log_filter`] 同口径）。
const DEDUP_SESSION_SOURCES_SQL: &str =
    "'session_log', 'codex_session', 'gemini_session', 'opencode_session'";

/// Dashboard 读路径用的去重条件：语义和 [`effective_usage_log_filter`] 完全一致，
/// 只是先看时间窗口里两类日志各有多少，再挑便宜的写法。
///
/// - 窗口里没有成功的代理日志、或没有会话日志：不可能有重复，直接不加条件。
/// - 代理日志更少：先从代理日志出发找出重复的会话行（一次性子查询），
///   主查询只做 `rowid NOT IN`，不再逐行关联。会话日志占绝大多数时快很多。
/// - 会话日志更少：保留原来的逐行 `EXISTS`。
///
/// 时间边界放宽 [`SESSION_PROXY_DEDUP_WINDOW_SECONDS`]，窗口外的代理行
/// 不可能匹配窗口内的会话行；边界是整数，直接拼进 SQL。
pub(crate) fn effective_usage_log_filter_for_range(
    conn: &Connection,
    log_alias: &str,
    start_date: Option<i64>,
    end_date: Option<i64>,
) -> Result<String, AppError> {
    let lo = start_date
        .map(|v| v.saturating_sub(SESSION_PROXY_DEDUP_WINDOW_SECONDS))
        .unwrap_or(i64::MIN / 2);
    let hi = end_date
        .map(|v| v.saturating_add(SESSION_PROXY_DEDUP_WINDOW_SECONDS))
        .unwrap_or(i64::MAX / 2);
    let data_source = data_source_expr("c");
    let (proxy_count, session_count): (i64, i64) = conn.query_row(
        &format!(
            "SELECT
                COALESCE(SUM(CASE WHEN {data_source} = 'proxy'
                    AND c.status_code >= 200 AND c.status_code < 300 THEN 1 ELSE 0 END), 0),
                COALESCE(SUM(CASE WHEN {data_source} IN ({DEDUP_SESSION_SOURCES_SQL})
                    THEN 1 ELSE 0 END), 0)
             FROM proxy_request_logs c
             WHERE c.created_at BETWEEN ?1 AND ?2"
        ),
        rusqlite::params![lo, hi],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;

    if proxy_count == 0 || session_count == 0 {
        return Ok("1 = 1".to_string());
    }
    if proxy_count > session_count {
        return Ok(effective_usage_log_filter(log_alias));
    }

    let dp_source = data_source_expr("dedup_p");
    let ds_source = data_source_expr("dedup_s");
    let model_match = session_proxy_model_match_sql(
        "dedup_p.request_id",
        "dedup_p.model",
        "dedup_p.request_model",
        "dedup_s.model",
        "dedup_s.app_type",
        &ds_source,
    );
    Ok(format!(
        "{log_alias}.rowid NOT IN (
            SELECT dedup_s.rowid
            FROM proxy_request_logs dedup_p
            JOIN proxy_request_logs dedup_s
              ON dedup_s.app_type IN (
                     dedup_p.app_type,
                     CASE WHEN dedup_p.app_type = 'claude-desktop' THEN 'claude' ELSE dedup_p.app_type END
                 )
             AND {ds_source} IN ({DEDUP_SESSION_SOURCES_SQL})
             AND dedup_s.input_tokens = dedup_p.input_tokens
             AND dedup_s.output_tokens = dedup_p.output_tokens
             AND dedup_s.cache_read_tokens = dedup_p.cache_read_tokens
             AND dedup_s.created_at BETWEEN
                 dedup_p.created_at - {SESSION_PROXY_DEDUP_WINDOW_SECONDS}
                 AND dedup_p.created_at + {SESSION_PROXY_DEDUP_WINDOW_SECONDS}
             AND (
                 dedup_p.cache_creation_tokens = dedup_s.cache_creation_tokens
                 OR (
                     dedup_s.cache_creation_tokens = 0
                     AND {ds_source} IN ('codex_session', 'gemini_session', 'opencode_session')
                 )
                 OR (
                     dedup_p.cache_creation_tokens = 0
                     AND dedup_p.input_token_semantics = {INPUT_TOKEN_SEMANTICS_LEGACY}
                     AND {ds_source} = 'codex_session'
                 )
             )
             AND {model_match}
            WHERE {dp_source} = 'proxy'
              AND dedup_p.status_code >= 200
              AND dedup_p.status_code < 300
              AND dedup_p.created_at BETWEEN {lo} AND {hi}
        )"
    ))
}

/// 请求日志总数缓存：每次刷新都 `COUNT(*)` 一遍明细，大范围下最耗时。
/// 筛选条件、起点没变，且连接上没有任何写入（`total_changes` 没变，增删改都算）
/// 时复用上次的总数；结束时间往后推时（「当天」这类活动窗口每次刷新都会变），
/// 再确认新增的时间段里没有行。另设 [`LOG_COUNT_CACHE_TTL`] 兜底。
pub(crate) struct LogCountCache {
    key: String,
    end_date: Option<i64>,
    changes: u64,
    computed_at: std::time::Instant,
    total: u32,
}

const LOG_COUNT_CACHE_TTL: std::time::Duration = std::time::Duration::from_secs(60);

/// 这条连接打开以来增删改过的总行数（SQLite 内置函数），任何写入都会让它变。
fn connection_total_changes(conn: &Connection) -> Result<u64, AppError> {
    Ok(conn.query_row("SELECT total_changes()", [], |row| row.get::<_, i64>(0))? as u64)
}

fn log_count_cache_key(filters: &LogFilters) -> String {
    format!(
        "{:?}|{:?}|{:?}|{:?}|{:?}",
        filters.app_type,
        filters.provider_name,
        filters.model,
        filters.status_code,
        filters.start_date
    )
}

/// 能复用缓存时返回缓存的总数。
fn cached_log_count(
    cache: &Option<LogCountCache>,
    conn: &Connection,
    filters: &LogFilters,
) -> Result<Option<u32>, AppError> {
    let Some(entry) = cache.as_ref() else {
        return Ok(None);
    };
    if entry.key != log_count_cache_key(filters)
        || entry.changes != connection_total_changes(conn)?
        || entry.computed_at.elapsed() > LOG_COUNT_CACHE_TTL
    {
        return Ok(None);
    }
    match (entry.end_date, filters.end_date) {
        (cached, current) if cached == current => Ok(Some(entry.total)),
        (Some(cached), Some(current)) if current > cached => {
            // 结束时间往后推了：新增区间里没有任何行，总数就不变
            let has_new_rows: bool = conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM proxy_request_logs
                  WHERE created_at > ?1 AND created_at <= ?2)",
                params![cached, current],
                |row| row.get(0),
            )?;
            Ok((!has_new_rows).then_some(entry.total))
        }
        _ => Ok(None),
    }
}

/// 跨源去重指纹键。
///
/// `data_source`：会话记录的实际来源；别名匹配只对
/// `app_type = codex` 且 `data_source = codex_session` 生效。
/// `cache_creation_tokens`：Gemini/OpenCode 会话日志和旧版 Codex rollout 不暴露
/// 该字段，调用方传 0 表示"未知"，匹配器会放行 proxy 侧任意 cache_creation_tokens
/// 值。反过来，v3.17.0 之前的代理不记录 Codex 缓存写入，legacy 语义且写入量为 0
/// 的 Codex 代理行也放行任意 session 写入量。
#[derive(Debug, Clone, Copy)]
pub(crate) struct DedupKey<'a> {
    pub app_type: &'a str,
    pub data_source: &'a str,
    pub model: &'a str,
    pub input_tokens: u32,
    pub output_tokens: u32,
    pub cache_read_tokens: u32,
    pub cache_creation_tokens: u32,
    pub created_at: i64,
}

/// session 日志写入前的统一去重判定。
///
/// 命中以下任一条件即跳过插入：① `request_id` 已存在；② 时间窗口内存在
/// 与 `key` 匹配的 proxy 日志（指纹去重）。
pub(crate) fn should_skip_session_insert(
    conn: &Connection,
    request_id: &str,
    key: &DedupKey,
) -> Result<bool, AppError> {
    if proxy_request_id_exists(conn, request_id)? {
        return Ok(true);
    }
    has_matching_proxy_usage_log(conn, key)
}

pub(crate) fn proxy_request_id_exists(
    conn: &Connection,
    request_id: &str,
) -> Result<bool, AppError> {
    conn.prepare_cached("SELECT EXISTS(SELECT 1 FROM proxy_request_logs WHERE request_id = ?1)")
        .and_then(|mut stmt| stmt.query_row(params![request_id], |row| row.get::<_, bool>(0)))
        .map_err(|e| AppError::Database(format!("查询 request_id 失败: {e}")))
}

// 会话重导每个 token 事件都要跑一次这条查询；SQL 文本静态化让
// prepare_cached 稳定命中，也省掉每行的 format! 分配。
static MATCHING_PROXY_USAGE_LOG_SQL: LazyLock<String> = LazyLock::new(|| {
    let l_data_source = data_source_expr("l");
    let app_type_match = dedup_app_type_match_sql("l.app_type", "?1");
    let model_match = session_proxy_model_match_sql(
        "l.request_id",
        "l.model",
        "l.request_model",
        "?2",
        "?1",
        "?11",
    );
    format!(
        "SELECT EXISTS (
            SELECT 1
            FROM proxy_request_logs l
            WHERE {l_data_source} = 'proxy'
              AND {app_type_match}
              AND l.status_code >= 200
              AND l.status_code < 300
              AND l.input_tokens = ?3
              AND l.output_tokens = ?4
              AND l.cache_read_tokens = ?5
              AND (
                  l.cache_creation_tokens = ?6
                  OR ?9 = 1
                  OR (
                      ?10 = 1
                      AND l.cache_creation_tokens = 0
                      AND l.input_token_semantics = {INPUT_TOKEN_SEMANTICS_LEGACY}
                  )
              )
              AND l.created_at BETWEEN ?7 - ?8 AND ?7 + ?8
              AND {model_match}
        )"
    )
});

pub(crate) fn has_matching_proxy_usage_log(
    conn: &Connection,
    key: &DedupKey,
) -> Result<bool, AppError> {
    let allow_missing_cache_creation =
        matches!(key.app_type, "codex" | "gemini" | "opencode") && key.cache_creation_tokens == 0;
    let allow_legacy_proxy_cache_creation = key.app_type == "codex";

    conn.prepare_cached(&MATCHING_PROXY_USAGE_LOG_SQL)
        .and_then(|mut stmt| {
            stmt.query_row(
                params![
                    key.app_type,
                    key.model,
                    key.input_tokens as i64,
                    key.output_tokens as i64,
                    key.cache_read_tokens as i64,
                    key.cache_creation_tokens as i64,
                    key.created_at,
                    SESSION_PROXY_DEDUP_WINDOW_SECONDS,
                    allow_missing_cache_creation as i64,
                    allow_legacy_proxy_cache_creation as i64,
                    key.data_source,
                ],
                |row| row.get::<_, bool>(0),
            )
        })
        .map_err(|e| AppError::Database(format!("查询重复代理用量日志失败: {e}")))
}

/// grokbuild 会话导入的接管活动守卫：给定时刻 ±窗口内存在任何 grokbuild
/// 代理直录行，即认为当时处于代理接管态，会话事件应整体跳过——同一请求
/// 已由代理逐请求记账，会话侧再入账必双算。
///
/// 不复用 [`has_matching_proxy_usage_log`] 的指纹匹配：Grok 会话事件是
/// 逐轮聚合值，与代理逐请求行的 token 值结构性不相等，指纹永不命中。
/// 这里按"接管态检测"而非"行匹配"设计，故不过滤 status_code——失败的
/// 代理请求同样证明流量正走代理。
///
/// 已知局限（有意取舍，方向保守只漏不双）：窗口不含 session 维度，任一
/// grokbuild 代理行会给 ±窗口内的全部会话事件投下阴影——接管/官方两态在
/// 十分钟内交替或并行使用时，官方侧轮次会被跳过（漏记而非双算）。
pub(crate) fn has_recent_grokbuild_proxy_activity(
    conn: &Connection,
    created_at: i64,
) -> Result<bool, AppError> {
    let l_data_source = data_source_expr("l");
    let sql = format!(
        "SELECT EXISTS (
            SELECT 1
            FROM proxy_request_logs l
            WHERE {l_data_source} = 'proxy'
              AND l.app_type = 'grokbuild'
              AND l.created_at BETWEEN ?1 - ?2 AND ?1 + ?2
        )"
    );
    conn.query_row(
        &sql,
        params![created_at, SESSION_PROXY_DEDUP_WINDOW_SECONDS],
        |row| row.get::<_, bool>(0),
    )
    .map_err(|e| AppError::Database(format!("查询 Grok 接管活动失败: {e}")))
}

static SUSPECTED_CODEX_DUPLICATE_SQL: LazyLock<String> = LazyLock::new(|| {
    let data_source = data_source_expr("l");
    format!(
        "SELECT EXISTS (
            SELECT 1
            FROM proxy_request_logs l
            WHERE l.app_type = 'codex'
              AND {data_source} = 'codex_session'
              AND l.request_id <> ?1
              AND LOWER(l.model) = LOWER(?2)
              AND l.input_tokens = ?3
              AND l.output_tokens = ?4
              AND l.cache_read_tokens = ?5
              AND l.created_at BETWEEN ?6 - ?7 AND ?6 + ?7
        )"
    )
});

pub(crate) fn has_suspected_codex_session_duplicate(
    conn: &Connection,
    request_id: &str,
    key: &DedupKey,
) -> Result<bool, AppError> {
    conn.prepare_cached(&SUSPECTED_CODEX_DUPLICATE_SQL)
        .and_then(|mut stmt| {
            stmt.query_row(
                params![
                    request_id,
                    key.model,
                    key.input_tokens as i64,
                    key.output_tokens as i64,
                    key.cache_read_tokens as i64,
                    key.created_at,
                    SESSION_PROXY_DEDUP_WINDOW_SECONDS,
                ],
                |row| row.get::<_, bool>(0),
            )
        })
        .map_err(|error| AppError::Database(format!("查询疑似重复 Codex 会话用量失败: {error}")))
}

#[derive(Debug, Clone, Default)]
struct RollupDateBounds {
    start: Option<String>,
    end: Option<String>,
    is_empty: bool,
}

fn local_datetime_from_timestamp(ts: i64) -> Result<chrono::DateTime<Local>, AppError> {
    Local
        .timestamp_opt(ts, 0)
        .single()
        .ok_or_else(|| AppError::Database(format!("无法解析本地时间戳: {ts}")))
}

fn compute_rollup_date_bounds(
    start_ts: Option<i64>,
    end_ts: Option<i64>,
) -> Result<RollupDateBounds, AppError> {
    let start = match start_ts {
        Some(ts) => {
            let local = local_datetime_from_timestamp(ts)?;
            let day = local.date_naive();
            if local.time().num_seconds_from_midnight() == 0 {
                Some(day.format("%Y-%m-%d").to_string())
            } else {
                day.succ_opt()
                    .map(|next| next.format("%Y-%m-%d").to_string())
            }
        }
        None => None,
    };

    let end = match end_ts {
        Some(ts) => {
            let local = local_datetime_from_timestamp(ts)?;
            let day = local.date_naive();
            if local.time().hour() == 23 && local.time().minute() == 59 {
                Some(day.format("%Y-%m-%d").to_string())
            } else {
                day.pred_opt()
                    .map(|prev| prev.format("%Y-%m-%d").to_string())
            }
        }
        None => None,
    };

    let is_empty = matches!((&start, &end), (Some(start), Some(end)) if start > end);

    Ok(RollupDateBounds {
        start,
        end,
        is_empty,
    })
}

fn push_rollup_date_filters(conditions: &mut SqlWhere, column: &str, bounds: &RollupDateBounds) {
    if bounds.is_empty {
        conditions.push_condition("1 = 0");
        return;
    }

    if let Some(start) = &bounds.start {
        conditions.push(format!("{column} >= ?"), start.clone());
    }

    if let Some(end) = &bounds.end {
        conditions.push(format!("{column} <= ?"), end.clone());
    }
}

fn local_day_start_rfc3339(day: NaiveDate) -> String {
    let local_midnight = day
        .and_hms_opt(0, 0, 0)
        .and_then(|naive| match Local.from_local_datetime(&naive) {
            chrono::LocalResult::Single(dt) => Some(dt),
            chrono::LocalResult::Ambiguous(earliest, _) => Some(earliest),
            chrono::LocalResult::None => None,
        })
        .unwrap_or_else(Local::now);

    local_midnight.to_rfc3339()
}

/// 请求日志列表与导出共用的 WHERE 条件（按绑定顺序）。
fn build_request_log_conditions(
    conn: &Connection,
    filters: &LogFilters,
) -> Result<SqlWhere, AppError> {
    let filter = UsageFilter {
        app_type: filters.app_type.as_deref(),
        provider_name: filters.provider_name.as_deref(),
        model: filters.model.as_deref(),
        pricing: OnceCell::new(),
    };
    let mut conditions = SqlWhere::default();
    conditions.push_condition(effective_usage_log_filter_for_range(
        conn,
        "l",
        filters.start_date,
        filters.end_date,
    )?);
    // 应用仅过滤口径折叠 claude-desktop→claude；行投影仍返回原始 app_type，
    // 详情面板据此展示真实入口（路由接管账单审计需要）。Provider/模型与 Dashboard
    // 顶部下拉筛选同口径（会话占位行如 "Claude (Session)" 也能命中）。
    filter.push_to(conn, &mut conditions, "l", "p")?;
    if let Some(status) = filters.status_code {
        conditions.push("l.status_code = ?", status as i64);
    }
    if let Some(start) = filters.start_date {
        conditions.push("l.created_at >= ?", start);
    }
    if let Some(end) = filters.end_date {
        conditions.push("l.created_at <= ?", end);
    }
    Ok(conditions)
}

impl Database {
    /// 获取使用量汇总
    pub fn get_usage_summary(
        &self,
        start_date: Option<i64>,
        end_date: Option<i64>,
        app_type: Option<&str>,
        provider_name: Option<&str>,
        model: Option<&str>,
    ) -> Result<UsageSummary, AppError> {
        let conn = lock_conn!(self.conn);

        let filter = UsageFilter {
            app_type,
            provider_name,
            model,
            pricing: OnceCell::new(),
        };
        let (where_clause, params_vec) = filter
            .detail_where(&conn, start_date, end_date)?
            .into_where();
        let detail_join = filter.join("l", "p");

        // Only include rolled-up rows for full local days that are fully covered by the range.
        let rollup_bounds = compute_rollup_date_bounds(start_date, end_date)?;
        let (rollup_where, rollup_params) =
            filter.rollup_where(&conn, &rollup_bounds)?.into_where();
        let rollup_join = filter.join("r", "p2");

        let fresh_input_detail = fresh_input_sql("l");
        let fresh_input_rollup = fresh_input_sql("r");
        let sql = format!(
            "SELECT
                COALESCE(d.total_requests, 0) + COALESCE(r.total_requests, 0),
                COALESCE(d.total_cost, 0) + COALESCE(r.total_cost, 0),
                COALESCE(d.total_input_tokens, 0) + COALESCE(r.total_input_tokens, 0),
                COALESCE(d.total_output_tokens, 0) + COALESCE(r.total_output_tokens, 0),
                COALESCE(d.total_cache_creation_tokens, 0) + COALESCE(r.total_cache_creation_tokens, 0),
                COALESCE(d.total_cache_read_tokens, 0) + COALESCE(r.total_cache_read_tokens, 0),
                COALESCE(d.success_count, 0) + COALESCE(r.success_count, 0)
            FROM
                (SELECT
                    COUNT(*) as total_requests,
                    COALESCE(SUM(CAST(l.total_cost_usd AS REAL)), 0) as total_cost,
                    COALESCE(SUM({fresh_input_detail}), 0) as total_input_tokens,
                    COALESCE(SUM(l.output_tokens), 0) as total_output_tokens,
                    COALESCE(SUM(l.cache_creation_tokens), 0) as total_cache_creation_tokens,
                    COALESCE(SUM(l.cache_read_tokens), 0) as total_cache_read_tokens,
                    COALESCE(SUM(CASE WHEN l.status_code >= 200 AND l.status_code < 300 THEN 1 ELSE 0 END), 0) as success_count
                 FROM proxy_request_logs l {detail_join} {where_clause}) d,
                (SELECT
                    COALESCE(SUM(r.request_count), 0) as total_requests,
                    COALESCE(SUM(CAST(r.total_cost_usd AS REAL)), 0) as total_cost,
                    COALESCE(SUM({fresh_input_rollup}), 0) as total_input_tokens,
                    COALESCE(SUM(r.output_tokens), 0) as total_output_tokens,
                    COALESCE(SUM(r.cache_creation_tokens), 0) as total_cache_creation_tokens,
                    COALESCE(SUM(r.cache_read_tokens), 0) as total_cache_read_tokens,
                    COALESCE(SUM(r.success_count), 0) as success_count
                 FROM usage_daily_rollups r {rollup_join} {rollup_where}) r"
        );

        // Combine params: detail params first, then rollup params
        let mut all_params: Vec<Box<dyn rusqlite::ToSql>> = params_vec;
        all_params.extend(rollup_params);
        let param_refs: Vec<&dyn rusqlite::ToSql> = all_params.iter().map(|p| p.as_ref()).collect();

        let result = conn.query_row(&sql, param_refs.as_slice(), usage_summary_from_row)?;

        Ok(result)
    }

    /// 单个会话的用量汇总（会话阅读页头部）：总 Token 和花费的口径同 Dashboard。
    ///
    /// 只数会话日志导入的行：它们带客户端自己的会话 ID，经不经过路由都会导入；
    /// 代理行的会话 ID 是代理侧推断的，未必对得上，两边都数还会重复。
    /// 明细 30 天后汇总进按天表并删除（按天表没有会话维度），更早的会话查不到。
    pub fn get_session_usage_summary(
        &self,
        app_type: &str,
        session_id: &str,
    ) -> Result<UsageSummary, AppError> {
        let conn = lock_conn!(self.conn);
        let fresh_input = fresh_input_sql("l");
        let app_type_expr = folded_app_type_sql("l.app_type");
        let data_source = data_source_expr("l");
        let sql = format!(
            "SELECT
                COUNT(*),
                COALESCE(SUM(CAST(l.total_cost_usd AS REAL)), 0),
                COALESCE(SUM({fresh_input}), 0),
                COALESCE(SUM(l.output_tokens), 0),
                COALESCE(SUM(l.cache_creation_tokens), 0),
                COALESCE(SUM(l.cache_read_tokens), 0),
                COALESCE(SUM(CASE WHEN l.status_code >= 200 AND l.status_code < 300 THEN 1 ELSE 0 END), 0)
             FROM proxy_request_logs l
             WHERE l.session_id = ?1 AND {app_type_expr} = ?2 AND {data_source} <> 'proxy'"
        );

        let result = conn.query_row(
            &sql,
            rusqlite::params![session_id, app_type],
            usage_summary_from_row,
        )?;

        Ok(result)
    }

    /// 按 app_type 维度拆分的使用量汇总，用于 Dashboard 的分应用展示条。
    /// 返回所有有数据的 app_type，按 real_total_tokens 降序。
    ///
    /// Single SQL with `GROUP BY app_type` — avoids the N+1 round-trip that
    /// would result from invoking `get_usage_summary` once per app_type.
    pub fn get_usage_summary_by_app(
        &self,
        start_date: Option<i64>,
        end_date: Option<i64>,
        provider_name: Option<&str>,
        model: Option<&str>,
    ) -> Result<Vec<UsageSummaryByApp>, AppError> {
        let conn = lock_conn!(self.conn);

        let filter = UsageFilter {
            app_type: None,
            provider_name,
            model,
            pricing: OnceCell::new(),
        };
        let (detail_where, detail_params) = filter
            .detail_where(&conn, start_date, end_date)?
            .into_where();
        let detail_join = filter.join("l", "p");

        let rollup_bounds = compute_rollup_date_bounds(start_date, end_date)?;
        let (rollup_where, rollup_params) =
            filter.rollup_where(&conn, &rollup_bounds)?.into_where();
        let rollup_join = filter.join("r", "p2");

        let fresh_input_detail = fresh_input_sql("l");
        let fresh_input_rollup = fresh_input_sql("r");
        // 折叠 claude-desktop → claude：内层投影成同一桶名，外层 GROUP BY 自然合并。
        let detail_app_type = folded_app_type_sql("l.app_type");
        let rollup_app_type = folded_app_type_sql("r.app_type");

        let sql = format!(
            "SELECT app_type,
                SUM(req_count) as req_count,
                SUM(cost) as cost,
                SUM(input_t) as input_t,
                SUM(output_t) as output_t,
                SUM(cache_create_t) as cache_create_t,
                SUM(cache_read_t) as cache_read_t,
                SUM(success_count) as success_count
            FROM (
                SELECT {detail_app_type} as app_type,
                    COUNT(*) as req_count,
                    COALESCE(SUM(CAST(l.total_cost_usd AS REAL)), 0) as cost,
                    COALESCE(SUM({fresh_input_detail}), 0) as input_t,
                    COALESCE(SUM(l.output_tokens), 0) as output_t,
                    COALESCE(SUM(l.cache_creation_tokens), 0) as cache_create_t,
                    COALESCE(SUM(l.cache_read_tokens), 0) as cache_read_t,
                    COALESCE(SUM(CASE WHEN l.status_code >= 200 AND l.status_code < 300 THEN 1 ELSE 0 END), 0) as success_count
                FROM proxy_request_logs l {detail_join} {detail_where}
                GROUP BY l.app_type
                UNION ALL
                SELECT {rollup_app_type} as app_type,
                    COALESCE(SUM(r.request_count), 0),
                    COALESCE(SUM(CAST(r.total_cost_usd AS REAL)), 0),
                    COALESCE(SUM({fresh_input_rollup}), 0),
                    COALESCE(SUM(r.output_tokens), 0),
                    COALESCE(SUM(r.cache_creation_tokens), 0),
                    COALESCE(SUM(r.cache_read_tokens), 0),
                    COALESCE(SUM(r.success_count), 0)
                FROM usage_daily_rollups r {rollup_join} {rollup_where}
                GROUP BY r.app_type
            )
            GROUP BY app_type"
        );

        let mut combined: Vec<Box<dyn rusqlite::ToSql>> = detail_params;
        combined.extend(rollup_params);
        let refs: Vec<&dyn rusqlite::ToSql> = combined.iter().map(|p| p.as_ref()).collect();

        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(refs.as_slice(), |row| {
            let app_type: String = row.get(0)?;
            let total_requests: i64 = row.get(1)?;
            let total_cost: f64 = row.get(2)?;
            let total_input_tokens: i64 = row.get(3)?;
            let total_output_tokens: i64 = row.get(4)?;
            let total_cache_creation_tokens: i64 = row.get(5)?;
            let total_cache_read_tokens: i64 = row.get(6)?;
            let success_count: i64 = row.get(7)?;

            let success_rate = if total_requests > 0 {
                (success_count as f32 / total_requests as f32) * 100.0
            } else {
                0.0
            };
            let (real_total_tokens, cache_hit_rate) = derive_real_total_and_hit_rate(
                total_input_tokens as u64,
                total_output_tokens as u64,
                total_cache_creation_tokens as u64,
                total_cache_read_tokens as u64,
            );

            Ok(UsageSummaryByApp {
                app_type,
                summary: UsageSummary {
                    total_requests: total_requests as u64,
                    total_cost: format!("{total_cost:.6}"),
                    total_input_tokens: total_input_tokens as u64,
                    total_output_tokens: total_output_tokens as u64,
                    total_cache_creation_tokens: total_cache_creation_tokens as u64,
                    total_cache_read_tokens: total_cache_read_tokens as u64,
                    success_rate,
                    real_total_tokens,
                    cache_hit_rate,
                },
            })
        })?;

        let mut summaries = Vec::new();
        for row in rows {
            let item = row?;
            if item.summary.total_requests == 0 && item.summary.real_total_tokens == 0 {
                continue;
            }
            summaries.push(item);
        }
        summaries.sort_by(|a, b| {
            b.summary
                .real_total_tokens
                .cmp(&a.summary.real_total_tokens)
        });
        Ok(summaries)
    }

    /// 获取每日趋势（滑动窗口，<=24h 按小时，>24h 按天，窗口与汇总一致）
    pub fn get_daily_trends(
        &self,
        start_date: Option<i64>,
        end_date: Option<i64>,
        app_type: Option<&str>,
        provider_name: Option<&str>,
        model: Option<&str>,
        include_models: bool,
    ) -> Result<Vec<DailyStats>, AppError> {
        let conn = lock_conn!(self.conn);
        let filter = UsageFilter {
            app_type,
            provider_name,
            model,
            pricing: OnceCell::new(),
        };

        let end_ts = end_date.unwrap_or_else(|| Local::now().timestamp());
        let mut start_ts = start_date.unwrap_or_else(|| end_ts - 24 * 60 * 60);

        if start_ts >= end_ts {
            start_ts = end_ts - 24 * 60 * 60;
        }

        const BUCKET_SECONDS: i64 = 60 * 60;
        let duration = end_ts - start_ts;
        if duration <= 24 * BUCKET_SECONDS {
            let bucket_count = ((duration + BUCKET_SECONDS - 1) / BUCKET_SECONDS).max(1);
            // The end timestamp is inclusive. Clamp before GROUP BY so a request
            // at an exact hour boundary joins the final bucket without replacing it.
            let bucket_expr = format!(
                "MIN((l.created_at - ?1) / {BUCKET_SECONDS}, {})",
                bucket_count - 1
            );
            let mut names = TrendModelNames::default();
            let mut buckets: HashMap<i64, TrendBucket> = HashMap::new();
            for (bucket, app_type, model, totals) in trend_detail_rows::<i64>(
                &conn,
                &filter,
                &bucket_expr,
                start_ts,
                end_ts,
                include_models,
            )? {
                let model = names.resolve(&conn, &filter, model)?;
                buckets
                    .entry(bucket)
                    .or_default()
                    .add(app_type, model, totals);
            }

            let mut stats = Vec::with_capacity(bucket_count as usize);
            for i in 0..bucket_count {
                let date =
                    local_datetime_from_timestamp(start_ts + i * BUCKET_SECONDS)?.to_rfc3339();
                stats.push(buckets.remove(&i).unwrap_or_default().into_stats(date));
            }
            return Ok(stats);
        }

        Self::calendar_day_stats_on_conn(&conn, &filter, start_ts, end_ts, include_models)
    }

    /// 按自然日汇总，导出的每日统计用。和 [`Self::get_daily_trends`] 不同：范围不超过
    /// 24 小时也按天出、也读日聚合，所以明细已被清理的单日不会变成 0。
    pub fn get_calendar_day_stats(
        &self,
        start_ts: i64,
        end_ts: i64,
        app_type: Option<&str>,
        provider_name: Option<&str>,
        model: Option<&str>,
    ) -> Result<Vec<DailyStats>, AppError> {
        if start_ts > end_ts {
            return Ok(Vec::new());
        }
        let conn = lock_conn!(self.conn);
        let filter = UsageFilter {
            app_type,
            provider_name,
            model,
            pricing: OnceCell::new(),
        };
        Self::calendar_day_stats_on_conn(&conn, &filter, start_ts, end_ts, false)
    }

    fn calendar_day_stats_on_conn(
        conn: &Connection,
        filter: &UsageFilter<'_>,
        start_ts: i64,
        end_ts: i64,
        include_models: bool,
    ) -> Result<Vec<DailyStats>, AppError> {
        let start_day = local_datetime_from_timestamp(start_ts)?.date_naive();
        let end_day = local_datetime_from_timestamp(end_ts)?.date_naive();
        let bucket_count = (end_day.signed_duration_since(start_day).num_days() + 1) as usize;
        let parse_bucket_date = |date: &str| {
            NaiveDate::parse_from_str(date, "%Y-%m-%d")
                .map_err(|err| AppError::Database(format!("解析趋势日期失败: {err}")))
        };
        let mut buckets: HashMap<NaiveDate, TrendBucket> = HashMap::new();
        let mut names = TrendModelNames::default();
        for (bucket, app_type, model, totals) in trend_detail_rows::<String>(
            conn,
            filter,
            "date(l.created_at, 'unixepoch', 'localtime')",
            start_ts,
            end_ts,
            include_models,
        )? {
            let model = names.resolve(conn, filter, model)?;
            buckets
                .entry(parse_bucket_date(&bucket)?)
                .or_default()
                .add(app_type, model, totals);
        }

        let rollup_bounds = compute_rollup_date_bounds(Some(start_ts), Some(end_ts))?;
        let (rollup_where, rollup_params) = filter.rollup_where(conn, &rollup_bounds)?.into_where();
        let rollup_join = filter.join("r", "p2");
        let fresh_input_rollup = fresh_input_sql("r");
        let rollup_app_type = folded_app_type_sql("r.app_type");
        let rollup_model = trend_model_sql("r", include_models);
        let rollup_sql = format!(
            "SELECT
                r.date,
                {rollup_app_type} AS display_app,
                COALESCE(SUM(r.request_count), 0),
                COALESCE(SUM(CAST(r.total_cost_usd AS REAL)), 0),
                COALESCE(SUM({fresh_input_rollup}), 0),
                COALESCE(SUM(r.output_tokens), 0),
                COALESCE(SUM(r.cache_creation_tokens), 0),
                COALESCE(SUM(r.cache_read_tokens), 0),
                {rollup_model} AS trend_model
             FROM usage_daily_rollups r {rollup_join}
             {rollup_where}
             GROUP BY r.date, display_app, trend_model"
        );
        let mut rollup_stmt = conn.prepare(&rollup_sql)?;
        let rollup_refs: Vec<&dyn rusqlite::ToSql> =
            rollup_params.iter().map(|param| param.as_ref()).collect();
        let rollup_rows = rollup_stmt.query_map(rollup_refs.as_slice(), trend_row::<String>)?;
        for row in rollup_rows {
            let (bucket, app_type, model, totals) = row?;
            let model = names.resolve(conn, filter, model)?;
            buckets
                .entry(parse_bucket_date(&bucket)?)
                .or_default()
                .add(app_type, model, totals);
        }

        let mut stats = Vec::with_capacity(bucket_count);
        let mut current_day = start_day;
        for _ in 0..bucket_count {
            let date = local_day_start_rfc3339(current_day);
            let bucket = buckets.remove(&current_day).unwrap_or_default();
            stats.push(bucket.into_stats(date));
            current_day = current_day.succ_opt().unwrap_or(current_day);
        }
        Ok(stats)
    }

    /// 最早有用量记录的那一天（本地日期 `YYYY-MM-DD`），明细和日聚合一起看；没有记录时为 `None`。
    ///
    /// 给「全部」的按年热力图定起始年份用，所以不套跨源去重：被去重掉的会话行
    /// 和对应的代理行只差几分钟，不会改变最早的日期。
    pub fn get_first_usage_date(
        &self,
        app_type: Option<&str>,
        provider_name: Option<&str>,
        model: Option<&str>,
    ) -> Result<Option<String>, AppError> {
        let conn = lock_conn!(self.conn);

        let filter = UsageFilter {
            app_type,
            provider_name,
            model,
            pricing: OnceCell::new(),
        };
        let mut detail = SqlWhere::default();
        filter.push_to(&conn, &mut detail, "l", "p")?;
        let (detail_where, detail_params) = detail.into_where();
        let detail_join = filter.join("l", "p");
        let detail_param_refs: Vec<&dyn rusqlite::ToSql> =
            detail_params.iter().map(|p| p.as_ref()).collect();
        let first_detail_ts: Option<i64> = conn.query_row(
            &format!(
                "SELECT MIN(l.created_at) FROM proxy_request_logs l {detail_join} {detail_where}"
            ),
            detail_param_refs.as_slice(),
            |row| row.get(0),
        )?;
        let first_detail = first_detail_ts
            .map(|ts| local_datetime_from_timestamp(ts).map(|dt| dt.date_naive()))
            .transpose()?;

        let mut rollup = SqlWhere::default();
        filter.push_to(&conn, &mut rollup, "r", "p2")?;
        let (rollup_where, rollup_params) = rollup.into_where();
        let rollup_join = filter.join("r", "p2");
        let rollup_param_refs: Vec<&dyn rusqlite::ToSql> =
            rollup_params.iter().map(|p| p.as_ref()).collect();
        let first_rollup_raw: Option<String> = conn.query_row(
            &format!("SELECT MIN(r.date) FROM usage_daily_rollups r {rollup_join} {rollup_where}"),
            rollup_param_refs.as_slice(),
            |row| row.get(0),
        )?;
        let first_rollup = first_rollup_raw
            .map(|raw| {
                NaiveDate::parse_from_str(&raw, "%Y-%m-%d")
                    .map_err(|err| AppError::Database(format!("解析 rollup 日期失败: {err}")))
            })
            .transpose()?;

        let first = match (first_detail, first_rollup) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        };
        Ok(first.map(|day| day.format("%Y-%m-%d").to_string()))
    }

    /// 用量按小时的分布：近期看明细，明细清理后看小时聚合，边界日规则同日聚合。
    ///
    /// 小时聚合从有这张表起才累计，更早的日聚合没有小时信息，所以总量可能少于
    /// 同范围的汇总，`from` 说明实际从哪天开始。
    pub fn get_usage_hour_distribution(
        &self,
        start_date: Option<i64>,
        end_date: Option<i64>,
    ) -> Result<UsageHourDistribution, AppError> {
        let conn = lock_conn!(self.conn);

        let mut detail = SqlWhere::default();
        if let Some(start) = start_date {
            detail.push("l.created_at >= ?", start);
        }
        if let Some(end) = end_date {
            detail.push("l.created_at <= ?", end);
        }
        detail.push_condition(effective_usage_log_filter_for_range(
            &conn, "l", start_date, end_date,
        )?);
        let (detail_where, mut query_params) = detail.into_where();

        let bounds = compute_rollup_date_bounds(start_date, end_date)?;
        let mut rollup = SqlWhere::default();
        push_rollup_date_filters(&mut rollup, "h.date", &bounds);
        let (rollup_where, rollup_params) = rollup.into_where();
        query_params.extend(rollup_params);

        let total_tokens = real_total_tokens_sql("l");
        let sql = format!(
            "SELECT
                CAST(strftime('%H', l.created_at, 'unixepoch', 'localtime') AS INTEGER) as hour,
                date(l.created_at, 'unixepoch', 'localtime') as date,
                SUM({total_tokens}) as tokens,
                COUNT(*) as requests
             FROM proxy_request_logs l {detail_where}
             GROUP BY 1, 2
             UNION ALL
             SELECT h.hour, h.date, SUM(h.total_tokens), SUM(h.request_count)
             FROM usage_hourly_rollups h {rollup_where}
             GROUP BY h.hour, h.date"
        );
        let param_refs: Vec<&dyn rusqlite::ToSql> =
            query_params.iter().map(|p| p.as_ref()).collect();

        let mut hours: Vec<HourUsage> = (0..24)
            .map(|hour| HourUsage {
                hour,
                tokens: 0,
                requests: 0,
            })
            .collect();
        let mut from: Option<String> = None;
        // 同一天同一小时可能明细和聚合各有一行，这里累加
        let mut nights: BTreeMap<String, u64> = BTreeMap::new();
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(param_refs.as_slice(), |row| {
            Ok((
                row.get::<_, usize>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, i64>(2)?,
                row.get::<_, i64>(3)?,
            ))
        })?;
        for row in rows {
            let (hour, date, tokens, requests) = row?;
            if let Some(slot) = hours.get_mut(hour) {
                slot.tokens += tokens as u64;
                slot.requests += requests as u64;
            }
            if hour < 5 && tokens > 0 {
                *nights.entry(date.clone()).or_default() += tokens as u64;
            }
            from = Some(match from {
                Some(current) => current.min(date),
                None => date,
            });
        }

        let nights = nights
            .into_iter()
            .map(|(date, tokens)| NightUsage { date, tokens })
            .collect();

        Ok(UsageHourDistribution {
            from,
            hours,
            nights,
        })
    }

    /// 获取 Provider 统计
    pub fn get_provider_stats(
        &self,
        start_date: Option<i64>,
        end_date: Option<i64>,
        app_type: Option<&str>,
        provider_name: Option<&str>,
        model: Option<&str>,
    ) -> Result<Vec<ProviderStats>, AppError> {
        let conn = lock_conn!(self.conn);

        let filter = UsageFilter {
            app_type,
            provider_name,
            model,
            pricing: OnceCell::new(),
        };
        let (detail_where, detail_params) = filter
            .detail_where(&conn, start_date, end_date)?
            .into_where();

        let rollup_bounds = compute_rollup_date_bounds(start_date, end_date)?;
        let (rollup_where, rollup_params) =
            filter.rollup_where(&conn, &rollup_bounds)?.into_where();

        // UNION detail logs + rollup data, then aggregate
        let detail_pname = provider_name_coalesce("l", "p");
        let rollup_pname = provider_name_coalesce("r", "p2");
        let real_total_detail = real_total_tokens_sql("l");
        let real_total_rollup = real_total_tokens_sql("r");
        let speed_ok = speed_eligible_sql("l");
        let est_columns = EstimatedSpeedSums::columns_sql("l");
        let fresh_input_detail = fresh_input_sql("l");
        let fresh_input_rollup = fresh_input_sql("r");
        let sql = format!(
            "SELECT
                provider_id, app_type, provider_name,
                SUM(request_count) as request_count,
                SUM(total_tokens) as total_tokens,
                SUM(total_cost) as total_cost,
                SUM(success_count) as success_count,
                CASE WHEN SUM(request_count) > 0
                    THEN SUM(latency_sum) / SUM(request_count)
                    ELSE 0 END as avg_latency,
                SUM(speed_output) as speed_output,
                SUM(speed_gen_ms) as speed_gen_ms,
                SUM(est_output) as est_output,
                SUM(est_ms) as est_ms,
                SUM(est_gen_output) as est_gen_output,
                SUM(est_gen_ms) as est_gen_ms,
                SUM(cache_read) as cache_read,
                SUM(cacheable) as cacheable
            FROM (
                SELECT l.provider_id, l.app_type,
                    {detail_pname} as provider_name,
                    COUNT(*) as request_count,
                    COALESCE(SUM({real_total_detail}), 0) as total_tokens,
                    COALESCE(SUM(CAST(l.total_cost_usd AS REAL)), 0) as total_cost,
                    COALESCE(SUM(CASE WHEN l.status_code >= 200 AND l.status_code < 300 THEN 1 ELSE 0 END), 0) as success_count,
                    COALESCE(SUM(l.latency_ms), 0) as latency_sum,
                    COALESCE(SUM(CASE WHEN {speed_ok} THEN l.output_tokens ELSE 0 END), 0) as speed_output,
                    COALESCE(SUM(CASE WHEN {speed_ok} THEN l.latency_ms - l.first_token_ms ELSE 0 END), 0) as speed_gen_ms,
                    {est_columns},
                    COALESCE(SUM(l.cache_read_tokens), 0) as cache_read,
                    COALESCE(SUM(({fresh_input_detail}) + l.cache_creation_tokens + l.cache_read_tokens), 0) as cacheable
                FROM proxy_request_logs l
                LEFT JOIN providers p ON l.provider_id = p.id AND l.app_type = p.app_type
                {detail_where}
                GROUP BY l.provider_id, l.app_type
                UNION ALL
                SELECT r.provider_id, r.app_type,
                    {rollup_pname} as provider_name,
                    COALESCE(SUM(r.request_count), 0),
                    COALESCE(SUM({real_total_rollup}), 0),
                    COALESCE(SUM(CAST(r.total_cost_usd AS REAL)), 0),
                    COALESCE(SUM(r.success_count), 0),
                    COALESCE(SUM(r.avg_latency_ms * r.request_count), 0),
                    0,
                    0,
                    0,
                    0,
                    0,
                    0,
                    COALESCE(SUM(r.cache_read_tokens), 0),
                    COALESCE(SUM(({fresh_input_rollup}) + r.cache_creation_tokens + r.cache_read_tokens), 0)
                FROM usage_daily_rollups r
                LEFT JOIN providers p2 ON r.provider_id = p2.id AND r.app_type = p2.app_type
                {rollup_where}
                GROUP BY r.provider_id, r.app_type
            )
            GROUP BY provider_id, app_type
            ORDER BY total_cost DESC"
        );

        // 分组键用不会出现在 ID 里的 0x1F 拼接，和下面主查询的 (provider_id, app_type) 对上；
        // 与 get_model_stats 保持一致，通过 filter.join("l", "p") 按需拼接 providers 表。
        let (first_token_ms, est_first_token_ms) = {
            let detail_refs: Vec<&dyn rusqlite::ToSql> =
                detail_params.iter().map(|p| p.as_ref()).collect();
            let detail_join = filter.join("l", "p");
            let from_sql = format!("FROM proxy_request_logs l {detail_join}");
            first_token_medians(
                &conn,
                MedianKey::Pair("l.provider_id", "l.app_type"),
                &from_sql,
                &detail_where,
                &detail_refs,
            )?
        };

        let mut stmt = conn.prepare(&sql)?;
        let mut params: Vec<Box<dyn rusqlite::ToSql>> = detail_params;
        params.extend(rollup_params);
        let param_refs: Vec<&dyn rusqlite::ToSql> = params.iter().map(|p| p.as_ref()).collect();
        let row_mapper = |row: &rusqlite::Row| {
            let request_count: i64 = row.get(3)?;
            let provider_id: String = row.get(0)?;
            let app_type: String = row.get(1)?;
            let key = format!("{provider_id}\u{1f}{app_type}");
            let first_token_median_ms = first_token_ms.get(&key).copied();
            let est_first_token_median_ms = est_first_token_ms.get(&key).copied();
            let success_count: i64 = row.get(6)?;
            let success_rate = if request_count > 0 {
                (success_count as f32 / request_count as f32) * 100.0
            } else {
                0.0
            };

            let (est_speed_output_tokens, est_speed_duration_ms) =
                EstimatedSpeedSums::from_row(row, 10)?.totals();

            Ok(ProviderStats {
                provider_id,
                app_type,
                provider_name: row.get(2)?,
                request_count: request_count as u64,
                total_tokens: row.get::<_, i64>(4)? as u64,
                total_cost: format!("{:.6}", row.get::<_, f64>(5)?),
                success_rate,
                avg_latency_ms: row.get::<_, f64>(7)? as u64,
                cache_read_tokens: row.get::<_, i64>(14)?.max(0) as u64,
                cacheable_input_tokens: row.get::<_, i64>(15)?.max(0) as u64,
                speed_output_tokens: row.get::<_, i64>(8)?.max(0) as u64,
                speed_generation_ms: row.get::<_, i64>(9)?.max(0) as u64,
                est_speed_output_tokens,
                est_speed_duration_ms,
                first_token_median_ms,
                est_first_token_median_ms,
            })
        };

        let rows = stmt.query_map(param_refs.as_slice(), row_mapper)?;

        let mut stats = Vec::new();
        for row in rows {
            stats.push(row?);
        }

        Ok(stats)
    }

    /// 获取模型统计
    pub fn get_model_stats(
        &self,
        start_date: Option<i64>,
        end_date: Option<i64>,
        app_type: Option<&str>,
        provider_name: Option<&str>,
        model: Option<&str>,
    ) -> Result<Vec<ModelStats>, AppError> {
        let conn = lock_conn!(self.conn);

        let filter = UsageFilter {
            app_type,
            provider_name,
            model,
            pricing: OnceCell::new(),
        };
        let (detail_where, detail_params) = filter
            .detail_where(&conn, start_date, end_date)?
            .into_where();
        let detail_join = filter.join("l", "p");

        let rollup_bounds = compute_rollup_date_bounds(start_date, end_date)?;
        let (rollup_where, rollup_params) =
            filter.rollup_where(&conn, &rollup_bounds)?.into_where();
        let rollup_join = filter.join("r", "p2");

        // UNION detail logs + rollup data
        //
        // 分组键用「有效计价模型」：pricing_model 非空时优先（成本就是按它的
        // 定价算的，金额与定价表自洽），NULL/'' 回落 model。默认 response 计价
        // 模式下两者相同，行为不变；request 模式 + 路由接管下，钱挂在实际计价
        // 基准名下，而不是上游回显/客户端别名名下。
        let real_total_detail = real_total_tokens_sql("l");
        let real_total_rollup = real_total_tokens_sql("r");
        let detail_model = effective_model_sql("l");
        let rollup_model = effective_model_sql("r");
        // 空串表示 Codex 无速度加价；NULL 留给其他应用及没有计时的日汇总。
        // 和 with_legacy_pricing_tier 一样，仅旧 Codex 会话能从 ×2 推断 Fast。
        // 路由的倍率可能来自供应商。先按标签分组，避免再扫描一遍明细。
        let source = data_source_expr("l");
        let speed_ok = speed_eligible_sql("l");
        let est_columns = EstimatedSpeedSums::columns_sql("l");
        let fresh_input_detail = fresh_input_sql("l");
        let fresh_input_rollup = fresh_input_sql("r");
        let sql = format!(
            "SELECT
                model,
                SUM(request_count) as request_count,
                SUM(total_tokens) as total_tokens,
                SUM(total_cost) as total_cost,
                SUM(success_count) as success_count,
                SUM(speed_output) as speed_output,
                SUM(speed_gen_ms) as speed_gen_ms,
                SUM(est_output) as est_output,
                SUM(est_ms) as est_ms,
                SUM(est_gen_output) as est_gen_output,
                SUM(est_gen_ms) as est_gen_ms,
                SUM(cache_read) as cache_read,
                SUM(cacheable) as cacheable,
                codex_tier
            FROM (
                SELECT {detail_model} as model,
                    COUNT(*) as request_count,
                    COALESCE(SUM({real_total_detail}), 0) as total_tokens,
                    COALESCE(SUM(CAST(l.total_cost_usd AS REAL)), 0) as total_cost,
                    COALESCE(SUM(CASE WHEN l.status_code >= 200 AND l.status_code < 300 THEN 1 ELSE 0 END), 0) as success_count,
                    COALESCE(SUM(CASE WHEN {speed_ok} THEN l.output_tokens ELSE 0 END), 0) as speed_output,
                    COALESCE(SUM(CASE WHEN {speed_ok} THEN l.latency_ms - l.first_token_ms ELSE 0 END), 0) as speed_gen_ms,
                    {est_columns},
                    COALESCE(SUM(l.cache_read_tokens), 0) as cache_read,
                    COALESCE(SUM(({fresh_input_detail}) + l.cache_creation_tokens + l.cache_read_tokens), 0) as cacheable,
                    CASE WHEN l.app_type = 'codex' THEN
                        COALESCE(l.pricing_tier, CASE WHEN {source} = 'codex_session'
                            AND CAST(l.cost_multiplier AS REAL) = 2 THEN 'fast' ELSE '' END)
                    END AS codex_tier
                FROM proxy_request_logs l
                {detail_join}
                {detail_where}
                GROUP BY {detail_model}, codex_tier
                UNION ALL
                SELECT {rollup_model},
                    COALESCE(SUM(r.request_count), 0),
                    COALESCE(SUM({real_total_rollup}), 0),
                    COALESCE(SUM(CAST(r.total_cost_usd AS REAL)), 0),
                    COALESCE(SUM(r.success_count), 0),
                    0,
                    0,
                    0,
                    0,
                    0,
                    0,
                    COALESCE(SUM(r.cache_read_tokens), 0),
                    COALESCE(SUM(({fresh_input_rollup}) + r.cache_creation_tokens + r.cache_read_tokens), 0),
                    NULL
                FROM usage_daily_rollups r
                {rollup_join}
                {rollup_where}
                GROUP BY {rollup_model}
            )
            GROUP BY model, codex_tier
            ORDER BY total_cost DESC"
        );

        let mut stmt = conn.prepare(&sql)?;
        let mut params: Vec<&dyn rusqlite::ToSql> =
            detail_params.iter().map(|p| p.as_ref()).collect();
        params.extend(rollup_params.iter().map(|p| p.as_ref()));
        let rows = stmt.query_map(params.as_slice(), |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, i64>(1)?.max(0) as u64,
                row.get::<_, i64>(2)?.max(0) as u64,
                row.get::<_, f64>(3)?,
                row.get::<_, i64>(4)?.max(0) as u64,
                row.get::<_, i64>(5)?.max(0) as u64,
                row.get::<_, i64>(6)?.max(0) as u64,
                EstimatedSpeedSums::from_row(row, 7)?,
                row.get::<_, i64>(11)?.max(0) as u64,
                row.get::<_, i64>(12)?.max(0) as u64,
                row.get::<_, Option<String>>(13)?,
            ))
        })?;
        let mut grouped: HashMap<String, (ModelStats, ModelSpeedSums, f64, u64)> = HashMap::new();
        let mut model_cases = Vec::new();
        for row in rows {
            let (
                raw,
                count,
                tokens,
                cost,
                successes,
                output,
                ms,
                est_speed,
                cache_read,
                cacheable,
                label,
            ) = row?;
            let model = statistics_model_with(filter.pricing(&conn)?, &raw)?;
            if model != raw {
                // 来自数据库的模型名作为 SQL 字符串字面量使用。
                model_cases.push(format!(
                    "WHEN '{}' THEN '{}'",
                    raw.replace('\'', "''"),
                    model.replace('\'', "''")
                ));
            }
            let (stats, speeds, total_cost, success_count) =
                grouped.entry(model.clone()).or_insert_with(|| {
                    (
                        ModelStats {
                            model,
                            request_count: 0,
                            total_tokens: 0,
                            total_cost: String::new(),
                            avg_cost_per_request: String::new(),
                            success_rate: 0.0,
                            cache_read_tokens: 0,
                            cacheable_input_tokens: 0,
                            speed_output_tokens: 0,
                            speed_generation_ms: 0,
                            est_speed_output_tokens: 0,
                            est_speed_duration_ms: 0,
                            codex_speeds: BTreeMap::new(),
                            first_token_median_ms: None,
                            est_first_token_median_ms: None,
                        },
                        ModelSpeedSums::default(),
                        0.0,
                        0,
                    )
                });
            stats.request_count += count;
            stats.total_tokens += tokens;
            stats.cache_read_tokens += cache_read;
            stats.cacheable_input_tokens += cacheable;
            stats.speed_output_tokens += output;
            stats.speed_generation_ms += ms;
            // 几个原始模型名可能并成一行：先把两组都加完，最后再选用哪一组
            speeds.estimated.add(est_speed);
            if let Some(tier) = label.as_deref().and_then(SpeedTier::from_pricing_tier) {
                if (ms > 0 || est_speed.whole_ms > 0) && codex_pricing::supports_tiers(&raw) {
                    let (speed, estimates) = speeds.by_tier.entry(tier).or_default();
                    speed.speed_output_tokens += output;
                    speed.speed_generation_ms += ms;
                    estimates.add(est_speed);
                }
            }
            *total_cost += cost;
            *success_count += successes;
        }

        // 首字时间按合并后的全部样本取中位数，不能平均各档位的中位数。
        let median_model = if model_cases.is_empty() {
            detail_model
        } else {
            model_cases.sort_unstable();
            model_cases.dedup();
            format!(
                "CASE {detail_model} {} ELSE {detail_model} END",
                model_cases.join(" ")
            )
        };
        let detail_refs: Vec<&dyn rusqlite::ToSql> =
            detail_params.iter().map(|p| p.as_ref()).collect();
        let from_sql = format!("FROM proxy_request_logs l {detail_join}");
        let (first_token_ms, est_first_token_ms) = first_token_medians(
            &conn,
            MedianKey::Single(&median_model),
            &from_sql,
            &detail_where,
            &detail_refs,
        )?;
        let mut stats: Vec<_> = grouped
            .into_values()
            .map(|(mut stat, speeds, cost, successes)| {
                (stat.est_speed_output_tokens, stat.est_speed_duration_ms) =
                    speeds.estimated.totals();
                for (tier, (mut speed, estimates)) in speeds.by_tier {
                    (speed.est_speed_output_tokens, speed.est_speed_duration_ms) =
                        estimates.totals();
                    stat.codex_speeds.insert(tier, speed);
                }
                stat.total_cost = format!("{cost:.6}");
                if stat.request_count > 0 {
                    stat.avg_cost_per_request = format!("{:.6}", cost / stat.request_count as f64);
                    stat.success_rate = successes as f32 / stat.request_count as f32 * 100.0;
                } else {
                    stat.avg_cost_per_request = "0.000000".to_string();
                }
                stat.first_token_median_ms = first_token_ms.get(&stat.model).copied();
                stat.est_first_token_median_ms = est_first_token_ms.get(&stat.model).copied();
                (stat, cost)
            })
            .collect();
        stats.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.model.cmp(&b.0.model)));
        let stats = stats.into_iter().map(|(stat, _)| stat).collect();

        Ok(stats)
    }

    /// 获取请求日志列表（分页）
    pub fn get_request_logs(
        &self,
        filters: &LogFilters,
        page: u32,
        page_size: u32,
    ) -> Result<PaginatedLogs, AppError> {
        let conn = lock_conn!(self.conn);

        let conditions = build_request_log_conditions(&conn, filters)?;
        let (where_clause, mut params) = conditions.into_where();

        // 获取总数
        let count_sql = format!(
            "SELECT COUNT(*) FROM proxy_request_logs l
             LEFT JOIN providers p ON l.provider_id = p.id AND l.app_type = p.app_type
             {where_clause}"
        );
        let mut count_cache = lock_conn!(self.log_count_cache);
        let total: u32 = match cached_log_count(&count_cache, &conn, filters)? {
            Some(total) => total,
            None => {
                let count_params: Vec<&dyn rusqlite::ToSql> =
                    params.iter().map(|p| p.as_ref()).collect();
                let total = conn.query_row(&count_sql, count_params.as_slice(), |row| {
                    row.get::<_, i64>(0).map(|v| v as u32)
                })?;
                *count_cache = Some(LogCountCache {
                    key: log_count_cache_key(filters),
                    end_date: filters.end_date,
                    changes: connection_total_changes(&conn)?,
                    computed_at: std::time::Instant::now(),
                    total,
                });
                total
            }
        };
        drop(count_cache);

        // 获取数据
        let offset = page * page_size;
        params.push(Box::new(page_size as i64));
        params.push(Box::new(offset as i64));

        let logs_pname = provider_name_coalesce("l", "p");
        let logs_fresh_input = fresh_input_sql("l");
        let sql = format!(
            "SELECT l.request_id, l.provider_id, {logs_pname} as provider_name, l.app_type, l.model,
                    l.request_model, l.cost_multiplier,
                    l.input_tokens, l.output_tokens, l.cache_read_tokens, l.cache_creation_tokens,
                    l.input_cost_usd, l.output_cost_usd, l.cache_read_cost_usd, l.cache_creation_cost_usd, l.total_cost_usd,
                    l.is_streaming, l.latency_ms, l.first_token_ms, l.duration_ms,
                    l.status_code, l.error_message, l.created_at, l.data_source, l.pricing_model,
                    l.input_token_semantics, {logs_fresh_input} AS fresh_input_tokens,
                    l.reasoning_effort, l.pricing_tier
             FROM proxy_request_logs l
             LEFT JOIN providers p ON l.provider_id = p.id AND l.app_type = p.app_type
             {where_clause}
             ORDER BY l.created_at DESC
             LIMIT ? OFFSET ?"
        );

        let mut stmt = conn.prepare(&sql)?;
        let params_refs: Vec<&dyn rusqlite::ToSql> = params.iter().map(|p| p.as_ref()).collect();
        let rows = stmt.query_map(params_refs.as_slice(), row_to_request_log_detail)?;

        let mut logs = Vec::new();
        let mut pricing_cache = HashMap::new();

        for row in rows {
            let mut log = row?;
            Self::maybe_backfill_log_costs(&conn, &mut log, &mut pricing_cache)?;
            logs.push(log);
        }

        Ok(PaginatedLogs {
            data: logs,
            total,
            page,
            page_size,
        })
    }

    /// 导出用的请求日志总数（不分页，不走 30 秒列表总数缓存）。
    pub fn count_request_logs_for_export(&self, filters: &LogFilters) -> Result<u64, AppError> {
        let conn = lock_conn!(self.conn);
        let conditions = build_request_log_conditions(&conn, filters)?;
        let (where_clause, params) = conditions.into_where();
        let sql = format!(
            "SELECT COUNT(*) FROM proxy_request_logs l
             LEFT JOIN providers p ON l.provider_id = p.id AND l.app_type = p.app_type
             {where_clause}"
        );
        let refs: Vec<&dyn rusqlite::ToSql> = params.iter().map(|p| p.as_ref()).collect();
        let total: i64 = conn.query_row(&sql, refs.as_slice(), |row| row.get(0))?;
        Ok(total.max(0) as u64)
    }

    /// 逐行遍历导出用的请求日志（不分页、不写库）。
    ///
    /// 与 [`Self::get_request_logs`] 共用筛选、跨源去重与字段投影，保持导出与页面
    /// 同口径；但**不**调用会回填并写库的 `maybe_backfill_log_costs`，导出保持只读。
    pub fn visit_request_logs_for_export<F>(
        &self,
        filters: &LogFilters,
        mut visitor: F,
    ) -> Result<u64, AppError>
    where
        F: FnMut(RequestLogDetail) -> Result<(), AppError>,
    {
        const BATCH_SIZE: usize = 1_000;
        // 跨源去重要扫一遍整个范围，所以只在取编号时做一次；之后按主键分批取明细。
        // 每批取完立刻释放全局连接锁，在锁外完成格式化与写盘。
        let request_ids: Vec<String> = {
            let conn = lock_conn!(self.conn);
            let (where_clause, params) = build_request_log_conditions(&conn, filters)?.into_where();
            let mut stmt = conn.prepare(&format!(
                "SELECT l.request_id FROM proxy_request_logs l
                 LEFT JOIN providers p ON l.provider_id = p.id AND l.app_type = p.app_type
                 {where_clause}
                 ORDER BY l.created_at DESC, l.request_id DESC"
            ))?;
            let refs: Vec<&dyn rusqlite::ToSql> = params.iter().map(|p| p.as_ref()).collect();
            let rows = stmt.query_map(refs.as_slice(), |row| row.get(0))?;
            rows.collect::<Result<_, _>>()?
        };
        let pname = provider_name_coalesce("l", "p");
        let fresh_input = fresh_input_sql("l");
        let batch_sql = format!(
            "SELECT l.request_id, l.provider_id, {pname} as provider_name, l.app_type, l.model,
                    l.request_model, l.cost_multiplier,
                    l.input_tokens, l.output_tokens, l.cache_read_tokens, l.cache_creation_tokens,
                    l.input_cost_usd, l.output_cost_usd, l.cache_read_cost_usd, l.cache_creation_cost_usd, l.total_cost_usd,
                    l.is_streaming, l.latency_ms, l.first_token_ms, l.duration_ms,
                    l.status_code, l.error_message, l.created_at, l.data_source, l.pricing_model,
                    l.input_token_semantics, {fresh_input} AS fresh_input_tokens,
                    l.reasoning_effort, l.pricing_tier
             FROM proxy_request_logs l
             LEFT JOIN providers p ON l.provider_id = p.id AND l.app_type = p.app_type
             WHERE l.request_id IN (SELECT value FROM json_each(?1))
             ORDER BY l.created_at DESC, l.request_id DESC"
        );
        let mut count = 0u64;
        for ids in request_ids.chunks(BATCH_SIZE) {
            let ids = serde_json::to_string(ids)
                .map_err(|error| AppError::Database(format!("序列化请求编号失败: {error}")))?;
            let batch: Vec<RequestLogDetail> = {
                let conn = lock_conn!(self.conn);
                let mut stmt = conn.prepare_cached(&batch_sql)?;
                let rows = stmt.query_map([ids], row_to_request_log_detail)?;
                rows.collect::<Result<_, _>>()?
            };
            for log in batch {
                visitor(log)?;
                count += 1;
            }
        }
        Ok(count)
    }

    /// 获取单个请求详情
    pub fn get_request_detail(
        &self,
        request_id: &str,
    ) -> Result<Option<RequestLogDetail>, AppError> {
        let conn = lock_conn!(self.conn);

        let detail_pname = provider_name_coalesce("l", "p");
        let detail_fresh_input = fresh_input_sql("l");
        let detail_sql = format!(
            "SELECT l.request_id, l.provider_id, {detail_pname} as provider_name, l.app_type, l.model,
                    l.request_model, l.cost_multiplier,
                    l.input_tokens, l.output_tokens, l.cache_read_tokens, l.cache_creation_tokens,
                    l.input_cost_usd, l.output_cost_usd, l.cache_read_cost_usd, l.cache_creation_cost_usd, l.total_cost_usd,
                    l.is_streaming, l.latency_ms, l.first_token_ms, l.duration_ms,
                    l.status_code, l.error_message, l.created_at, l.data_source, l.pricing_model,
                    l.input_token_semantics, {detail_fresh_input} AS fresh_input_tokens,
                    l.reasoning_effort, l.pricing_tier
             FROM proxy_request_logs l
             LEFT JOIN providers p ON l.provider_id = p.id AND l.app_type = p.app_type
             WHERE l.request_id = ?"
        );
        let result = conn.query_row(&detail_sql, [request_id], row_to_request_log_detail);

        match result {
            Ok(mut detail) => {
                let mut pricing_cache = HashMap::new();
                Self::maybe_backfill_log_costs(&conn, &mut detail, &mut pricing_cache)?;
                Ok(Some(detail))
            }
            Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
            Err(e) => Err(AppError::Database(e.to_string())),
        }
    }
}

impl Database {
    /// Recalculate stored zero-cost usage rows once pricing becomes available.
    pub(crate) fn backfill_missing_usage_costs(&self) -> Result<u64, AppError> {
        let conn = lock_conn!(self.conn);
        Self::backfill_missing_usage_costs_on_conn(&conn, None)
    }

    /// 仅回填指定 model_id 相关的零成本行；用于单条定价更新后的精准回填。
    pub(crate) fn backfill_missing_usage_costs_for_model(
        &self,
        model_id: &str,
    ) -> Result<u64, AppError> {
        let conn = lock_conn!(self.conn);
        Self::backfill_missing_usage_costs_on_conn(&conn, Some(model_id))
    }

    pub(crate) fn backfill_missing_usage_costs_on_conn(
        conn: &Connection,
        only_model_id: Option<&str>,
    ) -> Result<u64, AppError> {
        let fresh_input = fresh_input_sql("");
        let columns = backfill_columns(&fresh_input);
        let base_sql = format!(
            "SELECT {columns}
             FROM proxy_request_logs
             WHERE CAST(total_cost_usd AS REAL) <= 0
               AND (input_tokens > 0 OR output_tokens > 0
                    OR cache_read_tokens > 0 OR cache_creation_tokens > 0)"
        );

        let mut logs = {
            let mut stmt = conn.prepare(&base_sql)?;
            let rows = stmt.query_map([], row_to_request_log_detail)?;
            rows.collect::<Result<Vec<_>, _>>()?
        };

        // 精准回填的行筛选必须与查价层共用 candidates 归一化：SQL 精确匹配会漏掉
        // 以原始别名落库的行（如 openrouter/anthropic/claude-sonnet-4.5:free），
        // 这些行查价时能归一化命中新定价，却在筛选层被挡掉，导致导入定价后
        // 历史成本要等下次全量回填才更新。误纳无害——查不到价的行会被跳过。
        if let Some(model_id) = only_model_id {
            let target = model_pricing_candidates(model_id);
            logs.retain(|log| log_pricing_scope_matches(log, &target));
        }

        if logs.is_empty() {
            return Ok(0);
        }

        let tx = conn
            .unchecked_transaction()
            .map_err(|e| AppError::Database(format!("启动用量成本回填事务失败: {e}")))?;

        let mut updated = 0u64;
        let mut pricing_cache = HashMap::new();
        for log in &mut logs {
            if Self::maybe_backfill_log_costs(&tx, log, &mut pricing_cache)? {
                updated += 1;
            }
        }
        tx.commit()
            .map_err(|e| AppError::Database(format!("提交用量成本回填事务失败: {e}")))?;

        if updated > 0 {
            log::info!("已回填 {updated} 条缺失的用量成本");
        }

        Ok(updated)
    }

    /// 尝试为单条 log 回填成本字段。返回是否实际写入（true=已 UPDATE，false=跳过）。
    fn maybe_backfill_log_costs(
        conn: &Connection,
        log: &mut RequestLogDetail,
        pricing_cache: &mut HashMap<String, ModelPricing>,
    ) -> Result<bool, AppError> {
        let existing_cost = rust_decimal::Decimal::from_str(&log.total_cost_usd)
            .unwrap_or(rust_decimal::Decimal::ZERO);
        let has_cost = existing_cost > rust_decimal::Decimal::ZERO;
        let has_usage = log.input_tokens > 0
            || log.output_tokens > 0
            || log.cache_read_tokens > 0
            || log.cache_creation_tokens > 0;

        if has_cost || !has_usage {
            return Ok(false);
        }

        let multiplier =
            rust_decimal::Decimal::from_str(&log.cost_multiplier).unwrap_or_else(|e| {
                log::warn!(
                    "历史用量倍率解析失败 request_id={}: {} - {e}",
                    log.request_id,
                    log.cost_multiplier
                );
                rust_decimal::Decimal::ONE
            });
        // 倍率为 0 的行总价本来就是 0，不是缺价：回填只会重写分项费用、每次读日志都 UPDATE 一遍。
        if multiplier.is_zero() {
            return Ok(false);
        }

        // 单价全为 0（免费模型）时算出来仍是 0，写回去下次照样当缺价，只是白白 UPDATE。
        match Self::reprice_log(conn, log, multiplier, pricing_cache)? {
            Some(total) if !total.is_zero() => {}
            _ => return Ok(false),
        }
        Self::store_log_costs(conn, log)?;
        Ok(true)
    }

    /// 会话日志刚写入或补全的一行，供应商分峰谷时按这次请求所在的时段重算费用，并记下是哪
    /// 一档。各个导入器都按价格表原价入库，入库后调一次这里；客户端自己报了费用的行不要调。
    ///
    /// 已经有档位的行（补全流式中间值）沿用原来那档，不重新判断。调用方持有连接锁。
    ///
    /// - `provider`：日志里记着、但没有写进 `provider_id` 列的供应商
    /// - `started_at`：请求开始的时间（Unix 秒）；`created_at` 记的是结束时间时传 `None`，
    ///   用它减去耗时
    pub(crate) fn apply_session_peak_pricing(
        conn: &Connection,
        request_id: &str,
        model: &str,
        provider: Option<&str>,
        started_at: Option<i64>,
    ) -> Result<(), AppError> {
        if !peak_pricing::has_peak_hours(model) {
            return Ok(());
        }
        let fresh_input = fresh_input_sql("");
        let log = conn
            .prepare_cached(&format!(
                "SELECT {} FROM proxy_request_logs
                 WHERE request_id = ?1 AND data_source <> 'proxy'",
                backfill_columns(&fresh_input)
            ))?
            .query_row([request_id], row_to_request_log_detail)
            .optional()?;
        let Some(mut log) = log else {
            return Ok(());
        };
        let tier = match PeakTier::parse(log.pricing_tier.as_deref()) {
            Some(tier) => tier,
            None => {
                let started_at =
                    started_at.unwrap_or(log.created_at - (log.latency_ms / 1000) as i64);
                let provider = provider.unwrap_or(&log.provider_id);
                match peak_pricing::session_tier(conn, &log.app_type, provider, model, started_at)?
                {
                    Some(tier) => tier,
                    None => return Ok(()),
                }
            }
        };
        log.pricing_tier = Some(tier.as_str().to_string());
        let multiplier = rust_decimal::Decimal::from_str(&log.cost_multiplier)
            .unwrap_or(rust_decimal::Decimal::ONE);
        // 查不到价格也要记下档位：以后补上价格，回填按它重算
        Self::reprice_log(conn, &mut log, multiplier, &mut HashMap::new())?;
        Self::store_log_costs(conn, &log)
    }

    /// 会话日志里先按 unknown 入库、后来才查到模型的一行：按这个模型补算费用，分峰谷的
    /// 供应商同时记下档位。客户端自己报了费用的行不要调。
    pub(crate) fn price_recovered_session_log(
        conn: &Connection,
        request_id: &str,
        model: &str,
        started_at: i64,
    ) -> Result<(), AppError> {
        Self::apply_session_peak_pricing(conn, request_id, model, None, Some(started_at))?;
        let fresh_input = fresh_input_sql("");
        let log = conn
            .prepare_cached(&format!(
                "SELECT {} FROM proxy_request_logs WHERE request_id = ?1",
                backfill_columns(&fresh_input)
            ))?
            .query_row([request_id], row_to_request_log_detail)
            .optional()?;
        if let Some(mut log) = log {
            Self::maybe_backfill_log_costs(conn, &mut log, &mut HashMap::new())?;
        }
        Ok(())
    }

    /// 按价格表和这一行的档位重算五项费用，写进 `log`；查不到价格返回 `None`。
    fn reprice_log(
        conn: &Connection,
        log: &mut RequestLogDetail,
        multiplier: rust_decimal::Decimal,
        pricing_cache: &mut HashMap<String, ModelPricing>,
    ) -> Result<Option<rust_decimal::Decimal>, AppError> {
        let Some(mut pricing) = Self::get_log_model_pricing_cached(conn, pricing_cache, log)?
        else {
            return Ok(None);
        };

        let million = rust_decimal::Decimal::from(1_000_000u64);

        let model = log
            .pricing_model
            .as_deref()
            .filter(|m| !is_placeholder_pricing_model(m))
            .unwrap_or_else(|| {
                if is_placeholder_pricing_model(&log.model) {
                    log.request_model.as_deref().unwrap_or(&log.model)
                } else {
                    &log.model
                }
            });
        crate::proxy::usage::codex_pricing::adjust_context(
            &mut pricing,
            &log.app_type,
            model,
            log.input_tokens,
        );
        if let Some(tier) = PeakTier::parse(log.pricing_tier.as_deref()) {
            peak_pricing::adjust(&mut pricing, model, tier);
        }

        // 与 CostCalculator::calculate_for_app 保持一致的计算逻辑：
        // 1. 历史 cache-inclusive 行只包含 cache read；新 total 行还包含 cache write。
        // 2. Claude/Anthropic 的 input_tokens 已经是 fresh input，不能再次扣减
        // 3. 各项成本是基础成本（不含倍率），倍率只作用于最终总价
        let cache_inclusive_app =
            crate::services::sql_helpers::is_cache_inclusive_app(log.app_type.as_str());
        let billable_input_tokens =
            if !cache_inclusive_app || log.input_token_semantics == INPUT_TOKEN_SEMANTICS_FRESH {
                log.input_tokens as u64
            } else if log.input_token_semantics == INPUT_TOKEN_SEMANTICS_TOTAL {
                (log.input_tokens as u64)
                    .saturating_sub(log.cache_read_tokens as u64)
                    .saturating_sub(log.cache_creation_tokens as u64)
            } else {
                // v12 and earlier: input included cache reads but excluded cache writes.
                (log.input_tokens as u64).saturating_sub(log.cache_read_tokens as u64)
            };
        let input_cost = rust_decimal::Decimal::from(billable_input_tokens)
            * pricing.input_cost_per_million
            / million;
        let output_cost = rust_decimal::Decimal::from(log.output_tokens as u64)
            * pricing.output_cost_per_million
            / million;
        let cache_read_cost = rust_decimal::Decimal::from(log.cache_read_tokens as u64)
            * pricing.cache_read_cost_per_million
            / million;
        let cache_creation_cost = rust_decimal::Decimal::from(log.cache_creation_tokens as u64)
            * pricing.cache_creation_cost_per_million
            / million;
        // 总成本 = 基础成本之和 × 倍率
        let base_total = input_cost + output_cost + cache_read_cost + cache_creation_cost;
        let total_cost = base_total * multiplier;

        // 至少 6 位小数、不截断：只存 6 位会把极小额（几个 token、低倍率）写成 0，
        // 下次读取又被当成缺价重算。界面显示时再舍入。
        fn cost_string(value: rust_decimal::Decimal) -> String {
            let value = value.normalize();
            if value.scale() < 6 {
                format!("{value:.6}")
            } else {
                value.to_string()
            }
        }
        log.input_cost_usd = cost_string(input_cost);
        log.output_cost_usd = cost_string(output_cost);
        log.cache_read_cost_usd = cost_string(cache_read_cost);
        log.cache_creation_cost_usd = cost_string(cache_creation_cost);
        log.total_cost_usd = cost_string(total_cost);
        Ok(Some(total_cost))
    }

    fn store_log_costs(conn: &Connection, log: &RequestLogDetail) -> Result<(), AppError> {
        conn.execute(
            "UPDATE proxy_request_logs
             SET input_cost_usd = ?1,
                 output_cost_usd = ?2,
                 cache_read_cost_usd = ?3,
                 cache_creation_cost_usd = ?4,
                 total_cost_usd = ?5,
                 pricing_tier = ?6
             WHERE request_id = ?7",
            params![
                log.input_cost_usd,
                log.output_cost_usd,
                log.cache_read_cost_usd,
                log.cache_creation_cost_usd,
                log.total_cost_usd,
                log.pricing_tier,
                log.request_id
            ],
        )
        .map_err(|e| AppError::Database(format!("更新请求成本失败: {e}")))?;
        Ok(())
    }

    fn get_model_pricing_cached(
        conn: &Connection,
        cache: &mut HashMap<String, ModelPricing>,
        model: &str,
    ) -> Result<Option<ModelPricing>, AppError> {
        if let Some(info) = cache.get(model) {
            return Ok(Some(info.clone()));
        }

        let row = find_model_pricing_row(conn, model)?;
        let Some((input, output, cache_read, cache_creation)) = row else {
            return Ok(None);
        };

        let pricing = ModelPricing {
            input_cost_per_million: rust_decimal::Decimal::from_str(&input)
                .map_err(|e| AppError::Database(format!("解析输入价格失败: {e}")))?,
            output_cost_per_million: rust_decimal::Decimal::from_str(&output)
                .map_err(|e| AppError::Database(format!("解析输出价格失败: {e}")))?,
            cache_read_cost_per_million: rust_decimal::Decimal::from_str(&cache_read)
                .map_err(|e| AppError::Database(format!("解析缓存读取价格失败: {e}")))?,
            cache_creation_cost_per_million: rust_decimal::Decimal::from_str(&cache_creation)
                .map_err(|e| AppError::Database(format!("解析缓存写入价格失败: {e}")))?,
        };

        cache.insert(model.to_string(), pricing.clone());
        Ok(Some(pricing))
    }

    fn get_log_model_pricing_cached(
        conn: &Connection,
        cache: &mut HashMap<String, ModelPricing>,
        log: &RequestLogDetail,
    ) -> Result<Option<ModelPricing>, AppError> {
        // 写入时的计价基准已落库（v11+）：回填只按它重算，找不到就保持 0 成本
        // 等补价。不能换用 model/request_model 猜——路由接管 + request 计价模式下
        // 三者可能各不相同（model=上游回显、request_model=客户端别名、
        // pricing_model=实际出站模型），换基准会按错误价格永久固化。
        // 占位符（"" = 未计价错误行 / "unknown"）视同缺失，走历史行逻辑。
        if let Some(pricing_model) = log
            .pricing_model
            .as_deref()
            .filter(|pm| !is_placeholder_pricing_model(pm))
        {
            return Self::get_model_pricing_cached(conn, cache, pricing_model);
        }

        if let Some(pricing) = Self::get_model_pricing_cached(conn, cache, &log.model)? {
            return Ok(Some(pricing));
        }

        // 仅当 model 列是占位符（解析失败留下的 ""/"unknown" 等）时才回退到
        // request_model 定价。model 是真实模型名但缺定价时必须保持 0 成本等待
        // 补价：路由接管下 request_model 是客户端别名（如 claude-sonnet-4-6），
        // 按别名回填会把真实上游模型的 tokens 按错误价格永久固化（行一旦有成本
        // 就不再进入回填范围）。
        if !is_placeholder_pricing_model(&log.model) {
            return Ok(None);
        }

        let Some(request_model) = log.request_model.as_deref() else {
            return Ok(None);
        };
        if request_model == log.model {
            return Ok(None);
        }

        Self::get_model_pricing_cached(conn, cache, request_model)
    }
}

pub(crate) fn find_model_pricing(conn: &Connection, model_id: &str) -> Option<ModelPricing> {
    find_model_pricing_row(conn, model_id)
        .ok()
        .flatten()
        .and_then(|(input, output, cache_read, cache_creation)| {
            ModelPricing::from_strings(&input, &output, &cache_read, &cache_creation).ok()
        })
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct PricingCandidate {
    model_id: String,
    allow_prefix_match: bool,
}

/// 直接定价查询：只认精确匹配及命名空间/版本/日期/点号标准化后的精确匹配，
/// 不走推理档位回退，也不走 `LIKE 'base-%'` 前缀匹配，避免缺失基础定价时借用邻近档位价格。
/// 也不查点号 Claude 别名：主查价里别名排在前缀之后，这里没有前缀层，查了会和实际计费的基础价不一致。
fn find_direct_model_pricing_row(
    conn: &impl PricingLookup,
    model_id: &str,
) -> Result<Option<(String, String, String, String)>, AppError> {
    let cleaned = clean_model_id_for_pricing(model_id);
    if let Some(raw) = raw_exact_pricing_model_id(model_id) {
        if raw != cleaned {
            if let Some(row) = conn.exact(&raw)? {
                return Ok(Some(row));
            }
        }
    }
    if is_placeholder_pricing_model(&cleaned) {
        return Ok(None);
    }

    let mut candidates = Vec::new();
    let mut queue = VecDeque::from([cleaned]);
    while let Some(candidate) = queue.pop_front() {
        if candidate.is_empty() || candidates.iter().any(|existing| existing == &candidate) {
            continue;
        }
        candidates.push(candidate.clone());
        if let Some(stripped) = strip_known_model_namespace(&candidate) {
            queue.push_back(stripped);
        }
        if let Some(stripped) = strip_claude_desktop_non_anthropic_prefix(&candidate) {
            queue.push_back(stripped);
        }
        if let Some(stripped) = strip_bedrock_model_version_suffix(&candidate) {
            queue.push_back(stripped);
        }
        if candidate.starts_with("claude-")
            && candidate.contains('.')
            && strip_claude_desktop_non_anthropic_prefix(&candidate).is_none()
        {
            queue.push_back(candidate.replace('.', "-"));
        }
        if let Some(stripped) = strip_model_date_suffix(&candidate) {
            queue.push_back(stripped);
        }
    }

    for candidate in &candidates {
        if let Some(row) = conn.exact(candidate)? {
            return Ok(Some(row));
        }
    }

    Ok(None)
}

pub(crate) fn find_model_pricing_row(
    conn: &Connection,
    model: &str,
) -> Result<Option<PricingRow>, AppError> {
    lookup_model_pricing(conn, model)
}

#[cfg(test)]
fn statistics_model(conn: &Connection, model: &str) -> Result<String, AppError> {
    statistics_model_with(conn, model)
}

fn lookup_model_pricing(
    conn: &impl PricingLookup,
    model_id: &str,
) -> Result<Option<(String, String, String, String)>, AppError> {
    let candidates = model_pricing_candidates(model_id);
    if candidates.is_empty() {
        return Ok(None);
    }

    for candidate in &candidates {
        if let Some(row) = conn.exact(&candidate.model_id)? {
            return Ok(Some(row));
        }
    }

    for candidate in &candidates {
        if candidate.allow_prefix_match && should_try_pricing_prefix_match(&candidate.model_id) {
            if let Some(row) = conn.prefix(&candidate.model_id)? {
                return Ok(Some(row));
            }
        }
    }

    for candidate in &candidates {
        if let Some(row) = conn.dotted_claude_alias(&candidate.model_id)? {
            return Ok(Some(row));
        }
    }

    // Volcengine / BytePlus spell version dots as dashes (`kimi-k3-2-flash`,
    // `glm-5-4-261123`). Last, so rows stored under the dashed spelling (imported from
    // models.dev or added by hand) keep pricing whatever they already match; exact-only,
    // so a missing dotted row never borrows a sibling's price.
    for candidate in &candidates {
        if let Some(dotted) = dashed_version_dot(&candidate.model_id) {
            if let Some(row) = conn.exact(&dotted)? {
                return Ok(Some(row));
            }
        }
    }

    Ok(None)
}

/// 精准回填的行筛选：log 的任一模型字段归一化后与目标模型的 candidates 相交，
/// 或可按查价层的前缀规则命中目标，即视为相关。镜像 find_model_pricing_row 的
/// 匹配语义，宁可误纳（后续查价会兜底）不可漏筛。
fn log_pricing_scope_matches(
    log: &RequestLogDetail,
    target_candidates: &[PricingCandidate],
) -> bool {
    [
        Some(log.model.as_str()),
        log.request_model.as_deref(),
        log.pricing_model.as_deref(),
    ]
    .into_iter()
    .flatten()
    .any(|field| {
        model_pricing_candidates(field).iter().any(|candidate| {
            let dotted = dashed_version_dot(&candidate.model_id);
            target_candidates.iter().any(|target| {
                target.model_id == candidate.model_id
                    || dotted.as_deref() == Some(target.model_id.as_str())
                    || (candidate.allow_prefix_match
                        && should_try_pricing_prefix_match(&candidate.model_id)
                        && target
                            .model_id
                            .strip_prefix(candidate.model_id.as_str())
                            .is_some_and(|rest| rest.starts_with('-')))
            })
        })
    })
}

pub(crate) fn is_placeholder_pricing_model(model_id: &str) -> bool {
    let normalized = model_id.trim().to_ascii_lowercase();
    normalized.is_empty() || matches!(normalized.as_str(), "unknown" | "null" | "none")
}

type PricingRow = (String, String, String, String);

trait PricingLookup {
    fn exact(&self, model: &str) -> Result<Option<PricingRow>, AppError>;
    fn prefix(&self, model: &str) -> Result<Option<PricingRow>, AppError>;
    /// Exact match against a dotted Claude row's dashed alias; see
    /// [`dotted_claude_pricing_alias`].
    fn dotted_claude_alias(&self, model: &str) -> Result<Option<PricingRow>, AppError>;
}

impl PricingLookup for Connection {
    fn exact(&self, model: &str) -> Result<Option<PricingRow>, AppError> {
        query_model_pricing_exact(self, model)
    }
    fn prefix(&self, model: &str) -> Result<Option<PricingRow>, AppError> {
        query_model_pricing_prefix(self, model)
    }
    fn dotted_claude_alias(&self, model: &str) -> Result<Option<PricingRow>, AppError> {
        query_model_pricing_dotted_claude_alias(self, model)
    }
}

/// models.dev aggregators (OpenRouter, Kilo, Vercel, ...) spell Claude versions with a
/// dot (`claude-mythos-5.2`), and importing them keeps that spelling, while Anthropic and
/// Claude Code use dashes (`claude-mythos-5-2`). Such a row answers to its dashed form,
/// but only after every real exact and prefix match has failed, so it never replaces a
/// price that already matched. Only `claude-*`: a dot is the official spelling of
/// `gpt-5.2`, `gemini-2.5` and the non-Anthropic models Claude Desktop prefixes with
/// `claude-`, mirroring the dot rule in [`model_pricing_candidates`].
fn dotted_claude_pricing_alias(model_id: &str) -> Option<String> {
    let model_id = model_id.to_ascii_lowercase();
    (model_id.starts_with("claude-")
        && model_id.contains('.')
        && strip_claude_desktop_non_anthropic_prefix(&model_id).is_none())
    .then(|| model_id.replace('.', "-"))
}

/// A statistics request owns one immutable pricing snapshot. Every reasoning
/// suffix lookup is then a hash lookup, and subsequent requests see all edits,
/// imports and transaction rollbacks without a second invalidation protocol.
struct PricingCatalog {
    exact: HashMap<String, PricingRow>,
    prefixes: HashMap<String, PricingRow>,
    dotted_claude_aliases: HashMap<String, PricingRow>,
}

impl PricingCatalog {
    fn load(conn: &Connection) -> Result<Self, AppError> {
        let mut stmt = conn.prepare(
            "SELECT model_id, input_cost_per_million, output_cost_per_million,
            cache_read_cost_per_million, cache_creation_cost_per_million FROM model_pricing
            ORDER BY LENGTH(model_id), rowid",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                (
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, String>(4)?,
                ),
            ))
        })?;
        let mut catalog = Self {
            exact: HashMap::new(),
            prefixes: HashMap::new(),
            dotted_claude_aliases: HashMap::new(),
        };
        for row in rows {
            let (model, pricing) = row?;
            let model = model.to_ascii_lowercase();
            // Rows sharing an alias have the same length, so the first by rowid wins,
            // as in `query_model_pricing_dotted_claude_alias`.
            if let Some(alias) = dotted_claude_pricing_alias(&model) {
                catalog
                    .dotted_claude_aliases
                    .entry(alias)
                    .or_insert_with(|| pricing.clone());
            }
            for (at, _) in model.match_indices('-') {
                catalog
                    .prefixes
                    .entry(model[..at].to_string())
                    .or_insert_with(|| pricing.clone());
            }
            catalog.exact.entry(model).or_insert(pricing);
        }
        Ok(catalog)
    }
}

impl PricingLookup for PricingCatalog {
    fn exact(&self, model: &str) -> Result<Option<PricingRow>, AppError> {
        Ok(self.exact.get(&model.to_ascii_lowercase()).cloned())
    }
    fn prefix(&self, model: &str) -> Result<Option<PricingRow>, AppError> {
        Ok(self.prefixes.get(&model.to_ascii_lowercase()).cloned())
    }
    fn dotted_claude_alias(&self, model: &str) -> Result<Option<PricingRow>, AppError> {
        Ok(self
            .dotted_claude_aliases
            .get(&model.to_ascii_lowercase())
            .cloned())
    }
}

fn query_model_pricing_dotted_claude_alias(
    conn: &Connection,
    model_id: &str,
) -> Result<Option<PricingRow>, AppError> {
    let model_id = model_id.to_ascii_lowercase();
    if !model_id.starts_with("claude-") {
        return Ok(None);
    }
    let mut stmt = conn.prepare(
        "SELECT model_id, input_cost_per_million, output_cost_per_million,
                cache_read_cost_per_million, cache_creation_cost_per_million
         FROM model_pricing
         WHERE model_id LIKE 'claude-%' AND instr(model_id, '.') > 0
         ORDER BY rowid",
    )?;
    let rows = stmt.query_map([], |row| {
        Ok((
            row.get::<_, String>(0)?,
            (
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, String>(4)?,
            ),
        ))
    })?;
    for row in rows {
        let (row_model, pricing) = row?;
        if dotted_claude_pricing_alias(&row_model).as_deref() == Some(model_id.as_str()) {
            return Ok(Some(pricing));
        }
    }
    Ok(None)
}

fn query_model_pricing_exact(
    conn: &Connection,
    model_id: &str,
) -> Result<Option<(String, String, String, String)>, AppError> {
    conn.query_row(
        "SELECT input_cost_per_million, output_cost_per_million,
                cache_read_cost_per_million, cache_creation_cost_per_million
         FROM model_pricing
         WHERE model_id = ?1 COLLATE NOCASE ORDER BY rowid LIMIT 1",
        [model_id],
        |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
            ))
        },
    )
    .optional()
    .map_err(|e| AppError::Database(format!("查询模型定价失败: {e}")))
}

fn query_model_pricing_prefix(
    conn: &Connection,
    model_id: &str,
) -> Result<Option<(String, String, String, String)>, AppError> {
    let escaped = model_id
        .replace('\\', "\\\\")
        .replace('%', "\\%")
        .replace('_', "\\_");
    let pattern = format!("{escaped}-%");
    conn.query_row(
        "SELECT input_cost_per_million, output_cost_per_million,
                cache_read_cost_per_million, cache_creation_cost_per_million
         FROM model_pricing
         WHERE model_id LIKE ?1 ESCAPE '\\'
         ORDER BY LENGTH(model_id) ASC, rowid
         LIMIT 1",
        [pattern],
        |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
            ))
        },
    )
    .optional()
    .map_err(|e| AppError::Database(format!("查询模型前缀定价失败: {e}")))
}

fn model_pricing_candidates(model_id: &str) -> Vec<PricingCandidate> {
    let cleaned = clean_model_id_for_pricing(model_id);
    let mut candidates = Vec::new();
    if let Some(raw) = raw_exact_pricing_model_id(model_id) {
        if raw != cleaned {
            candidates.push(PricingCandidate {
                model_id: raw.clone(),
                allow_prefix_match: false,
            });
            if let Some(raw_base) = strip_reasoning_effort_suffix(&raw) {
                if !is_placeholder_pricing_model(&raw_base) && raw_base != cleaned {
                    candidates.push(PricingCandidate {
                        model_id: raw_base,
                        allow_prefix_match: false,
                    });
                }
            }
        }
    }
    if is_placeholder_pricing_model(&cleaned) {
        return candidates;
    }

    let mut queue = VecDeque::from([PricingCandidate {
        model_id: cleaned,
        allow_prefix_match: true,
    }]);
    // Some gateways shorten a vendor-named model behind the vendor namespace
    // (TokenPlus `minimax/m3.1-flash` for `minimax-m3.1-flash`). Cleaning drops the
    // namespace, so rejoin it as an exact-only fallback.
    if let Some(joined) = rejoin_vendor_shorthand(model_id) {
        queue.push_back(PricingCandidate {
            model_id: joined,
            allow_prefix_match: false,
        });
    }

    while let Some(candidate) = queue.pop_front() {
        let allow_prefix_match = candidate.allow_prefix_match;
        if !push_unique_candidate(&mut candidates, candidate.clone()) {
            continue;
        }
        let candidate = candidate.model_id;
        let push_derived = |queue: &mut VecDeque<PricingCandidate>, model_id: String| {
            queue.push_back(PricingCandidate {
                model_id,
                allow_prefix_match,
            });
        };

        if let Some(stripped) = strip_known_model_namespace(&candidate) {
            push_derived(&mut queue, stripped);
        }
        if let Some(stripped) = strip_claude_desktop_non_anthropic_prefix(&candidate) {
            push_derived(&mut queue, stripped);
        }
        if let Some(stripped) = strip_bedrock_model_version_suffix(&candidate) {
            push_derived(&mut queue, stripped);
        }
        if candidate.starts_with("claude-")
            && candidate.contains('.')
            && strip_claude_desktop_non_anthropic_prefix(&candidate).is_none()
        {
            push_derived(&mut queue, candidate.replace('.', "-"));
        }
        if let Some(stripped) = strip_model_date_suffix(&candidate) {
            push_derived(&mut queue, stripped);
        }
        if let Some(stripped) = strip_reasoning_effort_suffix(&candidate) {
            push_derived(&mut queue, stripped);
        }
        // Fireworks spells version dots as `p` (`accounts/fireworks/models/glm-5p3`,
        // `deepseek-v4p1-flash`); try the dotted name the pricing table uses. Exact-only,
        // so a missing dotted row never borrows a longer sibling's price by prefix.
        if let Some(dotted) = fireworks_version_dots(&candidate) {
            queue.push_back(PricingCandidate {
                model_id: dotted,
                allow_prefix_match: false,
            });
        }
        // AGY's built-in subagents (such as browser) and native generations report
        // Gemini Flash thinking-level endpoints as `gemini-<ver>-flash-tiered`.
        // Keep the raw ID and any exact custom price; otherwise fall back only to an
        // exact `gemini-<ver>-flash` row so missing base Flash models never prefix-match
        // sibling `gemini-<ver>-flash-lite` or custom sub-tier entries.
        if let Some(stripped) = strip_gemini_flash_tiered_suffix(&candidate) {
            queue.push_back(PricingCandidate {
                model_id: stripped,
                allow_prefix_match: false,
            });
        }
        // AGY's `flash` / `pro` subagents record `gemini-4-hydrogen-tiered-<effort>` and
        // `gemini-helium-tiered-<effort>`. FIFO keeps exact variant prices ahead of this
        // exact-only base estimate.
        if let Some(base) = known_tiered_base(&candidate) {
            queue.push_back(PricingCandidate {
                model_id: base.to_string(),
                allow_prefix_match: false,
            });
        }
        // AGY's "Gemini 4 Hydrogen (Orchestrator)" and per-step worker alias
        // `gemini-flash-worker-agy` are the same Hydrogen worker.
        // Keep the raw ID and any exact custom price; otherwise fall back only to an
        // exact `gemini-4-hydrogen` row.
        if matches!(
            candidate.as_str(),
            "gemini-4-hydrogen-orchestrator" | "gemini-flash-worker-agy"
        ) {
            queue.push_back(PricingCandidate {
                model_id: "gemini-4-hydrogen".to_string(),
                allow_prefix_match: false,
            });
        }
        // AGY records "Claude Opus 4.6 (Thinking)" as `claude-opus-4.6-thinking`. Extended
        // thinking is billed at the model's own rates, so price it exactly like the base
        // Claude ID, including the usual short-ID-to-dated-row match (Sonnet 4.5 only has a
        // dated row). Only Claude: other `-thinking` IDs (such as `kimi-k2-thinking`) are
        // separately priced models.
        if let Some(stripped) = strip_claude_thinking_suffix(&candidate) {
            push_derived(&mut queue, stripped);
        }
    }

    candidates
}

pub(crate) fn codex_pricing_model(model: &str) -> String {
    let model = clean_model_id_for_pricing(model);
    let model = strip_reasoning_effort_suffix(&model).unwrap_or(model);
    strip_model_date_suffix(&model).unwrap_or(model)
}

fn raw_exact_pricing_model_id(model_id: &str) -> Option<String> {
    let raw = model_id.trim().to_ascii_lowercase();
    (!is_placeholder_pricing_model(&raw)).then_some(raw)
}

fn clean_model_id_for_pricing(model_id: &str) -> String {
    let normalized = model_id
        .rsplit_once('/')
        .map_or(model_id, |(_, r)| r)
        .split(':')
        .next()
        .unwrap_or(model_id)
        .trim()
        .replace('@', "-")
        .to_ascii_lowercase();

    normalized
        .trim_end_matches(crate::claude_desktop_config::ONE_M_CONTEXT_MARKER)
        .trim()
        .to_string()
}

fn push_unique_candidate(
    candidates: &mut Vec<PricingCandidate>,
    candidate: PricingCandidate,
) -> bool {
    if candidate.model_id.is_empty() {
        return false;
    }
    if let Some(existing) = candidates
        .iter_mut()
        .find(|existing| existing.model_id == candidate.model_id)
    {
        if !existing.allow_prefix_match && candidate.allow_prefix_match {
            existing.allow_prefix_match = true;
            return true;
        }
        return false;
    }
    candidates.push(candidate);
    true
}

fn strip_known_model_namespace(model_id: &str) -> Option<String> {
    if let Some(pos) = model_id.rfind("claude-") {
        if pos > 0 {
            return Some(model_id[pos..].to_string());
        }
    }

    for marker in [
        "openai.",
        "anthropic.",
        "google.",
        "moonshot.",
        "moonshotai.",
        "bedrock.",
        "global.",
    ] {
        if let Some(stripped) = model_id.strip_prefix(marker) {
            return Some(stripped.to_string());
        }
    }

    None
}

fn strip_claude_desktop_non_anthropic_prefix(model_id: &str) -> Option<String> {
    const NON_ANTHROPIC_MARKERS: &[&str] = &[
        "abab",
        "ark-code",
        "arctic",
        "astron",
        "codex",
        "command-r",
        "deepseek",
        "doubao",
        "ernie",
        "gemini",
        "gemma",
        "glm",
        "gpt",
        "grok",
        "hermes",
        "hy3",
        "hunyuan",
        "jamba",
        "kimi",
        "lfm",
        "llama",
        "longcat",
        "mercury",
        "mimo",
        "minimax",
        "mistral",
        "mixtral",
        "moonshot",
        "nemotron",
        "nova-",
        "openai",
        "qianfan",
        "qwen",
        "seed-",
        "solar",
        "stepfun",
    ];

    let rest = model_id.strip_prefix("claude-")?;
    NON_ANTHROPIC_MARKERS
        .iter()
        .any(|marker| rest.starts_with(marker))
        .then(|| rest.to_string())
}

fn strip_bedrock_model_version_suffix(model_id: &str) -> Option<String> {
    let (base, suffix) = model_id.rsplit_once("-v")?;
    (!base.is_empty() && !suffix.is_empty() && suffix.chars().all(|c| c.is_ascii_digit()))
        .then(|| base.to_string())
}

fn strip_model_date_suffix(model_id: &str) -> Option<String> {
    let bytes = model_id.as_bytes();
    if bytes.len() > 11 {
        let start = bytes.len() - 11;
        let suffix = &bytes[start..];
        let is_iso_date = suffix[0] == b'-'
            && suffix[1..5].iter().all(|b| b.is_ascii_digit())
            && suffix[5] == b'-'
            && suffix[6..8].iter().all(|b| b.is_ascii_digit())
            && suffix[8] == b'-'
            && suffix[9..11].iter().all(|b| b.is_ascii_digit());
        if is_iso_date {
            return Some(model_id[..start].to_string());
        }
    }

    let (base, suffix) = model_id.rsplit_once('-')?;
    if base.is_empty() || !suffix.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    // 8 位 YYYYMMDD（如 -20250615；OpenAI / Claude / 通义千问等）。
    if suffix.len() == 8 {
        return Some(base.to_string());
    }
    // 6 位 YYMMDD（如 -260628；火山方舟 doubao-seed-*、部分国产厂商）。
    // 6 位比 8 位更易误伤非日期尾巴（如 -123456 的版本号），故额外校验
    // 月 01-12、日 01-31 才剥离；剥不动时退回 None 由上层精确匹配兜底。
    if suffix.len() == 6 {
        let month: u32 = suffix[2..4].parse().unwrap_or(0);
        let day: u32 = suffix[4..6].parse().unwrap_or(0);
        if (1..=12).contains(&month) && (1..=31).contains(&day) {
            return Some(base.to_string());
        }
    }
    None
}

const REASONING_EFFORT_SUFFIXES: &[&str] = &["-minimal", "-low", "-medium", "-high", "-xhigh"];

fn strip_ascii_case_insensitive_suffix<'a>(s: &'a str, suffix: &str) -> Option<&'a str> {
    if s.len() <= suffix.len() {
        return None;
    }
    let split = s.len() - suffix.len();
    if !s.is_char_boundary(split) {
        return None;
    }
    s[split..]
        .eq_ignore_ascii_case(suffix)
        .then_some(&s[..split])
}

fn strip_reasoning_effort_suffix(model_id: &str) -> Option<String> {
    for suffix in REASONING_EFFORT_SUFFIXES {
        if let Some(stripped) = strip_ascii_case_insensitive_suffix(model_id, suffix) {
            return Some(stripped.to_string());
        }
    }
    None
}

fn strip_statistics_tiered_suffix(model_id: &str) -> Option<&str> {
    let stripped = strip_ascii_case_insensitive_suffix(model_id, "-tiered")?;
    let tail = model_id.rsplit_once('/').map_or(model_id, |(_, r)| r);
    let lower_tail = tail.to_ascii_lowercase();
    let normalized_tail = strip_known_model_namespace(&lower_tail).unwrap_or(lower_tail);
    let is_known_tiered = known_tiered_base(&normalized_tail).is_some()
        || strip_gemini_flash_tiered_suffix(&normalized_tail).is_some();
    is_known_tiered.then_some(stripped)
}

fn reasoning_tier_merge_targets(model_id: &str) -> Vec<&str> {
    let mut targets = Vec::new();
    let after_effort = REASONING_EFFORT_SUFFIXES
        .iter()
        .find_map(|suffix| strip_ascii_case_insensitive_suffix(model_id, suffix));
    if let Some(base_after_effort) = after_effort {
        if let Some(base_after_tiered) = strip_statistics_tiered_suffix(base_after_effort) {
            targets.push(base_after_tiered);
        }
        targets.push(base_after_effort);
    } else if let Some(base_after_tiered) = strip_statistics_tiered_suffix(model_id) {
        targets.push(base_after_tiered);
    }
    targets
}

/// Base model of AGY's `-tiered` IDs that carry no `-flash` (exact IDs only).
fn known_tiered_base(model_id: &str) -> Option<&'static str> {
    match model_id {
        "gemini-4-hydrogen-tiered" => Some("gemini-4-hydrogen"),
        "gemini-helium-tiered" => Some("gemini-helium"),
        _ => None,
    }
}

fn strip_gemini_flash_tiered_suffix(model_id: &str) -> Option<String> {
    let version = model_id
        .strip_prefix("gemini-")?
        .strip_suffix("-flash-tiered")?;
    (!version.is_empty()
        && version
            .split('.')
            .all(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit())))
    .then(|| format!("gemini-{version}-flash"))
}

/// Vendor namespaces whose gateways drop the vendor name from the model
/// (`minimax/m3.1-flash`), while the pricing rows keep it (`minimax-m3.1-flash`).
const VENDOR_SHORTHAND_NAMESPACES: &[&str] = &["minimax"];

fn rejoin_vendor_shorthand(model_id: &str) -> Option<String> {
    let (namespace, rest) = model_id.trim().rsplit_once('/')?;
    let vendor = namespace.rsplit('/').next()?.trim().to_ascii_lowercase();
    if !VENDOR_SHORTHAND_NAMESPACES.contains(&vendor.as_str()) {
        return None;
    }
    let rest = rest.trim();
    if rest.is_empty() || rest.to_ascii_lowercase().starts_with(&vendor) {
        return None;
    }
    Some(clean_model_id_for_pricing(&format!("{vendor}-{rest}")))
}

/// `glm-5p3` -> `glm-5.3`: replaces each `p` sitting between two digits.
fn fireworks_version_dots(model_id: &str) -> Option<String> {
    let bytes = model_id.as_bytes();
    let mut changed = false;
    let dotted: String = model_id
        .char_indices()
        .map(|(i, ch)| {
            let is_version_dot = ch == 'p'
                && i > 0
                && bytes[i - 1].is_ascii_digit()
                && bytes.get(i + 1).is_some_and(u8::is_ascii_digit);
            if is_version_dot {
                changed = true;
                '.'
            } else {
                ch
            }
        })
        .collect();
    changed.then_some(dotted)
}

/// `kimi-k3-2-flash` -> `kimi-k3.2-flash`: the first dash between a one- or two-digit
/// major version and a single-digit minor version, so snapshot suffixes (`-0731`,
/// `-261123`) and sizes (`-27b`) stay as they are. Skips `claude-*`, whose official IDs use
/// dashes, and `gpt-*`, whose Codex surcharges are keyed on the dotted name: pricing the
/// dashed one would store a cost without them, and backfill only revisits zero-cost rows.
fn dashed_version_dot(model_id: &str) -> Option<String> {
    if model_id.contains("claude-") || model_id.contains("gpt-") {
        return None;
    }
    let bytes = model_id.as_bytes();
    let (at, _) = model_id.match_indices('-').find(|&(at, _)| {
        let major_digits = bytes[..at]
            .iter()
            .rev()
            .take_while(|b| b.is_ascii_digit())
            .count();
        matches!(major_digits, 1 | 2)
            && bytes.get(at + 1).is_some_and(u8::is_ascii_digit)
            && bytes.get(at + 2).is_none_or(|b| *b == b'-')
    })?;
    Some(format!("{}.{}", &model_id[..at], &model_id[at + 1..]))
}

fn strip_claude_thinking_suffix(model_id: &str) -> Option<String> {
    if !model_id.starts_with("claude-")
        || strip_claude_desktop_non_anthropic_prefix(model_id).is_some()
    {
        return None;
    }
    let base = model_id.strip_suffix("-thinking")?;
    (base.len() > "claude-".len()).then(|| base.to_string())
}

fn should_try_pricing_prefix_match(model_id: &str) -> bool {
    if matches!(
        model_id,
        "gemini-4-hydrogen-orchestrator" | "gemini-flash-worker-agy"
    ) || known_tiered_base(model_id).is_some()
        || strip_gemini_flash_tiered_suffix(model_id).is_some()
    {
        return false;
    }

    let dash_count = model_id.matches('-').count();

    if model_id.starts_with("claude-") {
        return dash_count >= 3;
    }

    if ["o1", "o3", "o4", "o5"]
        .iter()
        .any(|prefix| model_id.starts_with(prefix))
    {
        return dash_count >= 1;
    }

    const PREFIX_MATCH_FAMILIES: &[&str] = &[
        "gpt-",
        "gemini-",
        "deepseek-",
        "qwen-",
        "glm-",
        "kimi-",
        "minimax-",
    ];

    PREFIX_MATCH_FAMILIES
        .iter()
        .any(|prefix| model_id.starts_with(prefix))
        && dash_count >= 2
}

#[cfg(test)]
mod tests;
