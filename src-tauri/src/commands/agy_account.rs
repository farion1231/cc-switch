//! Antigravity 官方账号的状态与专用命令（加号、切号走授权中心的通用 `auth_*` 命令）。

use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock};
use std::time::{Duration, Instant};

use serde::Serialize;
use tauri::Emitter;
use tokio::sync::Mutex;

use crate::commands::auth::map_agy_account;
use crate::error::AppError;
use crate::services::agy_account::{AgyAccountManager, LoginSnapshot};
use crate::services::subscription::SubscriptionQuota;

const TOOL: &str = "agy";

/// `login_surface` 的取值：ACP 应用内登录 / 终端里跑 agy / Antigravity 桌面端登录。
pub(crate) const LOGIN_SURFACE_ACP: &str = "acp";
pub(crate) const LOGIN_SURFACE_TERMINAL: &str = "terminal";
pub(crate) const LOGIN_SURFACE_DESKTOP: &str = "desktop";

/// 「添加账号」的登录入口：找到 agy 就在终端里跑（现有方式）；没找到但装了 Antigravity
/// 桌面端就交给桌面端登录（桌面端 Sign in 与 CLI 共用同一把系统钥匙串，CC Switch 只观察
/// 收录，不用 agy 的 OAuth 客户端）。都没有时返回 `Missing`。
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum LoginSurface {
    /// agy 可执行文件的路径
    Terminal(PathBuf),
    /// 已安装 Antigravity 桌面端；`Some` 是能直接启动的入口（exe / `.app` / 二进制），
    /// `None` 表示只检测到安装痕迹（如用户数据目录），启动交给用户手动。
    Desktop(Option<PathBuf>),
    /// 既没有 agy 也没有桌面端
    Missing,
    Unavailable(String),
}

/// 探测「添加账号」的登录入口（文件系统探测，放阻塞线程里跑）。
/// 若登录 shell 缓存此前记录的是未命中（`None`），绕过 miss TTL 现场重探一次；
/// 已缓存的真实可执行文件仍直接复用，不额外起 shell。
pub(crate) async fn resolve_login_surface() -> LoginSurface {
    tokio::task::spawn_blocking(|| {
        resolve_login_surface_with(
            || {
                crate::agy_config::agy_bin_for_cc_switch_with(
                    crate::agy_config::real_agy_bin_reprobe_miss,
                )
            },
            || crate::agy_config::desktop_status().installed,
            crate::agy_config::desktop_launch_target,
        )
    })
    .await
    .unwrap_or(LoginSurface::Missing)
}

fn resolve_login_surface_with<F, D, L>(
    find_bin: F,
    desktop_installed: D,
    desktop_target: L,
) -> LoginSurface
where
    F: FnOnce() -> Result<Option<PathBuf>, String>,
    D: FnOnce() -> bool,
    L: FnOnce() -> Option<PathBuf>,
{
    let cli_error = match find_bin() {
        Ok(Some(bin)) => return LoginSurface::Terminal(bin),
        Ok(None) => None,
        Err(error) => Some(error),
    };
    if !desktop_installed() {
        return cli_error
            .map(LoginSurface::Unavailable)
            .unwrap_or(LoginSurface::Missing);
    }
    LoginSurface::Desktop(desktop_target())
}

/// 界面上的额度查询在这么短的时间里重复时，直接复用缓存或本地快照，免得频繁冷启动 agy。
/// 与 WorkBuddy、CodeBuddy、托盘及前端 5 分钟自动刷新周期保持一致；点 ↻ 强刷（`force = true`）会跳过它。
pub(crate) const QUOTA_REUSE_INTERACTIVE: Duration = Duration::from_secs(5 * 60);
/// 失败或未检测到 agy 的结果仅做短时复用，避免并发或托盘悬停反复拉起 agy，又不至于把失败卡太久。
const QUOTA_FAILURE_REUSE: Duration = Duration::from_secs(20);
// Allow for IPC and polling timer jitter at the reuse boundary.
const INTERACTIVE_REUSE_SKEW_MARGIN: Duration = Duration::from_secs(2);

pub(crate) fn effective_interactive_reuse(max_age_secs: Option<u64>) -> Duration {
    Duration::from_secs(max_age_secs.unwrap_or(QUOTA_REUSE_INTERACTIVE.as_secs()))
        .min(QUOTA_REUSE_INTERACTIVE)
        .saturating_sub(INTERACTIVE_REUSE_SKEW_MARGIN)
}

pub struct AgyAccountState(pub Arc<AgyAccountManager>);

/// 上一次 `/usage` 的结果：查的时候 agy 登着哪个号、什么时候查的。查询期间持锁，
/// 同时来的请求排队等这一次的结果，不另起 agy。
struct LiveQuery {
    login: LoginSnapshot,
    at: Instant,
    result: Result<SubscriptionQuota, String>,
}

static LAST_LIVE_QUERY: LazyLock<Mutex<Option<LiveQuery>>> = LazyLock::new(|| Mutex::new(None));

/// WSL 当前登录账号的最近一次 `/usage` 缓存：以 `(distro, linux_root)` 为键，
/// 防止卡片挂载、窗口聚焦与托盘刷新并发拉起多个慢速 `wsl.exe --exec ... agy /usage`。
#[cfg(any(target_os = "windows", test))]
struct WslLiveQuery {
    target: (String, String),
    at: Instant,
    result: Result<SubscriptionQuota, String>,
}

#[cfg(target_os = "windows")]
static LAST_WSL_LIVE_QUERY: LazyLock<Mutex<Option<WslLiveQuery>>> =
    LazyLock::new(|| Mutex::new(None));

/// 授权中心 / 绑号卡的 Antigravity 账号额度：Enterprise Gateway 在用时附带 `gatewayInUse: true`，
/// 供界面区分「未检测到 agy」与「网关在用且无快照」，避免对网关在用状态给出无效重试提示。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AgyAccountQuota {
    #[serde(flatten)]
    pub quota: SubscriptionQuota,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub gateway_in_use: bool,
}

/// 授权中心逐个账号、以及绑了账号的官方卡显示的剩余额度。agy 正登着这个号时问 agy 的
/// `/usage`；别的号返回切走前最后一次查到的（没查到过时为「没有凭据」，界面不显示）。
#[tauri::command(rename_all = "camelCase")]
pub async fn agy_account_quota(
    app: tauri::AppHandle,
    app_state: tauri::State<'_, crate::store::AppState>,
    account_id: String,
    force: Option<bool>,
    max_age_secs: Option<u64>,
    state: tauri::State<'_, AgyAccountState>,
) -> Result<AgyAccountQuota, String> {
    let result = agy_quota_with_gateway(
        &state.0,
        Some(&account_id),
        effective_interactive_reuse(max_age_secs),
        force.unwrap_or(false),
    )
    .await?;
    remember_account_quota(&app, &app_state, account_id, &result.quota);
    Ok(result)
}

/// 只读本地保存的上次额度快照，不读钥匙串、不启动 `agy`。
/// 授权中心展示非当前登录账号的历史额度时用。
#[tauri::command(rename_all = "camelCase")]
pub async fn agy_account_last_quota(
    account_id: String,
    state: tauri::State<'_, AgyAccountState>,
) -> Result<Option<SubscriptionQuota>, String> {
    Ok(state.0.last_quota(&account_id).await)
}

/// 收录 Antigravity 当前登录的账号（已收录的号就更新副本）。状态读取不自动收录没见过
/// 的号，在 agy 或桌面端登录后由用户在授权中心显式收录。
#[tauri::command]
pub async fn agy_account_import_current(
    app: tauri::AppHandle,
    app_state: tauri::State<'_, crate::store::AppState>,
    state: tauri::State<'_, AgyAccountState>,
) -> Result<crate::commands::auth::ManagedAuthAccount, String> {
    let account = state.0.import_current().await.map_err(|e| e.to_string())?;
    super::official_cards_sync::sync_official_cards_and_emit(
        &app,
        &app_state,
        &crate::app_config::AppType::Agy,
        None,
        true,
    )
    .await;
    Ok(map_agy_account(account.clone(), Some(&account.id)))
}

/// 「添加账号」等待中「重新打开终端」：只再开一个终端，不重置这次登录。新终端换一个退出码文件，
/// 旧终端之后退出不会把这次登录判成失败。
#[tauri::command]
pub async fn agy_account_open_login_terminal(
    state: tauri::State<'_, AgyAccountState>,
) -> Result<(), String> {
    let exit_file = state.0.renew_login_exit_file().await;
    open_agy_login_terminal(exit_file).await
}

/// 「添加账号」等待中「打开 Antigravity」：启动桌面端，不重置这次登录。
#[tauri::command]
pub async fn agy_account_open_desktop() -> Result<(), String> {
    open_agy_desktop().await
}

/// ACP 登录（`agy acp --login`）：把用户粘贴的授权码或回调地址写进正在等待的子进程。
#[tauri::command(rename_all = "camelCase")]
pub async fn agy_account_submit_paste(
    flow_id: String,
    value: String,
    state: tauri::State<'_, AgyAccountState>,
) -> Result<(), String> {
    state
        .0
        .submit_paste(&flow_id, &value)
        .await
        .map_err(|error| error.to_string())
}

/// 按账号查到的额度写进托盘的缓存（托盘逐个账号显示），并同步给前端共享缓存。
/// 不能切号的平台查的是 agy 自己的 `/usage`，不是这个账号的，不写。
pub(crate) fn remember_account_quota(
    app: &tauri::AppHandle,
    app_state: &crate::store::AppState,
    account_id: String,
    quota: &SubscriptionQuota,
) {
    if !crate::services::agy_account::keychain::supported() {
        return;
    }
    app_state
        .usage_cache
        .put_agy_account(account_id.clone(), quota.clone());
    crate::tray::schedule_tray_refresh(app);
    if quota.success {
        let payload = serde_json::json!({
            "kind": "agy_account",
            "accountId": account_id,
            "data": quota,
        });
        if let Err(e) = app.emit("usage-cache-updated", payload) {
            log::error!("emit usage-cache-updated (agy_account) 失败: {e}");
        }
    }
}

/// 要不要只给快照、不起 agy：指定的号不是 agy 当前登录的，或者网关在用（钥匙串里的登录
/// 没在用）。只有 agy 正在用的那个登录才实时查。
fn snapshot_only(gateway_in_use: bool, requested: Option<&str>, current: Option<&str>) -> bool {
    gateway_in_use || requested.is_some_and(|requested| current != Some(requested))
}

/// Antigravity 官方登录的额度，只问 agy 自己的 `/usage`（不用 agy 的身份发请求）。
/// 不指定账号就是 agy 现在登着的号；指定的号不是 agy 当前登录、或者网关在用时，返回它最后
/// 一次查到的。`force` 为 `false` 且 `reuse` 内查过同一个号就不再起 agy；`force` 为 `true` 时
/// 跳过短时缓存但仍持锁排队。查成功的结果按账号记下。
pub(crate) async fn agy_quota(
    manager: &AgyAccountManager,
    account_id: Option<&str>,
    reuse: Duration,
    force: bool,
) -> Result<SubscriptionQuota, String> {
    agy_quota_with_gateway(manager, account_id, reuse, force)
        .await
        .map(|result| result.quota)
}

