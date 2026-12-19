//! One-off history moves. The UI submits only the fingerprint of a local preview.
//! No paths, provider ids or SQL are accepted from the renderer.
use super::*;
use crate::codex_state_db::{history_indexes, thread_ids};
use std::collections::BTreeMap;
use std::io::BufRead;
use std::process::Command;

pub(super) fn opposite(bucket: &str) -> Option<&'static str> {
    match bucket {
        CC_SWITCH_CODEX_MODEL_PROVIDER_ID => Some(OFFICIAL_OPENAI_CODEX_MODEL_PROVIDER_ID),
        OFFICIAL_OPENAI_CODEX_MODEL_PROVIDER_ID => Some(CC_SWITCH_CODEX_MODEL_PROVIDER_ID),
        _ => None,
    }
}

fn is_codex_process_name(raw: &str) -> bool {
    let basename = raw
        .trim()
        .trim_matches('"')
        .rsplit(['\\', '/'])
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase();
    let name = basename.strip_suffix(".exe").unwrap_or(&basename);
    matches!(
        name,
        "codex" | "codex-cli" | "codex-app-server" | "codex-desktop" | "codex helper"
    ) || name.starts_with("codex helper (")
        || name.starts_with("codex-x86_64-")
        || name.starts_with("codex-aarch64-")
}

pub fn codex_process_is_running() -> Result<bool, String> {
    #[cfg(windows)]
    let output = {
        use std::os::windows::process::CommandExt;
        Command::new("tasklist.exe")
            .creation_flags(0x08000000)
            .args(["/FO", "CSV", "/NH"])
            .output()
    };
    #[cfg(not(windows))]
    let output = Command::new("ps").args(["-A", "-o", "comm="]).output();
    let output = output.map_err(|_| "process_check_failed")?;
    let stdout = String::from_utf8_lossy(&output.stdout);
    let names = stdout
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty());
    #[cfg(windows)]
    let names = names.filter_map(|line| {
        line.strip_prefix('"')?
            .split_once("\",\"")
            .map(|(name, _)| name)
    });
    let mut names = names.peekable();
    if !output.status.success() || names.peek().is_none() {
        return Err("process_check_failed".into());
    }
    Ok(names.any(is_codex_process_name))
}

#[derive(Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionPreview {
    pub preview_id: String,
    pub previous_bucket: String,
    pub current_bucket: String,
    pub provider_name: Option<String>,
    pub count: usize,
    pub archived: usize,
}

#[derive(Debug, Hash)]
struct Rollout {
    path: PathBuf,
    id: String,
    modified: Option<SystemTime>,
    len: u64,
}

struct Plan {
    preview: SessionPreview,
    dir: PathBuf,
    files: Vec<Rollout>,
    indexes: Vec<(PathBuf, bool, BTreeSet<String>)>,
}

fn scan_files(dir: &Path, depth: u8, files: &mut Vec<PathBuf>) -> Result<(), AppError> {
    if !dir.try_exists().map_err(|e| AppError::io(dir, e))? {
        return Ok(());
    }
    if depth == 0 || dir.is_symlink() {
        return Err(AppError::Message(format!(
            "Unsupported session directory: {}",
            dir.display()
        )));
    }
    for entry in fs::read_dir(dir).map_err(|e| AppError::io(dir, e))? {
        let entry = entry.map_err(|e| AppError::io(dir, e))?;
        let path = entry.path();
        let kind = entry.file_type().map_err(|e| AppError::io(&path, e))?;
        if kind.is_dir() {
            scan_files(&path, depth - 1, files)?;
        } else if kind.is_file() && codex_rollout_file::is_rollout_file(&path) {
            files.push(path);
        }
    }
    Ok(())
}

