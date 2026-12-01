//! Layer 1 pure proxy protocol/codec crate for CC Switch.
//!
//! Contains pure request/response transformations, SSE framing, streaming
//! converters, privacy filtering, thinking rectifiers/optimizer, content
//! encoding, usage parsing, and proxy error definitions with zero Tauri,
//! SQLite, or OS-specific GUI dependencies.

pub mod body_filter;
pub mod cache_injector;
pub mod classifier_guard;
pub mod content_encoding;
pub mod copilot_optimizer;
pub mod error;
pub mod error_mapper;
pub mod gemini_url;
pub mod handler_config;
pub mod json_canonical;
pub mod log_codes;
pub mod opaque_state_rectifier;
pub mod privacy_filter;
pub mod providers;
pub mod session;
pub mod sse;
pub mod thinking_budget_rectifier;
pub mod thinking_optimizer;
pub mod thinking_rectifier;
pub mod tool_media;
pub mod usage;

pub use cc_switch_core::proxy_types as types;
pub use error::ProxyError;
pub use session::extract_session_id;
