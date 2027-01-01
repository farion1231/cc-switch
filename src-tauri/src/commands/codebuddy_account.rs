//! CodeBuddy 官方账号的状态与专用命令（列号、删号走授权中心的通用 `auth_*` 命令；
//! 切号由供应商列表里官方登录卡的「添加」发起，见 [`codebuddy_account_switch_provider`]；
//! 授权中心账号「⋯」里的切号走通用的 `auth_set_default_account`，两边落到同一个 `switch_to`）。

use std::sync::Arc;

use crate::app_config::AppType;
use crate::commands::auth::{map_codebuddy_account, ManagedAuthAccount};
use crate::error::AppError;
use crate::services::codebuddy_account::{
    CodebuddyAccountManager, CodebuddyLiveSummary, CodebuddyQuota,
};
use crate::store::AppState;

pub struct CodebuddyAccountState(pub Arc<CodebuddyAccountManager>);

/// 终端里跑的命令：没登录时 CLI 直接进登录界面。优先用解析出的绝对路径，绕开终端 PATH 里
/// 已失效的版本管理器 shim；找不到安装时交给终端自己找，见 [`login_command_for`]。
fn login_command() -> String {
    let program = crate::commands::misc::tool_discovery::locate_cli_for_terminal("codebuddy");
    login_command_for(program.as_deref())
}

/// 终端里也没有 `codebuddy`（常见于只装了 CodeBuddy IDE）时显示的提示。批处理文件不带编码
/// 声明，中文会乱码，所以和脚本里其他提示一样用英文；括号会打断批处理的 `if (...)`，别加。
const CLI_MISSING_HINT: &str = "[cc-switch] WorkBuddy Code CLI is not installed. WorkBuddy Code IDE alone is not enough to sign in here. Install WorkBuddy Code from the Apps page in CC Switch, then add the account again.";

/// `None` 只说明 CC Switch 没找到，不等于没装：终端的 PATH 可能比 GUI 进程的多。所以照常开终端，
/// 由终端判断，确实没有才显示提示。`where.exe` 没找到时返回 1，其他值是它自己没跑成，照常运行。
#[cfg(target_os = "windows")]
fn login_command_for(program: Option<&std::path::Path>) -> String {
    match program {
        Some(path) => format!("call \"{}\"", path.display()),
        None => format!(
            "\"%SystemRoot%\\System32\\where.exe\" codebuddy >nul 2>&1\r\nif \"%ERRORLEVEL%\"==\"1\" (echo {CLI_MISSING_HINT}) else (call codebuddy)"
        ),
    }
}

#[cfg(not(target_os = "windows"))]
fn login_command_for(program: Option<&std::path::Path>) -> String {
    // 单引号包住，内部的单引号按 '\'' 转义
    fn quote(value: &std::path::Path) -> String {
        format!("'{}'", value.display().to_string().replace('\'', "'\\''"))
    }
    match program {
        // `codebuddy` 是 `#!/usr/bin/env node` 脚本：把它所在目录（同一个 Node 安装的 bin）
        // 放到 PATH 最前，`node` 也不会再落到失效的 shim 上
        Some(path) => match path.parent() {
            Some(dir) => format!("PATH={}:\"$PATH\" {}", quote(dir), quote(path)),
            None => quote(path),
        },
        None => format!(
            "if command -v codebuddy >/dev/null 2>&1; then codebuddy; else echo '{CLI_MISSING_HINT}'; fi"
        ),
    }
}

/// 打开用户首选终端运行 `codebuddy`，让用户在里面登录。
pub(crate) async fn open_codebuddy_login_terminal() -> Result<(), String> {
    tokio::task::spawn_blocking(|| {
        crate::commands::terminal_launch::launch_terminal_running(
            &login_command(),
            "codebuddy_login",
        )
    })
    .await
    .map_err(|e| format!("launch task join error: {e}"))?
}

#[cfg(test)]
mod tests {
    use super::{login_command_for, CLI_MISSING_HINT};

    /// 用给定的 PATH 真跑一遍「没找到 CLI」时的命令，返回输出。
    fn run_without_located_cli(path_dir: &std::path::Path) -> String {
        let command = login_command_for(None);
        #[cfg(not(target_os = "windows"))]
        let output = std::process::Command::new("/bin/sh")
            .args(["-c", &command])
            .env("PATH", path_dir)
            .output()
            .unwrap();
        #[cfg(target_os = "windows")]
        let output = {
            // where.exe 也搜当前目录，给它一个空的
            let cwd = tempfile::tempdir().unwrap();
            let bat = path_dir.join("run.bat");
            std::fs::write(&bat, format!("@echo off\r\n{command}\r\n")).unwrap();
            std::process::Command::new("cmd")
                .arg("/C")
                .arg(&bat)
                .current_dir(cwd.path())
                .env("PATH", path_dir)
                .output()
                .unwrap()
        };
        String::from_utf8_lossy(&output.stdout).trim().to_string()
    }

    #[test]
    fn codebuddy_login_lets_the_terminal_decide_whether_the_cli_is_missing() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(run_without_located_cli(dir.path()), CLI_MISSING_HINT);

