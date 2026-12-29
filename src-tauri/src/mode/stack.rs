//! Stack 模式（界面和代码都叫 Stack）。
//!
//! Stack 模式和路由模式在界面上二选一，内部都是代理模式：Stack 模式多一个开关位
//! （[`StackState::enabled`]）。Stack 模式下供应商列表是累加式的：添加的每一家（第三方）的
//! 模型以带保留前缀的 id 发布给客户端，选中后请求直达那一家；不带前缀的请求发往「默认」
//! 那家（代理路由），不做故障转移。Claude Code 的四档别名可绑定名单中不同模型，
//! 没绑定的档位按默认那家的模型映射走（[`claude_tier_defaults`]）；
//! 平时主对话用哪个模型由用户在 `/model` 里选。
//!
//! - 名单和 key 登记簿存在 `live-state.json`（[`StackState`]），增删和客户端文件在同一个
//!   操作里提交（`controller::set_stack_member`）；默认那家也在名单里，不能移除；
//! - key 一经分配永久归这家（[`allocate_key`]）：客户端会一直带着选中过的 id，key 改了
//!   指向，旧 id 就会被悄悄发到另一家；
//! - 带保留前缀的 id 解不出来（不在 Stack 模式、成员已移除、供应商已删除、key 没登记）一律
//!   报错，不回落到默认路由（[`resolve`]）：回落会用别家的钱、别家的模型回答，用户看不出来；
//! - Stack 请求不读也不写任何路由状态（熔断器、故障转移、「正在使用」、代理统计），见
//!   `proxy::forwarder` 的 `routing_state_enabled`。

use serde::Serialize;
use serde_json::{Map, Value};
use std::collections::BTreeMap;

use crate::app_config::AppType;
use crate::database::Database;
use crate::error::AppError;
use crate::live::engine::DeviceStore;
use crate::live::project::claude::{env_string, has_one_m_marker, Tier, ONE_M_MARKER_FOR_CLIENT};
use crate::provider::{ClaudeStackModel, Provider};
use crate::proxy::model_mapper::strip_one_m_suffix_for_upstream;
use crate::services::provider::codex_client_catalog::StaleClients;

use super::state::{self, StackRoleBindings, StackRoleTarget, StackState};

/// Claude Code 的 Stack 模型 id：`ccs-claude-<key>--<model>`。id 里要有 `claude` 才进
/// `/model` 选择器，不以 `claude-` 开头 MAX 窗口才生效。
const CLAUDE_PREFIX: &str = "ccs-claude-";
const CLAUDE_SEPARATOR: &str = "--";
/// Codex 的 Stack 模型 id：`ccs-<key>/<model>`。
const CODEX_PREFIX: &str = "ccs-";
const CODEX_SEPARATOR: char = '/';
/// Claude Desktop 的 Stack 模型 id：`claude-fable-ccs-<6 位数字>`（[`desktop_code`]）。Desktop 的
/// 选择器只收含 `claude` 等字样、又不含厂商名（kimi、glm、seed- 等一长串黑名单）的 id，所以 id
/// 里放不下 key 和模型名，只放数字；末尾 8 位数字会被当成日期剥掉，所以是 6 位。`fable` 前缀让
/// Desktop 给出 effort 选择器，内嵌的 Claude Code 不会因此把它当成真的 Fable。
const DESKTOP_PREFIX: &str = "claude-fable-ccs-";
/// Antigravity 的 Stack 模型 id：`ccs-<key>--<model>`。genai 的模型名在 URL 路径里，agy 不转义，
/// Codex 的 `/` 会多出一段路径，所以用 `--`（实测原样出现在路径里）。推理强度变体的 `@effort-<档位>`
/// 叠在最后：`ccs-<key>--<model>@effort-high`。
const AGY_PREFIX: &str = "ccs-";
const AGY_SEPARATOR: &str = "--";
const DESKTOP_CODE_DIGITS: usize = 6;

/// key 的最大长度：只是为了模型 id 不至于太长。
const KEY_MAX_LEN: usize = 24;

/// Claude Code 在没有 `CLAUDE_CODE_MAX_CONTEXT_TOKENS` 时按这个窗口算。
pub const CLAUDE_DEFAULT_WINDOW: u64 = 200_000;

/// 给 `provider` 一个 key：登记过就用原来的（移除后重新加入，旧会话里的 id 继续有效），
/// 没有就按图标、名称生成一个新的写进登记簿。
///
/// 新 key 和登记簿里所有的 key 去重，不只是当前成员：已移除、已删除的供应商的 key 也
/// 占着位置，旧 id 才不会被发给新来的这家。
pub fn allocate_key(stack: &mut StackState, provider: &Provider) -> String {
    if let Some(key) = stack.key_of(&provider.id) {
        return key.to_string();
    }
    // 自定义图标是一长串 base64，拿来生成 key 没有意义，只用内置图标名
    let icon = provider
        .icon
        .as_deref()
        .filter(|icon| !crate::services::provider::icon::is_custom_icon(icon));
    let base = [icon, Some(provider.name.as_str())]
        .into_iter()
        .flatten()
        .map(slug)
        .find(|candidate| !candidate.is_empty())
        .unwrap_or_else(|| {
            let id: String = slug(&provider.id)
                .chars()
                .filter(|c| *c != '-')
                .take(6)
                .collect();
            format!("p{id}")
        });
    let mut key = base.clone();
    let mut suffix = 2;
    while stack.keys.contains_key(&key) {
        key = format!("{base}-{suffix}");
        suffix += 1;
    }
    stack.keys.insert(key.clone(), provider.id.clone());
    key
}

/// 小写 ASCII，只保留 `[a-z0-9-]`，其余字符换成 `-`，连续的 `-` 合并，首尾的 `-` 去掉。
/// 结果里不会有 `--`（Claude id 的分隔符）和 `/`（Codex id 的分隔符）。
fn slug(text: &str) -> String {
    let mut out = String::new();
    for c in text.chars() {
        let c = c.to_ascii_lowercase();
        if c.is_ascii_lowercase() || c.is_ascii_digit() {
            out.push(c);
        } else if !out.is_empty() && !out.ends_with('-') {
            out.push('-');
        }
        if out.len() >= KEY_MAX_LEN {
            break;
        }
    }
    out.trim_end_matches('-').to_string()
}

/// Stack 模型 id。Claude 的上游是 1M 窗口时末尾带 `[1m]`，Claude Code 才按 1M 计算；Claude
/// Desktop 的 1M 写在模型条目里（`supports1m` + `prefer1m`），id 不带标记。
pub fn encode(app: &AppType, key: &str, model: &str, one_m: bool) -> String {
    match app {
        AppType::Codex => format!("{CODEX_PREFIX}{key}{CODEX_SEPARATOR}{model}"),
        AppType::ClaudeDesktop => format!("{DESKTOP_PREFIX}{}", desktop_code(key, model)),
        AppType::Agy => format!("{AGY_PREFIX}{key}{AGY_SEPARATOR}{model}"),
        _ => {
            let marker = if one_m { ONE_M_MARKER_FOR_CLIENT } else { "" };
            format!("{CLAUDE_PREFIX}{key}{CLAUDE_SEPARATOR}{model}{marker}")
        }
    }
}

/// 聚合写进 Desktop 菜单的 id：`claude-fable-ccs-` 加 6 位数字。用户自己维护的列表里不会有这种名字。
pub fn is_desktop_stack_id(id: &str) -> bool {
    let Some(rest) = id.strip_prefix(DESKTOP_PREFIX) else {
        return false;
    };
    rest.len() == DESKTOP_CODE_DIGITS && rest.bytes().all(|byte| byte.is_ascii_digit())
}

/// Claude Desktop Stack 模型 id 里的数字：key 和上游模型名的 FNV-1a 散列取 6 位。不用标准库的
/// 散列：它不保证跨版本稳定，客户端会一直带着选中过的 id。
fn desktop_code(key: &str, model: &str) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in key.bytes().chain([0]).chain(model.bytes()) {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!(
        "{:0width$}",
        hash % 10u64.pow(DESKTOP_CODE_DIGITS as u32),
        width = DESKTOP_CODE_DIGITS
    )
}

/// 解码的结果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decoded<'a> {
    /// 不带保留前缀：普通模型名，照旧走代理路由。
    Plain,
    /// 带保留前缀，但切不出 key 和模型。
    Malformed,
    /// 带保留前缀。`model` 可以含 `/` 和 `--`（key 里没有这两种分隔符，在第一个处切开）。
    Stack {
        key: &'a str,
        model: &'a str,
        /// Claude id 末尾带着 1M 标记。
        one_m: bool,
    },
    /// Claude Desktop 的 Stack id：只有数字，key 和模型要按名单反查（[`resolve`]）。
    Code(&'a str),
}

/// 按客户端的格式解码模型 id。Claude：`ccs-claude-` 开头；Codex：`ccs-` 开头且含 `/`；
/// Antigravity：`ccs-` 开头且含 `--`；Claude Desktop：`claude-fable-ccs-<6 位数字>`。
pub fn decode<'a>(app: &AppType, id: &'a str) -> Decoded<'a> {
    let (rest, separator, one_m) = match app {
        AppType::Claude => {
            let Some(rest) = id.strip_prefix(CLAUDE_PREFIX) else {
                return Decoded::Plain;
            };
            let stripped = strip_one_m_suffix_for_upstream(rest);
            (stripped, CLAUDE_SEPARATOR, stripped.len() != rest.len())
        }
        AppType::Codex => {
            let Some(rest) = id.strip_prefix(CODEX_PREFIX) else {
                return Decoded::Plain;
            };
            if !rest.contains(CODEX_SEPARATOR) {
                return Decoded::Plain;
            }
            (rest, "/", false)
        }
        AppType::Agy => {
            let Some(rest) = id.strip_prefix(AGY_PREFIX) else {
                return Decoded::Plain;
            };
            if !rest.contains(AGY_SEPARATOR) {
                return Decoded::Plain;
            }
            (rest, AGY_SEPARATOR, false)
        }
        AppType::ClaudeDesktop => {
            let Some(rest) = id.strip_prefix(DESKTOP_PREFIX) else {
                return Decoded::Plain;
            };
            // 1M 条目 Desktop 发请求时用 `<id>[1m]`（`prefer1m` 自动补；旧版另列一行）
            let code = strip_one_m_suffix_for_upstream(rest);
            return if code.len() == DESKTOP_CODE_DIGITS && code.bytes().all(|b| b.is_ascii_digit())
            {
                Decoded::Code(code)
            } else {
                Decoded::Malformed
            };
        }
        _ => return Decoded::Plain,
    };
    match rest.split_once(separator) {
        Some((key, model)) if !key.is_empty() && !model.is_empty() => {
            Decoded::Stack { key, model, one_m }
        }
        _ => Decoded::Malformed,
    }
}

/// Claude Stack 供应商发布给客户端的一个模型（Codex 的由目录条目描述，见
/// `codex_config::plan_codex_stack_catalog`）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StackModel {
    /// 发布给客户端的 id（带保留前缀）。
    pub id: String,
    /// 发往上游的模型名：行里配置的原值（可能带 `[1M]`，转发时和路由请求一样处理）。
    pub upstream: String,
    /// 模型自己的显示名（行里配的，没有是模型名），不带供应商名。
    pub name: String,
    /// 选择器里显示的名字：`<显示名>（<供应商名>）`。
    pub display_name: String,
    /// 选择器里的说明。
    pub description: String,
    /// 上游是 1M 窗口（id 带 `[1m]`）。
    pub one_m: bool,
    /// 非 1M 模型的窗口：行里的 `CLAUDE_CODE_MAX_CONTEXT_TOKENS`，没有是 200K。
    pub window: u64,
}

/// Claude 行发布的模型：配了 Stack 模型列表（`meta.stackModels`）就是列表，清空了就什么都不
/// 发布；没配时是模型映射，即 `ANTHROPIC_MODEL` 和各档 `ANTHROPIC_DEFAULT_*_MODEL`，显示名取
/// 对应档位的 `*_MODEL_NAME`。按去掉 1M 标记后的名字去重（任何一处带标记就按 1M）。
pub fn claude_models(key: &str, provider: &Provider) -> Vec<StackModel> {
    let listed = provider
        .meta
        .as_ref()
        .and_then(|meta| meta.stack_models.as_deref());
    let found = match listed {
        Some(list) => listed_models(list),
        None => claude_env(provider).map(mapped_models).unwrap_or_default(),
    };
    stack_models(key, provider, found)
}

