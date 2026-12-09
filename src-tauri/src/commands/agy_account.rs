//! Antigravity 官方账号的状态与专用命令（加号、切号走授权中心的通用 `auth_*` 命令）。

use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::commands::auth::map_agy_account;
use crate::error::AppError;
use crate::services::agy_account::AgyAccountManager;
use crate::services::quota::{
    self, QuotaAccountService, QuotaFetchError, QuotaPresentation, QuotaSourceKey,
};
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
}

/// 探测「添加账号」的登录入口（文件系统探测，放阻塞线程里跑）。
/// 若登录 shell 缓存此前记录的是未命中（`None`），绕过 miss TTL 现场重探一次；
/// 已缓存的真实可执行文件仍直接复用，不额外起 shell。
pub(crate) async fn resolve_login_surface() -> LoginSurface {
    tokio::task::spawn_blocking(|| {
        resolve_login_surface_with(
            crate::agy_config::real_agy_bin_reprobe_miss,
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
    F: FnOnce() -> Option<PathBuf>,
    D: FnOnce() -> bool,
    L: FnOnce() -> Option<PathBuf>,
{
    if let Some(bin) = find_bin() {
        return LoginSurface::Terminal(bin);
    }
    if !desktop_installed() {
        return LoginSurface::Missing;
    }
    LoginSurface::Desktop(desktop_target())
}

pub struct AgyAccountState(pub Arc<AgyAccountManager>);

fn account_key(account_id: &str) -> QuotaSourceKey {
    QuotaSourceKey::account(QuotaAccountService::Agy, account_id)
}

/// 只读这个账号最近一次查到的额度（展示模型），不读钥匙串、不启动 `agy`。授权中心展示
/// 非当前登录账号的历史额度时用，从没查到过为 `None`。读的是额度仓库（`quota::last_known`，仓库
/// 自己落盘，重启后还在）。
#[tauri::command(rename_all = "camelCase")]
pub async fn agy_account_last_quota(
    app: tauri::AppHandle,
    account_id: String,
) -> Result<Option<QuotaPresentation>, String> {
    Ok(quota::last_known_view(&app, &account_key(&account_id)))
}

/// 收录 Antigravity 当前登录的账号（已收录的号就更新副本）。状态读取不自动收录没见过
/// 的号，在 agy 或桌面端登录后由用户在授权中心显式收录。
#[tauri::command]
pub async fn agy_account_import_current(
    state: tauri::State<'_, AgyAccountState>,
) -> Result<crate::commands::auth::ManagedAuthAccount, String> {
    let account = state.0.import_current().await.map_err(|e| e.to_string())?;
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

/// 要不要只给快照、不起 agy：指定的号不是 agy 当前登录的，或者网关在用（钥匙串里的登录
/// 没在用）。只有 agy 正在用的那个登录才实时查。
fn snapshot_only(gateway_in_use: bool, requested: Option<&str>, current: Option<&str>) -> bool {
    gateway_in_use || requested.is_some_and(|requested| current != Some(requested))
}

/// 这次查询会不会真的起 agy（起 agy 的查询要排队，只给快照的不用）。`current` 是刷新
/// 入口这一次读到的 agy 当前登录。
pub(crate) async fn agy_queries_live(account_id: Option<&str>, current: Option<&str>) -> bool {
    if !crate::services::agy_account::keychain::supported() {
        return true;
    }
    let gateway = crate::services::subscription_agy::gateway_in_use().await;
    !snapshot_only(gateway, account_id, current)
}

/// 一次 Antigravity 额度查询的结果。
pub(crate) struct AgyFetched {
    pub quota: AgyQuota,
    /// 这份结果是 agy 现在登着的这个号实时查到的；只给了快照、查询期间换了号、或平台
    /// 不能切号（不知道是哪个号）时为 `None`
    pub live_account: Option<String>,
}

/// 这次查询给出的额度。一次查询只有一个，随手就用掉，不为省体积多一次堆分配。
#[allow(clippy::large_enum_variant)]
pub(crate) enum AgyQuota {
    /// 刚问 agy 查到的
    Live(SubscriptionQuota),
    /// 这个号现在查不了（不是 agy 当前登录、网关在用、查询期间换了号）：给它最后一次查到
    /// 的。那份数据在额度仓库里，由调用方（`services::quota`）去取；不知道是哪个号时为
    /// `None`
    LastKnown { account_id: Option<String> },
}

impl AgyQuota {
    /// 「这个号现在查不了」时给界面的结果：`last` 是它最后一次查到的，没查到过就是
    /// 「没有凭据」（界面不显示）。
    pub(crate) fn last_known(last: Option<SubscriptionQuota>) -> SubscriptionQuota {
        last.unwrap_or_else(|| SubscriptionQuota::not_found(TOOL))
            .unavailable()
    }
}

/// Antigravity 官方登录的额度，只问 agy 自己的 `/usage`（不用 agy 的身份发请求）。
/// 不指定账号就是 agy 现在登着的号；指定的号不是 agy 当前登录、或者网关在用时，返回它最后
/// 一次查到的（[`AgyQuota::LastKnown`]，数据由调用方从额度仓库取）。查到的结果由统一刷新
/// 入口写进额度仓库（仓库落盘）。多久之内不重查由统一刷新入口决定，这里每次都真的查。`current` 是刷新入口这一次读到的 agy 当前登录（钥匙串不在这里再读一遍；
/// 查完之后那一次是为了发现查询期间换了号，必须重读）。
pub(crate) async fn fetch_agy_quota(
    manager: &AgyAccountManager,
    account_id: Option<&str>,
    current: Option<&str>,
) -> Result<AgyFetched, QuotaFetchError> {
    let live = crate::services::subscription_agy::get_agy_subscription_quota;
    if !crate::services::agy_account::keychain::supported() {
        return Ok(AgyFetched {
            quota: AgyQuota::Live(live().await?),
            live_account: None,
        });
    }
    let last_known = |account_id: Option<&str>| AgyQuota::LastKnown {
        account_id: account_id.map(str::to_string),
    };
    let gateway = crate::services::subscription_agy::gateway_in_use().await;
    if snapshot_only(gateway, account_id, current) {
        return Ok(AgyFetched {
            quota: last_known(account_id.or(current)),
            live_account: None,
        });
    }

    let quota = live().await?;
    let still_current = manager.current_account_id().await.as_deref() == current;
    Ok(settle_live_quota(quota, account_id, current, still_current))
}

/// 实时查到的这份结果归谁。`requested` 是指定要查的号，`current` 是查之前 agy 登着的号，
/// `still_current` 是查完再读一次、登着的还是不是它。
///
/// 查询要七八秒：期间在别处换了号，这份结果就不知道是谁的——不算哪个号的实时结果；指定了账号的改回它上一次查到的，没指定的原样给（它就是「agy 现在的额度」）。
fn settle_live_quota(
    quota: SubscriptionQuota,
    requested: Option<&str>,
    current: Option<&str>,
    still_current: bool,
) -> AgyFetched {
    if !still_current {
        return AgyFetched {
            quota: match requested {
                Some(requested) => AgyQuota::LastKnown {
                    account_id: Some(requested.to_string()),
                },
                None => AgyQuota::Live(quota),
            },
            live_account: None,
        };
    }
    AgyFetched {
        quota: AgyQuota::Live(quota),
        live_account: current.map(str::to_string),
    }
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
    let bin = tokio::task::spawn_blocking(crate::agy_config::real_agy_bin_fresh)
        .await
        .map_err(|e| format!("launch task join error: {e}"))?;
    open_terminal_with_bin(bin, exit_file).await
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
    use crate::services::subscription::CredentialStatus;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::{Duration, Instant};

    fn live_quota(success: bool) -> SubscriptionQuota {
        let mut quota = SubscriptionQuota::not_found(TOOL);
        quota.success = success;
        quota
    }

    /// 上游 `live_cache_uses_short_ttl_for_failures_and_skips_switched_results` 的第 3 步：
    /// 查询期间切了号——不算哪个号的实时结果，指定了账号的退回它上一次查到的。
    #[test]
    fn live_result_belongs_to_nobody_when_the_login_changed_during_the_query() {
        // 查询期间换了号，指定了账号：退回 alice 上一次查到的
        let switched = settle_live_quota(live_quota(true), Some("alice"), Some("alice"), false);
        assert_eq!(switched.live_account, None, "不算谁的实时结果");
        assert!(matches!(
            &switched.quota,
            AgyQuota::LastKnown { account_id } if account_id.as_deref() == Some("alice")
        ));

        // 查询期间换了号，没指定账号：结果原样给，但不归到哪个号
        let switched = settle_live_quota(live_quota(true), None, Some("alice"), false);
        assert_eq!(switched.live_account, None);
        assert!(matches!(&switched.quota, AgyQuota::Live(quota) if quota.success));

        // 还是这个号：两种问法都算它的实时结果
        for requested in [Some("alice"), None] {
            let settled = settle_live_quota(live_quota(true), requested, Some("alice"), true);
            assert_eq!(settled.live_account.as_deref(), Some("alice"));
            assert!(matches!(&settled.quota, AgyQuota::Live(quota) if quota.success));
        }

        // 没查到的仍是这个号的实时结果
        let failed = settle_live_quota(live_quota(false), Some("alice"), Some("alice"), true);
        assert_eq!(failed.live_account.as_deref(), Some("alice"));
        assert!(matches!(&failed.quota, AgyQuota::Live(quota) if !quota.success));

        // 登着的号没收录：不归到哪个号
        let unknown = settle_live_quota(live_quota(true), None, None, true);
        assert_eq!(unknown.live_account, None);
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
                crate::agy_config::cached_login_shell_agy_with(
                    &cache,
                    "/bin/zsh",
                    t0 + Duration::from_secs(5),
                    true,
                    |_| {
                        probes.fetch_add(1, Ordering::SeqCst);
                        None
                    },
                )
            },
            || true,
            || Some(desktop.clone()),
        );
        assert_eq!(desktop_fallback, LoginSurface::Desktop(Some(desktop)));
        assert_eq!(probes.load(Ordering::SeqCst), 2);

        let missing_fallback = resolve_login_surface_with(
            || {
                crate::agy_config::cached_login_shell_agy_with(
                    &cache,
                    "/bin/zsh",
                    t0 + Duration::from_secs(6),
                    true,
                    |_| {
                        probes.fetch_add(1, Ordering::SeqCst);
                        None
                    },
                )
            },
            || false,
            || None,
        );
        assert_eq!(missing_fallback, LoginSurface::Missing);
        assert_eq!(probes.load(Ordering::SeqCst), 3);

        // 2. 用户随后安装好 agy 并点击「添加账号」：即使仍在 60s miss TTL 内，仍绕过 miss 缓存重探并命中
        let added = resolve_login_surface_with(
            || {
                crate::agy_config::cached_login_shell_agy_with(
                    &cache,
                    "/bin/zsh",
                    t0 + Duration::from_secs(10),
                    true,
                    |_| {
                        probes.fetch_add(1, Ordering::SeqCst);
                        Some(agy.clone())
                    },
                )
            },
            || panic!("desktop status should not be checked once agy is found"),
            || panic!("desktop target should not be checked once agy is found"),
        );
        assert_eq!(added, LoginSurface::Terminal(agy.clone()));
        assert_eq!(probes.load(Ordering::SeqCst), 4);

        // 3. 已缓存有效路径时，再次点击「添加账号」直接零成本复用，不再触发 shell 探测
        let reused = resolve_login_surface_with(
            || {
                crate::agy_config::cached_login_shell_agy_with(
                    &cache,
                    "/bin/zsh",
                    t0 + Duration::from_secs(15),
                    true,
                    |_| {
                        probes.fetch_add(1, Ordering::SeqCst);
                        None
                    },
                )
            },
            || false,
            || None,
        );
        assert_eq!(reused, LoginSurface::Terminal(agy));
        assert_eq!(probes.load(Ordering::SeqCst), 4);
    }

    /// 上游 #10259 的 `agy_quota_with_gateway_flags_gateway_in_use_when_enterprise_gateway_is_active`：
    /// 网关在用时钥匙串里的登录没在用，当前号也只给它最后一次查到的（没查到过就是「现在查不了」，
    /// 不是「没有凭据」——界面不写「未检测到 agy，请重试」）。
    #[tokio::test]
    #[serial_test::serial]
    async fn gateway_in_use_answers_from_the_last_known_quota_without_starting_agy() {
        use crate::services::agy_account::keychain::{encode, AgyLoginStore};
        use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};

        struct StubLogin(std::sync::Mutex<Option<String>>);
        impl AgyLoginStore for StubLogin {
            fn read(&self) -> Result<Option<String>, AppError> {
                Ok(self.0.lock().unwrap().clone())
            }
            fn write(&self, value: &str) -> Result<(), AppError> {
                *self.0.lock().unwrap() = Some(value.to_string());
                Ok(())
            }
            fn delete(&self) -> Result<(), AppError> {
                *self.0.lock().unwrap() = None;
                Ok(())
            }
        }

        let _home = crate::test_support::TestHome::new();
        let store_dir = tempfile::tempdir().unwrap();
        let payload = URL_SAFE_NO_PAD.encode(
            serde_json::to_vec(&serde_json::json!({"sub": "alice", "email": "alice@example.com"}))
                .unwrap(),
        );
        let raw_cred = encode(&serde_json::json!({
            "token": {
                "access_token": "a1",
                "token_type": "Bearer",
                "refresh_token": "r1",
                "expiry": "2099-01-01T00:00:00Z",
                "expires_in": 3599
            },
            "auth_method": "consumer",
            "id_token": format!("e30.{payload}.sig")
        }))
        .unwrap();
        let login = Arc::new(StubLogin(std::sync::Mutex::new(Some(raw_cred))));
        let manager = AgyAccountManager::with_login_store(store_dir.path().to_path_buf(), login);
        manager.import_current().await.unwrap();

        let gateway_path = crate::agy_config::gateway_config_path();
        std::fs::create_dir_all(gateway_path.parent().unwrap()).unwrap();
        std::fs::write(
            &gateway_path,
            r#"{"gateway":{"enabled":true,"url":"https://relay.example","apiKey":"k"}}"#,
        )
        .unwrap();

        // 1. 网关在用：当前登着的号也不起 agy，只给它最后一次查到的
        let fetched = fetch_agy_quota(&manager, Some("alice"), Some("alice"))
            .await
            .unwrap();
        assert!(matches!(
            &fetched.quota,
            AgyQuota::LastKnown { account_id: Some(id) } if id == "alice"
        ));
        assert_eq!(fetched.live_account, None);
        assert!(!agy_queries_live(Some("alice"), Some("alice")).await);

        // 没查到过：标成「现在查不了」，和没找到 agy 的「没有凭据」分得开
        let no_snapshot = AgyQuota::last_known(None);
        assert!(matches!(
            no_snapshot.credential_status,
            CredentialStatus::NotFound
        ));
        assert_eq!(
            no_snapshot.failure_kind,
            Some(crate::services::quota::QuotaFailureKind::Unavailable)
        );

        // 2. 有历史快照：照常给那份数字，同样标着「现在查不了」
        let mut saved = live_quota(true);
        saved.tiers = vec![crate::services::subscription::QuotaTier {
            name: "agy_gemini_five_hour".into(),
            utilization: 35.0,
            resets_at: None,
            used_value_usd: None,
            max_value_usd: None,
        }];
        let with_snapshot = AgyQuota::last_known(Some(saved));
        assert!(with_snapshot.success);
        assert_eq!(with_snapshot.tiers[0].utilization, 35.0);
        assert_eq!(
            with_snapshot.failure_kind,
            Some(crate::services::quota::QuotaFailureKind::Unavailable)
        );

        // 3. 关闭网关后，非当前号照旧只给快照；当前号才实时查
        std::fs::write(&gateway_path, r#"{"gateway":{"enabled":false}}"#).unwrap();
        let other = fetch_agy_quota(&manager, Some("bob"), Some("alice"))
            .await
            .unwrap();
        assert!(matches!(
            &other.quota,
            AgyQuota::LastKnown { account_id: Some(id) } if id == "bob"
        ));
        assert!(agy_queries_live(Some("alice"), Some("alice")).await);
    }
}
