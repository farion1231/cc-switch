use tauri::State;

use crate::app_config::AppType;
use crate::commands::agy_account::{AgyAccountState, LoginSurface};
use crate::commands::claude_account::ClaudeAccountState;
use crate::commands::codebuddy_account::CodebuddyAccountState;
use crate::commands::codex_oauth::CodexOAuthState;
use crate::commands::copilot::CopilotAuthState;
use crate::commands::workbuddy_account::{run_workbuddy, WorkBuddyAccountState};
use crate::commands::xai_oauth::XaiOAuthState;
use crate::error::AppError;
use crate::proxy::providers::codex_oauth_auth::CodexOAuthError;
use crate::proxy::providers::copilot_auth::{
    CopilotAuthError, GitHubAccount, GitHubDeviceCodeResponse,
};
use crate::proxy::providers::xai_oauth_auth::{XaiOAuthAccount, XaiOAuthError};
use crate::services::agy_account::AgyAccount;
use crate::services::claude_account::ClaudeAccount;
use crate::services::codebuddy_account::CodebuddyAccount;
use crate::services::workbuddy_account::WorkBuddyAccount;
use crate::store::AppState;

const AUTH_PROVIDER_GITHUB_COPILOT: &str = "github_copilot";
const AUTH_PROVIDER_CODEX_OAUTH: &str = "codex_oauth";
const AUTH_PROVIDER_XAI_OAUTH: &str = "xai_oauth";
const AUTH_PROVIDER_AGY_OAUTH: &str = "agy_oauth";
const AUTH_PROVIDER_WORKBUDDY_ACCOUNT: &str = "workbuddy_account";
const AUTH_PROVIDER_CODEBUDDY_OAUTH: &str = "codebuddy_oauth";
const AUTH_PROVIDER_CLAUDE_OFFICIAL: &str = "claude_official";

#[derive(Debug, Clone, serde::Serialize)]
pub struct ManagedAuthAccount {
    pub id: String,
    pub provider: String,
    pub login: String,
    pub avatar_url: Option<String>,
    pub authenticated_at: i64,
    pub is_default: bool,
    pub github_domain: String,
    /// Codex 专用：旧账号缺少写入原生 Codex auth.json 所需的 id_token。
    pub reauth_required: bool,
    /// xAI 专用：refresh token 已失效，账号不可再用于请求。
    pub requires_reauth: bool,
    /// WorkBuddy 专用：版型 / 套餐（明文画像的 `editionType`），没有时退回账号类型（`account.type`）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub account_kind: Option<String>,
    /// Claude 官方专用：不在 Claude Code 默认登录里的账号，登录约什么时候过期（毫秒）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub login_expires_at: Option<i64>,
    /// Claude 官方专用：套餐（`pro` / `max` / `team` / `enterprise`）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub plan: Option<String>,
    /// Claude 官方专用：凭据里的 `rateLimitTier`，区分 Max 5x / 20x
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rate_limit_tier: Option<String>,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct ManagedAuthStatus {
    pub provider: String,
    pub authenticated: bool,
    pub default_account_id: Option<String>,
    pub migration_error: Option<String>,
    pub accounts: Vec<ManagedAuthAccount>,
    /// agy-only：钥匙串里现在的登录还没收录进账号表，这里给出它的显示名，界面凭它
    /// 提示用户点「收录当前账号」（状态读取不自动收录，见 agy_account 模块文档）。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub uncollected_login: Option<String>,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct ManagedAuthDeviceCodeResponse {
    pub provider: String,
    pub device_code: String,
    pub user_code: String,
    pub verification_uri: String,
    pub expires_in: u64,
    pub interval: u64,
    /// 登录页已经由 CLI 自己在浏览器里打开了（Claude 官方账号在 Windows 上），窗口不要再开
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub browser_opened: bool,
    /// agy 专用：这次登录的入口——`terminal`（终端里跑 agy）或 `desktop`（Antigravity 桌面端
    /// 登录）。前端按它切换提示文案和「重新打开」按钮。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub login_surface: Option<String>,
}

fn ensure_auth_provider(auth_provider: &str) -> Result<&'static str, String> {
    match auth_provider {
        AUTH_PROVIDER_GITHUB_COPILOT => Ok(AUTH_PROVIDER_GITHUB_COPILOT),
        AUTH_PROVIDER_CODEX_OAUTH => Ok(AUTH_PROVIDER_CODEX_OAUTH),
        AUTH_PROVIDER_XAI_OAUTH => Ok(AUTH_PROVIDER_XAI_OAUTH),
        AUTH_PROVIDER_AGY_OAUTH => Ok(AUTH_PROVIDER_AGY_OAUTH),
        AUTH_PROVIDER_WORKBUDDY_ACCOUNT => Ok(AUTH_PROVIDER_WORKBUDDY_ACCOUNT),
        AUTH_PROVIDER_CODEBUDDY_OAUTH => Ok(AUTH_PROVIDER_CODEBUDDY_OAUTH),
        AUTH_PROVIDER_CLAUDE_OFFICIAL => Ok(AUTH_PROVIDER_CLAUDE_OFFICIAL),
        _ => Err(format!("Unsupported auth provider: {auth_provider}")),
    }
}

fn map_account(
    provider: &str,
    account: GitHubAccount,
    default_account_id: Option<&str>,
) -> ManagedAuthAccount {
    ManagedAuthAccount {
        is_default: default_account_id == Some(account.id.as_str()),
        reauth_required: account.reauth_required,
        requires_reauth: false,
        login_expires_at: None,
        plan: None,
        rate_limit_tier: None,
        id: account.id,
        provider: provider.to_string(),
        login: account.login,
        avatar_url: account.avatar_url,
        authenticated_at: account.authenticated_at,
        github_domain: account.github_domain,
        account_kind: None,
    }
}

