//! OpenClaw 配置文件读写模块
//!
//! 处理 `~/.openclaw/openclaw.json` 配置文件的读写操作（JSON5 格式）。
//! OpenClaw 使用累加式供应商管理，所有供应商配置共存于同一配置文件中。

use crate::config::{atomic_write, get_app_config_dir};
use crate::error::AppError;
use crate::jsonc_document::{json5_key_name, parse_round_trip};
use crate::settings::{effective_backup_retain_count, get_override_dir};
use chrono::Local;
use indexmap::IndexMap;
use json_five::rt::parser::{
    from_str as rt_from_str, JSONKeyValuePair as RtJSONKeyValuePair,
    JSONObjectContext as RtJSONObjectContext, JSONText as RtJSONText, JSONValue as RtJSONValue,
    KeyValuePairContext as RtKeyValuePairContext,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

const OPENCLAW_DEFAULT_SOURCE: &str = r#"{
  "models": {
    "mode": "merge",
    "providers": {}
  }
}
"#;
const LEGACY_EMPTY_MODELS: &str = "{\n    mode: 'merge',\n    providers: {},\n  }";
const OPENCLAW_TOOLS_PROFILES: &[&str] = &["minimal", "coding", "messaging", "full"];

// ============================================================================
// Path Functions
// ============================================================================

/// 获取 OpenClaw 配置目录
///
/// 默认路径: `~/.openclaw/`
/// 可通过 settings.openclaw_config_dir 覆盖
pub fn get_openclaw_dir() -> PathBuf {
    if let Some(override_dir) = get_override_dir(&crate::app_config::AppType::OpenClaw) {
        return override_dir;
    }

    crate::config::get_home_dir().join(".openclaw")
}

/// 获取 OpenClaw 配置文件路径
///
/// 返回 `~/.openclaw/openclaw.json`
pub fn get_openclaw_config_path() -> PathBuf {
    get_openclaw_dir().join("openclaw.json")
}

fn default_openclaw_config_value() -> Value {
    json!({
        "models": {
            "mode": "merge",
            "providers": {}
        }
    })
}

fn openclaw_write_lock() -> &'static Mutex<()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
}

// ============================================================================
// Type Definitions
// ============================================================================

/// OpenClaw 健康检查警告
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct OpenClawHealthWarning {
    pub code: String,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
}

/// OpenClaw 写入结果
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct OpenClawWriteOutcome {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub backup_path: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<OpenClawHealthWarning>,
}

/// OpenClaw 供应商配置（对应 models.providers 中的条目）
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenClawProviderConfig {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub base_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub api_key: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub api: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub models: Vec<OpenClawModelEntry>,
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub headers: HashMap<String, String>,
    #[serde(flatten)]
    pub extra: HashMap<String, Value>,
}

/// OpenClaw 模型条目
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenClawModelEntry {
    pub id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub alias: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cost: Option<OpenClawModelCost>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub context_window: Option<u32>,
    #[serde(flatten)]
    pub extra: HashMap<String, Value>,
}

/// OpenClaw 模型成本配置
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OpenClawModelCost {
    pub input: f64,
    pub output: f64,
    #[serde(flatten)]
    pub extra: HashMap<String, Value>,
}

/// OpenClaw 默认模型配置（agents.defaults.model）
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OpenClawDefaultModel {
    pub primary: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fallbacks: Vec<String>,
    #[serde(flatten)]
    pub extra: HashMap<String, Value>,
}

/// OpenClaw 模型目录条目（agents.defaults.models 中的值）
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OpenClawModelCatalogEntry {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub alias: Option<String>,
    #[serde(flatten)]
    pub extra: HashMap<String, Value>,
}

/// OpenClaw agents.defaults 配置
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OpenClawAgentsDefaults {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<OpenClawDefaultModel>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub models: Option<HashMap<String, OpenClawModelCatalogEntry>>,
    #[serde(flatten)]
    pub extra: HashMap<String, Value>,
}

/// OpenClaw env 配置（openclaw.json 的 env 节点）
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OpenClawEnvConfig {
    #[serde(flatten)]
    pub vars: HashMap<String, Value>,
}

/// OpenClaw tools 配置（openclaw.json 的 tools 节点）
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OpenClawToolsConfig {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub profile: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub allow: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub deny: Vec<String>,
    #[serde(flatten)]
    pub extra: HashMap<String, Value>,
}

// ============================================================================
// Core Read/Write Functions
// ============================================================================

/// 读取 OpenClaw 配置文件
///
/// 支持 JSON5 格式，返回完整的配置 JSON 对象
pub fn read_openclaw_config() -> Result<Value, AppError> {
    let path = get_openclaw_config_path();
    if !path.exists() {
        return Ok(default_openclaw_config_value());
    }

    let content = fs::read_to_string(&path).map_err(|e| AppError::io(&path, e))?;
    json5::from_str(&content)
        .map_err(|e| AppError::Config(format!("Failed to parse OpenClaw config as JSON5: {e}")))
}

