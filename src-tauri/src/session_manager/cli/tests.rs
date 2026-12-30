//! 用隔离的 home、真实转录文件和 CC Switch 的索引器验证唯一的 stdin 入口。

use std::path::{Path, PathBuf};

use rusqlite::Connection;
use serde_json::{json, Value};
use serial_test::serial;

use super::super::{search as index, SessionMeta, SessionScan};
use super::{config_dir, run_with, HELP};
use crate::test_support::TestHome;

struct Fixture {
    home: TestHome,
    config: tempfile::TempDir,
    scan: SessionScan,
}

fn write(path: &Path, lines: &[Value]) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let body: String = lines.iter().map(|line| line.to_string() + "\n").collect();
    std::fs::write(path, body).unwrap();
}

fn user(id: &str, text: &str) -> Value {
    json!({"sessionId": id, "type":"user", "message":{"role":"user","content": text}})
}

fn answer(id: &str, text: &str) -> Value {
    json!({"sessionId": id, "type":"assistant", "message":{"role":"assistant","content":[{"type":"text","text":text}]}})
}

fn enabled(on: bool) {
    let mut settings = crate::settings::get_settings();
    settings.session_content_search_enabled = on;
    crate::settings::update_settings(settings).unwrap();
}

fn set_extended(value: Option<bool>) {
    let mut settings = crate::settings::get_settings();
    settings.session_index_tools_and_agents = value;
    crate::settings::update_settings(settings).unwrap();
}

impl Fixture {
    fn new() -> Self {
        let config = tempfile::tempdir().unwrap();
        config_dir::apply(Some(config.path()), None);
        let home = TestHome::new();
        enabled(true);
        set_extended(Some(true));
        Self {
            home,
            config,
            scan: SessionScan {
                complete_providers: super::super::scanned_providers()
                    .map(str::to_owned)
                    .collect(),
                ..Default::default()
            },
        }
    }

    fn add(&mut self, id: &str, rows: &[Value]) -> PathBuf {
        let n = self.scan.sessions.len();
        let file = self
            .home
            .path()
            .join(".claude/projects/-test")
            .join(format!("s{n}.jsonl"));
        write(&file, rows);
        self.scan.sessions.push(SessionMeta {
            provider_id: "claude".to_owned(),
            session_id: id.into(),
            title: Some(format!("Session {id}")),
            project_dir: Some(self.home.path().join(id).to_string_lossy().into_owned()),
            created_at: Some(1_772_000_000_000 + n as i64 * 60_000),
            last_active_at: None,
            summary: None,
            source_path: Some(file.to_string_lossy().into_owned()),
            resume_command: Some("private resume command".into()),
        });
        file
    }

    fn index(&self) {
        let report = index::sync_fixture(self.scan.clone());
        assert_eq!(report.end, index::SyncEnd::Completed);
    }

    fn run(&self, source: &str, expected: i32) -> Value {
        let args = [
            "--config-dir".into(),
            self.config.path().as_os_str().to_owned(),
        ];
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let code = run_with(&args, None, source.as_bytes(), &mut out, &mut err);
        let doc: Value = serde_json::from_slice(&out).unwrap();
        assert_eq!(code, expected, "{source:.80} -> {doc:.200}");
        assert_eq!(doc["schemaVersion"], 3);
        assert_eq!(err.is_empty(), expected == 0);
        assert_eq!(doc.get("error").is_none(), expected == 0);
        doc
    }

    fn result(&self, source: &str) -> Value {
        self.run(source, 0)["result"].take()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        index::release_idle_connection();
        config_dir::apply(None, None);
    }
}

