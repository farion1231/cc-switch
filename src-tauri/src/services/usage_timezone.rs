//! Calendar conversions shared by usage queries and daily rollups.

use crate::error::AppError;
use chrono::{DateTime, Datelike, FixedOffset, Local, NaiveDate, NaiveDateTime, TimeZone};
use jiff::{tz, Timestamp};
use std::fmt::Write;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum UsageTimeZone {
    Iana(tz::TimeZone),
    Local,
}

impl UsageTimeZone {
    pub(crate) fn system_default() -> Self {
        // WebKitGTK honors TZ. Other platforms use the OS zone for their WebViews.
        #[cfg(target_os = "linux")]
        if std::env::var_os("TZ").is_some_and(|value| !value.is_empty()) {
            return Self::Local;
        }

        iana_time_zone::get_timezone()
            .ok()
            .and_then(|name| Self::from_iana(&name))
            .unwrap_or(Self::Local)
    }

    fn from_iana(name: &str) -> Option<Self> {
        if name.is_empty() {
            return None;
        }

        // For the current Windows zone, Chrono uses the live Win32 rules.
        #[cfg(windows)]
        if !std::env::var_os("TZ").is_some_and(|value| !value.is_empty())
            && iana_time_zone::get_timezone().is_ok_and(|system| system == name)
        {
            return Some(Self::Local);
        }

        // Jiff's global database honors TZDIR and caches TZif files for five
        // minutes. Open the OS database per query to see current system rules.
        #[cfg(unix)]
        let zone = tz::TimeZoneDatabase::from_dir("/usr/share/zoneinfo")
            .and_then(|db| db.get(name))
            .ok()?;
        #[cfg(not(unix))]
        let zone = tz::TimeZone::get(name).ok()?;

        Some(Self::Iana(zone))
    }

    pub(crate) fn resolve_for_command(time_zone: Option<&str>) -> Self {
        time_zone
            .and_then(|name| Self::from_iana(name.trim()))
            .unwrap_or_else(Self::system_default)
    }

    fn datetime_from_timestamp(&self, ts: i64) -> Result<DateTime<FixedOffset>, AppError> {
        let datetime = match self {
            Self::Iana(tz) => Timestamp::from_second(ts).ok().and_then(|timestamp| {
                FixedOffset::east_opt(tz.to_offset(timestamp).seconds())?
                    .timestamp_opt(ts, 0)
                    .single()
            }),
            Self::Local => Local
                .timestamp_opt(ts, 0)
                .single()
                .map(|dt| dt.fixed_offset()),
        };
        datetime
            .filter(|dt| dt.naive_utc().checked_add_offset(*dt.offset()).is_some())
            .ok_or_else(|| AppError::Database(format!("无法解析本地时间戳: {ts}")))
    }

    pub(crate) fn date_from_timestamp(&self, ts: i64) -> Result<NaiveDate, AppError> {
        Ok(self.naive_datetime_from_timestamp(ts)?.date())
    }

    pub(crate) fn naive_datetime_from_timestamp(&self, ts: i64) -> Result<NaiveDateTime, AppError> {
        Ok(self.datetime_from_timestamp(ts)?.naive_local())
    }

    pub(crate) fn timestamp_to_rfc3339(&self, ts: i64) -> Result<String, AppError> {
        Ok(self.datetime_from_timestamp(ts)?.to_rfc3339())
    }

