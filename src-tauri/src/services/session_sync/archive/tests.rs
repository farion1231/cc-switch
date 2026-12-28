use super::*;
use serde_json::json;

const ID: &str = "123e4567-e89b-12d3-a456-426614174000";

fn archive(provider: &str) -> SessionArchive {
    SessionArchive {
        version: 1,
        provider_id: provider.into(),
        session_id: ID.into(),
        title: Some("Portable conversation".into()),
        project_dir: r"C:\work\project".into(),
        created_at: 1,
        records: if provider == "codex" {
            vec![
                json!({"type":"session_meta","payload":{"id":ID,"cwd":r"C:\work\project","model_provider":"source-provider"}}),
                json!({"type":"response_item","payload":{"arguments":r#"{"path":"C:\\work\\project\\src\\main.rs"}"#}}),
            ]
        } else {
            vec![
                json!({"type":"user","sessionId":ID,"cwd":r"C:\work\project","message":{"role":"user","content":"Continue here"}}),
            ]
        },
        agents: BTreeMap::new(),
    }
}

#[test]
fn codex_restore_forks_and_relocates_without_touching_existing_history() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("codex");
    let project = temp.path().join("project");
    fs::create_dir_all(&project).unwrap();
    fs::create_dir_all(home.join("sessions")).unwrap();
    let existing = home.join("sessions/original.jsonl");
    fs::write(&existing, b"existing history\n").unwrap();
    let restored = restore_into(
        archive("codex"),
        &project,
        &home,
        Some("destination-provider"),
    )
    .unwrap();
    let raw = fs::read_to_string(&restored).unwrap();
    let records: Vec<Value> = raw
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_ne!(records[0]["payload"]["id"], ID);
    assert_eq!(
        records[0]["payload"]["model_provider"],
        "destination-provider"
    );
    assert_eq!(records[0]["payload"]["cwd"], project.to_str().unwrap());
    let args: Value =
        serde_json::from_str(records[1]["payload"]["arguments"].as_str().unwrap()).unwrap();
    assert_eq!(args["path"], format!("{}/src/main.rs", project.display()));
    assert_eq!(fs::read(existing).unwrap(), b"existing history\n");
    let again = restore_into(
        archive("codex"),
        &project,
        &home,
        Some("destination-provider"),
    )
    .unwrap();
    assert_ne!(restored, again);
    assert_eq!(fs::read_to_string(restored).unwrap(), raw);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            fs::metadata(again).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }
}

#[test]
fn claude_restore_includes_agents_and_new_session_identity() {
    let temp = tempfile::tempdir().unwrap();
    let project = temp.path().join("project");
    fs::create_dir_all(&project).unwrap();
    let root = temp.path().canonicalize().unwrap();
    let source = root.join(format!("{ID}.jsonl"));
    let agents = root.join(ID).join("subagents");
    fs::create_dir_all(&agents).unwrap();
    let records = [
        json!({"type":"assistant","sessionId":ID,"cwd":"/original"}),
        json!({"type":"relocated","sessionId":ID,"relocatedCwd":"/worktree"}),
        json!({"type":"user","sessionId":ID,"message":{"role":"user",
            "content":"<local-command-stdout>Changed directory</local-command-stdout>"}}),
    ];
    write_records(&File::create(&source).unwrap(), &records).unwrap();
    let agent = json!({"sessionId":ID,"parentSessionId":ID,"cwd":"/worktree","type":"assistant"});
    fs::write(agents.join("agent-worker.jsonl"), format!("{agent}\n")).unwrap();
    let meta = claude::scan_session_file(&source).unwrap().unwrap();
    let original = capture_file(&meta, &source).unwrap();
    assert_eq!(original.project_dir, "/worktree");
    let modified = fs::metadata(&source).unwrap().modified().unwrap();
    let modified = modified.duration_since(std::time::UNIX_EPOCH).unwrap();
    assert_eq!(original.created_at, modified.as_millis() as i64);
    let restored = restore_into(original, &project, &temp.path().join("claude"), None).unwrap();
    let path = Path::new(&restored);
    let meta = claude::scan_session_file(path).unwrap().unwrap();
    let id = meta.session_id.as_str();
    assert_ne!(id, ID);
    assert_eq!(meta.project_dir.as_deref(), project.to_str());
    assert_eq!(path.file_stem().unwrap(), id);
    let agent = path
        .parent()
        .unwrap()
        .join(id)
        .join("subagents/agent-worker.jsonl");
    let record: Value = serde_json::from_str(fs::read_to_string(agent).unwrap().trim()).unwrap();
    assert_eq!(record["sessionId"], id);
    assert_eq!(record["parentSessionId"], id);
    assert_eq!(record["cwd"], project.to_str().unwrap());
}

#[test]
fn capture_waits_for_each_claude_sidechain_to_finish() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let source = root.join(format!("{ID}.jsonl"));
    let agents = root.join(ID).join("subagents");
    fs::create_dir_all(&agents).unwrap();
    let main = [
        json!({"type":"assistant","sessionId":ID,"cwd":"/work","message":{"stop_reason":"end_turn"}}),
        json!({"type":"user","isSidechain":true,"message":{"content":"Inline history"}}),
    ];
    write_records(&File::create(&source).unwrap(), &main).unwrap();
    let meta = claude::scan_session_file(&source).unwrap().unwrap();
    let history = [
        json!({"type":"user","isSidechain":true,"message":{"content":"Check files"}}),
        json!({"type":"assistant","isSidechain":true,"message":{"stop_reason":"tool_use",
            "content":[{"type":"tool_use","id":"read"}]}}),
        json!({"type":"user","isSidechain":true,"message":{"content":[{"type":"tool_result","tool_use_id":"read"}]}}),
        json!({"type":"assistant","isSidechain":true,"apiBlockIndex":0,
            "message":{"id":"reply","stop_reason":null,"content":[{"type":"thinking"}]}}),
        json!({"type":"assistant","isSidechain":true,"apiBlockIndex":1,
            "message":{"id":"reply","stop_reason":"end_turn","content":[{"type":"text","text":"Done"}]}}),
    ];
    write_records(
        &File::create(agents.join("agent-done.jsonl")).unwrap(),
        &history,
    )
    .unwrap();
    let worker = agents.join("agent-worker.jsonl");
    for end in 1..=history.len() {
        write_records(&File::create(&worker).unwrap(), &history[..end]).unwrap();
        let result = capture_file(&meta, &source);
        if end < history.len() {
            assert!(
                matches!(result, Err(e) if e.contains("subagent")),
                "record {end}"
            );
        } else {
            assert_eq!(result.unwrap().agents["agent-worker.jsonl"], history);
        }
    }
}

