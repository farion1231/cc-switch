use http::header::{HeaderValue, InvalidHeaderValue};
use indexmap::IndexMap;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;

use crate::app_config::AppType;
use crate::error::AppError;
use crate::provider_kind::ProviderKind;

pub(crate) fn parse_billing_multiplier(raw: &str) -> Result<rust_decimal::Decimal, String> {
    let raw = raw.trim();
    let syntax_ok = !raw.is_empty() && raw.bytes().all(|c| c.is_ascii_digit() || c == b'.');
    raw.parse::<rust_decimal::Decimal>()
        .ok()
        .filter(|v| {
            syntax_ok
                && *v >= rust_decimal::Decimal::ZERO
                && *v <= rust_decimal::Decimal::from(1000)
        })
        .ok_or_else(|| "Billing multiplier must be a decimal from 0 to 1000.".to_string())
}

pub(crate) fn billing_multiplier(provider: &Provider) -> rust_decimal::Decimal {
    provider
        .meta
        .as_ref()
        .and_then(|meta| meta.billing_multiplier.as_deref())
        .and_then(|raw| parse_billing_multiplier(raw).ok())
        .unwrap_or(rust_decimal::Decimal::ONE)
}

// SSOT 模式：不再写供应商副本文件

/// 供应商结构体
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Provider {
    pub id: String,
    pub name: String,
    #[serde(rename = "settingsConfig")]
    pub settings_config: Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[serde(rename = "websiteUrl")]
    pub website_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub category: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[serde(rename = "createdAt")]
    pub created_at: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[serde(rename = "sortIndex")]
    pub sort_index: Option<usize>,
    /// 备注信息
    #[serde(skip_serializing_if = "Option::is_none")]
    pub notes: Option<String>,
    /// 供应商元数据（不写入 live 配置，仅存于 ~/.cc-switch/config.json）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub meta: Option<ProviderMeta>,
    /// 图标名称（如 "openai", "anthropic"）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    /// 图标颜色（Hex 格式，如 "#00A67E"）
    #[serde(skip_serializing_if = "Option::is_none")]
    #[serde(rename = "iconColor")]
    pub icon_color: Option<String>,
    /// 是否加入故障转移队列
    #[serde(default)]
    #[serde(rename = "inFailoverQueue")]
    pub in_failover_queue: bool,
}

/// `category` 是否标着官方卡。这是唯一比较 `"official"` 的地方；各应用的
/// `is_official*` 在此之外还各有自己的认法。
pub fn is_official_category(category: Option<&str>) -> bool {
    category == Some("official")
}

impl Provider {
    pub fn has_official_category(&self) -> bool {
        is_official_category(self.category.as_deref())
    }

    /// 从现有ID创建供应商
    pub fn with_id(
        id: String,
        name: String,
        settings_config: Value,
        website_url: Option<String>,
    ) -> Self {
        Self {
            id,
            name,
            settings_config,
            website_url,
            category: None,
            created_at: None,
            sort_index: None,
            notes: None,
            meta: None,
            icon: None,
            icon_color: None,
            in_failover_queue: false,
        }
    }

    pub fn is_codex_oauth(&self) -> bool {
        ProviderKind::declared(self) == Some(ProviderKind::CodexOAuth)
    }

    pub fn is_xai_oauth(&self) -> bool {
        ProviderKind::declared(self) == Some(ProviderKind::XaiOAuth)
    }

    pub fn is_github_copilot(&self) -> bool {
        ProviderKind::of(self) == Some(ProviderKind::GitHubCopilot)
    }

    pub fn uses_managed_account_auth(&self) -> bool {
        self.is_github_copilot()
            || self.is_codex_oauth()
            || self.is_xai_oauth()
            || self.claude_base_url_contains("chatgpt.com/backend-api/codex")
    }

    /// Third-party managed OAuth (xai_oauth, github_copilot, …): the real
    /// credential is injected per-request by the local proxy, so the card is
    /// keyless by design and its stored config is only an upstream snapshot.
    /// `codex_oauth` is deliberately excluded — the official ChatGPT login
    /// in auth.json IS its credential, so the `requires_openai_auth = true`
    /// fallback is its correct shape, never a legacy leftover.
    pub fn uses_proxy_injected_oauth(&self) -> bool {
        self.is_xai_oauth() || self.is_github_copilot()
    }

    /// Whether the provider form's "auth field" was explicitly set to
    /// ANTHROPIC_API_KEY. The form only persists `meta.apiKeyField` for the
    /// non-default choice, so `None` means the default ANTHROPIC_AUTH_TOKEN.
    pub fn claude_uses_api_key_field(&self) -> bool {
        self.meta
            .as_ref()
            .and_then(|m| m.api_key_field.as_deref())
            .map(|field| field.eq_ignore_ascii_case("ANTHROPIC_API_KEY"))
            .unwrap_or(false)
    }

    /// The stored OpenCode source format; only native declarations record one.
    pub fn opencode_config_format(&self) -> Option<OpenCodeConfigFormat> {
        self.meta.as_ref().and_then(|m| m.opencode_config_format)
    }

    fn claude_base_url_contains(&self, needle: &str) -> bool {
        self.settings_config
            .pointer("/env/ANTHROPIC_BASE_URL")
            .and_then(|value| value.as_str())
            .map(|base_url| base_url.contains(needle))
            .unwrap_or(false)
    }

    pub fn codex_fast_mode_enabled(&self) -> bool {
        self.meta
            .as_ref()
            .map(|m| m.codex_fast_mode_enabled())
            .unwrap_or(false)
    }

    pub fn has_usage_script_enabled(&self) -> bool {
        self.meta
            .as_ref()
            .and_then(|m| m.usage_script.as_ref())
            .map(|s| s.enabled)
            .unwrap_or(false)
    }

    /// Resolve `(base_url, api_key)` for usage queries (native balance /
    /// coding-plan and the JS-script `{{apiKey}}`/`{{baseUrl}}` fallback)
    /// from the stored provider config.
    ///
    /// Each app persists credentials in a different shape, so callers must pass
    /// the owning app type. This mirrors the frontend `getProviderCredentials`
    /// in `UsageScriptModal.tsx`.
    pub fn resolve_usage_credentials(
        &self,
        app_type: &crate::app_config::AppType,
    ) -> (String, String) {
        use crate::app_config::AppType;

        let settings = &self.settings_config;
        let str_at =
            |value: Option<&Value>| value.and_then(|v| v.as_str()).unwrap_or("").to_string();

        // First present, non-empty string among `keys`, mirroring the frontend's
        // `a || b || c` — JS `||` skips empty strings, and presets seed fields like
        // `ANTHROPIC_AUTH_TOKEN` as present-but-empty placeholders, so a plain
        // `.get().or_else()` chain (which only skips *absent* keys) would stop short.
        fn first_non_empty(env: Option<&Value>, keys: &[&str]) -> String {
            let Some(env) = env else {
                return String::new();
            };
            for key in keys {
                if let Some(s) = env.get(key).and_then(|v| v.as_str()) {
                    if !s.is_empty() {
                        return s.to_string();
                    }
                }
            }
            String::new()
        }

        let (base_url, api_key) = match app_type {
            AppType::Qoder => {
                let key = str_at(settings.get("apiKey"));
                let key = crate::qoder_config::resolve_credential(&key);
                (str_at(settings.get("baseUrl")), key)
            }
            // Codex keeps its key in `auth.OPENAI_API_KEY` and its base URL
            // inside a TOML `config` string, not in an `env` map.
            AppType::Codex => {
                let auth = settings.get("auth");
                let config_text = settings.get("config").and_then(|v| v.as_str());
                let api_key = crate::codex_config::extract_codex_api_key(auth, config_text)
                    .unwrap_or_default();
                let base_url = config_text
                    .and_then(crate::codex_config::extract_codex_base_url)
                    .unwrap_or_default();
                (base_url, api_key)
            }
            // Gemini uses Google-specific env keys (with a legacy GOOGLE_API_KEY fallback).
            AppType::Gemini | AppType::Agy => {
                let env = settings.get("env");
                let base_url = str_at(env.and_then(|e| e.get("GOOGLE_GEMINI_BASE_URL")));
                let api_key = first_non_empty(env, &["GEMINI_API_KEY", "GOOGLE_API_KEY"]);
                (base_url, api_key)
            }
            // GrokBuild 的 base_url 与 api_key 必须各自解析：extract_credentials 在
            // 凭据缺失时整个 Option 变 None，一并 unwrap_or_default 会把明明写在
            // 配置里的 base_url 也清成空串。凭据缺失是常态（env_key 指向的变量在
            // GUI 进程里读不到），端点不该被连坐——否则用量脚本的 {{baseUrl}} 变成
            // 相对路径、余额查询只报「API key is empty」掩盖真因。
            // 与上面 Codex 分支的写法保持一致。
            AppType::GrokBuild => {
                let config_text = settings.get("config").and_then(Value::as_str);
                let base_url = config_text
                    .and_then(crate::grok_config::extract_base_url)
                    .unwrap_or_default();
                let api_key = config_text
                    .and_then(crate::grok_config::extract_credentials)
                    .map(|(_, api_key)| api_key)
                    .unwrap_or_default();
                (base_url, api_key)
            }
            // Hermes (config.yaml) flattens credentials at the top level, snake_case.
            // Copilot CLI 自带模型卡：provider 节点（旧版环境变量形状兜底）。
            AppType::Copilot => {
                let converted = crate::copilot_config::convert_legacy_settings(settings);
                let provider = converted.as_ref().unwrap_or(settings).get("provider");
                (
                    str_at(provider.and_then(|p| p.get("baseUrl"))),
                    first_non_empty(provider, &["apiKey", "bearerToken"]),
                )
            }
            AppType::Dsh => (
                str_at(settings.pointer("/options/baseURL")),
                str_at(settings.pointer("/options/apiKey")),
            ),
            AppType::Kimi => (
                str_at(settings.pointer("/provider/base_url")),
                str_at(settings.pointer("/provider/api_key")),
            ),
            AppType::Hermes => (
                str_at(settings.get("base_url")),
                str_at(settings.get("api_key")),
            ),
            // OpenClaw (openclaw.json) flattens credentials at the top level, camelCase.
            AppType::OpenClaw => (
                str_at(settings.get("baseUrl")),
                str_at(settings.get("apiKey")),
            ),
            // CodeBuddy models.json entries keep the full chat/completions endpoint in
            // `url`; usage scripts expect the API base, same trim as WorkBuddy.
            AppType::Codebuddy => {
                let url = str_at(settings.get("url"));
                let base_url = url
                    .trim_end_matches('/')
                    .strip_suffix("/chat/completions")
                    .map(str::to_string)
                    .unwrap_or(url);
                (base_url, str_at(settings.get("apiKey")))
            }
            // Pi custom providers use the native models.json field names. Pi expands
            // `$NAME` references in `apiKey`, so resolve them before sending (#8822).
            AppType::Pi => (
                crate::pi_config::provider_base_url(settings).unwrap_or_default(),
                crate::pi_config::resolve_usage_api_key(&str_at(settings.get("apiKey"))),
            ),
            // WorkBuddy models.json: shared `url` / `apiKey`, or per-model overrides.
            AppType::WorkBuddy => {
                let first_model = settings
                    .get("models")
                    .and_then(Value::as_array)
                    .and_then(|models| models.first());
                let pick = |field: &str| {
                    let shared = str_at(settings.get(field));
                    if shared.is_empty() {
                        str_at(first_model.and_then(|model| model.get(field)))
                    } else {
                        shared
                    }
                };
                let url = pick("url");
                let base_url = url
                    .trim_end_matches('/')
                    .strip_suffix("/chat/completions")
                    .map(str::to_string)
                    .unwrap_or(url);
                (base_url, pick("apiKey"))
            }
            // OpenCode (OMO) nests credentials under `options` (the SDK options object).
            AppType::OpenCode | AppType::Mcode => {
                let options = settings.get("options");
                (
                    str_at(options.and_then(|o| o.get("baseURL"))),
                    str_at(options.and_then(|o| o.get("apiKey"))),
                )
            }
            // ZCode nests credentials under `options` (baseURL/apiKey), same as OpenCode.
            AppType::ZCode => {
                let options = settings.get("options");
                (
                    str_at(options.and_then(|o| o.get("baseURL"))),
                    str_at(options.and_then(|o| o.get("apiKey"))),
                )
            }
            // Claude and Claude Desktop both use the Anthropic-style env map, keeping
            // the OpenRouter/Google key fallbacks the JS-script path relies on.
            // Listed explicitly (not `_`) so a new AppType fails to compile here.
            AppType::Claude | AppType::ClaudeDesktop => {
                let env = settings.get("env");
                let base_url = str_at(env.and_then(|e| e.get("ANTHROPIC_BASE_URL")));
                let api_key = first_non_empty(
                    env,
                    &[
                        "ANTHROPIC_AUTH_TOKEN",
                        "ANTHROPIC_API_KEY",
                        "OPENROUTER_API_KEY",
                        "GOOGLE_API_KEY",
                    ],
                );
                (base_url, api_key)
            }
            // Oh My Pi custom providers use the models.yml field names. omp reads `apiKey` as
            // an environment variable name first, so resolve it before sending.
            AppType::Omp => (
                crate::omp_config::provider_base_url(settings).unwrap_or_default(),
                crate::omp_config::resolve_usage_api_key(&str_at(settings.get("apiKey"))),
            ),
        };

        // Normalize like the JS-script path (extract_base_url_from_provider) so a
        // future delegation from services/provider/usage.rs is behavior-preserving
        // and `{{baseUrl}}/path` concatenation never produces a double slash.
        (base_url.trim_end_matches('/').to_string(), api_key)
    }
}

/// 供应商管理器
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ProviderManager {
    pub providers: IndexMap<String, Provider>,
    pub current: String,
}

