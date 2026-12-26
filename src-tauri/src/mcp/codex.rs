//! Codex MCP 同步和导入模块
//!
//! 包含 Codex 的 MCP 配置管理：
//! - 从 ~/.codex/config.toml 导入
//! - 同步到 ~/.codex/config.toml
//! - JSON 到 TOML 的转换逻辑

use serde_json::{json, Value};
use std::collections::HashMap;

use crate::app_config::{McpApps, McpServer, MultiAppConfig};
use crate::error::AppError;

use super::validation::{spec_transport_type, validate_server_spec};

fn should_sync_codex_mcp() -> bool {
    // Codex 未安装/未初始化时：~/.codex 目录不存在。
    // 按用户偏好：目录缺失时跳过写入/删除，不创建任何文件或目录。
    crate::codex_config::get_codex_config_dir().exists()
}

/// 推断 Codex `[mcp_servers.*]` 条目的传输类型。
///
/// Codex 没有 `type` 字段：传输方式由 `command`（stdio）或 `url`
/// （streamable HTTP）推断。手写配置以及新版本工具写出的配置都可能只有
/// `command`/`url`，因此显式 `type` 缺失时按 `url` 存在与否兜底，
/// 避免 HTTP server 被误判成 stdio 而丢失 `url`。
fn codex_entry_transport_type(entry_tbl: &toml::value::Table) -> &str {
    if let Some(explicit) = entry_tbl.get("type").and_then(|v| v.as_str()) {
        return explicit;
    }
    if entry_tbl.contains_key("url") {
        "http"
    } else {
        "stdio"
    }
}

