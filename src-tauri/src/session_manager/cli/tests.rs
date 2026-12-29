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
        let all_complete = self.all_complete.get();
        SessionScan {
            sessions: self.sessions.borrow().clone(),
            complete_providers: super::super::scanned_providers()
                .filter(|provider| all_complete || *provider != INCOMPLETE)
                .map(str::to_string)
                .collect(),
            ..SessionScan::default()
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
    // JSONL 汇总行携带 `in` 与 `textSessions`，结果行不带
    let jsonl = fx.run(&["search", "migrate", "--no-sync", "--jsonl"]);
    let lines: Vec<Value> = jsonl
        .stdout
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    let (summary, items) = lines.split_last().unwrap();
    assert_eq!(summary["in"], serde_json::json!(["text", "tool", "agent"]));
    assert_eq!(summary["textSessions"], 2);
    assert!(items
        .iter()
        .all(|item| item.get("in").is_none() && item.get("textSessions").is_none()));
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

    let run = search(&["index rollout"]);
    fx.assert_golden("search_words.json", &run);
    let full = search(&["index rollout", "--full"]);
    fx.assert_golden("search_words_full.json", &full);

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

    // `--phrase` 仅返回整串命中，并省略 words/levels/level；短 ASCII 多词查 tool 不报 usage
    let phrase = search(&["index rollout", "--phrase"]).json();
    let mut keys = HashSet::new();
    all_keys(&phrase, &mut keys);
    for absent in ["words", "levels", "level"] {
        assert!(!keys.contains(absent), "`{absent}` with --phrase");
    }
    assert_eq!(phrase["totalSessions"], 1);
    assert_eq!(phrase["hits"][0], run.json()["hits"][0]);
    let short = search(&["db rg", "--in", "tool"]).json();
    assert_eq!(short["words"], serde_json::json!(["db", "rg"]));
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
fn stored_sessions_follow_app_and_feature_scope_without_losing_data() {
    if skip() {
        return;
    }
    let fx = Fixture::new();
    fx.sync();
    let source = fx.session_path("alpha");
    let check_hidden = || {
        for args in [
            &["list"][..],
            &["list", "--provider", "claude"],
            &["list", "--refresh"],
        ] {
            assert_eq!(fx.run(args).json()["total"], 0, "{args:?}");
        }
        let found = fx.run(&["search", "rollout", "--no-sync"]).json();
        assert_eq!(found["totalSessions"], 0);
        assert_eq!(found["totalMatches"], 0);
        fx.run(&["show", "--session", "alpha"])
            .assert_error("not_found", 4);
        fx.run(&[
            "show",
            "--provider",
            "claude",
            "--source",
            source.to_str().unwrap(),
        ])
        .assert_error("not_found", 4);
    };
    {
        let _apps = crate::scope::enable_only_for_test(&[crate::app_config::AppType::Codex]);
        check_hidden();
        fx.write_heartbeat();
        assert_eq!(fx.run(&["list", "--refresh"]).json()["total"], 0);
        fx.clear_heartbeat();
    }
    {
        let _off = crate::scope::disable_features_for_test(&[crate::scope::Feature::Sessions]);
        check_hidden();
    }
    assert_eq!(fx.run(&["list"]).json()["total"], 3);
    assert_eq!(
        fx.run(&["search", "rollout", "--no-sync"]).json()["totalSessions"],
        3
    );
    fx.set_enabled(false);
    assert_eq!(fx.run(&["show", "--session", "alpha"]).code, 0);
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

    // 从未完整同步过：不会当作新鲜，照常同步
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
    let scans = fx.scans.get();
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
    assert_eq!(fx.scans.get(), scans);
    assert_eq!(std::fs::read(fx.index_path()).unwrap(), before);
}

// ── search 搜索前同步与新鲜窗口、让出映射 ───────────────────────────────

#[test]
#[serial]
fn search_pre_sync_states_and_fresh_window() {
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

    // 1. --no-sync 优先于新鲜窗口；过期(>15m)时标 stale
    let flag = fx.run(&["search", "rollout", "--no-sync"]);
    assert_eq!(
        (flag.json()["sync"].as_str(), flag.json()["stale"].as_bool()),
        (Some("skipped_flag"), Some(false))
    );
    assert_eq!(flag.session_ids("hits"), ["beta", "alpha", "gamma"]);

    // 2. 30s 内（离 60s 界限留足余量，慢机器不抖动）跳过扫描且不等待租约，并优先于 GUI 心跳
    fx.set_state(
        super::super::schema::CONTENT_SYNCED_AT,
        ownership::now_ms() - 30_000,
    );
    fx.write_heartbeat();
    let lease = fx.hold_lease();
    let started = Instant::now();
    let fresh = fx.run(&["search", "rollout"]);
    let elapsed = started.elapsed();
    drop(lease);
    assert_eq!(fresh.json()["sync"], "skipped_fresh");
    assert_eq!(fx.scans.get(), scans);
    assert!(elapsed < search::PRE_SEARCH_LEASE_WAIT, "took {elapsed:?}");

    // 3. 超出新鲜窗口且 GUI 在运行：skipped_app_running
    fx.move_clock_past_the_fresh_window();
    let app_running = fx.run(&["search", "rollout"]);
    assert_eq!(app_running.json()["sync"], "skipped_app_running");
    assert_eq!(app_running.json()["stale"], false);

    // 4. 心跳清除、另一写者占租约：等待上限为 PRE_SEARCH_LEASE_WAIT，报 skipped_busy
    fx.clear_heartbeat();
    let lease = fx.hold_lease();
    let started = Instant::now();
    let busy = fx.run(&["search", "rollout"]);
    let elapsed = started.elapsed();
    drop(lease);
    assert_eq!(busy.json()["sync"], "skipped_busy");
    assert!(elapsed >= search::PRE_SEARCH_LEASE_WAIT && elapsed < ownership::WRITER_LEASE_WAIT);

    // 5. --sync-timeout 0 超时：不扫描，标 timed_out + stale
    let scans_before = fx.scans.get();
    let timed_out = fx.run(&["search", "rollout", "--sync-timeout", "0"]);
    assert_eq!(
        (
            timed_out.json()["sync"].as_str(),
            timed_out.json()["stale"].as_bool()
        ),
        (Some("timed_out"), Some(true))
    );
    assert_eq!(fx.scans.get(), scans_before);

    // 6. 超过 15 分钟未同步：--no-sync 标 stale；正常搜索完成同步后收录 delta
    fx.set_state(
        super::super::schema::CONTENT_SYNCED_AT,
        ownership::now_ms() - 16 * 60_000,
    );
    assert_eq!(
        fx.run(&["search", "rollout", "--no-sync"]).json()["stale"],
        true
    );
    let completed = fx.run(&["search", "rollout"]);
    assert_eq!(
        (
            completed.json()["sync"].as_str(),
            completed.json()["stale"].as_bool()
        ),
        (Some("completed"), Some(false))
    );
    assert_eq!(
        completed.session_ids("hits"),
        ["delta", "beta", "alpha", "gamma"]
    );
}

#[test]
#[serial]
fn cli_maps_midway_app_start_yield_for_sync_and_search() {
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

    // `sync` 中途让出：退出码 5 + YIELDED_MESSAGE，元数据快照保留但正文不收录新会话
    let sync = fx.run(&["sync"]);
    sync.assert_error("index_owned_by_app", 5);
    assert_eq!(sync.json()["error"]["message"], YIELDED_MESSAGE);
    assert_eq!(
        meta::read_sessions(&MetaFilter::default()).unwrap().total,
        4
    );

    // 清除心跳后 `search` 中途再遇 GUI 启动：返回 skipped_app_running 且未收录新会话
    fx.clear_heartbeat();
    let search = fx.run(&["search", "rollout"]);
    assert_eq!(search.code, 0, "{}", search.stdout);
    assert_eq!(search.json()["sync"], "skipped_app_running");
    assert_eq!(search.session_ids("hits"), ["beta", "alpha", "gamma"]);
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

    let sync = fx.run(&["sync"]);
    assert_eq!(sync.code, 0, "{}", sync.stdout);
    assert_eq!(sync.json()["content"]["skippedSources"], 1);

    let no_sync = fx.run(&["search", "rollout", "--no-sync"]).json();
    assert_eq!(no_sync["skippedSources"], 1);
    assert_eq!(no_sync["incomplete"], true);
    assert_eq!(no_sync["stale"], false);

    fx.remove("outside");
    let clean = fx.run(&["sync"]);
    assert_eq!(clean.json()["content"]["skippedSources"], 0);
    let after = fx.run(&["search", "rollout", "--no-sync"]).json();
    assert_eq!(
        (
            after["skippedSources"].as_u64(),
            after["incomplete"].as_bool()
        ),
        (Some(0), Some(false))
    );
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

// ── 过滤、摘录与范围接线 ────────────────────────────────────────────────

#[test]
#[serial]
fn cli_wires_filters_and_snippet_options() {
    if skip() {
        return;
    }
    let fx = Fixture::new();
    let inside = fx.cwd.path().join("proj");
    let nested = inside.join("sub");
    let long_text = format!("{} rollout {}", "before ".repeat(40), "after ".repeat(40));
    let lines: Vec<(&str, &str)> = (0..6).map(|_| ("user", long_text.as_str())).collect();
    for (id, dir, at) in [
        ("p1", &inside, 1_772_300_000_002),
        ("p2", &nested, 1_772_300_000_001),
    ] {
        fx.add(&Session {
            id,
            project_dir: &dir.to_string_lossy(),
            title: "Project",
            last_active_at: at,
            lines: &lines,
        });
    }
    fx.sync();

    // 相对 --project 按 cwd 解析
    assert_eq!(
        fx.run(&["list", "--project", "./proj"])
            .session_ids("sessions"),
        ["p1", "p2"]
    );
    assert_eq!(
        fx.run(&["search", "rollout", "--no-sync", "--project", "proj"])
            .session_ids("hits"),
        ["p1", "p2"]
    );

    // --session / --exclude-session / --provider / --since / --until / --limit 接线
    let beta_source = fx.sessions.borrow()[1].source_path.clone().unwrap();
    assert_eq!(
        fx.run(&[
            "search",
            "rollout",
            "--no-sync",
            "--session",
            "alpha",
            "--session",
            &beta_source,
            "--exclude-session",
            "alpha",
        ])
        .session_ids("hits"),
        ["beta"]
    );
    let since = "2026-02-25T06:13:20Z";
    assert_eq!(
        fx.run(&["list", "--until", since, "--provider", "claude"])
            .session_ids("sessions"),
        ["gamma"]
    );
    assert_eq!(fx.run(&["list", "--provider", "codex"]).json()["total"], 0);
    let limited = fx.run(&["search", "rollout", "--no-sync", "--limit", "1"]);
    assert_eq!(
        (
            limited.session_ids("hits").len(),
            limited.json()["truncated"].as_bool()
        ),
        (1, Some(true))
    );

    // --snippets 0 省略 snippets 字段；--snippets / --snippet-chars 透传
    let default = fx.run(&["search", "rollout", "--no-sync", "--session", "p1"]);
    let default_len = default.json()["hits"][0]["snippets"][0]["text"]
        .as_str()
        .unwrap()
        .chars()
        .count();
    let none = fx.run(&[
        "search",
        "rollout",
        "--no-sync",
        "--session",
        "p1",
        "--snippets",
        "0",
    ]);
    assert!(none.json()["hits"][0].get("snippets").is_none());
    let longer = fx.run(&[
        "search",
        "rollout",
        "--no-sync",
        "--session",
        "p1",
        "--snippets",
        "5",
        "--snippet-chars",
        "400",
    ]);
    let snippets = longer.json()["hits"][0]["snippets"]
        .as_array()
        .unwrap()
        .clone();
    assert_eq!(snippets.len(), 5);
    assert!(snippets[0]["text"].as_str().unwrap().chars().count() > default_len);
}

#[test]
#[serial]
fn search_in_scope_and_short_ascii_validation() {
    if skip() {
        return;
    }
    let fx = scoped_fixture();

    // --in 透传与去重；--in text 仅返回正文，不带 matchIn
    let joined = fx.run(&["search", "migrate", "--no-sync", "--in", "tool,agent"]);
    assert_eq!(joined.json()["in"], serde_json::json!(["tool", "agent"]));
    assert_eq!(
        fx.run(&[
            "search",
            "migrate",
            "--no-sync",
            "--in",
            "agent",
            "--in",
            "tool,agent"
        ])
        .stdout,
        joined.stdout
    );
    let text = fx
        .run(&["search", "migrate", "--no-sync", "--in", "text"])
        .json();
    assert_eq!(text["in"], serde_json::json!(["text"]));
    assert_eq!(text["totalMatches"], 2);
    assert!(text["hits"][0].get("matchIn").is_none());

    // 1-2 个 ASCII 字符：默认回显跳过 tool；仅选 --in tool 报 usage(2)
    let short = fx.run(&["search", "mi", "--no-sync"]).json();
    assert_eq!(short["in"], serde_json::json!(["text", "agent"]));
    let bad = fx.run(&["search", "mi", "--no-sync", "--in", "tool"]);
    bad.assert_error("usage", 2);
}

#[test]
#[serial]
fn show_tool_rows_are_redacted() {
    if skip() {
        return;
    }
    let fx = scoped_fixture();
    let found = fx.run(&["search", "Bearer", "--no-sync", "--in", "tool"]);
    assert_eq!(found.code, 0, "{}", found.stdout);
    let snippet_text = found.json()["hits"][0]["snippets"][0]["text"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(snippet_text.contains("[REDACTED]") && snippet_text.contains("Bearer"));
    assert!(!found.stdout.contains(DELTA_TOKEN) && !found.stdout.contains("Zq7XyLm4"));

    // 令牌原文搜不到
    assert_eq!(
        fx.run(&["search", "Zq7XyLm4", "--no-sync"]).json()["totalSessions"],
        0
    );

    // `show --tools` 与以纯工具消息为中心都不泄露原值
    for args in [
        &["show", "--session", "delta", "--tools", "--max-chars", "0"][..],
        &["show", "--session", "delta", "--around", "4", "-n", "0"],
    ] {
        let run = fx.run(args);
        assert_eq!(run.code, 0, "{args:?}: {}", run.stdout);
        assert!(run.stdout.contains("[REDACTED]"), "{args:?}");
        assert!(!run.stdout.contains(DELTA_TOKEN) && !run.stdout.contains("Zq7XyLm4"));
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
    let expected: Vec<String> = fx.run(&["list"]).session_ids("sessions");
    assert_eq!(expected.len(), 6);

    // 翻页完整覆盖且越界返回空页
    let mut paged = Vec::new();
    let mut offset = 0u64;
    loop {
        let off = offset.to_string();
        let run = fx.run(&["list", "--limit", "2", "--offset", &off]);
        assert_eq!(run.code, 0, "{}", run.stdout);
        paged.extend(run.session_ids("sessions"));
        match run.json().get("nextOffset") {
            Some(next) => offset = next.as_u64().unwrap(),
            None => break,
        }
    }
    assert_eq!(paged, expected);
    let beyond = fx.run(&["list", "--offset", "10"]);
    assert!(beyond.session_ids("sessions").is_empty() && beyond.json().get("nextOffset").is_none());

    // GUI 运行中 `--refresh` 走内存翻页，顺序一致
    fx.write_heartbeat();
    let mut mem = Vec::new();
    for off in ["0", "2", "4"] {
        mem.extend(
            fx.run(&["list", "--refresh", "--limit", "2", "--offset", off])
                .session_ids("sessions"),
        );
    }
    assert_eq!(mem, expected);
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

// ── 同 id 组与错误输出 ──────────────────────────────────────────────────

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

    // 过滤/截断后组大小仍按整张表计
    let one = ["--provider", "claude", "--project", "/w/echo/one"];
    assert_eq!(
        flags(&fx.run(&[&["list"][..], &one[..]].concat()), "sessions"),
        [flagged("echo", Some(2), true)]
    );
    assert_eq!(
        flags(
            &fx.run(&["search", "rollout", "--no-sync", "--limit", "2"]),
            "hits"
        ),
        [flagged("beta", None, false), flagged("echo", Some(2), true)]
    );

    // GUI 运行中内存路径按本次扫描计（3 条），读库路径仍按库内计（2 条）
    fx.write_heartbeat();
    fx.add_file(
        "echo-3",
        &Session {
            last_active_at: 1_771_000_000_000,
            ..ECHO_TWO
        },
    );
    assert_eq!(
        flags(
            &fx.run(&[&["list", "--refresh"][..], &one[..]].concat()),
            "sessions"
        ),
        [flagged("echo", Some(3), true)]
    );
    assert_eq!(
        flags(&fx.run(&["list"]), "sessions")[1],
        flagged("echo", Some(2), true)
    );

    // 读同 id 组失败降级：无 sessionRecords，精简档每条带 sourcePath
    fx.fail_id_groups.set(true);
    let degraded = flags(&fx.run(&["list"]), "sessions");
    assert_eq!(degraded.len(), 6);
    assert!(degraded
        .iter()
        .all(|(_, records, source)| records.is_none() && *source));
    let show = fx.run(&["show", "--session", "beta"]);
    assert_eq!(show.code, 0, "{}", show.stdout);
    assert!(show.json()["session"].get("sourcePath").is_some());
}

#[test]
#[serial]
fn stderr_truncates_long_errors_to_200_chars() {
    if skip() {
        return;
    }
    let fx = Fixture::new();
    let long_option = format!("--{}", "x".repeat(300));
    let run = fx.run(&["list", &long_option]);
    run.assert_error("usage", 2);
    let message = run.json()["error"]["message"].as_str().unwrap().to_string();
    assert!(message.contains(&long_option), "{message}");
    let explanation = run
        .stderr
        .trim_end()
        .strip_prefix("cc-switch-sessions: usage: ")
        .unwrap();
    assert_eq!(explanation.chars().count(), 200);
    assert!(explanation.ends_with('…'));
    assert!(message.starts_with(explanation.trim_end_matches('…')));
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
    // 相对时间支持 s/m/h/d/w 与大小写
    for (input, expected) in [
        ("30s", now - 30_000),
        ("30m", now - 30 * 60_000),
        ("24h", now - 24 * 3_600_000),
        ("7d", now - 7 * 86_400_000),
        ("7D", now - 7 * 86_400_000),
        ("2w", now - 14 * 86_400_000),
    ] {
        assert_eq!(
            args::parse_time(input, now, args::TimeBound::Start),
            Some(expected),
            "{input}"
        );
    }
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
    assert_eq!(
        (printed.code, printed.stdout, printed.stderr.is_empty()),
        (0, skill.clone(), true)
    );
    assert_eq!(fx.run_raw(&["docs", "reference"]).stdout, reference);
    assert_eq!(fx.run_raw(&["--full", "docs"]).stdout, skill);
    assert_eq!(
        fx.run_raw(&["--version"]).stdout,
        format!("cc-switch-sessions {}\n", env!("CARGO_PKG_VERSION"))
    );
    for args in [
        &["docs", "nope"][..],
        &["docs", "reference", "extra"],
        &["docs", "--limit", "1"],
    ] {
        let failed = fx.run_raw(args);
        assert_eq!(failed.code, 2, "{args:?}");
    }
}

#[test]
fn parse_rejects_bad_usage_and_protects_option_values() {
    use super::args::ShowArgs;
    use super::output::ErrorCode;

    let cwd = Path::new("/work");
    // `--match` 后紧跟 `--help` / `--version` 应作为匹配文本，不触发帮助/版本
    for flag in ["--help", "--version"] {
        let Ok(Parsed::Run(inv)) = parse(&["show", "--session", "s1", "--match", flag], cwd, 1_000)
        else {
            panic!("expected Parsed::Run for --match {flag}");
        };
        assert!(matches!(
            inv.command,
            Command::Show(ShowArgs { match_text: Some(ref m), .. }) if m == flag
        ));
    }

    // 坏参数、漏值吞 flag、反序时间区间、非法 --in 均在纯解析阶段报 usage(2)
    let bad_cases: &[&[&str]] = &[
        &[],
        &["frobnicate"],
        &["list", "--bogus"],
        &["list", "--exclude-session", "x"],
        &["list", "--phrase"],
        &["list", "--offset", "-1"],
        &["list", "--offset", "x"],
        &["list", "--session", "x"],
        &["list", "--snippets", "1"],
        &["list", "--since", "yesterday"],
        &["list", "--until", "2026-13-01"],
        &["list", "--since", "2026-03-10", "--until", "2026-03-01"],
        &["list", "--limit"],
        &["list", "--limit", "1", "--limit", "2"],
        &["list", "--refresh=yes"],
        &["list", "--provider", "--refresh"],
        &["--json", "--jsonl", "list"],
        &["sync", "extra"],
        &["search", "a", "b"],
        &["search", "   "],
        &["search", "x", "--rank", "best"],
        &["search", "x", "--limit", "-1"],
        &["search", "x", "--sync-timeout", "soon"],
        &["search", "x", "--snippets", "-1"],
        &["search", "x", "--snippet-chars", "wide"],
        &["search", "x", "--offset", "1"],
        &["search", "x", "--in", "nope"],
        &["search", "x", "--in", "text,"],
        &["search", "x", "--provider", "--since", "7d"],
        &["show", "--session", "--tools"],
        &["show", "--session", "s1", "--match", "   "],
    ];
    for bad in bad_cases {
        let err = parse(bad, cwd, 1_000_000_000).unwrap_err();
        assert_eq!(err.code, ErrorCode::Usage, "{bad:?}: {}", err.message);
    }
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
