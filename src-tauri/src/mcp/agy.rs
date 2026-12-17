use crate::app_config::{McpApps, McpServer};
use crate::config::atomic_write_private;
use crate::error::AppError;
use crate::store::AppState;
use serde_json::{json, Value};
use std::{fs, path::Path, sync::Mutex};

static WRITE_LOCK: Mutex<()> = Mutex::new(());
const TRANSPORT_FIELDS: [&str; 6] = ["command", "args", "env", "url", "headers", "type"];

/// Codex 鉴权语义字段：Antigravity 只支持静态 `headers`，会静默忽略这些字段，
/// 请求裸发导致 403。同步到 Antigravity 时必须硬失败（与上方 SSE 拒绝同一姿态），
/// 而不是绿灯落盘一份连不通的配置。
const AGY_REJECTED_AUTH_FIELDS: [&str; 5] = [
    "http_headers_helper",
    "headersHelper",
    "headers_helper",
    "bearer_token_env_var",
    "env_http_headers",
];

/// Codex 专属字段：Antigravity 既不解析也无对应语义，写出只会在原生配置里
/// 堆积噪音（`*_timeout_sec` 在 Antigravity 有自己的 `timeout`，见下方换算）。
const AGY_INERT_CODEX_FIELDS: [&str; 3] =
    ["enabled_tools", "tool_timeout_sec", "startup_timeout_sec"];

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
        super::validation::validate_server_spec(&unified_spec(spec))?;
        if spec["type"] == "sse" {
            return Err(AppError::Config(
                "Antigravity supports stdio and streamable HTTP, not SSE".into(),
            ));
        }
        let blocked: Vec<&str> = AGY_REJECTED_AUTH_FIELDS
            .iter()
            .filter(|field| spec.get(**field).is_some())
            .copied()
            .collect();
        if !blocked.is_empty() {
            return Err(AppError::Config(format!(
                "Antigravity only supports static 'headers'; Codex auth fields cannot be \
                 converted automatically: {}. Configure static 'headers' for this app instead.",
                blocked.join(", ")
            )));
        }
        let mut projection = unified_spec(spec);
        if let Some(object) = projection.as_object_mut() {
            for field in AGY_INERT_CODEX_FIELDS {
                object.remove(field);
            }
            // Codex 的 url 条目用 `http_headers` 装静态头，Antigravity 用 `headers`：
            // 合并进静态头（规范值优先，Codex 值补缺），别整字段丢掉。
            if let Some(codex_headers) = object.remove("http_headers") {
                if codex_headers.is_object() {
                    let headers = object.entry("headers").or_insert_with(|| json!({}));
                    if let (Some(dst), Some(src)) =
                        (headers.as_object_mut(), codex_headers.as_object())
                    {
                        for (key, value) in src {
                            dst.entry(key.clone()).or_insert(value.clone());
                        }
                    }
                }
            }
        }
        let mut merged = servers.get(id).cloned().unwrap_or_else(|| json!({}));
        let object = merged
            .as_object_mut()
            .ok_or_else(|| AppError::Config("Invalid Antigravity MCP entry".into()))?;
        for field in TRANSPORT_FIELDS {
            object.remove(field);
        }
        // 旧版本把这些 Codex 专属字段原样落过盘，同步时顺手清掉历史残留。
        for field in AGY_REJECTED_AUTH_FIELDS {
            object.remove(field);
        }
        for field in AGY_INERT_CODEX_FIELDS {
            object.remove(field);
        }
        object.remove("http_headers");
        object.extend(projection.as_object().unwrap().clone());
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
                tags: vec![],
            }
        };
        state.db.save_mcp_server(&server)?;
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
    fn agy_sync_rejects_codex_auth_fields_without_writing() {
        // Codex 鉴权语义字段会被 Antigravity 静默忽略（请求裸发 403），同步必须硬失败。
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("mcp_config.json");
        fs::write(&path, r#"{"mcpServers":{}}"#).unwrap();
        for field in [
            "http_headers_helper",
            "headersHelper",
            "headers_helper",
            "bearer_token_env_var",
            "env_http_headers",
        ] {
            let spec = json!({
                "type": "http",
                "url": "https://example.test/mcp",
                field: "helpers/headers-auth.py"
            });
            let err = sync_file(&path, "m", AgyChange::Upsert(&spec))
                .expect_err("Codex auth fields must block the Antigravity toggle");
            let message = err.to_string();
            assert!(
                message.contains(field),
                "error should name the offending field {field}: {message}"
            );
            assert_eq!(
                fs::read_to_string(&path).unwrap(),
                r#"{"mcpServers":{}}"#,
                "failed sync must not touch the native file"
            );
        }
    }

    #[test]
    fn agy_sync_strips_inert_codex_fields_and_converts_http_headers() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("mcp_config.json");
        // 预置一个被旧版本污染过的条目：Codex 专属字段已经落进了原生配置。
        fs::write(
            &path,
            r#"{"mcpServers":{"m":{"url":"https://old.test/mcp","http_headers":{"X-Old":"old"},"http_headers_helper":"old-helper.py","enabled_tools":["a"],"tool_timeout_sec":90.0,"startup_timeout_sec":30.0}}}"#,
        )
        .unwrap();
        let spec = json!({
            "type": "http",
            "url": "https://example.test/mcp",
            "headers": {"X-Auth": "token"},
            "http_headers": {"X-From-Codex": "codex"},
            "enabled_tools": ["tool_a", "tool_b"],
            "tool_timeout_sec": 90.0,
            "startup_timeout_sec": 30.0
        });
        sync_file(&path, "m", AgyChange::Upsert(&spec)).unwrap();
        let server = &read(&path).unwrap()["mcpServers"]["m"];
        assert_eq!(server["url"], "https://example.test/mcp");
        assert_eq!(server["disabled"], false);
        // 静态 headers：规范原有 + Codex http_headers 合并，旧污染的 X-Old 被清掉
        assert_eq!(server["headers"]["X-Auth"], "token");
        assert_eq!(server["headers"]["X-From-Codex"], "codex");
        assert!(server.get("X-Old").is_none());
        // Codex 专属字段一律不落盘（新带入的和历史残留都清）
        for field in [
            "http_headers",
            "http_headers_helper",
            "enabled_tools",
            "tool_timeout_sec",
            "startup_timeout_sec",
        ] {
            assert!(
                server.get(field).is_none(),
                "{field} must not leak into the Antigravity entry"
            );
        }
    }
}
