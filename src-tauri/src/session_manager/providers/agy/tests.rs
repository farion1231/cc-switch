use super::*;
use crate::session_manager::content::{resolve_content_ref, SourceLocation, ValidatedSource};
use crate::session_manager::model::ContentRef;
use serde_json::json;

fn write_jsonl(path: &Path, lines: &[Value]) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    let raw: String = lines.iter().map(|v| format!("{v}\n")).collect();
    fs::write(path, raw).unwrap();
}

fn validated_source(file: &Path, root: &Path) -> ValidatedSource {
    ValidatedSource {
        provider_id: "agy".into(),
        raw: file.to_string_lossy().into_owned(),
        location: SourceLocation::Path {
            path: file.canonicalize().unwrap(),
            root: root.canonicalize().unwrap(),
        },
    }
}

type CallTuple<'a> = (
    &'a str,
    ToolKind,
    &'a str,
    Option<&'a str>,
    Option<&'a str>,
    Option<(u32, u32)>,
);

fn call_tuple(block: &SessionBlock) -> CallTuple<'_> {
    match block {
        SessionBlock::ToolCall {
            id,
            kind,
            title,
            detail,
            server,
            diff,
            ..
        } => (
            id.as_str(),
            *kind,
            title.as_str(),
            detail.as_deref(),
            server.as_deref(),
            diff.as_ref().map(|d| (d.added, d.removed)),
        ),
        other => panic!("expected ToolCall, got {other:?}"),
    }
}

fn result_tuple(
    msg: &SessionMessage,
) -> (&str, ToolStatus, bool, &str, Option<&ContentRef>, usize) {
    match &msg.blocks[0] {
        SessionBlock::ToolResult {
            call_id,
            status,
            truncated,
            preview,
            full,
            images,
            ..
        } => (
            call_id.as_str(),
            *status,
            *truncated,
            preview.as_str(),
            full.as_ref(),
            images.len(),
        ),
        other => panic!("expected ToolResult, got {other:?}"),
    }
}

#[test]
fn agy_binary_only_sessions_keep_index_metadata_without_fabricated_transcripts() {
    if crate::config::sqlite_unsupported_in_temp_dir() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let project = dir.path().join("project space");
    let workspace_uris =
        serde_json::to_string(&[url::Url::from_file_path(&project).unwrap().to_string()]).unwrap();
    let db = rusqlite::Connection::open(dir.path().join("conversation_summaries.db")).unwrap();
    db.execute_batch("CREATE TABLE conversation_summaries(conversation_id TEXT,title TEXT,workspace_uris TEXT,preview TEXT,last_modified_time TEXT);").unwrap();
    db.execute(
        "INSERT INTO conversation_summaries VALUES (?1,?2,?3,?4,?5)",
        rusqlite::params![
            "abc-123",
            "Test title",
            workspace_uris,
            "Preview",
            "2026-10-13T17:26:12Z"
        ],
    )
    .unwrap();
    let sessions = scan_root(&dir.path().join("brain"), &ResumeMode::Default);
    assert_eq!(sessions.len(), 1);
    assert_eq!(sessions[0].title.as_deref(), Some("Test title"));
    assert_eq!(
        sessions[0].project_dir.as_deref(),
        Some(project.to_string_lossy().as_ref())
    );
    assert!(sessions[0].source_path.is_none());
    assert!(sessions[0].last_active_at.is_some());
}

#[test]
fn agy_filters_empty_deleted_side_question_and_subagent_rows_while_keeping_transcript_files_for_usage(
) {
    if crate::config::sqlite_unsupported_in_temp_dir() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let project = dir.path().join("rea");
    let workspace_uris =
        serde_json::to_string(&[url::Url::from_file_path(&project).unwrap().to_string()]).unwrap();
    let conv_dir = dir.path().join("conversations");
    fs::create_dir_all(&conv_dir).unwrap();
    for id in [
        "empty-0",
        "kept-preview",
        "kept-transcript",
        "subagent-1",
        "subagent-depth",
    ] {
        fs::write(conv_dir.join(format!("{id}.db")), b"").unwrap();
    }
    rusqlite::Connection::open(conv_dir.join("side-1.db"))
        .unwrap()
        .execute_batch(
            "CREATE TABLE trajectory_meta(trajectory_id TEXT, trajectory_type INTEGER);
                 INSERT INTO trajectory_meta VALUES ('side-1', 22);",
        )
        .unwrap();

    let root = dir.path().join("brain");
    for (id, line) in [
        (
            "kept-transcript",
            json!({"step_index":0,"type":"USER_INPUT","content":"<USER_REQUEST>\nfrom transcript\n</USER_REQUEST>"}),
        ),
        (
            "side-1",
            json!({"step_index":0,"type":"USER_INPUT","content":"<USER_REQUEST>\nThis is a side question from the user. Here is the question: pnpm start?\n</USER_REQUEST>"}),
        ),
        (
            "subagent-1",
            json!({"step_index":0,"type":"SYSTEM_MESSAGE","content":"task"}),
        ),
        (
            "subagent-depth",
            json!({"step_index":0,"type":"SYSTEM_MESSAGE","content":"task"}),
        ),
        (
            "subagent-unindexed",
            json!({"step_index":0,"type":"SYSTEM_MESSAGE","content":"task"}),
        ),
    ] {
        write_jsonl(
            &root
                .join(id)
                .join(".system_generated/logs/transcript_full.jsonl"),
            &[line],
        );
    }

    let db = rusqlite::Connection::open(dir.path().join("conversation_summaries.db")).unwrap();
    db.execute_batch(
            "CREATE TABLE conversation_summaries(conversation_id TEXT,title TEXT,workspace_uris TEXT,preview TEXT,last_modified_time TEXT,step_count INTEGER,parent_conversation_id TEXT,nesting_depth INTEGER,agent_name TEXT);
             INSERT INTO conversation_summaries VALUES
             ('empty-0','','[\"file:///tmp\"]','','0001-01-01 00:00:00+00:00',0,'',0,''),
             ('deleted-parent','Ghost','[]','hi','2026-10-13T17:26:12Z',2,'',0,''),
             ('kept-preview','   ','[]','<USER_REQUEST>\nfrom preview\n</USER_REQUEST>','0001-01-01 00:00:00+00:00',2,'',0,''),
             ('subagent-1','','','','2026-11-05 15:06:03.386663+00:00',9,'',1,'DeepCoder'),
             ('subagent-depth','Internal','','','2026-11-05 15:06:03.386663+00:00',5,'subagent-1',2,'');",
        )
        .unwrap();
    db.execute(
            "INSERT INTO conversation_summaries VALUES ('kept-transcript','',?1,'','2026-11-05 15:06:03.386663+00:00',4,'',0,'')",
            [&workspace_uris],
        )
        .unwrap();
    drop(db);

    let mut sessions = scan_root(&root, &ResumeMode::Default);
    sessions.sort_by(|a, b| a.session_id.cmp(&b.session_id));
    assert_eq!(sessions.len(), 2);
    assert_eq!(
        (
            sessions[0].session_id.as_str(),
            sessions[0].title.as_deref(),
            sessions[0].summary.as_deref(),
            sessions[0].last_active_at
        ),
        (
            "kept-preview",
            Some("from preview"),
            Some("from preview"),
            None
        )
    );
    assert_eq!(
        (
            sessions[1].session_id.as_str(),
            sessions[1].title.as_deref(),
            sessions[1].project_dir.as_deref()
        ),
        (
            "kept-transcript",
            Some("from transcript"),
            Some(project.to_string_lossy().as_ref())
        )
    );
    assert!(sessions[1].last_active_at.is_some());

    fs::remove_file(dir.path().join("conversation_summaries.db")).unwrap();
    let without_index: Vec<_> = scan_root(&root, &ResumeMode::Default)
        .into_iter()
        .map(|s| s.session_id)
        .collect();
    assert_eq!(without_index, ["kept-transcript"]);

    let mut files: Vec<_> = transcript_files_in_roots(&[root])
        .into_iter()
        .map(|(id, _)| id)
        .collect();
    files.sort();
    assert_eq!(
        files,
        [
            "kept-transcript",
            "side-1",
            "subagent-1",
            "subagent-depth",
            "subagent-unindexed"
        ]
    );
}

#[test]
fn agy_scans_cli_and_ide_roots_deduplicating_and_tolerating_missing() {
    let home = tempfile::tempdir().unwrap();
    let write = |root: &str, id: &str| {
        let logs = home
            .path()
            .join(root)
            .join("brain")
            .join(id)
            .join(".system_generated/logs");
        fs::create_dir_all(&logs).unwrap();
        fs::write(
            logs.join("transcript_full.jsonl"),
            r#"{"step_index":0,"type":"USER_INPUT","content":"hi"}"#,
        )
        .unwrap();
    };
    write("antigravity-cli", "cli-1");
    write("antigravity", "desktop-1");
    write("antigravity", "cli-1");
    write("antigravity-ide", "ide-1");
    write("antigravity-ide", "desktop-1");
    let roots = vec![
        SessionSource {
            root: home.path().join("antigravity-cli/brain"),
            resume: ResumeMode::Default,
        },
        SessionSource {
            root: home.path().join("antigravity/brain"),
            resume: ResumeMode::Unsupported,
        },
        SessionSource {
            root: home.path().join("antigravity-ide/brain"),
            resume: ResumeMode::Unsupported,
        },
        SessionSource {
            root: home.path().join("missing/brain"),
            resume: ResumeMode::Default,
        },
    ];
    let sessions = scan_roots(&roots);
    let mut by_id: HashMap<String, SessionMeta> = sessions
        .into_iter()
        .map(|s| (s.session_id.clone(), s))
        .collect();
    let mut ids: Vec<_> = by_id.keys().cloned().collect();
    ids.sort();
    assert_eq!(ids, ["cli-1", "desktop-1", "ide-1"]);
    // Only CLI sessions get an `agy --conversation=...` resume command; desktop and IDE
    // conversations live in separate app_data_dirs and must not expose broken CLI commands.
    assert_eq!(
        by_id.remove("cli-1").unwrap().resume_command.as_deref(),
        Some("agy --conversation=cli-1")
    );
    assert_eq!(by_id.remove("desktop-1").unwrap().resume_command, None);
    assert_eq!(by_id.remove("ide-1").unwrap().resume_command, None);
}

