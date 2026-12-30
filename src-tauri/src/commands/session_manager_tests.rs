use super::*;
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};

#[test]
fn content_search_accepts_cancellation_before_its_first_poll() {
    let request_id = uuid::Uuid::new_v4().to_string();
    cancel_session_content_search(request_id.clone());
    let error = tauri::async_runtime::block_on(search_session_content(
        "的".into(),
        None,
        None,
        Some(request_id),
    ))
    .unwrap_err();
    assert_eq!(error, "Session content search cancelled");
}

#[test]
#[serial_test::serial]
fn borrowed_session_responses_preserve_the_json_and_channel_contract() {
    let _home = crate::commands::startup_tests::TestHome::new();
    let root = crate::config::get_claude_settings_path()
        .parent()
        .unwrap()
        .join("projects/runtime");
    std::fs::create_dir_all(&root).unwrap();
    let path = root.join("runtime.jsonl");
    let record = json!({"type":"user", "uuid":"u1", "sessionId":"runtime",
        "message":{"role":"user", "content":"你好\n\"quoted\" 😀"}});
    std::fs::write(&path, format!("{record}\n")).unwrap();
    let source = path.to_string_lossy().into_owned();
    let expected =
        serde_json::to_value(session_manager::load_messages("claude", &source).unwrap()).unwrap();
    assert_eq!(expected.as_array().unwrap().len(), 1);

    let response =
        tauri::async_runtime::block_on(get_session_messages("claude".into(), source.clone()))
            .unwrap();
    assert_eq!(response.deserialize::<Value>().unwrap(), expected);

    let chunks = Arc::new(Mutex::new(Vec::<Value>::new()));
    let received = Arc::clone(&chunks);
    let channel = Channel::new(move |body| {
        received
            .lock()
            .unwrap()
            .push(body.deserialize::<Value>().unwrap());
        Ok(())
    });
    tauri::async_runtime::block_on(stream_session_messages("claude".into(), source, channel))
        .unwrap();
    let chunks = chunks.lock().unwrap();
    assert_eq!(chunks.len(), 3);
    assert_eq!(chunks[0]["type"], "header");
    assert_eq!(chunks[0]["total"], 1);
    assert!(chunks[0]["parseMs"].is_number());
    assert_eq!(
        chunks[1],
        json!({"type":"messages", "start":0, "messages":expected})
    );
    assert_eq!(chunks[2]["type"], "done");
    assert!(chunks[2]["payloadBytes"].as_u64().unwrap() > 0);
}

#[test]
fn failed_session_stream_still_sends_an_error_packet() {
    let chunks = Arc::new(Mutex::new(Vec::<Value>::new()));
    let received = Arc::clone(&chunks);
    let channel = Channel::new(move |body| {
        received
            .lock()
            .unwrap()
            .push(body.deserialize::<Value>().unwrap());
        Ok(())
    });
    let error = tauri::async_runtime::block_on(stream_session_messages(
        "unknown".into(),
        "missing".into(),
        channel,
    ))
    .unwrap_err();
    assert_eq!(
        *chunks.lock().unwrap(),
        [json!({"type":"error", "message":error})]
    );
}

#[test]
fn resume_command_carries_the_global_proxy() {
    let http = "http://127.0.0.1:7890";
    assert_eq!(
        with_resume_proxy("claude --resume abc", Some(http)),
        "HTTPS_PROXY='http://127.0.0.1:7890' https_proxy='http://127.0.0.1:7890' \
         HTTP_PROXY='http://127.0.0.1:7890' http_proxy='http://127.0.0.1:7890' \
         NO_PROXY='localhost,127.0.0.1,::1' no_proxy='localhost,127.0.0.1,::1' claude --resume abc"
    );
    // agy (Go) takes SOCKS5 too and needs no NO_PROXY; Node clients skip a SOCKS-only proxy
    assert_eq!(
        with_resume_proxy("agy --conversation=x", Some("socks5h://127.0.0.1:1080")),
        "HTTPS_PROXY='socks5://127.0.0.1:1080' https_proxy='socks5://127.0.0.1:1080' \
         HTTP_PROXY='socks5://127.0.0.1:1080' http_proxy='socks5://127.0.0.1:1080' \
         agy --conversation=x"
    );
    assert_eq!(
        with_resume_proxy("codex resume x", Some("socks5://127.0.0.1:1080")),
        "codex resume x"
    );
    // No proxy, or one carrying credentials that would show in the terminal: unchanged
    assert_eq!(with_resume_proxy("codex resume x", None), "codex resume x");
    assert_eq!(
        with_resume_proxy("codex resume x", Some("http://user:secret@127.0.0.1:7890")),
        "codex resume x"
    );
}

