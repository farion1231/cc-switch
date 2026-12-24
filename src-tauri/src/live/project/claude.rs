//! Claude Code 的直连投影：供应商行 → `settings.json` 的关键字段和独有字段。
//!
//! 行里其余的键（旧版回填进来的插件、hooks，深链带进来的超时设置等）不投影：它们归
//! 用户和客户端，新版只从 live 里读写它们。

use std::collections::BTreeMap;
use std::path::Path;

use serde_json::{json, Map, Value};

use crate::live::floor;
use crate::live::patch::json::{ClearScope, JsonPatch};
use crate::live::patch::{KeyPath, LiveWriteError};
use crate::live::residue;
use crate::provider::Provider;

/// 旧 Bedrock API Key 预设把 Key 写在顶层 `apiKey`，Claude Code 读的是这个变量。
const BEDROCK_BEARER_ENV: &str = "AWS_BEARER_TOKEN_BEDROCK";

/// 一个供应商在 `settings.json` 里拥有的键。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ClaudeProjection {
    /// 顶层的关键字段（`model`、`apiKeyHelper` 等）。
    pub top: Map<String, Value>,
    /// `env` 里的关键字段（地址、凭据、模型名、协议选择器）。
    pub env: Map<String, Value>,
    /// `env` 里的供应商独有字段（兼容开关、窗口值）。
    pub exclusive: Map<String, Value>,
}

impl ClaudeProjection {
    /// 从供应商行（或编辑器里的完整配置）取出关键字段和独有字段。
    ///
    /// 存量的 Bedrock API Key 行在这里转换：选了 Bedrock、顶层有 `apiKey` 时，投影成
    /// `env.AWS_BEARER_TOKEN_BEDROCK`（`env` 里已有就以它为准），行本身不改写。
    pub fn of(settings: &Value) -> Self {
        Self::of_with_classifier(settings, false)
    }

    /// 按供应商投影：这家配了 auto mode 分类器时，不再下发网关兼容用的
    /// `CLAUDE_CODE_AUTO_MODE_SERVER=0`，Claude Code 继续发 `safeguards` 请求，
    /// 判定由本地代理用同一家供应商补回（见 `proxy::safeguards`）。
    pub fn of_provider(provider: &Provider) -> Self {
        let has_classifier = crate::settings::safeguards_classifier_model_for(provider).is_some();
        Self::of_with_classifier(&provider.settings_config, has_classifier)
    }

    /// 按配置内容投影；`has_classifier` 表示这家供应商是否会由本地代理补出判定。
    pub fn of_with_classifier(settings: &Value, has_classifier: bool) -> Self {
        let mut projection = Self::default();
        if let Some(root) = settings.as_object() {
            for (key, value) in root {
                if floor::claude_floor_top(key) {
                    projection.top.insert(key.clone(), value.clone());
                }
            }
        }
        if let Some(env) = settings.get("env").and_then(Value::as_object) {
            for (key, value) in env {
                if floor::claude_floor_env(key) {
                    projection.env.insert(key.clone(), value.clone());
                } else if floor::claude_exclusive_env(key) {
                    projection.exclusive.insert(key.clone(), value.clone());
                }
            }
        }

        if projection
            .env
            .get("CLAUDE_CODE_USE_BEDROCK")
            .is_some_and(is_truthy)
        {
            if let Some(key) = projection.top.shift_remove("apiKey") {
                projection
                    .env
                    .entry(BEDROCK_BEARER_ENV.to_string())
                    .or_insert(key);
            }
        }

        if has_classifier
            && projection
                .exclusive
                .get("CLAUDE_CODE_AUTO_MODE_SERVER")
                .is_some_and(is_off_switch)
        {
            projection.exclusive.remove("CLAUDE_CODE_AUTO_MODE_SERVER");
        }
        projection
    }

    fn set_entries(&self) -> Vec<(KeyPath, Value)> {
        let env = KeyPath::new(&["env"]);
        self.top
            .iter()
            .map(|(key, value)| (KeyPath::root().child(key), value.clone()))
            .chain(
                self.env
                    .iter()
                    .chain(&self.exclusive)
                    .map(|(key, value)| (env.child(key), value.clone())),
            )
            .collect()
    }
}

/// 以 live 为底切到 `target`：
/// - 关键字段：一律清空，再写 `target` 的；
/// - 独有字段：先删 `prev` 带进来、而且值没被改过的，再写 `target` 的；
/// - 残留清理：删掉旧版下发过的有害窗口值，`target` 自己要写的键除外。
///
/// `prev` 是 live 当前对应的供应商（直连指针指向的那家）；没有就只做残留清理。
pub fn direct_patch(prev: Option<&ClaudeProjection>, target: &ClaudeProjection) -> JsonPatch {
    let env = KeyPath::new(&["env"]);
    let outgoing = prev
        .into_iter()
        .flat_map(|prev| &prev.exclusive)
        .map(|(key, value)| (env.child(key), vec![value.clone()]));
    let residue = residue::CLAUDE_RESIDUE_ENV
        .iter()
        .map(|(key, values)| (env.child(key), residue::residue_values(values)));

    JsonPatch {
        clear: vec![
            ClearScope {
                parent: KeyPath::root(),
                is_floor: floor::claude_floor_top,
            },
            ClearScope {
                parent: env.clone(),
                is_floor: floor::claude_floor_env,
            },
        ],
        set: target.set_entries(),
        remove_if: outgoing.chain(residue).collect(),
        ..JsonPatch::default()
    }
}

/// 正在运行的 Claude Code 只会把 `settings.json` 的 `env` 增量合并进进程
/// （`Object.assign(process.env, env)`，Claude Code 2.1.318 核实）：新增、改值的键下一条请求
/// 就生效，从文件里删掉的键却留在进程里。从第三方切回官方时删掉 `ANTHROPIC_BASE_URL`、
/// 凭据，开着的会话就会一直走上一家（#7808，#3057 的真正原因）。
///
/// 这里列的键 Claude Code 读的时候空串等于没设（按真值判断，或先 trim）。切换时 live 里有、
/// 目标没有的，先写成 `""` 让开着的会话立刻丢掉旧值，过几秒再删掉（见
/// `claude_direct`），文件最终和直接删掉一样：空串不能长期留着，Claude Code 会把 settings
/// 的 `env` 传给它启动的子进程，有的 SDK 把空的 `ANTHROPIC_BASE_URL` 当成真地址；
/// 空串还会盖掉用户在 shell 里设的同名变量。
///
/// 只列核实过的：`AWS_*` 这类会原样传给子进程里的其他工具，空串的含义各家不同，照旧删。
pub const CLAUDE_HOT_UNSET_ENV: &[&str] = &[
    "ANTHROPIC_BASE_URL",
    "ANTHROPIC_AUTH_TOKEN",
    "ANTHROPIC_API_KEY",
    "ANTHROPIC_CUSTOM_HEADERS",
    "ANTHROPIC_MODEL",
    "ANTHROPIC_SMALL_FAST_MODEL",
    "ANTHROPIC_DEFAULT_OPUS_MODEL",
    "ANTHROPIC_DEFAULT_OPUS_MODEL_NAME",
    "ANTHROPIC_DEFAULT_OPUS_MODEL_DESCRIPTION",
    "ANTHROPIC_DEFAULT_SONNET_MODEL",
    "ANTHROPIC_DEFAULT_SONNET_MODEL_NAME",
    "ANTHROPIC_DEFAULT_SONNET_MODEL_DESCRIPTION",
    "ANTHROPIC_DEFAULT_HAIKU_MODEL",
    "ANTHROPIC_DEFAULT_HAIKU_MODEL_NAME",
    "ANTHROPIC_DEFAULT_HAIKU_MODEL_DESCRIPTION",
    "ANTHROPIC_DEFAULT_FABLE_MODEL",
    "ANTHROPIC_DEFAULT_FABLE_MODEL_NAME",
    "ANTHROPIC_DEFAULT_FABLE_MODEL_DESCRIPTION",
    "CLAUDE_CODE_SUBAGENT_MODEL",
];