    fn try_day_start(&self, day: NaiveDate) -> Result<Option<DateTime<FixedOffset>>, AppError> {
        let invalid_day = || AppError::Database(format!("无法解析本地时间戳: {day}"));
        let year = i16::try_from(day.year()).map_err(|_| invalid_day())?;
        let date = jiff::civil::Date::new(year, day.month() as i8, day.day() as i8)
            .map_err(|_| invalid_day())?;

        match self {
            Self::Iana(tz) => {
                for hour in 0..=2 {
                    let ambiguous = tz.to_ambiguous_zoned(date.at(hour, 0, 0, 0));
                    if matches!(ambiguous.offset(), tz::AmbiguousOffset::Gap { .. }) {
                        continue;
                    }
                    let timestamp = ambiguous.earlier().map_err(|_| invalid_day())?.timestamp();
                    return self
                        .datetime_from_timestamp(timestamp.as_second())
                        .map(Some);
                }
                Ok(None)
            }
            Self::Local => (0..=2)
                .filter_map(|hour| day.and_hms_opt(hour, 0, 0))
                .find_map(|time| Local.from_local_datetime(&time).earliest())
                .map(|dt| self.datetime_from_timestamp(dt.timestamp()))
                .transpose(),
        }
    }

    pub(crate) fn day_start_rfc3339_opt(&self, day: NaiveDate) -> Result<Option<String>, AppError> {
        Ok(self.try_day_start(day)?.map(|dt| dt.to_rfc3339()))
    }

    pub(crate) fn day_start_timestamp(&self, day: NaiveDate) -> Result<i64, AppError> {
        let start = match self.try_day_start(day)? {
            Some(start) => start,
            None => {
                // A skipped calendar day ends at the next real midnight.
                let next_day = day
                    .succ_opt()
                    .ok_or_else(|| AppError::Database(format!("无法解析本地时间戳: {day}")))?;
                self.try_day_start(next_day)?
                    .ok_or_else(|| AppError::Database(format!("无法解析本地时间戳: {next_day}")))?
            }
        };
        Ok(start.timestamp())
    }