fn map_xai_account(
    account: XaiOAuthAccount,
    default_account_id: Option<&str>,
) -> ManagedAuthAccount {
    ManagedAuthAccount {
        is_default: default_account_id == Some(account.id.as_str()),
        id: account.id,
        provider: AUTH_PROVIDER_XAI_OAUTH.to_string(),
        login: account.login,
        avatar_url: account.avatar_url,
        authenticated_at: account.authenticated_at,
        github_domain: account.github_domain,
        reauth_required: false,
        requires_reauth: account.requires_reauth,
        account_kind: None,
        login_expires_at: None,
        plan: None,
        rate_limit_tier: None,
    }
}

pub(crate) fn map_agy_account(
    account: AgyAccount,
    current_account_id: Option<&str>,
) -> ManagedAuthAccount {
    ManagedAuthAccount {
        is_default: current_account_id == Some(account.id.as_str()),
        login: account.label(),
        avatar_url: account.picture,
        authenticated_at: account.authenticated_at,
        github_domain: "google.com".to_string(),
        reauth_required: false,
        requires_reauth: account.requires_reauth,
        login_expires_at: None,
        plan: None,
        rate_limit_tier: None,
        provider: AUTH_PROVIDER_AGY_OAUTH.to_string(),
        id: account.id,
        account_kind: None,
    }
}

/// WorkBuddy 的「默认」是桌面端现在登着的那个号；明文刷新期限已过的标成需要重新登录。
pub(crate) fn map_workbuddy_account(
    account: WorkBuddyAccount,
    current_account_id: Option<&str>,
) -> ManagedAuthAccount {
    ManagedAuthAccount {
        is_default: current_account_id == Some(account.id.as_str()),
        login: account.label(),
        avatar_url: None,
        authenticated_at: account.added_at,
        github_domain: "workbuddy".to_string(),
        reauth_required: false,
        requires_reauth: account.expired,
        provider: AUTH_PROVIDER_WORKBUDDY_ACCOUNT.to_string(),
        // 优先显示版型 / 套餐（editionType，如 free / pro），没有时退回账号类型（personal 等）。
        // 两者都是 WorkBuddy 明文字段，前端按已知 code 本地化、未知 code 原样显示。
        account_kind: account.plan.or(account.kind),
        login_expires_at: None,
        plan: None,
        rate_limit_tier: None,
        id: account.id,
    }
}

/// CodeBuddy 账号：`github_domain` 放 `auth.domain`（国内版 / 国际版），`requires_reauth` 表示
/// refresh token 已过期。
pub(crate) fn map_codebuddy_account(
    account: CodebuddyAccount,
    current_account_id: Option<&str>,
) -> ManagedAuthAccount {
    ManagedAuthAccount {
        is_default: current_account_id == Some(account.id.as_str()),
        login: account.label(),
        avatar_url: None,
        authenticated_at: account.authenticated_at,
        github_domain: account.domain.clone().unwrap_or_default(),
        reauth_required: false,
        requires_reauth: account.expired,
        login_expires_at: None,
        plan: None,
        rate_limit_tier: None,
        account_kind: None,
        provider: AUTH_PROVIDER_CODEBUDDY_OAUTH.to_string(),
        id: account.id,
    }
}

/// Claude 官方账号没有「默认账号」：用哪个号由绑定它的官方卡决定。
fn map_claude_account(account: ClaudeAccount) -> ManagedAuthAccount {
    ManagedAuthAccount {
        is_default: false,
        login: account.label(),
        avatar_url: None,
        authenticated_at: account.authenticated_at,
        github_domain: "claude.ai".to_string(),
        reauth_required: false,
        requires_reauth: account.requires_reauth,
        login_expires_at: account.login_expires_at,
        plan: account.plan.clone(),
        rate_limit_tier: account.rate_limit_tier.clone(),
        provider: AUTH_PROVIDER_CLAUDE_OFFICIAL.to_string(),
        account_kind: None,
        id: account.id,
    }
}

fn workbuddy_login_unsupported() -> String {
    "WorkBuddy accounts are added from the desktop app's current sign-in".to_string()
}

fn map_device_code_response(
    provider: &str,
    response: GitHubDeviceCodeResponse,
) -> ManagedAuthDeviceCodeResponse {
    ManagedAuthDeviceCodeResponse {
        provider: provider.to_string(),
        device_code: response.device_code,
        user_code: response.user_code,
        verification_uri: response.verification_uri,
        expires_in: response.expires_in,
        interval: response.interval,
        browser_opened: false,
        login_surface: None,
    }
}