#[test]
fn claude_turn_boundaries_do_not_leave_old_tools_pending() {
    let mut records = vec![json!({"type":"assistant","isSidechain":true,
        "message":{"content":[{"type":"tool_use","id":"pending"}]}})];
    assert!(claude_busy(&records));
    records.push(
        json!({"type":"user","isSidechain":true,"message":{"content":[
        {"type":"text","text":"[Request interrupted by user for tool use]"}]}}),
    );
    assert!(!claude_busy(&records));
    records.push(json!({"type":"user","isSidechain":true,"message":{"content":"Continue"}}));
    assert!(claude_busy(&records));
    records.push(json!({"type":"system","subtype":"turn_duration","isSidechain":true}));
    assert!(!claude_busy(&records));
}

#[test]
fn source_stamp_rejects_directories_named_like_transcripts() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join(format!("{ID}.jsonl"));
    fs::create_dir(&path).unwrap();
    assert!(source_stamp("claude", &path).is_err());
}

#[cfg(unix)]
#[test]
fn rejects_subagents_redirected_to_another_session_under_the_same_root() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let source = root.join(format!("{ID}.jsonl"));
    fs::create_dir(root.join(ID)).unwrap();
    fs::create_dir(root.join("other")).unwrap();
    std::os::unix::fs::symlink(root.join("other"), root.join(ID).join("subagents")).unwrap();
    assert!(agent_stamps(&source).is_err());
}

