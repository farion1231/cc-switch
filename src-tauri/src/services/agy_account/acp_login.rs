//! 通过 `agy acp --login` 进行 Antigravity 官方登录（支持 ACP 的新版 agy）。
//!
//! 全程委托给未经修改的官方 `agy` 二进制：CC Switch 不持有 OAuth 客户端标识、不直接请求
//! Google、也不伪造 User-Agent。启动时会移除 `SSH_*` 与文件存储开关以让 `agy` 把令牌写回
//! 系统钥匙串，同时拦截 `agy` 内部的 `OpenBrowser` 调用，使前端 `deliverLoginLink()` 成为
//! 打开浏览器的唯一控制点（遵循授权中心开关并避免重复打开）；`agy` 把 Google 授权链接打到
//! stdout、等待用户在 stdin 粘贴回调地址或授权码，最后把令牌写回系统钥匙串。

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, LazyLock};
use std::time::{Duration, SystemTime};

use futures::future::try_join3;
use process_wrap::tokio::{ChildWrapper, CommandWrap, KillOnDrop};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::ChildStdin;
use tokio::sync::{oneshot, watch, Mutex};
use tokio::task::JoinHandle;

#[cfg(test)]
pub(crate) use crate::agy_config::is_windows_native_exe;
use crate::agy_config::{apply_neutral_current_dir, isolate_windows_background_exe};
use crate::error::AppError;
use crate::sync_utils::MutexExt;

const ANTIGRAVITY_CODE_REDIRECT_URI: &str = "https://antigravity.google/oauth-callback";
const MAX_AUTHORIZATION_URL_LEN: usize = 16_384;
const MAX_STATE_LEN: usize = 512;
const MAX_CODE_LEN: usize = 2_048;

const HELP_TIMEOUT: Duration = Duration::from_secs(15);
const LINK_WAIT: Duration = Duration::from_secs(30);
const PLAN_SELECTION_PROMPT_MARKER: &[u8] = b"Enter plan number (";
/// 每路输出只留结尾这么多，用来在 agy 失败后找它的报错行。
const OUTPUT_TAIL_LIMIT: usize = 16 * 1024;
/// 进程组清掉后管道会马上关；逃出进程组的后代可能还占着，不能一直等。
const OUTPUT_DRAIN_WAIT: Duration = Duration::from_secs(1);
const MAX_ERROR_DETAIL_CHARS: usize = 300;

/// 前端 `useManagedAuth` 按这两个错误码显示翻译好的说明，改动须与 `src/lib/api/auth.ts` 同步。
pub(crate) const VERIFICATION_REQUIRED_ERROR: &str = "agy_login_verification_required";
pub(crate) const LOGIN_FAILED_ERROR_PREFIX: &str = "agy_login_failed:";

type ProbeCacheEntry = (Option<SystemTime>, u64, bool);
static ACP_LOGIN_SUPPORT_CACHE: LazyLock<std::sync::Mutex<HashMap<PathBuf, ProbeCacheEntry>>> =
    LazyLock::new(|| std::sync::Mutex::new(HashMap::new()));
static CLI_LOGIN_SUPPORT_CACHE: LazyLock<std::sync::Mutex<HashMap<PathBuf, ProbeCacheEntry>>> =
    LazyLock::new(|| std::sync::Mutex::new(HashMap::new()));

/// 应用内 OAuth 登录调用的 `agy` 子命令模式。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InAppLoginMode {
    /// `agy login --no-browser`（agy 1.5.28+，同时兼容 Unified Google Session 与旧会话）。
    CliLoginNoBrowser,
    /// `agy acp --login`（旧版支持 ACP 登录但尚无 `agy login --no-browser` 的 agy）。
    AcpLogin,
}

impl InAppLoginMode {
    pub(crate) fn args(self) -> &'static [&'static str] {
        match self {
            Self::CliLoginNoBrowser => &["login", "--no-browser"],
            Self::AcpLogin => &["acp", "--login"],
        }
    }

    pub(crate) fn display_cmd(self) -> &'static str {
        match self {
            Self::CliLoginNoBrowser => "agy login --no-browser",
            Self::AcpLogin => "agy acp --login",
        }
    }
}

/// 从 `agy acp --login` 的 stdout 提取并校验过的授权链接信息。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedAuthUrl {
    pub authorization_url: String,
    pub redirect_uri: String,
    pub state: String,
}

/// `agy acp --login` 进程退出后的结果（不含原始 stdout/stderr，报错行已脱敏）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AcpLoginExit {
    pub success: bool,
    pub message: String,
}

/// 正在运行的 `agy acp --login` 子进程。
pub struct RunningAcpLogin {
    pub auth_url: ParsedAuthUrl,
    stdin: Arc<Mutex<Option<ChildStdin>>>,
    cancel_tx: watch::Sender<bool>,
    pub done: oneshot::Receiver<AcpLoginExit>,
}

/// 供 `AgyAccountManager::submit_paste` 在释放 `pending` 锁之后再写 stdin。
pub(crate) struct PasteTarget {
    auth_url: ParsedAuthUrl,
    stdin: Arc<Mutex<Option<ChildStdin>>>,
}

impl PasteTarget {
    pub(crate) async fn submit(&self, raw: &str) -> Result<(), AppError> {
        submit_paste_with(&self.auth_url, &self.stdin, raw).await
    }
}

