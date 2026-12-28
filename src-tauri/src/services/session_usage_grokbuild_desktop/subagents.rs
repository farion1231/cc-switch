//! 从桌面端后台进程的日志里补子代理的用量。
//!
//! 子代理不触发 `stop`，但用订阅跑的每次模型调用，`~/.grok/agent-host-daemon/daemon.log` 里都有
//! 一行 token（3.36.4 真机对账：主对话那几行之和与 hook 记到的完全相等）。自带 Key 的对话由服务器
//! 跑，没有这种行。这是调试日志，格式变了就读不出来，只是退回「没有子代理用量」。
//!
//! 用到的行（按出现顺序）：
//! - `Selected Agent Host turn runtime {…}`：一轮开始，有对话和轮的编号。子代理的这一行多带一个
//!   从主对话继承来的 `loop`。
//! - `RunInference invocation=<轮>-<步>-…`：这一轮开始一次模型调用。
//! - `Setting token details for client token ring … inputTokens: …`：一次调用的 token，**没有编号**。
//! - `Turn terminal blob reads {…}`：一轮结束。
//!
//! token 行没有编号，只能看当时有哪些调用在进行：全是子代理才记，掺着主对话就跳过（主对话由 hook
//! 记，算进来就重复了）。所以同时跑几个对话时会少记，但不会多记。
//!
//! 每个子代理的一轮攒成一条，去重键和 hook 的相同：认错了、或者以后子代理也触发 `stop`，
//! 同一轮都只入一次库。

use super::{insert_turn, is_id, Turn};
use crate::database::{lock_conn, Database};
use crate::error::AppError;
use crate::services::session_usage::{
    metadata_modified_nanos, update_byte_sync_state, SessionSyncResult,
};
use rusqlite::OptionalExtension;
use serde::Deserialize;
use std::collections::HashMap;
use std::fs;
use std::io::{BufRead, BufReader, ErrorKind, Seek, SeekFrom};
use std::path::Path;

/// 这么久没动静的一轮当作已经断了，否则游标永远停在它前面。
const STALE_TURN_SECS: i64 = 3600;

/// 读上次游标之后的日志。`enabled` 为假时丢掉游标：重新打开后从那一刻算起，和 hook 一致。
pub(super) fn sync_log(
    db: &Database,
    path: &Path,
    enabled: bool,
) -> Result<SessionSyncResult, AppError> {
    let mut result = SessionSyncResult::default();
    let key = path.to_string_lossy();
    if !enabled {
        lock_conn!(db.conn).execute("DELETE FROM session_log_sync WHERE file_path = ?1", [&key])?;
        return Ok(result);
    }
    let mut file = match fs::File::open(path) {
        Ok(file) => file,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(result),
        Err(e) => return Err(AppError::io(path, e)),
    };
    let meta = file.metadata().map_err(|e| AppError::io(path, e))?;
    let modified = metadata_modified_nanos(&meta);
    let cursor: Option<i64> = lock_conn!(db.conn)
        .query_row(
            "SELECT last_byte_offset FROM session_log_sync WHERE file_path = ?1",
            [&key],
            |row| row.get(0),
        )
        .optional()?;
    let start = match cursor.and_then(|at| u64::try_from(at).ok()) {
        None => {
            return update_byte_sync_state(db, &key, modified, meta.len() as i64).map(|()| result)
        }
        Some(at) if at == meta.len() => return Ok(result),
        // 比上次短：换了新文件
        Some(at) if at > meta.len() => 0,
        Some(at) => at,
    };

    result.files_scanned = 1;
    file.seek(SeekFrom::Start(start))
        .map_err(|e| AppError::io(path, e))?;
    let mut reader = BufReader::new(file);
    let mut scan = Scan::default();
    let (mut offset, mut idle_at) = (start, start);
    let mut line = Vec::new();
    loop {
        line.clear();
        let read = reader
            .read_until(b'\n', &mut line)
            .map_err(|e| AppError::io(path, e))?;
        // 没有换行的最后一行还没写完，下次再读
        if read == 0 || line.last() != Some(&b'\n') {
            break;
        }
        offset += read as u64;
        scan.line(&String::from_utf8_lossy(&line));
        if scan.active.is_empty() {
            idle_at = offset;
        }
    }

    {
        let mut conn = lock_conn!(db.conn);
        let tx = conn.transaction()?;
        for turn in &scan.finished {
            if insert_turn(&tx, turn)? {
                result.imported += 1;
            } else {
                result.skipped += 1;
            }
        }
        tx.commit()?;
    }
    update_byte_sync_state(db, &key, modified, idle_at as i64)?;
    Ok(result)
}

#[derive(Default)]
struct Scan {
    /// 正在进行的轮次。
    active: HashMap<String, Active>,
    /// 进行中的调用里，已经有这么多次出过 token 行、但分不清是谁的。
    unassigned: usize,
    /// 最近一个时间戳（有的行不带时间）。
    now: i64,
    finished: Vec<Turn>,
}

