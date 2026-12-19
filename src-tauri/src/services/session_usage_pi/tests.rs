use super::*;
use serde_json::json;
use std::fs::FileTimes;
use std::io::Write;

fn session_path(root: &Path, name: &str) -> PathBuf {
    root.join(format!("{name}.jsonl"))
}

fn write_lines(path: &Path, lines: &[&str]) {
    let mut file = File::create(path).expect("create session");
    for line in lines {
        writeln!(file, "{line}").expect("write session line");
    }
}

fn write_nested_lines(path: &Path, lines: &[&str]) {
    fs::create_dir_all(path.parent().expect("session parent")).expect("create session parent");
    write_lines(path, lines);
}

fn session_header(id: &str, parent: Option<&Path>) -> String {
    let mut header = json!({
        "type": "session",
        "version": 3,
        "id": id,
        "timestamp": "2023-11-14T22:13:20Z",
        "cwd": "/work",
    });
    if let Some(parent) = parent {
        header["parentSession"] = Value::from(parent.to_string_lossy());
    }
    header.to_string()
}

fn run_session(stem: &Path, run: &str) -> PathBuf {
    stem.join(run).join("run-0").join("session.jsonl")
}

fn projection_line(
    id: &str,
    timestamp: &str,
    tool_name: &str,
    details: Value,
    input: u32,
) -> String {
    json!({
        "type": "message",
        "id": id,
        "parentId": null,
        "timestamp": timestamp,
        "message": {
            "role": "toolResult",
            "toolCallId": format!("call-{id}"),
            "toolName": tool_name,
            "content": [{"type": "text", "text": "done"}],
            "details": details,
            "usage": {
                "input": input,
                "output": 2,
                "cacheRead": 5,
                "cacheWrite": 2,
                "totalTokens": 999,
                "cost": {"input": 0, "output": 0, "cacheRead": 0, "cacheWrite": 0, "total": 0}
            }
        }
    })
    .to_string()
}

fn pi_rows_input_and_unknown(db: &Database) -> Result<(i64, i64, i64), AppError> {
    let conn = lock_conn!(db.conn);
    let totals = conn.query_row(
        "SELECT COUNT(*), COALESCE(SUM(input_tokens), 0), COALESCE(SUM(model = 'unknown'), 0)
             FROM proxy_request_logs WHERE data_source = 'pi_session'",
        [],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
    )?;
    Ok(totals)
}

fn set_child_cutoff(db: &Database, seconds: i64) -> Result<(), AppError> {
    let conn = lock_conn!(db.conn);
    conn.execute(
        "INSERT OR REPLACE INTO session_log_sync
             (file_path, last_modified, last_line_offset, last_synced_at)
             VALUES (?1, 0, 0, ?2)",
        rusqlite::params![PI.cutoff_key.expect("Pi cutoff key"), seconds],
    )?;
    Ok(())
}

fn assistant_line(id: &str, timestamp: &str, input: u32) -> String {
    format!(
        r#"{{"type":"message","id":"{id}","parentId":null,"timestamp":"{timestamp}","message":{{"role":"assistant","content":[{{"type":"text","text":"ok"}}],"provider":"fixture-provider","model":"fixture-model","responseId":"reused-response-id","timestamp":1700000000000,"usage":{{"input":{input},"output":2,"cacheRead":5,"cacheWrite":2,"totalTokens":999,"cost":{{"input":0,"output":0,"cacheRead":0,"cacheWrite":0,"total":0}}}},"stopReason":"stop"}}}}"#
    )
}

