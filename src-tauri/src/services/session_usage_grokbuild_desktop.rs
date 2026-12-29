//! 导入 Grok Build Desktop 的用量。
//!
//! 桌面端没有 `usage.json`，每轮的 token 只在 `stop` hook 里给出来（2026-12 的 3.36.4）。
//! [`crate::grok_desktop_usage`] 装的脚本把它们逐行追加到
//! `~/.cc-switch/hooks/grok-desktop-usage.jsonl`，这里读出来入库。官方模型和自带 Key 的对话都有。
//!
//! 口径（3.36.4 真机核对）：
//! - 一行是一轮里各次模型调用的合计，`input_tokens` 已含缓存读写（`TOTAL`）。
//! - 不含子代理：子代理没有自己的 `stop`，主轮的数字里也没有它。用订阅跑的从日志里补，见 [`subagents`]。
//! - 别的 hook 让桌面端在同一轮里续聊时，每次 `stop` 的 token 从零重算、`loop_count` 递增，
//!   所以它是去重键的一部分。
//! - 不看接管守卫：桌面端的请求由 Grok 的服务器代发，不经过本机路由。
//!
//! 文件不留着增长：先改名认领再读，下一轮同步时删掉（见 [`sync_dir`]）。

use crate::database::{lock_conn, Database};
use crate::error::AppError;
use crate::proxy::usage::parser::TokenUsage;
use crate::services::{
    session_usage::{cost_columns, SessionSyncResult},
    sql_helpers::INPUT_TOKEN_SEMANTICS_TOTAL,
    usage_stats::find_model_pricing,
};
use rust_decimal::Decimal;
use serde::Deserialize;
use std::{fs, io, path::Path, time::Duration};

mod subagents;

const DATA_SOURCE: &str = "grok_desktop_session";
/// 脚本写的文件；名字在 `record.sh` / `record.ps1` 里也写着。
const QUEUE_FILE: &str = "grok-desktop-usage.jsonl";
/// 认领后的名字。
const CLAIMED_FILE: &str = "grok-desktop-usage.importing.jsonl";
/// 认领时可能正有脚本握着旧文件要写。最后一次写入过了这么久才删。
const QUIET_BEFORE_DELETE: Duration = Duration::from_secs(5);

pub(crate) fn sync_grok_desktop_usage(db: &Database) -> Result<SessionSyncResult, AppError> {
    let mut result = sync_dir(db, &crate::grok_desktop_usage::data_dir())?;
    result.merge(subagents::sync_log(
        db,
        &crate::grok_config::get_grok_config_dir().join("agent-host-daemon/daemon.log"),
        crate::settings::get_settings().grok_desktop_usage,
    )?);
    Ok(result)
}

/// 上一轮认领的文件再读一遍（补上认领那一刻才写进来的行，已入库的由回执挡住）后删掉，
/// 然后认领新的。
fn sync_dir(db: &Database, dir: &Path) -> Result<SessionSyncResult, AppError> {
    let queue = dir.join(QUEUE_FILE);
    let claimed = dir.join(CLAIMED_FILE);
    let mut result = SessionSyncResult::default();
    if claimed.exists() {
        let quiet = fs::metadata(&claimed)
            .and_then(|meta| meta.modified())
            .is_ok_and(|at| at.elapsed().is_ok_and(|age| age >= QUIET_BEFORE_DELETE));
        result.merge(import_file(db, &claimed)?);
        if !quiet {
            return Ok(result);
        }
        fs::remove_file(&claimed).map_err(|e| AppError::io(&claimed, e))?;
    }
    match fs::rename(&queue, &claimed) {
        Ok(()) => result.merge(import_file(db, &claimed)?),
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(AppError::io(&queue, e)),
    }
    Ok(result)
}

#[derive(Debug, Deserialize)]
struct Turn {
    conversation_id: String,
    generation_id: String,
    #[serde(default)]
    loop_count: u64,
    #[serde(default)]
    model: Option<String>,
    #[serde(default)]
    reasoning_effort: Option<String>,
    #[serde(default)]
    status: Option<String>,
    input_tokens: u64,
    output_tokens: u64,
    #[serde(default)]
    cache_read_tokens: u64,
    #[serde(default)]
    cache_write_tokens: u64,
    at: i64,
}

/// 编号会拼进路径和去重键。
fn is_id(id: &str) -> bool {
    !id.is_empty()
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
}

fn parse_turn(line: &str) -> Option<Turn> {
    let turn: Turn = serde_json::from_str(line).ok()?;
    let empty = turn.input_tokens == 0 && turn.output_tokens == 0;
    (is_id(&turn.conversation_id) && is_id(&turn.generation_id) && !empty).then_some(turn)
}