#[test]
#[serial_test::serial]
fn persisted_session_list_mirrors_the_last_scan_and_never_writes() {
    if crate::config::sqlite_unsupported_in_temp_dir() {
        return;
    }
    let _home = crate::commands::startup_tests::TestHome::new();
    let index = session_manager::search::index_path();

    // 从未扫描过：返回空列表，也不建库
    let empty = tauri::async_runtime::block_on(list_persisted_sessions()).unwrap();
    assert!(empty.is_empty());
    assert!(!index.exists());

    let root = crate::config::get_claude_settings_path()
        .parent()
        .unwrap()
        .join("projects/persisted");
    std::fs::create_dir_all(&root).unwrap();
    let record = json!({"type":"user", "uuid":"u1", "sessionId":"persisted",
        "cwd":"/work/persisted", "timestamp":"2026-06-15T04:00:00Z",
        "message":{"role":"user", "content":"上次的会话"}});
    std::fs::write(root.join("persisted.jsonl"), format!("{record}\n")).unwrap();

    // 真实扫描后快照在后台写，等它写完，读到的是同一份列表
    let scanned = tauri::async_runtime::block_on(list_sessions()).unwrap();
    assert!(scanned
        .iter()
        .any(|s| s.provider_id == "claude" && s.session_id == "persisted"));
    session_manager::meta::wait_for_app_snapshots();
    let persisted = tauri::async_runtime::block_on(list_persisted_sessions()).unwrap();
    let by_key = |sessions: &[session_manager::SessionMeta]| {
        let mut values: Vec<Value> = sessions
            .iter()
            .map(|s| serde_json::to_value(s).unwrap())
            .collect();
        values.sort_by_key(|v| format!("{}\u{0}{}", v["providerId"], v["sourcePath"]));
        values
    };
    assert_eq!(by_key(&persisted), by_key(&scanned));

    // 格式版本更高的库：报错（前端不显示占位），且读取不改动库文件
    let newer = session_manager::search::INDEX_VERSION + 1;
    rusqlite::Connection::open(&index)
        .unwrap()
        .pragma_update(None, "user_version", newer)
        .unwrap();
    let before = std::fs::read(&index).unwrap();
    let error = tauri::async_runtime::block_on(list_persisted_sessions()).unwrap_err();
    assert!(error.contains(&newer.to_string()), "{error}");
    assert_eq!(std::fs::read(&index).unwrap(), before);

    // 高版本库上调用 check_index_format 返回 Newer，clear_session_index 友好返回 Ok(false) 不报错
    assert!(matches!(
        session_manager::search::check_index_format(),
        Err(session_manager::search::IndexError::Newer { found, .. }) if found == newer
    ));
    let cleared = tauri::async_runtime::block_on(clear_session_index()).unwrap();
    assert!(!cleared);
    assert_eq!(std::fs::read(&index).unwrap(), before);
}

#[test]
#[serial_test::serial]
fn delete_session_removes_its_row_from_persisted_session_meta() {
    if crate::config::sqlite_unsupported_in_temp_dir() {
        return;
    }
    let _home = crate::commands::startup_tests::TestHome::new();
    let root = crate::config::get_claude_settings_path()
        .parent()
        .unwrap()
        .join("projects/del-meta");
    std::fs::create_dir_all(&root).unwrap();
    let file = root.join("del-meta.jsonl");
    let record = json!({"type":"user", "uuid":"u1", "sessionId":"del-meta",
        "cwd":"/work/del", "timestamp":"2026-06-15T04:00:00Z",
        "message":{"role":"user", "content":"即将删除的会话"}});
    std::fs::write(&file, format!("{record}\n")).unwrap();

    let scanned = tauri::async_runtime::block_on(list_sessions()).unwrap();
    // 界面原样传回扫描得到的路径；自己拼的在 Windows 上会混用分隔符，和存下的不是同一个字符串
    let source_path = scanned
        .into_iter()
        .find(|s| s.session_id == "del-meta")
        .and_then(|s| s.source_path)
        .unwrap();
    session_manager::meta::wait_for_app_snapshots();

    let deleted = tauri::async_runtime::block_on(delete_session(
        "claude".into(),
        "del-meta".into(),
        source_path,
    ))
    .unwrap();
    assert!(deleted);

    let persisted = tauri::async_runtime::block_on(list_persisted_sessions()).unwrap();
    assert!(
        !persisted.iter().any(|s| s.session_id == "del-meta"),
        "deleted session must not linger in session_meta"
    );
}