#[test]
#[serial]
fn stdin_only_and_a_single_global_search_function() {
    let fx = Fixture::new();
    let doc = fx.run("return [typeof search, typeof list, typeof show, typeof sync, typeof query, typeof request, typeof process, typeof require, typeof fetch, typeof os, typeof std, typeof sql]", 0);
    let mut names = vec!["undefined"; 12];
    names[0] = "function";
    assert_eq!(
        doc,
        json!({"schemaVersion":3, "result":names, "calls":0, "stale":false, "incomplete":false, "truncated":false})
    );
    for arg in [
        "list",
        "show",
        "search",
        "sync",
        "query",
        "docs",
        "--jsonl",
        "--full",
        "--refresh",
        "--config-dir",
        "-e",
    ] {
        let mut out = Vec::new();
        assert_eq!(
            run_with(
                &[arg.into()],
                None,
                "return 1".as_bytes(),
                &mut out,
                &mut Vec::new()
            ),
            2
        );
        assert_eq!(
            serde_json::from_slice::<Value>(&out).unwrap()["error"]["code"],
            "usage"
        );
    }
    let mut out = Vec::new();
    assert_eq!(
        run_with(
            &["--help".into()],
            None,
            std::io::empty(),
            &mut out,
            &mut Vec::new()
        ),
        0
    );
    assert_eq!(out, HELP.as_bytes());
}

#[test]
#[serial]
fn invalid_requests_do_not_open_the_index_or_fall_back_to_broader_filters() {
    let fx = Fixture::new();
    for source in [
        "",
        "return",
        "return Promise.resolve(1)",
        "const a={};a.self=a;return a",
        "return 'x'.repeat(65537)",
        "return search(' ')",
        "return search('xx',{in:'tool'})",
        "return search('x',{refresh:true})",
        "return search('x',{sourcePath:'other'})",
        "return search('x',{configDir:'other'})",
        "return search('x',{provider:false})",
        "return search('x',{session:[]})",
        "return search('x',{limit:0})",
        "return search('x',{limit:51})",
        "return search('x',{snippets:6})",
        "return search('x',{snippetChars:513})",
        "return search('x',{in:'unknown'})",
        "return search('x',{since:'2026-07-02',until:'2026-06-01'})",
        "return search('x',{since:'1000000000000000w'})",
        "return search('x',{project:''})",
        "return search('x'.repeat(8192))",
        "try {search('x',{sync:true})} catch {} return 1",
    ] {
        assert_eq!(fx.run(source, 2)["error"]["code"], "usage", "{source}");
    }
    fx.run(&" ".repeat(32_769), 2);
    assert!(!index::index_path().exists());
}

#[test]
#[serial]
fn disabled_or_missing_index_never_bootstraps_or_repairs_data() {
    if crate::config::sqlite_unsupported_in_temp_dir() {
        return;
    }
    let mut fx = Fixture::new();
    let script = "return search('rollout')";
    enabled(false);
    assert_eq!(
        fx.run(script, 3)["error"]["code"],
        "content_search_disabled"
    );
    enabled(true);
    assert_eq!(fx.run(script, 3)["error"]["code"], "index_not_built");
    assert!(!index::index_path().exists());
    fx.add("alpha", &[user("alpha", "rollout")]);
    fx.index();
    let path = index::index_path();
    for (version, code, kind) in [
        (index::INDEX_VERSION - 1, 3, "index_not_built"),
        (index::INDEX_VERSION + 1, 6, "index_newer"),
    ] {
        Connection::open(&path)
            .unwrap()
            .pragma_update(None, "user_version", version)
            .unwrap();
        let before = std::fs::read(&path).unwrap();
        assert_eq!(fx.run(script, code)["error"]["code"], kind);
        assert_eq!(std::fs::read(&path).unwrap(), before);
    }
}

