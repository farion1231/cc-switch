use super::*;
use chrono::{Local, TimeZone};
use rusqlite::params;
use std::io::{Cursor, Read};
use zip::ZipArchive;

fn local_ts(year: i32, month: u32, day: u32, hour: u32, minute: u32, second: u32) -> i64 {
    match Local.with_ymd_and_hms(year, month, day, hour, minute, second) {
        chrono::LocalResult::Single(dt) => dt.timestamp(),
        chrono::LocalResult::Ambiguous(earliest, _) => earliest.timestamp(),
        chrono::LocalResult::None => panic!("valid local datetime"),
    }
}

#[derive(Clone)]
struct LogFixture<'a> {
    request_id: &'a str,
    app_type: &'a str,
    provider_id: &'a str,
    model: &'a str,
    request_model: Option<&'a str>,
    pricing_model: Option<&'a str>,
    pricing_tier: Option<&'a str>,
    reasoning_effort: Option<&'a str>,
    input_tokens: i64,
    output_tokens: i64,
    cache_read_tokens: i64,
    cache_creation_tokens: i64,
    input_token_semantics: i64,
    input_cost_usd: &'a str,
    output_cost_usd: &'a str,
    cache_read_cost_usd: &'a str,
    cache_creation_cost_usd: &'a str,
    total_cost_usd: &'a str,
    latency_ms: i64,
    first_token_ms: Option<i64>,
    duration_ms: Option<i64>,
    status_code: i64,
    error_message: Option<&'a str>,
    is_streaming: bool,
    cost_multiplier: &'a str,
    created_at: i64,
    data_source: &'a str,
}

impl Default for LogFixture<'_> {
    fn default() -> Self {
        Self {
            request_id: "req-1",
            app_type: "claude",
            provider_id: "prov-a",
            model: "claude-sonnet-4-5",
            request_model: None,
            pricing_model: None,
            pricing_tier: None,
            reasoning_effort: None,
            input_tokens: 0,
            output_tokens: 0,
            cache_read_tokens: 0,
            cache_creation_tokens: 0,
            input_token_semantics: 0,
            input_cost_usd: "0",
            output_cost_usd: "0",
            cache_read_cost_usd: "0",
            cache_creation_cost_usd: "0",
            total_cost_usd: "0",
            latency_ms: 1_000,
            first_token_ms: None,
            duration_ms: None,
            status_code: 200,
            error_message: None,
            is_streaming: false,
            cost_multiplier: "1.0",
            created_at: 0,
            data_source: "proxy",
        }
    }
}

fn insert_log(db: &Database, log: &LogFixture<'_>) {
    let conn = db.conn.lock().expect("lock test database");
    conn.execute(
        "INSERT INTO proxy_request_logs (
            request_id, provider_id, app_type, model, request_model, pricing_model,
            reasoning_effort, input_tokens, output_tokens, cache_read_tokens,
            cache_creation_tokens, input_token_semantics, input_cost_usd, output_cost_usd,
            cache_read_cost_usd, cache_creation_cost_usd, total_cost_usd, latency_ms,
            first_token_ms, duration_ms, status_code, error_message, is_streaming,
            cost_multiplier, created_at, data_source, pricing_tier
        ) VALUES (
            ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13,
            ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21, ?22, ?23, ?24, ?25, ?26, ?27
        )",
        params![
            log.request_id,
            log.provider_id,
            log.app_type,
            log.model,
            log.request_model,
            log.pricing_model,
            log.reasoning_effort,
            log.input_tokens,
            log.output_tokens,
            log.cache_read_tokens,
            log.cache_creation_tokens,
            log.input_token_semantics,
            log.input_cost_usd,
            log.output_cost_usd,
            log.cache_read_cost_usd,
            log.cache_creation_cost_usd,
            log.total_cost_usd,
            log.latency_ms,
            log.first_token_ms,
            log.duration_ms,
            log.status_code,
            log.error_message,
            log.is_streaming,
            log.cost_multiplier,
            log.created_at,
            log.data_source,
            log.pricing_tier
        ],
    )
    .expect("insert usage log");
}

fn parse_csv_line(line: &str) -> Vec<String> {
    let mut fields = Vec::new();
    let mut current = String::new();
    let mut chars = line.chars().peekable();
    let mut in_quotes = false;
    while let Some(ch) = chars.next() {
        if in_quotes {
            if ch == '"' {
                if chars.peek() == Some(&'"') {
                    chars.next();
                    current.push('"');
                } else {
                    in_quotes = false;
                }
            } else {
                current.push(ch);
            }
            continue;
        }
        match ch {
            '"' => in_quotes = true,
            ',' => {
                fields.push(std::mem::take(&mut current));
            }
            other => current.push(other),
        }
    }
    fields.push(current);
    fields
}

fn csv_rows(bytes: &[u8]) -> (Vec<String>, Vec<Vec<String>>) {
    let text = std::str::from_utf8(&bytes[3..]).expect("UTF-8 after BOM");
    let mut lines = text.split("\r\n");
    let headers = parse_csv_line(lines.next().expect("header row"));
    let rows: Vec<Vec<String>> = lines
        .filter(|line| !line.is_empty())
        .map(parse_csv_line)
        .collect();
    (headers, rows)
}

