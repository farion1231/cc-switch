//! 会话列表元数据的持久化（spec「设计 3」，决策 D7–D9）。
//!
//! 每次完整扫描结束后，把扫描到的 [`SessionMeta`] 写进索引库的 `session_meta` 表（快照），
//! 供 GUI 冷启动先显示上次的列表、CLI 直接读取。这张表只是缓存，不是真源：
//!
//! - 不受「搜索消息正文」开关约束：开关关闭时照常建库、写入、读取；清空正文不动它
//! - 写快照是一个幂等的整事务，BUSY 时整体重试；GUI 写快照不取写入租约
//! - GUI 的列表读取不等快照：交给后台线程写，只保留最新一份（[`SnapshotWriter`]）；
//!   正文开关关闭时写完就释放写连接
//! - 只对扫描完整的来源删除本轮没扫到的行，扫描不完整的来源保留旧行
//! - 更新已有行时只更新本程序认识的列（冲突时更新），不认识的列保持原值
//! - 格式版本更高的库不读不写，返回 [`IndexError::Newer`]，由调用方回退到真实扫描

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::Path;
use std::sync::{Arc, Condvar, LazyLock, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::types::Value;
use rusqlite::{params, params_from_iter, Connection, OptionalExtension};

use super::cache::Fingerprint;
use super::schema::{self, KnownTable, SCHEMA};
use super::search::{
    self, Access, IndexError, SessionIndex, StoredFingerprint, APP_ACCESS, INDEX, INDEX_LIFETIME,
};
use super::{SessionMeta, SessionScan};
use crate::sync_utils::MutexExt;

/// `index_state` 里「最近一次元数据快照写入时间」（毫秒）
pub(super) const META_SCANNED_AT: &str = "meta_scanned_at";

/// 取会话活跃时间的表达式：`last_active_at`，取不到用 `created_at`。时间过滤与排序都用它；
/// 正文搜索的时间过滤与最近活跃排序也用它
pub(super) const ACTIVE_AT: &str = "COALESCE(last_active_at, created_at)";

/// 读取持久化列表的条件。全部为空时返回全部会话。
#[derive(Debug, Clone, Default)]
pub struct MetaFilter {
    /// 只要这些来源；`None` 为不按来源过滤，空列表匹配不到任何会话
    pub providers: Option<Vec<String>>,
    /// 只匹配这个 `session_id`（精确相等）
    pub session_id: Option<String>,
    /// 只匹配这个 `source_path`（精确相等）
    pub source_path: Option<String>,
    /// `project_dir` 等于该目录或在其下（见 [`project_dir_matches`]）
    pub project_dir: Option<String>,
    /// 活跃时间（毫秒，`last_active_at`，取不到用 `created_at`）不早于它；两者都没有的会话不匹配
    pub since: Option<i64>,
    /// 活跃时间不晚于它；两者都没有的会话不匹配
    pub until: Option<i64>,
    /// 最多返回几条；`None` 为不限
    pub limit: Option<usize>,
    /// 过滤、排序之后先跳过前几条，再套 `limit`；默认 0
    pub offset: usize,
}

/// 读到的持久化列表
#[derive(Debug, Clone, Default)]
#[cfg_attr(not(any(test, feature = "sessions-cli")), allow(dead_code))]
pub struct MetaList {
    /// 按活跃时间降序（`last_active_at`，取不到用 `created_at`，都没有的排最后），截断到 `limit`
    pub sessions: Vec<SessionMeta>,
    /// 符合条件的会话数（跳过与截断前）
    pub total: usize,
    /// 本页从第几条开始（即读取时的 `offset`）
    pub offset: usize,
    /// 最近一次写入快照的时间（毫秒）；`None` 表示元数据从未写入过
    pub scanned_at: Option<i64>,
}

#[cfg_attr(not(any(test, feature = "sessions-cli")), allow(dead_code))]
impl MetaList {
    /// 这一页之后还有记录
    pub fn truncated(&self) -> bool {
        self.total > self.next_offset()
    }

    /// 下一页的起点：偏移加本页条数
    pub fn next_offset(&self) -> usize {
        self.offset.saturating_add(self.sessions.len())
    }
}

/// 项目目录条件里用来比较的值：去掉结尾的路径分隔符，`/a/b/` 与 `/a/b` 等价。
/// 与 [`project_dir_matches`] 配对使用。
pub(super) fn project_dir_base(dir: &str) -> String {
    dir.trim_end_matches(['/', '\\']).to_string()
}

/// 「`column` 等于该目录或在其下」的 SQL 条件；`base` 是绑定了 [`project_dir_base`] 结果的
/// 参数占位符（如 `?3`，会被引用多次，不要用匿名的 `?`）。`/a/b` 匹配 `/a/b`、`/a/b/`、
/// `/a/b/c`，不匹配 `/a/bc`；`/` 与 `\` 都算分隔符；`column` 为 NULL 时不匹配。
/// 元数据读取与正文搜索的项目过滤共用这一条规则。
pub(super) fn project_dir_matches(column: &str, base: &str) -> String {
    format!(
        "(rtrim({column}, '/\\') = {base} \
         OR substr({column}, 1, length({base}) + 1) IN ({base} || '/', {base} || '\\'))"
    )
}

pub(super) fn meta_table() -> &'static KnownTable {
    SCHEMA
        .iter()
        .find(|table| table.name == "session_meta")
        .expect("session_meta is a known table")
}

/// 读持久化的会话列表（只读连接，不看开关，不创建库文件）。库文件不存在、或还没有
/// `session_meta` 表时返回空列表；格式版本更高时返回 [`IndexError::Newer`]。
pub fn read_sessions(filter: &MetaFilter) -> Result<MetaList, IndexError> {
    read_sessions_at(&search::index_path(), filter)
}

