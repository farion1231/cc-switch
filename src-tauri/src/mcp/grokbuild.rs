//! Grok Build MCP synchronization and import.
//!
//! Grok Build CLI uses `[mcp_servers]` in `~/.grok/config.toml`, while
//! Grok Build Desktop (Cursor core) reads `~/.cursor/mcp.json` (`{"mcpServers": {...}}`).
//! Both targets are managed together under `AppType::GrokBuild`.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use serde_json::{json, Map, Value};

use crate::app_config::{McpApps, McpServer, MultiAppConfig};
use crate::error::AppError;
use crate::jsonc_document::JsoncDocument;

use super::codex::json_server_to_toml_table;
use super::validation::{spec_transport_type, validate_server_spec};

fn should_sync_grokbuild_mcp() -> bool {
    crate::grok_config::get_grok_config_dir().exists()
}

fn should_sync_desktop_mcp() -> bool {
    crate::grok_desktop::is_desktop_detected()
}

fn cursor_mcp_path() -> PathBuf {
    crate::grok_desktop::cursor_mcp_path()
}

fn managed_mcp_registry_path() -> PathBuf {
    crate::config::get_app_config_dir().join("grokbuild-desktop-managed-mcp.json")
}

fn read_config_text() -> Result<String, AppError> {
    let path = crate::grok_config::get_grok_config_path();
    if !path.exists() {
        return Ok(String::new());
    }
    std::fs::read_to_string(&path).map_err(|e| AppError::io(&path, e))
}

fn json_server_to_grokbuild_toml_table(server_spec: &Value) -> Result<toml_edit::Table, AppError> {
    let mut table = json_server_to_toml_table(server_spec)?;
    // Grok infers transport from `command` or `url` and uses `headers`, while
    // the shared converter writes `http_headers` (and no longer writes `type`).
    // `remove("type")` 保留为防御：兼容旧版规范或显式传入的 type。
    table.remove("type");
    if let Some(headers) = table.remove("http_headers") {
        table.insert("headers", headers);
    }
    Ok(table)
}

fn toml_server_to_json(entry: &toml::value::Table) -> Value {
    fn convert(value: &toml::Value) -> Option<Value> {
        match value {
            toml::Value::String(value) => Some(json!(value)),
            toml::Value::Integer(value) => Some(json!(value)),
            toml::Value::Float(value) => Some(json!(value)),
            toml::Value::Boolean(value) => Some(json!(value)),
            toml::Value::Datetime(value) => Some(json!(value.to_string())),
            toml::Value::Array(values) => Some(Value::Array(
                values.iter().filter_map(convert).collect::<Vec<_>>(),
            )),
            toml::Value::Table(values) => Some(Value::Object(
                values
                    .iter()
                    .filter_map(|(key, value)| convert(value).map(|value| (key.clone(), value)))
                    .collect(),
            )),
        }
    }

    let mut spec = serde_json::Map::new();
    for (key, value) in entry {
        let output_key = if key == "http_headers" {
            "headers"
        } else {
            key
        };
        if let Some(value) = convert(value) {
            spec.insert(output_key.to_string(), value);
        }
    }
    let default_type = if spec.contains_key("url") {
        "http"
    } else {
        "stdio"
    };
    spec.entry("type".to_string())
        .or_insert_with(|| json!(default_type));
    Value::Object(spec)
}

fn insert_or_enable_imported_server(config: &mut MultiAppConfig, id: &str, spec: Value) -> bool {
    let servers = config
        .mcp
        .servers
        .get_or_insert_with(std::collections::HashMap::new);
    if let Some(existing) = servers.get_mut(id) {
        if !existing.apps.grokbuild {
            existing.apps.grokbuild = true;
            return true;
        }
        return false;
    }
    servers.insert(
        id.to_string(),
        McpServer {
            id: id.to_string(),
            name: id.to_string(),
            server: spec,
            apps: McpApps {
                grokbuild: true,
                ..Default::default()
            },
            description: None,
            homepage: None,
            docs: None,
            notes: None,
            tags: Vec::new(),
        },
    );
    true
}