#[test]
fn rejects_forged_metadata_sidecar_paths_and_corrupt_revisions() {
    let mut value = archive("claude");
    value.agents.insert("../agent-escape.jsonl".into(), vec![]);
    assert!(value.validate().is_err());
    let mut value = archive("codex");
    value.records[0]["payload"]["id"] = "another-session".into();
    assert!(value.validate().is_err());
    let bytes = serde_json::to_vec(&archive("claude")).unwrap();
    assert!(decode(&bytes, &"a".repeat(64)).is_err());
    let digest = crate::services::sync_protocol::sha256_hex(&bytes);
    assert!(decode(&bytes, &digest).is_ok());
}

#[test]
fn incomplete_jsonl_is_never_exported() {
    let temp = tempfile::tempdir().unwrap();
    let file = temp.path().join("session.jsonl");
    fs::write(&file, b"{\"type\":\"user\"}").unwrap();
    assert!(read_records(&file, 1024, &mut 0).is_err());
    fs::write(&file, b"{\"type\":\"user\"}\n").unwrap();
    assert_eq!(read_records(&file, 1024, &mut 0).unwrap().len(), 1);
    assert!(read_records(&file, 2, &mut 0).is_err());
}

#[test]
fn compressed_codex_transcripts_use_the_remaining_uncompressed_budget() {
    let temp = tempfile::tempdir().unwrap();
    let file = temp.path().join("rollout.jsonl.zst");
    let body = format!("{}\r\n\n", json!({"text":"x".repeat(2048)}));
    let write = |bytes: &[u8]| {
        fs::write(&file, zstd::stream::encode_all(bytes, 1).unwrap()).unwrap();
    };
    write(body.as_bytes());
    let mut total = MAX_ARCHIVE_BYTES - body.len();
    assert_eq!(read_records(&file, 4096, &mut total).unwrap().len(), 1);
    assert_eq!(total, MAX_ARCHIVE_BYTES);
    total -= body.len() - 1;
    assert!(read_records(&file, 4096, &mut total).is_err());
    write(body.trim_end().as_bytes());
    assert!(read_records(&file, 4096, &mut 0).is_err());
}

