use super::*;
use crate::services::session_usage::load_sync_cursors;
use rusqlite::Connection;
use serde_json::json;
use tempfile::tempdir;

const SOURCE_SCHEMA: &str = "CREATE TABLE transcript_events (
    session_id TEXT NOT NULL,
    seq INTEGER NOT NULL,
    event_json TEXT,
    created_at INTEGER NOT NULL,
    event_zstd BLOB,
    event_utf8_bytes INTEGER,
    PRIMARY KEY (session_id, seq)
);";

const OLD_SOURCE_SCHEMA: &str = "CREATE TABLE transcript_events (
    session_id TEXT NOT NULL,
    seq INTEGER NOT NULL,
    event_json TEXT,
    created_at INTEGER NOT NULL,
    PRIMARY KEY (session_id, seq)
);";

fn create_store(root: &Path, agent: &str) -> (PathBuf, Connection) {
    create_store_with_schema(root, agent, SOURCE_SCHEMA)
}

fn create_store_with_schema(root: &Path, agent: &str, schema: &str) -> (PathBuf, Connection) {
    let dir = root.join("agents").join(agent).join("agent");
    fs::create_dir_all(&dir).expect("create agent dir");
    let path = dir.join(STORE_FILE);
    let conn = Connection::open(&path).expect("open source store");
    conn.execute_batch(schema).expect("create source schema");
    (path, conn)
}

fn insert_json(conn: &Connection, session_id: &str, seq: i64, event: &Value, created_at: i64) {
    conn.execute(
        "INSERT INTO transcript_events (session_id, seq, event_json, created_at)
         VALUES (?1, ?2, ?3, ?4)",
        params![session_id, seq, event.to_string(), created_at],
    )
    .expect("insert plain event");
}

fn insert_zstd(conn: &Connection, session_id: &str, seq: i64, event: &Value, created_at: i64) {
    let text = event.to_string();
    let compressed = zstd::stream::encode_all(text.as_bytes(), 3).expect("encode zstd");
    conn.execute(
        "INSERT INTO transcript_events
            (session_id, seq, event_zstd, created_at, event_utf8_bytes)
         VALUES (?1, ?2, ?3, ?4, ?5)",
        params![session_id, seq, compressed, created_at, text.len() as i64],
    )
    .expect("insert zstd event");
}

fn assistant(id: &str, provider: &str, model: &str) -> Value {
    json!({
        "type": "message",
        "id": id,
        "timestamp": "2026-09-15T02:10:08.042Z",
        "message": {
            "role": "assistant",
            "provider": provider,
            "model": model,
            "usage": {
                "input": 1000,
                "output": 100,
                "cacheRead": 200,
                "cacheWrite": 50,
                "totalTokens": 1350
            },
            "stopReason": "stop",
            "timestamp": 1789438199842_i64
        }
    })
}

fn thinking(level: &str) -> Value {
    json!({
        "type": "thinking_level_change",
        "id": format!("think-{level}"),
        "timestamp": "2026-09-15T02:10:00.000Z",
        "thinkingLevel": level
    })
}

fn sync(root: &Path, db: &Database) -> SessionSyncResult {
    let cursors = load_sync_cursors(db).expect("load cursors");
    sync_openclaw_usage_from_path(root, db, &cursors).expect("sync")
}

fn conn(db: &Database) -> std::sync::MutexGuard<'_, Connection> {
    crate::database::lock_recovering(&db.conn).expect("lock connection")
}

fn store_key(path: &Path) -> String {
    let canonical = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    format!("{CURSOR_PREFIX}{}", canonical.display())
}

fn cursor(db: &Database, path: &Path) -> Option<(i64, i64, Option<String>, bool)> {
    let conn = conn(db);
    conn.query_row(
        "SELECT last_modified, last_line_offset, parser_state, reasoning_effort_synced
         FROM session_log_sync WHERE file_path = ?1",
        [&store_key(path)],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
    )
    .ok()
}

fn parser_state(db: &Database, path: &Path) -> Value {
    let (_, _, state, _) = cursor(db, path).expect("cursor exists");
    serde_json::from_str(&state.expect("parser state")).expect("valid json")
}

#[derive(Debug)]
struct Detail {
    status_code: i64,
    model: String,
    input_tokens: i64,
    output_tokens: i64,
    cache_read_tokens: i64,
    cache_creation_tokens: i64,
    input_token_semantics: i64,
    input_cost_usd: String,
    output_cost_usd: String,
    cache_read_cost_usd: String,
    cache_creation_cost_usd: String,
    total_cost_usd: String,
    latency_ms: i64,
    first_token_ms: Option<i64>,
    duration_ms: Option<i64>,
    error_message: Option<String>,
    reasoning_effort: Option<String>,
    pricing_model: Option<String>,
    created_at: i64,
    session_id: String,
    provider_id: String,
    data_source: String,
    provider_type: String,
}

fn detail(db: &Database, request_id: &str) -> Option<Detail> {
    let conn = conn(db);
    conn.query_row(
        "SELECT status_code, model, input_tokens, output_tokens, cache_read_tokens,
                cache_creation_tokens, input_token_semantics, input_cost_usd, output_cost_usd,
                cache_read_cost_usd, cache_creation_cost_usd, total_cost_usd, latency_ms,
                first_token_ms, duration_ms, error_message, reasoning_effort, pricing_model,
                created_at, session_id, provider_id, data_source, provider_type
         FROM proxy_request_logs WHERE request_id = ?1",
        [request_id],
        |row| {
            Ok(Detail {
                status_code: row.get(0)?,
                model: row.get(1)?,
                input_tokens: row.get(2)?,
                output_tokens: row.get(3)?,
                cache_read_tokens: row.get(4)?,
                cache_creation_tokens: row.get(5)?,
                input_token_semantics: row.get(6)?,
                input_cost_usd: row.get(7)?,
                output_cost_usd: row.get(8)?,
                cache_read_cost_usd: row.get(9)?,
                cache_creation_cost_usd: row.get(10)?,
                total_cost_usd: row.get(11)?,
                latency_ms: row.get(12)?,
                first_token_ms: row.get(13)?,
                duration_ms: row.get(14)?,
                error_message: row.get(15)?,
                reasoning_effort: row.get(16)?,
                pricing_model: row.get(17)?,
                created_at: row.get(18)?,
                session_id: row.get(19)?,
                provider_id: row.get(20)?,
                data_source: row.get(21)?,
                provider_type: row.get(22)?,
            })
        },
    )
    .ok()
}

