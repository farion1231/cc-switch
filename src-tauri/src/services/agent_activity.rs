//! 从 Claude Code 与 Codex 的会话日志累计命令、提交、构建测试、MCP、Skill、子代理的次数，
//! 供年度报告的「手艺」屏和徽章使用。
//!
//! 和用量同步互不影响：有自己的游标表 `agent_activity_sync`，出错只记日志。库里只有类别、
//! 名称、次数和哈希，不存命令、参数、输出和提示词。
//!
//! 每次调用和它的结果各在 `agent_activity_seen` 里登记一次，所以文件重读、续聊抄进新文件、
//! 截断后从头再扫，次数都不变。

mod claude;
mod codex;
mod command;

use std::borrow::Cow;
use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{BufRead, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Instant, UNIX_EPOCH};

use chrono::{Local, NaiveDate, TimeZone};
use rusqlite::params;
use serde::de::{self, Deserializer, IgnoredAny, MapAccess, SeqAccess, Visitor};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::app_config::AppType;
use crate::codex_rollout_file;
use crate::database::{lock_conn, Database};
use crate::error::AppError;
use crate::scope::Feature;

/// 攒够这么多条就提交一次，大文件不会一次占住数据库锁太久。
const COMMIT_BATCH: usize = 1000;
/// 每个文件最多记住这么多个还没有结果的调用，更早的按结果未知处理。
const MAX_PENDING: usize = 64;
/// 指纹覆盖游标前的字节数，用来发现文件被改写。
const FINGERPRINT_BYTES: u64 = 4096;
/// 名称超过这个长度就不是正常的服务名或 Skill 名。
const MAX_NAME_CHARS: usize = 128;

/// 扫描正在进行。这期间库里的次数只算到一半，汇总带上这个标记，界面先不展示。
static SCANNING: AtomicBool = AtomicBool::new(false);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Kind {
    Command,
    GitCommit,
    BuildTest,
    Mcp,
    Skill,
    Subagent,
}

impl Kind {
    const ALL: [Kind; 6] = [
        Kind::Command,
        Kind::GitCommit,
        Kind::BuildTest,
        Kind::Mcp,
        Kind::Skill,
        Kind::Subagent,
    ];

    fn as_str(self) -> &'static str {
        match self {
            Kind::Command => "command",
            Kind::GitCommit => "git_commit",
            Kind::BuildTest => "build_test",
            Kind::Mcp => "mcp",
            Kind::Skill => "skill",
            Kind::Subagent => "subagent",
        }
    }
}

/// 类别和名称；只有 MCP（服务名）和 Skill 有名称。
type Tag = (Kind, String);

// ─── 解析状态 ─────────────────────────────────────────────────────────────

/// 一次登记：`seen` 第一次出现时才计数。
struct Event {
    seen: i64,
    date: NaiveDate,
    tags: Vec<Tag>,
    /// `None` 记一次调用，`Some` 记它的成败
    outcome: Option<bool>,
}

/// 还没有结果的调用。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct PendingCall {
    /// 日志里调用 id 的哈希，结果行靠它对上
    id: i64,
    key: i64,
    date: NaiveDate,
    tags: Vec<Tag>,
    /// 输出已经到了但看不出成败（Codex），本轮结束还没有结构化项就不等了
    #[serde(default)]
    answered: bool,
}

/// 读到游标处的状态，随游标一起存库，下次接着读时结果还能对上调用。
#[derive(Default, Serialize, Deserialize)]
struct ScanState {
    #[serde(default)]
    pending: Vec<PendingCall>,
    /// 本轮还没结算的 Codex 脚本
    #[serde(default)]
    scripts: Vec<(i64, NaiveDate, Vec<Tag>)>,
    /// 这份日志有结构化项，脚本文本不用再猜
    #[serde(default)]
    structured: bool,
    /// Codex 会话 id 的哈希
    #[serde(default)]
    thread: Option<i64>,
    #[serde(skip)]
    events: Vec<Event>,
}

impl ScanState {
    fn call(&mut self, id: i64, key: i64, date: NaiveDate, tags: Vec<Tag>) {
        self.events.push(Event {
            seen: key,
            date,
            tags: tags.clone(),
            outcome: None,
        });
        if self.pending.len() >= MAX_PENDING {
            self.pending.remove(0);
        }
        self.pending.push(PendingCall {
            id,
            key,
            date,
            tags,
            answered: false,
        });
    }

