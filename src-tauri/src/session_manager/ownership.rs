//! 会话索引的写入归属（spec「设计 4」的「心跳」与「CLI 的写入判定」，决策 D11、D12、D26、D27）。
//!
//! - 心跳：只有 GUI 写。`index_state` 里的 `app_heartbeat_at`（毫秒），启动后立即写一次，之后
//!   每 10 秒刷新，30 秒没刷新视为过期，正常退出时删除。心跳用单独的连接、`busy_timeout` 0、
//!   不取租约，写不进去就跳过这一次；与「搜索消息正文」开关无关。
//! - 写入判定：给非 GUI 调用方（CLI）用。心跳新鲜就只读；否则取写入租约，取得后再看一次心跳，
//!   关掉「读心跳」与「取租约」之间 GUI 刚好启动的窗口。
//! - 让出检查：非 GUI 进程的同步在来源之间看到新鲜心跳就停下（见 `search::sync_round_in`）。
//! - GUI 独占写入，所以由它在后台定时同步（开关开启时每 10 分钟一次）。
//!
//! 进程是不是 GUI 由启动代码显式设置一次（[`start_app_owner`]），默认不是：测试和 CLI 不会误写心跳。
//!
//! 时钟：心跳存墙钟毫秒。新鲜的判定是「与现在相差不到 30 秒」，两个方向都算：时钟回拨后，
//! 旧心跳看起来在未来，超过 30 秒也按过期处理，免得 GUI 已经不在、CLI 却长时间只读；GUI 还在
//! 的话，它下一次心跳（10 秒内）就会写上新的时间，期间即使 CLI 开始写，也会在来源之间让出。

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, RwLock, RwLockReadGuard, TryLockError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use rusqlite::{params, Connection, OpenFlags, OptionalExtension};

use crate::sync_utils::MutexExt;

use super::index_lock;
use super::schema;
use super::search::{
    self, Access, IndexError, IndexStatus, ProcessLease, SessionIndex, INDEX_LIFETIME,
};

/// `index_state` 里 GUI 心跳的 key
pub(super) const HEARTBEAT_KEY: &str = "app_heartbeat_at";
/// GUI 刷新心跳的间隔
pub const HEARTBEAT_INTERVAL: Duration = Duration::from_secs(10);
/// 心跳超过这么久没刷新视为过期
pub const HEARTBEAT_TTL: Duration = Duration::from_secs(30);
/// GUI 后台增量同步的间隔（开关开启时）
pub const BACKGROUND_SYNC_INTERVAL: Duration = Duration::from_secs(10 * 60);
/// GUI 启动后首次后台同步的延迟（避开启动高峰，又不让 CLI 长时间面对旧索引）
pub const FIRST_BACKGROUND_SYNC_DELAY: Duration = Duration::from_secs(30);
/// 非 GUI 写者取写入租约的等待上限：另一个 CLI 持有超过这么久就按只读处理
#[cfg_attr(not(any(test, feature = "sessions-cli")), allow(dead_code))]
pub const WRITER_LEASE_WAIT: Duration = Duration::from_secs(5);
/// 正常退出时删除心跳最多花这么久。心跳连接本身不等锁，这里按短间隔重试
const REMOVE_BUDGET: Duration = Duration::from_secs(1);
const REMOVE_RETRY_INTERVAL: Duration = Duration::from_millis(20);

/// 本进程是不是 GUI；只由 [`start_app_owner`] 设置
static IS_APP: AtomicBool = AtomicBool::new(false);

/// 心跳是否已停（正常退出时删掉心跳后置为 true，之后不再写）。写心跳与删心跳都在这把锁里，
/// 删掉之后不会被一个正在进行的写入补回来
static HEARTBEAT_STOPPED: Mutex<bool> = Mutex::new(false);

/// 记录最近一次写入心跳的索引路径：运行时若切换了 `app_config_dir_override`，
/// 退出时也能把旧目录的心跳一并清掉，不留 30 秒残留
static LAST_HEARTBEAT_PATH: Mutex<Option<std::path::PathBuf>> = Mutex::new(None);

/// 格式版本更高的库只提示一次
static NEWER_LOGGED: AtomicBool = AtomicBool::new(false);

/// 本进程是 GUI（独占写入、写心跳）。启动代码调用一次。
pub fn mark_as_app() {
    IS_APP.store(true, Ordering::SeqCst);
}

pub fn is_app() -> bool {
    IS_APP.load(Ordering::SeqCst)
}