fn count(db: &Database, sql: &str) -> i64 {
    let conn = conn(db);
    conn.query_row(sql, [], |row| row.get(0)).expect("count")
}

fn clear_cursor(db: &Database, path: &Path) {
    let conn = conn(db);
    conn.execute(
        "DELETE FROM session_log_sync WHERE file_path = ?1",
        [&store_key(path)],
    )
    .expect("clear cursor");
}

#[test]
fn status_and_error_message_mapping() {
    assert_eq!(status_to_code(Some("stop")), 200);
    assert_eq!(status_to_code(Some("toolUse")), 200);
    assert_eq!(status_to_code(Some("length")), 200);
    assert_eq!(status_to_code(Some("error")), 500);
    assert_eq!(status_to_code(Some("aborted")), 499);
    assert_eq!(status_to_code(Some("timeout")), 504);
    assert_eq!(status_to_code(Some("mystery")), 200);
    assert_eq!(status_to_code(None), 200);
    assert!(is_known_stop_reason(Some("stop")));
    assert!(is_known_stop_reason(Some("timeout")));
    assert!(!is_known_stop_reason(Some("mystery")));
    assert!(!is_known_stop_reason(None));
}

#[test]
fn redacts_error_message_and_truncates_to_300_chars() {
    let raw = format!(
        "key sk-ABCDEFGHIJKLMNOPQRSTUVWXYZ123456 Bearer abc.def-ghi api_key=secret123 {}",
        "A".repeat(350)
    );
    let redacted = redact_error_message(Some(&raw)).expect("redacted");
    assert!(redacted.contains("[REDACTED]"));
    assert!(!redacted.contains("sk-ABCDEFGHIJKLMNOPQRSTUVWXYZ123456"));
    assert!(!redacted.contains("secret123"));
    assert!(!redacted.contains("Bearer abc.def-ghi"));
    assert!(redacted.chars().count() <= 300);
    assert_eq!(redact_error_message(Some("   ")), None);
    assert_eq!(redact_error_message(None), None);
}

