//! 全局聚合模式（Aggregation / Stack）与跨应用供应商兼容层。
//!
//! 职责：
//! 1. 聚合页总览（`get_aggregation_overview`）：汇总所有统一供应商、各应用自有供应商以及各应用的兼容/接入状态；
//! 2. 跨应用兼容投影：把任意非官方供应商（通用供应商或任意应用下的供应商）转换为其他 14 个兼容应用所需的配置格式；
//! 3. 全局聚合开关（`set_global_aggregation_mode`）：统一控制 `enable_stack_mode`，开启时仅同步外部供应商配置而不自动接入 Claude Code / Codex 等应用（需手动开启应用接入）；关闭时自动把处于代理/Stack 模式的应用退回直连；
//! 4. 代理模式切换与成员管理：在聚合页直接控制支持本地代理的应用进入/退出聚合（Stack / Proxy）并刷新托盘。

use std::collections::{HashMap, HashSet};

use serde::Serialize;
use serde_json::{json, Value};

use crate::app_config::AppType;
use crate::codex_config::{is_anthropic_wire_api, is_chat_wire_api};
use crate::error::AppError;
use crate::provider::{
    ClaudeDesktopMode, ClaudeDesktopModelRoute, ClaudeStackModel, Provider, ProviderMeta,
    UniversalProvider, UniversalProviderApps,
};
use crate::services::ProviderService;
use crate::store::AppState;

/// 通用/聚合供应商生成的子条目 ID 前缀
const UNIVERSAL_PREFIX: &str = "universal-";
const AGG_SYNC_PREFIX: &str = "agg-";

/// 聚合页展示的单个应用内原生供应商（不含跨应用同步生成的子条目）。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AggregationAppProviderItem {
    pub app_type: String,
    pub provider: Provider,
    pub base_url: Option<String>,
    pub api_format: String,
    pub models: Vec<String>,
    pub is_official: bool,
    pub can_sync: bool,
    pub is_current_in_app: bool,
    pub in_stack: bool,
    /// 已同步兼容到哪些目标应用
    pub synced_apps: Vec<String>,
}

/// 聚合页展示的每个应用接入状态。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AggregationAppState {
    pub app_type: String,
    pub supports_local_proxy: bool,
    pub supports_stack_catalog: bool,
    pub additive: bool,
    /// `"direct" | "route" | "stack" | "additive" | "launch"`
    pub mode: String,
    pub attached: bool,
    pub route_provider_id: Option<String>,
    pub stack_member_count: usize,
    pub synced_provider_count: usize,
    pub assigned_provider_count: usize,
}

/// 聚合页总览数据。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AggregationOverview {
    pub enabled: bool,
    pub proxy_running: bool,
    pub proxy_address: String,
    pub proxy_port: u16,
    pub universal_providers: Vec<UniversalProvider>,
    pub app_providers: Vec<AggregationAppProviderItem>,
    pub app_states: Vec<AggregationAppState>,
}

/// 同步结果摘要。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncAllResult {
    pub synced_apps: Vec<String>,
    pub warnings: Vec<String>,
}

/// 跨应用兼容投影所需的标准化供应商描述。
#[derive(Debug, Clone)]
pub struct NormalizedProviderSpec {
    pub name: String,
    pub base_url: String,
    pub api_key: String,
    /// `"anthropic" | "openai_chat" | "openai_responses" | "gemini_native"`
    pub api_format: String,
    pub models: Vec<String>,
    pub website_url: Option<String>,
    pub notes: Option<String>,
    pub icon: Option<String>,
    pub icon_color: Option<String>,
    pub created_at: Option<i64>,
    pub sort_index: Option<usize>,
    pub reasoning_effort: Option<String>,
}

/// 从 `UniversalProvider` 推导标准协议格式。
pub fn infer_universal_api_format(u: &UniversalProvider) -> String {
    if let Some(fmt) = u
        .api_format
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return normalize_api_format(fmt);
    }
    let url_lower = u.base_url.to_ascii_lowercase();
    if url_lower.contains("generativelanguage.googleapis.com")
        || url_lower.contains("aistudio.google")
    {
        return "gemini_native".to_string();
    }
    if url_lower.contains("api.anthropic.com") || u.provider_type.eq_ignore_ascii_case("anthropic")
    {
        return "anthropic".to_string();
    }
    if u.provider_type.eq_ignore_ascii_case("openai_responses") {
        return "openai_responses".to_string();
    }
    "openai_chat".to_string()
}

fn normalize_api_format(raw: &str) -> String {
    match raw.trim().to_ascii_lowercase().as_str() {
        "anthropic" | "anthropic-messages" | "@ai-sdk/anthropic" => "anthropic".to_string(),
        "openai_responses" | "openai-responses" | "responses" | "codex_responses"
        | "@ai-sdk/openai" => "openai_responses".to_string(),
        "gemini_native" | "gemini" | "google-generative-ai" | "google-genai" | "@ai-sdk/google" => {
            "gemini_native".to_string()
        }
        _ => "openai_chat".to_string(),
    }
}

/// 从通用供应商构造标准描述。
pub fn spec_from_universal(u: &UniversalProvider) -> NormalizedProviderSpec {
    let api_format = infer_universal_api_format(u);
    let mut models = Vec::new();
    let mut push_unique = |candidate: Option<&str>| {
        if let Some(m) = candidate.map(str::trim).filter(|s| !s.is_empty()) {
            if !models.iter().any(|existing: &String| existing == m) {
                models.push(m.to_string());
            }
        }
    };

    match api_format.as_str() {
        "anthropic" => {
            push_unique(u.models.claude.as_ref().and_then(|c| c.model.as_deref()));
            push_unique(u.models.codex.as_ref().and_then(|c| c.model.as_deref()));
            push_unique(u.models.gemini.as_ref().and_then(|c| c.model.as_deref()));
        }
        "gemini_native" => {
            push_unique(u.models.gemini.as_ref().and_then(|c| c.model.as_deref()));
            push_unique(u.models.claude.as_ref().and_then(|c| c.model.as_deref()));
            push_unique(u.models.codex.as_ref().and_then(|c| c.model.as_deref()));
        }
        _ => {
            push_unique(u.models.codex.as_ref().and_then(|c| c.model.as_deref()));
            push_unique(u.models.claude.as_ref().and_then(|c| c.model.as_deref()));
            push_unique(u.models.gemini.as_ref().and_then(|c| c.model.as_deref()));
        }
    }
    for extra in &u.extra_models {
        push_unique(Some(extra));
    }
    if models.is_empty() {
        models.push(default_model_for_format(&api_format).to_string());
    }

    NormalizedProviderSpec {
        name: u.name.clone(),
        base_url: u.base_url.trim().trim_end_matches('/').to_string(),
        api_key: u.api_key.trim().to_string(),
        api_format,
        models,
        website_url: u.website_url.clone(),
        notes: u.notes.clone(),
        icon: u.icon.clone(),
        icon_color: u.icon_color.clone(),
        created_at: u.created_at,
        sort_index: u.sort_index,
        reasoning_effort: u
            .models
            .codex
            .as_ref()
            .and_then(|c| c.reasoning_effort.clone()),
    }
}

fn default_model_for_format(api_format: &str) -> &'static str {
    match api_format {
        "anthropic" => "claude-sonnet-4-20250514",
        "gemini_native" => "gemini-2.5-pro",
        "openai_responses" => "gpt-4o",
        _ => "gpt-4o",
    }
}

/// 判断一个供应商是否为官方/托管 OAuth 账号（不能直接作为普通第三方端点跨应用分发）。
pub fn is_official_provider(app: &AppType, provider: &Provider) -> bool {
    if provider.has_official_category() || provider.uses_managed_account_auth() {
        return true;
    }
    match app {
        AppType::Codex => crate::proxy::providers::is_codex_official_provider(provider),
        AppType::Agy => crate::services::provider::agy_direct::is_official(provider),
        AppType::Copilot => crate::services::provider::copilot_direct::is_official(provider),
        AppType::WorkBuddy => crate::workbuddy_config::is_official_provider(provider),
        AppType::Codebuddy => crate::codebuddy_config::is_official_provider(provider),
        AppType::Kimi => crate::kimi_config::is_official_provider(&provider.settings_config),
        _ => false,
    }
}

fn extract_header_api_key(settings: &Value) -> Option<String> {
    for ptr in ["/options/headers", "/headers"] {
        let Some(headers) = settings.pointer(ptr).and_then(Value::as_object) else {
            continue;
        };
        for (k, v) in headers {
            let Some(raw) = v.as_str().map(str::trim).filter(|s| !s.is_empty()) else {
                continue;
            };
            if k.eq_ignore_ascii_case("authorization") {
                let token = raw
                    .strip_prefix("Bearer ")
                    .or_else(|| raw.strip_prefix("bearer "))
                    .unwrap_or(raw)
                    .trim();
                if !token.is_empty() {
                    return Some(token.to_string());
                }
            } else if k.eq_ignore_ascii_case("x-api-key") {
                return Some(raw.to_string());
            }
        }
    }
    None
}

fn is_local_endpoint(base_url: &str) -> bool {
    let lower = base_url.trim().to_ascii_lowercase();
    lower.starts_with("http://localhost")
        || lower.starts_with("https://localhost")
        || lower.starts_with("http://127.0.0.1")
        || lower.starts_with("https://127.0.0.1")
        || lower.starts_with("http://[::1]")
        || lower.starts_with("http://0.0.0.0")
}

/// 从任意应用的 `Provider` 提取连接地址、Key、接口格式和模型列表。
pub fn inspect_app_provider(
    app: &AppType,
    provider: &Provider,
) -> (Option<String>, Option<String>, String, Vec<String>) {
    let settings = &provider.settings_config;
    let env = settings.get("env");

    // 复用 Provider::resolve_usage_credentials 覆盖全部应用的常规及兜底凭据字段
    let (resolved_url, resolved_key) = provider.resolve_usage_credentials(app);

    let mut api_key = Some(resolved_key.trim().to_string())
        .filter(|s| !s.is_empty())
        .or_else(|| {
            env.and_then(|e| {
                ["OPENAI_API_KEY", "API_KEY", "CLAUDE_CODE_OAUTH_TOKEN"]
                    .iter()
                    .find_map(|k| {
                        e.get(*k)
                            .and_then(Value::as_str)
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                    })
                    .map(str::to_string)
            })
        })
        .or_else(|| {
            ["apiKey", "api_key", "authToken", "token"]
                .iter()
                .find_map(|k| {
                    settings
                        .get(*k)
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                })
                .map(str::to_string)
        })
        .or_else(|| extract_header_api_key(settings))
        .or_else(|| {
            if matches!(app, AppType::Codex | AppType::GrokBuild) {
                let cfg = settings.get("config").and_then(Value::as_str);
                if let Some(cfg) = cfg {
                    if let Some(env_var) = extract_toml_string(cfg, "env_key") {
                        let env_var = env_var.trim();
                        if let Some(val) = settings
                            .get("auth")
                            .and_then(|a| a.get(env_var))
                            .and_then(Value::as_str)
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                        {
                            return Some(val.to_string());
                        }
                        if let Ok(val) = std::env::var(env_var) {
                            let trimmed = val.trim().to_string();
                            if !trimmed.is_empty() {
                                return Some(trimmed);
                            }
                        }
                    }
                    if let Ok(parsed) = toml::from_str::<toml::Value>(cfg) {
                        let no_auth = parsed
                            .get("requires_openai_auth")
                            .and_then(toml::Value::as_bool)
                            == Some(false)
                            || parsed
                                .get("model_providers")
                                .and_then(toml::Value::as_table)
                                .is_some_and(|t| {
                                    t.values().any(|p| {
                                        p.get("requires_openai_auth").and_then(toml::Value::as_bool)
                                            == Some(false)
                                    })
                                });
                        if no_auth {
                            return Some("local-no-key".to_string());
                        }
                    }
                }
                if let Some(auth_obj) = settings.get("auth").and_then(Value::as_object) {
                    for (k, v) in auth_obj {
                        if matches!(k.as_str(), "auth_mode" | "last_refresh") {
                            continue;
                        }
                        if let Some(val) = v.as_str().map(str::trim).filter(|s| !s.is_empty()) {
                            return Some(val.to_string());
                        }
                    }
                }
            }
            None
        });

    let mut base_url = Some(resolved_url.trim().trim_end_matches('/').to_string())
        .filter(|s| !s.is_empty())
        .or_else(|| {
            ["base_url", "baseURL", "baseUrl"]
                .iter()
                .find_map(|k| settings.get(*k).and_then(Value::as_str))
                .or_else(|| settings.pointer("/options/baseUrl").and_then(Value::as_str))
                .map(|s| s.trim().trim_end_matches('/').to_string())
                .filter(|s| !s.is_empty())
        });

    if base_url.is_none() && api_key.is_some() {
        base_url = match app {
            AppType::Claude | AppType::ClaudeDesktop => {
                Some("https://api.anthropic.com".to_string())
            }
            AppType::Codex => Some("https://api.openai.com/v1".to_string()),
            AppType::Gemini => Some("https://generativelanguage.googleapis.com".to_string()),
            _ => None,
        };
    }

    if api_key.is_none() && base_url.as_deref().is_some_and(is_local_endpoint) {
        api_key = Some("local-no-key".to_string());
    }

    let api_format = if is_official_provider(app, provider) {
        "official".to_string()
    } else if let Some(fmt) = provider
        .meta
        .as_ref()
        .and_then(|m| m.api_format.as_deref())
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        normalize_api_format(fmt)
    } else {
        match app {
            AppType::Claude | AppType::ClaudeDesktop => {
                crate::proxy::providers::get_claude_api_format(provider).to_string()
            }
            AppType::Codex | AppType::GrokBuild => {
                if let Some(cfg) = settings.get("config").and_then(Value::as_str) {
                    if let Some(wire) = extract_toml_string(cfg, "wire_api") {
                        if is_anthropic_wire_api(&wire) {
                            "anthropic".to_string()
                        } else if is_chat_wire_api(&wire) {
                            "openai_chat".to_string()
                        } else {
                            "openai_responses".to_string()
                        }
                    } else {
                        "openai_responses".to_string()
                    }
                } else {
                    "openai_responses".to_string()
                }
            }
            AppType::Gemini => "gemini_native".to_string(),
            AppType::Agy => {
                if crate::live::project::agy::row_wire_protocol(settings)
                    == crate::live::project::agy::WIRE_OPENAI
                {
                    "openai_chat".to_string()
                } else {
                    "gemini_native".to_string()
                }
            }
            AppType::OpenCode => settings
                .get("npm")
                .and_then(Value::as_str)
                .map(normalize_api_format)
                .unwrap_or_else(|| "openai_chat".to_string()),
            AppType::OpenClaw | AppType::Pi | AppType::Omp | AppType::Mcode | AppType::Dsh => {
                settings
                    .get("api")
                    .and_then(Value::as_str)
                    .map(normalize_api_format)
                    .unwrap_or_else(|| {
                        if matches!(app, AppType::Mcode) {
                            "anthropic".to_string()
                        } else {
                            "openai_chat".to_string()
                        }
                    })
            }
            AppType::Hermes => settings
                .get("api_mode")
                .and_then(Value::as_str)
                .map(normalize_api_format)
                .unwrap_or_else(|| "openai_chat".to_string()),
            AppType::Kimi => settings
                .pointer("/provider/type")
                .and_then(Value::as_str)
                .map(normalize_api_format)
                .unwrap_or_else(|| "openai_chat".to_string()),
            AppType::Copilot => settings
                .pointer("/provider/type")
                .and_then(Value::as_str)
                .map(normalize_api_format)
                .unwrap_or_else(|| "openai_chat".to_string()),
            AppType::WorkBuddy => settings
                .get("protocol")
                .and_then(Value::as_str)
                .map(normalize_api_format)
                .unwrap_or_else(|| "openai_chat".to_string()),
            AppType::Codebuddy => settings
                .get("api")
                .and_then(Value::as_str)
                .map(normalize_api_format)
                .unwrap_or_else(|| "openai_chat".to_string()),
            AppType::ZCode => settings
                .get("kind")
                .and_then(Value::as_str)
                .map(normalize_api_format)
                .unwrap_or_else(|| "openai_chat".to_string()),
        }
    };

    let models = extract_models_for_app(app, provider);
    (base_url, api_key, api_format, models)
}

