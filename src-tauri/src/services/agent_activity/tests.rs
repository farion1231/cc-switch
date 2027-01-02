use std::io::Write;

use serde_json::{json, Value};

use super::*;

/// 临时目录里的一份 Claude / Codex 日志，和一个内存库。
struct Fixture {
    dir: tempfile::TempDir,
    db: Database,
}

impl Fixture {
    fn new() -> Self {
        Self {
            dir: tempfile::tempdir().unwrap(),
            db: Database::memory().unwrap(),
        }
    }

    fn claude(&self, session: &str) -> PathBuf {
        self.dir
            .path()
            .join(format!("claude/projects/demo/{session}.jsonl"))
    }

    fn codex(&self, name: &str) -> PathBuf {
        self.dir
            .path()
            .join(format!("codex/sessions/2026/12/01/rollout-{name}.jsonl"))
    }

    fn scan(&self) {
        let sources = [
            Source {
                app: AppType::Claude,
                files: claude_files(&self.dir.path().join("claude/projects")),
                parse: claude::process_line,
            },
            Source {
                app: AppType::Codex,
                files: codex_files(&self.dir.path().join("codex")),
                parse: codex::process_line,
            },
        ];
        scan_sources(&self.db, &sources).unwrap();
    }

    /// `[总次数, 成功, 失败]`
    fn counts(&self, kind: &str) -> [i64; 3] {
        let summary = self.db.get_agent_activity_summary(None, None).unwrap();
        let total = summary.totals.iter().find(|t| t.kind == kind).unwrap();
        [total.total, total.succeeded, total.failed]
    }

    fn rows(&self) -> Vec<(String, String, String, String, i64)> {
        let conn = self.db.conn.lock().unwrap();
        let mut stmt = conn
            .prepare(
                "SELECT date, app_type, kind, name, total FROM agent_activity_daily
                 ORDER BY date, app_type, kind, name",
            )
            .unwrap();
        let rows = stmt
            .query_map([], |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                ))
            })
            .unwrap();
        rows.collect::<Result<_, _>>().unwrap()
    }
}

fn append(path: &Path, text: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let mut file = File::options()
        .create(true)
        .append(true)
        .open(path)
        .unwrap();
    file.write_all(text.as_bytes()).unwrap();
}

fn write_lines(path: &Path, lines: &[Value]) {
    append(
        path,
        &lines.iter().map(|l| format!("{l}\n")).collect::<String>(),
    );
}

fn claude_call(id: &str, name: &str, input: Value) -> Value {
    json!({
        "type": "assistant", "timestamp": "2026-12-01T12:00:00Z", "sessionId": "s1",
        "message": { "id": format!("msg_{id}"), "role": "assistant", "content": [
            { "type": "tool_use", "id": id, "name": name, "input": input }
        ]},
    })
}

fn bash(id: &str, command: &str) -> Value {
    claude_call(id, "Bash", json!({ "command": command }))
}

fn claude_result(id: &str, is_error: bool) -> Value {
    json!({
        "type": "user", "timestamp": "2026-12-01T12:00:05Z", "sessionId": "s1",
        "message": { "role": "user", "content": [
            { "type": "tool_result", "tool_use_id": id, "is_error": is_error, "content": "output" }
        ]},
    })
}

fn codex_line(ty: &str, payload: Value) -> Value {
    json!({ "timestamp": "2026-12-01T12:00:00Z", "type": ty, "payload": payload })
}

fn codex_exec(call_id: &str, command: &str) -> Value {
    let arguments = json!({ "cmd": command }).to_string();
    codex_line(
        "response_item",
        json!({ "type": "function_call", "name": "exec_command", "arguments": arguments, "call_id": call_id }),
    )
}

fn codex_output(call_id: &str, output: &str) -> Value {
    codex_line(
        "response_item",
        json!({ "type": "function_call_output", "call_id": call_id, "output": output }),
    )
}

fn codex_script(call_id: &str, input: &str) -> Value {
    codex_line(
        "response_item",
        json!({ "type": "custom_tool_call", "call_id": call_id, "name": "exec", "input": input }),
    )
}

fn codex_command_item(id: &str, command: &str, exit_code: i64) -> Value {
    let status = if exit_code == 0 {
        "completed"
    } else {
        "failed"
    };
    codex_line(
        "event_msg",
        json!({ "type": "item_completed", "turn_id": "t1", "item": {
            "type": "CommandExecution", "id": id, "command": ["/bin/zsh", "-lc", command],
            "source": "unified_exec_startup", "status": status, "exit_code": exit_code,
        }}),
    )
}

