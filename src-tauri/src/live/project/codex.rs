//! Codex 的投影：供应商行 → `config.toml` 的关键字段和独有字段。
//!
//! 行的形状是 `{auth, config}`（`config` 是 TOML 文本）。投影只取关键字段。CC Switch 建的
//! 第三方卡写成 `[model_providers.custom]`：旧形态的顶层 `openai_base_url` 或顶层
//! `base_url`、旧版留下的保留 id 表（`[model_providers.openai]`）、旧版预设和旧版归一用过的
//! id，都在这里归一。用户自己起的 id（首启导入的手写配置、编辑器里改的）原样写，不归一：
//! Codex 0.168 起会话按自己记下的 id 续聊，换掉 id 就把这些会话和它们的表拆开了。
//! 行里其余内容（旧版回填进来的 MCP、projects、插件）不投影，归用户和 Codex。
//!
//! Key 写成路由表的 `experimental_bearer_token`：Codex 0.149 起自定义 provider 不再读
//! `auth.json` 里的 Key，`auth.json` 只留给官方登录。

use std::path::Path;

use serde_json::Value;
use toml_edit::{DocumentMut, InlineTable, Item, Table, TableLike, Value as TomlValue};

use crate::codex_config::{
    codex_remote_model_catalog_url_for_base, codex_uses_remote_model_catalog,
};
use crate::error::AppError;
use crate::live::floor;
use crate::live::patch::toml::{same_value, shape_error, TomlDocPatch};
use crate::live::patch::LiveWriteError;

/// CC Switch 写入的路由表 id。
pub const ROUTE_ID: &str = "custom";
/// 旧版代理官方路由写的表 id。会话按选中的 id 分桶，它让代理下的官方会话自成一桶，
/// 表一删就 resume 不了，新版不再写；live 里留着的只清理。
pub const OFFICIAL_PROXY_ROUTE_ID: &str = "cc-switch-official";
/// 把内置 openai 改道到别的地址的顶层键。
const OPENAI_BASE_URL: &str = "openai_base_url";
/// CC Switch 生成的模型目录文件名。
pub const CATALOG_FILENAME: &str = "cc-switch-model-catalog.json";
pub use super::claude::PROXY_TOKEN_PLACEHOLDER;
/// `web_search` 的禁用值。
pub const WEB_SEARCH_DISABLED: &str = "disabled";
pub const MODEL_CATALOG_JSON: &str = "model_catalog_json";

/// Codex 内置的 provider id（大小写敏感，和上游一致：`OpenAI` 是合法的自定义 id）。
const BUILT_IN_IDS: &[&str] = &[
    "amazon-bedrock",
    "amazon-bedrock-runtime",
    "gcp",
    "openai",
    "ollama",
    "lmstudio",
];
/// 这几个 id 的表会让 Codex 0.148 起整份拒绝加载（bedrock 两个和 gcp 允许覆盖）。
const RESERVED_TABLE_IDS: &[&str] = &["openai", "ollama", "lmstudio"];
/// 不写 `model_provider` 时 Codex 用的内置 provider。
const DEFAULT_PROVIDER_ID: &str = "openai";
/// 允许带覆盖表的内置 provider（上游 `validate_reserved_model_provider_ids` 放行的那几个）。
const OVERRIDABLE_BUILT_IN_IDS: &[&str] = &["amazon-bedrock", "amazon-bedrock-runtime", "gcp"];
/// 旧版把顶层 `openai_base_url` 归一成的表 id（`cc-switch`、`cc-switch-2`…）。
const LEGACY_REROUTE_ID: &str = "cc-switch";

/// 顶层的关键字段里，直接取行里值的那几个（选路、凭据、模型目录指针另算）。
pub(crate) const ROW_TOP_FIELDS: &[&str] = &[
    "model",
    "review_model",
    "model_reasoning_effort",
    "plan_mode_reasoning_effort",
];

/// 行可以带的模型字段的位置：顶层的 [`ROW_TOP_FIELDS`]，和嵌在用户表里的模型名。
pub(crate) fn model_field_paths() -> impl Iterator<Item = Vec<String>> {
    let top = ROW_TOP_FIELDS.iter().map(|key| vec![(*key).to_string()]);
    let nested = floor::CODEX_FLOOR_NESTED
        .iter()
        .map(|segments| segments.iter().map(|s| (*s).to_string()).collect());
    top.chain(nested)
}

/// [`model_field_paths`] 里的推理档位（其余是模型名）。
pub(crate) fn is_effort_field(path: &[String]) -> bool {
    path.last()
        .is_some_and(|key| key.ends_with("reasoning_effort"))
}

fn is_built_in_id(id: &str) -> bool {
    BUILT_IN_IDS.contains(&id)
}

/// 路由表的凭据从哪来。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RouteAuth {
    /// 表里声明了 `env_key`。
    EnvKey,
    /// CC Switch 把 Key 写成表的 `experimental_bearer_token`。
    Bearer,
    /// 表自己带鉴权（`auth` 命令、`aws`、`Authorization` 头、查询参数），不注入 Key。
    Headers,
    /// 没有凭据（本地服务等）。
    None,
}

/// 第三方路由表的 `requires_openai_auth`。
///
/// Codex 0.149 上这个值不决定请求用什么凭据（`env_key`、`experimental_bearer_token`
/// 优先），但决定登录界面：为 `true` 而 `auth.json` 里没有登录，Codex 会卡在登录页；为
/// `false` 而旁边留着 ChatGPT 登录，Codex 当成已登出（账号信息不显示、token 不刷新）。
/// 所以只有凭据走自己的通道（Bearer、EnvKey）时才跟着「写完后盘上有没有登录」走；
/// Headers、None 恒为 `false`，否则请求会回退去读 `auth.json` 里的官方登录，把它发给
/// 第三方地址。官方镜像形态（统一会话历史、代理的官方路由）恒为 `true`，不经过这里。
pub fn requires_openai_auth(auth: RouteAuth, login_on_disk: bool) -> bool {
    matches!(auth, RouteAuth::EnvKey | RouteAuth::Bearer) && login_on_disk
}

/// 行要求 Codex 走哪条路由。
#[derive(Debug, Clone)]
pub enum Route {
    /// 官方：不写选路，走 Codex 内置的 openai（统一会话历史时另写官方镜像表）。
    Official,
    /// 第三方：写成 `[model_providers.<id>]`，`id` 是 [`ROUTE_ID`] 或用户自己起的 id（见
    /// [`is_cc_switch_route_id`]）。`table` 已带上 Key，`requires_openai_auth` 在写入时按
    /// [`requires_openai_auth`] 现算。
    Custom {
        id: String,
        table: Table,
        auth: RouteAuth,
    },
    /// 选中 Codex 内置的其他 provider（ollama、lmstudio、bedrock、gcp），bedrock 和 gcp 可以带覆盖表。
    BuiltIn { id: String, table: Option<Table> },
    /// 第三方行里没有任何路由（只有 model、MCP 之类）：不写选路。
    Default,
}

/// 一个供应商在 `config.toml` 里拥有的键。
#[derive(Debug, Clone)]
pub struct CodexProjection {
    pub route: Route,
    /// 官方直连镜像的显式传输偏好；未设置时沿用内置 OpenAI 的默认值。
    pub official_supports_websockets: Option<bool>,
    /// 顶层关键字段（模型名、推理档位）。
    pub top: Vec<(String, TomlValue)>,
    /// 嵌在用户表里的模型名（`agents.default_subagent_model` 等）。
    pub nested: Vec<(Vec<String>, TomlValue)>,
    /// 独有字段（窗口、推理摘要能力、verbosity、行里自己写的 `web_search`）。上游拒收
    /// web_search 时写入方再把它改成 `"disabled"`。
    pub exclusive: Vec<(String, TomlValue)>,
}

/// 投影的输入。
pub struct RowInput<'a> {
    /// 供应商行的 `settings_config`（`{auth, config}`）。
    pub settings: &'a Value,
    /// 官方卡（`category == "official"`，或按 `is_codex_official_provider` 认出来的）。
    pub official: bool,
    /// 代理注入凭据的 OAuth 卡（xai_oauth、github_copilot…）：本来就没有 Key，行里的
    /// `requires_openai_auth = true` 是旧模板留下的。
    pub proxy_injected_oauth: bool,
}

fn config_error(zh: impl Into<String>, en: impl Into<String>) -> AppError {
    AppError::localized("provider.codex.config.invalid", zh.into(), en.into())
}

