//! Calendar conversions shared by usage queries and daily rollups.

use crate::error::AppError;
use chrono::{DateTime, Datelike, FixedOffset, Local, NaiveDate, NaiveDateTime, TimeZone};
use jiff::{tz, Timestamp};
use std::fmt::Write;

// Includes the oldest fallback segment as well as the recent exact segments.
const MAX_OFFSET_SEGMENTS: usize = 256;

#[cfg(target_os = "linux")]
fn load_iana(name: &str) -> Option<tz::TimeZone> {
    // Follow the WebView's TZDIR selection and accept Jiff's database cache.
    tz::TimeZone::get(name).ok()
}

#[cfg(all(unix, not(target_os = "linux")))]
static SYSTEM_ZONEINFO: std::sync::OnceLock<Option<tz::TimeZoneDatabase>> =
    std::sync::OnceLock::new();

#[cfg(all(unix, not(target_os = "linux")))]
fn load_iana(name: &str) -> Option<tz::TimeZone> {
    // Jiff revalidates cached TZif modification times after its five-minute
    // TTL, so sharing the database still picks up system rule updates.
    let db =
        SYSTEM_ZONEINFO.get_or_init(|| tz::TimeZoneDatabase::from_dir("/usr/share/zoneinfo").ok());
    load_iana_from_db_or_global(db.as_ref(), name)
}

#[cfg(not(unix))]
fn load_iana(name: &str) -> Option<tz::TimeZone> {
    // Windows uses the platform bundle shipped with the Jiff dependency.
    tz::TimeZone::get(name).ok()
}