/// 供应商独有字段里同样能用空串撤掉的键（见 [`CLAUDE_HOT_UNSET_ENV`]）。切走时只有
/// 「上一家带进来、值没被改过」的才会删（`remove_if`），墓碑也只落在这些键上；用户自己设成
/// 全局的照旧不动。
///
/// 每个键都在运行中的 Claude Code 2.1.318 上实测过：带着这个键启动，再把它写成 `""`，之后
/// 的请求（beta 头、请求体、`max_tokens`、thinking、工具表）和它认定的窗口、输出上限，都和
/// 没设过这个键的新会话一样；带着 `""` 新启动的会话也一样。
/// - 实测能撤掉旧值：思考开关、`EXTRA_BODY`、输出上限、上下文窗口；
/// - `CLAUDE_CODE_DISABLE_EXPERIMENTAL_BETAS` 只撤掉一部分：按请求决定的 beta（思考显示、
///   思考计数）恢复，工具搜索、上下文管理是启动时定的，要重启会话；
/// - 其余几个在单条请求里看不出效果（自动压缩时机、auto mode 分类器等），实测空串无害。
///
/// 不在这里的独有字段照旧直接删：`ENABLE_TOOL_SEARCH`、`DISABLE_INTERLEAVED_THINKING`、
/// `CLAUDE_CODE_DISABLE_1M_CONTEXT` 在启动时就定下来了，开着的会话写空串、删键都改不了，
/// 只能重启。
pub const CLAUDE_HOT_UNSET_EXCLUSIVE_ENV: &[&str] = &[
    "CLAUDE_CODE_DISABLE_THINKING",
    "CLAUDE_CODE_EXTRA_BODY",
    "CLAUDE_CODE_MAX_OUTPUT_TOKENS",
    "CLAUDE_CODE_MAX_CONTEXT_TOKENS",
    "CLAUDE_CODE_DISABLE_EXPERIMENTAL_BETAS",
    "CLAUDE_CODE_AUTO_COMPACT_WINDOW",
    "CLAUDE_CODE_ALWAYS_ENABLE_EFFORT",
    "CLAUDE_CODE_ENABLE_FINE_GRAINED_TOOL_STREAMING",
    "CLAUDE_CODE_DISABLE_ARTIFACT",
    "CLAUDE_CODE_AUTO_MODE_SERVER",
    "CLAUDE_CODE_DISABLE_UNKNOWN_MODEL_WINDOW_ENFORCEMENT",
    "CLAUDE_CODE_ENABLE_GATEWAY_MODEL_DISCOVERY",
];

/// 关键字段里能用空串撤掉的键（`clear` 会删掉所有目标不写的关键字段）。
fn claude_hot_unset_floor(key: &str) -> bool {
    CLAUDE_HOT_UNSET_ENV.contains(&key) || floor::CLAUDE_PROTOCOL_SELECTORS.contains(&key)
}

fn claude_hot_unset_env(key: &str) -> bool {
    claude_hot_unset_floor(key) || CLAUDE_HOT_UNSET_EXCLUSIVE_ENV.contains(&key)
}

/// 给写进 live 的切换补丁加上墓碑：`clear`、`remove_if` 要删的上面那些键改写成 `""`。
/// 只加在真正写盘的补丁上；编辑器显示、打开终端算的是切换后的样子，不带墓碑。
pub fn with_tombstones(mut patch: JsonPatch) -> JsonPatch {
    patch.tombstone.push(ClearScope {
        parent: KeyPath::new(&["env"]),
        is_floor: claude_hot_unset_env,
    });
    patch
}

/// 带墓碑的 `patch` 打在 `live` 上，真会写成 `""` 的 `env` 键：写前有值、写后是 `""`。
/// `patch` 自己写的键（目标卡把它们设成了 `""`）不算。没有墓碑、或 `patch` 打不上（写入
/// 本身也会失败）时为空。
///
/// 只记真写了的：记下的键要排一次删除，退出时还要等开着的会话读到，没写墓碑就不该等。
pub fn tombstone_keys(patch: &JsonPatch, live: &Value) -> Vec<String> {
    if patch.tombstone.is_empty() {
        return Vec::new();
    }
    let mut after = live.clone();
    if patch
        .apply_to(Path::new("settings.json"), &mut after)
        .is_err()
    {
        return Vec::new();
    }
    let (Some(before), Some(after)) = (
        live.get("env").and_then(Value::as_object),
        after.get("env").and_then(Value::as_object),
    ) else {
        return Vec::new();
    };
    let env = KeyPath::new(&["env"]);
    let set: std::collections::HashSet<&KeyPath> = patch.set.iter().map(|(path, _)| path).collect();
    before
        .iter()
        .filter(|(key, value)| {
            value
                .as_str()
                .map_or(!value.is_null(), |text| !text.trim().is_empty())
                && after.get(key.as_str()) == Some(&Value::String(String::new()))
                && !set.contains(&env.child(key))
        })
        .map(|(key, _)| key.clone())
        .collect()
}

/// 删掉墓碑的补丁：`keys` 里值还是 `""` 的删掉，其余的（之后又写回了真值）不动。
pub fn tombstone_sweep(keys: &[String]) -> JsonPatch {
    let env = KeyPath::new(&["env"]);
    JsonPatch {
        remove_if: keys
            .iter()
            .map(|key| (env.child(key), vec![Value::String(String::new())]))
            .collect(),
        ..JsonPatch::default()
    }
}

/// 在内存里算出「切到 `target` 之后 `settings.json` 会是什么样」，不写盘。
/// 编辑器显示和切换用的是同一个补丁。
pub fn project_onto(
    path: &Path,
    live: &Value,
    prev: Option<&ClaudeProjection>,
    target: &ClaudeProjection,
) -> Result<Value, LiveWriteError> {
    let mut doc = live.clone();
    direct_patch(prev, target).apply_to(path, &mut doc)?;
    Ok(doc)
}

/// 把关键字段和独有字段存回供应商行：行里这两类键换成 `projection` 的，其余内容原样
/// 保留（降级后旧版会整份使用这些行）。
///
/// 存量 Bedrock API Key 行（顶层 `apiKey`，`env` 里没有 `AWS_BEARER_TOKEN_BEDROCK`）的 Key
/// 仍存回顶层：投影把它挪进了 `env`，编辑器显示的也是 `env` 里的，但旧版的代理只从顶层
/// 读，存进 `env` 的话降级后代理模式就找不到 Key。
pub fn store_into_row(row: &Value, projection: &ClaudeProjection) -> Value {
    let legacy = legacy_bedrock_shape(row, projection);
    let projection = legacy.as_ref().unwrap_or(projection);
    let mut row = if row.is_object() {
        row.clone()
    } else {
        Value::Object(Map::new())
    };
    let env = KeyPath::new(&["env"]);
    let patch = JsonPatch {
        clear: vec![
            ClearScope {
                parent: KeyPath::root(),
                is_floor: floor::claude_floor_top,
            },
            ClearScope {
                parent: env.clone(),
                is_floor: floor::claude_floor_env,
            },
            ClearScope {
                parent: env,
                is_floor: floor::claude_exclusive_env,
            },
        ],
        set: projection.set_entries(),
        ..JsonPatch::default()
    };
    if patch
        .apply_to(Path::new("provider settings"), &mut row)
        .is_err()
    {
        // 行里的 `env` 不是对象：整个换成投影出来的 env。
        if let Some(root) = row.as_object_mut() {
            root.insert("env".to_string(), Value::Object(Map::new()));
        }
        patch
            .apply_to(Path::new("provider settings"), &mut row)
            .expect("env is an object now");
    }
    row
}

/// 行是存量 Bedrock API Key 的写法、存回的内容还是 Bedrock 带 Key 时，把 Key 放回顶层
/// `apiKey`（投影的反向转换）。
fn legacy_bedrock_shape(row: &Value, projection: &ClaudeProjection) -> Option<ClaudeProjection> {
    let legacy_row = row.get("apiKey").is_some()
        && row
            .get("env")
            .and_then(|env| env.get(BEDROCK_BEARER_ENV))
            .is_none();
    let bedrock = projection
        .env
        .get("CLAUDE_CODE_USE_BEDROCK")
        .is_some_and(is_truthy);
    if !legacy_row || !bedrock || projection.top.contains_key("apiKey") {
        return None;
    }
    let mut projection = projection.clone();
    let key = projection.env.shift_remove(BEDROCK_BEARER_ENV)?;
    projection.top.insert("apiKey".to_string(), key);
    Some(projection)
}

/// 代理模式下写进客户端的凭据占位符。旧版只认这个字面值来识别接管态，不能改。
pub const PROXY_TOKEN_PLACEHOLDER: &str = "PROXY_MANAGED";

/// 代理契约里的稳定模型别名：客户端只看到这几个名字，真实模型由代理映射。
///
/// Claude Code 按别名查自己的模型表决定思考参数：`claude-haiku-4-5` 被当成可关思考的旧
/// 模型，haiku 档会发 `thinking: disabled`，强制思考的上游直接拒（#8118）。别名要跟上
/// 当代模型。
const PROXY_HAIKU_ALIAS: &str = "claude-haiku-5-5";
const PROXY_SONNET_ALIAS: &str = "claude-sonnet-5";
const PROXY_OPUS_ALIAS: &str = "claude-opus-5";
const PROXY_FABLE_ALIAS: &str = "claude-fable-5";
// 写给 Claude Code 时用官方文档的小写形式（`opus[1m]`）；读取侧照旧大小写不敏感，旧配置里的
// `[1M]` 仍然认（#9757）。
pub(crate) const ONE_M_MARKER_FOR_CLIENT: &str = "[1m]";

