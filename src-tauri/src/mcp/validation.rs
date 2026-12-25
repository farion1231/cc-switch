//! MCP 服务器配置验证模块

use serde_json::Value;

use crate::error::AppError;

/// 基础校验：允许 stdio/http/sse；或省略 type（视为 stdio）。对应必填字段存在
pub fn validate_server_spec(spec: &Value) -> Result<(), AppError> {
    if !spec.is_object() {
        return Err(AppError::McpValidation(
            "MCP 服务器连接定义必须为 JSON 对象".into(),
        ));
    }
    let t_opt = spec.get("type").and_then(|x| x.as_str());
    // 支持三种：stdio/http/sse；若缺省 type 则按 stdio 处理（与社区常见 .mcp.json 一致）
    let is_stdio = t_opt.map(|t| t == "stdio").unwrap_or(true);
    let is_http = t_opt.map(|t| t == "http").unwrap_or(false);
    let is_sse = t_opt.map(|t| t == "sse").unwrap_or(false);

    if !(is_stdio || is_http || is_sse) {
        return Err(AppError::McpValidation(
            "MCP 服务器 type 必须是 'stdio'、'http' 或 'sse'（或省略表示 stdio）".into(),
        ));
    }

    if is_stdio {
        let cmd = spec.get("command").and_then(|x| x.as_str()).unwrap_or("");
        if cmd.trim().is_empty() {
            return Err(AppError::McpValidation(
                "stdio 类型的 MCP 服务器缺少 command 字段".into(),
            ));
        }
    }
    if is_http {
        validate_mcp_url(spec.get("url").and_then(|x| x.as_str()), "http")?;
    }
    if is_sse {
        validate_mcp_url(spec.get("url").and_then(|x| x.as_str()), "sse")?;
    }
    Ok(())
}

fn validate_mcp_url(url_opt: Option<&str>, server_type: &str) -> Result<(), AppError> {
    let raw = url_opt.unwrap_or("");
    if raw.contains(['\r', '\n', '\0']) {
        return Err(AppError::McpValidation(format!(
            "{server_type} 类型的 MCP 服务器 url 包含非法控制字符（CR/LF/NUL）"
        )));
    }

    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(AppError::McpValidation(format!(
            "{server_type} 类型的 MCP 服务器缺少 url 字段"
        )));
    }

    let parsed = url::Url::parse(trimmed).map_err(|e| {
        AppError::McpValidation(format!("{server_type} 类型的 MCP 服务器 url 格式无效: {e}"))
    })?;

    let scheme = parsed.scheme();
    if scheme != "http" && scheme != "https" {
        return Err(AppError::McpValidation(format!(
            "{server_type} 类型的 MCP 服务器 url 仅允许 http 或 https 协议，当前为 '{scheme}'"
        )));
    }

    if parsed.host_str().is_none() {
        return Err(AppError::McpValidation(format!(
            "{server_type} 类型的 MCP 服务器 url 缺少有效主机名"
        )));
    }

    Ok(())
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
    fn validate_server_spec_rejects_disallowed_schemes_and_control_chars() {
        for spec in [
            json!({ "type": "http", "url": "file:///etc/hosts" }),
            json!({ "type": "sse", "url": "data:text/plain,marker" }),
            json!({ "type": "http", "url": "javascript:alert(1)" }),
            json!({ "type": "sse", "url": "ftp://example.com/sse" }),
            json!({ "type": "http", "url": "not a url" }),
            json!({ "type": "http", "url": "https://mcp.example.com/mcp\r\nX-Injected: 1" }),
            json!({ "type": "sse", "url": "https://mcp.example.com/sse\n" }),
            json!({ "type": "http", "url": "https://mcp.example.com/mcp\0" }),
        ] {
            let err = validate_server_spec(&spec)
                .expect_err(&format!("expected invalid spec to fail: {spec}"));
            assert!(
                matches!(err, AppError::McpValidation(_)),
                "expected McpValidation for {spec}, got {err:?}"
            );
        }
    }
}