fn import_from_toml_text(text: &str, config: &mut MultiAppConfig) -> Result<usize, AppError> {
    if text.trim().is_empty() {
        return Ok(0);
    }
    let root: toml::Table = toml::from_str(text)
        .map_err(|e| AppError::McpValidation(format!("解析 ~/.grok/config.toml 失败: {e}")))?;
    let Some(entries) = root.get("mcp_servers").and_then(toml::Value::as_table) else {
        return Ok(0);
    };

    let mut changed = 0;
    for (id, entry) in entries {
        let Some(entry) = entry.as_table() else {
            continue;
        };
        let spec = toml_server_to_json(entry);
        if let Err(error) = validate_server_spec(&spec) {
            log::warn!("跳过无效 Grok Build MCP 项 '{id}': {error}");
            continue;
        }
        if insert_or_enable_imported_server(config, id, spec) {
            changed += 1;
        }
    }
    Ok(changed)
}

fn coerce_string_value(val: &Value) -> Option<String> {
    match val {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        Value::Bool(b) => Some(b.to_string()),
        _ => None,
    }
}

fn coerce_string_map(val: &Value) -> Option<Map<String, Value>> {
    let obj = val.as_object()?;
    let mut out = Map::new();
    for (key, value) in obj {
        if let Some(s) = coerce_string_value(value) {
            out.insert(key.clone(), Value::String(s));
        }
    }
    (!out.is_empty()).then_some(out)
}

fn coerce_string_array(val: &Value) -> Option<Vec<Value>> {
    let arr = val.as_array()?;
    let out: Vec<Value> = arr
        .iter()
        .filter_map(coerce_string_value)
        .map(Value::String)
        .collect();
    (!out.is_empty()).then_some(out)
}

fn json_server_to_cursor_entry(server_spec: &Value) -> Result<Value, AppError> {
    validate_server_spec(server_spec)?;
    let obj = server_spec
        .as_object()
        .ok_or_else(|| AppError::McpValidation("MCP 服务器连接定义必须为 JSON 对象".into()))?;
    let transport = spec_transport_type(server_spec);
    let mut entry = Map::new();
    match transport {
        "http" | "sse" => {
            if let Some(url) = obj
                .get("url")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                entry.insert("url".to_string(), json!(url));
            }
            if let Some(headers) = obj
                .get("headers")
                .or_else(|| obj.get("http_headers"))
                .and_then(coerce_string_map)
            {
                entry.insert("headers".to_string(), Value::Object(headers));
            }
            if transport == "sse" {
                entry.insert("type".to_string(), json!("sse"));
            }
            if let Some(auth) = obj.get("auth").filter(|v| v.is_object()) {
                entry.insert("auth".to_string(), auth.clone());
            }
            if let Some(tls) = obj.get("tls").filter(|v| v.is_object()) {
                entry.insert("tls".to_string(), tls.clone());
            }
            if let Some(placement) = obj
                .get("placement")
                .and_then(Value::as_str)
                .filter(|p| matches!(*p, "server" | "client"))
            {
                entry.insert("placement".to_string(), json!(placement));
            }
            if let Some(enabled_tools) = obj.get("enabledTools").and_then(coerce_string_array) {
                entry.insert("enabledTools".to_string(), Value::Array(enabled_tools));
            }
        }
        _ => {
            if let Some(command) = obj
                .get("command")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                entry.insert("command".to_string(), json!(command));
            }
            if let Some(args) = obj.get("args").and_then(coerce_string_array) {
                entry.insert("args".to_string(), Value::Array(args));
            }
            if let Some(env) = obj.get("env").and_then(coerce_string_map) {
                entry.insert("env".to_string(), Value::Object(env));
            }
            if let Some(cwd) = obj
                .get("cwd")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                entry.insert("cwd".to_string(), json!(cwd));
            }
            if let Some(env_file) = obj
                .get("envFile")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                entry.insert("envFile".to_string(), json!(env_file));
            }
            if let Some(enabled_tools) = obj.get("enabledTools").and_then(coerce_string_array) {
                entry.insert("enabledTools".to_string(), Value::Array(enabled_tools));
            }
            if let Some(timeout) = obj
                .get("startupTimeoutSec")
                .and_then(Value::as_f64)
                .filter(|n| *n > 0.0 && n.is_finite())
            {
                entry.insert("startupTimeoutSec".to_string(), json!(timeout));
            }
        }
    }
    Ok(Value::Object(entry))
}

