//! 额度仓库的落盘：整份仓库存成应用配置目录下的一个 JSON 文件，启动时读回。
//!
//! 仓库本体（[`super::store::QuotaStore`]）只在内存里改；这里管文件的读、写和「什么时候
//! 写」。写入在后台线程上做：仓库每次变更只立一个脏标记、叫醒写线程，写线程稍等一下
//! （合并连续的变更）再把整份仓库写一遍——取数的热路径上没有磁盘 IO，写的时候也不拿着
//! 仓库的锁。文件用临时文件加改名原子替换，Unix 上权限 0600。
//!
//! 文件里是额度数字、套餐名、账号 id、时间戳和失败原因，**没有凭据**：原始结果的类型里
//! 本来就没有令牌 / Key / 脚本代码；报错原文可能带出请求地址，落盘前经 [`scrub`] 去掉
//! 地址里的查询参数和形似凭据的片段。
//!
//! 读不出来的文件（损坏、版本不认识）整份忽略，读不出来的单条跳过，都只记一条日志——
//! 它只是缓存，丢了就是重启后要再查一次，绝不因此挡住启动。
//!
//! 别的模块不碰这个文件：`super::tests::quota_store_file_is_written_only_here` 守着。

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, LazyLock, Mutex};
use std::time::Duration;

use regex::Regex;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// 仓库文件在应用配置目录下的名字。
pub(super) const FILE_NAME: &str = "quota-store.json";

/// 文件格式的版本：条目的字段换了含义就加一，旧文件整份不认（从空开始）。
const VERSION: u32 = 1;

/// 仓库变更后等这么久再写：一次刷新往往连着写几个键（兄弟键、失败记录），合成一次。
const DEBOUNCE: Duration = Duration::from_millis(400);

#[derive(Serialize, Deserialize)]
struct StoreFile {
    version: u32,
    /// 每条先按原样读进来，逐条解析：一条坏了不连累别的
    entries: Vec<Value>,
}

/// 读回来的东西。
pub(super) enum Loaded<T> {
    /// 文件不存在（第一次启动，或这一版之前从没落过盘）
    Missing,
    /// 读到的条目（文件损坏、版本不认识时是空的）
    Entries(Vec<T>),
}

/// 读仓库文件。任何读不出来的情况都不报错：整份或单条忽略，记一条日志。
pub(super) fn load<T: DeserializeOwned>(path: &Path) -> Loaded<T> {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Loaded::Missing,
        Err(error) => {
            log::warn!("[Quota] 读不了额度仓库文件，从空开始: {error}");
            return Loaded::Entries(Vec::new());
        }
    };
    let file: StoreFile = match serde_json::from_str(&text) {
        Ok(file) => file,
        Err(error) => {
            log::warn!("[Quota] 额度仓库文件损坏，从空开始: {error}");
            return Loaded::Entries(Vec::new());
        }
    };
    if file.version != VERSION {
        log::warn!(
            "[Quota] 额度仓库文件是版本 {}（这一版认 {VERSION}），从空开始",
            file.version
        );
        return Loaded::Entries(Vec::new());
    }
    let total = file.entries.len();
    let entries: Vec<T> = file
        .entries
        .into_iter()
        .filter_map(|entry| serde_json::from_value(entry).ok())
        .collect();
    if entries.len() != total {
        log::warn!(
            "[Quota] 额度仓库文件里有 {} 条读不出来，已跳过",
            total - entries.len()
        );
    }
    Loaded::Entries(entries)
}

/// 把整份仓库写进文件（原子替换，Unix 上 0600）。
fn save(path: &Path, entries: Vec<Value>) -> Result<(), String> {
    let text = serde_json::to_string(&StoreFile {
        version: VERSION,
        entries,
    })
    .map_err(|error| error.to_string())?;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|error| error.to_string())?;
    }
    crate::config::atomic_write_private(path, text.as_bytes()).map_err(|error| error.to_string())
}

