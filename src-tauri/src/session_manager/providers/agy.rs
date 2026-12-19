//! Read Antigravity's exported transcript. The conversation store is written only by
//! [`delete_session`], which removes a CLI conversation the way agy's own picker does.
use super::{
    blocks::{self, assign_turn_ids, ToolSource},
    utils::{for_each_jsonl_value, parse_timestamp_to_ms, truncate_summary, JsonlSpan},
};
use crate::session_manager::model::{
    DiffOp, EventKind, ImageRef, ImageSource, MessageMeta, SessionBlock, ToolKind, ToolStatus,
};
use crate::session_manager::{SessionMessage, SessionMeta};
use crate::sync_utils::MutexExt;
use serde_json::Value;
use std::{
    collections::{BTreeMap, HashMap, HashSet, VecDeque},
    fs,
    path::{Path, PathBuf},
    sync::{LazyLock, Mutex},
    time::{Duration, SystemTime},
};

/// Antigravity CLI keeps sessions in `~/.gemini/antigravity-cli/brain`, while the desktop app
/// writes the same layout to `~/.gemini/antigravity/brain`, the standalone IDE writes to
/// `~/.gemini/antigravity-ide/brain`, and standalone ACP runs write to
/// `~/.gemini/antigravity-acp/brain`. API-key providers run agy with a private `--gemini_dir`
/// (`~/.cc-switch/agy/<provider>/`), so their sessions live under that directory's
/// `antigravity-cli/brain`. T3 Code runs `antigravity-acp` with an isolated `GEMINI_HOME` per
/// instance (`~/.t3/userdata/providers/antigravity/<instance>/antigravity-acp/brain`, or under
/// `$T3CODE_HOME`). Orca gives every chat its own app data directory
/// (`<Orca user data>/agy-sessions/<hash>/brain`). All of them are scanned.
pub fn session_roots() -> Vec<PathBuf> {
    session_sources()
        .into_iter()
        .map(|source| source.root)
        .collect()
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum ResumeMode {
    /// Default CLI conversation resumed with `agy --conversation=<id>`.
    Default,
    /// Overridden CLI root resumed with `agy --gemini_dir=<root> --conversation=<id>`.
    CustomRoot(PathBuf),
    /// CC Switch API-key private profile resumed with `agy --gemini_dir=<dir> --conversation=<id>`.
    PrivateProfile(PathBuf),
    /// Desktop app (`antigravity`), standalone IDE (`antigravity-ide`), or external ACP-managed
    /// conversation (standalone `antigravity-acp`, T3 Code or Orca) that cannot be resumed via
    /// `agy --conversation`.
    Unsupported,
}

impl ResumeMode {
    fn command(&self, conversation_id: &str) -> Option<String> {
        match self {
            Self::Default => Some(crate::agy_config::resume_command(None, conversation_id)),
            Self::CustomRoot(dir) | Self::PrivateProfile(dir) => Some(
                crate::agy_config::resume_command(Some(dir.as_path()), conversation_id),
            ),
            Self::Unsupported => None,
        }
    }
}

/// One Antigravity `brain` root together with how its sessions can be resumed.
#[derive(Clone, Debug, PartialEq, Eq)]
struct SessionSource {
    root: PathBuf,
    resume: ResumeMode,
}

fn non_empty_env_path(key: &str) -> Option<PathBuf> {
    let raw = std::env::var_os(key)?;
    match raw.to_str() {
        Some(text) => {
            let trimmed = text.trim();
            (!trimmed.is_empty()).then(|| PathBuf::from(trimmed))
        }
        None => (!raw.is_empty()).then(|| PathBuf::from(raw)),
    }
}

fn t3_code_homes() -> Vec<PathBuf> {
    // Avoid leaking an ambient T3CODE_HOME into tests that isolate home via CC_SWITCH_TEST_HOME.
    let env_home = if non_empty_env_path("CC_SWITCH_TEST_HOME").is_some() {
        None
    } else {
        non_empty_env_path("T3CODE_HOME")
    };
    collect_t3_code_homes(&crate::config::get_home_dir(), env_home)
}

fn collect_t3_code_homes(home_dir: &Path, env_home: Option<PathBuf>) -> Vec<PathBuf> {
    let mut homes = Vec::new();
    let mut seen_canonical = HashSet::new();
    for candidate in env_home
        .into_iter()
        .chain(std::iter::once(home_dir.join(".t3")))
    {
        if homes.contains(&candidate) {
            continue;
        }
        if let Ok(canonical) = candidate.canonicalize() {
            if !seen_canonical.insert(canonical) {
                continue;
            }
        }
        homes.push(candidate);
    }
    homes
}

/// Where Orca keeps its per-chat slots: `agy-sessions` in its Electron user data directory, or
/// `~/.gemini/sessions` when that is on another Windows drive than `~/.gemini`.
fn orca_slot_roots() -> Vec<PathBuf> {
    let home = crate::config::get_home_dir();
    // `dirs` ignores CC_SWITCH_TEST_HOME, so tests use the platform default under their own home.
    let app_data = match crate::config::test_home_override() {
        Some(_) => None,
        None => dirs::config_dir(),
    }
    .unwrap_or_else(|| match std::env::consts::OS {
        "macos" => home.join("Library").join("Application Support"),
        "windows" => home.join("AppData").join("Roaming"),
        _ => home.join(".config"),
    });
    vec![
        app_data.join("orca").join("agy-sessions"),
        home.join(".gemini").join("sessions"),
    ]
}

/// Orca names a slot after the first 32 hex digits of the chat id's SHA-256.
fn is_orca_slot(dir: &Path) -> bool {
    dir.file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.len() == 32 && name.bytes().all(|b| b.is_ascii_hexdigit()))
}

fn sorted_subdirs(dir: &Path) -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| entry.file_type().is_ok_and(|t| t.is_dir()))
        .map(|entry| entry.path())
        .collect();
    dirs.sort();
    dirs
}

/// Each scanned `brain` root with its resume mode.
fn session_sources() -> Vec<SessionSource> {
    session_sources_for(
        crate::agy_config::agy_dir(),
        crate::agy_config::override_root_dir(),
        &crate::agy_config::key_profiles_root(),
        &t3_code_homes(),
        &orca_slot_roots(),
    )
}

fn session_sources_for(
    cli: PathBuf,
    override_root: Option<PathBuf>,
    key_profiles_root: &Path,
    t3_homes: &[PathBuf],
    orca_slot_roots: &[PathBuf],
) -> Vec<SessionSource> {
    let desktop = cli.with_file_name("antigravity");
    let ide = cli.with_file_name("antigravity-ide");
    let acp = cli.with_file_name("antigravity-acp");
    let cli_resume = match override_root {
        Some(root) => ResumeMode::CustomRoot(root),
        None => ResumeMode::Default,
    };
    // Orca moves an older conversation into its chat's slot when it is resumed and continues it
    // there. The original can stay behind if it was in use, so the slot has to win.
    let mut sources: Vec<SessionSource> = orca_slot_roots
        .iter()
        .flat_map(|root| sorted_subdirs(root))
        .filter(|slot| is_orca_slot(slot))
        .map(|slot| SessionSource {
            root: slot.join("brain"),
            resume: ResumeMode::Unsupported,
        })
        .collect();
    sources.extend([
        SessionSource {
            root: cli.join("brain"),
            resume: cli_resume,
        },
        SessionSource {
            root: desktop.join("brain"),
            resume: ResumeMode::Unsupported,
        },
        SessionSource {
            root: ide.join("brain"),
            resume: ResumeMode::Unsupported,
        },
        SessionSource {
            root: acp.join("brain"),
            resume: ResumeMode::Unsupported,
        },
    ]);
    for dir in sorted_subdirs(key_profiles_root) {
        sources.push(SessionSource {
            root: dir.join("antigravity-cli").join("brain"),
            resume: ResumeMode::PrivateProfile(dir),
        });
    }
    for t3_home in t3_homes {
        for state_dir in ["userdata", "dev"] {
            let instances_root = t3_home
                .join(state_dir)
                .join("providers")
                .join("antigravity");
            for instance_dir in sorted_subdirs(&instances_root) {
                sources.push(SessionSource {
                    root: instance_dir.join("antigravity-acp").join("brain"),
                    resume: ResumeMode::Unsupported,
                });
            }
        }
    }
    sources
}

