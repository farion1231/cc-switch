use super::*;
use std::io::Write;
use std::process::{Command, Stdio};

const CMD: &str = "'/home/u/.cc-switch/hooks/cc-switch-grok-desktop-usage.sh'";

fn written(edit: Edit) -> Value {
    match edit {
        Edit::Write(text) => serde_json::from_str(&text).unwrap(),
        other => panic!("expected a write, got {other:?}"),
    }
}

/// 空的 `hooks` 列表是给 Grok CLI 看的，见模块说明。
fn entry() -> Value {
    json!({ "command": CMD, "timeout": TIMEOUT_SECS, "hooks": [] })
}

#[test]
fn installs_into_a_missing_file_and_removes_it_again() {
    let created = plan_edit("", CMD, true).unwrap();
    let Edit::Write(text) = &created else {
        panic!("{created:?}")
    };
    assert_eq!(plan_edit(text, CMD, true).unwrap(), Edit::Keep);
    assert_eq!(plan_edit(text, CMD, false).unwrap(), Edit::Delete);
    assert_eq!(
        written(created),
        json!({ "version": 1, "hooks": { "stop": [entry()] } })
    );
    assert_eq!(plan_edit("", CMD, false).unwrap(), Edit::Keep);
}

#[test]
fn leaves_the_users_own_hooks_alone() {
    let user = json!({
        "version": 1,
        "custom": true,
        "hooks": {
            "beforeShellExecution": [{ "command": "./guard.sh", "failClosed": true }],
            "stop": [{ "command": "./notify.sh" }]
        }
    });
    let installed = written(plan_edit(&user.to_string(), CMD, true).unwrap());
    assert_eq!(
        installed["hooks"]["stop"],
        json!([{ "command": "./notify.sh" }, entry()])
    );
    assert_eq!(
        written(plan_edit(&installed.to_string(), CMD, false).unwrap()),
        user
    );
    // 没有我们的条目：关掉时一个字节都不改，哪怕文件读不懂
    assert_eq!(
        plan_edit(&user.to_string(), CMD, false).unwrap(),
        Edit::Keep
    );
    assert_eq!(plan_edit("{ broken", CMD, false).unwrap(), Edit::Keep);
}

#[test]
fn replaces_an_outdated_or_duplicated_entry_in_place() {
    let old = json!({ "version": 1, "hooks": { "stop": [
        { "command": "'/old/home/.cc-switch/hooks/cc-switch-grok-desktop-usage.sh'" },
        { "command": "./notify.sh" },
        entry()
    ]}});
    assert_eq!(
        written(plan_edit(&old.to_string(), CMD, true).unwrap())["hooks"]["stop"],
        json!([entry(), { "command": "./notify.sh" }])
    );
}

#[test]
fn refuses_files_it_cannot_edit_safely() {
    for text in [
        "{ broken",
        "[]",
        "{\n  // mine\n  \"version\": 1, \"hooks\": {}\n}",
        r#"{"hooks":{}}"#,
        r#"{"version":0,"hooks":{}}"#,
        r#"{"version":1,"hooks":[]}"#,
        r#"{"version":1,"hooks":{"stop":{}}}"#,
        r#"{"version":1,"hooks":{"stop":[{"hooks":[{"type":"command","command":"x"}]}]}}"#,
    ] {
        assert!(plan_edit(text, CMD, true).is_err(), "{text}");
    }
}

