//! Step Code MCP 同步和导入模块
//!
//! Step Code 的 MCP 配置位于 `<configRoot>/config.toml`（默认 `~/.stepcode/config.toml`）
//! 的 `[mcp_servers.<name>]` 表中（Codex 风格 TOML）：
//! - 仅支持 `stdio`（`command` / `args` / `cwd` / `env`）与 Streamable `http`
//!   （`url` / `http_headers` / `bearer_token_env_var` / `env_http_headers` 等）；
//! - 明确拒绝不支持的 legacy `sse` 传输；
//! - 使用 `toml_edit` 无损就地编辑，保留原有注释、格式与非 MCP 配置项。

use indexmap::IndexMap;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::fs;
use std::io::Read;
use std::path::Path;
use std::sync::Mutex;

use crate::app_config::{McpApps, McpServer, MultiAppConfig};
use crate::config::atomic_write_private;
use crate::error::AppError;
use crate::stepcode_config::{get_stepcode_config_path, get_stepcode_config_root, MAX_FILE_BYTES};

use super::validation::{spec_transport_type, validate_server_spec};

static WRITE_LOCK: Mutex<()> = Mutex::new(());

/// 共享规范里其他客户端的字段，Step Code 的 `[mcp_servers.*]` 不使用。
const NON_STEPCODE_SERVER_FIELDS: &[&str] = &["timeout", "autoApprove"];

fn read_limited_utf8(path: &Path) -> Result<Option<String>, AppError> {
    let file = match fs::File::open(path) {
        Ok(file) => file,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(AppError::io(path, e)),
    };
    let mut bytes = Vec::new();
    file.take(MAX_FILE_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| AppError::io(path, e))?;
    if bytes.len() as u64 > MAX_FILE_BYTES {
        return Err(AppError::Config("stepcode.errors.fileTooLarge".into()));
    }
    let text = String::from_utf8(bytes).map_err(|e| {
        AppError::McpValidation(format!(
            "Step Code config.toml must be UTF-8 ({}): {e}",
            path.display()
        ))
    })?;
    Ok(Some(text))
}

fn ensure_private_parent(path: &Path) -> Result<(), AppError> {
    let parent = path.parent().ok_or_else(|| {
        AppError::Config(format!(
            "Step Code config path has no parent directory: {}",
            path.display()
        ))
    })?;
    let created = !parent.exists();
    fs::create_dir_all(parent).map_err(|source| AppError::io(parent, source))?;

    #[cfg(not(unix))]
    let _ = created;

    #[cfg(unix)]
    if created {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(parent, fs::Permissions::from_mode(0o700))
            .map_err(|source| AppError::io(parent, source))?;
    }

    Ok(())
}

/// 推断 Step Code `[mcp_servers.*]` 条目的传输类型。
fn stepcode_entry_transport_type(entry_tbl: &toml::value::Table) -> &str {
    if let Some(explicit) = entry_tbl.get("type").and_then(|v| v.as_str()) {
        return explicit;
    }
    if entry_tbl.contains_key("url") {
        "http"
    } else {
        "stdio"
    }
}

fn normalized_stepcode_transport(spec: &Value) -> Result<&'static str, AppError> {
    if !spec.is_object() {
        return Err(AppError::McpValidation(
            "MCP 服务器连接定义必须为 JSON 对象".into(),
        ));
    }

    let raw = spec_transport_type(spec);
    match raw {
        "stdio" => {
            let cmd = spec.get("command").and_then(|v| v.as_str()).unwrap_or("");
            if cmd.trim().is_empty() {
                return Err(AppError::McpValidation(
                    "stdio 类型的 MCP 服务器缺少 command 字段".into(),
                ));
            }
            Ok("stdio")
        }
        "http" | "streamable-http" | "streamable_http" => {
            let url = spec.get("url").and_then(|v| v.as_str()).unwrap_or("");
            if url.trim().is_empty() {
                return Err(AppError::McpValidation(
                    "http 类型的 MCP 服务器缺少 url 字段".into(),
                ));
            }
            Ok("http")
        }
        "sse" => Err(AppError::McpValidation(
            "Step Code does not support legacy 'sse' MCP transport; use 'stdio' or Streamable 'http' instead"
                .into(),
        )),
        other => Err(AppError::McpValidation(format!(
            "Step Code does not support MCP transport '{other}'; use 'stdio' or 'http'"
        ))),
    }
}

