use super::*;
use crate::services::session_usage::sync_all_unlocked;
use crate::usage_events::take_test_notify_count;
use crate::vibe_config::ConfiguredModelInfo;
use rust_decimal::Decimal;
use serde_json::json;
use serial_test::serial;
use std::io::Write;
use std::str::FromStr;

fn write_json(path: &Path, value: &Value) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(path, serde_json::to_vec_pretty(value).unwrap()).unwrap();
}

fn append_jsonl(path: &Path, lines: &[Value]) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    let mut file = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .unwrap();
    for line in lines {
        writeln!(file, "{}", serde_json::to_string(line).unwrap()).unwrap();
    }
}

fn core_input_ts(time_ms: i64, cmd: Value) -> Value {
    json!({
        "type": "core_input",
        "payload": {
            "input": {
                "command": cmd,
                "determinism": { "time_unix_ms": time_ms }
            }
        }
    })
}

fn projection_completion(model: Option<&str>, provider: Option<&str>) -> Value {
    json!({
        "type": "projection_delta",
        "payload": {
            "session_api": {
                "agent_config": {
                    "completion": {
                        "model": model,
                        "type": provider
                    }
                }
            }
        }
    })
}

fn completion_intent(action_id: &str) -> Value {
    json!({
        "type": "action_intent",
        "payload": {
            "action_id": action_id,
            "kind": "completion"
        }
    })
}

fn completion_succeeded(
    action_id: &str,
    time_ms: i64,
    input: u64,
    output: u64,
    cached: u64,
    cache_write: u64,
) -> Value {
    core_input_ts(
        time_ms,
        json!({
            "type": "completion_succeeded",
            "action_id": action_id,
            "result": {
                "usage": {
                    "input_tokens": input,
                    "output_tokens": output,
                    "cached_input_tokens": cached,
                    "cache_write_tokens": cache_write,
                    "total_tokens": input + output
                }
            }
        }),
    )
}

fn completion_failed(action_id: &str, code: &str, message: &str) -> Value {
    json!({
        "type": "action_result",
        "payload": {
            "action_id": action_id,
            "result": {
                "type": "completion_failed",
                "error": {
                    "code": code,
                    "message": message
                }
            }
        }
    })
}

#[allow(clippy::too_many_arguments)]
fn write_listing_summary(
    session_dir: &Path,
    session_id: &str,
    parent_id: Option<&str>,
    root_id: Option<&str>,
    created_ms: i64,
    updated_ms: i64,
    active_model: Option<&str>,
    catalogue: Option<Value>,
    tokens: (u64, u64, u64),
) {
    let val = json!({
        "summary_version": 1,
        "entry": {
            "session_id": session_id,
            "session": {
                "id": session_id,
                "rootSessionId": root_id,
                "parentSessionId": parent_id,
                "createdAt": created_ms,
                "updatedAt": updated_ms,
                "tokenUsage": {
                    "inputTokens": tokens.0,
                    "outputTokens": tokens.1,
                    "totalTokens": tokens.0 + tokens.1,
                    "cachedInputTokens": tokens.2
                }
            },
            "metadata": {
                "active_model": active_model,
                "completion_catalogue": catalogue,
                "root_session_id": root_id,
                "parent_session_id": parent_id
            }
        }
    });
    write_json(&session_dir.join("listing-summary.json"), &val);
}

fn write_generation_projection(
    session_dir: &Path,
    generation: &str,
    updated_ms: i64,
    model: Option<&str>,
    provider: Option<&str>,
    set_current: bool,
) {
    let proj = json!({
        "session_api": {
            "agent_config": {
                "completion": {
                    "model": model,
                    "type": provider
                }
            }
        },
        "snapshot": {
            "session": {
                "updatedAt": updated_ms
            }
        }
    });
    write_json(
        &session_dir
            .join("generations")
            .join(generation)
            .join("projection-state.json"),
        &proj,
    );
    if set_current {
        write_json(
            &session_dir.join("CURRENT"),
            &json!({ "generation": generation }),
        );
    }
}

fn total_cost_for_vibe(db: &Database) -> Decimal {
    let conn = db.conn.lock().unwrap();
    let mut stmt = conn
        .prepare("SELECT total_cost_usd FROM proxy_request_logs WHERE app_type = 'vibe'")
        .unwrap();
    stmt.query_map([], |row| row.get::<_, String>(0))
        .unwrap()
        .map(|s| Decimal::from_str(&s.unwrap()).unwrap())
        .sum()
}

fn vibe_log_filters() -> crate::services::usage_stats::LogFilters {
    crate::services::usage_stats::LogFilters {
        app_type: Some("vibe".to_string()),
        ..Default::default()
    }
}

#[test]
fn vibe_endpoint_attribution_uses_the_most_specific_complete_path() {
    let mut config = UsageConfigSnapshot::default();
    for (path, provider) in [
        ("v1", "relay"),
        ("v1/team", "team"),
        ("v1/team/v2", "team-v2"),
    ] {
        config
            .provider_endpoints
            .insert(format!("https://relay.example/{path}"), provider.into());
    }
    for (endpoint, expected) in [
        ("HTTPS://RELAY.EXAMPLE/v1/team/", Some("team")),
        (
            "https://relay.example/v1/team/v2/chat/completions",
            Some("team-v2"),
        ),
        ("https://relay.example/v1/teams/chat", Some("relay")),
        ("https://relay.example/v10", None),
        ("https://api.mistral.ai/v1", Some("mistral")),
    ] {
        assert_eq!(
            match_provider_from_endpoint(endpoint, &config).map(|p| p.name),
            expected,
            "{endpoint}"
        );
    }
}

