use crate::app_config::{McpApps, McpServer};
use crate::config::atomic_write_private;
use crate::error::AppError;
use crate::store::AppState;
use serde_json::{json, Value};
use std::{fs, path::Path, sync::Mutex};

static WRITE_LOCK: Mutex<()> = Mutex::new(());
const TRANSPORT_FIELDS: [&str; 6] = ["command", "args", "env", "url", "headers", "type"];
/// Antigravity 不认的鉴权字段（多为 Codex 的写法），写出时去掉。
/// 不因此拒绝写入：它会忽略这些字段，靠 OAuth 或静态 `headers` 的服务器照样能连。
/// 界面上的提示按同一份名单判断（`mcpDraft.ts` 的 `IGNORED_AUTH_FIELDS`）。
const IGNORED_AUTH_FIELDS: [&str; 6] = [
    "http_headers_helper",
    "headersHelper",
    "headers_helper",
    "bearer_token_env_var",
    "env_http_headers",
    "auth_provider_type",
];
/// Codex 的工具名单 → Antigravity 的同义字段；照抄原名的话限制会静默失效
const TOOL_FILTER_FIELDS: [(&str, &str); 2] = [
    ("enabled_tools", "enabledTools"),
    ("disabled_tools", "disabledTools"),
];

fn read(path: &Path) -> Result<Value, AppError> {
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(json!({"mcpServers": {}})),
        Err(e) => return Err(AppError::io(path, e)),
    };
    // agy 首次启动会建一个 0 字节的 mcp_config.json，当成没有配置
    if text.trim().is_empty() {
        return Ok(json!({"mcpServers": {}}));
    }
    let value: Value = serde_json::from_str(&text)
        .map_err(|_| AppError::Config("Invalid Antigravity MCP JSON".into()))?;
    if !value.is_object() || value.get("mcpServers").is_some_and(|v| !v.is_object()) {
        return Err(AppError::Config(
            "Invalid Antigravity mcpServers object".into(),
        ));
    }
    Ok(value)
}

#[derive(Clone, Copy)]
pub(crate) enum AgyChange<'a> {
    Upsert(&'a Value),
    Disable,
    Remove,
}
impl<'a> AgyChange<'a> {
    pub(crate) fn from_enabled(spec: Option<&'a Value>) -> Self {
        spec.map_or(Self::Disable, Self::Upsert)
    }
}

pub fn sync(id: &str, spec: Option<&Value>) -> Result<(), AppError> {
    let _guard = crate::sync_utils::lock_file_operation(&WRITE_LOCK);
    sync_file(
        &crate::agy_config::customizations_dir().join("mcp_config.json"),
        id,
        AgyChange::from_enabled(spec),
    )
}

pub(crate) fn sync_and_commit<T>(
    id: &str,
    change: AgyChange<'_>,
    commit: impl FnOnce() -> Result<T, AppError>,
) -> Result<T, AppError> {
    let _guard = crate::sync_utils::lock_file_operation(&WRITE_LOCK);
    let path = crate::agy_config::customizations_dir().join("mcp_config.json");
    crate::mcode_config::write_and_commit(&path, || sync_file(&path, id, change), commit)
}