    fn is_pending(&self, id: i64) -> bool {
        self.pending.iter().any(|call| call.id == id)
    }

    /// 结果到了。`None` 表示成败未知，只留总次数。
    fn answer(&mut self, id: i64, outcome: Option<bool>) {
        let Some(at) = self.pending.iter().rposition(|call| call.id == id) else {
            return;
        };
        let call = self.pending.remove(at);
        if outcome.is_some() {
            self.events.push(Event {
                seen: call_key(&["outcome", &call.key.to_string()]),
                date: call.date,
                tags: call.tags,
                outcome,
            });
        }
    }

    fn mark_answered(&mut self, id: i64) {
        if let Some(call) = self.pending.iter_mut().rfind(|call| call.id == id) {
            call.answered = true;
        }
    }

    fn script(&mut self, key: i64, date: NaiveDate, tags: Vec<Tag>) {
        self.scripts.push((key, date, tags));
    }

    /// 一轮结束。有结构化项的日志里脚本不计数，但仍要登记：分叉出的文件会抄进这个脚本
    /// 而没有它的结构化项，不登记就会再算一遍。
    fn end_turn(&mut self) {
        self.pending.retain(|call| !call.answered);
        for (seen, date, tags) in self.scripts.drain(..) {
            self.events.push(Event {
                seen,
                date,
                tags: if self.structured { Vec::new() } else { tags },
                outcome: None,
            });
        }
    }
}

// ─── 两种日志共用的零件 ───────────────────────────────────────────────────

/// 64 位哈希：各部分先带上长度，拼接不会混淆。
fn call_key<T: AsRef<[u8]>>(parts: &[T]) -> i64 {
    let mut hasher = Sha256::new();
    for part in parts {
        let part = part.as_ref();
        hasher.update((part.len() as u64).to_le_bytes());
        hasher.update(part);
    }
    first_i64(&hasher.finalize())
}

fn first_i64(digest: &[u8]) -> i64 {
    i64::from_be_bytes(digest[..8].try_into().unwrap_or_default())
}

fn contains(line: &[u8], needle: &[u8]) -> bool {
    line.windows(needle.len()).any(|window| window == needle)
}

fn local_date(timestamp: &str) -> Option<NaiveDate> {
    chrono::DateTime::parse_from_rfc3339(timestamp)
        .ok()
        .map(|time| time.with_timezone(&Local).date_naive())
}

fn shell_tags(text: &str) -> Vec<Tag> {
    let traits = command::classify(text);
    let mut tags = vec![(Kind::Command, String::new())];
    if traits.git_commit {
        tags.push((Kind::GitCommit, String::new()));
    }
    if traits.build_test {
        tags.push((Kind::BuildTest, String::new()));
    }
    tags
}

/// `mcp__<server>__<tool>`；其他工具名没有标签。
fn mcp_tags(tool: &str) -> Vec<Tag> {
    tool.strip_prefix("mcp__")
        .and_then(|rest| rest.split_once("__"))
        .filter(|(server, _)| !server.is_empty())
        .map(|(server, _)| vec![(Kind::Mcp, server_name(server))])
        .unwrap_or_default()
}

/// 工具名里的服务名只能有字母、数字、`_` 和 `-`，结构化项里的是原名，统一成前者。
fn server_name(server: &str) -> String {
    server
        .trim_end_matches('_')
        .chars()
        .take(MAX_NAME_CHARS)
        .map(|c| match c {
            c if c.is_ascii_alphanumeric() || c == '-' => c,
            _ => '_',
        })
        .collect()
}

/// Skill 名是模型写的，不像名字的（带空白或过长）只计次数，不存内容。
fn skill_tags(skill: &str) -> Vec<Tag> {
    let name = skill.trim().trim_start_matches('/');
    let valid = name.chars().count() <= MAX_NAME_CHARS && !name.contains(char::is_whitespace);
    let name = if valid { name } else { "" };
    vec![(Kind::Skill, name.to_string())]
}