#[test]
fn agy_index_only_entry_yields_to_a_later_root_with_the_transcript() {
    if crate::config::sqlite_unsupported_in_temp_dir() {
        return;
    }
    let home = tempfile::tempdir().unwrap();
    let cli = home.path().join("antigravity-cli");
    fs::create_dir_all(&cli).unwrap();
    let db = rusqlite::Connection::open(cli.join("conversation_summaries.db")).unwrap();
    db.execute_batch("CREATE TABLE conversation_summaries(conversation_id TEXT,title TEXT,workspace_uris TEXT,preview TEXT,last_modified_time TEXT);").unwrap();
    db.execute(
            "INSERT INTO conversation_summaries VALUES ('shared-1','CLI title','[]','','2026-10-13T17:26:12Z')",
            [],
        )
        .unwrap();
    let logs = home
        .path()
        .join("antigravity/brain/shared-1/.system_generated/logs");
    fs::create_dir_all(&logs).unwrap();
    fs::write(
        logs.join("transcript_full.jsonl"),
        r#"{"step_index":0,"type":"USER_INPUT","content":"hi"}"#,
    )
    .unwrap();
    let roots = vec![
        SessionSource {
            root: cli.join("brain"),
            resume: ResumeMode::Default,
        },
        SessionSource {
            root: home.path().join("antigravity/brain"),
            resume: ResumeMode::Default,
        },
    ];
    let sessions = scan_roots(&roots);
    assert_eq!(sessions.len(), 1);
    // Compare as paths: on Windows the joined segments mix `/` and `\`.
    assert_eq!(
        sessions[0].source_path.as_deref().map(Path::new),
        Some(logs.join("transcript_full.jsonl").as_path())
    );
}

#[test]
#[cfg(unix)]
fn agy_discovery_does_not_follow_transcripts_outside_its_root() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("brain");
    let conv_dir = dir.path().join("conversations");
    fs::create_dir_all(&root).unwrap();
    fs::create_dir_all(&conv_dir).unwrap();
    let outside = tempfile::tempdir().unwrap();
    let session = root.join("abc-123");
    fs::create_dir_all(&session).unwrap();
    let logs = outside.path().join("logs");
    fs::create_dir_all(&logs).unwrap();
    fs::write(
        logs.join("transcript_full.jsonl"),
        r#"{"step_index":0,"type":"USER_INPUT","content":"outside"}"#,
    )
    .unwrap();
    std::os::unix::fs::symlink(outside.path(), session.join(".system_generated")).unwrap();
    let outside_db = outside.path().join("outside.db");
    fs::write(&outside_db, b"").unwrap();
    std::os::unix::fs::symlink(&outside_db, conv_dir.join("abc-123.db")).unwrap();
    if !crate::config::sqlite_unsupported_in_temp_dir() {
        let db = rusqlite::Connection::open(dir.path().join("conversation_summaries.db")).unwrap();
        db.execute_batch("CREATE TABLE conversation_summaries(conversation_id TEXT,title TEXT,workspace_uris TEXT,preview TEXT,last_modified_time TEXT);").unwrap();
        db.execute(
                "INSERT INTO conversation_summaries VALUES ('abc-123','Outside','[]','hi','2026-10-13T17:26:12Z')",
                [],
            )
            .unwrap();
    }
    assert!(scan_root(&root, &ResumeMode::Default).is_empty());
}

#[test]
fn agy_shows_only_the_typed_prompt() {
    let dir = tempfile::tempdir().unwrap();
    let logs = dir.path().join("abc-123/.system_generated/logs");
    fs::create_dir_all(&logs).unwrap();
    let file = logs.join("transcript_full.jsonl");
    fs::write(&file, concat!(
            "{\"step_index\":0,\"type\":\"USER_INPUT\",\"content\":\"<USER_REQUEST>\\nfix the build\\n</USER_REQUEST>\\n<ADDITIONAL_METADATA>\\nThe current local time is: 2026-10-21T08:40:35+08:00.\\n</ADDITIONAL_METADATA>\"}\n",
            "{\"step_index\":1,\"type\":\"PLANNER_RESPONSE\",\"content\":\"<USER_REQUEST> stays in replies\"}\n",
            "{\"step_index\":2,\"type\":\"USER_INPUT\",\"content\":\"plain prompt\"}\n",
        )).unwrap();
    assert_eq!(
        scan_root(dir.path(), &ResumeMode::Default)[0]
            .title
            .as_deref(),
        Some("fix the build")
    );
    let messages = load_messages(&file).unwrap();
    assert_eq!(messages[0].content, "fix the build");
    assert_eq!(messages[1].content, "<USER_REQUEST> stays in replies");
    assert_eq!(messages[2].content, "plain prompt");
}

#[test]
fn agy_reads_tokens_rewritten_steps_and_partial_tail() {
    let dir = tempfile::tempdir().unwrap();
    let logs = dir.path().join("abc-123/.system_generated/logs");
    fs::create_dir_all(&logs).unwrap();
    let file = logs.join("transcript_full.jsonl");
    fs::write(&file, concat!(
            "{\"step_index\":0,\"type\":\"USER_INPUT\",\"content\":\"hello\",\"created_at\":\"2026-10-13T17:26:12Z\"}\n",
            "{\"step_index\":1,\"type\":\"PLANNER_RESPONSE\",\"content\":\"draft\"}\n",
            "{\"step_index\":1,\"type\":\"PLANNER_RESPONSE\",\"content\":\"done\",\"input_tokens\":100,\"output_tokens\":12,\"cache_read_tokens\":20}\n{"
        )).unwrap();
    let sessions = scan_root(dir.path(), &ResumeMode::Default);
    assert_eq!(sessions.len(), 1);
    assert_eq!(
        sessions[0].resume_command.as_deref(),
        Some("agy --conversation=abc-123")
    );
    let private = PathBuf::from("/home/me/.cc-switch/agy/relay");
    assert_eq!(
        scan_root(dir.path(), &ResumeMode::PrivateProfile(private))[0]
            .resume_command
            .as_deref(),
        Some("agy --gemini_dir=/home/me/.cc-switch/agy/relay --conversation=abc-123")
    );
    let messages = load_messages(&file).unwrap();
    assert_eq!(messages.len(), 2);
    assert_eq!(messages[1].content, "done");
    assert_eq!(messages[1].meta.as_ref().unwrap().input_tokens, Some(100));
    assert_eq!(
        messages[1].meta.as_ref().unwrap().cache_read_tokens,
        Some(20)
    );
}

#[test]
fn agy_reconstructs_rich_blocks_subagent_events_and_content_refs() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir
        .path()
        .join("abc-123/.system_generated/logs/transcript_full.jsonl");
    let long_thinking = "T".repeat(blocks::THINKING_PREVIEW_CHARS + 50);
    let long_output: String = (1..=20).map(|i| format!("line {i}\n")).collect();
    let long_output = long_output.trim_end();
    let long_checkpoint = "C".repeat(blocks::EVENT_PREVIEW_CHARS + 40);

    write_jsonl(
        &file,
        &[
            json!({
                "step_index": 0, "type": "USER_INPUT",
                "content": "<USER_REQUEST>\ninvestigate and fix\n</USER_REQUEST>",
                "media": [
                    {"mime_type": "image/png", "data": "aGVsbG8="},
                    {"mime_type": "image/jpeg", "uri": "/tmp/shot.jpg"}
                ]
            }),
            json!({"step_index": 1, "type": "PLANNER_RESPONSE", "thinking": "old draft"}),
            json!({
                "step_index": 1, "type": "PLANNER_RESPONSE",
                "thinking": long_thinking,
                "content": "Delegating to DeepCoder and checking files.",
                "tool_calls": [
                    {"id": "call-sub", "name": "invoke_subagent", "args": {"TypeName": "DeepCoder", "Role": "Fix parser", "Prompt": "Update agy.rs"}},
                    {"id": "call-cmd", "name": "run_command", "args": {"CommandLine": "rg -n SessionBlock src-tauri", "toolSummary": "Search SessionBlock"}},
                    {"id": "call-edit", "name": "replace_file_content", "args": {"TargetFile": "/repo/src/agy.rs", "Instruction": "Use SessionBlock", "TargetContent": "old_a\nold_b", "ReplacementContent": "new_a\nnew_b\nnew_c"}}
                ],
                "input_tokens": 500, "output_tokens": 120, "reasoning_tokens": 40
            }),
            json!({"step_index": 2, "type": "GENERIC", "status": "DONE", "content": "Created the following subagent:\n```json\n{\n  \"conversationId\": \"sub-conv-999\"\n}\n```"}),
            json!({"step_index": 3, "type": "GENERIC", "status": "DONE", "content": long_output}),
            json!({"step_index": 4, "type": "GENERIC", "status": "ERROR", "error": "TargetContent not found"}),
            json!({
                "step_index": 5, "type": "SYSTEM_MESSAGE", "source": "SYSTEM_SDK",
                "content": "The following is a <SYSTEM_MESSAGE> not actually sent by the user.\n\n<SYSTEM_MESSAGE label=\"periodic_reminder\">\nSubagent sub-conv-999 is still running.\n</SYSTEM_MESSAGE>"
            }),
            json!({
                "step_index": 6, "type": "SYSTEM_MESSAGE", "source": "SYSTEM",
                "content": "The following is a <SYSTEM_MESSAGE> not actually sent by the user.\n\n<SYSTEM_MESSAGE>\n[Message] timestamp=2026-11-06T03:00:00Z sender=sub-conv-999 priority=MESSAGE_PRIORITY_HIGH content=Completed parser upgrade.\n\n## 1. What I changed\n- Updated agy.rs\n</SYSTEM_MESSAGE>"
            }),
            json!({"step_index": 7, "type": "CHECKPOINT", "content": long_checkpoint, "input_tokens": 1000}),
            json!({"step_index": 8, "type": "ERROR_MESSAGE", "error": "Model quota exceeded"}),
        ],
    );

    let messages = load_messages(&file).unwrap();
    assert_eq!(messages.len(), 9);
    let validated = validated_source(&file, dir.path());

    assert_eq!(messages[0].role, "user");
    assert_eq!(
        messages[0].blocks[0],
        SessionBlock::text("investigate and fix")
    );
    match &messages[0].blocks[1] {
        SessionBlock::Image {
            image:
                ImageRef {
                    source: ImageSource::Inline { content },
                    media_type,
                    ..
                },
        } => {
            assert_eq!(media_type, "image/png");
            assert_eq!(
                resolve_content_ref(&validated, content).unwrap(),
                "aGVsbG8="
            );
        }
        other => panic!("unexpected block: {other:?}"),
    }

    assert_eq!(messages[1].role, "assistant");
    assert_eq!(messages[1].blocks.len(), 5);
    match &messages[1].blocks[0] {
        SessionBlock::Thinking { full: Some(r), .. } => {
            assert_eq!(resolve_content_ref(&validated, r).unwrap(), long_thinking);
        }
        other => panic!("expected truncated thinking, got {other:?}"),
    }
    assert_eq!(
        messages[1].blocks[1],
        SessionBlock::text("Delegating to DeepCoder and checking files.")
    );
    let calls: Vec<_> = messages[1].blocks[2..].iter().map(call_tuple).collect();
    assert_eq!(
        calls,
        [
            (
                "call-sub",
                ToolKind::Agent,
                "Fix parser",
                Some("DeepCoder"),
                None,
                None
            ),
            (
                "call-cmd",
                ToolKind::Search,
                "rg -n SessionBlock src-tauri",
                Some("Search SessionBlock"),
                None,
                None
            ),
            (
                "call-edit",
                ToolKind::Edit,
                "/repo/src/agy.rs",
                Some("Use SessionBlock"),
                None,
                Some((3, 2))
            ),
        ]
    );

    let r0 = result_tuple(&messages[2]);
    let r1 = result_tuple(&messages[3]);
    let r2 = result_tuple(&messages[4]);
    assert_eq!((r0.0, r0.1), ("call-sub", ToolStatus::Success));
    assert_eq!((r1.0, r1.1, r1.2), ("call-cmd", ToolStatus::Success, true));
    assert_eq!(
        resolve_content_ref(&validated, r1.4.unwrap()).unwrap(),
        long_output
    );
    assert_eq!(
        (r2.0, r2.1, r2.3),
        ("call-edit", ToolStatus::Error, "TargetContent not found")
    );

    assert!(messages[5].injected);
    assert_eq!(
        messages[5].blocks,
        vec![SessionBlock::text(
            "Subagent sub-conv-999 is still running."
        )]
    );
    assert!(!messages[6].injected);
    assert_eq!(
        messages[6].blocks,
        vec![
            SessionBlock::event(
                EventKind::SubAgent,
                Some("DeepCoder: Completed parser upgrade.".into()),
                None,
            ),
            SessionBlock::text("## 1. What I changed\n- Updated agy.rs"),
        ]
    );
    match &messages[7].blocks[0] {
        SessionBlock::Event {
            kind: EventKind::Compaction,
            full: Some(r @ ContentRef::Jsonl { pointer, .. }),
            ..
        } => {
            assert_eq!(pointer, "/content");
            assert_eq!(resolve_content_ref(&validated, r).unwrap(), long_checkpoint);
        }
        other => panic!("expected Compaction event, got {other:?}"),
    }
    assert_eq!(
        messages[8].blocks,
        vec![SessionBlock::event(
            EventKind::Error,
            Some("Model quota exceeded".into()),
            None,
        )]
    );
}