fn sync_file(path: &Path, id: &str, change: AgyChange<'_>) -> Result<(), AppError> {
    let mut document = read(path)?;
    if document.get("mcpServers").is_none() {
        document["mcpServers"] = json!({});
    }
    let servers = document["mcpServers"].as_object_mut().unwrap();
    if let AgyChange::Upsert(spec) = change {
        let mut normalized = unified_spec(spec);
        super::validation::validate_server_spec(&normalized)?;
        if normalized["type"] == "sse" {
            return Err(AppError::Config(
                "Antigravity supports stdio and streamable HTTP, not SSE".into(),
            ));
        }
        let mut merged = servers.get(id).cloned().unwrap_or_else(|| json!({}));
        let object = merged
            .as_object_mut()
            .ok_or_else(|| AppError::Config("Invalid Antigravity MCP entry".into()))?;
        for field in TRANSPORT_FIELDS {
            object.remove(field);
        }
        let fields = normalized.as_object_mut().unwrap();
        for (codex, native) in TOOL_FILTER_FIELDS {
            // 旧版照抄进来的原名字段一并清掉
            object.remove(codex);
            if let Some(tools) = fields.remove(codex) {
                fields.entry(native).or_insert(tools);
            }
        }
        object.extend(std::mem::take(fields));
        object.retain(|key, _| {
            !IGNORED_AUTH_FIELDS
                .iter()
                .any(|ignored| key.eq_ignore_ascii_case(ignored))
        });
        object.remove("enabled");
        object.remove("disabled");
        object.remove("serverUrl");
        object.remove("type");
        object.insert("disabled".into(), json!(false));
        servers.insert(id.into(), merged);
    } else if matches!(change, AgyChange::Remove) {
        servers.remove(id);
    } else {
        if let Some(server) = servers.get_mut(id) {
            let object = server
                .as_object_mut()
                .ok_or_else(|| AppError::Config("Invalid Antigravity MCP entry".into()))?;
            object.insert("disabled".into(), json!(true));
        }
    }
    atomic_write_private(
        path,
        serde_json::to_string_pretty(&document)
            .map_err(|e| AppError::Config(e.to_string()))?
            .as_bytes(),
    )
}

pub(crate) fn discover_ids() -> Result<Vec<String>, AppError> {
    let document = read(&crate::agy_config::customizations_dir().join("mcp_config.json"))?;
    Ok(document["mcpServers"]
        .as_object()
        .into_iter()
        .flatten()
        .filter(|(_, native)| {
            super::validation::validate_server_spec(&unified_spec(native)).is_ok()
        })
        .map(|(id, _)| id.clone())
        .collect())
}

pub fn import(state: &AppState, selection: super::ImportSelection<'_>) -> Result<usize, AppError> {
    let document = read(&crate::agy_config::customizations_dir().join("mcp_config.json"))?;
    let (mut existing, unreadable) = state
        .db
        .get_mcp_server_rows()?
        .into_readable_and_unreadable_ids();
    let mut count = 0;
    let mut skipped = Vec::new();
    for (id, native) in document["mcpServers"].as_object().into_iter().flatten() {
        if super::outside_selection(selection, id) {
            continue;
        }
        if unreadable.contains(id) {
            skipped.push(format!("'{id}': stored server is unreadable"));
            continue;
        }
        let mut spec = unified_spec(native);
        if super::validation::validate_server_spec(&spec).is_err() {
            skipped.push(format!("'{id}': invalid transport configuration"));
            continue;
        }
        let enabled = native
            .get("disabled")
            .and_then(Value::as_bool)
            .map(|disabled| !disabled)
            .unwrap_or(true);
        spec.as_object_mut().unwrap().remove("disabled");
        let server = if let Some(mut server) = existing.shift_remove(id) {
            if transport_spec(&server.server) != transport_spec(&spec) {
                skipped.push(format!("'{id}': conflicts with an existing server"));
                continue;
            }
            server.apps.agy = enabled;
            server
        } else {
            count += 1;
            McpServer {
                id: id.clone(),
                name: id.clone(),
                server: spec,
                apps: McpApps {
                    agy: enabled,
                    ..Default::default()
                },
                description: None,
                homepage: None,
                docs: None,
                notes: None,
                tags: vec![],
            }
        };
        state
            .db
            .import_mcp_server(&server, &crate::app_config::AppType::Agy)?;
    }
    if skipped.is_empty() {
        Ok(count)
    } else {
        Err(AppError::InvalidInput(format!(
            "Imported {count} Antigravity MCP servers; skipped {}. Native configurations were preserved.",
            skipped.join("; ")
        )))
    }
}