/// 墙钟毫秒
pub(super) fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| {
            i64::try_from(elapsed.as_millis()).unwrap_or(i64::MAX)
        })
}

/// 写于 `heartbeat_at` 的心跳在 `now` 时是否新鲜：两者相差不到 [`HEARTBEAT_TTL`]（两个方向）
pub(super) fn is_fresh(heartbeat_at: i64, now: i64) -> bool {
    (i128::from(now) - i128::from(heartbeat_at)).abs() < HEARTBEAT_TTL.as_millis() as i128
}

// ── 读心跳 ──────────────────────────────────────────────────────────────

/// 只读地读 GUI 的心跳。库不存在、没有 `index_state` 或没有这个 key 时返回 `None`；
/// 格式版本更高时不读，报 [`IndexError::Newer`]。不打开写连接。
pub(super) fn read_heartbeat(path: &Path) -> Result<Option<i64>, IndexError> {
    if !path.exists() {
        return Ok(None);
    }
    let conn = SessionIndex::open_reader(path)?.conn;
    search::refuse_newer(search::format_version(&conn)?)?;
    if !schema::table_exists(&conn, "index_state")? {
        return Ok(None);
    }
    Ok(conn
        .query_row(
            "SELECT value FROM index_state WHERE key = ?1",
            [HEARTBEAT_KEY],
            |row| row.get(0),
        )
        .optional()?)
}

/// 写入判定用：心跳是否新鲜。库已损坏读不出心跳时按「没有心跳」处理（GUI 同样写不进去），
/// 写入仍要先取租约，修复由取得写入权的进程按损坏处理的顺序做；其他读取失败原样上报。
#[cfg_attr(not(any(test, feature = "sessions-cli")), allow(dead_code))]
fn heartbeat_is_fresh_at(path: &Path, now: i64) -> Result<bool, IndexError> {
    match read_heartbeat(path) {
        Ok(heartbeat) => Ok(heartbeat.is_some_and(|at| is_fresh(at, now))),
        Err(error) if error.is_corruption() => {
            log::warn!("读取 CC Switch 心跳时发现会话索引已损坏，按 CC Switch 未运行处理: {error}");
            Ok(false)
        }
        Err(error) => Err(error),
    }
}

/// 让出检查（供同步循环在来源之间调用）：GUI 的心跳此刻是否新鲜。读不出来时按不新鲜处理，
/// 继续同步——写入仍受租约保护，GUI 取不到租约时会推迟重试。
pub(super) fn app_heartbeat_is_fresh(path: &Path) -> bool {
    match read_heartbeat(path) {
        Ok(heartbeat) => heartbeat.is_some_and(|at| is_fresh(at, now_ms())),
        Err(error) => {
            log::debug!("同步途中读取 CC Switch 心跳失败，继续同步: {error}");
            false
        }
    }
}

// ── 写入判定 ────────────────────────────────────────────────────────────

/// 判定为只读的原因
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(not(any(test, feature = "sessions-cli")), allow(dead_code))]
pub enum ReadOnlyReason {
    /// GUI 在运行（心跳新鲜），由它负责写入
    AppRunning,
    /// 另一个进程持有写入租约，等满上限仍没释放
    Busy,
}

/// 已取得的写入权：持有写入租约，drop 即释放。写入时用 [`WriteGrant::access`]。
pub struct WriteGrant {
    _lease: ProcessLease,
}

impl WriteGrant {
    /// 持有这份写入权时的 [`Access`]。租约在本进程里共享，打开索引、迁移时直接共用，不等待
    pub fn access(&self) -> Access {
        Access::Writer {
            lease_wait: Duration::ZERO,
        }
    }
}

/// 非 GUI 调用方的写入判定结果
#[cfg_attr(not(any(test, feature = "sessions-cli")), allow(dead_code))]
pub enum WriteDecision {
    /// 不打开写连接，不做建表、迁移、同步、检查点
    ReadOnly(ReadOnlyReason),
    /// 已取得写入权（持有租约）
    Writer(WriteGrant),
}

// CLI 按判定结果分支处理，只有测试直接取它的 Access
#[cfg_attr(not(test), allow(dead_code))]
impl WriteDecision {
    /// 按判定结果写入时用的 [`Access`]
    pub fn access(&self) -> Access {
        match self {
            Self::ReadOnly(_) => Access::ReadOnly,
            Self::Writer(grant) => grant.access(),
        }
    }
}

