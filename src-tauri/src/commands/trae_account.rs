//! Trae 账号（API Key 模式）的命令层。
//!
//! 与 WorkBuddy 账号不同：Trae 的凭据机制未在本机核实，这里只管理 CC
//! Switch 自己维护的 API Key 账号（存 `trae_accounts.json`），不接入
//! 授权中心的托管账号、不做额度 IPC 查询。切换账号 = 把该账号写进
//! `~/.trae/models.json` 里对应的供应商条目（见 `services::trae_account`）。
//! 将来确认 Trae 登录机制后，可在此扩展导入 / 凭据还原。

use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::error::AppError;
use crate::services::trae_account::{TraeAccount, TraeAccountManager};

/// 持有 Trae 账号管理器的状态。
pub struct TraeAccountState(pub Arc<TraeAccountManager>);

/// 前端可见的账号（去掉 Key 以外的敏感信息；Key 仅用于回写 live 配置）。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TraeAccountView {
    pub id: String,
    pub name: String,
    pub url: String,
    /// 脱敏的 Key（只回显后 4 位）。
    pub key_tail: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vendor: Option<String>,
    pub added_at: i64,
    pub is_default: bool,
}

fn mask_key(key: &str) -> String {
    let key = key.trim();
    if key.len() <= 4 {
        return "****".to_string();
    }
    let tail: String = key
        .chars()
        .rev()
        .take(4)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    format!("****{tail}")
}

fn to_view(account: &TraeAccount, is_default: bool) -> TraeAccountView {
    TraeAccountView {
        id: account.id.clone(),
        name: account.name.clone(),
        url: account.url.clone(),
        key_tail: mask_key(&account.api_key),
        vendor: account.vendor.clone(),
        added_at: account.added_at,
        is_default,
    }
}

/// 把同步的文件 / 配置操作放到阻塞线程池里跑（账号管理器全是同步方法）。
pub(crate) async fn run_trae<T: Send + 'static>(
    manager: &Arc<TraeAccountManager>,
    job: impl FnOnce(&TraeAccountManager) -> Result<T, AppError> + Send + 'static,
) -> Result<T, String> {
    let manager = Arc::clone(manager);
    tokio::task::spawn_blocking(move || job(&manager))
        .await
        .map_err(|error| error.to_string())?
        .map_err(|error| error.to_string())
}

/// 列出全部 Trae 账号（含默认标记）。
#[tauri::command]
pub async fn trae_account_list(
    state: tauri::State<'_, TraeAccountState>,
) -> Result<Vec<TraeAccountView>, String> {
    run_trae(&state.0, |manager| {
        let accounts = manager.list_accounts()?;
        let default = manager.default_account_id()?;
        Ok(accounts
            .iter()
            .map(|account| to_view(account, default.as_deref() == Some(&account.id)))
            .collect())
    })
    .await
}

/// 新增 / 更新一个 Trae 账号。
#[tauri::command(rename_all = "camelCase")]
pub async fn trae_account_upsert(
    account_id: String,
    name: String,
    url: String,
    api_key: String,
    vendor: Option<String>,
    state: tauri::State<'_, TraeAccountState>,
) -> Result<TraeAccountView, String> {
    let account = TraeAccount {
        id: account_id.clone(),
        name: name.clone(),
        url: url.clone(),
        api_key: api_key.clone(),
        vendor,
        added_at: 0,
    };
    run_trae(&state.0, move |manager| {
        manager.upsert_account(&account)?;
        let stored = manager.get_account(&account_id)?.ok_or_else(|| {
            AppError::InvalidInput(format!("Trae 账号 '{account_id}' 写入后读不到"))
        })?;
        let default = manager.default_account_id()?;
        Ok(to_view(&stored, default.as_deref() == Some(&account_id)))
    })
    .await
}

/// 删除一个 Trae 账号（若为默认则清空默认指针；不替 Trae 做服务端登出）。
#[tauri::command(rename_all = "camelCase")]
pub async fn trae_account_remove(
    account_id: String,
    state: tauri::State<'_, TraeAccountState>,
) -> Result<bool, String> {
    run_trae(&state.0, move |manager| {
        let removed = manager.remove_account(&account_id)?;
        // 账号删了，把 live 里以它 id 为 key 的供应商条目也清掉
        if removed {
            let _ = crate::trae_config::remove_provider(&account_id);
        }
        Ok(removed)
    })
    .await
}

/// 切换（设为默认）某个 Trae 账号，并写进 `~/.trae/models.json`。
#[tauri::command(rename_all = "camelCase")]
pub async fn trae_account_switch(
    account_id: String,
    state: tauri::State<'_, TraeAccountState>,
) -> Result<(), String> {
    run_trae(&state.0, move |manager| manager.switch_to(&account_id)).await
}