#[test]
fn vibe_upgrades_short_endpoint_attribution_without_changing_explicit_providers(
) -> Result<(), AppError> {
    let db = Database::memory()?;
    let tmp = tempfile::tempdir().unwrap();
    let sid = "nested-relays";
    let dir = tmp.path().join(sid);
    let t = 1_796_800_000_000;
    let mut config = UsageConfigSnapshot::default();
    config
        .provider_endpoints
        .insert("https://relay.example/v1".into(), "default-relay".into());
    write_listing_summary(
        &dir,
        sid,
        None,
        None,
        t,
        t + 2000,
        None,
        Some(
            json!({"model":"deepseek-v4-1-flash-1017","endpoint":"https://relay.example/v1/team"}),
        ),
        (2000, 200, 0),
    );
    append_jsonl(
        &dir.join("journal/01.jsonl"),
        &[
            completion_succeeded("fallback", t, 1000, 100, 0, 0),
            projection_completion(None, Some("default-relay")),
            completion_succeeded("explicit", t + 2000, 1000, 100, 0, 0),
        ],
    );
    assert_eq!(sync_vibe_root(&db, tmp.path(), &config)?.imported, 2);
    db.conn.lock().unwrap().execute(
        "UPDATE session_log_sync SET parser_state=json_remove(parser_state,'$.missing_attribution') WHERE file_path=?1",
        [format!("{SESSION_CURSOR_PREFIX}{sid}")],
    )?;
    config
        .provider_endpoints
        .insert("https://relay.example/v1/team".into(), "team".into());
    take_test_notify_count();
    let upgraded = sync_vibe_root(&db, tmp.path(), &config)?;
    assert!(upgraded.errors.is_empty());
    assert_eq!(take_test_notify_count(), 1);
    assert_eq!(upgraded.imported, 0);
    let rows = db.get_request_logs(&vibe_log_filters(), 0, 5)?;
    assert_eq!(rows.total, 2);
    assert_eq!(rows.data[0].provider_id, "default-relay");
    assert_eq!(rows.data[1].provider_id, "team");
    assert_eq!(sync_vibe_root(&db, tmp.path(), &config)?.files_scanned, 0);
    Ok(())
}

#[test]
fn vibe_backfills_missing_attribution_as_metadata_arrives_without_new_events(
) -> Result<(), AppError> {
    let db = Database::memory()?;
    let tmp = tempfile::tempdir().unwrap();
    let cfg = UsageConfigSnapshot::default();
    let sid = "journal-first";
    let dir = tmp.path().join(sid);
    let t = 1_796_800_000_000;
    append_jsonl(
        &dir.join("journal/01.jsonl"),
        &[
            completion_succeeded("unattributed", t, 10_000, 500, 6_000, 0),
            projection_completion(Some("explicit"), Some("other-provider")),
            completion_succeeded("explicit", t + 2000, 1000, 100, 0, 0),
        ],
    );

    let first = sync_vibe_root(&db, tmp.path(), &cfg)?;
    assert!(first.errors.is_empty());
    assert_eq!(first.imported, 2);
    let before = db.get_request_logs(&vibe_log_filters(), 0, 10)?;
    assert_eq!(before.data[1].model, "unknown");
    assert_eq!(before.data[1].provider_id, VIBE_PROVIDER_PLACEHOLDER);
    assert_eq!(total_cost_for_vibe(&db), Decimal::ZERO);

    // Older versions wrote journal cursors without tracking unresolved fields.
    db.conn.lock().unwrap().execute(
        "UPDATE session_log_sync SET parser_state=json_remove(parser_state,'$.missing_attribution') WHERE file_path=?1",
        [format!("{SESSION_CURSOR_PREFIX}{sid}")],
    )?;
    write_json(
        &dir.join("meta.json"),
        &json!({"config":{"model_name":"deepseek-v4-1-flash-1017"}}),
    );
    take_test_notify_count();
    let priced = sync_vibe_root(&db, tmp.path(), &cfg)?;
    assert!(priced.errors.is_empty());
    assert_eq!(take_test_notify_count(), 1);
    assert_eq!(priced.imported, 0);
    let cost = total_cost_for_vibe(&db);
    assert!(cost > Decimal::ZERO);
    assert_eq!(sync_vibe_root(&db, tmp.path(), &cfg)?.imported, 0);
    assert_eq!(take_test_notify_count(), 0);

    // The projection can arrive without a change to either the journal or the summary.
    write_generation_projection(
        &dir,
        "0000000000000001",
        t + 2000,
        None,
        Some("relay"),
        true,
    );
    let attributed = sync_vibe_root(&db, tmp.path(), &cfg)?;
    assert!(attributed.errors.is_empty());
    assert_eq!(take_test_notify_count(), 1);
    assert_eq!(attributed.imported, 0);
    let after = db.get_request_logs(&vibe_log_filters(), 0, 10)?;
    assert_eq!(after.total, 2);
    assert_eq!(after.data[0].model, "explicit");
    assert_eq!(after.data[0].provider_id, "other-provider");
    assert_eq!(after.data[1].model, "deepseek-v4-1-flash-1017");
    assert_eq!(after.data[1].provider_id, "relay");
    assert_eq!(after.data[1].created_at, before.data[1].created_at);
    assert_eq!(total_cost_for_vibe(&db), cost);
    assert_eq!(
        db.get_session_usage_summary("vibe", sid)?.real_total_tokens,
        11_600
    );
    let unchanged = sync_vibe_root(&db, tmp.path(), &cfg)?;
    assert_eq!(take_test_notify_count(), 0);
    assert_eq!(unchanged.files_scanned, 0);
    Ok(())
}

#[test]
fn vibe_uncompacted_session_imports_calls_pricing_and_latency_end_to_end() -> Result<(), AppError> {
    let db = Database::memory()?;
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let sid = "11111111-1111-1111-1111-111111111111";
    let sdir = root.join(sid);
    let t0 = 1_796_800_000_000_i64;

    write_generation_projection(
        &sdir,
        "0000000000000010",
        t0 + 6_000,
        Some("deepseek-v4-1-flash-1017"),
        Some("mistral"),
        true,
    );
    write_listing_summary(
        &sdir,
        sid,
        None,
        Some(sid),
        t0,
        t0 + 6_000,
        Some("deepseek-v4-1-flash-1017"),
        None,
        (30_000, 1_500, 20_000),
    );
    append_jsonl(
        &sdir.join("journal").join("0000000000000001.jsonl"),
        &[
            core_input_ts(t0, json!({ "type": "user_message" })),
            projection_completion(Some("deepseek-v4-1-flash-1017"), Some("mistral")),
            completion_intent("call-1"),
            completion_succeeded("call-1", t0 + 2_500, 10_000, 500, 6_000, 0),
            completion_intent("call-2"),
            completion_succeeded("call-2", t0 + 6_000, 20_000, 1_000, 14_000, 0),
        ],
    );

    let cfg = UsageConfigSnapshot::default();
    let first = sync_vibe_root(&db, root, &cfg)?;
    assert_eq!(first.imported, 2);
    assert_eq!(first.skipped, 0);
    assert!(first.errors.is_empty());

    // Second sync with unchanged files skips everything.
    let second = sync_vibe_root(&db, root, &cfg)?;
    assert_eq!(second.imported, 0);
    assert_eq!(second.files_scanned, 0);

    // Check usage_stats integration (summary, provider stats, model stats, request logs, session summary).
    let summary = db.get_usage_summary(None, None, Some("vibe"), None, None)?;
    assert_eq!(summary.total_requests, 2);
    assert_eq!(summary.total_input_tokens, 10_000);
    assert_eq!(summary.total_output_tokens, 1_500);
    assert_eq!(summary.total_cache_read_tokens, 20_000);
    assert_eq!(summary.real_total_tokens, 31_500);
    assert!(total_cost_for_vibe(&db) > Decimal::ZERO);

    let providers = db.get_provider_stats(None, None, Some("vibe"), None, None)?;
    assert_eq!(providers.len(), 1);
    assert_eq!(providers[0].provider_id, "mistral");
    assert_eq!(providers[0].request_count, 2);

    let models = db.get_model_stats(None, None, Some("vibe"), None, None)?;
    assert_eq!(models.len(), 1);
    assert_eq!(models[0].model, "deepseek-v4-1-flash-1017");
    assert_eq!(models[0].request_count, 2);
    assert_eq!(models[0].total_tokens, 31_500);

    let logs = db.get_request_logs(&vibe_log_filters(), 0, 20)?;
    assert_eq!(logs.total, 2);
    assert_eq!(logs.data[0].latency_ms, 3_500);
    assert_eq!(logs.data[1].latency_ms, 2_500);

    let sess_summary = db.get_session_usage_summary("vibe", sid)?;
    assert_eq!(sess_summary.total_requests, 2);
    assert_eq!(sess_summary.real_total_tokens, 31_500);
    Ok(())
}

