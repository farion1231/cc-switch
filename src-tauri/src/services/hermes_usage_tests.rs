use super::read_profiles;
use rusqlite::Connection;
use std::{fs, path::Path};
use tempfile::tempdir;

const SCHEMA: &str = "
    CREATE TABLE sessions(id TEXT PRIMARY KEY, content TEXT, api_call_count INTEGER);
    INSERT INTO sessions VALUES ('s', 'not usage data', 999);
    CREATE TABLE session_model_usage (
        session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
        model TEXT NOT NULL,
        billing_provider TEXT NOT NULL DEFAULT '',
        billing_base_url TEXT NOT NULL DEFAULT '',
        billing_mode TEXT NOT NULL DEFAULT '',
        task TEXT NOT NULL DEFAULT '',
        api_call_count INTEGER NOT NULL DEFAULT 0,
        input_tokens INTEGER NOT NULL DEFAULT 0,
        output_tokens INTEGER NOT NULL DEFAULT 0,
        cache_read_tokens INTEGER NOT NULL DEFAULT 0,
        cache_write_tokens INTEGER NOT NULL DEFAULT 0,
        reasoning_tokens INTEGER NOT NULL DEFAULT 0,
        estimated_cost_usd REAL NOT NULL DEFAULT 0,
        actual_cost_usd REAL NOT NULL DEFAULT 0,
        cost_status TEXT,
        cost_source TEXT,
        first_seen REAL,
        last_seen REAL,
        PRIMARY KEY (session_id, model, billing_provider, billing_base_url, billing_mode, task)
    );";

fn database(home: &Path) -> Connection {
    fs::create_dir_all(home).unwrap();
    Connection::open(home.join("state.db")).unwrap()
}