fn row_value<'a>(headers: &[String], row: &'a [String], column: &str) -> &'a str {
    let index = headers
        .iter()
        .position(|header| header == column)
        .unwrap_or_else(|| panic!("missing column {column}"));
    &row[index]
}

fn claude_ok_fixture() -> LogFixture<'static> {
    LogFixture {
        request_id: "claude-ok",
        app_type: "claude",
        provider_id: "prov-a",
        model: "=SUM(A1:A2)",
        request_model: Some("req, \"quoted\""),
        pricing_model: Some("priced-model"),
        pricing_tier: Some("fast"),
        reasoning_effort: Some("high"),
        input_tokens: 100,
        output_tokens: 150,
        cache_read_tokens: 60,
        cache_creation_tokens: 20,
        input_token_semantics: INPUT_TOKEN_SEMANTICS_FRESH,
        input_cost_usd: "0.001",
        output_cost_usd: "0.006",
        cache_read_cost_usd: "0.00012",
        cache_creation_cost_usd: "0.00075",
        total_cost_usd: "0.00787",
        latency_ms: 2_000,
        first_token_ms: Some(500),
        duration_ms: Some(1_900),
        status_code: 200,
        error_message: None,
        is_streaming: true,
        cost_multiplier: "1.5",
        created_at: local_ts(2026, 12, 1, 10, 0, 0),
        data_source: "proxy",
    }
}

fn claude_fail_fixture() -> LogFixture<'static> {
    LogFixture {
        request_id: "claude-fail",
        app_type: "claude",
        provider_id: "prov-a",
        model: "claude-opus-4-5",
        input_cost_usd: "0",
        output_cost_usd: "0",
        cache_read_cost_usd: "0",
        cache_creation_cost_usd: "0",
        total_cost_usd: "0",
        latency_ms: 800,
        status_code: 500,
        error_message: Some(
            "upstream failed Authorization: Bearer sk-supersecret123 api_key=topsecret at https://api.example.com/v1",
        ),
        created_at: local_ts(2026, 12, 1, 11, 0, 0),
        ..LogFixture::default()
    }
}

#[test]
fn csv_export_has_bom_escapes_text_and_keeps_numeric_values() {
    let db = Database::memory().unwrap();
    insert_log(&db, &claude_ok_fixture());
    insert_log(&db, &claude_fail_fixture());
    insert_log(
        &db,
        &LogFixture {
            request_id: "codex-ok",
            app_type: "codex",
            provider_id: "prov-b",
            model: "gpt-5",
            input_tokens: 1_000,
            output_tokens: 200,
            cache_read_tokens: 600,
            cache_creation_tokens: 100,
            input_token_semantics: INPUT_TOKEN_SEMANTICS_TOTAL,
            total_cost_usd: "0.02",
            latency_ms: 3_000,
            created_at: local_ts(2026, 12, 1, 12, 0, 0),
            ..LogFixture::default()
        },
    );

    let filters = LogFilters {
        app_type: Some("claude".to_string()),
        ..LogFilters::default()
    };
    let mut bytes = Vec::new();
    let count = write_csv(&mut bytes, &db, &export_meta(&db, &filters)).unwrap();
    assert_eq!(count, 2);
    assert_eq!(db.get_request_logs(&filters, 0, 100).unwrap().total, 2);
    assert!(bytes.starts_with(&[0xEF, 0xBB, 0xBF]));
    assert!(bytes.ends_with(b"\r\n"));

    let (headers, rows) = csv_rows(&bytes);
    assert_eq!(rows.len(), 2);
    assert_eq!(headers[0], "Timestamp");
    assert!(headers.contains(&"Fresh Input Tokens".to_string()));
    assert!(headers.contains(&"Output Speed (tokens/s)".to_string()));
    assert!(headers.contains(&"Error Message".to_string()));

    let ok = rows
        .iter()
        .find(|row| row_value(&headers, row, "Request ID") == "claude-ok")
        .expect("ok row");
    assert_eq!(
        row_value(&headers, ok, "Timestamp"),
        format_local_timestamp(local_ts(2026, 12, 1, 10, 0, 0))
    );
    assert_eq!(row_value(&headers, ok, "Actual Model"), "'=SUM(A1:A2)");
    assert_eq!(
        row_value(&headers, ok, "Requested Model"),
        "req, \"quoted\""
    );
    assert_eq!(row_value(&headers, ok, "Pricing Model"), "priced-model");
    assert_eq!(row_value(&headers, ok, "Pricing Tier"), "fast");
    assert_eq!(row_value(&headers, ok, "Reasoning Effort"), "high");
    assert_eq!(row_value(&headers, ok, "Is Streaming"), "true");
    assert_eq!(row_value(&headers, ok, "Input Tokens"), "100");
    assert_eq!(row_value(&headers, ok, "Input Token Semantics"), "fresh");
    assert_eq!(row_value(&headers, ok, "Fresh Input Tokens"), "100");
    assert_eq!(row_value(&headers, ok, "Output Tokens"), "150");
    assert_eq!(row_value(&headers, ok, "Cache Read Tokens"), "60");
    assert_eq!(row_value(&headers, ok, "Cache Write Tokens"), "20");
    assert_eq!(row_value(&headers, ok, "Cache Hit Rate"), "0.333333");
    assert_eq!(row_value(&headers, ok, "Real Total Tokens"), "330");
    assert_eq!(row_value(&headers, ok, "Input Cost (USD)"), "0.001");
    assert_eq!(row_value(&headers, ok, "Total Cost (USD)"), "0.00787");
    assert_eq!(row_value(&headers, ok, "Latency (ms)"), "2000");
    assert_eq!(row_value(&headers, ok, "Request Duration (ms)"), "1900");
    assert_eq!(row_value(&headers, ok, "Time to First Token (ms)"), "500");
    assert_eq!(row_value(&headers, ok, "Output Speed (tokens/s)"), "100");
    assert_eq!(row_value(&headers, ok, "Performance Estimated"), "false");
    assert_eq!(row_value(&headers, ok, "HTTP Status Code"), "200");
    assert_eq!(row_value(&headers, ok, "Request Status"), "Success");
    assert_eq!(row_value(&headers, ok, "Error Message"), "");

    let failed = rows
        .iter()
        .find(|row| row_value(&headers, row, "Request ID") == "claude-fail")
        .expect("failed row");
    assert_eq!(row_value(&headers, failed, "Request Status"), "Failed");
    assert_eq!(row_value(&headers, failed, "HTTP Status Code"), "500");
    assert_eq!(row_value(&headers, failed, "Time to First Token (ms)"), "");
    assert_eq!(row_value(&headers, failed, "Output Speed (tokens/s)"), "");
    assert_eq!(row_value(&headers, failed, "Request Duration (ms)"), "");
    assert_eq!(row_value(&headers, failed, "Cache Hit Rate"), "");
    assert_eq!(
        row_value(&headers, failed, "Performance Estimated"),
        "false"
    );
    let error = row_value(&headers, failed, "Error Message");
    assert!(error.contains("[REDACTED]"));
    assert!(!error.contains("supersecret"));
    assert!(!error.contains("topsecret"));
}