#[test]
fn vibe_incremental_append_and_model_switch_attribute_each_call() -> Result<(), AppError> {
    let db = Database::memory()?;
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let sid = "22222222-2222-2222-2222-222222222222";
    let sdir = root.join(sid);
    let journal = sdir.join("journal").join("0000000000000001.jsonl");
    let t0 = 1_796_800_100_000_i64;

    write_listing_summary(
        &sdir,
        sid,
        None,
        None,
        t0,
        t0 + 2_000,
        Some("deepseek-v4-1-flash-1017"),
        None,
        (1_000, 100, 500),
    );
    append_jsonl(
        &journal,
        &[
            core_input_ts(t0, json!({ "type": "user_message" })),
            projection_completion(Some("deepseek-v4-1-flash-1017"), Some("mistral")),
            completion_intent("c1"),
            completion_succeeded("c1", t0 + 2_000, 1_000, 100, 500, 0),
        ],
    );

    let cfg = UsageConfigSnapshot::default();
    assert_eq!(sync_vibe_root(&db, root, &cfg)?.imported, 1);

    // Switch model + custom provider mid-session and append a new call.
    append_jsonl(
        &journal,
        &[
            projection_completion(Some("zai-glm-5-3"), Some("relay-card")),
            completion_intent("c2"),
            completion_succeeded("c2", t0 + 5_000, 2_000, 300, 1_000, 0),
        ],
    );
    write_listing_summary(
        &sdir,
        sid,
        None,
        None,
        t0,
        t0 + 5_000,
        Some("glm-alias"),
        None,
        (3_000, 400, 1_500),
    );

    let second = sync_vibe_root(&db, root, &cfg)?;
    assert_eq!(second.imported, 1);
    assert_eq!(second.skipped, 0);

    let models = db.get_model_stats(None, None, Some("vibe"), None, None)?;
    assert_eq!(models.len(), 2);
    let providers = db.get_provider_stats(None, None, Some("vibe"), None, None)?;
    assert_eq!(providers.len(), 2);
    assert!(providers.iter().any(|p| p.provider_id == "mistral"));
    assert!(providers.iter().any(|p| p.provider_id == "relay-card"));
    Ok(())
}

#[test]
fn vibe_records_completion_failures_for_success_rate_and_errors() -> Result<(), AppError> {
    let db = Database::memory()?;
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let sid = "33333333-3333-3333-3333-333333333333";
    let sdir = root.join(sid);
    let t0 = 1_796_800_200_000_i64;

    write_listing_summary(
        &sdir,
        sid,
        None,
        None,
        t0,
        t0 + 5_000,
        Some("mistral-medium-latest"),
        None,
        (1_000, 200, 0),
    );
    append_jsonl(
        &sdir.join("journal").join("0000000000000001.jsonl"),
        &[
            core_input_ts(t0, json!({ "type": "user_message" })),
            projection_completion(Some("mistral-medium-latest"), Some("mistral")),
            completion_intent("ok-1"),
            completion_succeeded("ok-1", t0 + 1_500, 1_000, 200, 0, 0),
            completion_intent("cancel-1"),
            completion_failed("cancel-1", "effect_recovery_failed", "Action cancelled"),
            core_input_ts(t0 + 3_000, json!({ "type": "interrupt" })),
            completion_intent("err-1"),
            completion_failed("err-1", "rate_limit", "429 upstream overloaded"),
            core_input_ts(t0 + 4_500, json!({ "type": "error_settled" })),
        ],
    );

    let res = sync_vibe_root(&db, root, &UsageConfigSnapshot::default())?;
    assert_eq!(res.imported, 3);

    let summary = db.get_usage_summary(None, None, Some("vibe"), None, None)?;
    assert_eq!(summary.total_requests, 3);
    assert!((summary.success_rate - (100.0 / 3.0)).abs() < 0.1);

    let logs = db.get_request_logs(&vibe_log_filters(), 0, 20)?;
    assert_eq!(logs.data[0].status_code, 500);
    assert_eq!(
        logs.data[0].error_message.as_deref(),
        Some("rate_limit: 429 upstream overloaded")
    );
    assert_eq!(logs.data[1].status_code, 499);
    assert_eq!(
        logs.data[1].error_message.as_deref(),
        Some("effect_recovery_failed: Action cancelled")
    );
    assert_eq!(logs.data[2].status_code, 200);
    Ok(())
}

