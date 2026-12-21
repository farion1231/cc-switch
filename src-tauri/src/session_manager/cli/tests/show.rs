//! `show` 的测试：窗口与分页、截断、两种 4 号退出码、golden、不依赖正文索引，以及
//! `sync` → `search` → `show --around` 的端到端用例。
//!
//! 夹具会话 `delta` 是手写的 Claude 会话文件，里面夹了一条只有工具调用的助手消息
//! （不是可见消息），所以原始序号与可见序号不一样；重新生成 golden 的方法见上一层模块的说明。

use std::path::PathBuf;

use serde_json::{json, Value};
use serial_test::serial;

use super::super::args::{self, Command, ParseContext, Parsed, ShowTarget};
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
    let doc = run.json();
    assert_eq!(doc["session"]["sessionId"], "delta");
    assert_eq!(doc["session"]["sessionRecords"], 2);
    assert_eq!(doc["totalMessages"], 6);
    assert_eq!(indexes(&run), [1, 3, 4]);
    assert_eq!(doc["messages"][1]["ts"], 1_772_193_600_000_i64);
    assert!(doc["messages"][0].get("ts").is_none());

    let full = fx.run(&[&["--full"][..], &by_source[..], &window[..]].concat());
    assert_eq!(full.code, 0, "{}", full.stdout);
    fx.assert_golden("show_full.json", &full);
    assert_eq!(full.json()["messages"], doc["messages"]);

    let jsonl = fx.run(&[
        "show",
        "--jsonl",
        "--provider",
        "claude",
        "--source",
        &delta,
        "--offset",
        "4",
        "-n",
        "1",
    ]);
    assert_eq!(jsonl.code, 0, "{}", jsonl.stdout);
    fx.assert_golden("show.jsonl", &jsonl);
    let lines: Vec<Value> = jsonl
        .stdout
        .lines()
        .map(|line| serde_json::from_str(line).expect("each line is JSON"))
        .collect();
    assert_eq!(lines.len(), 2);
    assert_eq!(lines[0]["messageIndex"], 5);
    assert_eq!(lines[1]["totalMessages"], 6);
    assert_eq!(lines[1]["nextOffset"], 5);
    assert_eq!(lines[1]["schemaVersion"], 2);
    assert!(lines[1].get("messages").is_none());
}

#[test]
#[serial]
fn around_window_narrows_at_the_start_and_the_end_of_the_session() {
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
    // 开头：前面不够，窗口收窄
    assert_eq!(indexes(&show(&["--around", "0", "-n", "2"])), [0, 1, 3]);
    // 结尾：后面不够
    assert_eq!(indexes(&show(&["--around", "6", "-n", "2"])), [4, 5, 6]);
    // 默认 -n 是 3；窗口两侧按可见消息计数，不按原始序号
    assert_eq!(indexes(&show(&["--around", "4"])), [0, 1, 3, 4, 5, 6]);
    // -n 0 只取中心
    assert_eq!(indexes(&show(&["--around", "4", "-n", "0"])), [4]);
    // 窗口比会话还大
    assert_eq!(
        indexes(&show(&["--around", "3", "-n", "50"])),
        [0, 1, 3, 4, 5, 6]
    );
    // 指向不可见的 2 号：以它之后最近的可见消息（3 号）为中心
    assert_eq!(indexes(&show(&["--around", "2", "-n", "1"])), [1, 3, 4]);
    // 配 --around 时不分页
    assert!(show(&["--around", "3"]).json().get("nextOffset").is_none());
    // 之后没有可见消息
    let beyond = fx.run(&["show", "--session", "delta", "--around", "7"]);
    beyond.assert_error("not_found", 4);
}

#[test]
#[serial]
fn offset_pages_over_visible_messages_and_reports_next_offset() {
    if skip() {
        return;
    }
    let fx = Fixture::new();
    add_delta(&fx);
    fx.sync();
    let page = |offset: &str| {
        let run = fx.run(&["show", "--session", "delta", "--offset", offset, "-n", "4"]);
        assert_eq!(run.code, 0, "{}", run.stdout);
        run
    };
    let first = page("0");
    assert_eq!(indexes(&first), [0, 1, 3, 4]);
    assert_eq!(first.json()["nextOffset"], 4);
    assert_eq!(first.json()["totalMessages"], 6);
    // 把 nextOffset 原样接上，最后一页没有 nextOffset
    let second = page("4");
    assert_eq!(indexes(&second), [5, 6]);
    assert!(second.json().get("nextOffset").is_none());
    // 恰好取完也没有 nextOffset；越过末尾得到空页
    let exact = fx.run(&["show", "--session", "delta", "--offset", "2", "-n", "4"]);
    assert_eq!(indexes(&exact), [3, 4, 5, 6]);
    assert!(exact.json().get("nextOffset").is_none());
    let past = page("60");
    assert!(indexes(&past).is_empty());
    assert!(past.json().get("nextOffset").is_none());
    assert_eq!(past.json()["totalMessages"], 6);
    // 默认一页 20 条
    let all = fx.run(&["show", "--session", "delta"]);
    assert_eq!(indexes(&all), [0, 1, 3, 4, 5, 6]);
}

