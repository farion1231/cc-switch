//! `show` 的测试：窗口与分页、截断、两种 4 号退出码、golden、不依赖正文索引，以及
//! `sync` → `search` → `show --around` 的端到端用例。
//!
//! 夹具会话 `delta` 是手写的 Claude 会话文件，里面夹了一条只有工具调用的助手消息
//! （不带 `--tools` 时不是可见消息），所以原始序号与可见序号不一样；重新生成 golden 的方法见
//! 上一层模块的说明。`--tools`、中心消息总返回与 `--agent` 的用例在文件末尾。

use std::path::PathBuf;

use serde_json::{json, Value};
use serial_test::serial;

use super::super::args::{self, Command, ParseContext, Parsed, ShowSelect, ShowTarget};
use super::{skip, Fixture, Run};
use crate::session_manager::SessionMeta;

const DELTA_LAST_ACTIVE: i64 = 1_772_200_000_000;

/// 写一个 Claude 会话文件并让扫描返回它；`lines` 是原样的 JSON 记录。返回来源路径。
fn add_raw(
    fx: &Fixture,
    file: &str,
    session_id: &str,
    last_active_at: i64,
    lines: &[Value],
) -> PathBuf {
    let dir = fx
        .home
        .path()
        .join(".claude")
        .join("projects")
        .join(format!("-w-{file}"));
    std::fs::create_dir_all(&dir).expect("session dir");
    let path = dir.join(format!("{file}.jsonl"));
    let body: String = lines.iter().map(|line| line.to_string() + "\n").collect();
    std::fs::write(&path, body).expect("write session");
    fx.sessions.borrow_mut().push(SessionMeta {
        provider_id: "claude".into(),
        session_id: session_id.into(),
        title: Some(format!("Session {file}")),
        summary: None,
        project_dir: Some("/w/delta".into()),
        created_at: Some(last_active_at - 600_000),
        last_active_at: Some(last_active_at),
        source_path: Some(path.to_string_lossy().into_owned()),
        resume_command: Some(format!("claude --resume {session_id}")),
    });
    path
}

fn user(session_id: &str, text: &str, ts: Option<&str>) -> Value {
    let mut line = json!({
        "sessionId": session_id,
        "type": "user",
        "message": { "role": "user", "content": text },
    });
    if let Some(ts) = ts {
        line["timestamp"] = json!(ts);
    }
    line
}

fn assistant(session_id: &str, blocks: Value) -> Value {
    json!({
        "sessionId": session_id,
        "type": "assistant",
        "message": { "role": "assistant", "content": blocks },
    })
}

fn say(session_id: &str, text: &str) -> Value {
    assistant(session_id, json!([{ "type": "text", "text": text }]))
}

/// 七条记录里有六条可见：原始序号 0..=6 中，2 号只有工具调用
fn add_delta(fx: &Fixture) -> PathBuf {
    add_raw(
        fx,
        "delta",
        "delta",
        DELTA_LAST_ACTIVE,
        &[
            user("delta", "d0 first question", None),
            say("delta", "d1 first answer"),
            assistant(
                "delta",
                json!([{ "type": "tool_use", "id": "t1", "name": "Read", "input": {} }]),
            ),
            user("delta", "d3 second question", Some("2026-02-27T12:00:00Z")),
            say("delta", "d4 second answer"),
            user("delta", "d5 third question", None),
            say("delta", "d6 the final answer is a long one"),
        ],
    )
}

fn indexes(run: &Run) -> Vec<u64> {
    run.json()["messages"]
        .as_array()
        .expect("messages")
        .iter()
        .map(|m| m["messageIndex"].as_u64().unwrap())
        .collect()
}

#[test]
#[serial]
fn show_outputs_match_golden() {
    if skip() {
        return;
    }
    let fx = Fixture::new();
    // 让 `session` 的字段在两档的 golden 里都出现：delta 带 summary，另有一个文件与它同 id
    // （所以按 --provider 加 --source 读）；没有 lastActiveAt 的情况见 show_match.json
    let delta = add_delta(&fx).to_string_lossy().into_owned();
    fx.edit_last(|meta| meta.summary = Some("d6 the final answer".into()));
    add_raw(
        &fx,
        "delta-copy",
        "delta",
        DELTA_LAST_ACTIVE - 1,
        &[user("delta", "copied question", None)],
    );
    fx.sync();
    let window = ["--around", "3", "-n", "1", "--max-chars", "12"];
    let by_source = ["show", "--provider", "claude", "--source", delta.as_str()];
    let run = fx.run(&[&by_source[..], &window[..]].concat());
    assert_eq!(run.code, 0, "{}", run.stdout);
    assert!(run.stderr.is_empty());
    fx.assert_golden("show.json", &run);

    let full = fx.run(&[&["--full"][..], &by_source[..], &window[..]].concat());
    assert_eq!(full.code, 0, "{}", full.stdout);
    fx.assert_golden("show_full.json", &full);

    let jsonl = fx.run(&[
        "show",
        "--jsonl",
        "--provider",
        "claude",
        "--source",
        &delta,
        "--from",
        "5",
        "-n",
        "1",
    ]);
    assert_eq!(jsonl.code, 0, "{}", jsonl.stdout);
    fx.assert_golden("show.jsonl", &jsonl);

    let tail = fx.run(&[
        "show",
        "--provider",
        "claude",
        "--source",
        &delta,
        "--tail",
        "-n",
        "2",
    ]);
    assert_eq!(tail.code, 0, "{}", tail.stdout);
    fx.assert_golden("show_tail.json", &tail);
}