fn extract_models_for_app(app: &AppType, provider: &Provider) -> Vec<String> {
    let mut out = Vec::new();
    let mut push = |m: &str| {
        let trimmed = m.trim();
        if !trimmed.is_empty() && !out.iter().any(|existing: &String| existing == trimmed) {
            out.push(trimmed.to_string());
        }
    };

    if let Some(stack_models) = provider
        .meta
        .as_ref()
        .and_then(|m| m.stack_models.as_deref())
    {
        for entry in stack_models {
            push(&entry.model);
        }
    }

    let settings = &provider.settings_config;
    match app {
        AppType::Claude | AppType::ClaudeDesktop => {
            if let Some(env) = settings.get("env") {
                for key in [
                    "ANTHROPIC_MODEL",
                    "ANTHROPIC_DEFAULT_SONNET_MODEL",
                    "ANTHROPIC_DEFAULT_OPUS_MODEL",
                    "ANTHROPIC_DEFAULT_HAIKU_MODEL",
                ] {
                    if let Some(val) = env.get(key).and_then(Value::as_str) {
                        push(val);
                    }
                }
            }
            if let Some(meta) = provider.meta.as_ref() {
                for route_entry in meta.claude_desktop_model_routes.values() {
                    push(&route_entry.model);
                }
            }
        }
        AppType::Codex => {
            if let Some(cfg) = settings.get("config").and_then(Value::as_str) {
                if let Some(model) = extract_toml_string(cfg, "model") {
                    push(&model);
                }
            }
            if let Some(catalog) = settings.get("modelCatalog") {
                let entries = catalog
                    .get("models")
                    .and_then(Value::as_array)
                    .or_else(|| catalog.as_array());
                if let Some(arr) = entries {
                    for entry in arr {
                        if let Some(m) = entry.get("model").and_then(Value::as_str) {
                            push(m);
                        }
                    }
                }
            }
        }
        AppType::GrokBuild => {
            if let Some(cfg) = settings.get("config").and_then(Value::as_str) {
                if let Some(model_cfg) = crate::grok_config::extract_model_config(cfg) {
                    push(&model_cfg.model);
                }
                if let Ok(parsed) = cfg.parse::<toml::Value>() {
                    if let Some(model_tables) = parsed.get("model").and_then(toml::Value::as_table)
                    {
                        for (key, table) in model_tables {
                            if let Some(m) = table.get("model").and_then(toml::Value::as_str) {
                                push(m);
                            } else {
                                push(key);
                            }
                        }
                    }
                }
            }
        }
        AppType::Gemini => {
            if let Some(model) = settings
                .pointer("/env/GEMINI_MODEL")
                .and_then(Value::as_str)
            {
                push(model);
            }
        }
        AppType::Agy => {
            if let Some(model) = settings
                .pointer("/gateway/defaultModel")
                .and_then(Value::as_str)
            {
                push(model);
            }
            if let Some(arr) = settings
                .pointer("/gateway/models")
                .and_then(Value::as_array)
            {
                for entry in arr {
                    if let Some(s) = entry.as_str() {
                        push(s);
                    }
                }
            }
            if let Some(model) = settings
                .pointer("/env/GEMINI_MODEL")
                .and_then(Value::as_str)
            {
                push(model);
            }
        }
        AppType::OpenCode | AppType::Mcode | AppType::Dsh | AppType::ZCode => {
            if let Some(map) = settings.get("models").and_then(Value::as_object) {
                for key in map.keys() {
                    push(key);
                }
            } else if let Some(arr) = settings.get("models").and_then(Value::as_array) {
                for entry in arr {
                    if let Some(id) = entry
                        .get("id")
                        .or_else(|| entry.get("model"))
                        .and_then(Value::as_str)
                    {
                        push(id);
                    } else if let Some(s) = entry.as_str() {
                        push(s);
                    }
                }
            }
        }
        AppType::Hermes => {
            if let Some(map) = settings.get("models").and_then(Value::as_object) {
                for key in map.keys() {
                    push(key);
                }
            } else if let Some(arr) = settings.get("models").and_then(Value::as_array) {
                for entry in arr {
                    if let Some(id) = entry
                        .get("id")
                        .or_else(|| entry.get("model"))
                        .and_then(Value::as_str)
                    {
                        push(id);
                    } else if let Some(s) = entry.as_str() {
                        push(s);
                    }
                }
            }
            if let Some(m) = settings.get("model").and_then(Value::as_str) {
                push(m);
            }
        }
        AppType::OpenClaw | AppType::Pi | AppType::Omp | AppType::Copilot | AppType::WorkBuddy => {
            if let Some(arr) = settings.get("models").and_then(Value::as_array) {
                for entry in arr {
                    if let Some(id) = entry
                        .get("id")
                        .or_else(|| entry.get("model"))
                        .and_then(Value::as_str)
                    {
                        push(id);
                    } else if let Some(s) = entry.as_str() {
                        push(s);
                    }
                }
            }
        }
        AppType::Codebuddy => {
            push(&provider.id);
        }
        AppType::Kimi => {
            if let Some(map) = settings.get("models").and_then(Value::as_object) {
                for val in map.values() {
                    if let Some(m) = val.get("model").and_then(Value::as_str) {
                        push(m);
                    }
                }
            }
        }
    }
    out
}

fn extract_toml_string(cfg: &str, key: &str) -> Option<String> {
    let parsed: toml::Value = toml::from_str(cfg).ok()?;
    if let Some(s) = parsed.get(key).and_then(toml::Value::as_str) {
        return Some(s.to_string());
    }
    if let Some(providers) = parsed
        .get("model_providers")
        .and_then(toml::Value::as_table)
    {
        for table in providers.values() {
            if let Some(s) = table.get(key).and_then(toml::Value::as_str) {
                return Some(s.to_string());
            }
        }
    }
    None
}

pub fn spec_from_app_provider(
    app: &AppType,
    provider: &Provider,
) -> Option<NormalizedProviderSpec> {
    if is_official_provider(app, provider) {
        return None;
    }
    let (base_url, api_key, api_format, mut models) = inspect_app_provider(app, provider);
    let base_url = base_url?;
    let api_key = api_key?;
    if models.is_empty() {
        models.push(default_model_for_format(&api_format).to_string());
    }
    Some(NormalizedProviderSpec {
        name: provider.name.clone(),
        base_url,
        api_key,
        api_format,
        models,
        website_url: provider.website_url.clone(),
        notes: provider.notes.clone(),
        icon: provider.icon.clone(),
        icon_color: provider.icon_color.clone(),
        created_at: provider.created_at,
        sort_index: provider.sort_index,
        reasoning_effort: None,
    })
}

/// 生成合法的小写连字符 ID（Dsh 要求：`[a-z0-9-]`，不含 `--`，首尾不为 `-`）。
fn sanitize_hyphen_id(raw: &str, fallback_prefix: &str) -> String {
    let mut out = String::new();
    for c in raw.chars() {
        let lower = c.to_ascii_lowercase();
        if lower.is_ascii_lowercase() || lower.is_ascii_digit() {
            out.push(lower);
        } else if !out.is_empty() && !out.ends_with('-') {
            out.push('-');
        }
    }
    let trimmed = out.trim_matches('-').to_string();
    if trimmed.is_empty() || trimmed == "deepseek-official" {
        format!("{fallback_prefix}-provider")
    } else {
        trimmed
    }
}

/// 生成合法的 `MCode` ID（`[a-zA-Z0-9_-]`）。
fn sanitize_alnum_id(raw: &str) -> String {
    let mut out: String = raw
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '-' | '_') {
                c
            } else {
                '-'
            }
        })
        .collect();
    if out.is_empty() {
        out = "agg-provider".to_string();
    }
    out
}

/// 生成合法的 `Copilot` ID（不含 `/`，空白或控制字符，最多 64 字符）。
fn sanitize_copilot_id(raw: &str) -> String {
    let out: String = raw
        .chars()
        .filter(|c| *c != '/' && !c.is_whitespace() && !c.is_control())
        .take(64)
        .collect();
    if out.is_empty() {
        "agg-provider".to_string()
    } else {
        out
    }
}

fn ensure_v1_url(base_url: &str) -> String {
    crate::provider::normalize_openai_base_url(base_url)
}

fn ensure_chat_completions_url(base_url: &str) -> String {
    let base = ensure_v1_url(base_url);
    if base.ends_with("/chat/completions") {
        base
    } else {
        format!("{base}/chat/completions")
    }
}

/// 生成目标应用可直接使用、可通过 `ProviderService::validate_provider_settings` 的 `Provider`。
pub fn build_compatible_provider(
    spec: &NormalizedProviderSpec,
    target_app: &AppType,
    target_id_seed: &str,
) -> Option<Provider> {
    let primary_model = spec
        .models
        .first()
        .cloned()
        .unwrap_or_else(|| default_model_for_format(&spec.api_format).to_string());
    let all_models: Vec<String> = if spec.models.is_empty() {
        vec![primary_model.clone()]
    } else {
        spec.models.clone()
    };

    let stack_models: Vec<ClaudeStackModel> = all_models
        .iter()
        .map(|m| ClaudeStackModel {
            model: m.clone(),
            display_name: None,
            one_m: false,
        })
        .collect();

    match target_app {
        AppType::Claude => {
            let claude_base = crate::provider::normalize_anthropic_base_url(&spec.base_url, false);
            let settings_config = json!({
                "env": {
                    "ANTHROPIC_BASE_URL": claude_base,
                    "ANTHROPIC_AUTH_TOKEN": spec.api_key,
                    "ANTHROPIC_MODEL": primary_model,
                    "ANTHROPIC_DEFAULT_HAIKU_MODEL": primary_model,
                    "ANTHROPIC_DEFAULT_SONNET_MODEL": primary_model,
                    "ANTHROPIC_DEFAULT_OPUS_MODEL": primary_model,
                }
            });
            let meta = Some(ProviderMeta {
                api_format: Some("anthropic".to_string()),
                stack_models: Some(stack_models),
                ..Default::default()
            });
            Some(make_provider(
                target_id_seed.to_string(),
                spec,
                settings_config,
                meta,
            ))
        }
        AppType::ClaudeDesktop => {
            let claude_base = crate::provider::normalize_anthropic_base_url(&spec.base_url, false);
            let settings_config = json!({
                "env": {
                    "ANTHROPIC_BASE_URL": claude_base,
                    "ANTHROPIC_AUTH_TOKEN": spec.api_key,
                    "ANTHROPIC_MODEL": primary_model,
                    "ANTHROPIC_DEFAULT_HAIKU_MODEL": primary_model,
                    "ANTHROPIC_DEFAULT_SONNET_MODEL": primary_model,
                    "ANTHROPIC_DEFAULT_OPUS_MODEL": primary_model,
                }
            });
            let mut routes = HashMap::new();
            for m in &all_models {
                if crate::claude_desktop_config::is_claude_safe_model_id(m) {
                    routes.insert(
                        m.clone(),
                        ClaudeDesktopModelRoute {
                            model: m.clone(),
                            label_override: None,
                            supports_1m: None,
                        },
                    );
                }
            }
            let meta = Some(ProviderMeta {
                api_format: Some("anthropic".to_string()),
                claude_desktop_mode: Some(ClaudeDesktopMode::Direct),
                claude_desktop_model_routes: routes,
                stack_models: Some(stack_models),
                ..Default::default()
            });
            Some(make_provider(
                target_id_seed.to_string(),
                spec,
                settings_config,
                meta,
            ))
        }
        AppType::Codex => {
            let wire_api = "responses";
            let codex_base = ensure_v1_url(&spec.base_url);
            let effort = spec.reasoning_effort.as_deref().unwrap_or("high");
            let config_toml = format!(
                "model_provider = \"custom\"\nmodel = \"{primary_model}\"\nmodel_reasoning_effort = \"{effort}\"\n\n[model_providers.custom]\nname = \"CCSwitchAgg\"\nbase_url = \"{codex_base}\"\nwire_api = \"{wire_api}\"\nrequires_openai_auth = true"
            );
            let mut settings_map = serde_json::Map::new();
            settings_map.insert(
                "auth".to_string(),
                json!({
                    "OPENAI_API_KEY": spec.api_key
                }),
            );
            settings_map.insert("config".to_string(), json!(config_toml));
            if all_models.len() > 1 {
                if let Some(catalog) = crate::provider::build_codex_model_catalog(None, &all_models)
                {
                    settings_map.insert("modelCatalog".to_string(), catalog);
                }
            }
            let settings_config = serde_json::Value::Object(settings_map);
            let meta = Some(ProviderMeta {
                api_format: Some("openai_responses".to_string()),
                ..Default::default()
            });
            Some(make_provider(
                target_id_seed.to_string(),
                spec,
                settings_config,
                meta,
            ))
        }
        AppType::GrokBuild => {
            let api_backend = crate::grok_config::DEFAULT_API_BACKEND;
            let grok_base = ensure_v1_url(&spec.base_url);
            let model_toml = toml::Value::String(primary_model.clone()).to_string();
            let base_toml = toml::Value::String(grok_base).to_string();
            let name_toml = toml::Value::String(spec.name.clone()).to_string();
            let key_toml = toml::Value::String(spec.api_key.clone()).to_string();
            let mut config_toml = format!("[models]\ndefault = {model_toml}\n");
            for m in &all_models {
                let entry_toml = toml::Value::String(m.clone()).to_string();
                config_toml.push_str(&format!(
                    "\n[model.{entry_toml}]\nmodel = {entry_toml}\nbase_url = {base_toml}\nname = {name_toml}\napi_key = {key_toml}\napi_backend = \"{api_backend}\"\ncontext_window = {}\n",
                    crate::grok_config::DEFAULT_CONTEXT_WINDOW,
                ));
            }
            let settings_config = json!({
                "config": config_toml
            });
            let meta = Some(ProviderMeta {
                api_format: Some("openai_responses".to_string()),
                ..Default::default()
            });
            Some(make_provider(
                target_id_seed.to_string(),
                spec,
                settings_config,
                meta,
            ))
        }
        AppType::Gemini => {
            let gemini_base = crate::provider::normalize_gemini_base_url(&spec.base_url);
            let settings_config = json!({
                "env": {
                    "GOOGLE_GEMINI_BASE_URL": gemini_base,
                    "GEMINI_API_KEY": spec.api_key,
                    "GEMINI_MODEL": primary_model,
                }
            });
            let meta = Some(ProviderMeta {
                api_format: Some("gemini_native".to_string()),
                ..Default::default()
            });
            Some(make_provider(
                target_id_seed.to_string(),
                spec,
                settings_config,
                meta,
            ))
        }
        AppType::OpenCode => {
            let npm = match spec.api_format.as_str() {
                "anthropic" => "@ai-sdk/anthropic",
                "openai_responses" => "@ai-sdk/openai",
                "gemini_native" => "@ai-sdk/google",
                _ => "@ai-sdk/openai-compatible",
            };
            let mut models_map = serde_json::Map::new();
            for m in &all_models {
                models_map.insert(m.clone(), json!({ "name": m }));
            }
            let base = if matches!(spec.api_format.as_str(), "openai_chat" | "openai_responses") {
                ensure_v1_url(&spec.base_url)
            } else {
                spec.base_url.clone()
            };
            let settings_config = json!({
                "npm": npm,
                "name": spec.name,
                "options": {
                    "baseURL": base,
                    "apiKey": spec.api_key,
                },
                "models": models_map
            });
            Some(make_provider(
                sanitize_alnum_id(target_id_seed),
                spec,
                settings_config,
                None,
            ))
        }
        AppType::OpenClaw => {
            let api = match spec.api_format.as_str() {
                "anthropic" => "anthropic-messages",
                "openai_responses" => "openai-responses",
                "gemini_native" => "google-generative-ai",
                _ => "openai-completions",
            };
            let base = if matches!(spec.api_format.as_str(), "openai_chat" | "openai_responses") {
                ensure_v1_url(&spec.base_url)
            } else {
                spec.base_url.clone()
            };
            let models_arr: Vec<Value> = all_models
                .iter()
                .map(|m| json!({ "id": m, "name": m }))
                .collect();
            let settings_config = json!({
                "baseUrl": base,
                "apiKey": spec.api_key,
                "api": api,
                "models": models_arr
            });
            Some(make_provider(
                sanitize_alnum_id(target_id_seed),
                spec,
                settings_config,
                None,
            ))
        }
        AppType::Hermes => {
            let api_mode = match spec.api_format.as_str() {
                "anthropic" => "anthropic_messages",
                "openai_responses" => "codex_responses",
                _ => "chat_completions",
            };
            let base = if matches!(spec.api_format.as_str(), "openai_chat" | "openai_responses") {
                ensure_v1_url(&spec.base_url)
            } else {
                spec.base_url.clone()
            };
            let mut models_map = serde_json::Map::new();
            for m in &all_models {
                models_map.insert(m.clone(), json!({}));
            }
            let settings_config = json!({
                "name": spec.name,
                "base_url": base,
                "api_key": spec.api_key,
                "api_mode": api_mode,
                "models": models_map
            });
            Some(make_provider(
                sanitize_alnum_id(target_id_seed),
                spec,
                settings_config,
                None,
            ))
        }
        AppType::Pi | AppType::Omp => {
            let api = match spec.api_format.as_str() {
                "anthropic" => "anthropic-messages",
                "openai_responses" => "openai-responses",
                "gemini_native" => "google-generative-ai",
                _ => "openai-completions",
            };
            let base = if matches!(spec.api_format.as_str(), "openai_chat" | "openai_responses") {
                ensure_v1_url(&spec.base_url)
            } else {
                spec.base_url.clone()
            };
            let models_arr: Vec<Value> = all_models
                .iter()
                .map(|m| json!({ "id": m, "name": m }))
                .collect();
            let settings_config = json!({
                "baseUrl": base,
                "apiKey": spec.api_key,
                "api": api,
                "models": models_arr
            });
            Some(make_provider(
                sanitize_alnum_id(target_id_seed),
                spec,
                settings_config,
                None,
            ))
        }
        AppType::Mcode => {
            let api = match spec.api_format.as_str() {
                "anthropic" => "anthropic-messages",
                "openai_responses" => "openai-responses",
                _ => "openai-completions",
            };
            let base = if matches!(spec.api_format.as_str(), "openai_chat" | "openai_responses") {
                ensure_v1_url(&spec.base_url)
            } else {
                spec.base_url.clone()
            };
            let mut models_map = serde_json::Map::new();
            for m in &all_models {
                models_map.insert(m.clone(), json!({ "name": m }));
            }
            let settings_config = json!({
                "api": api,
                "options": {
                    "baseURL": base,
                    "apiKey": spec.api_key,
                },
                "models": models_map
            });
            Some(make_provider(
                sanitize_alnum_id(target_id_seed),
                spec,
                settings_config,
                None,
            ))
        }
        AppType::Kimi => {
            let id = sanitize_hyphen_id(target_id_seed, "agg-kimi");
            let provider_type = match spec.api_format.as_str() {
                "anthropic" => "anthropic",
                "openai_responses" => "openai_responses",
                "gemini_native" => "google-genai",
                _ => "openai",
            };
            let base = if matches!(spec.api_format.as_str(), "openai_chat" | "openai_responses") {
                ensure_v1_url(&spec.base_url)
            } else {
                spec.base_url.clone()
            };
            let mut models_map = serde_json::Map::new();
            for m in &all_models {
                models_map.insert(
                    format!("{id}/{m}"),
                    json!({
                        "provider": id,
                        "model": m,
                        "max_context_size": 128000,
                    }),
                );
            }
            let settings_config = json!({
                "provider": {
                    "type": provider_type,
                    "base_url": base,
                    "api_key": spec.api_key,
                },
                "models": models_map
            });
            Some(make_provider(id, spec, settings_config, None))
        }
        AppType::Dsh => {
            let id = sanitize_hyphen_id(target_id_seed, "agg-dsh");
            let api = match spec.api_format.as_str() {
                "anthropic" => "anthropic-messages",
                "openai_responses" => "openai-responses",
                _ => "openai-completions",
            };
            let base = if matches!(spec.api_format.as_str(), "openai_chat" | "openai_responses") {
                ensure_v1_url(&spec.base_url)
            } else {
                spec.base_url.clone()
            };
            let mut models_map = serde_json::Map::new();
            for m in &all_models {
                models_map.insert(m.clone(), json!({ "name": m }));
            }
            let settings_config = json!({
                "api": api,
                "options": {
                    "baseURL": base,
                    "apiKey": spec.api_key,
                },
                "models": models_map
            });
            Some(make_provider(id, spec, settings_config, None))
        }
        AppType::Copilot => {
            let id = sanitize_copilot_id(target_id_seed);
            let provider_type = match spec.api_format.as_str() {
                "anthropic" => "anthropic",
                _ => "openai",
            };
            let models_arr: Vec<Value> = all_models
                .iter()
                .map(|m| json!({ "id": m, "name": m }))
                .collect();
            let settings_config = json!({
                "provider": {
                    "type": provider_type,
                    "baseUrl": spec.base_url,
                    "apiKey": spec.api_key,
                },
                "models": models_arr
            });
            Some(make_provider(id, spec, settings_config, None))
        }
        AppType::WorkBuddy => {
            let protocol = match spec.api_format.as_str() {
                "anthropic" => "anthropic",
                _ => "openai",
            };
            let models_arr: Vec<Value> = all_models
                .iter()
                .map(|m| {
                    json!({
                        "id": m,
                        "name": m,
                        "url": spec.base_url,
                        "apiKey": spec.api_key,
                        "protocol": protocol,
                    })
                })
                .collect();
            let settings_config = json!({
                "url": spec.base_url,
                "apiKey": spec.api_key,
                "protocol": protocol,
                "models": models_arr
            });
            Some(make_provider(
                sanitize_alnum_id(target_id_seed),
                spec,
                settings_config,
                None,
            ))
        }
        AppType::Agy => {
            let wire_protocol = if spec.api_format == "gemini_native" {
                crate::live::project::agy::WIRE_GENAI
            } else {
                crate::live::project::agy::WIRE_OPENAI
            };
            let stripped = spec
                .base_url
                .trim()
                .trim_end_matches('/')
                .strip_suffix("/anthropic")
                .unwrap_or(spec.base_url.trim().trim_end_matches('/'));
            let agy_base = crate::live::project::agy::gateway_url(stripped);
            let settings_config = json!({
                "env": {
                    "GEMINI_API_KEY": spec.api_key,
                    "GOOGLE_GEMINI_BASE_URL": agy_base,
                    "GEMINI_MODEL": primary_model,
                },
                "gateway": {
                    "wireProtocol": wire_protocol,
                    "models": all_models,
                    "defaultModel": primary_model,
                }
            });
            let api_format = if wire_protocol == crate::live::project::agy::WIRE_OPENAI {
                "openai_chat"
            } else {
                "gemini_native"
            };
            let meta = Some(ProviderMeta {
                api_format: Some(api_format.to_string()),
                ..Default::default()
            });
            Some(make_provider(
                target_id_seed.to_string(),
                spec,
                settings_config,
                meta,
            ))
        }
        AppType::Codebuddy => {
            let id = sanitize_alnum_id(target_id_seed);
            let chat_url = ensure_chat_completions_url(&spec.base_url);
            let settings_config = json!({
                "name": primary_model,
                "vendor": spec.name,
                "url": chat_url,
                "apiKey": spec.api_key,
                "maxInputTokens": 128000,
                "maxOutputTokens": 8192,
                "supportsToolCall": true,
            });
            Some(make_provider(id, spec, settings_config, None))
        }
        AppType::ZCode => {
            let id = sanitize_alnum_id(target_id_seed);
            let kind = match spec.api_format.as_str() {
                "anthropic" => "anthropic",
                "openai_responses" => "openai",
                _ => "openai-compatible",
            };
            let base = if kind == "anthropic" {
                crate::provider::normalize_anthropic_base_url(&spec.base_url, false)
            } else {
                ensure_v1_url(&spec.base_url)
            };
            let mut models_map = serde_json::Map::new();
            for m in &all_models {
                models_map.insert(m.clone(), json!({ "name": m }));
            }
            let settings_config = json!({
                "name": spec.name,
                "kind": kind,
                "enabled": true,
                "source": "custom",
                "options": {
                    "baseURL": base,
                    "apiKey": spec.api_key,
                },
                "models": models_map,
            });
            Some(make_provider(id, spec, settings_config, None))
        }
    }
}

