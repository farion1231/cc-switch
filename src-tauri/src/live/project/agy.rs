//! Antigravity 的直连投影：供应商行 → `~/.gemini/config/config.json` 的关键字段和独有字段。
//!
//! 第三方卡投影成 Enterprise Gateway：`gateway` 写地址、Key、协议和请求头，`models` 写这张卡
//! 限定的模型（没填就不写，agy 会向网关的 `/v1beta/models` 或 `/v1/models` 自己取列表）。
//! 官方登录卡什么都不投影：网关和 Google 登录互斥，清掉网关块，agy 就回到自己的登录。
//!
//! 行的形状沿用旧版（`env.GEMINI_API_KEY`、`env.GOOGLE_GEMINI_BASE_URL`），旧版同步过来照样
//! 能打开终端；网关独有的选项放在行的 `gateway` 对象里：
//!
//! ```json
//! { "env": { "GEMINI_API_KEY": "…", "GOOGLE_GEMINI_BASE_URL": "https://relay.example" },
//!   "gateway": { "wireProtocol": "genai", "models": ["gemini-3.8-flash"],
//!                "defaultModel": "gemini-3.8-flash",
//!                "modelOptions": { "gemini-3.8-flash": { "displayName": "Flash",
//!                    "maxTokens": 1048576, "maxOutputTokens": 65536, "supportsThinking": true } },
//!                "customHeaders": {}, "caCertPath": "" } }
//! ```
//!
//! 旧卡 `config.model.name` 里的是显示名（`Gemini 3.1 Pro (High)`），网关只认模型 ID，不投影。

use serde_json::{json, Map, Value};

use crate::live::floor;
use crate::live::patch::json::{ClearScope, JsonPatch};
use crate::live::patch::KeyPath;

/// 没填地址的 Key 卡走 Google 自己的 Gemini API。
pub const GOOGLE_GEMINI_API_URL: &str = "https://generativelanguage.googleapis.com";

/// 网关协议：`genai`（Gemini 原生，agy 的默认）或 `openai`（Chat Completions）。
pub const WIRE_GENAI: &str = "genai";
pub const WIRE_OPENAI: &str = "openai";

/// agy 在网关模式下一律发 `Authorization: Bearer`；只认 `x-goog-api-key` 的 Gemini 中转
/// （包括 Google 自己的 API）靠这个头兜底。实测 agy 原样转发，不当作保留头丢掉。
const GOOG_API_KEY_HEADER: &str = "x-goog-api-key";

/// 一个供应商在 `config.json` 里拥有的键。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct AgyProjection {
    /// 顶层关键字段（`gateway`、`models`）。官方登录卡为空。
    pub top: Map<String, Value>,
    /// 顶层独有字段（`caCertPath`）。
    pub exclusive: Map<String, Value>,
}

impl AgyProjection {
    /// 从供应商行取出网关设置。`official` 为真（官方登录卡）或者没有 Key 时投影为空。
    /// 行要先经 `agy_direct` 校验（字符串、单行）。
    pub fn of(settings: &Value, official: bool) -> Self {
        let env = settings.get("env");
        let Some(key) = env_text(env, "GEMINI_API_KEY").filter(|_| !official) else {
            return Self::default();
        };
        let options = settings.get("gateway").and_then(Value::as_object);
        let protocol = wire_protocol(options);
        let url = gateway_url(
            env_text(env, "GOOGLE_GEMINI_BASE_URL")
                .as_deref()
                .unwrap_or(GOOGLE_GEMINI_API_URL),
        );

        let mut gateway = Map::new();
        gateway.insert("enabled".into(), json!(true));
        gateway.insert("url".into(), json!(url));
        gateway.insert("apiKey".into(), json!(key));
        gateway.insert("wireProtocol".into(), json!(protocol));
        let headers = custom_headers(options, protocol, &key);
        if !headers.is_empty() {
            gateway.insert("customHeaders".into(), Value::Object(headers));
        }

        let mut top = Map::new();
        top.insert("gateway".into(), Value::Object(gateway));
        if let Some(models) = models_block(options) {
            top.insert("models".into(), models);
        }

        let mut exclusive = Map::new();
        if let Some(path) = option_text(options, "caCertPath") {
            exclusive.insert("caCertPath".into(), json!(path));
        }
        Self { top, exclusive }
    }