/// 用量查询脚本配置
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UsageScript {
    pub enabled: bool,
    pub language: String,
    pub code: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub timeout: Option<u64>,
    /// 用量查询专用的 API Key（通用模板使用）
    #[serde(skip_serializing_if = "Option::is_none")]
    #[serde(rename = "apiKey")]
    pub api_key: Option<String>,
    /// 用量查询专用的 Base URL（通用和 NewAPI 模板使用）
    #[serde(skip_serializing_if = "Option::is_none")]
    #[serde(rename = "baseUrl")]
    pub base_url: Option<String>,
    /// 访问令牌（用于需要登录的接口，NewAPI 模板使用）
    #[serde(skip_serializing_if = "Option::is_none")]
    #[serde(rename = "accessToken")]
    pub access_token: Option<String>,
    /// 用户ID（用于需要用户标识的接口，NewAPI 模板使用）
    #[serde(skip_serializing_if = "Option::is_none")]
    #[serde(rename = "userId")]
    pub user_id: Option<String>,
    /// 模板类型（用于后端判断验证规则）
    #[serde(skip_serializing_if = "Option::is_none")]
    #[serde(rename = "templateType")]
    pub template_type: Option<String>,
    /// 自动查询间隔（单位：分钟，0 表示禁用自动查询）
    #[serde(skip_serializing_if = "Option::is_none")]
    #[serde(rename = "autoQueryInterval")]
    pub auto_query_interval: Option<u64>,
    /// Coding Plan 供应商标识（如 "kimi", "zhipu", "minimax"）
    #[serde(skip_serializing_if = "Option::is_none")]
    #[serde(rename = "codingPlanProvider")]
    pub coding_plan_provider: Option<String>,
    /// 火山方舟控制面 OpenAPI 的 AccessKey ID（用量查询签名用，与推理 Key 是两套凭据）
    #[serde(skip_serializing_if = "Option::is_none")]
    #[serde(rename = "accessKeyId")]
    pub access_key_id: Option<String>,
    /// 火山方舟控制面 OpenAPI 的 SecretAccessKey（同上）
    #[serde(skip_serializing_if = "Option::is_none")]
    #[serde(rename = "secretAccessKey")]
    pub secret_access_key: Option<String>,
    /// 智谱团队套餐（Team Plan）的组织 ID（用量查询请求头 bigmodel-organization）
    #[serde(skip_serializing_if = "Option::is_none")]
    #[serde(rename = "teamOrganizationId")]
    pub team_organization_id: Option<String>,
    /// 智谱团队套餐（Team Plan）的项目 ID（用量查询请求头 bigmodel-project）
    #[serde(skip_serializing_if = "Option::is_none")]
    #[serde(rename = "teamProjectId")]
    pub team_project_id: Option<String>,
}

/// 档名能确定周期时沿用默认规则；来源可以提供真实周期，或标明档名是推断的。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PaceWindow {
    #[default]
    ByTier,
    Unknown,
    Seconds(u64),
}

impl PaceWindow {
    pub fn is_by_tier(&self) -> bool {
        *self == Self::ByTier
    }
}

/// 用量数据
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UsageData {
    #[serde(
        rename = "paceWindow",
        default,
        skip_serializing_if = "PaceWindow::is_by_tier"
    )]
    pub pace_window: PaceWindow,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[serde(rename = "planName")]
    pub plan_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub extra: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[serde(rename = "isValid")]
    pub is_valid: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[serde(rename = "invalidMessage")]
    pub invalid_message: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub total: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub used: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub remaining: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unit: Option<String>,
}

/// 用量查询结果（支持多套餐）
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UsageResult {
    pub success: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub data: Option<Vec<UsageData>>, // 支持返回多个套餐
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// 认证绑定来源
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum AuthBindingSource {
    /// 从 provider 自身配置读取认证信息（默认）
    #[default]
    ProviderConfig,
    /// 使用托管账号认证（如 GitHub Copilot OAuth）
    ManagedAccount,
}

/// 通用认证绑定
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct AuthBinding {
    /// 认证来源
    #[serde(default)]
    pub source: AuthBindingSource,
    /// 托管认证供应商标识（如 github_copilot）
    #[serde(rename = "authProvider", skip_serializing_if = "Option::is_none")]
    pub auth_provider: Option<String>,
    /// 托管账号 ID；为空表示跟随该认证供应商的默认账号
    #[serde(rename = "accountId", skip_serializing_if = "Option::is_none")]
    pub account_id: Option<String>,
}

/// Claude Desktop 3P 写入模式。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum ClaudeDesktopMode {
    Direct,
    Proxy,
}

/// Claude Desktop 本地路由模式下暴露给 Desktop 的安全模型路由。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ClaudeDesktopModelRoute {
    /// 真实上游模型名，只保存在 CC Switch 内部，不写入 Claude Desktop profile。
    pub model: String,
    /// Claude Desktop 模型菜单显示名；写入 profile 的 `labelOverride`。
    #[serde(rename = "labelOverride", skip_serializing_if = "Option::is_none")]
    pub label_override: Option<String>,
    /// Claude Desktop 3P 识别的 1M 上下文能力标记。
    #[serde(rename = "supports1m", skip_serializing_if = "Option::is_none")]
    pub supports_1m: Option<bool>,
}

/// Codex Copilot protocol selection; independent of legacy `apiFormat` metadata.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, Default, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum CodexCopilotApiFormat {
    #[default]
    Auto,
    OpenaiResponses,
    OpenaiChat,
}

impl CodexCopilotApiFormat {
    /// Read the stored selection. The meta field stays a plain string so a value
    /// written by a newer version survives sync round-trips here instead of
    /// failing the whole `ProviderMeta` parse; unknown values fall back to auto.
    pub fn from_meta(meta: Option<&ProviderMeta>) -> Self {
        match meta.and_then(|meta| meta.codex_copilot_api_format.as_deref()) {
            Some("openai_responses") => Self::OpenaiResponses,
            Some("openai_chat") => Self::OpenaiChat,
            _ => Self::Auto,
        }
    }
}

/// Codex Responses -> Chat Completions 的 reasoning 能力描述。
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
pub struct CodexChatReasoningConfig {
    #[serde(rename = "supportsThinking", skip_serializing_if = "Option::is_none")]
    pub supports_thinking: Option<bool>,
    #[serde(rename = "supportsEffort", skip_serializing_if = "Option::is_none")]
    pub supports_effort: Option<bool>,
    #[serde(rename = "thinkingParam", skip_serializing_if = "Option::is_none")]
    pub thinking_param: Option<String>,
    #[serde(rename = "effortParam", skip_serializing_if = "Option::is_none")]
    pub effort_param: Option<String>,
    #[serde(rename = "effortValueMode", skip_serializing_if = "Option::is_none")]
    pub effort_value_mode: Option<String>,
    /// 声明性字段：标注上游 reasoning 的回传位置（reasoning_content / reasoning /
    /// reasoning_details / think_tags）。当前响应侧 `extract_reasoning_field_text`
    /// 靠穷举字段提取、并不读取本字段；保留作文档说明与未来按格式分发（如 think_tags）的预留。
    #[serde(rename = "outputFormat", skip_serializing_if = "Option::is_none")]
    pub output_format: Option<String>,
    /// 运行时字段（不持久化、不进 meta）：当前请求模型在平台侧声明的合法 effort
    /// 档位，由 resolve 按请求模型从供应商 `settings_config.modelCatalog` 的
    /// `reasoningLevels`（逐模型声明，见 #6228）查表填充。仅 "zen" 值映射消费：
    /// Some → 钳到合法档；None → 不发 effort 字段（模型未收录或为 toggle 型）。
    #[serde(skip)]
    pub effort_levels: Option<Vec<String>>,
}

/// Local proxy request overrides applied after route/protocol transforms.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct LocalProxyRequestOverrides {
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub headers: HashMap<String, String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub body: Option<serde_json::Value>,
}

impl LocalProxyRequestOverrides {
    pub fn is_empty(&self) -> bool {
        self.headers.is_empty() && self.body.is_none()
    }
}

/// 供应商元数据
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ProviderMeta {
    /// 自定义端点列表（按 URL 去重存储）
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub custom_endpoints: HashMap<String, crate::settings::CustomEndpoint>,
    /// 是否在写入 live 时应用通用配置片段
    #[serde(
        rename = "commonConfigEnabled",
        skip_serializing_if = "Option::is_none"
    )]
    pub common_config_enabled: Option<bool>,
    /// Claude Desktop 3P 写入模式：direct（直连）或 proxy（预留）
    #[serde(rename = "claudeDesktopMode", skip_serializing_if = "Option::is_none")]
    pub claude_desktop_mode: Option<ClaudeDesktopMode>,
    /// Claude Desktop proxy 模式的模型路由映射：Claude-safe route -> upstream model。
    #[serde(
        default,
        rename = "claudeDesktopModelRoutes",
        skip_serializing_if = "HashMap::is_empty"
    )]
    pub claude_desktop_model_routes: HashMap<String, ClaudeDesktopModelRoute>,
    /// 用量查询脚本配置
    #[serde(skip_serializing_if = "Option::is_none")]
    pub usage_script: Option<UsageScript>,
    /// 请求地址管理：测速后自动选择最佳端点
    #[serde(rename = "endpointAutoSelect", skip_serializing_if = "Option::is_none")]
    pub endpoint_auto_select: Option<bool>,
    /// 合作伙伴标记（前端使用 isPartner，保持字段名一致）
    #[serde(rename = "isPartner", skip_serializing_if = "Option::is_none")]
    pub is_partner: Option<bool>,
    /// 合作伙伴促销 key，用于识别 PackyCode 等特殊供应商
    #[serde(
        rename = "partnerPromotionKey",
        skip_serializing_if = "Option::is_none"
    )]
    pub partner_promotion_key: Option<String>,
    /// Explicit opt-in multiplier for future proxy cost estimates. Legacy costMultiplier remains inert.
    #[serde(rename = "billingMultiplier", skip_serializing_if = "Option::is_none")]
    pub billing_multiplier: Option<String>,
    /// 已停用：供应商级成本倍率。新版不再读取，只为与旧版设备同步时原样往返保留
    #[serde(rename = "costMultiplier", skip_serializing_if = "Option::is_none")]
    pub cost_multiplier: Option<String>,
    /// 已停用：供应商级计费模式覆盖（response/request）。新版只读全局设置，
    /// 该字段只为与旧版设备同步时原样往返保留
    #[serde(rename = "pricingModelSource", skip_serializing_if = "Option::is_none")]
    pub pricing_model_source: Option<String>,
    /// 每日消费限额（USD）
    #[serde(rename = "limitDailyUsd", skip_serializing_if = "Option::is_none")]
    pub limit_daily_usd: Option<String>,
    /// 每月消费限额（USD）
    #[serde(rename = "limitMonthlyUsd", skip_serializing_if = "Option::is_none")]
    pub limit_monthly_usd: Option<String>,
    /// Claude API 格式（仅 Claude 供应商使用）
    /// - "anthropic": 原生 Anthropic Messages API，直接透传
    /// - "openai_chat": OpenAI Chat Completions 格式，需要转换
    /// - "openai_responses": OpenAI Responses API 格式，需要转换
    #[serde(rename = "apiFormat", skip_serializing_if = "Option::is_none")]
    pub api_format: Option<String>,
    /// Codex Copilot only: absent or auto prefers advertised Responses, then Chat.
    /// Legacy `apiFormat` does not imply an explicit Copilot protocol override.
    #[serde(
        rename = "codexCopilotApiFormat",
        skip_serializing_if = "Option::is_none"
    )]
    pub codex_copilot_api_format: Option<String>,
    /// 通用认证绑定（provider_config / managed_account）
    ///
    /// 新代码应只写入该字段；githubAccountId 仅保留兼容读取。
    #[serde(rename = "authBinding", skip_serializing_if = "Option::is_none")]
    pub auth_binding: Option<AuthBinding>,
    /// Claude 认证字段名（"ANTHROPIC_AUTH_TOKEN" 或 "ANTHROPIC_API_KEY"）
    #[serde(rename = "apiKeyField", skip_serializing_if = "Option::is_none")]
    pub api_key_field: Option<String>,
    /// 是否将 base_url 视为完整 API 端点（不拼接 endpoint 路径）
    #[serde(rename = "isFullUrl", skip_serializing_if = "Option::is_none")]
    pub is_full_url: Option<bool>,
    /// Prompt cache key for OpenAI Responses-compatible endpoints.
    /// When set, injected into converted Responses requests to improve cache hit rate.
    /// If not set, Claude -> Responses conversions use a client-provided session/thread
    /// identity when available; generated session IDs are not sent upstream.
    #[serde(rename = "promptCacheKey", skip_serializing_if = "Option::is_none")]
    pub prompt_cache_key: Option<String>,
    /// Session-based prompt-cache routing for Codex Responses -> Chat conversions.
    /// "auto" enables known-compatible upstreams; "enabled" / "disabled" are overrides.
    #[serde(rename = "promptCacheRouting", skip_serializing_if = "Option::is_none")]
    pub prompt_cache_routing: Option<String>,
    /// Codex OAuth FAST mode: inject `service_tier = "priority"` for ChatGPT Codex requests.
    #[serde(rename = "codexFastMode", skip_serializing_if = "Option::is_none")]
    pub codex_fast_mode: Option<bool>,
    /// Codex Responses -> Chat Completions reasoning capability metadata.
    #[serde(rename = "codexChatReasoning", skip_serializing_if = "Option::is_none")]
    pub codex_chat_reasoning: Option<CodexChatReasoningConfig>,
    /// Claude 路由经 OpenAI Chat / Responses 转发时怎么发思考档位。
    /// 缺省 = 自动（见 `proxy::providers::claude_reasoning`）；"off"（不发）/
    /// "passthrough"（原样发）为用户覆盖，其余值按缺省处理。
    #[serde(
        rename = "claudeReasoningEffort",
        skip_serializing_if = "Option::is_none"
    )]
    pub claude_reasoning_effort: Option<String>,
    /// Codex → Anthropic path: whether to emulate the Claude Code client
    /// (User-Agent / anthropic-beta / x-app + injecting the Claude Code system
    /// prompt first line). Disabled by default; only an explicit `true` enables it.
    #[serde(
        rename = "impersonateClaudeCode",
        skip_serializing_if = "Option::is_none"
    )]
    pub impersonate_claude_code: Option<bool>,
    /// Codex → Anthropic path: override the Anthropic `max_tokens` (output ceiling).
    ///
    /// Codex does not forward its `model_max_output_tokens` in the Responses
    /// request body, so without this the path falls back to a conservative
    /// default (8192), which truncates long or thinking-heavy responses
    /// (`stop_reason=max_tokens`). When set (>0), this value is injected as the
    /// request's `max_output_tokens` before conversion, taking precedence over
    /// both any request-supplied value and the default. Kept per-provider on
    /// purpose: a global large default would hard-400 on low-output-ceiling
    /// models/gateways (and that error is non-retryable).
    #[serde(rename = "maxOutputTokens", skip_serializing_if = "Option::is_none")]
    pub max_output_tokens: Option<u64>,
    /// Custom User-Agent for local proxy routing.
    #[serde(rename = "customUserAgent", skip_serializing_if = "Option::is_none")]
    pub custom_user_agent: Option<String>,
    /// Local proxy request overrides applied to the transformed upstream request.
    #[serde(
        rename = "localProxyRequestOverrides",
        skip_serializing_if = "Option::is_none"
    )]
    pub local_proxy_request_overrides: Option<LocalProxyRequestOverrides>,
    /// 本地路由发给上游时用不用流式（#10139、#8884）。缺省 = 跟随客户端；
    /// "stream" 一律流式、"nonStream" 一律非流式，返回时由代理还原成客户端要的形态
    /// （见 `proxy::upstream_stream_mode`）。其余值按缺省处理，留给同步往返。
    #[serde(rename = "upstreamStreamMode", skip_serializing_if = "Option::is_none")]
    pub upstream_stream_mode: Option<String>,
    /// 累加模式应用中，该 provider 是否已写入 live config。
    /// `None` 表示旧数据/未知状态，`Some(false)` 表示明确仅存在于数据库中。
    #[serde(rename = "liveConfigManaged", skip_serializing_if = "Option::is_none")]
    pub live_config_managed: Option<bool>,
    /// Source format for OpenCode entries whose fields alone are ambiguous
    /// (for example, a native V2 built-in provider containing only models).
    #[serde(
        rename = "opencodeConfigFormat",
        skip_serializing_if = "Option::is_none"
    )]
    pub opencode_config_format: Option<OpenCodeConfigFormat>,
    /// 供应商类型标识（用于特殊供应商检测）
    /// - "github_copilot": GitHub Copilot 供应商
    #[serde(rename = "providerType", skip_serializing_if = "Option::is_none")]
    pub provider_type: Option<String>,
    /// GitHub Copilot 关联账号 ID（仅 github_copilot 供应商使用）
    /// 用于多账号支持，关联到特定的 GitHub 账号
    #[serde(rename = "githubAccountId", skip_serializing_if = "Option::is_none")]
    pub github_account_id: Option<String>,
    /// Stack 模式下这家 Claude Code 供应商发布的模型（`mode::stack`）。`None` 是没配列表，
    /// 按模型映射（`ANTHROPIC_MODEL` 和各档）发布；空列表是用户清空了，什么都不发布。
    #[serde(
        rename = "stackModels",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub stack_models: Option<Vec<ClaudeStackModel>>,
}