/// 宽松的字符串字段：没有转义时借用行缓冲；数组取第一段文本；其他形状当作空，
/// 不让整行解析失败。
#[derive(Default)]
struct Text<'a>(Option<Cow<'a, str>>);

impl Text<'_> {
    fn as_str(&self) -> &str {
        self.0.as_deref().unwrap_or_default()
    }
}

impl<'de: 'a, 'a> Deserialize<'de> for Text<'a> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct TextVisitor;
        impl<'de> Visitor<'de> for TextVisitor {
            type Value = Text<'de>;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("any value")
            }
            fn visit_borrowed_str<E: de::Error>(self, v: &'de str) -> Result<Self::Value, E> {
                Ok(Text(Some(Cow::Borrowed(v))))
            }
            fn visit_str<E: de::Error>(self, v: &str) -> Result<Self::Value, E> {
                Ok(Text(Some(Cow::Owned(v.to_owned()))))
            }
            fn visit_bool<E: de::Error>(self, _: bool) -> Result<Self::Value, E> {
                Ok(Text(None))
            }
            fn visit_i64<E: de::Error>(self, _: i64) -> Result<Self::Value, E> {
                Ok(Text(None))
            }
            fn visit_u64<E: de::Error>(self, _: u64) -> Result<Self::Value, E> {
                Ok(Text(None))
            }
            fn visit_f64<E: de::Error>(self, _: f64) -> Result<Self::Value, E> {
                Ok(Text(None))
            }
            fn visit_unit<E: de::Error>(self) -> Result<Self::Value, E> {
                Ok(Text(None))
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
                let mut first = None;
                while let Some(Text(text)) = seq.next_element()? {
                    first = first.or(text);
                }
                Ok(Text(first))
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let mut found = None;
                while let Some(key) = map.next_key::<Cow<'de, str>>()? {
                    if key == "text" {
                        found = map.next_value::<Text<'de>>()?.0;
                    } else {
                        map.next_value::<IgnoredAny>()?;
                    }
                }
                Ok(Text(found))
            }
        }
        deserializer.deserialize_any(TextVisitor)
    }
}

// ─── 扫描 ────────────────────────────────────────────────────────────────

type ParseLine = fn(&[u8], &mut ScanState);

/// 一种应用的日志：读哪些文件、怎么解析一行。
struct Source {
    app: AppType,
    files: Vec<PathBuf>,
    parse: ParseLine,
}

struct Cursor {
    modified: i64,
    size: i64,
    offset: u64,
    fingerprint: i64,
    state: Option<String>,
}

/// 扫描新写入的会话日志。调用方必须持有
/// [`session_sync_mutex`](crate::services::session_usage::session_sync_mutex)。
/// 失败只记日志：这里的问题不能让用量同步看起来失败。
pub(crate) fn sync(db: &Database) {
    let mut sources = Vec::new();
    if Feature::Usage.enabled_for(&AppType::Claude) {
        sources.push(Source {
            app: AppType::Claude,
            files: claude_files(&crate::config::get_claude_config_dir().join("projects")),
            parse: claude::process_line,
        });
    }
    if Feature::Usage.enabled_for(&AppType::Codex) {
        sources.push(Source {
            app: AppType::Codex,
            files: codex_files(&crate::codex_config::get_codex_config_dir()),
            parse: codex::process_line,
        });
    }
    SCANNING.store(true, Ordering::Release);
    let scanned = scan_sources(db, &sources);
    SCANNING.store(false, Ordering::Release);
    if let Err(error) = scanned {
        log::warn!("[AGENT-ACTIVITY] 活动扫描失败: {error}");
    }
    // 每轮都发：扫描期间打开的年度报告靠它知道可以重新取数了
    crate::usage_events::notify_agent_activity_scanned();
}

