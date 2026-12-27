//! Codex 供应商链接附带的 `config.toml`：只收属于这个供应商的部分。
//!
//! 链接是不可信输入。导入的行在切换时由投影写进 `~/.codex/config.toml`，降级后旧版还会
//! 把行里的 config 整份写进去，所以这里按白名单收：选路表里和连接有关的键，加上投影会写的
//! 顶层关键字段、独有字段和嵌套的模型名。用户自己的全局设置（`[features]`、`[tools]`、
//! MCP、sandbox、notify 等）不收，切换本来也不写它们。
//!
//! 让 Codex 从本机取凭据或执行命令的键直接拒绝，不能悄悄换成另一种鉴权方式；`env_key`
//! 丢掉，Key 用链接自己给的。

use toml_edit::{DocumentMut, Item, Table, TableLike, Value};
use url::Url;

use crate::error::AppError;
use crate::live::floor;
use crate::live::project::codex::{ROUTE_ID, ROW_TOP_FIELDS};

/// 选路表里可以从链接带进来的键（Codex 0.162 的 `ModelProviderInfo`，去掉下面两类）。
const TABLE_KEYS: &[&str] = &[
    "name",
    "base_url",
    "wire_api",
    "requires_openai_auth",
    "experimental_bearer_token",
    "model_catalog_url",
    "capabilities",
    "query_params",
    "http_headers",
    "request_max_retries",
    "stream_max_retries",
    "stream_idle_timeout_ms",
    "websocket_connect_timeout_ms",
    "supports_websockets",
    "supports_standalone_web_search",
];

/// 让 Codex 执行命令（`auth`）、读本机的云凭据（`aws`、`gateway_oauth`）或环境变量
/// （`env_http_headers`）取凭据。链接带了就拒绝导入。
const REJECTED_TABLE_KEYS: &[&str] = &["auth", "aws", "gateway_oauth", "env_http_headers"];

/// 从环境变量取 Key：丢掉，改用链接给的 Key。链接只给了它、没给 Key 时由调用方报错。
const ENV_KEY_FIELDS: &[&str] = &["env_key", "env_key_instructions"];

/// 链接 config 参数里的 Codex 配置文本。
///
/// 两种写法：`{"auth": {...}, "config": "<toml 文本>", "modelCatalog": {...}}`（和供应商行同形），
/// 或者整份就是 `config.toml`（`configFormat=toml`，或 JSON 写的同一份内容）。只带 `auth` 或
/// `modelCatalog` 的返回 `None`。
pub(super) fn config_text(config: &serde_json::Value) -> Result<Option<String>, AppError> {
    if let Some(text) = config.get("config").and_then(serde_json::Value::as_str) {
        return Ok(Some(text.to_string()));
    }
    let Some(object) = config.as_object() else {
        return Ok(None);
    };
    if object.is_empty()
        || object.contains_key("auth")
        || object.contains_key("config")
        || object.contains_key("modelCatalog")
    {
        return Ok(None);
    }
    let value: toml::Value = serde_json::from_value(config.clone())
        .map_err(|e| AppError::InvalidInput(format!("Invalid Codex config: {e}")))?;
    toml::to_string(&value)
        .map(Some)
        .map_err(|e| AppError::InvalidInput(format!("Invalid Codex config: {e}")))
}

const CODEX_REASONING_EFFORTS: &[&str] = &[
    "none", "minimal", "low", "medium", "high", "xhigh", "max", "ultra",
];
const CODEX_INPUT_MODALITIES: &[&str] = &["text", "image", "audio"];

fn single_line_str<'a>(value: &'a serde_json::Value, what: &str) -> Result<&'a str, AppError> {
    let Some(text) = value.as_str() else {
        return Err(AppError::InvalidInput(format!(
            "Codex modelCatalog {what} must be a string"
        )));
    };
    if text.chars().any(char::is_control) {
        return Err(AppError::InvalidInput(format!(
            "Codex modelCatalog {what} must not contain control characters"
        )));
    }
    Ok(text)
}

