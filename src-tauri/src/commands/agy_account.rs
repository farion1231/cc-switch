//! Antigravity 官方账号的状态与专用命令（加号、切号走授权中心的通用 `auth_*` 命令）。

use std::future::Future;
use std::path::Path;
use std::sync::{Arc, LazyLock};
use std::time::{Duration, Instant};

use tokio::sync::Mutex;

use crate::services::agy_account::AgyAccountManager;
use crate::services::subscription::SubscriptionQuota;

const TOOL: &str = "agy";

/// 界面上的额度查询在这么短的时间里重复时，直接用上一次 `/usage` 的结果，免得同时起好几个 agy。
pub(crate) const QUOTA_REUSE_INTERACTIVE: Duration = Duration::from_secs(20);
/// 失败或未检测到 agy 的结果仅做短时复用，避免并发或托盘悬停反复拉起 agy，又不至于把失败卡太久。
const QUOTA_FAILURE_REUSE: Duration = Duration::from_secs(20);

pub struct AgyAccountState(pub Arc<AgyAccountManager>);

#[derive(Debug, Clone, PartialEq, Eq)]
enum LiveQueryScope {
    /// WSL 发行版里的 live `agy -p /usage`（不关联本机钥匙串账号）。
    Wsl,
    /// 本机钥匙串上的当前账号（`None` 表示尚未收录到授权中心）。
    Local(Option<String>),
}

/// 上一次 `/usage` 的结果：查的时候属于哪个运行环境/账号、什么时候查的。查询期间持锁，
/// 同时来的请求排队等这一次的结果，不另起 agy。
struct LiveQuery {
    scope: LiveQueryScope,
    at: Instant,
    quota: SubscriptionQuota,
}

static LAST_LIVE_QUERY: LazyLock<Mutex<Option<LiveQuery>>> = LazyLock::new(|| Mutex::new(None));

/// 切号后提醒用：在跑的 agy 还用旧账号，续期时可能把旧登录写回钥匙串。
#[tauri::command]
pub async fn agy_account_is_running() -> Result<bool, String> {
    tokio::task::spawn_blocking(crate::services::agy_account::agy_running)
        .await
        .map_err(|error| error.to_string())
}

/// 授权中心逐个账号、以及绑了账号的官方卡显示的剩余额度。agy 正登着这个号时问 agy 的
/// `/usage`；别的号返回切走前最后一次查到的（没查到过时为「没有凭据」，界面不显示）。
#[tauri::command(rename_all = "camelCase")]
pub async fn agy_account_quota(
    app: tauri::AppHandle,
    app_state: tauri::State<'_, crate::store::AppState>,
    account_id: String,
    state: tauri::State<'_, AgyAccountState>,
) -> Result<SubscriptionQuota, String> {
    let quota = agy_quota(&state.0, Some(&account_id), QUOTA_REUSE_INTERACTIVE).await?;
    remember_account_quota(&app, &app_state, account_id, &quota);
    Ok(quota)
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

/// 「添加账号」等待中「重新打开终端」：只再开一个终端，不重置这次登录。
#[tauri::command]
pub async fn agy_account_open_login_terminal() -> Result<(), String> {
    open_agy_login_terminal().await
}

/// 按账号查到的额度写进托盘的缓存（托盘逐个账号显示）。不能切号的平台查的是 agy 自己的
/// `/usage`，不是这个账号的，不写。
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
        .put_agy_account(account_id, quota.clone());
    crate::tray::schedule_tray_refresh(app);
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AgyQuotaRoute<'a> {
    /// 不能切号的平台：直接跑 CLI `/usage`，不碰钥匙串管理器。
    CliUsage,
    /// Windows 且配置为 WSL 运行，官方卡查当前登录（`account_id: None`）：
    /// 走 WSL `/usage` 并独立复用缓存，绝不读写 Windows 钥匙串账号记录。
    WslCliUsage,
    /// Windows 且配置为 WSL 运行，授权中心/托盘显式查本机钥匙串账号：
    /// 仅在它是本机当前号时跑本机 `agy -p /usage`（绝不走 WSL），否则读它上次记录。
    LocalAccountOnly(&'a str),
    /// 本地运行（非 WSL）：沿用本机钥匙串账号状态与 `/usage` 查询。
    LocalManaged(Option<&'a str>),
}

fn agy_quota_route<'a>(
    keychain_supported: bool,
    runs_in_wsl: bool,
    account_id: Option<&'a str>,
) -> AgyQuotaRoute<'a> {
    if !keychain_supported {
        return AgyQuotaRoute::CliUsage;
    }
    if runs_in_wsl {
        return match account_id {
            Some(account_id) => AgyQuotaRoute::LocalAccountOnly(account_id),
            None => AgyQuotaRoute::WslCliUsage,
        };
    }
    AgyQuotaRoute::LocalManaged(account_id)
}