fn make_provider(
    id: String,
    spec: &NormalizedProviderSpec,
    settings_config: Value,
    meta: Option<ProviderMeta>,
) -> Provider {
    Provider {
        id,
        name: spec.name.clone(),
        settings_config,
        website_url: spec.website_url.clone(),
        category: Some("aggregator".to_string()),
        created_at: spec.created_at,
        sort_index: spec.sort_index,
        notes: spec.notes.clone(),
        meta,
        icon: spec.icon.clone(),
        icon_color: spec.icon_color.clone(),
        in_failover_queue: false,
    }
}

fn is_generated_sync_id(id: &str) -> bool {
    id.starts_with(UNIVERSAL_PREFIX) || id.starts_with(AGG_SYNC_PREFIX)
}

pub fn synced_child_id_for_universal(app: &AppType, universal_id: &str) -> String {
    let raw = format!("{UNIVERSAL_PREFIX}{}-{universal_id}", app.as_str());
    match app {
        AppType::Dsh | AppType::Kimi => sanitize_hyphen_id(&raw, "agg"),
        AppType::Copilot => sanitize_copilot_id(&raw),
        AppType::OpenCode
        | AppType::OpenClaw
        | AppType::Hermes
        | AppType::Pi
        | AppType::Omp
        | AppType::Mcode
        | AppType::WorkBuddy
        | AppType::Codebuddy
        | AppType::ZCode => sanitize_alnum_id(&raw),
        _ => raw,
    }
}

fn synced_child_id_for_app_provider(
    target_app: &AppType,
    source_app: &AppType,
    source_id: &str,
) -> String {
    let raw = format!(
        "{AGG_SYNC_PREFIX}{}-{}-{source_id}",
        target_app.as_str(),
        source_app.as_str()
    );
    match target_app {
        AppType::Dsh | AppType::Kimi => sanitize_hyphen_id(&raw, "agg"),
        AppType::Copilot => sanitize_copilot_id(&raw),
        AppType::OpenCode
        | AppType::OpenClaw
        | AppType::Hermes
        | AppType::Pi
        | AppType::Omp
        | AppType::Mcode
        | AppType::WorkBuddy
        | AppType::Codebuddy
        | AppType::ZCode => sanitize_alnum_id(&raw),
        _ => raw,
    }
}

/// 读取当前在「应用」页开启显示的应用配置。
pub fn current_visible_apps() -> crate::settings::VisibleApps {
    crate::settings::get_settings()
        .visible_apps
        .unwrap_or_default()
}

/// 将通用供应商的应用开关屏蔽掉未在「应用」页开启显示的应用（即不配置也不显示）。
pub fn mask_universal_apps_to_visible(
    apps: &mut UniversalProviderApps,
    visible: &crate::settings::VisibleApps,
) {
    for app in UniversalProviderApps::COMPATIBLE_APPS {
        if !visible.is_visible(&app) {
            apps.set_enabled_for(&app, false);
        }
    }
}

/// 获取聚合页总览（全部通用供应商、已开启显示的各应用原生供应商及应用状态）。
pub async fn get_aggregation_overview(state: &AppState) -> Result<AggregationOverview, String> {
    let settings = crate::settings::get_settings();
    let visible_apps = settings.visible_apps.unwrap_or_default();
    let proxy_status = state.proxy_service.get_status().await?;

    let state_clone = state.clone();
    tauri::async_runtime::spawn_blocking(move || {
        build_aggregation_overview_sync(
            &state_clone,
            settings.enable_stack_mode,
            proxy_status,
            &visible_apps,
        )
    })
    .await
    .map_err(|e| format!("读取聚合总览失败: {e}"))?
}

fn build_aggregation_overview_sync(
    state: &AppState,
    enabled: bool,
    proxy_status: crate::proxy::types::ProxyStatus,
    visible_apps: &crate::settings::VisibleApps,
) -> Result<AggregationOverview, String> {
    let universal_map = state
        .db
        .get_all_universal_providers()
        .map_err(|e| e.to_string())?;
    let mut universal_providers: Vec<UniversalProvider> = universal_map.into_values().collect();
    universal_providers.sort_by(|a, b| {
        a.sort_index
            .unwrap_or(usize::MAX)
            .cmp(&b.sort_index.unwrap_or(usize::MAX))
            .then_with(|| a.created_at.unwrap_or(0).cmp(&b.created_at.unwrap_or(0)))
            .then_with(|| a.id.cmp(&b.id))
    });

    let store = crate::live::engine::DeviceStore::for_device();

    // 预加载全部应用的供应商，便于统计 synced_apps
    let mut all_by_app: HashMap<String, indexmap::IndexMap<String, Provider>> = HashMap::new();
    let mut current_by_app: HashMap<String, Option<String>> = HashMap::new();
    let mut stack_members_by_app: HashMap<String, HashSet<String>> = HashMap::new();

    for app in AppType::all() {
        let providers = state
            .db
            .get_all_providers(&app)
            .map_err(|e| e.to_string())?;
        let current_id = crate::mode::current::provider_for(
            &state.db,
            &app,
            crate::mode::current::Purpose::InUse,
        )
        .unwrap_or(None);
        let stack_set: HashSet<String> = if app.spec().stack {
            crate::mode::state::stack(&store, app.as_str())
                .map(|s| s.members.into_iter().collect())
                .unwrap_or_default()
        } else {
            HashSet::new()
        };

        all_by_app.insert(app.as_str().to_string(), providers);
        current_by_app.insert(app.as_str().to_string(), current_id);
        stack_members_by_app.insert(app.as_str().to_string(), stack_set);
    }

    let mut app_providers = Vec::new();
    for app in AppType::all() {
        if !visible_apps.is_visible(&app) {
            continue;
        }
        let app_key = app.as_str();
        let Some(providers) = all_by_app.get(app_key) else {
            continue;
        };
        let current_id = current_by_app.get(app_key).and_then(|v| v.as_deref());
        let stack_set = stack_members_by_app.get(app_key);

        for (id, provider) in providers {
            if is_generated_sync_id(id) {
                continue;
            }
            let official = is_official_provider(&app, provider);
            // 官方登录归属各应用内部直连页，不混入聚合外部供应商列表
            if official {
                continue;
            }
            let (base_url, api_key, api_format, models) = inspect_app_provider(&app, provider);
            // 自动导入的裸默认客户端设置（如仅含 DISABLE_AUTOUPDATER 的 Claude settings.json）既无端点也无密钥，不应视为外部供应商
            if base_url.is_none() && api_key.is_none() {
                continue;
            }
            let can_sync = base_url.is_some() && api_key.is_some();
            let mut synced_apps = Vec::new();
            for target in UniversalProviderApps::COMPATIBLE_APPS {
                if !visible_apps.is_visible(&target) {
                    continue;
                }
                if target == app {
                    synced_apps.push(target.as_str().to_string());
                    continue;
                }
                let expected_id = synced_child_id_for_app_provider(&target, &app, id);
                if all_by_app
                    .get(target.as_str())
                    .is_some_and(|map| map.contains_key(&expected_id))
                {
                    synced_apps.push(target.as_str().to_string());
                }
            }

            app_providers.push(AggregationAppProviderItem {
                app_type: app_key.to_string(),
                provider: provider.clone(),
                base_url,
                api_format,
                models,
                is_official: false,
                can_sync,
                is_current_in_app: current_id == Some(id.as_str()),
                in_stack: stack_set.is_some_and(|set| set.contains(id)),
                synced_apps,
            });
        }
    }

    let mut app_states = Vec::new();
    for app in UniversalProviderApps::COMPATIBLE_APPS {
        if !visible_apps.is_visible(&app) {
            continue;
        }
        let spec = app.spec();
        let app_key = app.as_str();
        let synced_count = all_by_app
            .get(app_key)
            .map(|map| map.keys().filter(|id| is_generated_sync_id(id)).count())
            .unwrap_or(0);
        let assigned_count = all_by_app
            .get(app_key)
            .map(|map| {
                map.iter()
                    .filter(|(id, p)| is_routable_external_provider(&app, id, p))
                    .count()
            })
            .unwrap_or(0);
        let stack_count = stack_members_by_app
            .get(app_key)
            .map(|s| s.len())
            .unwrap_or(0);

        let (mode, attached, route_provider_id) = if spec.route_mode {
            let mode_state = crate::mode::current::mode_state(&app);
            let stack_enabled = spec.stack
                && crate::mode::state::stack(&store, app_key)
                    .map(|s| s.enabled)
                    .unwrap_or(false);
            let mode_str = if !mode_state.is_proxy() {
                "direct"
            } else if stack_enabled {
                "stack"
            } else {
                "route"
            };
            (
                mode_str.to_string(),
                mode_state.attached,
                mode_state.proxy_route,
            )
        } else if spec.additive {
            ("additive".to_string(), enabled && assigned_count > 0, None)
        } else {
            ("launch".to_string(), false, None)
        };

        app_states.push(AggregationAppState {
            app_type: app_key.to_string(),
            supports_local_proxy: spec.route_mode,
            supports_stack_catalog: spec.stack,
            additive: spec.additive,
            mode,
            attached,
            route_provider_id,
            stack_member_count: stack_count,
            synced_provider_count: synced_count,
            assigned_provider_count: assigned_count,
        });
    }

    Ok(AggregationOverview {
        enabled,
        proxy_running: proxy_status.running,
        proxy_address: proxy_status.address,
        proxy_port: proxy_status.port,
        universal_providers,
        app_providers,
        app_states,
    })
}

/// 切换全局聚合模式开关（持久化 `enable_stack_mode`；开启时仅按各供应商指定的应用同步配置，不自动接入任何应用；关闭时让已接入的应用退回直连）。
pub async fn set_global_aggregation_mode(
    state: &AppState,
    app_handle: &tauri::AppHandle,
    enabled: bool,
) -> Result<AggregationOverview, String> {
    let overview = set_global_aggregation_mode_inner(state, enabled).await?;
    crate::tray::refresh_tray_menu(app_handle);
    Ok(overview)
}

