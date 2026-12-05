//! WorkBuddy 官方账号的状态与专用命令。列表、切换、删除走授权中心的通用 `auth_*` 命令
//! （provider id `workbuddy_account`），这里只放 WorkBuddy 特有的：收录当前登录、准备登录
//! 另一个账号、查运行状态、打开 WorkBuddy。另有自定义模型表单用的 models.json 占用查询。

use std::sync::Arc;

use crate::commands::auth::{map_workbuddy_account, ManagedAuthAccount};
use crate::error::AppError;
use crate::services::workbuddy_account::{
    WorkBuddyAccountManager, WorkBuddyLiveState, WorkBuddyQuota,
};
use crate::workbuddy_config::WorkBuddyEdition;

pub struct WorkBuddyAccountState(pub Arc<WorkBuddyAccountManager>);

#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkBuddyImportResult {
    pub account: ManagedAuthAccount,
    pub created: bool,
}

/// 账号管理器全是同步文件操作（外加 `ps` 之类的子进程），放到阻塞线程池里跑。
pub(crate) async fn run_workbuddy<T: Send + 'static>(
    manager: &Arc<WorkBuddyAccountManager>,
    job: impl FnOnce(&WorkBuddyAccountManager) -> Result<T, AppError> + Send + 'static,
) -> Result<T, String> {
    let manager = Arc::clone(manager);
    tokio::task::spawn_blocking(move || job(&manager))
        .await
        .map_err(|error| error.to_string())?
        .map_err(|error| error.to_string())
}

/// models.json 里已有的模型 id 及归属：WorkBuddy 里一个模型 id 只能属于一张卡，
/// 添加 / 编辑表单据此跳过或标出被别人占用的 id。
#[tauri::command]
pub async fn workbuddy_model_owners(
) -> Result<Vec<crate::workbuddy_config::WorkBuddyModelOwner>, String> {
    tokio::task::spawn_blocking(crate::workbuddy_config::model_owners)
        .await
        .map_err(|error| error.to_string())?
        .map_err(|error| error.to_string())
}

#[tauri::command(rename_all = "camelCase")]
pub async fn workbuddy_account_live_state(
    edition: Option<WorkBuddyEdition>,
    state: tauri::State<'_, WorkBuddyAccountState>,
) -> Result<WorkBuddyLiveState, String> {
    run_workbuddy(&state.0, move |manager| Ok(manager.live_state_for(edition))).await
}

/// 收录 WorkBuddy 当前登录的账号（已收录的就更新副本）。
#[tauri::command(rename_all = "camelCase")]
pub async fn workbuddy_account_import_current(
    edition: Option<WorkBuddyEdition>,
    state: tauri::State<'_, WorkBuddyAccountState>,
) -> Result<WorkBuddyImportResult, String> {
    run_workbuddy(&state.0, move |manager| {
        let outcome = manager.import_current_for(edition)?;
        let current = manager
            .status_for(Some(outcome.account.edition))?
            .current_account_id;
        let is_current = current.as_deref() == Some(outcome.account.id.as_str());
        Ok(WorkBuddyImportResult {
            account: map_workbuddy_account(outcome.account, is_current),
            created: outcome.created,
        })
    })
    .await
}

/// 收录当前账号后在本机写登出标记，WorkBuddy 下次打开停在登录页（不调用服务端登出）。
/// 传了 `reauth_account_id` 就是「重新登录」这个账号：之后登回它时替换它的旧快照，
/// 结果经 `workbuddy_account_live_state` 的 `reauth` 报一次。
#[tauri::command(rename_all = "camelCase")]
pub async fn workbuddy_account_prepare_new_login(
    reauth_account_id: Option<String>,
    edition: Option<WorkBuddyEdition>,
    state: tauri::State<'_, WorkBuddyAccountState>,
) -> Result<Option<ManagedAuthAccount>, String> {
    run_workbuddy(&state.0, move |manager| {
        let captured = match reauth_account_id.as_deref() {
            Some(account_id) => manager.prepare_reauth_for(account_id, edition)?,
            None => manager.prepare_new_login_for(edition)?,
        };
        Ok(captured.map(|account| map_workbuddy_account(account, false)))
    })
    .await
}

fn resolve_open_edition(edition: Option<WorkBuddyEdition>) -> WorkBuddyEdition {
    edition.unwrap_or_else(crate::workbuddy_config::current_edition)
}

/// 打开指定版本的 WorkBuddy 桌面端（让用户在里面登录）。
#[tauri::command(rename_all = "camelCase")]
pub async fn workbuddy_account_open_app(edition: Option<WorkBuddyEdition>) -> Result<(), String> {
    tokio::task::spawn_blocking(move || open_workbuddy(resolve_open_edition(edition)))
        .await
        .map_err(|error| error.to_string())?
}

fn open_workbuddy(edition: WorkBuddyEdition) -> Result<(), String> {
    let app_name = edition.display_name();
    #[cfg(target_os = "macos")]
    {
        let bundle_id = crate::services::workbuddy_account::mac_bundle_id(edition);
        let opened = |args: &[&str]| {
            std::process::Command::new("open")
                .args(args)
                .stdin(std::process::Stdio::null())
                .status()
                .is_ok_and(|status| status.success())
        };
        if opened(&["-b", bundle_id]) || opened(&["-a", app_name]) {
            return Ok(());
        }
    }
    #[cfg(windows)]
    {
        if let Some(exe) =
            crate::services::workbuddy_account::detect_workbuddy_executable_for(edition)
        {
            if std::process::Command::new(&exe).spawn().is_ok() {
                return Ok(());
            }
        }
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        if let Some(bin) =
            crate::services::workbuddy_account::detect_workbuddy_executable_for(edition)
        {
            if std::process::Command::new(&bin)
                .stdin(std::process::Stdio::null())
                .spawn()
                .is_ok()
            {
                return Ok(());
            }
        }
        let fallback_bin = match edition {
            WorkBuddyEdition::Cn => "workbuddy",
            WorkBuddyEdition::Global => "workbuddy-ai",
        };
        if std::process::Command::new(fallback_bin)
            .stdin(std::process::Stdio::null())
            .spawn()
            .is_ok()
        {
            return Ok(());
        }
    }
    Err(AppError::localized(
        "workbuddy.account.open_failed",
        format!("没能打开 {app_name}，请手动打开。"),
        format!("Couldn't open {app_name}. Open it manually."),
    )
    .to_string())
}

/// 这个 WorkBuddy 账号的套餐与积分。只有 WorkBuddy 正在运行、且它就是当前登着的号时才经
/// WorkBuddy 的本地 IPC 只读查一次（5 分钟内走缓存，`force` 跳过）；其他情况给上次缓存的结果
/// 和没刷新的原因。
#[tauri::command(rename_all = "camelCase")]
pub async fn workbuddy_account_quota(
    account_id: String,
    force: Option<bool>,
    state: tauri::State<'_, WorkBuddyAccountState>,
) -> Result<WorkBuddyQuota, String> {
    crate::services::workbuddy_account::account_quota(
        Arc::clone(&state.0),
        account_id,
        force.unwrap_or(false),
    )
    .await
    .map_err(|error| error.to_string())
}