#[test]
#[serial]
fn switching_index_scope_rebuilds_unchanged_sources_and_keeps_the_list() {
    if crate::config::sqlite_unsupported_in_temp_dir() {
        return;
    }
    let mut fx = Fixture::new();
    set_extended(None);
    let call = json!({"type":"assistant","sessionId":"scope","message":{"role":"assistant","content":[
        {"type":"tool_use","id":"t1","name":"Bash","input":{"command":"echo toolneedle"}}
    ]}});
    let path = fx.add("scope", &[user("scope", "mainneedle"), call]);
    let child = path.with_extension("").join("subagents/agent-one.jsonl");
    let mut row = user("scope", "childneedle");
    row["isSidechain"] = json!(true);
    write(&child, &[row]);

    let check = |extended: bool| {
        let conn = Connection::open(index::index_path()).unwrap();
        let count = |table| {
            conn.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| {
                r.get::<_, usize>(0)
            })
            .unwrap()
        };
        assert_eq!(count("session_meta"), 1);
        assert_eq!(count("indexed_sources"), 1 + usize::from(extended));
        assert_eq!(count("message_body"), 1);
        for table in [
            "tool_body",
            "tool_text",
            "tool_short",
            "agent_body",
            "agent_text",
            "agent_short",
        ] {
            assert_eq!(count(table), usize::from(extended), "{table}");
        }
        assert_eq!(
            fx.result("return search('mainneedle',{in:'text'}).totalSessions"),
            1
        );
    };
    let all = "return search('needle').totalMatches";
    fx.index();
    check(false);
    for script in [
        all,
        "return search('toolneedle',{in:'tool'})",
        "return search('childneedle',{in:'agent'})",
    ] {
        assert_eq!(
            fx.run(script, 3)["error"]["code"],
            "extended_index_disabled"
        );
    }
    set_extended(Some(true));
    assert_eq!(fx.run(all, 3)["error"]["code"], "index_not_built");
    fx.index();
    check(true);
    assert_eq!(fx.result(all), 3);
    set_extended(Some(false));
    assert_eq!(fx.run(all, 3)["error"]["code"], "extended_index_disabled");
    fx.index();
    check(false);
}

#[test]
#[serial]
fn only_a_synced_v8_index_opts_existing_users_into_extended_search() {
    if crate::config::sqlite_unsupported_in_temp_dir() {
        return;
    }
    let mut fx = Fixture::new();
    set_extended(None);
    let migrate = crate::settings::migrate_session_index_scope;
    let scope = crate::settings::session_index_scope;
    migrate().unwrap();
    assert_eq!(scope(), Some(false));
    fx.add("scope", &[user("scope", "before upgrade")]);
    fx.index();
    let conn = Connection::open(index::index_path()).unwrap();
    conn.pragma_update(None, "user_version", 4).unwrap();
    migrate().unwrap();
    assert_eq!(scope(), Some(false));
    conn.pragma_update(None, "user_version", 8).unwrap();
    migrate().unwrap();
    assert_eq!(scope(), Some(true));
    crate::settings::reload_settings().unwrap();
    assert_eq!(scope(), Some(true));
    set_extended(Some(false));
    migrate().unwrap();
    assert_eq!(scope(), Some(false));
}

#[test]
#[serial]
fn scope_and_content_switch_apply_before_counting_and_paging() {
    if crate::config::sqlite_unsupported_in_temp_dir() {
        return;
    }
    let mut fx = Fixture::new();
    fx.add("alpha", &[user("alpha", "rollout")]);
    fx.index();
    let script = "return search('rollout',{provider:'claude'}).totalSessions";
    {
        let _apps = crate::scope::enable_only_for_test(&[crate::app_config::AppType::Codex]);
        assert_eq!(fx.result(script), 0);
    }
    {
        let _off = crate::scope::disable_features_for_test(&[crate::scope::Feature::Sessions]);
        assert_eq!(fx.result(script), 0);
    }
    assert_eq!(fx.result(script), 1);
    enabled(false);
    assert_eq!(
        fx.run("try {search('rollout')} catch {} return []", 3)["error"]["code"],
        "content_search_disabled"
    );
}