/// 从 ~/.codex/config.toml 导入 MCP 到统一结构（v3.7.0+）
///
/// 格式支持：
/// - 正确格式：[mcp_servers.*]（Codex 官方标准）
/// - 错误格式：[mcp.servers.*]（容错读取，用于迁移错误写入的配置）
///
/// 已存在的服务器将启用 Codex 应用，不覆盖其他字段和应用状态
pub fn import_from_codex(config: &mut MultiAppConfig) -> Result<usize, AppError> {
    let text = crate::codex_config::read_and_validate_codex_config_text()?;
    if text.trim().is_empty() {
        return Ok(0);
    }

    let root: toml::Table = toml::from_str(&text)
        .map_err(|e| AppError::McpValidation(format!("解析 ~/.codex/config.toml 失败: {e}")))?;

    // 确保新结构存在
    let servers = config.mcp.servers.get_or_insert_with(HashMap::new);

    let mut changed_total = 0usize;

    // helper：处理一组 servers 表
    let mut import_servers_tbl = |servers_tbl: &toml::value::Table| {
        let mut changed = 0usize;
        for (id, entry_val) in servers_tbl.iter() {
            if crate::codex_config::is_codex_unmanaged_mcp_server(id) {
                log::debug!("跳过 Codex 自管 MCP 项 '{id}'");
                continue;
            }
            let Some(entry_tbl) = entry_val.as_table() else {
                continue;
            };

            // 传输类型：显式 `type` 优先；缺失时由 command/url 推断（见 helper）
            let typ = codex_entry_transport_type(entry_tbl);

            // 构建 JSON 规范
            let mut spec = serde_json::Map::new();
            spec.insert("type".into(), json!(typ));

            // 核心字段（需要手动处理的字段）
            let core_fields = match typ {
                "stdio" => vec!["type", "command", "args", "env", "cwd"],
                // DB 中的统一规范使用 headers，Codex TOML 使用 http_headers。
                // 两者都必须视为核心字段，避免鉴权值落入通用日志路径。
                "http" | "sse" => vec!["type", "url", "headers", "http_headers"],
                _ => vec!["type"],
            };

            // 1. 处理核心字段（强类型）
            match typ {
                "stdio" => {
                    if let Some(cmd) = entry_tbl.get("command").and_then(|v| v.as_str()) {
                        spec.insert("command".into(), json!(cmd));
                    }
                    if let Some(args) = entry_tbl.get("args").and_then(|v| v.as_array()) {
                        let arr = args
                            .iter()
                            .filter_map(|x| x.as_str())
                            .map(|s| json!(s))
                            .collect::<Vec<_>>();
                        if !arr.is_empty() {
                            spec.insert("args".into(), serde_json::Value::Array(arr));
                        }
                    }
                    if let Some(cwd) = entry_tbl.get("cwd").and_then(|v| v.as_str()) {
                        if !cwd.trim().is_empty() {
                            spec.insert("cwd".into(), json!(cwd));
                        }
                    }
                    if let Some(env_tbl) = entry_tbl.get("env").and_then(|v| v.as_table()) {
                        let mut env_json = serde_json::Map::new();
                        for (k, v) in env_tbl.iter() {
                            if let Some(sv) = v.as_str() {
                                env_json.insert(k.clone(), json!(sv));
                            }
                        }
                        if !env_json.is_empty() {
                            spec.insert("env".into(), serde_json::Value::Object(env_json));
                        }
                    }
                }
                "http" | "sse" => {
                    if let Some(url) = entry_tbl.get("url").and_then(|v| v.as_str()) {
                        spec.insert("url".into(), json!(url));
                    }
                    // Read from http_headers (correct Codex format) or headers (legacy) with priority to http_headers
                    let headers_tbl = entry_tbl
                        .get("http_headers")
                        .and_then(|v| v.as_table())
                        .or_else(|| entry_tbl.get("headers").and_then(|v| v.as_table()));

                    if let Some(headers_tbl) = headers_tbl {
                        let mut headers_json = serde_json::Map::new();
                        for (k, v) in headers_tbl.iter() {
                            if let Some(sv) = v.as_str() {
                                headers_json.insert(k.clone(), json!(sv));
                            }
                        }
                        if !headers_json.is_empty() {
                            spec.insert("headers".into(), serde_json::Value::Object(headers_json));
                        }
                    }
                }
                _ => {
                    log::warn!("跳过未知类型 '{typ}' 的 Codex MCP 项 '{id}'");
                    return changed;
                }
            }

            // 2. 处理扩展字段和其他未知字段（通用 TOML → JSON 转换）
            for (key, toml_val) in entry_tbl.iter() {
                // 跳过已处理的核心字段
                if core_fields.contains(&key.as_str()) {
                    continue;
                }

                // 通用 TOML 值到 JSON 值转换
                let json_val = match toml_val {
                    toml::Value::String(s) => Some(json!(s)),
                    toml::Value::Integer(i) => Some(json!(i)),
                    toml::Value::Float(f) => Some(json!(f)),
                    toml::Value::Boolean(b) => Some(json!(b)),
                    toml::Value::Array(arr) => {
                        // 只支持简单类型数组
                        let json_arr: Vec<serde_json::Value> = arr
                            .iter()
                            .filter_map(|item| match item {
                                toml::Value::String(s) => Some(json!(s)),
                                toml::Value::Integer(i) => Some(json!(i)),
                                toml::Value::Float(f) => Some(json!(f)),
                                toml::Value::Boolean(b) => Some(json!(b)),
                                _ => None,
                            })
                            .collect();
                        if !json_arr.is_empty() {
                            Some(serde_json::Value::Array(json_arr))
                        } else {
                            log::debug!("跳过复杂数组字段 '{key}' (TOML → JSON)");
                            None
                        }
                    }
                    toml::Value::Table(tbl) => {
                        // 浅层表转为 JSON 对象（仅支持字符串值）
                        let mut json_obj = serde_json::Map::new();
                        for (k, v) in tbl.iter() {
                            if let Some(s) = v.as_str() {
                                json_obj.insert(k.clone(), json!(s));
                            }
                        }
                        if !json_obj.is_empty() {
                            Some(serde_json::Value::Object(json_obj))
                        } else {
                            log::debug!("跳过复杂对象字段 '{key}' (TOML → JSON)");
                            None
                        }
                    }
                    toml::Value::Datetime(_) => {
                        log::debug!("跳过日期时间字段 '{key}' (TOML → JSON)");
                        None
                    }
                };

                if let Some(val) = json_val {
                    spec.insert(key.clone(), val);
                    log::debug!("导入扩展字段 '{key}'（值已省略）");
                }
            }

            let spec_v = serde_json::Value::Object(spec);

            // 校验：单项失败继续处理
            if let Err(e) = validate_server_spec(&spec_v) {
                log::warn!("跳过无效 Codex MCP 项 '{id}': {e}");
                continue;
            }

            if let Some(existing) = servers.get_mut(id) {
                // 已存在：仅启用 Codex 应用
                if !existing.apps.codex {
                    existing.apps.codex = true;
                    changed += 1;
                    log::info!("MCP 服务器 '{id}' 已启用 Codex 应用");
                }
            } else {
                // 新建服务器：默认仅启用 Codex
                servers.insert(
                    id.clone(),
                    McpServer {
                        id: id.clone(),
                        name: id.clone(),
                        server: spec_v,
                        apps: McpApps {
                            agy: false,
                            claude: false,
                            codex: true,
                            gemini: false,
                            grokbuild: false,
                            opencode: false,
                            hermes: false,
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
                        },
                        description: None,
                        homepage: None,
                        docs: None,
                        tags: Vec::new(),
                    },
                );
                changed += 1;
                log::info!("导入新 MCP 服务器 '{id}'");
            }
        }
        changed
    };

    // 1) 处理 mcp.servers
    if let Some(mcp_val) = root.get("mcp") {
        if let Some(mcp_tbl) = mcp_val.as_table() {
            if let Some(servers_val) = mcp_tbl.get("servers") {
                if let Some(servers_tbl) = servers_val.as_table() {
                    changed_total += import_servers_tbl(servers_tbl);
                }
            }
        }
    }

    // 2) 处理 mcp_servers
    if let Some(servers_val) = root.get("mcp_servers") {
        if let Some(servers_tbl) = servers_val.as_table() {
            changed_total += import_servers_tbl(servers_tbl);
        }
    }

    Ok(changed_total)
}

/// 将单个 MCP 服务器同步到 Codex live 配置
/// 始终使用 Codex 官方格式 [mcp_servers]，并清理可能存在的错误格式 [mcp.servers]
/// 把单个 MCP server 表写入 `[mcp_servers]`，并保证该键是「表」。
///
/// `~/.codex/config.toml` 是用户可手改的：若 `mcp_servers` 存在但不是表
/// （如 `mcp_servers = "x"` / `[]`），仅判 `contains_key` 会跳过重建，随后的
/// `doc["mcp_servers"][id] = …` 会触发 toml_edit 的 `IndexMut` panic
/// （panic 发生在 Tauri command 内、跨 FFI 展开）。这里统一归一化后再插入。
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
        // 键存在但不是表时，归一化会丢掉用户手写的那个值——必须留痕，
        // 否则用户只会看到自己的改动凭空消失。
        if doc.get("mcp_servers").is_some_and(|item| !item.is_none()) {
            log::warn!("config.toml 的 mcp_servers 不是表，已重置为空表");
        }
        doc["mcp_servers"] = toml_edit::table();
    }
    let servers = doc
        .get_mut("mcp_servers")
        .and_then(toml_edit::Item::as_table_like_mut)
        .ok_or_else(|| AppError::McpValidation("config.toml 的 mcp_servers 不是表".to_string()))?;
    servers.insert(id, toml_edit::Item::Table(table));
    Ok(())
}

