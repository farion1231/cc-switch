//! WorkBuddy 官方账号的状态与专用命令。列表、切换、删除走授权中心的通用 `auth_*` 命令
//! （provider id `workbuddy_account`），这里只放 WorkBuddy 特有的：收录当前登录、准备登录
//! 另一个账号、查运行状态、打开 WorkBuddy。另有自定义模型表单用的 models.json 占用查询。

use std::sync::Arc;

use crate::commands::auth::{map_workbuddy_account, ManagedAuthAccount};
use crate::error::AppError;
use crate::services::workbuddy_account::{
    WorkBuddyAccountManager, WorkBuddyEdition, WorkBuddyLiveState, WorkBuddyQuota,
    WorkBuddyQuotaSnapshot,
};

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

#[tauri::command]
pub async fn workbuddy_account_live_state(
    state: tauri::State<'_, WorkBuddyAccountState>,
) -> Result<WorkBuddyLiveState, String> {
    let edition = crate::workbuddy_config::current_edition();
    run_workbuddy(&state.0, move |manager| Ok(manager.live_state_for(edition))).await
}

/// 收录当前选中版本 WorkBuddy / WorkBuddy AI 当前登录的账号（已收录的就更新副本）。
#[tauri::command(rename_all = "camelCase")]
pub async fn workbuddy_account_import_current(
    edition: Option<WorkBuddyEdition>,
    app: tauri::AppHandle,
    state: tauri::State<'_, WorkBuddyAccountState>,
    app_state: tauri::State<'_, crate::store::AppState>,
) -> Result<WorkBuddyImportResult, String> {
    let edition = edition.unwrap_or_else(crate::workbuddy_config::current_edition);
    let imported = run_workbuddy(&state.0, move |manager| {
        let outcome = manager.import_current_edition(edition)?;
        let current = manager.status_for(edition)?.current_account_id;
        Ok(WorkBuddyImportResult {
            account: map_workbuddy_account(outcome.account, current.as_deref()),
            created: outcome.created,
        })
    })
    .await?;
    crate::commands::official_cards_sync::sync_official_cards_and_emit(
        &app,
        app_state.inner(),
        &crate::app_config::AppType::WorkBuddy,
        Some(edition),
        true,
    )
    .await;
    Ok(imported)
}

/// 收录当前账号后在本机写登出标记，客户端下次打开停在登录页（不调用服务端登出）。
/// 传了 `reauth_account_id` 就是「重新登录」这个账号：之后登回它时替换它的旧快照，
/// 结果经 `workbuddy_account_live_state` 的 `reauth` 报一次。
#[tauri::command(rename_all = "camelCase")]
pub async fn workbuddy_account_prepare_new_login(
    app: tauri::AppHandle,
    reauth_account_id: Option<String>,
    edition: Option<WorkBuddyEdition>,
    state: tauri::State<'_, WorkBuddyAccountState>,
    app_state: tauri::State<'_, crate::store::AppState>,
) -> Result<Option<ManagedAuthAccount>, String> {
    let fallback_edition = crate::workbuddy_config::current_edition();
    let captured = run_workbuddy(&state.0, move |manager| {
        match reauth_account_id.as_deref() {
            Some(account_id) => manager.prepare_reauth(account_id),
            None => manager.prepare_new_login_edition(edition.unwrap_or(fallback_edition)),
        }
    })
    .await?;
    if let Some(account) = &captured {
        crate::commands::official_cards_sync::sync_official_cards_and_emit(
            &app,
            app_state.inner(),
            &crate::app_config::AppType::WorkBuddy,
            Some(account.edition),
            true,
        )
        .await;
    }
    Ok(captured.map(|account| map_workbuddy_account(account, None)))
}

/// 打开当前选中版本的 WorkBuddy / WorkBuddy AI 桌面端（让用户在里面登录）。
#[tauri::command(rename_all = "camelCase")]
pub async fn workbuddy_account_open_app(edition: Option<WorkBuddyEdition>) -> Result<(), String> {
    let edition = edition.unwrap_or_else(crate::workbuddy_config::current_edition);
    tokio::task::spawn_blocking(move || open_workbuddy_edition(edition))
        .await
        .map_err(|error| error.to_string())?
}

fn open_workbuddy_edition(edition: WorkBuddyEdition) -> Result<(), String> {
    if try_open_workbuddy_edition(edition) {
        return Ok(());
    }
    log::warn!(
        "[WorkBuddyAccount] 没能自动打开桌面端（版本: {:?}）",
        edition
    );
    let app_name = edition.display_name();
    Err(AppError::localized(
        "workbuddy.account.open_failed",
        format!("没能打开 {app_name}，请手动打开。"),
        format!("Couldn't open {app_name}. Open it manually."),
    )
    .to_string())
}

fn try_open_workbuddy_edition(edition: WorkBuddyEdition) -> bool {
    #[cfg(target_os = "macos")]
    {
        let opened = |args: &[&str]| {
            std::process::Command::new("open")
                .args(args)
                .stdin(std::process::Stdio::null())
                .status()
                .is_ok_and(|status| status.success())
        };
        if opened(&["-b", edition.mac_bundle_id()]) {
            return true;
        }
        for app_name in edition.mac_app_names() {
            if opened(&["-a", app_name]) {
                return true;
            }
        }
        false
    }
    #[cfg(windows)]
    {
        let Some(exe) = crate::workbuddy_config::find_windows_exe(edition) else {
            return false;
        };
        std::process::Command::new(&exe)
            .stdin(std::process::Stdio::null())
            .spawn()
            .is_ok()
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        if let Some(bin) = crate::workbuddy_config::find_linux_bin(edition) {
            if std::process::Command::new(bin)
                .stdin(std::process::Stdio::null())
                .spawn()
                .is_ok()
            {
                return true;
            }
        }
        for bin in edition.linux_bin_names() {
            if std::process::Command::new(bin)
                .stdin(std::process::Stdio::null())
                .spawn()
                .is_ok()
            {
                return true;
            }
        }
        false
    }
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

/// 只读本地账号表保存的上次额度快照，不探进程、不连 WBIPC。
/// 授权中心与供应商卡片回显历史额度（含手动模式、非当前号或未运行时）用。
#[tauri::command(rename_all = "camelCase")]
pub async fn workbuddy_account_last_quota(
    account_id: String,
    state: tauri::State<'_, WorkBuddyAccountState>,
) -> Result<Option<WorkBuddyQuotaSnapshot>, String> {
    run_workbuddy(&state.0, move |manager| Ok(manager.last_quota(&account_id))).await
}
