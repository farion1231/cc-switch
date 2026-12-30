//! Step Code MCP 同步和导入模块（`<configRoot>/config.toml` 的 `[mcp_servers.<name>]`）。
//!
//! 支持 `stdio`、Streamable `http` 与 `sse`（写成 `url` + `transport = "sse"`）；使用 `toml_edit` 无损就地合并，
//! 保留注释、非 MCP 配置与 Step Code 原生字段（含 `enabled = false`）。

use serde_json::{json, Map, Value};
use std::fs;
use std::io::{ErrorKind, Read};
use std::path::Path;
use std::sync::Mutex;

use crate::app_config::{McpApps, McpServer};
use crate::config::atomic_write_private;
use crate::error::AppError;
use crate::stepcode_config::{
    acquire_config_lock, ensure_private_parent, get_stepcode_config_path, get_stepcode_config_root,
    sanitize_toml_error, MAX_FILE_BYTES,
};
use crate::store::AppState;

use super::validation::{spec_transport_type, validate_server_spec};

static WRITE_LOCK: Mutex<()> = Mutex::new(());

/// CC Switch 托管的传输键：更新或切换传输类型时仅清理这些键，保留其余原生键。
const MANAGED_KEYS: &[&str] = &[
    "type",
    "command",
    "args",
    "cwd",
    "env",
    "url",
    "transport",
    "http_headers",
    "headers",
];
const HTTP_AUTH_KEYS: &[&str] = &[
    "headers",
    "http_headers",
    "env_http_headers",
    "http_headers_helper",
    "bearer_token_env_var",
    "oauth_resource",
    "oauth",
];

fn toml_parse_err(msg: &str, span: Option<std::ops::Range<usize>>, src: &str) -> AppError {
    let clean = sanitize_toml_error(msg, span, src);
    AppError::McpValidation(format!("解析 Step Code config.toml 失败: {clean}"))
}

fn read_limited_utf8(path: &Path) -> Result<Option<String>, AppError> {
    let file = match fs::File::open(path) {
        Ok(f) => f,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(AppError::io(path, e)),
    };
    let mut bytes = Vec::new();
    file.take(MAX_FILE_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| AppError::io(path, e))?;
    if bytes.len() as u64 > MAX_FILE_BYTES {
        return Err(AppError::Config("stepcode.errors.fileTooLarge".into()));
    }
    let p = path.display();
    String::from_utf8(bytes).map(Some).map_err(|e| {
        AppError::McpValidation(format!("Step Code config.toml must be UTF-8 ({p}): {e}"))
    })
}

fn normalized_stepcode_transport(spec: &Value) -> Result<&'static str, AppError> {
    let err = |m: &str| AppError::McpValidation(m.into());
    if !spec.is_object() {
        return Err(err("MCP 服务器连接定义必须为 JSON 对象"));
    }
    let has = |k| {
        spec.get(k)
            .and_then(Value::as_str)
            .is_some_and(|s| !s.trim().is_empty())
    };
    match spec_transport_type(spec) {
        "stdio" if has("command") => Ok("stdio"),
        "stdio" => Err(err("stdio 类型的 MCP 服务器缺少 command 字段")),
        "http" | "streamable-http" | "streamable_http" if has("url") => Ok("http"),
        "http" | "streamable-http" | "streamable_http" => {
            Err(err("http 类型的 MCP 服务器缺少 url 字段"))
        }
        "sse" if has("url") => Ok("sse"),
        "sse" => Err(err("sse 类型的 MCP 服务器缺少 url 字段")),
        other => Err(AppError::McpValidation(format!(
            "Step Code does not support MCP transport '{other}'; use 'stdio', 'http' or 'sse'"
        ))),
    }
}

/// 统一清洗 stdio (`args`/`cwd`/`env`) 与 http / sse (`http_headers` > `headers`) 传输字段。
fn normalize_transport_fields(obj: &mut Map<String, Value>, typ: &str, headers_key: &str) {
    let str_map = |val: Option<Value>| match val {
        Some(Value::Object(mut m)) => {
            m.retain(|_, v| v.is_string());
            (!m.is_empty()).then_some(Value::Object(m))
        }
        _ => None,
    };
    if typ == "stdio" {
        if let Some(Value::Array(mut a)) = obj.remove("args") {
            a.retain(Value::is_string);
            if !a.is_empty() {
                obj.insert("args".into(), Value::Array(a));
            }
        }
        if obj
            .get("cwd")
            .and_then(Value::as_str)
            .is_none_or(|s| s.trim().is_empty())
        {
            obj.remove("cwd");
        }
        if let Some(env) = str_map(obj.remove("env")) {
            obj.insert("env".into(), env);
        }
    } else if matches!(typ, "http" | "sse") {
        let h = obj.remove("http_headers").filter(Value::is_object);
        let fb = obj.remove("headers").filter(Value::is_object);
        if let Some(hdrs) = str_map(h.or(fb)) {
            obj.insert(headers_key.into(), hdrs);
        }
    }
}