/// 后台写文件的那一头：仓库变更时 [`Self::mark_dirty`]，写线程合并之后落盘。
pub(super) struct Writer {
    path: PathBuf,
    /// 仓库现在的全部条目（在仓库的读锁里拷一份出来，拷完就放锁）
    /// 读不出来（锁中毒）时为 `None`：那一次不写，文件留着上一次写下的样子
    snapshot: Box<dyn Fn() -> Option<Vec<Value>> + Send + Sync>,
    dirty: AtomicBool,
    /// 同一时间只有一处在写：谁后拿到这把锁，谁写的就是更新的那份
    io: Mutex<()>,
    wake: mpsc::Sender<()>,
}

impl Writer {
    /// 起写线程。线程只拿弱引用：仓库没了它就退出（[`Drop`] 里补最后一次写）。
    pub(super) fn start(
        path: PathBuf,
        snapshot: impl Fn() -> Option<Vec<Value>> + Send + Sync + 'static,
    ) -> Arc<Self> {
        let (wake, woken) = mpsc::channel();
        let writer = Arc::new(Self {
            path,
            snapshot: Box::new(snapshot),
            dirty: AtomicBool::new(false),
            io: Mutex::new(()),
            wake,
        });
        let weak = Arc::downgrade(&writer);
        let spawned = std::thread::Builder::new()
            .name("quota-store-writer".to_string())
            .spawn(move || {
                while woken.recv().is_ok() {
                    std::thread::sleep(DEBOUNCE);
                    while woken.try_recv().is_ok() {}
                    match weak.upgrade() {
                        Some(writer) => writer.flush(),
                        None => break,
                    }
                }
            });
        if let Err(error) = spawned {
            // 没有写线程也不丢数据：退出前的 flush、Drop 照样写
            log::warn!("[Quota] 起不了额度仓库的写线程: {error}");
        }
        writer
    }

    /// 仓库变了：立脏标记、叫醒写线程。不做 IO，可以在任何地方调。
    pub(super) fn mark_dirty(&self) {
        self.dirty.store(true, Ordering::SeqCst);
        let _ = self.wake.send(());
    }

    /// 有没写下去的变更就现在写（应用退出前、测试里用）；没有就什么都不做。返回时别处
    /// 正在进行的那一次写也已经写完：先等 IO 锁，再看有没有要写的。
    pub(super) fn flush(&self) {
        let _io = self
            .io
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        // 先清标记再取快照：这之后的变更会重新立标记，不会被这一次的写盖掉
        if !self.dirty.swap(false, Ordering::SeqCst) {
            return;
        }
        let Some(entries) = (self.snapshot)() else {
            log::warn!("[Quota] 读不出额度仓库的内容，这一次不写文件");
            return;
        };
        if let Err(error) = save(&self.path, entries) {
            log::warn!("[Quota] 写额度仓库文件失败（下次变更时再试）: {error}");
            self.dirty.store(true, Ordering::SeqCst);
        }
    }
}

impl Drop for Writer {
    fn drop(&mut self) {
        self.flush();
    }
}

/// 落盘的报错原文最多留这么多个字符：上游的响应体会整段进报错，长的那部分没有诊断
/// 价值，却是最容易带出凭据的地方。
const MESSAGE_MAX_CHARS: usize = 200;

/// 被去掉的片段留下的记号。
const MASK: &str = "…";

fn pattern(source: &str) -> Regex {
    Regex::new(source).expect("scrub pattern")
}