/// 链接 JSON `config.modelCatalog` 里的模型目录，归一化成供应商行 `settings_config.modelCatalog`
/// 的形状，并返回排在最前的默认模型。
///
/// 只导入展示名与模型能力声明（上下文窗口、模态、并行工具调用、思考等级），不收
/// `baseInstructions` 这类未在确认框展示的系统提示词覆盖。`explicit_default`（URL 的 `model`
/// 或内嵌 `config.toml` 的顶层 `model`）存在时排到第一行，和表单保存规则一致。
pub(super) fn model_catalog(
    raw: Option<&serde_json::Value>,
    explicit_default: Option<&str>,
) -> Result<Option<(String, serde_json::Value)>, AppError> {
    let Some(raw) = raw.filter(|value| !value.is_null()) else {
        return Ok(None);
    };
    let Some(catalog) = raw.as_object() else {
        return Err(AppError::InvalidInput(
            "Codex config/modelCatalog must be an object".to_string(),
        ));
    };
    let Some(models) = catalog.get("models").and_then(serde_json::Value::as_array) else {
        return Err(AppError::InvalidInput(
            "Codex modelCatalog.models must be an array".to_string(),
        ));
    };

    let explicit_default = match explicit_default.map(str::trim).filter(|s| !s.is_empty()) {
        Some(model) if model.chars().any(char::is_control) => {
            return Err(AppError::InvalidInput(
                "Codex model must not contain control characters".to_string(),
            ));
        }
        other => other,
    };

    let mut seen = std::collections::HashSet::new();
    let mut entries: Vec<serde_json::Value> = Vec::new();

    for item in models {
        let Some(obj) = item.as_object() else {
            return Err(AppError::InvalidInput(
                "Codex modelCatalog.models entries must be objects".to_string(),
            ));
        };
        let Some(model_val) = obj.get("model") else {
            return Err(AppError::InvalidInput(
                "Codex modelCatalog entry is missing 'model'".to_string(),
            ));
        };
        let model = single_line_str(model_val, "model")?.trim();
        if model.is_empty() {
            return Err(AppError::InvalidInput(
                "Codex modelCatalog 'model' must not be empty".to_string(),
            ));
        }
        if model.starts_with("ccs-") {
            return Err(AppError::InvalidInput(format!(
                "Codex modelCatalog model '{model}' uses reserved 'ccs-' prefix"
            )));
        }
        if !seen.insert(model.to_string()) {
            continue;
        }

        let mut row = serde_json::Map::new();
        row.insert(
            "model".to_string(),
            serde_json::Value::String(model.to_string()),
        );

        if let Some(val) = obj
            .get("displayName")
            .or_else(|| obj.get("display_name"))
            .filter(|v| !v.is_null())
        {
            let name = single_line_str(val, "displayName")?.trim();
            if !name.is_empty() {
                row.insert(
                    "displayName".to_string(),
                    serde_json::Value::String(name.to_string()),
                );
            }
        }

        if let Some(val) = obj
            .get("contextWindow")
            .or_else(|| obj.get("context_window"))
            .filter(|v| !v.is_null())
        {
            let Some(window) = val.as_u64().filter(|w| *w > 0) else {
                return Err(AppError::InvalidInput(format!(
                    "Codex modelCatalog model '{model}': contextWindow must be a positive integer"
                )));
            };
            row.insert("contextWindow".to_string(), serde_json::json!(window));
        }

        if let Some(val) = obj
            .get("supportsParallelToolCalls")
            .or_else(|| obj.get("supports_parallel_tool_calls"))
            .filter(|v| !v.is_null())
        {
            let Some(flag) = val.as_bool() else {
                return Err(AppError::InvalidInput(format!(
                    "Codex modelCatalog model '{model}': supportsParallelToolCalls must be a boolean"
                )));
            };
            row.insert(
                "supportsParallelToolCalls".to_string(),
                serde_json::Value::Bool(flag),
            );
        }

        if let Some(val) = obj
            .get("inputModalities")
            .or_else(|| obj.get("input_modalities"))
            .filter(|v| !v.is_null())
        {
            let Some(items) = val.as_array() else {
                return Err(AppError::InvalidInput(format!(
                    "Codex modelCatalog model '{model}': inputModalities must be an array"
                )));
            };
            let mut parsed = Vec::new();
            for modality in items {
                let text = single_line_str(modality, "inputModalities")?.trim();
                if !CODEX_INPUT_MODALITIES.contains(&text) {
                    return Err(AppError::InvalidInput(format!(
                        "Codex modelCatalog model '{model}': unsupported input modality '{text}'"
                    )));
                }
                if !parsed.iter().any(|existing| existing == text) {
                    parsed.push(text.to_string());
                }
            }
            if parsed.is_empty() {
                return Err(AppError::InvalidInput(format!(
                    "Codex modelCatalog model '{model}': inputModalities must not be empty"
                )));
            }
            row.insert("inputModalities".to_string(), serde_json::json!(parsed));
        }

        let mut canonical_levels: Option<Vec<String>> = None;
        if let Some(val) = obj
            .get("reasoningLevels")
            .or_else(|| obj.get("reasoning_levels"))
            .filter(|v| !v.is_null())
        {
            let Some(items) = val.as_array() else {
                return Err(AppError::InvalidInput(format!(
                    "Codex modelCatalog model '{model}': reasoningLevels must be an array"
                )));
            };
            let mut declared = Vec::new();
            for item in items {
                let level = single_line_str(item, "reasoningLevels")?.trim();
                if !CODEX_REASONING_EFFORTS.contains(&level) {
                    return Err(AppError::InvalidInput(format!(
                        "Codex modelCatalog model '{model}': unsupported reasoning level '{level}'"
                    )));
                }
                declared.push(level);
            }
            let ordered: Vec<String> = CODEX_REASONING_EFFORTS
                .iter()
                .filter(|effort| declared.contains(effort))
                .map(|effort| (*effort).to_string())
                .collect();
            if ordered.is_empty() {
                return Err(AppError::InvalidInput(format!(
                    "Codex modelCatalog model '{model}': reasoningLevels must not be empty"
                )));
            }
            row.insert("reasoningLevels".to_string(), serde_json::json!(ordered));
            canonical_levels = Some(ordered);
        }

        if let Some(val) = obj
            .get("defaultReasoningLevel")
            .or_else(|| obj.get("default_reasoning_level"))
            .filter(|v| !v.is_null())
        {
            let level = single_line_str(val, "defaultReasoningLevel")?.trim();
            if !level.is_empty() {
                if !CODEX_REASONING_EFFORTS.contains(&level) {
                    return Err(AppError::InvalidInput(format!(
                        "Codex modelCatalog model '{model}': unsupported defaultReasoningLevel '{level}'"
                    )));
                }
                if let Some(levels) = &canonical_levels {
                    if !levels.iter().any(|item| item == level) {
                        return Err(AppError::InvalidInput(format!(
                            "Codex modelCatalog model '{model}': defaultReasoningLevel '{level}' is not in reasoningLevels"
                        )));
                    }
                }
                row.insert(
                    "defaultReasoningLevel".to_string(),
                    serde_json::Value::String(level.to_string()),
                );
            }
        }

        entries.push(serde_json::Value::Object(row));
    }

    if let Some(default_id) = explicit_default {
        if default_id.starts_with("ccs-") {
            return Err(AppError::InvalidInput(format!(
                "Codex model '{default_id}' uses reserved 'ccs-' prefix"
            )));
        }
        match entries.iter().position(|entry| {
            entry.get("model").and_then(serde_json::Value::as_str) == Some(default_id)
        }) {
            Some(0) => {}
            Some(index) => {
                let first = entries.remove(index);
                entries.insert(0, first);
            }
            None if !entries.is_empty() => {
                entries.insert(0, serde_json::json!({ "model": default_id }));
            }
            None => {}
        }
    }

    let Some(first) = entries
        .first()
        .and_then(|entry| entry.get("model"))
        .and_then(serde_json::Value::as_str)
        .map(str::to_string)
    else {
        return Ok(None);
    };

    Ok(Some((first, serde_json::json!({ "models": entries }))))
}