fn json_value_to_toml_item(value: &Value, field: &str) -> Option<toml_edit::Item> {
    use toml_edit::{Array, Item, Table, Value as Tv};
    let scalar = |v: &Value| -> Option<(u8, Tv)> {
        match v {
            Value::String(s) => Some((0, s.as_str().into())),
            Value::Number(n) => n
                .as_i64()
                .map(|i| (1, i.into()))
                .or_else(|| n.as_f64().map(|f| (2, f.into()))),
            Value::Bool(b) => Some((3, (*b).into())),
            _ => None,
        }
    };
    match value {
        Value::Null => None,
        Value::Array(arr) => {
            let (mut out, mut kind) = (Array::default(), None);
            for elem in arr {
                let Some((k, tv)) = scalar(elem) else {
                    log::warn!("跳过 Step Code MCP 字段 '{field}': 不支持的数组元素类型");
                    return None;
                };
                if *kind.get_or_insert(k) != k {
                    log::warn!("跳过 Step Code MCP 字段 '{field}': 不支持混合类型数组");
                    return None;
                }
                out.push(tv);
            }
            Some(Item::Value(Tv::Array(out)))
        }
        Value::Object(obj) => {
            let mut tbl = Table::new();
            for (k, v) in obj {
                if let Some(item) = json_value_to_toml_item(v, k) {
                    tbl[&k[..]] = item;
                }
            }
            (!tbl.is_empty() || obj.is_empty()).then_some(Item::Table(tbl))
        }
        v => scalar(v).map(|(_, tv)| Item::Value(tv)),
    }
}

fn toml_to_json(val: &toml::Value) -> Option<Value> {
    match val {
        toml::Value::Datetime(_) => None,
        toml::Value::Array(a) => Some(Value::Array(a.iter().filter_map(toml_to_json).collect())),
        toml::Value::Table(t) => Some(Value::Object(
            t.iter()
                .filter_map(|(k, v)| Some((k.clone(), toml_to_json(v)?)))
                .collect(),
        )),
        other => serde_json::to_value(other).ok(),
    }
}

/// 将统一 MCP JSON 规范转换为 Step Code `[mcp_servers.<id>]` TOML 表。
pub(super) fn json_server_to_stepcode_toml_table(
    spec: &Value,
) -> Result<toml_edit::Table, AppError> {
    let typ = normalized_stepcode_transport(spec)?;
    let mut obj = spec.as_object().cloned().unwrap_or_default();
    normalize_transport_fields(&mut obj, typ, "http_headers");
    obj.retain(|k, _| {
        let ks = k.as_str();
        let common_skip = matches!(
            ks,
            "type" | "transport" | "timeout" | "autoApprove" | "enabled" | "headers"
        );
        let stdio_only = matches!(ks, "command" | "args" | "env" | "env_vars" | "cwd");
        let http_only = ks == "url" || HTTP_AUTH_KEYS.contains(&ks);
        !(common_skip || (typ == "stdio" && http_only) || (typ != "stdio" && stdio_only))
    });
    if typ == "sse" {
        obj.insert("transport".into(), json!("sse"));
    }
    let mut t = toml_edit::Table::new();
    for (k, v) in &obj {
        if let Some(item) = json_value_to_toml_item(v, k) {
            t[&k[..]] = item;
        }
    }
    Ok(t)
}

/// 合并到已有 `[mcp_servers.<id>]` 表：清理旧传输键、写入新传输键、保留原生键（含 `enabled = false` 等）。
///
/// `previous` 是编辑前的定义：原生键只有在 CC Switch 里改过或删过才跟着改，
/// 其余保留文件里的值，批量同步（`previous` 为 `None`）只补缺的键。
fn upsert_mcp_server_table(
    doc: &mut toml_edit::DocumentMut,
    id: &str,
    table: toml_edit::Table,
    previous: Option<&toml_edit::Table>,
) -> Result<(), AppError> {
    let promote = |item: &mut toml_edit::Item| {
        if let Some(inline) = item.as_inline_table().cloned() {
            *item = toml_edit::Item::Table(inline.into_table());
        }
    };
    let root = doc.entry("mcp_servers").or_insert(toml_edit::table());
    promote(root);
    let invalid_mcp = || AppError::Config("stepcode.errors.invalidMcp".into());
    let servers = root.as_table_mut().ok_or_else(invalid_mcp)?;
    if let Some(entry) = servers.get_mut(id) {
        promote(entry);
        let existing = entry.as_table_mut().ok_or_else(invalid_mcp)?;
        if let Some(next) = table.get("url").and_then(toml_edit::Item::as_str) {
            let current = existing.get("url").and_then(toml_edit::Item::as_str);
            let same_origin = current.is_some_and(|current| {
                current == next
                    || reqwest::Url::parse(current)
                        .ok()
                        .zip(reqwest::Url::parse(next).ok())
                        .is_some_and(|(a, b)| a.origin() == b.origin())
            });
            // 换了域名：旧域名的认证字段不能带到新域名，只写这次保存的定义里有的。
            if !same_origin {
                for key in HTTP_AUTH_KEYS {
                    existing.remove(key);
                }
            }
        }
        existing.set_implicit(false);
        for key in MANAGED_KEYS {
            existing.remove(key);
        }
        if let Some(previous) = previous {
            for (key, _) in previous {
                if !table.contains_key(key) {
                    existing.remove(key);
                }
            }
        }
        for (key, item) in table {
            let edited = previous.is_some_and(|previous| {
                previous.get(&key).map(ToString::to_string) != Some(item.to_string())
            });
            if edited || !existing.contains_key(&key) {
                existing.insert(&key, item);
            }
        }
        return Ok(());
    }
    servers.insert(id, toml_edit::Item::Table(table));
    Ok(())
}