#[test]
fn agy_maps_all_tool_kinds_and_system_message_variants() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir
        .path()
        .join("abc-456/.system_generated/logs/transcript_full.jsonl");
    let large_code = "fn main() {}\n".repeat(40);

    write_jsonl(
        &file,
        &[
            json!({
                "step_index": 0, "type": "PLANNER_RESPONSE",
                "tool_calls": [
                    {"name": "view_file", "args": {"AbsolutePath": "/a/b.rs", "StartLine": 10, "EndLine": 25}},
                    {"name": "view_code_item", "args": {"File": "/a/b.rs", "NodePaths": ["Foo.bar", "Foo.baz"]}},
                    {"name": "multi_replace_file_content", "args": {
                        "TargetFile": "/a/b.rs", "Instruction": "Two edits",
                        "ReplacementChunks": [
                            {"TargetContent": "a", "ReplacementContent": "b\nc"},
                            {"TargetContent": "x\ny", "ReplacementContent": "z"}
                        ]
                    }},
                    {"name": "write_to_file", "args": {"TargetFile": "/a/new.rs", "Description": "Create file", "CodeContent": large_code}},
                    {"name": "grep_search", "args": {"Query": "SessionBlock", "SearchPath": "/a"}},
                    {"name": "list_dir", "args": {"DirectoryPath": "/a/src"}},
                    {"name": "search_web", "args": {"query": "rust serde", "domain": "docs.rs"}},
                    {"name": "ask_question", "args": {"questions": [{"question": "Proceed?"}], "Reason": "Confirm"}},
                    {"name": "call_mcp_tool", "args": {"ServerName": "github", "ToolName": "get_issue", "Arguments": {"repo": "cc-switch"}}},
                    {"name": "read_resource", "args": {"ServerName": "docs", "Uri": "doc://1"}},
                    {"name": "send_message", "args": {"Recipient": "parent-1", "Message": "Done\nDetails"}},
                    {"name": "manage_subagents", "args": {"Action": "list", "Target": "all"}},
                    {"name": "manage_task", "args": {"Action": "kill", "TaskId": "t-1"}},
                    {"name": "webview_browser", "args": {"intention": "Open PR page", "observation": "Check checks", "script": "await page.goto('https://example.com')"}},
                    {"name": "read_board", "args": {"since": 12}},
                    {"name": "swarm", "args": {"action": "status"}},
                    {"name": "post_message", "args": {"text": "@coord done"}},
                    {"name": "search_marketplace", "args": {"kind": "plugin", "queries": ["gdrive", "cloud"]}},
                    {"name": "generate_image", "args": {"AspectRatio": "16:9", "ImageName": "hero", "Prompt": "A diagram"}}
                ]
            }),
            json!({
                "step_index": 1, "type": "GENERIC", "status": "RUNNING",
                "content": "still running",
                "media": [{"mime_type": "image/png", "inline_data": "aGVsbG8="}]
            }),
            json!({
                "step_index": 2, "type": "SYSTEM_MESSAGE", "source": "SYSTEM",
                "content": "<SYSTEM_MESSAGE>\n[Message] timestamp=2026-11-06T03:00:00Z sender=conv-1/task-65 priority=HIGH content=Task finished\nExit code 0\n</SYSTEM_MESSAGE>"
            }),
            json!({
                "step_index": 3, "type": "SYSTEM_MESSAGE", "source": "SYSTEM",
                "content": "<SYSTEM_MESSAGE>\n[Message] timestamp=2026-11-06T03:00:00Z sender=abcdef123456 priority=HIGH content=Fallback subagent label\n</SYSTEM_MESSAGE>"
            }),
        ],
    );

    let validated = validated_source(&file, dir.path());
    let messages = load_messages(&file).unwrap();
    assert_eq!(messages.len(), 4);
    let calls = &messages[0].blocks;
    let summary: Vec<_> = calls
        .iter()
        .map(call_tuple)
        .map(|(_, k, t, d, s, diff)| (k, t, d, s, diff))
        .collect();
    assert_eq!(
        summary,
        [
            (ToolKind::Read, "/a/b.rs", Some(":10-25"), None, None),
            (
                ToolKind::Read,
                "/a/b.rs",
                Some("Foo.bar, Foo.baz"),
                None,
                None
            ),
            (
                ToolKind::Edit,
                "/a/b.rs",
                Some("Two edits"),
                None,
                Some((3, 3))
            ),
            (
                ToolKind::Write,
                "/a/new.rs",
                Some("Create file"),
                None,
                Some((40, 0))
            ),
            (ToolKind::Search, "SessionBlock", Some("/a"), None, None),
            (ToolKind::Search, "/a/src", None, None, None),
            (ToolKind::Web, "rust serde", Some("docs.rs"), None, None),
            (ToolKind::Ask, "Proceed?", Some("Confirm"), None, None),
            (
                ToolKind::Mcp,
                "github.get_issue",
                Some("cc-switch"),
                Some("github"),
                None
            ),
            (
                ToolKind::Mcp,
                "docs.read_resource",
                Some("doc://1"),
                Some("docs"),
                None
            ),
            (ToolKind::Agent, "parent-1", Some("Done…"), None, None),
            (ToolKind::Agent, "list", Some("all"), None, None),
            (ToolKind::Shell, "t-1", Some("kill"), None, None),
            (
                ToolKind::Web,
                "Open PR page",
                Some("Check checks"),
                None,
                None
            ),
            (ToolKind::Agent, "read_board", Some("since 12"), None, None),
            (ToolKind::Agent, "status", None, None, None),
            (
                ToolKind::Agent,
                "post_message",
                Some("@coord done"),
                None,
                None
            ),
            (
                ToolKind::Search,
                "gdrive, cloud",
                Some("plugin"),
                None,
                None
            ),
            (ToolKind::Other, "generate_image", Some("hero"), None, None),
        ]
    );
    match &calls[3] {
        SessionBlock::ToolCall {
            input_full: Some(r),
            ..
        } => assert!(resolve_content_ref(&validated, r)
            .unwrap()
            .contains("fn main() {}")),
        other => panic!("unexpected: {other:?}"),
    }
    let r = result_tuple(&messages[1]);
    assert_eq!((r.0, r.1, r.5), ("step-0-call-0", ToolStatus::Pending, 1));
    assert_eq!(
        messages[2].blocks,
        vec![
            SessionBlock::event(EventKind::Info, Some("Task finished".into()), None),
            SessionBlock::text("Exit code 0"),
        ]
    );
    assert_eq!(
        messages[3].blocks,
        vec![SessionBlock::event(
            EventKind::SubAgent,
            Some("subagent-abcdef12: Fallback subagent label".into()),
            None,
        )]
    );
}

#[test]
fn agy_handles_interrupted_tool_batches_long_replies_and_single_underscore_mcp() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir
        .path()
        .join("abc-789/.system_generated/logs/transcript_full.jsonl");
    let long_reply = "R".repeat(blocks::INLINE_TEXT_MAX_CHARS + 500);

    write_jsonl(
        &file,
        &[
            json!({
                "step_index": 0, "type": "PLANNER_RESPONSE",
                "tool_calls": [
                    {"id": "call-sub-1", "name": "invoke_subagent", "args": {"TypeName": "DeepCoder", "Role": "Worker"}},
                    {"id": "call-cancelled-1", "name": "run_command", "args": {"CommandLine": "echo cancelled"}}
                ]
            }),
            json!({"step_index": 1, "type": "GENERIC", "status": "DONE", "content": "Created the following subagent:\n{\n  \"conversationId\": \"sub-conv-1\"\n}"}),
            json!({"step_index": 3, "type": "USER_INPUT", "content": "continue"}),
            json!({
                "step_index": 4, "type": "PLANNER_RESPONSE",
                "tool_calls": [{"id": "call-cancelled-2", "name": "write_file", "args": {"Path": "/tmp/a", "Content": "x"}}]
            }),
            json!({"step_index": 5, "type": "ERROR_MESSAGE", "error": "The stream was interrupted."}),
            json!({
                "step_index": 6, "type": "PLANNER_RESPONSE",
                "content": long_reply,
                "tool_calls": [{
                    "id": "call-mcp-1",
                    "name": "mcp_gemini-api_gemini-api-docs_gemini_search_docs",
                    "args": {"query": "computer use", "toolSummary": "Search Gemini docs"}
                }]
            }),
            json!({
                "step_index": 7, "type": "GENERIC", "status": "DONE",
                "content": "Command output:\nCreated the following subagent:\n{\n  \"conversationId\": \"sub-conv-1\"\n}"
            }),
            json!({
                "step_index": 8, "type": "SYSTEM_MESSAGE", "source": "SYSTEM",
                "content": "<SYSTEM_MESSAGE>\n[Message] timestamp=2026-11-06T03:00:00Z sender=sub-conv-1 priority=HIGH content=Finished work.\n</SYSTEM_MESSAGE>"
            }),
        ],
    );

    let messages = load_messages(&file).unwrap();
    assert_eq!(messages.len(), 8);
    assert_eq!(
        result_tuple(&messages[4]),
        (
            "call-cancelled-2",
            ToolStatus::Error,
            false,
            "The stream was interrupted.",
            None,
            0,
        )
    );
    assert_eq!(messages[5].blocks[0], SessionBlock::text(long_reply));
    assert_eq!(
        call_tuple(&messages[5].blocks[1]),
        (
            "call-mcp-1",
            ToolKind::Mcp,
            "gemini-api.gemini-api-docs_gemini_search_docs",
            Some("Search Gemini docs"),
            Some("gemini-api"),
            None,
        )
    );
    assert_eq!(result_tuple(&messages[6]).0, "call-mcp-1");
    assert_eq!(
        messages[7].blocks,
        vec![SessionBlock::event(
            EventKind::SubAgent,
            Some("DeepCoder: Finished work.".into()),
            None,
        )]
    );
}

