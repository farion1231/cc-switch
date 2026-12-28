//! CLI 的测试：参数、配置目录、三个子命令的输出与退出码、搜索前同步的六种情况。
//!
//! 全部经 `--config-dir` 指向临时目录；`CC_SWITCH_TEST_HOME` 指向另一个临时目录（设置文件与
//! 夹具会话都在里面），不读写真实的 `~/.cc-switch`。会话扫描换成固定的夹具，正文同步解析的是
//! 临时 home 下真实的 Claude 会话文件。
//!
//! golden：成功输出与每种错误输出各有一份期望文件，在 `cli/golden/` 下，与 stdout 逐字节比较。
//! 比较前把临时目录路径换成 `<HOME>` / `<CONFIG>`（路径分隔符统一成 `/`），把 `scannedAt`、
//! `syncedAt`、`durationMs` 的值换成 0。改了输出之后用下面的命令重新生成，检查 diff 再提交：
//!
//! ```text
//! cd src-tauri && CC_SWITCH_UPDATE_GOLDEN=1 cargo nextest run --lib -E 'test(session_manager::cli::)'
//! ```

use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use rusqlite::{params, Connection};
use serde_json::Value;
use serial_test::serial;

use super::super::index_lock;
use super::super::meta::{self, MetaFilter};
use super::super::ownership::{self, HEARTBEAT_KEY};
use super::super::search as index;
use super::super::{SessionMeta, SessionScan};
use super::args::{self, Command, Filters, ParseContext, Parsed};
use super::output::{SyncState, SCHEMA_VERSION, YIELDED_MESSAGE};
use super::{list, run_with, search, Env};
use crate::test_support::TestHome;

mod show;

// ── 夹具 ────────────────────────────────────────────────────────────────

/// 一个夹具会话：元数据与写进临时 home 的 Claude 会话文件
struct Session<'a> {
    id: &'a str,
    project_dir: &'a str,
    title: &'a str,
    last_active_at: i64,
    lines: &'a [(&'a str, &'a str)],
}

const ALPHA: Session<'static> = Session {
    id: "alpha",
    project_dir: "/w/app",
    title: "Plan the rollout",
    last_active_at: 1_772_000_600_000,
    lines: &[
        (
            "user",
            "How should we plan the rollout of the search index?",
        ),
        (
            "assistant",
            "Ship the rollout behind a flag, then widen it.",
        ),
    ],
};

const BETA: Session<'static> = Session {
    id: "beta",
    project_dir: "/w/app/api",
    title: "API notes",
    last_active_at: 1_772_100_000_000,
    lines: &[
        ("user", "Rollout notes for the API, please."),
        ("assistant", "The API waits for the index rollout."),
    ],
};

const GAMMA: Session<'static> = Session {
    id: "gamma",
    project_dir: "/w/apple",
    title: "Apples",
    last_active_at: 1_771_900_000_000,
    lines: &[("user", "Is the apple rollout on time?")],
};

/// 同 id 组的第一条（`echo-1.jsonl`），带 `summary`
const ECHO_ONE: Session<'static> = Session {
    id: "echo",
    project_dir: "/w/echo/one",
    title: "Echo one",
    last_active_at: 1_772_050_000_000,
    lines: &[("user", "Echo rollout, part one.")],
};

/// 同 id 组的第二条（`echo-2.jsonl`）
const ECHO_TWO: Session<'static> = Session {
    id: "echo",
    project_dir: "/w/echo/two",
    title: "Echo two",
    last_active_at: 1_771_950_000_000,
    lines: &[("user", "Echo rollout, part two.")],
};

/// 没有 `lastActiveAt` 的会话（只有 `createdAt`）
const ZETA: Session<'static> = Session {
    id: "zeta",
    project_dir: "/w/zeta",
    title: "No activity time",
    last_active_at: 1_771_800_600_000,
    lines: &[("user", "Zeta rollout without an activity time.")],
};

/// 几个词分散开的会话：正文只有 `index`，工具调用（[`theta_tool_record`]）只有 `rollout`。活跃时间
/// 比 `alpha`、`beta` 都近
const THETA: Session<'static> = Session {
    id: "theta",
    project_dir: "/w/theta",
    title: "Stale results",
    last_active_at: 1_772_150_000_000,
    lines: &[("user", "The index looks stale again.")],
};

/// `theta` 接在正文之后的一次 Bash 调用（消息序号 1）
fn theta_tool_record() -> Value {
    serde_json::json!({
        "sessionId": THETA.id,
        "type": "assistant",
        "message": { "role": "assistant", "content": [{
            "type": "tool_use",
            "id": "toolu_1",
            "name": "Bash",
            "input": { "command": "./rollout.sh --all", "description": "widen the flag" },
        }] },
    })
}

/// `echo-1` 的 `summary`
const ECHO_SUMMARY: &str = "The rollout goes on.";

/// 夹具里扫描不完整的来源
const INCOMPLETE: &str = "gemini";

// 范围（`search --in`）用的夹具：`kappa` 只有正文命中；`delta` 在正文、工具痕迹（会话文件里的
// 工具调用）、子代理转录（直接写进库的子来源）三个范围都有 `migrate` 的命中

/// 只在正文里提到 `migrate` 的会话
const KAPPA: Session<'static> = Session {
    id: "kappa",
    project_dir: "/w/docs",
    title: "Docs plan",
    last_active_at: 1_772_200_000_000,
    lines: &[("user", "We migrate the docs after the release.")],
};

/// 三个范围都有命中的会话；工具记录由 [`delta_tool_records`] 接在这两条正文之后
const DELTA: Session<'static> = Session {
    id: "delta",
    project_dir: "/w/tools",
    title: "Schema change",
    last_active_at: 1_772_250_000_000,
    lines: &[
        ("user", "Please migrate the index to the new schema."),
        ("assistant", "Done: the index is unlocked now."),
    ],
};

/// `delta` 的工具调用里带的令牌；入库前要被遮盖
const DELTA_TOKEN: &str = concat!("sk", "-ant-api03-Zq7XyLm4Np2Rt8Vw6Bc0Df5Gh");

/// `delta` 的子代理转录的 `agent`
const DELTA_AGENT: &str = "agent-a1";

/// `delta` 接在正文之后的工具记录（消息序号 2–5）：一次 Bash 调用与它失败的结果（结果里有
/// `migrate`），一次带令牌的 Bash 调用与它成功的结果（成功的结果不收录）
fn delta_tool_records() -> Vec<Value> {
    let record = |role: &str, content: Value| {
        serde_json::json!({
            "sessionId": DELTA.id,
            "type": role,
            "message": { "role": role, "content": content },
        })
    };
    let call = |id: &str, command: String, description: &str| {
        record(
            "assistant",
            serde_json::json!([{
                "type": "tool_use",
                "id": id,
                "name": "Bash",
                "input": { "command": command, "description": description },
            }]),
        )
    };
    let result = |id: &str, text: &str, is_error: bool| {
        record(
            "user",
            serde_json::json!([{
                "type": "tool_result",
                "tool_use_id": id,
                "content": text,
                "is_error": is_error,
            }]),
        )
    };
    vec![
        call(
            "toolu_1",
            "cargo run --bin schema-step".into(),
            "apply the new schema",
        ),
        result(
            "toolu_1",
            "error: cannot migrate while the index is locked",
            true,
        ),
        call(
            "toolu_2",
            format!(
                "curl -H \"Authorization: Bearer {DELTA_TOKEN}\" https://deploy.example.com/hook"
            ),
            "notify the deploy hook",
        ),
        result("toolu_2", "ok", false),
    ]
}

struct Fixture {
    home: TestHome,
    config: tempfile::TempDir,
    /// 系统数据目录（Store 文件所在）；默认是空目录，即没有覆盖值
    data: tempfile::TempDir,
    /// 当前目录
    cwd: tempfile::TempDir,
    sessions: RefCell<Vec<SessionMeta>>,
    /// 为 true 时扫描顺带写一个新鲜的 GUI 心跳：模拟 CLI 取得写入权之后、正文同步开始之前
    /// GUI 启动
    heartbeat_on_scan: Cell<bool>,
    /// 扫描耗时：模拟扫描慢的机器
    scan_delay: Cell<Duration>,
    /// 为 true 时扫描里所有来源都完整；默认 [`INCOMPLETE`] 不完整
    all_complete: Cell<bool>,
    /// 扫描被调用的次数
    scans: Cell<usize>,
    /// 注入给 CLI 的时钟比真实时间快多少毫秒
    clock_offset: Cell<i64>,
    /// 为 true 时读同 id 组失败
    fail_id_groups: Cell<bool>,
}

impl Fixture {
    fn new() -> Self {
        let fixture = Self {
            home: TestHome::new(),
            config: tempfile::tempdir().expect("config dir"),
            data: tempfile::tempdir().expect("data dir"),
            cwd: tempfile::tempdir().expect("cwd"),
            sessions: RefCell::new(Vec::new()),
            heartbeat_on_scan: Cell::new(false),
            scan_delay: Cell::new(Duration::ZERO),
            all_complete: Cell::new(false),
            scans: Cell::new(0),
            clock_offset: Cell::new(0),
            fail_id_groups: Cell::new(false),
        };
        for session in [ALPHA, BETA, GAMMA] {
            fixture.add(&session);
        }
        fixture.set_enabled(true);
        fixture
    }

    /// 写会话文件，并让扫描返回它
    fn add(&self, session: &Session<'_>) -> SessionMeta {
        self.add_file(session.id, session)
    }

    /// 同 [`Fixture::add`]，会话文件名用 `file`（同一个会话 id 可以有几个文件）
    fn add_file(&self, file: &str, session: &Session<'_>) -> SessionMeta {
        self.add_records(file, session, &[])
    }

    /// 同 [`Fixture::add_file`]，`session.lines` 之后再写 `extra` 里的原始记录
    fn add_records(&self, file: &str, session: &Session<'_>, extra: &[Value]) -> SessionMeta {
        let path = self.session_path(file);
        std::fs::create_dir_all(path.parent().unwrap()).expect("session dir");
        let body: String = session
            .lines
            .iter()
            .map(|(role, text)| {
                let content = if *role == "user" {
                    Value::String((*text).to_string())
                } else {
                    serde_json::json!([{ "type": "text", "text": text }])
                };
                serde_json::json!({
                    "sessionId": session.id,
                    "type": role,
                    "message": { "role": role, "content": content },
                })
            })
            .chain(extra.iter().cloned())
            .map(|record| record.to_string() + "\n")
            .collect();
        std::fs::write(&path, body).expect("write session");
        let meta = SessionMeta {
            provider_id: "claude".into(),
            session_id: session.id.into(),
            title: Some(session.title.into()),
            summary: None,
            project_dir: Some(self.native_dir(session.project_dir)),
            created_at: Some(session.last_active_at - 600_000),
            last_active_at: Some(session.last_active_at),
            source_path: Some(path.to_string_lossy().into_owned()),
            resume_command: Some(format!("claude --resume {}", session.id)),
        };
        self.sessions.borrow_mut().push(meta.clone());
        meta
    }

    /// 夹具里的项目目录在本机上的写法，与 `--project` 解析同一个值的结果一致：Windows 上
    /// `/w/app` 是当前盘的 `C:\w\app`，其他系统不变
    fn native_dir(&self, dir: &str) -> String {
        self.cwd
            .path()
            .join(dir)
            .components()
            .collect::<PathBuf>()
            .to_string_lossy()
            .into_owned()
    }

    /// 会话文件 `file` 在临时 home 里的路径
    fn session_path(&self, file: &str) -> PathBuf {
        self.home
            .path()
            .join(".claude")
            .join("projects")
            .join(format!("-w-{file}"))
            .join(format!("{file}.jsonl"))
    }

    /// 范围用的会话：`kappa`，以及带工具记录的 `delta`
    fn add_kappa_and_delta(&self) {
        self.add(&KAPPA);
        self.add_records(DELTA.id, &DELTA, &delta_tool_records());
    }

    /// 给 `delta` 写一份子代理转录（子来源，进 `agent_*`）。同步会清掉扫描里没有的子来源，所以
    /// 在同步之后写，之后的搜索带 `--no-sync`
    fn add_delta_agent(&self) {
        let parent = self.session_path(DELTA.id);
        let child = parent
            .with_extension("")
            .join("subagents")
            .join(format!("{DELTA_AGENT}.jsonl"));
        let rows = [
            (0, "user", "Find every caller that would migrate the index."),
            (1, "assistant", "Two callers migrate it: open and rebuild."),
        ]
        .into_iter()
        .map(|(index, role, text)| index::MessageRow {
            index,
            role,
            text: text.to_string(),
        })
        .collect();
        let mut writer = index::SessionIndex::open(&self.index_path()).expect("open index");
        writer
            .write_source(
                "claude",
                &child.to_string_lossy(),
                index::StoredFingerprint {
                    modified_ns: Some(1),
                    len: 1,
                },
                &index::SourceRows::Child {
                    parent_path: parent.to_string_lossy().into_owned(),
                    agent: DELTA_AGENT.to_string(),
                    text: rows,
                },
            )
            .expect("write the subagent transcript");
    }

    /// 两档输出与 golden 用的另三条会话：同 id 组 `echo`（`echo-1` 带 `summary`、`echo-2`），
    /// 没有 `lastActiveAt` 的 `zeta`
    fn add_echo_and_zeta(&self) {
        self.add_file("echo-1", &ECHO_ONE);
        self.edit_last(|meta| meta.summary = Some(ECHO_SUMMARY.into()));
        self.add_file("echo-2", &ECHO_TWO);
        self.add(&ZETA);
        self.edit_last(|meta| meta.last_active_at = None);
    }

    /// 改最后加入的会话的元数据
    fn edit_last(&self, edit: impl FnOnce(&mut SessionMeta)) {
        edit(self.sessions.borrow_mut().last_mut().expect("a session"));
    }

    /// 加一个来源在 Claude 会话目录之外的会话：文件可读，但来源校验不通过，同步时被跳过
    fn add_outside(&self) -> SessionMeta {
        let path = self.cwd.path().join("outside.jsonl");
        let line = serde_json::json!({
            "sessionId": "outside",
            "type": "user",
            "message": { "role": "user", "content": "An outside rollout question" },
        });
        std::fs::write(&path, format!("{line}\n")).expect("write outside session");
        let meta = SessionMeta {
            provider_id: "claude".into(),
            session_id: "outside".into(),
            title: Some("Outside".into()),
            summary: None,
            project_dir: Some("/w/outside".into()),
            created_at: Some(1_772_300_000_000),
            last_active_at: Some(1_772_300_600_000),
            source_path: Some(path.to_string_lossy().into_owned()),
            resume_command: None,
        };
        self.sessions.borrow_mut().push(meta.clone());
        meta
    }

    /// 同一个会话 id 只留最后加入的那条记录（重写了会话文件之后用）
    fn remove_duplicate_of(&self, session_id: &str) {
        let mut sessions = self.sessions.borrow_mut();
        let last = sessions
            .iter()
            .rposition(|meta| meta.session_id == session_id)
            .expect("a session with this id");
        let mut index = 0;
        sessions.retain(|meta| {
            let keep = meta.session_id != session_id || index == last;
            index += 1;
            keep
        });
    }

    /// 让扫描不再返回这个会话
    fn remove(&self, session_id: &str) {
        self.sessions
            .borrow_mut()
            .retain(|meta| meta.session_id != session_id);
    }

