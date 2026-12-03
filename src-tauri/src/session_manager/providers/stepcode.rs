//! Step Code 会话：格式沿用 Pi（会话树、活动分支、转录块），共用 `pi::Dialect`。

use super::pi::{self, Dialect, SessionLayout, SessionRootResolution};
use crate::session_manager::{SessionMessage, SessionMeta};
use std::path::{Path, PathBuf};

pub(crate) const STEPCODE: Dialect = Dialect {
    provider_id: "stepcode",
    label: "Step Code",
    resolve_root: resolve_session_root,
    resume_command,
    title_slot: false,
    model_selector: false,
};

fn resolve_session_root() -> SessionRootResolution {
    let home = crate::config::get_home_dir();
    if let Some(raw) = std::env::var_os("STEP_CODING_AGENT_SESSION_DIR") {
        let value = raw.to_string_lossy();
        let trimmed = value.trim();
        if !trimmed.is_empty() {
            return pi::classify_configured_session_dir(
                STEPCODE.label,
                trimmed,
                &home,
                "environment",
            );
        }
    }

    match crate::stepcode_config::read_stepcode_native_defaults() {
        Ok(defaults) => {
            if let Some(value) = defaults.session_dir.filter(|value| !value.is_empty()) {
                return pi::classify_configured_session_dir(
                    STEPCODE.label,
                    &value,
                    &home,
                    "config.toml",
                );
            }
        }
        Err(error) => {
            return SessionRootResolution::Unavailable {
                reason: error.to_string(),
            };
        }
    }

    match crate::stepcode_config::get_stepcode_agent_dir() {
        Ok(agent_dir) => SessionRootResolution::Available {
            root: agent_dir.join("sessions"),
            layout: SessionLayout::ProjectDirectories,
        },
        Err(error) => SessionRootResolution::Unavailable {
            reason: error.to_string(),
        },
    }
}

pub fn session_roots() -> Vec<PathBuf> {
    pi::session_roots_for(&STEPCODE)
}

pub fn scan_sessions() -> Vec<SessionMeta> {
    pi::scan_sessions_for(&STEPCODE)
}

pub(crate) fn scan_sessions_with_status(status: &mut super::utils::ScanStatus) -> Vec<SessionMeta> {
    pi::scan_sessions_for_with_status(&STEPCODE, status)
}

pub fn load_messages(path: &Path) -> Result<Vec<SessionMessage>, String> {
    pi::load_messages_for(&STEPCODE, path)
}

pub fn delete_session(root: &Path, path: &Path, session_id: &str) -> Result<bool, String> {
    pi::delete_session_for(&STEPCODE, root, path, session_id)
}