/// 没附带 `config.toml` 时写进行的 `model_reasoning_effort`。它会盖过目录里每个模型自己的默认
/// 等级，所以要按默认模型（[`model_catalog`] 归一化后的第一行）来：声明了默认等级就用它；没声明时
/// 沿用 `high`，档位里没有 `high` 就用声明的最高一档。
pub(super) fn default_reasoning_effort(catalog: Option<&serde_json::Value>) -> &str {
    let row = catalog.and_then(|catalog| catalog.pointer("/models/0"));
    if let Some(level) = row
        .and_then(|row| row.get("defaultReasoningLevel"))
        .and_then(serde_json::Value::as_str)
    {
        return level;
    }
    let levels = row
        .and_then(|row| row.get("reasoningLevels"))
        .and_then(serde_json::Value::as_array);
    match levels {
        Some(levels) if !levels.iter().any(|level| level == "high") => levels
            .last()
            .and_then(serde_json::Value::as_str)
            .unwrap_or("high"),
        _ => "high",
    }
}

/// 链接里的 Codex 配置，已按白名单过滤。
pub(super) struct CodexLinkConfig {
    /// 链接选中的供应商表。
    table: Option<Table>,
    /// 顶层的关键字段和独有字段，按投影的顺序。
    top: Vec<(&'static str, Value)>,
    /// 嵌在 `[agents]`、`[memories]` 里的模型名。
    nested: Vec<(&'static [&'static str], Value)>,
    /// 选中的表用 `env_key` 取 Key。
    pub declares_env_key: bool,
}