/// Antigravity 官方登录的额度，只问 agy 自己的 `/usage`（不用 agy 的身份发请求）。
/// 不指定账号就是 agy 现在登着的号；指定的号不是 agy 当前登录时，返回它最后一次查到的。
/// `reuse` 内查过同一个号就不再起 agy。查成功的结果按账号记下。
///
/// Windows 指向 WSL 目录时：官方卡（`account_id: None`）查 WSL 里的 `agy -p /usage`，
/// 不读写本机钥匙串账号；授权中心/托盘显式传 `account_id` 时仍查本机钥匙串账号与本机 `agy`。
pub(crate) async fn agy_quota(
    manager: &AgyAccountManager,
    account_id: Option<&str>,
    reuse: Duration,
) -> Result<SubscriptionQuota, String> {
    let route = agy_quota_route(
        crate::services::agy_account::keychain::supported(),
        crate::commands::tool_runs_in_wsl(TOOL),
        account_id,
    );
    let (target_account_id, force_local_cli) = match route {
        AgyQuotaRoute::CliUsage => {
            return crate::services::subscription_agy::get_agy_subscription_quota().await;
        }
        AgyQuotaRoute::WslCliUsage => {
            let outcome = query_live_with_cache(
                &LAST_LIVE_QUERY,
                LiveQueryScope::Wsl,
                reuse,
                crate::services::subscription_agy::get_agy_subscription_quota,
                || async { true },
            )
            .await?;
            return Ok(outcome.quota);
        }
        AgyQuotaRoute::LocalAccountOnly(account_id) => (Some(account_id), true),
        AgyQuotaRoute::LocalManaged(account_id) => (account_id, false),
    };

    let current = manager.current_account_id().await;
    if let Some(account_id) = target_account_id {
        if current.as_deref() != Some(account_id) {
            return Ok(manager
                .last_quota(account_id)
                .await
                .unwrap_or_else(|| SubscriptionQuota::not_found(TOOL)));
        }
    }

    let outcome = query_live_with_cache(
        &LAST_LIVE_QUERY,
        LiveQueryScope::Local(current.clone()),
        reuse,
        || async {
            if force_local_cli {
                crate::services::subscription_agy::get_local_agy_subscription_quota().await
            } else {
                crate::services::subscription_agy::get_agy_subscription_quota().await
            }
        },
        || async { manager.current_account_id().await == current },
    )
    .await?;
    if !outcome.still_current {
        // 查询期间已切到别的号：这份实时结果不能归到指定账号上，改回它已保存的上次快照
        if let Some(account_id) = target_account_id {
            return Ok(manager
                .last_quota(account_id)
                .await
                .unwrap_or_else(|| SubscriptionQuota::not_found(TOOL)));
        }
    }
    if outcome.should_record {
        if let Some(account_id) = current.as_deref() {
            manager.record_quota(account_id, &outcome.quota).await;
        }
    }
    Ok(outcome.quota)
}

struct LiveQueryResult {
    quota: SubscriptionQuota,
    should_record: bool,
    still_current: bool,
}