fn scan_sources(db: &Database, sources: &[Source]) -> Result<(), AppError> {
    let started = Instant::now();
    let cursors = load_cursors(db)?;
    std::thread::scope(|scope| {
        let workers: Vec<_> = sources
            .iter()
            .map(|source| {
                let cursors = &cursors;
                scope.spawn(move || {
                    let (mut read, mut failed) = (0, 0);
                    for path in &source.files {
                        match scan_file(db, source, path, cursors) {
                            Ok(true) => read += 1,
                            Ok(false) => {}
                            Err(error) => {
                                failed += 1;
                                log::debug!("[AGENT-ACTIVITY] 会话日志读取失败: {error}");
                            }
                        }
                    }
                    (read, failed)
                })
            })
            .collect();
        for (source, worker) in sources.iter().zip(workers) {
            let app = source.app.as_str();
            match worker.join() {
                Ok((0, 0)) => {}
                Ok((read, failed)) => log::info!(
                    "[AGENT-ACTIVITY] {app}: 读取 {read} 个文件，失败 {failed} 个，已用 {} ms",
                    started.elapsed().as_millis()
                ),
                Err(_) => log::warn!("[AGENT-ACTIVITY] {app} 扫描线程异常退出"),
            }
        }
    });
    Ok(())
}

fn load_cursors(db: &Database) -> Result<HashMap<String, Cursor>, AppError> {
    let conn = lock_conn!(db.conn);
    let mut stmt = conn.prepare(
        "SELECT file_path, last_modified, file_size, byte_offset, tail_fingerprint, parser_state
         FROM agent_activity_sync",
    )?;
    let rows = stmt.query_map([], |row| {
        Ok((
            row.get(0)?,
            Cursor {
                modified: row.get(1)?,
                size: row.get(2)?,
                offset: row.get::<_, i64>(3)?.max(0) as u64,
                fingerprint: row.get(4)?,
                state: row.get(5)?,
            },
        ))
    })?;
    Ok(rows.collect::<Result<_, _>>()?)
}

/// 读一个文件里新写完的行。没有变化时返回 `false`。
fn scan_file(
    db: &Database,
    source: &Source,
    path: &Path,
    cursors: &HashMap<String, Cursor>,
) -> Result<bool, AppError> {
    let io = |error: std::io::Error| AppError::Message(error.to_string());
    let mut file = File::open(path).map_err(io)?;
    let metadata = file.metadata().map_err(io)?;
    let modified = metadata
        .modified()
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |elapsed| elapsed.as_nanos() as i64);
    let size = metadata.len();
    let compressed = codex_rollout_file::is_compressed(path);

    // Codex 压缩旧会话时改名并保留修改时间，游标仍按原名记
    let file_path = codex_rollout_file::logical_path(path);
    let file_path = file_path.to_string_lossy();
    let cursor = cursors.get(file_path.as_ref());
    if cursor.is_some_and(|c| c.modified == modified && (compressed || c.size == size as i64)) {
        return Ok(false);
    }

    // 截断、改写和压缩过的文件从头读：已登记的调用不会重复计数
    let mut state = ScanState::default();
    let mut offset = 0;
    if let Some(cursor) = cursor.filter(|c| !compressed && c.offset <= size) {
        if fingerprint_before(&mut file, cursor.offset).map_err(io)? == cursor.fingerprint {
            offset = cursor.offset;
            state = cursor
                .state
                .as_deref()
                .and_then(|state| serde_json::from_str(state).ok())
                .unwrap_or_default();
        }
    }
    file.seek(SeekFrom::Start(offset)).map_err(io)?;

    let mut reader = codex_rollout_file::reader_from_file(path, file).map_err(io)?;
    let mut line = Vec::new();
    loop {
        line.clear();
        let read = reader.read_until(b'\n', &mut line).map_err(io)?;
        // 没写完的半行留到下次
        let finished = !line.ends_with(b"\n");
        if !finished {
            offset += read as u64;
            (source.parse)(&line, &mut state);
            if state.events.len() < COMMIT_BATCH {
                continue;
            }
        }
        let fingerprint = if compressed {
            0
        } else {
            let mut file = File::open(path).map_err(io)?;
            fingerprint_before(&mut file, offset).map_err(io)?
        };
        // 中途提交的游标不盖修改时间，这次没读完下次还会接着读
        let stamp = if finished { modified } else { -1 };
        commit(
            db,
            &source.app,
            &file_path,
            Cursor {
                modified: stamp,
                size: size as i64,
                offset,
                fingerprint,
                state: None,
            },
            &mut state,
        )?;
        if finished {
            return Ok(true);
        }
    }
}