fn assistant_child(id: &str, parent: &str) -> String {
    assistant_line(id, "2023-11-14T22:13:21Z", 10)
        .replace(r#""parentId":null"#, &format!(r#""parentId":"{parent}""#))
}

fn assert_reasoning_effort(
    db: &Database,
    line: &str,
    expected: Option<&str>,
) -> Result<(), AppError> {
    let entry: Value = serde_json::from_str(line).unwrap();
    let record = parse_usage_record(&PI, &entry, "session", None, 0).unwrap();
    let detail = db.get_request_detail(&record.request_id)?.unwrap();
    assert_eq!(detail.reasoning_effort.as_deref(), expected);
    Ok(())
}

#[test]
fn reasoning_effort_follows_parent_branches_across_incremental_sync() -> Result<(), AppError> {
    let temp = tempfile::tempdir().unwrap();
    let path = session_path(temp.path(), "reasoning-branches");
    let first = assistant_child("first", "high");
    let second = assistant_child("second", "low");
    let branch = assistant_child("branch", "first");
    let disabled = assistant_child("disabled", "off");
    let unknown = assistant_child("unknown", "missing");
    write_lines(
        &path,
        &[
            r#"{"type":"session","version":3,"id":"reasoning"}"#,
            r#"{"type":"thinking_level_change","id":"high","parentId":null,"thinkingLevel":"high"}"#,
            &first,
            r#"{"type":"thinking_level_change","id":"low","parentId":"first","thinkingLevel":"low"}"#,
            &second,
        ],
    );
    let db = Database::memory()?;
    let initial = sync_pi_files(&db, &PI, std::slice::from_ref(&path));
    assert!(initial.errors.is_empty(), "{:?}", initial.errors);
    assert_eq!(initial.imported, 2);
    assert_reasoning_effort(&db, &first, Some("high"))?;
    assert_reasoning_effort(&db, &second, Some("low"))?;

    // Only the database cursor carries state across passes; the appended
    // branch points back before the last level change in the original file.
    {
        let mut writer = fs::OpenOptions::new().append(true).open(&path).unwrap();
        writeln!(writer, "{branch}").unwrap();
        let disable = r#"{"type":"thinking_level_change","id":"off","parentId":"branch","thinkingLevel":"off"}"#;
        writeln!(writer, "{disable}").unwrap();
        writeln!(writer, "{disabled}").unwrap();
        writeln!(writer, "{unknown}").unwrap();
    }
    let appended = sync_pi_files(&db, &PI, std::slice::from_ref(&path));
    assert!(appended.errors.is_empty(), "{:?}", appended.errors);
    assert_eq!((appended.imported, appended.skipped), (3, 0));
    assert_reasoning_effort(&db, &branch, Some("high"))?;
    assert_reasoning_effort(&db, &disabled, Some("off"))?;
    assert_reasoning_effort(&db, &unknown, None)?;
    let serialized: String = lock_conn!(db.conn).query_row(
        "SELECT parser_state FROM session_log_sync WHERE file_path = ?1",
        [path.to_string_lossy().as_ref()],
        |row| row.get(0),
    )?;
    let context: PiReasoningCache = serde_json::from_str(&serialized).unwrap();
    assert!(!context.recent_levels.iter().any(|(id, _)| id == "unknown"));
    Ok(())
}

#[test]
fn reasoning_cache_stays_bounded_and_recovers_old_branches_without_reimport() -> Result<(), AppError>
{
    let temp = tempfile::tempdir().unwrap();
    let path = session_path(temp.path(), "bounded-reasoning");
    let first = assistant_child("first", "high");
    let tail_id = format!("node-{}", MAX_REASONING_CACHE_ENTRIES * 16 - 1);
    let last = assistant_child("last", &tail_id);
    write_lines(
        &path,
        &[
            r#"{"type":"session","version":3,"id":"bounded-reasoning"}"#,
            r#"{"type":"thinking_level_change","id":"high","parentId":null,"thinkingLevel":"high"}"#,
            &first,
            r#"{"type":"message","id":"unknown","parentId":null,"message":{"role":"user"}}"#,
            r#"{"type":"thinking_level_change","id":"low","parentId":"first","thinkingLevel":"low"}"#,
        ],
    );
    {
        let mut writer =
            std::io::BufWriter::new(fs::OpenOptions::new().append(true).open(&path).unwrap());
        let mut parent = "low".to_string();
        for index in 0..MAX_REASONING_CACHE_ENTRIES * 16 {
            let id = format!("node-{index}");
            writeln!(
                writer,
                "{}",
                serde_json::json!({
                    "type": "message", "id": id, "parentId": parent,
                    "message": {"role": "user", "content": "continue"}
                })
            )
            .unwrap();
            parent = id;
        }
        writeln!(writer, "{last}").unwrap();
        writer.flush().unwrap();
    }
    let db = Database::memory()?;
    let initial = sync_pi_files(&db, &PI, std::slice::from_ref(&path));
    assert!(initial.errors.is_empty(), "{:?}", initial.errors);
    assert_eq!(initial.imported, 2);
    assert_reasoning_effort(&db, &first, Some("high"))?;
    assert_reasoning_effort(&db, &last, Some("low"))?;

    let read_cache = || -> Result<String, AppError> {
        Ok(lock_conn!(db.conn).query_row(
            "SELECT parser_state FROM session_log_sync WHERE file_path = ?1",
            [path.to_string_lossy().as_ref()],
            |row| row.get(0),
        )?)
    };
    let serialized = read_cache()?;
    let cache: PiReasoningCache = serde_json::from_str(&serialized).unwrap();
    assert_eq!(cache.recent_levels.len(), MAX_REASONING_CACHE_ENTRIES);
    assert!(cache.history_omitted);
    assert!(!cache.recent_levels.iter().any(|(id, _)| id == "first"));
    assert!(serialized.len() < 16_384, "{} bytes", serialized.len());

    // Normal continuation still starts after the durable cursor.
    let continued = assistant_child("continued", "last");
    {
        let mut writer = fs::OpenOptions::new().append(true).open(&path).unwrap();
        writeln!(writer, "{continued}").unwrap();
    }
    let appended = sync_pi_files(&db, &PI, std::slice::from_ref(&path));
    assert!(appended.errors.is_empty(), "{:?}", appended.errors);
    assert_eq!((appended.imported, appended.skipped), (1, 0));
    assert_reasoning_effort(&db, &continued, Some("low"))?;

    // Replaying only context must not backfill or modify old detail rows.
    lock_conn!(db.conn).execute(
        "UPDATE proxy_request_logs SET reasoning_effort = NULL, total_cost_usd = '0.42'",
        [],
    )?;
    let cached = assistant_child("cached-before-miss", "continued");
    let branch = assistant_child("old-branch", "first");
    let unknown = assistant_child("unknown-branch", "unknown");
    let missing = assistant_child("missing-branch", "missing");
    let another = assistant_child("another-old-branch", "node-0");
    {
        let mut writer = fs::OpenOptions::new().append(true).open(&path).unwrap();
        for line in [&cached, &branch, &unknown, &missing, &another] {
            writeln!(writer, "{line}").unwrap();
        }
    }
    let branched = sync_pi_files(&db, &PI, std::slice::from_ref(&path));
    assert!(branched.errors.is_empty(), "{:?}", branched.errors);
    assert_eq!((branched.imported, branched.skipped), (5, 0));
    assert_reasoning_effort(&db, &cached, Some("low"))?;
    assert_reasoning_effort(&db, &branch, Some("high"))?;
    assert_reasoning_effort(&db, &unknown, None)?;
    assert_reasoning_effort(&db, &missing, None)?;
    assert_reasoning_effort(&db, &another, Some("low"))?;
    let unchanged: i64 = lock_conn!(db.conn).query_row(
        "SELECT COUNT(*) FROM proxy_request_logs
             WHERE reasoning_effort IS NULL AND total_cost_usd = '0.42'",
        [],
        |row| row.get(0),
    )?;
    assert_eq!(unchanged, 3);
    assert!(read_cache()?.len() < 16_384);

    // Old parents remain resolvable even after all their usage is rolled up.
    assert_eq!(db.rollup_and_prune(30)?, 8);
    let after_prune = assistant_child("after-prune", "first");
    {
        let mut writer = fs::OpenOptions::new().append(true).open(&path).unwrap();
        writeln!(writer, "{after_prune}").unwrap();
    }
    let appended = sync_pi_files(&db, &PI, std::slice::from_ref(&path));
    assert!(appended.errors.is_empty(), "{:?}", appended.errors);
    assert_eq!((appended.imported, appended.skipped), (1, 0));
    assert_reasoning_effort(&db, &after_prune, Some("high"))?;
    let count: i64 =
        lock_conn!(db.conn).query_row("SELECT COUNT(*) FROM proxy_request_logs", [], |row| {
            row.get(0)
        })?;
    assert_eq!(count, 1);
    let cache_before = read_cache()?;
    let unchanged = sync_pi_files(&db, &PI, std::slice::from_ref(&path));
    assert_eq!((unchanged.imported, unchanged.skipped), (0, 0));
    assert_eq!(read_cache()?, cache_before);
    Ok(())
}

#[test]
fn reasoning_cache_preserves_unknown_tails_and_compacts_legacy_checkpoints() -> Result<(), AppError>
{
    let temp = tempfile::tempdir().unwrap();
    let path = session_path(temp.path(), "legacy-checkpoint");
    let first = assistant_child("first", "high");
    write_lines(
        &path,
        &[
            r#"{"type":"session","version":3,"id":"legacy-checkpoint"}"#,
            r#"{"type":"thinking_level_change","id":"high","parentId":null,"thinkingLevel":"high"}"#,
            &first,
        ],
    );
    let db = Database::memory()?;
    assert_eq!(
        sync_pi_files(&db, &PI, std::slice::from_ref(&path)).imported,
        1
    );
    let mut legacy_levels = serde_json::Map::new();
    legacy_levels.insert("first".into(), Value::from("high"));
    legacy_levels.insert("unknown".into(), Value::Null);
    for index in 0..MAX_REASONING_CACHE_ENTRIES * 4 {
        legacy_levels.insert(format!("old-{index}"), Value::from("low"));
    }
    lock_conn!(db.conn).execute(
        "UPDATE session_log_sync SET parser_state = ?1",
        [serde_json::json!({
            "levels_by_entry": legacy_levels, "legacy_level": "high"
        })
        .to_string()],
    )?;
    let branch = assistant_child("branch", "first");
    let unknown = assistant_child("unknown-tail", "missing");
    {
        let mut writer = fs::OpenOptions::new().append(true).open(&path).unwrap();
        writeln!(writer, "{branch}").unwrap();
        writeln!(writer, "{unknown}").unwrap();
    }
    let appended = sync_pi_files(&db, &PI, std::slice::from_ref(&path));
    assert!(appended.errors.is_empty(), "{:?}", appended.errors);
    assert_eq!((appended.imported, appended.skipped), (2, 0));
    assert_reasoning_effort(&db, &branch, Some("high"))?;
    assert_reasoning_effort(&db, &unknown, None)?;
    let serialized: String =
        lock_conn!(db.conn).query_row("SELECT parser_state FROM session_log_sync", [], |row| {
            row.get(0)
        })?;
    let context = PiReasoningContext::from_json(&serialized).unwrap();
    assert!(context.cache.history_omitted);
    assert!(context.cache.recent_levels.len() <= MAX_REASONING_CACHE_ENTRIES);
    assert!(!context.levels_by_entry.contains_key("unknown"));
    assert!(!context.levels_by_entry.contains_key("unknown-tail"));
    let continued = assistant_child("continued", "unknown-tail");
    let entry: Value = serde_json::from_str(&continued).unwrap();
    // Unknown linear tails are known absences, not cache misses.
    assert!(!context.needs_history(&entry, 3));
    {
        let mut writer = fs::OpenOptions::new().append(true).open(&path).unwrap();
        writeln!(writer, "{continued}").unwrap();
    }
    let appended = sync_pi_files(&db, &PI, std::slice::from_ref(&path));
    assert!(appended.errors.is_empty(), "{:?}", appended.errors);
    assert_eq!((appended.imported, appended.skipped), (1, 0));
    assert_reasoning_effort(&db, &continued, None)?;
    Ok(())
}

#[test]
fn reasoning_effort_supports_legacy_sessions_and_resets_after_rewrite() -> Result<(), AppError> {
    let temp = tempfile::tempdir().unwrap();
    let path = session_path(temp.path(), "legacy-reasoning");
    let header = r#"{"type":"session","version":1,"id":"legacy-reasoning"}"#;
    let first = assistant_line("first", "2023-11-14T22:13:21Z", 1)
        .replace(r#""id":"first","parentId":null,"#, "");
    let second = assistant_line("second", "2023-11-14T22:13:22Z", 2)
        .replace(r#""id":"second","parentId":null,"#, "");
    write_lines(
        &path,
        &[
            header,
            r#"{"type":"thinking_level_change","thinkingLevel":"xhigh"}"#,
            &first,
        ],
    );
    let db = Database::memory()?;
    assert_eq!(
        sync_pi_files(&db, &PI, std::slice::from_ref(&path)).imported,
        1
    );
    {
        let mut writer = fs::OpenOptions::new().append(true).open(&path).unwrap();
        writeln!(writer, "{second}").unwrap();
    }
    let appended = sync_pi_files(&db, &PI, std::slice::from_ref(&path));
    assert_eq!((appended.imported, appended.skipped), (1, 0));
    assert_reasoning_effort(&db, &first, Some("xhigh"))?;
    assert_reasoning_effort(&db, &second, Some("xhigh"))?;

    let replacement = assistant_line("replacement", "2023-11-14T22:13:23Z", 3);
    write_lines(&path, &[header, &replacement]);
    assert_eq!(
        sync_pi_files(&db, &PI, std::slice::from_ref(&path)).imported,
        1
    );
    assert_reasoning_effort(&db, &replacement, None)?;
    Ok(())
}

#[test]
fn reasoning_effort_backfills_old_cursors_without_reimporting_usage() -> Result<(), AppError> {
    let temp = tempfile::tempdir().unwrap();
    let path = session_path(temp.path(), "reasoning-backfill");
    let first = assistant_child("first", "high");
    write_lines(
        &path,
        &[
            r#"{"type":"session","version":3,"id":"reasoning-backfill"}"#,
            r#"{"type":"thinking_level_change","id":"high","parentId":null,"thinkingLevel":"high"}"#,
            &first,
        ],
    );
    let db = Database::memory()?;
    assert_eq!(
        sync_pi_files(&db, &PI, std::slice::from_ref(&path)).imported,
        1
    );
    {
        let conn = lock_conn!(db.conn);
        conn.execute("UPDATE proxy_request_logs SET reasoning_effort = NULL", [])?;
        conn.execute("UPDATE session_log_sync SET parser_state = NULL", [])?;
    }
    crate::usage_events::take_test_notify_count();
    let result = sync_pi_files(&db, &PI, std::slice::from_ref(&path));
    assert!(result.errors.is_empty(), "{:?}", result.errors);
    assert_eq!((result.imported, result.skipped), (0, 1));
    assert_eq!(crate::usage_events::take_test_notify_count(), 1);
    assert_reasoning_effort(&db, &first, Some("high"))?;
    let logs = db.get_request_logs(&crate::services::usage_stats::LogFilters::default(), 0, 20)?;
    assert_eq!(logs.total, 1);
    assert_eq!(logs.data[0].input_tokens, 10);
    assert_eq!(logs.data[0].reasoning_effort.as_deref(), Some("high"));
    let unchanged = sync_pi_files(&db, &PI, std::slice::from_ref(&path));
    assert_eq!((unchanged.imported, unchanged.skipped), (0, 0));
    assert_eq!(crate::usage_events::take_test_notify_count(), 0);

    // A metadata rescan must not recreate already rolled-up usage.
    assert_eq!(db.rollup_and_prune(30)?, 1);
    lock_conn!(db.conn).execute("UPDATE session_log_sync SET parser_state = NULL", [])?;
    assert_eq!(
        sync_pi_files(&db, &PI, std::slice::from_ref(&path)).imported,
        0
    );
    let conn = lock_conn!(db.conn);
    let totals: (i64, i64) = conn.query_row(
            "SELECT (SELECT COUNT(*) FROM proxy_request_logs), (SELECT SUM(request_count) FROM usage_daily_rollups)",
            [], |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
    assert_eq!(totals, (0, 1));
    Ok(())
}

#[test]
fn legacy_cursor_backfill_keeps_projections_of_removed_children_uncounted() -> Result<(), AppError>
{
    let temp = tempfile::tempdir().expect("tempdir");
    let agent_dir = temp.path().join("agent");
    let _agent = crate::pi_config::test_support::TestAgentDir::at(&agent_dir);
    let parent = session_path(&agent_dir.join("sessions").join("project"), "parent");
    let child = run_session(&parent.with_extension(""), "run-a");
    let parent_call = assistant_line("p1", "2023-11-14T22:13:21Z", 100)
        .replace(r#""parentId":null"#, r#""parentId":"level""#);
    write_nested_lines(
        &parent,
        &[
            &session_header("session-parent", None),
            r#"{"type":"thinking_level_change","id":"level","parentId":null,"thinkingLevel":"high"}"#,
            &parent_call,
            &projection_line(
                "t-a",
                "2023-11-14T22:13:40Z",
                "subagent",
                json!({"results": [{"sessionFile": child.to_string_lossy()}]}),
                10,
            ),
        ],
    );
    write_nested_lines(
        &child,
        &[
            &session_header("session-a", Some(&parent)),
            &assistant_line("a1", "2023-11-14T22:13:25Z", 10),
        ],
    );
    let db = Database::memory()?;
    set_child_cutoff(&db, 1_700_000_000)?;
    let first = sync_pi_usage(&db)?;
    assert!(first.errors.is_empty(), "{:?}", first.errors);
    assert_eq!(pi_rows_input_and_unknown(&db)?, (2, 110, 0));

    // Cursors saved before thinking levels were recorded; the child run
    // was cleaned up afterwards. The projection that the child's own rows
    // already account for must stay out of the upgrade backfill.
    {
        let conn = lock_conn!(db.conn);
        conn.execute("UPDATE proxy_request_logs SET reasoning_effort = NULL", [])?;
        conn.execute("UPDATE session_log_sync SET parser_state = NULL", [])?;
    }
    fs::remove_file(&child).unwrap();
    let upgraded = sync_pi_usage(&db)?;
    assert!(upgraded.errors.is_empty(), "{:?}", upgraded.errors);
    assert_eq!(upgraded.imported, 0);
    assert_eq!(pi_rows_input_and_unknown(&db)?, (2, 110, 0));
    assert_reasoning_effort(&db, &parent_call, Some("high"))?;
    assert!(crate::services::session_usage::load_sync_cursors(&db)?
        [parent.to_string_lossy().as_ref()]
    .parser_state
    .is_some());
    Ok(())
}

fn set_modified(path: &Path, modified: std::time::SystemTime) {
    File::options()
        .write(true)
        .open(path)
        .expect("open session for timestamp restore")
        .set_times(FileTimes::new().set_modified(modified))
        .expect("restore session timestamp");
}

fn subagent_entry(mode: &str, results: Value) -> Value {
    serde_json::json!({
        "type": "message", "id": "subagent-result",
        "timestamp": "2023-11-14T22:14:20Z",
        "message": {
            "role": "toolResult", "toolName": "subagent", "toolCallId": "call-1",
            "details": {"mode": mode, "results": results}, "content": [],
        },
    })
}

#[test]
fn official_subagent_modes_import_requests_once_with_original_semantics() -> Result<(), AppError> {
    for mode in ["single", "parallel", "chain"] {
        let temp = tempfile::tempdir().unwrap();
        let path = session_path(temp.path(), mode);
        let child = serde_json::json!({
            "role": "assistant", "provider": "child-provider", "model": "child-model",
            "timestamp": 1700000001000i64, "stopReason": "stop",
            "usage": {"input": 10, "output": 2, "cacheRead": 30, "cacheWrite": 4,
                "cost": {"input": 0.01, "output": 0.02, "cacheRead": 0.003, "cacheWrite": 0.004, "total": 0.037}},
        });
        let entry = subagent_entry(
            mode,
            serde_json::json!([
                {"messages": [child.clone(), {"role": "toolResult", "usage": {"input": 999}}, child],
                 "usage": {"input": 20, "output": 4, "cacheRead": 60, "cacheWrite": 8, "cost": 0.074}},
                {"messages": [], "usage": {"input": 0, "output": 0, "cost": 0}},
            ]),
        );
        let header = r#"{"type":"session","version":3,"id":"subagent-session"}"#;
        let main = assistant_line("main", "2023-11-14T22:13:20Z", 1);
        write_lines(&path, &[header, &main, &entry.to_string()]);
        let db = Database::memory()?;
        let first = sync_pi_files(&db, &PI, std::slice::from_ref(&path));
        assert!(first.errors.is_empty(), "{:?}", first.errors);
        assert_eq!(first.imported, 3);
        let repeated = sync_pi_files(&db, &PI, std::slice::from_ref(&path));
        assert_eq!((repeated.imported, repeated.skipped), (0, 0));
        // Copies and rewrites must not import either child again, even
        // though the two genuine requests have identical usage/timestamps.
        let copy = session_path(temp.path(), "copy");
        fs::copy(&path, &copy).unwrap();
        assert_eq!(sync_pi_files(&db, &PI, &[copy]).imported, 0);
        write_lines(&path, &[header, &main, &entry.to_string(), ""]);
        assert_eq!(sync_pi_files(&db, &PI, &[path]).imported, 0);
        let conn = lock_conn!(db.conn);
        let mut stmt = conn.prepare(
            "SELECT input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
                    total_cost_usd, latency_ms, session_id FROM proxy_request_logs
                 WHERE provider_id = 'child-provider' AND model = 'child-model'",
        )?;
        let rows = stmt
            .query_map([], |row| {
                Ok((
                    row.get::<_, u32>(0)?,
                    row.get::<_, u32>(1)?,
                    row.get::<_, u32>(2)?,
                    row.get::<_, u32>(3)?,
                    row.get::<_, String>(4)?,
                    row.get::<_, i64>(5)?,
                    row.get::<_, String>(6)?,
                ))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        assert_eq!(rows.len(), 2);
        for row in rows {
            assert_eq!(
                row,
                (10, 2, 30, 4, "0.037".into(), 0, "subagent-session".into())
            );
        }
    }
    Ok(())
}

#[test]
fn old_cursor_backfills_summary_only_results_and_preserves_scalar_cost() -> Result<(), AppError> {
    let temp = tempfile::tempdir().unwrap();
    let path = session_path(temp.path(), "backfill");
    // The main request has another 9 output/cache tokens.
    let main = assistant_line("main", "2023-11-14T22:13:20Z", 82_961);
    // Synthetic totals exercise backfill; they do not reconstruct the
    // original report's 35 requests.
    let entry = subagent_entry(
        "parallel",
        serde_json::json!([
            {"model": "scout-model", "usage": {"input": 76186, "cost": 0.01}},
            {"model": "planner-model", "usage": {"cacheRead": 280247, "cost": 0.02}},
            {"model": "worker-model", "usage": {"output": 65676, "cost": 0.03}},
        ]),
    );
    write_lines(
        &path,
        &[
            r#"{"type":"session","id":"backfill"}"#,
            &main,
            &entry.to_string(),
        ],
    );
    let db = Database::memory()?;
    let metadata = fs::metadata(&path).unwrap();
    let revision = pi_file_revision(&PI, &path, &metadata, metadata_modified_nanos(&metadata))?;
    {
        let conn = lock_conn!(db.conn);
        let record = parse_usage_record(
            &PI,
            &serde_json::from_str(&main).unwrap(),
            "backfill",
            None,
            0,
        )
        .unwrap();
        assert!(matches!(
            insert_pi_record(&conn, &PI, &record)?,
            PiRecordOutcome::Inserted
        ));
        let old_revision = (revision.encoded(&PI) as u64 & ((1 << REVISION_MARKER_SHIFT) - 1))
            | (0b101 << REVISION_MARKER_SHIFT);
        update_pi_sync_state_on_conn(
            &conn,
            &PI,
            &path.to_string_lossy(),
            revision,
            &ParsedPiFile {
                records: Vec::new(),
                backfill: Vec::new(),
                last_complete_line: 3,
                incomplete_tail: false,
                reasoning_cache: PiReasoningCache::default(),
            },
        )?;
        conn.execute(
            "UPDATE session_log_sync SET last_synced_at = ?1 WHERE file_path = ?2",
            rusqlite::params![old_revision as i64, path.to_string_lossy()],
        )?;
    }
    let result = sync_pi_files(&db, &PI, std::slice::from_ref(&path));
    assert!(result.errors.is_empty(), "{:?}", result.errors);
    assert_eq!((result.imported, result.skipped), (3, 1));
    let repeated = sync_pi_files(&db, &PI, &[path]);
    assert_eq!((repeated.imported, repeated.skipped), (0, 0));
    let conn = lock_conn!(db.conn);
    let total: i64 = conn.query_row(
        "SELECT SUM(input_tokens + output_tokens + cache_read_tokens + cache_creation_tokens)
             FROM proxy_request_logs",
        [],
        |row| row.get(0),
    )?;
    assert_eq!(total, 505_079);
    let cost: String = conn.query_row(
        "SELECT total_cost_usd FROM proxy_request_logs WHERE model = 'planner-model'",
        [],
        |row| row.get(0),
    )?;
    assert_eq!(cost, "0.02");
    Ok(())
}

#[test]
fn top_level_subagent_usage_survives_upgrade_and_rewrite_without_double_counting(
) -> Result<(), AppError> {
    for mode in ["single", "parallel", "chain"] {
        let temp = tempfile::tempdir().unwrap();
        let path = session_path(temp.path(), mode);
        let header = r#"{"type":"session","id":"existing-subagent"}"#;
        let mut entry = subagent_entry(
            mode,
            serde_json::json!([
                {"model": "child-model", "usage": {"input": 600, "output": 60, "cost": 0.3}},
                {"model": "child-model", "usage": {"input": 400, "output": 40, "cost": 0.2}},
            ]),
        );
        entry["message"]["usage"] = serde_json::json!({
            "input": 1000, "output": 100, "cost": {"total": 0.5},
        });
        write_lines(&path, &[header, &entry.to_string()]);
        let db = Database::memory()?;
        let metadata = fs::metadata(&path).unwrap();
        let revision = pi_file_revision(&PI, &path, &metadata, metadata_modified_nanos(&metadata))?;
        // Seed the exact record and cursor produced by the old importer.
        {
            let conn = lock_conn!(db.conn);
            let record = parse_usage_record(&PI, &entry, "existing-subagent", None, 0).unwrap();
            assert!(matches!(
                insert_pi_record(&conn, &PI, &record)?,
                PiRecordOutcome::Inserted
            ));
            update_pi_sync_state_on_conn(
                &conn,
                &PI,
                &path.to_string_lossy(),
                revision,
                &ParsedPiFile {
                    records: Vec::new(),
                    backfill: Vec::new(),
                    last_complete_line: 2,
                    incomplete_tail: false,
                    reasoning_cache: PiReasoningCache::default(),
                },
            )?;
            let old_revision = (revision.encoded(&PI) as u64 & ((1 << REVISION_MARKER_SHIFT) - 1))
                | (0b110 << REVISION_MARKER_SHIFT);
            conn.execute(
                "UPDATE session_log_sync SET last_synced_at = ?1 WHERE file_path = ?2",
                rusqlite::params![old_revision as i64, path.to_string_lossy()],
            )?;
        }
        for rewrite in [false, true] {
            if rewrite {
                write_lines(&path, &[&format!("{header} "), &entry.to_string()]);
            }
            let result = sync_pi_files(&db, &PI, std::slice::from_ref(&path));
            assert!(result.errors.is_empty(), "{:?}", result.errors);
            assert_eq!((result.imported, result.skipped), (0, 1));
            let conn = lock_conn!(db.conn);
            let totals: (i64, i64, f64) = conn.query_row(
                    "SELECT COUNT(*),
                        SUM(input_tokens + output_tokens + cache_read_tokens + cache_creation_tokens),
                        SUM(CAST(total_cost_usd AS REAL)) FROM proxy_request_logs",
                    [],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                )?;
            assert_eq!(totals, (1, 1100, 0.5));
        }
        let repeated = sync_pi_files(&db, &PI, &[path]);
        assert!(repeated.errors.is_empty(), "{:?}", repeated.errors);
        assert_eq!((repeated.imported, repeated.skipped), (0, 0));
    }
    Ok(())
}

#[test]
fn ignores_unrelated_details_and_keeps_failed_child_usage() {
    let mut entry = subagent_entry(
        "single",
        serde_json::json!([
            {"messages": [{"role": "assistant", "stopReason": "aborted",
                "usage": {"input": 3}, "errorMessage": "cancelled"}],
             "usage": {"input": 3}},
        ]),
    );
    let records = parse_subagent_records(&PI, &entry, "session", None, 0).unwrap();
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].status_code, 499);
    assert_eq!(records[0].input_tokens, 3);
    entry["message"]["toolName"] = serde_json::json!("other-plugin");
    assert!(parse_subagent_records(&PI, &entry, "session", None, 0).is_none());
    entry["message"]["toolName"] = serde_json::json!("subagent");
    entry["message"]["details"]["mode"] = serde_json::json!("unknown");
    assert!(parse_subagent_records(&PI, &entry, "session", None, 0).is_none());
}

#[test]
fn pi_subagents_details_with_child_sessions_are_counted_once() -> Result<(), AppError> {
    // pi-subagents reuses the official `subagent` tool name and a similar
    // details shape, but links child session files. Whether or not the
    // projection carries top-level usage, the children are the only count.
    for with_projection_usage in [true, false] {
        let temp = tempfile::tempdir().unwrap();
        let parent = session_path(temp.path(), "parent");
        let child = run_session(&parent.with_extension(""), "run-a");
        let child_message = json!({
            "role": "assistant", "provider": "fixture-provider", "model": "fixture-model",
            "timestamp": 1700000001000i64, "stopReason": "stop",
            "usage": {"input": 10, "output": 2, "cacheRead": 5, "cacheWrite": 2,
                "cost": {"total": 0}},
        });
        let mut entry = subagent_entry(
            "single",
            json!([{
                "sessionFile": child.to_string_lossy(),
                "messages": [child_message],
                "usage": {"input": 10, "output": 2, "cacheRead": 5, "cacheWrite": 2, "cost": 0},
            }]),
        );
        entry["timestamp"] = json!("2023-11-14T22:13:40Z");
        if with_projection_usage {
            entry["message"]["usage"] = json!({
                "input": 10, "output": 2, "cacheRead": 5, "cacheWrite": 2,
                "cost": {"total": 0},
            });
        }
        write_nested_lines(
            &parent,
            &[&session_header("session-parent", None), &entry.to_string()],
        );
        write_nested_lines(
            &child,
            &[
                &session_header("session-a", Some(&parent)),
                &assistant_line("a1", "2023-11-14T22:13:25Z", 10),
            ],
        );

        let db = Database::memory()?;
        set_child_cutoff(&db, 1_700_000_000)?;
        let files = [parent.clone(), child.clone()];
        let result = sync_pi_files(&db, &PI, &files);
        assert!(result.errors.is_empty(), "{:?}", result.errors);
        assert_eq!(pi_rows_input_and_unknown(&db)?, (1, 10, 0));
        let again = sync_pi_files(&db, &PI, &files);
        assert_eq!(again.imported, 0);
        assert!(parse_subagent_records(&PI, &entry, "session-parent", None, 0).is_none());
    }
    Ok(())
}

#[test]
fn oh_my_pi_ignores_official_subagent_details_and_keeps_its_cursors() -> Result<(), AppError> {
    use crate::services::session_usage_omp::OMP;
    let child = json!({
        "role": "assistant", "provider": "child-provider", "model": "child-model",
        "usage": {"input": 10, "output": 2},
    });
    let entry = subagent_entry(
        "single",
        json!([{"messages": [child], "usage": {"input": 10}}]),
    );
    assert!(parse_subagent_records(&OMP, &entry, "session", None, 0).is_none());

    for marker in [0b101u64, 0b110] {
        let temp = tempfile::tempdir().unwrap();
        let path = session_path(temp.path(), "omp-cursor");
        let header = r#"{"type":"session","version":3,"id":"omp-cursor"}"#;
        let main = assistant_line("main", "2023-11-14T22:13:30Z", 1);
        write_lines(&path, &[header, &main, &entry.to_string()]);
        let db = Database::memory()?;
        let first = sync_pi_files(&db, &OMP, std::slice::from_ref(&path));
        assert!(first.errors.is_empty(), "{:?}", first.errors);
        assert_eq!(first.imported, 1);
        let cursors = crate::services::session_usage::load_sync_cursors(&db)?;
        let cursor = &cursors[path.to_string_lossy().as_ref()];
        assert_eq!(
            cursor.last_synced_at as u64 >> REVISION_MARKER_SHIFT,
            LEGACY_REVISION_MARKER
        );
        let revision = (cursor.last_synced_at as u64 & ((1 << REVISION_MARKER_SHIFT) - 1))
            | (marker << REVISION_MARKER_SHIFT);
        lock_conn!(db.conn).execute(
            "UPDATE session_log_sync SET last_synced_at = ?1 WHERE file_path = ?2",
            rusqlite::params![revision as i64, path.to_string_lossy()],
        )?;
        // Oh My Pi's existing cursors stay valid: no rescan, no import.
        let unchanged = sync_pi_files(&db, &OMP, std::slice::from_ref(&path));
        assert!(unchanged.errors.is_empty());
        assert_eq!((unchanged.imported, unchanged.skipped), (0, 0));
    }
    Ok(())
}

#[test]
fn dedup_lookups_use_complete_identity_indexes() -> Result<(), AppError> {
    let db = Database::memory()?;
    let conn = lock_conn!(db.conn);
    for (sql, expected) in [
        (PI_REQUEST_DEDUP_SQL, "(data_source=? AND request_id=?)"),
        (PI_SEMANTIC_DEDUP_SQL, "(data_source=? AND semantic_id=?)"),
        (
            PI_LEGACY_SEMANTIC_DEDUP_SQL,
            "(data_source=? AND semantic_id=? AND has_entry_id=?)",
        ),
    ] {
        let mut statement = conn.prepare(&format!("EXPLAIN QUERY PLAN {sql}"))?;
        let plan = statement
            .query_map(rusqlite::params![PI.data_source, "identity"], |row| {
                row.get::<_, String>(3)
            })?
            .collect::<Result<Vec<_>, _>>()?;
        assert!(
            plan.iter().any(|step| step.contains(expected)),
            "lookup does not constrain the complete identity {expected}: {plan:?}"
        );
    }
    Ok(())
}

#[test]
fn reasoning_effort_backfills_legacy_identity_after_pi_migration() -> Result<(), AppError> {
    let temp = tempfile::tempdir().unwrap();
    let path = session_path(temp.path(), "migrated-reasoning");
    let migrated = assistant_child("generated", "high");
    let legacy = migrated.replace(r#""id":"generated","parentId":"high","#, "");
    write_lines(
        &path,
        &[
            r#"{"type":"session","version":1,"id":"migrated-reasoning"}"#,
            r#"{"type":"thinking_level_change","thinkingLevel":"high"}"#,
            &legacy,
        ],
    );
    let db = Database::memory()?;
    assert_eq!(
        sync_pi_files(&db, &PI, std::slice::from_ref(&path)).imported,
        1
    );
    {
        let conn = lock_conn!(db.conn);
        conn.execute("UPDATE proxy_request_logs SET reasoning_effort = NULL", [])?;
        conn.execute("UPDATE session_log_sync SET parser_state = NULL", [])?;
    }
    write_lines(
        &path,
        &[
            r#"{"type":"session","version":3,"id":"migrated-reasoning"}"#,
            r#"{"type":"thinking_level_change","id":"high","parentId":null,"thinkingLevel":"high"}"#,
            &migrated,
        ],
    );
    let result = sync_pi_files(&db, &PI, std::slice::from_ref(&path));
    assert!(result.errors.is_empty(), "{:?}", result.errors);
    assert_eq!((result.imported, result.skipped), (0, 1));
    assert_reasoning_effort(&db, &legacy, Some("high"))?;
    Ok(())
}

#[test]
fn reasoning_effort_recovers_an_incomplete_level_change() -> Result<(), AppError> {
    let temp = tempfile::tempdir().unwrap();
    let path = session_path(temp.path(), "partial-reasoning");
    let first = assistant_child("first", "high");
    let second = assistant_child("second", "low");
    write_lines(
        &path,
        &[
            r#"{"type":"session","version":3,"id":"partial-reasoning"}"#,
            r#"{"type":"thinking_level_change","id":"high","parentId":null,"thinkingLevel":"high"}"#,
            &first,
        ],
    );
    let db = Database::memory()?;
    assert_eq!(
        sync_pi_files(&db, &PI, std::slice::from_ref(&path)).imported,
        1
    );
    {
        let mut writer = fs::OpenOptions::new().append(true).open(&path).unwrap();
        let partial =
            r#"{"type":"thinking_level_change","id":"low","parentId":"first","thinkingLevel":"lo"#;
        write!(writer, "{partial}").unwrap();
    }
    let incomplete = sync_pi_files(&db, &PI, std::slice::from_ref(&path));
    assert!(incomplete.errors.is_empty(), "{:?}", incomplete.errors);
    assert_eq!((incomplete.imported, incomplete.deferred_files), (0, 1));
    {
        let mut writer = fs::OpenOptions::new().append(true).open(&path).unwrap();
        writer.write_all(b"w\"}\n").unwrap();
        writeln!(writer, "{second}").unwrap();
    }
    assert_eq!(
        sync_pi_files(&db, &PI, std::slice::from_ref(&path)).imported,
        1
    );
    assert_reasoning_effort(&db, &first, Some("high"))?;
    assert_reasoning_effort(&db, &second, Some("low"))?;
    Ok(())
}

#[test]
fn imports_all_pi_usage_carriers_with_source_semantics() -> Result<(), AppError> {
    let temp = tempfile::tempdir().expect("tempdir");
    let path = session_path(temp.path(), "all-carriers");
    write_lines(
        &path,
        &[
            r#"{"type":"session","version":3,"id":"session-a","timestamp":"2023-11-14T22:13:20Z","cwd":"/work"}"#,
            r#"{"type":"thinking_level_change","id":"high","parentId":null,"thinkingLevel":"high"}"#,
            r#"{"type":"message","id":"user","parentId":"high","timestamp":"2023-11-14T22:13:20Z","message":{"role":"user","content":"question"}}"#,
            r#"{"type":"message","id":"assistant","parentId":"user","timestamp":"2023-11-14T22:13:21Z","message":{"role":"assistant","content":[{"type":"text","text":"answer"}],"provider":"custom-pi","model":"requested-model","responseModel":"actual-model","responseId":"response-1","timestamp":1700000000000,"usage":{"input":10,"output":7,"cacheRead":5,"cacheWrite":2,"reasoning":3,"totalTokens":23,"cost":{"input":0.00001,"output":0.000014,"cacheRead":5E-7,"cacheWrite":0.000001,"total":0.0000255}},"stopReason":"stop"}}"#,
            r#"{"type":"message","id":"tool","parentId":"assistant","timestamp":"2023-11-14T22:13:22Z","message":{"role":"toolResult","toolCallId":"tool-1","toolName":"nested","content":[],"usage":{"input":3,"output":4,"cacheRead":1,"cacheWrite":1,"totalTokens":9,"cost":{"input":0,"output":0,"cacheRead":0,"cacheWrite":0,"total":0}}}}"#,
            r#"{"type":"compaction","id":"compact","parentId":"tool","timestamp":"2023-11-14T22:13:23Z","summary":"summary","usage":{"input":11,"output":12,"cacheRead":2,"cacheWrite":3,"totalTokens":28,"cost":{"input":0,"output":0,"cacheRead":0,"cacheWrite":0,"total":0}},"details":{"retainedTail":[{"type":"message","message":{"role":"assistant","usage":{"input":999,"output":999,"cacheRead":999,"cacheWrite":999}}}]}}"#,
            r#"{"type":"branch_summary","id":"branch","parentId":"compact","timestamp":"2023-11-14T22:13:24Z","summary":"branch summary","usage":{"input":13,"output":14,"cacheRead":4,"cacheWrite":5,"totalTokens":36,"cost":{"input":0,"output":0,"cacheRead":0,"cacheWrite":0,"total":0}}}"#,
            r#"{"type":"message","id":"empty-error","parentId":"branch","timestamp":"2023-11-14T22:13:25Z","message":{"role":"assistant","provider":"custom-pi","model":"actual-model","usage":{"input":0,"output":0,"cacheRead":0,"cacheWrite":0,"totalTokens":0,"cost":{"input":0,"output":0,"cacheRead":0,"cacheWrite":0,"total":0}},"stopReason":"error"}}"#,
        ],
    );

    let db = Database::memory()?;
    let result = sync_pi_files(&db, &PI, std::slice::from_ref(&path));
    assert_eq!(result.imported, 5);
    assert!(result.errors.is_empty());

    {
        let conn = lock_conn!(db.conn);
        let totals: (i64, i64, i64, i64, i64) = conn.query_row(
            "SELECT COUNT(*), SUM(input_tokens), SUM(output_tokens),
                        SUM(cache_read_tokens), SUM(cache_creation_tokens)
                 FROM proxy_request_logs WHERE data_source = 'pi_session'",
            [],
            |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                ))
            },
        )?;
        assert_eq!(totals, (5, 37, 37, 12, 11));

        let assistant: (String, String, String, String, i64, i64, String) = conn.query_row(
            "SELECT provider_id, model, request_model, pricing_model, created_at,
                        input_token_semantics, total_cost_usd
                 FROM proxy_request_logs
                 WHERE provider_id = 'custom-pi' AND status_code = 200",
            [],
            |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                    row.get(5)?,
                    row.get(6)?,
                ))
            },
        )?;
        assert_eq!(assistant.0, "custom-pi");
        assert_eq!(assistant.1, "actual-model");
        assert_eq!(assistant.2, "requested-model");
        assert_eq!(assistant.3, "actual-model");
        assert_eq!(assistant.4, 1_700_000_001);
        assert_eq!(assistant.5, INPUT_TOKEN_SEMANTICS_FRESH);
        assert_eq!(
            Decimal::from_str(&assistant.6).expect("reported total"),
            Decimal::from_str("0.0000255").expect("expected total")
        );

        let empty_failure: (i64, i64, String) = conn.query_row(
            "SELECT status_code, input_tokens, error_message
                 FROM proxy_request_logs
                 WHERE provider_id = 'custom-pi' AND status_code = 500",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )?;
        assert_eq!(empty_failure, (500, 0, "Pi request failed".to_string()));
    }

    let providers = db.get_provider_stats(None, None, Some("pi"), None, None)?;
    assert!(providers.iter().any(|provider| {
        provider.provider_id == PI.provider_placeholder && provider.provider_name == "Pi (Session)"
    }));
    let logs = db.get_request_logs(&crate::services::usage_stats::LogFilters::default(), 0, 20)?;
    for log in logs.data {
        let expected = (log.provider_id == "custom-pi").then_some("high");
        assert_eq!(log.reasoning_effort.as_deref(), expected);
    }
    Ok(())
}

#[test]
fn zero_reported_cost_uses_fresh_input_pricing() -> Result<(), AppError> {
    let temp = tempfile::tempdir().expect("tempdir");
    let path = session_path(temp.path(), "pricing");
    let assistant = assistant_line("priced", "2023-11-14T22:13:21Z", 10);
    write_lines(
        &path,
        &[
            r#"{"type":"session","version":3,"id":"session-priced","timestamp":"2023-11-14T22:13:20Z","cwd":"/work"}"#,
            &assistant,
        ],
    );

    let db = Database::memory()?;
    {
        let conn = lock_conn!(db.conn);
        conn.execute(
            "INSERT OR REPLACE INTO model_pricing (
                    model_id, display_name, input_cost_per_million,
                    output_cost_per_million, cache_read_cost_per_million,
                    cache_creation_cost_per_million
                 ) VALUES ('fixture-model', 'Fixture', '1', '2', '0.1', '0.5')",
            [],
        )?;
    }
    let result = sync_pi_files(&db, &PI, std::slice::from_ref(&path));
    assert_eq!(result.imported, 1);

    let conn = lock_conn!(db.conn);
    let total: String = conn.query_row(
        "SELECT total_cost_usd FROM proxy_request_logs WHERE data_source = 'pi_session'",
        [],
        |row| row.get(0),
    )?;
    // Pi input is already fresh; cache buckets are priced in addition to
    // all 10 input tokens rather than subtracted from them.
    assert_eq!(
        Decimal::from_str(&total).expect("calculated total"),
        Decimal::from_str("0.0000155").expect("expected total")
    );
    Ok(())
}