// Codex starts each rollout with session_meta. Avoid reading megabytes of messages
// per session during preview, including when the file is compressed.
fn source_id(path: &Path, source: &str) -> Result<Option<String>, AppError> {
    let reader: Box<dyn BufRead> = if codex_rollout_file::is_compressed(path) {
        codex_rollout_file::open_reader(path).map_err(|e| AppError::io(path, e))?
    } else {
        Box::new(std::io::BufReader::new(
            fs::File::open(path).map_err(|e| AppError::io(path, e))?,
        ))
    };
    for line in reader.lines() {
        let line = line.map_err(|e| AppError::io(path, e))?;
        if !line.contains("\"session_meta\"") {
            continue;
        }
        let Ok(value) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        if value["type"] != "session_meta" {
            continue;
        }
        let payload = &value["payload"];
        if payload["model_provider"] != source {
            return Ok(None);
        }
        return payload["id"]
            .as_str()
            .filter(|id| !id.is_empty())
            .map(|id| Some(id.to_owned()))
            .ok_or_else(|| AppError::Message(format!("Missing session ID: {}", path.display())));
    }
    Ok(None)
}

fn build_plan(
    dir: PathBuf,
    config: &str,
    provider: Option<(String, String)>,
) -> Result<Plan, String> {
    let target = codex_config_text_history_bucket(config).ok_or("unsupported_bucket")?;
    let source = opposite(&target).ok_or("unsupported_bucket")?;
    let mut sessions = BTreeMap::<String, bool>::new();
    let mut indexes = vec![];
    for (path, catalog) in history_indexes(&dir, config) {
        if !path.try_exists().map_err(|e| e.to_string())? {
            continue;
        }
        if !codex_state_db_is_lockable(&path) {
            return Err("unsupported_index".into());
        }
        let Some(rows) = thread_ids(&path, catalog, source)? else {
            continue;
        };
        if rows.is_empty() {
            continue;
        }
        for (id, archived) in &rows {
            *sessions.entry(id.clone()).or_default() |= archived;
        }
        indexes.push((path, catalog, rows.into_keys().collect::<BTreeSet<_>>()));
    }
    let mut files = vec![];
    for (folder, archived) in [("sessions", false), ("archived_sessions", true)] {
        let mut paths = vec![];
        scan_files(&dir.join(folder), 10, &mut paths)?;
        paths.sort();
        for path in paths {
            let metadata = fs::metadata(&path).map_err(|e| e.to_string())?;
            if let Some(id) = source_id(&path, source)? {
                *sessions.entry(id.clone()).or_default() |= archived;
                files.push(Rollout {
                    path,
                    id,
                    modified: metadata.modified().ok(),
                    len: metadata.len(),
                });
            }
        }
    }
    let mut hash = std::collections::hash_map::DefaultHasher::new();
    (&dir, config, &provider, &sessions, &indexes, &files).hash(&mut hash);
    let preview = SessionPreview {
        preview_id: format!("{:016x}", hash.finish()),
        previous_bucket: source.to_string(),
        current_bucket: target,
        provider_name: provider.map(|(_, name)| name),
        count: sessions.len(),
        archived: sessions.values().filter(|&&v| v).count(),
    };
    Ok(Plan {
        preview,
        dir,
        files,
        indexes,
    })
}

type Context = (PathBuf, String, Option<(String, String)>);

fn context(db: &Database) -> Result<Context, String> {
    if crate::settings::unify_codex_session_history() {
        return Err("history_changed".into());
    }
    let provider =
        crate::mode::current::provider_in_use(db, &AppType::Codex)?.map(|p| (p.id, p.name));
    Ok((get_codex_config_dir(), read_codex_config_text()?, provider))
}

pub fn preview_codex_session_bucket(db: &Database) -> Result<SessionPreview, String> {
    let _guard = lock_codex_official_history_op();
    let (dir, config, provider) = context(db)?;
    Ok(build_plan(dir, &config, provider)?.preview)
}

pub fn migrate_codex_session_bucket(db: &Database, preview_id: &str) -> Result<usize, String> {
    let _guard = lock_codex_official_history_op();
    let initial = context(db)?;
    let check = || {
        if context(db)? != initial {
            return Err("history_changed".into());
        }
        if codex_process_is_running()? {
            return Err("codex_running".into());
        }
        Ok(())
    };
    check()?;
    let plan = build_plan(initial.0.clone(), &initial.1, initial.2.clone())?;
    let backup =
        migration_backup_root(SESSION_BUCKET_SWITCH_MIGRATION_NAME).with_file_name(format!(
            "{}-{}",
            Local::now().format("%Y%m%d_%H%M%S"),
            uuid::Uuid::new_v4()
        ));
    execute(&plan, preview_id, &backup, check)
}