impl CodexLinkConfig {
    pub(super) fn parse(text: &str) -> Result<Self, AppError> {
        let doc = text
            .parse::<DocumentMut>()
            .map_err(|e| AppError::InvalidInput(format!("Invalid Codex config.toml: {e}")))?;

        let mut declares_env_key = false;
        let table = match selected_table(&doc) {
            Some(source) => {
                if let Some(key) = REJECTED_TABLE_KEYS
                    .iter()
                    .find(|key| source.get(key).is_some())
                {
                    return Err(AppError::InvalidInput(format!(
                        "The Codex config uses '{key}', which makes Codex run a command or read \
                         credentials from this computer; it cannot be imported from a link. Add \
                         the provider manually instead."
                    )));
                }
                declares_env_key = ENV_KEY_FIELDS.iter().any(|key| source.get(key).is_some());
                let mut table = Table::new();
                for key in TABLE_KEYS {
                    if let Some(item) = source.get(key) {
                        table.insert(key, undecorated(item));
                    }
                }
                Some(table)
            }
            None => None,
        };

        let top = ROW_TOP_FIELDS
            .iter()
            .chain(floor::CODEX_EXCLUSIVE_TOP)
            .filter_map(|key| {
                let value = doc.get(key)?.as_value()?;
                Some((*key, undecorated_value(value)))
            })
            .collect();
        let nested = floor::CODEX_FLOOR_NESTED
            .iter()
            .filter_map(|segments| {
                let value = value_at(doc.as_table(), segments)?;
                Some((*segments, undecorated_value(value)))
            })
            .collect();

        Ok(Self {
            table,
            top,
            nested,
            declares_env_key,
        })
    }

    /// 选中的表里的地址。
    pub(super) fn base_url(&self) -> Option<String> {
        non_empty_str(self.table.as_ref()?.get("base_url"))
    }

    pub(super) fn model(&self) -> Option<String> {
        self.top
            .iter()
            .find(|(key, _)| *key == "model")
            .and_then(|(_, value)| value.as_str())
            .map(str::trim)
            .filter(|model| !model.is_empty())
            .map(str::to_string)
    }

