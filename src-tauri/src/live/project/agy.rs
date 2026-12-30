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
//!                    "maxTokens": 1048576, "maxOutputTokens": 65536, "supportsThinking": true,
//!                    "effortVariants": ["high"] } },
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

/// agy 在网关模式下把 `apiKey` 发成 `Authorization: Bearer`；只认 `x-goog-api-key` 的 Gemini
/// 中转靠这个头兜底。实测 agy 原样转发，不当作保留头丢掉。Google 自己的 API 只能发这个头，见
/// [`key_only_in_goog_header`]。
pub const GOOG_API_KEY_HEADER: &str = "x-goog-api-key";

/// 本地路由上 agy 的入口前缀：网关地址写成 `<代理地址>/agy`，agy 在后面拼 `/v1beta/...` 或
/// `/v1/...`（实测两种协议、桌面版取模型列表都保留前缀）。和 Gemini CLI 的 `/v1beta/*`
/// 分开，两个应用的路由互不影响。
pub const PROXY_PREFIX: &str = "/agy";

/// 推理强度变体能用的档位，按强弱排。openai 协议原样写进 `reasoning_effort`（DeepSeek 实测
/// 都认）；genai 的 `thinkingLevel` 最高到 `XHIGH`，没有 `max`。
/// agy 自己的 `--effort` 只到 high。
pub const EFFORT_LEVELS: [&str; 5] = ["low", "medium", "high", "xhigh", "max"];
const GENAI_EFFORT_LEVELS: [&str; 4] = ["low", "medium", "high", "xhigh"];

/// 变体模型 ID 里档位前的标记：`<模型>@effort-<档位>`。`@` 段是 CC Switch 保留的，不会和中转
/// 自己认的 `-high` 后缀真名冲突；genai 路径里 `:` 后面是方法名，所以不用 `:`。结尾必须是
/// `-<档位>`：agy CLI 的 `/effort` 只把这样的 ID 归成一组（实测 1.5.25，不看显示名）。
const EFFORT_MARKER: &str = "@effort-";

/// 预设和深链接自动补全的 Gemini 4 型号。手动配置的直连档位另见 `direct_effort_levels`。
const GEMINI_4_PRESET_MODELS: [&str; 4] = [
    "gemini-4-argon",
    "gemini-4-carbon",
    "gemini-4-hydrogen",
    "gemini-4-neon",
];

/// 直连只发布 agy 会去掉后缀并发送对应强度的档位，不能按前缀推断。
/// Gemini 4 在 CLI 1.5.25 和桌面版 2.36.0 验证，Helium 和 3.8 Flash 在 CLI 1.6.4
/// 用本地网关逐档验证。OpenAI 协议下 `-xhigh` 不带强度或原样发出。
fn direct_effort_levels(id: &str, openai: bool) -> &'static [&'static str] {
    if !GEMINI_4_PRESET_MODELS.contains(&id) && !matches!(id, "gemini-helium" | "gemini-3.8-flash")
    {
        &[]
    } else if !openai && matches!(id, "gemini-4-hydrogen" | "gemini-4-neon" | "gemini-helium") {
        &GENAI_EFFORT_LEVELS
    } else {
        &["low", "medium", "high"]
    }
}

/// [`GEMINI_4_PRESET_MODELS`] 的模型选项，深链接导入时自动补上；其他模型返回 `None`。和前端选预设
/// 时用的 `src/config/agyPresetModels.ts` 是同一份数据（`tests/config/agyGemini4Models.json`
/// 比对）。
pub fn gemini_4_model_options(id: &str) -> Option<Value> {
    let max_output = match id {
        "gemini-4-hydrogen" | "gemini-4-neon" => 65536,
        _ if GEMINI_4_PRESET_MODELS.contains(&id) => 32768,
        _ => return None,
    };
    Some(json!({
        "maxTokens": 1048576,
        "maxOutputTokens": max_output,
        "effortVariants": direct_effort_levels(id, false),
        "supportsImages": true,
    }))
}