#[test]
#[serial]
fn max_chars_truncates_each_message_and_marks_it() {
    if skip() {
        return;
    }
    let fx = Fixture::new();
    add_delta(&fx);
    add_raw(
        &fx,
        "zh",
        "zh",
        DELTA_LAST_ACTIVE - 1,
        &[user("zh", "跑马灯会话索引优化", None)],
    );
    fx.sync();
    let one = |session: &str, max: &str| {
        let args = [
            "show",
            "--session",
            session,
            "--offset",
            "0",
            "-n",
            "1",
            "--max-chars",
            max,
        ];
        let run = fx.run(&args);
        assert_eq!(run.code, 0, "{}", run.stdout);
        run.json()["messages"][0].clone()
    };
    // 按字符数截断，不是字节数
    let cut = one("zh", "3");
    assert_eq!(cut["text"], "跑马灯");
    assert_eq!(cut["truncated"], true);
    // 恰好等于长度：不算截断
    let exact = one("zh", "9");
    assert_eq!(exact["text"], "跑马灯会话索引优化");
    assert_eq!(exact["truncated"], false);
    // 0 不截断；默认 4000 对短消息也不截断
    assert_eq!(one("zh", "0")["truncated"], false);
    let default = fx.run(&["show", "--session", "zh"]);
    assert_eq!(default.json()["messages"][0]["truncated"], false);
    // 每条消息各自截断
    let run = fx.run(&["show", "--session", "delta", "--max-chars", "10"]);
    let texts: Vec<(String, bool)> = run.json()["messages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| {
            (
                m["text"].as_str().unwrap().to_string(),
                m["truncated"].as_bool().unwrap(),
            )
        })
        .collect();
    assert_eq!(texts[0], ("d0 first q".to_string(), true));
    assert_eq!(texts[1], ("d1 first a".to_string(), true));
    assert_eq!(texts[5].0, "d6 the fin");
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
                "lastActiveAt": DELTA_LAST_ACTIVE,
            },
            {
                "providerId": "claude",
                "sourcePath": older,
                "title": "Session dup-a",
                "lastActiveAt": DELTA_LAST_ACTIVE - 1,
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
        "--offset",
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
        (source.around, source.n, source.offset, source.max_chars),
        (None, 20, 0, 4000)
    );
    let around = show_args(&["show", "--session", "s", "--around", "7"]);
    assert_eq!((around.around, around.n), (Some(7), 3));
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
        &["show", "--session", "s", "--around", "1", "--offset", "1"],
        &["show", "--session", "s", "--around", "x"],
        &["show", "--session", "s", "--around", "-1"],
        &["show", "--session", "s", "-n", "0"],
        &["show", "--session", "s", "--offset", "1.5"],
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
}

#[test]
#[serial]
fn long_messages_are_not_cut_at_the_index_limit() {
    if skip() {
        return;
    }
    let fx = Fixture::new();
    let long = "长".repeat(25_000);
    add_raw(
        &fx,
        "long",
        "long",
        DELTA_LAST_ACTIVE,
        &[user("long", &long, None)],
    );
    fx.sync();
    let run = |max: &str| {
        let run = fx.run(&["show", "--session", "long", "--max-chars", max]);
        assert_eq!(run.code, 0, "{}", run.stdout);
        run.json()["messages"][0].clone()
    };
    let full = run("0");
    assert_eq!(full["text"].as_str().unwrap().chars().count(), 25_000);
    assert_eq!(full["truncated"], false);
    let cut = run("100");
    assert_eq!(cut["text"].as_str().unwrap().chars().count(), 100);
    assert_eq!(cut["truncated"], true);
}

/// 一条长消息，`word` 在第 `at` 个字符处；返回 `show` 的第一条消息
fn show_long(fx: &Fixture, extra: &[&str]) -> Run {
    let mut args = vec!["show", "--session", "m", "--around", "0", "-n", "0"];
    args.extend_from_slice(extra);
    let run = fx.run(&args);
    assert_eq!(run.code, 0, "{}", run.stdout);
    run
}

fn long_fixture(text: &str) -> Fixture {
    let fx = Fixture::new();
    add_raw(&fx, "m", "m", DELTA_LAST_ACTIVE, &[user("m", text, None)]);
    fx.sync();
    fx
}

fn padded(before: usize, word: &str, total: usize) -> String {
    let mut text = "长".repeat(before);
    text.push_str(word);
    let rest = total - text.chars().count();
    text.push_str(&"尾".repeat(rest));
    text
}