/// Stack 模式下 Claude Code 供应商发布的一个模型。
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ClaudeStackModel {
    /// 发往上游的模型名。
    pub model: String,
    /// 选择器里的显示名，没有时用模型名。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
    /// 上游是 1M 窗口。
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub one_m: bool,
}

/// 解析 Provider 级自定义 User-Agent 字符串（单一真理来源）。
///
/// 转发（forwarder）、流式检测（stream_check）、获取模型列表（model_fetch）三条路径
/// 共用同一口径，避免出现"某条路径用了 UA、另一条没用 / 报错"的不一致。
///
/// 合法性由 `http::HeaderValue::from_str` 按**字节**判定（`b >= 32 && b != 127 || b == '\t'`），
/// 与前端 `src/lib/userAgent.ts::isValidUserAgentHeader` 严格一致：
/// - `Ok(None)`：未设置或纯空白（trim 后为空）。
/// - `Ok(Some(hv))`：合法。制表符、可见 ASCII（0x20–0x7E）、以及任意非 ASCII 字符
///   （UTF-8 字节均 ≥ 0x80）都合法。
/// - `Err(_)`：仅含控制字符时——除 `\t` 外的 0x00–0x1F（含换行）与 0x7F（DEL）。
///
/// 非法值的处理：三条运行时路径**均静默忽略**（`.ok().flatten()`，绝不让某条路径报错而
/// 另一条放行）；前端在输入框处给出非阻断提示。当前**不在保存时阻断**——deeplink 导入等
/// 非表单路径应宽容，运行时静默忽略即为安全网。
pub fn parse_custom_user_agent(
    raw: Option<&str>,
) -> Result<Option<HeaderValue>, InvalidHeaderValue> {
    match raw.map(str::trim).filter(|s| !s.is_empty()) {
        Some(ua) => HeaderValue::from_str(ua).map(Some),
        None => Ok(None),
    }
}

impl ProviderMeta {
    /// Codex OAuth FAST mode 是否启用。默认关闭，因为 `service_tier="priority"`
    /// 会按更高速率消耗 ChatGPT 订阅配额，用户需显式开启以换取更低延迟。
    pub fn codex_fast_mode_enabled(&self) -> bool {
        self.codex_fast_mode.unwrap_or(false)
    }

    /// 经校验的 Provider 级自定义 User-Agent。见 [`parse_custom_user_agent`]。
    pub fn custom_user_agent_header(&self) -> Result<Option<HeaderValue>, InvalidHeaderValue> {
        parse_custom_user_agent(self.custom_user_agent.as_deref())
    }

    /// 解析指定托管认证供应商绑定的账号 ID。
    ///
    /// 新版优先读取 authBinding，旧版继续兼容 githubAccountId。
    pub fn managed_account_id_for(&self, auth_provider: &str) -> Option<String> {
        if let Some(binding) = self.auth_binding.as_ref() {
            if binding.source == AuthBindingSource::ManagedAccount
                && binding.auth_provider.as_deref() == Some(auth_provider)
            {
                return binding.account_id.clone();
            }
        }

        if auth_provider == "github_copilot" {
            return self.github_account_id.clone();
        }

        None
    }
}

impl ProviderManager {
    /// 获取所有供应商
    pub fn get_all_providers(&self) -> &IndexMap<String, Provider> {
        &self.providers
    }
}

// ============================================================================
// 统一供应商（Universal Provider）- 跨应用共享配置
// ============================================================================

/// 早期版本固定存在的三个应用。反序列化时缺失的会补成 `false`，保证前端拿到的
/// JSON 始终包含这三个键（与旧格式一致）。
const LEGACY_UNIVERSAL_APPS: [&str; 3] = ["claude", "codex", "gemini"];

/// 统一供应商的应用启用状态：应用 id（如 `"claude"`）-> 是否启用。
///
/// 序列化为 `{"claude": true, ...}`，与旧的固定三字段结构格式相同，
/// 所以已有数据和前端类型不需要改动。
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(transparent)]
pub struct UniversalProviderApps(pub std::collections::BTreeMap<String, bool>);

impl Default for UniversalProviderApps {
    fn default() -> Self {
        let mut map = std::collections::BTreeMap::new();
        for app in LEGACY_UNIVERSAL_APPS {
            map.insert(app.to_string(), false);
        }
        Self(map)
    }
}

impl<'de> Deserialize<'de> for UniversalProviderApps {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let mut map = std::collections::BTreeMap::<String, bool>::deserialize(deserializer)?;
        for app in LEGACY_UNIVERSAL_APPS {
            map.entry(app.to_string()).or_insert(false);
        }
        Ok(Self(map))
    }
}

impl UniversalProviderApps {
    /// 该应用是否启用统一供应商。
    pub fn is_enabled(&self, app: &crate::app_config::AppType) -> bool {
        self.0.get(app.as_str()).copied().unwrap_or(false)
    }

    /// 设置该应用的启用状态。
    pub fn set_enabled(&mut self, app: &crate::app_config::AppType, enabled: bool) {
        self.0.insert(app.as_str().to_string(), enabled);
    }
}

/// Claude 模型配置
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ClaudeModelConfig {
    /// 主模型
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// Haiku 默认模型
    #[serde(skip_serializing_if = "Option::is_none")]
    #[serde(rename = "haikuModel")]
    pub haiku_model: Option<String>,
    /// Sonnet 默认模型
    #[serde(skip_serializing_if = "Option::is_none")]
    #[serde(rename = "sonnetModel")]
    pub sonnet_model: Option<String>,
    /// Opus 默认模型
    #[serde(skip_serializing_if = "Option::is_none")]
    #[serde(rename = "opusModel")]
    pub opus_model: Option<String>,
}

/// Codex 模型配置
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct CodexModelConfig {
    /// 模型名称
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// 推理强度
    #[serde(skip_serializing_if = "Option::is_none")]
    #[serde(rename = "reasoningEffort")]
    pub reasoning_effort: Option<String>,
}

/// Gemini 模型配置
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct GeminiModelConfig {
    /// 模型名称
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
}

/// 累加式应用（OpenClaw、Pi）的模型配置。
///
/// `api` 为协议：`openai-completions`、`anthropic-messages`、`openai-responses`。
/// 未填的字段使用默认值，见 `to_additive_provider`。
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct AdditiveModelConfig {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub api: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub context_window: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_tokens: Option<u64>,
}

/// 各应用的模型配置：应用 id -> 该应用自己的配置对象。
///
/// 用原始 JSON 保存，让新应用不需要改这个结构；读取时再按应用解析成对应的类型。
/// 序列化结果与旧的 `{claude?, codex?, gemini?}` 结构相同。
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(transparent)]
pub struct UniversalProviderModels(pub std::collections::BTreeMap<String, Value>);

impl UniversalProviderModels {
    /// 读取某个应用的模型配置。缺失或格式不对时返回 `None`。
    pub fn get_typed<T: serde::de::DeserializeOwned>(
        &self,
        app: &crate::app_config::AppType,
    ) -> Option<T> {
        let raw = self.0.get(app.as_str())?;
        if raw.is_null() {
            return None;
        }
        match serde_json::from_value::<T>(raw.clone()) {
            Ok(config) => Some(config),
            Err(err) => {
                log::warn!(
                    "统一供应商的 {} 模型配置格式不正确，已忽略: {err}",
                    app.as_str()
                );
                None
            }
        }
    }

    /// 写入某个应用的模型配置。
    pub fn set_typed<T: Serialize>(
        &mut self,
        app: &crate::app_config::AppType,
        config: &T,
    ) -> Result<(), serde_json::Error> {
        self.0
            .insert(app.as_str().to_string(), serde_json::to_value(config)?);
        Ok(())
    }
}

/// 统一供应商（跨应用共享配置）
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UniversalProvider {
    /// 唯一标识
    pub id: String,
    /// 供应商名称
    pub name: String,
    /// 供应商类型（如 "newapi", "custom"）
    #[serde(rename = "providerType")]
    pub provider_type: String,
    /// 应用启用状态
    pub apps: UniversalProviderApps,
    /// API 基础地址
    #[serde(rename = "baseUrl")]
    pub base_url: String,
    /// API 密钥
    #[serde(rename = "apiKey")]
    pub api_key: String,
    /// 各应用的模型配置
    #[serde(default)]
    pub models: UniversalProviderModels,
    /// 网站链接
    #[serde(skip_serializing_if = "Option::is_none")]
    #[serde(rename = "websiteUrl")]
    pub website_url: Option<String>,
    /// 备注信息
    #[serde(skip_serializing_if = "Option::is_none")]
    pub notes: Option<String>,
    /// 图标名称
    #[serde(skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    /// 图标颜色
    #[serde(skip_serializing_if = "Option::is_none")]
    #[serde(rename = "iconColor")]
    pub icon_color: Option<String>,
    /// 元数据
    #[serde(skip_serializing_if = "Option::is_none")]
    pub meta: Option<ProviderMeta>,
    /// 创建时间戳
    #[serde(skip_serializing_if = "Option::is_none")]
    #[serde(rename = "createdAt")]
    pub created_at: Option<i64>,
    /// 排序索引
    #[serde(skip_serializing_if = "Option::is_none")]
    #[serde(rename = "sortIndex")]
    pub sort_index: Option<usize>,
}

impl UniversalProvider {
    /// 创建新的统一供应商
    pub fn new(
        id: String,
        name: String,
        provider_type: String,
        base_url: String,
        api_key: String,
    ) -> Self {
        Self {
            id,
            name,
            provider_type,
            apps: UniversalProviderApps::default(),
            base_url,
            api_key,
            models: UniversalProviderModels::default(),
            website_url: None,
            notes: None,
            icon: None,
            icon_color: None,
            meta: None,
            created_at: Some(chrono::Utc::now().timestamp_millis()),
            sort_index: None,
        }
    }

    /// 生成 Claude 供应商配置
    pub fn to_claude_provider(&self) -> Option<Provider> {
        if !self.apps.is_enabled(&AppType::Claude) {
            return None;
        }

        let models = self.models.get_typed::<ClaudeModelConfig>(&AppType::Claude);
        let models = models.as_ref();
        let model = models
            .and_then(|m| m.model.clone())
            .unwrap_or_else(|| "claude-sonnet-4-20250514".to_string());
        let haiku = models
            .and_then(|m| m.haiku_model.clone())
            .unwrap_or_else(|| model.clone());
        let sonnet = models
            .and_then(|m| m.sonnet_model.clone())
            .unwrap_or_else(|| model.clone());
        let opus = models
            .and_then(|m| m.opus_model.clone())
            .unwrap_or_else(|| model.clone());

        let settings_config = serde_json::json!({
            "env": {
                "ANTHROPIC_BASE_URL": self.base_url,
                "ANTHROPIC_AUTH_TOKEN": self.api_key,
                "ANTHROPIC_MODEL": model,
                "ANTHROPIC_DEFAULT_HAIKU_MODEL": haiku,
                "ANTHROPIC_DEFAULT_SONNET_MODEL": sonnet,
                "ANTHROPIC_DEFAULT_OPUS_MODEL": opus,
            }
        });

        Some(Provider {
            id: format!("universal-claude-{}", self.id),
            name: self.name.clone(),
            settings_config,
            website_url: self.website_url.clone(),
            category: Some("aggregator".to_string()),
            created_at: self.created_at,
            sort_index: self.sort_index,
            notes: self.notes.clone(),
            meta: self.meta.clone(),
            icon: self.icon.clone(),
            icon_color: self.icon_color.clone(),
            in_failover_queue: false,
        })
    }