#[allow(clippy::too_many_arguments)]
#[tauri::command(rename_all = "camelCase")]
pub async fn auth_start_login(
    auth_provider: String,
    github_domain: Option<String>,
    target_account_id: Option<String>,
    login_method: Option<String>,
    copilot_state: State<'_, CopilotAuthState>,
    codex_state: State<'_, CodexOAuthState>,
    xai_state: State<'_, XaiOAuthState>,
    agy_state: State<'_, AgyAccountState>,
    codebuddy_state: State<'_, CodebuddyAccountState>,
    claude_state: State<'_, ClaudeAccountState>,
) -> Result<ManagedAuthDeviceCodeResponse, String> {
    let auth_provider = ensure_auth_provider(&auth_provider)?;
    let browser_login = match login_method.as_deref().unwrap_or("device_code") {
        "device_code" => false,
        "browser" if auth_provider == AUTH_PROVIDER_CODEX_OAUTH => true,
        // Claude 官方账号：只给链接、不打开浏览器（授权中心关了自动打开，用户自己选浏览器）
        "copy_link" if auth_provider == AUTH_PROVIDER_CLAUDE_OFFICIAL => false,
        _ => return Err("Unsupported login method for this auth provider".into()),
    };
    let copy_link = login_method.as_deref() == Some("copy_link");
    match auth_provider {
        AUTH_PROVIDER_GITHUB_COPILOT => {
            if target_account_id.is_some() {
                return Err("Targeted re-authentication is only supported for Codex OAuth".into());
            }
            let auth_manager = copilot_state.0.read().await;
            let response = auth_manager
                .start_device_flow(github_domain.as_deref())
                .await
                .map_err(|e| e.to_string())?;
            Ok(map_device_code_response(auth_provider, response))
        }
        AUTH_PROVIDER_CODEX_OAUTH => {
            let auth_manager = &codex_state.0;
            let response = if browser_login {
                auth_manager
                    .start_browser_flow(target_account_id.as_deref())
                    .await
            } else {
                auth_manager
                    .start_device_flow(target_account_id.as_deref())
                    .await
            }
            .map_err(|e| e.to_string())?;
            Ok(map_device_code_response(auth_provider, response))
        }
        AUTH_PROVIDER_XAI_OAUTH => {
            if target_account_id.is_some() {
                return Err("Targeted re-authentication is only supported for Codex OAuth".into());
            }
            let auth_manager = xai_state.0.read().await;
            let response = auth_manager
                .start_device_flow()
                .await
                .map_err(|e| e.to_string())?;
            Ok(map_device_code_response(auth_provider, response))
        }
        // 在 agy 里登录：找到 agy 就打开终端跑 `agy`，钥匙串里的登录换了就收录（不用 agy 的
        // OAuth 客户端）；没装 agy 但装了桌面端时，登录交给 Antigravity 桌面端自己完成（桌面端
        // Sign in 与 CLI 共用同一把钥匙串），这里只观察收录；桌面端已有没收录过的登录时直接
        // 收录，不用重新登。重新登录也是这样：同一个号登录后
        // 按账号覆盖旧副本，所以不需要 target_account_id。既没有用户码也没有授权页，device_code
        // 放这次登录的 id。
        AUTH_PROVIDER_AGY_OAUTH => {
            match crate::commands::agy_account::resolve_login_surface().await {
                LoginSurface::Terminal(bin) => {
                    let start = agy_state.0.start_login().await?;
                    if let Err(error) =
                        crate::commands::agy_account::open_terminal_with_bin(
                            Some(bin),
                            start.exit_status_file.clone(),
                        )
                        .await
                    {
                        agy_state.0.cancel_login(&start.flow_id).await;
                        return Err(error);
                    }
                    Ok(ManagedAuthDeviceCodeResponse {
                        provider: auth_provider.to_string(),
                        device_code: start.flow_id,
                        user_code: String::new(),
                        verification_uri: String::new(),
                        expires_in: start.expires_in,
                        interval: 2,
                        browser_opened: false,
                        login_surface: Some(crate::commands::agy_account::LOGIN_SURFACE_TERMINAL.into()),
                    })
                }
                LoginSurface::Desktop(launchable) => {
                    let start = agy_state.0.start_login_desktop().await?;
                    // 钥匙串里已经是没收录过的登录：第一次轮询就直接收录，不用打开桌面端
                    if !start.already_signed_in {
                        // 打开失败不取消：用户手动打开桌面端也能完成这次登录
                        if let Err(error) =
                            crate::commands::agy_account::open_desktop_with_target(launchable)
                                .await
                        {
                            log::warn!("[AgyAccount] 自动打开 Antigravity 桌面端失败: {error}");
                        }
                    }
                    Ok(ManagedAuthDeviceCodeResponse {
                        provider: auth_provider.to_string(),
                        device_code: start.flow_id,
                        user_code: String::new(),
                        verification_uri: String::new(),
                        expires_in: start.expires_in,
                        interval: 2,
                        browser_opened: false,
                        login_surface: Some(crate::commands::agy_account::LOGIN_SURFACE_DESKTOP.into()),
                    })
                }
                LoginSurface::Missing => Err(AppError::localized(
                    "agy.account.login_surface_missing",
                    "未找到 Antigravity CLI（agy），也没有检测到 Antigravity 桌面端。请先安装其中一个，再点「添加账号」。",
                    "No Antigravity CLI (agy) was found and no Antigravity desktop install was detected. Install either one and try again.",
                )
                .to_string()),
            }
        }
        // 同上：在新账号目录里跑 `claude auth login`，授权页地址是它要打开的那个
        AUTH_PROVIDER_CLAUDE_OFFICIAL => {
            if target_account_id.is_some() {
                return Err("Targeted re-authentication is only supported for Codex OAuth".into());
            }
            let start = claude_state.0.start_login(!copy_link).await?;
            Ok(ManagedAuthDeviceCodeResponse {
                provider: auth_provider.to_string(),
                device_code: start.flow_id,
                user_code: String::new(),
                verification_uri: start.auth_url,
                expires_in: start.expires_in,
                interval: 1,
                browser_opened: start.browser_opened,
                login_surface: None,
            })
        }
        AUTH_PROVIDER_WORKBUDDY_ACCOUNT => Err(workbuddy_login_unsupported()),
        // 终端登录：打开终端跑 `codebuddy`，凭据文件变了就收录。已经登着号时先写登出标记，
        // CLI 才会直接进登录界面（见 `CodebuddyAccountManager::start_login`）。
        // 既没有用户码也没有授权页，device_code 放这次登录的 id。
        AUTH_PROVIDER_CODEBUDDY_OAUTH => {
            // 重新登录就是普通的终端登录：收录时按 uid + 站点覆盖旧副本，
            // 所以 target_account_id 不需要单独处理。
            let start = codebuddy_state
                .0
                .start_login()
                .await
                .map_err(|e| e.to_string())?;
            if let Err(error) =
                crate::commands::codebuddy_account::open_codebuddy_login_terminal().await
            {
                // 终端没打开：把刚写的登出标记收回去，原来的登录不受影响
                if let Err(restore) = codebuddy_state.0.cancel_login(&start.flow_id).await {
                    log::warn!("[CodebuddyAccount] 终端打开失败后恢复原登录失败: {restore}");
                }
                return Err(error);
            }
            Ok(ManagedAuthDeviceCodeResponse {
                provider: auth_provider.to_string(),
                device_code: start.flow_id,
                user_code: String::new(),
                verification_uri: String::new(),
                expires_in: start.expires_in,
                interval: 2,
                browser_opened: false,
                login_surface: None,
            })
        }
        _ => unreachable!(),
    }
}