/// 对现有 OpenClaw 配置做健康检查。
///
/// 解析失败时返回单条 parse 警告，不抛出错误。
pub fn scan_openclaw_config_health() -> Result<Vec<OpenClawHealthWarning>, AppError> {
    let path = get_openclaw_config_path();
    if !path.exists() {
        return Ok(Vec::new());
    }

    let content = fs::read_to_string(&path).map_err(|e| AppError::io(&path, e))?;
    match json5::from_str::<Value>(&content) {
        Ok(config) => Ok(scan_openclaw_health_from_value(&config)),
        Err(err) => Ok(vec![OpenClawHealthWarning {
            code: "config_parse_failed".to_string(),
            message: format!("OpenClaw config could not be parsed as JSON5: {err}"),
            path: Some(path.display().to_string()),
        }]),
    }
}

struct OpenClawConfigDocument {
    path: PathBuf,
    original_source: Option<String>,
    text: RtJSONText,
}

impl OpenClawConfigDocument {
    fn load() -> Result<Self, AppError> {
        let path = get_openclaw_config_path();
        let original_source = if path.exists() {
            Some(fs::read_to_string(&path).map_err(|e| AppError::io(&path, e))?)
        } else {
            None
        };

        let source = original_source
            .clone()
            .unwrap_or_else(|| OPENCLAW_DEFAULT_SOURCE.to_string());
        // `parse_round_trip` repairs the comment spans json-five 0.3.1 reports;
        // `rt_from_str` alone drops the `/` that closes every block comment.
        let text = parse_round_trip(&source).map_err(|e| {
            AppError::Config(format!(
                "Failed to parse OpenClaw config as round-trip JSON5 document: {e}"
            ))
        })?;

        Ok(Self {
            path,
            original_source,
            text,
        })
    }

    fn set_root_section(&mut self, key: &str, value: &Value) -> Result<(), AppError> {
        let RtJSONValue::JSONObject {
            key_value_pairs,
            context,
        } = &mut self.text.value
        else {
            return Err(AppError::Config(
                "OpenClaw config root must be a JSON5 object".to_string(),
            ));
        };

        if key_value_pairs.is_empty()
            && context
                .as_ref()
                .map(|ctx| ctx.wsc.0.is_empty())
                .unwrap_or(true)
        {
            *context = Some(RtJSONObjectContext {
                wsc: ("\n  ".to_string(),),
            });
        }

        let leading_ws = context
            .as_ref()
            .map(|ctx| ctx.wsc.0.clone())
            .unwrap_or_default();
        let entry_separator_ws = derive_entry_separator(&leading_ws);
        let child_indent = crate::jsonc_document::extract_trailing_indent(&leading_ws);
        let new_value = value_to_rt_value(value, &child_indent)?;

        // Earlier releases wrote bare root keys and a trailing comma even in .json files.
        for pair in key_value_pairs.iter_mut() {
            let name = json5_key_name(&pair.key)?;
            // Only replace the exact old seed. User-edited JSON5 may contain comments.
            if key != "models" && name == "models" && pair.value.to_string() == LEGACY_EMPTY_MODELS
            {
                pair.value =
                    value_to_rt_value(&default_openclaw_config_value()["models"], &child_indent)?;
            }
            pair.key = make_json5_key(&name);
        }
        let quoted_key = make_json5_key(key);
        if let Some(existing) = key_value_pairs
            .iter_mut()
            .find(|pair| pair.key == quoted_key)
        {
            existing.value = new_value;
            if let Some(last) = key_value_pairs.last_mut() {
                let ctx = ensure_kvp_context(last);
                if let Some(ws) = ctx.wsc.3.take_if(|ws| ws.trim().is_empty()) {
                    ctx.wsc.2.push_str(&ws);
                }
            }
            return Ok(());
        }

        let new_pair = if let Some(last_pair) = key_value_pairs.last_mut() {
            let last_ctx = ensure_kvp_context(last_pair);
            let closing_ws = if let Some(after_comma) = last_ctx.wsc.3.clone() {
                last_ctx.wsc.3 = Some(entry_separator_ws.clone());
                after_comma
            } else {
                let closing_ws = std::mem::take(&mut last_ctx.wsc.2);
                last_ctx.wsc.3 = Some(entry_separator_ws.clone());
                closing_ws
            };

            make_root_pair(quoted_key, new_value, closing_ws)
        } else {
            make_root_pair(
                quoted_key,
                new_value,
                derive_closing_ws_from_separator(&leading_ws),
            )
        };

        key_value_pairs.push(new_pair);
        Ok(())
    }

    fn save(self) -> Result<OpenClawWriteOutcome, AppError> {
        let _guard = crate::sync_utils::lock_file_operation(openclaw_write_lock());

        let current_source = if self.path.exists() {
            Some(fs::read_to_string(&self.path).map_err(|e| AppError::io(&self.path, e))?)
        } else {
            None
        };

        if current_source != self.original_source {
            return Err(AppError::Config(
                "OpenClaw config changed on disk. Please reload and try again.".to_string(),
            ));
        }

        let next_source = self.text.to_string();
        // Validate before the backup and the write, so a bad result never reaches disk.
        let next_value: Value = json5::from_str(&next_source).map_err(|e| {
            AppError::Config(format!("Refusing to write invalid OpenClaw config: {e}"))
        })?;
        let warnings = scan_openclaw_health_from_value(&next_value);

        if current_source.as_deref() == Some(next_source.as_str()) {
            return Ok(OpenClawWriteOutcome {
                backup_path: None,
                warnings,
            });
        }

        let backup_path = current_source
            .as_ref()
            .map(|source| create_openclaw_backup(source))
            .transpose()?
            .map(|path| path.display().to_string());

        atomic_write(&self.path, next_source.as_bytes())?;

        log::debug!("OpenClaw config written to {:?}", self.path);
        Ok(OpenClawWriteOutcome {
            backup_path,
            warnings,
        })
    }
}

