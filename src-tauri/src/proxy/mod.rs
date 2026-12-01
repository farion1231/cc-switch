//! 代理服务器模块
//!
//! 提供本地HTTP代理服务，支持多Provider故障转移和请求透传

mod browser_guard;
pub mod circuit_breaker;
mod codex_models_passthrough;
pub(crate) mod codex_quota_protection;
pub mod copilot_auto_session;
pub mod error;
pub(crate) mod failover_switch;
pub(crate) mod forwarder;
pub mod handler_context;
mod handlers;
pub mod http_client;
pub mod hyper_client;
pub(crate) mod loopback_probe;
pub mod media_sanitizer;
pub mod model_mapper;
pub mod provider_router;
pub mod providers;
pub mod response_processor;
pub(crate) mod server;
pub(crate) mod switch_lock;
pub(crate) mod types;
pub(crate) mod upstream_guard;
pub(crate) mod upstream_pool;
pub mod usage;

#[cfg(test)]
mod tests_issue_7271;

// Pure protocol/codec modules extracted to the Layer 1 `cc-switch-proxy-codec` crate.
pub use cc_switch_proxy_codec::body_filter;
pub use cc_switch_proxy_codec::cache_injector;
use cc_switch_proxy_codec::classifier_guard;
pub(crate) use cc_switch_proxy_codec::content_encoding;
pub use cc_switch_proxy_codec::copilot_optimizer;
pub use cc_switch_proxy_codec::error_mapper;
pub use cc_switch_proxy_codec::gemini_url;
pub use cc_switch_proxy_codec::handler_config;
pub(crate) use cc_switch_proxy_codec::json_canonical;
pub use cc_switch_proxy_codec::log_codes;
pub use cc_switch_proxy_codec::opaque_state_rectifier;
pub use cc_switch_proxy_codec::privacy_filter;
pub use cc_switch_proxy_codec::session;
pub(crate) use cc_switch_proxy_codec::sse;
pub use cc_switch_proxy_codec::thinking_budget_rectifier;
pub use cc_switch_proxy_codec::thinking_optimizer;
pub use cc_switch_proxy_codec::thinking_rectifier;
pub(crate) use cc_switch_proxy_codec::tool_media;

pub use circuit_breaker::CircuitBreakerConfig;
pub use error::ProxyError;
pub use session::extract_session_id;