#[test]
fn agy_reads_wal_databases_without_shm_and_handles_busy_summaries_and_image_only_titles() {
    if crate::config::sqlite_unsupported_in_temp_dir() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("antigravity");
    let summaries_db = root.join("conversation_summaries.db");
    fs::create_dir_all(root.join("conversations")).unwrap();

    let main_id = "11111111-1111-1111-1111-111111111111";
    let btw_id = "22222222-2222-2222-2222-222222222222";
    let img_id = "33333333-3333-3333-3333-333333333333";
    let img_project = dir.path().join("my-image-app");
    let img_workspace_uris =
        serde_json::to_string(&[url::Url::from_file_path(&img_project).unwrap().to_string()])
            .unwrap();

    {
        let conn = rusqlite::Connection::open(&summaries_db).unwrap();
        let _: String = conn
            .query_row("PRAGMA journal_mode=WAL", [], |row| row.get(0))
            .unwrap();
        conn.execute_batch(
            "CREATE TABLE conversation_summaries(
                    conversation_id TEXT,
                    title TEXT,
                    workspace_uris TEXT,
                    preview TEXT,
                    last_modified_time TEXT
                );",
        )
        .unwrap();
        for (id, title, ws, preview) in [
            (main_id, "WAL Main Session", "[]", "Hello WAL"),
            (btw_id, "WAL Side Question", "[]", "/btw quick check"),
            (img_id, "", img_workspace_uris.as_str(), ""),
        ] {
            conn.execute(
                "INSERT INTO conversation_summaries VALUES (?1, ?2, ?3, ?4, ?5)",
                rusqlite::params![id, title, ws, preview, "2026-11-08T01:00:00Z"],
            )
            .unwrap();
        }
        conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);")
            .unwrap();
    }
    let _ = fs::remove_file(root.join("conversation_summaries.db-shm"));
    let _ = fs::remove_file(root.join("conversation_summaries.db-wal"));

    let btw_db = root.join("conversations").join(format!("{btw_id}.db"));
    {
        let conn = rusqlite::Connection::open(&btw_db).unwrap();
        let _: String = conn
            .query_row("PRAGMA journal_mode=WAL", [], |row| row.get(0))
            .unwrap();
        conn.execute_batch(
            "CREATE TABLE trajectory_meta(trajectory_id TEXT, trajectory_type INTEGER);
                 INSERT INTO trajectory_meta VALUES ('22222222-2222-2222-2222-222222222222', 22);",
        )
        .unwrap();
        conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);")
            .unwrap();
    }
    let _ = fs::remove_file(root.join("conversations").join(format!("{btw_id}.db-shm")));
    let _ = fs::remove_file(root.join("conversations").join(format!("{btw_id}.db-wal")));

    for id in [main_id, img_id] {
        fs::write(root.join("conversations").join(format!("{id}.db")), b"x").unwrap();
    }

    write_jsonl(
        &root
            .join("brain")
            .join(main_id)
            .join(".system_generated/logs/transcript_full.jsonl"),
        &[json!({
            "step_index": 0, "type": "USER_INPUT",
            "created_at": "2026-11-08T01:00:00Z",
            "content": "<USER_REQUEST>\nHello WAL\n</USER_REQUEST>"
        })],
    );
    write_jsonl(
        &root
            .join("brain")
            .join(btw_id)
            .join(".system_generated/logs/transcript_full.jsonl"),
        &[json!({
            "step_index": 0, "type": "USER_INPUT",
            "created_at": "2026-11-08T01:01:00Z",
            "content": "<USER_REQUEST>\n/btw quick check\n</USER_REQUEST>"
        })],
    );
    write_jsonl(
        &root
            .join("brain")
            .join(img_id)
            .join(".system_generated/logs/transcript_full.jsonl"),
        &[json!({
            "step_index": 0, "type": "USER_INPUT",
            "created_at": "2026-11-08T01:02:00Z",
            "content": "<USER_REQUEST>\n</USER_REQUEST>",
            "media": [{"mime_type": "image/png", "uri": "file:///tmp/screenshot.png"}]
        })],
    );

    let sessions = scan_root(&root.join("brain"), &ResumeMode::Default);
    let by_id: std::collections::HashMap<&str, &SessionMeta> = sessions
        .iter()
        .map(|s| (s.session_id.as_str(), s))
        .collect();
    assert_eq!(by_id.len(), 2);
    assert_eq!(
        by_id.get(main_id).and_then(|s| s.title.as_deref()),
        Some("WAL Main Session")
    );
    assert_eq!(
        by_id.get(img_id).and_then(|s| s.title.as_deref()),
        Some("my-image-app")
    );
    assert!(!by_id.contains_key(btw_id));

    // Simulate SQLITE_BUSY on conversation_summaries.db: transcripts must still be discovered
    // instead of being treated as subagents because index.has_db remains false.
    let busy_root = dir.path().join("busy_antigravity");
    fs::create_dir_all(&busy_root).unwrap();
    let busy_db = busy_root.join("conversation_summaries.db");
    let writer = rusqlite::Connection::open(&busy_db).unwrap();
    writer
            .execute_batch(
                "CREATE TABLE conversation_summaries(
                    conversation_id TEXT,
                    title TEXT,
                    workspace_uris TEXT,
                    preview TEXT,
                    last_modified_time TEXT
                );
                BEGIN EXCLUSIVE;
                INSERT INTO conversation_summaries VALUES ('x', 'y', '[]', 'p', '2026-11-08T02:00:00Z');",
            )
            .unwrap();

    write_jsonl(
        &busy_root
            .join("brain")
            .join(main_id)
            .join(".system_generated/logs/transcript_full.jsonl"),
        &[json!({
            "step_index": 0, "type": "USER_INPUT",
            "created_at": "2026-11-08T02:00:00Z",
            "content": "<USER_REQUEST>\nStill visible when DB is busy\n</USER_REQUEST>"
        })],
    );

    let busy_sessions = scan_root(&busy_root.join("brain"), &ResumeMode::Default);
    assert_eq!(busy_sessions.len(), 1);
    assert_eq!(busy_sessions[0].session_id, main_id);
    assert_eq!(
        busy_sessions[0].title.as_deref(),
        Some("Still visible when DB is busy")
    );
}

#[test]
fn agy_pairs_typed_tool_results_error_steps_cancelled_status_and_command_exit_codes() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir
        .path()
        .join("abc-999/.system_generated/logs/transcript_full.jsonl");

    write_jsonl(
        &file,
        &[
            json!({
                "step_index": 0, "type": "PLANNER_RESPONSE",
                "tool_calls": [
                    {"id": "call-err-1", "name": "read_file", "args": {"Path": "/missing"}},
                    {"id": "call-ok-2", "name": "run_command", "args": {"CommandLine": "false"}},
                    {"id": "call-cancel-3", "name": "run_shell_command", "args": {"command": "sleep 10"}},
                    {"id": "call-typed-4", "name": "run_command", "args": {"CommandLine": "echo hi"}}
                ]
            }),
            json!({"step_index": 1, "type": "ERROR_MESSAGE", "error": "file not found"}),
            json!({
                "step_index": 2, "type": "GENERIC", "status": "DONE",
                "content": "Created At: 2026-11-08T01:00:00Z\nCommand exited with code 2.\nOutput:\nfailed"
            }),
            json!({
                "step_index": 3, "type": "GENERIC", "status": "CANCELLED",
                "content": "Command cancelled by user"
            }),
            json!({
                "step_index": 4, "type": "RUN_COMMAND", "source": "MODEL", "status": "DONE",
                "content": "Created At: 2026-11-08T01:00:01Z\nThe command completed successfully.\nOutput:\nhi"
            }),
        ],
    );

    let messages = load_messages(&file).unwrap();
    assert_eq!(messages.len(), 5);
    assert_eq!(
        result_tuple(&messages[1]),
        (
            "call-err-1",
            ToolStatus::Error,
            false,
            "file not found",
            None,
            0,
        )
    );
    assert_eq!(
        result_tuple(&messages[2]),
        (
            "call-ok-2",
            ToolStatus::Error,
            false,
            "Created At: 2026-11-08T01:00:00Z\nCommand exited with code 2.\nOutput:\nfailed",
            None,
            0,
        )
    );
    match &messages[2].blocks[0] {
        SessionBlock::ToolResult { exit_code, .. } => assert_eq!(*exit_code, Some(2)),
        other => panic!("expected ToolResult, got {other:?}"),
    }
    assert_eq!(
        result_tuple(&messages[3]),
        (
            "call-cancel-3",
            ToolStatus::Interrupted,
            false,
            "Command cancelled by user",
            None,
            0,
        )
    );
    assert_eq!(
        result_tuple(&messages[4]),
        (
            "call-typed-4",
            ToolStatus::Success,
            false,
            "Created At: 2026-11-08T01:00:01Z\nThe command completed successfully.\nOutput:\nhi",
            None,
            0,
        )
    );
    match &messages[4].blocks[0] {
        SessionBlock::ToolResult { exit_code, .. } => assert_eq!(*exit_code, Some(0)),
        other => panic!("expected ToolResult, got {other:?}"),
    }
}

#[test]
fn agy_preserves_structured_results_invalid_status_and_inherited_model() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("transcript_full.jsonl");
    let long = "output line\n".repeat(300);
    write_jsonl(
        &file,
        &[
            json!({
                "step_index": 0, "type": "USER_INPUT",
                "content": "<USER_REQUEST>\ncheck\n</USER_REQUEST>\n<USER_SETTINGS_CHANGE>\nThe user changed setting `Model Selection` from None to Gemini 4 Argon (High). No need to comment.\n</USER_SETTINGS_CHANGE>"
            }),
            json!({"step_index": 1, "type": "PLANNER_RESPONSE", "tool_calls": [
                {"id": "a", "name": "read_file", "args": {}},
                {"id": "b", "name": "read_file", "args": {}},
                {"id": "c", "name": "run_command", "args": {}}
            ]}),
            json!({"step_index": 2, "type": "GENERIC", "status": "DONE", "content": {"text": long}}),
            json!({"step_index": 3, "type": "GENERIC", "status": "NEW_STATE", "content": ["first", {"text": "second"}]}),
            json!({"step_index": 4, "type": "GENERIC", "status": "INVALID", "content": "Error invalid tool call: missing WaitMsBeforeAsync"}),
        ],
    );
    let messages = load_messages(&file).unwrap();
    assert_eq!(
        messages[1].meta.as_ref().and_then(|m| m.model.as_deref()),
        Some("Gemini 4 Argon (High)")
    );
    let result = result_tuple(&messages[2]);
    assert_eq!(result.1, ToolStatus::Success);
    assert!(result.2);
    let source = validated_source(&file, dir.path());
    assert_eq!(
        resolve_content_ref(&source, result.4.unwrap()).unwrap(),
        long
    );
    let result = result_tuple(&messages[3]);
    assert_eq!((result.1, result.3), (ToolStatus::Unknown, "first\nsecond"));
    let invalid = result_tuple(&messages[4]);
    assert_eq!((invalid.0, invalid.1), ("c", ToolStatus::Error));
}