#[test]
fn vibe_reconciles_compacted_prefix_and_prevents_double_count_on_rotation_and_prune(
) -> Result<(), AppError> {
    let db = Database::memory()?;
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let sid = "44444444-4444-4444-4444-444444444444";
    let sdir = root.join(sid);
    let t_old = 1_700_000_000_000_i64; // older than 30 days

    // Partial compaction: summary reports 10_000 input (7_000 cached), 500 output,
    // while retained journal holds only 4_000 input (3_000 cached), 200 output.
    write_generation_projection(
        &sdir,
        "0000000000000050",
        t_old + 5_000,
        Some("zai-glm-5-3"),
        Some("mistral"),
        false,
    );
    write_generation_projection(
        &sdir,
        "0000000000000100",
        t_old + 20_000,
        Some("zai-glm-5-3"),
        Some("mistral"),
        true,
    );
    write_listing_summary(
        &sdir,
        sid,
        None,
        None,
        t_old,
        t_old + 20_000,
        Some("zai-glm-5-3"),
        None,
        (10_000, 500, 7_000),
    );
    let j1 = sdir.join("journal").join("0000000000000100.jsonl");
    append_jsonl(
        &j1,
        &[
            core_input_ts(t_old + 10_000, json!({ "type": "user_message" })),
            projection_completion(Some("zai-glm-5-3"), Some("mistral")),
            completion_intent("live-1"),
            completion_succeeded("live-1", t_old + 12_000, 4_000, 200, 3_000, 0),
        ],
    );

    let cfg = UsageConfigSnapshot::default();
    let first = sync_vibe_root(&db, root, &cfg)?;
    assert_eq!(first.imported, 2); // live-1 + compacted:0

    let summary = db.get_usage_summary(None, None, Some("vibe"), None, None)?;
    assert_eq!(summary.total_requests, 2);
    assert_eq!(summary.total_input_tokens, 3_000);
    assert_eq!(summary.total_cache_read_tokens, 7_000);
    assert_eq!(summary.total_output_tokens, 500);
    assert_eq!(summary.real_total_tokens, 10_500);
    assert!(total_cost_for_vibe(&db) > Decimal::ZERO);

    // Check gen0 timestamp was used for compacted:0.
    let logs = db.get_request_logs(&vibe_log_filters(), 0, 20)?;
    let compacted_row = logs
        .data
        .iter()
        .find(|r| r.request_id.ends_with(":compacted:0"))
        .unwrap();
    assert_eq!(compacted_row.created_at, (t_old + 5_000) / 1000);
    assert_eq!(compacted_row.latency_ms, 0);

    // Roll up & prune old rows, then simulate Vibe deleting j1 and keeping a new segment j2.
    assert!(db.rollup_and_prune(30)? >= 2);
    fs::remove_file(&j1).unwrap();
    let j2 = sdir.join("journal").join("0000000000000200.jsonl");
    let t_new = chrono::Utc::now().timestamp_millis();
    append_jsonl(
        &j2,
        &[
            core_input_ts(t_new - 2_000, json!({ "type": "user_message" })),
            projection_completion(Some("zai-glm-5-3"), Some("mistral")),
            completion_intent("live-2"),
            completion_succeeded("live-2", t_new, 2_000, 100, 1_500, 0),
        ],
    );
    write_listing_summary(
        &sdir,
        sid,
        None,
        None,
        t_old,
        t_new,
        Some("zai-glm-5-3"),
        None,
        (12_000, 600, 8_500),
    );

    // Only live-2 should be imported; old compacted + deleted live-1 must never re-import.
    let after_prune = sync_vibe_root(&db, root, &cfg)?;
    assert_eq!(after_prune.imported, 1);

    let grand = db.get_usage_summary(None, None, Some("vibe"), None, None)?;
    assert_eq!(grand.total_requests, 3);
    assert_eq!(grand.real_total_tokens, 12_600);
    Ok(())
}

#[test]
fn vibe_subagent_inherits_parent_model_and_provider_and_groups_by_root_session(
) -> Result<(), AppError> {
    let db = Database::memory()?;
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let parent_id = "55555555-5555-5555-5555-555555555555";
    let child_id = "child-abc12345";
    let t0 = 1_796_800_300_000_i64;

    // Parent has custom endpoint in completion_catalogue and active_model alias.
    let parent_dir = root.join(parent_id);
    write_listing_summary(
        &parent_dir,
        parent_id,
        None,
        Some(parent_id),
        t0,
        t0 + 2_000,
        Some("ds-alias"),
        Some(json!(
            "{\"endpoint\":\"https://relay.example/v1/models\",\"model\":\"deepseek-v4-1-flash-1017\"}"
        )),
        (1_000, 50, 0),
    );
    append_jsonl(
        &parent_dir.join("journal").join("0000000000000001.jsonl"),
        &[
            core_input_ts(t0, json!({ "type": "user_message" })),
            completion_intent("p-call"),
            completion_succeeded("p-call", t0 + 2_000, 1_000, 50, 0, 0),
        ],
    );

    // Subagent has null active_model and no completion in projection-state.json.
    let child_dir = root.join(child_id);
    write_generation_projection(&child_dir, "0000000000000001", t0 + 4_000, None, None, true);
    write_listing_summary(
        &child_dir,
        child_id,
        Some(parent_id),
        Some(parent_id),
        t0 + 2_500,
        t0 + 4_000,
        None,
        None,
        (2_000, 100, 1_000),
    );
    append_jsonl(
        &child_dir.join("journal").join("0000000000000001.jsonl"),
        &[
            core_input_ts(t0 + 2_500, json!({ "type": "user_message" })),
            completion_intent("c-call"),
            completion_succeeded("c-call", t0 + 4_000, 2_000, 100, 1_000, 0),
        ],
    );

    let mut cfg = UsageConfigSnapshot::default();
    cfg.provider_endpoints.insert(
        "https://relay.example/v1".to_string(),
        "my-relay".to_string(),
    );
    cfg.models.insert(
        "ds-alias".to_string(),
        ConfiguredModelInfo {
            name: Some("deepseek-v4-1-flash-1017".to_string()),
            provider: Some("my-relay".to_string()),
        },
    );

    let res = sync_vibe_root(&db, root, &cfg)?;
    assert_eq!(res.imported, 2);

    let sess = db.get_session_usage_summary("vibe", parent_id)?;
    assert_eq!(sess.total_requests, 2);
    assert_eq!(sess.real_total_tokens, 3_150);

    let providers = db.get_provider_stats(None, None, Some("vibe"), None, None)?;
    assert_eq!(providers.len(), 1);
    assert_eq!(providers[0].provider_id, "my-relay");

    let models = db.get_model_stats(None, None, Some("vibe"), None, None)?;
    assert_eq!(models.len(), 1);
    assert_eq!(models[0].model, "deepseek-v4-1-flash-1017");
    Ok(())
}

