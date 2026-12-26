//! C-LINK MCP 同步与导入模块
//!
//! C-LINK 把 MCP 服务器列表存放在 `<userData>/mcp.json`（`{ "servers": [...] }`），
//! 把敏感凭据（`env`、`headers`、`bearer`、`oauth`）存放在加密的 `ai-secrets.bin` 的
//! `mcp:<server.id>` 键下。
//!
//! 边界保护：
//! - 保留 C-LINK 原生字段（`id`、`slug`、`on`、`known`、`added`、`scope`）
//! - 保留 OAuth 服务器（如内置 COROS）及其 `oauth` 凭据，导入时跳过 OAuth 服务器以免丢失登录态

use std::collections::{HashMap, HashSet};
use std::path::Path;

use serde_json::{json, Map, Value};

use crate::app_config::{McpApps, McpServer, MultiAppConfig};
use crate::clink_config;
use crate::error::AppError;

use super::validation::validate_server_spec;

fn should_sync_clink_mcp() -> bool {
    clink_config::data_dir().exists()
}

fn slugify(raw: &str) -> String {
    let mut slug = String::new();
    let mut prev_dash = false;
    for ch in raw.chars() {
        let lower = ch.to_ascii_lowercase();
        if lower.is_ascii_alphanumeric() {
            slug.push(lower);
            prev_dash = false;
        } else if !prev_dash && !slug.is_empty() {
            slug.push('-');
            prev_dash = true;
        }
    }
    let trimmed = slug.trim_matches('-').to_string();
    if trimmed.is_empty() {
        "server".to_string()
    } else {
        trimmed.chars().take(48).collect()
    }
}

fn unique_slug(base: &str, used: &HashSet<String>) -> String {
    let base = slugify(base);
    if !used.contains(&base) {
        return base;
    }
    for n in 2..=999 {
        let candidate = format!("{base}-{n}");
        if !used.contains(&candidate) {
            return candidate;
        }
    }
    format!("{base}-{}", uuid::Uuid::new_v4().simple())
}

fn generate_clink_server_id() -> String {
    uuid::Uuid::new_v4().simple().to_string()[..16].to_string()
}

fn find_server_index(servers: &[Value], id: &str) -> Option<usize> {
    let target_slug = slugify(id);
    servers.iter().position(|entry| {
        entry.get("slug").and_then(Value::as_str) == Some(id)
            || entry.get("slug").and_then(Value::as_str) == Some(target_slug.as_str())
            || entry.get("id").and_then(Value::as_str) == Some(id)
            || entry
                .get("name")
                .and_then(Value::as_str)
                .is_some_and(|name| name.eq_ignore_ascii_case(id))
    })
}

/// 扫描 C-LINK `mcp.json` 里可导入的非 OAuth 服务器名称（只读）。
pub(crate) fn discover_ids() -> Result<Vec<String>, AppError> {
    discover_ids_in(&clink_config::data_dir())
}

pub(crate) fn discover_ids_in(dir: &Path) -> Result<Vec<String>, AppError> {
    let file = clink_config::read_mcp_file_in(dir)?;
    let mut ids = Vec::new();
    for entry in &file.servers {
        if entry.get("auth").and_then(Value::as_str) == Some("oauth") {
            continue;
        }
        let Some(slug) = entry
            .get("slug")
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
        else {
            continue;
        };
        let transport = entry.get("transport").and_then(Value::as_str).unwrap_or("");
        let valid = match transport {
            "stdio" => entry
                .get("command")
                .and_then(Value::as_str)
                .is_some_and(|c| !c.trim().is_empty()),
            "http" => entry
                .get("url")
                .and_then(Value::as_str)
                .is_some_and(|u| !u.trim().is_empty()),
            _ => false,
        };
        if valid {
            ids.push(slug.to_string());
        }
    }
    Ok(ids)
}

/// 同步单个 MCP 服务器到 C-LINK `mcp.json`（及按需写入 `ai-secrets.bin`）。
pub fn sync_single_server_to_clink(id: &str, server_spec: &Value) -> Result<(), AppError> {
    if !should_sync_clink_mcp() {
        return Ok(());
    }
    clink_config::with_file_lock(|| {
        sync_single_server_in(&clink_config::data_dir(), id, server_spec)
    })
}

