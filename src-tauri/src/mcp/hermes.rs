//! Hermes MCP sync and import module
//!
//! Handles conversion between CC Switch unified MCP format and Hermes config.yaml format.
//!
//! ## Format mapping
//!
//! | CC Switch unified (JSON)                        | Hermes config.yaml (YAML)       |
//! |-------------------------------------------------|---------------------------------|
//! | `{"type":"stdio","command":"npx","args":[...],"env":{}}` | `command: npx`, `args: [...]`, `env: {}` |
//! | `{"type":"sse"/"http","url":"...","headers":{}}` | `url: "..."`, `headers: {}`    |
//!
//! Key differences from Claude format:
//! - Hermes has NO explicit `type` field -- it infers stdio (has `command`) vs HTTP (has `url`)
//! - Hermes connects to a `url` over Streamable HTTP and falls back to SSE; `transport: sse`
//!   makes it use SSE only. Import maps `transport: sse` to `sse` and any other `url` to `http`
//! - Every other field Hermes knows (`enabled`, `timeout`, `tools`, `trust`, ...) is preserved on
//!   merge-on-write and stripped on import

use serde_json::{json, Value};
use std::collections::HashMap;

use crate::app_config::{McpApps, McpServer, MultiAppConfig};
use crate::error::AppError;
use crate::hermes_config;

use super::validation::{spec_transport_type, validate_server_spec};

/// Fields CC Switch owns in a Hermes entry. Everything else belongs to the user or to Hermes
/// (`trust`, `spend_limit`, `ssl_verify`, `auth`, ...) and survives a re-sync untouched.
///
/// `transport` is listed because it follows the connection: [`merge_into_existing_entry`]
/// puts it back when it still applies.
const MANAGED_FIELDS: &[&str] = &["command", "args", "env", "url", "headers", "transport"];

// ============================================================================
// Helper Functions
// ============================================================================

/// Check if Hermes MCP sync should proceed
fn should_sync_hermes_mcp() -> bool {
    hermes_config::get_hermes_dir().exists()
}

// ============================================================================
// Format Conversion: CC Switch -> Hermes
// ============================================================================

/// Convert CC Switch unified format to Hermes format
///
/// Conversion rules:
/// - `stdio`: output `command`, `args`, `env` (strip `type` field)
/// - `sse`/`http`: output `url`, `headers` (strip `type` field)
/// - Always add `enabled: true`
fn convert_to_hermes_format(spec: &Value) -> Result<Value, AppError> {
    let obj = spec
        .as_object()
        .ok_or_else(|| AppError::McpValidation("MCP spec must be a JSON object".into()))?;

    let typ = spec_transport_type(spec);

    let mut result = serde_json::Map::new();

    match typ {
        "stdio" => {
            if let Some(command) = obj.get("command") {
                result.insert("command".into(), command.clone());
            }
            if let Some(args) = obj.get("args") {
                if args.is_array() && !args.as_array().map(|a| a.is_empty()).unwrap_or(true) {
                    result.insert("args".into(), args.clone());
                }
            }
            if let Some(env) = obj.get("env") {
                if env.is_object() && !env.as_object().map(|o| o.is_empty()).unwrap_or(true) {
                    result.insert("env".into(), env.clone());
                }
            }
        }
        "sse" | "http" => {
            if let Some(url) = obj.get("url") {
                result.insert("url".into(), url.clone());
            }
            if let Some(headers) = obj.get("headers") {
                if headers.is_object() && !headers.as_object().map(|o| o.is_empty()).unwrap_or(true)
                {
                    result.insert("headers".into(), headers.clone());
                }
            }
        }
        _ => {
            return Err(AppError::McpValidation(format!("Unknown MCP type: {typ}")));
        }
    }

    result.insert("enabled".into(), json!(true));

    Ok(Value::Object(result))
}

// ============================================================================
// Format Conversion: Hermes -> CC Switch
// ============================================================================

