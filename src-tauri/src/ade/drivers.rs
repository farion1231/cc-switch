use super::types::{AdeAvailableApp, AdeProviderOption, ACTIVE_PROVIDER_SENTINEL};
use crate::app_config::AppType;
use crate::commands::misc::tool_discovery::{build_tool_search_paths, locate_cli_for_terminal};
use crate::commands::terminal_launch::{ade_global_proxy_env, prepare_headless_provider_env};
use crate::provider::Provider;
use crate::services::ProviderService;
use crate::store::AppState;
use regex::Regex;
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::LazyLock;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::Command;
use tokio::sync::watch;

static ANSI_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\x1b\[[0-9;?]*[ -/]*[@-~]").expect("valid ANSI regex"));

static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

/// Removes temporary config / catalog / prompt files when a CLI run finishes, errors, or cancels.
struct TempCleanup(Vec<PathBuf>);

impl Drop for TempCleanup {
    fn drop(&mut self) {
        for path in &self.0 {
            let _ = std::fs::remove_file(path);
        }
    }
}

fn unique_ade_temp_file(stem: &str, ext: &str) -> PathBuf {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.subsec_nanos())
        .unwrap_or_default();
    let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
    std::env::temp_dir().join(format!(
        "cc_switch_ade_{stem}_{}_{nanos:x}_{seq}.{ext}",
        std::process::id()
    ))
}

fn strip_ansi(input: &str) -> String {
    ANSI_RE.replace_all(input, "").into_owned()
}

/// Maps CLI-capable `AppType`s to their CLI tool name used by `tool_discovery`.
/// Pure GUI / daemon entries (`ClaudeDesktop`, `WorkBuddy`, `ZCode`, `OpenClaw`) return `None`.
pub fn cli_tool_for_app(app: &AppType) -> Option<&'static str> {
    match app {
        AppType::Claude => Some("claude"),
        AppType::Codex => Some("codex"),
        AppType::Gemini => Some("gemini"),
        AppType::GrokBuild => Some("grok"),
        AppType::OpenCode => Some("opencode"),
        AppType::Kimi => Some("kimi"),
        AppType::Pi => Some("pi"),
        AppType::Omp => Some("omp"),
        AppType::Agy => Some("agy"),
        AppType::Copilot => Some("copilot"),
        AppType::Qoder => Some(crate::qoder_config::cli_executable(
            crate::qoder_config::current_edition(),
        )),
        AppType::Dsh => Some("dsh"),
        AppType::Mcode => Some("mcode"),
        AppType::Hermes => Some("hermes"),
        AppType::Codebuddy => Some("codebuddy"),
        AppType::StepCode => Some("step"),
        AppType::ClaudeDesktop | AppType::WorkBuddy | AppType::ZCode | AppType::OpenClaw => None,
    }
}

fn locate_cli_executable(app: &AppType, tool: &str) -> Option<PathBuf> {
    if let Some(found) = locate_cli_for_terminal(tool) {
        return Some(found);
    }
    if *app == AppType::Qoder {
        let edition = crate::qoder_config::current_edition();
        let wrapper = crate::qoder_config::command(edition);
        if let Some(found) = locate_cli_for_terminal(wrapper) {
            return Some(found);
        }
    }
    #[cfg(target_os = "windows")]
    {
        for dir in build_tool_search_paths(tool) {
            let ps1 = dir.join(format!("{tool}.ps1"));
            if ps1.is_file() {
                return Some(ps1);
            }
        }
    }
    None
}

fn is_tool_installed(app: &AppType, tool: &str) -> bool {
    if locate_cli_executable(app, tool).is_some() {
        return true;
    }
    #[cfg(target_os = "windows")]
    {
        let lookup = if *app == AppType::Qoder {
            crate::qoder_config::command(crate::qoder_config::current_edition())
        } else {
            tool
        };
        if crate::commands::misc::wsl_distro_for_tool(lookup).is_some() {
            return true;
        }
    }
    false
}

fn active_mode_label(app: &AppType) -> String {
    if !app.spec().route_mode {
        return "direct".to_string();
    }
    if crate::mode::current::is_proxy(app) {
        "route".to_string()
    } else {
        "direct".to_string()
    }
}

fn check_provider_isolation(
    state: &AppState,
    app: &AppType,
    provider: &Provider,
    is_current: bool,
) -> (bool, Option<String>) {
    match app {
        AppType::Claude => {
            if is_current {
                return (true, None);
            }
            if crate::tray::provider_needs_routing(app, provider) {
                (
                    false,
                    Some("该供应商需要经过本地路由才能使用，请先切换为当前生效配置".to_string()),
                )
            } else if provider.has_official_category() {
                match crate::services::provider::claude_official::terminal_account(provider) {
                    Ok(_) => (true, None),
                    Err(e) => (false, Some(e.to_string())),
                }
            } else {
                (true, None)
            }
        }
        AppType::Codex => {
            if is_current {
                return (true, None);
            }
            match crate::services::provider::codex_terminal::terminal_launch(
                state.db.as_ref(),
                provider,
            ) {
                Ok(_) => (true, None),
                Err(e) => (false, Some(e.to_string())),
            }
        }
        AppType::Gemini => {
            if crate::tray::provider_needs_routing(app, provider) && !is_current {
                (
                    false,
                    Some("该供应商需要经过本地路由才能使用，请先切换为当前生效配置".to_string()),
                )
            } else {
                (true, None)
            }
        }
        AppType::Agy => match crate::services::provider::agy_direct::terminal_launch(provider) {
            Err(e) => (false, Some(e.to_string())),
            Ok(launch)
                if !launch.key_mode
                    && !is_current
                    && crate::services::provider::agy_direct::bound_account_id(provider)
                        .is_some() =>
            {
                (
                    false,
                    Some(
                        "Antigravity 非当前官方账号不支持多进程并存切换，请使用 Key 卡片或先切换账号"
                            .to_string(),
                    ),
                )
            }
            Ok(_) => (true, None),
        },
        AppType::Copilot => {
            match crate::services::provider::copilot_direct::terminal_launch(provider) {
                Ok(_) => (true, None),
                Err(e) => (false, Some(e.to_string())),
            }
        }
        AppType::OpenCode
        | AppType::Pi
        | AppType::Omp
        | AppType::StepCode
        | AppType::Kimi => {
            if provider
                .meta
                .as_ref()
                .and_then(|m| m.live_config_managed)
                == Some(false)
            {
                (
                    false,
                    Some("请先在供应商页将该卡片添加到客户端配置".to_string()),
                )
            } else if !is_current && first_model_from_provider(provider).is_none() {
                (
                    false,
                    Some("该供应商卡片未配置模型 ID，无法在独立进程中指定".to_string()),
                )
            } else {
                (true, None)
            }
        }
        AppType::GrokBuild
        | AppType::Qoder
        | AppType::Dsh
        | AppType::Mcode
        | AppType::Hermes
        | AppType::Codebuddy => {
            if is_current {
                (true, None)
            } else {
                (
                    false,
                    Some(
                        "该客户端机制上不支持单进程独立切换供应商，仅可使用当前生效配置"
                            .to_string(),
                    ),
                )
            }
        }
        _ => (is_current, None),
    }
}

