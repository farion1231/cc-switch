use tauri::State;

use crate::app_config::AppType;
use crate::commands::agy_account::{AgyAccountState, LoginSurface};
use crate::commands::claude_account::ClaudeAccountState;
use crate::commands::codebuddy_account::CodebuddyAccountState;
use crate::commands::codex_oauth::CodexOAuthState;
use crate::commands::copilot::CopilotAuthState;
use crate::commands::grokbuild_desktop_account::{
    run_grokbuild_desktop, GrokBuildDesktopAccountState,
};
use crate::commands::stepcode_account::StepCodeAccountState;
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
use crate::services::grokbuild_desktop_account::GrokBuildDesktopAccount;
use crate::services::provider::agy_direct;
use crate::services::provider::official_account_cards::{
    AUTH_PROVIDER_AGY_OAUTH, AUTH_PROVIDER_CLAUDE_OFFICIAL, AUTH_PROVIDER_CODEBUDDY_OAUTH,
    AUTH_PROVIDER_CODEX_OAUTH, AUTH_PROVIDER_GITHUB_COPILOT, AUTH_PROVIDER_WORKBUDDY_ACCOUNT,
    AUTH_PROVIDER_XAI_OAUTH,
};
use crate::services::stepcode_account::StepCodeAccount;
use crate::services::workbuddy_account::WorkBuddyAccount;
use crate::stepcode_config::OFFICIAL_AUTH_PROVIDER as AUTH_PROVIDER_STEPCODE_OAUTH;
use crate::store::AppState;

/// Grok Build Desktop 的登录快照。不在 `OFFICIAL_CARD_APPS` 里：它没有自己的供应商卡，
/// 只能被 Grok 官方卡联动。
const AUTH_PROVIDER_GROKBUILD_DESKTOP: &str = "grokbuild_desktop_account";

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
    /// Codex 专用：同一邮箱登录了多个 workspace 时用来区分的名称
    #[serde(skip_serializing_if = "Option::is_none")]
    pub workspace_name: Option<String>,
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
    /// agy 专用：这次登录的入口——`acp`（应用内 `agy acp --login`）、`terminal`（终端里跑 agy）
    /// 或 `desktop`（Antigravity 桌面端登录）。前端按它切换提示文案与操作按钮。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub login_surface: Option<String>,
}

fn ensure_auth_provider(auth_provider: &str) -> Result<&'static str, String> {
    match auth_provider {
        AUTH_PROVIDER_GITHUB_COPILOT => Ok(AUTH_PROVIDER_GITHUB_COPILOT),
        AUTH_PROVIDER_CODEX_OAUTH => Ok(AUTH_PROVIDER_CODEX_OAUTH),
        AUTH_PROVIDER_XAI_OAUTH => Ok(AUTH_PROVIDER_XAI_OAUTH),
        AUTH_PROVIDER_AGY_OAUTH => Ok(AUTH_PROVIDER_AGY_OAUTH),
        AUTH_PROVIDER_GROKBUILD_DESKTOP => Ok(AUTH_PROVIDER_GROKBUILD_DESKTOP),
        AUTH_PROVIDER_WORKBUDDY_ACCOUNT => Ok(AUTH_PROVIDER_WORKBUDDY_ACCOUNT),
        AUTH_PROVIDER_CODEBUDDY_OAUTH => Ok(AUTH_PROVIDER_CODEBUDDY_OAUTH),
        AUTH_PROVIDER_CLAUDE_OFFICIAL => Ok(AUTH_PROVIDER_CLAUDE_OFFICIAL),
        AUTH_PROVIDER_STEPCODE_OAUTH => Ok(AUTH_PROVIDER_STEPCODE_OAUTH),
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
        workspace_name: account.workspace_name,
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
        workspace_name: None,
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
        avatar_url: None,
        authenticated_at: account.authenticated_at,
        github_domain: "google.com".to_string(),
        reauth_required: false,
        workspace_name: None,
        requires_reauth: account.requires_reauth,
        login_expires_at: None,
        plan: None,
        rate_limit_tier: None,
        provider: AUTH_PROVIDER_AGY_OAUTH.to_string(),
        id: account.id,
        account_kind: None,
    }
}