#[test]
fn agy_omits_incomplete_multi_edit_counts() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("transcript_full.jsonl");
    write_jsonl(
        &file,
        &[
            json!({"step_index": 0, "type": "PLANNER_RESPONSE", "tool_calls": [
                {"id": "edit", "name": "multi_replace_file_content", "args": {
                    "TargetFile": "/tmp/example", "ReplacementChunks": [
                        {"TargetContent": "old", "ReplacementContent": "new"},
                        {"TargetContent": "missing replacement"}
                    ]
                }}
            ]}),
        ],
    );
    let messages = load_messages(&file).unwrap();
    assert_eq!(call_tuple(&messages[0].blocks[0]).5, None);
}

fn len_field(field: u8, payload: &[u8]) -> Vec<u8> {
    assert!(payload.len() < 128);
    let mut out = vec![(field << 3) | 2, payload.len() as u8];
    out.extend_from_slice(payload);
    out
}

fn jetbox_entry(id: &str, summary: &[u8]) -> Vec<u8> {
    len_field(
        1,
        &[len_field(1, id.as_bytes()), len_field(2, summary)].concat(),
    )
}

#[test]
fn agy_jetbox_drops_only_the_entry_keyed_by_the_session() {
    let parent = jetbox_entry("aaa-1", b"title");
    // A child summary mentions its parent's id; only the key decides which entry goes.
    let child = jetbox_entry("bbb-2", b"parent aaa-1");
    let file = [parent.clone(), child.clone()].concat();

    assert_eq!(jetbox_without(&file, "aaa-1").unwrap(), Some(child.clone()));
    assert_eq!(jetbox_without(&file, "bbb-2").unwrap(), Some(parent));
    assert_eq!(jetbox_without(&file, "ccc-3").unwrap(), None);
    assert_eq!(jetbox_without(&[], "aaa-1").unwrap(), None);
}

#[test]
fn agy_jetbox_refuses_layouts_it_does_not_know() {
    let entry = jetbox_entry("aaa-1", b"title");
    for file in [
        [entry.clone(), len_field(2, b"x")].concat(), // another top-level field
        [entry.clone(), vec![0x08, 0x01]].concat(),   // a varint at top level
        len_field(1, &len_field(2, b"no key first")), // entry without a key
        entry[..entry.len() - 1].to_vec(),            // truncated
    ] {
        assert!(jetbox_without(&file, "aaa-1").is_err());
    }
}

struct AgyFixture {
    _home: tempfile::TempDir,
    app: PathBuf,
}

impl AgyFixture {
    fn new(dir_name: &str, ids: &[&str]) -> Self {
        let home = tempfile::tempdir().unwrap();
        let app = home.path().join(dir_name);
        for sub in ["conversations", "annotations", "presence"] {
            fs::create_dir_all(app.join(sub)).unwrap();
        }
        let db = rusqlite::Connection::open(app.join("conversation_summaries.db")).unwrap();
        db.execute_batch(
                "CREATE TABLE conversation_summaries(conversation_id TEXT PRIMARY KEY, title TEXT);
                 CREATE VIRTUAL TABLE conversations_fts USING fts5(conversation_id UNINDEXED, title);
                 CREATE TABLE conversation_parents(conversation_id TEXT PRIMARY KEY, parent_id TEXT NOT NULL) WITHOUT ROWID;",
            )
            .unwrap();
        let mut jetbox = Vec::new();
        for id in ids {
            let logs = app.join("brain").join(id).join(".system_generated/logs");
            fs::create_dir_all(&logs).unwrap();
            fs::write(logs.join("transcript_full.jsonl"), "{}\n").unwrap();
            fs::write(app.join("conversations").join(format!("{id}.db")), "db").unwrap();
            fs::write(app.join("annotations").join(format!("{id}.pbtxt")), "title").unwrap();
            fs::write(app.join("presence").join(format!("{id}.lock")), "").unwrap();
            db.execute("INSERT INTO conversation_summaries VALUES (?1, 't')", [id])
                .unwrap();
            db.execute("INSERT INTO conversations_fts VALUES (?1, 't')", [id])
                .unwrap();
            jetbox.extend(jetbox_entry(id, b"summary"));
        }
        fs::write(app.join("jetbox_summaries_proto.pb"), jetbox).unwrap();
        Self { _home: home, app }
    }

    fn delete(&self, id: &str) -> Result<bool, String> {
        let root = self.app.join("brain").canonicalize().unwrap();
        let path = root
            .join(id)
            .join(".system_generated/logs/transcript_full.jsonl");
        delete_session(&root, &path.canonicalize().unwrap(), id)
    }

    fn rows(&self, table: &str, id: &str) -> i64 {
        rusqlite::Connection::open(self.app.join("conversation_summaries.db"))
            .unwrap()
            .query_row(
                &format!("SELECT count(*) FROM {table} WHERE conversation_id = ?1"),
                [id],
                |row| row.get(0),
            )
            .unwrap()
    }

    fn traces(&self, id: &str) -> Vec<PathBuf> {
        [
            self.app.join("brain").join(id),
            self.app.join("conversations").join(format!("{id}.db")),
            self.app.join("annotations").join(format!("{id}.pbtxt")),
            self.app.join("presence").join(format!("{id}.lock")),
        ]
        .into_iter()
        .filter(|path| path.exists())
        .collect()
    }

    fn jetbox(&self) -> Vec<u8> {
        fs::read(self.app.join("jetbox_summaries_proto.pb")).unwrap()
    }
}

#[test]
fn agy_delete_removes_index_entries_and_files_of_one_cli_conversation() {
    if crate::config::sqlite_unsupported_in_temp_dir() {
        return;
    }
    let fixture = AgyFixture::new("antigravity-cli", &["aaa-1", "bbb-2"]);

    assert_eq!(fixture.delete("aaa-1"), Ok(true));

    assert!(fixture.traces("aaa-1").is_empty());
    assert_eq!(fixture.rows("conversation_summaries", "aaa-1"), 0);
    assert_eq!(fixture.rows("conversations_fts", "aaa-1"), 0);
    assert_eq!(fixture.jetbox(), jetbox_entry("bbb-2", b"summary"));
    assert_eq!(fixture.traces("bbb-2").len(), 4);
    assert_eq!(fixture.rows("conversation_summaries", "bbb-2"), 1);
    assert_eq!(fixture.rows("conversations_fts", "bbb-2"), 1);
}

#[test]
fn agy_delete_refuses_open_ide_and_unrecognized_conversations_without_changes() {
    if crate::config::sqlite_unsupported_in_temp_dir() {
        return;
    }
    let fixture = AgyFixture::new("antigravity-cli", &["aaa-1"]);
    let held = fs::File::open(fixture.app.join("presence/aaa-1.lock")).unwrap();
    held.lock().unwrap();
    assert!(fixture.delete("aaa-1").unwrap_err().contains("open in agy"));
    drop(held);
    assert_eq!(fixture.traces("aaa-1").len(), 4);

    let original = fixture.jetbox();
    fs::write(
        fixture.app.join("jetbox_summaries_proto.pb"),
        [original.clone(), vec![0x08, 0x01]].concat(),
    )
    .unwrap();
    assert!(fixture.delete("aaa-1").is_err());
    assert_eq!(fixture.traces("aaa-1").len(), 4);
    assert_eq!(fixture.rows("conversation_summaries", "aaa-1"), 1);

    let desktop = AgyFixture::new("antigravity", &["aaa-1"]);
    assert!(desktop.delete("aaa-1").is_err());
    assert_eq!(desktop.traces("aaa-1").len(), 4);

    let ide = AgyFixture::new("antigravity-ide", &["aaa-1"]);
    assert!(ide.delete("aaa-1").is_err());
    assert_eq!(ide.traces("aaa-1").len(), 4);
}