fn backup_file(root: &Path, dir: &Path, file: &Rollout) -> PathBuf {
    root.join("jsonl")
        .join(relative_backup_path(&file.path, dir))
}

fn rewrite(file: &Rollout, backup: &Path, from: &str, to: &str) -> Result<[u8; 32], String> {
    let text = codex_rollout_file::read_to_string(backup).map_err(|e| e.to_string())?;
    let mut output = String::with_capacity(text.len());
    let mut changed = false;
    for line in text.split_inclusive('\n') {
        if line.contains("\"session_meta\"") {
            if let Ok(mut value) = serde_json::from_str::<Value>(line) {
                if value["type"] == "session_meta" && value["payload"]["model_provider"] == from {
                    if value["payload"]["id"] != file.id {
                        return Err("history_changed".into());
                    }
                    value["payload"]["model_provider"] = Value::String(to.into());
                    output.push_str(&value.to_string());
                    if line.ends_with('\n') {
                        output.push('\n');
                    }
                    changed = true;
                    continue;
                }
            }
        }
        output.push_str(line);
    }
    if !changed {
        return Err("history_changed".into());
    }
    ensure_codex_session_file_unchanged(&file.path, file.modified, file.len)?;
    codex_rollout_file::write_rollout(&file.path, output.as_bytes())?;
    Ok(Sha256::digest(output.as_bytes()).into())
}

// A reopened client may have appended messages. Never restore an old snapshot
// over newer work. Keep the original backup and surface the conflict instead.
fn rollback(file: &Rollout, path: &Path, expected: &[u8; 32]) -> Result<(), AppError> {
    let current =
        codex_rollout_file::read_to_string(&file.path).map_err(|e| AppError::io(&file.path, e))?;
    if Sha256::digest(current.as_bytes())[..] != expected[..] {
        return Err(AppError::Message("Session changed after migration".into()));
    }
    let original = codex_rollout_file::read_to_string(path).map_err(|e| AppError::io(path, e))?;
    codex_rollout_file::write_rollout(&file.path, original.as_bytes())
}