fn turn_complete() -> Value {
    codex_line("event_msg", json!({ "type": "task_complete" }))
}

#[test]
fn claude_calls_are_counted_by_kind_with_their_outcome() {
    let fx = Fixture::new();
    let mut background = claude_result("t_bg", false);
    background["toolUseResult"] = json!({ "backgroundTaskId": "b1" });
    let mut launched = claude_result("t_agent", false);
    launched["toolUseResult"] = json!({ "status": "async_launched" });
    write_lines(
        &fx.claude("a"),
        &[
            bash("t_ls", "ls"),
            claude_result("t_ls", false),
            bash("t_test", "cargo test"),
            claude_result("t_test", true),
            bash("t_commit", "git add -A && git commit -m 'feat: x'"),
            claude_result("t_commit", false),
            bash("t_bg", "pnpm dev"),
            background,
            claude_call(
                "t_mcp",
                "mcp__linear__get_issue",
                json!({ "command": { "a": 1 } }),
            ),
            claude_result("t_mcp", false),
            claude_call("t_skill", "Skill", json!({ "skill": "/pdf" })),
            claude_result("t_skill", false),
            claude_call("t_agent", "Agent", json!({ "prompt": "go" })),
            launched,
            claude_call("t_read", "Read", json!({ "file_path": "/a" })),
            claude_result("t_read", false),
        ],
    );
    // 请求存档行带着同一批调用，不能再算
    write_lines(
        &fx.claude("a"),
        &[
            json!({ "type": "api-request-blob", "timestamp": "2026-12-01T12:00:00Z",
            "message": bash("t_ls", "ls")["message"] }),
        ],
    );
    fx.scan();

    assert_eq!(fx.counts("command"), [4, 2, 1]);
    assert_eq!(fx.counts("git_commit"), [1, 1, 0]);
    assert_eq!(fx.counts("build_test"), [1, 0, 1]);
    assert_eq!(fx.counts("mcp"), [1, 1, 0]);
    assert_eq!(fx.counts("skill"), [1, 1, 0]);
    assert_eq!(fx.counts("subagent"), [1, 0, 0]);
    let named: Vec<_> = fx
        .rows()
        .into_iter()
        .filter(|row| !row.3.is_empty())
        .map(|row| (row.2, row.3))
        .collect();
    assert_eq!(
        named,
        [
            ("mcp".into(), "linear".into()),
            ("skill".into(), "pdf".into())
        ]
    );
}

#[test]
fn rescanning_and_resumed_copies_do_not_change_the_counts() {
    let fx = Fixture::new();
    let history = [
        bash("t1", "cargo test"),
        claude_result("t1", false),
        bash("t2", "ls"),
    ];
    write_lines(&fx.claude("a"), &history);
    fx.scan();
    let first = fx.rows();
    fx.scan();
    assert_eq!(fx.rows(), first);

    // 续聊：旧消息换了 sessionId 抄进新文件，接着才有 t2 的结果和新的调用
    let mut copied = history.to_vec();
    for line in &mut copied {
        line["sessionId"] = json!("s2");
    }
    write_lines(&fx.claude("b"), &copied);
    fx.scan();
    assert_eq!(fx.rows(), first);
    write_lines(
        &fx.claude("b"),
        &[claude_result("t2", true), bash("t3", "pwd")],
    );
    fx.scan();
    assert_eq!(fx.counts("command"), [3, 1, 1]);

    // 游标全丢了从头再扫，也不重复计数
    fx.db
        .conn
        .lock()
        .unwrap()
        .execute("DELETE FROM agent_activity_sync", [])
        .unwrap();
    fx.scan();
    assert_eq!(fx.counts("command"), [3, 1, 1]);
}

/// 有的供应商每个会话都从 `Bash:0` 编号，不同会话的调用不能当成同一次。
#[test]
fn sequential_call_ids_are_counted_per_session() {
    let fx = Fixture::new();
    for session in ["a", "b"] {
        let mut call = bash("Bash:0", "ls");
        call["message"]["id"] = json!(format!("msg_{session}"));
        write_lines(&fx.claude(session), &[call, claude_result("Bash:0", false)]);
        write_lines(
            &fx.codex(session),
            &[
                codex_line("session_meta", json!({ "id": format!("thread-{session}") })),
                codex_exec("exec_command:0", "ls"),
                codex_output("exec_command:0", "Process exited with code 0\nOutput:\n"),
            ],
        );
    }
    fx.scan();
    assert_eq!(fx.counts("command"), [4, 4, 0]);
}

