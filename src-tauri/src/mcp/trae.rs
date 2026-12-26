//! Trae 的用户级 MCP：`<data dir>/mcp.json`（默认 `~/.trae/mcp.json`，
//! 可用 `TRAE_CONFIG_DIR` 覆盖）。
//!
//! 格式与 WorkBuddy / CodeBuddy 相同：`{"mcpServers": {"<name>": {...}}}`。
//! 写入时只替换传输字段，条目上的其他字段、用户自己加的服务器和顶层其他
//! 字段都原样保留。
//!
//! 注：Trae 桌面端自身的 MCP 落盘机制尚未在本机核实，这里先按与 WorkBuddy
//! 一致的「读-改-写 `~/.trae/mcp.json`」实现；若 Trae 实际读别的文件，只需
//! 改 `config_path()` 一行。
use crate::app_config::{McpApps, McpServer};
use crate::config::atomic_write_private;
use crate::error::AppError;
use crate::store::AppState;
use serde_json::{json, Value};
use std::{fs, path::Path, path::PathBuf, sync::Mutex};

static WRITE_LOCK: Mutex<()> = Mutex::new(());
const TRANSPORT_FIELDS: [&str; 7] = ["type", "command", "args", "env", "cwd", "url", "headers"];

pub(crate) fn config_path() -> PathBuf {
    crate::trae_config::data_dir().join("mcp.json")
}

fn read(path: &Path) -> Result<Value, AppError> {
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(json!({"mcpServers": {}})),
        Err(e) => return Err(AppError::io(path, e)),
    };
    let text = text.trim_start_matches('\u{feff}').trim();
    if text.is_empty() {
        return Ok(json!({"mcpServers": {}}));
    }
    let value: Value =
        serde_json::from_str(text).map_err(|_| AppError::Config("Invalid Trae MCP JSON".into()))?;
    if !value.is_object() || value.get("mcpServers").is_some_and(|v| !v.is_object()) {
        return Err(AppError::Config("Invalid Trae mcpServers object".into()));
    }
    Ok(value)
}

fn is_connector(entry: &Value) -> bool {
    entry.get("managedBy").and_then(Value::as_str) == Some("connector")
}

pub fn sync(id: &str, spec: Option<&Value>) -> Result<(), AppError> {
    sync_and_commit(id, spec, || Ok(()))
}

pub(crate) fn sync_and_commit<T>(
    id: &str,
    spec: Option<&Value>,
    commit: impl FnOnce() -> Result<T, AppError>,
) -> Result<T, AppError> {
    let _guard = crate::sync_utils::lock_file_operation(&WRITE_LOCK);
    let path = config_path();
    crate::mcode_config::write_and_commit(&path, || sync_file(&path, id, spec), commit)
}

fn sync_file(path: &Path, id: &str, spec: Option<&Value>) -> Result<(), AppError> {
    let mut document = read(path)?;
    let present = document
        .get("mcpServers")
        .and_then(|servers| servers.get(id))
        .is_some();
    if spec.is_none() && !present {
        return Ok(());
    }
    if document.get("mcpServers").is_none() {
        document["mcpServers"] = json!({});
    }
    let servers = document["mcpServers"].as_object_mut().unwrap();
    if servers.get(id).is_some_and(is_connector) {
        return Err(AppError::InvalidInput(format!(
            "Trae MCP server '{id}' is managed by a Trae connector"
        )));
    }
    match spec {
        Some(spec) => {
            let native = unified_spec(spec);
            super::validation::validate_server_spec(&native)?;
            let mut merged = servers.get(id).cloned().unwrap_or_else(|| json!({}));
            let object = merged
                .as_object_mut()
                .ok_or_else(|| AppError::Config("Invalid Trae MCP entry".into()))?;
            for field in TRANSPORT_FIELDS {
                object.remove(field);
            }
            object.remove("disabled");
            object.extend(native.as_object().cloned().unwrap_or_default());
            servers.insert(id.into(), merged);
        }
        None => {
            servers.remove(id);
        }
    }
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| AppError::io(parent, e))?;
    }
    let json = serde_json::to_string_pretty(&document)
        .map_err(|e| AppError::JsonSerialize { source: e })?;
    atomic_write_private(path, format!("{json}\n").as_bytes())
}