/// 非 GUI 调用方需要写索引前调用（spec「CLI 的写入判定」流程图）：心跳新鲜就只读；否则在
/// [`WRITER_LEASE_WAIT`] 内取写入租约，取不到按只读（[`ReadOnlyReason::Busy`]）；取得后再读
/// 一次心跳，这时新鲜就释放租约、只读。格式版本更高时报 [`IndexError::Newer`]。
#[cfg_attr(not(any(test, feature = "sessions-cli")), allow(dead_code))]
pub fn decide_write() -> Result<WriteDecision, IndexError> {
    decide_write_within(WRITER_LEASE_WAIT)
}

/// 同 [`decide_write`]，但取租约最多等 `max_wait`；大于 [`WRITER_LEASE_WAIT`] 时按 5 秒。
#[cfg_attr(not(any(test, feature = "sessions-cli")), allow(dead_code))]
pub fn decide_write_within(max_wait: Duration) -> Result<WriteDecision, IndexError> {
    decide_write_at(
        &search::index_path(),
        max_wait.min(WRITER_LEASE_WAIT),
        now_ms,
        || {},
    )
}

/// [`decide_write`] 的实现，路径、等待上限、时钟可替换；`after_lease` 在取得租约之后、复查
/// 心跳之前调用（测试用）。
#[cfg_attr(not(any(test, feature = "sessions-cli")), allow(dead_code))]
fn decide_write_at(
    path: &Path,
    lease_wait: Duration,
    now: impl Fn() -> i64,
    after_lease: impl FnOnce(),
) -> Result<WriteDecision, IndexError> {
    if heartbeat_is_fresh_at(path, now())? {
        return Ok(WriteDecision::ReadOnly(ReadOnlyReason::AppRunning));
    }
    let lease = match search::lease_for(path, Access::Writer { lease_wait }) {
        Ok(lease) => lease,
        Err(IndexError::Busy) => return Ok(WriteDecision::ReadOnly(ReadOnlyReason::Busy)),
        Err(error) => return Err(error),
    };
    after_lease();
    if heartbeat_is_fresh_at(path, now())? {
        drop(lease);
        return Ok(WriteDecision::ReadOnly(ReadOnlyReason::AppRunning));
    }
    Ok(WriteDecision::Writer(WriteGrant { _lease: lease }))
}

// ── 写心跳（只有 GUI）─────────────────────────────────────────────────────

/// 一次写心跳的结果
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Beat {
    Written,
    /// 被别的连接占着、心跳已停或其他失败：跳过这一次
    Skipped,
    /// 库文件、当前格式或 `index_state` 还不存在：要先经写入路径建库
    NeedsInit,
    /// 格式版本更高：不改动这个库
    Newer,
}

/// 不等待地共享持有索引的生命周期锁；初始化、修复或删除索引文件的一方正独占它时返回 `None`。
/// 心跳连接打开期间都要持有它：Windows 上还开着的句柄会让删除损坏的库文件失败。
fn try_share_lifetime(lifetime: &RwLock<()>) -> Option<RwLockReadGuard<'_, ()>> {
    match lifetime.try_read() {
        Ok(guard) => Some(guard),
        Err(TryLockError::Poisoned(error)) => Some(error.into_inner()),
        Err(TryLockError::WouldBlock) => None,
    }
}

/// [`write_heartbeat_in`]，期间共享持有生命周期锁；索引文件正被独占就跳过这一次
fn write_heartbeat_shared(
    lifetime: &RwLock<()>,
    stopped: &Mutex<bool>,
    path: &Path,
    now: i64,
) -> Beat {
    let Some(_lifetime) = try_share_lifetime(lifetime) else {
        return Beat::Skipped;
    };
    write_heartbeat_in(stopped, path, now)
}