#[test]
fn half_written_line_is_counted_once_it_is_complete() {
    let fx = Fixture::new();
    let path = fx.claude("a");
    write_lines(&path, &[bash("t1", "ls")]);
    let line = format!("{}\n", bash("t2", "cargo build"));
    let (head, tail) = line.split_at(line.len() / 2);
    append(&path, head);
    fx.scan();
    assert_eq!(fx.counts("command"), [1, 0, 0]);

    append(&path, tail);
    fx.scan();
    assert_eq!(fx.counts("command"), [2, 0, 0]);
    assert_eq!(fx.counts("build_test"), [1, 0, 0]);
}

#[test]
fn truncated_or_rewritten_file_is_read_again_without_double_counting() {
    let fx = Fixture::new();
    let path = fx.claude("a");
    write_lines(
        &path,
        &[bash("t1", "ls"), bash("t2", "ls"), bash("t3", "ls")],
    );
    fx.scan();

    fs::remove_file(&path).unwrap();
    write_lines(&path, &[bash("t1", "ls"), bash("t4", "ls")]);
    fx.scan();
    assert_eq!(fx.counts("command"), [4, 0, 0]);

    // 改写后比原来长：只看大小发现不了
    fs::remove_file(&path).unwrap();
    write_lines(&path, &["t5", "t6", "t1", "t4"].map(|id| bash(id, "ls")));
    fx.scan();
    assert_eq!(fx.counts("command"), [6, 0, 0]);
}

#[test]
fn result_arriving_in_a_later_scan_completes_the_earlier_call() {
    let fx = Fixture::new();
    write_lines(
        &fx.claude("a"),
        &[bash("t1", "git commit -m x"), bash("t2", "cargo test")],
    );
    write_lines(&fx.codex("a"), &[codex_exec("call_a", "cargo test")]);
    fx.scan();
    assert_eq!(fx.counts("command"), [3, 0, 0]);

    write_lines(
        &fx.claude("a"),
        &[claude_result("t2", true), claude_result("t1", false)],
    );
    write_lines(
        &fx.codex("a"),
        &[codex_output(
            "call_a",
            "Wall time: 1 seconds\nProcess exited with code 101\nOutput:\n",
        )],
    );
    fx.scan();
    assert_eq!(fx.counts("command"), [3, 1, 2]);
    assert_eq!(fx.counts("git_commit"), [1, 1, 0]);
    assert_eq!(fx.counts("build_test"), [2, 0, 2]);
}

/// 新版 Codex 把命令放在脚本里跑，成败在结构化项里；一次调用不能按脚本和结构化项各算一遍。
#[test]
fn codex_structured_items_are_the_source_for_scripted_calls() {
    let fx = Fixture::new();
    let script = codex_script(
        "call_s",
        r#"await tools.exec_command({cmd:"git status"}); await tools.exec_command({cmd:"cargo test"})"#,
    );
    write_lines(
        &fx.codex("2026-12-01-parent"),
        &[
            codex_line("session_meta", json!({ "id": "parent" })),
            script.clone(),
            codex_command_item("exec-1", "git status", 0),
            codex_command_item("exec-2", "cargo test", 101),
            codex_line(
                "event_msg",
                json!({ "type": "item_completed", "item": { "type": "McpToolCall", "id": "exec-3",
                    "server": "my.server", "tool": "t", "status": "completed" } }),
            ),
            codex_line(
                "response_item",
                json!({ "type": "function_call", "namespace": "collaboration", "name": "spawn_agent",
                    "arguments": "{}", "call_id": "call_spawn" }),
            ),
            turn_complete(),
        ],
    );
    // 分叉出的会话抄进了父会话的脚本，但没有结构化项
    write_lines(
        &fx.codex("2026-12-02-child"),
        &[
            codex_line("session_meta", json!({ "id": "child" })),
            script,
            turn_complete(),
        ],
    );
    fx.scan();
    assert_eq!(fx.counts("command"), [2, 1, 1]);
    assert_eq!(fx.counts("build_test"), [1, 0, 1]);
    assert_eq!(fx.counts("mcp"), [1, 1, 0]);
    assert_eq!(fx.counts("subagent"), [1, 0, 0]);
    assert!(fx.rows().iter().any(|row| row.3 == "my_server"));
}

#[test]
fn codex_logs_without_structured_items_fall_back_to_the_script_text() {
    let fx = Fixture::new();
    write_lines(
        &fx.codex("old"),
        &[
            codex_script(
                "call_s",
                r#"await tools.exec_command({cmd:"cargo test"}); await tools.mcp__docs__search({})"#,
            ),
            turn_complete(),
        ],
    );
    fx.scan();
    assert_eq!(fx.counts("command"), [1, 0, 0]);
    assert_eq!(fx.counts("build_test"), [1, 0, 0]);
    assert_eq!(fx.counts("mcp"), [1, 0, 0]);
}