/// 游标前一小段内容的指纹。
fn fingerprint_before(file: &mut File, offset: u64) -> std::io::Result<i64> {
    let len = offset.min(FINGERPRINT_BYTES);
    let mut tail = vec![0; len as usize];
    file.seek(SeekFrom::Start(offset - len))?;
    file.read_exact(&mut tail)?;
    Ok(first_i64(&Sha256::digest(&tail)))
}

/// 计数和游标在同一事务里提交。
fn commit(
    db: &Database,
    app: &AppType,
    file_path: &str,
    cursor: Cursor,
    state: &mut ScanState,
) -> Result<(), AppError> {
    let events = std::mem::take(&mut state.events);
    let parser_state = serde_json::to_string(&state)
        .map_err(|error| AppError::Message(format!("活动扫描状态序列化失败: {error}")))?;

    let conn = lock_conn!(db.conn);
    let tx = conn.unchecked_transaction()?;
    let mut counts: HashMap<(NaiveDate, &Tag), [i64; 3]> = HashMap::new();
    {
        let mut register =
            tx.prepare_cached("INSERT OR IGNORE INTO agent_activity_seen (call_key) VALUES (?1)")?;
        for event in &events {
            if register.execute([event.seen])? == 0 {
                continue;
            }
            for tag in &event.tags {
                let count = counts.entry((event.date, tag)).or_default();
                match event.outcome {
                    None => count[0] += 1,
                    Some(true) => count[1] += 1,
                    Some(false) => count[2] += 1,
                }
            }
        }
        let mut add = tx.prepare_cached(
            "INSERT INTO agent_activity_daily
                (date, app_type, kind, name, total, succeeded, failed)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
             ON CONFLICT (date, app_type, kind, name) DO UPDATE SET
                total = total + excluded.total,
                succeeded = succeeded + excluded.succeeded,
                failed = failed + excluded.failed",
        )?;
        for ((date, (kind, name)), [total, succeeded, failed]) in &counts {
            add.execute(params![
                date.to_string(),
                app.as_str(),
                kind.as_str(),
                name,
                total,
                succeeded,
                failed
            ])?;
        }
        tx.prepare_cached(
            "INSERT OR REPLACE INTO agent_activity_sync
                (file_path, last_modified, file_size, byte_offset, tail_fingerprint, parser_state)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        )?
        .execute(params![
            file_path,
            cursor.modified,
            cursor.size,
            cursor.offset as i64,
            cursor.fingerprint,
            parser_state
        ])?;
    }
    tx.commit()?;
    Ok(())
}

// ─── 日志文件 ─────────────────────────────────────────────────────────────

/// 主会话、子代理和 Workflow 子代理的日志，目录层级与用量同步相同：
/// `项目/*.jsonl`、`项目/会话/subagents/*.jsonl`、`项目/会话/subagents/workflows/wf_*/*.jsonl`。
fn claude_files(projects: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    for project in children(projects) {
        for entry in children(&project) {
            if is_jsonl(&entry) {
                files.push(entry);
                continue;
            }
            let subagents = entry.join("subagents");
            files.extend(
                children(&subagents)
                    .into_iter()
                    .filter(|path| is_jsonl(path)),
            );
            for workflow in children(&subagents.join("workflows")) {
                files.extend(
                    children(&workflow)
                        .into_iter()
                        .filter(|path| is_jsonl(path)),
                );
            }
        }
    }
    files
}

fn is_jsonl(path: &Path) -> bool {
    path.extension()
        .is_some_and(|extension| extension == "jsonl")
}

/// 按文件名（含创建时间）排序，父会话总在从它分叉的会话之前：分叉抄进的调用会改写时间，
/// 先读父会话日期才对。
fn codex_files(codex_dir: &Path) -> Vec<PathBuf> {
    fn collect(dir: &Path, depth: u8, files: &mut Vec<PathBuf>) {
        for path in children(dir) {
            if codex_rollout_file::is_rollout_file(&path) {
                files.push(path);
            } else if depth > 0 {
                collect(&path, depth - 1, files);
            }
        }
    }
    let mut files = Vec::new();
    // sessions/YYYY/MM/DD/*.jsonl
    collect(&codex_dir.join("sessions"), 3, &mut files);
    collect(&codex_dir.join("archived_sessions"), 0, &mut files);
    files.sort_by(|a, b| a.file_name().cmp(&b.file_name()));
    codex_rollout_file::dedupe_siblings(files)
}