fn write_root_section(section: &str, value: &Value) -> Result<OpenClawWriteOutcome, AppError> {
    let mut document = OpenClawConfigDocument::load()?;
    document.set_root_section(section, value)?;
    document.save()
}

fn create_openclaw_backup(source: &str) -> Result<PathBuf, AppError> {
    let backup_dir = get_app_config_dir().join("backups").join("openclaw");
    fs::create_dir_all(&backup_dir).map_err(|e| AppError::io(&backup_dir, e))?;

    let base_id = format!("openclaw_{}", Local::now().format("%Y%m%d_%H%M%S"));
    let mut filename = format!("{base_id}.json5");
    let mut backup_path = backup_dir.join(&filename);
    let mut counter = 1;

    while backup_path.exists() {
        filename = format!("{base_id}_{counter}.json5");
        backup_path = backup_dir.join(&filename);
        counter += 1;
    }

    atomic_write(&backup_path, source.as_bytes())?;
    cleanup_openclaw_backups(&backup_dir)?;
    Ok(backup_path)
}

fn cleanup_openclaw_backups(dir: &Path) -> Result<(), AppError> {
    let retain = effective_backup_retain_count();
    let mut entries = fs::read_dir(dir)
        .map_err(|e| AppError::io(dir, e))?
        .filter_map(|entry| entry.ok())
        .filter(|entry| {
            entry
                .path()
                .extension()
                .map(|ext| ext == "json5" || ext == "json")
                .unwrap_or(false)
        })
        .collect::<Vec<_>>();

    if entries.len() <= retain {
        return Ok(());
    }

    entries.sort_by_key(|entry| entry.metadata().and_then(|m| m.modified()).ok());
    let remove_count = entries.len().saturating_sub(retain);
    for entry in entries.into_iter().take(remove_count) {
        if let Err(err) = fs::remove_file(entry.path()) {
            log::warn!(
                "Failed to remove old OpenClaw config backup {}: {err}",
                entry.path().display()
            );
        }
    }

    Ok(())
}

fn ensure_object(value: &mut Value) -> &mut Map<String, Value> {
    if !value.is_object() {
        *value = Value::Object(Map::new());
    }
    value
        .as_object_mut()
        .expect("value should be object after normalization")
}

fn ensure_kvp_context(pair: &mut RtJSONKeyValuePair) -> &mut RtKeyValuePairContext {
    pair.context.get_or_insert_with(|| RtKeyValuePairContext {
        wsc: (String::new(), " ".to_string(), String::new(), None),
    })
}

fn derive_closing_ws_from_separator(separator_ws: &str) -> String {
    let Some((prefix, _)) = separator_ws.rsplit_once('\n') else {
        return String::new();
    };
    // `separator_ws` may hold comments; they stay where they are, so only the
    // line ending and the indent are reused here.
    let line_ending = if prefix.ends_with('\r') { "\r\n" } else { "\n" };
    let indent = crate::jsonc_document::extract_trailing_indent(separator_ws);

    let reduced_indent = if indent.ends_with('\t') {
        &indent[..indent.len().saturating_sub(1)]
    } else if indent.ends_with("  ") {
        &indent[..indent.len().saturating_sub(2)]
    } else if indent.ends_with(' ') {
        &indent[..indent.len().saturating_sub(1)]
    } else {
        &indent
    };

    format!("{line_ending}{reduced_indent}")
}

fn derive_entry_separator(leading_ws: &str) -> String {
    if leading_ws.is_empty() {
        return String::new();
    }

    if leading_ws.contains('\n') {
        return format!(
            "\n{}",
            crate::jsonc_document::extract_trailing_indent(leading_ws)
        );
    }

    String::new()
}

fn value_to_rt_value(value: &Value, parent_indent: &str) -> Result<RtJSONValue, AppError> {
    // `json-five` 0.3.1 can panic when pretty-printing nested empty maps/arrays.
    // Serialize with `serde_json` instead; the resulting JSON is valid JSON5 and
    // can still be parsed back into the round-trip AST we use for insertion.
    let source = serde_json::to_string_pretty(value)
        .map_err(|e| AppError::Config(format!("Failed to serialize JSON section: {e}")))?;

    let adjusted = reindent_json5_block(&source, parent_indent);
    let text = rt_from_str(&adjusted).map_err(|e| {
        AppError::Config(format!(
            "Failed to parse generated JSON5 section: {}",
            e.message
        ))
    })?;
    Ok(text.value)
}

fn reindent_json5_block(source: &str, parent_indent: &str) -> String {
    source.replace('\n', &format!("\n{parent_indent}"))
}

fn make_root_pair(key: RtJSONValue, value: RtJSONValue, closing_ws: String) -> RtJSONKeyValuePair {
    RtJSONKeyValuePair {
        key,
        value,
        context: Some(RtKeyValuePairContext {
            wsc: (String::new(), " ".to_string(), closing_ws, None),
        }),
    }
}

