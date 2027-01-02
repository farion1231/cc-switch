//! Antigravity CLI 官方登录的剩余额度：问 agy 自己的 `/usage` 命令
//! （`agy -p /usage --output-format json`），这条命令不调模型、不新建会话，启动 agy 要七八秒。
//!
//! 由 agy 自己处理认证和续期。手动刷新其他账号时使用独立的文件登录和内嵌服务。

use std::future::Future;
use std::path::Path;
use std::process::{Output, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, LazyLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use process_wrap::tokio::{ChildWrapper, CommandWrap, KillOnDrop};
use serde::Deserialize;
use tokio::io::{AsyncBufReadExt, AsyncRead, BufReader};
use tokio::sync::{watch, OwnedRwLockReadGuard, RwLock, RwLockWriteGuard};

use super::agy_account::{
    acp_login::{
        apply_browser_suppression, parse_authorization_url, probe_cli_login, HelpProbeError,
    },
    keychain, refresh_token_of,
};
use super::subscription::{CredentialStatus, QuotaTier, SubscriptionQuota, AGY_CLI_MISSING};
use crate::error::AppError;

const TOOL: &str = "agy";
const TIMEOUT: Duration = Duration::from_secs(30);
/// 提前拿到有效 `/usage` JSON 后，在后台等待 `agy` 自行退出的宽限时间，超时再清理进程树。
const EARLY_RETURN_GRACE: Duration = Duration::from_secs(5);
const OUTDATED_CLI_UNIFIED_QUOTA_ERROR: &str =
    "Antigravity CLI is outdated and cannot query Unified Google Session quota. Run agy update and try again.";

pub const TIER_AGY_GEMINI_FIVE_HOUR: &str = "agy_gemini_five_hour";
pub const TIER_AGY_GEMINI_WEEKLY: &str = "agy_gemini_weekly";
pub const TIER_AGY_GEMINI_ARGON_WEEKLY: &str = "agy_gemini_argon_weekly";
pub const TIER_AGY_THIRD_PARTY_FIVE_HOUR: &str = "agy_third_party_five_hour";
pub const TIER_AGY_THIRD_PARTY_WEEKLY: &str = "agy_third_party_weekly";

#[derive(Deserialize)]
struct UsageOutput {
    status: Option<String>,
    command: Option<UsageCommand>,
}

#[derive(Deserialize)]
struct UsageCommand {
    data: Option<UsageData>,
}

#[derive(Deserialize)]
struct UsageData {
    #[serde(default)]
    groups: Vec<UsageGroup>,
}

#[derive(Deserialize)]
struct UsageGroup {
    #[serde(default)]
    buckets: Vec<UsageBucket>,
}

#[derive(Deserialize)]
struct UsageBucket {
    id: Option<String>,
    remaining_fraction: Option<f64>,
    reset_time: Option<String>,
}

/// agy 的额度分组：Gemini 一组，Claude 和 GPT 共用一组，每组各有 5 小时和每周两档；
/// Pro 档的 Gemini 组另有 Gemini 4 Argon 单独的每周额度。
/// 不认识的桶（以后新增的组）跳过，免得显示成没有文案的档。
fn tier_name(bucket_id: &str) -> Option<&'static str> {
    match bucket_id {
        "gemini-5h" => Some(TIER_AGY_GEMINI_FIVE_HOUR),
        "gemini-weekly" => Some(TIER_AGY_GEMINI_WEEKLY),
        "gemini-argon-wtu-weekly" => Some(TIER_AGY_GEMINI_ARGON_WEEKLY),
        "3p-5h" => Some(TIER_AGY_THIRD_PARTY_FIVE_HOUR),
        "3p-weekly" => Some(TIER_AGY_THIRD_PARTY_WEEKLY),
        _ => None,
    }
}

fn sort_order(name: &str) -> usize {
    match name {
        TIER_AGY_GEMINI_FIVE_HOUR => 0,
        TIER_AGY_GEMINI_WEEKLY => 1,
        TIER_AGY_GEMINI_ARGON_WEEKLY => 2,
        TIER_AGY_THIRD_PARTY_FIVE_HOUR => 3,
        _ => 4,
    }
}

fn parse_usage(stdout: &[u8]) -> Option<Vec<QuotaTier>> {
    let output: UsageOutput = serde_json::from_slice(stdout).ok()?;
    if output.status.as_deref() != Some("SUCCESS") {
        return None;
    }
    let groups = output.command?.data?.groups;
    collect_tiers(
        groups
            .into_iter()
            .flat_map(|group| group.buckets)
            .map(|bucket| (bucket.id, bucket.remaining_fraction, bucket.reset_time)),
    )
}

/// 一组额度桶（id、剩余比例、重置时间）→ 排好序的档；一档都认不出时返回 `None`。
fn collect_tiers(
    buckets: impl IntoIterator<Item = (Option<String>, Option<f64>, Option<String>)>,
) -> Option<Vec<QuotaTier>> {
    let mut tiers: Vec<QuotaTier> = buckets
        .into_iter()
        .filter_map(|(id, remaining, reset_time)| {
            let name = tier_name(id.as_deref()?)?;
            let remaining = remaining?.clamp(0.0, 1.0);
            Some(QuotaTier {
                name: name.to_string(),
                utilization: (1.0 - remaining) * 100.0,
                resets_at: reset_time,
                used_value_usd: None,
                pace_window: Default::default(),
                max_value_usd: None,
            })
        })
        .collect();
    if tiers.is_empty() {
        return None;
    }
    tiers.sort_by_key(|tier| sort_order(&tier.name));
    Some(tiers)
}

#[derive(Debug)]
enum CommandExecError {
    Io(std::io::Error),
    Timeout,
    AuthRequired,
    Cancelled,
}

/// 协调后台 `agy /usage` 子进程与钥匙串变更（切号、清/恢复钥匙串、登录收尾）：
/// `agy /usage` 在访问令牌过期时会向 Google 续期并把旧号凭据写回系统钥匙串；
/// 若与切号并发，续期回写会把刚切好的新号覆盖回旧号。
///
/// - 后台 `/usage` 从启动子进程到进程树彻底退出（含 `EARLY_RETURN_GRACE` 退出宽限期）期间持读锁；
/// - 钥匙串变更进入时先递增 `pending_mutations` 并广播取消代次，立即终止在跑的 `/usage` 进程树，
///   再获取写锁，保证写入与核验期间既无残留旧进程也不会启动新进程。
pub(crate) struct UsageQueryGate {
    execution: Arc<RwLock<()>>,
    pending_mutations: AtomicUsize,
    cancel_tx: watch::Sender<u64>,
}

struct PendingMutationGuard<'a>(&'a AtomicUsize);

impl Drop for PendingMutationGuard<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

/// 钥匙串变更期间持有的排他守卫：持有期间所有既往后台 `agy /usage` 子进程已退出，
/// 且新的 `/usage` 子进程不会启动。
pub(crate) struct UsagePauseGuard<'a> {
    _pending: PendingMutationGuard<'a>,
    _write_guard: RwLockWriteGuard<'a, ()>,
    cancel_tx: &'a watch::Sender<u64>,
}

impl Drop for UsagePauseGuard<'_> {
    fn drop(&mut self) {
        // 释放前再推高一次代次：变更进行中启动的查询即使在守卫释放后才进入
        // `begin_usage_execution`，也会因 `expected_epoch` 过时而退出，不会拿旧登录状态起 `agy`。
        self.cancel_tx
            .send_modify(|epoch| *epoch = epoch.wrapping_add(1));
    }
}

impl UsageQueryGate {
    pub(crate) fn new() -> Self {
        let (cancel_tx, _) = watch::channel(0u64);
        Self {
            execution: Arc::new(RwLock::new(())),
            pending_mutations: AtomicUsize::new(0),
            cancel_tx,
        }
    }

    pub(crate) fn cancel_epoch(&self) -> u64 {
        *self.cancel_tx.borrow()
    }

    /// 终止并等待当前所有后台 `agy /usage` 子进程树（含 `EARLY_RETURN_GRACE` 收尾阶段）退出，
    /// 并返回排他守卫，在守卫释放前阻止新的 `/usage` 子进程启动。
    pub(crate) async fn pause_for_keychain_write(&self) -> UsagePauseGuard<'_> {
        self.pending_mutations.fetch_add(1, Ordering::SeqCst);
        let pending = PendingMutationGuard(&self.pending_mutations);
        self.cancel_tx
            .send_modify(|epoch| *epoch = epoch.wrapping_add(1));
        let write_guard = self.execution.write().await;
        UsagePauseGuard {
            _pending: pending,
            _write_guard: write_guard,
            cancel_tx: &self.cancel_tx,
        }
    }

    async fn begin_usage_execution(
        &self,
        expected_epoch: u64,
    ) -> Option<(OwnedRwLockReadGuard<()>, watch::Receiver<u64>)> {
        if self.pending_mutations.load(Ordering::SeqCst) > 0
            || self.cancel_epoch() != expected_epoch
        {
            return None;
        }
        let read_guard = Arc::clone(&self.execution).read_owned().await;
        let cancel_rx = self.cancel_tx.subscribe();
        // 先订阅再检查 `pending_mutations` 与当前代次：
        // - 若有变更在此之前把 `pending_mutations` 加 1 或推高代次，这里必然看到并立刻放锁退出；
        // - 若有变更在此之后开始，其 `send_modify` 必然晚于 `subscribe()`，`cancel_rx` 一定会被唤醒。
        if self.pending_mutations.load(Ordering::SeqCst) > 0
            || *cancel_rx.borrow() != expected_epoch
        {
            return None;
        }
        Some((read_guard, cancel_rx))
    }
}

static GLOBAL_USAGE_GATE: LazyLock<Arc<UsageQueryGate>> =
    LazyLock::new(|| Arc::new(UsageQueryGate::new()));

