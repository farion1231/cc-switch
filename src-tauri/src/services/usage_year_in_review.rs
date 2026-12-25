//! 年度报告（Year in Review）：把一整年的用量压成一份可分享的回顾。
//!
//! 数据来自两处，查询时合并：
//!
//! - `usage_daily_rollups`：被剪枝的明细按天 / 应用 / 模型汇总。
//! - `proxy_request_logs`：保留窗口内（最近 30 天）的明细。
//!
//! 两者不会重复计数：`rollup_and_prune` 在同一事务里先汇总再删除明细，所以同一行
//! 要么在明细里、要么在汇总里；之后补录进来的旧消息两处都可能有，但那是不同的请求，
//! 相加才是真实用量。
//!
//! 小时维度只有明细才有（日汇总表没有小时粒度），所以 `hours`、`full_day_count`
//! 这些指标只覆盖保留窗口，不是全年口径。报告用 `hourly_from` / `hourly_to`
//! 说明覆盖范围，面板照实显示。

use crate::database::{lock_conn, Database};
use crate::error::AppError;
use crate::services::sql_helpers::fresh_input_sql;
use crate::services::usage_stats::{effective_usage_log_filter, folded_app_type_sql};
use chrono::{Datelike, Local, NaiveDate, TimeZone};
use rusqlite::params;
use serde::Serialize;

/// 一年里四类 token 的合计。输入已按缓存语义归一（不含缓存读 / 写）。
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct YearTotals {
    pub requests: i64,
    pub success: i64,
    pub input_tokens: i64,
    pub output_tokens: i64,
    pub cache_read_tokens: i64,
    pub cache_creation_tokens: i64,
    /// input + output + cache_read + cache_creation
    pub total_tokens: i64,
    pub cost_usd: f64,
}

/// 一天的用量。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct YearDay {
    pub date: String,
    pub requests: i64,
    pub total_tokens: i64,
    pub cost_usd: f64,
}

/// 一个月的用量。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct YearMonth {
    /// 1–12
    pub month: u32,
    pub requests: i64,
    pub total_tokens: i64,
    pub cost_usd: f64,
}

/// 一个模型（或「未识别」）的用量。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct YearModel {
    pub model: String,
    pub requests: i64,
    pub total_tokens: i64,
    pub cost_usd: f64,
    /// 占全年 token 的比例，0.0–1.0
    pub share: f64,
}

/// 一个 harness（app_type）的用量。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct YearHarness {
    pub app_type: String,
    pub requests: i64,
    pub total_tokens: i64,
    pub cost_usd: f64,
    pub share: f64,
}

/// 一周里最忙的一天。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct YearWeekday {
    /// 1=周一 … 7=周日（ISO）
    pub weekday: u32,
    pub total_tokens: i64,
}

/// 一天里最忙的小时。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct YearHour {
    /// 0–23
    pub hour: u32,
    pub total_tokens: i64,
}

/// 年度报告的全部内容。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct YearInReview {
    pub year: i32,
    pub totals: YearTotals,
    pub daily: Vec<YearDay>,
    pub monthly: Vec<YearMonth>,
    pub peak_day: Option<YearDay>,
    pub peak_month: Option<YearMonth>,
    pub active_days: i64,
    pub longest_streak: i64,
    pub longest_streak_start: Option<String>,
    pub longest_streak_end: Option<String>,
    /// 最近一次连续使用的天数（以最后一个活跃日为终点）。
    pub current_streak: i64,
    /// 可识别的模型 Top 5（不含 `unknown`）。
    pub top_models: Vec<YearModel>,
    /// 模型名为 `unknown` 的用量，单独列，不混进 Top。
    pub unknown_model: YearModel,
    /// 可识别的模型数量（不含 `unknown`）。
    pub model_count: i64,
    pub harnesses: Vec<YearHarness>,
    pub harness_count: i64,
    pub busiest_weekday: Option<YearWeekday>,
    pub busiest_hour: Option<YearHour>,
    /// 一周七天各自的用量（weekday 1–7），给面板画小柱状图。
    pub weekdays: Vec<YearWeekday>,
    /// 一天 24 个小时各自的用量，同上。
    pub hours: Vec<YearHour>,
    /// 24 个小时都有 token 消耗的天数（0 token 的小时不算）。
    pub full_day_count: i64,
    pub full_days: Vec<String>,
    /// 覆盖小时最多的一天（小时数 + 日期）。
    pub max_hours_in_day: u32,
    pub max_hours_day: Option<String>,
    /// 最长的一段连续在线小时数（同一天内连续有 token 消耗）。
    pub longest_hour_run: u32,
    pub longest_hour_run_day: Option<String>,
    /// 覆盖 ≥ 20 个小时的天数，比「24 小时」宽松一点的口径。
    pub wide_day_count: i64,
    /// 小时数据覆盖的起止（`YYYY-MM-DDTHH`）。明细只留 30 天，所以通常只是最近一段。
    pub hourly_from: Option<String>,
    pub hourly_to: Option<String>,
    pub first_day: Option<String>,
    pub last_day: Option<String>,
    /// 上一年的合计，没有数据时为 `None`。
    pub previous_year: Option<YearTotals>,
}