#[test]
fn vibe_defers_incomplete_trailing_line_and_falls_back_to_placeholder_provider(
) -> Result<(), AppError> {
    let db = Database::memory()?;
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let sid = "66666666-6666-6666-6666-666666666666";
    let sdir = root.join(sid);
    let journal = sdir.join("journal").join("0000000000000001.jsonl");
    let t0 = 1_796_800_400_000_i64;

    // No projection provider, no catalogue endpoint, no config match -> _vibe_session fallback.
    write_listing_summary(
        &sdir,
        sid,
        None,
        None,
        t0,
        t0 + 1_000,
        None,
        None,
        (500, 50, 0),
    );
    fs::create_dir_all(journal.parent().unwrap()).unwrap();
    let partial =
        serde_json::to_string(&completion_succeeded("inc-1", t0 + 1_000, 500, 50, 0, 0)).unwrap();
    // Missing trailing newline: must be deferred, including compacted reconciliation!
    fs::write(&journal, partial.as_bytes()).unwrap();

    let cfg = UsageConfigSnapshot::default();
    let first = sync_vibe_root(&db, root, &cfg)?;
    assert_eq!(first.imported, 0);

    // Finish the line with newline -> now imported cleanly without double-counting compacted row.
    let mut f = fs::OpenOptions::new().append(true).open(&journal).unwrap();
    writeln!(f).unwrap();
    let second = sync_vibe_root(&db, root, &cfg)?;
    assert_eq!(second.imported, 1);

    let providers = db.get_provider_stats(None, None, Some("vibe"), None, None)?;
    assert_eq!(providers.len(), 1);
    assert_eq!(providers[0].provider_id, "_vibe_session");
    assert_eq!(providers[0].provider_name, "Mistral Vibe (Session)");
    Ok(())
}

#[test]
#[serial]
fn vibe_sync_all_unlocked_imports_from_vibe_home() -> Result<(), AppError> {
    let home = crate::test_support::TempUserHome::new();
    let vibe_dir = home.path().join(".vibe");
    let sid = "77777777-7777-7777-7777-777777777777";
    let sdir = vibe_dir
        .join("logs")
        .join("session")
        .join("unified")
        .join(sid);
    let t0 = chrono::Utc::now().timestamp_millis();

    write_generation_projection(
        &sdir,
        "0000000000000001",
        t0,
        Some("mistral-small-latest"),
        Some("mistral"),
        true,
    );
    write_listing_summary(
        &sdir,
        sid,
        None,
        None,
        t0 - 1_000,
        t0,
        Some("mistral-small-latest"),
        None,
        (1_000, 100, 200),
    );
    append_jsonl(
        &sdir.join("journal").join("0000000000000001.jsonl"),
        &[
            core_input_ts(t0 - 1_000, json!({ "type": "user_message" })),
            completion_intent("a1"),
            completion_succeeded("a1", t0, 1_000, 100, 200, 0),
        ],
    );

    let db = Database::memory()?;
    let sync = sync_all_unlocked(&db);
    assert!(sync.errors.is_empty(), "{:?}", sync.errors);
    assert_eq!(sync.imported, 1);

    let summary = db.get_usage_summary(None, None, Some("vibe"), None, None)?;
    assert_eq!(summary.total_requests, 1);
    assert_eq!(summary.real_total_tokens, 1_100);

    let by_app = db.get_usage_summary_by_app(None, None, None, None)?;
    assert!(by_app
        .iter()
        .any(|row| row.app_type == "vibe" && row.summary.total_requests == 1));
    Ok(())
}

#[test]
fn vibe_intent_containing_core_input_text_in_payload_keeps_latency() -> Result<(), AppError> {
    let db = Database::memory()?;
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let sid = "88888888-8888-8888-8888-888888888888";
    let sdir = root.join(sid);
    let t0 = 1_796_800_500_000_i64;

    write_listing_summary(
        &sdir,
        sid,
        None,
        None,
        t0,
        t0 + 3_000,
        Some("mistral-medium-latest"),
        None,
        (1_000, 100, 0),
    );
    append_jsonl(
        &sdir.join("journal").join("0000000000000001.jsonl"),
        &[
            core_input_ts(t0, json!({ "type": "user_message" })),
            json!({
                "type": "action_intent",
                "payload": {
                    "action_id": "call-quoted",
                    "kind": "completion",
                    "request": {
                        "note": "literal \"type\":\"core_input\" inside prompt"
                    }
                }
            }),
            completion_succeeded("call-quoted", t0 + 3_000, 1_000, 100, 0, 0),
        ],
    );

    let res = sync_vibe_root(&db, root, &UsageConfigSnapshot::default())?;
    assert_eq!(res.imported, 1);
    let logs = db.get_request_logs(&vibe_log_filters(), 0, 20)?;
    assert_eq!(logs.data[0].latency_ms, 3_000);
    Ok(())
}

#[test]
fn vibe_incomplete_tail_after_complete_call_persists_ledger_without_compacted_double_count(
) -> Result<(), AppError> {
    let db = Database::memory()?;
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let sid = "99999999-9999-9999-9999-999999999999";
    let sdir = root.join(sid);
    let journal = sdir.join("journal").join("0000000000000001.jsonl");
    let t0 = 1_796_800_600_000_i64;

    // Summary already reflects both call-1 (1000+50) and call-2 (500+25) = (1500, 75),
    // while journal only finished writing call-1 and call-2 lacks its trailing newline.
    write_listing_summary(
        &sdir,
        sid,
        None,
        None,
        t0,
        t0 + 4_000,
        Some("deepseek-v4-1-flash-1017"),
        None,
        (1_500, 75, 0),
    );
    append_jsonl(
        &journal,
        &[
            core_input_ts(t0, json!({ "type": "user_message" })),
            projection_completion(Some("deepseek-v4-1-flash-1017"), Some("mistral")),
            completion_intent("call-1"),
            completion_succeeded("call-1", t0 + 2_000, 1_000, 50, 0, 0),
            completion_intent("call-2"),
        ],
    );
    let partial =
        serde_json::to_string(&completion_succeeded("call-2", t0 + 4_000, 500, 25, 0, 0)).unwrap();
    let mut f = fs::OpenOptions::new().append(true).open(&journal).unwrap();
    f.write_all(partial.as_bytes()).unwrap();
    drop(f);

    let cfg = UsageConfigSnapshot::default();
    let first = sync_vibe_root(&db, root, &cfg)?;
    assert_eq!(first.imported, 1); // Only call-1; Phase B deferred.

    // Now finish the trailing newline of call-2 and sync again.
    let mut f = fs::OpenOptions::new().append(true).open(&journal).unwrap();
    writeln!(f).unwrap();
    drop(f);

    let second = sync_vibe_root(&db, root, &cfg)?;
    assert_eq!(second.imported, 1); // Only call-2; ZERO :compacted: row created.

    let summary = db.get_usage_summary(None, None, Some("vibe"), None, None)?;
    assert_eq!(summary.total_requests, 2);
    assert_eq!(summary.real_total_tokens, 1_575);

    let logs = db.get_request_logs(&vibe_log_filters(), 0, 20)?;
    assert!(!logs
        .data
        .iter()
        .any(|r| r.request_id.contains(":compacted:")));
    Ok(())
}

