use std::path::Path;
use std::sync::PoisonError;

use thiserror::Error;

#[derive(Debug, Error)]
pub enum AppError {
    #[error("配置错误: {0}")]
    Config(String),
    #[error("无效输入: {0}")]
    InvalidInput(String),
    /// Native files changed after CC Switch last read them.
    #[error("并发冲突: {0}")]
    Conflict(String),
    #[error("IO 错误: {path}: {source}")]
    Io {
        path: String,
        #[source]
        source: std::io::Error,
    },
    #[error("{context}: {source}")]
    IoContext {
        context: String,
        #[source]
        source: std::io::Error,
    },
    #[error("JSON 解析错误: {path}: {source}")]
    Json {
        path: String,
        #[source]
        source: serde_json::Error,
    },
    #[error("JSON 序列化失败: {source}")]
    JsonSerialize {
        #[source]
        source: serde_json::Error,
    },
    #[error("TOML 解析错误: {path}: {source}")]
    Toml {
        path: String,
        #[source]
        source: toml::de::Error,
    },
    #[error("锁获取失败: {0}")]
    Lock(String),
    #[error("MCP 校验失败: {0}")]
    McpValidation(String),
    #[error("{0}")]
    Message(String),
    #[error("HTTP {status}: {body}")]
    HttpStatus { status: u16, body: String },
    #[error("{zh} ({en})")]
    Localized {
        key: &'static str,
        zh: String,
        en: String,
    },
    #[error("数据库错误: {0}")]
    Database(String),
    #[error("OMO 配置文件不存在")]
    OmoConfigNotFound,
    #[error("所有供应商已熔断，无可用渠道")]
    AllProvidersCircuitOpen,
    #[error("未配置供应商")]
    NoProvidersConfigured,
}

impl AppError {
    pub fn io(path: impl AsRef<Path>, source: std::io::Error) -> Self {
        Self::Io {
            path: path.as_ref().display().to_string(),
            source,
        }
    }

    pub fn json(path: impl AsRef<Path>, source: serde_json::Error) -> Self {
        Self::Json {
            path: path.as_ref().display().to_string(),
            source,
        }
    }

    pub fn toml(path: impl AsRef<Path>, source: toml::de::Error) -> Self {
        Self::Toml {
            path: path.as_ref().display().to_string(),
            source,
        }
    }

    pub fn localized(key: &'static str, zh: impl Into<String>, en: impl Into<String>) -> Self {
        Self::Localized {
            key,
            zh: zh.into(),
            en: en.into(),
        }
    }
}

impl<T> From<PoisonError<T>> for AppError {
    fn from(err: PoisonError<T>) -> Self {
        Self::Lock(err.to_string())
    }
}

#[cfg(feature = "rusqlite")]
impl From<rusqlite::Error> for AppError {
    fn from(err: rusqlite::Error) -> Self {
        Self::Database(err.to_string())
    }
}

impl From<AppError> for String {
    fn from(err: AppError) -> Self {
        err.to_string()
    }
}

impl serde::Serialize for AppError {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        serializer.serialize_str(&self.to_string())
    }
}

/// 格式化为 JSON 错误字符串，前端可解析为结构化错误
pub fn format_skill_error(
    code: &str,
    context: &[(&str, &str)],
    suggestion: Option<&str>,
) -> String {
    use serde_json::json;

    let mut ctx_map = serde_json::Map::new();
    for (key, value) in context {
        ctx_map.insert(key.to_string(), json!(value));
    }

    let error_obj = json!({
        "code": code,
        "context": ctx_map,
        "suggestion": suggestion,
    });

    serde_json::to_string(&error_obj).unwrap_or_else(|_| {
        // 如果 JSON 序列化失败，返回简单格式
        format!("ERROR:{code}")
    })
}

#[cfg(test)]
mod tests {
    use super::{format_skill_error, AppError};

    fn every_variant() -> Vec<AppError> {
        let io = || std::io::Error::new(std::io::ErrorKind::NotFound, "missing");
        let json = || serde_json::from_str::<serde_json::Value>("{").unwrap_err();
        vec![
            AppError::Config("c".into()),
            AppError::InvalidInput("i".into()),
            AppError::Conflict("x".into()),
            AppError::io("/tmp/a", io()),
            AppError::IoContext {
                context: "ctx".into(),
                source: io(),
            },
            AppError::json("/tmp/a.json", json()),
            AppError::JsonSerialize { source: json() },
            AppError::toml(
                "/tmp/a.toml",
                toml::from_str::<toml::Value>("=").unwrap_err(),
            ),
            AppError::Lock("l".into()),
            AppError::McpValidation("m".into()),
            AppError::Message("{\"code\":\"SKILL_NOT_FOUND\"}".into()),
            AppError::HttpStatus {
                status: 502,
                body: "bad".into(),
            },
            AppError::localized("k", "中文", "english"),
            AppError::Database("d".into()),
            AppError::OmoConfigNotFound,
            AppError::AllProvidersCircuitOpen,
            AppError::NoProvidersConfigured,
        ]
    }

    #[test]
    fn serialize_and_into_string_match_display_for_every_variant() {
        for err in every_variant() {
            let message = err.to_string();
            assert_eq!(
                serde_json::to_value(&err).unwrap(),
                serde_json::Value::String(message.clone()),
                "{message}"
            );
            assert_eq!(String::from(err), message);
        }
    }

    #[test]
    fn poison_error_converts_to_lock_error() {
        let mutex = std::sync::Mutex::new(1);
        let _ = std::panic::catch_unwind(|| {
            let _guard = mutex.lock().unwrap();
            panic!("poison");
        });
        let err = AppError::from(mutex.lock().unwrap_err());
        assert!(matches!(err, AppError::Lock(_)));
        assert!(err.to_string().starts_with("锁获取失败: "));
    }

    #[cfg(feature = "rusqlite")]
    #[test]
    fn rusqlite_error_converts_to_database_error() {
        let err = AppError::from(rusqlite::Error::QueryReturnedNoRows);
        assert!(matches!(err, AppError::Database(_)));
        assert!(err.to_string().starts_with("数据库错误: "));
    }

    #[test]
    fn format_skill_error_encodes_structured_json() {
        let raw = format_skill_error(
            "SKILL_NOT_FOUND",
            &[("repo", "owner/repo"), ("branch", "main")],
            Some("check_network"),
        );
        let parsed: serde_json::Value = serde_json::from_str(&raw).unwrap();
        assert_eq!(parsed["code"], "SKILL_NOT_FOUND");
        assert_eq!(parsed["context"]["repo"], "owner/repo");
        assert_eq!(parsed["context"]["branch"], "main");
        assert_eq!(parsed["suggestion"], "check_network");

        let no_suggestion = format_skill_error("ERR", &[], None);
        let parsed_none: serde_json::Value = serde_json::from_str(&no_suggestion).unwrap();
        assert_eq!(parsed_none["code"], "ERR");
        assert!(parsed_none["suggestion"].is_null());
    }
}
