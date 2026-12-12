use super::*;
use crate::codex_config::get_codex_config_dir;
use crate::services::session_usage_codex::sync_codex_usage;
use crate::services::session_usage_codex::tests::{
    rollout_path, session_meta, token_count, turn_context_for_model_at, write_jsonl,
};
use std::fs;
use std::path::Path;

#[test]
#[serial_test::serial]
fn joycode_sessions_and_usage_stay_separate_across_archive_and_codex_reset() -> Result<(), AppError>
{
    use crate::services::session_usage::load_sync_cursors;
    use crate::{
        session_manager,
        test_support::{EnvVars, TestHome},
    };

    let home = TestHome::new();
    let joy_home = home.path().join("joycode-preview");
    let _env = EnvVars::new().set("JOYCODE_HOME", &joy_home);
    let db = Database::memory()?;
    let id = "019eeee0-1234-7000-8000-000000000001";
    let model = "team/DeepSeek-V4.1-Flash";
    let codex_path = rollout_path(&get_codex_config_dir().join("sessions"), id);
    let joy_path = rollout_path(&joy_home.join("sessions/2026/07/10"), id);
    for (path, input) in [(&codex_path, 200), (&joy_path, 100)] {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let mut usage = token_count(input, 20, 5);
        usage["payload"]["info"]["total_token_usage"]["cache_write_input_tokens"] = 10.into();
        write_jsonl(
            path,
            &[
                session_meta(id),
                turn_context_for_model_at(model, "2026-07-10T03:00:01Z"),
                serde_json::json!({"timestamp":"2026-07-10T03:00:01Z","type":"response_item","payload":{
                "type":"message","role":"user","content":[{"type":"input_text","text":"hello from a rollout"}]}}),
                usage,
            ],
        );
    }
    let titles = serde_json::json!({"id":id,"thread_name":"JoyCode title"});
    fs::write(joy_home.join("session_index.jsonl"), titles.to_string()).unwrap();
    let scan = || session_manager::providers::joycode::scan_sessions();
    let check_session = |path: &Path| {
        let sessions = scan();
        assert_eq!(sessions.len(), 1);
        let meta = &sessions[0];
        assert_eq!(meta.provider_id, "joycode");
        assert_eq!(meta.title.as_deref(), Some("JoyCode title"));
        assert_eq!(meta.source_path.as_deref().map(Path::new), Some(path));
        assert!(meta.resume_command.is_none());
        let loaded = session_manager::load_transcript("joycode", path.to_str().unwrap()).unwrap();
        assert!(loaded
            .transcript
            .messages
            .iter()
            .any(|m| m.content.contains("hello from a rollout")));
    };
    check_session(&joy_path);
    assert!(session_manager::load_transcript("joycode", codex_path.to_str().unwrap()).is_err());

    assert_eq!(sync_codex_usage(&db)?.imported, 1);
    let sync_joy = || sync_joycode_usage(&db, &load_sync_cursors(&db)?);
    assert_eq!(sync_joy()?.imported, 1);
    let summary = || {
        db.get_usage_summary(
            None,
            None,
            Some("joycode"),
            Some("JoyCode (Session)"),
            Some(model),
        )
    };
    let usage = summary()?;
    assert_eq!(
        (
            usage.total_requests,
            usage.total_input_tokens,
            usage.total_cache_read_tokens,
            usage.total_cache_creation_tokens,
            usage.total_output_tokens,
            usage.real_total_tokens
        ),
        (1, 70, 20, 10, 5, 105)
    );
    assert_eq!(
        db.get_usage_summary(None, None, Some("codex"), None, None)?
            .real_total_tokens,
        205
    );
    let archive = rollout_path(&joy_home.join("archived_sessions"), id);
    fs::create_dir_all(archive.parent().unwrap()).unwrap();
    fs::rename(joy_path, &archive).unwrap();
    check_session(&archive);
    assert_eq!(sync_joy()?.imported, 0);
    db.reset_codex_usage()?;
    assert!(load_sync_cursors(&db)?.contains_key(&RolloutApp::JoyCode.cursor_key(&archive)));
    assert_eq!(sync_joy()?.imported, 0);
    assert_eq!(summary()?.real_total_tokens, 105);
    assert_eq!(sync_codex_usage(&db)?.imported, 1);
    Ok(())
}