async fn set_global_aggregation_mode_inner(
    state: &AppState,
    enabled: bool,
) -> Result<AggregationOverview, String> {
    if enabled && !state.proxy_service.is_running().await {
        state.proxy_service.start().await?;
    }

    let mut settings = crate::settings::get_settings();
    settings.enable_stack_mode = enabled;
    crate::settings::update_settings(settings).map_err(|e| e.to_string())?;

    if !enabled {
        // 退出全部处于代理（Stack 或 Route）模式的应用，恢复直连官方登录
        for app in AppType::all() {
            if app.spec().route_mode && crate::mode::current::is_proxy(&app) {
                let _ = crate::mode::controller::exit(state, &app).await;
            }
        }
        // 若已无任何应用处于代理模式，同步停止聚合/本地代理服务
        if !crate::mode::current::any_proxy() && state.proxy_service.is_running().await {
            let _ = state.proxy_service.stop().await;
        }
    } else {
        // 开启全局聚合模式时仅同步各通用供应商勾选的目标应用配置；
        // Claude Code / Codex 等本地代理应用的接入由用户手动开关，不自动接管。
        let _ = sync_all_universal_providers_inner(state).await;
    }

    get_aggregation_overview(state).await
}

/// 同步单个 `UniversalProvider` 到全部启用的可见兼容应用（含代理类与累加式应用）。
pub async fn sync_universal_to_compatible_apps(
    state: &AppState,
    universal: &UniversalProvider,
) -> Result<SyncAllResult, String> {
    let visible_apps = current_visible_apps();
    let spec = spec_from_universal(universal);
    let mut synced_apps = Vec::new();
    let mut warnings = Vec::new();

    for target_app in UniversalProviderApps::COMPATIBLE_APPS {
        if !visible_apps.is_visible(&target_app) {
            continue;
        }
        if !universal.apps.is_enabled_for(&target_app) {
            let child_id = synced_child_id_for_universal(&target_app, &universal.id);
            let _ = remove_synced_child_for_app(state, &target_app, &child_id).await;
            let legacy_id = format!("universal-{}", universal.id);
            if legacy_id != child_id {
                let _ = remove_synced_child_for_app(state, &target_app, &legacy_id).await;
            }
            continue;
        }

        let child_id = synced_child_id_for_universal(&target_app, &universal.id);
        // 对 Claude/Codex/Gemini 保持 `universal-<app>-<id>` 向后兼容命名并优先调用原有构造方法
        let mut candidate = if target_app == AppType::Claude {
            universal.to_claude_provider()
        } else if target_app == AppType::Codex {
            universal.to_codex_provider()
        } else if target_app == AppType::Gemini {
            universal.to_gemini_provider()
        } else {
            build_compatible_provider(&spec, &target_app, &child_id)
        };

        let Some(mut provider) = candidate.take() else {
            continue;
        };

        if target_app.spec().route_mode {
            let p_meta = provider.meta.get_or_insert_with(Default::default);
            if p_meta.api_format.is_none() {
                p_meta.api_format = match target_app {
                    AppType::Claude | AppType::ClaudeDesktop => Some("anthropic".to_string()),
                    AppType::Codex | AppType::GrokBuild => Some("openai_responses".to_string()),
                    AppType::Gemini => Some("gemini_native".to_string()),
                    _ => None,
                };
            }
            if let Some(u_meta) = universal.meta.as_ref() {
                if target_app != AppType::ClaudeDesktop && p_meta.is_full_url.is_none() {
                    p_meta.is_full_url = u_meta.is_full_url;
                }
                if p_meta.api_key_field.is_none() {
                    p_meta.api_key_field = u_meta.api_key_field.clone();
                }
                if p_meta.custom_user_agent.is_none() {
                    p_meta.custom_user_agent = u_meta.custom_user_agent.clone();
                }
            }
        }

        match save_synced_provider_for_app(state, &target_app, provider).await {
            Ok(warn) => {
                synced_apps.push(target_app.as_str().to_string());
                if let Some(w) = warn {
                    warnings.push(w);
                }
            }
            Err(e) => warnings.push(format!("{}: {e}", target_app.as_str())),
        }
    }

    if crate::settings::get_settings().enable_stack_mode {
        warnings.extend(reconcile_attached_aggregation_apps(state).await);
    }

    Ok(SyncAllResult {
        synced_apps,
        warnings,
    })
}

async fn sync_all_universal_providers_inner(state: &AppState) -> Result<SyncAllResult, String> {
    let universal_map = state
        .db
        .get_all_universal_providers()
        .map_err(|e| e.to_string())?;
    let mut all_synced = HashSet::new();
    let mut all_warnings = Vec::new();
    for provider in universal_map.values() {
        let res = sync_universal_to_compatible_apps(state, provider).await?;
        all_synced.extend(res.synced_apps);
        all_warnings.extend(res.warnings);
    }
    Ok(SyncAllResult {
        synced_apps: all_synced.into_iter().collect(),
        warnings: all_warnings,
    })
}

/// 将任意来源的外部供应商（`source_app == None` 为通用供应商，否则为某应用遗留的外部供应商）
/// 精确分配给指定的一组目标应用（未选中的应用会被自动移除其同步子配置）。
pub async fn set_provider_target_apps(
    state: &AppState,
    app_handle: &tauri::AppHandle,
    source_app: Option<AppType>,
    provider_id: &str,
    target_apps: Vec<AppType>,
) -> Result<SyncAllResult, String> {
    let visible_apps = current_visible_apps();
    let target_set: HashSet<AppType> = target_apps
        .into_iter()
        .filter(|app| {
            visible_apps.is_visible(app) && UniversalProviderApps::COMPATIBLE_APPS.contains(app)
        })
        .collect();

    let mut result = match source_app {
        None => {
            let mut universal = state
                .db
                .get_universal_provider(provider_id)
                .map_err(|e| e.to_string())?
                .ok_or_else(|| format!("外部供应商不存在: {provider_id}"))?;
            let mut next_apps = UniversalProviderApps::default();
            for app in &target_set {
                next_apps.set_enabled_for(app, true);
            }
            universal.apps = next_apps;
            state
                .db
                .save_universal_provider(&universal)
                .map_err(|e| e.to_string())?;
            sync_universal_to_compatible_apps(state, &universal).await?
        }
        Some(src_app) => {
            let mut source_provider = state
                .db
                .get_provider_by_id(provider_id, &src_app)
                .map_err(|e| e.to_string())?
                .ok_or_else(|| format!("供应商不存在: {provider_id}"))?;
            let spec = spec_from_app_provider(&src_app, &source_provider).ok_or_else(|| {
                format!(
                    "供应商 {} 是官方登录/托管账号或缺少端点凭据，无法分配到其他应用",
                    source_provider.name
                )
            })?;

            if target_set.contains(&src_app) {
                if source_provider
                    .meta
                    .as_ref()
                    .and_then(|m| m.aggregation_disabled)
                    == Some(true)
                {
                    if let Some(meta) = source_provider.meta.as_mut() {
                        meta.aggregation_disabled = None;
                    }
                    state
                        .db
                        .save_provider(&src_app, &source_provider)
                        .map_err(|e| e.to_string())?;
                }
                sync_spec_to_selected_apps(
                    state,
                    &spec,
                    &src_app,
                    provider_id,
                    &target_set,
                    &visible_apps,
                )
                .await
            } else {
                // 用户取消了原所属应用：提升为通用外部供应商，只分发到新勾选的目标应用，并清理旧来源记录
                let universal = universal_from_legacy_app_provider(
                    &src_app,
                    &source_provider,
                    &spec,
                    &target_set,
                );
                state
                    .db
                    .save_universal_provider(&universal)
                    .map_err(|e| e.to_string())?;
                let mut res = sync_universal_to_compatible_apps(state, &universal).await?;
                let cleanup =
                    remove_legacy_app_provider_and_children(state, &src_app, provider_id).await;
                res.warnings.extend(cleanup.warnings);
                res
            }
        }
    };

    if crate::settings::get_settings().enable_stack_mode {
        result
            .warnings
            .extend(reconcile_attached_aggregation_apps(state).await);
    }

    crate::tray::refresh_tray_menu(app_handle);
    Ok(result)
}

/// 将遗留的应用内外部供应商提升为统一的聚合外部供应商，同步到选定的目标应用，并安全清理旧记录。
pub async fn promote_app_provider_to_universal(
    state: &AppState,
    app_handle: &tauri::AppHandle,
    source_app: AppType,
    source_provider_id: &str,
    mut universal: UniversalProvider,
) -> Result<SyncAllResult, String> {
    let visible = current_visible_apps();
    mask_universal_apps_to_visible(&mut universal.apps, &visible);
    state
        .db
        .save_universal_provider(&universal)
        .map_err(|e| e.to_string())?;

    let mut result = sync_universal_to_compatible_apps(state, &universal).await?;
    let cleanup =
        remove_legacy_app_provider_and_children(state, &source_app, source_provider_id).await;
    result.warnings.extend(cleanup.warnings);

    if crate::settings::get_settings().enable_stack_mode {
        result
            .warnings
            .extend(reconcile_attached_aggregation_apps(state).await);
    }

    crate::tray::refresh_tray_menu(app_handle);
    Ok(result)
}

/// 从聚合页安全删除外部供应商（连同所有同步到各应用的子配置与代理/Stack 引用一并清理）。
pub async fn delete_aggregation_provider(
    state: &AppState,
    app_handle: &tauri::AppHandle,
    source_app: Option<AppType>,
    provider_id: &str,
) -> Result<SyncAllResult, String> {
    let mut result = match source_app {
        None => {
            let mut removed_apps = Vec::new();
            let mut warnings = Vec::new();
            for target_app in UniversalProviderApps::COMPATIBLE_APPS {
                let child_id = synced_child_id_for_universal(&target_app, provider_id);
                let mut removed = false;
                match remove_synced_child_for_app(state, &target_app, &child_id).await {
                    Ok(true) => removed = true,
                    Ok(false) => {}
                    Err(e) => warnings.push(format!("{}: {e}", target_app.as_str())),
                }
                let legacy_id = format!("universal-{provider_id}");
                if legacy_id != child_id {
                    match remove_synced_child_for_app(state, &target_app, &legacy_id).await {
                        Ok(true) => removed = true,
                        Ok(false) => {}
                        Err(e) => warnings.push(format!("{}: {e}", target_app.as_str())),
                    }
                }
                if removed {
                    removed_apps.push(target_app.as_str().to_string());
                }
            }
            state
                .db
                .delete_universal_provider(provider_id)
                .map_err(|e| e.to_string())?;
            SyncAllResult {
                synced_apps: removed_apps,
                warnings,
            }
        }
        Some(src_app) => {
            remove_legacy_app_provider_and_children(state, &src_app, provider_id).await
        }
    };

    if crate::settings::get_settings().enable_stack_mode {
        result
            .warnings
            .extend(reconcile_attached_aggregation_apps(state).await);
    }

    crate::tray::refresh_tray_menu(app_handle);
    Ok(result)
}

fn universal_from_legacy_app_provider(
    _source_app: &AppType,
    provider: &Provider,
    spec: &NormalizedProviderSpec,
    target_apps: &HashSet<AppType>,
) -> UniversalProvider {
    let mut apps = UniversalProviderApps::default();
    for app in target_apps {
        apps.set_enabled_for(app, true);
    }
    let primary_model = spec.models.first().cloned();
    let extra_models = if spec.models.len() > 1 {
        spec.models[1..].to_vec()
    } else {
        Vec::new()
    };
    let models = crate::provider::UniversalProviderModels {
        claude: primary_model
            .as_ref()
            .map(|m| crate::provider::ClaudeModelConfig {
                model: Some(m.clone()),
                haiku_model: None,
                sonnet_model: None,
                opus_model: None,
            }),
        codex: primary_model
            .as_ref()
            .map(|m| crate::provider::CodexModelConfig {
                model: Some(m.clone()),
                reasoning_effort: spec.reasoning_effort.clone(),
            }),
        gemini: primary_model
            .as_ref()
            .map(|m| crate::provider::GeminiModelConfig {
                model: Some(m.clone()),
            }),
    };
    let u_meta = provider.meta.as_ref().and_then(|m| {
        if m.is_full_url.is_none() && m.api_key_field.is_none() && m.custom_user_agent.is_none() {
            None
        } else {
            Some(ProviderMeta {
                is_full_url: m.is_full_url,
                api_key_field: m.api_key_field.clone(),
                custom_user_agent: m.custom_user_agent.clone(),
                ..Default::default()
            })
        }
    });

    UniversalProvider {
        id: uuid::Uuid::new_v4().to_string(),
        name: spec.name.clone(),
        provider_type: "custom_gateway".to_string(),
        apps,
        base_url: spec.base_url.clone(),
        api_key: spec.api_key.clone(),
        models,
        api_format: Some(spec.api_format.clone()),
        extra_models,
        website_url: spec.website_url.clone(),
        notes: spec.notes.clone(),
        icon: spec.icon.clone(),
        icon_color: spec.icon_color.clone(),
        meta: u_meta,
        created_at: spec.created_at,
        sort_index: spec.sort_index,
    }
}

async fn remove_legacy_app_provider_and_children(
    state: &AppState,
    source_app: &AppType,
    provider_id: &str,
) -> SyncAllResult {
    let mut removed_apps = Vec::new();
    let mut warnings = Vec::new();
    for target_app in UniversalProviderApps::COMPATIBLE_APPS {
        if target_app == *source_app {
            continue;
        }
        let child_id = synced_child_id_for_app_provider(&target_app, source_app, provider_id);
        match remove_synced_child_for_app(state, &target_app, &child_id).await {
            Ok(true) => removed_apps.push(target_app.as_str().to_string()),
            Ok(false) => {}
            Err(e) => warnings.push(format!("{}: {e}", target_app.as_str())),
        }
    }
    match remove_synced_child_for_app(state, source_app, provider_id).await {
        Ok(true) => removed_apps.push(source_app.as_str().to_string()),
        Ok(false) => {}
        Err(e) => warnings.push(format!("{}: {e}", source_app.as_str())),
    }
    SyncAllResult {
        synced_apps: removed_apps,
        warnings,
    }
}

async fn sync_spec_to_selected_apps(
    state: &AppState,
    spec: &NormalizedProviderSpec,
    source_app: &AppType,
    source_id: &str,
    target_set: &HashSet<AppType>,
    visible_apps: &crate::settings::VisibleApps,
) -> SyncAllResult {
    let mut synced_apps = Vec::new();
    let mut warnings = Vec::new();

    for target_app in UniversalProviderApps::COMPATIBLE_APPS {
        if !visible_apps.is_visible(&target_app) {
            continue;
        }
        if target_app == *source_app {
            if target_app.spec().stack {
                let _ = ensure_in_stack(state, &target_app, source_id).await;
            }
            synced_apps.push(target_app.as_str().to_string());
            continue;
        }
        let child_id = synced_child_id_for_app_provider(&target_app, source_app, source_id);
        if !target_set.contains(&target_app) {
            if let Err(e) = remove_synced_child_for_app(state, &target_app, &child_id).await {
                warnings.push(format!("{}: {e}", target_app.as_str()));
            }
            continue;
        }
        let Some(provider) = build_compatible_provider(spec, &target_app, &child_id) else {
            continue;
        };
        match save_synced_provider_for_app(state, &target_app, provider).await {
            Ok(warn) => {
                synced_apps.push(target_app.as_str().to_string());
                if let Some(w) = warn {
                    warnings.push(w);
                }
            }
            Err(e) => warnings.push(format!("{}: {e}", target_app.as_str())),
        }
    }

    SyncAllResult {
        synced_apps,
        warnings,
    }
}

/// 将兼容投影的 `Provider` 存入目标应用数据库；支持 Stack 的应用自动加入其 Stack 名单；
/// 当前正使用该子条目的应用（或已接管 live 的累加式应用）自动刷新 live 配置。
async fn save_synced_provider_for_app(
    state: &AppState,
    target_app: &AppType,
    mut provider: Provider,
) -> Result<Option<String>, String> {
    if let Err(e) = ProviderService::validate_provider_settings(target_app, &provider) {
        return Err(e.to_string());
    }

    let existing = state
        .db
        .get_provider_by_id(&provider.id, target_app)
        .map_err(|e| e.to_string())?;

    if let Some(existing) = existing {
        // 保留已有应用内排序和用户自定义元数据（如 endpoints / usage_script）
        provider.created_at = existing.created_at.or(provider.created_at);
        provider.sort_index = existing.sort_index.or(provider.sort_index);
        provider.in_failover_queue = existing.in_failover_queue;
        if let Some(mut existing_meta) = existing.meta {
            if let Some(new_meta) = provider.meta.take() {
                if new_meta.api_format.is_some() {
                    existing_meta.api_format = new_meta.api_format;
                }
                if new_meta.stack_models.is_some() {
                    existing_meta.stack_models = new_meta.stack_models;
                }
                if new_meta.claude_desktop_mode.is_some() {
                    existing_meta.claude_desktop_mode = new_meta.claude_desktop_mode;
                }
                if *target_app == AppType::ClaudeDesktop
                    && existing_meta.claude_desktop_mode == Some(ClaudeDesktopMode::Direct)
                {
                    existing_meta.claude_desktop_model_routes =
                        new_meta.claude_desktop_model_routes;
                    existing_meta.is_full_url = None;
                } else {
                    if !new_meta.claude_desktop_model_routes.is_empty() {
                        existing_meta.claude_desktop_model_routes =
                            new_meta.claude_desktop_model_routes;
                    }
                    existing_meta.is_full_url = new_meta.is_full_url;
                }
                existing_meta.api_key_field = new_meta.api_key_field;
                existing_meta.custom_user_agent = new_meta.custom_user_agent;
            }
            provider.meta = Some(existing_meta);
        }
    }

    if target_app.spec().additive {
        provider
            .meta
            .get_or_insert_with(Default::default)
            .live_config_managed = Some(true);
    }

    let provider_id = provider.id.clone();
    state
        .db
        .save_provider(target_app, &provider)
        .map_err(|e| e.to_string())?;

    let mut warning = None;
    if target_app.spec().stack && can_join_stack_for_route(state, target_app, &provider) {
        if let Err(e) = ensure_in_stack(state, target_app, &provider_id).await {
            warning = Some(format!("{} 加入聚合名单失败: {e}", target_app.as_str()));
        }
    }

    // 累加式应用默认直接写入 live 配置，不再区分"已添加/可添加"
    if target_app.spec().additive {
        if let Err(e) = sync_additive_child_live(state, target_app, &provider) {
            warning = Some(format!("{} 更新配置文件失败: {e}", target_app.as_str()));
        }
    } else {
        let is_current = crate::mode::current::provider_for(
            &state.db,
            target_app,
            crate::mode::current::Purpose::InUse,
        )
        .ok()
        .flatten()
        .as_deref()
            == Some(provider_id.as_str());
        if is_current {
            if *target_app == AppType::Agy {
                if !crate::mode::current::is_proxy(target_app) {
                    if let Err(e) = ProviderService::switch(state, target_app.clone(), &provider_id)
                    {
                        warning = Some(format!("{} 刷新当前配置失败: {e}", target_app.as_str()));
                    }
                }
            } else if let Err(e) =
                ProviderService::sync_current_provider_for_app(state, target_app.clone())
            {
                warning = Some(format!("{} 刷新当前配置失败: {e}", target_app.as_str()));
            }
        }
    }

    Ok(warning)
}