fn make_json5_key(key: &str) -> RtJSONValue {
    // The round-trip AST stores escaped contents without the surrounding quotes.
    let quoted = json!(key).to_string();
    RtJSONValue::DoubleQuotedString(quoted[1..quoted.len() - 1].to_string())
}

fn warning(code: &str, message: impl Into<String>, path: Option<&str>) -> OpenClawHealthWarning {
    OpenClawHealthWarning {
        code: code.to_string(),
        message: message.into(),
        path: path.map(|value| value.to_string()),
    }
}

fn scan_openclaw_health_from_value(config: &Value) -> Vec<OpenClawHealthWarning> {
    let mut warnings = Vec::new();

    if let Some(profile) = config
        .get("tools")
        .and_then(|tools| tools.get("profile"))
        .and_then(Value::as_str)
    {
        if !OPENCLAW_TOOLS_PROFILES.contains(&profile) {
            warnings.push(warning(
                "invalid_tools_profile",
                format!("tools.profile uses unsupported value '{profile}'."),
                Some("tools.profile"),
            ));
        }
    }

    if config
        .get("agents")
        .and_then(|agents| agents.get("defaults"))
        .and_then(|defaults| defaults.get("timeout"))
        .is_some()
    {
        warnings.push(warning(
            "legacy_agents_timeout",
            "agents.defaults.timeout is deprecated; use agents.defaults.timeoutSeconds.",
            Some("agents.defaults.timeout"),
        ));
    }

    if config.pointer("/agents/defaults/contextTokens").is_some() {
        warnings.push(warning(
            "legacy_agents_context_tokens",
            "agents.defaults.contextTokens is no longer accepted by OpenClaw.",
            Some("agents.defaults.contextTokens"),
        ));
    }

    if let Some(value) = config.get("env").and_then(|env| env.get("vars")) {
        if !value.is_object() {
            warnings.push(warning(
                "stringified_env_vars",
                "env.vars should be an object. The current value looks stringified or malformed.",
                Some("env.vars"),
            ));
        }
    }

    if let Some(value) = config.get("env").and_then(|env| env.get("shellEnv")) {
        if !value.is_object() {
            warnings.push(warning(
                "stringified_env_shell_env",
                "env.shellEnv should be an object. The current value looks stringified or malformed.",
                Some("env.shellEnv"),
            ));
        }
    }

    warnings
}

/// `agents.defaults` 是严格校验的：多一个不认识的键，运行中的网关就跳过之后的每次修改，
/// `openclaw` 命令行也直接报错。`contextTokens` 是旧版 Agents 面板写进去的。
fn remove_legacy_agents_defaults(defaults_value: &mut Value) {
    if let Some(defaults_obj) = defaults_value.as_object_mut() {
        defaults_obj.remove("timeout");
        defaults_obj.remove("contextTokens");
    }
}

// ============================================================================
// Provider Functions (Untyped - for raw JSON operations)
// ============================================================================

/// 获取所有供应商配置（原始 JSON）
///
/// 从 `models.providers` 读取
pub fn get_providers() -> Result<Map<String, Value>, AppError> {
    let config = read_openclaw_config()?;
    Ok(config
        .get("models")
        .and_then(|m| m.get("providers"))
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default())
}

/// 获取单个供应商配置（原始 JSON）
pub fn get_provider(id: &str) -> Result<Option<Value>, AppError> {
    Ok(get_providers()?.get(id).cloned())
}

/// 供应商条目里的模型引用（`<供应商>/<模型>`）。
fn model_refs(id: &str, provider_config: &Value) -> Vec<String> {
    provider_config
        .get("models")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|model| model.get("id").and_then(Value::as_str))
        .map(|model| format!("{id}/{model}"))
        .collect()
}

/// 把这次新写进配置的模型补进 `agents.defaults.modelPolicy.allow`，返回要写回的 `agents`；
/// 不用改时是 `None`。
///
/// OpenClaw 第一次写配置时，会把当时 `agents.defaults.models` 里的模型抄成这份白名单
/// （2026.12.16 实测），之后新加的模型就选不了。名单没写或为空表示不限制，不能替用户建；
/// 供应商里原来就有、却不在名单上的模型，可能是用户自己去掉的，也不补。
fn agents_allowing_new_models(
    full_config: &Value,
    id: &str,
    provider_config: &Value,
) -> Option<Value> {
    const ALLOW: &str = "/agents/defaults/modelPolicy/allow";
    let allow = full_config
        .pointer(ALLOW)?
        .as_array()
        .filter(|allow| !allow.is_empty())?;
    let allowed = |model: &str| {
        allow.iter().filter_map(Value::as_str).any(|entry| {
            entry == model
                || entry
                    .strip_suffix('*')
                    .is_some_and(|prefix| model.starts_with(prefix))
        })
    };
    let before = full_config
        .get("models")
        .and_then(|models| models.get("providers"))
        .and_then(|providers| providers.get(id))
        .map(|existing| model_refs(id, existing))
        .unwrap_or_default();
    let added: Vec<Value> = model_refs(id, provider_config)
        .into_iter()
        .filter(|model| !before.contains(model) && !allowed(model))
        .map(Value::String)
        .collect();
    if added.is_empty() {
        return None;
    }
    let mut agents = full_config.get("agents")?.clone();
    agents
        .pointer_mut(ALLOW.strip_prefix("/agents")?)?
        .as_array_mut()?
        .extend(added);
    Some(agents)
}