#[test]
fn distinct_ids_keep_identical_usage_events_separate() -> Result<(), AppError> {
    let temp = tempfile::tempdir().expect("tempdir");
    let path = session_path(temp.path(), "same-payload");
    let first = assistant_line("first", "2023-11-14T22:13:21Z", 1);
    let second = assistant_line("second", "2023-11-14T22:13:21Z", 1);
    write_lines(
        &path,
        &[
            r#"{"type":"session","version":3,"id":"session-same","timestamp":"2023-11-14T22:13:20Z","cwd":"/work"}"#,
            &first,
            &second,
        ],
    );

    let db = Database::memory()?;
    assert_eq!(
        sync_pi_files(&db, &PI, std::slice::from_ref(&path)).imported,
        2
    );
    Ok(())
}

#[test]
fn bounds_untrusted_provider_and_model_labels_at_utf8_boundaries() {
    let mut entry: Value =
        serde_json::from_str(&assistant_line("bounded", "2023-11-14T22:13:21Z", 1))
            .expect("assistant entry");
    let oversized = "界".repeat(MAX_USAGE_LABEL_BYTES);
    let message = entry
        .get_mut("message")
        .and_then(Value::as_object_mut)
        .expect("message object");
    message.insert("provider".to_string(), Value::String(oversized.clone()));
    message.insert("model".to_string(), Value::String(oversized.clone()));
    message.insert("responseModel".to_string(), Value::String(oversized));

    let record = parse_usage_record(&PI, &entry, "session", None, 0).expect("usage record");
    for label in [record.provider_id, record.model, record.request_model] {
        assert!(label.len() <= MAX_USAGE_LABEL_BYTES);
        assert!(std::str::from_utf8(label.as_bytes()).is_ok());
    }
}