/// 按桌面端的方式执行命令：类 Unix 上把数据用 heredoc 接在命令末尾，Windows 上在 PowerShell
/// 里用管道传。
fn run_hook(script: &Path, payload: &str) -> (Option<i32>, String) {
    let command = command_for(script);
    let mut shell = if cfg!(windows) {
        let mut shell = Command::new("powershell");
        shell.args(["-NoProfile", "-NonInteractive", "-Command"]);
        shell.arg(format!("$input | & {{ $input | {command} }}"));
        shell
    } else {
        let mut shell = Command::new("sh");
        shell.arg("-c").arg(format!(
            "{command} <<'CURSOR_HOOK_EOF'\n{payload}\nCURSOR_HOOK_EOF"
        ));
        shell
    };
    let mut child = shell
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    if cfg!(windows) {
        stdin.write_all(payload.as_bytes()).unwrap();
    }
    drop(stdin);
    let output = child.wait_with_output().unwrap();
    let stdout = String::from_utf8(output.stdout).unwrap();
    (output.status.code(), stdout.trim().to_string())
}

#[test]
fn script_records_only_usage_fields_and_always_answers_with_an_empty_object() {
    // 路径里有空格和单引号也要能跑
    let home = tempfile::tempdir().unwrap();
    let dir = home.path().join("it's a home");
    let script = dir.join(format!("{SCRIPT_STEM}.{}", SCRIPT.0));
    install_script(&script).unwrap();
    let queue = dir.join("grok-desktop-usage.jsonl");

    let turn = json!({
        "conversation_id": "c-1", "generation_id": "g-1", "model": "grok-4.7",
        "model_id": "grok-4.7",
        "model_params": [{ "id": "context", "value": "256k" }, { "id": "reasoning_effort", "value": "high" }],
        "status": "completed", "loop_count": 0,
        "input_tokens": 26955, "output_tokens": 100,
        "cache_read_tokens": 7936, "cache_write_tokens": 0,
        "session_id": "c-1", "hook_event_name": "stop", "cursor_version": "3.36.4",
        "workspace_roots": ["/secret/\"input_tokens\": 5/dir"],
        "user_email": "secret@example.com", "transcript_path": "/secret/t.jsonl"
    });
    let answer = (Some(0), "{}".to_string());
    assert_eq!(run_hook(&script, &turn.to_string()), answer);
    // 桌面端也可能给带缩进的 JSON
    let pretty = serde_json::to_string_pretty(&turn).unwrap();
    assert_eq!(run_hook(&script, &pretty), answer);
    // 没有 token（Grok CLI）或根本不是 JSON：什么都不记
    let mut without_tokens = turn.clone();
    without_tokens
        .as_object_mut()
        .unwrap()
        .shift_remove("input_tokens");
    assert_eq!(run_hook(&script, &without_tokens.to_string()), answer);
    assert_eq!(run_hook(&script, "not json"), answer);

    let text = fs::read_to_string(&queue).unwrap();
    assert!(!text.contains("secret"), "{text}");
    let rows: Vec<Value> = text
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(rows.len(), 2, "{text}");
    for mut row in rows {
        let at = row.as_object_mut().unwrap().remove("at").unwrap();
        assert!((chrono::Utc::now().timestamp() - at.as_i64().unwrap()).abs() < 60);
        assert_eq!(
            row,
            json!({
                "input_tokens": 26955, "output_tokens": 100,
                "conversation_id": "c-1", "generation_id": "g-1",
                "cache_read_tokens": 7936, "cache_write_tokens": 0, "loop_count": 0,
                "model": "grok-4.7", "status": "completed", "reasoning_effort": "high"
            })
        );
    }

    // CC Switch 不在了也不会一直长下去
    fs::write(&queue, vec![b'\n'; 5 * 1024 * 1024]).unwrap();
    assert_eq!(run_hook(&script, &turn.to_string()), answer);
    assert_eq!(fs::metadata(&queue).unwrap().len(), 5 * 1024 * 1024);

    // 脚本没了：退出码不能是 2（hook 的「拦截」码），也不能输出桌面端会照做的 JSON。
    // Windows 上退出码是 0，输出的是 PowerShell 的版权横幅
    fs::remove_file(&script).unwrap();
    let (code, stdout) = run_hook(&script, &turn.to_string());
    assert_ne!(code, Some(2));
    assert!(serde_json::from_str::<Value>(&stdout).is_err(), "{stdout}");
}