fn spanned_records(path: &Path) -> Result<Vec<(u64, JsonlSpan, Value)>, String> {
    // The export can rewrite steps as they finish. The latest record for a step wins,
    // along with the byte span of that winning JSONL line for ContentRef::Jsonl resolution.
    let mut steps = BTreeMap::new();
    for_each_jsonl_value(path, |span, value| {
        if let Some(index) = value["step_index"].as_u64() {
            steps.insert(index, (span, value));
        }
        Ok(())
    })
    .map_err(|e| format!("Cannot read Antigravity transcript: {e}"))?;
    Ok(steps
        .into_iter()
        .map(|(index, (span, value))| (index, span, value))
        .collect())
}

pub(crate) fn records(path: &Path) -> Result<Vec<Value>, String> {
    Ok(spanned_records(path)?
        .into_iter()
        .map(|(_, _, value)| value)
        .collect())
}

pub fn scan_sessions() -> Vec<SessionMeta> {
    scan_roots(&session_sources())
}

/// Every readable `transcript_full.jsonl` across CLI, IDE, ACP, T3 Code, Orca, and API-key roots,
/// including `/btw` side questions and `/boost` subagent runs that [`scan_sessions`] hides from
/// the session list.
pub(crate) fn transcript_files() -> Vec<(String, PathBuf)> {
    transcript_files_in_roots(&session_roots())
}

/// Session usage can survive in a conversation database after the transcript is absent.
pub(crate) fn native_usage_files() -> Vec<(String, PathBuf)> {
    let mut files = Vec::new();
    for root in session_roots() {
        let Some(base) = root.parent().and_then(|base| base.canonicalize().ok()) else {
            continue;
        };
        let conversations = base.join("conversations");
        for entry in fs::read_dir(&conversations).into_iter().flatten().flatten() {
            let path = entry.path();
            if path.extension().is_none_or(|ext| ext != "db") {
                continue;
            }
            let Some(id) = path
                .file_stem()
                .and_then(|id| id.to_str())
                .filter(|id| valid_session_id(id))
            else {
                continue;
            };
            if let Some(path) = db_file(&conversations, Some(&base), id) {
                files.push((id.to_owned(), path));
            }
        }
    }
    files
}

pub(crate) fn transcript_files_in_roots(roots: &[PathBuf]) -> Vec<(String, PathBuf)> {
    let mut seen = HashSet::new();
    let mut files = Vec::new();
    for root in roots {
        let canonical_root = root.canonicalize().ok();
        for (id, path) in transcript_files_in_root(root, canonical_root.as_deref()) {
            if seen.insert(id.clone()) {
                files.push((id, path));
            }
        }
    }
    files
}

fn transcript_files_in_root(root: &Path, canonical_root: Option<&Path>) -> Vec<(String, PathBuf)> {
    fs::read_dir(root)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| entry.file_type().is_ok_and(|t| t.is_dir()))
        .filter_map(|entry| {
            let id = entry
                .file_name()
                .into_string()
                .ok()
                .filter(|id| valid_session_id(id))?;
            Some((id.clone(), valid_transcript(root, canonical_root, &id)?))
        })
        .collect()
}

fn valid_transcript(root: &Path, canonical_root: Option<&Path>, id: &str) -> Option<PathBuf> {
    let path = root
        .join(id)
        .join(".system_generated/logs/transcript_full.jsonl");
    (path.is_file()
        && path
            .canonicalize()
            .ok()
            .zip(canonical_root)
            .is_some_and(|(path, root)| path.starts_with(root)))
    .then_some(path)
}

/// Missing roots are tolerated; a session id found in several roots is reported once. The first
/// root wins, except that an index-only entry yields to a later root holding the transcript: the
/// IDE can continue a conversation the CLI index also lists, and only the transcript has usage.
fn scan_roots(sources: &[SessionSource]) -> Vec<SessionMeta> {
    let mut seen = HashMap::new();
    let mut sessions: Vec<SessionMeta> = Vec::new();
    for source in sources {
        for meta in scan_root(&source.root, &source.resume) {
            match seen.get(&meta.session_id) {
                None => {
                    seen.insert(meta.session_id.clone(), sessions.len());
                    sessions.push(meta);
                }
                // Replace the whole entry so its resume command matches the transcript's root.
                Some(&i) if sessions[i].source_path.is_none() && meta.source_path.is_some() => {
                    sessions[i] = meta;
                }
                Some(_) => {}
            }
        }
    }
    sessions
}

fn valid_session_id(id: &str) -> bool {
    !id.is_empty() && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
}

fn scan_root(root: &Path, resume: &ResumeMode) -> Vec<SessionMeta> {
    let base = root.parent().unwrap_or(root);
    let conv_dir = base.join("conversations");
    let canonical_root = root.canonicalize().ok();
    let canonical_base = base.canonicalize().ok();
    let mut seen_dbs = HashSet::new();
    let mut index = read_summaries(
        root,
        base,
        canonical_root.as_deref(),
        canonical_base.as_deref(),
        resume,
        &mut seen_dbs,
    );
    let mut sessions = Vec::new();
    for (id, path) in transcript_files_in_root(root, canonical_root.as_deref()) {
        if index.subagents.contains(&id) {
            continue;
        }
        let summary = index.sessions.remove(&id);
        // Side questions (/btw) and unindexed internal runs are never written to
        // conversation_summaries.db when the index database is present.
        if summary.is_none()
            && (index.has_db
                || db_file(&conv_dir, canonical_base.as_deref(), &id).is_some_and(|db_path| {
                    seen_dbs.insert(db_path.clone());
                    is_non_main_trajectory(&db_path)
                }))
        {
            continue;
        }
        let has_summary = summary.is_some();
        let mut meta = summary.unwrap_or_else(|| SessionMeta {
            provider_id: "agy".into(),
            session_id: id.clone(),
            title: None,
            summary: None,
            project_dir: None,
            created_at: None,
            last_active_at: None,
            source_path: None,
            resume_command: resume.command(&id),
        });
        let mut has_user_input = false;
        // Avoid parsing every transcript on list refresh when agy's own index is complete.
        if meta.title.is_none() || meta.last_active_at.is_none() {
            if let Ok(rows) = records(&path) {
                has_user_input = rows.iter().any(|v| v["type"] == "USER_INPUT");
                let first = first_prompt(&rows);
                if meta.title.is_none() {
                    meta.title = first.map(|s| truncate_summary(s, 80));
                }
                if meta.summary.is_none() {
                    meta.summary = first.map(|s| truncate_summary(s, 160));
                }
                if meta.created_at.is_none() {
                    meta.created_at = rows.iter().find_map(timestamp);
                }
                if meta.last_active_at.is_none() {
                    meta.last_active_at = rows.iter().filter_map(timestamp).max();
                }
            }
        }
        if meta.title.is_none() {
            if !has_summary && !has_user_input {
                continue;
            }
            meta.title = Some(fallback_session_title(meta.project_dir.as_deref(), &id));
        }
        meta.source_path = Some(path.to_string_lossy().into_owned());
        sessions.push(meta);
    }
    // A binary-only conversation can still be found and resumed, but has no readable transcript.
    for mut meta in index.sessions.into_values() {
        if meta.title.is_none() {
            meta.title = Some(fallback_session_title(
                meta.project_dir.as_deref(),
                &meta.session_id,
            ));
        }
        sessions.push(meta);
    }
    if let Some(conv_prefix) = canonical_conv_dir(&conv_dir, canonical_base.as_deref()) {
        let keep_existing_files = !index.has_db && base.join("conversation_summaries.db").exists();
        prune_trajectory_cache(&conv_prefix, &seen_dbs, keep_existing_files);
    }
    sessions
}