/// [`read_sessions`] 的实现，路径可替换。计数、列表与快照时间在同一个读事务里取。
pub(super) fn read_sessions_at(path: &Path, filter: &MetaFilter) -> Result<MetaList, IndexError> {
    let _lifetime = INDEX_LIFETIME
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if !path.exists() {
        return Ok(MetaList::default());
    }
    let conn = SessionIndex::open_reader(path)?.conn;
    search::refuse_newer(search::format_version(&conn)?)?;
    let tx = conn.unchecked_transaction()?;
    let scanned_at = if schema::table_exists(&tx, "index_state")? {
        tx.query_row(
            "SELECT value FROM index_state WHERE key = ?1",
            [META_SCANNED_AT],
            |row| row.get(0),
        )
        .optional()?
    } else {
        None
    };
    // 缺的已知列按默认值读（只读路径不补列）；整张表不存在就是没有数据
    let Some(columns) = schema::select_list(&tx, meta_table())? else {
        return Ok(MetaList {
            scanned_at,
            ..MetaList::default()
        });
    };
    let (condition, mut values) = filter_condition(filter);
    let source = format!("(SELECT {columns} FROM session_meta) WHERE {condition}");
    let total: i64 = tx.query_row(
        &format!("SELECT COUNT(*) FROM {source}"),
        params_from_iter(values.iter()),
        |row| row.get(0),
    )?;
    let limit = filter
        .limit
        .map_or(-1, |limit| i64::try_from(limit).unwrap_or(i64::MAX));
    values.push(Value::Integer(limit));
    values.push(Value::Integer(
        i64::try_from(filter.offset).unwrap_or(i64::MAX),
    ));
    let sql = format!(
        "SELECT provider_id, session_id, source_path, title, summary, project_dir,
                created_at, last_active_at, resume_command
         FROM {source}
         ORDER BY COALESCE(last_active_at, created_at, 0) DESC,
                  provider_id, session_id, source_path
         LIMIT ?{} OFFSET ?{}",
        values.len() - 1,
        values.len()
    );
    let mut stmt = tx.prepare(&sql)?;
    let rows = stmt.query_map(params_from_iter(values.iter()), |row| {
        let source_path: String = row.get(2)?;
        Ok(SessionMeta {
            provider_id: row.get(0)?,
            session_id: row.get(1)?,
            source_path: (!source_path.is_empty()).then_some(source_path),
            title: row.get(3)?,
            summary: row.get(4)?,
            project_dir: row.get(5)?,
            created_at: row.get(6)?,
            last_active_at: row.get(7)?,
            resume_command: row.get(8)?,
        })
    })?;
    let sessions = rows.collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(MetaList {
        sessions,
        total: usize::try_from(total).unwrap_or(0),
        offset: filter.offset,
        scanned_at,
    })
}

/// `session_meta` 里记录数大于 1 的 `(provider_id, session_id)` 及其记录数（整张表计，
/// 不接受过滤条件）。只读连接，规则同 [`read_sessions`]：库或表不存在返回空，
/// 格式版本更高返回 [`IndexError::Newer`]。
#[cfg_attr(not(any(test, feature = "sessions-cli")), allow(dead_code))]
pub fn read_session_id_groups() -> Result<HashMap<(String, String), usize>, IndexError> {
    read_session_id_groups_at(&search::index_path())
}