#[test]
#[serial]
fn show_window_and_paging_boundaries() {
    if skip() {
        return;
    }
    let fx = Fixture::new();
    add_delta(&fx);
    fx.sync();
    let show = |args: &[&str]| {
        let mut full = vec!["show", "--session", "delta"];
        full.extend_from_slice(args);
        let run = fx.run(&full);
        assert_eq!(run.code, 0, "{}", run.stdout);
        run
    };

    // --around 边界：开头/结尾收窄、默认 n=3、n=0 仅中心、超大窗口、纯工具中心(2号)与越界报错
    for (args, expected) in [
        (&["--around", "0", "-n", "2"][..], &[0u64, 1, 3][..]),
        (&["--around", "6", "-n", "2"], &[4, 5, 6]),
        (&["--around", "4"], &[0, 1, 3, 4, 5, 6]),
        (&["--around", "4", "-n", "0"], &[4]),
        (&["--around", "3", "-n", "50"], &[0, 1, 3, 4, 5, 6]),
        (&["--around", "2", "-n", "1"], &[1, 2, 3]),
        (&["--from", "2", "-n", "1"], &[3]),
        (&[], &[0, 1, 3, 4, 5, 6]),
        (&["--tail", "-n", "50"], &[0, 1, 3, 4, 5, 6]),
    ] {
        assert_eq!(indexes(&show(args)), expected, "{args:?}");
    }
    assert!(show(&["--around", "3"]).json().get("nextFrom").is_none());
    fx.run(&["show", "--session", "delta", "--around", "7"])
        .assert_error("not_found", 4);

    // 沿 nextFrom 翻页跳过隐藏的 2 号消息，精确取完或越界均无 nextFrom
    let mut seen = Vec::new();
    let mut from = 0;
    loop {
        let page = show(&["--from", &from.to_string(), "-n", "2"]);
        seen.extend(indexes(&page));
        match page.json().get("nextFrom") {
            Some(next) => from = next.as_u64().unwrap(),
            None => break,
        }
    }
    assert_eq!(seen, [0, 1, 3, 4, 5, 6]);
    let past = show(&["--from", "60"]);
    assert!(indexes(&past).is_empty() && past.json().get("nextFrom").is_none());
    assert_eq!(show(&["--around", "3", "-n", "1"]).json()["nextFrom"], 5);
}

#[test]
#[serial]
fn show_truncation_and_long_message_limits() {
    if skip() {
        return;
    }
    let fx = Fixture::new();
    // 超过索引 20,000 字符上限的单条长中文消息 + 12 条可见消息（默认翻页 10 条、每条截断 2,000 字符）
    let mut records = vec![user("ten", &"长".repeat(25_000), None)];
    for i in 1..12 {
        records.push(user("ten", &format!("q{i} {}", "x".repeat(2_500)), None));
        records.push(assistant(
            "ten",
            json!([{ "type": "tool_use", "id": format!("t{i}"), "name": "Read", "input": {} }]),
        ));
    }
    add_raw(&fx, "ten", "ten", DELTA_LAST_ACTIVE, &records);
    add_raw(
        &fx,
        "zh",
        "zh",
        DELTA_LAST_ACTIVE - 1,
        &[user("zh", "跑马灯会话索引优化", None)],
    );
    fx.sync();

    let default = fx.run(&["show", "--session", "ten"]);
    assert_eq!(default.code, 0, "{}", default.stdout);
    let doc = default.json();
    let messages = doc["messages"].as_array().unwrap();
    assert_eq!(
        (messages.len(), doc["totalMessages"].as_u64()),
        (10, Some(12))
    );
    assert!(messages
        .iter()
        .all(|m| m["text"].as_str().unwrap().chars().count() == 2_000 && m["truncated"] == true));
    assert_eq!(doc["nextFrom"], 19);

    // --max-chars 0 不截断且不受 20,000 索引上限限制；中文按字符数截断且恰好相等不算截断
    let full = fx.run(&[
        "show",
        "--session",
        "ten",
        "--around",
        "0",
        "-n",
        "0",
        "--max-chars",
        "0",
    ]);
    assert_eq!(full.code, 0, "{}", full.stdout);
    assert_eq!(
        full.json()["messages"][0]["text"]
            .as_str()
            .unwrap()
            .chars()
            .count(),
        25_000
    );
    assert_eq!(full.json()["messages"][0]["truncated"], false);

    let zh_cut = fx
        .run(&["show", "--session", "zh", "--max-chars", "3"])
        .json()["messages"][0]
        .clone();
    assert_eq!(
        (zh_cut["text"].as_str(), zh_cut["truncated"].as_bool()),
        (Some("跑马灯"), Some(true))
    );
    let zh_exact = fx
        .run(&["show", "--session", "zh", "--max-chars", "9"])
        .json()["messages"][0]
        .clone();
    assert_eq!(
        (zh_exact["text"].as_str(), zh_exact["truncated"].as_bool()),
        (Some("跑马灯会话索引优化"), Some(false))
    );
}

#[test]
#[serial]
fn unknown_sessions_and_unreadable_sources_exit_4_as_not_found() {
    if skip() {
        return;
    }
    let fx = Fixture::new();
    let delta = add_delta(&fx);
    fx.sync();
    let missing = fx.run(&["show", "--session", "nope"]);
    missing.assert_error("not_found", 4);
    fx.assert_golden("error_not_found.json", &missing);
    // 限定了来源，但这个来源里没有这个会话
    fx.run(&["show", "--session", "delta", "--provider", "codex"])
        .assert_error("not_found", 4);

    // 来源在允许的目录之外：校验不通过，消息里不带路径
    let outside = fx.cwd.path().join("outside.jsonl");
    std::fs::write(&outside, "{}\n").unwrap();
    let outside = outside.to_string_lossy().into_owned();
    let run = fx.run(&["show", "--provider", "claude", "--source", &outside]);
    run.assert_error("not_found", 4);
    assert!(!run.stdout.contains(&outside) && !run.stderr.contains(&outside));
    // 来源不存在
    let gone = delta
        .with_file_name("gone.jsonl")
        .to_string_lossy()
        .into_owned();
    fx.run(&["show", "--provider", "claude", "--source", &gone])
        .assert_error("not_found", 4);
    // 不认识的来源
    fx.run(&["show", "--provider", "nobody", "--source", &outside])
        .assert_error("not_found", 4);
}