    /// 生成 Codex 供应商配置
    pub fn to_codex_provider(&self) -> Option<Provider> {
        if !self.apps.is_enabled(&AppType::Codex) {
            return None;
        }

        let models = self.models.get_typed::<CodexModelConfig>(&AppType::Codex);
        let models = models.as_ref();
        let model = models
            .and_then(|m| m.model.clone())
            .unwrap_or_else(|| "gpt-4o".to_string());
        let reasoning_effort = models
            .and_then(|m| m.reasoning_effort.clone())
            .unwrap_or_else(|| "high".to_string());

        // Codex/OpenAI 的 base_url 既可能是纯 origin（需要补 /v1），也可能包含自定义前缀（不应强行补版本）
        let base_trimmed = self.base_url.trim_end_matches('/');
        let origin_only = match base_trimmed.split_once("://") {
            Some((_scheme, rest)) => !rest.contains('/'),
            None => !base_trimmed.contains('/'),
        };
        let codex_base_url = if base_trimmed.ends_with("/v1") {
            base_trimmed.to_string()
        } else if origin_only {
            format!("{base_trimmed}/v1")
        } else {
            base_trimmed.to_string()
        };

        // 生成 Codex 的 config.toml 内容
        let config_toml = format!(
            r#"model_provider = "custom"
model = "{model}"
model_reasoning_effort = "{reasoning_effort}"

[model_providers.custom]
name = "NewAPI"
base_url = "{codex_base_url}"
wire_api = "responses"
requires_openai_auth = true"#
        );

        let settings_config = serde_json::json!({
            "auth": {
                "OPENAI_API_KEY": self.api_key
            },
            "config": config_toml
        });

        Some(Provider {
            id: format!("universal-codex-{}", self.id),
            name: self.name.clone(),
            settings_config,
            website_url: self.website_url.clone(),
            category: Some("aggregator".to_string()),
            created_at: self.created_at,
            sort_index: self.sort_index,
            notes: self.notes.clone(),
            meta: self.meta.clone(),
            icon: self.icon.clone(),
            icon_color: self.icon_color.clone(),
            in_failover_queue: false,
        })
    }

    /// 生成 Gemini 供应商配置
    /// 生成 Grok Build 的子供应商（switch 式：只有当前启用时才写入 config.toml）。Grok 的 `api_backend`
    /// 只确认支持 `responses`，所以只有 `openai-responses` 协议会生成子供应商；其他协议返回 None。
    pub fn to_grok_provider(&self) -> Option<Provider> {
        if !self.apps.is_enabled(&AppType::GrokBuild) {
            return None;
        }

        let cfg = self
            .models
            .get_typed::<AdditiveModelConfig>(&AppType::GrokBuild)
            .unwrap_or_default();
        let api = cfg
            .api
            .clone()
            .unwrap_or_else(|| "openai-responses".to_string());
        if api != "openai-responses" {
            return None;
        }
        let model = cfg.model.clone().unwrap_or_else(|| "grok-4.7".to_string());
        let context_window = cfg
            .context_window
            .filter(|value| *value > 0)
            .unwrap_or(crate::grok_config::DEFAULT_CONTEXT_WINDOW as u64);
        let profile = format!("universal-grokbuild-{}", self.id);
        let base = self.base_url.trim().trim_end_matches('/');
        // JSON string escaping is valid TOML basic-string escaping (\uXXXX for control characters);
        // Rust's Debug format is not, because it emits \u{..}.
        let q = |value: &str| serde_json::to_string(value).unwrap_or_else(|_| "\"\"".to_string());

        // Same layout grok_config::validate_config_toml requires: [models].default plus
        // [model."<profile>"] with the connection fields.
        let config = format!(
            "[models]\ndefault = {}\n\n[model.{}]\nmodel = {}\nbase_url = {}\nname = {}\napi_key = {}\napi_backend = \"responses\"\ncontext_window = {context_window}\n",
            q(&profile),
            q(&profile),
            q(&model),
            q(base),
            q(&self.name),
            q(&self.api_key),
        );

        Some(Provider {
            id: profile,
            name: self.name.clone(),
            settings_config: serde_json::json!({ "config": config }),
            website_url: self.website_url.clone(),
            category: Some("aggregator".to_string()),
            created_at: self.created_at,
            sort_index: self.sort_index,
            notes: self.notes.clone(),
            meta: self.meta.clone(),
            icon: self.icon.clone(),
            icon_color: self.icon_color.clone(),
            in_failover_queue: false,
        })
    }

    /// 生成 CodeBuddy 的子供应商（models.json 的一个模型条目）。CodeBuddy 的模型 id 就是模型名，
    /// 所以这里把模型名放在 `id` 里；只接 OpenAI chat-completions，地址写到 `/chat/completions`。
    pub fn to_codebuddy_provider(&self) -> Option<Provider> {
        if !self.apps.is_enabled(&AppType::Codebuddy) {
            return None;
        }

        let cfg = self
            .models
            .get_typed::<AdditiveModelConfig>(&AppType::Codebuddy)
            .unwrap_or_default();
        let api = cfg
            .api
            .clone()
            .unwrap_or_else(|| "openai-completions".to_string());
        let model = cfg.model.clone().unwrap_or_else(|| "gpt-4o".to_string());
        let base = self.base_url.trim().trim_end_matches('/');
        let url = if base.ends_with("/chat/completions") {
            base.to_string()
        } else {
            format!("{base}/chat/completions")
        };

        let settings_config = serde_json::json!({
            "id": model,
            "name": model,
            "url": url,
            "apiKey": self.api_key,
            "api": api,
        });

        Some(Provider {
            id: format!("universal-codebuddy-{}", self.id),
            name: self.name.clone(),
            settings_config,
            website_url: self.website_url.clone(),
            category: Some("aggregator".to_string()),
            created_at: self.created_at,
            sort_index: self.sort_index,
            notes: self.notes.clone(),
            meta: self.meta.clone(),
            icon: self.icon.clone(),
            icon_color: self.icon_color.clone(),
            in_failover_queue: false,
        })
    }

    /// 生成 WorkBuddy 的子供应商（models.json 的模型条目，同一供应商的条目共用 url / apiKey）。
    /// WorkBuddy 只接 OpenAI chat-completions，地址要写到 `/chat/completions`。
    pub fn to_workbuddy_provider(&self) -> Option<Provider> {
        if !self.apps.is_enabled(&AppType::WorkBuddy) {
            return None;
        }

        let cfg = self
            .models
            .get_typed::<AdditiveModelConfig>(&AppType::WorkBuddy)
            .unwrap_or_default();
        let api = cfg
            .api
            .clone()
            .unwrap_or_else(|| "openai-completions".to_string());
        let model = cfg.model.clone().unwrap_or_else(|| "gpt-4o".to_string());
        let base = self.base_url.trim().trim_end_matches('/');
        let url = if base.ends_with("/chat/completions") {
            base.to_string()
        } else {
            format!("{base}/chat/completions")
        };

        let settings_config = serde_json::json!({
            "url": url,
            "apiKey": self.api_key,
            "api": api,
            "models": [{ "id": model, "name": model }],
        });

        Some(Provider {
            id: format!("universal-workbuddy-{}", self.id),
            name: self.name.clone(),
            settings_config,
            website_url: self.website_url.clone(),
            category: Some("aggregator".to_string()),
            created_at: self.created_at,
            sort_index: self.sort_index,
            notes: self.notes.clone(),
            meta: self.meta.clone(),
            icon: self.icon.clone(),
            icon_color: self.icon_color.clone(),
            in_failover_queue: false,
        })
    }

    /// 生成 ZCode 的子供应商（provider_config.json 的一条个人供应商规则）。协议映射到 ZCode 的
    /// `kind`：`openai-compatible` / `openai` / `anthropic`，与 `openai-completions` /
    /// `openai-responses` / `anthropic-messages` 一一对应。
    pub fn to_zcode_provider(&self) -> Option<Provider> {
        if !self.apps.is_enabled(&AppType::ZCode) {
            return None;
        }

        let cfg = self
            .models
            .get_typed::<AdditiveModelConfig>(&AppType::ZCode)
            .unwrap_or_default();
        let api = cfg
            .api
            .clone()
            .unwrap_or_else(|| "openai-completions".to_string());
        let kind = match api.as_str() {
            "anthropic-messages" => "anthropic",
            "openai-responses" => "openai",
            _ => "openai-compatible",
        };
        let model = cfg.model.clone().unwrap_or_else(|| {
            if api == "anthropic-messages" {
                "claude-sonnet-4-20250514".to_string()
            } else {
                "gpt-4o".to_string()
            }
        });

        let settings_config = serde_json::json!({
            "name": self.name,
            "kind": kind,
            "enabled": true,
            "source": "custom",
            "options": { "baseURL": self.base_url, "apiKey": self.api_key },
            "models": { model: {} },
        });

        Some(Provider {
            id: format!("universal-zcode-{}", self.id),
            name: self.name.clone(),
            settings_config,
            website_url: self.website_url.clone(),
            category: Some("aggregator".to_string()),
            created_at: self.created_at,
            sort_index: self.sort_index,
            notes: self.notes.clone(),
            meta: self.meta.clone(),
            icon: self.icon.clone(),
            icon_color: self.icon_color.clone(),
            in_failover_queue: false,
        })
    }

    /// 生成 Qoder 的子供应商（settings.json 的 `providers` 下的一项）。协议映射到 Qoder 的
    /// `protocol`：`openai-completions` -> `openai`，`openai-responses` -> `openai-responses`，
    /// `anthropic-messages` -> `anthropic`。
    pub fn to_qoder_provider(&self) -> Option<Provider> {
        if !self.apps.is_enabled(&AppType::Qoder) {
            return None;
        }

        let cfg = self
            .models
            .get_typed::<AdditiveModelConfig>(&AppType::Qoder)
            .unwrap_or_default();
        let api = cfg
            .api
            .clone()
            .unwrap_or_else(|| "openai-completions".to_string());
        let protocol = match api.as_str() {
            "anthropic-messages" => "anthropic",
            "openai-responses" => "openai-responses",
            _ => "openai",
        };
        let model = cfg.model.clone().unwrap_or_else(|| {
            if api == "anthropic-messages" {
                "claude-sonnet-4-20250514".to_string()
            } else {
                "gpt-4o".to_string()
            }
        });

        let settings_config = serde_json::json!({
            "type": "openai-compatible",
            "protocol": protocol,
            "authType": "bearer",
            "baseUrl": self.base_url,
            "apiKey": self.api_key,
            "models": [{ "model": model, "name": model }],
        });

        Some(Provider {
            id: format!("universal-qoder-{}", self.id),
            name: self.name.clone(),
            settings_config,
            website_url: self.website_url.clone(),
            category: Some("aggregator".to_string()),
            created_at: self.created_at,
            sort_index: self.sort_index,
            notes: self.notes.clone(),
            meta: self.meta.clone(),
            icon: self.icon.clone(),
            icon_color: self.icon_color.clone(),
            in_failover_queue: false,
        })
    }

    /// 生成 Kimi Code 的子供应商（config.toml 的一个 provider 与一个指向它的 model）。
    /// 协议映射到 Kimi 的 provider type：`openai-completions` -> `openai`，
    /// `openai-responses` -> `openai_responses`，`anthropic-messages` -> `anthropic`。
    pub fn to_kimi_provider(&self) -> Option<Provider> {
        if !self.apps.is_enabled(&AppType::Kimi) {
            return None;
        }

        let cfg = self
            .models
            .get_typed::<AdditiveModelConfig>(&AppType::Kimi)
            .unwrap_or_default();
        let api = cfg
            .api
            .clone()
            .unwrap_or_else(|| "openai-completions".to_string());
        let kimi_type = match api.as_str() {
            "anthropic-messages" => "anthropic",
            "openai-responses" => "openai_responses",
            _ => "openai",
        };
        let model = cfg.model.clone().unwrap_or_else(|| {
            if api == "anthropic-messages" {
                "claude-sonnet-4-20250514".to_string()
            } else {
                "gpt-4o".to_string()
            }
        });
        let id = format!("universal-kimi-{}", self.id);

        // Kimi keys each model by its own name and requires the provider to match.
        let settings_config = serde_json::json!({
            "provider": {
                "type": kimi_type,
                "base_url": self.base_url,
                "api_key": self.api_key,
            },
            "models": {
                id.clone(): {
                    "provider": id,
                    "model": model,
                    "max_context_size": cfg.context_window.unwrap_or(128_000),
                },
            },
        });

        Some(Provider {
            id,
            name: self.name.clone(),
            settings_config,
            website_url: self.website_url.clone(),
            category: Some("aggregator".to_string()),
            created_at: self.created_at,
            sort_index: self.sort_index,
            notes: self.notes.clone(),
            meta: self.meta.clone(),
            icon: self.icon.clone(),
            icon_color: self.icon_color.clone(),
            in_failover_queue: false,
        })
    }

    /// 生成 DeepSeek Harness（Dsh）的子供应商。协议直接用 `api` 值，默认 `openai-completions`。
    pub fn to_dsh_provider(&self) -> Option<Provider> {
        if !self.apps.is_enabled(&AppType::Dsh) {
            return None;
        }

        let cfg = self
            .models
            .get_typed::<AdditiveModelConfig>(&AppType::Dsh)
            .unwrap_or_default();
        let api = cfg
            .api
            .clone()
            .unwrap_or_else(|| "openai-completions".to_string());
        let model = cfg.model.clone().unwrap_or_else(|| {
            if api == "anthropic-messages" {
                "claude-sonnet-4-20250514".to_string()
            } else {
                "gpt-4o".to_string()
            }
        });

        let settings_config = serde_json::json!({
            "name": self.name,
            "kind": "custom",
            "enabled": true,
            "api": api,
            "options": { "baseURL": self.base_url, "apiKey": self.api_key },
            "models": { model.clone(): { "name": model } },
        });

        Some(Provider {
            id: format!("universal-dsh-{}", self.id),
            name: self.name.clone(),
            settings_config,
            website_url: self.website_url.clone(),
            category: Some("aggregator".to_string()),
            created_at: self.created_at,
            sort_index: self.sort_index,
            notes: self.notes.clone(),
            meta: self.meta.clone(),
            icon: self.icon.clone(),
            icon_color: self.icon_color.clone(),
            in_failover_queue: false,
        })
    }

    /// 生成 Mcode 的子供应商（config.yaml 的 `custom_provider` 下的一项）。协议直接用 `api` 值，
    /// 默认 `openai-completions`。
    pub fn to_mcode_provider(&self) -> Option<Provider> {
        if !self.apps.is_enabled(&AppType::Mcode) {
            return None;
        }

        let cfg = self
            .models
            .get_typed::<AdditiveModelConfig>(&AppType::Mcode)
            .unwrap_or_default();
        let api = cfg
            .api
            .clone()
            .unwrap_or_else(|| "openai-completions".to_string());
        let model = cfg.model.clone().unwrap_or_else(|| {
            if api == "anthropic-messages" {
                "claude-sonnet-4-20250514".to_string()
            } else {
                "gpt-4o".to_string()
            }
        });

        let settings_config = serde_json::json!({
            "name": self.name,
            "kind": "custom",
            "enabled": true,
            "api": api,
            "options": { "baseURL": self.base_url, "apiKey": self.api_key },
            "models": { model.clone(): { "name": model } },
        });

        Some(Provider {
            id: format!("universal-mcode-{}", self.id),
            name: self.name.clone(),
            settings_config,
            website_url: self.website_url.clone(),
            category: Some("aggregator".to_string()),
            created_at: self.created_at,
            sort_index: self.sort_index,
            notes: self.notes.clone(),
            meta: self.meta.clone(),
            icon: self.icon.clone(),
            icon_color: self.icon_color.clone(),
            in_failover_queue: false,
        })
    }

