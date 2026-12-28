use super::*;
use std::io::Write;

const MAIN: &str = "9d9b6047-0000-4000-8000-000000000001";
const OTHER: &str = "9d9b6047-0000-4000-8000-000000000002";
const CHILD: &str = "c3c0bdf8-0000-4000-8000-000000000003";
const CHILD2: &str = "c3c0bdf8-0000-4000-8000-000000000004";

// 以下几种行照抄 3.36.4 的真实日志，编号换过，去掉了无关字段

fn at(second: u32) -> String {
    format!(
        "2026-12-28T13:{:02}:{:02}.000Z INFO  Running step meta={{loop: \"local_loop\"}}\n",
        second / 60,
        second % 60
    )
}

fn main_start(turn: &str) -> String {
    format!("@anysphere/agent-host:turn-routing: Selected Agent Host turn runtime {{\"runtime\":\"managed-local\",\"disposition\":\"expected\",\"reason\":\"eligible\",\"conversationId\":\"conv-{turn}\",\"generationUUID\":\"{turn}\",\"actionCase\":\"userMessageAction\",\"modelId\":\"grok-4.7\"}}\n")
}

fn child_start(turn: &str) -> String {
    main_start(turn)
        .replace(
            "{\"runtime\"",
            "{\"serving\":\"module\",\"loop\":\"local_loop\",\"runtime\"",
        )
        .replace("\"grok-4.7\"", "\"grok-4.7-high\"")
}

fn call(turn: &str, step: u32) -> String {
    format!("[agent-harness] gen 404bb68bf0a2 (19ba6bf2f337 from fb5cdb41a448): RunInference invocation={turn}-{step}-o76u\n")
}

fn tokens(input: u64, output: u64, cached: u64) -> String {
    format!("2026-12-28T13:06:15.808Z DEBUG Setting token details for client token ring meta={{serving: \"module\", loop: \"local_loop\", action: \"userMessageAction\", modelName: \"grok-4.7\", usedTokens: 1, maxTokens: 256000, inputTokens: {input}, outputTokens: {output}, cacheReadTokens: {cached}, cacheWriteTokens: 0}}\n")
}

fn end(turn: &str) -> String {
    format!("agent-host:storage: Turn terminal blob reads {{\"component\":\"storage\",\"sessionId\":\"conv-{turn}\",\"turnId\":\"{turn}\",\"source\":\"host_sqlite\",\"count\":0,\"hits\":0,\"misses\":0,\"errors\":0}}\n")
}

/// 真机那一轮：主对话调 3 次，中间的子代理也调 3 次。
fn real_turn() -> String {
    [
        at(365),
        main_start(MAIN),
        call(MAIN, 0),
        tokens(26844, 139, 7936),
        call(MAIN, 1),
        tokens(29197, 500, 26752),
        child_start(CHILD),
        call(CHILD, 0),
        tokens(26408, 298, 5504),
        call(CHILD, 1),
        tokens(27059, 314, 26368),
        call(CHILD, 2),
        tokens(27385, 313, 27008),
        end(CHILD),
        call(MAIN, 2),
        tokens(30324, 240, 29184),
        end(MAIN),
    ]
    .concat()
}

struct Log {
    db: Database,
    dir: tempfile::TempDir,
}

impl Log {
    /// 已经建过游标的空日志。
    fn new() -> Self {
        let log = Self {
            db: Database::memory().unwrap(),
            dir: tempfile::tempdir().unwrap(),
        };
        log.append("[agent-harness] earlier\n");
        assert_eq!(log.sync(), 0);
        log
    }

    fn path(&self) -> std::path::PathBuf {
        self.dir.path().join("daemon.log")
    }

    fn append(&self, text: &str) {
        fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(self.path())
            .unwrap()
            .write_all(text.as_bytes())
            .unwrap();
    }

    fn sync(&self) -> u32 {
        sync_log(&self.db, &self.path(), true).unwrap().imported
    }