    fn set_enabled(&self, enabled: bool) {
        let mut settings = crate::settings::get_settings();
        settings.session_content_search_enabled = enabled;
        crate::settings::update_settings(settings).expect("update settings");
    }

    fn scan(&self) -> SessionScan {
        self.scans.set(self.scans.get() + 1);
        if self.heartbeat_on_scan.get() {
            self.write_heartbeat();
        }
        std::thread::sleep(self.scan_delay.get());
        let all_complete = self.all_complete.get();
        SessionScan {
            sessions: self.sessions.borrow().clone(),
            complete_providers: super::super::scanned_providers()
                .filter(|provider| all_complete || *provider != INCOMPLETE)
                .map(str::to_string)
                .collect(),
        }
    }

    /// 把注入的时钟拨到真实时间之后、超出 `skipped_fresh` 的窗口：刚做过的完整同步不再算新鲜，
    /// 搜索前照常同步（时间仍远在 15 分钟的 `stale` 门槛之内）
    fn move_clock_past_the_fresh_window(&self) {
        self.clock_offset
            .set(search::FRESH_FOR.as_millis() as i64 + 1_000);
    }

    fn index_path(&self) -> PathBuf {
        self.config.path().join("session-index.db")
    }

    fn config_arg(&self) -> String {
        self.config.path().to_string_lossy().into_owned()
    }

    /// 带 `--config-dir <临时目录>` 运行
    fn run(&self, args: &[&str]) -> Run {
        let config = self.config_arg();
        let mut full = vec!["--config-dir", config.as_str()];
        full.extend_from_slice(args);
        self.run_raw(&full)
    }

    /// 原样运行（不自动加 `--config-dir`）
    fn run_raw(&self, args: &[&str]) -> Run {
        let scan = || self.scan();
        let now_ms = || ownership::now_ms() + self.clock_offset.get();
        let id_groups = || {
            if self.fail_id_groups.get() {
                Err(index::IndexError::Busy)
            } else {
                meta::read_session_id_groups()
            }
        };
        let env = Env {
            cwd: Some(self.cwd.path().to_path_buf()),
            data_dir: Some(self.data.path().to_path_buf()),
            scan: &scan,
            now_ms: &now_ms,
            utc_offset: &|_| TEST_UTC_OFFSET_SECS,
            id_groups: &id_groups,
        };
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();
        let code = run_with(&env, args.iter().copied(), &mut stdout, &mut stderr);
        Run {
            code,
            stdout: String::from_utf8(stdout).expect("utf-8 stdout"),
            stderr: String::from_utf8(stderr).expect("utf-8 stderr"),
        }
    }

    fn sync(&self) {
        let run = self.run(&["sync"]);
        assert_eq!(run.code, 0, "sync failed: {}", run.stdout);
    }

    /// 写一个新鲜的 GUI 心跳（库必须已建好）
    fn write_heartbeat(&self) {
        let conn = Connection::open(self.index_path()).expect("open index");
        conn.execute(
            "INSERT INTO index_state (key, value) VALUES (?1, ?2)
             ON CONFLICT (key) DO UPDATE SET value = excluded.value",
            params![HEARTBEAT_KEY, ownership::now_ms()],
        )
        .expect("write heartbeat");
    }

    /// 模拟另一个进程持有写入租约：用单独的连接对锁库开写事务，drop 时释放
    fn hold_lease(&self) -> Connection {
        let lock = index_lock::lock_path(&self.index_path());
        let conn = Connection::open(lock).expect("open lock");
        conn.execute_batch("BEGIN IMMEDIATE").expect("hold lease");
        conn
    }

    /// 删掉 GUI 心跳（GUI 正常退出）
    fn clear_heartbeat(&self) {
        let conn = Connection::open(self.index_path()).expect("open index");
        conn.execute(
            "DELETE FROM index_state WHERE key = ?1",
            params![HEARTBEAT_KEY],
        )
        .expect("delete heartbeat");
    }

    fn set_state(&self, key: &str, value: i64) {
        let conn = Connection::open(self.index_path()).expect("open index");
        conn.execute(
            "INSERT INTO index_state (key, value) VALUES (?1, ?2)
             ON CONFLICT (key) DO UPDATE SET value = excluded.value",
            params![key, value],
        )
        .expect("write state");
    }