fn fallback_session_title(project_dir: Option<&str>, session_id: &str) -> String {
    project_dir
        .and_then(|p| Path::new(p).file_name())
        .and_then(|n| n.to_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(session_id)
        .to_string()
}

fn first_prompt(rows: &[Value]) -> Option<&str> {
    rows.iter()
        .filter(|v| v["type"] == "USER_INPUT")
        .filter_map(|v| v["content"].as_str())
        .map(user_request)
        .map(str::trim)
        .find(|s| !s.is_empty())
}

#[derive(Default)]
struct SummaryIndex {
    has_db: bool,
    sessions: BTreeMap<String, SessionMeta>,
    subagents: HashSet<String>,
}

fn wal_sibling_path(path: &Path) -> PathBuf {
    let mut wal = path.as_os_str().to_os_string();
    wal.push("-wal");
    PathBuf::from(wal)
}

fn has_nonempty_wal(path: &Path) -> bool {
    let wal_nonempty = |db: &Path| match fs::metadata(wal_sibling_path(db)) {
        Ok(meta) => meta.len() > 0,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => false,
        Err(_) => true,
    };
    if wal_nonempty(path) {
        return true;
    }
    path.canonicalize()
        .ok()
        .filter(|canonical| canonical != path)
        .is_some_and(|canonical| wal_nonempty(&canonical))
}

pub(crate) fn open_db(path: &Path) -> Option<rusqlite::Connection> {
    let flags =
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX;
    match rusqlite::Connection::open_with_flags(path, flags) {
        Ok(conn) => {
            let _ = conn.busy_timeout(Duration::ZERO);
            let probe = conn.prepare("SELECT 1 FROM sqlite_master LIMIT 1").err();
            match probe {
                None => return Some(conn),
                Some(rusqlite::Error::SqliteFailure(err, _))
                    if err.code == rusqlite::ErrorCode::CannotOpen => {}
                Some(_) => return None,
            }
        }
        Err(rusqlite::Error::SqliteFailure(err, _))
            if err.code == rusqlite::ErrorCode::CannotOpen && path.is_file() => {}
        Err(_) => return None,
    }
    open_db_immutable(path, flags)
}

/// Fallback for checkpointed WAL databases without a `-shm` sibling that fail in
/// `SQLITE_OPEN_READ_ONLY` with `SQLITE_CANTOPEN` (14). Refuses to open when a non-empty `-wal`
/// file exists, because `immutable=1` would silently ignore uncheckpointed rows in `-wal`.
fn open_db_immutable(path: &Path, flags: rusqlite::OpenFlags) -> Option<rusqlite::Connection> {
    if has_nonempty_wal(path) {
        return None;
    }
    let abs = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir().ok()?.join(path)
    };
    let mut uri = url::Url::from_file_path(&abs).ok()?;
    uri.set_query(Some("immutable=1"));
    let conn = rusqlite::Connection::open_with_flags(
        uri.as_str(),
        flags | rusqlite::OpenFlags::SQLITE_OPEN_URI,
    )
    .ok()?;
    conn.busy_timeout(Duration::ZERO).ok()?;
    conn.prepare("SELECT 1 FROM sqlite_master LIMIT 1").ok()?;
    Some(conn)
}

fn canonical_conv_dir(conv_dir: &Path, canonical_base: Option<&Path>) -> Option<PathBuf> {
    conv_dir
        .canonicalize()
        .ok()
        .or_else(|| canonical_base.map(|base| base.join("conversations")))
}

fn trajectory_cache_key(path: &Path) -> PathBuf {
    if let Ok(canonical) = path.canonicalize() {
        return canonical;
    }
    let mut missing = Vec::new();
    let mut cur = path;
    while let (Some(parent), Some(name)) = (cur.parent(), cur.file_name()) {
        missing.push(name.to_os_string());
        if let Ok(mut canonical) = parent.canonicalize() {
            for component in missing.into_iter().rev() {
                canonical.push(component);
            }
            return canonical;
        }
        cur = parent;
    }
    path.to_path_buf()
}

fn prune_trajectory_cache(
    conv_prefix: &Path,
    seen_dbs: &HashSet<PathBuf>,
    keep_existing_files: bool,
) {
    if !keep_existing_files {
        TRAJECTORY_CACHE
            .lock_recover()
            .retain(|path, _| !path.starts_with(conv_prefix) || seen_dbs.contains(path));
        return;
    }
    let candidates: Vec<PathBuf> = TRAJECTORY_CACHE
        .lock_recover()
        .keys()
        .filter(|path| path.starts_with(conv_prefix) && !seen_dbs.contains(*path))
        .cloned()
        .collect();
    let missing: HashSet<PathBuf> = candidates
        .into_iter()
        .filter(|path| !path.is_file())
        .collect();
    if !missing.is_empty() {
        TRAJECTORY_CACHE
            .lock_recover()
            .retain(|path, _| !missing.contains(path));
    }
}

/// Returns the canonicalized path of `conversations/<id>.db` when it exists inside `canonical_base`.
/// Returning the canonical path keeps `TRAJECTORY_CACHE` keys aligned with `delete_session`.
fn db_file(conv_dir: &Path, canonical_base: Option<&Path>, id: &str) -> Option<PathBuf> {
    let path = conv_dir.join(format!("{id}.db"));
    if !path.is_file() {
        return None;
    }
    let canonical = path.canonicalize().ok()?;
    canonical_base
        .is_none_or(|base| canonical.starts_with(base))
        .then_some(canonical)
}

const SIDE_QUESTION_TRAJECTORY_TYPE: i64 = 22;