async fn query_live_with_cache<F, Fut, C, CFut>(
    cache: &Mutex<Option<LiveQuery>>,
    scope: LiveQueryScope,
    reuse: Duration,
    fetch: F,
    is_still_current: C,
) -> Result<LiveQueryResult, String>
where
    F: FnOnce() -> Fut,
    Fut: Future<Output = Result<SubscriptionQuota, String>>,
    C: FnOnce() -> CFut,
    CFut: Future<Output = bool>,
{
    let mut last = cache.lock().await;
    if let Some(query) = last.as_ref() {
        let effective_reuse = if query.quota.success {
            reuse
        } else {
            reuse.min(QUOTA_FAILURE_REUSE)
        };
        if query.scope == scope && query.at.elapsed() < effective_reuse {
            return Ok(LiveQueryResult {
                quota: query.quota.clone(),
                should_record: false,
                still_current: true,
            });
        }
    }
    let quota = fetch().await?;
    // 查询要七八秒：期间在别处换了号，这份结果就不知道是谁的，不记到任何账号上
    let still_current = is_still_current().await;
    let should_record = still_current && quota.success;
    if still_current {
        *last = Some(LiveQuery {
            scope,
            at: Instant::now(),
            quota: quota.clone(),
        });
    }
    Ok(LiveQueryResult {
        quota,
        should_record,
        still_current,
    })
}

/// 终端里跑的命令：agy 没登录时会直接进登录界面；已登录时用户在里面 `/logout` 再 `/login`。
/// 去掉 GUI 进程环境里可能残留的 Key，免得 agy 改走 Key 模式。
#[cfg_attr(not(windows), allow(dead_code))]
fn format_windows_login_command(bin: Option<&Path>) -> String {
    // `.bat` 以 UTF-8 写入且不切代码页，cmd 按控制台代码页（如 CP936）解码会弄乱非 ASCII 路径（#8034）；
    // 非 ASCII 路径或未定位到二进制时改经纯 ASCII 的 `%LOCALAPPDATA%\agy\bin` 补齐 PATH 后调裸 `agy`。
    let invocation =
        match bin.and_then(|path| path.to_str().filter(|s| s.is_ascii()).map(|s| (path, s))) {
            Some((path, ascii)) => {
                let is_batch = path
                    .extension()
                    .and_then(|ext| ext.to_str())
                    .is_some_and(|ext| {
                        ext.eq_ignore_ascii_case("cmd") || ext.eq_ignore_ascii_case("bat")
                    });
                if is_batch {
                    // `.bat` 启动器自身和 `call` 都会展开一次 `%`，需要翻倍保留字面 `%`
                    let escaped = ascii.replace('%', "%%%%");
                    format!("call \"{escaped}\"")
                } else {
                    let escaped = ascii.replace('%', "%%");
                    format!("\"{escaped}\"")
                }
            }
            None => format!("set \"PATH=%LOCALAPPDATA%\\agy\\bin;%PATH%\" & {TOOL}"),
        };
    format!("set \"GEMINI_API_KEY=\" & set \"GOOGLE_GEMINI_BASE_URL=\" & {invocation}")
}

#[cfg_attr(windows, allow(dead_code))]
fn format_unix_login_command(bin: Option<&Path>) -> String {
    let invocation = match bin {
        Some(path) => {
            let escaped = path.to_string_lossy().replace('\'', "'\\''");
            format!("'{escaped}'")
        }
        None => TOOL.to_string(),
    };
    format!("env -u GEMINI_API_KEY -u GOOGLE_GEMINI_BASE_URL {invocation}")
}

fn login_command_for(bin: Option<&Path>) -> String {
    if cfg!(target_os = "windows") {
        format_windows_login_command(bin)
    } else {
        format_unix_login_command(bin)
    }
}