    /// 把 stdout 里的临时路径与不稳定的值换成固定值
    fn normalize(&self, text: &str) -> String {
        let mut text = text.to_string();
        for (dir, token) in [
            (self.home.path(), "<HOME>"),
            (self.config.path(), "<CONFIG>"),
        ] {
            for form in path_forms(dir) {
                text = text.replace(&form, token);
            }
        }
        // 项目目录换回夹具里的写法（见 `native_dir`；只有 Windows 上不同）
        let probe = serde_json::to_string(&self.native_dir("/w/x")).unwrap();
        let text = text.replace(probe.trim_end_matches("x\""), "\"<PROJECTS>");
        let text = unify_separators_after_tokens(&text).replace("<PROJECTS>", "/w/");
        // 运行时刻不固定的字段换成固定值；时间占位值同样是合法的 RFC 3339 字符串
        let volatile_ms = regex::Regex::new(r#""durationMs":\d+"#).unwrap();
        let text = volatile_ms.replace_all(&text, r#""durationMs":0"#);
        let volatile_time = regex::Regex::new(r#""(scannedAt|syncedAt)":"[^"]*""#).unwrap();
        volatile_time
            .replace_all(&text, r#""$1":"1970-01-01T08:00:00+08:00""#)
            .into_owned()
    }

    fn assert_golden(&self, name: &str, run: &Run) {
        assert_golden(name, &self.normalize(&run.stdout));
    }
}

/// 测试里注入的本地时区偏移：`+08:00`
const TEST_UTC_OFFSET_SECS: i32 = 8 * 3600;

/// 毫秒时间戳在 `+08:00` 下的 RFC 3339 写法（到秒）
fn rfc3339_at_8(ms: i64) -> String {
    use chrono::TimeZone;
    chrono::FixedOffset::east_opt(TEST_UTC_OFFSET_SECS)
        .unwrap()
        .timestamp_millis_opt(ms)
        .unwrap()
        .format("%Y-%m-%dT%H:%M:%S%:z")
        .to_string()
}

/// 一个目录在 JSON 输出里可能的写法：JSON 转义后的原样路径与规范化路径
fn path_forms(dir: &Path) -> Vec<String> {
    let mut forms = Vec::new();
    for path in [Some(dir.to_path_buf()), dir.canonicalize().ok()]
        .into_iter()
        .flatten()
    {
        let raw = path.to_string_lossy().into_owned();
        let escaped = serde_json::to_string(&raw).unwrap();
        forms.push(escaped[1..escaped.len() - 1].to_string());
    }
    // 长的先换，免得前缀先被换掉
    forms.sort_by_key(|form| std::cmp::Reverse(form.len()));
    forms.dedup();
    forms
}

/// `<HOME>` / `<CONFIG>` / `<PROJECTS>` 之后到字符串结束的路径里，把 JSON 转义的 `\\` 换成 `/`（Windows）
fn unify_separators_after_tokens(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = ["<HOME>", "<CONFIG>", "<PROJECTS>"]
        .iter()
        .filter_map(|token| rest.find(token).map(|at| (at, token.len())))
        .min()
    {
        let (at, len) = start;
        out.push_str(&rest[..at + len]);
        rest = &rest[at + len..];
        let end = rest.find('"').unwrap_or(rest.len());
        out.push_str(&rest[..end].replace("\\\\", "/"));
        rest = &rest[end..];
    }
    out.push_str(rest);
    out
}

const GOLDEN_DIR: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/src/session_manager/cli/golden"
);

fn assert_golden(name: &str, actual: &str) {
    let path = Path::new(GOLDEN_DIR).join(name);
    if std::env::var_os("CC_SWITCH_UPDATE_GOLDEN").is_some() {
        std::fs::create_dir_all(GOLDEN_DIR).unwrap();
        std::fs::write(&path, actual).unwrap();
    }
    let expected = std::fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("read golden {}: {e}", path.display()))
        .replace("\r\n", "\n");
    assert_eq!(
        actual, expected,
        "CLI output differs from golden/{name}; if the change is intended, regenerate with \
         CC_SWITCH_UPDATE_GOLDEN=1 (see the module docs) and update SKILL.md and SCHEMA_VERSION"
    );
}

struct Run {
    code: i32,
    stdout: String,
    stderr: String,
}

impl Run {
    fn json(&self) -> Value {
        serde_json::from_str(&self.stdout)
            .unwrap_or_else(|e| panic!("stdout is not one JSON document ({e}): {}", self.stdout))
    }

    fn error_code(&self) -> String {
        self.json()["error"]["code"].as_str().unwrap().to_string()
    }

    fn session_ids(&self, key: &str) -> Vec<String> {
        self.json()[key]
            .as_array()
            .unwrap()
            .iter()
            .map(|item| item["sessionId"].as_str().unwrap().to_string())
            .collect()
    }

    /// 错误输出：stdout 一个错误文档，stderr 一行 `cc-switch-sessions: <code>: <说明>`，
    /// 说明不超过 200 个字符；`error.candidates` 只在 `ambiguous_session` 下出现
    fn assert_error(&self, code: &str, exit: i32) {
        assert_eq!(self.code, exit, "stdout: {}", self.stdout);
        assert_eq!(self.error_code(), code);
        assert_eq!(self.json()["schemaVersion"], SCHEMA_VERSION);
        assert_eq!(self.stdout.lines().count(), 1);
        assert_eq!(
            self.json()["error"].get("candidates").is_some(),
            code == "ambiguous_session",
            "{}",
            self.stdout
        );
        assert_eq!(self.stderr.lines().count(), 1, "stderr: {}", self.stderr);
        assert!(self.stderr.ends_with('\n'), "stderr: {:?}", self.stderr);
        let prefix = format!("cc-switch-sessions: {code}: ");
        let explanation = self
            .stderr
            .trim_end_matches('\n')
            .strip_prefix(&prefix)
            .unwrap_or_else(|| panic!("stderr does not start with {prefix:?}: {}", self.stderr));
        assert!(
            explanation.chars().count() <= 200,
            "stderr explanation is longer than 200 characters: {explanation}"
        );
    }
}

fn skip() -> bool {
    crate::config::sqlite_unsupported_in_temp_dir()
}

// ── golden：成功输出 ────────────────────────────────────────────────────

#[test]
#[serial]
fn sync_outputs_match_golden() {
    if skip() {
        return;
    }
    let fx = Fixture::new();
    let run = fx.run(&["sync"]);
    assert_eq!(run.code, 0, "{}", run.stdout);
    fx.assert_golden("sync.json", &run);
    assert!(run.stderr.is_empty());
    let doc = run.json();
    assert_eq!(doc["sessions"], 3);
    assert_eq!(doc["incompleteProviders"], serde_json::json!([INCOMPLETE]));
    assert_eq!(doc["written"], true);
    assert_eq!(doc["content"]["status"], "synced");
    assert_eq!(doc["content"]["changed"], 3);
    // 没有来源被跳过时也输出 0
    assert_eq!(doc["content"]["skippedSources"], 0);

    // 第二轮没有变化；JSONL 下也是一行
    let again = fx.run(&["--jsonl", "sync"]);
    assert_eq!(again.code, 0);
    assert_eq!(again.stdout.lines().count(), 1);
    assert_eq!(again.json()["content"]["changed"], 0);

    // 开关关闭：只写元数据，正文标明未启用
    fx.set_enabled(false);
    let disabled = fx.run(&["sync"]);
    assert_eq!(disabled.code, 0, "{}", disabled.stdout);
    fx.assert_golden("sync_content_disabled.json", &disabled);
    assert!(disabled.json()["content"].get("skippedSources").is_none());
}

#[test]
#[serial]
fn list_outputs_match_golden() {
    if skip() {
        return;
    }
    let fx = Fixture::new();
    fx.add_echo_and_zeta();
    fx.sync();
    let run = fx.run(&["list"]);
    assert_eq!(run.code, 0, "{}", run.stdout);
    fx.assert_golden("list.json", &run);
    assert_eq!(
        run.session_ids("sessions"),
        ["beta", "echo", "alpha", "echo", "gamma", "zeta"]
    );
    assert_eq!(run.json()["total"], 6);
    assert_eq!(run.json()["truncated"], false);

    let full = fx.run(&["list", "--full"]);
    assert_eq!(full.code, 0, "{}", full.stdout);
    fx.assert_golden("list_full.json", &full);

    let jsonl = fx.run(&["list", "--jsonl", "--limit", "2"]);
    assert_eq!(jsonl.code, 0);
    fx.assert_golden("list.jsonl", &jsonl);

    let page = fx.run(&["list", "--limit", "2", "--offset", "1"]);
    assert_eq!(page.code, 0, "{}", page.stdout);
    assert_eq!(page.json()["nextOffset"], 3);
    fx.assert_golden("list_offset.json", &page);
}

#[test]
#[serial]
fn search_outputs_match_golden() {
    if skip() {
        return;
    }
    let fx = Fixture::new();
    fx.add_echo_and_zeta();
    // 从未同步过：搜索前在上限内同步完成
    let run = fx.run(&["search", "rollout"]);
    assert_eq!(run.code, 0, "{}", run.stdout);
    fx.assert_golden("search.json", &run);
    let doc = run.json();
    assert_eq!(doc["sync"], "completed");
    assert_eq!(doc["stale"], false);
    assert_eq!(doc["skippedSources"], 0);
    // 夹具的扫描里有一个来源不完整
    assert_eq!(doc["incomplete"], true);
    assert_eq!(doc["incompleteProviders"], serde_json::json!([INCOMPLETE]));
    assert_eq!(doc["rank"], "recent");
    assert_eq!(
        run.session_ids("hits"),
        ["beta", "echo", "alpha", "echo", "gamma", "zeta"]
    );
    assert_eq!(doc["hits"][2]["matchCount"], 2);
    assert_eq!(doc["totalMatches"], 8);

    let full = fx.run(&["--full", "search", "rollout", "--no-sync"]);
    assert_eq!(full.code, 0, "{}", full.stdout);
    fx.assert_golden("search_full.json", &full);

    // 刚同步过：拨过 60 秒的窗口，让 JSONL 这次也照常同步
    fx.move_clock_past_the_fresh_window();
    let jsonl = fx.run(&[
        "search",
        "rollout",
        "--jsonl",
        "--project",
        "/w/app",
        "--limit",
        "1",
        "--rank",
        "bm25",
    ]);
    assert_eq!(jsonl.code, 0, "{}", jsonl.stdout);
    fx.assert_golden("search.jsonl", &jsonl);
    let summary: Value = serde_json::from_str(jsonl.stdout.lines().last().unwrap()).unwrap();
    assert_eq!(summary["sync"], "completed");
}

/// 范围用的夹具：基础三条会话加 `kappa`、`delta`，同步后写上 `delta` 的子代理转录
fn scoped_fixture() -> Fixture {
    let fx = Fixture::new();
    fx.add_kappa_and_delta();
    fx.sync();
    fx.add_delta_agent();
    fx
}

#[test]
#[serial]
fn search_scope_outputs_match_golden() {
    if skip() {
        return;
    }
    let fx = scoped_fixture();
    // 两档各一份：`delta` 的三条摘录分别来自正文、工具痕迹、子代理转录
    let run = fx.run(&["search", "migrate", "--no-sync"]);
    assert_eq!(run.code, 0, "{}", run.stdout);
    fx.assert_golden("search_scopes.json", &run);
    let full = fx.run(&["--full", "search", "migrate", "--no-sync"]);
    assert_eq!(full.code, 0, "{}", full.stdout);
    fx.assert_golden("search_scopes_full.json", &full);
    for doc in [run.json(), full.json()] {
        let scopes: Vec<Value> = doc["hits"][0]["snippets"]
            .as_array()
            .unwrap()
            .iter()
            .map(|snippet| snippet.get("in").cloned().unwrap_or(Value::Null))
            .collect();
        assert_eq!(
            scopes,
            [Value::Null, Value::from("tool"), Value::from("agent")]
        );
    }
}

#[test]
#[serial]
fn search_words_reports_words_levels_and_level() {
    if skip() {
        return;
    }
    let fx = Fixture::new();
    fx.add_records(THETA.id, &THETA, &[theta_tool_record()]);
    fx.sync();
    let search = |args: &[&str]| {
        let mut full = vec!["search", "--no-sync"];
        full.extend_from_slice(args);
        let run = fx.run(&full);
        assert_eq!(run.code, 0, "{args:?}: {}", run.stdout);
        run
    };

    // beta 有整串；alpha 的一条消息里两个词都有；theta 一个词在正文、一个在工具调用里；gamma 只有
    // `rollout`，不返回。级别先于活跃时间（theta 最近）
    let run = search(&["index rollout"]);
    fx.assert_golden("search_words.json", &run);
    let full = search(&["index rollout", "--full"]);
    fx.assert_golden("search_words_full.json", &full);
    for run in [&run, &full] {
        let doc = run.json();
        assert_eq!(run.session_ids("hits"), ["beta", "alpha", "theta"]);
        assert_eq!(doc["words"], serde_json::json!(["index", "rollout"]));
        assert_eq!(
            doc["levels"],
            serde_json::json!({"phrase": 1, "message": 1, "session": 1})
        );
        // 整串命中没有 `level`；`session` 级的 `matchCount` 是 0，没有 `matchIn`
        let hits = doc["hits"].as_array().unwrap();
        assert!(hits[0].get("level").is_none(), "{}", hits[0]);
        assert_eq!(hits[1]["level"], "message");
        assert_eq!(hits[2]["level"], "session");
        let counts: Vec<_> = hits.iter().map(|hit| hit["matchCount"].clone()).collect();
        assert_eq!(counts, [1, 1, 0]);
        assert!(hits[2].get("matchIn").is_none(), "{}", hits[2]);
        assert_eq!(hits[2]["snippets"][1]["in"], "tool");
        assert_eq!(doc["totalSessions"], 3);
        assert_eq!(doc["textSessions"], 2);
        assert_eq!(doc["totalMatches"], 2);
    }
    // 键的顺序
    for ordered in [
        r#""in":["text","tool","agent"],"words":["index","rollout"],"hits":"#,
        r#""level":"message","matchCount":1,"snippets":"#,
        r#""totalSessions":3,"levels":{"phrase":1,"message":1,"session":1},"textSessions":2,"#,
    ] {
        assert!(run.stdout.contains(ordered), "{ordered}: {}", run.stdout);
    }

    // `words` 是折叠大小写、去重后的词；`levels` 里为 0 的也列出，按 `--limit` 截断前计
    let folded = search(&["Rollout INDEX rollout", "--limit", "1"]).json();
    assert_eq!(folded["words"], serde_json::json!(["rollout", "index"]));
    assert_eq!(
        folded["levels"],
        serde_json::json!({"phrase": 0, "message": 2, "session": 1})
    );
    assert_eq!(folded["hits"].as_array().unwrap().len(), 1);
    assert_eq!(folded["truncated"], true);

    // JSONL：`words`、`levels` 在汇总行，`level` 在结果行
    let jsonl = search(&["index rollout", "--jsonl"]).stdout;
    let lines: Vec<Value> = jsonl
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    let (summary, items) = lines.split_last().unwrap();
    assert_eq!(summary["words"], serde_json::json!(["index", "rollout"]));
    assert_eq!(summary["levels"]["session"], 1);
    assert_eq!(items[2]["level"], "session");

    // 只搜整串：带 `--phrase`、没有空格、超过 16 个词时三个字段都没有
    let many = (0..17).map(|i| format!("w{i}")).collect::<Vec<_>>();
    let many = many.join(" ");
    for args in [
        &["index rollout", "--phrase"][..],
        &["rollout", "--phrase"],
        &["rollout"],
        &[many.as_str()],
    ] {
        let mut keys = HashSet::new();
        all_keys(&search(args).json(), &mut keys);
        for absent in ["words", "levels", "level"] {
            assert!(!keys.contains(absent), "`{absent}` with {args:?}");
        }
    }
    assert_eq!(
        search(&["rollout", "--phrase"]).stdout,
        search(&["rollout"]).stdout
    );
    // `--phrase` 的结果就是默认结果里排在最前的整串命中
    let phrase = search(&["index rollout", "--phrase"]).json();
    assert_eq!(phrase["totalSessions"], 1);
    assert_eq!(phrase["hits"][0], run.json()["hits"][0]);

    // 只选 `tool` 而词都是 1–2 个 ASCII 字符：不报错（整个查询不止两个字符）
    let short = search(&["db rg", "--in", "tool"]).json();
    assert_eq!(short["words"], serde_json::json!(["db", "rg"]));
    assert_eq!(short["totalSessions"], 0);

    fx.run(&["list", "--phrase"]).assert_error("usage", 2);
}

#[test]
#[serial]
fn jsonl_lines_parse_on_their_own_and_end_with_the_summary() {
    if skip() {
        return;
    }
    let fx = Fixture::new();
    fx.sync();
    for (args, item_key, summary_key) in [
        (&["list", "--jsonl"][..], "sessionId", "total"),
        (
            &["search", "rollout", "--jsonl"][..],
            "matchCount",
            "totalSessions",
        ),
    ] {
        let run = fx.run(args);
        assert_eq!(run.code, 0, "{}", run.stdout);
        let lines: Vec<Value> = run
            .stdout
            .lines()
            .map(|line| serde_json::from_str(line).expect("each line is JSON"))
            .collect();
        assert_eq!(
            lines.len(),
            4,
            "three results and a summary: {}",
            run.stdout
        );
        let (summary, items) = lines.split_last().unwrap();
        for item in items {
            assert!(item.get(item_key).is_some(), "{item}");
            assert!(item.get(summary_key).is_none());
        }
        assert_eq!(summary["schemaVersion"], SCHEMA_VERSION);
        assert_eq!(summary[summary_key], 3);
        assert!(summary.get("sessions").is_none() && summary.get("hits").is_none());
    }
}

// ── 退出码与错误输出 ────────────────────────────────────────────────────

#[test]
#[serial]
fn usage_errors_exit_2() {
    if skip() {
        return;
    }
    let fx = Fixture::new();
    let run = fx.run(&["search"]);
    run.assert_error("usage", 2);
    fx.assert_golden("error_usage.json", &run);

    let cases: &[&[&str]] = &[
        &[],
        &["frobnicate"],
        &["list", "--bogus"],
        &["list", "--exclude-session", "x"],
        &["sync", "extra"],
        &["search", "a", "b"],
        &["search", "   "],
        &["search", "x", "--rank", "best"],
        &["search", "x", "--limit", "-1"],
        &["search", "x", "--sync-timeout", "soon"],
        &["list", "--since", "yesterday"],
        &["list", "--until", "2026-13-01"],
        &["list", "--limit"],
        &["list", "--limit", "1", "--limit", "2"],
        &["--json", "--jsonl", "list"],
        &["list", "--refresh=yes"],
    ];
    for args in cases {
        fx.run(args).assert_error("usage", 2);
    }
    // 参数错误时什么也不做：库没有被建
    assert!(!fx.index_path().exists());
}

#[test]
#[serial]
fn internal_errors_exit_1() {
    if skip() {
        return;
    }
    let fx = Fixture::new();
    // 配置目录是个文件：锁库与索引都打不开
    let file = fx.config.path().join("not-a-dir");
    std::fs::write(&file, "x").unwrap();
    let config = file.to_string_lossy().into_owned();
    let run = fx.run_raw(&["--config-dir", &config, "sync"]);
    run.assert_error("internal", 1);
    fx.assert_golden("error_internal.json", &run);
}

#[test]
#[serial]
fn search_with_the_switch_off_exits_3_without_syncing() {
    if skip() {
        return;
    }
    let fx = Fixture::new();
    fx.set_enabled(false);
    let run = fx.run(&["search", "rollout"]);
    run.assert_error("content_search_disabled", 3);
    fx.assert_golden("error_content_search_disabled.json", &run);
    // 没有同步，也没有建库
    assert!(!fx.index_path().exists());
}

#[test]
#[serial]
fn search_on_an_unbuilt_index_exits_3() {
    if skip() {
        return;
    }
    let fx = Fixture::new();
    let run = fx.run(&["search", "rollout", "--no-sync"]);
    run.assert_error("index_not_built", 3);
    fx.assert_golden("error_index_not_built.json", &run);

    // --sync-timeout 0：截止时间在扫描前就到了，不扫描，仍报未建立
    let zero = fx.run(&["search", "rollout", "--sync-timeout", "0"]);
    zero.assert_error("index_not_built", 3);
    assert_eq!(fx.scans.get(), 0);

    // 限时同步扫描完、正文同步没做完：仍报未建立，已写入的部分保留，下次接着做
    fx.scan_delay.set(Duration::from_millis(1_100));
    let timed_out = fx.run(&["search", "rollout", "--sync-timeout", "1"]);
    timed_out.assert_error("index_not_built", 3);
    assert_eq!(fx.scans.get(), 1);
    assert!(fx.index_path().exists());
    let list = meta::read_sessions(&MetaFilter::default()).unwrap();
    assert_eq!(list.total, 3, "the snapshot of the timed-out sync is kept");

    // 从未完整同步过：不会当作新鲜（skipped_fresh），照常同步
    fx.scan_delay.set(Duration::ZERO);
    let done = fx.run(&["search", "rollout"]);
    assert_eq!(done.code, 0, "{}", done.stdout);
    assert_eq!(done.json()["sync"], "completed");
}

#[test]
#[serial]
fn sync_while_the_app_runs_exits_5() {
    if skip() {
        return;
    }
    let fx = Fixture::new();
    fx.sync();
    fx.write_heartbeat();
    let run = fx.run(&["sync"]);
    run.assert_error("index_owned_by_app", 5);
    fx.assert_golden("error_index_owned_by_app.json", &run);
}

#[test]
#[serial]
fn sync_while_another_writer_holds_the_lease_exits_5() {
    if skip() {
        return;
    }
    let fx = Fixture::new();
    fx.sync();
    let _lease = fx.hold_lease();
    let started = Instant::now();
    let run = fx.run(&["sync"]);
    run.assert_error("index_busy", 5);
    assert!(started.elapsed() >= ownership::WRITER_LEASE_WAIT);
    fx.assert_golden("error_index_busy.json", &run);
}

#[test]
#[serial]
fn a_newer_index_format_exits_6_and_is_left_alone() {
    if skip() {
        return;
    }
    let fx = Fixture::new();
    fx.sync();
    let conn = Connection::open(fx.index_path()).unwrap();
    conn.pragma_update(None, "user_version", 8).unwrap();
    drop(conn);
    let before = std::fs::read(fx.index_path()).unwrap();

    // 刚同步过，但格式版本不同不算新鲜：照原流程报 index_newer
    let run = fx.run(&["search", "rollout"]);
    run.assert_error("index_newer", 6);
    fx.assert_golden("error_index_newer.json", &run);
    let cases: &[&[&str]] = &[
        &["sync"],
        &["list"],
        &["list", "--refresh"],
        &["search", "rollout", "--no-sync"],
    ];
    for args in cases {
        fx.run(args).assert_error("index_newer", 6);
    }
    assert_eq!(std::fs::read(fx.index_path()).unwrap(), before);
}

// ── search 搜索前同步的六种情况 ─────────────────────────────────────────

#[test]
#[serial]
fn search_skips_the_sync_while_the_app_runs() {
    if skip() {
        return;
    }
    let fx = Fixture::new();
    fx.sync();
    fx.move_clock_past_the_fresh_window();
    fx.write_heartbeat();
    // GUI 在运行时新增的会话：CLI 不同步，搜不到
    fx.add(&Session {
        id: "delta",
        project_dir: "/w/app",
        title: "New",
        last_active_at: 1_772_200_000_000,
        lines: &[("user", "A fresh rollout question")],
    });
    let run = fx.run(&["search", "rollout"]);
    assert_eq!(run.code, 0, "{}", run.stdout);
    let doc = run.json();
    assert_eq!(doc["sync"], "skipped_app_running");
    assert_eq!(doc["stale"], false);
    assert_eq!(run.session_ids("hits"), ["beta", "alpha", "gamma"]);
}

#[test]
#[serial]
fn search_skips_the_sync_with_the_no_sync_flag() {
    if skip() {
        return;
    }
    let fx = Fixture::new();
    fx.sync();
    fx.add(&Session {
        id: "delta",
        project_dir: "/w/app",
        title: "New",
        last_active_at: 1_772_200_000_000,
        lines: &[("user", "A fresh rollout question")],
    });
    let run = fx.run(&["search", "rollout", "--no-sync"]);
    assert_eq!(run.code, 0, "{}", run.stdout);
    assert_eq!(run.json()["sync"], "skipped_flag");
    assert_eq!(run.json()["stale"], false);
    assert_eq!(run.session_ids("hits"), ["beta", "alpha", "gamma"]);

    // 索引超过 15 分钟没同步过：标 stale
    fx.set_state(
        super::super::schema::CONTENT_SYNCED_AT,
        ownership::now_ms() - 16 * 60_000,
    );
    let old = fx.run(&["search", "rollout", "--no-sync"]);
    assert_eq!(old.json()["stale"], true);
}

#[test]
#[serial]
fn search_completes_the_sync_within_the_timeout() {
    if skip() {
        return;
    }
    let fx = Fixture::new();
    fx.sync();
    fx.set_state(super::super::schema::CONTENT_SYNCED_AT, 1);
    fx.add(&Session {
        id: "delta",
        project_dir: "/w/app",
        title: "New",
        last_active_at: 1_772_200_000_000,
        lines: &[("user", "A fresh rollout question")],
    });
    let run = fx.run(&["search", "rollout"]);
    assert_eq!(run.code, 0, "{}", run.stdout);
    let doc = run.json();
    assert_eq!(doc["sync"], "completed");
    assert_eq!(doc["stale"], false);
    assert!(doc["syncedAt"].is_string(), "{doc}");
    assert_eq!(run.session_ids("hits"), ["delta", "beta", "alpha", "gamma"]);
}

#[test]
#[serial]
fn search_reports_a_timed_out_sync_as_stale() {
    if skip() {
        return;
    }
    let fx = Fixture::new();
    fx.sync();
    fx.add(&Session {
        id: "delta",
        project_dir: "/w/app",
        title: "New",
        last_active_at: 1_772_200_000_000,
        lines: &[("user", "A fresh rollout question")],
    });
    fx.move_clock_past_the_fresh_window();
    let scans = fx.scans.get();
    let run = fx.run(&["search", "rollout", "--sync-timeout", "0"]);
    assert_eq!(run.code, 0, "{}", run.stdout);
    let doc = run.json();
    assert_eq!(doc["sync"], "timed_out");
    assert_eq!(doc["stale"], true);
    // 取得写入权时截止时间已到：不扫描，新会话还没收录
    assert_eq!(
        fx.scans.get(),
        scans,
        "no scan once the deadline has passed"
    );
    assert_eq!(run.session_ids("hits"), ["beta", "alpha", "gamma"]);
}

#[test]
#[serial]
fn search_skips_the_sync_while_another_writer_holds_the_lease() {
    if skip() {
        return;
    }
    let fx = Fixture::new();
    fx.sync();
    fx.move_clock_past_the_fresh_window();
    let _lease = fx.hold_lease();
    // 默认 --sync-timeout 是 10 秒，但等别的写者最多 1 秒
    let started = Instant::now();
    let run = fx.run(&["search", "rollout"]);
    let elapsed = started.elapsed();
    assert_eq!(run.code, 0, "{}", run.stdout);
    assert_eq!(run.json()["sync"], "skipped_busy");
    assert_eq!(run.json()["stale"], false);
    assert_eq!(run.session_ids("hits"), ["beta", "alpha", "gamma"]);
    assert!(elapsed >= search::PRE_SEARCH_LEASE_WAIT, "took {elapsed:?}");
    // 上限留出慢机器的余量，但小于 `sync` 子命令的等待上限
    assert!(elapsed < ownership::WRITER_LEASE_WAIT, "took {elapsed:?}");
}

#[test]
#[serial]
fn search_with_a_zero_sync_timeout_gives_up_on_a_held_lease_within_a_second() {
    if skip() {
        return;
    }
    let fx = Fixture::new();
    fx.sync();
    fx.move_clock_past_the_fresh_window();
    let _lease = fx.hold_lease();
    let started = Instant::now();
    let run = fx.run(&["search", "rollout", "--sync-timeout", "0"]);
    let elapsed = started.elapsed();
    assert_eq!(run.code, 0, "{}", run.stdout);
    assert_eq!(run.json()["sync"], "skipped_busy");
    assert!(elapsed < Duration::from_secs(1), "took {elapsed:?}");
    assert_eq!(run.session_ids("hits"), ["beta", "alpha", "gamma"]);
}

#[test]
#[serial]
fn search_gives_up_on_a_held_lease_within_its_sync_timeout() {
    if skip() {
        return;
    }
    let fx = Fixture::new();
    fx.sync();
    fx.move_clock_past_the_fresh_window();
    let _lease = fx.hold_lease();
    let started = Instant::now();
    let run = fx.run(&["search", "rollout", "--sync-timeout", "1"]);
    let elapsed = started.elapsed();
    assert_eq!(run.code, 0, "{}", run.stdout);
    assert_eq!(run.json()["sync"], "skipped_busy");
    assert!(elapsed >= Duration::from_secs(1), "took {elapsed:?}");
    // 上限留出慢机器的余量，但小于 `sync` 子命令的等待上限
    assert!(elapsed < ownership::WRITER_LEASE_WAIT, "took {elapsed:?}");
}

#[test]
#[serial]
fn time_spent_waiting_for_the_lease_counts_against_the_sync_timeout() {
    if skip() {
        return;
    }
    let fx = Fixture::new();
    fx.sync();
    fx.add(&Session {
        id: "delta",
        project_dir: "/w/app",
        title: "New",
        last_active_at: 1_772_200_000_000,
        lines: &[("user", "A fresh rollout question")],
    });
    fx.move_clock_past_the_fresh_window();
    // 别的写者 300ms 后释放租约；扫描要 800ms。截止时间从搜索前同步开始算，租约到手时还没到
    // 截止时间，照常扫描；扫描结束时已过 1 秒，第一个来源之前就停下。若等租约的时间不算在内，
    // 扫描之后还剩时间，同步会完成
    let lease = fx.hold_lease();
    let release = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(300));
        drop(lease);
    });
    fx.scan_delay.set(Duration::from_millis(800));
    let run = fx.run(&["search", "rollout", "--sync-timeout", "1"]);
    release.join().unwrap();
    assert_eq!(run.code, 0, "{}", run.stdout);
    let doc = run.json();
    assert_eq!(doc["sync"], "timed_out");
    assert_eq!(doc["stale"], true);
    assert_eq!(fx.scans.get(), 2, "the scan of fx.sync() and this one");
    assert_eq!(run.session_ids("hits"), ["beta", "alpha", "gamma"]);
}