/// WorkBuddy 的「默认」是对应版本桌面端现在登着的那个号；
/// 明文刷新期限已过的标成需要重新登录。`github_domain` 存放版本标识（`workbuddy` / `workbuddy-ai`）。
pub(crate) fn map_workbuddy_account(
    account: WorkBuddyAccount,
    current_account_id: Option<&str>,
) -> ManagedAuthAccount {
    let is_default = current_account_id == Some(account.id.as_str());
    ManagedAuthAccount {
        is_default,
        login: account.label(),
        avatar_url: None,
        authenticated_at: account.added_at,
        github_domain: account.edition.auth_domain().to_string(),
        reauth_required: false,
        workspace_name: None,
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
        workspace_name: None,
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
        workspace_name: None,
        requires_reauth: account.requires_reauth,
        login_expires_at: account.login_expires_at,
        plan: account.plan.clone(),
        rate_limit_tier: account.rate_limit_tier.clone(),
        provider: AUTH_PROVIDER_CLAUDE_OFFICIAL.to_string(),
        account_kind: None,
        id: account.id,
    }
}

pub(crate) fn map_grokbuild_desktop_account(
    account: GrokBuildDesktopAccount,
    current_account_id: Option<&str>,
) -> ManagedAuthAccount {
    ManagedAuthAccount {
        is_default: current_account_id == Some(account.id.as_str()),
        login: account.label(),
        avatar_url: None,
        authenticated_at: account.added_at,
        github_domain: "grokbuild-desktop".to_string(),
        reauth_required: false,
        workspace_name: None,
        requires_reauth: false,
        provider: AUTH_PROVIDER_GROKBUILD_DESKTOP.to_string(),
        account_kind: account.sign_up_type,
        login_expires_at: None,
        plan: account.plan,
        rate_limit_tier: None,
        id: account.id,
    }
}

/// Step Code 官方 Step Plan 账号：`github_domain` 和 `account_kind` 均放 profile（区分 CN / Oversea）。
pub(crate) fn map_stepcode_account(
    account: StepCodeAccount,
    current_account_id: Option<&str>,
) -> ManagedAuthAccount {
    ManagedAuthAccount {
        is_default: current_account_id == Some(account.id.as_str()),
        id: account.id,
        provider: AUTH_PROVIDER_STEPCODE_OAUTH.to_string(),
        login: account.login,
        avatar_url: None,
        authenticated_at: account.authenticated_at,
        github_domain: account.profile.clone(),
        reauth_required: account.requires_reauth,
        workspace_name: None,
        requires_reauth: account.requires_reauth,
        account_kind: Some(account.profile),
        login_expires_at: None,
        plan: None,
        rate_limit_tier: None,
    }
}

fn workbuddy_login_unsupported() -> String {
    "WorkBuddy accounts are added from the desktop app's current sign-in".to_string()
}