fn repair_env_base_url(
    settings_config: &mut Value,
    env_key: &str,
    normalize: impl FnOnce(&str) -> String,
) -> bool {
    let Some(env) = settings_config
        .get_mut("env")
        .and_then(Value::as_object_mut)
    else {
        return false;
    };
    let Some(current) = env.get(env_key).and_then(Value::as_str) else {
        return false;
    };
    let normalized = normalize(current);
    if normalized == current {
        return false;
    }
    env.insert(env_key.to_string(), Value::String(normalized));
    true
}

fn repair_toml_tables_for_direct(
    settings_config: &mut Value,
    parent_table: &str,
    protocol_key: &str,
    target_protocol: &str,
) -> bool {
    let Some(cfg_str) = settings_config.get("config").and_then(Value::as_str) else {
        return false;
    };
    let Ok(mut doc) = cfg_str.parse::<toml_edit::DocumentMut>() else {
        return false;
    };
    let Some(table) = doc
        .get_mut(parent_table)
        .and_then(|item| item.as_table_like_mut())
    else {
        return false;
    };

    let mut changed = false;
    for (_key, val) in table.iter_mut() {
        let Some(sub) = val.as_table_like_mut() else {
            continue;
        };
        let current_proto = sub
            .get(protocol_key)
            .and_then(|v| v.as_str())
            .map(str::trim);
        if current_proto != Some(target_protocol) {
            sub.insert(protocol_key, toml_edit::value(target_protocol));
            changed = true;
        }
        if let Some(base) = sub.get("base_url").and_then(|v| v.as_str()) {
            if base.trim().trim_end_matches('/').ends_with("/anthropic") {
                let normalized = crate::provider::normalize_openai_base_url(base);
                if normalized != base {
                    sub.insert("base_url", toml_edit::value(normalized));
                    changed = true;
                }
            }
        }
    }

    if changed {
        if let Some(obj) = settings_config.as_object_mut() {
            obj.insert("config".to_string(), Value::String(doc.to_string()));
        }
    }
    changed
}

fn repair_synced_provider_for_app(app: &AppType, provider: &mut Provider) -> bool {
    let mut changed = false;
    match app {
        AppType::Codex => {
            let meta = provider.meta.get_or_insert_with(Default::default);
            if meta.api_format.as_deref() != Some("openai_responses") {
                meta.api_format = Some("openai_responses".to_string());
                changed = true;
            }
            if repair_toml_tables_for_direct(
                &mut provider.settings_config,
                "model_providers",
                "wire_api",
                "responses",
            ) {
                changed = true;
            }
        }
        AppType::GrokBuild => {
            let meta = provider.meta.get_or_insert_with(Default::default);
            if meta.api_format.as_deref() != Some("openai_responses") {
                meta.api_format = Some("openai_responses".to_string());
                changed = true;
            }
            if repair_toml_tables_for_direct(
                &mut provider.settings_config,
                "model",
                "api_backend",
                crate::grok_config::DEFAULT_API_BACKEND,
            ) {
                changed = true;
            }
        }
        AppType::Claude => {
            let meta = provider.meta.get_or_insert_with(Default::default);
            if meta.api_format.as_deref() != Some("anthropic") {
                meta.api_format = Some("anthropic".to_string());
                changed = true;
            }
            let is_full_url = meta.is_full_url.unwrap_or(false);
            if repair_env_base_url(&mut provider.settings_config, "ANTHROPIC_BASE_URL", |url| {
                crate::provider::normalize_anthropic_base_url(url, is_full_url)
            }) {
                changed = true;
            }
        }
        AppType::ClaudeDesktop => {
            let meta = provider.meta.get_or_insert_with(Default::default);
            let has_invalid_route = meta.claude_desktop_model_routes.iter().any(|(k, v)| {
                let tk = k.trim();
                let tv = v.model.trim();
                !tk.is_empty()
                    && (!crate::claude_desktop_config::is_claude_safe_model_id(tk)
                        || (!tv.is_empty() && tv != tk))
            });
            if meta.api_format.as_deref() != Some("anthropic")
                || matches!(meta.claude_desktop_mode, Some(ClaudeDesktopMode::Proxy))
                || meta.is_full_url == Some(true)
                || has_invalid_route
            {
                meta.api_format = Some("anthropic".to_string());
                meta.claude_desktop_mode = Some(ClaudeDesktopMode::Direct);
                meta.is_full_url = None;
                meta.claude_desktop_model_routes.retain(|k, v| {
                    let tk = k.trim();
                    let tv = v.model.trim();
                    !tk.is_empty()
                        && crate::claude_desktop_config::is_claude_safe_model_id(tk)
                        && (tv.is_empty() || tv == tk)
                });
                changed = true;
            }
            if repair_env_base_url(&mut provider.settings_config, "ANTHROPIC_BASE_URL", |url| {
                crate::provider::normalize_anthropic_base_url(url, false)
            }) {
                changed = true;
            }
        }
        AppType::Gemini => {
            let meta = provider.meta.get_or_insert_with(Default::default);
            if meta.api_format.as_deref() != Some("gemini_native") {
                meta.api_format = Some("gemini_native".to_string());
                changed = true;
            }
            if repair_env_base_url(
                &mut provider.settings_config,
                "GOOGLE_GEMINI_BASE_URL",
                crate::provider::normalize_gemini_base_url,
            ) {
                changed = true;
            }
        }
        _ => {}
    }
    changed
}

/// 启动时幂等修复历史上由聚合同步落库的 `universal-*` / `agg-*` 供应商记录，
/// 确保支持直连切换的路由型应用持有各自直连可用的原生协议格式与规范化 URL（不改动用户手动创建的供应商）。
pub fn repair_synced_providers_direct_format(state: &AppState) {
    const ROUTE_APPS: [AppType; 5] = [
        AppType::Claude,
        AppType::ClaudeDesktop,
        AppType::Codex,
        AppType::GrokBuild,
        AppType::Gemini,
    ];

    let mut repaired = 0usize;
    for app in ROUTE_APPS {
        let providers = match state.db.get_all_providers(&app) {
            Ok(map) => map,
            Err(err) => {
                log::warn!("读取 {} 供应商列表以修复直连格式失败: {err}", app.as_str());
                continue;
            }
        };
        for (id, mut provider) in providers {
            if !id.starts_with(UNIVERSAL_PREFIX) && !id.starts_with(AGG_SYNC_PREFIX) {
                continue;
            }
            if !repair_synced_provider_for_app(&app, &mut provider) {
                continue;
            }
            if let Err(err) = ProviderService::validate_provider_settings(&app, &provider) {
                log::warn!(
                    "修复 {} 同步供应商 {} 的直连格式后校验失败，已跳过保存: {err}",
                    app.as_str(),
                    id
                );
                continue;
            }
            if let Err(err) = state.db.save_provider(&app, &provider) {
                log::warn!(
                    "保存修复后的 {} 同步供应商 {} 失败: {err}",
                    app.as_str(),
                    id
                );
                continue;
            }
            repaired += 1;
        }
    }

    if repaired > 0 {
        log::info!("已将 {repaired} 条历史聚合同步供应商自动转换为目标应用原生直连格式");
    }

    let mut additive_repaired = 0usize;
    for app in AppType::ALL {
        if !app.spec().additive {
            continue;
        }
        let providers = match state.db.get_all_providers(&app) {
            Ok(map) => map,
            Err(err) => {
                log::warn!(
                    "读取 {} 供应商列表以默认写入 live 配置失败: {err}",
                    app.as_str()
                );
                continue;
            }
        };
        for (id, mut provider) in providers {
            if !is_generated_sync_id(&id) {
                continue;
            }
            if provider.meta.as_ref().and_then(|m| m.live_config_managed) == Some(true) {
                continue;
            }
            provider
                .meta
                .get_or_insert_with(Default::default)
                .live_config_managed = Some(true);
            if let Err(err) = state.db.save_provider(&app, &provider) {
                log::warn!(
                    "保存默认启用状态后的 {} 同步供应商 {} 失败: {err}",
                    app.as_str(),
                    id
                );
                continue;
            }
            if let Err(err) = sync_additive_child_live(state, &app, &provider) {
                log::warn!(
                    "启动时默认同步 {} 同步供应商 {} 到配置文件失败: {err}",
                    app.as_str(),
                    id
                );
            }
            additive_repaired += 1;
        }
    }

    if additive_repaired > 0 {
        log::info!("已将 {additive_repaired} 条历史累加式同步供应商默认添加到 live 配置");
    }
}

fn can_join_stack_for_route(state: &AppState, app: &AppType, candidate: &Provider) -> bool {
    if *app != AppType::Agy {
        return true;
    }
    if !crate::services::provider::agy_direct::can_route(candidate) {
        return false;
    }
    if let Some(route_id) = crate::mode::current::mode_state(app).proxy_route {
        if let Ok(Some(route_provider)) = state.db.get_provider_by_id(&route_id, app) {
            return crate::proxy::provider_router::same_wire_protocol(
                app,
                &route_provider,
                candidate,
            );
        }
    }
    true
}

async fn ensure_in_stack(state: &AppState, app: &AppType, provider_id: &str) -> Result<(), String> {
    let store = crate::live::engine::DeviceStore::for_device();
    let already = crate::mode::state::stack(&store, app.as_str())
        .map(|s| s.is_member(provider_id))
        .unwrap_or(false);
    let mode = crate::mode::current::mode_state(app);
    // 已经是成员且当前没接上 Stack 时无需重写；已接上 Stack 时调用 set_stack_member 同步刷新目录
    if already && !mode.is_proxy() {
        return Ok(());
    }
    crate::mode::controller::set_stack_member(state, app, provider_id, true)
        .await
        .map(|_| ())
        .map_err(|e| e.message)
}

fn sync_additive_child_live(
    state: &AppState,
    app: &AppType,
    provider: &Provider,
) -> Result<(), AppError> {
    match app {
        AppType::Pi => super::pi::upsert_live(state, provider),
        AppType::Omp => super::omp::upsert_live(state, provider),
        AppType::Kimi => crate::kimi_config::save_and_commit(
            &provider.id,
            Some(provider.settings_config.clone()),
            true,
            || Ok(()),
        ),
        AppType::Copilot => crate::copilot_config::save_and_commit(
            &provider.id,
            Some(&provider.settings_config),
            true,
            || Ok(()),
        ),
        // CodeBuddy 官方登录卡与自定义模型同库；单独写单条避免 sync_additive_app_to_live 触发官方卡报错
        AppType::Codebuddy => {
            crate::codebuddy_config::set_provider(&provider.id, provider.settings_config.clone())
        }
        AppType::ZCode => {
            use crate::provider::ZCodeProviderConfig;
            match serde_json::from_value::<ZCodeProviderConfig>(provider.settings_config.clone()) {
                Ok(cfg) => crate::zcode_config::set_typed_provider(&provider.id, &cfg),
                Err(_) => crate::zcode_config::set_provider(
                    &provider.id,
                    provider.settings_config.clone(),
                ),
            }
        }
        _ => crate::services::provider::live::sync_additive_app_to_live(state, app),
    }
}

/// 判断某应用下的记录是否为可用于聚合接入/转发的外部供应商（排除官方登录、缺凭据条目及裸客户端设置快照）。
fn is_routable_external_provider(app: &AppType, id: &str, provider: &Provider) -> bool {
    if is_official_provider(app, provider) {
        return false;
    }
    if *app == AppType::Agy && !crate::services::provider::agy_direct::can_route(provider) {
        return false;
    }
    if is_generated_sync_id(id) {
        return true;
    }
    let (base_url, api_key, _, _) = inspect_app_provider(app, provider);
    base_url.is_some() && api_key.is_some()
}

/// 为路由/聚合型应用挑选可用的非官方外部路由供应商 ID。
fn select_aggregation_route_id<'a>(
    app: &AppType,
    current_route: Option<&str>,
    active_id: Option<&str>,
    providers: impl IntoIterator<Item = (&'a String, &'a Provider)>,
) -> Option<String> {
    let map: std::collections::BTreeMap<&str, &Provider> = providers
        .into_iter()
        .map(|(k, v)| (k.as_str(), v))
        .collect();
    let is_routable = |id: &str| {
        map.get(id)
            .map(|p| is_routable_external_provider(app, id, p))
            .unwrap_or(false)
    };

    if let Some(route) = current_route.filter(|id| is_routable(id)) {
        return Some(route.to_string());
    }
    if let Some(active) = active_id.filter(|id| is_routable(id)) {
        return Some(active.to_string());
    }

    map.iter()
        .find(|(id, p)| is_routable_external_provider(app, id, p))
        .map(|(id, _)| (*id).to_string())
}

/// 仅协调“已手动接入聚合”的本地代理应用（例如被删光外部供应商时退回直连，或刷新 Stack 成员与路由）；
/// 绝不自动为未接入的应用开启代理/Stack 模式。
async fn reconcile_attached_aggregation_apps(state: &AppState) -> Vec<String> {
    let settings = crate::settings::get_settings();
    if !settings.enable_stack_mode {
        return Vec::new();
    }
    let visible_apps = settings.visible_apps.unwrap_or_default();
    let mut warnings = Vec::new();

    for app in &UniversalProviderApps::COMPATIBLE_APPS {
        if !visible_apps.is_visible(app)
            || !app.spec().route_mode
            || !crate::mode::current::is_proxy(app)
        {
            continue;
        }
        let Ok(providers) = state.db.get_all_providers(app) else {
            continue;
        };

        let current_route = crate::mode::current::mode_state(app).proxy_route;
        let active_id = crate::mode::current::provider_for(
            &state.db,
            app,
            crate::mode::current::Purpose::InUse,
        )
        .ok()
        .flatten();
        let Some(route_id) = select_aggregation_route_id(
            app,
            current_route.as_deref(),
            active_id.as_deref(),
            providers.iter(),
        ) else {
            let _ = crate::mode::controller::exit(state, app).await;
            continue;
        };

        if app.spec().stack {
            let route_provider = providers.get(&route_id);
            let mut ids: Vec<&String> = providers
                .iter()
                .filter(|(id, p)| {
                    is_routable_external_provider(app, id, p)
                        && route_provider.is_none_or(|r| {
                            crate::proxy::provider_router::same_wire_protocol(app, r, p)
                        })
                })
                .map(|(id, _)| id)
                .collect();
            ids.sort();
            for pid in ids {
                if let Err(e) = ensure_in_stack(state, app, pid).await {
                    warnings.push(format!("{} 加入聚合名单失败: {e}", app.as_str()));
                }
            }
        }

        if current_route.as_deref() != Some(route_id.as_str()) {
            if let Err(err) = crate::mode::controller::enter_with_route(
                state,
                app,
                app.spec().stack,
                Some(&route_id),
            )
            .await
            {
                warnings.push(format!("{} 刷新聚合路由失败: {err}", app.as_str()));
            }
        }
    }

    warnings
}