/// 代理契约里怎么写凭据。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProxyAuth {
    /// 非托管路由：本地跳（客户端 → 本地代理）只写 `ANTHROPIC_AUTH_TOKEN` 占位符。
    /// 行里即便配的是 `ANTHROPIC_API_KEY`（如 OpenCode Go 预设，供上游跳用 x-api-key），
    /// 本地配置也不能带这个键——Claude Code 会把它当成用户自定义 API key 弹确认框，
    /// 默认拒绝后就是未登录会话；两个键都写还会触发「Both ... set」警告（#4919）。
    /// 上游跳用哪种头由路由按行内凭据注入（proxy/providers/claude.rs），与占位符键名无关。
    AuthToken,
    /// 托管账号（Copilot、Codex、xAI）：只写一个键，两个都在会触发 Claude Code 的
    /// 「Both ANTHROPIC_AUTH_TOKEN and ANTHROPIC_API_KEY set」警告（#4919）。
    /// - Codex 系要 `ANTHROPIC_AUTH_TOKEN`，缺了会弹登录提示（#3784）；
    /// - Copilot 默认也用 `ANTHROPIC_AUTH_TOKEN`：`ANTHROPIC_API_KEY` 占位会触发自定义 key
    ///   确认框，默认选项是拒绝，之后就是未登录；只有表单显式选了 `ANTHROPIC_API_KEY`
    ///   才用它，避开和 /login 的 key 冲突（#1049）。
    Managed { auth_token: bool },
}

/// Stack 模式下 Claude Code 单个档位解析后的模型。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StackRoleModel<'a> {
    /// 发布给客户端的 Stack id，1M 模型带 `[1m]`。
    pub id: &'a str,
    /// 模型自己的显示名（不带供应商名）。
    pub name: &'a str,
}

/// 代理契约：代理模式下 `settings.json` 的关键字段和独有字段。
///
/// - 关键字段：本地代理地址、占位凭据、按角色写的模型；其余关键字段（协议选择器、云凭据、
///   `/model` 的选择等）一律清空，否则 Claude Code 会绕过代理；
///   - 路由模式（`stack_roles` 为 `None`）：稳定的 `claude-*` 别名，显示名跟着路由供应商，
///     说明写 `<route_name> · <上游模型名>`，真实模型由代理映射；
///   - Stack 模式：逐档写解析后的 Stack id；未绑定的档位见 `mode::stack::claude_tier_defaults`；
/// - 独有字段：路由供应商的。它们在客户端发请求时生效，代理不能替它补上。
pub fn proxy_projection(
    route: &ClaudeProjection,
    route_name: &str,
    proxy_url: &str,
    auth: ProxyAuth,
    stack_roles: Option<&BTreeMap<&str, StackRoleModel<'_>>>,
) -> ClaudeProjection {
    let mut env = Map::new();
    env.insert(
        "ANTHROPIC_BASE_URL".to_string(),
        Value::String(proxy_url.to_string()),
    );
    let fields = match stack_roles {
        Some(roles) => stack_model_fields(&route.env, route_name, roles),
        None => proxy_model_fields(&route.env, route_name),
    };
    for (key, value) in fields {
        env.insert(key.to_string(), Value::String(value));
    }
    let placeholder = Value::String(PROXY_TOKEN_PLACEHOLDER.to_string());
    match auth {
        ProxyAuth::AuthToken => {
            env.insert("ANTHROPIC_AUTH_TOKEN".to_string(), placeholder);
        }
        ProxyAuth::Managed { auth_token } => {
            let key = if auth_token {
                "ANTHROPIC_AUTH_TOKEN"
            } else {
                "ANTHROPIC_API_KEY"
            };
            env.insert(key.to_string(), placeholder);
        }
    }
    ClaudeProjection {
        top: Map::new(),
        env,
        exclusive: route.exclusive.clone(),
    }
}

/// Claude Code 的四个档位。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Tier {
    Opus,
    Fable,
    Sonnet,
    Haiku,
}

impl Tier {
    /// 菜单里的顺序，和 Claude Code 内置菜单一致。
    const MENU_ORDER: [Tier; 4] = [Tier::Opus, Tier::Fable, Tier::Sonnet, Tier::Haiku];
    /// env 的写入顺序（`serde_json` 保序，改了会让 `settings.json` 里的键挪位置）。
    pub(crate) const ENV_ORDER: [Tier; 4] = [Tier::Haiku, Tier::Sonnet, Tier::Opus, Tier::Fable];

    /// 档位别名：`--model` 和 `modelPicker` 都认，按 `ANTHROPIC_DEFAULT_*_MODEL` 解析。
    pub(crate) fn alias(self) -> &'static str {
        match self {
            Tier::Opus => "opus",
            Tier::Fable => "fable",
            Tier::Sonnet => "sonnet",
            Tier::Haiku => "haiku",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Tier::Opus => "Opus",
            Tier::Fable => "Fable",
            Tier::Sonnet => "Sonnet",
            Tier::Haiku => "Haiku",
        }
    }

    pub(crate) fn model_key(self) -> &'static str {
        match self {
            Tier::Opus => "ANTHROPIC_DEFAULT_OPUS_MODEL",
            Tier::Fable => "ANTHROPIC_DEFAULT_FABLE_MODEL",
            Tier::Sonnet => "ANTHROPIC_DEFAULT_SONNET_MODEL",
            Tier::Haiku => "ANTHROPIC_DEFAULT_HAIKU_MODEL",
        }
    }

    pub(crate) fn name_key(self) -> &'static str {
        match self {
            Tier::Opus => "ANTHROPIC_DEFAULT_OPUS_MODEL_NAME",
            Tier::Fable => "ANTHROPIC_DEFAULT_FABLE_MODEL_NAME",
            Tier::Sonnet => "ANTHROPIC_DEFAULT_SONNET_MODEL_NAME",
            Tier::Haiku => "ANTHROPIC_DEFAULT_HAIKU_MODEL_NAME",
        }
    }

    fn description_key(self) -> &'static str {
        match self {
            Tier::Opus => "ANTHROPIC_DEFAULT_OPUS_MODEL_DESCRIPTION",
            Tier::Fable => "ANTHROPIC_DEFAULT_FABLE_MODEL_DESCRIPTION",
            Tier::Sonnet => "ANTHROPIC_DEFAULT_SONNET_MODEL_DESCRIPTION",
            Tier::Haiku => "ANTHROPIC_DEFAULT_HAIKU_MODEL_DESCRIPTION",
        }
    }

    fn proxy_alias(self) -> &'static str {
        match self {
            Tier::Opus => PROXY_OPUS_ALIAS,
            Tier::Fable => PROXY_FABLE_ALIAS,
            Tier::Sonnet => PROXY_SONNET_ALIAS,
            Tier::Haiku => PROXY_HAIKU_ALIAS,
        }
    }

    /// haiku 别名不带 1M 标记（`claude-haiku-5-5` 本身就按 1M 算）。
    fn supports_one_m(self) -> bool {
        self != Tier::Haiku
    }
}

/// 一个档位实际用的上游模型和显示名。
struct TierModel<'a> {
    tier: Tier,
    upstream: &'a str,
    display_name: String,
}

impl TierModel<'_> {
    /// `/model` 里的说明：`<供应商名> · <上游模型名> · <窗口>`，窗口只在上游标了 1M 时写；
    /// 行里自己写了说明就用它的。
    fn description(&self, env: &Map<String, Value>, provider_name: &str) -> String {
        env_string(env, self.tier.description_key())
            .map(str::to_string)
            .unwrap_or_else(|| {
                let model =
                    crate::proxy::model_mapper::strip_one_m_suffix_for_upstream(self.upstream);
                let window = if has_one_m_marker(self.upstream) {
                    1_000_000
                } else {
                    0
                };
                crate::mode::stack::provider_model_description(provider_name, model.trim(), window)
            })
    }

    /// 菜单的一行：`model` 写档位别名，选中后存回的仍是 `"sonnet"` 这类别名，和内置菜单
    /// 一样；标题 `<档位> · <显示名>`（几档回落到同一个模型时也分得清）。
    fn picker_row(&self, env: &Map<String, Value>, provider_name: &str) -> Value {
        let description = self.description(env, provider_name);
        let name = if self.display_name.is_empty() {
            self.upstream
        } else {
            &self.display_name
        };
        json!({
            "model": self.tier.alias(),
            "label": format!("{} · {name}", self.tier.label()),
            "description": description,
        })
    }
}