#[test]
#[serial]
fn sync_ends_with_index_owned_by_app_when_the_app_starts_midway() {
    if skip() {
        return;
    }
    let fx = Fixture::new();
    fx.sync();
    fx.add(&Session {
        id: "delta",
        project_dir: "/w/app",
        title: "New",
        last_active_at: 1_772_200_000_000,
        lines: &[("user", "A fresh rollout question")],
    });
    // 取得写入权之后 GUI 启动：正文同步在第一个来源之前让出
    fx.heartbeat_on_scan.set(true);
    let run = fx.run(&["sync"]);
    run.assert_error("index_owned_by_app", 5);
    assert_eq!(run.json()["error"]["message"], YIELDED_MESSAGE);

    // 元数据快照已写入并保留；正文没有收录新会话，也没有记下新的完整同步
    let list = meta::read_sessions(&MetaFilter::default()).unwrap();
    assert_eq!(list.total, 4);
    fx.heartbeat_on_scan.set(false);
    let search = fx.run(&["search", "fresh", "--no-sync"]);
    assert_eq!(search.code, 0, "{}", search.stdout);
    assert_eq!(search.json()["totalSessions"], 0);
}

#[test]
#[serial]
fn search_reports_skipped_app_running_when_the_app_starts_during_its_sync() {
    if skip() {
        return;
    }
    let fx = Fixture::new();
    fx.sync();
    fx.add(&Session {
        id: "delta",
        project_dir: "/w/app",
        title: "New",
        last_active_at: 1_772_200_000_000,
        lines: &[("user", "A fresh rollout question")],
    });
    fx.move_clock_past_the_fresh_window();
    fx.heartbeat_on_scan.set(true);
    let run = fx.run(&["search", "rollout"]);
    assert_eq!(run.code, 0, "{}", run.stdout);
    let doc = run.json();
    assert_eq!(doc["sync"], "skipped_app_running");
    // 上一次完整同步不到 15 分钟
    assert_eq!(doc["stale"], false);
    assert_eq!(doc["skippedSources"], 0);
    // 在第一个来源之前就让出：新会话没收录
    assert_eq!(run.session_ids("hits"), ["beta", "alpha", "gamma"]);
}

#[test]
#[serial]
fn search_reuses_a_full_sync_less_than_a_minute_old() {
    if skip() {
        return;
    }
    let fx = Fixture::new();
    fx.sync();
    fx.add(&Session {
        id: "delta",
        project_dir: "/w/app",
        title: "New",
        last_active_at: 1_772_200_000_000,
        lines: &[("user", "A fresh rollout question")],
    });
    let scans = fx.scans.get();

    // 30 秒前（离 60 秒的界限留足余量，慢机器上也不会过期）：不同步、不扫描；只读判断，不取写入权，别的写者占着租约也不等
    fx.set_state(
        super::super::schema::CONTENT_SYNCED_AT,
        ownership::now_ms() - 30_000,
    );
    let lease = fx.hold_lease();
    let started = Instant::now();
    let fresh = fx.run(&["search", "rollout"]);
    let elapsed = started.elapsed();
    drop(lease);
    assert_eq!(fresh.code, 0, "{}", fresh.stdout);
    let doc = fresh.json();
    assert_eq!(doc["sync"], "skipped_fresh");
    assert_eq!(doc["stale"], false);
    assert_eq!(fx.scans.get(), scans, "a fresh index is not rescanned");
    assert!(elapsed < search::PRE_SEARCH_LEASE_WAIT, "took {elapsed:?}");
    assert_eq!(fresh.session_ids("hits"), ["beta", "alpha", "gamma"]);

    // 61 秒前：照常同步
    fx.set_state(
        super::super::schema::CONTENT_SYNCED_AT,
        ownership::now_ms() - 61_000,
    );
    let synced = fx.run(&["search", "rollout"]);
    assert_eq!(synced.code, 0, "{}", synced.stdout);
    let doc = synced.json();
    assert_eq!(doc["sync"], "completed");
    assert_eq!(doc["stale"], false);
    assert_eq!(fx.scans.get(), scans + 1);
    assert_eq!(
        synced.session_ids("hits"),
        ["delta", "beta", "alpha", "gamma"]
    );

    // 刚同步完：60 秒内再搜一次复用它
    let again = fx.run(&["search", "rollout"]);
    assert_eq!(again.json()["sync"], "skipped_fresh");
    assert_eq!(fx.scans.get(), scans + 1);

    // --no-sync 先于新鲜判断
    let flag = fx.run(&["search", "rollout", "--no-sync"]);
    assert_eq!(flag.json()["sync"], "skipped_flag");
}

#[test]
#[serial]
fn a_fresh_full_sync_takes_precedence_over_a_running_app() {
    if skip() {
        return;
    }
    let fx = Fixture::new();
    fx.sync();
    fx.write_heartbeat();
    let run = fx.run(&["search", "rollout"]);
    assert_eq!(run.code, 0, "{}", run.stdout);
    assert_eq!(run.json()["sync"], "skipped_fresh");
    fx.move_clock_past_the_fresh_window();
    let later = fx.run(&["search", "rollout"]);
    assert_eq!(later.json()["sync"], "skipped_app_running");
}

// ── 被跳过的来源与不完整的扫描 ──────────────────────────────────────────

#[test]
#[serial]
fn skipped_sources_make_search_incomplete_but_not_stale() {
    if skip() {
        return;
    }
    let fx = Fixture::new();
    fx.all_complete.set(true);
    fx.add_outside();

    // sync：校验不通过的来源计入 content.skippedSources，其余照常收录
    let sync = fx.run(&["sync"]);
    assert_eq!(sync.code, 0, "{}", sync.stdout);
    let content = &sync.json()["content"];
    assert_eq!(content["status"], "synced");
    assert_eq!(content["total"], 4);
    assert_eq!(content["changed"], 3);
    assert_eq!(content["skippedSources"], 1);

    // search 前的同步完成了，但有来源被跳过：不是 stale，而是 incomplete
    fx.move_clock_past_the_fresh_window();
    let completed = fx.run(&["search", "rollout"]);
    assert_eq!(completed.code, 0, "{}", completed.stdout);
    let doc = completed.json();
    assert_eq!(doc["sync"], "completed");
    assert_eq!(doc["skippedSources"], 1);
    assert_eq!(doc["incompleteProviders"], serde_json::json!([]));
    assert_eq!(doc["stale"], false);
    assert_eq!(doc["incomplete"], true);
    assert_eq!(completed.session_ids("hits"), ["beta", "alpha", "gamma"]);

    // 不同步时报出库里存的上一次完整同步的跳过数
    let no_sync = fx.run(&["search", "rollout", "--no-sync"]);
    assert_eq!(no_sync.json()["sync"], "skipped_flag");
    assert_eq!(no_sync.json()["skippedSources"], 1);
    assert_eq!(no_sync.json()["stale"], false);
    assert_eq!(no_sync.json()["incomplete"], true);
    fx.write_heartbeat();
    let app_running = fx.run(&["--jsonl", "search", "rollout"]);
    assert_eq!(app_running.code, 0, "{}", app_running.stdout);
    let summary: Value = serde_json::from_str(app_running.stdout.lines().last().unwrap()).unwrap();
    assert_eq!(summary["sync"], "skipped_app_running");
    assert_eq!(summary["skippedSources"], 1);
    assert_eq!(summary["stale"], false);
    assert_eq!(summary["incomplete"], true);

    // 下一轮完整同步全部成功后变回 0，两项都空时 incomplete 为 false
    fx.clear_heartbeat();
    fx.remove("outside");
    let clean = fx.run(&["sync"]);
    assert_eq!(clean.code, 0, "{}", clean.stdout);
    assert_eq!(clean.json()["content"]["skippedSources"], 0);
    let fresh = fx.run(&["search", "rollout", "--no-sync"]);
    let doc = fresh.json();
    assert_eq!(doc["skippedSources"], 0);
    assert_eq!(doc["incompleteProviders"], serde_json::json!([]));
    assert_eq!(doc["stale"], false);
    assert_eq!(doc["incomplete"], false);
}

#[test]
#[serial]
fn an_incomplete_provider_alone_makes_search_incomplete() {
    if skip() {
        return;
    }
    let fx = Fixture::new();
    // 夹具默认有一个来源扫描不完整，没有被跳过的来源
    fx.sync();
    let run = fx.run(&["search", "rollout", "--no-sync"]);
    assert_eq!(run.code, 0, "{}", run.stdout);
    let doc = run.json();
    assert_eq!(doc["skippedSources"], 0);
    assert_eq!(doc["incompleteProviders"], serde_json::json!([INCOMPLETE]));
    assert_eq!(doc["incomplete"], true);
    assert_eq!(doc["stale"], false);

    // 下一轮完整同步时所有来源都扫描完整：incompleteProviders 变空
    fx.all_complete.set(true);
    fx.sync();
    let clean = fx.run(&["--jsonl", "search", "rollout", "--no-sync"]);
    let summary: Value = serde_json::from_str(clean.stdout.lines().last().unwrap()).unwrap();
    assert_eq!(summary["incompleteProviders"], serde_json::json!([]));
    assert_eq!(summary["incomplete"], false);
}

#[test]
fn stale_follows_only_the_sync_state_and_the_age_of_the_index() {
    let now = 10 * search::STALE_AFTER.as_millis() as i64;
    let fresh = now - 60_000;
    let old = now - search::STALE_AFTER.as_millis() as i64 - 1;
    assert!(search::is_stale(SyncState::TimedOut, now, now));
    assert!(search::is_stale(SyncState::TimedOut, fresh, now));
    assert!(!search::is_stale(SyncState::Completed, old, now));
    for state in [
        SyncState::SkippedAppRunning,
        SyncState::SkippedFlag,
        SyncState::SkippedBusy,
        SyncState::SkippedFresh,
    ] {
        assert!(!search::is_stale(state, fresh, now), "{state:?}");
        assert!(search::is_stale(state, old, now), "{state:?}");
    }
}

#[test]
fn incomplete_means_skipped_sources_or_incomplete_providers() {
    let gemini = vec!["gemini".to_string()];
    assert!(search::is_incomplete(1, &[]));
    assert!(search::is_incomplete(0, &gemini));
    assert!(search::is_incomplete(2, &gemini));
    assert!(!search::is_incomplete(0, &[]));
}

// ── 过滤 ────────────────────────────────────────────────────────────────