/// 命令先返回「还在运行」，结束后才由结构化项给出退出码；用户自己敲的命令不算。
#[test]
fn codex_item_settles_a_call_whose_output_had_no_exit_code() {
    let fx = Fixture::new();
    let mut by_user = codex_command_item("user-1", "ls", 0);
    by_user["payload"]["item"]["source"] = json!("user_shell");
    write_lines(
        &fx.codex("a"),
        &[
            codex_exec("call_a", "cargo build"),
            codex_output("call_a", "Process running with session ID 1\nOutput:\n"),
            turn_complete(),
        ],
    );
    fx.scan();
    assert_eq!(fx.counts("build_test"), [1, 0, 0]);
    write_lines(
        &fx.codex("a"),
        &[codex_command_item("call_a", "cargo build", 0), by_user],
    );
    fx.scan();
    assert_eq!(fx.counts("build_test"), [1, 1, 0]);
    assert_eq!(fx.counts("command"), [1, 1, 0]);
}

/// Codex 把旧会话压缩成 `.jsonl.zst` 后仍是同一份日志。
#[test]
fn compressed_codex_log_is_the_same_log() {
    let fx = Fixture::new();
    let path = fx.codex("a");
    write_lines(&path, &[codex_exec("call_a", "ls")]);
    fx.scan();
    let packed = zstd::encode_all(fs::read(&path).unwrap().as_slice(), 3).unwrap();
    fs::write(path.with_extension("jsonl.zst"), packed).unwrap();
    fs::remove_file(&path).unwrap();
    fx.scan();
    assert_eq!(fx.counts("command"), [1, 0, 0]);

    // 只有压缩形态的日志也读得到
    let other =
        zstd::encode_all(format!("{}\n", codex_exec("call_b", "ls")).as_bytes(), 3).unwrap();
    fs::write(fx.codex("b").with_extension("jsonl.zst"), other).unwrap();
    fx.scan();
    assert_eq!(fx.counts("command"), [2, 0, 0]);
}