fn cursor_entry_to_json_spec(entry: &Map<String, Value>) -> Value {
    let mut spec = entry.clone();
    if let Some(headers) = spec.remove("http_headers") {
        spec.entry("headers".to_string()).or_insert(headers);
    }
    if matches!(
        spec.get("type").and_then(Value::as_str),
        Some("streamableHttp" | "streamable-http")
    ) {
        spec.insert("type".to_string(), json!("http"));
    }
    let default_type = if spec.contains_key("url") {
        "http"
    } else {
        "stdio"
    };
    spec.entry("type".to_string())
        .or_insert_with(|| json!(default_type));
    Value::Object(spec)
}

fn read_managed_mcp_ids(registry_path: &Path) -> Result<BTreeSet<String>, AppError> {
    if !registry_path.exists() {
        return Ok(BTreeSet::new());
    }
    let raw = std::fs::read_to_string(registry_path).map_err(|e| AppError::io(registry_path, e))?;
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(BTreeSet::new());
    }
    serde_json::from_str::<BTreeSet<String>>(trimmed)
        .map_err(|e| AppError::McpValidation(format!("解析 {} 失败: {e}", registry_path.display())))
}

fn write_managed_mcp_ids(registry_path: &Path, ids: &BTreeSet<String>) -> Result<(), AppError> {
    let mut bytes = serde_json::to_vec_pretty(ids).map_err(|e| {
        AppError::McpValidation(format!("序列化 {} 失败: {e}", registry_path.display()))
    })?;
    bytes.push(b'\n');
    crate::config::atomic_write_private(registry_path, &bytes)
}

fn read_cursor_mcp_doc(path: &Path) -> Result<JsoncDocument, AppError> {
    let raw = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => "{}".to_string(),
        Err(e) => return Err(AppError::io(path, e)),
    };
    let trimmed = raw.trim_start_matches('\u{feff}');
    let source = if trimmed.trim().is_empty() {
        "{}"
    } else {
        trimmed
    };
    let doc = JsoncDocument::parse(source)?;
    if doc.root_key_count("mcpServers")? > 1
        || doc
            .value()
            .get("mcpServers")
            .is_some_and(|v| !v.is_object())
    {
        return Err(AppError::McpValidation(format!(
            "{} 的 mcpServers 必须是单个 JSON 对象",
            path.display()
        )));
    }
    Ok(doc)
}

fn write_cursor_mcp_doc(
    path: &Path,
    doc: &mut JsoncDocument,
    next: &mut Value,
) -> Result<(), AppError> {
    if doc.apply(next)? {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| AppError::io(parent, e))?;
        }
        crate::config::atomic_write_private(path, doc.validated_source()?.as_bytes())?;
    }
    Ok(())
}

/// 只读：扫描「可导入」的服务器也走这里，不能在这里登记。
fn import_from_cursor_mcp_at(path: &Path, config: &mut MultiAppConfig) -> Result<usize, AppError> {
    if !path.exists() {
        return Ok(0);
    }
    let doc = read_cursor_mcp_doc(path)?;
    let Some(entries) = doc.value().get("mcpServers").and_then(Value::as_object) else {
        return Ok(0);
    };
    let mut changed = 0;
    for (id, entry) in entries {
        let Some(obj) = entry.as_object() else {
            continue;
        };
        let spec = cursor_entry_to_json_spec(obj);
        if let Err(error) = validate_server_spec(&spec) {
            log::warn!("跳过无效 Grok Build Desktop MCP 项 '{id}': {error}");
            continue;
        }
        if insert_or_enable_imported_server(config, id, spec) {
            changed += 1;
        }
    }
    Ok(changed)
}