impl RunningAcpLogin {
    pub(crate) fn paste_target(&self) -> PasteTarget {
        PasteTarget {
            auth_url: self.auth_url.clone(),
            stdin: Arc::clone(&self.stdin),
        }
    }

    pub fn cancel(&self) {
        let _ = self.cancel_tx.send(true);
    }

    /// 等待持有进程的任务完成清理；不能只发取消通知就开始改写钥匙串。
    pub(crate) async fn cancel_and_wait(&self) {
        self.cancel();
        self.cancel_tx.closed().await;
    }
}

impl Drop for RunningAcpLogin {
    fn drop(&mut self) {
        self.cancel();
    }
}

struct ChildTreeGuard(Option<Box<dyn ChildWrapper>>);

impl ChildTreeGuard {
    async fn wait_for_parent(&mut self) -> std::io::Result<std::process::ExitStatus> {
        // wrap_acp_command 只在原生 Child 外加一层 ProcessGroup / JobObject。
        // 先等父进程，再显式清理整个组，避免后代占着管道或 JobObject 阻止流程结束。
        self.0
            .as_mut()
            .expect("child present")
            .inner_mut()
            .wait()
            .await
    }

    async fn kill_and_wait(&mut self) {
        if let Some(child) = self.0.as_mut() {
            let _ = child.start_kill();
            let _ = child.wait().await;
        }
        // 等待期间保留 guard 所有权，future 被取消时 Drop 仍会清理进程组。
        self.0 = None;
    }
}

impl Drop for ChildTreeGuard {
    fn drop(&mut self) {
        if let Some(mut child) = self.0.take() {
            // Unix 上 ProcessGroupChild 不在 Drop 时发 killpg，必须显式调用 start_kill()
            let _ = child.start_kill();
        }
    }
}

pub(crate) fn wrap_acp_command(command: tokio::process::Command) -> CommandWrap {
    let mut wrapped = CommandWrap::from(command);
    wrapped.wrap(KillOnDrop);
    #[cfg(unix)]
    wrapped.wrap(process_wrap::tokio::ProcessGroup::leader());
    #[cfg(windows)]
    {
        let mut flags = process_wrap::tokio::CreationFlags(Default::default());
        flags.0 .0 = 0x0800_0000; // CREATE_NO_WINDOW
        wrapped.wrap(flags).wrap(process_wrap::tokio::JobObject);
    }
    wrapped
}

fn bin_fingerprint(bin: &Path) -> Option<(Option<SystemTime>, u64)> {
    let meta = std::fs::metadata(bin).ok()?;
    Some((meta.modified().ok(), meta.len()))
}

#[derive(Debug)]
pub(crate) enum HelpProbeError {
    Io(std::io::Error),
    Timeout,
}