/// 档位显示名：行里写了 `_MODEL_NAME` 用它的，否则是去掉 1M 标记的上游模型名。
fn tier_model<'a>(env: &Map<String, Value>, tier: Tier, upstream: &'a str) -> TierModel<'a> {
    let display_name = env_string(env, tier.name_key())
        .map(str::to_string)
        .unwrap_or_else(|| {
            crate::proxy::model_mapper::strip_one_m_suffix_for_upstream(upstream)
                .trim()
                .to_string()
        });
    TierModel {
        tier,
        upstream,
        display_name,
    }
}

/// 路由模式下各档位的上游模型，回落顺序见 [`proxy_model_fields`]。
fn route_roles(env: &Map<String, Value>) -> Vec<TierModel<'_>> {
    let default_model = env_string(env, "ANTHROPIC_MODEL");
    let small_fast_model = env_string(env, "ANTHROPIC_SMALL_FAST_MODEL");
    Tier::ENV_ORDER
        .into_iter()
        .filter_map(|tier| {
            let own = env_string(env, tier.model_key());
            let upstream = match tier {
                Tier::Haiku => own.or(small_fast_model).or(default_model),
                Tier::Sonnet | Tier::Opus => own.or(default_model).or(small_fast_model),
                Tier::Fable => own,
            }?;
            Some(tier_model(env, tier, upstream))
        })
        .collect()
}

/// 「打开终端」临时 `--settings` 文件里的菜单。`modelPicker` 按层级整个胜出、不合并：这里
/// 不写的话，用户级 `settings.json` 里路由 / 聚合模式的菜单会漏进这个只连一家的终端。
/// 只列这张卡显式配了的档位（直连时 Claude Code 不会把别名回落到 `ANTHROPIC_MODEL`）；
/// 一个都没配时写一个空菜单，显示内置菜单。
pub(crate) fn terminal_model_picker(env: &Map<String, Value>, provider_name: &str) -> Value {
    let rows: Vec<Value> = Tier::MENU_ORDER
        .into_iter()
        .filter_map(|tier| env_string(env, tier.model_key()).map(|up| tier_model(env, tier, up)))
        .map(|role| role.picker_row(env, provider_name))
        .collect();
    // 有行时只显示 Default 行和这些行。
    json!({ "replaceBuiltInOptions": !rows.is_empty(), "options": rows })
}

/// 按角色写的模型别名和显示名。
///
/// 回落顺序：haiku 用自己的、再用 `ANTHROPIC_SMALL_FAST_MODEL`、再用 `ANTHROPIC_MODEL`；
/// sonnet、opus 用自己的、再用 `ANTHROPIC_MODEL`、再用 `ANTHROPIC_SMALL_FAST_MODEL`；
/// fable 没配就不写（映射侧会 fable→opus 降级，和官方一致）。上游模型带 1M 标记时，
/// 别名也带上，Claude Code 才按 1M 计算窗口。
///
/// 说明（`_MODEL_DESCRIPTION`）写 `<供应商名> · <上游模型名> · <窗口>`：不写的话 `/model`
/// 只显示「Custom Sonnet model」，看不出是哪家的哪个模型。Claude Desktop 内嵌的 Claude Code
/// 在进程环境里把地址设成官方，会忽略这些变量，菜单照旧是 Anthropic 的，和实际一致。
fn proxy_model_fields(env: &Map<String, Value>, route_name: &str) -> Vec<(&'static str, String)> {
    let mut fields = Vec::with_capacity(13);
    for role in route_roles(env) {
        let alias = client_alias_for_upstream(role.tier.proxy_alias(), role.upstream);
        let mut client_model = alias.to_string();
        if role.tier.supports_one_m() && has_one_m_marker(role.upstream) {
            client_model.push_str(ONE_M_MARKER_FOR_CLIENT);
        }
        fields.push((role.tier.model_key(), client_model));
        let description = role.description(env, route_name);
        if !role.display_name.is_empty() {
            fields.push((role.tier.name_key(), role.display_name));
        }
        fields.push((role.tier.description_key(), description));
    }
    if let Some(subagent) = env_string(env, "CLAUDE_CODE_SUBAGENT_MODEL") {
        fields.push((
            "CLAUDE_CODE_SUBAGENT_MODEL",
            client_model_for_subagent(subagent),
        ));
    }
    fields
}

/// 上游是比代际别名更新的小版本（Opus / Sonnet 5.5、Fable 5.1 / 5.2）时，Claude Code
/// 目录里对应的客户端 id。
///
/// Claude Code 按客户端 id 查自己的模型表决定显示名和输出上限：`claude-opus-5` 是
/// 「Opus 5」、64K 输出，`claude-opus-5-5` 才是「Opus 5.5」、128K；`claude-fable-5` 同样
/// 只是「Fable 5」（#9608）。上游配的是小版本却写代际别名，菜单显示错、长输出被截断。
/// 上游 id 的分隔符各家不同（`claude-opus-5.5`、`claude-opus-5-5`、`anthropic/claude-opus-5.5`、
/// 带日期的），按版本号匹配。每项是（代际别名, 家族前缀, 小版本号, 目录 id）。
///
/// 这张表也供反向映射用：接管写出的目录 id 要能被 [`ModelMapping::map_model`] 认成
/// 同一个子代理模型。
const POINT_RELEASE_CLIENT_IDS: &[(&str, &str, &str, &str)] = &[
    (PROXY_OPUS_ALIAS, "opus-5", "5", "claude-opus-5-5"),
    (PROXY_SONNET_ALIAS, "sonnet-5", "5", "claude-sonnet-5-5"),
    (PROXY_FABLE_ALIAS, "fable-5", "2", "claude-fable-5-2"),
    (PROXY_FABLE_ALIAS, "fable-5", "1", "claude-fable-5-1"),
];

pub(crate) fn point_release_client_id(family_alias: &str, upstream: &str) -> Option<&'static str> {
    let id = crate::proxy::model_mapper::strip_one_m_suffix_for_upstream(upstream)
        .trim()
        .to_ascii_lowercase();
    POINT_RELEASE_CLIENT_IDS
        .iter()
        .filter(|(alias, _, _, _)| *alias == family_alias)
        .find(|(_, stem, minor, _)| {
            ['.', '-'].iter().any(|sep| {
                let needle = format!("{stem}{sep}{minor}");
                id.find(&needle).is_some_and(|at| {
                    let rest = &id[at + needle.len()..];
                    !rest.starts_with(|c: char| c.is_ascii_digit() || c == '.')
                })
            })
        })
        .map(|(_, _, _, client)| *client)
}

fn client_alias_for_upstream<'a>(default_alias: &'a str, upstream: &str) -> &'a str {
    point_release_client_id(default_alias, upstream).unwrap_or(default_alias)
}

/// 子代理模型原样写给客户端；上游是小版本时同样换成目录 id，否则 Claude Code 不认识它。
pub(crate) fn client_model_for_subagent(upstream: &str) -> String {
    let Some(alias) = [PROXY_OPUS_ALIAS, PROXY_SONNET_ALIAS, PROXY_FABLE_ALIAS]
        .into_iter()
        .find_map(|family| point_release_client_id(family, upstream))
    else {
        return upstream.to_string();
    };
    let mut client_model = alias.to_string();
    if has_one_m_marker(upstream) {
        client_model.push_str(ONE_M_MARKER_FOR_CLIENT);
    }
    client_model
}

/// Stack 模式按档写 Stack id。包括 Haiku 在内的 1M 模型都带 `[1m]`：Stack id 不是 `claude-`
/// 开头，不带标记 Claude Code 会按 200K 算。子代理跟随主模型，不写单独的模型。
fn stack_model_fields(
    route_env: &Map<String, Value>,
    route_name: &str,
    roles: &BTreeMap<&str, StackRoleModel<'_>>,
) -> Vec<(&'static str, String)> {
    let mut fields = if roles.len() == Tier::ENV_ORDER.len() {
        Vec::with_capacity(roles.len() * 2)
    } else {
        // 没有默认 Stack 模型时，缺的档仍用路由契约；已绑定的档不沿用路由的名称或说明。
        let mut fields = proxy_model_fields(route_env, route_name);
        fields.retain(|(key, _)| {
            *key != "CLAUDE_CODE_SUBAGENT_MODEL"
                && !Tier::ENV_ORDER.into_iter().any(|tier| {
                    roles.contains_key(tier.alias())
                        && [tier.model_key(), tier.name_key(), tier.description_key()].contains(key)
                })
        });
        fields
    };
    for tier in Tier::ENV_ORDER {
        let Some(model) = roles.get(tier.alias()) else {
            continue;
        };
        fields.push((tier.model_key(), model.id.to_string()));
        let name = model.name.trim();
        if !name.is_empty() {
            fields.push((tier.name_key(), name.to_string()));
        }
    }
    fields
}