/// 打开用户首选终端运行 `agy`，让用户在 agy 自己的界面里登录要添加的账号。
pub(crate) async fn open_agy_login_terminal() -> Result<(), String> {
    tokio::task::spawn_blocking(|| {
        let bin = crate::agy_config::real_agy_bin();
        let command = login_command_for(bin.as_deref());
        crate::commands::terminal_launch::launch_terminal_running(&command, "agy_login")
    })
    .await
    .map_err(|e| format!("launch task join error: {e}"))?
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

    #[tokio::test]
    async fn live_cache_uses_short_ttl_for_failures_and_skips_switched_results() {
        let cache = Mutex::new(None);
        let calls = AtomicUsize::new(0);
        let tray_reuse = Duration::from_secs(300);
        let alice = || LiveQueryScope::Local(Some("alice".to_string()));

        // 1. 失败在短 TTL（20s）内复用，防止并发/托盘反复拉起 agy
        let first = query_live_with_cache(
            &cache,
            alice(),
            tray_reuse,
            || async {
                calls.fetch_add(1, Ordering::SeqCst);
                Ok(SubscriptionQuota::not_found(TOOL))
            },
            || async { true },
        )
        .await
        .unwrap();
        assert!(!first.quota.success);
        assert!(!first.should_record);
        assert!(first.still_current);
        assert_eq!(calls.load(Ordering::SeqCst), 1);

        let cached_fail = query_live_with_cache(
            &cache,
            alice(),
            tray_reuse,
            || async {
                calls.fetch_add(1, Ordering::SeqCst);
                Ok(ok_quota(50.0))
            },
            || async { true },
        )
        .await
        .unwrap();
        assert!(!cached_fail.quota.success);
        assert!(!cached_fail.should_record);
        assert!(cached_fail.still_current);
        assert_eq!(calls.load(Ordering::SeqCst), 1);

        // 2. 超过 20s 后失败过期（即使 tray_reuse = 300s），重新触发查询
        cache.lock().await.as_mut().unwrap().at = Instant::now() - Duration::from_secs(25);
        let retried_fail = query_live_with_cache(
            &cache,
            alice(),
            tray_reuse,
            || async {
                calls.fetch_add(1, Ordering::SeqCst);
                Ok(SubscriptionQuota::error(
                    TOOL,
                    CredentialStatus::Valid,
                    "failed".into(),
                ))
            },
            || async { true },
        )
        .await
        .unwrap();
        assert!(!retried_fail.quota.success);
        assert!(!retried_fail.should_record);
        assert!(retried_fail.still_current);
        assert_eq!(calls.load(Ordering::SeqCst), 2);

        // 3. 查询期间切号：不覆盖缓存、不记录，并标记 still_current = false 供调用方回退 last_quota
        cache.lock().await.as_mut().unwrap().at = Instant::now() - Duration::from_secs(25);
        let switched = query_live_with_cache(
            &cache,
            alice(),
            tray_reuse,
            || async {
                calls.fetch_add(1, Ordering::SeqCst);
                Ok(ok_quota(12.0))
            },
            || async { false },
        )
        .await
        .unwrap();
        assert!(!switched.should_record);
        assert!(!switched.still_current);
        assert_eq!(calls.load(Ordering::SeqCst), 3);
        assert!(!cache.lock().await.as_ref().unwrap().quota.success);

        // 4. 同一账号查询成功写入缓存，25s 后在 300s 复用窗口内仍命中
        cache.lock().await.as_mut().unwrap().at = Instant::now() - Duration::from_secs(25);
        let ok = query_live_with_cache(
            &cache,
            alice(),
            tray_reuse,
            || async {
                calls.fetch_add(1, Ordering::SeqCst);
                Ok(ok_quota(35.0))
            },
            || async { true },
        )
        .await
        .unwrap();
        assert!(ok.quota.success);
        assert!(ok.should_record);
        assert!(ok.still_current);
        assert_eq!(calls.load(Ordering::SeqCst), 4);

        cache.lock().await.as_mut().unwrap().at = Instant::now() - Duration::from_secs(25);
        let cached = query_live_with_cache(
            &cache,
            alice(),
            tray_reuse,
            || async {
                calls.fetch_add(1, Ordering::SeqCst);
                Ok(ok_quota(99.0))
            },
            || async { true },
        )
        .await
        .unwrap();
        assert_eq!(cached.quota.tiers[0].utilization, 35.0);
        assert!(!cached.should_record);
        assert!(cached.still_current);
        assert_eq!(calls.load(Ordering::SeqCst), 4);

        // 5. WSL 作用域与本机钥匙串作用域互不复用
        let wsl = query_live_with_cache(
            &cache,
            LiveQueryScope::Wsl,
            tray_reuse,
            || async {
                calls.fetch_add(1, Ordering::SeqCst);
                Ok(ok_quota(60.0))
            },
            || async { true },
        )
        .await
        .unwrap();
        assert_eq!(wsl.quota.tiers[0].utilization, 60.0);
        assert_eq!(calls.load(Ordering::SeqCst), 5);
    }

    #[test]
    fn login_command_resolves_binary_path_and_escapes_special_chars() {
        assert_eq!(
            format_windows_login_command(None),
            r#"set "GEMINI_API_KEY=" & set "GOOGLE_GEMINI_BASE_URL=" & set "PATH=%LOCALAPPDATA%\agy\bin;%PATH%" & agy"#
        );
        // 非 ASCII 路径（如中文 Windows 用户名）不写进 UTF-8 `.bat`，退回纯 ASCII 补齐 PATH（#8034）
        let non_ascii = format_windows_login_command(Some(Path::new(
            r"C:\Users\林增文\AppData\Local\agy\bin\agy.exe",
        )));
        assert!(non_ascii.is_ascii());
        assert_eq!(
            non_ascii,
            r#"set "GEMINI_API_KEY=" & set "GOOGLE_GEMINI_BASE_URL=" & set "PATH=%LOCALAPPDATA%\agy\bin;%PATH%" & agy"#
        );
        assert_eq!(
            format_windows_login_command(Some(Path::new(
                r"C:\Users\My %User%\AppData\Local\agy\bin\agy.exe"
            ))),
            r#"set "GEMINI_API_KEY=" & set "GOOGLE_GEMINI_BASE_URL=" & "C:\Users\My %%User%%\AppData\Local\agy\bin\agy.exe""#
        );
        assert_eq!(
            format_windows_login_command(Some(Path::new(r"C:\Users\My %User%\bin\agy.cmd"))),
            r#"set "GEMINI_API_KEY=" & set "GOOGLE_GEMINI_BASE_URL=" & call "C:\Users\My %%%%User%%%%\bin\agy.cmd""#
        );

        assert_eq!(
            format_unix_login_command(None),
            "env -u GEMINI_API_KEY -u GOOGLE_GEMINI_BASE_URL agy"
        );
        assert_eq!(
            format_unix_login_command(Some(Path::new("/Users/o'neil/.local/bin/agy"))),
            "env -u GEMINI_API_KEY -u GOOGLE_GEMINI_BASE_URL '/Users/o'\\''neil/.local/bin/agy'"
        );
    }

    #[test]
    fn agy_quota_route_uses_wsl_cli_for_live_cards_while_preserving_auth_center_queries() {
        // Windows + WSL: live/provider-card quota routes to WSL `/usage` without touching
        // the Windows keychain account manager, while Auth Center / Tray queries stay local.
        assert_eq!(
            agy_quota_route(true, true, None),
            AgyQuotaRoute::WslCliUsage
        );
        assert_eq!(
            agy_quota_route(true, true, Some("win-acct-a")),
            AgyQuotaRoute::LocalAccountOnly("win-acct-a")
        );

        // Local Windows / macOS / Linux with keychain support.
        assert_eq!(
            agy_quota_route(true, false, None),
            AgyQuotaRoute::LocalManaged(None)
        );
        assert_eq!(
            agy_quota_route(true, false, Some("acct-a")),
            AgyQuotaRoute::LocalManaged(Some("acct-a"))
        );

        // Platform without keychain support always falls back to CLI `/usage`.
        assert_eq!(agy_quota_route(false, false, None), AgyQuotaRoute::CliUsage);
        assert_eq!(
            agy_quota_route(false, false, Some("acct-a")),
            AgyQuotaRoute::CliUsage
        );
    }
}