/// 用单独的连接写一次心跳：不建文件、`busy_timeout` 0、不取租约，被占用就跳过，从不等待。
/// `stopped` 为 true（已正常退出）时不写。
fn write_heartbeat_in(stopped: &Mutex<bool>, path: &Path, now: i64) -> Beat {
    let stopped = stopped.lock_recover();
    if *stopped {
        return Beat::Skipped;
    }
    let conn = match open_heartbeat_connection(path) {
        Ok(Some(conn)) => conn,
        Ok(None) => return Beat::NeedsInit,
        Err(error) => {
            log::debug!("打开会话索引写心跳失败，跳过: {error}");
            return Beat::Skipped;
        }
    };
    match search::format_version(&conn) {
        Ok(found) if found > search::INDEX_VERSION => return Beat::Newer,
        Ok(found) if found < search::INDEX_VERSION => return Beat::NeedsInit,
        Ok(_) => {}
        Err(error) => {
            log::debug!("读取会话索引格式版本失败，跳过心跳: {error}");
            return Beat::Skipped;
        }
    }
    match schema::table_exists(&conn, "index_state") {
        Ok(true) => {}
        Ok(false) => return Beat::NeedsInit,
        Err(error) => {
            log::debug!("检查会话索引结构失败，跳过心跳: {error}");
            return Beat::Skipped;
        }
    }
    let written = search::write_transaction(&conn, |conn| {
        conn.execute(
            "INSERT INTO index_state (key, value) VALUES (?1, ?2)
             ON CONFLICT (key) DO UPDATE SET value = excluded.value",
            params![HEARTBEAT_KEY, now],
        )
        .map(|_| ())
    });
    match written {
        Ok(()) => Beat::Written,
        Err(error) if index_lock::is_busy(&error) => Beat::Skipped,
        Err(error) => {
            log::warn!("写入 CC Switch 心跳失败，跳过: {error}");
            Beat::Skipped
        }
    }
}

/// 心跳与删心跳用的连接：库文件不存在时返回 `None`（不创建），`busy_timeout` 为 0。
fn open_heartbeat_connection(path: &Path) -> rusqlite::Result<Option<Connection>> {
    if !path.exists() {
        return Ok(None);
    }
    let conn = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    conn.busy_timeout(Duration::ZERO)?;
    Ok(Some(conn))
}

/// 正常退出时删除心跳，让 CLI 不用等它过期；之后不再写。被占用时在 [`REMOVE_BUDGET`] 内按短
/// 间隔重试（连接本身仍不等锁；索引文件正被独占也算被占用）。返回是否确认已删除（本来就没有也算）。
fn remove_heartbeat_in(lifetime: &RwLock<()>, stopped: &Mutex<bool>, path: &Path) -> bool {
    let mut stopped = stopped.lock_recover();
    *stopped = true;
    let deadline = Instant::now() + REMOVE_BUDGET;
    loop {
        let Some(shared) = try_share_lifetime(lifetime) else {
            if Instant::now() < deadline {
                std::thread::sleep(REMOVE_RETRY_INTERVAL);
                continue;
            }
            log::warn!("退出时会话索引正被占用，没有删除 CC Switch 心跳，它将在 30 秒后过期");
            return false;
        };
        let removed = open_heartbeat_connection(path).and_then(|conn| {
            let Some(conn) = conn else { return Ok(()) };
            // 格式版本更高的库不改动；我们也没往里写过心跳
            if search::format_version(&conn)? > search::INDEX_VERSION
                || !schema::table_exists(&conn, "index_state")?
            {
                return Ok(());
            }
            search::write_transaction(&conn, |conn| {
                conn.execute("DELETE FROM index_state WHERE key = ?1", [HEARTBEAT_KEY])
                    .map(|_| ())
            })
        });
        drop(shared);
        match removed {
            Ok(()) => return true,
            Err(error) if index_lock::is_busy(&error) && Instant::now() < deadline => {
                std::thread::sleep(REMOVE_RETRY_INTERVAL);
            }
            Err(error) => {
                log::warn!("退出时删除 CC Switch 心跳失败，它将在 30 秒后过期: {error}");
                return false;
            }
        }
    }
}

// ── GUI 的后台任务 ───────────────────────────────────────────────────────

/// GUI 启动时调用一次：标记本进程是 GUI，起一个后端线程负责心跳与后台同步（不依赖前端窗口，
/// 轻量模式下照常运行）。立即写第一次心跳；库或 `index_state` 还不存在时先经写入路径建库
/// （必要时持租约）。第一次心跳之后在另一个线程里做启动自愈：开关关闭而正文非空就清空一次。
/// 之后每 10 秒刷新心跳；开关开启时启动约 30 秒后先做一次后台增量同步，之后每 10 分钟一次（已有同步在跑就跳过），
/// 上一轮因取不到租约而推迟的同步在下一次心跳时重试。`on_status` 收到后台同步的进度。
pub fn start_app_owner<F>(on_status: F)
where
    F: Fn(IndexStatus) + Send + Sync + 'static,
{
    mark_as_app();
    let on_status: Arc<dyn Fn(IndexStatus) + Send + Sync> = Arc::new(on_status);
    let spawned = std::thread::Builder::new()
        .name("session-index-owner".into())
        .spawn(move || app_owner_loop(on_status));
    if let Err(error) = spawned {
        log::warn!("启动会话索引心跳线程失败: {error}");
    }
}