#[test]
#[serial]
fn paging_and_filters_keep_totals_and_same_id_sources_distinct() {
    if crate::config::sqlite_unsupported_in_temp_dir() {
        return;
    }
    let mut fx = Fixture::new();
    for (id, part) in [("alpha", "first"), ("alpha", "second"), ("beta", "last")] {
        fx.add(id, &[user(id, &format!("rollout {part}"))]);
    }
    fx.index();
    let page = fx.run("const p=search('rollout',{limit:1}); const q=search('rollout',{offset:p.nextOffset}); return [p.totalSessions, p.hits[0].sessionId, q.totalSessions,q.hits.map(h=>[h.sessionRecords,h.snippets[0].read().messages[0].text])]",0);
    assert_eq!(
        page["result"],
        json!([3, "beta", 3, [[2, "rollout second"], [2, "rollout first"]]])
    );
    assert_eq!(page["truncated"], true);
    let project = json!(fx.home.path().join("alpha"));
    let hits = fx.result(&format!("return search('rollout',{{project:{project},provider:['claude'],since:'2020-01-01',until:'2030-01-01T00:00:00Z'}}).hits"));
    assert_eq!(hits.as_array().unwrap().len(), 2);
    assert_ne!(hits[0]["sourcePath"], hits[1]["sourcePath"]);
    assert!(hits[0].get("resumeCommand").is_none());
    assert!(hits[0]["snippets"][0].get("queryRef").is_none());
    assert_eq!(fx.result("return search('rollout',{excludeSession:['alpha'],session:['alpha','beta'],in:'text',rank:'bm25',snippets:0}).hits[0].snippets"),json!([]));
    assert_eq!(
        fx.result("return search('rollout',{offset:500}).hits"),
        json!([])
    );
    assert_eq!(
        fx.result("return search('rollout',{since:'1h'}).totalSessions"),
        0
    );
}

#[test]
#[serial]
fn long_visible_text_is_searchable_at_the_end_and_round_trips_in_unicode_pages() {
    if crate::config::sqlite_unsupported_in_temp_dir() {
        return;
    }
    let mut fx = Fixture::new();
    let original = format!(
        "    {}\n\nneedle-at-end  保留  间距  \n",
        "甲🙂b".repeat(7300)
    );
    fx.add("big", &[user("big", &original)]);
    fx.index();
    let doc = fx.run(
        r#"
        const s=search("  needle-at-end  ").hits[0].snippets[0];
        if (!s.read().messages[0].text.includes("needle-at-end")) throw Error();
        let text="", start=0;
        do {
            const m=s.read(0,start).messages[0];
            text += m.text;
            start=m.nextOffset;
        } while (start != null);
        return text;
    "#,
        0,
    );
    assert_eq!(doc["result"], original);
    assert_eq!(doc["truncated"], true);
}

#[test]
#[serial]
fn read_offset_only_pages_the_anchor_message_and_busy_reader_exits_5() {
    if crate::config::sqlite_unsupported_in_temp_dir() {
        return;
    }
    let mut fx = Fixture::new();
    fx.add(
        "ctx",
        &[
            user("ctx", "short neighbor before"),
            answer("ctx", &"a".repeat(4200)),
            user("ctx", "short neighbor after"),
        ],
    );
    fx.index();
    let msgs = fx.result("return search('aaaa').hits[0].snippets[0].read(1, 4096).messages");
    assert_eq!(msgs[0]["text"], "short neighbor before");
    assert_eq!(msgs[0]["offset"], 0);
    assert_eq!(msgs[1]["offset"], 4096);
    assert_eq!(msgs[1]["text"].as_str().unwrap().len(), 104);
    assert_eq!(msgs[2]["text"], "short neighbor after");
    assert_eq!(msgs[2]["offset"], 0);

    // 只读连接遇到 SQLITE_BUSY（回滚日志模式下另一连接持有 EXCLUSIVE 事务）时返回 exit 5 / index_busy
    let blocker = Connection::open(index::index_path()).unwrap();
    blocker
        .pragma_update(None, "journal_mode", "DELETE")
        .unwrap();
    blocker.execute_batch("BEGIN EXCLUSIVE").unwrap();
    let err = fx.run("return search('aaaa')", 5);
    assert_eq!(err["error"]["code"], "index_busy");
    drop(blocker);
}