    /// 官方登录：不写网关。
    pub fn is_login(&self) -> bool {
        self.top.is_empty()
    }

    fn set_entries(&self) -> Vec<(KeyPath, Value)> {
        self.top
            .iter()
            .chain(&self.exclusive)
            .map(|(key, value)| (KeyPath::new(&[key]), value.clone()))
            .collect()
    }
}

/// 直连切换的补丁：清掉 live 里的关键字段、写目标的，再删掉 `prev`（live 现在对应的那家）
/// 带进来、值没被改过的独有字段。
pub fn direct_patch(prev: Option<&AgyProjection>, target: &AgyProjection) -> JsonPatch {
    let outgoing = prev
        .into_iter()
        .flat_map(|prev| &prev.exclusive)
        .map(|(key, value)| (KeyPath::new(&[key]), vec![value.clone()]));
    JsonPatch {
        clear: vec![ClearScope {
            parent: KeyPath::root(),
            is_floor: floor::agy_floor_top,
        }],
        set: target.set_entries(),
        remove_if: outgoing.collect(),
        ..JsonPatch::default()
    }
}

fn env_text(env: Option<&Value>, key: &str) -> Option<String> {
    trimmed(env?.get(key)?)
}

fn option_text(options: Option<&Map<String, Value>>, key: &str) -> Option<String> {
    trimmed(options?.get(key)?)
}

fn trimmed(value: &Value) -> Option<String> {
    value
        .as_str()
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(str::to_string)
}

fn wire_protocol(options: Option<&Map<String, Value>>) -> &'static str {
    match option_text(options, "wireProtocol").as_deref() {
        Some(WIRE_OPENAI) => WIRE_OPENAI,
        _ => WIRE_GENAI,
    }
}

/// agy 自己在地址后面拼 `/v1/chat/completions` 或 `/v1beta/models/...`：用户照中转文档
/// 填了带版本的地址时去掉版本段，否则会拼成 `/v1/v1/...`。
pub fn gateway_url(raw: &str) -> String {
    let mut url = raw.trim().trim_end_matches('/').to_string();
    for suffix in ["/v1beta", "/v1"] {
        if let Some(stripped) = url.strip_suffix(suffix) {
            url = stripped.trim_end_matches('/').to_string();
            break;
        }
    }
    url
}

fn custom_headers(
    options: Option<&Map<String, Value>>,
    protocol: &str,
    key: &str,
) -> Map<String, Value> {
    let mut headers: Map<String, Value> = options
        .and_then(|options| options.get("customHeaders"))
        .and_then(Value::as_object)
        .into_iter()
        .flatten()
        .filter_map(|(name, value)| {
            let name = name.trim();
            let value = trimmed(value)?;
            (!name.is_empty()).then(|| (name.to_string(), json!(value)))
        })
        .collect();
    let has_goog_key = headers
        .keys()
        .any(|name| name.eq_ignore_ascii_case(GOOG_API_KEY_HEADER));
    if protocol == WIRE_GENAI && !has_goog_key {
        headers.insert(GOOG_API_KEY_HEADER.into(), json!(key));
    }
    headers
}

fn models_block(options: Option<&Map<String, Value>>) -> Option<Value> {
    let mut ids: Vec<String> = Vec::new();
    for id in options?
        .get("models")?
        .as_array()?
        .iter()
        .filter_map(trimmed)
    {
        if !ids.contains(&id) {
            ids.push(id);
        }
    }
    let first = ids.first()?.clone();
    let default = option_text(options, "defaultModel")
        .filter(|id| ids.contains(id))
        .unwrap_or(first);
    let per_model = options.and_then(|options| options.get("modelOptions"));
    let list: Vec<Value> = ids
        .iter()
        .map(|id| model_entry(id, per_model.and_then(|all| all.get(id))))
        .collect();
    Some(json!({ "defaultModelId": default, "list": list }))
}