impl CodexProjection {
    pub fn of(input: &RowInput<'_>) -> Result<Self, AppError> {
        let settings = input
            .settings
            .as_object()
            .ok_or_else(|| AppError::Config("Codex 供应商配置必须是 JSON 对象".to_string()))?;
        if !settings.contains_key("auth") {
            return Err(AppError::Config(
                "Codex 供应商配置缺少 'auth' 字段".to_string(),
            ));
        }
        let config_text = settings.get("config").and_then(Value::as_str).unwrap_or("");
        let doc = config_text.parse::<DocumentMut>().map_err(|err| {
            config_error(
                format!("供应商的 Codex config.toml 无法解析：{err}"),
                format!("The provider's Codex config.toml cannot be parsed: {err}"),
            )
        })?;

        let mut top: Vec<(String, TomlValue)> = ROW_TOP_FIELDS
            .iter()
            .filter_map(|key| {
                let value = doc.get(key)?.as_value()?.clone();
                Some(((*key).to_string(), undecorated(value)))
            })
            .collect();
        // 行里自己指定的模型目录（用户管理的文件）照写；指向 CC Switch 自己目录的不算，
        // 那个指针由写入方按有没有生成目录决定。
        if let Some(pointer) = foreign_catalog(&doc) {
            top.push((MODEL_CATALOG_JSON.to_string(), undecorated(pointer.clone())));
        }
        let nested = floor::CODEX_FLOOR_NESTED
            .iter()
            .filter_map(|segments| {
                let value = value_at(doc.as_table(), segments)?.clone();
                Some((
                    segments.iter().map(|s| (*s).to_string()).collect(),
                    undecorated(value),
                ))
            })
            .collect();
        let exclusive = floor::CODEX_EXCLUSIVE_TOP
            .iter()
            .filter_map(|key| {
                let value = doc.get(key)?.as_value()?.clone();
                Some(((*key).to_string(), undecorated(value)))
            })
            .collect();

        let route = if input.official {
            Route::Official
        } else {
            third_party_route(&doc, input)?
        };
        if codex_uses_remote_model_catalog(input.settings)
            && matches!(&route, Route::Custom { table, .. } if table.contains_key("model_catalog_url"))
        {
            top.retain(|(key, _)| key != MODEL_CATALOG_JSON);
        }
        Ok(Self {
            route,
            official_supports_websockets: if input.official {
                official_websocket_preference(&doc)
            } else {
                None
            },
            top,
            nested,
            exclusive,
        })
    }

    /// 行里写没写这个模型字段（位置见 [`model_field_paths`]）。
    pub(crate) fn has_model_field(&self, path: &[String]) -> bool {
        self.top.iter().any(|(key, _)| path == [key.as_str()])
            || self.nested.iter().any(|(nested, _)| nested == path)
    }

    /// 给模型目录和 `web_search` 判定用的归一化配置：选路、路由表地址、模型名、窗口。
    /// 这两个判定按「Codex 实际会用的地址和模型」算，和行里原来的写法无关。
    pub fn catalog_input_text(&self) -> String {
        let mut doc = DocumentMut::new();
        for (key, value) in self.top.iter().chain(&self.exclusive) {
            doc[key.as_str()] = Item::Value(value.clone());
        }
        if let Route::Custom { id, table, .. } = &self.route {
            doc["model_provider"] = toml_edit::value(id.as_str());
            let mut providers = Table::new();
            providers.set_implicit(true);
            providers.insert(id, Item::Table(table.clone()));
            doc["model_providers"] = Item::Table(providers);
        }
        doc.to_string()
    }
}

/// 只读取官方镜像的传输布尔值，不采纳行里的地址、协议或认证字段。
pub fn official_websocket_preference(doc: &DocumentMut) -> Option<bool> {
    doc.get("model_providers")?
        .as_table_like()?
        .get(ROUTE_ID)?
        .as_table_like()?
        .get("supports_websockets")?
        .as_bool()
}

fn undecorated(mut value: TomlValue) -> TomlValue {
    value.decor_mut().clear();
    value
}

fn value_at<'a>(root: &'a Table, segments: &[&str]) -> Option<&'a TomlValue> {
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

/// 行里的表（标准表或内联表）转成标准表，去掉原来的空白和注释。
fn to_table(item: &Item) -> Option<Table> {
    let mut table = match item {
        Item::Table(table) => table.clone(),
        Item::Value(TomlValue::InlineTable(inline)) => inline.clone().into_table(),
        _ => return None,
    };
    table.decor_mut().clear();
    table.set_implicit(false);
    table.set_dotted(false);
    for (_, value) in table.iter_mut() {
        if let Some(value) = value.as_value_mut() {
            value.decor_mut().clear();
        }
    }
    table.sort_values_by(|_, _, _, _| std::cmp::Ordering::Equal);
    Some(table)
}

fn table_bool(table: &dyn TableLike, key: &str) -> bool {
    table.get(key).and_then(Item::as_bool).unwrap_or(false)
}

fn declares_authorization_header(item: Option<&Item>) -> bool {
    item.and_then(Item::as_table_like).is_some_and(|table| {
        table
            .iter()
            .any(|(key, _)| key.eq_ignore_ascii_case("authorization"))
    })
}

/// Codex 决定给不给模型生图工具时看的请求头：没有 ChatGPT 登录时，当前 provider 表的
/// `http_headers` 里要有它且非空（codex-rs `uses_openai_actor_authorization`，0.180 实测）。
/// 它只是给客户端看的标记，不是凭据。
pub const ACTOR_AUTHORIZATION_HEADER: &str = "x-openai-actor-authorization";

/// 表里配的 [`ACTOR_AUTHORIZATION_HEADER`]；和 Codex 一样不分大小写，空值不算。
pub fn actor_authorization(table: &dyn TableLike) -> Option<&str> {
    table
        .get("http_headers")?
        .as_table_like()?
        .iter()
        .find(|(key, _)| key.eq_ignore_ascii_case(ACTOR_AUTHORIZATION_HEADER))
        .and_then(|(_, value)| value.as_str())
        .filter(|value| !value.trim().is_empty())
}

/// 表自己带的凭据来源。`requires_openai_auth = true` 时 `Authorization` 头不算：官方
/// 登录会在头之后覆盖它（Codex 0.149），只有注入的 Key 能挡住回退。
fn declared_auth(table: &dyn TableLike) -> Option<RouteAuth> {
    if table.get("env_key").is_some() {
        return Some(RouteAuth::EnvKey);
    }
    if table.get("auth").is_some() || table.get("aws").is_some() {
        return Some(RouteAuth::Headers);
    }
    let requires = table_bool(table, "requires_openai_auth");
    if !requires
        && (declares_authorization_header(table.get("http_headers"))
            || declares_authorization_header(table.get("env_http_headers")))
    {
        return Some(RouteAuth::Headers);
    }
    None
}

/// 是不是 CC Switch 自己用过的路由 id：现在写的 `custom`、旧版代理官方路由、旧版把顶层
/// `openai_base_url` 归一成的 `cc-switch`（`cc-switch-N`）、旧版预设的 id（会话已经被
/// 迁到 custom 组，见 `codex_history_migration`）。行里选的是这些 id 时写成 custom；
/// 别的 id 是用户自己起的，原样写。
pub fn is_cc_switch_route_id(id: &str) -> bool {
    id == ROUTE_ID
        || id == OFFICIAL_PROXY_ROUTE_ID
        || id == LEGACY_REROUTE_ID
        || id
            .strip_prefix(LEGACY_REROUTE_ID)
            .and_then(|rest| rest.strip_prefix('-'))
            .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
        || crate::codex_history_migration::is_known_cc_switch_legacy_codex_model_provider_id(id)
}

fn third_party_route(doc: &DocumentMut, input: &RowInput<'_>) -> Result<Route, AppError> {
    // 配置整个是空的却带着 Key：没有地方放 Key，也不知道该发到哪。
    if doc.as_table().is_empty() && row_key(doc, None, input).is_some() {
        return Err(AppError::localized(
            "provider.codex.config.missing",
            "Codex 第三方供应商缺少 config.toml 配置，无法写入 bearer token",
            "Codex third-party provider is missing config.toml, cannot write bearer token",
        ));
    }
    let providers = doc.get("model_providers").and_then(Item::as_table_like);
    let selector = non_empty_str(doc.get("model_provider"));
    let row_table = |id: &str| providers.and_then(|p| p.get(id)).and_then(to_table);

    let (table, fallback_name, route_id) = match selector.as_deref() {
        Some(id) if !is_built_in_id(id) => match row_table(id) {
            Some(table) => {
                // 代理注入登录的卡（Copilot、xAI…）是 CC Switch 管的，也写 custom。
                let route_id = if input.proxy_injected_oauth || is_cc_switch_route_id(id) {
                    ROUTE_ID
                } else {
                    id
                };
                (table, id.to_string(), route_id.to_string())
            }
            None => {
                return Err(AppError::localized(
                    "provider.codex.config.no_custom_provider",
                    format!("Codex 配置选择了 model_provider = \"{id}\"，但没有对应的 [model_providers.{id}] 表"),
                    format!("The Codex config selects model_provider = \"{id}\" but has no [model_providers.{id}] table"),
                ))
            }
        },
        // 旧版留下的保留 id 表：Codex 整份拒绝加载，按内容改写成 custom。
        Some(id) if RESERVED_TABLE_IDS.contains(&id) && row_table(id).is_some() => {
            let mut table = row_table(id).expect("checked above");
            table.insert("wire_api", toml_edit::value("responses"));
            (table, "Custom".to_string(), ROUTE_ID.to_string())
        }
        // 旧形态：内置 openai 加顶层 openai_base_url 改道。
        None | Some("openai") => match non_empty_str(doc.get("openai_base_url")) {
            Some(base_url) => {
                let mut table = Table::new();
                table.insert("name", toml_edit::value("Custom"));
                table.insert("base_url", toml_edit::value(base_url));
                table.insert("wire_api", toml_edit::value("responses"));
                (table, "Custom".to_string(), ROUTE_ID.to_string())
            }
            // 旧形态：没有选路，地址直接写在顶层 `base_url`（Codex 不认，代理认）。不收进
            // 路由表的话，存行时它作为关键字段被剥掉、再也写不回来（#8039）。
            None if selector.is_none() => match non_empty_str(doc.get("base_url")) {
                Some(base_url) => {
                    let mut table = Table::new();
                    table.insert("name", toml_edit::value("Custom"));
                    table.insert("base_url", toml_edit::value(base_url));
                    table.insert("wire_api", toml_edit::value("responses"));
                    (table, "Custom".to_string(), ROUTE_ID.to_string())
                }
                None => return default_route(doc, input),
            },
            None => return built_in_route("openai", providers, doc, input),
        },
        Some(id) => return built_in_route(id, providers, doc, input),
    };
    custom_route(route_id, table, &fallback_name, doc, input)
}