/// 从 `[mcp_servers]`（以及历史错误格式 `[mcp.servers]`）中删除单个 MCP server。
///
/// 与 `upsert_mcp_server_table` 对称地使用 `as_table_like_mut`：用户若把配置写成
/// inline table（`mcp_servers = { foo = {...} }`，TOML 合法），`as_table_mut` 会返回
/// None 导致删除**静默失效**——界面提示已移除，条目却还在文件里，Codex 下次启动照样
/// 加载。这比 panic 更隐蔽，因为用户往往正是发现某个 MCP 有问题才来关它的。
///
/// 与写入分离成纯 doc 级函数，使守卫可脱离真实 `~/.codex/config.toml` 单测。
fn remove_mcp_server_from_doc(doc: &mut toml_edit::DocumentMut, id: &str) {
    if let Some(item) = doc.get_mut("mcp_servers") {
        // `Item::None` 是 toml_edit 的占位形态，不是用户写下的值——对它告警是噪音。
        // 必须在取可变借用之前算出来。
        let user_authored = !item.is_none();
        match item.as_table_like_mut() {
            Some(mcp_servers) => {
                mcp_servers.remove(id);
            }
            None if user_authored => {
                log::warn!("config.toml 的 mcp_servers 不是表，无法删除服务器 '{id}'");
            }
            None => {}
        }
    }

    // 同时清理可能存在于错误位置的数据：[mcp.servers]（如果存在）
    if let Some(mcp_table) = doc.get_mut("mcp").and_then(|t| t.as_table_like_mut()) {
        if let Some(servers) = mcp_table
            .get_mut("servers")
            .and_then(|s| s.as_table_like_mut())
        {
            if servers.remove(id).is_some() {
                log::warn!("从错误的 MCP 格式 [mcp.servers] 中清理了服务器 '{id}'");
            }
        }
    }
}

pub fn sync_single_server_to_codex(id: &str, server_spec: &Value) -> Result<(), AppError> {
    if crate::codex_config::is_codex_unmanaged_mcp_server(id) || !should_sync_codex_mcp() {
        return Ok(());
    }

    // 读取现有的 config.toml
    let config_path = crate::codex_config::get_codex_config_path();
    let live_text = if config_path.exists() {
        std::fs::read_to_string(&config_path).map_err(|e| AppError::io(&config_path, e))?
    } else {
        String::new()
    };

    let mut doc = if live_text.trim().is_empty() {
        toml_edit::DocumentMut::new()
    } else {
        // 解析失败必须报错而不是用空文档顶替：写回空文档会把用户
        // config.toml 里的其它段落（model/model_providers/注释等）整体清空
        live_text
            .parse::<toml_edit::DocumentMut>()
            .map_err(|e| AppError::McpValidation(format!("解析 config.toml 失败: {e}")))?
    };

    // 清理可能存在的错误格式 [mcp.servers]
    if let Some(mcp_item) = doc.get_mut("mcp") {
        if let Some(tbl) = mcp_item.as_table_like_mut() {
            if tbl.contains_key("servers") {
                log::warn!("检测到错误的 MCP 格式 [mcp.servers]，正在清理并迁移到 [mcp_servers]");
                tbl.remove("servers");
            }
        }
    }

    // 将 JSON 服务器规范转换为 TOML 表
    let toml_table = json_server_to_codex_toml_table(server_spec)?;
    upsert_mcp_server_table(&mut doc, id, toml_table)?;

    // 写回文件。普通 MCP 同步会清理旧格式 [mcp.servers]，因此这里再次按
    // live 状态恢复 Codex 自管条目，避免兼容格式中的自管条目被连带删除。
    let new_text =
        crate::codex_config::preserve_codex_unmanaged_mcp_servers(&live_text, &doc.to_string())?;
    crate::config::write_text_file(&config_path, &new_text)?;

    Ok(())
}

/// 从 Codex live 配置中移除单个 MCP 服务器
/// 从正确的 [mcp_servers] 表中删除，同时清理可能存在于错误位置 [mcp.servers] 的数据
pub fn remove_server_from_codex(id: &str) -> Result<(), AppError> {
    if crate::codex_config::is_codex_unmanaged_mcp_server(id) || !should_sync_codex_mcp() {
        return Ok(());
    }
    let config_path = crate::codex_config::get_codex_config_path();

    if !config_path.exists() {
        return Ok(()); // 文件不存在，无需删除
    }

    let content =
        std::fs::read_to_string(&config_path).map_err(|e| AppError::io(&config_path, e))?;

    // 尝试解析现有配置，如果失败则直接返回（无法删除不存在的内容）
    let mut doc = match content.parse::<toml_edit::DocumentMut>() {
        Ok(doc) => doc,
        Err(e) => {
            log::warn!("解析 Codex config.toml 失败: {e}，跳过删除操作");
            return Ok(());
        }
    };

    remove_mcp_server_from_doc(&mut doc, id);

    // 与同步路径一致：清理旧格式时也不能误删 Codex 自管条目。
    let new_text =
        crate::codex_config::preserve_codex_unmanaged_mcp_servers(&content, &doc.to_string())?;
    crate::config::write_text_file(&config_path, &new_text)?;

    Ok(())
}

// ============================================================================
// TOML 转换辅助函数
// ============================================================================