#[test]
fn agy_trajectory_cache_normalizes_keys_and_evicts_deleted_sessions() {
    if crate::config::sqlite_unsupported_in_temp_dir() {
        return;
    }
    let fixture = AgyFixture::new("antigravity-cli", &["aaa-1", "bbb-2", "ccc-3"]);
    {
        let conn =
            rusqlite::Connection::open(fixture.app.join("conversation_summaries.db")).unwrap();
        conn.execute_batch(
            "DROP TABLE conversation_summaries;
                 CREATE TABLE conversation_summaries(
                     conversation_id TEXT PRIMARY KEY,
                     title TEXT,
                     workspace_uris TEXT,
                     preview TEXT,
                     last_modified_time TEXT,
                     step_count INTEGER,
                     nesting_depth INTEGER,
                     agent_name TEXT
                 );
                 INSERT INTO conversation_summaries VALUES
                     ('aaa-1', 'Session A', '[]', 'hi', '2026-11-08T01:00:00Z', 2, 0, ''),
                     ('bbb-2', 'Session B', '[]', 'hi', '2026-11-08T01:01:00Z', 2, 0, ''),
                     ('ccc-3', 'Side C', '[]', '/btw', '2026-11-08T01:02:00Z', 2, 0, '');",
        )
        .unwrap();
    }
    for (id, trajectory_type) in [("aaa-1", 4), ("bbb-2", 4), ("ccc-3", 22)] {
        let db_path = fixture.app.join("conversations").join(format!("{id}.db"));
        fs::remove_file(&db_path).unwrap();
        let conn = rusqlite::Connection::open(&db_path).unwrap();
        conn.execute_batch(&format!(
            "CREATE TABLE trajectory_meta(trajectory_id TEXT, trajectory_type INTEGER);
                 INSERT INTO trajectory_meta VALUES ('{id}', {trajectory_type});"
        ))
        .unwrap();
    }
    let key_a = fixture
        .app
        .join("conversations/aaa-1.db")
        .canonicalize()
        .unwrap();
    let key_b = fixture
        .app
        .join("conversations/bbb-2.db")
        .canonicalize()
        .unwrap();
    let key_c = fixture
        .app
        .join("conversations/ccc-3.db")
        .canonicalize()
        .unwrap();

    #[cfg(unix)]
    let (scan_brain, raw_symlink_key) = {
        let link_dir = tempfile::tempdir().unwrap();
        let link_app = link_dir.path().join("antigravity-cli");
        std::os::unix::fs::symlink(&fixture.app, &link_app).unwrap();
        let raw_key = link_app.join("conversations/aaa-1.db");
        (link_app.join("brain"), Some((link_dir, raw_key)))
    };
    #[cfg(not(unix))]
    let (scan_brain, raw_symlink_key): (PathBuf, Option<(tempfile::TempDir, PathBuf)>) =
        (fixture.app.join("brain"), None);

    let mut sessions = scan_root(&scan_brain, &ResumeMode::Default);
    sessions.sort_by(|a, b| a.session_id.cmp(&b.session_id));
    let ids: Vec<_> = sessions.iter().map(|s| s.session_id.as_str()).collect();
    assert_eq!(ids, ["aaa-1", "bbb-2"]);
    {
        let cache = TRAJECTORY_CACHE.lock_recover();
        assert_eq!(cache.get(&key_a).map(|&(_, v)| v), Some(false));
        assert_eq!(cache.get(&key_b).map(|&(_, v)| v), Some(false));
        assert_eq!(cache.get(&key_c).map(|&(_, v)| v), Some(true));
        if let Some((_, ref raw_key)) = raw_symlink_key {
            assert!(!cache.contains_key(raw_key));
        }
    }

    // Scanning an unrelated root must not evict this root's cached entries.
    let other = tempfile::tempdir().unwrap();
    fs::create_dir_all(other.path().join("brain")).unwrap();
    assert!(scan_root(&other.path().join("brain"), &ResumeMode::Default).is_empty());
    assert!(TRAJECTORY_CACHE.lock_recover().contains_key(&key_a));

    // delete_session receives canonicalized paths (mod.rs resolve_under_roots) and must
    // evict the entry even when scan_root originally walked an uncanonicalized/symlinked root.
    assert_eq!(fixture.delete("aaa-1"), Ok(true));
    {
        let cache = TRAJECTORY_CACHE.lock_recover();
        assert!(!cache.contains_key(&key_a));
        assert!(cache.contains_key(&key_b));
        assert!(cache.contains_key(&key_c));
    }

    // External deletion in agy: next scan_root prunes the stale entry for bbb-2.
    {
        let conn =
            rusqlite::Connection::open(fixture.app.join("conversation_summaries.db")).unwrap();
        conn.execute(
            "DELETE FROM conversation_summaries WHERE conversation_id = 'bbb-2'",
            [],
        )
        .unwrap();
    }
    fs::remove_file(fixture.app.join("conversations/bbb-2.db")).unwrap();
    fs::remove_dir_all(fixture.app.join("brain/bbb-2")).unwrap();
    assert!(scan_root(&scan_brain, &ResumeMode::Default).is_empty());
    {
        let cache = TRAJECTORY_CACHE.lock_recover();
        assert!(!cache.contains_key(&key_b));
        assert!(cache.contains_key(&key_c));
    }

    // Even if conversations/<id>.db was already deleted externally before delete_session,
    // trajectory_cache_key still canonicalizes the parent directory to hit the cached key.
    fs::remove_file(fixture.app.join("conversations/ccc-3.db")).unwrap();
    assert_eq!(fixture.delete("ccc-3"), Ok(true));
    assert!(!TRAJECTORY_CACHE.lock_recover().contains_key(&key_c));

    // Re-populate without conversation_summaries.db and verify filesystem-only scan prunes too.
    let fs_db = fixture.app.join("conversations/ddd-4.db");
    {
        let conn = rusqlite::Connection::open(&fs_db).unwrap();
        conn.execute_batch(
            "CREATE TABLE trajectory_meta(trajectory_id TEXT, trajectory_type INTEGER);
                 INSERT INTO trajectory_meta VALUES ('ddd-4', 22);",
        )
        .unwrap();
    }
    write_jsonl(
        &fixture
            .app
            .join("brain/ddd-4/.system_generated/logs/transcript_full.jsonl"),
        &[json!({"step_index": 0, "type": "USER_INPUT", "content": "/btw side"})],
    );
    fs::remove_file(fixture.app.join("conversation_summaries.db")).unwrap();
    let key_d = fs_db.canonicalize().unwrap();
    assert!(scan_root(&scan_brain, &ResumeMode::Default).is_empty());
    assert_eq!(
        TRAJECTORY_CACHE.lock_recover().get(&key_d).map(|&(_, v)| v),
        Some(true)
    );
    fs::remove_file(&fs_db).unwrap();
    assert_eq!(scan_root(&scan_brain, &ResumeMode::Default).len(), 1);
    assert!(!TRAJECTORY_CACHE.lock_recover().contains_key(&key_d));

    // WAL-only writes update `-wal` without touching `.db`; cache stamp must notice.
    let wal_db = fixture.app.join("conversations/wal-upd.db");
    {
        let conn = rusqlite::Connection::open(&wal_db).unwrap();
        let _: String = conn
            .query_row("PRAGMA journal_mode=WAL", [], |r| r.get(0))
            .unwrap();
        conn.execute_batch(
            "PRAGMA wal_autocheckpoint=0;
                 CREATE TABLE trajectory_meta(trajectory_id TEXT, trajectory_type INTEGER);
                 PRAGMA wal_checkpoint(TRUNCATE);",
        )
        .unwrap();
        let wal_key = wal_db.canonicalize().unwrap();
        assert!(!is_non_main_trajectory(&wal_key));
        assert_eq!(
            TRAJECTORY_CACHE
                .lock_recover()
                .get(&wal_key)
                .map(|&(_, v)| v),
            Some(false)
        );
        conn.execute("INSERT INTO trajectory_meta VALUES ('wal-upd', 22)", [])
            .unwrap();
        assert!(is_non_main_trajectory(&wal_key));
        assert_eq!(
            TRAJECTORY_CACHE
                .lock_recover()
                .get(&wal_key)
                .map(|&(_, v)| v),
            Some(true)
        );
    }

    // Corrupt non-SQLite DB returns None from open_db and must not poison TRAJECTORY_CACHE,
    // while a valid SQLite DB missing `trajectory_meta` caches `false`.
    let corrupt_db = fixture.app.join("conversations/corrupt-1.db");
    fs::write(&corrupt_db, b"not a sqlite database").unwrap();
    let corrupt_key = corrupt_db.canonicalize().unwrap();
    assert!(open_db(&corrupt_key).is_none());
    assert!(!is_non_main_trajectory(&corrupt_key));
    assert!(!TRAJECTORY_CACHE.lock_recover().contains_key(&corrupt_key));

    let empty_schema_db = fixture.app.join("conversations/empty-schema.db");
    {
        let conn = rusqlite::Connection::open(&empty_schema_db).unwrap();
        conn.execute_batch("CREATE TABLE unrelated(id INTEGER);")
            .unwrap();
    }
    let empty_schema_key = empty_schema_db.canonicalize().unwrap();
    assert!(!is_non_main_trajectory(&empty_schema_key));
    assert_eq!(
        TRAJECTORY_CACHE
            .lock_recover()
            .get(&empty_schema_key)
            .map(|&(_, v)| v),
        Some(false)
    );

    // Degraded scan (unreadable conversation_summaries.db -> !index.has_db):
    // deleted files are still pruned while existing binary-only files stay cached.
    fs::write(fixture.app.join("conversation_summaries.db"), b"corrupt").unwrap();
    let wal_key = wal_db.canonicalize().unwrap();
    fs::remove_file(&wal_db).unwrap();
    let _ = fs::remove_file(wal_sibling_path(&wal_db));
    let _ = fs::remove_file(wal_db.with_extension("db-shm"));
    let _ = scan_root(&scan_brain, &ResumeMode::Default);
    {
        let cache = TRAJECTORY_CACHE.lock_recover();
        assert!(!cache.contains_key(&wal_key));
        assert!(cache.contains_key(&empty_schema_key));
    }

    // Even if the entire conversations/ directory was deleted, trajectory_cache_key walks up
    // to the nearest existing ancestor (app_dir) so symlinked paths still normalize cleanly.
    fs::remove_dir_all(fixture.app.join("conversations")).unwrap();
    let expected_after_dir_removal = fixture
        .app
        .canonicalize()
        .unwrap()
        .join("conversations")
        .join("empty-schema.db");
    assert_eq!(
        trajectory_cache_key(
            &scan_brain
                .parent()
                .unwrap()
                .join("conversations")
                .join("empty-schema.db")
        ),
        expected_after_dir_removal
    );
    let _ = scan_root(&scan_brain, &ResumeMode::Default);
    assert!(!TRAJECTORY_CACHE
        .lock_recover()
        .contains_key(&empty_schema_key));

    drop(raw_symlink_key);
}