fn json_value_to_toml_item(value: &Value, field_name: &str) -> Option<toml_edit::Item> {
    use toml_edit::{Array, Item, Table};

    match value {
        Value::String(s) => Some(toml_edit::value(s.as_str())),
        Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                Some(toml_edit::value(i))
            } else if let Some(f) = n.as_f64() {
                Some(toml_edit::value(f))
            } else {
                log::warn!("跳过 Step Code MCP 字段 '{field_name}': 无法转换的数字 {n}");
                None
            }
        }
        Value::Bool(b) => Some(toml_edit::value(*b)),
        Value::Array(arr) => {
            let mut toml_arr = Array::default();
            let mut expected_kind: Option<u8> = None;

            for item in arr {
                let (kind, pushed) = match item {
                    Value::String(s) => {
                        toml_arr.push(s.as_str());
                        (0u8, true)
                    }
                    Value::Number(n) if n.is_i64() => {
                        if let Some(i) = n.as_i64() {
                            toml_arr.push(i);
                            (1u8, true)
                        } else {
                            (255u8, false)
                        }
                    }
                    Value::Number(n) if n.is_f64() => {
                        if let Some(f) = n.as_f64() {
                            toml_arr.push(f);
                            (2u8, true)
                        } else {
                            (255u8, false)
                        }
                    }
                    Value::Bool(b) => {
                        toml_arr.push(*b);
                        (3u8, true)
                    }
                    _ => (255u8, false),
                };
                if !pushed {
                    log::warn!("跳过 Step Code MCP 字段 '{field_name}': 不支持的数组元素类型");
                    return None;
                }
                if let Some(prev) = expected_kind {
                    if prev != kind {
                        log::warn!("跳过 Step Code MCP 字段 '{field_name}': 不支持混合类型数组");
                        return None;
                    }
                } else {
                    expected_kind = Some(kind);
                }
            }

            Some(Item::Value(toml_edit::Value::Array(toml_arr)))
        }
        Value::Object(obj) => {
            let mut tbl = Table::new();
            for (k, v) in obj {
                if let Some(item) = json_value_to_toml_item(v, k) {
                    tbl[&k[..]] = item;
                }
            }
            if !tbl.is_empty() || obj.is_empty() {
                Some(Item::Table(tbl))
            } else {
                None
            }
        }
        Value::Null => {
            log::debug!("跳过 Step Code MCP 字段 '{field_name}': TOML 不支持 null 值");
            None
        }
    }
}

fn toml_value_to_json(toml_val: &toml::Value) -> Option<Value> {
    match toml_val {
        toml::Value::String(s) => Some(json!(s)),
        toml::Value::Integer(i) => Some(json!(i)),
        toml::Value::Float(f) => Some(json!(f)),
        toml::Value::Boolean(b) => Some(json!(b)),
        toml::Value::Array(arr) => {
            let items: Vec<Value> = arr.iter().filter_map(toml_value_to_json).collect();
            Some(Value::Array(items))
        }
        toml::Value::Table(tbl) => {
            let mut obj = serde_json::Map::new();
            for (k, v) in tbl {
                if let Some(val) = toml_value_to_json(v) {
                    obj.insert(k.clone(), val);
                }
            }
            Some(Value::Object(obj))
        }
        toml::Value::Datetime(_) => None,
    }
}