#[allow(clippy::too_many_arguments)]
#[tauri::command(rename_all = "camelCase")]
pub async fn auth_poll_for_account(
    app: tauri::AppHandle,
    auth_provider: String,
    device_code: String,
    github_domain: Option<String>,
    app_state: State<'_, AppState>,
    copilot_state: State<'_, CopilotAuthState>,
    codex_state: State<'_, CodexOAuthState>,
    xai_state: State<'_, XaiOAuthState>,
    agy_state: State<'_, AgyAccountState>,
    codebuddy_state: State<'_, CodebuddyAccountState>,
    claude_state: State<'_, ClaudeAccountState>,
) -> Result<Option<ManagedAuthAccount>, String> {
    let auth_provider = ensure_auth_provider(&auth_provider)?;
    let result = match auth_provider {
        AUTH_PROVIDER_GITHUB_COPILOT => {
            let auth_manager = copilot_state.0.write().await;
            match auth_manager
                .poll_for_token(&device_code, github_domain.as_deref())
                .await
            {
                Ok(account) => {
                    let default_account_id = auth_manager.get_status().await.default_account_id;
                    Ok(account.map(|account| {
                        map_account(auth_provider, account, default_account_id.as_deref())
                    }))
                }
                Err(CopilotAuthError::AuthorizationPending) => Ok(None),
                Err(e) => Err(e.to_string()),
            }
        }
        AUTH_PROVIDER_CODEX_OAUTH => {
            let auth_manager = &codex_state.0;
            match auth_manager
                .poll_for_token(&device_code, || async {
                    app_state
                        .proxy_service
                        .lock_switch_for_app(AppType::Codex.as_str())
                        .await
                })
                .await
            {
                Ok(account) => {
                    let default_account_id = auth_manager.get_status().await.default_account_id;
                    Ok(account.map(|account| {
                        map_account(auth_provider, account, default_account_id.as_deref())
                    }))
                }
                Err(CodexOAuthError::AuthorizationPending) => Ok(None),
                Err(e) => Err(e.to_string()),
            }
        }
        AUTH_PROVIDER_XAI_OAUTH => {
            let auth_manager = xai_state.0.write().await;
            match auth_manager.poll_for_token(&device_code).await {
                Ok(account) => {
                    let default_account_id = auth_manager.get_status().await.default_account_id;
                    Ok(account
                        .map(|account| map_xai_account(account, default_account_id.as_deref())))
                }
                Err(XaiOAuthError::AuthorizationPending) => Ok(None),
                Err(e) => Err(e.to_string()),
            }
        }
        AUTH_PROVIDER_AGY_OAUTH => {
            let Some(account) = agy_state.0.poll_login(&device_code).await? else {
                return Ok(None);
            };
            let current = agy_state
                .0
                .status()
                .await
                .ok()
                .and_then(|status| status.current_account_id);
            Ok(Some(map_agy_account(account, current.as_deref())))
        }
        AUTH_PROVIDER_WORKBUDDY_ACCOUNT => Err(workbuddy_login_unsupported()),
        AUTH_PROVIDER_CODEBUDDY_OAUTH => {
            let Some(account) = codebuddy_state
                .0
                .poll_login(&device_code)
                .await
                .map_err(|e| e.to_string())?
            else {
                return Ok(None);
            };
            let current = codebuddy_state
                .0
                .status()
                .await
                .ok()
                .and_then(|status| status.current_account_id);
            Ok(Some(map_codebuddy_account(account, current.as_deref())))
        }
        AUTH_PROVIDER_CLAUDE_OFFICIAL => {
            let account = claude_state.0.poll_login(&device_code).await?;
            if account.is_some() {
                // 同一账号重新登录会换掉目录：正在用它的官方卡要把新目录写进 live
                crate::services::provider::claude_official::refresh_live_after_account_change(
                    app_state.inner(),
                    &claude_state.0,
                )
                .await?;
            }
            Ok(account.map(map_claude_account))
        }
        _ => unreachable!(),
    };
    if matches!(&result, Ok(Some(_))) {
        crate::tray::schedule_tray_status_check(&app);
    }
    result
}

#[tauri::command(rename_all = "camelCase")]
pub async fn auth_cancel_login(
    auth_provider: String,
    device_code: String,
    codex_state: State<'_, CodexOAuthState>,
    agy_state: State<'_, AgyAccountState>,
    codebuddy_state: State<'_, CodebuddyAccountState>,
    claude_state: State<'_, ClaudeAccountState>,
) -> Result<bool, String> {
    let auth_provider = ensure_auth_provider(&auth_provider)?;
    match auth_provider {
        AUTH_PROVIDER_CODEX_OAUTH => Ok(codex_state.0.cancel_device_flow(&device_code).await),
        AUTH_PROVIDER_AGY_OAUTH => Ok(agy_state.0.cancel_login(&device_code).await),
        // 放弃登录：开始时为了让 CLI 进登录界面写的登出标记也删掉，原来的登录回来
        AUTH_PROVIDER_CODEBUDDY_OAUTH => codebuddy_state
            .0
            .cancel_login(&device_code)
            .await
            .map_err(|e| e.to_string()),
        AUTH_PROVIDER_CLAUDE_OFFICIAL => Ok(claude_state.0.cancel_login(&device_code).await),
        _ => Err("Login cancellation is only supported for Codex OAuth".to_string()),
    }
}

