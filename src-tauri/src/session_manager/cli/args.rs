//! JS 传入结构化条件，不接受命令行开关。先校验，再交给 GUI 共用的检索函数。

use std::path::{Component, Path, PathBuf};

use chrono::{DateTime, Local, NaiveDate, TimeZone};
use serde::Deserialize;

use super::super::search::{SearchFilter, SearchRank, SearchScope};
use super::output::CliError;

#[derive(Deserialize)]
#[serde(untagged)]
enum Selection<T> {
    One(T),
    Many(Vec<T>),
}

impl<T> Selection<T> {
    fn values(self) -> Result<Vec<T>, CliError> {
        match self {
            Self::One(value) => Ok(vec![value]),
            Self::Many(values) if !values.is_empty() => Ok(values),
            _ => Err(CliError::usage("a filter cannot be an empty array")),
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Options {
    provider: Option<Selection<String>>,
    project: Option<String>,
    since: Option<String>,
    until: Option<String>,
    limit: Option<usize>,
    offset: Option<usize>,
    session: Option<Selection<String>>,
    exclude_session: Option<Selection<String>>,
    #[serde(rename = "in")]
    scopes: Option<Selection<SearchScope>>,
    rank: Option<SearchRank>,
    phrase: Option<bool>,
    snippets: Option<usize>,
    snippet_offset: Option<usize>,
    snippet_chars: Option<usize>,
}

impl Options {
    pub fn search(self, now: i64) -> Result<(SearchFilter, usize), CliError> {
        let limit = self.limit.unwrap_or(20);
        if !(1..=50).contains(&limit)
            || self.snippets.is_some_and(|n| n > 5)
            || self.snippet_chars.is_some_and(|n| !(40..=512).contains(&n))
        {
            return Err(CliError::usage(
                "use at most 50 hits, 5 snippets and 40 to 512 context characters",
            ));
        }
        let parse = |value: Option<String>, bound| {
            value
                .map(|raw| {
                    parse_time(&raw, now, bound).ok_or_else(|| {
                        CliError::usage("use a date, RFC 3339 timestamp or duration such as 7d")
                    })
                })
                .transpose()
        };
        let since = parse(self.since, TimeBound::Start)?;
        let until = parse(self.until, TimeBound::End)?;
        if matches!((since, until), (Some(a), Some(b)) if a > b) {
            return Err(CliError::usage("since cannot be later than until"));
        }
        let defaults = SearchFilter::default();
        let filter = SearchFilter {
            offset: self.offset.unwrap_or(0),
            providers: self.provider.map(Selection::values).transpose()?,
            project_dir: self.project.map(|s| resolve_dir(&s)).transpose()?,
            since,
            until,
            sessions: self
                .session
                .map(Selection::values)
                .transpose()?
                .unwrap_or_default(),
            exclude_sessions: self
                .exclude_session
                .map(Selection::values)
                .transpose()?
                .unwrap_or_default(),
            scopes: self
                .scopes
                .map(Selection::values)
                .transpose()?
                .unwrap_or_else(|| SearchScope::ALL.to_vec()),
            rank: self.rank.unwrap_or(SearchRank::Recent),
            match_words: !self.phrase.unwrap_or(false),
            snippet_offset: self.snippet_offset.unwrap_or_default(),
            snippets_per_session: self.snippets.unwrap_or(defaults.snippets_per_session),
            snippet_chars: self.snippet_chars.unwrap_or(defaults.snippet_chars),
        };
        Ok((filter, limit))
    }
}

fn resolve_dir(raw: &str) -> Result<String, CliError> {
    if raw.trim().is_empty() {
        return Err(CliError::usage("project needs a directory"));
    }
    let dir = std::path::absolute(raw)
        .map_err(|_| CliError::usage("cannot resolve the project directory"))?;
    Ok(normalize_lexically(&dir).to_string_lossy().into_owned())
}
fn normalize_lexically(path: &Path) -> PathBuf {
    let mut normalized = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                // 根之上没有可退的
                let at_root = matches!(
                    normalized.components().next_back(),
                    None | Some(Component::RootDir | Component::Prefix(_))
                );
                if !at_root {
                    normalized.pop();
                }
            }
            other => normalized.push(other.as_os_str()),
        }
    }
    normalized
}

/// 时间参数支持三种写法。
/// - RFC 3339，带时区：`2026-03-06T21:50:00Z`、`2026-03-06T21:50:00+08:00`
/// - `YYYY-MM-DD`：本地时区当天 0 点（`bound` 为 [`TimeBound::Start`]，`since`），或当天结束，
///   即次日 0 点前一毫秒（[`TimeBound::End`]，`until`，含当天）
/// - 相对值 `<n>m` / `<n>h` / `<n>d`：`now_ms` 往前这么久
fn parse_time(raw: &str, now_ms: i64, bound: TimeBound) -> Option<i64> {
    let raw = raw.trim();
    if let Ok(time) = DateTime::parse_from_rfc3339(raw) {
        return Some(time.timestamp_millis());
    }
    if let Ok(date) = NaiveDate::parse_from_str(raw, "%Y-%m-%d") {
        return match bound {
            TimeBound::Start => local_midnight_ms(date),
            // 按本地时区的次日 0 点算，不用固定 24 小时（夏令时切换日不是 24 小时）
            TimeBound::End => local_midnight_ms(date.succ_opt()?).map(|next| next - 1),
        };
    }
    let unit_ms: i64 = match raw.chars().last()?.to_ascii_lowercase() {
        's' => 1_000,
        'm' => 60_000,
        'h' => 3_600_000,
        'd' => 86_400_000,
        'w' => 7 * 86_400_000,
        _ => return None,
    };
    let digits = &raw[..raw.len() - 1];
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let amount: i64 = digits.parse().ok()?;
    now_ms.checked_sub(amount.checked_mul(unit_ms)?)
}

/// 时间参数是区间的起点（`since`）还是终点（`until`），只影响只写日期的写法
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TimeBound {
    Start,
    End,
}

/// 本地时区某天 0 点的毫秒时间戳；0 点不存在（夏令时在 0 点跳过）时取当天第一个存在的整点
fn local_midnight_ms(date: NaiveDate) -> Option<i64> {
    (0..4).find_map(|hour| {
        let time = date.and_hms_opt(hour, 0, 0)?;
        Local
            .from_local_datetime(&time)
            .earliest()
            .map(|time| time.timestamp_millis())
    })
}