#[test]
fn agy_skips_immutable_fallback_when_nonempty_wal_exists_without_shm() {
    if crate::config::sqlite_unsupported_in_temp_dir() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let live_dir = dir.path().join("live");
    let crash_dir = dir.path().join("crash");
    fs::create_dir_all(&live_dir).unwrap();
    fs::create_dir_all(crash_dir.join("conversations")).unwrap();

    let live_db = live_dir.join("conversation_summaries.db");
    {
        let conn = rusqlite::Connection::open(&live_db).unwrap();
        let _: String = conn
            .query_row("PRAGMA journal_mode=WAL", [], |row| row.get(0))
            .unwrap();
        conn.execute_batch(
                "PRAGMA wal_autocheckpoint=0;
                 CREATE TABLE conversation_summaries(
                     conversation_id TEXT,
                     title TEXT,
                     workspace_uris TEXT,
                     preview TEXT,
                     last_modified_time TEXT,
                     step_count INTEGER,
                     nesting_depth INTEGER,
                     agent_name TEXT
                 );
                 INSERT INTO conversation_summaries VALUES
                     ('persisted-1', 'Persisted Title', '[]', 'hi', '2026-11-08T01:00:00Z', 2, 0, '');
                 PRAGMA wal_checkpoint(TRUNCATE);
                 INSERT INTO conversation_summaries VALUES
                     ('wal-only-2', 'WAL Only Title', '[]', 'wal', '2026-11-08T01:05:00Z', 3, 0, '');",
            )
            .unwrap();
        let live_wal = wal_sibling_path(&live_db);
        assert!(
            fs::metadata(&live_wal).unwrap().len() > 0,
            "expected uncheckpointed rows in -wal"
        );
        // Copy .db + non-empty -wal without -shm to simulate an abnormal crash.
        fs::copy(&live_db, crash_dir.join("conversation_summaries.db")).unwrap();
        fs::copy(&live_wal, crash_dir.join("conversation_summaries.db-wal")).unwrap();
    }

    let crash_summaries = crash_dir.join("conversation_summaries.db");
    let ro_flags =
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX;

    // Cross-platform check: immutable fallback refuses non-empty -wal.
    assert!(has_nonempty_wal(&crash_summaries));
    assert!(open_db_immutable(&crash_summaries, ro_flags).is_none());

    for (id, prompt) in [
        ("persisted-1", "persisted prompt"),
        ("wal-only-2", "wal only prompt"),
    ] {
        write_jsonl(
            &crash_dir
                .join("brain")
                .join(id)
                .join(".system_generated/logs/transcript_full.jsonl"),
            &[json!({
                "step_index": 0,
                "type": "USER_INPUT",
                "created_at": "2026-11-08T01:00:00Z",
                "content": format!("<USER_REQUEST>\n{prompt}\n</USER_REQUEST>")
            })],
        );
    }

    // Non-empty -wal without -shm on conversations/<id>.db as well.
    let live_conv = live_dir.join("side-wal.db");
    let crash_conv = crash_dir.join("conversations/side-wal.db");
    {
        let conn = rusqlite::Connection::open(&live_conv).unwrap();
        let _: String = conn
            .query_row("PRAGMA journal_mode=WAL", [], |row| row.get(0))
            .unwrap();
        conn.execute_batch(
            "PRAGMA wal_autocheckpoint=0;
                 CREATE TABLE trajectory_meta(trajectory_id TEXT, trajectory_type INTEGER);
                 PRAGMA wal_checkpoint(TRUNCATE);
                 INSERT INTO trajectory_meta VALUES ('side-wal', 22);",
        )
        .unwrap();
        let live_wal = wal_sibling_path(&live_conv);
        assert!(fs::metadata(&live_wal).unwrap().len() > 0);
        fs::copy(&live_conv, &crash_conv).unwrap();
        fs::copy(&live_wal, wal_sibling_path(&crash_conv)).unwrap();
    }
    assert!(open_db_immutable(&crash_conv, ro_flags).is_none());

    // End-to-end check on Unix (non-root): a read-only directory prevents SQLite from
    // creating `-shm` in `SQLITE_OPEN_READ_ONLY`, forcing `SQLITE_CANTOPEN` -> immutable
    // fallback. With a non-empty `-wal`, `open_db` must return `None` so `scan_root` falls
    // back to transcripts and does not hide `wal-only-2`.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;

        struct RestorePerms(Vec<PathBuf>);
        impl Drop for RestorePerms {
            fn drop(&mut self) {
                for p in &self.0 {
                    let _ = fs::set_permissions(p, fs::Permissions::from_mode(0o755));
                }
            }
        }

        let conv_dir = crash_dir.join("conversations");
        let _guard = RestorePerms(vec![crash_dir.clone(), conv_dir.clone()]);
        fs::set_permissions(&crash_dir, fs::Permissions::from_mode(0o555)).unwrap();
        fs::set_permissions(&conv_dir, fs::Permissions::from_mode(0o555)).unwrap();

        // Skip only if running as root where mode 0555 still allows file creation.
        let dir_is_enforced_ro = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(crash_dir.join(".perm_probe"))
            .is_err();
        if dir_is_enforced_ro {
            // Confirm the initial read-only probe actually hits SQLITE_CANTOPEN so
            // `open_db` must rely on `open_db_immutable`'s `-wal` guard.
            let probe_err = rusqlite::Connection::open_with_flags(&crash_summaries, ro_flags)
                .and_then(|c| c.prepare("SELECT 1 FROM sqlite_master LIMIT 1").map(|_| ()))
                .unwrap_err();
            assert!(
                    matches!(
                        probe_err,
                        rusqlite::Error::SqliteFailure(err, _)
                            if err.code == rusqlite::ErrorCode::CannotOpen
                    ),
                    "expected SQLITE_CANTOPEN on WAL DB without -shm in read-only dir, got {probe_err:?}"
                );
            assert!(open_db(&crash_summaries).is_none());
            let mut sessions = scan_root(&crash_dir.join("brain"), &ResumeMode::Default);
            sessions.sort_by(|a, b| a.session_id.cmp(&b.session_id));
            let ids: Vec<_> = sessions.iter().map(|s| s.session_id.as_str()).collect();
            assert_eq!(ids, ["persisted-1", "wal-only-2"]);

            let canon_conv = crash_conv.canonicalize().unwrap();
            assert!(open_db(&canon_conv).is_none());
            assert!(!is_non_main_trajectory(&canon_conv));
            assert!(!TRAJECTORY_CACHE.lock_recover().contains_key(&canon_conv));

            // Truncate -wal to 0 bytes (still no -shm, still read-only dir):
            // immutable=1 fallback must now succeed and read the checkpointed DB.
            fs::set_permissions(&crash_dir, fs::Permissions::from_mode(0o755)).unwrap();
            fs::write(crash_dir.join("conversation_summaries.db-wal"), b"").unwrap();
            fs::set_permissions(&crash_dir, fs::Permissions::from_mode(0o555)).unwrap();

            assert!(open_db(&crash_summaries).is_some());
            let sessions = scan_root(&crash_dir.join("brain"), &ResumeMode::Default);
            assert_eq!(sessions.len(), 1);
            assert_eq!(sessions[0].session_id, "persisted-1");
            assert_eq!(sessions[0].title.as_deref(), Some("Persisted Title"));
        }
    }

    // Cross-platform check: 0-byte -wal allows immutable=1 fallback and reads persisted row.
    fs::write(crash_dir.join("conversation_summaries.db-wal"), b"").unwrap();
    assert!(!has_nonempty_wal(&crash_summaries));
    let conn = open_db_immutable(&crash_summaries, ro_flags).unwrap();
    let count: i64 = conn
        .query_row("SELECT count(*) FROM conversation_summaries", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(count, 1);
    drop(conn);

    // Corrupt file must also fail open_db_immutable's sqlite_master probe.
    let bad_db = crash_dir.join("corrupt.db");
    fs::write(&bad_db, b"not sqlite").unwrap();
    assert!(open_db_immutable(&bad_db, ro_flags).is_none());
}

#[test]
fn agy_maps_run_shell_command_like_run_command() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir
        .path()
        .join("shell-1/.system_generated/logs/transcript_full.jsonl");
    write_jsonl(
        &file,
        &[
            json!({
                "step_index": 0, "type": "PLANNER_RESPONSE",
                "tool_calls": [
                    {
                        "id": "sh-search",
                        "name": "run_shell_command",
                        "args": {"CommandLine": "rg -n TRAJECTORY_CACHE src-tauri", "toolSummary": "Search cache"}
                    },
                    {
                        "id": "sh-cmd",
                        "name": "run_shell_command",
                        "args": {"CommandLine": "cargo test --lib agy", "Cwd": "/repo/src-tauri"}
                    },
                    {
                        "id": "sh-grep",
                        "name": "run_shell_command",
                        "args": {"command": "grep -n open_db agy.rs", "description": "Find open_db"}
                    },
                    {
                        "id": "sh-after",
                        "name": "read_file",
                        "args": {"Path": "/repo/README.md"}
                    }
                ]
            }),
            json!({
                "step_index": 1, "type": "GENERIC", "status": "DONE",
                "content": "Created At: 2026-11-20T01:00:00Z\nCommand exited with code 1.\nOutput:\nno matches"
            }),
            json!({
                "step_index": 2, "type": "RUN_COMMAND", "source": "MODEL", "status": "DONE",
                "exit_code": 2, "content": "cargo failed"
            }),
            json!({
                "step_index": 3, "type": "RUN_SHELL_COMMAND", "source": "MODEL", "status": "DONE",
                "content": "Created At: 2026-11-20T01:00:02Z\nThe command completed successfully.\nOutput:\nmatch"
            }),
            json!({
                "step_index": 4, "type": "GENERIC", "status": "DONE",
                "content": "# README"
            }),
        ],
    );

    let messages = load_messages(&file).unwrap();
    assert_eq!(messages.len(), 5);
    let calls: Vec<_> = messages[0].blocks.iter().map(call_tuple).collect();
    assert_eq!(
        calls,
        [
            (
                "sh-search",
                ToolKind::Search,
                "rg -n TRAJECTORY_CACHE src-tauri",
                Some("Search cache"),
                None,
                None
            ),
            (
                "sh-cmd",
                ToolKind::Shell,
                "cargo test --lib agy",
                Some("/repo/src-tauri"),
                None,
                None
            ),
            (
                "sh-grep",
                ToolKind::Search,
                "grep -n open_db agy.rs",
                Some("Find open_db"),
                None,
                None
            ),
            (
                "sh-after",
                ToolKind::Read,
                "/repo/README.md",
                None,
                None,
                None
            ),
        ]
    );
    assert_eq!(messages[1].role, "tool");
    assert_eq!(result_tuple(&messages[1]).0, "sh-search");
    assert_eq!(result_tuple(&messages[1]).1, ToolStatus::Error);
    assert!(matches!(
        messages[1].blocks[0],
        SessionBlock::ToolResult {
            exit_code: Some(1),
            ..
        }
    ));
    assert_eq!(messages[2].role, "tool");
    assert_eq!(result_tuple(&messages[2]).0, "sh-cmd");
    assert_eq!(result_tuple(&messages[2]).1, ToolStatus::Error);
    assert!(matches!(
        messages[2].blocks[0],
        SessionBlock::ToolResult {
            exit_code: Some(2),
            ..
        }
    ));
    assert_eq!(messages[3].role, "tool");
    assert_eq!(result_tuple(&messages[3]).0, "sh-grep");
    assert_eq!(result_tuple(&messages[3]).1, ToolStatus::Success);
    assert!(matches!(
        messages[3].blocks[0],
        SessionBlock::ToolResult {
            exit_code: Some(0),
            ..
        }
    ));
    assert_eq!(messages[4].role, "tool");
    assert_eq!(result_tuple(&messages[4]).0, "sh-after");
    assert_eq!(result_tuple(&messages[4]).1, ToolStatus::Success);
}

