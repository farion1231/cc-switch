use super::*;

pub(super) fn normalize_requested_tools(tools: &[String]) -> Vec<&'static str> {
    let set: std::collections::HashSet<&str> = tools.iter().map(|s| s.as_str()).collect();
    TOOLS
        .iter()
        .map(|tool| tool.id)
        .filter(|tool| set.contains(tool))
        .collect()
}

#[derive(Debug, Clone, Copy)]
pub(super) enum ToolLifecycleAction {
    Install,
    Update,
}

impl FromStr for ToolLifecycleAction {
    type Err = String;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "install" => Ok(Self::Install),
            "update" => Ok(Self::Update),
            _ => Err(format!("Unsupported tool action: {value}")),
        }
    }
}

pub(super) fn build_tool_lifecycle_command(
    tools: &[&str],
    action: ToolLifecycleAction,
    wsl_shell_by_tool: Option<&HashMap<String, WslShellPreferenceInput>>,
) -> Result<String, String> {
    let mut lines = Vec::new();

    #[cfg(not(target_os = "windows"))]
    {
        // set -e 让任一步失败即中止;set -o pipefail 保留为管道命令的兜底防线。
        // 当前官方 installer 路径已避免 `curl | bash`,但未来若新增管道命令,
        // 仍应让管道前段失败参与整条脚本判定。
        lines.push("set -e".to_string());
        lines.push("set -o pipefail".to_string());
    }

    // .bat 以 UTF-8 写入，cmd 却按控制台代码页（中文系统 936、西文 437/850）解析，
    // 用户名含非 ASCII 字符时锚定的 npm.cmd 路径会乱码（#8034）。首行是纯 ASCII，
    // 任何代码页都能正确解析；chcp 之后的行按 UTF-8 读。CREATE_NO_WINDOW 下这是
    // 独立的隐藏控制台，不影响用户终端。
    #[cfg(target_os = "windows")]
    {
        lines.push("@chcp 65001>nul".to_string());
        lines.push("@echo off".to_string());
    }

    for tool in tools {
        let label = tool_spec(tool).display_name;
        lines.push(format!("echo ========== {label} =========="));

        let pref = wsl_shell_by_tool.and_then(|m| m.get(*tool));
        let line = build_tool_action_line(
            tool,
            action,
            pref.and_then(|p| p.wsl_shell.as_deref()),
            pref.and_then(|p| p.wsl_shell_flag.as_deref()),
        )?;
        lines.push(line);

        #[cfg(target_os = "windows")]
        lines.push("if errorlevel 1 exit /b %errorlevel%".to_string());

        #[cfg(not(target_os = "windows"))]
        lines.push(String::new());
    }

    Ok(lines.join(if cfg!(target_os = "windows") {
        "\r\n"
    } else {
        "\n"
    }))
}

/// 官方 shell installer 都不用 `curl | bash` 这种 pipe 形式（仍然用 curl 下载，
/// 只是先落到临时文件再交给 bash 执行）:WSL 分支会在
/// `wsl.exe ... -- sh -c "<cmd>"` 子 shell 里执行命令,外层脚本的 `set -o pipefail`
/// 不会继承进去;而 WSL 默认 shell 可能是 dash/ash,也不能假设支持 `set -o pipefail`。
/// 先下载到 mktemp 文件再交给 bash,能让 curl 失败稳定变成整条命令失败。
const CLAUDE_INSTALL_UNIX: &str =
    "bash -c 'tmp=$(mktemp) && curl -fsSL https://claude.ai/install.sh -o $tmp && bash $tmp; status=$?; rm -f $tmp; exit $status'";
const OPENCODE_INSTALL_UNIX: &str =
    "bash -c 'tmp=$(mktemp) && curl -fsSL https://opencode.ai/install -o $tmp && bash $tmp; status=$?; rm -f $tmp; exit $status'";
pub(super) const GROK_INSTALL_UNIX: &str =
    "bash -c 'tmp=$(mktemp) && curl -fsSL https://x.ai/cli/install.sh -o $tmp && bash $tmp; status=$?; rm -f $tmp; exit $status'";
/// MiniMax Code 官方 installer：用 npm `--prefix` 装进 `~/.minimax-code`（`MCODE_INSTALL_DIR`
/// 可改），系统 Node 不达标时自带隔离 Node；重跑即升级（已是最新则跳过），全程无交互提示。
pub(super) const MCODE_INSTALL_UNIX: &str =
    "bash -c 'tmp=$(mktemp) && curl -fsSL https://filecdn.minimax.chat/public/install.sh -o $tmp && bash $tmp; status=$?; rm -f $tmp; exit $status'";
/// Codex 官方独立安装器（POSIX sh 脚本）。独立安装版的 `codex update` 内部跑的正是
/// `curl ... | sh` 且没开 pipefail——实测断网时 curl 失败、sh 读到空脚本 exit 0，
/// `codex update` 仍打印 "Update ran successfully" 并 exit 0。所以不走 `codex update`，
/// 由这里下载到临时文件再执行，curl 失败会如实变成整条命令失败。
/// 只用于锚定升级（Windows 用 `CODEX_INSTALL_WINDOWS_SCRIPT`；WSL 不锚定），故按平台 gate。
#[cfg(not(target_os = "windows"))]
pub(super) const CODEX_INSTALL_UNIX: &str =
    "bash -c 'tmp=$(mktemp) && curl -fsSL https://chatgpt.com/codex/install.sh -o $tmp && sh $tmp; status=$?; rm -f $tmp; exit $status'";

/// Hermes 官方安装器会自带/选择合适的 Python 运行时。不要再用
/// `python3 -m pip ... || python -m pip ...`:Hermes PyPI 包要求 Python >=3.11,
/// 但 macOS 系统 `python3` 常是 3.9,而 pyenv 下 `python` shim 还可能不存在,会把
/// 真正的 Python 版本问题盖成 "python command exists in these Python versions"。
const HERMES_INSTALL_UNIX: &str =
    "bash -c 'tmp=$(mktemp) && curl -fsSL https://raw.githubusercontent.com/NousResearch/hermes-agent/main/scripts/install.sh -o $tmp && bash $tmp; status=$?; rm -f $tmp; exit $status'";
const HERMES_UPDATE_UNIX: &str =
    "hermes update || bash -c 'tmp=$(mktemp) && curl -fsSL https://raw.githubusercontent.com/NousResearch/hermes-agent/main/scripts/install.sh -o $tmp && bash $tmp; status=$?; rm -f $tmp; exit $status'";

// The npm distribution needs Node >=22.19. The native installer bundles its runtime.
const KIMI_INSTALL_UNIX: &str =
    "bash -c 'tmp=$(mktemp) && curl -fsSL https://code.kimi.com/kimi-code/install.sh -o $tmp && bash $tmp; status=$?; rm -f $tmp; exit $status'";
#[cfg(target_os = "windows")]
const KIMI_INSTALL_WINDOWS_SCRIPT: &str = "irm https://code.kimi.com/kimi-code/install.ps1 | iex";

// Oh My Pi 的 npm 包只能由 bun 运行（入口是 `#!/usr/bin/env bun` 的 TypeScript）。官方
// installer 有匹配架构的 bun 时走 bun，否则下载并校验预编译二进制到 `~/.local/bin`，
// 所以新装不要求本机先有 bun。
const OMP_INSTALL_UNIX: &str =
    "bash -c 'tmp=$(mktemp) && curl -fsSL https://omp.sh/install -o $tmp && sh $tmp; status=$?; rm -f $tmp; exit $status'";
#[cfg(target_os = "windows")]
const OMP_INSTALL_WINDOWS_SCRIPT: &str = "irm https://omp.sh/install.ps1 | iex";

/// Antigravity CLI 官方 installer：把原生二进制放进 `~/.local/bin`，再跑 `agy install`
/// 把该目录加进 shell 配置。目标处已有 `agy` 时它只提示已安装、exit 0，所以只用于新装；
/// 升级一律走 `agy update`（实测非 TTY 下照常检查并安装）。
/// Qoder CLI 官方 installer（国际版 / 国内版各一个地址）。`--force` 覆盖已有安装，
/// 所以同一条命令既能新装，也能给 `qodercli update` 失败时兜底。
fn qoder_install_url(tool: &str, windows: bool) -> &'static str {
    match (tool, windows) {
        ("qodercn", true) => "https://static.qoder.com.cn/qoder-cli-cn/install.ps1",
        ("qodercn", false) => "https://static.qoder.com.cn/qoder-cli-cn/install.sh",
        (_, true) => "https://qoder.com/install.ps1",
        (_, false) => "https://qoder.com/install",
    }
}

fn qoder_install_unix(tool: &str) -> String {
    format!(
        r#"bash -c 'tmp=$(mktemp) && curl -fsSL {} -o "$tmp" && bash "$tmp" --force; status=$?; rm -f "$tmp"; exit $status'"#,
        qoder_install_url(tool, false)
    )
}

#[cfg(target_os = "windows")]
fn qoder_install_windows_command(tool: &str) -> String {
    // 从 pwsh 启动的 GUI 会继承 PowerShell 7 的模块路径；Windows PowerShell 5.1 要先找到
    // 自己的 Utility（Get-FileHash）和 Archive。只改 installer 这个进程，用户的其余模块路径保留。
    let script = format!(
        r#"$ErrorActionPreference = 'Stop'; $env:PSModulePath = "$PSHOME\Modules;$env:PSModulePath"; irm {} | iex"#,
        qoder_install_url(tool, true)
    );
    format!(
        "powershell -NoProfile -NonInteractive -ExecutionPolicy Bypass -EncodedCommand {}",
        powershell_encoded_command(&script)
    )
}

const AGY_INSTALL_UNIX: &str =
    "bash -c 'tmp=$(mktemp) && curl -fsSL https://antigravity.google/cli/install.sh -o $tmp && bash $tmp; status=$?; rm -f $tmp; exit $status'";

#[cfg(target_os = "windows")]
const HERMES_INSTALL_WINDOWS_SCRIPT: &str =
    "irm https://raw.githubusercontent.com/NousResearch/hermes-agent/main/scripts/install.ps1 | iex";
#[cfg(target_os = "windows")]
const GROK_INSTALL_WINDOWS_SCRIPT: &str = "irm https://x.ai/cli/install.ps1 | iex";
#[cfg(target_os = "windows")]
const MCODE_INSTALL_WINDOWS_SCRIPT: &str =
    "irm https://filecdn.minimax.chat/public/install.ps1 | iex";
#[cfg(target_os = "windows")]
const AGY_INSTALL_WINDOWS_SCRIPT: &str = "irm https://antigravity.google/cli/install.ps1 | iex";
#[cfg(target_os = "windows")]
const CODEX_INSTALL_WINDOWS_SCRIPT: &str = "irm https://chatgpt.com/codex/install.ps1 | iex";

#[cfg(target_os = "windows")]
fn powershell_encoded_command(script: &str) -> String {
    use base64::{engine::general_purpose::STANDARD, Engine as _};

    let mut bytes = Vec::with_capacity(script.len() * 2);
    for unit in script.encode_utf16() {
        bytes.extend_from_slice(&unit.to_le_bytes());
    }
    STANDARD.encode(bytes)
}

#[cfg(target_os = "windows")]
fn hermes_install_windows_command() -> String {
    format!(
        "powershell -NoProfile -ExecutionPolicy Bypass -EncodedCommand {}",
        powershell_encoded_command(HERMES_INSTALL_WINDOWS_SCRIPT)
    )
}

#[cfg(target_os = "windows")]
fn grok_install_windows_command() -> String {
    format!(
        "powershell -NoProfile -ExecutionPolicy Bypass -EncodedCommand {}",
        powershell_encoded_command(GROK_INSTALL_WINDOWS_SCRIPT)
    )
}

#[cfg(target_os = "windows")]
fn agy_install_windows_command() -> String {
    format!(
        "powershell -NoProfile -ExecutionPolicy Bypass -EncodedCommand {}",
        powershell_encoded_command(AGY_INSTALL_WINDOWS_SCRIPT)
    )
}

#[cfg(target_os = "windows")]
fn mcode_install_windows_command() -> String {
    format!(
        "powershell -NoProfile -ExecutionPolicy Bypass -EncodedCommand {}",
        powershell_encoded_command(MCODE_INSTALL_WINDOWS_SCRIPT)
    )
}

#[cfg(target_os = "windows")]
fn kimi_install_windows_command() -> String {
    format!(
        "powershell -NoProfile -NonInteractive -ExecutionPolicy Bypass -EncodedCommand {}",
        powershell_encoded_command(KIMI_INSTALL_WINDOWS_SCRIPT)
    )
}

#[cfg(target_os = "windows")]
fn omp_install_windows_command() -> String {
    format!(
        "powershell -NoProfile -NonInteractive -ExecutionPolicy Bypass -EncodedCommand {}",
        powershell_encoded_command(OMP_INSTALL_WINDOWS_SCRIPT)
    )
}

/// 重跑官方 installer 升级「脚本安装」那一处。显式传 `MCODE_INSTALL_DIR`，保证写回
/// 探测到的那个目录，而不是 installer 的默认目录。
#[cfg(not(target_os = "windows"))]
pub(super) fn mcode_installer_update_command(install_root: &str) -> String {
    format!(
        "MCODE_INSTALL_DIR={} {MCODE_INSTALL_UNIX}",
        shell_single_quote(install_root)
    )
}

#[cfg(target_os = "windows")]
pub(super) fn mcode_installer_update_command(install_root: &str) -> String {
    // PowerShell 单引号字面量里 `'` 写作 `''`；整段经 EncodedCommand 传入，不经 cmd 解析。
    let script = format!(
        "$env:MCODE_INSTALL_DIR = '{}'; {MCODE_INSTALL_WINDOWS_SCRIPT}",
        install_root.replace('\'', "''")
    );
    format!(
        "powershell -NoProfile -ExecutionPolicy Bypass -EncodedCommand {}",
        powershell_encoded_command(&script)
    )
}

/// 重跑 Kimi Code 官方 installer 升级原生安装那一处。显式传 `KIMI_INSTALL_DIR`，
/// 保证写回探测到的目录（installer 覆盖 `<dir>/bin/kimi`），而不是默认的 `~/.kimi-code`。
#[cfg(not(target_os = "windows"))]
pub(super) fn kimi_installer_update_command(install_root: &str) -> String {
    format!(
        "KIMI_INSTALL_DIR={} {KIMI_INSTALL_UNIX}",
        shell_single_quote(install_root)
    )
}

#[cfg(target_os = "windows")]
pub(super) fn kimi_installer_update_command(install_root: &str) -> String {
    // PowerShell 单引号字面量里 `'` 写作 `''`；整段经 EncodedCommand 传入，不经 cmd 解析。
    let script = format!(
        "$env:KIMI_INSTALL_DIR = '{}'; {KIMI_INSTALL_WINDOWS_SCRIPT}",
        install_root.replace('\'', "''")
    );
    format!(
        "powershell -NoProfile -NonInteractive -ExecutionPolicy Bypass -EncodedCommand {}",
        powershell_encoded_command(&script)
    )
}

/// Codex 官方独立安装器（`install.sh` / `install.ps1`）装出的一处安装。
///
/// 布局（2026-09 实测 install.sh、读 install.ps1）：发布包在
/// `<CODEX_HOME>/packages/standalone/releases/<ver>-<target>/`，`current` 指向当前版本；
/// PATH 上的入口放在 `CODEX_INSTALL_DIR`（POSIX 默认 `~/.local/bin` 下的软链，Windows 默认
/// `%LOCALAPPDATA%\Programs\OpenAI\Codex\bin` 这个 junction），真身都解析到发布包里。
/// 它既不归 npm 管，也不在 `prefers_official_update` 里，此前锚定落空、退回裸
/// `npm i -g` 另装一份 npm 版（#7650）。
#[derive(Debug, PartialEq, Eq)]
struct CodexStandaloneInstall {
    /// 入口所在目录，重跑 installer 时作为 `CODEX_INSTALL_DIR` 写回同一处。
    install_dir: String,
    /// 从真身路径截出的 `CODEX_HOME`；GUI 进程拿不到用户 shell 里设的 `CODEX_HOME`，
    /// 不显式传会装进默认的 `~/.codex`，入口指向的那份原地不动。
    codex_home: Option<String>,
}