    /// 生成 Oh My Pi 的子供应商（models.yml 的一个 provider 节点）。协议直接用 omp 的 `api` 值，
    /// 默认 `openai-completions`。
    pub fn to_omp_provider(&self) -> Option<Provider> {
        if !self.apps.is_enabled(&AppType::Omp) {
            return None;
        }

        let cfg = self
            .models
            .get_typed::<AdditiveModelConfig>(&AppType::Omp)
            .unwrap_or_default();
        let api = cfg
            .api
            .clone()
            .unwrap_or_else(|| "openai-completions".to_string());
        let model = cfg.model.clone().unwrap_or_else(|| {
            if api == "anthropic-messages" {
                "claude-sonnet-4-20250514".to_string()
            } else {
                "gpt-4o".to_string()
            }
        });

        let settings_config = serde_json::json!({
            "baseUrl": self.base_url,
            "apiKey": self.api_key,
            "api": api,
            "models": [{ "id": model, "name": model }],
        });

        Some(Provider {
            id: format!("universal-omp-{}", self.id),
            name: self.name.clone(),
            settings_config,
            website_url: self.website_url.clone(),
            category: Some("aggregator".to_string()),
            created_at: self.created_at,
            sort_index: self.sort_index,
            notes: self.notes.clone(),
            meta: self.meta.clone(),
            icon: self.icon.clone(),
            icon_color: self.icon_color.clone(),
            in_failover_queue: false,
        })
    }

    /// 生成 Hermes 的子供应商（`custom_providers` 的一项）。协议映射到 Hermes 的 `api_mode`：
    /// `openai-completions` -> `chat_completions`，`anthropic-messages` -> `anthropic_messages`，
    /// `openai-responses` -> `codex_responses`。
    pub fn to_hermes_provider(&self) -> Option<Provider> {
        if !self.apps.is_enabled(&AppType::Hermes) {
            return None;
        }

        let cfg = self
            .models
            .get_typed::<AdditiveModelConfig>(&AppType::Hermes)
            .unwrap_or_default();
        let api = cfg
            .api
            .clone()
            .unwrap_or_else(|| "openai-completions".to_string());
        let api_mode = match api.as_str() {
            "anthropic-messages" => "anthropic_messages",
            "openai-responses" => "codex_responses",
            _ => "chat_completions",
        };
        let model = cfg.model.clone().unwrap_or_else(|| {
            if api == "anthropic-messages" {
                "claude-sonnet-4-20250514".to_string()
            } else {
                "gpt-4o".to_string()
            }
        });

        let settings_config = serde_json::json!({
            "name": format!("universal-hermes-{}", self.id),
            "base_url": self.base_url,
            "api_key": self.api_key,
            "api_mode": api_mode,
            "models": [{ "id": model, "name": model }],
        });

        Some(Provider {
            id: format!("universal-hermes-{}", self.id),
            name: self.name.clone(),
            settings_config,
            website_url: self.website_url.clone(),
            category: Some("aggregator".to_string()),
            created_at: self.created_at,
            sort_index: self.sort_index,
            notes: self.notes.clone(),
            meta: self.meta.clone(),
            icon: self.icon.clone(),
            icon_color: self.icon_color.clone(),
            in_failover_queue: false,
        })
    }

    /// 生成 OpenCode 的子供应商。OpenCode 用 npm 包名表示协议：
    /// `openai-completions` -> `@ai-sdk/openai-compatible`，`anthropic-messages` -> `@ai-sdk/anthropic`，
    /// `openai-responses` -> `@ai-sdk/openai`。
    pub fn to_opencode_provider(&self) -> Option<Provider> {
        if !self.apps.is_enabled(&AppType::OpenCode) {
            return None;
        }

        let cfg = self
            .models
            .get_typed::<AdditiveModelConfig>(&AppType::OpenCode)
            .unwrap_or_default();
        let api = cfg
            .api
            .clone()
            .unwrap_or_else(|| "openai-completions".to_string());
        let npm = match api.as_str() {
            "anthropic-messages" => "@ai-sdk/anthropic",
            "openai-responses" => "@ai-sdk/openai",
            _ => "@ai-sdk/openai-compatible",
        };
        let model = cfg.model.clone().unwrap_or_else(|| {
            if api == "anthropic-messages" {
                "claude-sonnet-4-20250514".to_string()
            } else {
                "gpt-4o".to_string()
            }
        });

        let settings_config = serde_json::json!({
            "npm": npm,
            "name": self.name,
            "options": { "baseURL": self.base_url, "apiKey": self.api_key },
            "models": { model.clone(): { "name": model } },
        });

        Some(Provider {
            id: format!("universal-opencode-{}", self.id),
            name: self.name.clone(),
            settings_config,
            website_url: self.website_url.clone(),
            category: Some("aggregator".to_string()),
            created_at: self.created_at,
            sort_index: self.sort_index,
            notes: self.notes.clone(),
            meta: self.meta.clone(),
            icon: self.icon.clone(),
            icon_color: self.icon_color.clone(),
            in_failover_queue: false,
        })
    }

    /// 生成累加式应用（OpenClaw、Pi）的子供应商。两者的配置结构相同：
    /// `baseUrl`、`apiKey`、`api`、`models`；Pi 另需要 `name` 和模型能力字段。
    pub fn to_additive_provider(&self, app: &AppType) -> Option<Provider> {
        if !self.apps.is_enabled(app) {
            return None;
        }

        let cfg = self
            .models
            .get_typed::<AdditiveModelConfig>(app)
            .unwrap_or_default();
        let api = cfg
            .api
            .clone()
            .unwrap_or_else(|| "openai-completions".to_string());
        let model = cfg.model.clone().unwrap_or_else(|| {
            if api == "anthropic-messages" {
                "claude-sonnet-4-20250514".to_string()
            } else {
                "gpt-4o".to_string()
            }
        });

        let settings_config = if *app == AppType::Pi {
            serde_json::json!({
                "name": self.name,
                "baseUrl": self.base_url,
                "apiKey": self.api_key,
                "api": api,
                "models": [{
                    "id": model,
                    "name": model,
                    "reasoning": false,
                    "input": ["text"],
                    "contextWindow": cfg.context_window.unwrap_or(128_000),
                    "maxTokens": cfg.max_tokens.unwrap_or(8_192),
                }],
            })
        } else {
            serde_json::json!({
                "baseUrl": self.base_url,
                "apiKey": self.api_key,
                "api": api,
                "models": [{ "id": model, "name": model }],
            })
        };

        Some(Provider {
            id: format!("universal-{}-{}", app.as_str(), self.id),
            name: self.name.clone(),
            settings_config,
            website_url: self.website_url.clone(),
            category: Some("aggregator".to_string()),
            created_at: self.created_at,
            sort_index: self.sort_index,
            notes: self.notes.clone(),
            meta: self.meta.clone(),
            icon: self.icon.clone(),
            icon_color: self.icon_color.clone(),
            in_failover_queue: false,
        })
    }

    pub fn to_gemini_provider(&self) -> Option<Provider> {
        if !self.apps.is_enabled(&AppType::Gemini) {
            return None;
        }

        let models = self.models.get_typed::<GeminiModelConfig>(&AppType::Gemini);
        let models = models.as_ref();
        let model = models
            .and_then(|m| m.model.clone())
            .unwrap_or_else(|| "gemini-2.5-pro".to_string());

        let settings_config = serde_json::json!({
            "env": {
                "GOOGLE_GEMINI_BASE_URL": self.base_url,
                "GEMINI_API_KEY": self.api_key,
                "GEMINI_MODEL": model,
            }
        });

        Some(Provider {
            id: format!("universal-gemini-{}", self.id),
            name: self.name.clone(),
            settings_config,
            website_url: self.website_url.clone(),
            category: Some("aggregator".to_string()),
            created_at: self.created_at,
            sort_index: self.sort_index,
            notes: self.notes.clone(),
            meta: self.meta.clone(),
            icon: self.icon.clone(),
            icon_color: self.icon_color.clone(),
            in_failover_queue: false,
        })
    }
}

// ============================================================================
// OpenCode 供应商配置结构
// ============================================================================

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum OpenCodeConfigFormat {
    V1,
    V2,
}

/// OpenCode 供应商的 settings_config 结构
///
/// OpenCode 使用 AI SDK 包名来指定供应商类型，与其他应用的配置格式不同。
/// 配置示例：
/// ```json
/// {
///   "npm": "@ai-sdk/openai-compatible",
///   "options": { "baseURL": "https://api.example.com/v1", "apiKey": "sk-xxx" },
///   "models": { "gpt-4o": { "name": "GPT-4o" } }
/// }
/// ```
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OpenCodeProviderConfig {
    /// AI SDK 包名，如 "@ai-sdk/openai-compatible", "@ai-sdk/anthropic"
    /// 内置供应商可以省略，沿用 OpenCode 的包和模型定义。
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub npm: String,

    /// 供应商名称（可选，用于显示）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,

    /// 供应商选项（API 密钥、基础 URL 等）
    #[serde(default)]
    pub options: OpenCodeProviderOptions,

    /// 模型定义映射
    #[serde(default)]
    pub models: HashMap<String, OpenCodeModel>,
}

impl Default for OpenCodeProviderConfig {
    fn default() -> Self {
        Self {
            npm: "@ai-sdk/openai-compatible".to_string(),
            name: None,
            options: OpenCodeProviderOptions::default(),
            models: HashMap::new(),
        }
    }
}

/// OpenCode 供应商选项
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct OpenCodeProviderOptions {
    /// API 基础 URL
    #[serde(rename = "baseURL", skip_serializing_if = "Option::is_none")]
    pub base_url: Option<String>,

    /// API 密钥（支持环境变量引用，如 "{env:API_KEY}"）
    #[serde(rename = "apiKey", skip_serializing_if = "Option::is_none")]
    pub api_key: Option<String>,

    /// 自定义请求头
    #[serde(skip_serializing_if = "Option::is_none")]
    pub headers: Option<HashMap<String, String>>,

    /// 额外选项（timeout, setCacheKey 等）
    /// 使用 flatten 捕获所有未明确定义的字段
    #[serde(flatten, default, skip_serializing_if = "HashMap::is_empty")]
    pub extra: HashMap<String, Value>,
}

/// OpenCode 模型定义
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OpenCodeModel {
    /// 模型显示名称
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub name: String,

    /// 模型限制（上下文和输出 token 数）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub limit: Option<OpenCodeModelLimit>,

    /// 模型额外选项（provider 路由等）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub options: Option<HashMap<String, Value>>,

    /// 额外字段（cost、modalities、thinking、variants 等）
    /// 使用 flatten 捕获所有未明确定义的字段
    #[serde(flatten, default, skip_serializing_if = "HashMap::is_empty")]
    pub extra: HashMap<String, Value>,
}

/// OpenCode 模型限制
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct OpenCodeModelLimit {
    /// 上下文 token 限制
    #[serde(skip_serializing_if = "Option::is_none")]
    pub context: Option<u64>,

    /// 输出 token 限制
    #[serde(skip_serializing_if = "Option::is_none")]
    pub output: Option<u64>,
}

// ============================================================================
// ZCode 供应商配置结构
// ============================================================================

/// ZCode 供应商的 settings_config 结构
///
/// ZCode (zcode.z.ai) 的个人供应商规则位于 `~/.zcode/v2/provider_config.json`，
/// 通过 `kind` 字段指定供应商类型（anthropic / openai-compatible / openai），
/// 凭据嵌套在 `options`（baseURL / apiKey），与 OpenCode 结构类似。
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ZCodeProviderConfig {
    /// 供应商显示名称
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,

    /// 供应商类型："anthropic" | "openai-compatible" | "openai"
    #[serde(default)]
    pub kind: String,

    /// 供应商选项（API 密钥、基础 URL 等）
    #[serde(default)]
    pub options: ZCodeProviderOptions,

    /// 是否启用（可为 true/false/null）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,

    /// 来源标记（如 "custom"）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,

    /// 模型定义映射（IndexMap 保持用户配置的模型顺序，写入 modelOrder 时不变）
    #[serde(default)]
    pub models: IndexMap<String, ZCodeModel>,

    /// 捕获所有未明确定义的顶层字段，确保 import/live-sync 不会丢失
    /// ZCode 配置中的额外属性。
    #[serde(flatten, default, skip_serializing_if = "HashMap::is_empty")]
    pub extra: HashMap<String, Value>,
}

/// ZCode 供应商选项
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ZCodeProviderOptions {
    /// API 基础 URL
    #[serde(rename = "baseURL", skip_serializing_if = "Option::is_none")]
    pub base_url: Option<String>,

    /// API 密钥
    #[serde(rename = "apiKey", skip_serializing_if = "Option::is_none")]
    pub api_key: Option<String>,

    /// 额外选项（headers 等）
    #[serde(flatten, default, skip_serializing_if = "HashMap::is_empty")]
    pub extra: HashMap<String, Value>,
}

/// ZCode 模型定义
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ZCodeModel {
    /// 模型限制（上下文和输出 token 数）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub limit: Option<ZCodeModelLimit>,

    /// 模型输入/输出模态
    #[serde(skip_serializing_if = "Option::is_none")]
    pub modalities: Option<ZCodeModelModalities>,

    /// reasoning 能力描述
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reasoning: Option<Value>,

    /// 额外字段
    #[serde(flatten, default, skip_serializing_if = "HashMap::is_empty")]
    pub extra: HashMap<String, Value>,
}

/// ZCode 模型限制
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ZCodeModelLimit {
    /// 上下文 token 限制
    #[serde(skip_serializing_if = "Option::is_none")]
    pub context: Option<u64>,

    /// 输出 token 限制
    #[serde(skip_serializing_if = "Option::is_none")]
    pub output: Option<u64>,
}

/// ZCode 模型输入/输出模态
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ZCodeModelModalities {
    /// 输入模态（如 ["text"]）
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub input: Vec<String>,

    /// 输出模态（如 ["text"]）
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub output: Vec<String>,
}

// ============================================================================
// 统一供应商的应用注册表
// ============================================================================

/// 一个会接收统一供应商的应用。新增应用时实现这个 trait 并加入 [`universal_targets`]。
pub trait UniversalTarget: Sync {
    /// 对应的应用。
    fn app(&self) -> AppType;