/// 安全移除某个同步生成的兼容子供应商（`agg-*` / `universal-*`）或遗留外部供应商：
/// 1) 累加/启动器应用直接走 `ProviderService::delete`（连带清理其 live 文件）；
/// 2) 路由/聚合型应用先移出 Stack，并在当前代理路由或直连指针指向它时切换回其他可用供应商或退回官方直连，最后删除 DB 记录。
async fn remove_synced_child_for_app(
    state: &AppState,
    target_app: &AppType,
    child_id: &str,
) -> Result<bool, String> {
    let existing = state
        .db
        .get_provider_by_id(child_id, target_app)
        .map_err(|e| e.to_string())?;
    if existing.is_none() {
        return Ok(false);
    }

    if target_app.spec().additive {
        ProviderService::delete(state, target_app.clone(), child_id).map_err(|e| e.to_string())?;
        return Ok(true);
    }

    if target_app.spec().stack
        && crate::mode::stack::is_member(target_app, child_id).unwrap_or(false)
    {
        crate::mode::controller::set_stack_member(state, target_app, child_id, false)
            .await
            .map_err(|e| e.message)?;
    }

    let mode = crate::mode::current::mode_state(target_app);
    let direct_ptr = crate::mode::current::provider_for(
        &state.db,
        target_app,
        crate::mode::current::Purpose::Direct,
    )
    .ok()
    .flatten();
    let is_routed = mode.routes_to(child_id);
    let is_direct = direct_ptr.as_deref() == Some(child_id);

    if is_routed || is_direct {
        let all = state
            .db
            .get_all_providers(target_app)
            .map_err(|e| e.to_string())?;
        let remaining_routable = select_aggregation_route_id(
            target_app,
            None,
            None,
            all.iter().filter(|(k, _)| k.as_str() != child_id),
        );
        // 直连指针优先恢复到官方登录账号
        let remaining_official = all
            .iter()
            .find(|(k, p)| k.as_str() != child_id && is_official_provider(target_app, p))
            .map(|(k, _)| k.clone());
        let remaining_any = remaining_official
            .or_else(|| remaining_routable.clone())
            .or_else(|| all.keys().filter(|k| k.as_str() != child_id).min().cloned());

        if is_routed {
            if let Some(next_route) = remaining_routable.as_deref() {
                crate::mode::controller::enter_with_route(
                    state,
                    target_app,
                    target_app.spec().stack,
                    Some(next_route),
                )
                .await?;
            } else {
                crate::mode::controller::exit(state, target_app).await?;
            }
        }

        if is_direct {
            if let Some(fb) = remaining_any {
                if !crate::mode::current::mode_state(target_app).is_proxy() {
                    let _ = ProviderService::switch(state, target_app.clone(), &fb);
                } else {
                    let _ = crate::settings::set_current_provider(target_app, Some(&fb));
                    let _ = state.db.set_current_provider(target_app, &fb);
                }
            } else {
                let _ = crate::settings::set_current_provider(target_app, None);
                let _ = state.db.set_current_provider(target_app, "");
                let _ = crate::mode::controller::exit(state, target_app).await;
            }
        }
    }

    state
        .db
        .delete_provider(target_app, child_id)
        .map_err(|e| e.to_string())?;
    Ok(true)
}

/// 在全局聚合页内一键让某个应用接入或退出聚合（代理模式）。
pub async fn set_aggregation_app_mode(
    state: &AppState,
    app_handle: &tauri::AppHandle,
    app: AppType,
    enabled: bool,
    route_provider_id: Option<String>,
) -> Result<(), String> {
    set_aggregation_app_mode_inner(state, app, enabled, route_provider_id).await?;
    crate::tray::refresh_tray_menu(app_handle);
    Ok(())
}

/// 取消某个应用在聚合中的接入：解除通用供应商分配并清理该应用下对应的外部供应商条目与配置。
async fn detach_app_from_external_providers(state: &AppState, app: &AppType) -> Result<(), String> {
    let universal_map = state
        .db
        .get_all_universal_providers()
        .map_err(|e| e.to_string())?;
    for mut universal in universal_map.into_values() {
        if universal.apps.is_enabled_for(app) {
            universal.apps.set_enabled_for(app, false);
            state
                .db
                .save_universal_provider(&universal)
                .map_err(|e| e.to_string())?;
        }
        let child_id = synced_child_id_for_universal(app, &universal.id);
        let _ = remove_synced_child_for_app(state, app, &child_id).await?;
        let legacy_id = format!("universal-{}", universal.id);
        if legacy_id != child_id {
            let _ = remove_synced_child_for_app(state, app, &legacy_id).await?;
        }
    }

    let visible = current_visible_apps();
    let app_providers = state.db.get_all_providers(app).map_err(|e| e.to_string())?;
    for (id, provider) in app_providers {
        if is_generated_sync_id(&id) {
            let _ = remove_synced_child_for_app(state, app, &id).await?;
            continue;
        }
        if !is_routable_external_provider(app, &id, &provider) {
            continue;
        }
        // 遗留的本应用原生外部供应商：提升为通用供应商（取消当前应用勾选，保留已分配的其他应用），再安全清理当前应用的记录
        let Some(spec) = spec_from_app_provider(app, &provider) else {
            continue;
        };
        let mut other_targets = HashSet::new();
        for target in UniversalProviderApps::COMPATIBLE_APPS {
            if target == *app || !visible.is_visible(&target) {
                continue;
            }
            let expected_id = synced_child_id_for_app_provider(&target, app, &id);
            if state
                .db
                .get_provider_by_id(&expected_id, &target)
                .ok()
                .flatten()
                .is_some()
            {
                other_targets.insert(target);
            }
        }
        let universal = universal_from_legacy_app_provider(app, &provider, &spec, &other_targets);
        state
            .db
            .save_universal_provider(&universal)
            .map_err(|e| e.to_string())?;
        let _ = sync_universal_to_compatible_apps(state, &universal).await?;
        let _ = remove_legacy_app_provider_and_children(state, app, &id).await;
    }

    Ok(())
}