pub(crate) fn sync_single_server_in(
    dir: &Path,
    id: &str,
    server_spec: &Value,
) -> Result<(), AppError> {
    validate_server_spec(server_spec)?;
    let obj = server_spec
        .as_object()
        .ok_or_else(|| AppError::McpValidation("MCP 服务器连接定义必须为 JSON 对象".into()))?;
    let typ = obj.get("type").and_then(Value::as_str).unwrap_or("stdio");

    let mut file = clink_config::read_mcp_file_in(dir)?;
    let existing_idx = find_server_index(&file.servers, id);
    let existing = existing_idx.and_then(|idx| file.servers.get(idx).cloned());

    // 如果已存在的条目是 OAuth（如内置 COROS），不覆盖其认证模式和 OAuth 凭据
    if existing
        .as_ref()
        .and_then(|e| e.get("auth"))
        .and_then(Value::as_str)
        == Some("oauth")
    {
        return Ok(());
    }

    let clink_id = existing
        .as_ref()
        .and_then(|e| e.get("id"))
        .and_then(Value::as_str)
        .map(str::to_string)
        .unwrap_or_else(generate_clink_server_id);

    let used_slugs: HashSet<String> = file
        .servers
        .iter()
        .enumerate()
        .filter(|(idx, _)| Some(*idx) != existing_idx)
        .filter_map(|(_, e)| e.get("slug").and_then(Value::as_str).map(str::to_string))
        .collect();
    let slug = existing
        .as_ref()
        .and_then(|e| e.get("slug"))
        .and_then(Value::as_str)
        .map(str::to_string)
        .unwrap_or_else(|| unique_slug(id, &used_slugs));
    let name = existing
        .as_ref()
        .and_then(|e| e.get("name"))
        .and_then(Value::as_str)
        .map(str::to_string)
        .unwrap_or_else(|| id.chars().take(60).collect());

    let mut entry = existing
        .as_ref()
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();

    entry.insert("id".to_string(), Value::String(clink_id.clone()));
    entry.insert("slug".to_string(), Value::String(slug));
    entry.insert("name".to_string(), Value::String(name));
    entry.insert("enabled".to_string(), Value::Bool(true));
    if !entry.contains_key("on") {
        entry.insert("on".to_string(), json!([]));
    }
    if !entry.contains_key("known") {
        entry.insert("known".to_string(), json!([]));
    }
    if !entry.contains_key("added") {
        let now_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as u64;
        entry.insert("added".to_string(), json!(now_ms));
    }

    let mut secrets_obj = Map::new();

    match typ {
        "stdio" => {
            let command = obj
                .get("command")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| AppError::McpValidation("stdio MCP 缺少 command".into()))?;
            let args: Vec<Value> = obj
                .get("args")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(|v| v.as_str().map(|s| Value::String(s.to_string())))
                        .collect()
                })
                .unwrap_or_default();
            let mut env_names: Vec<Value> = Vec::new();
            let mut env_map = Map::new();
            if let Some(env) = obj.get("env").and_then(Value::as_object) {
                for (k, v) in env {
                    if let Some(s) = v.as_str() {
                        env_names.push(Value::String(k.clone()));
                        env_map.insert(k.clone(), Value::String(s.to_string()));
                    }
                }
            }
            if !env_map.is_empty() {
                secrets_obj.insert("env".to_string(), Value::Object(env_map));
            }
            entry.insert("transport".to_string(), Value::String("stdio".to_string()));
            entry.insert("command".to_string(), Value::String(command.to_string()));
            entry.insert("args".to_string(), Value::Array(args));
            entry.remove("url");
            entry.insert("auth".to_string(), Value::String("none".to_string()));
            entry.insert("envNames".to_string(), Value::Array(env_names));
            entry.insert("headerNames".to_string(), json!([]));
        }
        "http" | "sse" => {
            let url = obj
                .get("url")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| AppError::McpValidation("http MCP 缺少 url".into()))?;
            let mut header_names: Vec<Value> = Vec::new();
            let mut headers_map = Map::new();
            let mut bearer_token: Option<String> = None;

            if let Some(headers) = obj.get("headers").and_then(Value::as_object) {
                for (k, v) in headers {
                    let Some(val) = v.as_str() else {
                        continue;
                    };
                    if k.eq_ignore_ascii_case("authorization") {
                        if let Some(tok) = val
                            .strip_prefix("Bearer ")
                            .or_else(|| val.strip_prefix("bearer "))
                        {
                            let trimmed = tok.trim();
                            if !trimmed.is_empty() {
                                bearer_token = Some(trimmed.to_string());
                                continue;
                            }
                        }
                    }
                    header_names.push(Value::String(k.clone()));
                    headers_map.insert(k.clone(), Value::String(val.to_string()));
                }
            }

            let auth = if let Some(bearer) = bearer_token {
                secrets_obj.insert("bearer".to_string(), Value::String(bearer));
                "bearer"
            } else {
                "none"
            };
            if !headers_map.is_empty() {
                secrets_obj.insert("headers".to_string(), Value::Object(headers_map));
            }
            entry.insert("transport".to_string(), Value::String("http".to_string()));
            entry.insert("url".to_string(), Value::String(url.to_string()));
            entry.remove("command");
            entry.remove("args");
            entry.insert("auth".to_string(), Value::String(auth.to_string()));
            entry.insert("envNames".to_string(), json!([]));
            entry.insert("headerNames".to_string(), Value::Array(header_names));
        }
        other => {
            return Err(AppError::McpValidation(format!(
                "C-LINK 不支持的 MCP 传输类型: {other}"
            )));
        }
    }

    let secret_key = format!("mcp:{clink_id}");
    if !secrets_obj.is_empty() {
        let serialized = Value::Object(secrets_obj).to_string();
        clink_config::set_secret_in(dir, &secret_key, Some(&serialized))?;
    } else if dir.join("ai-secrets.bin").exists() {
        // 如果从带 env/headers 改为无敏感字段，清掉旧的 mcp:<id> 凭据
        let _ = clink_config::set_secret_in(dir, &secret_key, None);
    }

    let value = Value::Object(entry);
    if let Some(idx) = existing_idx {
        file.servers[idx] = value;
    } else {
        if file.servers.len() >= 20 {
            return Err(AppError::localized(
                "clink.mcp.limit_reached",
                "C-LINK 最多支持 20 个 MCP 服务器",
                "C-LINK supports at most 20 MCP servers.",
            ));
        }
        file.servers.push(value);
    }

    clink_config::write_mcp_file_in(dir, &file)
}

