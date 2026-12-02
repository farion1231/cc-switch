//! Pure provider protocol transformation, streaming, and schema codec modules.

pub mod codex_chat_common;
pub mod codex_chat_history;
pub mod codex_chat_tool_history;
pub mod codex_compaction;
pub mod codex_responses_arguments;
pub mod codex_responses_sse;
pub mod copilot_responses;
pub mod gemini_schema;
pub mod gemini_shadow;
pub mod inline_think;
pub mod reasoning_bridge;
pub mod responses_late_arguments;
pub mod streaming;
pub mod streaming_codex_anthropic;
pub mod streaming_codex_chat;
pub mod streaming_gemini;
pub mod streaming_responses;
pub mod transform;
pub mod transform_codex_anthropic;
pub mod transform_codex_chat;
pub mod transform_codex_chat_gemini_schema;
pub mod transform_codex_chat_moonshot_schema;
pub mod transform_codex_responses_kimi_history;
pub mod transform_codex_responses_namespace;
pub mod transform_codex_responses_reorder;
pub mod transform_codex_responses_xai_sanitize;
pub mod transform_gemini;
pub mod transform_responses;

pub const CHATGPT_CODEX_BASE_URL: &str = "https://chatgpt.com/backend-api/codex";
pub const XAI_API_BASE_URL: &str = "https://api.x.ai/v1";

/// 上游是不是 Mistral 官方 API。只认 `api.mistral.ai` 这个主机：名字、路径或
/// 模型名里带 "mistral" 的中转站不算，它们照各自的协议处理。
pub fn is_mistral_api(base_url: &str) -> bool {
    url::Url::parse(base_url).is_ok_and(|url| url.host_str() == Some("api.mistral.ai"))
}

/// 上游主机是 `suffixes` 里的某一个，或是它的子域名（按标签边界比，不按子串）。
/// 解析不了或没有主机时为 false。
pub(crate) fn url_host_is_or_under(base_url: &str, suffixes: &[&str]) -> bool {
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