/// 行的 Key：`auth.OPENAI_API_KEY`，或者直接写在配置里的 `experimental_bearer_token`
/// （路由表里的优先，其次顶层）。
fn row_key(doc: &DocumentMut, table: Option<&Table>, input: &RowInput<'_>) -> Option<String> {
    input
        .settings
        .get("auth")
        .and_then(|auth| auth.get("OPENAI_API_KEY"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|key| !key.is_empty())
        .map(str::to_string)
        .or_else(|| table.and_then(|table| non_empty_str(table.get("experimental_bearer_token"))))
        .or_else(|| non_empty_str(doc.get("experimental_bearer_token")))
}

const KEYLESS_FALLBACK_ERROR: &str = "provider.codex.config.official_auth_fallback";

/// 是不是 [`keyless_fallback_error`]：行没有 Key，却会回退去用 `auth.json` 里的登录。
pub fn is_keyless_fallback(error: &AppError) -> bool {
    matches!(error, AppError::Localized { key, .. } if *key == KEYLESS_FALLBACK_ERROR)
}

fn keyless_fallback_error() -> AppError {
    AppError::localized(
        KEYLESS_FALLBACK_ERROR,
        "该 Codex 配置没有可用的 API 密钥，而 requires_openai_auth = true（或顶层 openai_base_url）会让 Codex 回退使用 auth.json 里的登录凭据访问第三方地址。请为供应商填写 API 密钥，或移除该回退指令",
        "This Codex config has no usable API key, and requires_openai_auth = true (or a top-level openai_base_url) would make Codex fall back to whatever login auth.json holds for a third-party route. Add an API key to the provider or remove the fallback directive",
    )
}

fn custom_route(
    id: String,
    mut table: Table,
    fallback_name: &str,
    doc: &DocumentMut,
    input: &RowInput<'_>,
) -> Result<Route, AppError> {
    if non_empty_str(table.get("name")).is_none() {
        table.insert("name", toml_edit::value(fallback_name));
    }
    let key = row_key(doc, Some(&table), input);
    let auth = match declared_auth(&table) {
        Some(declared) => declared,
        None => match key {
            Some(key) => {
                table.insert("experimental_bearer_token", toml_edit::value(key));
                RouteAuth::Bearer
            }
            None => {
                let requires = table_bool(&table, "requires_openai_auth");
                let rerouted =
                    doc.get("openai_base_url").is_some() && doc.get("model_providers").is_none();
                if (requires || rerouted) && !input.proxy_injected_oauth {
                    return Err(keyless_fallback_error());
                }
                if table.get("query_params").is_some()
                    || declares_authorization_header(table.get("http_headers"))
                    || declares_authorization_header(table.get("env_http_headers"))
                {
                    RouteAuth::Headers
                } else {
                    RouteAuth::None
                }
            }
        },
    };
    if matches!(auth, RouteAuth::Headers | RouteAuth::None) {
        table.remove("requires_openai_auth");
    }
    if codex_uses_remote_model_catalog(input.settings) {
        table.remove("model_catalog_json");
        if let Some(base) = non_empty_str(table.get("base_url")) {
            let catalog_url = codex_remote_model_catalog_url_for_base(&base)?;
            table.insert("model_catalog_url", toml_edit::value(catalog_url));
        }
    }
    Ok(Route::Custom { id, table, auth })
}

fn built_in_route(
    id: &str,
    providers: Option<&dyn TableLike>,
    doc: &DocumentMut,
    input: &RowInput<'_>,
) -> Result<Route, AppError> {
    // 内置 openai 没有改道，就是官方地址：带 Key 没地方放，不带 Key 会用官方登录。
    if id == "openai" {
        return match row_key(doc, None, input) {
            Some(_) => Err(no_token_slot_error()),
            None => Err(keyless_fallback_error()),
        };
    }
    let table = OVERRIDABLE_BUILT_IN_IDS
        .contains(&id)
        .then(|| providers.and_then(|p| p.get(id)).and_then(to_table))
        .flatten();
    Ok(Route::BuiltIn {
        id: id.to_string(),
        table,
    })
}

fn no_token_slot_error() -> AppError {
    AppError::localized(
        "provider.codex.config.no_custom_provider",
        "Codex 第三方配置必须包含自定义 model_providers 条目以承载 API 密钥（Codex 不识别顶层 experimental_bearer_token）",
        "A Codex third-party config must define a custom model_providers entry to carry the API key (Codex ignores a top-level experimental_bearer_token)",
    )
}

/// 没有任何路由的第三方行（只改模型、MCP 的卡）：有意放行，Codex 继续用内置 openai
/// 和它自己的登录。行里即使带着 Key 也用不上（没有第三方地址可发），不写进 live。
fn default_route(_doc: &DocumentMut, _input: &RowInput<'_>) -> Result<Route, AppError> {
    Ok(Route::Default)
}

/// 写进 `config.toml` 的路由。
#[derive(Debug, Clone)]
pub enum RouteWrite {
    /// 官方直连：不写选路。live 里已有 custom 表时改写成休眠形态（官方地址、走官方登录）：
    /// Codex 按 provider id 给会话分桶，表一删，第三方的旧会话就 resume 不了；但直连模式下
    /// 本地代理不跑（退回直连会停掉它），表里再写代理地址只会让旧会话一直重连。
    Official,
    /// 官方直连且开了「统一会话历史」：选路写 custom，表是官方镜像（认证走官方登录）。
    OfficialMirror { supports_websockets: bool },
    /// 第三方（直连或代理契约）：选路写 custom。
    Custom(Table),
    /// 直连用户自己起 id 的第三方卡：选路和表都用这个 id。live 里已有 custom 表时和官方
    /// 直连一样改成休眠形态（不留上一家的真实 Key）。
    Own {
        id: String,
        table: Table,
        dormant_base_url: String,
    },
    /// Codex 内置的其他 provider。
    BuiltIn { id: String, table: Option<Table> },
    /// 第三方行没有路由：不写选路。
    Default,
    /// 代理的官方路由，客户端带自己的登录。写法和官方直连对齐，进出代理不换会话的桶：
    /// 没开「统一会话历史」时不写选路，顶层 `openai_base_url` 把内置 openai 改道到代理
    /// （会话仍记在 `openai` 下）；开了时写 custom 官方镜像表，指向代理。
    OfficialProxy { base_url: String, unified: bool },
}

impl RouteWrite {
    fn selector(&self) -> Option<&str> {
        match self {
            Self::Official | Self::Default => None,
            Self::OfficialMirror { .. } | Self::Custom(_) => Some(ROUTE_ID),
            Self::BuiltIn { id, .. } | Self::Own { id, .. } => Some(id),
            Self::OfficialProxy { unified, .. } => unified.then_some(ROUTE_ID),
        }
    }

    /// 要写进顶层 `openai_base_url` 的地址（只有代理的官方路由、没开统一会话历史时有）。
    fn openai_base_url(&self) -> Option<&str> {
        match self {
            Self::OfficialProxy {
                base_url,
                unified: false,
            } => Some(base_url),
            _ => None,
        }
    }
}

/// 官方镜像表：`name = "OpenAI"`、认证走官方登录。统一会话历史和代理的官方路由用。
pub fn official_mirror_table(base_url: Option<&str>, supports_websockets: bool) -> Table {
    let mut table = Table::new();
    table.insert("name", toml_edit::value("OpenAI"));
    table.insert("requires_openai_auth", toml_edit::value(true));
    table.insert("supports_websockets", toml_edit::value(supports_websockets));
    table.insert("wire_api", toml_edit::value("responses"));
    if let Some(base_url) = base_url {
        table.insert("base_url", toml_edit::value(base_url.trim_end_matches('/')));
    }
    table
}

/// 指向本地代理的第三方路由表（代理契约和官方直连的休眠表共用）。
pub fn proxy_route_table(name: &str, base_url: &str, requires_openai_auth: bool) -> Table {
    let mut table = Table::new();
    table.insert("name", toml_edit::value(name));
    table.insert("base_url", toml_edit::value(base_url));
    table.insert("wire_api", toml_edit::value("responses"));
    table.insert(
        "experimental_bearer_token",
        toml_edit::value(PROXY_TOKEN_PLACEHOLDER),
    );
    if requires_openai_auth {
        table.insert("requires_openai_auth", toml_edit::value(true));
    }
    table
}

/// 一张能证明是 CC Switch 写进去的 provider 表：id 和地址都对得上某个供应商行的投影。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KnownTable {
    pub id: String,
    pub base_url: String,
}

