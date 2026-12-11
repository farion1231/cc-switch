//! Codex 与 JoyCode 共用的 rollout 文件格式标识。
//!
//! 两个应用的会话目录结构和 JSONL 事件格式一致，但应用身份、游标命名与
//! 模型规则不同。这里只收敛这些共享差异点，具体解析仍留在各自模块。

use std::path::{Path, PathBuf};

const JOYCODE_CURSOR_PREFIX: &str = "joycode:";

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum RolloutApp {
    Codex,
    JoyCode,
}

impl RolloutApp {
    pub(crate) fn id(self) -> &'static str {
        match self {
            Self::Codex => "codex",
            Self::JoyCode => "joycode",
        }
    }

    pub(crate) fn config_dir(self) -> PathBuf {
        match self {
            Self::Codex => crate::codex_config::get_codex_config_dir(),
            Self::JoyCode => crate::joycode_config::config_dir(),
        }
    }

    pub(crate) fn session_roots(self) -> Vec<PathBuf> {
        let home = self.config_dir();
        vec![home.join("sessions"), home.join("archived_sessions")]
    }

    pub(crate) fn data_source(self) -> &'static str {
        match self {
            Self::Codex => "codex_session",
            Self::JoyCode => "joycode_session",
        }
    }

    pub(crate) fn session_provider(self) -> &'static str {
        match self {
            Self::Codex => "_codex_session",
            Self::JoyCode => "_joycode_session",
        }
    }

    /// 游标键：JoyCode 加前缀，避免与 Codex 的同名路径或线程游标混用。
    pub(crate) fn cursor_key(self, file: &Path) -> String {
        match self {
            Self::Codex => file.to_string_lossy().into_owned(),
            Self::JoyCode => format!("{JOYCODE_CURSOR_PREFIX}{}", file.display()),
        }
    }

    /// 该游标是否属于当前应用。
    pub(crate) fn owns_cursor(self, cursor: &str) -> bool {
        cursor.starts_with(JOYCODE_CURSOR_PREFIX) == (self == Self::JoyCode)
    }

    /// Codex 记录归一化后的模型名，JoyCode 保留原始模型名。
    pub(crate) fn logged_model(self, model: &str) -> String {
        match self {
            Self::Codex => normalize_codex_model(model),
            Self::JoyCode => model.to_owned(),
        }
    }

    pub(crate) fn uses_codex_pricing(self) -> bool {
        self == Self::Codex
    }
}

/// 归一化 Codex 模型名。
///
/// 处理规则（按顺序）：
/// 1. 转小写：`GLM-4.6` → `glm-4.6`
/// 2. 剥离 provider 前缀：`openai/gpt-5.4` → `gpt-5.4`
/// 3. 剥离 ISO 日期后缀：`gpt-5.4-2026-03-05` → `gpt-5.4`
/// 4. 剥离紧凑日期后缀：`gpt-5.4-20260305` → `gpt-5.4`
pub(crate) fn normalize_codex_model(raw: &str) -> String {
    // Step 1: 小写
    let mut name = raw.to_lowercase();

    // Step 2: 剥离 "provider/" 前缀（如 openai/, azure/）
    if let Some(pos) = name.rfind('/') {
        name = name[pos + 1..].to_string();
    }

    // Step 3: 剥离 ISO 日期后缀 -YYYY-MM-DD（正好 11 字符）
    if name.len() > 11 && name.is_char_boundary(name.len() - 11) {
        let suffix = &name[name.len() - 11..];
        if suffix.is_ascii()
            && suffix.as_bytes()[0] == b'-'
            && suffix[1..5].chars().all(|c| c.is_ascii_digit())
            && suffix.as_bytes()[5] == b'-'
            && suffix[6..8].chars().all(|c| c.is_ascii_digit())
            && suffix.as_bytes()[8] == b'-'
            && suffix[9..11].chars().all(|c| c.is_ascii_digit())
        {
            name.truncate(name.len() - 11);
        }
    }

    // Step 4: 剥离紧凑日期后缀 -YYYYMMDD（正好 9 字符）
    if name.len() > 9 {
        let parts: Vec<&str> = name.rsplitn(2, '-').collect();
        if parts.len() == 2 {
            if let Some(suffix) = parts.first() {
                if suffix.len() == 8 && suffix.chars().all(|c| c.is_ascii_digit()) {
                    name = parts[1].to_string();
                }
            }
        }
    }

    name
}