#[test]
fn rejects_timestamps_outside_sqlite_date_range() {
    let mut entry: Value = serde_json::from_str(&assistant_line("time", "2023-11-14T22:13:21Z", 1))
        .expect("assistant entry");
    entry["timestamp"] = Value::from(i64::MIN);
    entry["message"]["timestamp"] = Value::from(i64::MAX);

    let record =
        parse_usage_record(&PI, &entry, "session", Some(1_700_000_000), 0).expect("usage record");
    assert_eq!(record.created_at, 1_700_000_000);
}

#[test]
fn estimates_assistant_latency_from_its_own_timestamps() {
    let mut entry: Value =
        serde_json::from_str(&assistant_line("timed", "2023-11-14T22:13:22.250Z", 1))
            .expect("assistant entry");
    for start in [
        Value::from(1_700_000_000_000i64),
        Value::from(1_700_000_000i64),
        Value::from("2023-11-14T22:13:20Z"),
    ] {
        entry["message"]["timestamp"] = start;
        for end in [
            Value::from("2023-11-14T22:13:22.250Z"),
            Value::from(1_700_000_002_250i64),
        ] {
            entry["timestamp"] = end;
            let record = parse_usage_record(&PI, &entry, "session", None, 0).expect("usage record");
            assert_eq!(record.latency_ms, 2_250);
            assert_eq!(record.created_at, 1_700_000_002);
        }
    }
}