/// 从 C-LINK `mcp.json`（及 `ai-secrets.bin`）移除指定 MCP 服务器。
pub fn remove_server_from_clink(id: &str) -> Result<(), AppError> {
    if !should_sync_clink_mcp() {
        return Ok(());
    }
    clink_config::with_file_lock(|| remove_server_in(&clink_config::data_dir(), id))
}

pub(crate) fn remove_server_in(dir: &Path, id: &str) -> Result<(), AppError> {
    let mut file = clink_config::read_mcp_file_in(dir)?;
    let Some(idx) = find_server_index(&file.servers, id) else {
        return Ok(());
    };
    let removed = file.servers.remove(idx);
    clink_config::write_mcp_file_in(dir, &file)?;
    if let Some(clink_id) = removed.get("id").and_then(Value::as_str) {
        let secret_key = format!("mcp:{clink_id}");
        if let Err(err) = clink_config::set_secret_in(dir, &secret_key, None) {
            log::warn!("删除 C-LINK MCP 凭据 {secret_key} 失败: {err}");
        }
    }
    Ok(())
}

/// 从 C-LINK `mcp.json` 导入 MCP 服务器到统一结构（跳过 OAuth 服务器，如内置 COROS）。
pub fn import_from_clink(config: &mut MultiAppConfig) -> Result<usize, AppError> {
    import_from_clink_in(&clink_config::data_dir(), config, None)
}