/// 一个供应商在 `config.json` 里拥有的键。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct AgyProjection {
    /// 顶层关键字段（`gateway`、`models`）。官方登录卡为空。
    pub top: Map<String, Value>,
    /// 顶层独有字段（`caCertPath`）。
    pub exclusive: Map<String, Value>,
    /// 当路由时发布的模型表：选了档位的模型换成 `<模型>@effort-<档位>` 变体，由代理去掉标记、覆盖
    /// 强度。直连不写它（上游不认带 `@` 的名字），只有 `direct_effort_levels` 支持的模型换成 agy 自己
    /// 认的 `<模型>-<档位>`，其他模型照写原模型。
    pub route_models: Option<Value>,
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
        let api_key = if key_only_in_goog_header(protocol, &url) {
            ""
        } else {
            key.as_str()
        };
        gateway.insert("apiKey".into(), json!(api_key));
        gateway.insert("wireProtocol".into(), json!(protocol));
        let headers = custom_headers(options, protocol, &key);
        if !headers.is_empty() {
            gateway.insert("customHeaders".into(), Value::Object(headers));
        }

        let mut top = Map::new();
        top.insert("gateway".into(), Value::Object(gateway));
        if let Some(models) = models_block(options, false) {
            top.insert("models".into(), models);
        }

        let mut exclusive = Map::new();
        if let Some(path) = option_text(options, "caCertPath") {
            exclusive.insert("caCertPath".into(), json!(path));
        }
        Self {
            top,
            exclusive,
            route_models: models_block(options, true),
        }
    }

    /// 官方登录：不写网关。
    pub fn is_login(&self) -> bool {
        self.top.is_empty()
    }

    /// 网关协议（官方登录卡为 `None`）。
    pub fn wire_protocol(&self) -> Option<&str> {
        self.top.get("gateway")?.get("wireProtocol")?.as_str()
    }

    /// 路由模式写进 `config.json` 的契约：网关指向本地路由的 [`PROXY_PREFIX`]，Key 换成占位符，
    /// 协议跟 `route`（路由那家的直连投影）。
    ///
    /// - 请求头、CA 证书是到上游的设置，由代理转发时加，不写进客户端，换路由时契约也就不跟着变。
    /// - genai 默认不写 `models`：agy 向网关取列表，代理现场返回路由那家的（实测 agy 1.5.20 的 genai
    ///   网关发现认显示名、上下文、输出上限和 `thinking`），需要图片能力时写模型表。
    /// - openai 照写模型表（含推理强度变体）：实测它的网关发现只认 id，模型选项会丢。
    pub fn proxy_contract(route: &Self, proxy_url: &str, token: &str) -> Self {
        let protocol = route.wire_protocol().unwrap_or(WIRE_GENAI);
        let mut gateway = Map::new();
        gateway.insert("enabled".into(), json!(true));
        gateway.insert(
            "url".into(),
            json!(format!("{}{PROXY_PREFIX}", proxy_url.trim_end_matches('/'))),
        );
        gateway.insert("apiKey".into(), json!(token));
        gateway.insert("wireProtocol".into(), json!(protocol));
        let mut top = Map::new();
        top.insert("gateway".into(), Value::Object(gateway));
        // AGY 1.6.4 does not discover supportsImages from models.list.
        // Keep dynamic discovery unless a configured model needs that capability.
        if protocol == WIRE_OPENAI
            || route.route_models.as_ref().is_some_and(|m| {
                m["list"]
                    .as_array()
                    .is_some_and(|list| list.iter().any(|m| m["supportsImages"] == true))
            })
        {
            if let Some(models) = &route.route_models {
                top.insert("models".into(), models.clone());
            }
        }
        Self {
            top,
            exclusive: Map::new(),
            route_models: route.route_models.clone(),
        }
    }

    /// 只有默认供应商已列模型时，才把成员接在契约模型表后面。否则必须留空，让 agy
    /// 向代理发现默认供应商和成员的模型。只写成员会让默认供应商的上游模型消失。
    pub fn append_stack_models(&mut self, entries: &[Value]) {
        if entries.iter().any(|m| m["supportsImages"] == true) && !self.top.contains_key("models") {
            if let Some(models) = self.route_models.take() {
                self.top.insert("models".into(), models);
            }
        }
        if let Some(list) = self
            .top
            .get_mut("models")
            .and_then(|models| models.get_mut("list"))
            .and_then(Value::as_array_mut)
        {
            list.extend(entries.iter().cloned());
        }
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

/// Google 自己的 Gemini API 走 genai 时，Key 只能放在 `x-goog-api-key` 里，`apiKey` 写空串：它把
/// `Authorization: Bearer` 当 OAuth 令牌校验，同时带着正确的 `x-goog-api-key` 也照样 401
/// （#10365）。`apiKey` 为空时 agy 不发 `Authorization`，网关照常启用。第三方中转两个头都发，不变。
pub fn key_only_in_goog_header(protocol: &str, url: &str) -> bool {
    protocol == WIRE_GENAI
        && url::Url::parse(url)
            .is_ok_and(|url| url.host_str() == Some("generativelanguage.googleapis.com"))
}

fn custom_headers(
    options: Option<&Map<String, Value>>,
    protocol: &str,
    key: &str,
) -> Map<String, Value> {
    let mut headers: Map<String, Value> = user_headers(options)
        .into_iter()
        .map(|(name, value)| (name, json!(value)))
        .collect();
    let has_goog_key = headers
        .keys()
        .any(|name| name.eq_ignore_ascii_case(GOOG_API_KEY_HEADER));
    if protocol == WIRE_GENAI && !has_goog_key {
        headers.insert(GOOG_API_KEY_HEADER.into(), json!(key));
    }
    headers
}

fn configured_model_ids(options: Option<&Map<String, Value>>) -> impl Iterator<Item = String> + '_ {
    options
        .and_then(|options| options.get("models"))
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(trimmed)
}