fn transport_spec(spec: &Value) -> Value {
    let mut spec = unified_spec(spec);
    if let Some(object) = spec.as_object_mut() {
        object.retain(|key, _| TRANSPORT_FIELDS.contains(&key.as_str()));
    }
    spec
}

fn unified_spec(native: &Value) -> Value {
    let mut spec = native.clone();
    if let Some(url) = spec.get("serverUrl").cloned() {
        if spec.get("url").is_none() {
            spec["url"] = url;
        }
        spec.as_object_mut().unwrap().remove("serverUrl");
    }
    if spec["type"] == "streamable-http"
        || (spec.is_object() && spec.get("type").is_none() && spec.get("url").is_some())
    {
        spec["type"] = json!("http");
    } else if spec.is_object() && spec.get("type").is_none() && spec.get("command").is_some() {
        spec["type"] = json!("stdio");
    }
    spec
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn agy_mcp_preserves_options_and_distinguishes_disable_from_remove() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("mcp_config.json");
        fs::write(&path, r#"{"extra":1,"mcpServers":{"unmanaged":{"command":"keep"},"managed":{"command":"old","args":["old"],"timeout":3000}}}"#).unwrap();
        sync_file(&path,"managed",AgyChange::Upsert(&json!({"type":"http","url":"https://example.test/mcp","headers":{"X-Test":"test"}}))).unwrap();
        let doc = read(&path).unwrap();
        assert_eq!(doc["extra"], 1);
        assert_eq!(doc["mcpServers"]["unmanaged"]["command"], "keep");
        let server = &doc["mcpServers"]["managed"];
        assert_eq!(server["timeout"], 3000);
        assert_eq!(server["disabled"], false);
        assert_eq!(server["headers"]["X-Test"], "test");
        assert!(server.get("command").is_none());
        assert!(server.get("args").is_none());
        assert!(server.get("type").is_none());
        sync_file(&path, "managed", AgyChange::Disable).unwrap();
        assert_eq!(
            read(&path).unwrap()["mcpServers"]["managed"]["disabled"],
            true
        );
        sync_file(&path, "managed", AgyChange::Remove).unwrap();
        assert!(read(&path).unwrap()["mcpServers"].get("managed").is_none());
    }
    #[test]
    fn agy_rejects_broken_config_and_sse_without_writing() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("mcp_config.json");
        for original in [
            "{broken",
            r#"{"mcpServers":[]}"#,
            r#"{"mcpServers":{"m":null}}"#,
        ] {
            fs::write(&path, original).unwrap();
            assert!(sync_file(&path, "m", AgyChange::Disable).is_err());
            assert_eq!(fs::read_to_string(&path).unwrap(), original);
        }
        fs::write(&path, "{}").unwrap();
        assert!(sync_file(
            &path,
            "m",
            AgyChange::Upsert(&json!({"type":"sse","url":"https://example.test/sse"}))
        )
        .is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), "{}");
    }
    #[test]
    fn agy_treats_the_empty_file_agy_creates_as_no_servers() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("mcp_config.json");
        fs::write(&path, "").unwrap();
        sync_file(&path, "m", AgyChange::Upsert(&json!({"command":"new"}))).unwrap();
        assert_eq!(read(&path).unwrap()["mcpServers"]["m"]["command"], "new");
    }
    #[test]
    fn agy_mcp_restores_native_file_when_database_commit_fails() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("mcp_config.json");
        let original = r#"{"mcpServers":{"m":{"command":"old"}}}"#;
        fs::write(&path, original).unwrap();
        let result: Result<(), AppError> = crate::mcode_config::write_and_commit(
            &path,
            || sync_file(&path, "m", AgyChange::Upsert(&json!({"command":"new"}))),
            || Err(AppError::Database("fixture failure".into())),
        );
        assert!(result.is_err());
        assert_eq!(fs::read_to_string(path).unwrap(), original);
    }
    #[test]
    fn agy_normalizes_legacy_url_for_import() {
        let normalized =
            unified_spec(&json!({"serverUrl":"https://example.test/mcp","disabled":true}));
        assert_eq!(normalized["url"], "https://example.test/mcp");
        assert_eq!(normalized["type"], "http");
        assert!(normalized.get("serverUrl").is_none());
    }
    #[test]
    fn agy_writes_servers_without_the_auth_fields_it_ignores() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("mcp_config.json");
        // 旧版照抄进来的字段也要清掉，用户自己的字段保留
        fs::write(
            &path,
            r#"{"mcpServers":{"m":{"url":"https://example.test/mcp","http_headers_helper":"/old/helper.py","timeout":3000,"disabled":true}}}"#,
        )
        .unwrap();
        sync_file(
            &path,
            "m",
            AgyChange::Upsert(&json!({
                "type": "http",
                "url": "https://example.test/mcp",
                "headers": { "X-Tenant": "one" },
                "http_headers_helper": "/path/to/helper.py",
                "headersHelper": "/path/to/helper",
                "bearer_token_env_var": "API_TOKEN",
                "env_http_headers": { "Authorization": "API_TOKEN" },
                "auth_provider_type": "google_credentials"
            })),
        )
        .unwrap();
        assert_eq!(
            read(&path).unwrap()["mcpServers"]["m"],
            json!({
                "url": "https://example.test/mcp",
                "headers": { "X-Tenant": "one" },
                "timeout": 3000,
                "disabled": false
            })
        );
    }
    #[test]
    fn agy_translates_codex_tool_filters() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("mcp_config.json");
        fs::write(
            &path,
            r#"{"mcpServers":{"stale":{"command":"node","enabled_tools":["old"],"enabledTools":["mine"]}}}"#,
        )
        .unwrap();
        sync_file(
            &path,
            "m",
            AgyChange::Upsert(&json!({
                "command": "node",
                "enabled_tools": ["read"],
                "disabled_tools": ["delete"]
            })),
        )
        .unwrap();
        // 规范里两种写法都有时，以 Antigravity 自己的写法为准
        sync_file(
            &path,
            "both",
            AgyChange::Upsert(&json!({
                "command": "node",
                "enabled_tools": ["codex"],
                "enabledTools": ["native"]
            })),
        )
        .unwrap();
        // 规范里没有工具名单时，只清旧版照抄的原名字段
        sync_file(
            &path,
            "stale",
            AgyChange::Upsert(&json!({ "command": "node" })),
        )
        .unwrap();
        let servers = &read(&path).unwrap()["mcpServers"];
        assert_eq!(
            servers["m"],
            json!({
                "command": "node",
                "enabledTools": ["read"],
                "disabledTools": ["delete"],
                "disabled": false
            })
        );
        assert_eq!(servers["both"]["enabledTools"], json!(["native"]));
        assert!(servers["both"].get("enabled_tools").is_none());
        assert_eq!(servers["stale"]["enabledTools"], json!(["mine"]));
        assert!(servers["stale"].get("enabled_tools").is_none());
    }
    #[test]
    fn agy_accepts_and_preserves_google_auth_provider_type() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("mcp_config.json");
        sync_file(
            &path,
            "google-developer-knowledge",
            AgyChange::Upsert(&json!({
                "serverUrl": "https://developerknowledge.googleapis.com/mcp",
                "authProviderType": "google_credentials",
                "headers": { "X-goog-user-project": "PROJECT_ID" }
            })),
        )
        .unwrap();
        let server = &read(&path).unwrap()["mcpServers"]["google-developer-knowledge"];
        assert_eq!(
            server["url"],
            "https://developerknowledge.googleapis.com/mcp"
        );
        assert_eq!(server["authProviderType"], "google_credentials");
        assert_eq!(server["headers"]["X-goog-user-project"], "PROJECT_ID");
        assert_eq!(server["disabled"], false);
    }
}
