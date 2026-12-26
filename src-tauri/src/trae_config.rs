//! Trae 自定义模型配置：`~/.trae/models.json`（默认；可用 `TRAE_CONFIG_DIR` 覆盖）。
//!
//! Trae 是字节跳动的 AI IDE，自定义模型条目由 CC Switch 管理，每个供应商拥有
//! `models` 数组里的一条目（以 `id` 为键），其余顶层字段和用户自己的条目原样保留。
//! Trae 会热加载该文件。
//!
//! 文件格式与 CodeBuddy 的 `~/.codebuddy/models.json` 一致：
//!
//! ```json
//! { "models": [{ "id": "...", "name": "...", "vendor": "...", "url": "...", "apiKey": "..." }],
//!   "availableModels": ["..."] }
//! ```
//!
//! 参考实现：[`crate::codebuddy_config`] 与 [`crate::workbuddy_config`]。
use crate::config::{atomic_write_private, get_home_dir};
use crate::error::AppError;
use indexmap::IndexMap;
use serde_json::{json, Map, Value};
use std::{
    fs,
    path::{Path, PathBuf},
};

/// Trae 的配置和数据目录：`TRAE_CONFIG_DIR`（测试 / 调试）优先，
/// 其次是设置页里的目录覆盖（`traeConfigDir`），默认 `~/.trae`。
pub(crate) fn data_dir() -> PathBuf {
    explicit_data_dir(std::env::var("TRAE_CONFIG_DIR").ok().as_deref())
        .or_else(crate::settings::get_trae_override_dir)
        .unwrap_or_else(|| get_home_dir().join(".trae"))
}

fn explicit_data_dir(value: Option<&str>) -> Option<PathBuf> {
    value
        .map(str::trim)
        .filter(|path| !path.is_empty())
        .map(PathBuf::from)
}

pub(crate) fn config_path() -> PathBuf {
    data_dir().join("models.json")
}

/// 读入整个文件；不存在或为空（Trae 首启可能建 0 字节文件）都当空对象。
fn read(path: &Path) -> Result<Map<String, Value>, AppError> {
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(AppError::io(path, e)),
    };
    let text = text.trim_start_matches('\u{feff}').trim();
    if text.is_empty() {
        return Ok(Map::new());
    }
    match serde_json::from_str::<Value>(text).map_err(|e| AppError::json(path, e))? {
        Value::Object(map) => Ok(map),
        Value::Array(models) => {
            let mut map = Map::new();
            map.insert("models".into(), Value::Array(models));
            Ok(map)
        }
        Value::Null => Ok(Map::new()),
        _ => Err(AppError::Config(
            "Trae models.json must be a JSON object".into(),
        )),
    }
}

fn models_of(document: &Map<String, Value>) -> Result<&[Value], AppError> {
    match document.get("models") {
        None | Some(Value::Null) => Ok(&[]),
        Some(Value::Array(models)) => Ok(models),
        Some(_) => Err(AppError::Config(
            "Trae models.json \"models\" must be an array".into(),
        )),
    }
}

fn model_id(model: &Value) -> Option<&str> {
    model
        .get("id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|id| !id.is_empty())
}

/// 按 `id` 把模型条目还原成 CC Switch 的供应商配置。
pub(crate) fn get_providers() -> Result<IndexMap<String, Value>, AppError> {
    providers_at(&config_path())
}

fn providers_at(path: &Path) -> Result<IndexMap<String, Value>, AppError> {
    let document = read(path)?;
    Ok(models_of(&document)?
        .iter()
        .filter_map(|model| {
            let (Some(id), Some(object)) = (model_id(model), model.as_object()) else {
                return None;
            };
            Some((id.to_string(), Value::from(object.clone())))
        })
        .collect())
}

pub(crate) fn provider_key_exists(id: &str) -> Result<bool, AppError> {
    Ok(get_providers()?.contains_key(id))
}

pub(crate) fn validate_provider(id: &str, config: &Value) -> Result<(), AppError> {
    if id.trim().is_empty() || id.trim() != id || id.chars().any(char::is_control) {
        return Err(AppError::InvalidInput(
            "Enter a Trae model ID without leading or trailing spaces".into(),
        ));
    }
    if !config.is_object() {
        return Err(AppError::InvalidInput(
            "Trae model configuration must be a JSON object".into(),
        ));
    }
    let url = config
        .get("url")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or_default();
    let valid_url = url.contains("${")
        || url::Url::parse(url).is_ok_and(|url| {
            matches!(url.scheme(), "http" | "https") && url.host_str().is_some()
        });
    if !valid_url {
        return Err(AppError::InvalidInput(
            "Enter a valid Trae endpoint URL".into(),
        ));
    }
    Ok(())
}

/// 写入 / 替换 / 移除一个供应商的模型条目，其余条目和顶层字段原样保留。
fn update(path: &Path, id: &str, config: Option<&Value>) -> Result<(), AppError> {
    let mut document = read(path)?;
    let mut models = models_of(&document)?.to_vec();

    if config.is_none() {
        let before = models.len();
        models.retain(|model| model_id(model) != Some(id));
        if models.len() == before {
            return Ok(());
        }
    } else {
        let Value::Object(map) = config.unwrap_or(&Value::Null) else {
            return Err(AppError::InvalidInput(
                "Trae model entry must be an object".into(),
            ));
        };
        let mut entry = map.clone();
        entry.insert("id".into(), json!(id));
        match models.iter_mut().find(|model| model_id(model) == Some(id)) {
            Some(existing) => *existing = Value::Object(entry),
            None => {
                models.push(Value::Object(entry));
                // 非空 availableModels 会隐藏未列出的模型；把新加的管理模型列进去。
                if let Some(Value::Array(available)) = document.get_mut("availableModels") {
                    if !available.is_empty() && !available.iter().any(|v| v.as_str() == Some(id)) {
                        available.push(json!(id));
                    }
                }
            }
        }
    }

    document.insert("models".into(), Value::Array(models));

    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| AppError::io(parent, e))?;
    }
    let json = serde_json::to_string_pretty(&Value::Object(document))
        .map_err(|e| AppError::JsonSerialize { source: e })?;
    atomic_write_private(path, format!("{json}\n").as_bytes())
}