#[test]
fn vibe_prefers_catalogue_and_meta_over_stale_initial_projection_model() -> Result<(), AppError> {
    let db = Database::memory()?;
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let sid = "aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa";
    let sdir = root.join(sid);
    let journal = sdir.join("journal").join("0000000000000001.jsonl");
    let t0 = 1_796_800_700_000_i64;

    // Reproduce Vibe's stale-projection quirk: completion_catalogue and meta.json hold the real
    // model ("zai-glm-5-3"), while projection-state.json and the initial projection_delta still
    // hold the config.toml default ("deepseek-v4-1-flash-1017").
    write_json(
        &sdir.join("meta.json"),
        &json!({
            "config": {
                "model_name": "zai-glm-5-3"
            }
        }),
    );
    write_generation_projection(
        &sdir,
        "0000000000000001",
        t0 + 4_000,
        Some("deepseek-v4-1-flash-1017"),
        Some("mistral"),
        true,
    );
    write_listing_summary(
        &sdir,
        sid,
        None,
        None,
        t0,
        t0 + 4_000,
        None,
        Some(json!(
            "{\"endpoint\":\"https://api.mistral.ai/v1\",\"model\":\"zai-glm-5-3\"}"
        )),
        (3_000, 300, 1_000),
    );
    append_jsonl(
        &journal,
        &[
            core_input_ts(t0, json!({ "type": "user_message" })),
            projection_completion(Some("deepseek-v4-1-flash-1017"), Some("mistral")),
            completion_intent("call-1"),
            completion_succeeded("call-1", t0 + 2_000, 1_000, 100, 0, 0),
            // A subsequent projection_delta that diverges from the stale initial baseline must switch.
            projection_completion(Some("mistral-medium-latest"), Some("mistral")),
            completion_intent("call-2"),
            completion_succeeded("call-2", t0 + 4_000, 2_000, 200, 1_000, 0),
        ],
    );

    let cfg = UsageConfigSnapshot::default();
    let res = sync_vibe_root(&db, root, &cfg)?;
    assert_eq!(res.imported, 2);

    let models = db.get_model_stats(None, None, Some("vibe"), None, None)?;
    assert_eq!(models.len(), 2);
    assert!(!models.iter().any(|m| m.model == "deepseek-v4-1-flash-1017"));

    let zai = models.iter().find(|m| m.model == "zai-glm-5-3").unwrap();
    assert_eq!(zai.request_count, 1);
    assert_eq!(zai.total_tokens, 1_100);

    let med = models
        .iter()
        .find(|m| m.model == "mistral-medium-latest")
        .unwrap();
    assert_eq!(med.request_count, 1);
    assert_eq!(med.total_tokens, 2_200);
    Ok(())
}

fn snapshot(dir: &Path, sid: &str, model: &str, t: i64, calls: u64) {
    write_listing_summary(
        dir,
        sid,
        None,
        None,
        t,
        t + 5_000,
        Some(model),
        Some(json!({"model": model})),
        (calls * 1_000, calls * 100, calls * 500),
    );
}

#[test]
fn vibe_same_session_in_two_roots_has_one_balance() -> Result<(), AppError> {
    let db = Database::memory()?;
    let tmp = tempfile::tempdir().unwrap();
    let cfg = UsageConfigSnapshot::default();
    let sid = "copy_with_underscore";
    let t = 1_796_800_000_000;
    for root in [tmp.path().join("original"), tmp.path().join("copy")] {
        let dir = root.join(sid);
        snapshot(&dir, sid, "zai-glm-5-3", t, 1);
        append_jsonl(
            &dir.join("journal/01.jsonl"),
            &[completion_succeeded("c1", t, 1000, 100, 500, 0)],
        );
        assert!(sync_vibe_root(&db, &root, &cfg)?.errors.is_empty());
        let s = db.get_session_usage_summary("vibe", sid)?;
        assert_eq!((s.total_requests, s.real_total_tokens), (1, 1100));
    }
    Ok(())
}

#[test]
fn vibe_restoring_a_longer_copy_of_the_same_segment_replaces_the_estimate() -> Result<(), AppError>
{
    let db = Database::memory()?;
    let tmp = tempfile::tempdir().unwrap();
    let cfg = UsageConfigSnapshot::default();
    let dir = tmp.path().join("same-segment");
    let segment = dir.join("journal/01.jsonl");
    let t = 1_796_800_000_000;
    snapshot(&dir, "same-segment", "zai-glm-5-3", t, 2);
    let latest = completion_succeeded("last", t + 1000, 1000, 100, 500, 0);
    append_jsonl(&segment, std::slice::from_ref(&latest));
    assert_eq!(sync_vibe_root(&db, tmp.path(), &cfg)?.imported, 2);
    let older = completion_succeeded("past", t, 1000, 100, 500, 0);
    fs::write(&segment, format!("{older}\n{latest}\n")).unwrap();
    assert!(sync_vibe_root(&db, tmp.path(), &cfg)?.errors.is_empty());
    let rows = db.get_request_logs(&vibe_log_filters(), 0, 10)?;
    assert_eq!(rows.total, 2);
    assert!(rows.data.iter().any(|r| r.request_id.ends_with(":past")));
    assert!(rows
        .data
        .iter()
        .all(|r| !r.request_id.contains(":compacted:")));
    Ok(())
}

#[test]
fn vibe_restored_detail_replaces_part_then_all_of_a_compacted_balance() -> Result<(), AppError> {
    let db = Database::memory()?;
    let tmp = tempfile::tempdir().unwrap();
    let cfg = UsageConfigSnapshot::default();
    let sid = "backfill";
    let t = 1_796_800_000_000;
    let dir = tmp.path().join(sid);
    snapshot(&dir, sid, "zai-glm-5-3", t, 2);
    assert_eq!(sync_vibe_root(&db, tmp.path(), &cfg)?.imported, 1);
    let cost = total_cost_for_vibe(&db);
    for action in ["earlier", "later"] {
        append_jsonl(
            &dir.join("journal/01.jsonl"),
            &[completion_succeeded(action, t, 1000, 100, 500, 0)],
        );
        assert!(sync_vibe_root(&db, tmp.path(), &cfg)?.errors.is_empty());
        let s = db.get_session_usage_summary("vibe", sid)?;
        assert_eq!(
            (
                s.total_requests,
                s.real_total_tokens,
                s.total_cache_read_tokens
            ),
            (2, 2200, 1000)
        );
        assert_eq!(total_cost_for_vibe(&db), cost);
    }
    let rows = db.get_request_logs(&vibe_log_filters(), 0, 10)?;
    assert!(rows
        .data
        .iter()
        .all(|r| !r.request_id.contains(":compacted:")));
    Ok(())
}