#[derive(Clone, Copy, PartialEq, Eq)]
struct FileStamp {
    modified: SystemTime,
    len: u64,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct DbStamp {
    db: FileStamp,
    wal: Option<FileStamp>,
}

fn db_stamp(db_path: &Path) -> Option<DbStamp> {
    let db_meta = fs::metadata(db_path).ok()?;
    let db = FileStamp {
        modified: db_meta.modified().ok()?,
        len: db_meta.len(),
    };
    let wal = match fs::metadata(wal_sibling_path(db_path)) {
        Ok(meta) => Some(FileStamp {
            modified: meta.modified().ok()?,
            len: meta.len(),
        }),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(_) => return None,
    };
    Some(DbStamp { db, wal })
}

static TRAJECTORY_CACHE: LazyLock<Mutex<HashMap<PathBuf, (DbStamp, bool)>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

pub(crate) fn clear_trajectory_cache() {
    let mut guard = TRAJECTORY_CACHE.lock_recover();
    guard.clear();
    guard.shrink_to_fit();
}

/// Side questions (`/btw`) use `trajectory_meta.trajectory_type = 22` (`SIDE_QUESTION`) and are
/// excluded. Results are cached by canonical path + `.db`/`-wal` stamp so list refreshes do not
/// reopen every database while still noticing uncheckpointed WAL updates.
fn is_non_main_trajectory(canonical_db_path: &Path) -> bool {
    let stamp = db_stamp(canonical_db_path);
    if let Some(stamp) = stamp {
        if let Some(&(cached_stamp, non_main)) =
            TRAJECTORY_CACHE.lock_recover().get(canonical_db_path)
        {
            if cached_stamp == stamp {
                return non_main;
            }
        }
    }
    let Some(conn) = open_db(canonical_db_path) else {
        return false;
    };
    let result = conn.query_row(
        "SELECT trajectory_type FROM trajectory_meta LIMIT 1",
        [],
        |r| r.get::<_, Option<i64>>(0),
    );
    let non_main = match result {
        Ok(t) => t == Some(SIDE_QUESTION_TRAJECTORY_TYPE),
        Err(rusqlite::Error::QueryReturnedNoRows) => false,
        Err(rusqlite::Error::SqliteFailure(err, Some(ref msg)))
            if err.code == rusqlite::ErrorCode::Unknown && msg.contains("no such") =>
        {
            false
        }
        Err(_) => return false,
    };
    if let Some(stamp) = stamp {
        TRAJECTORY_CACHE
            .lock_recover()
            .insert(canonical_db_path.to_path_buf(), (stamp, non_main));
    }
    non_main
}

fn read_summaries(
    root: &Path,
    base: &Path,
    canonical_root: Option<&Path>,
    canonical_base: Option<&Path>,
    resume: &ResumeMode,
    seen_dbs: &mut HashSet<PathBuf>,
) -> SummaryIndex {
    let mut index = SummaryIndex::default();
    let conv_dir = base.join("conversations");
    let has_conv_dir = conv_dir.is_dir();
    let Some(conn) = open_db(&base.join("conversation_summaries.db")) else {
        return index;
    };
    let sql = "SELECT conversation_id, title, workspace_uris, preview, last_modified_time, step_count, nesting_depth, agent_name FROM conversation_summaries";
    let fallback = "SELECT conversation_id, title, workspace_uris, preview, last_modified_time, 1, 0, '' FROM conversation_summaries";
    let Ok(mut query) = conn.prepare(sql).or_else(|_| conn.prepare(fallback)) else {
        return index;
    };
    let Ok(rows) = query.query_map([], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, Option<String>>(1)?.unwrap_or_default(),
            r.get::<_, Option<String>>(2)?.unwrap_or_default(),
            r.get::<_, Option<String>>(3)?.unwrap_or_default(),
            r.get::<_, Option<String>>(4)?.unwrap_or_default(),
            r.get::<_, Option<i64>>(5)?.unwrap_or(1),
            r.get::<_, Option<i64>>(6)?.unwrap_or(0),
            r.get::<_, Option<String>>(7)?.unwrap_or_default(),
        ))
    }) else {
        return index;
    };
    let mut had_row_err = false;
    for row in rows {
        let Ok((id, title, uris, preview, modified, step_count, nesting_depth, agent_name)) = row
        else {
            had_row_err = true;
            continue;
        };
        if !valid_session_id(&id) {
            continue;
        }
        if nesting_depth > 0 || !agent_name.is_empty() {
            index.subagents.insert(id);
            continue;
        }
        if step_count <= 0 {
            continue;
        }
        let conv_db = db_file(&conv_dir, canonical_base, &id);
        if has_conv_dir
            && conv_db.is_none()
            && valid_transcript(root, canonical_root, &id).is_none()
        {
            continue;
        }
        if conv_db.as_ref().is_some_and(|db_path| {
            seen_dbs.insert(db_path.clone());
            is_non_main_trajectory(db_path)
        }) {
            continue;
        }
        let project_dir = serde_json::from_str::<Vec<String>>(&uris)
            .ok()
            .and_then(|v| v.into_iter().next())
            .and_then(|uri| url::Url::parse(&uri).ok()?.to_file_path().ok())
            .map(|p| p.to_string_lossy().into_owned());
        let last_active_at = parse_timestamp_to_ms(&Value::String(modified.clone()))
            .or_else(|| {
                chrono::NaiveDateTime::parse_from_str(&modified, "%Y-%m-%d %H:%M:%S%.f")
                    .ok()
                    .map(|t| t.and_utc().timestamp_millis())
            })
            .filter(|&ms| ms > 0);
        let title = title.trim();
        let preview_text = user_request(preview.trim()).trim();
        let title = (!title.is_empty())
            .then(|| title.to_string())
            .or_else(|| (!preview_text.is_empty()).then(|| truncate_summary(preview_text, 80)));
        index.sessions.insert(
            id.clone(),
            SessionMeta {
                provider_id: "agy".into(),
                session_id: id.clone(),
                title,
                summary: (!preview_text.is_empty()).then(|| truncate_summary(preview_text, 160)),
                project_dir,
                created_at: None,
                last_active_at,
                source_path: None,
                resume_command: resume.command(&id),
            },
        );
    }
    if !had_row_err {
        index.has_db = true;
    }
    index
}

/// agy stores each prompt wrapped in `<USER_REQUEST>`, followed by context it adds itself
/// (`<ADDITIONAL_METADATA>`, `<USER_SETTINGS_CHANGE>`, ...). T3 Code's ACP bridge may further
/// wrap the first turn with `<t3_code_instructions>...</t3_code_instructions>` and
/// `<user_request>...</user_request>`. Only the user's text is shown.
fn user_request(content: &str) -> &str {
    let extracted = content
        .split_once("<USER_REQUEST>")
        .and_then(|(_, rest)| rest.split_once("</USER_REQUEST>"))
        .map(|(inner, _)| inner.trim());
    let candidate = extracted.unwrap_or_else(|| content.trim());
    if candidate.starts_with("<t3_code_instructions>") {
        if let Some((_, after_instructions)) = candidate.split_once("</t3_code_instructions>") {
            if let Some((_, after_open)) = after_instructions.split_once("<user_request>") {
                if let Some((prompt, _)) = after_open.split_once("</user_request>") {
                    return prompt.trim();
                }
            }
        }
        if candidate == "<t3_code_instructions>" {
            return "";
        }
    }
    extracted.unwrap_or(content)
}

/// agy 把模型切换写进会话正文：`changed setting \`Model Selection\` from X to Y`。
/// 逐条响应本身通常没有模型字段，按 step 顺序继承最近一次切换即可还原当时的模型。
pub(crate) fn model_from_settings_change(content: &str) -> Option<String> {
    let start = content.find("Model Selection")?;
    let rest = &content[start..];
    let to = rest.find(" to ")? + 4;
    let tail = &rest[to..];
    // 模型名里本身有点（Gemini 3.8），只把「句号 + 空格」当成句子结束。
    let end = tail
        .find(". ")
        .or_else(|| tail.find('\n'))
        .or_else(|| tail.find('`'))
        .unwrap_or(tail.len());
    let model = tail[..end].trim().trim_matches('.').trim();
    if model.is_empty() || model.eq_ignore_ascii_case("none") {
        None
    } else {
        Some(model.to_string())
    }
}

pub(crate) fn timestamp(value: &Value) -> Option<i64> {
    parse_timestamp_to_ms(&value["created_at"])
}

struct PendingCall {
    id: String,
    raw_name: String,
    subagent_type: Option<String>,
}