#[test]
fn export_rows_match_paginated_request_log_filters_and_dedup() {
    let db = Database::memory().unwrap();
    let base = local_ts(2026, 12, 2, 9, 0, 0);
    insert_log(
        &db,
        &LogFixture {
            request_id: "proxy-1",
            app_type: "codex",
            provider_id: "prov-codex",
            model: "gpt-5",
            input_tokens: 500,
            output_tokens: 100,
            cache_read_tokens: 200,
            created_at: base,
            ..LogFixture::default()
        },
    );
    // 与会话行同一请求：应被跨源去重过滤掉，与请求日志列表一致。
    insert_log(
        &db,
        &LogFixture {
            request_id: "session-dup",
            app_type: "codex",
            provider_id: "_codex_session",
            model: "gpt-5",
            input_tokens: 500,
            output_tokens: 100,
            cache_read_tokens: 200,
            created_at: base + 60,
            data_source: "codex_session",
            ..LogFixture::default()
        },
    );
    insert_log(
        &db,
        &LogFixture {
            request_id: "proxy-2",
            app_type: "codex",
            provider_id: "prov-codex",
            model: "gpt-5",
            status_code: 429,
            created_at: base + 120,
            ..LogFixture::default()
        },
    );
    insert_log(
        &db,
        &LogFixture {
            request_id: "claude-1",
            app_type: "claude",
            provider_id: "prov-claude",
            model: "claude-sonnet-4-5",
            created_at: base + 180,
            ..LogFixture::default()
        },
    );

    let cases = [
        LogFilters::default(),
        LogFilters {
            app_type: Some("codex".to_string()),
            ..LogFilters::default()
        },
        LogFilters {
            app_type: Some("codex".to_string()),
            provider_name: Some("prov-codex".to_string()),
            ..LogFilters::default()
        },
        LogFilters {
            app_type: Some("codex".to_string()),
            status_code: Some(429),
            ..LogFilters::default()
        },
        LogFilters {
            start_date: Some(base + 100),
            end_date: Some(base + 200),
            ..LogFilters::default()
        },
    ];
    for filters in cases {
        let expected = db.get_request_logs(&filters, 0, 100).unwrap();
        let mut bytes = Vec::new();
        let count = write_csv(&mut bytes, &db, &export_meta(&db, &filters)).unwrap();
        assert_eq!(
            count, expected.total as u64,
            "export count must match list total for {filters:?}"
        );
        let (headers, rows) = csv_rows(&bytes);
        let exported_ids: Vec<&str> = rows
            .iter()
            .map(|row| row_value(&headers, row, "Request ID"))
            .collect();
        let listed_ids: Vec<&str> = expected
            .data
            .iter()
            .map(|log| log.request_id.as_str())
            .collect();
        assert_eq!(
            exported_ids, listed_ids,
            "export order/ids must match list for {filters:?}"
        );
    }
}

#[test]
fn csv_text_fields_neutralize_formulas_and_escape_quotes() {
    assert_eq!(csv_text_field("plain"), "plain");
    assert_eq!(csv_text_field("=1+1"), "'=1+1");
    assert_eq!(csv_text_field("=SUM(A1,A2)"), "\"'=SUM(A1,A2)\"");
    assert_eq!(csv_text_field("+cmd"), "'+cmd");
    assert_eq!(csv_text_field("-cmd"), "'-cmd");
    assert_eq!(csv_text_field("@cmd"), "'@cmd");
    assert_eq!(csv_text_field("\tcmd"), "'\tcmd");
    assert_eq!(csv_text_field("a,b"), "\"a,b\"");
    assert_eq!(csv_text_field("a\"b"), "\"a\"\"b\"");
    assert_eq!(csv_text_field("line1\nline2"), "\"line1\nline2\"");
    assert_eq!(csv_text_field("模型"), "模型");
}