/// Codex `config.toml` 的补丁：只改关键字段和独有字段，其余字节不碰。
#[derive(Debug, Clone)]
pub struct CodexConfigPatch {
    /// 顶层关键字段的目标值。
    pub top: Vec<(String, TomlValue)>,
    pub nested: Vec<(Vec<String>, TomlValue)>,
    /// 独有字段的目标值（含 `web_search`）。
    pub exclusive: Vec<(String, TomlValue)>,
    /// 上一家带进来的独有字段：live 里的值还相同才删。
    pub outgoing: Vec<(String, TomlValue)>,
    /// 不清的模型字段：重写正在用的同一张卡时，行里没写的留着 live 的值。
    pub keep: Vec<Vec<String>>,
    pub route: RouteWrite,
    /// 生成了模型目录：行里没有自己的指针时，`model_catalog_json` 写成 CC Switch 的目录。
    pub catalog: bool,
    /// 旧版按别的 id 写进去的表，能证明是 CC Switch 写的就删掉（里面可能有真实 Key）。
    pub retired: Vec<KnownTable>,
}

impl TomlDocPatch for CodexConfigPatch {
    fn apply_to(&self, path: &Path, doc: &mut DocumentMut) -> Result<(), LiveWriteError> {
        Self::apply_to(self, path, doc)
    }
}

/// 原位改值：已有就沿用原来的空白和行尾注释，没有就追加。
fn put_value(table: &mut dyn TableLike, key: &str, value: &TomlValue) {
    match table.get_mut(key) {
        Some(Item::Value(slot)) => {
            let decor = slot.decor().clone();
            *slot = value.clone();
            *slot.decor_mut() = decor;
        }
        Some(slot) => *slot = Item::Value(value.clone()),
        None => {
            table.insert(key, Item::Value(value.clone()));
        }
    }
}

fn is_cc_switch_catalog(value: &str) -> bool {
    Path::new(value).file_name().and_then(|name| name.to_str()) == Some(CATALOG_FILENAME)
}

/// cc-switch 接管 `model_catalog_json` 时写入的指针值。
///
/// 新版 Codex 在解析自定义权限档位（如校验 `default_permissions`）时会重读
/// config.toml，并把该字段按绝对路径反序列化——裸相对文件名在那里被拒
/// （`AbsolutePathBuf deserialized without a base path`），对配了自定义
/// default_permissions 的用户表现为 plan 模式 turn/start 硬失败。写绝对路径，
/// 启动读取器（相对路径按配置目录解析）与严格重读器就都认这个指针。
///
/// 例外：对宿主 OS 不是绝对路径的目录、或只有 WSL 侧 Codex 会读的 Windows UNC
/// 目录（`\\wsl.localhost\...`）——绝对形态对读取器无意义，保留裸文件名由
/// Codex 按自己的配置目录解析（#3614）。
pub(crate) fn catalog_pointer_value(config_dir: &Path) -> String {
    let catalog_path = config_dir.join(CATALOG_FILENAME);
    let text = catalog_path.to_string_lossy();
    let is_unc = text.starts_with(r"\\") || text.starts_with("//");
    if is_unc || !catalog_path.is_absolute() {
        return CATALOG_FILENAME.to_string();
    }
    text.into_owned()
}

/// Codex 桌面端「在 WSL 中运行 Codex」的开关（`[desktop]` 表，桌面端自己写）。
const DESKTOP_RUNS_CODEX_IN_WSL: &str = "runCodexInWindowsSubsystemForLinux";

/// 按 live 文档决定指针值：桌面端开了「在 WSL 中运行」时，Windows 目录里的这份配置由
/// WSL 里的 Linux 版 Codex 读（`CODEX_HOME` 经 `WSLENV` 转成 `/mnt/c/...`），
/// `C:\...` 在那边是相对路径，拼到配置目录后找不到文件，桌面端启动即报 os error 2
/// （#9375）。没有对两边都绝对的写法，只能保裸文件名；其余情况见 [`catalog_pointer_value`]。
/// 只在 Windows 宿主上看这个开关：别的系统上没有 WSL 侧读取方，从 Windows 同步来的配置
/// 带着开关也照写绝对指针，免得重新撞上 #7294。
fn catalog_pointer_for(config_dir: &Path, doc: &DocumentMut) -> String {
    let runs_in_wsl = cfg!(windows)
        && doc
            .get("desktop")
            .and_then(Item::as_table_like)
            .and_then(|desktop| desktop.get(DESKTOP_RUNS_CODEX_IN_WSL))
            .and_then(Item::as_bool)
            .unwrap_or(false);
    if runs_in_wsl {
        return CATALOG_FILENAME.to_string();
    }
    catalog_pointer_value(config_dir)
}

/// 去掉行里自己指定的模型目录指针（[`row_catalog_pointer`]），其余内容原样；行里没有时为
/// `None`。
pub fn without_row_catalog(config_text: &str) -> Option<String> {
    let mut doc = config_text.parse::<DocumentMut>().ok()?;
    foreign_catalog(&doc)?;
    doc.remove(MODEL_CATALOG_JSON);
    Some(doc.to_string())
}

/// 顶层指向别的目录（不是 CC Switch 生成的那个）的 `model_catalog_json`。
pub fn foreign_catalog(doc: &DocumentMut) -> Option<&TomlValue> {
    doc.get(MODEL_CATALOG_JSON)
        .and_then(Item::as_value)
        .filter(|value| {
            value
                .as_str()
                .is_some_and(|path| !is_cc_switch_catalog(path))
        })
}

/// live 的 `model_catalog_json` 指向 CC Switch 生成的目录：新启动的 Codex 读的是它。
pub fn live_catalog_is_ours(config_text: &str) -> bool {
    config_text.parse::<DocumentMut>().ok().is_some_and(|doc| {
        doc.get(MODEL_CATALOG_JSON)
            .and_then(Item::as_str)
            .is_some_and(is_cc_switch_catalog)
    })
}

/// 行里自己指定的模型目录指针（投影的 `top` 只收不是 CC Switch 的指针）。它和别的关键
/// 字段一样只属于这一家：切到别家时第 1 步清掉。
pub fn row_catalog_pointer(top: &[(String, TomlValue)]) -> Option<&(String, TomlValue)> {
    top.iter().find(|(key, _)| key == MODEL_CATALOG_JSON)
}

impl CodexConfigPatch {
    pub fn apply_to(&self, path: &Path, doc: &mut DocumentMut) -> Result<(), LiveWriteError> {
        let target_top: Vec<&str> = self
            .top
            .iter()
            .chain(&self.exclusive)
            .map(|(key, _)| key.as_str())
            .collect();
        let selector = self.route.selector();
        // 第 4 步选路要写的顶层键。
        let route_keys: Vec<&str> = selector
            .map(|_| "model_provider")
            .into_iter()
            .chain(self.route.openai_base_url().map(|_| OPENAI_BASE_URL))
            .collect();
        let root = doc.as_table_mut();

        // 1. 清空顶层关键字段。目标里也有的（含选路要写的）留给后面原位改值。模型目录指针
        //    同样不论原来指向哪里：要写 CC Switch 的目录时留给第 5 步原位改值，否则删掉。
        let doomed: Vec<String> = root
            .iter()
            .map(|(key, _)| key.to_string())
            .filter(|key| {
                floor::CODEX_FLOOR_TOP.contains(&key.as_str())
                    && !target_top.contains(&key.as_str())
                    && !route_keys.contains(&key.as_str())
                    && !self.keep.iter().any(|path| *path == [key.as_str()])
            })
            .collect();
        for key in doomed {
            if key == MODEL_CATALOG_JSON && self.catalog {
                continue;
            }
            root.remove(&key);
        }

        // 2. 嵌在用户表里的模型名：只清这几个键，表里的其他设置不动。
        for segments in floor::CODEX_FLOOR_NESTED {
            let (last, parents) = segments.split_last().expect("nested paths");
            let targeted = self
                .nested
                .iter()
                .map(|(path, _)| path)
                .chain(&self.keep)
                .any(|path| path.iter().map(String::as_str).eq(segments.iter().copied()));
            if targeted {
                continue;
            }
            let mut current: Option<&mut dyn TableLike> = Some(root as &mut dyn TableLike);
            for segment in parents {
                current = current
                    .and_then(|table| table.get_mut(segment))
                    .and_then(Item::as_table_like_mut);
            }
            if let Some(table) = current {
                table.remove(last);
            }
        }

        // 3. 上一家带进来的独有字段：值还相同才删。关键字段第 1 步已经清过（旧版契约里记着的
        //    模型目录指针也在这里跳过）。
        for (key, value) in &self.outgoing {
            if target_top.contains(&key.as_str()) || floor::CODEX_FLOOR_TOP.contains(&key.as_str())
            {
                continue;
            }
            let matches = root
                .get(key)
                .and_then(Item::as_value)
                .is_some_and(|current| same_value(current, value));
            if matches {
                root.remove(key);
            }
        }

        // 4. 选路和路由表。
        self.write_route(path, doc)?;
        let root = doc.as_table_mut();

        // 5. 目标值：已有就原位改，没有就追加。
        for (key, value) in self.top.iter().chain(&self.exclusive) {
            put_value(root, key, value);
        }
        for (segments, value) in &self.nested {
            let (last, parents) = segments.split_last().expect("nested paths");
            let mut current: &mut dyn TableLike = root;
            for (depth, segment) in parents.iter().enumerate() {
                if !current.contains_key(segment) {
                    current.insert(segment, Item::Table(Table::new()));
                }
                current = current
                    .get_mut(segment)
                    .and_then(Item::as_table_like_mut)
                    .ok_or_else(|| shape_error(path, &segments[..=depth]))?;
            }
            put_value(current, last, value);
        }
        let row_pointer = self.top.iter().any(|(key, _)| key == MODEL_CATALOG_JSON);
        if self.catalog && !row_pointer {
            // 见 [`catalog_pointer_for`]：原生绝对目录写绝对指针，WSL 形态或桌面端在 WSL 里
            // 跑 Codex 时保裸文件名。
            let pointer = path.parent().map_or_else(
                || CATALOG_FILENAME.to_string(),
                |dir| catalog_pointer_for(dir, doc),
            );
            put_value(
                doc.as_table_mut(),
                MODEL_CATALOG_JSON,
                &TomlValue::from(pointer),
            );
        }

        check_effective_route(doc, selector)
    }