fn is_typed_tool_result(step: &Value, raw_name: &str) -> bool {
    let Some(kind) = step["type"].as_str() else {
        return false;
    };
    if kind == "GENERIC" {
        return true;
    }
    if kind == "ERROR_MESSAGE"
        && step["source"]
            .as_str()
            .is_none_or(|source| source == "SYSTEM")
    {
        return true;
    }
    if step["source"].as_str() != Some("MODEL") || kind == "PLANNER_RESPONSE" {
        return false;
    }
    match raw_name {
        "replace_file_content"
        | "edit_file"
        | "multi_replace_file_content"
        | "write_to_file"
        | "write_file" => kind == "CODE_ACTION",
        "list_dir" => kind == "LIST_DIRECTORY",
        "run_command" | "run_shell_command" => matches!(kind, "RUN_COMMAND" | "RUN_SHELL_COMMAND"),
        _ => kind.eq_ignore_ascii_case(raw_name),
    }
}

/// `DONE` describes the tool step, not the process's exit status. Only inspect shell
/// metadata before `Output:` / `Command output:`, never arbitrary stdout or file contents.
fn antigravity_command_exit_code(step: &Value, output: &str) -> Option<i32> {
    if let Some(code) = step
        .get("exit_code")
        .and_then(Value::as_i64)
        .and_then(|code| i32::try_from(code).ok())
    {
        return Some(code);
    }
    if !output.trim_start().starts_with("Created At:") {
        return None;
    }
    for line in output.lines().take(12).map(str::trim) {
        if matches!(line, "Output:" | "Command Output:" | "Command output:") {
            break;
        }
        if let Some(code) = line.strip_prefix("The command failed with exit code:") {
            return code.trim().parse().ok();
        }
        if let Some(code) = line
            .strip_prefix("Command exited with code ")
            .map(|s| s.trim_end_matches('.'))
        {
            return code.trim().parse().ok();
        }
        if line == "The command completed successfully." {
            return Some(0);
        }
    }
    None
}

pub fn load_messages(path: &Path) -> Result<Vec<SessionMessage>, String> {
    let mut messages = Vec::new();
    let mut pending_calls: VecDeque<PendingCall> = VecDeque::new();
    let mut subagent_labels: HashMap<String, String> = HashMap::new();
    let mut current_model: Option<String> = None;

    for (step_index, span, value) in spanned_records(path)? {
        let ts = timestamp(&value);
        let step_type = value["type"].as_str();
        let mut role = "system";
        let mut injected = false;
        let mut msg_blocks = Vec::new();

        match step_type {
            Some("USER_INPUT") => {
                role = "user";
                pending_calls.clear();
                let raw = value["content"].as_str().unwrap_or_default();
                if let Some(model) = model_from_settings_change(raw) {
                    current_model = Some(model);
                }
                let content = user_request(raw).trim();
                if !content.is_empty() {
                    msg_blocks.push(SessionBlock::text(content));
                }
                for image in media_images(&value, span) {
                    msg_blocks.push(SessionBlock::Image { image });
                }
            }
            _ if step_type == Some("GENERIC")
                || pending_calls
                    .front()
                    .is_some_and(|call| is_typed_tool_result(&value, &call.raw_name)) =>
            {
                role = "tool";
                let (call_id, raw_name, pending_subagent_type) = match pending_calls.pop_front() {
                    Some(call) => (call.id, Some(call.raw_name), call.subagent_type),
                    None => (format!("step-{step_index}-result"), None, None),
                };
                let content_value = &value["content"];
                let content = match content_value {
                    Value::String(text) => text.clone(),
                    Value::Object(map) => map
                        .get("text")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_string(),
                    Value::Array(items) => items
                        .iter()
                        .filter_map(|item| {
                            item.as_str()
                                .or_else(|| item.get("text").and_then(Value::as_str))
                        })
                        .collect::<Vec<_>>()
                        .join("\n"),
                    _ => String::new(),
                };
                let error = value["error"].as_str().unwrap_or_default();
                if let Some(subagent_type) = pending_subagent_type {
                    if let Some(conv_id) = extract_subagent_conversation_id(&content) {
                        let label = if !subagent_type.is_empty() {
                            subagent_type
                        } else {
                            default_subagent_label(&conv_id)
                        };
                        subagent_labels.insert(conv_id, label);
                    }
                }
                let (output, pointer) = if !content.trim().is_empty() {
                    (
                        content.as_str(),
                        if content_value.is_object() {
                            "/content/text"
                        } else {
                            "/content"
                        },
                    )
                } else if !error.trim().is_empty() {
                    (error, "/error")
                } else {
                    (content.as_str(), "/content")
                };
                let exit_code = raw_name
                    .as_deref()
                    .filter(|name| matches!(*name, "run_command" | "run_shell_command"))
                    .and_then(|_| antigravity_command_exit_code(&value, output));
                let status_str = value["status"].as_str().unwrap_or_default();
                let status = if step_type == Some("ERROR_MESSAGE")
                    || matches!(status_str, "ERROR" | "INVALID")
                    || !error.is_empty()
                    || (status_str == "DONE" && exit_code.is_some_and(|code| code != 0))
                {
                    ToolStatus::Error
                } else if matches!(status_str, "CANCELLED" | "CANCELED" | "INTERRUPTED") {
                    ToolStatus::Interrupted
                } else if status_str == "RUNNING" {
                    ToolStatus::Pending
                } else if status_str == "DONE" {
                    ToolStatus::Success
                } else {
                    ToolStatus::Unknown
                };
                let mut block = blocks::tool_result_block(call_id, status, output, || {
                    Some(span.content_ref(pointer))
                });
                if let SessionBlock::ToolResult {
                    exit_code: code,
                    images,
                    ..
                } = &mut block
                {
                    *code = exit_code;
                    *images = media_images(&value, span);
                }
                msg_blocks.push(block);
            }
            _ if step_type == Some("PLANNER_RESPONSE") || value["source"] == "MODEL" => {
                role = "assistant";
                pending_calls.clear();
                if let Some(thinking) = value["thinking"].as_str().filter(|s| !s.trim().is_empty())
                {
                    msg_blocks.push(blocks::thinking_block(thinking, None, None, || {
                        Some(span.content_ref("/thinking"))
                    }));
                }
                if let Some(content) = value["content"].as_str().filter(|s| !s.trim().is_empty()) {
                    msg_blocks.push(SessionBlock::text(content));
                }
                if let Some(calls) = value["tool_calls"].as_array() {
                    for (idx, call) in calls.iter().enumerate() {
                        let call_id = call["id"]
                            .as_str()
                            .filter(|s| !s.is_empty())
                            .map(str::to_string)
                            .unwrap_or_else(|| format!("step-{step_index}-call-{idx}"));
                        let raw_name = call["name"]
                            .as_str()
                            .or_else(|| call.pointer("/function/name").and_then(Value::as_str))
                            .unwrap_or("unknown");
                        let args = call.get("args").unwrap_or(&Value::Null);
                        let subagent_type = (raw_name == "invoke_subagent").then(|| {
                            let label = blocks::str_field(args, &["TypeName", "type_name"])
                                .map(sanitize_subagent_label)
                                .unwrap_or_default();
                            if let Some(conv_id) =
                                blocks::str_field(args, &["ConversationId", "conversation_id"])
                            {
                                if !label.is_empty() {
                                    subagent_labels.insert(conv_id.to_string(), label.clone());
                                }
                            }
                            label
                        });
                        pending_calls.push_back(PendingCall {
                            id: call_id.clone(),
                            raw_name: raw_name.to_string(),
                            subagent_type,
                        });
                        msg_blocks.push(agy_tool_call(&call_id, raw_name, args, span, idx));
                    }
                }
            }
            Some("SYSTEM_MESSAGE") => {
                let inner = strip_system_message_wrapper(value["content"].as_str().unwrap_or(""));
                if value["source"] == "SYSTEM_SDK" {
                    injected = true;
                    if !inner.is_empty() {
                        msg_blocks.push(SessionBlock::text(inner));
                    }
                } else if let Some((sender, body)) = parse_message_envelope(inner) {
                    let (first_line, rest) = body.split_once('\n').unwrap_or((body, ""));
                    if !sender.is_empty() && sender != "system" && !sender.contains("/task-") {
                        let label = subagent_labels
                            .get(sender)
                            .cloned()
                            .unwrap_or_else(|| default_subagent_label(sender));
                        msg_blocks.push(SessionBlock::event(
                            EventKind::SubAgent,
                            Some(format!("{label}: {}", first_line.trim())),
                            None,
                        ));
                    } else {
                        msg_blocks.push(SessionBlock::event(
                            EventKind::Info,
                            Some(first_line.trim().to_string()),
                            None,
                        ));
                    }
                    if !rest.trim().is_empty() {
                        msg_blocks.push(SessionBlock::text(rest.trim().to_string()));
                    }
                } else if !inner.is_empty() {
                    msg_blocks.push(SessionBlock::text(inner));
                }
            }
            Some("CHECKPOINT") => {
                let content = value["content"].as_str().unwrap_or_default();
                if !content.trim().is_empty() {
                    msg_blocks.push(blocks::summary_event_block(
                        EventKind::Compaction,
                        content,
                        || Some(span.content_ref("/content")),
                    ));
                }
            }
            Some("ERROR_MESSAGE") => {
                let err = value["error"]
                    .as_str()
                    .filter(|s| !s.trim().is_empty())
                    .or_else(|| value["content"].as_str().filter(|s| !s.trim().is_empty()))
                    .unwrap_or("Error");
                msg_blocks.push(SessionBlock::event(
                    EventKind::Error,
                    Some(err.trim().to_string()),
                    None,
                ));
            }
            _ => {
                let content = value["content"].as_str().unwrap_or_default();
                let text = if content.is_empty() {
                    serde_json::to_string_pretty(&value).unwrap_or_default()
                } else {
                    content.to_string()
                };
                if !text.trim().is_empty() {
                    msg_blocks.push(SessionBlock::text(text));
                }
            }
        }

        if msg_blocks.is_empty() {
            continue;
        }
        let mut message = SessionMessage::from_blocks(role, ts, msg_blocks);
        message.id = Some(step_index.to_string());
        message.injected = injected;
        message.meta = message_meta(
            &value,
            (role == "assistant")
                .then_some(())
                .and(current_model.as_deref()),
        );
        messages.push(message);
    }
    assign_turn_ids(&mut messages);
    Ok(messages)
}