/// 行里要发布的一个模型（还没加前缀）。
struct Found {
    /// 去掉 1M 标记的模型名。
    model: String,
    /// 发往上游的原值（1M 模型带标记）。
    upstream: String,
    name: Option<String>,
    one_m: bool,
}

/// 按去掉 1M 标记后的名字去重地加入 `found`。同一个模型有一处带 1M 标记就按 1M，发往上游的
/// 也用带标记的那个写法；显示名取第一个有的。
fn push_found(found: &mut Vec<Found>, upstream: &str, name: Option<String>) {
    let model = strip_one_m_suffix_for_upstream(upstream).trim().to_string();
    if model.is_empty() {
        return;
    }
    let one_m = has_one_m_marker(upstream);
    match found.iter_mut().find(|entry| entry.model == model) {
        Some(entry) => {
            if one_m && !entry.one_m {
                entry.upstream = upstream.to_string();
                entry.one_m = true;
            }
            if entry.name.is_none() {
                entry.name = name;
            }
        }
        None => found.push(Found {
            model,
            upstream: upstream.to_string(),
            name,
            one_m,
        }),
    }
}

fn claude_env(provider: &Provider) -> Option<&Map<String, Value>> {
    provider
        .settings_config
        .get("env")
        .and_then(Value::as_object)
}

/// Stack 模型列表（`meta.stackModels`）里的模型。
fn listed_models(list: &[ClaudeStackModel]) -> Vec<Found> {
    let mut found = Vec::new();
    for entry in list {
        let raw = entry.model.trim();
        let model = strip_one_m_suffix_for_upstream(raw).trim();
        let upstream = if entry.one_m || has_one_m_marker(raw) {
            format!("{model}{ONE_M_MARKER_FOR_CLIENT}")
        } else {
            model.to_string()
        };
        let name = entry
            .display_name
            .as_deref()
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .map(str::to_string);
        push_found(&mut found, &upstream, name);
    }
    found
}

/// 模型映射里的模型：`ANTHROPIC_MODEL` 和各档 `ANTHROPIC_DEFAULT_*_MODEL`。
fn mapped_models(env: &Map<String, Value>) -> Vec<Found> {
    const ROLES: [(&str, Option<&str>); 5] = [
        ("ANTHROPIC_MODEL", None),
        (
            "ANTHROPIC_DEFAULT_OPUS_MODEL",
            Some("ANTHROPIC_DEFAULT_OPUS_MODEL_NAME"),
        ),
        (
            "ANTHROPIC_DEFAULT_SONNET_MODEL",
            Some("ANTHROPIC_DEFAULT_SONNET_MODEL_NAME"),
        ),
        (
            "ANTHROPIC_DEFAULT_HAIKU_MODEL",
            Some("ANTHROPIC_DEFAULT_HAIKU_MODEL_NAME"),
        ),
        (
            "ANTHROPIC_DEFAULT_FABLE_MODEL",
            Some("ANTHROPIC_DEFAULT_FABLE_MODEL_NAME"),
        ),
    ];
    let mut found = Vec::new();
    for (model_key, name_key) in ROLES {
        let Some(upstream) = env_string(env, model_key) else {
            continue;
        };
        let name = name_key.and_then(|name_key| env_string(env, name_key).map(str::to_string));
        push_found(&mut found, upstream, name);
    }
    found
}

/// 给找到的模型加上前缀、显示名和窗口。非 1M 模型的窗口是行里的
/// `CLAUDE_CODE_MAX_CONTEXT_TOKENS`（Claude Code 只有一个全局窗口，没法按模型设），没有是 200K。
fn stack_models(key: &str, provider: &Provider, found: Vec<Found>) -> Vec<StackModel> {
    let window = claude_env(provider)
        .and_then(|env| env.get("CLAUDE_CODE_MAX_CONTEXT_TOKENS"))
        .and_then(|value| match value {
            Value::Number(number) => number.as_u64(),
            Value::String(text) => text.trim().parse().ok(),
            _ => None,
        })
        .filter(|window| *window > 0)
        .unwrap_or(CLAUDE_DEFAULT_WINDOW);
    found
        .into_iter()
        .map(|found| {
            let name = found.name.unwrap_or_else(|| found.model.clone());
            let shown_window = if found.one_m { 1_000_000 } else { window };
            StackModel {
                id: encode(&AppType::Claude, key, &found.model, found.one_m),
                display_name: display_name(&name, &provider.name),
                name,
                description: provider_model_description(&provider.name, &found.model, shown_window),
                upstream: found.upstream,
                one_m: found.one_m,
                window,
            }
        })
        .collect()
}

/// Codex 行发布的模型 id：行里的模型目录，没有配置目录时只有行的 `model`。显示名和窗口
/// 由目录条目决定（`codex_config::plan_codex_stack_catalog`）。
pub fn codex_model_ids(key: &str, provider: &Provider) -> Vec<String> {
    let config = provider
        .settings_config
        .get("config")
        .and_then(Value::as_str)
        .unwrap_or("");
    crate::codex_config::codex_published_models(&provider.settings_config, config)
        .into_iter()
        .map(|model| encode(&AppType::Codex, key, &model, false))
        .collect()
}

/// Antigravity 成员为什么不发布模型（给前端灰显用）。
pub mod agy_unpublished {
    /// 只能直连的卡：没有 Key、用了自定义 CA 证书。
    pub const CANNOT_ROUTE: &str = "cannotRoute";
    /// 协议和默认那家不同：agy 一个网关只讲一种协议，代理不转格式。
    pub const WIRE_PROTOCOL: &str = "wireProtocol";
    /// 没在模型里列出模型：成员的模型要写进选择器，列表只能由 CC Switch 给。
    pub const NO_MODELS: &str = "noModels";
}

/// Antigravity 这家作为成员发布不了模型的原因（见 [`agy_unpublished`]）。`route_protocol` 是默认
/// 那家的协议，不在代理模式时为 `None`，不按协议比。
pub fn agy_unpublished_reason(
    provider: &Provider,
    route_protocol: Option<&str>,
) -> Option<&'static str> {
    use crate::services::provider::agy_direct;
    if !agy_direct::can_route(provider) {
        return Some(agy_unpublished::CANNOT_ROUTE);
    }
    let protocol = crate::live::project::agy::row_wire_protocol(&provider.settings_config);
    if route_protocol.is_some_and(|route| route != protocol) {
        return Some(agy_unpublished::WIRE_PROTOCOL);
    }
    if agy_model_entries(provider).is_empty() {
        return Some(agy_unpublished::NO_MODELS);
    }
    None
}

/// 这家路由时的模型表条目（含推理强度变体，见 `AgyProjection::route_models`），id 还没加前缀。
fn agy_model_entries(provider: &Provider) -> Vec<Value> {
    crate::services::provider::agy_direct::projection(provider)
        .ok()
        .and_then(|projection| projection.route_models)
        .and_then(|block| block.get("list").and_then(Value::as_array).cloned())
        .unwrap_or_default()
}

/// Antigravity 成员发布的模型：`config.json` 的 `models.list[]` 条目，id 换成带前缀的
/// （变体是 `ccs-<key>--<模型>@effort-<档位>`），显示名是 `<显示名>（<供应商名>）`，上下文、输出上限
/// 照这家自己的模型选项。发布不了的（[`agy_unpublished_reason`]）没有。
pub fn agy_models(key: &str, provider: &Provider, route_protocol: Option<&str>) -> Vec<Value> {
    if agy_unpublished_reason(provider, route_protocol).is_some() {
        return Vec::new();
    }
    agy_model_entries(provider)
        .into_iter()
        .filter_map(|entry| {
            let mut entry = entry.as_object()?.clone();
            let model = entry.get("modelId")?.as_str()?.to_string();
            let name = entry
                .get("displayName")
                .and_then(Value::as_str)
                .unwrap_or(&model)
                .to_string();
            entry.insert(
                "modelId".into(),
                Value::String(encode(&AppType::Agy, key, &model, false)),
            );
            // 档位留在最后（`<模型>（<供应商>） (High)`）：桌面版按 `<主干> (<档位>)` 把同一
            // 成员的变体收成一行，供应商名夹在中间就认不出来。
            let (stem, effort) = crate::live::project::agy::split_effort_label(&name);
            entry.insert(
                "displayName".into(),
                Value::String(format!("{}{effort}", display_name(stem, &provider.name))),
            );
            Some(Value::Object(entry))
        })
        .collect()
}

/// Antigravity 的这些成员发布给客户端的模型条目，按名单顺序。默认那家不发布：它的模型表就是
/// 不带前缀的那几行（和路由模式一样）。
pub fn agy_published(members: &[Member], route_protocol: Option<&str>) -> Vec<Value> {
    members
        .iter()
        .filter(|member| !member.route)
        .flat_map(|member| agy_models(&member.key, &member.provider, route_protocol))
        .collect()
}

/// Claude Desktop Stack 供应商发布的一个模型。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DesktopStackModel {
    /// 发布给 Desktop 的 id（`claude-fable-ccs-<数字>`）。
    pub id: String,
    /// 发往上游的模型名：行里映射表的目标模型。
    pub upstream: String,
    /// 选择器里显示的名字（`labelOverride`）：`<供应商名> / <模型显示名>`。
    pub label: String,
    /// 供应商名（模型说明里用）。
    pub provider_name: String,
    /// 映射表里这个模型标了 1M。
    pub supports_1m: bool,
    /// 映射表里这个模型的最大强度；同模型多档去重时任一档未设上限则不设上限，否则取最高档。
    pub max_effort: Option<String>,
}

/// Claude Desktop 行发布的模型：映射表的目标模型，按模型名去重（任何一条标了 1M 就按 1M），
/// 显示名取映射表里的，没有是模型名。映射表不完整（不能做路由）的行什么都不发布。
pub fn desktop_models(key: &str, provider: &Provider) -> Vec<DesktopStackModel> {
    let Ok(routes) = crate::claude_desktop_config::configured_proxy_model_routes(provider) else {
        return Vec::new();
    };
    let mut models: Vec<DesktopStackModel> = Vec::new();
    for route in routes {
        if let Some(existing) = models
            .iter_mut()
            .find(|model| model.upstream == route.upstream_model)
        {
            existing.supports_1m |= route.supports_1m;
            existing.max_effort = crate::claude_desktop_config::merge_max_effort(
                &existing.max_effort,
                &route.max_effort,
            );
            continue;
        }
        let name = route
            .label_override
            .unwrap_or_else(|| route.upstream_model.clone());
        models.push(DesktopStackModel {
            id: encode(&AppType::ClaudeDesktop, key, &route.upstream_model, false),
            label: format!("{} / {name}", provider.name),
            provider_name: provider.name.clone(),
            upstream: route.upstream_model,
            supports_1m: route.supports_1m,
            max_effort: route.max_effort,
        });
    }
    models
}

/// Claude Desktop 的这些成员发布给客户端的模型，按名单顺序。路由那家不发布：它的映射表就是
/// 默认的那几行。两个模型撞了同一个数字（概率很小）时后一个不发布：id 是散列出来的，换数字
/// 就不稳定了。
pub fn desktop_published(members: &[Member]) -> Vec<DesktopStackModel> {
    let mut seen = std::collections::HashSet::new();
    let mut published = Vec::new();
    for member in members.iter().filter(|member| !member.route) {
        for model in desktop_models(&member.key, &member.provider) {
            if !seen.insert(model.id.clone()) {
                log::warn!(
                    "Claude Desktop 聚合模型 {} 的 id {} 与前面的模型重复，不发布",
                    model.upstream,
                    model.id
                );
                continue;
            }
            published.push(model);
        }
    }
    published
}

/// 选择器里 Stack 模型的显示名：`<模型显示名>（<供应商名>）`。
pub fn display_name(model: &str, provider_name: &str) -> String {
    format!("{model}（{provider_name}）")
}

/// Codex Stack 模型的说明：`<上游模型名> · <窗口>`。显示名可以是用户自己起的，id 又带着
/// 前缀，上游真正的模型名只有这里看得到；供应商名已经在显示名里，不再重复。窗口未知
/// （`0`）时只写模型名。
pub fn model_description(model: &str, window: u64) -> String {
    match window_label(window) {
        Some(window) => format!("{model} · {window}"),
        None => model.to_string(),
    }
}