#[test]
fn output_speed_matches_frontend_eligibility() {
    let base = || RequestLogDetail {
        request_id: "req".into(),
        provider_id: "prov".into(),
        provider_name: Some("Provider".into()),
        app_type: "claude".into(),
        model: "model".into(),
        request_model: None,
        reasoning_effort: None,
        pricing_tier: None,
        cost_multiplier: "1.0".into(),
        input_tokens: 0,
        output_tokens: 150,
        cache_read_tokens: 0,
        cache_creation_tokens: 0,
        input_token_semantics: INPUT_TOKEN_SEMANTICS_FRESH,
        fresh_input_tokens: 0,
        input_cost_usd: "0".into(),
        output_cost_usd: "0".into(),
        cache_read_cost_usd: "0".into(),
        cache_creation_cost_usd: "0".into(),
        total_cost_usd: "0".into(),
        is_streaming: true,
        latency_ms: 2_000,
        first_token_ms: Some(500),
        duration_ms: None,
        status_code: 200,
        error_message: None,
        created_at: 0,
        data_source: Some("proxy".into()),
        pricing_model: None,
    };

    let exact = base();
    let speed = output_speed(&exact).expect("exact speed");
    assert!((speed - 100.0).abs() < f64::EPSILON);

    let mut below_output_threshold = base();
    below_output_threshold.output_tokens = 99;
    assert_eq!(output_speed(&below_output_threshold), None);

    let mut short_generation = base();
    short_generation.first_token_ms = Some(1_950);
    assert_eq!(output_speed(&short_generation), None);

    let mut burst = base();
    burst.output_tokens = 10_000;
    burst.latency_ms = 500;
    burst.first_token_ms = Some(400);
    assert_eq!(output_speed(&burst), None);

    let mut failed = base();
    failed.status_code = 500;
    assert_eq!(output_speed(&failed), None);

    let mut missing_first_token = base();
    missing_first_token.first_token_ms = None;
    assert_eq!(output_speed(&missing_first_token), None);

    let mut session = base();
    session.data_source = Some("session_log".into());
    session.first_token_ms = Some(400);
    session.output_tokens = 300;
    session.latency_ms = 2_000;
    let estimated = output_speed(&session).expect("estimated speed");
    // 会话日志推得出首字时减掉首字，和页面一致：300 / (2.0 - 0.4)
    assert!((estimated - 187.5).abs() < f64::EPSILON);

    // 首字没核实过的来源、推不出首字、减完太短的，都用整段耗时
    let mut other_source = session.clone();
    other_source.data_source = Some("agy_session".into());
    assert_eq!(output_speed(&other_source), Some(150.0));
    let mut no_first_token = session.clone();
    no_first_token.first_token_ms = None;
    assert_eq!(output_speed(&no_first_token), Some(150.0));
    let mut too_short = session.clone();
    too_short.first_token_ms = Some(1_950);
    assert_eq!(output_speed(&too_short), Some(150.0));

    let mut session_small = session.clone();
    session_small.output_tokens = 199;
    assert_eq!(output_speed(&session_small), None);

    let mut session_short = session;
    session_short.latency_ms = 999;
    assert_eq!(output_speed(&session_short), None);
}

#[test]
fn request_log_cells_leave_unavailable_values_blank() {
    let log = RequestLogDetail {
        request_id: "req".into(),
        provider_id: "prov".into(),
        provider_name: None,
        app_type: "gemini".into(),
        model: "gemini-2.5-pro".into(),
        request_model: None,
        reasoning_effort: None,
        pricing_tier: None,
        cost_multiplier: "1.0".into(),
        input_tokens: 0,
        output_tokens: 0,
        cache_read_tokens: 0,
        cache_creation_tokens: 0,
        input_token_semantics: INPUT_TOKEN_SEMANTICS_FRESH,
        fresh_input_tokens: 0,
        input_cost_usd: "0".into(),
        output_cost_usd: "0".into(),
        cache_read_cost_usd: "0".into(),
        cache_creation_cost_usd: "0".into(),
        total_cost_usd: "0".into(),
        is_streaming: false,
        latency_ms: 0,
        first_token_ms: None,
        duration_ms: None,
        status_code: 500,
        error_message: None,
        created_at: local_ts(2026, 12, 3, 8, 30, 0),
        data_source: None,
        pricing_model: None,
    };
    let cells = request_log_cells(&log);
    let headers = REQUEST_LOG_HEADERS;
    let value = |column: &str| -> ExportCell {
        let index = headers.iter().position(|header| *header == column).unwrap();
        cells[index].clone()
    };
    assert_eq!(value("Provider Name"), ExportCell::Text("prov".into()));
    assert_eq!(value("Requested Model"), ExportCell::Empty);
    assert_eq!(value("Pricing Model"), ExportCell::Empty);
    assert_eq!(value("Pricing Tier"), ExportCell::Empty);
    assert_eq!(value("Latency (ms)"), ExportCell::Empty);
    assert_eq!(value("Time to First Token (ms)"), ExportCell::Empty);
    assert_eq!(value("Request Duration (ms)"), ExportCell::Empty);
    assert_eq!(value("Output Speed (tokens/s)"), ExportCell::Empty);
    assert_eq!(value("Cache Hit Rate"), ExportCell::Empty);
    assert_eq!(value("Error Message"), ExportCell::Empty);
    assert_eq!(value("Data Source"), ExportCell::Text("proxy".into()));
    assert_eq!(value("Request Status"), ExportCell::Text("Failed".into()));
    assert_eq!(value("HTTP Status Code"), ExportCell::Integer(500));
    // Gemini 不单报缓存写入：不能把「未上报」导出成 0。
    assert_eq!(value("Cache Write Tokens"), ExportCell::Empty);
}