#[test]
#[serial]
fn ambiguous_session_lists_structured_candidates() {
    if skip() {
        return;
    }
    let fx = Fixture::new();
    // 先加的较旧：候选按 lastActiveAt 降序，不按加入顺序
    let older = add_raw(
        &fx,
        "dup-a",
        "dup",
        DELTA_LAST_ACTIVE - 1,
        &[user("dup", "from a", None)],
    );
    let newer = add_raw(
        &fx,
        "dup-b",
        "dup",
        DELTA_LAST_ACTIVE,
        &[user("dup", "from b", None)],
    );
    let (older, newer) = (
        older.to_string_lossy().into_owned(),
        newer.to_string_lossy().into_owned(),
    );
    fx.sync();
    let run = fx.run(&["show", "--session", "dup"]);
    run.assert_error("ambiguous_session", 4);
    fx.assert_golden("error_ambiguous_session.json", &run);
    let doc = run.json();
    assert_eq!(
        doc["error"]["candidates"],
        json!([
            {
                "providerId": "claude",
                "sourcePath": newer,
                "title": "Session dup-b",
                "lastActiveAt": super::rfc3339_at_8(DELTA_LAST_ACTIVE),
            },
            {
                "providerId": "claude",
                "sourcePath": older,
                "title": "Session dup-a",
                "lastActiveAt": super::rfc3339_at_8(DELTA_LAST_ACTIVE - 1),
            },
        ])
    );
    let message = doc["error"]["message"].as_str().unwrap();
    for path in [&older, &newer] {
        assert!(!message.contains(path.as_str()), "{message}");
        assert!(!run.stderr.contains(path.as_str()), "{}", run.stderr);
    }
    assert!(message.contains("matches 2 sessions"), "{message}");
    assert!(message.contains("error.candidates"), "{message}");
    // --provider 不能消歧时仍然歧义；用第一个候选的 --provider 加 --source 就能读
    fx.run(&["show", "--session", "dup", "--provider", "claude"])
        .assert_error("ambiguous_session", 4);
    let first = &doc["error"]["candidates"][0];
    let picked = fx.run(&[
        "show",
        "--provider",
        first["providerId"].as_str().unwrap(),
        "--source",
        first["sourcePath"].as_str().unwrap(),
    ]);
    assert_eq!(picked.code, 0, "{}", picked.stdout);
    assert_eq!(picked.json()["messages"][0]["text"], "from b");
    assert_eq!(picked.json()["session"]["sessionId"], "dup");
    assert_eq!(picked.json()["session"]["sessionRecords"], 2);
    assert_eq!(picked.json()["session"]["sourcePath"], newer.as_str());
}

#[test]
#[serial]
fn show_by_session_scans_once_when_the_list_was_never_written() {
    if skip() {
        return;
    }
    let fx = Fixture::new();
    add_delta(&fx);
    // 从未扫描、从未同步：先自动扫描（有写入权，入库），再查到
    assert!(!fx.index_path().exists());
    let run = fx.run(&["show", "--session", "delta", "--around", "4", "-n", "0"]);
    assert_eq!(run.code, 0, "{}", run.stdout);
    assert_eq!(run.json()["session"]["sessionId"], "delta");
    let stored = crate::session_manager::meta::read_sessions(&Default::default()).unwrap();
    assert!(stored.scanned_at.is_some());
    assert_eq!(stored.total, 4);

    // 扫描后仍没有：not_found
    let fresh = Fixture::new();
    fresh
        .run(&["show", "--session", "nope"])
        .assert_error("not_found", 4);
}

#[test]
#[serial]
fn show_reads_the_session_file_without_the_content_index() {
    if skip() {
        return;
    }
    let fx = Fixture::new();
    let delta = add_delta(&fx).to_string_lossy().into_owned();
    // 开关关闭、没有任何库：直接按来源读，会话信息只有 providerId 与 sourcePath
    fx.set_enabled(false);
    let run = fx.run(&[
        "show",
        "--provider",
        "claude",
        "--source",
        &delta,
        "--around",
        "4",
        "-n",
        "0",
    ]);
    assert_eq!(run.code, 0, "{}", run.stdout);
    let doc = run.json();
    assert_eq!(
        doc["session"],
        json!({ "providerId": "claude", "sourcePath": delta })
    );
    assert_eq!(doc["messages"][0]["text"], "d4 second answer");
    assert!(!fx.index_path().exists(), "show must not create the index");

    // 元数据已写入、GUI 在运行：照常工作，库一个字节都不变
    fx.sync();
    fx.write_heartbeat();
    let before = std::fs::read(fx.index_path()).unwrap();
    let by_session = fx.run(&["show", "--session", "delta", "--around", "4", "-n", "0"]);
    assert_eq!(by_session.code, 0, "{}", by_session.stdout);
    assert_eq!(by_session.json()["session"]["title"], "Session delta");
    let by_source = fx.run(&[
        "show",
        "--provider",
        "claude",
        "--source",
        &delta,
        "--from",
        "5",
    ]);
    assert_eq!(by_source.json()["session"]["sessionId"], "delta");
    assert_eq!(std::fs::read(fx.index_path()).unwrap(), before);
}

