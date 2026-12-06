//! Step Code 会话：格式沿用 Pi（会话树、活动分支、转录块），共用 `pi::Dialect`。

use super::pi::{self, Dialect, SessionLayout, SessionRootResolution};
use crate::session_manager::{SessionMessage, SessionMeta};
use std::cell::OnceCell;
use std::path::{Path, PathBuf};

pub(crate) const STEPCODE: Dialect = Dialect {
    provider_id: "stepcode",
    label: "Step Code",
    resolve_root: resolve_session_root,
    title_slot: false,
    model_selector: false,
};

fn nonempty_env(name: &str) -> Option<String> {
    std::env::var_os(name)
        .map(|v| v.to_string_lossy().trim().to_string())
        .filter(|v| !v.is_empty())
}

fn resolve_session_root() -> SessionRootResolution {
    let home = crate::config::get_home_dir();
    let classify =
        |v: &str, src| pi::classify_configured_session_dir(STEPCODE.label, v, &home, src);
    if let Some(dir) = nonempty_env("STEP_CODING_AGENT_SESSION_DIR") {
        return classify(&dir, "environment");
    }
    let unavail = |e: crate::AppError| SessionRootResolution::Unavailable {
        reason: e.to_string(),
    };
    match crate::stepcode_config::read_stepcode_session_dir() {
        Ok(Some(v)) if !v.is_empty() => return classify(&v, "config.toml"),
        Ok(_) => {}
        Err(e) => return unavail(e),
    }
    crate::stepcode_config::get_stepcode_agent_dir().map_or_else(unavail, |dir| {
        SessionRootResolution::Available {
            root: dir.join("sessions"),
            layout: SessionLayout::ProjectDirectories,
        }
    })
}

pub fn session_roots() -> Vec<PathBuf> {
    pi::session_roots_for(&STEPCODE)
}
pub fn scan_sessions() -> Vec<SessionMeta> {
    scan_sessions_with_status(&mut super::utils::ScanStatus::default())
}
pub(crate) fn scan_sessions_with_status(status: &mut super::utils::ScanStatus) -> Vec<SessionMeta> {
    let binary = OnceCell::new();
    pi::scan_sessions_for_with_status(&STEPCODE, status, &|source| {
        resume_command(
            source,
            binary
                .get_or_init(crate::commands::resolve_verified_step_binary)
                .as_deref(),
        )
    })
}
pub fn load_messages(path: &Path) -> Result<Vec<SessionMessage>, String> {
    pi::load_messages_for(&STEPCODE, path)
}
pub fn delete_session(root: &Path, path: &Path, session_id: &str) -> Result<bool, String> {
    pi::delete_session_for(&STEPCODE, root, path, session_id)
}

fn resume_command(source: &str, bin: Option<&Path>) -> Result<String, String> {
    let home = crate::config::get_home_dir();
    let agent = crate::stepcode_config::get_stepcode_agent_dir().map_err(|e| e.to_string())?;
    let agent_str = || agent.to_string_lossy().into_owned();
    let mut vars: Vec<(&str, String)> = Vec::new();
    if nonempty_env("STEP_CODING_AGENT_DIR").is_some() {
        vars.push(("STEP_CODING_AGENT_DIR", agent_str()));
    } else if agent != home.join(".stepcode").join("agent") {
        let cfg = nonempty_env("STEPCODE_CONFIG_DIR")
            .filter(|c| agent == home.join(c.trim_start_matches(['/', '\\'])).join("agent"));
        vars.push(match cfg {
            Some(c) => ("STEPCODE_CONFIG_DIR", c),
            None => ("STEP_CODING_AGENT_DIR", agent_str()),
        });
    }
    if let Some(dir) = nonempty_env("STEP_CODING_AGENT_SESSION_DIR") {
        vars.push(("STEP_CODING_AGENT_SESSION_DIR", dir));
    }
    Ok(format_resume_command(bin, source, &vars))
}