/// Claude Code、Claude Desktop 里模型的说明：`<供应商名> · <上游模型名> · <窗口>`。路由那家的
/// 档位、聚合模式的模型、「打开终端」的菜单都用它。供应商名为空时同 [`model_description`]。
pub fn provider_model_description(provider_name: &str, model: &str, window: u64) -> String {
    let description = model_description(model, window);
    match provider_name.trim() {
        "" => description,
        name => format!("{name} · {description}"),
    }
}

/// 窗口的简写：整百万写 `1M`，其余按千写 `256K`，不足一千照原样。
fn window_label(window: u64) -> Option<String> {
    match window {
        0 => None,
        w if w % 1_000_000 == 0 => Some(format!("{}M", w / 1_000_000)),
        w if w >= 1_000 => Some(format!("{}K", (w + 500) / 1_000)),
        w => Some(w.to_string()),
    }
}

/// 一家 Stack 供应商发布给客户端的模型 id。Codex 路由那家的整张目录就是默认路由的目录行，
/// 不再带前缀发布；Claude 路由那家整张列表照常发布（四档别名也指向它的模型，见
/// [`claude_tier_defaults`]）。
fn model_ids_of(
    app: &AppType,
    key: &str,
    provider: &Provider,
    route: bool,
    route_protocol: Option<&str>,
) -> Vec<String> {
    match app {
        AppType::Claude => claude_models(key, provider)
            .into_iter()
            .map(|model| model.id)
            .collect(),
        AppType::Codex if !route => codex_model_ids(key, provider),
        AppType::ClaudeDesktop if !route => desktop_models(key, provider)
            .into_iter()
            .map(|model| model.id)
            .collect(),
        AppType::Agy if !route => agy_models(key, provider, route_protocol)
            .into_iter()
            .filter_map(|entry| entry.get("modelId")?.as_str().map(str::to_string))
            .collect(),
        _ => Vec::new(),
    }
}

/// 名单里的一家。
#[derive(Debug, Clone)]
pub struct Member {
    pub provider: Provider,
    pub key: String,
    /// 这家是路由那家（默认），见 [`is_published`]。
    pub route: bool,
    /// 发布给客户端的模型 id。
    pub model_ids: Vec<String>,
    /// Antigravity：这家作为成员发布不了模型的原因（[`agy_unpublished_reason`]），默认那家不算。
    pub unpublished: Option<&'static str>,
}

/// 名单里还在库里的成员，按加入顺序。库里已经没有的跳过（删除供应商会先把它移出名单，
/// 删行前失败才会留下）。`route` 是代理模式下的路由供应商（不在代理模式时为 `None`）。
pub fn members(
    db: &Database,
    app: &AppType,
    stack: &StackState,
    route: Option<&str>,
) -> Result<Vec<Member>, AppError> {
    let mut members = Vec::with_capacity(stack.members.len());
    let route_protocol = route_protocol(db, app, route)?;
    for id in &stack.members {
        let Some(key) = stack.key_of(id) else {
            log::warn!("{} 的 Stack 模型成员 {id} 没有登记 key，跳过", app.as_str());
            continue;
        };
        let provider = match db.read_provider(app, id)? {
            Some(Ok(provider)) => provider,
            Some(Err(entry)) => {
                log::warn!(
                    "{} 的 Stack 成员 {id} 读不出来，跳过: {}",
                    app.as_str(),
                    entry.error
                );
                continue;
            }
            None => continue,
        };
        let route = route == Some(id.as_str());
        let model_ids = model_ids_of(app, key, &provider, route, route_protocol);
        let unpublished = match app {
            AppType::Agy if !route => agy_unpublished_reason(&provider, route_protocol),
            _ => None,
        };
        members.push(Member {
            key: key.to_string(),
            provider,
            route,
            model_ids,
            unpublished,
        });
    }
    Ok(members)
}

/// Antigravity 默认那家（代理路由）的协议：成员只发布同协议的。别的应用、不在代理模式、读不出
/// 这家时为 `None`（不按协议比）。
pub fn route_protocol(
    db: &Database,
    app: &AppType,
    route: Option<&str>,
) -> Result<Option<&'static str>, AppError> {
    if *app != AppType::Agy {
        return Ok(None);
    }
    let Some(route) = route else {
        return Ok(None);
    };
    Ok(match db.read_provider(app, route)? {
        Some(Ok(provider)) => Some(crate::live::project::agy::row_wire_protocol(
            &provider.settings_config,
        )),
        _ => None,
    })
}

/// 这个成员发布 Stack 模型。Codex 路由那家不发布（它的模型已经是默认路由的目录行），Claude
/// 路由那家照常发布；名单都保留。契约、Codex 目录、Claude Code 的模型发现和给前端的名单都按
/// 这一条算。
pub fn is_published(member: &Member) -> bool {
    !member.route || !member.model_ids.is_empty()
}

/// 发布 Stack 模型的成员（按名单顺序，见 [`is_published`]）。Stack 模式关着（路由模式）时
/// 没有：名单留着，下次进入 Stack 模式时恢复。
pub fn published_members(
    db: &Database,
    app: &AppType,
    stack: &StackState,
    route: Option<&str>,
) -> Result<Vec<Member>, AppError> {
    if !stack.enabled || stack.members.is_empty() || !app.spec().stack {
        return Ok(Vec::new());
    }
    let mut members = members(db, app, stack, route)?;
    members.retain(is_published);
    Ok(members)
}

/// Claude 的这些成员发布给客户端的模型，按名单顺序。
pub fn claude_published(members: &[Member]) -> Vec<StackModel> {
    members
        .iter()
        .flat_map(|member| claude_models(&member.key, &member.provider))
        .collect()
}

/// 未绑定的 Claude Code 档位用默认那家（路由）的哪个模型。路由那家不在发布的成员里或没有
/// 模型时为空。
///
/// - opus 是新会话的 Default，用列表里的第一个（没配列表时是 `ANTHROPIC_MODEL`），和直连时
///   用主模型启动一样；
/// - 其余几档和直连、路由一样用行里的模型映射，后台小任务才会走便宜的模型。列表只决定
///   `/model` 里显示什么，映射的模型不在列表里也照用；
/// - 映射就是主模型的不算单独配过，跟着第一个走：保存时主模型会补进空着的档位
///   （`normalize_claude_models_in_value`）。haiku、sonnet、opus 三档一样时也是补进来的，
///   只是后来换过第一个模型。
///
/// 「聚合设置」按它显示每一档没绑定时用哪个（[`StackView::role_defaults`]）。
pub fn claude_tier_defaults(members: &[Member]) -> BTreeMap<&'static str, StackModel> {
    let Some(route) = members.iter().find(|member| member.route) else {
        return BTreeMap::new();
    };
    let listed = claude_models(&route.key, &route.provider);
    let Some(first) = listed.first() else {
        return BTreeMap::new();
    };
    let env = claude_env(&route.provider);
    let mapped = |key: &str| env.and_then(|env| env_string(env, key));
    let bare = |model| strip_one_m_suffix_for_upstream(model).trim();
    let own = |tier: Tier| match tier {
        Tier::Haiku => mapped(tier.model_key()).or_else(|| mapped("ANTHROPIC_SMALL_FAST_MODEL")),
        _ => mapped(tier.model_key()),
    };
    let main = mapped("ANTHROPIC_MODEL").map(bare);
    let opus = own(Tier::Opus).map(bare);
    let filled = [Tier::Haiku, Tier::Sonnet]
        .into_iter()
        .all(|tier| own(tier).map(bare) == opus);
    Tier::ENV_ORDER
        .into_iter()
        .map(|tier| {
            let model = own(tier)
                .filter(|_| tier != Tier::Opus)
                .filter(|model| {
                    let model = Some(bare(model));
                    model != main && !(filled && model == opus)
                })
                .and_then(|upstream| {
                    listed
                        .iter()
                        .find(|model| bare(&model.upstream) == bare(upstream))
                        .cloned()
                        .or_else(|| {
                            let mut found = Vec::new();
                            let name = mapped(tier.name_key()).map(str::to_string);
                            push_found(&mut found, upstream, name);
                            stack_models(&route.key, &route.provider, found).pop()
                        })
                });
            (tier.alias(), model.unwrap_or_else(|| first.clone()))
        })
        .collect()
}

pub const CLAUDE_ROLES: [&str; 4] = ["haiku", "sonnet", "opus", "fable"];

pub fn role_target<'a>(bindings: &'a StackRoleBindings, role: &str) -> Option<&'a StackRoleTarget> {
    match role {
        "haiku" => bindings.haiku.as_ref(),
        "sonnet" => bindings.sonnet.as_ref(),
        "opus" => bindings.opus.as_ref(),
        "fable" => bindings.fable.as_ref(),
        _ => None,
    }
}

/// 按成员身份和模型 ID 匹配；不能靠模型名猜测另一家的目标。`[1m]` 标记不参与比较：用户给
/// 这个模型改 1M 勾选只换标记，绑定要跟着走。
pub fn claude_role_candidate(members: &[Member], target: &StackRoleTarget) -> Option<StackModel> {
    let member = members
        .iter()
        .find(|member| member.provider.id == target.provider_id)?;
    claude_models(&member.key, &member.provider)
        .into_iter()
        .find(|model| {
            strip_one_m_suffix_for_upstream(&model.id)
                == strip_one_m_suffix_for_upstream(&target.model_id)
        })
}

/// 给界面看的绑定：还有效的换成现在发布的 id（1M 标记可能变了），失效的保留原值。
pub fn claude_current_bindings(
    members: &[Member],
    bindings: &StackRoleBindings,
) -> StackRoleBindings {
    let current = |target: &Option<StackRoleTarget>| {
        target.as_ref().map(|target| StackRoleTarget {
            provider_id: target.provider_id.clone(),
            model_id: claude_role_candidate(members, target)
                .map_or_else(|| target.model_id.clone(), |model| model.id),
        })
    };
    StackRoleBindings {
        haiku: current(&bindings.haiku),
        sonnet: current(&bindings.sonnet),
        opus: current(&bindings.opus),
        fable: current(&bindings.fable),
    }
}

pub fn claude_role_models(
    members: &[Member],
    bindings: &StackRoleBindings,
) -> (BTreeMap<&'static str, StackModel>, Vec<&'static str>) {
    let mut defaults = claude_tier_defaults(members);
    let mut models = BTreeMap::new();
    let mut invalid = Vec::new();
    for role in CLAUDE_ROLES {
        let selected = role_target(bindings, role).and_then(|target| {
            let candidate = claude_role_candidate(members, target);
            if candidate.is_none() {
                invalid.push(role);
            }
            candidate
        });
        if let Some(model) = selected.or_else(|| defaults.remove(role)) {
            models.insert(role, model);
        }
    }
    (models, invalid)
}

/// 这个应用在 Stack 模式（代理模式且 Stack 模式开着）。读不出状态按不在处理。
pub fn stack_mode_now(app: &AppType) -> bool {
    if !app.spec().stack {
        return false;
    }
    state::stack_mode(&DeviceStore::for_device(), app.as_str()).unwrap_or_else(|error| {
        log::warn!(
            "读取 {} 的 Stack 模式失败，按不在处理: {error}",
            app.as_str()
        );
        false
    })
}

/// 在 Stack 名单里（不管什么模式）。
pub fn is_member(app: &AppType, provider_id: &str) -> Result<bool, AppError> {
    if !app.spec().stack {
        return Ok(false);
    }
    Ok(state::stack(&DeviceStore::for_device(), app.as_str())?.is_member(provider_id))
}

/// Claude Code 现在发布的 Stack 模型：代理模式下按已落定的名单和路由算，不在代理模式时没有。
pub fn claude_published_now(db: &Database) -> Result<Vec<StackModel>, AppError> {
    let app = AppType::Claude;
    let store = DeviceStore::for_device();
    let mode = state::mode_state(&store, app.as_str())?;
    if !mode.is_proxy() {
        return Ok(Vec::new());
    }
    let stack = state::stack(&store, app.as_str())?;
    Ok(claude_published(&published_members(
        db,
        &app,
        &stack,
        mode.proxy_route.as_deref(),
    )?))
}