async fn set_aggregation_app_mode_inner(
    state: &AppState,
    app: AppType,
    enabled: bool,
    route_provider_id: Option<String>,
) -> Result<(), String> {
    if !UniversalProviderApps::COMPATIBLE_APPS.contains(&app) {
        return Err(format!("{} 不支持聚合接入", app.as_str()));
    }
    if enabled {
        if !app.spec().route_mode {
            return Err(format!("{} 不支持本地代理模式", app.as_str()));
        }
        if !crate::settings::get_settings().enable_stack_mode {
            return Err("请先开启全局聚合模式".to_string());
        }
        if !current_visible_apps().is_visible(&app) {
            return Err(format!("{} 未在应用页面开启显示", app.as_str()));
        }
        let providers = state
            .db
            .get_all_providers(&app)
            .map_err(|e| e.to_string())?;
        let effective_route =
            select_aggregation_route_id(&app, route_provider_id.as_deref(), None, providers.iter())
                .ok_or_else(|| "请先在聚合页为该应用分配至少一个外部供应商".to_string())?;

        if app.spec().stack {
            let route_provider = providers.get(&effective_route);
            let mut ids: Vec<&String> = providers
                .iter()
                .filter(|(id, p)| {
                    is_routable_external_provider(&app, id, p)
                        && route_provider.is_none_or(|r| {
                            crate::proxy::provider_router::same_wire_protocol(&app, r, p)
                        })
                })
                .map(|(id, _)| id)
                .collect();
            ids.sort();
            for pid in ids {
                let _ = ensure_in_stack(state, &app, pid).await;
            }
        }

        let use_stack = app.spec().stack;
        crate::mode::controller::enter_with_route(state, &app, use_stack, Some(&effective_route))
            .await?;
    } else {
        if app.spec().route_mode {
            crate::mode::controller::exit(state, &app).await?;
        }
        detach_app_from_external_providers(state, &app).await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::provider::{UniversalProviderApps, UniversalProviderModels};

    #[test]
    fn builds_valid_compatible_provider_for_all_18_apps() {
        assert_eq!(UniversalProviderApps::COMPATIBLE_APPS.len(), 18);
        let u = UniversalProvider {
            id: "u1".to_string(),
            name: "Test Universal".to_string(),
            provider_type: "custom_openai".to_string(),
            apps: UniversalProviderApps::all_compatible(),
            base_url: "https://api.example.com".to_string(),
            api_key: "sk-test-123".to_string(),
            models: UniversalProviderModels::default(),
            api_format: Some("openai_chat".to_string()),
            extra_models: vec!["gpt-4o".to_string(), "claude-sonnet-4-20250514".to_string()],
            website_url: None,
            notes: None,
            icon: None,
            icon_color: None,
            meta: None,
            created_at: Some(100),
            sort_index: Some(0),
        };
        let spec = spec_from_universal(&u);
        assert_eq!(spec.api_format, "openai_chat");
        assert_eq!(spec.models.len(), 2);

        for app in UniversalProviderApps::COMPATIBLE_APPS {
            let built = build_compatible_provider(&spec, &app, "universal-u1")
                .unwrap_or_else(|| panic!("expected provider for {:?}", app));
            assert!(
                ProviderService::validate_provider_settings(&app, &built).is_ok(),
                "validation failed for {:?}: {:?}",
                app,
                ProviderService::validate_provider_settings(&app, &built)
            );
            match app {
                AppType::Codex => {
                    assert_eq!(
                        built.meta.as_ref().and_then(|m| m.api_format.as_deref()),
                        Some("openai_responses")
                    );
                    let toml = built
                        .settings_config
                        .get("config")
                        .and_then(Value::as_str)
                        .expect("codex config");
                    assert!(toml.contains("wire_api = \"responses\""), "{toml}");
                }
                AppType::GrokBuild => {
                    assert_eq!(
                        built.meta.as_ref().and_then(|m| m.api_format.as_deref()),
                        Some("openai_responses")
                    );
                    let toml = built
                        .settings_config
                        .get("config")
                        .and_then(Value::as_str)
                        .expect("grokbuild config");
                    assert!(toml.contains("api_backend = \"responses\""), "{toml}");
                }
                AppType::Claude => {
                    assert_eq!(
                        built.meta.as_ref().and_then(|m| m.api_format.as_deref()),
                        Some("anthropic")
                    );
                }
                AppType::ClaudeDesktop => {
                    let meta = built.meta.as_ref().expect("claude desktop meta");
                    assert_eq!(meta.api_format.as_deref(), Some("anthropic"));
                    assert_eq!(meta.claude_desktop_mode, Some(ClaudeDesktopMode::Direct));
                    assert_eq!(meta.claude_desktop_model_routes.len(), 1);
                    assert!(meta
                        .claude_desktop_model_routes
                        .contains_key("claude-sonnet-4-20250514"));
                    assert!(!meta
                        .claude_desktop_model_routes
                        .contains_key("claude-gpt-4o"));
                }
                AppType::Gemini => {
                    assert_eq!(
                        built.meta.as_ref().and_then(|m| m.api_format.as_deref()),
                        Some("gemini_native")
                    );
                }
                AppType::Agy => {
                    assert_eq!(
                        built
                            .settings_config
                            .pointer("/env/GEMINI_API_KEY")
                            .and_then(Value::as_str),
                        Some("sk-test-123")
                    );
                    assert_eq!(
                        crate::live::project::agy::row_wire_protocol(&built.settings_config),
                        crate::live::project::agy::WIRE_OPENAI
                    );
                    assert!(built
                        .settings_config
                        .pointer("/gateway/models")
                        .and_then(Value::as_array)
                        .is_some_and(|arr| arr.len() == 2));
                    assert!(crate::services::provider::agy_direct::can_route(&built));
                }
                AppType::Codebuddy => {
                    assert_eq!(
                        built.settings_config.get("url").and_then(Value::as_str),
                        Some("https://api.example.com/v1/chat/completions")
                    );
                    assert_eq!(
                        built.settings_config.get("apiKey").and_then(Value::as_str),
                        Some("sk-test-123")
                    );
                }
                AppType::ZCode => {
                    assert_eq!(
                        built.settings_config.get("kind").and_then(Value::as_str),
                        Some("openai-compatible")
                    );
                    assert_eq!(
                        built
                            .settings_config
                            .pointer("/options/baseURL")
                            .and_then(Value::as_str),
                        Some("https://api.example.com/v1")
                    );
                    assert!(built
                        .settings_config
                        .get("models")
                        .and_then(Value::as_object)
                        .is_some_and(|m| m.contains_key("gpt-4o")));
                }
                AppType::Pi => {
                    assert_eq!(
                        built.settings_config.get("api").and_then(Value::as_str),
                        Some("openai-completions")
                    );
                }
                _ => {}
            }
        }

        // Gemini 原生格式应投影出 Agy 的 genai wireProtocol
        let mut gemini_u = u.clone();
        gemini_u.api_format = Some("gemini_native".to_string());
        gemini_u.base_url = "https://generativelanguage.googleapis.com/v1beta".to_string();
        let gemini_spec = spec_from_universal(&gemini_u);
        let agy_genai = build_compatible_provider(&gemini_spec, &AppType::Agy, "universal-u2")
            .expect("agy genai provider");
        assert_eq!(
            crate::live::project::agy::row_wire_protocol(&agy_genai.settings_config),
            crate::live::project::agy::WIRE_GENAI
        );
        assert_eq!(
            agy_genai
                .settings_config
                .pointer("/env/GOOGLE_GEMINI_BASE_URL")
                .and_then(Value::as_str),
            Some("https://generativelanguage.googleapis.com")
        );
    }

    #[test]
    fn masks_hidden_apps_from_universal_apps_and_overview() {
        let mut apps = UniversalProviderApps::all_compatible();
        let mut visible = crate::settings::VisibleApps::default();
        visible.codex = false;
        visible.pi = false;
        visible.kimi = false;

        mask_universal_apps_to_visible(&mut apps, &visible);
        assert!(apps.claude);
        assert!(!apps.codex);
        assert!(!apps.pi);
        assert!(!apps.kimi);

        let db = std::sync::Arc::new(crate::database::Database::memory().expect("in-memory db"));
        let state = AppState::new(db);

        let claude_p = Provider::with_id(
            "c1".to_string(),
            "Claude Custom".to_string(),
            json!({
                "env": {
                    "ANTHROPIC_BASE_URL": "https://relay.example.com",
                    "ANTHROPIC_AUTH_TOKEN": "sk-1"
                }
            }),
            None,
        );
        let codex_p = Provider::with_id(
            "x1".to_string(),
            "Codex Hidden".to_string(),
            json!({
                "auth": { "OPENAI_API_KEY": "sk-2" },
                "config": "base_url = \"https://relay.example.com/v1\"\nmodel = \"gpt-4o\""
            }),
            None,
        );
        state.db.save_provider(&AppType::Claude, &claude_p).unwrap();
        state.db.save_provider(&AppType::Codex, &codex_p).unwrap();

        let overview = build_aggregation_overview_sync(
            &state,
            true,
            crate::proxy::types::ProxyStatus::default(),
            &visible,
        )
        .unwrap();

        assert!(overview
            .app_providers
            .iter()
            .any(|p| p.app_type == "claude"));
        assert!(!overview.app_providers.iter().any(|p| p.app_type == "codex"));
        assert!(overview.app_states.iter().any(|s| s.app_type == "claude"));
        assert!(!overview.app_states.iter().any(|s| s.app_type == "codex"));
        assert!(!overview.app_states.iter().any(|s| s.app_type == "pi"));
    }

    #[test]
    fn inspects_custom_auth_default_provider_and_sets_can_sync_accurately() {
        // Claude default with only ANTHROPIC_AUTH_TOKEN (official endpoint inferred)
        let claude_no_url = Provider::with_id(
            "default".to_string(),
            "default".to_string(),
            json!({
                "env": { "ANTHROPIC_AUTH_TOKEN": "sk-ant-123" }
            }),
            None,
        );
        let (url, key, _, _) = inspect_app_provider(&AppType::Claude, &claude_no_url);
        assert_eq!(url.as_deref(), Some("https://api.anthropic.com"));
        assert_eq!(key.as_deref(), Some("sk-ant-123"));

        // Codex default with custom auth key name
        let codex_custom_auth = Provider::with_id(
            "default".to_string(),
            "default".to_string(),
            json!({
                "auth": { "CUSTOM_GATEWAY_KEY": "sk-codex-custom" },
                "config": "base_url = \"https://relay.example.com/v1\"\nmodel = \"gpt-4o\""
            }),
            None,
        );
        let (url, key, _, _) = inspect_app_provider(&AppType::Codex, &codex_custom_auth);
        assert_eq!(url.as_deref(), Some("https://relay.example.com/v1"));
        assert_eq!(key.as_deref(), Some("sk-codex-custom"));

        // Local endpoint without API key gets local-no-key fallback
        let local_ollama = Provider::with_id(
            "default".to_string(),
            "default".to_string(),
            json!({
                "env": { "ANTHROPIC_BASE_URL": "http://localhost:11434" }
            }),
            None,
        );
        let (url, key, _, _) = inspect_app_provider(&AppType::Claude, &local_ollama);
        assert_eq!(url.as_deref(), Some("http://localhost:11434"));
        assert_eq!(key.as_deref(), Some("local-no-key"));

        // Remote URL missing key sets can_sync = false in overview
        let db = std::sync::Arc::new(crate::database::Database::memory().expect("in-memory db"));
        let state = AppState::new(db);
        let missing_key = Provider::with_id(
            "default".to_string(),
            "default".to_string(),
            json!({ "env": { "ANTHROPIC_BASE_URL": "https://remote.example.com" } }),
            None,
        );
        state
            .db
            .save_provider(&AppType::Claude, &missing_key)
            .unwrap();
        let overview = build_aggregation_overview_sync(
            &state,
            false,
            crate::proxy::types::ProxyStatus::default(),
            &crate::settings::VisibleApps::default(),
        )
        .unwrap();
        let item = overview
            .app_providers
            .iter()
            .find(|p| p.provider.id == "default")
            .unwrap();
        assert!(!item.can_sync);
        // Missing-key provider is not ready, so assigned_provider_count must remain 0
        let claude_state = overview
            .app_states
            .iter()
            .find(|s| s.app_type == "claude")
            .unwrap();
        assert_eq!(claude_state.assigned_provider_count, 0);

        // Bare default settings snapshot (no URL and no key) must not appear in app_providers or assigned_provider_count
        let bare_claude = Provider::with_id(
            "default".to_string(),
            "default".to_string(),
            json!({ "env": { "DISABLE_AUTOUPDATER": "1" } }),
            None,
        );
        state
            .db
            .save_provider(&AppType::Claude, &bare_claude)
            .unwrap();
        let bare_overview = build_aggregation_overview_sync(
            &state,
            false,
            crate::proxy::types::ProxyStatus::default(),
            &crate::settings::VisibleApps::default(),
        )
        .unwrap();
        assert!(bare_overview
            .app_providers
            .iter()
            .all(|p| p.app_type != "claude" || p.provider.id != "default"));
        assert_eq!(
            bare_overview
                .app_states
                .iter()
                .find(|s| s.app_type == "claude")
                .unwrap()
                .assigned_provider_count,
            0
        );
    }

    #[test]
    fn codex_multi_model_catalog_includes_all_extra_models() {
        let mut apps = UniversalProviderApps::all_compatible();
        apps.claude = false;
        apps.gemini = false;
        let up = UniversalProvider {
            id: "u1".to_string(),
            name: "Uni Multi".to_string(),
            provider_type: "custom".to_string(),
            apps,
            base_url: "https://relay.example.com".to_string(),
            api_key: "sk-uni".to_string(),
            models: UniversalProviderModels {
                codex: Some(crate::provider::CodexModelConfig {
                    model: Some("gpt-5.4".to_string()),
                    reasoning_effort: Some("high".to_string()),
                }),
                ..Default::default()
            },
            website_url: None,
            notes: None,
            meta: None,
            icon: None,
            icon_color: None,
            created_at: None,
            sort_index: None,
            extra_models: vec!["gpt-4.1".to_string(), "o3".to_string()],
            api_format: Some("openai_responses".to_string()),
        };

        let codex_from_up = up.to_codex_provider().expect("codex provider");
        assert!(
            ProviderService::validate_provider_settings(&AppType::Codex, &codex_from_up).is_ok()
        );
        let up_models: Vec<&str> = codex_from_up
            .settings_config
            .get("modelCatalog")
            .and_then(|c| c.get("models"))
            .and_then(|v| v.as_array())
            .expect("modelCatalog.models array on to_codex_provider")
            .iter()
            .filter_map(|item| item.get("model").and_then(|m| m.as_str()))
            .collect();
        assert_eq!(up_models, vec!["gpt-5.4", "gpt-4.1", "o3"]);

        let spec = spec_from_universal(&up);
        let codex_from_spec =
            build_compatible_provider(&spec, &AppType::Codex, "agg-claude-c1").unwrap();
        assert!(
            ProviderService::validate_provider_settings(&AppType::Codex, &codex_from_spec).is_ok()
        );
        let spec_models: Vec<&str> = codex_from_spec
            .settings_config
            .get("modelCatalog")
            .and_then(|c| c.get("models"))
            .and_then(|v| v.as_array())
            .expect("modelCatalog.models array on build_compatible_provider")
            .iter()
            .filter_map(|item| item.get("model").and_then(|m| m.as_str()))
            .collect();
        assert_eq!(spec_models, vec!["gpt-5.4", "gpt-4.1", "o3"]);

        // Codex 原生供应商的 modelCatalog.models 能完整保留并跨应用分发到 Claude / GrokBuild / Pi
        let (_, _, _, inspected_models) = inspect_app_provider(&AppType::Codex, &codex_from_up);
        assert_eq!(inspected_models, vec!["gpt-5.4", "gpt-4.1", "o3"]);

        let app_spec = spec_from_app_provider(&AppType::Codex, &codex_from_up).unwrap();
        let claude_proj =
            build_compatible_provider(&app_spec, &AppType::Claude, "agg-codex-u1").unwrap();
        let claude_models: Vec<&str> = claude_proj
            .meta
            .as_ref()
            .and_then(|m| m.stack_models.as_deref())
            .unwrap()
            .iter()
            .map(|m| m.model.as_str())
            .collect();
        assert_eq!(claude_models, vec!["gpt-5.4", "gpt-4.1", "o3"]);

        let pi_proj = build_compatible_provider(&app_spec, &AppType::Pi, "agg-codex-u1").unwrap();
        let pi_models: Vec<&str> = pi_proj
            .settings_config
            .get("models")
            .and_then(|v| v.as_array())
            .unwrap()
            .iter()
            .filter_map(|e| e.get("id").and_then(|v| v.as_str()))
            .collect();
        assert_eq!(pi_models, vec!["gpt-5.4", "gpt-4.1", "o3"]);

        let grok_proj =
            build_compatible_provider(&app_spec, &AppType::GrokBuild, "agg-codex-u1").unwrap();
        let (_, _, _, grok_models) = inspect_app_provider(&AppType::GrokBuild, &grok_proj);
        assert_eq!(grok_models, vec!["gpt-5.4", "gpt-4.1", "o3"]);

        // Hermes UI 数组形态与 YAML 对象形态均能完整提取多模型，并支持带点号源 ID 的跨应用 ID 对齐
        let hermes_ui = Provider::with_id(
            "relay.v1".to_string(),
            "Hermes UI".to_string(),
            json!({
                "base_url": "https://relay.example.com/v1",
                "api_key": "sk-hermes",
                "models": [{ "id": "m1" }, { "id": "m2" }]
            }),
            Some("custom".to_string()),
        );
        let (_, _, _, hermes_models) = inspect_app_provider(&AppType::Hermes, &hermes_ui);
        assert_eq!(hermes_models, vec!["m1", "m2"]);

        let opencode_id =
            synced_child_id_for_app_provider(&AppType::OpenCode, &AppType::Hermes, "relay.v1");
        let built_opencode = build_compatible_provider(
            &app_spec,
            &AppType::OpenCode,
            "agg-opencode-hermes-relay.v1",
        )
        .unwrap();
        assert_eq!(built_opencode.id, opencode_id);
    }

    #[test]
    fn select_aggregation_route_id_skips_official_and_picks_routable_provider() {
        let mut providers = indexmap::IndexMap::new();
        let mut official = Provider::with_id(
            "default".to_string(),
            "Official".to_string(),
            json!({}),
            Some("official".to_string()),
        );
        official.category = Some("official".to_string());
        providers.insert("default".to_string(), official);

        assert_eq!(
            select_aggregation_route_id(
                &AppType::Claude,
                Some("default"),
                Some("default"),
                providers.iter()
            ),
            None
        );

        let bare_default = Provider::with_id(
            "bare-default".to_string(),
            "default".to_string(),
            json!({ "env": { "DISABLE_AUTOUPDATER": "1" } }),
            None,
        );
        providers.insert("bare-default".to_string(), bare_default);

        // Neither official nor bare client-settings snapshot is routable
        assert_eq!(
            select_aggregation_route_id(
                &AppType::Claude,
                Some("bare-default"),
                Some("default"),
                providers.iter()
            ),
            None
        );

        let agg = Provider::with_id(
            "agg-claude-c1".to_string(),
            "Agg".to_string(),
            json!({}),
            Some("aggregator".to_string()),
        );
        let custom = Provider::with_id(
            "custom-1".to_string(),
            "Custom".to_string(),
            json!({
                "env": {
                    "ANTHROPIC_BASE_URL": "https://relay.example.com",
                    "ANTHROPIC_AUTH_TOKEN": "sk-custom"
                }
            }),
            None,
        );
        providers.insert("agg-claude-c1".to_string(), agg);
        providers.insert("custom-1".to_string(), custom);

        // Skips official and bare-default, deterministically selects routable provider
        assert_eq!(
            select_aggregation_route_id(
                &AppType::Claude,
                Some("bare-default"),
                Some("default"),
                providers.iter()
            ),
            Some("agg-claude-c1".to_string())
        );
        // Preserves existing routable proxy_route / active_id
        assert_eq!(
            select_aggregation_route_id(
                &AppType::Claude,
                Some("custom-1"),
                Some("default"),
                providers.iter()
            ),
            Some("custom-1".to_string())
        );
    }

    #[tokio::test]
    #[serial_test::serial]
    async fn sync_spec_to_selected_apps_only_syncs_explicitly_chosen_apps() {
        let db = std::sync::Arc::new(crate::database::Database::memory().expect("in-memory db"));
        let state = AppState::new(db);

        let enabled_claude = Provider::with_id(
            "ready-1".to_string(),
            "Ready Claude".to_string(),
            json!({
                "env": {
                    "ANTHROPIC_BASE_URL": "https://relay.example.com",
                    "ANTHROPIC_AUTH_TOKEN": "sk-ready"
                }
            }),
            Some("custom".to_string()),
        );
        state
            .db
            .save_provider(&AppType::Claude, &enabled_claude)
            .unwrap();

        let mut official_claude = Provider::with_id(
            "claude-official".to_string(),
            "Claude Official".to_string(),
            json!({ "env": {} }),
            None,
        );
        official_claude.category = Some("official".to_string());
        state
            .db
            .save_provider(&AppType::Claude, &official_claude)
            .unwrap();

        // Only enable Claude, Codex, and Gemini so test runs cleanly in-memory
        let visible = crate::settings::VisibleApps {
            claude: true,
            codex: true,
            gemini: true,
            claude_desktop: false,
            grokbuild: false,
            opencode: false,
            openclaw: false,
            hermes: false,
            pi: false,
            omp: false,
            mcode: false,
            kimi: false,
            dsh: false,
            copilot: false,
            workbuddy: false,
            agy: false,
            codebuddy: false,
            zcode: false,
        };

        // Overview must exclude official login accounts from app_providers
        let overview = build_aggregation_overview_sync(
            &state,
            false,
            crate::proxy::types::ProxyStatus::default(),
            &visible,
        )
        .unwrap();
        assert!(overview
            .app_providers
            .iter()
            .all(|p| p.provider.id != "claude-official"));
        assert!(overview
            .app_providers
            .iter()
            .any(|p| p.provider.id == "ready-1"));

        // Assign ready-1 ONLY to Claude and Gemini (NOT Codex)
        let spec = spec_from_app_provider(&AppType::Claude, &enabled_claude).unwrap();
        let target_set: HashSet<AppType> = [AppType::Claude, AppType::Gemini].into_iter().collect();
        let res = sync_spec_to_selected_apps(
            &state,
            &spec,
            &AppType::Claude,
            "ready-1",
            &target_set,
            &visible,
        )
        .await;
        assert!(res.synced_apps.contains(&"gemini".to_string()));
        assert!(!res.synced_apps.contains(&"codex".to_string()));

        let ready_gemini_id =
            synced_child_id_for_app_provider(&AppType::Gemini, &AppType::Claude, "ready-1");
        let ready_codex_id =
            synced_child_id_for_app_provider(&AppType::Codex, &AppType::Claude, "ready-1");
        assert!(state
            .db
            .get_provider_by_id(&ready_gemini_id, &AppType::Gemini)
            .unwrap()
            .is_some());
        assert!(state
            .db
            .get_provider_by_id(&ready_codex_id, &AppType::Codex)
            .unwrap()
            .is_none());

        // Narrow assignment to ONLY Claude: Gemini synced child must be removed automatically
        let claude_only: HashSet<AppType> = [AppType::Claude].into_iter().collect();
        let _ = sync_spec_to_selected_apps(
            &state,
            &spec,
            &AppType::Claude,
            "ready-1",
            &claude_only,
            &visible,
        )
        .await;
        assert!(state
            .db
            .get_provider_by_id(&ready_gemini_id, &AppType::Gemini)
            .unwrap()
            .is_none());
    }

    struct AggTestHome {
        _dir: tempfile::TempDir,
        saved: Vec<(&'static str, Option<std::ffi::OsString>)>,
    }

    impl AggTestHome {
        fn new() -> Self {
            let dir = tempfile::TempDir::new().expect("temp home");
            let saved = ["HOME", "USERPROFILE", "CC_SWITCH_TEST_HOME"]
                .into_iter()
                .map(|key| {
                    let old = std::env::var_os(key);
                    std::env::set_var(key, dir.path());
                    (key, old)
                })
                .collect();
            crate::settings::reload_settings().expect("reload settings");
            Self { _dir: dir, saved }
        }
    }

    impl Drop for AggTestHome {
        fn drop(&mut self) {
            for (key, old) in self.saved.drain(..) {
                match old {
                    Some(value) => std::env::set_var(key, value),
                    None => std::env::remove_var(key),
                }
            }
            let _ = crate::settings::reload_settings();
        }
    }

    #[tokio::test]
    #[serial_test::serial]
    async fn enabling_global_aggregation_requires_manual_app_attach() {
        let _home = AggTestHome::new();
        let db = std::sync::Arc::new(crate::database::Database::memory().expect("in-memory db"));
        let mut proxy = db.get_global_proxy_config().await.expect("proxy config");
        proxy.listen_port = 0;
        db.update_global_proxy_config(proxy)
            .await
            .expect("ephemeral port");
        let state = AppState::new(db);

        let mut settings = crate::settings::get_settings();
        settings.enable_stack_mode = false;
        settings.visible_apps = Some(crate::settings::VisibleApps {
            claude: true,
            codex: true,
            gemini: false,
            claude_desktop: false,
            grokbuild: false,
            opencode: false,
            openclaw: false,
            hermes: false,
            pi: false,
            omp: false,
            mcode: false,
            kimi: false,
            dsh: false,
            copilot: false,
            workbuddy: false,
            agy: false,
            codebuddy: false,
            zcode: false,
        });
        crate::settings::update_settings(settings).expect("update visible apps");

        let mut apps = UniversalProviderApps::default();
        apps.claude = true;
        apps.codex = true;
        let universal = UniversalProvider {
            id: "u-manual".to_string(),
            name: "Manual Gateway".to_string(),
            provider_type: "custom_openai".to_string(),
            apps,
            base_url: "https://relay.example.com".to_string(),
            api_key: "sk-manual-123".to_string(),
            models: UniversalProviderModels::default(),
            api_format: Some("openai_chat".to_string()),
            extra_models: vec!["gpt-4o".to_string()],
            website_url: None,
            notes: None,
            icon: None,
            icon_color: None,
            meta: None,
            created_at: Some(100),
            sort_index: Some(0),
        };
        state
            .db
            .save_universal_provider(&universal)
            .expect("save universal");

        // 1. Global aggregation OFF -> manual attach must fail
        let early_attach =
            set_aggregation_app_mode_inner(&state, AppType::Claude, true, None).await;
        assert!(early_attach.is_err());

        // 2. Enable global aggregation -> starts proxy service and syncs external providers WITHOUT auto-attaching Claude or Codex
        let overview = set_global_aggregation_mode_inner(&state, true)
            .await
            .expect("enable global aggregation");
        assert!(overview.enabled);
        assert!(overview.proxy_running);
        assert!(!crate::mode::current::is_proxy(&AppType::Claude));
        assert!(!crate::mode::current::is_proxy(&AppType::Codex));
        let claude_state = overview
            .app_states
            .iter()
            .find(|s| s.app_type == "claude")
            .expect("claude state");
        let codex_state = overview
            .app_states
            .iter()
            .find(|s| s.app_type == "codex")
            .expect("codex state");
        assert_eq!(claude_state.mode, "direct");
        assert!(!claude_state.attached);
        assert_eq!(codex_state.mode, "direct");
        assert!(!codex_state.attached);

        // 3. Reconciling while unattached also must NOT auto-attach Claude or Codex
        let _ = reconcile_attached_aggregation_apps(&state).await;
        assert!(!crate::mode::current::is_proxy(&AppType::Claude));
        assert!(!crate::mode::current::is_proxy(&AppType::Codex));

        // 4. Manually attach Claude only -> Claude enters stack mode, Codex stays direct
        set_aggregation_app_mode_inner(&state, AppType::Claude, true, None)
            .await
            .expect("manually attach claude");
        assert!(crate::mode::current::is_proxy(&AppType::Claude));
        assert!(!crate::mode::current::is_proxy(&AppType::Codex));

        // 4b. Manually detach Claude (last attached proxy app) -> exits proxy, clears claude assignment & refreshes count, preserves codex assignment
        set_aggregation_app_mode_inner(&state, AppType::Claude, false, None)
            .await
            .expect("manually detach claude");
        assert!(!crate::mode::current::is_proxy(&AppType::Claude));
        let after_detach = get_aggregation_overview(&state).await.expect("overview");
        assert_eq!(
            after_detach
                .app_states
                .iter()
                .find(|s| s.app_type == "claude")
                .unwrap()
                .assigned_provider_count,
            0
        );
        assert_eq!(
            after_detach
                .app_states
                .iter()
                .find(|s| s.app_type == "codex")
                .unwrap()
                .assigned_provider_count,
            1
        );
        let updated_u = state
            .db
            .get_universal_provider("u-manual")
            .unwrap()
            .expect("universal exists");
        assert!(!updated_u.apps.claude);
        assert!(updated_u.apps.codex);

        // 5. Re-attach Codex and disable global aggregation -> attached Codex exits back to direct
        set_aggregation_app_mode_inner(&state, AppType::Codex, true, None)
            .await
            .expect("manually attach codex");
        assert!(crate::mode::current::is_proxy(&AppType::Codex));

        let disabled_overview = set_global_aggregation_mode_inner(&state, false)
            .await
            .expect("disable global aggregation");
        assert!(!disabled_overview.enabled);
        assert!(!disabled_overview.proxy_running);
        assert!(!crate::mode::current::is_proxy(&AppType::Claude));
        assert!(!crate::mode::current::is_proxy(&AppType::Codex));

        // 6. Additive app (OpenCode) can also be detached cleanly even when global aggregation is ON
        let mut settings = crate::settings::get_settings();
        if let Some(ref mut v) = settings.visible_apps {
            v.opencode = true;
        }
        crate::settings::update_settings(settings).unwrap();
        let mut u_with_oc = state
            .db
            .get_universal_provider("u-manual")
            .unwrap()
            .unwrap();
        u_with_oc.apps.opencode = true;
        state.db.save_universal_provider(&u_with_oc).unwrap();
        set_global_aggregation_mode_inner(&state, true)
            .await
            .unwrap();
        assert_eq!(
            get_aggregation_overview(&state)
                .await
                .unwrap()
                .app_states
                .iter()
                .find(|s| s.app_type == "opencode")
                .unwrap()
                .assigned_provider_count,
            1
        );

        set_aggregation_app_mode_inner(&state, AppType::OpenCode, false, None)
            .await
            .expect("detach additive opencode");
        let after_oc_detach = get_aggregation_overview(&state).await.unwrap();
        assert_eq!(
            after_oc_detach
                .app_states
                .iter()
                .find(|s| s.app_type == "opencode")
                .unwrap()
                .assigned_provider_count,
            0
        );
        assert!(
            !state
                .db
                .get_universal_provider("u-manual")
                .unwrap()
                .unwrap()
                .apps
                .opencode
        );

        // 7. Simulated restart with remembered enable_stack_mode = true:
        //    startup() automatically starts the local proxy/routing service without auto-attaching apps
        let _ = state.proxy_service.stop().await;
        assert!(!state.proxy_service.is_running().await);
        assert!(crate::settings::get_settings().enable_stack_mode);
        crate::mode::controller::startup(&state).await;
        assert!(state.proxy_service.is_running().await);
        assert!(!crate::mode::current::is_proxy(&AppType::Claude));
        assert!(!crate::mode::current::is_proxy(&AppType::Codex));

        // 8. Simulated restart with enable_stack_mode = false:
        //    startup() keeps local proxy/routing service stopped
        set_global_aggregation_mode_inner(&state, false)
            .await
            .expect("disable global aggregation again");
        assert!(!state.proxy_service.is_running().await);
        crate::mode::controller::startup(&state).await;
        assert!(!state.proxy_service.is_running().await);
    }

    #[tokio::test]
    #[serial_test::serial]
    async fn sync_universal_to_compatible_apps_persists_codex_and_pi_together() {
        let _home = AggTestHome::new();
        let db = std::sync::Arc::new(crate::database::Database::memory().expect("in-memory db"));
        let state = AppState::new(db);

        let mut settings = crate::settings::get_settings();
        settings.visible_apps = Some(crate::settings::VisibleApps {
            claude: false,
            codex: true,
            gemini: false,
            claude_desktop: false,
            grokbuild: false,
            opencode: false,
            openclaw: false,
            hermes: false,
            pi: true,
            omp: false,
            mcode: false,
            kimi: false,
            dsh: false,
            copilot: false,
            workbuddy: false,
            agy: false,
            codebuddy: false,
            zcode: false,
        });

        for agg_enabled in [false, true] {
            let mut next_settings = settings.clone();
            next_settings.enable_stack_mode = agg_enabled;
            crate::settings::update_settings(next_settings).expect("update settings");

            let mut universal = UniversalProvider::new(
                format!("u-codex-pi-{agg_enabled}"),
                "Relay".to_string(),
                "custom_gateway".to_string(),
                "https://api.example.com".to_string(),
                "sk-test-123".to_string(),
            );
            universal.api_format = Some("openai_responses".to_string());
            universal.extra_models = vec!["gpt-5".to_string()];
            universal.apps.codex = true;
            universal.apps.pi = true;
            state
                .db
                .save_universal_provider(&universal)
                .expect("save universal");

            let result = sync_universal_to_compatible_apps(&state, &universal)
                .await
                .expect("sync codex and pi");
            assert!(
                result.synced_apps.contains(&"codex".to_string()),
                "codex should sync (agg_enabled={agg_enabled}): {result:?}"
            );
            assert!(
                result.synced_apps.contains(&"pi".to_string()),
                "pi should sync (agg_enabled={agg_enabled}): {result:?}"
            );

            let codex_child_id = synced_child_id_for_universal(&AppType::Codex, &universal.id);
            let pi_child_id = synced_child_id_for_universal(&AppType::Pi, &universal.id);
            assert!(
                state
                    .db
                    .get_provider_by_id(&codex_child_id, &AppType::Codex)
                    .expect("query codex")
                    .is_some(),
                "universal codex child must exist in DB"
            );
            let pi_child = state
                .db
                .get_provider_by_id(&pi_child_id, &AppType::Pi)
                .expect("query pi")
                .expect("universal pi child must exist in DB");
            assert_eq!(
                pi_child.meta.as_ref().and_then(|m| m.live_config_managed),
                Some(true),
                "additive synced child must be marked live_config_managed=true even when agg_enabled={agg_enabled}"
            );
            assert!(
                crate::pi_config::read_pi_native_providers()
                    .expect("read pi live")
                    .contains_key(&pi_child_id),
                "additive synced child must be written to live config by default (agg_enabled={agg_enabled})"
            );
        }
    }

    #[test]
    fn repair_synced_providers_direct_format_heals_stale_records_without_touching_manual() {
        let db = std::sync::Arc::new(crate::database::Database::memory().expect("in-memory db"));
        let state = AppState::new(db);

        // 1. 历史遗留的 openai_chat Codex 同步条目 -> 应自动转换为 responses
        let mut stale_codex = Provider::with_id(
            "universal-codex-1".to_string(),
            "1".to_string(),
            json!({
                "auth": { "OPENAI_API_KEY": "sk-codex" },
                "config": "model_provider = \"custom\"\nmodel = \"gpt-5\"\nmodel_reasoning_effort = \"high\"\n\n[model_providers.custom]\nname = \"NewAPI\"\nbase_url = \"https://api.example.com/v1\"\nwire_api = \"chat\"\nrequires_openai_auth = true"
            }),
            Some("aggregator".to_string()),
        );
        stale_codex.meta = Some(ProviderMeta {
            api_format: Some("openai_chat".to_string()),
            ..Default::default()
        });
        state
            .db
            .save_provider(&AppType::Codex, &stale_codex)
            .expect("save stale codex");

        // 2. 历史遗留的 Proxy 模式 Claude Desktop 同步条目（含不安全路由键） -> 应转为 Direct 原生安全格式
        let mut bad_routes = HashMap::new();
        bad_routes.insert(
            "claude-gpt-4o".to_string(),
            ClaudeDesktopModelRoute {
                model: "gpt-4o".to_string(),
                label_override: None,
                supports_1m: None,
            },
        );
        bad_routes.insert(
            "claude-sonnet-4-20250514".to_string(),
            ClaudeDesktopModelRoute {
                model: "claude-sonnet-4-20250514".to_string(),
                label_override: None,
                supports_1m: None,
            },
        );
        let mut stale_cd = Provider::with_id(
            "universal-claude_desktop-1".to_string(),
            "1".to_string(),
            json!({
                "env": {
                    "ANTHROPIC_BASE_URL": "https://api.example.com/v1",
                    "ANTHROPIC_AUTH_TOKEN": "sk-cd",
                    "ANTHROPIC_MODEL": "gpt-4o"
                }
            }),
            Some("aggregator".to_string()),
        );
        stale_cd.meta = Some(ProviderMeta {
            api_format: Some("openai_chat".to_string()),
            claude_desktop_mode: Some(ClaudeDesktopMode::Proxy),
            claude_desktop_model_routes: bad_routes,
            is_full_url: Some(true),
            ..Default::default()
        });
        state
            .db
            .save_provider(&AppType::ClaudeDesktop, &stale_cd)
            .expect("save stale claude desktop");

        // 3. 用户手动创建的 Codex openai_chat 供应商 -> 不得改动
        let mut manual_codex = Provider::with_id(
            "manual-1".to_string(),
            "Manual Chat".to_string(),
            json!({
                "auth": { "OPENAI_API_KEY": "sk-manual" },
                "config": "model_provider = \"custom\"\nmodel = \"gpt-4o\"\n\n[model_providers.custom]\nname = \"Manual\"\nbase_url = \"https://manual.example.com/v1\"\nwire_api = \"chat\"\nrequires_openai_auth = true"
            }),
            None,
        );
        manual_codex.meta = Some(ProviderMeta {
            api_format: Some("openai_chat".to_string()),
            ..Default::default()
        });
        state
            .db
            .save_provider(&AppType::Codex, &manual_codex)
            .expect("save manual codex");

        repair_synced_providers_direct_format(&state);

        let fixed_codex = state
            .db
            .get_provider_by_id("universal-codex-1", &AppType::Codex)
            .unwrap()
            .expect("fixed codex");
        assert_eq!(
            fixed_codex
                .meta
                .as_ref()
                .and_then(|m| m.api_format.as_deref()),
            Some("openai_responses")
        );
        let fixed_toml = fixed_codex
            .settings_config
            .get("config")
            .and_then(Value::as_str)
            .unwrap();
        assert!(
            fixed_toml.contains("wire_api = \"responses\""),
            "{fixed_toml}"
        );
        assert!(ProviderService::validate_provider_settings(&AppType::Codex, &fixed_codex).is_ok());

        let fixed_cd = state
            .db
            .get_provider_by_id("universal-claude_desktop-1", &AppType::ClaudeDesktop)
            .unwrap()
            .expect("fixed claude desktop");
        let fixed_cd_meta = fixed_cd.meta.as_ref().expect("cd meta");
        assert_eq!(fixed_cd_meta.api_format.as_deref(), Some("anthropic"));
        assert_eq!(
            fixed_cd_meta.claude_desktop_mode,
            Some(ClaudeDesktopMode::Direct)
        );
        assert_eq!(fixed_cd_meta.is_full_url, None);
        assert_eq!(fixed_cd_meta.claude_desktop_model_routes.len(), 1);
        assert!(fixed_cd_meta
            .claude_desktop_model_routes
            .contains_key("claude-sonnet-4-20250514"));
        assert_eq!(
            fixed_cd
                .settings_config
                .pointer("/env/ANTHROPIC_BASE_URL")
                .and_then(Value::as_str),
            Some("https://api.example.com")
        );
        assert!(
            ProviderService::validate_provider_settings(&AppType::ClaudeDesktop, &fixed_cd).is_ok()
        );

        let untouched_manual = state
            .db
            .get_provider_by_id("manual-1", &AppType::Codex)
            .unwrap()
            .expect("manual codex");
        assert_eq!(
            untouched_manual
                .meta
                .as_ref()
                .and_then(|m| m.api_format.as_deref()),
            Some("openai_chat")
        );
        assert!(untouched_manual
            .settings_config
            .get("config")
            .and_then(Value::as_str)
            .unwrap()
            .contains("wire_api = \"chat\""));
    }

    #[tokio::test]
    #[serial_test::serial]
    async fn sync_universal_to_compatible_apps_persists_agy_codebuddy_and_zcode_together() {
        let _home = AggTestHome::new();
        let db = std::sync::Arc::new(crate::database::Database::memory().expect("in-memory db"));
        let state = AppState::new(db);

        // CodeBuddy 库里已有官方登录卡时，聚合同步仍应成功写入自定义模型而不触发官方卡报错
        let mut official_cb = Provider::with_id(
            "codebuddy-official-1".to_string(),
            "CodeBuddy Official".to_string(),
            json!({}),
            Some("official".to_string()),
        );
        official_cb.meta = None;
        state
            .db
            .save_provider(&AppType::Codebuddy, &official_cb)
            .expect("save codebuddy official card");

        let mut settings = crate::settings::get_settings();
        settings.enable_stack_mode = true;
        settings.visible_apps = Some(crate::settings::VisibleApps {
            claude: false,
            codex: false,
            gemini: false,
            claude_desktop: false,
            grokbuild: false,
            opencode: false,
            openclaw: false,
            hermes: false,
            pi: false,
            omp: false,
            mcode: false,
            kimi: false,
            dsh: false,
            copilot: false,
            workbuddy: false,
            agy: true,
            codebuddy: true,
            zcode: true,
        });
        crate::settings::update_settings(settings).expect("update settings");

        let mut universal = UniversalProvider::new(
            "u-new-apps".to_string(),
            "Multi Relay".to_string(),
            "custom_gateway".to_string(),
            "https://api.example.com".to_string(),
            "sk-test-new".to_string(),
        );
        universal.api_format = Some("openai_chat".to_string());
        universal.extra_models = vec!["gpt-4o".to_string()];
        universal.apps.agy = true;
        universal.apps.codebuddy = true;
        universal.apps.zcode = true;
        state
            .db
            .save_universal_provider(&universal)
            .expect("save universal");

        let result = sync_universal_to_compatible_apps(&state, &universal)
            .await
            .expect("sync agy, codebuddy, zcode");
        assert!(
            result.warnings.is_empty(),
            "unexpected sync warnings: {:?}",
            result.warnings
        );
        assert!(result.synced_apps.contains(&"agy".to_string()));
        assert!(result.synced_apps.contains(&"codebuddy".to_string()));
        assert!(result.synced_apps.contains(&"zcode".to_string()));

        let agy_id = synced_child_id_for_universal(&AppType::Agy, &universal.id);
        let cb_id = synced_child_id_for_universal(&AppType::Codebuddy, &universal.id);
        let zcode_id = synced_child_id_for_universal(&AppType::ZCode, &universal.id);

        assert!(state
            .db
            .get_provider_by_id(&agy_id, &AppType::Agy)
            .unwrap()
            .is_some());
        assert!(crate::codebuddy_config::provider_key_exists(&cb_id).unwrap());
        assert!(crate::zcode_config::get_providers()
            .unwrap()
            .contains_key(&zcode_id));
    }

    #[test]
    #[serial_test::serial]
    fn repair_synced_providers_enables_and_syncs_additive_children_by_default() {
        let _home = AggTestHome::new();
        let db = std::sync::Arc::new(crate::database::Database::memory().expect("in-memory db"));
        let state = AppState::new(db);

        let stale_pi = Provider::with_id(
            "universal-pi-u1".to_string(),
            "Relay".to_string(),
            json!({
                "baseUrl": "https://api.example.com/v1",
                "apiKey": "sk-pi",
                "api": "openai-completions",
                "models": [{ "id": "gpt-4o", "name": "gpt-4o" }]
            }),
            Some("aggregator".to_string()),
        );
        let manual_pi = Provider::with_id(
            "manual-pi".to_string(),
            "Manual Pi".to_string(),
            json!({
                "baseUrl": "https://manual.example.com/v1",
                "apiKey": "sk-manual",
                "api": "openai-completions",
                "models": [{ "id": "gpt-4o", "name": "gpt-4o" }]
            }),
            None,
        );
        state
            .db
            .save_provider(&AppType::Pi, &stale_pi)
            .expect("save stale pi");
        state
            .db
            .save_provider(&AppType::Pi, &manual_pi)
            .expect("save manual pi");

        repair_synced_providers_direct_format(&state);

        let repaired_pi = state
            .db
            .get_provider_by_id("universal-pi-u1", &AppType::Pi)
            .unwrap()
            .expect("repaired pi");
        assert_eq!(
            repaired_pi
                .meta
                .as_ref()
                .and_then(|m| m.live_config_managed),
            Some(true)
        );
        let live_pi = crate::pi_config::read_pi_native_providers().expect("read pi live");
        assert!(live_pi.contains_key("universal-pi-u1"));
        assert!(!live_pi.contains_key("manual-pi"));

        let untouched_manual = state
            .db
            .get_provider_by_id("manual-pi", &AppType::Pi)
            .unwrap()
            .expect("manual pi");
        assert_eq!(
            untouched_manual
                .meta
                .as_ref()
                .and_then(|m| m.live_config_managed),
            None
        );
    }
}