/// 目录下的条目；不是目录或读不了时为空。
fn children(dir: &Path) -> Vec<PathBuf> {
    fs::read_dir(dir)
        .map(|entries| entries.flatten().map(|entry| entry.path()).collect())
        .unwrap_or_default()
}

// ─── 查询 ────────────────────────────────────────────────────────────────

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AgentActivityTotal {
    pub kind: &'static str,
    /// 含成败未知的，所以可能大于 `succeeded + failed`
    pub total: i64,
    pub succeeded: i64,
    pub failed: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentActivitySummary {
    /// 查询范围内最早有记录的本地日期 `YYYY-MM-DD`；没有时为 `None`
    pub from: Option<String>,
    /// 固定 6 类，没有记录的为 0
    pub totals: Vec<AgentActivityTotal>,
    pub mcp_servers: i64,
    pub mcp_total: i64,
    /// 用过的 Skill 种数，从没成功过的（例如名字写错）不算
    pub skills: i64,
    pub skills_used_once_or_twice: i64,
    /// 扫描还在进行，上面的次数不完整
    pub scanning: bool,
}

impl Database {
    /// 活动汇总。参数是秒级时间戳，按本机时区取整天，起止两天都包含。
    pub fn get_agent_activity_summary(
        &self,
        start_date: Option<i64>,
        end_date: Option<i64>,
    ) -> Result<AgentActivitySummary, AppError> {
        let day = |timestamp: Option<i64>, open: &str| match timestamp {
            None => Ok(open.to_string()),
            Some(timestamp) => Local
                .timestamp_opt(timestamp, 0)
                .single()
                .map(|time| time.date_naive().to_string())
                .ok_or_else(|| AppError::InvalidInput(format!("无效的时间戳: {timestamp}"))),
        };
        let range = [day(start_date, "0000-00-00")?, day(end_date, "9999-99-99")?];

        let conn = lock_conn!(self.conn);
        let from = conn.query_row(
            "SELECT MIN(date) FROM agent_activity_daily WHERE date BETWEEN ?1 AND ?2",
            params![range[0], range[1]],
            |row| row.get(0),
        )?;

        let mut totals = Vec::with_capacity(Kind::ALL.len());
        let mut stmt = conn.prepare(
            "SELECT COALESCE(SUM(total), 0), COALESCE(SUM(succeeded), 0), COALESCE(SUM(failed), 0)
             FROM agent_activity_daily WHERE date BETWEEN ?1 AND ?2 AND kind = ?3",
        )?;
        for kind in Kind::ALL {
            let kind = kind.as_str();
            totals.push(stmt.query_row(params![range[0], range[1], kind], |row| {
                Ok(AgentActivityTotal {
                    kind,
                    total: row.get(0)?,
                    succeeded: row.get(1)?,
                    failed: row.get(2)?,
                })
            })?);
        }

        let (mcp_servers, mcp_total, skills, skills_used_once_or_twice) = conn.query_row(
            "SELECT COUNT(CASE WHEN kind = 'mcp' AND name <> '' THEN 1 END),
                    COALESCE(SUM(CASE WHEN kind = 'mcp' THEN uses END), 0),
                    COUNT(CASE WHEN kind = 'skill' AND name <> '' AND uses > failures THEN 1 END),
                    COUNT(CASE WHEN kind = 'skill' AND name <> '' AND uses > failures
                                AND uses <= 2 THEN 1 END)
             FROM (SELECT kind, name, SUM(total) AS uses, SUM(failed) AS failures
                   FROM agent_activity_daily
                   WHERE date BETWEEN ?1 AND ?2 AND kind IN ('mcp', 'skill')
                   GROUP BY kind, name)",
            params![range[0], range[1]],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )?;

        Ok(AgentActivitySummary {
            from,
            totals,
            mcp_servers,
            mcp_total,
            skills,
            skills_used_once_or_twice,
            scanning: SCANNING.load(Ordering::Acquire),
        })
    }
}

#[cfg(test)]
mod tests;