/// 纯字符串判定、不碰 fs，POSIX / Windows 路径都能在任一平台单测。
fn codex_standalone_install(bin_path: &str, real_target: &str) -> Option<CodexStandaloneInstall> {
    let install_dir = parent_dir(bin_path);
    if install_dir.is_empty() {
        return None;
    }
    let normalized_real = real_target.replace('\\', "/").to_ascii_lowercase();
    if let Some(idx) = normalized_real.find("/packages/standalone/") {
        // `replace` 与 `to_ascii_lowercase` 都不改字节长度，下标可直接用于原串。
        // Windows 的 real 是 canonicalize 出的 `\\?\` verbatim 路径，交给 installer 前还原。
        let home = &real_target[..idx];
        let home = match home.strip_prefix(r"\\?\UNC\") {
            Some(unc) => format!(r"\\{unc}"),
            None => home.strip_prefix(r"\\?\").unwrap_or(home).to_string(),
        };
        if !home.is_empty() {
            return Some(CodexStandaloneInstall {
                install_dir,
                codex_home: Some(home),
            });
        }
    }
    // canonicalize 失败时 real 就是入口本身；Windows 默认入口目录仍能认出来，
    // 只是拿不到 CODEX_HOME，交给 installer 用默认值。
    let normalized_bin = bin_path.replace('\\', "/").to_ascii_lowercase();
    normalized_bin
        .contains("/programs/openai/codex/bin/")
        .then_some(CodexStandaloneInstall {
            install_dir,
            codex_home: None,
        })
}

/// 重跑官方 installer 升级独立安装那一处。显式传 `CODEX_INSTALL_DIR` / `CODEX_HOME`
/// 写回探测到的位置（实测自定义目录时会原地升级、不在默认目录多装一份）；
/// `CODEX_NON_INTERACTIVE=1` 与 `codex update` 自己重跑 installer 时的做法一致。
#[cfg(not(target_os = "windows"))]
fn codex_installer_update_command(install: &CodexStandaloneInstall) -> String {
    let mut env = format!(
        "CODEX_NON_INTERACTIVE=1 CODEX_INSTALL_DIR={}",
        shell_single_quote(&install.install_dir)
    );
    if let Some(home) = &install.codex_home {
        env.push_str(&format!(" CODEX_HOME={}", shell_single_quote(home)));
    }
    format!("{env} {CODEX_INSTALL_UNIX}")
}

#[cfg(target_os = "windows")]
fn codex_installer_update_command(install: &CodexStandaloneInstall) -> String {
    // PowerShell 单引号字面量里 `'` 写作 `''`；整段经 EncodedCommand 传入，不经 cmd 解析。
    let quote = |value: &str| value.replace('\'', "''");
    let mut script = format!(
        "$env:CODEX_NON_INTERACTIVE = '1'; $env:CODEX_INSTALL_DIR = '{}'; ",
        quote(&install.install_dir)
    );
    if let Some(home) = &install.codex_home {
        script.push_str(&format!("$env:CODEX_HOME = '{}'; ", quote(home)));
    }
    script.push_str(CODEX_INSTALL_WINDOWS_SCRIPT);
    format!(
        "powershell -NoProfile -ExecutionPolicy Bypass -EncodedCommand {}",
        powershell_encoded_command(&script)
    )
}

#[cfg(target_os = "windows")]
fn hermes_update_windows_command() -> String {
    // fallback 是 powershell.exe，不是 .cmd/.bat；这里不需要 `call`。PowerShell 的
    // `irm | iex` 已被 EncodedCommand 收进单一参数,避免 `cmd.exe` 解析管道符。
    format!("hermes update || {}", hermes_install_windows_command())
}

#[derive(Debug, Clone, Copy)]
enum LifecycleCommandShell {
    Posix,
    #[cfg_attr(not(target_os = "windows"), allow(dead_code))]
    WindowsBatch,
}

fn bare_official_update_command(tool: &str) -> Option<String> {
    tool_spec(tool)
        .official_update_args
        .map(|args| format!("{} {args}", super::tool_executable(tool)))
}

fn chain_update_commands(
    primary: String,
    fallback: String,
    shell: LifecycleCommandShell,
) -> String {
    if fallback.trim().is_empty() {
        return primary;
    }
    match shell {
        LifecycleCommandShell::Posix => format!("{primary} || {fallback}"),
        // 这段最终会被外层再包成 `call <command>`。fallback 若是 npm.cmd/pnpm.cmd,
        // `||` 右侧也必须显式 `call`,否则批处理会转移控制权并跳过后续工具。
        LifecycleCommandShell::WindowsBatch => format!("{primary} || call {fallback}"),
    }
}

fn tool_action_shell_command_for_shell(
    tool: &str,
    action: ToolLifecycleAction,
    shell: LifecycleCommandShell,
) -> Option<String> {
    if matches!(tool, "kimi" | "omp") {
        let install = match shell {
            LifecycleCommandShell::Posix if tool == "kimi" => KIMI_INSTALL_UNIX.to_string(),
            LifecycleCommandShell::Posix => OMP_INSTALL_UNIX.to_string(),
            #[cfg(target_os = "windows")]
            LifecycleCommandShell::WindowsBatch if tool == "kimi" => kimi_install_windows_command(),
            #[cfg(target_os = "windows")]
            LifecycleCommandShell::WindowsBatch => omp_install_windows_command(),
            #[cfg(not(target_os = "windows"))]
            LifecycleCommandShell::WindowsBatch => return None,
        };
        return Some(match action {
            ToolLifecycleAction::Install => install,
            ToolLifecycleAction::Update => {
                chain_update_commands(bare_official_update_command(tool)?, install, shell)
            }
        });
    }
    // xAI's and MiniMax's primary Windows distribution is the official PowerShell
    // installer. Keep npm as the network/policy fallback, matching the POSIX installer chain.
    #[cfg(target_os = "windows")]
    if matches!(action, ToolLifecycleAction::Install)
        && matches!(shell, LifecycleCommandShell::WindowsBatch)
    {
        let installer = match tool {
            "grok" => Some(grok_install_windows_command()),
            "mcode" => Some(mcode_install_windows_command()),
            _ => None,
        };
        if let Some(installer) = installer {
            return Some(chain_update_commands(
                installer,
                tool_spec(tool).npm_install_command()?,
                shell,
            ));
        }
    }

    if matches!(tool, "qoder" | "qodercn") {
        let install = match shell {
            LifecycleCommandShell::Posix => qoder_install_unix(tool),
            #[cfg(target_os = "windows")]
            LifecycleCommandShell::WindowsBatch => qoder_install_windows_command(tool),
            #[cfg(not(target_os = "windows"))]
            LifecycleCommandShell::WindowsBatch => return None,
        };
        return Some(match action {
            ToolLifecycleAction::Install => install,
            ToolLifecycleAction::Update => {
                chain_update_commands(bare_official_update_command(tool)?, install, shell)
            }
        });
    }

    // 没有 npm 包。重跑 installer 不会升级（已安装就直接退出），升级失败也不拿它兜底。
    if tool == "agy" {
        return Some(match (action, shell) {
            (ToolLifecycleAction::Install, LifecycleCommandShell::Posix) => {
                AGY_INSTALL_UNIX.to_string()
            }
            #[cfg(target_os = "windows")]
            (ToolLifecycleAction::Install, LifecycleCommandShell::WindowsBatch) => {
                agy_install_windows_command()
            }
            #[cfg(not(target_os = "windows"))]
            (ToolLifecycleAction::Install, LifecycleCommandShell::WindowsBatch) => return None,
            (ToolLifecycleAction::Update, _) => "agy update".to_string(),
        });
    }

    if tool == "hermes" {
        return Some(
            match (action, shell) {
                (ToolLifecycleAction::Install, LifecycleCommandShell::Posix) => HERMES_INSTALL_UNIX,
                (ToolLifecycleAction::Update, LifecycleCommandShell::Posix) => HERMES_UPDATE_UNIX,
                #[cfg(target_os = "windows")]
                (ToolLifecycleAction::Install, LifecycleCommandShell::WindowsBatch) => {
                    return Some(hermes_install_windows_command());
                }
                #[cfg(target_os = "windows")]
                (ToolLifecycleAction::Update, LifecycleCommandShell::WindowsBatch) => {
                    return Some(hermes_update_windows_command());
                }
                #[cfg(not(target_os = "windows"))]
                (_, LifecycleCommandShell::WindowsBatch) => return None,
            }
            .to_string(),
        );
    }

    let install = tool_spec(tool).npm_install_command()?;
    match action {
        ToolLifecycleAction::Install => Some(install),
        ToolLifecycleAction::Update => match prefers_official_update(tool, shell)
            .then(|| bare_official_update_command(tool))
            .flatten()
        {
            Some(update) => Some(chain_update_commands(update, install, shell)),
            None => Some(install),
        },
    }
}

fn tool_action_shell_command(tool: &str, action: ToolLifecycleAction) -> Option<String> {
    #[cfg(target_os = "windows")]
    let shell = LifecycleCommandShell::WindowsBatch;
    #[cfg(not(target_os = "windows"))]
    let shell = LifecycleCommandShell::Posix;

    tool_action_shell_command_for_shell(tool, action, shell)
}

/// Windows host 上的 WSL 分支专用:`tool_action_shell_command` 在 Windows target 编译
/// 出的版本会包含 Windows batch 语义(例如 `|| call npm ...`)且 hermes 会返回
/// Windows PowerShell installer,但跨 `wsl.exe` 边界后跑的是 Linux。这个 wrapper
/// 强制生成 POSIX 版命令。
#[cfg(target_os = "windows")]
fn wsl_tool_action_shell_command(tool: &str, action: ToolLifecycleAction) -> Option<String> {
    match action {
        ToolLifecycleAction::Install => {
            let command = posix_install_command_for(tool);
            if command.is_empty() {
                None
            } else {
                Some(command)
            }
        }
        ToolLifecycleAction::Update => {
            tool_action_shell_command_for_shell(tool, action, LifecycleCommandShell::Posix)
        }
    }
}

fn build_tool_action_line(
    tool: &str,
    action: ToolLifecycleAction,
    wsl_shell: Option<&str>,
    wsl_shell_flag: Option<&str>,
) -> Result<String, String> {
    #[cfg(target_os = "windows")]
    {
        // ① WSL 工具(override 是 UNC `\\wsl$\<distro>\...`):锚定的绝对路径是 Windows
        //    主机路径,跨 wsl.exe 进入 distro 文件系统后无效;且 enumerate 不参与 WSL。
        //    install 走 POSIX 安装优先级,update 走 POSIX 静态/官方 update 命令,
        //    再通过 wsl.exe -d distro --exec sh 包一层（--exec 跳过 WSL 默认 shell）。
        //    **必须用 wsl_tool_action_shell_command 而非 tool_action_shell_command**:
        //    后者在 Windows target 给 hermes 返回 PowerShell installer,且 Windows batch
        //    语义也不适合跨 wsl.exe;这里统一替换为 POSIX 版安装/更新命令。
        if let Some(distro) = wsl_distro_for_tool(tool) {
            let command = wsl_tool_action_shell_command(tool, action)
                .ok_or_else(|| format!("Unsupported tool action target: {tool}"))?;
            return build_wsl_tool_action_line(&distro, &command, wsl_shell, wsl_shell_flag);
        }
        // ② Windows 原生 update 锚定;install 走静态(install.sh 是 bash 脚本,Windows
        //    无意义)。**`enumerate_tool_installations` 在这里 per-tool 重做、与前端
        //    probe 阶段算过的结果不共享是 by design**:run_tool_lifecycle_action 是
        //    独立 IPC 调用,不信任前端回传的命令字符串(避免命令注入面扩大);前端是
        //    逐工具触发 lifecycle,batch 化会破坏"逐工具独立成败"的 UX。
        let command = match action {
            ToolLifecycleAction::Update => {
                let installs = enumerate_tool_installations(tool);
                match resolve_update_command(tool, &installs) {
                    UpdateCommand::Anchored(command) | UpdateCommand::Static(command) => command,
                    UpdateCommand::Unmanaged => {
                        return Err(unmanaged_update_error(tool, &installs));
                    }
                }
            }
            ToolLifecycleAction::Install => {
                static_fallback_command_for(tool, ToolLifecycleAction::Install)
            }
        };
        if command.is_empty() {
            return Err(format!("Unsupported tool action target: {tool}"));
        }
        // .bat 调用 .cmd/.bat 必须用 `call` 否则当前脚本被替换、后续 `if errorlevel`
        // 行被跳过;对 .exe 加 call 无害(等同直接调用)。锚定命令头部可能是 .cmd
        // (npm/pnpm)或 .exe(volta),静态命令头部是 `npm`(也是 .cmd)、`py` 等——
        // 全部加 `call ` 前缀,风格统一且语义正确。含空格的头部已被 `win_quote_path_for_batch`
        // 加上双引号,call 对带引号的路径解析正常。
        // 若命令已是 `(setlocal & ...)` 作用域块，不能加 `call ` 前缀（`call (` 语法无效）。
        if command.starts_with('(') {
            Ok(command)
        } else {
            Ok(format!("call {command}"))
        }
    }

    #[cfg(not(target_os = "windows"))]
    {
        let _ = (wsl_shell, wsl_shell_flag);
        // update 锚定到命令行实际命中的那处（写回同一个 node / brew / 原生安装器），
        // 而非裸 `npm` 落到 PATH 第一个 npm；install 走「上游推荐 || npm 兜底」短路链
        // （有 native installer 的工具如 claude/opencode/hermes），其余仍裸 npm。
        let command = match action {
            ToolLifecycleAction::Update => {
                let installs = enumerate_tool_installations(tool);
                match resolve_update_command(tool, &installs) {
                    UpdateCommand::Anchored(command) | UpdateCommand::Static(command) => command,
                    UpdateCommand::Unmanaged => {
                        return Err(unmanaged_update_error(tool, &installs));
                    }
                }
            }
            ToolLifecycleAction::Install => install_command_for(tool),
        };
        if command.is_empty() {
            return Err(format!("Unsupported tool action target: {tool}"));
        }
        Ok(command)
    }
}

/// WSL 安装 / 升级在「自动」shell 下的载荷：bash / zsh 用 `$SHELL -lic` 读 rc 文件，
/// 其余（fish 不认 POSIX 语法、dash 等不一定支持 `-i`）仍用原来的 `sh -c`。
/// 只跑一次、不做 `-lic || -lc || -c` 兜底：安装命令失败时重试会把升级跑两遍。
/// 用户显式选了启动标志（调用方已校验）时两边都用它，与版本探测保持一致。
/// 模板里不写双引号；`shell_single_quote` 转义单引号时生成的 `'"'"'` 总是成对的，
/// 外层转成 `\"` 后不改变 cmd.exe 引号的奇偶，`wsl.exe --exec` 拆参数时再还原成 `"`。
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
fn wsl_login_shell_payload(command: &str, flag: Option<&str>) -> String {
    let (login_flag, sh_flag) = flag.map_or(("-lic", "-c"), |flag| (flag, flag));
    format!(
        "case ${{SHELL##*/}} in bash|zsh) s=$SHELL f={login_flag};; *) s=sh f={sh_flag};; esac; exec $s $f {}",
        shell_single_quote(command)
    )
}

#[cfg(target_os = "windows")]
fn build_wsl_tool_action_line(
    distro: &str,
    command: &str,
    force_shell: Option<&str>,
    force_shell_flag: Option<&str>,
) -> Result<String, String> {
    if !is_valid_wsl_distro_name(distro) {
        return Err(format!("Invalid WSL distro name: {distro}"));
    }

    // 未指定 shell 时，交给用户的登录 shell 跑（#8110）：裸 `sh -c` 不读 rc 文件，
    // nvm / mise / fnm 放进 PATH 的 npm 找不到。
    // 必须用 `--exec`：`-- <命令行>` 会先经 WSL 默认 shell 的 `$SHELL -c` 解析一遍，
    // 载荷里只在内层定义的 `$s` / `$f` 会被提前展开成空串（同 tool_uninstall::wsl_process）。
    let Some(force_shell) = force_shell else {
        if let Some(flag) = force_shell_flag.filter(|flag| !is_valid_shell_flag(flag)) {
            return Err(format!("Invalid WSL shell flag: {flag}"));
        }
        return Ok(format!(
            "wsl.exe -d {distro} --exec sh -c {}",
            windows_cmd_double_quote_arg(&wsl_login_shell_payload(command, force_shell_flag))
        ));
    };
    let shell = force_shell.rsplit('/').next().unwrap_or(force_shell);
    if !is_valid_shell(shell) {
        return Err(format!("Invalid WSL shell: {shell}"));
    }

    let flag = if let Some(flag) = force_shell_flag {
        if !is_valid_shell_flag(flag) {
            return Err(format!("Invalid WSL shell flag: {flag}"));
        }
        flag
    } else {
        default_flag_for_shell(shell)
    };

    // 同上用 `--exec`：否则 WSL 默认 shell 先把命令里的 `$(mktemp)` / `$tmp` / `$?` 展开掉，
    // 官方安装脚本根本跑不起来。
    Ok(format!(
        "wsl.exe -d {distro} --exec {shell} {flag} {}",
        windows_cmd_double_quote_arg(command)
    ))
}
/// 取路径的父目录(纯字符串截断,不碰 fs):`/a/b/npm` → `/a/b`、`C:\a\b\npm.cmd`
/// → `C:\a\b`、混合分隔符 `C:\a/b\npm` → `C:\a/b`。无父目录返回空串。
///
/// 平台无关:`\` 和 `/` 都识别,取两者最右出现位置。`Option<usize>` 的 Ord 让
/// `None < Some(_)`,所以 `rfind('\\').max(rfind('/'))` 自动取存在的那个、两者都
/// 存在时取靠右的——比 `or_else` 优先取一种正确(混合分隔符不会拿错父目录)。
/// 跨平台 fs separator 在两侧均接受,使 macOS/Linux 上的 cargo test 也能跑 Windows
/// 路径用例(`parent_dir_cases::mixed_separators_takes_rightmost`)。空串语义由上游
/// `sibling_bin` 的 `is_empty()` 检查转成 None → 锚定整体退化到静态兜底。
pub(super) fn parent_dir(p: &str) -> String {
    match p.rfind('\\').max(p.rfind('/')) {
        Some(i) if i > 0 => p[..i].to_string(),
        _ => String::new(),
    }
}

/// 从 canonicalize 后的真身路径提取 Homebrew formula 名：
/// `/opt/homebrew/Cellar/gemini-cli/0.13.0/...` → `Some("gemini-cli")`。
/// 非 Cellar 路径（= 不是 formula，可能是 Homebrew 的 node 装的 npm 全局包）返回 None。
/// 关键区分：formula 即便内部用 node，真身也落在 `Cellar/<formula>/` 下；而 Homebrew
/// npm 全局包落在 `/opt/homebrew/lib/node_modules`（不含 Cellar）。两者升级命令不同。
#[cfg(not(target_os = "windows"))]
pub(super) fn brew_formula_from_path(real: &str) -> Option<String> {
    brew_token_from_path(real, "Cellar")
}

/// 从 canonicalize 后的真身路径提取 Homebrew cask token：
/// `/opt/homebrew/Caskroom/codex/0.146.0/bin/codex` → `Some("codex")`。
/// 非 Caskroom 路径返回 None。Cask 是预编译二进制，不走 node；若误判成 Homebrew
/// npm 全局包，会用 sibling `npm i -g` 覆盖 `/opt/homebrew/bin/<tool>` 并触发 EEXIST。
#[cfg(not(target_os = "windows"))]
pub(super) fn brew_cask_from_path(real: &str) -> Option<String> {
    brew_token_from_path(real, "Caskroom")
}

/// Homebrew 安装目录形如 `<prefix>/{Cellar,Caskroom}/<token>/<version>/...`。
/// 取出 `marker` 后的第一段作为 formula 名或 cask token；大小写不敏感，兼容
/// `/usr/local/Caskroom`（Intel）与 `/opt/homebrew/Caskroom`（Apple Silicon）。
#[cfg(not(target_os = "windows"))]
fn brew_token_from_path(real: &str, marker: &str) -> Option<String> {
    let mut segs = real.split('/');
    while let Some(seg) = segs.next() {
        if seg.eq_ignore_ascii_case(marker) {
            return segs.next().filter(|s| !s.is_empty()).map(|s| s.to_string());
        }
    }
    None
}

/// Cellar formula 或 Caskroom cask 都由 Homebrew 拥有，升级必须走 brew，
/// 不能落到 sibling npm。任一命中即视为 brew-managed。
#[cfg(not(target_os = "windows"))]
pub(super) fn is_brew_managed_path(real: &str) -> bool {
    brew_formula_from_path(real).is_some() || brew_cask_from_path(real).is_some()
}

/// xAI's native installer uses `~/.grok/bin` for its launchers and
/// `~/.grok/downloads/grok-<platform>` for the downloaded binary. The launcher
/// directory also covers the default Windows layout, where the executable is
/// copied instead of symlinked. Checking the real target additionally supports
/// a custom `$GROK_BIN_DIR` on POSIX, whose launcher still points into the
/// standard downloads directory.
fn is_grok_native_install(bin_path: &str, real_target: &str) -> bool {
    [bin_path, real_target].iter().any(|path| {
        let normalized = path.replace('\\', "/").to_ascii_lowercase();
        normalized.contains("/.grok/bin/") || normalized.contains("/.grok/downloads/grok-")
    })
}

fn last_path_segment_lower(path: &str) -> String {
    path.rsplit(['/', '\\'])
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase()
}

/// MiniMax Code 官方 installer 的入口布局（见 `mcode_extra_search_paths`）：POSIX 为
/// `<root>/bin/mcode`（读 `<root>/current` 再转发的 sh launcher，不是软链），Windows 的
/// `mcode.cmd` 直接放在 `<root>` 下。显式传参而不是在函数里 `cfg`，两种布局都能在任一
/// 平台上单测。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum McodeLayout {
    Posix,
    Windows,
}

impl McodeLayout {
    pub(super) const NATIVE: Self = if cfg!(target_os = "windows") {
        Self::Windows
    } else {
        Self::Posix
    };
}