#[test]
#[serial]
fn a_changed_excerpt_follows_only_a_unique_match_and_never_trusts_script_fields() {
    if crate::config::sqlite_unsupported_in_temp_dir() {
        return;
    }
    let mut fx = Fixture::new();
    let first = user("moving", "first");
    let target = answer("moving", "the silver finch is here");
    let other = answer("moving", "another silver finch");
    let file = fx.add("moving", &[first.clone(), target.clone()]);
    fx.index();
    let source = r#"
        const s=search('silver finch').hits[0].snippets[0];
        s.messageIndex=0; s.agent='wrong'; s.sourcePath='/tmp/other'; s.text='fake';
        return s.read(1);
    "#;
    write(&file, &[first.clone(), target.clone(), other.clone()]);
    assert_eq!(fx.result(source)["anchorMessageIndex"], 1);
    write(&file, &[first.clone(), other.clone(), target.clone()]);
    // 两行互换不改变文件长度，确保粗粒度文件系统也能观察到改写。
    std::fs::File::options()
        .write(true)
        .open(&file)
        .unwrap()
        .set_modified(std::time::SystemTime::now() + std::time::Duration::from_secs(60))
        .unwrap();
    let moved = fx.result(source);
    assert_eq!(moved["anchorMessageIndex"], 2);
    assert_eq!(moved["messages"][1]["text"], "the silver finch is here");
    write(
        &file,
        &[first.clone(), other.clone(), target.clone(), target],
    );
    assert_eq!(fx.run(source, 4)["error"]["code"], "not_found");
    write(&file, &[first, other]);
    fx.run(source, 4);
    std::fs::remove_file(&file).unwrap();
    fx.run(source, 4);
}

#[test]
#[serial]
fn tool_reads_keep_redaction_and_hidden_messages_out_of_context() {
    if crate::config::sqlite_unsupported_in_temp_dir() {
        return;
    }
    let mut fx = Fixture::new();
    let key = concat!("sk", "-ant-api03-Zq7XyLm4Np2Rt8Vw6Bc0Df5Gh");
    let mixed = json!({"type":"assistant","sessionId":"tooly","message":{"role":"assistant","content":[
        {"type":"text","text":"visible answer"},
        {"type":"tool_use","id":"t1","name":"Bash","input":{"command":format!("curl -H \"Authorization: Bearer {key}\" https://deploy.example.com/ticket722")}}
    ]}});
    let result = json!({"type":"user","sessionId":"tooly","message":{"role":"user","content":[
        {"type":"tool_result","tool_use_id":"t1","is_error":false,"content":"private-output-ticket722"}
    ]}});
    fx.add(
        "tooly",
        &[
            user("tooly", "do it"),
            mixed,
            result,
            answer("tooly", "done"),
        ],
    );
    fx.index();
    let page = fx
        .result("const p=search('ticket722',{in:'tool'});return [p,p.hits[0].snippets[0].read(1)]");
    let serialized = page.to_string();
    assert!(!serialized.contains(key));
    assert!(!serialized.contains("private-output"));
    assert_eq!(page[0]["totalMatches"], 1);
    let messages = page[1]["messages"].as_array().unwrap();
    assert_eq!(messages[1]["text"], "visible answer");
    assert_eq!(messages[2]["in"], "tool");
    assert_eq!(messages[2]["messageIndex"], 1);
    assert_eq!(messages[3]["text"], "done");
    assert_eq!(
        fx.result("return search('ticket722',{in:'text'}).totalSessions"),
        0
    );
}

#[test]
#[serial]
fn coverage_and_cost_limits_cannot_be_hidden_by_returning_a_scalar() {
    if crate::config::sqlite_unsupported_in_temp_dir() {
        return;
    }
    let mut fx = Fixture::new();
    fx.scan.complete_providers.remove("gemini");
    fx.add("first", &[user("first", "quartz stone")]);
    fx.add(
        "second",
        &[user("second", "quartz"), answer("second", "stone")],
    );
    fx.index();
    let conn = Connection::open(index::index_path()).unwrap();
    conn.execute(
        "UPDATE index_state SET value=1 WHERE key='content_synced_at'",
        [],
    )
    .unwrap();
    drop(conn);
    let doc=fx.run("const r=search('quartz stone',{limit:1}); return [r.levels,search('quartz stone',{phrase:true}).totalSessions]",0);
    assert_eq!(
        doc["result"],
        json!([{"phrase":1,"message":0,"session":1},1])
    );
    for flag in ["stale", "incomplete", "truncated"] {
        assert_eq!(doc[flag], true, "{flag}");
    }
    fx.run("for(let i=0;i<16;i++) search('stone'); return true", 0);
    fx.run(
        "try {for(let i=0;i<17;i++) search('stone')} catch {} return true",
        2,
    );
    fx.run("return search('stone').hits[0].snippets[0].read(4)", 2);
    fx.run("return search('stone').hits[0].snippets[0].read(0,-1)", 2);
}

