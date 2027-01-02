mod ade;
mod agy_account;
mod auth;
mod balance;
mod claude_account;
mod codebuddy_account;
mod codex_oauth;
mod coding_plan;
mod config;
mod copilot;
mod copilot_vscode;
mod custom_icon;
mod deeplink;
mod desktop_app;
mod dsh;
mod env;
mod failover;
mod global_proxy;
mod grokbuild_desktop_account;
mod hermes;
mod import_export;
mod kimi_oauth;
mod mcp;
pub(crate) mod misc;
mod model_fetch;
pub(crate) mod official_cards_sync;
mod omo;
mod omp;
mod openclaw;
mod pi;
mod plugin;
mod plugin_manager;
mod profile;
mod prompt;
mod provider;
mod proxy;
mod qoder;
mod qoder_auth;
mod session_manager;
mod settings;
pub mod skill;
mod stepcode;
mod stepcode_account;
mod stream_check;
mod subscription;
mod sync_support;
pub(crate) mod terminal_launch;
mod xai_oauth;

mod s3_sync;
mod usage;
mod webdav_sync;
mod workbuddy_account;
mod workspace;
mod zcode;

#[cfg(test)]
mod provider_concurrency_tests;
#[cfg(test)]
mod startup_tests;

pub use ade::*;
pub use agy_account::*;
pub use auth::*;
pub use balance::*;
pub use claude_account::*;
pub use codebuddy_account::*;
pub use codex_oauth::*;
pub use coding_plan::*;
pub use config::*;
pub use copilot::*;
pub use copilot_vscode::*;
pub use custom_icon::*;
pub use deeplink::*;
pub use desktop_app::*;
pub use dsh::*;
pub use env::*;
pub use failover::*;
pub use global_proxy::*;
pub use grokbuild_desktop_account::*;
pub use hermes::*;
pub use import_export::*;
pub use kimi_oauth::*;
pub use mcp::*;
pub use misc::*;
pub use model_fetch::*;
pub use omo::*;
pub(crate) use omp::*;
pub use openclaw::*;
pub(crate) use pi::*;
pub use plugin::*;
pub use plugin_manager::*;
pub use profile::*;
pub use prompt::*;
pub use provider::*;
pub use proxy::*;
pub use qoder::*;
pub use qoder_auth::*;
pub use session_manager::*;
pub use settings::*;
pub use skill::*;
pub(crate) use stepcode::*;
pub use stepcode_account::*;
pub use stream_check::*;
pub use subscription::*;
pub use terminal_launch::*;
pub use xai_oauth::*;

pub use s3_sync::*;
pub use usage::*;
pub use webdav_sync::*;
pub use workbuddy_account::*;
pub use workspace::*;
pub use zcode::*;

/// 同步命令在 Tauri 2 里跑在主线程上：要等数据库连接锁（或等切换锁，切换时要拿库）的
/// 命令放到阻塞线程池里跑，否则会话同步占着连接锁时整个窗口和托盘都跟着卡住。
/// 同 `usage.rs` 的 `run_db_query`，只是闭包拿 `AppState`（服务层大多收它）、错误是 `String`。
async fn run_db_task<T, E, F>(
    state: &tauri::State<'_, crate::store::AppState>,
    task: F,
) -> Result<T, String>
where
    T: Send + 'static,
    E: Into<String> + Send + 'static,
    F: FnOnce(&crate::store::AppState) -> Result<T, E> + Send + 'static,
{
    let state = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || task(&state))
        .await
        .map_err(|error| format!("数据库任务失败: {error}"))?
        .map_err(Into::into)
}

#[cfg(not(target_os = "windows"))]
pub(crate) use misc::tool_discovery::{cached_login_shell_path, merge_path_segments};
#[cfg(target_os = "windows")]
pub(crate) use misc::tool_process::run_in_tool_wsl_distro;
pub(crate) use misc::tool_process::{
    detected_tool_command, is_safe_tool_command_arg, locate_detected_tool,
    run_detected_tool_command_with_timeout, terminate_child_tree, AGY_CONFIG_DIR_ENV,
};
pub(crate) use misc::tool_version::local_tool_version;

// Shared CLI policy for native runtime callers outside the commands module.
pub(crate) use misc::tool_discovery::{agy_installation_is_runnable, CliLookupError};
pub(crate) use misc::tool_process::{locate_cli_for_cc_switch_typed, CommandDeadline};
#[cfg(target_os = "windows")]
pub(crate) use misc::windows_shell_compatible_path;
