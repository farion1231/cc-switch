//! `show` 的测试：窗口与分页、截断、两种 4 号退出码、golden、不依赖正文索引，以及
//! `sync` → `search` → `show --around` 的端到端用例。
//!
//! 夹具会话 `delta` 是手写的 Claude 会话文件，里面夹了一条只有工具调用的助手消息
//! （不是可见消息），所以原始序号与可见序号不一样；重新生成 golden 的方法见上一层模块的说明。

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
    let doc = run.json();
    assert_eq!(doc["session"]["sessionId"], "delta");
    assert_eq!(doc["session"]["sessionRecords"], 2);
    assert_eq!(doc["totalMessages"], 6);
    assert_eq!(indexes(&run), [1, 3, 4]);
    assert_eq!(
        doc["messages"][1]["ts"],
        super::rfc3339_at_8(1_772_193_600_000_i64)
    );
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
        "--from",
        "5",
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
    assert_eq!(lines[1]["nextFrom"], 6);
    assert_eq!(lines[1]["schemaVersion"], 2);
    assert!(lines[1].get("messages").is_none());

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
    assert_eq!(indexes(&tail), [5, 6]);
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
    // 窗口之后没有可见消息时没有 nextFrom
    assert!(show(&["--around", "3"]).json().get("nextFrom").is_none());
    // 之后没有可见消息
    let beyond = fx.run(&["show", "--session", "delta", "--around", "7"]);
    beyond.assert_error("not_found", 4);
}

#[test]
#[serial]
fn show_pages_by_message_index() {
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
    // 2 号是隐藏消息：前两条可见消息是 0、1，下一条可见消息的序号是 3，不是 2
    let first = show(&["--from", "0", "-n", "2"]);
    assert_eq!(indexes(&first), [0, 1]);
    assert_eq!(first.json()["nextFrom"], 3);
    assert_eq!(first.json()["totalMessages"], 6);
    // 沿 nextFrom 读到底，拼起来等于全部可见消息，最后一次没有 nextFrom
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
    // 从隐藏消息起：取它之后第一条可见消息
    assert_eq!(indexes(&show(&["--from", "2", "-n", "1"])), [3]);
    // 恰好取完没有 nextFrom
    let exact = show(&["--from", "3", "-n", "4"]);
    assert_eq!(indexes(&exact), [3, 4, 5, 6]);
    assert!(exact.json().get("nextFrom").is_none());
    // 超过末尾：空 messages、退出码 0、没有 nextFrom
    let past = show(&["--from", "60"]);
    assert!(indexes(&past).is_empty());
    assert!(past.json().get("nextFrom").is_none());
    assert_eq!(past.json()["totalMessages"], 6);
    // 不给选取方式等同 --from 0
    assert_eq!(indexes(&show(&[])), [0, 1, 3, 4, 5, 6]);
    // --tail：最后 n 条；比会话长时取全部
    let tail = show(&["--tail", "-n", "2"]);
    assert_eq!(indexes(&tail), [5, 6]);
    assert!(tail.json().get("nextFrom").is_none());
    assert_eq!(indexes(&show(&["--tail", "-n", "50"])), [0, 1, 3, 4, 5, 6]);
    // --around 的窗口之后还有消息时带 nextFrom
    let around = show(&["--around", "3", "-n", "1"]);
    assert_eq!(indexes(&around), [1, 3, 4]);
    assert_eq!(around.json()["nextFrom"], 5);
}

#[test]
#[serial]
fn show_defaults_are_ten_messages_of_two_thousand_characters() {
    if skip() {
        return;
    }
    let fx = Fixture::new();
    let long = "x".repeat(2_500);
    let mut records = Vec::new();
    for i in 0..12 {
        records.push(user("ten", &format!("q{i} {long}"), None));
        records.push(assistant(
            "ten",
            json!([{ "type": "tool_use", "id": format!("t{i}"), "name": "Read", "input": {} }]),
        ));
    }
    add_raw(&fx, "ten", "ten", DELTA_LAST_ACTIVE, &records);
    fx.sync();
    // 24 条原始消息里 12 条可见（偶数序号），messageIndex 大于 totalMessages
    for extra in [&[][..], &["--from", "0"][..], &["--tail"][..]] {
        let mut args = vec!["show", "--session", "ten"];
        args.extend_from_slice(extra);
        let run = fx.run(&args);
        assert_eq!(run.code, 0, "{}", run.stdout);
        let doc = run.json();
        let messages = doc["messages"].as_array().unwrap();
        assert_eq!(messages.len(), 10, "{extra:?}");
        assert_eq!(doc["totalMessages"], 12);
        for message in messages {
            assert_eq!(message["text"].as_str().unwrap().chars().count(), 2_000);
            assert_eq!(message["truncated"], true);
        }
    }
    let default = fx.run(&["show", "--session", "ten"]);
    assert_eq!(default.json()["nextFrom"], 20);
    assert_eq!(indexes(&default).last(), Some(&18));
    let tail = fx.run(&["show", "--session", "ten", "--tail"]);
    assert_eq!(indexes(&tail).first(), Some(&4));
    assert!(tail.json()["totalMessages"].as_u64().unwrap() < 22);
    // 被截断的消息用 --around -n 0 --max-chars 0 取全文
    let full = fx.run(&[
        "show",
        "--session",
        "ten",
        "--around",
        "20",
        "-n",
        "0",
        "--max-chars",
        "0",
    ]);
    assert_eq!(
        full.json()["messages"][0]["text"].as_str().unwrap().len(),
        2_500 + 4
    );
}

