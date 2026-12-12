//! JoyCode MCP 同步和导入模块。
//!
//! JoyCode 的 `config.toml` 与 Codex 同构，复用 codex 模块的 TOML 转换与
//! 写回逻辑；本模块只负责 JoyCode 的配置路径和应用身份。

use super::codex;
use crate::app_config::{AppType, MultiAppConfig};
use crate::error::AppError;
use serde_json::Value;

pub fn import_from_joycode(config: &mut MultiAppConfig) -> Result<usize, AppError> {
    let path = crate::joycode_config::config_dir().join("config.toml");
    if !path.exists() {
        return Ok(0);
    }
    let text = std::fs::read_to_string(&path).map_err(|e| AppError::io(&path, e))?;
    codex::import_from_config_text(config, &text, AppType::JoyCode)
}

pub fn sync_single_server_to_joycode(id: &str, server_spec: &Value) -> Result<(), AppError> {
    let dir = crate::joycode_config::config_dir();
    if !dir.exists() {
        return Ok(());
    }
    codex::sync_single_server_to_config(&dir.join("config.toml"), id, server_spec, false)
}

pub fn remove_server_from_joycode(id: &str) -> Result<(), AppError> {
    let dir = crate::joycode_config::config_dir();
    if !dir.exists() {
        return Ok(());
    }
    codex::remove_server_from_config(&dir.join("config.toml"), id, false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    #[serial_test::serial]
    fn joycode_mcp_round_trip_preserves_model_and_other_servers() {
        use crate::test_support::{EnvVars, TestHome};

        let home = TestHome::new();
        let _env = EnvVars::new().set("JOYCODE_HOME", home.path());
        let path = home.path().join("config.toml");
        std::fs::write(
            &path,
            r#"model = "deepseek"

[mcp_servers.native]
command = "native"
"#,
        )
        .unwrap();
        sync_single_server_to_joycode(
            "demo",
            &json!({"type":"stdio","command":"npx","args":["-y","demo"],"env":{"TOKEN":"fixture"}}),
        )
        .unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("model = \"deepseek\""));
        assert!(text.contains("[mcp_servers.native]"));
        assert!(text.contains("[mcp_servers.demo]"));

        let mut config = MultiAppConfig::default();
        assert!(import_from_joycode(&mut config).unwrap() >= 2);
        let servers = config.mcp.servers.as_ref().unwrap();
        assert!(servers["demo"].apps.joycode);
        assert!(!servers["demo"].apps.codex);
        assert!(servers["native"].apps.joycode);

        remove_server_from_joycode("demo").unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("[mcp_servers.native]"));
        assert!(!text.contains("[mcp_servers.demo]"));
    }
}