/// 一行日聚合：`date, requests, success, input, output, cache_read, cache_creation, cost`。
type DailyRow = (String, i64, i64, i64, i64, i64, i64, f64);

/// 一行模型 / harness 聚合：`name, requests, input, output, cache_read, cache_creation, cost`。
type NamedRow = (String, i64, i64, i64, i64, i64, f64);

/// 一行小时聚合：`hour, requests, input, output, cache_read, cache_creation`。
type HourRow = (String, i64, i64, i64, i64, i64);

/// 明细 + 日汇总的 UNION，列名统一成 `d/a/m/req/succ/inp/out/cr/cc/cost`。
///
/// 参数：`?1` 起始日期、`?2` 结束日期、`?3` 起始时间戳、`?4` 结束时间戳。
fn daily_union_sql() -> String {
    let fresh_input = fresh_input_sql("l");
    let dedup = effective_usage_log_filter("l");
    // 展示口径：`claude-desktop` 折叠进 `claude`，和用量页其它查询一致
    // （见 `folded_app_type_sql`）。不折叠的话年度报告会多出一个原始 slug 的
    // harness 行，和用量页的 harness 数对不上。
    let daily_app = folded_app_type_sql("app_type");
    let log_app = folded_app_type_sql("l.app_type");
    format!(
        "WITH daily AS (
            SELECT date AS d, {daily_app} AS a, model AS m,
                   request_count AS req, success_count AS succ,
                   input_tokens AS inp, output_tokens AS out,
                   cache_read_tokens AS cr, cache_creation_tokens AS cc,
                   CAST(total_cost_usd AS REAL) AS cost
            FROM usage_daily_rollups
            WHERE date BETWEEN ?1 AND ?2
            UNION ALL
            SELECT date(datetime(l.created_at, 'unixepoch', 'localtime')) AS d,
                   {log_app} AS a,
                   COALESCE(l.model, 'unknown') AS m,
                   1 AS req,
                   CASE WHEN l.status_code >= 200 AND l.status_code < 300 THEN 1 ELSE 0 END AS succ,
                   {fresh_input} AS inp,
                   l.output_tokens AS out,
                   l.cache_read_tokens AS cr,
                   l.cache_creation_tokens AS cc,
                   CAST(l.total_cost_usd AS REAL) AS cost
            FROM proxy_request_logs l
            WHERE l.created_at BETWEEN ?3 AND ?4
              AND date(datetime(l.created_at, 'unixepoch', 'localtime')) IS NOT NULL
              AND {dedup}
        )"
    )
}

fn year_bounds(year: i32) -> Result<(i64, i64, String, String), AppError> {
    let start = Local
        .with_ymd_and_hms(year, 1, 1, 0, 0, 0)
        .earliest()
        .ok_or_else(|| AppError::Database(format!("无法解析 {year} 年的起始时间")))?;
    let end = Local
        .with_ymd_and_hms(year + 1, 1, 1, 0, 0, 0)
        .earliest()
        .ok_or_else(|| AppError::Database(format!("无法解析 {year} 年的结束时间")))?
        - chrono::Duration::seconds(1);
    Ok((
        start.timestamp(),
        end.timestamp(),
        format!("{year}-01-01"),
        format!("{year}-12-31"),
    ))
}