    /// 由统一供应商生成该应用的子供应商；该应用未启用时返回 `None`。
    fn build(&self, universal: &UniversalProvider) -> Option<Provider>;

    /// 子供应商的 ID（`universal-{app}-{统一供应商 id}`）。
    fn child_id(&self, universal_id: &str) -> String {
        format!("universal-{}-{universal_id}", self.app().as_str())
    }

    /// 累加式应用：多个供应商并存于同一个配置文件，子供应商不依赖“当前启用项”，
    /// 启用即写入配置文件，禁用或删除即从中移除。
    fn is_additive(&self) -> bool {
        false
    }

    /// 同步前检查统一供应商能否用于该应用；不能用时返回错误，同步会把该应用报告为失败，
    /// 而不是静默跳过。
    fn check(&self, _universal: &UniversalProvider) -> Result<(), AppError> {
        Ok(())
    }

    /// 累加式应用：把子供应商写入（或更新）该应用的配置文件。
    fn write_live(&self, _child: &Provider) -> Result<(), AppError> {
        Ok(())
    }

    /// 累加式应用：从该应用的配置文件中移除子供应商。
    fn remove_live(&self, _child_id: &str) -> Result<(), AppError> {
        Ok(())
    }
}

struct ClaudeUniversalTarget;
struct CodexUniversalTarget;
struct GeminiUniversalTarget;

impl UniversalTarget for ClaudeUniversalTarget {
    fn app(&self) -> AppType {
        AppType::Claude
    }

    fn build(&self, universal: &UniversalProvider) -> Option<Provider> {
        universal.to_claude_provider()
    }
}

impl UniversalTarget for CodexUniversalTarget {
    fn app(&self) -> AppType {
        AppType::Codex
    }

    fn build(&self, universal: &UniversalProvider) -> Option<Provider> {
        universal.to_codex_provider()
    }
}

impl UniversalTarget for GeminiUniversalTarget {
    fn app(&self) -> AppType {
        AppType::Gemini
    }

    fn build(&self, universal: &UniversalProvider) -> Option<Provider> {
        universal.to_gemini_provider()
    }
}

static CLAUDE_TARGET: ClaudeUniversalTarget = ClaudeUniversalTarget;
static CODEX_TARGET: CodexUniversalTarget = CodexUniversalTarget;
static GEMINI_TARGET: GeminiUniversalTarget = GeminiUniversalTarget;

struct OpenClawUniversalTarget;
struct PiUniversalTarget;

impl UniversalTarget for OpenClawUniversalTarget {
    fn app(&self) -> AppType {
        AppType::OpenClaw
    }

    fn build(&self, universal: &UniversalProvider) -> Option<Provider> {
        universal.to_additive_provider(&AppType::OpenClaw)
    }

    fn is_additive(&self) -> bool {
        true
    }

    fn write_live(&self, child: &Provider) -> Result<(), AppError> {
        crate::openclaw_config::set_provider(&child.id, child.settings_config.clone())?;
        Ok(())
    }

    fn remove_live(&self, child_id: &str) -> Result<(), AppError> {
        crate::openclaw_config::remove_provider(child_id)?;
        Ok(())
    }
}

impl UniversalTarget for PiUniversalTarget {
    fn app(&self) -> AppType {
        AppType::Pi
    }

    fn build(&self, universal: &UniversalProvider) -> Option<Provider> {
        universal.to_additive_provider(&AppType::Pi)
    }

    fn is_additive(&self) -> bool {
        true
    }

    fn write_live(&self, child: &Provider) -> Result<(), AppError> {
        // 已存在则替换，不存在则插入（插入会拒绝同名但内容不同的条目）。
        if crate::pi_config::replace_pi_provider_if_present(&child.id, &child.settings_config)?
            .is_none()
        {
            crate::pi_config::insert_pi_provider(&child.id, &child.settings_config)?;
        }
        Ok(())
    }

    fn remove_live(&self, child_id: &str) -> Result<(), AppError> {
        crate::pi_config::remove_pi_provider(child_id)?;
        Ok(())
    }
}

struct OpenCodeUniversalTarget;

impl UniversalTarget for OpenCodeUniversalTarget {
    fn app(&self) -> AppType {
        AppType::OpenCode
    }

    fn build(&self, universal: &UniversalProvider) -> Option<Provider> {
        universal.to_opencode_provider()
    }

    fn is_additive(&self) -> bool {
        true
    }

    fn write_live(&self, child: &Provider) -> Result<(), AppError> {
        // `opencode_config::set_provider` only exists in test builds; use the production writer
        // with the format inferred from the content, which is what that helper does.
        let format = crate::opencode_config::provider_format(&child.settings_config, None);
        crate::opencode_config::set_provider_with_format(
            &child.id,
            child.settings_config.clone(),
            format,
        )
    }

    fn remove_live(&self, child_id: &str) -> Result<(), AppError> {
        crate::opencode_config::remove_provider(child_id)
    }
}

static OPENCODE_TARGET: OpenCodeUniversalTarget = OpenCodeUniversalTarget;
struct HermesUniversalTarget;

impl UniversalTarget for HermesUniversalTarget {
    fn app(&self) -> AppType {
        AppType::Hermes
    }

    fn build(&self, universal: &UniversalProvider) -> Option<Provider> {
        universal.to_hermes_provider()
    }

    fn is_additive(&self) -> bool {
        true
    }

    fn write_live(&self, child: &Provider) -> Result<(), AppError> {
        // Writes only this custom_providers entry; the global `model:` is not touched.
        crate::hermes_config::set_provider(&child.id, child.settings_config.clone()).map(|_| ())
    }

    fn remove_live(&self, child_id: &str) -> Result<(), AppError> {
        crate::hermes_config::remove_provider(child_id).map(|_| ())
    }
}

static HERMES_TARGET: HermesUniversalTarget = HermesUniversalTarget;
struct OmpUniversalTarget;

impl UniversalTarget for OmpUniversalTarget {
    fn app(&self) -> AppType {
        AppType::Omp
    }

    fn build(&self, universal: &UniversalProvider) -> Option<Provider> {
        universal.to_omp_provider()
    }

    fn is_additive(&self) -> bool {
        true
    }

    fn write_live(&self, child: &Provider) -> Result<(), AppError> {
        // Upsert the models.yml node. change_and_commit refuses Insert on an existing id
        // and skips ReplaceIfPresent on a missing one, so pick by what is on disk.
        let exists = crate::omp_config::get_providers()?.contains_key(&child.id);
        let change = if exists {
            crate::omp_config::Change::ReplaceIfPresent
        } else {
            crate::omp_config::Change::Insert
        };
        crate::omp_config::change_and_commit(
            &child.id,
            Some(&child.settings_config),
            change,
            |_| Ok(()),
        )
    }

    fn remove_live(&self, child_id: &str) -> Result<(), AppError> {
        crate::omp_config::change_and_commit(
            child_id,
            None,
            crate::omp_config::Change::Remove,
            |_| Ok(()),
        )
    }
}

static OMP_TARGET: OmpUniversalTarget = OmpUniversalTarget;
struct McodeUniversalTarget;

impl UniversalTarget for McodeUniversalTarget {
    fn app(&self) -> AppType {
        AppType::Mcode
    }

    fn build(&self, universal: &UniversalProvider) -> Option<Provider> {
        universal.to_mcode_provider()
    }

    fn is_additive(&self) -> bool {
        true
    }

    fn write_live(&self, child: &Provider) -> Result<(), AppError> {
        // Upsert: set_provider replaces an existing node and never touches the
        // selected default model; a removal of the selected model is refused by MCode.
        crate::mcode_config::set_provider(&child.id, child.settings_config.clone())
    }

    fn remove_live(&self, child_id: &str) -> Result<(), AppError> {
        crate::mcode_config::remove_provider(child_id)
    }
}

static MCODE_TARGET: McodeUniversalTarget = McodeUniversalTarget;
struct DshUniversalTarget;

impl UniversalTarget for DshUniversalTarget {
    fn app(&self) -> AppType {
        AppType::Dsh
    }

    fn build(&self, universal: &UniversalProvider) -> Option<Provider> {
        universal.to_dsh_provider()
    }

    fn is_additive(&self) -> bool {
        true
    }

    fn write_live(&self, child: &Provider) -> Result<(), AppError> {
        // A missing profile file reads as empty text, so writing would create a bare profile
        // that never gets the factory layer. Refuse until every target exists (the seed creates
        // them); the database row is already saved, so a later sync writes it.
        if crate::dsh_config::target_paths()
            .iter()
            .any(|path| !path.exists())
        {
            return Err(AppError::Message(
                "DeepSeek Harness 的配置还没有初始化，统一供应商未写入。请先打开一次 DeepSeek Harness，再重新同步。".into(),
            ));
        }
        // Upsert across every DSH profile (create = false). The commit closure is a no-op:
        // the sync layer saves the database row itself.
        crate::dsh_config::save_and_commit(
            &child.id,
            Some(child.settings_config.clone()),
            false,
            || Ok(()),
        )
    }

    fn remove_live(&self, child_id: &str) -> Result<(), AppError> {
        crate::dsh_config::save_and_commit(child_id, None, false, || Ok(()))
    }
}

static DSH_TARGET: DshUniversalTarget = DshUniversalTarget;
struct KimiUniversalTarget;

impl UniversalTarget for KimiUniversalTarget {
    fn app(&self) -> AppType {
        AppType::Kimi
    }

    fn build(&self, universal: &UniversalProvider) -> Option<Provider> {
        universal.to_kimi_provider()
    }

    fn is_additive(&self) -> bool {
        true
    }

    fn write_live(&self, child: &Provider) -> Result<(), AppError> {
        // Upsert the provider and its model. Kimi's own model selection is untouched.
        crate::kimi_config::set_provider(&child.id, child.settings_config.clone())
    }

    fn remove_live(&self, child_id: &str) -> Result<(), AppError> {
        crate::kimi_config::save_and_commit(child_id, None, false, || Ok(()))
    }
}

static KIMI_TARGET: KimiUniversalTarget = KimiUniversalTarget;
struct QoderUniversalTarget;

impl UniversalTarget for QoderUniversalTarget {
    fn app(&self) -> AppType {
        AppType::Qoder
    }

    fn build(&self, universal: &UniversalProvider) -> Option<Provider> {
        universal.to_qoder_provider()
    }

    fn is_additive(&self) -> bool {
        true
    }

    fn write_live(&self, child: &Provider) -> Result<(), AppError> {
        // put_provider_in only re-points Qoder's default when the default model belonged to
        // this same provider id, so other providers and the default are left alone.
        let edition = crate::qoder_config::current_edition();
        let id = child.id.clone();
        let config = child.settings_config.clone();
        crate::qoder_models::change_and_commit(
            edition,
            |document| crate::qoder_models::put_provider_in(document, &id, config),
            || Ok(()),
        )
    }

    fn remove_live(&self, child_id: &str) -> Result<(), AppError> {
        // Qoder refuses to remove the provider that holds its default model; that error
        // surfaces as a sync failure, the same as Mcode.
        let edition = crate::qoder_config::current_edition();
        crate::qoder_models::change_and_commit(
            edition,
            |document| crate::qoder_models::remove_provider_in(document, child_id),
            || Ok(()),
        )
    }
}

static QODER_TARGET: QoderUniversalTarget = QoderUniversalTarget;
struct ZCodeUniversalTarget;

impl UniversalTarget for ZCodeUniversalTarget {
    fn app(&self) -> AppType {
        AppType::ZCode
    }

    fn build(&self, universal: &UniversalProvider) -> Option<Provider> {
        universal.to_zcode_provider()
    }

    fn is_additive(&self) -> bool {
        true
    }

    fn write_live(&self, child: &Provider) -> Result<(), AppError> {
        // Typed write only: ZCode's rule builder needs the parsed config. Upserting a rule never
        // touches defaultModelSelection, so ZCode's selected model is left alone.
        let config: ZCodeProviderConfig = serde_json::from_value(child.settings_config.clone())
            .map_err(|error| AppError::Config(error.to_string()))?;
        crate::zcode_config::set_typed_provider(&child.id, &config)
    }

    fn remove_live(&self, child_id: &str) -> Result<(), AppError> {
        // ZCode clears defaultModelSelection only when it points at this provider.
        crate::zcode_config::remove_provider(child_id)
    }
}

static ZCODE_TARGET: ZCodeUniversalTarget = ZCodeUniversalTarget;
struct WorkBuddyUniversalTarget;

impl UniversalTarget for WorkBuddyUniversalTarget {
    fn app(&self) -> AppType {
        AppType::WorkBuddy
    }

    fn build(&self, universal: &UniversalProvider) -> Option<Provider> {
        universal.to_workbuddy_provider()
    }

    fn is_additive(&self) -> bool {
        true
    }

    fn write_live(&self, child: &Provider) -> Result<(), AppError> {
        // WorkBuddy's models.json only takes chat-completions entries.
        if child.settings_config.get("api").and_then(Value::as_str) != Some("openai-completions") {
            return Err(AppError::InvalidInput(
                "WorkBuddy 只支持 openai-completions 协议，统一供应商未写入".into(),
            ));
        }
        crate::workbuddy_config::set_provider(&child.id, &child.settings_config)
    }

    fn remove_live(&self, child_id: &str) -> Result<(), AppError> {
        crate::workbuddy_config::remove_provider(child_id)
    }
}

static WORKBUDDY_TARGET: WorkBuddyUniversalTarget = WorkBuddyUniversalTarget;
struct CodebuddyUniversalTarget;

impl UniversalTarget for CodebuddyUniversalTarget {
    fn app(&self) -> AppType {
        AppType::Codebuddy
    }

    fn build(&self, universal: &UniversalProvider) -> Option<Provider> {
        universal.to_codebuddy_provider()
    }

    fn is_additive(&self) -> bool {
        true
    }

    fn write_live(&self, child: &Provider) -> Result<(), AppError> {
        if child.settings_config.get("api").and_then(Value::as_str) != Some("openai-completions") {
            return Err(AppError::InvalidInput(
                "CodeBuddy 只支持 openai-completions 协议，统一供应商未写入".into(),
            ));
        }
        let model_id = child
            .settings_config
            .get("id")
            .and_then(Value::as_str)
            .ok_or_else(|| AppError::InvalidInput("CodeBuddy model ID is missing".into()))?
            .to_string();
        crate::codebuddy_config::set_owned_provider(
            &child.id,
            &model_id,
            child.settings_config.clone(),
        )
    }

    fn remove_live(&self, child_id: &str) -> Result<(), AppError> {
        crate::codebuddy_config::remove_owned_providers(child_id)
    }
}