#[test]
fn shared_error_redaction_covers_json_auth_headers_and_urls() {
    let redact = crate::services::usage_export::redact_error_message;

    let json = redact(Some(r#"{"api_key":"json-api-secret"}"#)).unwrap();
    assert!(json.contains("[REDACTED]"));
    assert!(!json.contains("json-api-secret"));

    let authorization = redact(Some("Authorization: Basic dXNlcjpwYXNz")).unwrap();
    assert!(authorization.contains("[REDACTED]"));
    assert!(!authorization.contains("dXNlcjpwYXNz"));

    let short_api_key = redact(Some("x-api-key: abc123")).unwrap();
    assert!(short_api_key.contains("[REDACTED]"));
    assert!(!short_api_key.contains("abc123"));

    let url = redact(Some(
        "https://user:url-password@example.com/v1?token=url-token",
    ))
    .unwrap();
    assert_eq!(url, "https://example.com/v1");
}

#[test]
fn decode_event_handles_plain_zstd_corrupt_and_limits() {
    let plain = br#"{"type":"message","id":"evt-1","message":{"role":"assistant"}}"#;
    match decode_event(Some(plain), None, None).expect("plain decodes") {
        DecodedEvent::Event(event, fingerprint) => {
            assert_eq!(event.id.as_deref(), Some("evt-1"));
            assert_eq!(fingerprint, None);
        }
        DecodedEvent::Archived => panic!("expected event"),
    }

    let text = br#"{"type":"thinking_level_change","thinkingLevel":"high"}"#;
    let compressed = zstd::stream::encode_all(&text[..], 3).expect("encode");
    match decode_event(None, Some(&compressed), Some(text.len() as i64)).expect("zstd decodes") {
        DecodedEvent::Event(event, _) => {
            assert_eq!(event.kind.as_deref(), Some("thinking_level_change"));
        }
        DecodedEvent::Archived => panic!("expected event"),
    }

    assert!(decode_event(Some(&[0xff, 0xfe]), None, None).is_err());
    assert!(decode_event(None, Some(&[0x00, 0x01, 0x02]), None).is_err());
    assert!(matches!(
        decode_event(None, None, None).expect("archived"),
        DecodedEvent::Archived
    ));

    let oversized = vec![b'a'; MAX_ZSTD_EVENT_BYTES + 1];
    let compressed = zstd::stream::encode_all(&oversized[..], 1).expect("encode");
    assert!(decode_event(None, Some(&compressed), Some(oversized.len() as i64)).is_err());
}

#[test]
fn sha256_fallback_is_stable_and_has_no_entry_id() {
    let bytes = br#"{"type":"message","message":{"role":"assistant","provider":"p"}}"#;
    let expected = format!("{CURSOR_PREFIX}{}", sha256_hex(bytes));
    assert_eq!(expected.len(), CURSOR_PREFIX.len() + 64);
    assert_ne!(sha256_hex(b"one"), sha256_hex(b"two"));

    let temp = tempdir().expect("tempdir");
    let root = temp.path();
    let (path, source) = create_store(root, "main");
    let event: Value = serde_json::from_slice(bytes).expect("event");
    insert_json(&source, "session-a", 0, &event, 1_700_000_000_000);
    insert_json(&source, "session-b", 0, &event, 1_700_000_000_000);
    drop(source);
    let db = Database::memory().expect("memory db");

    let result = sync(root, &db);
    assert_eq!(result.imported, 1);
    assert_eq!(result.skipped, 1);
    let stored = detail(&db, &expected).expect("imported once");
    assert_eq!(stored.provider_id, "p");
    let (has_entry_id,): (i64,) = {
        let conn = conn(&db);
        conn.query_row(
            "SELECT has_entry_id FROM session_usage_dedup WHERE request_id = ?1",
            [&expected],
            |row| Ok((row.get(0)?,)),
        )
        .expect("ledger row")
    };
    assert_eq!(has_entry_id, 0);
    clear_cursor(&db, &path);
    let rerun = sync(root, &db);
    assert_eq!(rerun.imported, 0);
    assert_eq!(rerun.skipped, 2);
}

#[test]
fn measured_latency_boundaries() {
    assert_eq!(measured_latency(Some(2_500), Some(0)), Some(2_500));
    assert_eq!(measured_latency(Some(2_500), Some(2_500)), Some(0));
    assert_eq!(
        measured_latency(Some(2 * 60 * 60 * 1000), Some(0)),
        Some(7_200_000)
    );
    assert_eq!(measured_latency(Some(0), Some(2_500)), None);
    assert_eq!(measured_latency(Some(25 * 60 * 60 * 1000), Some(0)), None);
    assert_eq!(measured_latency(None, Some(0)), None);
    assert_eq!(measured_latency(Some(0), None), None);
    assert_eq!(measured_latency(Some(i64::MAX), Some(i64::MIN)), None);
    assert_eq!(measured_latency(Some(i64::MIN), Some(i64::MAX)), None);
}

#[test]
fn seq_arithmetic_handles_extreme_values() {
    assert!(seq_regressed(5, i64::MIN));
    assert!(!seq_regressed(5, 0));
    assert!(seq_regressed(5, 10));
    assert_eq!(next_seq_after(Some(i64::MAX), 0), i64::MAX);
    assert_eq!(next_seq_after(Some(41), 0), 42);
    assert_eq!(next_seq_after(None, 7), 7);
}

#[test]
fn thinking_level_mapping_and_level_fallback() {
    assert_eq!(normalize_thinking_level("off").as_deref(), Some("none"));
    assert_eq!(normalize_thinking_level("none").as_deref(), Some("none"));
    assert_eq!(normalize_thinking_level("High").as_deref(), Some("high"));
    for level in [
        "minimal",
        "low",
        "medium",
        "high",
        "xhigh",
        "adaptive",
        "max",
        "ultra",
        "persistent",
    ] {
        assert_eq!(normalize_thinking_level(level).as_deref(), Some(level));
    }
    assert_eq!(normalize_thinking_level("mystery"), None);

    let mut event: RawEvent =
        serde_json::from_str(r#"{"type":"thinking_level_change","thinkingLevel":"high"}"#)
            .expect("event");
    assert_eq!(
        thinking_level_from_event(&event),
        Some(Some("high".to_string()))
    );
    event.thinking_level = None;
    event.level = Some("medium".to_string());
    assert_eq!(
        thinking_level_from_event(&event),
        Some(Some("medium".to_string()))
    );
    event.level = None;
    assert_eq!(thinking_level_from_event(&event), None);
}

#[test]
fn timestamp_parsing_accepts_epoch_and_iso() {
    assert_eq!(
        timestamp_value_ms(&json!(1789438199842_i64)),
        Some(1789438199842)
    );
    assert_eq!(
        timestamp_value_ms(&json!("2026-09-15T02:10:08.042Z")),
        parse_iso_ms("2026-09-15T02:10:08.042Z")
    );
    assert!(parse_iso_ms("2026-09-15T02:10:08.042Z").is_some());
    assert!(parse_iso_ms("not-a-time").is_none());
}

#[test]
fn duration_parsing_accepts_positive_bounded_values() {
    assert_eq!(duration_value_ms(&json!(5_660)), Some(5_660));
    assert_eq!(duration_value_ms(&json!("7501.6")), Some(7_502));
    assert_eq!(
        duration_value_ms(&json!(MAX_LATENCY_MS)),
        Some(MAX_LATENCY_MS)
    );
    assert_eq!(duration_value_ms(&json!(0)), None);
    assert_eq!(duration_value_ms(&json!(-1)), None);
    assert_eq!(duration_value_ms(&json!(MAX_LATENCY_MS + 1)), None);
    assert_eq!(duration_value_ms(&json!("not-a-number")), None);
}

#[test]
fn source_cost_parsing_requires_positive_total() {
    let usage: RawUsage = serde_json::from_value(json!({
        "cost": {
            "input": "0.1",
            "output": 0.2,
            "cacheRead": 0.01,
            "cacheWrite": 0.02,
            "total": "0.33"
        }
    }))
    .unwrap();
    let costs = parse_source_costs(Some(&usage)).unwrap();
    assert_eq!(costs[0].to_string(), "0.1");
    assert_eq!(costs[1].to_string(), "0.2");
    assert_eq!(costs[2].to_string(), "0.01");
    assert_eq!(costs[3].to_string(), "0.02");
    assert_eq!(costs[4].to_string(), "0.33");

    let zero: RawUsage = serde_json::from_value(json!({"cost": {"total": 0}})).unwrap();
    assert!(parse_source_costs(Some(&zero)).is_none());
    let missing: RawUsage = serde_json::from_value(json!({})).unwrap();
    assert!(parse_source_costs(Some(&missing)).is_none());

    let scientific: RawUsage = serde_json::from_value(json!({"cost": {"total": 1e-7}})).unwrap();
    assert_eq!(
        parse_source_costs(Some(&scientific)).unwrap()[4].to_string(),
        "0.0000001"
    );
    let scientific_text: RawUsage =
        serde_json::from_value(json!({"cost": {"total": "1e-7"}})).unwrap();
    assert_eq!(
        parse_source_costs(Some(&scientific_text)).unwrap()[4].to_string(),
        "0.0000001"
    );
}

#[test]
fn imports_plain_and_zstd_events_with_field_mapping() {
    let temp = tempdir().expect("tempdir");
    let root = temp.path();
    let (path, source) = create_store(root, "main");
    let completion =
        chrono::DateTime::parse_from_rfc3339("2026-09-15T02:10:08.042Z").expect("completion");
    let start_ms = completion.timestamp_millis() - 2_500;
    let mut plain = assistant("evt-plain", "litellm", "anthropic/qwen3.8-max");
    plain["timestamp"] = json!("2026-09-15T02:10:08.042Z");
    plain["message"]["timestamp"] = json!(start_ms);
    insert_json(
        &source,
        "session-1",
        0,
        &plain,
        completion.timestamp_millis(),
    );

    let mut compressed = assistant("evt-zstd", "cc-router", "deepseek-chat");
    compressed["timestamp"] = json!("2026-09-15T02:10:08.042Z");
    compressed["message"]["timestamp"] = json!(start_ms);
    insert_zstd(
        &source,
        "session-1",
        1,
        &compressed,
        completion.timestamp_millis(),
    );
    drop(source);

    let db = Database::memory().expect("memory db");
    let result = sync(root, &db);
    assert_eq!(result.imported, 2);
    assert_eq!(result.skipped, 0);
    assert!(result.errors.is_empty());

    let stored = detail(&db, "openclaw:evt-zstd").expect("zstd row");
    assert_eq!(stored.input_tokens, 1000);
    assert_eq!(stored.output_tokens, 100);
    assert_eq!(stored.cache_read_tokens, 200);
    assert_eq!(stored.cache_creation_tokens, 50);
    assert_eq!(stored.input_token_semantics, INPUT_TOKEN_SEMANTICS_FRESH);
    assert_eq!(stored.latency_ms, 2_500);
    assert_eq!(stored.duration_ms, Some(2_500));
    assert_eq!(stored.first_token_ms, None);
    assert_eq!(stored.created_at, completion.timestamp());
    assert_eq!(stored.model, "deepseek-chat");
    assert_eq!(stored.provider_id, "cc-router");
    assert_eq!(stored.data_source, OPENCLAW_DATA_SOURCE);
    assert_eq!(stored.provider_type, OPENCLAW_PROVIDER_TYPE);
    assert_eq!(stored.session_id, "session-1");

    let fresh_input: i64 = {
        let conn = conn(&db);
        let expression = crate::services::sql_helpers::fresh_input_sql("");
        conn.query_row(
            &format!("SELECT {expression} FROM proxy_request_logs WHERE request_id = 'openclaw:evt-zstd'"),
            [],
            |row| row.get(0),
        )
        .expect("fresh input")
    };
    assert_eq!(fresh_input, 1000);
    assert_eq!(
        count(
            &db,
            "SELECT COUNT(*) FROM session_log_sync WHERE file_path LIKE 'openclaw:%'"
        ),
        1
    );
    let state = parser_state(&db, &path);
    assert_eq!(state["v"], 1);
    assert_eq!(state["ev"], json!(EFFORT_RULE_VERSION));
    assert_eq!(state["sessions"]["session-1"]["next_seq"], 2);
}

#[test]
fn applies_inclusion_rules_and_skips_filtered_assistant_events() {
    let temp = tempdir().expect("tempdir");
    let root = temp.path();
    let (_, source) = create_store(root, "main");
    let mut seq = 0;
    let mut add = |event: Value| {
        insert_json(&source, "session-1", seq, &event, 1_700_000_000_000 + seq);
        seq += 1;
    };

    add(assistant("real", "litellm", "m1"));
    add(assistant("synthetic", "openclaw", "delivery-mirror"));
    let mut missing = assistant("missing", "litellm", "m1");
    missing["message"]
        .as_object_mut()
        .unwrap()
        .remove("provider");
    add(missing);
    let mut compaction = assistant("compaction", "litellm", "m1");
    compaction["type"] = json!("compaction");
    add(compaction);

    let mut zero_stop = assistant("zero-stop", "litellm", "m1");
    zero_stop["message"]["usage"] = json!({"totalTokens": 0});
    add(zero_stop);
    let mut zero_tool = assistant("zero-tool", "litellm", "m1");
    zero_tool["message"]["usage"] = json!({"totalTokens": 0});
    zero_tool["message"]["stopReason"] = json!("toolUse");
    add(zero_tool);
    let mut zero_error = assistant("zero-error", "litellm", "m1");
    zero_error["message"]["usage"] = json!({"totalTokens": 0});
    zero_error["message"]["stopReason"] = json!("error");
    zero_error["message"]["errorMessage"] = json!("boom");
    add(zero_error);
    let mut zero_aborted = assistant("zero-aborted", "litellm", "m1");
    zero_aborted["message"]["usage"] = json!({"totalTokens": 0});
    zero_aborted["message"]["stopReason"] = json!("aborted");
    zero_aborted["message"]["errorMessage"] = json!("stopped");
    add(zero_aborted);
    drop(source);

    let db = Database::memory().expect("memory db");
    let result = sync(root, &db);
    assert_eq!(result.imported, 5);
    assert_eq!(result.skipped, 2);
    assert!(result.errors.is_empty());
    assert_eq!(
        count(
            &db,
            "SELECT COUNT(*) FROM proxy_request_logs WHERE provider_id = '_openclaw_session'"
        ),
        0
    );
    assert_eq!(detail(&db, "openclaw:zero-stop").unwrap().status_code, 200);
    assert_eq!(detail(&db, "openclaw:zero-tool").unwrap().status_code, 200);
    assert_eq!(detail(&db, "openclaw:zero-error").unwrap().status_code, 500);
    assert_eq!(
        detail(&db, "openclaw:zero-error")
            .unwrap()
            .error_message
            .as_deref(),
        Some("boom")
    );
    assert_eq!(
        detail(&db, "openclaw:zero-aborted").unwrap().status_code,
        499
    );
    let zero = detail(&db, "openclaw:zero-stop").unwrap();
    assert_eq!(zero.input_tokens, 0);
    assert_eq!(zero.total_cost_usd, "0");
}

#[test]
fn dedupes_forked_events_across_sessions() {
    let temp = tempdir().expect("tempdir");
    let root = temp.path();
    let (path, source) = create_store(root, "main");
    let event = assistant("shared-id", "litellm", "m1");
    insert_json(&source, "session-a", 0, &event, 1_700_000_000_000);
    insert_json(&source, "session-b", 0, &event, 1_700_000_000_000);
    drop(source);

    let db = Database::memory().expect("memory db");
    let first = sync(root, &db);
    assert_eq!(first.imported, 1);
    assert_eq!(first.skipped, 1);
    assert_eq!(
        count(
            &db,
            "SELECT COUNT(*) FROM proxy_request_logs WHERE request_id = 'openclaw:shared-id'"
        ),
        1
    );
    assert_eq!(
        count(
            &db,
            "SELECT COUNT(*) FROM session_usage_dedup WHERE request_id = 'openclaw:shared-id'"
        ),
        1
    );
    let (has_entry_id,): (i64,) = {
        let conn = conn(&db);
        conn.query_row(
            "SELECT has_entry_id FROM session_usage_dedup WHERE request_id = 'openclaw:shared-id'",
            [],
            |row| Ok((row.get(0)?,)),
        )
        .expect("ledger row")
    };
    assert_eq!(has_entry_id, 1);

    clear_cursor(&db, &path);
    let rerun = sync(root, &db);
    assert_eq!(rerun.imported, 0);
    assert_eq!(rerun.skipped, 2);
    assert_eq!(
        count(
            &db,
            "SELECT COUNT(*) FROM proxy_request_logs WHERE request_id = 'openclaw:shared-id'"
        ),
        1
    );
}

#[test]
fn incremental_scan_imports_only_new_events_and_uses_fast_path() {
    let temp = tempdir().expect("tempdir");
    let root = temp.path();
    let (path, source) = create_store(root, "main");
    insert_json(&source, "session-1", 0, &assistant("e0", "p", "m"), 1);
    insert_json(&source, "session-1", 1, &assistant("e1", "p", "m"), 2);
    let db = Database::memory().expect("memory db");

    let first = sync(root, &db);
    assert_eq!(first.imported, 2);
    assert_eq!(first.skipped, 0);

    insert_json(&source, "session-1", 2, &assistant("e2", "p", "m"), 3);
    insert_json(&source, "session-1", 3, &assistant("e3", "p", "m"), 4);
    let second = sync(root, &db);
    assert_eq!(second.imported, 2);
    assert_eq!(second.skipped, 0);
    assert_eq!(
        parser_state(&db, &path)["sessions"]["session-1"]["next_seq"],
        4
    );

    let third = sync(root, &db);
    assert_eq!(third.imported, 0);
    assert_eq!(third.skipped, 0);
    assert_eq!(third.files_scanned, 1);
}

#[test]
fn restores_thinking_level_on_incremental_scan() {
    let temp = tempdir().expect("tempdir");
    let root = temp.path();
    let (path, source) = create_store(root, "main");
    insert_json(&source, "session-1", 0, &thinking("high"), 1);
    insert_json(&source, "session-1", 1, &assistant("a", "p", "m"), 2);
    let db = Database::memory().expect("memory db");
    sync(root, &db);
    assert_eq!(
        detail(&db, "openclaw:a")
            .unwrap()
            .reasoning_effort
            .as_deref(),
        Some("high")
    );

    insert_json(&source, "session-1", 2, &assistant("b", "p", "m"), 3);
    let second = sync(root, &db);
    assert_eq!(second.imported, 1);
    assert_eq!(
        detail(&db, "openclaw:b")
            .unwrap()
            .reasoning_effort
            .as_deref(),
        Some("high")
    );
    assert_eq!(
        parser_state(&db, &path)["sessions"]["session-1"]["level"],
        "high"
    );
}

#[test]
fn ev_migration_triggers_full_rescan_and_backfills_effort() {
    let temp = tempdir().expect("tempdir");
    let root = temp.path();
    let (path, source) = create_store(root, "main");
    insert_json(&source, "session-1", 0, &thinking("high"), 1);
    insert_json(&source, "session-1", 1, &assistant("a", "p", "m"), 2);
    drop(source);
    let db = Database::memory().expect("memory db");
    sync(root, &db);

    {
        let mut state = parser_state(&db, &path);
        // 模拟升级前的规则版本，验证 1 -> 2 会触发全量补录。
        state["ev"] = json!(1);
        let conn = conn(&db);
        conn.execute(
            "UPDATE proxy_request_logs SET reasoning_effort = NULL WHERE request_id = 'openclaw:a'",
            [],
        )
        .expect("clear effort");
        conn.execute(
            "UPDATE session_log_sync SET parser_state = ?1 WHERE file_path = ?2",
            params![state.to_string(), store_key(&path)],
        )
        .expect("downgrade ev");
    }

    let result = sync(root, &db);
    assert_eq!(result.imported, 0);
    assert_eq!(
        detail(&db, "openclaw:a")
            .unwrap()
            .reasoning_effort
            .as_deref(),
        Some("high")
    );
    assert_eq!(parser_state(&db, &path)["ev"], json!(EFFORT_RULE_VERSION));
}

#[test]
fn reasoning_effort_synced_zero_triggers_backfill() {
    let temp = tempdir().expect("tempdir");
    let root = temp.path();
    let (path, source) = create_store(root, "main");
    insert_json(&source, "session-1", 0, &thinking("high"), 1);
    insert_json(&source, "session-1", 1, &assistant("a", "p", "m"), 2);
    drop(source);
    let db = Database::memory().expect("memory db");
    sync(root, &db);

    {
        let conn = conn(&db);
        conn.execute(
            "UPDATE proxy_request_logs SET reasoning_effort = NULL WHERE request_id = 'openclaw:a'",
            [],
        )
        .expect("clear effort");
        conn.execute(
            "UPDATE session_log_sync SET reasoning_effort_synced = 0 WHERE file_path = ?1",
            [&store_key(&path)],
        )
        .expect("clear flag");
    }

    let result = sync(root, &db);
    assert_eq!(result.imported, 0);
    assert_eq!(
        detail(&db, "openclaw:a")
            .unwrap()
            .reasoning_effort
            .as_deref(),
        Some("high")
    );
    assert!(cursor(&db, &path).unwrap().3);
}

#[test]
fn created_at_falls_back_to_source_column_and_missing_start_is_zero() {
    let temp = tempdir().expect("tempdir");
    let root = temp.path();
    let (_, source) = create_store(root, "main");
    let mut event = assistant("no-top-time", "p", "m");
    event.as_object_mut().unwrap().remove("timestamp");
    event["message"]
        .as_object_mut()
        .unwrap()
        .remove("timestamp");
    insert_json(&source, "session-1", 0, &event, 1_792_994_908_767);
    drop(source);

    let db = Database::memory().expect("memory db");
    let result = sync(root, &db);
    assert_eq!(result.imported, 1);
    let stored = detail(&db, "openclaw:no-top-time").unwrap();
    assert_eq!(stored.created_at, 1_792_994_908);
    assert_eq!(stored.latency_ms, 0);
    assert_eq!(stored.duration_ms, None);
}

#[test]
fn zero_top_level_timestamp_falls_back_to_source_column() {
    let temp = tempdir().expect("tempdir");
    let root = temp.path();
    let (_, source) = create_store(root, "main");
    let mut event = assistant("zero-top-time", "p", "m");
    event["timestamp"] = json!("1970-01-01T00:00:00Z");
    insert_json(&source, "session-1", 0, &event, 1_792_994_908_767);
    drop(source);

    let db = Database::memory().expect("memory db");
    let result = sync(root, &db);
    assert_eq!(result.imported, 1);
    assert_eq!(
        detail(&db, "openclaw:zero-top-time").unwrap().created_at,
        1_792_994_908
    );
}

#[test]
fn corrupt_rows_are_skipped_without_blocking_the_store() {
    let temp = tempdir().expect("tempdir");
    let root = temp.path();
    let (path, source) = create_store(root, "main");
    insert_json(&source, "session-1", 0, &assistant("good-1", "p", "m"), 1);
    source
        .execute(
            "INSERT INTO transcript_events (session_id, seq, event_json, created_at)
             VALUES ('session-1', 1, CAST(x'ff00' AS TEXT), 2)",
            [],
        )
        .expect("insert invalid utf8");
    source
        .execute(
            "INSERT INTO transcript_events (session_id, seq, event_zstd, created_at)
             VALUES ('session-1', 2, x'000102', 3)",
            [],
        )
        .expect("insert corrupt zstd");
    source
        .execute(
            "INSERT INTO transcript_events (session_id, seq, event_json, event_zstd, created_at)
             VALUES ('session-1', 3, NULL, NULL, 4)",
            [],
        )
        .expect("insert archived row");
    insert_json(&source, "session-1", 4, &assistant("good-2", "p", "m"), 5);
    drop(source);

    let db = Database::memory().expect("memory db");
    let result = sync(root, &db);
    assert_eq!(result.imported, 2);
    assert_eq!(result.skipped, 3);
    assert!(result.errors.is_empty());
    assert!(cursor(&db, &path).is_some());
}

#[test]
fn not_a_database_is_skipped_without_error_or_cursor() {
    let temp = tempdir().expect("tempdir");
    let root = temp.path();
    let dir = root.join("agents").join("broken").join("agent");
    fs::create_dir_all(&dir).expect("create dir");
    let path = dir.join(STORE_FILE);
    fs::write(&path, b"not a database at all").expect("write garbage");

    let db = Database::memory().expect("memory db");
    let result = sync(root, &db);
    assert_eq!(result.files_scanned, 1);
    assert_eq!(result.imported, 0);
    assert_eq!(result.skipped, 0);
    assert!(result.errors.is_empty());
    assert!(cursor(&db, &path).is_none());
}

#[test]
fn missing_transcript_table_keeps_existing_cursor() {
    let temp = tempdir().expect("tempdir");
    let root = temp.path();
    let (path, source) = create_store_with_schema(root, "main", "CREATE TABLE other (x INTEGER);");
    drop(source);
    let db = Database::memory().expect("memory db");
    {
        let conn = conn(&db);
        conn.execute(
            "INSERT INTO session_log_sync
                (file_path, last_modified, last_line_offset, last_synced_at, parser_state)
             VALUES (?1, 123, 456, 789, 'kept')",
            [&store_key(&path)],
        )
        .expect("seed cursor");
    }

    let result = sync(root, &db);
    assert_eq!(result.files_scanned, 1);
    assert_eq!(result.imported, 0);
    assert!(result.errors.is_empty());
    assert_eq!(cursor(&db, &path).unwrap().0, 123);
    assert_eq!(cursor(&db, &path).unwrap().2.as_deref(), Some("kept"));
}

#[test]
fn backfills_missing_ledger_when_detail_already_exists() {
    let temp = tempdir().expect("tempdir");
    let root = temp.path();
    let (path, source) = create_store(root, "main");
    insert_json(&source, "session-1", 0, &assistant("a", "p", "m"), 1);
    drop(source);
    let db = Database::memory().expect("memory db");
    sync(root, &db);
    {
        let conn = conn(&db);
        conn.execute(
            "DELETE FROM session_usage_dedup WHERE request_id = 'openclaw:a'",
            [],
        )
        .expect("drop ledger");
    }
    clear_cursor(&db, &path);

    let result = sync(root, &db);
    assert_eq!(result.imported, 0);
    assert_eq!(result.skipped, 1);
    assert_eq!(
        count(
            &db,
            "SELECT COUNT(*) FROM session_usage_dedup WHERE request_id = 'openclaw:a'"
        ),
        1
    );
}

#[test]
fn prices_known_models_and_zeroes_unknown_models() {
    let temp = tempdir().expect("tempdir");
    let root = temp.path();
    let (_, source) = create_store(root, "main");
    insert_json(
        &source,
        "session-1",
        0,
        &assistant("known", "p", "openclaw-priced-model"),
        1,
    );
    insert_json(
        &source,
        "session-1",
        1,
        &assistant("unknown", "p", "openclaw-unknown-model"),
        2,
    );
    insert_json(
        &source,
        "session-1",
        2,
        &assistant("prefixed", "p", "cc-router:openclaw-bare-model"),
        3,
    );
    drop(source);

    let db = Database::memory().expect("memory db");
    {
        let conn = conn(&db);
        for model in ["openclaw-priced-model", "openclaw-bare-model"] {
            conn.execute(
                "INSERT INTO model_pricing
                    (model_id, display_name, input_cost_per_million, output_cost_per_million,
                     cache_read_cost_per_million, cache_creation_cost_per_million)
                 VALUES (?1, 'Test', '1', '2', '0.5', '1')",
                [model],
            )
            .expect("insert pricing");
        }
    }

    let result = sync(root, &db);
    assert_eq!(result.imported, 3);
    let known = detail(&db, "openclaw:known").unwrap();
    assert_eq!(known.input_cost_usd, "0.001");
    assert_eq!(known.output_cost_usd, "0.0002");
    assert_eq!(known.cache_read_cost_usd, "0.0001");
    assert_eq!(known.cache_creation_cost_usd, "0.00005");
    assert_eq!(known.total_cost_usd, "0.00135");
    assert_eq!(known.pricing_model, None);

    let unknown = detail(&db, "openclaw:unknown").unwrap();
    assert_eq!(unknown.input_cost_usd, "0");
    assert_eq!(unknown.output_cost_usd, "0");
    assert_eq!(unknown.total_cost_usd, "0");

    let prefixed = detail(&db, "openclaw:prefixed").unwrap();
    assert_eq!(
        prefixed.pricing_model.as_deref(),
        Some("openclaw-bare-model")
    );
    assert_eq!(prefixed.total_cost_usd, "0.00135");
}

#[test]
fn resolve_pricing_model_only_strips_priced_route_prefixes() {
    let db = Database::memory().expect("memory db");
    {
        let conn = conn(&db);
        for model in ["openclaw-bare-model", "bar"] {
            conn.execute(
                "INSERT INTO model_pricing
                    (model_id, display_name, input_cost_per_million, output_cost_per_million,
                     cache_read_cost_per_million, cache_creation_cost_per_million)
                 VALUES (?1, 'Test', '1', '2', '0.5', '1')",
                [model],
            )
            .expect("insert pricing");
        }
    }

    let conn = conn(&db);
    assert_eq!(
        resolve_pricing_model(&conn, "openrouter/moonshot/kimi-k2-novel:free"),
        None
    );
    assert_eq!(resolve_pricing_model(&conn, "qwen3:32b"), None);
    assert_eq!(resolve_pricing_model(&conn, "openrouter/foo:bar"), None);
    assert_eq!(
        resolve_pricing_model(&conn, "cc-router:openclaw-bare-model").as_deref(),
        Some("openclaw-bare-model")
    );
}

#[test]
fn resolve_pricing_model_keeps_priced_free_variant_unchanged() {
    let db = Database::memory().expect("memory db");
    let model = "openrouter/moonshot/kimi-k2-novel:free";
    {
        let conn = conn(&db);
        conn.execute(
            "INSERT INTO model_pricing
                (model_id, display_name, input_cost_per_million, output_cost_per_million,
                 cache_read_cost_per_million, cache_creation_cost_per_million)
             VALUES (?1, 'Test', '1', '2', '0.5', '1')",
            [model],
        )
        .expect("insert pricing");
    }

    let conn = conn(&db);
    assert_eq!(resolve_pricing_model(&conn, model), None);
}

#[test]
fn source_cost_is_preserved_over_model_pricing() {
    let temp = tempdir().expect("tempdir");
    let root = temp.path();
    let (_, source) = create_store(root, "main");
    let mut event = assistant("billed", "p", "openclaw-priced-model");
    event["message"]["usage"]["cost"] = json!({
        "input": "0.2",
        "output": "0.22",
        "total": "0.42"
    });
    insert_json(&source, "session-1", 0, &event, 1);
    drop(source);

    let db = Database::memory().expect("memory db");
    {
        let conn = conn(&db);
        conn.execute(
            "INSERT INTO model_pricing
                (model_id, display_name, input_cost_per_million, output_cost_per_million,
                 cache_read_cost_per_million, cache_creation_cost_per_million)
             VALUES ('openclaw-priced-model', 'Test', '1', '2', '0.5', '1')",
            [],
        )
        .expect("insert pricing");
    }

    let result = sync(root, &db);
    assert_eq!(result.imported, 1);
    let row = detail(&db, "openclaw:billed").unwrap();
    assert_eq!(row.input_cost_usd, "0.2");
    assert_eq!(row.output_cost_usd, "0.22");
    assert_eq!(row.cache_read_cost_usd, "0");
    assert_eq!(row.cache_creation_cost_usd, "0");
    assert_eq!(row.total_cost_usd, "0.42");
}

#[test]
fn discovers_only_exact_agent_stores_and_ignores_siblings() {
    let temp = tempdir().expect("tempdir");
    let root = temp.path();
    let (path_a, source_a) = create_store(root, "a");
    insert_json(&source_a, "s-a", 0, &assistant("a-1", "p", "m"), 1);
    fs::copy(
        &path_a,
        path_a.with_file_name("openclaw-agent.sqlite.generation-lock.sqlite"),
    )
    .expect("sibling");
    fs::write(root.join("agents").join("a").join("openclaw.json"), b"{}").expect("decoy");
    let (_, source_b) = create_store(root, "b");
    insert_json(&source_b, "s-b", 0, &assistant("b-1", "p", "m"), 1);
    fs::create_dir_all(root.join("agents").join("c").join("agent")).expect("empty agent");
    drop((source_a, source_b));

    let db = Database::memory().expect("memory db");
    let result = sync(root, &db);
    assert_eq!(result.files_scanned, 2);
    assert_eq!(result.imported, 2);
    assert!(result.errors.is_empty());
}

#[test]
fn wal_mtime_is_part_of_the_cursor_version() {
    let temp = tempdir().expect("tempdir");
    let root = temp.path();
    let (path, source) = create_store(root, "main");
    insert_json(&source, "s", 0, &assistant("a", "p", "m"), 1);
    drop(source);
    let wal = sibling_path(&path, "-wal");
    fs::write(&wal, b"").expect("create wal");
    let wal_time = SystemTime::UNIX_EPOCH + Duration::from_secs(2_000_000_000);
    fs::OpenOptions::new()
        .write(true)
        .open(&wal)
        .expect("open wal")
        .set_modified(wal_time)
        .expect("set wal mtime");

    let db = Database::memory().expect("memory db");
    sync(root, &db);
    let expected = wal_time
        .duration_since(SystemTime::UNIX_EPOCH)
        .expect("duration")
        .as_nanos() as i64;
    assert_eq!(cursor(&db, &path).unwrap().0, expected);
}

#[test]
fn zero_batch_still_writes_the_cursor() {
    let temp = tempdir().expect("tempdir");
    let root = temp.path();
    let (path, source) = create_store(root, "main");
    insert_json(&source, "s", 0, &thinking("high"), 1);
    drop(source);
    let db = Database::memory().expect("memory db");
    let result = sync(root, &db);
    assert_eq!(result.imported, 0);
    assert_eq!(result.skipped, 0);
    let state = parser_state(&db, &path);
    assert_eq!(state["ev"], json!(EFFORT_RULE_VERSION));
    assert_eq!(state["sessions"]["s"]["level"], "high");
}

#[test]
fn old_schema_without_optional_columns_still_imports() {
    let temp = tempdir().expect("tempdir");
    let root = temp.path();
    let (_, source) = create_store_with_schema(root, "main", OLD_SOURCE_SCHEMA);
    insert_json(&source, "s", 0, &assistant("a", "p", "m"), 1);
    drop(source);
    let db = Database::memory().expect("memory db");
    let result = sync(root, &db);
    assert_eq!(result.imported, 1);
    assert!(result.errors.is_empty());
}

#[test]
fn partial_batch_counts_survive_store_error_and_refresh_usage() {
    let temp = tempdir().expect("tempdir");
    let root = temp.path();
    let (path, source) = create_store(root, "main");
    let total = MAX_BATCH_EVENTS as i64 + 1;
    for seq in 0..total {
        insert_json(
            &source,
            "s",
            seq,
            &assistant(&format!("e{seq}"), "p", "m"),
            seq + 1,
        );
    }
    drop(source);

    let db = Database::memory().expect("memory db");
    crate::usage_events::take_test_notify_count();
    FAIL_AFTER_BATCH.with(|value| value.set(Some(1)));
    let result = sync(root, &db);
    FAIL_AFTER_BATCH.with(|value| value.set(None));

    assert_eq!(result.imported, MAX_BATCH_EVENTS as u32);
    assert_eq!(result.skipped, 0);
    assert_eq!(result.errors.len(), 1);
    assert_eq!(
        count(&db, "SELECT COUNT(*) FROM proxy_request_logs"),
        MAX_BATCH_EVENTS as i64
    );
    assert!(cursor(&db, &path).is_none(), "cursor must not advance");
    assert!(
        crate::usage_events::take_test_notify_count() > 0,
        "partial imports must refresh the usage page"
    );
}