/// Claude Desktop 现在发布的 Stack 模型（`/v1/models` 用）：同 [`claude_published_now`]。
pub fn desktop_published_now(db: &Database) -> Result<Vec<DesktopStackModel>, AppError> {
    let app = AppType::ClaudeDesktop;
    let store = DeviceStore::for_device();
    let mode = state::mode_state(&store, app.as_str())?;
    if !mode.is_proxy() {
        return Ok(Vec::new());
    }
    let stack = state::stack(&store, app.as_str())?;
    Ok(desktop_published(&published_members(
        db,
        &app,
        &stack,
        mode.proxy_route.as_deref(),
    )?))
}

/// Antigravity 现在发布的 Stack 模型条目（代答 genai 的 `GET /v1beta/models` 用）：同
/// [`claude_published_now`]。
pub fn agy_published_now(db: &Database) -> Result<Vec<Value>, AppError> {
    let app = AppType::Agy;
    let store = DeviceStore::for_device();
    let mode = state::mode_state(&store, app.as_str())?;
    if !mode.is_proxy() {
        return Ok(Vec::new());
    }
    let stack = state::stack(&store, app.as_str())?;
    let route = mode.proxy_route.as_deref();
    let members = published_members(db, &app, &stack, route)?;
    Ok(agy_published(&members, route_protocol(db, &app, route)?))
}

/// 选中 Stack 模型的请求要发往的那一家。
#[derive(Debug, Clone)]
pub struct StackTarget {
    pub provider: Provider,
    /// 发往上游的模型名。
    pub upstream_model: String,
    /// 客户端发来的带前缀 id（只用于日志展示）。
    pub original_model: String,
}

/// 带保留前缀的 id 为什么解不出来。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StackMiss {
    /// 这个应用不在 Stack 模式（路由模式下名单留着，但不发布、也不转发）。
    StackOff,
    /// key 没登记，或 id 切不出 key 和模型。
    Unknown,
    /// 这家已经从 Stack 名单移除。
    Removed,
    /// 这家已经从 CC Switch 删除。
    Deleted,
    /// Antigravity：仍在名单里，但这家现在只能直连。
    CannotRoute,
    /// Antigravity：这家的协议和默认那家不同（换了默认那家之后不再发布），请求体对不上。
    WireProtocol,
}

impl StackMiss {
    /// 返回给客户端的错误文案。
    pub fn message(&self, app: &AppType, model: &str) -> String {
        match self {
            // Codex 换模型后会先用上一轮的模型压缩一次，选对了模型也可能还带着旧名字
            // （见 `proxy::codex_preturn_reroute`），只说「重新选择」会让人反复重试。
            Self::StackOff if *app == AppType::Codex => format!(
                "聚合的模型 {model} 只能在聚合模式下使用，当前没有开启聚合模式，请在模型列表里重新选择。如果重新选择并发送消息后仍报这个错，请在这个会话里运行 /compact，再完全退出并重启 Codex (Aggregated model {model} only works in Stack mode, which is off; pick a model from the model list again. If this error persists after you pick one and send a message, run /compact in this session, then fully quit and restart Codex)"
            ),
            Self::StackOff => format!(
                "聚合的模型 {model} 只能在聚合模式下使用，当前没有开启聚合模式，请在模型列表里重新选择 (Aggregated model {model} only works in Stack mode, which is off; pick a model from the model list again)"
            ),
            Self::Unknown => format!(
                "聚合的模型 {model} 在 CC Switch 里不存在，请在模型列表里重新选择 (Aggregated model {model} is unknown to CC Switch; pick a model from the model list again)"
            ),
            Self::Removed => format!(
                "聚合的模型 {model} 已从 CC Switch 移除，请在模型列表里重新选择 (Aggregated model {model} was removed from CC Switch; pick a model from the model list again)"
            ),
            Self::Deleted => format!(
                "聚合的模型 {model} 对应的供应商已删除，请在模型列表里重新选择 (The provider of aggregated model {model} was deleted; pick a model from the model list again)"
            ),
            Self::CannotRoute => format!(
                "聚合的模型 {model} 对应的供应商现在只能直连，请在模型列表里重新选择 (The provider of aggregated model {model} now requires a direct connection. Pick another model from the list.)"
            ),
            Self::WireProtocol => format!(
                "聚合的模型 {model} 所在供应商的协议和默认供应商不同，现在不可用，请在模型列表里重新选择 (The provider of aggregated model {model} speaks a different protocol from the default provider; pick a model from the model list again)"
            ),
        }
    }
}

#[derive(Debug, Clone)]
pub enum Resolved {
    /// 普通模型名，照旧走代理路由。
    Plain,
    Hit(Box<StackTarget>),
    /// 带保留前缀但解不出来：报错，不回落到默认路由。名单为空时也一样。
    Miss(StackMiss),
}

/// 解析请求里的模型 id。不带保留前缀时不读任何状态，路由请求的路径不变。带前缀的只在
/// Stack 模式下解析：路由模式下名单留着，客户端手里旧的 Stack id 也不能转给名单里的那家。
pub fn resolve(
    db: &Database,
    store: &DeviceStore,
    app: &AppType,
    model: &str,
) -> Result<Resolved, AppError> {
    let (key, model_part, one_m) = match decode(app, model) {
        Decoded::Plain => return Ok(Resolved::Plain),
        Decoded::Malformed => return Ok(Resolved::Miss(StackMiss::Unknown)),
        Decoded::Code(code) => return resolve_desktop(db, store, app, model, code),
        Decoded::Stack { key, model, one_m } => (key, model, one_m),
    };
    if !state::stack_mode(store, app.as_str())? {
        return Ok(Resolved::Miss(StackMiss::StackOff));
    }
    let stack = state::stack(store, app.as_str())?;
    let Some(provider_id) = stack.keys.get(key) else {
        return Ok(Resolved::Miss(StackMiss::Unknown));
    };
    let provider = db.get_provider_by_id(provider_id, app)?;
    let Some(provider) = provider else {
        return Ok(Resolved::Miss(StackMiss::Deleted));
    };
    if !stack.is_member(provider_id) {
        return Ok(Resolved::Miss(StackMiss::Removed));
    }
    if *app == AppType::Agy {
        // 已有会话仍可能携带这家改成只能直连之前发布的 id。
        if !crate::services::provider::agy_direct::can_route(&provider) {
            return Ok(Resolved::Miss(StackMiss::CannotRoute));
        }
        let route = state::mode_state(store, app.as_str())?.proxy_route;
        let protocol = crate::live::project::agy::row_wire_protocol(&provider.settings_config);
        if route_protocol(db, app, route.as_deref())?.is_some_and(|route| route != protocol) {
            return Ok(Resolved::Miss(StackMiss::WireProtocol));
        }
    }
    // Claude 发往上游的是行里配置的原值（可能带 1M 标记），和路由请求映射出来的一样；
    // 行里已经没有这个模型时照原样发（上游自己决定认不认）。Codex 的 id 就是行里的模型名。
    let upstream_model = match app {
        AppType::Claude => claude_models(key, &provider)
            .into_iter()
            .find(|published| {
                strip_one_m_suffix_for_upstream(&published.upstream).trim() == model_part
            })
            .map(|published| published.upstream),
        _ => None,
    }
    .unwrap_or_else(|| {
        if one_m {
            format!("{model_part}{ONE_M_MARKER_FOR_CLIENT}")
        } else {
            model_part.to_string()
        }
    });
    Ok(Resolved::Hit(Box::new(StackTarget {
        provider,
        upstream_model,
        original_model: model.to_string(),
    })))
}

/// Claude Desktop 的数字 id：先按名单顺序在发布出去的成员（路由那家以外）里找，和
/// [`desktop_published`] 的去重同一个顺序，撞号时命中的就是选择器里显示的那个；再找路由那家
/// （它变成默认后不再发布，但客户端可能还带着旧 id）。找不到再看登记簿里已移除的那些，区分
/// 「已移除」和「不存在」；已删除的供应商算不出模型，归到「不存在」。
fn resolve_desktop(
    db: &Database,
    store: &DeviceStore,
    app: &AppType,
    model: &str,
    code: &str,
) -> Result<Resolved, AppError> {
    if !state::stack_mode(store, app.as_str())? {
        return Ok(Resolved::Miss(StackMiss::StackOff));
    }
    let stack = state::stack(store, app.as_str())?;
    let route = state::mode_state(store, app.as_str())?.proxy_route;
    let id = format!("{DESKTOP_PREFIX}{code}");
    let members = members(db, app, &stack, route.as_deref())?;
    let published = members.iter().filter(|member| !member.route);
    let route = members.iter().filter(|member| member.route);
    for member in published.chain(route) {
        if let Some(found) = desktop_models(&member.key, &member.provider)
            .into_iter()
            .find(|published| published.id == id)
        {
            return Ok(Resolved::Hit(Box::new(StackTarget {
                provider: member.provider.clone(),
                upstream_model: found.upstream,
                original_model: model.to_string(),
            })));
        }
    }
    let find = |key: &str, provider_id: &str| -> Result<bool, AppError> {
        // 读不出来的成员发布不了模型，和不在库里一样不算命中，不拖累其余成员。
        let Some(Ok(provider)) = db.read_provider(app, provider_id)? else {
            return Ok(false);
        };
        Ok(desktop_models(key, &provider)
            .iter()
            .any(|published| published.id == id))
    };
    for (key, provider_id) in &stack.keys {
        if !stack.is_member(provider_id) && find(key, provider_id)? {
            return Ok(Resolved::Miss(StackMiss::Removed));
        }
    }
    Ok(Resolved::Miss(StackMiss::Unknown))
}

/// 给前端：名单里的一家。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StackMemberView {
    pub provider_id: String,
    /// 发布给客户端的模型 id。
    pub model_ids: Vec<String>,
    /// 这家是默认那家（代理路由）。Claude 的照常发布，未绑定的档位用它的模型；Codex 的
    /// 模型是默认路由的目录行，`model_ids` 为空，默认换到别家后才带前缀发布。
    pub route: bool,
    /// 这家不做默认、只做成员时发布几个模型。换默认的预览用它：现在的默认那家（Codex、
    /// Claude Desktop）`model_ids` 为空，换走后它的模型才发布。
    pub member_models: usize,
    /// Antigravity：这家发布不了模型的原因（`cannotRoute`、`wireProtocol`、`noModels`），默认
    /// 那家不算。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unpublished: Option<&'static str>,
}

/// 给前端：Codex 聚合面板「子代理模型」下拉的一项（见 `codex_direct::stack_subagent_choices`）。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StackSubagentModel {
    /// 发布给客户端的模型 id（第三方为 `ccs-<key>/<model>`，官方为原生 ID），也是写进 `[agents]` 的值。
    pub id: String,
    pub provider_id: String,
    /// `<模型显示名>（<供应商名>）`，和模型选择器里一样。
    pub display_name: String,
    /// 这个模型支持的推理强度，按目录里的顺序。
    pub efforts: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default_effort: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StackRoleCandidate {
    pub provider_id: String,
    pub provider_name: String,
    pub model_id: String,
    /// 模型自己的显示名，不带供应商名。
    pub name: String,
    pub display_name: String,
}

/// 给前端：Stack 模式的状态、名单和提示。
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StackView {
    /// 在 Stack 模式（代理模式且 Stack 模式开着）。
    pub active: bool,
    pub members: Vec<StackMemberView>,
    /// Claude 四档用户保存的选择；空档跟随当前默认供应商。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub role_bindings: Option<StackRoleBindings>,
    /// Claude 四档没绑定时各用哪个模型（只有名字，不带供应商名），见 [`claude_tier_defaults`]。
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub role_defaults: BTreeMap<&'static str, String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub role_candidates: Vec<StackRoleCandidate>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub role_invalid: Vec<&'static str>,
    /// Codex Stack 模型客户端看不到或看不全：`routeOwnsCatalog` 路由那家自己管理模型目录
    /// 文件，Stack 模型不发布；官方做路由时官方模型列表暂未取到：`officialModelsBundled`
    /// 暂用 Codex 自带的列表（可能缺账号专属的模型），`officialModelsUnavailable` Stack 模型
    /// 暂不可用；`officialModelsOutdated` 本机 Codex 太旧，拉到的官方列表里没有能选的模型。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub notice: Option<&'static str>,
    /// `notice` 是 `officialModelsBundled` / `officialModelsUnavailable` 时，没取到列表的原因
    /// 码：先是官方列表的（`noLogin`、`loginStale`、`loginIncomplete`、`noVersion`、
    /// `fetchFailed`、`invalidList`），不可用时再跟自带列表的（`noCli`、`cliFailed`、
    /// `nothingUsable`）。
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub notice_reasons: Vec<&'static str>,
    /// Codex 客户端还在用旧的模型列表（启动时读的目录），Stack 模型看不到，要重启才行。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stale_clients: Option<StaleClients>,
    /// `stale_clients` 对应的哪一代目录和登录（见 `codex_client_catalog::revision`）：用户关掉
    /// 提示后，切走再切回或换了登录会换代，这个值变了，前端重新显示。同一份反复写入不换代。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stale_revision: Option<String>,
    /// Codex：聚合面板「子代理模型」下拉的选项，发布 Stack 模型的成员按名单顺序。
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub subagent_models: Vec<StackSubagentModel>,
}