/// 通用 JSON 值到 TOML 值转换器（支持简单类型和浅层嵌套）
///
/// 支持的类型转换：
/// - String → TOML String
/// - Number (i64) → TOML Integer
/// - Number (f64) → TOML Float
/// - Boolean → TOML Boolean
/// - Array[简单类型] → TOML Array
/// - Object → TOML Inline Table (仅字符串值)
///
/// 不支持的类型（返回 None）：
/// - null
/// - 深度嵌套对象
/// - 混合类型数组
fn json_value_to_toml_item(value: &Value, field_name: &str) -> Option<toml_edit::Item> {
    use toml_edit::{Array, InlineTable, Item};

    match value {
        Value::String(s) => Some(toml_edit::value(s.as_str())),

        Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                Some(toml_edit::value(i))
            } else if let Some(f) = n.as_f64() {
                Some(toml_edit::value(f))
            } else {
                log::warn!("跳过字段 '{field_name}': 无法转换的数字类型 {n}");
                None
            }
        }

        Value::Bool(b) => Some(toml_edit::value(*b)),

        Value::Array(arr) => {
            // 只支持简单类型的数组（字符串、数字、布尔）
            let mut toml_arr = Array::default();
            let mut all_same_type = true;

            for item in arr {
                match item {
                    Value::String(s) => toml_arr.push(s.as_str()),
                    Value::Number(n) if n.is_i64() => {
                        if let Some(i) = n.as_i64() {
                            toml_arr.push(i);
                        } else {
                            all_same_type = false;
                            break;
                        }
                    }
                    Value::Number(n) if n.is_f64() => {
                        if let Some(f) = n.as_f64() {
                            toml_arr.push(f);
                        } else {
                            all_same_type = false;
                            break;
                        }
                    }
                    Value::Bool(b) => toml_arr.push(*b),
                    _ => {
                        all_same_type = false;
                        break;
                    }
                }
            }

            if all_same_type && !toml_arr.is_empty() {
                Some(Item::Value(toml_edit::Value::Array(toml_arr)))
            } else {
                log::warn!("跳过字段 '{field_name}': 不支持的数组类型（混合类型或嵌套结构）");
                None
            }
        }

        Value::Object(obj) => {
            // 只支持浅层对象（所有值都是字符串）→ TOML Inline Table
            let mut inline_table = InlineTable::new();
            let mut all_strings = true;

            for (k, v) in obj {
                if let Some(s) = v.as_str() {
                    // InlineTable 需要 Value 类型，toml_edit::value() 返回 Item，需要提取内部的 Value
                    inline_table.insert(k, s.into());
                } else {
                    all_strings = false;
                    break;
                }
            }

            if all_strings && !inline_table.is_empty() {
                Some(Item::Value(toml_edit::Value::InlineTable(inline_table)))
            } else {
                log::warn!("跳过字段 '{field_name}': 对象值包含非字符串类型，建议使用子表语法");
                None
            }
        }

        Value::Null => {
            log::debug!("跳过字段 '{field_name}': TOML 不支持 null 值");
            None
        }
    }
}

/// 共享规范里其他客户端的字段，Codex 的 `[mcp_servers.*]` 不认识：
/// `timeout`（Gemini CLI / Cline 等，单位各家不同）、`autoApprove`（Cline 等）。
/// 写进去 Codex 会报 ignored-settings 警告，`--strict-config` 直接拒绝加载。
/// 只在 Codex 输出里去掉，库里的共享规范不动，其他客户端照常使用。
/// `timeout` 不换算成 `tool_timeout_sec`：各客户端单位不一，猜错会把超时放大或缩小
/// 一千倍；需要时直接在规范里写 Codex 原生的 `tool_timeout_sec`，会原样写出。
const NON_CODEX_SERVER_FIELDS: &[&str] = &["timeout", "autoApprove"];

/// Codex 专用的 JSON → TOML 转换：过滤或转换其他客户端的字段。
/// Grok Build 复用通用转换，不受影响。
fn json_server_to_codex_toml_table(spec: &Value) -> Result<toml_edit::Table, AppError> {
    let mut table = json_server_to_toml_table(spec)?;
    for key in NON_CODEX_SERVER_FIELDS {
        table.remove(key);
    }
    // toolCallTimeoutMs 的单位明确，保留不足一秒的部分，原生配置优先。
    table.remove("toolCallTimeoutMs");
    if !table.contains_key("tool_timeout_sec") {
        if let Some(ms) = spec
            .get("toolCallTimeoutMs")
            .and_then(Value::as_f64)
            .filter(|ms| *ms > 0.0)
        {
            table["tool_timeout_sec"] = toml_edit::value(ms / 1000.0);
        }
    }
    Ok(table)
}