fn nonempty_env(name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

fn resume_command(source: &str) -> Result<String, String> {
    let home = crate::config::get_home_dir();
    let agent_dir =
        crate::stepcode_config::get_stepcode_agent_dir().map_err(|error| error.to_string())?;
    let default_agent_dir = home.join(".stepcode").join("agent");

    let mut variables: Vec<(&str, String)> = Vec::new();
    if nonempty_env("STEP_CODING_AGENT_DIR").is_some() {
        variables.push((
            "STEP_CODING_AGENT_DIR",
            agent_dir.to_string_lossy().into_owned(),
        ));
    } else if let Some(config_dir) = nonempty_env("STEPCODE_CONFIG_DIR") {
        let expected_agent = home
            .join(config_dir.trim_start_matches(['/', '\\']))
            .join("agent");
        if agent_dir == expected_agent {
            if agent_dir != default_agent_dir {
                variables.push(("STEPCODE_CONFIG_DIR", config_dir));
            }
        } else if agent_dir != default_agent_dir {
            variables.push((
                "STEP_CODING_AGENT_DIR",
                agent_dir.to_string_lossy().into_owned(),
            ));
        }
    } else if agent_dir != default_agent_dir {
        variables.push((
            "STEP_CODING_AGENT_DIR",
            agent_dir.to_string_lossy().into_owned(),
        ));
    }

    if let Some(session_dir) = nonempty_env("STEP_CODING_AGENT_SESSION_DIR") {
        variables.push(("STEP_CODING_AGENT_SESSION_DIR", session_dir));
    }

    Ok(format_resume_command(source, &variables))
}

fn format_resume_command(source: &str, variables: &[(&str, String)]) -> String {
    #[cfg(windows)]
    {
        let escaped_source = source.replace('\'', "''");
        if variables.is_empty() {
            format!("step --session '{escaped_source}'")
        } else {
            let assignments = variables
                .iter()
                .map(|(name, value)| format!("$env:{name}='{}'", value.replace('\'', "''")))
                .collect::<Vec<_>>()
                .join("; ");
            format!("{assignments}; step --session '{escaped_source}'")
        }
    }
    #[cfg(not(windows))]
    {
        use crate::session_manager::terminal::shell_escape;
        let escaped_source = shell_escape(source);
        if variables.is_empty() {
            format!("step --session {escaped_source}")
        } else {
            let assignments = variables
                .iter()
                .map(|(name, value)| format!("{name}={}", shell_escape(value)))
                .collect::<Vec<_>>()
                .join(" ");
            format!("{assignments} step --session {escaped_source}")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session_manager::model::SessionBlock;
    use crate::stepcode_config::test_support::TestAgentDir;
    use serde_json::{json, Value};
    use serial_test::serial;
    use std::fs;

    struct SavedEnv(Vec<(&'static str, Option<std::ffi::OsString>)>);

    impl SavedEnv {
        fn set(entries: &[(&'static str, Option<&str>)]) -> Self {
            let saved = entries
                .iter()
                .map(|(name, _)| (*name, std::env::var_os(name)))
                .collect();
            for (name, value) in entries {
                match value {
                    Some(value) => std::env::set_var(name, value),
                    None => std::env::remove_var(name),
                }
            }
            Self(saved)
        }
    }

    impl Drop for SavedEnv {
        fn drop(&mut self) {
            for (name, previous) in &self.0 {
                match previous {
                    Some(previous) => std::env::set_var(name, previous),
                    None => std::env::remove_var(name),
                }
            }
        }
    }

    fn write_records(path: &Path, records: &[Value]) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(
            path,
            records
                .iter()
                .map(|record| format!("{record}\n"))
                .collect::<String>(),
        )
        .unwrap();
    }

    fn header(id: &str) -> Value {
        json!({
            "type": "session",
            "version": 3,
            "id": id,
            "timestamp": "2026-10-10T18:00:00Z",
            "cwd": "/repo"
        })
    }

    #[test]
    #[serial]
    fn scans_loads_active_branch_and_deletes_session() {
        let _agent = TestAgentDir::new();
        let _env = SavedEnv::set(&[
            ("STEP_CODING_AGENT_DIR", None),
            ("STEPCODE_CONFIG_DIR", None),
            ("STEP_CODING_AGENT_SESSION_DIR", None),
        ]);

        let root = session_roots().remove(0);
        let file = root.join("project-a").join("2026-10-10_step-1.jsonl");
        write_records(
            &file,
            &[
                header("step-1"),
                json!({"type": "session_info", "id": "info-1", "parentId": null, "name": "Step Code Session"}),
                json!({"type": "message", "id": "u1", "parentId": "info-1", "timestamp": "2026-10-10T18:00:01Z", "message": {"role": "user", "content": [{"type": "text", "text": "Run pwd"}]}}),
                json!({"type": "message", "id": "dead", "parentId": "u1", "timestamp": "2026-10-10T18:00:02Z", "message": {"role": "assistant", "content": [{"type": "text", "text": "Abandoned"}]}}),
                json!({"type": "custom", "customType": "step.activity", "id": "act-1", "parentId": "u1", "data": {"kind": "tool"}}),
                json!({"type": "message", "id": "a1", "parentId": "act-1", "timestamp": "2026-10-10T18:00:03Z", "message": {"role": "assistant", "content": [{"type": "toolCall", "id": "c1", "name": "bash", "arguments": {"command": "pwd"}}]}}),
                json!({"type": "message", "id": "r1", "parentId": "a1", "timestamp": "2026-10-10T18:00:04Z", "message": {"role": "toolResult", "toolCallId": "c1", "toolName": "bash", "content": [{"type": "text", "text": "/repo"}], "isError": false}}),
            ],
        );

        let sessions = scan_sessions();
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0].provider_id, "stepcode");
        assert_eq!(sessions[0].session_id, "step-1");
        assert_eq!(sessions[0].title.as_deref(), Some("Step Code Session"));
        assert_eq!(sessions[0].project_dir.as_deref(), Some("/repo"));

        let messages = load_messages(&file).unwrap();
        assert!(!messages
            .iter()
            .any(|message| message.id.as_deref() == Some("dead")));
        assert_eq!(messages[0].content, "Run pwd");
        assert!(messages
            .iter()
            .flat_map(|message| &message.blocks)
            .any(|block| matches!(block, SessionBlock::ToolCall { id, .. } if id == "c1")));
        assert!(messages.iter().flat_map(|message| &message.blocks).any(
            |block| matches!(block, SessionBlock::ToolResult { preview, .. } if preview == "/repo")
        ));

        assert!(delete_session(&root, &file, "wrong-id").is_err());
        assert!(file.exists());
        assert!(delete_session(&root, &file, "step-1").unwrap());
        assert!(!file.exists());
        assert!(scan_sessions().is_empty());
    }

    #[test]
    #[serial]
    fn resolves_env_session_dir_and_config_toml_session_dir() {
        let _agent = TestAgentDir::new();
        let _env = SavedEnv::set(&[
            ("STEP_CODING_AGENT_DIR", None),
            ("STEPCODE_CONFIG_DIR", None),
            ("STEP_CODING_AGENT_SESSION_DIR", None),
        ]);

        let config_path = crate::stepcode_config::get_stepcode_config_path().unwrap();
        let config_dir = tempfile::tempdir().unwrap();
        let config_dir_escaped = config_dir.path().to_string_lossy().replace('\\', "\\\\");
        fs::write(
            &config_path,
            format!("sessionDir = \"{config_dir_escaped}\"\n"),
        )
        .unwrap();
        write_records(&config_dir.path().join("cfg.jsonl"), &[header("cfg-id")]);
        write_records(
            &config_dir.path().join("nested/ignored.jsonl"),
            &[header("ignored")],
        );

        assert_eq!(session_roots(), vec![config_dir.path().to_path_buf()]);
        let sessions = scan_sessions();
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0].session_id, "cfg-id");

        // Relative config.toml sessionDir requires project context and does not fall back.
        fs::write(&config_path, "sessionDir = \".stepcode/local-sessions\"\n").unwrap();
        assert!(matches!(
            resolve_session_root(),
            SessionRootResolution::RequiresProjectContext { ref configured_path }
                if configured_path == ".stepcode/local-sessions"
        ));
        assert!(session_roots().is_empty());

        // STEP_CODING_AGENT_SESSION_DIR takes precedence over config.toml.
        let env_dir = tempfile::tempdir().unwrap();
        let _override_env = SavedEnv::set(&[(
            "STEP_CODING_AGENT_SESSION_DIR",
            Some(env_dir.path().to_str().unwrap()),
        )]);
        write_records(&env_dir.path().join("env.jsonl"), &[header("env-id")]);
        assert_eq!(session_roots(), vec![env_dir.path().to_path_buf()]);
        let env_sessions = scan_sessions();
        assert_eq!(env_sessions.len(), 1);
        assert_eq!(env_sessions[0].session_id, "env-id");

        // Relative STEP_CODING_AGENT_SESSION_DIR requires project context.
        let _relative_env =
            SavedEnv::set(&[("STEP_CODING_AGENT_SESSION_DIR", Some("rel-sessions"))]);
        assert!(matches!(
            resolve_session_root(),
            SessionRootResolution::RequiresProjectContext { ref configured_path }
                if configured_path == "rel-sessions"
        ));
        assert!(session_roots().is_empty());
    }

    #[cfg(unix)]
    #[test]
    #[serial]
    fn resume_command_preserves_env_and_escapes_special_characters() {
        let _agent = TestAgentDir::new();
        let custom_sessions = tempfile::tempdir().unwrap();
        let _env = SavedEnv::set(&[
            ("STEP_CODING_AGENT_DIR", None),
            ("STEPCODE_CONFIG_DIR", None),
            (
                "STEP_CODING_AGENT_SESSION_DIR",
                Some(custom_sessions.path().to_str().unwrap()),
            ),
        ]);

        let agent_dir = crate::stepcode_config::get_stepcode_agent_dir().unwrap();
        let source = custom_sessions.path().join("quote'$(false) name.jsonl");
        let command = resume_command(source.to_str().unwrap()).unwrap();
        let shell = format!(
            "step() {{ printf '%s\\n' \"$STEP_CODING_AGENT_DIR\" \"$STEP_CODING_AGENT_SESSION_DIR\" \"$@\"; }}; {command}"
        );
        let result = std::process::Command::new("sh")
            .arg("-c")
            .arg(shell)
            .output()
            .unwrap();
        assert!(result.status.success());
        assert_eq!(
            String::from_utf8(result.stdout)
                .unwrap()
                .lines()
                .collect::<Vec<_>>(),
            vec![
                agent_dir.to_str().unwrap(),
                custom_sessions.path().to_str().unwrap(),
                "--session",
                source.to_str().unwrap(),
            ]
        );

        // Plain command with no env overrides omits prefixes.
        assert_eq!(
            format_resume_command("/tmp/a'b.jsonl", &[]),
            "step --session '/tmp/a'\\''b.jsonl'"
        );
    }

    #[cfg(windows)]
    #[test]
    #[serial]
    fn resume_command_uses_powershell_syntax_on_windows() {
        let vars = vec![
            (
                "STEP_CODING_AGENT_DIR",
                r"C:\Users\o'brien\.step\agent".to_string(),
            ),
            (
                "STEP_CODING_AGENT_SESSION_DIR",
                r"C:\tmp\step sessions".to_string(),
            ),
        ];
        assert_eq!(
            format_resume_command(r"C:\tmp\quote'$(false).jsonl", &vars),
            "$env:STEP_CODING_AGENT_DIR='C:\\Users\\o''brien\\.step\\agent'; $env:STEP_CODING_AGENT_SESSION_DIR='C:\\tmp\\step sessions'; step --session 'C:\\tmp\\quote''$(false).jsonl'"
        );
        assert_eq!(
            format_resume_command(r"C:\tmp\s.jsonl", &[]),
            r"step --session 'C:\tmp\s.jsonl'"
        );
    }
}