fn message_meta(value: &Value, inherited_model: Option<&str>) -> Option<MessageMeta> {
    let meta = MessageMeta {
        model: value["model"]
            .as_str()
            .filter(|s| !s.trim().is_empty() && !s.eq_ignore_ascii_case("unknown"))
            .or(inherited_model)
            .map(String::from),
        input_tokens: value["input_tokens"].as_u64(),
        output_tokens: value["output_tokens"].as_u64(),
        cache_read_tokens: value["cache_read_tokens"].as_u64(),
        cache_write_tokens: value["cache_write_tokens"].as_u64(),
        reasoning_tokens: value["reasoning_tokens"].as_u64(),
        ..Default::default()
    };
    (meta != MessageMeta::default()).then_some(meta)
}

fn media_images(value: &Value, span: JsonlSpan) -> Vec<ImageRef> {
    value["media"]
        .as_array()
        .into_iter()
        .flatten()
        .enumerate()
        .filter_map(|(idx, item)| {
            let media_type =
                blocks::str_field(item, &["mime_type", "mimeType", "media_type", "mediaType"])
                    .unwrap_or("image/png");
            if !media_type.starts_with("image/") {
                return None;
            }
            let (field, val) = ["data", "inline_data", "uri", "path"]
                .into_iter()
                .find_map(|k| item[k].as_str().filter(|s| !s.is_empty()).map(|s| (k, s)))?;
            let (source, size) =
                if matches!(field, "data" | "inline_data") || val.starts_with("data:") {
                    (
                        ImageSource::Inline {
                            content: span.content_ref(format!("/media/{idx}/{field}")),
                        },
                        blocks::estimate_base64_size(val.len()),
                    )
                } else {
                    (
                        ImageSource::LocalFile {
                            path: val.to_string(),
                        },
                        0,
                    )
                };
            Some(ImageRef {
                source,
                media_type: media_type.to_string(),
                size,
                alt: blocks::str_field(item, &["alt", "name", "filename"]).map(str::to_string),
            })
        })
        .collect()
}

fn sanitize_subagent_label(raw: &str) -> String {
    raw.trim()
        .chars()
        .map(|c| {
            if c.is_whitespace() || c == ':' {
                '-'
            } else {
                c
            }
        })
        .take(40)
        .collect()
}

fn default_subagent_label(sender: &str) -> String {
    let prefix: String = sender
        .trim()
        .chars()
        .filter(|c| !c.is_whitespace() && *c != ':')
        .take(8)
        .collect();
    if prefix.is_empty() {
        "subagent".to_string()
    } else {
        format!("subagent-{prefix}")
    }
}

fn extract_subagent_conversation_id(content: &str) -> Option<String> {
    if !content.contains("Created the following subagent:") {
        return None;
    }
    let (_, after_key) = content.split_once("\"conversationId\"")?;
    let (_, after_colon) = after_key.split_once(':')?;
    let rest = after_colon.trim_start().strip_prefix('"')?;
    let (id, _) = rest.split_once('"')?;
    (!id.is_empty()).then(|| id.to_string())
}

fn strip_system_message_wrapper(raw: &str) -> &str {
    let mut s = raw.trim();
    if s.starts_with("The following is a <SYSTEM_MESSAGE>") {
        if let Some((_, rest)) = s.split_once('\n') {
            s = rest.trim();
        }
    }
    if let Some(after_open) = s.strip_prefix("<SYSTEM_MESSAGE") {
        if let Some((_, body)) = after_open.split_once('>') {
            s = body
                .strip_suffix("</SYSTEM_MESSAGE>")
                .unwrap_or(body)
                .trim();
        }
    }
    s
}

fn parse_message_envelope(inner: &str) -> Option<(&str, &str)> {
    let rest = inner.strip_prefix("[Message]")?.trim_start();
    let (_, after_sender) = rest.split_once("sender=")?;
    let end = after_sender
        .find(char::is_whitespace)
        .unwrap_or(after_sender.len());
    let sender = &after_sender[..end];
    let (_, content) = after_sender[end..].split_once("content=")?;
    Some((sender.trim(), content.trim()))
}

fn raw_str<'a>(v: &'a Value, keys: &[&str]) -> Option<&'a str> {
    keys.iter().find_map(|k| v[*k].as_str())
}