#[test]
#[serial]
fn claude_subagent_text_is_bound_to_the_correct_transcript() {
    if crate::config::sqlite_unsupported_in_temp_dir() {
        return;
    }
    let mut fx = Fixture::new();
    let path = fx.add(
        "pa",
        &[
            user("pa", "audit the callers"),
            answer("pa", "handing it off"),
        ],
    );
    for (agent, text) in [
        ("agent-x1", "gizmo evidence"),
        ("workflows/wf1/agent-x2", "gizmo workflow"),
    ] {
        let row = json!({"type":"user","isSidechain":true,"sessionId":"pa","uuid":agent,
            "timestamp":"2026-02-27T12:30:00Z","message":{"role":"user","content":[{"type":"text","text":text}]}});
        write(
            &path
                .with_extension("")
                .join("subagents")
                .join(format!("{agent}.jsonl")),
            &[row],
        );
    }
    fx.index();
    let matches=fx.result("return search('gizmo',{in:'agent'}).hits[0].snippets.map(s=>[s.agent,s.read().messages[0].text]).sort()");
    assert_eq!(
        matches,
        json!([
            ["agent-x1", "gizmo evidence"],
            ["workflows/wf1/agent-x2", "gizmo workflow"]
        ])
    );
}

#[test]
#[serial]
fn a_codex_child_tracks_its_validated_parent_across_compression() {
    if crate::config::sqlite_unsupported_in_temp_dir() {
        return;
    }
    let mut fx = Fixture::new();
    fx.add("root", &[]);
    let dir = fx.home.path().join(".codex/sessions");
    let parent = dir.join("rollout-parent.jsonl");
    let child = dir.join("rollout-child.jsonl");
    let head = json!({"type":"session_meta","payload":{"id":"root","source":"cli"}});
    let spawn = json!({"type":"session_meta","payload":{"id":"child","source":{"subagent":{"thread_spawn":{"parent_thread_id":"root"}}}}});
    let message = json!({"type":"response_item","payload":{"type":"message","role":"user","content":"child transcript"}});
    write(&parent, &[head]);
    write(&child, &[spawn, message]);
    fx.scan.sessions[0].provider_id = "codex".into();
    fx.scan.sessions[0].source_path = Some(parent.to_string_lossy().into_owned());
    fx.index();
    let script="const h=search('child transcript',{in:'agent'}).hits[0]; return [h.sessionId,h.snippets[0].read().messages[0].text]";
    let expected = json!(["root", "child transcript"]);
    assert_eq!(fx.result(script), expected);
    let compressed = parent.with_extension("jsonl.zst");
    std::fs::write(
        &compressed,
        zstd::stream::encode_all(std::fs::File::open(&parent).unwrap(), 1).unwrap(),
    )
    .unwrap();
    std::fs::remove_file(&parent).unwrap();
    assert_eq!(fx.result(script), expected);
    fx.scan.sessions[0].source_path = Some(compressed.to_string_lossy().into_owned());
    fx.index();
    assert_eq!(fx.result(script), expected);
}

#[test]
#[serial]
fn host_uses_gui_store_with_an_explicit_directory_taking_priority() {
    let fx = Fixture::new();
    let store = fx.home.path().join("com.ccswitch.desktop/app_paths.json");
    std::fs::create_dir_all(store.parent().unwrap()).unwrap();
    std::fs::write(
        &store,
        json!({"app_config_dir_override":fx.home.path()}).to_string(),
    )
    .unwrap();
    assert_eq!(
        config_dir::apply(None, Some(fx.home.path())),
        fx.home.path()
    );
    assert_eq!(
        config_dir::apply(Some(fx.config.path()), Some(fx.home.path())),
        fx.config.path()
    );
    std::fs::remove_file(store).unwrap();
    assert_eq!(
        config_dir::apply(None, Some(fx.home.path())),
        fx.home.path().join(".cc-switch")
    );
}