/// [`read_session_id_groups`] 的实现，路径可替换
pub(super) fn read_session_id_groups_at(
    path: &Path,
) -> Result<HashMap<(String, String), usize>, IndexError> {
    let _lifetime = INDEX_LIFETIME
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if !path.exists() {
        return Ok(HashMap::new());
    }
    let conn = SessionIndex::open_reader(path)?.conn;
    search::refuse_newer(search::format_version(&conn)?)?;
    if !schema::table_exists(&conn, "session_meta")? {
        return Ok(HashMap::new());
    }
    let mut stmt = conn.prepare(
        "SELECT provider_id, session_id, COUNT(*) FROM session_meta
         GROUP BY provider_id, session_id HAVING COUNT(*) > 1",
    )?;
    let rows = stmt.query_map([], |row| {
        let count: i64 = row.get(2)?;
        Ok((
            (row.get::<_, String>(0)?, row.get::<_, String>(1)?),
            usize::try_from(count).unwrap_or(0),
        ))
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// 把过滤条件拼成 WHERE 子句与按序号绑定的参数（`?1`、`?2`…）
fn filter_condition(filter: &MetaFilter) -> (String, Vec<Value>) {
    fn bind(values: &mut Vec<Value>, value: Value) -> String {
        values.push(value);
        format!("?{}", values.len())
    }
    let mut clauses = Vec::new();
    let mut values = Vec::new();
    if let Some(providers) = &filter.providers {
        if providers.is_empty() {
            clauses.push("0".to_string());
        } else {
            let marks: Vec<String> = providers
                .iter()
                .map(|provider| bind(&mut values, Value::Text(provider.clone())))
                .collect();
            clauses.push(format!("provider_id IN ({})", marks.join(", ")));
        }
    }
    if let Some(session_id) = &filter.session_id {
        let mark = bind(&mut values, Value::Text(session_id.clone()));
        clauses.push(format!("session_id = {mark}"));
    }
    if let Some(source_path) = &filter.source_path {
        let mark = bind(&mut values, Value::Text(source_path.clone()));
        clauses.push(format!("source_path = {mark}"));
    }
    if let Some(dir) = &filter.project_dir {
        let base = bind(&mut values, Value::Text(project_dir_base(dir)));
        clauses.push(project_dir_matches("project_dir", &base));
    }
    if let Some(since) = filter.since {
        let mark = bind(&mut values, Value::Integer(since));
        clauses.push(format!("{ACTIVE_AT} >= {mark}"));
    }
    if let Some(until) = filter.until {
        let mark = bind(&mut values, Value::Integer(until));
        clauses.push(format!("{ACTIVE_AT} <= {mark}"));
    }
    if clauses.is_empty() {
        clauses.push("1".to_string());
    }
    (clauses.join(" AND "), values)
}

/// 会话被删除后同步从持久化 `session_meta` 中移除对应行，避免删后立即退出或重扫失败时
/// 已删会话在冷启动占位列表里重新出现。库不存在或格式版本更高时静默跳过。
pub(super) fn forget_session(provider_id: &str, session_id: &str, source_path: &str) {
    forget_session_in(
        &INDEX,
        &search::index_path(),
        provider_id,
        session_id,
        source_path,
    );
}

fn forget_session_in(
    slot: &Mutex<Option<SessionIndex>>,
    path: &Path,
    provider_id: &str,
    session_id: &str,
    source_path: &str,
) {
    if !path.exists() {
        return;
    }
    if let Err(error) = search::with_open_index(
        slot,
        path,
        APP_ACCESS,
        || Ok(()),
        |index| {
            index.idempotent_write(|conn| {
                conn.execute(
                    "DELETE FROM session_meta
                     WHERE provider_id = ?1 AND session_id = ?2 AND source_path = ?3",
                    params![provider_id, session_id, source_path],
                )?;
                Ok(())
            })
        },
    ) {
        log::warn!("从会话列表元数据移除已删会话失败: {error}");
    }
}

/// GUI 的快照同步写入：以 GUI 的写入权写（不取租约；打开库时需要迁移才取），写完才返回，
/// 失败只记日志，不影响扫描结果的返回。正文同步自己触发的扫描走这里（它本来就在后台线程里）；
/// GUI 的列表读取走 [`APP_SNAPSHOTS`]，不等快照。
pub(super) fn record_app_snapshot(scan: &SessionScan) {
    if let Err(error) = record_snapshot(scan, APP_ACCESS) {
        log::warn!("写入会话列表元数据快照失败: {error}");
    }
}

/// GUI 列表读取的后台快照写入者（spec「设计 3」，D31、D36）：以 GUI 的写入权写，
/// 写完后正文开关关闭就释放常驻写连接（[`search::release_idle_connection`]，
/// 有同步在跑或有读者时跳过，不等待）。
pub(super) static APP_SNAPSHOTS: LazyLock<Arc<SnapshotWriter>> = LazyLock::new(|| {
    Arc::new(SnapshotWriter::new(
        |scan| record_snapshot(scan, APP_ACCESS).map(|_| ()),
        search::enabled,
        search::release_idle_connection,
    ))
});

/// 等本进程交给 [`APP_SNAPSHOTS`] 的快照都写完（测试用：GUI 的列表读取不等快照，
/// 测试要读到刚扫描的列表时先调用它）
#[cfg(test)]
pub(crate) fn wait_for_app_snapshots() {
    APP_SNAPSHOTS.wait_idle();
}

type WriteSnapshot = dyn Fn(&SessionScan) -> Result<(), IndexError> + Send + Sync;

/// 在后台线程里写元数据快照，调用方不等写完。
///
/// - 同一时间只有一个线程在写；写的过程中又交来的扫描结果只保留最新一份，
///   写完当前这份后接着写它，中间那些直接丢弃（快照是整体替换，旧的写了也会被覆盖）
/// - 没有待写的结果时线程退出，下次交来时再起一个
/// - 每写完一份、且没有新的待写结果时，正文开关关闭就释放写连接；开关开启时保留
/// - 写入失败只记日志
///
/// 写入、查开关、释放连接都在不持有内部锁的情况下进行；内部锁只保护「待写的一份」和
/// 「是否有线程在写」两项，不会在持锁时等待任何东西。
pub(super) struct SnapshotWriter {
    state: Mutex<WriterState>,
    /// 写入线程退出（`running` 变回 false）时通知，测试用它确定地等到写完
    idle: Condvar,
    write: Box<WriteSnapshot>,
    content_enabled: Box<dyn Fn() -> bool + Send + Sync>,
    release: Box<dyn Fn() + Send + Sync>,
}

#[derive(Default)]
struct WriterState {
    /// 还没开始写的最新一份扫描结果
    pending: Option<SessionScan>,
    /// 有写入线程在跑（它会在退出前取走 `pending`）
    running: bool,
}

impl SnapshotWriter {
    /// `write` 写一份快照；`content_enabled` 读正文开关；`release` 释放空闲的写连接
    pub(super) fn new(
        write: impl Fn(&SessionScan) -> Result<(), IndexError> + Send + Sync + 'static,
        content_enabled: impl Fn() -> bool + Send + Sync + 'static,
        release: impl Fn() + Send + Sync + 'static,
    ) -> Self {
        Self {
            state: Mutex::new(WriterState::default()),
            idle: Condvar::new(),
            write: Box::new(write),
            content_enabled: Box::new(content_enabled),
            release: Box::new(release),
        }
    }

    /// 交一份扫描结果去写，立即返回。已有线程在写时只替换待写的那一份。
    pub(super) fn submit(self: &Arc<Self>, scan: SessionScan) {
        let mut state = self.state.lock_recover();
        state.pending = Some(scan);
        if state.running {
            return;
        }
        // 持锁起线程：新线程要先拿到这把锁才能取走待写的结果，`running` 与线程是否存在始终一致
        let writer = Arc::clone(self);
        let spawned = std::thread::Builder::new()
            .name("session-meta-snapshot".into())
            .spawn(move || writer.drain());
        match spawned {
            Ok(_) => state.running = true,
            // 待写的结果留着，下次交来时连同新的一份再试
            Err(error) => log::warn!("启动会话列表元数据快照线程失败: {error}"),
        }
    }

    /// 写入线程：一份接一份写，直到没有待写的结果
    fn drain(&self) {
        let _exit = PanicExit(self);
        while let Some(scan) = self.take_pending() {
            if let Err(error) = (self.write)(&scan) {
                log::warn!("写入会话列表元数据快照失败: {error}");
            }
            // 后面还有要写的就先不释放，免得马上又重开
            let drained = self.state.lock_recover().pending.is_none();
            if drained && !(self.content_enabled)() {
                (self.release)();
            }
        }
    }

    /// 取走待写的一份；没有了就在同一次持锁里标记线程退出，不会漏掉退出前刚交来的结果
    fn take_pending(&self) -> Option<SessionScan> {
        let mut state = self.state.lock_recover();
        let scan = state.pending.take();
        if scan.is_none() {
            state.running = false;
            self.idle.notify_all();
        }
        scan
    }

    /// 等到写入线程退出（交来的结果都写完）；等太久视为测试失败
    #[cfg(test)]
    pub(super) fn wait_idle(&self) {
        let state = self.state.lock_recover();
        let (state, timeout) = self
            .idle
            .wait_timeout_while(state, std::time::Duration::from_secs(10), |state| {
                state.running
            })
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        assert!(
            !timeout.timed_out() && !state.running,
            "background snapshot writer did not finish"
        );
    }
}

/// 写入线程因 panic 退出时把 `running` 复位，下次交来的结果能另起线程写，等待者也不会卡住
struct PanicExit<'a>(&'a SnapshotWriter);

impl Drop for PanicExit<'_> {
    fn drop(&mut self) {
        if std::thread::panicking() {
            let mut state = self.0.state.lock_recover();
            state.running = false;
            self.0.idle.notify_all();
        }
    }
}

/// 把一次完整扫描的结果写成元数据快照（不看开关）。`access` 为 [`Access::ReadOnly`] 时
/// 表示本次不写（调用方没有写入权）：不打开写连接、不碰磁盘，返回 `Ok(false)`；
/// 写入成功返回 `Ok(true)`。失败时由调用方决定怎么报，扫描结果照常可用。
// GUI 走 record_app_snapshot；CLI 按写入判定传入自己的写入权
pub(crate) fn record_snapshot(scan: &SessionScan, access: Access) -> Result<bool, IndexError> {
    record_snapshot_in(&INDEX, &search::index_path(), scan, access, now_ms())
}

/// [`record_snapshot`] 的实现，索引槽、路径、写入时间可替换（测试用）。
pub(super) fn record_snapshot_in(
    slot: &Mutex<Option<SessionIndex>>,
    path: &Path,
    scan: &SessionScan,
    access: Access,
    scanned_at: i64,
) -> Result<bool, IndexError> {
    if access == Access::ReadOnly {
        return Ok(false);
    }
    // 列表指纹在事务外取：stat 不占写锁，重试时也不必重做
    let rows: Vec<SnapshotRow<'_>> = scan.sessions.iter().map(SnapshotRow::new).collect();
    search::with_open_index(
        slot,
        path,
        access,
        || Ok(()),
        |index| {
            index.idempotent_write(|conn| {
                write_snapshot(conn, &rows, &scan.complete_providers, scanned_at)
            })
        },
    )?;
    Ok(true)
}

/// 快照里的一行：会话本身、存进主键的来源路径（`None` 存 `''`）、列表指纹
struct SnapshotRow<'a> {
    meta: &'a SessionMeta,
    source_path: &'a str,
    list: Option<StoredFingerprint>,
}

