//! MiMoCode / MiMo Desktop MCP 同步与导入模块
//!
//! MiMoCode 与 MiMo Desktop 共用 `mimocode.jsonc` 中的 `mcp` 字段，格式与 OpenCode 相同：
//! - `type: "local"`, `command: [cmd, ...args]`, `environment`, `enabled: true`
//! - `type: "remote"`, `url`, `headers`, `enabled: true`

use super::opencode::{convert_from_opencode_format, convert_to_opencode_format};
use super::validation::validate_server_spec;
use crate::app_config::{AppType, McpApps, McpServer};
use crate::error::AppError;
use crate::mimo_config;
use crate::store::AppState;
use serde_json::Value;
use std::sync::Mutex;

static LOCK: Mutex<()> = Mutex::new(());

fn to_native_opt(spec: Option<&Value>) -> Result<Option<Value>, AppError> {
    spec.map(convert_to_opencode_format).transpose()
}

pub fn sync(id: &str, spec: Option<&Value>) -> Result<(), AppError> {
    let _guard = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    mimo_config::set_mcp_server(id, to_native_opt(spec)?)
}

pub(crate) fn sync_and_commit<T>(
    id: &str,
    spec: Option<&Value>,
    commit: impl FnOnce() -> Result<T, AppError>,
) -> Result<T, AppError> {
    let _guard = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    mimo_config::sync_mcp_and_commit(id, to_native_opt(spec)?, commit)
}

pub(crate) fn discover_ids() -> Result<Vec<String>, AppError> {
    let mcp_map = mimo_config::get_mcp_servers()?;
    Ok(mcp_map
        .into_iter()
        .filter(|(_, native)| {
            convert_from_opencode_format(native)
                .is_ok_and(|unified| validate_server_spec(&unified).is_ok())
        })
        .map(|(id, _)| id)
        .collect())
}

pub fn import(state: &AppState, selection: super::ImportSelection<'_>) -> Result<usize, AppError> {
    let mcp_map = mimo_config::get_mcp_servers()?;
    if mcp_map.is_empty() {
        return Ok(0);
    }
    let existing = state.db.get_mcp_server_rows()?;
    let mut changed = 0;

    for (id, native) in mcp_map {
        if super::outside_selection(selection, &id) {
            continue;
        }
        let unified = match convert_from_opencode_format(&native) {
            Ok(spec) => spec,
            Err(err) => {
                log::warn!("Skip invalid MiMo MCP server '{id}': {err}");
                continue;
            }
        };
        if let Err(err) = validate_server_spec(&unified) {
            log::warn!("Skip invalid MiMo MCP server '{id}' after conversion: {err}");
            continue;
        }
        if let Some(mut server) = existing.get(&id)?.cloned() {
            if !server.apps.mimo_desktop {
                server.apps.mimo_desktop = true;
                state.db.save_mcp_server(&server)?;
                changed += 1;
            }
        } else {
            state.db.save_mcp_server(&McpServer {
                id: id.clone(),
                name: id,
                server: unified,
                apps: McpApps::only(&AppType::MimoDesktop),
                description: None,
                homepage: None,
                docs: None,
                tags: Vec::new(),
            })?;
            changed += 1;
        }
    }
    Ok(changed)
}