static CODEBUDDY_TARGET: CodebuddyUniversalTarget = CodebuddyUniversalTarget;
struct GrokBuildUniversalTarget;

impl UniversalTarget for GrokBuildUniversalTarget {
    fn app(&self) -> AppType {
        AppType::GrokBuild
    }

    fn build(&self, universal: &UniversalProvider) -> Option<Provider> {
        universal.to_grok_provider()
    }

    fn check(&self, universal: &UniversalProvider) -> Result<(), AppError> {
        if !universal.apps.is_enabled(&AppType::GrokBuild) {
            return Ok(());
        }
        let api = universal
            .models
            .get_typed::<AdditiveModelConfig>(&AppType::GrokBuild)
            .and_then(|cfg| cfg.api)
            .unwrap_or_else(|| "openai-responses".to_string());
        if api != "openai-responses" {
            return Err(AppError::InvalidInput(format!(
                "Grok Build 只支持 openai-responses 协议，当前为 {api}，统一供应商未写入"
            )));
        }
        Ok(())
    }
}

static GROKBUILD_TARGET: GrokBuildUniversalTarget = GrokBuildUniversalTarget;

static OPENCLAW_TARGET: OpenClawUniversalTarget = OpenClawUniversalTarget;
static PI_TARGET: PiUniversalTarget = PiUniversalTarget;

/// 所有接收统一供应商的应用。同步、删除都按这个顺序遍历。
static UNIVERSAL_TARGETS: [&dyn UniversalTarget; 16] = [
    &CLAUDE_TARGET,
    &CODEX_TARGET,
    &GEMINI_TARGET,
    &GROKBUILD_TARGET,
    &OPENCODE_TARGET,
    &OPENCLAW_TARGET,
    &HERMES_TARGET,
    &PI_TARGET,
    &MCODE_TARGET,
    &KIMI_TARGET,
    &DSH_TARGET,
    &OMP_TARGET,
    &WORKBUDDY_TARGET,
    &CODEBUDDY_TARGET,
    &ZCODE_TARGET,
    &QODER_TARGET,
];

pub fn universal_targets() -> &'static [&'static dyn UniversalTarget] {
    &UNIVERSAL_TARGETS
}

#[cfg(test)]
mod tests {
    #[test]
    fn grokbuild_child_toml_escapes_quotes_and_control_characters() {
        let mut universal = UniversalProvider::new(
            "gw".into(),
            "Gate \"way\"\u{1}".into(),
            "newapi".into(),
            "https://gw.example/v1".into(),
            "k\"ey".into(),
        );
        universal.apps.set_enabled(&AppType::GrokBuild, true);
        let child = universal.to_grok_provider().expect("grok child");
        let config = child.settings_config["config"].as_str().unwrap();
        crate::grok_config::validate_config_toml(config)
            .expect("generated TOML must parse with Grok's validator");
    }

    #[test]
    fn universal_targets_match_app_spec_flag() {
        use crate::app_config::AppType;
        let targets: Vec<AppType> = super::universal_targets()
            .iter()
            .map(|target| target.app())
            .collect();
        let flagged: Vec<AppType> = AppType::all().filter(|app| app.spec().universal).collect();
        assert_eq!(
            targets, flagged,
            "universal_targets() 与 AppSpec::universal 不一致：新增应用时两处都要改"
        );
    }

    #[test]
    fn universal_provider_keeps_legacy_json_shape() {
        use super::UniversalProvider;
        // 旧格式：固定三字段 apps 和 models；新结构读入后再写出，形状必须一致。
        let legacy = json!({
            "id": "legacy",
            "name": "Legacy",
            "providerType": "newapi",
            "apps": {"claude": true, "codex": false, "gemini": true},
            "baseUrl": "https://gw.example",
            "apiKey": "k",
            "models": {"claude": {"model": "claude-x"}, "codex": {"model": "gpt-x", "reasoningEffort": "low"}}
        });
        let provider: UniversalProvider = serde_json::from_value(legacy).unwrap();
        assert!(provider
            .apps
            .is_enabled(&crate::app_config::AppType::Claude));
        assert!(!provider.apps.is_enabled(&crate::app_config::AppType::Codex));
        assert!(provider
            .apps
            .is_enabled(&crate::app_config::AppType::Gemini));
        assert!(provider.to_claude_provider().is_some());
        assert!(provider.to_codex_provider().is_none());

        let out = serde_json::to_value(&provider).unwrap();
        assert_eq!(
            out["apps"],
            json!({"claude": true, "codex": false, "gemini": true})
        );
        assert_eq!(out["models"]["claude"]["model"], json!("claude-x"));
        assert!(out["models"].get("gemini").is_none());

        // 缺失的应用键补成 false，前端仍能拿到三个布尔值。
        let sparse: UniversalProvider = serde_json::from_value(json!({
            "id": "s", "name": "S", "providerType": "custom", "apps": {"claude": true},
            "baseUrl": "", "apiKey": ""
        }))
        .unwrap();
        let sparse_out = serde_json::to_value(&sparse).unwrap();
        assert_eq!(
            sparse_out["apps"],
            json!({"claude": true, "codex": false, "gemini": false})
        );
    }

    use super::{
        ClaudeModelConfig, CodexCopilotApiFormat, CodexModelConfig, GeminiModelConfig,
        LocalProxyRequestOverrides, OpenCodeProviderConfig, Provider, ProviderManager,
        ProviderMeta, UniversalProvider,
    };
    use serde_json::json;
    use std::collections::HashMap;

    #[test]
    fn proxy_injected_oauth_excludes_codex_oauth() {
        let mut provider = Provider::with_id("p".to_string(), "P".to_string(), json!({}), None);
        assert!(!provider.uses_proxy_injected_oauth());

        for (provider_type, expected) in [
            ("xai_oauth", true),
            ("github_copilot", true),
            // the official ChatGPT login IS this card's credential — its
            // auth.json fallback shape must never be neutralized
            ("codex_oauth", false),
        ] {
            provider.meta = Some(ProviderMeta {
                provider_type: Some(provider_type.to_string()),
                ..ProviderMeta::default()
            });
            assert_eq!(
                provider.uses_proxy_injected_oauth(),
                expected,
                "{provider_type}"
            );
        }
    }

    #[test]
    fn provider_meta_serializes_pricing_model_source() {
        let meta = ProviderMeta {
            pricing_model_source: Some("response".to_string()),
            ..ProviderMeta::default()
        };

        let value = serde_json::to_value(&meta).expect("serialize ProviderMeta");

        assert_eq!(
            value
                .get("pricingModelSource")
                .and_then(|item| item.as_str()),
            Some("response")
        );
        assert!(value.get("pricing_model_source").is_none());
    }

    #[test]
    fn provider_meta_omits_pricing_model_source_when_none() {
        let meta = ProviderMeta::default();
        let value = serde_json::to_value(&meta).expect("serialize ProviderMeta");

        assert!(value.get("pricingModelSource").is_none());
    }

    #[test]
    fn provider_meta_roundtrips_max_output_tokens() {
        let meta = ProviderMeta {
            max_output_tokens: Some(64000),
            ..ProviderMeta::default()
        };

        let value = serde_json::to_value(&meta).expect("serialize ProviderMeta");
        assert_eq!(
            value.get("maxOutputTokens").and_then(|v| v.as_u64()),
            Some(64000)
        );
        assert!(value.get("max_output_tokens").is_none());

        let parsed: ProviderMeta = serde_json::from_value(value).expect("deserialize ProviderMeta");
        assert_eq!(parsed.max_output_tokens, Some(64000));
    }

    #[test]
    fn provider_meta_omits_max_output_tokens_when_none() {
        let value = serde_json::to_value(ProviderMeta::default()).expect("serialize ProviderMeta");
        assert!(value.get("maxOutputTokens").is_none());
    }

    #[test]
    fn codex_copilot_api_format_roundtrips_supported_values() {
        for (wire, expected) in [
            ("auto", CodexCopilotApiFormat::Auto),
            ("openai_responses", CodexCopilotApiFormat::OpenaiResponses),
            ("openai_chat", CodexCopilotApiFormat::OpenaiChat),
        ] {
            let value = json!({
                "apiFormat": "openai_chat",
                "codexCopilotApiFormat": wire
            });
            let meta: ProviderMeta = serde_json::from_value(value.clone()).unwrap();
            assert_eq!(CodexCopilotApiFormat::from_meta(Some(&meta)), expected);
            assert_eq!(meta.api_format.as_deref(), Some("openai_chat"));
            assert_eq!(serde_json::to_value(meta).unwrap(), value);
        }
    }

    #[test]
    fn codex_copilot_api_format_preserves_legacy_absence() {
        for value in [
            json!({}),
            json!({"apiFormat": "openai_chat"}),
            json!({"apiFormat": "openai_responses"}),
        ] {
            let meta: ProviderMeta = serde_json::from_value(value.clone()).unwrap();
            assert_eq!(meta.codex_copilot_api_format, None);
            assert_eq!(
                CodexCopilotApiFormat::from_meta(Some(&meta)),
                CodexCopilotApiFormat::Auto
            );
            assert_eq!(serde_json::to_value(meta).unwrap(), value);
        }
        assert_eq!(
            CodexCopilotApiFormat::from_meta(None),
            CodexCopilotApiFormat::Auto
        );
    }

    /// A value from a newer version must not fail the whole meta parse (the DAO
    /// would fall back to an empty meta and drop the account binding); it is read
    /// as auto and written back unchanged.
    #[test]
    fn codex_copilot_api_format_keeps_unknown_values_without_losing_meta() {
        for wire in ["anthropic", "messages", "openai", "unknown", ""] {
            let value = json!({
                "providerType": "github_copilot",
                "codexCopilotApiFormat": wire
            });
            let meta: ProviderMeta = serde_json::from_value(value.clone()).unwrap();
            assert_eq!(meta.provider_type.as_deref(), Some("github_copilot"));
            assert_eq!(
                CodexCopilotApiFormat::from_meta(Some(&meta)),
                CodexCopilotApiFormat::Auto
            );
            assert_eq!(serde_json::to_value(meta).unwrap(), value);
        }
    }

    #[test]
    fn provider_meta_roundtrips_local_proxy_request_overrides() {
        let meta = ProviderMeta {
            local_proxy_request_overrides: Some(LocalProxyRequestOverrides {
                headers: HashMap::from([("X-Test".to_string(), "yes".to_string())]),
                body: Some(json!({ "temperature": 0.2 })),
            }),
            ..ProviderMeta::default()
        };

        let value = serde_json::to_value(&meta).expect("serialize ProviderMeta");
        assert_eq!(
            value["localProxyRequestOverrides"]["headers"]["X-Test"],
            "yes"
        );
        assert_eq!(
            value["localProxyRequestOverrides"]["body"]["temperature"],
            0.2
        );

        let decoded: ProviderMeta =
            serde_json::from_value(value).expect("deserialize ProviderMeta");
        let overrides = decoded.local_proxy_request_overrides.unwrap();
        assert_eq!(overrides.headers.get("X-Test"), Some(&"yes".to_string()));
        assert_eq!(overrides.body.unwrap()["temperature"], 0.2);
    }

    #[test]
    fn provider_with_id_populates_defaults() {
        let settings_config = json!({
            "env": { "API_KEY": "test" }
        });
        let provider = Provider::with_id(
            "provider-1".to_string(),
            "Provider".to_string(),
            settings_config.clone(),
            Some("https://example.com".to_string()),
        );

        assert_eq!(provider.id, "provider-1");
        assert_eq!(provider.name, "Provider");
        assert_eq!(provider.settings_config, settings_config);
        assert_eq!(provider.website_url.as_deref(), Some("https://example.com"));
        assert!(provider.category.is_none());
        assert!(provider.created_at.is_none());
        assert!(provider.sort_index.is_none());
        assert!(provider.notes.is_none());
        assert!(provider.meta.is_none());
        assert!(provider.icon.is_none());
        assert!(provider.icon_color.is_none());
        assert!(!provider.in_failover_queue);
    }

    #[test]
    fn provider_managed_account_auth_detection_uses_type_or_known_endpoint() {
        let mut copilot = Provider::with_id(
            "copilot".to_string(),
            "Copilot".to_string(),
            json!({
                "env": {
                    "ANTHROPIC_BASE_URL": "https://api.githubcopilot.com"
                }
            }),
            None,
        );
        assert!(copilot.is_github_copilot());
        assert!(copilot.uses_managed_account_auth());

        let mut codex = Provider::with_id(
            "codex".to_string(),
            "Codex".to_string(),
            json!({ "env": {} }),
            None,
        );
        codex.meta = Some(ProviderMeta {
            provider_type: Some("codex_oauth".to_string()),
            ..Default::default()
        });
        assert!(codex.is_codex_oauth());
        assert!(codex.uses_managed_account_auth());

        let codex_endpoint = Provider::with_id(
            "codex-endpoint".to_string(),
            "Codex Endpoint".to_string(),
            json!({
                "env": {
                    "ANTHROPIC_BASE_URL": "https://chatgpt.com/backend-api/codex"
                }
            }),
            None,
        );
        assert!(codex_endpoint.uses_managed_account_auth());

        copilot.meta = Some(ProviderMeta {
            provider_type: Some("github_copilot".to_string()),
            ..Default::default()
        });
        assert!(copilot.is_github_copilot());
    }

    #[test]
    fn provider_manager_get_all_providers_returns_map() {
        let mut manager = ProviderManager::default();
        let provider = Provider::with_id(
            "provider-1".to_string(),
            "Provider".to_string(),
            json!({ "env": {} }),
            None,
        );
        manager.providers.insert("provider-1".to_string(), provider);

        assert_eq!(manager.get_all_providers().len(), 1);
        assert!(manager.get_all_providers().contains_key("provider-1"));
    }