pub(crate) fn import_from_clink_in(
    dir: &Path,
    config: &mut MultiAppConfig,
    selection: super::ImportSelection<'_>,
) -> Result<usize, AppError> {
    let file = clink_config::read_mcp_file_in(dir)?;
    if file.servers.is_empty() {
        return Ok(0);
    }
    let all_secrets = clink_config::read_all_secrets_in(dir).unwrap_or_default();
    let servers = config.mcp.servers.get_or_insert_with(HashMap::new);
    let mut changed = 0;

    for entry in &file.servers {
        if entry.get("auth").and_then(Value::as_str) == Some("oauth") {
            continue;
        }
        let Some(slug) = entry
            .get("slug")
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
        else {
            continue;
        };
        if super::outside_selection(selection, slug) {
            continue;
        }

        let clink_id = entry.get("id").and_then(Value::as_str).unwrap_or("");
        let secret_json: Value = all_secrets
            .get(&format!("mcp:{clink_id}"))
            .and_then(|raw| serde_json::from_str(raw).ok())
            .unwrap_or_else(|| json!({}));

        let enabled = entry
            .get("enabled")
            .and_then(Value::as_bool)
            .unwrap_or(true);
        let transport = entry.get("transport").and_then(Value::as_str).unwrap_or("");
        let spec = match transport {
            "stdio" => {
                let Some(command) = entry
                    .get("command")
                    .and_then(Value::as_str)
                    .filter(|s| !s.trim().is_empty())
                else {
                    continue;
                };
                let mut map = Map::new();
                map.insert("type".to_string(), Value::String("stdio".to_string()));
                map.insert("command".to_string(), Value::String(command.to_string()));
                if let Some(args) = entry.get("args").and_then(Value::as_array) {
                    if !args.is_empty() {
                        map.insert("args".to_string(), Value::Array(args.clone()));
                    }
                }
                if let Some(env) = secret_json.get("env").and_then(Value::as_object) {
                    if !env.is_empty() {
                        map.insert("env".to_string(), Value::Object(env.clone()));
                    }
                }
                Value::Object(map)
            }
            "http" => {
                let Some(url) = entry
                    .get("url")
                    .and_then(Value::as_str)
                    .filter(|s| !s.trim().is_empty())
                else {
                    continue;
                };
                let mut map = Map::new();
                map.insert("type".to_string(), Value::String("http".to_string()));
                map.insert("url".to_string(), Value::String(url.to_string()));
                let mut headers = secret_json
                    .get("headers")
                    .and_then(Value::as_object)
                    .cloned()
                    .unwrap_or_default();
                if entry.get("auth").and_then(Value::as_str) == Some("bearer") {
                    if let Some(bearer) = secret_json.get("bearer").and_then(Value::as_str) {
                        headers.insert(
                            "Authorization".to_string(),
                            Value::String(format!("Bearer {bearer}")),
                        );
                    }
                }
                if !headers.is_empty() {
                    map.insert("headers".to_string(), Value::Object(headers));
                }
                Value::Object(map)
            }
            _ => continue,
        };

        if let Err(e) = validate_server_spec(&spec) {
            log::warn!("跳过无效 C-LINK MCP 服务器 '{slug}': {e}");
            continue;
        }

        if let Some(existing) = servers.get_mut(slug) {
            if existing.apps.clink != enabled {
                existing.apps.clink = enabled;
                changed += 1;
            }
        } else {
            let display_name = entry
                .get("name")
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty())
                .unwrap_or(slug)
                .to_string();
            let apps = McpApps {
                clink: enabled,
                ..Default::default()
            };
            servers.insert(
                slug.to_string(),
                McpServer {
                    id: slug.to_string(),
                    name: display_name,
                    server: spec,
                    apps,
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
    use serial_test::serial;

    const TEST_HEX_KEY: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

    #[test]
    #[serial]
    fn sync_and_import_preserves_oauth_server_and_handles_secrets() {
        let _env =
            crate::test_support::EnvVars::new().set("CC_SWITCH_CLINK_TEST_KEY", TEST_HEX_KEY);
        let dir = tempfile::tempdir().unwrap();

        // Seed built-in COROS OAuth server
        clink_config::write_mcp_file_in(
            dir.path(),
            &clink_config::CLinkMcpFile {
                servers: vec![json!({
                    "id": "35550f5c7d5978f2",
                    "slug": "coros",
                    "name": "COROS",
                    "enabled": true,
                    "transport": "http",
                    "url": "https://mcpcn.coros.com/mcp",
                    "auth": "oauth",
                    "envNames": [],
                    "headerNames": [],
                    "on": ["querySportRecords"],
                    "known": [],
                    "added": 1
                })],
            },
        )
        .unwrap();

        // Sync a stdio server with env and an http server with Bearer token
        sync_single_server_in(
            dir.path(),
            "tavily",
            &json!({
                "type": "stdio",
                "command": "npx",
                "args": ["-y", "tavily-mcp"],
                "env": { "TAVILY_API_KEY": "tvly-123" }
            }),
        )
        .unwrap();
        sync_single_server_in(
            dir.path(),
            "remote-api",
            &json!({
                "type": "http",
                "url": "https://mcp.example.com/mcp",
                "headers": {
                    "Authorization": "Bearer secret-tok",
                    "X-Custom": "val"
                }
            }),
        )
        .unwrap();

        // Discover skips OAuth COROS server and lists the two synced servers
        let discovered = discover_ids_in(dir.path()).unwrap();
        assert_eq!(discovered, vec!["tavily", "remote-api"]);

        // Import reconstructs env and Authorization Bearer header from ai-secrets.bin
        let mut cfg = MultiAppConfig::default();
        let count = import_from_clink_in(dir.path(), &mut cfg, None).unwrap();
        assert_eq!(count, 2);
        let servers = cfg.mcp.servers.unwrap();
        assert_eq!(
            servers["tavily"].server["env"]["TAVILY_API_KEY"],
            "tvly-123"
        );
        assert_eq!(
            servers["remote-api"].server["headers"]["Authorization"],
            "Bearer secret-tok"
        );
        assert_eq!(servers["remote-api"].server["headers"]["X-Custom"], "val");
        assert!(servers["tavily"].apps.clink);
        assert!(!servers.contains_key("coros"));

        // Remove leaves COROS untouched
        remove_server_in(dir.path(), "tavily").unwrap();
        let file = clink_config::read_mcp_file_in(dir.path()).unwrap();
        assert_eq!(file.servers.len(), 2);
        assert_eq!(file.servers[0]["slug"], "coros");
        assert_eq!(file.servers[1]["slug"], "remote-api");
    }
}