#[test]
fn vibe_final_failure_is_counted_at_rest_and_completed_across_segments() -> Result<(), AppError> {
    let db = Database::memory()?;
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("failure");
    let t = 1_796_800_000_000;
    snapshot(&dir, "failure", "zai-glm-5-3", t, 0);
    append_jsonl(
        &dir.join("journal/01.jsonl"),
        &[
            core_input_ts(t, json!({"type":"user_message"})),
            completion_intent("cancel"),
            completion_failed("cancel", "cancelled", "cancelled"),
        ],
    );
    let cfg = UsageConfigSnapshot::default();
    assert_eq!(sync_vibe_root(&db, tmp.path(), &cfg)?.imported, 1);
    assert_eq!(sync_vibe_root(&db, tmp.path(), &cfg)?.imported, 0);
    let rows = db.get_request_logs(&vibe_log_filters(), 0, 10)?;
    assert_eq!(
        (
            rows.total,
            rows.data[0].status_code,
            rows.data[0].latency_ms
        ),
        (1, 499, 0)
    );
    append_jsonl(
        &dir.join("journal/02.jsonl"),
        &[core_input_ts(t + 1500, json!({"type":"interrupt"}))],
    );
    take_test_notify_count();
    let corrected = sync_vibe_root(&db, tmp.path(), &cfg)?;
    assert_eq!(corrected.imported, 0);
    assert_eq!(take_test_notify_count(), 1);
    assert_eq!(sync_vibe_root(&db, tmp.path(), &cfg)?.imported, 0);
    assert_eq!(take_test_notify_count(), 0);
    let rows = db.get_request_logs(&vibe_log_filters(), 0, 10)?;
    assert_eq!(
        (
            rows.total,
            rows.data[0].status_code,
            rows.data[0].latency_ms
        ),
        (1, 499, 1500)
    );
    Ok(())
}

#[test]
fn vibe_prices_large_session_counters_without_iterating_over_token_chunks() -> Result<(), AppError>
{
    let db = Database::memory()?;
    let conn = lock_conn!(db.conn);
    let model = "vibe-large";
    let rates = ModelPricing::from_strings("1", "2", "3", "4").unwrap();
    let mut pricing = PricingCache::from([(model.to_string(), Some(rates))]);
    let n = (1u64 << 46) + 17;
    let costs = calculate_vibe_costs(&conn, model, n, 5, 7, 11, &mut pricing);
    assert_eq!(
        Decimal::from_str(&costs[4]).unwrap(),
        Decimal::from(n + 5 * 2 + 7 * 3 + 11 * 4) / Decimal::from(1_000_000),
    );
    Ok(())
}

#[test]
fn vibe_usage_distinguishes_a_missing_catalogue_from_an_invalid_root() -> Result<(), AppError> {
    let db = Database::memory()?;
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("unified");
    let cfg = UsageConfigSnapshot::default();
    assert_eq!(sync_vibe_root(&db, &root, &cfg)?.files_scanned, 0);
    fs::write(&root, b"not a directory").unwrap();
    assert!(sync_vibe_root(&db, &root, &cfg).is_err());
    Ok(())
}

#[test]
fn vibe_cold_and_incremental_import_agree_after_model_and_provider_switch() -> Result<(), AppError>
{
    let incremental = Database::memory()?;
    let cold = Database::memory()?;
    let tmp = tempfile::tempdir().unwrap();
    let cfg = UsageConfigSnapshot::default();
    let sid = "two-models";
    let dir = tmp.path().join(sid);
    let t = 1_796_800_000_000;
    let journal = dir.join("journal/01.jsonl");
    snapshot(&dir, sid, "A", t, 1);
    write_generation_projection(&dir, "0000000000000001", t, Some("A"), Some("p1"), true);
    append_jsonl(
        &journal,
        &[
            projection_completion(Some("A"), Some("p1")),
            completion_succeeded("first", t, 1000, 100, 500, 0),
        ],
    );
    sync_vibe_root(&incremental, tmp.path(), &cfg)?;
    snapshot(&dir, sid, "B", t, 2);
    write_generation_projection(
        &dir,
        "0000000000000002",
        t + 2000,
        Some("B"),
        Some("p2"),
        true,
    );
    append_jsonl(
        &journal,
        &[
            projection_completion(Some("B"), Some("p2")),
            completion_succeeded("second", t + 2000, 1000, 100, 500, 0),
        ],
    );
    for db in [&incremental, &cold] {
        assert!(sync_vibe_root(db, tmp.path(), &cfg)?.errors.is_empty());
        let rows = db.get_request_logs(&vibe_log_filters(), 0, 10)?;
        let pairs: Vec<_> = rows
            .data
            .iter()
            .map(|r| (r.model.as_str(), r.provider_id.as_str()))
            .collect();
        assert_eq!(pairs, [("B", "p2"), ("A", "p1")]);
    }
    Ok(())
}