fn sync_file_locked(
    config_path: &Path,
    id: &str,
    spec: Option<&Value>,
    previous: Option<&Value>,
) -> Result<(), AppError> {
    let toml_table = spec.map(json_server_to_stepcode_toml_table).transpose()?;
    let existing = read_limited_utf8(config_path)?;
    if toml_table.is_none() && existing.is_none() {
        return Ok(());
    }
    let mut doc = match existing {
        Some(c) => c
            .parse::<toml_edit::DocumentMut>()
            .map_err(|e| toml_parse_err(e.message(), e.span(), &c))?,
        None => toml_edit::DocumentMut::new(),
    };

    if let Some(table) = toml_table {
        // 编辑前的定义可能是 Step Code 不支持的传输，那样就没有写过，无需对比。
        let previous = previous.and_then(|spec| json_server_to_stepcode_toml_table(spec).ok());
        upsert_mcp_server_table(&mut doc, id, table, previous.as_ref())?;
    } else if doc
        .get_mut("mcp_servers")
        .and_then(toml_edit::Item::as_table_like_mut)
        .is_none_or(|t| t.remove(id).is_none())
    {
        return Ok(());
    }

    let new_text = doc.to_string();
    if new_text.len() as u64 > MAX_FILE_BYTES {
        return Err(AppError::Config("stepcode.errors.fileTooLarge".into()));
    }
    atomic_write_private(config_path, new_text.as_bytes())
}

/// 从 Step Code `config.toml` 中移除单个 MCP 服务器（文件不存在时直接跳过）。
pub fn remove_server_from_stepcode(id: &str) -> Result<(), AppError> {
    sync_and_commit(id, None, None, || Ok(()))
}