#[test]
#[serial]
fn match_moves_the_window_to_the_hit() {
    if skip() {
        return;
    }
    let text = padded(6000, "needle", 10_000);
    let fx = long_fixture(&text);
    let run = show_long(&fx, &["--max-chars", "200", "--match", "needle"]);
    let message = run.json()["messages"][0].clone();
    let shown = message["text"].as_str().unwrap();
    assert!(shown.contains("needle"));
    assert_eq!(shown.chars().count(), 200);
    assert_eq!(message["truncated"], true);
    assert_eq!(message["textOffset"], 5950);

    // 不带 --match 时从开头取，没有 textOffset
    let plain = show_long(&fx, &["--max-chars", "200"]);
    let plain_message = plain.json()["messages"][0].clone();
    assert!(plain_message.get("textOffset").is_none());
    assert!(!plain_message["text"].as_str().unwrap().contains("needle"));
}

#[test]
#[serial]
fn match_window_is_clamped_to_both_ends() {
    if skip() {
        return;
    }
    // 靠近末尾：窗口贴着末尾
    let fx = long_fixture(&padded(9_990, "needle", 10_000));
    let message =
        show_long(&fx, &["--max-chars", "200", "--match", "needle"]).json()["messages"][0].clone();
    assert_eq!(message["textOffset"], 9_800);
    assert!(message["text"].as_str().unwrap().ends_with('尾'));
    assert_eq!(message["text"].as_str().unwrap().chars().count(), 200);
    assert_eq!(message["truncated"], true);

    // 靠近开头：起点为 0，省略 textOffset，与不带 --match 逐字节相同
    let fx = long_fixture(&padded(10, "needle", 10_000));
    let with = show_long(&fx, &["--max-chars", "200", "--match", "needle"]);
    let without = show_long(&fx, &["--max-chars", "200"]);
    assert!(with.json()["messages"][0].get("textOffset").is_none());
    assert_eq!(with.stdout, without.stdout);
}

#[test]
#[serial]
fn match_folds_case_and_handles_non_ascii_text() {
    if skip() {
        return;
    }
    for (before, word, query) in [
        (3_000, "BEGIN IMMEDIATE", "begin immediate"),
        (3_000, "关键词", "关键词"),
        (3_000, "TARGET", "target"),
    ] {
        let text = padded(before, word, 6_000);
        let fx = long_fixture(&text);
        let run = show_long(&fx, &["--max-chars", "100", "--match", query]);
        let message = run.json()["messages"][0].clone();
        let shown = message["text"].as_str().unwrap();
        assert!(shown.contains(word), "{word}");
        assert!(text.contains(shown));
        assert_eq!(message["textOffset"], before - 25);
    }
    // 含 İ 的原文：小写展开不影响按原文字符计的偏移
    let mut text = "İ".repeat(3_000);
    text.push_str("target");
    text.push_str(&"İ".repeat(3_000));
    let fx = long_fixture(&text);
    let message =
        show_long(&fx, &["--max-chars", "100", "--match", "target"]).json()["messages"][0].clone();
    let shown = message["text"].as_str().unwrap();
    assert!(shown.contains("target"));
    assert!(text.contains(shown));
    assert_eq!(message["textOffset"], 2_975);
}

#[test]
#[serial]
fn match_without_hit_or_cut_leaves_the_output_unchanged() {
    if skip() {
        return;
    }
    let fx = long_fixture(&padded(6000, "needle", 10_000));
    for max in ["200", "0", "20000"] {
        let with = show_long(&fx, &["--max-chars", max, "--match", "absent"]);
        let without = show_long(&fx, &["--max-chars", max]);
        assert_eq!(with.stdout, without.stdout, "max {max}");
    }
    // 消息不超过上限时，即使有匹配也不变
    let with = show_long(&fx, &["--max-chars", "20000", "--match", "needle"]);
    let without = show_long(&fx, &["--max-chars", "20000"]);
    assert_eq!(with.stdout, without.stdout);
    let with0 = show_long(&fx, &["--max-chars", "0", "--match", "needle"]);
    let without0 = show_long(&fx, &["--max-chars", "0"]);
    assert_eq!(with0.stdout, without0.stdout);
}

#[test]
#[serial]
fn match_applies_to_every_returned_message() {
    if skip() {
        return;
    }
    let fx = Fixture::new();
    let a = padded(500, "needle", 2_000);
    let b = padded(800, "Needle", 2_000);
    add_raw(
        &fx,
        "m",
        "m",
        DELTA_LAST_ACTIVE,
        &[user("m", &a, None), say("m", &b)],
    );
    fx.sync();
    let run = fx.run(&[
        "show",
        "--session",
        "m",
        "--max-chars",
        "100",
        "--match",
        "needle",
    ]);
    assert_eq!(run.code, 0, "{}", run.stdout);
    let doc = run.json();
    assert_eq!(doc["messages"][0]["textOffset"], 475);
    assert_eq!(doc["messages"][1]["textOffset"], 775);
    assert_eq!(doc["messages"].as_array().unwrap().len(), 2);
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
fn empty_match_is_a_usage_error() {
    if skip() {
        return;
    }
    let fx = Fixture::new();
    add_delta(&fx);
    fx.sync();
    let run = fx.run(&["show", "--session", "delta", "--match", ""]);
    assert_eq!(run.code, 2);
    assert_eq!(run.error_code(), "usage");
}