        // CC Switch 没找到、终端 PATH 里有：照常运行，不显示提示
        #[cfg(not(target_os = "windows"))]
        {
            use std::os::unix::fs::PermissionsExt;
            let cli = dir.path().join("codebuddy");
            std::fs::write(&cli, "#!/bin/sh\necho signed-in\n").unwrap();
            std::fs::set_permissions(&cli, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        #[cfg(target_os = "windows")]
        std::fs::write(
            dir.path().join("codebuddy.cmd"),
            "@echo off\r\necho signed-in\r\n",
        )
        .unwrap();
        assert_eq!(run_without_located_cli(dir.path()), "signed-in");
    }

    #[cfg(not(target_os = "windows"))]
    #[test]
    fn codebuddy_login_command_quotes_the_resolved_path() {
        use std::path::Path;
        assert_eq!(
            login_command_for(Some(Path::new("/opt/node/bin/codebuddy"))),
            "PATH='/opt/node/bin':\"$PATH\" '/opt/node/bin/codebuddy'"
        );
        assert_eq!(
            login_command_for(Some(Path::new("/tmp/it's/codebuddy"))),
            "PATH='/tmp/it'\\''s':\"$PATH\" '/tmp/it'\\''s/codebuddy'"
        );
    }
}

/// CodeBuddy 凭据文件现在的状态：没登录 / 已登出 / 登着已收录或未收录的号 / 格式认不出。
#[tauri::command]
pub async fn codebuddy_account_live(
    state: tauri::State<'_, CodebuddyAccountState>,
) -> Result<CodebuddyLiveSummary, String> {
    state.0.live_summary().await.map_err(|e| e.to_string())
}

/// 收录 CodeBuddy 当前登录的账号（已收录就更新副本）。
#[tauri::command]
pub async fn codebuddy_account_import_current(
    app: tauri::AppHandle,
    state: tauri::State<'_, CodebuddyAccountState>,
    app_state: tauri::State<'_, AppState>,
) -> Result<ManagedAuthAccount, String> {
    let account = state.0.import_current().await.map_err(|e| e.to_string())?;
    // 刚收录的就是 CodeBuddy 现在登着的号
    let current = Some(account.id.clone());
    let mapped = map_codebuddy_account(account, current.as_deref());
    crate::commands::official_cards_sync::sync_official_cards_and_emit(
        &app,
        app_state.inner(),
        &AppType::Codebuddy,
        None,
        true,
    )
    .await;
    Ok(mapped)
}

/// 登录等待中「重新打开终端」：只再开一个终端，不重置这次登录。
#[tauri::command]
pub async fn codebuddy_account_open_login_terminal() -> Result<(), String> {
    open_codebuddy_login_terminal().await
}

/// 官方登录卡绑定的账号；不是官方卡、没绑账号时说清楚原因。
fn official_card_account_id(provider: &crate::provider::Provider) -> Result<String, AppError> {
    if !crate::codebuddy_config::is_official_provider(provider) {
        return Err(AppError::localized(
            "codebuddy.official.not_official",
            "这张卡不是 WorkBuddy Code 官方登录卡",
            "This card is not a WorkBuddy Code official sign-in card",
        ));
    }
    crate::codebuddy_config::official_account_id(provider).ok_or_else(|| {
        AppError::localized(
            "codebuddy.official.unbound",
            "这张卡还没有选择 WorkBuddy Code 账号，请编辑卡片选择一个",
            "This card has no WorkBuddy Code account yet; edit it and choose one",
        )
    })
}

/// 供应商列表里官方登录卡的「添加」：把 CodeBuddy 的全局登录换成卡片绑定的账号，这张卡
/// 就成了「已添加」，原来那张自动回到「可添加」（切号的锁、吸收、原子写、读回核对都在
/// `switch_to` 里）。返回切到的账号 ID。
#[tauri::command(rename_all = "camelCase")]
pub async fn codebuddy_account_switch_provider(
    provider_id: String,
    app_state: tauri::State<'_, AppState>,
    state: tauri::State<'_, CodebuddyAccountState>,
) -> Result<String, String> {
    let provider = app_state
        .db
        .get_provider_by_id(&provider_id, &AppType::Codebuddy)
        .map_err(|e| e.to_string())?
        .ok_or_else(|| format!("供应商 {provider_id} 不存在"))?;
    let account_id = official_card_account_id(&provider).map_err(|e| e.to_string())?;
    state
        .0
        .switch_to(&account_id)
        .await
        .map_err(|e| e.to_string())?;
    Ok(account_id)
}

/// 授权中心账号行的套餐与积分：用这个账号副本里的令牌只读查询，不切号、不续期。
/// 5 分钟内重复查询走缓存，`force` 为 true（手动刷新）时跳过缓存。
#[tauri::command(rename_all = "camelCase")]
pub async fn codebuddy_account_quota(
    account_id: String,
    lang: Option<String>,
    force: Option<bool>,
    state: tauri::State<'_, CodebuddyAccountState>,
) -> Result<CodebuddyQuota, String> {
    state
        .0
        .quota(
            &account_id,
            lang.as_deref().unwrap_or("zh"),
            force.unwrap_or(false),
        )
        .await
        .map_err(|e| e.to_string())
}