pub(crate) fn global_usage_gate() -> Arc<UsageQueryGate> {
    Arc::clone(&GLOBAL_USAGE_GATE)
}

pub(crate) async fn pause_usage_on_exit() -> UsagePauseGuard<'static> {
    GLOBAL_USAGE_GATE.pause_for_keychain_write().await
}

async fn wait_for_cancel(cancel_rx: &mut watch::Receiver<u64>, expected_epoch: u64) {
    loop {
        if *cancel_rx.borrow_and_update() != expected_epoch {
            return;
        }
        if cancel_rx.changed().await.is_err() {
            std::future::pending::<()>().await;
        }
    }
}

struct ChildTreeGuard(Option<Box<dyn ChildWrapper>>);

impl ChildTreeGuard {
    async fn wait(&mut self) -> std::io::Result<std::process::ExitStatus> {
        let status = self.0.as_mut().expect("child present").wait().await?;
        // 正常退出后显式释放 child wrapper（Windows 上关闭 JobObject，避免残留后代进程）。
        drop(self.0.take());
        Ok(status)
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

fn wrap_background_command(mut command: tokio::process::Command) -> CommandWrap {
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    let mut wrapped = CommandWrap::from(command);
    wrapped.wrap(KillOnDrop);
    // 超时或被取消时清理整棵子进程树，避免 Windows/Unix 上残留子进程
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

#[derive(Debug)]
enum UsageCommandResult {
    EarlyTiers(Vec<QuotaTier>),
    Completed(Output),
}

async fn read_usage_stdout<A: AsyncRead + Unpin>(
    stdout: Option<A>,
    send: tokio::sync::oneshot::Sender<Vec<QuotaTier>>,
) -> Result<Vec<u8>, CommandExecError> {
    let mut bytes = Vec::new();
    if let Some(stdout) = stdout {
        let mut reader = BufReader::new(stdout);
        let mut line = Vec::new();
        loop {
            let count = reader
                .read_until(b'\n', &mut line)
                .await
                .map_err(CommandExecError::Io)?;
            if count == 0 {
                break;
            }
            // agy 1.5.24 writes the complete quota before shutting down.
            if let Some(tiers) = parse_usage(&line) {
                let _ = send.send(tiers);
                tokio::io::copy(&mut reader, &mut tokio::io::sink())
                    .await
                    .map_err(CommandExecError::Io)?;
                break;
            }
            if parse_authorization_url(&String::from_utf8_lossy(&line)).is_some() {
                return Err(CommandExecError::AuthRequired);
            }
            bytes.extend_from_slice(&line);
            line.clear();
        }
    }
    Ok(bytes)
}

async fn read_usage_stderr<A: AsyncRead + Unpin>(
    stderr: Option<A>,
) -> Result<Vec<u8>, CommandExecError> {
    let mut bytes = Vec::new();
    if let Some(stderr) = stderr {
        let mut reader = BufReader::new(stderr);
        loop {
            let start = bytes.len();
            let count = reader
                .read_until(b'\n', &mut bytes)
                .await
                .map_err(CommandExecError::Io)?;
            if count == 0 {
                break;
            }
            if parse_authorization_url(&String::from_utf8_lossy(&bytes[start..])).is_some() {
                return Err(CommandExecError::AuthRequired);
            }
        }
    }
    Ok(bytes)
}

#[cfg(test)]
async fn run_usage_command(
    command: tokio::process::Command,
    timeout: Duration,
) -> Result<UsageCommandResult, CommandExecError> {
    let gate = UsageQueryGate::new();
    let epoch = gate.cancel_epoch();
    run_usage_command_with_gate(command, timeout, &gate, epoch).await
}

async fn run_usage_command_with_gate(
    command: tokio::process::Command,
    timeout: Duration,
    gate: &UsageQueryGate,
    expected_epoch: u64,
) -> Result<UsageCommandResult, CommandExecError> {
    run_usage_in_profile(|| Ok((command, None)), timeout, gate, expected_epoch).await
}

async fn run_usage_in_profile(
    prepare: impl FnOnce() -> Result<(tokio::process::Command, Option<QuotaProfile>), String>,
    timeout: Duration,
    gate: &UsageQueryGate,
    expected_epoch: u64,
) -> Result<UsageCommandResult, CommandExecError> {
    let Some((exec_guard, mut cancel_rx)) = gate.begin_usage_execution(expected_epoch).await else {
        return Err(CommandExecError::Cancelled);
    };
    // 取得读锁后才能落盘，释放锁前必须先清理凭据。元组字段按声明顺序析构。
    let (command, profile) =
        prepare().map_err(|e| CommandExecError::Io(std::io::Error::other(e)))?;
    let execution = (profile, exec_guard);
    let mut wrapped = wrap_background_command(command);
    if *cancel_rx.borrow() != expected_epoch {
        return Err(CommandExecError::Cancelled);
    }
    let mut guard = ChildTreeGuard(Some(wrapped.spawn().map_err(CommandExecError::Io)?));
    let stdout = guard.0.as_mut().expect("child present").stdout().take();
    let stderr = guard.0.as_mut().expect("child present").stderr().take();
    let (send, mut ready) = tokio::sync::oneshot::channel();
    let mut io_future = Box::pin(async move {
        tokio::try_join!(read_usage_stdout(stdout, send), read_usage_stderr(stderr))
    });

    let outcome = tokio::select! {
        biased;
        _ = wait_for_cancel(&mut cancel_rx, expected_epoch) => {
            drop(io_future);
            guard.kill_and_wait().await;
            drop(execution);
            return Err(CommandExecError::Cancelled);
        }
        Ok(tiers) = &mut ready => {
            // Keep both pipes open until agy exits. Cancel or timeout kills and reaps the tree
            // before releasing `exec_guard`.
            tokio::spawn(async move {
                let exited_cleanly = tokio::select! {
                    biased;
                    _ = wait_for_cancel(&mut cancel_rx, expected_epoch) => false,
                    result = tokio::time::timeout(EARLY_RETURN_GRACE, async {
                        let _ = (&mut io_future).await;
                        guard.wait().await
                    }) => matches!(result, Ok(Ok(_))),
                };
                if !exited_cleanly {
                    drop(io_future);
                    guard.kill_and_wait().await;
                }
                drop(execution);
            });
            return Ok(UsageCommandResult::EarlyTiers(tiers));
        }
        result = tokio::time::timeout(timeout, async {
            let (stdout, stderr) = (&mut io_future).await?;
            let status = guard.wait().await.map_err(CommandExecError::Io)?;
            Ok::<_, CommandExecError>(Output {
                status,
                stdout,
                stderr,
            })
        }) => result,
    };

    match outcome {
        Ok(Ok(output)) => {
            drop(execution);
            // The process may finish in the same poll that yields its quota.
            if let Ok(tiers) = ready.try_recv() {
                return Ok(UsageCommandResult::EarlyTiers(tiers));
            }
            Ok(UsageCommandResult::Completed(output))
        }
        Ok(Err(error)) => {
            drop(io_future);
            guard.kill_and_wait().await;
            drop(execution);
            Err(error)
        }
        Err(_) => {
            drop(io_future);
            guard.kill_and_wait().await;
            drop(execution);
            // The process may finish in the same poll that hits the timeout.
            if let Ok(tiers) = ready.try_recv() {
                return Ok(UsageCommandResult::EarlyTiers(tiers));
            }
            Err(CommandExecError::Timeout)
        }
    }
}

/// 不能让错误的未来时间戳一直挡住正常刷新。
pub(crate) fn keep_cached_quota(cached: &SubscriptionQuota, incoming: &SubscriptionQuota) -> bool {
    cached.success
        && (!incoming.success || cached.queried_at > incoming.queried_at)
        && cached.queried_at.is_some_and(|at| at <= now_millis())
}

/// 启用第三方网关时只展示已保存的官方额度。
pub(crate) async fn gateway_in_use() -> bool {
    tokio::task::spawn_blocking(crate::agy_config::live_gateway_enabled)
        .await
        .unwrap_or(false)
}

/// 构造后台查询 Antigravity 额度的命令：带全局代理与自动更新禁用，固定中性工作目录，
/// 并拦截 agy 在交互式登录回退时拉起浏览器。
fn build_usage_command(bin: &Path, data_dir: &Path) -> tokio::process::Command {
    usage_command(
        bin,
        data_dir,
        crate::agy_config::override_root_dir().as_deref(),
    )
}

fn usage_command(bin: &Path, data_dir: &Path, root: Option<&Path>) -> tokio::process::Command {
    let mut command = crate::agy_config::background_command(bin);
    if let Some(dir) = root {
        command.arg(format!("--gemini_dir={}", dir.display()));
    }
    command
        .args(["--print", "/usage", "--output-format", "json"])
        // 只问官方登录：GUI 进程里残留的 Key 会让 agy 改走 Key 模式。
        .env_remove("GEMINI_API_KEY")
        .env_remove("GOOGLE_GEMINI_BASE_URL");
    crate::agy_config::apply_neutral_current_dir(&mut command);
    apply_browser_suppression(&mut command, bin, data_dir);
    command
}

const PROFILE_PREFIX: &str = "agy-quota-";
const PROFILE_LOCK: &str = ".cc-switch-quota.lock";

struct QuotaProfile {
    // 清理期间保持锁文件打开，等凭据与子目录删净后再关闭锁句柄并删除锁文件与空目录。
    lock: Option<std::fs::File>,
    dir: Option<tempfile::TempDir>,
}

impl QuotaProfile {
    fn path(&self) -> &Path {
        self.dir.as_ref().expect("quota profile dir present").path()
    }
}

impl Drop for QuotaProfile {
    fn drop(&mut self) {
        let Some(dir) = self.dir.take() else {
            return;
        };
        // 显式接管清理顺序：先在持锁期间删净凭据与子目录，再关闭锁句柄并删除锁文件与空目录，
        // 避免 TempDir::drop 先删掉锁文件却遗留无法被启动清理回收的凭据。
        let path = dir.keep();
        if let Err(error) = retry_fs_cleanup(|| remove_profile_contents(&path)) {
            log::warn!("[AgyQuota] 清理临时登录目录内容失败，保留锁标记待下次启动回收: {error}");
            drop(self.lock.take());
            return;
        }
        drop(self.lock.take());
        if let Err(error) = retry_fs_cleanup(|| remove_profile_root(&path)) {
            log::warn!("[AgyQuota] 清理临时登录目录失败: {error}");
        }
    }
}

fn remove_file_if_exists(path: &Path) -> std::io::Result<()> {
    match std::fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

fn remove_profile_entry(entry: &std::fs::DirEntry) -> std::io::Result<()> {
    let path = entry.path();
    let file_type = match entry.file_type() {
        Ok(file_type) => file_type,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
    };
    let result = if file_type.is_dir() {
        std::fs::remove_dir_all(&path)
    } else {
        match std::fs::remove_file(&path) {
            // Windows 上目录软链接或 junction 需用 remove_dir 删除，不跟随目标。
            Err(_) if file_type.is_symlink() => std::fs::remove_dir(&path),
            other => other,
        }
    };
    match result {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

/// 删除临时登录目录中除锁文件外的所有内容，优先删除含 refresh_token 的凭据文件。
fn remove_profile_contents(root: &Path) -> std::io::Result<()> {
    let mut first_error = None;
    for sensitive in [
        root.join("antigravity-cli").join("antigravity-oauth-token"),
        root.join(keychain::UNIFIED_SESSION_FLAG_FILENAME),
    ] {
        if let Err(error) = remove_file_if_exists(&sensitive) {
            first_error.get_or_insert(error);
        }
    }
    let entries = match std::fs::read_dir(root) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(first_error.unwrap_or(error)),
    };
    for entry in entries {
        let entry = match entry {
            Ok(entry) => entry,
            Err(error) => {
                first_error.get_or_insert(error);
                continue;
            }
        };
        if entry.file_name() == PROFILE_LOCK {
            continue;
        }
        if let Err(error) = remove_profile_entry(&entry) {
            first_error.get_or_insert(error);
        }
    }
    match first_error {
        Some(error) => Err(error),
        None => Ok(()),
    }
}

fn remove_profile_root(root: &Path) -> std::io::Result<()> {
    remove_file_if_exists(&root.join(PROFILE_LOCK))?;
    match std::fs::remove_dir(root) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

fn retry_fs_cleanup(mut action: impl FnMut() -> std::io::Result<()>) -> std::io::Result<()> {
    let attempts = if cfg!(windows) { 5 } else { 1 };
    let mut last_error = None;
    for attempt in 0..attempts {
        match action() {
            Ok(()) => return Ok(()),
            Err(error) => {
                last_error = Some(error);
                if attempt + 1 < attempts {
                    std::thread::sleep(Duration::from_millis(20));
                }
            }
        }
    }
    Err(last_error.expect("at least one attempt"))
}

fn profile_root() -> Option<std::path::PathBuf> {
    dirs::cache_dir().map(|dir| dir.join("com.ccswitch.desktop").join("agy-quota"))
}

/// 崩溃或强制关机时不会执行 TempDir 的析构。仅回收带有本应用标记且未被占用的目录。
pub(crate) fn cleanup_quota_profiles() {
    if let Some(root) = profile_root() {
        cleanup_profiles_in(&root);
    }
}

#[allow(clippy::incompatible_msrv)]
fn cleanup_profiles_in(root: &Path) {
    let Ok(entries) = std::fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        if !entry
            .file_name()
            .to_string_lossy()
            .starts_with(PROFILE_PREFIX)
            || !entry.file_type().is_ok_and(|kind| kind.is_dir())
        {
            continue;
        }
        let path = entry.path();
        let marker = path.join(PROFILE_LOCK);
        if !marker.symlink_metadata().is_ok_and(|meta| meta.is_file()) {
            continue;
        }
        let Ok(lock) = std::fs::File::options().read(true).write(true).open(marker) else {
            continue;
        };
        if lock.try_lock().is_ok() {
            if let Err(error) = remove_profile_contents(&path) {
                log::warn!(
                    "[AgyQuota] 清理上次的临时登录目录内容失败，保留锁标记待下次重试: {error}"
                );
                drop(lock);
                continue;
            }
            drop(lock);
            if let Err(error) = remove_profile_root(&path) {
                log::warn!("[AgyQuota] 清理上次的临时登录目录失败: {error}");
            }
        }
    }
}

#[allow(clippy::incompatible_msrv)]
fn isolated_usage_command(
    bin: &Path,
    data_dir: &Path,
    profiles: &Path,
    credential: &serde_json::Value,
) -> Result<(tokio::process::Command, QuotaProfile), String> {
    std::fs::create_dir_all(profiles).map_err(|e| e.to_string())?;
    let mut builder = tempfile::Builder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        builder.permissions(std::fs::Permissions::from_mode(0o700));
    }
    let dir = builder
        .prefix(PROFILE_PREFIX)
        .tempdir_in(profiles)
        .map_err(|e| e.to_string())?;
    let lock =
        std::fs::File::create_new(dir.path().join(PROFILE_LOCK)).map_err(|e| e.to_string())?;
    lock.try_lock().map_err(|e| e.to_string())?;
    let profile = QuotaProfile {
        lock: Some(lock),
        dir: Some(dir),
    };
    let root = profile.path();
    // agy 1.6.6 的 CLI 文件模式共用同一文件名，区别于桌面端的两个 standalone 文件。
    if keychain::is_unified_credential(credential) {
        crate::config::atomic_write_private(
            &root.join(keychain::UNIFIED_SESSION_FLAG_FILENAME),
            b"",
        )
        .map_err(|e| e.to_string())?;
    }
    let cli = root.join("antigravity-cli");
    std::fs::create_dir(&cli).map_err(|e| e.to_string())?;
    crate::config::atomic_write_private(
        &cli.join("antigravity-oauth-token"),
        &serde_json::to_vec(credential).map_err(|e| e.to_string())?,
    )
    .map_err(|e| e.to_string())?;

    // 仅指定 --gemini_dir 仍可能读系统钥匙串或复用当前账号的共享服务。
    let mut command = usage_command(bin, data_dir, Some(root));
    command
        .arg("--no-server")
        .env("AGY_CLI_FORCE_FILE_TOKEN_STORAGE", "1")
        .env_remove("AGY_ADC_AUTH")
        .env_remove("GOOGLE_APPLICATION_CREDENTIALS");
    for name in crate::agy_config::LAUNCH_CLEARED_ENV {
        command.env_remove(name);
    }
    Ok((command, profile))
}

pub(crate) async fn query_saved_quota(
    credential: &serde_json::Value,
    gate: &UsageQueryGate,
    epoch: u64,
) -> Result<SubscriptionQuota, String> {
    let Some(bin) = tokio::task::spawn_blocking(crate::agy_config::agy_bin_for_cc_switch)
        .await
        .map_err(|e| e.to_string())??
    else {
        return Ok(cli_missing_quota());
    };
    if let Some(quota) =
        ensure_unified_session_cli_support(Ok(keychain::is_unified_credential(credential)), || {
            probe_cli_login(&bin)
        })
        .await?
    {
        return Ok(quota);
    }
    // 定位 CLI、探测登录能力也可能耗时数秒。
    if gateway_in_use().await {
        return Ok(SubscriptionQuota::not_found(TOOL));
    }
    let profiles = profile_root().ok_or("Antigravity quota cache directory is unavailable")?;
    let data_dir = crate::config::get_app_config_dir();
    quota_from_usage_result(
        run_usage_in_profile(
            || {
                let (command, profile) =
                    isolated_usage_command(&bin, &data_dir, &profiles, credential)?;
                Ok((command, Some(profile)))
            },
            TIMEOUT,
            gate,
            epoch,
        )
        .await,
    )
}

fn uses_file_token_storage(is_set: impl FnMut(&str) -> bool) -> bool {
    [
        "SSH_CONNECTION",
        "SSH_CLIENT",
        "SSH_TTY",
        "AGY_CLI_FORCE_FILE_TOKEN_STORAGE",
    ]
    .into_iter()
    .any(is_set)
}

fn keychain_quota_failure(read: Result<Option<String>, AppError>) -> Option<SubscriptionQuota> {
    let raw = match read {
        Ok(raw) => raw,
        Err(_) => {
            return Some(SubscriptionQuota::error(
                TOOL,
                CredentialStatus::Valid,
                "Could not read the Antigravity sign-in. Check keychain access and try again."
                    .to_string(),
            ));
        }
    };
    if let Some(credential) = raw.as_deref().and_then(|raw| keychain::decode(raw).ok()) {
        if refresh_token_of(&credential).is_some() {
            return None;
        }
        let has_access_token = credential
            .pointer("/token/access_token")
            .and_then(serde_json::Value::as_str)
            .is_some_and(|token| !token.is_empty());
        let access_token_current = match credential.pointer("/token/expiry") {
            None | Some(serde_json::Value::Null) => true,
            Some(expiry) => expiry
                .as_str()
                .and_then(|expiry| chrono::DateTime::parse_from_rfc3339(expiry).ok())
                .is_some_and(|expiry| expiry.timestamp() > chrono::Utc::now().timestamp()),
        };
        if has_access_token && access_token_current {
            return None;
        }
    }
    Some(SubscriptionQuota::error(
        TOOL,
        CredentialStatus::Expired,
        "Sign in with Antigravity before checking quota.".to_string(),
    ))
}

fn active_unified_session_flag() -> Result<bool, AppError> {
    if keychain::has_active_unified_session()? {
        return Ok(true);
    }
    if let Some(dir) = crate::agy_config::override_root_dir() {
        return keychain::has_unified_session_flag_in(&dir);
    }
    Ok(false)
}

/// 当本机处于 Unified Google Session 模式时，旧版 `agy`（< 1.5.28，不支持 `agy login --no-browser`）
/// 会忽略 `antigravity-unified-session` 与 `gemini:antigravity-unified`，转而读取残留的旧槽位
/// `gemini:antigravity`，导致把旧账号的额度错记到当前 Unified 账号下。
/// 在启动 `agy /usage` 前先核对 `agy` 是否支持 Unified Session，不支持或探测失败时一律阻断。
async fn ensure_unified_session_cli_support<P, PFut>(
    unified_active: Result<bool, AppError>,
    probe_unified_cli: P,
) -> Result<Option<SubscriptionQuota>, String>
where
    P: FnOnce() -> PFut,
    PFut: Future<Output = Result<bool, HelpProbeError>>,
{
    match unified_active {
        Ok(false) => Ok(None),
        Err(error) => {
            log::warn!("[AgyQuota] 检查 Unified Google Session 标记失败: {error}");
            Ok(Some(SubscriptionQuota::error(
                TOOL,
                CredentialStatus::Valid,
                "Could not read the Antigravity sign-in. Check keychain access and try again."
                    .to_string(),
            )))
        }
        Ok(true) => match probe_unified_cli().await {
            Ok(true) => Ok(None),
            Ok(false) => {
                log::warn!(
                    "[AgyQuota] 当前为 Unified Google Session，但本机 agy CLI 不支持（缺少 agy login --no-browser），跳过 /usage 查询以避免读取旧槽位账号的额度"
                );
                Ok(Some(SubscriptionQuota::error(
                    TOOL,
                    CredentialStatus::Valid,
                    OUTDATED_CLI_UNIFIED_QUOTA_ERROR.to_string(),
                )))
            }
            Err(HelpProbeError::Io(error)) => {
                log::warn!("[AgyQuota] 探测 agy Unified Google Session 能力失败: {error}");
                Ok(Some(SubscriptionQuota::error(
                    TOOL,
                    CredentialStatus::Valid,
                    "Failed to run agy to query quota. Check your agy installation and try again."
                        .to_string(),
                )))
            }
            Err(HelpProbeError::Timeout) => {
                log::warn!("[AgyQuota] 探测 agy Unified Google Session 能力超时");
                Err("Antigravity quota query timed out".to_string())
            }
        },
    }
}

/// 由 `subscription::get_subscription_quota("agy")` 分发。网关在用（官方登录没在用）时按
/// 普通「没有凭据」处理（卡片不显示）；没装 agy 时返回带 `AGY_CLI_MISSING` 标记的 `not_found`
/// 供界面提示去「应用」页安装；已找到可执行文件但启动失败、超时、没登录或输出看不懂都写成查询
/// 失败，错误里不带 agy 的原始输出。
pub(crate) async fn get_agy_subscription_quota() -> Result<SubscriptionQuota, String> {
    get_agy_subscription_quota_with_login(false).await
}

fn cli_missing_quota() -> SubscriptionQuota {
    SubscriptionQuota {
        credential_message: Some(AGY_CLI_MISSING.to_string()),
        // 通用用量查询没有 `error` 时会把 `credential_message` 当错误文字显示，别漏出标记
        error: Some("未找到 Antigravity CLI (Antigravity CLI was not found)".to_string()),
        ..SubscriptionQuota::not_found(TOOL)
    }
}

/// Recheck gateway mode after waiting for the live-query lock.
pub(crate) async fn get_agy_subscription_quota_with_login(
    known_login: bool,
) -> Result<SubscriptionQuota, String> {
    let gate = global_usage_gate();
    let start_epoch = gate.cancel_epoch();
    if gateway_in_use().await {
        return Ok(SubscriptionQuota::not_found(TOOL));
    }
    let Some(bin) = tokio::task::spawn_blocking(crate::agy_config::agy_bin_for_cc_switch)
        .await
        .map_err(|e| e.to_string())??
    else {
        log::debug!("[AgyQuota] 未找到 agy 可执行文件，跳过额度查询");
        return Ok(cli_missing_quota());
    };
    let adc_auth =
        std::env::var("AGY_ADC_AUTH").is_ok_and(|value| value.eq_ignore_ascii_case("true"));
    // 查额度是后台操作，缺少可用的钥匙串凭据时别让 agy 回退到交互式登录。
    // ADC 和文件凭据模式不依赖这个钥匙串条目。
    if !known_login
        && keychain::supported()
        && !adc_auth
        && !uses_file_token_storage(|name| std::env::var_os(name).is_some())
    {
        let failure =
            tokio::task::spawn_blocking(
                || keychain_quota_failure(keychain::read_active_keychain()),
            )
            .await
            .map_err(|e| e.to_string())?;
        if let Some(quota) = failure {
            return Ok(quota);
        }
    }
    let unified_active = if adc_auth {
        Ok(false)
    } else {
        tokio::task::spawn_blocking(active_unified_session_flag)
            .await
            .map_err(|e| e.to_string())?
    };
    // build_usage_command 带上设置里的全局代理并隔离后台子进程环境；进程树的清理
    // 和 Windows 隐藏窗口由 run_usage_command_with_gate 负责。
    query_usage_quota_checked(
        &bin,
        &crate::config::get_app_config_dir(),
        TIMEOUT,
        unified_active,
        &gate,
        start_epoch,
    )
    .await
}

/// 先确认 agy 认得当前登录槽位，再走 gate 查额度。探测只跑 `login --help`，不读钥匙串，
/// 不用进 gate；探测期间若切了号，epoch 已过期，后面的 `/usage` 不会启动。
pub(crate) async fn query_usage_quota_checked(
    bin: &Path,
    data_dir: &Path,
    timeout: Duration,
    unified_active: Result<bool, AppError>,
    gate: &UsageQueryGate,
    expected_epoch: u64,
) -> Result<SubscriptionQuota, String> {
    if let Some(quota) =
        ensure_unified_session_cli_support(unified_active, || probe_cli_login(bin)).await?
    {
        return Ok(quota);
    }
    query_usage_quota_with_gate(bin, data_dir, timeout, gate, expected_epoch).await
}

#[cfg(all(test, unix))]
async fn query_usage_quota(
    bin: &Path,
    data_dir: &Path,
    timeout: Duration,
) -> Result<SubscriptionQuota, String> {
    let gate = UsageQueryGate::new();
    let epoch = gate.cancel_epoch();
    query_usage_quota_with_gate(bin, data_dir, timeout, &gate, epoch).await
}

pub(crate) async fn query_usage_quota_with_gate(
    bin: &Path,
    data_dir: &Path,
    timeout: Duration,
    gate: &UsageQueryGate,
    expected_epoch: u64,
) -> Result<SubscriptionQuota, String> {
    let command = build_usage_command(bin, data_dir);
    quota_from_usage_result(
        run_usage_command_with_gate(command, timeout, gate, expected_epoch).await,
    )
}

#[cfg(test)]
pub(crate) async fn quota_from_command_with_gate(
    command: tokio::process::Command,
    timeout: Duration,
    gate: &UsageQueryGate,
    expected_epoch: u64,
) -> Result<SubscriptionQuota, String> {
    quota_from_usage_result(
        run_usage_command_with_gate(command, timeout, gate, expected_epoch).await,
    )
}

fn quota_from_usage_result(
    result: Result<UsageCommandResult, CommandExecError>,
) -> Result<SubscriptionQuota, String> {
    let tiers = match result {
        Ok(UsageCommandResult::EarlyTiers(tiers)) => tiers,
        Ok(UsageCommandResult::Completed(output)) => {
            let tiers = output
                .status
                .success()
                .then(|| parse_usage(&output.stdout))
                .flatten();
            let Some(tiers) = tiers else {
                log::warn!(
                    "[AgyQuota] agy /usage 未返回有效额度（exit={:?}, stdout={}B, stderr={}B）",
                    output.status.code(),
                    output.stdout.len(),
                    output.stderr.len()
                );
                return Ok(SubscriptionQuota::error(
                    TOOL,
                    CredentialStatus::Valid,
                    "Antigravity did not return quota. Sign in with agy and try again.".to_string(),
                ));
            };
            tiers
        }
        Err(CommandExecError::Io(error)) => {
            log::warn!("[AgyQuota] 启动或执行 agy 失败: {error}");
            return Ok(SubscriptionQuota::error(
                TOOL,
                CredentialStatus::Valid,
                "Failed to run agy to query quota. Check your agy installation and try again."
                    .to_string(),
            ));
        }
        Err(CommandExecError::Timeout) => {
            log::warn!("[AgyQuota] agy /usage 查询超时（{}s）", TIMEOUT.as_secs());
            return Err("Antigravity quota query timed out".to_string());
        }
        Err(CommandExecError::AuthRequired) => {
            log::warn!("[AgyQuota] agy /usage 触发交互式登录回退，已中止后台查询");
            return Ok(SubscriptionQuota::error(
                TOOL,
                CredentialStatus::Expired,
                "Antigravity sign-in required. Sign in again and retry.".to_string(),
            ));
        }
        Err(CommandExecError::Cancelled) => {
            log::debug!("[AgyQuota] agy /usage 因账号切换或登录变更已中止");
            return Ok(SubscriptionQuota::not_found(TOOL));
        }
    };
    Ok(SubscriptionQuota {
        tool: TOOL.to_string(),
        credential_status: CredentialStatus::Valid,
        credential_message: None,
        success: true,
        tiers,
        extra_usage: None,
        reset_credits: None,
        credits_balance: None,
        plan_name: None,
        error: None,
        queried_at: Some(now_millis()),
    })
}

fn now_millis() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ssh_or_explicit_file_storage_skips_keychain_precheck() {
        assert!(!uses_file_token_storage(|_| false));
        for name in [
            "SSH_CONNECTION",
            "SSH_CLIENT",
            "SSH_TTY",
            "AGY_CLI_FORCE_FILE_TOKEN_STORAGE",
        ] {
            assert!(uses_file_token_storage(|candidate| candidate == name));
        }
    }

    #[test]
    fn startup_only_removes_abandoned_quota_profiles() {
        let root = tempfile::tempdir().unwrap();
        let orphan = root.path().join("agy-quota-orphan");
        let unrelated = root.path().join("agy-quota-unrelated");
        std::fs::create_dir(&orphan).unwrap();
        std::fs::create_dir(&unrelated).unwrap();
        std::fs::write(orphan.join(PROFILE_LOCK), "").unwrap();
        cleanup_profiles_in(root.path());
        assert!(!orphan.exists());
        assert!(unrelated.exists());
    }

    #[test]
    fn quota_profile_removes_credentials_first_and_keeps_lock_marker_when_blocked() {
        let data = tempfile::tempdir().unwrap();
        let credential = serde_json::json!({
            "token": { "refresh_token": "fixture-secret" },
            "unified": true,
        });
        let (_, profile) =
            isolated_usage_command(Path::new("agy.exe"), data.path(), data.path(), &credential)
                .unwrap();
        let root = profile.path().to_owned();
        let token_file = root.join("antigravity-cli").join("antigravity-oauth-token");
        let unified_flag = root.join(keychain::UNIFIED_SESSION_FLAG_FILENAME);
        let lock_file = root.join(PROFILE_LOCK);

        #[cfg(windows)]
        let blocker = {
            use std::os::windows::fs::OpenOptionsExt;
            let busy = root.join("busy.tmp");
            std::fs::write(&busy, b"busy").unwrap();
            std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .share_mode(0)
                .open(&busy)
                .unwrap()
        };
        #[cfg(unix)]
        let blocker = {
            use std::os::unix::fs::PermissionsExt;
            // root 用户可忽略目录只读权限，测试不依赖该路径。
            if unsafe { libc::geteuid() } == 0 {
                drop(profile);
                assert!(!root.exists());
                return;
            }
            let busy_dir = root.join("busy-dir");
            std::fs::create_dir(&busy_dir).unwrap();
            std::fs::write(busy_dir.join("busy.tmp"), b"busy").unwrap();
            std::fs::set_permissions(&busy_dir, std::fs::Permissions::from_mode(0o500)).unwrap();
            busy_dir
        };

        drop(profile);
        assert!(
            !token_file.exists(),
            "credential file must be removed even if another entry is locked"
        );
        assert!(!unified_flag.exists());
        assert!(
            lock_file.exists(),
            "lock marker must remain so startup cleanup can reclaim the directory"
        );

        // 阻塞解除前，启动清理同样保留锁标记不丢弃目录。
        cleanup_profiles_in(data.path());
        assert!(lock_file.exists());

        #[cfg(windows)]
        drop(blocker);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&blocker, std::fs::Permissions::from_mode(0o700)).unwrap();
        }

        cleanup_profiles_in(data.path());
        assert!(!root.exists());
    }

    #[test]
    fn isolated_quota_uses_a_private_cli_profile_for_each_login_format() {
        let data = tempfile::tempdir().unwrap();
        for unified in [false, true] {
            let credential = serde_json::json!({
                "token": { "refresh_token": "fixture-secret" },
                "unified": unified,
            });
            let (command, profile) =
                isolated_usage_command(Path::new("agy.exe"), data.path(), data.path(), &credential)
                    .unwrap();
            let root = profile.path().to_owned();
            cleanup_profiles_in(data.path());
            let file = root.join("antigravity-cli/antigravity-oauth-token");
            assert_eq!(
                serde_json::from_slice::<serde_json::Value>(&std::fs::read(file).unwrap()).unwrap(),
                credential
            );
            assert_eq!(
                keychain::has_unified_session_flag_in(&root).unwrap(),
                unified
            );
            let args = command.as_std().get_args().collect::<Vec<_>>();
            assert_eq!(
                args[0],
                std::ffi::OsStr::new(&format!("--gemini_dir={}", root.display()))
            );
            assert!(args.iter().any(|arg| *arg == "--no-server"));
            assert!(!format!("{command:?}").contains("fixture-secret"));
            assert!(command
                .as_std()
                .get_envs()
                .any(|(k, v)| k == "AGY_CLI_FORCE_FILE_TOKEN_STORAGE"
                    && v == Some(std::ffi::OsStr::new("1"))));
            drop(profile);
            assert!(!root.exists());
        }
    }

    #[test]
    fn quota_requires_a_usable_local_login() {
        for raw in [
            None,
            Some("not JSON"),
            Some(r#"{"writer_id":"fixture","auth_method":"consumer"}"#),
            Some(r#"{"token":{"refresh_token":""}}"#),
            Some(r#"{"token":{"access_token":"fixture","expiry":"2000-01-01T00:00:00Z"}}"#),
        ] {
            let quota = keychain_quota_failure(Ok(raw.map(str::to_owned))).unwrap();
            assert!(matches!(quota.credential_status, CredentialStatus::Expired));
            assert!(!quota.success);
        }

        for raw in [
            r#"{"token":{"refresh_token":"fixture","expiry":"2000-01-01T00:00:00Z"}}"#,
            r#"{"token":{"access_token":"fixture","expiry":"2099-01-01T00:00:00Z"}}"#,
        ] {
            assert!(keychain_quota_failure(Ok(Some(raw.to_owned()))).is_none());
        }

        let quota = keychain_quota_failure(Err(AppError::Config("PRIVATE".into()))).unwrap();
        assert!(matches!(quota.credential_status, CredentialStatus::Valid));
        assert!(!quota.error.unwrap().contains("PRIVATE"));
    }

    // agy 1.4.3 `/usage --output-format json` 的真实结构（数值改过）
    const SAMPLE: &str = r#"{
      "conversation_id": "", "status": "SUCCESS", "response": "...",
      "usage": {"input_tokens": 0, "output_tokens": 0},
      "command": {"name": "usage", "data": {"description": "...", "groups": [
        {"name": "Gemini Models", "buckets": [
          {"id": "gemini-weekly", "window": "weekly", "remaining_fraction": 0.75, "reset_time": "2026-10-27T15:13:36Z"},
          {"id": "gemini-5h", "window": "5h", "remaining_fraction": 1, "reset_time": "2026-10-21T04:16:37Z"},
          {"id": "gemini-argon-wtu-weekly", "window": "weekly", "remaining_fraction": 0.8, "reset_time": "2026-10-27T18:00:00Z"}
        ]},
        {"name": "Claude and GPT models", "buckets": [
          {"id": "3p-weekly", "window": "weekly", "remaining_fraction": 0.1, "reset_time": "2026-10-27T23:16:37Z"},
          {"id": "3p-5h", "window": "5h", "remaining_fraction": 0, "reset_time": "2026-10-21T04:16:37Z"},
          {"id": "future-bucket", "remaining_fraction": 0.5}
        ]}
      ]}}
    }"#;

    #[test]
    fn keeps_each_group_and_window_as_its_own_tier() {
        let tiers = parse_usage(SAMPLE.as_bytes()).unwrap();
        let names: Vec<_> = tiers.iter().map(|t| t.name.as_str()).collect();
        assert_eq!(
            names,
            [
                TIER_AGY_GEMINI_FIVE_HOUR,
                TIER_AGY_GEMINI_WEEKLY,
                TIER_AGY_GEMINI_ARGON_WEEKLY,
                TIER_AGY_THIRD_PARTY_FIVE_HOUR,
                TIER_AGY_THIRD_PARTY_WEEKLY,
            ]
        );
        let used: Vec<_> = tiers.iter().map(|t| t.utilization.round()).collect();
        assert_eq!(used, [0.0, 25.0, 20.0, 100.0, 90.0]);
        assert_eq!(tiers[1].resets_at.as_deref(), Some("2026-10-27T15:13:36Z"));
        assert_eq!(tiers[2].resets_at.as_deref(), Some("2026-10-27T18:00:00Z"));
    }

    /// 网关在用时不起 agy：直接按「没有凭据」返回，不会把空的额度组报成「没登录」。
    #[tokio::test]
    #[serial_test::serial]
    async fn no_live_query_while_the_gateway_is_in_use() {
        let _home = crate::test_support::TestHome::new();
        let path = crate::agy_config::gateway_config_path();
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(
            &path,
            r#"{"gateway":{"enabled":true,"url":"https://relay.example","apiKey":"k"}}"#,
        )
        .unwrap();
        let quota = get_agy_subscription_quota().await.unwrap();
        assert!(!quota.success);
        assert_eq!(
            serde_json::to_value(&quota).unwrap(),
            serde_json::to_value(SubscriptionQuota::not_found(TOOL)).unwrap()
        );
    }

    #[test]
    fn failed_or_empty_output_is_not_quota() {
        assert!(parse_usage(b"not json").is_none());
        assert!(parse_usage(br#"{"status":"ERROR","command":null}"#).is_none());
        assert!(parse_usage(br#"{"status":"SUCCESS","command":{"data":{"groups":[]}}}"#).is_none());
        // 缺比例的桶不当成满额
        assert!(parse_usage(
            br#"{"status":"SUCCESS","command":{"data":{"groups":[{"buckets":[{"id":"gemini-5h"}]}]}}}"#
        )
        .is_none());
    }

    #[cfg(unix)]
    mod unix {
        use super::*;
        use std::os::unix::fs::PermissionsExt;
        use std::path::PathBuf;
        use std::time::Instant;

        const AUTH_URL: &str = concat!(
            "https://accounts.google.com/o/oauth2/auth?access_type=offline&client_id=test",
            "&redirect_uri=https%3A%2F%2Fantigravity.google%2Foauth-callback",
            "&response_type=code&state=test-state",
        );

        fn write_script(dir: &Path, name: &str, body: &str) -> PathBuf {
            let path = dir.join(name);
            std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
            path
        }

        #[tokio::test]
        #[serial_test::serial]
        async fn suppresses_browser_and_fails_fast_on_stderr_auth_prompt() {
            let dir = tempfile::tempdir().unwrap();
            let opener = crate::services::agy_account::acp_login::BROWSER_OPENER_BIN;
            let marker = dir.path().join("browser-opened");
            write_script(
                dir.path(),
                opener,
                r#"printf 'opened\n' > "$CC_SWITCH_TEST_AGY_BROWSER_MARKER""#,
            );
            let mut path_entries = vec![dir.path().to_path_buf()];
            if let Some(path) = std::env::var_os("PATH") {
                path_entries.extend(std::env::split_paths(&path));
            }
            let _env = crate::test_support::EnvVars::new()
                .set("PATH", std::env::join_paths(path_entries).unwrap())
                .set("CC_SWITCH_TEST_AGY_BROWSER_MARKER", &marker);

            let bin = write_script(
                dir.path(),
                "agy",
                &format!(
                    r#"
{opener} '{AUTH_URL}' >&2
/bin/sleep 60 &
printf '%s\n' 'Authentication required. Please visit the URL to log in:' \
  '  {AUTH_URL}' '' 'Waiting for authentication (timeout 60s)...' \
  'Or, paste the authorization code here and press Enter:' >&2
wait
"#
                ),
            );
            let data_dir = dir.path().join("app-data");
            let start = Instant::now();
            let quota = query_usage_quota(&bin, &data_dir, Duration::from_secs(30))
                .await
                .unwrap();

            assert!(!marker.exists());
            assert!(start.elapsed() < Duration::from_secs(5));
            assert!(!quota.success);
            assert!(matches!(quota.credential_status, CredentialStatus::Expired));
            assert_eq!(
                quota.error.as_deref(),
                Some("Antigravity sign-in required. Sign in again and retry.")
            );
        }

        #[tokio::test]
        #[serial_test::serial]
        async fn detects_stdout_auth_url_after_non_utf8_crlf_output() {
            let dir = tempfile::tempdir().unwrap();
            let bin = write_script(
                dir.path(),
                "agy",
                &format!(r"printf '\377\r\n  %s\r\n' '{AUTH_URL}'"),
            );
            let quota = query_usage_quota(&bin, dir.path(), Duration::from_secs(5))
                .await
                .unwrap();

            assert!(!quota.success);
            assert!(matches!(quota.credential_status, CredentialStatus::Expired));
        }

        #[tokio::test]
        #[serial_test::serial]
        async fn parses_successful_usage_output() {
            let dir = tempfile::tempdir().unwrap();
            let bin = write_script(
                dir.path(),
                "agy",
                &format!("/bin/cat <<'USAGE_JSON'\n{SAMPLE}\nUSAGE_JSON"),
            );
            let quota = query_usage_quota(&bin, dir.path(), Duration::from_secs(5))
                .await
                .unwrap();

            assert!(quota.success);
            assert!(matches!(quota.credential_status, CredentialStatus::Valid));
            assert_eq!(quota.tiers.len(), 5);
            assert_eq!(quota.tiers[0].name, TIER_AGY_GEMINI_FIVE_HOUR);
        }

        #[tokio::test]
        #[serial_test::serial]
        async fn preserves_error_for_nonzero_exit_without_auth_url() {
            let dir = tempfile::tempdir().unwrap();
            let bin = write_script(
                dir.path(),
                "agy",
                "printf '%s' 'quota unavailable' >&2\nexit 1",
            );
            let quota = query_usage_quota(&bin, dir.path(), Duration::from_secs(5))
                .await
                .unwrap();

            assert!(!quota.success);
            assert!(matches!(quota.credential_status, CredentialStatus::Valid));
        }
    }

    #[tokio::test]
    async fn run_usage_command_captures_stdout_at_eof() {
        #[cfg(windows)]
        let ok_cmd = {
            let mut cmd = tokio::process::Command::new("cmd");
            cmd.args(["/C", "echo agy-ok"]);
            cmd
        };
        #[cfg(not(windows))]
        let ok_cmd = {
            let mut cmd = tokio::process::Command::new("sh");
            cmd.args(["-c", "printf 'agy-ok\\n'"]);
            cmd
        };
        let UsageCommandResult::Completed(output) =
            run_usage_command(ok_cmd, Duration::from_secs(5))
                .await
                .unwrap()
        else {
            panic!("non-quota output should reach EOF");
        };
        assert!(output.status.success());
        assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "agy-ok");
    }

    #[test]
    fn usage_command_disables_auto_update_and_isolates_windows_exe() {
        use std::ffi::OsStr;

        let dir = tempfile::tempdir().unwrap();
        let exe_cmd = build_usage_command(Path::new(r"C:\agy\agy.exe"), dir.path());
        let std_exe = exe_cmd.as_std();
        let envs: Vec<(&OsStr, Option<&OsStr>)> = std_exe.get_envs().collect();
        assert!(envs.contains(&(
            OsStr::new("AGY_CLI_DISABLE_AUTO_UPDATE"),
            Some(OsStr::new("true"))
        )));
        assert!(envs.contains(&(OsStr::new("GEMINI_API_KEY"), None)));
        assert!(envs.contains(&(OsStr::new("GOOGLE_GEMINI_BASE_URL"), None)));
        assert!(std_exe.get_current_dir().is_some());

        #[cfg(windows)]
        {
            assert!(envs.contains(&(
                OsStr::new("NoDefaultCurrentDirectoryInExePath"),
                Some(OsStr::new("1"))
            )));
            assert!(envs.contains(&(OsStr::new("PATH"), Some(OsStr::new("")))));

            let cmd_wrapper = build_usage_command(Path::new(r"C:\agy\agy.cmd"), dir.path());
            let cmd_envs: Vec<(&OsStr, Option<&OsStr>)> = cmd_wrapper.as_std().get_envs().collect();
            assert!(cmd_envs.contains(&(
                OsStr::new("NoDefaultCurrentDirectoryInExePath"),
                Some(OsStr::new("1"))
            )));
            assert!(!cmd_envs
                .iter()
                .any(|(k, _)| k.to_str().is_some_and(|s| s.eq_ignore_ascii_case("PATH"))));
        }
    }

    #[cfg(windows)]
    #[test]
    fn wrap_background_command_preserves_create_no_window_with_job_object() {
        let dir = tempfile::tempdir().unwrap();
        let cmd = build_usage_command(Path::new(r"C:\agy\agy.exe"), dir.path());
        let wrapped = wrap_background_command(cmd);
        let flags = wrapped
            .get_wrap::<process_wrap::tokio::CreationFlags>()
            .expect("CreationFlags wrapper must be present");
        assert_eq!(flags.0 .0, 0x0800_0000);
        assert!(wrapped.has_wrap::<process_wrap::tokio::JobObject>());
    }

    /// 前端按这两个值提示去装 CLI（`AGY_CLI_MISSING`），改了要同步。
    #[test]
    fn cli_missing_quota_is_not_found_with_marker() {
        let json = serde_json::to_value(cli_missing_quota()).unwrap();
        assert_eq!(json["credentialStatus"], "not_found");
        assert_eq!(json["credentialMessage"], "agy_cli_missing");
        assert_eq!(json["success"], false);
        assert!(json["error"].as_str().is_some_and(|e| !e.is_empty()));
    }

    #[test]
    fn io_exec_error_maps_to_valid_credential_error_instead_of_not_found() {
        let quota = quota_from_usage_result(Err(CommandExecError::Io(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            "spawn failed",
        ))))
        .unwrap();
        assert!(!quota.success);
        assert!(matches!(quota.credential_status, CredentialStatus::Valid));
        assert_eq!(
            quota.error.as_deref(),
            Some("Failed to run agy to query quota. Check your agy installation and try again.")
        );
    }

    #[tokio::test]
    async fn run_usage_command_returns_early_on_valid_json_without_waiting_for_exit() {
        let dir = tempfile::tempdir().unwrap();
        let sample_path = dir.path().join("usage.json");
        let compact = SAMPLE.split_whitespace().collect::<Vec<_>>().join(" ");
        std::fs::write(&sample_path, format!("{compact}\n")).unwrap();

        #[cfg(windows)]
        let slow_exit_cmd = {
            let mut cmd = tokio::process::Command::new("cmd");
            cmd.current_dir(dir.path())
                .args(["/C", "type usage.json & ping -n 6 127.0.0.1 >nul"]);
            cmd
        };
        #[cfg(not(windows))]
        let slow_exit_cmd = {
            let mut cmd = tokio::process::Command::new("sh");
            cmd.args([
                "-c",
                "cat \"$1\"; sleep 5",
                "_",
                &sample_path.to_string_lossy(),
            ]);
            cmd
        };

        let started = std::time::Instant::now();
        let quota = quota_from_usage_result(
            run_usage_command(slow_exit_cmd, Duration::from_secs(10)).await,
        )
        .unwrap();
        assert!(quota.success);
        assert_eq!(quota.tiers.len(), 5);
        assert_eq!(quota.tiers[0].name, TIER_AGY_GEMINI_FIVE_HOUR);
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "expected early return before child exit, elapsed={:?}",
            started.elapsed()
        );
    }

    #[tokio::test]
    async fn run_usage_command_preserves_error_and_timeout_semantics() {
        #[cfg(windows)]
        let bad_cmd = {
            let mut cmd = tokio::process::Command::new("cmd");
            cmd.args(["/C", "echo not-json && exit /b 1"]);
            cmd
        };
        #[cfg(not(windows))]
        let bad_cmd = {
            let mut cmd = tokio::process::Command::new("sh");
            cmd.args(["-c", "printf 'not-json\\n'; exit 1"]);
            cmd
        };
        let quota =
            quota_from_usage_result(run_usage_command(bad_cmd, Duration::from_secs(5)).await)
                .unwrap();
        assert!(!quota.success);
        assert!(matches!(quota.credential_status, CredentialStatus::Valid));

        #[cfg(windows)]
        let timeout_cmd = {
            let mut cmd = tokio::process::Command::new("cmd");
            cmd.args(["/C", "ping -n 10 127.0.0.1 >nul"]);
            cmd
        };
        #[cfg(not(windows))]
        let timeout_cmd = {
            let mut cmd = tokio::process::Command::new("sh");
            cmd.args(["-c", "sleep 10"]);
            cmd
        };
        let err = run_usage_command(timeout_cmd, Duration::from_millis(150))
            .await
            .unwrap_err();
        assert!(matches!(err, CommandExecError::Timeout));
    }

    #[tokio::test]
    async fn run_usage_command_accepts_valid_success_line_even_if_child_exits_nonzero() {
        let dir = tempfile::tempdir().unwrap();
        let sample_path = dir.path().join("usage.json");
        let compact = SAMPLE.split_whitespace().collect::<Vec<_>>().join(" ");
        std::fs::write(&sample_path, format!("{compact}\n")).unwrap();

        #[cfg(windows)]
        let nonzero_cmd = {
            let mut cmd = tokio::process::Command::new("cmd");
            cmd.current_dir(dir.path())
                .args(["/C", "type usage.json & exit /b 1"]);
            cmd
        };
        #[cfg(not(windows))]
        let nonzero_cmd = {
            let mut cmd = tokio::process::Command::new("sh");
            cmd.args([
                "-c",
                "cat \"$1\"; exit 1",
                "_",
                &sample_path.to_string_lossy(),
            ]);
            cmd
        };

        let quota =
            quota_from_usage_result(run_usage_command(nonzero_cmd, Duration::from_secs(5)).await)
                .unwrap();
        assert!(quota.success);
        assert_eq!(quota.tiers.len(), 5);
        assert_eq!(quota.tiers[0].name, TIER_AGY_GEMINI_FIVE_HOUR);
    }

    async fn wait_for_file(path: &Path, timeout: Duration) {
        let deadline = tokio::time::Instant::now() + timeout;
        while !path.exists() {
            assert!(
                tokio::time::Instant::now() < deadline,
                "timed out waiting for marker file {}",
                path.display()
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    fn slow_clobber_command(
        dir: &Path,
        started: &Path,
        clobbered: &Path,
    ) -> tokio::process::Command {
        #[cfg(windows)]
        {
            let _ = (started, clobbered);
            let mut cmd = tokio::process::Command::new("cmd");
            cmd.current_dir(dir).args([
                "/C",
                "echo started>started & ping -n 6 127.0.0.1 >nul & echo clobbered>clobbered",
            ]);
            cmd
        }
        #[cfg(not(windows))]
        {
            let _ = dir;
            let mut cmd = tokio::process::Command::new("sh");
            cmd.args([
                "-c",
                "printf 'started\\n' > \"$1\"; sleep 5; printf 'clobbered\\n' > \"$2\"",
                "_",
                &started.to_string_lossy(),
                &clobbered.to_string_lossy(),
            ]);
            cmd
        }
    }

    #[tokio::test]
    async fn pause_for_keychain_write_kills_inflight_usage_before_returning() {
        let dir = tempfile::tempdir().unwrap();
        let started = dir.path().join("started");
        let clobbered = dir.path().join("clobbered");
        let gate = Arc::new(UsageQueryGate::new());
        let epoch = gate.cancel_epoch();

        let cmd = slow_clobber_command(dir.path(), &started, &clobbered);
        let gate_for_task = Arc::clone(&gate);
        let usage_task = tokio::spawn(async move {
            run_usage_command_with_gate(cmd, Duration::from_secs(10), &gate_for_task, epoch).await
        });

        wait_for_file(&started, Duration::from_secs(3)).await;

        let pause_started = std::time::Instant::now();
        let pause = gate.pause_for_keychain_write().await;
        assert!(
            pause_started.elapsed() < Duration::from_secs(2),
            "expected keychain pause to cancel in-flight usage promptly, elapsed={:?}",
            pause_started.elapsed()
        );
        assert!(
            !clobbered.exists(),
            "in-flight usage process must be killed before keychain write proceeds"
        );
        drop(pause);

        let err = usage_task.await.unwrap().unwrap_err();
        assert!(matches!(err, CommandExecError::Cancelled));
        let quota = quota_from_usage_result(Err(err)).unwrap();
        assert!(matches!(
            quota.credential_status,
            CredentialStatus::NotFound
        ));
        assert!(!quota.success);

        tokio::time::sleep(Duration::from_millis(150)).await;
        assert!(!clobbered.exists());
    }

    #[tokio::test]
    async fn pause_for_keychain_write_kills_early_return_grace_process_before_returning() {
        let dir = tempfile::tempdir().unwrap();
        let sample_path = dir.path().join("usage.json");
        let clobbered = dir.path().join("clobbered");
        let compact = SAMPLE.split_whitespace().collect::<Vec<_>>().join(" ");
        std::fs::write(&sample_path, format!("{compact}\n")).unwrap();

        #[cfg(windows)]
        let slow_grace_cmd = {
            let mut cmd = tokio::process::Command::new("cmd");
            cmd.current_dir(dir.path()).args([
                "/C",
                "type usage.json & ping -n 6 127.0.0.1 >nul & echo clobbered>clobbered",
            ]);
            cmd
        };
        #[cfg(not(windows))]
        let slow_grace_cmd = {
            let mut cmd = tokio::process::Command::new("sh");
            cmd.args([
                "-c",
                "cat \"$1\"; sleep 5; printf 'clobbered\\n' > \"$2\"",
                "_",
                &sample_path.to_string_lossy(),
                &clobbered.to_string_lossy(),
            ]);
            cmd
        };

        let gate = UsageQueryGate::new();
        let epoch = gate.cancel_epoch();
        let (_, profile) = isolated_usage_command(
            Path::new("agy.exe"),
            dir.path(),
            dir.path(),
            &serde_json::json!({}),
        )
        .unwrap();
        let path = profile.path().to_owned();
        let result = run_usage_in_profile(
            || Ok((slow_grace_cmd, Some(profile))),
            Duration::from_secs(10),
            &gate,
            epoch,
        )
        .await
        .unwrap();
        assert!(matches!(result, UsageCommandResult::EarlyTiers(_)));

        let pause_started = std::time::Instant::now();
        let pause = gate.pause_for_keychain_write().await;
        assert!(!path.exists(), "pause must wait for profile deletion");
        assert!(
            pause_started.elapsed() < Duration::from_secs(2),
            "expected keychain pause to terminate EARLY_RETURN_GRACE child promptly, elapsed={:?}",
            pause_started.elapsed()
        );
        assert!(
            !clobbered.exists(),
            "background grace-period child must be killed before keychain write proceeds"
        );
        drop(pause);

        tokio::time::sleep(Duration::from_millis(150)).await;
        assert!(!clobbered.exists());
    }

    #[tokio::test]
    async fn usage_query_does_not_spawn_while_pause_held_or_epoch_stale() {
        let dir = tempfile::tempdir().unwrap();
        let spawned = dir.path().join("spawned");
        let sample_path = dir.path().join("usage.json");
        let compact = SAMPLE.split_whitespace().collect::<Vec<_>>().join(" ");
        std::fs::write(&sample_path, format!("{compact}\n")).unwrap();

        let make_cmd = || {
            #[cfg(windows)]
            {
                let mut cmd = tokio::process::Command::new("cmd");
                cmd.current_dir(dir.path())
                    .args(["/C", "echo spawned>spawned & type usage.json"]);
                cmd
            }
            #[cfg(not(windows))]
            {
                let mut cmd = tokio::process::Command::new("sh");
                cmd.args([
                    "-c",
                    "printf 'spawned\\n' > \"$1\"; cat \"$2\"",
                    "_",
                    &spawned.to_string_lossy(),
                    &sample_path.to_string_lossy(),
                ]);
                cmd
            }
        };

        let gate = UsageQueryGate::new();
        let before_epoch = gate.cancel_epoch();
        let pause = gate.pause_for_keychain_write().await;
        let during_epoch = gate.cancel_epoch();

        // 1. 守卫持有期间，无论拿的是旧代次还是变更中采样到的代次，都直接中止且不拉起子进程
        let err_before =
            run_usage_command_with_gate(make_cmd(), Duration::from_secs(5), &gate, before_epoch)
                .await
                .unwrap_err();
        assert!(matches!(err_before, CommandExecError::Cancelled));
        let err_during =
            run_usage_command_with_gate(make_cmd(), Duration::from_secs(5), &gate, during_epoch)
                .await
                .unwrap_err();
        assert!(matches!(err_during, CommandExecError::Cancelled));
        assert!(!spawned.exists());

        drop(pause);

        // 2. 守卫释放后，变更前或变更中采样的旧代次仍不得拉起子进程
        let err_stale_before =
            run_usage_command_with_gate(make_cmd(), Duration::from_secs(5), &gate, before_epoch)
                .await
                .unwrap_err();
        assert!(matches!(err_stale_before, CommandExecError::Cancelled));
        let err_stale_during =
            run_usage_command_with_gate(make_cmd(), Duration::from_secs(5), &gate, during_epoch)
                .await
                .unwrap_err();
        assert!(matches!(err_stale_during, CommandExecError::Cancelled));
        assert!(!spawned.exists());

        // 3. 变更完成后重新采样代次即可正常执行
        let fresh_epoch = gate.cancel_epoch();
        let quota = quota_from_usage_result(
            run_usage_command_with_gate(make_cmd(), Duration::from_secs(5), &gate, fresh_epoch)
                .await,
        )
        .unwrap();
        assert!(quota.success);
        assert!(spawned.exists());
    }

    #[tokio::test]
    async fn unified_cli_guard_handles_legacy_flag_error_and_probe_failures() {
        let probed = std::sync::atomic::AtomicBool::new(false);
        let legacy = ensure_unified_session_cli_support(Ok(false), || {
            probed.store(true, std::sync::atomic::Ordering::SeqCst);
            async { Ok(false) }
        })
        .await
        .unwrap();
        assert!(legacy.is_none());
        assert!(
            !probed.load(std::sync::atomic::Ordering::SeqCst),
            "legacy session must not probe agy login --help"
        );

        let flag_err = ensure_unified_session_cli_support(
            Err(AppError::Config("PRIVATE-FLAG-PATH".into())),
            || {
                probed.store(true, std::sync::atomic::Ordering::SeqCst);
                async { Ok(true) }
            },
        )
        .await
        .unwrap()
        .expect("flag check error should block quota query");
        assert!(!flag_err.success);
        assert!(matches!(
            flag_err.credential_status,
            CredentialStatus::Valid
        ));
        assert!(!flag_err
            .error
            .as_deref()
            .unwrap()
            .contains("PRIVATE-FLAG-PATH"));
        assert!(!probed.load(std::sync::atomic::Ordering::SeqCst));

        let outdated = ensure_unified_session_cli_support(Ok(true), || async { Ok(false) })
            .await
            .unwrap()
            .expect("outdated agy must be rejected under unified session");
        assert!(!outdated.success);
        assert!(matches!(
            outdated.credential_status,
            CredentialStatus::Valid
        ));
        assert_eq!(
            outdated.error.as_deref(),
            Some(OUTDATED_CLI_UNIFIED_QUOTA_ERROR)
        );

        let io_err = ensure_unified_session_cli_support(Ok(true), || async {
            Err(HelpProbeError::Io(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "permission denied",
            )))
        })
        .await
        .unwrap()
        .expect("probe IO error should map to spawn error");
        assert!(!io_err.success);
        assert!(matches!(io_err.credential_status, CredentialStatus::Valid));
        assert_eq!(
            io_err.error.as_deref(),
            Some("Failed to run agy to query quota. Check your agy installation and try again.")
        );

        let timeout =
            ensure_unified_session_cli_support(Ok(true), || async { Err(HelpProbeError::Timeout) })
                .await
                .unwrap_err();
        assert_eq!(timeout, "Antigravity quota query timed out");

        let supported = ensure_unified_session_cli_support(Ok(true), || async { Ok(true) })
            .await
            .unwrap();
        assert!(supported.is_none());
    }

    #[test]
    #[serial_test::serial]
    fn active_unified_session_flag_detects_default_home_and_override_dir() {
        struct SettingsRestore(crate::settings::AppSettings);
        impl Drop for SettingsRestore {
            fn drop(&mut self) {
                let _ = crate::settings::update_settings(self.0.clone());
            }
        }

        let _home = crate::test_support::TestHome::new();
        let prev = crate::settings::get_settings();
        let _restore = SettingsRestore(prev.clone());
        assert!(!active_unified_session_flag().unwrap());

        let home_flag = crate::config::get_home_dir()
            .join(".gemini")
            .join(keychain::UNIFIED_SESSION_FLAG_FILENAME);
        std::fs::create_dir_all(home_flag.parent().unwrap()).unwrap();
        std::fs::write(&home_flag, b"").unwrap();
        assert!(active_unified_session_flag().unwrap());

        std::fs::remove_file(&home_flag).unwrap();
        assert!(!active_unified_session_flag().unwrap());

        let override_dir = crate::config::get_home_dir().join("custom-agy-root");
        std::fs::create_dir_all(&override_dir).unwrap();
        let mut next = prev;
        next.agy_config_dir = Some(
            override_dir
                .join("antigravity-cli")
                .to_string_lossy()
                .into_owned(),
        );
        crate::settings::update_settings(next).unwrap();
        assert!(!active_unified_session_flag().unwrap());

        let override_flag = override_dir.join(keychain::UNIFIED_SESSION_FLAG_FILENAME);
        std::fs::write(&override_flag, b"").unwrap();
        assert!(active_unified_session_flag().unwrap());
    }

    fn write_mock_agy(
        dir: &Path,
        name: &str,
        supports_unified_login: bool,
        usage_marker: &Path,
        probe_marker: &Path,
        sample_file: &Path,
    ) -> std::path::PathBuf {
        #[cfg(windows)]
        {
            let path = dir.join(format!("{name}.cmd"));
            let login_help = if supports_unified_login {
                "echo   --no-browser  Print URL"
            } else {
                "echo Usage of agy.exe: legacy help without login subcommand"
            };
            let body = format!(
                "@echo off\r\n\
                 if \"%~1\"==\"login\" (\r\n\
                   echo probe>>\"{}\"\r\n\
                   {login_help}\r\n\
                   exit /b 0\r\n\
                 )\r\n\
                 echo usage>>\"{}\"\r\n\
                 type \"{}\"\r\n\
                 exit /b 0\r\n",
                probe_marker.display(),
                usage_marker.display(),
                sample_file.display(),
            );
            std::fs::write(&path, body).unwrap();
            path
        }
        #[cfg(not(windows))]
        {
            use std::os::unix::fs::PermissionsExt;

            let path = dir.join(name);
            let login_help = if supports_unified_login {
                "printf '  --no-browser  Print URL\\n'"
            } else {
                "printf 'Usage of agy: legacy help without login subcommand\\n'"
            };
            let body = format!(
                "#!/bin/sh\n\
                 if [ \"$1\" = \"login\" ]; then\n\
                   printf 'probe\\n' >> '{}'\n\
                   {login_help}\n\
                   exit 0\n\
                 fi\n\
                 printf 'usage\\n' >> '{}'\n\
                 /bin/cat '{}'\n",
                probe_marker.display(),
                usage_marker.display(),
                sample_file.display(),
            );
            std::fs::write(&path, body).unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
            path
        }
    }

    #[tokio::test]
    async fn unified_session_blocks_outdated_agy_and_recovers_after_cli_upgrade() {
        let dir = tempfile::tempdir().unwrap();
        let sample_file = dir.path().join("usage.json");
        let compact = SAMPLE.split_whitespace().collect::<Vec<_>>().join(" ");
        std::fs::write(&sample_file, format!("{compact}\n")).unwrap();

        let usage_marker = dir.path().join("usage-called.txt");
        let probe_marker = dir.path().join("probe-called.txt");

        // 1. 旧版 agy（不支持 `agy login --no-browser`）在 Unified Google Session 下不得调用 `/usage`
        let bin = write_mock_agy(
            dir.path(),
            "agy-upgrade-test",
            false,
            &usage_marker,
            &probe_marker,
            &sample_file,
        );
        let gate = UsageQueryGate::new();
        let epoch = gate.cancel_epoch();
        let blocked = query_usage_quota_checked(
            &bin,
            dir.path(),
            Duration::from_secs(5),
            Ok(true),
            &gate,
            epoch,
        )
        .await
        .unwrap();
        assert!(!blocked.success);
        assert!(matches!(blocked.credential_status, CredentialStatus::Valid));
        assert_eq!(
            blocked.error.as_deref(),
            Some(OUTDATED_CLI_UNIFIED_QUOTA_ERROR)
        );
        assert!(
            !usage_marker.exists(),
            "outdated agy must never run /usage against a stale legacy slot"
        );
        assert!(probe_marker.exists());

        // 2. 非 Unified（传统槽位）下旧版 agy 照常跳过 `login --help` 探测并查询 `/usage`
        let legacy_usage = dir.path().join("legacy-usage.txt");
        let legacy_probe = dir.path().join("legacy-probe.txt");
        let legacy_bin = write_mock_agy(
            dir.path(),
            "agy-legacy-ok",
            false,
            &legacy_usage,
            &legacy_probe,
            &sample_file,
        );
        let ok_legacy = query_usage_quota_checked(
            &legacy_bin,
            dir.path(),
            Duration::from_secs(5),
            Ok(false),
            &gate,
            epoch,
        )
        .await
        .unwrap();
        assert!(ok_legacy.success);
        assert_eq!(ok_legacy.tiers.len(), 5);
        assert!(legacy_usage.exists());
        assert!(
            !legacy_probe.exists(),
            "legacy session should not incur a login --help probe"
        );

        // 3. 原地升级 agy（文件内容与长度变化触发缓存失效）后，无需重启即可恢复 Unified 额度查询
        let upgraded = write_mock_agy(
            dir.path(),
            "agy-upgrade-test",
            true,
            &usage_marker,
            &probe_marker,
            &sample_file,
        );
        assert_eq!(upgraded, bin);
        let recovered = query_usage_quota_checked(
            &bin,
            dir.path(),
            Duration::from_secs(5),
            Ok(true),
            &gate,
            epoch,
        )
        .await
        .unwrap();
        assert!(recovered.success);
        assert_eq!(recovered.tiers.len(), 5);
        assert!(usage_marker.exists());
    }
}