#[allow(clippy::too_many_arguments)]
#[tauri::command(rename_all = "camelCase")]
pub async fn auth_get_status(
    auth_provider: String,
    copilot_state: State<'_, CopilotAuthState>,
    codex_state: State<'_, CodexOAuthState>,
    xai_state: State<'_, XaiOAuthState>,
    agy_state: State<'_, AgyAccountState>,
    workbuddy_state: State<'_, WorkBuddyAccountState>,
    codebuddy_state: State<'_, CodebuddyAccountState>,
    claude_state: State<'_, ClaudeAccountState>,
) -> Result<ManagedAuthStatus, String> {
    let auth_provider = ensure_auth_provider(&auth_provider)?;
    match auth_provider {
        AUTH_PROVIDER_GITHUB_COPILOT => {
            let auth_manager = copilot_state.0.read().await;
            let status = auth_manager.get_status().await;
            let default_account_id = status.default_account_id.clone();
            Ok(ManagedAuthStatus {
                provider: auth_provider.to_string(),
                authenticated: status.authenticated,
                default_account_id: default_account_id.clone(),
                migration_error: status.migration_error,
                uncollected_login: None,
                accounts: status
                    .accounts
                    .into_iter()
                    .map(|account| {
                        map_account(auth_provider, account, default_account_id.as_deref())
                    })
                    .collect(),
            })
        }
        AUTH_PROVIDER_CODEX_OAUTH => {
            let auth_manager = &codex_state.0;
            let status = auth_manager.get_status().await;
            let default_account_id = status.default_account_id.clone();
            Ok(ManagedAuthStatus {
                provider: auth_provider.to_string(),
                authenticated: status.authenticated,
                default_account_id: default_account_id.clone(),
                migration_error: None,
                uncollected_login: None,
                accounts: status
                    .accounts
                    .into_iter()
                    .map(|account| {
                        map_account(auth_provider, account, default_account_id.as_deref())
                    })
                    .collect(),
            })
        }
        AUTH_PROVIDER_XAI_OAUTH => {
            let auth_manager = xai_state.0.read().await;
            let status = auth_manager.get_status().await;
            let default_account_id = status.default_account_id.clone();
            Ok(ManagedAuthStatus {
                provider: auth_provider.to_string(),
                authenticated: status.authenticated,
                default_account_id: default_account_id.clone(),
                migration_error: None,
                accounts: status
                    .accounts
                    .into_iter()
                    .map(|account| map_xai_account(account, default_account_id.as_deref()))
                    .collect(),
                uncollected_login: None,
            })
        }
        // 「默认账号」在这里是 agy 当前登录的那个号
        AUTH_PROVIDER_AGY_OAUTH => {
            let status = agy_state.0.status().await?;
            let current = status.current_account_id;
            Ok(ManagedAuthStatus {
                provider: auth_provider.to_string(),
                authenticated: !status.accounts.is_empty(),
                default_account_id: current.clone(),
                migration_error: None,
                uncollected_login: status.uncollected_login,
                accounts: status
                    .accounts
                    .into_iter()
                    .map(|account| map_agy_account(account, current.as_deref()))
                    .collect(),
            })
        }
        // 「默认账号」是 WorkBuddy 桌面端当前登录的那个号
        AUTH_PROVIDER_WORKBUDDY_ACCOUNT => {
            let status = run_workbuddy(&workbuddy_state.0, |manager| manager.status()).await?;
            let current = status.current_account_id;
            Ok(ManagedAuthStatus {
                provider: auth_provider.to_string(),
                authenticated: !status.accounts.is_empty(),
                default_account_id: current.clone(),
                migration_error: None,
                accounts: status
                    .accounts
                    .into_iter()
                    .map(|account| map_workbuddy_account(account, current.as_deref()))
                    .collect(),
                uncollected_login: None,
            })
        }
        // 「默认账号」在这里是 CodeBuddy 当前登录的那个号
        AUTH_PROVIDER_CODEBUDDY_OAUTH => {
            let status = codebuddy_state
                .0
                .status()
                .await
                .map_err(|e| e.to_string())?;
            let current = status.current_account_id;
            Ok(ManagedAuthStatus {
                provider: auth_provider.to_string(),
                authenticated: !status.accounts.is_empty(),
                default_account_id: current.clone(),
                migration_error: None,
                accounts: status
                    .accounts
                    .into_iter()
                    .map(|account| map_codebuddy_account(account, current.as_deref()))
                    .collect(),
                uncollected_login: None,
            })
        }
        AUTH_PROVIDER_CLAUDE_OFFICIAL => {
            let accounts = claude_state.0.list().await;
            Ok(ManagedAuthStatus {
                provider: auth_provider.to_string(),
                authenticated: !accounts.is_empty(),
                default_account_id: None,
                migration_error: None,
                uncollected_login: None,
                accounts: accounts.into_iter().map(map_claude_account).collect(),
            })
        }
        _ => unreachable!(),
    }
}