/// 设置供应商配置（原始 JSON）
///
/// 写入到 `models.providers`；配置里有模型白名单时，新模型一并加进去。
pub fn set_provider(id: &str, provider_config: Value) -> Result<OpenClawWriteOutcome, AppError> {
    let mut full_config = read_openclaw_config()?;
    let agents = agents_allowing_new_models(&full_config, id, &provider_config);
    let root = ensure_object(&mut full_config);
    let models = root.entry("models".to_string()).or_insert_with(|| {
        json!({
            "mode": "merge",
            "providers": {}
        })
    });
    let providers = ensure_object(models)
        .entry("providers".to_string())
        .or_insert_with(|| Value::Object(Map::new()));
    ensure_object(providers).insert(id.to_string(), provider_config);

    let models_value = root.get("models").cloned().unwrap_or_else(|| {
        json!({
            "mode": "merge",
            "providers": {}
        })
    });
    let mut document = OpenClawConfigDocument::load()?;
    document.set_root_section("models", &models_value)?;
    if let Some(agents) = agents {
        document.set_root_section("agents", &agents)?;
    }
    document.save()
}

/// 删除供应商配置
pub fn remove_provider(id: &str) -> Result<OpenClawWriteOutcome, AppError> {
    let mut config = read_openclaw_config()?;
    let mut removed = false;

    if let Some(providers) = config
        .get_mut("models")
        .and_then(|models| models.get_mut("providers"))
        .and_then(Value::as_object_mut)
    {
        removed = providers.remove(id).is_some();
    }

    if !removed {
        return Ok(OpenClawWriteOutcome::default());
    }

    let models_value = config.get("models").cloned().unwrap_or_else(|| {
        json!({
            "mode": "merge",
            "providers": {}
        })
    });
    write_root_section("models", &models_value)
}

// ============================================================================
// Provider Functions (Typed)
// ============================================================================

/// 获取所有供应商配置（类型化）
pub fn get_typed_providers() -> Result<IndexMap<String, OpenClawProviderConfig>, AppError> {
    let providers = get_providers()?;
    let mut result = IndexMap::new();

    for (id, value) in providers {
        match serde_json::from_value::<OpenClawProviderConfig>(value.clone()) {
            Ok(config) => {
                result.insert(id, config);
            }
            Err(e) => {
                log::warn!("Failed to parse OpenClaw provider '{id}': {e}");
            }
        }
    }

    Ok(result)
}

/// 设置供应商配置（类型化）
pub fn set_typed_provider(
    id: &str,
    config: &OpenClawProviderConfig,
) -> Result<OpenClawWriteOutcome, AppError> {
    let value = serde_json::to_value(config).map_err(|e| AppError::JsonSerialize { source: e })?;
    set_provider(id, value)
}

// ============================================================================
// Agents Configuration Functions
// ============================================================================

/// 读取默认模型配置（agents.defaults.model）
pub fn get_default_model() -> Result<Option<OpenClawDefaultModel>, AppError> {
    let config = read_openclaw_config()?;

    let Some(model_value) = config
        .get("agents")
        .and_then(|a| a.get("defaults"))
        .and_then(|d| d.get("model"))
    else {
        return Ok(None);
    };

    let model = serde_json::from_value(model_value.clone())
        .map_err(|e| AppError::Config(format!("Failed to parse agents.defaults.model: {e}")))?;
    Ok(Some(model))
}

/// 设置默认模型配置（agents.defaults.model）
pub fn set_default_model(model: &OpenClawDefaultModel) -> Result<OpenClawWriteOutcome, AppError> {
    let mut config = read_openclaw_config()?;
    let root = ensure_object(&mut config);
    let agents = root
        .entry("agents".to_string())
        .or_insert_with(|| Value::Object(Map::new()));
    let defaults = ensure_object(agents)
        .entry("defaults".to_string())
        .or_insert_with(|| Value::Object(Map::new()));

    let model_value =
        serde_json::to_value(model).map_err(|e| AppError::JsonSerialize { source: e })?;
    ensure_object(defaults).insert("model".to_string(), model_value);

    let agents_value = root
        .get("agents")
        .cloned()
        .unwrap_or_else(|| Value::Object(Map::new()));
    write_root_section("agents", &agents_value)
}

/// 读取模型目录（agents.defaults.models）：别名和每模型设置，不限制能选哪些模型
pub fn get_model_catalog() -> Result<Option<HashMap<String, OpenClawModelCatalogEntry>>, AppError> {
    let config = read_openclaw_config()?;

    let Some(models_value) = config
        .get("agents")
        .and_then(|a| a.get("defaults"))
        .and_then(|d| d.get("models"))
    else {
        return Ok(None);
    };

    let catalog = serde_json::from_value(models_value.clone())
        .map_err(|e| AppError::Config(format!("Failed to parse agents.defaults.models: {e}")))?;
    Ok(Some(catalog))
}