fn totals_from_daily(rows: &[DailyRow]) -> YearTotals {
    let mut totals = YearTotals::default();
    for (_, requests, success, input, output, cache_read, cache_creation, cost) in rows {
        totals.requests += requests;
        totals.success += success;
        totals.input_tokens += input;
        totals.output_tokens += output;
        totals.cache_read_tokens += cache_read;
        totals.cache_creation_tokens += cache_creation;
        totals.cost_usd += cost;
    }
    totals.total_tokens = totals.input_tokens
        + totals.output_tokens
        + totals.cache_read_tokens
        + totals.cache_creation_tokens;
    totals
}

fn named_row_to_model(row: NamedRow, total_tokens: i64) -> YearModel {
    let (model, requests, input, output, cache_read, cache_creation, cost) = row;
    let tokens = input + output + cache_read + cache_creation;
    YearModel {
        model,
        requests,
        total_tokens: tokens,
        cost_usd: cost,
        share: if total_tokens > 0 {
            tokens as f64 / total_tokens as f64
        } else {
            0.0
        },
    }
}

/// 连续活跃天数：`dates` 必须升序且去重。
fn longest_streak(dates: &[NaiveDate]) -> (i64, Option<NaiveDate>, Option<NaiveDate>) {
    let mut best = 0i64;
    let mut best_start = None;
    let mut best_end = None;
    let mut run = 0i64;
    let mut run_start = None;
    for (index, date) in dates.iter().enumerate() {
        let continues = index > 0 && dates[index - 1].succ_opt() == Some(*date);
        if continues {
            run += 1;
        } else {
            run = 1;
            run_start = Some(*date);
        }
        if run > best {
            best = run;
            best_start = run_start;
            best_end = Some(*date);
        }
    }
    (best, best_start, best_end)
}