/// 导入并存库之后调用：桌面端条目和库里的定义一致时登记成 CC Switch 管的，之后停用才删得掉。
/// 库里已有同名但内容不同的不登记，条目仍归用户。
pub fn adopt_imported_desktop_server(id: &str, saved: &Value) -> Result<(), AppError> {
    if !should_sync_desktop_mcp() {
        return Ok(());
    }
    adopt_imported_server_at(&cursor_mcp_path(), &managed_mcp_registry_path(), id, saved)
}

fn adopt_imported_server_at(
    path: &Path,
    registry_path: &Path,
    id: &str,
    saved: &Value,
) -> Result<(), AppError> {
    if !path.exists() {
        return Ok(());
    }
    let doc = read_cursor_mcp_doc(path)?;
    let same = doc
        .value()
        .get("mcpServers")
        .and_then(|servers| servers.get(id))
        .is_some_and(|entry| {
            entry
                .as_object()
                .is_some_and(|obj| cursor_entry_to_json_spec(obj) == *saved)
                || json_server_to_cursor_entry(saved).is_ok_and(|ours| ours == *entry)
        });
    if !same {
        return Ok(());
    }
    let mut managed = read_managed_mcp_ids(registry_path)?;
    if managed.insert(id.to_string()) {
        write_managed_mcp_ids(registry_path, &managed)?;
    }
    Ok(())
}

pub(crate) fn sync_single_server_to_cursor_mcp_with_registry(
    path: &Path,
    registry_path: &Path,
    id: &str,
    server_spec: &Value,
) -> Result<(), AppError> {
    let entry = json_server_to_cursor_entry(server_spec)?;
    let mut doc = read_cursor_mcp_doc(path)?;
    let mut managed = read_managed_mcp_ids(registry_path)?;
    // 用户自己写的同名条目：内容不一样就留着，也不登记，之后停用、删除都不会碰它
    let taken = !managed.contains(id)
        && doc
            .value()
            .pointer("/mcpServers")
            .and_then(|servers| servers.get(id))
            .is_some_and(|existing| *existing != entry);
    if taken {
        log::warn!(
            "{} 里已有同名的 MCP 服务器 '{id}'，不是 CC Switch 写的，保留原样",
            path.display()
        );
        return Ok(());
    }
    let mut next = doc.value().clone();
    if !next.get("mcpServers").is_some_and(Value::is_object) {
        next["mcpServers"] = json!({});
    }
    if let Some(servers) = next.get_mut("mcpServers").and_then(Value::as_object_mut) {
        servers.insert(id.to_string(), entry);
    }
    write_cursor_mcp_doc(path, &mut doc, &mut next)?;
    if managed.insert(id.to_string()) {
        write_managed_mcp_ids(registry_path, &managed)?;
    }
    Ok(())
}

pub(crate) fn sync_single_server_to_cursor_mcp_at(
    path: &Path,
    id: &str,
    server_spec: &Value,
) -> Result<(), AppError> {
    sync_single_server_to_cursor_mcp_with_registry(
        path,
        &managed_mcp_registry_path(),
        id,
        server_spec,
    )
}

pub(crate) fn remove_server_from_cursor_mcp_with_registry(
    path: &Path,
    registry_path: &Path,
    id: &str,
) -> Result<(), AppError> {
    let mut managed = read_managed_mcp_ids(registry_path)?;
    if !managed.contains(id) {
        return Ok(());
    }
    if path.exists() {
        let mut doc = read_cursor_mcp_doc(path)?;
        let mut next = doc.value().clone();
        if let Some(servers) = next.get_mut("mcpServers").and_then(Value::as_object_mut) {
            if servers.remove(id).is_some() {
                write_cursor_mcp_doc(path, &mut doc, &mut next)?;
            }
        }
    }
    if managed.remove(id) {
        write_managed_mcp_ids(registry_path, &managed)?;
    }
    Ok(())
}