fn agy_tool_call(
    call_id: &str,
    raw_name: &str,
    args: &Value,
    span: JsonlSpan,
    idx: usize,
) -> SessionBlock {
    let args_pointer = format!("/tool_calls/{idx}/args");
    let str_in = |keys: &[&str]| blocks::str_field(args, keys);
    let line_in = |keys: &[&str]| str_in(keys).map(blocks::one_line_title);
    let title_in = |keys: &[&str]| line_in(keys).unwrap_or_default();
    let u64_in = |keys: &[&str]| {
        keys.iter().find_map(|k| {
            let v = args.get(*k)?;
            v.as_u64()
                .or_else(|| v.as_str().and_then(|s| s.trim().parse().ok()))
        })
    };
    let path = str_in(&[
        "AbsolutePath",
        "TargetFile",
        "File",
        "Path",
        "file_path",
        "filePath",
        "path",
    ])
    .unwrap_or("");

    let mut server = None;
    let mut diff = None;
    let mapped = match raw_name {
        "invoke_subagent" | "send_message" | "manage_subagents" | "define_subagent" => Some((
            ToolKind::Agent,
            title_in(&[
                "Role",
                "role",
                "Recipient",
                "recipient",
                "Action",
                "action",
                "Name",
                "name",
                "Prompt",
                "prompt",
            ]),
            line_in(&[
                "TypeName",
                "type_name",
                "Message",
                "message",
                "ConversationId",
                "conversation_id",
                "Target",
                "Description",
            ]),
        )),
        "read_board" | "swarm" | "swarm_wait" | "post_message" => {
            let title = line_in(&["action", "Action"]).unwrap_or_else(|| raw_name.to_string());
            let detail = line_in(&["text", "message", "Message", "name", "target"])
                .or_else(|| u64_in(&["since"]).map(|n| format!("since {n}")))
                .filter(|d| d != &title);
            Some((ToolKind::Agent, title, detail))
        }
        "run_command" | "run_shell_command" => {
            let cmd = str_in(&["CommandLine", "command", "cmd"]).unwrap_or_default();
            Some((
                blocks::refine_shell_kind(cmd),
                blocks::title_shell(cmd),
                line_in(&["toolSummary", "Cwd", "cwd", "description"]),
            ))
        }
        "command_status" | "manage_task" | "send_command_input" => {
            let title = title_in(&["CommandId", "TaskId", "Action", "action"]);
            let detail = line_in(&["Input", "Status", "Action", "action"]).filter(|d| d != &title);
            Some((ToolKind::Shell, title, detail))
        }
        "view_file" | "read_file" | "view_file_outline" | "view_code_item" => {
            let detail = match (
                u64_in(&["StartLine", "start_line", "offset"]),
                u64_in(&["EndLine", "end_line"]),
            ) {
                (Some(s), Some(e)) => Some(format!(":{s}-{e}")),
                (Some(s), None) => Some(format!(":{s}")),
                (None, Some(e)) => Some(format!(":1-{e}")),
                (None, None) => line_in(&["NodePath"]).or_else(|| {
                    let items: Vec<&str> = args["NodePaths"]
                        .as_array()?
                        .iter()
                        .filter_map(Value::as_str)
                        .collect();
                    (!items.is_empty()).then(|| blocks::title_web(&items))
                }),
            };
            Some((ToolKind::Read, blocks::title_path(path), detail))
        }
        "replace_file_content" | "edit_file" | "multi_replace_file_content" => {
            let pair_counts = |item: &Value| {
                Some(blocks::line_change_counts(
                    raw_str(item, &["TargetContent", "Target", "old_string"])?,
                    raw_str(item, &["ReplacementContent", "Replacement", "new_string"])?,
                ))
            };
            let counts = match args["ReplacementChunks"].as_array() {
                Some(chunks) if !chunks.is_empty() => {
                    chunks
                        .iter()
                        .map(pair_counts)
                        .try_fold((0u32, 0u32), |(a, r), counts| {
                            let (x, y) = counts?;
                            Some((a.saturating_add(x), r.saturating_add(y)))
                        })
                }
                Some(_) => None,
                None => pair_counts(args),
            };
            diff = counts.filter(|_| !path.is_empty()).map(|(added, removed)| {
                blocks::single_file_diff(path, DiffOp::Update, added, removed)
            });
            Some((
                ToolKind::Edit,
                blocks::title_path(path),
                line_in(&["Instruction", "Description"]),
            ))
        }
        "write_to_file" | "write_file" => {
            diff = raw_str(args, &["CodeContent", "Content", "content"])
                .filter(|_| !path.is_empty())
                .map(|code| {
                    let added = u32::try_from(code.lines().count()).unwrap_or(u32::MAX);
                    let op = if args["Append"].as_bool() == Some(true) {
                        DiffOp::Update
                    } else {
                        DiffOp::Add
                    };
                    blocks::single_file_diff(path, op, added, 0)
                });
            Some((
                ToolKind::Write,
                blocks::title_path(path),
                line_in(&["Description"]),
            ))
        }
        "grep_search" | "find_by_name" | "list_dir" => {
            let pattern = line_in(&["Query", "Pattern", "query", "pattern"]);
            let dir = line_in(&[
                "SearchPath",
                "SearchDirectory",
                "DirectoryPath",
                "path",
                "dir_path",
            ]);
            let (title, detail) = match (pattern, dir) {
                (Some(p), d) => (p, d),
                (None, Some(d)) => (d, None),
                (None, None) => (String::new(), None),
            };
            Some((ToolKind::Search, title, detail))
        }
        "search_marketplace" => {
            let queries: Vec<&str> = args["queries"]
                .as_array()
                .map(|items| items.iter().filter_map(Value::as_str).collect())
                .unwrap_or_default();
            let title = if queries.is_empty() {
                title_in(&["query", "Query"])
            } else {
                blocks::title_web(&queries)
            };
            Some((ToolKind::Search, title, line_in(&["kind", "Kind"])))
        }
        "search_web" | "read_url_content" => Some((
            ToolKind::Web,
            title_in(&["query", "Query", "Url", "url"]),
            line_in(&["domain", "Domain"]),
        )),
        "webview_browser" | "browser_subagent" => Some((
            ToolKind::Web,
            title_in(&[
                "intention",
                "Intention",
                "Task",
                "task",
                "url",
                "Url",
                "script",
            ]),
            line_in(&["observation", "Observation", "RecordingName"]),
        )),
        "ask_question" | "ask_permission" => {
            let question = args
                .pointer("/questions/0/question")
                .and_then(Value::as_str)
                .or_else(|| str_in(&["Action", "question", "prompt"]));
            Some((
                ToolKind::Ask,
                question.map(blocks::title_ask).unwrap_or_default(),
                line_in(&["Target", "Reason"]),
            ))
        }
        "generate_image" => Some((
            ToolKind::Other,
            raw_name.to_string(),
            line_in(&["ImageName", "toolSummary", "Prompt"]),
        )),
        "call_mcp_tool" | "list_resources" | "read_resource" => {
            let srv = str_in(&["ServerName", "server_name", "server"]);
            server = srv.map(str::to_string);
            let tool = str_in(&["ToolName", "tool_name", "tool"]).unwrap_or(raw_name);
            let title = match srv {
                Some(srv) => blocks::title_mcp(srv, tool),
                None => blocks::one_line_title(tool),
            };
            let detail = if raw_name == "call_mcp_tool" {
                args.get("Arguments")
                    .and_then(blocks::first_string_field)
                    .or_else(|| line_in(&["Arguments"]))
            } else {
                line_in(&["Uri", "uri"])
            };
            Some((ToolKind::Mcp, title, detail))
        }
        name if name.starts_with("mcp_") && !name.starts_with("mcp__") => {
            let rest = &name["mcp_".len()..];
            let (srv, tool) = rest.split_once('_').unwrap_or((rest, rest));
            server = Some(srv.to_string());
            let detail = line_in(&["toolSummary", "query", "chunk_id", "uri"])
                .or_else(|| blocks::first_string_field(args));
            Some((ToolKind::Mcp, blocks::title_mcp(srv, tool), detail))
        }
        _ => None,
    };

    if let Some((kind, title, detail)) = mapped {
        let preview = blocks::input_preview(args);
        SessionBlock::ToolCall {
            id: call_id.to_string(),
            raw_name: raw_name.to_string(),
            kind,
            title,
            detail,
            server,
            input_preview: preview.text,
            input_total_len: preview.total_len,
            input_full: preview.truncated.then(|| span.content_ref(args_pointer)),
            diff,
            by_user: false,
        }
    } else {
        blocks::tool_call_block(ToolSource::Generic, call_id, raw_name, args, || {
            Some(span.content_ref(args_pointer))
        })
    }
}