fn format_resume_command(bin: Option<&Path>, src: &str, vars: &[(&str, String)]) -> String {
    #[cfg(windows)]
    {
        let ps = |s: &str| format!("'{}'", s.replace('\'', "''"));
        let inv = bin.map_or_else(
            || "step".to_string(),
            |p| {
                let raw = p.to_string_lossy();
                let clean = match raw.strip_prefix(r"\\?\UNC\") {
                    Some(u) => format!(r"\\{u}"),
                    None => raw.strip_prefix(r"\\?\").unwrap_or(&raw).to_string(),
                };
                format!("& {}", ps(&clean))
            },
        );
        let cmd = format!("{inv} --session {}", ps(src));
        if vars.is_empty() {
            return cmd;
        }
        let env: Vec<_> = vars
            .iter()
            .map(|(k, v)| format!("$env:{k}={}", ps(v)))
            .collect();
        format!("{}; {cmd}", env.join("; "))
    }
    #[cfg(not(windows))]
    {
        use crate::session_manager::terminal::shell_escape as esc;
        let inv = bin.map_or_else(|| "step".into(), |p| esc(&p.to_string_lossy()));
        let cmd = format!("{inv} --session {}", esc(src));
        if vars.is_empty() {
            return cmd;
        }
        let env: Vec<_> = vars
            .iter()
            .map(|(k, v)| format!("{k}={}", esc(v)))
            .collect();
        format!("{} {cmd}", env.join(" "))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session_manager::model::SessionBlock;
    use crate::stepcode_config::test_support::TestAgentDir;
    use serial_test::serial;
    use std::fs;

    struct SavedEnv(Vec<(&'static str, Option<std::ffi::OsString>)>);
    impl SavedEnv {
        fn set(entries: &[(&'static str, Option<&str>)]) -> Self {
            let saved = entries
                .iter()
                .map(|(k, _)| (*k, std::env::var_os(k)))
                .collect();
            for (k, v) in entries {
                match v {
                    Some(v) => std::env::set_var(k, v),
                    None => std::env::remove_var(k),
                }
            }
            Self(saved)
        }
    }
    impl Drop for SavedEnv {
        fn drop(&mut self) {
            for (k, prev) in &self.0 {
                match prev {
                    Some(v) => std::env::set_var(k, v),
                    None => std::env::remove_var(k),
                }
            }
        }
    }

    fn write_session(path: &Path, id: &str, extra: &[&str]) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let hdr = format!(
            r#"{{"type":"session","version":3,"id":"{id}","timestamp":"2026-10-10T18:00:00Z","cwd":"/repo"}}"#
        );
        let mut lines = vec![hdr.as_str()];
        lines.extend_from_slice(extra);
        fs::write(path, format!("{}\n", lines.join("\n"))).unwrap();
    }

    fn clean_env() -> (TestAgentDir, SavedEnv) {
        let vars = [
            ("STEP_CODING_AGENT_DIR", None),
            ("STEPCODE_CONFIG_DIR", None),
            ("STEP_CODING_AGENT_SESSION_DIR", None),
        ];
        (TestAgentDir::new(), SavedEnv::set(&vars))
    }

    #[test]
    #[serial]
    fn scans_loads_active_branch_and_deletes_session() {
        let _ctx = clean_env();
        let root = session_roots().remove(0);
        let file = root.join("project-a/2026-10-10_step-1.jsonl");
        let extra = [
            r#"{"type":"session_info","id":"info-1","parentId":null,"name":"Step Code Session"}"#,
            r#"{"type":"message","id":"u1","parentId":"info-1","timestamp":"2026-10-10T18:00:01Z","message":{"role":"user","content":[{"type":"text","text":"Run pwd"}]}}"#,
            r#"{"type":"message","id":"dead","parentId":"u1","timestamp":"2026-10-10T18:00:02Z","message":{"role":"assistant","content":[{"type":"text","text":"Abandoned"}]}}"#,
            r#"{"type":"custom","customType":"step.activity","id":"act-1","parentId":"u1","data":{"kind":"tool"}}"#,
            r#"{"type":"message","id":"a1","parentId":"act-1","timestamp":"2026-10-10T18:00:03Z","message":{"role":"assistant","content":[{"type":"toolCall","id":"c1","name":"bash","arguments":{"command":"pwd"}}]}}"#,
            r#"{"type":"message","id":"r1","parentId":"a1","timestamp":"2026-10-10T18:00:04Z","message":{"role":"toolResult","toolCallId":"c1","toolName":"bash","content":[{"type":"text","text":"/repo"}],"isError":false}}"#,
        ];
        write_session(&file, "step-1", &extra);

        let s = scan_sessions();
        assert!(s.len() == 1 && s[0].provider_id == "stepcode" && s[0].session_id == "step-1");
        assert_eq!(s[0].title.as_deref(), Some("Step Code Session"));
        assert_eq!(s[0].project_dir.as_deref(), Some("/repo"));

        let msgs = load_messages(&file).unwrap();
        assert!(!msgs.iter().any(|m| m.id.as_deref() == Some("dead")));
        assert_eq!(msgs[0].content, "Run pwd");
        let blocks: Vec<_> = msgs.iter().flat_map(|m| &m.blocks).collect();
        let call = blocks
            .iter()
            .any(|b| matches!(b, SessionBlock::ToolCall { id, .. } if id == "c1"));
        let res = blocks
            .iter()
            .any(|b| matches!(b, SessionBlock::ToolResult { preview, .. } if preview == "/repo"));
        assert!(call && res);

        assert!(delete_session(&root, &file, "wrong-id").is_err() && file.exists());
        assert!(delete_session(&root, &file, "step-1").unwrap() && !file.exists());
        assert!(scan_sessions().is_empty());
    }

    #[test]
    #[serial]
    fn resolves_env_config_session_dir_and_tolerates_wrong_typed_fields() {
        let _ctx = clean_env();
        let cfg = crate::stepcode_config::get_stepcode_config_path().unwrap();
        let esc = |p: &Path| p.to_string_lossy().replace('\\', "\\\\");
        let check = |dir: &Path, id: &str| {
            let ids: Vec<_> = scan_sessions().into_iter().map(|s| s.session_id).collect();
            assert_eq!((session_roots(), ids), (vec![dir.into()], vec![id.into()]));
        };
        let check_rel = |exp: &str| {
            let ok = matches!(
                resolve_session_root(),
                SessionRootResolution::RequiresProjectContext { configured_path } if configured_path == exp
            );
            assert!(ok && session_roots().is_empty());
        };

        // config.toml sessionDir (flat layout) + relative config.toml requires project context.
        let cfg_dir = tempfile::tempdir().unwrap();
        fs::write(&cfg, format!("sessionDir = \"{}\"\n", esc(cfg_dir.path()))).unwrap();
        write_session(&cfg_dir.path().join("cfg.jsonl"), "cfg-id", &[]);
        write_session(&cfg_dir.path().join("nested/ignored.jsonl"), "ignored", &[]);
        check(cfg_dir.path(), "cfg-id");
        fs::write(&cfg, "sessionDir = \".stepcode/local-sessions\"\n").unwrap();
        check_rel(".stepcode/local-sessions");

        // Wrong-typed defaultProvider/defaultModel must not hide custom or default sessions.
        let custom_dir = tempfile::tempdir().unwrap();
        let bad_toml = format!(
            "defaultProvider = 123\nsessionDir = \"{}\"\n",
            esc(custom_dir.path())
        );
        fs::write(&cfg, bad_toml).unwrap();
        write_session(&custom_dir.path().join("s1.jsonl"), "s1-id", &[]);
        check(custom_dir.path(), "s1-id");

        fs::write(&cfg, "defaultProvider = 123\ndefaultModel = false\n").unwrap();
        let def_root = crate::stepcode_config::get_stepcode_agent_dir()
            .unwrap()
            .join("sessions");
        write_session(&def_root.join("project-a/s2.jsonl"), "s2-id", &[]);
        check(&def_root, "s2-id");

        // STEP_CODING_AGENT_SESSION_DIR overrides config.toml; relative env requires context.
        let env_dir = tempfile::tempdir().unwrap();
        let _ovr = SavedEnv::set(&[(
            "STEP_CODING_AGENT_SESSION_DIR",
            Some(env_dir.path().to_str().unwrap()),
        )]);
        write_session(&env_dir.path().join("env.jsonl"), "env-id", &[]);
        check(env_dir.path(), "env-id");

        let _rel = SavedEnv::set(&[("STEP_CODING_AGENT_SESSION_DIR", Some("rel-sessions"))]);
        check_rel("rel-sessions");
    }

    #[cfg(unix)]
    #[test]
    #[serial]
    fn resume_command_preserves_env_and_escapes_special_characters() {
        use std::os::unix::fs::PermissionsExt;
        let mk = |p: &Path, body: &str| {
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(p, body).unwrap();
            fs::set_permissions(p, fs::Permissions::from_mode(0o755)).unwrap();
        };
        let _agent = TestAgentDir::new();
        let (sess, bins) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let (f_bin, c_bin) = (
            bins.path().join("foreign-bin"),
            bins.path().join("custom step bin"),
        );
        let (small, real) = (f_bin.join("step"), c_bin.join("step"));
        mk(
            &small,
            "#!/bin/sh\necho 'Smallstep CLI/0.27.4 (darwin/arm64)'\n",
        );
        mk(&real, "#!/bin/sh\nif [ \"$1\" = \"--version\" ]; then echo probe >> \"$(dirname \"$0\")/probes\"; echo '0.4.2'; exit 0; fi\nprintf '%s\\n' \"$STEP_CODING_AGENT_DIR\" \"$STEP_CODING_AGENT_SESSION_DIR\" \"$@\"\n");

        let p_env = format!(
            "{}:{}",
            f_bin.display(),
            std::env::var("PATH").unwrap_or_default()
        );
        let (s_str, c_str) = (sess.path().to_str().unwrap(), c_bin.to_str().unwrap());
        let _env = SavedEnv::set(&[
            ("STEP_CODING_AGENT_DIR", None),
            ("STEPCODE_CONFIG_DIR", None),
            ("STEP_CODING_AGENT_SESSION_DIR", Some(s_str)),
            ("STEP_INSTALL_DIR", Some(c_str)),
            ("PATH", Some(&p_env)),
        ]);

        let agent = crate::stepcode_config::get_stepcode_agent_dir().unwrap();
        let src = sess
            .path()
            .canonicalize()
            .unwrap()
            .join("quote'$(false) name.jsonl");
        write_session(&src, "quoted", &[]);
        write_session(&sess.path().join("other.jsonl"), "other", &[]);
        let sessions = scan_sessions();
        assert_eq!(sessions.len(), 2);
        assert_eq!(fs::read_to_string(c_bin.join("probes")).unwrap(), "probe\n");
        let cmd = sessions
            .into_iter()
            .find(|session| session.session_id == "quoted")
            .unwrap()
            .resume_command
            .unwrap();
        assert!(cmd.contains(real.to_str().unwrap()) && !cmd.contains(small.to_str().unwrap()));

        let out = std::process::Command::new("sh")
            .args(["-c", &cmd])
            .output()
            .unwrap();
        assert!(out.status.success());
        let stdout = String::from_utf8(out.stdout).unwrap();
        let got: Vec<_> = stdout.lines().collect();
        assert_eq!(
            got,
            [
                agent.to_str().unwrap(),
                s_str,
                "--session",
                src.to_str().unwrap()
            ]
        );

        let plain = format_resume_command(None, "/tmp/a'b.jsonl", &[]);
        assert_eq!(plain, "step --session '/tmp/a'\\''b.jsonl'");
        let bin = Path::new("/opt/my step/bin/step");
        let custom = format_resume_command(Some(bin), "/tmp/a'b.jsonl", &[]);
        assert_eq!(
            custom,
            "'/opt/my step/bin/step' --session '/tmp/a'\\''b.jsonl'"
        );
    }

    #[cfg(windows)]
    #[test]
    #[serial]
    fn resume_command_uses_powershell_syntax_on_windows() {
        let vars = vec![
            (
                "STEP_CODING_AGENT_DIR",
                r"C:\Users\o'brien\.step\agent".into(),
            ),
            (
                "STEP_CODING_AGENT_SESSION_DIR",
                r"C:\tmp\step sessions".into(),
            ),
        ];
        let got = format_resume_command(None, r"C:\tmp\quote'$(false).jsonl", &vars);
        let exp = "$env:STEP_CODING_AGENT_DIR='C:\\Users\\o''brien\\.step\\agent'; $env:STEP_CODING_AGENT_SESSION_DIR='C:\\tmp\\step sessions'; step --session 'C:\\tmp\\quote''$(false).jsonl'";
        assert_eq!(got, exp);
        assert_eq!(
            format_resume_command(None, r"C:\tmp\s.jsonl", &[]),
            r"step --session 'C:\tmp\s.jsonl'"
        );
        let bin = Path::new(r"\\?\C:\Users\o'brien\step bin\step.exe");
        let with_bin = format_resume_command(Some(bin), r"C:\tmp\s.jsonl", &[]);
        assert_eq!(
            with_bin,
            "& 'C:\\Users\\o''brien\\step bin\\step.exe' --session 'C:\\tmp\\s.jsonl'"
        );
    }
}