async fn snapshot_quota(
    manager: &AgyAccountManager,
    account_id: Option<&str>,
    current: Option<&str>,
    gateway_in_use: bool,
) -> AgyAccountQuota {
    let last = match account_id.or(current) {
        Some(id) => manager.last_quota(id).await,
        None => None,
    };
    AgyAccountQuota {
        quota: last.unwrap_or_else(|| SubscriptionQuota::not_found(TOOL)),
        gateway_in_use,
    }
}

#[cfg(any(target_os = "windows", test))]
async fn agy_wsl_quota_with_cache<G, GFut, F, Fut>(
    cache: &Mutex<Option<WslLiveQuery>>,
    target: (String, String),
    reuse: Duration,
    force: bool,
    is_gateway_in_use: G,
    fetch: F,
) -> Result<AgyAccountQuota, String>
where
    G: Fn() -> GFut,
    GFut: Future<Output = bool>,
    F: FnOnce() -> Fut,
    Fut: Future<Output = Result<SubscriptionQuota, String>>,
{
    let mut last = match cache.try_lock() {
        Ok(guard) => guard,
        Err(_) => {
            if is_gateway_in_use().await {
                return Ok(AgyAccountQuota {
                    quota: SubscriptionQuota::not_found(TOOL),
                    gateway_in_use: true,
                });
            }
            cache.lock().await
        }
    };
    if is_gateway_in_use().await {
        return Ok(AgyAccountQuota {
            quota: SubscriptionQuota::not_found(TOOL),
            gateway_in_use: true,
        });
    }
    if !force {
        if let Some(query) = last.as_ref() {
            let succeeded = query.result.as_ref().is_ok_and(|quota| quota.success);
            let effective_reuse = if succeeded {
                reuse
            } else {
                reuse.min(QUOTA_FAILURE_REUSE)
            };
            if query.target == target && query.at.elapsed() < effective_reuse {
                return Ok(AgyAccountQuota {
                    quota: query.result.clone()?,
                    gateway_in_use: false,
                });
            }
        }
    }
    let result = fetch().await;
    if is_gateway_in_use().await {
        return Ok(AgyAccountQuota {
            quota: SubscriptionQuota::not_found(TOOL),
            gateway_in_use: true,
        });
    }
    *last = Some(WslLiveQuery {
        target,
        at: Instant::now(),
        result: result.clone(),
    });
    Ok(AgyAccountQuota {
        quota: result?,
        gateway_in_use: false,
    })
}

async fn agy_quota_with_gateway(
    manager: &AgyAccountManager,
    account_id: Option<&str>,
    reuse: Duration,
    force: bool,
) -> Result<AgyAccountQuota, String> {
    #[cfg(target_os = "windows")]
    if account_id.is_none() {
        if let Some(target) = crate::commands::agy_wsl::agy_wsl_target() {
            return agy_wsl_quota_with_cache(
                &LAST_WSL_LIVE_QUERY,
                target,
                reuse,
                force,
                crate::services::subscription_agy::gateway_in_use,
                crate::services::subscription_agy::get_agy_subscription_quota,
            )
            .await;
        }
    }
    // 不能切号的平台查的是 agy 自己的 `/usage`，不分账号；也走同一份缓存（登录快照为 Unreadable）。
    let account_id = account_id.filter(|_| crate::services::agy_account::keychain::supported());
    agy_quota_with_cache(
        &LAST_LIVE_QUERY,
        manager,
        account_id,
        reuse,
        force,
        crate::services::subscription_agy::local_gateway_in_use,
        crate::services::subscription_agy::get_agy_local_subscription_quota_with_login,
    )
    .await
}

async fn agy_quota_with_cache<G, GFut, F, Fut>(
    cache: &Mutex<Option<LiveQuery>>,
    manager: &AgyAccountManager,
    account_id: Option<&str>,
    reuse: Duration,
    force: bool,
    is_gateway_in_use: G,
    fetch: F,
) -> Result<AgyAccountQuota, String>
where
    G: Fn() -> GFut,
    GFut: Future<Output = bool>,
    F: FnOnce(bool) -> Fut,
    Fut: Future<Output = Result<SubscriptionQuota, String>>,
{
    match query_live_with_cache_and_stored(
        cache,
        account_id,
        reuse,
        force,
        is_gateway_in_use,
        || manager.current_login_snapshot(),
        |id: String| async move { manager.last_quota(&id).await },
        fetch,
    )
    .await?
    {
        LiveQueryResult::Snapshot {
            current,
            gateway_in_use,
        } => Ok(snapshot_quota(manager, account_id, current.as_deref(), gateway_in_use).await),
        LiveQueryResult::Live {
            quota,
            account_id: live_account_id,
            should_record,
        } => {
            let quota = *quota;
            if should_record {
                if let Some(id) = live_account_id.as_deref() {
                    manager.record_quota(id, &quota).await;
                }
            }
            Ok(AgyAccountQuota {
                quota,
                gateway_in_use: false,
            })
        }
    }
}

#[derive(Debug)]
enum LiveQueryResult {
    Live {
        quota: Box<SubscriptionQuota>,
        account_id: Option<String>,
        should_record: bool,
    },
    Snapshot {
        current: Option<String>,
        gateway_in_use: bool,
    },
}

/// 磁盘上的成功快照还在复用窗口内时，返回它已经过去的时长。
fn fresh_stored_age(quota: &SubscriptionQuota, reuse: Duration) -> Option<Duration> {
    if !quota.success {
        return None;
    }
    let queried_at = quota.queried_at?;
    let now = chrono::Utc::now().timestamp_millis();
    let age_ms = u64::try_from(now.checked_sub(queried_at)?).ok()?;
    let age = Duration::from_millis(age_ms);
    (age < reuse).then_some(age)
}

#[cfg(test)]
async fn query_live_with_cache<G, GFut, L, LFut, F, Fut>(
    cache: &Mutex<Option<LiveQuery>>,
    requested: Option<&str>,
    reuse: Duration,
    force: bool,
    is_gateway_in_use: G,
    read_login: L,
    fetch: F,
) -> Result<LiveQueryResult, String>
where
    G: Fn() -> GFut,
    GFut: Future<Output = bool>,
    L: Fn() -> LFut,
    LFut: Future<Output = LoginSnapshot>,
    F: FnOnce() -> Fut,
    Fut: Future<Output = Result<SubscriptionQuota, String>>,
{
    query_live_with_cache_and_stored(
        cache,
        requested,
        reuse,
        force,
        is_gateway_in_use,
        read_login,
        |_| async { None },
        |_| fetch(),
    )
    .await
}

/// `load_stored` 只在内存里没有当前登录的记录时调用，读这个号落盘的上次额度；
/// 还在复用窗口内就直接用（重启后不必冷启动 agy）。`fetch` 的参数表示已经认出当前账号，
/// 不必再读一次钥匙串做登录预检。
#[allow(clippy::too_many_arguments)]
async fn query_live_with_cache_and_stored<G, GFut, L, LFut, S, SFut, F, Fut>(
    cache: &Mutex<Option<LiveQuery>>,
    requested: Option<&str>,
    reuse: Duration,
    force: bool,
    is_gateway_in_use: G,
    read_login: L,
    load_stored: S,
    fetch: F,
) -> Result<LiveQueryResult, String>
where
    G: Fn() -> GFut,
    GFut: Future<Output = bool>,
    L: Fn() -> LFut,
    LFut: Future<Output = LoginSnapshot>,
    S: FnOnce(String) -> SFut,
    SFut: Future<Output = Option<SubscriptionQuota>>,
    F: FnOnce(bool) -> Fut,
    Fut: Future<Output = Result<SubscriptionQuota, String>>,
{
    // 无竞争时直接拿锁只读一次钥匙串；有 `agy /usage` 正在跑时先在锁外做快路径判断，
    // 让非当前号或网关模式立即回落快照，不阻塞在 7–30 秒的子进程上。
    let mut last = match cache.try_lock() {
        Ok(guard) => guard,
        Err(_) => {
            let gateway = is_gateway_in_use().await;
            let current = read_login().await;
            if snapshot_only(gateway, requested, current.account_id.as_deref()) {
                return Ok(LiveQueryResult::Snapshot {
                    current: current.account_id,
                    gateway_in_use: gateway,
                });
            }
            cache.lock().await
        }
    };
    // 拿锁后重读网关与当前登录：排队期间可能已切号或启用网关，不能拿过期的锁外状态起 `agy`。
    let gateway = is_gateway_in_use().await;
    let before = read_login().await;
    if snapshot_only(gateway, requested, before.account_id.as_deref()) {
        return Ok(LiveQueryResult::Snapshot {
            current: before.account_id,
            gateway_in_use: gateway,
        });
    }
    if !force {
        if let Some(query) = last
            .as_ref()
            .filter(|query| query.login.same_login(&before))
        {
            let succeeded = query.result.as_ref().is_ok_and(|quota| quota.success);
            let effective_reuse = if succeeded {
                reuse
            } else {
                reuse.min(QUOTA_FAILURE_REUSE)
            };
            // 成功结果在同凭据下可跨切号复用；失败结果只在未发生切号时短时复用，避免切回后卡在旧错误。
            let matches_login = succeeded || query.login == before;
            if matches_login && query.at.elapsed() < effective_reuse {
                return Ok(LiveQueryResult::Live {
                    quota: Box::new(query.result.clone()?),
                    account_id: before.account_id,
                    should_record: false,
                });
            }
        } else if let Some(id) = before.account_id.clone() {
            // 内存里没有这份登录的记录（如刚重启）：这个号落盘的成功快照还新鲜就直接用并回填缓存。
            // 已有记录（含过期的失败）时直接重查，不读回旧快照。
            if let Some(stored) = load_stored(id).await {
                if let Some(at) =
                    fresh_stored_age(&stored, reuse).and_then(|age| Instant::now().checked_sub(age))
                {
                    *last = Some(LiveQuery {
                        login: before.clone(),
                        at,
                        result: Ok(stored.clone()),
                    });
                    return Ok(LiveQueryResult::Live {
                        quota: Box::new(stored),
                        account_id: before.account_id,
                        should_record: false,
                    });
                }
            }
        }
    }
    // 超时也走失败缓存，避免排队中的请求立即再次拉起 agy。
    let started_at = Instant::now();
    let result = fetch(before.account_id.is_some()).await;
    // 查询要七八秒：期间切过号（含切走又切回的 ABA）或启用了网关，这份结果就不知道是谁的，
    // 不写缓存、不记到任何账号上。
    let after_gateway = is_gateway_in_use().await;
    let after = read_login().await;
    let still_current = !after_gateway && after == before;
    if still_current {
        let should_record = result.as_ref().is_ok_and(|quota| quota.success);
        // 成功结果从开始查询时计时，复用窗口与前端自动刷新间隔对齐，不会因查询耗时整拍错过。
        let at = if should_record {
            started_at
        } else {
            Instant::now()
        };
        *last = Some(LiveQuery {
            login: before.clone(),
            at,
            result: result.clone(),
        });
        return Ok(LiveQueryResult::Live {
            quota: Box::new(result?),
            account_id: before.account_id,
            should_record,
        });
    }
    let _ = result?;
    Ok(LiveQueryResult::Snapshot {
        current: after.account_id,
        gateway_in_use: after_gateway,
    })
}