    pub(crate) fn sqlite_date_expr(&self, col: &str, min_ts: i64, max_ts: i64) -> String {
        let Self::Iana(tz) = self else {
            return format!("date({col}, 'unixepoch', 'localtime')");
        };

        let clamp = |ts: i64| ts.clamp(Timestamp::MIN.as_second(), Timestamp::MAX.as_second());
        let min_ts = clamp(min_ts);
        let max_ts = clamp(max_ts);
        let mut cursor = Timestamp::from_second(min_ts).unwrap();
        let mut segments = vec![(min_ts, tz.to_offset(cursor).seconds())];
        if min_ts < max_ts {
            for transition in tz.following(cursor) {
                let next = transition.timestamp();
                let next_ts = next.as_second();
                if next <= cursor || next_ts > max_ts {
                    break;
                }
                let offset = transition.offset().seconds();
                if offset != segments.last().unwrap().1 {
                    segments.push((next_ts, offset));
                }
                cursor = next;
            }
        }

        let last_offset = segments.last().unwrap().1;
        if segments.len() == 1 {
            return format!("date({col} + ({last_offset}), 'unixepoch')");
        }

        let mut expr = format!("date({col} + (CASE");
        for pair in segments.windows(2) {
            let previous_offset = pair[0].1;
            let transition = pair[1].0;
            write!(expr, " WHEN {col} < {transition} THEN {previous_offset}").unwrap();
        }
        write!(expr, " ELSE {last_offset} END), 'unixepoch')").unwrap();
        expr
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Utc;
    use rusqlite::Connection;

    fn sqlite_day(conn: &Connection, expr: &str, ts: i64) -> String {
        conn.query_row(
            &format!("SELECT {expr} FROM (SELECT ?1 AS ts)"),
            [ts],
            |row| row.get(0),
        )
        .unwrap()
    }

    #[test]
    fn fixed_offsets_preserve_local_days_and_minutes() -> Result<(), AppError> {
        let conn = Connection::open_in_memory()?;
        let day = NaiveDate::from_ymd_opt(2026, 12, 4).unwrap();
        for (zone, offset, expected) in [
            ("Asia/Kolkata", 19_800, "2026-12-04T00:00:00+05:30"),
            ("Asia/Kathmandu", 20_700, "2026-12-04T00:00:00+05:45"),
            ("Asia/Taipei", 28_800, "2026-12-04T00:00:00+08:00"),
        ] {
            let tz = UsageTimeZone::Iana(tz::TimeZone::get(zone).unwrap());
            let start = tz.day_start_timestamp(day)?;
            assert_eq!(
                start,
                day.and_hms_opt(0, 0, 0).unwrap().and_utc().timestamp() - offset
            );
            assert_eq!(tz.day_start_rfc3339_opt(day)?.as_deref(), Some(expected));
            assert_eq!(tz.timestamp_to_rfc3339(start)?, expected);
            let expr = tz.sqlite_date_expr("ts", start - 1, start);
            assert_eq!(expr, format!("date(ts + ({offset}), 'unixepoch')"));
            assert_eq!(sqlite_day(&conn, &expr, start - 1), "2026-12-03");
            assert_eq!(sqlite_day(&conn, &expr, start), "2026-12-04");
        }
        Ok(())
    }

    #[test]
    fn sqlite_matches_chrono_at_both_dst_transitions() -> Result<(), AppError> {
        let conn = Connection::open_in_memory()?;
        let tz = UsageTimeZone::Iana(tz::TimeZone::get("America/Los_Angeles").unwrap());
        let spring = Utc
            .with_ymd_and_hms(2026, 3, 8, 10, 0, 0)
            .unwrap()
            .timestamp();
        let fall = Utc
            .with_ymd_and_hms(2026, 11, 1, 9, 0, 0)
            .unwrap()
            .timestamp();
        let expr = tz.sqlite_date_expr("ts", spring - 1, fall + 1);
        assert_eq!(
            expr,
            format!("date(ts + (CASE WHEN ts < {spring} THEN -28800 WHEN ts < {fall} THEN -25200 ELSE -28800 END), 'unixepoch')")
        );
        for transition in [spring, fall] {
            for ts in [transition - 1, transition, transition + 1] {
                assert_eq!(
                    sqlite_day(&conn, &expr, ts),
                    tz.date_from_timestamp(ts)?.to_string()
                );
            }
        }
        Ok(())
    }

    #[test]
    fn transitions_detect_a_change_and_reversal_within_one_week() -> Result<(), AppError> {
        let conn = Connection::open_in_memory()?;
        let tz = UsageTimeZone::Iana(tz::TimeZone::get("America/Recife").unwrap());
        let spring = Utc
            .with_ymd_and_hms(2000, 10, 8, 3, 0, 0)
            .unwrap()
            .timestamp();
        let fall = Utc
            .with_ymd_and_hms(2000, 10, 15, 2, 0, 0)
            .unwrap()
            .timestamp();
        let expr = tz.sqlite_date_expr("ts", spring - 1, fall + 1);
        assert_eq!(
            expr,
            format!("date(ts + (CASE WHEN ts < {spring} THEN -10800 WHEN ts < {fall} THEN -7200 ELSE -10800 END), 'unixepoch')")
        );
        for transition in [spring, fall] {
            for ts in [transition - 1, transition, transition + 1] {
                assert_eq!(
                    sqlite_day(&conn, &expr, ts),
                    tz.date_from_timestamp(ts)?.to_string()
                );
            }
        }
        Ok(())
    }

    #[test]
    fn day_start_handles_skipped_and_repeated_midnight() -> Result<(), AppError> {
        let tz = UsageTimeZone::Iana(tz::TimeZone::get("America/Havana").unwrap());
        for (year, month, day, expected) in [
            (2026, 3, 8, "2026-03-08T01:00:00-04:00"),
            (2025, 11, 2, "2025-11-02T00:00:00-04:00"),
        ] {
            let day = NaiveDate::from_ymd_opt(year, month, day).unwrap();
            let ts = tz.day_start_timestamp(day)?;
            assert_eq!(tz.day_start_rfc3339_opt(day)?.as_deref(), Some(expected));
            assert_eq!(tz.timestamp_to_rfc3339(ts)?, expected);
            assert_eq!(tz.date_from_timestamp(ts)?, day);
        }
        Ok(())
    }

    #[test]
    fn repeated_midnight_uses_the_earlier_instant_with_explicit_rules() -> Result<(), AppError> {
        let tz = UsageTimeZone::Iana(tz::TimeZone::posix("CST5CDT,M3.2.0/0,M11.1.0/1").unwrap());
        let day = NaiveDate::from_ymd_opt(2026, 11, 1).unwrap();
        assert_eq!(
            tz.day_start_rfc3339_opt(day)?.as_deref(),
            Some("2026-11-01T00:00:00-04:00")
        );
        assert_eq!(
            tz.timestamp_to_rfc3339(tz.day_start_timestamp(day)?)?,
            "2026-11-01T00:00:00-04:00"
        );
        Ok(())
    }

    #[test]
    fn skipped_calendar_day_has_no_bucket_and_cutoff_advances_to_the_next_day(
    ) -> Result<(), AppError> {
        let tz = UsageTimeZone::Iana(tz::TimeZone::get("Pacific/Apia").unwrap());
        let skipped = NaiveDate::from_ymd_opt(2011, 12, 30).unwrap();
        assert_eq!(tz.day_start_rfc3339_opt(skipped)?, None);
        assert_eq!(
            tz.timestamp_to_rfc3339(tz.day_start_timestamp(skipped)?)?,
            "2011-12-31T00:00:00+14:00"
        );
        Ok(())
    }

    #[test]
    fn invalid_calendar_dates_return_errors_instead_of_skipped_days() {
        let tz = UsageTimeZone::Iana(tz::TimeZone::get("Pacific/Apia").unwrap());
        for year in [10_000, 40_000] {
            let day = NaiveDate::from_ymd_opt(year, 1, 1).unwrap();
            assert!(tz.day_start_rfc3339_opt(day).is_err());
            assert!(tz.day_start_timestamp(day).is_err());
        }
    }

    #[test]
    fn sqlite_uses_the_start_offset_for_empty_or_reversed_ranges() {
        let tz = UsageTimeZone::Iana(tz::TimeZone::get("America/Los_Angeles").unwrap());
        let winter = Utc
            .with_ymd_and_hms(2026, 12, 4, 0, 0, 0)
            .unwrap()
            .timestamp();
        for end in [winter, winter - 86_400] {
            assert_eq!(
                tz.sqlite_date_expr("ts", winter, end),
                "date(ts + (-28800), 'unixepoch')"
            );
        }
        assert_eq!(
            UsageTimeZone::Local.sqlite_date_expr("ts", winter, winter),
            "date(ts, 'unixepoch', 'localtime')"
        );
    }

    #[test]
    fn sqlite_clamps_out_of_range_bounds_without_overflow() {
        let tz = UsageTimeZone::Iana(tz::TimeZone::get("Asia/Taipei").unwrap());
        for (extreme, bound) in [(i64::MIN, Timestamp::MIN), (i64::MAX, Timestamp::MAX)] {
            assert_eq!(
                tz.sqlite_date_expr("ts", extreme, extreme),
                tz.sqlite_date_expr("ts", bound.as_second(), bound.as_second())
            );
        }
    }

    #[test]
    fn invalid_timestamps_return_errors() {
        let tz = UsageTimeZone::Iana(tz::TimeZone::get("Asia/Taipei").unwrap());
        for ts in [i64::MIN, i64::MAX] {
            assert!(tz.date_from_timestamp(ts).is_err());
            assert!(tz.naive_datetime_from_timestamp(ts).is_err());
            assert!(tz.timestamp_to_rfc3339(ts).is_err());
        }
    }

    #[test]
    #[cfg(unix)]
    fn system_zoneinfo_ignores_tzdir() -> Result<(), AppError> {
        const CHILD: &str = "CC_SWITCH_USAGE_ZONEINFO_CHILD";
        if std::env::var_os(CHILD).is_none() {
            let dir = tempfile::tempdir().unwrap();
            std::fs::create_dir(dir.path().join("America")).unwrap();
            // A valid TZif v1 file with a single fixed +01:00 rule.
            let mut tzif = b"TZif".to_vec();
            tzif.extend_from_slice(&[0; 16]);
            for count in [0_i32, 0, 0, 0, 1, 4] {
                tzif.extend_from_slice(&count.to_be_bytes());
            }
            tzif.extend_from_slice(&3600_i32.to_be_bytes());
            tzif.extend_from_slice(&[0, 0]);
            tzif.extend_from_slice(b"NEW\0");
            std::fs::write(dir.path().join("America/Havana"), tzif).unwrap();
            let output = std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "services::usage_timezone::tests::system_zoneinfo_ignores_tzdir",
                    "--nocapture",
                ])
                .env(CHILD, "1")
                .env("TZDIR", dir.path())
                .env("TZ", "America/Los_Angeles")
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "Load current system zoneinfo independently of TZDIR: {}",
                String::from_utf8_lossy(&output.stderr)
            );
            println!("{}", String::from_utf8_lossy(&output.stdout));
            return Ok(());
        }

        let name = "America/Havana";
        let bytes = std::fs::read(format!("/usr/share/zoneinfo/{name}")).unwrap();
        let system = tz::TimeZone::tzif(name, &bytes).unwrap();
        let ts = chrono::DateTime::parse_from_rfc3339("2026-12-04T00:30:00-04:00")
            .unwrap()
            .timestamp();
        let timestamp = Timestamp::from_second(ts).unwrap();
        // Prove the fixture really redirects Jiff's global database.
        assert_eq!(
            tz::TimeZone::get(name)
                .unwrap()
                .to_offset(timestamp)
                .seconds(),
            3600
        );
        let resolved = UsageTimeZone::resolve_for_command(Some(name));
        let expected = UsageTimeZone::Iana(system);
        assert_eq!(
            resolved.date_from_timestamp(ts)?,
            expected.date_from_timestamp(ts)?
        );
        assert_eq!(
            resolved.timestamp_to_rfc3339(ts)?,
            expected.timestamp_to_rfc3339(ts)?
        );
        let day = expected.date_from_timestamp(ts)?;
        assert_eq!(
            resolved.day_start_timestamp(day)?,
            expected.day_start_timestamp(day)?
        );
        assert_eq!(
            resolved.sqlite_date_expr("ts", ts, ts),
            expected.sqlite_date_expr("ts", ts, ts)
        );
        println!("OS {name} rule: {}", resolved.timestamp_to_rfc3339(ts)?);
        Ok(())
    }

    #[test]
    fn command_zone_accepts_iana_and_falls_back_for_missing_or_invalid_names() {
        let name = if iana_time_zone::get_timezone().ok().as_deref() == Some("Asia/Taipei") {
            "Asia/Kathmandu"
        } else {
            "Asia/Taipei"
        };
        assert_eq!(
            UsageTimeZone::resolve_for_command(Some(&format!(" {name} "))),
            UsageTimeZone::Iana(tz::TimeZone::get(name).unwrap())
        );
        for invalid in ["", "Not/A_Time_Zone", "+08:00", "CST5CDT,M3.2.0,M11.1.0"] {
            assert!(
                tz::TimeZone::get(invalid).is_err(),
                "IANA lookup must reject {invalid:?}"
            );
        }
        let system = UsageTimeZone::system_default();
        for input in [
            None,
            Some(""),
            Some("  "),
            Some("Not/A_Time_Zone"),
            Some("+08:00"),
            Some("CST5CDT,M3.2.0,M11.1.0"),
            Some("../etc/localtime"),
        ] {
            assert_eq!(UsageTimeZone::resolve_for_command(input), system);
        }
    }
}