/// 设置模型目录（agents.defaults.models）
pub fn set_model_catalog(
    catalog: &HashMap<String, OpenClawModelCatalogEntry>,
) -> Result<OpenClawWriteOutcome, AppError> {
    let mut config = read_openclaw_config()?;
    let root = ensure_object(&mut config);
    let agents = root
        .entry("agents".to_string())
        .or_insert_with(|| Value::Object(Map::new()));
    let defaults = ensure_object(agents)
        .entry("defaults".to_string())
        .or_insert_with(|| Value::Object(Map::new()));

    let catalog_value =
        serde_json::to_value(catalog).map_err(|e| AppError::JsonSerialize { source: e })?;
    ensure_object(defaults).insert("models".to_string(), catalog_value);

    let agents_value = root
        .get("agents")
        .cloned()
        .unwrap_or_else(|| Value::Object(Map::new()));
    write_root_section("agents", &agents_value)
}

// ============================================================================
// Full Agents Defaults Functions
// ============================================================================

/// Read the full agents.defaults config
pub fn get_agents_defaults() -> Result<Option<OpenClawAgentsDefaults>, AppError> {
    let config = read_openclaw_config()?;

    let Some(defaults_value) = config.get("agents").and_then(|a| a.get("defaults")) else {
        return Ok(None);
    };

    let defaults = serde_json::from_value(defaults_value.clone())
        .map_err(|e| AppError::Config(format!("Failed to parse agents.defaults: {e}")))?;
    Ok(Some(defaults))
}

/// Write the full agents.defaults config
pub fn set_agents_defaults(
    defaults: &OpenClawAgentsDefaults,
) -> Result<OpenClawWriteOutcome, AppError> {
    let mut config = read_openclaw_config()?;
    let root = ensure_object(&mut config);
    let agents = root
        .entry("agents".to_string())
        .or_insert_with(|| Value::Object(Map::new()));

    let mut defaults_value =
        serde_json::to_value(defaults).map_err(|e| AppError::JsonSerialize { source: e })?;
    remove_legacy_agents_defaults(&mut defaults_value);
    ensure_object(agents).insert("defaults".to_string(), defaults_value);

    let agents_value = root
        .get("agents")
        .cloned()
        .unwrap_or_else(|| Value::Object(Map::new()));
    write_root_section("agents", &agents_value)
}

// ============================================================================
// Env Configuration
// ============================================================================

/// Read the env config section
pub fn get_env_config() -> Result<OpenClawEnvConfig, AppError> {
    let config = read_openclaw_config()?;

    let Some(env_value) = config.get("env") else {
        return Ok(OpenClawEnvConfig {
            vars: HashMap::new(),
        });
    };

    serde_json::from_value(env_value.clone())
        .map_err(|e| AppError::Config(format!("Failed to parse env config: {e}")))
}

/// Write the env config section
pub fn set_env_config(env: &OpenClawEnvConfig) -> Result<OpenClawWriteOutcome, AppError> {
    let value = serde_json::to_value(env).map_err(|e| AppError::JsonSerialize { source: e })?;
    write_root_section("env", &value)
}

// ============================================================================
// Tools Configuration
// ============================================================================

/// Read the tools config section
pub fn get_tools_config() -> Result<OpenClawToolsConfig, AppError> {
    let config = read_openclaw_config()?;

    let Some(tools_value) = config.get("tools") else {
        return Ok(OpenClawToolsConfig {
            profile: None,
            allow: Vec::new(),
            deny: Vec::new(),
            extra: HashMap::new(),
        });
    };

    serde_json::from_value(tools_value.clone())
        .map_err(|e| AppError::Config(format!("Failed to parse tools config: {e}")))
}

