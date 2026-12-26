//! Muse Code（Meta 的终端编码智能体 `muse`）把唯一在用的模型端点写在
//! `<config>/muse/settings.json` 里，`<config>` 是 `$XDG_CONFIG_HOME` 或 `~/.config`。
//!
//! CC Switch 的一张供应商卡片，就是这个文件里归它的几个顶层成员：`provider`、`model`、
//! `model_catalog`、`endpoint_transport`。这里只负责定位、读取和校验；写入走共用的写入
//! 引擎（`services::provider::muse_direct`）。
//!
//! `endpoint_transport.auth` 是 `"bearer"`（用 `muse auth set` / `muse login` 存的凭据）
//! 或 `"command"`（运行 `bearer_command`，用它的输出当 Bearer）。卡片自带 Key 时用
//! `"command"` 加 `["printf", "%s", <Key>]`。
use crate::app_config::AppType;
use crate::config::get_home_dir;
use crate::error::AppError;
use crate::live::engine::read_current;
use crate::live::patch::json as patch_json;
use crate::live::project::muse::MANAGED_KEYS;
use serde_json::{Map, Value};
use std::path::{Path, PathBuf};

/// 按 `XDG_CONFIG_HOME` 和主目录算出 `<config>/muse`。
fn config_root(xdg_config_home: Option<&str>, home: &Path) -> PathBuf {
    xdg_config_home
        .map(str::trim)
        .filter(|dir| !dir.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".config"))
        .join("muse")
}

pub(crate) fn data_dir() -> PathBuf {
    if let Some(dir) = crate::settings::get_override_dir(&AppType::Muse) {
        return dir;
    }
    config_root(
        std::env::var("XDG_CONFIG_HOME").ok().as_deref(),
        &get_home_dir(),
    )
}

pub(crate) fn config_path() -> PathBuf {
    data_dir().join("settings.json")
}

fn is_non_empty_string(value: &Value) -> bool {
    value.as_str().is_some_and(|text| !text.trim().is_empty())
}

/// 存行和写 live 之前的校验。卡片只能有 [`MANAGED_KEYS`] 里的成员，多出来的直接拒绝，
/// 不悄悄丢掉。
pub(crate) fn validate_settings(settings: &Value) -> Result<(), AppError> {
    let Some(object) = settings.as_object() else {
        return Err(AppError::InvalidInput(
            "Muse Code provider settings must be a JSON object".into(),
        ));
    };
    if let Some(key) = object
        .keys()
        .find(|key| !MANAGED_KEYS.contains(&key.as_str()))
    {
        return Err(AppError::InvalidInput(format!(
            "Unsupported Muse Code provider member '{key}'. Allowed: {}",
            MANAGED_KEYS.join(", ")
        )));
    }
    for key in ["provider", "model"] {
        if object
            .get(key)
            .is_some_and(|value| !is_non_empty_string(value))
        {
            return Err(AppError::InvalidInput(format!(
                "Muse Code '{key}' must be a non-empty string"
            )));
        }
    }
    if object
        .get("model_catalog")
        .is_some_and(|value| !value.is_array())
    {
        return Err(AppError::InvalidInput(
            "Muse Code 'model_catalog' must be an array".into(),
        ));
    }
    let Some(transport) = object.get("endpoint_transport") else {
        return Ok(());
    };
    let Some(transport) = transport.as_object() else {
        return Err(AppError::InvalidInput(
            "Muse Code 'endpoint_transport' must be an object".into(),
        ));
    };
    let base_url = transport
        .get("base_url")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or_default();
    let valid_url = url::Url::parse(base_url)
        .is_ok_and(|url| matches!(url.scheme(), "http" | "https") && url.host_str().is_some());
    if !valid_url {
        return Err(AppError::InvalidInput(
            "Muse Code 'endpoint_transport.base_url' must be an http(s) URL".into(),
        ));
    }
    if transport.get("auth").is_some_and(|auth| !auth.is_string()) {
        return Err(AppError::InvalidInput(
            "Muse Code 'endpoint_transport.auth' must be a string".into(),
        ));
    }
    if let Some(command) = transport.get("bearer_command") {
        let valid_command = command.as_array().is_some_and(|argv| {
            !argv.is_empty()
                && argv.iter().all(|arg| arg.is_string())
                && is_non_empty_string(&argv[0])
        });
        if !valid_command {
            return Err(AppError::InvalidInput(
                "Muse Code 'endpoint_transport.bearer_command' must be a non-empty string array"
                    .into(),
            ));
        }
    }
    if transport.get("auth").and_then(Value::as_str) == Some("command")
        && !transport.contains_key("bearer_command")
    {
        return Err(AppError::InvalidInput(
            "Muse Code 'endpoint_transport.bearer_command' is required when auth is \"command\""
                .into(),
        ));
    }
    Ok(())
}

/// `settings.json` 里现在归供应商的成员，拼成一张卡片。文件不是 JSON 对象时报错。
pub(crate) fn read_provider_from(path: &Path) -> Result<Value, AppError> {
    let pre = read_current(path)?;
    let (document, _) = patch_json::parse(path, pre.as_deref())?;
    let card: Map<String, Value> = MANAGED_KEYS
        .iter()
        .filter_map(|key| {
            document
                .get(*key)
                .map(|value| ((*key).to_string(), value.clone()))
        })
        .collect();
    Ok(Value::Object(card))
}

