//! MCP (Model Context Protocol) 服务器管理模块
//!
//! 本模块负责 MCP 服务器配置的验证、同步和导入导出。
//!
//! ## 模块结构
//!
//! - `validation` - 服务器配置验证
//! - `json_file` - 通用 JSON 配置文件读写辅助
//! - `agy` - Antigravity MCP 同步和导入
//! - `claude` - Claude MCP 同步和导入
//! - `codebuddy` - CodeBuddy MCP 同步和导入
//! - `codex` - Codex MCP 同步和导入（含 TOML 转换）
//! - `copilot` - GitHub Copilot CLI MCP 同步和导入
//! - `dsh` - DeepSeek Harness MCP 同步和导入
//! - `gemini` - Gemini MCP 同步和导入
//! - `grokbuild` - Grok Build MCP 同步和导入
//! - `hermes` - Hermes MCP 同步和导入
//! - `kimi` - Kimi Code MCP 同步和导入
//! - `mcode` - MiniMax Code MCP 同步和导入
//! - `omp` - Oh My Pi MCP 同步和导入
//! - `opencode` - OpenCode MCP 同步和导入（含 local/remote 格式转换）
//! - `pi` - Pi MCP 同步和导入
//! - `qoder` - Qoder MCP 同步和导入
//! - `vscode` - VS Code 用户级 mcp.json 导入（只导入，不写回）
//! - `workbuddy` - WorkBuddy MCP 同步和导入
//! - `zcode` - ZCode MCP 同步和导入（标准 stdio 格式，直接透传）

pub mod agy;
mod claude;
mod codex;
pub(crate) mod dsh;
mod gemini;
mod grokbuild;
mod hermes;
mod json_file;
pub(crate) mod omp;
mod opencode;
pub(crate) mod validation;

// 重新导出公共 API
pub use claude::{import_from_claude, remove_server_from_claude, sync_single_server_to_claude};
pub use codex::{import_from_codex, remove_server_from_codex, sync_single_server_to_codex};
pub use gemini::{import_from_gemini, remove_server_from_gemini, sync_single_server_to_gemini};
pub use grokbuild::{
    adopt_imported_desktop_server, import_from_grokbuild, remove_server_from_grokbuild,
    sync_single_server_to_grokbuild,
};
pub use hermes::{import_from_hermes, remove_server_from_hermes, sync_single_server_to_hermes};
pub use omp::{remove_server_from_omp, sync_single_server_to_omp};
pub use opencode::{
    import_from_opencode, remove_server_from_opencode, sync_single_server_to_opencode,
};
pub use zcode::{import_from_zcode, remove_server_from_zcode, sync_single_server_to_zcode};

/// 导入范围：`None` 导入文件里的全部条目，`Some` 只导入列出的名字（MCP 页勾选导入）
pub(crate) type ImportSelection<'a> = Option<&'a std::collections::HashSet<String>>;

/// 这个名字不在勾选范围里，导入时整条跳过（连「已有同名、只勾上这个应用」也不做）
pub(crate) fn outside_selection(selection: ImportSelection<'_>, id: &str) -> bool {
    selection.is_some_and(|ids| !ids.contains(id))
}

pub(crate) mod codebuddy;
pub(crate) mod copilot;
pub(crate) mod kimi;
pub(crate) mod mcode;
pub(crate) mod pi;
pub(crate) mod stepcode;
pub(crate) mod vscode;
pub(crate) mod workbuddy;
pub(crate) mod zcode;

pub mod qoder;

pub use stepcode::remove_server_from_stepcode;