/// Unix 终端里跑的登录命令：完整路径直呼刚探测到的 `agy`，没探测到时退回裸 `agy` 交给
/// 用户 shell 的 PATH 解析（探测失败时 shell 里大概率也没有，命令不存在诊断会留在窗口里）。
/// `env -u` 去掉可能残留的 Key，免得 agy 改走 Key 模式。
/// `proxy_vars` 是要带进终端的全局代理环境变量（见 [`login_proxy_vars`]）。
#[cfg_attr(windows, allow(dead_code))]
fn format_unix_login_command(bin: Option<&Path>, proxy_vars: &[(&str, String)]) -> String {
    let invocation = match bin {
        Some(path) => {
            let escaped = path.to_string_lossy().replace('\'', "'\\''");
            format!("'{escaped}'")
        }
        None => TOOL.to_string(),
    };
    let mut parts = vec!["env -u GEMINI_API_KEY -u GOOGLE_GEMINI_BASE_URL".to_string()];
    for (key, value) in proxy_vars {
        let escaped = value.replace('\'', "'\\''");
        parts.push(format!("{key}='{escaped}'"));
    }
    parts.push(invocation);
    parts.join(" ")
}

/// Go 版 agy 不读系统代理：CC Switch 设了全局代理时，登录终端里也带上（含 SOCKS5）。
/// 用户环境里已经设了的变量不覆盖。
fn login_proxy_vars() -> Vec<(&'static str, String)> {
    crate::proxy::http_client::get_current_proxy_url()
        .map(|url| {
            crate::services::claude_account::login::global_proxy_env(&url, true, |key| {
                std::env::var_os(key).is_some()
            })
        })
        .unwrap_or_default()
}

/// 打开用户首选终端运行 `agy`，让用户在 agy 自己的界面里登录要添加的账号。
/// 「重新打开终端」也走这里：现场重新定位 agy（等待期间用户可能刚装好）。
pub(crate) async fn open_agy_login_terminal(exit_file: Option<PathBuf>) -> Result<(), String> {
    let bin = tokio::task::spawn_blocking(|| {
        crate::agy_config::agy_bin_for_cc_switch_with(crate::agy_config::real_agy_bin_fresh)
    })
    .await
    .map_err(|e| format!("launch task join error: {e}"))??;
    let bin = bin.ok_or_else(|| {
        "Antigravity CLI is unavailable or disabled; check Apps settings".to_string()
    })?;
    open_terminal_with_bin(Some(bin), exit_file).await
}

/// 用已知路径打开终端运行 `agy`（`start_login` 已先收好原登录并暂时清掉钥匙串，新开的
/// `agy` 会直接进登录界面）。Windows 直接把 `agy.exe` 完整路径交给终端，不写临时 .bat：
/// .bat 里的命令要交给 cmd 按 PATH 解析，残留的启动器脚本（如被卸载 CLI 留下的
/// `agy.cmd`）会把客户端文件重新下载回来；没定位到 `agy.exe` 时直接报错，不开必死终端。
/// cmd 分支给路径多包一层双引号，用户名带 `&`、`(`、`)` 等字符（agy 安装目录随之带上）
/// 也能跑；同时经本地命名管道把 `agy.exe` 退出码或用户直接关窗写回 `exit_file`。
/// macOS/Linux 仍走启动脚本——探测只认真正的可执行文件，脚本只负责跑它；`exit_file`
/// 给了时脚本在 agy 退出后把退出码写进去，轮询看到就结束等待。两边都带上全局代理。
pub(crate) async fn open_terminal_with_bin(
    bin: Option<PathBuf>,
    exit_file: Option<PathBuf>,
) -> Result<(), String> {
    let proxy_vars = tokio::task::spawn_blocking(login_proxy_vars)
        .await
        .map_err(|e| format!("launch task join error: {e}"))?;
    #[cfg(target_os = "windows")]
    {
        let Some(bin) = bin else {
            return Err(AppError::localized(
                "agy.account.agy_not_found",
                "未找到 Antigravity CLI（agy）。请先安装它，再点「添加账号」。",
                "No Antigravity CLI (agy) was found. Install it first, then add the account again.",
            )
            .to_string());
        };
        if let Some(path) = exit_file.as_deref() {
            let _ = std::fs::remove_file(path);
        }
        // 清掉旧凭据环境变量，保证 agy 走自己的登录流程（等价于原 .bat 里的 `set "VAR="`）
        crate::commands::terminal_launch::launch_terminal_command_with_exit_file(
            bin,
            Vec::new(),
            proxy_vars,
            &["GEMINI_API_KEY", "GOOGLE_GEMINI_BASE_URL"],
            exit_file,
        )
        .await
    }
    #[cfg(not(target_os = "windows"))]
    {
        let command = format_unix_login_command(bin.as_deref(), &proxy_vars);
        tokio::task::spawn_blocking(move || {
            if let Some(path) = exit_file.as_deref() {
                let _ = std::fs::remove_file(path);
            }
            crate::commands::terminal_launch::launch_terminal_running_with_exit_file(
                &command,
                "agy_login",
                exit_file.as_deref(),
            )
        })
        .await
        .map_err(|e| format!("launch task join error: {e}"))?
    }
}

/// 打开 Antigravity 桌面端，让用户在里面登录要添加的账号（桌面端 Sign in 与 CLI 共用钥匙串）。
pub(crate) async fn open_agy_desktop() -> Result<(), String> {
    let target = tokio::task::spawn_blocking(crate::agy_config::desktop_launch_target)
        .await
        .map_err(|e| format!("launch task join error: {e}"))?;
    open_desktop_with_target(target).await
}

/// 用已知的启动入口打开桌面端；`None` 表示没探测到能直接启动的路径（macOS 试按名字打开，
/// 其它平台交给用户手动打开）。
pub(crate) async fn open_desktop_with_target(target: Option<PathBuf>) -> Result<(), String> {
    tokio::task::spawn_blocking(move || launch_desktop_app(target.as_deref()))
        .await
        .map_err(|e| format!("launch task join error: {e}"))?
}