#[cfg(all(unix, any(not(target_os = "linux"), test)))]
fn load_iana_from_db_or_global(
    db: Option<&tz::TimeZoneDatabase>,
    name: &str,
) -> Option<tz::TimeZone> {
    db.and_then(|db| db.get(name).ok())
        .or_else(|| tz::TimeZone::get(name).ok())
}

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

        load_iana(name).map(Self::Iana)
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
                let ambiguous = tz.to_ambiguous_zoned(date.at(0, 0, 0, 0));
                let start = match ambiguous.offset() {
                    tz::AmbiguousOffset::Gap { .. } => ambiguous.compatible(),
                    _ => ambiguous.earlier(),
                }
                .map_err(|_| invalid_day())?;
                if start.date() != date {
                    return Ok(None);
                }
                self.datetime_from_timestamp(start.timestamp().as_second())
                    .map(Some)
            }
            Self::Local => (0..24)
                .filter_map(|hour| day.and_hms_opt(hour, 0, 0))
                .find_map(|time| {
                    Local
                        .from_local_datetime(&time)
                        .earliest()
                        .filter(|dt| dt.date_naive() == day)
                })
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
        let latest_ts = Timestamp::from_second(max_ts.max(min_ts)).unwrap();
        let latest_offset = tz.to_offset(latest_ts).seconds();
        let mut transitions: Vec<(i64, i32)> = Vec::new();
        let mut earliest_offset = latest_offset;
        if min_ts < max_ts {
            // preceding is exclusive. One nanosecond includes a transition
            // exactly at max_ts, including the last representable second.
            let mut cursor = Timestamp::new(max_ts, 1).unwrap();
            for transition in tz.preceding(cursor) {
                let previous = transition.timestamp();
                let previous_ts = previous.as_second();
                if previous >= cursor || previous_ts <= min_ts {
                    break;
                }
                cursor = previous;
                let before = Timestamp::from_second(previous_ts - 1).unwrap();
                let offset = tz.to_offset(before).seconds();
                if offset == earliest_offset {
                    continue;
                }
                if transitions.len() == MAX_OFFSET_SEGMENTS - 1 {
                    log::warn!(
                        "Usage time zone offset segments limited to {MAX_OFFSET_SEGMENTS}; \
                         timestamps before {} use offset {earliest_offset} seconds",
                        transitions.last().unwrap().0
                    );
                    break;
                }
                transitions.push((previous_ts, offset));
                earliest_offset = offset;
            }
        }

        if transitions.is_empty() {
            return format!("date({col} + ({latest_offset}), 'unixepoch')");
        }

        let mut expr = format!("date({col} + (CASE");
        for (transition, offset) in transitions.iter().rev() {
            write!(expr, " WHEN {col} < {transition} THEN {offset}").unwrap();
        }
        write!(expr, " ELSE {latest_offset} END), 'unixepoch')").unwrap();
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

    #[cfg(unix)]
    fn fixed_offset_tzif(offset_seconds: i32) -> Vec<u8> {
        // A valid TZif v1 file with one fixed offset rule.
        let mut bytes = b"TZif".to_vec();
        bytes.extend_from_slice(&[0; 16]);
        for count in [0_i32, 0, 0, 0, 1, 4] {
            bytes.extend_from_slice(&count.to_be_bytes());
        }
        bytes.extend_from_slice(&offset_seconds.to_be_bytes());
        bytes.extend_from_slice(&[0, 0]);
        bytes.extend_from_slice(b"NEW\0");
        bytes
    }

    #[test]
    #[cfg(unix)]
    fn directory_loader_falls_back_for_missing_directory_or_zone() {
        let dir = tempfile::tempdir().unwrap();
        let expected = tz::TimeZone::get("Asia/Taipei").unwrap();
        let missing = tz::TimeZoneDatabase::from_dir(dir.path().join("missing")).ok();
        assert_eq!(
            load_iana_from_db_or_global(missing.as_ref(), "Asia/Taipei"),
            Some(expected.clone()),
            "Fall back to the global database when the system directory is unavailable"
        );
        std::fs::write(dir.path().join("UTC"), fixed_offset_tzif(0)).unwrap();
        let db = tz::TimeZoneDatabase::from_dir(dir.path()).unwrap();
        assert_eq!(
            load_iana_from_db_or_global(Some(&db), "Asia/Taipei"),
            Some(expected),
            "Fall back when the system directory exists but lacks the requested zone"
        );
    }

    #[test]
    #[cfg(unix)]
    fn directory_loader_prefers_the_supplied_zoneinfo_rules() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("Asia")).unwrap();
        std::fs::write(dir.path().join("Asia/Taipei"), fixed_offset_tzif(3600)).unwrap();
        let db = tz::TimeZoneDatabase::from_dir(dir.path()).unwrap();
        let zone = load_iana_from_db_or_global(Some(&db), "Asia/Taipei").unwrap();
        assert_eq!(zone.to_offset(Timestamp::UNIX_EPOCH).seconds(), 3600);
        assert_eq!(
            tz::TimeZone::get("Asia/Taipei")
                .unwrap()
                .to_offset(Timestamp::UNIX_EPOCH)
                .seconds(),
            28_800
        );
    }

    #[test]
    #[cfg(windows)]
    fn windows_commands_and_system_default_use_iana_rules() {
        let Ok(name) = iana_time_zone::get_timezone() else {
            return;
        };
        let resolved = UsageTimeZone::resolve_for_command(Some(&name));
        assert!(
            matches!(&resolved, UsageTimeZone::Iana(_)),
            "Resolve the Windows system zone as IANA: {name}"
        );
        assert!(!resolved.sqlite_date_expr("ts", 0, 1).contains("localtime"));
        let system = UsageTimeZone::system_default();
        assert!(
            matches!(&system, UsageTimeZone::Iana(_)),
            "Use IANA rules for Windows background rollups: {name}"
        );
        assert!(!system.sqlite_date_expr("ts", 0, 1).contains("localtime"));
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
    fn three_hour_midnight_gap_keeps_the_start_in_the_same_day() -> Result<(), AppError> {
        let tz = UsageTimeZone::Iana(tz::TimeZone::get("Antarctica/Casey").unwrap());
        let day = NaiveDate::from_ymd_opt(2016, 10, 22).unwrap();
        assert_eq!(
            tz.day_start_rfc3339_opt(day)?.as_deref(),
            Some("2016-10-22T03:00:00+11:00")
        );
        let start = tz.day_start_timestamp(day)?;
        assert_eq!(tz.timestamp_to_rfc3339(start)?, "2016-10-22T03:00:00+11:00");
        assert_eq!(tz.date_from_timestamp(start)?, day);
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
    fn limited_segments_keep_recent_dst_dates_exact_in_sqlite() -> Result<(), AppError> {
        let conn = Connection::open_in_memory()?;
        let zone = tz::TimeZone::get("America/Los_Angeles").unwrap();
        let tz = UsageTimeZone::Iana(zone.clone());
        let end = Utc
            .with_ymd_and_hms(2026, 12, 4, 0, 0, 0)
            .unwrap()
            .timestamp();
        let expr = tz.sqlite_date_expr("ts", i64::MIN, end);
        assert!(expr.matches(" WHEN ").count() < MAX_OFFSET_SEGMENTS);
        assert_eq!(
            expr,
            tz.sqlite_date_expr("ts", Timestamp::MIN.as_second(), end)
        );
        for transition in [
            Utc.with_ymd_and_hms(2026, 3, 8, 10, 0, 0)
                .unwrap()
                .timestamp(),
            Utc.with_ymd_and_hms(2026, 11, 1, 9, 0, 0)
                .unwrap()
                .timestamp(),
        ] {
            for ts in [transition - 1, transition, transition + 1] {
                assert_eq!(
                    sqlite_day(&conn, &expr, ts),
                    tz.date_from_timestamp(ts)?.to_string()
                );
            }
        }
        // The leading segment uses the offset before the oldest transition.
        let earliest: i64 = expr
            .split(" WHEN ts < ")
            .nth(1)
            .unwrap()
            .split_whitespace()
            .next()
            .unwrap()
            .parse()
            .unwrap();
        let before = Timestamp::from_second(earliest - 1).unwrap();
        assert!(expr.contains(&format!(
            " WHEN ts < {earliest} THEN {}",
            zone.to_offset(before).seconds()
        )));
        for ts in [earliest - 1, earliest, earliest + 1, end] {
            assert_eq!(
                sqlite_day(&conn, &expr, ts),
                tz.date_from_timestamp(ts)?.to_string()
            );
        }
        Ok(())
    }

    #[test]
    fn limited_segments_handle_the_maximum_timestamp_in_sqlite() -> Result<(), AppError> {
        let conn = Connection::open_in_memory()?;
        let zone = tz::TimeZone::get("America/Los_Angeles").unwrap();
        let tz = UsageTimeZone::Iana(zone.clone());
        let expr = tz.sqlite_date_expr("ts", i64::MIN, i64::MAX);
        assert_eq!(expr.matches(" WHEN ").count(), MAX_OFFSET_SEGMENTS - 1);
        assert_eq!(
            expr,
            tz.sqlite_date_expr("ts", Timestamp::MIN.as_second(), Timestamp::MAX.as_second())
        );
        let earliest: i64 = expr
            .split(" WHEN ts < ")
            .nth(1)
            .unwrap()
            .split_whitespace()
            .next()
            .unwrap()
            .parse()
            .unwrap();
        let before = Timestamp::from_second(earliest - 1).unwrap();
        assert!(expr.contains(&format!(
            " WHEN ts < {earliest} THEN {}",
            zone.to_offset(before).seconds()
        )));
        for ts in [earliest - 1, earliest, earliest + 1] {
            assert_eq!(
                sqlite_day(&conn, &expr, ts),
                tz.date_from_timestamp(ts)?.to_string()
            );
        }
        let max = Timestamp::MAX.as_second();
        assert_eq!(
            sqlite_day(&conn, &expr, max),
            tz.date_from_timestamp(max)?.to_string()
        );
        // Exercise both offsets at recent transitions near the upper bound.
        for transition in zone.preceding(Timestamp::MAX).take(2) {
            let t = transition.timestamp().as_second();
            for ts in [t - 1, t, t + 1] {
                assert_eq!(
                    sqlite_day(&conn, &expr, ts),
                    tz.date_from_timestamp(ts)?.to_string()
                );
            }
        }
        Ok(())
    }

    #[test]
    fn unix_epoch_uses_each_zones_actual_calendar_date() -> Result<(), AppError> {
        let conn = Connection::open_in_memory()?;
        for (name, expected) in [
            ("Asia/Taipei", "1970-01-01"),
            ("America/Los_Angeles", "1969-12-31"),
        ] {
            let tz = UsageTimeZone::Iana(tz::TimeZone::get(name).unwrap());
            let expr = tz.sqlite_date_expr("ts", 0, 0);
            assert_eq!(sqlite_day(&conn, &expr, 0), expected);
            assert_eq!(tz.date_from_timestamp(0)?.to_string(), expected);
        }
        Ok(())
    }

    #[test]
    fn reversed_transition_search_preserves_inclusive_range_endpoints() -> Result<(), AppError> {
        let conn = Connection::open_in_memory()?;
        let tz = UsageTimeZone::Iana(tz::TimeZone::get("America/Los_Angeles").unwrap());
        let transition = Utc
            .with_ymd_and_hms(2026, 3, 8, 10, 0, 0)
            .unwrap()
            .timestamp();
        let ending_at_transition = tz.sqlite_date_expr("ts", transition - 1, transition);
        assert_eq!(
            ending_at_transition,
            format!(
                "date(ts + (CASE WHEN ts < {transition} THEN -28800 ELSE -25200 END), 'unixepoch')"
            )
        );
        assert_eq!(
            tz.sqlite_date_expr("ts", transition, transition + 1),
            "date(ts + (-25200), 'unixepoch')"
        );
        for ts in [transition - 1, transition] {
            assert_eq!(
                sqlite_day(&conn, &ending_at_transition, ts),
                tz.date_from_timestamp(ts)?.to_string()
            );
        }
        Ok(())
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
    fn platform_zoneinfo_loading_handles_tzdir() -> Result<(), AppError> {
        const CHILD: &str = "CC_SWITCH_USAGE_ZONEINFO_CHILD";
        if std::env::var_os(CHILD).is_none() {
            let dir = tempfile::tempdir().unwrap();
            std::fs::create_dir(dir.path().join("America")).unwrap();
            std::fs::write(dir.path().join("America/Havana"), fixed_offset_tzif(3600)).unwrap();
            let output = std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "services::usage_timezone::tests::platform_zoneinfo_loading_handles_tzdir",
                    "--nocapture",
                ])
                .env(CHILD, "1")
                .env("TZDIR", dir.path())
                .env("TZ", "America/Los_Angeles")
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "Load time zone rules using the platform selection policy: {}",
                String::from_utf8_lossy(&output.stderr)
            );
            println!("{}", String::from_utf8_lossy(&output.stdout));
            return Ok(());
        }

        let name = "America/Havana";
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
        #[cfg(target_os = "linux")]
        let expected = UsageTimeZone::Iana(tz::TimeZone::get(name).unwrap());
        #[cfg(not(target_os = "linux"))]
        let expected = {
            let db = tz::TimeZoneDatabase::from_dir("/usr/share/zoneinfo").ok();
            UsageTimeZone::Iana(load_iana_from_db_or_global(db.as_ref(), name).unwrap())
        };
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