/// Convert Hermes format to CC Switch unified format
///
/// Conversion rules:
/// - If `command` exists: set `type: "stdio"`, extract `command`, `args`, `env`
/// - If `url` exists: set `type: "http"` (`"sse"` with `transport: sse`), extract `url`, `headers`
/// - Strip Hermes-specific fields: `enabled`, `timeout`, `connect_timeout`, `tools`, `sampling`
fn convert_from_hermes_format(id: &str, spec: &Value) -> Result<Value, AppError> {
    let obj = spec
        .as_object()
        .ok_or_else(|| AppError::McpValidation("Hermes MCP spec must be a JSON object".into()))?;

    let mut result = serde_json::Map::new();

    if obj.contains_key("command") {
        // stdio type
        result.insert("type".into(), json!("stdio"));

        if let Some(command) = obj.get("command") {
            result.insert("command".into(), command.clone());
        }
        if let Some(args) = obj.get("args") {
            if args.is_array() && !args.as_array().map(|a| a.is_empty()).unwrap_or(true) {
                result.insert("args".into(), args.clone());
            }
        }
        if let Some(env) = obj.get("env") {
            if env.is_object() && !env.as_object().map(|o| o.is_empty()).unwrap_or(true) {
                result.insert("env".into(), env.clone());
            }
        }
    } else if obj.contains_key("url") {
        // Hermes speaks Streamable HTTP to a url unless the entry pins `transport: sse`
        let typ = if obj.get("transport").and_then(|v| v.as_str()) == Some("sse") {
            "sse"
        } else {
            "http"
        };
        result.insert("type".into(), json!(typ));

        if let Some(url) = obj.get("url") {
            result.insert("url".into(), url.clone());
        }
        if let Some(headers) = obj.get("headers") {
            if headers.is_object() && !headers.as_object().map(|o| o.is_empty()).unwrap_or(true) {
                result.insert("headers".into(), headers.clone());
            }
        }
    } else {
        return Err(AppError::McpValidation(format!(
            "Hermes MCP server '{id}' has neither 'command' nor 'url' field"
        )));
    }

    // Note: Hermes-specific fields (enabled, timeout, connect_timeout, tools, sampling)
    // are intentionally NOT copied -- they are stripped on import.

    Ok(Value::Object(result))
}

// ============================================================================
// Public API: Sync Functions
// ============================================================================

/// Sync a single MCP server to Hermes live config (merge-on-write)
///
/// Strategy:
/// 1. Read existing mcp_servers from config.yaml
/// 2. If server already exists, merge: replace only the connection fields, keep the rest
/// 3. Set `enabled: true`
/// 4. Write back
pub fn sync_single_server_to_hermes(id: &str, server_spec: &Value) -> Result<(), AppError> {
    if !should_sync_hermes_mcp() {
        return Ok(());
    }

    let hermes_spec = convert_to_hermes_format(server_spec)?;
    let id_owned = id.to_string();

    hermes_config::update_mcp_servers_yaml(|servers| {
        let id_yaml = serde_yaml::Value::String(id_owned.clone());

        let merged_json = if let Some(existing_yaml) = servers.get(&id_yaml) {
            let existing_json = hermes_config::yaml_to_json(existing_yaml)?;
            merge_into_existing_entry(&existing_json, &hermes_spec, server_spec)
        } else {
            hermes_spec.clone()
        };

        let merged_yaml_value = hermes_config::json_to_yaml(&merged_json)?;
        servers.insert(id_yaml, merged_yaml_value);
        Ok(())
    })
}

/// Merge `hermes_spec`, converted from `server_spec`, into the existing Hermes entry.
///
/// `transport: sse` makes Hermes use SSE without falling back to Streamable HTTP, so it is kept
/// while the server stays SSE but never added: rows stored as `sse` by earlier importers came
/// from plain `url` entries that Hermes reaches over Streamable HTTP.
fn merge_into_existing_entry(existing: &Value, hermes_spec: &Value, server_spec: &Value) -> Value {
    let mut merged = merge_hermes_spec(existing, hermes_spec);
    if spec_transport_type(server_spec) == "sse"
        && existing.get("transport").and_then(|v| v.as_str()) == Some("sse")
    {
        if let Some(obj) = merged.as_object_mut() {
            obj.insert("transport".into(), json!("sse"));
        }
    }
    merged
}

