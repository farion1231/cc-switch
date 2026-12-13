use crate::error::AppError;
use indexmap::IndexMap;
use std::str::FromStr;

use tauri::State;

use super::run_db_task;
use crate::app_config::AppType;
use crate::services::McpService;
use crate::store::AppState;

/// Start a bounded, one-shot batch only while the MCP page is mounted.
#[tauri::command]
pub async fn start_mcp_connectivity_checks(
    state: State<'_, AppState>,
    server_ids: Vec<String>,
    on_result: tauri::ipc::Channel<crate::services::mcp_connectivity::ConnectivityResult>,
) -> Result<String, String> {
    let servers = run_db_task(&state, McpService::get_all_servers).await?;
    Ok(crate::services::mcp_connectivity::start_checks(
        // Use the page's enabled selection: app toggles update it optimistically,
        // so the database's enablement flags can still lag behind the UI.
        servers
            .into_iter()
            .filter(|(id, _)| server_ids.contains(id))
            .map(|(_, server)| server)
            .collect(),
        move |result| on_result.send(result).is_ok(),
    ))
}

#[tauri::command]
pub fn cancel_mcp_connectivity_checks(batch_id: String) {
    crate::services::mcp_connectivity::cancel_checks(&batch_id);
}

// ============================================================================
// v3.7.0 新增：统一 MCP 管理命令
// ============================================================================

use crate::app_config::McpServer;

/// 获取所有 MCP 服务器（统一结构）
#[tauri::command]
pub async fn get_mcp_servers(
    state: State<'_, AppState>,
) -> Result<IndexMap<String, McpServer>, AppError> {
    McpService::get_all_servers(&state)
}

/// 库里读不出来的 MCP 服务器（只给界面展示、删除）。
#[tauri::command]
pub async fn get_unreadable_mcp_servers(
    state: State<'_, AppState>,
) -> Result<Vec<crate::database::UnreadableEntry>, AppError> {
    McpService::list_unreadable(&state)
}

/// Discover unmanaged user-level MCPs without importing or writing live config.
#[tauri::command]
pub async fn scan_unmanaged_mcp_servers(
    state: State<'_, AppState>,
) -> Result<crate::services::mcp::McpDiscoveryResult, String> {
    run_db_task(&state, |state| {
        McpService::scan_unmanaged(state).map_err(|e| e.to_string())
    })
    .await
}

#[tauri::command]
pub async fn upsert_mcp_server(
    state: State<'_, AppState>,
    server: McpServer,
) -> Result<(), AppError> {
    let server_id = server.id.clone();
    let was_agy = state
        .db
        .get_all_mcp_servers()
        .ok()
        .and_then(|servers| servers.get(&server_id).map(|prev| prev.apps.agy))
        .unwrap_or(false);
    let now_agy = server.apps.agy;
    let skip_wsl = crate::services::mcp::windows_only_mcp_spec(&server.server);
    McpService::upsert_server(&state, server)?;
    if was_agy && !now_agy {
        crate::app_targets::sync::spawn_remove_mcp(&state, server_id, vec![AppType::Agy], skip_wsl);
    }
    crate::app_targets::sync::spawn_after_change(
        &state,
        crate::app_targets::sync::all_supported(),
        crate::app_targets::sync::SyncKind::Mcp,
    );
    Ok(())
}

#[tauri::command]
pub async fn delete_mcp_server(state: State<'_, AppState>, id: String) -> Result<bool, AppError> {
    let skip_wsl = state
        .db
        .get_all_mcp_servers()
        .ok()
        .and_then(|servers| servers.get(&id).cloned())
        .is_some_and(|server| crate::services::mcp::windows_only_mcp_spec(&server.server));
    let deleted = McpService::delete_server(&state, &id)?;
    if deleted {
        crate::app_targets::sync::spawn_remove_mcp(
            &state,
            id,
            crate::app_targets::sync::all_supported(),
            skip_wsl,
        );
    }
    Ok(deleted)
}

/// 切换 MCP 服务器在指定应用的启用状态
#[tauri::command]
pub async fn toggle_mcp_app(
    state: State<'_, AppState>,
    server_id: String,
    app: String,
    enabled: bool,
) -> Result<(), AppError> {
    let app_ty = AppType::from_str(&app)?;
    let skip_wsl = !enabled
        && state
            .db
            .get_all_mcp_servers()
            .ok()
            .and_then(|servers| servers.get(&server_id).cloned())
            .is_some_and(|server| crate::services::mcp::windows_only_mcp_spec(&server.server));
    McpService::toggle_app_locked(&state, &server_id, app_ty.clone(), enabled).await?;
    if enabled {
        crate::app_targets::sync::spawn_after_change(
            &state,
            vec![app_ty],
            crate::app_targets::sync::SyncKind::Mcp,
        );
    } else {
        crate::app_targets::sync::spawn_remove_mcp(&state, server_id, vec![app_ty], skip_wsl);
    }
    Ok(())
}

/// 从所有应用导入 MCP 服务器（复用已有的导入逻辑）。
/// 传 `ids` 时只导入这些名字（MCP 页勾选导入），不传时导入全部。
#[tauri::command]
pub async fn import_mcp_from_apps(
    state: State<'_, AppState>,
    ids: Option<Vec<String>>,
) -> Result<usize, AppError> {
    let selection = ids.map(|ids| ids.into_iter().collect::<std::collections::HashSet<_>>());
    McpService::import_selected(&state, selection.as_ref())
}

/// 按数据库里的开关把 MCP 重新写进各应用的 live 配置，逐应用返回结果。
///
/// `apps` 缺省或为空时同步全部受管应用。每个应用先拿它的切换锁再写，
/// 和切换供应商互斥；单个应用失败（如配置文件解析失败）不影响其余应用。
#[tauri::command]
pub async fn resync_mcp_to_apps(
    state: State<'_, AppState>,
    apps: Option<Vec<String>>,
) -> Result<Vec<crate::services::mcp::McpAppSyncOutcome>, String> {
    let targets = McpService::resync_targets(apps.as_deref())?;
    let sync_apps = targets.clone();
    let mut outcomes = Vec::with_capacity(targets.len());
    for app in targets {
        let _guard = state.proxy_service.lock_switch_for_app(app.as_str()).await;
        outcomes.push(McpService::resync_app(&state, &app));
    }
    crate::app_targets::sync::spawn_after_change(
        &state,
        sync_apps,
        crate::app_targets::sync::SyncKind::Mcp,
    );
    Ok(outcomes)
}