/// 将统一 MCP JSON 规范转换为 Step Code `[mcp_servers.<id>]` TOML 表。
pub(super) fn json_server_to_stepcode_toml_table(
    spec: &Value,
) -> Result<toml_edit::Table, AppError> {
    use toml_edit::{Array, Item, Table};

    let typ = normalized_stepcode_transport(spec)?;
    let mut t = Table::new();

    let skipped_fields: &[&str] = match typ {
        "stdio" => &[
            "type",
            "command",
            "args",
            "env",
            "cwd",
            // HTTP-only fields
            "url",
            "headers",
            "http_headers",
            "env_http_headers",
            "http_headers_helper",
            "bearer_token_env_var",
            "oauth_resource",
            "oauth",
        ],
        "http" => &[
            "type",
            "url",
            "headers",
            "http_headers",
            // stdio-only fields
            "command",
            "args",
            "env",
            "env_vars",
            "cwd",
        ],
        _ => unreachable!("validated above"),
    };

    match typ {
        "stdio" => {
            let cmd = spec.get("command").and_then(|v| v.as_str()).unwrap_or("");
            t["command"] = toml_edit::value(cmd);

            if let Some(args) = spec.get("args").and_then(|v| v.as_array()) {
                let mut arr_v = Array::default();
                for a in args.iter().filter_map(|x| x.as_str()) {
                    arr_v.push(a);
                }
                if !arr_v.is_empty() {
                    t["args"] = Item::Value(toml_edit::Value::Array(arr_v));
                }
            }

            if let Some(cwd) = spec.get("cwd").and_then(|v| v.as_str()) {
                if !cwd.trim().is_empty() {
                    t["cwd"] = toml_edit::value(cwd);
                }
            }

            if let Some(env) = spec.get("env").and_then(|v| v.as_object()) {
                let mut env_tbl = Table::new();
                for (k, v) in env {
                    if let Some(s) = v.as_str() {
                        env_tbl[&k[..]] = toml_edit::value(s);
                    }
                }
                if !env_tbl.is_empty() {
                    t["env"] = Item::Table(env_tbl);
                }
            }
        }
        "http" => {
            let url = spec.get("url").and_then(|v| v.as_str()).unwrap_or("");
            t["url"] = toml_edit::value(url);

            let headers = spec
                .get("headers")
                .and_then(|v| v.as_object())
                .or_else(|| spec.get("http_headers").and_then(|v| v.as_object()));
            if let Some(headers) = headers {
                let mut h_tbl = Table::new();
                for (k, v) in headers {
                    if let Some(s) = v.as_str() {
                        h_tbl[&k[..]] = toml_edit::value(s);
                    }
                }
                if !h_tbl.is_empty() {
                    t["http_headers"] = Item::Table(h_tbl);
                }
            }
        }
        _ => unreachable!("validated above"),
    }

    if let Some(obj) = spec.as_object() {
        for (key, value) in obj {
            if skipped_fields.contains(&key.as_str())
                || NON_STEPCODE_SERVER_FIELDS.contains(&key.as_str())
            {
                continue;
            }
            if let Some(toml_item) = json_value_to_toml_item(value, key) {
                t[&key[..]] = toml_item;
            }
        }
    }

    Ok(t)
}

fn upsert_mcp_server_table(
    doc: &mut toml_edit::DocumentMut,
    id: &str,
    table: toml_edit::Table,
) -> Result<(), AppError> {
    if doc
        .get_mut("mcp_servers")
        .and_then(toml_edit::Item::as_table_like_mut)
        .is_none()
    {
        if doc.get("mcp_servers").is_some_and(|item| !item.is_none()) {
            log::warn!("Step Code config.toml 的 mcp_servers 不是表，已重置为空表");
        }
        doc["mcp_servers"] = toml_edit::table();
    }
    let servers = doc
        .get_mut("mcp_servers")
        .and_then(toml_edit::Item::as_table_like_mut)
        .ok_or_else(|| {
            AppError::McpValidation("Step Code config.toml 的 mcp_servers 不是表".to_string())
        })?;
    servers.insert(id, toml_edit::Item::Table(table));
    Ok(())
}