impl Database {
    /// 生成某一年的年度报告。
    pub fn get_year_in_review(&self, year: i32) -> Result<YearInReview, AppError> {
        if !(2000..=2100).contains(&year) {
            return Err(AppError::Database(format!("不支持的年份: {year}")));
        }
        let conn = lock_conn!(self.conn);
        let (start_ts, end_ts, start_date, end_date) = year_bounds(year)?;
        let union = daily_union_sql();

        let daily_sql = format!(
            "{union}
             SELECT d, SUM(req), SUM(succ), SUM(inp), SUM(out), SUM(cr), SUM(cc), COALESCE(SUM(cost), 0)
             FROM daily GROUP BY d ORDER BY d"
        );
        let mut daily_stmt = conn.prepare(&daily_sql)?;
        let daily: Vec<DailyRow> = daily_stmt
            .query_map(params![start_date, end_date, start_ts, end_ts], |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                    row.get(5)?,
                    row.get(6)?,
                    row.get::<_, f64>(7)?,
                ))
            })?
            .collect::<Result<_, _>>()?;
        drop(daily_stmt);

        let model_sql = format!(
            "{union}
             SELECT m, SUM(req), SUM(inp), SUM(out), SUM(cr), SUM(cc), SUM(cost)
             FROM daily GROUP BY m ORDER BY SUM(inp + out + cr + cc) DESC"
        );
        let mut model_stmt = conn.prepare(&model_sql)?;
        let models: Vec<NamedRow> = model_stmt
            .query_map(params![start_date, end_date, start_ts, end_ts], |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                    row.get(5)?,
                    row.get::<_, f64>(6)?,
                ))
            })?
            .collect::<Result<_, _>>()?;
        drop(model_stmt);

        let harness_sql = format!(
            "{union}
             SELECT a, SUM(req), SUM(inp), SUM(out), SUM(cr), SUM(cc), SUM(cost)
             FROM daily GROUP BY a ORDER BY SUM(inp + out + cr + cc) DESC"
        );
        let mut harness_stmt = conn.prepare(&harness_sql)?;
        let harness_rows: Vec<NamedRow> = harness_stmt
            .query_map(params![start_date, end_date, start_ts, end_ts], |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                    row.get(5)?,
                    row.get::<_, f64>(6)?,
                ))
            })?
            .collect::<Result<_, _>>()?;
        drop(harness_stmt);

        // 小时：只有明细才有小时粒度，日汇总表没有。所以这里只查 `proxy_request_logs`，
        // 拿到的是「还留在明细表里的那些行」——保留窗口通常 30 天，但不是全年。
        // 查询本身不按 30 天截断，所以报告用 `hourly_from` / `hourly_to` 把实际覆盖
        // 范围说清楚，面板也照实显示，不把它当成全年口径。
        let hourly_sql = format!(
            "SELECT strftime('%Y-%m-%dT%H', l.created_at, 'unixepoch', 'localtime') AS hour,
                    COUNT(*) AS req,
                    SUM({fresh}) AS inp,
                    SUM(l.output_tokens) AS out,
                    SUM(l.cache_read_tokens) AS cr,
                    SUM(l.cache_creation_tokens) AS cc
             FROM proxy_request_logs l
             WHERE l.created_at BETWEEN ?1 AND ?2
               AND strftime('%Y-%m-%dT%H', l.created_at, 'unixepoch', 'localtime') IS NOT NULL
               AND {dedup}
             GROUP BY hour
             ORDER BY hour",
            fresh = fresh_input_sql("l"),
            dedup = effective_usage_log_filter("l")
        );
        let mut hourly_stmt = conn.prepare(&hourly_sql)?;
        let hourly: Vec<HourRow> = hourly_stmt
            .query_map(params![start_ts, end_ts], |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                    row.get(5)?,
                ))
            })?
            .collect::<Result<_, _>>()?;
        drop(hourly_stmt);

        // 上一年：只取合计，用于「比去年多 / 少」。
        let previous_year = if year > 2000 {
            let (prev_start_ts, prev_end_ts, prev_start, prev_end) = year_bounds(year - 1)?;
            let sql = format!(
                "{union}
                 SELECT SUM(req), SUM(succ), SUM(inp), SUM(out), SUM(cr), SUM(cc), SUM(cost)
                 FROM daily"
            );
            let row = conn.query_row(
                &sql,
                params![prev_start, prev_end, prev_start_ts, prev_end_ts],
                |row| {
                    Ok((
                        row.get::<_, Option<i64>>(0)?,
                        row.get::<_, Option<i64>>(1)?,
                        row.get::<_, Option<i64>>(2)?,
                        row.get::<_, Option<i64>>(3)?,
                        row.get::<_, Option<i64>>(4)?,
                        row.get::<_, Option<i64>>(5)?,
                        row.get::<_, Option<f64>>(6)?,
                    ))
                },
            )?;
            let (requests, success, input, output, cache_read, cache_creation, cost) = row;
            let requests = requests.unwrap_or(0);
            if requests == 0 {
                None
            } else {
                let input = input.unwrap_or(0);
                let output = output.unwrap_or(0);
                let cache_read = cache_read.unwrap_or(0);
                let cache_creation = cache_creation.unwrap_or(0);
                Some(YearTotals {
                    requests,
                    success: success.unwrap_or(0),
                    input_tokens: input,
                    output_tokens: output,
                    cache_read_tokens: cache_read,
                    cache_creation_tokens: cache_creation,
                    total_tokens: input + output + cache_read + cache_creation,
                    cost_usd: cost.unwrap_or(0.0),
                })
            }
        } else {
            None
        };

        Ok(build_report(
            year,
            daily,
            models,
            harness_rows,
            hourly,
            previous_year,
        ))
    }
}