/// Merge new spec into existing Hermes spec, replacing only [`MANAGED_FIELDS`].
///
/// Any other key already on the entry wins over `new_spec` (that is how a user's
/// `enabled: false` is kept); keys it lacks are filled in from `new_spec`.
fn merge_hermes_spec(existing: &Value, new_spec: &Value) -> Value {
    let mut result = existing.as_object().cloned().unwrap_or_default();
    let empty = serde_json::Map::new();
    let new_obj = new_spec.as_object().unwrap_or(&empty);

    for &field in MANAGED_FIELDS {
        if !new_obj.contains_key(field) {
            result.shift_remove(field);
        }
    }
    for (key, val) in new_obj {
        if MANAGED_FIELDS.contains(&key.as_str()) || !result.contains_key(key) {
            result.insert(key.clone(), val.clone());
        }
    }

    Value::Object(result)
}

/// Remove a single MCP server from Hermes live config
pub fn remove_server_from_hermes(id: &str) -> Result<(), AppError> {
    if !should_sync_hermes_mcp() {
        return Ok(());
    }

    let id_owned = id.to_string();
    hermes_config::update_mcp_servers_yaml(|servers| {
        servers.remove(serde_yaml::Value::String(id_owned.clone()));
        Ok(())
    })
}

/// Import MCP servers from Hermes config to unified structure
///
/// Existing servers will have Hermes app enabled without overwriting other fields.
pub fn import_from_hermes(config: &mut MultiAppConfig) -> Result<usize, AppError> {
    let yaml_map = hermes_config::get_mcp_servers_yaml()?;
    if yaml_map.is_empty() {
        return Ok(0);
    }

    // Ensure servers map exists
    let servers = config.mcp.servers.get_or_insert_with(HashMap::new);

    let mut changed = 0;
    let mut errors = Vec::new();

    for (key, spec_yaml) in &yaml_map {
        let id = match key.as_str() {
            Some(s) => s.to_string(),
            None => {
                log::warn!("Skip Hermes MCP server with non-string key");
                continue;
            }
        };

        // Convert YAML value to JSON
        let spec_json = match hermes_config::yaml_to_json(spec_yaml) {
            Ok(j) => j,
            Err(e) => {
                log::warn!("Skip Hermes MCP server '{id}': failed to convert YAML to JSON: {e}");
                errors.push(format!("{id}: {e}"));
                continue;
            }
        };

        // Convert from Hermes format to unified format
        let unified_spec = match convert_from_hermes_format(&id, &spec_json) {
            Ok(s) => s,
            Err(e) => {
                log::warn!("Skip invalid Hermes MCP server '{id}': {e}");
                errors.push(format!("{id}: {e}"));
                continue;
            }
        };

        // Validate the converted spec
        if let Err(e) = validate_server_spec(&unified_spec) {
            log::warn!("Skip invalid MCP server '{id}' after conversion: {e}");
            errors.push(format!("{id}: {e}"));
            continue;
        }

        if let Some(existing) = servers.get_mut(&id) {
            // Existing server: just enable Hermes app
            if !existing.apps.hermes {
                existing.apps.hermes = true;
                changed += 1;
                log::info!("MCP server '{id}' enabled for Hermes");
            }
        } else {
            // New server: default to only Hermes enabled
            servers.insert(
                id.clone(),
                McpServer {
                    id: id.clone(),
                    name: id.clone(),
                    server: unified_spec,
                    apps: McpApps {
                        agy: false,
                        claude: false,
                        codex: false,
                        gemini: false,
                        grokbuild: false,
                        opencode: false,
                        hermes: true,
                        mcode: false,
                        kimi: false,
                        copilot: false,
                        codebuddy: false,
                        dsh: false,
                        workbuddy: false,
                        pi: false,
                        omp: false,
                        zcode: false,
                        qoder: false,
                        stepcode: false,
                    },
                    description: None,
                    homepage: None,
                    docs: None,
                    notes: None,
                    tags: Vec::new(),
                },
            );
            changed += 1;
            log::info!("Imported new MCP server '{id}' from Hermes");
        }
    }

    if !errors.is_empty() {
        log::warn!(
            "Import completed with {} failures: {:?}",
            errors.len(),
            errors
        );
    }

    Ok(changed)
}