/// Delete a CLI conversation the way agy's picker (`/resume`, F4) does: its row in
/// `conversation_summaries.db` (list + full-text search), its entry in
/// `jetbox_summaries_proto.pb`, then `conversations/<id>.db`, `brain/<id>/` and the annotation.
///
/// The jetbox file is the source agy rebuilds the summaries table from, so dropping only the
/// table rows would bring the conversation back on the next start. It is changed first in
/// memory and checked to be the known map layout; anything else is refused before writing.
/// IDE conversations (`~/.gemini/antigravity`) keep their index elsewhere and stay read-only.
pub fn delete_session(root: &Path, path: &Path, session_id: &str) -> Result<bool, String> {
    if !valid_session_id(session_id) {
        return Err("Invalid Antigravity session ID".into());
    }
    let expected = root
        .join(session_id)
        .join(".system_generated")
        .join("logs")
        .join("transcript_full.jsonl");
    if path != expected {
        return Err(format!(
            "Unexpected Antigravity session source: {}",
            path.display()
        ));
    }
    let app_dir = root
        .parent()
        .filter(|_| root.file_name().is_some_and(|name| name == "brain"))
        .filter(|dir| {
            dir.file_name()
                .is_some_and(|name| name == "antigravity-cli")
        })
        .ok_or("Delete this session in Antigravity to keep its index and summaries consistent")?;

    // agy holds this lock while the conversation is open; keep it until the files are gone.
    let presence = app_dir.join("presence").join(format!("{session_id}.lock"));
    let presence_lock = lock_presence(&presence)?;

    let jetbox_path = app_dir.join("jetbox_summaries_proto.pb");
    let jetbox = match fs::read(&jetbox_path) {
        Ok(bytes) => Some(jetbox_without(&bytes, session_id)?),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(format!("Cannot read Antigravity conversation index: {e}")),
    };

    delete_summary_rows(&app_dir.join("conversation_summaries.db"), session_id)?;
    if let Some(Some(bytes)) = jetbox {
        crate::config::atomic_write_private(&jetbox_path, &bytes)
            .map_err(|e| format!("Cannot update Antigravity conversation index: {e}"))?;
    }

    let conversation = app_dir
        .join("conversations")
        .join(format!("{session_id}.db"));
    let cache_key = trajectory_cache_key(&conversation);
    ignore_missing(&conversation, fs::remove_file(&conversation))?;
    TRAJECTORY_CACHE.lock_recover().remove(&cache_key);
    for file in [
        wal_sibling_path(&conversation),
        conversation.with_extension("db-shm"),
        app_dir
            .join("annotations")
            .join(format!("{session_id}.pbtxt")),
    ] {
        ignore_missing(&file, fs::remove_file(&file))?;
    }
    let brain_dir = root.join(session_id);
    ignore_missing(&brain_dir, fs::remove_dir_all(&brain_dir))?;
    // Windows cannot delete a file this process still has open.
    drop(presence_lock);
    ignore_missing(&presence, fs::remove_file(&presence))?;
    Ok(true)
}

// `rust-version` in Cargo.toml is stale (dependencies already need 1.88); the pinned
// toolchain (rust-toolchain.toml) has `File::try_lock`.
#[allow(clippy::incompatible_msrv)]
fn lock_presence(path: &Path) -> Result<Option<fs::File>, String> {
    let file = match fs::OpenOptions::new().read(true).write(true).open(path) {
        Ok(file) => file,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => {
            return Err(format!(
                "Cannot check whether agy is using this session: {e}"
            ))
        }
    };
    match file.try_lock() {
        Ok(()) => Ok(Some(file)),
        Err(fs::TryLockError::WouldBlock) => {
            Err("This conversation is open in agy. Close it there before deleting".into())
        }
        Err(fs::TryLockError::Error(e)) => Err(format!(
            "Cannot check whether agy is using this session: {e}"
        )),
    }
}

fn delete_summary_rows(db: &Path, session_id: &str) -> Result<(), String> {
    if !db.exists() {
        return Ok(());
    }
    let err = |e: rusqlite::Error| format!("Cannot update Antigravity conversation list: {e}");
    let mut conn = rusqlite::Connection::open(db).map_err(err)?;
    conn.busy_timeout(std::time::Duration::from_secs(5))
        .map_err(err)?;
    let tx = conn.transaction().map_err(err)?;
    for table in [
        "conversation_summaries",
        "conversations_fts",
        "conversation_parents",
    ] {
        let exists: bool = tx
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name = ?1)",
                [table],
                |row| row.get(0),
            )
            .map_err(err)?;
        if exists {
            tx.execute(
                &format!("DELETE FROM {table} WHERE conversation_id = ?1"),
                [session_id],
            )
            .map_err(err)?;
        }
    }
    tx.commit().map_err(err)
}

fn ignore_missing(path: &Path, result: std::io::Result<()>) -> Result<(), String> {
    match result {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(format!("Failed to delete {}: {e}", path.display())),
    }
}

/// `jetbox_summaries_proto.pb` is a `map<string, Summary>`: repeated top-level field 1, each a
/// message whose field 1 is the conversation id. Returns the file without that id's entry, or
/// `None` when it has none. Any other layout is refused rather than rewritten.
fn jetbox_without(bytes: &[u8], session_id: &str) -> Result<Option<Vec<u8>>, String> {
    let unknown =
        || "Unrecognized Antigravity conversation index; delete this session in agy".to_string();
    let mut kept = Vec::with_capacity(bytes.len());
    let mut dropped = false;
    let mut rest = bytes;
    while !rest.is_empty() {
        let (field, wire, body, len) = proto_field(rest).ok_or_else(unknown)?;
        if field != 1 || wire != 2 {
            return Err(unknown());
        }
        let (key_field, key_wire, key, _) = proto_field(body).ok_or_else(unknown)?;
        if key_field != 1 || key_wire != 2 {
            return Err(unknown());
        }
        if key == session_id.as_bytes() {
            dropped = true;
        } else {
            kept.extend_from_slice(&rest[..len]);
        }
        rest = &rest[len..];
    }
    Ok(dropped.then_some(kept))
}

/// One length-delimited field: `(field number, wire type, payload, bytes consumed)`. Other wire
/// types are reported with an empty payload so the caller can reject them.
fn proto_field(bytes: &[u8]) -> Option<(u64, u8, &[u8], usize)> {
    fn varint(bytes: &[u8], at: &mut usize) -> Option<u64> {
        let mut value = 0u64;
        for shift in (0..64).step_by(7) {
            let byte = *bytes.get(*at)?;
            *at += 1;
            value |= u64::from(byte & 0x7f) << shift;
            if byte < 0x80 {
                return Some(value);
            }
        }
        None
    }
    let mut at = 0;
    let key = varint(bytes, &mut at)?;
    let wire = (key & 7) as u8;
    if wire != 2 {
        return Some((key >> 3, wire, &[], at));
    }
    let len = usize::try_from(varint(bytes, &mut at)?).ok()?;
    let end = at.checked_add(len).filter(|end| *end <= bytes.len())?;
    Some((key >> 3, wire, &bytes[at..end], end))
}

#[cfg(test)]
#[path = "agy/tests.rs"]
mod tests;