fn import_file(db: &Database, path: &Path) -> Result<SessionSyncResult, AppError> {
    let bytes = fs::read(path).map_err(|e| AppError::io(path, e))?;
    let text = String::from_utf8_lossy(&bytes);
    let mut result = SessionSyncResult {
        files_scanned: 1,
        ..Default::default()
    };
    let mut conn = lock_conn!(db.conn);
    let tx = conn.transaction()?;
    for turn in text.lines().filter_map(parse_turn) {
        if insert_turn(&tx, &turn)? {
            result.imported += 1;
        } else {
            result.skipped += 1;
        }
    }
    tx.commit()?;
    Ok(result)
}

fn insert_turn(conn: &rusqlite::Connection, turn: &Turn) -> Result<bool, AppError> {
    let session_id = &turn.conversation_id;
    if crate::services::session_usage_grokbuild::host_session_has_usage_file(session_id) {
        return Ok(false);
    }
    let request_id = format!(
        "grok_desktop:{session_id}:{}:{}",
        turn.generation_id, turn.loop_count
    );
    let is_new = conn.execute(
        "INSERT OR IGNORE INTO session_usage_dedup (data_source, request_id, semantic_id, has_entry_id)
         VALUES (?1, ?2, ?2, 1)",
        [DATA_SOURCE, &request_id],
    )? > 0;
    if !is_new {
        return Ok(false);
    }

    let non_empty = |value: &Option<String>| {
        let value = value.as_deref().map(str::trim)?;
        (!value.is_empty()).then(|| value.to_string())
    };
    let model = non_empty(&turn.model).unwrap_or_else(|| "unknown".to_string());
    let clamp = |n: u64| n.min(u64::from(u32::MAX)) as u32;
    let usage = TokenUsage {
        input_tokens: clamp(turn.input_tokens),
        output_tokens: clamp(turn.output_tokens),
        cache_read_tokens: clamp(turn.cache_read_tokens),
        cache_creation_tokens: clamp(turn.cache_write_tokens),
        cache_creation_1h_tokens: 0,
        model: Some(model.clone()),
        message_id: None,
    };
    let costs = cost_columns(
        "grokbuild",
        &usage,
        find_model_pricing(conn, &model).as_ref(),
        Decimal::ONE,
    );
    // 用户自己停下的（aborted）不算失败
    let failed = turn.status.as_deref() == Some("error");
    conn.execute(
        "INSERT OR IGNORE INTO proxy_request_logs (
            request_id, provider_id, app_type, model, request_model,
            input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
            input_cost_usd, output_cost_usd, cache_read_cost_usd, cache_creation_cost_usd, total_cost_usd,
            latency_ms, status_code, session_id, provider_type, is_streaming, cost_multiplier,
            created_at, data_source, input_token_semantics, reasoning_effort
        ) VALUES (?1, '_grok_desktop_session', 'grokbuild', ?2, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11,
                  0, ?12, ?13, ?14, 1, '1', ?15, ?14, ?16, ?17)",
        rusqlite::params![
            request_id,
            model,
            usage.input_tokens,
            usage.output_tokens,
            usage.cache_read_tokens,
            usage.cache_creation_tokens,
            costs[0],
            costs[1],
            costs[2],
            costs[3],
            costs[4],
            if failed { 500 } else { 200 },
            session_id,
            DATA_SOURCE,
            turn.at,
            INPUT_TOKEN_SEMANTICS_TOTAL,
            non_empty(&turn.reasoning_effort),
        ],
    )?;
    Database::apply_session_peak_pricing(conn, &request_id, &model, None, None)?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::SystemTime;

    const NOW: i64 = 1_798_000_000;

    fn line(generation: &str, loop_count: u64, model: &str, tokens: [u64; 4]) -> String {
        serde_json::json!({
            "conversation_id": "c-1", "generation_id": generation, "loop_count": loop_count,
            "model": model, "status": "completed", "reasoning_effort": "high",
            "input_tokens": tokens[0], "output_tokens": tokens[1],
            "cache_read_tokens": tokens[2], "cache_write_tokens": tokens[3], "at": NOW
        })
        .to_string()
    }

    fn append(dir: &Path, lines: &[String]) {
        use std::io::Write;
        let mut file = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(dir.join(QUEUE_FILE))
            .unwrap();
        for line in lines {
            writeln!(file, "{line}").unwrap();
        }
    }

    /// 让认领的文件看起来早就写完了。
    fn age_claimed(dir: &Path) {
        fs::OpenOptions::new()
            .append(true)
            .open(dir.join(CLAIMED_FILE))
            .unwrap()
            .set_modified(SystemTime::now() - Duration::from_secs(60))
            .unwrap();
    }

    fn count(db: &Database) -> i64 {
        let conn = db.conn.lock().unwrap();
        conn.query_row(
            "SELECT COUNT(*) FROM proxy_request_logs WHERE data_source = 'grok_desktop_session'",
            [],
            |row| row.get(0),
        )
        .unwrap()
    }

    #[test]
    fn imports_a_turn_with_cached_input_and_cost() {
        let dir = tempfile::tempdir().unwrap();
        let db = Database::memory().unwrap();
        db.conn
            .lock()
            .unwrap()
            .execute(
                "INSERT OR REPLACE INTO model_pricing (model_id, display_name, input_cost_per_million, output_cost_per_million, cache_read_cost_per_million, cache_creation_cost_per_million)
                 VALUES ('desktop-test-model', 'T', '2', '6', '0.5', '0')",
                [],
            )
            .unwrap();
        append(
            dir.path(),
            &[line(
                "g-1",
                0,
                "desktop-test-model",
                [3_000_000, 1_000_000, 1_000_000, 0],
            )],
        );
        assert_eq!(sync_dir(&db, dir.path()).unwrap().imported, 1);

        let stats = db
            .get_provider_stats(None, None, Some("grokbuild"), None, None)
            .unwrap();
        assert_eq!(stats.len(), 1);
        assert_eq!(stats[0].provider_name, "Grok Build Desktop");
        // 新输入 200 万 + 缓存 100 万 + 输出 100 万，缓存不重复算
        assert_eq!(stats[0].total_tokens, 4_000_000);
        let (cost, effort, status, created_at): (String, String, i64, i64) = db
            .conn
            .lock()
            .unwrap()
            .query_row(
                "SELECT total_cost_usd, reasoning_effort, status_code, created_at FROM proxy_request_logs",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )
            .unwrap();
        assert_eq!(cost.parse::<Decimal>().unwrap(), Decimal::new(105, 1));
        assert_eq!((effort.as_str(), status, created_at), ("high", 200, NOW));
    }

    #[test]
    fn never_loses_or_repeats_a_turn_while_emptying_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let db = Database::memory().unwrap();
        append(dir.path(), &[line("g-1", 0, "m", [10, 1, 0, 0])]);
        assert_eq!(sync_dir(&db, dir.path()).unwrap().imported, 1);

        // 认领那一刻还握着旧文件的脚本，写进了已认领的文件；新的一轮写进新文件
        let late = format!("{}\n", line("g-2", 0, "m", [20, 2, 0, 0]));
        let claimed = dir.path().join(CLAIMED_FILE);
        let mut text = fs::read_to_string(&claimed).unwrap();
        text.push_str(&late);
        fs::write(&claimed, text).unwrap();
        append(dir.path(), &[line("g-3", 0, "m", [30, 3, 0, 0])]);

        // 刚写过，先不删，新文件也先不认领
        assert_eq!(sync_dir(&db, dir.path()).unwrap().imported, 1);
        assert!(claimed.exists() && dir.path().join(QUEUE_FILE).exists());
        age_claimed(dir.path());
        assert_eq!(sync_dir(&db, dir.path()).unwrap().imported, 1);
        assert_eq!(count(&db), 3);

        age_claimed(dir.path());
        assert_eq!(sync_dir(&db, dir.path()).unwrap().imported, 0);
        assert!(!claimed.exists());
        assert_eq!(sync_dir(&db, dir.path()).unwrap().files_scanned, 0);
        assert_eq!(count(&db), 3);
    }

    #[test]
    fn counts_follow_up_loops_separately_and_skips_bad_lines() {
        let dir = tempfile::tempdir().unwrap();
        let db = Database::memory().unwrap();
        append(
            dir.path(),
            &[
                line("g-1", 0, "m", [10, 1, 0, 0]),
                line("g-1", 1, "m", [20, 2, 0, 0]),
                line("g-1", 1, "m", [20, 2, 0, 0]),
                line("g-2", 0, "m", [0, 0, 0, 0]),
                line("../../etc", 0, "m", [5, 5, 0, 0]),
                "{\"half\":".to_string(),
            ],
        );
        let result = sync_dir(&db, dir.path()).unwrap();
        assert_eq!((result.imported, result.skipped), (2, 1));
    }

    #[test]
    fn pruned_turns_are_not_imported_again() {
        let dir = tempfile::tempdir().unwrap();
        let db = Database::memory().unwrap();
        append(dir.path(), &[line("g-1", 0, "m", [10, 1, 0, 0])]);
        sync_dir(&db, dir.path()).unwrap();
        db.conn
            .lock()
            .unwrap()
            .execute("DELETE FROM proxy_request_logs", [])
            .unwrap();
        assert_eq!(sync_dir(&db, dir.path()).unwrap().imported, 0);
        assert_eq!(count(&db), 0);
    }
}