#[allow(clippy::too_many_arguments)]
#[tauri::command(rename_all = "camelCase")]
pub async fn auth_remove_account(
    app: tauri::AppHandle,
    auth_provider: String,
    account_id: String,
    app_state: State<'_, AppState>,
    copilot_state: State<'_, CopilotAuthState>,
    xai_state: State<'_, XaiOAuthState>,
    agy_state: State<'_, AgyAccountState>,
    workbuddy_state: State<'_, WorkBuddyAccountState>,
    codebuddy_state: State<'_, CodebuddyAccountState>,
    claude_state: State<'_, ClaudeAccountState>,
) -> Result<(), String> {
    let auth_provider = ensure_auth_provider(&auth_provider)?;
    let result = match auth_provider {
        AUTH_PROVIDER_GITHUB_COPILOT => {
            let auth_manager = copilot_state.0.write().await;
            auth_manager
                .remove_account(&account_id)
                .await
                .map_err(|e| e.to_string())
        }
        AUTH_PROVIDER_CODEX_OAUTH => {
            remove_codex_oauth_account_with_switch_lock(app_state.inner(), &account_id).await
        }
        AUTH_PROVIDER_XAI_OAUTH => {
            // 方法只要 `&self`（内部有 mutation_lock 等细粒度锁）：拿读锁，让出 Grok CLI 登录时
            // 的联网刷新不挡住代理和额度查询
            let auth_manager = xai_state.0.read().await;
            auth_manager
                .remove_account(&account_id)
                .await
                .map_err(|e| e.to_string())
        }
        // 只删 CC Switch 里的副本，不替 agy 登出
        AUTH_PROVIDER_AGY_OAUTH => agy_state
            .0
            .remove(&account_id)
            .await
            .map_err(|e| e.to_string()),
        // 只删 CC Switch 里的副本，不替 WorkBuddy 登出
        AUTH_PROVIDER_WORKBUDDY_ACCOUNT => {
            run_workbuddy(&workbuddy_state.0, move |manager| {
                manager.remove(&account_id)
            })
            .await
        }
        // 只删 CC Switch 里的副本，不替 CodeBuddy 登出
        AUTH_PROVIDER_CODEBUDDY_OAUTH => codebuddy_state
            .0
            .remove(&account_id)
            .await
            .map_err(|e| e.to_string()),
        // 删目录和钥匙串条目（不吊销、不登出）；正在用它的官方卡退回默认登录
        AUTH_PROVIDER_CLAUDE_OFFICIAL => {
            claude_state.0.remove(&account_id).await?;
            crate::services::provider::claude_official::refresh_live_after_account_change(
                app_state.inner(),
                &claude_state.0,
            )
            .await
        }
        _ => unreachable!(),
    };
    // 删除账号可能已成功、后续解绑失败，仍检查落盘后的账号标签。
    crate::tray::schedule_tray_status_check(&app);
    result
}

pub(crate) async fn remove_codex_oauth_account_with_switch_lock(
    app_state: &AppState,
    account_id: &str,
) -> Result<(), String> {
    // Serialize Auth Center credential deletion with managed provider
    // add/update/switch/hot-switch. Otherwise a switch that already preflighted
    // a bundle could recreate auth.json after removal.
    let _switch_guard = app_state
        .proxy_service
        .lock_switch_for_app(AppType::Codex.as_str())
        .await;
    app_state
        .codex_oauth_manager
        .remove_account(account_id)
        .await
        .map_err(|error| error.to_string())?;
    app_state
        .db
        .unbind_codex_managed_accounts(&[account_id.to_string()])
        .map_err(|error| {
            format!("账号已删除，但 Codex 供应商解绑失败；请编辑供应商重新选择账号或切换供应商: {error}")
        })?;
    Ok(())
}

pub(crate) fn sync_official_provider_for_default_account(
    state: &AppState,
    app_type: &AppType,
    auth_provider: &str,
    account_id: &str,
    login: Option<&str>,
) -> Result<(), AppError> {
    if !matches!(app_type, AppType::Codex | AppType::GrokBuild | AppType::Agy) {
        return Ok(());
    }
    if crate::mode::current::is_proxy(app_type) {
        return Ok(());
    }
    let Some(current_provider) = crate::mode::current::direct_provider(&state.db, app_type)? else {
        return Ok(());
    };
    let is_official = match app_type {
        AppType::Codex => crate::services::provider::codex_direct::is_official(&current_provider),
        AppType::GrokBuild => {
            current_provider.has_official_category()
                || crate::services::ProviderService::managed_xai_oauth_account_id(&current_provider)
                    .is_some()
        }
        AppType::Agy => {
            current_provider.has_official_category()
                || current_provider
                    .meta
                    .as_ref()
                    .and_then(|meta| meta.partner_promotion_key.as_deref())
                    == Some("google-official")
                || current_provider
                    .meta
                    .as_ref()
                    .and_then(|meta| meta.managed_account_id_for("agy_oauth"))
                    .is_some()
        }
        _ => false,
    };
    if !is_official {
        return Ok(());
    }
    let bound_account_id = |provider: &crate::provider::Provider| -> Option<String> {
        provider
            .meta
            .as_ref()
            .and_then(|meta| meta.managed_account_id_for(auth_provider))
            .map(|id| id.trim().to_string())
            .filter(|id| !id.is_empty())
    };
    if bound_account_id(&current_provider).as_deref() == Some(account_id) {
        return Ok(());
    }

    let existing_target = state
        .db
        .get_all_providers(app_type)?
        .into_iter()
        .find(|(_, provider)| bound_account_id(provider).as_deref() == Some(account_id))
        .map(|(id, _)| id);

    let target_id = match existing_target {
        Some(id) => id,
        None => {
            let id = format!("{auth_provider}-{account_id}");
            let name = login
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or(account_id)
                .to_string();
            let settings_config = match app_type {
                AppType::Codex => {
                    serde_json::json!({ "auth": { "OPENAI_API_KEY": null }, "config": "" })
                }
                AppType::GrokBuild => serde_json::json!({ "auth": {}, "config": "" }),
                AppType::Agy => serde_json::json!({}),
                _ => serde_json::json!({}),
            };
            let mut provider =
                crate::provider::Provider::with_id(id.clone(), name, settings_config, None);
            provider.category = Some("official".to_string());
            provider.meta = Some(crate::provider::ProviderMeta {
                auth_binding: Some(crate::provider::AuthBinding {
                    source: crate::provider::AuthBindingSource::ManagedAccount,
                    auth_provider: Some(auth_provider.to_string()),
                    account_id: Some(account_id.to_string()),
                }),
                ..Default::default()
            });
            state.db.save_provider(app_type, &provider)?;
            id
        }
    };

    crate::services::ProviderService::switch(state, app_type.clone(), &target_id)?;
    Ok(())
}