    /// (条数, 输入, 输出, 缓存读取)
    fn totals(&self) -> (i64, i64, i64, i64) {
        let conn = self.db.conn.lock().unwrap();
        conn.query_row(
            "SELECT COUNT(*), COALESCE(SUM(input_tokens), 0), COALESCE(SUM(output_tokens), 0),
                    COALESCE(SUM(cache_read_tokens), 0) FROM proxy_request_logs",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .unwrap()
    }
}

#[test]
fn counts_the_subagent_of_a_real_turn_and_not_the_main_conversation() {
    let log = Log::new();
    log.append(&real_turn());
    assert_eq!(log.sync(), 1);
    assert_eq!(log.totals(), (1, 80852, 925, 58880));
    let row: (String, String, String, i64) = log
        .db
        .conn
        .lock()
        .unwrap()
        .query_row(
            "SELECT session_id, model, reasoning_effort, created_at FROM proxy_request_logs",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .unwrap();
    assert_eq!(row.0, format!("conv-{CHILD}"));
    assert_eq!((row.1.as_str(), row.2.as_str()), ("grok-4.7", "high"));
    assert_eq!(row.3, 1_798_463_175);
    assert_eq!(log.sync(), 0);
}

#[test]
fn a_turn_cut_anywhere_by_a_sync_is_counted_once() {
    let text = real_turn();
    // 包括切在一行中间
    for cut in (0..text.len()).step_by(97) {
        let log = Log::new();
        log.append(&text[..cut]);
        log.sync();
        log.append(&text[cut..]);
        log.sync();
        log.sync();
        assert_eq!(log.totals(), (1, 80852, 925, 58880), "cut at {cut}");
    }
}

#[test]
fn parallel_subagents_add_up() {
    let log = Log::new();
    log.append(
        &[
            at(1),
            main_start(MAIN),
            call(MAIN, 0),
            tokens(1, 1, 0),
            child_start(CHILD),
            child_start(CHILD2),
            call(CHILD, 0),
            call(CHILD2, 0),
            tokens(100, 10, 0),
            tokens(200, 20, 0),
            call(CHILD2, 1),
            tokens(300, 30, 0),
            end(CHILD),
            end(CHILD2),
            end(MAIN),
        ]
        .concat(),
    );
    log.sync();
    let (_, input, output, _) = log.totals();
    assert_eq!((input, output), (600, 60));
}

#[test]
fn never_takes_a_call_that_may_belong_to_a_main_conversation() {
    let log = Log::new();
    log.append(
        &[
            at(1),
            main_start(OTHER),
            main_start(MAIN),
            child_start(CHILD),
            call(OTHER, 0),
            call(CHILD, 0),
            // 分不清是谁的
            tokens(100, 10, 0),
            call(CHILD, 1),
            tokens(200, 20, 0),
            // 子代理结束，剩下那次一定是主对话的
            end(CHILD),
            tokens(300, 30, 0),
            end(OTHER),
            // 只剩子代理在跑，又分得清了
            child_start(CHILD2),
            call(CHILD2, 0),
            tokens(7, 3, 0),
            end(CHILD2),
            end(MAIN),
        ]
        .concat(),
    );
    log.sync();
    assert_eq!(log.totals(), (1, 7, 3, 0));
}

#[test]
fn turns_whose_start_was_not_seen_are_left_out() {
    let log = Log::new();
    log.append(&[at(1), call(CHILD, 1), tokens(100, 10, 0), end(CHILD)].concat());
    // 后台进程重启，原来的轮次都没了
    log.append(&[child_start(CHILD), call(CHILD, 0)].concat());
    log.append("[agent-harness] host descriptor written (<root>/hosts/1.json): revision 2\n");
    log.append(&tokens(100, 10, 0));
    assert_eq!(log.sync(), 0);
    assert_eq!(log.totals().0, 0);
}

#[test]
fn a_turn_that_never_ends_does_not_hold_the_cursor() {
    let log = Log::new();
    let cursor = |log: &Log| -> i64 {
        let conn = log.db.conn.lock().unwrap();
        conn.query_row("SELECT last_byte_offset FROM session_log_sync", [], |r| {
            r.get(0)
        })
        .unwrap()
    };
    let before = cursor(&log);
    log.append(&[at(1), main_start(MAIN), call(MAIN, 0)].concat());
    log.sync();
    assert!(cursor(&log) < fs::metadata(log.path()).unwrap().len() as i64);
    assert!(cursor(&log) > before);
    log.append("2026-12-28T15:00:00.000Z INFO  requestContext.prewarm meta={}\n");
    log.sync();
    assert_eq!(cursor(&log), fs::metadata(log.path()).unwrap().len() as i64);
}

#[test]
fn counts_only_while_switched_on() {
    let log = Log::new();
    sync_log(&log.db, &log.path(), false).unwrap();
    log.append(&real_turn());
    // 重新打开：从现在算起，关着的时候那轮不补
    assert_eq!(log.sync(), 0);
    log.append(&real_turn().replace(CHILD, CHILD2));
    assert_eq!(log.sync(), 1);

    // 换成更短的新文件，从头读
    fs::write(log.path(), real_turn().replace(CHILD, OTHER)).unwrap();
    assert_eq!(log.sync(), 1);
}

#[test]
fn a_turn_already_reported_by_the_hook_is_not_counted_again() {
    let log = Log::new();
    let turn = super::super::parse_turn(&format!(
        "{{\"conversation_id\":\"conv-{CHILD}\",\"generation_id\":\"{CHILD}\",\"input_tokens\":80852,\"output_tokens\":925,\"at\":1}}"
    ))
    .unwrap();
    assert!(insert_turn(&log.db.conn.lock().unwrap(), &turn).unwrap());
    log.append(&real_turn());
    assert_eq!(log.sync(), 0);
    assert_eq!(log.totals().0, 1);
}
