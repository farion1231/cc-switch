//! Vibe v3.2 session catalog. Listing and metering do not open transcript chunks.
use super::utils::{extract_text, ScanStatus};
use crate::session_manager::{SessionMessage, SessionMeta};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::Read,
    path::{Path, PathBuf},
    time::UNIX_EPOCH,
};

pub(crate) fn root() -> Result<PathBuf, String> {
    let home = crate::vibe_config::config_dir();
    let config = crate::vibe_config::read_config().map_err(|_| "Cannot read Vibe config.toml")?;
    let dir = config
        .as_ref()
        .and_then(|doc| doc.get("session_logging"))
        .and_then(|v| v.get("save_dir"))
        .and_then(|v| v.as_str())
        .unwrap_or("");
    session_root_from(&home, dir)
}
fn session_root_from(home: &Path, dir: &str) -> Result<PathBuf, String> {
    #[cfg(windows)]
    if let Some(std::path::Component::Prefix(prefix)) = home.components().next() {
        if let std::path::Prefix::UNC(server, _) | std::path::Prefix::VerbatimUNC(server, _) =
            prefix.kind()
        {
            if ["wsl$", "wsl.localhost"]
                .iter()
                .any(|s| server.to_string_lossy().eq_ignore_ascii_case(s))
            {
                let mut share = prefix.as_os_str().to_os_string();
                share.push(std::path::MAIN_SEPARATOR_STR);
                let share = PathBuf::from(share);
                if let Some(absolute) = dir.strip_prefix('/') {
                    return Ok(share.join(absolute).join("unified"));
                }
                if dir == "~" || dir.starts_with("~/") {
                    let relative = home
                        .strip_prefix(&share)
                        .map_err(|_| "Cannot resolve WSL home directory")?;
                    let mut parts = relative.iter();
                    let first = parts.next();
                    let user_home = if first == Some(std::ffi::OsStr::new("root")) {
                        share.join("root")
                    } else if first == Some(std::ffi::OsStr::new("home")) {
                        share
                            .join("home")
                            .join(parts.next().ok_or("Cannot resolve WSL username")?)
                    } else {
                        return Err("Use an absolute Linux session_logging.save_dir for a custom WSL profile outside /home or /root.".into());
                    };
                    return Ok(user_home.join(dir.get(2..).unwrap_or("")).join("unified"));
                }
            }
        }
    }
    let base = if dir.is_empty() {
        home.join("logs/session")
    } else if dir == "~" || dir.starts_with("~/") || dir.starts_with("~\\") {
        crate::config::get_home_dir().join(dir.get(2..).unwrap_or(""))
    } else {
        PathBuf::from(dir)
    };
    if !base.is_absolute() {
        return Err("A relative Vibe session_logging.save_dir requires the Vibe project's working directory.".into());
    }
    Ok(base.join("unified"))
}
fn safe_path(base: &Path, rel: &Path) -> Result<PathBuf, String> {
    let p = base.join(rel).canonicalize().map_err(|e| e.to_string())?;
    if !p.starts_with(base) || !p.is_file() {
        return Err("Invalid Vibe session file location".into());
    }
    Ok(p)
}
fn bytes(base: &Path, rel: &str, limit: usize) -> Result<Vec<u8>, String> {
    let path = safe_path(base, Path::new(rel))?;
    let f = fs::File::open(path).map_err(|e| e.to_string())?;
    if f.metadata().map_err(|e| e.to_string())?.len() > limit as u64 {
        return Err("Vibe file exceeds the read limit".into());
    }
    let mut buf = vec![];
    f.take((limit + 1) as u64)
        .read_to_end(&mut buf)
        .map_err(|e| e.to_string())?;
    if buf.len() > limit {
        return Err("Vibe file exceeds the read limit".into());
    }
    Ok(buf)
}
fn read(base: &Path, rel: &str, limit: usize) -> Result<Value, String> {
    serde_json::from_slice(&bytes(base, rel, limit)?)
        .map_err(|_| "Invalid Vibe session JSON".into())
}
fn generation(cur: &Value) -> Result<&str, String> {
    cur["generation"]
        .as_str()
        .filter(|s| s.len() == 16 && s.bytes().all(|c| c.is_ascii_digit()))
        .ok_or_else(|| "Use Vibe to open this session storage version.".into())
}
fn journal_time_matches(recorded: u128, observed: u128, windows: bool) -> bool {
    if recorded == observed {
        return true;
    }
    // Win32 FILETIME has 100 ns ticks. WSL shares can round any fractional
    // tick up; other handles truncate. Only the immediately enclosing ticks
    // can represent this exact Linux mtime. Whole-tick changes remain stale.
    windows && observed % 100 == 0 && recorded.abs_diff(observed) < 100
}

