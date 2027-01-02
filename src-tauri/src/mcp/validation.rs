//! MCP 服务器配置验证模块

use serde_json::Value;

use crate::error::AppError;

/// 客户端启动时才展开，保存和导入时不读取本机环境。
pub(crate) fn contains_env_placeholder(raw: &str) -> bool {
    static PLACEHOLDER: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(
            r"\$\{[A-Za-z_][A-Za-z0-9_]*(?::-[^}]*)?\}|\{env:[A-Za-z_][A-Za-z0-9_]*\}",
        )
        .expect("valid MCP environment placeholder regex")
    });
    PLACEHOLDER.is_match(raw)
}

/// 与写出侧共用传输类型推断，兼容省略 type 的命令和 URL 配置。
pub fn validate_server_spec(spec: &Value) -> Result<(), AppError> {
    if !spec.is_object() {
        return Err(AppError::McpValidation(
            "MCP 服务器连接定义必须为 JSON 对象".into(),
        ));
    }
    match spec_transport_type(spec) {
        "stdio" => {
            let cmd = spec.get("command").and_then(Value::as_str).unwrap_or("");
            if cmd.trim().is_empty() {
                return Err(AppError::McpValidation(
                    "stdio 类型的 MCP 服务器缺少 command 字段".into(),
                ));
            }
            Ok(())
        }
        transport @ ("http" | "sse") => {
            let raw = spec.get("url").and_then(Value::as_str).unwrap_or("");
            if raw.trim().is_empty() {
                return Err(AppError::McpValidation(format!(
                    "{transport} 类型的 MCP 服务器缺少 url 字段"
                )));
            }
            // 主机、端口甚至整个地址都可能是模板。控制字符在模板中也不允许。
            if !raw.chars().any(char::is_control) && contains_env_placeholder(raw) {
                return Ok(());
            }
            // URL 解析器会自动去除部分控制字符并补全缺失的斜杠。
            // 先检查原文，且不在错误中回显可能包含凭据的 URL。
            let has_authority = raw
                .split_once("://")
                .is_some_and(|(_, rest)| !rest.is_empty() && !rest.starts_with(['/', '?', '#']));
            if !has_authority
                || raw.contains('\\')
                || raw.chars().any(|c| c.is_control() || c.is_whitespace())
                || !url::Url::parse(raw)
                    .is_ok_and(|url| matches!(url.scheme(), "http" | "https") && url.has_host())
            {
                return Err(AppError::McpValidation(format!(
                    "{transport} 类型的 MCP 服务器 url 必须是带主机名的有效 HTTP 或 HTTPS 地址"
                )));
            }
            Ok(())
        }
        _ => Err(AppError::McpValidation(
            "MCP 服务器 type 必须是 'stdio'、'http' 或 'sse'".into(),
        )),
    }
}

/// 写出侧的传输类型（各应用把统一规范投影成原生格式时共用）。
///
/// 规范里可能没有 `type`（面板 JSON 模式粘贴 `{"url": …}`、deeplink 都不补），
/// 此时不能一律当 stdio：那样 url 型服务器会被投影成没有 `url` 的 stdio 条目
/// （Codex 报 `url is not supported for stdio` 整份 config.toml 加载失败，
/// Hermes 只剩 `enabled: true` 的空壳）。显式写了 stdio 却只有 `url` 的规范同理。
pub(crate) fn spec_transport_type(spec: &Value) -> &str {
    let has = |key: &str| {
        spec.get(key)
            .and_then(|v| v.as_str())
            .is_some_and(|s| !s.trim().is_empty())
    };
    let explicit = spec.get("type").and_then(|v| v.as_str());
    if matches!(explicit, None | Some("stdio")) && !has("command") && has("url") {
        return "http";
    }
    explicit.unwrap_or("stdio")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn validate_server_spec_accepts_valid_http_sse_and_stdio() {
        for spec in [
            json!({ "command": "npx", "args": ["-y", "mcp-server"] }),
            json!({ "type": "stdio", "command": "node", "args": ["server.js"] }),
            json!({ "url": "https://mcp.example.com/mcp" }),
            json!({ "type": "stdio", "url": "https://mcp.example.com/mcp" }),
            json!({ "type": "http", "url": "https://mcp.example.com/mcp" }),
            json!({ "type": "http", "url": "http://127.0.0.1:8080/mcp?token=1" }),
            json!({ "type": "http", "url": "http://[::1]:8080/mcp" }),
            json!({ "type": "sse", "url": "https://mcp.example.com/sse" }),
            json!({ "type": "sse", "url": "http://localhost:3000/sse" }),
        ] {
            assert!(
                validate_server_spec(&spec).is_ok(),
                "expected valid spec: {spec}"
            );
        }
    }

    #[test]
    fn remote_url_templates_are_left_for_the_client() {
        for url in [
            "${API_BASE_URL:-https://api.example.com}/mcp",
            "http://localhost:${MCP_PORT}/mcp",
            "${MCP_URL}",
            "{env:MCP_URL}/mcp",
            "https://localhost:{env:MCP_PORT}/sse",
        ] {
            for spec in [json!({"url":url}), json!({"type":"sse","url":url})] {
                validate_server_spec(&spec).unwrap();
            }
        }
        for url in [
            "${}",
            "${PORT",
            "{env:}",
            "${MCP_URL}\n",
            "{env:URL}\u{0085}",
        ] {
            assert!(validate_server_spec(&json!({"url":url})).is_err());
        }
    }

    #[test]
    fn remote_servers_require_an_http_url_without_exposing_its_value() {
        for url in [
            "file:///tmp/resource",
            "ftp://example.com/sse",
            "not a url",
            "https:///mcp",
            "http://",
            "https://example.com:99999/",
            "https://example.com/mcp\r\n",
            "https://example.com/mcp\0",
            "https://example.com/\tpath",
            "https://example.com/\u{0085}",
            "https://example.com/a b",
        ] {
            for mut spec in [json!({}), json!({"type":"http"}), json!({"type":"sse"})] {
                spec["url"] = json!(url);
                let err = validate_server_spec(&spec).unwrap_err();
                assert!(
                    matches!(&err, AppError::McpValidation(msg) if !msg.contains(url)),
                    "unexpected result for {spec}: {err:?}"
                );
            }
        }
        for spec in [
            json!({"type":"http"}),
            json!({"type":"sse","url":123}),
            json!({"type":"sse","url":"  "}),
            json!({"type":"stdio","command":" "}),
        ] {
            assert!(matches!(
                validate_server_spec(&spec),
                Err(AppError::McpValidation(_))
            ));
        }
    }
}