async fn probe_help_flag_detailed(
    bin: &Path,
    cache: &LazyLock<std::sync::Mutex<HashMap<PathBuf, ProbeCacheEntry>>>,
    help_args: &[&str],
    expected_flag: &str,
) -> Result<bool, HelpProbeError> {
    let fingerprint = bin_fingerprint(bin);
    if let Some((modified, len)) = fingerprint {
        let cache = cache.lock_recover();
        if let Some(&(cached_mod, cached_len, supported)) = cache.get(bin) {
            if cached_mod == modified && cached_len == len {
                return Ok(supported);
            }
        }
    }

    let mut command = crate::agy_config::background_command(bin);
    command
        .args(help_args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    apply_neutral_current_dir(&mut command);
    isolate_windows_background_exe(&mut command, bin);

    let mut wrapped = wrap_acp_command(command);
    let child = wrapped.spawn().map_err(HelpProbeError::Io)?;

    let mut guard = ChildTreeGuard(Some(child));
    let outcome = tokio::time::timeout(HELP_TIMEOUT, async {
        async fn read_to_end<A: AsyncRead + Unpin>(io: &mut Option<A>) -> std::io::Result<Vec<u8>> {
            let mut vec = Vec::new();
            if let Some(io) = io.as_mut() {
                io.read_to_end(&mut vec).await?;
            }
            Ok(vec)
        }

        let mut stdout_pipe = guard.0.as_mut().expect("child present").stdout().take();
        let mut stderr_pipe = guard.0.as_mut().expect("child present").stderr().take();

        let (status, stdout, stderr) = try_join3(
            async {
                let status = guard.wait_for_parent().await?;
                guard.kill_and_wait().await;
                Ok::<_, std::io::Error>(status)
            },
            read_to_end(&mut stdout_pipe),
            read_to_end(&mut stderr_pipe),
        )
        .await?;

        drop(stdout_pipe);
        drop(stderr_pipe);
        Ok::<_, std::io::Error>((status, stdout, stderr))
    })
    .await;

    match outcome {
        Ok(Ok((status, stdout, stderr))) => {
            let supported = status.success()
                && (String::from_utf8_lossy(&stdout).contains(expected_flag)
                    || String::from_utf8_lossy(&stderr).contains(expected_flag));
            if let Some((modified, len)) = fingerprint {
                cache
                    .lock_recover()
                    .insert(bin.to_path_buf(), (modified, len, supported));
            }
            Ok(supported)
        }
        Ok(Err(error)) => {
            guard.kill_and_wait().await;
            Err(HelpProbeError::Io(error))
        }
        Err(_) => {
            guard.kill_and_wait().await;
            Err(HelpProbeError::Timeout)
        }
    }
}

/// 探测 `agy` 是否支持 `login --no-browser`（agy 1.5.28+，同时支持 Unified Google Session），
/// 区分「确认不支持（旧版 CLI）」与「启动/超时失败」，并按二进制修改时间与大小缓存确定性结果。
pub(crate) async fn probe_cli_login(bin: &Path) -> Result<bool, HelpProbeError> {
    probe_help_flag_detailed(
        bin,
        &CLI_LOGIN_SUPPORT_CACHE,
        &["login", "--help"],
        "--no-browser",
    )
    .await
}

/// 探测 `agy` 是否支持 `login --no-browser`（agy 1.5.28+，兼容 Unified Google Session），
/// 并按二进制修改时间与大小在当前进程内缓存确定性的探测结果。
pub async fn supports_cli_login(bin: &Path) -> bool {
    matches!(probe_cli_login(bin).await, Ok(true))
}

/// 探测 `agy` 是否支持 `acp --login`（15 秒超时，不弹控制台窗口、不保留后代进程），
/// 并按二进制的修改时间与大小在当前进程内缓存确定性的探测结果。
pub async fn supports_acp_login(bin: &Path) -> bool {
    matches!(
        probe_help_flag_detailed(bin, &ACP_LOGIN_SUPPORT_CACHE, &["acp", "--help"], "--login")
            .await,
        Ok(true)
    )
}

/// 解析可用的应用内 OAuth 登录模式：优先 `agy login --no-browser`（支持 Unified Google Session
/// 且在旧会话下同样可用），旧版 agy 回退到 `agy acp --login`。
pub async fn resolve_in_app_login_mode(bin: &Path) -> Option<InAppLoginMode> {
    if supports_cli_login(bin).await {
        return Some(InAppLoginMode::CliLoginNoBrowser);
    }
    if supports_acp_login(bin).await {
        return Some(InAppLoginMode::AcpLogin);
    }
    None
}

/// 严格校验 `agy acp --login` 打出的 Google 授权链接。
pub fn parse_authorization_url(line: &str) -> Option<ParsedAuthUrl> {
    let trimmed = line.trim();
    if trimmed.is_empty()
        || trimmed.len() > MAX_AUTHORIZATION_URL_LEN
        || trimmed.chars().any(char::is_whitespace)
    {
        return None;
    }

    let url = url::Url::parse(trimmed).ok()?;
    if url.scheme() != "https"
        || url.host_str() != Some("accounts.google.com")
        || url.port().is_some()
        || url.path() != "/o/oauth2/auth"
        || !url.username().is_empty()
        || url.password().is_some()
        || url.fragment().is_some()
    {
        return None;
    }

    let mut state: Option<String> = None;
    let mut state_count = 0usize;
    let mut redirect_uri: Option<String> = None;
    let mut redirect_count = 0usize;
    let mut response_type: Option<String> = None;
    let mut response_type_count = 0usize;

    for (key, value) in url.query_pairs() {
        match key.as_ref() {
            "state" => {
                state_count += 1;
                state = Some(value.into_owned());
            }
            "redirect_uri" => {
                redirect_count += 1;
                redirect_uri = Some(value.into_owned());
            }
            "response_type" => {
                response_type_count += 1;
                response_type = Some(value.into_owned());
            }
            _ => {}
        }
    }

    if state_count != 1 || redirect_count != 1 || response_type_count != 1 {
        return None;
    }
    if response_type.as_deref() != Some("code") {
        return None;
    }
    let redirect_uri = redirect_uri?;
    if redirect_uri != ANTIGRAVITY_CODE_REDIRECT_URI {
        return None;
    }
    let state = state?;
    if state.is_empty()
        || state.chars().count() > MAX_STATE_LEN
        || state.chars().any(char::is_whitespace)
    {
        return None;
    }

    Some(ParsedAuthUrl {
        authorization_url: trimmed.to_string(),
        redirect_uri,
        state,
    })
}

/// 校验用户粘贴回来的授权码或回调地址：
/// - 干净的授权码（`^[\w./~-]{1,2048}$`，无空白/换行）；或
/// - 完整回调地址（`https://antigravity.google/oauth-callback`，精确匹配 `state`，且 `code` 非空）。
pub fn validate_login_response(pending: &ParsedAuthUrl, raw: &str) -> Option<String> {
    let value = raw.trim();
    if !value.is_empty()
        && value.len() <= MAX_CODE_LEN
        && value
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '/' | '~' | '-'))
    {
        return Some(value.to_string());
    }

    if value.is_empty()
        || value.len() > MAX_AUTHORIZATION_URL_LEN
        || value.chars().any(char::is_whitespace)
    {
        return None;
    }

    let url = url::Url::parse(value).ok()?;
    let expected = url::Url::parse(&pending.redirect_uri).ok()?;
    if url.scheme() != expected.scheme()
        || url.host_str() != expected.host_str()
        || url.port() != expected.port()
        || url.path() != expected.path()
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return None;
    }

    let mut state: Option<String> = None;
    let mut state_count = 0usize;
    let mut code: Option<String> = None;
    let mut code_count = 0usize;

    for (key, value) in url.query_pairs() {
        match key.as_ref() {
            "state" => {
                state_count += 1;
                state = Some(value.into_owned());
            }
            "code" => {
                code_count += 1;
                code = Some(value.into_owned());
            }
            _ => {}
        }
    }

    if state_count != 1 || code_count != 1 {
        return None;
    }
    if state.as_deref() != Some(pending.state.as_str()) {
        return None;
    }
    if code.as_deref().is_none_or(str::is_empty) {
        return None;
    }

    Some(value.to_string())
}