#[cfg(test)]
mod tests {
    use super::*;

    // ========================================================================
    // convert_to_hermes_format tests
    // ========================================================================

    #[test]
    fn test_convert_stdio_to_hermes() {
        let spec = json!({
            "type": "stdio",
            "command": "npx",
            "args": ["-y", "@modelcontextprotocol/server-filesystem"],
            "env": { "HOME": "/Users/test" }
        });

        let result = convert_to_hermes_format(&spec).unwrap();
        // No type field in Hermes format
        assert!(result.get("type").is_none());
        assert_eq!(result["command"], "npx");
        assert_eq!(result["args"][0], "-y");
        assert_eq!(result["args"][1], "@modelcontextprotocol/server-filesystem");
        assert_eq!(result["env"]["HOME"], "/Users/test");
        assert_eq!(result["enabled"], true);
    }

    #[test]
    fn test_convert_http_to_hermes() {
        let spec = json!({
            "type": "sse",
            "url": "https://example.com/mcp",
            "headers": { "Authorization": "Bearer xxx" }
        });

        let result = convert_to_hermes_format(&spec).unwrap();
        assert!(result.get("type").is_none());
        assert_eq!(result["url"], "https://example.com/mcp");
        assert_eq!(result["headers"]["Authorization"], "Bearer xxx");
        assert!(result.get("transport").is_none());
        assert_eq!(result["enabled"], true);
    }

    #[test]
    fn test_convert_http_type_to_hermes() {
        let spec = json!({
            "type": "http",
            "url": "https://example.com/mcp"
        });

        let result = convert_to_hermes_format(&spec).unwrap();
        assert!(result.get("type").is_none());
        assert!(result.get("transport").is_none());
        assert_eq!(result["url"], "https://example.com/mcp");
        assert_eq!(result["enabled"], true);
    }

    #[test]
    fn test_convert_url_without_type_to_hermes() {
        // #8579: 面板 JSON 模式 / deeplink 建的远程服务器常常没有 type
        let spec = json!({
            "url": "https://mcp.example.com/mcp",
            "headers": { "Authorization": "Bearer x" }
        });

        let result = convert_to_hermes_format(&spec).unwrap();
        assert!(result.get("type").is_none());
        assert!(result.get("command").is_none());
        assert_eq!(result["url"], "https://mcp.example.com/mcp");
        assert_eq!(result["headers"]["Authorization"], "Bearer x");
        assert_eq!(result["enabled"], true);
    }

    #[test]
    fn test_convert_command_without_type_stays_stdio_for_hermes() {
        let spec = json!({ "command": "npx", "args": ["-y", "pkg"] });

        let result = convert_to_hermes_format(&spec).unwrap();
        assert_eq!(result["command"], "npx");
        assert!(result.get("url").is_none());
    }

    #[test]
    fn test_convert_stdio_empty_env_to_hermes() {
        let spec = json!({
            "type": "stdio",
            "command": "node",
            "args": [],
            "env": {}
        });

        let result = convert_to_hermes_format(&spec).unwrap();
        assert_eq!(result["command"], "node");
        // Empty args and env should be omitted
        assert!(result.get("args").is_none());
        assert!(result.get("env").is_none());
        assert_eq!(result["enabled"], true);
    }

    #[test]
    fn test_convert_unknown_type_to_hermes_fails() {
        let spec = json!({ "type": "grpc", "command": "foo" });
        assert!(convert_to_hermes_format(&spec).is_err());
    }

    // ========================================================================
    // convert_from_hermes_format tests
    // ========================================================================