#[test]
fn missing_or_implausible_timestamps_do_not_estimate_latency() {
    let mut entry: Value =
        serde_json::from_str(&assistant_line("untimed", "2023-11-14T22:13:22Z", 1))
            .expect("assistant entry");
    let start_ms = 1_700_000_000_000i64;
    for (start, end) in [
        (Value::Null, Value::from(start_ms + 2_000)),
        (Value::from(start_ms), Value::Null),
        (Value::from("invalid"), Value::from(start_ms + 2_000)),
        (Value::from(start_ms), Value::from("invalid")),
        (Value::from(start_ms), Value::from(start_ms)),
        (Value::from(start_ms), Value::from(start_ms - 1_000)),
        (Value::from(start_ms), Value::from(start_ms + 99)),
        (Value::from(start_ms), Value::from(start_ms + 3_600_001)),
        (Value::from(i64::MIN), Value::from(i64::MAX)),
    ] {
        entry["message"]["timestamp"] = start;
        entry["timestamp"] = end;
        // Header/mtime fallbacks are for created_at only, never latency.
        let record = parse_usage_record(&PI, &entry, "session", Some(1_700_000_000), 1_700_000_000)
            .expect("usage record");
        assert_eq!(record.latency_ms, 0, "{entry}");
    }
}

#[test]
fn non_assistant_usage_does_not_infer_request_timing() {
    let mut entry: Value = serde_json::from_str(&assistant_line("tool", "2023-11-14T22:13:22Z", 1))
        .expect("assistant entry");
    entry["message"]["role"] = Value::from("toolResult");
    let record = parse_usage_record(&PI, &entry, "session", None, 0).expect("tool usage");
    assert_eq!(record.latency_ms, 0);

    entry["usage"] = entry["message"]["usage"].clone();
    for kind in ["compaction", "branch_summary"] {
        entry["type"] = Value::from(kind);
        let record = parse_usage_record(&PI, &entry, "session", None, 0).expect("summary usage");
        assert_eq!(record.latency_ms, 0);
    }
}