/// Read importable names without modifying the native file or database.
pub(crate) fn discover_ids() -> Result<Vec<String>, AppError> {
    let document = read(&config_path())?;
    Ok(document["mcpServers"]
        .as_object()
        .into_iter()
        .flatten()
        .filter(|(_, native)| {
            !is_connector(native)
                && super::validation::validate_server_spec(&transport_spec(native)).is_ok()
        })
        .map(|(id, _)| id.clone())
        .collect())
}

pub fn import(state: &AppState, selection: super::ImportSelection<'_>) -> Result<usize, AppError> {
    let document = read(&config_path())?;
    let (mut existing, unreadable) = state
        .db
        .get_mcp_server_rows()?
        .into_readable_and_unreadable_ids();
    let mut count = 0;
    let mut skipped = Vec::new();
    for (id, native) in document
        .get("mcpServers")
        .and_then(Value::as_object)
        .into_iter()
        .flatten()
    {
        if super::outside_selection(selection, id) {
            continue;
        }
        if unreadable.contains(id) {
            skipped.push(format!("'{id}': stored server is unreadable"));
            continue;
        }
        if is_connector(native) {
            continue;
        }
        let spec = transport_spec(native);
        if super::validation::validate_server_spec(&spec).is_err() {
            skipped.push(format!("'{id}': invalid transport configuration"));
            continue;
        }
        let enabled = native.get("disabled").and_then(Value::as_bool) != Some(true);
        let server = if let Some(mut server) = existing.shift_remove(id) {
            if transport_spec(&server.server) != spec {
                skipped.push(format!("'{id}': conflicts with an existing server"));
                continue;
            }
            server.apps.trae = enabled;
            server
        } else {
            count += 1;
            McpServer {
                id: id.clone(),
                name: id.clone(),
                server: spec,
                apps: McpApps {
                    trae: enabled,
                    ..Default::default()
                },
                description: native
                    .get("description")
                    .and_then(Value::as_str)
                    .filter(|text| !text.trim().is_empty())
                    .map(str::to_string),
                homepage: None,
                docs: None,
                tags: vec![],
            }
        };
        state.db.save_mcp_server(&server)?;
    }
    if skipped.is_empty() {
        Ok(count)
    } else {
        Err(AppError::InvalidInput(format!(
            "Imported {count} Trae MCP servers; skipped {}. Native configurations were preserved.",
            skipped.join("; ")
        )))
    }
}

/// 只保留传输相关字段的统一格式，用于导入和冲突比较。
fn transport_spec(spec: &Value) -> Value {
    let mut spec = unified_spec(spec);
    if let Some(object) = spec.as_object_mut() {
        object.retain(|key, _| TRANSPORT_FIELDS.contains(&key.as_str()));
    }
    spec
}

/// 补齐 `type`：Trae 和 CC Switch 都用 `stdio` / `http` / `sse`；`streamable-http`
/// 是同一种传输的别名。
fn unified_spec(native: &Value) -> Value {
    let mut spec = native.clone();
    let Some(object) = spec.as_object_mut() else {
        return spec;
    };
    match object.get("type").and_then(Value::as_str) {
        Some("streamable-http" | "streamableHttp" | "remote") => {
            object.insert("type".into(), json!("http"));
        }
        Some(_) => {}
        None if object.contains_key("command") => {
            object.insert("type".into(), json!("stdio"));
        }
        None if object.contains_key("url") => {
            object.insert("type".into(), json!("http"));
        }
        None => {}
    }
    spec
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn syncs_and_removes_trae_mcp_server() {
        // 用独立目录 + 进程级锁，避免和别的 trae 测试（如 services::trae_account）抢同一份文件。
        let _guard = crate::trae_config::TRAE_ENV_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let dir = tempfile::tempdir().unwrap();
        std::env::set_var("TRAE_CONFIG_DIR", dir.path());
        let path = config_path();
        sync(
            "fs",
            Some(&json!({"command": "npx", "args": ["-y", "fs-mcp"]})),
        )
        .unwrap();
        let doc: Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(doc["mcpServers"]["fs"]["command"], "npx");

        sync("fs", None).unwrap();
        let doc: Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        assert!(doc["mcpServers"].get("fs").is_none());
        std::env::remove_var("TRAE_CONFIG_DIR");
    }
}