/// 从入口路径推出安装根目录候选（installer 的 `MCODE_INSTALL_DIR`）。只是候选，是否真
/// 属于 installer 由调用方判定。只有 POSIX 布局才去掉入口所在的那层 `bin`：Windows 的
/// 根目录本身可以叫 `bin`（如 `MCODE_INSTALL_DIR=C:\Users\me\bin`），不能再上跳一级。
fn mcode_install_root_candidate(path: &str, layout: McodeLayout) -> String {
    let dir = parent_dir(path);
    if layout == McodeLayout::Posix && last_path_segment_lower(&dir) == "bin" {
        parent_dir(&dir)
    } else {
        dir
    }
}

/// 若入口位于默认安装目录 `.minimax-code`，返回该目录。纯字符串、不碰 fs（与 POSIX
/// 锚定的纯函数约定一致）；自定义 `MCODE_INSTALL_DIR` 由 `installs_anchored_command`
/// 里的 `mcode_receipt_install_root` 按回执认领，这里只兜底回执缺失的情况。
/// 先看 `bin_path`：Windows 的 `real` 是 canonicalize 出的 `\\?\` verbatim 路径，
/// 不宜原样交给 installer；`real_target` 覆盖用户自建软链指向 launcher 的情况。
pub(super) fn mcode_script_install_root(
    bin_path: &str,
    real_target: &str,
    layout: McodeLayout,
) -> Option<String> {
    [bin_path, real_target].iter().find_map(|path| {
        let root = mcode_install_root_candidate(path, layout);
        (last_path_segment_lower(&root) == ".minimax-code").then_some(root)
    })
}

/// Kimi Code 的 `upgrade` 子命令 0.43.0 起才有 `-y, --yes`。更早的版本把 `--yes` 当成主命令
/// 的全局选项吞掉，非 TTY（静默 lifecycle 正是如此）下只打印手动升级提示就 exit 0，
/// `kimi upgrade --yes || <fallback>` 的兜底永不触发，用户看到「版本没有变化」（#9032）。
const KIMI_UPGRADE_YES_MIN_VERSION: &str = "0.43.0";

fn kimi_upgrade_ignores_yes(version: Option<&str>) -> bool {
    version.and_then(|v| compare_semver(v, KIMI_UPGRADE_YES_MIN_VERSION))
        == Some(std::cmp::Ordering::Less)
}

/// Kimi Code 官方 installer 的布局：两平台都是 `<KIMI_INSTALL_DIR>/bin/kimi[.exe]`
/// 原生二进制。npm 版的真身在 `node_modules` 下（Windows 入口是 `kimi.cmd`），不算。
/// 先看真身：POSIX 用户自建的软链（如 `~/.local/bin/kimi`）指回安装目录时，installer
/// 必须写回真身所在的那处；Windows 的真身是 canonicalize 出的 `\\?\` verbatim 路径，
/// 交给 installer 前还原。纯字符串、不碰 fs。
fn kimi_native_install_root(bin_path: &str, real_target: &str) -> Option<String> {
    let normalized_real = real_target.replace('\\', "/").to_ascii_lowercase();
    if normalized_real.contains("/node_modules/") {
        return None;
    }
    #[cfg(not(target_os = "windows"))]
    if is_brew_managed_path(real_target) {
        return None;
    }
    let real = match real_target.strip_prefix(r"\\?\UNC\") {
        Some(unc) => format!(r"\\{unc}"),
        None => real_target
            .strip_prefix(r"\\?\")
            .unwrap_or(real_target)
            .to_string(),
    };
    let root = [real.as_str(), bin_path].into_iter().find_map(|path| {
        if !matches!(last_path_segment_lower(path).as_str(), "kimi" | "kimi.exe") {
            return None;
        }
        let bin_dir = parent_dir(path);
        if last_path_segment_lower(&bin_dir) != "bin" {
            return None;
        }
        let root = parent_dir(&bin_dir);
        (!root.is_empty()).then_some(root)
    });
    root
}

/// 旧版 Kimi Code（见 `KIMI_UPGRADE_YES_MIN_VERSION`）的升级命令：跳过会假成功的
/// `kimi upgrade --yes`。包管理器认得的安装（npm / Volta / bun / pnpm / Homebrew）走锚定的包管理器；
/// 先查它，因为 Volta 的 `bin/kimi[.exe]` shim 不解析到 `node_modules`，会被误认成原生
/// 布局、让 installer 覆盖 shim。其余原生安装重跑官方 installer。都认不出时返回 None，
/// 交回普通锚定。
fn kimi_legacy_update_command(inst: &ToolInstallation) -> Option<String> {
    let real_target = inst.real.to_string_lossy();
    #[cfg(not(target_os = "windows"))]
    let package_command = package_manager_anchored_command_for_install_with_resolver(
        "kimi",
        inst,
        resolve_manager_on_path,
    );
    #[cfg(target_os = "windows")]
    let package_command =
        package_manager_anchored_command_from_paths("kimi", &inst.path, &real_target);
    package_command.or_else(|| {
        kimi_native_install_root(&inst.path, &real_target)
            .map(|root| kimi_installer_update_command(&root))
    })
}

/// 按 installer 写在 `<root>/install.json` 的回执认领安装目录——自定义
/// `MCODE_INSTALL_DIR` 的目录名不固定，只能靠它（schema 1/2 都有 `product` /
/// `updateOwner` / `prefix`）。返回回执里的 `prefix` 原值：installer 以
/// `path.resolve(prefix) === path.resolve(MCODE_INSTALL_DIR)` 判定归属，传原值才会
/// 原地升级而非走 repair 迁移。要求 `prefix` 与回执所在目录是同一目录，挡住拷贝来的回执。
pub(super) fn mcode_receipt_install_root(entry: &str, layout: McodeLayout) -> Option<String> {
    let root = std::path::PathBuf::from(mcode_install_root_candidate(entry, layout));
    let text = std::fs::read_to_string(root.join("install.json")).ok()?;
    // install.ps1 用 `Set-Content -Encoding UTF8` 写回执，Windows PowerShell 5.1 会带
    // UTF-8 BOM；serde_json 不跳过 BOM，不剥掉就在第 1 列报错、退回全局 npm。
    let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
    let receipt: serde_json::Value = serde_json::from_str(text).ok()?;
    let field = |key: &str| receipt.get(key).and_then(serde_json::Value::as_str);
    if field("product")? != "minimax-code" || field("updateOwner")? != "npm-prefix" {
        return None;
    }
    let prefix = field("prefix")?;
    let same_dir = std::fs::canonicalize(prefix).ok()? == std::fs::canonicalize(&root).ok()?;
    same_dir.then(|| prefix.to_string())
}

/// Pi 官方独立安装器把入口放在 `<agentDir>/bin/`（同目录含 `pi-launcher.js`），
/// 并在 `<agentDir>/install/managed-install.json` 写入 `"kind": "pi-managed-install"`。
pub(super) fn is_pi_managed_install(entry: &str) -> bool {
    let Some(bin_dir) = Path::new(entry).parent() else {
        return false;
    };
    if !bin_dir.join("pi-launcher.js").is_file() {
        return false;
    }
    let Some(agent_dir) = bin_dir.parent() else {
        return false;
    };
    let Ok(text) = std::fs::read_to_string(agent_dir.join("install").join("managed-install.json"))
    else {
        return false;
    };
    let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
    serde_json::from_str::<serde_json::Value>(text)
        .ok()
        .and_then(|v| v.get("kind")?.as_str().map(|s| s == "pi-managed-install"))
        .unwrap_or(false)
}

/// 仅由安全字符组成的路径保持简洁展示，其余路径按 POSIX 单引号字面量转义。
/// 自定义 prefix / 包管理器路径即使不含空格，也可能包含括号、引号或 `$`。
#[cfg(not(target_os = "windows"))]
fn quote_path_for_shell(p: &str) -> String {
    if !p.is_empty()
        && p.bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"/._-".contains(&byte))
    {
        p.to_string()
    } else {
        shell_single_quote(p)
    }
}

/// 锚定路径走 `.bat` 文件且**被 `call` 调用**,需要为 batch 特殊字符做两层防御:
///
/// **(1) `%` 经历两轮 percent expansion → 用 4 个 `%` 转义**。.bat 中字面 `%` 的
/// 标准转义是 `%%`,但 `call` 命令(Microsoft `call /?`:"percent (%) expansion is
/// performed on each parameter")**在 batch parser 处理完 `%%` → `%` 后自己再做一轮**。
/// 所以源 .bat 里写 `%%FOO%%`,batch 一轮变 `%FOO%`,call 二轮当成 variable reference
/// 又展开一次——要让最终 call 看到字面 `%FOO%` 必须写 `%%%%FOO%%%%`(一轮 → `%%FOO%%`,
/// 二轮 → `%FOO%` 字面)。这是 cmd 唯一**引号无法保护**的字符:引号内的 `%` 仍参与
/// 两轮 expansion。
///
/// **(2) token 边界 / escape 字符触发外层双引号**:`' '` `'&'` `'('` `')'` `'^'`
/// `';'` `'<'` `'>'` `'|'` `','` 任一出现即包引号。NTFS 允许这些字符出现在路径中,
/// 不包会让 cmd 把路径切成多 token、`^` 又会触发 escape;引号内它们是字面意义,
/// 而且 call 二次解析对引号内的它们也不会做特殊处理(`^` 在引号内失去 escape 作用,
/// token 边界字符在引号内是字面)。
///
/// `!`(delayed expansion)只在 `setlocal enabledelayedexpansion` 下生效——我们
/// .bat 头只有 `chcp 65001` 和 `@echo off`、没开,所以不需要处理。`'` 在 cmd 中无特殊意义。
///
/// 镜像 POSIX `quote_path_for_shell` 的"轻量条件包装"语义:不含任何特殊字符就保持
/// 裸路径(命令展示更干净),否则用 `win_double_quote` 包并做必要转义。
#[cfg(target_os = "windows")]
pub(super) fn win_quote_path_for_batch(p: &str) -> String {
    // `%` 经历两轮 expansion:.bat parser 一轮 + `call` 二轮(Microsoft `call /?`:
    // "percent (%) expansion is performed on each parameter")。要让 call 最终看到
    // 字面 `%` 需要 4 个 → `%%%%`(batch 一轮 → `%%`,call 二轮 → `%` 字面)。
    // 引号内仍参与两轮 expansion,所以这一步独立于外层引号、必须无条件做。
    let escaped = if p.contains('%') {
        p.replace('%', "%%%%")
    } else {
        p.to_string()
    };
    // 注:`needs_quote` 基于**原路径** `p` 判断,不能用 `escaped`——后者引入的 `%`
    // 字符不算"特殊触发字符",否则含 `%` 的路径会被错误地额外加引号。
    let needs_quote = p
        .chars()
        .any(|c| matches!(c, ' ' | '&' | '(' | ')' | '^' | ';' | '<' | '>' | '|' | ','));
    if needs_quote {
        win_double_quote(&escaped)
    } else {
        escaped
    }
}

/// Windows 版 sibling 推导:在 `<bin_path 父目录>` 下按 `ext_candidates` 顺序找
/// 第一个存在的 `<exe_basename>.<ext>` 文件,返回该绝对路径。
///
/// **与 POSIX `sibling_bin` 的关键区别:这里碰 fs**——Windows 上 npm/pnpm 的入口
/// 实际扩展名可能是 `.cmd` 也可能是 `.exe`(Node.js installer 装的是 `npm.cmd`、
/// 部分 pnpm 是 `pnpm.exe`),纯字符串拼接无法知道哪个真的存在,猜错会拼出
/// "GUI 执行时 file not found" 的命令。fs 检查放进 helper、单测用 tempdir 覆盖,
/// 让上层 `anchored_command_from_paths` 仍保持"接收已锚定路径"的接口形态。
///
/// **TOCTOU 是 by design**:预检 `is_file` 是为了让确认对话框展示真实命令字符串;
/// 检查到执行之间被外部进程(卸载器 / nvm switch / 杀软隔离)移走文件 → cmd /C
/// 报 ENOENT,toast 显示错误。不要在执行前再做二次预检——双重 syscall 也解决不了 race。
///
/// 候选扩展名顺序按工具 idiom:npm/pnpm 优先 `.cmd`(node 装的),volta 优先 `.exe`
/// (Volta 是 Rust 写的 native binary)。
///
/// **不用 `which::which_in` 的理由**:per-tool 扩展名优先级(volta 偏 `.exe`、npm/pnpm
/// 偏 `.cmd`)与 PATHEXT 的固定顺序不一致,而且只为这一处加 `which` 依赖收益不抵 audit
/// surface。`PathBuf::join` 让 separator 选择交给 std,避免 `format!("{dir}\\...")`
/// 硬编码 `\\` 在混合分隔符 bin_path 下产出丑陋路径。
///
/// 空 dir 或所有候选都不存在 → None,上游退化到静态命令,与 POSIX 路径同款语义。
#[cfg(target_os = "windows")]
pub(super) fn sibling_bin_with_ext(
    bin_path: &str,
    exe_basename: &str,
    ext_candidates: &[&str],
) -> Option<String> {
    let dir = parent_dir(bin_path);
    if dir.is_empty() {
        return None;
    }
    let dir = std::path::PathBuf::from(dir);
    for ext in ext_candidates {
        let candidate = dir.join(format!("{exe_basename}.{ext}"));
        if candidate.is_file() {
            return Some(candidate.to_string_lossy().into_owned());
        }
    }
    None
}

/// 返回 `<bin_path 同目录>/<exe>` 的绝对路径。bin_path 是命令行命中的入口
/// (如 `/opt/homebrew/bin/gemini`、`~/.volta/bin/codex`),`exe` 是与之共处一个
/// bin 目录的另一个可执行(`brew` / `volta` / `bun` / `npm`)——这些包管理器
/// 都把自己的 cli 跟它们安装的命令并列放在同一个 bin 目录,所以"同目录推导"
/// 是可靠的绝对路径来源。
///
/// **dir 为空(bin_path 不含 `/`) → 返回 None**:此时无法推导出绝对路径,让上游
/// `anchored_command_from_paths` 整体退化为 None,调用方落到静态命令兜底——而非
/// 悄悄拼出 `npm i -g <pkg>` 这种依赖 PATH 的指令,违背"必须绝对路径"不变量。
/// 实际从 `enumerate_tool_installations` 走的 bin_path 都是 `Path::display()` 出
/// 来的绝对路径,这条防线不期望被触发,但闭合了 helper 与函数文档的语义一致。
#[cfg(not(target_os = "windows"))]
pub(super) fn sibling_bin(bin_path: &str, exe: &str) -> Option<String> {
    let dir = parent_dir(bin_path);
    if dir.is_empty() {
        None
    } else {
        Some(format!("{dir}/{exe}"))
    }
}

/// Build an npm command anchored to the same Node installation as `bin_path`.
///
/// npm's POSIX launcher is normally a JavaScript file with an
/// `#!/usr/bin/env node` shebang. Calling npm by absolute path therefore does
/// not make it independent of PATH: `env` still needs to find `node`. GUI apps
/// commonly inherit only the system PATH, while nvm/fnm/mise keep Node in a
/// user directory. Prefixing npm's sibling directory makes both npm and its
/// transitive Node interpreter resolve to the installation we selected.
#[cfg(not(target_os = "windows"))]
fn anchored_npm_command(bin_path: &str, args: &str) -> Option<String> {
    let dir = parent_dir(bin_path);
    if dir.is_empty() {
        return None;
    }
    let npm = sibling_bin(bin_path, "npm")?;
    Some(format!(
        "PATH={}:\"$PATH\" {} {args}",
        shell_single_quote(&dir),
        quote_path_for_shell(&npm)
    ))
}

/// POSIX 官方自升级内部再调 npm 时，用环境变量放行该包的 postinstall 与 optional
/// dependency（含义同 `npm_install_extra_args`），只作用于紧随其后的那条命令。
#[cfg(not(target_os = "windows"))]
fn npm_scripts_env_prefix(pkg: &str) -> String {
    format!("npm_config_allow_scripts={pkg} npm_config_ignore_scripts=false npm_config_include=optional ")
}

#[cfg(not(target_os = "windows"))]
fn anchored_official_update_command(tool: &str, bin_path: &str) -> Option<String> {
    tool_spec(tool)
        .official_update_args
        .map(|args| format!("{} {args}", quote_path_for_shell(bin_path)))
}

#[cfg(target_os = "windows")]
fn anchored_official_update_command(tool: &str, bin_path: &str) -> Option<String> {
    tool_spec(tool)
        .official_update_args
        .map(|args| format!("{} {args}", win_quote_path_for_batch(bin_path)))
}

/// Grok Build 原生安装的升级命令 = `<bin 绝对> update || <官方 installer>`。
///
/// **为什么唯独 native Grok 的 self-update 需要 fallback**（claude native / hermes 都没有）：
/// `grok update` 虽然是自包含 Rust 二进制的子命令，**却把 npm 当成自己的分发管道**——
/// 先 spawn `npm view @xai-official/grok version --json` 查最新版，再 spawn
/// `npm i -g @xai-official/grok@<version>` 安装，由该包的 `postinstall.js` 从平台 optional
/// 依赖里解出二进制、安置成 `~/.grok/bin/grok-<version>` 并 relink `grok`。而 `npm` 自身是
/// `#!/usr/bin/env node` 脚本 → **native 安装也隐式硬依赖 PATH 里同时有 `npm` + `node`**。
/// GUI 进程 PATH 由 launchd 给、`run_tool_lifecycle_silently` 又是非登录 `bash -c`，
/// nvm/homebrew 下的 node+npm 均不可见 → grok 内部 spawn 得到 ENOENT，只向用户抛出
/// 费解的 `Error: No such file or directory (os error 2)`（实测复现）。
///
/// **这是上游换了机制**：0.2.111 及更早版本自更新是直接下载二进制到 `~/.grok/downloads/`
/// （彼时 `is_grok_native_install` 假设的 "native = 不碰 npm" 成立），0.2.112 起改走上述 npm
/// 管道（落点随之从 `downloads/` 变为 `bin/`）。**副作用**：npm 全局包那一处安装是
/// `grok update` 自己装出来的，非用户手动所为，故 native 用户也会被 enumerate 到两处；
/// 两处由同一次 postinstall 同步，版本恒等。
///
/// 这正是 `anchored_command_from_paths` 那条"绝对路径 + 必要时把解释器目录放 PATH 首位"
/// 不变量没覆盖的第三类：**执行体自身既不需要解释器、也已用绝对路径，却在内部再 spawn
/// 第三方 CLI**。`login_shell_path` 的 PATH 注入已让绝大多数机器上的 primary 直接成功；
/// 这条 fallback 覆盖的是"这台机器根本没装 node"——用官方 installer 装的用户完全可能如此。
///
/// **fallback 必须是官方 installer，不能是 `npm i -g`**：后者与 primary **同源**——primary
/// 失败的两种现实原因（本机无 node；npm registry 指向未同步该 tarball 的镜像，见
/// npmmirror dist-tag 事故）都会让 npm fallback 一并失败，`||` 形同虚设。官方 installer
/// 是唯一 node-free 的独立路径（只需 `curl`，在 `/usr/bin`，窄 PATH 下可用），且落点同为
/// `~/.grok/bin`，锚定语义分毫不动 —— 真正的降级冗余要求 fallback 与 primary **失败模式不相关**。
///
/// **这条 fallback 还兼具第三重作用：修复上游锚点（勿在重构时丢掉）**。
/// grok 的更新路径由 `~/.grok/config.toml` 的 `[cli] installer` 决定（`npm` / `internal` /
/// `gh-release`），而官方 install.sh 会**无条件把该字段覆写为 `internal`**（其 awk 段落先插入
/// `installer = "internal"`、再跳过 `[cli]` 段里已有的 `installer`/`channel` 行）。于是：
/// 用户一旦因 install 端的 npm fallback 被切进 npm 模式（postinstall.js 会写 `installer = "npm"`
/// 并在每次 npm 更新时重写，自我巩固），只要 npm 路径出任何问题，这里的 `||` 就会把他拉回
/// node-free 的 internal 模式，并顺带修好 npm 模式漏更新的 `~/.grok/bin/agent` launcher。
/// **实测验证**（2026-07-30，窄 PATH + `installer = "npm"`）：primary 抛 `os error 2` → fallback
/// 接管 → 装上最新版 → config 写回 `internal` → agent 对齐 → `.zshrc` 幂等更新不重复。
/// ⇒ install 端保留 npm fallback 是安全的（它是 x.ai 不可达时的唯一退路，防火墙场景需要），
/// 其副作用由本链自愈；**把这里换成 npm fallback 会同时废掉降级冗余和这条自愈路径**。
#[cfg(not(target_os = "windows"))]
fn grok_native_update_command(update: String) -> String {
    chain_update_commands(
        update,
        GROK_INSTALL_UNIX.to_string(),
        LifecycleCommandShell::Posix,
    )
}