#[test]
fn imports_timing_on_initial_and_incremental_sync_for_speed_stats() -> Result<(), AppError> {
    let temp = tempfile::tempdir().expect("tempdir");
    let path = session_path(temp.path(), "timing");
    let first = assistant_line("first", "2023-11-14T22:13:30Z", 1)
        .replace(r#""output":2"#, r#""output":900"#);
    write_lines(
        &path,
        &[
            r#"{"type":"session","version":3,"id":"session-timing","timestamp":"2023-11-14T22:00:00Z","cwd":"/work"}"#,
            &first,
        ],
    );
    let db = Database::memory()?;
    let initial = sync_pi_files(&db, &PI, std::slice::from_ref(&path));
    assert!(initial.errors.is_empty());
    assert_eq!(initial.imported, 1);

    let second = assistant_line("second", "2023-11-14T22:14:20Z", 1)
        .replace("1700000000000", &1_700_000_040_000i64.to_string())
        .replace(r#""output":2"#, r#""output":600"#);
    {
        let mut file = fs::OpenOptions::new().append(true).open(&path).unwrap();
        writeln!(file, "{second}").unwrap();
    }
    let appended = sync_pi_files(&db, &PI, std::slice::from_ref(&path));
    assert!(appended.errors.is_empty());
    assert_eq!((appended.imported, appended.skipped), (1, 0));
    {
        let conn = lock_conn!(db.conn);
        let mut statement = conn.prepare(
            "SELECT latency_ms, first_token_ms FROM proxy_request_logs ORDER BY created_at",
        )?;
        let timings = statement
            .query_map([], |row| {
                Ok((row.get::<_, i64>(0)?, row.get::<_, Option<i64>>(1)?))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        assert_eq!(timings, vec![(10_000, None), (20_000, None)]);
    }
    let stats = db.get_provider_stats(None, None, Some(PI.app_type), None, None)?;
    assert_eq!(stats.len(), 1);
    assert_eq!(stats[0].est_speed_output_tokens, 1_500);
    assert_eq!(stats[0].est_speed_duration_ms, 30_000);
    assert_eq!(stats[0].speed_output_tokens, 0);
    assert_eq!(stats[0].speed_generation_ms, 0);
    Ok(())
}

#[test]
fn old_cursors_rescan_once_without_changing_existing_history() -> Result<(), AppError> {
    for marker in [0b101u64, 0b110] {
        let temp = tempfile::tempdir().unwrap();
        let path = session_path(temp.path(), "compatible-cursor");
        let header = r#"{"type":"session","version":3,"id":"compatible-cursor"}"#;
        let first = assistant_line("untimed", "2023-11-14T22:13:30Z", 1);
        let second = assistant_line("timed", "2023-11-14T22:13:40Z", 2);
        write_lines(&path, &[header, &first, &second]);
        let db = Database::memory()?;
        assert_eq!(
            sync_pi_files(&db, &PI, std::slice::from_ref(&path)).imported,
            2
        );
        lock_conn!(db.conn).execute(
                "UPDATE proxy_request_logs SET latency_ms = CASE input_tokens WHEN 1 THEN 0 ELSE 1234 END,
                    total_cost_usd = '0.42'",
                [],
            )?;
        let cursors = crate::services::session_usage::load_sync_cursors(&db)?;
        let cursor = &cursors[path.to_string_lossy().as_ref()];
        let revision = (cursor.last_synced_at as u64 & ((1 << REVISION_MARKER_SHIFT) - 1))
            | (marker << REVISION_MARKER_SHIFT);
        lock_conn!(db.conn).execute(
            "UPDATE session_log_sync SET last_synced_at = ?1 WHERE file_path = ?2",
            rusqlite::params![revision as i64, path.to_string_lossy()],
        )?;

        let unchanged = sync_pi_files(&db, &PI, std::slice::from_ref(&path));
        assert!(unchanged.errors.is_empty());
        assert_eq!((unchanged.imported, unchanged.skipped), (0, 2));
        let repeated = sync_pi_files(&db, &PI, std::slice::from_ref(&path));
        assert_eq!((repeated.imported, repeated.skipped), (0, 0));

        let third = assistant_line("new", "2023-11-14T22:13:50Z", 3);
        {
            let mut file = fs::OpenOptions::new().append(true).open(&path).unwrap();
            writeln!(file, "{third}").unwrap();
        }
        let appended = sync_pi_files(&db, &PI, std::slice::from_ref(&path));
        assert!(appended.errors.is_empty());
        assert_eq!((appended.imported, appended.skipped), (1, 0));
        let cursors = crate::services::session_usage::load_sync_cursors(&db)?;
        let cursor = &cursors[path.to_string_lossy().as_ref()];
        assert_eq!(cursor.last_line_offset, 4);
        assert_eq!(
            cursor.last_synced_at as u64 >> REVISION_MARKER_SHIFT,
            SUBAGENT_REVISION_MARKER
        );

        // A normal rewrite may revisit old requests, but deduplication must
        // leave their missing or previously recorded timing untouched.
        write_lines(&path, &[&format!("{header} "), &first, &second, &third]);
        let rewritten = sync_pi_files(&db, &PI, std::slice::from_ref(&path));
        assert!(rewritten.errors.is_empty());
        assert_eq!((rewritten.imported, rewritten.skipped), (0, 3));
        let conn = lock_conn!(db.conn);
        let mut stmt = conn.prepare(
            "SELECT latency_ms, total_cost_usd FROM proxy_request_logs ORDER BY input_tokens",
        )?;
        let rows = stmt
            .query_map([], |row| {
                Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        assert_eq!(
            rows,
            vec![
                (0, "0.42".into()),
                (1234, "0.42".into()),
                (30_000, "0".into())
            ]
        );
    }
    Ok(())
}

#[test]
fn legacy_entry_id_migration_preserves_existing_timing() -> Result<(), AppError> {
    let temp = tempfile::tempdir().expect("tempdir");
    let path = session_path(temp.path(), "legacy-timing");
    let header = r#"{"type":"session","version":1,"id":"session-legacy","timestamp":"2023-11-14T22:13:20Z","cwd":"/work"}"#;
    let migrated = assistant_line("generated", "2023-11-14T22:13:30Z", 1);
    let legacy = migrated.replace(r#""id":"generated","parentId":null,"#, "");
    write_lines(&path, &[header, &legacy]);
    let db = Database::memory()?;
    assert_eq!(
        sync_pi_files(&db, &PI, std::slice::from_ref(&path)).imported,
        1
    );
    lock_conn!(db.conn).execute("UPDATE proxy_request_logs SET latency_ms = 0", [])?;

    write_lines(
        &path,
        &[
            &header.replace(r#""version":1"#, r#""version":3"#),
            &migrated,
        ],
    );
    let migrated = sync_pi_files(&db, &PI, std::slice::from_ref(&path));
    assert!(migrated.errors.is_empty());
    assert_eq!((migrated.imported, migrated.skipped), (0, 1));
    let totals: (i64, i64) = lock_conn!(db.conn).query_row(
        "SELECT COUNT(*), SUM(latency_ms) FROM proxy_request_logs",
        [],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    assert_eq!(totals, (1, 0));
    Ok(())
}

#[test]
fn forked_history_is_not_imported_twice() -> Result<(), AppError> {
    let temp = tempfile::tempdir().expect("tempdir");
    let parent = session_path(temp.path(), "parent");
    let fork = session_path(temp.path(), "fork");
    let first = assistant_line("first", "2023-11-14T22:13:21Z", 1);
    let second = assistant_line("second", "2023-11-14T22:13:23Z", 3);
    write_lines(
        &parent,
        &[
            r#"{"type":"session","version":3,"id":"session-parent","timestamp":"2023-11-14T22:13:20Z","cwd":"/work"}"#,
            &first,
        ],
    );
    write_lines(
        &fork,
        &[
            r#"{"type":"session","version":3,"id":"session-fork","timestamp":"2023-11-14T22:13:22Z","cwd":"/work","parentSession":"parent.jsonl"}"#,
            &first,
            &second,
        ],
    );

    let db = Database::memory()?;
    let result = sync_pi_files(&db, &PI, &[parent.clone(), fork.clone()]);
    assert_eq!(result.imported, 2);
    assert_eq!(result.skipped, 1);

    // A fork is also a complete recovery source when its parent file is
    // absent from a fresh database.
    let orphan_db = Database::memory()?;
    assert_eq!(
        sync_pi_files(&orphan_db, &PI, std::slice::from_ref(&fork)).imported,
        2
    );

    let second_pass = sync_pi_files(&db, &PI, &[parent, fork]);
    assert_eq!(second_pass.imported, 0);
    let count: i64 = lock_conn!(db.conn).query_row(
        "SELECT COUNT(*) FROM proxy_request_logs WHERE data_source = 'pi_session'",
        [],
        |row| row.get(0),
    )?;
    assert_eq!(count, 2);
    Ok(())
}

#[test]
fn rollup_then_legacy_migration_and_fork_do_not_reimport_history() -> Result<(), AppError> {
    let temp = tempfile::tempdir().expect("tempdir");
    let parent = session_path(temp.path(), "legacy-parent");
    let fork = session_path(temp.path(), "migrated-fork");
    let migrated = assistant_line("generated", "2023-11-14T22:13:21Z", 1);
    let legacy = migrated.replace("\"id\":\"generated\",\"parentId\":null,", "");
    write_lines(
        &parent,
        &[
            r#"{"type":"session","version":1,"id":"session-legacy","timestamp":"2023-11-14T22:13:20Z","cwd":"/work"}"#,
            &legacy,
        ],
    );

    let db = Database::memory()?;
    assert_eq!(
        sync_pi_files(&db, &PI, std::slice::from_ref(&parent)).imported,
        1
    );
    assert_eq!(db.rollup_and_prune(30)?, 1);

    // Pi migrates v1 in place by adding generated entry IDs while keeping
    // the same logical rows. The line cursor prevents those rows from
    // being treated as new after the rewrite.
    write_lines(
        &parent,
        &[
            r#"{"type":"session","version":3,"id":"session-legacy","timestamp":"2023-11-14T22:13:20Z","cwd":"/work"}"#,
            &migrated,
        ],
    );
    assert_eq!(
        sync_pi_files(&db, &PI, std::slice::from_ref(&parent)).imported,
        0
    );

    let new_entry = assistant_line("new-entry", "2023-11-14T22:13:23Z", 2);
    write_lines(
        &fork,
        &[
            r#"{"type":"session","version":3,"id":"session-fork","timestamp":"2023-11-14T22:13:22Z","cwd":"/work","parentSession":"legacy-parent.jsonl"}"#,
            &migrated,
            &new_entry,
        ],
    );
    assert_eq!(
        sync_pi_files(&db, &PI, std::slice::from_ref(&fork)).imported,
        1
    );

    let conn = lock_conn!(db.conn);
    let rolled_up: i64 = conn.query_row(
        "SELECT COALESCE(SUM(request_count), 0) FROM usage_daily_rollups
             WHERE app_type = 'pi'",
        [],
        |row| row.get(0),
    )?;
    let details: i64 = conn.query_row(
        "SELECT COUNT(*) FROM proxy_request_logs WHERE data_source = 'pi_session'",
        [],
        |row| row.get(0),
    )?;
    assert_eq!((rolled_up, details), (1, 1));
    drop(conn);

    // Once the new fork request is rolled up too, a shorter repair forces
    // a full rescan. The durable ledger still rejects both old identities.
    assert_eq!(db.rollup_and_prune(30)?, 1);
    write_lines(
        &fork,
        &[
            r#"{"type":"session","version":3,"id":"session-fork","timestamp":"2023-11-14T22:13:22Z","cwd":"/work","parentSession":"legacy-parent.jsonl"}"#,
            &migrated,
        ],
    );
    assert_eq!(
        sync_pi_files(&db, &PI, std::slice::from_ref(&fork)).imported,
        0
    );
    let conn = lock_conn!(db.conn);
    let totals: (i64, i64) = conn.query_row(
        "SELECT
                (SELECT COALESCE(SUM(request_count), 0) FROM usage_daily_rollups
                 WHERE app_type = 'pi'),
                (SELECT COUNT(*) FROM proxy_request_logs WHERE data_source = 'pi_session')",
        [],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    assert_eq!(totals, (2, 0));
    Ok(())
}

#[test]
fn assistant_failures_keep_status_and_error_message() -> Result<(), AppError> {
    let temp = tempfile::tempdir().expect("tempdir");
    let path = session_path(temp.path(), "failures");
    let failed = assistant_line("failed", "2023-11-14T22:13:21Z", 1).replace(
        r#""stopReason":"stop""#,
        r#""stopReason":"error","errorMessage":"provider failed""#,
    );
    let aborted = assistant_line("aborted", "2023-11-14T22:13:22Z", 1)
        .replace(r#""stopReason":"stop""#, r#""stopReason":"aborted""#);
    write_lines(
        &path,
        &[
            r#"{"type":"session","version":3,"id":"session-failures","timestamp":"2023-11-14T22:13:20Z","cwd":"/work"}"#,
            &failed,
            &aborted,
        ],
    );

    let db = Database::memory()?;
    assert_eq!(
        sync_pi_files(&db, &PI, std::slice::from_ref(&path)).imported,
        2
    );
    let conn = lock_conn!(db.conn);
    let statuses: Vec<(i64, String)> = conn
        .prepare(
            "SELECT status_code, error_message FROM proxy_request_logs
                 WHERE data_source = 'pi_session' ORDER BY status_code",
        )?
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect::<Result<_, _>>()?;
    assert_eq!(
        statuses,
        vec![
            (499, "Pi request aborted".to_string()),
            (500, "provider failed".to_string()),
        ]
    );
    Ok(())
}

#[test]
fn parser_stops_at_the_captured_file_size() -> Result<(), AppError> {
    let temp = tempfile::tempdir().expect("tempdir");
    let path = session_path(temp.path(), "snapshot");
    let header = r#"{"type":"session","version":3,"id":"session-snapshot","timestamp":"2023-11-14T22:13:20Z","cwd":"/work"}"#;
    let first = assistant_line("first", "2023-11-14T22:13:21Z", 1);
    let second = assistant_line("second", "2023-11-14T22:13:22Z", 2);
    write_lines(&path, &[header, &first]);
    let metadata = fs::metadata(&path).expect("snapshot metadata");
    let snapshot_size = metadata.len();
    let modified = metadata_modified_nanos(&metadata);
    {
        let mut file = File::options()
            .append(true)
            .open(&path)
            .expect("append after snapshot");
        writeln!(file, "{second}").expect("append second record");
    }

    let parsed = parse_pi_file(
        &PI,
        &path,
        0,
        None,
        0,
        snapshot_size,
        modified,
        &ChildScope::default(),
        PiReasoningContext::default(),
    )?;
    assert_eq!(parsed.records.len(), 1);
    assert_eq!(parsed.last_complete_line, 2);
    Ok(())
}

#[test]
fn valid_unterminated_final_record_is_imported() -> Result<(), AppError> {
    let temp = tempfile::tempdir().expect("tempdir");
    let path = session_path(temp.path(), "unterminated");
    let header = r#"{"type":"session","version":3,"id":"session-unterminated","timestamp":"2023-11-14T22:13:20Z","cwd":"/work"}"#;
    let assistant = assistant_line("final", "2023-11-14T22:13:21Z", 1);
    let mut file = File::create(&path).expect("create session");
    writeln!(file, "{header}").expect("write header");
    file.write_all(assistant.as_bytes())
        .expect("write unterminated record");
    drop(file);

    let db = Database::memory()?;
    let first = sync_pi_files(&db, &PI, std::slice::from_ref(&path));
    assert_eq!((first.imported, first.deferred_files), (1, 0));
    assert_eq!(
        sync_pi_files(&db, &PI, std::slice::from_ref(&path)).imported,
        0
    );
    Ok(())
}

#[test]
fn failed_append_prefix_proof_rescans_a_longer_rewrite() -> Result<(), AppError> {
    let temp = tempfile::tempdir().expect("tempdir");
    let path = session_path(temp.path(), "longer-rewrite");
    let header = r#"{"type":"session","version":3,"id":"session-rewrite","timestamp":"2023-11-14T22:13:20Z","cwd":"/work"}"#;
    let first = assistant_line("first", "2023-11-14T22:13:22Z", 1);
    write_lines(&path, &[header, &first]);

    let db = Database::memory()?;
    assert_eq!(
        sync_pi_files(&db, &PI, std::slice::from_ref(&path)).imported,
        1
    );

    let before = assistant_line("before", "2023-11-14T22:13:21Z", 2);
    let after = assistant_line("after", "2023-11-14T22:13:23Z", 3);
    write_lines(&path, &[header, &before, &first, &after]);
    let rewritten = sync_pi_files(&db, &PI, std::slice::from_ref(&path));
    assert_eq!((rewritten.imported, rewritten.skipped), (2, 1));
    Ok(())
}

#[test]
fn same_size_middle_rewrite_is_detected_by_mtime() -> Result<(), AppError> {
    let temp = tempfile::tempdir().expect("tempdir");
    let path = session_path(temp.path(), "middle-rewrite");
    let header = r#"{"type":"session","version":3,"id":"session-middle","timestamp":"2023-11-14T22:13:20Z","cwd":"/work"}"#;
    let zero = assistant_line("middle", "2023-11-14T22:13:21Z", 0)
        .replace(r#""output":2"#, r#""output":0"#)
        .replace(r#""cacheRead":5"#, r#""cacheRead":0"#)
        .replace(r#""cacheWrite":2"#, r#""cacheWrite":0"#);
    let one = zero.replacen(r#""input":0,"output":0"#, r#""input":1,"output":0"#, 1);
    let filler = serde_json::json!({
        "type": "message",
        "id": "filler",
        "timestamp": "2023-11-14T22:13:22Z",
        "message": {"role": "user", "content": "x".repeat(5000)}
    })
    .to_string();
    write_lines(&path, &[header, &zero, &filler]);
    let initial_size = fs::metadata(&path).expect("initial metadata").len();

    let db = Database::memory()?;
    assert_eq!(
        sync_pi_files(&db, &PI, std::slice::from_ref(&path)).imported,
        0
    );
    let previous_mtime = fs::metadata(&path)
        .expect("previous metadata")
        .modified()
        .expect("previous mtime");

    write_lines(&path, &[header, &one, &filler]);
    assert_eq!(
        fs::metadata(&path).expect("rewrite metadata").len(),
        initial_size
    );
    set_modified(&path, previous_mtime + std::time::Duration::from_secs(2));
    assert_eq!(
        sync_pi_files(&db, &PI, std::slice::from_ref(&path)).imported,
        1
    );
    Ok(())
}

#[test]
fn stable_entry_id_and_canonical_json_prevent_rewrite_duplicates() -> Result<(), AppError> {
    let temp = tempfile::tempdir().expect("tempdir");
    let current = session_path(temp.path(), "current");
    let legacy = session_path(temp.path(), "legacy");
    let header = r#"{"type":"session","version":3,"id":"session-stable","timestamp":"2023-11-14T22:13:20Z","cwd":"/work"}"#;
    let ten = assistant_line("stable", "2023-11-14T22:13:21Z", 10);
    let eleven = assistant_line("stable", "2023-11-14T22:13:21Z", 11);
    write_lines(&current, &[header, &ten]);

    let db = Database::memory()?;
    assert_eq!(
        sync_pi_files(&db, &PI, std::slice::from_ref(&current)).imported,
        1
    );
    write_lines(&current, &[header, &eleven]);
    let correction = sync_pi_files(&db, &PI, std::slice::from_ref(&current));
    assert_eq!((correction.imported, correction.skipped), (0, 1));
    let current_count: i64 = lock_conn!(db.conn).query_row(
        "SELECT COUNT(*) FROM proxy_request_logs WHERE data_source = 'pi_session'",
        [],
        |row| row.get(0),
    )?;
    assert_eq!(current_count, 1);

    let without_id = ten.replace(r#""id":"stable","parentId":null,"#, "");
    let reordered = without_id.replace(
        r#"{"type":"text","text":"ok"}"#,
        r#"{"text":"ok","type":"text"}"#,
    );
    write_lines(&legacy, &[header, &without_id]);
    let legacy_db = Database::memory()?;
    assert_eq!(
        sync_pi_files(&legacy_db, &PI, std::slice::from_ref(&legacy)).imported,
        1
    );
    write_lines(&legacy, &[header, &reordered]);
    let reordered_result = sync_pi_files(&legacy_db, &PI, std::slice::from_ref(&legacy));
    assert_eq!(
        (reordered_result.imported, reordered_result.skipped),
        (0, 1)
    );

    let legacy_count: i64 = lock_conn!(legacy_db.conn).query_row(
        "SELECT COUNT(*) FROM proxy_request_logs WHERE data_source = 'pi_session'",
        [],
        |row| row.get(0),
    )?;
    assert_eq!(legacy_count, 1);
    Ok(())
}

#[test]
fn incomplete_tail_and_truncated_rewrite_are_recovered() -> Result<(), AppError> {
    let temp = tempfile::tempdir().expect("tempdir");
    let path = session_path(temp.path(), "active");
    let header = r#"{"type":"session","version":3,"id":"session-active","timestamp":"2023-11-14T22:13:20Z","cwd":"/work"}"#;
    let first = assistant_line("first", "2023-11-14T22:13:21Z", 1);
    let first_bytes = first.as_bytes();
    let split = first_bytes.len() / 2;
    {
        let mut file = File::create(&path).expect("create partial session");
        writeln!(file, "{header}").expect("header");
        file.write_all(&first_bytes[..split]).expect("partial row");
    }

    let db = Database::memory()?;
    let deferred = sync_pi_files(&db, &PI, std::slice::from_ref(&path));
    assert_eq!(deferred.imported, 0);
    assert_eq!(deferred.deferred_files, 1);
    let deferred_state = decode_pi_sync_state(
        &PI,
        crate::services::session_usage::load_sync_cursors(&db)
            .unwrap()
            .get(path.to_string_lossy().as_ref()),
    )
    .expect("deferred sync state");
    assert!(!deferred_state.revision.complete);
    let unchanged = sync_pi_files(&db, &PI, std::slice::from_ref(&path));
    assert_eq!((unchanged.imported, unchanged.deferred_files), (0, 0));

    {
        let mut file = fs::OpenOptions::new()
            .append(true)
            .open(&path)
            .expect("append session");
        file.write_all(&first_bytes[split..]).expect("finish row");
        writeln!(file).expect("finish newline");
    }
    let completed = sync_pi_files(&db, &PI, std::slice::from_ref(&path));
    assert_eq!(completed.imported, 1);
    let preserved_mtime = fs::metadata(&path)
        .expect("session metadata")
        .modified()
        .expect("session mtime");

    let second = assistant_line("second", "2023-11-14T22:13:22Z", 2);
    let third = assistant_line("third", "2023-11-14T22:13:23Z", 3);
    {
        let mut file = fs::OpenOptions::new()
            .append(true)
            .open(&path)
            .expect("append complete row");
        writeln!(file, "{second}").expect("second row");
    }
    set_modified(&path, preserved_mtime);
    assert_eq!(
        sync_pi_files(&db, &PI, std::slice::from_ref(&path)).imported,
        1
    );

    // Rewrite to fewer lines than the saved cursor. Already billed rows
    // remain, while the new record is found even with a preserved mtime.
    write_lines(&path, &[header, &third]);
    set_modified(&path, preserved_mtime);
    assert_eq!(
        sync_pi_files(&db, &PI, std::slice::from_ref(&path)).imported,
        1
    );

    // A same-size, same-mtime repair is also detected by the bounded tail
    // fingerprint and rescanned from the header.
    let fifth = assistant_line("fifth", "2023-11-14T22:13:24Z", 4);
    let repaired_size = fs::metadata(&path).expect("repair metadata").len();
    write_lines(&path, &[header, &fifth]);
    assert_eq!(
        fs::metadata(&path).expect("replacement metadata").len(),
        repaired_size
    );
    set_modified(&path, preserved_mtime);
    assert_eq!(
        sync_pi_files(&db, &PI, std::slice::from_ref(&path)).imported,
        1
    );
    let count: i64 = lock_conn!(db.conn).query_row(
        "SELECT COUNT(*) FROM proxy_request_logs WHERE data_source = 'pi_session'",
        [],
        |row| row.get(0),
    )?;
    assert_eq!(count, 4);
    Ok(())
}

#[test]
fn session_beyond_browser_size_limit_is_still_imported() -> Result<(), AppError> {
    let temp = tempfile::tempdir().expect("tempdir");
    let path = session_path(temp.path(), "large");
    let header = r#"{"type":"session","version":3,"id":"session-large","timestamp":"2023-11-14T22:13:20Z","cwd":"/work"}"#;
    let filler = format!(
        r#"{{"type":"custom","customType":"fixture","data":"{}"}}"#,
        "x".repeat(1024 * 1024)
    );
    {
        let mut file = File::create(&path).expect("create large session");
        writeln!(file, "{header}").expect("header");
        while file.metadata().expect("large metadata").len()
            <= crate::session_manager::providers::pi::MAX_SESSION_BYTES
        {
            writeln!(file, "{filler}").expect("filler");
        }
        writeln!(
            file,
            "{}",
            assistant_line("first", "2023-11-14T22:13:21Z", 1)
        )
        .expect("first row");
    }

    let db = Database::memory()?;
    let initial = sync_pi_files(&db, &PI, std::slice::from_ref(&path));
    assert!(initial.errors.is_empty(), "{:?}", initial.errors);
    assert_eq!(initial.imported, 1);

    writeln!(
        fs::OpenOptions::new()
            .append(true)
            .open(&path)
            .expect("append large session"),
        "{}",
        assistant_line("second", "2023-11-14T22:13:22Z", 2)
    )
    .expect("second row");
    let appended = sync_pi_files(&db, &PI, std::slice::from_ref(&path));
    assert!(appended.errors.is_empty(), "{:?}", appended.errors);
    assert_eq!((appended.imported, appended.skipped), (1, 0));
    Ok(())
}

#[test]
fn oversized_line_is_reported_instead_of_silently_skipped() -> Result<(), AppError> {
    let temp = tempfile::tempdir().expect("tempdir");
    let path = session_path(temp.path(), "oversized");
    File::create(&path)
        .expect("create sparse session")
        .set_len(MAX_USAGE_LINE_BYTES + 1)
        .expect("size sparse session");

    let db = Database::memory()?;
    let result = sync_pi_files(&db, &PI, std::slice::from_ref(&path));
    assert_eq!(result.files_scanned, 1);
    assert_eq!(result.errors.len(), 1);
    assert!(result.errors[0].contains("安全上限"));
    Ok(())
}

#[test]
fn sync_state_keeps_sizes_beyond_revision_bits() {
    let revision = PiFileRevision {
        modified_nanos: 1,
        file_size: (REVISION_SIZE_MASK + 1) * 3,
        tail_fingerprint: 0xdead_beef,
        complete: true,
    };
    let cursor = crate::services::session_usage::SyncCursor {
        last_modified: revision.modified_nanos,
        last_line_offset: 7,
        last_byte_offset: Some(revision.file_size as i64),
        last_tail_fingerprint: None,
        parser_state: Some("{}".to_string()),
        last_synced_at: revision.encoded(&PI),
        reasoning_effort_synced: false,
    };
    let state = decode_pi_sync_state(&PI, Some(&cursor)).expect("decodable state");
    assert_eq!(state.revision, revision);
    assert_eq!(state.last_line_offset, 7);
}

#[test]
#[serial_test::serial]
fn subagent_usage_is_counted_once_from_the_child_sessions() -> Result<(), AppError> {
    let temp = tempfile::tempdir().expect("tempdir");
    let agent_dir = temp.path().join("agent");
    let _agent = crate::pi_config::test_support::TestAgentDir::at(&agent_dir);
    let project = agent_dir.join("sessions").join("project");
    let parent = session_path(&project, "parent");
    let native_fork = session_path(&project, "native-fork");
    let stem = parent.with_extension("");
    let child_a = run_session(&stem, "run-a");
    let grandchild = run_session(&child_a.with_extension(""), "run-g");
    let child_b = run_session(&stem, "run-b");
    let child_c = run_session(&stem, "run-c");
    let fork = stem.join("forks").join("fork.jsonl");
    let parent_call = assistant_line("p1", "2023-11-14T22:13:21Z", 100);
    let projection_a = projection_line(
        "t-a",
        "2023-11-14T22:13:40Z",
        "subagent",
        json!({"results": [{"sessionFile": child_a.to_string_lossy()}]}),
        10,
    );

    write_nested_lines(
        &parent,
        &[
            &session_header("session-parent", None),
            &parent_call,
            &projection_a,
            &projection_line(
                "t-b",
                "2023-11-14T22:13:41Z",
                "bg_wait",
                json!({"completions": [{"results": [{"sessionFile": child_b.to_string_lossy()}]}]}),
                20,
            ),
            r#"{"type":"custom_message","id":"notice","parentId":null,"timestamp":"2023-11-14T22:13:50Z","customType":"subagent-notify","content":"run-c finished","display":true}"#,
            &projection_line(
                "t-f",
                "2023-11-14T22:13:55Z",
                "subagent",
                json!({"results": [{"sessionFile": fork.to_string_lossy()}]}),
                80,
            ),
        ],
    );
    write_nested_lines(
        &child_a,
        &[
            &session_header("session-a", Some(&parent)),
            &assistant_line("a1", "2023-11-14T22:13:25Z", 10),
            &projection_line(
                "t-g",
                "2023-11-14T22:13:27Z",
                "subagent",
                json!({"results": [{"sessionFile": grandchild.to_string_lossy()}]}),
                7,
            ),
        ],
    );
    write_nested_lines(
        &grandchild,
        &[
            &session_header("session-g", Some(&child_a)),
            &assistant_line("g1", "2023-11-14T22:13:26Z", 7),
        ],
    );
    write_nested_lines(
        &child_b,
        &[
            &session_header("session-b", Some(&parent)),
            &assistant_line("b1", "2023-11-14T22:13:32Z", 20),
        ],
    );
    write_nested_lines(
        &child_c,
        &[
            &session_header("session-c", Some(&parent)),
            &assistant_line("c1", "2023-11-14T22:13:37Z", 40),
        ],
    );
    write_nested_lines(
        &fork,
        &[
            &session_header("session-fork", Some(&parent)),
            &parent_call,
            &projection_a,
            &assistant_line("f1", "2023-11-14T22:13:47Z", 80),
        ],
    );
    write_nested_lines(
        &native_fork,
        &[
            &session_header("session-native-fork", Some(&parent)),
            &parent_call,
            &projection_a,
        ],
    );

    let db = Database::memory()?;
    set_child_cutoff(&db, 1_700_000_000)?;
    let result = sync_pi_usage(&db)?;
    assert!(result.errors.is_empty(), "{:?}", result.errors);
    assert_eq!(pi_rows_input_and_unknown(&db)?, (6, 257, 0));

    let again = sync_pi_usage(&db)?;
    assert!(again.errors.is_empty(), "{:?}", again.errors);
    assert_eq!(again.imported, 0);
    Ok(())
}

#[test]
fn usage_before_the_cutoff_stays_as_projections_and_later_usage_comes_from_the_children(
) -> Result<(), AppError> {
    let temp = tempfile::tempdir().expect("tempdir");
    let parent = session_path(temp.path(), "parent");
    let stem = parent.with_extension("");
    let child_a = run_session(&stem, "run-a");
    let child_c = run_session(&stem, "run-c");
    let parent_call = assistant_line("p1", "2023-11-14T22:13:21Z", 100);
    let projection_a = projection_line(
        "t-a",
        "2023-11-14T22:13:30Z",
        "subagent",
        json!({"results": [{"sessionFile": child_a.to_string_lossy()}]}),
        10,
    );
    write_lines(
        &parent,
        &[
            &session_header("session-parent", None),
            &parent_call,
            &projection_a,
        ],
    );
    write_nested_lines(
        &child_a,
        &[
            &session_header("session-a", Some(&parent)),
            &assistant_line("a1", "2023-11-14T22:13:25Z", 10),
            &assistant_line("a2", "2023-11-14T22:14:00Z", 5),
        ],
    );
    write_nested_lines(
        &child_c,
        &[
            &session_header("session-c", Some(&parent)),
            &assistant_line("c1", "2023-11-14T22:13:35Z", 40),
        ],
    );

    let db = Database::memory()?;
    set_child_cutoff(&db, 1_700_000_020)?;
    let files = [parent.clone(), child_a.clone(), child_c.clone()];
    let first = sync_pi_files(&db, &PI, &files);
    assert!(first.errors.is_empty(), "{:?}", first.errors);
    assert_eq!(first.imported, 3);
    assert_eq!(pi_rows_input_and_unknown(&db)?, (3, 115, 1));

    write_lines(
        &parent,
        &[
            &session_header("session-parent", None),
            &parent_call,
            &projection_a,
            &projection_line(
                "t-a2",
                "2023-11-14T22:14:05Z",
                "subagent",
                json!({"results": [{"sessionFile": child_a.to_string_lossy()}]}),
                15,
            ),
        ],
    );
    let second = sync_pi_files(&db, &PI, &files);
    assert!(second.errors.is_empty(), "{:?}", second.errors);
    assert_eq!((second.imported, second.skipped), (0, 0));
    assert_eq!(pi_rows_input_and_unknown(&db)?, (3, 115, 1));

    lock_conn!(db.conn).execute(
        "DELETE FROM session_log_sync WHERE file_path = ?1",
        [parent.to_string_lossy().to_string()],
    )?;
    let rescan = sync_pi_files(&db, &PI, &files);
    assert!(rescan.errors.is_empty(), "{:?}", rescan.errors);
    assert_eq!((rescan.imported, rescan.skipped), (0, 2));
    assert_eq!(pi_rows_input_and_unknown(&db)?, (3, 115, 1));
    Ok(())
}

#[test]
fn projections_of_children_outside_the_imported_files_are_still_counted() -> Result<(), AppError> {
    let temp = tempfile::tempdir().expect("tempdir");
    let parent = session_path(temp.path(), "parent");
    let inside = run_session(&parent.with_extension(""), "run-a");
    let relocated = session_path(&temp.path().join("moved"), "session");
    write_nested_lines(&inside, &[&session_header("session-a", Some(&parent))]);
    write_nested_lines(&relocated, &[&session_header("session-m", Some(&parent))]);
    write_lines(
        &parent,
        &[
            &session_header("session-parent", None),
            &projection_line(
                "t-in",
                "2023-11-14T22:13:30Z",
                "subagent",
                json!({"results": [{"sessionFile": inside.to_string_lossy()}]}),
                10,
            ),
            &projection_line(
                "t-out",
                "2023-11-14T22:13:31Z",
                "subagent",
                json!({"results": [{"sessionFile": relocated.to_string_lossy()}]}),
                20,
            ),
            &projection_line(
                "t-mixed",
                "2023-11-14T22:13:32Z",
                "subagent",
                json!({"results": [
                    {"sessionFile": inside.to_string_lossy()},
                    {"sessionFile": relocated.to_string_lossy()}
                ]}),
                30,
            ),
        ],
    );

    let db = Database::memory()?;
    set_child_cutoff(&db, 1_700_000_000)?;
    let result = sync_pi_files(&db, &PI, &[parent.clone(), inside.clone()]);
    assert!(result.errors.is_empty(), "{:?}", result.errors);
    assert_eq!(pi_rows_input_and_unknown(&db)?, (2, 50, 2));
    Ok(())
}

#[test]
fn the_first_import_records_the_cutoff_once() -> Result<(), AppError> {
    let recorded = |db: &Database| -> Result<i64, AppError> {
        let conn = lock_conn!(db.conn);
        Ok(conn.query_row(
            "SELECT last_synced_at FROM session_log_sync WHERE file_path = ?1",
            [PI.cutoff_key.expect("Pi cutoff key")],
            |row| row.get(0),
        )?)
    };
    let db = Database::memory()?;
    let before = chrono::Utc::now().timestamp();
    let first = sync_pi_files(&db, &PI, &[]);
    assert!(first.errors.is_empty(), "{:?}", first.errors);
    assert!(recorded(&db)? >= before);

    set_child_cutoff(&db, 42)?;
    let second = sync_pi_files(&db, &PI, &[]);
    assert!(second.errors.is_empty(), "{:?}", second.errors);
    assert_eq!(recorded(&db)?, 42);
    Ok(())
}

#[test]
fn prefers_pi_duration_ms_over_timestamp_delta_and_validates_bounds() {
    let mut entry: Value =
        serde_json::from_str(&assistant_line("dur-ms", "2023-11-14T22:13:24Z", 10))
            .expect("assistant entry");
    // entry.timestamp - message.timestamp is 4_000 ms, while monotonic durationMs is 5_660 ms.
    entry["message"]["durationMs"] = Value::from(5_660);
    let record = parse_usage_record(&PI, &entry, "session", None, 0).expect("usage record");
    assert_eq!(record.latency_ms, 5_660);

    // Fractional durationMs rounds cleanly.
    entry["message"]["durationMs"] = Value::from(7_501.6);
    let record = parse_usage_record(&PI, &entry, "session", None, 0).expect("usage record");
    assert_eq!(record.latency_ms, 7_502);

    // Out-of-bounds positive measured duration rejects timing instead of falling back to wall clock.
    for out_of_bounds in [Value::from(50), Value::from(3_600_001), Value::from(1e30)] {
        entry["message"]["durationMs"] = out_of_bounds;
        let record = parse_usage_record(&PI, &entry, "session", None, 0).expect("usage record");
        assert_eq!(record.latency_ms, 0, "{entry}");
    }

    // Missing / null / zero durationMs falls back to entry.timestamp - message.timestamp.
    for absent in [Value::Null, Value::from(0)] {
        entry["message"]["durationMs"] = absent;
        let record = parse_usage_record(&PI, &entry, "session", None, 0).expect("usage record");
        assert_eq!(record.latency_ms, 4_000, "{entry}");
    }
}

#[test]
fn subagent_child_messages_use_pi_duration_ms_when_present() {
    let entry = json!({
        "type": "message",
        "id": "subagent-call",
        "timestamp": "2023-11-14T22:14:00Z",
        "message": {
            "role": "toolResult",
            "toolName": "subagent",
            "details": {
                "mode": "single",
                "results": [
                    {
                        "messages": [
                            {
                                "role": "assistant",
                                "provider": "google-ai-ultra",
                                "model": "gemini-4-neon",
                                "timestamp": 1_700_000_000_000i64,
                                "durationMs": 7_501,
                                "stopReason": "stop",
                                "usage": {"input": 100, "output": 250}
                            },
                            {
                                "role": "assistant",
                                "provider": "google-ai-ultra",
                                "model": "gemini-4-neon",
                                "timestamp": 1_700_000_010_000i64,
                                "stopReason": "stop",
                                "usage": {"input": 100, "output": 250}
                            }
                        ]
                    }
                ]
            }
        }
    });
    let records =
        parse_subagent_records(&PI, &entry, "session", None, 0).expect("subagent records");
    assert_eq!(records.len(), 2);
    assert_eq!(records[0].latency_ms, 7_501);
    assert_eq!(records[1].latency_ms, 0);
}