    #[test]
    fn test_convert_hermes_stdio_to_unified() {
        let spec = json!({
            "command": "npx",
            "args": ["-y", "@modelcontextprotocol/server-filesystem"],
            "env": { "HOME": "/Users/test" },
            "enabled": true,
            "timeout": 30,
            "connect_timeout": 10,
            "tools": { "include": ["read_file"] },
            "sampling": { "enabled": true }
        });

        let result = convert_from_hermes_format("filesystem", &spec).unwrap();
        assert_eq!(result["type"], "stdio");
        assert_eq!(result["command"], "npx");
        assert_eq!(result["args"][0], "-y");
        assert_eq!(result["args"][1], "@modelcontextprotocol/server-filesystem");
        assert_eq!(result["env"]["HOME"], "/Users/test");
        // Hermes-specific fields should be stripped
        assert!(result.get("enabled").is_none());
        assert!(result.get("timeout").is_none());
        assert!(result.get("connect_timeout").is_none());
        assert!(result.get("tools").is_none());
        assert!(result.get("sampling").is_none());
    }

    #[test]
    fn test_convert_hermes_http_to_unified() {
        let spec = json!({
            "url": "https://example.com/mcp",
            "headers": { "Authorization": "Bearer xxx" },
            "enabled": true,
            "timeout": 60
        });

        let result = convert_from_hermes_format("remote-server", &spec).unwrap();
        assert_eq!(result["type"], "http");
        assert_eq!(result["url"], "https://example.com/mcp");
        assert_eq!(result["headers"]["Authorization"], "Bearer xxx");
        // Hermes-specific fields should be stripped
        assert!(result.get("enabled").is_none());
        assert!(result.get("timeout").is_none());
    }

    #[test]
    fn test_convert_hermes_sse_transport_to_unified() {
        let spec = json!({
            "url": "https://example.com/sse",
            "transport": "sse",
            "enabled": true
        });

        let unified = convert_from_hermes_format("legacy-server", &spec).unwrap();
        assert_eq!(unified["type"], "sse");
        assert!(unified.get("transport").is_none());
    }

    #[test]
    fn test_merge_keeps_hermes_sse_transport_while_server_is_sse() {
        let existing = json!({
            "url": "https://example.com/sse",
            "transport": "sse",
            "enabled": true
        });
        let server_spec = json!({ "type": "sse", "url": "https://example.com/sse" });

        let hermes_spec = convert_to_hermes_format(&server_spec).unwrap();
        let merged = merge_into_existing_entry(&existing, &hermes_spec, &server_spec);
        assert_eq!(merged["url"], "https://example.com/sse");
        assert_eq!(merged["transport"], "sse");
    }

    #[test]
    fn test_merge_does_not_add_transport_to_rows_stored_as_sse() {
        // Earlier importers stored every Hermes `url` entry as `sse`; Hermes reaches these
        // over Streamable HTTP, and `transport: sse` would take that away.
        let existing = json!({
            "url": "https://mcp.notion.com/mcp",
            "enabled": true,
            "timeout": 30
        });
        let server_spec = json!({ "type": "sse", "url": "https://mcp.notion.com/mcp" });

        let hermes_spec = convert_to_hermes_format(&server_spec).unwrap();
        let merged = merge_into_existing_entry(&existing, &hermes_spec, &server_spec);
        assert_eq!(merged["url"], "https://mcp.notion.com/mcp");
        assert_eq!(merged["timeout"], 30);
        assert!(merged.get("transport").is_none());
    }

    #[test]
    fn test_merge_drops_sse_transport_when_server_is_http() {
        let existing = json!({
            "url": "https://example.com/mcp",
            "transport": "sse",
            "enabled": true
        });
        let server_spec = json!({ "type": "http", "url": "https://example.com/mcp" });

        let hermes_spec = convert_to_hermes_format(&server_spec).unwrap();
        let merged = merge_into_existing_entry(&existing, &hermes_spec, &server_spec);
        assert!(merged.get("transport").is_none());
    }

    #[test]
    fn test_convert_hermes_no_command_no_url_fails() {
        let spec = json!({ "enabled": true, "timeout": 30 });
        assert!(convert_from_hermes_format("bad-server", &spec).is_err());
    }

    // ========================================================================
    // Merge-on-write tests
    // ========================================================================