/// Windows 版同上，fallback 换成官方 PowerShell installer。
/// **不走 `chain_update_commands`**：它会给 `||` 右侧加 `call`，而这里的 fallback 是
/// `powershell.exe`（不是 `.cmd`/`.bat`），不需要 `call`——与 `hermes_update_windows_command`
/// 同一理由。
#[cfg(target_os = "windows")]
fn grok_native_update_command(update: String) -> String {
    format!("{update} || {}", grok_install_windows_command())
}

/// 哪些工具的"官方 self-update"优先于包管理器升级（生成 `<tool> update || <pkg-mgr>`）。
///
/// **codex 刻意不在此列**：`codex update` 在 npm 安装上只是裸 `npm install -g
/// @openai/codex`（无 `@latest` / `--include=optional` / 不先卸载），却只检查 exit code、
/// 无条件打印 “Update ran successfully”。当 npm 把平台二进制 optional 依赖
/// `@openai/codex-<triple>` 漏装时它仍 **exit 0 假成功**，使外层 `||` 兜底被短路、损坏被
/// 成功 toast 掩盖（用户报告的 “Missing optional dependency” 即源于此）。因此 codex 一律走
/// npm 锚定升级；真正损坏（`runnable=false`）时由 `installs_anchored_command` 的门控改用
/// `codex_repair_command` 的 uninstall+install 自愈，而非交给 codex 自身的 self-update。
fn prefers_official_update(tool: &str, shell: LifecycleCommandShell) -> bool {
    match shell {
        LifecycleCommandShell::Posix => {
            matches!(
                tool,
                "claude" | "opencode" | "openclaw" | "kimi" | "omp" | "codebuddy"
            )
        }
        LifecycleCommandShell::WindowsBatch => {
            matches!(
                tool,
                // OpenCode 的 Windows `upgrade` 在 anomalyco/opencode#17295 修复前可能因
                // 安装方式探测失败弹交互 prompt（spawn npm.cmd 没传 shell:true）；静默
                // lifecycle 没有 stdin 会挂死，Windows 先锚到包管理器路径，等上游修了
                // 再把 opencode 加回这里。
                "claude" | "openclaw" | "kimi" | "omp" | "codebuddy"
            )
        }
    }
}

fn resolve_manager_on_path(manager: &str) -> Option<String> {
    let entry = resolve_path_default_entry(
        manager,
        CommandDeadline::from_timeout(Some(INSTALL_PROBE_TIMEOUT)),
    )
    .ok()
    .flatten()?;
    if !entry.launcher.is_file() {
        return None;
    }
    #[cfg(target_os = "windows")]
    let path = windows_shell_compatible_path(&entry.launcher);
    #[cfg(not(target_os = "windows"))]
    let path = entry.launcher;
    Some(path.to_string_lossy().into_owned())
}

/// Codex 平台分发包损坏的自愈命令。Codex 的 npm 包是「主包 `@openai/codex`（纯 JS
/// launcher）+ 平台二进制 optional 依赖 `@openai/codex-<triple>`」的分发模式（同 esbuild/swc）。
/// 当平台二进制缺失时 codex 跑不起来——`enumerate_tool_installations` 跑 `--version` 会拿到
/// “Missing optional dependency” 的非 0 退出，标记 `runnable=false`。此状态下普通
/// `npm i -g @pkg@latest` 是 **no-op**：npm 视 optional 依赖缺失为非致命，reify 又认为主包已是
/// 最新（外加半损坏留下的空 nested `node_modules` 残骸强化「tree 已满足」判断），不会补回平台
/// 二进制。唯一实测可靠的修复是先 `uninstall` 清掉残骸、再 `install` 装回完整的主包 + 平台二进制
/// （实测输出 `added 2 packages`）。
///
/// 锚定到与 codex 入口同目录的 npm，并把该目录放到每条 npm 命令的 PATH 首位，使 npm
/// 的 `#!/usr/bin/env node` 能找到同一安装下的 node，不依赖 GUI 非登录进程的 PATH。
/// `|| true` 让 uninstall 失败（如 nvm 上对半损坏包静默返回非 0）不触发外层 `set -e`
/// 中止，但随后的 install 若失败仍会被 `set -e` 捕获并上报给前端 toast。
///
/// **仅对会锚定到 sibling npm 的 node 管理器来源（nvm/fnm/mise/homebrew npm）生效**：
/// `runnable=false` 是宽信号（权限 / node 版本 / 任意 `--version` 失败皆可触发），非 npm
/// 全局安装各有自己的二进制分发与修复方式，无脑套 npm uninstall+install 会出错——Homebrew
/// formula / cask（real 在 `Cellar/` 或 `Caskroom/`）本应 `brew upgrade`，npm 够不到它反而旁路装第二份 npm
/// 全局 codex；Volta/Bun 本应 `volta install`/`bun add`，且 `~/.bun/bin` 下没有 npm、
/// `sibling_bin` 会拼出不存在的路径；system/未知来源无可靠 sibling npm。这些来源一律返回
/// None，让上游继续走 source-specific 的 `anchored_command_from_paths`。白名单与
/// `package_manager_anchored_command_from_paths` 的 sibling-npm 分支对齐。
/// 刻意**不**额外用 `inst.error` 文本确认「确系缺二进制」：enumerate 只保留 stderr 末尾 4 行，
/// 而 codex.js 抛错的 "Missing optional dependency" 行会被尾部 node stack `at ...` 行挤出窗口
/// （实测用户原始错误即如此），强加该条件反而漏修真实缺包；对 npm 全局安装，uninstall+install
/// 对各类损坏都是合理且不会更糟的修复。
#[cfg(not(target_os = "windows"))]
fn codex_repair_command(bin_path: &str, real: &str) -> Option<String> {
    codex_repair_command_with_resolver(bin_path, real, resolve_manager_on_path)
}

#[cfg(not(target_os = "windows"))]
fn codex_repair_command_with_resolver<F>(
    bin_path: &str,
    real: &str,
    resolve_manager: F,
) -> Option<String>
where
    F: Fn(&str) -> Option<String>,
{
    // brew formula / cask（real 在 Cellar 或 Caskroom）→ 不归 npm 管，交回 anchored 走 brew upgrade。
    // 官方独立安装同理：`CODEX_INSTALL_DIR` 可以指到 Homebrew / nvm 的 bin 目录，入口来源
    // 会被判成 homebrew / nvm，但真身在 standalone 发布包里，交回 anchored 重跑 installer。
    if is_brew_managed_path(real) || codex_standalone_install(bin_path, real).is_some() {
        return None;
    }
    let pkg = "@openai/codex";
    // 自带 sibling npm 的 node 管理器来源保持既有锚定形态。
    if matches!(
        infer_install_source(Path::new(bin_path)),
        "nvm" | "fnm" | "mise" | "homebrew"
    ) {
        let uninstall = anchored_npm_command(bin_path, &format!("uninstall -g {pkg}"))?;
        let install = anchored_npm_command(bin_path, &format!("i -g {pkg}@latest"))?;
        return Some(format!("{uninstall} || true; {install}"));
    }
    // 其他已验证归属的全局 npm prefix（如 ~/.npm-global、/usr/local）：用 `--prefix` 修复。
    let (pkg_name, prefix) =
        tool_uninstall::npm_prefix_for_paths("codex", bin_path, Path::new(real), false)?;
    if pkg_name != pkg {
        return None;
    }
    let npm = sibling_bin(bin_path, "npm")
        .filter(|p| Path::new(p).is_file())
        .or_else(|| resolve_manager("npm"))?;
    let dir = parent_dir(&npm);
    if dir.is_empty() {
        return None;
    }
    let prefix_quoted = quote_path_for_shell(&prefix.to_string_lossy());
    let npm_cmd = format!(
        "PATH={}:\"$PATH\" {}",
        shell_single_quote(&dir),
        quote_path_for_shell(&npm)
    );
    Some(format!(
        "{npm_cmd} uninstall -g --prefix {prefix_quoted} {pkg} || true; {npm_cmd} i -g --prefix {prefix_quoted} {pkg}@latest"
    ))
}

/// Windows 暂不做平台分发自愈：Windows 上 codex 的破坏模式不同（EPERM 文件锁 / 版本 bump
/// 残留，见 openai/codex#21872、#19824），且 `.bat` 链的错误处理与 POSIX `set -e` 语义不同，
/// 需要单独设计；先在本问题实际发生的 POSIX 平台落地。返回 None → 上游走正常锚定命令。
#[cfg(target_os = "windows")]
fn codex_repair_command(_bin_path: &str, _real: &str) -> Option<String> {
    None
}

#[cfg(not(target_os = "windows"))]
fn package_manager_anchored_command_from_paths(
    tool: &str,
    bin_path: &str,
    real_target: &str,
) -> Option<String> {
    // Cask 必须先于 formula：两者互斥（真身不会同时落在 Caskroom 和 Cellar），
    // 但先拦 cask 能避免未来路径里同时出现这两个段时误走 formula。
    if let Some(cask) = brew_cask_from_path(real_target) {
        let brew = sibling_bin(bin_path, "brew")?;
        return Some(format!(
            "{} upgrade --cask {cask}",
            quote_path_for_shell(&brew)
        ));
    }
    if let Some(formula) = brew_formula_from_path(real_target) {
        let brew = sibling_bin(bin_path, "brew")?;
        return Some(format!("{} upgrade {formula}", quote_path_for_shell(&brew)));
    }
    let NpmPackage {
        name: pkg,
        install_args,
    } = npm_package_for_install(tool, bin_path, real_target)?;
    let source = infer_install_source(Path::new(bin_path));
    // omp 的 npm 包只能由 bun 运行：除 bun 外的 node 管理器装不出能跑的 omp。
    if tool == "omp" && source != "bun" {
        return None;
    }
    match source {
        "volta" => {
            let volta = sibling_bin(bin_path, "volta")?;
            return Some(format!("{} install {pkg}", quote_path_for_shell(&volta)));
        }
        "bun" => {
            let bun = sibling_bin(bin_path, "bun")?;
            return Some(format!(
                "{} add -g {pkg}@latest",
                quote_path_for_shell(&bun)
            ));
        }
        // 自带同级 npm 的 node 管理器：落到下面锚定到那处的 npm。
        "nvm" | "fnm" | "mise" | "homebrew" => {}
        // system / 未知来源通常没有同级 npm，不能拼 `<dir>/npm`。若工具有官方
        // self-update，上层会直接锚到 CLI 自身；否则返回 None 走静态兜底。
        _ => return None,
    }
    anchored_npm_command(bin_path, &format!("i -g {pkg}@latest{install_args}"))
}

#[cfg(not(target_os = "windows"))]
fn package_manager_anchored_command_for_install_with_resolver<F>(
    tool: &str,
    inst: &ToolInstallation,
    resolve_manager: F,
) -> Option<String>
where
    F: Fn(&str) -> Option<String>,
{
    let real = inst.real.to_string_lossy();
    if let Some(cmd) = package_manager_anchored_command_from_paths(tool, &inst.path, &real) {
        return Some(cmd);
    }
    if is_brew_managed_path(&real) {
        return None;
    }
    let source = infer_install_source(Path::new(&inst.path));
    if tool == "omp" && source != "bun" {
        return None;
    }
    if source == "pnpm" {
        if is_native_executable(Path::new(&inst.path)) {
            return None;
        }
        // POSIX pnpm 的入口是普通脚本，canonicalize 后仍是 shim 本身。
        // 自升级失败时仍须保留 2.x 包归属，不能回退安装会覆盖入口的 opencode-ai。
        let package = if tool == "opencode"
            && (inst.version.as_deref().is_some_and(is_opencode_v2_version)
                || std::fs::read_to_string(&inst.path)
                    .is_ok_and(|shim| mentions_opencode_v2_package(&shim)))
        {
            OPENCODE_V2_NPM
        } else {
            npm_package_for_install(tool, &inst.path, &real)?
        };
        let pkg = package.name;
        let pnpm = sibling_bin(&inst.path, "pnpm")
            .filter(|p| Path::new(p).is_file())
            .or_else(|| resolve_manager("pnpm"))?;
        let dir = parent_dir(&pnpm);
        let bin_dir = Path::new(&inst.path).parent()?.to_string_lossy();
        if dir.is_empty() {
            return None;
        }
        // GUI 可能没有 PNPM_HOME；明确写回当前入口目录，并满足 pnpm 对该目录在 PATH
        // 中的要求。包目录仍由 pnpm 配置和恢复的登录 shell PNPM_HOME 决定。
        return Some(format!(
            "PATH={}:{}:\"$PATH\" {} add -g --global-bin-dir {} {pkg}@latest",
            shell_single_quote(&dir),
            shell_single_quote(&bin_dir),
            quote_path_for_shell(&pnpm),
            quote_path_for_shell(&bin_dir)
        ));
    }
    let (pkg_name, prefix) = tool_uninstall::npm_prefix(tool, inst)?;
    let NpmPackage {
        name: pkg,
        install_args,
    } = npm_package_by_name(tool, pkg_name)?;
    let npm = sibling_bin(&inst.path, "npm")
        .filter(|p| Path::new(p).is_file())
        .or_else(|| resolve_manager("npm"))?;
    let dir = parent_dir(&npm);
    if dir.is_empty() {
        return None;
    }
    Some(format!(
        "PATH={}:\"$PATH\" {} i -g --prefix {} {pkg}@latest{install_args}",
        shell_single_quote(&dir),
        quote_path_for_shell(&npm),
        quote_path_for_shell(&prefix.to_string_lossy())
    ))
}

/// 给定工具、原始 bin 路径（命令行命中的入口）、canonicalize 后的真身路径，
/// 推断"写回同一处"的锚定升级命令。**POSIX 版是纯函数（不碰 FS）**——真实 canonicalize
/// 由调用方做（`installs_anchored_command` 复用 enumerate 时算出的 `inst.real`),
/// 便于单测覆盖各包管理器分支。Windows 版同名函数因 sibling 扩展名歧义必须读 fs,
/// 是刻意保留的平台差异(详见 Windows 版本 doc)。
///
/// **关键不变量：返回的命令必须用绝对路径调用执行体；若执行体通过
/// `#!/usr/bin/env` 查找解释器，还必须把其同级 bin 目录显式放到 PATH 首位**。
/// 这条命令最终在 `run_tool_lifecycle_silently` 的非登录 `bash -c` 里执行——
/// GUI App 启动的进程 PATH 由 launchd / Windows Service / systemd 给,通常**不含**
/// `~/.local/bin` / `/opt/homebrew/bin` / `~/.volta/bin` 等用户级 bin 目录;而探测
/// 阶段 `try_get_version` 用的是 `$SHELL -lic`(登录+交互式,会读 .zshrc/.zprofile),
/// 两者 PATH 不对称。裸 `claude update` / `brew upgrade ...` 在 GUI 进程里大概率
/// `command not found`(exit 127)→ `set -e` 中止 → 用户看到失败 toast,锚定决策却
/// 已展示给用户"将写回原生那处"——欺骗性故障。
///
/// 判定顺序（命中即返回）：
/// ① Hermes → `<bin_path 绝对> update`;Hermes CLI 自己知道安装环境,避免 cc-switch
///    猜系统 `python3`/`python` 时撞上 Python 版本或 pyenv shim 问题。
/// ② Claude / Grok 原生安装器 → `<bin_path 绝对> update`；
///    bin_path 指向 launcher,launcher 内部 dispatch update 子命令。它不归 npm 管,
///    且在 PATH 里比 nvm/homebrew 更靠前,用 npm 升级会装到别处且被原生那份遮蔽。
///    MiniMax Code 的脚本安装同理不归全局 npm 管,但 `mcode update` 非 TTY 下不安装
///    (见 `official_update_args` 上方注释),改为带 `MCODE_INSTALL_DIR` 重跑官方 installer。
///    Codex 独立安装器同理:`codex update` 断网时假成功(见 `CODEX_INSTALL_UNIX`),
///    改为带 `CODEX_INSTALL_DIR` / `CODEX_HOME` 重跑官方 installer。
/// ③ Homebrew formula / cask（真身在 `Cellar/<formula>/` 或 `Caskroom/<token>/`）
///    → `<bin_path 同目录>/brew upgrade [--cask] <name>`；由 Homebrew 拥有,避免
///    self-update 或 sibling npm 改动包管理器管理的安装。
/// ④ 其余支持官方自升级的工具 → `<bin_path 绝对> update/upgrade || <原锚定包管理器命令>`；
///    Codex 的 self-update 只在部分 release 可用,所以保留 npm/brew/bun/volta fallback。
/// ⑤ 不支持官方自升级的 npm 全局包(例如 Gemini CLI，以及非 native 的 Grok Build) → 锚定到
///    "那处 bin 目录的 npm"。
#[cfg(all(not(target_os = "windows"), test))]
pub(super) fn anchored_command_from_paths(
    tool: &str,
    bin_path: &str,
    real_target: &str,
) -> Option<String> {
    anchored_command_with_package_resolver(tool, bin_path, real_target, || {
        package_manager_anchored_command_from_paths(tool, bin_path, real_target)
    })
}

