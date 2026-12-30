//! 成功和错误各返回一份 JSON，错误另外向 stderr 写一行提示。

use super::super::search::IndexError;
use serde::Serialize;
use std::io::Write;

pub(super) const SCHEMA_VERSION: u8 = 3;

#[derive(Debug, Serialize)]
pub(super) struct CliError {
    code: &'static str,
    message: &'static str,
    #[serde(skip)]
    exit: i32,
}

impl CliError {
    pub fn usage(message: &'static str) -> Self {
        Self {
            code: "usage",
            message,
            exit: 2,
        }
    }

    pub fn internal(message: &'static str) -> Self {
        Self {
            code: "internal",
            message,
            exit: 1,
        }
    }

    pub fn extended_index_disabled() -> Self {
        Self {
            code: "extended_index_disabled",
            message: r#"enable "Index tool summaries and subagent conversations" in Sessions, or pass {in: "text"} to search only main conversations"#,
            exit: 3,
        }
    }

    pub fn not_found() -> Self {
        Self {
            code: "not_found",
            message: "the source is missing or the excerpt changed or became ambiguous, refresh the index in CC Switch",
            exit: 4,
        }
    }

    pub fn write(&self, stdout: &mut dyn Write, stderr: &mut dyn Write) -> i32 {
        let doc = serde_json::json!({"schemaVersion": SCHEMA_VERSION, "error": self});
        let _ = writeln!(stdout, "{doc}");
        let _ = writeln!(
            stderr,
            "cc-switch-sessions: {}: {}",
            self.code, self.message
        );
        self.exit
    }
}

impl From<IndexError> for CliError {
    fn from(error: IndexError) -> Self {
        match error {
            IndexError::Disabled => Self {
                code: "content_search_disabled",
                message: "enable session content search in CC Switch first",
                exit: 3,
            },
            IndexError::NotBuilt => Self {
                code: "index_not_built",
                message: "open Sessions in CC Switch and let indexing finish",
                exit: 3,
            },
            error if error.is_busy() => Self {
                code: "index_busy",
                message: "the index is busy, retry shortly",
                exit: 5,
            },
            IndexError::Newer { .. } => Self {
                code: "index_newer",
                message: "update cc-switch-sessions to match the index version",
                exit: 6,
            },
            _ => Self::internal("cannot read the session index"),
        }
    }
}