/// 选了推理强度档位的模型换成它的变体。`route` 决定发布哪些档位、ID 怎么写（见
/// [`AgyProjection::route_models`]）。
fn models_block(options: Option<&Map<String, Value>>, route: bool) -> Option<Value> {
    let mut ids: Vec<String> = Vec::new();
    for id in configured_model_ids(options) {
        if !ids.contains(&id) {
            ids.push(id);
        }
    }
    let first = ids.first()?.clone();
    let default = option_text(options, "defaultModel")
        .filter(|id| ids.contains(id))
        .unwrap_or(first);
    let per_model = options.and_then(|options| options.get("modelOptions"));
    let openai = wire_protocol(options) == WIRE_OPENAI;
    let mut list: Vec<Value> = Vec::new();
    let mut default_id = default.clone();
    for id in &ids {
        let own = per_model.and_then(|all| all.get(id));
        let entry = model_entry(id, own, !openai);
        let levels: &[&str] = match (route, openai) {
            (false, _) => direct_effort_levels(id, openai),
            (true, true) => &EFFORT_LEVELS,
            (true, false) => &GENAI_EFFORT_LEVELS,
        };
        let picked = own
            .and_then(|own| own.get("effortVariants"))
            .and_then(Value::as_array);
        let chosen: Vec<&str> = levels
            .iter()
            .copied()
            .filter(|level| {
                picked.is_some_and(|picked| picked.iter().any(|v| v.as_str() == Some(level)))
            })
            .collect();
        if chosen.is_empty() {
            list.push(entry);
            continue;
        }
        // 有变体就不发原模型：桌面版只把 `<主干> (<档位>)` 收进一行，原模型名不带档位，
        // 会单独多出一行。默认模型改指它的默认档位。
        let marker = if route { EFFORT_MARKER } else { "-" };
        if *id == default {
            let level = default_effort(own, &chosen);
            default_id = format!("{id}{marker}{level}");
        }
        list.extend(
            chosen
                .iter()
                // 直连的变体 ID 可能和用户自己列的同名（`gemini-4-argon-high`），以用户列的为准。
                .filter(|level| !ids.contains(&format!("{id}{marker}{level}")))
                .map(|level| variant_entry(&entry, id, marker, level)),
        );
    }
    Some(json!({ "defaultModelId": default_id, "list": list }))
}

/// 模型的默认档位：模型选项 `defaultEffort` 选的（要在发布的档位里），没选按 medium、high、
/// 第一个档位的顺序取。`chosen` 非空。
fn default_effort<'a>(own: Option<&Value>, chosen: &[&'a str]) -> &'a str {
    let picked = own
        .and_then(|own| own.get("defaultEffort"))
        .and_then(Value::as_str);
    [picked, Some("medium"), Some("high")]
        .into_iter()
        .flatten()
        .find_map(|level| chosen.iter().copied().find(|c| *c == level))
        .unwrap_or(chosen[0])
}

/// 推理强度变体的条目：沿用原模型的选项，ID 加 `<marker><档位>`，显示名是 `<主干> (<档位>)`。
/// 直连的变体没填显示名就不写，agy 用内置目录里的名字（`Gemini 4 Argon (High)`）。
///
/// 桌面版（实测 2.36）把显示名同为 `<主干> (<档位>)`、档位是它认得的词（Low / Medium /
/// High / XHigh / Max）的模型收成一行，档位放进「Thinking effort」子菜单，同一主干至少两个
/// 才收。所以主干去掉原名末尾的档位（原名写成 `Gemini 4 Argon (Medium)` 也能收进去）；
/// 原模型不和变体一起发布（见 [`models_block`]）。
fn variant_entry(base: &Value, id: &str, marker: &str, level: &str) -> Value {
    let mut entry = base.as_object().cloned().unwrap_or_default();
    let name = entry
        .get("displayName")
        .and_then(Value::as_str)
        .or((marker == EFFORT_MARKER).then_some(id))
        .map(|name| {
            let stem = split_effort_label(name).0;
            format!("{stem} ({})", effort_label(level))
        });
    entry.insert("modelId".into(), json!(format!("{id}{marker}{level}")));
    if let Some(name) = name {
        entry.insert("displayName".into(), json!(name));
    }
    Value::Object(entry)
}

/// agy 选择器里的档位名（agy 自己的界面是英文）。xhigh 写 `XHigh`：桌面版认它（显示成
/// Extra），不认 `Extra High`。
fn effort_label(level: &str) -> &'static str {
    match level {
        "low" => "Low",
        "medium" => "Medium",
        "high" => "High",
        "xhigh" => "XHigh",
        _ => "Max",
    }
}