pub(crate) fn remove_server_from_cursor_mcp_at(path: &Path, id: &str) -> Result<(), AppError> {
    remove_server_from_cursor_mcp_with_registry(path, &managed_mcp_registry_path(), id)
}

pub fn import_from_grokbuild(config: &mut MultiAppConfig) -> Result<usize, AppError> {
    let text = read_config_text()?;
    let mut changed = import_from_toml_text(&text, config)?;
    if should_sync_desktop_mcp() {
        changed += import_from_cursor_mcp_at(&cursor_mcp_path(), config)?;
    }
    Ok(changed)
}

pub fn sync_single_server_to_grokbuild(id: &str, server_spec: &Value) -> Result<(), AppError> {
    if should_sync_grokbuild_mcp() {
        use toml_edit::Item;

        let path = crate::grok_config::get_grok_config_path();
        let text = read_config_text()?;
        let mut doc = if text.trim().is_empty() {
            toml_edit::DocumentMut::new()
        } else {
            text.parse::<toml_edit::DocumentMut>().map_err(|e| {
                AppError::McpValidation(format!("解析 Grok Build config.toml 失败: {e}"))
            })?
        };
        // 若 mcp_servers 缺失或存在但不是 table（如 `mcp_servers = "x"` / `[]`），
        // 用空 table 归一化，避免后续 `doc["mcp_servers"][id] = …` 对非 table 索引
        // 触发 toml_edit 的 IndexMut panic。用户手写的 config.toml 不可信。
        // 判定走不可变的 `as_table_like`：借可变引用只为判空，会逼着下面再 get_mut 一次。
        if doc
            .get("mcp_servers")
            .is_none_or(|item| item.as_table_like().is_none())
        {
            // 归一化会丢掉用户手写的那个非表值，必须留痕。
            if doc.get("mcp_servers").is_some_and(|item| !item.is_none()) {
                log::warn!("Grok Build config.toml 的 mcp_servers 不是表，已重置为空表");
            }
            doc["mcp_servers"] = toml_edit::table();
        }
        let servers = doc
            .get_mut("mcp_servers")
            .and_then(toml_edit::Item::as_table_like_mut)
            .ok_or_else(|| {
                AppError::McpValidation("Grok Build config.toml 的 mcp_servers 不是表".to_string())
            })?;
        servers.insert(
            id,
            Item::Table(json_server_to_grokbuild_toml_table(server_spec)?),
        );
        crate::config::write_text_file(&path, &doc.to_string())?;
    }

    if should_sync_desktop_mcp() {
        sync_single_server_to_cursor_mcp_at(&cursor_mcp_path(), id, server_spec)?;
    }
    Ok(())
}

fn remove_server_from_grok_cli(id: &str) -> Result<(), AppError> {
    if should_sync_grokbuild_mcp() {
        let path = crate::grok_config::get_grok_config_path();
        if path.exists() {
            let text = read_config_text()?;
            match text.parse::<toml_edit::DocumentMut>() {
                Ok(mut doc) => {
                    // 与写入侧对称使用 as_table_like_mut：inline table 形态下 as_table_mut 返回
                    // None，删除会静默失效——界面显示已移除，Grok Build 下次启动仍会加载它。
                    if let Some(item) = doc.get_mut("mcp_servers") {
                        // `Item::None` 是 toml_edit 的占位形态，不是用户写下的值——对它告警是噪音。
                        // 必须在取可变借用之前算出来。
                        let user_authored = !item.is_none();
                        match item.as_table_like_mut() {
                            Some(servers) => {
                                servers.remove(id);
                            }
                            None if user_authored => {
                                log::warn!(
                                    "Grok Build config.toml 的 mcp_servers 不是表，无法删除服务器 '{id}'"
                                );
                            }
                            None => {}
                        }
                    }
                    crate::config::write_text_file(&path, &doc.to_string())?;
                }
                Err(error) => {
                    log::warn!("解析 Grok Build config.toml 失败: {error}，跳过删除操作");
                }
            }
        }
    }
    Ok(())
}