fn summary(dir: &Path, id: &str) -> Result<Value, String> {
    let raw = bytes(dir, "CURRENT", 8192)?;
    let body = raw
        .strip_suffix(b"\n")
        .ok_or("Vibe CURRENT must be newline terminated")?;
    let mut cur: Value = serde_json::from_slice(body).map_err(|_| "Invalid Vibe CURRENT")?;
    // CURRENT contains only pointer fields (strings, integers and null). Vibe
    // hashes their compact, sorted JSON, with exactly one trailing LF removed.
    cur.sort_all_objects();
    if serde_json::to_vec(&cur).map_err(|_| "Invalid Vibe CURRENT")? != body {
        return Err("Noncanonical Vibe CURRENT".into());
    }
    if cur["session_id"] != id || cur["store_format"] != "mistral.vibe.unified-session-store/v1" {
        return Err("Unrecognized Vibe session".into());
    }
    let sum = read(dir, "listing-summary.json", 1024 * 1024)?;
    let e = &sum["entry"];
    let key = &e["key"];
    if sum["summary_version"] != 1 || e["session_id"] != id || e["session"]["id"] != id {
        return Err("Invalid Vibe listing summary".into());
    }
    let journal = key["journal_path"].as_str().ok_or("Missing Vibe journal")?;
    let (area, file) = journal.split_once('/').ok_or("Invalid Vibe journal")?;
    if !matches!(area, "journal" | "logs")
        || !file.ends_with(".jsonl")
        || !file
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-')
    {
        return Err("Invalid Vibe journal path".into());
    }
    let meta = safe_path(dir, Path::new(journal))?
        .metadata()
        .map_err(|e| e.to_string())?;
    let mtime = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_nanos());
    let recorded = key["journal_mtime_ns"]
        .as_str()
        .and_then(|v| v.parse::<u128>().ok());
    let matches_time = recorded.zip(mtime).is_some_and(|(recorded, observed)| {
        journal_time_matches(recorded, observed, cfg!(windows))
    });
    if key["current_sha256"].as_str() != Some(&format!("{:x}", Sha256::digest(body)))
        || key["journal_size"].as_u64() != Some(meta.len())
        || !matches_time
    {
        return Err("Vibe listing summary is still updating".into());
    }
    Ok(e.clone())
}
fn visit(
    mut visit: impl FnMut(&Path, &str, &Value),
    status: &mut ScanStatus,
) -> Result<usize, String> {
    let root = root()?;
    let entries = match fs::read_dir(&root) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(0),
        Err(e) => return Err(format!("Cannot open the Vibe session catalog: {e}")),
    };
    let mut missing = 0;
    for item in entries {
        let Some(item) = status.record(item) else {
            missing += 1;
            continue;
        };
        let id = item.file_name();
        let Some(id) = id.to_str().filter(|s| uuid::Uuid::parse_str(s).is_ok()) else {
            continue;
        };
        let Some(kind) = status.record(item.file_type()) else {
            missing += 1;
            continue;
        };
        if !kind.is_dir() {
            continue;
        }
        let Some(dir) = status.record(item.path().canonicalize()) else {
            missing += 1;
            continue;
        };
        if let Some(entry) = status.record(summary(&dir, id)) {
            visit(&dir, id, &entry);
        } else {
            missing += 1;
        }
    }
    Ok(missing)
}
pub(crate) fn scan_sessions_with_status(status: &mut ScanStatus) -> Vec<SessionMeta> {
    let mut sessions = vec![];
    let result = visit(
        |dir, id, e| {
            let s = &e["session"];
            let field = |name: &str| {
                s[name]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned)
            };
            sessions.push(SessionMeta {
                provider_id: "vibe".into(),
                session_id: id.into(),
                title: field("title").or_else(|| field("preview")),
                summary: field("preview"),
                project_dir: e["metadata"]["cwd"].as_str().map(str::to_owned),
                created_at: s["createdAt"].as_i64(),
                last_active_at: s["updatedAt"].as_i64(),
                source_path: Some(dir.join("CURRENT").to_string_lossy().into_owned()),
                resume_command: Some(format!("vibe --resume {id}")),
            });
        },
        status,
    );
    status.record(result);
    sessions
}
/// The manifest identifies transcript chunks in order. Never enumerate every chunk:
/// other chunks may contain private runtime settings, tool data or old generations.
pub fn load_messages(path: &Path) -> Result<Vec<SessionMessage>, String> {
    let root = root()?.canonicalize().map_err(|e| e.to_string())?;
    let dir = path
        .parent()
        .ok_or("Missing session directory")?
        .canonicalize()
        .map_err(|e| e.to_string())?;
    let id = dir
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or("Missing session id")?;
    if path.file_name().and_then(|s| s.to_str()) != Some("CURRENT")
        || dir.parent() != Some(root.as_path())
        || uuid::Uuid::parse_str(id).is_err()
    {
        return Err("Invalid Vibe session source".into());
    }
    let current = read(&dir, "CURRENT", 8192)?;
    if current["session_id"] != id {
        return Err("Mismatched Vibe session".into());
    }
    let prefix = format!("generations/{}", generation(&current)?);
    let manifest = read(&dir, &format!("{prefix}/manifest.json"), 1024 * 1024)?;
    if manifest["session_id"] != id {
        return Err("Mismatched generation manifest".into());
    }
    if let Some(j) = manifest
        .pointer("/recovery_journal_segment/path")
        .and_then(Value::as_str)
    {
        if safe_path(&dir, Path::new(j))?
            .metadata()
            .map_err(|e| e.to_string())?
            .len()
            > 0
        {
            return Err("This Vibe session has an uncheckpointed journal. Open it in Vibe or retry after it becomes idle.".into());
        }
    }
    let mut msgs = vec![];
    let mut add = |v: &Value| -> Result<(), String> {
        let entries = v.as_array().ok_or("Invalid Vibe history entries")?;
        for e in entries {
            if e["sessionId"] != id {
                continue;
            }
            let Some(role) = e["role"].as_str() else {
                continue;
            };
            let content = extract_text(&e["content"]);
            if content.is_empty() {
                continue;
            }
            msgs.push(SessionMessage {
                role: role.into(),
                content,
                ts: e["createdAt"].as_i64(),
                id: e["id"].as_str().map(str::to_owned),
                turn_id: e["turnId"].as_str().map(str::to_owned),
                ..Default::default()
            });
        }
        Ok(())
    };
    if let Some(chunks) = manifest
        .pointer("/projection_state/chunks")
        .and_then(Value::as_array)
    {
        let mut left = 64 * 1024 * 1024usize;
        for hash in chunks {
            let hash = hash
                .as_str()
                .filter(|s| s.len() == 64 && s.bytes().all(|c| c.is_ascii_hexdigit()))
                .ok_or("Invalid Vibe history chunk")?;
            let buf = bytes(&dir, &format!("chunks/{hash}.json"), left)?;
            if format!(
                "{:x}",
                Sha256::digest(
                    buf.strip_suffix(b"\n")
                        .ok_or("Invalid Vibe history chunk terminator")?
                )
            ) != hash
            {
                return Err(
                    "Vibe transcript chunk changed. Retry after the session is idle.".into(),
                );
            }
            left -= buf.len();
            add(&serde_json::from_slice(&buf).map_err(|_| "Invalid Vibe history chunk")?)?;
        }
    } else {
        let v = read(
            &dir,
            &format!("{prefix}/projection-state.json"),
            64 * 1024 * 1024,
        )?;
        add(&v["snapshot"]["history"]["entries"])?;
    }
    Ok(msgs)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    #[serial_test::serial]
    fn vibe_loads_only_referenced_transcript_chunks_and_scans_fresh_summaries() {
        let _home = crate::test_support::TempUserHome::new();
        let id = "21082de8-6922-b339-214a-23bf549134b2";
        let base = root().unwrap();
        let dir = base.join(id);
        let gen = "0000000000000001";
        let g = dir.join("generations").join(gen);
        fs::create_dir_all(&g).unwrap();
        fs::create_dir(dir.join("chunks")).unwrap();
        fs::create_dir(dir.join("journal")).unwrap();
        let cur = json!({"generation":gen,"session_id":id,"store_format":"mistral.vibe.unified-session-store/v1"}).to_string();
        fs::write(dir.join("CURRENT"), format!("{cur}\n")).unwrap();
        let j = "journal/0000000000000002.jsonl";
        fs::write(dir.join(j), "").unwrap();
        let mt = dir
            .join(j)
            .metadata()
            .unwrap()
            .modified()
            .unwrap()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
            .to_string();
        let e = json!({"session_id":id,"metadata":{"active_model":"legacy-alias","cwd":"/project"},"key":{"current_sha256":format!("{:x}",Sha256::digest(cur.as_bytes())),"journal_path":j,"journal_size":0,"journal_mtime_ns":mt},"session":{"id":id,"title":"Sample","createdAt":1000,"updatedAt":2000,"tokenUsage":{"inputTokens":20,"outputTokens":4,"totalTokens":31,"cachedInputTokens":10}}});
        fs::write(
            dir.join("listing-summary.json"),
            json!({"summary_version":1,"entry":e}).to_string(),
        )
        .unwrap();

        let mut st = ScanStatus::default();
        let m = scan_sessions_with_status(&mut st);
        assert_eq!(m.len(), 1);
        assert!(!st.incomplete);
        let payload = json!([{"id":"1","role":"assistant","sessionId":id,"content":[{"text":"hello","type":"text"}]}]).to_string();
        let hash = format!("{:x}", Sha256::digest(payload.as_bytes()));
        fs::write(
            dir.join("chunks").join(format!("{hash}.json")),
            format!("{payload}\n"),
        )
        .unwrap();
        fs::write(dir.join("chunks/unused.json"), "not JSON").unwrap();
        fs::write(g.join("manifest.json"),json!({"session_id":id,"projection_state":{"chunks":[hash]},"recovery_journal_segment":{"path":j}}).to_string()).unwrap();
        let msgs = load_messages(&dir.join("CURRENT")).unwrap();
        assert_eq!(msgs[0].content, "hello");
        for ending in ["", "\r\n", "\n\n", " \n"] {
            fs::write(dir.join("CURRENT"), format!("{cur}{ending}")).unwrap();
            assert!(summary(&dir, id).is_err());
        }
        fs::write(dir.join("CURRENT"), format!("{cur}\n")).unwrap();
        fs::write(dir.join(j), "x").unwrap();
        assert!(load_messages(&dir.join("CURRENT")).is_err());
    }
    #[test]
    #[serial_test::serial]
    fn vibe_session_catalog_distinguishes_empty_catalog_from_unreadable_config() {
        let _home = crate::test_support::TempUserHome::new();
        let dir = crate::vibe_config::config_dir();
        fs::create_dir_all(&dir).unwrap();
        let mut st = ScanStatus::default();
        assert!(scan_sessions_with_status(&mut st).is_empty());
        assert!(!st.incomplete);
        fs::write(
            dir.join("config.toml"),
            "[session_logging]\nsave_dir = 'relative'",
        )
        .unwrap();
        assert!(root().err().unwrap().contains("relative"));
        fs::write(dir.join("config.toml"), "[").unwrap();
        assert!(root().err().unwrap().contains("config.toml"));
        let mut st = ScanStatus::default();
        assert!(scan_sessions_with_status(&mut st).is_empty());
        assert!(st.incomplete);
    }
    #[test]
    fn vibe_wsl_catalog_accepts_filetime_rounding_but_rejects_a_changed_tick() {
        let linux = 1_796_833_109_769_977_285;
        assert!(journal_time_matches(linux, linux, false));
        assert!(journal_time_matches(linux, linux - 85, true));
        assert!(journal_time_matches(linux, linux + 15, true));
        assert!(!journal_time_matches(linux, linux + 15, false));
        assert!(!journal_time_matches(linux, linux + 115, true));
        assert!(!journal_time_matches(1000, 1100, true));
        assert!(journal_time_matches(1001, 1100, true));
        assert!(journal_time_matches(1049, 1000, true));
        assert!(!journal_time_matches(1010, 1200, true));
    }
    #[cfg(windows)]
    #[test]
    fn vibe_wsl_session_root_stays_inside_the_selected_distribution() {
        let home = Path::new(r"\\wsl.localhost\Ubuntu\home\demo\.vibe");
        assert_eq!(
            session_root_from(home, "/srv/logs").unwrap(),
            Path::new(r"\\wsl.localhost\Ubuntu\srv\logs\unified")
        );
        assert_eq!(
            session_root_from(home, "~/logs").unwrap(),
            Path::new(r"\\wsl.localhost\Ubuntu\home\demo\logs\unified")
        );
        assert!(session_root_from(home, "relative").is_err());
    }
}