#[test]
#[serial]
fn project_paths_resolve_against_the_current_directory() {
    if skip() {
        return;
    }
    let fx = Fixture::new();
    let inside = fx.cwd.path().join("proj");
    let nested = inside.join("sub");
    let sibling = fx.cwd.path().join("proj2");
    let project = |path: &Path| path.to_string_lossy().into_owned();
    for (id, dir, at) in [
        ("p1", &inside, 1_772_300_000_002),
        ("p2", &nested, 1_772_300_000_001),
        ("p3", &sibling, 1_772_300_000_000),
    ] {
        fx.add(&Session {
            id,
            project_dir: &project(dir),
            title: "Project",
            last_active_at: at,
            lines: &[("user", "rollout in a project")],
        });
    }
    fx.sync();
    for relative in ["proj", "./proj", "proj/", "proj2/../proj"] {
        let list = fx.run(&["list", "--project", relative]);
        assert_eq!(list.code, 0, "{}", list.stdout);
        assert_eq!(list.session_ids("sessions"), ["p1", "p2"], "{relative}");
        let search = fx.run(&["search", "rollout", "--no-sync", "--project", relative]);
        assert_eq!(search.code, 0, "{}", search.stdout);
        assert_eq!(search.session_ids("hits"), ["p1", "p2"], "{relative}");
    }
    let absolute = project(&sibling);
    let list = fx.run(&["list", "--project", &absolute]);
    assert_eq!(list.session_ids("sessions"), ["p3"]);
}

#[test]
#[serial]
fn exclude_session_drops_sessions_by_id_or_source_path() {
    if skip() {
        return;
    }
    let fx = Fixture::new();
    fx.sync();
    let beta_source = fx.sessions.borrow()[1].source_path.clone().unwrap();
    let run = fx.run(&[
        "search",
        "rollout",
        "--no-sync",
        "--exclude-session",
        "alpha",
        "--exclude-session",
        &beta_source,
        "--exclude-session",
        "gam",
    ]);
    assert_eq!(run.code, 0, "{}", run.stdout);
    assert_eq!(run.session_ids("hits"), ["gamma"]);
    assert_eq!(run.json()["totalSessions"], 1);
}

#[test]
#[serial]
fn search_can_be_limited_to_sessions() {
    if skip() {
        return;
    }
    let fx = Fixture::new();
    fx.sync();
    let beta_source = fx.sessions.borrow()[1].source_path.clone().unwrap();
    let run = fx.run(&["search", "rollout", "--no-sync", "--session", "alpha"]);
    assert_eq!(run.code, 0, "{}", run.stdout);
    assert_eq!(run.session_ids("hits"), ["alpha"]);
    assert_eq!(run.json()["totalSessions"], 1);
    // 按来源路径也能指定
    let by_path = fx.run(&["search", "rollout", "--no-sync", "--session", &beta_source]);
    assert_eq!(by_path.session_ids("hits"), ["beta"]);
    // 可重复
    let two = fx.run(&[
        "search",
        "rollout",
        "--no-sync",
        "--session",
        "gamma",
        "--session",
        "alpha",
    ]);
    assert_eq!(two.session_ids("hits"), ["alpha", "gamma"]);
    assert_eq!(two.json()["totalSessions"], 2);
    // 与 --exclude-session 同一个 id：为空
    let none = fx.run(&[
        "search",
        "rollout",
        "--no-sync",
        "--session",
        "alpha",
        "--exclude-session",
        "alpha",
    ]);
    assert_eq!(none.code, 0, "{}", none.stdout);
    assert_eq!(none.json()["hits"], serde_json::json!([]));
    assert_eq!(none.json()["totalSessions"], 0);
}

#[test]
#[serial]
fn snippet_count_and_length_are_adjustable() {
    if skip() {
        return;
    }
    let fx = Fixture::new();
    let long_text = format!("{} needle {}", "before ".repeat(40), "after ".repeat(40));
    let lines: Vec<(&str, &str)> = (0..8).map(|_| ("user", long_text.as_str())).collect();
    fx.add(&Session {
        id: "many",
        project_dir: "/w/many",
        title: "Many",
        last_active_at: 1_772_200_000_000,
        lines: &lines,
    });
    fx.sync();
    let search = |extra: &[&str]| {
        let mut args = vec!["search", "needle", "--no-sync"];
        args.extend_from_slice(extra);
        let run = fx.run(&args);
        assert_eq!(run.code, 0, "{}", run.stdout);
        run
    };
    let default = search(&[]);
    let hit = &default.json()["hits"][0];
    assert_eq!(hit["matchCount"], 8);
    assert_eq!(hit["snippets"].as_array().unwrap().len(), 3);
    let default_len = hit["snippets"][0]["text"].as_str().unwrap().chars().count();

    let none = search(&["--snippets", "0"]);
    let hit = &none.json()["hits"][0];
    assert!(hit.as_object().unwrap().get("snippets").is_none());
    assert_eq!(hit["matchCount"], 8);
    assert_eq!(none.json()["totalMatches"], 8);

    let five = search(&["--snippets", "5"]);
    assert_eq!(
        five.json()["hits"][0]["snippets"].as_array().unwrap().len(),
        5
    );
    let capped = search(&["--snippets", "99"]);
    assert_eq!(
        capped.json()["hits"][0]["snippets"]
            .as_array()
            .unwrap()
            .len(),
        8
    );

    let longer = search(&["--snippet-chars", "400"]);
    let text = longer.json()["hits"][0]["snippets"][0]["text"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(text.contains("needle"));
    assert!(text.chars().count() > default_len, "{text}");

    // 不带这两个参数与带上默认值的输出逐字节相同
    let explicit = search(&["--snippets", "3", "--snippet-chars", "120"]);
    assert_eq!(explicit.stdout, default.stdout);
}

// ── 范围：`--in` 与来源标注 ─────────────────────────────────────────────

/// 结果里与范围无关、`--in text` 必须与本 spec 之前相同的部分
fn hits_and_totals(run: &Run) -> (Value, Value, Value) {
    let doc = run.json();
    (
        doc["hits"].clone(),
        doc["totalSessions"].clone(),
        doc["totalMatches"].clone(),
    )
}

#[test]
#[serial]
fn search_defaults_to_every_scope_and_in_narrows_it() {
    if skip() {
        return;
    }
    // 本 spec 之前：索引里只有正文。先只写 `delta` 的两条正文消息（工具记录接在它们之后，
    // 加上去不改变正文消息的序号），记下各个查询的结果
    let fx = Fixture::new();
    fx.add(&KAPPA);
    fx.add(&DELTA);
    fx.sync();
    let queries = ["migrate", "index", "rollout", "mi"];
    let search = |extra: &[&str], query: &str| {
        let mut args = vec!["search", query, "--no-sync"];
        args.extend_from_slice(extra);
        let run = fx.run(&args);
        assert_eq!(run.code, 0, "{args:?}: {}", run.stdout);
        run
    };
    let before: Vec<_> = queries
        .iter()
        .map(|query| hits_and_totals(&search(&[], query)))
        .collect();

    // 加上工具记录与子代理转录
    fx.add_records(DELTA.id, &DELTA, &delta_tool_records());
    fx.remove_duplicate_of(DELTA.id);
    fx.sync();
    fx.add_delta_agent();

    for (query, before) in queries.iter().zip(&before) {
        // 默认搜三个范围；1–2 个 ASCII 字符的查询不搜 `tool`（D109）
        let (all, narrowed) = if *query == "mi" {
            (&["text", "agent"][..], &["agent"][..])
        } else {
            (&["text", "tool", "agent"][..], &["tool", "agent"][..])
        };
        let default = search(&[], query);
        assert_eq!(default.json()["in"], serde_json::json!(all), "{query}");
        // `--in text` 与本 spec 之前相同
        let text = search(&["--in", "text"], query);
        assert_eq!(text.json()["in"], serde_json::json!(["text"]));
        assert_eq!(&hits_and_totals(&text), before, "{query}");
        // 逗号连接与重复给出等价，顺序与重复无关；`all` 是三者全选
        let joined = search(&["--in", "tool,agent"], query);
        assert_eq!(joined.json()["in"], serde_json::json!(narrowed), "{query}");
        for same in [
            &["--in", "tool", "--in", "agent"][..],
            &["--in", "agent,tool"],
            &["--in", "agent", "--in", "tool,agent"],
        ] {
            assert_eq!(search(same, query).stdout, joined.stdout, "{same:?}");
        }
        for all in [
            &["--in", "all"][..],
            &["--in", "text,tool,agent"],
            &["--in", "tool,all"],
        ] {
            assert_eq!(search(all, query).stdout, default.stdout, "{all:?}");
        }
    }
    // 三个范围都搜到的比只搜正文多
    let default = search(&[], "migrate").json();
    let text = search(&["--in", "text"], "migrate").json();
    assert_eq!(text["totalMatches"], 2);
    assert_eq!(default["totalMatches"], 5);

    for bad in ["nope", "", "text,", "Text", "output"] {
        let run = fx.run(&["search", "migrate", "--no-sync", "--in", bad]);
        run.assert_error("usage", 2);
        assert!(run.stdout.contains("--in"), "{bad:?}: {}", run.stdout);
    }
    let cwd = Path::new("/work");
    let Ok(Parsed::Run(invocation)) = parse(&["search", "q"], cwd, 0) else {
        panic!("parse failed");
    };
    let Command::Search(parsed) = invocation.command else {
        panic!("not a search");
    };
    assert_eq!(parsed.scopes, index::SearchScope::ALL);
    let help = fx.run_raw(&["--help"]).stdout;
    assert!(help.contains("--in <scopes>"), "{help}");
}

#[test]
#[serial]
fn short_ascii_query_reports_the_scopes_actually_searched() {
    if skip() {
        return;
    }
    let fx = Fixture::new();
    // 正文与工具行里都有 `ab` 与 `心跳`
    let call = serde_json::json!({
        "sessionId": "sigma",
        "type": "assistant",
        "message": { "role": "assistant", "content": [{
            "type": "tool_use",
            "id": "toolu_1",
            "name": "Bash",
            "input": { "command": "echo ab 心跳" },
        }] },
    });
    let sigma = Session {
        id: "sigma",
        project_dir: "/w/sigma",
        title: "Heartbeat",
        last_active_at: 1_772_260_000_000,
        lines: &[("user", "ab 心跳")],
    };
    fx.add_records(sigma.id, &sigma, &[call]);
    fx.sync();

    let search = |args: &[&str]| {
        let run = fx.run(args);
        assert_eq!(run.code, 0, "{args:?}: {}", run.stdout);
        run.json()
    };
    let short = search(&["search", "ab", "--no-sync"]);
    assert_eq!(short["in"], serde_json::json!(["text", "agent"]));
    assert_eq!(short["totalMatches"], 1);
    assert!(short["hits"][0].get("matchIn").is_none(), "{short}");
    let narrowed = search(&["search", "ab", "--no-sync", "--in", "text,tool"]);
    assert_eq!(narrowed["in"], serde_json::json!(["text"]));

    // 只剩 `tool` 可搜：用法错误，不论之前要不要同步
    for args in [
        &["search", "ab", "--in", "tool"][..],
        &["search", "a", "--in", "tool", "--no-sync"],
    ] {
        let run = fx.run(args);
        run.assert_error("usage", 2);
        let message = run.json()["error"]["message"].clone();
        let message = message.as_str().unwrap();
        assert!(message.contains("`tool`"), "{message}");
        assert!(message.contains("1 or 2 ASCII characters"), "{message}");
    }

    // 其余查询照常搜 `tool`
    for query in ["心跳", "b 心跳", "echo"] {
        let doc = search(&["search", query, "--no-sync", "--in", "tool"]);
        assert_eq!(doc["in"], serde_json::json!(["tool"]), "{query}");
        assert_eq!(doc["totalMatches"], 1, "{query}");
        assert_eq!(doc["hits"][0]["matchIn"], serde_json::json!({"tool": 1}));
    }
    let both = search(&["search", "心跳", "--no-sync"]);
    assert_eq!(both["in"], serde_json::json!(["text", "tool", "agent"]));
    assert_eq!(both["totalMatches"], 2);
}

#[test]
#[serial]
fn snippets_are_labelled_with_their_scope() {
    if skip() {
        return;
    }
    let fx = scoped_fixture();
    for tier in [&[][..], &["--full"]] {
        let mut args = vec!["search", "migrate", "--no-sync"];
        args.extend_from_slice(tier);
        let run = fx.run(&args);
        assert_eq!(run.code, 0, "{}", run.stdout);
        let doc = run.json();
        assert_eq!(run.session_ids("hits"), ["delta", "kappa"]);
        assert_eq!(doc["totalSessions"], 2);
        assert_eq!(doc["textSessions"], 2);

        // delta：正文 1 条、工具 1 条、子代理 2 条
        let delta = &doc["hits"][0];
        assert_eq!(delta["matchCount"], 4);
        assert_eq!(delta["matchIn"], serde_json::json!({"tool": 1, "agent": 2}));
        let snippets = delta["snippets"].as_array().unwrap();
        assert_eq!(snippets.len(), 3);
        // 正文摘录没有 `in`、`agent` 键
        assert!(snippets[0].get("in").is_none(), "{}", snippets[0]);
        assert!(snippets[0].get("agent").is_none());
        assert_eq!(snippets[0]["messageIndex"], 0);
        assert_eq!(snippets[0]["role"], "user");
        // 工具摘录：失败的工具结果，所在消息不是 Agent 发的，`role` 为 `tool`
        assert_eq!(snippets[1]["in"], "tool");
        assert_eq!(snippets[1]["role"], "tool");
        assert_eq!(snippets[1]["messageIndex"], 3);
        assert!(snippets[1].get("agent").is_none());
        assert!(snippets[1]["text"].as_str().unwrap().contains("[error]"));
        // 子代理摘录：带 `agent`，`messageIndex` 是那份转录里的序号（最近的在前）
        assert_eq!(snippets[2]["in"], "agent");
        assert_eq!(snippets[2]["agent"], DELTA_AGENT);
        assert_eq!(snippets[2]["messageIndex"], 1);
        assert_eq!(snippets[2]["role"], "assistant");

        // kappa：全是正文命中，没有 `matchIn` 键
        let kappa = &doc["hits"][1];
        assert_eq!(kappa["matchCount"], 1);
        assert!(kappa.get("matchIn").is_none(), "{kappa}");
        assert!(kappa["snippets"][0].get("in").is_none());
    }

    // 只搜非正文范围：`matchIn` 等于 `matchCount`，`textSessions` 为 0
    let run = fx.run(&["search", "migrate", "--no-sync", "--in", "tool,agent"]);
    let doc = run.json();
    assert_eq!(run.session_ids("hits"), ["delta"]);
    assert_eq!(doc["textSessions"], 0);
    assert_eq!(doc["totalSessions"], 1);
    assert_eq!(doc["hits"][0]["matchCount"], 3);
    assert_eq!(
        doc["hits"][0]["matchIn"],
        serde_json::json!({"tool": 1, "agent": 2})
    );
    // `matchIn` 只列大于 0 的范围
    let tool = fx
        .run(&["search", "migrate", "--no-sync", "--in", "tool"])
        .json();
    assert_eq!(tool["hits"][0]["matchIn"], serde_json::json!({"tool": 1}));
    let agent = fx
        .run(&["search", "migrate", "--no-sync", "--in", "agent"])
        .json();
    assert_eq!(agent["hits"][0]["matchIn"], serde_json::json!({"agent": 2}));
    // 只搜正文：没有 `matchIn`、摘录没有 `in`
    let text = fx
        .run(&["search", "migrate", "--no-sync", "--in", "text"])
        .json();
    assert_eq!(text["textSessions"], 2);
    for hit in text["hits"].as_array().unwrap() {
        assert!(hit.get("matchIn").is_none(), "{hit}");
        for snippet in hit["snippets"].as_array().unwrap() {
            assert!(snippet.get("in").is_none(), "{snippet}");
        }
    }

    // `textSessions` 是截断前的统计，受过滤条件影响
    let limited = fx
        .run(&["search", "migrate", "--no-sync", "--limit", "1"])
        .json();
    assert_eq!(limited["textSessions"], 2);
    assert_eq!(limited["truncated"], true);
    let filtered = fx
        .run(&["search", "migrate", "--no-sync", "--project", "/w/docs"])
        .json();
    assert_eq!(filtered["textSessions"], 1);
    assert_eq!(filtered["totalSessions"], 1);

    // JSONL：顶层的 `in`、`textSessions` 在最后一行的汇总里，结果行里没有
    let jsonl = fx.run(&["search", "migrate", "--no-sync", "--jsonl"]);
    let lines: Vec<Value> = jsonl
        .stdout
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    let (summary, items) = lines.split_last().unwrap();
    assert_eq!(summary["in"], serde_json::json!(["text", "tool", "agent"]));
    assert_eq!(summary["textSessions"], 2);
    assert_eq!(
        items[0]["matchIn"],
        serde_json::json!({"tool": 1, "agent": 2})
    );
    for item in items {
        assert!(item.get("textSessions").is_none() && item.get("in").is_none());
    }

    // 键的顺序：顶层 `in` 紧跟 `rank`，`textSessions` 紧跟 `totalSessions`；摘录里
    // `role`、`in`、`agent`、`text`；命中里 `matchCount`、`matchIn`、`snippets`
    let stdout = fx.run(&["search", "migrate", "--no-sync"]).stdout;
    for ordered in [
        r#""rank":"recent","in":["text","tool","agent"],"hits":"#,
        r#""totalSessions":2,"textSessions":2,"totalMatches":5,"#,
        r#""role":"assistant","in":"agent","agent":"agent-a1","text":"#,
        r#""matchCount":4,"matchIn":{"tool":1,"agent":2},"snippets":"#,
    ] {
        assert!(stdout.contains(ordered), "{ordered} not in {stdout}");
    }
}

#[test]
#[serial]
fn show_tool_rows_are_redacted() {
    if skip() {
        return;
    }
    // 夹具里带令牌的命令（`delta` 的 4 号消息）在 `search --in tool` 与 `show --tools` 的输出里
    // 都不含原值
    let fx = scoped_fixture();
    for args in [
        &["search", "deploy", "--no-sync", "--in", "tool"][..],
        &[
            "search",
            "Authorization",
            "--no-sync",
            "--in",
            "tool",
            "--full",
        ],
        &["search", "Bearer", "--no-sync", "--snippet-chars", "2000"],
    ] {
        let run = fx.run(args);
        assert_eq!(run.code, 0, "{args:?}: {}", run.stdout);
        assert_eq!(run.session_ids("hits"), ["delta"], "{args:?}");
        let snippet = &run.json()["hits"][0]["snippets"][0];
        assert_eq!(snippet["in"], "tool", "{args:?}");
        let text = snippet["text"].as_str().unwrap();
        assert!(text.contains("[REDACTED]"), "{args:?}: {text}");
        assert!(text.contains("Bearer"), "{args:?}: {text}");
        assert!(
            !run.stdout.contains(DELTA_TOKEN),
            "{args:?}: {}",
            run.stdout
        );
        assert!(!run.stdout.contains("Zq7XyLm4"), "{args:?}: {}", run.stdout);
    }
    // 令牌本身搜不到
    let run = fx.run(&["search", "Zq7XyLm4", "--no-sync"]);
    assert_eq!(run.code, 0, "{}", run.stdout);
    assert_eq!(run.json()["totalSessions"], 0);

    // `show`：带 `--tools` 读整个会话，以及不带 `--tools` 以这条只有工具行的消息为中心；
    // 不截断、两档都一样
    for args in [
        &["show", "--session", "delta", "--tools", "--max-chars", "0"][..],
        &["show", "--session", "delta", "--tools", "--full"],
        &["show", "--session", "delta", "--around", "4", "-n", "0"],
        &[
            "show",
            "--session",
            "delta",
            "--around",
            "4",
            "-n",
            "0",
            "--max-chars",
            "40",
            "--match",
            "Bearer",
        ],
    ] {
        let run = fx.run(args);
        assert_eq!(run.code, 0, "{args:?}: {}", run.stdout);
        let doc = run.json();
        let row = doc["messages"]
            .as_array()
            .unwrap()
            .iter()
            .find(|message| message["messageIndex"] == 4)
            .unwrap_or_else(|| panic!("{args:?}: no message 4 in {}", run.stdout))
            .clone();
        assert_eq!(row["in"], "tool", "{args:?}");
        assert_eq!(row["role"], "assistant", "{args:?}");
        assert!(
            row["text"].as_str().unwrap().contains("[REDACTED]"),
            "{args:?}: {row}"
        );
        assert!(
            !run.stdout.contains(DELTA_TOKEN),
            "{args:?}: {}",
            run.stdout
        );
        assert!(!run.stdout.contains("Zq7XyLm4"), "{args:?}: {}", run.stdout);
    }
}

#[test]
#[serial]
fn list_pages_with_offset() {
    if skip() {
        return;
    }
    let fx = Fixture::new();
    fx.add_echo_and_zeta();
    fx.sync();
    let all = fx.run(&["list", "--full"]);
    let all_json = all.json();
    assert!(all_json.get("nextOffset").is_none());
    let expected = all_json["sessions"].as_array().unwrap().clone();
    assert_eq!(expected.len(), 6);

    let page_through = |args: &[&str]| {
        let mut pages: Vec<Value> = Vec::new();
        let mut offset = 0u64;
        loop {
            let offset_arg = offset.to_string();
            let mut full_args = vec!["list", "--full", "--limit", "2", "--offset", &offset_arg];
            full_args.extend_from_slice(args);
            let run = fx.run(&full_args);
            assert_eq!(run.code, 0, "{}", run.stdout);
            let doc = run.json();
            assert_eq!(doc["total"], 6);
            pages.extend(doc["sessions"].as_array().unwrap().iter().cloned());
            match doc.get("nextOffset") {
                Some(next) => {
                    assert_eq!(doc["truncated"], true);
                    assert_eq!(next, &Value::from(offset + 2));
                    offset = next.as_u64().unwrap();
                }
                None => {
                    assert_eq!(doc["truncated"], false);
                    break;
                }
            }
        }
        pages
    };
    assert_eq!(page_through(&[]), expected);

    // 越过末尾：空页，没有 nextOffset
    let beyond = fx.run(&["list", "--offset", "10"]);
    assert_eq!(beyond.code, 0, "{}", beyond.stdout);
    assert_eq!(beyond.json()["sessions"], serde_json::json!([]));
    assert_eq!(beyond.json()["total"], 6);
    assert_eq!(beyond.json()["truncated"], false);
    assert!(beyond.json().get("nextOffset").is_none());

    // 没有写入权：GUI 在运行时 `--refresh` 的扫描结果不入库，翻页结果相同
    fx.write_heartbeat();
    let mut memory_pages: Vec<Value> = Vec::new();
    for offset in ["0", "2", "4"] {
        let run = fx.run(&[
            "list",
            "--full",
            "--refresh",
            "--limit",
            "2",
            "--offset",
            offset,
        ]);
        assert_eq!(run.code, 0, "{}", run.stdout);
        memory_pages.extend(run.json()["sessions"].as_array().unwrap().iter().cloned());
    }
    let strip = |sessions: &[Value]| -> Vec<Value> {
        sessions
            .iter()
            .map(|session| session["sessionId"].clone())
            .collect()
    };
    assert_eq!(strip(&memory_pages), strip(&expected));
    let second = fx.run(&["list", "--refresh", "--limit", "2", "--offset", "2"]);
    assert_eq!(second.json()["nextOffset"], 4);
    assert_eq!(second.json()["truncated"], true);
    let last = fx.run(&["list", "--refresh", "--limit", "2", "--offset", "4"]);
    assert!(last.json().get("nextOffset").is_none());
}

#[test]
#[serial]
fn new_search_and_list_options_reject_bad_values() {
    if skip() {
        return;
    }
    let fx = Fixture::new();
    let cases: &[&[&str]] = &[
        &["search", "x", "--snippets", "x"],
        &["search", "x", "--snippets", "-1"],
        &["search", "x", "--snippet-chars", "wide"],
        &["search", "x", "--offset", "1"],
        &["list", "--offset", "-1"],
        &["list", "--offset", "x"],
        &["list", "--session", "x"],
        &["list", "--snippets", "1"],
    ];
    for args in cases {
        fx.run(args).assert_error("usage", 2);
    }
    assert!(!fx.index_path().exists());
}

#[test]
#[serial]
fn list_and_search_filter_by_provider_time_and_limit() {
    if skip() {
        return;
    }
    let fx = Fixture::new();
    fx.sync();
    let since = "2026-02-25T06:13:20Z"; // = 1_772_000_000_000
    let list = fx.run(&["list", "--since", since]);
    assert_eq!(list.session_ids("sessions"), ["beta", "alpha"]);
    let list = fx.run(&["list", "--until", since, "--provider", "claude"]);
    assert_eq!(list.session_ids("sessions"), ["gamma"]);
    let list = fx.run(&["list", "--provider", "codex"]);
    assert_eq!(list.json()["total"], 0);
    let search = fx.run(&["search", "rollout", "--no-sync", "--since", since]);
    assert_eq!(search.session_ids("hits"), ["beta", "alpha"]);
    let search = fx.run(&["search", "rollout", "--no-sync", "--limit", "1"]);
    assert_eq!(search.session_ids("hits"), ["beta"]);
    assert_eq!(search.json()["totalSessions"], 3);
    assert_eq!(search.json()["truncated"], true);
    // 相对时间：夹具的会话都早于 1 天前
    let recent = fx.run(&["list", "--since", "1d"]);
    assert_eq!(recent.json()["total"], 0);
}

#[test]
#[serial]
fn until_with_a_bare_date_includes_that_whole_day_and_since_starts_at_midnight() {
    if skip() {
        return;
    }
    let fx = Fixture::new();
    let midnight = local_midnight(2026, 3, 6);
    let next_midnight = local_midnight(2026, 3, 7);
    let late = |id: &'static str, at: i64| Session {
        id,
        project_dir: "/w/day",
        title: id,
        last_active_at: at,
        lines: &[("user", "daybound rollout")],
    };
    fx.add(&late("before", midnight - 60_000));
    fx.add(&late("day_start", midnight));
    fx.add(&late("day_end", next_midnight - 60_000));
    fx.add(&late("next_day", next_midnight + 60_000));
    fx.sync();
    let project = ["--project", "/w/day"];
    let ids = |run: Run| {
        let mut ids = run.session_ids("sessions");
        ids.sort();
        ids
    };
    let until = fx.run(&["list", "--until", "2026-03-06", project[0], project[1]]);
    assert_eq!(ids(until), ["before", "day_end", "day_start"]);
    let since = fx.run(&["list", "--since", "2026-03-06", project[0], project[1]]);
    assert_eq!(ids(since), ["day_end", "day_start", "next_day"]);
    // 带具体时间的 --until 按该时间
    let at = chrono::DateTime::from_timestamp_millis(midnight + 1_000)
        .unwrap()
        .to_rfc3339();
    let timed = fx.run(&["list", "--until", &at, project[0], project[1]]);
    assert_eq!(ids(timed), ["before", "day_start"]);
    // search 与 list 同一套解析
    let search = fx.run(&[
        "search",
        "daybound",
        "--no-sync",
        "--until",
        "2026-03-06",
        project[0],
        project[1],
    ]);
    let mut hits = search.session_ids("hits");
    hits.sort();
    assert_eq!(hits, ["before", "day_end", "day_start"]);
}