    #[test]
    fn universal_provider_to_claude_provider_uses_models() {
        let mut universal = UniversalProvider::new(
            "u1".to_string(),
            "Universal".to_string(),
            "newapi".to_string(),
            "https://api.example.com".to_string(),
            "api-key".to_string(),
        );
        universal
            .apps
            .set_enabled(&crate::app_config::AppType::Claude, true);
        let _ = universal.models.set_typed(
            &crate::app_config::AppType::Claude,
            &ClaudeModelConfig {
                model: Some("claude-main".to_string()),
                haiku_model: Some("claude-haiku".to_string()),
                sonnet_model: Some("claude-sonnet".to_string()),
                opus_model: Some("claude-opus".to_string()),
            },
        );

        let provider = universal.to_claude_provider().expect("claude provider");

        assert_eq!(provider.id, "universal-claude-u1");
        assert_eq!(provider.name, "Universal");
        assert_eq!(provider.category.as_deref(), Some("aggregator"));
        assert_eq!(
            provider
                .settings_config
                .pointer("/env/ANTHROPIC_MODEL")
                .and_then(|item| item.as_str()),
            Some("claude-main")
        );
        assert_eq!(
            provider
                .settings_config
                .pointer("/env/ANTHROPIC_DEFAULT_HAIKU_MODEL")
                .and_then(|item| item.as_str()),
            Some("claude-haiku")
        );
        assert_eq!(
            provider
                .settings_config
                .pointer("/env/ANTHROPIC_DEFAULT_SONNET_MODEL")
                .and_then(|item| item.as_str()),
            Some("claude-sonnet")
        );
        assert_eq!(
            provider
                .settings_config
                .pointer("/env/ANTHROPIC_DEFAULT_OPUS_MODEL")
                .and_then(|item| item.as_str()),
            Some("claude-opus")
        );
    }

    #[test]
    fn universal_provider_to_claude_provider_disabled_returns_none() {
        let universal = UniversalProvider::new(
            "u1".to_string(),
            "Universal".to_string(),
            "newapi".to_string(),
            "https://api.example.com".to_string(),
            "api-key".to_string(),
        );

        assert!(universal.to_claude_provider().is_none());
    }

    #[test]
    fn universal_provider_to_codex_provider_appends_v1() {
        let mut universal = UniversalProvider::new(
            "u1".to_string(),
            "Universal".to_string(),
            "newapi".to_string(),
            "https://api.example.com".to_string(),
            "api-key".to_string(),
        );
        universal
            .apps
            .set_enabled(&crate::app_config::AppType::Codex, true);
        let _ = universal.models.set_typed(
            &crate::app_config::AppType::Codex,
            &CodexModelConfig {
                model: Some("gpt-4o-mini".to_string()),
                reasoning_effort: Some("low".to_string()),
            },
        );

        let provider = universal.to_codex_provider().expect("codex provider");
        let config = provider
            .settings_config
            .get("config")
            .and_then(|item| item.as_str())
            .expect("config toml");

        assert!(config.contains("base_url = \"https://api.example.com/v1\""));
        assert_eq!(
            provider
                .settings_config
                .pointer("/auth/OPENAI_API_KEY")
                .and_then(|item| item.as_str()),
            Some("api-key")
        );
    }

    #[test]
    fn universal_provider_to_codex_provider_keeps_v1_suffix() {
        let mut universal = UniversalProvider::new(
            "u1".to_string(),
            "Universal".to_string(),
            "newapi".to_string(),
            "https://api.example.com/v1".to_string(),
            "api-key".to_string(),
        );
        universal
            .apps
            .set_enabled(&crate::app_config::AppType::Codex, true);

        let provider = universal.to_codex_provider().expect("codex provider");
        let config = provider
            .settings_config
            .get("config")
            .and_then(|item| item.as_str())
            .expect("config toml");

        assert!(config.contains("base_url = \"https://api.example.com/v1\""));
    }

    #[test]
    fn universal_provider_to_codex_provider_disabled_returns_none() {
        let universal = UniversalProvider::new(
            "u1".to_string(),
            "Universal".to_string(),
            "newapi".to_string(),
            "https://api.example.com".to_string(),
            "api-key".to_string(),
        );

        assert!(universal.to_codex_provider().is_none());
    }

    #[test]
    fn universal_provider_to_gemini_provider_defaults_model() {
        let mut universal = UniversalProvider::new(
            "u1".to_string(),
            "Universal".to_string(),
            "newapi".to_string(),
            "https://api.example.com".to_string(),
            "api-key".to_string(),
        );
        universal
            .apps
            .set_enabled(&crate::app_config::AppType::Gemini, true);

        let provider = universal.to_gemini_provider().expect("gemini provider");

        assert_eq!(
            provider
                .settings_config
                .pointer("/env/GEMINI_MODEL")
                .and_then(|item| item.as_str()),
            Some("gemini-2.5-pro")
        );
    }

    #[test]
    fn universal_provider_to_gemini_provider_uses_model() {
        let mut universal = UniversalProvider::new(
            "u1".to_string(),
            "Universal".to_string(),
            "newapi".to_string(),
            "https://api.example.com".to_string(),
            "api-key".to_string(),
        );
        universal
            .apps
            .set_enabled(&crate::app_config::AppType::Gemini, true);
        let _ = universal.models.set_typed(
            &crate::app_config::AppType::Gemini,
            &GeminiModelConfig {
                model: Some("gemini-custom".to_string()),
            },
        );

        let provider = universal.to_gemini_provider().expect("gemini provider");

        assert_eq!(
            provider
                .settings_config
                .pointer("/env/GEMINI_MODEL")
                .and_then(|item| item.as_str()),
            Some("gemini-custom")
        );
    }

    #[test]
    fn opencode_provider_config_defaults() {
        let config = OpenCodeProviderConfig::default();
        assert_eq!(config.npm, "@ai-sdk/openai-compatible");
        assert!(config.name.is_none());
        assert!(config.models.is_empty());
        assert!(config.options.base_url.is_none());
        assert!(config.options.api_key.is_none());
        assert!(config.options.headers.is_none());
        assert!(config.options.extra.is_empty());
    }

    #[test]
    fn universal_codex_provider_origin_base_url_adds_v1() {
        let mut p = UniversalProvider::new(
            "id".to_string(),
            "Test".to_string(),
            "custom".to_string(),
            "https://api.openai.com".to_string(),
            "sk-test".to_string(),
        );
        p.apps.set_enabled(&crate::app_config::AppType::Codex, true);

        let provider = p.to_codex_provider().expect("should build codex provider");
        let toml = provider
            .settings_config
            .get("config")
            .and_then(|v| v.as_str())
            .expect("config should be a toml string");

        assert!(toml.contains("base_url = \"https://api.openai.com/v1\""));
    }

    #[test]
    fn universal_codex_provider_custom_prefix_does_not_force_v1() {
        let mut p = UniversalProvider::new(
            "id".to_string(),
            "Test".to_string(),
            "custom".to_string(),
            "https://example.com/openai".to_string(),
            "sk-test".to_string(),
        );
        p.apps.set_enabled(&crate::app_config::AppType::Codex, true);

        let provider = p.to_codex_provider().expect("should build codex provider");
        let toml = provider
            .settings_config
            .get("config")
            .and_then(|v| v.as_str())
            .expect("config should be a toml string");

        assert!(toml.contains("base_url = \"https://example.com/openai\""));
        assert!(!toml.contains("https://example.com/openai/v1"));
    }

    // ── resolve_usage_credentials (per-app credential extraction) ──

    use crate::app_config::AppType;

    fn provider_with(settings_config: serde_json::Value) -> Provider {
        Provider::with_id("p".to_string(), "P".to_string(), settings_config, None)
    }

    #[test]
    fn resolve_credentials_claude_env() {
        let p = provider_with(json!({
            "env": {
                "ANTHROPIC_BASE_URL": "https://api.deepseek.com/anthropic",
                "ANTHROPIC_AUTH_TOKEN": "sk-claude",
            }
        }));
        assert_eq!(
            p.resolve_usage_credentials(&AppType::Claude),
            (
                "https://api.deepseek.com/anthropic".to_string(),
                "sk-claude".to_string()
            )
        );
    }

    #[test]
    fn resolve_credentials_claude_openrouter_fallback() {
        // OpenRouter-on-Claude keeps its key in OPENROUTER_API_KEY; the superset
        // fallback must still find it (regression guard for the per-app refactor).
        let p = provider_with(json!({
            "env": {
                "ANTHROPIC_BASE_URL": "https://openrouter.ai/api/v1",
                "OPENROUTER_API_KEY": "sk-or",
            }
        }));
        let (base_url, api_key) = p.resolve_usage_credentials(&AppType::Claude);
        assert_eq!(base_url, "https://openrouter.ai/api/v1");
        assert_eq!(api_key, "sk-or");
    }

    #[test]
    fn resolve_credentials_codex_auth_and_toml() {
        let p = provider_with(json!({
            "auth": { "OPENAI_API_KEY": "sk-codex" },
            "config": "model_provider = \"deepseek\"\n\
                       [model_providers.deepseek]\n\
                       base_url = \"https://api.deepseek.com\"\n",
        }));
        assert_eq!(
            p.resolve_usage_credentials(&AppType::Codex),
            (
                "https://api.deepseek.com".to_string(),
                "sk-codex".to_string()
            )
        );
    }

    #[test]
    fn resolve_credentials_gemini_env_with_google_fallback() {
        let p = provider_with(json!({
            "env": {
                "GOOGLE_GEMINI_BASE_URL": "https://generativelanguage.googleapis.com",
                "GOOGLE_API_KEY": "g-legacy",
            }
        }));
        let (base_url, api_key) = p.resolve_usage_credentials(&AppType::Gemini);
        assert_eq!(base_url, "https://generativelanguage.googleapis.com");
        assert_eq!(api_key, "g-legacy");
    }

    #[test]
    fn resolve_credentials_claude_skips_empty_primary_key() {
        // Presets seed ANTHROPIC_AUTH_TOKEN as a present-but-empty placeholder.
        // The fallback chain must skip empty values (matching the frontend's
        // `a || b` semantics), not just absent keys.
        let p = provider_with(json!({
            "env": {
                "ANTHROPIC_BASE_URL": "https://openrouter.ai/api/v1",
                "ANTHROPIC_AUTH_TOKEN": "",
                "ANTHROPIC_API_KEY": "",
                "OPENROUTER_API_KEY": "sk-or",
            }
        }));
        let (_, api_key) = p.resolve_usage_credentials(&AppType::Claude);
        assert_eq!(api_key, "sk-or");
    }

    #[test]
    fn resolve_credentials_gemini_skips_empty_primary_key() {
        let p = provider_with(json!({
            "env": {
                "GOOGLE_GEMINI_BASE_URL": "https://generativelanguage.googleapis.com",
                "GEMINI_API_KEY": "",
                "GOOGLE_API_KEY": "g-real",
            }
        }));
        let (_, api_key) = p.resolve_usage_credentials(&AppType::Gemini);
        assert_eq!(api_key, "g-real");
    }

    #[test]
    fn resolve_credentials_hermes_snake_case() {
        let p = provider_with(json!({
            "base_url": "https://api.deepseek.com",
            "api_key": "sk-hermes",
        }));
        assert_eq!(
            p.resolve_usage_credentials(&AppType::Hermes),
            (
                "https://api.deepseek.com".to_string(),
                "sk-hermes".to_string()
            )
        );
    }

    #[test]
    fn resolve_credentials_codebuddy_trims_chat_completions() {
        let p = provider_with(json!({
            "id": "deepseek-chat",
            "url": "https://api.deepseek.com/v1/chat/completions/",
            "apiKey": "sk-codebuddy",
        }));
        assert_eq!(
            p.resolve_usage_credentials(&AppType::Codebuddy),
            (
                "https://api.deepseek.com/v1".to_string(),
                "sk-codebuddy".to_string()
            )
        );
    }

    #[test]
    fn resolve_credentials_openclaw_camel_case() {
        let p = provider_with(json!({
            "baseUrl": "https://api.deepseek.com",
            "apiKey": "sk-openclaw",
        }));
        assert_eq!(
            p.resolve_usage_credentials(&AppType::OpenClaw),
            (
                "https://api.deepseek.com".to_string(),
                "sk-openclaw".to_string()
            )
        );
    }

    #[test]
    fn resolve_credentials_pi_uses_native_model_level_base_url() {
        let p = provider_with(json!({
            "apiKey": "sk-pi",
            "models": [{
                "id": "model-a",
                "api": "openai-completions",
                "baseUrl": "https://api.example.com/v1/"
            }]
        }));
        assert_eq!(
            p.resolve_usage_credentials(&AppType::Pi),
            (
                "https://api.example.com/v1".to_string(),
                "sk-pi".to_string()
            )
        );
    }

    #[test]
    fn resolve_credentials_pi_never_sends_key_references_literally() {
        for reference in ["$CC_SWITCH_TEST_UNSET_8822", "!echo sk-from-command"] {
            let p = provider_with(json!({
                "baseUrl": "https://api.example.com/v1",
                "apiKey": reference,
            }));
            assert_eq!(p.resolve_usage_credentials(&AppType::Pi).1, "");
        }
    }

    #[test]
    fn resolve_credentials_opencode_options() {
        // OpenCode (OMO) nests creds under options.{baseURL,apiKey}; useOpencodeFormState
        // writes config.options.apiKey, so the stored provider keeps them there.
        let p = provider_with(json!({
            "npm": "@ai-sdk/openai-compatible",
            "options": {
                "baseURL": "https://api.deepseek.com/v1",
                "apiKey": "sk-opencode",
                "setCacheKey": true,
            }
        }));
        assert_eq!(
            p.resolve_usage_credentials(&AppType::OpenCode),
            (
                "https://api.deepseek.com/v1".to_string(),
                "sk-opencode".to_string()
            )
        );
    }

    #[test]
    fn resolve_credentials_claude_desktop_uses_env() {
        // ClaudeDesktop persists the Anthropic env shape (ClaudeDesktopProviderForm
        // reads env.ANTHROPIC_BASE_URL / ANTHROPIC_AUTH_TOKEN), so it resolves via
        // the default env branch — it is NOT unsupported.
        let p = provider_with(json!({
            "env": {
                "ANTHROPIC_BASE_URL": "https://api.deepseek.com/anthropic",
                "ANTHROPIC_AUTH_TOKEN": "sk-desktop",
            }
        }));
        assert_eq!(
            p.resolve_usage_credentials(&AppType::ClaudeDesktop),
            (
                "https://api.deepseek.com/anthropic".to_string(),
                "sk-desktop".to_string()
            )
        );
    }

    #[test]
    fn resolve_credentials_trims_trailing_slash_on_base_url() {
        let p = provider_with(json!({
            "env": {
                "ANTHROPIC_BASE_URL": "https://api.deepseek.com/anthropic/",
                "ANTHROPIC_AUTH_TOKEN": "sk-claude",
            }
        }));
        let (base_url, _) = p.resolve_usage_credentials(&AppType::Claude);
        assert_eq!(base_url, "https://api.deepseek.com/anthropic");
    }

    #[test]
    fn resolve_credentials_missing_fields_yield_empty() {
        let p = provider_with(json!({}));
        assert_eq!(
            p.resolve_usage_credentials(&AppType::Claude),
            (String::new(), String::new())
        );
    }
}