/// 一个 `models.list[]` 条目。字段名照抄 agy（实测 1.5.20）：
/// - `displayName`：`agy models` 和选择器里显示的名字。
/// - `maxTokens` / `maxOutputTokens`：上下文总长和输出上限。agy 不认识的模型族输出只给
///   4096；只写输出上限 agy 会直接报错，所以没有上下文时不写它（`agy_direct` 保存时已拦）。
/// - `supportsThinking`：agy 才给自定义模型开放思考强度（低 / 中 / 高）。认得的模型族
///   （Gemini 等）不标也有，标了不变。
fn model_entry(id: &str, options: Option<&Value>) -> Value {
    let mut entry = Map::new();
    entry.insert("modelId".into(), json!(id));
    let options = options.and_then(Value::as_object);
    if let Some(name) = option_text(options, "displayName") {
        entry.insert("displayName".into(), json!(name));
    }
    let positive = |key: &str| {
        options
            .and_then(|options| options.get(key))
            .and_then(Value::as_u64)
            .filter(|value| *value > 0)
    };
    if let Some(context) = positive("maxTokens") {
        entry.insert("maxTokens".into(), json!(context));
        if let Some(output) = positive("maxOutputTokens") {
            entry.insert("maxOutputTokens".into(), json!(output));
        }
    }
    if options
        .and_then(|options| options.get("supportsThinking"))
        .and_then(Value::as_bool)
        == Some(true)
    {
        entry.insert("supportsThinking".into(), json!(true));
    }
    Value::Object(entry)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    fn relay(gateway: Value) -> Value {
        json!({
            "env": {"GEMINI_API_KEY": "fixture", "GOOGLE_GEMINI_BASE_URL": "https://relay.test/v1beta/"},
            "config": {"model": {"name": "Gemini 4 Argon (Medium)"}},
            "gateway": gateway,
        })
    }

    fn apply(patch: &JsonPatch, doc: Value) -> Value {
        let mut doc = doc;
        patch.apply_to(Path::new("config.json"), &mut doc).unwrap();
        doc
    }

    #[test]
    fn relay_projects_a_genai_gateway_with_goog_key_header() {
        let projection = AgyProjection::of(&relay(json!({})), false);
        assert_eq!(
            projection.top["gateway"],
            json!({
                "enabled": true,
                "url": "https://relay.test",
                "apiKey": "fixture",
                "wireProtocol": "genai",
                "customHeaders": {"x-goog-api-key": "fixture"},
            })
        );
        // 没限定模型就不写 models，让 agy 自己去网关取列表；显示名不投影。
        assert!(!projection.top.contains_key("models"));
        assert!(projection.exclusive.is_empty());
    }

    #[test]
    fn openai_protocol_keeps_user_headers_and_lists_models() {
        let projection = AgyProjection::of(
            &relay(json!({
                "wireProtocol": "openai",
                "models": [" a ", "b", "a", ""],
                "defaultModel": "b",
                "customHeaders": {"X-Team": "dev", "Empty": " "},
                "caCertPath": "/etc/ca.pem",
            })),
            false,
        );
        let gateway = &projection.top["gateway"];
        assert_eq!(gateway["wireProtocol"], "openai");
        assert_eq!(gateway["customHeaders"], json!({"X-Team": "dev"}));
        assert_eq!(
            projection.top["models"],
            json!({"defaultModelId": "b", "list": [{"modelId": "a"}, {"modelId": "b"}]})
        );
        assert_eq!(projection.exclusive["caCertPath"], "/etc/ca.pem");
    }

    #[test]
    fn model_options_project_onto_their_list_entries() {
        let projection = AgyProjection::of(
            &relay(json!({
                "models": ["a", "b", "c"],
                "modelOptions": {
                    "b": {"displayName": " B ", "maxTokens": 200000, "maxOutputTokens": 32000,
                          "supportsThinking": true},
                    // 没有上下文就不写输出上限：agy 单收输出上限会报错。
                    "c": {"displayName": "", "maxOutputTokens": 8000, "supportsThinking": false},
                    "x": {"displayName": "gone"},
                },
            })),
            false,
        );
        assert_eq!(
            projection.top["models"]["list"],
            json!([
                {"modelId": "a"},
                {"modelId": "b", "displayName": "B", "maxTokens": 200000,
                 "maxOutputTokens": 32000, "supportsThinking": true},
                {"modelId": "c"},
            ])
        );
    }

    #[test]
    fn default_model_falls_back_to_the_first_listed() {
        let projection = AgyProjection::of(
            &relay(json!({"models": ["x", "y"], "defaultModel": "z"})),
            false,
        );
        assert_eq!(projection.top["models"]["defaultModelId"], "x");
    }

    #[test]
    fn key_without_endpoint_uses_google_and_user_goog_header_wins() {
        let settings = json!({
            "env": {"GEMINI_API_KEY": "fixture"},
            "gateway": {"customHeaders": {"X-Goog-Api-Key": "other"}},
        });
        let gateway = &AgyProjection::of(&settings, false).top["gateway"];
        assert_eq!(gateway["url"], GOOGLE_GEMINI_API_URL);
        assert_eq!(gateway["customHeaders"], json!({"X-Goog-Api-Key": "other"}));
    }

    #[test]
    fn official_and_keyless_rows_project_to_login() {
        assert!(AgyProjection::of(&relay(json!({})), true).is_login());
        assert!(AgyProjection::of(&json!({"env": {}}), false).is_login());
    }

    #[test]
    fn gateway_url_strips_version_segments_once() {
        assert_eq!(gateway_url("https://a.test/v1/"), "https://a.test");
        assert_eq!(gateway_url("https://a.test/v1beta"), "https://a.test");
        assert_eq!(gateway_url("https://a.test/api/v1"), "https://a.test/api");
        assert_eq!(gateway_url("https://a.test/v1/v1"), "https://a.test/v1");
    }

    #[test]
    fn switching_replaces_only_gateway_models_and_owned_ca() {
        let live = json!({
            "plugins": {"p": 1},
            "gateway": {"enabled": true, "url": "https://old.test"},
            "models": {"list": []},
            "caCertPath": "/old/ca.pem",
            "userSettings": {"enableAdc": true},
        });
        let prev = AgyProjection::of(&relay(json!({"caCertPath": "/old/ca.pem"})), false);
        let target = AgyProjection::of(&relay(json!({"models": ["m"]})), false);
        let out = apply(&direct_patch(Some(&prev), &target), live);
        assert_eq!(out["plugins"], json!({"p": 1}));
        assert_eq!(out["userSettings"], json!({"enableAdc": true}));
        assert_eq!(out["gateway"]["url"], "https://relay.test");
        assert_eq!(out["models"]["list"], json!([{"modelId": "m"}]));
        assert!(out.get("caCertPath").is_none());
        // 关键字段原位改值，其余键顺序不变。
        let keys: Vec<&str> = out
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        assert_eq!(keys, ["plugins", "gateway", "models", "userSettings"]);
    }

    #[test]
    fn switching_to_login_clears_gateway_but_keeps_a_user_changed_ca() {
        let live = json!({"gateway": {"enabled": true}, "models": {}, "caCertPath": "/mine.pem"});
        let prev = AgyProjection::of(&relay(json!({"caCertPath": "/old.pem"})), false);
        let out = apply(&direct_patch(Some(&prev), &AgyProjection::default()), live);
        assert_eq!(out, json!({"caCertPath": "/mine.pem"}));
    }
}