/// Discovers enabled CLI-capable apps and their configured providers from CC Switch.
/// Always iterates through `crate::scope::enabled_apps()`.
pub fn discover_available_agents(state: &AppState) -> Vec<AdeAvailableApp> {
    let mut result = Vec::new();

    for app in crate::scope::enabled_apps() {
        let Some(cli_tool) = cli_tool_for_app(&app) else {
            continue;
        };
        let installed = is_tool_installed(&app, cli_tool);
        let active_mode = active_mode_label(&app);
        let active_provider_id = crate::mode::current::provider_for(
            state.db.as_ref(),
            &app,
            crate::mode::current::Purpose::InUse,
        )
        .ok()
        .flatten();

        let mut providers = vec![AdeProviderOption {
            id: ACTIVE_PROVIDER_SENTINEL.to_string(),
            name: String::new(), // Frontend localizes this label for the sentinel ID.
            category: None,
            icon: None,
            is_current: true,
            isolated_supported: true,
            unavailable_reason: None,
        }];

        if let Ok(map) = ProviderService::list(state, app.clone()) {
            let mut entries: Vec<Provider> = map.into_values().collect();
            entries.sort_by(|a, b| {
                a.sort_index
                    .unwrap_or(usize::MAX)
                    .cmp(&b.sort_index.unwrap_or(usize::MAX))
                    .then_with(|| a.name.cmp(&b.name))
            });
            for p in entries {
                let is_current = active_provider_id.as_deref() == Some(p.id.as_str());
                let (isolated_supported, unavailable_reason) =
                    check_provider_isolation(state, &app, &p, is_current);
                providers.push(AdeProviderOption {
                    id: p.id,
                    name: p.name,
                    category: p.category,
                    icon: p.icon,
                    is_current,
                    isolated_supported,
                    unavailable_reason,
                });
            }
        }

        result.push(AdeAvailableApp {
            app_id: app.as_str().to_string(),
            display_name: app.display_name().to_string(),
            cli_tool: cli_tool.to_string(),
            installed,
            active_mode,
            active_provider_id,
            providers,
        });
    }

    // Installed apps first, preserving CC Switch's default order within each group.
    result.sort_by_key(|item| !item.installed);
    result
}

fn first_model_from_provider(provider: &Provider) -> Option<String> {
    let cfg = &provider.settings_config;
    // OpenCode / Pi / Kimi: `models` object or array
    if let Some(models) = cfg.get("models") {
        if let Some(obj) = models.as_object() {
            if let Some(first_key) = obj.keys().next() {
                if !first_key.trim().is_empty() {
                    return Some(first_key.trim().to_string());
                }
            }
        } else if let Some(arr) = models.as_array() {
            for item in arr {
                if let Some(s) = item.as_str().filter(|s| !s.trim().is_empty()) {
                    return Some(s.trim().to_string());
                }
                if let Some(id) = item
                    .get("id")
                    .and_then(Value::as_str)
                    .filter(|s| !s.trim().is_empty())
                {
                    return Some(id.trim().to_string());
                }
            }
        }
    }
    if let Some(model) = cfg
        .get("model")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
    {
        return Some(model.trim().to_string());
    }
    None
}

enum PromptDelivery {
    Stdin(String),
    None,
}

enum OutputFormat {
    ClaudeStreamJson,
    CodexJsonl,
    AgyStreamJson,
    PlainText,
}

pub struct AgentRunRequest {
    pub app_type: AppType,
    pub provider_id: String,
    pub cwd: Option<PathBuf>,
    pub prompt: String,
    pub skip_permissions: bool,
}

pub enum AgentOutputChunk {
    Text(String),
    Thinking(String),
    Activity(String),
    Log(String),
}

pub struct AgentRunOutcome {
    pub full_text: String,
    pub thinking: String,
    pub cancelled: bool,
}