async fn submit_paste_with(
    auth_url: &ParsedAuthUrl,
    stdin: &Arc<Mutex<Option<ChildStdin>>>,
    raw: &str,
) -> Result<(), AppError> {
    let Some(validated) = validate_login_response(auth_url, raw) else {
        return Err(AppError::localized(
            "agy.account.paste_unrecognized",
            "请粘贴授权页面显示的代码，或包含正确回调信息的完整地址",
            "Paste the code shown on the sign-in page, or the full callback URL for this sign-in.",
        ));
    };

    let line = format!("{validated}\n");
    let mut guard = stdin.lock().await;
    let Some(pipe) = guard.as_mut() else {
        return Err(login_over_error());
    };
    if pipe.write_all(line.as_bytes()).await.is_err() || pipe.flush().await.is_err() {
        return Err(login_over_error());
    }
    Ok(())
}

/// agy 没给登录链接就退出了。Enterprise Gateway 开着时 agy 走网关、不登录 Google（#10539），
/// 这时「确认 agy 版本」是误导：改说网关，告诉用户先切回官方卡。只读文件判断，不碰 agy。
fn no_auth_url_error() -> AppError {
    if let Some(path) = crate::agy_config::admin_gateway_path() {
        log::warn!("[AgyAcpLogin] 系统级配置开着 Enterprise Gateway，agy 不会登录 Google");
        return AppError::localized(
            "agy.account.acp_admin_gateway",
            format!(
                "系统级配置 {} 开着 Enterprise Gateway，agy 不会登录 Google。请联系管理员关闭网关后再添加账号",
                path.display()
            ),
            format!(
                "The system-wide config {} turns on an Enterprise Gateway, so agy won't sign in to Google. Ask your administrator to turn the gateway off, then add the account.",
                path.display()
            ),
        );
    }
    if crate::agy_config::live_gateway_enabled() {
        log::warn!("[AgyAcpLogin] 第三方网关卡在用，agy 不会登录 Google");
        return AppError::localized(
            "agy.account.acp_gateway_in_use",
            "Antigravity 现在用的是第三方网关卡，网关开着时 agy 不会登录 Google。请先在供应商列表切到官方卡「Antigravity」，再添加账号",
            "Antigravity is using a third-party gateway card, and agy won't sign in to Google while the gateway is on. Switch to the official \"Antigravity\" card in the provider list first, then add the account.",
        );
    }
    AppError::localized(
        "agy.account.acp_no_auth_url",
        "Antigravity CLI 未返回有效的登录链接，请确认 agy 版本或重试",
        "Antigravity CLI did not return a valid sign-in URL. Check your agy version and try again.",
    )
}

fn login_over_error() -> AppError {
    AppError::localized(
        "agy.account.login_over",
        "这次登录已结束，请重新开始",
        "This sign-in has ended. Start it again.",
    )
}

async fn wait_for_cancel(rx: &mut watch::Receiver<bool>) {
    while !*rx.borrow_and_update() {
        if rx.changed().await.is_err() {
            break;
        }
    }
}

#[cfg(unix)]
pub(crate) mod unix_browser_shim {
    use std::ffi::{CString, OsStr, OsString};
    use std::io::Write;
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
    use std::path::{Path, PathBuf};

