//! Provider Adapters Module
//!
//! 供应商适配器模块，提供统一的接口抽象不同上游供应商的处理逻辑。
//!
//! ## 模块结构
//! - 适配器接口与实现：`adapter`（`ProviderAdapter` trait）、`claude`、`codex`、`gemini`、`agy`
//! - 认证与 OAuth：`auth`、`copilot_auth`、`copilot_auto`、`copilot_model_map`、`copilot_responses`、
//!   `codex_oauth_auth`、`xai_oauth_auth`、`gemini_shadow`
//! - 流式响应转换：`streaming`、`streaming_responses`、`streaming_gemini`、`streaming_codex_chat`、
//!   `streaming_codex_anthropic`、`streaming_codex_gemini`、`codex_responses_sse`
//! - 协议与请求转换：`transform`、`transform_responses`、`transform_native_responses`、`transform_gemini`、
//!   `transform_codex_*`、`codex_chat_*`、`claude_reasoning`、`reasoning_bridge`、`inline_think`、
//!   `gemini_schema`、`codex_compaction`、`codex_responses_arguments`、`responses_late_arguments`

mod adapter;
pub mod agy;
mod auth;
mod claude;
mod claude_reasoning;
mod codex;
pub(crate) mod codex_chat_common;
pub mod codex_chat_history;
mod codex_chat_tool_history;
pub(crate) mod codex_compaction;
pub mod codex_oauth_auth;
pub(crate) mod codex_responses_arguments;
pub(crate) mod codex_responses_sse;
pub mod copilot_auth;
pub mod copilot_auto;
pub mod copilot_model_map;
pub(crate) mod copilot_responses;
mod gemini;
pub(crate) mod gemini_schema;
pub mod gemini_shadow;
pub(crate) mod inline_think;
pub(crate) mod reasoning_bridge;
pub(crate) mod responses_late_arguments;
pub mod streaming;
pub mod streaming_codex_anthropic;
pub mod streaming_codex_chat;
pub mod streaming_codex_gemini;
pub mod streaming_gemini;
pub mod streaming_responses;
pub mod transform;
pub mod transform_codex_anthropic;
pub mod transform_codex_chat;
pub mod transform_codex_chat_gemini_schema;
pub mod transform_codex_chat_moonshot_schema;
pub mod transform_codex_gemini;
pub mod transform_codex_responses_kimi_history;
pub mod transform_codex_responses_namespace;
pub mod transform_codex_responses_reorder;
pub mod transform_codex_responses_xai_sanitize;
pub mod transform_gemini;
pub mod transform_native_responses;
pub mod transform_responses;
pub mod xai_oauth_auth;

use crate::app_config::AppType;

pub const CHATGPT_CODEX_BASE_URL: &str = "https://chatgpt.com/backend-api/codex";
pub const XAI_API_BASE_URL: &str = "https://api.x.ai/v1";

/// OpenAI 兼容端点的版本段只认 /v 加数字，例如智谱的 /api/paas/v4。
pub(crate) fn ends_with_version_segment(base_url: &str) -> bool {
    let path = base_url
        .split(['?', '#'])
        .next()
        .unwrap_or_default()
        .trim_end_matches('/');
    !is_origin_only_url(path)
        && path
            .rsplit_once('/')
            .and_then(|(_, last)| last.strip_prefix('v'))
            .is_some_and(|digits| !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()))
}

/// 上游是不是 Mistral 官方 API。只认 `api.mistral.ai` 这个主机：名字、路径或
/// 模型名里带 "mistral" 的中转站不算，它们照各自的协议处理。
pub fn is_mistral_api(base_url: &str) -> bool {
    url::Url::parse(base_url).is_ok_and(|url| url.host_str() == Some("api.mistral.ai"))
}

/// 上游主机是 `suffixes` 里的某一个，或是它的子域名（按标签边界比，不按子串）。
/// 解析不了或没有主机时为 false。
fn url_host_is_or_under(base_url: &str, suffixes: &[&str]) -> bool {
    let Ok(url) = url::Url::parse(base_url.trim()) else {
        return false;
    };
    let Some(host) = url.host_str() else {
        return false;
    };
    let host = host.to_ascii_lowercase();
    suffixes.iter().any(|suffix| {
        host == *suffix
            || host
                .strip_suffix(suffix)
                .is_some_and(|prefix| prefix.ends_with('.'))
    })
}