fn parse_claude_stream_line(line: &str, saw_thinking_delta: &mut bool) -> Vec<AgentOutputChunk> {
    let Ok(val) = serde_json::from_str::<Value>(line) else {
        return if line.trim().is_empty() {
            vec![]
        } else {
            vec![AgentOutputChunk::Log(line.to_string())]
        };
    };

    let mut out = Vec::new();
    match val.get("type").and_then(Value::as_str) {
        Some("assistant") => {
            if let Some(blocks) = val.pointer("/message/content").and_then(Value::as_array) {
                for block in blocks {
                    match block.get("type").and_then(Value::as_str) {
                        Some("thinking") if !*saw_thinking_delta => {
                            if let Some(thinking) = block
                                .get("thinking")
                                .and_then(Value::as_str)
                                .map(str::trim)
                                .filter(|s| !s.is_empty())
                            {
                                out.push(AgentOutputChunk::Thinking(format!("{thinking}\n\n")));
                            }
                        }
                        Some("text") => {
                            if let Some(text) = block.get("text").and_then(Value::as_str) {
                                if !text.is_empty() {
                                    out.push(AgentOutputChunk::Text(text.to_string()));
                                }
                            }
                        }
                        Some("tool_use") => {
                            let name = block.get("name").and_then(Value::as_str).unwrap_or("tool");
                            out.push(AgentOutputChunk::Activity(format!("Calling {name}")));
                        }
                        _ => {}
                    }
                }
            }
        }
        Some("result") => {
            if let Some(text) = val.get("result").and_then(Value::as_str) {
                if !text.is_empty() {
                    out.push(AgentOutputChunk::Text(text.to_string()));
                }
            }
        }
        Some("stream_event") => {
            if let Some(thinking) = val
                .pointer("/event/delta/thinking")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
            {
                *saw_thinking_delta = true;
                out.push(AgentOutputChunk::Thinking(thinking.to_string()));
            } else if let Some(delta) = val.pointer("/event/delta/text").and_then(Value::as_str) {
                if !delta.is_empty() {
                    out.push(AgentOutputChunk::Text(delta.to_string()));
                }
            }
        }
        _ => {}
    }
    out
}

fn parse_codex_jsonl_line(line: &str) -> Vec<AgentOutputChunk> {
    let Ok(val) = serde_json::from_str::<Value>(line) else {
        return if line.trim().is_empty() {
            vec![]
        } else {
            vec![AgentOutputChunk::Log(line.to_string())]
        };
    };

    let mut out = Vec::new();
    match val.get("type").and_then(Value::as_str) {
        Some("item.started") => {
            let item_type = val
                .pointer("/item/type")
                .and_then(Value::as_str)
                .unwrap_or("");
            match item_type {
                "reasoning" => {
                    out.push(AgentOutputChunk::Activity("Thinking...".to_string()));
                }
                "command_execution" => {
                    let cmd = val
                        .pointer("/item/command")
                        .and_then(Value::as_str)
                        .unwrap_or("command");
                    let short: String = cmd.chars().take(60).collect();
                    out.push(AgentOutputChunk::Activity(format!("Running: {short}")));
                }
                "file_change" => {
                    out.push(AgentOutputChunk::Activity("Editing files".to_string()));
                }
                "mcp_tool_call" => {
                    let tool = val
                        .pointer("/item/tool")
                        .and_then(Value::as_str)
                        .unwrap_or("MCP");
                    out.push(AgentOutputChunk::Activity(format!("Calling {tool}")));
                }
                _ => {}
            }
        }
        Some("item.completed") => {
            let item_type = val
                .pointer("/item/type")
                .and_then(Value::as_str)
                .unwrap_or("");
            if item_type == "agent_message" {
                if let Some(text) = val.pointer("/item/text").and_then(Value::as_str) {
                    if !text.is_empty() {
                        out.push(AgentOutputChunk::Text(text.to_string()));
                    }
                }
            } else if item_type == "reasoning" {
                if let Some(text) = val
                    .pointer("/item/text")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    out.push(AgentOutputChunk::Thinking(format!("{text}\n\n")));
                }
            } else if item_type == "command_execution" {
                if let Some(cmd) = val.pointer("/item/command").and_then(Value::as_str) {
                    let short: String = cmd.chars().take(80).collect();
                    out.push(AgentOutputChunk::Log(format!("$ {short}")));
                }
            } else if item_type == "file_change" {
                if let Some(changes) = val.pointer("/item/changes").and_then(Value::as_array) {
                    for c in changes.iter().take(5) {
                        if let Some(path) = c.get("path").and_then(Value::as_str) {
                            out.push(AgentOutputChunk::Log(format!("Modified: {path}")));
                        }
                    }
                }
            }
        }
        Some("error") | Some("turn.failed") => {
            if let Some(msg) = val
                .get("message")
                .or_else(|| val.pointer("/error/message"))
                .and_then(Value::as_str)
            {
                out.push(AgentOutputChunk::Log(format!("Error: {msg}")));
            }
        }
        _ => {}
    }
    out
}

#[derive(Default)]
struct AgyStreamState {
    brain_root: Option<PathBuf>,
    conversation_id: Option<String>,
    saw_text_delta: bool,
    saw_inline_thinking: bool,
    seen_transcript_steps: std::collections::HashSet<u64>,
    seen_tool_steps: std::collections::HashSet<u64>,
    stream_error: Option<String>,
}

fn agy_brain_root_from_args(args: &[String]) -> PathBuf {
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        if let Some(dir) = arg.strip_prefix("--gemini_dir=") {
            let trimmed = dir.trim();
            if !trimmed.is_empty() {
                return PathBuf::from(trimmed).join("antigravity-cli").join("brain");
            }
        } else if arg == "--gemini_dir" {
            if let Some(dir) = iter.next().map(|s| s.trim()).filter(|s| !s.is_empty()) {
                return PathBuf::from(dir).join("antigravity-cli").join("brain");
            }
        }
    }
    crate::agy_config::agy_dir().join("brain")
}