    const BROWSER_SHIM_DIRNAME: &str = "agy-no-browser";
    const NOOP_OPENER_SCRIPT: &str = "#!/bin/sh\nexit 0\n";
    pub(super) const BROWSER_OPENER_BIN: &str = if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };

    fn is_executable_by_os(path: &Path) -> std::io::Result<()> {
        let c_path = CString::new(path.as_os_str().as_bytes()).map_err(|_| {
            std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "browser shim path contains NUL byte",
            )
        })?;
        // SAFETY: `c_path` is a valid NUL-terminated path passed read-only to `access(2)`.
        if unsafe { libc::access(c_path.as_ptr(), libc::X_OK) } == 0 {
            Ok(())
        } else {
            Err(std::io::Error::last_os_error())
        }
    }

    /// 在 CC Switch 应用数据目录下准备 `0700` 私有目录和 `0700` 空操作拦截脚本
    /// （macOS 为 `open`，Linux 为 `xdg-open`），避开可能带 `noexec` 挂载的 `/tmp`。
    /// 已有且内容、权限（含特殊权限位）均匹配时直接复用，否则先写临时文件再原子 rename，
    /// 避免并发触发 ETXTBSY；最后用 `access(X_OK)` 校验所在文件系统确实允许执行，
    /// 防止 `noexec` 挂载导致 Go `exec.LookPath` 跳过拦截脚本并落回真实浏览器命令。
    fn ensure_browser_shim_with(
        data_dir: &Path,
        check_exec: impl FnOnce(&Path) -> std::io::Result<()>,
    ) -> std::io::Result<PathBuf> {
        let abs_data_dir = if data_dir.is_absolute() {
            data_dir.to_path_buf()
        } else {
            std::env::current_dir()?.join(data_dir)
        };
        let shim_dir = abs_data_dir.join(BROWSER_SHIM_DIRNAME);
        let dir_mode = match std::fs::symlink_metadata(&shim_dir) {
            Ok(meta) => {
                if !meta.file_type().is_dir() {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::AlreadyExists,
                        "browser shim path is not a directory",
                    ));
                }
                meta.permissions().mode() & 0o7777
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                std::fs::create_dir_all(&abs_data_dir)?;
                let mut builder = std::fs::DirBuilder::new();
                builder.mode(0o700);
                if let Err(create_err) = builder.create(&shim_dir) {
                    if create_err.kind() == std::io::ErrorKind::AlreadyExists {
                        let meta = std::fs::symlink_metadata(&shim_dir)?;
                        if !meta.file_type().is_dir() {
                            return Err(create_err);
                        }
                        meta.permissions().mode() & 0o7777
                    } else {
                        return Err(create_err);
                    }
                } else {
                    std::fs::symlink_metadata(&shim_dir)?.permissions().mode() & 0o7777
                }
            }
            Err(err) => return Err(err),
        };
        if dir_mode != 0o700 {
            std::fs::set_permissions(&shim_dir, std::fs::Permissions::from_mode(0o700))?;
        }

        let script_path = shim_dir.join(BROWSER_OPENER_BIN);
        let already_valid = std::fs::symlink_metadata(&script_path)
            .ok()
            .is_some_and(|meta| {
                meta.file_type().is_file() && (meta.permissions().mode() & 0o7777) == 0o700
            })
            && std::fs::read(&script_path).ok().as_deref() == Some(NOOP_OPENER_SCRIPT.as_bytes());
        if !already_valid {
            let tmp_path = shim_dir.join(format!(
                ".{BROWSER_OPENER_BIN}.{}.tmp",
                uuid::Uuid::new_v4().simple()
            ));
            let write_result = (|| -> std::io::Result<()> {
                let mut file = std::fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .mode(0o700)
                    .open(&tmp_path)?;
                file.write_all(NOOP_OPENER_SCRIPT.as_bytes())?;
                drop(file);
                std::fs::set_permissions(&tmp_path, std::fs::Permissions::from_mode(0o700))?;
                std::fs::rename(&tmp_path, &script_path)?;
                Ok(())
            })();
            if let Err(err) = write_result {
                let _ = std::fs::remove_file(&tmp_path);
                return Err(err);
            }
        }
        check_exec(&script_path)?;
        Ok(shim_dir)
    }

    fn filter_path_without_opener(current_path: Option<&OsStr>, opener: &str) -> OsString {
        let Some(current_path) = current_path else {
            return OsString::new();
        };
        let kept: Vec<PathBuf> = std::env::split_paths(current_path)
            .filter(|dir| dir.is_absolute() && matches!(dir.join(opener).try_exists(), Ok(false)))
            .collect();
        std::env::join_paths(kept).unwrap_or_default()
    }

    pub(crate) fn suppressed_path_with(
        data_dir: &Path,
        current_path: Option<&OsStr>,
        check_exec: impl FnOnce(&Path) -> std::io::Result<()>,
    ) -> OsString {
        match ensure_browser_shim_with(data_dir, check_exec) {
            Ok(shim_dir) => {
                let mut entries = vec![shim_dir];
                if let Some(existing) = current_path {
                    entries.extend(
                        std::env::split_paths(existing).filter(|dir| !dir.as_os_str().is_empty()),
                    );
                }
                match std::env::join_paths(entries) {
                    Ok(joined) => return joined,
                    Err(error) => {
                        log::warn!(
                            "[AgyAcpLogin] 拼接浏览器拦截 PATH 失败，将过滤原 PATH: {error}"
                        );
                    }
                }
            }
            Err(error) => {
                log::warn!("[AgyAcpLogin] 创建浏览器拦截脚本失败，将过滤原 PATH: {error}");
            }
        }
        filter_path_without_opener(current_path, BROWSER_OPENER_BIN)
    }

    pub(super) fn suppressed_path(data_dir: &Path, current_path: Option<&OsStr>) -> OsString {
        suppressed_path_with(data_dir, current_path, is_executable_by_os)
    }
}

#[cfg(all(test, unix))]
pub(crate) const BROWSER_OPENER_BIN: &str = unix_browser_shim::BROWSER_OPENER_BIN;

/// 拦截 `agy acp --login` 内部的 `auth.OpenBrowser(authURL)` 调用，避免绕过 CC Switch 的
/// 「登录时自动打开浏览器」开关或在开关开启时重复打开浏览器。
pub(crate) fn apply_browser_suppression(
    command: &mut tokio::process::Command,
    bin: &Path,
    data_dir: &Path,
) {
    #[cfg(unix)]
    {
        let _ = bin;
        let suppressed_path =
            unix_browser_shim::suppressed_path(data_dir, std::env::var_os("PATH").as_deref());
        command.env("PATH", suppressed_path);
    }
    #[cfg(windows)]
    {
        let _ = data_dir;
        // 原生 .exe 直接启动不依赖 PATH；清空 PATH 让 Go 的 exec.LookPath("rundll32")
        // 返回 ErrNotFound，在不写伪造可执行文件的情况下阻止 agy 自己弹浏览器。
        isolate_windows_background_exe(command, bin);
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = (command, bin, data_dir);
    }
}

