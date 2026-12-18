//! 会话列表元数据的持久化（spec「设计 3」，决策 D7–D9）。
//!
//! 每次完整扫描结束后，把扫描到的 [`SessionMeta`] 写进索引库的 `session_meta` 表（快照），
//! 供 GUI 冷启动先显示上次的列表、CLI 直接读取。这张表只是缓存，不是真源：
//!
//! - 不受「搜索消息正文」开关约束：开关关闭时照常建库、写入、读取；清空正文不动它
//! - 写快照是一个幂等的整事务，BUSY 时整体重试；GUI 写快照不取写入租约
//! - 只对扫描完整的来源删除本轮没扫到的行，扫描不完整的来源保留旧行
//! - 更新已有行时只更新本程序认识的列（冲突时更新），不认识的列保持原值
//! - 格式版本更高的库不读不写，返回 [`IndexError::Newer`]，由调用方回退到真实扫描

use std::collections::HashSet;
use std::fs;
use std::path::Path;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::types::Value;
use rusqlite::{params, params_from_iter, Connection, OptionalExtension};

use super::cache::Fingerprint;
use super::schema::{self, KnownTable, SCHEMA};
use super::search::{
    self, Access, IndexError, SessionIndex, StoredFingerprint, APP_ACCESS, INDEX, INDEX_LIFETIME,
};
use super::{SessionMeta, SessionScan};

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
    /// `project_dir` 等于该目录或在其下（见 [`project_dir_matches`]）
    pub project_dir: Option<String>,
    /// 活跃时间（毫秒，`last_active_at`，取不到用 `created_at`）不早于它；两者都没有的会话不匹配
    pub since: Option<i64>,
    /// 活跃时间不晚于它；两者都没有的会话不匹配
    pub until: Option<i64>,
    /// 最多返回几条；`None` 为不限
    pub limit: Option<usize>,
}

/// 读到的持久化列表
// GUI 的读取命令（T08）与 CLI（T09）接入前只有测试读它的字段
#[cfg_attr(not(test), allow(dead_code))]
#[derive(Debug, Clone, Default)]
pub struct MetaList {
    /// 按活跃时间降序（`last_active_at`，取不到用 `created_at`，都没有的排最后），截断到 `limit`
    pub sessions: Vec<SessionMeta>,
    /// 符合条件的会话数（截断前）
    pub total: usize,
    /// 最近一次写入快照的时间（毫秒）；`None` 表示元数据从未写入过
    pub scanned_at: Option<i64>,
}

impl MetaList {
    /// `sessions` 只是符合条件的一部分（被 `limit` 截断）
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn truncated(&self) -> bool {
        self.total > self.sessions.len()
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
// GUI 的读取命令（T08）与 CLI（T09）接入前没有调用方；测试走 read_sessions_at
#[allow(dead_code)]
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
    let sql = format!(
        "SELECT provider_id, session_id, source_path, title, summary, project_dir,
                created_at, last_active_at, resume_command
         FROM {source}
         ORDER BY COALESCE(last_active_at, created_at, 0) DESC,
                  provider_id, session_id, source_path
         LIMIT ?{}",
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
        scanned_at,
    })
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

/// GUI 的快照写入：以 GUI 的写入权写（不取租约；打开库时需要迁移才取），失败只记日志，
/// 不影响扫描结果的返回。
pub(super) fn record_app_snapshot(scan: &SessionScan) {
    if let Err(error) = record_snapshot(scan, APP_ACCESS) {
        log::warn!("写入会话列表元数据快照失败: {error}");
    }
}

/// 把一次完整扫描的结果写成元数据快照（不看开关）。`access` 为 [`Access::ReadOnly`] 时
/// 表示本次不写（调用方没有写入权）：不打开写连接、不碰磁盘，返回 `Ok(false)`；
/// 写入成功返回 `Ok(true)`。失败时由调用方决定怎么报，扫描结果照常可用。
// GUI 走 record_app_snapshot；CLI（T09）按写入判定传入自己的写入权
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
                 list_len = excluded.list_len",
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
        raw(&path).pragma_update(None, "user_version", 6).unwrap();
        let before = fs::read(&path).unwrap();
        assert!(matches!(
            read_sessions_at(&path, &MetaFilter::default()),
            Err(IndexError::Newer {
                found: 6,
                supported: 5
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
            Err(IndexError::Newer { found: 6, .. })
        ));
        assert_eq!(fs::read(&path).unwrap(), before);
    }
}