#[test]
#[serial]
fn show_selection_options_are_exclusive() {
    if skip() {
        return;
    }
    let fx = Fixture::new();
    add_delta(&fx);
    fx.sync();
    let base = ["show", "--session", "delta"];
    let usage = |extra: &[&str]| {
        let run = fx.run(&[&base[..], extra].concat());
        run.assert_error("usage", 2);
    };
    usage(&["--around", "1", "--from", "1"]);
    usage(&["--around", "1", "--tail"]);
    usage(&["--from", "1", "--tail"]);
    usage(&["--around", "1", "--from", "1", "--tail"]);
    usage(&["--offset", "1"]);
    usage(&["--from", "0", "-n", "0"]);
    usage(&["--tail", "-n", "0"]);
    usage(&["-n", "0"]);
    let around = fx.run(&[&base[..], &["--around", "3", "-n", "0"][..]].concat());
    assert_eq!(around.code, 0, "{}", around.stdout);
    assert_eq!(indexes(&around), [3]);
    // list 的 --offset 不受影响
    assert_eq!(fx.run(&["list", "--offset", "1"]).code, 0);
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
            "--from",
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
    assert_eq!((around.select, around.n), (ShowSelect::Around(7), 3));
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

#[test]
#[serial]
fn times_are_rfc3339_with_the_local_offset() {
    if skip() {
        return;
    }
    let shape = regex::Regex::new(r"^\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d\+08:00$").unwrap();
    let is_time = |value: &Value| value.as_str().is_some_and(|text| shape.is_match(text));
    let fx = Fixture::new();
    add_delta(&fx);
    add_raw(
        &fx,
        "dup-a",
        "dup",
        DELTA_LAST_ACTIVE - 1,
        &[user("dup", "from a", None)],
    );
    add_raw(
        &fx,
        "dup-b",
        "dup",
        DELTA_LAST_ACTIVE,
        &[user("dup", "from b", None)],
    );

    // list：会话对象的 createdAt / lastActiveAt 与 scannedAt（`--refresh` 一定带它）
    let list = fx.run(&["list", "--full", "--refresh"]);
    assert_eq!(list.code, 0, "{}", list.stdout);
    let doc = list.json();
    assert!(is_time(&doc["scannedAt"]), "{doc}");
    for session in doc["sessions"].as_array().unwrap() {
        assert!(is_time(&session["createdAt"]), "{session}");
        assert!(is_time(&session["lastActiveAt"]), "{session}");
    }

    fx.sync();
    // search：命中的会话对象与 syncedAt；lastActiveAt 原样传给 --since / --until 能选中该会话
    let search = fx.run(&["search", "from b", "--no-sync"]);
    assert_eq!(search.code, 0, "{}", search.stdout);
    let doc = search.json();
    assert!(is_time(&doc["syncedAt"]), "{doc}");
    let hit = &doc["hits"][0];
    assert!(is_time(&hit["lastActiveAt"]), "{hit}");
    let at = hit["lastActiveAt"].as_str().unwrap();
    assert_eq!(at, super::rfc3339_at_8(DELTA_LAST_ACTIVE));
    let window = fx.run(&["list", "--since", at, "--until", at]);
    assert_eq!(window.code, 0, "{}", window.stdout);
    assert!(
        window.json()["sessions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|session| session["lastActiveAt"] == at),
        "{}",
        window.stdout
    );

    // show：messages[].ts
    let show = fx.run(&["show", "--session", "delta", "--full"]);
    assert_eq!(show.code, 0, "{}", show.stdout);
    let doc = show.json();
    assert!(is_time(&doc["session"]["createdAt"]), "{doc}");
    let stamps: Vec<&Value> = doc["messages"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|message| message.get("ts"))
        .collect();
    assert!(!stamps.is_empty());
    assert!(stamps.iter().all(|ts| is_time(ts)), "{doc}");

    // error.candidates[].lastActiveAt
    let ambiguous = fx.run(&["show", "--session", "dup"]);
    ambiguous.assert_error("ambiguous_session", 4);
    let doc = ambiguous.json();
    let candidates = doc["error"]["candidates"].as_array().unwrap();
    assert_eq!(candidates.len(), 2);
    assert!(
        candidates.iter().all(|c| is_time(&c["lastActiveAt"])),
        "{doc}"
    );
}