#[test]
fn vibe_backfill_after_daily_rollup_preserves_other_sessions_in_the_same_bucket(
) -> Result<(), AppError> {
    let db = Database::memory()?;
    let tmp = tempfile::tempdir().unwrap();
    let cfg = UsageConfigSnapshot::default();
    let t = 1_700_000_000_000;
    let dir = tmp.path().join("recover");
    let other = tmp.path().join("other");
    snapshot(&dir, "recover", "zai-glm-5-3", t, 2);
    snapshot(&other, "other", "zai-glm-5-3", t, 1);
    append_jsonl(
        &other.join("journal/01.jsonl"),
        &[completion_succeeded("unrelated", t, 1000, 100, 500, 0)],
    );
    assert!(sync_vibe_root(&db, tmp.path(), &cfg)?.errors.is_empty());
    let summary = || db.get_usage_summary(None, None, Some("vibe"), None, None);
    let original_cost = summary()?.total_cost;
    assert_eq!(db.rollup_and_prune(30)?, 2);
    for action in ["first", "second"] {
        append_jsonl(
            &dir.join("journal/01.jsonl"),
            &[completion_succeeded(action, t, 1000, 100, 500, 0)],
        );
        assert!(sync_vibe_root(&db, tmp.path(), &cfg)?.errors.is_empty());
        let s = summary()?;
        assert_eq!(
            (
                s.total_requests,
                s.real_total_tokens,
                s.total_cache_read_tokens
            ),
            (3, 3300, 1500)
        );
        assert_eq!(s.total_cost, original_cost);
        assert!(db.rollup_and_prune(30)? > 0);
        assert_eq!(summary()?.total_cost, original_cost);
    }
    let conn = db.conn.lock().unwrap();
    let (buckets,count,receipts):(i64,i64,i64)=conn.query_row(
        "SELECT COUNT(*),SUM(request_count),(SELECT COUNT(*) FROM session_log_sync WHERE file_path GLOB 'vibe:archived:*')
         FROM usage_daily_rollups WHERE app_type='vibe'",[],|row|Ok((row.get(0)?,row.get(1)?,row.get(2)?)))?;
    assert_eq!((buckets, count, receipts), (1, 3, 0));
    Ok(())
}

#[test]
fn vibe_upgrades_a_path_ledger_with_retained_estimates_then_accepts_an_older_copy(
) -> Result<(), AppError> {
    let db = Database::memory()?;
    let tmp = tempfile::tempdir().unwrap();
    let cfg = UsageConfigSnapshot::default();
    let sid = "legacy-live";
    let dir = tmp.path().join("new-profile").join(sid);
    let t = 1_796_800_000_000;
    snapshot(&dir, sid, "zai-glm-5-3", t, 2);
    assert_eq!(
        sync_vibe_root(&db, dir.parent().unwrap(), &cfg)?.imported,
        1
    );
    {
        let conn = db.conn.lock().unwrap();
        conn.execute(
            "DELETE FROM session_log_sync WHERE file_path GLOB 'vibe:session:v2:*'",
            [],
        )?;
        update_vibe_cursor(
            &conn,
            &format!("vibe:session:v1:C:\\former\\{sid}\\listing-summary.json"),
            0,
            1,
            None,
            r#"{"accounted_input":2000,"accounted_output":200,"accounted_cache_read":1000,"compacted_seq":1}"#,
        )?;
    }
    append_jsonl(
        &dir.join("journal/01.jsonl"),
        &[completion_succeeded("one", t, 1000, 100, 500, 0)],
    );
    assert!(sync_vibe_root(&db, dir.parent().unwrap(), &cfg)?
        .errors
        .is_empty());
    let older = tmp.path().join("older").join(sid);
    snapshot(&older, sid, "zai-glm-5-3", t, 1);
    assert!(sync_vibe_root(&db, older.parent().unwrap(), &cfg)?
        .errors
        .is_empty());
    let s = db.get_session_usage_summary("vibe", sid)?;
    assert_eq!((s.total_requests, s.real_total_tokens), (2, 2200));
    Ok(())
}

#[test]
fn vibe_explicit_switch_resolves_an_initial_snapshot_catalogue_disagreement() -> Result<(), AppError>
{
    let warm = Database::memory()?;
    let cold = Database::memory()?;
    let tmp = tempfile::tempdir().unwrap();
    let sid = "ambiguous-initial";
    let dir = tmp.path().join(sid);
    let t = 1_796_800_000_000;
    let cfg = UsageConfigSnapshot::default();
    snapshot(&dir, sid, "B", t, 1);
    write_generation_projection(&dir, "0000000000000001", t, Some("A"), Some("p"), true);
    append_jsonl(
        &dir.join("journal/01.jsonl"),
        &[
            projection_completion(Some("A"), Some("p")),
            completion_succeeded("one", t, 1000, 100, 500, 0),
        ],
    );
    assert!(sync_vibe_root(&warm, tmp.path(), &cfg)?.errors.is_empty());
    snapshot(&dir, sid, "B", t, 2);
    append_jsonl(
        &dir.join("journal/02.jsonl"),
        &[
            projection_completion(Some("B"), Some("p")),
            completion_succeeded("two", t + 1000, 1000, 100, 500, 0),
        ],
    );
    for db in [&warm, &cold] {
        assert!(sync_vibe_root(db, tmp.path(), &cfg)?.errors.is_empty());
        let rows = db.get_request_logs(&vibe_log_filters(), 0, 10)?;
        assert_eq!(
            rows.data
                .iter()
                .map(|r| r.model.as_str())
                .collect::<Vec<_>>(),
            ["B", "A"]
        );
        assert_eq!(sync_vibe_root(db, tmp.path(), &cfg)?.files_scanned, 0);
    }
    Ok(())
}

#[test]
fn vibe_upgrade_preserves_unitemized_legacy_archive_when_old_details_reappear(
) -> Result<(), AppError> {
    let db = Database::memory()?;
    let tmp = tempfile::tempdir().unwrap();
    let cfg = UsageConfigSnapshot::default();
    let sid = "legacy-pruned";
    let dir = tmp.path().join(sid);
    let t = 1_700_000_000_000;
    snapshot(&dir, sid, "zai-glm-5-3", t, 1);
    sync_vibe_root(&db, tmp.path(), &cfg)?;
    assert_eq!(db.rollup_and_prune(30)?, 1);
    {
        // The previous build kept the aggregate and tombstone but no receipt
        // identifying this particular estimate within the shared daily bucket.
        let conn = db.conn.lock().unwrap();
        conn.execute(
            "DELETE FROM session_log_sync WHERE file_path GLOB 'vibe:*'",
            [],
        )?;
        update_vibe_cursor(
            &conn,
            &format!("vibe:session:v1:/old/{sid}/listing-summary.json"),
            1,
            1,
            None,
            r#"{"accounted_input":1000,"accounted_output":100,"accounted_cache_read":500,"compacted_seq":1}"#,
        )?;
    }
    let journal = dir.join("journal/01.jsonl");
    append_jsonl(
        &journal,
        &[completion_succeeded("old", t, 1000, 100, 500, 0)],
    );
    let recovered = sync_vibe_root(&db, tmp.path(), &cfg)?;
    assert_eq!((recovered.errors.len(), recovered.imported), (1, 0));
    let future = chrono::Utc::now().timestamp_millis() + 10_000;
    append_jsonl(
        &journal,
        &[completion_succeeded("new", future, 1000, 100, 500, 0)],
    );
    snapshot(&dir, sid, "zai-glm-5-3", future, 2);
    assert!(sync_vibe_root(&db, tmp.path(), &cfg)?.errors.is_empty());
    let s = db.get_usage_summary(None, None, Some("vibe"), None, None)?;
    assert_eq!((s.total_requests, s.real_total_tokens), (2, 2200));
    Ok(())
}