#[cfg(not(target_os = "windows"))]
fn anchored_command_with_package_resolver<F>(
    tool: &str,
    bin_path: &str,
    real_target: &str,
    resolve_package_command: F,
) -> Option<String>
where
    F: FnOnce() -> Option<String>,
{
    let real_lower = real_target.to_ascii_lowercase();

    // Antigravity 原生二进制自升级（Homebrew cask 也标了 auto_updates，`brew upgrade` 默认跳过它）。
    if tool == "hermes" || tool == "agy" {
        return anchored_official_update_command(tool, bin_path);
    }
    // Qoder 原生安装（不在 node_modules 里）用 CLI 自己的 update；npm 安装照常锚定到那处 npm
    if matches!(tool, "qoder" | "qodercn")
        && !real_target.replace('\\', "/").contains("/node_modules/")
        && is_native_executable(Path::new(real_target))
    {
        return anchored_official_update_command(tool, bin_path);
    }
    if tool == "claude"
        && (real_lower.contains("/.local/share/claude/")
            || real_lower.contains("/claude/versions/"))
    {
        return anchored_official_update_command(tool, bin_path);
    }
    if tool == "grok" && is_grok_native_install(bin_path, real_target) {
        // `[cli] installer = "npm"`（npm 包的 postinstall 写入）下，`grok update` 会 spawn
        // `npm i -g @xai-official/grok@<version>`，靠 postinstall relink `~/.grok/bin/grok`。
        // npm 12 拦截后仍 exit 0，`||` 后的官方 installer 不会接手，用户继续跑旧版。
        // 环境变量只作用于 `||` 左侧这一条；internal / gh-release 模式不经 npm，不受影响。
        return Some(grok_native_update_command(format!(
            "{}{}",
            npm_scripts_env_prefix("@xai-official/grok"),
            anchored_official_update_command(tool, bin_path)?
        )));
    }
    if tool == "mcode" {
        if let Some(root) = mcode_script_install_root(bin_path, real_target, McodeLayout::Posix) {
            return Some(mcode_installer_update_command(&root));
        }
    }
    if tool == "codex" {
        if let Some(install) = codex_standalone_install(bin_path, real_target) {
            return Some(codex_installer_update_command(&install));
        }
    }
    // Nix 安装 `omp update` 只提示去改 flake 就 exit 0，执行它会报假成功。
    if tool == "omp" && real_lower.starts_with("/nix/store/") {
        return None;
    }
    let package_command = resolve_package_command();
    if is_brew_managed_path(real_target) {
        return package_command;
    }
    if prefers_official_update(tool, LifecycleCommandShell::Posix) {
        let mut update = anchored_official_update_command(tool, bin_path)?;
        // npm-installed Claude / OpenCode delegate updates to npm. Keep the npm 12
        // postinstall and optional dependency settings scoped to this process
        // tree; other installation sources retain their own update policy.
        // Gate on the real target rather than the launcher's source so npm
        // prefixes classified as `system` (Intel Homebrew node, nodejs.org pkg,
        // ~/.npm-global, distro node) are covered too: they have no sibling-npm
        // fallback, so a false-success update there could never self-heal.
        // Bun-installed OpenCode upgrades through bun, not npm.
        let npm_scripts_package = match tool {
            "claude" => Some("@anthropic-ai/claude-code"),
            "opencode" if !real_lower.contains("/.bun/") => {
                npm_package_for_install(tool, bin_path, real_target).map(|pkg| pkg.name)
            }
            _ => None,
        };
        if let Some(pkg) = npm_scripts_package {
            if real_lower.contains(&format!("/node_modules/{pkg}/")) {
                update = format!("{}{update}", npm_scripts_env_prefix(pkg));
            }
        }
        return Some(match package_command {
            Some(fallback) => chain_update_commands(update, fallback, LifecycleCommandShell::Posix),
            None => update,
        });
    }
    package_command
}

#[cfg(target_os = "windows")]
fn package_manager_anchored_command_from_paths(
    tool: &str,
    bin_path: &str,
    real_target: &str,
) -> Option<String> {
    package_manager_anchored_command_with_resolver(
        tool,
        bin_path,
        real_target,
        resolve_manager_on_path,
    )
}

#[cfg(target_os = "windows")]
fn package_manager_anchored_command_with_resolver<F>(
    tool: &str,
    bin_path: &str,
    real_target: &str,
    resolve_manager: F,
) -> Option<String>
where
    F: Fn(&str) -> Option<String>,
{
    let source = infer_install_source(Path::new(bin_path));
    // omp 的 npm 包只能由 bun 运行，这里的 npm / Volta / pnpm 都装不出能跑的 omp。
    if tool == "omp" && source != "bun" {
        return None;
    }

    match source {
        "volta" => {
            let pkg = npm_package_for_install(tool, bin_path, real_target)?;
            let volta = sibling_bin_with_ext(bin_path, "volta", &["exe", "cmd"])?;
            Some(format!(
                "{} install {}",
                win_quote_path_for_batch(&volta),
                pkg.name
            ))
        }
        "bun" => {
            let pkg = npm_package_for_install(tool, bin_path, real_target)?;
            let bun = sibling_bin_with_ext(bin_path, "bun", &["exe", "cmd"])
                .or_else(|| resolve_manager("bun"))?;
            Some(format!(
                "{} add -g {}@latest",
                win_quote_path_for_batch(&bun),
                pkg.name
            ))
        }
        "pnpm" => {
            if is_native_executable(Path::new(bin_path)) {
                return None;
            }
            let pkg = npm_package_for_install(tool, bin_path, real_target)?;
            let pnpm = sibling_bin_with_ext(bin_path, "pnpm", &["cmd", "exe"])
                .or_else(|| resolve_manager("pnpm"))?;
            Some(format!(
                "{} add -g {}@latest",
                win_quote_path_for_batch(&pnpm),
                pkg.name
            ))
        }
        // 兜底 = npm 类:校验目录确实属于该工具的 npm 包后再锚定到 sibling 或 PATH 上的
        // npm.cmd + 显式 `--prefix`,覆盖 `%APPDATA%\npm`、自定义 prefix,并拦截 Scoop/
        // Chocolatey 等与 npm 同目录的原生可执行文件。
        _ => {
            let (pkg_name, prefix) =
                tool_uninstall::npm_prefix_for_paths(tool, bin_path, Path::new(real_target), true)?;
            let NpmPackage {
                name: pkg,
                install_args,
            } = npm_package_by_name(tool, pkg_name)?;
            let npm = sibling_bin_with_ext(bin_path, "npm", &["cmd", "exe"])
                .or_else(|| resolve_manager("npm"))?;
            let prefix = windows_shell_compatible_path(&prefix);
            Some(format!(
                "{} i -g --prefix {} {pkg}@latest{install_args}",
                win_quote_path_for_batch(&npm),
                win_quote_path_for_batch(&prefix.to_string_lossy()),
            ))
        }
    }
}

#[cfg(target_os = "windows")]
fn wrap_windows_npm_scripts_env(pkg: &str, update_cmd: &str) -> String {
    // 作用域只覆盖这一条自升级命令：`&& endlocal` 在成功时恢复原环境，`|| (endlocal &
    // verify other 2>nul)` 在失败时既恢复原环境又把非零状态传给外层 `||` fallback 和
    // `if errorlevel 1`。不用 `enabledelayedexpansion`（会吞路径里的 `!`）。
    format!(
        r#"(setlocal & set "npm_config_allow_scripts={pkg}" & set "npm_config_ignore_scripts=false" & set "npm_config_include=optional" & (call {update_cmd} && endlocal || (endlocal & verify other 2>nul)))"#
    )
}

/// Windows 版锚定命令生成。对平台确认可静默运行的工具优先使用官方 CLI 自升级；
/// 对 npm/Volta/pnpm/Bun 这类可确认写回位置的安装，再接一个包管理器 fallback。不存在 brew/claude-native
/// (Windows 没 Homebrew；Grok native 使用 PowerShell installer)。
/// Scoop/Chocolatey/winget/nvm-windows/MS Store node 下的 npm 全局包会校验
/// `node_modules/<pkg>/package.json` + shim 归属后再锚定到 sibling 或 PATH 上的 `npm.cmd --prefix`。
///
/// **与 POSIX 版的语义差异**:POSIX 版是纯函数(不碰 fs),Windows 版通过
/// `sibling_bin_with_ext` 与 `npm_prefix_for_paths` 读 fs 来探明扩展名(`.cmd` vs `.exe`)
/// 与包归属——Node installer 装 `.cmd`、Volta 装 `.exe`,纯字符串拼接无法消歧。这一平台差异
/// **被刻意保留**:测试用 tempdir 隔离 fs,生产侧 TOCTOU 是 by design(见 `sibling_bin_with_ext` doc)。
///
/// `real_target` 维持与 POSIX 版的签名对称，并辅助识别 Grok native 与 npm 真身归属。
///
/// **关键不变量同 POSIX 版:返回的命令必须用绝对路径,不依赖 PATH**。Windows GUI
/// 进程 PATH 由 Service Control Manager / explorer.exe 给,通常不含用户 `%LOCALAPPDATA%`
/// 下的 Volta/pnpm 路径;`$SHELL -lic` 的探测时 PATH 与执行时 PATH 不对称。
///
/// 判定顺序(命中即返回):
/// ① hermes / Grok native → `<bin_path> update`;CLI 自己处理安装环境。
///    MiniMax Code 脚本安装 → 带 `MCODE_INSTALL_DIR` 重跑官方 PowerShell installer。
///    Codex 独立安装 → 带 `CODEX_INSTALL_DIR` / `CODEX_HOME` 重跑官方 PowerShell installer。
/// ② 支持官方自升级且 Windows 可安全静默执行的工具 → `<bin_path> update/upgrade || call <包管理器 fallback>`。
/// ③ 其余 npm 工具 → sibling / PATH `npm.cmd`/`.exe` i -g --prefix <prefix> <pkg>@latest。
///
/// 包管理器 fallback 在无可用 sibling / PATH 管理器且无法校验归属时返 None,
/// 支持官方自升级的工具仍返回 `<bin_path> update/upgrade`,其余工具才返 None
/// 让上游兜回静态命令、`anchored=false` 或 `Unmanaged`。
#[cfg(target_os = "windows")]
pub(super) fn anchored_command_from_paths(
    tool: &str,
    bin_path: &str,
    real_target: &str,
) -> Option<String> {
    anchored_command_from_paths_with_resolver(tool, bin_path, real_target, resolve_manager_on_path)
}

#[cfg(target_os = "windows")]
fn anchored_command_from_paths_with_resolver<F>(
    tool: &str,
    bin_path: &str,
    real_target: &str,
    resolve_manager: F,
) -> Option<String>
where
    F: Fn(&str) -> Option<String>,
{
    // Antigravity 原生二进制自升级（Homebrew cask 也标了 auto_updates，`brew upgrade` 默认跳过它）。
    if tool == "hermes" || tool == "agy" {
        return anchored_official_update_command(tool, bin_path);
    }
    // Qoder 原生安装（不在 node_modules 里）用 CLI 自己的 update；npm 安装照常锚定到那处 npm
    if matches!(tool, "qoder" | "qodercn")
        && !real_target.replace('\\', "/").contains("/node_modules/")
        && is_native_executable(Path::new(real_target))
    {
        return anchored_official_update_command(tool, bin_path);
    }
    if tool == "grok" && is_grok_native_install(bin_path, real_target) {
        return Some(grok_native_update_command(
            anchored_official_update_command(tool, bin_path)?,
        ));
    }
    if tool == "mcode" {
        if let Some(root) = mcode_script_install_root(bin_path, real_target, McodeLayout::Windows) {
            return Some(mcode_installer_update_command(&root));
        }
    }
    if tool == "codex" {
        if let Some(install) = codex_standalone_install(bin_path, real_target) {
            return Some(codex_installer_update_command(&install));
        }
    }
    let package_command = package_manager_anchored_command_with_resolver(
        tool,
        bin_path,
        real_target,
        resolve_manager,
    );
    if prefers_official_update(tool, LifecycleCommandShell::WindowsBatch) {
        let mut update = anchored_official_update_command(tool, bin_path)?;
        if tool == "claude" {
            let pkg = "@anthropic-ai/claude-code";
            let real_lower = real_target.replace('\\', "/").to_ascii_lowercase();
            let is_npm_claude = real_lower.contains(&format!("/node_modules/{pkg}/"))
                || tool_uninstall::npm_prefix_for_paths(
                    tool,
                    bin_path,
                    Path::new(real_target),
                    true,
                )
                .is_some();
            if is_npm_claude {
                update = wrap_windows_npm_scripts_env(pkg, &update);
            }
        }
        return Some(match package_command {
            Some(fallback) => {
                chain_update_commands(update, fallback, LifecycleCommandShell::WindowsBatch)
            }
            None => update,
        });
    }
    package_command
}

/// 基于已枚举的安装列表生成锚定升级命令（复用 enumerate 结果，避免二次探测）。
/// 读取 enumerate 时已 canonicalize 写入的 `inst.real`,**不再二次 canonicalize**——
/// 既消除冗余 syscall,也闭合"enumerate 与 anchor 看到同一真身"的一致性边界
/// (两次 canonicalize 之间 symlink 被换会让锚定指向不同真身)。
///
/// 全平台共用——`anchored_command_from_paths` 自身是 cfg 二选一(POSIX 五分支 /
/// Windows 三分支),这里只负责取默认那处 + 转发。
pub(super) fn installs_anchored_command(
    tool: &str,
    installs: &[ToolInstallation],
) -> Option<String> {
    let inst = default_install(installs)?;
    let real = inst.real.to_string_lossy();
    // Codex 平台分发包损坏自愈：主包在但平台二进制缺失时 codex 跑不起来
    // （runnable=false），此时正常锚定的 `npm i -g @latest` 是 no-op 修不好——改用
    // uninstall+install 重装补回平台二进制。**但仅限会锚定到 sibling npm 的 node 管理器
    // 来源**（codex_repair_command 内按 source/real 收窄，brew/volta/bun/system 交回下方
    // source-specific 锚定，避免误用 npm 重装）。runnable=true 的正常升级也走下方普通锚定
    // 路径（且因 codex 不在 prefers_official_update，不会再跑会假成功掩盖损坏的 `codex update`）。
    // 只认 `--version` 真的退出报错：探测超时 / 启动失败的那处可能是好的，先卸载再装
    // 一旦装失败就把旧版丢了；普通 `npm i -g` 失败时 npm 会回滚、旧版还在。
    if tool == "codex" && !inst.runnable && inst.exited_with_error {
        if let Some(cmd) = codex_repair_command(&inst.path, &real) {
            return Some(cmd);
        }
    }
    // MiniMax Code 脚本安装按回执认领（读 fs，故不放进纯函数 `anchored_command_from_paths`）。
    // 否则自定义 `MCODE_INSTALL_DIR` 会退到全局 `npm i -g`：单处安装不弹确认，静默升级了
    // 别处，命令行实际用的那处版本不变。
    if tool == "mcode" {
        if let Some(root) = [inst.path.as_str(), real.as_ref()]
            .into_iter()
            .find_map(|entry| mcode_receipt_install_root(entry, McodeLayout::NATIVE))
        {
            return Some(mcode_installer_update_command(&root));
        }
    }
    // Pi 官方独立安装器（读 fs，故不放进纯函数 `anchored_command_from_paths`）：
    // 原地走 `<bin_path> update`，绝不回退全局 npm 另装第二份。
    if tool == "pi"
        && [inst.path.as_str(), real.as_ref()]
            .into_iter()
            .any(is_pi_managed_install)
    {
        return anchored_official_update_command(tool, &inst.path);
    }
    // 版本号来自 `--version` 探测，所以放在这里而不是纯路径的 `anchored_command_from_paths`。
    if tool == "kimi" && kimi_upgrade_ignores_yes(inst.version.as_deref()) {
        if let Some(cmd) = kimi_legacy_update_command(inst) {
            return Some(cmd);
        }
    }
    #[cfg(not(target_os = "windows"))]
    {
        anchored_command_with_package_resolver(tool, &inst.path, &real, || {
            package_manager_anchored_command_for_install_with_resolver(
                tool,
                inst,
                resolve_manager_on_path,
            )
        })
    }
    #[cfg(target_os = "windows")]
    {
        anchored_command_from_paths(tool, &inst.path, &real)
    }
}

/// 静态命令（= 平台可安全静默执行的官方 CLI 自升级 || `npm i -g <pkg>@latest` /
/// 官方 installer）。锚定探不到默认安装时回退到它；npm fallback 仍等同于
/// "装到 PATH 第一个 npm"的旧行为。
fn static_fallback_command_for(tool: &str, action: ToolLifecycleAction) -> String {
    tool_action_shell_command(tool, action).unwrap_or_default()
}

pub(super) fn static_fallback_command(tool: &str) -> String {
    static_fallback_command_for(tool, ToolLifecycleAction::Update)
}

/// 升级命令的解析结果。plan（前端确认 / 展示）与 execute（真正执行）共用
/// `resolve_update_command`，保证两边判定一致。
#[derive(Debug, PartialEq, Eq)]
pub(super) enum UpdateCommand {
    /// 锚定到命令行实际命中的那处。
    Anchored(String),
    /// 定位不到默认那处，或那处认不出渠道但可能归 npm 管（asdf/nodenv shim 等脚本）
    /// → 静态命令，保持旧行为。
    Static(String),
    /// 默认那处是原生可执行文件且不在 `node_modules` 里：不归 npm 管，也认不出是哪个
    /// 安装器装的（winget、Scoop、Nix、手动下载的二进制……）。退回裸 `npm i -g` 只会
    /// 另装一份 npm 版——要么被原生那份遮蔽、版本号不动，要么反过来顶替它（#7650），
    /// 所以不执行，由前端提示用户用原来的安装方式升级。
    Unmanaged,
}

pub(super) fn resolve_update_command(tool: &str, installs: &[ToolInstallation]) -> UpdateCommand {
    // OpenCode Desktop 自己更新它带的命令行；npm 升级只会另装一份。
    if tool == "opencode" && default_install(installs).is_some_and(|inst| inst.source == "desktop")
    {
        return UpdateCommand::Unmanaged;
    }
    if let Some(command) = installs_anchored_command(tool, installs) {
        return UpdateCommand::Anchored(command);
    }
    if default_install(installs).is_some_and(is_unmanaged_native_install) {
        return UpdateCommand::Unmanaged;
    }
    UpdateCommand::Static(static_fallback_command(tool))
}

/// 只认「原生可执行文件 + 真身不在 `node_modules` 里」。npm 全局包的真身都在
/// `node_modules/<pkg>/` 下（多为 JS 入口，个别包把原生二进制放在包内）；asdf / nodenv
/// 的 shim、Windows npm 的 `.cmd` 是文本脚本，都不算——它们背后可能正是 npm 全局包，
/// 拒绝会误伤，保持旧的静态命令。
fn is_unmanaged_native_install(inst: &ToolInstallation) -> bool {
    let real = inst
        .real
        .to_string_lossy()
        .replace('\\', "/")
        .to_ascii_lowercase();
    !real.contains("/node_modules/") && is_native_executable(&inst.real)
}

/// 按文件头识别原生可执行文件：ELF、Mach-O（单架构 / universal）、Windows PE。
pub(super) fn is_native_executable(path: &Path) -> bool {
    use std::io::Read;

    let mut magic = [0u8; 4];
    let read = std::fs::File::open(path).and_then(|mut file| file.read_exact(&mut magic));
    if read.is_err() {
        return false;
    }
    matches!(
        magic,
        [0x7f, b'E', b'L', b'F']
            | [0xcf, 0xfa, 0xed, 0xfe]
            | [0xce, 0xfa, 0xed, 0xfe]
            | [0xfe, 0xed, 0xfa, 0xcf]
            | [0xfe, 0xed, 0xfa, 0xce]
            | [0xca, 0xfe, 0xba, 0xbe]
    ) || magic.starts_with(b"MZ")
}