#[test]
fn agy_discovers_t3_code_and_standalone_acp_roots_deduplicating_t3_home_and_skipping_symlinks() {
    let home = tempfile::tempdir().unwrap();
    let default_t3 = home.path().join(".t3");
    let custom_t3 = home.path().join("custom-t3");
    let key_profiles = home.path().join(".cc-switch/agy");
    let key_profile = key_profiles.join("relay");
    let userdata_inst_b = default_t3.join("userdata/providers/antigravity/inst-b");
    let userdata_inst_a = default_t3.join("userdata/providers/antigravity/inst-a");
    let dev_inst = custom_t3.join("dev/providers/antigravity/dev-inst");
    for dir in [&key_profile, &userdata_inst_b, &userdata_inst_a, &dev_inst] {
        fs::create_dir_all(dir).unwrap();
    }
    // Non-directory entries and symlinked instance directories must be skipped.
    fs::write(
        default_t3.join("userdata/providers/antigravity/not-a-dir"),
        b"",
    )
    .unwrap();
    #[cfg(unix)]
    {
        let outside = tempfile::tempdir().unwrap();
        std::os::unix::fs::symlink(
            outside.path(),
            default_t3.join("userdata/providers/antigravity/symlink-inst"),
        )
        .unwrap();
        let t3_link = home.path().join("t3-link");
        std::os::unix::fs::symlink(&default_t3, &t3_link).unwrap();
        assert_eq!(
            collect_t3_code_homes(home.path(), Some(t3_link)),
            vec![home.path().join("t3-link")]
        );
    }

    assert_eq!(
        collect_t3_code_homes(home.path(), Some(default_t3.clone())),
        vec![default_t3.clone()]
    );
    let t3_homes = collect_t3_code_homes(home.path(), Some(custom_t3.clone()));
    assert_eq!(t3_homes, vec![custom_t3.clone(), default_t3.clone()]);

    let cli = home.path().join(".gemini/antigravity-cli");
    let sources = session_sources_for(cli.clone(), None, &key_profiles, &t3_homes, &[]);
    assert_eq!(
        sources,
        vec![
            SessionSource {
                root: cli.join("brain"),
                resume: ResumeMode::Default,
            },
            SessionSource {
                root: home.path().join(".gemini/antigravity/brain"),
                resume: ResumeMode::Unsupported,
            },
            SessionSource {
                root: home.path().join(".gemini/antigravity-ide/brain"),
                resume: ResumeMode::Unsupported,
            },
            SessionSource {
                root: home.path().join(".gemini/antigravity-acp/brain"),
                resume: ResumeMode::Unsupported,
            },
            SessionSource {
                root: key_profile.join("antigravity-cli/brain"),
                resume: ResumeMode::PrivateProfile(key_profile),
            },
            SessionSource {
                root: dev_inst.join("antigravity-acp/brain"),
                resume: ResumeMode::Unsupported,
            },
            SessionSource {
                root: userdata_inst_a.join("antigravity-acp/brain"),
                resume: ResumeMode::Unsupported,
            },
            SessionSource {
                root: userdata_inst_b.join("antigravity-acp/brain"),
                resume: ResumeMode::Unsupported,
            },
        ]
    );
}

#[test]
#[serial_test::serial]
fn agy_scans_t3_code_acp_sessions_without_resume_command_unwraps_t3_prompts_and_refuses_delete() {
    if crate::config::sqlite_unsupported_in_temp_dir() {
        return;
    }
    let home = crate::test_support::TestHome::new();
    let acp_app = home
        .path()
        .join(".t3/userdata/providers/antigravity/inst-hash-1/antigravity-acp");
    let brain = acp_app.join("brain");
    let convs = acp_app.join("conversations");
    let project = home.path().join("workspace").join("demo");
    fs::create_dir_all(&convs).unwrap();
    fs::create_dir_all(&project).unwrap();
    let workspace_uris =
        serde_json::to_string(&[url::Url::from_file_path(&project).unwrap().to_string()]).unwrap();

    for id in ["t3-titled", "t3-untitled"] {
        fs::write(convs.join(format!("{id}.db")), b"").unwrap();
    }
    let db = rusqlite::Connection::open(acp_app.join("conversation_summaries.db")).unwrap();
    db.execute_batch(
        "CREATE TABLE conversation_summaries(
                conversation_id TEXT,
                title TEXT,
                workspace_uris TEXT,
                preview TEXT,
                last_modified_time TEXT,
                step_count INTEGER,
                nesting_depth INTEGER,
                agent_name TEXT
            );",
    )
    .unwrap();
    db.execute(
            "INSERT INTO conversation_summaries VALUES ('t3-titled','Titled T3 Thread',?1,'<t3_code_instructions>','2026-11-21 10:00:00+00:00',4,0,'')",
            [&workspace_uris],
        )
        .unwrap();
    db.execute(
            "INSERT INTO conversation_summaries VALUES ('t3-untitled','',?1,'<t3_code_instructions>','2026-11-21 10:05:00+00:00',2,0,'')",
            [&workspace_uris],
        )
        .unwrap();
    drop(db);

    let titled_file = brain.join("t3-titled/.system_generated/logs/transcript_full.jsonl");
    write_jsonl(
        &titled_file,
        &[
            json!({
                "step_index": 0,
                "type": "USER_INPUT",
                "created_at": "2026-11-21T10:00:00Z",
                "content": "<USER_REQUEST>\n<t3_code_instructions>\n## T3 Code rules\n</t3_code_instructions>\n\n<user_request>\nCheck Antigravity usage\n</user_request><runtime_info>info</runtime_info>\n</USER_REQUEST>\n<ADDITIONAL_METADATA>\ntime\n</ADDITIONAL_METADATA>"
            }),
            json!({
                "step_index": 1,
                "type": "PLANNER_RESPONSE",
                "status": "DONE",
                "content": "Checking now.",
                "input_tokens": 100,
                "output_tokens": 20
            }),
            json!({
                "step_index": 2,
                "type": "USER_INPUT",
                "created_at": "2026-11-21T10:01:00Z",
                "content": "<USER_REQUEST>\nFollow up question\n</USER_REQUEST>"
            }),
        ],
    );
    write_jsonl(
        &brain.join("t3-untitled/.system_generated/logs/transcript_full.jsonl"),
        &[json!({
            "step_index": 0,
            "type": "USER_INPUT",
            "created_at": "2026-11-21T10:05:00Z",
            "content": "<USER_REQUEST>\n<t3_code_instructions>\nrules\n</t3_code_instructions>\n\n<user_request>\nUntitled prompt text\n</user_request>\n</USER_REQUEST>"
        })],
    );
    write_jsonl(
        &brain.join("t3-subagent/.system_generated/logs/transcript_full.jsonl"),
        &[json!({
            "step_index": 0,
            "type": "SYSTEM_MESSAGE",
            "content": "subagent task"
        })],
    );

    let mut sessions = scan_sessions();
    sessions.sort_by(|a, b| a.session_id.cmp(&b.session_id));
    assert_eq!(sessions.len(), 2);

    assert_eq!(sessions[0].session_id, "t3-titled");
    assert_eq!(sessions[0].title.as_deref(), Some("Titled T3 Thread"));
    assert_eq!(sessions[0].summary, None);
    assert_eq!(sessions[0].resume_command, None);
    assert_eq!(
        sessions[0].project_dir.as_deref().map(Path::new),
        Some(project.as_path())
    );

    assert_eq!(sessions[1].session_id, "t3-untitled");
    assert_eq!(sessions[1].title.as_deref(), Some("Untitled prompt text"));
    assert_eq!(sessions[1].summary.as_deref(), Some("Untitled prompt text"));
    assert_eq!(sessions[1].resume_command, None);

    // validate_source accepts the discovered T3 Code ACP transcript via session_roots().
    let source_path = sessions[0].source_path.as_deref().unwrap();
    assert!(crate::session_manager::content::validate_source("agy", source_path).is_ok());

    let messages = load_messages(Path::new(source_path)).unwrap();
    assert_eq!(messages[0].content, "Check Antigravity usage");
    assert_eq!(messages[2].content, "Follow up question");

    // Usage sync sees main and subagent transcripts alike.
    let mut transcript_ids: Vec<_> = transcript_files().into_iter().map(|(id, _)| id).collect();
    transcript_ids.sort();
    assert_eq!(transcript_ids, ["t3-subagent", "t3-titled", "t3-untitled"]);

    // ACP sessions remain read-only for deletion.
    let delete_err = delete_session(
        &brain.canonicalize().unwrap(),
        &titled_file.canonicalize().unwrap(),
        "t3-titled",
    )
    .unwrap_err();
    assert!(delete_err.contains("Delete this session in Antigravity"));
    assert!(titled_file.is_file());
}

#[test]
#[serial_test::serial]
fn agy_lists_orca_slots_once_and_prefers_them_over_a_left_behind_original() {
    let home = crate::test_support::TestHome::new();
    let [slots, fallback] = <[PathBuf; 2]>::try_from(orca_slot_roots()).unwrap();
    assert!(slots.starts_with(home.path()) && slots.ends_with("orca/agy-sessions"));
    let log = ".system_generated/logs/transcript_full.jsonl";
    let prompt = |text: &str| json!({"step_index": 0, "type": "USER_INPUT", "content": text});
    let slot = slots.join("0123456789abcdef0123456789abcdef");
    let moved = slot.join("brain/moved").join(log);
    write_jsonl(&moved, &[prompt("continued in Orca")]);
    let cli = home.path().join(".gemini/antigravity-cli/brain");
    write_jsonl(&cli.join("moved").join(log), &[prompt("original")]);
    write_jsonl(&cli.join("cli-only").join(log), &[prompt("cli")]);
    write_jsonl(
        &fallback
            .join("fedcba9876543210fedcba9876543210/brain/other-drive")
            .join(log),
        &[prompt("other drive")],
    );
    // Not an Orca slot name.
    write_jsonl(
        &fallback.join("notes/brain/unrelated").join(log),
        &[prompt("unrelated")],
    );

    let mut sessions = scan_sessions();
    sessions.sort_by(|a, b| a.session_id.cmp(&b.session_id));
    let listed: Vec<_> = sessions
        .iter()
        .map(|s| {
            (
                s.session_id.as_str(),
                s.title.as_deref().unwrap(),
                s.resume_command.is_some(),
            )
        })
        .collect();
    assert_eq!(
        listed,
        [
            ("cli-only", "cli", true),
            ("moved", "continued in Orca", false),
            ("other-drive", "other drive", false),
        ]
    );

    let source = sessions[1].source_path.as_deref().unwrap();
    assert_eq!(Path::new(source), moved);
    assert!(crate::session_manager::content::validate_source("agy", source).is_ok());
    assert!(crate::session_manager::delete_session("agy", "moved", source).is_err());
    assert!(moved.is_file());
}

#[test]
#[serial_test::serial]
fn custom_agy_override_root_includes_gemini_dir_in_resume_command() {
    let dir = tempfile::tempdir().unwrap();
    let _env = crate::test_support::EnvVars::new().set("CC_SWITCH_TEST_HOME", dir.path());

    let prev = crate::settings::get_settings();
    for (label, suffix) in [("config-sub", "config"), ("root-dir", "")] {
        let custom_root = dir.path().join(format!("custom-agy-{label}"));
        let override_setting = if suffix.is_empty() {
            custom_root.clone()
        } else {
            custom_root.join(suffix)
        };

        let mut next = prev.clone();
        next.agy_config_dir = Some(override_setting.to_string_lossy().into_owned());
        crate::settings::update_settings(next).unwrap();

        let conv_id = format!("conv-{label}");
        let transcript = custom_root
            .join("antigravity-cli/brain")
            .join(&conv_id)
            .join(".system_generated/logs/transcript_full.jsonl");
        fs::create_dir_all(transcript.parent().unwrap()).unwrap();
        fs::write(
            &transcript,
            "{\"step_index\":0,\"type\":\"USER_INPUT\",\"content\":\"resume check\"}\n",
        )
        .unwrap();

        let sessions = scan_sessions();
        let found = sessions
            .iter()
            .find(|session| session.session_id == conv_id)
            .expect("custom root session scanned");
        assert_eq!(
            found.resume_command,
            Some(crate::agy_config::resume_command(
                Some(&custom_root),
                &conv_id
            ))
        );
    }

    crate::settings::update_settings(prev).unwrap();
}