// 公开导出
pub use adapter::ProviderAdapter;
pub use auth::{AuthInfo, AuthStrategy};
pub use claude::{
    claude_api_format_needs_transform, get_claude_api_format,
    normalize_anthropic_messages_for_provider, transform_claude_request_for_api_format,
    ClaudeAdapter,
};
pub use codex::CodexAdapter;
pub use codex::{
    apply_codex_chat_upstream_model, apply_codex_upstream_model, codex_provider_upstream_model,
    codex_stack_upstream_rejects_web_search, inject_codex_chat_prompt_cache_key,
    is_codex_official_provider, is_codex_responses_endpoint,
    provider_needs_responses_late_arguments_repair, provider_needs_responses_namespace_flatten,
    provider_needs_xai_responses_sanitize, resolve_codex_catalog_tool_profile,
    resolve_codex_chat_reasoning_config, should_convert_codex_responses_to_anthropic,
    should_convert_codex_responses_to_chat, should_convert_codex_responses_to_gemini_native,
    strip_codex_hosted_web_search, strip_codex_openai_only_request_fields,
};
pub(crate) use codex::{
    codex_configuration_update_effort, has_explicit_codex_third_party_upstream, is_origin_only_url,
};
pub use gemini::GeminiAdapter;

/// 供应商类型枚举
///
/// 区分不同供应商的具体实现方式，决定认证和请求处理逻辑。
/// 比 AppType 更细粒度，支持同一 AppType 下的多种变体。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProviderType {
    /// Anthropic 官方 API (x-api-key + anthropic-version)
    Claude,
    /// Claude 中转服务 (仅 Bearer 认证，无 x-api-key)
    ClaudeAuth,
    /// Google Gemini API (x-goog-api-key)
    Gemini,
    /// Google Gemini CLI (OAuth Bearer)
    GeminiCli,
    /// OpenRouter（已支持 Claude Code 兼容接口，默认透传；保留旧转换逻辑备用）
    OpenRouter,
    /// GitHub Copilot (OAuth + Copilot Token；Anthropic 模型支持原生 `/v1/messages` 透传，其余走 OpenAI/Responses 转换)
    GitHubCopilot,
    /// OpenAI Codex (ChatGPT Plus/Pro OAuth，需要 Anthropic ↔ Responses API 转换)
    CodexOAuth,
    /// xAI Grok OAuth（需要 Anthropic ↔ Responses API 转换）
    XaiOAuth,
}

/// 根据 AppType 获取对应的适配器
pub fn get_adapter(app_type: &AppType) -> Option<Box<dyn ProviderAdapter>> {
    Some(match app_type {
        AppType::Claude | AppType::ClaudeDesktop => Box::new(ClaudeAdapter::new()),
        AppType::Codex => Box::new(CodexAdapter::new()),
        AppType::Gemini => Box::new(GeminiAdapter::new()),
        AppType::Agy => Box::new(agy::AgyAdapter::new()),
        AppType::GrokBuild => Box::new(CodexAdapter::new()),
        AppType::OpenCode | AppType::OpenClaw | AppType::Hermes => Box::new(CodexAdapter::new()),
        AppType::Pi
        | AppType::Mcode
        | AppType::Kimi
        | AppType::Dsh
        | AppType::Omp
        | AppType::Copilot
        | AppType::WorkBuddy
        | AppType::Codebuddy => return None,
        AppType::ZCode | AppType::Qoder | AppType::StepCode => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mistral_api_is_only_the_official_host() {
        // 官方域名（含带路径 / 大小写差异 / 首尾空白的写法）。
        assert!(is_mistral_api("https://api.mistral.ai/v1"));
        assert!(is_mistral_api("https://api.mistral.ai"));
        assert!(is_mistral_api("https://API.MISTRAL.AI/v1/chat/completions"));
        assert!(is_mistral_api(" https://api.mistral.ai/v1\n"));

        // 其他网关、相似域名、路径里带官方域名的中转、非法 URL 都不算。
        assert!(!is_mistral_api("https://api.deepseek.com"));
        assert!(!is_mistral_api("https://api.mistral.ai.example/v1"));
        assert!(!is_mistral_api("https://relay.example/api.mistral.ai"));
        assert!(!is_mistral_api("https://mistral-relay.example/v1"));
        assert!(!is_mistral_api("not a url"));
        assert!(!is_mistral_api(""));
    }
}