pub(super) async fn wait_for_plan_prompt(mut rx: watch::Receiver<bool>) {
    while !*rx.borrow_and_update() {
        if rx.changed().await.is_err() {
            std::future::pending::<()>().await;
        }
    }
}

/// 持续排空子进程输出（避免后续输出触发 BrokenPipe），返回结尾的一段（未脱敏，只能交给
/// [`login_error_detail`]），
/// 并在 `agy login --no-browser` 输出多 Plan 交互选择提示（无尾随换行）时通知上层中止等待。
pub(super) async fn drain_output_with_plan_detection<R: AsyncRead + Unpin>(
    mut reader: R,
    detect_plan_prompt: bool,
    mut plan_prompt_tx: Option<watch::Sender<bool>>,
) -> Vec<u8> {
    let mut buf = [0u8; 4096];
    let mut output: Vec<u8> = Vec::new();
    let mut tail: Vec<u8> = Vec::new();
    let keep = PLAN_SELECTION_PROMPT_MARKER.len().saturating_sub(1);
    loop {
        match reader.read(&mut buf).await {
            Ok(0) | Err(_) => break,
            Ok(n) => {
                output.extend_from_slice(&buf[..n]);
                if output.len() > OUTPUT_TAIL_LIMIT {
                    output.drain(..output.len() - OUTPUT_TAIL_LIMIT);
                }
                if detect_plan_prompt && plan_prompt_tx.is_some() {
                    tail.extend_from_slice(&buf[..n]);
                    if tail
                        .windows(PLAN_SELECTION_PROMPT_MARKER.len())
                        .any(|window| window == PLAN_SELECTION_PROMPT_MARKER)
                    {
                        if let Some(tx) = plan_prompt_tx.take() {
                            let _ = tx.send(true);
                        }
                        tail.clear();
                    } else if tail.len() > keep {
                        let drain_len = tail.len() - keep;
                        tail.drain(..drain_len);
                    }
                }
            }
        }
    }
    output
}

/// 一个词能不能原样显示：普通单词、`oauth2` 这样的短词、短数字和 `127.0.0.1:7890` 可以；
/// 带路径或参数的、字母数字混在一起又稍长的（授权码、令牌、账号 ID）都不行。
fn is_plain_word(word: &str) -> bool {
    let core = word
        .trim_start_matches(['"', '\'', '`', '(', '[', '{', '<'])
        .trim_end_matches(|c: char| !c.is_alphanumeric());
    if core == "i/o" {
        return true;
    }
    let count = core.chars().count();
    let has_letter = core.chars().any(char::is_alphabetic);
    let has_digit = core.chars().any(|c| c.is_ascii_digit());
    count <= 24
        && !(has_letter && has_digit && count > 8)
        && core.chars().all(|c| {
            c.is_alphanumeric()
                || matches!(c, '_' | '-' | '\'' | '\u{2019}' | '.')
                || (c == ':' && !has_letter)
        })
        && core
            .split(|c: char| !c.is_ascii_digit())
            .all(|digits| digits.len() <= 5)
}

/// 链接只留协议和域名：agy 的验证链接、OAuth 链接的路径和参数里都有凭据。
fn redact_link(word: &str) -> String {
    let start = ["https://", "http://"]
        .iter()
        .filter_map(|scheme| word.find(scheme))
        .min();
    start
        .and_then(|start| url::Url::parse(&word[start..]).ok())
        .and_then(|url| Some(format!("{}://{}/…", url.scheme(), url.host_str()?)))
        .unwrap_or_else(|| "[link]".to_string())
}

/// agy 的报错里可能有授权码、令牌、带参数的链接、邮箱和本机路径，写日志和显示前只放行
/// 认得出是普通文字的部分。
fn redact_error_line(line: &str) -> String {
    // 引号里的路径可能带空格（`C:\Users\Alice Smith`），拆词前先整段去掉
    static QUOTED_PATH: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(r#""[^"]*[/\\][^"]*""#).expect("valid quoted path regex")
    });
    let line = QUOTED_PATH.replace_all(line, |found: &regex::Captures| {
        if found[0].contains("://") {
            found[0].to_string()
        } else {
            "[redacted]".to_string()
        }
    });
    let mut words: Vec<String> = Vec::new();
    for word in line.split_whitespace() {
        let shown = if word.contains("://") {
            redact_link(word)
        } else if word.contains('@') {
            "[email]".to_string()
        } else if is_plain_word(word) {
            word.to_string()
        } else {
            "[redacted]".to_string()
        };
        words.push(shown);
    }
    let text = words.join(" ");
    if text.chars().count() <= MAX_ERROR_DETAIL_CHARS {
        return text;
    }
    let mut cut: String = text.chars().take(MAX_ERROR_DETAIL_CHARS).collect();
    cut.push('…');
    cut
}