/// 执行路径的兜底报错。正常流程里前端已按 probe 的 `unmanaged` 跳过该工具并给出
/// 本地化提示；只有 probe 失败、前端直接执行时才会走到这里。
fn unmanaged_update_error(tool: &str, installs: &[ToolInstallation]) -> String {
    let default = default_install(installs);
    let path = default.map(|inst| inst.path.as_str()).unwrap_or_default();
    if tool == "opencode" && default.is_some_and(|inst| inst.source == "desktop") {
        return format!(
            "{} at {path} is bundled with OpenCode Desktop; update it with the Desktop app",
            tool_spec(tool).display_name
        );
    }
    format!(
        "{} at {path} was not installed by npm or a recognized installer; update it the way it was installed",
        tool_spec(tool).display_name
    )
}

/// 新装(install)的命令:对有官方 installer 的工具走「上游推荐 || npm 兜底」短路链,
/// 其余工具透传到 install 静态命令。update fallback 会在平台可安全静默执行时
/// 优先跑官方 CLI 自升级,但 install 端不能先跑 `tool update`,
/// 否则“未安装时安装”的路径会多一次无效失败。
///
/// 设计理由:
/// - install 没有锚点可言(从无到有),但**有"上游推荐方式"这一事实** ——
///   Anthropic、xAI 和 SST(OpenCode)都已将自家 native installer 列为首推、把 npm 列为替代方式。
///   把这层认知补进来,让 install 表与 update 端的锚定决策树共用同一份"上游事实"。
/// - Hermes 使用官方 installer,避免用系统 Python/pip 安装时踩 Python >=3.11 与 pyenv
///   `python` shim 问题;更新路径若能锚定已安装 CLI,则走 `<hermes> update`。
///   **Hermes 没有 npm 包,install 端不享受 `||` 降级**——上游 installer 不可达就只能等。
/// - 对**有 npm 包**的工具(claude/grok/opencode/mcode),短路链(POSIX `||`)保证官方脚本不可达/
///   防火墙拦截时仍能装上,降级到裸 `npm i -g`。官方脚本本身不用 pipe,
///   所以这条路径在 WSL 的 `sh -c` 子 shell 中也不依赖外层 `pipefail`。
/// - Windows 上 Claude/OpenCode 原生不启用（对应 installer 都是 bash 脚本）；Grok
///   与 MiniMax Code 使用官方 PowerShell installer，并同样保留 npm fallback。WSL 作为 Linux 环境
///   复用这套 POSIX 安装优先级。
fn installer_with_npm_fallback(installer: &str, tool: &str) -> String {
    match tool_spec(tool).npm_install_command() {
        Some(npm) => {
            chain_update_commands(installer.to_string(), npm, LifecycleCommandShell::Posix)
        }
        None => installer.to_string(),
    }
}

fn posix_install_command_for(tool: &str) -> String {
    match tool {
        "claude" => installer_with_npm_fallback(CLAUDE_INSTALL_UNIX, tool),
        // Grok 的 npm fallback **会切换用户的分发模式**（该包 postinstall 把
        // `~/.grok/config.toml` 的 `[cli] installer` 写成 `npm`，此后 `grok update` 一律走
        // npm、隐式依赖 node）。仍然保留它：官方 installer 不可达（防火墙 / x.ai 被拦）时
        // 这是唯一退路，而副作用可自愈——`grok_native_update_command` 的 `||` 官方 installer
        // 会在 npm 路径出问题时把 `installer` 覆写回 `internal`（见该函数 doc 的实测记录）。
        "grok" => installer_with_npm_fallback(GROK_INSTALL_UNIX, tool),
        "opencode" => installer_with_npm_fallback(OPENCODE_INSTALL_UNIX, tool),
        "mcode" => installer_with_npm_fallback(MCODE_INSTALL_UNIX, tool),
        "hermes" => HERMES_INSTALL_UNIX.to_string(),
        "kimi" => KIMI_INSTALL_UNIX.to_string(),
        "omp" => OMP_INSTALL_UNIX.to_string(),
        "agy" => AGY_INSTALL_UNIX.to_string(),
        "qoder" | "qodercn" => qoder_install_unix(tool),
        _ => static_fallback_command_for(tool, ToolLifecycleAction::Install),
    }
}

#[cfg(not(target_os = "windows"))]
fn install_command_for(tool: &str) -> String {
    posix_install_command_for(tool)
}

/// 计算某工具的升级命令与"是否需确认"。全平台共用一份:
/// - **Windows + WSL 工具**(override 是 `\\wsl$\<distro>\...` UNC 路径)的升级规划
///   始终走 POSIX 静态命令、不锚定:锚定命令是 Windows 主机绝对路径,跨 `wsl.exe`
///   边界进入 distro 文件系统后完全无效;且 `enumerate_tool_installations` 不参与
///   WSL 文件系统、锚定无锚点。这一类显式短路到 `(unix_static, false, false)`,
///   前端不会弹确认。
///   **必须用 `wsl_tool_action_shell_command`(unix 版)而非 `static_fallback_command`**
///   ——后者读 `tool_action_shell_command`,Windows target 给 hermes 返回 PowerShell
///   installer,跨 wsl.exe 后不适用;`build_tool_action_line` 的 WSL 分支也用同一 wrapper,
///   保证 plan 展示给前端的命令与实际执行落 .bat 的命令一致。
/// - 其他平台与 Windows 原生工具走 `resolve_update_command`:命中 → 锚定;
///   None(无默认 / sibling 不存在等)→ 静态兜底、`anchored=false`,
///   前端据此给"默认入口无法确定"诚实文案;默认那处是认不出渠道的原生可执行文件
///   → `Unmanaged`,前端跳过并提示用原安装方式升级。
pub(super) fn plan_command_for(tool: &str, installs: &[ToolInstallation]) -> (UpdateCommand, bool) {
    #[cfg(target_os = "windows")]
    {
        if wsl_distro_for_tool(tool).is_some() {
            let cmd = wsl_tool_action_shell_command(tool, ToolLifecycleAction::Update)
                .unwrap_or_default();
            return (UpdateCommand::Static(cmd), false);
        }
    }
    (resolve_update_command(tool, installs), installs.len() >= 2)
}