/// 拆开显示名末尾的档位：`Gemini 4 Argon (Medium)` → (`Gemini 4 Argon`, ` (Medium)`)。
/// 只认桌面版认得的档位词（不分大小写），别的括号原样留在主干里。
pub fn split_effort_label(name: &str) -> (&str, &str) {
    let Some(open) = name.strip_suffix(')').and_then(|rest| rest.rfind(" (")) else {
        return (name, "");
    };
    let label = &name[open + 2..name.len() - 1];
    let known = EFFORT_LEVELS
        .into_iter()
        .any(|level| effort_label(level).eq_ignore_ascii_case(label));
    if known && open > 0 {
        name.split_at(open)
    } else {
        (name, "")
    }
}

/// 拆开变体模型 ID：`deepseek-v4@effort-high` → (`deepseek-v4`, `high`)。v4.0.46～v4.0.49 发布的
/// 是 `deepseek-v4@high`，没重启的桌面版和旧会话日志里还有，照样认。不是 CC Switch 档位的 `@` 段
/// 原样保留，比如 Vertex 的 `claude-sonnet-4@20250514`。
pub fn split_effort_marker(model: &str) -> Option<(&str, &'static str)> {
    let (base, level) = model
        .rsplit_once(EFFORT_MARKER)
        .or_else(|| model.rsplit_once('@'))?;
    let level = EFFORT_LEVELS.into_iter().find(|known| *known == level)?;
    (!base.is_empty()).then_some((base, level))
}

/// 行里配的网关协议（没配是 genai）。
pub fn row_wire_protocol(settings: &Value) -> &'static str {
    wire_protocol(settings.get("gateway").and_then(Value::as_object))
}

/// openai 契约没有模型表时，agy 才会请求 `GET /v1/models`。空列表和全空白的 ID 也算没填。
pub(crate) fn openai_uses_discovery(settings: &Value) -> bool {
    let options = settings.get("gateway").and_then(Value::as_object);
    wire_protocol(options) == WIRE_OPENAI && configured_model_ids(options).next().is_none()
}

/// 行里用户配的请求头（去掉空名、空值）。路由模式下由代理加到上游请求上；不含直连时自动补的
/// `x-goog-api-key`（代理的适配器自己发）。
pub fn row_custom_headers(settings: &Value) -> Vec<(String, String)> {
    user_headers(settings.get("gateway").and_then(Value::as_object))
}

fn user_headers(options: Option<&Map<String, Value>>) -> Vec<(String, String)> {
    options
        .and_then(|options| options.get("customHeaders"))
        .and_then(Value::as_object)
        .into_iter()
        .flatten()
        .filter_map(|(name, value)| {
            let name = name.trim();
            let value = trimmed(value)?;
            (!name.is_empty()).then(|| (name.to_string(), value))
        })
        .collect()
}

/// 路由模式下代理代答 genai 的 `GET /v1beta/models`。路由那家限定了模型时，用直连模型表的
/// 同一份数据加上推理强度变体现场返回（默认模型和它的变体在最前，agy 没有默认模型字段可读）；
/// 没限定返回 `None`，由代理转给上游自己取。字段按 Gemini API 的 `models.list` 写，实测 agy
/// 认 `displayName`、`inputTokenLimit`、`outputTokenLimit`、`thinking`。
pub fn genai_model_list(settings: &Value) -> Option<Value> {
    let block = models_block(settings.get("gateway").and_then(Value::as_object), true)?;
    let base_of =
        |id: &'_ str| split_effort_marker(id).map_or(id.to_string(), |(base, _)| base.to_string());
    let default = block
        .get("defaultModelId")
        .and_then(Value::as_str)
        .map(base_of);
    let mut entries: Vec<&Value> = block.get("list")?.as_array()?.iter().collect();
    entries
        .sort_by_key(|entry| entry.get("modelId").and_then(Value::as_str).map(base_of) != default);
    Some(json!({ "models": genai_models_of(entries.into_iter()) }))
}

/// `config.json` 的模型条目换成 Gemini API `models.list` 的形状（代答 `GET /v1beta/models` 用，
/// 聚合模式的成员模型也用它）。
pub fn genai_models_of<'a>(entries: impl Iterator<Item = &'a Value>) -> Vec<Value> {
    entries
        .filter_map(|entry| {
            let id = entry.get("modelId")?.as_str()?;
            let mut model = Map::new();
            model.insert("name".into(), json!(format!("models/{id}")));
            model.insert(
                "supportedGenerationMethods".into(),
                json!(["generateContent", "streamGenerateContent", "countTokens"]),
            );
            for (from, to) in [
                ("displayName", "displayName"),
                ("maxTokens", "inputTokenLimit"),
                ("maxOutputTokens", "outputTokenLimit"),
                ("supportsThinking", "thinking"),
            ] {
                if let Some(value) = entry.get(from) {
                    model.insert(to.into(), value.clone());
                }
            }
            Some(Value::Object(model))
        })
        .collect()
}