/// 与数据库提交原子绑定：写入 `config.toml` 并在 DB 提交失败或 panic 时回滚文件。
/// 编辑已有服务器时 `previous` 传编辑前的定义，见 [`upsert_mcp_server_table`]。
pub(crate) fn sync_and_commit<T>(
    id: &str,
    spec: Option<&Value>,
    previous: Option<&Value>,
    commit: impl FnOnce() -> Result<T, AppError>,
) -> Result<T, AppError> {
    if let Some(spec) = spec {
        normalized_stepcode_transport(spec)?;
    }
    let _guard = crate::sync_utils::lock_file_operation(&WRITE_LOCK);
    let config_path = get_stepcode_config_path()?;
    if spec.is_none() && !config_path.parent().is_some_and(Path::exists) {
        return commit();
    }
    ensure_private_parent(&config_path)?;
    let _file_lock = acquire_config_lock(&config_path)?;
    crate::mcode_config::write_and_commit(
        &config_path,
        || sync_file_locked(&config_path, id, spec, previous),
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
    let _file_lock = acquire_config_lock(&config_path)?;
    sync_file_locked(&config_path, id, spec, None)
}

/// 规范化传输定义，复用 `pi::transport_spec` 并补充 `streamable_http` / `http_headers` 规范化。
fn normalized_transport_spec(spec: &Value) -> Value {
    let mut s = spec.clone();
    if let Some(obj) = s.as_object_mut() {
        let typ = match spec_transport_type(spec) {
            "streamable-http" | "streamable_http" => "http",
            t => t,
        };
        obj.insert("type".into(), json!(typ));
        normalize_transport_fields(obj, typ, "headers");
    }
    super::pi::transport_spec(&s)
}

fn toml_entry_to_spec(id: &str, tbl: &toml::value::Table) -> Option<Value> {
    if tbl.get("enabled").and_then(toml::Value::as_bool) == Some(false) {
        return None;
    }
    let def = if tbl.contains_key("url") {
        "http"
    } else {
        "stdio"
    };
    // Step Code 用 `transport = "sse"` 标 SSE，没有 `type` 字段；`type` 只是兼容手写的配置。
    let native_sse = tbl.contains_key("url")
        && tbl.get("transport").and_then(toml::Value::as_str) == Some("sse");
    let typ = match tbl.get("type").and_then(toml::Value::as_str).unwrap_or(def) {
        _ if native_sse => "sse",
        "stdio" => "stdio",
        "http" | "streamable-http" | "streamable_http" => "http",
        other => {
            log::warn!("跳过 Step Code 不支持的传输类型 '{other}' 的 MCP 项 '{id}'");
            return None;
        }
    };
    let Value::Object(mut obj) = toml_to_json(&toml::Value::Table(tbl.clone()))? else {
        return None;
    };
    obj.remove("enabled");
    obj.remove("transport");
    obj.insert("type".into(), json!(typ));
    normalize_transport_fields(&mut obj, typ, "headers");
    Some(Value::Object(obj))
}

fn new_mcp_server(id: &str, server: Value, stepcode: bool, claude: bool) -> McpServer {
    McpServer {
        id: id.into(),
        name: id.into(),
        server,
        apps: McpApps {
            stepcode,
            claude,
            ..Default::default()
        },
        description: None,
        homepage: None,
        docs: None,
        notes: None,
        tags: Vec::new(),
    }
}

fn importable_servers() -> Result<Vec<(String, Value)>, AppError> {
    let path = get_stepcode_config_path()?;
    let Some(text) = read_limited_utf8(&path)?.filter(|s| !s.trim().is_empty()) else {
        return Ok(Vec::new());
    };
    let root: toml::Table =
        toml::from_str(&text).map_err(|e| toml_parse_err(e.message(), e.span(), &text))?;
    let Some(servers_tbl) = root.get("mcp_servers").and_then(toml::Value::as_table) else {
        return Ok(Vec::new());
    };

    let mut servers = Vec::new();
    for (id, entry_val) in servers_tbl {
        let Some(spec_v) = entry_val.as_table().and_then(|t| toml_entry_to_spec(id, t)) else {
            continue;
        };
        if let Err(e) = validate_server_spec(&spec_v) {
            log::warn!("跳过无效 Step Code MCP 项 '{id}': {e}");
            continue;
        }
        servers.push((id.clone(), spec_v));
    }
    Ok(servers)
}

pub(crate) fn discover_ids() -> Result<Vec<String>, AppError> {
    let _guard = crate::sync_utils::lock_file_operation(&WRITE_LOCK);
    Ok(importable_servers()?
        .into_iter()
        .map(|(id, _)| id)
        .collect())
}

/// 从 Step Code `<configRoot>/config.toml` 的 `[mcp_servers.*]` 导入 MCP 到数据库。
///
/// 跳过 `enabled = false` 与不支持的传输；若同名服务器与库中已有定义冲突则跳过并报错，保留原生配置。
pub(crate) fn import(
    state: &AppState,
    selection: super::ImportSelection<'_>,
) -> Result<usize, AppError> {
    let _guard = crate::sync_utils::lock_file_operation(&WRITE_LOCK);
    let rows = state.db.get_mcp_server_rows()?;
    let (mut existing, unreadable) = rows.into_readable_and_unreadable_ids();
    let (mut count, mut skipped) = (0usize, Vec::new());

    for (id, spec_v) in importable_servers()? {
        if super::outside_selection(selection, &id) {
            continue;
        }
        if unreadable.contains(&id) {
            skipped.push(format!("'{id}': stored server is unreadable"));
            continue;
        }
        let server = if let Some(mut srv) = existing.shift_remove(&id) {
            if normalized_transport_spec(&srv.server) != normalized_transport_spec(&spec_v) {
                skipped.push(format!("'{id}': conflicts with an existing server"));
                continue;
            }
            srv.apps.stepcode = true;
            srv
        } else {
            count += 1;
            new_mcp_server(&id, spec_v, true, false)
        };
        state
            .db
            .import_mcp_server(&server, &crate::app_config::AppType::StepCode)?;
    }

    if skipped.is_empty() {
        Ok(count)
    } else {
        let skipped = skipped.join("; ");
        Err(AppError::InvalidInput(format!(
            "Imported {count} Step Code MCP servers; skipped {skipped}. Native configurations were preserved."
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app_config::AppType;
    use crate::database::Database;
    use crate::services::McpService;
    use crate::stepcode_config::test_support::TestAgentDir;
    use serial_test::serial;
    use std::path::PathBuf;
    use std::sync::Arc;

    fn setup() -> (TestAgentDir, PathBuf) {
        (TestAgentDir::new(), get_stepcode_config_path().unwrap())
    }
    fn mem_state() -> (Arc<Database>, AppState) {
        let db = Arc::new(Database::memory().unwrap());
        (db.clone(), AppState::new(db))
    }
    fn save_srv(db: &Database, id: &str, spec: Value, sc: bool) {
        db.save_mcp_server(&new_mcp_server(id, spec, sc, !sc))
            .unwrap();
    }
    fn sync_res(id: &str, spec: Value) -> Result<(), AppError> {
        sync_and_commit(id, Some(&spec), None, || Ok(()))
    }
    fn read_text(p: &Path) -> String {
        fs::read_to_string(p).unwrap()
    }
    fn read_tbl(p: &Path, id: &str) -> toml::Table {
        let root: toml::Table = toml::from_str(&read_text(p)).unwrap();
        root["mcp_servers"][id].as_table().unwrap().clone()
    }
    fn import_sc(s: &AppState) -> Result<usize, AppError> {
        McpService::import_from_app(s, &AppType::StepCode)
    }

    #[test]
    #[serial]
    fn stdio_and_http_roundtrip_preserves_unrelated_toml_and_comments() {
        let (_a, path) = setup();
        fs::write(&path, "# Step Code user config\ndefaultProvider = \"deepseek\"\ndefaultModel = \"deepseek-reasoner\"\n\n[tools.approval]\nmode = \"auto\" # keep inline comment\n").unwrap();

        let stdio_exp = json!({"type": "stdio", "command": "npx", "args": ["-y", "fs", "/tmp"], "cwd": "/tmp", "env": {"NODE_ENV": "production"}, "startup_timeout_sec": 30, "enabled_tools": ["read_file"]});
        let mut stdio_in = stdio_exp.clone();
        stdio_in["timeout"] = json!(9999);
        stdio_in["autoApprove"] = json!(["read_file"]);
        let http = json!({"type": "http", "url": "https://mcp.example.com/v1", "headers": {"X-Api-Key": "secret-token"}, "bearer_token_env_var": "MCP_TOKEN", "env_http_headers": {"X-Tenant": "TENANT_ID"}, "tool_timeout_sec": 60, "disabled_tools": ["danger"], "oauth": {"enabled": true, "client_id": "cid-1", "scopes": ["read", "write"]}});

        sync_res("fs", stdio_in).unwrap();
        sync_res("remote", http.clone()).unwrap();

        let w = read_text(&path);
        assert!(w.contains("# Step Code user config") && w.contains("# keep inline comment"));
        assert!(w.contains("defaultProvider = \"deepseek\"") && w.contains("[tools.approval]"));
        assert!(!w.contains("autoApprove") && !w.contains("type = \"stdio\""));
        assert!(!w.contains("type = \"http\""));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }

        let (_, state) = mem_state();
        assert_eq!(import_sc(&state).unwrap(), 2);
        let servers = McpService::get_all_servers(&state).unwrap();
        assert!(servers["fs"].apps.stepcode && servers["remote"].apps.stepcode);
        assert_eq!(servers["fs"].server, stdio_exp);
        assert_eq!(servers["remote"].server, http);

        remove_server_from_stepcode("fs").unwrap();
        let after = read_text(&path);
        assert!(after.contains("# Step Code user config") && after.contains("defaultProvider"));
        assert!(!after.contains("[mcp_servers.fs]") && after.contains("[mcp_servers.remote]"));
    }

    #[test]
    #[serial]
    fn sse_round_trips_through_the_native_transport_key() {
        let dir = tempfile::tempdir().unwrap();
        let _a = TestAgentDir::at(&dir.path().join("agent"));
        let path = get_stepcode_config_path().unwrap();
        let sse =
            json!({"type": "sse", "url": "https://mcp.example.com/sse", "headers": {"X-A": "1"}});
        let http = json!({"type": "http", "url": "https://mcp.example.com/mcp"});

        sync_res("remote", sse.clone()).unwrap();
        let text = fs::read_to_string(&path).unwrap();
        assert!(text.contains("transport = \"sse\"") && !text.contains("type ="));

        // 导入时认得出是 SSE，不会当成 HTTP
        let (_db, state) = mem_state();
        assert_eq!(import_sc(&state).unwrap(), 1);
        let servers = state.db.get_all_mcp_servers().unwrap();
        assert_eq!(servers["remote"].server, sse);

        // 改回 HTTP 时不留下旧的 transport
        sync_res("remote", http).unwrap();
        let text = fs::read_to_string(&path).unwrap();
        assert!(text.contains("https://mcp.example.com/mcp") && !text.contains("transport"));
    }

    #[test]
    #[serial]
    fn rejects_unknown_transport_and_skips_uninitialized_bulk_sync() {
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("uninitialized");
        let _a = TestAgentDir::at(&missing.join("agent"));
        let path = get_stepcode_config_path().unwrap();

        let ws = json!({"type": "websocket", "url": "https://legacy.example.com/ws"});
        let err = sync_res("legacy", ws).unwrap_err();
        assert!(matches!(err, AppError::McpValidation(ref m) if m.contains("websocket")));
        assert!(!missing.exists());

        let (db, state) = mem_state();
        let echo = json!({"type": "stdio", "command": "npx", "args": ["-y", "echo"]});
        save_srv(&db, "echo", echo, true);
        McpService::sync_enabled_for_app(&state, &AppType::StepCode).unwrap();
        assert!(!missing.exists() && !path.exists());

        db.update_mcp_server_app_enabled("echo", &AppType::StepCode, false)
            .unwrap();
        McpService::toggle_app(&state, "echo", AppType::StepCode, true).unwrap();
        let text = read_text(&path);
        assert!(text.contains("[mcp_servers.echo]") && text.contains("command = \"npx\""));
    }

    #[test]
    #[serial]
    fn rolls_back_config_toml_on_database_commit_failure() {
        let (_a, path) = setup();
        let (db, state) = mem_state();
        let node = json!({"type": "stdio", "command": "node"});
        save_srv(&db, "managed", node, true);
        let exec = |sql| db.conn.lock().unwrap().execute_batch(sql).unwrap();
        let toggle = |en| McpService::toggle_app(&state, "managed", AppType::StepCode, en);

        exec("PRAGMA query_only = ON");
        assert!(toggle(true).is_err() && !path.exists());

        let orig = b"# keep comment\ndefaultProvider = \"deepseek\"\n\n[mcp_servers.managed]\ncommand = \"node\"\n";
        fs::write(&path, orig).unwrap();
        let lock = path.with_extension("toml.lock");
        assert!(sync_and_commit("managed", None, None, || {
            assert!(lock.is_dir());
            Err::<(), _>(AppError::Database("commit failed".into()))
        })
        .is_err());
        assert!(!lock.exists() && fs::read(&path).unwrap() == orig);
        let del = || McpService::delete_server(&state, "managed");
        assert!(toggle(false).is_err() && fs::read(&path).unwrap() == orig);
        assert!(del().is_err() && fs::read(&path).unwrap() == orig);

        exec("PRAGMA query_only = OFF");
        assert!(del().unwrap());
        assert!(db.get_all_mcp_servers().unwrap().is_empty());
        let after = read_text(&path);
        assert!(after.contains("# keep comment") && !after.contains("[mcp_servers.managed]"));
    }

    #[test]
    #[serial]
    fn merge_preserves_native_fields_and_enabled_false_across_sync_and_transport_switch() {
        let (_a, path) = setup();
        fs::write(&path, "# keep header\n[mcp_servers.docs]\ncommand = \"old-cmd\"\nargs = [\"--old\"]\ncwd = \"/old\"\nenabled = false\ndisabled_tools = [\"shell\"]\nenabled_tools = [\"read_file\"]\nstartup_timeout_sec = 45\ntool_timeout_sec = 120\nbearer_token_env_var = \"NATIVE_TOKEN\"\ncustom_native_flag = \"preserve-me\"\n[mcp_servers.docs.env]\nOLD_ENV = \"1\"\n[mcp_servers.docs.oauth]\nenabled = true\nclient_id = \"cid-native\"\n[mcp_servers.docs.env_http_headers]\nX-Tenant = \"TENANT_ENV\"\n").unwrap();

        let check_native = |d: &toml::Table| {
            assert_eq!(d["enabled"].as_bool(), Some(false));
            assert_eq!(d["disabled_tools"][0].as_str(), Some("shell"));
            assert_eq!(d["enabled_tools"][0].as_str(), Some("read_file"));
            assert_eq!(d["startup_timeout_sec"].as_integer(), Some(45));
            assert_eq!(d["tool_timeout_sec"].as_integer(), Some(120));
            assert_eq!(d["bearer_token_env_var"].as_str(), Some("NATIVE_TOKEN"));
            assert_eq!(d["custom_native_flag"].as_str(), Some("preserve-me"));
            assert_eq!(d["oauth"]["client_id"].as_str(), Some("cid-native"));
            let hdrs = &d["env_http_headers"];
            assert_eq!(hdrs["X-Tenant"].as_str(), Some("TENANT_ENV"));
        };

        let stdio = json!({"type": "stdio", "command": "npx", "args": ["-y", "docs-server"]});
        sync_if_initialized("docs", Some(&stdio)).unwrap();
        let d = read_tbl(&path, "docs");
        assert_eq!(d["command"].as_str(), Some("npx"));
        assert!(!d.contains_key("cwd") && !d.contains_key("env"));
        check_native(&d);

        let (db, state) = mem_state();
        save_srv(&db, "docs", stdio, true);
        McpService::sync_enabled_for_app(&state, &AppType::StepCode).unwrap();
        check_native(&read_tbl(&path, "docs"));

        let http = json!({"type": "http", "url": "https://docs.example.com/mcp", "headers": {"X-Api-Key": "k1"}});
        let native = read_text(&path).replace(
            "command = \"npx\"",
            "url = \"https://docs.example.com/old\"",
        );
        fs::write(&path, &native).unwrap();
        sync_res("docs", http).unwrap();
        let d = read_tbl(&path, "docs");
        assert_eq!(d["url"].as_str(), Some("https://docs.example.com/mcp"));
        assert_eq!(d["http_headers"]["X-Api-Key"].as_str(), Some("k1"));
        let gone = ["command", "args", "cwd", "env"];
        assert!(gone.iter().all(|k| !d.contains_key(*k)));
        check_native(&d);

        let back = json!({"type": "stdio", "command": "uvx", "args": ["docs-mcp"]});
        sync_res("docs", back).unwrap();
        let d = read_tbl(&path, "docs");
        assert_eq!(d["command"].as_str(), Some("uvx"));
        assert!(!d.contains_key("url") && !d.contains_key("http_headers"));
        check_native(&d);
    }

    #[test]
    #[serial]
    fn discovery_and_selective_import_only_include_enabled_supported_servers() {
        let (_agent, path) = setup();
        let (_, state) = mem_state();
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let native = r#"
[mcp_servers.first]
command = "node"
[mcp_servers.second]
url = "https://example.com/mcp"
[mcp_servers.disabled]
command = "node"
enabled = false
[mcp_servers.legacy]
type = "sse"
url = "https://example.com/sse"
"#;
        fs::write(&path, native).unwrap();
        let mut ids = discover_ids().unwrap();
        ids.sort();
        assert_eq!(ids, ["first", "second"]);
        assert!(McpService::get_all_servers(&state).unwrap().is_empty());
        let selection = std::collections::HashSet::from(["second".to_string()]);
        assert_eq!(import(&state, Some(&selection)).unwrap(), 1);
        let servers = McpService::get_all_servers(&state).unwrap();
        assert_eq!(servers.len(), 1);
        assert!(servers["second"].apps.stepcode);
        assert_eq!(read_text(&path), native);
    }

    #[test]
    #[serial]
    fn http_headers_precedence_and_import_filtering_and_conflict() {
        let (_a, path) = setup();
        let (_, empty) = mem_state();
        assert_eq!(import_sc(&empty).unwrap(), 0);

        let hdr = json!({"type": "http", "url": "https://mcp.example.com/v1", "headers": {"X-Api-Key": "from-headers"}, "http_headers": {"X-Api-Key": "from-http-headers", "X-Extra": "ok"}});
        sync_res("remote", hdr).unwrap();
        let rm = read_tbl(&path, "remote");
        let h = &rm["http_headers"];
        assert!(!rm.contains_key("headers"));
        assert_eq!(h["X-Api-Key"].as_str(), Some("from-http-headers"));
        assert_eq!(h["X-Extra"].as_str(), Some("ok"));

        let (db, state) = mem_state();
        let c1 = json!({"type": "stdio", "command": "npx", "args": ["-y", "claude-shared"]});
        let c2 = json!({"command": "npx", "args": ["-y", "same-server"]});
        save_srv(&db, "shared", c1, false);
        save_srv(&db, "matching", c2, false);
        fs::write(&path, "[mcp_servers.shared]\ncommand = \"uvx\"\nargs = [\"stepcode-native\"]\ncustom_native = \"untouched\"\n[mcp_servers.matching]\ncommand = \"npx\"\nargs = [\"-y\", \"same-server\"]\n[mcp_servers.active_http]\nurl = \"https://mcp.example.com\"\nheaders = { Authorization = \"Bearer old\" }\nhttp_headers = { Authorization = \"Bearer tok\" }\n[mcp_servers.disabled_srv]\ncommand = \"node\"\nenabled = false\n[mcp_servers.legacy_sse]\ntype = \"sse\"\nurl = \"https://old.example.com/sse\"\n").unwrap();

        let err = import_sc(&state).unwrap_err();
        assert!(
            matches!(err, AppError::InvalidInput(ref m) if m.contains("'shared'") && m.contains("conflicts"))
        );

        let servers = McpService::get_all_servers(&state).unwrap();
        assert!(!servers["shared"].apps.stepcode && servers["shared"].server["command"] == "npx");
        assert!(servers["matching"].apps.stepcode && servers["active_http"].apps.stepcode);
        assert!(!servers.contains_key("disabled_srv") && !servers.contains_key("legacy_sse"));
        let ah = &servers["active_http"].server["headers"];
        assert_eq!(ah["Authorization"], "Bearer tok");

        McpService::sync_enabled_for_app(&state, &AppType::StepCode).unwrap();
        let native = read_tbl(&path, "shared");
        assert_eq!(native["command"].as_str(), Some("uvx"));
        assert_eq!(native["args"][0].as_str(), Some("stepcode-native"));
        assert_eq!(native["custom_native"].as_str(), Some("untouched"));
    }

    #[test]
    #[serial]
    fn config_lock_and_malformed_toml_secret_redaction() {
        let (_a, path) = setup();
        let lock = path.with_extension("toml.lock");
        let orig = "defaultProvider = \"deepseek\"\n";
        fs::write(&path, orig).unwrap();
        fs::create_dir(&lock).unwrap();

        let spec = json!({"type": "stdio", "command": "npx", "args": ["-y", "echo"]});
        let err = sync_res("echo", spec.clone()).unwrap_err();
        assert!(matches!(err, AppError::Conflict(_)));
        assert!(read_text(&path) == orig && lock.exists());

        #[cfg(unix)]
        {
            let stale_time = std::time::SystemTime::now() - std::time::Duration::from_secs(11);
            let f = fs::File::open(&lock).unwrap();
            f.set_modified(stale_time).unwrap();
            sync_res("recovered", spec).unwrap();
            assert!(!lock.exists() && read_text(&path).contains("[mcp_servers.recovered]"));
        }
        #[cfg(not(unix))]
        fs::remove_dir(&lock).unwrap();

        let node = json!({"type": "stdio", "command": "node"});
        for invalid in ["mcp_servers = []\n", "[mcp_servers]\nother = false\n"] {
            fs::write(&path, invalid).unwrap();
            assert!(sync_res("other", node.clone()).is_err());
            assert_eq!(read_text(&path), invalid);
        }

        let secret = "sk-top-secret-mcp-leak-test";
        fs::write(&path, format!("[mcp_servers.secret]\nurl = \"https://mcp.example.com\"\n[mcp_servers.secret.http_headers]\nAuthorization = \"Bearer {secret}\n")).unwrap();
        let w = sync_res("other", node).unwrap_err().to_string();
        assert!(!w.contains(secret) && w.contains("line "), "{w}");
        let (_, state) = mem_state();
        let i = import_sc(&state).unwrap_err().to_string();
        assert!(!i.contains(secret) && i.contains("line "), "{i}");
    }

    fn upsert_docs(state: &AppState, spec: Value) {
        McpService::upsert_server(state, new_mcp_server("docs", spec, true, false)).unwrap();
    }

    #[test]
    #[serial]
    fn changing_origin_saves_and_drops_credentials_of_the_old_origin() {
        let (_a, path) = setup();
        let (db, state) = mem_state();
        upsert_docs(
            &state,
            json!({"type": "http", "url": "http://localhost:3000/mcp", "headers": {"Authorization": "Bearer a"}}),
        );
        let native = read_text(&path).replace(
            "[mcp_servers.docs]\n",
            "[mcp_servers.docs]\nbearer_token_env_var = \"OLD_TOKEN\"\nenabled_tools = [\"read\"]\n",
        );
        fs::write(&path, native).unwrap();

        upsert_docs(
            &state,
            json!({"type": "http", "url": "https://mcp.example.com/mcp", "headers": {"Authorization": "Bearer b"}}),
        );
        let d = read_tbl(&path, "docs");
        assert_eq!(d["url"].as_str(), Some("https://mcp.example.com/mcp"));
        assert_eq!(
            d["http_headers"]["Authorization"].as_str(),
            Some("Bearer b")
        );
        assert!(!d.contains_key("bearer_token_env_var"));
        assert_eq!(d["enabled_tools"][0].as_str(), Some("read"));
        let saved = &db.get_all_mcp_servers().unwrap()["docs"].server;
        assert_eq!(saved["url"], "https://mcp.example.com/mcp");
    }

    #[test]
    #[serial]
    fn edited_native_fields_reach_the_file_and_untouched_ones_keep_native_values() {
        let (_a, path) = setup();
        let (_, state) = mem_state();
        let spec = |extra: Value| {
            let mut spec = json!({"type": "http", "url": "https://mcp.example.com/mcp", "enabled_tools": ["read"]});
            spec.as_object_mut()
                .unwrap()
                .extend(extra.as_object().unwrap().clone());
            spec
        };
        upsert_docs(
            &state,
            spec(json!({"bearer_token_env_var": "OLD_TOKEN", "disabled_tools": ["a"]})),
        );
        // 用户在 Step Code 里手改 enabled_tools、手加 tool_timeout_sec
        let native =
            read_text(&path).replace("[\"read\"]", "[\"read\", \"list\"]\ntool_timeout_sec = 30");
        fs::write(&path, native).unwrap();

        // 改 bearer_token_env_var、删 disabled_tools、新增 tool_timeout_sec，不动 enabled_tools
        upsert_docs(
            &state,
            spec(json!({"bearer_token_env_var": "NEW_TOKEN", "tool_timeout_sec": 90})),
        );
        let check = || {
            let d = read_tbl(&path, "docs");
            assert_eq!(d["bearer_token_env_var"].as_str(), Some("NEW_TOKEN"));
            assert!(!d.contains_key("disabled_tools"));
            assert_eq!(d["enabled_tools"].as_array().unwrap().len(), 2);
            assert_eq!(d["tool_timeout_sec"].as_integer(), Some(90));
        };
        check();
        McpService::sync_enabled_for_app(&state, &AppType::StepCode).unwrap();
        check();
    }
}