/// 从一路输出里取最后一行 `Error: …`（去掉前缀并脱敏）；其他输出一律不外传。
pub(super) fn login_error_detail(output: &[u8]) -> Option<String> {
    static ESCAPES: LazyLock<regex::Regex> = LazyLock::new(|| {
        // CSI 颜色和 OSC 超链接（后者里也藏着完整链接）
        regex::Regex::new(r"\x1b\[[0-9;?]*[ -/]*[@-~]|\x1b\][^\x07\x1b]*(?:\x07|\x1b\\)")
            .expect("valid escape regex")
    });
    let text = String::from_utf8_lossy(output);
    let text = ESCAPES.replace_all(&text, "");
    text.lines()
        .rev()
        .filter_map(|line| {
            let line = line.trim();
            let prefix = line.get(..6)?;
            prefix
                .eq_ignore_ascii_case("error:")
                .then(|| redact_error_line(&line[6..]))
        })
        .find(|detail| !detail.is_empty())
}

/// 进程组已清理后收两路输出，取 agy 的报错；stderr 优先。
async fn collect_login_error(
    drains: impl IntoIterator<Item = JoinHandle<Vec<u8>>>,
) -> Option<String> {
    for drain in drains {
        if let Ok(Ok(output)) = tokio::time::timeout(OUTPUT_DRAIN_WAIT, drain).await {
            if let Some(detail) = login_error_detail(&output) {
                return Some(detail);
            }
        }
    }
    None
}

/// 把 agy 的报错换成前端认得的错误码；没有报错行时仍是原来的笼统提示。
pub(super) fn login_failed_message(detail: Option<&str>) -> String {
    let Some(detail) = detail else {
        return AppError::localized(
            "agy.account.acp_failed",
            "Antigravity 登录未完成，请重试",
            "Antigravity sign-in did not complete. Please try again.",
        )
        .to_string();
    };
    let lower = detail.to_ascii_lowercase();
    if lower.starts_with("account verification is required")
        || lower.starts_with("verify your account")
    {
        return VERIFICATION_REQUIRED_ERROR.to_string();
    }
    format!("{LOGIN_FAILED_ERROR_PREFIX}{detail}")
}

impl RunningAcpLogin {
    /// 启动 `agy acp --login`，等到 stdout 给出合法 Google OAuth 链接再返回（只给测试用）。
    #[cfg(all(test, unix))]
    pub async fn start(bin: &Path, data_dir: &Path, timeout: Duration) -> Result<Self, AppError> {
        Self::start_with_mode(bin, data_dir, timeout, InAppLoginMode::AcpLogin).await
    }