pub(crate) fn env_string<'a>(env: &'a Map<String, Value>, key: &str) -> Option<&'a str> {
    env.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
}

pub(crate) fn has_one_m_marker(model: &str) -> bool {
    model
        .trim_end()
        .to_ascii_lowercase()
        .ends_with(crate::claude_desktop_config::ONE_M_CONTEXT_MARKER)
}

fn is_truthy(value: &Value) -> bool {
    match value {
        Value::Bool(flag) => *flag,
        Value::Number(number) => number.as_f64().is_some_and(|n| n != 0.0),
        Value::String(text) => matches!(
            text.trim().to_ascii_lowercase().as_str(),
            "1" | "true" | "yes" | "on"
        ),
        _ => false,
    }
}

fn is_off_switch(value: &Value) -> bool {
    match value {
        Value::Bool(flag) => !*flag,
        Value::Number(number) => number.as_f64() == Some(0.0),
        Value::String(text) => matches!(
            text.trim().to_ascii_lowercase().as_str(),
            "0" | "false" | "no" | "off" | ""
        ),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn project(live: &Value, prev: Option<&Value>, target: &Value) -> Value {
        let prev = prev.map(ClaudeProjection::of);
        project_onto(
            Path::new("settings.json"),
            live,
            prev.as_ref(),
            &ClaudeProjection::of(target),
        )
        .expect("project")
    }

    fn qwen() -> Value {
        json!({ "env": {
            "ANTHROPIC_BASE_URL": "https://qwen.example",
            "ANTHROPIC_AUTH_TOKEN": "sk-qwen",
            "CLAUDE_CODE_MAX_CONTEXT_TOKENS": "983616",
            "API_TIMEOUT_MS": "300000"
        }})
    }

    fn kimi() -> Value {
        json!({ "env": {
            "ANTHROPIC_BASE_URL": "https://kimi.example",
            "ANTHROPIC_AUTH_TOKEN": "sk-kimi",
            "CLAUDE_CODE_MAX_CONTEXT_TOKENS": "262144",
            "CLAUDE_CODE_DISABLE_ARTIFACT": "1"
        }})
    }

    #[test]
    fn projection_takes_key_and_exclusive_fields_only() {
        let row = json!({
            "model": "picked",
            "hooks": { "Stop": [] },
            "env": {
                "ANTHROPIC_BASE_URL": "https://a.example",
                "CLAUDE_CODE_USE_POWERSHELL_TOOL": "1",
                "ENABLE_TOOL_SEARCH": "true",
                "API_TIMEOUT_MS": "300000"
            }
        });
        let projection = ClaudeProjection::of(&row);
        assert_eq!(
            projection.top,
            json!({ "model": "picked" }).as_object().unwrap().clone()
        );
        assert_eq!(
            Value::Object(projection.env),
            json!({ "ANTHROPIC_BASE_URL": "https://a.example" })
        );
        assert_eq!(
            Value::Object(projection.exclusive),
            json!({ "ENABLE_TOOL_SEARCH": "true" })
        );
    }

    #[test]
    fn legacy_bedrock_api_key_becomes_the_bearer_env() {
        let legacy = json!({
            "apiKey": "legacy-key",
            "env": { "CLAUDE_CODE_USE_BEDROCK": "1", "AWS_REGION": "us-west-2" }
        });
        let projection = ClaudeProjection::of(&legacy);
        assert!(projection.top.is_empty());
        assert_eq!(projection.env[BEDROCK_BEARER_ENV], json!("legacy-key"));

        let both = json!({
            "apiKey": "stale",
            "env": { "CLAUDE_CODE_USE_BEDROCK": "1", BEDROCK_BEARER_ENV: "fresh" }
        });
        assert_eq!(
            ClaudeProjection::of(&both).env[BEDROCK_BEARER_ENV],
            json!("fresh")
        );

        // 没选 Bedrock 时顶层 apiKey 原样投影。
        let plain = json!({ "apiKey": "k" });
        assert_eq!(ClaudeProjection::of(&plain).top["apiKey"], json!("k"));
    }

    #[test]
    fn switching_replaces_key_fields_and_keeps_everything_else_in_place() {
        let live = json!({
            "model": "qwen-picked",
            "env": {
                "ANTHROPIC_BASE_URL": "https://qwen.example",
                "CLAUDE_CODE_USE_POWERSHELL_TOOL": "1",
                "ANTHROPIC_AUTH_TOKEN": "sk-qwen",
                "CLAUDE_CODE_MAX_CONTEXT_TOKENS": "983616",
                "API_TIMEOUT_MS": "300000"
            },
            "hooks": { "Stop": [] }
        });
        let out = project(&live, Some(&qwen()), &kimi());
        assert_eq!(
            serde_json::to_string(&out).unwrap(),
            serde_json::to_string(&json!({
                "env": {
                    "ANTHROPIC_BASE_URL": "https://kimi.example",
                    "CLAUDE_CODE_USE_POWERSHELL_TOOL": "1",
                    "ANTHROPIC_AUTH_TOKEN": "sk-kimi",
                    "CLAUDE_CODE_MAX_CONTEXT_TOKENS": "262144",
                    "API_TIMEOUT_MS": "300000",
                    "CLAUDE_CODE_DISABLE_ARTIFACT": "1"
                },
                "hooks": { "Stop": [] }
            }))
            .unwrap()
        );
    }

    #[test]
    fn exclusive_fields_leave_only_when_unchanged() {
        let official = json!({ "env": {} });
        let live = json!({ "env": {
            "ANTHROPIC_BASE_URL": "https://kimi.example",
            "CLAUDE_CODE_DISABLE_ARTIFACT": "1",
            "CLAUDE_CODE_MAX_CONTEXT_TOKENS": "262144"
        }});
        assert_eq!(
            project(&live, Some(&kimi()), &official),
            json!({ "env": {} })
        );

        // 用户在 live 里把它改成了 0：不是 CC Switch 写的，保留。
        let edited = json!({ "env": { "CLAUDE_CODE_DISABLE_ARTIFACT": "0" } });
        assert_eq!(
            project(&edited, Some(&kimi()), &official),
            json!({ "env": { "CLAUDE_CODE_DISABLE_ARTIFACT": "0" } })
        );
    }

    #[test]
    fn gateway_compat_switches_reach_settings_json() {
        // 回归：auto mode 的服务端分类器只有官方端点支持，网关场景的供应商行要带
        // `CLAUDE_CODE_AUTO_MODE_SERVER=0`（官方文档给代理、网关的兼容选项）。
        // 它此前不在独有字段清单里，行里写了也到不了 settings.json。
        let gateway = json!({ "env": {
            "ANTHROPIC_BASE_URL": "https://gw.example",
            "ANTHROPIC_AUTH_TOKEN": "sk-gw",
            "CLAUDE_CODE_AUTO_MODE_SERVER": "0"
        }});
        let live = json!({ "env": {
            "ANTHROPIC_BASE_URL": "https://kimi.example",
            "ANTHROPIC_AUTH_TOKEN": "sk-kimi"
        }});
        let out = project(&live, Some(&kimi()), &gateway);
        assert_eq!(out["env"]["CLAUDE_CODE_AUTO_MODE_SERVER"], json!("0"));

        // 切回不带它的官方端点：值没被改过，跟着上一家走。
        let live = json!({ "env": {
            "ANTHROPIC_BASE_URL": "https://gw.example",
            "ANTHROPIC_AUTH_TOKEN": "sk-gw",
            "CLAUDE_CODE_AUTO_MODE_SERVER": "0"
        }});
        let official = json!({ "env": { "ANTHROPIC_AUTH_TOKEN": "sk-official" } });
        assert_eq!(
            project(&live, Some(&gateway), &official)["env"].get("CLAUDE_CODE_AUTO_MODE_SERVER"),
            None
        );
    }

    #[test]
    fn residue_goes_but_the_targets_own_value_stays_in_place() {
        // 旧版给 Kimi 注入的 262144，上一家行里没有：残留清理兜住。
        let live = json!({ "env": {
            "CLAUDE_CODE_MAX_CONTEXT_TOKENS": "262144",
            "CLAUDE_CODE_AUTO_COMPACT_WINDOW": 262144,
            "DEBUG": "1"
        }});
        let bare_kimi = json!({ "env": { "ANTHROPIC_BASE_URL": "https://kimi.example" } });
        assert_eq!(
            project(&live, Some(&bare_kimi), &json!({})),
            json!({ "env": { "DEBUG": "1" } })
        );

        // 切入千问：它自己要写 983616，不能被残留清理删掉，也不挪位置。
        let live = json!({ "env": {
            "CLAUDE_CODE_MAX_CONTEXT_TOKENS": "983616",
            "DEBUG": "1"
        }});
        let out = project(&live, None, &qwen());
        assert_eq!(
            out["env"]
                .as_object()
                .unwrap()
                .keys()
                .next()
                .map(String::as_str),
            Some("CLAUDE_CODE_MAX_CONTEXT_TOKENS")
        );
        assert_eq!(
            out["env"]["CLAUDE_CODE_MAX_CONTEXT_TOKENS"],
            json!("983616")
        );
    }

    #[test]
    fn user_window_values_that_cc_switch_never_sent_are_kept() {
        let live = json!({ "env": { "CLAUDE_CODE_MAX_CONTEXT_TOKENS": "500000" } });
        assert_eq!(project(&live, None, &json!({})), live);
    }

    #[test]
    fn storing_into_a_row_keeps_its_other_content() {
        let row = json!({
            "hooks": { "Stop": [] },
            "apiKey": "legacy",
            "env": {
                "ANTHROPIC_BASE_URL": "https://old.example",
                "API_TIMEOUT_MS": "300000",
                "CLAUDE_CODE_DISABLE_ARTIFACT": "1"
            }
        });
        let edited = ClaudeProjection::of(&json!({ "env": {
            "ANTHROPIC_BASE_URL": "https://new.example",
            "ENABLE_TOOL_SEARCH": "true"
        }}));
        assert_eq!(
            store_into_row(&row, &edited),
            json!({
                "hooks": { "Stop": [] },
                "env": {
                    "ANTHROPIC_BASE_URL": "https://new.example",
                    "API_TIMEOUT_MS": "300000",
                    "ENABLE_TOOL_SEARCH": "true"
                }
            })
        );
        assert_eq!(
            store_into_row(&json!({ "env": "oops" }), &edited)["env"],
            json!({ "ANTHROPIC_BASE_URL": "https://new.example", "ENABLE_TOOL_SEARCH": "true" })
        );
    }

    #[test]
    fn a_legacy_bedrock_row_keeps_its_key_at_the_top_level() {
        let row = json!({
            "apiKey": "old-key",
            "env": { "CLAUDE_CODE_USE_BEDROCK": "1", "AWS_REGION": "us-east-1" }
        });
        let projected = ClaudeProjection::of(&row);
        assert_eq!(projected.env[BEDROCK_BEARER_ENV], "old-key");
        assert_eq!(store_into_row(&row, &projected), row, "round trip");

        // 编辑器里改了 Key：新值还存回顶层。
        let mut edited = projected.clone();
        edited
            .env
            .insert(BEDROCK_BEARER_ENV.to_string(), json!("new-key"));
        let stored = store_into_row(&row, &edited);
        assert_eq!(stored["apiKey"], "new-key");
        assert!(stored["env"].get(BEDROCK_BEARER_ENV).is_none());

        // 删了 Key、不再用 Bedrock、或者行本来就是 env 写法：按投影存。
        let mut removed = projected.clone();
        removed.env.shift_remove(BEDROCK_BEARER_ENV);
        assert!(store_into_row(&row, &removed).get("apiKey").is_none());
        let mut not_bedrock = projected.clone();
        not_bedrock.env.shift_remove("CLAUDE_CODE_USE_BEDROCK");
        let stored = store_into_row(&row, &not_bedrock);
        assert!(stored.get("apiKey").is_none());
        assert_eq!(stored["env"][BEDROCK_BEARER_ENV], "old-key");
        let env_row = json!({ "env": {
            "CLAUDE_CODE_USE_BEDROCK": "1",
            BEDROCK_BEARER_ENV: "env-key"
        }});
        assert_eq!(
            store_into_row(&env_row, &ClaudeProjection::of(&env_row)),
            env_row
        );
    }

    #[test]
    fn stack_mode_points_every_alias_at_the_default_model() {
        let row = json!({ "env": {
            "ANTHROPIC_AUTH_TOKEN": "sk",
            "ANTHROPIC_MODEL": "glm-5.2[1M]",
            "ANTHROPIC_DEFAULT_HAIKU_MODEL": "glm-4.7-air",
            "ANTHROPIC_DEFAULT_OPUS_MODEL_NAME": "ignored",
            "CLAUDE_CODE_SUBAGENT_MODEL": "glm-4.7-air"
        }});
        let route = ClaudeProjection::of(&row);
        let roles = ["haiku", "sonnet", "opus", "fable"]
            .into_iter()
            .map(|role| {
                (
                    role,
                    StackRoleModel {
                        id: "ccs-claude-z--glm-5.2[1m]",
                        name: "GLM 5.2",
                    },
                )
            })
            .collect();
        let stacked = proxy_projection(
            &route,
            "Route",
            "http://127.0.0.1:15721",
            ProxyAuth::AuthToken,
            Some(&roles),
        );
        let env = |key: &str| stacked.env.get(key).and_then(Value::as_str);
        // haiku 档也带 1M 标记：Stack id 不是 claude- 开头，不带标记会按 200K 算。
        for role in ["HAIKU", "SONNET", "OPUS", "FABLE"] {
            assert_eq!(
                env(&format!("ANTHROPIC_DEFAULT_{role}_MODEL")),
                Some("ccs-claude-z--glm-5.2[1m]")
            );
        }
        for role in ["HAIKU", "SONNET", "OPUS", "FABLE"] {
            assert_eq!(
                env(&format!("ANTHROPIC_DEFAULT_{role}_MODEL_NAME")),
                Some("GLM 5.2")
            );
        }
        assert_eq!(env("CLAUDE_CODE_SUBAGENT_MODEL"), None);
        assert_eq!(env("ANTHROPIC_AUTH_TOKEN"), Some(PROXY_TOKEN_PLACEHOLDER));

        // 路由模式照旧写 `claude-*` 别名和行里的子代理模型。
        let routed = proxy_projection(
            &route,
            "Route",
            "http://127.0.0.1:15721",
            ProxyAuth::AuthToken,
            None,
        );
        assert_eq!(
            routed.env["ANTHROPIC_DEFAULT_SONNET_MODEL"],
            "claude-sonnet-5[1m]"
        );
        assert_eq!(routed.env["CLAUDE_CODE_SUBAGENT_MODEL"], "glm-4.7-air");
        // `/model` 的说明：哪家的哪个模型，上游标了 1M 才写窗口；fable 没配不写；不写菜单。
        assert_eq!(
            routed.env["ANTHROPIC_DEFAULT_SONNET_MODEL_DESCRIPTION"],
            "Route · glm-5.2 · 1M"
        );
        assert_eq!(
            routed.env["ANTHROPIC_DEFAULT_HAIKU_MODEL_DESCRIPTION"],
            "Route · glm-4.7-air"
        );
        assert!(routed
            .env
            .get("ANTHROPIC_DEFAULT_FABLE_MODEL_DESCRIPTION")
            .is_none());
        assert!(routed.top.is_empty());
        // 行里自己写的说明优先。
        let mut own = row.clone();
        own["env"]["ANTHROPIC_DEFAULT_OPUS_MODEL_DESCRIPTION"] = json!("mine");
        let routed = proxy_projection(
            &ClaudeProjection::of(&own),
            "Route",
            "http://127.0.0.1:15721",
            ProxyAuth::AuthToken,
            None,
        );
        assert_eq!(
            routed.env["ANTHROPIC_DEFAULT_OPUS_MODEL_DESCRIPTION"],
            "mine"
        );
        // Stack 模式由 modelPicker 列模型（控制器写），四档不写说明。
        assert!(stacked.top.is_empty());
        assert!(stacked
            .env
            .keys()
            .all(|key| !key.ends_with("_MODEL_DESCRIPTION")));
    }

    #[test]
    fn stack_override_keeps_route_metadata_only_for_unbound_tiers() {
        let route = ClaudeProjection::of(&json!({ "env": {
            "ANTHROPIC_MODEL": "claude-opus-5.5",
            "ANTHROPIC_DEFAULT_SONNET_MODEL": "old-sonnet",
            "ANTHROPIC_DEFAULT_SONNET_MODEL_NAME": "Old Sonnet",
            "CLAUDE_CODE_SUBAGENT_MODEL": "old-sonnet"
        }}));
        let roles = BTreeMap::from([(
            "sonnet",
            StackRoleModel {
                id: "ccs-claude-alt--new-sonnet",
                name: "New Sonnet",
            },
        )]);
        let stacked = proxy_projection(
            &route,
            "Route",
            "http://127.0.0.1:15721",
            ProxyAuth::AuthToken,
            Some(&roles),
        );
        let env = |key: &str| stacked.env.get(key).and_then(Value::as_str);
        assert_eq!(
            env("ANTHROPIC_DEFAULT_SONNET_MODEL"),
            Some("ccs-claude-alt--new-sonnet")
        );
        assert_eq!(
            env("ANTHROPIC_DEFAULT_SONNET_MODEL_NAME"),
            Some("New Sonnet")
        );
        assert_eq!(env("ANTHROPIC_DEFAULT_SONNET_MODEL_DESCRIPTION"), None);
        assert_eq!(env("ANTHROPIC_DEFAULT_OPUS_MODEL"), Some("claude-opus-5-5"));
        assert_eq!(
            env("ANTHROPIC_DEFAULT_OPUS_MODEL_DESCRIPTION"),
            Some("Route · claude-opus-5.5")
        );
        assert_eq!(env("CLAUDE_CODE_SUBAGENT_MODEL"), None);
    }

    #[test]
    fn route_mode_always_places_the_placeholder_in_auth_token() {
        // #8104：行里只有 `ANTHROPIC_API_KEY`（如 OpenCode Go 预设，供上游跳用
        // x-api-key）时，本地占位符也不能落在这个键上——Claude Code 会把它当成
        // 用户自定义 API key 弹确认框，默认拒绝后就是未登录会话。上游跳用哪种
        // 头由路由按行内凭据注入，与占位符键名无关。
        let api_key_only = ClaudeProjection::of(&json!({ "env": {
            "ANTHROPIC_BASE_URL": "https://opencode.ai/zen/go",
            "ANTHROPIC_API_KEY": "sk-go"
        }}));
        let projected = proxy_projection(
            &api_key_only,
            "Route",
            "http://127.0.0.1:15721",
            ProxyAuth::AuthToken,
            None,
        );
        assert_eq!(
            projected.env["ANTHROPIC_AUTH_TOKEN"],
            PROXY_TOKEN_PLACEHOLDER
        );
        assert!(
            !projected.env.contains_key("ANTHROPIC_API_KEY"),
            "route mode must not present the placeholder as a custom API key"
        );

        // 两个键都在也不写 API_KEY：避开 Claude Code 的
        // 「Both ANTHROPIC_AUTH_TOKEN and ANTHROPIC_API_KEY set」警告（#4919）。
        let both = ClaudeProjection::of(&json!({ "env": {
            "ANTHROPIC_BASE_URL": "https://relay.example",
            "ANTHROPIC_AUTH_TOKEN": "sk-bearer",
            "ANTHROPIC_API_KEY": "sk-x-api"
        }}));
        let projected = proxy_projection(
            &both,
            "Route",
            "http://127.0.0.1:15721",
            ProxyAuth::AuthToken,
            None,
        );
        assert_eq!(
            projected.env["ANTHROPIC_AUTH_TOKEN"],
            PROXY_TOKEN_PLACEHOLDER
        );
        assert!(!projected.env.contains_key("ANTHROPIC_API_KEY"));
    }

    #[test]
    fn point_release_upstream_uses_catalog_ids() {
        let row = json!({ "env": {
            "ANTHROPIC_AUTH_TOKEN": "sk",
            "ANTHROPIC_DEFAULT_HAIKU_MODEL": "claude-sonnet-5.5[1M]",
            "ANTHROPIC_DEFAULT_SONNET_MODEL": "claude-sonnet-5.5[1M]",
            "ANTHROPIC_DEFAULT_OPUS_MODEL": "claude-opus-5.5[1M]",
            "ANTHROPIC_DEFAULT_FABLE_MODEL": "claude-opus-5.5[1M]",
            "CLAUDE_CODE_SUBAGENT_MODEL": "claude-opus-5.5[1M]"
        }});
        let routed = proxy_projection(
            &ClaudeProjection::of(&row),
            "Route",
            "http://127.0.0.1:15721",
            ProxyAuth::AuthToken,
            None,
        );
        let env = |key: &str| routed.env.get(key).and_then(Value::as_str);
        assert_eq!(
            env("ANTHROPIC_DEFAULT_HAIKU_MODEL"),
            Some("claude-haiku-5-5")
        );
        assert_eq!(
            env("ANTHROPIC_DEFAULT_SONNET_MODEL"),
            Some("claude-sonnet-5-5[1m]")
        );
        assert_eq!(
            env("ANTHROPIC_DEFAULT_OPUS_MODEL"),
            Some("claude-opus-5-5[1m]")
        );
        assert_eq!(
            env("ANTHROPIC_DEFAULT_FABLE_MODEL"),
            Some("claude-fable-5[1m]")
        );
        assert_eq!(
            env("CLAUDE_CODE_SUBAGENT_MODEL"),
            Some("claude-opus-5-5[1m]")
        );
    }

    #[test]
    fn fable_point_release_upstream_uses_catalog_id() {
        let row = json!({ "env": {
            "ANTHROPIC_AUTH_TOKEN": "sk",
            "ANTHROPIC_DEFAULT_SONNET_MODEL": "claude-sonnet-5.5[1M]",
            "ANTHROPIC_DEFAULT_OPUS_MODEL": "claude-opus-5.5[1M]",
            "ANTHROPIC_DEFAULT_FABLE_MODEL": "claude-fable-5.2[1M]"
        }});
        let routed = proxy_projection(
            &ClaudeProjection::of(&row),
            "Route",
            "http://127.0.0.1:15721",
            ProxyAuth::AuthToken,
            None,
        );
        assert_eq!(
            routed
                .env
                .get("ANTHROPIC_DEFAULT_FABLE_MODEL")
                .and_then(Value::as_str),
            Some("claude-fable-5-2[1m]")
        );
    }

    #[test]
    fn point_release_client_id_matches_version_not_spelling() {
        for upstream in [
            "claude-opus-5.5",
            "claude-opus-5-5",
            "CLAUDE-OPUS-5.5[1m]",
            "anthropic/claude-opus-5.5",
            "claude-opus-5-5-20261001",
        ] {
            assert_eq!(
                client_alias_for_upstream(PROXY_OPUS_ALIAS, upstream),
                "claude-opus-5-5",
                "{upstream}"
            );
        }
        for upstream in [
            "claude-opus-5",
            "claude-opus-5[1M]",
            "claude-opus-5.55",
            "claude-opus-4.5",
            "glm-5.2",
        ] {
            assert_eq!(
                client_alias_for_upstream(PROXY_OPUS_ALIAS, upstream),
                PROXY_OPUS_ALIAS,
                "{upstream}"
            );
        }
        // 档位不串：opus 上游不会把 sonnet 档改名。
        assert_eq!(
            client_alias_for_upstream(PROXY_SONNET_ALIAS, "claude-opus-5.5"),
            PROXY_SONNET_ALIAS
        );
        // Fable 的小版本是 5.1 / 5.2（#9608）；代际 Fable 5（含带日期的）照旧写别名。
        for (upstream, client) in [
            ("claude-fable-5.2[1M]", "claude-fable-5-2"),
            ("claude-fable-5-2", "claude-fable-5-2"),
            ("anthropic/claude-fable-5.2", "claude-fable-5-2"),
            ("claude-fable-5-2-20261101", "claude-fable-5-2"),
            ("claude-fable-5.1", "claude-fable-5-1"),
            ("claude-fable-5", PROXY_FABLE_ALIAS),
            ("claude-fable-5-20260609", PROXY_FABLE_ALIAS),
            ("claude-fable-5.25", PROXY_FABLE_ALIAS),
            ("claude-fable-5.5", PROXY_FABLE_ALIAS),
            ("claude-opus-5.5", PROXY_FABLE_ALIAS),
        ] {
            assert_eq!(
                client_alias_for_upstream(PROXY_FABLE_ALIAS, upstream),
                client,
                "{upstream}"
            );
        }
        // 只有 5.5 的家族不会把 5.1 / 5.2 换成目录 id。
        assert_eq!(
            client_alias_for_upstream(PROXY_OPUS_ALIAS, "claude-opus-5.2"),
            PROXY_OPUS_ALIAS
        );
        assert_eq!(client_model_for_subagent("glm-4.7-air"), "glm-4.7-air");
        assert_eq!(
            client_model_for_subagent("claude-sonnet-5.5"),
            "claude-sonnet-5-5"
        );
        assert_eq!(
            client_model_for_subagent("claude-fable-5.2[1M]"),
            "claude-fable-5-2[1m]"
        );
    }

    /// 接管写出的子代理 id 必须还能被代理映射回上游模型，包括 opus/sonnet 档没配行里
    /// 没有对应档位、只能靠 `CLAUDE_CODE_SUBAGENT_MODEL` 兜底的情况。
    #[test]
    fn projected_subagent_id_round_trips_through_model_mapping() {
        use crate::proxy::model_mapper::apply_model_mapping;

        for env in [
            json!({
                "ANTHROPIC_MODEL": "glm-5",
                "CLAUDE_CODE_SUBAGENT_MODEL": "claude-opus-5.5[1M]"
            }),
            json!({
                "ANTHROPIC_MODEL": "glm-5",
                "CLAUDE_CODE_SUBAGENT_MODEL": "anthropic/claude-opus-5.5"
            }),
            json!({
                "ANTHROPIC_MODEL": "glm-5",
                "ANTHROPIC_DEFAULT_OPUS_MODEL": "claude-opus-5.5[1M]",
                "ANTHROPIC_DEFAULT_SONNET_MODEL": "claude-sonnet-5.5[1M]",
                "CLAUDE_CODE_SUBAGENT_MODEL": "claude-opus-5.5[1M]"
            }),
        ] {
            let row = json!({ "env": env });
            let routed = proxy_projection(
                &ClaudeProjection::of(&row),
                "Route",
                "http://127.0.0.1:15721",
                ProxyAuth::AuthToken,
                None,
            );
            let client_id = routed.env["CLAUDE_CODE_SUBAGENT_MODEL"]
                .as_str()
                .expect("subagent id written");
            assert_eq!(
                crate::proxy::model_mapper::strip_one_m_suffix_for_upstream(client_id),
                "claude-opus-5-5",
                "{env}"
            );

            let provider: crate::provider::Provider = serde_json::from_value(
                json!({ "id": "p", "name": "P", "settingsConfig": { "env": env } }),
            )
            .expect("provider");
            let (mapped, _, _) = apply_model_mapping(json!({ "model": client_id }), &provider);
            let sent = mapped["model"].as_str().unwrap();
            let configured = env["CLAUDE_CODE_SUBAGENT_MODEL"].as_str().unwrap();
            assert_eq!(
                crate::proxy::model_mapper::strip_one_m_suffix_for_upstream(sent),
                crate::proxy::model_mapper::strip_one_m_suffix_for_upstream(configured),
                "{env}"
            );
        }
    }
    #[test]
    fn tombstone_keys_are_floor_keys() {
        // 墓碑挂在 `clear` 上：不是关键字段的键切换时根本不删，列进来也没用
        for key in CLAUDE_HOT_UNSET_ENV
            .iter()
            .chain(floor::CLAUDE_PROTOCOL_SELECTORS)
        {
            assert!(floor::claude_floor_env(key), "{key}");
        }
    }

    #[test]
    fn tombstones_only_on_live_writes_and_sweep_skips_target_keys() {
        let gateway = json!({ "env": {
            "ANTHROPIC_BASE_URL": "https://gateway.example",
            "ANTHROPIC_AUTH_TOKEN": "sk",
            "CLAUDE_CODE_USE_BEDROCK": "1"
        }});
        let live = gateway.clone();
        let official = ClaudeProjection::of(&json!({ "env": {} }));

        // 编辑器显示、打开终端用的投影：不带墓碑
        let view = project_onto(Path::new("settings.json"), &live, None, &official).unwrap();
        assert_eq!(view["env"], json!({}));
        assert!(tombstone_keys(&direct_patch(None, &official), &live).is_empty());

        let patch = with_tombstones(direct_patch(None, &official));
        // 只记这次真写成空串的键
        let keys = tombstone_keys(&patch, &live);
        assert_eq!(
            keys,
            [
                "ANTHROPIC_BASE_URL",
                "ANTHROPIC_AUTH_TOKEN",
                "CLAUDE_CODE_USE_BEDROCK"
            ]
        );
        let mut doc = live.clone();
        patch
            .apply_to(Path::new("settings.json"), &mut doc)
            .unwrap();
        assert_eq!(
            doc["env"],
            json!({
                "ANTHROPIC_BASE_URL": "",
                "ANTHROPIC_AUTH_TOKEN": "",
                "CLAUDE_CODE_USE_BEDROCK": ""
            })
        );
        tombstone_sweep(&keys)
            .apply_to(Path::new("settings.json"), &mut doc)
            .unwrap();
        assert_eq!(doc, view);

        // 已经是官方（没有要撤的值）：再写一次也不记墓碑
        assert!(tombstone_keys(&patch, &view).is_empty());

        // 目标卡自己把某个键设成空串：删墓碑时不碰它
        let blanked = ClaudeProjection::of(&json!({ "env": { "ANTHROPIC_BASE_URL": "" } }));
        let patch = with_tombstones(direct_patch(None, &blanked));
        let keys = tombstone_keys(&patch, &live);
        assert!(!keys.contains(&"ANTHROPIC_BASE_URL".to_string()));
        let mut doc = live;
        patch
            .apply_to(Path::new("settings.json"), &mut doc)
            .unwrap();
        tombstone_sweep(&keys)
            .apply_to(Path::new("settings.json"), &mut doc)
            .unwrap();
        assert_eq!(doc["env"], json!({ "ANTHROPIC_BASE_URL": "" }));
    }

    #[test]
    fn exclusive_tombstones_only_cover_what_the_previous_card_brought() {
        let prev = ClaudeProjection::of(&json!({ "env": {
            "ANTHROPIC_BASE_URL": "https://gateway.example",
            "CLAUDE_CODE_DISABLE_THINKING": "1",
            "CLAUDE_CODE_MAX_CONTEXT_TOKENS": "128000"
        }}));
        // 用户后来把窗口改成了自己的值：它归用户了，切走不删，也不写墓碑
        let live = json!({ "env": {
            "ANTHROPIC_BASE_URL": "https://gateway.example",
            "CLAUDE_CODE_DISABLE_THINKING": "1",
            "CLAUDE_CODE_MAX_CONTEXT_TOKENS": "64000"
        }});
        let official = ClaudeProjection::of(&json!({ "env": {} }));
        let patch = with_tombstones(direct_patch(Some(&prev), &official));
        let keys = tombstone_keys(&patch, &live);
        let mut doc = live;
        patch
            .apply_to(Path::new("settings.json"), &mut doc)
            .unwrap();
        assert_eq!(
            doc["env"],
            json!({
                "ANTHROPIC_BASE_URL": "",
                "CLAUDE_CODE_DISABLE_THINKING": "",
                "CLAUDE_CODE_MAX_CONTEXT_TOKENS": "64000"
            })
        );
        assert_eq!(keys, ["ANTHROPIC_BASE_URL", "CLAUDE_CODE_DISABLE_THINKING"]);
        tombstone_sweep(&keys)
            .apply_to(Path::new("settings.json"), &mut doc)
            .unwrap();
        assert_eq!(
            doc["env"],
            json!({ "CLAUDE_CODE_MAX_CONTEXT_TOKENS": "64000" })
        );
    }

    #[test]
    fn exclusive_tombstone_keys_are_exclusive_keys() {
        for key in CLAUDE_HOT_UNSET_EXCLUSIVE_ENV {
            assert!(floor::claude_exclusive_env(key), "{key}");
        }
    }

    #[test]
    fn provider_with_classifier_keeps_auto_mode_checks_enabled() {
        let settings = json!({ "env": {
            "ANTHROPIC_BASE_URL": "https://relay.example",
            "ANTHROPIC_AUTH_TOKEN": "sk",
            "CLAUDE_CODE_AUTO_MODE_SERVER": "0"
        }});
        let provider = |classifier: Option<&str>| {
            let mut provider =
                Provider::with_id("relay".into(), "Relay".into(), settings.clone(), None);
            provider.meta = classifier.map(|model| crate::provider::ProviderMeta {
                auto_mode_classifier_model: Some(model.into()),
                ..Default::default()
            });
            provider
        };

        assert_eq!(
            ClaudeProjection::of_provider(&provider(Some("claude-haiku-4-5")))
                .exclusive
                .get("CLAUDE_CODE_AUTO_MODE_SERVER"),
            None
        );
        assert_eq!(
            ClaudeProjection::of_provider(&provider(None))
                .exclusive
                .get("CLAUDE_CODE_AUTO_MODE_SERVER"),
            Some(&json!("0"))
        );
        assert_eq!(
            ClaudeProjection::of_provider(&provider(Some("  ")))
                .exclusive
                .get("CLAUDE_CODE_AUTO_MODE_SERVER"),
            Some(&json!("0"))
        );
        // 明确开启 auto mode 服务的值不受影响，仍然照常下发。
        let enabled = json!({ "env": { "CLAUDE_CODE_AUTO_MODE_SERVER": "1" } });
        assert_eq!(
            ClaudeProjection::of_with_classifier(&enabled, true)
                .exclusive
                .get("CLAUDE_CODE_AUTO_MODE_SERVER"),
            Some(&json!("1"))
        );
    }
}