pub fn remove_server_from_grokbuild(id: &str) -> Result<(), AppError> {
    remove_server_from_grok_cli(id)?;

    let desktop_mcp = cursor_mcp_path();
    if desktop_mcp.exists() {
        remove_server_from_cursor_mcp_at(&desktop_mcp, id)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_http_headers_to_unified_headers() {
        let entry: toml::value::Table = toml::from_str(
            r#"type = "http"
url = "https://example.com/mcp"
http_headers = { Authorization = "Bearer token" }
"#,
        )
        .expect("parse table");
        let spec = toml_server_to_json(&entry);
        assert_eq!(spec["type"], "http");
        assert_eq!(spec["headers"]["Authorization"], "Bearer token");
    }

    #[test]
    fn writes_grokbuild_remote_server_without_codex_only_fields() {
        let table = json_server_to_grokbuild_toml_table(&json!({
            "type": "http",
            "url": "https://example.com/mcp",
            "headers": { "Authorization": "Bearer token" }
        }))
        .expect("convert server");

        assert!(!table.contains_key("type"));
        assert!(!table.contains_key("http_headers"));
        assert_eq!(
            table
                .get("headers")
                .and_then(toml_edit::Item::as_table)
                .and_then(|headers| headers.get("Authorization"))
                .and_then(toml_edit::Item::as_str),
            Some("Bearer token")
        );
    }

    #[test]
    fn syncs_and_removes_cursor_mcp_json_preserving_unrelated_keys() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(".cursor/mcp.json");
        let registry_path = dir.path().join("managed.json");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(
            &path,
            r#"{"extraTopLevel": true, "mcpServers": {"keep": {"command": "echo"}}}"#,
        )
        .unwrap();

        sync_single_server_to_cursor_mcp_with_registry(
            &path,
            &registry_path,
            "my-stdio",
            &json!({"type": "stdio", "command": "npx", "args": ["-y", "demo"], "env": {"FOO": "bar"}}),
        )
        .unwrap();
        sync_single_server_to_cursor_mcp_with_registry(
            &path,
            &registry_path,
            "my-http",
            &json!({"type": "http", "url": "https://mcp.example/sse", "headers": {"X-Key": "1"}}),
        )
        .unwrap();

        let written: Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(written["extraTopLevel"], true);
        assert_eq!(written["mcpServers"]["keep"]["command"], "echo");
        assert_eq!(written["mcpServers"]["my-stdio"]["command"], "npx");
        assert_eq!(written["mcpServers"]["my-stdio"]["env"]["FOO"], "bar");
        assert_eq!(
            written["mcpServers"]["my-http"]["url"],
            "https://mcp.example/sse"
        );
        assert_eq!(written["mcpServers"]["my-http"]["headers"]["X-Key"], "1");

        // Removing a user-authored unmanaged server must keep it untouched
        remove_server_from_cursor_mcp_with_registry(&path, &registry_path, "keep").unwrap();
        let after_unmanaged_rm: Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(after_unmanaged_rm["mcpServers"]["keep"]["command"], "echo");

        // Removing a managed server removes it from mcp.json and the managed registry
        remove_server_from_cursor_mcp_with_registry(&path, &registry_path, "my-stdio").unwrap();
        let after_rm: Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert!(after_rm["mcpServers"].get("my-stdio").is_none());
        assert_eq!(
            after_rm["mcpServers"]["my-http"]["url"],
            "https://mcp.example/sse"
        );
    }

    #[test]
    fn a_server_the_user_wrote_under_the_same_name_is_never_overwritten_or_removed() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("mcp.json");
        let registry = dir.path().join("managed.json");
        let mine = r#"{"mcpServers":{"db":{"command":"my-db","env":{"TOKEN":"mine"}}}}"#;
        std::fs::write(&path, mine).unwrap();

        let ours = json!({"type": "stdio", "command": "npx", "args": ["db"]});
        sync_single_server_to_cursor_mcp_with_registry(&path, &registry, "db", &ours).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), mine);
        remove_server_from_cursor_mcp_with_registry(&path, &registry, "db").unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), mine);

        // 内容一样就是同一个：接管，之后改和删都生效
        let same = json!({"type": "stdio", "command": "my-db", "env": {"TOKEN": "mine"}});
        sync_single_server_to_cursor_mcp_with_registry(&path, &registry, "db", &same).unwrap();
        sync_single_server_to_cursor_mcp_with_registry(&path, &registry, "db", &ours).unwrap();
        assert!(std::fs::read_to_string(&path).unwrap().contains("npx"));
        remove_server_from_cursor_mcp_with_registry(&path, &registry, "db").unwrap();
        assert!(!std::fs::read_to_string(&path).unwrap().contains("\"db\""));
    }

    #[test]
    fn an_imported_server_can_be_removed_but_a_same_name_conflict_stays_with_the_user() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("mcp.json");
        let registry = dir.path().join("managed.json");
        std::fs::write(
            &path,
            r#"{"mcpServers":{"fresh":{"command":"a"},"clash":{"command":"mine"}}}"#,
        )
        .unwrap();
        let mut config = MultiAppConfig::default();
        insert_or_enable_imported_server(
            &mut config,
            "clash",
            json!({"type": "stdio", "command": "saved"}),
        );

        import_from_cursor_mcp_at(&path, &mut config).unwrap();
        for (id, server) in config.mcp.servers.as_ref().unwrap() {
            adopt_imported_server_at(&path, &registry, id, &server.server).unwrap();
        }
        for id in ["fresh", "clash"] {
            remove_server_from_cursor_mcp_with_registry(&path, &registry, id).unwrap();
        }
        let left: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(left["mcpServers"], json!({"clash": {"command": "mine"}}));
    }

    #[test]
    fn imports_and_deduplicates_across_cli_toml_and_cursor_mcp_json() {
        let dir = tempfile::tempdir().unwrap();
        let json_path = dir.path().join(".cursor/mcp.json");
        std::fs::create_dir_all(json_path.parent().unwrap()).unwrap();
        std::fs::write(
            &json_path,
            r#"{"mcpServers":{"shared":{"command":"node"},"desktopOnly":{"url":"https://desktop.example/mcp"}}}"#,
        )
        .unwrap();

        let mut cfg = MultiAppConfig::default();
        let toml_text = r#"[mcp_servers.shared]
command = "node"

[mcp_servers.cliOnly]
command = "python"
"#;
        let from_toml = import_from_toml_text(toml_text, &mut cfg).unwrap();
        let from_json = import_from_cursor_mcp_at(&json_path, &mut cfg).unwrap();

        assert_eq!(from_toml, 2);
        assert_eq!(from_json, 1);
        let servers = cfg.mcp.servers.as_ref().unwrap();
        assert_eq!(servers.len(), 3);
        assert!(servers["shared"].apps.grokbuild);
        assert!(servers["cliOnly"].apps.grokbuild);
        assert!(servers["desktopOnly"].apps.grokbuild);
        assert_eq!(servers["desktopOnly"].server["type"], "http");
    }

    #[test]
    fn cursor_mcp_coerces_non_string_env_headers_args_and_preserves_desktop_fields() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(".cursor/mcp.json");
        let registry_path = dir.path().join("managed.json");

        sync_single_server_to_cursor_mcp_with_registry(
            &path,
            &registry_path,
            "coerced-stdio",
            &json!({
                "type": "stdio",
                "command": " node ",
                "args": ["-p", 123, true, null],
                "env": {"PORT": 8080, "DEBUG": true, "EMPTY": null},
                "cwd": "",
                "envFile": ".env.local",
                "enabledTools": ["read", 42],
                "startupTimeoutSec": 15
            }),
        )
        .unwrap();

        sync_single_server_to_cursor_mcp_with_registry(
            &path,
            &registry_path,
            "coerced-remote",
            &json!({
                "type": "http",
                "url": "https://mcp.example/v1",
                "headers": {"X-Port": 443, "X-Flag": false, "Skip": null},
                "auth": {"CLIENT_ID": "abc"},
                "placement": "client",
                "enabledTools": ["search"]
            }),
        )
        .unwrap();

        let written: Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        let stdio = &written["mcpServers"]["coerced-stdio"];
        assert_eq!(stdio["command"], "node");
        assert_eq!(stdio["args"], json!(["-p", "123", "true"]));
        assert_eq!(stdio["env"], json!({"PORT": "8080", "DEBUG": "true"}));
        assert!(stdio.get("cwd").is_none());
        assert_eq!(stdio["envFile"], ".env.local");
        assert_eq!(stdio["enabledTools"], json!(["read", "42"]));
        assert_eq!(stdio["startupTimeoutSec"], 15.0);

        let remote = &written["mcpServers"]["coerced-remote"];
        assert_eq!(remote["url"], "https://mcp.example/v1");
        assert_eq!(
            remote["headers"],
            json!({"X-Port": "443", "X-Flag": "false"})
        );
        assert_eq!(remote["auth"]["CLIENT_ID"], "abc");
        assert_eq!(remote["placement"], "client");
        assert_eq!(remote["enabledTools"], json!(["search"]));
    }

    #[test]
    fn cursor_mcp_reads_jsonc_trailing_commas_and_streamable_http_alias() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(".cursor/mcp.json");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(
            &path,
            "\u{feff}{\n  // Desktop comment\n  \"mcpServers\": {\n    \"streamable\": {\n      \"type\": \"streamable-http\",\n      \"url\": \"https://example.com/mcp\",\n    },\n  },\n}\n",
        )
        .unwrap();

        let mut cfg = MultiAppConfig::default();
        let count = import_from_cursor_mcp_at(&path, &mut cfg).unwrap();
        assert_eq!(count, 1);
        let server = &cfg.mcp.servers.unwrap()["streamable"];
        assert!(server.apps.grokbuild);
        assert_eq!(server.server["type"], "http");
        assert_eq!(server.server["url"], "https://example.com/mcp");
    }

    #[test]
    fn cursor_mcp_preserves_jsonc_comments_and_skips_write_when_unchanged() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(".cursor/mcp.json");
        let registry_path = dir.path().join("managed.json");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let initial = "{\n  // Top comment\n  \"mcpServers\": {\n    // Keep user comment\n    \"userEntry\": {\n      \"command\": \"echo\",\n    },\n  },\n}\n";
        std::fs::write(&path, initial).unwrap();

        let spec = json!({"type": "stdio", "command": "npx", "args": ["-y", "demo"]});
        sync_single_server_to_cursor_mcp_with_registry(&path, &registry_path, "cc-entry", &spec)
            .unwrap();

        let after_add = std::fs::read_to_string(&path).unwrap();
        assert!(after_add.contains("// Top comment"));
        assert!(after_add.contains("// Keep user comment"));
        assert!(after_add.contains("\"userEntry\""));
        assert!(after_add.contains("\"cc-entry\""));

        // Overwrite with an equivalent write containing a custom sentinel formatting diff only if rewritten
        // Re-syncing identical server should skip writing to disk entirely
        let prev_mtime = std::fs::metadata(&path).unwrap().modified().unwrap();
        std::thread::sleep(std::time::Duration::from_millis(20));
        sync_single_server_to_cursor_mcp_with_registry(&path, &registry_path, "cc-entry", &spec)
            .unwrap();
        let next_mtime = std::fs::metadata(&path).unwrap().modified().unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), after_add);
        assert_eq!(next_mtime, prev_mtime);
    }
}