/// `Cookie:` / `Authorization:` 这类请求头：值到行尾都不要（`a=1; sessionKey=…; …` 不止一段）。
static HEADER_LINE: LazyLock<Regex> = LazyLock::new(|| {
    pattern(r#"(?i)\b((?:set-)?cookie|(?:proxy-)?authorization)(["']?\s*[:=])[^\r\n]*"#)
});
/// 地址里的 `user:pass@`，任何协议（`socks5://`、`http://`）；密码里带 `@` 的认最后一个。
static URL_USERINFO: LazyLock<Regex> =
    LazyLock::new(|| pattern(r"(?i)\b([a-z][a-z0-9+.-]*://)[^\s/?#]*@"));
/// 地址的查询参数。
static URL_QUERY: LazyLock<Regex> =
    LazyLock::new(|| pattern(r#"(?i)\b([a-z][a-z0-9+.-]*://[^\s"'<>()?#]*)\?[^\s"'<>()]*"#));
/// 名字里带 key / token / secret / password / cookie / session 的字段（`client_secret`、
/// `sessionToken`、`"key"`、`api-key`）后面的值。
static NAMED_SECRET: LazyLock<Regex> = LazyLock::new(|| {
    pattern(
        r#"(?i)([A-Za-z0-9_-]*(?:key|token|secret|password|passwd|cookie|session|credential|signature)[A-Za-z0-9_-]*["']?\s*[=:]\s*["']?(?:(?:bearer|basic|token)\s+)?)[^\s"',;&)}\]]{4,}"#,
    )
});
static BEARER: LazyLock<Regex> =
    LazyLock::new(|| pattern(r"(?i)\b(bearer|basic)\s+[A-Za-z0-9._~+/=-]{8,}"));
/// 裸的 JWT（三段 base64url，头一段以 `eyJ` 开头）。
static JWT: LazyLock<Regex> =
    LazyLock::new(|| pattern(r"\beyJ[A-Za-z0-9_-]{5,}\.[A-Za-z0-9_-]{5,}\.[A-Za-z0-9_-]*"));
/// 常见前缀的 Key。
static KEY_SHAPED: LazyLock<Regex> = LazyLock::new(|| {
    pattern(
        r"\b(?:(?:sk|pk|rk|ghp|gho|ghu|ghs|github_pat|xai|glpat|xox[abprs])[-_][A-Za-z0-9_-]{12,}|AIza[0-9A-Za-z_-]{20,}|A[KS]IA[0-9A-Z]{12,})",
    )
});
/// 兜底：没有前缀、没有字段名的长串。纯字母数字 24 位以上、带 `+` `/` 的 base64 32 位
/// 以上；是不是凭据再看字符的构成（见 [`mask_long_run`]）。
static LONG_RUN: LazyLock<Regex> = LazyLock::new(|| pattern(r"[A-Za-z0-9+/]{24,}={0,2}"));

/// 一段纯字母数字的长串像不像凭据：纯十六进制，或者字母数字混着（纯字母的是普通的词）。
fn alnum_secret(run: &str) -> bool {
    let has = |test: fn(&char) -> bool| run.chars().any(|c| test(&c));
    run.len() >= 24
        && (run.chars().all(|c| c.is_ascii_hexdigit())
            || (has(char::is_ascii_digit) && has(char::is_ascii_alphabetic)))
}

/// [`LONG_RUN`] 找到的一段换成什么。带 `+` 或以 `=` 结尾的当一整段 base64 看（32 位以上、
/// 大小写和数字都有才算）；否则里面的 `/` 是地址的路径分隔，逐段看——路径本身留着，只换
/// 像凭据的那一段。
fn mask_long_run(run: &str) -> String {
    let body = run.trim_end_matches('=');
    if body.contains('+') || body.len() != run.len() {
        let has = |test: fn(&char) -> bool| body.chars().any(|c| test(&c));
        let base64 = body.len() >= 32
            && has(char::is_ascii_digit)
            && has(char::is_ascii_uppercase)
            && has(char::is_ascii_lowercase);
        if base64 || alnum_secret(body) {
            return MASK.to_string();
        }
        return run.to_string();
    }
    run.split('/')
        .map(|segment| if alnum_secret(segment) { MASK } else { segment })
        .collect::<Vec<_>>()
        .join("/")
}

/// 去掉形似凭据的片段：地址里的 `user:pass@`、带 key / token 之类名字的字段的值、
/// `Bearer …`、JWT、常见前缀的 Key、没头没尾的长串。套餐名、余额、单位、地址的主机名
/// 这些正常的文字原样留下。给不是报错的自由文本用（脚本结果里的套餐名、附注、单位）；
/// 报错原文用 [`scrub`]。
pub(super) fn scrub_text(text: &str) -> String {
    let text = URL_USERINFO.replace_all(text, "$1");
    let text = NAMED_SECRET.replace_all(&text, format!("$1{MASK}"));
    let text = BEARER.replace_all(&text, format!("$1 {MASK}"));
    let text = JWT.replace_all(&text, MASK);
    let text = KEY_SHAPED.replace_all(&text, MASK);
    LONG_RUN
        .replace_all(&text, |found: &regex::Captures<'_>| {
            mask_long_run(&found[0])
        })
        .into_owned()
}

/// 落盘前把一句报错里可能带出凭据的片段去掉，再截到 [`MESSAGE_MAX_CHARS`]：除了
/// [`scrub_text`] 去的那些，请求头（`Cookie:` / `Authorization:`）到行尾、地址的查询参数
/// 也不要。报错原文多半是「HTTP 401」「连接超时」这样的话，大多数时候原样留下。内存里、
/// 界面上的那份不动。
pub(super) fn scrub(message: &str) -> String {
    let message = HEADER_LINE.replace_all(message, format!("$1$2 {MASK}"));
    let message = URL_USERINFO.replace_all(&message, "$1");
    let message = URL_QUERY.replace_all(&message, format!("$1?{MASK}"));
    let message = scrub_text(&message);
    match message.char_indices().nth(MESSAGE_MAX_CHARS) {
        Some((cut, _)) => format!("{}{MASK}", &message[..cut]),
        None => message,
    }
}

/// 这一版之前 Antigravity、WorkBuddy 的账号表里各存着每个号最后一次查到的额度（那时仓库
/// 不落盘）。仓库文件还不存在时把它们读出来导入一次：`(账号文件名, 账号 id, 那份额度的
/// JSON)`。只读、不改账号文件；以后这两个字段没人再读写。
pub(super) fn legacy_backups(dir: &Path) -> Vec<(&'static str, String, Value)> {
    const FILES: [(&str, &str); 2] = [
        ("agy_accounts.json", "last_quota"),
        ("workbuddy_accounts.json", "quota"),
    ];
    let mut found = Vec::new();
    for (file, field) in FILES {
        let Ok(text) = std::fs::read_to_string(dir.join(file)) else {
            continue;
        };
        let Ok(parsed) = serde_json::from_str::<Value>(&text) else {
            continue;
        };
        let Some(accounts) = parsed.get("accounts").and_then(Value::as_object) else {
            continue;
        };
        for (account_id, account) in accounts {
            if let Some(quota) = account.get(field).filter(|quota| !quota.is_null()) {
                found.push((file, account_id.clone(), quota.clone()));
            }
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scrub_removes_what_could_carry_a_credential_and_keeps_plain_messages() {
        for plain in [
            "HTTP 401",
            "API error (HTTP 503)",
            "连接超时",
            "Failed to query balance: error sending request",
            "token expired, please sign in again",
            "model claude-sonnet-4-5-20250929 not found",
            "error sending request for url (https://api.example.com/v1/dashboard/billing/usage)",
            "Rate limit reached for requests per minute",
        ] {
            assert_eq!(scrub(plain), plain);
        }
        let cases = [
            (
                "error sending request for url (https://api.example.com/v1/usage?key=sk-abcdef1234567890&x=1)",
                "error sending request for url (https://api.example.com/v1/usage?…)",
            ),
            (
                "GET https://user:hunter2secret@relay.example/path failed",
                "GET https://relay.example/path failed",
            ),
            (
                "rejected: Authorization: Bearer abcDEF123456.token-value",
                "rejected: Authorization: …",
            ),
            ("sent Bearer abcDEF123456789 to upstream", "sent Bearer … to upstream"),
            ("api_key=abcd1234efgh is invalid", "api_key=… is invalid"),
            (
                r#"{"error":"bad","access_token":"eyJhbGciOiJIUzI1NiJ9.payload"}"#,
                r#"{"error":"bad","access_token":"…"}"#,
            ),
            ("key sk-proj-abcdefghijklmnop1234 was revoked", "key … was revoked"),
            // —— 审查指出漏掉的写法 ——
            (
                "API key not valid: AIzaSyA1B2C3D4E5F6G7H8I9J0KLMNOPQRSTUVW",
                "API key not valid: …",
            ),
            (
                "Incorrect API key provided: 0123456789abcdef0123456789abcdef.",
                "Incorrect API key provided: ….",
            ),
            (
                r#"{"client_secret":"s3cr3t-value","auth_token":"tok_live_1"}"#,
                r#"{"client_secret":"…","auth_token":"…"}"#,
            ),
            ("private_key=MIIEvQIBADANBg rest", "private_key=… rest"),
            ("sessionToken=abc123def456 expired", "sessionToken=… expired"),
            ("Authorization: Token 9944b09199c62bcf", "Authorization: …"),
            (
                "Cookie: a=1; sessionKey=sk-ant-sid01-xyz; cf_clearance=AbC.dEf-123\nHTTP 403",
                "Cookie: …\nHTTP 403",
            ),
            (
                "jwt eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0.SflKxwRJSMeKKF2QT4fwpM rejected",
                "jwt … rejected",
            ),
            (r#"{"key":"0a1b2c3d","ok":false}"#, r#"{"key":"…","ok":false}"#),
            ("key=AKIAIOSFODNN7EXAMPLE denied", "key=… denied"),
            ("credentials AKIAIOSFODNN7EXAMPLE denied", "credentials … denied"),
            (
                "proxy socks5://user:pass@127.0.0.1:1080 unreachable",
                "proxy socks5://127.0.0.1:1080 unreachable",
            ),
            (
                "GET http://user:p@ss@host.example/x failed",
                "GET http://host.example/x failed",
            ),
            (
                "GET https://hooks.example.com/services/T0A1B2C3D4E5F6G7H8I9J0K1L2M3N4 failed",
                "GET https://hooks.example.com/services/… failed",
            ),
            (
                "bad signature Zm9vYmFyMTIzNDU2Nzg5MEFCQ0RFRkdISUpLTE1OT1A+/w== given",
                "bad signature … given",
            ),
        ];
        for (raw, expected) in cases {
            assert_eq!(scrub(raw), expected, "{raw}");
        }
    }

    /// 报错原文再长也只留开头一段：上游把整个响应体塞进报错时，后面的不落盘。
    #[test]
    fn scrub_truncates_long_messages() {
        let body = "这是一段很长的响应体。".repeat(60);
        let scrubbed = scrub(&format!("API error (HTTP 500): {body}"));
        assert_eq!(scrubbed.chars().count(), MESSAGE_MAX_CHARS + 1);
        assert!(scrubbed.starts_with("API error (HTTP 500): 这是一段"));
        assert!(scrubbed.ends_with('…'));
        // 截在字符边界上；不到上限的原样
        assert_eq!(scrub("短"), "短");
        // 藏在后面的凭据跟着截掉的部分一起没了
        let tail = format!("{}password=hunter2", "x ".repeat(150));
        assert!(!scrub(&tail).contains("hunter2"));
    }

    /// 不是报错的自由文本（脚本给的套餐名、附注、单位）：形似密钥的去掉，正常的套餐名、
    /// 余额、地址的主机名不动，也不截断。
    #[test]
    fn scrub_text_leaves_ordinary_plan_names_and_amounts_alone() {
        let long_note = "到期时间 2099-01-01，本月已用 1,234.56 USD，".repeat(20);
        for plain in [
            "Pro",
            "ChatGPT Plus",
            "Claude Max 20x",
            "专业版（年付）",
            "GLM Coding Plan Lite",
            "five_hour",
            "weekly_limit",
            "USD",
            "%",
            "次",
            "余额 82.10 USD",
            "1,234,567 tokens",
            "tokens",
            "resets 2099-01-01T12:00:00Z",
            "https://api.example.com/v1/dashboard/billing/usage",
            "api.subdomain.example-relay.com",
            "claude-sonnet-4-5-20250929",
            "gpt-5.1-codex-max",
            "user@example.com",
            "internationalizationandlocalization",
            long_note.as_str(),
        ] {
            assert_eq!(scrub_text(plain), plain);
        }
        for (raw, expected) in [
            ("key sk-live-0123456789abcdef", "key …"),
            ("token=abcdef123456", "token=…"),
            ("eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxIn0.c2lnbmF0dXJl", "…"),
            ("0123456789abcdef0123456789abcdef", "…"),
            (
                "https://u:p@relay.example/plan",
                "https://relay.example/plan",
            ),
        ] {
            assert_eq!(scrub_text(raw), expected, "{raw}");
        }
    }

    fn entries_in(path: &Path) -> usize {
        match load::<Value>(path) {
            Loaded::Entries(entries) => entries.len(),
            Loaded::Missing => 0,
        }
    }

    /// 读不出仓库内容（锁中毒）的那一次不写：文件里上一次写下的还在，不被写成空的。
    #[test]
    fn a_snapshot_that_cannot_be_read_does_not_blank_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(FILE_NAME);
        let readable = Arc::new(AtomicBool::new(true));
        let writer = Writer::start(path.clone(), {
            let readable = Arc::clone(&readable);
            move || {
                readable
                    .load(Ordering::SeqCst)
                    .then(|| vec![serde_json::json!({ "n": 1 })])
            }
        });
        writer.mark_dirty();
        writer.flush();
        assert_eq!(entries_in(&path), 1);

        readable.store(false, Ordering::SeqCst);
        writer.mark_dirty();
        writer.flush();
        assert_eq!(entries_in(&path), 1, "文件原样");
        drop(writer);
        assert_eq!(entries_in(&path), 1);
    }

    /// 退出前的那一次落盘要等别处正在进行的写：写线程已经清了脏标记、还在写文件时，
    /// `flush` 不能看一眼标记就返回。
    #[test]
    fn flush_waits_for_a_write_in_progress() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(FILE_NAME);
        let (entered, in_snapshot) = mpsc::channel::<()>();
        let (release, released) = mpsc::channel::<()>();
        let released = Mutex::new(released);
        let entered = Mutex::new(entered);
        let writer = Writer::start(path.clone(), move || {
            // 第一次取快照时停在这里，模拟一次慢的写
            let _ = entered.lock().unwrap().send(());
            let _ = released
                .lock()
                .unwrap()
                .recv_timeout(Duration::from_secs(5));
            Some(vec![serde_json::json!({ "n": 1 })])
        });
        writer.mark_dirty();
        let slow = {
            let writer = Arc::clone(&writer);
            std::thread::spawn(move || writer.flush())
        };
        in_snapshot
            .recv_timeout(Duration::from_secs(5))
            .expect("the write started");
        // 这时脏标记已经清了、文件还没写
        assert_eq!(entries_in(&path), 0);
        let finished = Arc::new(AtomicBool::new(false));
        let waiting = {
            let (writer, finished) = (Arc::clone(&writer), Arc::clone(&finished));
            std::thread::spawn(move || {
                writer.flush();
                finished.store(true, Ordering::SeqCst);
            })
        };
        std::thread::sleep(Duration::from_millis(100));
        assert!(!finished.load(Ordering::SeqCst), "还在等那一次写");
        release.send(()).unwrap();
        slow.join().unwrap();
        waiting.join().unwrap();
        assert_eq!(entries_in(&path), 1, "返回时已经写完");
    }
}