fn sync_agy_transcript_steps(state: &mut AgyStreamState, out: &mut Vec<AgentOutputChunk>) {
    let (Some(brain_root), Some(conv_id)) =
        (state.brain_root.as_ref(), state.conversation_id.as_deref())
    else {
        return;
    };
    let logs_dir = brain_root
        .join(conv_id)
        .join(".system_generated")
        .join("logs");
    let full_path = logs_dir.join("transcript_full.jsonl");
    let path = if full_path.is_file() {
        full_path
    } else {
        logs_dir.join("transcript.jsonl")
    };
    let Ok(raw) = std::fs::read_to_string(&path) else {
        return;
    };

    for line in raw.lines() {
        let Ok(val) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        if val.get("status").and_then(Value::as_str) != Some("DONE") {
            continue;
        }
        let Some(step_idx) = val.get("step_index").and_then(Value::as_u64) else {
            continue;
        };
        if !state.saw_inline_thinking && state.seen_transcript_steps.insert(step_idx) {
            if let Some(thinking) = val
                .get("thinking")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                out.push(AgentOutputChunk::Thinking(format!("{thinking}\n\n")));
            }
        }
        if state.seen_tool_steps.insert(step_idx) {
            if let Some(calls) = val.get("tool_calls").and_then(Value::as_array) {
                for call in calls {
                    if let Some(name) = call
                        .get("name")
                        .and_then(Value::as_str)
                        .filter(|s| !s.is_empty())
                    {
                        out.push(AgentOutputChunk::Log(format!("Tool: {name}")));
                    }
                }
            }
        }
    }
}

fn parse_agy_stream_line(line: &str, state: &mut AgyStreamState) -> Vec<AgentOutputChunk> {
    let Ok(val) = serde_json::from_str::<Value>(line) else {
        return if line.trim().is_empty() {
            vec![]
        } else {
            vec![AgentOutputChunk::Log(line.to_string())]
        };
    };

    let mut out = Vec::new();
    match val.get("event").and_then(Value::as_str) {
        Some("init") => {
            if let Some(id) = val
                .get("conversation_id")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| {
                    !s.is_empty() && !s.contains('/') && !s.contains('\\') && !s.contains("..")
                })
            {
                state.conversation_id = Some(id.to_string());
            }
        }
        Some("step_update") => {
            if let Some(su) = val.get("step_update") {
                if let Some(thinking) = su
                    .get("thinking_delta")
                    .or_else(|| su.get("thinking"))
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                {
                    state.saw_inline_thinking = true;
                    out.push(AgentOutputChunk::Thinking(thinking.to_string()));
                }
                if let Some(delta) = su.get("text_delta").and_then(Value::as_str) {
                    if !delta.is_empty() {
                        state.saw_text_delta = true;
                        out.push(AgentOutputChunk::Text(delta.to_string()));
                    }
                }
                let step_state = su.get("state").and_then(Value::as_str).unwrap_or("");
                let step_type = su.get("step_type").and_then(Value::as_str).unwrap_or("");
                if step_state == "ACTIVE" && !step_type.is_empty() {
                    if step_type == "thinking" {
                        out.push(AgentOutputChunk::Activity("Thinking...".to_string()));
                    } else if !matches!(step_type, "user_input" | "agent_response") {
                        out.push(AgentOutputChunk::Activity(format!("Calling {step_type}")));
                    }
                }
            }
            if state.conversation_id.is_some() {
                sync_agy_transcript_steps(state, &mut out);
            }
        }
        Some("result") => {
            if state.conversation_id.is_some() {
                sync_agy_transcript_steps(state, &mut out);
            }
            if let Some(res) = val.get("result") {
                let status = res.get("status").and_then(Value::as_str).unwrap_or("");
                if status.eq_ignore_ascii_case("ERROR") {
                    if let Some(err) = res
                        .get("error")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                    {
                        state.stream_error = Some(err.to_string());
                        out.push(AgentOutputChunk::Log(format!("Error: {err}")));
                    }
                } else if !state.saw_text_delta {
                    if let Some(resp) = res
                        .get("response")
                        .and_then(Value::as_str)
                        .filter(|s| !s.is_empty())
                    {
                        state.saw_text_delta = true;
                        out.push(AgentOutputChunk::Text(resp.to_string()));
                    }
                }
            }
        }
        _ => {}
    }
    out
}

fn format_stderr_summary(head: &[String], tail: &[String], total_lines: usize) -> String {
    if head.is_empty() {
        return String::new();
    }
    if tail.is_empty() {
        return head.join("\n");
    }
    if total_lines > head.len() + tail.len() {
        format!("{}\n...\n{}", head.join("\n"), tail.join("\n"))
    } else {
        format!("{}\n{}", head.join("\n"), tail.join("\n"))
    }
}

#[cfg(target_os = "windows")]
fn build_spawn_command(program: &Path, args: &[String]) -> Command {
    let ext = program
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase());
    let shell_path = crate::commands::misc::windows_shell_compatible_path(program);
    let mut cmd = match ext.as_deref() {
        Some("cmd") | Some("bat") => {
            let system_dir = PathBuf::from(
                std::env::var_os("SystemRoot")
                    .unwrap_or_else(|| std::ffi::OsString::from(r"C:\Windows")),
            )
            .join("System32");
            let mut c = Command::new(system_dir.join("cmd.exe"));
            let quoted_prog = format!("\"{}\"", shell_path.to_string_lossy().replace('"', "\"\""));
            let quoted_args = args
                .iter()
                .map(|a| crate::commands::misc::windows_cmd_double_quote_arg(a))
                .collect::<Vec<_>>()
                .join(" ");
            let line = if quoted_args.is_empty() {
                format!("call {quoted_prog}")
            } else {
                format!("call {quoted_prog} {quoted_args}")
            };
            c.args(["/D", "/S", "/C"]);
            c.raw_arg(&line);
            c
        }
        Some("ps1") => {
            let mut c = Command::new("powershell.exe");
            c.args(["-NoProfile", "-ExecutionPolicy", "RemoteSigned", "-File"]);
            c.arg(&shell_path);
            c.args(args);
            c
        }
        _ => {
            let mut c = Command::new(&shell_path);
            c.args(args);
            c
        }
    };
    cmd.env("PATH", crate::commands::misc::effective_path_string());
    cmd.creation_flags(crate::commands::misc::CREATE_NO_WINDOW);
    cmd
}