/// 此刻是否该启动后台同步：从未同步过时，启动满 [`FIRST_BACKGROUND_SYNC_DELAY`] 即到期；
/// 之后距上次满 [`BACKGROUND_SYNC_INTERVAL`] 到期。时间由调用方给，便于测试。
fn background_sync_due(started: Instant, last_sync: Option<Instant>, now: Instant) -> bool {
    match last_sync {
        None => now.saturating_duration_since(started) >= FIRST_BACKGROUND_SYNC_DELAY,
        Some(last) => now.saturating_duration_since(last) >= BACKGROUND_SYNC_INTERVAL,
    }
}

fn app_owner_loop(on_status: Arc<dyn Fn(IndexStatus) + Send + Sync>) {
    app_beat();
    let spawned = std::thread::Builder::new()
        .name("session-index-startup-clear".into())
        .spawn(|| match search::clear_leftover_content() {
            Ok(true) => log::info!("「搜索消息正文」已关闭而索引里还有正文，已清空"),
            Ok(false) => {}
            Err(error) => log::warn!("启动时检查残留的会话正文失败: {error}"),
        });
    if let Err(error) = spawned {
        log::warn!("启动残留正文检查线程失败: {error}");
    }

    let started = Instant::now();
    let mut last_sync: Option<Instant> = None;
    loop {
        std::thread::sleep(HEARTBEAT_INTERVAL);
        if *HEARTBEAT_STOPPED.lock_recover() {
            return;
        }
        // 格式版本更高的库不读不写，同步只会白扫一遍磁盘
        if app_beat() == Beat::Newer {
            continue;
        }
        // 会话功能关着、或一个应用都没启用（含全新安装等用户选应用）时没有要同步的；
        // 不记 `last_sync`，打开后下一次心跳就补上
        if crate::scope::Feature::Sessions.apps().next().is_none() {
            continue;
        }
        let now = Instant::now();
        let due = background_sync_due(started, last_sync, now);
        let on_status = Arc::clone(&on_status);
        if search::start_background_sync(due, move |status| on_status(status)) && due {
            last_sync = Some(now);
        }
    }
}

/// GUI 写一次心跳；库还没建好时先建库再写。返回最后一次写的结果
fn app_beat() -> Beat {
    let path = search::index_path();
    let write = || write_heartbeat_shared(&INDEX_LIFETIME, &HEARTBEAT_STOPPED, &path, now_ms());
    let mut beat = write();
    if beat == Beat::NeedsInit {
        if let Err(error) = search::prepare_index() {
            log::warn!("建立会话索引以写入 CC Switch 心跳失败: {error}");
            return beat;
        }
        beat = write();
    }
    if beat == Beat::Written {
        *LAST_HEARTBEAT_PATH.lock_recover() = Some(path);
    }
    if beat == Beat::Newer && !NEWER_LOGGED.swap(true, Ordering::SeqCst) {
        log::warn!("会话索引由更新版本的 CC Switch 创建，本版本不写心跳，也不在后台同步");
    }
    beat
}