/// 一个 `models.list[]` 条目。字段名照抄 agy（实测 1.5.20）：
/// - `displayName`：`agy models` 和选择器里显示的名字。
/// - `maxTokens` / `maxOutputTokens`：上下文总长和输出上限。agy 不认识的模型族输出只给
///   4096；只写输出上限 agy 会直接报错，所以没有上下文时不写它（`agy_direct` 保存时已拦）。
/// - `supportsThinking`：agy 才给自定义模型开放思考强度（低 / 中 / 高）。认得的模型族
///   （Gemini 等）不标也有，标了不变。
/// - `supportsImages`：agy 才让自定义模型读图片（实测 1.5.21，#10219）。不标时 `read_file`
///   读图报 `binary file type "image/jpeg" is not supported by the current model`；认得的
///   模型族（ID 含 gemini / claude / gpt）不标也能读。只有 genai 协议真把图片发给上游
///   （`functionResponse.parts[].inlineData`）；openai 协议标了只是不报错，图片字节不发，
///   模型会以为自己看过图，所以 `images` 为假（openai）时不写，行里的值照存，换回 genai 还在。
fn model_entry(id: &str, options: Option<&Value>, images: bool) -> Value {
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
    if images
        && options
            .and_then(|options| options.get("supportsImages"))
            .and_then(Value::as_bool)
            == Some(true)
    {
        entry.insert("supportsImages".into(), json!(true));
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
                          "supportsThinking": true, "supportsImages": true},
                    // 没有上下文就不写输出上限：agy 单收输出上限会报错。
                    "c": {"displayName": "", "maxOutputTokens": 8000, "supportsThinking": false,
                          "supportsImages": false},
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
                 "maxOutputTokens": 32000, "supportsThinking": true, "supportsImages": true},
                {"modelId": "c"},
            ])
        );
    }

    #[test]
    fn images_flag_is_projected_only_for_genai() {
        let gateway = |protocol: &str| {
            json!({
                "wireProtocol": protocol,
                "models": ["deepseek-v4"],
                "modelOptions": {"deepseek-v4": {"maxTokens": 128000, "supportsImages": true}},
            })
        };
        let genai = AgyProjection::of(&relay(gateway("genai")), false);
        assert_eq!(
            genai.top["models"]["list"],
            json!([{"modelId": "deepseek-v4", "maxTokens": 128000, "supportsImages": true}])
        );
        // openai：agy 不把图片发给上游，标了只会让模型以为看过图。
        let openai = AgyProjection::of(&relay(gateway("openai")), false);
        assert_eq!(
            openai.top["models"]["list"],
            json!([{"modelId": "deepseek-v4", "maxTokens": 128000}])
        );
        assert_eq!(
            openai.route_models.unwrap()["list"],
            json!([{"modelId": "deepseek-v4", "maxTokens": 128000}])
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
        assert_eq!(gateway["apiKey"], "");
    }

    /// #10365：Google 的 Gemini API 收到 `Authorization: Bearer <Key>` 一律 401。
    #[test]
    fn google_genai_sends_the_key_only_as_the_goog_header() {
        let gateway = |url: &str, protocol: &str| {
            AgyProjection::of(
                &json!({
                    "env": {"GEMINI_API_KEY": "fixture", "GOOGLE_GEMINI_BASE_URL": url},
                    "gateway": {"wireProtocol": protocol},
                }),
                false,
            )
            .top["gateway"]
                .clone()
        };
        for url in [
            "",
            GOOGLE_GEMINI_API_URL,
            "https://GenerativeLanguage.googleapis.com/v1beta/",
        ] {
            let gateway = gateway(url, "genai");
            assert_eq!(gateway["apiKey"], "", "{url}");
            assert_eq!(
                gateway["customHeaders"],
                json!({"x-goog-api-key": "fixture"}),
                "{url}"
            );
        }
        // 中转（包括路径里带着 Google 域名的）和 openai 协议照旧发 Bearer。
        for (url, protocol) in [
            (
                "https://relay.test/generativelanguage.googleapis.com",
                "genai",
            ),
            (
                "https://generativelanguage.googleapis.com.relay.test",
                "genai",
            ),
            (
                "https://generativelanguage.googleapis.com/v1beta/openai",
                "openai",
            ),
        ] {
            assert_eq!(gateway(url, protocol)["apiKey"], "fixture", "{url}");
        }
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

    #[test]
    fn genai_proxy_contract_points_at_the_proxy_and_leaves_models_to_it() {
        let route = AgyProjection::of(
            &relay(json!({"models": ["a"], "caCertPath": "", "customHeaders": {"x-team": "1"}})),
            false,
        );
        let contract = AgyProjection::proxy_contract(&route, "http://127.0.0.1:15721/", "TOKEN");
        assert_eq!(
            Value::Object(contract.top.clone()),
            json!({"gateway": {
                "enabled": true,
                "url": "http://127.0.0.1:15721/agy",
                "apiKey": "TOKEN",
                "wireProtocol": "genai",
            }})
        );
        assert!(contract.exclusive.is_empty());
        // 同协议的另一家（地址、Key、模型都不同）契约完全一样：换路由不碰客户端文件
        let other = AgyProjection::of(
            &json!({"env": {"GEMINI_API_KEY": "other", "GOOGLE_GEMINI_BASE_URL": "https://b.test"},
                "gateway": {"models": ["b"]}}),
            false,
        );
        assert_eq!(
            AgyProjection::proxy_contract(&other, "http://127.0.0.1:15721", "TOKEN").top,
            contract.top
        );
    }

    #[test]
    fn openai_proxy_contract_carries_the_route_models() {
        let route = AgyProjection::of(
            &relay(json!({"wireProtocol": "openai", "models": ["deepseek-v4"]})),
            false,
        );
        let contract = AgyProjection::proxy_contract(&route, "http://127.0.0.1:15721", "TOKEN");
        assert_eq!(contract.top["gateway"]["wireProtocol"], "openai");
        assert_eq!(contract.top["gateway"]["url"], "http://127.0.0.1:15721/agy");
        assert!(contract.top["gateway"].get("customHeaders").is_none());
        assert_eq!(contract.top["models"], route.top["models"]);
    }

    #[test]
    fn effort_variants_of_other_models_are_published_only_for_routing() {
        let row = |protocol: &str| {
            relay(json!({
                "wireProtocol": protocol,
                "models": ["a", "b"],
                "modelOptions": {"a": {"displayName": "A", "maxTokens": 128000,
                    "effortVariants": ["max", "low", "xhigh"]}},
            }))
        };
        // 直连照写原模型：agy 不认它们的后缀，上游也不认带 @ 的名字。
        let direct = AgyProjection::of(&row(WIRE_OPENAI), false);
        assert_eq!(
            direct.top["models"],
            json!({"defaultModelId": "a", "list": [
                {"modelId": "a", "displayName": "A", "maxTokens": 128000},
                {"modelId": "b"},
            ]})
        );
        // openai：契约只带变体、不带原模型，按档位强弱排；默认模型指向它的默认档位（没选
        // medium、high 时取第一个）。
        let contract = AgyProjection::proxy_contract(&direct, "http://127.0.0.1:1", "T");
        assert_eq!(contract.top["models"]["defaultModelId"], "a@effort-low");
        assert_eq!(
            contract.top["models"]["list"],
            json!([
                {"modelId": "a@effort-low", "displayName": "A (Low)", "maxTokens": 128000},
                {"modelId": "a@effort-xhigh", "displayName": "A (XHigh)", "maxTokens": 128000},
                {"modelId": "a@effort-max", "displayName": "A (Max)", "maxTokens": 128000},
                {"modelId": "b"},
            ])
        );
        // genai：thinkingLevel 支持到 xhigh，max 不发布；默认模型和它的变体排最前。
        let mut genai = row(WIRE_GENAI);
        genai["gateway"]["defaultModel"] = json!("a");
        genai["gateway"]["models"] = json!(["b", "a"]);
        let names: Vec<String> = genai_model_list(&genai).unwrap()["models"]
            .as_array()
            .unwrap()
            .iter()
            .map(|model| model["name"].as_str().unwrap().to_string())
            .collect();
        assert_eq!(
            names,
            ["models/a@effort-low", "models/a@effort-xhigh", "models/b"]
        );
    }

    #[test]
    fn direct_helium_and_flash_publish_only_levels_recognized_by_agy() {
        let levels = json!(["low", "medium", "high", "xhigh", "max"]);
        let mut row = relay(json!({
            "models": ["gemini-helium", "gemini-3.8-flash", "gemini-4-helium"],
            "modelOptions": {
                "gemini-helium": {"effortVariants": levels, "defaultEffort": "xhigh"},
                "gemini-3.8-flash": {"effortVariants": levels},
                "gemini-4-helium": {"effortVariants": levels},
            },
        }));
        let direct = AgyProjection::of(&row, false);
        assert_eq!(
            direct.top["models"]["defaultModelId"],
            "gemini-helium-xhigh"
        );
        assert_eq!(
            direct.top["models"]["list"],
            json!([
                {"modelId": "gemini-helium-low"},
                {"modelId": "gemini-helium-medium"},
                {"modelId": "gemini-helium-high"},
                {"modelId": "gemini-helium-xhigh"},
                {"modelId": "gemini-3.8-flash-low"},
                {"modelId": "gemini-3.8-flash-medium"},
                {"modelId": "gemini-3.8-flash-high"},
                {"modelId": "gemini-4-helium"},
            ])
        );
        row["gateway"]["wireProtocol"] = json!(WIRE_OPENAI);
        let openai = AgyProjection::of(&row, false);
        assert_eq!(
            openai.top["models"]["defaultModelId"],
            "gemini-helium-medium"
        );
        let mut expected = direct.top["models"]["list"].clone();
        expected
            .as_array_mut()
            .unwrap()
            .retain(|entry| entry["modelId"] != "gemini-helium-xhigh");
        assert_eq!(openai.top["models"]["list"], expected);
    }

    #[test]
    fn gemini_4_publishes_suffixed_levels_when_direct() {
        let direct = |protocol: &str, gateway: Value| {
            let mut row = relay(gateway);
            row["gateway"]["wireProtocol"] = json!(protocol);
            AgyProjection::of(&row, false).top["models"].clone()
        };
        let all = json!(["low", "medium", "high", "xhigh", "max"]);
        // 换成 `-<档位>` 的条目，选项照带；没填显示名就不写，填了的去掉原档位再加新的。
        assert_eq!(
            direct(
                WIRE_OPENAI,
                json!({
                    "models": ["gemini-4-argon", "gemini-4-neon"],
                    "modelOptions": {
                        "gemini-4-argon": {"maxTokens": 1048576,
                            "effortVariants": ["high", "low"], "defaultEffort": "low"},
                        "gemini-4-neon": {"displayName": "Neon (Medium)",
                            "effortVariants": ["high"]},
                    },
                })
            ),
            json!({"defaultModelId": "gemini-4-argon-low", "list": [
                {"modelId": "gemini-4-argon-low", "maxTokens": 1048576},
                {"modelId": "gemini-4-argon-high", "maxTokens": 1048576},
                {"modelId": "gemini-4-neon-high", "displayName": "Neon (High)"},
            ]})
        );
        // Gemini 4 中只有 Hydrogen / Neon 在 genai 下发布 xhigh，max 都不发布。
        let last = |protocol: &str, id: &str| {
            let models = direct(
                protocol,
                json!({"models": [id], "modelOptions": {id: {"effortVariants": all}}}),
            );
            let list = models["list"].as_array().unwrap().clone();
            list.last().unwrap()["modelId"]
                .as_str()
                .unwrap()
                .to_string()
        };
        assert_eq!(
            last(WIRE_GENAI, "gemini-4-hydrogen"),
            "gemini-4-hydrogen-xhigh"
        );
        assert_eq!(last(WIRE_GENAI, "gemini-4-neon"), "gemini-4-neon-xhigh");
        assert_eq!(last(WIRE_OPENAI, "gemini-4-neon"), "gemini-4-neon-high");
        assert_eq!(last(WIRE_GENAI, "gemini-4-argon"), "gemini-4-argon-high");
        assert_eq!(last(WIRE_GENAI, "gemini-4-carbon"), "gemini-4-carbon-high");
        // 选的档位直连都用不了：照写原模型。
        assert_eq!(
            direct(
                WIRE_OPENAI,
                json!({"models": ["gemini-4-argon"],
                    "modelOptions": {"gemini-4-argon": {"effortVariants": ["max"]}}})
            ),
            json!({"defaultModelId": "gemini-4-argon", "list": [{"modelId": "gemini-4-argon"}]})
        );
        // 用户自己也列了同名的档位模型：不重复。
        let models = direct(
            WIRE_GENAI,
            json!({"models": ["gemini-4-argon", "gemini-4-argon-high"],
                "modelOptions": {"gemini-4-argon": {"effortVariants": ["low", "high"]}}}),
        );
        assert_eq!(
            models["list"],
            json!([{"modelId": "gemini-4-argon-low"}, {"modelId": "gemini-4-argon-high"}])
        );
        assert_eq!(models["defaultModelId"], "gemini-4-argon-high");
    }

    /// 前端预设（`agyPresetModels.ts`）和这份选项必须一致，由 `agyPresetModels.test.ts` 比对同一个
    /// 文件。改数据时用 `CC_SWITCH_UPDATE_GOLDEN=1 cargo test gemini_4_options_match_shared_fixture`
    /// 重新生成。
    #[test]
    fn gemini_4_options_match_shared_fixture() {
        let path =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../tests/config/agyGemini4Models.json");
        let all: Map<String, Value> = GEMINI_4_PRESET_MODELS
            .iter()
            .map(|id| (id.to_string(), gemini_4_model_options(id).unwrap()))
            .collect();
        let expected = serde_json::to_string_pretty(&all).unwrap() + "\n";
        if std::env::var_os("CC_SWITCH_UPDATE_GOLDEN").is_some() {
            std::fs::write(&path, &expected).unwrap();
        }
        assert_eq!(std::fs::read_to_string(&path).unwrap(), expected);
        assert!(gemini_4_model_options("gemini-4-neon-high").is_none());
    }

    #[test]
    fn default_model_points_at_its_default_effort() {
        let row = |options: Value| {
            relay(json!({
                "wireProtocol": "openai",
                "models": ["a", "b"],
                "modelOptions": {"a": options},
            }))
        };
        let default_of = |options: Value| {
            AgyProjection::of(&row(options), false)
                .route_models
                .unwrap()["defaultModelId"]
                .as_str()
                .unwrap()
                .to_string()
        };
        // 选了默认档位就用它
        assert_eq!(
            default_of(
                json!({"effortVariants": ["low", "medium", "high"], "defaultEffort": "high"})
            ),
            "a@effort-high"
        );
        // 没选、或选的不在发布的档位里：medium，其次 high
        assert_eq!(
            default_of(json!({"effortVariants": ["low", "medium", "high"]})),
            "a@effort-medium"
        );
        assert_eq!(
            default_of(json!({"effortVariants": ["low", "high", "max"], "defaultEffort": "xhigh"})),
            "a@effort-high"
        );
        // 没变体的照旧指原模型
        assert_eq!(default_of(json!({})), "a");
    }

    #[test]
    fn variant_names_share_the_stem_of_a_level_named_model() {
        // 原名带档位：变体沿用主干，桌面版把三档收成一行
        let row = json!({"gateway": {
            "wireProtocol": "genai",
            "models": ["gemini-4-argon"],
            "modelOptions": {"gemini-4-argon": {
                "displayName": "Gemini 4 Argon (Medium)",
                "effortVariants": ["low", "high"]}},
        }});
        let names: Vec<String> = genai_model_list(&row).unwrap()["models"]
            .as_array()
            .unwrap()
            .iter()
            .map(|model| model["displayName"].as_str().unwrap().to_string())
            .collect();
        assert_eq!(names, ["Gemini 4 Argon (Low)", "Gemini 4 Argon (High)"]);
    }

    #[test]
    fn effort_labels_split_only_known_levels() {
        assert_eq!(
            split_effort_label("Gemini 4 Argon (Medium)"),
            ("Gemini 4 Argon", " (Medium)")
        );
        assert_eq!(split_effort_label("A (xhigh)"), ("A", " (xhigh)"));
        assert_eq!(split_effort_label("A (MAX)"), ("A", " (MAX)"));
        // 桌面版不认的词、没有主干的、不在末尾的都不拆
        assert_eq!(split_effort_label("A (Preview)"), ("A (Preview)", ""));
        assert_eq!(split_effort_label("A (Extra High)"), ("A (Extra High)", ""));
        assert_eq!(split_effort_label(" (Low)"), (" (Low)", ""));
        assert_eq!(split_effort_label("(Low)"), ("(Low)", ""));
        assert_eq!(split_effort_label("A (Low) x"), ("A (Low) x", ""));
        assert_eq!(split_effort_label("plain"), ("plain", ""));
    }

    #[test]
    fn effort_markers_only_match_known_levels() {
        // 后一个是旧版发布的写法
        for id in ["deepseek-v4@effort-high", "deepseek-v4@high"] {
            assert_eq!(split_effort_marker(id), Some(("deepseek-v4", "high")));
        }
        assert_eq!(split_effort_marker("deepseek-v4@effort-none"), None);
        assert_eq!(split_effort_marker("deepseek-v4-high"), None);
        assert_eq!(split_effort_marker("@effort-high"), None);
        assert_eq!(split_effort_marker("claude-sonnet-4@20250514"), None);
        assert_eq!(split_effort_marker("@high"), None);
        assert_eq!(split_effort_marker("plain"), None);
    }

    #[test]
    fn genai_model_list_mirrors_the_direct_model_table() {
        let settings = relay(json!({
            "models": ["a", "b"],
            "defaultModel": "b",
            "modelOptions": {"a": {"displayName": "A", "maxTokens": 128000,
                "maxOutputTokens": 8192, "supportsThinking": true}},
        }));
        let list = genai_model_list(&settings).unwrap();
        let models = list["models"].as_array().unwrap();
        assert_eq!(models[0]["name"], "models/b", "默认模型在最前");
        assert_eq!(
            models[1],
            json!({
                "name": "models/a",
                "supportedGenerationMethods": ["generateContent", "streamGenerateContent", "countTokens"],
                "displayName": "A",
                "inputTokenLimit": 128000,
                "outputTokenLimit": 8192,
                "thinking": true,
            })
        );
        assert!(
            genai_model_list(&relay(json!({}))).is_none(),
            "没限定模型交给上游"
        );
    }
}