#[cfg(not(target_os = "windows"))]
fn build_spawn_command(program: &Path, args: &[String]) -> Command {
    let mut cmd = Command::new(program);
    cmd.args(args);
    // SAFETY: setsid puts the child in its own session/process group so cancellation kills descendants cleanly.
    unsafe {
        cmd.pre_exec(|| {
            if libc::setsid() == -1 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    cmd
}

async fn kill_child_tree(child: &mut tokio::process::Child) {
    if let Some(pid) = child.id() {
        #[cfg(target_os = "windows")]
        {
            let mut kill_cmd = Command::new("taskkill");
            kill_cmd
                .args(["/PID", &pid.to_string(), "/T", "/F"])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .creation_flags(crate::commands::misc::CREATE_NO_WINDOW);
            let _ =
                tokio::time::timeout(std::time::Duration::from_secs(3), kill_cmd.status()).await;
        }
        #[cfg(not(target_os = "windows"))]
        {
            // SAFETY: child was spawned into its own session via setsid().
            unsafe {
                libc::kill(-(pid as libc::pid_t), libc::SIGKILL);
            }
        }
    }
    let _ = child.kill().await;
    let _ = tokio::time::timeout(std::time::Duration::from_secs(2), child.wait()).await;
}

/// Runs a local CLI agent in headless mode with the selected CC Switch provider's credentials.
pub async fn run_agent_cli<S, F>(
    state: &AppState,
    copilot_auth: Option<&crate::commands::CopilotAuthState>,
    req: AgentRunRequest,
    mut cancel_rx: watch::Receiver<bool>,
    on_spawned: S,
    mut on_chunk: F,
) -> Result<AgentRunOutcome, String>
where
    S: FnOnce(Option<u32>) + Send,
    F: FnMut(AgentOutputChunk) + Send,
{
    if !crate::scope::app_enabled(&req.app_type) {
        return Err(format!(
            "{} 当前已停用，请先在「应用」页启用",
            req.app_type.display_name()
        ));
    }
    let tool = cli_tool_for_app(&req.app_type)
        .ok_or_else(|| format!("{} 不支持命令行调用", req.app_type.display_name()))?;
    let program = locate_cli_executable(&req.app_type, tool).ok_or_else(|| {
        format!(
            "未在本机找到 {} ({tool}) 可执行文件",
            req.app_type.display_name()
        )
    })?;

    let is_active_sentinel =
        req.provider_id.is_empty() || req.provider_id == ACTIVE_PROVIDER_SENTINEL;
    let selected_provider = if !is_active_sentinel {
        let map = ProviderService::list(state, req.app_type.clone())
            .map_err(|e| format!("读取供应商配置失败: {e}"))?;
        Some(
            map.get(&req.provider_id)
                .cloned()
                .ok_or_else(|| format!("供应商 {} 不存在", req.provider_id))?,
        )
    } else {
        None
    };

    let mut env_pairs: Vec<(String, Option<String>)> = Vec::new();
    let proxy_pairs: Vec<(String, String)>;
    let mut provider_args: Vec<String> = Vec::new();
    let mut cleanup_files: Vec<PathBuf> = Vec::new();

    if let Some(provider) = &selected_provider {
        let prepared =
            prepare_headless_provider_env(state, copilot_auth, &req.app_type, provider).await?;
        provider_args = prepared.args;
        env_pairs = prepared.env;
        proxy_pairs = prepared.proxy_env;
        cleanup_files = prepared.cleanup;
    } else {
        proxy_pairs = ade_global_proxy_env(&req.app_type);
        if req.app_type == AppType::Codex {
            env_pairs.push((
                "CODEX_HOME".to_string(),
                Some(
                    crate::codex_config::get_codex_config_dir()
                        .to_string_lossy()
                        .into_owned(),
                ),
            ));
        } else if req.app_type == AppType::GrokBuild {
            env_pairs.push((
                "GROK_HOME".to_string(),
                Some(
                    crate::grok_config::get_grok_config_dir()
                        .to_string_lossy()
                        .into_owned(),
                ),
            ));
        }
    }

    if req.app_type == AppType::Kimi
        && !env_pairs
            .iter()
            .any(|(k, _)| k.eq_ignore_ascii_case("KIMI_CODE_HOME"))
    {
        env_pairs.push((
            "KIMI_CODE_HOME".to_string(),
            Some(
                crate::kimi_config::data_dir()
                    .to_string_lossy()
                    .into_owned(),
            ),
        ));
    }

    if req.app_type == AppType::Pi
        && !env_pairs
            .iter()
            .any(|(k, _)| k.eq_ignore_ascii_case("PI_CODING_AGENT_DIR"))
    {
        if let Ok(dir) = crate::pi_config::get_pi_agent_dir() {
            env_pairs.push((
                "PI_CODING_AGENT_DIR".to_string(),
                Some(dir.to_string_lossy().into_owned()),
            ));
        }
    }

    let mut args: Vec<String> = Vec::new();
    let mut delivery = PromptDelivery::Stdin(req.prompt.clone());
    let mut output_format = OutputFormat::PlainText;

    let write_prompt_file = |files: &mut Vec<PathBuf>, tag: &str| -> Result<PathBuf, String> {
        let path = unique_ade_temp_file(tag, "md");
        crate::config::atomic_write_private(&path, req.prompt.as_bytes())
            .map_err(|e| format!("写入临时提示词文件失败: {e}"))?;
        files.push(path.clone());
        Ok(path)
    };

    match req.app_type {
        AppType::Claude => {
            args.extend(provider_args);
            args.extend([
                "-p".to_string(),
                "--output-format".to_string(),
                "stream-json".to_string(),
                "--verbose".to_string(),
            ]);
            if req.skip_permissions {
                args.push("--dangerously-skip-permissions".to_string());
            }
            output_format = OutputFormat::ClaudeStreamJson;
        }
        AppType::Codex => {
            args.push("exec".to_string());
            args.extend(provider_args);
            args.extend([
                "--skip-git-repo-check".to_string(),
                "--color".to_string(),
                "never".to_string(),
                "--json".to_string(),
            ]);
            if req.skip_permissions {
                args.push("--dangerously-bypass-approvals-and-sandbox".to_string());
            } else {
                args.extend([
                    "--approve-for-me".to_string(),
                    "-s".to_string(),
                    "workspace-write".to_string(),
                ]);
            }
            args.push("-".to_string());
            output_format = OutputFormat::CodexJsonl;
        }
        AppType::Gemini => {
            if req.skip_permissions {
                args.push("--yolo".to_string());
            }
            args.extend([
                "-p".to_string(),
                "Follow the instructions provided on stdin.".to_string(),
            ]);
        }
        AppType::GrokBuild => {
            let prompt_file = write_prompt_file(&mut cleanup_files, "grok")?;
            if req.skip_permissions {
                args.push("--always-approve".to_string());
            }
            args.extend([
                "--prompt-file".to_string(),
                prompt_file.to_string_lossy().into_owned(),
                "-p".to_string(),
            ]);
            delivery = PromptDelivery::None;
        }
        AppType::Kimi => {
            if req.skip_permissions {
                args.push("--auto".to_string());
            } else {
                args.push("-y".to_string());
            }
            if let Some(model) = selected_provider
                .as_ref()
                .and_then(first_model_from_provider)
            {
                args.extend(["-m".to_string(), model]);
            }
            args.extend(["-p".to_string(), "--stdin".to_string()]);
        }
        AppType::Agy => {
            args.extend(provider_args);
            // Force embedded server so concurrent agy processes with different configs never collide.
            args.push("--no-server".to_string());
            // Prevent embedded slash-like text in prompts/history from expanding as CLI slash commands.
            args.push("--disable-slash-commands".to_string());
            if req.skip_permissions {
                args.push("--dangerously-skip-permissions".to_string());
            }
            args.extend([
                "--input-format".to_string(),
                "stream-json".to_string(),
                "--output-format".to_string(),
                "stream-json".to_string(),
                "--print=".to_string(),
            ]);
            let ndjson_prompt = format!(
                "{}\n",
                serde_json::json!({
                    "event": "user",
                    "message": {
                        "content": req.prompt,
                    },
                })
            );
            delivery = PromptDelivery::Stdin(ndjson_prompt);
            output_format = OutputFormat::AgyStreamJson;
        }
        AppType::OpenCode => {
            args.push("run".to_string());
            if let Some(provider) = &selected_provider {
                if let Some(model) = first_model_from_provider(provider) {
                    args.extend(["-m".to_string(), format!("{}/{model}", provider.id)]);
                }
            }
        }
        AppType::Pi | AppType::Omp | AppType::StepCode => {
            let prompt_file = write_prompt_file(&mut cleanup_files, "pi")?;
            if let Some(provider) = &selected_provider {
                if let Some(model) = first_model_from_provider(provider) {
                    args.extend([
                        "--provider".to_string(),
                        provider.id.clone(),
                        "--model".to_string(),
                        model,
                    ]);
                }
            }
            args.extend([
                "-p".to_string(),
                format!("@{}", prompt_file.to_string_lossy()),
            ]);
            delivery = PromptDelivery::None;
        }
        AppType::Copilot => {
            args.extend(provider_args);
            if req.skip_permissions {
                args.push("--allow-all".to_string());
            }
            args.extend([
                "-p".to_string(),
                "Follow the instructions provided on stdin.".to_string(),
            ]);
        }
        _ => {
            args.push("-p".to_string());
        }
    }

    let _cleanup_guard = TempCleanup(cleanup_files);

    let mut cmd = build_spawn_command(&program, &args);
    if let Some(cwd) = &req.cwd {
        if cwd.is_dir() {
            cmd.current_dir(cwd);
        }
    }
    cmd.env("NO_COLOR", "1");
    cmd.env("TERM", "dumb");

    for (key, value) in &env_pairs {
        match value {
            Some(v) => {
                cmd.env(key, v);
            }
            None => {
                cmd.env_remove(key);
            }
        }
    }
    for (key, value) in &proxy_pairs {
        if !env_pairs.iter().any(|(k, _)| k.eq_ignore_ascii_case(key)) {
            cmd.env(key, value);
        }
    }

    cmd.stdin(match delivery {
        PromptDelivery::Stdin(_) => Stdio::piped(),
        PromptDelivery::None => Stdio::null(),
    });
    cmd.stdout(Stdio::piped());
    cmd.stderr(Stdio::piped());

    let mut child = cmd
        .spawn()
        .map_err(|e| format!("启动 {} 失败: {e}", req.app_type.display_name()))?;

    on_spawned(child.id());

    if let PromptDelivery::Stdin(prompt_text) = delivery {
        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(prompt_text.as_bytes()).await;
            let _ = stdin.flush().await;
            drop(stdin); // Crucial so CLI receives EOF immediately.
        }
    }

    let stdout = child.stdout.take();
    let stderr = child.stderr.take();

    let (line_tx, mut line_rx) = tokio::sync::mpsc::channel::<(bool, String)>(256);

    let stdout_task = stdout.map(|stream| {
        let tx = line_tx.clone();
        tokio::spawn(async move {
            let mut reader = BufReader::new(stream).lines();
            while let Ok(Some(line)) = reader.next_line().await {
                if tx.send((false, line)).await.is_err() {
                    break;
                }
            }
        })
    });
    let stderr_task = stderr.map(|stream| {
        let tx = line_tx.clone();
        tokio::spawn(async move {
            let mut reader = BufReader::new(stream).lines();
            while let Ok(Some(line)) = reader.next_line().await {
                if tx.send((true, line)).await.is_err() {
                    break;
                }
            }
        })
    });
    drop(line_tx);

    let mut full_text = String::new();
    let mut full_thinking = String::new();
    let mut claude_saw_assistant_text = false;
    let mut claude_saw_thinking_delta = false;
    let mut agy_state = AgyStreamState {
        brain_root: (req.app_type == AppType::Agy).then(|| agy_brain_root_from_args(&args)),
        ..Default::default()
    };
    let mut stderr_head: Vec<String> = Vec::new();
    let mut stderr_tail: Vec<String> = Vec::new();
    let mut stderr_total = 0usize;
    let mut cancelled = false;

    if *cancel_rx.borrow() {
        cancelled = true;
        kill_child_tree(&mut child).await;
    }

    if !cancelled {
        loop {
            tokio::select! {
                biased;
                changed = cancel_rx.changed() => {
                    if changed.is_ok() && *cancel_rx.borrow() {
                        cancelled = true;
                        kill_child_tree(&mut child).await;
                        break;
                    }
                }
                item = line_rx.recv() => {
                    match item {
                        Some((is_err, raw_line)) => {
                            let line = strip_ansi(&raw_line);
                            if is_err {
                                if !line.trim().is_empty() {
                                    stderr_total += 1;
                                    if stderr_head.len() < 6 {
                                        stderr_head.push(line.clone());
                                    } else {
                                        if stderr_tail.len() >= 6 {
                                            stderr_tail.remove(0);
                                        }
                                        stderr_tail.push(line.clone());
                                    }
                                    on_chunk(AgentOutputChunk::Log(line));
                                }
                                continue;
                            }
                            let chunks = match output_format {
                                OutputFormat::ClaudeStreamJson => {
                                    let is_result = line.contains("\"type\":\"result\"") || line.contains("\"type\": \"result\"");
                                    let parsed = parse_claude_stream_line(&line, &mut claude_saw_thinking_delta);
                                    if is_result && claude_saw_assistant_text {
                                        parsed.into_iter().filter(|c| !matches!(c, AgentOutputChunk::Text(_))).collect()
                                    } else {
                                        parsed
                                    }
                                }
                                OutputFormat::CodexJsonl => parse_codex_jsonl_line(&line),
                                OutputFormat::AgyStreamJson => parse_agy_stream_line(&line, &mut agy_state),
                                OutputFormat::PlainText => vec![AgentOutputChunk::Text(format!("{line}\n"))],
                            };
                            for chunk in chunks {
                                if let AgentOutputChunk::Text(t) = &chunk {
                                    if matches!(output_format, OutputFormat::ClaudeStreamJson) {
                                        claude_saw_assistant_text = true;
                                    }
                                    // Codex/Claude emit whole message blocks; ensure paragraph separation.
                                    if matches!(output_format, OutputFormat::CodexJsonl)
                                        && !full_text.is_empty()
                                        && !full_text.ends_with('\n')
                                    {
                                        let sep = "\n\n".to_string();
                                        full_text.push_str(&sep);
                                        on_chunk(AgentOutputChunk::Text(sep));
                                    }
                                    full_text.push_str(t);
                                } else if let AgentOutputChunk::Thinking(t) = &chunk {
                                    full_thinking.push_str(t);
                                }
                                on_chunk(chunk);
                            }
                        }
                        None => break,
                    }
                }
            }
        }
    }

    if cancelled {
        if let Some(h) = stdout_task {
            h.abort();
        }
        if let Some(h) = stderr_task {
            h.abort();
        }
        return Ok(AgentRunOutcome {
            full_text,
            thinking: full_thinking,
            cancelled: true,
        });
    }

    if let Some(mut h) = stdout_task {
        if tokio::time::timeout(std::time::Duration::from_millis(200), &mut h)
            .await
            .is_err()
        {
            h.abort();
        }
    }
    if let Some(mut h) = stderr_task {
        if tokio::time::timeout(std::time::Duration::from_millis(200), &mut h)
            .await
            .is_err()
        {
            h.abort();
        }
    }

    let status = child
        .wait()
        .await
        .map_err(|e| format!("等待 {} 退出失败: {e}", req.app_type.display_name()))?;

    if (!status.success() || agy_state.stream_error.is_some()) && full_text.trim().is_empty() {
        let detail = if let Some(err) = agy_state.stream_error {
            err
        } else {
            let summary = format_stderr_summary(&stderr_head, &stderr_tail, stderr_total);
            if summary.is_empty() {
                format!("exit code {:?}", status.code())
            } else {
                summary
            }
        };
        return Err(format!(
            "{} 执行失败: {detail}",
            req.app_type.display_name()
        ));
    }

    Ok(AgentRunOutcome {
        full_text,
        thinking: full_thinking,
        cancelled: false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_agy_stream_line_handles_deltas_activities_and_errors() {
        let mut state = AgyStreamState::default();

        // Active tool call produces Activity chunk.
        let tool_chunks = parse_agy_stream_line(
            r#"{"event":"step_update","step_update":{"state":"ACTIVE","step_type":"read_file"}}"#,
            &mut state,
        );
        assert_eq!(tool_chunks.len(), 1);
        assert!(
            matches!(&tool_chunks[0], AgentOutputChunk::Activity(a) if a == "Calling read_file")
        );

        // Thinking activity.
        let think_chunks = parse_agy_stream_line(
            r#"{"event":"step_update","step_update":{"state":"ACTIVE","step_type":"thinking"}}"#,
            &mut state,
        );
        assert_eq!(think_chunks.len(), 1);
        assert!(matches!(&think_chunks[0], AgentOutputChunk::Activity(a) if a == "Thinking..."));

        // Streaming text_delta sets saw_text_delta and prevents duplicate result.response.
        let delta_chunks = parse_agy_stream_line(
            r#"{"event":"step_update","step_update":{"state":"ACTIVE","step_type":"agent_response","text_delta":"PONG"}}"#,
            &mut state,
        );
        assert!(state.saw_text_delta);
        assert_eq!(delta_chunks.len(), 1);
        assert!(matches!(&delta_chunks[0], AgentOutputChunk::Text(t) if t == "PONG"));

        let dup_result = parse_agy_stream_line(
            r#"{"event":"result","result":{"status":"SUCCESS","response":"PONG\n"}}"#,
            &mut state,
        );
        assert!(dup_result.is_empty());

        // Fallback result.response when no text_delta arrived.
        let mut state2 = AgyStreamState::default();
        let fallback_result = parse_agy_stream_line(
            r#"{"event":"result","result":{"status":"SUCCESS","response":"Hello\n"}}"#,
            &mut state2,
        );
        assert!(state2.saw_text_delta);
        assert_eq!(fallback_result.len(), 1);
        assert!(matches!(&fallback_result[0], AgentOutputChunk::Text(t) if t == "Hello\n"));

        // Error result populates stream_error and emits a Log chunk.
        let err_chunks = parse_agy_stream_line(
            r#"{"event":"result","result":{"status":"ERROR","response":"","error":"stream input message is missing the \"event\" field"}}"#,
            &mut state2,
        );
        assert_eq!(
            state2.stream_error.as_deref(),
            Some("stream input message is missing the \"event\" field")
        );
        assert_eq!(err_chunks.len(), 1);
        assert!(matches!(&err_chunks[0], AgentOutputChunk::Log(l) if l.starts_with("Error:")));
    }

    #[test]
    fn parse_agy_stream_reads_transcript_thinking_and_tool_logs() {
        let dir = tempfile::tempdir().unwrap();
        let conv_id = "conv-test-123";
        let logs_dir = dir
            .path()
            .join(conv_id)
            .join(".system_generated")
            .join("logs");
        std::fs::create_dir_all(&logs_dir).unwrap();
        std::fs::write(
            logs_dir.join("transcript_full.jsonl"),
            concat!(
                r#"{"step_index":1,"type":"PLANNER_RESPONSE","status":"DONE","thinking":"Inspecting markdown docs.","tool_calls":[{"name":"run_command"}]}"#,
                "\n",
                r#"{"step_index":2,"type":"PLANNER_RESPONSE","status":"RUNNING","thinking":"Still drafting"}"#,
                "\n"
            ),
        )
        .unwrap();

        let mut state = AgyStreamState {
            brain_root: Some(dir.path().to_path_buf()),
            ..Default::default()
        };
        let init_chunks = parse_agy_stream_line(
            r#"{"event":"init","conversation_id":"conv-test-123"}"#,
            &mut state,
        );
        assert!(init_chunks.is_empty());
        assert_eq!(state.conversation_id.as_deref(), Some(conv_id));

        let chunks = parse_agy_stream_line(
            r#"{"event":"result","result":{"status":"SUCCESS","response":"Done\n"}}"#,
            &mut state,
        );
        assert!(chunks.iter().any(
            |c| matches!(c, AgentOutputChunk::Thinking(t) if t.contains("Inspecting markdown docs."))
        ));
        assert!(chunks
            .iter()
            .any(|c| matches!(c, AgentOutputChunk::Log(l) if l == "Tool: run_command")));
        assert!(!chunks
            .iter()
            .any(|c| matches!(c, AgentOutputChunk::Thinking(t) if t.contains("Still drafting"))));

        // Calling again does not emit duplicate thinking for already-seen step 1.
        let repeat = parse_agy_stream_line(
            r#"{"event":"step_update","step_update":{"state":"DONE","step_type":"agent_response"}}"#,
            &mut state,
        );
        assert!(!repeat
            .iter()
            .any(|c| matches!(c, AgentOutputChunk::Thinking(_))));
    }

    #[test]
    fn parse_claude_and_codex_emit_thinking_chunks() {
        let mut saw_thinking = false;
        let claude_delta = parse_claude_stream_line(
            r#"{"type":"stream_event","event":{"delta":{"type":"thinking_delta","thinking":"Step A"}}}"#,
            &mut saw_thinking,
        );
        assert!(saw_thinking);
        assert!(claude_delta
            .iter()
            .any(|c| matches!(c, AgentOutputChunk::Thinking(t) if t == "Step A")));

        let claude_dup = parse_claude_stream_line(
            r#"{"type":"assistant","message":{"content":[{"type":"thinking","thinking":"Step A"}]}}"#,
            &mut saw_thinking,
        );
        assert!(claude_dup.is_empty());

        let mut saw_thinking2 = false;
        let claude_block = parse_claude_stream_line(
            r#"{"type":"assistant","message":{"content":[{"type":"thinking","thinking":"Plan X"}]}}"#,
            &mut saw_thinking2,
        );
        assert!(claude_block
            .iter()
            .any(|c| matches!(c, AgentOutputChunk::Thinking(t) if t.contains("Plan X"))));

        let codex_reasoning = parse_codex_jsonl_line(
            r#"{"type":"item.completed","item":{"type":"reasoning","text":"Checking edge cases"}}"#,
        );
        assert!(codex_reasoning.iter().any(
            |c| matches!(c, AgentOutputChunk::Thinking(t) if t.contains("Checking edge cases"))
        ));
    }

    #[test]
    fn format_stderr_summary_preserves_first_line_error_above_help_dump() {
        let mut head = vec!["flag needs an argument: -p".to_string()];
        head.push("Usage of agy.exe:".to_string());
        for i in 0..4 {
            head.push(format!("  --flag-{i}  desc"));
        }
        let tail: Vec<String> = (0..6).map(|i| format!("  subcmd-{i}  desc")).collect();
        let summary = format_stderr_summary(&head, &tail, 40);
        assert!(summary.starts_with("flag needs an argument: -p\nUsage of agy.exe:"));
        assert!(summary.contains("\n...\n"));
        assert!(summary.ends_with("  subcmd-5  desc"));
    }
}