// ATTACH keeps the two kinds of index in one transaction. Never update a row
// outside the confirmed ID set. A failed transaction also unwinds file writes.
fn execute(
    plan: &Plan,
    preview_id: &str,
    backup: &Path,
    check: impl Fn() -> Result<(), String>,
) -> Result<usize, String> {
    let preview = &plan.preview;
    if preview.preview_id != preview_id {
        return Err("history_changed".into());
    }
    if preview.count == 0 {
        return Ok(0);
    }
    let mut conn = Connection::open_in_memory().map_err(AppError::from)?;
    conn.busy_timeout(Duration::from_secs(5))
        .map_err(AppError::from)?;
    for (n, (path, _, _)) in plan.indexes.iter().enumerate() {
        let db = Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE)
            .map_err(AppError::from)?;
        backup_codex_state_db(path, &plan.dir, backup, &db)?;
        conn.execute(
            &format!("ATTACH DATABASE ?1 AS idx{n}"),
            [path.to_str().ok_or("unsupported_index")?],
        )
        .map_err(AppError::from)?;
    }
    for file in &plan.files {
        ensure_codex_session_file_unchanged(&file.path, file.modified, file.len)?;
        backup_codex_jsonl_file(&file.path, &plan.dir, backup)?;
    }
    write_backup_generation_meta(backup, &canonical_dir_string(&plan.dir))?;
    check()?;
    let tx = conn
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .map_err(AppError::from)?;
    for (n, (_, catalog, ids)) in plan.indexes.iter().enumerate() {
        let (table, key, local) = if *catalog {
            ("local_thread_catalog", "thread_id", " AND host_id='local'")
        } else {
            ("threads", "id", "")
        };
        let ids: Vec<_> = ids.iter().collect();
        for chunk in ids.chunks(STATE_DB_ID_CHUNK) {
            let sql = format!(
                "UPDATE idx{n}.{table} SET model_provider=? WHERE model_provider=?{local} AND {key} IN ({})",
                placeholders(chunk.len())
            );
            let args = [&preview.current_bucket, &preview.previous_bucket]
                .into_iter()
                .chain(chunk.iter().copied());
            if tx
                .execute(&sql, params_from_iter(args))
                .map_err(AppError::from)?
                != chunk.len()
            {
                return Err("history_changed".into());
            }
        }
    }
    let mut written = Vec::new();
    let result = (|| -> Result<(), String> {
        for file in &plan.files {
            let path = backup_file(backup, &plan.dir, file);
            let digest = rewrite(
                file,
                &path,
                &preview.previous_bucket,
                &preview.current_bucket,
            )?;
            written.push((file, path, digest));
        }
        check()?;
        tx.commit().map_err(AppError::from)?;
        Ok(())
    })();
    if let Err(error) = result {
        let mut failed = false;
        for (file, path, digest) in written.iter().rev() {
            let restored = rollback(file, path, digest);
            if let Err(e) = restored {
                log::error!("Rollback failed for {}: {e}", file.path.display());
                failed = true;
            }
        }
        if failed {
            return Err(format!("rollback_failed:{}", backup.display()));
        }
        return Err(error);
    }
    Ok(preview.count)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;
    const CONFIG: &str = "model_provider='custom'";
    fn seed(dir: &Path) {
        fs::create_dir_all(dir.join("sqlite")).unwrap();
        fs::create_dir_all(dir.join("sessions")).unwrap();
        fs::create_dir_all(dir.join("archived_sessions")).unwrap();
        Connection::open(dir.join("state_5.sqlite"))
            .unwrap()
            .execute_batch(
                "CREATE TABLE threads(id TEXT PRIMARY KEY, model_provider TEXT, archived INTEGER);
             INSERT INTO threads VALUES ('a','openai',0),('b','openai',1),('c','custom',0);",
            )
            .unwrap();
        Connection::open(dir.join("sqlite/codex-dev.db")).unwrap().execute_batch(
            "CREATE TABLE local_thread_catalog(host_id TEXT,thread_id TEXT,model_provider TEXT);
             INSERT INTO local_thread_catalog VALUES ('local','a','openai'), ('remote','a','openai'),('local','d','openai');").unwrap();
        for (path, id) in [
            ("sessions/a.jsonl", "a"),
            ("archived_sessions/e.jsonl.zst", "e"),
        ] {
            let file = dir.join(path);
            fs::write(&file, "").unwrap();
            codex_rollout_file::write_rollout(&file,format!("{{\"type\":\"session_meta\",\"payload\":{{\"id\":\"{id}\",\"model_provider\":\"openai\"}}}}\n{{\"type\":\"message\"}}\n").as_bytes()).unwrap();
        }
    }
    fn plan(dir: &Path) -> Plan {
        build_plan(dir.into(), CONFIG, None).unwrap()
    }

    #[test]
    fn detects_desktop_cli_and_helpers_only() {
        for name in [
            "Codex.EXE",
            "codex-cli",
            "Codex Helper",
            "/Applications/Codex.app/Contents/MacOS/Codex",
            "Codex Helper (Renderer)",
            "codex-x86_64-unknown-linux-gnu",
        ] {
            assert!(is_codex_process_name(name));
        }
        for name in ["codexswitch.exe", "codex-monitor", "cc-switch", "other.exe"] {
            assert!(!is_codex_process_name(name));
        }
    }

    #[test]
    fn preview_and_execution_share_a_unique_id_set() {
        if crate::config::sqlite_unsupported_in_temp_dir() {
            return;
        }
        let temp = tempdir().unwrap();
        let dir = temp.path();
        seed(dir);
        let p = plan(dir);
        assert_eq!(p.preview.count, 4);
        assert_eq!(p.preview.archived, 2);
        assert_eq!(
            crate::codex_state_db::count_threads_with_model_provider(dir, CONFIG, "openai"),
            Some(3)
        );
        let backup = dir.join("ledger/generation");
        assert_eq!(
            execute(&p, &p.preview.preview_id, &backup, || Ok(())).unwrap(),
            4
        );
        assert_eq!(plan(dir).preview.count, 0);
        let (_, ids) =
            collect_official_ledger(&dir.join("ledger"), &canonical_dir_string(dir)).unwrap();
        assert!(ids.contains("d"));
        let db = Connection::open(dir.join("sqlite/codex-dev.db")).unwrap();
        assert_eq!(
            db.query_row(
                "SELECT model_provider FROM local_thread_catalog WHERE host_id='remote'",
                [],
                |r| r.get::<_, String>(0)
            )
            .unwrap(),
            "openai"
        );
        let reverse = build_plan(dir.into(), "", None).unwrap();
        assert_eq!(
            execute(
                &reverse,
                &reverse.preview.preview_id,
                &dir.join("reverse"),
                || Ok(())
            )
            .unwrap(),
            5
        );
        assert_eq!(plan(dir).preview.count, 5);
    }

    #[test]
    fn stale_preview_and_database_failure_do_not_modify_history() {
        if crate::config::sqlite_unsupported_in_temp_dir() {
            return;
        }
        let temp = tempdir().unwrap();
        let dir = temp.path();
        seed(dir);
        let old = plan(dir);
        let db = Connection::open(dir.join("sqlite/codex-dev.db")).unwrap();
        db.execute_batch("UPDATE local_thread_catalog SET thread_id='changed' WHERE thread_id='d';
          CREATE TRIGGER fail BEFORE UPDATE ON local_thread_catalog BEGIN SELECT RAISE(FAIL,'simulated');END;").unwrap();
        let p = plan(dir);
        let backup = dir.join("backup");
        assert_eq!(
            execute(&p, &old.preview.preview_id, &backup, || Ok(())).unwrap_err(),
            "history_changed"
        );
        assert!(!backup.exists());
        assert!(execute(&p, &p.preview.preview_id, &backup, || Ok(()))
            .unwrap_err()
            .contains("simulated"));
        assert_eq!(plan(dir).preview.preview_id, p.preview.preview_id);
    }

    #[test]
    fn rollback_never_overwrites_a_concurrent_append() {
        use std::io::Write;
        let temp = tempdir().unwrap();
        let dir = temp.path();
        fs::create_dir(dir.join("sessions")).unwrap();
        let path = dir.join("sessions/a.jsonl");
        fs::write(
            &path,
            r#"{"type":"session_meta","payload":{"id":"a","model_provider":"openai"}}"#,
        )
        .unwrap();
        let p = plan(dir);
        let calls = std::cell::Cell::new(0);
        let error = execute(&p, &p.preview.preview_id, &dir.join("backup"), || {
            calls.set(calls.get() + 1);
            if calls.get() == 2 {
                writeln!(
                    fs::OpenOptions::new().append(true).open(&path).unwrap(),
                    "\nnew message"
                )
                .unwrap();
                return Err("codex_running".into());
            }
            Ok(())
        })
        .unwrap_err();
        assert!(error.starts_with("rollback_failed:"));
        assert!(fs::read_to_string(&path).unwrap().contains("new message"));
    }

    #[test]
    fn final_check_failure_restores_both_file_formats_and_indexes() {
        if crate::config::sqlite_unsupported_in_temp_dir() {
            return;
        }
        let temp = tempdir().unwrap();
        let dir = temp.path();
        seed(dir);
        let p = plan(dir);
        let calls = std::cell::Cell::new(0);
        let error = execute(&p, &p.preview.preview_id, &dir.join("backup"), || {
            calls.set(calls.get() + 1);
            if calls.get() == 2 {
                Err("codex_running".into())
            } else {
                Ok(())
            }
        })
        .unwrap_err();
        assert_eq!(error, "codex_running");
        let after = plan(dir);
        assert_eq!(after.preview.count, 4);
        assert_eq!(after.files.len(), 2);
        assert_eq!(after.indexes, p.indexes);
    }
}
