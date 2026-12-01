//! Core Layer 0 crate for CC Switch.
//!
//! Contains pure domain DTOs, [`AppError`], synchronization recovery helpers,
//! and URL/secret log-redaction primitives with zero Tauri, HTTP, or GUI/OS
//! dependencies.

pub mod error;
pub mod provider_config;
pub mod proxy_types;
pub mod redact;
pub mod sync_utils;

pub use error::{format_skill_error, AppError};
pub use provider_config::{CodexChatReasoningConfig, LocalProxyRequestOverrides};
pub use redact::{
    error_for_log, redact_known_secrets, redact_known_secrets_strict, redact_url_for_log,
    redact_url_for_log_with_secrets, redact_url_origin_for_log, url_for_log,
    url_for_log_with_secrets, RedactedUrl,
};
pub use sync_utils::{lock_file_operation, resume_after_rollback, MutexExt};