    #[test]
    fn test_merge_preserves_hermes_specific_fields() {
        let existing = json!({
            "command": "old-cmd",
            "args": ["old-arg"],
            "enabled": true,
            "timeout": 30,
            "connect_timeout": 10,
            "tools": { "include": ["read_file"] },
            "sampling": { "enabled": true }
        });

        let new_spec = json!({
            "command": "new-cmd",
            "args": ["new-arg"],
            "env": { "KEY": "value" },
            "enabled": true
        });

        let merged = merge_hermes_spec(&existing, &new_spec);

        // Core fields should be overwritten
        assert_eq!(merged["command"], "new-cmd");
        assert_eq!(merged["args"][0], "new-arg");
        assert_eq!(merged["env"]["KEY"], "value");

        // Hermes-specific fields should be preserved from existing
        assert_eq!(merged["timeout"], 30);
        assert_eq!(merged["connect_timeout"], 10);
        assert_eq!(merged["tools"]["include"][0], "read_file");
        assert_eq!(merged["sampling"]["enabled"], true);
        assert_eq!(merged["enabled"], true);
    }

    #[test]
    fn test_merge_keeps_every_field_cc_switch_does_not_manage() {
        let existing = json!({
            "url": "https://old.example.com/mcp",
            "headers": { "X-Old": "1" },
            "trust": "untrusted",
            "spend_limit": 5,
            "ssl_verify": "/etc/ca.pem",
            "client_cert": "/etc/client.pem",
            "added_by_a_future_hermes": { "nested": [1, 2] },
            "enabled": false
        });

        // 连接字段整组替换：新配置没有 headers，旧的就要去掉
        let merged = merge_hermes_spec(
            &existing,
            &json!({ "url": "https://new.example.com/mcp", "enabled": true }),
        );
        assert_eq!(
            merged,
            json!({
                "url": "https://new.example.com/mcp",
                "trust": "untrusted",
                "spend_limit": 5,
                "ssl_verify": "/etc/ca.pem",
                "client_cert": "/etc/client.pem",
                "added_by_a_future_hermes": { "nested": [1, 2] },
                "enabled": false
            })
        );

        // 改成本地命令后不能留下远程地址，否则同一条里两种连接方式并存
        let merged = merge_hermes_spec(&existing, &json!({ "command": "npx", "enabled": true }));
        assert!(merged.get("url").is_none(), "{merged}");
        assert!(merged.get("headers").is_none(), "{merged}");
        assert_eq!(merged["command"], "npx");
        assert_eq!(merged["trust"], "untrusted");
    }

    #[test]
    fn test_merge_preserves_auth_field() {
        let existing = json!({
            "url": "https://mcp.example.com",
            "auth": "oauth",
            "enabled": true
        });

        let new_spec = json!({
            "url": "https://mcp.example.com/updated",
            "headers": { "X-Trace": "abc" },
            "enabled": true
        });

        let merged = merge_hermes_spec(&existing, &new_spec);

        assert_eq!(merged["url"], "https://mcp.example.com/updated");
        assert_eq!(merged["headers"]["X-Trace"], "abc");
        assert_eq!(
            merged["auth"], "oauth",
            "auth declaration must survive CC Switch round-trip"
        );
    }

    #[test]
    fn test_convert_hermes_strips_auth_on_import() {
        let spec = json!({
            "url": "https://mcp.example.com",
            "auth": "oauth",
            "enabled": true
        });

        let result = convert_from_hermes_format("remote", &spec).unwrap();
        assert_eq!(result["type"], "http");
        assert_eq!(result["url"], "https://mcp.example.com");
        assert!(
            result.get("auth").is_none(),
            "auth stays Hermes-specific; stripped from unified format"
        );
    }

    #[test]
    fn test_merge_new_server_no_existing_extra_fields() {
        let existing = json!({
            "command": "old-cmd"
        });

        let new_spec = json!({
            "command": "new-cmd",
            "args": ["arg1"],
            "enabled": true
        });

        let merged = merge_hermes_spec(&existing, &new_spec);
        assert_eq!(merged["command"], "new-cmd");
        assert_eq!(merged["args"][0], "arg1");
        assert_eq!(merged["enabled"], true);
        // No extra fields to preserve
        assert!(merged.get("timeout").is_none());
    }
}