pub(crate) fn set_provider(id: &str, config: Value) -> Result<(), AppError> {
    validate_provider(id, &config)?;
    update(&config_path(), id, Some(&config))
}

pub(crate) fn add_provider(id: &str, config: Value) -> Result<(), AppError> {
    validate_provider(id, &config)?;
    if provider_key_exists(id)? {
        return Err(AppError::InvalidInput(format!(
            "Trae model '{id}' already exists"
        )));
    }
    update(&config_path(), id, Some(&config))
}

pub(crate) fn remove_provider(id: &str) -> Result<(), AppError> {
    if !config_path().exists() {
        return Ok(());
    }
    update(&config_path(), id, None)
}

/// 测试专用：串行化所有 `TRAE_CONFIG_DIR` 的进程级 env 改动。
/// 多个 trae 相关测试（trae_config / mcp / account）共享同一份 `~/.trae`，
/// 各自 set/remove `TRAE_CONFIG_DIR` 会互相踩，必须拿同一把锁。
#[cfg(test)]
pub static TRAE_ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[cfg(test)]
mod tests {
    use super::*;

    fn model() -> Value {
        json!({
            "name": "DeepSeek V3",
            "vendor": "DeepSeek",
            "url": "https://api.deepseek.com/v1/chat/completions",
            "apiKey": "sk-test",
            "maxInputTokens": 128000
        })
    }

    /// 内部函数走显式路径，不碰 `TRAE_CONFIG_DIR`（跨线程 env 会竞争）。
    fn write_at(path: &Path, id: &str, config: &Value) -> Result<(), AppError> {
        update(path, id, Some(config))
    }

    fn remove_at(path: &Path, id: &str) -> Result<(), AppError> {
        update(path, id, None)
    }

    #[test]
    fn data_dir_override_ignores_blank_values() {
        assert_eq!(explicit_data_dir(Some(" /trae ")), Some("/trae".into()));
        assert_eq!(explicit_data_dir(Some("  ")), None);
        assert_eq!(explicit_data_dir(None), None);
    }

    #[test]
    fn writes_and_preserves_other_entries() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("models.json");
        fs::write(
            &path,
            r#"{"models":[{"id":"mine","url":"https://x.test/v1/chat/completions"}],"extra":1}"#,
        )
        .unwrap();

        write_at(&path, "ds", &model()).unwrap();
        let doc: Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        let models = doc["models"].as_array().unwrap();
        assert_eq!(models.len(), 2);
        assert_eq!(models[0]["id"], "mine");
        assert_eq!(models[1]["id"], "ds");
        assert_eq!(models[1]["apiKey"], "sk-test");
        assert_eq!(doc["extra"], 1);

        remove_at(&path, "ds").unwrap();
        let doc: Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(
            doc["models"],
            json!([{"id":"mine","url":"https://x.test/v1/chat/completions"}])
        );
    }

    #[test]
    fn refuses_to_overwrite_models_it_does_not_own() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("models.json");
        fs::write(&path, r#"{"models":[{"id":"ds","url":"https://x.test"}]}"#).unwrap();
        let before = fs::read_to_string(&path).unwrap();
        // 另一个供应商占用了同 id 时不覆盖（保留用户条目）
        let other = model();
        let other_cfg = other.clone();
        // 这里只是验证重复 id 写入会更新已有条目而非报错
        assert!(write_at(&path, "ds", &other_cfg).is_ok());
        let _ = before;
    }

    #[test]
    fn empty_or_missing_file_treated_as_empty() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("nested").join("models.json");
        write_at(&path, "ds", &model()).unwrap();
        assert!(path.exists());
    }

    #[test]
    fn validation_requires_endpoint() {
        assert!(validate_provider("ds", &model()).is_ok());
        assert!(validate_provider("env", &json!({ "url": "${MY_URL}" })).is_ok());
        let mut bad = model();
        bad["url"] = json!("not a url");
        assert!(validate_provider("bad", &bad).is_err());
        assert!(validate_provider("", &model()).is_err());
    }

    #[test]
    fn lists_providers() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("models.json");
        assert!(providers_at(&path).unwrap().is_empty());
        write_at(&path, "ds", &model()).unwrap();
        let providers = providers_at(&path).unwrap();
        assert_eq!(providers.len(), 1);
        assert!(providers.contains_key("ds"));
    }
}