fn grokbuild_desktop_login_unsupported() -> String {
    "Grok Build Desktop accounts are imported from the desktop app's current sign-in".to_string()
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
    stepcode_state: State<'_, StepCodeAccountState>,
) -> Result<ManagedAuthDeviceCodeResponse, String> {
    let auth_provider = ensure_auth_provider(&auth_provider)?;
    let browser_login = match login_method.as_deref().unwrap_or("device_code") {
        "device_code" => false,
        "browser" if auth_provider == AUTH_PROVIDER_CODEX_OAUTH => true,
        "browser" if auth_provider == AUTH_PROVIDER_STEPCODE_OAUTH => false,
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
        // 在 agy 里登录：优先走新版 `agy login --no-browser`（兼容 Unified Google Session），
        // 其次回退 `agy acp --login`（返回 Google OAuth 链接，授权后粘贴回调/代码完成）；
        // 更旧版退回终端跑 `agy`，没装 agy 但装了桌面端时交给桌面端。
        // 桌面端已有没收录过的登录时直接收录，不用重新登。
        AUTH_PROVIDER_AGY_OAUTH => {
            match crate::commands::agy_account::resolve_login_surface().await {
                LoginSurface::Terminal(bin) => {
                    if let Some(mode) =
                        crate::services::agy_account::acp_login::resolve_in_app_login_mode(&bin)
                            .await
                    {
                        let start = agy_state.0.start_login_in_app(&bin, mode).await?;
                        Ok(ManagedAuthDeviceCodeResponse {
                            provider: auth_provider.to_string(),
                            device_code: start.flow_id,
                            user_code: String::new(),
                            verification_uri: start.auth_url.unwrap_or_default(),
                            expires_in: start.expires_in,
                            interval: 1,
                            browser_opened: false,
                            login_surface: Some(
                                crate::commands::agy_account::LOGIN_SURFACE_ACP.into(),
                            ),
                        })
                    } else {
                        let start = agy_state.0.start_login().await?;
                        if let Err(error) = crate::commands::agy_account::open_terminal_with_bin(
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
                            login_surface: Some(
                                crate::commands::agy_account::LOGIN_SURFACE_TERMINAL.into(),
                            ),
                        })
                    }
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
                LoginSurface::Unavailable(error) => Err(error),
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
        AUTH_PROVIDER_GROKBUILD_DESKTOP => Err(grokbuild_desktop_login_unsupported()),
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
        AUTH_PROVIDER_STEPCODE_OAUTH => {
            let start = stepcode_state
                .0
                .start_login(github_domain.as_deref())
                .await
                .map_err(|e| e.to_string())?;
            Ok(ManagedAuthDeviceCodeResponse {
                provider: auth_provider.to_string(),
                device_code: start.flow_id,
                user_code: String::new(),
                verification_uri: start.verification_uri,
                expires_in: start.expires_in,
                interval: start.interval,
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
    stepcode_state: State<'_, StepCodeAccountState>,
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
        AUTH_PROVIDER_GROKBUILD_DESKTOP => Err(grokbuild_desktop_login_unsupported()),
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
        AUTH_PROVIDER_STEPCODE_OAUTH => {
            let Some(account) = stepcode_state
                .0
                .poll_login(&device_code)
                .await
                .map_err(|e| e.to_string())?
            else {
                return Ok(None);
            };
            let current = stepcode_state.0.active_account_id().await;
            Ok(Some(map_stepcode_account(account, current.as_deref())))
        }
        _ => unreachable!(),
    };
    if matches!(result, Ok(Some(_))) {
        crate::tray::schedule_tray_status_check(&app);
        if let Some(app_type) =
            crate::services::provider::official_account_cards::app_for_auth_provider(auth_provider)
        {
            crate::commands::official_cards_sync::sync_official_cards_and_emit(
                &app,
                app_state.inner(),
                &app_type,
                None,
                true,
            )
            .await;
        }
    }
    result
}

#[tauri::command(rename_all = "camelCase")]
pub async fn auth_cancel_login(
    app: tauri::AppHandle,
    auth_provider: String,
    device_code: String,
    codex_state: State<'_, CodexOAuthState>,
    agy_state: State<'_, AgyAccountState>,
    codebuddy_state: State<'_, CodebuddyAccountState>,
    claude_state: State<'_, ClaudeAccountState>,
) -> Result<bool, String> {
    use tauri::Manager;
    let auth_provider = ensure_auth_provider(&auth_provider)?;
    let cancelled = match auth_provider {
        AUTH_PROVIDER_CODEX_OAUTH => Ok(codex_state.0.cancel_device_flow(&device_code).await),
        AUTH_PROVIDER_AGY_OAUTH => Ok(agy_state.0.cancel_login(&device_code).await),
        // 放弃登录：开始时为了让 CLI 进登录界面写的登出标记也删掉，原来的登录回来
        AUTH_PROVIDER_CODEBUDDY_OAUTH => codebuddy_state
            .0
            .cancel_login(&device_code)
            .await
            .map_err(|e| e.to_string()),
        AUTH_PROVIDER_CLAUDE_OFFICIAL => Ok(claude_state.0.cancel_login(&device_code).await),
        AUTH_PROVIDER_STEPCODE_OAUTH => Ok(app
            .state::<StepCodeAccountState>()
            .0
            .cancel_login(&device_code)
            .await),
        _ => Err("Login cancellation is only supported for Codex OAuth".to_string()),
    };
    if matches!(cancelled, Ok(false)) {
        // 取消前竞态 poll 已提交账号的卡片同步已在 auth_poll_for_account 内按该账号完成，
        // 取消登录只刷新状态，账号卡随已收录账号显示。
        if let Some(app_type) =
            crate::services::provider::official_account_cards::app_for_auth_provider(auth_provider)
        {
            crate::commands::official_cards_sync::emit_official_cards_updated(&app, &app_type);
        }
    }
    cancelled
}

#[allow(clippy::too_many_arguments)]
#[tauri::command(rename_all = "camelCase")]
pub async fn auth_get_status(
    app: tauri::AppHandle,
    auth_provider: String,
    app_state: State<'_, AppState>,
    copilot_state: State<'_, CopilotAuthState>,
    codex_state: State<'_, CodexOAuthState>,
    xai_state: State<'_, XaiOAuthState>,
    agy_state: State<'_, AgyAccountState>,
    grokbuild_desktop_state: State<'_, GrokBuildDesktopAccountState>,
    workbuddy_state: State<'_, WorkBuddyAccountState>,
    codebuddy_state: State<'_, CodebuddyAccountState>,
    claude_state: State<'_, ClaudeAccountState>,
    stepcode_state: State<'_, StepCodeAccountState>,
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
        // 「默认账号」在这里是 agy 当前登录的那个号；status() 会顺手收录本机新登录的号，被动补建卡片
        AUTH_PROVIDER_AGY_OAUTH => {
            let status = agy_state.0.status().await?;
            crate::commands::official_cards_sync::sync_official_cards_and_emit(
                &app,
                app_state.inner(),
                &AppType::Agy,
                None,
                false,
            )
            .await;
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
        // 「默认账号」是当前选中版本桌面端当前登录的号
        AUTH_PROVIDER_WORKBUDDY_ACCOUNT => {
            let edition = crate::workbuddy_config::current_edition();
            let status = run_workbuddy(&workbuddy_state.0, move |manager| {
                manager.status_for(edition)
            })
            .await?;
            crate::commands::official_cards_sync::sync_official_cards_and_emit(
                &app,
                app_state.inner(),
                &AppType::WorkBuddy,
                Some(edition),
                false,
            )
            .await;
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
        AUTH_PROVIDER_GROKBUILD_DESKTOP => {
            let status =
                run_grokbuild_desktop(&grokbuild_desktop_state.0, |manager| manager.status())
                    .await?;
            let current = status.current_account_id;
            Ok(ManagedAuthStatus {
                provider: auth_provider.to_string(),
                authenticated: !status.accounts.is_empty(),
                default_account_id: current.clone(),
                migration_error: None,
                accounts: status
                    .accounts
                    .into_iter()
                    .map(|account| map_grokbuild_desktop_account(account, current.as_deref()))
                    .collect(),
                uncollected_login: status.uncollected_login,
            })
        }
        // 「默认账号」在这里是 CodeBuddy 当前登录的那个号；status() 会顺手收录本机新登录的号
        AUTH_PROVIDER_CODEBUDDY_OAUTH => {
            let status = codebuddy_state
                .0
                .status()
                .await
                .map_err(|e| e.to_string())?;
            crate::commands::official_cards_sync::sync_official_cards_and_emit(
                &app,
                app_state.inner(),
                &AppType::Codebuddy,
                None,
                false,
            )
            .await;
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
        AUTH_PROVIDER_STEPCODE_OAUTH => {
            let status = stepcode_state.0.status().await.map_err(|e| e.to_string())?;
            let current = status.current_account_id;
            Ok(ManagedAuthStatus {
                provider: auth_provider.to_string(),
                authenticated: !status.accounts.is_empty(),
                default_account_id: current.clone(),
                migration_error: None,
                uncollected_login: None,
                accounts: status
                    .accounts
                    .into_iter()
                    .map(|account| map_stepcode_account(account, current.as_deref()))
                    .collect(),
            })
        }
        _ => unreachable!(),
    }
}

#[tauri::command(rename_all = "camelCase")]
pub async fn auth_remove_account(
    app: tauri::AppHandle,
    auth_provider: String,
    account_id: String,
    app_state: State<'_, AppState>,
    grokbuild_desktop_state: State<'_, GrokBuildDesktopAccountState>,
) -> Result<(), String> {
    if auth_provider == AUTH_PROVIDER_GROKBUILD_DESKTOP {
        return run_grokbuild_desktop(&grokbuild_desktop_state.0, move |manager| {
            manager.remove(&account_id)
        })
        .await;
    }
    let app_type =
        crate::services::provider::official_account_cards::app_for_auth_provider(&auth_provider)
            .ok_or_else(|| format!("Unsupported auth provider: {auth_provider}"))?;
    let result = remove_account_and_cards(&app, &app_state, &app_type, &account_id).await;
    crate::tray::schedule_tray_status_check(&app);
    super::official_cards_sync::emit_official_cards_updated(&app, &app_type);
    result
}

pub(crate) async fn remove_account_and_cards<R: tauri::Runtime>(
    handle: &tauri::AppHandle<R>,
    state: &AppState,
    app: &AppType,
    account_id: &str,
) -> Result<(), String> {
    use tauri::Manager;
    let _guard = state.proxy_service.lock_switch_for_app(app.as_str()).await;
    // An additive card has no pointers to move. Its manager checks the ID on removal.
    if !app.spec().additive
        && !super::official_cards_sync::collect_saved_official_accounts(handle, app, None)
            .await
            .is_some_and(|accounts| accounts.iter().any(|account| account.id == account_id))
    {
        return Err(AppError::localized(
            "auth.account.notFound",
            "这个账号不在这台电脑上",
            "This account isn't on this computer",
        )
        .to_string());
    }
    let prepare_state = state.clone();
    let target_app = app.clone();
    let target_id = account_id.to_owned();
    let cards = tauri::async_runtime::spawn_blocking(move || {
        if target_app.spec().route_mode {
            crate::mode::controller::settle_locked(&prepare_state, &target_app)?;
        }
        crate::services::provider::official_account_cards::prepare_account_card_removal(
            &prepare_state,
            &target_app,
            &target_id,
        )
    })
    .await
    .map_err(|e| e.to_string())??;

    match app {
        AppType::Copilot => handle
            .state::<CopilotAuthState>()
            .0
            .write()
            .await
            .remove_account(account_id)
            .await
            .map_err(|e| e.to_string())?,
        AppType::Codex => state
            .codex_oauth_manager
            .remove_account(account_id)
            .await
            .map_err(|e| e.to_string())?,
        AppType::GrokBuild => handle
            .state::<XaiOAuthState>()
            .0
            .read()
            .await
            .remove_account(account_id)
            .await
            .map_err(|e| e.to_string())?,
        AppType::Agy => {
            handle
                .state::<AgyAccountState>()
                .0
                .remove(account_id)
                .await?
        }
        AppType::WorkBuddy => {
            let id = account_id.to_owned();
            run_workbuddy(&handle.state::<WorkBuddyAccountState>().0, move |manager| {
                manager.remove(&id)
            })
            .await?;
        }
        AppType::Codebuddy => {
            handle
                .state::<CodebuddyAccountState>()
                .0
                .remove(account_id)
                .await?
        }
        AppType::Claude => {
            handle
                .state::<ClaudeAccountState>()
                .0
                .remove(account_id)
                .await?
        }
        AppType::StepCode => {
            handle
                .state::<StepCodeAccountState>()
                .0
                .remove_account(account_id)
                .await
                .map_err(|e| e.to_string())?;
        }
        _ => unreachable!("official account app"),
    }
    state
        .db
        .delete_provider_rows(app, &cards)
        .map_err(|e| format!("账号已删除，但清理官方账号卡片失败: {e}"))?;
    if *app == AppType::Codex {
        state.db.unbind_codex_managed_accounts(&[account_id.to_owned()]).map_err(|error| {
            format!("账号已删除，但 Codex 供应商解绑失败；请切换其他账号卡片或前往授权中心重新登录: {error}")
        })?;
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
#[tauri::command(rename_all = "camelCase")]
pub async fn auth_set_default_account(
    app: tauri::AppHandle,
    auth_provider: String,
    account_id: String,
    app_state: State<'_, AppState>,
    copilot_state: State<'_, CopilotAuthState>,
    codex_state: State<'_, CodexOAuthState>,
    xai_state: State<'_, XaiOAuthState>,
    agy_state: State<'_, AgyAccountState>,
    grokbuild_desktop_state: State<'_, GrokBuildDesktopAccountState>,
    workbuddy_state: State<'_, WorkBuddyAccountState>,
    codebuddy_state: State<'_, CodebuddyAccountState>,
    _claude_state: State<'_, ClaudeAccountState>,
    stepcode_state: State<'_, StepCodeAccountState>,
) -> Result<(), String> {
    let auth_provider = ensure_auth_provider(&auth_provider)?;
    let result = match auth_provider {
        AUTH_PROVIDER_GITHUB_COPILOT => {
            let auth_manager = copilot_state.0.write().await;
            auth_manager
                .set_default_account(&account_id)
                .await
                .map_err(|e| e.to_string())
        }
        AUTH_PROVIDER_CODEX_OAUTH => {
            let auth_manager = &codex_state.0;
            auth_manager
                .set_default_account(&account_id)
                .await
                .map_err(|e| e.to_string())
        }
        AUTH_PROVIDER_XAI_OAUTH => {
            let auth_manager = xai_state.0.write().await;
            auth_manager
                .set_default_account(&account_id)
                .await
                .map_err(|e| e.to_string())
        }
        AUTH_PROVIDER_AGY_OAUTH => {
            let state = app_state.inner().clone();
            let accounts = agy_state.0.clone();
            let target_account = account_id.clone();
            let mut provider_changed = tauri::async_runtime::spawn_blocking(move || {
                agy_direct::switch_account(&state, &accounts, &target_account)
                    .map_err(|e| e.to_string())
            })
            .await
            .map_err(|e| e.to_string())??;
            if !provider_changed {
                provider_changed = crate::services::provider::official_account_cards::sync_agy_official_current_for_account(
                    app_state.inner(),
                    &account_id,
                    None,
                )
                .await
                .map_err(|e| e.to_string())?;
            }
            if provider_changed {
                crate::commands::official_cards_sync::emit_official_cards_updated(
                    &app,
                    &AppType::Agy,
                );
                crate::tray::refresh_tray_menu(&app);
            }
            Ok(())
        }
        // 还原这个账号的那组凭据文件（要求对应版本已退出，且属于当前选中的版本）
        AUTH_PROVIDER_WORKBUDDY_ACCOUNT => {
            let edition = crate::workbuddy_config::current_edition();
            run_workbuddy(&workbuddy_state.0, move |manager| {
                manager.switch_to_in_edition(&account_id, edition)
            })
            .await
        }
        // 切 Grok Build Desktop 登录快照（要求桌面端已手动关闭）
        AUTH_PROVIDER_GROKBUILD_DESKTOP => {
            run_grokbuild_desktop(&grokbuild_desktop_state.0, move |manager| {
                manager.switch_to(&account_id)
            })
            .await
        }
        // 切 CodeBuddy 的全局登录（写凭据文件并清理站点缓存，运行中的 CLI 会自己换号；跨站切换要先退出它）
        AUTH_PROVIDER_CODEBUDDY_OAUTH => codebuddy_state
            .0
            .switch_to(&account_id)
            .await
            .map_err(|e| e.to_string()),
        AUTH_PROVIDER_CLAUDE_OFFICIAL => {
            let _ = account_id;
            Err("Claude accounts are used through the official provider card bound to them".into())
        }
        // 切 Step Code 的全局登录（写 auth.json["step"] + step-login.json）
        AUTH_PROVIDER_STEPCODE_OAUTH => stepcode_state
            .0
            .switch_to(&account_id)
            .await
            .map_err(|e| e.to_string()),
        _ => unreachable!(),
    };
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
        AUTH_PROVIDER_GROKBUILD_DESKTOP => Err("Grok Build Desktop 账号请逐个删除".to_string()),
        // CodeBuddy 账号只能逐个删除，没有「删除全部」
        AUTH_PROVIDER_CODEBUDDY_OAUTH => Err("WorkBuddy Code 账号请逐个删除".to_string()),
        // Step Code 账号只能逐个删除，没有「删除全部」
        AUTH_PROVIDER_STEPCODE_OAUTH => Err("Step Code 账号请逐个删除".to_string()),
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
    // Credentials may already be removed even if refreshing the live client failed.
    if let Some(app_type) =
        crate::services::provider::official_account_cards::app_for_auth_provider(auth_provider)
    {
        crate::commands::official_cards_sync::emit_official_cards_updated(&app, &app_type);
    }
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
            format!("托管账号已登出，但 Codex 供应商解绑失败；请切换其他账号卡片或前往授权中心重新登录: {error}")
        })?;
    Ok(())
}