fn remove_mcp_server_from_doc(doc: &mut toml_edit::DocumentMut, id: &str) -> bool {
    if let Some(item) = doc.get_mut("mcp_servers") {
        let user_authored = !item.is_none();
        match item.as_table_like_mut() {
            Some(mcp_servers) => return mcp_servers.remove(id).is_some(),
            None if user_authored => {
                log::warn!("Step Code config.toml 的 mcp_servers 不是表，无法删除服务器 '{id}'");
            }
            None => {}
        }
    }
    false
}

fn sync_file_locked(config_path: &Path, id: &str, spec: Option<&Value>) -> Result<(), AppError> {
    // 校验优先于所有磁盘读/写：非法配置（如 sse）绝不创建目录或改文件。
    let toml_table = match spec {
        Some(spec) => Some(json_server_to_stepcode_toml_table(spec)?),
        None => None,
    };

    let existing = read_limited_utf8(config_path)?;

    if toml_table.is_none() && existing.is_none() {
        return Ok(());
    }

    let mut doc = match existing {
        Some(content) => content.parse::<toml_edit::DocumentMut>().map_err(|e| {
            AppError::McpValidation(format!("解析 Step Code config.toml 失败: {e}"))
        })?,
        None => toml_edit::DocumentMut::new(),
    };

    match toml_table {
        Some(table) => {
            upsert_mcp_server_table(&mut doc, id, table)?;
        }
        None => {
            if !remove_mcp_server_from_doc(&mut doc, id) {
                return Ok(());
            }
        }
    }

    let new_text = doc.to_string();
    if new_text.len() as u64 > MAX_FILE_BYTES {
        return Err(AppError::Config("stepcode.errors.fileTooLarge".into()));
    }

    ensure_private_parent(config_path)?;
    atomic_write_private(config_path, new_text.as_bytes())
}

/// 显式同步单个 MCP 服务器到 Step Code `config.toml`（必要时创建目录与文件）。
#[allow(dead_code)]
pub fn sync_single_server_to_stepcode(id: &str, server_spec: &Value) -> Result<(), AppError> {
    let _guard = crate::sync_utils::lock_file_operation(&WRITE_LOCK);
    let config_path = get_stepcode_config_path()?;
    sync_file_locked(&config_path, id, Some(server_spec))
}

/// 从 Step Code `config.toml` 中移除单个 MCP 服务器（文件不存在时直接跳过）。
pub fn remove_server_from_stepcode(id: &str) -> Result<(), AppError> {
    let _guard = crate::sync_utils::lock_file_operation(&WRITE_LOCK);
    let config_path = get_stepcode_config_path()?;
    sync_file_locked(&config_path, id, None)
}

/// 与数据库提交原子绑定：写入 `config.toml` 并在 DB 提交失败或 panic 时回滚文件。
pub(crate) fn sync_and_commit<T>(
    id: &str,
    spec: Option<&Value>,
    commit: impl FnOnce() -> Result<T, AppError>,
) -> Result<T, AppError> {
    // 在进入文件回滚包装前先校验，确保非法传输不会触碰文件系统。
    if let Some(spec) = spec {
        normalized_stepcode_transport(spec)?;
    }
    let _guard = crate::sync_utils::lock_file_operation(&WRITE_LOCK);
    let config_path = get_stepcode_config_path()?;
    crate::mcode_config::write_and_commit(
        &config_path,
        || sync_file_locked(&config_path, id, spec),
        commit,
    )
}

/// 批量/重同步路径使用的单条同步：若 Step Code 配置根目录不存在则跳过，不凭空创建目录。
pub(crate) fn sync_if_initialized(id: &str, spec: Option<&Value>) -> Result<(), AppError> {
    let _guard = crate::sync_utils::lock_file_operation(&WRITE_LOCK);
    if !get_stepcode_config_root()?.exists() {
        return Ok(());
    }
    let config_path = get_stepcode_config_path()?;
    sync_file_locked(&config_path, id, spec)
}