#[test]
#[serial]
fn a_hit_without_metadata_has_no_session_id_but_is_counted() {
    if skip() {
        return;
    }
    let fx = Fixture::new();
    fx.sync();
    let conn = Connection::open(fx.index_path()).expect("open index");
    conn.execute("DELETE FROM session_meta WHERE session_id = 'gamma'", [])
        .expect("drop meta row");
    drop(conn);
    let run = fx.run(&["search", "rollout", "--no-sync"]);
    assert_eq!(run.code, 0, "{}", run.stdout);
    let doc = run.json();
    assert_eq!(doc["totalSessions"], 3);
    let hits = doc["hits"].as_array().unwrap();
    assert_eq!(hits.len(), 3);
    let bare: Vec<&Value> = hits
        .iter()
        .filter(|hit| hit.get("sessionId").is_none())
        .collect();
    assert_eq!(bare.len(), 1, "{}", run.stdout);
    assert_eq!(bare[0]["providerId"], "claude");
    assert!(bare[0]["sourcePath"].as_str().is_some());
    // list 的元素仍然一定有 sessionId
    let list = fx.run(&["list"]);
    assert_eq!(list.session_ids("sessions").len(), 2);
}

// ── 两档输出、同 id 组与错误输出 ────────────────────────────────────────

/// 一个结果元素（会话对象或命中）里的键
fn keys_of(item: &Value) -> Vec<String> {
    item.as_object()
        .expect("an object")
        .keys()
        .cloned()
        .collect()
}

/// 整个输出里出现过的键（递归）
fn all_keys(value: &Value, keys: &mut HashSet<String>) {
    match value {
        Value::Object(map) => {
            for (key, inner) in map {
                keys.insert(key.clone());
                all_keys(inner, keys);
            }
        }
        Value::Array(items) => items.iter().for_each(|item| all_keys(item, keys)),
        _ => {}
    }
}

/// 夹具里来源路径为 `source` 的会话元数据
fn meta_by_source(fx: &Fixture, source: &str) -> SessionMeta {
    fx.sessions
        .borrow()
        .iter()
        .find(|meta| meta.source_path.as_deref() == Some(source))
        .unwrap_or_else(|| panic!("no fixture session at {source}"))
        .clone()
}

/// `--full` 的会话对象去掉 `sessionRecords` 后，与 `SessionMeta` 的序列化逐字节相同：后者的
/// 字段、顺序与省略规则就是本 spec 之前 CLI 会话对象的写法，所以 `--full` 只多出 `sessionRecords`
fn assert_full_session(fx: &Fixture, item: &Value, extra: &[&str]) {
    let mut object = item.as_object().expect("an object").clone();
    // shift_remove 保持其余键的顺序
    object.shift_remove("sessionRecords");
    for key in extra {
        object.shift_remove(*key);
    }
    let source = object["sourcePath"]
        .as_str()
        .expect("sourcePath")
        .to_string();
    // 时间字段只是类型变了（毫秒数 → RFC 3339 字符串，D93），键与顺序仍相同
    let mut expected = serde_json::to_value(meta_by_source(fx, &source)).unwrap();
    for key in ["createdAt", "lastActiveAt"] {
        if let Some(ms) = expected.get(key).and_then(Value::as_i64) {
            expected[key] = Value::String(rfc3339_at_8(ms));
        }
    }
    assert_eq!(
        serde_json::to_string(&object).unwrap(),
        serde_json::to_string(&expected).unwrap()
    );
}