#[test]
fn redacts_common_secret_forms_in_error_messages() {
    let redacted = redact_error_message(Some(
        "Bearer abc123456 failed; sk-live-abcdef123; api_key=secret; Authorization: Basic dXNlcjpwYXNz",
    ))
    .expect("redacted");
    assert!(!redacted.contains("abc123456"));
    assert!(!redacted.contains("sk-live-abcdef123"));
    assert!(!redacted.contains("secret"));
    assert!(!redacted.contains("dXNlcjpwYXNz"));
    assert!(redacted.contains("[REDACTED]"));
    assert_eq!(redact_error_message(Some("")), None);
    assert_eq!(redact_error_message(None), None);
}

#[test]
fn redacts_json_quoted_credentials_gemini_keys_and_embedded_urls() {
    let redacted = redact_error_message(Some(
        r#"{"api_key":"jsonsecret","client_secret":"clientsecret","token":"tok123","Authorization":"Basic dXNlcjpwYXNz"} api_key="quoted-secret" 'token': 'single-secret' https://user:pass@api.example.com/v1?key=AIzaSyDummyKey1234567890ABCDEFG tokenizer unaffected"#,
    ))
    .expect("redacted");
    for secret in [
        "jsonsecret",
        "clientsecret",
        "tok123",
        "dXNlcjpwYXNz",
        "quoted-secret",
        "single-secret",
        "user:pass",
        "AIzaSyDummyKey1234567890ABCDEFG",
    ] {
        assert!(
            !redacted.contains(secret),
            "leaked secret {secret}: {redacted}"
        );
    }
    assert!(redacted.contains("tokenizer unaffected"));
    assert!(redacted.contains("https://api.example.com/v1"));
    assert!(redacted.contains("[REDACTED]"));
}

#[test]
fn export_spec_normalizes_scope_and_default_file_name() {
    let now = Local
        .with_ymd_and_hms(2026, 12, 18, 12, 0, 0)
        .single()
        .unwrap();
    let start = local_ts(2026, 12, 1, 0, 0, 0);
    let end = local_ts(2026, 12, 7, 23, 59, 59);
    let spec = UsageExportSpec::new(
        "xlsx",
        "filtered",
        Some(LogFilters {
            app_type: Some("codex".into()),
            start_date: Some(start),
            end_date: Some(end),
            ..LogFilters::default()
        }),
    )
    .unwrap();
    assert_eq!(
        spec.default_file_name(now),
        "CC-Switch-Usage-20261201-20261207.xlsx"
    );

    let all = UsageExportSpec::new(
        "csv",
        "all",
        Some(LogFilters {
            app_type: Some("codex".into()),
            start_date: Some(0),
            end_date: Some(end),
            ..LogFilters::default()
        }),
    )
    .unwrap();
    assert_eq!(all.filters.app_type, None);
    assert_eq!(all.filters.start_date, None);
    assert_eq!(all.filters.end_date, None);
    assert_eq!(
        all.default_file_name(now),
        "CC-Switch-Request-Logs-All-20261218.csv"
    );

    let zero_start = UsageExportSpec::new(
        "xlsx",
        "filtered",
        Some(LogFilters {
            start_date: Some(0),
            ..LogFilters::default()
        }),
    )
    .unwrap();
    assert_eq!(zero_start.filters.start_date, None);
    assert_eq!(
        zero_start.default_file_name(now),
        "CC-Switch-Usage-All-20261218.xlsx"
    );

    assert!(UsageExportSpec::new("pdf", "filtered", None).is_err());
    assert!(UsageExportSpec::new("xlsx", "unknown", None).is_err());
}

fn read_zip_entries(bytes: Vec<u8>) -> std::collections::HashMap<String, String> {
    let mut archive = ZipArchive::new(Cursor::new(bytes)).expect("valid zip");
    let mut entries = std::collections::HashMap::new();
    for index in 0..archive.len() {
        let mut file = archive.by_index(index).unwrap();
        let mut content = String::new();
        file.read_to_string(&mut content).unwrap();
        entries.insert(file.name().to_string(), content);
    }
    entries
}

fn export_meta<'a>(db: &Database, filters: &'a LogFilters) -> ExportMeta<'a> {
    ExportMeta {
        exported_at: Local::now(),
        scope_all: false,
        filters,
        include_long_context: db.get_codex_long_context_pricing().unwrap(),
    }
}

fn write_xlsx_bytes(
    db: &Database,
    filters: &LogFilters,
) -> (u64, std::collections::HashMap<String, String>) {
    let meta = export_meta(db, filters);
    let mut cursor = Cursor::new(Vec::new());
    let log_count = db.count_request_logs_for_export(filters).unwrap();
    let count = write_xlsx(&mut cursor, db, &meta, log_count).unwrap();
    (count, read_zip_entries(cursor.into_inner()))
}