/// 库里只有类别、名称和次数。游标表存日志自身的路径，其余列也不能带出内容。
#[test]
fn command_text_never_reaches_the_database() {
    let fx = Fixture::new();
    let secret = "SECRET-MARKER";
    write_lines(
        &fx.claude("a"),
        &[
            bash("t1", &format!("git commit -m '{secret}'")),
            claude_call("t2", "mcp__docs__search", json!({ "query": secret })),
            claude_call(
                "t3",
                "Skill",
                json!({ "skill": format!("{secret} with a sentence") }),
            ),
            claude_call("t4", "Agent", json!({ "prompt": secret })),
        ],
    );
    write_lines(
        &fx.codex("a"),
        &[
            codex_exec("call_a", &format!("echo {secret}")),
            codex_script(
                "call_s",
                &format!(r#"exec_command({{cmd:"echo {secret}"}})"#),
            ),
        ],
    );
    fx.scan();
    assert_eq!(fx.counts("command")[0], 2);
    let dump = fx.db.export_sql_string().unwrap();
    assert!(dump.contains("agent_activity_daily"));
    assert!(dump.contains("git_commit"));
    assert!(!dump.contains(secret));
}

#[test]
fn unreadable_lines_and_files_are_skipped() {
    let fx = Fixture::new();
    append(
        &fx.claude("a"),
        "{\"type\":\"assistant\",\"tool_use\"\n\n{\"type\":\"assistant\",\"message\":{\"content\":\"\\\"tool_use\\\"\"}}\n",
    );
    write_lines(&fx.claude("a"), &[bash("t1", "ls")]);
    fs::create_dir_all(fx.claude("directory")).unwrap();
    fx.scan();
    assert_eq!(fx.counts("command"), [1, 0, 0]);
}

/// 大文件分多次提交，提交边界上的结果仍能对上调用。
#[test]
fn large_file_is_committed_in_batches() {
    let fx = Fixture::new();
    let calls = COMMIT_BATCH + 7;
    let lines: Vec<Value> = (0..calls)
        .flat_map(|i| {
            [
                bash(&format!("t{i}"), "ls"),
                claude_result(&format!("t{i}"), false),
            ]
        })
        .collect();
    write_lines(&fx.claude("a"), &lines);
    fx.scan();
    assert_eq!(fx.counts("command"), [calls as i64, calls as i64, 0]);
}

#[test]
#[serial_test::serial]
fn sync_reads_only_enabled_apps_and_respects_the_usage_switch() {
    let home = crate::test_support::TestHome::new();
    assert!(crate::config::get_claude_config_dir().starts_with(home.path()));
    assert!(crate::codex_config::get_codex_config_dir().starts_with(home.path()));
    let fx = Fixture::new();
    write_lines(
        &home.path().join(".claude/projects/demo/a.jsonl"),
        &[bash("t1", "ls")],
    );
    write_lines(
        &home
            .path()
            .join(".codex/sessions/2026/12/01/rollout-a.jsonl"),
        &[codex_exec("call_a", "ls")],
    );

    let _apps = crate::scope::enable_only_for_test(&[AppType::Claude]);
    {
        let _usage_off = crate::scope::disable_features_for_test(&[Feature::Usage]);
        sync(&fx.db);
        assert_eq!(fx.rows(), []);
    }
    sync(&fx.db);
    let apps: Vec<_> = fx.rows().into_iter().map(|row| row.1).collect();
    assert_eq!(apps, ["claude"]);
}

#[test]
fn summary_covers_only_the_requested_days() {
    let fx = Fixture::new();
    fx.db
        .conn
        .lock()
        .unwrap()
        .execute_batch(
            "INSERT INTO agent_activity_daily VALUES
                ('2025-12-31', 'claude', 'command', '', 9, 9, 0),
                ('2026-01-01', 'claude', 'command', '', 5, 3, 1),
                ('2026-12-31', 'codex', 'command', '', 2, 1, 1),
                ('2026-06-01', 'claude', 'mcp', 'linear', 3, 3, 0),
                ('2026-06-02', 'codex', 'mcp', 'linear', 1, 1, 0),
                ('2026-06-02', 'codex', 'mcp', 'docs', 1, 0, 1),
                ('2026-06-01', 'claude', 'skill', 'pdf', 1, 1, 0),
                ('2026-06-02', 'claude', 'skill', 'pdf', 1, 0, 0),
                ('2026-06-01', 'claude', 'skill', 'docx', 3, 3, 0),
                ('2026-06-01', 'claude', 'skill', 'typo', 1, 0, 1),
                ('2027-01-01', 'claude', 'command', '', 7, 7, 0);",
        )
        .unwrap();
    let at = |year, month, day, hour| {
        let time = Local.with_ymd_and_hms(year, month, day, hour, 59, 59);
        Some(time.unwrap().timestamp())
    };
    let year = fx
        .db
        .get_agent_activity_summary(at(2026, 1, 1, 0), at(2026, 12, 31, 23))
        .unwrap();
    // 前端按这些字段名读取。scanning 是进程级的标记，同一进程里别的测试正在扫描时会是 true
    let mut fields = serde_json::to_value(&year).unwrap();
    assert!(fields["scanning"].is_boolean());
    fields["scanning"] = json!(false);
    assert_eq!(
        fields,
        json!({
            "from": "2026-01-01",
            "totals": [
                { "kind": "command", "total": 7, "succeeded": 4, "failed": 2 },
                { "kind": "git_commit", "total": 0, "succeeded": 0, "failed": 0 },
                { "kind": "build_test", "total": 0, "succeeded": 0, "failed": 0 },
                { "kind": "mcp", "total": 5, "succeeded": 4, "failed": 1 },
                { "kind": "skill", "total": 6, "succeeded": 4, "failed": 1 },
                { "kind": "subagent", "total": 0, "succeeded": 0, "failed": 0 },
            ],
            "mcpServers": 2, "mcpTotal": 5, "skills": 2, "skillsUsedOnceOrTwice": 1,
            "scanning": false,
        })
    );
    let empty = fx
        .db
        .get_agent_activity_summary(at(2024, 1, 1, 0), at(2024, 12, 31, 23))
        .unwrap();
    assert_eq!((empty.from, empty.mcp_total, empty.skills), (None, 0, 0));
}

/// 活动数据只属于本机：不进同步包，也不会被别的设备的同步包清掉。
#[test]
fn activity_stays_on_this_device_during_cloud_sync() {
    let fx = Fixture::new();
    write_lines(&fx.claude("a"), &[bash("t1", "ls")]);
    fx.scan();
    let payload = fx.db.export_sql_string_for_sync().unwrap();
    assert!(!payload.contains("INSERT INTO \"agent_activity"));

    let remote = Database::memory()
        .unwrap()
        .export_sql_string_for_sync()
        .unwrap();
    fx.db.import_sql_string_for_sync(&remote).unwrap();
    fx.scan();
    assert_eq!(fx.counts("command"), [1, 0, 0]);
}