    fn write_route(&self, path: &Path, doc: &mut DocumentMut) -> Result<(), LiveWriteError> {
        let root = doc.as_table_mut();
        match self.route.selector() {
            Some(id) => put_value(root, "model_provider", &TomlValue::from(id)),
            None => {
                root.remove("model_provider");
            }
        }
        if let Some(base_url) = self.route.openai_base_url() {
            put_value(root, OPENAI_BASE_URL, &TomlValue::from(base_url));
        }

        let referenced = profile_selectors(root);
        let container_inline = matches!(root.get("model_providers"), Some(Item::Value(_)));
        let Some(container) = root.get_mut("model_providers") else {
            // 没有 model_providers：只有要写表时才建。
            let owned = self.owned_table();
            if let Some((id, table)) = owned {
                let mut providers = Table::new();
                providers.set_implicit(true);
                providers.insert(id, Item::Table(table));
                root.insert("model_providers", Item::Table(providers));
            }
            return Ok(());
        };
        let providers = container
            .as_table_like_mut()
            .ok_or_else(|| shape_error(path, &["model_providers".to_string()]))?;

        // 旧版留下的保留 id 表会让 Codex 整份拒绝加载：能证明是 CC Switch 写的删掉，
        // 其余按原样改名成 cc-switch-N（不知道用户在乎其中哪些键）。
        for id in RESERVED_TABLE_IDS {
            let Some(item) = providers.get(id) else {
                continue;
            };
            if item.as_table_like().is_none() {
                continue;
            }
            let item = providers.remove(id).expect("present");
            if self.is_retired(id, &item) || holds_placeholder(&item) {
                continue;
            }
            let renamed = first_free_id(providers, LEGACY_REROUTE_ID);
            providers.insert(&renamed, item);
        }

        // 旧版按别的 id 写进去的表（含旧版代理官方路由表）、残留的代理占位表。被 profile
        // 引用的不动。
        let doomed: Vec<String> = providers
            .iter()
            .filter(|(id, item)| {
                *id != ROUTE_ID
                    && Some(*id) != self.route.selector()
                    && !referenced.iter().any(|name| name == id)
                    && (*id == OFFICIAL_PROXY_ROUTE_ID
                        || holds_placeholder(item)
                        || self.is_retired(id, item))
            })
            .map(|(id, _)| id.to_string())
            .collect();
        for id in doomed {
            providers.remove(&id);
        }

        match &self.route {
            RouteWrite::Official => {
                if providers.contains_key(ROUTE_ID) {
                    // 休眠表不指向本地代理：退回直连时代理已经停了，旧会话打到没人监听的
                    // 端口会一直重连。指向官方后，官方模型的旧会话照常可用，第三方模型拿到
                    // 的是上游明确的报错。
                    let dormant = official_mirror_table(None, false);
                    put_table(providers, ROUTE_ID, dormant, container_inline);
                }
            }
            RouteWrite::Default | RouteWrite::BuiltIn { table: None, .. } => {
                // custom 表是 CC Switch 的，没人选它了也留着（改成不带真实 Key 的休眠形态
                // 由切回官方负责）：这里保持原样，只保证不留真实 Key。
                if let Some(item) = providers.get_mut(ROUTE_ID) {
                    if let Some(table) = item.as_table_like_mut() {
                        table.remove("experimental_bearer_token");
                    }
                }
            }
            RouteWrite::BuiltIn {
                id,
                table: Some(table),
            } => {
                put_table(providers, id, table.clone(), container_inline);
            }
            RouteWrite::OfficialMirror {
                supports_websockets,
            } => {
                put_table(
                    providers,
                    ROUTE_ID,
                    official_mirror_table(None, *supports_websockets),
                    container_inline,
                );
            }
            RouteWrite::Custom(table) => {
                put_table(providers, ROUTE_ID, table.clone(), container_inline);
            }
            RouteWrite::Own {
                id,
                table,
                dormant_base_url,
            } => {
                put_table(providers, id, table.clone(), container_inline);
                if providers.contains_key(ROUTE_ID) {
                    let dormant = proxy_route_table(ROUTE_ID, dormant_base_url, false);
                    put_table(providers, ROUTE_ID, dormant, container_inline);
                }
            }
            RouteWrite::OfficialProxy {
                base_url,
                unified: false,
            } => {
                // 之前第三方路由留下的 custom 表改成休眠形态（同样指向本地代理）。
                if providers.contains_key(ROUTE_ID) {
                    let dormant = proxy_route_table(ROUTE_ID, base_url, false);
                    put_table(providers, ROUTE_ID, dormant, container_inline);
                }
            }
            RouteWrite::OfficialProxy {
                base_url,
                unified: true,
            } => {
                put_table(
                    providers,
                    ROUTE_ID,
                    official_mirror_table(Some(base_url), false),
                    container_inline,
                );
            }
        }

        if providers.is_empty() {
            root.remove("model_providers");
        }
        Ok(())
    }

    /// 没有 `model_providers` 时要新建的那张表。
    fn owned_table(&self) -> Option<(&str, Table)> {
        match &self.route {
            RouteWrite::Custom(table) => Some((ROUTE_ID, table.clone())),
            RouteWrite::OfficialMirror {
                supports_websockets,
            } => Some((ROUTE_ID, official_mirror_table(None, *supports_websockets))),
            RouteWrite::OfficialProxy {
                base_url,
                unified: true,
            } => Some((ROUTE_ID, official_mirror_table(Some(base_url), false))),
            RouteWrite::BuiltIn {
                id,
                table: Some(table),
            }
            | RouteWrite::Own { id, table, .. } => Some((id.as_str(), table.clone())),
            _ => None,
        }
    }

    fn is_retired(&self, id: &str, item: &Item) -> bool {
        let base_url = item
            .as_table_like()
            .and_then(|table| non_empty_str(table.get("base_url")));
        self.retired
            .iter()
            .any(|known| known.id == id && base_url.as_deref() == Some(known.base_url.as_str()))
    }
}

fn holds_placeholder(item: &Item) -> bool {
    item.as_table_like()
        .and_then(|table| table.get("experimental_bearer_token"))
        .and_then(Item::as_str)
        == Some(PROXY_TOKEN_PLACEHOLDER)
}

fn first_free_id(providers: &dyn TableLike, base: &str) -> String {
    let mut candidate = base.to_string();
    let mut suffix = 2usize;
    while providers.contains_key(&candidate) {
        candidate = format!("{base}-{suffix}");
        suffix += 1;
    }
    candidate
}

/// 按容器原来的形式写表：内联容器（或原来就是内联表）写内联表，否则写标准表，并留在
/// 原来的位置。
fn put_table(providers: &mut dyn TableLike, id: &str, table: Table, container_inline: bool) {
    let existing_inline = matches!(providers.get(id), Some(Item::Value(_)));
    if container_inline || existing_inline {
        let inline: InlineTable = table.into_inline_table();
        match providers.get_mut(id) {
            Some(slot) => *slot = Item::Value(TomlValue::InlineTable(inline)),
            None => {
                providers.insert(id, Item::Value(TomlValue::InlineTable(inline)));
            }
        }
        return;
    }
    let mut table = table;
    match providers.get_mut(id) {
        Some(slot) => {
            if let Item::Table(old) = slot {
                *table.decor_mut() = old.decor().clone();
                if let Some(position) = old.position() {
                    table.set_position(position);
                }
            }
            *slot = Item::Table(table);
        }
        None => {
            providers.insert(id, Item::Table(table));
        }
    }
}