#[test]
#[serial]
fn default_output_is_compact_and_full_restores_every_field() {
    if skip() {
        return;
    }
    let fx = Fixture::new();
    fx.add_echo_and_zeta();
    fx.sync();
    let unique = ["alpha", "beta", "gamma"];
    let list = fx.run(&["list"]);
    let search = fx.run(&["search", "rollout", "--no-sync"]);
    let show = fx.run(&["show", "--session", "beta", "--around", "0"]);
    for (run, key) in [(&list, "sessions"), (&search, "hits")] {
        assert_eq!(run.code, 0, "{}", run.stdout);
        let doc = run.json();
        for item in doc[key].as_array().unwrap() {
            let id = item["sessionId"].as_str().unwrap();
            if unique.contains(&id) {
                let keys = keys_of(item);
                assert!(
                    !keys.contains(&"sourcePath".to_string())
                        && !keys.contains(&"createdAt".to_string())
                        && !keys.contains(&"sessionRecords".to_string()),
                    "{item}"
                );
            }
        }
    }
    assert_eq!(show.code, 0, "{}", show.stdout);
    // `show` 的会话在精简档也带 `resumeCommand`（D91）；`list` / `search` 的精简档不带
    assert_eq!(
        keys_of(&show.json()["session"]),
        [
            "providerId",
            "sessionId",
            "title",
            "projectDir",
            "lastActiveAt",
            "resumeCommand"
        ]
    );
    for (run, resume) in [(&list, false), (&search, false), (&show, true)] {
        let mut keys = HashSet::new();
        all_keys(&run.json(), &mut keys);
        for absent in ["summary", "highlights"] {
            assert!(!keys.contains(absent), "`{absent}` in {}", run.stdout);
        }
        assert_eq!(keys.contains("resumeCommand"), resume, "{}", run.stdout);
    }

    // --full：全部字段；可以出现在任何位置
    let full_list = fx.run(&["list", "--full"]);
    assert_eq!(full_list.code, 0, "{}", full_list.stdout);
    assert_eq!(fx.run(&["--full", "list"]).stdout, full_list.stdout);
    let doc = full_list.json();
    let sessions = doc["sessions"].as_array().unwrap();
    assert_eq!(sessions.len(), 6);
    for item in sessions {
        assert_full_session(&fx, item, &[]);
    }
    let full_search = fx.run(&["search", "rollout", "--no-sync", "--full"]);
    assert_eq!(full_search.code, 0, "{}", full_search.stdout);
    let doc = full_search.json();
    for hit in doc["hits"].as_array().unwrap() {
        assert_full_session(&fx, hit, &["matchCount", "snippets"]);
        for snippet in hit["snippets"].as_array().unwrap() {
            assert!(snippet["highlights"].is_array(), "{snippet}");
        }
    }
    let full_show = fx.run(&["show", "--full", "--session", "beta", "--around", "0"]);
    assert_eq!(full_show.code, 0, "{}", full_show.stdout);
    assert_full_session(&fx, &full_show.json()["session"], &[]);
    // summary 与 resumeCommand 在 --full 下出现
    let mut keys = HashSet::new();
    all_keys(&full_list.json(), &mut keys);
    assert!(keys.contains("summary") && keys.contains("resumeCommand"));
    // 消息与汇总字段两档相同
    let doc = show.json();
    let full_doc = full_show.json();
    assert_eq!(doc["messages"], full_doc["messages"]);
    assert_eq!(doc["totalMessages"], full_doc["totalMessages"]);
    // sync 不受影响
    let sync = fx.run(&["--full", "sync"]);
    assert_eq!(sync.code, 0, "{}", sync.stdout);
    assert_eq!(keys_of(&sync.json()), keys_of(&fx.run(&["sync"]).json()));
}

/// 结果元素里每条的 (sessionId, sessionRecords, 有没有 sourcePath)
fn flags(run: &Run, key: &str) -> Vec<(String, Option<u64>, bool)> {
    assert_eq!(run.code, 0, "{}", run.stdout);
    run.json()[key]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| {
            (
                item["sessionId"].as_str().unwrap().to_string(),
                item["sessionRecords"].as_u64(),
                item.get("sourcePath").is_some(),
            )
        })
        .collect()
}

fn flagged(id: &str, records: Option<u64>, source: bool) -> (String, Option<u64>, bool) {
    (id.to_string(), records, source)
}

#[test]
#[serial]
fn sessions_sharing_an_id_are_flagged_and_carry_their_source_path() {
    if skip() {
        return;
    }
    let fx = Fixture::new();
    fx.add_echo_and_zeta();
    fx.sync();
    let expected = vec![
        flagged("beta", None, false),
        flagged("echo", Some(2), true),
        flagged("alpha", None, false),
        flagged("echo", Some(2), true),
        flagged("gamma", None, false),
        flagged("zeta", None, false),
    ];
    assert_eq!(flags(&fx.run(&["list"]), "sessions"), expected);
    assert_eq!(
        flags(&fx.run(&["search", "rollout", "--no-sync"]), "hits"),
        expected
    );
    // --full 也有 sessionRecords
    assert_eq!(
        flags(&fx.run(&["--full", "list"]), "sessions")[1],
        flagged("echo", Some(2), true)
    );

    // 组的大小按整张表计：过滤到只剩其中一条（--provider 加 --project）、--limit 截掉另一条时仍是 2
    let one = ["--provider", "claude", "--project", "/w/echo/one"];
    assert_eq!(
        flags(&fx.run(&[&["list"][..], &one[..]].concat()), "sessions"),
        [flagged("echo", Some(2), true)]
    );
    assert_eq!(
        flags(
            &fx.run(&[&["search", "rollout", "--no-sync"][..], &one[..]].concat()),
            "hits"
        ),
        [flagged("echo", Some(2), true)]
    );
    assert_eq!(
        flags(&fx.run(&["list", "--limit", "2"]), "sessions"),
        [flagged("beta", None, false), flagged("echo", Some(2), true)]
    );
    assert_eq!(
        flags(
            &fx.run(&["search", "rollout", "--no-sync", "--limit", "2"]),
            "hits"
        ),
        [flagged("beta", None, false), flagged("echo", Some(2), true)]
    );
    // show --source 读组里的一条：session 也带 sessionRecords 与 sourcePath
    let source = fx.sessions.borrow()[3].source_path.clone().unwrap();
    let show = fx.run(&["show", "--provider", "claude", "--source", &source]);
    assert_eq!(show.code, 0, "{}", show.stdout);
    assert_eq!(show.json()["session"]["sessionRecords"], 2);
    assert_eq!(show.json()["session"]["sourcePath"], source.as_str());

    // 内存路径（GUI 在运行，扫描结果不入库）：按本次扫描计。扫描里多一条 echo，库里没有
    fx.write_heartbeat();
    fx.add_file(
        "echo-3",
        &Session {
            last_active_at: 1_771_000_000_000,
            ..ECHO_TWO
        },
    );
    let memory = flags(&fx.run(&["list", "--refresh"]), "sessions");
    assert_eq!(memory.len(), 7);
    for (id, records, source) in &memory {
        assert_eq!(*records, (id == "echo").then_some(3), "{memory:?}");
        assert_eq!(*source, id == "echo", "{memory:?}");
    }
    assert_eq!(
        flags(
            &fx.run(&[&["list", "--refresh"][..], &one[..]].concat()),
            "sessions"
        ),
        [flagged("echo", Some(3), true)]
    );
    // 读库的路径仍按库里的整张表计
    assert_eq!(
        flags(&fx.run(&["list"]), "sessions")[1],
        flagged("echo", Some(2), true)
    );

    // 读同 id 组失败：没有 sessionRecords，精简档每条都带 sourcePath
    fx.fail_id_groups.set(true);
    for (run, key) in [
        (fx.run(&["list"]), "sessions"),
        (fx.run(&["search", "rollout", "--no-sync"]), "hits"),
    ] {
        let all = flags(&run, key);
        assert_eq!(all.len(), 6);
        assert!(
            all.iter()
                .all(|(_, records, source)| records.is_none() && *source),
            "{all:?}"
        );
    }
    let show = fx.run(&["show", "--session", "beta"]);
    assert_eq!(show.code, 0, "{}", show.stdout);
    assert!(show.json()["session"].get("sourcePath").is_some());
}

#[test]
#[serial]
fn a_session_without_last_active_reports_created_at_in_compact_output() {
    if skip() {
        return;
    }
    let fx = Fixture::new();
    fx.add_echo_and_zeta();
    fx.sync();
    let zeta_created = ZETA.last_active_at - 600_000;
    for (run, key) in [
        (fx.run(&["list"]), "sessions"),
        (fx.run(&["search", "rollout", "--no-sync"]), "hits"),
    ] {
        assert_eq!(run.code, 0, "{}", run.stdout);
        for item in run.json()[key].as_array().unwrap() {
            if item["sessionId"] == "zeta" {
                assert_eq!(item["createdAt"], rfc3339_at_8(zeta_created), "{item}");
                assert!(item.get("lastActiveAt").is_none(), "{item}");
            } else {
                assert!(item.get("createdAt").is_none(), "{item}");
                assert!(item["lastActiveAt"].is_string(), "{item}");
            }
        }
    }
    let show = fx.run(&["show", "--session", "zeta"]);
    assert_eq!(show.code, 0, "{}", show.stdout);
    let session = &show.json()["session"];
    assert_eq!(session["createdAt"], rfc3339_at_8(zeta_created));
    assert!(session.get("lastActiveAt").is_none());
    assert!(session.get("sourcePath").is_none());
}

#[test]
#[serial]
fn stderr_is_one_short_line() {
    if skip() {
        return;
    }
    let fx = Fixture::new();
    fx.add_echo_and_zeta();
    let long_option = format!("--{}", "x".repeat(300));
    let long_command = "y".repeat(300);
    let cases: Vec<(Vec<&str>, &str, i32)> = vec![
        (vec!["search"], "usage", 2),
        (vec!["list", &long_option], "usage", 2),
        (vec![&long_command], "usage", 2),
        (vec!["show", "--session", "nope"], "not_found", 4),
        (vec!["show", "--session", "echo"], "ambiguous_session", 4),
    ];
    for (args, code, exit) in &cases {
        let run = fx.run(args);
        run.assert_error(code, *exit);
    }
    // 长说明在 stderr 截断，stdout 的错误文档完整
    let run = fx.run(&["list", &long_option]);
    let message = run.json()["error"]["message"].as_str().unwrap().to_string();
    assert!(message.contains(&long_option), "{message}");
    let explanation = run
        .stderr
        .trim_end()
        .strip_prefix("cc-switch-sessions: usage: ")
        .unwrap()
        .to_string();
    assert_eq!(explanation.chars().count(), 200);
    assert!(explanation.ends_with('…'));
    assert!(message.starts_with(explanation.trim_end_matches('…')));
    // 短说明原样
    let run = fx.run(&["search"]);
    assert_eq!(
        run.stderr,
        "cc-switch-sessions: usage: missing <query> for `search`\n"
    );
    // ambiguous_session 的 stderr 里没有路径
    let run = fx.run(&["show", "--session", "echo"]);
    assert!(!run.stderr.contains(".jsonl"), "{}", run.stderr);
}

// ── list 的扫描与写入归属 ───────────────────────────────────────────────

#[test]
#[serial]
fn list_scans_once_when_the_snapshot_was_never_written() {
    if skip() {
        return;
    }
    let fx = Fixture::new();
    let run = fx.run(&["list"]);
    assert_eq!(run.code, 0, "{}", run.stdout);
    assert_eq!(run.session_ids("sessions"), ["beta", "alpha", "gamma"]);
    assert!(run.json()["scannedAt"].is_string());
    // 有写入权：快照写进了库，下次直接读
    let stored = meta::read_sessions(&MetaFilter::default()).unwrap();
    assert_eq!(stored.total, 3);
    fx.sessions.borrow_mut().clear();
    let cached = fx.run(&["list"]);
    assert_eq!(cached.session_ids("sessions"), ["beta", "alpha", "gamma"]);
    let refreshed = fx.run(&["list", "--refresh"]);
    assert_eq!(refreshed.json()["total"], 0);
}

#[test]
#[serial]
fn list_refresh_with_a_fresh_heartbeat_leaves_the_index_untouched() {
    if skip() {
        return;
    }
    let fx = Fixture::new();
    fx.sync();
    fx.write_heartbeat();
    let before = std::fs::read(fx.index_path()).unwrap();
    let stored_before = meta::read_sessions(&MetaFilter::default()).unwrap();
    fx.add(&Session {
        id: "delta",
        project_dir: "/w/app",
        title: "New",
        last_active_at: 1_772_200_000_000,
        lines: &[("user", "A fresh rollout question")],
    });

    let run = fx.run(&["list", "--refresh", "--project", "/w/app"]);
    assert_eq!(run.code, 0, "{}", run.stdout);
    // 扫描结果照常返回（含新会话），按同样的规则过滤与排序
    assert_eq!(run.session_ids("sessions"), ["delta", "beta", "alpha"]);
    // 库文件与库里的内容都没变
    assert_eq!(std::fs::read(fx.index_path()).unwrap(), before);
    let stored_after = meta::read_sessions(&MetaFilter::default()).unwrap();
    assert_eq!(stored_after.total, stored_before.total);
    assert_eq!(stored_after.scanned_at, stored_before.scanned_at);
}

#[test]
#[serial]
fn the_in_memory_list_filter_matches_the_stored_list() {
    if skip() {
        return;
    }
    let fx = Fixture::new();
    for (id, dir, at) in [
        ("d1", "/a/b", Some(5)),
        ("d2", "/a/b/", Some(5)),
        ("d3", "/a/b/c", None),
        ("d4", "/a/bc", Some(7)),
        ("d5", "C:\\w\\x", Some(3)),
        ("d6", "/", Some(1)),
    ] {
        let mut meta = fx.sessions.borrow()[0].clone();
        meta.session_id = id.into();
        meta.project_dir = Some(dir.into());
        meta.last_active_at = at;
        meta.created_at = if id == "d3" { Some(4) } else { None };
        fx.sessions.borrow_mut().push(meta);
    }
    fx.sessions.borrow_mut().push(SessionMeta {
        provider_id: "codex".into(),
        session_id: "no-source".into(),
        title: None,
        summary: None,
        project_dir: None,
        created_at: None,
        last_active_at: None,
        source_path: None,
        resume_command: None,
    });
    fx.sync();
    let filters = [
        MetaFilter::default(),
        MetaFilter {
            project_dir: Some("/a/b".into()),
            ..MetaFilter::default()
        },
        MetaFilter {
            project_dir: Some("/a/b/".into()),
            limit: Some(1),
            ..MetaFilter::default()
        },
        MetaFilter {
            project_dir: Some("C:\\w".into()),
            ..MetaFilter::default()
        },
        MetaFilter {
            project_dir: Some("/".into()),
            since: Some(4),
            ..MetaFilter::default()
        },
        MetaFilter {
            providers: Some(vec!["codex".into()]),
            ..MetaFilter::default()
        },
        MetaFilter {
            providers: Some(vec![]),
            ..MetaFilter::default()
        },
        MetaFilter {
            until: Some(5),
            limit: Some(2),
            ..MetaFilter::default()
        },
    ];
    for filter in filters {
        let stored = meta::read_sessions(&filter).unwrap();
        let memory = list::filter_scan(fx.scan(), &filter, 0);
        assert_eq!(memory.sessions, stored.sessions, "{filter:?}");
        assert_eq!(memory.total, stored.total, "{filter:?}");
    }
    assert!(list::project_dir_contains("/a/b", "/a/b/c"));
    assert!(!list::project_dir_contains("/a/b", "/a/bc"));
}