    /// 按指定子命令模式（`agy login --no-browser` 或 `agy acp --login`）启动应用内登录，
    /// 等到 stdout 给出合法 Google OAuth 链接再返回。
    pub async fn start_with_mode(
        bin: &Path,
        data_dir: &Path,
        timeout: Duration,
        mode: InAppLoginMode,
    ) -> Result<Self, AppError> {
        let display_cmd = mode.display_cmd();
        let mut command = crate::agy_config::background_command(bin);
        // 显式移除网关/Key、SSH_* 与强制文件存储开关，确保 agy 走 Google OAuth 并使用本机默认存储
        // （非 WSL 写系统钥匙串，WSL 写 CLI 令牌文件）；配置了自定义目录时在子命令前传 `--gemini_dir`
        // 与凭据读写路径对齐（`agy login` 只认子命令前的全局 flag）。
        // 无 SSH 环境时 agy 1.5 的 `acp --login` 仍会按 $PATH 调起系统浏览器，
        // 这里始终通过 `apply_browser_suppression` 拦截，让前端 `deliverLoginLink()`
        // （配合 `browser_opened: false`）成为打开浏览器的唯一控制点。
        for key in crate::agy_config::LAUNCH_CLEARED_ENV {
            command.env_remove(key);
        }
        if let Some(dir) = crate::agy_config::override_root_dir() {
            let mut arg = std::ffi::OsString::from("--gemini_dir=");
            arg.push(dir.as_os_str());
            command.arg(arg);
        }
        command
            .args(mode.args())
            .env_remove("SSH_CONNECTION")
            .env_remove("SSH_CLIENT")
            .env_remove("SSH_TTY")
            .env_remove("AGY_CLI_FORCE_FILE_TOKEN_STORAGE")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        apply_browser_suppression(&mut command, bin, data_dir);
        apply_neutral_current_dir(&mut command);

        let mut wrapped = wrap_acp_command(command);
        let child = wrapped.spawn().map_err(|error| {
            log::warn!("[AgyAcpLogin] 启动 {display_cmd} 失败: {error}");
            AppError::localized(
                "agy.account.acp_spawn_failed",
                "无法启动 agy 登录进程，请确认 agy 安装正常后重试",
                "Failed to start agy sign-in process. Check your agy installation and try again.",
            )
        })?;

        let mut guard = ChildTreeGuard(Some(child));
        let stdin_pipe = guard.0.as_mut().expect("child present").stdin().take();
        let stdout_pipe = guard.0.as_mut().expect("child present").stdout().take();
        let stderr_pipe = guard.0.as_mut().expect("child present").stderr().take();

        let detect_plan_prompt = mode == InAppLoginMode::CliLoginNoBrowser;
        let (plan_prompt_tx, plan_prompt_rx) = watch::channel(false);
        let stderr_drain = stderr_pipe.map(|stderr| {
            tokio::spawn(drain_output_with_plan_detection(
                stderr,
                detect_plan_prompt,
                Some(plan_prompt_tx.clone()),
            ))
        });

        let Some(stdout) = stdout_pipe else {
            guard.kill_and_wait().await;
            return Err(no_auth_url_error());
        };

        let mut stdout_reader = BufReader::new(stdout);
        let read_result = tokio::time::timeout(LINK_WAIT, async {
            let mut line = String::new();
            loop {
                line.clear();
                match stdout_reader.read_line(&mut line).await {
                    Ok(0) => return Ok::<Option<ParsedAuthUrl>, ()>(None),
                    Ok(_) => {
                        if let Some(parsed) = parse_authorization_url(&line) {
                            return Ok(Some(parsed));
                        }
                    }
                    Err(_) => return Ok(None),
                }
            }
        })
        .await;

        let parsed_url = match read_result {
            Ok(Ok(Some(parsed))) => parsed,
            Ok(Ok(None)) | Ok(Err(())) => {
                // stdout 关闭或读取失败不代表进程退出，必须先杀掉进程组再等待。
                guard.kill_and_wait().await;
                let detail = collect_login_error(stderr_drain).await;
                log::warn!(
                    "[AgyAcpLogin] {display_cmd} 在给出登录链接前关闭输出: {}",
                    detail.as_deref().unwrap_or("无报错行")
                );
                return Err(no_auth_url_error());
            }
            Err(_) => {
                guard.kill_and_wait().await;
                return Err(AppError::localized(
                    "agy.account.acp_link_timeout",
                    "等待 Antigravity CLI 返回登录链接超时，请重试",
                    "Timed out waiting for Antigravity CLI to provide a sign-in link. Please try again.",
                ));
            }
        };

        let stdout_drain = tokio::spawn(drain_output_with_plan_detection(
            stdout_reader,
            detect_plan_prompt,
            Some(plan_prompt_tx),
        ));

        let stdin = Arc::new(Mutex::new(stdin_pipe));
        let stdin_for_waiter = Arc::clone(&stdin);
        let (cancel_tx, mut cancel_rx) = watch::channel(false);
        let (done_tx, done_rx) = oneshot::channel();

        tokio::spawn(async move {
            let outcome = tokio::select! {
                status = guard.wait_for_parent() => {
                    match status {
                        Ok(s) if s.success() => AcpLoginExit {
                            success: true,
                            message: String::new(),
                        },
                        Ok(s) => {
                            // 先清掉后代，管道关了才收得全输出。
                            guard.kill_and_wait().await;
                            let detail =
                                collect_login_error(stderr_drain.into_iter().chain([stdout_drain]))
                                    .await;
                            log::warn!(
                                "[AgyAcpLogin] {display_cmd} 异常退出 (exit={:?}): {}",
                                s.code(),
                                detail.as_deref().unwrap_or("无报错行")
                            );
                            AcpLoginExit {
                                success: false,
                                message: login_failed_message(detail.as_deref()),
                            }
                        }
                        Err(error) => {
                            log::warn!("[AgyAcpLogin] 等待 {display_cmd} 退出失败: {error}");
                            AcpLoginExit {
                                success: false,
                                message: login_failed_message(None),
                            }
                        }
                    }
                }
                _ = wait_for_plan_prompt(plan_prompt_rx) => {
                    log::warn!("[AgyAcpLogin] {display_cmd} 需要交互选择订阅计划，终止应用内登录");
                    AcpLoginExit {
                        success: false,
                        message: AppError::localized(
                            "agy.account.unified_plan_selection_required",
                            "此账号关联了多个 Antigravity 订阅计划，需要在终端手动选择。请在终端运行 agy login 完成登录后，再到授权中心导入。",
                            "This account has multiple Antigravity plans and requires interactive selection. Run `agy login` in a terminal to sign in, then import it in Auth Center.",
                        )
                        .to_string(),
                    }
                }
                _ = wait_for_cancel(&mut cancel_rx) => {
                    AcpLoginExit {
                        success: false,
                        message: AppError::localized(
                            "agy.account.acp_cancelled",
                            "Antigravity 登录已取消",
                            "Antigravity sign-in was cancelled.",
                        )
                        .to_string(),
                    }
                }
                _ = tokio::time::sleep(timeout) => {
                    AcpLoginExit {
                        success: false,
                        message: AppError::localized(
                            "agy.account.acp_timeout",
                            "Antigravity 登录超时，请重试",
                            "Antigravity sign-in timed out. Please try again.",
                        )
                        .to_string(),
                    }
                }
            };
            // 正常退出、失败、取消和超时都清理后代；保留父进程的真实退出结果。
            guard.kill_and_wait().await;
            *stdin_for_waiter.lock().await = None;
            let _ = done_tx.send(outcome);
            // cancel_and_wait 的完成信号，必须晚于进程回收与 stdin 关闭。
            drop(cancel_rx);
        });

        Ok(Self {
            auth_url: parsed_url,
            stdin,
            cancel_tx,
            done: done_rx,
        })
    }
}