    /// 写成供应商行的 `config`：一律选路到 `[model_providers.custom]`。链接参数优先：
    /// 地址、模型名、Key 用合并后的值（URL 参数已经盖过配置里的）。
    pub(super) fn render(
        &self,
        display_name: &str,
        endpoint: &str,
        model: &str,
        api_key: &str,
    ) -> Result<String, AppError> {
        let mut doc = DocumentMut::new();
        doc["model_provider"] = toml_edit::value(ROUTE_ID);
        doc["model"] = toml_edit::value(model);
        for (key, value) in self.top.iter().filter(|(key, _)| *key != "model") {
            doc[*key] = Item::Value(value.clone());
        }
        for (segments, value) in &self.nested {
            let (last, parents) = segments.split_last().expect("nested path is not empty");
            let mut current = doc.as_table_mut();
            for segment in parents {
                current = current
                    .entry(segment)
                    .or_insert_with(|| Item::Table(Table::new()))
                    .as_table_mut()
                    .expect("nested parent is a table");
            }
            current.insert(last, Item::Value(value.clone()));
        }

        let source = self.table.clone().unwrap_or_default();
        let mut table = Table::new();
        table.insert(
            "name",
            match non_empty_str(source.get("name")) {
                Some(name) => toml_edit::value(name),
                None => toml_edit::value(display_name),
            },
        );
        table.insert("base_url", toml_edit::value(endpoint));
        table.insert(
            "wire_api",
            source
                .get("wire_api")
                .cloned()
                .unwrap_or_else(|| toml_edit::value("responses")),
        );
        table.insert(
            "requires_openai_auth",
            source
                .get("requires_openai_auth")
                .cloned()
                .unwrap_or_else(|| toml_edit::value(true)),
        );
        for (key, item) in source.iter() {
            if table.contains_key(key) {
                continue;
            }
            if key == "experimental_bearer_token" {
                // 只留一份 Key：和 auth 里的同值，降级后旧版写进 live 也不会拿到过期的 Key。
                table.insert(key, toml_edit::value(api_key));
            } else {
                table.insert(key, item.clone());
            }
        }
        if let Some(catalog) = non_empty_str(table.get("model_catalog_url")) {
            check_catalog_origin(&catalog, endpoint)?;
        }

        let mut providers = Table::new();
        providers.set_implicit(true);
        providers.insert(ROUTE_ID, Item::Table(table));
        doc["model_providers"] = Item::Table(providers);
        Ok(doc.to_string())
    }
}

/// Codex 取模型目录时带着这个供应商的鉴权，目录地址必须和请求地址同源，不能借链接把 Key
/// 发到确认框里没显示的地方。
fn check_catalog_origin(catalog: &str, endpoint: &str) -> Result<(), AppError> {
    let same_origin = match (Url::parse(catalog), Url::parse(endpoint)) {
        (Ok(catalog), Ok(endpoint)) => catalog.origin() == endpoint.origin(),
        _ => false,
    };
    if same_origin {
        Ok(())
    } else {
        Err(AppError::InvalidInput(format!(
            "'model_catalog_url' must be on the same origin as the endpoint '{endpoint}', got \
             '{catalog}'"
        )))
    }
}

/// 链接选中的供应商表：`model_provider` 指向的那张，没写选路时取唯一的一张。
fn selected_table(doc: &DocumentMut) -> Option<&dyn TableLike> {
    let providers = doc.get("model_providers")?.as_table_like()?;
    match non_empty_str(doc.get("model_provider")) {
        Some(id) => providers.get(&id)?.as_table_like(),
        None if providers.len() == 1 => providers.iter().next()?.1.as_table_like(),
        None => None,
    }
}

fn value_at<'a>(root: &'a Table, segments: &[&str]) -> Option<&'a Value> {
    let (last, parents) = segments.split_last()?;
    let mut current: &dyn TableLike = root;
    for segment in parents {
        current = current.get(segment)?.as_table_like()?;
    }
    current.get(last)?.as_value()
}

fn non_empty_str(item: Option<&Item>) -> Option<String> {
    item.and_then(Item::as_str)
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(str::to_string)
}

fn undecorated_value(value: &Value) -> Value {
    let mut value = value.clone();
    value.decor_mut().clear();
    value
}

/// 去掉原文的注释和空白；子表保留成子表（`[model_providers.custom.http_headers]`）。
fn undecorated(item: &Item) -> Item {
    match item {
        Item::Value(value) => Item::Value(undecorated_value(value)),
        Item::Table(table) => {
            let mut table = table.clone();
            table.decor_mut().clear();
            table.set_implicit(false);
            for (_, value) in table.iter_mut() {
                if let Some(value) = value.as_value_mut() {
                    value.decor_mut().clear();
                }
            }
            Item::Table(table)
        }
        other => other.clone(),
    }
}