/// 正常退出时调用：先通知后台同步尽快让出写锁，再删除心跳并停止刷新。
pub fn stop_app_heartbeat() {
    if !is_app() {
        return;
    }
    search::request_shutdown();
    let current = search::index_path();
    let previous = LAST_HEARTBEAT_PATH.lock_recover().take();
    if remove_heartbeat_in(&INDEX_LIFETIME, &HEARTBEAT_STOPPED, &current) {
        log::info!("已删除 CC Switch 心跳");
    }
    if let Some(prev) = previous.filter(|prev| prev != &current) {
        let _ = remove_heartbeat_in(&INDEX_LIFETIME, &HEARTBEAT_STOPPED, &prev);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session_manager::index_lock::WriterLease;
    use crate::session_manager::search::{MessageRow, StoredFingerprint};

    const SECOND: i64 = 1_000;

    fn index_in(dir: &tempfile::TempDir) -> std::path::PathBuf {
        dir.path().join("session-index.db")
    }

    /// 一份带正文与元数据的当前格式索引，写完后关闭
    fn populated_index(path: &Path) {
        let mut index = SessionIndex::open(path).unwrap();
        index
            .replace_source(
                "codex",
                "/a.jsonl",
                StoredFingerprint {
                    modified_ns: Some(1),
                    len: 1,
                },
                &[MessageRow {
                    index: 0,
                    role: "user",
                    text: "persisted needle".into(),
                }],
            )
            .unwrap();
        index
            .conn
            .execute(
                "INSERT INTO session_meta (provider_id, session_id, source_path, title)
                 VALUES ('codex', 'a', '/a.jsonl', 'First')",
                [],
            )
            .unwrap();
    }

    fn set_heartbeat(path: &Path, at: i64) {
        let stopped = Mutex::new(false);
        assert_eq!(write_heartbeat_in(&stopped, path, at), Beat::Written);
    }

    /// 库的可见状态：格式版本、表结构、各表行数、元数据、心跳
    fn snapshot(path: &Path) -> (i64, Vec<String>, [i64; 3], Option<i64>) {
        let conn = SessionIndex::open_reader(path).unwrap().conn;
        let version = search::format_version(&conn).unwrap();
        let mut stmt = conn
            .prepare("SELECT ifnull(sql, name) FROM sqlite_master ORDER BY name")
            .unwrap();
        let schema = stmt
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<rusqlite::Result<Vec<String>>>()
            .unwrap();
        let counts = [
            "SELECT count(*) FROM indexed_sources",
            "SELECT count(*) FROM message_body",
            "SELECT count(*) FROM session_meta",
        ]
        .map(|sql| conn.query_row(sql, [], |row| row.get(0)).unwrap());
        drop(stmt);
        (version, schema, counts, read_heartbeat(path).unwrap())
    }

    fn lease_is_free(path: &Path) -> bool {
        WriterLease::acquire(&index_lock::lock_path(path), Duration::ZERO)
            .unwrap()
            .is_some()
    }

    #[test]
    fn first_background_sync_runs_about_thirty_seconds_after_start() {
        let started = Instant::now();
        let at = |secs| started + Duration::from_secs(secs);
        assert!(!background_sync_due(started, None, at(0)));
        assert!(!background_sync_due(started, None, at(20)));
        assert!(background_sync_due(started, None, at(30)));
        assert!(background_sync_due(started, None, at(40)));
    }

    #[test]
    fn later_background_syncs_keep_the_ten_minute_interval() {
        let started = Instant::now();
        let first = started + Duration::from_secs(30);
        let at = |secs| first + Duration::from_secs(secs);
        assert!(!background_sync_due(started, Some(first), at(10)));
        assert!(!background_sync_due(started, Some(first), at(599)));
        assert!(background_sync_due(started, Some(first), at(600)));
    }

    #[test]
    fn write_decision_gives_up_within_the_given_wait() {
        if crate::config::sqlite_unsupported_in_temp_dir() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let path = index_in(&dir);
        populated_index(&path);
        let _held = WriterLease::acquire(&index_lock::lock_path(&path), Duration::ZERO)
            .unwrap()
            .unwrap();
        let started = Instant::now();
        let decision = decide_write_at(&path, Duration::ZERO, now_ms, || {}).unwrap();
        assert!(matches!(
            decision,
            WriteDecision::ReadOnly(ReadOnlyReason::Busy)
        ));
        assert!(
            started.elapsed() < Duration::from_millis(500),
            "waited {:?}",
            started.elapsed()
        );
    }

    #[test]
    fn write_decision_wait_is_capped_at_five_seconds() {
        assert_eq!(
            Duration::from_secs(60).min(WRITER_LEASE_WAIT),
            Duration::from_secs(5)
        );
        assert_eq!(
            Duration::from_secs(1).min(WRITER_LEASE_WAIT),
            Duration::from_secs(1)
        );
        assert_eq!(WRITER_LEASE_WAIT, Duration::from_secs(5));
    }

    #[test]
    fn heartbeat_freshness_is_symmetric_around_now() {
        let now = 1_000_000 * SECOND;
        assert!(is_fresh(now, now));
        assert!(is_fresh(now - 29 * SECOND, now));
        assert!(!is_fresh(now - 30 * SECOND, now));
        // 时钟回拨：看起来在未来的心跳，超过过期时间同样不算新鲜
        assert!(is_fresh(now + 29 * SECOND, now));
        assert!(!is_fresh(now + 31 * SECOND, now));
        assert!(!is_fresh(i64::MIN, i64::MAX));
    }

    #[test]
    fn fresh_heartbeat_keeps_other_processes_read_only() {
        if crate::config::sqlite_unsupported_in_temp_dir() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let path = index_in(&dir);
        populated_index(&path);
        let now = now_ms();
        set_heartbeat(&path, now - 5 * SECOND);
        let before = snapshot(&path);
        let bytes = fs_bytes(&path);

        let decision = decide_write_at(
            &path,
            Duration::ZERO,
            || now,
            || panic!("a fresh heartbeat must not lead to taking the lease"),
        )
        .unwrap();
        assert!(matches!(
            decision,
            WriteDecision::ReadOnly(ReadOnlyReason::AppRunning)
        ));
        assert_eq!(decision.access(), Access::ReadOnly);
        drop(decision);

        // 没有打开写连接：版本、表结构、数据、文件内容都不变，租约也没被占着
        assert_eq!(snapshot(&path), before);
        assert_eq!(fs_bytes(&path), bytes);
        assert!(lease_is_free(&path));
    }

    fn fs_bytes(path: &Path) -> Vec<u8> {
        std::fs::read(path).unwrap()
    }

    #[test]
    fn expired_heartbeat_allows_a_leased_writer() {
        if crate::config::sqlite_unsupported_in_temp_dir() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let path = index_in(&dir);

        // 还没有库：没有心跳，取得写入权，且判定本身不创建库文件
        let decision = decide_write_at(&path, Duration::ZERO, now_ms, || {}).unwrap();
        assert!(matches!(decision, WriteDecision::Writer(_)));
        assert!(!lease_is_free(&path), "the writer holds the lease");
        drop(decision);
        assert!(lease_is_free(&path));
        assert!(!path.exists());

        // 心跳已过期（含时钟回拨后看起来在未来很远的心跳）：取得写入权并能写
        populated_index(&path);
        let now = now_ms();
        for stale in [now - 31 * SECOND, now + 120 * SECOND] {
            set_heartbeat(&path, stale);
            let decision = decide_write_at(&path, Duration::ZERO, || now, || {}).unwrap();
            let WriteDecision::Writer(grant) = &decision else {
                panic!("an expired heartbeat must allow a writer");
            };
            assert!(!lease_is_free(&path));
            let slot = Mutex::new(None);
            search::with_open_index(
                &slot,
                &path,
                grant.access(),
                || Ok(()),
                |index| {
                    index.conn.execute(
                        "UPDATE session_meta SET title = 'Written' WHERE session_id = 'a'",
                        [],
                    )
                },
            )
            .unwrap();
            drop(slot);
            drop(decision);
            assert!(
                lease_is_free(&path),
                "dropping the grant releases the lease"
            );
        }

        // 另一个写者持有租约且等满上限仍不释放：按只读处理，不报错
        let held = WriterLease::acquire(&index_lock::lock_path(&path), Duration::ZERO)
            .unwrap()
            .unwrap();
        let started = Instant::now();
        let decision = decide_write_at(&path, Duration::from_millis(200), || now, || {}).unwrap();
        assert!(started.elapsed() >= Duration::from_millis(200));
        assert!(matches!(
            decision,
            WriteDecision::ReadOnly(ReadOnlyReason::Busy)
        ));
        drop(held);
    }

    #[test]
    fn heartbeat_is_rechecked_after_the_lease_is_acquired() {
        if crate::config::sqlite_unsupported_in_temp_dir() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let path = index_in(&dir);
        populated_index(&path);

        // 读心跳时 GUI 还没启动；取得租约之后、复查之前它写了第一次心跳
        let mut lease_held_during_recheck = false;
        let decision = decide_write_at(&path, Duration::ZERO, now_ms, || {
            lease_held_during_recheck = !lease_is_free(&path);
            set_heartbeat(&path, now_ms());
        })
        .unwrap();
        assert!(lease_held_during_recheck);
        assert!(matches!(
            decision,
            WriteDecision::ReadOnly(ReadOnlyReason::AppRunning)
        ));
        assert!(lease_is_free(&path), "the lease is released when yielding");
    }

    #[test]
    fn heartbeat_write_never_blocks() {
        if crate::config::sqlite_unsupported_in_temp_dir() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let path = index_in(&dir);
        populated_index(&path);
        set_heartbeat(&path, 1_000);

        // 另一个连接持有写事务：心跳立即跳过，不等待
        let other = Connection::open(&path).unwrap();
        other.execute_batch("BEGIN IMMEDIATE").unwrap();
        let stopped = Mutex::new(false);
        let started = Instant::now();
        assert_eq!(write_heartbeat_in(&stopped, &path, 2_000), Beat::Skipped);
        assert!(
            started.elapsed() < Duration::from_millis(200),
            "heartbeat waited {:?}",
            started.elapsed()
        );
        other.execute_batch("ROLLBACK").unwrap();
        drop(other);
        assert_eq!(read_heartbeat(&path).unwrap(), Some(1_000));

        // 写事务结束后照常写入
        assert_eq!(write_heartbeat_in(&stopped, &path, 3_000), Beat::Written);
        assert_eq!(read_heartbeat(&path).unwrap(), Some(3_000));
    }

    #[test]
    fn heartbeat_keeps_out_while_the_index_files_are_held_exclusively() {
        if crate::config::sqlite_unsupported_in_temp_dir() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let path = index_in(&dir);
        populated_index(&path);
        let stopped = Mutex::new(false);
        let lifetime = RwLock::new(());

        let exclusive = lifetime.write().unwrap();
        assert_eq!(
            write_heartbeat_shared(&lifetime, &stopped, &path, 1),
            Beat::Skipped
        );
        assert_eq!(read_heartbeat(&path).unwrap(), None);
        drop(exclusive);
        assert_eq!(
            write_heartbeat_shared(&lifetime, &stopped, &path, 2),
            Beat::Written
        );

        // 退出时一直被独占：到时放弃，心跳留着等它过期
        let exclusive = lifetime.write().unwrap();
        assert!(!remove_heartbeat_in(&lifetime, &stopped, &path));
        assert_eq!(read_heartbeat(&path).unwrap(), Some(2));
        drop(exclusive);
        assert!(remove_heartbeat_in(&lifetime, &stopped, &path));
        assert_eq!(read_heartbeat(&path).unwrap(), None);
    }

    #[test]
    fn heartbeat_needs_an_initialized_index_and_skips_newer_formats() {
        if crate::config::sqlite_unsupported_in_temp_dir() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let path = index_in(&dir);
        let stopped = Mutex::new(false);

        // 没有库：不创建文件，交给写入路径建库
        assert_eq!(write_heartbeat_in(&stopped, &path, 1), Beat::NeedsInit);
        assert!(!path.exists());
        // 空库（格式版本 0）同样要先建库
        Connection::open(&path).unwrap();
        assert_eq!(write_heartbeat_in(&stopped, &path, 1), Beat::NeedsInit);

        // 建好之后能写
        drop(SessionIndex::open(&path).unwrap());
        assert_eq!(write_heartbeat_in(&stopped, &path, 2), Beat::Written);

        // 格式版本更高：不改动库
        Connection::open(&path)
            .unwrap()
            .pragma_update(None, "user_version", search::INDEX_VERSION + 1)
            .unwrap();
        assert_eq!(write_heartbeat_in(&stopped, &path, 3), Beat::Newer);
        let conn = Connection::open(&path).unwrap();
        let value: i64 = conn
            .query_row(
                "SELECT value FROM index_state WHERE key = ?1",
                [HEARTBEAT_KEY],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(value, 2);
        assert!(matches!(
            read_heartbeat(&path),
            Err(IndexError::Newer { .. })
        ));
    }

    #[test]
    fn heartbeat_is_removed_on_clean_shutdown() {
        if crate::config::sqlite_unsupported_in_temp_dir() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let path = index_in(&dir);
        populated_index(&path);
        let stopped = Mutex::new(false);
        let now = now_ms();
        assert_eq!(write_heartbeat_in(&stopped, &path, now), Beat::Written);
        assert_eq!(read_heartbeat(&path).unwrap(), Some(now));

        assert!(remove_heartbeat_in(&RwLock::new(()), &stopped, &path));
        assert_eq!(read_heartbeat(&path).unwrap(), None);
        // 其余内容不动
        let (_, _, counts, _) = snapshot(&path);
        assert_eq!(counts, [1, 1, 1]);
        // 退出之后不再写心跳
        assert_eq!(write_heartbeat_in(&stopped, &path, now), Beat::Skipped);
        assert_eq!(read_heartbeat(&path).unwrap(), None);
        // CLI 不必等心跳过期就能取得写入权
        let decision = decide_write_at(&path, Duration::ZERO, || now, || {}).unwrap();
        assert!(matches!(decision, WriteDecision::Writer(_)));
        drop(decision);

        // 没有库时删除也算成功，且不创建文件
        let empty = tempfile::tempdir().unwrap();
        assert!(remove_heartbeat_in(
            &RwLock::new(()),
            &Mutex::new(false),
            &index_in(&empty)
        ));
        assert!(!index_in(&empty).exists());
    }
}