fn launch_desktop_app(target: Option<&Path>) -> Result<(), String> {
    use std::process::{Command, Stdio};
    let spawn_detached = |mut command: Command| -> Result<(), String> {
        command
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        command.spawn().map(|_| ()).map_err(|error| {
            AppError::localized(
                "agy.account.desktop_launch_failed",
                format!("启动 Antigravity 桌面端失败: {error}"),
                format!("Failed to launch the Antigravity desktop app: {error}"),
            )
            .to_string()
        })
    };
    if let Some(target) = target {
        if cfg!(target_os = "macos") {
            let mut command = Command::new("open");
            command.arg(target);
            return spawn_detached(command);
        }
        return spawn_detached(Command::new(target));
    }
    // 只检测到用户数据目录（装在非标准位置）：macOS 还能按名字交给 LaunchServices，
    // 其它平台请用户手动打开（界面提示里有说明，登录流程继续）。
    if cfg!(target_os = "macos") {
        let mut command = Command::new("open");
        command.args(["-a", "Antigravity"]);
        return spawn_detached(command);
    }
    Err(AppError::localized(
        "agy.account.desktop_launch_unavailable",
        "未能自动启动 Antigravity 桌面端，请手动打开它并在其中登录要添加的账号。",
        "Could not launch the Antigravity desktop app automatically. Open it manually and sign in there with the account to add.",
    )
    .to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::subscription::{CredentialStatus, QuotaTier};
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn ok_quota(utilization: f64) -> SubscriptionQuota {
        SubscriptionQuota {
            tool: TOOL.to_string(),
            credential_status: CredentialStatus::Valid,
            credential_message: None,
            success: true,
            tiers: vec![QuotaTier {
                name: "agy_gemini_five_hour".to_string(),
                utilization,
                resets_at: None,
                used_value_usd: None,
                pace_window: Default::default(),
                max_value_usd: None,
            }],
            extra_usage: None,
            reset_credits: None,
            credits_balance: None,
            plan_name: None,
            error: None,
            queried_at: Some(1),
        }
    }

    struct StubLogin {
        value: std::sync::Mutex<Option<String>>,
        reads: AtomicUsize,
        on_read: tokio::sync::Notify,
    }

    impl StubLogin {
        fn new(initial: Option<String>) -> Self {
            Self {
                value: std::sync::Mutex::new(initial),
                reads: AtomicUsize::new(0),
                on_read: tokio::sync::Notify::new(),
            }
        }

        async fn wait_for_reads(&self, expected: usize) {
            while self.reads.load(Ordering::SeqCst) < expected {
                let notified = self.on_read.notified();
                if self.reads.load(Ordering::SeqCst) >= expected {
                    break;
                }
                notified.await;
            }
            // spawn_blocking 返回后让排队任务跑进 cache.lock().await
            for _ in 0..4 {
                tokio::task::yield_now().await;
            }
        }
    }

    impl crate::services::agy_account::keychain::AgyLoginStore for StubLogin {
        fn read(&self) -> Result<Option<String>, AppError> {
            let value = self.value.lock().unwrap().clone();
            self.reads.fetch_add(1, Ordering::SeqCst);
            self.on_read.notify_waiters();
            Ok(value)
        }
        fn write(&self, value: &str) -> Result<(), AppError> {
            *self.value.lock().unwrap() = Some(value.to_string());
            Ok(())
        }
        fn delete(&self) -> Result<(), AppError> {
            *self.value.lock().unwrap() = None;
            Ok(())
        }
    }

    fn test_raw_credential(sub: &str, refresh_token: &str) -> String {
        use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
        let payload = URL_SAFE_NO_PAD.encode(
            serde_json::to_vec(&serde_json::json!({
                "sub": sub,
                "email": format!("{sub}@example.com"),
            }))
            .unwrap(),
        );
        crate::services::agy_account::keychain::encode(&serde_json::json!({
            "token": {
                "access_token": format!("access-{sub}"),
                "token_type": "Bearer",
                "refresh_token": refresh_token,
                "expiry": "2099-01-01T00:00:00Z",
                "expires_in": 3599
            },
            "auth_method": "consumer",
            "id_token": format!("e30.{payload}.sig")
        }))
        .unwrap()
    }

    async fn seed_manager(
        store_dir: &Path,
        accounts: &[(&str, &str)],
        active: &str,
    ) -> (Arc<AgyAccountManager>, Arc<StubLogin>) {
        let login = Arc::new(StubLogin::new(None));
        let manager = Arc::new(AgyAccountManager::with_login_store(
            store_dir.to_path_buf(),
            Arc::clone(&login) as Arc<dyn crate::services::agy_account::keychain::AgyLoginStore>,
        ));
        for (sub, refresh_token) in accounts {
            *login.value.lock().unwrap() = Some(test_raw_credential(sub, refresh_token));
            manager.import_current().await.unwrap();
        }
        if let Some((_, refresh_token)) = accounts.iter().find(|(sub, _)| *sub == active) {
            *login.value.lock().unwrap() = Some(test_raw_credential(active, refresh_token));
        }
        (manager, login)
    }

    fn unwrap_live(result: LiveQueryResult) -> (SubscriptionQuota, Option<String>, bool) {
        match result {
            LiveQueryResult::Live {
                quota,
                account_id,
                should_record,
            } => (*quota, account_id, should_record),
            LiveQueryResult::Snapshot { .. } => panic!("expected live result, got snapshot"),
        }
    }

    #[tokio::test]
    async fn live_cache_uses_short_ttl_for_failures_and_skips_switched_results() {
        let cache = Mutex::new(None);
        let calls = AtomicUsize::new(0);
        let tray_reuse = Duration::from_secs(300);
        let timeout = "Antigravity quota query timed out";
        let alice = || async { LoginSnapshot::for_test(Some("alice"), 0) };
        let no_gateway = || async { false };

        // 1. 失败在短 TTL（20s）内复用，防止并发/托盘反复拉起 agy
        let first = query_live_with_cache(
            &cache,
            Some("alice"),
            tray_reuse,
            false,
            no_gateway,
            alice,
            || async {
                calls.fetch_add(1, Ordering::SeqCst);
                Err(timeout.to_string())
            },
        )
        .await;
        assert_eq!(first.err().as_deref(), Some(timeout));
        assert_eq!(calls.load(Ordering::SeqCst), 1);

        let cached_fail = query_live_with_cache(
            &cache,
            Some("alice"),
            tray_reuse,
            false,
            no_gateway,
            alice,
            || async {
                calls.fetch_add(1, Ordering::SeqCst);
                Ok(ok_quota(50.0))
            },
        )
        .await;
        assert_eq!(cached_fail.err().as_deref(), Some(timeout));
        assert_eq!(calls.load(Ordering::SeqCst), 1);

        // 2. 超过 20s 后失败过期（即使 tray_reuse = 300s），重新触发查询
        cache.lock().await.as_mut().unwrap().at = Instant::now() - Duration::from_secs(25);
        let (retried_quota, _, retried_record) = unwrap_live(
            query_live_with_cache(
                &cache,
                Some("alice"),
                tray_reuse,
                false,
                no_gateway,
                alice,
                || async {
                    calls.fetch_add(1, Ordering::SeqCst);
                    Ok(SubscriptionQuota::error(
                        TOOL,
                        CredentialStatus::Valid,
                        "failed".into(),
                    ))
                },
            )
            .await
            .unwrap(),
        );
        assert!(!retried_quota.success);
        assert!(!retried_record);
        assert_eq!(calls.load(Ordering::SeqCst), 2);

        // 3. 查询期间切号：不覆盖缓存、不记录，返回 Snapshot 供调用方回退 last_quota
        cache.lock().await.as_mut().unwrap().at = Instant::now() - Duration::from_secs(25);
        let reads = AtomicUsize::new(0);
        let switched = query_live_with_cache(
            &cache,
            Some("alice"),
            tray_reuse,
            false,
            no_gateway,
            || {
                let n = reads.fetch_add(1, Ordering::SeqCst);
                async move {
                    if n == 0 {
                        LoginSnapshot::for_test(Some("alice"), 0)
                    } else {
                        LoginSnapshot::for_test(Some("bob"), 1)
                    }
                }
            },
            || async {
                calls.fetch_add(1, Ordering::SeqCst);
                Ok(ok_quota(12.0))
            },
        )
        .await
        .unwrap();
        assert!(matches!(
            switched,
            LiveQueryResult::Snapshot {
                current: Some(ref id),
                gateway_in_use: false
            } if id == "bob"
        ));
        assert_eq!(calls.load(Ordering::SeqCst), 3);
        assert!(
            !cache
                .lock()
                .await
                .as_ref()
                .unwrap()
                .result
                .as_ref()
                .unwrap()
                .success
        );

        // 4. 同一账号查询成功写入缓存，25s 后在 300s 复用窗口内仍命中
        cache.lock().await.as_mut().unwrap().at = Instant::now() - Duration::from_secs(25);
        let (ok, _, ok_record) = unwrap_live(
            query_live_with_cache(
                &cache,
                Some("alice"),
                tray_reuse,
                false,
                no_gateway,
                alice,
                || async {
                    calls.fetch_add(1, Ordering::SeqCst);
                    Ok(ok_quota(35.0))
                },
            )
            .await
            .unwrap(),
        );
        assert!(ok.success);
        assert!(ok_record);
        assert_eq!(calls.load(Ordering::SeqCst), 4);

        cache.lock().await.as_mut().unwrap().at = Instant::now() - Duration::from_secs(25);
        let (cached, _, cached_record) = unwrap_live(
            query_live_with_cache(
                &cache,
                Some("alice"),
                tray_reuse,
                false,
                no_gateway,
                alice,
                || async {
                    calls.fetch_add(1, Ordering::SeqCst);
                    Ok(ok_quota(99.0))
                },
            )
            .await
            .unwrap(),
        );
        assert_eq!(cached.tiers[0].utilization, 35.0);
        assert!(!cached_record);
        assert_eq!(calls.load(Ordering::SeqCst), 4);
    }

    #[tokio::test]
    async fn live_cache_force_bypasses_cached_failure_and_success_while_false_reuses() {
        let cache = Mutex::new(None);
        let calls = AtomicUsize::new(0);
        let reuse = Duration::from_secs(300);
        let alice = || async { LoginSnapshot::for_test(Some("alice"), 0) };
        let no_gateway = || async { false };

        // 1. 写入失败缓存
        let (fail, _, _) = unwrap_live(
            query_live_with_cache(
                &cache,
                Some("alice"),
                reuse,
                false,
                no_gateway,
                alice,
                || async {
                    calls.fetch_add(1, Ordering::SeqCst);
                    Ok(SubscriptionQuota::not_found(TOOL))
                },
            )
            .await
            .unwrap(),
        );
        assert!(!fail.success);
        assert_eq!(calls.load(Ordering::SeqCst), 1);

        // force = false 在 20s 内仍复用失败
        let (reused_fail, _, _) = unwrap_live(
            query_live_with_cache(
                &cache,
                Some("alice"),
                reuse,
                false,
                no_gateway,
                alice,
                || async {
                    calls.fetch_add(1, Ordering::SeqCst);
                    Ok(ok_quota(10.0))
                },
            )
            .await
            .unwrap(),
        );
        assert!(!reused_fail.success);
        assert_eq!(calls.load(Ordering::SeqCst), 1);

        // force = true 跳过失败缓存并写回最新成功结果
        let (forced_ok, _, forced_record) = unwrap_live(
            query_live_with_cache(
                &cache,
                Some("alice"),
                reuse,
                true,
                no_gateway,
                alice,
                || async {
                    calls.fetch_add(1, Ordering::SeqCst);
                    Ok(ok_quota(20.0))
                },
            )
            .await
            .unwrap(),
        );
        assert!(forced_ok.success);
        assert!(forced_record);
        assert_eq!(forced_ok.tiers[0].utilization, 20.0);
        assert_eq!(calls.load(Ordering::SeqCst), 2);

        // force = false 复用刚刚写回的成功缓存
        let (reused_ok, _, reused_record) = unwrap_live(
            query_live_with_cache(
                &cache,
                Some("alice"),
                reuse,
                false,
                no_gateway,
                alice,
                || async {
                    calls.fetch_add(1, Ordering::SeqCst);
                    Ok(ok_quota(80.0))
                },
            )
            .await
            .unwrap(),
        );
        assert_eq!(reused_ok.tiers[0].utilization, 20.0);
        assert!(!reused_record);
        assert_eq!(calls.load(Ordering::SeqCst), 2);

        // force = true 同样跳过成功缓存
        let (forced_refresh, _, refresh_record) = unwrap_live(
            query_live_with_cache(
                &cache,
                Some("alice"),
                reuse,
                true,
                no_gateway,
                alice,
                || async {
                    calls.fetch_add(1, Ordering::SeqCst);
                    Ok(ok_quota(45.0))
                },
            )
            .await
            .unwrap(),
        );
        assert_eq!(forced_refresh.tiers[0].utilization, 45.0);
        assert!(refresh_record);
        assert_eq!(calls.load(Ordering::SeqCst), 3);
    }

    #[tokio::test]
    async fn live_cache_separates_uncollected_logins_unreadable_state_and_generation() {
        let cache = Mutex::new(None);
        let calls = AtomicUsize::new(0);
        let reuse = Duration::from_secs(300);
        let no_gateway = || async { false };

        // 1. 两个未收录账号（account_id 均为 None，但 fingerprint 不同）不互相命中缓存
        let (first, _, _) = unwrap_live(
            query_live_with_cache(
                &cache,
                None,
                reuse,
                false,
                no_gateway,
                || async { LoginSnapshot::uncollected_for_test(Some("rt-x"), 0) },
                || async {
                    calls.fetch_add(1, Ordering::SeqCst);
                    Ok(ok_quota(11.0))
                },
            )
            .await
            .unwrap(),
        );
        assert_eq!(first.tiers[0].utilization, 11.0);

        let (second, _, _) = unwrap_live(
            query_live_with_cache(
                &cache,
                None,
                reuse,
                false,
                no_gateway,
                || async { LoginSnapshot::uncollected_for_test(Some("rt-y"), 0) },
                || async {
                    calls.fetch_add(1, Ordering::SeqCst);
                    Ok(ok_quota(22.0))
                },
            )
            .await
            .unwrap(),
        );
        assert_eq!(second.tiers[0].utilization, 22.0);
        assert_eq!(calls.load(Ordering::SeqCst), 2);

        // 2. 失败缓存不跨切号 generation 复用；成功缓存同凭据下仍可跨 generation 复用
        let fail_cache = Mutex::new(None);
        let (failed, _, _) = unwrap_live(
            query_live_with_cache(
                &fail_cache,
                Some("alice"),
                reuse,
                false,
                no_gateway,
                || async { LoginSnapshot::for_test(Some("alice"), 1) },
                || async {
                    calls.fetch_add(1, Ordering::SeqCst);
                    Ok(SubscriptionQuota::not_found(TOOL))
                },
            )
            .await
            .unwrap(),
        );
        assert!(!failed.success);

        let (recovered, _, recovered_record) = unwrap_live(
            query_live_with_cache(
                &fail_cache,
                Some("alice"),
                reuse,
                false,
                no_gateway,
                || async { LoginSnapshot::for_test(Some("alice"), 3) },
                || async {
                    calls.fetch_add(1, Ordering::SeqCst);
                    Ok(ok_quota(33.0))
                },
            )
            .await
            .unwrap(),
        );
        assert_eq!(recovered.tiers[0].utilization, 33.0);
        assert!(recovered_record);

        let (reused_after_switch, _, reused_record) = unwrap_live(
            query_live_with_cache(
                &fail_cache,
                Some("alice"),
                reuse,
                false,
                no_gateway,
                || async { LoginSnapshot::for_test(Some("alice"), 5) },
                || async {
                    calls.fetch_add(1, Ordering::SeqCst);
                    Ok(ok_quota(88.0))
                },
            )
            .await
            .unwrap(),
        );
        assert_eq!(reused_after_switch.tiers[0].utilization, 33.0);
        assert!(!reused_record);

        // 3. 查询前后均不可读（如无头 Linux SSH 文件凭据模式）保持放行；可读→不可读判为不可信
        let ssh_cache = Mutex::new(None);
        let (ssh_ok, _, _) = unwrap_live(
            query_live_with_cache(
                &ssh_cache,
                None,
                reuse,
                false,
                no_gateway,
                || async { LoginSnapshot::unreadable_for_test(0) },
                || async { Ok(ok_quota(44.0)) },
            )
            .await
            .unwrap(),
        );
        assert_eq!(ssh_ok.tiers[0].utilization, 44.0);

        let reads = AtomicUsize::new(0);
        let became_unreadable = query_live_with_cache(
            &ssh_cache,
            None,
            reuse,
            true,
            no_gateway,
            || {
                let n = reads.fetch_add(1, Ordering::SeqCst);
                async move {
                    if n == 0 {
                        LoginSnapshot::uncollected_for_test(Some("rt-z"), 0)
                    } else {
                        LoginSnapshot::unreadable_for_test(0)
                    }
                }
            },
            || async { Ok(ok_quota(55.0)) },
        )
        .await
        .unwrap();
        assert!(matches!(
            became_unreadable,
            LiveQueryResult::Snapshot {
                current: None,
                gateway_in_use: false
            }
        ));
    }

    #[tokio::test]
    async fn rapid_switch_neither_runs_stale_queued_fetch_nor_records_aba_quota() {
        let store_dir = tempfile::tempdir().unwrap();
        let (manager, login) = seed_manager(
            store_dir.path(),
            &[("alice", "rt-a"), ("bob", "rt-b"), ("charlie", "rt-c")],
            "charlie",
        )
        .await;
        manager.record_quota("bob", &ok_quota(12.0)).await;
        manager.record_quota("charlie", &ok_quota(25.0)).await;

        let cache = Arc::new(Mutex::new(None));
        let calls = Arc::new(AtomicUsize::new(0));
        let r1_started = Arc::new(tokio::sync::Notify::new());
        let r1_release = Arc::new(tokio::sync::Notify::new());

        // 1. 停在 charlie，启动 R1 并在 fetch 中挂起（模拟 7–10s 的 `agy /usage`）
        let r1_task = {
            let cache = Arc::clone(&cache);
            let manager = Arc::clone(&manager);
            let calls = Arc::clone(&calls);
            let r1_started = Arc::clone(&r1_started);
            let r1_release = Arc::clone(&r1_release);
            tokio::spawn(async move {
                agy_quota_with_cache(
                    &cache,
                    &manager,
                    Some("charlie"),
                    QUOTA_REUSE_INTERACTIVE,
                    false,
                    || async { false },
                    |_| async move {
                        calls.fetch_add(1, Ordering::SeqCst);
                        r1_started.notify_one();
                        r1_release.notified().await;
                        Ok(ok_quota(60.7))
                    },
                )
                .await
            })
        };
        r1_started.notified().await;

        // 2. 查询期间切到 bob，发起 R2（通过锁外快路径后在 cache.lock() 上排队）
        //    同时验证非当前号 alice 不被锁阻塞，直接返回快照
        manager.switch_to("bob").await.unwrap();
        let alice_fast = tokio::time::timeout(
            Duration::from_secs(1),
            agy_quota_with_cache(
                &cache,
                &manager,
                Some("alice"),
                QUOTA_REUSE_INTERACTIVE,
                false,
                || async { false },
                |_| async { panic!("non-current account must not run fetch") },
            ),
        )
        .await
        .expect("non-current snapshot must not wait on in-flight query")
        .unwrap();
        assert!(matches!(
            alice_fast.quota.credential_status,
            CredentialStatus::NotFound
        ));

        let reads_before_r2 = login.reads.load(Ordering::SeqCst);
        let r2_task = {
            let cache = Arc::clone(&cache);
            let manager = Arc::clone(&manager);
            let calls = Arc::clone(&calls);
            tokio::spawn(async move {
                agy_quota_with_cache(
                    &cache,
                    &manager,
                    Some("bob"),
                    QUOTA_REUSE_INTERACTIVE,
                    false,
                    || async { false },
                    |_| async move {
                        calls.fetch_add(1, Ordering::SeqCst);
                        Ok(ok_quota(60.7))
                    },
                )
                .await
            })
        };
        // 确保 R2 已在 bob 激活时完成锁外快路径并进入 cache.lock() 队列
        login.wait_for_reads(reads_before_r2 + 1).await;

        // 3. 在 R1 结束前连续切到 alice 再切回 charlie（触发 ABA）
        manager.switch_to("alice").await.unwrap();
        manager.switch_to("charlie").await.unwrap();
        r1_release.notify_one();

        let r1 = r1_task.await.unwrap().unwrap();
        let r2 = r2_task.await.unwrap().unwrap();

        // R1 期间经历 charlie → bob → alice → charlie，因 generation 变化丢弃 60.7 并保留旧快照 25.0
        assert_eq!(r1.quota.tiers[0].utilization, 25.0);
        // R2 拿锁后复查发现当前已是 charlie != bob，不启动 fetch，直接回落 bob 自己的旧快照 12.0
        assert_eq!(r2.quota.tiers[0].utilization, 12.0);
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert_eq!(
            manager.last_quota("bob").await.unwrap().tiers[0].utilization,
            12.0
        );
        assert_eq!(
            manager.last_quota("charlie").await.unwrap().tiers[0].utilization,
            25.0
        );
        assert!(cache.lock().await.is_none());
    }

    #[tokio::test]
    async fn unbound_quota_records_post_lock_account_and_hides_stale_switch_result() {
        let store_dir = tempfile::tempdir().unwrap();
        let (manager, login) = seed_manager(
            store_dir.path(),
            &[("alice", "rt-a"), ("bob", "rt-b")],
            "alice",
        )
        .await;
        manager.record_quota("bob", &ok_quota(18.0)).await;

        let cache = Arc::new(Mutex::new(None));
        let r1_started = Arc::new(tokio::sync::Notify::new());
        let r1_release = Arc::new(tokio::sync::Notify::new());
        let r2_release = Arc::new(tokio::sync::Notify::new());

        // 1. 未绑号查询在 alice 上开始，排队期间与运行期间切到 bob
        let r1_task = {
            let cache = Arc::clone(&cache);
            let manager = Arc::clone(&manager);
            let r1_started = Arc::clone(&r1_started);
            let r1_release = Arc::clone(&r1_release);
            tokio::spawn(async move {
                agy_quota_with_cache(
                    &cache,
                    &manager,
                    None,
                    QUOTA_REUSE_INTERACTIVE,
                    false,
                    || async { false },
                    |_| async move {
                        r1_started.notify_one();
                        r1_release.notified().await;
                        Ok(ok_quota(77.0))
                    },
                )
                .await
            })
        };
        r1_started.notified().await;

        // 2. 第二个未绑号查询在切号前进入队列，切到 bob 后才拿到锁
        let reads_before_r2 = login.reads.load(Ordering::SeqCst);
        let r2_task = {
            let cache = Arc::clone(&cache);
            let manager = Arc::clone(&manager);
            let r2_release = Arc::clone(&r2_release);
            tokio::spawn(async move {
                agy_quota_with_cache(
                    &cache,
                    &manager,
                    None,
                    QUOTA_REUSE_INTERACTIVE,
                    false,
                    || async { false },
                    |_| async move {
                        r2_release.notified().await;
                        Ok(ok_quota(42.0))
                    },
                )
                .await
            })
        };
        login.wait_for_reads(reads_before_r2 + 1).await;

        manager.switch_to("bob").await.unwrap();
        r1_release.notify_one();

        let r1 = r1_task.await.unwrap().unwrap();
        r2_release.notify_one();
        let r2 = r2_task.await.unwrap().unwrap();

        // R1 绝不能把 alice 的 77.0 当成 bob 的结果返回，而是回落 bob 自己的旧快照 18.0
        assert_eq!(r1.quota.tiers[0].utilization, 18.0);
        // R2 拿锁后重读当前号为 bob，应把 42.0 记到 bob 而不是锁外旧的 alice
        assert_eq!(r2.quota.tiers[0].utilization, 42.0);
        assert!(manager.last_quota("alice").await.is_none());
        assert_eq!(
            manager.last_quota("bob").await.unwrap().tiers[0].utilization,
            42.0
        );
    }

    #[tokio::test]
    async fn terminal_login_clear_and_cancel_restore_bumps_generation() {
        let store_dir = tempfile::tempdir().unwrap();
        let (manager, _login) = seed_manager(store_dir.path(), &[("alice", "rt-a")], "alice").await;
        let cache = Mutex::new(None);
        let started = Arc::new(tokio::sync::Notify::new());
        let release = Arc::new(tokio::sync::Notify::new());

        let (result, _) = tokio::join!(
            agy_quota_with_cache(
                &cache,
                &manager,
                Some("alice"),
                QUOTA_REUSE_INTERACTIVE,
                false,
                || async { false },
                |_| {
                    let started = Arc::clone(&started);
                    let release = Arc::clone(&release);
                    async move {
                        started.notify_one();
                        release.notified().await;
                        Ok(ok_quota(66.0))
                    }
                },
            ),
            async {
                started.notified().await;
                let flow = manager.start_login().await.unwrap();
                assert!(manager.cancel_login(&flow.flow_id).await);
                release.notify_one();
            }
        );

        let quota = result.unwrap().quota;
        assert!(matches!(
            quota.credential_status,
            CredentialStatus::NotFound
        ));
        assert!(manager.last_quota("alice").await.is_none());
    }

    #[tokio::test]
    async fn gateway_enabled_mid_query_discards_result_and_flags_gateway_in_use() {
        use std::sync::atomic::AtomicBool;

        let store_dir = tempfile::tempdir().unwrap();
        let (manager, _login) = seed_manager(store_dir.path(), &[("alice", "rt-a")], "alice").await;
        let cache = Mutex::new(None);
        let gateway = Arc::new(AtomicBool::new(false));
        let gw_for_check = Arc::clone(&gateway);
        let gw_for_fetch = Arc::clone(&gateway);

        let result = agy_quota_with_cache(
            &cache,
            &manager,
            Some("alice"),
            QUOTA_REUSE_INTERACTIVE,
            false,
            move || {
                let flag = Arc::clone(&gw_for_check);
                async move { flag.load(Ordering::SeqCst) }
            },
            move |_| async move {
                gw_for_fetch.store(true, Ordering::SeqCst);
                Ok(ok_quota(55.0))
            },
        )
        .await
        .unwrap();

        assert!(result.gateway_in_use);
        assert!(matches!(
            result.quota.credential_status,
            CredentialStatus::NotFound
        ));
        assert!(manager.last_quota("alice").await.is_none());
    }

    #[test]
    fn login_command_escapes_special_chars() {
        assert_eq!(
            format_unix_login_command(None, &[]),
            "env -u GEMINI_API_KEY -u GOOGLE_GEMINI_BASE_URL agy"
        );
        assert_eq!(
            format_unix_login_command(Some(Path::new("/Users/o'neil/.local/bin/agy")), &[]),
            "env -u GEMINI_API_KEY -u GOOGLE_GEMINI_BASE_URL '/Users/o'\\''neil/.local/bin/agy'"
        );

        // 全局代理带进登录终端（Go 版 agy 不读系统代理），值按单引号转义
        let proxy = vec![
            ("HTTPS_PROXY", "socks5://u:p'w@127.0.0.1:1080".to_string()),
            ("NO_PROXY", "localhost,127.0.0.1".to_string()),
        ];
        assert_eq!(
            format_unix_login_command(None, &proxy),
            "env -u GEMINI_API_KEY -u GOOGLE_GEMINI_BASE_URL HTTPS_PROXY='socks5://u:p'\\''w@127.0.0.1:1080' NO_PROXY='localhost,127.0.0.1' agy"
        );
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn windows_login_without_agy_fails_instead_of_a_dead_terminal() {
        // 没定位到 agy.exe（卸载后只剩残留启动器脚本也算没定位）：不再开终端跑裸 `agy`，
        // 避免 PATH 里的启动器脚本把客户端文件重新下载回来
        let error = open_terminal_with_bin(None, None).await.unwrap_err();
        assert!(error.contains("未找到") && error.contains("agy"));
    }

    #[test]
    fn only_the_login_agy_is_using_is_queried_live() {
        // 没开网关：当前登录（不指定或指定的就是它）实时查，别的号给快照
        assert!(!snapshot_only(false, None, Some("a")));
        assert!(!snapshot_only(false, Some("a"), Some("a")));
        assert!(snapshot_only(false, Some("b"), Some("a")));
        // 网关在用：钥匙串里的登录没在用，谁都只给快照
        assert!(snapshot_only(true, None, Some("a")));
        assert!(snapshot_only(true, Some("a"), Some("a")));
        assert!(snapshot_only(true, None, None));
    }

    #[test]
    fn disabled_cli_preserves_desktop_login_fallback() {
        let error = "CLI disabled".to_string();
        assert_eq!(
            resolve_login_surface_with(|| Err(error.clone()), || false, || None),
            LoginSurface::Unavailable(error.clone())
        );
        assert_eq!(
            resolve_login_surface_with(|| Err(error), || true, || None),
            LoginSurface::Desktop(None)
        );
    }

    #[test]
    fn resolve_login_surface_bypasses_cached_miss_while_reusing_valid_hit() {
        use std::sync::Mutex as StdMutex;

        let tmp = tempfile::tempdir().unwrap();
        let agy = tmp.path().join("agy");
        std::fs::write(&agy, "#!/bin/sh\nexit 0\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&agy, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let desktop = tmp.path().join("Antigravity.app");
        let cache: StdMutex<Option<crate::agy_config::LoginShellCacheEntry>> = StdMutex::new(None);
        let probes = AtomicUsize::new(0);
        let t0 = Instant::now();

        // 1. 后台查询未找到 agy，在 60s 内缓存 None miss；期间回退到桌面端或 Missing
        let bg_miss =
            crate::agy_config::cached_login_shell_agy_with(&cache, "/bin/zsh", t0, false, |_| {
                probes.fetch_add(1, Ordering::SeqCst);
                None
            });
        assert_eq!(bg_miss, None);
        assert_eq!(probes.load(Ordering::SeqCst), 1);

        let desktop_fallback = resolve_login_surface_with(
            || {
                Ok(crate::agy_config::cached_login_shell_agy_with(
                    &cache,
                    "/bin/zsh",
                    t0 + Duration::from_secs(5),
                    true,
                    |_| {
                        probes.fetch_add(1, Ordering::SeqCst);
                        None
                    },
                ))
            },
            || true,
            || Some(desktop.clone()),
        );
        assert_eq!(desktop_fallback, LoginSurface::Desktop(Some(desktop)));
        assert_eq!(probes.load(Ordering::SeqCst), 2);

        let missing_fallback = resolve_login_surface_with(
            || {
                Ok(crate::agy_config::cached_login_shell_agy_with(
                    &cache,
                    "/bin/zsh",
                    t0 + Duration::from_secs(6),
                    true,
                    |_| {
                        probes.fetch_add(1, Ordering::SeqCst);
                        None
                    },
                ))
            },
            || false,
            || None,
        );
        assert_eq!(missing_fallback, LoginSurface::Missing);
        assert_eq!(probes.load(Ordering::SeqCst), 3);

        // 2. 用户随后安装好 agy 并点击「添加账号」：即使仍在 60s miss TTL 内，仍绕过 miss 缓存重探并命中
        let added = resolve_login_surface_with(
            || {
                Ok(crate::agy_config::cached_login_shell_agy_with(
                    &cache,
                    "/bin/zsh",
                    t0 + Duration::from_secs(10),
                    true,
                    |_| {
                        probes.fetch_add(1, Ordering::SeqCst);
                        Some(agy.clone())
                    },
                ))
            },
            || panic!("desktop status should not be checked once agy is found"),
            || panic!("desktop target should not be checked once agy is found"),
        );
        assert_eq!(added, LoginSurface::Terminal(agy.clone()));
        assert_eq!(probes.load(Ordering::SeqCst), 4);

        // 3. 已缓存有效路径时，再次点击「添加账号」直接零成本复用，不再触发 shell 探测
        let reused = resolve_login_surface_with(
            || {
                Ok(crate::agy_config::cached_login_shell_agy_with(
                    &cache,
                    "/bin/zsh",
                    t0 + Duration::from_secs(15),
                    true,
                    |_| {
                        probes.fetch_add(1, Ordering::SeqCst);
                        None
                    },
                ))
            },
            || false,
            || None,
        );
        assert_eq!(reused, LoginSurface::Terminal(agy));
        assert_eq!(probes.load(Ordering::SeqCst), 4);
    }

    #[test]
    fn agy_account_quota_serializes_gateway_in_use_only_when_true() {
        let without_gateway = serde_json::to_value(AgyAccountQuota {
            quota: SubscriptionQuota::not_found(TOOL),
            gateway_in_use: false,
        })
        .unwrap();
        assert_eq!(without_gateway["credentialStatus"], "not_found");
        assert!(without_gateway.get("gatewayInUse").is_none());

        let with_gateway = serde_json::to_value(AgyAccountQuota {
            quota: SubscriptionQuota::not_found(TOOL),
            gateway_in_use: true,
        })
        .unwrap();
        assert_eq!(with_gateway["credentialStatus"], "not_found");
        assert_eq!(with_gateway["gatewayInUse"], true);
    }

    #[tokio::test]
    #[serial_test::serial]
    async fn agy_quota_with_gateway_flags_gateway_in_use_when_enterprise_gateway_is_active() {
        let _home = crate::test_support::TestHome::new();
        let store_dir = tempfile::tempdir().unwrap();
        let (manager, _login) = seed_manager(store_dir.path(), &[("alice", "r1")], "alice").await;

        let gateway_path = crate::agy_config::gateway_config_path();
        std::fs::create_dir_all(gateway_path.parent().unwrap()).unwrap();
        std::fs::write(
            &gateway_path,
            r#"{"gateway":{"enabled":true,"url":"https://relay.example","apiKey":"k"}}"#,
        )
        .unwrap();

        // 1. 网关在用且无本地快照：返回 not_found + gateway_in_use = true
        let no_snapshot =
            agy_quota_with_gateway(&manager, Some("alice"), QUOTA_REUSE_INTERACTIVE, false)
                .await
                .unwrap();
        assert!(matches!(
            no_snapshot.quota.credential_status,
            CredentialStatus::NotFound
        ));
        assert!(no_snapshot.gateway_in_use);

        // 2. 网关在用但有历史快照：照常返回快照且保留 gateway_in_use = true
        manager.record_quota("alice", &ok_quota(35.0)).await;
        let with_snapshot =
            agy_quota_with_gateway(&manager, Some("alice"), QUOTA_REUSE_INTERACTIVE, false)
                .await
                .unwrap();
        assert!(with_snapshot.quota.success);
        assert_eq!(with_snapshot.quota.tiers[0].utilization, 35.0);
        assert!(with_snapshot.gateway_in_use);

        // 3. 关闭网关后，非当前号缺快照不带 gateway_in_use
        std::fs::write(&gateway_path, r#"{"gateway":{"enabled":false}}"#).unwrap();
        let without_gateway =
            agy_quota_with_gateway(&manager, Some("bob"), QUOTA_REUSE_INTERACTIVE, false)
                .await
                .unwrap();
        assert!(matches!(
            without_gateway.quota.credential_status,
            CredentialStatus::NotFound
        ));
        assert!(!without_gateway.gateway_in_use);
    }

    #[tokio::test]
    async fn agy_wsl_quota_with_cache_dedups_and_invalidates_on_target_or_gateway() {
        use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

        let cache = Mutex::new(None);
        let calls = AtomicUsize::new(0);
        let gateway = AtomicBool::new(false);
        let target_a = (
            "Ubuntu-24.04".to_string(),
            "/home/alice/.gemini".to_string(),
        );
        let target_b = (
            "Ubuntu-26.04".to_string(),
            "/home/alice/.gemini".to_string(),
        );

        let first = agy_wsl_quota_with_cache(
            &cache,
            target_a.clone(),
            Duration::from_secs(60),
            false,
            || async { gateway.load(Ordering::Relaxed) },
            || async {
                calls.fetch_add(1, Ordering::Relaxed);
                Ok(ok_quota(20.0))
            },
        )
        .await
        .unwrap();
        assert_eq!(first.quota.tiers[0].utilization, 20.0);
        assert_eq!(calls.load(Ordering::Relaxed), 1);

        // Reuse within window hits cache without spawning another WSL call.
        let cached = agy_wsl_quota_with_cache(
            &cache,
            target_a.clone(),
            Duration::from_secs(60),
            false,
            || async { gateway.load(Ordering::Relaxed) },
            || async {
                calls.fetch_add(1, Ordering::Relaxed);
                Ok(ok_quota(99.0))
            },
        )
        .await
        .unwrap();
        assert_eq!(cached.quota.tiers[0].utilization, 20.0);
        assert_eq!(calls.load(Ordering::Relaxed), 1);

        // Switching distro/root invalidates cache immediately.
        let switched = agy_wsl_quota_with_cache(
            &cache,
            target_b.clone(),
            Duration::from_secs(60),
            false,
            || async { gateway.load(Ordering::Relaxed) },
            || async {
                calls.fetch_add(1, Ordering::Relaxed);
                Ok(ok_quota(55.0))
            },
        )
        .await
        .unwrap();
        assert_eq!(switched.quota.tiers[0].utilization, 55.0);
        assert_eq!(calls.load(Ordering::Relaxed), 2);

        // Force bypasses cache.
        let forced = agy_wsl_quota_with_cache(
            &cache,
            target_b.clone(),
            Duration::from_secs(60),
            true,
            || async { gateway.load(Ordering::Relaxed) },
            || async {
                calls.fetch_add(1, Ordering::Relaxed);
                Ok(ok_quota(70.0))
            },
        )
        .await
        .unwrap();
        assert_eq!(forced.quota.tiers[0].utilization, 70.0);
        assert_eq!(calls.load(Ordering::Relaxed), 3);

        // Enabling gateway short-circuits to not_found + gateway_in_use = true.
        gateway.store(true, Ordering::Relaxed);
        let gw = agy_wsl_quota_with_cache(
            &cache,
            target_b,
            Duration::from_secs(60),
            false,
            || async { gateway.load(Ordering::Relaxed) },
            || async {
                calls.fetch_add(1, Ordering::Relaxed);
                Ok(ok_quota(80.0))
            },
        )
        .await
        .unwrap();
        assert!(gw.gateway_in_use);
        assert!(matches!(
            gw.quota.credential_status,
            CredentialStatus::NotFound
        ));
        assert_eq!(calls.load(Ordering::Relaxed), 3);
    }

    #[tokio::test]
    async fn live_cache_reuses_fresh_stored_last_quota_and_skips_when_forced_or_stale() {
        let cache = Mutex::new(None);
        let calls = AtomicUsize::new(0);
        let stored_reads = AtomicUsize::new(0);
        let reuse = Duration::from_secs(5 * 60);
        let now_ms = chrono::Utc::now().timestamp_millis();
        let alice = || async { LoginSnapshot::for_test(Some("alice"), 0) };
        let no_gateway = || async { false };

        // 1. 磁盘已有 1 分钟前的成功快照 -> 不拉起 fetch，直接返回并回填内存缓存
        let mut fresh_stored = ok_quota(42.0);
        fresh_stored.queried_at = Some(now_ms - 60_000);
        let (quota, account, should_record) = unwrap_live(
            query_live_with_cache_and_stored(
                &cache,
                Some("alice"),
                reuse,
                false,
                no_gateway,
                alice,
                |id| {
                    assert_eq!(id, "alice");
                    stored_reads.fetch_add(1, Ordering::SeqCst);
                    let stored = fresh_stored.clone();
                    async move { Some(stored) }
                },
                |_| async {
                    calls.fetch_add(1, Ordering::SeqCst);
                    Ok(ok_quota(99.0))
                },
            )
            .await
            .unwrap(),
        );
        assert_eq!(quota.tiers[0].utilization, 42.0);
        assert_eq!(account.as_deref(), Some("alice"));
        assert!(!should_record);
        assert_eq!(stored_reads.load(Ordering::SeqCst), 1);
        assert_eq!(calls.load(Ordering::SeqCst), 0);

        // 2. 紧接着再查一次 -> 直接命中内存缓存，连 load_stored 都不再调用
        let (quota, _, _) = unwrap_live(
            query_live_with_cache_and_stored(
                &cache,
                Some("alice"),
                reuse,
                false,
                no_gateway,
                alice,
                |_| async {
                    stored_reads.fetch_add(1, Ordering::SeqCst);
                    None
                },
                |_| async {
                    calls.fetch_add(1, Ordering::SeqCst);
                    Ok(ok_quota(99.0))
                },
            )
            .await
            .unwrap(),
        );
        assert_eq!(quota.tiers[0].utilization, 42.0);
        assert_eq!(stored_reads.load(Ordering::SeqCst), 1);
        assert_eq!(calls.load(Ordering::SeqCst), 0);

        // 3. force = true -> 跳过内存缓存和磁盘快照，执行实时查询；已认出账号时跳过登录预检
        let (quota, _, should_record) = unwrap_live(
            query_live_with_cache_and_stored(
                &cache,
                Some("alice"),
                reuse,
                true,
                no_gateway,
                alice,
                |_| async {
                    stored_reads.fetch_add(1, Ordering::SeqCst);
                    Some(ok_quota(42.0))
                },
                |known_login| {
                    assert!(known_login);
                    async {
                        calls.fetch_add(1, Ordering::SeqCst);
                        Ok(ok_quota(15.0))
                    }
                },
            )
            .await
            .unwrap(),
        );
        assert_eq!(quota.tiers[0].utilization, 15.0);
        assert!(should_record);
        assert_eq!(calls.load(Ordering::SeqCst), 1);

        // 4. 清空内存缓存，磁盘快照已超过 5 分钟 -> 触发实时查询
        *cache.lock().await = None;
        let mut stale_stored = ok_quota(42.0);
        stale_stored.queried_at = Some(now_ms - 6 * 60_000);
        let (quota, _, _) = unwrap_live(
            query_live_with_cache_and_stored(
                &cache,
                Some("alice"),
                reuse,
                false,
                no_gateway,
                alice,
                |_| async {
                    stored_reads.fetch_add(1, Ordering::SeqCst);
                    Some(stale_stored)
                },
                |_| async {
                    calls.fetch_add(1, Ordering::SeqCst);
                    Ok(ok_quota(25.0))
                },
            )
            .await
            .unwrap(),
        );
        assert_eq!(quota.tiers[0].utilization, 25.0);
        assert_eq!(calls.load(Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn live_cache_skips_stored_snapshot_for_uncollected_login_and_runs_login_precheck() {
        let cache = Mutex::new(None);
        let stored_reads = AtomicUsize::new(0);
        let uncollected = || async { LoginSnapshot::uncollected_for_test(Some("fp"), 0) };
        let (quota, account, _) = unwrap_live(
            query_live_with_cache_and_stored(
                &cache,
                None,
                Duration::from_secs(5 * 60),
                false,
                || async { false },
                uncollected,
                |_| async {
                    stored_reads.fetch_add(1, Ordering::SeqCst);
                    Some(ok_quota(42.0))
                },
                |known_login| async move {
                    assert!(!known_login);
                    Ok(ok_quota(70.0))
                },
            )
            .await
            .unwrap(),
        );
        assert_eq!(quota.tiers[0].utilization, 70.0);
        assert_eq!(account, None);
        assert_eq!(stored_reads.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn effective_interactive_reuse_follows_card_interval_up_to_default_cap() {
        assert_eq!(effective_interactive_reuse(None), Duration::from_secs(298));
        assert_eq!(
            effective_interactive_reuse(Some(60)),
            Duration::from_secs(58)
        );
        assert_eq!(
            effective_interactive_reuse(Some(180)),
            Duration::from_secs(178)
        );
        assert_eq!(
            effective_interactive_reuse(Some(600)),
            Duration::from_secs(298)
        );
        assert_eq!(effective_interactive_reuse(Some(0)), Duration::ZERO);
    }

    #[tokio::test]
    async fn live_cache_retries_fetch_after_failure_expires_instead_of_reloading_disk_snapshot() {
        let cache = Mutex::new(None);
        let calls = AtomicUsize::new(0);
        let stored_reads = AtomicUsize::new(0);
        let reuse = Duration::from_secs(5 * 60);
        let now_ms = chrono::Utc::now().timestamp_millis();
        let alice = || async { LoginSnapshot::for_test(Some("alice"), 0) };
        let no_gateway = || async { false };
        let timeout = "Antigravity quota query timed out";

        let mut fresh_stored = ok_quota(42.0);
        fresh_stored.queried_at = Some(now_ms - 60_000);
        let load = |_: String| {
            stored_reads.fetch_add(1, Ordering::SeqCst);
            let stored = fresh_stored.clone();
            async move { Some(stored) }
        };

        // 1. 强刷触发 Err 失败（如超时），在 20s 失败窗口内复用该失败且不回退磁盘快照
        let first_err = query_live_with_cache_and_stored(
            &cache,
            Some("alice"),
            reuse,
            true,
            no_gateway,
            alice,
            load,
            |_| async {
                calls.fetch_add(1, Ordering::SeqCst);
                Err(timeout.to_string())
            },
        )
        .await;
        assert_eq!(first_err.err().as_deref(), Some(timeout));
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert_eq!(stored_reads.load(Ordering::SeqCst), 0);

        let within_window = query_live_with_cache_and_stored(
            &cache,
            Some("alice"),
            reuse,
            false,
            no_gateway,
            alice,
            load,
            |_| async {
                calls.fetch_add(1, Ordering::SeqCst);
                Ok(ok_quota(99.0))
            },
        )
        .await;
        assert_eq!(within_window.err().as_deref(), Some(timeout));
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert_eq!(stored_reads.load(Ordering::SeqCst), 0);

        // 2. 超过 20s 后失败过期：即使磁盘快照仍在 5 分钟内，也应直接重查而不是读回旧成功快照
        cache.lock().await.as_mut().unwrap().at = Instant::now() - Duration::from_secs(25);
        let (quota, _, _) = unwrap_live(
            query_live_with_cache_and_stored(
                &cache,
                Some("alice"),
                reuse,
                false,
                no_gateway,
                alice,
                load,
                |_| async {
                    calls.fetch_add(1, Ordering::SeqCst);
                    Ok(ok_quota(55.0))
                },
            )
            .await
            .unwrap(),
        );
        assert_eq!(quota.tiers[0].utilization, 55.0);
        assert_eq!(calls.load(Ordering::SeqCst), 2);
        assert_eq!(stored_reads.load(Ordering::SeqCst), 0);

        // 3. 强刷返回 Ok(success: false) 同样在 20s 过期后直接重查，不回退磁盘快照
        let (second_fail, _, _) = unwrap_live(
            query_live_with_cache_and_stored(
                &cache,
                Some("alice"),
                reuse,
                true,
                no_gateway,
                alice,
                load,
                |_| async {
                    calls.fetch_add(1, Ordering::SeqCst);
                    Ok(SubscriptionQuota::error(
                        TOOL,
                        CredentialStatus::Valid,
                        "failed".into(),
                    ))
                },
            )
            .await
            .unwrap(),
        );
        assert!(!second_fail.success);
        assert_eq!(calls.load(Ordering::SeqCst), 3);

        cache.lock().await.as_mut().unwrap().at = Instant::now() - Duration::from_secs(25);
        let (quota, _, _) = unwrap_live(
            query_live_with_cache_and_stored(
                &cache,
                Some("alice"),
                reuse,
                false,
                no_gateway,
                alice,
                load,
                |_| async {
                    calls.fetch_add(1, Ordering::SeqCst);
                    Ok(ok_quota(65.0))
                },
            )
            .await
            .unwrap(),
        );
        assert_eq!(quota.tiers[0].utilization, 65.0);
        assert_eq!(calls.load(Ordering::SeqCst), 4);
        assert_eq!(stored_reads.load(Ordering::SeqCst), 0);
    }

    async fn wait_for_marker(path: &Path, timeout: Duration) {
        let deadline = tokio::time::Instant::now() + timeout;
        while !path.exists() {
            assert!(
                tokio::time::Instant::now() < deadline,
                "timed out waiting for marker {}",
                path.display()
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    fn slow_usage_marker_command(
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
    async fn switch_to_cancels_inflight_usage_so_it_cannot_clobber_keychain_or_cache() {
        let store_dir = tempfile::tempdir().unwrap();
        let marker_dir = tempfile::tempdir().unwrap();
        let started = marker_dir.path().join("started");
        let clobbered = marker_dir.path().join("clobbered");

        let (manager, _login) = seed_manager(
            store_dir.path(),
            &[("alice", "rt-a"), ("bob", "rt-b")],
            "alice",
        )
        .await;
        manager.record_quota("alice", &ok_quota(25.0)).await;
        manager.record_quota("bob", &ok_quota(15.0)).await;

        let cache = Arc::new(Mutex::new(None));
        let gate = manager.usage_gate();
        let slow_cmd = slow_usage_marker_command(marker_dir.path(), &started, &clobbered);

        let inflight_task = {
            let cache = Arc::clone(&cache);
            let manager = Arc::clone(&manager);
            let gate = Arc::clone(&gate);
            tokio::spawn(async move {
                agy_quota_with_cache(
                    &cache,
                    &manager,
                    Some("alice"),
                    QUOTA_REUSE_INTERACTIVE,
                    true,
                    || async { false },
                    move |_| async move {
                        let epoch = gate.cancel_epoch();
                        crate::services::subscription_agy::quota_from_command_with_gate(
                            slow_cmd,
                            Duration::from_secs(10),
                            &gate,
                            epoch,
                        )
                        .await
                    },
                )
                .await
            })
        };

        wait_for_marker(&started, Duration::from_secs(3)).await;

        let switch_started = Instant::now();
        manager.switch_to("bob").await.unwrap();
        assert!(
            switch_started.elapsed() < Duration::from_secs(2),
            "switch_to should cancel and reap in-flight usage promptly, elapsed={:?}",
            switch_started.elapsed()
        );
        assert!(
            !clobbered.exists(),
            "in-flight usage for alice must be terminated before bob is written"
        );
        assert_eq!(manager.current_account_id().await.as_deref(), Some("bob"));

        let inflight = tokio::time::timeout(Duration::from_secs(2), inflight_task)
            .await
            .expect("cancelled usage query should finish promptly")
            .unwrap()
            .unwrap();
        // 中止的旧查询不报错、不污染缓存、保留 alice 既有快照
        assert_eq!(inflight.quota.tiers[0].utilization, 25.0);
        assert!(cache.lock().await.is_none());
        assert_eq!(
            manager.last_quota("alice").await.unwrap().tiers[0].utilization,
            25.0
        );
        assert_eq!(
            manager.last_quota("bob").await.unwrap().tiers[0].utilization,
            15.0
        );

        // 切号完成后可立即查询新账号 bob
        let bob_live = agy_quota_with_cache(
            &cache,
            &manager,
            Some("bob"),
            QUOTA_REUSE_INTERACTIVE,
            true,
            || async { false },
            |_| async { Ok(ok_quota(40.0)) },
        )
        .await
        .unwrap();
        assert_eq!(bob_live.quota.tiers[0].utilization, 40.0);
        assert_eq!(
            manager.last_quota("bob").await.unwrap().tiers[0].utilization,
            40.0
        );

        tokio::time::sleep(Duration::from_millis(150)).await;
        assert!(!clobbered.exists());
    }

    #[tokio::test]
    async fn start_login_clear_keychain_cancels_inflight_usage() {
        let store_dir = tempfile::tempdir().unwrap();
        let marker_dir = tempfile::tempdir().unwrap();
        let started = marker_dir.path().join("started");
        let clobbered = marker_dir.path().join("clobbered");

        let (manager, login) = seed_manager(store_dir.path(), &[("alice", "rt-a")], "alice").await;
        let gate = manager.usage_gate();
        let epoch = gate.cancel_epoch();
        let slow_cmd = slow_usage_marker_command(marker_dir.path(), &started, &clobbered);

        let inflight_task = {
            let gate = Arc::clone(&gate);
            tokio::spawn(async move {
                crate::services::subscription_agy::quota_from_command_with_gate(
                    slow_cmd,
                    Duration::from_secs(10),
                    &gate,
                    epoch,
                )
                .await
            })
        };

        wait_for_marker(&started, Duration::from_secs(3)).await;

        let start_at = Instant::now();
        let flow = manager.start_login().await.unwrap();
        assert!(
            start_at.elapsed() < Duration::from_secs(2),
            "start_login should cancel in-flight usage promptly, elapsed={:?}",
            start_at.elapsed()
        );
        assert!(login.value.lock().unwrap().is_none());
        assert!(!clobbered.exists());

        let quota = tokio::time::timeout(Duration::from_secs(2), inflight_task)
            .await
            .expect("cancelled usage query should finish promptly")
            .unwrap()
            .unwrap();
        assert!(matches!(
            quota.credential_status,
            CredentialStatus::NotFound
        ));
        assert!(!quota.success);

        tokio::time::sleep(Duration::from_millis(150)).await;
        assert!(!clobbered.exists());

        assert!(manager.cancel_login(&flow.flow_id).await);
        assert_eq!(manager.current_account_id().await.as_deref(), Some("alice"));
    }

    #[tokio::test]
    async fn unified_switch_with_outdated_agy_does_not_overwrite_last_quota_from_legacy_slot() {
        use crate::services::agy_account::keychain::{
            self, AgyLogin, STANDALONE_TOKEN_FILENAME, UNIFIED_SESSION_FLAG_FILENAME,
        };
        use crate::services::subscription_agy::query_usage_quota_checked;

        let dir = tempfile::tempdir().unwrap();
        let fallback_file = dir.path().join(STANDALONE_TOKEN_FILENAME);
        let flag_file = dir.path().join(UNIFIED_SESSION_FLAG_FILENAME);
        let legacy_kc = Arc::new(StubLogin::new(None));
        let unified_kc = Arc::new(StubLogin::new(None));
        let login = Arc::new(AgyLogin::with_keychains(
            fallback_file,
            Arc::clone(&legacy_kc) as Arc<dyn keychain::AgyLoginStore>,
            Arc::clone(&unified_kc) as Arc<dyn keychain::AgyLoginStore>,
        ));
        let manager = AgyAccountManager::with_login_store(dir.path().to_path_buf(), login);

        // 收录传统槽位账号 legacy-alice 与 Unified 账号 unified-bob
        let legacy_alice = serde_json::json!({
            "token": {"access_token": "a1", "refresh_token": "rt-legacy-alice"},
            "auth_method": "consumer",
            "id_token_email": "legacy@example.com"
        });
        let unified_bob = serde_json::json!({
            "token": {"access_token": "b1", "refresh_token": "rt-unified-bob"},
            "auth_method": "consumer",
            "unified": true,
            "id_token_email": "unified@example.com"
        });
        *legacy_kc.value.lock().unwrap() = Some(keychain::encode(&legacy_alice).unwrap());
        let alice = manager.import_current().await.unwrap();

        std::fs::write(&flag_file, b"").unwrap();
        *unified_kc.value.lock().unwrap() = Some(keychain::encode(&unified_bob).unwrap());
        let bob = manager.import_current().await.unwrap();

        // 给 unified-bob 记下原有额度，再从 legacy-alice 切回 unified-bob（模拟真实切号：旧槽位残留 legacy-alice）
        manager.record_quota(&bob.id, &ok_quota(15.0)).await;
        manager.switch_to(&alice.id).await.unwrap();
        manager.switch_to(&bob.id).await.unwrap();
        assert!(flag_file.exists());
        assert!(legacy_kc.value.lock().unwrap().is_some());

        // 构造旧版 mock agy：不支持 `login --no-browser`，若误调 `/usage` 会返回旧号 100% 已用完的额度
        let exhausted_sample = dir.path().join("exhausted.json");
        std::fs::write(
            &exhausted_sample,
            r#"{"status":"SUCCESS","command":{"data":{"groups":[{"buckets":[{"id":"gemini-5h","remaining_fraction":0,"reset_time":"2026-12-22T09:21:33Z"}]}]}}}"#,
        )
        .unwrap();
        let usage_ran = dir.path().join("usage-ran.txt");
        #[cfg(windows)]
        let mock_agy = {
            let path = dir.path().join("agy-legacy-1-5-26.cmd");
            std::fs::write(
                &path,
                format!(
                    "@echo off\r\nif \"%~1\"==\"login\" (\r\n  echo Usage of agy.exe\r\n  exit /b 0\r\n)\r\necho ran>\"{}\"\r\ntype \"{}\"\r\nexit /b 0\r\n",
                    usage_ran.display(),
                    exhausted_sample.display()
                ),
            )
            .unwrap();
            path
        };
        #[cfg(not(windows))]
        let mock_agy = {
            use std::os::unix::fs::PermissionsExt;
            let path = dir.path().join("agy-legacy-1-5-26");
            std::fs::write(
                &path,
                format!(
                    "#!/bin/sh\nif [ \"$1\" = \"login\" ]; then\n  printf 'Usage of agy\\n'\n  exit 0\nfi\nprintf 'ran\\n' > '{}'\n/bin/cat '{}'\n",
                    usage_ran.display(),
                    exhausted_sample.display()
                ),
            )
            .unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
            path
        };

        let cache = Mutex::new(None);
        let gate = manager.usage_gate();
        let root_dir = dir.path().to_path_buf();
        let result = agy_quota_with_cache(
            &cache,
            &manager,
            Some(&bob.id),
            QUOTA_REUSE_INTERACTIVE,
            true,
            || async { false },
            |_| {
                let bin = mock_agy.clone();
                let data_dir = root_dir.clone();
                let unified_active = keychain::has_unified_session_flag_in(&root_dir);
                let gate = Arc::clone(&gate);
                async move {
                    let epoch = gate.cancel_epoch();
                    query_usage_quota_checked(
                        &bin,
                        &data_dir,
                        Duration::from_secs(5),
                        unified_active,
                        &gate,
                        epoch,
                    )
                    .await
                }
            },
        )
        .await
        .unwrap();

        assert!(!result.quota.success);
        assert!(matches!(
            result.quota.credential_status,
            CredentialStatus::Valid
        ));
        assert!(
            result
                .quota
                .error
                .as_deref()
                .unwrap()
                .contains("agy update"),
            "error should instruct user to update agy: {:?}",
            result.quota.error
        );
        assert!(
            !usage_ran.exists(),
            "outdated agy must not run /usage and read legacy slot"
        );
        // unified-bob 原有的 last_quota 不得被旧槽位 100% 额度覆盖
        let preserved = manager.last_quota(&bob.id).await.unwrap();
        assert_eq!(preserved.tiers[0].utilization, 15.0);
    }
}
