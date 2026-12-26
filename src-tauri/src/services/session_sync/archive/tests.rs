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
    let mut original = archive("claude");
    original.agents.insert(
        "agent-worker.jsonl".into(),
        vec![json!({"sessionId":ID,"cwd":r"C:\work\project","type":"assistant"})],
    );
    let restored = restore_into(original, &project, &temp.path().join("claude"), None).unwrap();
    let path = Path::new(&restored);
    let record: Value = serde_json::from_str(fs::read_to_string(path).unwrap().trim()).unwrap();
    let id = record["sessionId"].as_str().unwrap();
    assert_ne!(id, ID);
    let agent = path
        .parent()
        .unwrap()
        .join(id)
        .join("subagents/agent-worker.jsonl");
    let record: Value = serde_json::from_str(fs::read_to_string(agent).unwrap().trim()).unwrap();
    assert_eq!(record["sessionId"], id);
    assert_eq!(record["cwd"], project.to_str().unwrap());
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
fn restore_preserves_transcript_text_and_only_moves_structured_paths() {
    let text = r#"{ "path": "/old/file", "n": 1 }"#;
    let mut records = vec![
        json!({"type":"response_item","payload":{"type":"message","content":[{"text":text},{"text":"/old/file"}]}}),
        json!({"type":"response_item","payload":{"type":"function_call","arguments":r#"{ "command": "/old/file", "workdir": "/old/src" }"#}}),
        json!({"type":"response_item","payload":{"type":"function_call","arguments":text.replace("/old/", "/other/")}}),
        json!({"type":"assistant","cwd":"/old","message":{"content":[{"type":"text","text":text},{"type":"tool_use","input":{"file_path":"/old/main.rs","content":"/old/file"}}]}}),
    ];
    let before = records.clone();
    rewrite_records(
        &mut records,
        ID,
        "new-id",
        &[("/old".into(), "/local".into())],
        None,
    );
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
    let mut value =
        json!({"path":r"C:\work\project-other\file","nested":{"path":r"C:\work\project\file"}});
    rewrite_paths(&mut value, &[(r"C:\work\project".into(), "/local".into())]);
    assert_eq!(value["path"], r"C:\work\project-other\file");
    assert_eq!(value["nested"]["path"], "/local/file");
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
    ];
    rewrite_records(
        &mut records,
        ID,
        "new-id",
        &[("/old".into(), "/local".into())],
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

// Opt-in fixture for real CLI histories; see scripts/test-session-handoff-{codex,claude}.mjs.
#[test]
#[ignore = "requires CC_SWITCH_SESSION_SYNC_FIXTURE_ROOT from the local native harness"]
fn native_rollout_fixture_round_trip() {
    let root = PathBuf::from(std::env::var("CC_SWITCH_SESSION_SYNC_FIXTURE_ROOT").unwrap());
    let fixture: Value =
        serde_json::from_slice(&fs::read(root.join("fixture.json")).unwrap()).unwrap();
    let thread = &fixture["first"];
    let source = Path::new(thread["path"].as_str().unwrap());
    // Use the same path spelling as the native transcript, including Windows prefixes.
    let claude = fixture["provider"] == "claude";
    let meta = if claude {
        crate::session_manager::providers::claude::scan_session_file(source)
    } else {
        crate::session_manager::providers::codex::scan_session_file(source)
    }
    .unwrap()
    .unwrap();
    assert_eq!(meta.session_id, thread["id"].as_str().unwrap());
    assert_eq!(
        dunce::canonicalize(meta.project_dir.as_ref().unwrap()).unwrap(),
        dunce::canonicalize(fixture["projectA"].as_str().unwrap()).unwrap()
    );
    let archive =
        capture_file(&meta, source, Path::new(fixture["homeA"].as_str().unwrap())).unwrap();
    let bytes = serde_json::to_vec(&archive).unwrap();
    let revision = crate::services::sync_protocol::sha256_hex(&bytes);
    let passphrase = "native roundtrip passphrase";
    let encrypted = crate::services::sync_crypto::encrypt(&bytes, passphrase).unwrap();
    let restored_archive = decode(
        &crate::services::sync_crypto::decrypt(&encrypted, passphrase).unwrap(),
        &revision,
    )
    .unwrap();
    let restored = restore_into(
        restored_archive,
        Path::new(fixture["projectB"].as_str().unwrap()),
        Path::new(fixture["homeB"].as_str().unwrap()),
        (!claude).then_some("destination_only"),
    )
    .unwrap();
    let records: Vec<Value> = fs::read_to_string(&restored)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    let id = if claude {
        records.iter().find_map(|r| r.get("sessionId")).unwrap()
    } else {
        assert_eq!(records[0]["payload"]["cwd"], fixture["projectB"]);
        &records[0]["payload"]["id"]
    };
    fs::write(
        root.join("restored.json"),
        serde_json::to_vec(&json!({"id":id,"path":restored})).unwrap(),
    )
    .unwrap();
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
    let main = temp.path().join(format!("{ID}.jsonl"));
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
    let data = archive("claude");
    let preview = data.preview().unwrap();
    assert!(preview
        .iter()
        .any(|message| message.content.contains("Continue here")));
    let serialized = serde_json::to_string(&preview).unwrap();
    assert!(serialized.contains("Continue here"));
}