/// Write the tools config section
pub fn set_tools_config(tools: &OpenClawToolsConfig) -> Result<OpenClawWriteOutcome, AppError> {
    let value = serde_json::to_value(tools).map_err(|e| AppError::JsonSerialize { source: e })?;
    write_root_section("tools", &value)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sync_utils::MutexExt;
    use serial_test::serial;
    use std::sync::{Mutex, OnceLock};

    fn test_guard() -> std::sync::MutexGuard<'static, ()> {
        static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
        LOCK.get_or_init(|| Mutex::new(())).lock_recover()
    }

    fn with_test_paths<T>(source: &str, test: impl FnOnce(&Path) -> T) -> T {
        let _guard = test_guard();
        let temp = tempfile::tempdir().unwrap();
        let openclaw_dir = temp.path().join(".openclaw");
        fs::create_dir_all(&openclaw_dir).unwrap();
        let config_path = openclaw_dir.join("openclaw.json");
        fs::write(&config_path, source).unwrap();
        let env = crate::test_support::EnvVars::new()
            .set("CC_SWITCH_TEST_HOME", temp.path())
            .set("HOME", temp.path());
        let result = test(&config_path);
        drop(env);
        result
    }

    #[test]
    fn scan_health_detects_known_openclaw_issues() {
        let config = json!({
            "tools": { "profile": "default" },
            "agents": { "defaults": { "timeout": 30, "contextTokens": 200000 } },
            "env": { "vars": "[object Object]", "shellEnv": "oops" }
        });

        let warnings = scan_openclaw_health_from_value(&config);
        let codes = warnings
            .into_iter()
            .map(|warning| warning.code)
            .collect::<Vec<_>>();
        assert!(codes.contains(&"invalid_tools_profile".to_string()));
        assert!(codes.contains(&"legacy_agents_timeout".to_string()));
        assert!(codes.contains(&"legacy_agents_context_tokens".to_string()));
        assert!(codes.contains(&"stringified_env_vars".to_string()));
        assert!(codes.contains(&"stringified_env_shell_env".to_string()));
    }

    #[test]
    #[serial]
    fn saving_agents_defaults_drops_keys_openclaw_rejects() {
        let source = r#"{
  agents: {
    defaults: { timeout: 30, contextTokens: 200000, workspace: '~/work' },
  },
}
"#;
        with_test_paths(source, |_| {
            let defaults = get_agents_defaults().unwrap().unwrap();
            let outcome = set_agents_defaults(&defaults).unwrap();
            assert!(outcome.warnings.is_empty());
            let config = read_openclaw_config().unwrap();
            assert_eq!(
                config.pointer("/agents/defaults"),
                Some(&json!({ "workspace": "~/work" }))
            );
        });
    }

    #[test]
    #[serial]
    fn new_models_join_an_existing_allowlist_only() {
        fn allow() -> Option<Value> {
            read_openclaw_config()
                .unwrap()
                .pointer("/agents/defaults/modelPolicy/allow")
                .cloned()
        }
        let card = |models: &[&str]| {
            let models: Vec<Value> = models.iter().map(|id| json!({ "id": id })).collect();
            json!({ "baseUrl": "https://example.com/v1", "models": models })
        };

        let source = r#"{
  // keep me
  models: { mode: 'merge', providers: { old: { models: [{ id: 'on' }, { id: 'off' }] } } },
  agents: { defaults: { modelPolicy: { allow: ['old/on', 'wild/*'] }, workspace: '~/w' } },
}
"#;
        with_test_paths(source, |path| {
            set_provider("new", card(&["a", "b"])).unwrap();
            assert_eq!(allow(), Some(json!(["old/on", "wild/*", "new/a", "new/b"])));
            // 通配符已经放行的不重复加；用户自己从名单里去掉的 old/off 不加回来
            set_provider("wild", card(&["x"])).unwrap();
            set_provider("old", card(&["on", "off", "added"])).unwrap();
            let expected = json!(["old/on", "wild/*", "new/a", "new/b", "old/added"]);
            assert_eq!(allow(), Some(expected));
            assert!(fs::read_to_string(path).unwrap().contains("// keep me"));
        });

        // 没有名单、名单为空都表示不限制：不能变成只许新模型
        with_test_paths("{ agents: { defaults: {} } }", |_| {
            set_provider("new", card(&["a"])).unwrap();
            assert_eq!(allow(), None);
        });
        with_test_paths(
            "{ agents: { defaults: { modelPolicy: { allow: [] } } } }",
            |_| {
                set_provider("new", card(&["a"])).unwrap();
                assert_eq!(allow(), Some(json!([])));
            },
        );
    }

    #[test]
    #[serial]
    fn default_model_write_preserves_top_level_comments() {
        let source = r#"{
  // top-level comment
  models: {
    mode: 'merge', // custom settings
    providers: {},
  },
}
"#;

        with_test_paths(source, |_| {
            let outcome = set_default_model(&OpenClawDefaultModel {
                primary: "provider/model".to_string(),
                fallbacks: Vec::new(),
                extra: HashMap::new(),
            })
            .unwrap();

            assert!(outcome.backup_path.is_some());

            let written = fs::read_to_string(get_openclaw_config_path()).unwrap();
            assert!(written.contains("// top-level comment"));
            assert!(written.contains("mode: 'merge', // custom settings"));
            assert!(written.contains("\"agents\": {"));
            assert!(written.contains("provider/model"));
        });
    }

    #[test]
    #[serial]
    fn new_config_and_appended_sections_are_strict_json() {
        with_test_paths("", |path| {
            fs::remove_file(path).unwrap();
            write_root_section("env", &json!({"TOKEN": "value"})).unwrap();
            let config: Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
            assert_eq!(config["models"]["mode"], "merge");
            assert_eq!(config["env"]["TOKEN"], "value");
        });
    }

    #[test]
    #[serial]
    fn provider_write_repairs_legacy_keys_and_trailing_comma() {
        let source = r#"{
  gateway: {},
  'a"b': true,
  models: { mode: 'merge', providers: {}, },
}
"#;
        with_test_paths(source, |path| {
            set_provider("demo", json!({"api": "openai-completions"})).unwrap();
            let config: Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
            assert_eq!(config["gateway"], json!({}));
            assert_eq!(config["a\"b"], true);
            assert_eq!(
                config["models"]["providers"]["demo"]["api"],
                "openai-completions"
            );
        });
    }

    #[test]
    #[serial]
    fn default_model_noop_write_skips_backup() {
        let source = r#"{
  models: {
    mode: 'merge',
    providers: {},
  },
}
"#;

        with_test_paths(source, |_| {
            let model = OpenClawDefaultModel {
                primary: "provider/model".to_string(),
                fallbacks: vec!["provider/fallback".to_string()],
                extra: HashMap::new(),
            };

            let first_outcome = set_default_model(&model).unwrap();
            assert!(first_outcome.backup_path.is_some());

            let first_written = fs::read_to_string(get_openclaw_config_path()).unwrap();
            let strict: Value = serde_json::from_str(&first_written).unwrap();
            assert_eq!(strict["models"], default_openclaw_config_value()["models"]);
            let backup_dir = get_app_config_dir().join("backups").join("openclaw");
            let backup_count = fs::read_dir(&backup_dir).unwrap().count();
            assert_eq!(backup_count, 1);

            let second_outcome = set_default_model(&model).unwrap();
            assert!(second_outcome.backup_path.is_none());

            let second_written = fs::read_to_string(get_openclaw_config_path()).unwrap();
            assert_eq!(second_written, first_written);
            assert_eq!(fs::read_dir(&backup_dir).unwrap().count(), backup_count);
        });
    }

    #[test]
    #[serial]
    fn save_detects_external_conflict() {
        let source = r#"{
  models: {
    mode: 'merge',
    providers: {},
  },
}
"#;

        with_test_paths(source, |config_path| {
            let mut document = OpenClawConfigDocument::load().unwrap();
            document
                .set_root_section("env", &json!({ "TOKEN": "value" }))
                .unwrap();

            fs::write(config_path, "{ changedExternally: true }\n").unwrap();
            let err = document.save().unwrap_err();
            assert!(err.to_string().contains("OpenClaw config changed on disk"));
        });
    }

    #[test]
    #[serial]
    fn remove_last_provider_writes_empty_providers_without_panic() {
        let source = r#"{
  models: {
    mode: 'merge',
    providers: {
      '1-copy': {
        api: 'anthropic-messages',
      },
    },
  },
}
"#;

        with_test_paths(source, |_| {
            let outcome = remove_provider("1-copy").unwrap();
            assert!(outcome.backup_path.is_some());

            let config = read_openclaw_config().unwrap();
            let providers = config
                .get("models")
                .and_then(|models| models.get("providers"))
                .and_then(Value::as_object)
                .cloned()
                .unwrap_or_default();

            assert!(providers.is_empty());

            let written = fs::read_to_string(get_openclaw_config_path()).unwrap();
            assert!(written.contains("\"providers\": {}"));
        });
    }

    #[test]
    #[serial]
    fn provider_write_keeps_block_comments_closed() {
        let source = r#"{
  /* my gateway */
  gateway: { port: 18789 /* default */ },
  /**
   * Model providers.
   */
  models: {
    mode: 'merge',
    providers: {},
  },
}
"#;

        with_test_paths(source, |_| {
            set_provider("demo", json!({ "api": "openai-completions" })).unwrap();

            let written = fs::read_to_string(get_openclaw_config_path()).unwrap();
            assert!(written.contains("  /* my gateway */\n"));
            assert!(written.contains("{ port: 18789 /* default */ },"));
            assert!(written.contains("  /**\n   * Model providers.\n   */\n"));

            let config = read_openclaw_config().unwrap();
            assert_eq!(config["gateway"]["port"], json!(18789));
            assert_eq!(
                config["models"]["providers"]["demo"]["api"],
                json!("openai-completions")
            );
        });
    }

    #[test]
    #[serial]
    fn root_write_keeps_comment_on_first_key_line_out_of_indent() {
        for source in [
            // 替换已有的键
            "{\n  /* x */ models: {}\n}\n",
            // 追加新键
            "{\n  /* x */ gateway: {}\n}\n",
            "{\n  /* x */ gateway: {},\n}\n",
            // 空对象里加第一个键
            "{\n  /* x */ }\n",
            "{\n  /* x */\n}\n",
            "{\n  // /* x */\n}\n",
            "{\r\n  /* x */ }\r\n",
        ] {
            with_test_paths(source, |path| {
                let result = set_provider("demo", json!({ "api": "openai-completions" }));

                let written = fs::read_to_string(path).unwrap();
                let config: Value = json5::from_str(&written)
                    .unwrap_or_else(|e| panic!("{source:?} became invalid: {e}\n{written}"));
                assert!(result.is_ok(), "{source:?}: {result:?}");
                assert_eq!(
                    config["models"]["providers"]["demo"]["api"],
                    json!("openai-completions")
                );
                assert_eq!(written.matches("/* x */").count(), 1, "{written}");
            });
        }
    }

    #[test]
    #[serial]
    fn save_refuses_invalid_output_before_touching_disk() {
        let source = "{\n  models: {},\n}\n";
        with_test_paths(source, |path| {
            let mut document = OpenClawConfigDocument::load().unwrap();
            document.text.value = RtJSONValue::Identifier("{".to_string());

            assert!(document.save().is_err());
            assert_eq!(fs::read_to_string(path).unwrap(), source);
            assert!(!get_app_config_dir().join("backups/openclaw").exists());
        });
    }

    #[test]
    #[serial]
    fn root_write_keeps_backslash_before_slash() {
        with_test_paths("{}\n", |_| {
            let value = json!({ "PATTERN": r"^https?:\/\/", "URL": "https://example.com" });
            write_root_section("env", &value).unwrap();
            assert_eq!(read_openclaw_config().unwrap()["env"], value);
        });
    }

    #[test]
    #[serial]
    fn provider_write_accepts_non_ascii_comment_at_end_of_file() {
        let source = "{\n  models: {\n    mode: 'merge',\n    providers: {},\n  },\n}\n// 手动维护";

        with_test_paths(source, |_| {
            set_provider("demo", json!({ "api": "openai-completions" })).unwrap();

            let written = fs::read_to_string(get_openclaw_config_path()).unwrap();
            assert!(written.ends_with("}\n// 手动维护"));
            assert!(read_openclaw_config().is_ok());
        });
    }
}