#[test]
#[serial]
fn search_then_show_around_returns_the_hit_with_its_context() {
    if skip() {
        return;
    }
    let fx = Fixture::new();
    add_delta(&fx);
    fx.sync();
    let search = fx.run(&["search", "second answer", "--limit", "1", "--no-sync"]);
    assert_eq!(search.code, 0, "{}", search.stdout);
    let hit = &search.json()["hits"][0];
    let index = hit["snippets"][0]["messageIndex"].as_u64().unwrap();
    assert_eq!(index, 4);
    // 命中没有 sourcePath（id 唯一）：按 sessionId 读；有 sourcePath 时按 --provider 加 --source
    let target: Vec<String> = match hit.get("sourcePath") {
        Some(source) => vec![
            "--provider".into(),
            hit["providerId"].as_str().unwrap().into(),
            "--source".into(),
            source.as_str().unwrap().into(),
        ],
        None => vec![
            "--session".into(),
            hit["sessionId"].as_str().unwrap().into(),
        ],
    };
    assert_eq!(target[0], "--session");
    let around = index.to_string();
    let mut args = vec!["show"];
    args.extend(target.iter().map(String::as_str));
    args.extend(["--around", around.as_str(), "-n", "2"]);
    let run = fx.run(&args);
    assert_eq!(run.code, 0, "{}", run.stdout);
    let doc = run.json();
    let found = doc["messages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["messageIndex"].as_u64() == Some(index))
        .expect("the hit is in the window");
    assert!(found["text"].as_str().unwrap().contains("second answer"));
    assert_eq!(indexes(&run), [1, 3, 4, 5, 6]);
    assert_eq!(doc["session"]["sessionId"], "delta");
}

fn parse(args: &[&str]) -> Result<Parsed, super::super::output::CliError> {
    let cwd = std::env::temp_dir();
    let context = ParseContext {
        cwd: Some(&cwd),
        now_ms: 0,
    };
    args::parse(args.iter().map(|a| a.to_string()).collect(), &context)
}

fn show_args(args: &[&str]) -> args::ShowArgs {
    match parse(args).expect("parses") {
        Parsed::Run(invocation) => match invocation.command {
            Command::Show(show) => show,
            other => panic!("not show: {other:?}"),
        },
        other => panic!("not a run: {other:?}"),
    }
}

#[test]
fn show_arguments_default_and_validate() {
    let source = show_args(&["show", "--provider", "claude", "--source", "/p/a.jsonl"]);
    assert_eq!(
        source.target,
        ShowTarget::Source {
            provider_id: "claude".into(),
            source_path: "/p/a.jsonl".into()
        }
    );
    assert_eq!(
        (source.select, source.n, source.max_chars),
        (ShowSelect::From(0), 10, 2000)
    );
    let from = show_args(&["show", "--session", "s", "--from", "7"]);
    assert_eq!((from.select, from.n), (ShowSelect::From(7), 10));
    let tail = show_args(&["show", "--session", "s", "--tail", "-n", "2"]);
    assert_eq!((tail.select, tail.n), (ShowSelect::Tail, 2));
    let around = show_args(&["show", "--session", "s", "--around", "7"]);
    assert_eq!(
        (around.select, around.n),
        (
            ShowSelect::Around {
                index: 7,
                anchor: None
            },
            3
        )
    );
    assert_eq!(
        around.target,
        ShowTarget::Session {
            session_id: "s".into(),
            provider_id: None
        }
    );
    let sized = show_args(&[
        "show",
        "--session=s",
        "--provider=codex",
        "-n",
        "5",
        "--max-chars=0",
    ]);
    assert_eq!((sized.n, sized.max_chars), (5, 0));
    assert_eq!(
        sized.target,
        ShowTarget::Session {
            session_id: "s".into(),
            provider_id: Some("codex".into())
        }
    );
    for bad in [
        &["show"][..],
        &["show", "--source", "/p"],
        &["show", "--provider", "claude"],
        &[
            "show",
            "--session",
            "s",
            "--source",
            "/p",
            "--provider",
            "claude",
        ],
        &[
            "show",
            "--session",
            "s",
            "--provider",
            "a",
            "--provider",
            "b",
        ],
        &["show", "--session", ""],
        &["show", "--session", "s", "--around", "1", "--from", "1"],
        &["show", "--session", "s", "--around", "1", "--tail"],
        &["show", "--session", "s", "--from", "1", "--tail"],
        &["show", "--session", "s", "--offset", "1"],
        &["show", "--session", "s", "--from", "0", "-n", "0"],
        &["show", "--session", "s", "--tail", "-n", "0"],
        &["show", "--session", "s", "--tail=1"],
        &["show", "--session", "s", "--from", "x"],
        &["show", "--session", "s", "--around", "x"],
        &["show", "--session", "s", "--anchor", "missing-index"],
        &["show", "--session", "s", "--around", "0", "--anchor", ""],
        &["show", "--session", "s", "--around", "-1"],
        &["show", "--session", "s", "-n", "0"],
        &["show", "--session", "s", "--from", "1.5"],
        &["show", "--session", "s", "--match", ""],
        &["show", "--session", "s", "--match", "a", "--match", "b"],
        &["show", "--session", "s", "extra"],
        &["show", "--session", "s", "--limit", "5"],
        &["list", "--session", "s"],
        &["search", "q", "--around", "1"],
    ] {
        let error = parse(bad).expect_err(&format!("{bad:?} should be rejected"));
        assert_eq!(error.code.exit_code(), 2, "{bad:?}");
    }
    // 配 --around 时 -n 0 合法
    assert_eq!(
        show_args(&["show", "--session", "s", "--around", "1", "-n", "0"]).n,
        0
    );
    // --agent、--tools：默认没有、关；与两种指定会话的方式都能一起给
    assert_eq!((source.agent, source.tools), (None, false));
    let agent = show_args(&[
        "show",
        "--session",
        "s",
        "--agent",
        "workflows/wf/agent-1",
        "--tools",
    ]);
    assert_eq!(
        (agent.agent.as_deref(), agent.tools),
        (Some("workflows/wf/agent-1"), true)
    );
    let by_source = show_args(&[
        "show",
        "--provider",
        "claude",
        "--source",
        "/p/a.jsonl",
        "--agent=agent-1",
    ]);
    assert_eq!(by_source.agent.as_deref(), Some("agent-1"));
    for bad in [
        &["show", "--session", "s", "--agent", ""][..],
        &["show", "--session", "s", "--agent", " "],
        &["show", "--session", "s", "--agent", "a", "--agent", "b"],
        &["show", "--session", "s", "--agent"],
        &["show", "--session", "s", "--tools=1"],
        &["show", "--session", "s", "--tools", "--tools"],
        &["search", "q", "--tools"],
        &["search", "q", "--agent", "a"],
        &["list", "--agent", "a"],
    ] {
        let error = parse(bad).expect_err(&format!("{bad:?} should be rejected"));
        assert_eq!(error.code.exit_code(), 2, "{bad:?}");
    }
}

fn padded(before: usize, word: &str, total: usize) -> String {
    let mut text = "长".repeat(before);
    text.push_str(word);
    let rest = total - text.chars().count();
    text.push_str(&"尾".repeat(rest));
    text
}

#[test]
fn cut_centers_clamps_and_leaves_unmatched_text_intact() {
    use super::super::show::cut;

    let mid = padded(6_000, "needle", 10_000);
    let (shown, truncated, offset) = cut(&mid, 200, Some("needle"));
    assert!(truncated && shown.contains("needle") && shown.chars().count() == 200);
    assert_eq!(offset, Some(5_950));

    // 两端钳制：末尾贴尾，开头起点为 0 时省略 textOffset
    let tail = padded(9_990, "needle", 10_000);
    let (shown, truncated, offset) = cut(&tail, 200, Some("needle"));
    assert!(truncated && shown.ends_with('尾') && shown.chars().count() == 200);
    assert_eq!(offset, Some(9_800));

    let head = padded(10, "needle", 10_000);
    assert_eq!(cut(&head, 200, Some("needle")), cut(&head, 200, None));

    // 未命中、不截断(0)或超过全文长度时与不带 --match 一致
    for max in [200, 0, 20_000] {
        assert_eq!(cut(&mid, max, Some("absent")), cut(&mid, max, None));
    }
    assert_eq!(cut(&mid, 0, Some("needle")), cut(&mid, 0, None));
    assert_eq!(cut(&mid, 20_000, Some("needle")), cut(&mid, 20_000, None));
}

#[test]
#[serial]
fn match_output_matches_golden() {
    if skip() {
        return;
    }
    let fx = Fixture::new();
    add_delta(&fx);
    // 没有 lastActiveAt：精简档的 session 给 createdAt（另见 show.json 的说明）
    fx.edit_last(|meta| meta.last_active_at = None);
    fx.sync();
    let run = fx.run(&[
        "show",
        "--session",
        "delta",
        "--around",
        "6",
        "-n",
        "0",
        "--max-chars",
        "10",
        "--match",
        "LONG",
    ]);
    assert_eq!(run.code, 0, "{}", run.stdout);
    fx.assert_golden("show_match.json", &run);
    assert_eq!(run.json()["messages"][0]["textOffset"], 23);
}

#[test]
#[serial]
fn rfc3339_output_round_trips_through_time_filters() {
    if skip() {
        return;
    }
    let fx = Fixture::new();
    add_raw(
        &fx,
        "dup-b",
        "dup",
        DELTA_LAST_ACTIVE,
        &[user("dup", "from b", None)],
    );
    fx.sync();
    let search = fx.run(&["search", "from b", "--no-sync"]);
    assert_eq!(search.code, 0, "{}", search.stdout);
    let at = search.json()["hits"][0]["lastActiveAt"]
        .as_str()
        .unwrap()
        .to_string();
    assert_eq!(at, super::rfc3339_at_8(DELTA_LAST_ACTIVE));
    let window = fx.run(&["list", "--since", &at, "--until", &at]);
    assert_eq!(window.code, 0, "{}", window.stdout);
    assert!(window.json()["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .any(|session| session["lastActiveAt"] == at));
}

// ── `--tools`、中心消息总返回、`--agent`、精简档的 `resumeCommand`（召回补齐 spec「设计 6」）──

/// 只有工具调用的助手消息
fn tool_use(session_id: &str, id: &str, command: &str, description: &str) -> Value {
    assistant(
        session_id,
        json!([tool_use_block(id, command, description)]),
    )
}

fn tool_use_block(id: &str, command: &str, description: &str) -> Value {
    json!({
        "type": "tool_use",
        "id": id,
        "name": "Bash",
        "input": { "command": command, "description": description },
    })
}

/// 只有一个工具结果的用户消息
fn tool_result(session_id: &str, id: &str, text: &str, is_error: bool) -> Value {
    json!({
        "sessionId": session_id,
        "type": "user",
        "message": {
            "role": "user",
            "content": [{
                "type": "tool_result",
                "tool_use_id": id,
                "content": text,
                "is_error": is_error,
            }],
        },
    })
}

/// 七条消息：0、5、6 只有正文；1 既有正文又有工具调用；2 只有失败的工具结果（工具行，
/// `role` 为 `tool`）；3 只有工具调用（工具行，`role` 为 `assistant`）；4 只有成功的工具结果
/// （既无正文也无工具行）。不带 `--tools` 时可见的是 0、1、5、6，带时是 0、1、2、3、5、6
fn add_tooly(fx: &Fixture) -> PathBuf {
    add_raw(
        fx,
        "tooly",
        "tooly",
        DELTA_LAST_ACTIVE,
        &[
            user("tooly", "t0 please migrate the schema", None),
            assistant(
                "tooly",
                json!([
                    { "type": "text", "text": "t1 running the migration" },
                    tool_use_block(
                        "toolu_a",
                        "cargo run --bin migrate-step",
                        "run the schema migration",
                    ),
                ]),
            ),
            tool_result(
                "tooly",
                "toolu_a",
                "error: migrate-step failed, the index is locked",
                true,
            ),
            tool_use(
                "tooly",
                "toolu_b",
                "rm -f index.lock",
                "remove the stale lock",
            ),
            tool_result("tooly", "toolu_b", "", false),
            say("tooly", "t5 the migration finished"),
            user("tooly", "t6 thanks", None),
        ],
    )
}

/// 返回的每个元素的 `(messageIndex, in)`；正文元素没有 `in`
fn entries(run: &Run) -> Vec<(u64, Option<String>)> {
    run.json()["messages"]
        .as_array()
        .expect("messages")
        .iter()
        .map(|m| {
            (
                m["messageIndex"].as_u64().unwrap(),
                m.get("in").map(|scope| scope.as_str().unwrap().to_string()),
            )
        })
        .collect()
}

fn text_entry(index: u64) -> (u64, Option<String>) {
    (index, None)
}

fn tool_entry(index: u64) -> (u64, Option<String>) {
    (index, Some("tool".to_string()))
}

fn show_tooly<'a>(fx: &'a Fixture) -> impl Fn(&[&str]) -> Run + 'a {
    move |args: &[&str]| {
        let mut full = vec!["show", "--session", "tooly"];
        full.extend_from_slice(args);
        let run = fx.run(&full);
        assert_eq!(run.code, 0, "{args:?}: {}", run.stdout);
        run
    }
}

#[test]
#[serial]
fn show_always_returns_the_centre_message() {
    if skip() {
        return;
    }
    let fx = Fixture::new();
    add_tooly(&fx);
    fx.sync();
    let show = show_tooly(&fx);

    // 2 号只有工具行（失败的结果）：不带 --tools 也作为中心返回，邻居只有正文消息
    let run = show(&["--around", "2", "-n", "1"]);
    assert_eq!(entries(&run), [text_entry(1), tool_entry(2), text_entry(5)]);
    let doc = run.json();
    let centre = &doc["messages"][1];
    assert_eq!(centre["role"], "tool");
    assert_eq!(
        centre["text"],
        "[error] error: migrate-step failed, the index is locked"
    );
    // 中心不计入 totalMessages（按不带 --tools 的可见消息计）；nextFrom 照常
    assert_eq!(doc["totalMessages"], 4);
    assert_eq!(doc["nextFrom"], 6);
    // 正文邻居与本卡之前一样，不带工具行
    assert_eq!(doc["messages"][0]["text"], "t1 running the migration");

    // 带 --tools：邻居里也有工具行
    let tools = show(&["--around", "2", "-n", "1", "--tools"]);
    assert_eq!(
        entries(&tools),
        [text_entry(1), tool_entry(1), tool_entry(2), tool_entry(3)]
    );

    // 3 号只有工具调用：作为中心返回，role 是 assistant
    let call = show(&["--around", "3", "-n", "0"]);
    assert_eq!(entries(&call), [tool_entry(3)]);
    assert_eq!(call.json()["messages"][0]["role"], "assistant");
    assert_eq!(
        call.json()["messages"][0]["text"],
        "[Bash] rm -f index.lock (remove the stale lock)"
    );

    // 4 号既无正文也无工具行：保持现状，以它之后最近的可见消息为中心
    assert_eq!(
        entries(&show(&["--around", "4", "-n", "0"])),
        [text_entry(5)]
    );
    assert_eq!(
        entries(&show(&["--around", "4", "-n", "0", "--tools"])),
        [text_entry(5)]
    );
    // 中心是正文消息时只返回正文
    assert_eq!(
        entries(&show(&["--around", "1", "-n", "0"])),
        [text_entry(1)]
    );
}

#[test]
#[serial]
fn search_anchor_follows_a_moved_message_and_refuses_a_guess() {
    if skip() {
        return;
    }
    let fx = Fixture::new();
    let first = user("moving", "first question", None);
    let target = say("moving", "the silver finch is here");
    let file = add_raw(
        &fx,
        "moving",
        "moving",
        DELTA_LAST_ACTIVE,
        &[first.clone(), target.clone()],
    );
    fx.sync();
    let found = fx.run(&["search", "silver finch", "--no-sync"]).json();
    let snippet = &found["hits"][0]["snippets"][0];
    let index = snippet["messageIndex"].to_string();
    let anchor = snippet["anchor"].as_str().unwrap();
    let args = [
        "show",
        "--session",
        "moving",
        "--around",
        &index,
        "--anchor",
        anchor,
    ];
    let read = || fx.run(&args);
    let other = say("moving", "another silver finch");
    std::fs::write(&file, format!("{first}\n{target}\n{other}\n")).unwrap();
    assert_eq!(read().json()["anchorMessageIndex"], 1);
    std::fs::write(&file, format!("{first}\n{other}\n{target}\n")).unwrap();
    let moved = read().json();
    assert_eq!(moved["anchorMessageIndex"], 2);
    assert_eq!(moved["messages"][2]["text"], "the silver finch is here");
    let lines = fx.run(&[&args[..], &["--jsonl", "-n", "1"]].concat());
    let summary: Value = serde_json::from_str(lines.stdout.lines().last().unwrap()).unwrap();
    assert_eq!(summary["anchorMessageIndex"], 2);
    std::fs::write(&file, format!("{first}\n{other}\n{target}\n{target}\n")).unwrap();
    read().assert_error("not_found", 4);
    std::fs::write(&file, format!("{first}\n{other}\n")).unwrap();
    read().assert_error("not_found", 4);
}

#[test]
#[serial]
fn a_tool_search_anchor_reads_the_call_even_when_the_message_also_has_text() {
    if skip() {
        return;
    }
    let fx = Fixture::new();
    add_tooly(&fx);
    fx.sync();
    let found = fx
        .run(&["search", "cargo run", "--in", "tool", "--no-sync"])
        .json();
    let snippet = &found["hits"][0]["snippets"][0];
    assert_eq!(snippet["in"], "tool");
    let read = show_tooly(&fx)(&[
        "--around",
        &snippet["messageIndex"].to_string(),
        "--anchor",
        snippet["anchor"].as_str().unwrap(),
        "-n",
        "0",
    ]);
    assert_eq!(entries(&read), [text_entry(1), tool_entry(1)]);
    assert!(read.json()["messages"][1]["text"]
        .as_str()
        .unwrap()
        .contains("cargo run"));
}

#[test]
#[serial]
fn show_tools_counts_messages_not_entries() {
    if skip() {
        return;
    }
    let fx = Fixture::new();
    add_tooly(&fx);
    fx.sync();
    let show = show_tooly(&fx);

    fx.assert_golden(
        "show_tools.json",
        &show(&["--tools", "--around", "2", "-n", "1"]),
    );

    // 同一消息的正文+工具行作为 1 条消息计入 -n 与 totalMessages
    let one = show(&["--tools", "--from", "1", "-n", "1"]);
    assert_eq!(entries(&one), [text_entry(1), tool_entry(1)]);
    assert_eq!(one.json()["nextFrom"], 2);
    assert_eq!(one.json()["totalMessages"], 6);
    assert_eq!(show(&[]).json()["totalMessages"], 4);

    // 沿 nextFrom 翻到底不重不漏，--tail 同样按消息计
    let expected = [
        text_entry(0),
        text_entry(1),
        tool_entry(1),
        tool_entry(2),
        tool_entry(3),
        text_entry(5),
        text_entry(6),
    ];
    let mut seen = Vec::new();
    let mut from = 0;
    loop {
        let from_text = from.to_string();
        let page = show(&["--tools", "--from", &from_text, "-n", "2"]);
        seen.extend(entries(&page));
        match page.json().get("nextFrom") {
            Some(next) => from = next.as_u64().unwrap(),
            None => break,
        }
    }
    assert_eq!(seen, expected);
    assert_eq!(
        entries(&show(&["--tools", "--tail", "-n", "3"])),
        [tool_entry(3), text_entry(5), text_entry(6)]
    );
    assert_eq!(
        entries(&show(&[])),
        [text_entry(0), text_entry(1), text_entry(5), text_entry(6)]
    );
}

/// 子代理转录的一条记录（Claude 的 `isSidechain` 记录）
fn sidechain(session_id: &str, kind: &str, uuid: &str, text: &str) -> Value {
    json!({
        "type": kind,
        "isSidechain": true,
        "sessionId": session_id,
        "uuid": uuid,
        "timestamp": "2026-02-27T12:30:00Z",
        "message": {
            "role": kind,
            "id": format!("msg-{uuid}"),
            "content": [{ "type": "text", "text": text }],
        },
    })
}

/// 会话文件 `parent` 旁的子代理转录 `subagents/<agent>.jsonl`
fn write_subagent(parent: &std::path::Path, agent: &str, records: &[Value]) {
    let path = parent
        .with_extension("")
        .join("subagents")
        .join(format!("{agent}.jsonl"));
    std::fs::create_dir_all(path.parent().unwrap()).expect("subagent dir");
    let body: String = records.iter().map(|line| line.to_string() + "\n").collect();
    std::fs::write(path, body).expect("write subagent transcript");
}

#[test]
#[serial]
fn codex_child_follows_its_validated_parent_across_compression() {
    if skip() {
        return;
    }
    let fx = Fixture::new();
    let dir = fx.home.path().join(".codex/sessions");
    std::fs::create_dir_all(&dir).unwrap();
    let parent = dir.join("rollout-parent.jsonl");
    let child = dir.join("rollout-child.jsonl");
    let head = json!({"type":"session_meta","payload":{"id":"root","source":"cli"}});
    let spawn = json!({"type":"session_meta","payload":{"id":"child",
        "source":{"subagent":{"thread_spawn":{"parent_thread_id":"root"}}}}});
    let message = json!({"type":"response_item","payload":{"type":"message","role":"user","content":"child transcript"}});
    let data = format!("{head}\n");
    std::fs::write(&parent, &data).unwrap();
    std::fs::write(&child, format!("{spawn}\n{message}\n")).unwrap();
    let set_path = |path: &std::path::Path| {
        fx.edit_last(|session| {
            session.provider_id = "codex".into();
            session.session_id = "root".into();
            session.source_path = Some(path.to_string_lossy().into_owned());
        });
        fx.sync();
    };
    let read = |path: &std::path::Path| {
        fx.run(&[
            "show",
            "--provider",
            "codex",
            "--source",
            path.to_str().unwrap(),
            "--agent",
            "rollout-child",
        ])
    };
    set_path(&parent);
    let outside = fx.home.path().join("outside.jsonl");
    std::fs::write(&outside, &data).unwrap();
    read(&outside).assert_error("not_found", 4);
    assert_eq!(
        read(&parent).json()["messages"][0]["text"],
        "child transcript"
    );

    let compressed = parent.with_extension("jsonl.zst");
    std::fs::write(
        &compressed,
        zstd::stream::encode_all(data.as_bytes(), 1).unwrap(),
    )
    .unwrap();
    std::fs::remove_file(&parent).unwrap();
    assert_eq!(
        read(&parent).json()["messages"][0]["text"],
        "child transcript"
    );
    // 子文件不变，第二轮同步仍应更新它的父路径。
    set_path(&compressed);
    let found = fx
        .run(&[
            "search",
            "child transcript",
            "--in",
            "agent",
            "--full",
            "--no-sync",
        ])
        .json();
    assert_eq!(found["hits"][0]["sourcePath"], compressed.to_str().unwrap());
    assert_eq!(found["hits"][0]["sessionId"], "root");
}

#[test]
#[serial]
fn show_reads_a_subagent_transcript() {
    if skip() {
        return;
    }
    let fx = Fixture::new();
    let parent = add_raw(
        &fx,
        "pa",
        "pa",
        DELTA_LAST_ACTIVE,
        &[
            user("pa", "pa0 audit the callers", None),
            say("pa", "pa1 handing it to a subagent"),
        ],
    );
    write_subagent(
        &parent,
        "agent-x1",
        &[
            sidechain("pa", "user", "u1", "x0 list the callers"),
            sidechain("pa", "assistant", "a1", "x1 reading the sources"),
            sidechain("pa", "assistant", "a2", "x2 nothing yet"),
            sidechain(
                "pa",
                "assistant",
                "a3",
                "x3 the gizmo is called from open()",
            ),
        ],
    );
    write_subagent(
        &parent,
        "workflows/wf1/agent-x2",
        &[sidechain("pa", "user", "u9", "w0 a gizmo in a workflow")],
    );
    let parent = parent.to_string_lossy().into_owned();
    fx.sync();

    // 用搜索摘录里的 agent 与 messageIndex 去读
    let search = fx.run(&["search", "gizmo", "--in", "agent", "--no-sync"]);
    assert_eq!(search.code, 0, "{}", search.stdout);
    let doc = search.json();
    assert_eq!(doc["hits"][0]["sessionId"], "pa");
    let snippet = doc["hits"][0]["snippets"]
        .as_array()
        .unwrap()
        .iter()
        .find(|snippet| snippet["agent"] == "agent-x1")
        .unwrap_or_else(|| panic!("no excerpt from agent-x1: {}", search.stdout))
        .clone();
    let agent = snippet["agent"].as_str().unwrap().to_string();
    let index = snippet["messageIndex"].as_u64().unwrap();
    // 编号是那份转录里的：父会话只有两条消息
    assert_eq!(index, 3);
    let around = index.to_string();
    let run = fx.run(&[
        "show",
        "--session",
        "pa",
        "--agent",
        &agent,
        "--around",
        &around,
        "--anchor",
        snippet["anchor"].as_str().unwrap(),
        "-n",
        "0",
        "--match",
        "gizmo",
    ]);
    assert_eq!(run.code, 0, "{}", run.stdout);
    fx.assert_golden("show_agent.json", &run);
    let doc = run.json();
    assert_eq!(indexes(&run), [index]);
    assert!(doc["messages"][0]["text"]
        .as_str()
        .unwrap()
        .contains("gizmo"));
    assert_eq!(doc["session"]["sessionId"], "pa");
    assert_eq!(doc["agent"], agent.as_str());
    // 不带 --agent 的同一条命令读的是父会话：那里没有 3 号之后的消息
    fx.run(&["show", "--session", "pa", "--around", &around])
        .assert_error("not_found", 4);
    // 子代理转录没有工具行，--tools 没有效果
    let with_tools = fx.run(&[
        "show",
        "--session",
        "pa",
        "--agent",
        &agent,
        "--around",
        &around,
        "--anchor",
        snippet["anchor"].as_str().unwrap(),
        "-n",
        "0",
        "--match",
        "gizmo",
        "--tools",
    ]);
    assert_eq!(with_tools.stdout, run.stdout);
    // 按 --provider 加 --source（父会话）读到同样的消息
    let by_source = fx.run(&[
        "show",
        "--provider",
        "claude",
        "--source",
        &parent,
        "--agent",
        &agent,
        "--from",
        "0",
    ]);
    assert_eq!(by_source.code, 0, "{}", by_source.stdout);
    assert_eq!(indexes(&by_source), [0, 1, 2, 3]);
    assert_eq!(by_source.json()["session"]["sessionId"], "pa");
    assert_eq!(by_source.json()["agent"], agent.as_str());
    // 工作流里的子代理：agent 含 `/`
    let nested = fx.run(&[
        "show",
        "--session",
        "pa",
        "--agent",
        "workflows/wf1/agent-x2",
    ]);
    assert_eq!(nested.code, 0, "{}", nested.stdout);
    assert_eq!(
        nested.json()["messages"][0]["text"],
        "w0 a gizmo in a workflow"
    );

    // 不存在的、含 `..` 的、不像子代理转录的 agent：not_found，消息里不带路径
    for bad in [
        "agent-nope",
        "../pa",
        "../../-w-pa/pa",
        "workflows/../agent-x1",
        "workflows/wf1/../../agent-x1",
        "agent-x1/..",
        "pa",
        "/agent-x1",
    ] {
        let run = fx.run(&["show", "--session", "pa", "--agent", bad]);
        run.assert_error("not_found", 4);
        assert!(!run.stdout.contains(&parent), "{bad}: {}", run.stdout);
    }
    // 父会话找不到时照旧
    fx.run(&["show", "--session", "nope", "--agent", &agent])
        .assert_error("not_found", 4);
}

#[test]
#[serial]
fn show_session_falls_back_to_scan_when_new_session_is_not_in_saved_list() {
    if skip() {
        return;
    }
    let fx = Fixture::new();
    fx.sync();
    // 模拟 GUI 运行中（心跳新鲜），新产生的会话不在持久化 session_meta 里，
    // list --refresh 也不会写库；show --session 应自动只读扫描兜底，不再死循环
    fx.write_heartbeat();
    add_delta(&fx);
    let listed = fx.run(&["list", "--refresh"]);
    assert_eq!(listed.code, 0, "{}", listed.stdout);
    let shown = fx.run(&["show", "--session", "delta", "--around", "4", "-n", "0"]);
    assert_eq!(shown.code, 0, "{}", shown.stdout);
    assert_eq!(shown.json()["session"]["sessionId"], "delta");
    assert_eq!(shown.json()["messages"][0]["messageIndex"], 4);
}
