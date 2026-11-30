//! Antigravity 适配器：路由模式下把 agy 的请求原样转给路由那家。
//!
//! agy 只讲两种上游协议，代理不转格式：
//! - genai（Gemini 原生）：和直连时 agy 发出去的一样，带 `Authorization: Bearer` 和
//!   `x-goog-api-key` 两个头（直连时后一个由 `live::project::agy` 写进网关的请求头）；
//! - openai（Chat Completions）：只带 `Authorization: Bearer`。
//!
//! 地址按直连的规则处理：去掉末尾的 `/v1beta` 或 `/v1`，再拼 agy 请求里的 `/v1beta/...` 或
//! `/v1/...`；没填地址用 Google 自己的 Gemini API。行里用户配的请求头由转发层另外加上
//! （[`upstream_headers`]）。

use super::{AuthInfo, AuthStrategy, ProviderAdapter};
use crate::live::project::agy::{
    gateway_url, row_custom_headers, row_wire_protocol, GOOGLE_GEMINI_API_URL, GOOG_API_KEY_HEADER,
    WIRE_OPENAI,
};
use crate::provider::Provider;
use crate::proxy::error::ProxyError;

pub struct AgyAdapter;

impl AgyAdapter {
    pub fn new() -> Self {
        Self
    }
}

impl Default for AgyAdapter {
    fn default() -> Self {
        Self::new()
    }
}

fn env_text<'a>(provider: &'a Provider, key: &str) -> Option<&'a str> {
    provider
        .settings_config
        .get("env")?
        .get(key)?
        .as_str()
        .map(str::trim)
        .filter(|text| !text.is_empty())
}

/// 行里用户配的请求头。路由模式下加到上游请求上，同名的盖过适配器发的（比如用户自己填的
/// `x-goog-api-key`，直连时也是用户的为准）。
pub fn upstream_headers(provider: &Provider) -> Vec<(String, String)> {
    row_custom_headers(&provider.settings_config)
}

impl ProviderAdapter for AgyAdapter {
    fn name(&self) -> &'static str {
        "Antigravity"
    }

    fn extract_base_url(&self, provider: &Provider) -> Result<String, ProxyError> {
        Ok(gateway_url(
            env_text(provider, "GOOGLE_GEMINI_BASE_URL").unwrap_or(GOOGLE_GEMINI_API_URL),
        ))
    }

    fn extract_auth(&self, provider: &Provider) -> Option<AuthInfo> {
        let key = env_text(provider, "GEMINI_API_KEY")?.to_string();
        let strategy = if row_wire_protocol(&provider.settings_config) == WIRE_OPENAI {
            AuthStrategy::Bearer
        } else {
            AuthStrategy::Google
        };
        Some(AuthInfo::new(key, strategy))
    }

    fn build_url(&self, base_url: &str, endpoint: &str) -> String {
        format!(
            "{}/{}",
            base_url.trim_end_matches('/'),
            endpoint.trim_start_matches('/')
        )
    }

    fn get_auth_headers(
        &self,
        auth: &AuthInfo,
    ) -> Result<Vec<(http::HeaderName, http::HeaderValue)>, ProxyError> {
        use super::adapter::auth_header_value as hv;
        let mut headers = vec![(
            http::header::AUTHORIZATION,
            hv(&format!("Bearer {}", auth.api_key))?,
        )];
        if auth.strategy == AuthStrategy::Google {
            headers.push((
                http::HeaderName::from_static(GOOG_API_KEY_HEADER),
                hv(&auth.api_key)?,
            ));
        }
        Ok(headers)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn row(settings: serde_json::Value) -> Provider {
        Provider::with_id("relay".into(), "Relay".into(), settings, None)
    }

    fn header_names(provider: &Provider) -> Vec<String> {
        let adapter = AgyAdapter::new();
        let auth = adapter.extract_auth(provider).unwrap();
        adapter
            .get_auth_headers(&auth)
            .unwrap()
            .into_iter()
            .map(|(name, _)| name.to_string())
            .collect()
    }

    #[test]
    fn urls_follow_the_direct_gateway_rules() {
        let adapter = AgyAdapter::new();
        let relay = row(json!({"env": {"GEMINI_API_KEY": "k",
            "GOOGLE_GEMINI_BASE_URL": "https://relay.test/v1beta/"}}));
        let base = adapter.extract_base_url(&relay).unwrap();
        assert_eq!(
            adapter.build_url(&base, "/v1beta/models/m:streamGenerateContent?alt=sse"),
            "https://relay.test/v1beta/models/m:streamGenerateContent?alt=sse"
        );
        let deepseek = row(json!({"env": {"GEMINI_API_KEY": "k",
            "GOOGLE_GEMINI_BASE_URL": "https://api.deepseek.com/v1"},
            "gateway": {"wireProtocol": "openai"}}));
        let base = adapter.extract_base_url(&deepseek).unwrap();
        assert_eq!(
            adapter.build_url(&base, "/v1/chat/completions"),
            "https://api.deepseek.com/v1/chat/completions"
        );
        let google = row(json!({"env": {"GEMINI_API_KEY": "k"}}));
        assert_eq!(
            adapter.extract_base_url(&google).unwrap(),
            GOOGLE_GEMINI_API_URL
        );
    }

    #[test]
    fn genai_sends_both_key_headers_and_openai_only_bearer() {
        let genai = row(json!({"env": {"GEMINI_API_KEY": "k"}}));
        assert_eq!(header_names(&genai), ["authorization", "x-goog-api-key"]);
        let openai = row(json!({"env": {"GEMINI_API_KEY": "k"},
            "gateway": {"wireProtocol": "openai"}}));
        assert_eq!(header_names(&openai), ["authorization"]);
        assert!(AgyAdapter::new()
            .extract_auth(&row(json!({"env": {"GEMINI_API_KEY": " "}})))
            .is_none());
    }

    #[test]
    fn user_headers_are_trimmed_and_blank_ones_dropped() {
        let relay = row(json!({"env": {"GEMINI_API_KEY": "k"},
            "gateway": {"customHeaders": {" X-Team ": " 1 ", "x-empty": " ", "": "v"}}}));
        assert_eq!(
            upstream_headers(&relay),
            [("X-Team".to_string(), "1".to_string())]
        );
    }
}