#[test]
fn codex_ultrafast_pricing_matches_dashboard_and_every_export_sheet() -> Result<(), AppError> {
    let day = local_ts(2025, 2, 10, 0, 0, 0);
    let filters = LogFilters {
        start_date: Some(day),
        end_date: Some(day + 86_399),
        ..LogFilters::default()
    };
    for (speed, multiplier, full, standard) in [
        ("ultrafast_x3", "3", "3.6", "1.8"),
        ("ultrafast_x6", "6", "7.2", "3.6"),
    ] {
        let db = Database::memory()?;
        let combined = format!("{speed},long_context");
        insert_log(
            &db,
            &LogFixture {
                app_type: "codex",
                model: "gpt-6.2-sol",
                pricing_tier: Some(&combined),
                cost_multiplier: multiplier,
                input_tokens: 300_000,
                input_cost_usd: "1.2",
                total_cost_usd: full,
                created_at: day + 3600,
                ..LogFixture::default()
            },
        );
        for enabled in [false, true] {
            db.set_codex_long_context_pricing(enabled)?;
            let (tier, input, total) = if enabled {
                (combined.as_str(), "1.2", full)
            } else {
                (speed, "0.6", standard)
            };
            let log = &db.get_request_logs(&filters, 0, 10)?.data[0];
            assert_eq!(log.pricing_tier.as_deref(), Some(tier));
            assert_eq!(
                log.total_cost_usd.parse::<f64>().unwrap().to_string(),
                total
            );

            // Changing the setting after export starts must not mix prices across sheets.
            let meta = export_meta(&db, &filters);
            db.set_codex_long_context_pricing(!enabled)?;
            let mut csv = Vec::new();
            write_csv(&mut csv, &db, &meta)?;
            let (headers, rows) = csv_rows(&csv);
            for (column, value) in [
                ("Pricing Tier", tier),
                ("Input Cost (USD)", input),
                ("Total Cost (USD)", total),
            ] {
                assert_eq!(row_value(&headers, &rows[0], column), value);
            }
            let mut workbook = Cursor::new(Vec::new());
            write_xlsx(&mut workbook, &db, &meta, 1)?;
            let entries = read_zip_entries(workbook.into_inner());
            let logs = &entries["xl/worksheets/sheet2.xml"];
            assert!(logs.contains(&format!(">{tier}</t>")));
            assert!(logs.contains(&format!(r#"<c r="V2" s="3"><v>{input}</v>"#)));
            for (sheet, cell) in [(1, "B8"), (2, "Z2"), (3, "H2"), (4, "F2"), (5, "H2")] {
                let xml = &entries[&format!("xl/worksheets/sheet{sheet}.xml")];
                assert!(
                    xml.contains(&format!(r#"<c r="{cell}" s="3"><v>{total}</v>"#)),
                    "sheet {sheet}, {cell}"
                );
            }
        }
    }
    Ok(())
}

#[test]
fn xlsx_workbook_has_all_sheets_and_typed_cells() {
    let db = Database::memory().unwrap();
    insert_log(&db, &claude_ok_fixture());
    insert_log(&db, &claude_fail_fixture());
    let filters = LogFilters {
        app_type: Some("claude".to_string()),
        ..LogFilters::default()
    };
    let (count, entries) = write_xlsx_bytes(&db, &filters);
    assert_eq!(count, 2);

    for required in [
        "[Content_Types].xml",
        "_rels/.rels",
        "xl/workbook.xml",
        "xl/_rels/workbook.xml.rels",
        "xl/styles.xml",
        "xl/worksheets/sheet1.xml",
        "xl/worksheets/sheet2.xml",
        "xl/worksheets/sheet3.xml",
        "xl/worksheets/sheet4.xml",
        "xl/worksheets/sheet5.xml",
        "xl/worksheets/sheet6.xml",
    ] {
        assert!(
            entries.contains_key(required),
            "missing zip entry {required}"
        );
    }

    let workbook = &entries["xl/workbook.xml"];
    let sheet_names = [
        "Overview",
        "Request Logs",
        "Provider Statistics",
        "Model Statistics",
        "Daily Statistics",
        "Export Information",
    ];
    let mut last = 0;
    for name in sheet_names {
        let position = workbook
            .find(&format!("name=\"{name}\""))
            .unwrap_or_else(|| panic!("missing sheet {name}"));
        assert!(position >= last, "sheet {name} out of order");
        last = position;
    }
    assert!(entries["[Content_Types].xml"].contains("/xl/worksheets/sheet6.xml"));
    assert!(entries["xl/styles.xml"].contains("formatCode=\"0.000000\""));
    assert!(entries["xl/styles.xml"].contains("numFmtId=\"10\""));
    assert!(entries["xl/styles.xml"].contains("numFmtId=\"2\""));
    assert!(entries["xl/styles.xml"].contains("cellXfs count=\"8\""));

    let overview = &entries["xl/worksheets/sheet1.xml"];
    assert!(overview.contains("Total Requests"));
    assert!(overview.contains("<v>2</v>"));
    assert!(overview.contains("t=\"inlineStr\" s=\"1\""));
    assert!(overview.contains("state=\"frozen\""));
    assert!(overview.contains("<autoFilter ref="));

    let logs = &entries["xl/worksheets/sheet2.xml"];
    assert!(logs.contains("=SUM(A1:A2)"));
    assert!(logs.contains("t=\"inlineStr\""));
    assert!(logs.contains("<v>330</v>"));
    assert!(logs.contains("t=\"b\""));
    assert!(logs.contains("[REDACTED]"));
    assert!(!logs.contains("supersecret"));
    assert!(!logs.contains("<dimension"));
    assert!(logs.contains("<autoFilter ref=\"A1:AH3\"/>"));
    assert!(
        logs.contains("s=\"5\""),
        "multiplier/speed use 2-decimal style"
    );
    assert!(
        !logs.contains("<f>"),
        "cells must never be written as formulas"
    );
    assert!(logs.contains("Request Status"));

    let providers = &entries["xl/worksheets/sheet3.xml"];
    assert!(providers.contains("Provider Name"));
    assert!(providers.contains("prov-a"));

    let models = &entries["xl/worksheets/sheet4.xml"];
    assert!(models.contains("Model"));
    // 模型统计按有效计价模型分组：有 pricing_model 时用 pricing_model。
    assert!(models.contains("priced-model"));

    let daily = &entries["xl/worksheets/sheet5.xml"];
    assert!(daily.contains(">Date<"));

    let info = &entries["xl/worksheets/sheet6.xml"];
    assert!(info.contains("CC Switch"));
    assert!(info.contains(env!("CARGO_PKG_VERSION")));
    assert!(info.contains("Coverage Notes"));
    assert!(info.contains("Status Code Notes"));
    assert!(info.contains("Exported Request Records"));
    assert!(info.contains("Records matching the current filters"));
}

#[test]
fn xlsx_export_handles_empty_database() {
    let db = Database::memory().unwrap();
    let filters = LogFilters::default();
    let (count, entries) = write_xlsx_bytes(&db, &filters);
    assert_eq!(count, 0);
    assert!(entries.contains_key("xl/worksheets/sheet6.xml"));
    let logs = &entries["xl/worksheets/sheet2.xml"];
    assert!(logs.contains("Request ID"));
    assert!(logs.contains("<autoFilter ref=\"A1:AH1\"/>"));
    assert!(!logs.contains("<row r=\"2\">"));
    let daily = &entries["xl/worksheets/sheet5.xml"];
    assert!(daily.contains(">Date<"));
    assert!(!daily.contains("<row r=\"2\">"));
}

#[test]
fn xlsx_daily_statistics_uses_earliest_record_when_range_is_unbounded() {
    let db = Database::memory().unwrap();
    let ts = Local::now().timestamp() - 2 * 24 * 60 * 60;
    insert_log(
        &db,
        &LogFixture {
            request_id: "recent-1",
            created_at: ts,
            input_tokens: 10,
            output_tokens: 20,
            cache_read_tokens: 5,
            cache_creation_tokens: 1,
            total_cost_usd: "0.01",
            ..LogFixture::default()
        },
    );
    let filters = LogFilters::default();
    let (count, entries) = write_xlsx_bytes(&db, &filters);
    assert_eq!(count, 1);
    let daily = &entries["xl/worksheets/sheet5.xml"];
    let expected_day = local_datetime(ts).unwrap().date_naive();
    let expected_cell = format!(
        "<c r=\"A2\" s=\"7\"><v>{}</v></c>",
        excel_serial(expected_day.and_time(NaiveTime::MIN))
    );
    assert!(
        daily.contains(&expected_cell),
        "daily sheet should start at the earliest record, got: {daily}"
    );
}

#[test]
fn export_usage_data_writes_files_for_both_formats() {
    let db = Database::memory().unwrap();
    insert_log(&db, &claude_ok_fixture());
    let dir = tempfile::tempdir().unwrap();
    for (format, extension) in [("xlsx", "xlsx"), ("csv", "csv")] {
        let spec = UsageExportSpec::new(
            format,
            "filtered",
            Some(LogFilters {
                app_type: Some("claude".into()),
                ..LogFilters::default()
            }),
        )
        .unwrap();
        let path = dir.path().join(format!("usage-export.{extension}"));
        std::fs::write(&path, b"old archive content").unwrap();
        let result = export_usage_data(&db, &path, &spec).unwrap();
        assert_eq!(result.format, format);
        assert_eq!(result.record_count, 1);
        assert_eq!(result.file_path, path.to_string_lossy().into_owned());
        let bytes = std::fs::read(&path).unwrap();
        assert_ne!(bytes.as_slice(), b"old archive content".as_slice());
        if format == "xlsx" {
            assert!(bytes.starts_with(b"PK"), "xlsx must be a zip archive");
        } else {
            assert!(bytes.starts_with(&[0xEF, 0xBB, 0xBF]));
        }
    }
    // Atomic write leaves no temporary files behind.
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 2);
}

#[test]
fn export_failure_preserves_existing_destination_and_leaves_no_temp_files() {
    let db = Database::memory().unwrap();
    {
        let conn = db.conn.lock().expect("lock test database");
        conn.execute_batch("DROP TABLE proxy_request_logs").unwrap();
    }
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("usage.csv");
    std::fs::write(&path, b"keep me").unwrap();
    let spec = UsageExportSpec::new(
        "csv",
        "filtered",
        Some(LogFilters {
            app_type: Some("claude".into()),
            ..LogFilters::default()
        }),
    )
    .unwrap();
    let error = export_usage_data(&db, &path, &spec).unwrap_err();
    assert!(!error.to_string().is_empty());
    assert_eq!(
        std::fs::read(&path).unwrap().as_slice(),
        b"keep me".as_slice()
    );
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);

    assert!(ensure_xlsx_row_limit(MAX_XLSX_DATA_ROWS).is_ok());
    assert!(ensure_xlsx_row_limit(MAX_XLSX_DATA_ROWS + 1).is_err());
}

#[test]
fn all_history_export_fixes_cutoff_at_export_start() {
    let db = Database::memory().unwrap();
    insert_log(
        &db,
        &LogFixture {
            request_id: "future-row",
            created_at: Local::now().timestamp() + 3_600,
            ..LogFixture::default()
        },
    );
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("all.csv");
    let spec = UsageExportSpec::new("csv", "all", None).unwrap();
    let result = export_usage_data(&db, &path, &spec).unwrap();
    assert_eq!(result.record_count, 0);
    let bytes = std::fs::read(&path).unwrap();
    let text = std::str::from_utf8(&bytes[3..]).unwrap();
    assert!(!text.contains("future-row"));
    assert_eq!(text.matches("\r\n").count(), 1, "only the header row");
}

#[test]
fn export_visits_more_than_one_batch_in_stable_order() {
    let db = Database::memory().unwrap();
    let base = local_ts(2026, 12, 4, 0, 0, 0);
    for index in 0..1_250 {
        let request_id = format!("batch-{index:04}");
        insert_log(
            &db,
            &LogFixture {
                request_id: &request_id,
                created_at: base + index,
                ..LogFixture::default()
            },
        );
    }
    let mut bytes = Vec::new();
    let count = write_csv(&mut bytes, &db, &export_meta(&db, &LogFilters::default())).unwrap();
    assert_eq!(count, 1_250);
    let (headers, rows) = csv_rows(&bytes);
    assert_eq!(rows.len(), 1_250);
    assert_eq!(row_value(&headers, &rows[0], "Request ID"), "batch-1249");
    assert_eq!(
        row_value(&headers, &rows[1_249], "Request ID"),
        "batch-0000"
    );
    let mut ids: Vec<&str> = rows
        .iter()
        .map(|row| row_value(&headers, row, "Request ID"))
        .collect();
    ids.sort_unstable();
    ids.dedup();
    assert_eq!(ids.len(), 1_250);
}

#[test]
fn export_visitor_runs_without_holding_database_lock() {
    let db = Database::memory().unwrap();
    insert_log(&db, &claude_ok_fixture());
    insert_log(&db, &claude_fail_fixture());
    let filters = LogFilters {
        app_type: Some("claude".to_string()),
        ..LogFilters::default()
    };
    let mut visited = 0u64;
    let count = db
        .visit_request_logs_for_export(&filters, true, |_| {
            // Re-acquiring the global connection lock inside the visitor must
            // not deadlock.
            db.get_first_usage_date(None, None, None)?;
            visited += 1;
            Ok(())
        })
        .unwrap();
    assert_eq!(count, 2);
    assert_eq!(visited, 2);
}

#[test]
fn xlsx_writes_real_date_cells() {
    // Excel 自己的值：2026-12-01 是 46357，中午是 0.5
    let day = NaiveDate::from_ymd_opt(2026, 12, 1).unwrap();
    assert_eq!(excel_serial(day.and_time(NaiveTime::MIN)), 46_357.0);

    let db = Database::memory().unwrap();
    insert_log(
        &db,
        &LogFixture {
            created_at: local_ts(2026, 12, 1, 12, 0, 0),
            ..LogFixture::default()
        },
    );
    let (_, entries) = write_xlsx_bytes(&db, &LogFilters::default());
    assert!(entries["xl/worksheets/sheet2.xml"].contains("<c r=\"A2\" s=\"6\"><v>46357.5</v></c>"));
    assert!(entries["xl/styles.xml"].contains("formatCode=\"yyyy-mm-dd hh:mm:ss\""));
}

#[test]
fn daily_statistics_cover_a_single_day_already_pruned_into_rollups() {
    let db = Database::memory().unwrap();
    {
        let conn = db.conn.lock().expect("lock test database");
        conn.execute(
            "INSERT INTO usage_daily_rollups (
                date, app_type, provider_id, model, request_count, success_count,
                input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
                total_cost_usd, avg_latency_ms
            ) VALUES ('2026-09-17', 'claude', 'prov-a', 'm', 595, 595, 10, 20, 0, 0, '1.5', 0)",
            [],
        )
        .unwrap();
    }
    let filters = LogFilters {
        start_date: Some(local_ts(2026, 9, 17, 0, 0, 0)),
        end_date: Some(local_ts(2026, 9, 17, 23, 59, 59)),
        ..LogFilters::default()
    };
    let stats = collect_daily_stats(
        &db,
        &export_meta(&db, &filters),
        &UsageFilter::new(None, None, None),
    )
    .unwrap();
    assert_eq!(stats.len(), 1, "one calendar day, not hourly buckets");
    assert_eq!(stats[0].request_count, 595);
}