#[test]
fn restore_preserves_transcript_text_and_only_moves_structured_paths() {
    let text = r#"{ "path": "/old/file", "n": 1 }"#;
    let mut records = vec![
        json!({"type":"response_item","payload":{"type":"message","content":[{"text":text},{"text":"/old/file"}]}}),
        json!({"type":"response_item","payload":{"type":"function_call","arguments":r#"{ "command": "/old/file", "workdir": "/old/src" }"#}}),
        json!({"type":"response_item","payload":{"type":"function_call","arguments":text.replace("/old/", "/other/")}}),
        json!({"type":"assistant","cwd":"/old","message":{"content":[{"type":"text","text":text},{"type":"tool_use","input":{"file_path":"/old/main.rs","content":"/old/file"}}]}}),
    ];
    let before = records.clone();
    rewrite_records(&mut records, ID, "new-id", Some(("/old", "/old")), None);
    assert_eq!(records, before);
    rewrite_records(&mut records, ID, "new-id", Some(("/old", "/local")), None);
    assert_eq!(records[0], before[0]);
    let args: Value =
        serde_json::from_str(records[1]["payload"]["arguments"].as_str().unwrap()).unwrap();
    assert_eq!(args["workdir"], "/local/src");
    assert_eq!(args["command"], "/old/file");
    assert_eq!(records[2], before[2]);
    assert_eq!(records[3]["cwd"], "/local");
    assert_eq!(records[3]["message"]["content"][0]["text"], text);
    assert_eq!(
        records[3]["message"]["content"][1]["input"]["file_path"],
        "/local/main.rs"
    );
    assert_eq!(
        records[3]["message"]["content"][1]["input"]["content"],
        "/old/file"
    );
}

#[test]
fn preserves_unrelated_paths_and_uses_claude_long_path_hash() {
    let mut value = json!({
        "path":r"C:\work\project-other\file",
        "nested":{"path":"c:/work/project/file"}
    });
    rewrite_paths(&mut value, r"\\?\C:\work\project", "/local", false);
    assert_eq!(value["path"], r"C:\work\project-other\file");
    assert_eq!(value["nested"]["path"], "/local/file");
    let temp = tempfile::tempdir().unwrap();
    let dest = temp.path().join("new project");
    assert_eq!(
        relocated_path("file:///old/image%201.png", "/old/", dest.to_str().unwrap()),
        Some(
            url::Url::from_file_path(dest.join("image 1.png"))
                .unwrap()
                .to_string()
        )
    );
    assert_eq!(claude_project_key("/tmp/a.b_c"), "-tmp-a-b-c");
    assert_eq!(claude_project_key("/tmp/🌊"), "-tmp---");
    if cfg!(target_os = "macos") {
        assert_eq!(
            claude_project_key("/tmp/cafe\u{301}"),
            claude_project_key("/tmp/café")
        );
    }
    assert!(claude_project_key(&format!("/{}", "a".repeat(220))).len() > 200);
}

#[cfg(unix)]
#[test]
fn refuses_restore_through_symlinked_session_directories() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("codex");
    let outside = temp.path().join("outside");
    fs::create_dir_all(&home).unwrap();
    fs::create_dir_all(&outside).unwrap();
    std::os::unix::fs::symlink(&outside, home.join("sessions")).unwrap();
    assert!(restore_into(archive("codex"), temp.path(), &home, Some("local")).is_err());
    assert_eq!(fs::read_dir(outside).unwrap().count(), 0);
}

#[test]
fn codex_settings_events_use_the_new_identity_provider_and_workspace() {
    let mut records = vec![
        json!({"type":"session_meta","payload":{"id":ID,"runtime_workspace_roots":["C:\\old-root"]}}),
        json!({"type":"event_msg","payload":{"type":"thread_settings_applied","thread_id":ID,
            "thread_settings":{"model_provider_id":"source","runtimeWorkspaceRoots":["/unrelated"]}}}),
        json!({"type":"event_msg","payload":{"type":"thread_goal_updated","threadId":ID,
            "turnId":"turn","goal":{"threadId":ID,"objective":ID}}}),
        json!({"type":"token_usage_record","payload":{"thread_id":ID,"session_id":ID}}),
        json!({"type":"token_usage_record","payload":{"thread_id":"parent","session_id":"parent"}}),
        json!({"type":"event_msg","payload":{"type":"thread_settings_applied","thread_id":"parent",
            "thread_settings":{"model_provider_id":"parent-provider","runtimeWorkspaceRoots":["/old"]}}}),
    ];
    let inherited = records[5].clone();
    rewrite_records(
        &mut records,
        ID,
        "new-id",
        Some(("/old", "/local")),
        Some("destination"),
    );
    assert_eq!(
        records[0]["payload"]["runtime_workspace_roots"],
        json!(["/local"])
    );
    assert_eq!(records[1]["payload"]["thread_id"], "new-id");
    assert_eq!(
        records[1]["payload"]["thread_settings"]["model_provider_id"],
        "destination"
    );
    assert_eq!(
        records[1]["payload"]["thread_settings"]["runtimeWorkspaceRoots"],
        json!(["/local"])
    );
    let goal = &records[2]["payload"];
    assert_eq!(goal["threadId"], "new-id");
    assert_eq!(goal["goal"]["threadId"], "new-id");
    assert_eq!(goal["goal"]["objective"], ID);
    assert_eq!(goal["turnId"], "turn");
    assert_eq!(records[3]["payload"]["thread_id"], "new-id");
    assert_eq!(records[3]["payload"]["session_id"], "new-id");
    assert_eq!(records[4]["payload"]["thread_id"], "parent");
    assert_eq!(records[5], inherited);
}

#[test]
fn unfinished_codex_turns_and_claude_tool_calls_are_not_captured() {
    let mut codex = vec![json!({"type":"event_msg","payload":{"type":"task_started"}})];
    assert!(ensure_idle("codex", &codex).is_err());
    codex.push(json!({"type":"event_msg","payload":{"type":"task_complete"}}));
    assert!(ensure_idle("codex", &codex).is_ok());
    let mut claude =
        vec![json!({"type":"assistant","message":{"content":[{"type":"tool_use","id":"tool-1"}]}})];
    assert!(ensure_idle("claude", &claude).is_err());
    claude.push(json!({"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"tool-1"}]}}));
    assert!(ensure_idle("claude", &claude).is_err());
    claude.push(json!({"type":"assistant","message":{"content":"Finished"}}));
    assert!(ensure_idle("claude", &claude).is_ok());
}

#[test]
fn a_restored_session_publishes_under_its_original_logical_identity() {
    let mut restored = archive("codex");
    let original = "223e4567-e89b-12d3-a456-426614174000";
    restored.reidentify("codex", original).unwrap();
    assert_eq!(restored.session_id, original);
    assert_eq!(restored.records[0]["payload"]["id"], original);
    let bytes = serde_json::to_vec(&restored).unwrap();
    assert!(decode(&bytes, &crate::services::sync_protocol::sha256_hex(&bytes)).is_ok());
}

#[test]
fn identifying_an_unchanged_session_preserves_tool_argument_bytes() {
    let mut original = archive("codex");
    original.records.push(json!({"type":"event_msg","payload":{
        "type":"thread_settings_applied","thread_settings":{"model":"test"}
    }}));
    original
        .records
        .push(json!({"type":"response_item","payload":{
            "type":"function_call","arguments":"{ \"command\": \"pwd\", \"timeout\": 10 }"
        }}));
    let before = serde_json::to_vec(&original).unwrap();
    original.reidentify("codex", ID).unwrap();
    assert_eq!(serde_json::to_vec(&original).unwrap(), before);
}

#[test]
fn automatic_upload_notices_subagent_changes_without_a_main_transcript_write() {
    let temp = tempfile::tempdir().unwrap();
    let main = temp
        .path()
        .canonicalize()
        .unwrap()
        .join(format!("{ID}.jsonl"));
    fs::write(&main, "main\n").unwrap();
    let before = source_stamp("claude", &main).unwrap();
    let directory = main.with_extension("").join("subagents");
    fs::create_dir_all(&directory).unwrap();
    let agent = directory.join("agent-worker.jsonl");
    fs::write(&agent, "agent\n").unwrap();
    let added = source_stamp("claude", &main).unwrap();
    assert_ne!(before, added);
    fs::write(&agent, "agent continued\n").unwrap();
    let changed = source_stamp("claude", &main).unwrap();
    assert_ne!(added, changed);
    assert_eq!(changed, source_stamp("claude", &main).unwrap());
    fs::remove_file(agent).unwrap();
    assert_eq!(before, source_stamp("claude", &main).unwrap());
}

#[test]
fn cloud_preview_uses_native_parser_and_returns_text_after_temporary_file_is_removed() {
    let mut data = archive("claude");
    let long = format!(
        "<task-notification>{}</task-notification>",
        "x".repeat(9000)
    );
    data.records.push(json!({"type":"user","sessionId":ID,
        "message":{"role":"user","content":long}}));
    let preview = data.preview().unwrap();
    assert_eq!(preview[0].content, "Continue here");
    assert_eq!(preview[1].content, long);
}