fn daily_database(home: &Path) -> Connection {
    let db = database(home);
    db.execute_batch("PRAGMA journal_mode=WAL; PRAGMA wal_autocheckpoint=0;")
        .unwrap();
    db.execute_batch(SCHEMA).unwrap();
    db.execute_batch("INSERT INTO session_model_usage
        (session_id,model,billing_provider,billing_base_url,task,api_call_count,input_tokens,output_tokens,cache_read_tokens,cache_write_tokens,reasoning_tokens)
        VALUES ('s','m','direct','a','',4,30,9,10,7,8),
               ('s','aux','direct','a','vision',1,5,0,0,0,0),
               ('s','m','other','b','',1,3,1,0,0,0),
               ('s','next','other','b','',1,4,1,0,0,0),
               ('s','ambiguous','direct','a','',1,9,1,0,0,0),
               ('s','ambiguous','direct','b','',1,9,1,0,0,0),
               ('s','over','direct','a','',2,6,1,0,0,0);").unwrap();
    db.execute(
        "UPDATE session_model_usage SET first_seen = ?1, last_seen = ?1",
        [local_epoch("2026-12-12 00:01:00,000")],
    )
    .unwrap();
    db
}

fn put_log(home: &Path, filename: &str, content: impl AsRef<[u8]>) {
    let logs = home.join("logs");
    fs::create_dir_all(&logs).unwrap();
    fs::write(logs.join(filename), content).unwrap();
}

const BEFORE_MIDNIGHT: &str = "2026-12-11 23:59:59,123 INFO [s] agent.conversation_loop: API call #1: model=m provider=direct in=24 out=4 total=28 latency=0.1s cache=10/24 (42%) write=4 id=fixture upstream=test\n";
const AFTER_MIDNIGHT: &str = "2026-12-12 00:00:00,456 INFO [s] agent.conversation_loop: API call #1: model=m provider=direct in=13 out=3 total=16 latency=0.2s write=3\n";

fn local_epoch(stamp: &str) -> f64 {
    use chrono::{Local, NaiveDateTime, TimeZone};
    let wall = NaiveDateTime::parse_from_str(stamp, "%Y-%m-%d %H:%M:%S,%3f").unwrap();
    Local
        .from_local_datetime(&wall)
        .latest()
        .unwrap()
        .timestamp_millis() as f64
        / 1000.0
}

#[test]
fn daily_excludes_equal_and_smaller_logs_after_source_last_seen() {
    let root = tempdir().unwrap();
    let db = database(root.path());
    db.execute_batch("PRAGMA journal_mode=WAL; PRAGMA wal_autocheckpoint=0;")
        .unwrap();
    db.execute_batch(SCHEMA).unwrap();
    db.execute(
        "INSERT INTO session_model_usage
         (session_id, model, billing_provider, api_call_count, input_tokens, output_tokens,
          cache_write_tokens, first_seen, last_seen)
         VALUES ('s', 'm', 'direct', 1, 10, 3, 3, ?1, ?1),
                ('s', 'partial', 'direct', 2, 20, 6, 6, ?1, ?1),
                ('s', 'unknown-date', 'direct', 1, 10, 3, 3, NULL, NULL)",
        [local_epoch("2026-12-10 23:59:59,999")],
    )
    .unwrap();
    put_log(
        root.path(),
        "agent.log",
        [
            AFTER_MIDNIGHT.to_owned(),
            AFTER_MIDNIGHT.replace("model=m", "model=partial"),
            AFTER_MIDNIGHT.replace("model=m", "model=unknown-date"),
        ]
        .concat(),
    );
    let result = super::read_daily(root.path(), None).unwrap();
    assert_eq!(result.logs, super::daily::LogCoverage::Scanned);
    assert_eq!(
        result.days.len(),
        0,
        "post-bound or undated evidence assigned"
    );
    assert_eq!(result.unassigned_tokens, 64);
}

#[test]
fn daily_preserves_pre_midnight_log_when_first_persistence_was_after_midnight() {
    let root = tempdir().unwrap();
    let db = daily_database(root.path());
    db.execute(
        "UPDATE session_model_usage SET first_seen = ?1, last_seen = ?1",
        [local_epoch("2026-12-12 00:00:00,456")],
    )
    .unwrap();
    put_log(
        root.path(),
        "agent.log",
        [
            BEFORE_MIDNIGHT,
            AFTER_MIDNIGHT,
            "2026-12-12 00:00:00,457 INFO [s] agent.conversation_loop: API call #2: model=m provider=direct in=1 out=1 total=2 latency=0.1s\n",
        ]
        .concat(),
    );
    let result = super::read_daily(root.path(), None).unwrap();
    assert_eq!(result.days.len(), 2);
    assert_eq!(result.days[0].date, "2026-12-11");
    assert_eq!(result.days[0].total_tokens, 28);
    assert_eq!(result.days[1].date, "2026-12-12");
    assert_eq!(result.days[1].total_tokens, 16);
    assert_eq!(result.unassigned_tokens, 53);
}

#[cfg(windows)]
#[test]
fn daily_accepts_windows_fixed_log_entries_with_different_case() {
    for (dir, file) in [
        ("logs", "agent.log"),
        ("Logs", "agent.log"),
        ("logs", "AGENT.LOG"),
    ] {
        let root = tempdir().unwrap();
        let _db = daily_database(root.path());
        let logs = root.path().join(dir);
        fs::create_dir(&logs).unwrap();
        fs::write(logs.join(file), AFTER_MIDNIGHT).unwrap();
        let result = super::read_daily(root.path(), None).unwrap();
        assert_eq!(
            result.logs,
            super::daily::LogCoverage::Scanned,
            "{dir}/{file}"
        );
        assert_eq!(result.days[0].total_tokens, 16);
        assert_eq!(result.unassigned_tokens, 81);
    }
}

#[test]
fn daily_reconciles_wal_source_rows_without_guessing_or_double_counting() {
    let root = tempdir().unwrap();
    let _db = daily_database(root.path());
    put_log(
        root.path(),
        "agent.log.1",
        BEFORE_MIDNIGHT.replace("\n", "\r\n"),
    );
    put_log(root.path(), "agent.log", [BEFORE_MIDNIGHT, AFTER_MIDNIGHT, concat!(
        "2026-12-12 00:00:01,000 INFO [s] agent.conversation_loop: API call #3: model=m provider=other in=3 out=1 total=4 latency=0.1s\n",
        "2026-12-12 00:00:02,000 INFO [s] agent.conversation_loop: API call #4: model=next provider=other in=4 out=1 total=5 latency=0.1s\n",
        "2026-12-12 00:00:03,000 INFO [s] agent.conversation_loop: API call #5: model=ambiguous provider=direct in=9 out=1 total=10 latency=0.1s\n",
        "2026-12-12 00:00:04,000 INFO [s] agent.conversation_loop: API call #6: model=over provider=direct in=3 out=1 total=4 latency=0.1s\n",
        "2026-12-12 00:00:05,000 INFO [s] agent.conversation_loop: API call #7: model=over provider=direct in=4 out=0 total=4 latency=0.1s\n",
        "2026-12-12 00:00:06,000 INFO agent.conversation_loop: API call #8: model=m provider=direct in=5 out=0 total=5 latency=0.1s\n",
        "2026-12-12 00:00:07,000 INFO [s] agent.conversation_loop: API call #9: model=m provider=direct in=? out=? total=? latency=0.1s usage=unavailable\n",
        "2026-12-12 00:00:08,000 INFO [s] agent.conversation_loop: API call #10: model=m provider=direct in=5 out=0 total=4 latency=0.1s\n",
        "2026-02-30 00:00:09,000 INFO [s] agent.conversation_loop: API call #11: model=m provider=direct in=5 out=0 total=5 latency=0.1s\n",
        "2026-12-12 00:00:10,000 INFO [s] agent.conversation_loop: API call #12: model=aux provider=direct in=5 out=0 total=5 latency=0.1s\n",
        "2026-12-12 00:00:11,000 INFO [other-session] agent.conversation_loop: API call #13: model=m provider=direct in=5 out=0 total=5 latency=0.1s\n",
    )].concat());
    let result = super::read_daily(root.path(), None).unwrap();
    let days: Vec<_> = result
        .days
        .iter()
        .map(|day| (day.date.as_str(), day.total_tokens))
        .collect();
    assert_eq!(days, [("2026-12-11", 28), ("2026-12-12", 25)]);
    assert_eq!(result.unassigned_tokens, 44);
    let total: i64 = read_profiles(root.path()).unwrap()[0]
        .rows
        .as_ref()
        .unwrap()
        .iter()
        .map(|row| row.total_tokens)
        .sum();
    assert_eq!(
        total,
        result.unassigned_tokens + days.iter().map(|(_, n)| n).sum::<i64>()
    );
}

#[test]
fn daily_reads_only_the_selected_profiles_fixed_log_names() {
    let root = tempdir().unwrap();
    let _default = daily_database(root.path());
    let work = root.path().join("profiles/work");
    let _work = daily_database(&work);
    put_log(root.path(), "agent.log", BEFORE_MIDNIGHT);
    put_log(&work, "agent.log.4", BEFORE_MIDNIGHT);
    let result = super::read_daily(root.path(), Some("work")).unwrap();
    assert_eq!(result.logs, super::daily::LogCoverage::Missing);
    assert!(result.days.is_empty());
    assert_eq!(result.unassigned_tokens, 97);
    assert!(super::read_daily(root.path(), Some("../work")).is_none());
    put_log(&work, "agent.log", AFTER_MIDNIGHT);
    let result = super::read_daily(&work, Some("work")).unwrap();
    assert_eq!(result.days[0].total_tokens, 16);
}

#[test]
fn daily_all_profiles_keeps_source_dimensions_and_reconciles_each_wal() {
    use super::daily::{read_daily_profiles, LogCoverage};

    let root = tempdir().unwrap();
    let work = root.path().join("profiles/work");
    let _default = daily_database(root.path());
    let _work = daily_database(&work);
    let _broken = database(&root.path().join("profiles/old"));
    #[cfg(unix)]
    std::os::unix::fs::symlink(&work, root.path().join("profiles/zzalias")).unwrap();
    #[cfg(windows)]
    assert!(std::process::Command::new("cmd.exe")
        .current_dir(root.path())
        .args([
            "/d",
            "/c",
            "mklink",
            "/J",
            r"profiles\zzalias",
            r"profiles\work"
        ])
        .output()
        .unwrap()
        .status
        .success());
    put_log(root.path(), "agent.log.1", BEFORE_MIDNIGHT);
    put_log(root.path(), "agent.log", [BEFORE_MIDNIGHT,
        "2026-12-11 23:59:59,456 INFO [s] agent.conversation_loop: API call #2: model=m provider=other in=3 out=1 total=4 latency=0.1s\n",
        "2026-12-11 23:59:59,789 INFO [s] agent.conversation_loop: API call #3: model=ambiguous provider=direct in=9 out=1 total=10 latency=0.1s\n",
    ].concat());
    put_log(&work, "agent.log", AFTER_MIDNIGHT);

    let all = read_daily_profiles(root.path(), None, true).unwrap();
    assert_eq!(
        all.iter().map(|p| p.name.as_deref()).collect::<Vec<_>>(),
        [None, Some("old"), Some("work")]
    );
    assert!(all[1].usage.is_none());
    for (index, date, expected) in [(0, "2026-12-11", 32), (2, "2026-12-12", 16)] {
        let result = all[index].usage.as_ref().unwrap();
        assert_eq!(result.logs, LogCoverage::Scanned);
        assert_eq!(result.days.len(), 1);
        assert_eq!(result.days[0].date, date);
        assert_eq!(result.days[0].total_tokens, expected);
        let breakdown = &result.days[0].models;
        assert_eq!(breakdown[0].model, "m");
        assert_eq!(breakdown[0].billing_provider, "direct");
        if index == 0 {
            assert_eq!(breakdown[0].total_tokens, 28);
            assert_eq!(breakdown[1].billing_provider, "other");
            assert_eq!(breakdown[1].total_tokens, 4);
        }
        assert_eq!(
            breakdown.iter().map(|row| row.total_tokens).sum::<i64>(),
            expected
        );
        assert_eq!(
            result
                .sources
                .iter()
                .map(|row| row.total_tokens)
                .sum::<i64>(),
            97
        );
        assert_eq!(
            result
                .sources
                .iter()
                .find(|row| row.model == "ambiguous")
                .unwrap()
                .total_tokens,
            20
        );
        assert_eq!(result.unassigned_tokens + expected, 97);
    }
    let single = read_daily_profiles(root.path(), Some("work"), false).unwrap();
    assert_eq!(single.len(), 1);
    assert_eq!(single[0].name.as_deref(), Some("work"));
}

#[cfg(any(unix, windows))]
fn link_state_db(target: &Path, profile: &Path) {
    fs::create_dir_all(profile).unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(target, profile.join("state.db")).unwrap();
    #[cfg(windows)]
    std::os::windows::fs::symlink_file(target, profile.join("state.db")).unwrap();
}

#[cfg(any(unix, windows))]
fn check_alias_keeps_work_profile(alias: &str, link: impl FnOnce(&Path, &Path)) {
    use super::daily::{read_daily_profiles, LogCoverage};

    let root = tempdir().unwrap();
    let work = root.path().join("profiles/work");
    let _db = daily_database(&work);
    put_log(&work, "agent.log", AFTER_MIDNIGHT);
    let alias_home = root.path().join("profiles").join(alias);
    link(&work, &alias_home);
    assert_eq!(
        alias_home.join("state.db").canonicalize().unwrap(),
        work.join("state.db").canonicalize().unwrap()
    );

    for all in [true, false] {
        let profiles = read_daily_profiles(root.path(), (!all).then_some("work"), all).unwrap();
        assert_eq!(profiles.len(), 1, "daily: {alias}, all={all}");
        let usage = profiles[0].usage.as_ref().unwrap();
        assert_eq!(usage.logs, LogCoverage::Scanned, "{alias}, all={all}");
        assert_eq!(usage.days.len(), 1);
        assert_eq!(usage.days[0].date, "2026-12-12", "{alias}, all={all}");
        assert_eq!(usage.days[0].total_tokens, 16);
        assert_eq!(usage.unassigned_tokens, 81);
        assert_eq!(profiles[0].name.as_deref(), Some("work"));
    }
    assert!(read_daily_profiles(root.path(), Some(alias), false)
        .unwrap()
        .is_empty());
    let profiles = read_profiles(root.path()).unwrap();
    assert_eq!(profiles.len(), 1);
    assert_eq!(profiles[0].name.as_deref(), Some("work"));
    assert_eq!(
        profiles[0]
            .rows
            .as_ref()
            .unwrap()
            .iter()
            .map(|row| row.total_tokens)
            .sum::<i64>(),
        97
    );
}

#[cfg(any(unix, windows))]
#[test]
fn directory_profile_alias_never_shadows_work() {
    for alias in ["alias", "zzalias"] {
        check_alias_keeps_work_profile(alias, |work, alias_home| {
            #[cfg(unix)]
            std::os::unix::fs::symlink(work, alias_home).unwrap();
            #[cfg(windows)]
            {
                let output = std::process::Command::new("cmd.exe")
                    .current_dir(work.parent().unwrap())
                    .args(["/d", "/c", "mklink", "/J"])
                    .arg(alias_home.file_name().unwrap())
                    .arg("work")
                    .output()
                    .unwrap();
                assert!(output.status.success(), "mklink /J failed: {output:?}");
            }
        });
    }
}

#[cfg(any(unix, windows))]
#[test]
#[cfg_attr(windows, ignore = "needs Windows file symlink permission")]
fn database_file_alias_never_substitutes_its_log_date() {
    for alias in ["alias", "zzalias"] {
        check_alias_keeps_work_profile(alias, |work, alias_home| {
            link_state_db(&work.join("state.db"), alias_home);
            put_log(
                alias_home,
                "agent.log",
                AFTER_MIDNIGHT.replace("2026-12-12", "2026-12-11"),
            );
        });
    }
}

#[cfg(any(unix, windows))]
#[test]
#[cfg_attr(windows, ignore = "needs Windows file symlink permission")]
fn database_file_alias_without_discovered_owner_keeps_only_cumulative_usage() {
    use super::daily::{read_daily_profiles, LogCoverage};

    let root = tempdir().unwrap();
    let home = root.path().join("configured");
    let outside = root.path().join("outside");
    let _db = daily_database(&outside);
    link_state_db(&outside.join("state.db"), &home);
    put_log(&home, "agent.log", BEFORE_MIDNIGHT);
    put_log(&outside, "agent.log", AFTER_MIDNIGHT);

    let profiles = read_profiles(&home).unwrap();
    assert_eq!(profiles.len(), 1);
    assert_eq!(profiles[0].name, None);
    assert_eq!(
        profiles[0]
            .rows
            .as_ref()
            .unwrap()
            .iter()
            .map(|row| row.total_tokens)
            .sum::<i64>(),
        97
    );
    for all in [true, false] {
        let profiles = read_daily_profiles(&home, None, all).unwrap();
        assert_eq!(profiles.len(), 1);
        let usage = profiles[0].usage.as_ref().unwrap();
        assert_eq!(usage.logs, LogCoverage::Missing);
        assert_eq!(usage.bytes_read, 0);
        assert!(usage.days.is_empty());
        assert_eq!(usage.unassigned_tokens, 97);
    }
}

#[cfg(any(unix, windows))]
#[test]
fn daily_rejects_logs_linked_to_another_profile() {
    let root = tempdir().unwrap();
    let work = root.path().join("profiles/work");
    let _db = daily_database(&work);
    put_log(root.path(), "agent.log", BEFORE_MIDNIGHT);
    #[cfg(unix)]
    std::os::unix::fs::symlink(root.path().join("logs"), work.join("logs")).unwrap();
    #[cfg(windows)]
    {
        let result = std::process::Command::new("cmd.exe")
            .current_dir(root.path())
            .args(["/d", "/c", "mklink", "/J", r"profiles\work\logs", "logs"])
            .output()
            .unwrap();
        assert!(result.status.success(), "mklink /J failed");
    }
    let result = super::read_daily(root.path(), Some("work")).unwrap();
    assert!(result.days.is_empty());
    assert_eq!(result.unassigned_tokens, 97);
    assert_eq!(result.bytes_read, 0);
}

#[test]
fn daily_tail_is_bounded_even_with_an_overlong_line() {
    let root = tempdir().unwrap();
    let _db = daily_database(root.path());
    let logs = root.path().join("logs");
    fs::create_dir(&logs).unwrap();
    let mut file = fs::File::create(logs.join("agent.log")).unwrap();
    use std::io::{Seek, SeekFrom, Write};
    let length = 128 * 1024 * 1024;
    file.set_len(length).unwrap();
    file.seek(SeekFrom::End(0)).unwrap();
    let traffic =
        "2026-12-12 00:00:01,000 INFO agent.conversation_loop: synthetic fixture\n".repeat(65_536);
    writeln!(file, "\n{traffic}{AFTER_MIDNIGHT}").unwrap();
    let start = std::time::Instant::now();
    let result = super::read_daily(root.path(), None).unwrap();
    assert_eq!(result.logs, super::daily::LogCoverage::Limited);
    assert_eq!(result.days[0].total_tokens, 16);
    assert_eq!(result.bytes_read, 5 * 1024 * 1024);
    eprintln!(
        "synthetic fixture: {length} bytes plus tail; read {} bytes in {:?}",
        result.bytes_read,
        start.elapsed()
    );
}

#[test]
fn daily_never_reads_hard_linked_logs_or_returns_identifiers() {
    let root = tempdir().unwrap();
    let work = root.path().join("profiles/work");
    let _db = daily_database(&work);
    put_log(root.path(), "agent.log", BEFORE_MIDNIGHT);
    put_log(&work, "agent.log", AFTER_MIDNIGHT);
    fs::hard_link(
        root.path().join("logs/agent.log"),
        work.join("logs/agent.log.1"),
    )
    .unwrap();
    let result = super::read_daily(root.path(), Some("work")).unwrap();
    assert_eq!(result.bytes_read, AFTER_MIDNIGHT.len() as u64);
    assert_eq!(
        serde_json::to_value(result).unwrap(),
        serde_json::json!({
            "days": [{"date": "2026-12-12", "totalTokens": 16, "models": [
                {"model": "m", "billingProvider": "direct", "totalTokens": 16}
            ]}],
            "sources": [
                {"model": "ambiguous", "billingProvider": "direct", "totalTokens": 20},
                {"model": "aux", "billingProvider": "direct", "totalTokens": 5},
                {"model": "m", "billingProvider": "direct", "totalTokens": 56},
                {"model": "m", "billingProvider": "other", "totalTokens": 4},
                {"model": "next", "billingProvider": "other", "totalTokens": 5},
                {"model": "over", "billingProvider": "direct", "totalTokens": 7}
            ],
            "unassignedTokens": 81,
            "logs": "limited"
        })
    );
}

#[test]
fn daily_bad_db_and_conflicting_duplicate_do_not_guess() {
    let root = tempdir().unwrap();
    let db = database(root.path());
    put_log(root.path(), "agent.log", BEFORE_MIDNIGHT);
    assert!(super::read_daily(root.path(), None).is_none());
    drop(db);
    let _db = daily_database(root.path());
    put_log(
        root.path(),
        "agent.log.1",
        BEFORE_MIDNIGHT.replace("out=4 total=28", "out=3 total=27"),
    );
    let result = super::read_daily(root.path(), None).unwrap();
    assert!(result.days.is_empty());
    assert_eq!(result.unassigned_tokens, 97);
}

#[test]
fn aggregates_wal_counters_across_days_without_double_counting_tokens_or_cost() {
    let root = tempdir().unwrap();
    let db = database(root.path());
    db.execute_batch("PRAGMA journal_mode=WAL; PRAGMA wal_autocheckpoint=0;")
        .unwrap();
    db.execute_batch(SCHEMA).unwrap();
    db.execute_batch(
        "INSERT INTO session_model_usage VALUES
         ('s','m','direct','route-1','metered','',7,100,30,50,20,12,0.12,0.07,'actual','provider_cost_api',1,172801),
         ('s','m','direct','route-2','metered','',2,10,3,5,2,1,0.03,0,'estimated',NULL,1,86401),
         ('s','m','direct','route-1','metered','vision',3,2,1,0,0,0,0,0,'unknown',NULL,2,3),
         ('s','m','direct','route-3','subscription_included','',5,1,1,0,0,0,0,12,'actual',NULL,2,3),
         ('s','m','other','','metered','',0,2,3,0,0,0,0,0,'unknown',NULL,2,3);",
    ).unwrap();
    let main_file = root.path().join("state.db");
    let wal_file = root.path().join("state.db-wal");
    let before = (fs::read(&main_file).unwrap(), fs::read(&wal_file).unwrap());
    let profiles = read_profiles(root.path()).unwrap();
    let rows = profiles[0].rows.as_ref().unwrap();
    assert_eq!(rows.len(), 4);
    let main = rows
        .iter()
        .find(|row| {
            row.billing_provider == "direct" && row.task.is_empty() && !row.subscription_included
        })
        .unwrap();
    assert_eq!(
        (main.api_calls, main.total_tokens, main.reasoning_tokens),
        (9, 220, 13)
    );
    assert_eq!(
        (
            main.input_tokens,
            main.output_tokens,
            main.cache_read_tokens,
            main.cache_write_tokens
        ),
        (110, 33, 55, 22)
    );
    assert_eq!(main.actual_cost_usd, Some(0.07));
    assert!((main.estimated_cost_usd.unwrap() - 0.15).abs() < 1e-12);
    let included = rows.iter().find(|row| row.subscription_included).unwrap();
    assert_eq!(
        (
            included.api_calls,
            included.actual_cost_usd,
            included.estimated_cost_usd
        ),
        (5, None, None)
    );
    assert!(rows
        .iter()
        .any(|row| row.task == "vision" && row.api_calls == 3 && row.estimated_cost_usd.is_none()));
    assert!(rows
        .iter()
        .any(|row| row.billing_provider == "other" && row.api_calls == 0));
    assert_eq!(
        (fs::read(main_file).unwrap(), fs::read(wal_file).unwrap()),
        before
    );
}

#[test]
fn cumulative_amounts_survive_changes_to_the_same_source_keys_last_status() {
    let root = tempdir().unwrap();
    let db = database(root.path());
    db.execute_batch(SCHEMA).unwrap();
    // Match Hermes's cost accumulation and latest-status update on key conflict.
    let upsert = "INSERT INTO session_model_usage
        (session_id, model, actual_cost_usd, estimated_cost_usd, cost_status, api_call_count)
        VALUES ('s', ?1, ?2, ?3, ?4, 1)
        ON CONFLICT(session_id, model, billing_provider, billing_base_url, billing_mode, task)
        DO UPDATE SET actual_cost_usd = actual_cost_usd + excluded.actual_cost_usd,
            estimated_cost_usd = estimated_cost_usd + excluded.estimated_cost_usd,
            api_call_count = api_call_count + excluded.api_call_count,
            cost_status = COALESCE(excluded.cost_status, cost_status)";
    let actual = (0.07, 0.0, "actual");
    let estimate = (0.0, 0.05, "estimated");
    let unknown = (0.0, 0.0, "unknown");
    for (model, calls, expected) in [
        (
            "actual-then-estimate",
            vec![actual, estimate],
            (Some(0.07), Some(0.05)),
        ),
        (
            "estimate-then-actual",
            vec![estimate, actual],
            (Some(0.07), Some(0.05)),
        ),
        (
            "actual-then-unknown",
            vec![actual, unknown],
            (Some(0.07), None),
        ),
        (
            "mixed-then-unknown",
            vec![estimate, actual, unknown],
            (Some(0.07), Some(0.05)),
        ),
        ("unknown", vec![unknown], (None, None)),
        ("free-actual", vec![(0.0, 0.0, "actual")], (Some(0.0), None)),
        (
            "free-estimate",
            vec![(0.0, 0.0, "estimated")],
            (None, Some(0.0)),
        ),
    ] {
        for (actual, estimated, status) in &calls {
            db.execute(upsert, (model, actual, estimated, status))
                .unwrap();
        }
        let profiles = read_profiles(root.path()).unwrap();
        let row = profiles[0]
            .rows
            .as_ref()
            .unwrap()
            .iter()
            .find(|row| row.model == model)
            .unwrap();
        assert_eq!(row.api_calls, calls.len() as i64, "{model}");
        assert_eq!(
            (row.actual_cost_usd, row.estimated_cost_usd),
            expected,
            "{model}"
        );
    }
}

#[test]
fn discovers_profiles_from_root_or_active_profile_and_isolates_unavailable_stores() {
    let root = tempdir().unwrap();
    let folder = root.path().join("profiles");
    let work = folder.join("work");
    database(root.path()).execute_batch(SCHEMA).unwrap();
    database(&work).execute_batch(SCHEMA).unwrap();
    database(&folder.join("default"))
        .execute_batch(SCHEMA)
        .unwrap();
    database(&folder.join("old"))
        .execute_batch("CREATE TABLE session_model_usage(model TEXT);")
        .unwrap();
    database(&folder.join("no-table"));
    fs::create_dir(folder.join("broken")).unwrap();
    fs::write(folder.join("broken/state.db"), b"not SQLite").unwrap();
    fs::create_dir(folder.join("no-db")).unwrap();
    let nested = work.join("nested");
    fs::create_dir(&nested).unwrap();
    for home in [
        root.path(),
        work.as_path(),
        &folder.join("broken/../work"),
        &nested.join(".."),
    ] {
        let profiles = read_profiles(home).unwrap();
        let names: Vec<_> = profiles
            .iter()
            .map(|profile| profile.name.as_deref())
            .collect();
        assert_eq!(
            names,
            [
                None,
                Some("broken"),
                Some("no-table"),
                Some("old"),
                Some("work")
            ]
        );
        assert_eq!(
            profiles
                .iter()
                .map(|profile| profile.rows.as_ref().map(Vec::len))
                .collect::<Vec<_>>(),
            [Some(0), None, None, None, Some(0)]
        );
        assert!(!folder.join("no-db/state.db").exists());
    }
    assert!(read_profiles(&folder.join("missing-home"))
        .unwrap()
        .iter()
        .all(|profile| profile.name.as_deref() != Some("missing-home")));
}

#[test]
fn non_directory_profiles_does_not_hide_the_default_database() {
    let root = tempdir().unwrap();
    database(root.path()).execute_batch(SCHEMA).unwrap();
    fs::write(root.path().join("profiles"), b"not a directory").unwrap();

    let profiles = read_profiles(root.path()).unwrap();
    assert_eq!(profiles.len(), 1);
    assert_eq!(profiles[0].name, None);
    assert_eq!(profiles[0].rows.as_ref().map(Vec::len), Some(0));
}

#[cfg(windows)]
#[test]
fn equivalent_windows_profiles_spelling_preserves_the_family() {
    let root = tempdir().unwrap();
    let work = root.path().join("profiles/work");
    for (home, model) in [
        (root.path().to_path_buf(), "default-model"),
        (root.path().join("profiles/other"), "other-model"),
        (work.clone(), "work-model"),
    ] {
        let db = database(&home);
        db.execute_batch(SCHEMA).unwrap();
        db.execute(
            "INSERT INTO session_model_usage (session_id, model) VALUES ('s', ?1)",
            [model],
        )
        .unwrap();
    }

    let mixed_case = root.path().join("Profiles/work");
    assert_eq!(
        mixed_case.canonicalize().unwrap(),
        work.canonicalize().unwrap()
    );
    for home in [&work, &mixed_case] {
        let profiles = read_profiles(home).unwrap();
        let assignments: Vec<_> = profiles
            .iter()
            .map(|profile| {
                (
                    profile.name.as_deref(),
                    profile.rows.as_ref().unwrap()[0].model.as_str(),
                )
            })
            .collect();
        assert_eq!(
            assignments,
            [
                (None, "default-model"),
                (Some("other"), "other-model"),
                (Some("work"), "work-model")
            ]
        );
    }
}

#[cfg(unix)]
#[test]
fn uppercase_profiles_suffix_remains_a_custom_root_on_unix() {
    let root = tempdir().unwrap();
    let work = root.path().join("Profiles/work");
    database(&work).execute_batch(SCHEMA).unwrap();
    database(root.path());

    let profiles = read_profiles(&work).unwrap();
    assert_eq!(profiles.len(), 1);
    assert_eq!(profiles[0].name, None);
    assert_eq!(profiles[0].rows.as_ref().map(Vec::len), Some(0));
}

#[test]
fn skips_deleted_profiles_invalid_ids_and_non_databases() {
    let root = tempdir().unwrap();
    let folder = root.path().join("profiles");
    database(root.path()).execute_batch(SCHEMA).unwrap();
    for name in [
        "work_2",
        ".stash",
        "retired",
        "Uppercase",
        "-hidden",
        &"x".repeat(65),
    ] {
        database(&folder.join(name)).execute_batch(SCHEMA).unwrap();
    }
    fs::create_dir_all(folder.join(".deleted")).unwrap();
    fs::write(folder.join(".deleted/retired"), b"incomplete\n").unwrap();
    fs::create_dir_all(folder.join("ghost/state.db")).unwrap();
    let profiles = read_profiles(root.path()).unwrap();
    let names: Vec<_> = profiles
        .iter()
        .map(|profile| profile.name.as_deref())
        .collect();
    assert_eq!(names, [None, Some("work_2")]);
}

#[cfg(any(unix, windows))]
#[test]
fn linked_configuration_root_does_not_discover_the_targets_profile_family() {
    let root = tempdir().unwrap();
    let archive = root.path().join("archive");
    let work = archive.join("profiles/work");
    database(&archive).execute_batch(SCHEMA).unwrap();
    database(&archive.join("profiles/sibling"))
        .execute_batch(SCHEMA)
        .unwrap();
    database(&work.join("profiles/local"))
        .execute_batch(SCHEMA)
        .unwrap();
    let db = daily_database(&work);
    put_log(&work, "agent.log", AFTER_MIDNIGHT);
    db.execute(
        "INSERT INTO session_model_usage (session_id, model) VALUES ('s', 'linked-root')",
        [],
    )
    .unwrap();

    let chosen = root.path().join("chosen");
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&work, &chosen).unwrap();
        std::os::unix::fs::symlink(work.join("profiles/local"), work.join("profiles/z-alias"))
            .unwrap();
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // A junction exercises directory aliases without Windows symlink privileges.
        let result = std::process::Command::new("cmd.exe")
            .current_dir(root.path())
            .args(["/d", "/c"])
            .raw_arg(r"mklink /J chosen archive\profiles\work && mklink /J chosen\profiles\z-alias chosen\profiles\local")
            .output()
            .unwrap();
        assert!(result.status.success(), "mklink /J failed: {:?}", result);
    }
    assert_eq!(chosen.canonicalize().unwrap(), work.canonicalize().unwrap());
    assert_eq!(
        chosen
            .join("profiles/z-alias/state.db")
            .canonicalize()
            .unwrap(),
        work.join("profiles/local/state.db").canonicalize().unwrap()
    );
    let profiles = read_profiles(&chosen).unwrap();
    let names: Vec<_> = profiles
        .iter()
        .map(|profile| profile.name.as_deref())
        .collect();
    assert_eq!(names, [None, Some("local")]);
    assert!(profiles[0]
        .rows
        .as_ref()
        .unwrap()
        .iter()
        .any(|row| row.model == "linked-root"));
    let usage = super::read_daily(&chosen, None).unwrap();
    assert_eq!(usage.days.len(), 1);
    assert_eq!(usage.days[0].date, "2026-12-12");
    assert_eq!(usage.days[0].total_tokens, 16);
}

#[cfg(unix)]
#[test]
fn symlinked_profile_database_is_not_counted_twice() {
    let root = tempdir().unwrap();
    database(root.path()).execute_batch(SCHEMA).unwrap();
    let alias = root.path().join("profiles/alias");
    fs::create_dir_all(&alias).unwrap();
    std::os::unix::fs::symlink(root.path().join("state.db"), alias.join("state.db")).unwrap();
    assert_eq!(read_profiles(root.path()).unwrap().len(), 1);
}