impl<'a> SnapshotRow<'a> {
    fn new(meta: &'a SessionMeta) -> Self {
        Self {
            meta,
            source_path: meta.source_path.as_deref().unwrap_or(""),
            list: list_fingerprint(meta.source_path.as_deref()),
        }
    }
}

/// 列表指纹：来源是普通文件（绝对路径、存在、不是目录）时取它的 mtime 与长度；
/// SQLite 来源（`sqlite:` 等前缀）、目录、取不到的都是 `None`，存 NULL。
fn list_fingerprint(source_path: Option<&str>) -> Option<StoredFingerprint> {
    let path = Path::new(source_path?);
    if !path.is_absolute() {
        return None;
    }
    let metadata = fs::metadata(path).ok()?;
    metadata.is_file().then(|| {
        StoredFingerprint::from(Fingerprint {
            modified: metadata.modified().ok(),
            len: metadata.len(),
        })
    })
}

/// 快照的事务体（整体幂等）：扫描到的会话写入或更新已知列；扫描完整的来源里本轮没扫到的
/// 行删除，其余来源的旧行保留；更新 `meta_scanned_at`。由调用方开事务。
fn write_snapshot(
    conn: &Connection,
    rows: &[SnapshotRow<'_>],
    complete_providers: &HashSet<String>,
    scanned_at: i64,
) -> rusqlite::Result<()> {
    {
        let mut upsert = conn.prepare_cached(
            "INSERT INTO session_meta (
                 provider_id, session_id, source_path, title, summary, project_dir,
                 created_at, last_active_at, resume_command, list_modified_ns, list_len
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)
             ON CONFLICT (provider_id, session_id, source_path) DO UPDATE SET
                 title = excluded.title,
                 summary = excluded.summary,
                 project_dir = excluded.project_dir,
                 created_at = excluded.created_at,
                 last_active_at = excluded.last_active_at,
                 resume_command = excluded.resume_command,
                 list_modified_ns = excluded.list_modified_ns,
                 list_len = excluded.list_len
             WHERE title IS NOT excluded.title
                OR summary IS NOT excluded.summary
                OR project_dir IS NOT excluded.project_dir
                OR created_at IS NOT excluded.created_at
                OR last_active_at IS NOT excluded.last_active_at
                OR resume_command IS NOT excluded.resume_command
                OR list_modified_ns IS NOT excluded.list_modified_ns
                OR list_len IS NOT excluded.list_len",
        )?;
        for row in rows {
            let meta = row.meta;
            upsert.execute(params![
                meta.provider_id,
                meta.session_id,
                row.source_path,
                meta.title,
                meta.summary,
                meta.project_dir,
                meta.created_at,
                meta.last_active_at,
                meta.resume_command,
                row.list.and_then(|fp| fp.modified_ns),
                row.list.map(|fp| fp.len),
            ])?;
        }
    }
    if !complete_providers.is_empty() {
        let keep: HashSet<(&str, &str, &str)> = rows
            .iter()
            .map(|row| {
                (
                    row.meta.provider_id.as_str(),
                    row.meta.session_id.as_str(),
                    row.source_path,
                )
            })
            .collect();
        let stale: Vec<(String, String, String)> = {
            let mut stmt =
                conn.prepare("SELECT provider_id, session_id, source_path FROM session_meta")?;
            let keys = stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?;
            let mut stale = Vec::new();
            for key in keys {
                let key: (String, String, String) = key?;
                if complete_providers.contains(&key.0)
                    && !keep.contains(&(key.0.as_str(), key.1.as_str(), key.2.as_str()))
                {
                    stale.push(key);
                }
            }
            stale
        };
        let mut delete = conn.prepare_cached(
            "DELETE FROM session_meta
             WHERE provider_id = ?1 AND session_id = ?2 AND source_path = ?3",
        )?;
        for (provider_id, session_id, source_path) in &stale {
            delete.execute(params![provider_id, session_id, source_path])?;
        }
    }
    conn.execute(
        "INSERT INTO index_state (key, value) VALUES (?1, ?2)
         ON CONFLICT (key) DO UPDATE SET value = excluded.value",
        params![META_SCANNED_AT, scanned_at],
    )?;
    Ok(())
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| {
            i64::try_from(elapsed.as_millis()).unwrap_or(i64::MAX)
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session_manager::search::{IndexStatus, MessageRow};

    const INDEX_FILE: &str = "session-index.db";

    fn session(
        provider_id: &str,
        session_id: &str,
        source_path: Option<&str>,
        project_dir: Option<&str>,
        last_active_at: Option<i64>,
    ) -> SessionMeta {
        SessionMeta {
            provider_id: provider_id.into(),
            session_id: session_id.into(),
            title: None,
            summary: None,
            project_dir: project_dir.map(Into::into),
            created_at: None,
            last_active_at,
            source_path: source_path.map(Into::into),
            resume_command: None,
        }
    }

    fn scan(sessions: Vec<SessionMeta>, complete: &[&str]) -> SessionScan {
        SessionScan {
            sessions,
            complete_providers: complete.iter().map(|p| p.to_string()).collect(),
        }
    }

    fn snapshot(
        slot: &Mutex<Option<SessionIndex>>,
        path: &Path,
        sessions: Vec<SessionMeta>,
        complete: &[&str],
        scanned_at: i64,
    ) {
        let written = record_snapshot_in(
            slot,
            path,
            &scan(sessions, complete),
            APP_ACCESS,
            scanned_at,
        )
        .unwrap();
        assert!(written);
    }

    fn read_all(path: &Path) -> MetaList {
        read_sessions_at(path, &MetaFilter::default()).unwrap()
    }

    fn keys(list: &MetaList) -> Vec<(String, String)> {
        list.sessions
            .iter()
            .map(|s| (s.provider_id.clone(), s.session_id.clone()))
            .collect()
    }

    fn ids(list: &MetaList) -> Vec<&str> {
        list.sessions
            .iter()
            .map(|s| s.session_id.as_str())
            .collect()
    }

    fn pair(provider: &str, id: &str) -> (String, String) {
        (provider.into(), id.into())
    }

    fn raw(path: &Path) -> Connection {
        Connection::open(path).unwrap()
    }

    fn count(conn: &Connection, sql: &str) -> i64 {
        conn.query_row(sql, [], |row| row.get(0)).unwrap()
    }

    #[test]
    fn meta_snapshot_only_deletes_sessions_of_complete_providers() {
        if crate::config::sqlite_unsupported_in_temp_dir() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(INDEX_FILE);
        let slot = Mutex::new(None);
        snapshot(
            &slot,
            &path,
            vec![
                session("codex", "a", Some("/c/a.jsonl"), None, Some(400)),
                session("codex", "b", Some("/c/b.jsonl"), None, Some(300)),
                session("claude", "c", Some("/l/c.jsonl"), None, Some(200)),
                session("claude", "d", None, None, Some(100)),
            ],
            &["codex", "claude"],
            1_000,
        );
        let list = read_all(&path);
        assert_eq!(list.total, 4);
        assert_eq!(list.scanned_at, Some(1_000));

        // claude 扫描不完整、本轮一个也没扫到：它的旧行全部保留；codex 完整，b 被删
        snapshot(
            &slot,
            &path,
            vec![session("codex", "a", Some("/c/a.jsonl"), None, Some(400))],
            &["codex"],
            2_000,
        );
        let list = read_all(&path);
        assert_eq!(
            keys(&list),
            [pair("codex", "a"), pair("claude", "c"), pair("claude", "d")]
        );
        assert_eq!(list.scanned_at, Some(2_000));

        // 一个完整的来源都没有：什么都不删，只写入扫到的
        snapshot(
            &slot,
            &path,
            vec![session("gemini", "e", Some("/g/e.json"), None, Some(50))],
            &[],
            3_000,
        );
        assert_eq!(read_all(&path).total, 4);

        // 同一会话换了来源路径：主键不同，完整来源里旧路径那一行被删
        snapshot(
            &slot,
            &path,
            vec![
                session("codex", "a", Some("/c/moved.jsonl"), None, Some(400)),
                session("gemini", "e", Some("/g/e.json"), None, Some(50)),
            ],
            &["codex", "claude"],
            4_000,
        );
        let list = read_all(&path);
        assert_eq!(keys(&list), [pair("codex", "a"), pair("gemini", "e")]);
        assert_eq!(
            list.sessions[0].source_path.as_deref(),
            Some("/c/moved.jsonl")
        );
        assert_eq!(list.scanned_at, Some(4_000));

        // 重放同一份快照（幂等）结果不变
        for _ in 0..2 {
            snapshot(
                &slot,
                &path,
                vec![
                    session("codex", "a", Some("/c/moved.jsonl"), None, Some(400)),
                    session("gemini", "e", Some("/g/e.json"), None, Some(50)),
                ],
                &["codex", "claude"],
                4_000,
            );
        }
        assert_eq!(read_all(&path).total, 2);
    }

    #[test]
    fn meta_survives_content_clear_and_disabled_switch() {
        if crate::config::sqlite_unsupported_in_temp_dir() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(INDEX_FILE);
        let slot = Mutex::new(None);
        let status = Mutex::new(IndexStatus::default());
        let rows = [MessageRow {
            index: 0,
            role: "user",
            text: "persisted needle".into(),
        }];
        search::with_open_index(
            &slot,
            &path,
            APP_ACCESS,
            || Ok(()),
            |index| {
                index.replace_source(
                    "codex",
                    "/c/a.jsonl",
                    StoredFingerprint {
                        modified_ns: Some(1),
                        len: 1,
                    },
                    &rows,
                )
            },
        )
        .unwrap();
        snapshot(
            &slot,
            &path,
            vec![
                session("codex", "a", Some("/c/a.jsonl"), Some("/p"), Some(2)),
                session("claude", "b", None, None, Some(1)),
            ],
            &["codex", "claude"],
            1_000,
        );

        // 清空正文：元数据行数与快照时间不变
        search::clear_in(&slot, &status, &path, APP_ACCESS).unwrap();
        let conn = raw(&path);
        assert_eq!(count(&conn, "SELECT COUNT(*) FROM indexed_sources"), 0);
        assert_eq!(count(&conn, "SELECT COUNT(*) FROM message_body"), 0);
        assert_eq!(count(&conn, "SELECT COUNT(*) FROM session_meta"), 2);
        drop(conn);
        let list = read_all(&path);
        assert_eq!(list.total, 2);
        assert_eq!(list.scanned_at, Some(1_000));

        // 开关关闭：正文写入（with_index_access 在持锁后把开关当作 gate）被拒，
        // 元数据不经开关，照常写入、读取
        let enabled = || false;
        let content_write = search::with_open_index(
            &slot,
            &path,
            APP_ACCESS,
            || {
                if enabled() {
                    Ok(())
                } else {
                    Err(IndexError::Disabled)
                }
            },
            |_| Ok(()),
        );
        assert!(matches!(content_write, Err(IndexError::Disabled)));
        snapshot(
            &slot,
            &path,
            vec![session(
                "codex",
                "a",
                Some("/c/a.jsonl"),
                Some("/p"),
                Some(3),
            )],
            &["codex"],
            2_000,
        );
        let list = read_all(&path);
        assert_eq!(keys(&list), [pair("codex", "a"), pair("claude", "b")]);
        assert_eq!(list.sessions[0].last_active_at, Some(3));
        assert_eq!(list.scanned_at, Some(2_000));

        // 开关关闭、库文件还不存在：写快照会建库，读取不建库
        let fresh_dir = tempfile::tempdir().unwrap();
        let fresh = fresh_dir.path().join("nested").join(INDEX_FILE);
        let fresh_slot = Mutex::new(None);
        let list = read_sessions_at(&fresh, &MetaFilter::default()).unwrap();
        assert!(list.sessions.is_empty());
        assert_eq!(list.scanned_at, None);
        assert!(!fresh.exists(), "reading never creates the index");
        snapshot(
            &fresh_slot,
            &fresh,
            vec![session("codex", "x", None, None, None)],
            &["codex"],
            5,
        );
        assert!(fresh.exists());
        let list = read_all(&fresh);
        assert_eq!(keys(&list), [pair("codex", "x")]);
        assert_eq!(list.scanned_at, Some(5));
    }

    #[test]
    fn meta_round_trips_every_session_meta_field() {
        if crate::config::sqlite_unsupported_in_temp_dir() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(INDEX_FILE);
        let file = dir.path().join("full.jsonl");
        fs::write(&file, "0123456789").unwrap();
        let file = file.to_str().unwrap().to_string();
        let folder = dir.path().to_str().unwrap().to_string();
        let full = SessionMeta {
            provider_id: "codex".into(),
            session_id: "full".into(),
            title: Some("标题 Title".into()),
            summary: Some("summary 摘要".into()),
            project_dir: Some("/work/项目".into()),
            created_at: Some(1_700_000_000_000),
            last_active_at: Some(1_700_000_500_000),
            source_path: Some(file.clone()),
            resume_command: Some("codex resume full".into()),
        };
        let empty = session("claude", "bare", None, None, None);
        let sqlite = session(
            "opencode",
            "db",
            Some("sqlite:/data/opencode.db#ses_1"),
            None,
            Some(3),
        );
        let directory = session("opencode", "dir", Some(folder.as_str()), None, Some(2));
        let slot = Mutex::new(None);
        snapshot(
            &slot,
            &path,
            vec![
                full.clone(),
                empty.clone(),
                sqlite.clone(),
                directory.clone(),
            ],
            &["codex", "claude", "opencode"],
            1,
        );

        let list = read_all(&path);
        let json = |sessions: &[SessionMeta]| serde_json::to_value(sessions).unwrap();
        // 活跃时间降序，两者都没有的排最后
        assert_eq!(
            json(&list.sessions),
            json(&[full.clone(), sqlite, directory, empty])
        );
        let bare = list.sessions.last().unwrap();
        assert_eq!(bare.source_path, None);
        assert_eq!(bare.title, None);
        assert_eq!(bare.created_at, None);
        assert_eq!(bare.last_active_at, None);

        // source_path 为 None 存 ''；列表指纹只给普通文件
        let conn = raw(&path);
        let fingerprints: Vec<(String, String, Option<i64>, Option<i64>)> = {
            let mut stmt = conn
                .prepare(
                    "SELECT session_id, source_path, list_modified_ns, list_len
                     FROM session_meta ORDER BY session_id",
                )
                .unwrap();
            let rows = stmt
                .query_map([], |row| {
                    Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
                })
                .unwrap();
            rows.collect::<rusqlite::Result<_>>().unwrap()
        };
        let expected_fp = StoredFingerprint::from(Fingerprint {
            modified: fs::metadata(&file).unwrap().modified().ok(),
            len: 10,
        });
        assert_eq!(
            fingerprints,
            [
                ("bare".into(), String::new(), None, None),
                (
                    "db".into(),
                    "sqlite:/data/opencode.db#ses_1".into(),
                    None,
                    None
                ),
                ("dir".into(), folder, None, None),
                (
                    "full".into(),
                    file,
                    expected_fp.modified_ns,
                    Some(expected_fp.len)
                ),
            ]
        );
        assert!(expected_fp.modified_ns.is_some());

        // 再写一次把字段改成空：更新也覆盖为 NULL，不残留旧值
        let cleared = session("codex", "full", full.source_path.as_deref(), None, None);
        snapshot(&slot, &path, vec![cleared.clone()], &["codex"], 2);
        let list = read_sessions_at(
            &path,
            &MetaFilter {
                providers: Some(vec!["codex".into()]),
                ..MetaFilter::default()
            },
        )
        .unwrap();
        assert_eq!(json(&list.sessions), json(&[cleared]));
    }

    #[test]
    fn meta_filters_by_provider_project_and_time() {
        if crate::config::sqlite_unsupported_in_temp_dir() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(INDEX_FILE);
        let slot = Mutex::new(None);
        let mut s4 = session("claude", "s4", None, Some("/a/b/"), None);
        s4.created_at = Some(150);
        snapshot(
            &slot,
            &path,
            vec![
                session("codex", "s1", None, Some("/a/b"), Some(100)),
                session("codex", "s2", None, Some("/a/b/c"), Some(200)),
                session("claude", "s3", None, Some("/a/bc"), Some(300)),
                s4,
                session("gemini", "s5", None, None, Some(400)),
                session("codex", "s6", None, Some("/x"), None),
                session("claude", "s7", None, Some("C:\\w\\x"), Some(50)),
            ],
            &[],
            1,
        );
        let read = |filter: MetaFilter| read_sessions_at(&path, &filter).unwrap();
        let providers = |list: &[&str]| Some(list.iter().map(|p| p.to_string()).collect());

        let all = read(MetaFilter::default());
        assert_eq!(ids(&all), ["s5", "s3", "s2", "s4", "s1", "s7", "s6"]);
        assert_eq!(all.total, 7);
        assert!(!all.truncated());

        let codex = read(MetaFilter {
            providers: providers(&["codex"]),
            ..MetaFilter::default()
        });
        assert_eq!(ids(&codex), ["s2", "s1", "s6"]);
        let none = read(MetaFilter {
            providers: providers(&[]),
            ..MetaFilter::default()
        });
        assert!(none.sessions.is_empty());
        assert_eq!(none.total, 0);

        // 项目前缀：/a/b 匹配 /a/b、/a/b/、/a/b/c，不匹配 /a/bc
        for dir in ["/a/b", "/a/b/"] {
            let project = read(MetaFilter {
                project_dir: Some(dir.into()),
                ..MetaFilter::default()
            });
            assert_eq!(ids(&project), ["s2", "s4", "s1"], "{dir}");
        }
        let nested = read(MetaFilter {
            project_dir: Some("/a/b/c".into()),
            ..MetaFilter::default()
        });
        assert_eq!(ids(&nested), ["s2"]);
        let windows = read(MetaFilter {
            project_dir: Some("C:\\w".into()),
            ..MetaFilter::default()
        });
        assert_eq!(ids(&windows), ["s7"]);
        let root = read(MetaFilter {
            project_dir: Some("/".into()),
            ..MetaFilter::default()
        });
        assert_eq!(ids(&root), ["s3", "s2", "s4", "s1", "s6"]);

        // 时间：按 last_active_at，取不到用 created_at；两者都没有的不匹配；两端都含
        let since = read(MetaFilter {
            since: Some(150),
            ..MetaFilter::default()
        });
        assert_eq!(ids(&since), ["s5", "s3", "s2", "s4"]);
        let until = read(MetaFilter {
            until: Some(150),
            ..MetaFilter::default()
        });
        assert_eq!(ids(&until), ["s4", "s1", "s7"]);
        let window = read(MetaFilter {
            since: Some(150),
            until: Some(300),
            ..MetaFilter::default()
        });
        assert_eq!(ids(&window), ["s3", "s2", "s4"]);

        // 组合条件
        let combined = read(MetaFilter {
            providers: providers(&["codex", "claude"]),
            project_dir: Some("/a/b".into()),
            since: Some(120),
            ..MetaFilter::default()
        });
        assert_eq!(ids(&combined), ["s2", "s4"]);

        // 条数上限：total 是截断前的数目
        let limited = read(MetaFilter {
            limit: Some(2),
            ..MetaFilter::default()
        });
        assert_eq!(ids(&limited), ["s5", "s3"]);
        assert_eq!(limited.total, 7);
        assert!(limited.truncated());
        let filtered_limit = read(MetaFilter {
            project_dir: Some("/a/b".into()),
            limit: Some(1),
            ..MetaFilter::default()
        });
        assert_eq!(ids(&filtered_limit), ["s2"]);
        assert_eq!(filtered_limit.total, 3);
        let zero = read(MetaFilter {
            limit: Some(0),
            ..MetaFilter::default()
        });
        assert!(zero.sessions.is_empty());
        assert_eq!(zero.total, 7);
    }

    #[test]
    fn meta_counts_records_sharing_a_session_id() {
        if crate::config::sqlite_unsupported_in_temp_dir() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(INDEX_FILE);
        // 库不存在
        assert!(read_session_id_groups_at(&path).unwrap().is_empty());
        let slot = Mutex::new(None);
        snapshot(
            &slot,
            &path,
            vec![
                session("codex", "dup", Some("/c/a.jsonl"), None, Some(1)),
                session("codex", "dup", Some("/c/b.jsonl"), None, Some(2)),
                session("codex", "dup", Some("/c/c.jsonl"), None, Some(3)),
                session("claude", "dup", Some("/d/a.jsonl"), None, Some(4)),
                session("claude", "dup", Some("/d/b.jsonl"), None, Some(5)),
                session("codex", "solo1", Some("/c/s1.jsonl"), None, Some(6)),
                session("gemini", "solo2", Some("/g/s2.jsonl"), None, Some(7)),
            ],
            &[],
            1,
        );
        let groups = read_session_id_groups_at(&path).unwrap();
        assert_eq!(groups.get(&pair("codex", "dup")), Some(&3));
        assert_eq!(groups.get(&pair("claude", "dup")), Some(&2));
        assert_eq!(groups.len(), 2);

        // 表不存在
        raw(&path).execute_batch("DROP TABLE session_meta").unwrap();
        assert!(read_session_id_groups_at(&path).unwrap().is_empty());
    }

    #[test]
    fn meta_reads_a_page_with_offset() {
        if crate::config::sqlite_unsupported_in_temp_dir() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(INDEX_FILE);
        let slot = Mutex::new(None);
        snapshot(
            &slot,
            &path,
            (1..=5)
                .map(|i| session("codex", &format!("s{i}"), None, None, Some(i * 100)))
                .collect(),
            &[],
            1,
        );
        let read = |offset: usize, limit: Option<usize>| {
            read_sessions_at(
                &path,
                &MetaFilter {
                    limit,
                    offset,
                    ..MetaFilter::default()
                },
            )
            .unwrap()
        };
        let whole = read(0, None);
        let mut joined = Vec::new();
        let mut flags = Vec::new();
        for offset in [0, 2, 4] {
            let page = read(offset, Some(2));
            assert_eq!(page.total, 5);
            assert_eq!(page.next_offset(), (offset + 2).min(5));
            flags.push(page.truncated());
            joined.extend(ids(&page).into_iter().map(String::from));
        }
        assert_eq!(flags, [true, true, false]);
        assert_eq!(joined, ids(&whole));
        assert!(!whole.truncated());

        let beyond = read(9, Some(2));
        assert!(beyond.sessions.is_empty());
        assert_eq!(beyond.total, 5);
        assert!(!beyond.truncated());
    }

    #[test]
    fn meta_snapshot_preserves_unknown_columns() {
        if crate::config::sqlite_unsupported_in_temp_dir() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(INDEX_FILE);
        let slot = Mutex::new(None);
        let mut old = session("codex", "a", Some("/c/a.jsonl"), None, Some(1));
        old.title = Some("Old".into());
        snapshot(&slot, &path, vec![old], &["codex"], 1);

        // 更新的程序加的列、表、key
        raw(&path)
            .execute_batch(
                "ALTER TABLE session_meta ADD COLUMN pinned INTEGER;
                 UPDATE session_meta SET pinned = 7;
                 CREATE TABLE stranger (x INTEGER);
                 INSERT INTO stranger (x) VALUES (42);
                 INSERT INTO index_state (key, value) VALUES ('stranger_key', 9);",
            )
            .unwrap();

        let mut new = session("codex", "a", Some("/c/a.jsonl"), None, Some(2));
        new.title = Some("New".into());
        snapshot(
            &slot,
            &path,
            vec![
                new,
                session("codex", "b", Some("/c/b.jsonl"), None, Some(1)),
            ],
            &["codex"],
            2,
        );

        let conn = raw(&path);
        let pinned = |id: &str| -> Option<i64> {
            conn.query_row(
                "SELECT pinned FROM session_meta WHERE session_id = ?1",
                [id],
                |row| row.get(0),
            )
            .unwrap()
        };
        assert_eq!(pinned("a"), Some(7), "unknown column keeps its value");
        assert_eq!(pinned("b"), None);
        assert_eq!(count(&conn, "SELECT x FROM stranger"), 42);
        assert_eq!(
            count(
                &conn,
                "SELECT value FROM index_state WHERE key = 'stranger_key'"
            ),
            9
        );
        drop(conn);

        let list = read_all(&path);
        assert_eq!(ids(&list), ["a", "b"]);
        assert_eq!(list.sessions[0].title.as_deref(), Some("New"));
        assert_eq!(list.sessions[0].last_active_at, Some(2));
        assert_eq!(list.scanned_at, Some(2));
    }

    #[test]
    fn pending_snapshots_collapse_to_the_latest_scan() {
        use std::sync::mpsc;
        use std::time::Duration;

        // 每次写入开始时报出写的是哪份，然后等测试放行
        let (started_tx, started_rx) = mpsc::channel::<String>();
        let (finish_tx, finish_rx) = mpsc::channel::<()>();
        let finish_rx = Mutex::new(finish_rx);
        let written = Arc::new(Mutex::new(Vec::<String>::new()));
        let writer = {
            let written = Arc::clone(&written);
            Arc::new(SnapshotWriter::new(
                move |scan: &SessionScan| {
                    let id = scan.sessions[0].session_id.clone();
                    started_tx.send(id.clone()).unwrap();
                    finish_rx.lock_recover().recv().unwrap();
                    written.lock_recover().push(id);
                    Ok(())
                },
                || true,
                || {},
            ))
        };
        let one = |id: &str| scan(vec![session("codex", id, None, None, None)], &["codex"]);
        let started = || started_rx.recv_timeout(Duration::from_secs(10)).unwrap();

        // 第一份在写；写的过程中又来了两份，只留下最新的那份
        writer.submit(one("first"));
        assert_eq!(started(), "first");
        writer.submit(one("second"));
        writer.submit(one("third"));
        finish_tx.send(()).unwrap();
        assert_eq!(started(), "third");
        finish_tx.send(()).unwrap();
        writer.wait_idle();
        assert_eq!(*written.lock_recover(), ["first", "third"]);

        // 写入线程空闲退出后，再交来的结果另起线程照常写
        writer.submit(one("fourth"));
        assert_eq!(started(), "fourth");
        finish_tx.send(()).unwrap();
        writer.wait_idle();
        assert_eq!(*written.lock_recover(), ["first", "third", "fourth"]);
        assert!(started_rx.try_recv().is_err(), "nothing else was written");
    }

    /// 用真实的快照写入与给定开关的后台写入者；释放连接时清空测试自己的索引槽并计数
    fn background_writer(
        slot: &Arc<Mutex<Option<SessionIndex>>>,
        path: &Path,
        content_enabled: bool,
        released: &Arc<std::sync::atomic::AtomicUsize>,
    ) -> Arc<SnapshotWriter> {
        let write_slot = Arc::clone(slot);
        let write_path = path.to_path_buf();
        let release_slot = Arc::clone(slot);
        let released = Arc::clone(released);
        Arc::new(SnapshotWriter::new(
            move |scan: &SessionScan| {
                record_snapshot_in(&write_slot, &write_path, scan, APP_ACCESS, 7).map(|_| ())
            },
            move || content_enabled,
            move || {
                released.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                *release_slot.lock_recover() = None;
            },
        ))
    }

    #[test]
    fn write_connection_is_released_after_the_snapshot_when_the_switch_is_off() {
        if crate::config::sqlite_unsupported_in_temp_dir() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(INDEX_FILE);
        let slot = Arc::new(Mutex::new(None));
        let released = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let writer = background_writer(&slot, &path, false, &released);

        writer.submit(scan(
            vec![session("codex", "a", None, None, Some(1))],
            &["codex"],
        ));
        writer.wait_idle();
        let list = read_all(&path);
        assert_eq!(keys(&list), [pair("codex", "a")]);
        assert_eq!(list.scanned_at, Some(7));
        assert_eq!(released.load(std::sync::atomic::Ordering::SeqCst), 1);
        assert!(slot.lock_recover().is_none(), "write connection released");

        // 释放后再写：按需重开，写完再释放一次
        writer.submit(scan(
            vec![session("codex", "b", None, None, Some(2))],
            &["codex"],
        ));
        writer.wait_idle();
        assert_eq!(keys(&read_all(&path)), [pair("codex", "b")]);
        assert_eq!(released.load(std::sync::atomic::Ordering::SeqCst), 2);
        assert!(slot.lock_recover().is_none());
    }

    #[test]
    fn write_connection_is_kept_after_the_snapshot_when_the_switch_is_on() {
        if crate::config::sqlite_unsupported_in_temp_dir() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(INDEX_FILE);
        let slot = Arc::new(Mutex::new(None));
        let released = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let writer = background_writer(&slot, &path, true, &released);

        writer.submit(scan(
            vec![session("codex", "a", None, None, Some(1))],
            &["codex"],
        ));
        writer.wait_idle();
        assert_eq!(keys(&read_all(&path)), [pair("codex", "a")]);
        assert_eq!(released.load(std::sync::atomic::Ordering::SeqCst), 0);
        assert!(
            slot.lock_recover().is_some(),
            "write connection kept for sync"
        );
    }

    #[test]
    fn meta_is_unavailable_on_a_newer_format_and_read_only_callers_do_not_write() {
        if crate::config::sqlite_unsupported_in_temp_dir() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(INDEX_FILE);

        // 没有写入权：本次不写，不建库
        let written = record_snapshot_in(
            &Mutex::new(None),
            &path,
            &scan(vec![session("codex", "a", None, None, None)], &["codex"]),
            Access::ReadOnly,
            1,
        )
        .unwrap();
        assert!(!written);
        assert!(!path.exists());

        // 格式版本更低、还没有 session_meta 的库：读到空列表，不改库
        raw(&path)
            .execute_batch("CREATE TABLE legacy (x INTEGER); PRAGMA user_version = 4;")
            .unwrap();
        let list = read_all(&path);
        assert!(list.sessions.is_empty());
        assert_eq!(list.scanned_at, None);
        assert_eq!(count(&raw(&path), "PRAGMA user_version"), 4);

        snapshot(
            &Mutex::new(None),
            &path,
            vec![session("codex", "a", None, None, None)],
            &["codex"],
            1,
        );
        assert_eq!(read_all(&path).total, 1);

        // 格式版本更高：读、写都返回「不可用」，库不变
        raw(&path).pragma_update(None, "user_version", 8).unwrap();
        let before = fs::read(&path).unwrap();
        assert!(matches!(
            read_sessions_at(&path, &MetaFilter::default()),
            Err(IndexError::Newer {
                found: 8,
                supported: 7
            })
        ));
        assert!(matches!(
            record_snapshot_in(
                &Mutex::new(None),
                &path,
                &scan(vec![session("codex", "b", None, None, None)], &["codex"]),
                APP_ACCESS,
                2,
            ),
            Err(IndexError::Newer { found: 8, .. })
        ));
        assert_eq!(fs::read(&path).unwrap(), before);
    }
}