pub(crate) fn read_live_settings() -> Result<Value, AppError> {
    read_provider_from(&config_path())
}

/// live 里有没有值得导入成供应商的内容。
pub(crate) fn has_managed_content(settings: &Value) -> bool {
    settings.as_object().is_some_and(|card| !card.is_empty())
}

/// 卡片的 `endpoint_transport.base_url`，去掉末尾斜杠。
pub(crate) fn provider_base_url(settings: &Value) -> Option<String> {
    settings
        .pointer("/endpoint_transport/base_url")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|url| !url.is_empty())
        .map(|url| url.trim_end_matches('/').to_string())
}

/// 卡片写在 `bearer_command`（`["printf", "%s", <Key>]`）里的 Key。用 Muse 自己登录的
/// 卡片没有。
pub(crate) fn provider_api_key(settings: &Value) -> Option<String> {
    let argv = settings
        .pointer("/endpoint_transport/bearer_command")?
        .as_array()?;
    let program = argv.first()?.as_str()?;
    let name = Path::new(program).file_stem()?.to_str()?;
    if !name.eq_ignore_ascii_case("printf") || argv.len() != 3 || argv[1].as_str()? != "%s" {
        return None;
    }
    argv[2]
        .as_str()
        .map(str::trim)
        .filter(|key| !key.is_empty())
        .map(str::to_string)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::fs;

    fn temp_settings(content: Option<&str>) -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("muse").join("settings.json");
        if let Some(content) = content {
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, content).unwrap();
        }
        (dir, path)
    }

    fn card() -> Value {
        json!({
            "provider": "meta",
            "model": "muse-spark-1.3",
            "endpoint_transport": {
                "base_url": "https://relay.example.com/v1",
                "auth": "command",
                "bearer_command": ["printf", "%s", "sk-test"]
            }
        })
    }

    #[test]
    fn config_root_prefers_xdg_and_falls_back_to_home() {
        let home = Path::new("/home/u");
        assert_eq!(config_root(Some("/xdg"), home), PathBuf::from("/xdg/muse"));
        assert_eq!(
            config_root(Some("  "), home),
            PathBuf::from("/home/u/.config/muse")
        );
        assert_eq!(
            config_root(None, home),
            PathBuf::from("/home/u/.config/muse")
        );
    }

    #[test]
    fn reading_returns_only_the_managed_members() {
        let (_dir, path) = temp_settings(Some(
            r#"{"schema_version":1,"tui":{},"model":"m","endpoint_transport":{"base_url":"https://a.example/v1","auth":"bearer"}}"#,
        ));
        let read = read_provider_from(&path).unwrap();
        assert_eq!(
            read,
            json!({"model": "m", "endpoint_transport": {"base_url": "https://a.example/v1", "auth": "bearer"}})
        );
        let (_dir, missing) = temp_settings(None);
        assert_eq!(read_provider_from(&missing).unwrap(), json!({}));
        assert!(!has_managed_content(&json!({})));
    }

    #[test]
    fn validation_rejects_malformed_cards() {
        assert!(validate_settings(&card()).is_ok());
        assert!(validate_settings(&json!({})).is_ok());
        for bad in [
            json!([]),
            json!({"tui": {}}),
            json!({"model": ""}),
            json!({"provider": 3}),
            json!({"model_catalog": {}}),
            json!({"endpoint_transport": "https://a.example"}),
            json!({"endpoint_transport": {}}),
            json!({"endpoint_transport": {"base_url": "ftp://a.example"}}),
            json!({"endpoint_transport": {"base_url": "not a url"}}),
            json!({"endpoint_transport": {"base_url": "https://a.example", "auth": "command"}}),
            json!({"endpoint_transport": {"base_url": "https://a.example", "bearer_command": []}}),
            json!({"endpoint_transport": {"base_url": "https://a.example", "bearer_command": ["printf", 1]}}),
        ] {
            assert!(validate_settings(&bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn credentials_come_from_the_printf_bearer_command_only() {
        assert_eq!(provider_api_key(&card()).as_deref(), Some("sk-test"));
        assert_eq!(
            provider_base_url(
                &json!({"endpoint_transport": {"base_url": " https://a.example/v1/ "}})
            )
            .as_deref(),
            Some("https://a.example/v1")
        );
        for other in [
            json!({"endpoint_transport": {"base_url": "https://a.example", "auth": "bearer"}}),
            json!({"endpoint_transport": {"bearer_command": ["pass", "show", "muse"]}}),
            json!({"endpoint_transport": {"bearer_command": ["printf", "%s", " "]}}),
            json!({}),
        ] {
            assert_eq!(provider_api_key(&other), None, "{other}");
        }
        assert_eq!(
            provider_api_key(
                &json!({"endpoint_transport": {"bearer_command": ["/usr/bin/printf", "%s", "k"]}})
            )
            .as_deref(),
            Some("k")
        );
    }
}