pub fn member_views(app: &AppType, members: &[Member]) -> Vec<StackMemberView> {
    members
        .iter()
        .map(|member| StackMemberView {
            provider_id: member.provider.id.clone(),
            model_ids: member.model_ids.clone(),
            route: member.route,
            member_models: if member.route {
                // 做默认时不按协议比：换默认的预览看的是它自己的模型
                model_ids_of(app, &member.key, &member.provider, false, None).len()
            } else {
                member.model_ids.len()
            },
            unpublished: member.unpublished,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn provider(id: &str, name: &str, icon: Option<&str>, env: Value) -> Provider {
        let mut provider = Provider::with_id(
            id.to_string(),
            name.to_string(),
            json!({ "env": env }),
            None,
        );
        provider.icon = icon.map(str::to_string);
        provider
    }

    #[test]
    fn keys_come_from_the_icon_then_the_name() {
        let mut stack = StackState::default();
        let kimi = provider("a", "Kimi For Coding", Some("kimi"), json!({}));
        let named = provider("b", "My Relay 2.0!", None, json!({}));
        let chinese = provider("c1b2c3d4-e5f6", "智谱", None, json!({}));
        let blank_icon = provider("d", "DeepSeek", Some("  "), json!({}));
        let custom_icon = provider(
            "e",
            "Acme",
            Some("data:image/png;base64,iVBORw0KGgo="),
            json!({}),
        );

        assert_eq!(allocate_key(&mut stack, &kimi), "kimi");
        assert_eq!(allocate_key(&mut stack, &named), "my-relay-2-0");
        assert_eq!(allocate_key(&mut stack, &chinese), "pc1b2c3");
        assert_eq!(allocate_key(&mut stack, &blank_icon), "deepseek");
        assert_eq!(allocate_key(&mut stack, &custom_icon), "acme");
    }

    #[test]
    fn keys_never_contain_the_separators_and_stay_short() {
        for text in ["a--b", "a/b", "--edge--", "UPPER__lower", &"x".repeat(80)] {
            let key = slug(text);
            assert!(!key.contains("--") && !key.contains('/'), "{text} → {key}");
            assert!(
                !key.starts_with('-') && !key.ends_with('-'),
                "{text} → {key}"
            );
            assert!(key.len() <= KEY_MAX_LEN, "{text} → {key}");
        }
        assert_eq!(slug("UPPER__lower"), "upper-lower");
    }

    #[test]
    fn a_key_stays_with_its_provider_forever() {
        let mut stack = StackState::default();
        let a = provider("a", "Kimi", Some("kimi"), json!({}));
        let b = provider("b", "Kimi Coding Plan", Some("kimi"), json!({}));

        assert_eq!(allocate_key(&mut stack, &a), "kimi");
        stack.members.push("a".to_string());
        // A 移除（登记簿保留）后，同图标的 B 拿不到 A 的 key。
        stack.members.clear();
        assert_eq!(allocate_key(&mut stack, &b), "kimi-2");
        // A 重新加入，拿回原来的 key。
        assert_eq!(allocate_key(&mut stack, &a), "kimi");
        assert_eq!(stack.keys.len(), 2);
    }

    #[test]
    fn claude_ids_round_trip() {
        let claude = AppType::Claude;
        for (model, one_m) in [
            ("kimi-k3", false),
            ("glm-5.2", true),
            ("vendor/model", false),
            ("model--with--dashes", true),
        ] {
            let id = encode(&claude, "kimi", model, one_m);
            assert_eq!(
                decode(&claude, &id),
                Decoded::Stack {
                    key: "kimi",
                    model,
                    one_m
                },
                "{id}"
            );
        }
        // 标记大小写不敏感。
        assert_eq!(
            decode(&claude, "ccs-claude-k--m[1m]"),
            Decoded::Stack {
                key: "k",
                model: "m",
                one_m: true
            }
        );
    }

    #[test]
    fn codex_ids_round_trip() {
        let codex = AppType::Codex;
        let id = encode(&codex, "deepseek", "deepseek/deepseek-v4-pro", false);
        assert_eq!(id, "ccs-deepseek/deepseek/deepseek-v4-pro");
        assert_eq!(
            decode(&codex, &id),
            Decoded::Stack {
                key: "deepseek",
                model: "deepseek/deepseek-v4-pro",
                one_m: false
            }
        );
    }

    #[test]
    fn plain_ids_and_other_apps_are_not_decoded() {
        let (claude, codex) = (AppType::Claude, AppType::Codex);
        assert_eq!(decode(&claude, "claude-sonnet-5"), Decoded::Plain);
        assert_eq!(decode(&claude, "kimi-k3"), Decoded::Plain);
        // 路由那家自己的 `deepseek/…` 不被同名的 Stack key 截走。
        assert_eq!(decode(&codex, "deepseek/deepseek-v4-pro"), Decoded::Plain);
        assert_eq!(decode(&codex, "ccs-without-separator"), Decoded::Plain);
        assert_eq!(
            decode(&AppType::ClaudeDesktop, "ccs-claude-k--m"),
            Decoded::Plain
        );
        assert_eq!(decode(&AppType::GrokBuild, "ccs-k/m"), Decoded::Plain);
    }

    #[test]
    fn reserved_ids_that_do_not_split_are_malformed() {
        let (claude, codex) = (AppType::Claude, AppType::Codex);
        assert_eq!(decode(&claude, "ccs-claude-kimi"), Decoded::Malformed);
        assert_eq!(decode(&claude, "ccs-claude---m"), Decoded::Malformed);
        assert_eq!(decode(&claude, "ccs-claude-k--"), Decoded::Malformed);
        assert_eq!(decode(&codex, "ccs-/m"), Decoded::Malformed);
        assert_eq!(decode(&codex, "ccs-k/"), Decoded::Malformed);
    }

    #[test]
    fn claude_rows_publish_each_model_once() {
        let row = provider(
            "p",
            "Zhipu",
            None,
            json!({
                "ANTHROPIC_MODEL": "glm-5.2",
                "ANTHROPIC_DEFAULT_OPUS_MODEL": "glm-5.2[1M]",
                "ANTHROPIC_DEFAULT_OPUS_MODEL_NAME": "GLM 5.2",
                "ANTHROPIC_DEFAULT_SONNET_MODEL": "glm-5.2",
                "ANTHROPIC_DEFAULT_HAIKU_MODEL": "glm-4.7-air",
                "CLAUDE_CODE_MAX_CONTEXT_TOKENS": "128000"
            }),
        );
        let models = claude_models("zhipu", &row);
        assert_eq!(
            models,
            vec![
                StackModel {
                    id: "ccs-claude-zhipu--glm-5.2[1m]".to_string(),
                    upstream: "glm-5.2[1M]".to_string(),
                    name: "GLM 5.2".to_string(),
                    display_name: "GLM 5.2（Zhipu）".to_string(),
                    description: "Zhipu · glm-5.2 · 1M".to_string(),
                    one_m: true,
                    window: 128_000,
                },
                StackModel {
                    id: "ccs-claude-zhipu--glm-4.7-air".to_string(),
                    upstream: "glm-4.7-air".to_string(),
                    name: "glm-4.7-air".to_string(),
                    display_name: "glm-4.7-air（Zhipu）".to_string(),
                    description: "Zhipu · glm-4.7-air · 128K".to_string(),
                    one_m: false,
                    window: 128_000,
                },
            ]
        );
        let bare = provider("q", "Bare", None, json!({ "ANTHROPIC_AUTH_TOKEN": "sk" }));
        assert!(claude_models("bare", &bare).is_empty());
        let default_window = provider("r", "R", None, json!({ "ANTHROPIC_MODEL": "m" }));
        assert_eq!(
            claude_models("r", &default_window)[0].window,
            CLAUDE_DEFAULT_WINDOW
        );
    }

    #[test]
    fn the_description_names_the_upstream_model_and_its_window() {
        assert_eq!(model_description("kimi-k3", 256_000), "kimi-k3 · 256K");
        assert_eq!(model_description("kimi-k3", 262_144), "kimi-k3 · 262K");
        assert_eq!(model_description("glm-5.2", 1_000_000), "glm-5.2 · 1M");
        assert_eq!(model_description("glm-5.2", 1_050_000), "glm-5.2 · 1050K");
        assert_eq!(model_description("m", 0), "m");
        // Claude Code、Claude Desktop 的说明带供应商名。
        assert_eq!(
            provider_model_description("Kimi", "kimi-k3", 256_000),
            "Kimi · kimi-k3 · 256K"
        );
        assert_eq!(provider_model_description(" ", "m", 0), "m");
    }

    fn with_stack_models(mut provider: Provider, models: Value) -> Provider {
        provider.meta = Some(crate::provider::ProviderMeta {
            stack_models: serde_json::from_value(models).unwrap(),
            ..Default::default()
        });
        provider
    }

    #[test]
    fn an_emptied_list_publishes_nothing_and_an_unset_one_follows_the_mapping() {
        let mapped = provider("p", "Kimi", None, json!({ "ANTHROPIC_MODEL": "kimi-k3" }));
        let emptied = with_stack_models(mapped.clone(), json!([]));
        assert!(claude_models("kimi", &emptied).is_empty());
        assert_eq!(
            serde_json::to_value(emptied.meta.as_ref().unwrap()).unwrap()["stackModels"],
            json!([])
        );

        let unset = with_stack_models(mapped, Value::Null);
        assert_eq!(unset.meta.as_ref().unwrap().stack_models, None);
        let ids: Vec<String> = claude_models("kimi", &unset)
            .into_iter()
            .map(|model| model.id)
            .collect();
        assert_eq!(ids, vec!["ccs-claude-kimi--kimi-k3"]);
        let meta = serde_json::to_value(unset.meta.as_ref().unwrap()).unwrap();
        assert!(meta.get("stackModels").is_none());
    }

    #[test]
    fn a_stack_model_list_replaces_the_mapping() {
        let row = with_stack_models(
            provider(
                "p",
                "Kimi",
                None,
                json!({
                    "ANTHROPIC_MODEL": "kimi-k3",
                    "ANTHROPIC_DEFAULT_HAIKU_MODEL": "kimi-k3-turbo",
                    "CLAUDE_CODE_MAX_CONTEXT_TOKENS": "256000"
                }),
            ),
            json!([
                { "model": " kimi-k3 ", "displayName": "Kimi K3" },
                { "model": "kimi-k3-thinking", "displayName": " ", "oneM": true },
                { "model": "  " },
                { "model": "kimi-k3[1m]", "displayName": "ignored" }
            ]),
        );
        let summary: Vec<(String, String, String, bool, u64)> = claude_models("kimi", &row)
            .into_iter()
            .map(|model| {
                (
                    model.id,
                    model.upstream,
                    model.display_name,
                    model.one_m,
                    model.window,
                )
            })
            .collect();
        assert_eq!(
            summary,
            vec![
                (
                    "ccs-claude-kimi--kimi-k3[1m]".to_string(),
                    "kimi-k3[1m]".to_string(),
                    "Kimi K3（Kimi）".to_string(),
                    true,
                    256_000,
                ),
                (
                    "ccs-claude-kimi--kimi-k3-thinking[1m]".to_string(),
                    "kimi-k3-thinking[1m]".to_string(),
                    "kimi-k3-thinking（Kimi）".to_string(),
                    true,
                    256_000,
                ),
            ]
        );
    }

    struct Fixture {
        _dir: tempfile::TempDir,
        store: DeviceStore,
        db: Database,
    }

    /// Claude Code、Codex 都在 Stack 模式。Claude 的 kimi、zhipu 在名单里；gone 登记过但已
    /// 移除；deleted 在名单里但行已经删了。Codex 名单为空。
    fn fixture() -> Fixture {
        let dir = tempfile::tempdir().unwrap();
        let store = DeviceStore::at(dir.path());
        let db = Database::memory().unwrap();
        for row in [
            provider(
                "kimi",
                "Kimi",
                Some("kimi"),
                json!({ "ANTHROPIC_MODEL": "kimi-k3" }),
            ),
            provider(
                "zhipu",
                "Zhipu",
                None,
                json!({ "ANTHROPIC_MODEL": "glm-5.2[1M]" }),
            ),
            provider("gone", "Gone", None, json!({ "ANTHROPIC_MODEL": "g-1" })),
        ] {
            db.save_provider(&AppType::Claude, &row).unwrap();
        }
        state::update(&store, |live| {
            let claude = live.apps.entry("claude".to_string()).or_default();
            claude.mode = Some(state::Mode::Proxy);
            let stack = &mut claude.stack;
            stack.enabled = true;
            stack.members = ["kimi", "zhipu", "deleted"].map(str::to_string).to_vec();
            for id in ["kimi", "zhipu", "gone", "deleted"] {
                stack.keys.insert(id.to_string(), id.to_string());
            }
            let codex = live.apps.entry("codex".to_string()).or_default();
            codex.mode = Some(state::Mode::Proxy);
            codex.stack.enabled = true;
        })
        .unwrap();
        Fixture {
            _dir: dir,
            store,
            db,
        }
    }

    fn resolve_in(fx: &Fixture, app: AppType, model: &str) -> Resolved {
        resolve(&fx.db, &fx.store, &app, model).unwrap()
    }

    fn hit(resolved: Resolved) -> (String, String, String) {
        match resolved {
            Resolved::Hit(target) => (
                target.provider.id,
                target.upstream_model,
                target.original_model,
            ),
            other => panic!("expected a hit, got {other:?}"),
        }
    }

    fn miss(resolved: Resolved) -> StackMiss {
        match resolved {
            Resolved::Miss(miss) => miss,
            other => panic!("expected a miss, got {other:?}"),
        }
    }

    #[test]
    fn a_claude_route_publishes_its_whole_list_and_leads_with_its_default() {
        let fx = fixture();
        let stack = state::stack(&fx.store, "claude").unwrap();
        let members = |route| published_members(&fx.db, &AppType::Claude, &stack, route).unwrap();
        let ids = |route| {
            claude_published(&members(route))
                .into_iter()
                .map(|model| model.id)
                .collect::<Vec<_>>()
        };
        // 路由那家照常发布，和不在代理模式时算出来的一样。
        let all = ids(None);
        assert!(all.contains(&"ccs-claude-kimi--kimi-k3".to_string()));
        assert_eq!(ids(Some("kimi")), all);
        assert!(claude_tier_defaults(&members(None)).is_empty());
        let defaults = claude_tier_defaults(&members(Some("zhipu")));
        assert_eq!(defaults.len(), CLAUDE_ROLES.len());
        for (role, model) in &defaults {
            assert_eq!(
                (model.id.as_str(), model.name.as_str()),
                ("ccs-claude-zhipu--glm-5.2[1m]", "glm-5.2"),
                "{role}"
            );
        }

        // 界面上标出路由那家，它的模型 id 照常列出。
        let views = member_views(
            &AppType::Claude,
            &super::members(&fx.db, &AppType::Claude, &stack, Some("kimi")).unwrap(),
        );
        let route_flags: Vec<(&str, bool, usize)> = views
            .iter()
            .map(|view| (view.provider_id.as_str(), view.route, view.model_ids.len()))
            .collect();
        assert_eq!(route_flags, vec![("kimi", true, 1), ("zhipu", false, 1)]);
    }

    fn break_row(db: &Database, app: &str, id: &str) {
        db.conn
            .lock()
            .unwrap()
            .execute(
                "UPDATE providers SET meta = '{' WHERE app_type = ?1 AND id = ?2",
                [app, id],
            )
            .unwrap();
    }

    #[test]
    fn an_unreadable_member_is_left_out_and_the_others_still_publish_and_resolve() {
        let fx = fixture();
        break_row(&fx.db, "claude", "zhipu");
        let stack = state::stack(&fx.store, "claude").unwrap();

        let members = super::members(&fx.db, &AppType::Claude, &stack, None).unwrap();
        let ids: Vec<&str> = members.iter().map(|m| m.provider.id.as_str()).collect();
        assert_eq!(ids, ["kimi"]);
        assert_eq!(
            hit(resolve_in(&fx, AppType::Claude, "ccs-claude-kimi--kimi-k3")).0,
            "kimi"
        );
    }

    #[test]
    fn the_default_is_the_first_model_of_the_routes_list() {
        let fx = fixture();
        let kimi = with_stack_models(
            provider(
                "kimi",
                "Kimi",
                Some("kimi"),
                json!({ "ANTHROPIC_MODEL": "kimi-k3" }),
            ),
            json!([
                { "model": "kimi-k3-mini", "displayName": "K3 Mini" },
                { "model": "kimi-k3" }
            ]),
        );
        fx.db.save_provider(&AppType::Claude, &kimi).unwrap();
        let stack = state::stack(&fx.store, "claude").unwrap();
        let published = published_members(&fx.db, &AppType::Claude, &stack, Some("kimi")).unwrap();
        for (role, model) in claude_tier_defaults(&published) {
            assert_eq!(
                (model.id.as_str(), model.name.as_str()),
                ("ccs-claude-kimi--kimi-k3-mini", "K3 Mini"),
                "{role}"
            );
        }
        let ids: Vec<String> = claude_published(&published)
            .into_iter()
            .map(|model| model.id)
            .collect();
        assert_eq!(
            ids,
            vec![
                "ccs-claude-kimi--kimi-k3-mini".to_string(),
                "ccs-claude-kimi--kimi-k3".to_string(),
                "ccs-claude-zhipu--glm-5.2[1m]".to_string(),
            ]
        );
    }

    /// 默认那家的四档各用哪个模型（haiku、sonnet、opus、fable）。
    fn tier_ids(env: Value, models: Value) -> [String; 4] {
        let row = with_stack_models(provider("z", "Z", None, env), models);
        let defaults = claude_tier_defaults(&[Member {
            key: "z".to_string(),
            provider: row,
            route: true,
            model_ids: Vec::new(),
            unpublished: None,
        }]);
        CLAUDE_ROLES.map(|role| {
            defaults[role]
                .id
                .strip_prefix("ccs-claude-z--")
                .unwrap()
                .to_string()
        })
    }

    #[test]
    fn unbound_tiers_follow_the_routes_own_mapping() {
        let mapping = json!({
            "ANTHROPIC_MODEL": "glm-5.3[1m]",
            "ANTHROPIC_DEFAULT_HAIKU_MODEL": "glm-5.3-flash[1m]",
            "ANTHROPIC_DEFAULT_SONNET_MODEL": "glm-5.3-air",
            "ANTHROPIC_DEFAULT_OPUS_MODEL": "glm-5.3[1m]"
        });
        let expected = [
            "glm-5.3-flash[1m]",
            "glm-5.3-air",
            "glm-5.3[1m]",
            "glm-5.3[1m]",
        ];
        assert_eq!(tier_ids(mapping.clone(), Value::Null), expected);
        // 列表只决定 `/model` 里显示什么：没列出来的映射照用。
        let listed = json!([{ "model": "glm-5.3", "oneM": true }]);
        assert_eq!(tier_ids(mapping.clone(), listed), expected);
        // opus 是新会话的 Default：跟着列表的第一个走，不看映射；没单独配的 fable 也是。
        let starred = json!([{ "model": "glm-5.3-air" }, { "model": "glm-5.3", "oneM": true }]);
        assert_eq!(
            tier_ids(mapping, starred),
            [
                "glm-5.3-flash[1m]",
                "glm-5.3-air",
                "glm-5.3-air",
                "glm-5.3-air"
            ]
        );
        // 旧字段和路由一样只管 haiku；fable 单独配了就用它的。
        assert_eq!(
            tier_ids(
                json!({
                    "ANTHROPIC_MODEL": "m",
                    "ANTHROPIC_SMALL_FAST_MODEL": "s",
                    "ANTHROPIC_DEFAULT_FABLE_MODEL": "f"
                }),
                Value::Null
            ),
            ["s", "m", "m", "f"]
        );
    }

    #[test]
    fn a_tier_set_to_the_main_model_stays_on_it() {
        // 不按名字猜：列表里有 haiku，用户把 haiku 档留给主模型就用主模型。
        assert_eq!(
            tier_ids(
                json!({
                    "ANTHROPIC_MODEL": "claude-opus-5.5",
                    "ANTHROPIC_DEFAULT_HAIKU_MODEL": "claude-opus-5.5",
                    "ANTHROPIC_DEFAULT_SONNET_MODEL": "claude-sonnet-5.5",
                    "ANTHROPIC_DEFAULT_OPUS_MODEL": "claude-opus-5.5"
                }),
                json!([
                    { "model": "claude-opus-5.5" },
                    { "model": "claude-sonnet-5.5", "oneM": true },
                    { "model": "claude-haiku-5-5" }
                ])
            ),
            [
                "claude-opus-5.5",
                "claude-sonnet-5.5[1m]",
                "claude-opus-5.5",
                "claude-opus-5.5"
            ]
        );
    }

    #[test]
    fn tiers_filled_in_on_save_keep_following_the_first_model() {
        // 保存时主模型补进了空着的三档；之后把 ★ 换成 new，只有 `ANTHROPIC_MODEL` 跟着变。
        assert_eq!(
            tier_ids(
                json!({
                    "ANTHROPIC_MODEL": "new",
                    "ANTHROPIC_DEFAULT_HAIKU_MODEL": "old",
                    "ANTHROPIC_DEFAULT_SONNET_MODEL": "old[1m]",
                    "ANTHROPIC_DEFAULT_OPUS_MODEL": "old"
                }),
                json!([{ "model": "new" }, { "model": "old" }])
            ),
            ["new"; 4]
        );
    }

    #[test]
    fn stacked_ids_resolve_to_their_provider_and_upstream_model() {
        let fx = fixture();
        assert_eq!(
            hit(resolve_in(&fx, AppType::Claude, "ccs-claude-kimi--kimi-k3")),
            (
                "kimi".to_string(),
                "kimi-k3".to_string(),
                "ccs-claude-kimi--kimi-k3".to_string()
            )
        );
        // 行里带 1M 标记的模型：不管客户端发来的 id 带不带标记，上游都用行里的原值。
        for id in ["ccs-claude-zhipu--glm-5.2", "ccs-claude-zhipu--glm-5.2[1m]"] {
            assert_eq!(
                hit(resolve_in(&fx, AppType::Claude, id)).1,
                "glm-5.2[1M]",
                "{id}"
            );
        }
        // 行里已经没有的模型照原样发。
        assert_eq!(
            hit(resolve_in(&fx, AppType::Claude, "ccs-claude-kimi--kimi-k9")).1,
            "kimi-k9"
        );
    }

    #[test]
    fn stacked_ids_that_cannot_be_resolved_never_fall_back_to_the_route() {
        let fx = fixture();
        let claude = |id| miss(resolve_in(&fx, AppType::Claude, id));
        assert_eq!(claude("ccs-claude-gone--g-1"), StackMiss::Removed);
        assert_eq!(claude("ccs-claude-deleted--d-1"), StackMiss::Deleted);
        assert_eq!(claude("ccs-claude-nobody--m"), StackMiss::Unknown);
        assert_eq!(claude("ccs-claude-kimi"), StackMiss::Unknown);
        // 名单为空（这个应用从没加过 Stack 模型）也一样报错。
        assert_eq!(
            miss(resolve_in(&fx, AppType::Codex, "ccs-kimi/kimi-k3")),
            StackMiss::Unknown
        );
        let message = StackMiss::Removed.message(&AppType::Claude, "ccs-claude-gone--g-1");
        assert!(message.contains("ccs-claude-gone--g-1"), "{message}");
    }

    #[test]
    fn stacked_ids_are_rejected_outside_stack_mode() {
        let fx = fixture();
        let id = "ccs-claude-kimi--kimi-k3";
        assert!(matches!(
            resolve_in(&fx, AppType::Claude, id),
            Resolved::Hit(_)
        ));

        // 路由模式：名单和 key 都留着，客户端手里的旧 id 也不能转给名单里的那家。
        state::update(&fx.store, |live| {
            live.apps.get_mut("claude").unwrap().stack.enabled = false;
        })
        .unwrap();
        assert_eq!(
            miss(resolve_in(&fx, AppType::Claude, id)),
            StackMiss::StackOff
        );

        // 退回直连后附加位不动，同样不解析。
        state::update(&fx.store, |live| {
            let claude = live.apps.get_mut("claude").unwrap();
            claude.stack.enabled = true;
            claude.mode = Some(state::Mode::Direct);
        })
        .unwrap();
        assert_eq!(
            miss(resolve_in(&fx, AppType::Claude, id)),
            StackMiss::StackOff
        );
        let message = StackMiss::StackOff.message(&AppType::Claude, id);
        assert!(message.contains(id), "{message}");
    }

    #[test]
    fn codex_ids_resolve_to_the_catalog_model_and_leave_the_routes_names_alone() {
        let fx = fixture();
        let mut deepseek = provider("ds", "DeepSeek", Some("deepseek"), json!({}));
        deepseek.settings_config = json!({
            "auth": {},
            "config": "model = \"deepseek-v4-flash\"\n",
            "modelCatalog": { "models": [{ "model": "deepseek-v4-pro" }] },
        });
        fx.db.save_provider(&AppType::Codex, &deepseek).unwrap();
        state::update(&fx.store, |live| {
            let stack = &mut live.apps.entry("codex".to_string()).or_default().stack;
            stack.members = vec!["ds".to_string()];
            stack.keys.insert("deepseek".to_string(), "ds".to_string());
        })
        .unwrap();

        assert_eq!(
            codex_model_ids("deepseek", &deepseek),
            vec!["ccs-deepseek/deepseek-v4-pro"]
        );
        assert_eq!(
            hit(resolve_in(
                &fx,
                AppType::Codex,
                "ccs-deepseek/deepseek-v4-pro"
            )),
            (
                "ds".to_string(),
                "deepseek-v4-pro".to_string(),
                "ccs-deepseek/deepseek-v4-pro".to_string()
            )
        );
        // 路由那家自己的 `deepseek/...`（OpenRouter 写法）不带保留前缀，照旧走默认路由。
        assert!(matches!(
            resolve_in(&fx, AppType::Codex, "deepseek/deepseek-v4-pro"),
            Resolved::Plain
        ));
    }

    #[test]
    fn plain_models_do_not_read_any_state() {
        let fx = fixture();
        // 状态文件坏了也不影响普通请求：不带保留前缀时根本不读。
        std::fs::write(fx.store.state_path(), "{ not json").unwrap();
        for (app, model) in [
            (AppType::Claude, "claude-sonnet-5"),
            (AppType::Claude, "kimi-k3"),
            (AppType::Codex, "deepseek/deepseek-v4-pro"),
            (AppType::ClaudeDesktop, "ccs-claude-kimi--kimi-k3"),
        ] {
            assert!(
                matches!(resolve_in(&fx, app, model), Resolved::Plain),
                "{model}"
            );
        }
        assert_eq!(
            std::fs::read_to_string(fx.store.state_path()).unwrap(),
            "{ not json"
        );
    }

    mod claude_desktop {
        use super::*;
        use crate::provider::{ClaudeDesktopMode, ClaudeDesktopModelRoute, ProviderMeta};

        /// Desktop 2.31226.1 选择器的过滤（`bo`）：命中厂商黑名单就丢，否则 id 要是纯档位别名或
        /// 含 claude 等字样。黑名单随 Desktop 版本变长，升级后从 app.asar 里重新抄一遍。
        fn desktop_keeps(id: &str) -> bool {
            let blacklist = regex::Regex::new(
                r"ark-code|astron|command-r|deepseek|doubao|gemini|gemma|glm|gpt|grok|hermes|hy3|kimi|lfm|\bling\b|llama|longcat|mimo|minimax|mistral|mixtral|moonshot|nemotron|openai|phi-|qianfan|qwen|tc-code|\bunic\b|yi-|stepfun|step-3|seed-|bytedance|hunyuan|granite|amazon\.nova|nova-|devstral|ministral|ernie|codex|arcee|trinity|abab|phi\d|\bk2\.|\bm2\.|jamba|arctic|solar|mercury|zamba|kat-coder|\bds-|dpsk",
            )
            .unwrap();
            let id = id.to_lowercase();
            !blacklist.is_match(&id)
                && [
                    "claude",
                    "sonnet",
                    "opus",
                    "haiku",
                    "fable",
                    "mythos",
                    "anthropic",
                ]
                .iter()
                .any(|word| id.contains(word))
        }

        /// Desktop 归一化模型身份时剥掉末尾的 `-<8 位数字>`（日期）。
        fn desktop_identity(id: &str) -> String {
            let id = id.to_lowercase();
            regex::Regex::new(r"[-@]\d{8}$")
                .unwrap()
                .replace(&id, "")
                .into_owned()
        }

        fn card(id: &str, name: &str, routes: &[(&str, &str, Option<&str>, bool)]) -> Provider {
            let mut provider = Provider::with_id(
                id.to_string(),
                name.to_string(),
                json!({ "env": {
                    "ANTHROPIC_BASE_URL": format!("https://{id}.example"),
                    "ANTHROPIC_AUTH_TOKEN": format!("sk-{id}"),
                }}),
                None,
            );
            provider.meta = Some(ProviderMeta {
                claude_desktop_mode: Some(ClaudeDesktopMode::Proxy),
                claude_desktop_model_routes: routes
                    .iter()
                    .map(|(route, model, label, one_m)| {
                        (
                            route.to_string(),
                            ClaudeDesktopModelRoute {
                                model: model.to_string(),
                                label_override: label.map(str::to_string),
                                supports_1m: one_m.then_some(true),
                                max_effort: None,
                                enabled: None,
                            },
                        )
                    })
                    .collect(),
                ..Default::default()
            });
            provider
        }

        /// Desktop 在聚合模式。kimi、zhipu 在名单里；gone 登记过但已移除。
        fn fixture() -> Fixture {
            let dir = tempfile::tempdir().unwrap();
            let store = DeviceStore::at(dir.path());
            let db = Database::memory().unwrap();
            for row in [
                card(
                    "kimi",
                    "Kimi",
                    &[
                        ("claude-sonnet-5", "kimi-k3", Some("Kimi K3"), true),
                        ("claude-haiku-4-5", "kimi-k3-turbo", None, false),
                    ],
                ),
                card(
                    "zhipu",
                    "Zhipu",
                    &[("claude-sonnet-5", "glm-5.2", None, false)],
                ),
                card("gone", "Gone", &[("claude-sonnet-5", "g-1", None, false)]),
            ] {
                db.save_provider(&AppType::ClaudeDesktop, &row).unwrap();
            }
            state::update(&store, |live| {
                let desktop = live.apps.entry("claude-desktop".to_string()).or_default();
                desktop.mode = Some(state::Mode::Proxy);
                desktop.proxy_route = Some("zhipu".to_string());
                let stack = &mut desktop.stack;
                stack.enabled = true;
                stack.members = vec!["zhipu".to_string(), "kimi".to_string()];
                for key in ["kimi", "zhipu", "gone"] {
                    stack.keys.insert(key.to_string(), key.to_string());
                }
            })
            .unwrap();
            Fixture {
                _dir: dir,
                store,
                db,
            }
        }

        #[test]
        fn ids_are_digits_only_and_survive_the_desktop_picker() {
            let id = encode(&AppType::ClaudeDesktop, "kimi", "kimi-k3", true);
            assert_eq!(
                id,
                encode(&AppType::ClaudeDesktop, "kimi", "kimi-k3", false)
            );
            assert_ne!(
                id,
                encode(&AppType::ClaudeDesktop, "kimi", "kimi-k3-turbo", false)
            );
            assert_ne!(
                id,
                encode(&AppType::ClaudeDesktop, "kimi-2", "kimi-k3", false)
            );
            // 散列写死，换算法会让客户端手里的 id 失效
            assert_eq!(id, "claude-fable-ccs-473908");

            let keys = [
                "kimi",
                "zhipu",
                "deepseek",
                "seed",
                "my-relay-2-0",
                "p1a2b3",
            ];
            let models = [
                "kimi-k3",
                "glm-5.2",
                "deepseek-v4-pro",
                "seed-oss",
                "gpt-5.5",
                "k2.5",
            ];
            for key in keys {
                for model in models {
                    let id = encode(&AppType::ClaudeDesktop, key, model, false);
                    let digits = id.strip_prefix(DESKTOP_PREFIX).unwrap();
                    assert_eq!(digits.len(), DESKTOP_CODE_DIGITS, "{id}");
                    assert!(digits.bytes().all(|b| b.is_ascii_digit()), "{id}");
                    assert!(desktop_keeps(&id), "Desktop would drop {id}");
                    assert_eq!(desktop_identity(&id), id, "Desktop would trim {id}");
                    assert_eq!(decode(&AppType::ClaudeDesktop, &id), Decoded::Code(digits));
                }
            }
            // Claude Code 的写法 Desktop 会丢掉，所以不能照搬
            assert!(!desktop_keeps("ccs-claude-kimi--kimi-k3"));
        }

        #[test]
        fn decoding_takes_the_1m_row_and_rejects_anything_but_six_digits() {
            let app = AppType::ClaudeDesktop;
            assert_eq!(
                decode(&app, "claude-fable-ccs-012345[1m]"),
                Decoded::Code("012345")
            );
            assert_eq!(decode(&app, "claude-fable-ccs-1234"), Decoded::Malformed);
            assert_eq!(
                decode(&app, "claude-fable-ccs-12345678"),
                Decoded::Malformed
            );
            assert_eq!(decode(&app, "claude-fable-ccs-12345a"), Decoded::Malformed);
            assert_eq!(decode(&app, "claude-sonnet-5"), Decoded::Plain);
            assert_eq!(decode(&app, "claude-fable-5"), Decoded::Plain);
            // 别的应用不认这个前缀
            assert_eq!(
                decode(&AppType::Claude, "claude-fable-ccs-123456"),
                Decoded::Plain
            );
        }

        #[test]
        fn members_publish_their_mapped_models_and_the_route_publishes_none() {
            let fx = fixture();
            let stack = state::stack(&fx.store, "claude-desktop").unwrap();
            let members =
                published_members(&fx.db, &AppType::ClaudeDesktop, &stack, Some("zhipu")).unwrap();
            let published = desktop_published(&members);
            assert_eq!(
                published
                    .iter()
                    .map(|model| (
                        model.upstream.as_str(),
                        model.label.as_str(),
                        model.supports_1m
                    ))
                    .collect::<Vec<_>>(),
                vec![
                    ("kimi-k3", "Kimi / Kimi K3", true),
                    ("kimi-k3-turbo", "Kimi / kimi-k3-turbo", false),
                ]
            );
            assert!(published.iter().all(|model| desktop_keeps(&model.id)));
            // 默认那家现在不发布，但换默认的预览要知道它换走后会发布几个
            let views = member_views(
                &AppType::ClaudeDesktop,
                &super::super::members(&fx.db, &AppType::ClaudeDesktop, &stack, Some("zhipu"))
                    .unwrap(),
            );
            let counts: Vec<(&str, usize, usize)> = views
                .iter()
                .map(|view| {
                    (
                        view.provider_id.as_str(),
                        view.model_ids.len(),
                        view.member_models,
                    )
                })
                .collect();
            assert_eq!(counts, vec![("zhipu", 0, 1), ("kimi", 2, 2)]);

            // 默认换成 kimi 后，zhipu 的模型带数字 id 发布，kimi 的不再发布
            let members =
                published_members(&fx.db, &AppType::ClaudeDesktop, &stack, Some("kimi")).unwrap();
            assert_eq!(
                desktop_published(&members)
                    .into_iter()
                    .map(|model| model.upstream)
                    .collect::<Vec<_>>(),
                vec!["glm-5.2"]
            );
        }

        #[test]
        fn desktop_models_preserve_and_merge_max_effort() {
            let make_route = |model: &str, max_effort: Option<&str>| ClaudeDesktopModelRoute {
                model: model.to_string(),
                label_override: None,
                supports_1m: None,
                max_effort: max_effort.map(str::to_string),
                enabled: None,
            };
            let mut card = Provider::with_id(
                "effort".to_string(),
                "Effort".to_string(),
                json!({"env": {"ANTHROPIC_BASE_URL": "https://api.example.com", "ANTHROPIC_AUTH_TOKEN": "k"}}),
                None,
            );
            card.meta = Some(ProviderMeta {
                claude_desktop_mode: Some(ClaudeDesktopMode::Proxy),
                api_format: Some("anthropic".to_string()),
                claude_desktop_model_routes: [
                    (
                        "claude-sonnet-5".to_string(),
                        make_route("m-capped", Some("medium")),
                    ),
                    (
                        "claude-opus-5".to_string(),
                        make_route("m-capped", Some("xhigh")),
                    ),
                    (
                        "claude-fable-5".to_string(),
                        make_route("m-open", Some("high")),
                    ),
                    ("claude-haiku-4-5".to_string(), make_route("m-open", None)),
                ]
                .into_iter()
                .collect(),
                ..Default::default()
            });

            let models = desktop_models("effort", &card);
            let effort_of = |upstream: &str| {
                models
                    .iter()
                    .find(|model| model.upstream == upstream)
                    .expect(upstream)
                    .max_effort
                    .as_deref()
            };
            assert_eq!(effort_of("m-capped"), Some("xhigh"));
            assert_eq!(effort_of("m-open"), None);
        }

        #[test]
        fn unreadable_rows_neither_resolve_nor_break_the_other_ids() {
            let fx = fixture();
            // zhipu 是名单里的路由那家；gone 是移除了的成员，查不到时才会去读它。
            for id in ["zhipu", "gone"] {
                super::break_row(&fx.db, "claude-desktop", id);
            }
            let app = AppType::ClaudeDesktop;
            let kimi = encode(&app, "kimi", "kimi-k3", false);
            assert_eq!(hit(resolve_in(&fx, app.clone(), &kimi)).0, "kimi");
            let gone = encode(&app, "gone", "g-1", false);
            assert_eq!(miss(resolve_in(&fx, app, &gone)), StackMiss::Unknown);
        }

        #[test]
        fn ids_resolve_to_the_member_and_never_fall_back_to_the_route() {
            let fx = fixture();
            let app = AppType::ClaudeDesktop;
            let kimi = encode(&app, "kimi", "kimi-k3", false);
            assert_eq!(
                hit(resolve_in(&fx, app.clone(), &format!("{kimi}[1m]"))),
                (
                    "kimi".to_string(),
                    "kimi-k3".to_string(),
                    format!("{kimi}[1m]")
                )
            );
            // 路由那家自己的数字 id 也认（它做默认前客户端可能选过）
            let zhipu = encode(&app, "zhipu", "glm-5.2", false);
            assert_eq!(hit(resolve_in(&fx, app.clone(), &zhipu)).1, "glm-5.2");

            let gone = encode(&app, "gone", "g-1", false);
            assert_eq!(
                miss(resolve_in(&fx, app.clone(), &gone)),
                StackMiss::Removed
            );
            assert_eq!(
                miss(resolve_in(
                    &fx,
                    app.clone(),
                    &encode(&app, "kimi", "kimi-k9", false)
                )),
                StackMiss::Unknown
            );
            assert_eq!(
                miss(resolve_in(&fx, app.clone(), "claude-fable-ccs-12")),
                StackMiss::Unknown
            );
            // 路由那家的映射表 id 不经过这里
            assert!(matches!(
                resolve_in(&fx, app.clone(), "claude-sonnet-5"),
                Resolved::Plain
            ));

            state::update(&fx.store, |live| {
                live.apps.get_mut("claude-desktop").unwrap().stack.enabled = false;
            })
            .unwrap();
            assert_eq!(miss(resolve_in(&fx, app, &kimi)), StackMiss::StackOff);
        }

        #[test]
        fn a_colliding_id_resolves_to_the_published_member_not_an_earlier_route() {
            let app = AppType::ClaudeDesktop;
            let id = encode(&app, "relay-1944", "kimi-k3", false);
            assert_eq!(id, encode(&app, "relay-484", "kimi-k3", false));

            let dir = tempfile::tempdir().unwrap();
            let fx = Fixture {
                store: DeviceStore::at(dir.path()),
                db: Database::memory().unwrap(),
                _dir: dir,
            };
            for key in ["relay-484", "relay-1944"] {
                let row = card(key, key, &[("claude-sonnet-5", "kimi-k3", None, false)]);
                fx.db.save_provider(&AppType::ClaudeDesktop, &row).unwrap();
            }
            state::update(&fx.store, |live| {
                let desktop = live.apps.entry("claude-desktop".to_string()).or_default();
                desktop.mode = Some(state::Mode::Proxy);
                desktop.proxy_route = Some("relay-484".to_string());
                let stack = &mut desktop.stack;
                stack.enabled = true;
                // 路由那家排在前面
                stack.members = vec!["relay-484".to_string(), "relay-1944".to_string()];
                for key in ["relay-484", "relay-1944"] {
                    stack.keys.insert(key.to_string(), key.to_string());
                }
            })
            .unwrap();

            let stack = state::stack(&fx.store, "claude-desktop").unwrap();
            let members = published_members(&fx.db, &app, &stack, Some("relay-484")).unwrap();
            let published = desktop_published(&members);
            assert_eq!(published.len(), 1);
            assert_eq!(published[0].label, "relay-1944 / kimi-k3");
            assert_eq!(hit(resolve_in(&fx, app, &id)).0, "relay-1944");
        }
    }

    mod agy {
        use super::*;

        fn card(id: &str, name: &str, protocol: &str, models: &[&str]) -> Provider {
            let mut options = serde_json::Map::new();
            for model in models {
                options.insert(
                    model.to_string(),
                    json!({"displayName": format!("{model} name"), "maxTokens": 128000}),
                );
            }
            let mut row = Provider::with_id(
                id.to_string(),
                name.to_string(),
                json!({
                    "env": {"GEMINI_API_KEY": "fixture", "GOOGLE_GEMINI_BASE_URL": format!("https://{id}.test")},
                    "gateway": {"wireProtocol": protocol, "models": models, "modelOptions": options},
                }),
                None,
            );
            row.category = Some("custom".to_string());
            row
        }

        /// agy 在聚合模式，默认那家是 packy（genai）。rc（genai）、ds（openai）、bare（没列模型）
        /// 在名单里。
        fn fixture() -> Fixture {
            let dir = tempfile::tempdir().unwrap();
            let store = DeviceStore::at(dir.path());
            let db = Database::memory().unwrap();
            let mut rc = card("rc", "RC", "genai", &["gemini-3.5-flash"]);
            rc.settings_config["gateway"]["modelOptions"]["gemini-3.5-flash"]["effortVariants"] =
                json!(["high"]);
            for row in [
                card("packy", "Packy", "genai", &["gemini-4-argon"]),
                rc,
                card("ds", "DeepSeek", "openai", &["deepseek-flash"]),
                card("bare", "Bare", "genai", &[]),
            ] {
                db.save_provider(&AppType::Agy, &row).unwrap();
            }
            state::update(&store, |live| {
                let agy = live.apps.entry("agy".to_string()).or_default();
                agy.mode = Some(state::Mode::Proxy);
                agy.proxy_route = Some("packy".to_string());
                agy.stack.enabled = true;
                agy.stack.members = ["packy", "rc", "ds", "bare"].map(str::to_string).to_vec();
                for id in ["packy", "rc", "ds", "bare"] {
                    agy.stack.keys.insert(id.to_string(), id.to_string());
                }
            })
            .unwrap();
            Fixture {
                _dir: dir,
                store,
                db,
            }
        }

        #[test]
        fn ids_use_a_double_dash_and_keep_the_effort_marker_on_the_model() {
            let app = AppType::Agy;
            assert_eq!(
                encode(&app, "rc", "gemini-3.5-flash@effort-high", false),
                "ccs-rc--gemini-3.5-flash@effort-high"
            );
            assert_eq!(
                decode(&app, "ccs-rc--gemini-3.5-flash@effort-high"),
                Decoded::Stack {
                    key: "rc",
                    model: "gemini-3.5-flash@effort-high",
                    one_m: false
                }
            );
            // 普通模型名、Codex 写法、Claude 写法都不是 agy 的聚合模型
            for plain in [
                "gemini-3.5-flash",
                "ccs-rc/gemini",
                "ccs-plain",
                "gemini--x",
            ] {
                assert_eq!(decode(&app, plain), Decoded::Plain, "{plain}");
            }
            assert_eq!(decode(&app, "ccs---m"), Decoded::Malformed);
        }

        #[test]
        fn members_publish_only_their_listed_models_in_the_default_protocol() {
            let fx = fixture();
            let stack = state::stack(&fx.store, "agy").unwrap();
            let members = members(&fx.db, &AppType::Agy, &stack, Some("packy")).unwrap();
            let reasons: Vec<_> = members
                .iter()
                .map(|member| (member.provider.id.as_str(), member.unpublished))
                .collect();
            assert_eq!(
                reasons,
                [
                    ("packy", None),
                    ("rc", None),
                    ("ds", Some(agy_unpublished::WIRE_PROTOCOL)),
                    ("bare", Some(agy_unpublished::NO_MODELS)),
                ]
            );
            let published = agy_published(&members, Some("genai"));
            let ids: Vec<_> = published
                .iter()
                .map(|entry| entry["modelId"].as_str().unwrap())
                .collect();
            // 默认那家的模型不带前缀（就是路由模式的那张表）；有变体的只发变体
            assert_eq!(ids, ["ccs-rc--gemini-3.5-flash@effort-high"]);
            // 档位在供应商名后面，桌面版才收得成一行
            assert_eq!(
                published[0]["displayName"],
                "gemini-3.5-flash name（RC） (High)"
            );
            assert_eq!(published[0]["maxTokens"], 128000);
        }

        #[test]
        fn a_member_whose_protocol_no_longer_matches_the_default_is_refused() {
            let fx = fixture();
            assert_eq!(
                hit(resolve_in(
                    &fx,
                    AppType::Agy,
                    "ccs-rc--gemini-3.5-flash@effort-high"
                )),
                (
                    "rc".to_string(),
                    "gemini-3.5-flash@effort-high".to_string(),
                    "ccs-rc--gemini-3.5-flash@effort-high".to_string()
                )
            );
            assert_eq!(
                miss(resolve_in(&fx, AppType::Agy, "ccs-ds--deepseek-flash")),
                StackMiss::WireProtocol
            );
            assert_eq!(
                miss(resolve_in(&fx, AppType::Agy, "ccs-nope--m")),
                StackMiss::Unknown
            );
            assert!(matches!(
                resolve_in(&fx, AppType::Agy, "gemini-4-argon"),
                Resolved::Plain
            ));
        }

        #[test]
        fn an_old_aggregated_id_cannot_route_a_direct_only_member() {
            let fx = fixture();
            let app = AppType::Agy;
            let model = "ccs-rc--gemini-3.5-flash@effort-high";
            let mut row = fx.db.get_provider_by_id("rc", &app).unwrap().unwrap();
            assert_eq!(hit(resolve_in(&fx, AppType::Agy, model)).0, "rc");

            row.settings_config["gateway"]["caCertPath"] = json!("/fixture/ca.pem");
            fx.db.save_provider(&app, &row).unwrap();
            assert!(agy_models("rc", &row, Some("genai")).is_empty());
            assert_eq!(
                miss(resolve_in(&fx, AppType::Agy, model)),
                StackMiss::CannotRoute
            );

            // 仍可路由时，旧会话里的模型名按原样交给上游判定。
            row.settings_config["gateway"] = json!({"wireProtocol": "genai"});
            fx.db.save_provider(&app, &row).unwrap();
            assert_eq!(hit(resolve_in(&fx, AppType::Agy, model)).0, "rc");
        }

        #[test]
        fn cards_that_can_only_connect_directly_publish_nothing() {
            let mut keyless = card("k", "Keyless", "genai", &["m"]);
            keyless.settings_config["env"]
                .as_object_mut()
                .unwrap()
                .remove("GEMINI_API_KEY");
            assert_eq!(
                agy_unpublished_reason(&keyless, None),
                Some(agy_unpublished::CANNOT_ROUTE)
            );
            assert!(agy_models("k", &keyless, None).is_empty());
            // 不在代理模式（没有默认那家）时不按协议比
            let ds = card("ds", "DeepSeek", "openai", &["deepseek-flash"]);
            assert_eq!(agy_unpublished_reason(&ds, None), None);
            assert_eq!(agy_models("ds", &ds, None).len(), 1);
        }
    }
}