/// 把查询结果组装成报告。单独拆出来是为了测试里可以直接喂数据。
fn build_report(
    year: i32,
    daily: Vec<DailyRow>,
    models: Vec<NamedRow>,
    harness_rows: Vec<NamedRow>,
    hourly: Vec<HourRow>,
    previous_year: Option<YearTotals>,
) -> YearInReview {
    let totals = totals_from_daily(&daily);

    let days: Vec<YearDay> = daily
        .iter()
        .map(
            |(date, requests, _, input, output, cache_read, cache_creation, cost)| YearDay {
                date: date.clone(),
                requests: *requests,
                total_tokens: input + output + cache_read + cache_creation,
                cost_usd: *cost,
            },
        )
        .collect();

    let mut monthly: Vec<YearMonth> = (1..=12)
        .map(|month| YearMonth {
            month,
            requests: 0,
            total_tokens: 0,
            cost_usd: 0.0,
        })
        .collect();
    for day in &days {
        if let Ok(date) = NaiveDate::parse_from_str(&day.date, "%Y-%m-%d") {
            let bucket = &mut monthly[(date.month() - 1) as usize];
            bucket.requests += day.requests;
            bucket.total_tokens += day.total_tokens;
            bucket.cost_usd += day.cost_usd;
        }
    }

    let peak_day = days.iter().max_by_key(|day| day.total_tokens).cloned();
    let peak_month = monthly
        .iter()
        .filter(|month| month.total_tokens > 0)
        .max_by_key(|month| month.total_tokens)
        .cloned();

    let dates: Vec<NaiveDate> = days
        .iter()
        .filter_map(|day| NaiveDate::parse_from_str(&day.date, "%Y-%m-%d").ok())
        .collect();
    let (longest, longest_start, longest_end) = longest_streak(&dates);
    let current_streak = dates
        .iter()
        .rev()
        .take_while({
            let mut expected = dates.last().copied();
            move |date| {
                let matches = expected == Some(**date);
                if matches {
                    expected = date.checked_sub_signed(chrono::Duration::days(1));
                }
                matches
            }
        })
        .count() as i64;

    let mut top_models: Vec<YearModel> = Vec::new();
    let mut unknown_model = YearModel {
        model: "unknown".to_string(),
        requests: 0,
        total_tokens: 0,
        cost_usd: 0.0,
        share: 0.0,
    };
    let mut model_count = 0i64;
    for row in models {
        let model = named_row_to_model(row, totals.total_tokens);
        if model.model == "unknown" {
            unknown_model = model;
        } else {
            model_count += 1;
            if top_models.len() < 5 {
                top_models.push(model);
            }
        }
    }

    let harnesses: Vec<YearHarness> = harness_rows
        .into_iter()
        .map(|row| {
            let model = named_row_to_model(row, totals.total_tokens);
            YearHarness {
                app_type: model.model,
                requests: model.requests,
                total_tokens: model.total_tokens,
                cost_usd: model.cost_usd,
                share: model.share,
            }
        })
        .collect();
    let harness_count = harnesses.len() as i64;

    // 一周里最忙的一天：按 ISO 周几汇总。
    let mut weekday_tokens = [0i64; 7];
    for day in &days {
        if let Ok(date) = NaiveDate::parse_from_str(&day.date, "%Y-%m-%d") {
            weekday_tokens[date.weekday().number_from_monday() as usize - 1] += day.total_tokens;
        }
    }
    let busiest_weekday = weekday_tokens
        .iter()
        .enumerate()
        .max_by_key(|(_, tokens)| **tokens)
        .filter(|(_, tokens)| **tokens > 0)
        .map(|(index, tokens)| YearWeekday {
            weekday: index as u32 + 1,
            total_tokens: *tokens,
        });

    // 一天里最忙的小时 + 24 小时全覆盖的天数。
    let mut hour_tokens = [0i64; 24];
    let mut hours_by_day: std::collections::HashMap<String, std::collections::HashSet<u32>> =
        std::collections::HashMap::new();
    for (hour, _, input, output, cache_read, cache_creation) in &hourly {
        if hour.len() < 13 {
            continue;
        }
        let Ok(hour_of_day) = hour[11..13].parse::<u32>() else {
            continue;
        };
        if hour_of_day > 23 {
            continue;
        }
        let tokens = input + output + cache_read + cache_creation;
        if tokens <= 0 {
            // 失败或空响应的请求不产生 token：这一小时不算「在消耗」，
            // 否则 24 小时覆盖会把只有报错的时段也算成全天在线。
            continue;
        }
        hour_tokens[hour_of_day as usize] += tokens;
        hours_by_day
            .entry(hour[..10].to_string())
            .or_default()
            .insert(hour_of_day);
    }
    let busiest_hour = hour_tokens
        .iter()
        .enumerate()
        .max_by_key(|(_, tokens)| **tokens)
        .filter(|(_, tokens)| **tokens > 0)
        .map(|(index, tokens)| YearHour {
            hour: index as u32,
            total_tokens: *tokens,
        });
    let mut full_days: Vec<String> = hours_by_day
        .iter()
        .filter(|(_, hours)| hours.len() == 24)
        .map(|(date, _)| date.clone())
        .collect();
    full_days.sort();
    let full_day_count = full_days.len() as i64;
    let wide_day_count = hours_by_day
        .values()
        .filter(|hours| hours.len() >= 20)
        .count() as i64;

    // 覆盖小时最多的一天，以及同一天内最长的一段连续在线小时。
    let mut max_hours_in_day = 0u32;
    let mut max_hours_day = None;
    let mut longest_hour_run = 0u32;
    let mut longest_hour_run_day = None;
    for (date, hours) in &hours_by_day {
        if hours.len() as u32 > max_hours_in_day {
            max_hours_in_day = hours.len() as u32;
            max_hours_day = Some(date.clone());
        }
        let mut sorted: Vec<u32> = hours.iter().copied().collect();
        sorted.sort_unstable();
        let mut run = 0u32;
        let mut previous = None;
        for hour in sorted {
            run = if previous == hour.checked_sub(1) {
                run + 1
            } else {
                1
            };
            previous = Some(hour);
            if run > longest_hour_run {
                longest_hour_run = run;
                longest_hour_run_day = Some(date.clone());
            }
        }
    }

    let hourly_from = hourly.first().map(|row| row.0.clone());
    let hourly_to = hourly.last().map(|row| row.0.clone());

    YearInReview {
        year,
        totals,
        peak_day,
        peak_month,
        active_days: days.len() as i64,
        longest_streak: longest,
        longest_streak_start: longest_start.map(|date| date.format("%Y-%m-%d").to_string()),
        longest_streak_end: longest_end.map(|date| date.format("%Y-%m-%d").to_string()),
        current_streak,
        top_models,
        unknown_model,
        model_count,
        harnesses,
        harness_count,
        busiest_weekday,
        busiest_hour,
        weekdays: weekday_tokens
            .iter()
            .enumerate()
            .map(|(index, tokens)| YearWeekday {
                weekday: index as u32 + 1,
                total_tokens: *tokens,
            })
            .collect(),
        hours: hour_tokens
            .iter()
            .enumerate()
            .map(|(hour, tokens)| YearHour {
                hour: hour as u32,
                total_tokens: *tokens,
            })
            .collect(),
        full_day_count,
        full_days,
        max_hours_in_day,
        max_hours_day,
        longest_hour_run,
        longest_hour_run_day,
        wide_day_count,
        hourly_from,
        hourly_to,
        first_day: days.first().map(|day| day.date.clone()),
        last_day: days.last().map(|day| day.date.clone()),
        previous_year,
        daily: days,
        monthly,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::params;

    // 测试里逐条插日志，参数多但每个调用点都读得懂，不值得为它包一层结构体。
    #[allow(clippy::too_many_arguments)]
    fn insert_log(
        conn: &rusqlite::Connection,
        request_id: &str,
        app_type: &str,
        model: &str,
        input: i64,
        output: i64,
        cache_read: i64,
        created_at: i64,
    ) -> Result<(), AppError> {
        conn.execute(
            "INSERT INTO proxy_request_logs (
                request_id, provider_id, app_type, model, request_model,
                input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
                total_cost_usd, latency_ms, status_code, created_at, data_source
            ) VALUES (?1, 'p', ?2, ?3, ?3, ?4, ?5, ?6, 0, '0', 0, 200, ?7, 'proxy')",
            params![request_id, app_type, model, input, output, cache_read, created_at],
        )?;
        Ok(())
    }

    fn ts(year: i32, month: u32, day: u32, hour: u32) -> i64 {
        Local
            .with_ymd_and_hms(year, month, day, hour, 0, 0)
            .earliest()
            .unwrap()
            .timestamp()
    }

    #[test]
    fn year_in_review_aggregates_days_models_and_harnesses() -> Result<(), AppError> {
        let db = Database::memory()?;
        {
            let conn = lock_conn!(db.conn);
            insert_log(
                &conn,
                "a",
                "mcode",
                "MiniMax-M3",
                100,
                10,
                5,
                ts(2026, 3, 1, 9),
            )?;
            insert_log(
                &conn,
                "b",
                "mcode",
                "MiniMax-M3",
                200,
                20,
                0,
                ts(2026, 3, 2, 9),
            )?;
            insert_log(
                &conn,
                "c",
                "claude",
                "claude-sonnet",
                50,
                5,
                0,
                ts(2026, 3, 3, 9),
            )?;
            // 上一年，不该算进来
            insert_log(
                &conn,
                "old",
                "mcode",
                "MiniMax-M3",
                999,
                99,
                0,
                ts(2025, 12, 31, 9),
            )?;
        }
        let report = db.get_year_in_review(2026)?;
        assert_eq!(report.year, 2026);
        assert_eq!(report.totals.requests, 3);
        assert_eq!(report.totals.input_tokens, 350);
        assert_eq!(report.totals.output_tokens, 35);
        assert_eq!(report.totals.cache_read_tokens, 5);
        assert_eq!(report.totals.total_tokens, 390);
        assert_eq!(report.active_days, 3);
        assert_eq!(report.longest_streak, 3);
        assert_eq!(report.longest_streak_start.as_deref(), Some("2026-03-01"));
        assert_eq!(report.longest_streak_end.as_deref(), Some("2026-03-03"));
        assert_eq!(report.model_count, 2);
        assert_eq!(report.harness_count, 2);
        assert_eq!(report.harnesses[0].app_type, "mcode");
        assert_eq!(report.top_models[0].model, "MiniMax-M3");
        assert_eq!(
            report.peak_day.as_ref().map(|day| day.date.as_str()),
            Some("2026-03-02")
        );
        let previous = report.previous_year.expect("2025 有一条记录");
        assert_eq!(previous.requests, 1);
        assert_eq!(previous.total_tokens, 1098);
        Ok(())
    }

    #[test]
    fn year_in_review_reports_unknown_model_separately() -> Result<(), AppError> {
        let db = Database::memory()?;
        {
            let conn = lock_conn!(db.conn);
            insert_log(
                &conn,
                "a",
                "mcode",
                "unknown",
                1000,
                0,
                0,
                ts(2026, 5, 1, 9),
            )?;
            insert_log(
                &conn,
                "b",
                "mcode",
                "MiniMax-M3",
                100,
                0,
                0,
                ts(2026, 5, 2, 9),
            )?;
        }
        let report = db.get_year_in_review(2026)?;
        assert_eq!(report.unknown_model.total_tokens, 1000);
        assert_eq!(report.top_models.len(), 1);
        assert_eq!(report.top_models[0].model, "MiniMax-M3");
        assert_eq!(report.model_count, 1);
        Ok(())
    }

    #[test]
    fn year_in_review_counts_full_days_from_hourly_rows() -> Result<(), AppError> {
        let db = Database::memory()?;
        {
            let conn = lock_conn!(db.conn);
            for hour in 0..24 {
                insert_log(
                    &conn,
                    &format!("h{hour}"),
                    "mcode",
                    "MiniMax-M3",
                    1,
                    0,
                    0,
                    ts(2026, 6, 1, hour),
                )?;
            }
            // 只有 23 个小时（缺 23 点），不算全天
            for hour in 1..23 {
                insert_log(
                    &conn,
                    &format!("p{hour}"),
                    "mcode",
                    "MiniMax-M3",
                    1,
                    0,
                    0,
                    ts(2026, 6, 2, hour),
                )?;
            }
            // 0 点再多一点用量，让「最忙的小时」只有一个候选，断言不依赖并列时的取舍
            insert_log(
                &conn,
                "p0",
                "mcode",
                "MiniMax-M3",
                10,
                0,
                0,
                ts(2026, 6, 2, 0),
            )?;
        }
        let report = db.get_year_in_review(2026)?;
        assert_eq!(report.full_day_count, 1);
        assert_eq!(report.full_days, vec!["2026-06-01".to_string()]);
        assert_eq!(report.busiest_hour.as_ref().map(|hour| hour.hour), Some(0));
        Ok(())
    }

    #[test]
    fn year_in_review_ignores_zero_token_hours_for_full_days() -> Result<(), AppError> {
        let db = Database::memory()?;
        {
            let conn = lock_conn!(db.conn);
            for hour in 0..24 {
                insert_log(
                    &conn,
                    &format!("h{hour}"),
                    "mcode",
                    "MiniMax-M3",
                    1,
                    0,
                    0,
                    ts(2026, 6, 1, hour),
                )?;
            }
            // 23 个小时有 token，另一个小时只有失败请求（0 token）：不算全天在线
            for hour in 0..23 {
                insert_log(
                    &conn,
                    &format!("p{hour}"),
                    "mcode",
                    "MiniMax-M3",
                    0,
                    0,
                    0,
                    ts(2026, 6, 2, hour),
                )?;
            }
        }
        let report = db.get_year_in_review(2026)?;
        assert_eq!(report.full_day_count, 1);
        assert_eq!(report.full_days, vec!["2026-06-01".to_string()]);
        assert_eq!(report.wide_day_count, 1);
        assert_eq!(report.max_hours_in_day, 24);
        Ok(())
    }

    #[test]
    fn year_in_review_sums_day_with_rollup_and_detail() -> Result<(), AppError> {
        let db = Database::memory()?;
        {
            let conn = lock_conn!(db.conn);
            // 同一天既有汇总（30 天前剪枝留下的）又有新补进来的明细
            conn.execute(
                "INSERT INTO usage_daily_rollups (
                    date, app_type, provider_id, model, request_model, pricing_model,
                    request_count, success_count, input_tokens, output_tokens,
                    cache_read_tokens, cache_creation_tokens, input_token_semantics,
                    total_cost_usd, avg_latency_ms
                ) VALUES ('2026-07-01', 'mcode', 'p', 'MiniMax-M3', '', '',
                          2, 2, 100, 10, 0, 0, 2, '0', 0)",
                [],
            )?;
            insert_log(
                &conn,
                "late",
                "mcode",
                "MiniMax-M3",
                50,
                5,
                0,
                ts(2026, 7, 1, 10),
            )?;
        }
        let report = db.get_year_in_review(2026)?;
        assert_eq!(report.totals.requests, 3);
        assert_eq!(report.totals.input_tokens, 150);
        assert_eq!(report.daily.len(), 1);
        Ok(())
    }

    #[test]
    fn year_in_review_reads_hours_from_detail_rows() -> Result<(), AppError> {
        let db = Database::memory()?;
        {
            let conn = lock_conn!(db.conn);
            insert_log(
                &conn,
                "a",
                "mcode",
                "MiniMax-M3",
                10,
                1,
                0,
                ts(2026, 8, 1, 9),
            )?;
            insert_log(
                &conn,
                "b",
                "mcode",
                "claude-sonnet",
                1000,
                0,
                0,
                ts(2026, 7, 1, 10),
            )?;
            // 上一年：不该算进来
            insert_log(
                &conn,
                "old",
                "mcode",
                "MiniMax-M3",
                5000,
                0,
                0,
                ts(2025, 12, 31, 23),
            )?;
        }
        let report = db.get_year_in_review(2026)?;
        assert_eq!(report.hourly_from.as_deref(), Some("2026-07-01T10"));
        assert_eq!(report.hourly_to.as_deref(), Some("2026-08-01T09"));
        assert_eq!(
            report
                .busiest_hour
                .as_ref()
                .map(|hour| (hour.hour, hour.total_tokens)),
            Some((10, 1000))
        );
        Ok(())
    }

    /// 日汇总表没有小时粒度：被剪枝的日子只会进日汇总，不会进小时指标。
    /// 报告照实把覆盖范围标成明细窗口，不把汇总里的用量摊到 24 个小时上。
    #[test]
    fn year_in_review_hourly_metrics_only_cover_detail_window() -> Result<(), AppError> {
        let db = Database::memory()?;
        {
            let conn = lock_conn!(db.conn);
            conn.execute(
                "INSERT INTO usage_daily_rollups (
                    date, app_type, provider_id, model, request_model, pricing_model,
                    request_count, success_count, input_tokens, output_tokens,
                    cache_read_tokens, cache_creation_tokens, input_token_semantics,
                    total_cost_usd, avg_latency_ms
                ) VALUES ('2026-07-01', 'mcode', 'p', 'MiniMax-M3', '', '',
                          1, 1, 1000, 0, 0, 0, 2, '0', 0)",
                [],
            )?;
            insert_log(
                &conn,
                "detail",
                "mcode",
                "MiniMax-M3",
                10,
                1,
                0,
                ts(2026, 8, 1, 9),
            )?;
        }
        let report = db.get_year_in_review(2026)?;
        // 只有明细那一行产生了小时数据
        assert_eq!(report.hourly_from.as_deref(), Some("2026-08-01T09"));
        assert_eq!(report.hourly_to.as_deref(), Some("2026-08-01T09"));
        assert_eq!(report.busiest_hour.as_ref().map(|hour| hour.hour), Some(9));
        let hour_total: i64 = report.hours.iter().map(|hour| hour.total_tokens).sum();
        assert_eq!(hour_total, 11);
        // 汇总里那 1000 token 仍然计入全年合计，只是没有小时分布
        assert_eq!(report.totals.total_tokens, 1011);
        Ok(())
    }
}