/// 多处安装是否构成"真冲突"：≥2 处，且(版本分歧 或 有的能跑有的跑不起来)。
/// 同版本装两份且都能跑不算冲突（不打扰用户）。诊断展示据此判定。
pub(super) fn is_conflicting(installs: &[ToolInstallation]) -> bool {
    if installs.len() < 2 {
        return false;
    }
    let distinct_versions: std::collections::HashSet<&Option<String>> =
        installs.iter().map(|i| &i.version).collect();
    let runnable_mixed =
        installs.iter().any(|i| i.runnable) && installs.iter().any(|i| !i.runnable);
    distinct_versions.len() > 1 || runnable_mixed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pi_managed_install_anchors_to_self_update() {
        let dir = tempfile::tempdir().unwrap();
        let bin_dir = dir.path().join(".pi/agent/bin");
        let install_dir = dir.path().join(".pi/agent/install");
        std::fs::create_dir_all(&bin_dir).unwrap();
        std::fs::create_dir_all(&install_dir).unwrap();

        let entry_name = if cfg!(target_os = "windows") {
            "pi.cmd"
        } else {
            "pi"
        };
        let entry = bin_dir.join(entry_name);
        std::fs::write(&entry, "#!/bin/sh\n").unwrap();
        std::fs::write(bin_dir.join("pi-launcher.js"), "// launcher\n").unwrap();
        std::fs::write(
            install_dir.join("managed-install.json"),
            "\u{feff}{\"kind\":\"pi-managed-install\",\"schemaVersion\":1,\"layout\":\"releases-v1\"}",
        )
        .unwrap();

        let entry_str = entry.to_string_lossy().to_string();
        assert!(is_pi_managed_install(&entry_str));

        let inst = ToolInstallation {
            path: entry_str.clone(),
            version: Some("1.5.2".to_string()),
            runnable: true,
            error: None,
            exited_with_error: false,
            source: infer_install_source(&entry).to_string(),
            is_path_default: true,
            real: entry.clone(),
        };
        let expected = anchored_official_update_command("pi", &entry_str).unwrap();
        assert_eq!(
            resolve_update_command("pi", &[inst]),
            UpdateCommand::Anchored(expected.clone())
        );
        assert!(expected.ends_with(" update") && !expected.contains("npm"));

        // Wrong kind or missing launcher/metadata must not match.
        std::fs::write(
            install_dir.join("managed-install.json"),
            r#"{"kind":"other"}"#,
        )
        .unwrap();
        assert!(!is_pi_managed_install(&entry_str));

        std::fs::write(
            install_dir.join("managed-install.json"),
            r#"{"kind":"pi-managed-install"}"#,
        )
        .unwrap();
        std::fs::remove_file(bin_dir.join("pi-launcher.js")).unwrap();
        assert!(!is_pi_managed_install(&entry_str));
    }

    #[test]
    fn opencode_desktop_cli_is_unmanaged_only_when_default() {
        let install = |path: &str, source: &str, is_path_default: bool| ToolInstallation {
            path: path.to_string(),
            version: Some("1.0.0".to_string()),
            runnable: true,
            error: None,
            exited_with_error: false,
            source: source.to_string(),
            is_path_default,
            real: Path::new(path).to_path_buf(),
        };

        assert_eq!(
            resolve_update_command(
                "opencode",
                &[install("desktop/opencode-cli.exe", "desktop", true)]
            ),
            UpdateCommand::Unmanaged
        );
        assert_ne!(
            resolve_update_command(
                "opencode",
                &[
                    install("desktop/opencode-cli.exe", "desktop", false),
                    install("/tmp/node_modules/opencode-ai/bin/opencode", "system", true),
                ]
            ),
            UpdateCommand::Unmanaged
        );
    }

    #[test]
    fn all_tools_lifecycle_invariants() {
        let requested = vec![
            "unsupported".to_string(),
            "grok".to_string(),
            "pi".to_string(),
        ];
        let normalized = normalize_requested_tools(&requested);
        assert!(normalized.contains(&"grok") && normalized.contains(&"pi"));
        assert!(!normalized.contains(&"unsupported"));

        for tool in TOOLS.iter() {
            let id = tool.id;
            let posix_install = posix_install_command_for(id);
            assert!(!posix_install.is_empty(), "{id}: empty POSIX install");
            let posix_primary = posix_install.split("||").next().unwrap_or_default();
            assert!(
                !posix_primary.contains('|'),
                "{id}: POSIX installer must not depend on pipefail pipe: {posix_install}"
            );
            assert!(
                !posix_install.contains("pip"),
                "{id}: POSIX install must not invoke pip: {posix_install}"
            );

            let update = static_fallback_command(id);
            assert!(!update.is_empty(), "{id}: empty update fallback");
            #[cfg(not(target_os = "windows"))]
            assert!(
                !update.contains("pip"),
                "{id}: update fallback must not invoke pip: {update}"
            );

            #[cfg(not(target_os = "windows"))]
            let shell = LifecycleCommandShell::Posix;
            #[cfg(target_os = "windows")]
            let shell = LifecycleCommandShell::WindowsBatch;

            if !prefers_official_update(id, shell) && !matches!(id, "hermes" | "agy") {
                assert!(
                    !update.starts_with(&format!("{id} update"))
                        && !update.starts_with(&format!("{id} upgrade")),
                    "{id}: unsupported self-update leaked into fallback: {update}"
                );
            }

            #[cfg(target_os = "windows")]
            {
                let win_install = static_fallback_command_for(id, ToolLifecycleAction::Install);
                assert!(!win_install.is_empty(), "{id}: empty Windows install");
                if id == "hermes" {
                    assert!(
                        !update.contains("call powershell"),
                        "hermes powershell fallback must not use batch `call`: {update}"
                    );
                }
                for cmd in [&win_install, &update] {
                    if cmd.contains("powershell") {
                        let (prefix, _) = cmd.split_once("-EncodedCommand ").unwrap_or_else(|| {
                            panic!("{id}: PowerShell installer must use -EncodedCommand: {cmd}")
                        });
                        assert!(
                            !prefix.contains("-Command") && !prefix.contains("pip"),
                            "{id}: PowerShell prefix invalid: {cmd}"
                        );
                    } else {
                        assert!(
                            !cmd.contains("pip"),
                            "{id}: Windows command must not invoke pip: {cmd}"
                        );
                    }
                }
                for action in [ToolLifecycleAction::Install, ToolLifecycleAction::Update] {
                    let wsl = wsl_tool_action_shell_command(id, action)
                        .unwrap_or_else(|| panic!("{id}: missing WSL command"));
                    assert!(
                        !wsl.contains("powershell")
                            && !wsl.contains("|| call ")
                            && !wsl.contains("pip"),
                        "{id}: WSL command leaked Windows syntax or pip: {wsl}"
                    );
                }
            }
        }
    }

    #[test]
    fn parent_dir_extracts_rightmost_separator() {
        for (input, expected) in [
            ("/Users/me/.volta/bin/codex", "/Users/me/.volta/bin"),
            (
                r"C:\Users\me\AppData\Local\Volta\bin\codex.exe",
                r"C:\Users\me\AppData\Local\Volta\bin",
            ),
            (
                r"C:\Users\me/Code/openclaw\codex.cmd",
                r"C:\Users\me/Code/openclaw",
            ),
            ("codex", ""),
            ("/codex", ""),
            (r"\codex", ""),
        ] {
            assert_eq!(parent_dir(input), expected, "{input}");
        }
    }

    #[test]
    fn installer_root_detection() {
        // Kimi native installer root
        assert_eq!(
            kimi_native_install_root(
                "/home/me/.kimi-code/bin/kimi",
                "/home/me/.kimi-code/bin/kimi"
            )
            .as_deref(),
            Some("/home/me/.kimi-code")
        );
        assert_eq!(
            kimi_native_install_root("/home/me/.local/bin/kimi", "/opt/kimi/bin/kimi").as_deref(),
            Some("/opt/kimi")
        );
        assert_eq!(
            kimi_native_install_root(
                r"C:\Users\sc\.kimi-code\bin\kimi.exe",
                r"\\?\C:\Users\sc\.kimi-code\bin\kimi.exe"
            )
            .as_deref(),
            Some(r"C:\Users\sc\.kimi-code")
        );
        assert_eq!(
            kimi_native_install_root(
                "/home/me/.nvm/versions/node/v22.19.0/bin/kimi",
                "/home/me/.nvm/versions/node/v22.19.0/lib/node_modules/@moonshot-ai/kimi-code/dist/main.mjs"
            ),
            None
        );
        assert_eq!(
            kimi_native_install_root(
                r"C:\Users\sc\AppData\Roaming\npm\kimi.cmd",
                r"\\?\C:\Users\sc\AppData\Roaming\npm\kimi.cmd"
            ),
            None
        );
        #[cfg(not(target_os = "windows"))]
        assert_eq!(
            kimi_installer_update_command("/home/me/my kimi"),
            format!("KIMI_INSTALL_DIR='/home/me/my kimi' {KIMI_INSTALL_UNIX}")
        );

        // MiniMax Code installer root candidate & layout
        assert_eq!(
            mcode_install_root_candidate("/opt/bin/bin/mcode", McodeLayout::Posix),
            "/opt/bin"
        );
        assert_eq!(
            mcode_install_root_candidate(r"C:\Users\me\bin\mcode.cmd", McodeLayout::Windows),
            r"C:\Users\me\bin"
        );
        assert_eq!(
            mcode_script_install_root(
                "/Users/me/.local/bin/mcode",
                "/Users/me/.minimax-code/bin/mcode",
                McodeLayout::Posix,
            )
            .as_deref(),
            Some("/Users/me/.minimax-code")
        );
        assert_eq!(
            mcode_script_install_root(
                r"C:\Users\me\.minimax-code\mcode.cmd",
                r"C:\Users\me\.minimax-code\mcode.cmd",
                McodeLayout::Windows,
            )
            .as_deref(),
            Some(r"C:\Users\me\.minimax-code")
        );
        assert_eq!(
            mcode_script_install_root(
                "/opt/homebrew/bin/mcode",
                "/opt/homebrew/lib/node_modules/@minimax-ai/code/cli.js",
                McodeLayout::Posix,
            ),
            None
        );
        assert_eq!(
            mcode_script_install_root(
                "/Users/me/.minimax/bin/mcode",
                "/Users/me/.minimax/bin/mcode",
                McodeLayout::Posix,
            ),
            None
        );
    }

    #[test]
    fn codebuddy_lifecycle_metadata_uses_self_update_with_npm_fallback() {
        let requested = vec!["unsupported".to_string(), "codebuddy".to_string()];
        assert_eq!(normalize_requested_tools(&requested), vec!["codebuddy"]);
        let spec = tool_spec("codebuddy");
        assert_eq!(spec.display_name, "CodeBuddy");
        assert_eq!(spec.npm_package, Some("@tencent-ai/codebuddy-code"));
        let npm = "npm i -g @tencent-ai/codebuddy-code@latest";
        // No dependency runs an install script, so npm 12 needs no `--allow-scripts`.
        assert_eq!(spec.npm_install_command().as_deref(), Some(npm));
        // `codebuddy update` never prompts and exits 1 when it cannot update.
        assert_eq!(spec.official_update_args, Some("update"));

        assert_eq!(
            tool_action_shell_command_for_shell(
                "codebuddy",
                ToolLifecycleAction::Install,
                LifecycleCommandShell::Posix,
            )
            .as_deref(),
            Some(npm)
        );
        assert_eq!(
            tool_action_shell_command_for_shell(
                "codebuddy",
                ToolLifecycleAction::Update,
                LifecycleCommandShell::Posix,
            )
            .as_deref(),
            Some(format!("codebuddy update || {npm}").as_str())
        );
        assert_eq!(
            tool_action_shell_command_for_shell(
                "codebuddy",
                ToolLifecycleAction::Update,
                LifecycleCommandShell::WindowsBatch,
            )
            .as_deref(),
            Some(format!("codebuddy update || call {npm}").as_str())
        );
    }

    #[test]
    fn codex_standalone_detection() {
        assert_eq!(
            codex_standalone_install(
                "/Users/me/.local/bin/codex",
                "/Users/me/.codex/packages/standalone/releases/0.157.0-aarch64-apple-darwin/bin/codex",
            ),
            Some(CodexStandaloneInstall {
                install_dir: "/Users/me/.local/bin".to_string(),
                codex_home: Some("/Users/me/.codex".to_string()),
            })
        );
        // Windows `\\?\` & `\\?\UNC\` verbatim prefixes are restored before passing to installer.
        assert_eq!(
            codex_standalone_install(
                r"C:\Users\Me\AppData\Local\Programs\OpenAI\Codex\bin\codex.exe",
                r"\\?\C:\Users\Me\.Codex\Packages\Standalone\releases\0.157.0-x86_64-pc-windows-msvc\bin\codex.exe",
            ),
            Some(CodexStandaloneInstall {
                install_dir: r"C:\Users\Me\AppData\Local\Programs\OpenAI\Codex\bin".to_string(),
                codex_home: Some(r"C:\Users\Me\.Codex".to_string()),
            })
        );
        assert_eq!(
            codex_standalone_install(
                r"\\server\share\bin\codex.exe",
                r"\\?\UNC\server\share\cx\packages\standalone\current\bin\codex.exe",
            )
            .and_then(|install| install.codex_home),
            Some(r"\\server\share\cx".to_string())
        );
        let default_win_bin = r"C:\Users\me\AppData\Local\Programs\OpenAI\Codex\bin\codex.exe";
        assert_eq!(
            codex_standalone_install(default_win_bin, default_win_bin),
            Some(CodexStandaloneInstall {
                install_dir: r"C:\Users\me\AppData\Local\Programs\OpenAI\Codex\bin".to_string(),
                codex_home: None,
            })
        );
        for (bin, real) in [
            (
                "/Users/me/.nvm/versions/node/v22.19.0/bin/codex",
                "/Users/me/.nvm/versions/node/v22.19.0/lib/node_modules/@openai/codex/bin/codex.js",
            ),
            (
                "/opt/homebrew/bin/codex",
                "/opt/homebrew/Caskroom/codex/0.157.0/bin/codex",
            ),
            (
                "/Users/me/.local/bin/codex",
                "/Users/me/.codex/packages/app-server-daemon/current/bin/codex",
            ),
            (
                r"C:\Users\me\AppData\Roaming\npm\codex.cmd",
                r"C:\Users\me\AppData\Roaming\npm\codex.cmd",
            ),
        ] {
            assert_eq!(codex_standalone_install(bin, real), None, "{bin}");
        }
    }

    #[cfg(unix)]
    mod wsl_login_shell_payload_cases {
        use super::super::*;

        fn run(shell: &str, home: &std::path::Path, command: &str) -> String {
            run_with_flag(shell, home, command, None)
        }

        fn run_with_flag(
            shell: &str,
            home: &std::path::Path,
            command: &str,
            flag: Option<&str>,
        ) -> String {
            let out = std::process::Command::new("sh")
                .arg("-c")
                .arg(wsl_login_shell_payload(command, flag))
                .env("SHELL", shell)
                .env("HOME", home)
                .stdin(std::process::Stdio::null())
                .output()
                .expect("run sh");
            String::from_utf8_lossy(&out.stdout).trim().to_string()
        }

        #[test]
        fn bash_reads_login_profile_so_nvm_path_is_visible() {
            let home = tempfile::tempdir().unwrap();
            std::fs::write(
                home.path().join(".bash_profile"),
                "export CCS_MARK=from_rc\n",
            )
            .unwrap();
            assert_eq!(
                run("/bin/bash", home.path(), "echo \"$CCS_MARK\""),
                "from_rc"
            );
        }

        #[test]
        fn unknown_shells_keep_plain_sh() {
            let home = tempfile::tempdir().unwrap();
            std::fs::write(home.path().join(".profile"), "export CCS_MARK=from_rc\n").unwrap();
            assert_eq!(
                run("/usr/bin/fish", home.path(), "echo \"[$CCS_MARK]\""),
                "[]"
            );
        }

        #[test]
        fn single_quotes_in_command_survive() {
            let home = tempfile::tempdir().unwrap();
            assert_eq!(run("/bin/sh", home.path(), "echo 'a b'"), "a b");
            assert!(!wsl_login_shell_payload("x", None).contains('"'));
        }

        #[test]
        fn command_with_quotes_and_dollars_reaches_inner_shell_intact() {
            // 安装命令常带单引号和 $（如 bash -c 'tmp=$(mktemp) ...'），要原样交给内层 shell
            let home = tempfile::tempdir().unwrap();
            assert_eq!(
                run(
                    "/bin/sh",
                    home.path(),
                    "v=inner; sh -c 'echo \"[$0]\"' \"$v\""
                ),
                "[inner]"
            );
        }

        #[test]
        fn explicit_flag_overrides_login_default() {
            let home = tempfile::tempdir().unwrap();
            std::fs::write(
                home.path().join(".bash_profile"),
                "export CCS_MARK=from_rc\n",
            )
            .unwrap();
            assert_eq!(
                run_with_flag("/bin/bash", home.path(), "echo \"[$CCS_MARK]\"", Some("-c")),
                "[]"
            );
        }
    }

    #[cfg(target_os = "windows")]
    mod windows {
        use super::super::*;

        fn setup_sibling(
            subdir: &str,
            entry: &str,
            siblings: &[&str],
        ) -> (tempfile::TempDir, std::path::PathBuf, String) {
            let dir = tempfile::tempdir().unwrap();
            let sub = if subdir.is_empty() {
                dir.path().to_path_buf()
            } else {
                dir.path().join(subdir)
            };
            std::fs::create_dir_all(&sub).unwrap();
            std::fs::write(sub.join(entry), "").unwrap();
            for s in siblings {
                std::fs::write(sub.join(s), "").unwrap();
            }
            let bin_path = sub.join(entry).to_string_lossy().to_string();
            (dir, sub, bin_path)
        }

        #[test]
        fn win_quote_path_for_batch_handles_metacharacters_and_percent() {
            for (input, expected) in [
                (r"C:\Users\me\npm.cmd", r"C:\Users\me\npm.cmd"),
                (
                    r"C:\Program Files\nodejs\npm.cmd",
                    r#""C:\Program Files\nodejs\npm.cmd""#,
                ),
                (r"C:\Tools&Dev\npm.cmd", r#""C:\Tools&Dev\npm.cmd""#),
                (r"C:\Foo(x86)\npm.cmd", r#""C:\Foo(x86)\npm.cmd""#),
                (r"C:\foo^bar\npm.cmd", r#""C:\foo^bar\npm.cmd""#),
                // `%` 经历 .bat + call 两轮展开须 4 倍转义，且纯 `%` 路径不额外加引号
                (r"C:\path%foo%\npm.cmd", r"C:\path%%%%foo%%%%\npm.cmd"),
                (r"C:\my %dir%\npm.cmd", r#""C:\my %%%%dir%%%%\npm.cmd""#),
            ] {
                assert_eq!(win_quote_path_for_batch(input), expected, "{input}");
            }
        }

        #[test]
        fn sibling_bin_with_ext_respects_extension_priority() {
            let dir = tempfile::tempdir().unwrap();
            let npm_cmd = dir.path().join("npm.cmd");
            let npm_exe = dir.path().join("npm.exe");
            let volta_exe = dir.path().join("volta.exe");
            std::fs::write(&npm_cmd, "").unwrap();
            std::fs::write(&npm_exe, "").unwrap();
            std::fs::write(&volta_exe, "").unwrap();

            let codex = dir.path().join("codex.cmd").to_string_lossy().to_string();
            assert_eq!(
                sibling_bin_with_ext(&codex, "npm", &["cmd", "exe"]).as_deref(),
                Some(npm_cmd.to_string_lossy().as_ref())
            );
            assert_eq!(
                sibling_bin_with_ext(&codex, "volta", &["exe", "cmd"]).as_deref(),
                Some(volta_exe.to_string_lossy().as_ref())
            );
            assert!(sibling_bin_with_ext(&codex, "pnpm", &["cmd", "exe"]).is_none());
            assert!(sibling_bin_with_ext("codex.cmd", "npm", &["cmd"]).is_none());
        }

        fn setup_npm_global_fixture(
            root: &Path,
            prefix_rel: &str,
            entry: &str,
            pkg: &str,
            siblings: &[&str],
        ) -> (std::path::PathBuf, String) {
            let prefix = if prefix_rel.is_empty() {
                root.to_path_buf()
            } else {
                root.join(prefix_rel)
            };
            let pkg_dir = prefix.join("node_modules").join(pkg);
            std::fs::create_dir_all(&pkg_dir).unwrap();
            std::fs::write(
                pkg_dir.join("package.json"),
                format!(r#"{{"name":"{pkg}"}}"#),
            )
            .unwrap();
            let entry_path = prefix.join(entry);
            std::fs::write(
                &entry_path,
                format!("@\"%~dp0\\node_modules\\{pkg}\\cli.js\" %*\r\n"),
            )
            .unwrap();
            for s in siblings {
                std::fs::write(prefix.join(s), "").unwrap();
            }
            (prefix, entry_path.to_string_lossy().to_string())
        }

        #[test]
        fn windows_anchored_upgrade_channels() {
            let (_dir, sub, bin_path) = setup_sibling("Volta", "codex.cmd", &["volta.exe"]);
            let volta = win_quote_path_for_batch(&format!("{}\\volta.exe", sub.to_string_lossy()));
            assert_eq!(
                anchored_command_from_paths("codex", &bin_path, &bin_path).as_deref(),
                Some(format!("{volta} install @openai/codex").as_str())
            );

            let (_dir, sub, bin_path) = setup_sibling("pnpm", "opencode.cmd", &["pnpm.cmd"]);
            let pnpm = win_quote_path_for_batch(&format!("{}\\pnpm.cmd", sub.to_string_lossy()));
            assert_eq!(
                anchored_command_from_paths("opencode", &bin_path, &bin_path).as_deref(),
                Some(format!("{pnpm} add -g opencode-ai@latest").as_str())
            );
            // OpenCode 2 的 shim 指向 @opencode/cli；装 opencode-ai 会被 pnpm 静默顶掉入口。
            std::fs::write(
                &bin_path,
                "@\"%~dp0\\global\\5\\node_modules\\@opencode\\cli\\bin\\opencode.exe\" %*",
            )
            .unwrap();
            assert_eq!(
                anchored_command_from_paths("opencode", &bin_path, &bin_path).as_deref(),
                Some(format!("{pnpm} add -g @opencode/cli@latest").as_str())
            );

            let dir = tempfile::tempdir().unwrap();
            let (sub, bin_path) = setup_npm_global_fixture(
                dir.path(),
                "v22.19.0",
                "mcode.cmd",
                "@minimax-ai/code",
                &["npm.cmd"],
            );
            let npm = win_quote_path_for_batch(&format!("{}\\npm.cmd", sub.to_string_lossy()));
            let prefix = win_quote_path_for_batch(&sub.to_string_lossy());
            assert_eq!(
                anchored_command_from_paths_with_resolver("mcode", &bin_path, &bin_path, |_| None)
                    .as_deref(),
                Some(
                    format!(
                        "{npm} i -g --prefix {prefix} @minimax-ai/code@latest{}",
                        tool_spec("mcode").npm_install_args
                    )
                    .as_str()
                )
            );

            // Standalone CLI without sibling manager falls back to self-update only.
            let (_dir, _sub, bin_path) = setup_sibling("", "claude.cmd", &[]);
            let claude_cmd =
                anchored_command_from_paths_with_resolver("claude", &bin_path, &bin_path, |_| None);
            assert_eq!(
                claude_cmd.as_deref(),
                Some(format!("{} update", win_quote_path_for_batch(&bin_path)).as_str())
            );

            // Grok native uses PowerShell fallback without `|| call` or npm.
            let (_dir, _sub, bin_path) = setup_sibling(".grok/bin", "grok.exe", &["npm.cmd"]);
            let grok = anchored_command_from_paths("grok", &bin_path, &bin_path).unwrap();
            assert_eq!(
                grok,
                format!(
                    "{} update || {}",
                    win_quote_path_for_batch(&bin_path),
                    grok_install_windows_command()
                )
            );
            assert!(!grok.contains("|| call") && !grok.contains("npm"), "{grok}");
        }

        #[test]
        fn windows_anchors_separated_npm_prefix_bun_and_pnpm_and_guards_native_binaries() {
            let dir = tempfile::tempdir().unwrap();

            // 1. Item B: `%APPDATA%\npm`-style prefix without sibling `npm.cmd` resolves `npm.cmd`
            //    from separate Node directory and passes explicit `--prefix`.
            let (appdata_npm, codex_cmd) = setup_npm_global_fixture(
                dir.path(),
                r"AppData\Roaming\npm",
                "codex.cmd",
                "@openai/codex",
                &[],
            );
            let nodejs_dir = dir.path().join("Program Files").join("nodejs");
            std::fs::create_dir_all(&nodejs_dir).unwrap();
            let path_npm = nodejs_dir.join("npm.cmd");
            std::fs::write(&path_npm, "").unwrap();
            let path_npm_str = path_npm.to_string_lossy().into_owned();
            assert_eq!(
                anchored_command_from_paths_with_resolver("codex", &codex_cmd, &codex_cmd, |mgr| {
                    (mgr == "npm").then(|| path_npm_str.clone())
                },)
                .as_deref(),
                Some(
                    format!(
                        "{} i -g --prefix {} @openai/codex@latest",
                        win_quote_path_for_batch(&path_npm_str),
                        win_quote_path_for_batch(&appdata_npm.to_string_lossy())
                    )
                    .as_str()
                )
            );

            // 2. Item C: Windows Bun global install (both codex and omp), while omp outside bun stays None.
            let (_bun_dir, bun_sub, bun_codex) =
                setup_sibling(".bun/bin", "codex.exe", &["bun.exe"]);
            let bun_exe =
                win_quote_path_for_batch(&format!("{}\\bun.exe", bun_sub.to_string_lossy()));
            assert_eq!(
                anchored_command_from_paths_with_resolver("codex", &bun_codex, &bun_codex, |_| {
                    None
                })
                .as_deref(),
                Some(format!("{bun_exe} add -g @openai/codex@latest").as_str())
            );
            let (_bun_dir2, bun_sub2, bun_omp) = setup_sibling(".bun/bin", "omp.exe", &["bun.exe"]);
            let bun_exe2 =
                win_quote_path_for_batch(&format!("{}\\bun.exe", bun_sub2.to_string_lossy()));
            assert_eq!(
                anchored_command_from_paths_with_resolver("omp", &bun_omp, &bun_omp, |_| None)
                    .as_deref(),
                Some(
                    format!(
                        "{} update || call {bun_exe2} add -g @oh-my-pi/pi-coding-agent@latest",
                        win_quote_path_for_batch(&bun_omp)
                    )
                    .as_str()
                )
            );
            let (_npm_dir, _npm_sub, npm_omp) = setup_sibling("nvm/v22", "omp.cmd", &["npm.cmd"]);
            assert_eq!(
                package_manager_anchored_command_with_resolver("omp", &npm_omp, &npm_omp, |_| None),
                None
            );

            // 3. Item C: Windows pnpm without sibling `pnpm.cmd` resolves `pnpm.cmd` via resolver,
            //    and native `.exe` in pnpm dir is rejected.
            let (_pnpm_dir, pnpm_sub, pnpm_codex) = setup_sibling("pnpm", "codex.cmd", &[]);
            let corepack_pnpm = nodejs_dir.join("pnpm.cmd");
            std::fs::write(&corepack_pnpm, "").unwrap();
            let corepack_pnpm_str = corepack_pnpm.to_string_lossy().into_owned();
            assert_eq!(
                anchored_command_from_paths_with_resolver(
                    "codex",
                    &pnpm_codex,
                    &pnpm_codex,
                    |mgr| (mgr == "pnpm").then(|| corepack_pnpm_str.clone()),
                )
                .as_deref(),
                Some(
                    format!(
                        "{} add -g @openai/codex@latest",
                        win_quote_path_for_batch(&corepack_pnpm_str)
                    )
                    .as_str()
                )
            );
            let native_in_pnpm = pnpm_sub.join("codex.exe");
            std::fs::write(&native_in_pnpm, b"MZ\x90\x00").unwrap();
            let native_in_pnpm_str = native_in_pnpm.to_string_lossy().into_owned();
            assert_eq!(
                anchored_command_from_paths_with_resolver(
                    "codex",
                    &native_in_pnpm_str,
                    &native_in_pnpm_str,
                    |mgr| (mgr == "pnpm").then(|| corepack_pnpm_str.clone()),
                ),
                None
            );

            // 4. Item D: Scoop/Chocolatey native PE binary next to `npm.cmd` must NOT be anchored to npm.
            let scoop = dir.path().join("scoop/shims");
            std::fs::create_dir_all(&scoop).unwrap();
            std::fs::write(scoop.join("npm.cmd"), "").unwrap();
            let scoop_codex = scoop.join("codex.exe");
            std::fs::write(&scoop_codex, b"MZ\x90\x00").unwrap();
            let scoop_codex_inst = ToolInstallation {
                path: scoop_codex.to_string_lossy().into_owned(),
                version: Some("1.0.0".into()),
                runnable: true,
                error: None,
                exited_with_error: false,
                source: "scoop".into(),
                is_path_default: true,
                real: scoop_codex.clone(),
            };
            assert_eq!(
                anchored_command_from_paths_with_resolver(
                    "codex",
                    &scoop_codex_inst.path,
                    &scoop_codex_inst.path,
                    |mgr| (mgr == "npm").then(|| path_npm_str.clone()),
                ),
                None
            );
            assert_eq!(
                resolve_update_command("codex", &[scoop_codex_inst]),
                UpdateCommand::Unmanaged
            );

            // Native `claude.exe` next to `npm.cmd` gets only `<claude.exe> update` (no npm fallback, no env wrapper).
            let scoop_claude = scoop.join("claude.exe");
            std::fs::write(&scoop_claude, b"MZ\x90\x00").unwrap();
            let scoop_claude_str = scoop_claude.to_string_lossy().into_owned();
            assert_eq!(
                anchored_command_from_paths_with_resolver(
                    "claude",
                    &scoop_claude_str,
                    &scoop_claude_str,
                    |mgr| (mgr == "npm").then(|| path_npm_str.clone()),
                )
                .as_deref(),
                Some(format!("{} update", win_quote_path_for_batch(&scoop_claude_str)).as_str())
            );
        }

        #[test]
        fn windows_claude_updater_child_inherits_scoped_settings_without_parent_leakage() {
            let temp = tempfile::tempdir().expect("temp dir should be created");
            let prefix_name = "Program Files (x86)&tools%foo%";
            let (prefix, claude_str) = setup_npm_global_fixture(
                temp.path(),
                prefix_name,
                "claude.cmd",
                "@anthropic-ai/claude-code",
                &[],
            );
            let claude = prefix.join("claude.cmd");
            let npm = prefix.join("npm.cmd");
            let log_file = temp.path().join("calls.log");

            std::fs::write(
                &claude,
                format!(
                    "@echo off\r\nrem node_modules/@anthropic-ai/claude-code/cli.js\r\n>>\"{}\" echo primary^|%npm_config_allow_scripts%^|%npm_config_ignore_scripts%^|%npm_config_include%^|%*\r\nexit /b %TEST_CLAUDE_EXIT%\r\n",
                    log_file.display()
                ),
            )
            .unwrap();
            std::fs::write(
                &npm,
                format!(
                    "@echo off\r\n>>\"{}\" echo fallback^|%npm_config_allow_scripts%^|%npm_config_ignore_scripts%^|%npm_config_include%^|%*\r\nexit /b %TEST_FALLBACK_EXIT%\r\n",
                    log_file.display()
                ),
            )
            .unwrap();

            // Both with and without fallback (by removing/restoring npm.cmd).
            let with_fallback = anchored_command_from_paths_with_resolver(
                "claude",
                &claude_str,
                &claude_str,
                |_| None,
            )
            .unwrap();
            assert!(with_fallback.starts_with("(setlocal & "));
            assert!(with_fallback.contains(" || call "));

            let run_case = |anchored: &str, primary_exit: &str, fallback_exit: &str| {
                let _ = std::fs::remove_file(&log_file);
                let after_file = temp.path().join("after.log");
                let _ = std::fs::remove_file(&after_file);
                let action_line = if anchored.starts_with('(') {
                    anchored.to_string()
                } else {
                    format!("call {anchored}")
                };
                let script = format!(
                    "@chcp 65001>nul\r\n@echo off\r\n{action_line}\r\nif errorlevel 1 (\r\n  >\"{}\" echo fail^|%npm_config_allow_scripts%^|%npm_config_ignore_scripts%^|%npm_config_include%\r\n  exit /b %errorlevel%\r\n)\r\n>\"{}\" echo ok^|%npm_config_allow_scripts%^|%npm_config_ignore_scripts%^|%npm_config_include%\r\n",
                    after_file.display(),
                    after_file.display(),
                );
                let bat = temp.path().join("run.bat");
                std::fs::write(&bat, script).unwrap();
                let output = windows_lifecycle_command(&bat, &effective_path_string())
                    .current_dir(std::env::var_os("SystemRoot").unwrap())
                    .env("npm_config_allow_scripts", "previous-package")
                    .env("npm_config_ignore_scripts", "true")
                    .env("npm_config_include", "prod")
                    .env("TEST_CLAUDE_EXIT", primary_exit)
                    .env("TEST_FALLBACK_EXIT", fallback_exit)
                    .output()
                    .expect("Windows Claude update chain should start");
                let calls = std::fs::read_to_string(&log_file).unwrap_or_default();
                let after = std::fs::read_to_string(&after_file).unwrap_or_default();
                (
                    output.status.code(),
                    calls.replace("\r\n", "\n"),
                    after.replace("\r\n", "\n"),
                )
            };

            let expected_primary = "primary|@anthropic-ai/claude-code|false|optional|update\n";
            let expected_fallback = format!(
                "fallback|previous-package|true|prod|i -g --prefix {} @anthropic-ai/claude-code@latest --ignore-scripts=false --include=optional --allow-scripts=@anthropic-ai/claude-code\n",
                win_double_quote(&prefix.to_string_lossy())
            );

            // 1. Primary succeeds -> fallback skipped, parent env restored.
            let (code, calls, after) = run_case(&with_fallback, "0", "0");
            assert_eq!(code, Some(0));
            assert_eq!(calls, expected_primary);
            assert_eq!(after, "ok|previous-package|true|prod\n");

            // 2. Primary fails, fallback succeeds -> fallback runs with original parent env, exits 0.
            let (code, calls, after) = run_case(&with_fallback, "1", "0");
            assert_eq!(code, Some(0));
            assert_eq!(calls, format!("{expected_primary}{expected_fallback}"));
            assert_eq!(after, "ok|previous-package|true|prod\n");

            // 3. Primary fails, fallback fails with 42 -> exit code 42 propagates, parent env restored.
            let (code, calls, after) = run_case(&with_fallback, "1", "42");
            assert_eq!(code, Some(42));
            assert_eq!(calls, format!("{expected_primary}{expected_fallback}"));
            assert_eq!(after, "fail|previous-package|true|prod\n");

            // 4. Primary with NO fallback fails with 42 -> non-zero exit propagates, parent env restored.
            std::fs::remove_file(&npm).unwrap();
            let without_fallback = anchored_command_from_paths_with_resolver(
                "claude",
                &claude_str,
                &claude_str,
                |_| None,
            )
            .unwrap();
            assert!(!without_fallback.contains("|| call "));
            let (code, calls, after) = run_case(&without_fallback, "42", "0");
            assert!(
                code.is_some_and(|c| c != 0),
                "expected non-zero exit, got {code:?}"
            );
            assert_eq!(calls, expected_primary);
            assert_eq!(after, "fail|previous-package|true|prod\n");
        }

        #[test]
        fn windows_installer_update_commands_escape_single_quotes() {
            let (_dir, sub, bin_path) =
                setup_sibling(".minimax-code", "mcode.cmd", &["mcode.ps1", "npm.cmd"]);
            let mcode = anchored_command_from_paths("mcode", &bin_path, &bin_path).unwrap();
            assert_eq!(
                mcode,
                mcode_installer_update_command(&sub.to_string_lossy())
            );
            assert!(!mcode.contains("npm"), "{mcode}");

            let mcode_quoted = mcode_installer_update_command(r"C:\Users\o'brien\.minimax-code");
            let expected_mcode = powershell_encoded_command(
                "$env:MCODE_INSTALL_DIR = 'C:\\Users\\o''brien\\.minimax-code'; irm https://filecdn.minimax.chat/public/install.ps1 | iex",
            );
            assert_eq!(
                mcode_quoted.split_once("-EncodedCommand ").map(|(_, e)| e),
                Some(expected_mcode.as_str())
            );

            let codex_bin = r"C:\Users\o'brien\AppData\Local\Programs\OpenAI\Codex\bin\codex.exe";
            let codex_real = r"\\?\C:\Users\o'brien\.codex\packages\standalone\releases\0.157.0-x86_64-pc-windows-msvc\bin\codex.exe";
            let codex = anchored_command_from_paths("codex", codex_bin, codex_real).unwrap();
            let expected_codex = powershell_encoded_command(
                "$env:CODEX_NON_INTERACTIVE = '1'; $env:CODEX_INSTALL_DIR = 'C:\\Users\\o''brien\\AppData\\Local\\Programs\\OpenAI\\Codex\\bin'; $env:CODEX_HOME = 'C:\\Users\\o''brien\\.codex'; irm https://chatgpt.com/codex/install.ps1 | iex",
            );
            assert_eq!(
                codex.split_once("-EncodedCommand ").map(|(_, e)| e),
                Some(expected_codex.as_str())
            );
            assert!(!codex.contains("npm"), "{codex}");
        }

        #[test]
        fn windows_full_batch_line_for_percent_path_uses_quadruple_escape() {
            let dir = tempfile::tempdir().unwrap();
            let (sub, bin_path) = setup_npm_global_fixture(
                dir.path(),
                "path%foo%",
                "codex.cmd",
                "@openai/codex",
                &["npm.cmd"],
            );
            let anchored =
                anchored_command_from_paths_with_resolver("codex", &bin_path, &bin_path, |_| None)
                    .unwrap();
            let batch_line = format!("call {anchored}");
            let npm_full = format!("{}\\npm.cmd", sub.to_string_lossy());
            assert_eq!(
                batch_line,
                format!(
                    "call {} i -g --prefix {} @openai/codex@latest",
                    win_quote_path_for_batch(&npm_full),
                    win_quote_path_for_batch(&sub.to_string_lossy())
                )
            );
            assert!(batch_line.contains("%%%%foo%%%%"), "{batch_line}");
            assert!(!batch_line.contains("path%foo%"), "{batch_line}");
        }

        #[test]
        fn wsl_action_line_quotes_unix_installer_without_pipefail() {
            let line = build_wsl_tool_action_line("Ubuntu", HERMES_INSTALL_UNIX, None, None)
                .expect("valid WSL command line");
            // --exec 跳过 WSL 默认 shell，载荷里的 $ 不会被提前展开（#8110）
            assert!(
                line.starts_with("wsl.exe -d Ubuntu --exec sh -c "),
                "{line}"
            );

            let explicit =
                build_wsl_tool_action_line("Ubuntu", HERMES_INSTALL_UNIX, Some("bash"), None)
                    .expect("valid WSL command line");
            assert!(
                explicit.starts_with("wsl.exe -d Ubuntu --exec bash -lic "),
                "{explicit}"
            );
            assert!(!line.contains("| bash") && line.contains(" -o $tmp && bash $tmp"));
        }
    }

    #[cfg(not(target_os = "windows"))]
    mod posix {
        use super::super::*;
        use std::os::unix::fs::PermissionsExt;
        use std::process::Command;

        fn executable(path: &Path, body: &str) {
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, body).unwrap();
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
        }

        fn installation(path: &Path, version: Option<&str>) -> ToolInstallation {
            ToolInstallation {
                path: path.to_string_lossy().into_owned(),
                real: std::fs::canonicalize(path).unwrap(),
                version: version.map(str::to_owned),
                runnable: version.is_some(),
                error: None,
                exited_with_error: version.is_none(),
                source: infer_install_source(path).into(),
                is_path_default: true,
            }
        }

        #[test]
        fn pnpm_opencode_fallback_preserves_package_line() {
            let dir = tempfile::tempdir().unwrap();
            let bin = dir.path().join("pnpm");
            let launcher = bin.join("opencode");
            executable(&bin.join("pnpm"), "#!/bin/sh\nprintf '%s\\n' \"$@\"\n");
            for (version, reference, package) in [
                (
                    Some("1.2.3"),
                    "node_modules/opencode-ai/bin/opencode",
                    "opencode-ai",
                ),
                (Some("2.0.0"), "", "@opencode/cli"),
                (
                    None,
                    "node_modules/@opencode/cli/bin/opencode",
                    "@opencode/cli",
                ),
            ] {
                // A real pnpm shim stays a regular file after canonicalize. Force self-update
                // to fail so the test executes the package-manager fallback, not only its text.
                executable(&launcher, &format!("#!/bin/sh\n# {reference}\nexit 1\n"));
                let command =
                    installs_anchored_command("opencode", &[installation(&launcher, version)])
                        .unwrap();
                let output = Command::new("bash")
                    .args(["-c", &command])
                    .output()
                    .unwrap();
                assert!(output.status.success(), "{command}: {output:?}");
                assert_eq!(
                    String::from_utf8(output.stdout).unwrap(),
                    format!(
                        "add\n-g\n--global-bin-dir\n{}\n{package}@latest\n",
                        bin.display()
                    ),
                    "{command}",
                );
            }
        }

        #[test]
        fn pnpm_anchor_supplies_bin_dir_without_pnpm_home() {
            let dir = tempfile::tempdir().unwrap();
            let manager = dir.path().join("manager(custom)/pnpm");
            executable(
                &manager,
                r#"#!/bin/sh
set -eu
test -z "${PNPM_HOME:-}"
test "$1" = add
test "$2" = -g
test "$3" = --global-bin-dir
test "$4" = "$CC_SWITCH_EXPECTED_PNPM_BIN"
case ":$PATH:" in
  *":$CC_SWITCH_EXPECTED_PNPM_BIN:"*) ;;
  *) exit 41 ;;
esac
printf '%s\n' "$@"
"#,
            );
            // pnpm 10 places launchers directly under PNPM_HOME; newer layouts use bin/.
            for layout in ["pnpm", "pnpm/bin"] {
                let bin = dir.path().join(layout);
                let launcher = bin.join("codex");
                executable(&launcher, "#!/bin/sh\nexit 0\n");
                let command = package_manager_anchored_command_for_install_with_resolver(
                    "codex",
                    &installation(&launcher, Some("1.0.0")),
                    |name| (name == "pnpm").then(|| manager.to_string_lossy().into_owned()),
                )
                .unwrap();
                let output = Command::new("/bin/bash")
                    .args(["-c", &command])
                    .env_remove("PNPM_HOME")
                    .env("PATH", "/usr/bin:/bin")
                    .env("CC_SWITCH_EXPECTED_PNPM_BIN", &bin)
                    .output()
                    .unwrap();
                assert!(output.status.success(), "{command}: {output:?}");
                assert_eq!(
                    String::from_utf8(output.stdout).unwrap(),
                    format!(
                        "add\n-g\n--global-bin-dir\n{}\n@openai/codex@latest\n",
                        bin.display()
                    ),
                );
            }
        }

        #[test]
        fn npm_upgrade_and_repair_preserve_literal_paths() {
            let dir = tempfile::tempdir().unwrap();
            let manager = dir.path().join("manager(custom)$HOME/npm");
            // A failed uninstall must still be followed by the repair install.
            executable(
                &manager,
                "#!/bin/sh\nprintf '%s\\n' \"$@\"\n[ \"$1\" != uninstall ]\n",
            );
            for name in [
                "npm(custom)",
                "npm'quoted",
                "npm$HOME",
                "npm;false",
                "npm`false`",
                "npm[glob]",
            ] {
                let prefix = dir.path().join(name);
                let package = prefix.join("lib/node_modules/@openai/codex");
                std::fs::create_dir_all(prefix.join("bin")).unwrap();
                std::fs::create_dir_all(&package).unwrap();
                std::fs::write(package.join("package.json"), r#"{"name":"@openai/codex"}"#)
                    .unwrap();
                executable(&package.join("codex.js"), "#!/bin/sh\nexit 0\n");
                let launcher = prefix.join("bin/codex");
                std::os::unix::fs::symlink(package.join("codex.js"), &launcher).unwrap();
                let inst = installation(&launcher, Some("1.0.0"));
                let resolve =
                    |name: &str| (name == "npm").then(|| manager.to_string_lossy().into_owned());
                let upgrade = package_manager_anchored_command_for_install_with_resolver(
                    "codex", &inst, resolve,
                )
                .unwrap();
                let repair = codex_repair_command_with_resolver(
                    &inst.path,
                    &inst.real.to_string_lossy(),
                    resolve,
                )
                .unwrap();
                let install_args = format!(
                    "i\n-g\n--prefix\n{}\n@openai/codex@latest\n",
                    prefix.display()
                );
                let repair_args = format!(
                    "uninstall\n-g\n--prefix\n{}\n@openai/codex\n{install_args}",
                    prefix.display()
                );
                for (command, expected) in [(upgrade, &install_args), (repair, &repair_args)] {
                    let output = Command::new("bash")
                        .args(["-c", &format!("set -e\n{command}")])
                        .output()
                        .unwrap();
                    assert!(output.status.success(), "{command}: {output:?}");
                    assert_eq!(
                        &String::from_utf8(output.stdout).unwrap(),
                        expected,
                        "{command}"
                    );
                }
            }
        }

        #[test]
        fn posix_install_anchoring_supports_pnpm_and_system_npm_prefix() {
            let dir = tempfile::tempdir().unwrap();

            // 1. POSIX pnpm with sibling `pnpm` and with PATH-resolved `pnpm`.
            let pnpm_bin = dir.path().join(".local/share/pnpm");
            std::fs::create_dir_all(&pnpm_bin).unwrap();
            let pnpm_codex = pnpm_bin.join("codex");
            std::fs::write(&pnpm_codex, "#!/bin/sh\n").unwrap();
            let pnpm_inst = ToolInstallation {
                path: pnpm_codex.to_string_lossy().into_owned(),
                version: Some("1.0.0".into()),
                runnable: true,
                error: None,
                exited_with_error: false,
                source: "pnpm".into(),
                is_path_default: true,
                real: pnpm_codex.clone(),
            };
            let brew_bin = dir.path().join("opt/homebrew/bin");
            std::fs::create_dir_all(&brew_bin).unwrap();
            let brew_pnpm = brew_bin.join("pnpm");
            std::fs::write(&brew_pnpm, "#!/bin/sh\n").unwrap();
            assert_eq!(
                package_manager_anchored_command_for_install_with_resolver(
                    "codex",
                    &pnpm_inst,
                    |mgr| (mgr == "pnpm").then(|| brew_pnpm.to_string_lossy().into_owned()),
                )
                .as_deref(),
                Some(
                    format!(
                        "PATH={}:{}:\"$PATH\" {} add -g --global-bin-dir {} @openai/codex@latest",
                        shell_single_quote(&brew_bin.to_string_lossy()),
                        shell_single_quote(&pnpm_bin.to_string_lossy()),
                        quote_path_for_shell(&brew_pnpm.to_string_lossy()),
                        quote_path_for_shell(&pnpm_bin.to_string_lossy())
                    )
                    .as_str()
                )
            );
            let sibling_pnpm = pnpm_bin.join("pnpm");
            std::fs::write(&sibling_pnpm, "#!/bin/sh\n").unwrap();
            assert_eq!(
                package_manager_anchored_command_for_install_with_resolver(
                    "codex",
                    &pnpm_inst,
                    |_| None,
                )
                .as_deref(),
                Some(
                    format!(
                        "PATH={}:{}:\"$PATH\" {} add -g --global-bin-dir {} @openai/codex@latest",
                        shell_single_quote(&pnpm_bin.to_string_lossy()),
                        shell_single_quote(&pnpm_bin.to_string_lossy()),
                        quote_path_for_shell(&sibling_pnpm.to_string_lossy()),
                        quote_path_for_shell(&pnpm_bin.to_string_lossy())
                    )
                    .as_str()
                )
            );

            // 2. POSIX system npm prefix (`~/.npm-global/bin/codex`) with PATH-resolved `npm` -> `--prefix`.
            let prefix = dir.path().join(".npm-global");
            let npm_pkg = prefix.join("lib/node_modules/@openai/codex");
            std::fs::create_dir_all(prefix.join("bin")).unwrap();
            std::fs::create_dir_all(&npm_pkg).unwrap();
            std::fs::write(npm_pkg.join("package.json"), r#"{"name":"@openai/codex"}"#).unwrap();
            let real_js = npm_pkg.join("bin/codex.js");
            std::fs::create_dir_all(real_js.parent().unwrap()).unwrap();
            std::fs::write(&real_js, "// js").unwrap();
            let sys_codex = prefix.join("bin/codex");
            std::fs::write(&sys_codex, "#!/bin/sh\n").unwrap();
            let sys_inst = ToolInstallation {
                path: sys_codex.to_string_lossy().into_owned(),
                version: Some("1.0.0".into()),
                runnable: true,
                error: None,
                exited_with_error: false,
                source: "system".into(),
                is_path_default: true,
                real: real_js,
            };
            let sys_npm_dir = dir.path().join("usr/local/bin");
            std::fs::create_dir_all(&sys_npm_dir).unwrap();
            let sys_npm = sys_npm_dir.join("npm");
            std::fs::write(&sys_npm, "#!/bin/sh\n").unwrap();
            assert_eq!(
                package_manager_anchored_command_for_install_with_resolver(
                    "codex",
                    &sys_inst,
                    |mgr| (mgr == "npm").then(|| sys_npm.to_string_lossy().into_owned()),
                )
                .as_deref(),
                Some(
                    format!(
                        "PATH={}:\"$PATH\" {} i -g --prefix {} @openai/codex@latest",
                        shell_single_quote(&sys_npm_dir.to_string_lossy()),
                        quote_path_for_shell(&sys_npm.to_string_lossy()),
                        quote_path_for_shell(&prefix.to_string_lossy())
                    )
                    .as_str()
                )
            );

            // 3. Unmanaged native binary in `/usr/local/bin` -> None / Unmanaged.
            let native = sys_npm_dir.join("codex");
            std::fs::write(&native, b"\x7fELF\x02\x01\x01").unwrap();
            let native_inst = ToolInstallation {
                path: native.to_string_lossy().into_owned(),
                version: Some("1.0.0".into()),
                runnable: true,
                error: None,
                exited_with_error: false,
                source: "system".into(),
                is_path_default: true,
                real: native,
            };
            assert_eq!(
                package_manager_anchored_command_for_install_with_resolver(
                    "codex",
                    &native_inst,
                    |mgr| (mgr == "npm").then(|| sys_npm.to_string_lossy().into_owned()),
                ),
                None
            );
            assert_eq!(
                resolve_update_command("codex", &[native_inst]),
                UpdateCommand::Unmanaged
            );
        }
    }
}