#[derive(Default)]
struct Active {
    /// 子代理才有；`None` 是主对话，或者没见到开头、不知道是谁。
    child: Option<Turn>,
    /// 模型调用已开始、还没见到它的 token 行。值是开始的先后。
    calling: Option<u64>,
    order: u64,
    last_seen: i64,
    model_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TurnStart {
    conversation_id: String,
    #[serde(rename = "generationUUID")]
    generation_id: String,
    #[serde(default)]
    model_id: String,
    #[serde(rename = "loop")]
    parent_loop: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TurnEnd {
    turn_id: String,
}

impl Scan {
    fn line(&mut self, line: &str) {
        if let Some(at) = line
            .split(' ')
            .next()
            .filter(|word| word.len() >= 20)
            .and_then(|word| chrono::DateTime::parse_from_rfc3339(word).ok())
        {
            self.now = at.timestamp();
            self.drop_stale();
        }
        if line.contains("host descriptor written") {
            // 后台进程重启了
            self.active.clear();
            self.unassigned = 0;
        } else if line.contains("Selected Agent Host turn runtime") {
            if let Some(start) = json_in::<TurnStart>(line) {
                self.start(start);
            }
        } else if let Some((_, rest)) = line.split_once("RunInference invocation=") {
            // 编号是 UUID，后面接 `-步-随机串`
            if let Some(id) = rest.get(..36) {
                self.call(id);
            }
        } else if line.contains("Setting token details for client token ring") {
            self.tokens(line);
        } else if line.contains("Turn terminal blob reads") {
            if let Some(end) = json_in::<TurnEnd>(line) {
                self.end(&end.turn_id);
            }
        }
    }

    fn start(&mut self, start: TurnStart) {
        if !is_id(&start.conversation_id) || !is_id(&start.generation_id) {
            return;
        }
        let child = start.parent_loop.is_some().then(|| Turn {
            conversation_id: start.conversation_id,
            generation_id: start.generation_id.clone(),
            loop_count: 0,
            model: None,
            reasoning_effort: None,
            status: None,
            input_tokens: 0,
            output_tokens: 0,
            cache_read_tokens: 0,
            cache_write_tokens: 0,
            at: self.now,
        });
        self.active.insert(
            start.generation_id,
            Active {
                child,
                last_seen: self.now,
                model_id: start.model_id,
                ..Active::default()
            },
        );
    }

    fn call(&mut self, id: &str) {
        let order = self.active.values().map(|a| a.order).max().unwrap_or(0) + 1;
        let now = self.now;
        let turn = self.active.entry(id.to_string()).or_default();
        // 又开始一次，说明上一次已经出过 token 行，是分不清的那些里的一次
        let had_pending = turn.calling.replace(order).is_some();
        turn.order = order;
        turn.last_seen = now;
        if had_pending {
            self.unassigned = self.unassigned.saturating_sub(1);
        }
    }

    fn tokens(&mut self, line: &str) {
        let mut calling: Vec<&mut Active> = self
            .active
            .values_mut()
            .filter(|turn| turn.calling.is_some())
            .collect();
        let count = calling.len();
        // 几个子代理一起跑时不管是哪个的，都记给最早开始的那个，合计是对的
        calling.sort_by_key(|turn| turn.calling);
        if count > 0 && calling.iter().all(|turn| turn.child.is_some()) {
            let Active {
                child: Some(turn),
                model_id,
                ..
            } = &mut *calling[0]
            else {
                return;
            };
            let number = |key| field(line, key).and_then(|v| v.parse::<u64>().ok());
            if let (Some(input), Some(output)) = (number("inputTokens"), number("outputTokens")) {
                turn.input_tokens += input;
                turn.output_tokens += output;
                turn.cache_read_tokens += number("cacheReadTokens").unwrap_or(0);
                turn.cache_write_tokens += number("cacheWriteTokens").unwrap_or(0);
                if let Some(model) = field(line, "modelName") {
                    // `grok-4.7-high` 比 `grok-4.7` 多出来的是推理强度
                    turn.reasoning_effort = model_id
                        .strip_prefix(model)
                        .and_then(|rest| rest.strip_prefix('-'))
                        .map(str::to_string);
                    turn.model = Some(model.to_string());
                }
            }
        }
        self.unassigned += 1;
        // 进行中的都出过了
        if self.unassigned >= count {
            calling.into_iter().for_each(|turn| turn.calling = None);
            self.unassigned = 0;
        }
    }

    fn end(&mut self, id: &str) {
        let Some(turn) = self.active.remove(id) else {
            return;
        };
        if turn.calling.is_some() {
            self.unassigned = self.unassigned.saturating_sub(1);
        }
        if let Some(mut child) = turn.child {
            if child.input_tokens > 0 || child.output_tokens > 0 {
                child.at = self.now;
                self.finished.push(child);
            }
        }
    }

    fn drop_stale(&mut self) {
        let stale: Vec<String> = self
            .active
            .iter()
            .filter(|(_, turn)| self.now - turn.last_seen > STALE_TURN_SECS)
            .map(|(id, _)| id.clone())
            .collect();
        stale.iter().for_each(|id| self.end(id));
    }
}

/// 行里从第一个 `{` 开始的 JSON。
fn json_in<T: serde::de::DeserializeOwned>(line: &str) -> Option<T> {
    serde_json::from_str(line[line.find('{')?..].trim_end()).ok()
}

/// 取 `key: 123` 或 `key: "abc"` 的值（日志自己的写法，不是 JSON）。
fn field<'a>(line: &'a str, key: &str) -> Option<&'a str> {
    let rest = line.split_once(&format!("{key}: "))?.1;
    match rest.strip_prefix('"') {
        Some(text) => text.split('"').next(),
        None => rest.split([',', '}', ' ']).next(),
    }
}

#[cfg(test)]
mod tests;