#[allow(clippy::too_many_arguments)]
#[tauri::command(rename_all = "camelCase")]
pub async fn auth_set_default_account(
    app: tauri::AppHandle,
    auth_provider: String,
    account_id: String,
    _app_state: State<'_, AppState>,
    copilot_state: State<'_, CopilotAuthState>,
    codex_state: State<'_, CodexOAuthState>,
    xai_state: State<'_, XaiOAuthState>,
    agy_state: State<'_, AgyAccountState>,
    workbuddy_state: State<'_, WorkBuddyAccountState>,
    codebuddy_state: State<'_, CodebuddyAccountState>,
    _claude_state: State<'_, ClaudeAccountState>,
) -> Result<(), String> {
    let auth_provider = ensure_auth_provider(&auth_provider)?;
    let mut sync_target: Option<(AppType, Option<String>)> = None;
    let result = match auth_provider {
        AUTH_PROVIDER_GITHUB_COPILOT => {
            let auth_manager = copilot_state.0.write().await;
            auth_manager
                .set_default_account(&account_id)
                .await
                .map_err(|e| e.to_string())
        }
        AUTH_PROVIDER_CODEX_OAUTH => {
            let res = codex_state
                .0
                .set_default_account(&account_id)
                .await
                .map_err(|e| e.to_string());
            if res.is_ok() {
                let login = codex_state
                    .0
                    .list_accounts()
                    .await
                    .into_iter()
                    .find(|account| account.id == account_id)
                    .map(|account| account.login);
                sync_target = Some((AppType::Codex, login));
            }
            res
        }
        AUTH_PROVIDER_XAI_OAUTH => {
            let res = {
                let auth_manager = xai_state.0.write().await;
                auth_manager
                    .set_default_account(&account_id)
                    .await
                    .map_err(|e| e.to_string())
            };
            if res.is_ok() {
                let login = {
                    let auth_manager = xai_state.0.read().await;
                    auth_manager
                        .list_accounts()
                        .await
                        .into_iter()
                        .find(|account| account.id == account_id)
                        .map(|account| account.login)
                };
                sync_target = Some((AppType::GrokBuild, login));
            }
            res
        }
        // 切 agy 的全局登录（写钥匙串）
        AUTH_PROVIDER_AGY_OAUTH => {
            let res = agy_state
                .0
                .switch_to(&account_id)
                .await
                .map_err(|e| e.to_string());
            if res.is_ok() {
                let login = agy_state.0.status().await.ok().and_then(|status| {
                    status
                        .accounts
                        .into_iter()
                        .find(|account| account.id == account_id)
                        .and_then(|account| account.email.or(account.name))
                });
                sync_target = Some((AppType::Agy, login));
            }
            res
        }
        // 还原这个账号的那组凭据文件（要求 WorkBuddy 已退出）
        AUTH_PROVIDER_WORKBUDDY_ACCOUNT => {
            let workbuddy_account_id = account_id.clone();
            run_workbuddy(&workbuddy_state.0, move |manager| {
                manager.switch_to(&workbuddy_account_id)
            })
            .await
        }
        // 切 CodeBuddy 的全局登录（写凭据文件，运行中的 CLI 会自己换号）
        AUTH_PROVIDER_CODEBUDDY_OAUTH => codebuddy_state
            .0
            .switch_to(&account_id)
            .await
            .map_err(|e| e.to_string()),
        AUTH_PROVIDER_CLAUDE_OFFICIAL => {
            let _ = account_id;
            Err("Claude accounts are used through the official provider card bound to them".into())
        }
        _ => unreachable!(),
    };
    if result.is_ok() {
        if let Some((app_type, login)) = sync_target {
            let handle = app.clone();
            let auth_provider_owned = auth_provider.to_string();
            let account_id_owned = account_id.clone();
            if let Err(err) = tauri::async_runtime::spawn_blocking(move || {
                use tauri::Manager;
                let Some(state) = handle.try_state::<AppState>() else {
                    return;
                };
                if let Err(err) = sync_official_provider_for_default_account(
                    state.inner(),
                    &app_type,
                    &auth_provider_owned,
                    &account_id_owned,
                    login.as_deref(),
                ) {
                    log::warn!(
                        "[AuthCenter] Failed to sync {} official provider for {auth_provider_owned}/{account_id_owned}: {err}",
                        app_type.as_str()
                    );
                }
            })
            .await
            {
                log::warn!("[AuthCenter] Official provider sync task failed: {err}");
            }
        }
    }
    crate::tray::schedule_tray_status_check(&app);
    result
}

