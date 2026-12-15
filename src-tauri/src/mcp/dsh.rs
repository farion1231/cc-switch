use crate::app_config::{McpApps, McpServer};
use crate::error::AppError;
use crate::store::AppState;
use serde_json::{json, Value};

pub(crate) use crate::dsh_config::DshMcpChange as DshChange;

pub(crate) fn sync(id: &str, change: DshChange<'_>) -> Result<(), AppError> {
    sync_and_commit(id, change, || Ok(()))
}

pub(crate) fn sync_and_commit<T>(
    id: &str,
    change: DshChange<'_>,
    commit: impl FnOnce() -> Result<T, AppError>,
) -> Result<T, AppError> {
    crate::dsh_config::sync_mcp_and_commit(id, change, commit)
}

pub(crate) fn remove_disabled_if_managed(id: &str, spec: &Value) -> Result<(), AppError> {
    crate::dsh_config::remove_disabled_mcp_if_managed(id, spec)
}

pub(crate) fn is_disabled_managed(id: &str, spec: &Value) -> Result<bool, AppError> {
    crate::dsh_config::is_disabled_managed_mcp(id, spec)
}

pub(crate) fn can_sync_spec(id: &str, spec: &Value) -> bool {
    crate::dsh_config::validate_mcp_spec_for_sync(id, spec).is_ok()
}

pub(crate) fn discover_ids() -> Result<Vec<String>, AppError> {
    Ok(crate::dsh_config::mcp_entries()?
        .into_iter()
        .filter_map(|entry| {
            let config = entry.get("config")?;
            let id = config.get("serverName")?.as_str()?.to_owned();
            let mut spec = serde_json::to_value(config).ok()?;
            let object = spec.as_object_mut()?;
            let transport = object.remove("transport")?;
            object.remove("serverName");
            object.insert(
                "type".into(),
                match transport.as_str()? {
                    "stdio" => json!("stdio"),
                    "streamable-http" => json!("http"),
                    _ => return None,
                },
            );
            super::validation::validate_server_spec(&spec).ok()?;
            Some(id)
        })
        .collect())
}

pub(crate) fn import(
    state: &AppState,
    selection: super::ImportSelection<'_>,
) -> Result<usize, AppError> {
    let (mut existing, unreadable) = state
        .db
        .get_mcp_server_rows()?
        .into_readable_and_unreadable_ids();
    let mut count = 0;
    for entry in crate::dsh_config::mcp_entries()? {
        let Some(id) = entry["config"]["serverName"].as_str() else {
            continue;
        };
        if super::outside_selection(selection, id) {
            continue;
        }
        if unreadable.iter().any(|stored| stored == id) {
            log::warn!("Skipping Dsh MCP import of '{id}': the stored server is unreadable");
            continue;
        }
        let Ok(mut spec) = serde_json::to_value(&entry["config"]) else {
            continue;
        };
        let Some(object) = spec.as_object_mut() else {
            continue;
        };
        let transport = object.remove("transport").unwrap_or(Value::Null);
        object.remove("serverName");
        object.insert(
            "type".into(),
            match transport.as_str() {
                Some("stdio") => json!("stdio"),
                Some("streamable-http") => json!("http"),
                _ => continue,
            },
        );
        if super::validation::validate_server_spec(&spec).is_err() {
            continue;
        }
        let mut server = if let Some(server) = existing.shift_remove(id) {
            // Import never overwrites a different server's transport or managed state.
            let fields = ["command", "args", "env", "cwd", "url", "headers"];
            if super::validation::spec_transport_type(&server.server)
                != super::validation::spec_transport_type(&spec)
                || fields
                    .iter()
                    .any(|field| server.server.get(*field) != spec.get(*field))
            {
                continue;
            }
            server
        } else {
            count += 1;
            McpServer {
                id: id.into(),
                name: id.into(),
                server: spec,
                apps: McpApps::default(),
                description: None,
                homepage: None,
                docs: None,
                tags: vec![],
            }
        };
        server.apps.dsh = entry["disabled"].as_bool() != Some(true);
        state.db.save_mcp_server(&server)?;
    }
    Ok(count)
}