// ── 配置目录 ────────────────────────────────────────────────────────────

#[test]
#[serial]
fn config_dir_comes_from_the_flag_then_the_store_then_the_default() {
    if skip() {
        return;
    }
    let fx = Fixture::new();
    let store_target = tempfile::tempdir().unwrap();
    let store_dir = fx.data.path().join("com.ccswitch.desktop");
    std::fs::create_dir_all(&store_dir).unwrap();
    let store_file = store_dir.join("app_paths.json");
    let write_store = |value: &str| {
        std::fs::write(
            &store_file,
            serde_json::json!({ "app_config_dir_override": value }).to_string(),
        )
        .unwrap();
    };
    let default = fx.home.path().join(".cc-switch");
    let resolved = |args: &[&str]| {
        let run = fx.run_raw(args);
        assert_eq!(run.code, 0, "{}", run.stdout);
        crate::config::get_app_config_dir()
    };

    // 1. --config-dir 优先于 Store
    write_store(&format!("  {}  ", store_target.path().display()));
    let config = fx.config_arg();
    assert_eq!(
        resolved(&["--config-dir", &config, "list"]),
        fx.config.path()
    );
    assert!(fx.index_path().exists(), "list wrote its snapshot there");
    // 相对的 --config-dir 按当前目录解析
    assert_eq!(
        resolved(&["list", "--config-dir", "rel/./cfg"]),
        fx.cwd.path().join("rel").join("cfg")
    );
    // 2. Store 的覆盖值（去空白）
    assert_eq!(resolved(&["list"]), store_target.path());
    assert!(store_target.path().join("session-index.db").exists());
    // `~` 按 home 展开
    std::fs::create_dir_all(fx.home.path().join("custom")).unwrap();
    write_store("~/custom");
    assert_eq!(resolved(&["list"]), fx.home.path().join("custom"));
    // 3. 覆盖的目录不存在、为空、或没有 Store 文件时用默认目录
    write_store(&store_target.path().join("missing").display().to_string());
    assert_eq!(resolved(&["sync"]), default);
    write_store("   ");
    assert_eq!(resolved(&["sync"]), default);
    std::fs::remove_file(&store_file).unwrap();
    assert_eq!(resolved(&["sync"]), default);
    assert!(default.join("session-index.db").exists());

    crate::app_store::load_app_config_dir_override_from_file(None, None);
}

// ── 参数 ────────────────────────────────────────────────────────────────

fn parse(args: &[&str], cwd: &Path, now_ms: i64) -> Result<Parsed, super::output::CliError> {
    args::parse(
        args.iter().map(|arg| arg.to_string()).collect(),
        &ParseContext {
            cwd: Some(cwd),
            now_ms,
        },
    )
}

fn local_midnight(year: i32, month: u32, day: u32) -> i64 {
    chrono::NaiveDate::from_ymd_opt(year, month, day)
        .unwrap()
        .and_hms_opt(0, 0, 0)
        .unwrap()
        .and_local_timezone(chrono::Local)
        .earliest()
        .unwrap()
        .timestamp_millis()
}

#[test]
fn time_arguments_accept_rfc3339_dates_and_relative_values() {
    let now = 1_772_000_000_000;
    assert_eq!(
        args::parse_time("2026-02-25T06:13:20Z", now, args::TimeBound::Start),
        Some(1_772_000_000_000)
    );
    assert_eq!(
        args::parse_time("2026-02-25T14:13:20+08:00", now, args::TimeBound::Start),
        Some(1_772_000_000_000)
    );
    let midnight_0225 = chrono::NaiveDate::from_ymd_opt(2026, 2, 25)
        .unwrap()
        .and_hms_opt(0, 0, 0)
        .unwrap()
        .and_local_timezone(chrono::Local)
        .earliest()
        .unwrap()
        .timestamp_millis();
    assert_eq!(
        args::parse_time("2026-02-25", now, args::TimeBound::Start),
        Some(midnight_0225)
    );
    assert_eq!(
        args::parse_time("30m", now, args::TimeBound::Start),
        Some(now - 30 * 60_000)
    );
    assert_eq!(
        args::parse_time("24h", now, args::TimeBound::Start),
        Some(now - 24 * 3_600_000)
    );
    assert_eq!(
        args::parse_time("7d", now, args::TimeBound::Start),
        Some(now - 7 * 86_400_000)
    );
    // `--until` 只写日期：包含当天，到次日本地 0 点前一毫秒；带时间的写法不变
    let day_end = local_midnight(2026, 2, 26) - 1;
    assert_eq!(
        args::parse_time("2026-02-25", now, args::TimeBound::End),
        Some(day_end)
    );
    assert_eq!(
        args::parse_time("2026-02-25T06:13:20Z", now, args::TimeBound::End),
        Some(1_772_000_000_000)
    );
    assert_eq!(
        args::parse_time("30m", now, args::TimeBound::End),
        Some(now - 30 * 60_000)
    );
    for bad in [
        "",
        "d",
        "7",
        "7y",
        "-7d",
        "7.5h",
        "2026-02-30",
        "2026-02-25T06:13:20",
        "tomorrow",
    ] {
        assert_eq!(
            args::parse_time(bad, now, args::TimeBound::Start),
            None,
            "{bad}"
        );
    }

    let cwd = Path::new("/work");
    let Ok(Parsed::Run(invocation)) = parse(
        &[
            "search",
            "--since",
            "7d",
            "--until=2026-02-25T06:13:20Z",
            "q",
            "--provider",
            "a",
            "--provider",
            "b",
        ],
        cwd,
        now,
    ) else {
        panic!("parse failed");
    };
    let Command::Search(search) = invocation.command else {
        panic!("not a search");
    };
    assert_eq!(
        search.filters,
        Filters {
            providers: Some(vec!["a".into(), "b".into()]),
            project: None,
            since: Some(now - 7 * 86_400_000),
            until: Some(1_772_000_000_000),
        }
    );
    let error = parse(&["list", "--since", "7y"], cwd, now).unwrap_err();
    assert_eq!(error.code, super::output::ErrorCode::Usage);
}

#[test]
fn arguments_have_the_documented_defaults_and_limits() {
    let cwd = Path::new("/work");
    let Ok(Parsed::Run(invocation)) = parse(&["list"], cwd, 0) else {
        panic!("parse failed");
    };
    assert_eq!(invocation.format, super::output::Format::Json);
    assert_eq!(invocation.config_dir, None);
    assert!(!invocation.full);
    let Command::List(list) = invocation.command else {
        panic!("not a list");
    };
    assert_eq!(list.limit, 50);
    assert!(!list.refresh);
    assert_eq!(list.filters, Filters::default());

    let Ok(Parsed::Run(invocation)) = parse(
        &["--jsonl", "search", "--limit", "999", "--", "-dash-query"],
        cwd,
        0,
    ) else {
        panic!("parse failed");
    };
    assert_eq!(invocation.format, super::output::Format::Jsonl);
    assert!(!invocation.full);
    let Command::Search(search) = invocation.command else {
        panic!("not a search");
    };
    assert_eq!(search.query, "-dash-query");
    assert_eq!(search.limit, 200);
    assert_eq!(search.rank, index::SearchRank::Recent);
    assert!(!search.no_sync);
    assert!(!search.phrase);
    assert_eq!(search.sync_timeout, Duration::from_secs(10));

    let Ok(Parsed::Run(invocation)) = parse(&["search", "q", "--sync-timeout", "2.5"], cwd, 0)
    else {
        panic!("parse failed");
    };
    let Command::Search(search) = invocation.command else {
        panic!("not a search");
    };
    assert_eq!(search.limit, 20);
    assert_eq!(search.sync_timeout, Duration::from_millis(2500));

    // --full 是全局参数：任何位置、任何子命令（含 sync）都接受
    for args in [
        &["--full", "list"][..],
        &["list", "--full"],
        &["search", "q", "--full"],
        &["show", "--session", "s", "--full"],
        &["sync", "--full"],
    ] {
        let Ok(Parsed::Run(invocation)) = parse(args, cwd, 0) else {
            panic!("parse failed: {args:?}");
        };
        assert!(invocation.full, "{args:?}");
    }
    assert!(parse(&["--full", "--full", "list"], cwd, 0).is_err());

    assert_eq!(parse(&["search", "--help"], cwd, 0).unwrap(), Parsed::Help);
    assert_eq!(parse(&["-h"], cwd, 0).unwrap(), Parsed::Help);
    assert_eq!(parse(&["--version", "x"], cwd, 0).unwrap(), Parsed::Version);
}

#[test]
#[serial]
fn help_and_version_print_to_stdout_and_exit_0() {
    if skip() {
        return;
    }
    let fx = Fixture::new();
    let help = fx.run_raw(&["--help"]);
    assert_eq!(help.code, 0);
    assert!(help.stdout.contains("Usage: cc-switch-sessions"));
    for option in ["--full", "--agent <agent>", "--tools", "--phrase"] {
        assert!(help.stdout.contains(option), "{option}");
    }
    assert!(help.stderr.is_empty());
    let version = fx.run_raw(&["--version"]);
    assert_eq!(version.code, 0);
    assert_eq!(
        version.stdout,
        format!("cc-switch-sessions {}\n", env!("CARGO_PKG_VERSION"))
    );
}

#[test]
#[serial]
fn docs_prints_the_embedded_contract() {
    if skip() {
        return;
    }
    let fx = Fixture::new();
    let root = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../docs/agent-skills/cc-switch-sessions"
    );
    let skill = std::fs::read_to_string(format!("{root}/SKILL.md")).unwrap();
    let reference = std::fs::read_to_string(format!("{root}/reference.md")).unwrap();

    let printed = fx.run_raw(&["docs"]);
    assert_eq!(printed.code, 0);
    assert_eq!(printed.stdout, skill);
    assert!(printed.stderr.is_empty());
    assert!(serde_json::from_str::<serde_json::Value>(&printed.stdout).is_err());

    let printed = fx.run_raw(&["docs", "reference"]);
    assert_eq!(printed.code, 0);
    assert_eq!(printed.stdout, reference);

    // 全局参数照常接受；多余的词与未知主题是 usage
    assert_eq!(fx.run_raw(&["--full", "docs"]).stdout, skill);
    for args in [
        &["docs", "nope"][..],
        &["docs", "reference", "extra"],
        &["docs", "--limit", "1"],
    ] {
        let failed = fx.run_raw(args);
        assert_eq!(failed.code, 2, "{args:?}");
        assert!(failed.stdout.contains("\"code\":\"usage\""), "{args:?}");
    }

    // --help 指向 docs 子命令，不再指向仓库里的相对路径
    let help = fx.run_raw(&["--help"]).stdout;
    assert!(!help.contains("docs/agent-skills"));
    assert!(help.contains("docs [reference]"));
    assert!(help.contains("cc-switch-sessions docs"));
}

#[test]
fn every_scanned_provider_is_reported_when_incomplete() {
    let none = super::sync::incomplete_providers(&HashSet::new());
    assert_eq!(none.len(), 19);
    assert_eq!(none[0], "codex");
    let all: HashSet<String> = super::super::scanned_providers()
        .map(str::to_string)
        .collect();
    assert!(super::sync::incomplete_providers(&all).is_empty());

    // 停用的应用有意不扫，不报成扫描不完整
    let _scope = crate::scope::enable_only_for_test(&[crate::app_config::AppType::Codex]);
    assert_eq!(
        super::sync::incomplete_providers(&HashSet::new()),
        ["codex"]
    );
}

#[test]
fn parse_protects_option_values_and_rejects_swallowed_flags_and_inverted_times() {
    use super::args::ShowArgs;
    use super::output::ErrorCode;

    let cwd = Path::new("/work");
    // `--match` 后紧跟 `--help` / `--version` 应作为匹配文本，不触发帮助/版本
    let Ok(Parsed::Run(inv)) = parse(
        &["show", "--session", "s1", "--match", "--help"],
        cwd,
        1_000_000_000,
    ) else {
        panic!("expected Parsed::Run for --match --help");
    };
    assert!(matches!(
        inv.command,
        Command::Show(ShowArgs {
            match_text: Some(ref m),
            ..
        }) if m == "--help"
    ));
    let Ok(Parsed::Run(inv)) = parse(
        &["show", "--session", "s1", "--match", "--version"],
        cwd,
        1_000_000_000,
    ) else {
        panic!("expected Parsed::Run for --match --version");
    };
    assert!(matches!(
        inv.command,
        Command::Show(ShowArgs {
            match_text: Some(ref m),
            ..
        }) if m == "--version"
    ));

    // 带值选项漏写值、后接已知选项时必须报错，不能静默吞掉下一个选项
    for bad in [
        &["list", "--provider", "--refresh"][..],
        &["search", "hello", "--provider", "--since", "7d"],
        &["show", "--session", "--tools"],
    ] {
        let err = parse(bad, cwd, 1_000_000_000).unwrap_err();
        assert_eq!(err.code, ErrorCode::Usage, "{bad:?}: {}", err.message);
    }

    // --since 晚于 --until 报 usage
    let err = parse(
        &["list", "--since", "2026-03-10", "--until", "2026-03-01"],
        cwd,
        1_000_000_000,
    )
    .unwrap_err();
    assert_eq!(err.code, ErrorCode::Usage);

    // --match 纯空格报 usage
    let err = parse(
        &["show", "--session", "s1", "--match", "   "],
        cwd,
        1_000_000_000,
    )
    .unwrap_err();
    assert_eq!(err.code, ErrorCode::Usage);

    // 相对时间支持 w/s 与大小写
    let now = 2_000_000_000_000_i64;
    assert_eq!(
        args::parse_time("2w", now, args::TimeBound::Start),
        Some(now - 14 * 86_400_000)
    );
    assert_eq!(
        args::parse_time("7D", now, args::TimeBound::Start),
        Some(now - 7 * 86_400_000)
    );
    assert_eq!(
        args::parse_time("30s", now, args::TimeBound::Start),
        Some(now - 30_000)
    );
}

#[test]
#[serial]
fn broken_pipe_on_stdout_exits_zero_without_error() {
    if skip() {
        return;
    }
    struct BrokenPipeWriter;
    impl std::io::Write for BrokenPipeWriter {
        fn write(&mut self, _buf: &[u8]) -> std::io::Result<usize> {
            Err(std::io::Error::new(
                std::io::ErrorKind::BrokenPipe,
                "broken pipe",
            ))
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    let fx = Fixture::new();
    fx.sync();
    let config = fx.config_arg();
    let scan = || fx.scan();
    let now_ms = || ownership::now_ms() + fx.clock_offset.get();
    let id_groups = || meta::read_session_id_groups();
    let env = Env {
        cwd: Some(fx.cwd.path().to_path_buf()),
        data_dir: Some(fx.data.path().to_path_buf()),
        scan: &scan,
        now_ms: &now_ms,
        utc_offset: &|_| TEST_UTC_OFFSET_SECS,
        id_groups: &id_groups,
    };
    let mut out = BrokenPipeWriter;
    let mut err = Vec::new();
    let code = run_with(
        &env,
        ["--config-dir", config.as_str(), "list"],
        &mut out,
        &mut err,
    );
    assert_eq!(code, 0);
    assert!(
        err.is_empty(),
        "stderr was not empty: {:?}",
        String::from_utf8_lossy(&err)
    );
}