#[tauri::command(rename_all = "camelCase")]
pub async fn auth_logout(
    app: tauri::AppHandle,
    auth_provider: String,
    app_state: State<'_, AppState>,
    copilot_state: State<'_, CopilotAuthState>,
    xai_state: State<'_, XaiOAuthState>,
    agy_state: State<'_, AgyAccountState>,
    claude_state: State<'_, ClaudeAccountState>,
) -> Result<(), String> {
    let auth_provider = ensure_auth_provider(&auth_provider)?;
    let result = match auth_provider {
        AUTH_PROVIDER_GITHUB_COPILOT => {
            let auth_manager = copilot_state.0.write().await;
            auth_manager.clear_auth().await.map_err(|e| e.to_string())
        }
        AUTH_PROVIDER_CODEX_OAUTH => logout_codex_oauth_with_switch_lock(app_state.inner()).await,
        AUTH_PROVIDER_XAI_OAUTH => {
            // 同 auth_remove_account：只要读锁，联网刷新时不挡住代理和额度查询
            let auth_manager = xai_state.0.read().await;
            auth_manager.clear_auth().await.map_err(|e| e.to_string())
        }
        AUTH_PROVIDER_AGY_OAUTH => agy_state
            .0
            .remove_all()
            .await
            .map(|_| ())
            .map_err(|e| e.to_string()),
        // WorkBuddy 账号只能逐个删除，没有「删除全部」
        AUTH_PROVIDER_WORKBUDDY_ACCOUNT => Err("WorkBuddy 账号请逐个删除".to_string()),
        // CodeBuddy 账号只能逐个删除，没有「删除全部」
        AUTH_PROVIDER_CODEBUDDY_OAUTH => Err("CodeBuddy 账号请逐个删除".to_string()),
        AUTH_PROVIDER_CLAUDE_OFFICIAL => {
            claude_state.0.remove_all().await?;
            crate::services::provider::claude_official::refresh_live_after_account_change(
                app_state.inner(),
                &claude_state.0,
            )
            .await
        }
        _ => unreachable!(),
    };
    crate::tray::schedule_tray_status_check(&app);
    result
}

pub(crate) async fn logout_codex_oauth_with_switch_lock(
    app_state: &AppState,
) -> Result<(), String> {
    let _switch_guard = app_state
        .proxy_service
        .lock_switch_for_app(AppType::Codex.as_str())
        .await;
    // Only this device's accounts: rows synced from another device stay bound there.
    let removed: Vec<String> = app_state
        .codex_oauth_manager
        .list_accounts()
        .await
        .into_iter()
        .map(|account| account.id)
        .collect();
    app_state
        .codex_oauth_manager
        .clear_auth()
        .await
        .map_err(|error| error.to_string())?;
    app_state
        .db
        .unbind_codex_managed_accounts(&removed)
        .map_err(|error| {
            format!("托管账号已登出，但 Codex 供应商解绑失败；请编辑供应商重新选择账号或切换供应商: {error}")
        })?;
    Ok(())
}

#[cfg(test)]
mod default_account_sync_tests {
    use super::sync_official_provider_for_default_account;
    use crate::app_config::AppType;
    use crate::database::Database;
    use crate::provider::{AuthBinding, AuthBindingSource, Provider, ProviderMeta};
    use crate::store::AppState;
    use crate::test_support::TestHome;
    use serde_json::json;
    use serial_test::serial;
    use std::sync::Arc;

    #[test]
    #[serial]
    fn sync_official_provider_for_default_account_updates_official_and_preserves_third_party() {
        let _home = TestHome::new();
        let db = Arc::new(Database::memory().expect("create memory db"));
        let state = AppState::new(db.clone());
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("build runtime");
        rt.block_on(async {
            state
                .codex_oauth_manager
                .add_test_account_with_user_identity("acct-a", "access-a", "alice@openai.com")
                .await;
            state
                .codex_oauth_manager
                .add_test_account_with_user_identity("acct-b", "access-b", "bob@openai.com")
                .await;
        });

        let mut official_a = Provider::with_id(
            "codex_oauth-acct-a".to_string(),
            "alice@openai.com".to_string(),
            json!({ "auth": { "OPENAI_API_KEY": null }, "config": "" }),
            Some("official".to_string()),
        );
        official_a.meta = Some(ProviderMeta {
            auth_binding: Some(AuthBinding {
                source: AuthBindingSource::ManagedAccount,
                auth_provider: Some("codex_oauth".to_string()),
                account_id: Some("acct-a".to_string()),
            }),
            ..Default::default()
        });
        db.save_provider(&AppType::Codex, &official_a).unwrap();
        crate::settings::set_current_provider(&AppType::Codex, Some("codex_oauth-acct-a")).unwrap();
        db.set_current_provider(&AppType::Codex, "codex_oauth-acct-a")
            .unwrap();

        sync_official_provider_for_default_account(
            &state,
            &AppType::Codex,
            "codex_oauth",
            "acct-b",
            Some("bob@openai.com"),
        )
        .expect("sync to acct-b");

        assert_eq!(
            crate::mode::current::provider_for(
                &db,
                &AppType::Codex,
                crate::mode::current::Purpose::Direct
            )
            .unwrap()
            .as_deref(),
            Some("codex_oauth-acct-b")
        );
        let created = db
            .get_provider_by_id("codex_oauth-acct-b", &AppType::Codex)
            .unwrap()
            .expect("bound card created for acct-b");
        assert_eq!(created.name, "bob@openai.com");
        assert_eq!(
            crate::services::ProviderService::managed_codex_oauth_account_id(&created).as_deref(),
            Some("acct-b")
        );

        let third_party = Provider::with_id(
            "universal-codex-u1".to_string(),
            "Relay".to_string(),
            json!({
                "auth": { "OPENAI_API_KEY": "sk-test" },
                "config": "model_provider = \"relay\"\nmodel = \"gpt-5\"\n\n[model_providers.relay]\nbase_url = \"https://relay.example.com/v1\"\nwire_api = \"responses\"\n"
            }),
            Some("custom".to_string()),
        );
        db.save_provider(&AppType::Codex, &third_party).unwrap();
        crate::settings::set_current_provider(&AppType::Codex, Some("universal-codex-u1")).unwrap();
        db.set_current_provider(&AppType::Codex, "universal-codex-u1")
            .unwrap();

        sync_official_provider_for_default_account(
            &state,
            &AppType::Codex,
            "codex_oauth",
            "acct-a",
            Some("alice@openai.com"),
        )
        .expect("skip sync when active provider is third-party");

        assert_eq!(
            crate::mode::current::provider_for(
                &db,
                &AppType::Codex,
                crate::mode::current::Purpose::Direct
            )
            .unwrap()
            .as_deref(),
            Some("universal-codex-u1")
        );
    }
}