#[test]
#[serial]
fn the_only_agent_example_is_executable() {
    if crate::config::sqlite_unsupported_in_temp_dir() {
        return;
    }
    let mut fx = Fixture::new();
    fx.add(
        "alpha",
        &[user("alpha", "rollout?"), answer("alpha", "Friday.")],
    );
    fx.index();
    let marker = "cc-switch-sessions <<'JS'\n";
    assert_eq!(HELP.matches(marker).count(), 1);
    let source = HELP
        .split_once(marker)
        .unwrap()
        .1
        .split_once("\nJS\n")
        .unwrap()
        .0;
    assert_eq!(fx.result(source), json!(["rollout?"]));
}

#[test]
#[serial]
fn a_single_session_can_page_across_text_tools_and_subagents_without_gaps() {
    if crate::config::sqlite_unsupported_in_temp_dir() {
        return;
    }
    let mut fx = Fixture::new();
    let mut lines: Vec<_> = (0..11)
        .map(|i| user("page", &format!("orbital {i}")))
        .collect();
    lines.push(
        json!({"type":"assistant","sessionId":"page","message":{"role":"assistant","content":[
            {"type":"tool_use","id":"t1","name":"Bash","input":{"command":"echo orbital-tool"}}
        ]}}),
    );
    let parent = fx.add("page", &lines);
    let subdir = parent.with_extension("").join("subagents");
    for i in 1..=3 {
        let agent = format!("agent-{i}");
        let row = json!({"type":"user","isSidechain":true,"sessionId":"page","uuid":agent,
          "timestamp":"2026-02-27T12:30:00Z","message":{"role":"user","content":[{"type":"text","text":format!("orbital-agent-{i}")}]}});
        write(&subdir.join(format!("{agent}.jsonl")), &[row]);
    }
    fx.index();
    let doc = fx.run(
        r#"
        const evidence=[];
        let start=0;
        do {
           const h=search("orbital",{session:"page",snippets:5,snippetOffset:start}).hits[0];
           for (const s of h.snippets) evidence.push([s.in,s.agent??"",s.messageIndex]);
           start=h.nextSnippetOffset;
        } while (start!=null);
        return [evidence.length,new Set(evidence.map(x=>JSON.stringify(x))).size,
            evidence[0],evidence[10],evidence[11],evidence.at(-1)[0]];
    "#,
        0,
    );
    assert_eq!(
        doc["result"],
        json!([
            15,
            15,
            ["text", "", 10],
            ["text", "", 0],
            ["tool", "", 11],
            "agent"
        ])
    );
    assert_eq!(doc["calls"], 3);
    assert_eq!(doc["truncated"], true);
    assert_eq!(
        fx.result("return search('orbital',{snippetOffset:15}).hits[0].snippets"),
        json!([])
    );
}

#[test]
#[serial]
fn a_word_match_across_messages_pages_the_actual_evidence() {
    if crate::config::sqlite_unsupported_in_temp_dir() {
        return;
    }
    let mut fx = Fixture::new();
    fx.add(
        "split",
        &[
            user("split", "cobalt"),
            answer("split", "marble"),
            user("split", "quartz"),
        ],
    );
    fx.index();
    let chunks=fx.result(r#"
        const get = snippetOffset => search("cobalt marble quartz",{snippets:2,snippetOffset}).hits[0];
        const a=get(0), b=get(a.nextSnippetOffset);
        return [a.level,a.nextSnippetOffset,b.nextSnippetOffset??null,[...a.snippets,...b.snippets].map(s=>s.text)];
    "#);
    assert_eq!(
        chunks,
        json!(["session", 2, null, ["cobalt", "marble", "quartz"]])
    );
}
