pub(crate) mod background;
pub mod cache;
mod children;
#[cfg(any(test, feature = "sessions-cli"))]
pub mod cli;
pub mod content;
#[cfg(windows)]
pub(crate) mod hermes_wsl;
pub(crate) mod index_lock;
pub mod meta;
pub mod model;
pub mod providers;
mod schema;
pub mod search;
mod search_revision;
pub mod terminal;
mod tool_rows;

use crate::sync_utils::MutexExt;
use serde::{Deserialize, Serialize};
use std::cell::OnceCell;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};

// 其余模型类型从 `session_manager::model` 引用
pub use model::SessionMessage;
use providers::{
    agy, claude, codebuddy, codex, copilot, dsh, gemini, grokbuild, hermes, kimi, mcode, omp,
    openclaw, opencode, pi, qoder, stepcode, workbuddy, zcode,
};

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionMeta {
    pub provider_id: String,
    pub session_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub project_dir: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub created_at: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_active_at: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resume_command: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeleteSessionRequest {
    pub provider_id: String,
    pub session_id: String,
    pub source_path: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DeleteSessionOutcome {
    pub provider_id: String,
    pub session_id: String,
    pub source_path: String,
    pub success: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// GUI 的列表读取：完整扫描后立即返回，快照交给后台线程写（spec「设计 3」，D31）
pub fn scan_sessions() -> Vec<SessionMeta> {
    scan_sessions_in(
        scan_sessions_with_status,
        &RECENT_SCAN,
        &meta::APP_SNAPSHOTS,
    )
}

/// [`scan_sessions`] 的实现，扫描、复用槽、快照写入者可替换（测试用）。扫描结果照常登记给
/// 紧接着的正文同步复用；快照只交给写入者，不等它写完。
fn scan_sessions_in(
    scan: impl FnOnce() -> SessionScan,
    recent: &Mutex<Option<(Instant, SessionScan)>>,
    snapshots: &Arc<meta::SnapshotWriter>,
) -> Vec<SessionMeta> {
    let scan = scan();
    snapshots.submit(scan.clone());
    let sessions = scan.sessions.clone();
    *recent.lock_recover() = Some((Instant::now(), scan));
    sessions
}

// The index request follows list_sessions. Reuse that scan once, including its
// completeness flags; enabling from a cached page or a queued rerun scans afresh.
static RECENT_SCAN: LazyLock<Mutex<Option<(Instant, SessionScan)>>> =
    LazyLock::new(|| Mutex::new(None));
const SCAN_REUSE_WINDOW: Duration = Duration::from_secs(5);

pub(crate) fn scan_for_index() -> SessionScan {
    take_recent_scan(&RECENT_SCAN, Instant::now()).unwrap_or_else(scan_and_record)
}

/// 完整扫描，结束后同步写一次元数据快照（spec「设计 3」），写完才返回。正文同步没有可复用的
/// 扫描时用它（同步本来就在后台线程里）；GUI 的列表读取不走这里，见 [`scan_sessions`]。
/// 快照以 GUI 的写入权写，不受正文开关约束；写入失败只记日志，扫描结果照常返回。
fn scan_and_record() -> SessionScan {
    let scan = scan_sessions_with_status();
    meta::record_app_snapshot(&scan);
    scan
}

fn take_recent_scan(
    slot: &Mutex<Option<(Instant, SessionScan)>>,
    now: Instant,
) -> Option<SessionScan> {
    let (created, scan) = slot.lock_recover().take()?;
    (now.saturating_duration_since(created) <= SCAN_REUSE_WINDOW
        && scan.revision.is_current()
        && scan.providers_still_enabled())
    .then_some(scan)
}

// 删除会使之前开始的扫描过期，包括仍在排队的快照、可复用的列表和正在解析的正文。
// 在写连接锁内复查，保证旧写入要么先于删除完成，要么不再落库。
static DELETIONS: AtomicUsize = AtomicUsize::new(0);

#[derive(Clone, Copy)]
struct ScanRevision(usize);

impl Default for ScanRevision {
    fn default() -> Self {
        Self(DELETIONS.load(Ordering::Acquire))
    }
}

impl ScanRevision {
    fn is_current(self) -> bool {
        self.0 == DELETIONS.load(Ordering::Acquire)
    }
}

#[derive(Clone, Default)]
pub(crate) struct SessionScan {
    pub sessions: Vec<SessionMeta>,
    pub complete_providers: HashSet<String>,
    revision: ScanRevision,
}

impl SessionScan {
    // 列表返回后用户可能停用应用。复用前同时检查有会话的来源和本轮允许清理的来源。
    fn providers_still_enabled(&self) -> bool {
        let enabled: HashSet<_> = scanned_providers().collect();
        self.complete_providers
            .iter()
            .chain(self.sessions.iter().map(|session| &session.provider_id))
            .all(|id| enabled.contains(id.as_str()))
    }
}

type Scanner = fn(&mut providers::utils::ScanStatus) -> Vec<SessionMeta>;

/// 各应用的会话扫描器。来源 ID 就是应用 ID（`AppType::as_str`）。
fn scanners() -> [(&'static str, Scanner); 19] {
    [
        ("codex", codex::scan_sessions_with_status),
        ("claude", claude::scan_sessions_with_status),
        ("opencode", opencode::scan_sessions_with_status),
        ("openclaw", openclaw::scan_sessions_with_status),
        ("gemini", gemini::scan_sessions_with_status),
        ("hermes", hermes::scan_sessions_with_status),
        ("grokbuild", grokbuild::scan_sessions_with_status),
        ("pi", pi::scan_sessions_with_status),
        ("omp", omp::scan_sessions_with_status),
        ("stepcode", stepcode::scan_sessions_with_status),
        ("mcode", mcode::scan_sessions_with_status),
        ("copilot", copilot::scan_sessions_with_status),
        // 国际版和国内版的会话都归在 qoder 下
        ("qoder", qoder::scan_sessions_with_status),
        // 以下来源的扫描还不报告读取失败，按完整处理
        ("kimi", |_| kimi::scan_sessions()),
        ("dsh", |_| dsh::scan_sessions()),
        ("agy", |_| agy::scan_sessions()),
        ("workbuddy", |_| workbuddy::scan_sessions()),
        ("codebuddy", |_| codebuddy::scan_sessions()),
        ("zcode", |_| zcode::scan_sessions()),
    ]
}

/// 停用的应用不扫、会话功能关着时全都不扫：不读它的会话文件。它也不进 `complete_providers`，正文索引里已有的条目
/// 原样留着，重新启用后的下一次扫描再对账。
pub(crate) fn provider_enabled(provider: &str) -> bool {
    provider
        .parse::<crate::app_config::AppType>()
        .is_ok_and(|app| crate::scope::Feature::Sessions.enabled_for(&app))
}

/// 会参与完整扫描的来源 id（与 [`scan_sessions_with_status`] 同一张表、同样跳过停用的应用）。
/// 停用的应用是有意不扫，不能算成「扫描不完整」。
pub(crate) fn scanned_providers() -> impl Iterator<Item = &'static str> {
    scanners()
        .into_iter()
        .map(|(provider, _)| provider)
        .filter(|provider| provider_enabled(provider))
}

/// 停用的会话仍保存在库中。先取请求范围与启用来源的交集，再计数、排序和分页。
fn visible_providers(requested: Option<&[String]>) -> Vec<String> {
    scanned_providers()
        .filter(|id| requested.is_none_or(|ids| ids.iter().any(|item| item == id)))
        .map(str::to_owned)
        .collect()
}

pub(crate) fn scan_sessions_with_status() -> SessionScan {
    use providers::utils::ScanStatus;
    let mut scan = SessionScan::default();
    std::thread::scope(|scope| {
        // 启用名单在当前线程上先筛好，再开扫描线程
        let handles: Vec<_> = scanners()
            .into_iter()
            .filter(|(provider, _)| provider_enabled(provider))
            .map(|(provider, scanner)| {
                (
                    provider,
                    scope.spawn(move || {
                        let mut status = ScanStatus::default();
                        let sessions = scanner(&mut status);
                        (sessions, status)
                    }),
                )
            })
            .collect();
        for (provider, handle) in handles {
            // A failed worker is not evidence that all its sessions were deleted.
            if let Ok((sessions, status)) = handle.join() {
                scan.sessions.extend(sessions);
                if !status.incomplete {
                    scan.complete_providers.insert(provider.to_string());
                }
            }
        }
    });
    scan.sessions.sort_by(|a, b| {
        let a_ts = a.last_active_at.or(a.created_at).unwrap_or(0);
        let b_ts = b.last_active_at.or(b.created_at).unwrap_or(0);
        b_ts.cmp(&a_ts)
    });
    scan
}

pub fn load_messages(provider_id: &str, source_path: &str) -> Result<Vec<SessionMessage>, String> {
    if provider_id == "mcode" {
        return mcode::load_messages(source_path);
    }
    // SQLite sessions use a "sqlite:" prefixed source_path
    if provider_id == "opencode" && source_path.starts_with("sqlite:") {
        return opencode::load_messages_sqlite(source_path);
    }
    if provider_id == "hermes" && source_path.starts_with("sqlite:") {
        return hermes::load_messages_sqlite(source_path);
    }
    if provider_id == "openclaw" && openclaw::is_sqlite_source(source_path) {
        return openclaw::load_messages_sqlite(source_path);
    }
    // ZCode 的会话源形如 `zcode:<sessionId>`，读的是自己的 SQLite
    if provider_id == "zcode" {
        return zcode::load_messages(source_path);
    }

    let path = Path::new(source_path);
    match provider_id {
        "codex" => codex::load_messages(path),
        "claude" => claude::load_messages(path),
        "opencode" => opencode::load_messages(path),
        "openclaw" => openclaw::load_messages(path),
        "gemini" => gemini::load_messages(path),
        "agy" => agy::load_messages(path),
        "grokbuild" => grokbuild::load_messages(path),
        "hermes" => hermes::load_messages(path),
        "pi" => pi::load_messages(path),
        "kimi" => kimi::load_messages(path),
        "omp" => omp::load_messages(path),
        "stepcode" => stepcode::load_messages(path),
        "copilot" => copilot::load_messages(path),
        "codebuddy" => codebuddy::load_messages(path),
        "dsh" => dsh::load_messages(path),
        "workbuddy" => workbuddy::load_messages(path),
        "qoder" => qoder::load_messages(path),
        _ => Err(format!("Unsupported provider: {provider_id}")),
    }
}

/// 一次读取的结果：解析结果、是否命中缓存、耗时（含校验与指纹）
pub struct LoadedTranscript {
    pub transcript: Arc<cache::Transcript>,
    pub cached: bool,
    pub parse_ms: u64,
}

/// 校验 `source_path` 归属后读取会话，未变化的源直接用 [`cache::TranscriptCache`]。
/// 解析仍走上面的 [`load_messages`] 分发。
pub fn load_transcript(provider_id: &str, source_path: &str) -> Result<LoadedTranscript, String> {
    let started = Instant::now();
    let source = content::validate_source(provider_id, source_path)?;
    let (transcript, cached) = load_validated(&source)?;
    Ok(LoadedTranscript {
        transcript,
        cached,
        parse_ms: started.elapsed().as_millis() as u64,
    })
}

fn load_validated(
    source: &content::ValidatedSource,
) -> Result<(Arc<cache::Transcript>, bool), String> {
    let fingerprint = cache::source_fingerprint(source)
        .map_err(|e| format!("Failed to read session source: {e}"))?;
    let key = (source.provider_id.clone(), source.raw.clone());
    cache::global().get_or_load(key, fingerprint, || {
        load_messages(&source.provider_id, &source.load_path()).map(cache::Transcript::new)
    })
}

/// 删除成功后同时移除该会话的解析缓存（§5.2）
pub fn delete_session(
    provider_id: &str,
    session_id: &str,
    source_path: &str,
) -> Result<bool, String> {
    delete_one(provider_id, session_id, source_path, &OnceCell::new())
}

pub fn delete_sessions(requests: &[DeleteSessionRequest]) -> Vec<DeleteSessionOutcome> {
    // 同一批只等一次写入权。超时后逐条报错，避免每个文件都再等五秒。
    let lease = OnceCell::new();
    collect_delete_session_outcomes(requests, |request| {
        delete_one(
            &request.provider_id,
            &request.session_id,
            &request.source_path,
            &lease,
        )
    })
}

fn delete_one(
    provider_id: &str,
    session_id: &str,
    source_path: &str,
    lease: &OnceCell<Result<search::ProcessLease, search::IndexError>>,
) -> Result<bool, String> {
    if let Ok(app) = provider_id.parse::<crate::app_config::AppType>() {
        crate::scope::Feature::Sessions
            .require_for(&app)
            .map_err(|e| e.to_string())?;
    }
    // CLI 从开始扫描到快照、正文落库一直持有同一份租约。先等它让出，取不到就保留原文件。
    // 本进程的后台同步会共享租约，仍由扫描代次挡住旧写入。
    lease
        .get_or_init(|| search::lease_for(&search::index_path(), search::APP_ACCESS))
        .as_ref()
        .map_err(ToString::to_string)?;
    let deleted = delete_session_source(provider_id, session_id, source_path)?;
    if deleted {
        DELETIONS.fetch_add(1, Ordering::Release);
        cache::global().remove(provider_id, source_path);
        search::forget_source(provider_id, source_path);
        meta::forget_session(provider_id, session_id, source_path);
    }
    Ok(deleted)
}

fn delete_session_source(
    provider_id: &str,
    session_id: &str,
    source_path: &str,
) -> Result<bool, String> {
    if provider_id == "dsh" {
        return Err(
            "Delete this session in DeepSeek Harness to keep its native history consistent".into(),
        );
    }
    if provider_id == "copilot" {
        return Err(
            "Delete this session in GitHub Copilot CLI to keep its session store and history consistent"
                .into(),
        );
    }
    if provider_id == "workbuddy" {
        // WorkBuddy 自己的会话列表在 workbuddy.db 和 sessions/ 里，只删 jsonl 会让它的索引失效。
        return Err(
            "Delete this session in WorkBuddy to keep its session list and history consistent"
                .into(),
        );
    }
    if provider_id == "codebuddy" {
        return Err(
            "Manage this session in CodeBuddy: background jobs, teammates and file history refer to its transcript"
                .into(),
        );
    }
    if provider_id == "mcode" {
        return Err(
            "Delete this session in MCode so its runtime state and history are removed together"
                .into(),
        );
    }
    if provider_id == "qoder" {
        return Err(
            "Delete this session in Qoder CLI so its session state and history stay consistent"
                .into(),
        );
    }
    if provider_id == "zcode" {
        return Err(
            "Delete this session in ZCode so its history and usage records stay consistent".into(),
        );
    }
    if provider_id == "openclaw" && openclaw::is_sqlite_source(source_path) {
        return Err(
            "Delete this session in OpenClaw so its database and archives stay consistent".into(),
        );
    }
    // SQLite sessions bypass the file-based deletion path
    if provider_id == "opencode" && source_path.starts_with("sqlite:") {
        return opencode::delete_session_sqlite(session_id, source_path);
    }
    if provider_id == "hermes" && source_path.starts_with("sqlite:") {
        return hermes::delete_session_sqlite(session_id, source_path);
    }

    let roots = provider_roots(provider_id)?;
    delete_session_with_roots(provider_id, session_id, Path::new(source_path), &roots)
}

fn delete_session_with_roots(
    provider_id: &str,
    session_id: &str,
    source_path: &Path,
    roots: &[PathBuf],
) -> Result<bool, String> {
    let source_path = content::codex_source_or_sibling(provider_id, source_path);
    let (validated_root, validated_source) =
        content::resolve_under_roots(provider_id, &source_path, roots)?;
    match provider_id {
        "codex" => codex::delete_session(&validated_root, &validated_source, session_id),
        "claude" => claude::delete_session(&validated_root, &validated_source, session_id),
        "opencode" => opencode::delete_session(&validated_root, &validated_source, session_id),
        "openclaw" => openclaw::delete_session(&validated_root, &validated_source, session_id),
        "gemini" => gemini::delete_session(&validated_root, &validated_source, session_id),
        "grokbuild" => grokbuild::delete_session(&validated_root, &validated_source, session_id),
        "hermes" => hermes::delete_session(&validated_root, &validated_source, session_id),
        "pi" => pi::delete_session(&validated_root, &validated_source, session_id),
        "omp" => omp::delete_session(&validated_root, &validated_source, session_id),
        "stepcode" => stepcode::delete_session(&validated_root, &validated_source, session_id),
        "kimi" => kimi::delete_session(&validated_root, &validated_source, session_id),
        "agy" => agy::delete_session(&validated_root, &validated_source, session_id),
        _ => Err(format!("Unsupported provider: {provider_id}")),
    }
}

fn provider_roots(provider_id: &str) -> Result<Vec<PathBuf>, String> {
    let roots = match provider_id {
        "codex" => codex::session_roots(),
        "claude" => vec![crate::config::get_claude_config_dir().join("projects")],
        "opencode" => vec![opencode::get_opencode_data_dir()],
        "openclaw" => vec![crate::openclaw_config::get_openclaw_dir().join("agents")],
        "gemini" => vec![crate::gemini_config::get_gemini_dir().join("tmp")],
        "grokbuild" => grokbuild::session_roots(),
        "hermes" => vec![crate::hermes_config::get_hermes_dir().join("sessions")],
        "pi" => pi::session_roots(),
        "kimi" => kimi::session_roots(),
        "codebuddy" => codebuddy::session_roots(),
        "dsh" => dsh::session_roots(),
        "workbuddy" => workbuddy::session_roots(),
        "agy" => agy::session_roots(),
        "omp" => omp::session_roots(),
        "stepcode" => stepcode::session_roots(),
        "copilot" => copilot::session_roots(),
        "qoder" => qoder::session_roots(),
        _ => return Err(format!("Unsupported provider: {provider_id}")),
    };

    Ok(roots)
}

fn canonicalize_existing_path(path: &Path, label: &str) -> Result<PathBuf, String> {
    if !path.exists() {
        return Err(format!("{label} not found: {}", path.display()));
    }

    path.canonicalize()
        .map_err(|e| format!("Failed to resolve {label} {}: {e}", path.display()))
}

fn collect_delete_session_outcomes<F>(
    requests: &[DeleteSessionRequest],
    mut deleter: F,
) -> Vec<DeleteSessionOutcome>
where
    F: FnMut(&DeleteSessionRequest) -> Result<bool, String>,
{
    requests
        .iter()
        .map(|request| match deleter(request) {
            Ok(true) => DeleteSessionOutcome {
                provider_id: request.provider_id.clone(),
                session_id: request.session_id.clone(),
                source_path: request.source_path.clone(),
                success: true,
                error: None,
            },
            Ok(false) => DeleteSessionOutcome {
                provider_id: request.provider_id.clone(),
                session_id: request.session_id.clone(),
                source_path: request.source_path.clone(),
                success: false,
                error: Some("Session was not deleted".to_string()),
            },
            Err(error) => DeleteSessionOutcome {
                provider_id: request.provider_id.clone(),
                session_id: request.session_id.clone(),
                source_path: request.source_path.clone(),
                success: false,
                error: Some(error),
            },
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app_config::AppType;
    use tempfile::tempdir;

    #[test]
    fn disabled_apps_are_not_scanned_and_their_sessions_cannot_be_deleted() {
        // 每个扫描器的来源 ID 都得是应用 ID，否则按启用过滤会悄悄放过它
        for (provider, _) in scanners() {
            let app: AppType = provider.parse().expect(provider);
            assert_eq!(app.as_str(), provider);
        }

        let _scope = crate::scope::enable_only_for_test(&[AppType::Codex]);
        assert_eq!(scanned_providers().collect::<Vec<_>>(), ["codex"]);
        assert_eq!(visible_providers(None), ["codex"]);
        assert!(visible_providers(Some(&[])).is_empty());
        assert!(visible_providers(Some(&["claude".into()])).is_empty());
        assert_eq!(
            visible_providers(Some(&["claude".into(), "codex".into()])),
            ["codex"]
        );

        // 停用的应用在动任何文件之前就拒绝：这个路径并不存在，放行的话报的是别的错
        let error = delete_session("claude", "s1", "/nonexistent/session.jsonl").unwrap_err();
        assert!(error.contains("Claude Code"), "{error}");
        assert!(error.contains("not enabled"), "{error}");
    }

    #[test]
    fn nothing_is_scanned_or_deleted_while_the_sessions_feature_is_off() {
        let _features = crate::scope::disable_features_for_test(&[crate::scope::Feature::Sessions]);
        assert!(scanners()
            .into_iter()
            .all(|(provider, _)| !provider_enabled(provider)));
        let error = delete_session("claude", "s1", "/nonexistent/session.jsonl").unwrap_err();
        assert!(error.contains("Sessions is turned off"), "{error}");
    }

    #[test]
    fn index_reuses_a_fresh_scan_once_and_preserves_incomplete_providers() {
        let now = Instant::now();
        let slot = Mutex::new(Some((
            now,
            SessionScan {
                sessions: Vec::new(),
                // Claude failed; Codex really has no sessions. These flags must
                // survive reuse so only Codex's old index is eligible for pruning.
                complete_providers: HashSet::from(["codex".into()]),
                ..SessionScan::default()
            },
        )));
        let scan = take_recent_scan(&slot, now).unwrap();
        assert!(scan.sessions.is_empty());
        assert_eq!(scan.complete_providers, HashSet::from(["codex".into()]));
        assert!(take_recent_scan(&slot, now).is_none());

        *slot.lock().unwrap() = Some((now, scan.clone()));
        {
            let _apps = crate::scope::enable_only_for_test(&[AppType::Claude]);
            assert!(take_recent_scan(&slot, now).is_none());
        }
        *slot.lock().unwrap() = Some((now, scan));
        assert!(
            take_recent_scan(&slot, now + SCAN_REUSE_WINDOW + Duration::from_secs(1)).is_none()
        );
        assert!(slot.lock().unwrap().is_none());
    }

    #[test]
    #[serial_test::serial]
    fn late_scan_cannot_restore_a_deleted_session_or_overwrite_its_replacement() {
        if crate::config::sqlite_unsupported_in_temp_dir() {
            return;
        }
        let home = crate::test_support::TestHome::new();
        let _apps = crate::scope::enable_only_for_test(&[AppType::Claude]);
        let dir = home.path().join(".claude/projects/delayed");
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("delayed.jsonl");
        let write = |text: &str| {
            let record = serde_json::json!({"type":"user","uuid":"u1","sessionId":"delayed",
                "timestamp":"2026-06-15T04:00:00Z","message":{"role":"user","content":text}});
            std::fs::write(&file, format!("{record}\n")).unwrap();
        };
        let persisted = || {
            meta::read_sessions(&meta::MetaFilter::default())
                .unwrap()
                .sessions
        };

        write("old session");
        let old = scan_and_record();
        let row = &old.sessions[0];
        assert_eq!(persisted(), old.sessions);
        let path = row.source_path.as_deref().unwrap();
        // 另一个进程仍在写时不能先删文件，否则稍后提交的快照会重新带回它。
        let writer = index_lock::WriterLease::acquire(
            &index_lock::lock_path(&search::index_path()),
            Duration::ZERO,
        )
        .unwrap()
        .unwrap();
        let batch = OnceCell::new();
        let delete = || delete_one("claude", &row.session_id, path, &batch);
        assert_eq!(delete().unwrap_err(), search::IndexError::Busy.to_string());
        drop(writer);
        // 仍在同一批内，即使对方刚释放锁也不重试。下一次独立请求可以成功。
        assert_eq!(delete().unwrap_err(), search::IndexError::Busy.to_string());
        assert!(file.is_file());
        assert!(delete_session("claude", &row.session_id, path).unwrap());

        // 模拟扫描已返回、后台快照在删除之后才拿到写锁。正文同步也不能复用这份扫描。
        meta::record_app_snapshot(&old);
        assert!(persisted().is_empty());
        let now = Instant::now();
        assert!(take_recent_scan(&Mutex::new(Some((now, old.clone()))), now).is_none());

        write("replacement with a different title");
        let fresh = scan_and_record();
        assert_eq!(fresh.sessions.len(), 1);
        assert_ne!(old.sessions, fresh.sessions);
        meta::record_app_snapshot(&old);
        assert_eq!(persisted(), fresh.sessions);
    }

    #[test]
    fn list_sessions_returns_before_the_snapshot_is_written() {
        use std::sync::mpsc;

        let scanned = SessionScan {
            sessions: vec![SessionMeta {
                provider_id: "codex".into(),
                session_id: "listed".into(),
                title: None,
                summary: None,
                project_dir: None,
                created_at: None,
                last_active_at: Some(1),
                source_path: None,
                resume_command: None,
            }],
            complete_providers: HashSet::from(["codex".into()]),
            ..SessionScan::default()
        };
        // 写入者开始写后卡住，直到测试放行
        let (started_tx, started_rx) = mpsc::channel();
        let (finish_tx, finish_rx) = mpsc::channel::<()>();
        let finish_rx = Mutex::new(finish_rx);
        let written = Arc::new(Mutex::new(Vec::<Vec<String>>::new()));
        let writer = {
            let written = Arc::clone(&written);
            Arc::new(meta::SnapshotWriter::new(
                move |scan: &SessionScan| {
                    started_tx.send(()).unwrap();
                    finish_rx.lock_recover().recv().unwrap();
                    written
                        .lock_recover()
                        .push(scan.sessions.iter().map(|s| s.session_id.clone()).collect());
                    Ok(())
                },
                || true,
                || {},
            ))
        };
        let recent = Mutex::new(None);

        let sessions = scan_sessions_in(|| scanned.clone(), &recent, &writer);
        assert_eq!(sessions, scanned.sessions);
        // 列表已返回，而快照还卡在写入中
        started_rx
            .recv_timeout(Duration::from_secs(10))
            .expect("snapshot write started");
        assert!(written.lock_recover().is_empty());
        // 扫描结果照常登记给正文同步复用
        let reused = take_recent_scan(&recent, Instant::now()).expect("scan offered to index");
        assert_eq!(reused.sessions, scanned.sessions);
        assert_eq!(reused.complete_providers, scanned.complete_providers);

        finish_tx.send(()).unwrap();
        writer.wait_idle();
        assert_eq!(*written.lock_recover(), [vec!["listed".to_string()]]);
    }

    fn write_codex_session(path: &Path, session_id: &str) {
        std::fs::write(
            path,
            format!(
                "{{\"timestamp\":\"2026-03-06T21:50:12Z\",\"type\":\"session_meta\",\"payload\":{{\"id\":\"{session_id}\",\"cwd\":\"/tmp/project\"}}}}\n\
                 {{\"timestamp\":\"2026-03-06T21:50:13Z\",\"type\":\"response_item\",\"payload\":{{\"type\":\"message\",\"role\":\"user\",\"content\":\"hello\"}}}}\n",
            ),
        )
        .expect("write source");
    }

    #[test]
    fn accepts_source_path_under_any_allowed_provider_root() {
        let active_root = tempdir().expect("active root");
        let archived_root = tempdir().expect("archived root");
        let source = archived_root.path().join("session.jsonl");
        write_codex_session(&source, "archived-session");

        let deleted = delete_session_with_roots(
            "codex",
            "archived-session",
            &source,
            &[
                active_root.path().to_path_buf(),
                archived_root.path().to_path_buf(),
            ],
        )
        .expect("delete archived session");

        assert!(deleted);
        assert!(!source.exists());
    }

    #[test]
    fn rejects_source_path_outside_provider_root() {
        let root = tempdir().expect("tempdir");
        let outside = tempdir().expect("tempdir");
        let source = outside.path().join("session.jsonl");
        std::fs::write(&source, "{}").expect("write source");

        let err =
            delete_session_with_roots("codex", "session-1", &source, &[root.path().to_path_buf()])
                .expect_err("expected outside-root path to be rejected");

        assert!(err.contains("outside provider roots"));
    }

    /// 读取接受经目录链接接入的会话（spec「设计 10」规则 2），删除不放宽，仍只认规则 1。
    #[cfg(unix)]
    #[test]
    fn delete_refuses_sources_reached_through_a_symlink() {
        let root = tempdir().expect("root");
        let outside = tempdir().expect("outside");
        let target = outside.path().join("claude-ext");
        std::fs::create_dir_all(&target).expect("target");
        let real = target.join("c.jsonl");
        std::fs::write(&real, "{}\n").expect("write source");
        std::os::unix::fs::symlink(&target, root.path().join("-ext")).expect("symlink");
        let linked = root.path().join("-ext").join("c.jsonl");

        let err = delete_session_with_roots("claude", "c", &linked, &[root.path().to_path_buf()])
            .expect_err("expected linked source to be rejected");

        assert!(err.contains("outside provider roots"), "{err}");
        assert!(real.exists());
    }

    #[test]
    fn rejects_missing_source_path() {
        let root = tempdir().expect("tempdir");
        let missing = root.path().join("missing.jsonl");

        let err =
            delete_session_with_roots("codex", "session-1", &missing, &[root.path().to_path_buf()])
                .expect_err("expected missing source path to fail");

        assert!(err.contains("session source not found"));
    }

    #[test]
    fn batch_delete_collects_successes_and_failures_in_order() {
        let requests = vec![
            DeleteSessionRequest {
                provider_id: "codex".to_string(),
                session_id: "s1".to_string(),
                source_path: "/tmp/s1".to_string(),
            },
            DeleteSessionRequest {
                provider_id: "claude".to_string(),
                session_id: "s2".to_string(),
                source_path: "/tmp/s2".to_string(),
            },
            DeleteSessionRequest {
                provider_id: "gemini".to_string(),
                session_id: "s3".to_string(),
                source_path: "/tmp/s3".to_string(),
            },
        ];

        let outcomes = collect_delete_session_outcomes(&requests, |request| {
            match request.session_id.as_str() {
                "s1" => Ok(true),
                "s2" => Err("boom".to_string()),
                _ => Ok(false),
            }
        });

        assert_eq!(outcomes.len(), 3);
        assert!(outcomes[0].success);
        assert_eq!(outcomes[0].error, None);
        assert!(!outcomes[1].success);
        assert_eq!(outcomes[1].error.as_deref(), Some("boom"));
        assert!(!outcomes[2].success);
        assert_eq!(
            outcomes[2].error.as_deref(),
            Some("Session was not deleted")
        );
    }
}