/// 批量同步所有已启用 Step Code 的 MCP 服务器。
///
/// 若 `<configRoot>` 目录不存在（用户未安装/未初始化 Step Code），跳过写入，
/// 避免凭空创建 `~/.stepcode/config.toml`。
#[allow(dead_code)]
pub fn sync_enabled_to_stepcode(servers: &IndexMap<String, McpServer>) -> Result<(), AppError> {
    let _guard = crate::sync_utils::lock_file_operation(&WRITE_LOCK);
    if !get_stepcode_config_root()?.exists() {
        return Ok(());
    }
    let config_path = get_stepcode_config_path()?;
    for server in servers.values() {
        if server.apps.stepcode {
            sync_file_locked(&config_path, &server.id, Some(&server.server))?;
        }
    }
    Ok(())
}

/// 从 Step Code `<configRoot>/config.toml` 的 `[mcp_servers.*]` 导入 MCP 到统一结构。
pub fn import_from_stepcode(config: &mut MultiAppConfig) -> Result<usize, AppError> {
    let config_path = get_stepcode_config_path()?;
    let Some(text) = read_limited_utf8(&config_path)? else {
        return Ok(0);
    };
    if text.trim().is_empty() {
        return Ok(0);
    }

    let root: toml::Table = toml::from_str(&text)
        .map_err(|e| AppError::McpValidation(format!("解析 Step Code config.toml 失败: {e}")))?;

    let Some(servers_tbl) = root.get("mcp_servers").and_then(|v| v.as_table()) else {
        return Ok(0);
    };

    let servers = config.mcp.servers.get_or_insert_with(HashMap::new);
    let mut changed = 0usize;

    for (id, entry_val) in servers_tbl {
        let Some(entry_tbl) = entry_val.as_table() else {
            continue;
        };

        // 显式禁用的条目不标记为启用导入，避免反向同步时覆盖用户意图。
        if entry_tbl.get("enabled").and_then(toml::Value::as_bool) == Some(false) {
            log::debug!("跳过 Step Code 中已禁用的 MCP 项 '{id}'");
            continue;
        }

        let raw_typ = stepcode_entry_transport_type(entry_tbl);
        let typ = match raw_typ {
            "stdio" => "stdio",
            "http" | "streamable-http" | "streamable_http" => "http",
            other => {
                log::warn!("跳过 Step Code 不支持的传输类型 '{other}' 的 MCP 项 '{id}'");
                continue;
            }
        };

        let mut spec = serde_json::Map::new();
        spec.insert("type".into(), json!(typ));

        let core_fields: &[&str] = match typ {
            "stdio" => &["type", "command", "args", "env", "cwd"],
            "http" => &["type", "url", "headers", "http_headers"],
            _ => &["type"],
        };

        match typ {
            "stdio" => {
                if let Some(cmd) = entry_tbl.get("command").and_then(|v| v.as_str()) {
                    spec.insert("command".into(), json!(cmd));
                }
                if let Some(args) = entry_tbl.get("args").and_then(|v| v.as_array()) {
                    let arr: Vec<Value> = args
                        .iter()
                        .filter_map(|x| x.as_str())
                        .map(|s| json!(s))
                        .collect();
                    if !arr.is_empty() {
                        spec.insert("args".into(), Value::Array(arr));
                    }
                }
                if let Some(cwd) = entry_tbl.get("cwd").and_then(|v| v.as_str()) {
                    if !cwd.trim().is_empty() {
                        spec.insert("cwd".into(), json!(cwd));
                    }
                }
                if let Some(env_tbl) = entry_tbl.get("env").and_then(|v| v.as_table()) {
                    let mut env_json = serde_json::Map::new();
                    for (k, v) in env_tbl {
                        if let Some(sv) = v.as_str() {
                            env_json.insert(k.clone(), json!(sv));
                        }
                    }
                    if !env_json.is_empty() {
                        spec.insert("env".into(), Value::Object(env_json));
                    }
                }
            }
            "http" => {
                if let Some(url) = entry_tbl.get("url").and_then(|v| v.as_str()) {
                    spec.insert("url".into(), json!(url));
                }
                let headers_tbl = entry_tbl
                    .get("http_headers")
                    .and_then(|v| v.as_table())
                    .or_else(|| entry_tbl.get("headers").and_then(|v| v.as_table()));
                if let Some(headers_tbl) = headers_tbl {
                    let mut headers_json = serde_json::Map::new();
                    for (k, v) in headers_tbl {
                        if let Some(sv) = v.as_str() {
                            headers_json.insert(k.clone(), json!(sv));
                        }
                    }
                    if !headers_json.is_empty() {
                        spec.insert("headers".into(), Value::Object(headers_json));
                    }
                }
            }
            _ => continue,
        }

        for (key, toml_val) in entry_tbl {
            if core_fields.contains(&key.as_str()) {
                continue;
            }
            if let Some(val) = toml_value_to_json(toml_val) {
                spec.insert(key.clone(), val);
            }
        }

        let spec_v = Value::Object(spec);
        if let Err(e) = validate_server_spec(&spec_v) {
            log::warn!("跳过无效 Step Code MCP 项 '{id}': {e}");
            continue;
        }

        if let Some(existing) = servers.get_mut(id) {
            if !existing.apps.stepcode {
                existing.apps.stepcode = true;
                changed += 1;
            }
        } else {
            servers.insert(
                id.clone(),
                McpServer {
                    id: id.clone(),
                    name: id.clone(),
                    server: spec_v,
                    apps: McpApps {
                        stepcode: true,
                        ..Default::default()
                    },
                    description: None,
                    homepage: None,
                    docs: None,
                    tags: Vec::new(),
                },
            );
            changed += 1;
        }
    }

    Ok(changed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app_config::AppType;
    use crate::database::Database;
    use crate::services::McpService;
    use crate::stepcode_config::test_support::TestAgentDir;
    use crate::store::AppState;
    use serial_test::serial;
    use std::sync::Arc;

    #[test]
    #[serial]
    fn stdio_and_http_roundtrip_preserves_unrelated_toml_and_comments() {
        let _agent = TestAgentDir::new();
        let path = get_stepcode_config_path().unwrap();
        let original = r#"# Step Code user config
defaultProvider = "deepseek"
defaultModel = "deepseek-reasoner"

[tools.approval]
mode = "auto" # keep inline comment
"#;
        fs::write(&path, original).unwrap();

        let stdio_spec = json!({
            "type": "stdio",
            "command": "npx",
            "args": ["-y", "@modelcontextprotocol/server-filesystem", "/tmp"],
            "cwd": "/tmp",
            "env": { "NODE_ENV": "production" },
            "startup_timeout_sec": 30,
            "enabled_tools": ["read_file"],
            "timeout": 9999,
            "autoApprove": ["read_file"]
        });
        let http_spec = json!({
            "type": "http",
            "url": "https://mcp.example.com/v1",
            "headers": { "X-Api-Key": "secret-token" },
            "bearer_token_env_var": "MCP_TOKEN",
            "env_http_headers": { "X-Tenant": "TENANT_ID" },
            "tool_timeout_sec": 60,
            "disabled_tools": ["danger"],
            "oauth": { "enabled": true, "client_id": "cid-1", "scopes": ["read", "write"] }
        });

        sync_single_server_to_stepcode("fs", &stdio_spec).unwrap();
        sync_single_server_to_stepcode("remote", &http_spec).unwrap();

        let written = fs::read_to_string(&path).unwrap();
        assert!(written.contains("# Step Code user config"));
        assert!(written.contains("# keep inline comment"));
        assert!(written.contains("defaultProvider = \"deepseek\""));
        assert!(written.contains("[tools.approval]"));
        assert!(!written.contains("autoApprove"));
        assert!(!written.contains("type = \"stdio\""));
        assert!(!written.contains("type = \"http\""));

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }

        // Import back and verify round-trip
        let mut multi = MultiAppConfig::default();
        let count = import_from_stepcode(&mut multi).unwrap();
        assert_eq!(count, 2);
        let servers = multi.mcp.servers.unwrap();

        let fs_srv = &servers["fs"];
        assert!(fs_srv.apps.stepcode);
        assert_eq!(fs_srv.server["type"], "stdio");
        assert_eq!(fs_srv.server["command"], "npx");
        assert_eq!(fs_srv.server["cwd"], "/tmp");
        assert_eq!(fs_srv.server["env"]["NODE_ENV"], "production");
        assert_eq!(fs_srv.server["startup_timeout_sec"], 30);
        assert_eq!(fs_srv.server["enabled_tools"], json!(["read_file"]));

        let remote_srv = &servers["remote"];
        assert!(remote_srv.apps.stepcode);
        assert_eq!(remote_srv.server["type"], "http");
        assert_eq!(remote_srv.server["url"], "https://mcp.example.com/v1");
        assert_eq!(remote_srv.server["headers"]["X-Api-Key"], "secret-token");
        assert_eq!(remote_srv.server["bearer_token_env_var"], "MCP_TOKEN");
        assert_eq!(
            remote_srv.server["env_http_headers"]["X-Tenant"],
            "TENANT_ID"
        );
        assert_eq!(remote_srv.server["tool_timeout_sec"], 60);
        assert_eq!(remote_srv.server["disabled_tools"], json!(["danger"]));
        assert_eq!(remote_srv.server["oauth"]["enabled"], true);
        assert_eq!(remote_srv.server["oauth"]["client_id"], "cid-1");
        assert_eq!(
            remote_srv.server["oauth"]["scopes"],
            json!(["read", "write"])
        );

        // Remove leaves unrelated config & comments intact
        remove_server_from_stepcode("fs").unwrap();
        let after_remove = fs::read_to_string(&path).unwrap();
        assert!(after_remove.contains("# Step Code user config"));
        assert!(after_remove.contains("defaultProvider = \"deepseek\""));
        assert!(!after_remove.contains("[mcp_servers.fs]"));
        assert!(after_remove.contains("[mcp_servers.remote]"));
    }

    #[test]
    #[serial]
    fn rejects_legacy_sse_transport_without_touching_config() {
        let dir = tempfile::tempdir().unwrap();
        let missing_root = dir.path().join("uninitialized");
        let _agent = TestAgentDir::at(&missing_root.join("agent"));

        let sse_spec = json!({
            "type": "sse",
            "url": "https://legacy.example.com/sse"
        });

        let err = sync_single_server_to_stepcode("legacy", &sse_spec).unwrap_err();
        assert!(
            matches!(err, AppError::McpValidation(ref msg) if msg.contains("sse")),
            "expected McpValidation error mentioning sse, got: {err:?}"
        );
        assert!(
            !missing_root.exists(),
            "rejected sse sync must not create config root"
        );
    }

    #[test]
    #[serial]
    fn bulk_sync_skips_missing_dir_while_explicit_enable_creates_file() {
        let dir = tempfile::tempdir().unwrap();
        let missing_root = dir.path().join("missing-stepcode");
        let _agent = TestAgentDir::at(&missing_root.join("agent"));
        let config_path = get_stepcode_config_path().unwrap();

        let mut servers = IndexMap::new();
        servers.insert(
            "echo".to_string(),
            McpServer {
                id: "echo".into(),
                name: "Echo".into(),
                server: json!({ "type": "stdio", "command": "npx", "args": ["-y", "echo"] }),
                apps: McpApps {
                    stepcode: true,
                    ..Default::default()
                },
                description: None,
                homepage: None,
                docs: None,
                tags: vec![],
            },
        );

        // Bulk sync must skip when root directory does not exist.
        sync_enabled_to_stepcode(&servers).unwrap();
        assert!(!missing_root.exists());
        assert!(!config_path.exists());

        // Same for McpService::sync_enabled_for_app (project_servers_to_app -> sync_if_initialized)
        let db = Arc::new(Database::memory().unwrap());
        db.save_mcp_server(&servers["echo"]).unwrap();
        let state = AppState::new(db.clone());
        McpService::sync_enabled_for_app(&state, &AppType::StepCode).unwrap();
        assert!(!missing_root.exists());
        assert!(!config_path.exists());

        // Explicit single-server enable via toggle_app creates dir & config.toml
        db.update_mcp_server_app_enabled("echo", &AppType::StepCode, false)
            .unwrap();
        McpService::toggle_app(&state, "echo", AppType::StepCode, true).unwrap();
        assert!(config_path.exists());
        let text = fs::read_to_string(&config_path).unwrap();
        assert!(text.contains("[mcp_servers.echo]"));
        assert!(text.contains("command = \"npx\""));
    }

    #[test]
    #[serial]
    fn rolls_back_config_toml_on_database_commit_failure() {
        let _agent = TestAgentDir::new();
        let config_path = get_stepcode_config_path().unwrap();
        let db = Arc::new(Database::memory().unwrap());
        let server = McpServer {
            id: "managed".into(),
            name: "Managed".into(),
            server: json!({ "type": "stdio", "command": "node" }),
            apps: McpApps {
                stepcode: true,
                ..Default::default()
            },
            description: None,
            homepage: None,
            docs: None,
            tags: vec![],
        };
        db.save_mcp_server(&server).unwrap();

        // Read-only DB: failed first enable must delete newly created config.toml
        db.conn
            .lock()
            .unwrap()
            .execute_batch("PRAGMA query_only = ON")
            .unwrap();
        let state = AppState::new(db.clone());
        assert!(McpService::toggle_app(&state, "managed", AppType::StepCode, true).is_err());
        assert!(!config_path.exists());

        // Existing config.toml must be restored byte-for-byte on failed disable/delete
        let original = b"# keep comment\ndefaultProvider = \"deepseek\"\n\n[mcp_servers.managed]\ncommand = \"node\"\n";
        fs::write(&config_path, original).unwrap();
        assert!(McpService::toggle_app(&state, "managed", AppType::StepCode, false).is_err());
        assert_eq!(fs::read(&config_path).unwrap(), original);
        assert!(McpService::delete_server(&state, "managed").is_err());
        assert_eq!(fs::read(&config_path).unwrap(), original);

        // Once DB is writable, delete commits cleanly
        db.conn
            .lock()
            .unwrap()
            .execute_batch("PRAGMA query_only = OFF")
            .unwrap();
        assert!(McpService::delete_server(&state, "managed").unwrap());
        assert!(db.get_all_mcp_servers().unwrap().is_empty());
        let after = fs::read_to_string(&config_path).unwrap();
        assert!(after.contains("# keep comment"));
        assert!(!after.contains("[mcp_servers.managed]"));
    }

    #[test]
    #[serial]
    fn import_skips_missing_file_disabled_entries_and_unsupported_sse() {
        let _agent = TestAgentDir::new();
        let config_path = get_stepcode_config_path().unwrap();

        // Missing file -> 0
        let mut cfg = MultiAppConfig::default();
        assert_eq!(import_from_stepcode(&mut cfg).unwrap(), 0);

        fs::write(
            &config_path,
            r#"
[mcp_servers.active_stdio]
command = "uvx"
args = ["mcp-server-fetch"]

[mcp_servers.active_http]
url = "https://mcp.example.com"
http_headers = { Authorization = "Bearer tok" }

[mcp_servers.disabled_srv]
command = "node"
enabled = false

[mcp_servers.legacy_sse]
type = "sse"
url = "https://old.example.com/sse"
"#,
        )
        .unwrap();

        let count = import_from_stepcode(&mut cfg).unwrap();
        assert_eq!(count, 2);
        let servers = cfg.mcp.servers.unwrap();
        assert!(servers.contains_key("active_stdio"));
        assert!(servers.contains_key("active_http"));
        assert!(!servers.contains_key("disabled_srv"));
        assert!(!servers.contains_key("legacy_sse"));
        assert_eq!(servers["active_http"].server["type"], "http");
        assert_eq!(
            servers["active_http"].server["headers"]["Authorization"],
            "Bearer tok"
        );
    }
}
