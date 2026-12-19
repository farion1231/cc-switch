//! Shared reconciliation for native JSON MCP documents.
//!
//! Adapters own the native file format, while this module owns the common
//! import semantics: selection, conflict detection, app enablement and the
//! final skipped-entry report.

use crate::app_config::{McpApps, McpServer};
use crate::error::AppError;
use crate::store::AppState;
use serde_json::{Map, Value};

use super::ImportSelection;

pub(crate) trait ImportAdapter {
    fn import_label(&self) -> &'static str;
    fn unified_spec(&self, native: &Value) -> Value;
    fn transport_fields(&self) -> &'static [&'static str];
    /// Native boolean/state field removed before the unified spec is persisted.
    fn native_state_field(&self) -> &'static str;
    fn enabled(&self, id: &str, native: &Value) -> bool;
    fn set_enabled(&self, apps: &mut McpApps, enabled: bool);

    /// Most adapters report unreadable stored rows in the aggregate error. Qoder
    /// preserves its historical behavior of logging and silently skipping them.
    fn unreadable_warning_subject(&self) -> Option<&'static str> {
        None
    }

    fn transport_spec(&self, spec: &Value) -> Value {
        let mut spec = self.unified_spec(spec);
        if let Some(object) = spec.as_object_mut() {
            object.retain(|key, _| self.transport_fields().contains(&key.as_str()));
        }
        spec
    }
}

pub(crate) fn import_entries(
    state: &AppState,
    selection: ImportSelection<'_>,
    servers: Option<&Map<String, Value>>,
    adapter: &impl ImportAdapter,
) -> Result<usize, AppError> {
    let (mut existing, unreadable) = state
        .db
        .get_mcp_server_rows()?
        .into_readable_and_unreadable_ids();
    let mut count = 0;
    let mut skipped = Vec::new();

    for (id, native) in servers.into_iter().flatten() {
        if super::outside_selection(selection, id) {
            continue;
        }
        if unreadable.contains(id) {
            if let Some(subject) = adapter.unreadable_warning_subject() {
                log::warn!("从 {subject} 导入 MCP 时跳过 '{id}'：库里同名的这一行读不出来");
            } else {
                skipped.push(format!("'{id}': stored server is unreadable"));
            }
            continue;
        }

        let mut spec = adapter.unified_spec(native);
        if super::validation::validate_server_spec(&spec).is_err() {
            skipped.push(format!("'{id}': invalid transport configuration"));
            continue;
        }

        let enabled = adapter.enabled(id, native);
        if let Some(object) = spec.as_object_mut() {
            object.remove(adapter.native_state_field());
        }

        let server = if let Some(mut server) = existing.shift_remove(id) {
            if adapter.transport_spec(&server.server) != adapter.transport_spec(&spec) {
                skipped.push(format!("'{id}': conflicts with an existing server"));
                continue;
            }
            adapter.set_enabled(&mut server.apps, enabled);
            server
        } else {
            count += 1;
            let mut apps = McpApps::default();
            adapter.set_enabled(&mut apps, enabled);
            McpServer {
                id: id.clone(),
                name: id.clone(),
                server: spec,
                apps,
                description: None,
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
            "Imported {count} {} MCP servers; skipped {}. Native configurations were preserved.",
            adapter.import_label(),
            skipped.join("; ")
        )))
    }
}