/// Helper: 将 JSON MCP 服务器规范转换为 toml_edit::Table
///
/// 策略：
/// 1. 核心字段（command, args, url, headers, env, cwd）使用强类型处理
/// 2. 扩展字段（timeout、retry 等）通过白名单列表自动转换
/// 3. 其他未知字段使用通用转换器尝试转换
///
/// 注意：**不向 Codex 写出 `type`**。`[mcp_servers.*]` 没有 `type` 字段，
/// Codex 由 `command`（stdio）或 `url`（streamable HTTP）推断传输方式；
/// 写出 `type = "stdio"` 会被 Codex 0.158+ 的配置校验当作未知字段告警
/// （`unknown configuration field mcp_servers.<id>.type`）。DB 中仍保留 `type`
/// 以便在各客户端之间共享同一份 server 规范。
pub(super) fn json_server_to_toml_table(spec: &Value) -> Result<toml_edit::Table, AppError> {
    use toml_edit::{Array, Item, Table};

    let mut t = Table::new();
    let typ = spec_transport_type(spec);

    // 不走通用转换的字段：本传输方式里已在下方强类型处理的（`type` 仅为兼容 DB
    // 规范而跳过），加上另一种传输方式专属的。Codex 先按 `command` / `url` 定下
    // 传输方式，再逐个检查对面的专属字段，命中任何一个就拒绝加载整份配置
    // （`<field> is not supported for stdio|streamable_http`），所以只能写所选
    // 传输的字段。两份名单按 Codex 0.160 实测；`scopes` 两边都接受，不在其中。
    let skipped_fields: &[&str] = match typ {
        "stdio" => &[
            "type",
            "command",
            "args",
            "env",
            "cwd",
            // 只属于 url 条目
            "url",
            "headers",
            "http_headers",
            "env_http_headers",
            "http_headers_helper",
            "bearer_token_env_var",
            "oauth_resource",
        ],
        "http" | "sse" => &[
            "type",
            "url",
            "headers",
            "http_headers",
            // 只属于 stdio 条目
            "command",
            "args",
            "env",
            "env_vars",
            "cwd",
        ],
        _ => &["type"],
    };

    // 定义扩展字段白名单（Codex 常见可选字段）
    let extended_fields = [
        // 通用字段
        "timeout",
        "timeout_ms",
        "startup_timeout_ms",
        "startup_timeout_sec",
        "connection_timeout",
        "read_timeout",
        "debug",
        "log_level",
        "disabled",
        // stdio 特有
        "shell",
        "encoding",
        "working_dir",
        "restart_on_exit",
        "max_restart_count",
        // http/sse 特有
        "retry_count",
        "max_retry_attempts",
        "retry_delay",
        "cache_tools_list",
        "verify_ssl",
        "insecure",
        "proxy",
    ];

    // 1. 处理核心字段（强类型）
    match typ {
        "stdio" => {
            // trim：历史/手写配置的 command 可能带尾随空格，codex 会找不到可执行文件
            let cmd = spec
                .get("command")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim();
            t["command"] = toml_edit::value(cmd);

            // args：接受数组或字符串（字符串按空白拆分）。TOML 的 args 必须是数组，
            // 若 server_config 把 args 存成字符串（如 "serve --mcp"），原逻辑只认数组、
            // 会静默丢掉整行，导致 MCP 启动缺参数。
            let args_vec: Vec<String> = match spec.get("args") {
                Some(v) => match v {
                    Value::Array(arr) => arr
                        .iter()
                        .filter_map(|x| x.as_str().map(str::to_owned))
                        .collect(),
                    Value::String(s) => s.split_whitespace().map(str::to_owned).collect(),
                    _ => Vec::new(),
                },
                None => Vec::new(),
            };
            if !args_vec.is_empty() {
                let mut arr_v = Array::default();
                for a in &args_vec {
                    arr_v.push(a.as_str());
                }
                t["args"] = Item::Value(toml_edit::Value::Array(arr_v));
            }

            if let Some(cwd) = spec.get("cwd").and_then(|v| v.as_str()) {
                if !cwd.trim().is_empty() {
                    t["cwd"] = toml_edit::value(cwd);
                }
            }

            if let Some(env) = spec.get("env").and_then(|v| v.as_object()) {
                let mut env_tbl = Table::new();
                for (k, v) in env.iter() {
                    if let Some(s) = v.as_str() {
                        env_tbl[&k[..]] = toml_edit::value(s);
                    }
                }
                if !env_tbl.is_empty() {
                    t["env"] = Item::Table(env_tbl);
                }
            }
        }
        "http" | "sse" => {
            let url = spec.get("url").and_then(|v| v.as_str()).unwrap_or("");
            t["url"] = toml_edit::value(url);

            if let Some(headers) = spec.get("headers").and_then(|v| v.as_object()) {
                let mut h_tbl = Table::new();
                for (k, v) in headers.iter() {
                    if let Some(s) = v.as_str() {
                        h_tbl[&k[..]] = toml_edit::value(s);
                    }
                }
                if !h_tbl.is_empty() {
                    t["http_headers"] = Item::Table(h_tbl);
                }
            }
        }
        _ => {}
    }

    // 2. 处理扩展字段和其他未知字段
    if let Some(obj) = spec.as_object() {
        for (key, value) in obj {
            // 跳过已处理的字段和另一种传输方式专属的字段
            if skipped_fields.contains(&key.as_str()) {
                continue;
            }

            // 尝试使用通用转换器
            if let Some(toml_item) = json_value_to_toml_item(value, key) {
                t[&key[..]] = toml_item;

                // 只记录字段名：未知字段同样可能携带 token / secret。
                if extended_fields.contains(&key.as_str()) {
                    log::debug!("已转换扩展字段 '{key}'（值已省略）");
                } else {
                    log::debug!("已转换自定义字段 '{key}'（值已省略）");
                }
            }
        }
    }

    Ok(t)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::TestHome;
    use serial_test::serial;

    #[test]
    fn upsert_normalizes_non_table_mcp_servers_without_panicking() {
        // 用户手改过的 config.toml：mcp_servers 是字符串而不是表。
        // 修复前 `doc["mcp_servers"][id] = …` 会 panic。
        for malformed in [
            "mcp_servers = \"x\"\n",
            "mcp_servers = []\n",
            "mcp_servers = 42\n",
        ] {
            let mut doc = malformed
                .parse::<toml_edit::DocumentMut>()
                .expect("fixture parses");
            let table = json_server_to_toml_table(&json!({
                "type": "stdio",
                "command": "npx"
            }))
            .expect("server table");

            upsert_mcp_server_table(&mut doc, "echo", table)
                .unwrap_or_else(|e| panic!("upsert must not fail for {malformed:?}: {e}"));

            let servers = doc
                .get("mcp_servers")
                .and_then(|item| item.as_table_like())
                .unwrap_or_else(|| panic!("mcp_servers must be normalized to a table"));
            assert!(servers.contains_key("echo"));
        }
    }

    #[test]
    fn upsert_preserves_existing_servers_in_a_valid_table() {
        let mut doc = "[mcp_servers.keep]\ncommand = \"keep\"\n"
            .parse::<toml_edit::DocumentMut>()
            .expect("fixture parses");
        let table = json_server_to_toml_table(&json!({
            "type": "stdio",
            "command": "npx"
        }))
        .expect("server table");

        upsert_mcp_server_table(&mut doc, "added", table).expect("upsert");

        let servers = doc
            .get("mcp_servers")
            .and_then(|item| item.as_table_like())
            .expect("table");
        assert!(servers.contains_key("keep"), "existing server must survive");
        assert!(servers.contains_key("added"));
    }

    #[test]
    fn remove_deletes_from_inline_table_form_too() {
        // inline table 是合法 TOML，但 as_table_mut() 对它返回 None——用它做守卫
        // 会让删除静默失效：界面说移除成功，条目却还在，Codex 下次启动照样加载。
        let mut doc = "mcp_servers = { drop = { command = \"x\" }, keep = { command = \"y\" } }\n"
            .parse::<toml_edit::DocumentMut>()
            .expect("fixture parses");

        remove_mcp_server_from_doc(&mut doc, "drop");

        let servers = doc
            .get("mcp_servers")
            .and_then(|item| item.as_table_like())
            .expect("mcp_servers must still be table-like");
        assert!(
            !servers.contains_key("drop"),
            "removal must work on the inline-table form"
        );
        assert!(servers.contains_key("keep"), "siblings must survive");
    }

    #[test]
    fn remove_is_a_noop_on_non_table_mcp_servers() {
        // 既不能 panic，也不能把用户手写的值悄悄抹掉
        let mut doc = "mcp_servers = 42\n"
            .parse::<toml_edit::DocumentMut>()
            .expect("fixture parses");

        remove_mcp_server_from_doc(&mut doc, "whatever");

        assert_eq!(doc.to_string(), "mcp_servers = 42\n");
    }

    #[test]
    fn http_headers_are_only_written_to_codex_http_headers() {
        let table = json_server_to_toml_table(&json!({
            "type": "http",
            "url": "https://mcp.example.com",
            "headers": {
                "Authorization": "Bearer top-secret",
                "X-Api-Key": "also-secret"
            },
            "timeout": 30
        }))
        .unwrap();

        let headers = table
            .get("http_headers")
            .and_then(|item| item.as_table())
            .expect("Codex http_headers table should be written");
        assert_eq!(
            headers.get("Authorization").and_then(|item| item.as_str()),
            Some("Bearer top-secret")
        );
        assert!(
            table.get("headers").is_none(),
            "legacy headers must not be emitted a second time"
        );
        assert_eq!(
            table.get("timeout").and_then(|item| item.as_integer()),
            Some(30)
        );
    }

    #[test]
    fn codex_mcp_table_omits_type_field() {
        // Codex 的 [mcp_servers.*] 没有 `type` 字段：传输方式由 command / url 推断。
        // 写出 `type` 会被 Codex 0.158+ 当作未知配置字段告警。
        for spec in [
            json!({ "type": "stdio", "command": "echo", "args": ["hi"] }),
            json!({ "type": "http", "url": "https://mcp.example.com/mcp" }),
        ] {
            let table = json_server_to_toml_table(&spec).unwrap();
            assert!(
                table.get("type").is_none(),
                "Codex MCP table must not contain a `type` field"
            );
        }
    }

    #[test]
    fn spec_without_type_is_written_by_its_url_or_command() {
        // 面板 JSON 模式粘贴的 `{"url": …}` 不带 type：必须按 url 写，
        // 不能写成 `command = ""` + `url`（Codex 会拒绝加载整份配置）。
        let remote = json_server_to_toml_table(&json!({
            "url": "https://mcp.example.com/mcp",
            "headers": { "Authorization": "Bearer t" }
        }))
        .unwrap();
        assert_eq!(
            remote.get("url").and_then(|item| item.as_str()),
            Some("https://mcp.example.com/mcp")
        );
        assert!(remote.get("command").is_none());
        assert!(remote.get("http_headers").is_some());
        assert!(remote.get("headers").is_none());

        // 显式 stdio 却只有 url：同样按 url 写。
        let mislabeled = json_server_to_toml_table(&json!({
            "type": "stdio",
            "command": "",
            "url": "https://mcp.example.com/mcp"
        }))
        .unwrap();
        assert!(mislabeled.get("command").is_none());
        assert!(mislabeled.get("url").is_some());

        // 没有 type、只有 command：仍是 stdio。
        let local =
            json_server_to_toml_table(&json!({ "command": "npx", "args": ["-y", "x"] })).unwrap();
        assert_eq!(
            local.get("command").and_then(|item| item.as_str()),
            Some("npx")
        );
        assert!(local.get("url").is_none());
    }

    #[test]
    fn codex_mcp_table_only_carries_the_chosen_transports_fields() {
        // Codex 对同时带 command 和 url 的条目、带 args/env 的 url 条目都拒绝加载。
        let stdio = json_server_to_toml_table(&json!({
            "type": "stdio",
            "command": "npx",
            "url": "https://stray.example.com",
            "headers": { "X": "y" }
        }))
        .unwrap();
        assert!(stdio.get("url").is_none());
        assert!(stdio.get("headers").is_none());
        assert!(stdio.get("http_headers").is_none());

        let remote = json_server_to_toml_table(&json!({
            "type": "http",
            "url": "https://mcp.example.com/mcp",
            "command": "stray",
            "args": ["a"],
            "env": { "A": "b" },
            "cwd": "/tmp"
        }))
        .unwrap();
        for key in ["command", "args", "env", "cwd"] {
            assert!(remote.get(key).is_none(), "{key} must not be written");
        }
    }

    #[test]
    fn codex_only_fields_follow_their_transport() {
        // 从 Codex 导入的专属字段原样存在规范里。传输方式被手改之后留下的那些，
        // Codex 同样会拒绝加载整份配置；放在适用的传输方式下则必须照常写出。
        let stdio_only = json!({ "env_vars": ["TOKEN"] });
        let url_only = json!({
            "env_http_headers": { "X-Key": "TOKEN" },
            "http_headers_helper": "helper",
            "bearer_token_env_var": "TOKEN",
            "oauth_resource": "https://mcp.example.com"
        });
        let spec = |base: Value| {
            let mut spec = base;
            for extra in [&stdio_only, &url_only] {
                for (key, value) in extra.as_object().unwrap() {
                    spec[key] = value.clone();
                }
            }
            spec["scopes"] = json!(["read"]);
            spec
        };
        let keys = |fields: &Value| {
            fields
                .as_object()
                .unwrap()
                .keys()
                .cloned()
                .collect::<Vec<_>>()
        };

        let stdio =
            json_server_to_toml_table(&spec(json!({ "type": "stdio", "command": "npx" }))).unwrap();
        for key in keys(&stdio_only) {
            assert!(stdio.get(&key).is_some(), "{key} belongs to stdio entries");
        }
        for key in keys(&url_only) {
            assert!(
                stdio.get(&key).is_none(),
                "{key} must not reach a stdio entry"
            );
        }
        assert!(stdio.get("scopes").is_some());

        let remote = json_server_to_toml_table(&spec(
            json!({ "type": "http", "url": "https://mcp.example.com/mcp" }),
        ))
        .unwrap();
        for key in keys(&url_only) {
            assert!(remote.get(&key).is_some(), "{key} belongs to url entries");
        }
        for key in keys(&stdio_only) {
            assert!(
                remote.get(&key).is_none(),
                "{key} must not reach a url entry"
            );
        }
        assert!(remote.get("scopes").is_some());
    }

    /// 验证 Codex 将正数毫秒换算为秒并丢弃无效值，通用转换仍保留原始毫秒字段。
    #[test]
    fn codex_converts_tool_call_timeout_ms_only_for_codex() {
        for (ms, seconds) in [(60000, 60.0), (300000, 300.0), (600000, 600.0), (250, 0.25)] {
            let spec =
                json!({"type": "http", "url": "https://example.com/mcp", "toolCallTimeoutMs": ms});
            let table = json_server_to_codex_toml_table(&spec).unwrap();
            assert!(!table.contains_key("toolCallTimeoutMs"));
            assert_eq!(table["tool_timeout_sec"].as_float(), Some(seconds));
            let shared = json_server_to_toml_table(&spec).unwrap();
            assert_eq!(shared["toolCallTimeoutMs"].as_integer(), Some(ms));
            assert!(!shared.contains_key("tool_timeout_sec"));
        }
        for invalid in [json!(0), json!(-1), json!("invalid")] {
            let spec = json!({"command": "echo", "toolCallTimeoutMs": invalid});
            let table = json_server_to_codex_toml_table(&spec).unwrap();
            assert!(!table.contains_key("toolCallTimeoutMs"));
            assert!(!table.contains_key("tool_timeout_sec"));
        }
    }

    #[test]
    fn codex_table_drops_other_clients_timeout_and_auto_approve() {
        // #8843：`timeout` / `autoApprove` 是其他客户端的字段，Codex 严格加载会拒绝。
        let spec = json!({
            "type": "stdio",
            "command": "echo",
            "timeout": 900000,
            "toolCallTimeoutMs": 60000,
            "autoApprove": ["read_document"],
            "tool_timeout_sec": 120,
            "startup_timeout_sec": 20
        });
        let table = json_server_to_codex_toml_table(&spec).unwrap();
        assert!(table.get("timeout").is_none());
        assert!(!table.contains_key("toolCallTimeoutMs"));
        assert!(table.get("autoApprove").is_none());
        // Codex 原生字段照常写出
        assert_eq!(
            table
                .get("tool_timeout_sec")
                .and_then(|item| item.as_integer()),
            Some(120)
        );
        assert_eq!(
            table
                .get("startup_timeout_sec")
                .and_then(|item| item.as_integer()),
            Some(20)
        );
        assert_eq!(
            table.get("command").and_then(|item| item.as_str()),
            Some("echo")
        );

        // 通用转换（Grok Build 复用）不变
        let shared = json_server_to_toml_table(&spec).unwrap();
        assert!(shared.get("timeout").is_some());
        assert!(shared.get("autoApprove").is_some());
    }

    #[test]
    fn codex_entry_transport_type_infers_from_url() {
        // 显式 type 优先
        let explicit: toml::value::Table =
            toml::from_str("type = \"sse\"\nurl = \"https://x/sse\"\n").expect("fixture parses");
        assert_eq!(codex_entry_transport_type(&explicit), "sse");

        // 无 type：有 url → http（否则 HTTP server 会被误判成 stdio）
        let http: toml::value::Table =
            toml::from_str("url = \"https://x/mcp\"\n").expect("fixture parses");
        assert_eq!(codex_entry_transport_type(&http), "http");

        // 无 type：只有 command → stdio
        let stdio: toml::value::Table =
            toml::from_str("command = \"npx\"\nargs = [\"-y\", \"server\"]\n")
                .expect("fixture parses");
        assert_eq!(codex_entry_transport_type(&stdio), "stdio");
    }

    #[test]
    #[serial]
    fn import_skips_codex_managed_mcp_servers_but_keeps_user_servers() {
        let home = TestHome::new();
        let codex_dir = home.path().join(".codex");
        std::fs::create_dir_all(&codex_dir).expect("create codex dir");
        std::fs::write(
            codex_dir.join("config.toml"),
            r#"
[mcp_servers.node_repl]
command = "C:/old-runtime/node_repl.exe"

[mcp_servers.computer-use]
type = "stdio"
command = "./Codex Computer Use.app/Contents/SharedSupport/SkyComputerUseClient.app/Contents/MacOS/SkyComputerUseClient"
args = ["mcp"]
cwd = "."
enabled = false

[mcp_servers.exa]
url = "https://mcp.example.com/mcp"
"#,
        )
        .expect("write codex config");

        let mut config = MultiAppConfig::default();
        let changed = import_from_codex(&mut config).expect("import");

        assert_eq!(changed, 1);
        let servers = config.mcp.servers.expect("servers");
        assert!(servers.contains_key("exa"));
        assert!(!servers.contains_key("node_repl"));
        assert!(!servers.contains_key("computer-use"));
    }

    #[test]
    #[serial]
    fn sync_and_remove_leave_codex_managed_mcp_servers_untouched() {
        let home = TestHome::new();
        let codex_dir = home.path().join(".codex");
        std::fs::create_dir_all(&codex_dir).expect("create codex dir");
        let config_path = codex_dir.join("config.toml");
        let live = r#"
[mcp_servers.node_repl]
command = "C:/current-runtime/node_repl.exe"

[mcp_servers.computer-use]
type = "stdio"
command = "./Codex Computer Use.app/Contents/SharedSupport/SkyComputerUseClient.app/Contents/MacOS/SkyComputerUseClient"
args = ["mcp"]
cwd = "."
enabled = false

[mcp_servers.keep]
command = "keep"
"#;
        std::fs::write(&config_path, live).expect("write codex config");

        sync_single_server_to_codex(
            "node_repl",
            &json!({ "type": "stdio", "command": "C:/stale-runtime/node_repl.exe" }),
        )
        .expect("sync node_repl no-op");
        assert_eq!(std::fs::read_to_string(&config_path).unwrap(), live);

        remove_server_from_codex("node_repl").expect("remove node_repl no-op");
        assert_eq!(std::fs::read_to_string(&config_path).unwrap(), live);

        sync_single_server_to_codex(
            "computer-use",
            &json!({ "type": "stdio", "command": "./stale/SkyComputerUseClient" }),
        )
        .expect("sync computer-use no-op");
        assert_eq!(std::fs::read_to_string(&config_path).unwrap(), live);

        remove_server_from_codex("computer-use").expect("remove computer-use no-op");
        assert_eq!(std::fs::read_to_string(&config_path).unwrap(), live);

        sync_single_server_to_codex(
            "exa",
            &json!({ "type": "http", "url": "https://mcp.example.com/mcp" }),
        )
        .expect("sync ordinary server");
        let updated = std::fs::read_to_string(&config_path).unwrap();
        assert!(updated.contains("current-runtime/node_repl.exe"));
        assert!(updated.contains("SkyComputerUseClient"));
        assert!(updated.contains("enabled = false"));
        assert!(updated.contains("mcp.example.com/mcp"));

        remove_server_from_codex("exa").expect("remove ordinary server");
        let updated = std::fs::read_to_string(&config_path).unwrap();
        assert!(updated.contains("current-runtime/node_repl.exe"));
        assert!(updated.contains("SkyComputerUseClient"));
        assert!(updated.contains("enabled = false"));
        assert!(!updated.contains("mcp.example.com/mcp"));
    }

    #[test]
    #[serial]
    fn ordinary_sync_and_remove_preserve_legacy_codex_managed_mcp_servers() {
        let home = TestHome::new();
        let codex_dir = home.path().join(".codex");
        std::fs::create_dir_all(&codex_dir).expect("create codex dir");
        let config_path = codex_dir.join("config.toml");
        std::fs::write(
            &config_path,
            r#"
[mcp.servers.node_repl]
command = "C:/current-runtime/node_repl.exe"

[mcp.servers.computer-use]
command = "./Codex Computer Use.app/Contents/SharedSupport/SkyComputerUseClient.app/Contents/MacOS/SkyComputerUseClient"
args = ["mcp"]
cwd = "."
enabled = false

[mcp.servers.keep]
command = "keep"
"#,
        )
        .expect("write codex config");

        sync_single_server_to_codex(
            "exa",
            &json!({ "type": "http", "url": "https://mcp.example.com/mcp" }),
        )
        .expect("sync ordinary server");
        let updated = std::fs::read_to_string(&config_path).unwrap();
        let doc: toml::Table = toml::from_str(&updated).expect("parse updated config");
        assert_eq!(
            doc["mcp"]["servers"]["node_repl"]["command"].as_str(),
            Some("C:/current-runtime/node_repl.exe")
        );
        assert_eq!(
            doc["mcp"]["servers"]["computer-use"]["command"].as_str(),
            Some("./Codex Computer Use.app/Contents/SharedSupport/SkyComputerUseClient.app/Contents/MacOS/SkyComputerUseClient")
        );
        assert_eq!(
            doc["mcp"]["servers"]["computer-use"]["enabled"].as_bool(),
            Some(false)
        );

        remove_server_from_codex("exa").expect("remove ordinary server");
        let updated = std::fs::read_to_string(&config_path).unwrap();
        let doc: toml::Table = toml::from_str(&updated).expect("parse updated config");
        assert_eq!(
            doc["mcp"]["servers"]["node_repl"]["command"].as_str(),
            Some("C:/current-runtime/node_repl.exe")
        );
        assert_eq!(
            doc["mcp"]["servers"]["computer-use"]["command"].as_str(),
            Some("./Codex Computer Use.app/Contents/SharedSupport/SkyComputerUseClient.app/Contents/MacOS/SkyComputerUseClient")
        );
        assert_eq!(
            doc["mcp"]["servers"]["computer-use"]["enabled"].as_bool(),
            Some(false)
        );
    }
}