/// `[profiles.*]` 里 `model_provider` 引用的表 id。
fn profile_selectors(root: &Table) -> Vec<String> {
    root.get("profiles")
        .and_then(Item::as_table_like)
        .map(|profiles| {
            profiles
                .iter()
                .filter_map(|(_, profile)| {
                    non_empty_str(profile.as_table_like()?.get("model_provider"))
                })
                .collect()
        })
        .unwrap_or_default()
}

/// 写入前校验最终有效路由：当前生效的 profile（顶层 `profile`）覆盖了选路或改道时，
/// Codex 实际走的不是目标供应商，拒绝写入并指出是哪个 profile。
fn check_effective_route(doc: &DocumentMut, selector: Option<&str>) -> Result<(), LiveWriteError> {
    let Some(name) = non_empty_str(doc.get("profile")) else {
        return Ok(());
    };
    let Some(profile) = doc
        .get("profiles")
        .and_then(Item::as_table_like)
        .and_then(|profiles| profiles.get(&name))
        .and_then(Item::as_table_like)
    else {
        return Ok(());
    };
    let overridden = [
        "model_provider",
        "openai_base_url",
        "experimental_bearer_token",
    ]
    .into_iter()
    .find(|key| match (*key, non_empty_str(profile.get(key))) {
        (_, None) => false,
        // 顶层不写 model_provider 时 Codex 用内置的 `openai`：profile 显式选它，请求去的
        // 还是官方卡要的地方。
        ("model_provider", Some(id)) => id != selector.unwrap_or(DEFAULT_PROVIDER_ID),
        _ => true,
    });
    match overridden {
        Some(key) => Err(LiveWriteError::Route {
            profile: name,
            key: key.to_string(),
        }),
        None => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn row(auth: Value, config: &str) -> Value {
        json!({ "auth": auth, "config": config })
    }

    fn project(settings: &Value) -> Result<CodexProjection, AppError> {
        CodexProjection::of(&RowInput {
            settings,
            official: false,
            proxy_injected_oauth: false,
        })
    }

    fn custom(projection: &CodexProjection) -> (&Table, RouteAuth) {
        match &projection.route {
            Route::Custom { table, auth, .. } => (table, *auth),
            other => panic!("expected custom route, got {other:?}"),
        }
    }

    const RELAY: &str = "model_provider = \"relay\"\nmodel = \"gpt-5\"\n\n[model_providers.relay]\nname = \"Relay\"\nbase_url = \"https://relay.example/v1\"\nwire_api = \"responses\"\nrequires_openai_auth = true\n";

    #[test]
    fn requires_openai_auth_follows_the_login_only_for_own_credentials() {
        for (auth, login, expected) in [
            (RouteAuth::Bearer, true, true),
            (RouteAuth::Bearer, false, false),
            (RouteAuth::EnvKey, true, true),
            (RouteAuth::EnvKey, false, false),
            (RouteAuth::Headers, true, false),
            (RouteAuth::Headers, false, false),
            (RouteAuth::None, true, false),
            (RouteAuth::None, false, false),
        ] {
            assert_eq!(
                requires_openai_auth(auth, login),
                expected,
                "{auth:?} {login}"
            );
        }
    }

    #[test]
    fn a_third_party_row_is_normalized_into_the_custom_route_with_its_key() {
        let settings = row(json!({ "OPENAI_API_KEY": "sk-relay" }), RELAY);
        let projection = project(&settings).unwrap();
        let (table, auth) = custom(&projection);
        assert_eq!(auth, RouteAuth::Bearer);
        assert_eq!(
            table
                .get("experimental_bearer_token")
                .and_then(Item::as_str),
            Some("sk-relay")
        );
        assert_eq!(table.get("name").and_then(Item::as_str), Some("Relay"));
        assert_eq!(projection.top[0].0, "model");
    }

    #[test]
    fn a_remote_catalog_replaces_the_top_level_catalog_pointer() {
        let config = format!("model_catalog_json = '/catalog.json'\n{RELAY}");
        let mut settings = row(json!({ "OPENAI_API_KEY": "sk-relay" }), &config);
        settings["modelCatalog"] = json!({ "useRemoteCatalogUrl": true });
        let projection = project(&settings).unwrap();
        let (table, _) = custom(&projection);
        assert_eq!(
            table.get("model_catalog_url").and_then(Item::as_str),
            Some("https://relay.example/v1/models?format=codex")
        );
        assert!(row_catalog_pointer(&projection.top).is_none());
    }

    #[test]
    fn a_user_chosen_id_is_kept_and_cc_switch_ids_become_custom() {
        let relay = |id: &str| {
            format!(
                "model_provider = \"{id}\"\n[model_providers.{id}]\nname = \"R\"\nbase_url = \"https://r.example/v1\"\n"
            )
        };
        for (id, expected) in [
            ("relay", "relay"),
            ("my-private-relay", "my-private-relay"),
            ("OpenAI", "OpenAI"),
            ("custom", ROUTE_ID),
            ("cc-switch", ROUTE_ID),
            ("cc-switch-2", ROUTE_ID),
            ("ccswitch", ROUTE_ID),
            ("aihubmix", ROUTE_ID),
            ("cc-switch-official", ROUTE_ID),
            ("cc-switch-beta", "cc-switch-beta"),
        ] {
            let settings = row(json!({ "OPENAI_API_KEY": "sk" }), &relay(id));
            match project(&settings).unwrap().route {
                Route::Custom { id: route_id, .. } => assert_eq!(route_id, expected, "{id}"),
                other => panic!("{id}: expected custom route, got {other:?}"),
            }
        }

        // 代理注入登录的卡（Copilot 等）是 CC Switch 管的，不按行里的 id 分组。
        let settings = row(json!({}), &relay("copilot"));
        let projection = CodexProjection::of(&RowInput {
            settings: &settings,
            official: false,
            proxy_injected_oauth: true,
        })
        .unwrap();
        assert!(matches!(projection.route, Route::Custom { ref id, .. } if id == ROUTE_ID));
    }

    #[test]
    fn gcp_is_a_built_in_provider_that_may_carry_an_override_table() {
        // Codex 0.177 起 gcp 是内置 provider：不带表也能选，带的表是覆盖表（和 bedrock
        // 一样放行），不能当成用户自己起的 id，否则不带表时报「缺表」、带表时塞进 Key。
        let bare = row(
            json!({}),
            "model_provider = \"gcp\"\nmodel = \"gemini-4\"\n",
        );
        match project(&bare).unwrap().route {
            Route::BuiltIn { id, table } => {
                assert_eq!(id, "gcp");
                assert!(table.is_none());
            }
            other => panic!("expected built-in route, got {other:?}"),
        }

        let overridden = row(
            json!({}),
            "model_provider = \"gcp\"\n\n[model_providers.gcp]\nbase_url = \"https://vertex.example.com/v1\"\n",
        );
        match project(&overridden).unwrap().route {
            Route::BuiltIn { id, table } => {
                assert_eq!(id, "gcp");
                assert_eq!(
                    table
                        .and_then(|t| t.get("base_url").and_then(|v| v.as_str().map(String::from))),
                    Some("https://vertex.example.com/v1".to_string())
                );
            }
            other => panic!("expected built-in route, got {other:?}"),
        }
    }

    #[test]
    fn writing_a_user_id_leaves_its_table_and_puts_the_custom_table_to_sleep() {
        let mut table = Table::new();
        table.insert("name", toml_edit::value("Mine"));
        table.insert("base_url", toml_edit::value("https://mine.example/v1"));
        let live = "model_provider = \"custom\"\n\n[model_providers.custom]\nname = \"Prev\"\nbase_url = \"https://prev.example/v1\"\nexperimental_bearer_token = \"sk-prev\"\n\n[model_providers.other]\nname = \"Other\"\nbase_url = \"https://other.example/v1\"\n";
        let doc = apply(
            RouteWrite::Own {
                id: "mine".to_string(),
                table,
                dormant_base_url: "http://127.0.0.1:15721/v1".to_string(),
            },
            live,
        );
        assert_eq!(doc["model_provider"].as_str(), Some("mine"));
        assert_eq!(
            doc["model_providers"]["mine"]["base_url"].as_str(),
            Some("https://mine.example/v1")
        );
        assert_eq!(
            doc["model_providers"]["custom"]["experimental_bearer_token"].as_str(),
            Some(PROXY_TOKEN_PLACEHOLDER)
        );
        assert_eq!(
            doc["model_providers"]["other"]["base_url"].as_str(),
            Some("https://other.example/v1")
        );
        assert!(!doc.to_string().contains("sk-prev"));
    }

    #[test]
    fn disable_response_storage_from_old_rows_is_not_projected_and_is_cleared_from_live() {
        // Codex 0.167 删了这个键，旧预设写进行里的那一行不再投影；它仍是关键字段，写入时
        // live 里旧版留下的同名行会被清掉。
        let settings = row(
            json!({ "OPENAI_API_KEY": "sk" }),
            &format!("disable_response_storage = true\n{RELAY}"),
        );
        let projection = project(&settings).unwrap();
        assert!(projection
            .top
            .iter()
            .all(|(key, _)| key != "disable_response_storage"));
        assert!(floor::CODEX_FLOOR_TOP.contains(&"disable_response_storage"));
    }

    #[test]
    fn a_table_with_its_own_credentials_gets_no_key() {
        for extra in [
            "env_key = \"RELAY_KEY\"",
            "http_headers = { Authorization = \"Bearer x\" }",
        ] {
            let config = format!(
                "model_provider = \"relay\"\n[model_providers.relay]\nname = \"R\"\nbase_url = \"https://r.example\"\n{extra}\n"
            );
            let settings = row(json!({ "OPENAI_API_KEY": "sk" }), &config);
            let projection = project(&settings).unwrap();
            let (table, _) = custom(&projection);
            assert!(table.get("experimental_bearer_token").is_none(), "{extra}");
        }
    }

    #[test]
    fn requires_openai_auth_does_not_stop_the_key_injection() {
        let config = "model_provider = \"relay\"\n[model_providers.relay]\nname = \"R\"\nbase_url = \"https://r.example\"\nrequires_openai_auth = true\nhttp_headers = { Authorization = \"Bearer x\" }\n";
        let settings = row(json!({ "OPENAI_API_KEY": "sk" }), config);
        let projection = project(&settings).unwrap();
        let (table, auth) = custom(&projection);
        assert_eq!(auth, RouteAuth::Bearer);
        assert!(table.get("experimental_bearer_token").is_some());
    }

    #[test]
    fn legacy_shapes_become_the_custom_route() {
        let reroute = row(
            json!({ "OPENAI_API_KEY": "sk" }),
            "openai_base_url = \"https://legacy.example/v1\"\nmodel = \"m\"\n",
        );
        let projection = project(&reroute).unwrap();
        let (table, _) = custom(&projection);
        assert_eq!(
            table.get("base_url").and_then(Item::as_str),
            Some("https://legacy.example/v1")
        );

        let reserved = row(
            json!({ "OPENAI_API_KEY": "sk" }),
            "model_provider = \"openai\"\n[model_providers.openai]\nbase_url = \"https://stale.example\"\nwire_api = \"chat\"\n",
        );
        let projection = project(&reserved).unwrap();
        let (table, _) = custom(&projection);
        assert_eq!(
            table.get("wire_api").and_then(Item::as_str),
            Some("responses")
        );
        assert_eq!(table.get("name").and_then(Item::as_str), Some("Custom"));

        // 顶层 base_url（#8039）：没有选路也是第三方路由，Key 照常注入。
        let top_level = row(
            json!({ "OPENAI_API_KEY": "sk" }),
            "base_url = \"https://relay.example/v1\"\nmodel = \"m\"\nwire_api = \"chat\"\n",
        );
        let projection = project(&top_level).unwrap();
        let (table, auth) = custom(&projection);
        assert_eq!(auth, RouteAuth::Bearer);
        assert_eq!(
            table.get("base_url").and_then(Item::as_str),
            Some("https://relay.example/v1")
        );
        assert_eq!(
            table.get("wire_api").and_then(Item::as_str),
            Some("responses")
        );
        assert_eq!(
            table
                .get("experimental_bearer_token")
                .and_then(Item::as_str),
            Some("sk")
        );

        // 没填 Key 也放行：没有回退指令，不会去用 auth.json 的登录。
        let keyless = row(json!({}), "base_url = \"https://relay.example/v1\"\n");
        let projection = project(&keyless).unwrap();
        assert_eq!(custom(&projection).1, RouteAuth::None);
    }

    fn apply(route: RouteWrite, live: &str) -> DocumentMut {
        let patch = CodexConfigPatch {
            top: Vec::new(),
            nested: Vec::new(),
            exclusive: Vec::new(),
            outgoing: Vec::new(),
            keep: Vec::new(),
            route,
            catalog: false,
            retired: Vec::new(),
        };
        let mut doc = live.parse::<DocumentMut>().unwrap();
        patch
            .apply_to(Path::new("config.toml"), &mut doc)
            .expect("apply");
        doc
    }

    #[test]
    fn route_patch_preserves_codex_owned_and_user_mcp_servers() {
        let live = r#"
model = "gpt-5"

[mcp_servers.node_repl]
command = "C:/current-runtime/node_repl.exe"

[mcp_servers.computer-use]
type = "stdio"
command = "./Codex Computer Use.app/Contents/SharedSupport/SkyComputerUseClient.app/Contents/MacOS/SkyComputerUseClient"
args = ["mcp"]
cwd = "."
enabled = false

[mcp_servers.keep]
command = "keep"
"#;
        let doc = apply(RouteWrite::Default, live);
        let servers = doc
            .get("mcp_servers")
            .and_then(Item::as_table_like)
            .expect("mcp servers");

        assert_eq!(
            servers
                .get("node_repl")
                .and_then(|entry| entry.get("command"))
                .and_then(Item::as_str),
            Some("C:/current-runtime/node_repl.exe")
        );
        assert_eq!(
            servers
                .get("computer-use")
                .and_then(|entry| entry.get("command"))
                .and_then(Item::as_str),
            Some("./Codex Computer Use.app/Contents/SharedSupport/SkyComputerUseClient.app/Contents/MacOS/SkyComputerUseClient")
        );
        assert_eq!(
            servers
                .get("computer-use")
                .and_then(|entry| entry.get("enabled"))
                .and_then(Item::as_bool),
            Some(false)
        );
        assert_eq!(
            servers
                .get("keep")
                .and_then(|entry| entry.get("command"))
                .and_then(Item::as_str),
            Some("keep")
        );
    }

    fn apply_catalog(live: &str, config_path: &Path) -> DocumentMut {
        let patch = CodexConfigPatch {
            top: Vec::new(),
            nested: Vec::new(),
            exclusive: Vec::new(),
            outgoing: Vec::new(),
            keep: Vec::new(),
            route: RouteWrite::Default,
            catalog: true,
            retired: Vec::new(),
        };
        let mut doc = live.parse::<DocumentMut>().unwrap();
        patch.apply_to(config_path, &mut doc).expect("apply");
        doc
    }

    fn catalog_pointer(doc: &DocumentMut) -> &str {
        doc.get(MODEL_CATALOG_JSON)
            .and_then(Item::as_str)
            .expect("model_catalog_json must be set")
    }

    #[test]
    #[cfg(unix)]
    fn catalog_pointer_is_absolute_for_a_native_config_dir() {
        // 新版 Codex 解析自定义权限档位时重读 config.toml，把 model_catalog_json
        // 按绝对路径反序列化；裸文件名在那里被拒（#7294）。
        let doc = apply_catalog("", Path::new("/home/user/.codex/config.toml"));
        assert_eq!(
            catalog_pointer(&doc),
            "/home/user/.codex/cc-switch-model-catalog.json"
        );
    }

    #[test]
    fn catalog_pointer_keeps_the_bare_filename_for_a_relative_config_path() {
        // 占位路径不是绝对路径：保裸文件名，与 #3614 的解析语义一致。
        let doc = apply_catalog("", Path::new("config.toml"));
        assert_eq!(catalog_pointer(&doc), CATALOG_FILENAME);
    }

    #[test]
    fn catalog_pointer_keeps_the_bare_filename_for_a_unc_config_dir() {
        // 只有 WSL 侧的 Codex 会读 UNC 目录里的配置；绝对指针对它无意义（#3614）。
        let doc = apply_catalog(
            "",
            Path::new(r"\\wsl.localhost\Ubuntu\home\user\.codex\config.toml"),
        );
        assert_eq!(catalog_pointer(&doc), CATALOG_FILENAME);
    }

    #[test]
    #[cfg(target_os = "windows")]
    fn catalog_pointer_is_absolute_for_a_windows_config_dir() {
        let doc = apply_catalog("", Path::new(r"C:\Users\user\.codex\config.toml"));
        assert_eq!(
            catalog_pointer(&doc),
            r"C:\Users\user\.codex\cc-switch-model-catalog.json"
        );
    }

    #[test]
    #[cfg(target_os = "windows")]
    fn catalog_pointer_keeps_the_bare_filename_when_the_desktop_runs_codex_in_wsl() {
        // #9375：Windows 目录里的配置由 WSL 里的 Codex 读，`C:\...` 在那边是相对路径，
        // 桌面端启动即报 os error 2。目录本身是原生绝对路径也要保裸文件名。
        let live = "[desktop]\nrunCodexInWindowsSubsystemForLinux = true\n";
        let doc = apply_catalog(live, Path::new(r"C:\Users\user\.codex\config.toml"));
        assert_eq!(catalog_pointer(&doc), CATALOG_FILENAME);
        assert_eq!(
            doc["desktop"]["runCodexInWindowsSubsystemForLinux"].as_bool(),
            Some(true),
            "开关本身不动"
        );
    }

    #[test]
    #[cfg(target_os = "windows")]
    fn catalog_pointer_rewrites_an_absolute_pointer_to_the_bare_filename_in_wsl_mode() {
        // 4.0.27/4.0.28 已写下的绝对指针，下次写入时改回裸文件名。
        let live = "model_catalog_json = 'C:\\Users\\user\\.codex\\cc-switch-model-catalog.json'\n\n[desktop]\nrunCodexInWindowsSubsystemForLinux = true\n";
        let doc = apply_catalog(live, Path::new(r"C:\Users\user\.codex\config.toml"));
        assert_eq!(catalog_pointer(&doc), CATALOG_FILENAME);
    }

    #[test]
    #[cfg(target_os = "windows")]
    fn catalog_pointer_stays_absolute_on_windows_when_the_wsl_switch_is_off() {
        let live = "[desktop]\nrunCodexInWindowsSubsystemForLinux = false\n";
        let doc = apply_catalog(live, Path::new(r"C:\Users\user\.codex\config.toml"));
        assert_eq!(
            catalog_pointer(&doc),
            r"C:\Users\user\.codex\cc-switch-model-catalog.json"
        );
    }

    #[test]
    #[cfg(unix)]
    fn catalog_pointer_ignores_the_wsl_switch_on_a_non_windows_host() {
        // 从 Windows 同步来的配置可能带着这个开关；本机没有 WSL 侧读取方，仍写绝对指针，
        // 否则配了自定义权限档位的用户会重新撞上 #7294。
        let live = "[desktop]\nrunCodexInWindowsSubsystemForLinux = true\n";
        let doc = apply_catalog(live, Path::new("/home/user/.codex/config.toml"));
        assert_eq!(
            catalog_pointer(&doc),
            "/home/user/.codex/cc-switch-model-catalog.json"
        );
    }

    #[test]
    #[cfg(target_os = "windows")]
    fn catalog_pointer_keeps_the_bare_filename_for_a_wsl_style_config_dir() {
        // Linux 形态目录对 Windows 宿主不是绝对路径；WSL 侧 Codex 需要裸文件名。
        let doc = apply_catalog("", Path::new("/home/user/.codex/config.toml"));
        assert_eq!(catalog_pointer(&doc), CATALOG_FILENAME);
    }

    #[test]
    #[cfg(unix)]
    fn switching_away_removes_an_absolute_catalog_pointer() {
        // 归属判定按文件名比较：绝对形态的指针同样被认成 cc-switch 的，
        // 切到没有目录的供应商时照删（live 里两种形态都可能留下）。
        let live = "model_catalog_json = \"/home/user/.codex/cc-switch-model-catalog.json\"\n";
        let doc = apply(RouteWrite::Default, live);
        assert!(doc.get(MODEL_CATALOG_JSON).is_none());
    }

    const PROXY: &str = "http://127.0.0.1:15721/v1";

    fn official_proxy(unified: bool) -> RouteWrite {
        RouteWrite::OfficialProxy {
            base_url: PROXY.to_string(),
            unified,
        }
    }

    #[test]
    fn the_official_proxy_route_stays_in_the_built_in_openai_bucket() {
        // 旧版写的 cc-switch-official 表删掉；第三方留下的 custom 表改成休眠形态。
        let live = "model_provider = \"cc-switch-official\"\nopenai_base_url = \"https://stale.example/v1\"\nmodel = \"gpt-5.5\"\n\n[model_providers.cc-switch-official]\nname = \"OpenAI\"\nbase_url = \"http://127.0.0.1:15721/v1\"\nrequires_openai_auth = true\n\n[model_providers.custom]\nname = \"custom\"\nbase_url = \"https://relay.example/v1\"\nexperimental_bearer_token = \"sk-relay\"\n";
        let doc = apply(official_proxy(false), live);
        assert!(doc.get("model_provider").is_none(), "{doc}");
        assert_eq!(doc["openai_base_url"].as_str(), Some(PROXY));
        let providers = doc["model_providers"].as_table().unwrap();
        assert!(!providers.contains_key(OFFICIAL_PROXY_ROUTE_ID), "{doc}");
        let dormant = providers[ROUTE_ID].as_table().unwrap();
        assert_eq!(dormant["base_url"].as_str(), Some(PROXY));
        assert_eq!(
            dormant["experimental_bearer_token"].as_str(),
            Some(PROXY_TOKEN_PLACEHOLDER)
        );
        assert!(!doc.to_string().contains("sk-relay"));

        // 已有的改道原位改值，重写不挪位置。
        let settled =
            "openai_base_url = \"http://127.0.0.1:15721/v1\"\napproval_policy = \"never\"\n";
        assert_eq!(apply(official_proxy(false), settled).to_string(), settled);

        // 没有 model_providers 时不建表。
        let bare = apply(official_proxy(false), "model = \"gpt-5.5\"\n");
        assert!(bare.get("model_providers").is_none(), "{bare}");
        assert_eq!(bare["openai_base_url"].as_str(), Some(PROXY));
    }

    #[test]
    fn the_unified_official_proxy_route_is_a_custom_mirror_of_the_proxy() {
        for live in [
            "model = \"gpt-5.5\"\n",
            "openai_base_url = \"http://127.0.0.1:15721/v1\"\n",
        ] {
            let doc = apply(official_proxy(true), live);
            assert_eq!(doc["model_provider"].as_str(), Some(ROUTE_ID), "{doc}");
            assert!(doc.get("openai_base_url").is_none(), "{doc}");
            let mirror = doc["model_providers"][ROUTE_ID].as_table().unwrap();
            assert_eq!(mirror["name"].as_str(), Some("OpenAI"));
            assert_eq!(mirror["base_url"].as_str(), Some(PROXY));
            assert_eq!(mirror["requires_openai_auth"].as_bool(), Some(true));
            assert_eq!(mirror["supports_websockets"].as_bool(), Some(false));
            assert!(mirror.get("experimental_bearer_token").is_none());
        }
    }

    #[test]
    fn leaving_the_official_proxy_route_drops_the_reroute() {
        let proxied = apply(official_proxy(false), "model = \"gpt-5.5\"\n").to_string();
        let direct = apply(RouteWrite::Official, &proxied);
        assert!(direct.get("openai_base_url").is_none(), "{direct}");
        assert!(direct.get("model_provider").is_none(), "{direct}");

        let mut relay = Table::new();
        relay.insert("name", toml_edit::value("relay"));
        relay.insert("base_url", toml_edit::value("https://relay.example/v1"));
        let third_party = apply(RouteWrite::Custom(relay), &proxied);
        assert!(
            third_party.get("openai_base_url").is_none(),
            "{third_party}"
        );
        assert_eq!(third_party["model_provider"].as_str(), Some(ROUTE_ID));
    }

    #[test]
    fn going_direct_sleeps_the_route_table_on_the_official_endpoint() {
        // 退回直连时本地代理会停掉：休眠表再指向 127.0.0.1:15721，路由期间建的会话就会在
        // Codex 里一直重连。改成官方地址 + 官方登录，旧会话还有机会照常跑。
        let live = "model_provider = \"custom\"\nmodel = \"gpt-5.5\"\n\n[model_providers.custom]\nname = \"relay\"\nbase_url = \"https://relay.example/v1\"\nexperimental_bearer_token = \"sk-relay\"\n";
        let active = apply(RouteWrite::Official, live);
        assert!(active.get("model_provider").is_none(), "{active}");
        let providers = active["model_providers"].as_table().unwrap();
        let dormant = providers[ROUTE_ID].as_table().unwrap();
        assert!(dormant.get("base_url").is_none(), "{active}");
        assert_eq!(
            dormant.get("requires_openai_auth").and_then(Item::as_bool),
            Some(true),
            "{active}"
        );
        assert!(
            dormant.get("experimental_bearer_token").is_none(),
            "{active}"
        );
        assert!(!active.to_string().contains("sk-relay"), "{active}");
    }

    #[test]
    fn rows_that_would_send_the_official_login_to_a_third_party_are_refused() {
        let keyless = row(json!({}), RELAY);
        assert!(project(&keyless).is_err());
        let reroute = row(
            json!({}),
            "openai_base_url = \"https://legacy.example/v1\"\n",
        );
        assert!(project(&reroute).is_err());
        let key_without_slot = row(
            json!({ "OPENAI_API_KEY": "sk" }),
            "model_provider = \"relay\"\nmodel = \"m\"\n",
        );
        assert!(project(&key_without_slot).is_err());

        // 代理注入凭据的 OAuth 卡本来就没有 Key：放行，且不带 requires_openai_auth。
        let oauth = CodexProjection::of(&RowInput {
            settings: &keyless,
            official: false,
            proxy_injected_oauth: true,
        })
        .unwrap();
        let (table, auth) = custom(&oauth);
        assert_eq!(auth, RouteAuth::None);
        assert!(table.get("requires_openai_auth").is_none());

        // 只有 model、没有路由的卡：有意放行（带 Key 也一样，Key 没有第三方地址可发）。
        for auth in [json!({}), json!({ "OPENAI_API_KEY": "sk" })] {
            let model_only = row(auth, "model = \"m\"\n");
            assert!(matches!(
                project(&model_only).unwrap().route,
                Route::Default
            ));
        }
    }
}
