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
    confirmed_update: Option<&str>,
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
            confirmed_update,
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
    "bash -c 'tmp=$(mktemp) && curl -fsSL https://x.ai/cli/unified/install.sh -o $tmp && bash $tmp; status=$?; rm -f $tmp; exit $status'";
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
/// 升级一般走 `agy update`（实测非 TTY 下照常检查并安装），但 Windows 默认安装上
/// `agy update` 自带 10 分钟硬超时，300+ MB 的包在慢网络下必然超时，改由 CC Switch
/// 按同一份官方清单下载、校验并替换（见 `agy_windows_update_script`）。
/// Qoder CLI 官方 installer（国际版 / 国内版各一个地址）。`--force` 覆盖已有安装，
/// 所以同一条命令既能新装，也能给 `qodercli update` 失败时兜底。
fn qoder_install_url(tool: &str, windows: bool) -> &'static str {
    match (tool, windows) {
        ("qodercn", true) => "https://qoder.cn/install.ps1",
        ("qodercn", false) => "https://qoder.cn/install",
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

const STEP_INSTALL_UNIX: &str =
    "bash -c 'tmp=$(mktemp) && curl -fsSL https://static-openapi.stepfun.com/stepcode/install.sh -o $tmp && bash $tmp; status=$?; rm -f $tmp; exit $status'";

#[cfg(target_os = "windows")]
const HERMES_INSTALL_WINDOWS_SCRIPT: &str =
    "irm https://raw.githubusercontent.com/NousResearch/hermes-agent/main/scripts/install.ps1 | iex";
#[cfg(any(target_os = "windows", test))]
const GROK_INSTALL_WINDOWS_URL: &str = "https://grok.com/product/build/install.ps1";

#[cfg(any(target_os = "windows", test))]
fn grok_install_windows_bootstrap_script(url: &str) -> String {
    format!(
        "$env:PSModulePath = \"$PSHOME\\Modules;$env:PSModulePath\"; \
         $ProgressPreference = 'SilentlyContinue'; \
         $__cc_switch_ps1 = Join-Path ([IO.Path]::GetTempPath()) ('cc-switch-grok-install-' + [guid]::NewGuid().ToString('N') + '.ps1'); \
         try {{ \
           [Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12; \
           $__cc_switch_script = Invoke-RestMethod -Uri '{url}' -ErrorAction Stop; \
           [IO.File]::WriteAllText($__cc_switch_ps1, $__cc_switch_script, (New-Object Text.UTF8Encoding $true)); \
           $__cc_switch_ps_exe = Join-Path $PSHOME 'powershell.exe'; \
           if (-not (Test-Path -LiteralPath $__cc_switch_ps_exe)) {{ $__cc_switch_ps_exe = (Get-Process -Id $PID).Path }}; \
           & $__cc_switch_ps_exe -NoProfile -NonInteractive -ExecutionPolicy Bypass -File $__cc_switch_ps1; \
           if ($LASTEXITCODE -ne 0) {{ exit $LASTEXITCODE }} \
         }} catch {{ \
           [Console]::Error.WriteLine($_.Exception.Message); \
           exit 1 \
         }} finally {{ \
           Remove-Item -LiteralPath $__cc_switch_ps1 -Force -ErrorAction SilentlyContinue \
         }}"
    )
}
#[cfg(target_os = "windows")]
const MCODE_INSTALL_WINDOWS_SCRIPT: &str =
    "irm https://filecdn.minimax.chat/public/install.ps1 | iex";
#[cfg(target_os = "windows")]
const AGY_INSTALL_WINDOWS_SCRIPT: &str = "irm https://antigravity.google/cli/install.ps1 | iex";
#[cfg(target_os = "windows")]
const CODEX_INSTALL_WINDOWS_SCRIPT: &str = "irm https://chatgpt.com/codex/install.ps1 | iex";

#[cfg(any(target_os = "windows", test))]
pub(super) fn powershell_encoded_command(script: &str) -> String {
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
        "powershell -NoProfile -NonInteractive -ExecutionPolicy Bypass -EncodedCommand {}",
        powershell_encoded_command(&grok_install_windows_bootstrap_script(
            GROK_INSTALL_WINDOWS_URL
        ))
    )
}

#[cfg(target_os = "windows")]
fn agy_install_windows_command() -> String {
    format!(
        "powershell -NoProfile -ExecutionPolicy Bypass -EncodedCommand {}",
        powershell_encoded_command(AGY_INSTALL_WINDOWS_SCRIPT)
    )
}

/// Antigravity CLI 的 `agy update` 自带 10 分钟硬超时，而 Windows 新版本二进制有 300+ MB。
/// 网络慢时（系统代理只有几十~几百 KB/s）下载还没完就被上游删掉 `.new` 并报
/// "Update failed, please install from website"（实测每次都在启动后 600 秒整退出）。
/// 这里按 agy 官方清单自己下载并校验 SHA-512，下载支持断点续传且没有总时长限制；
/// 校验通过后才替换目标二进制，旧文件在替换前一直可用。
///
/// 替换时先把运行中的 `agy.exe` 改名为唯一的 `.old` 再移入新文件（Windows 允许改名
/// 运行中的 exe，但不允许删除/覆盖）；移入失败会把旧文件改回来，`.old` 留到下次清理。
///
/// 只替换 `agi` 默认脚本安装（`%LOCALAPPDATA%\agy\bin\agy.exe`）；Homebrew/Scoop 等
/// 渠道仍走各自的包管理器升级。校验通过后才会覆盖目标二进制，替换前旧文件保持可用。
#[cfg(any(target_os = "windows", test))]
fn agy_windows_update_script(manifest_url: &str, launcher: &Path, curl: &Path) -> String {
    let quote = |value: &str| value.replace('\'', "''");
    let launcher = windows_shell_compatible_path(launcher);
    let curl = windows_shell_compatible_path(curl);
    let bin = quote(&launcher.to_string_lossy());
    let curl = quote(&curl.to_string_lossy());
    AGY_WINDOWS_UPDATE_SCRIPT_TEMPLATE
        .replace("__AGY_MANIFEST_URL__", &quote(manifest_url))
        .replace("__AGY_LAUNCHER__", &bin)
        .replace("__AGY_CURL__", &curl)
}

#[cfg(any(target_os = "windows", test))]
const AGY_WINDOWS_UPDATE_SCRIPT_TEMPLATE: &str = r#"$ErrorActionPreference = 'Stop'
$env:PSModulePath = "$PSHOME\Modules;$env:PSModulePath"
$manifestUrl = '__AGY_MANIFEST_URL__'
$bin = '__AGY_LAUNCHER__'
$curl = '__AGY_CURL__'
$dir = [System.IO.Path]::GetDirectoryName($bin)
$a = @('--connect-timeout', '30', '--speed-limit', '1024', '--speed-time', '60', '--ssl-revoke-best-effort')
$raw = (& $curl -fsSL @a $manifestUrl | Out-String)
if ($LASTEXITCODE -ne 0) { throw "Antigravity CLI update: failed to fetch manifest (curl exit $LASTEXITCODE)" }
$manifest = $raw | ConvertFrom-Json
$version = [string]$manifest.version
$url = [string]$manifest.url
$expected = ([string]$manifest.sha512).ToLowerInvariant()
if (($version -notmatch '^[0-9A-Za-z][0-9A-Za-z.+-]*$') -or ($expected -notmatch '^[0-9a-f]{128}$') -or ($url -notmatch '^https?://')) { throw 'Antigravity CLI update: invalid release manifest' }
$staged = Join-Path $dir ("agy-" + $version + ".download")
$verified = $false
if (Test-Path -LiteralPath $staged) {
  $verified = ((Get-FileHash -LiteralPath $staged -Algorithm SHA512).Hash.ToLowerInvariant() -eq $expected)
}
if (-not $verified) {
  Write-Output ("Downloading Antigravity CLI " + $version + "...")
  for ($t = 1; $t -le 5; $t++) {
    & $curl -fL -C - @a --progress-bar $url -o $staged
    if ($LASTEXITCODE -eq 0) { break }
    if ($t -lt 5) { Start-Sleep -Seconds 2 }
  }
  if ($LASTEXITCODE -ne 0) { throw "Antigravity CLI update: download failed (curl exit $LASTEXITCODE)" }
  $actual = (Get-FileHash -LiteralPath $staged -Algorithm SHA512).Hash.ToLowerInvariant()
  if ($actual -ne $expected) {
    Remove-Item -LiteralPath $staged -Force -ErrorAction SilentlyContinue
    throw 'Antigravity CLI update: SHA-512 checksum mismatch'
  }
}
Get-ChildItem -LiteralPath $dir -Filter 'agy.exe*.old' -File -ErrorAction SilentlyContinue | Remove-Item -Force -ErrorAction SilentlyContinue
$old = $bin + "." + [DateTimeOffset]::UtcNow.ToUnixTimeMilliseconds() + ".old"
$moved = $false
if (Test-Path -LiteralPath $bin) {
  for ($i = 0; $i -lt 20 -and -not $moved; $i++) {
    try {
      Move-Item -LiteralPath $bin -Destination $old -ErrorAction Stop
      $moved = $true
    } catch {
      Start-Sleep -Milliseconds 500
    }
  }
  if (-not $moved) { throw ("Antigravity CLI update: cannot move " + $bin + " aside") }
}
$replaced = $false
for ($i = 0; $i -lt 20 -and -not $replaced; $i++) {
  try {
    Move-Item -LiteralPath $staged -Destination $bin -ErrorAction Stop
    $replaced = $true
  } catch {
    Start-Sleep -Milliseconds 500
  }
}
if (-not $replaced) {
  if ($moved) {
    try { Move-Item -LiteralPath $old -Destination $bin -Force -ErrorAction Stop } catch { }
  }
  throw ("Antigravity CLI update: cannot replace " + $bin)
}
Get-ChildItem -LiteralPath $dir -Filter 'agy.exe*.old' -File -ErrorAction SilentlyContinue | Remove-Item -Force -ErrorAction SilentlyContinue
Get-ChildItem -LiteralPath $dir -Filter 'agy-*.download' -File -ErrorAction SilentlyContinue | Remove-Item -Force -ErrorAction SilentlyContinue
Write-Output ("Updated Antigravity CLI to " + $version)
"#;

#[cfg(target_os = "windows")]
pub(super) fn agy_update_windows_script(launcher: &Path, curl: &Path) -> Option<String> {
    let arch = match std::env::consts::ARCH {
        "x86_64" => "amd64",
        "aarch64" => "arm64",
        _ => return None,
    };
    let manifest_url = format!(
        "{}/manifests/windows_{arch}.json",
        super::tool_version::AGY_UPDATER_BASE_URL
    );
    Some(agy_windows_update_script(&manifest_url, launcher, curl))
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

pub(super) fn is_standalone_codex(launcher: &Path, real: &Path) -> bool {
    codex_standalone_install(&launcher.to_string_lossy(), &real.to_string_lossy()).is_some()
}

/// These native updaters write to a fixed location in the current user's home.
pub(super) fn is_standard_curl_install(tool: &str, real: &Path) -> bool {
    let home = crate::config::get_home_dir();
    match tool {
        "claude" => {
            let in_versions = real.parent().is_some_and(|dir| {
                home.join(".local/share/claude/versions")
                    .canonicalize()
                    .is_ok_and(|versions| versions == dir)
            });
            #[cfg(target_os = "windows")]
            {
                in_versions
                    || (is_native_executable(real)
                        && (home
                            .join(".local/bin/claude.exe")
                            .canonicalize()
                            .ok()
                            .as_deref()
                            == Some(real)
                            || dirs::data_local_dir()
                                .map(|d| d.join("Programs/claude/claude.exe"))
                                .and_then(|p| p.canonicalize().ok())
                                .as_deref()
                                == Some(real)))
            }
            #[cfg(not(target_os = "windows"))]
            {
                in_versions
            }
        }
        "opencode" => {
            let bin_name = if cfg!(target_os = "windows") {
                "opencode.exe"
            } else {
                "opencode"
            };
            home.join(".opencode/bin")
                .join(bin_name)
                .canonicalize()
                .is_ok_and(|entry| entry == real)
        }
        _ => false,
    }
}

fn omp_distro_owned_path(path: &Path) -> bool {
    (path.starts_with("/usr") && !path.starts_with("/usr/local"))
        || ["/bin", "/sbin", "/lib", "/lib64"]
            .iter()
            .any(|root| path.starts_with(root))
}

pub(super) fn omp_update_directory(launcher: &Path) -> Option<PathBuf> {
    if !launcher.is_absolute() {
        return None;
    }
    #[cfg(target_os = "windows")]
    let launcher = windows_shell_compatible_path(launcher);
    let directory = launcher.parent()?.to_owned();
    if directory
        .to_str()?
        .contains(if cfg!(windows) { ';' } else { ':' })
    {
        return None;
    }
    Some(directory)
}

/// Keep inherited PATH literal (including quoted Windows entries). No shell parses it.
pub(super) fn omp_update_path(
    directory: &Path,
    inherited: &std::ffi::OsStr,
) -> Option<std::ffi::OsString> {
    let mut path = std::env::join_paths([directory]).ok()?;
    path.push(if cfg!(windows) { ";" } else { ":" });
    path.push(inherited);
    Some(path)
}

#[cfg(any(target_os = "windows", test))]
pub(super) fn omp_native_update_process(
    launcher: &Path,
    home: &Path,
    inherited: &std::ffi::OsStr,
) -> Option<std::process::Command> {
    let directory = omp_update_directory(launcher)?;
    let mut command = std::process::Command::new(launcher);
    command
        .arg("update")
        .current_dir(home)
        .env("PATH", omp_update_path(&directory, inherited)?);
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x08000000); // CREATE_NO_WINDOW
    }
    Some(command)
}

fn omp_native_update_command(bin_path: &str, home: &Path) -> Option<String> {
    let directory = omp_update_directory(Path::new(bin_path))?;
    #[cfg(not(target_os = "windows"))]
    return Some(format!(
        "cd {} && PATH={}:\"$PATH\" {} update",
        shell_single_quote(&home.to_string_lossy()),
        shell_single_quote(directory.to_str()?),
        shell_single_quote(bin_path)
    ));
    #[cfg(target_os = "windows")]
    {
        let _ = (directory, home);
        // Preview only. The validated plan executes as native argv, never a batch script.
        Some(format!("{} update", win_double_quote(bin_path)))
    }
}

fn omp_managed_path(path: &Path) -> bool {
    let normalized = path
        .to_string_lossy()
        .replace('\\', "/")
        .to_ascii_lowercase();
    omp_distro_owned_path(path)
        || path.with_extension("shim").is_file()
        || path.with_extension("bunx").is_file()
        || matches!(
            infer_install_source(path),
            "npm" | "pnpm" | "bun" | "mise" | "volta" | "nvm" | "fnm" | "nix" | "scoop"
        )
        || [
            "/node_modules/",
            "/cellar/",
            "/caskroom/",
            "/nix/store/",
            "/.bun/",
            "/.volta/",
            "/.local/share/mise/",
            "/.local/share/pnpm/",
        ]
        .iter()
        .any(|marker| normalized.contains(marker))
}

/// Native installers allow PI_INSTALL_DIR. Reject manager-owned paths at every
/// link in the chain, including directory links; use only for checks and updates.
pub(super) fn is_omp_standalone_install(launcher: &Path, real: &Path) -> bool {
    if !launcher.is_absolute()
        || !launcher.file_name().is_some_and(|name| {
            name.eq_ignore_ascii_case("omp") || name.eq_ignore_ascii_case("omp.exe")
        })
        || !is_native_executable(real)
        || launcher.canonicalize().ok().as_deref() != Some(real)
        || omp_managed_path(real)
    {
        return false;
    }
    let mut path = launcher.to_owned();
    for _ in 0..64 {
        if omp_managed_path(&path)
            || npm_global_package("omp", &path, real, cfg!(target_os = "windows")).is_some()
        {
            return false;
        }
        let mut prefix = PathBuf::new();
        let mut components = path.components();
        let mut redirect = None;
        while let Some(component) = components.next() {
            match component {
                std::path::Component::ParentDir => {
                    let _ = prefix.pop();
                }
                std::path::Component::CurDir => {}
                component => prefix.push(component.as_os_str()),
            }
            let candidate = prefix.join(components.as_path());
            if omp_managed_path(&candidate)
                || npm_global_package("omp", &candidate, real, cfg!(target_os = "windows"))
                    .is_some()
            {
                return false;
            }
            if let Ok(target) = std::fs::read_link(&prefix) {
                let target = if target.is_absolute() {
                    target
                } else {
                    let Some(parent) = prefix.parent() else {
                        return false;
                    };
                    parent.join(target)
                };
                redirect = Some(target.join(components.as_path()));
                break;
            }
        }
        match redirect {
            Some(target) => path = target,
            None => return true,
        }
    }
    false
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

    // Step Code 无 npm 包且可能与 Smallstep CLI 撞名；更新须锚定到已校验二进制，绝不回退裸 `step update`。
    if tool == "step" {
        return match (action, shell) {
            (ToolLifecycleAction::Install, LifecycleCommandShell::Posix) => {
                Some(STEP_INSTALL_UNIX.to_string())
            }
            #[cfg(target_os = "windows")]
            (ToolLifecycleAction::Install, LifecycleCommandShell::WindowsBatch) => Some(format!(
                "powershell -NoProfile -ExecutionPolicy Bypass -EncodedCommand {}",
                powershell_encoded_command(
                    "irm https://static-openapi.stepfun.com/stepcode/install.ps1 | iex"
                )
            )),
            _ => None,
        };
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
pub(super) fn wsl_tool_action_shell_command(
    tool: &str,
    action: ToolLifecycleAction,
) -> Option<String> {
    match action {
        ToolLifecycleAction::Install => {
            let command = posix_install_command_for(tool);
            if command.is_empty() {
                None
            } else {
                Some(command)
            }
        }
        ToolLifecycleAction::Update if tool == "opencode" => bare_official_update_command(tool),
        ToolLifecycleAction::Update if tool == "grok" => Some(chain_update_commands(
            format!(
                "{}{}",
                npm_scripts_env_prefix("@xai-official/grok"),
                bare_official_update_command(tool)?
            ),
            GROK_INSTALL_UNIX.to_string(),
            LifecycleCommandShell::Posix,
        )),
        ToolLifecycleAction::Update => {
            tool_action_shell_command_for_shell(tool, action, LifecycleCommandShell::Posix)
        }
    }
}

pub(super) fn update_confirmation_token(
    tool: &str,
    command: &str,
    installs: &[ToolInstallation],
) -> String {
    use sha2::{Digest, Sha256};
    let mut entries: Vec<_> = installs.iter().collect();
    entries.sort_by(|left, right| left.path.cmp(&right.path));
    let mut digest = Sha256::new();
    digest.update(tool.as_bytes());
    digest.update([0]);
    digest.update(command.as_bytes());
    for entry in entries {
        digest.update([0]);
        digest.update(entry.path.as_bytes());
        digest.update([0]);
        digest.update(entry.real.as_os_str().as_encoded_bytes());
        digest.update([u8::from(entry.is_path_default)]);
    }
    format!("{:x}", digest.finalize())
}

fn checked_update_command(
    tool: &str,
    installs: &[ToolInstallation],
    confirmed_update: Option<&str>,
) -> Result<String, String> {
    #[cfg(target_os = "windows")]
    if tool == "omp"
        && !default_install(installs).is_some_and(|install| {
            // The existing Bun shim route remains available. This immutable layout
            // decision cannot turn into a standalone preview during a later FS read.
            install.source == "bun" && infer_install_source(Path::new(&install.path)) == "bun"
        })
    {
        return Err("Select and confirm the detected Oh My Pi installation to update it.".into());
    }
    let command = match resolve_update_command(tool, installs) {
        UpdateCommand::Anchored(command) | UpdateCommand::Static(command) => command,
        UpdateCommand::Unmanaged => return Err(unmanaged_update_error(tool, installs)),
    };
    if installs.len() >= 2 || confirmed_update.is_some() {
        let current = update_confirmation_token(tool, &command, installs);
        if confirmed_update != Some(current.as_str()) {
            return Err("The installation changed or needs review. Check the installed versions and confirm the update again.".to_string());
        }
    }
    if tool == "codex" {
        if let Some(plan) = default_install(installs)
            .filter(|i| i.runnable)
            .and_then(|i| plan_selected_tool_update(tool, i))
        {
            tool_node_requirement::check_codex_platform_package(&plan)?;
        }
    }
    Ok(command)
}

/// Windows 的升级执行路径：先过全局 scoop 权限闸门，再走共用的命令解析。
///
/// 闸门放在 `resolve_update_command` **之前**：`global && !elevated` 时既不用生成命令（也就
/// 没有可执行的命令行），直接把原因交给用户。`elevated` 是注入的探针——生产传
/// `process_elevated`，单测传固定闭包，两条分支都能在无管理员权限的机器上跑。
#[cfg(target_os = "windows")]
fn checked_windows_update_command(
    tool: &str,
    installs: &[ToolInstallation],
    confirmed_update: Option<&str>,
    elevated: fn() -> bool,
) -> Result<String, String> {
    if let Some(error) = default_install(installs)
        .and_then(|install| scoop_global_update_denied_for_path(&install.path, elevated))
    {
        return Err(error);
    }
    checked_update_command(tool, installs, confirmed_update)
}

fn build_tool_action_line(
    tool: &str,
    action: ToolLifecycleAction,
    wsl_shell: Option<&str>,
    wsl_shell_flag: Option<&str>,
    confirmed_update: Option<&str>,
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
            if confirmed_update.is_some() {
                return Err(
                    "The installation environment changed. Confirm the update again.".into(),
                );
            }
            if tool == "opencode" && matches!(action, ToolLifecycleAction::Update) {
                return Err("Run the OpenCode WSL update separately.".into());
            }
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
                let installs = enumerate_tool_installations(tool)?;
                checked_windows_update_command(tool, &installs, confirmed_update, process_elevated)?
            }
            ToolLifecycleAction::Install => {
                ensure_installation_scan_complete(tool)?;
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
        Ok(format!("call {command}"))
    }

    #[cfg(not(target_os = "windows"))]
    {
        let _ = (wsl_shell, wsl_shell_flag);
        // update 锚定到命令行实际命中的那处（写回同一个 node / brew / 原生安装器），
        // 而非裸 `npm` 落到 PATH 第一个 npm；install 走「上游推荐 || npm 兜底」短路链
        // （有 native installer 的工具如 claude/opencode/hermes），其余仍裸 npm。
        let command = match action {
            ToolLifecycleAction::Update => {
                let installs = enumerate_tool_installations(tool)?;
                let command = checked_update_command(tool, &installs, confirmed_update)?;
                if confirmed_update.is_some() {
                    let target = default_install(&installs)
                        .ok_or("The confirmed update target is unavailable.")?;
                    format!(
                        r#"[[ {} -ef {} ]] || {{ echo 'The confirmed update target changed.' >&2; exit 1; }}; {command}"#,
                        shell_single_quote(&target.path),
                        shell_single_quote(&target.real.to_string_lossy()),
                    )
                } else {
                    command
                }
            }
            ToolLifecycleAction::Install => {
                ensure_installation_scan_complete(tool)?;
                install_command_for(tool)
            }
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
            return segs
                .next()
                .filter(|s| {
                    s.as_bytes().first().is_some_and(u8::is_ascii_alphanumeric)
                        && s.bytes()
                            .all(|ch| ch.is_ascii_alphanumeric() || b"-.+_@".contains(&ch))
                })
                .map(str::to_owned);
        }
    }
    None
}

#[cfg(not(target_os = "windows"))]
pub(super) struct HomebrewInstallation {
    pub brew: PathBuf,
    pub kind: &'static str,
    pub token: String,
}

#[cfg(not(target_os = "windows"))]
pub(super) fn homebrew_installation(real: &Path) -> Option<HomebrewInstallation> {
    let directory = real.ancestors().find(|path| {
        path.file_name().is_some_and(|name| {
            name.eq_ignore_ascii_case("Cellar") || name.eq_ignore_ascii_case("Caskroom")
        })
    })?;
    let kind = if directory.file_name()?.eq_ignore_ascii_case("Caskroom") {
        "cask"
    } else {
        "formula"
    };
    let real = real.to_str()?;
    let token = if kind == "cask" {
        brew_cask_from_path(real)?
    } else {
        brew_formula_from_path(real)?
    };
    if !token
        .as_bytes()
        .first()
        .is_some_and(u8::is_ascii_alphanumeric)
        || !token
            .bytes()
            .all(|ch| ch.is_ascii_alphanumeric() || b"-.+_@".contains(&ch))
    {
        return None;
    }

    let brew = directory.parent()?.join("bin/brew");
    brew.is_file()
        .then_some(HomebrewInstallation { brew, kind, token })
}

/// Cellar formula 或 Caskroom cask 都由 Homebrew 拥有，升级必须走 brew，
/// 不能落到 sibling npm。任一命中即视为 brew-managed。
#[cfg(not(target_os = "windows"))]
pub(super) fn is_brew_managed_path(real: &str) -> bool {
    brew_formula_from_path(real).is_some() || brew_cask_from_path(real).is_some()
}

/// 从 scoop `.shim` 文本中解析 `path = ...` 指向的目标路径。
///
/// 旧版本 scoop 在 PowerShell 5.1 下用 `Set-Content -Encoding UTF8` 写 `.shim` 会带
/// UTF-8 BOM（`\u{feff}`），先剥掉 BOM 再逐行匹配 `path = ...`。
#[cfg(any(target_os = "windows", test))]
pub(super) fn scoop_target_path_from_shim_text(text: &str) -> Option<String> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    text.lines().find_map(|line| {
        let (key, value) = line.split_once('=')?;
        if !key.trim().eq_ignore_ascii_case("path") {
            return None;
        }
        let target = value.trim().trim_matches('"');
        (!target.is_empty()).then(|| target.to_owned())
    })
}

/// 从 scoop `.shim` 的内容解析它所属的 scoop app 名。纯字符串、不碰 fs，全平台可单测。
///
/// scoop 只给 exe 目标写 `<shims>/<name>.shim`（`lib/core.ps1` 的 `shim` 函数），内容
/// 是一行 `path = "<真身>"`（可能带 UTF-8 BOM / CRLF：旧版本 scoop 用 `Set-Content` 写会
/// 带 BOM），真身形如 `<scoop_root>/apps/<app>/current/<exe>`。`current` 是指向版本目录
/// 的 junction，所以 app 名只能取 `apps` 的下一段，**不能拿命令名猜**——实测
/// claude→claude-code、omp→oh-my-pi、pi→pi-coding-agent、opencode→opencode2（#9789）。
///
/// 只认 `<app>` 后紧跟 `current` 的窗口，并从后往前找：scoop 根目录自己也可能叫 `apps`
/// （`D:\apps\Scoop\apps\<app>\current\...`）。认不出（npm 全局包的 `<name>.cmd` 没有
/// `.shim`、`scoop shim add` 的自建 shim、`NO_JUNCTION` 下指向版本目录）就返回 None，
/// 调用方保持既有判定，不猜、不回 npm。
#[cfg(any(target_os = "windows", test))]
pub(super) fn scoop_app_from_shim_text(text: &str) -> Option<String> {
    let target = scoop_target_path_from_shim_text(text)?;
    let segments: Vec<&str> = target
        .split(['\\', '/'])
        .filter(|segment| !segment.is_empty())
        .collect();
    segments
        .windows(3)
        .rev()
        .find(|window| {
            window[0].eq_ignore_ascii_case("apps") && window[2].eq_ignore_ascii_case("current")
        })
        .map(|window| window[1].to_owned())
        .filter(|app| !app.is_empty())
}

/// xAI's native installer uses `~/.grok/bin` for its launchers and
/// `~/.grok/downloads/grok-<platform>` (legacy) or
/// `~/.grok/downloads/agent-host-<version>-<platform>` (unified) for the
/// downloaded binary. The launcher directory also covers the default Windows
/// layout, where the executable is copied instead of symlinked. Checking the
/// real target additionally supports `~/.local/bin/grok` and a custom
/// `$GROK_BIN_DIR` on POSIX, whose launcher still points into the standard
/// downloads directory.
pub(super) fn is_grok_native_install(bin_path: &str, real_target: &str) -> bool {
    [bin_path, real_target].iter().any(|path| {
        let normalized = path.replace('\\', "/").to_ascii_lowercase();
        normalized.contains("/.grok/bin/")
            || normalized.contains("/.grok/downloads/grok-")
            || normalized.contains("/.grok/downloads/agent-host-")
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
pub(super) fn kimi_native_install_root(bin_path: &str, real_target: &str) -> Option<String> {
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

pub(super) fn kimi_install_dir(home: Option<&Path>) -> Option<PathBuf> {
    std::env::var_os("KIMI_INSTALL_DIR")
        .filter(|path| !path.is_empty())
        .map(PathBuf::from)
        .or_else(|| home.map(|path| path.join(".kimi-code")))
}

pub(super) fn is_kimi_script_install(launcher: &Path, real: &Path, expected: &Path) -> bool {
    launcher
        .to_str()
        .zip(real.to_str())
        .and_then(|(launcher, real)| kimi_native_install_root(launcher, real))
        .map(PathBuf::from)
        .is_some_and(|root| {
            root == expected
                || root
                    .canonicalize()
                    .ok()
                    .is_some_and(|root| expected.canonicalize().ok() == Some(root))
        })
}

/// 旧版 Kimi Code（见 `KIMI_UPGRADE_YES_MIN_VERSION`）的升级命令：跳过会假成功的
/// `kimi upgrade --yes`。包管理器认得的安装（npm / Volta / bun / Homebrew）走锚定的包管理器；
/// 先查它，因为 Volta 的 `bin/kimi[.exe]` shim 不解析到 `node_modules`，会被误认成原生
/// 布局、让 installer 覆盖 shim。其余原生安装重跑官方 installer。都认不出时返回 None，
/// 交回普通锚定。
fn kimi_legacy_update_command(bin_path: &str, real_target: &str) -> Option<String> {
    #[cfg(not(target_os = "windows"))]
    let package_command =
        package_manager_anchored_command_from_paths("kimi", bin_path, real_target);
    #[cfg(target_os = "windows")]
    let package_command = package_manager_anchored_command_from_paths("kimi", bin_path);
    package_command.or_else(|| {
        kimi_native_install_root(bin_path, real_target)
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

// Reference releases-v1 launcher emitted by the official installer, verified
// against the isolated Pi1.6.1 payload. Compare executable statements below;
// harmless comment/indent changes do not change the dispatch identity.
#[cfg(not(target_os = "windows"))]
const PI_RELEASE_SHELL_LAUNCHER: &str = r#"#!/bin/sh
case "$0" in
  */*) pi_launcher="$0" ;;
  *) pi_launcher=$(command -v "$0") || exit 127 ;;
esac
while [ -L "$pi_launcher" ]; do
  pi_link=$(readlink "$pi_launcher") || exit 1
  case "$pi_link" in
    /*) pi_launcher="$pi_link" ;;
    *) pi_launcher=${pi_launcher%/*}/$pi_link ;;
  esac
done
pi_bin_dir=${pi_launcher%/*}
pi_agent_dir=${pi_bin_dir%/*}
pi_current_file=$pi_agent_dir/install/current-version
if ! IFS= read -r pi_current_version < "$pi_current_file"; then
  printf 'Could not read managed Pi version from %s.\n' "$pi_current_file" >&2
  exit 1
fi
case "$pi_current_version" in
  ""|.|..|*[!0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz._+-]*)
    printf 'Managed Pi version file is invalid: %s\n' "$pi_current_file" >&2
    exit 1
    ;;
esac
pi_release_dir=$pi_agent_dir/install/releases/$pi_current_version
pi_release_bin=$pi_release_dir/node_modules/.bin/pi
if [ ! -x "$pi_release_bin" ]; then
  printf 'Managed Pi executable is missing: %s\n' "$pi_release_bin" >&2
  exit 1
fi
# Node.js installed by the Pi installer is not added to shell profiles, so put
# it on PATH for pi's shebang and for child processes: npm in pi update and
# commands run through pi's bash tool.
pi_node_bin=${XDG_DATA_HOME:-$HOME/.local/share}/pi-node/current/bin
if [ -x "$pi_node_bin/node" ]; then
  PATH=$pi_node_bin:$PATH
  export PATH
fi
PI_MANAGED_INSTALL_ROOT=$pi_agent_dir/install
export PI_MANAGED_INSTALL_ROOT
exec "$pi_release_bin" "$@"
"#;

/// Recognize both the original JS launcher and the current releases-v1 shell
/// launcher. A directory name alone does not establish installer ownership.
pub(super) fn is_pi_managed_install(entry: &str) -> bool {
    // Preserve the original lexical and canonical sidecar/receipt recognition
    // for JS launchers; only the shell layout must follow shell dispatch paths.
    let legacy = |path: &Path| {
        // A leftover JS sidecar must not bypass dispatch checks for the new
        // shell launcher after an in-place upgrade.
        if pi_install_text(path, 16 * 1024).is_some_and(|text| {
            text.lines().any(|line| {
                line.trim_matches([' ', '\t'])
                    == "pi_current_file=$pi_agent_dir/install/current-version"
            })
        }) {
            return false;
        }
        path.parent()
            .filter(|bin| bin.join("pi-launcher.js").is_file())
            .and_then(Path::parent)
            .and_then(pi_managed_receipt)
            .is_some()
    };
    if legacy(Path::new(entry)) || std::fs::canonicalize(entry).is_ok_and(|path| legacy(&path)) {
        return true;
    }
    #[cfg(not(target_os = "windows"))]
    let entry = {
        // The shell resolves links on the launcher itself, but preserves directory
        // aliases. Match that dispatch path rather than canonicalizing parents.
        let mut path = PathBuf::from(entry);
        if !path.is_absolute() {
            return false;
        }
        for depth in 0..=32 {
            let Ok(metadata) = std::fs::symlink_metadata(&path) else {
                return false;
            };
            if !metadata.file_type().is_symlink() {
                break;
            }
            if depth == 32 {
                return false;
            }
            let Ok(link) = std::fs::read_link(&path) else {
                return false;
            };
            path = if link.is_absolute() {
                link
            } else {
                path.parent().unwrap_or_else(|| Path::new("/")).join(link)
            };
        }
        path
    };
    #[cfg(target_os = "windows")]
    let entry = PathBuf::from(entry);
    let Some(bin_dir) = entry.parent() else {
        return false;
    };
    let Some(agent_dir) = bin_dir.parent() else {
        return false;
    };
    #[cfg(not(target_os = "windows"))]
    let marker = agent_dir.join("install/managed-install.json");
    let Some(receipt) = pi_managed_receipt(agent_dir) else {
        return false;
    };
    #[cfg(target_os = "windows")]
    {
        drop(receipt);
        false
    }
    #[cfg(not(target_os = "windows"))]
    {
        let verify = || -> Option<()> {
            if receipt.get("schemaVersion")?.as_u64()? != 1
                || receipt.get("layout")?.as_str()? != "releases-v1"
            {
                return None;
            }
            use std::os::unix::fs::PermissionsExt;
            let entry_metadata = std::fs::metadata(&entry).ok()?;
            if !entry_metadata.is_file() || entry_metadata.permissions().mode() & 0o111 == 0 {
                return None;
            }
            let launcher = pi_install_text(&entry, 16 * 1024)?;
            let statements = launcher
                .split('\n')
                .map(|line| line.trim_matches([' ', '\t']))
                .filter(|line| !line.is_empty() && !line.starts_with('#'));
            let reference = PI_RELEASE_SHELL_LAUNCHER
                .split('\n')
                .map(|line| line.trim_matches([' ', '\t']))
                .filter(|line| !line.is_empty() && !line.starts_with('#'));
            if !launcher.starts_with("#!/bin/sh\n") || !statements.eq(reference) {
                return None;
            }
            let agent_root = std::fs::canonicalize(agent_dir).ok()?;
            let managed_root = std::fs::canonicalize(agent_dir.join("install")).ok()?;
            let releases_root = std::fs::canonicalize(agent_dir.join("install/releases")).ok()?;
            let marker = std::fs::canonicalize(marker).ok()?;
            let current = std::fs::canonicalize(agent_dir.join("install/current-version")).ok()?;
            for (child, parent) in [
                (&managed_root, &agent_root),
                (&releases_root, &managed_root),
                (&marker, &managed_root),
                (&current, &managed_root),
            ] {
                if child == parent || !child.starts_with(parent) {
                    return None;
                }
            }
            let version = pi_install_current_version(&current)?;
            if version.is_empty()
                || matches!(version.as_str(), "." | "..")
                || !version
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"._+-".contains(&b))
            {
                return None;
            }
            let release = agent_dir.join("install/releases").join(&version);
            let release_root = std::fs::canonicalize(&release).ok()?;
            let package = tool_spec("pi").npm_package?;
            let package_dir = release.join("node_modules").join(package);
            let owner = std::fs::canonicalize(&package_dir).ok()?;
            let manifest_path = std::fs::canonicalize(package_dir.join("package.json")).ok()?;
            let bin_root = std::fs::canonicalize(release.join("node_modules/.bin")).ok()?;
            for (child, parent) in [
                (&release_root, &releases_root),
                (&owner, &release_root),
                (&manifest_path, &owner),
                (&bin_root, &release_root),
            ] {
                if child == parent || !child.starts_with(parent) {
                    return None;
                }
            }
            let manifest: serde_json::Value =
                serde_json::from_str(&pi_install_text(&manifest_path, 128 * 1024)?).ok()?;
            if manifest.get("name")?.as_str()? != package
                || manifest.get("version")?.as_str()? != version
            {
                return None;
            }
            let target = std::fs::canonicalize(release.join("node_modules/.bin/pi")).ok()?;
            let metadata = std::fs::metadata(&target).ok()?;
            if !metadata.is_file()
                || metadata.permissions().mode() & 0o111 == 0
                || !target.starts_with(owner)
            {
                return None;
            }
            Some(())
        };
        verify().is_some()
    }
}

#[cfg(not(target_os = "windows"))]
fn pi_install_current_version(path: &Path) -> Option<String> {
    use std::io::{BufRead, Read};
    if !std::fs::metadata(path).is_ok_and(|meta| meta.is_file()) {
        return None;
    }
    let file = std::fs::File::open(path).ok()?;
    let mut line = Vec::new();
    std::io::BufReader::with_capacity(256, file.take(257))
        .read_until(b'\n', &mut line)
        .ok()?;
    if line.len() > 256 || line.pop()? != b'\n' {
        return None;
    }
    String::from_utf8(line).ok()
}

fn pi_managed_receipt(agent_dir: &Path) -> Option<serde_json::Value> {
    let text = pi_install_text(&agent_dir.join("install/managed-install.json"), 128 * 1024)?;
    let receipt: serde_json::Value =
        serde_json::from_str(text.strip_prefix('\u{feff}').unwrap_or(&text)).ok()?;
    (receipt.get("kind").and_then(serde_json::Value::as_str) == Some("pi-managed-install"))
        .then_some(receipt)
}

fn pi_install_text(path: &Path, limit: u64) -> Option<String> {
    use std::io::Read;
    if !std::fs::metadata(path).is_ok_and(|meta| meta.is_file() && meta.len() <= limit) {
        return None;
    }
    let mut text = String::new();
    std::fs::File::open(path)
        .ok()?
        .take(limit + 1)
        .read_to_string(&mut text)
        .ok()?;
    (text.len() as u64 <= limit).then_some(text)
}

/// 路径只包含 POSIX shell 安全字符白名单时保持裸路径（命令展示更干净），
/// 只要出现空串或白名单外的任何字符（空格、`(`、`)`、`$`、`` ` ``、`'`、`"`、`;`、`&`、
/// `~`、非 ASCII 字符等）就用 `shell_single_quote` 包裹，防止在 `sh -c`/`bash -c` 中断裂或展开。
/// claude / brew / volta / bun / pnpm / npm 锚定分支共用,避免引用判定漂移。
#[cfg(any(not(target_os = "windows"), test))]
fn is_safe_unquoted_posix_path(p: &str) -> bool {
    !p.is_empty()
        && p.bytes().all(|b| {
            b.is_ascii_alphanumeric() || matches!(b, b'/' | b'.' | b'_' | b'-' | b'+' | b'@')
        })
}

#[cfg(any(not(target_os = "windows"), test))]
pub(super) fn quote_path_if_spaced(p: &str) -> String {
    if is_safe_unquoted_posix_path(p) {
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
/// 镜像 POSIX `quote_path_if_spaced` 的"轻量条件包装"语义:不含任何特殊字符就保持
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

/// `bin_path` 是不是一个 scoop shim：scoop 只给 exe 目标写 `<shims>/<name>.shim`，
/// 读它解析出 app 名。`.shim` 缺失（npm 全局包的 `.cmd`、scoop 自带 node 里的
/// `apps/nodejs24/current/bin/*`）或解析不出 `apps/<app>/current` 就返回 None，让上层
/// 保持既有的 npm / unmanaged 判定（#7650 不倒退）。
#[cfg(target_os = "windows")]
pub(super) fn scoop_shim_app(bin_path: &str) -> Option<String> {
    let stem = std::path::Path::new(bin_path)
        .file_stem()?
        .to_string_lossy()
        .to_ascii_lowercase();
    let shim = sibling_bin_with_ext(bin_path, &stem, &["shim"])?;
    scoop_app_from_shim_text(&std::fs::read_to_string(shim).ok()?)
}

/// scoop app 名白名单 `[A-Za-z0-9._-]+`（再挡掉含 `..` 的名字）。
///
/// `app` 是从 `.shim` 文本里解析出来的、要原样拼进 batch 命令行的参数，而 `.shim`
/// 在用户可写的目录里。scoop 自己的 app 名来自 manifest / bucket 文件名，只会是这套
/// 字符；空格、`&`、`;`、`$`、引号、中文之类出现即说明这份 `.shim` 不是 scoop 写的。
/// 另外挡住 `..`（路径逆推）与开头的 `-`（会被 scoop 当成 flag）。
#[cfg(any(target_os = "windows", test))]
pub(super) fn is_scoop_app_name(app: &str) -> bool {
    !app.is_empty()
        && !app.contains("..")
        && !app.starts_with('-')
        && app
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
}

/// 把 Windows 目录路径归一成可比较形式：去引号 / 空白、分隔符统一成 `/`、
/// 去尾部 `/`、小写。scoop 的根目录在 env、`.shim` 真身、用户手写配置里三种写法
/// 都可能出现（`C:\ProgramData\scoop` / `c:/programdata/Scoop/`）。
#[cfg(any(target_os = "windows", test))]
fn normalize_dir(path: &str) -> String {
    path.trim()
        .trim_matches('"')
        .replace('\\', "/")
        .trim_end_matches('/')
        .to_ascii_lowercase()
}

/// `.shim` 所在的 `shims` 目录的父目录（= shim 的 scoop root）是不是全局根。
///
/// `scoop install -g` 落在全局 root（`SCOOP_GLOBAL`，没设就是 `%ProgramData%\scoop`），
/// 而 `scoop update <app>` 默认只查用户本地 root —— 全局装的 app 会被报「not
/// installed」，得显式 `-g` 才按 `<global_root>\apps` 找。这是 scoop 自己的布局约定：
/// `<root>\shims\<app>.shim`，所以比的是 `.shim` 的 root，不是 app 名。
///
/// 纯字符串、不碰 fs / process env（两个 env 值由调用方给）：全平台可单测。
///
/// 已知缺口：scoop 自己的优先级是 `SCOOP_GLOBAL` → config 里的 `GLOBAL_PATH` →
/// `%ProgramData%\scoop`（`lib/core.ps1`），这里没读 scoop 的 config.json——要把
/// 那种自定义全局根的安装也带上 `-g`，得再加一份 config 读取。
#[cfg(any(target_os = "windows", test))]
pub(super) fn scoop_shims_is_global(
    shims_dir: &str,
    scoop_global: Option<&str>,
    program_data: Option<&str>,
) -> bool {
    let global_root = match scoop_global.map(str::trim).filter(|root| !root.is_empty()) {
        Some(explicit) => explicit.to_string(),
        None => {
            // `ProgramData` 是系统级 env，正常必在；缺失时按 Windows 默认位置兜一次，
            // 否则全局安装会漏掉 `-g`（就是本函数要修的那个 bug）。
            let base = program_data
                .map(str::trim)
                .filter(|base| !base.is_empty())
                .unwrap_or(r"C:\ProgramData");
            format!("{}\\scoop", base.trim_end_matches(['\\', '/']))
        }
    };
    // 先归一再去一层：尾部 `/` 会让 `parent_dir` 只啃掉那一层（`...\shims\` → `...\shims`）
    parent_dir(&normalize_dir(shims_dir)) == normalize_dir(&global_root)
}

/// shim 的 scoop root 是否全局根：env 在这里读一次，判定交给
/// `scoop_shims_is_global`（scoop 的约定：`SCOOP_GLOBAL` 一旦设置就顶替
/// `%ProgramData%\scoop`）。
#[cfg(target_os = "windows")]
fn scoop_shim_root_is_global(bin_path: &str) -> bool {
    let scoop_global = env_dir("SCOOP_GLOBAL");
    let program_data = env_dir("ProgramData");
    scoop_shims_is_global(
        &parent_dir(bin_path),
        scoop_global.as_deref(),
        program_data.as_deref(),
    )
}

/// 读一个目录类 env 变量（缺失 / 非 UTF-8 都当成没设）。
#[cfg(target_os = "windows")]
fn env_dir(key: &str) -> Option<String> {
    std::env::var_os(key).map(|value| value.to_string_lossy().into_owned())
}

/// 本地 root 里的 scoop 启动脚本：`<local_root>\shims\scoop.cmd`。
///
/// scoop 只把 `scoop.cmd` / `scoop.ps1` 写进**本地** root 的 shims；全局 root 的
/// shims 里只有各 app 自己的 shim（`%ProgramData%\scoop\shims\claude.exe`），旁边
/// 没有 scoop 本体。所以全局安装的升级命令不能像本地安装那样从 shim 同目录推导，
/// 得回头去本地 root 找 launcher。
///
/// 本地 root 按 scoop 自己的约定（`lib/core.ps1` 的 `$SCOOP_SHIMS_DIR =
/// "$SCOOP_DIR\shims"`）：`SCOOP` 一旦设置就顶替 `%USERPROFILE%\scoop`；设了却
/// 不含 `scoop.cmd` 时返回 None，不回落到 USERPROFILE——那多半是坏安装，交给
/// 上层给 unmanaged 提示。env 值由调用方给，纯字符串 + 一次 is_file，可单测。
///
/// 只有 Windows 的 `scoop_update_command` 调它（单测在 `mod windows` 里），所以
/// cfg 跟调用方对齐：带 `test` 会让 Linux 的 test 构建编出未使用函数，`-D warnings` 报
/// dead_code。
#[cfg(target_os = "windows")]
fn scoop_cmd_from_local_root(scoop: Option<&str>, user_profile: Option<&str>) -> Option<String> {
    let root = match scoop.map(str::trim).filter(|root| !root.is_empty()) {
        Some(explicit) => explicit.trim_end_matches(['\\', '/']).to_string(),
        None => {
            let home = user_profile
                .map(str::trim)
                .filter(|home| !home.is_empty())?;
            format!("{}\\scoop", home.trim_end_matches(['\\', '/']))
        }
    };
    let launcher = format!("{root}\\shims\\scoop.cmd");
    std::path::Path::new(&launcher)
        .is_file()
        .then_some(launcher)
}

/// scoop 渠道的升级命令：`<shims>/scoop.cmd update [-g] <app>`。用绝对路径而非裸
/// `scoop`——GUI 进程的 PATH 由 SCM / explorer 给，不保证含 scoop shims。`scoop.cmd`
/// 不在（自定义 root 没装 scoop 本体等）时返回 None，由上层给出 unmanaged 提示，
/// 绝不回 npm。
///
/// `global` = shim 的 scoop root 是不是全局根（`scoop_shim_root_is_global`）：全局
/// 安装必须带 `-g`，否则 scoop 只在用户本地 root 里找，误报「app 未安装」。launcher
/// 也跟着换源：本地安装与 scoop 本体同在 `<root>\shims`，同目录推导；全局安装的
/// 全局 shims 里没有 scoop 本体，得去本地 root 找（`scoop_cmd_from_local_root`），
/// 否则这里会白返回 None，`-g` 那条分支等于白修。
///
/// `app` 来自 `.shim` 文本、会原样拼进命令行，先过 `is_scoop_app_name` 白名单：
/// 不合法时按「认不出」返回 None → 上层 unmanaged 提示，既不拼命令也不回 npm。
#[cfg(target_os = "windows")]
pub(super) fn scoop_update_command(bin_path: &str, app: &str, global: bool) -> Option<String> {
    if !is_scoop_app_name(app) {
        return None;
    }
    let scoop = if global {
        scoop_cmd_from_local_root(
            env_dir("SCOOP").as_deref(),
            env_dir("USERPROFILE").as_deref(),
        )?
    } else {
        sibling_bin_with_ext(bin_path, "scoop", &["cmd", "exe"])?
    };
    let flag = if global { " -g" } else { "" };
    Some(format!(
        "{} update{flag} {app}",
        win_quote_path_for_batch(&scoop)
    ))
}

/// 当前进程拿的是不是**已启用**的 Administrators 组令牌（即 UAC 提升过）。
///
/// `CheckTokenMembership(NULL, <Administrators SID>)` 是 IsUserAnAdmin 官方文档推荐的
/// 替代写法：未提升的进程令牌里 Administrators 是 deny-only，这里返回 false——正好是
/// 「能不能写 `<global_root>\apps`」需要的那一问。探测失败一律按「没权限」处理：宁可拦
/// 一次并给出可复制的命令，也不要再回到「看起来成功」。
#[cfg(target_os = "windows")]
pub(super) fn process_elevated() -> bool {
    use windows_sys::Win32::Security::{
        CheckTokenMembership, CreateWellKnownSid, WinBuiltinAdministratorsSid,
        SECURITY_MAX_SID_SIZE,
    };

    // CreateWellKnownSid 直接写进栈上缓冲区，省掉 AllocateAndInitializeSid / FreeSid。
    let mut sid = [0u8; SECURITY_MAX_SID_SIZE as usize];
    let mut sid_len = SECURITY_MAX_SID_SIZE;
    let mut member = 0i32;
    unsafe {
        let sid_ptr = sid.as_mut_ptr().cast();
        if CreateWellKnownSid(
            WinBuiltinAdministratorsSid,
            std::ptr::null_mut(),
            sid_ptr,
            &mut sid_len,
        ) == 0
        {
            return false;
        }
        // NULL 令牌 = 调用线程的有效令牌。
        CheckTokenMembership(std::ptr::null_mut(), sid_ptr, &mut member) != 0 && member != 0
    }
}

/// 全局 scoop 升级的权限闸门（#10452 复核意见）：`global && !elevated` 时返回该给出的
/// 错误，调用方据此**不执行**命令；其余（本地安装 / 已提升 / 非 scoop）返回 None 照旧。
///
/// 为什么不看退出码：`scoop update -g` 缺权限时 `scoop-update.ps1` 打印
/// `You need admin rights to update global apps.` 再 `exit 1`，但正式版 scoop 的
/// `bin\scoop.ps1` 调用子命令后没把退出码传出去、`scoop.cmd` 最终返回 0——CC Switch 收到的
/// 是「成功」，前端只能报成「版本没变」。所以执行前自己查令牌。
///
/// `elevated` 由调用方注入（生产是 `process_elevated`，单测传固定闭包）：两条分支都能在
/// 没有管理员权限的机器上跑。
#[cfg(target_os = "windows")]
pub(super) fn scoop_global_update_denied(
    app: &str,
    global: bool,
    elevated: fn() -> bool,
) -> Option<String> {
    if !global || elevated() {
        return None;
    }
    Some(format!(
        "Global Scoop app {app} needs administrator rights. CC Switch is not elevated, so the \
         update was not run: Scoop prints \"You need admin rights to update global apps.\" and \
         exits 1, but scoop.cmd drops that exit code and returns 0, which would look like a \
         silent success. Run this in an elevated terminal: scoop update -g {app}"
    ))
}

/// 从一个 shim 路径推出 app 名与「是否全局安装」，再过 `scoop_global_update_denied`。
/// 认不出 scoop app（含 app 名不合白名单）时返回 None：那种情况上层本来就走 unmanaged
/// 提示，不在这里编错误文案。
#[cfg(target_os = "windows")]
pub(super) fn scoop_global_update_denied_for_path(
    bin_path: &str,
    elevated: fn() -> bool,
) -> Option<String> {
    let app = scoop_shim_app(bin_path).filter(|app| is_scoop_app_name(app))?;
    scoop_global_update_denied(&app, scoop_shim_root_is_global(bin_path), elevated)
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
        quote_path_if_spaced(&npm)
    ))
}

/// POSIX 官方自升级内部再调 npm 时，用环境变量放行该包的 postinstall 与 optional
/// dependency（含义同 `npm_install_extra_args`），只作用于紧随其后的那条命令。
fn npm_scripts_env_prefix(pkg: &str) -> String {
    format!("npm_config_allow_scripts={pkg} npm_config_ignore_scripts=false npm_config_include=optional ")
}

#[cfg(not(target_os = "windows"))]
fn anchored_official_update_command(tool: &str, bin_path: &str) -> Option<String> {
    tool_spec(tool).official_update_args.map(|args| {
        let executable = if tool == "pi" {
            shell_single_quote(bin_path)
        } else {
            quote_path_if_spaced(bin_path)
        };
        format!("{executable} {args}")
    })
}

#[cfg(target_os = "windows")]
fn anchored_official_update_command(tool: &str, bin_path: &str) -> Option<String> {
    tool_spec(tool)
        .official_update_args
        .map(|args| format!("{} {args}", win_quote_path_for_batch(bin_path)))
}

#[cfg(not(target_os = "windows"))]
fn selected_official_update_command(tool: &str, launcher: &Path) -> Option<String> {
    let args = tool_spec(tool).official_update_args?;
    Some(format!("{} {args}", shell_single_quote(launcher.to_str()?)))
}

#[cfg(target_os = "windows")]
fn selected_official_update_command(tool: &str, launcher: &Path) -> Option<String> {
    let args = tool_spec(tool).official_update_args?;
    let compatible = windows_shell_compatible_path(launcher);
    Some(format!(
        "{} {args}",
        win_quote_path_for_batch(compatible.to_str()?)
    ))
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
    // brew formula / cask（real 在 Cellar 或 Caskroom）→ 不归 npm 管，交回 anchored 走 brew upgrade。
    // 官方独立安装同理：`CODEX_INSTALL_DIR` 可以指到 Homebrew / nvm 的 bin 目录，入口来源
    // 会被判成 homebrew / nvm，但真身在 standalone 发布包里，交回 anchored 重跑 installer。
    if is_brew_managed_path(real) || codex_standalone_install(bin_path, real).is_some() {
        return None;
    }
    // 只认会落到 sibling npm 的 node 管理器来源；volta/bun/system/未知交回 anchored。
    if !matches!(
        infer_install_source(Path::new(bin_path)),
        "nvm" | "fnm" | "mise" | "homebrew"
    ) {
        return None;
    }
    let pkg = "@openai/codex";
    let uninstall = anchored_npm_command(bin_path, &format!("uninstall -g {pkg}"))?;
    let install = anchored_npm_command(bin_path, &format!("i -g {pkg}@latest"))?;
    Some(format!("{uninstall} || true; {install}"))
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
            quote_path_if_spaced(&brew)
        ));
    }
    if let Some(formula) = brew_formula_from_path(real_target) {
        let brew = sibling_bin(bin_path, "brew")?;
        return Some(format!("{} upgrade {formula}", quote_path_if_spaced(&brew)));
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
            return Some(format!("{} install {pkg}", quote_path_if_spaced(&volta)));
        }
        "bun" => {
            let bun = sibling_bin(bin_path, "bun")?;
            return Some(format!(
                "{} add -g {pkg}@latest",
                quote_path_if_spaced(&bun)
            ));
        }
        // 自带同级 npm 的 node 管理器：落到下面锚定到那处的 npm。
        "nvm" | "fnm" | "mise" | "homebrew" => {}
        "pnpm" => {
            let pnpm = sibling_bin(bin_path, "pnpm")?;
            return Some(format!(
                "{} add -g {pkg}@latest",
                quote_path_if_spaced(&pnpm)
            ));
        }
        // system / 未知来源通常没有同级 npm，不能拼 `<dir>/npm`。若工具有官方
        // self-update，上层会直接锚到 CLI 自身；否则返回 None 走静态兜底。
        _ => return None,
    }
    anchored_npm_command(bin_path, &format!("i -g {pkg}@latest{install_args}"))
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
fn step_binary_install_dir(bin_path: &str, real_target: &str) -> Option<String> {
    let real = match real_target.strip_prefix(r"\\?\UNC\") {
        Some(unc) => format!(r"\\{unc}"),
        None => real_target
            .strip_prefix(r"\\?\")
            .unwrap_or(real_target)
            .to_string(),
    };
    let dir = parent_dir(&real);
    let dir = if dir.is_empty() {
        parent_dir(bin_path)
    } else {
        dir
    };
    (!dir.is_empty()).then_some(dir)
}

fn step_custom_install_dir(bin_path: &str, real_target: &str) -> Option<String> {
    let dir = step_binary_install_dir(bin_path, real_target)?;
    let norm = dir.replace('\\', "/").to_ascii_lowercase();
    (!(norm.ends_with("/.stepcode/bin") || norm == ".stepcode/bin")).then_some(dir)
}

fn step_anchored_update_command_with_dir(
    bin_path: &str,
    install_dir: Option<&str>,
) -> Option<String> {
    let update = anchored_official_update_command("step", bin_path)?;
    let Some(custom_dir) = install_dir.filter(|dir| !dir.is_empty()) else {
        return Some(update);
    };
    #[cfg(target_os = "windows")]
    {
        let script = format!(
            "$env:STEP_INSTALL_DIR = '{}'; & '{}' update; exit $LASTEXITCODE",
            custom_dir.replace('\'', "''"),
            bin_path.replace('\'', "''")
        );
        Some(format!(
            "powershell -NoProfile -ExecutionPolicy Bypass -EncodedCommand {}",
            powershell_encoded_command(&script)
        ))
    }
    #[cfg(not(target_os = "windows"))]
    Some(format!(
        "STEP_INSTALL_DIR={} {update}",
        shell_single_quote(custom_dir)
    ))
}

#[cfg(not(target_os = "windows"))]
pub(super) fn anchored_command_from_paths(
    tool: &str,
    bin_path: &str,
    real_target: &str,
) -> Option<String> {
    let real_lower = real_target.to_ascii_lowercase();

    if tool == "omp" && is_omp_standalone_install(Path::new(bin_path), Path::new(real_target)) {
        return omp_native_update_command(bin_path, &crate::config::get_home_dir());
    }

    // Antigravity 原生二进制自升级（Homebrew cask 也标了 auto_updates，`brew upgrade` 默认跳过它）。
    if tool == "hermes" || tool == "agy" {
        return anchored_official_update_command(tool, bin_path);
    }
    if tool == "step" {
        return step_anchored_update_command_with_dir(
            bin_path,
            step_custom_install_dir(bin_path, real_target).as_deref(),
        );
    }
    // Qoder 原生安装（不在 node_modules 里）用 CLI 自己的 update；npm 安装照常锚定到那处 npm
    if matches!(tool, "qoder" | "qodercn")
        && !is_brew_managed_path(real_target)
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
    let package_command = package_manager_anchored_command_from_paths(tool, bin_path, real_target);
    if is_brew_managed_path(real_target) {
        return package_command;
    }
    let skip_official_claude_update = tool == "claude"
        && (matches!(infer_install_source(Path::new(bin_path)), "pnpm" | "bun")
            || alternate_global_manifest(tool, Path::new(bin_path), Path::new(real_target))
                .is_some_and(|(source, _)| matches!(source, "pnpm" | "bun")));
    if !skip_official_claude_update && prefers_official_update(tool, LifecycleCommandShell::Posix) {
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
fn package_manager_anchored_command_from_paths(tool: &str, bin_path: &str) -> Option<String> {
    // kimi 旧版本的 `kimi_legacy_update_command` 绕过 `anchored_command_from_paths` 直接
    // 调本函数，所以 scoop 分支在这里也要认一次（上层已短路，重复调用只是两次 is_file）。
    if let Some(app) = scoop_shim_app(bin_path) {
        return scoop_update_command(bin_path, &app, scoop_shim_root_is_global(bin_path));
    }
    // omp 的 npm 包只能由 bun 运行，这里的 npm / Volta / pnpm 都装不出能跑的 omp。
    if tool == "omp" {
        return None;
    }
    let NpmPackage {
        name: pkg,
        install_args,
    } = npm_package_for_install(tool, bin_path, bin_path)?;

    match infer_install_source(Path::new(bin_path)) {
        "volta" => {
            let volta = sibling_bin_with_ext(bin_path, "volta", &["exe", "cmd"])?;
            Some(format!(
                "{} install {pkg}",
                win_quote_path_for_batch(&volta)
            ))
        }
        "pnpm" => {
            let pnpm = sibling_bin_with_ext(bin_path, "pnpm", &["cmd", "exe"])?;
            Some(format!(
                "{} add -g {pkg}@latest",
                win_quote_path_for_batch(&pnpm)
            ))
        }
        // 兜底 = npm 类:Scoop / Chocolatey / winget / nvm-windows / MS Store nodejs /
        // system / 任何识别不到专属来源的 → sibling npm.cmd。
        _ => {
            let npm = sibling_bin_with_ext(bin_path, "npm", &["cmd", "exe"])?;
            Some(format!(
                "{} i -g {pkg}@latest{install_args}",
                win_quote_path_for_batch(&npm),
            ))
        }
    }
}

/// Windows 版锚定命令生成。对平台确认可静默运行的工具优先使用官方 CLI 自升级；
/// 对 npm/Volta/pnpm 这类可确认写回位置的安装，再接一个包管理器 fallback。不存在 brew/bun/claude-native
/// (Windows 没 Homebrew、Bun for Windows 仍 preview；Grok native 使用 PowerShell installer)。
/// Scoop/Chocolatey/winget/nvm-windows/MS Store node 都归 npm 类——它们都只是"如何装
/// node"的不同入口,全局包真正的 idiom 仍是 sibling `npm.cmd`。
///
/// **与 POSIX 版的语义差异**:POSIX 版是纯函数(不碰 fs),Windows 版通过
/// `sibling_bin_with_ext` 读 fs 来探明扩展名(`.cmd` vs `.exe`)——Node installer
/// 装 `.cmd`、Volta 装 `.exe`,纯字符串拼接无法消歧。这一平台差异**被刻意保留**:
/// 测试用 tempdir 隔离 fs,生产侧 TOCTOU 是 by design(见 `sibling_bin_with_ext` doc)。
///
/// `real_target` 维持与 POSIX 版的签名对称，并辅助识别 Grok native。若未来加 Scoop
/// persist 锚定(scoop 装的工具真身在 `<scoop_root>/persist/<app>/...`),也从这里取真身。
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
/// ③ 其余 npm 工具 → sibling `npm.cmd`/`.exe` i -g <pkg>@latest。
///
/// 包管理器 fallback 的 sibling 探测都通过 `sibling_bin_with_ext`(碰 fs):该处无候选
/// 扩展名存在时,支持官方自升级的工具仍返回 `<bin_path> update/upgrade`,其余工具
/// 才返 None 让上游兜回静态命令、`anchored=false`。
#[cfg(target_os = "windows")]
pub(super) fn anchored_command_from_paths(
    tool: &str,
    bin_path: &str,
    real_target: &str,
) -> Option<String> {
    // ① Scoop 拥有该安装时优先级最高（#9789）：`<shims>/<name>.exe` + 同名 `.shim` 说明它
    //    是 scoop app，只跑 `scoop update <app>`。既不让工具自更新（claude / omp 的
    //    `update` 本质是 npm i -g），也不落到 sibling npm 另装一份（#7650）。
    //    `.shim` 认出来但 `scoop.cmd` 不在 → None → 上层走 Unmanaged 提示，仍不回 npm。
    //    全局安装（shim 的 root = 全局 root）额外带 `-g`，否则 scoop 只查本地 root
    //    误报「未安装」；app 名不过白名单同样 None → Unmanaged（不拼命令、不回 npm）。
    if let Some(app) = scoop_shim_app(bin_path) {
        return scoop_update_command(bin_path, &app, scoop_shim_root_is_global(bin_path));
    }
    if tool == "omp" && is_omp_standalone_install(Path::new(bin_path), Path::new(real_target)) {
        return omp_native_update_command(bin_path, &crate::config::get_home_dir());
    }
    // Antigravity 原生二进制自升级（Homebrew cask 也标了 auto_updates，`brew upgrade` 默认跳过它）。
    if tool == "hermes" || tool == "agy" {
        return anchored_official_update_command(tool, bin_path);
    }
    if tool == "step" {
        return step_anchored_update_command_with_dir(
            bin_path,
            step_custom_install_dir(bin_path, real_target).as_deref(),
        );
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
    let package_command = package_manager_anchored_command_from_paths(tool, bin_path);
    let skip_official_claude_update = tool == "claude"
        && (matches!(infer_install_source(Path::new(bin_path)), "pnpm" | "bun")
            || alternate_global_manifest(tool, Path::new(bin_path), Path::new(real_target))
                .is_some_and(|(source, _)| matches!(source, "pnpm" | "bun")));
    if !skip_official_claude_update
        && prefers_official_update(tool, LifecycleCommandShell::WindowsBatch)
    {
        let update = anchored_official_update_command(tool, bin_path)?;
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
fn step_anchored_command_for_installs(
    installs: &[ToolInstallation],
    env_dir: Option<&std::ffi::OsStr>,
) -> Option<String> {
    let eligible: Vec<&ToolInstallation> = installs
        .iter()
        .filter(|inst| inst.runnable && inst.version.as_deref().and_then(parse_semver).is_some())
        .collect();
    let env_path = env_dir.filter(|v| !v.is_empty()).map(PathBuf::from);
    let inst = env_path
        .as_deref()
        .and_then(|dir| {
            let target = std::fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
            eligible.iter().copied().find(|i| {
                [i.real.as_path(), Path::new(&i.path)]
                    .into_iter()
                    .filter_map(Path::parent)
                    .any(|p| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf()) == target)
            })
        })
        .or_else(|| eligible.iter().copied().find(|i| i.is_path_default))
        .or_else(|| (eligible.len() == 1).then(|| eligible[0]))?;
    let real = inst.real.to_string_lossy();
    let install_dir = step_custom_install_dir(&inst.path, &real)
        .or_else(|| env_path.and_then(|_| step_binary_install_dir(&inst.path, &real)));
    step_anchored_update_command_with_dir(&inst.path, install_dir.as_deref())
}

pub(super) fn installs_anchored_command(
    tool: &str,
    installs: &[ToolInstallation],
) -> Option<String> {
    if tool == "step" {
        return step_anchored_command_for_installs(
            installs,
            std::env::var_os("STEP_INSTALL_DIR").as_deref(),
        );
    }
    let inst = default_install(installs)?;
    // The managed Pi launcher supplies its own release root and Node runtime.
    // A global npm fallback would install a second copy instead of updating it.
    if tool == "pi" {
        return plan_selected_tool_update(tool, inst).map(|plan| plan.command);
    }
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
    // 版本号来自 `--version` 探测，所以放在这里而不是纯路径的 `anchored_command_from_paths`。
    if tool == "kimi" && kimi_upgrade_ignores_yes(inst.version.as_deref()) {
        if let Some(cmd) = kimi_legacy_update_command(&inst.path, &real) {
            return Some(cmd);
        }
    }
    anchored_command_from_paths(tool, &inst.path, &real)
}

pub(super) fn npm_prerelease_requires_manual_update(
    tool: &str,
    launcher: &Path,
    real: &Path,
    version: Option<&str>,
) -> bool {
    global_node_package_manifest(tool, launcher, real).is_some_and(|manifest| {
        version
            .or_else(|| manifest.get("version").and_then(serde_json::Value::as_str))
            .is_some_and(tool_version::version_is_prerelease)
    })
}

/// A prerelease copy updated to an exact prerelease version stays on a
/// prerelease channel. Packages such as DeepSeek Harness publish only release
/// candidates, so `latest` itself is a prerelease and refusing every update
/// would leave them without one.
pub(super) fn pinned_prerelease_update(local: Option<&str>, target: Option<&str>) -> bool {
    local.is_some_and(tool_version::version_is_prerelease)
        && target.is_some_and(tool_version::version_is_prerelease)
}

/// Shared eligibility for default and explicitly selected installation updates.
fn installation_update_is_manual(
    tool: &str,
    install: &ToolInstallation,
    target_version: Option<&str>,
) -> bool {
    (tool == "opencode" && install.source == "desktop")
        || desktop_managed_codex_cli(tool, &install.real)
        || desktop_managed_agy_cli(tool, Path::new(&install.path), &install.real)
        || desktop_managed_opencode_cli(tool, Path::new(&install.path), &install.real)
        || (npm_prerelease_requires_manual_update(
            tool,
            Path::new(&install.path),
            &install.real,
            install.version.as_deref(),
        ) && !pinned_prerelease_update(install.version.as_deref(), target_version))
        || (tool == "opencode"
            && tool_version::npm_package_for_version(tool, install.version.as_deref())
                == Some(OPENCODE_V2_NPM_PACKAGE)
            && opencode_update_is_manual(
                std::env::consts::OS,
                Some((Path::new(&install.path), &install.real)),
            ))
        || is_local_node_modules_bin(tool, Path::new(&install.path), &install.real)
}

/// Build a preview only when the updater and its installation root are known.
pub(super) fn plan_selected_tool_update(
    tool: &str,
    install: &ToolInstallation,
) -> Option<ToolUpdatePlan> {
    plan_selected_tool_update_for_version(tool, install, None)
}

pub(super) fn plan_selected_tool_update_for_version(
    tool: &str,
    install: &ToolInstallation,
    target_version: Option<&str>,
) -> Option<ToolUpdatePlan> {
    if let Some(target) = target_version {
        if tool_version::parse_semver(target).is_none()
            || !target
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '+'))
        {
            return None;
        }
    }
    #[cfg(target_os = "windows")]
    if wsl_distro_for_tool(tool).is_some() {
        return None;
    }
    if installation_update_is_manual(tool, install, target_version)
        || is_unmanaged_external_source(&install.source)
        || is_standalone_mise_install(
            tool,
            Path::new(&install.path),
            &install.real,
            &install.source,
        )
    {
        return None;
    }
    let launcher = Path::new(&install.path);
    let repair_codex = tool == "codex" && !install.runnable && install.exited_with_error;
    let (source, command) = if tool == "step" {
        (
            "curl",
            installs_anchored_command(tool, std::slice::from_ref(install))?,
        )
    } else if let Some(manager) = verified_volta_manager(launcher) {
        // Volta always installs @latest and cannot honor a pinned prerelease.
        if pinned_prerelease_update(install.version.as_deref(), target_version) {
            return None;
        }
        (
            "volta",
            volta_owned_update_command(tool, &manager, install.version.as_deref())?,
        )
    } else {
        selected_tool_update_command(
            tool,
            launcher,
            &install.real,
            repair_codex,
            target_version,
            install.version.as_deref(),
        )?
    };
    Some(ToolUpdatePlan {
        tool: tool.to_string(),
        path: install.path.clone(),
        real_path: install.real.to_str()?.to_owned(),
        version: install.version.clone(),
        target_version: target_version.map(str::to_owned),
        source: source.to_owned(),
        command,
    })
}

pub(super) fn selected_tool_update_command(
    tool: &str,
    launcher: &Path,
    real: &Path,
    repair_codex: bool,
    target_version: Option<&str>,
    local_version: Option<&str>,
) -> Option<(&'static str, String)> {
    #[cfg(target_os = "windows")]
    if let Some(app) = scoop_shim_app(launcher.to_str()?) {
        let launcher = launcher.to_str()?;
        return Some((
            "scoop",
            scoop_update_command(launcher, &app, scoop_shim_root_is_global(launcher))?,
        ));
    }
    #[cfg(not(target_os = "windows"))]
    {
        if is_brew_managed_path(real.to_str()?) {
            let install = homebrew_installation(real)?;

            return Some((
                "homebrew",
                format!(
                    "{} upgrade --{}{} {}",
                    shell_single_quote(install.brew.to_str()?),
                    install.kind,
                    if tool == "agy" && install.kind == "cask" && install.token == "antigravity-cli"
                    {
                        " --greedy"
                    } else {
                        ""
                    },
                    shell_single_quote(&install.token),
                ),
            ));
        }
    }

    if tool == "omp" && is_omp_standalone_install(launcher, real) {
        return Some((
            "curl",
            omp_native_update_command(launcher.to_str()?, &crate::config::get_home_dir())?,
        ));
    }

    if tool == "pi" && is_pi_managed_install(launcher.to_str()?) {
        return Some(("curl", selected_official_update_command(tool, launcher)?));
    }

    if tool == "codex" {
        if let Some(install) = codex_standalone_install(launcher.to_str()?, real.to_str()?) {
            return Some(("curl", codex_installer_update_command(&install)));
        }
    }

    #[cfg(not(target_os = "windows"))]
    if is_standard_curl_install(tool, real) {
        let args = match tool {
            "claude" => "update",
            "opencode" => "upgrade --method curl",
            _ => return None,
        };
        return Some((
            "curl",
            format!("{} {args}", shell_single_quote(launcher.to_str()?)),
        ));
    }

    #[cfg(target_os = "windows")]
    if tool == "claude" && is_standard_curl_install(tool, real) {
        return Some((
            "powershell",
            selected_official_update_command(tool, launcher)?,
        ));
    }

    let script_source = if cfg!(target_os = "windows") {
        "powershell"
    } else {
        "curl"
    };

    if tool == "grok" && is_grok_native_install(launcher.to_str()?, real.to_str()?) {
        #[cfg(not(target_os = "windows"))]
        let command = grok_native_update_command(format!(
            "{}{}",
            npm_scripts_env_prefix("@xai-official/grok"),
            selected_official_update_command(tool, launcher)?,
        ));
        #[cfg(target_os = "windows")]
        let command = grok_native_update_command(selected_official_update_command(tool, launcher)?);
        return Some((script_source, command));
    }

    if tool == "mcode" {
        let launcher_str = launcher.to_str()?;
        let real_str = real.to_str()?;
        if let Some(root) = [launcher_str, real_str]
            .into_iter()
            .find_map(|entry| mcode_receipt_install_root(entry, McodeLayout::NATIVE))
            .or_else(|| mcode_script_install_root(launcher_str, real_str, McodeLayout::NATIVE))
        {
            #[cfg(target_os = "windows")]
            let root = windows_shell_compatible_path(Path::new(&root))
                .to_string_lossy()
                .into_owned();
            return Some((script_source, mcode_installer_update_command(&root)));
        }
    }

    if tool == "hermes" && additional_script_install(tool, launcher, real) {
        return Some((
            script_source,
            selected_official_update_command(tool, launcher)?,
        ));
    }

    if tool == "agy" && additional_script_install(tool, launcher, real) {
        return Some((
            script_source,
            selected_official_update_command(tool, launcher)?,
        ));
    }

    if matches!(tool, "qoder" | "qodercn")
        && super::tool_uninstall::qoder_native_bin_dir(tool, real).is_some()
        && is_native_executable(real)
    {
        return Some((
            script_source,
            selected_official_update_command(tool, launcher)?,
        ));
    }

    if tool == "codebuddy" && additional_script_install(tool, launcher, real) {
        return Some((
            script_source,
            selected_official_update_command(tool, launcher)?,
        ));
    }

    if tool == "kimi"
        && kimi_install_dir(Some(&crate::config::get_home_dir()))
            .is_some_and(|root| is_kimi_script_install(launcher, real, &root))
    {
        if kimi_upgrade_ignores_yes(local_version) {
            let root = kimi_native_install_root(launcher.to_str()?, real.to_str()?)?;
            return Some((script_source, kimi_installer_update_command(&root)));
        }
        return Some((
            script_source,
            selected_official_update_command(tool, launcher)?,
        ));
    }

    if tool == "openclaw" && additional_script_install(tool, launcher, real) {
        return Some((
            script_source,
            selected_official_update_command(tool, launcher)?,
        ));
    }

    #[cfg(not(target_os = "windows"))]
    if tool == "copilot" && additional_script_install(tool, launcher, real) {
        return Some((
            "curl",
            format!("{} update", shell_single_quote(launcher.to_str()?)),
        ));
    }

    if let Some((pnpm_home, package, _)) = pnpm_global_package(tool, launcher, real) {
        let pnpm = selected_pnpm_executable(&pnpm_home, launcher)?;
        let target = format!("{package}@{}", target_version.unwrap_or("latest"));
        let allow_packages = pnpm_allow_build_packages(package);
        let allow_build = if !allow_packages.is_empty() {
            let version = probe_pnpm_version(&pnpm)?;
            if pnpm_supports_allow_build(&version) {
                allow_packages
                    .iter()
                    .map(|pkg| format!(" --allow-build={pkg}"))
                    .collect::<String>()
            } else {
                String::new()
            }
        } else {
            String::new()
        };
        #[cfg(not(target_os = "windows"))]
        let action_args = format!("add -g{allow_build} {}", shell_single_quote(&target));
        #[cfg(target_os = "windows")]
        let action_args = format!("add -g{allow_build} {target}");
        return Some((
            "pnpm",
            render_pnpm_global_command(&pnpm_home, launcher.parent()?, &pnpm, &action_args)?,
        ));
    }

    if let Some((bun_root, package, _)) = bun_global_package(tool, launcher, real) {
        let bun = selected_manager_executable(launcher, "bun")?;
        let target = format!("{package}@{}", target_version.unwrap_or("latest"));
        let trust = if matches!(tool, "claude" | "grok" | "mcode" | "opencode" | "openclaw") {
            " --trust"
        } else {
            ""
        };
        #[cfg(not(target_os = "windows"))]
        let action_args = format!("add -g{trust} {}", shell_single_quote(&target));
        #[cfg(target_os = "windows")]
        let action_args = format!("add -g{trust} {target}");
        return Some((
            "bun",
            render_bun_global_command(&bun_root, &bun, &action_args)?,
        ));
    }

    if let Some((yarn_global_dir, package, _)) = yarn_global_package(tool, launcher, real) {
        let yarn = selected_manager_executable(launcher, "yarn")?;
        let target = format!("{package}@{}", target_version.unwrap_or("latest"));
        #[cfg(not(target_os = "windows"))]
        let action_args = format!("global add {}", shell_single_quote(&target));
        #[cfg(target_os = "windows")]
        let action_args = format!("global add {target}");
        return Some((
            "yarn",
            render_yarn_global_command(&yarn_global_dir, launcher, &yarn, &action_args)?,
        ));
    }

    if let Some((vp_bin_dir, _, package, _)) = vite_global_package(tool, launcher, real) {
        let target = format!("{package}@{}", target_version.unwrap_or("latest"));
        #[cfg(not(target_os = "windows"))]
        let action_args = format!("install -g {}", shell_single_quote(&target));
        #[cfg(target_os = "windows")]
        let action_args = format!("install -g {target}");
        return Some((
            "vite",
            render_vite_global_command(&vp_bin_dir, &action_args)?,
        ));
    }

    let (prefix, manifest) = npm_global_package(tool, launcher, real, cfg!(target_os = "windows"))?;
    let name = manifest.get("name")?.as_str()?;
    let package = npm_package_candidates(tool).find(|candidate| *candidate == name)?;
    if tool == "openclaw" {
        #[cfg(not(target_os = "windows"))]
        let command = {
            let bin = launcher.parent()?;
            let path = bin.to_string_lossy();
            let scoped_runtime = [
                "/.nvm/versions/node/",
                "/mise/installs/node/",
                "/fnm/node-versions/",
                "/.asdf/installs/nodejs/",
            ]
            .iter()
            .any(|marker| path.contains(marker))
                && bin.join("node").is_file();
            let runtime = if scoped_runtime {
                format!("PATH={}:\"$PATH\" ", shell_single_quote(bin.to_str()?))
            } else {
                String::new()
            };
            format!(
                "{runtime}{} update --yes{}",
                shell_single_quote(launcher.to_str()?),
                target_version
                    .map(|v| format!(" --tag {}", shell_single_quote(v)))
                    .unwrap_or_default()
            )
        };
        #[cfg(target_os = "windows")]
        let command = format!(
            "{} update --yes{}",
            win_quote_path_for_batch(windows_shell_compatible_path(launcher).to_str()?),
            target_version
                .map(|v| format!(" --tag {v}"))
                .unwrap_or_default()
        );
        return Some(("npm", command));
    }
    let target = format!("{package}@{}", target_version.unwrap_or("latest"));
    let npm = selected_npm_executable(launcher)?;
    let args = if package == OPENCODE_V2_NPM_PACKAGE {
        " --ignore-scripts=false --allow-scripts=@opencode/cli"
    } else {
        tool_spec(tool).npm_install_args
    };
    #[cfg(not(target_os = "windows"))]
    let command = {
        let prefix = shell_single_quote(prefix.to_str()?);
        let npm_prefix = format!(
            "PATH={}:\"$PATH\" {}",
            shell_single_quote(npm.parent()?.to_str()?),
            shell_single_quote(npm.to_str()?),
        );
        let install = format!(
            "{npm_prefix} install -g --prefix {prefix} --engine-strict --include=optional {}{args}",
            shell_single_quote(&target),
        );
        if repair_codex {
            let target = shell_single_quote(&target);
            let package = shell_single_quote(package);
            // Stage a runnable replacement and cache its packages before
            // touching the existing prefix. Reinstall from that cache offline.
            format!(
                r#"probe=$(mktemp -d {prefix}/lib/node_modules/@openai/.cc-switch-codex-repair.XXXXXXXX) || exit 1
trap 'rm -rf -- "$probe"' EXIT
mkdir -p -- "$probe/lib/node_modules" &&
{npm_prefix} install -g --prefix "$probe" --cache "$probe/cache" --engine-strict --include=optional {target}{args} &&
PATH={}:"$PATH" "$probe/bin/codex" --version &&
( {npm_prefix} uninstall -g --prefix {prefix} {package} || true; {install} --offline --cache "$probe/cache" )"#,
                shell_single_quote(npm.parent()?.to_str()?),
            )
        } else {
            install
        }
    };
    #[cfg(target_os = "windows")]
    let command = {
        if repair_codex {
            return None;
        }
        format!(
            "{} install -g --prefix {} --engine-strict --include=optional {target}{args}",
            win_quote_path_for_batch(windows_shell_compatible_path(&npm).to_str()?),
            win_quote_path_for_batch(windows_shell_compatible_path(&prefix).to_str()?),
        )
    };
    Some(("npm", command))
}

pub(super) fn is_node_package_manager_source(source: &str) -> bool {
    matches!(source, "npm" | "pnpm" | "bun" | "yarn" | "vite")
}

#[cfg(target_os = "windows")]
pub(super) fn windows_batch_env_value(value: &str) -> String {
    windows_shell_compatible_path(Path::new(value))
        .to_string_lossy()
        .replace('%', "%%")
}

#[cfg(target_os = "windows")]
pub(super) fn windows_wrap_batch_command(command: &str) -> String {
    if command.starts_with("set \"") {
        command.to_string()
    } else {
        format!("call {command}")
    }
}

fn pnpm_allow_build_packages(package: &str) -> &'static [&'static str] {
    match package {
        "@anthropic-ai/claude-code" => &["@anthropic-ai/claude-code"],
        "@opencode/cli" => &["@opencode/cli"],
        "opencode-ai" => &["opencode-ai"],
        "openclaw" => &["openclaw"],
        "@xai-official/grok" => &["@xai-official/grok"],
        "@minimax-ai/code" => &["@minimax-ai/code", "better-sqlite3"],
        _ => &[],
    }
}

#[cfg(not(target_os = "windows"))]
fn probe_pnpm_path(
    pnpm_dir: &Path,
    inherited: &std::ffi::OsStr,
    login_path: Option<&str>,
) -> std::ffi::OsString {
    let base_path: std::ffi::OsString = match login_path {
        Some(login_path) => merge_path_segments(login_path, &inherited.to_string_lossy()).into(),
        None => inherited.to_os_string(),
    };
    prepend_search_dir_to_path(pnpm_dir, &base_path)
}

pub(super) fn manager_probe_command(
    manager: &Path,
    args: &[&str],
) -> Option<std::process::Command> {
    use std::process::Stdio;
    let dir = manager.parent()?;
    #[cfg(not(target_os = "windows"))]
    let mut cmd = {
        let env = host_env_snapshot();
        let inherited = effective_path_os().unwrap_or_default();
        let path = probe_pnpm_path(
            dir,
            &inherited,
            env.login_shell.as_ref().and_then(|s| s.path.as_deref()),
        );
        let mut cmd = std::process::Command::new(manager);
        cmd.args(args)
            .env("PATH", path)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        if let Some(login_env) = env.login_shell.as_ref() {
            apply_login_shell_vars(&mut cmd, &login_env.vars);
        }
        isolate_child_process_group(&mut cmd);
        cmd
    };
    #[cfg(target_os = "windows")]
    let mut cmd = {
        let path = format!(
            "{};{}",
            windows_shell_compatible_path(dir).display(),
            effective_path_string()
        );
        let mut cmd = build_windows_tool_command(manager, args, &path);
        cmd.stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        cmd
    };
    let home = crate::config::get_home_dir();
    if home.is_dir() {
        cmd.current_dir(home);
    }
    Some(cmd)
}

fn probe_pnpm_version(pnpm: &Path) -> Option<String> {
    let mut cmd = manager_probe_command(pnpm, &["--version"])?;
    cmd.env("COREPACK_ENABLE_NETWORK", "0");
    let child = cmd.spawn().ok()?;
    let output = wait_child_output(
        child,
        CommandDeadline::from_timeout(Some(INSTALL_PROBE_TIMEOUT)),
    )
    .ok()?;
    if !output.status.success() {
        return None;
    }
    let text = decode_command_output(&output.stdout);
    VERSION_RE.find(&text).map(|m| m.as_str().to_string())
}

pub(super) fn render_pnpm_global_command(
    pnpm_home: &Path,
    bin_dir: &Path,
    pnpm: &Path,
    action_args: &str,
) -> Option<String> {
    let include_bin = bin_dir != pnpm_home;
    #[cfg(not(target_os = "windows"))]
    {
        let home_s = pnpm_home.to_str()?;
        let pnpm_dir = pnpm.parent()?.to_str()?;
        let pnpm_s = pnpm.to_str()?;
        let path_prefix = if include_bin {
            format!(
                "{}:{}:{}",
                shell_single_quote(bin_dir.to_str()?),
                shell_single_quote(home_s),
                shell_single_quote(pnpm_dir),
            )
        } else {
            format!(
                "{}:{}",
                shell_single_quote(home_s),
                shell_single_quote(pnpm_dir),
            )
        };
        Some(format!(
            "PNPM_HOME={} PATH={path_prefix}:\"$PATH\" {} {action_args}",
            shell_single_quote(home_s),
            shell_single_quote(pnpm_s),
        ))
    }
    #[cfg(target_os = "windows")]
    {
        let home_s = windows_batch_env_value(pnpm_home.to_str()?);
        let pnpm_q = win_quote_path_for_batch(windows_shell_compatible_path(pnpm).to_str()?);
        let path_value = if include_bin {
            let bin_s = windows_batch_env_value(bin_dir.to_str()?);
            format!("{bin_s};{home_s};%PATH%")
        } else {
            format!("{home_s};%PATH%")
        };
        Some(format!(
            "set \"PNPM_HOME={home_s}\" && set \"PATH={path_value}\" && call {pnpm_q} {action_args}"
        ))
    }
}

pub(super) fn render_bun_global_command(
    bun_root: &Path,
    bun: &Path,
    action_args: &str,
) -> Option<String> {
    #[cfg(not(target_os = "windows"))]
    {
        Some(format!(
            "BUN_INSTALL={} {} {action_args}",
            shell_single_quote(bun_root.to_str()?),
            shell_single_quote(bun.to_str()?),
        ))
    }
    #[cfg(target_os = "windows")]
    {
        let root_s = windows_batch_env_value(bun_root.to_str()?);
        let bun_q = win_quote_path_for_batch(windows_shell_compatible_path(bun).to_str()?);
        Some(format!(
            "set \"BUN_INSTALL={root_s}\" && call {bun_q} {action_args}"
        ))
    }
}

pub(super) fn render_yarn_global_command(
    yarn_global_dir: &Path,
    launcher: &Path,
    yarn: &Path,
    action_args: &str,
) -> Option<String> {
    let yarn_prefix = launcher.parent().and_then(|bin| {
        bin.file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.eq_ignore_ascii_case("bin"))
            .then(|| bin.parent())
            .flatten()
    });
    #[cfg(not(target_os = "windows"))]
    {
        let yarn_bin_dir = yarn.parent()?.to_str()?;
        let prefix_flag = match yarn_prefix {
            Some(prefix) => format!(" --prefix {}", shell_single_quote(prefix.to_str()?)),
            None => String::new(),
        };
        Some(format!(
            "PATH={}:\"$PATH\" {} {action_args} --global-folder {}{prefix_flag}",
            shell_single_quote(yarn_bin_dir),
            shell_single_quote(yarn.to_str()?),
            shell_single_quote(yarn_global_dir.to_str()?),
        ))
    }
    #[cfg(target_os = "windows")]
    {
        let yarn_q = win_quote_path_for_batch(windows_shell_compatible_path(yarn).to_str()?);
        let dir_q =
            win_quote_path_for_batch(windows_shell_compatible_path(yarn_global_dir).to_str()?);
        let prefix_flag = match yarn_prefix {
            Some(prefix) => format!(
                " --prefix {}",
                win_quote_path_for_batch(windows_shell_compatible_path(prefix).to_str()?)
            ),
            None => String::new(),
        };
        Some(format!(
            "{yarn_q} {action_args} --global-folder {dir_q}{prefix_flag}"
        ))
    }
}

pub(super) fn render_vite_global_command(vp_bin_dir: &Path, action_args: &str) -> Option<String> {
    #[cfg(not(target_os = "windows"))]
    {
        let vp = vp_bin_dir.join("vp");
        if !vp.is_file() {
            return None;
        }
        Some(format!(
            "PATH={}:\"$PATH\" {} {action_args}",
            shell_single_quote(vp_bin_dir.to_str()?),
            shell_single_quote(vp.to_str()?),
        ))
    }
    #[cfg(target_os = "windows")]
    {
        let vp = ["vp.exe", "vp.cmd"]
            .into_iter()
            .map(|name| vp_bin_dir.join(name))
            .find(|path| path.is_file())?;
        let vp_q = win_quote_path_for_batch(windows_shell_compatible_path(&vp).to_str()?);
        Some(format!("{vp_q} {action_args}"))
    }
}

fn find_manager_in_dir(dir: &Path, manager: &str) -> Option<PathBuf> {
    #[cfg(not(target_os = "windows"))]
    {
        let candidate = dir.join(manager);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    #[cfg(target_os = "windows")]
    {
        let exts: &[&str] = match manager {
            "bun" | "vp" | "volta" => &["exe", "cmd"],
            _ => &["cmd", "exe"],
        };
        for ext in exts {
            let candidate = dir.join(format!("{manager}.{ext}"));
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

#[cfg(test)]
thread_local! {
    /// Stands in for the PATH lookup below. The real one spawns a child process with a
    /// 10s limit, so on a busy machine two lookups in one test can disagree.
    static PATH_MANAGER_OVERRIDE: std::cell::RefCell<Option<Option<PathBuf>>> =
        const { std::cell::RefCell::new(None) };
}

/// Resolve the manager executable alongside this installation (or on PATH).
pub(super) fn selected_manager_executable(launcher: &Path, manager: &str) -> Option<PathBuf> {
    let bin = launcher.parent()?;
    if let Some(candidate) = find_manager_in_dir(bin, manager) {
        return Some(candidate);
    }
    #[cfg(test)]
    if let Some(path_manager) = PATH_MANAGER_OVERRIDE.with_borrow(Clone::clone) {
        return path_manager;
    }
    locate_default_tool(
        manager,
        CommandDeadline::from_timeout(Some(INSTALL_PROBE_TIMEOUT)),
    )
    .ok()
}

pub(super) fn selected_pnpm_executable(pnpm_home: &Path, launcher: &Path) -> Option<PathBuf> {
    let bin = launcher.parent()?;
    if let Some(candidate) = find_manager_in_dir(bin, "pnpm") {
        return Some(candidate);
    }
    if pnpm_home != bin {
        if let Some(candidate) = find_manager_in_dir(pnpm_home, "pnpm") {
            return Some(candidate);
        }
    }
    locate_default_tool(
        "pnpm",
        CommandDeadline::from_timeout(Some(INSTALL_PROBE_TIMEOUT)),
    )
    .ok()
}

/// Resolve the npm executable used by the update command for this installation.
pub(super) fn selected_npm_executable(launcher: &Path) -> Option<PathBuf> {
    selected_manager_executable(launcher, "npm")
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

pub(super) fn verified_wsl_opencode_npm_owner<'a>(
    entry: &'a str,
    real: &str,
) -> Option<(&'a str, &'static str)> {
    let prefix = entry
        .strip_suffix("/bin/opencode")
        .filter(|prefix| prefix.starts_with('/') && !is_mise_tool_dir(entry))?;
    let package = ["opencode-ai", OPENCODE_V2_NPM_PACKAGE]
        .into_iter()
        .find(|package| real.starts_with(&format!("{prefix}/lib/node_modules/{package}/")))?;
    Some((prefix, package))
}

pub(super) fn opencode_update_is_manual(env: &str, installation: Option<(&Path, &Path)>) -> bool {
    if env == "wsl" {
        return installation.is_none_or(|(entry, real)| {
            verified_wsl_opencode_npm_owner(&entry.to_string_lossy(), &real.to_string_lossy())
                .is_none()
        });
    }
    env == "windows"
        || (env == "linux"
            && installation.is_some_and(|(entry, real)| {
                let is_system_path = |path: &Path| {
                    let path = path.to_string_lossy();
                    path.starts_with("/usr/bin/") || path.starts_with("/usr/lib/")
                };
                (is_system_path(entry) || is_system_path(real))
                    && !real.to_string_lossy().contains("/node_modules/")
            }))
}

fn volta_owned_update_command(tool: &str, manager: &Path, local: Option<&str>) -> Option<String> {
    let package = tool_version::volta_package_for_version(tool, local)?;
    let root = effective_volta_home()?;
    render_volta_update_command(package, manager, &root)
}

fn render_volta_update_command(package: &str, manager: &Path, root: &Path) -> Option<String> {
    // Reject the original OS strings before Windows normalization can replace
    // unpaired UTF-16 surrogates through a lossy extended-path conversion.
    manager.to_str()?;
    root.to_str()?;
    #[cfg(not(target_os = "windows"))]
    {
        Some(format!(
            "VOLTA_HOME={} {} install {package}@latest",
            shell_single_quote(root.to_str()?),
            shell_single_quote(manager.to_str()?)
        ))
    }
    #[cfg(target_os = "windows")]
    {
        use base64::{engine::general_purpose::STANDARD, Engine as _};
        let encoded_path =
            STANDARD.encode(windows_shell_compatible_path(manager).to_str()?.as_bytes());
        let encoded_root =
            STANDARD.encode(windows_shell_compatible_path(root).to_str()?.as_bytes());
        let script = format!(
            "$ErrorActionPreference = 'Stop'; $env:VOLTA_HOME = [Text.Encoding]::UTF8.GetString([Convert]::FromBase64String('{encoded_root}')); $manager = [Text.Encoding]::UTF8.GetString([Convert]::FromBase64String('{encoded_path}')); & $manager install '{package}@latest'; exit $LASTEXITCODE"
        );
        Some(format!(
            "powershell -NoProfile -NonInteractive -EncodedCommand {}",
            powershell_encoded_command(&script)
        ))
    }
}

pub(super) fn is_local_node_modules_bin(tool: &str, path: &Path, real: &Path) -> bool {
    let Some(bin_dir) = path.parent() else {
        return false;
    };
    let Some(modules_dir) = bin_dir.parent() else {
        return false;
    };
    let is_modules_bin = bin_dir
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.eq_ignore_ascii_case(".bin"))
        && modules_dir
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.eq_ignore_ascii_case("node_modules"));
    if !is_modules_bin {
        return false;
    }
    // Yarn Classic also exposes global commands in node_modules/.bin. Verify
    // both the package and its directory, since a project can link to it too.
    !yarn_global_package(tool, path, real).is_some_and(|(root, _, _)| {
        let global_bin = root.join("node_modules").join(".bin");
        bin_dir == global_bin
            || global_bin
                .canonicalize()
                .is_ok_and(|global| bin_dir.canonicalize().is_ok_and(|bin| bin == global))
    })
}

pub(super) fn is_version_manager_shim(path: &Path) -> bool {
    let normalized = path
        .to_string_lossy()
        .replace('\\', "/")
        .to_ascii_lowercase();
    normalized.contains("/.asdf/shims/") || normalized.contains("/.nodenv/shims/")
}

pub(super) fn is_unmanaged_external_source(source: &str) -> bool {
    matches!(
        source,
        "winget" | "choco" | "nix" | "macports" | "desktop" | "pip" | "msi"
    )
}

pub(super) fn is_standalone_mise_install(
    tool: &str,
    launcher: &Path,
    real: &Path,
    source: &str,
) -> bool {
    if source != "mise" {
        return false;
    }
    if is_mise_tool_dir(&launcher.to_string_lossy()) {
        return true;
    }
    let real_in_node_modules = real
        .to_string_lossy()
        .replace('\\', "/")
        .to_ascii_lowercase()
        .contains("/node_modules/");
    !real_in_node_modules
        && npm_global_package(tool, launcher, real, cfg!(target_os = "windows")).is_none()
}

pub(super) fn resolve_update_command(tool: &str, installs: &[ToolInstallation]) -> UpdateCommand {
    if tool == "step" {
        return installs_anchored_command(tool, installs)
            .map_or(UpdateCommand::Unmanaged, UpdateCommand::Anchored);
    }
    let default = default_install(installs);
    if default.is_some_and(|install| installation_update_is_manual(tool, install, None)) {
        return UpdateCommand::Unmanaged;
    }
    #[cfg(target_os = "macos")]
    if tool == "codex"
        && default.is_none()
        && crate::codex_config::codex_macos_desktop_installation().is_some()
    {
        return UpdateCommand::Unmanaged;
    }
    // Volta's shim may live in Homebrew's Cellar. Update the selected npm
    // package, never the formula that supplied the manager/template.
    if default.is_some_and(|install| {
        is_unmanaged_external_source(&install.source)
            || is_standalone_mise_install(
                tool,
                Path::new(&install.path),
                &install.real,
                &install.source,
            )
    }) {
        return UpdateCommand::Unmanaged;
    }
    if let Some(install) = default {
        if let Some(manager) = verified_volta_manager(Path::new(&install.path)) {
            return volta_owned_update_command(tool, &manager, install.version.as_deref())
                .map(UpdateCommand::Anchored)
                .unwrap_or(UpdateCommand::Unmanaged);
        }
    }
    #[cfg(not(target_os = "windows"))]
    if let Some(install) =
        default.filter(|install| install.real.to_str().is_some_and(is_brew_managed_path))
    {
        return plan_selected_tool_update(tool, install)
            .map(|plan| UpdateCommand::Anchored(plan.command))
            .unwrap_or(UpdateCommand::Unmanaged);
    }
    #[cfg(target_os = "windows")]
    if let Some(install) = default.filter(|install| scoop_shim_app(&install.path).is_some()) {
        return plan_selected_tool_update(tool, install)
            .map(|plan| UpdateCommand::Anchored(plan.command))
            .unwrap_or(UpdateCommand::Unmanaged);
    }
    // Only verified macOS curl Copilot installations use `copilot update` (Windows
    // MSI installs are returned as Unmanaged above); unrecognized native binaries
    // stay Unmanaged and never fall back to a sibling npm.
    if tool == "copilot" && default.is_some_and(is_unmanaged_native_install) {
        return default
            .and_then(|install| plan_selected_tool_update(tool, install))
            .map(|plan| UpdateCommand::Anchored(plan.command))
            .unwrap_or(UpdateCommand::Unmanaged);
    }
    // These managers have independent global stores. Never let an app's generic
    // self-updater or an npm fallback guess which installation to replace.
    // Keep legacy `omp` on bun able to fall back to `omp update` when bun store metadata is absent.
    if let Some(install) = default.filter(|install| {
        tool == "pi" || matches!(install.source.as_str(), "pnpm" | "bun" | "yarn" | "vite")
    }) {
        if let Some(plan) = plan_selected_tool_update(tool, install) {
            return UpdateCommand::Anchored(plan.command);
        }
        if !(tool == "omp" && install.source == "bun") {
            return UpdateCommand::Unmanaged;
        }
    }
    // Verified global npm installs (including custom --prefix directories without a
    // sibling npm) must update in place using --prefix instead of falling back to
    // bare `npm i -g`, which would install a second copy in the default npm prefix.
    if let Some(install) = default.filter(|install| {
        npm_global_package(
            tool,
            Path::new(&install.path),
            &install.real,
            cfg!(target_os = "windows"),
        )
        .is_some()
    }) {
        return plan_selected_tool_update(tool, install)
            .map(|plan| UpdateCommand::Anchored(plan.command))
            .unwrap_or(UpdateCommand::Unmanaged);
    }
    if let Some(install) = default {
        let in_node_modules = install
            .real
            .to_string_lossy()
            .replace('\\', "/")
            .to_ascii_lowercase()
            .contains("/node_modules/");
        #[cfg(target_os = "windows")]
        if install.source == "scoop"
            && sibling_bin_with_ext(&install.path, "npm", &["cmd", "exe"]).is_none()
        {
            return UpdateCommand::Unmanaged;
        }
        #[cfg(not(target_os = "windows"))]
        if install.source == "scoop" {
            return UpdateCommand::Unmanaged;
        }
        if matches!(install.source.as_str(), "homebrew" | "volta") && !in_node_modules {
            return UpdateCommand::Unmanaged;
        }
        // An unrecognized launcher may be a user's wrapper, and a bare `npm i -g`
        // would install a second copy. Official Hermes, Linux agy and OpenClaw git
        // installs look the same, but their own updater replaces them in place.
        if install.source == "system"
            && !matches!(tool, "hermes" | "agy" | "openclaw")
            && !is_version_manager_shim(Path::new(&install.path))
            && !in_node_modules
            && plan_selected_tool_update(tool, install).is_none()
        {
            return UpdateCommand::Unmanaged;
        }
    }
    if let Some(command) = installs_anchored_command(tool, installs) {
        return UpdateCommand::Anchored(command);
    }
    if installs.len() >= 2 {
        return UpdateCommand::Unmanaged;
    }
    if let Some(install) = default {
        let in_node_modules = install
            .real
            .to_string_lossy()
            .replace('\\', "/")
            .to_ascii_lowercase()
            .contains("/node_modules/");
        if !is_version_manager_shim(Path::new(&install.path)) && !in_node_modules {
            return UpdateCommand::Unmanaged;
        }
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
    if tool == "step" && default.is_none() {
        return "Cannot find a verified Step Code binary to update (a foreign 'step' CLI such as Smallstep CLI is not supported)".to_string();
    }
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
        "step" => STEP_INSTALL_UNIX.to_string(),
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
                .map_or(UpdateCommand::Unmanaged, UpdateCommand::Static);
            return (cmd, false);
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

    #[cfg(target_os = "windows")]
    #[test]
    fn volta_extended_paths_reject_unpaired_surrogates_before_normalization() {
        use std::os::windows::ffi::OsStringExt;
        let mut units: Vec<u16> = r"\\?\C:\Volta\".encode_utf16().collect();
        units.push(0xd800);
        let invalid = PathBuf::from(std::ffi::OsString::from_wide(&units));
        let valid = Path::new(r"C:\Volta\bin\volta.exe");
        assert!(render_volta_update_command("@github/copilot", valid, &invalid).is_none());
        assert!(
            render_volta_update_command("@github/copilot", &invalid, Path::new(r"C:\Volta"))
                .is_none()
        );
    }

    #[cfg(unix)]
    #[test]
    fn volta_non_unicode_paths_decline_automatic_updates() {
        use std::os::unix::ffi::OsStringExt;
        let invalid = PathBuf::from(std::ffi::OsString::from_vec(b"/tmp/volta-\xff".to_vec()));
        let valid = Path::new("/tmp/volta/bin/volta");
        assert!(render_volta_update_command("@github/copilot", valid, &invalid).is_none());
        assert!(
            render_volta_update_command("@github/copilot", &invalid, Path::new("/tmp/volta"))
                .is_none()
        );
        assert!(
            render_volta_update_command("@github/copilot", valid, Path::new("/tmp/volta"))
                .is_some()
        );
    }

    #[cfg(unix)]
    #[test]
    fn pi_shell_release_receipt_requires_matching_package_and_target() {
        let temp = tempfile::tempdir().unwrap();
        let agent = temp.path().join("custom-agent");
        let bin = agent.join("bin");
        let install = agent.join("install");
        let modules = install.join("releases/1.6.1/node_modules");
        let package = modules.join("@earendil-works/pi-coding-agent");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::create_dir_all(package.join("dist")).unwrap();
        std::fs::create_dir_all(modules.join(".bin")).unwrap();
        let launcher = bin.join("pi");
        std::fs::write(&launcher, PI_RELEASE_SHELL_LAUNCHER).unwrap();
        std::fs::write(
            install.join("managed-install.json"),
            r#"{"kind":"pi-managed-install","schemaVersion":1,"layout":"releases-v1"}"#,
        )
        .unwrap();
        std::fs::write(install.join("current-version"), "1.6.1\n").unwrap();
        let manifest = package.join("package.json");
        std::fs::write(
            &manifest,
            r#"{"name":"@earendil-works/pi-coding-agent","version":"1.6.1"}"#,
        )
        .unwrap();
        let cli = package.join("dist/cli.js");
        std::fs::write(&cli, "fixture payload").unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&cli, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::set_permissions(&launcher, std::fs::Permissions::from_mode(0o755)).unwrap();
        let link = modules.join(".bin/pi");
        std::os::unix::fs::symlink(&cli, &link).unwrap();
        assert!(is_pi_managed_install(launcher.to_str().unwrap()));
        let modified = PI_RELEASE_SHELL_LAUNCHER.replace(
            "pi_release_bin=$pi_release_dir/node_modules/.bin/pi",
            "pi_release_bin=/outside/pi",
        );
        std::fs::write(&launcher, modified).unwrap();
        assert!(!is_pi_managed_install(launcher.to_str().unwrap()));
        std::fs::write(
            &launcher,
            PI_RELEASE_SHELL_LAUNCHER.replace(
                "# Node.js installed",
                "# Updated comment: Node.js installed",
            ),
        )
        .unwrap();
        assert!(is_pi_managed_install(launcher.to_str().unwrap()));
        std::fs::write(
            &launcher,
            PI_RELEASE_SHELL_LAUNCHER.replace(
                "pi_agent_dir=${pi_bin_dir%/*}",
                "\u{a0}pi_agent_dir=${pi_bin_dir%/*}",
            ),
        )
        .unwrap();
        assert!(!is_pi_managed_install(launcher.to_str().unwrap()));
        std::fs::write(&launcher, PI_RELEASE_SHELL_LAUNCHER).unwrap();
        let alias = temp.path().join("alias");
        std::os::unix::fs::symlink(&launcher, &alias).unwrap();
        assert!(is_pi_managed_install(alias.to_str().unwrap()));
        let same_agent_alias = agent.join("cli");
        std::os::unix::fs::symlink(&bin, &same_agent_alias).unwrap();
        assert!(is_pi_managed_install(
            same_agent_alias.join("pi").to_str().unwrap()
        ));
        std::fs::set_permissions(&launcher, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert!(!is_pi_managed_install(launcher.to_str().unwrap()));
        std::fs::set_permissions(&launcher, std::fs::Permissions::from_mode(0o755)).unwrap();
        let alias_root = temp.path().join("alias-root");
        std::fs::create_dir_all(&alias_root).unwrap();
        std::os::unix::fs::symlink(&bin, alias_root.join("bin")).unwrap();
        let directory_alias = alias_root.join("bin/pi");
        assert!(!is_pi_managed_install(directory_alias.to_str().unwrap()));
        std::fs::write(bin.join("pi-launcher.js"), "// leftover from old installer").unwrap();
        assert!(!is_pi_managed_install(directory_alias.to_str().unwrap()));
        assert!(is_pi_managed_install(launcher.to_str().unwrap()));
        std::fs::remove_file(bin.join("pi-launcher.js")).unwrap();
        assert!(
            selected_tool_update_command("pi", &directory_alias, &launcher, false, None, None)
                .is_none()
        );
        assert!(!tool_discovery::additional_script_install(
            "pi",
            &directory_alias,
            &launcher
        ));
        std::fs::set_permissions(&cli, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert!(!is_pi_managed_install(launcher.to_str().unwrap()));
        std::fs::set_permissions(&cli, std::fs::Permissions::from_mode(0o755)).unwrap();
        let unmanaged = temp.path().join("unmanaged/bin/pi");
        std::fs::create_dir_all(unmanaged.parent().unwrap()).unwrap();
        std::fs::write(&unmanaged, PI_RELEASE_SHELL_LAUNCHER).unwrap();
        std::fs::remove_file(&launcher).unwrap();
        std::os::unix::fs::symlink(&unmanaged, &launcher).unwrap();
        assert!(!is_pi_managed_install(launcher.to_str().unwrap()));
        std::fs::remove_file(&launcher).unwrap();
        std::fs::write(&launcher, PI_RELEASE_SHELL_LAUNCHER).unwrap();
        std::fs::set_permissions(&launcher, std::fs::Permissions::from_mode(0o755)).unwrap();
        let external_install = temp.path().join("external-install");
        std::fs::rename(&install, &external_install).unwrap();
        std::os::unix::fs::symlink(&external_install, &install).unwrap();
        assert!(!is_pi_managed_install(launcher.to_str().unwrap()));
        std::fs::remove_file(&install).unwrap();
        std::fs::rename(external_install, &install).unwrap();
        let borrowed = temp.path().join("borrowed-package.json");
        std::fs::copy(&manifest, &borrowed).unwrap();
        std::fs::remove_file(&manifest).unwrap();
        std::os::unix::fs::symlink(&borrowed, &manifest).unwrap();
        assert!(!is_pi_managed_install(launcher.to_str().unwrap()));
        std::fs::remove_file(&manifest).unwrap();
        std::fs::copy(borrowed, &manifest).unwrap();
        let inst = ToolInstallation {
            path: launcher.to_string_lossy().into_owned(),
            real: launcher.clone(),
            source: "curl".into(),
            version: Some("1.6.1".into()),
            runnable: true,
            error: None,
            exited_with_error: false,
            is_path_default: true,
        };
        let plan = plan_selected_tool_update("pi", &inst).unwrap();
        assert_eq!(plan.source, "curl");
        assert!(plan.command.ends_with(" update") && !plan.command.contains("npm"));
        std::fs::write(install.join("current-version"), "../outside").unwrap();
        assert!(!is_pi_managed_install(launcher.to_str().unwrap()));
        std::fs::write(install.join("current-version"), "1.6.1").unwrap();
        assert!(!is_pi_managed_install(launcher.to_str().unwrap()));
        std::fs::write(install.join("current-version"), " 1.6.1\n").unwrap();
        assert!(!is_pi_managed_install(launcher.to_str().unwrap()));
        std::fs::write(
            install.join("current-version"),
            format!("1.6.1\n{}", "ignored trailing data".repeat(40)),
        )
        .unwrap();
        assert!(is_pi_managed_install(launcher.to_str().unwrap()));
        std::fs::write(install.join("current-version"), "1.6.1\n").unwrap();
        std::fs::write(&manifest, r#"{"name":"unrelated","version":"1.6.1"}"#).unwrap();
        assert!(!is_pi_managed_install(launcher.to_str().unwrap()));
        std::fs::write(
            &manifest,
            r#"{"name":"@earendil-works/pi-coding-agent","version":"1.6.1"}"#,
        )
        .unwrap();
        let external = temp.path().join("external-package");
        std::fs::create_dir_all(external.join("dist")).unwrap();
        std::fs::copy(&manifest, external.join("package.json")).unwrap();
        std::fs::write(external.join("dist/cli.js"), "external payload").unwrap();
        std::fs::remove_dir_all(&package).unwrap();
        std::os::unix::fs::symlink(&external, &package).unwrap();
        assert!(!is_pi_managed_install(launcher.to_str().unwrap()));
        std::fs::remove_file(&package).unwrap();
        std::fs::create_dir_all(package.join("dist")).unwrap();
        std::fs::copy(external.join("package.json"), &manifest).unwrap();
        std::fs::write(&cli, "fixture payload").unwrap();
        std::fs::remove_file(&link).unwrap();
        let outside = temp.path().join("unrelated");
        std::fs::write(&outside, "unrelated payload").unwrap();
        std::os::unix::fs::symlink(outside, link).unwrap();
        assert!(!is_pi_managed_install(launcher.to_str().unwrap()));
    }

    #[test]
    fn volta_update_package_respects_runtime_and_known_release_line() {
        assert!(tool_version::volta_package_for_version("omp", Some("19.2.1")).is_none());
        assert!(tool_version::volta_package_for_version("opencode", None).is_none());
        assert!(tool_version::volta_package_for_version("opencode", Some("broken")).is_none());
        assert_eq!(
            tool_version::volta_package_for_version("opencode", Some("2.4.2")),
            Some(OPENCODE_V2_NPM_PACKAGE)
        );
        assert_eq!(
            tool_version::volta_package_for_version("opencode", Some("1.19.6")),
            Some("opencode-ai")
        );
    }

    #[cfg(unix)]
    #[test]
    fn volta_shim_symlink_uses_its_template_manager() {
        let temp = tempfile::tempdir().unwrap();
        let template = temp.path().join("Cellar/volta/2.0.2/bin");
        let bin = temp.path().join("custom-data/bin");
        std::fs::create_dir_all(&template).unwrap();
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::write(template.join("volta-shim"), b"MZshim").unwrap();
        std::fs::write(template.join("volta"), "fixture manager").unwrap();
        let launcher = bin.join("copilot");
        std::os::unix::fs::symlink(template.join("volta-shim"), &launcher).unwrap();
        assert_eq!(
            verified_volta_manager(&launcher),
            Some(std::fs::canonicalize(template.join("volta")).unwrap())
        );
        let inst = ToolInstallation {
            path: launcher.to_string_lossy().into_owned(),
            real: template.join("volta-shim"),
            source: "volta".into(),
            version: Some("0.0.400".into()),
            runnable: true,
            error: None,
            exited_with_error: false,
            is_path_default: true,
        };
        let plan = plan_selected_tool_update("copilot", &inst).unwrap();
        assert_eq!(plan.source, "volta");
        let UpdateCommand::Anchored(command) = resolve_update_command("copilot", &[inst]) else {
            panic!("Missing template manager route");
        };
        assert!(!command.contains(&format!(
            "VOLTA_HOME={}",
            shell_single_quote(bin.parent().unwrap().to_str().unwrap())
        )));
        assert!(command.contains(&shell_single_quote(
            std::fs::canonicalize(template.join("volta"))
                .unwrap()
                .to_str()
                .unwrap()
        )));
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn volta_windows_launch_failure_is_not_success() {
        let temp = tempfile::tempdir().unwrap();
        let bin = temp.path().join("custom/bin");
        std::fs::create_dir_all(&bin).unwrap();
        for name in ["copilot.exe", "volta-shim.exe", "volta.exe"] {
            std::fs::write(bin.join(name), b"MZnot an executable").unwrap();
        }
        let launcher = bin.join("copilot.exe");
        let inst = ToolInstallation {
            path: launcher.to_string_lossy().into_owned(),
            real: launcher,
            source: "volta".into(),
            version: None,
            runnable: true,
            error: None,
            exited_with_error: false,
            is_path_default: true,
        };
        let UpdateCommand::Anchored(command) = resolve_update_command("copilot", &[inst]) else {
            panic!("No fixture route");
        };
        let encoded = command.split_whitespace().last().unwrap();
        let output = std::process::Command::new("powershell.exe")
            .args(["-NoProfile", "-NonInteractive", "-EncodedCommand", encoded])
            .output()
            .unwrap();
        assert!(
            !output.status.success(),
            "failed manager launch was reported as success: {output:?}"
        );
    }

    #[test]
    fn volta_native_copilot_keeps_its_verified_manager_route() {
        let temp = tempfile::tempdir().unwrap();
        let bin = temp.path().join("tools(v2)’/custom-toolchain/bin");
        std::fs::create_dir_all(&bin).unwrap();
        let native = bin.join(if cfg!(windows) {
            "copilot.exe"
        } else {
            "copilot"
        });
        let volta = bin.join(if cfg!(windows) { "volta.exe" } else { "volta" });
        std::fs::write(&native, b"MZ\0\0").unwrap();
        let shim = bin.join(if cfg!(windows) {
            "volta-shim.exe"
        } else {
            "volta-shim"
        });
        std::fs::write(&shim, b"MZ\0\0").unwrap();
        std::fs::write(&volta, "fixture manager").unwrap();
        std::fs::write(
            bin.join(if cfg!(windows) { "npm.cmd" } else { "npm" }),
            "wrong fallback",
        )
        .unwrap();
        let inst = ToolInstallation {
            path: native.to_string_lossy().into_owned(),
            real: native,
            source: "volta".into(),
            version: Some("0.0.400".into()),
            runnable: true,
            error: None,
            exited_with_error: false,
            is_path_default: true,
        };
        let UpdateCommand::Anchored(command) =
            resolve_update_command("copilot", std::slice::from_ref(&inst))
        else {
            panic!("Volta route was lost")
        };
        #[cfg(target_os = "windows")]
        let command = {
            use base64::{engine::general_purpose::STANDARD, Engine as _};
            let bytes = STANDARD
                .decode(command.split_whitespace().last().unwrap())
                .unwrap();
            String::from_utf16(
                &bytes
                    .chunks_exact(2)
                    .map(|b| u16::from_le_bytes([b[0], b[1]]))
                    .collect::<Vec<_>>(),
            )
            .unwrap()
        };
        assert!(command.contains("install"));
        assert!(command.contains("@github/copilot") && !command.contains("npm"));
        assert!(!command.contains(&format!(
            "VOLTA_HOME={}",
            shell_single_quote(bin.parent().unwrap().to_str().unwrap())
        )));
        #[cfg(target_os = "windows")]
        assert!(command.contains("$ErrorActionPreference = 'Stop'"));
        #[cfg(not(target_os = "windows"))]
        assert!(command.contains(&shell_single_quote(volta.to_str().unwrap())));
        assert!(verified_volta_manager(Path::new(&inst.path)).is_some());
        // A standalone binary beside a genuine manager is not a Volta shim.
        std::fs::write(&inst.real, b"MZstandalone vendor binary").unwrap();
        assert!(verified_volta_manager(Path::new(&inst.path)).is_none());
        assert!(matches!(
            resolve_update_command("copilot", std::slice::from_ref(&inst)),
            UpdateCommand::Unmanaged
        ));
        std::fs::write(&inst.real, b"MZ\0\0").unwrap();
        let unrelated = temp.path().join("volta/.local/bin/copilot");
        std::fs::create_dir_all(unrelated.parent().unwrap()).unwrap();
        std::fs::write(
            unrelated
                .parent()
                .unwrap()
                .join(if cfg!(windows) { "volta.exe" } else { "volta" }),
            "unrelated manager",
        )
        .unwrap();
        assert!(verified_volta_manager(&unrelated).is_none());
        std::fs::remove_file(volta).unwrap();
        assert!(matches!(
            resolve_update_command("copilot", &[inst]),
            UpdateCommand::Unmanaged
        ));
    }

    #[test]
    fn native_copilot_does_not_fall_back_to_a_sibling_npm() {
        let temp = tempfile::tempdir().unwrap();
        let native = temp.path().join(if cfg!(windows) {
            "copilot.exe"
        } else {
            "copilot"
        });
        std::fs::write(&native, b"MZ\0\0").unwrap();
        std::fs::write(
            temp.path()
                .join(if cfg!(windows) { "npm.cmd" } else { "npm" }),
            "fixture npm",
        )
        .unwrap();
        let inst = ToolInstallation {
            path: native.to_string_lossy().into_owned(),
            real: native,
            source: "system".into(),
            version: Some("0.0.400".into()),
            runnable: true,
            error: None,
            exited_with_error: false,
            is_path_default: true,
        };
        assert!(matches!(
            resolve_update_command("copilot", &[inst]),
            UpdateCommand::Unmanaged
        ));
    }

    #[cfg(unix)]
    #[test]
    fn pi_update_keeps_metacharacters_in_the_selected_launcher_literal() {
        let temp = tempfile::tempdir().unwrap();
        let bin = temp.path().join("pi$HOME;not-a-command");
        std::fs::write(&bin, "#!/bin/sh\nprintf '%s' \"$1\"\n").unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
        let command = anchored_official_update_command("pi", bin.to_str().unwrap()).unwrap();
        let output = std::process::Command::new("/bin/bash")
            .args(["-c", &command])
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        assert_eq!(output.stdout, b"update");
    }

    #[cfg(not(target_os = "windows"))]
    #[test]
    fn confirmed_upgrade_rejects_a_changed_default_installation() {
        let temp = tempfile::tempdir().unwrap();
        let first = temp.path().join("first");
        let second = temp.path().join("second");
        let installation = |prefix: &Path, is_path_default| ToolInstallation {
            path: prefix.join("bin/gemini").to_str().unwrap().into(),
            real: prefix.join("Cellar/gemini-cli/1.0.0/bin/gemini"),
            version: Some("1.0.0".into()),
            runnable: true,
            error: None,
            exited_with_error: false,
            source: "homebrew".into(),
            is_path_default,
        };
        let mut installs = [installation(&first, true), installation(&second, false)];
        assert_eq!(
            resolve_update_command("gemini", &installs),
            UpdateCommand::Unmanaged
        );
        for prefix in [&first, &second] {
            std::fs::create_dir_all(prefix.join("bin")).unwrap();
            std::fs::write(prefix.join("bin/brew"), "#!/bin/sh\n").unwrap();
        }
        let command = match resolve_update_command("gemini", &installs) {
            UpdateCommand::Anchored(command) => command,
            other => panic!("Expected an anchored command, got {other:?}"),
        };
        let confirmed = update_confirmation_token("gemini", &command, &installs);
        assert_eq!(
            checked_update_command("gemini", &installs, Some(&confirmed)),
            Ok(command)
        );
        assert!(checked_update_command("gemini", &installs, None).is_err());
        installs[0].is_path_default = false;
        installs[1].is_path_default = true;
        assert!(checked_update_command("gemini", &installs, Some(&confirmed)).is_err());
        assert!(checked_update_command("gemini", &installs[1..], Some(&confirmed)).is_err());
    }

    #[test]
    fn wsl_opencode_requires_a_verified_npm_owner() {
        let entry = Path::new("/home/test/.local/bin/opencode");
        assert!(opencode_update_is_manual(
            "wsl",
            Some((entry, Path::new("/opt/distro/opencode")))
        ));
        assert!(!opencode_update_is_manual(
            "wsl",
            Some((
                entry,
                Path::new("/home/test/.local/lib/node_modules/@opencode/cli/bin/opencode")
            ))
        ));
    }

    #[cfg(unix)]
    #[test]
    fn antigravity_cask_uses_homebrew_including_auto_updating_casks() {
        let root = tempfile::tempdir().unwrap();
        let brew = root.path().join("bin/brew");
        std::fs::create_dir_all(brew.parent().unwrap()).unwrap();
        std::fs::write(&brew, "").unwrap();
        let real = root.path().join("Caskroom/antigravity-cli/1.0/bin/agy");
        let launcher = root.path().join("bin/agy");
        let (source, command) =
            selected_tool_update_command("agy", &launcher, &real, false, None, None).unwrap();
        assert_eq!(source, "homebrew");
        assert!(command.contains(" upgrade --cask --greedy 'antigravity-cli'"));
        assert!(command.starts_with(&shell_single_quote(brew.to_str().unwrap())));
        assert!(!command.contains("agy update"));
    }

    #[cfg(unix)]
    #[test]
    fn omp_updater_resolves_the_selected_copy_before_the_path_default() {
        use std::os::unix::fs::PermissionsExt;
        let root = tempfile::tempdir().unwrap();
        let chosen = root.path().join("chosen 'quoted/omp");
        let default = root.path().join("default/omp");
        for entry in [&chosen, &default] {
            std::fs::create_dir_all(entry.parent().unwrap()).unwrap();
            std::fs::write(entry, "#!/bin/sh\ncommand -v omp\n").unwrap();
            std::fs::set_permissions(entry, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let command = omp_native_update_command(chosen.to_str().unwrap(), root.path()).unwrap();
        let path = format!(
            "{}:{}",
            default.parent().unwrap().display(),
            std::env::var("PATH").unwrap_or_default()
        );
        let output = std::process::Command::new("sh")
            .args(["-c", &command])
            .env("PATH", path)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        assert_eq!(
            String::from_utf8_lossy(&output.stdout).trim(),
            chosen.to_str().unwrap()
        );
    }

    #[cfg(windows)]
    #[test]
    fn windows_omp_legacy_preserves_bun_but_never_executes_a_standalone_preview() {
        let root = tempfile::tempdir().unwrap();
        let launcher = root.path().join(".bun/bin/omp.exe");
        let package = root
            .path()
            .join(".bun/install/global/node_modules/@oh-my-pi/pi-coding-agent");
        std::fs::create_dir_all(launcher.parent().unwrap()).unwrap();
        std::fs::create_dir_all(&package).unwrap();
        let real = package.join("cli.js");
        std::fs::write(&real, "// Bun CLI").unwrap();
        let install = ToolInstallation {
            path: launcher.to_string_lossy().into_owned(),
            real,
            version: Some("1.0.0".into()),
            source: "bun".into(),
            runnable: true,
            error: None,
            exited_with_error: false,
            is_path_default: true,
        };
        assert!(plan_selected_tool_update("omp", &install).is_none());
        for present in [false, true] {
            if present {
                std::fs::write(&launcher, b"MZfixture").unwrap();
            }
            assert!(
                checked_update_command("omp", std::slice::from_ref(&install), None)
                    .unwrap()
                    .contains("update")
            );
        }
        let mut native = install;
        native.path = root
            .path()
            .join("native/omp.exe")
            .to_string_lossy()
            .into_owned();
        native.source = "system".into();
        native.real = PathBuf::from(&native.path);
        for present in [false, true] {
            if present {
                std::fs::create_dir_all(native.real.parent().unwrap()).unwrap();
                std::fs::write(&native.real, b"MZfixture").unwrap();
            }
            assert!(checked_update_command("omp", std::slice::from_ref(&native), None).is_err());
        }
    }

    #[test]
    fn native_omp_process_has_literal_argv_and_no_shell_length_limit() {
        let root = tempfile::tempdir().unwrap();
        let home = root.path().join("home ^%PATH% '‘’“”");
        let launcher = home.join(if cfg!(windows) { "omp.exe" } else { "omp" });
        let inherited = std::ffi::OsString::from("x".repeat(9000));
        let command = omp_native_update_process(&launcher, &home, &inherited).unwrap();
        assert_eq!(command.get_program(), launcher.as_os_str());
        assert_eq!(
            command.get_args().collect::<Vec<_>>(),
            [std::ffi::OsStr::new("update")]
        );
        assert_eq!(command.get_current_dir(), Some(home.as_path()));
        let path = command
            .get_envs()
            .find(|(key, _)| *key == "PATH")
            .unwrap()
            .1
            .unwrap();
        assert!(path.to_string_lossy().ends_with(&"x".repeat(9000)));
    }

    #[cfg(windows)]
    #[test]
    fn windows_omp_update_preserves_literal_percent_and_selected_path() {
        let root = tempfile::tempdir().unwrap();
        let home = root.path().join("home ^%PATH% '‘’“”");
        let chosen = home.join("chosen%PATH%").join("omp.exe");
        let default = root.path().join("Tools & Utilities");
        std::fs::create_dir_all(chosen.parent().unwrap()).unwrap();
        std::fs::create_dir_all(&default).unwrap();
        // The WSL2 nightly deliberately puts TEMP/TMP on a UNC share. MSVC's
        // manifest linker needs native storage; execution below still uses UNC.
        let native_build = [
            std::env::var_os("RUNNER_TEMP").map(PathBuf::from),
            std::env::var_os("LOCALAPPDATA").map(|p| PathBuf::from(p).join("Temp")),
            std::env::var_os("SystemRoot").map(|p| PathBuf::from(p).join("Temp")),
        ]
        .into_iter()
        .flatten()
        .map(|path| windows_shell_compatible_path(&path))
        .filter(|path| path.is_absolute() && !path.to_string_lossy().starts_with("\\\\"))
        .find_map(|path| {
            tempfile::Builder::new()
                .prefix("ccs_omp_native_")
                .tempdir_in(path)
                .ok()
        })
        .expect(
            "a writable native Windows temporary directory is required for the fixture compiler",
        );
        let source = native_build.path().join("fixture.rs");
        let executable = native_build.path().join("omp.exe");
        std::fs::write(
            &source,
            r#"fn main() {
            println!("{}", std::env::current_exe().unwrap().display());
            println!("{}", std::env::current_dir().unwrap().display());
            println!("{}", std::env::var("PATH").unwrap());
            std::process::exit(7);
        }"#,
        )
        .unwrap();
        let compiler =
            std::process::Command::new(std::env::var_os("RUSTC").unwrap_or_else(|| "rustc".into()))
                .arg(&source)
                .arg("-o")
                .arg(&executable)
                .current_dir(native_build.path())
                .env("TEMP", native_build.path())
                .env("TMP", native_build.path())
                .output()
                .unwrap();
        assert!(compiler.status.success(), "{compiler:?}");
        std::fs::copy(&executable, &chosen).unwrap();
        let quoted_default = format!("\"{}\"", default.display());
        let path = format!(
            "{};{}",
            quoted_default,
            std::env::var("PATH").unwrap_or_default()
        );
        let output = omp_native_update_process(&chosen, &home, std::ffi::OsStr::new(&path))
            .unwrap()
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(7), "{output:?}");
        let stdout = String::from_utf8_lossy(&output.stdout);
        let lines: Vec<_> = stdout.lines().collect();
        let normalized = |path: &Path| {
            windows_shell_compatible_path(path)
                .to_string_lossy()
                .to_ascii_lowercase()
        };
        assert_eq!(normalized(Path::new(lines[0])), normalized(&chosen));
        assert_eq!(normalized(Path::new(lines[1])), normalized(&home));
        assert!(lines[2].starts_with(&format!("{};", chosen.parent().unwrap().display())));
        assert!(lines[2].contains(&quoted_default));
    }

    #[cfg(unix)]
    #[test]
    fn linked_npm_native_omp_keeps_its_verified_package_owner() {
        use std::os::unix::fs::{symlink, PermissionsExt};
        let root = tempfile::tempdir().unwrap();
        let package = root.path().join("linked-package");
        let prefix = root.path().join("prefix");
        let launcher = prefix.join("bin/omp");
        let real = package.join("omp");
        let owner = prefix.join("lib/node_modules/@oh-my-pi/pi-coding-agent");
        std::fs::create_dir_all(&package).unwrap();
        std::fs::create_dir_all(launcher.parent().unwrap()).unwrap();
        std::fs::create_dir_all(owner.parent().unwrap()).unwrap();
        std::fs::write(
            package.join("package.json"),
            r#"{"name":"@oh-my-pi/pi-coding-agent","version":"1.0.0"}"#,
        )
        .unwrap();
        std::fs::write(&real, b"\x7fELFfixture").unwrap();
        symlink(&package, &owner).unwrap();
        symlink(&real, &launcher).unwrap();
        let npm = prefix.join("bin/npm");
        std::fs::write(&npm, "#!/bin/sh\nexit 0\n").unwrap();
        std::fs::set_permissions(&npm, std::fs::Permissions::from_mode(0o755)).unwrap();
        let real = real.canonicalize().unwrap();
        assert!(npm_global_package("omp", &launcher, &real, false).is_some());
        assert!(!is_omp_standalone_install(&launcher, &real));
        let (source, command) =
            selected_tool_update_command("omp", &launcher, &real, false, None, None).unwrap();
        assert_eq!(source, "npm");
        assert!(command.contains("@oh-my-pi/pi-coding-agent@latest"));
        assert!(command.contains("--prefix"), "{command}");
        let project_link = root.path().join("project/node_modules/.bin/omp");
        std::fs::create_dir_all(project_link.parent().unwrap()).unwrap();
        symlink(&real, &project_link).unwrap();
        assert!(npm_global_package("omp", &project_link, &real, false).is_none());
        assert!(!is_omp_standalone_install(&project_link, &real));
        assert!(
            selected_tool_update_command("omp", &project_link, &real, false, None, None).is_none()
        );
        let proxy = root.path().join("proxy/bin/omp");
        std::fs::create_dir_all(proxy.parent().unwrap()).unwrap();
        symlink(&project_link, &proxy).unwrap();
        assert!(!is_omp_standalone_install(&proxy, &real));
        std::fs::remove_file(&proxy).unwrap();
        symlink(&launcher, &proxy).unwrap();
        assert!(!is_omp_standalone_install(&proxy, &real));
        std::fs::remove_file(&proxy).unwrap();
        symlink("../../prefix/bin/omp", &proxy).unwrap();
        assert!(!is_omp_standalone_install(&proxy, &real));
        let directory_proxy = root.path().join("directory-proxy");
        symlink(project_link.parent().unwrap(), &directory_proxy).unwrap();
        assert!(!is_omp_standalone_install(
            &directory_proxy.join("omp"),
            &real
        ));
    }

    #[test]
    fn distro_omp_binaries_do_not_use_standalone_release_metadata() {
        for path in [
            "/usr/bin/omp",
            "/usr/lib/omp/omp",
            "/bin/omp",
            "/usr/share/omp/omp",
        ] {
            assert!(omp_distro_owned_path(Path::new(path)));
        }
        for path in ["/usr/local/bin/omp", "/home/me/custom/bin/omp"] {
            assert!(!omp_distro_owned_path(Path::new(path)));
        }
    }

    #[test]
    fn omp_binary_release_detection_supports_custom_installer_directories() {
        let root = tempfile::tempdir().unwrap();
        for (directory, expected) in [
            (".local/bin", true),
            ("custom/bin", true),
            ("Cellar/omp/1/bin", false),
            ("lib/node_modules/omp", false),
            ("AppData/Local/mise/installs/omp/bin", false),
            ("nix/store/omp/bin", false),
            ("scoop/shims", false),
            ("scoop/apps/oh-my-pi/current", false),
        ] {
            let entry =
                root.path()
                    .join(directory)
                    .join(if cfg!(windows) { "omp.exe" } else { "omp" });
            std::fs::create_dir_all(entry.parent().unwrap()).unwrap();
            std::fs::write(&entry, b"\x7fELFfixture").unwrap();
            let real = entry.canonicalize().unwrap();
            assert_eq!(
                is_omp_standalone_install(&entry, &real),
                expected,
                "{directory}"
            );
            if expected {
                for extension in ["bunx", "shim"] {
                    std::fs::write(entry.with_extension(extension), b"manager shim metadata")
                        .unwrap();
                    assert!(!is_omp_standalone_install(&entry, &real));
                    std::fs::remove_file(entry.with_extension(extension)).unwrap();
                }
            }
            if expected {
                let install = ToolInstallation {
                    path: entry.to_string_lossy().into_owned(),
                    real: real.clone(),
                    version: Some("1.0.0".into()),
                    source: "system".into(),
                    runnable: true,
                    error: None,
                    exited_with_error: false,
                    is_path_default: false,
                };
                let plan = plan_selected_tool_update("omp", &install)
                    .expect("secondary native copy must have a reviewed update plan");
                assert_eq!(plan.path, install.path);
                assert_eq!(plan.real_path, real.to_string_lossy());
                assert_eq!(plan.source, "curl");
                assert!(plan.command.contains(entry.to_str().unwrap()));
                assert!(!plan.command.contains("--stable") && !plan.command.contains("--canary"));
            }
            std::fs::write(&entry, b"#!/bin/sh\n").unwrap();
            assert!(!is_omp_standalone_install(&entry, &real));
        }
    }

    #[cfg(unix)]
    #[test]
    fn selected_npm_updates_match_the_reviewed_package_and_repair_mode() {
        let fixture = tempfile::tempdir().unwrap();
        let bin = fixture.path().join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::write(bin.join("npm"), "").unwrap();

        for (tool, package, repair) in [
            ("codex", "@openai/codex", true),
            ("opencode", OPENCODE_V2_NPM_PACKAGE, false),
            ("openclaw", "openclaw", false),
        ] {
            let package_dir = fixture.path().join("lib/node_modules").join(package);
            std::fs::create_dir_all(&package_dir).unwrap();
            std::fs::write(
                package_dir.join("package.json"),
                serde_json::json!({"name": package, "version": "2.0.0"}).to_string(),
            )
            .unwrap();
            let script = package_dir.join("cli.js");
            std::fs::write(&script, "").unwrap();
            let launcher = bin.join(tool);
            std::os::unix::fs::symlink(&script, &launcher).unwrap();
            let real = script.canonicalize().unwrap();
            let (_, command) =
                selected_tool_update_command(tool, &launcher, &real, repair, None, None).unwrap();
            if tool == "openclaw" {
                assert!(command.contains("update --yes"));
                let (_, pinned) = selected_tool_update_command(
                    tool,
                    &launcher,
                    &real,
                    false,
                    Some("2026.12.1"),
                    None,
                )
                .unwrap();
                assert!(pinned.contains("--tag '2026.12.1'"));
                assert!(!pinned.contains("install -g"));
                continue;
            }
            assert!(command.contains(&format!("{package}@latest")));
            let (_, pinned) =
                selected_tool_update_command(tool, &launcher, &real, repair, Some("2.1.4"), None)
                    .unwrap();
            assert!(pinned.contains(&format!("{package}@2.1.4")));
            assert!(!pinned.contains(&format!("{package}@latest")));

            if repair {
                assert!(
                    command.contains("/lib/node_modules/@openai/.cc-switch-codex-repair.XXXXXXXX")
                );
                let probe = command.find(r#""$probe/bin/codex" --version"#).unwrap();
                let uninstall = command.find("uninstall -g --prefix").unwrap();
                assert!(probe < uninstall);
                assert!(command[probe..uninstall].contains("&&"));
                assert_eq!(command.matches("--prefix").count(), 3);
                assert!(command[uninstall..].contains(r#"--offline --cache "$probe/cache""#));
            } else {
                assert!(command.contains("--allow-scripts=@opencode/cli"));
                assert!(!command.contains("--allow-scripts=opencode-ai"));
            }
        }
    }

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

        #[cfg(unix)]
        {
            let alias_root = dir.path().join("legacy-alias");
            std::fs::create_dir_all(&alias_root).unwrap();
            std::os::unix::fs::symlink(&bin_dir, alias_root.join("bin")).unwrap();
            let alias = alias_root.join("bin/pi");
            assert!(is_pi_managed_install(alias.to_str().unwrap()));
            assert!(tool_discovery::additional_script_install(
                "pi", &alias, &entry
            ));
            assert!(
                selected_tool_update_command("pi", &alias, &entry, false, None, None).is_some()
            );
        }

        // Preserve the legacy parser's single-BOM acceptance boundary.
        std::fs::write(
            install_dir.join("managed-install.json"),
            "\u{feff}\u{feff}{\"kind\":\"pi-managed-install\"}",
        )
        .unwrap();
        assert!(!is_pi_managed_install(&entry_str));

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
    #[serial_test::serial]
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

        let desktop = install("desktop/opencode-cli.exe", "desktop", false);
        let prefix = tempfile::tempdir().unwrap();
        let bin = if cfg!(windows) {
            prefix.path().to_owned()
        } else {
            prefix.path().join("bin")
        };
        std::fs::create_dir_all(&bin).unwrap();
        let launcher = bin.join(if cfg!(windows) {
            "opencode.cmd"
        } else {
            "opencode"
        });
        std::fs::write(&launcher, "").unwrap();
        std::fs::write(bin.join(if cfg!(windows) { "npm.cmd" } else { "npm" }), "").unwrap();
        let standalone = install(launcher.to_str().unwrap(), "npm", true);
        let UpdateCommand::Anchored(command) =
            resolve_update_command("opencode", &[desktop, standalone])
        else {
            panic!("expected an update anchored to the standalone installation");
        };
        assert!(command.contains(bin.to_str().unwrap()));
        assert!(!command.contains("opencode-cli.exe"));

        let home = crate::test_support::TempUserHome::new();
        let agy_bin = home
            .path()
            .join(".gemini")
            .join("bin")
            .join(if cfg!(windows) { "agy.exe" } else { "agy" });
        std::fs::create_dir_all(agy_bin.parent().unwrap()).unwrap();
        std::fs::write(&agy_bin, b"MZ\x90\x00").unwrap();
        assert!(plan_selected_tool_update(
            "agy",
            &install(agy_bin.to_str().unwrap(), "desktop", true)
        )
        .is_none());

        let home = crate::test_support::TempUserHome::new();
        let agy_bin = home
            .path()
            .join(".gemini")
            .join("bin")
            .join(if cfg!(windows) { "agy.exe" } else { "agy" });
        std::fs::create_dir_all(agy_bin.parent().unwrap()).unwrap();
        std::fs::write(&agy_bin, b"MZ\x90\x00").unwrap();
        assert!(plan_selected_tool_update(
            "agy",
            &install(agy_bin.to_str().unwrap(), "desktop", true)
        )
        .is_none());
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
            if id == "step" {
                assert!(
                    update.is_empty(),
                    "step must not fall back to bare unverified update command: {update}"
                );
            } else {
                assert!(!update.is_empty(), "{id}: empty update fallback");
            }
            #[cfg(not(target_os = "windows"))]
            assert!(
                !update.contains("pip"),
                "{id}: update fallback must not invoke pip: {update}"
            );

            #[cfg(not(target_os = "windows"))]
            let shell = LifecycleCommandShell::Posix;
            #[cfg(target_os = "windows")]
            let shell = LifecycleCommandShell::WindowsBatch;

            if !prefers_official_update(id, shell) && !matches!(id, "hermes" | "agy" | "step") {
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
                    if id == "step" && matches!(action, ToolLifecycleAction::Update) {
                        assert!(
                            wsl_tool_action_shell_command(id, action).is_none(),
                            "step must not expose a bare static WSL update fallback"
                        );
                        continue;
                    }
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
        assert_eq!(spec.display_name, "WorkBuddy Code");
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
    fn step_lifecycle_commands_use_official_installer_and_preserve_custom_install_dir() {
        assert_eq!(
            normalize_requested_tools(&["unsupported".into(), "step".into()]),
            vec!["step"]
        );
        let s = tool_spec("step");
        assert_eq!(s.display_name, "Step Code");
        assert_eq!((s.npm_package, s.npm_install_command()), (None, None));
        assert_eq!(s.official_update_args, Some("update"));

        let posix = posix_install_command_for("step");
        assert_eq!(posix, STEP_INSTALL_UNIX);
        assert!(posix.contains("static-openapi.stepfun.com/stepcode/install.sh"));
        assert!(!posix.contains("npm"));

        // Never fall back to bare unverified `step update`.
        for sh in [
            LifecycleCommandShell::Posix,
            LifecycleCommandShell::WindowsBatch,
        ] {
            let cmd = tool_action_shell_command_for_shell("step", ToolLifecycleAction::Update, sh);
            assert_eq!(cmd, None);
        }
        assert_eq!(
            resolve_update_command("step", &[]),
            UpdateCommand::Unmanaged
        );

        let inst = |p: &str, v: &str, d: bool| ToolInstallation {
            path: p.into(),
            version: Some(v.into()),
            runnable: true,
            error: None,
            exited_with_error: false,
            source: "system".into(),
            is_path_default: d,
            real: p.into(),
        };
        let resolve = |xs: &[ToolInstallation], env: Option<&str>| {
            step_anchored_command_for_installs(xs, env.map(std::ffi::OsStr::new))
        };
        let (def, opt) = ("/Users/me/.stepcode/bin/step", "/opt/stepcode/bin/step");
        let small = || inst("/usr/local/bin/step", "Smallstep CLI/0.27.4", true);
        assert_eq!(resolve(&[small()], None), None);
        assert!(plan_selected_tool_update("step", &small()).is_none());
        let unknown = inst(opt, "unknown", true);
        assert_eq!(resolve(std::slice::from_ref(&unknown), None), None);
        assert!(plan_selected_tool_update("step", &unknown).is_none());

        let win_def = r"C:\Users\me\.stepcode\bin\step.exe";
        let win_opt = r"D:\tools\stepcode\step.exe";
        let cases = [
            (def, def, None),
            ("/Users/me/.local/bin/step", def, None),
            (win_def, r"\\?\C:\Users\me\.stepcode\bin\step.exe", None),
            (opt, opt, Some("/opt/stepcode/bin")),
            (
                win_opt,
                r"\\?\D:\tools\stepcode\step.exe",
                Some(r"D:\tools\stepcode"),
            ),
        ];
        for (bin, real, exp) in cases {
            assert_eq!(step_custom_install_dir(bin, real).as_deref(), exp);
        }

        #[cfg(not(target_os = "windows"))]
        {
            let def_cmd = Some("/Users/me/.stepcode/bin/step update");
            let opt_cmd =
                Some("STEP_INSTALL_DIR='/opt/stepcode/bin' /opt/stepcode/bin/step update");
            let pin_def = Some(
                "STEP_INSTALL_DIR='/Users/me/.stepcode/bin' /Users/me/.stepcode/bin/step update",
            );
            let d = || inst(def, "0.4.2", false);
            let o = || inst(opt, "0.4.2", false);
            // Mixed PATH skips Smallstep; STEP_INSTALL_DIR prefers matching binary and always injects dir.
            assert_eq!(resolve(&[small(), d()], None).as_deref(), def_cmd);
            assert_eq!(
                resolve(&[d(), o()], Some("/opt/stepcode/bin")).as_deref(),
                opt_cmd
            );
            assert_eq!(resolve(&[d()], Some("/opt/other/bin")).as_deref(), pin_def);
        }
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

    #[cfg(not(target_os = "windows"))]
    #[test]
    fn opencode_v2_npm_upgrade_keeps_the_selected_package() {
        let bin = "/home/test/.nvm/versions/node/v24/bin/opencode";
        let real = "/home/test/.nvm/versions/node/v24/lib/node_modules/@opencode/cli/bin/opencode";
        let command = anchored_command_from_paths("opencode", bin, real).unwrap();
        assert!(command.contains("npm_config_allow_scripts=@opencode/cli"));
        assert!(command.contains("npm i -g @opencode/cli@latest"));
        assert!(!command.contains("opencode-ai"));
    }

    #[cfg(not(target_os = "windows"))]
    #[test]
    fn step_anchored_update_quotes_posix_shell_metacharacters_without_spaces() {
        let bin = "/Users/o'brien/$(false)/bin/step";
        let cmd = step_anchored_update_command_with_dir(bin, Some("/Users/o'brien/$(false)/bin"))
            .unwrap();
        assert_eq!(
            cmd,
            "STEP_INSTALL_DIR='/Users/o'\"'\"'brien/$(false)/bin' '/Users/o'\"'\"'brien/$(false)/bin/step' update"
        );
    }

    /// `.shim` 解析：scoop 复制的 shim.exe 与它同名同目录的那份文本文件。清单覆盖
    /// 引号 / 无引号、CRLF、BOM、`args =` 行、scoop 根目录自身含 `apps` 段、app 名与
    /// 命令名不同，以及认不出的形态（认不出必须返回 None，不许猜）。
    #[test]
    fn scoop_app_parsed_from_shim_text() {
        let cases: [(&str, Option<&str>); 12] = [
            // scoop 当前写法：一行 `path = "<真身>"`，引号内经 current junction 指向版本目录
            (
                "path = \"D:\\settings\\Scoop\\apps\\claude-code\\current\\claude.exe\"\r\n",
                Some("claude-code"),
            ),
            // PowerShell 5.1 的 Set-Content -Encoding UTF8 会带 BOM（旧版本 scoop）
            (
                "\u{feff}path = \"C:\\scoop\\apps\\codex\\current\\codex.exe\"\r\n",
                Some("codex"),
            ),
            // `scoop shim add` / 带参数的 shim 会多一行 `args = ...`
            (
                "path = \"C:/scoop/apps/pi-coding-agent/current/pi.exe\"\r\nargs = --foo\r\n",
                Some("pi-coding-agent"),
            ),
            // 无引号
            (
                "path = D:\\scoop\\apps\\oh-my-pi\\current\\omp.exe\n",
                Some("oh-my-pi"),
            ),
            // app 名与命令名不同（实测 opencode2 / oh-my-pi / claude-code）
            (
                "path = \"D:\\scoop\\apps\\opencode2\\current\\opencode.exe\"\r\n",
                Some("opencode2"),
            ),
            // scoop 根目录自己就叫 apps：只能认 `<app>` 后紧跟 current 的那个窗口
            (
                "path = \"D:\\apps\\Scoop\\apps\\oh-my-pi\\current\\omp.exe\"\r\n",
                Some("oh-my-pi"),
            ),
            // 目录形态（shim 指向 current 本身）
            (
                "path = \"D:\\scoop\\apps\\gemini-cli\\current\"\r\n",
                Some("gemini-cli"),
            ),
            // 版本目录 / NO_JUNCTION 布局：没有 current 段，认不出就交回既有判定
            (
                "path = \"D:\\scoop\\apps\\codex\\0.170.0\\codex.exe\"\r\n",
                None,
            ),
            // npm 全局包的入口：不是 scoop app
            (
                "path = \"C:\\Users\\me\\AppData\\Roaming\\npm\\codex.cmd\"\r\n",
                None,
            ),
            // scoop 自带 node 下 npm i -g 的入口：解析只能说「文件属于 apps\nodejs24」，
            // 真正拦住它的是 `scoop_shim_app` 要求同名 `.shim` 存在（见 fs 测试）。
            (
                "path = \"D:\\scoop\\apps\\nodejs24\\current\\bin\\dsh.cmd\"\r\n",
                Some("nodejs24"),
            ),
            // 只有 args 行 / 空内容
            ("args = --foo\r\n", None),
            ("", None),
        ];
        for (text, expected) in cases {
            assert_eq!(
                scoop_app_from_shim_text(text).as_deref(),
                expected,
                "{text:?}"
            );
        }
        // `pathology = x` 不能当成 path 行
        assert_eq!(scoop_app_from_shim_text("pathology = x\n"), None);
    }

    /// 全局根判定：默认 `%ProgramData%\scoop` / `SCOOP_GLOBAL` 覆盖 / 本地 root 三条分支。
    #[test]
    fn scoop_shims_global_root_detection() {
        let program_data = Some(r"C:\ProgramData");
        // 默认全局根 = %ProgramData%\scoop；ProgramData 不在 C: 也跟着走
        assert!(scoop_shims_is_global(
            r"C:\ProgramData\scoop\shims",
            None,
            program_data
        ));
        assert!(scoop_shims_is_global(
            r"D:\global\scoop\shims",
            None,
            Some(r"D:\global\")
        ));
        // 用户本地 root / 自定义 SCOOP root 都不是全局：不带 -g
        assert!(!scoop_shims_is_global(
            r"C:\Users\me\scoop\shims",
            None,
            program_data
        ));
        assert!(!scoop_shims_is_global(
            r"D:\apps\Scoop\shims",
            None,
            program_data
        ));
        // SCOOP_GLOBAL 一旦设置就顶替默认全局根：两边都按它判
        assert!(scoop_shims_is_global(
            r"D:\scoop-global\shims",
            Some(r"D:\scoop-global"),
            program_data
        ));
        assert!(!scoop_shims_is_global(
            r"C:\ProgramData\scoop\shims",
            Some(r"D:\scoop-global"),
            program_data
        ));
        // 大小写 / 分隔符 / 尾部斜杠 / env 里的引号都不影响判定
        assert!(scoop_shims_is_global(
            "c:/PROGRAMDATA/Scoop/shims/",
            None,
            program_data
        ));
        assert!(scoop_shims_is_global(
            r"C:\ProgramData\scoop\shims",
            Some("\"C:\\ProgramData\\scoop\" "),
            None
        ));
        // ProgramData 缺失时按 Windows 默认位置兜底
        assert!(scoop_shims_is_global(
            r"C:\ProgramData\scoop\shims",
            None,
            None
        ));
        // 空 / 相对路径判不出全局：不误加 -g
        assert!(!scoop_shims_is_global("shims", None, program_data));
        assert!(!scoop_shims_is_global("", None, program_data));
        // 空白 SCOOP_GLOBAL 视为未设置（scoop 不认空值）
        assert!(scoop_shims_is_global(
            r"C:\ProgramData\scoop\shims",
            Some("  "),
            program_data
        ));
    }

    /// app 名白名单：合法名放行，非法名一律拒（它们会被拼进 batch 命令行）。
    #[test]
    fn scoop_app_name_whitelist() {
        for app in ["claude-code", "oh-my-pi", "opencode2", "node.js", "a_b-c.1"] {
            assert!(is_scoop_app_name(app), "{app}");
        }
        for app in [
            "",
            " ",
            "claude code",
            "a&b",
            "a;b",
            "$app",
            "a\"b",
            "a'b",
            "..",
            "a..b",
            "中文",
            "a/b",
            "a\\b",
            "a|b",
            "a>b",
            "a<b",
            "a%b",
            "-g",
            "a\nb",
        ] {
            assert!(!is_scoop_app_name(app), "{app:?}");
        }
    }

    #[cfg(target_os = "windows")]
    mod windows {
        use super::super::*;

        /// env 是进程级的：改 `SCOOP` / `SCOOP_GLOBAL` 的用例得串行，否则互相看到
        /// 对方临时塞的值（一个要 `-g`、一个不要，会随机红）。
        static SCOOP_ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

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

            let (_dir, sub, bin_path) = setup_sibling("v22.19.0", "mcode.cmd", &["npm.cmd"]);
            let npm = win_quote_path_for_batch(&format!("{}\\npm.cmd", sub.to_string_lossy()));
            assert_eq!(
                anchored_command_from_paths("mcode", &bin_path, &bin_path).as_deref(),
                Some(
                    format!(
                        "{npm} i -g @minimax-ai/code@latest{}",
                        tool_spec("mcode").npm_install_args
                    )
                    .as_str()
                )
            );

            // Standalone CLI without sibling manager falls back to self-update only.
            let (_dir, _sub, bin_path) = setup_sibling("", "claude.cmd", &[]);
            assert_eq!(
                anchored_command_from_paths("claude", &bin_path, &bin_path).as_deref(),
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

            let step_def = r"C:\Users\me\.stepcode\bin\step.exe";
            assert_eq!(
                anchored_command_from_paths("step", step_def, step_def).as_deref(),
                Some(r"C:\Users\me\.stepcode\bin\step.exe update")
            );
            let step_custom = r"C:\Users\o'brien\step tools\step.exe";
            let step_real = r"\\?\C:\Users\o'brien\step tools\step.exe";
            let step_cmd = anchored_command_from_paths("step", step_custom, step_real).unwrap();
            let exp_step = powershell_encoded_command(
                "$env:STEP_INSTALL_DIR = 'C:\\Users\\o''brien\\step tools'; & 'C:\\Users\\o''brien\\step tools\\step.exe' update; exit $LASTEXITCODE",
            );
            assert_eq!(
                step_cmd.split_once("-EncodedCommand ").map(|(_, e)| e),
                Some(exp_step.as_str())
            );
            assert!(!step_cmd.contains("npm"), "{step_cmd}");
        }

        #[test]
        fn windows_full_batch_line_for_percent_path_uses_quadruple_escape() {
            let (_dir, sub, bin_path) = setup_sibling("path%foo%", "codex.cmd", &["npm.cmd"]);
            let anchored = anchored_command_from_paths("codex", &bin_path, &bin_path).unwrap();
            let batch_line = format!("call {anchored}");
            let npm_full = format!("{}\\npm.cmd", sub.to_string_lossy());
            assert_eq!(
                batch_line,
                format!(
                    "call {} i -g @openai/codex@latest",
                    win_quote_path_for_batch(&npm_full)
                )
            );
            assert!(batch_line.contains("%%%%foo%%%%"), "{batch_line}");
            assert!(!batch_line.contains("path%foo%"), "{batch_line}");
        }

        /// 造一个 scoop 布局：`<root>\shims\<cmd>.exe`（MZ 头，等同 scoop 复制的 shim.exe）
        /// 加同名的 `.shim` 与 sibling `npm.cmd`（scoop 的 node app 会留下它）。scoop 只给
        /// exe 目标写 `.shim`（lib/core.ps1 的 shim 函数），内容一行 `path = "<真身>"`，
        /// 真身形如 `<root>\apps\<app>\current\<cmd>.exe`。
        fn setup_scoop_shim(
            app: &str,
            cmd: &str,
            with_scoop_cli: bool,
        ) -> (tempfile::TempDir, String, String) {
            let dir = tempfile::tempdir().unwrap();
            let shims = dir.path().join("shims");
            std::fs::create_dir_all(&shims).unwrap();
            let launcher = shims.join(format!("{cmd}.exe"));
            std::fs::write(&launcher, [0x4d, 0x5a, 0x90, 0x00]).unwrap();
            let target = dir
                .path()
                .join("apps")
                .join(app)
                .join("current")
                .join(format!("{cmd}.exe"));
            std::fs::write(
                shims.join(format!("{cmd}.shim")),
                format!("path = \"{}\"\r\n", target.display()),
            )
            .unwrap();
            std::fs::write(shims.join("npm.cmd"), "").unwrap();
            let scoop = shims.join("scoop.cmd");
            if with_scoop_cli {
                std::fs::write(&scoop, "").unwrap();
            }
            (
                dir,
                launcher.to_string_lossy().to_string(),
                scoop.to_string_lossy().to_string(),
            )
        }

        /// 真实的全局布局：shim 在全局 root 的 `shims` 里（那里**没有** `scoop.cmd`——
        /// scoop 只给 app 写 shim），scoop 本体只装在本地 root 的 `shims` 里。
        /// 返回（全局 root, 本地 root, 全局 shim 路径, 本地 scoop.cmd 路径）。
        fn setup_scoop_global_layout(
            app: &str,
            cmd: &str,
        ) -> (tempfile::TempDir, tempfile::TempDir, String, String) {
            let global = tempfile::tempdir().unwrap();
            let local = tempfile::tempdir().unwrap();
            let shims = global.path().join("shims");
            std::fs::create_dir_all(&shims).unwrap();
            let launcher = shims.join(format!("{cmd}.exe"));
            std::fs::write(&launcher, [0x4d, 0x5a, 0x90, 0x00]).unwrap();
            let target = global
                .path()
                .join("apps")
                .join(app)
                .join("current")
                .join(format!("{cmd}.exe"));
            std::fs::write(
                shims.join(format!("{cmd}.shim")),
                format!("path = \"{}\"\r\n", target.display()),
            )
            .unwrap();
            let local_scoop = local.path().join("shims").join("scoop.cmd");
            std::fs::create_dir_all(local_scoop.parent().unwrap()).unwrap();
            std::fs::write(&local_scoop, "").unwrap();
            (
                global,
                local,
                launcher.to_string_lossy().to_string(),
                local_scoop.to_string_lossy().to_string(),
            )
        }

        fn tool_install(path: &str) -> ToolInstallation {
            ToolInstallation {
                path: path.to_string(),
                version: Some("1.0.0".to_string()),
                runnable: true,
                error: None,
                exited_with_error: false,
                source: infer_install_source(Path::new(path)).to_string(),
                is_path_default: true,
                real: Path::new(path).to_path_buf(),
            }
        }

        fn codex_npm_install(subdir: &str) -> (tempfile::TempDir, PathBuf, ToolInstallation) {
            let (dir, bin, launcher) = setup_sibling(subdir, "codex.cmd", &["npm.cmd"]);
            let package = bin.join("node_modules/@openai/codex");
            std::fs::create_dir_all(&package).unwrap();
            std::fs::write(
                package.join("package.json"),
                r#"{"name":"@openai/codex","version":"1.0.0"}"#,
            )
            .unwrap();
            std::fs::write(
                &launcher,
                "@rem node_modules/@openai/codex/bin/codex.js\r\n@echo codex-cli 1.0.0\r\n",
            )
            .unwrap();
            (dir, bin, tool_install(&launcher))
        }

        #[test]
        fn codex_npm_update_waits_for_the_platform_package() {
            let (_dir, bin, install) = codex_npm_install("nvm/Node 测试");
            std::fs::write(bin.join("npm.cmd"), concat!(
                "@echo off\r\n",
                "if not \"%~1\"==\"view\" exit /b 2\r\n",
                "if \"%~2\"==\"@openai/codex@latest\" (\r\n",
                "echo {\"@openai/codex-win32-x64\":\"npm:@openai/codex@2.0.0-platform\",\"@openai/codex-win32-arm64\":\"npm:@openai/codex@2.0.0-platform\"}\r\n",
                "exit /b 0\r\n)\r\n",
                "if not \"%~2\"==\"@openai/codex@2.0.0-platform\" exit /b 3\r\n",
                "echo {\"error\":{\"code\":\"E404\"}}\r\nexit /b 1\r\n"
            )).unwrap();
            let error =
                checked_update_command("codex", std::slice::from_ref(&install), None).unwrap_err();
            assert_eq!(error, "CODEX_PLATFORM_PACKAGE_UNAVAILABLE");
            // Failure to reach the registry must leave the original command available.
            std::fs::write(
                bin.join("npm.cmd"),
                "@echo {\"error\":{\"code\":\"ENOTFOUND\"}}\r\n@exit /b 1\r\n",
            )
            .unwrap();
            assert!(checked_update_command("codex", &[install], None).is_ok());
        }

        #[test]
        fn codex_npm_update_checks_both_specs_with_the_selected_prefix() {
            let (_a, default_bin, default) = codex_npm_install("default");
            let (_b, bin, mut selected) = codex_npm_install(r"nvm\Node 测试");
            selected.is_path_default = false;
            let plan =
                plan_selected_tool_update_for_version("codex", &selected, Some("2.0.0")).unwrap();
            let plan = matching_tool_update_plan("codex", &[default, selected], &plan).unwrap();
            std::fs::write(default_bin.join("npm.cmd"), "@echo called>\"%~dp0called\"").unwrap();
            // Simulate two registries: only the selected prefix lacks the platform version.
            std::fs::write(bin.join("npm.cmd"), concat!(
                "@echo off\r\n",
                "if not \"%~1\"==\"view\" exit /b 2\r\n",
                "set \"query=%~2 %~3\"\r\n",
                "set \"registry=default\"\r\n",
                ":options\r\n",
                "if \"%~1\"==\"\" goto respond\r\n",
                "if \"%~1\"==\"--prefix\" if /i \"%~f2\\\"==\"%~dp0\" set \"registry=selected\"\r\n",
                "shift /1\r\ngoto options\r\n",
                ":respond\r\n",
                "echo %registry% %query%>>\"%~dp0queries\"\r\n",
                "if \"%query%\"==\"@openai/codex@2.0.0 optionalDependencies\" (\r\n",
                "echo {\"@openai/codex-win32-x64\":\"npm:@openai/codex@2.0.0-win32\",\"@openai/codex-win32-arm64\":\"npm:@openai/codex@2.0.0-win32\"}\r\n",
                "exit /b 0\r\n)\r\n",
                "if \"%registry%\"==\"selected\" (\r\n",
                "echo {\"error\":{\"code\":\"E404\"}}\r\nexit /b 1\r\n)\r\n",
                "echo \"2.0.0-win32\"\r\n"
            )).unwrap();
            let result = tool_node_requirement::check_codex_platform_package(&plan);
            assert!(!default_bin.join("called").exists());
            assert_eq!(
                std::fs::read_to_string(bin.join("queries"))
                    .unwrap()
                    .lines()
                    .collect::<Vec<_>>(),
                [
                    "selected @openai/codex@2.0.0 optionalDependencies",
                    "selected @openai/codex@2.0.0-win32 version"
                ]
            );
            assert_eq!(result.unwrap_err(), "CODEX_PLATFORM_PACKAGE_UNAVAILABLE");
        }

        /// #9789：scoop 渠道必须走 `scoop update <app>`。app 名取自 `.shim` 的真身路径
        /// （claude → claude-code、omp → oh-my-pi），不能从命令名猜；有 official_update
        /// 的工具（claude / omp）不得先跑自更新——它们的自更新本质是 npm i -g。
        /// 安装清单没列 scoop 的工具（omp / pi / kimi 等）同样要能升级。
        #[test]
        fn scoop_channel_updates_through_scoop_not_npm() {
            for (tool, app) in [
                ("claude", "claude-code"),
                ("opencode", "opencode"),
                ("omp", "oh-my-pi"),
                ("pi", "pi-coding-agent"),
                ("kimi", "kimi-code"),
                ("agy", "antigravity-cli"),
                ("copilot", "copilot-cli"),
                ("qoder", "qoder-cli"),
                ("grok", "grok-cli"),
            ] {
                let (_dir, bin, scoop) = setup_scoop_shim(app, tool, true);
                let expected = format!("{} update {app}", win_quote_path_for_batch(&scoop));
                assert_eq!(
                    anchored_command_from_paths(tool, &bin, &bin).as_deref(),
                    Some(expected.as_str()),
                    "{tool}"
                );
                assert_eq!(
                    resolve_update_command(tool, &[tool_install(&bin)]),
                    UpdateCommand::Anchored(expected),
                    "{tool}"
                );
            }
        }

        #[test]
        fn scoop_selected_plan_updates_through_scoop_and_blocks_missing_cli() {
            let (_dir, bin, scoop) = setup_scoop_shim("claude-code", "claude", true);
            let plan = plan_selected_tool_update("claude", &tool_install(&bin)).unwrap();
            assert_eq!(plan.source, "scoop");
            assert_eq!(
                plan.command,
                format!("{} update claude-code", win_quote_path_for_batch(&scoop))
            );

            let (_dir, missing_bin, _scoop) = setup_scoop_shim("claude-code", "claude", false);
            assert!(plan_selected_tool_update("claude", &tool_install(&missing_bin)).is_none());

            let (_dir, omp_bin, scoop) = setup_scoop_shim("oh-my-pi", "omp", true);
            let plan = plan_selected_tool_update("omp", &tool_install(&omp_bin)).unwrap();
            assert_eq!(
                plan.command,
                format!("{} update oh-my-pi", win_quote_path_for_batch(&scoop))
            );
        }

        /// codex 没有 official_update：修前会直接落到 sibling npm（#7650 的回潮）。
        #[test]
        fn scoop_channel_updates_codex_through_scoop_not_npm() {
            let (_dir, bin, scoop) = setup_scoop_shim("codex", "codex", true);
            let command = resolve_update_command("codex", &[tool_install(&bin)]);
            let expected = format!("{} update codex", win_quote_path_for_batch(&scoop));
            assert_eq!(command, UpdateCommand::Anchored(expected.clone()));
            assert!(!expected.contains("npm"), "{expected}");
        }

        /// #7650 的护栏不能被削弱：认出是 scoop 但 `scoop.cmd` 不在时，既不回 npm
        /// 也不跑自更新，仍然走 unmanaged 提示（不执行）。
        #[test]
        fn scoop_owned_without_scoop_cli_stays_unmanaged() {
            for tool in ["claude", "codex", "omp"] {
                let (_dir, bin, _scoop) = setup_scoop_shim("claude-code", "claude", false);
                assert_eq!(
                    resolve_update_command(tool, &[tool_install(&bin)]),
                    UpdateCommand::Unmanaged,
                    "{tool}"
                );
            }
        }

        /// 本地安装：launcher 从 shim 同目录推导（scoop 本体就装在那儿），不带 `-g`。
        #[test]
        fn scoop_local_install_keeps_sibling_launcher_without_global_flag() {
            let (_dir, bin, scoop) = setup_scoop_shim("claude-code", "claude", true);
            let quoted = win_quote_path_for_batch(&scoop);
            for app in ["claude-code", "oh-my-pi", "opencode2", "node.js", "a_b-c.1"] {
                let expected = format!("{quoted} update {app}");
                assert_eq!(
                    scoop_update_command(&bin, app, false).as_deref(),
                    Some(expected.as_str()),
                    "{app}"
                );
            }
        }

        /// 维护者指出的真实全局布局：全局 shims 里**没有** `scoop.cmd`，scoop 本体只在
        /// 本地 root 的 shims。修前这里只能从 shim 同目录找 launcher → None → unmanaged，
        /// `-g` 那条分支永远走不到。
        #[test]
        fn scoop_global_install_uses_local_root_launcher() {
            let (global, local, bin, local_scoop) =
                setup_scoop_global_layout("claude-code", "claude");
            // 前提得真：全局 shims 里没有 scoop.cmd
            assert!(!global.path().join("shims").join("scoop.cmd").is_file());
            let _env = SCOOP_ENV_LOCK.lock().unwrap_or_else(|err| err.into_inner());
            let previous_scoop = std::env::var_os("SCOOP");
            let previous_global = std::env::var_os("SCOOP_GLOBAL");
            std::env::set_var("SCOOP", local.path());
            std::env::set_var("SCOOP_GLOBAL", global.path());
            let anchored = anchored_command_from_paths("claude", &bin, &bin);
            let resolved = resolve_update_command("claude", &[tool_install(&bin)]);
            match previous_scoop {
                Some(value) => std::env::set_var("SCOOP", value),
                None => std::env::remove_var("SCOOP"),
            }
            match previous_global {
                Some(value) => std::env::set_var("SCOOP_GLOBAL", value),
                None => std::env::remove_var("SCOOP_GLOBAL"),
            }
            let expected = format!(
                "{} update -g claude-code",
                win_quote_path_for_batch(&local_scoop)
            );
            assert_eq!(anchored.as_deref(), Some(expected.as_str()));
            assert_eq!(resolved, UpdateCommand::Anchored(expected));
        }

        /// 本地 root 的 launcher 解析：`SCOOP` 优先于 `%USERPROFILE%\scoop`；`SCOOP`
        /// 设了却是坏安装（没有 `scoop.cmd`）就只有 None，不偷偷回落。
        #[test]
        fn scoop_local_root_launcher_prefers_scoop_env() {
            let scoop_dir = tempfile::tempdir().unwrap();
            let home_dir = tempfile::tempdir().unwrap();
            let scoop_cmd = scoop_dir.path().join("shims").join("scoop.cmd");
            std::fs::create_dir_all(scoop_cmd.parent().unwrap()).unwrap();
            std::fs::write(&scoop_cmd, "").unwrap();
            let home_cmd = home_dir
                .path()
                .join("scoop")
                .join("shims")
                .join("scoop.cmd");
            std::fs::create_dir_all(home_cmd.parent().unwrap()).unwrap();
            std::fs::write(&home_cmd, "").unwrap();
            let scoop_root = scoop_dir.path().to_string_lossy().to_string();
            let home_root = home_dir.path().to_string_lossy().to_string();
            let scoop_cmd = scoop_cmd.to_string_lossy().to_string();
            let home_cmd = home_cmd.to_string_lossy().to_string();
            // SCOOP 设置时只认它，%USERPROFILE% 里的那份不参与
            assert_eq!(
                scoop_cmd_from_local_root(Some(&scoop_root), Some(&home_root)).as_deref(),
                Some(scoop_cmd.as_str())
            );
            // 没设 / 空白 SCOOP → %USERPROFILE%\scoop
            for empty in [None, Some(""), Some("  ")] {
                assert_eq!(
                    scoop_cmd_from_local_root(empty, Some(&home_root)).as_deref(),
                    Some(home_cmd.as_str()),
                    "{empty:?}"
                );
            }
            // 都没有 scoop.cmd → None（含 SCOOP 指向坏安装：不回落）
            let bare = tempfile::tempdir().unwrap();
            assert_eq!(
                scoop_cmd_from_local_root(Some(bare.path().to_string_lossy().as_ref()), None),
                None
            );
            assert_eq!(scoop_cmd_from_local_root(None, None), None);
        }

        /// `SCOOP_GLOBAL` 要真的接到命令生成上：指到 shim 的 root 就该带 `-g`。
        /// 临时改 env 是进程级的，改完先恢复再断言，免得影响并发跑的其它用例。
        #[test]
        fn scoop_global_env_selects_global_flag() {
            let (dir, bin, scoop) = setup_scoop_shim("claude-code", "claude", true);
            let expected = format!("{} update -g claude-code", win_quote_path_for_batch(&scoop));
            let _env = SCOOP_ENV_LOCK.lock().unwrap_or_else(|err| err.into_inner());
            let previous = std::env::var_os("SCOOP_GLOBAL");
            let previous_scoop = std::env::var_os("SCOOP");
            std::env::set_var("SCOOP_GLOBAL", dir.path());
            // 全局安装的 launcher 来自本地 root，所以本地 root 就是这套 shims
            std::env::set_var("SCOOP", dir.path());
            let anchored = anchored_command_from_paths("claude", &bin, &bin);
            let resolved = resolve_update_command("claude", &[tool_install(&bin)]);
            match previous {
                Some(value) => std::env::set_var("SCOOP_GLOBAL", value),
                None => std::env::remove_var("SCOOP_GLOBAL"),
            }
            match previous_scoop {
                Some(value) => std::env::set_var("SCOOP", value),
                None => std::env::remove_var("SCOOP"),
            }
            assert_eq!(anchored.as_deref(), Some(expected.as_str()));
            assert_eq!(resolved, UpdateCommand::Anchored(expected));
        }

        /// 两分支用例（#10452 复核意见的红→绿）：没管理员权限时全局安装不拦就会生成
        /// 命令执行；有管理员权限时命令生成与既有路径完全一致（`scoop update -g <app>`）。
        /// 探针是参数，两条分支都能在无管理员权限的开发机上跑。
        #[test]
        fn scoop_global_denial_explains_admin_rights_and_command() {
            let error = scoop_global_update_denied("claude-code", true, || false).expect("blocked");
            assert!(error.contains("administrator rights"), "{error}");
            // 可直接粘进管理员终端运行的那条命令
            assert!(error.contains("scoop update -g claude-code"), "{error}");
            // 已提升 / 本地安装都不拦
            assert_eq!(
                scoop_global_update_denied("claude-code", true, || true),
                None
            );
            assert_eq!(
                scoop_global_update_denied("claude-code", false, || false),
                None
            );
        }

        /// 执行路径上的闸门：全局安装 + 无管理员权限 → `Err`（没有命令行可执行）；
        /// 有权限 → 与修前一致地生成 `...scoop.cmd update -g claude-code`。
        #[test]
        fn scoop_global_update_is_gated_before_command_build() {
            let (global, local, bin, local_scoop) =
                setup_scoop_global_layout("claude-code", "claude");
            let _env = SCOOP_ENV_LOCK.lock().unwrap_or_else(|err| err.into_inner());
            let previous_scoop = std::env::var_os("SCOOP");
            let previous_global = std::env::var_os("SCOOP_GLOBAL");
            std::env::set_var("SCOOP", local.path());
            std::env::set_var("SCOOP_GLOBAL", global.path());
            let blocked =
                checked_windows_update_command("claude", &[tool_install(&bin)], None, || false);
            let allowed =
                checked_windows_update_command("claude", &[tool_install(&bin)], None, || true);
            match previous_scoop {
                Some(value) => std::env::set_var("SCOOP", value),
                None => std::env::remove_var("SCOOP"),
            }
            match previous_global {
                Some(value) => std::env::set_var("SCOOP_GLOBAL", value),
                None => std::env::remove_var("SCOOP_GLOBAL"),
            }
            let error = blocked.expect_err("non-elevated global update must not run");
            assert!(error.contains("administrator rights"), "{error}");
            assert!(error.contains("scoop update -g claude-code"), "{error}");
            assert_eq!(
                allowed,
                Ok(format!(
                    "{} update -g claude-code",
                    win_quote_path_for_batch(&local_scoop)
                ))
            );
        }

        /// 本地安装本来就不需要管理员权限：闸门不能连它一起拦。
        #[test]
        fn scoop_local_update_skips_admin_gate() {
            let (_dir, bin, scoop) = setup_scoop_shim("claude-code", "claude", true);
            assert_eq!(
                checked_windows_update_command("claude", &[tool_install(&bin)], None, || false,),
                Ok(format!(
                    "{} update claude-code",
                    win_quote_path_for_batch(&scoop)
                ))
            );
        }

        /// `.shim` 里的 app 名不合白名单：解析 / 渠道识别照旧，但绝不拼命令，
        /// 也不回 npm——落到 unmanaged 提示（#7650）。
        #[test]
        fn scoop_shim_with_unsafe_app_name_stays_unmanaged() {
            for app in [
                "claude code",
                "a&b",
                "a;b",
                "$x",
                "a\"b",
                "a'b",
                "..",
                "中文",
            ] {
                let (_dir, bin, _scoop) = setup_scoop_shim(app, "claude", true);
                for tool in ["claude", "codex"] {
                    assert_eq!(
                        resolve_update_command(tool, &[tool_install(&bin)]),
                        UpdateCommand::Unmanaged,
                        "{app} {tool}"
                    );
                }
            }
        }

        /// 没有 `.shim` 的原生可执行文件（哪怕整个目录叫 scoop）仍按 #7650 跳过，
        /// 不能因为路径里带 `/scoop/` 就当成 scoop app。
        #[test]
        fn native_install_without_shim_stays_unmanaged() {
            let dir = tempfile::tempdir().unwrap();
            let bin_dir = dir
                .path()
                .join("scoop")
                .join("apps")
                .join("gemini-cli")
                .join("current");
            std::fs::create_dir_all(&bin_dir).unwrap();
            let bin = bin_dir.join("gemini.exe");
            std::fs::write(&bin, [0x4d, 0x5a, 0x90, 0x00]).unwrap();
            assert_eq!(
                resolve_update_command("gemini", &[tool_install(bin.to_string_lossy().as_ref())]),
                UpdateCommand::Unmanaged
            );
        }

        /// scoop 自带 node 里 `npm i -g` 装的 CLI 只有 `.cmd`、没有 `.shim`：渠道判成
        /// scoop 也只说明「node 装在 scoop 里」，升级仍锚定 sibling npm（#9789 的硬约束）。
        #[test]
        fn npm_global_inside_scoop_node_keeps_npm_channel() {
            let (_dir, _sub, bin) =
                setup_sibling("scoop/apps/nodejs24/current/bin", "dsh.cmd", &["npm.cmd"]);
            let command = resolve_update_command("dsh", &[tool_install(&bin)]);
            assert!(
                matches!(
                    &command,
                    UpdateCommand::Anchored(c)
                        if c.contains("npm") && c.contains("i -g @deepseek-ai/dsh@latest")
                ),
                "{command:?}"
            );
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

        #[test]
        #[serial_test::serial]
        fn step_wsl_override_resolves_distro_and_reports_unmanaged_update() {
            let dir = tempfile::tempdir().unwrap();
            let _env = crate::test_support::EnvVars::new().set("CC_SWITCH_TEST_HOME", dir.path());
            let prev = crate::settings::get_settings();
            let mut next = prev.clone();
            next.stepcode_config_dir = Some(r"\\wsl$\Ubuntu\home\me\.stepcode".to_string());
            crate::settings::update_settings(next).unwrap();

            assert_eq!(wsl_distro_for_tool("step").as_deref(), Some("Ubuntu"));
            assert_eq!(
                plan_command_for("step", &[]),
                (UpdateCommand::Unmanaged, false)
            );

            crate::settings::update_settings(prev).unwrap();
        }
    }

    #[test]
    fn pnpm_only_claude_upgrades_via_pnpm_not_claude_update_or_npm() {
        let write_fixture_pnpm = |dir: &Path, script_body: &str| {
            #[cfg(windows)]
            {
                let path = dir.join("pnpm.cmd");
                std::fs::write(&path, format!("{script_body}\r\n")).unwrap();
            }
            #[cfg(not(windows))]
            {
                use std::os::unix::fs::PermissionsExt;
                let path = dir.join("pnpm");
                std::fs::write(&path, format!("#!/bin/sh\n{script_body}\n")).unwrap();
                std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
            }
        };
        let version_script = |version: &str| {
            #[cfg(windows)]
            {
                format!("@echo {version}")
            }
            #[cfg(not(windows))]
            {
                format!("echo {version}")
            }
        };
        let failing_script = || {
            #[cfg(windows)]
            {
                "@exit /b 1"
            }
            #[cfg(not(windows))]
            {
                "exit 1"
            }
        };

        // pnpm 10 (without pnpm-workspace.yaml) uses global/5/.pnpm/... and adds --allow-build.
        let temp = tempfile::tempdir().unwrap();
        let pnpm_home = temp.path().join("pnpm10");
        let pnpm_layout = pnpm_home.join("global/5");
        let claude_pkg = pnpm_layout.join("node_modules/@anthropic-ai/claude-code");
        let opencode_pkg = pnpm_layout.join("node_modules/opencode-ai");
        let codex_pkg = pnpm_layout.join("node_modules/@openai/codex");
        std::fs::create_dir_all(&claude_pkg).unwrap();
        std::fs::create_dir_all(&opencode_pkg).unwrap();
        std::fs::create_dir_all(&codex_pkg).unwrap();
        std::fs::write(
                pnpm_layout.join("package.json"),
                r#"{"dependencies":{"@anthropic-ai/claude-code":"2.1.341","opencode-ai":"1.19.5","@openai/codex":"0.50.0"}}"#,
            )
            .unwrap();
        std::fs::write(
            claude_pkg.join("package.json"),
            r#"{"name":"@anthropic-ai/claude-code","version":"2.1.341"}"#,
        )
        .unwrap();
        std::fs::write(
            opencode_pkg.join("package.json"),
            r#"{"name":"opencode-ai","version":"1.19.5"}"#,
        )
        .unwrap();
        std::fs::write(
            codex_pkg.join("package.json"),
            r#"{"name":"@openai/codex","version":"0.50.0"}"#,
        )
        .unwrap();
        let real_cli = claude_pkg.join("cli.js");
        let real_oc = opencode_pkg.join("bin/opencode");
        let real_codex = codex_pkg.join("bin/codex.js");
        std::fs::create_dir_all(real_oc.parent().unwrap()).unwrap();
        std::fs::create_dir_all(real_codex.parent().unwrap()).unwrap();
        std::fs::write(&real_cli, "console.log('claude')").unwrap();
        std::fs::write(&real_oc, "console.log('opencode')").unwrap();
        std::fs::write(&real_codex, "console.log('codex')").unwrap();
        write_fixture_pnpm(&pnpm_home, &version_script("10.34.10"));

        let claude_launcher = pnpm_home.join(if cfg!(windows) {
            "claude.cmd"
        } else {
            "claude"
        });
        std::fs::write(
                &claude_launcher,
                r#"@"%basedir%\global\5\.pnpm\@anthropic-ai+claude-code@2.1.341\node_modules\@anthropic-ai\claude-code\cli.js" %*"#,
            )
            .unwrap();
        let claude_inst = ToolInstallation {
            path: claude_launcher.to_string_lossy().into_owned(),
            real: claude_launcher.canonicalize().unwrap(),
            version: Some("2.1.341".into()),
            runnable: true,
            error: None,
            exited_with_error: false,
            source: "pnpm".into(),
            is_path_default: true,
        };
        let plan = plan_selected_tool_update_for_version("claude", &claude_inst, Some("2.1.350"))
            .expect("pnpm 10 claude update plan");
        assert_eq!(plan.source, "pnpm");
        assert!(
                plan.command
                    .contains("add -g --allow-build=@anthropic-ai/claude-code @anthropic-ai/claude-code@2.1.350")
                    || plan
                        .command
                        .contains("add -g --allow-build=@anthropic-ai/claude-code '@anthropic-ai/claude-code@2.1.350'"),
                "{}",
                plan.command
            );
        assert!(!plan.command.contains("claude update"), "{}", plan.command);
        assert!(!plan.command.contains("npm "), "{}", plan.command);
        assert_eq!(
            resolve_update_command("claude", std::slice::from_ref(&claude_inst)),
            UpdateCommand::Anchored(plan.command.replace("2.1.350", "latest"))
        );

        let oc_launcher = pnpm_home.join(if cfg!(windows) {
            "opencode.cmd"
        } else {
            "opencode"
        });
        std::fs::write(
                &oc_launcher,
                r#"@"%basedir%\global\5\.pnpm\opencode-ai@1.19.5\node_modules\opencode-ai\bin\opencode" %*"#,
            )
            .unwrap();
        let oc_inst = ToolInstallation {
            path: oc_launcher.to_string_lossy().into_owned(),
            real: oc_launcher.canonicalize().unwrap(),
            version: Some("1.19.5".into()),
            runnable: true,
            error: None,
            exited_with_error: false,
            source: "pnpm".into(),
            is_path_default: true,
        };
        let oc_plan = plan_selected_tool_update_for_version("opencode", &oc_inst, Some("1.19.6"))
            .expect("pnpm 10 opencode update plan");
        assert!(
            oc_plan
                .command
                .contains("add -g --allow-build=opencode-ai opencode-ai@1.19.6")
                || oc_plan
                    .command
                    .contains("add -g --allow-build=opencode-ai 'opencode-ai@1.19.6'"),
            "{}",
            oc_plan.command
        );

        let codex_launcher = pnpm_home.join(if cfg!(windows) { "codex.cmd" } else { "codex" });
        std::fs::write(
                &codex_launcher,
                r#"@"%basedir%\global\5\.pnpm\@openai+codex@0.50.0\node_modules\@openai\codex\bin\codex.js" %*"#,
            )
            .unwrap();
        let codex_inst = ToolInstallation {
            path: codex_launcher.to_string_lossy().into_owned(),
            real: codex_launcher.canonicalize().unwrap(),
            version: Some("0.50.0".into()),
            runnable: true,
            error: None,
            exited_with_error: false,
            source: "pnpm".into(),
            is_path_default: true,
        };

        // pnpm 9 does not recognize --allow-build, so omit it.
        write_fixture_pnpm(&pnpm_home, &version_script("9.15.4"));
        let v9_plan =
            plan_selected_tool_update_for_version("claude", &claude_inst, Some("2.1.350"))
                .expect("pnpm 9 claude update plan");
        assert!(
            !v9_plan.command.contains("--allow-build"),
            "{}",
            v9_plan.command
        );
        assert!(
            v9_plan
                .command
                .contains("add -g @anthropic-ai/claude-code@2.1.350")
                || v9_plan
                    .command
                    .contains("add -g '@anthropic-ai/claude-code@2.1.350'"),
            "{}",
            v9_plan.command
        );

        // When pnpm --version probe fails, refuse auto-upgrade for build-script packages
        // rather than dropping --allow-build; packages without build scripts still upgrade.
        write_fixture_pnpm(&pnpm_home, failing_script());
        assert!(
            plan_selected_tool_update_for_version("claude", &claude_inst, Some("2.1.350"))
                .is_none()
        );
        assert_eq!(
            resolve_update_command("claude", std::slice::from_ref(&claude_inst)),
            UpdateCommand::Unmanaged
        );
        assert!(
            plan_selected_tool_update_for_version("opencode", &oc_inst, Some("1.19.6")).is_none()
        );
        assert_eq!(
            resolve_update_command("opencode", std::slice::from_ref(&oc_inst)),
            UpdateCommand::Unmanaged
        );
        let codex_plan =
            plan_selected_tool_update_for_version("codex", &codex_inst, Some("0.51.0"))
                .expect("non-build-script package should still upgrade if probe fails");
        assert_eq!(codex_plan.source, "pnpm");
        assert!(
            codex_plan.command.contains("add -g @openai/codex@0.51.0")
                || codex_plan.command.contains("add -g '@openai/codex@0.51.0'"),
            "{}",
            codex_plan.command
        );

        // pnpm 11/12 layout: launchers live in <PNPM_HOME>/bin and store in symlinked global/v11/<hash>.
        let v11_home = temp.path().join("pnpm11");
        let v11_bin = v11_home.join("bin");
        let v11_dir = v11_home.join("global/v11");
        let v11_hash = v11_dir.join("abc123def");
        #[cfg(unix)]
        let v11_store = {
            let target = temp.path().join("pnpm11-store/abc123def");
            std::fs::create_dir_all(&target).unwrap();
            std::fs::create_dir_all(&v11_dir).unwrap();
            std::os::unix::fs::symlink(&target, &v11_hash).unwrap();
            target
        };
        #[cfg(not(unix))]
        let v11_store = {
            std::fs::create_dir_all(&v11_hash).unwrap();
            v11_hash.clone()
        };
        let v11_pkg = v11_store.join("node_modules/@anthropic-ai/claude-code");
        std::fs::create_dir_all(&v11_bin).unwrap();
        std::fs::create_dir_all(&v11_pkg).unwrap();
        std::fs::write(
            v11_store.join("package.json"),
            r#"{"dependencies":{"@anthropic-ai/claude-code":"2.1.341"}}"#,
        )
        .unwrap();
        std::fs::write(
            v11_pkg.join("package.json"),
            r#"{"name":"@anthropic-ai/claude-code","version":"2.1.341"}"#,
        )
        .unwrap();
        let v11_real = v11_pkg.join("cli.js");
        std::fs::write(&v11_real, "console.log('claude')").unwrap();
        write_fixture_pnpm(&v11_bin, &version_script("11.29.1"));
        let v11_launcher = v11_bin.join(if cfg!(windows) {
            "claude.cmd"
        } else {
            "claude"
        });
        std::fs::write(
                &v11_launcher,
                r#"@"%basedir%\..\global\v11\abc123def\.pnpm\@anthropic-ai+claude-code@2.1.341\node_modules\@anthropic-ai\claude-code\cli.js" %*"#,
            )
            .unwrap();
        let v11_inst = ToolInstallation {
            path: v11_launcher.to_string_lossy().into_owned(),
            real: v11_launcher.canonicalize().unwrap(),
            version: Some("2.1.341".into()),
            runnable: true,
            error: None,
            exited_with_error: false,
            source: "pnpm".into(),
            is_path_default: false,
        };
        let v11_plan = plan_selected_tool_update_for_version("claude", &v11_inst, Some("2.1.350"))
            .expect("pnpm 11/12 claude update plan");
        assert_eq!(v11_plan.source, "pnpm");
        assert!(
            v11_plan
                .command
                .contains(&format!("PNPM_HOME={}", v11_home.display()))
                || v11_plan
                    .command
                    .contains(&format!("PNPM_HOME='{}'", v11_home.display())),
            "{}",
            v11_plan.command
        );
        assert!(
            v11_plan.command.contains(&v11_bin.display().to_string()),
            "{}",
            v11_plan.command
        );
        assert!(
            v11_plan
                .command
                .contains("--allow-build=@anthropic-ai/claude-code"),
            "{}",
            v11_plan.command
        );
        assert_eq!(
            resolve_update_command("claude", &[v11_inst]),
            UpdateCommand::Anchored(v11_plan.command.replace("2.1.350", "latest"))
        );
    }

    #[cfg(not(target_os = "windows"))]
    #[test]
    fn probe_pnpm_path_merges_login_shell_path_for_gui_launches() {
        let path = probe_pnpm_path(
            Path::new("/pnpm/bin"),
            std::ffi::OsStr::new("/usr/bin:/bin:/usr/sbin:/sbin"),
            Some("/opt/homebrew/bin:/nvm/bin:/usr/bin"),
        );
        assert_eq!(
            path,
            std::ffi::OsStr::new(
                "/pnpm/bin:/opt/homebrew/bin:/nvm/bin:/usr/bin:/bin:/usr/sbin:/sbin"
            )
        );
    }

    #[test]
    fn yarn_global_command_includes_prefix_when_launcher_is_in_bin() {
        let temp = tempfile::tempdir().unwrap();
        let prefix = temp.path().join("yarn-prefix");
        let launcher = prefix.join("bin").join(if cfg!(windows) {
            "opencode.cmd"
        } else {
            "opencode"
        });
        let yarn = temp
            .path()
            .join(if cfg!(windows) { "yarn.cmd" } else { "yarn" });
        let global_dir = temp.path().join("yarn-global");
        let cmd = render_yarn_global_command(&global_dir, &launcher, &yarn, "global add x")
            .expect("yarn command");
        assert!(cmd.contains("--global-folder"), "{cmd}");
        assert!(
            cmd.contains(&format!("--prefix {}", prefix.display()))
                || cmd.contains(&format!("--prefix '{}'", prefix.display()))
                || cmd.contains(&format!("--prefix \"{}\"", prefix.display())),
            "{cmd}"
        );
    }

    #[test]
    fn npm_prerelease_copy_updates_only_to_a_pinned_prerelease() {
        assert!(pinned_prerelease_update(
            Some("0.2.1-rc.5"),
            Some("0.3.0-rc.4")
        ));
        assert!(!pinned_prerelease_update(Some("0.2.1-rc.5"), Some("0.3.0")));
        assert!(!pinned_prerelease_update(Some("0.2.1"), Some("0.3.0-rc.4")));
        assert!(!pinned_prerelease_update(Some("0.2.1-rc.5"), None));

        let temp = tempfile::tempdir().unwrap();
        let package = "@deepseek-ai/dsh";
        let prefix = temp.path().join("prefix");
        let bin = if cfg!(windows) {
            prefix.clone()
        } else {
            prefix.join("bin")
        };
        let pkg_dir = if cfg!(windows) {
            prefix.join("node_modules").join(package)
        } else {
            prefix.join("lib/node_modules").join(package)
        };
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::create_dir_all(&pkg_dir).unwrap();
        std::fs::write(
            pkg_dir.join("package.json"),
            serde_json::json!({"name": package, "version": "0.2.1-rc.5"}).to_string(),
        )
        .unwrap();
        let entry_js = pkg_dir.join("cli.js");
        std::fs::write(&entry_js, "console.log('ok')").unwrap();
        let launcher = bin.join(if cfg!(windows) {
            format!("{}.cmd", super::super::tool_executable("dsh"))
        } else {
            super::super::tool_executable("dsh").to_string()
        });
        std::fs::write(
            &launcher,
            format!("@\"%~dp0\\node_modules\\{package}\\cli.js\" %*\r\n"),
        )
        .unwrap();
        std::fs::write(
            bin.join(if cfg!(windows) { "npm.cmd" } else { "npm" }),
            "fixture npm",
        )
        .unwrap();
        let real = if cfg!(windows) {
            launcher.canonicalize().unwrap()
        } else {
            entry_js.canonicalize().unwrap()
        };
        let inst = ToolInstallation {
            path: launcher.to_string_lossy().into_owned(),
            real,
            version: Some("0.2.1-rc.5".into()),
            runnable: true,
            error: None,
            exited_with_error: false,
            source: "npm".into(),
            is_path_default: true,
        };

        // Unpinned @latest and a stable target could leave the prerelease channel.
        assert!(plan_selected_tool_update("dsh", &inst).is_none());
        assert!(plan_selected_tool_update_for_version("dsh", &inst, Some("0.3.0")).is_none());
        assert_eq!(
            resolve_update_command("dsh", std::slice::from_ref(&inst)),
            UpdateCommand::Unmanaged
        );

        let plan = plan_selected_tool_update_for_version("dsh", &inst, Some("0.3.0-rc.4"))
            .expect("a pinned prerelease target is plannable");
        assert_eq!(plan.source, "npm");
        assert_eq!(plan.target_version.as_deref(), Some("0.3.0-rc.4"));
        assert!(
            plan.command.contains("@deepseek-ai/dsh@0.3.0-rc.4"),
            "{}",
            plan.command
        );
        assert!(!plan.command.contains("@latest"), "{}", plan.command);
    }

    #[test]
    fn custom_npm_prefix_updates_in_place_without_sibling_npm() {
        let temp = tempfile::tempdir().unwrap();
        let host_npm =
            temp.path()
                .join("host nodejs")
                .join(if cfg!(windows) { "npm.cmd" } else { "npm" });
        for (tool, package) in [
            ("copilot", "@github/copilot"),
            ("gemini", "@google/gemini-cli"),
            ("codex", "@openai/codex"),
            ("claude", "@anthropic-ai/claude-code"),
            ("dsh", "@deepseek-ai/dsh"),
            ("codebuddy", "@tencent-ai/codebuddy-code"),
            ("qoder", "@qoder-ai/qodercli"),
        ] {
            let prefix = temp.path().join("custom tools").join(tool);
            let bin = if cfg!(windows) {
                prefix.clone()
            } else {
                prefix.join("bin")
            };
            let pkg_dir = if cfg!(windows) {
                prefix.join("node_modules").join(package)
            } else {
                prefix.join("lib/node_modules").join(package)
            };
            std::fs::create_dir_all(&bin).unwrap();
            std::fs::create_dir_all(&pkg_dir).unwrap();
            std::fs::write(
                pkg_dir.join("package.json"),
                serde_json::json!({"name": package, "version": "1.0.0"}).to_string(),
            )
            .unwrap();
            let entry_js = pkg_dir.join("cli.js");
            std::fs::write(&entry_js, "console.log('ok')").unwrap();
            let launcher = bin.join(if cfg!(windows) {
                format!("{}.cmd", super::super::tool_executable(tool))
            } else {
                super::super::tool_executable(tool).to_string()
            });
            std::fs::write(
                &launcher,
                format!("@\"%~dp0\\node_modules\\{package}\\cli.js\" %*\r\n"),
            )
            .unwrap();
            let real = if cfg!(windows) {
                launcher.canonicalize().unwrap()
            } else {
                entry_js.canonicalize().unwrap()
            };
            let inst = ToolInstallation {
                path: launcher.to_string_lossy().into_owned(),
                real,
                version: Some("1.0.0".into()),
                runnable: true,
                error: None,
                exited_with_error: false,
                source: "npm".into(),
                is_path_default: true,
            };
            // Without an npm next to the launcher or on PATH there is nothing to run.
            PATH_MANAGER_OVERRIDE.set(Some(None));
            assert!(plan_selected_tool_update(tool, &inst).is_none());
            assert_eq!(
                resolve_update_command(tool, std::slice::from_ref(&inst)),
                UpdateCommand::Unmanaged
            );

            // The npm on PATH updates the custom prefix in place.
            PATH_MANAGER_OVERRIDE.set(Some(Some(host_npm.clone())));
            let plan = plan_selected_tool_update(tool, &inst)
                .unwrap_or_else(|| panic!("{tool} custom prefix plan should exist"));
            assert_eq!(plan.source, "npm");
            assert!(
                plan.command.contains(&host_npm.display().to_string()),
                "{tool}: {}",
                plan.command
            );
            assert!(
                plan.command.contains("--prefix"),
                "{tool}: {}",
                plan.command
            );
            assert!(
                plan.command.contains(&prefix.display().to_string()),
                "{tool}: {}",
                plan.command
            );
            assert_eq!(
                resolve_update_command(tool, std::slice::from_ref(&inst)),
                UpdateCommand::Anchored(plan.command)
            );

            // A sibling npm wins over the one on PATH.
            std::fs::write(
                bin.join(if cfg!(windows) { "npm.cmd" } else { "npm" }),
                "fixture npm",
            )
            .unwrap();
            let sibling_plan = plan_selected_tool_update(tool, &inst).unwrap();
            assert!(!sibling_plan
                .command
                .contains(&host_npm.display().to_string()));
            assert!(sibling_plan.command.contains("--prefix"));
            assert!(sibling_plan.command.contains(&prefix.display().to_string()));
            assert_eq!(
                resolve_update_command(tool, &[inst]),
                UpdateCommand::Anchored(sibling_plan.command)
            );
        }
    }

    #[test]
    fn unmanaged_external_managers_and_custom_scripts_stay_unmanaged() {
        let temp = tempfile::tempdir().unwrap();
        let script = temp.path().join(if cfg!(windows) {
            "custom/copilot.cmd"
        } else {
            "custom/copilot"
        });
        std::fs::create_dir_all(script.parent().unwrap()).unwrap();
        std::fs::write(&script, "echo custom").unwrap();
        for source in ["winget", "choco", "nix", "macports", "desktop", "system"] {
            let inst = ToolInstallation {
                path: script.to_string_lossy().into_owned(),
                real: script.clone(),
                version: Some("1.0.0".into()),
                runnable: true,
                error: None,
                exited_with_error: false,
                source: source.into(),
                is_path_default: true,
            };
            assert_eq!(
                resolve_update_command("copilot", &[inst]),
                UpdateCommand::Unmanaged,
                "source={source}"
            );
        }

        let local_bin = temp.path().join("proj/node_modules/.bin/copilot.cmd");
        std::fs::create_dir_all(local_bin.parent().unwrap()).unwrap();
        std::fs::write(&local_bin, "echo local").unwrap();
        let local_inst = ToolInstallation {
            path: local_bin.to_string_lossy().into_owned(),
            real: local_bin.clone(),
            version: Some("1.0.0".into()),
            runnable: true,
            error: None,
            exited_with_error: false,
            source: "npm".into(),
            is_path_default: true,
        };
        assert_eq!(
            resolve_update_command("copilot", &[local_inst]),
            UpdateCommand::Unmanaged
        );
    }

    #[test]
    fn selected_tool_update_command_covers_script_and_native_updaters() {
        let temp = tempfile::tempdir().unwrap();

        let grok =
            temp.path()
                .join(".grok/bin")
                .join(if cfg!(windows) { "grok.exe" } else { "grok" });
        std::fs::create_dir_all(grok.parent().unwrap()).unwrap();
        std::fs::write(&grok, b"MZ\x90\x00").unwrap();
        let (source, cmd) =
            selected_tool_update_command("grok", &grok, &grok, false, None, None).unwrap();
        assert_eq!(source, if cfg!(windows) { "powershell" } else { "curl" });
        assert!(cmd.contains("update"), "{cmd}");

        let mcode_root = temp.path().join(".minimax-code");
        let mcode_launcher = if cfg!(windows) {
            mcode_root.join("mcode.cmd")
        } else {
            mcode_root.join("bin/mcode")
        };
        std::fs::create_dir_all(mcode_launcher.parent().unwrap()).unwrap();
        std::fs::write(&mcode_launcher, "echo mcode").unwrap();
        let (source, cmd) = selected_tool_update_command(
            "mcode",
            &mcode_launcher,
            &mcode_launcher,
            false,
            None,
            None,
        )
        .unwrap();
        assert_eq!(source, if cfg!(windows) { "powershell" } else { "curl" });
        assert_eq!(
            cmd,
            mcode_installer_update_command(&mcode_root.to_string_lossy())
        );

        let hermes = temp
            .path()
            .join(".hermes/hermes-agent/venv/bin")
            .join(if cfg!(windows) {
                "hermes.exe"
            } else {
                "hermes"
            });
        std::fs::create_dir_all(hermes.parent().unwrap()).unwrap();
        std::fs::write(&hermes, "hermes").unwrap();
        let (source, cmd) =
            selected_tool_update_command("hermes", &hermes, &hermes, false, None, None).unwrap();
        assert_eq!(source, if cfg!(windows) { "powershell" } else { "curl" });
        assert!(cmd.contains("update"), "{cmd}");

        let openclaw = temp.path().join(".openclaw/bin").join(if cfg!(windows) {
            "openclaw.cmd"
        } else {
            "openclaw"
        });
        std::fs::create_dir_all(openclaw.parent().unwrap()).unwrap();
        std::fs::write(&openclaw, "openclaw").unwrap();
        let (source, cmd) =
            selected_tool_update_command("openclaw", &openclaw, &openclaw, false, None, None)
                .unwrap();
        assert_eq!(source, if cfg!(windows) { "powershell" } else { "curl" });
        assert!(cmd.contains("update --yes"), "{cmd}");

        let qoder = temp
            .path()
            .join(".qoder/bin/qodercli")
            .join(if cfg!(windows) {
                "qodercli.exe"
            } else {
                "qodercli"
            });
        std::fs::create_dir_all(qoder.parent().unwrap()).unwrap();
        std::fs::write(&qoder, b"MZ\x90\x00").unwrap();
        let (source, cmd) =
            selected_tool_update_command("qoder", &qoder, &qoder, false, None, None).unwrap();
        assert_eq!(source, if cfg!(windows) { "powershell" } else { "curl" });
        assert!(cmd.contains("update"), "{cmd}");
    }

    #[test]
    #[serial_test::serial]
    fn updates_follow_verified_ownership_not_the_install_catalog() {
        let temp = tempfile::tempdir().unwrap();
        let home = crate::test_support::TempUserHome::new();

        // The install catalog does not list Bun for mcode, but Bun verifiably owns this copy.
        let bun_root = home.path().join(".bun");
        let bun_bin = bun_root.join("bin");
        let bun_global = bun_root.join("install/global");
        std::fs::create_dir_all(&bun_bin).unwrap();
        std::fs::create_dir_all(bun_global.join("node_modules/@minimax-ai/code")).unwrap();
        std::fs::write(
            bun_bin.join(if cfg!(windows) { "bun.exe" } else { "bun" }),
            b"MZ\x90\x00",
        )
        .unwrap();
        let mcode_bun = bun_bin.join(if cfg!(windows) { "mcode.exe" } else { "mcode" });
        let mcode_real = bun_global.join("node_modules/@minimax-ai/code/cli.js");
        std::fs::write(&mcode_bun, b"MZ\x90\x00").unwrap();
        std::fs::write(&mcode_real, "").unwrap();
        std::fs::write(
            bun_global.join("node_modules/@minimax-ai/code/package.json"),
            r#"{"name":"@minimax-ai/code","version":"1.0.0","bin":{"mcode":"cli.js"}}"#,
        )
        .unwrap();
        std::fs::write(
            bun_global.join("package.json"),
            r#"{"dependencies":{"@minimax-ai/code":"1.0.0"}}"#,
        )
        .unwrap();
        let mcode_inst = ToolInstallation {
            path: mcode_bun.to_string_lossy().into_owned(),
            real: mcode_real.canonicalize().unwrap(),
            version: Some("1.0.0".into()),
            runnable: true,
            error: None,
            exited_with_error: false,
            source: "bun".into(),
            is_path_default: true,
        };
        let plan = plan_selected_tool_update("mcode", &mcode_inst).unwrap();
        assert_eq!(plan.source, "bun");
        assert!(plan.command.contains("@minimax-ai/code@latest"));
        assert_eq!(
            resolve_update_command("mcode", std::slice::from_ref(&mcode_inst)),
            UpdateCommand::Anchored(plan.command)
        );

        // A source label alone proves nothing: without the manager's own records
        // there is no command that would update this copy in place.
        let dummy = temp.path().join("bin/tool");
        std::fs::create_dir_all(dummy.parent().unwrap()).unwrap();
        std::fs::write(&dummy, "#!/bin/sh\n").unwrap();
        let mut cases = vec![
            ("mcode", "pnpm"),
            ("mcode", "yarn"),
            ("dsh", "yarn"),
            ("copilot", "vite"),
            ("omp", "scoop"),
            ("claude", "winget"),
            ("opencode", "choco"),
            ("gemini", "macports"),
            ("hermes", "nix"),
            ("opencode", "mise"),
            ("copilot", "msi"),
            ("claude", "msi"),
            ("codex", "msi"),
        ];
        if cfg!(windows) {
            cases.push(("openclaw", "bun"));
        }
        for (tool, source) in cases {
            let inst = ToolInstallation {
                path: dummy.to_string_lossy().into_owned(),
                real: dummy.clone(),
                version: Some("1.0.0".into()),
                runnable: true,
                error: None,
                exited_with_error: false,
                source: source.into(),
                is_path_default: true,
            };
            assert_eq!(
                resolve_update_command(tool, std::slice::from_ref(&inst)),
                UpdateCommand::Unmanaged,
                "expected Unmanaged for {tool} via {source}"
            );
            assert!(
                plan_selected_tool_update(tool, &inst).is_none(),
                "expected no plan for {tool} via {source}"
            );
        }
    }

    /// mise's npm backend lays each version out like an npm global prefix. Installing over
    /// it would leave `mise ls` reporting a version whose files are gone (#11194).
    #[test]
    fn npm_packages_in_mise_tool_directories_are_left_to_mise() {
        let install = |tool: &str, dir: &str| {
            let temp = tempfile::tempdir().unwrap();
            let package = tool_spec(tool).npm_package.unwrap();
            let prefix = temp.path().join("mise/installs").join(dir);
            let (bin, modules) = if cfg!(windows) {
                (prefix.clone(), prefix.join("node_modules"))
            } else {
                (prefix.join("bin"), prefix.join("lib/node_modules"))
            };
            let package_dir = modules.join(package);
            std::fs::create_dir_all(&bin).unwrap();
            std::fs::create_dir_all(&package_dir).unwrap();
            std::fs::write(
                package_dir.join("package.json"),
                serde_json::json!({"name": package, "version": "1.0.0"}).to_string(),
            )
            .unwrap();
            let entry = package_dir.join("cli.js");
            std::fs::write(&entry, "").unwrap();
            let name = super::super::tool_executable(tool);
            let launcher = bin.join(if cfg!(windows) {
                format!("{name}.cmd")
            } else {
                name.to_string()
            });
            std::fs::write(
                &launcher,
                format!("@\"%~dp0\\node_modules\\{package}\\cli.js\" %*\r\n"),
            )
            .unwrap();
            std::fs::write(
                bin.join(if cfg!(windows) { "npm.cmd" } else { "npm" }),
                "fixture npm",
            )
            .unwrap();
            let real = if cfg!(windows) { &launcher } else { &entry }
                .canonicalize()
                .unwrap();
            let inst = ToolInstallation {
                path: launcher.to_string_lossy().into_owned(),
                source: infer_install_source_for_install(tool, &launcher, &real).into(),
                real,
                version: Some("1.0.0".into()),
                runnable: true,
                error: None,
                exited_with_error: false,
                is_path_default: true,
            };
            (temp, inst)
        };

        for (tool, dir) in [
            ("dsh", "npm-deepseek-ai-dsh/1.0.0"),
            ("claude", "npm-anthropic-ai-claude-code/1.0.0"),
            ("codex", "npm-openai-codex/1.0.0"),
            // A registry shorthand keeps the npm layout under its own name.
            ("gemini", "gemini-cli/1.0.0"),
            ("opencode", "npm-opencode-ai/1.0.0"),
            ("openclaw", "npm-openclaw/1.0.0"),
            ("pi", "npm-earendil-works-pi-coding-agent/1.0.0"),
        ] {
            let (_temp, mut inst) = install(tool, dir);
            assert_eq!(inst.source, "mise", "{tool}");
            // A copy that cannot run still shows the version of its package.
            assert_eq!(
                global_node_package_version(tool, Path::new(&inst.path), &inst.real).as_deref(),
                Some("1.0.0"),
                "{tool}"
            );
            assert!(plan_selected_tool_update(tool, &inst).is_none(), "{tool}");
            assert!(
                plan_selected_tool_update_for_version(tool, &inst, Some("1.1.0")).is_none(),
                "{tool}"
            );
            assert_eq!(
                resolve_update_command(tool, std::slice::from_ref(&inst)),
                UpdateCommand::Unmanaged,
                "{tool}"
            );
            assert_eq!(
                tool_version::installation_supports_update_check(
                    tool,
                    Path::new(&inst.path),
                    &inst.real,
                    Some("1.0.0"),
                ),
                tool_documents_install_channel(tool, "mise", current_install_platform()),
                "{tool}"
            );
            // The Codex repair path must not reinstall into the directory either.
            inst.runnable = false;
            inst.exited_with_error = true;
            assert_eq!(
                resolve_update_command(tool, std::slice::from_ref(&inst)),
                UpdateCommand::Unmanaged,
                "{tool}"
            );
        }

        // mise's default installer, aube, links into `<version>/node_modules` instead.
        let (_temp, mut inst) = install("codex", "npm-openai-codex/1.0.0");
        inst.real = Path::new(&inst.path)
            .ancestors()
            .nth(if cfg!(windows) { 1 } else { 2 })
            .unwrap()
            .join("node_modules/@openai/codex/bin/codex.js");
        assert_eq!(
            resolve_update_command("codex", std::slice::from_ref(&inst)),
            UpdateCommand::Unmanaged
        );

        let wsl = "/home/me/.local/share/mise/installs/npm-opencode-ai/1.0.0";
        assert!(verified_wsl_opencode_npm_owner(
            &format!("{wsl}/bin/opencode"),
            &format!("{wsl}/lib/node_modules/opencode-ai/bin/opencode"),
        )
        .is_none());

        // Packages in a Node that mise manages still belong to that Node's npm.
        let (_temp, inst) = install("dsh", "node/24.0.0");
        assert_eq!(inst.source, "npm");
        let plan = plan_selected_tool_update_for_version("dsh", &inst, Some("1.1.0")).unwrap();
        assert!(plan.command.contains("--prefix"), "{}", plan.command);
    }

    #[cfg(not(target_os = "windows"))]
    #[test]
    fn homebrew_updates_every_tool_it_owns() {
        for (tool, entry, kind, token) in [
            (
                "pi",
                "Cellar/pi-coding-agent/1.0/bin/pi",
                "formula",
                "pi-coding-agent",
            ),
            (
                "openclaw",
                "Cellar/openclaw-cli/1.0/bin/openclaw",
                "formula",
                "openclaw-cli",
            ),
            (
                "hermes",
                "Cellar/hermes-agent/1.0/bin/hermes",
                "formula",
                "hermes-agent",
            ),
            (
                "kimi",
                "Cellar/kimi-code/1.0/bin/kimi",
                "formula",
                "kimi-code",
            ),
            ("grok", "Caskroom/grok-build/1.0/grok", "cask", "grok-build"),
        ] {
            let root = tempfile::tempdir().unwrap();
            let root = root.path().canonicalize().unwrap();
            let brew = root.join("bin/brew");
            let real = root.join(entry);
            let launcher = root.join("bin").join(tool);
            std::fs::create_dir_all(brew.parent().unwrap()).unwrap();
            std::fs::create_dir_all(real.parent().unwrap()).unwrap();
            std::fs::write(&brew, "").unwrap();
            std::fs::write(&real, b"\x7fELF").unwrap();
            std::os::unix::fs::symlink(&real, &launcher).unwrap();
            let inst = ToolInstallation {
                path: launcher.to_string_lossy().into_owned(),
                source: infer_install_source_for_install(tool, &launcher, &real).into(),
                real: real.clone(),
                version: Some("1.0.0".into()),
                runnable: true,
                error: None,
                exited_with_error: false,
                is_path_default: true,
            };
            assert_eq!(
                resolve_update_command(tool, &[inst]),
                UpdateCommand::Anchored(format!(
                    "{} upgrade --{kind} {}",
                    shell_single_quote(brew.to_str().unwrap()),
                    shell_single_quote(token)
                )),
                "{tool}"
            );
            assert!(
                tool_version::installation_supports_update_check(
                    tool,
                    &launcher,
                    &real,
                    Some("1.0.0")
                ),
                "{tool}"
            );
        }
    }

    /// 官方安装方式里有几种看不出来源（`system`）：Hermes 脚本写的转发脚本、Linux 的 agy、
    /// git 方式装的 OpenClaw。它们自带的 update 原地替换，要能升级；其余认不出的入口仍然
    /// 不升级，否则裸 `npm i -g` 会在别处装出第二份。
    #[cfg(not(target_os = "windows"))]
    #[test]
    #[serial_test::serial]
    fn unrecognized_launchers_update_only_through_their_own_updater() {
        let home = crate::test_support::TempUserHome::new();
        let bin = home.path().canonicalize().unwrap().join(".local/bin");
        std::fs::create_dir_all(&bin).unwrap();
        let hermes = format!(
            "#!/bin/sh\nexec {}/.hermes/hermes-agent/.hermes/bin/hermes \"$@\"\n",
            home.path().display()
        );
        for (tool, body, update) in [
            ("hermes", hermes.as_bytes(), Some("update")),
            ("agy", b"\x7fELF".as_slice(), Some("update")),
            (
                "openclaw",
                b"#!/bin/sh\nexec node ~/openclaw/dist/entry.js \"$@\"\n",
                Some("update --yes"),
            ),
            ("codex", b"#!/bin/sh\nexec other \"$@\"\n", None),
            ("gemini", b"#!/bin/sh\nexec other \"$@\"\n", None),
            ("claude", b"#!/bin/sh\nexec other \"$@\"\n", None),
        ] {
            let launcher = bin.join(tool);
            std::fs::write(&launcher, body).unwrap();
            let source = infer_install_source_for_install(tool, &launcher, &launcher);
            assert_eq!(source, if tool == "hermes" { "curl" } else { "system" });
            let inst = ToolInstallation {
                path: launcher.to_string_lossy().into_owned(),
                real: launcher.clone(),
                version: Some("1.0.0".into()),
                runnable: true,
                error: None,
                exited_with_error: false,
                source: source.into(),
                is_path_default: true,
            };
            match (resolve_update_command(tool, &[inst]), update) {
                (UpdateCommand::Anchored(command), Some(update)) => {
                    assert!(command.ends_with(&format!("/{tool} {update}")), "{command}")
                }
                (UpdateCommand::Unmanaged, None) => {}
                (other, _) => panic!("{tool}: {other:?}"),
            }
            assert_eq!(
                tool_version::installation_supports_update_check(
                    tool,
                    &launcher,
                    &launcher,
                    Some("1.0.0")
                ),
                update.is_some(),
                "{tool}"
            );
        }

        // Grok's npm postinstall unpacks a versioned binary next to its link.
        let grok_bin = home.path().canonicalize().unwrap().join(".grok/bin");
        std::fs::create_dir_all(&grok_bin).unwrap();
        let real = grok_bin.join("grok-1.0.92");
        let launcher = grok_bin.join("grok");
        std::fs::write(&real, b"\x7fELF").unwrap();
        std::os::unix::fs::symlink(&real, &launcher).unwrap();
        assert!(tool_version::installation_supports_update_check(
            "grok",
            &launcher,
            &real,
            Some("1.0.92")
        ));
    }

    #[cfg(target_os = "windows")]
    #[test]
    #[serial_test::serial]
    fn windows_copilot_msi_stays_unmanaged_without_update_plan() {
        let temp = tempfile::tempdir().unwrap();
        let _env = crate::test_support::EnvVars::new().set("LOCALAPPDATA", temp.path());
        let exe = temp.path().join("GitHubCopilotCLI").join("copilot.exe");
        std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
        std::fs::write(&exe, b"MZ\x90\x00").unwrap();
        let real = exe.canonicalize().unwrap();
        let inst = ToolInstallation {
            path: exe.to_string_lossy().into_owned(),
            real,
            version: Some("1.0.100".into()),
            runnable: true,
            error: None,
            exited_with_error: false,
            source: infer_install_source_for_install("copilot", &exe, &exe).into(),
            is_path_default: true,
        };
        assert_eq!(inst.source, "msi");
        assert!(plan_selected_tool_update("copilot", &inst).is_none());
        assert!(
            selected_tool_update_command("copilot", &exe, &inst.real, false, None, None).is_none()
        );
        assert_eq!(
            resolve_update_command("copilot", &[inst]),
            UpdateCommand::Unmanaged
        );
    }

    #[test]
    fn selected_official_update_command_quotes_special_chars_and_strips_verbatim_prefix() {
        let temp = tempfile::tempdir().unwrap();
        #[cfg(not(target_os = "windows"))]
        {
            let openclaw = temp.path().join("dir(v2)$x/.openclaw/bin/openclaw");
            std::fs::create_dir_all(openclaw.parent().unwrap()).unwrap();
            std::fs::write(&openclaw, "#!/bin/sh\n").unwrap();
            let (source, cmd) =
                selected_tool_update_command("openclaw", &openclaw, &openclaw, false, None, None)
                    .unwrap();
            assert_eq!(source, "curl");
            assert_eq!(
                cmd,
                format!(
                    "{} update --yes",
                    shell_single_quote(openclaw.to_str().unwrap())
                )
            );
        }
        #[cfg(target_os = "windows")]
        {
            let openclaw = temp.path().join(".openclaw/bin/openclaw.cmd");
            std::fs::create_dir_all(openclaw.parent().unwrap()).unwrap();
            std::fs::write(&openclaw, "@echo off\r\n").unwrap();
            let canonical_openclaw = openclaw.canonicalize().unwrap();
            let canonical_real = canonical_openclaw.clone();
            let (source, cmd) = selected_tool_update_command(
                "openclaw",
                &canonical_openclaw,
                &canonical_real,
                false,
                None,
                None,
            )
            .unwrap();
            assert_eq!(source, "powershell");
            assert!(!cmd.contains(r"\\?\"), "verbatim prefix leaked: {cmd}");
            assert!(cmd.ends_with(" update --yes"), "{cmd}");

            let mcode_root = temp.path().join(".minimax-code");
            let mcode_launcher = mcode_root.join("mcode.cmd");
            std::fs::create_dir_all(&mcode_root).unwrap();
            std::fs::write(&mcode_launcher, "@echo off\r\n").unwrap();
            let canonical_mcode = mcode_launcher.canonicalize().unwrap();
            let clean_root = windows_shell_compatible_path(canonical_mcode.parent().unwrap());
            let (source, cmd) = selected_tool_update_command(
                "mcode",
                &canonical_mcode,
                &canonical_mcode,
                false,
                None,
                None,
            )
            .unwrap();
            assert_eq!(source, "powershell");
            assert_eq!(
                cmd,
                mcode_installer_update_command(&clean_root.to_string_lossy())
            );
        }
    }

    #[test]
    fn agy_windows_update_script_quotes_paths_and_verifies_download() {
        let script = agy_windows_update_script(
            "https://example.test/manifests/windows_amd64.json",
            Path::new(r"C:\Users\o'reilly\AppData\Local\agy\bin\agy.exe"),
            Path::new(r"C:\Windows\System32\curl.exe"),
        );
        assert!(
            script.contains("$manifestUrl = 'https://example.test/manifests/windows_amd64.json'")
        );
        assert!(script.contains(r"$bin = 'C:\Users\o''reilly\AppData\Local\agy\bin\agy.exe'"));
        assert!(script.contains(r"$curl = 'C:\Windows\System32\curl.exe'"));
        // 无进展超时 + 断点续传循环（不能交给 curl --retry，它会从 0 重下）
        for flag in [
            "--connect-timeout",
            "--speed-limit",
            "--speed-time",
            "'--connect-timeout', '30'",
            "'--speed-limit', '1024'",
            "'--speed-time', '60'",
        ] {
            assert!(script.contains(flag), "missing {flag}: {script}");
        }
        assert!(!script.contains("--retry"));
        assert!(script.contains("-fL -C - @a --progress-bar"));
        // 校验 SHA-512，先改名旧 exe 再移入，失败时改回
        assert!(script.contains("Get-FileHash -LiteralPath $staged -Algorithm SHA512"));
        assert!(script.contains("Move-Item -LiteralPath $bin -Destination $old"));
        assert!(script.contains("Move-Item -LiteralPath $staged -Destination $bin"));
        assert!(script.contains("Move-Item -LiteralPath $old -Destination $bin -Force"));
        assert!(script.contains("SHA-512 checksum mismatch"));
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn agy_update_windows_script_targets_platform_manifest() {
        let arch = match std::env::consts::ARCH {
            "x86_64" => "amd64",
            "aarch64" => "arm64",
            _ => return,
        };
        let launcher = Path::new(r"C:\Users\a-long-user-name\AppData\Local\agy\bin\agy.exe");
        let curl = Path::new(r"C:\Windows\System32\curl.exe");
        let script = agy_update_windows_script(launcher, curl).unwrap();
        assert!(script.contains(&format!(
            "{}/manifests/windows_{arch}.json",
            super::super::tool_version::AGY_UPDATER_BASE_URL,
        )));
        assert!(script.contains(r"C:\Users\a-long-user-name\AppData\Local\agy\bin\agy.exe"));
    }

    #[test]
    fn quote_path_if_spaced_quotes_posix_shell_metacharacters_and_keeps_safe_paths_bare() {
        for safe in [
            "/opt/homebrew/bin/brew",
            "/Users/me/.nvm/versions/node/v22.23.3/bin/npm",
            "/home/user/.local/share/pnpm/@anthropic-ai/bin+1/claude",
        ] {
            assert_eq!(quote_path_if_spaced(safe), safe, "{safe}");
        }

        for (unsafe_path, expected) in [
            ("", "''"),
            ("/Users/my name/bin/npm", "'/Users/my name/bin/npm'"),
            ("/Users/me/tools(dev)/npm", "'/Users/me/tools(dev)/npm'"),
            ("/Users/me/$HOME/npm", "'/Users/me/$HOME/npm'"),
            ("/Users/me/$(id)/npm", "'/Users/me/$(id)/npm'"),
            ("/Users/me/a&b;c/npm", "'/Users/me/a&b;c/npm'"),
            ("/Users/me/o'reilly/npm", r#"'/Users/me/o'"'"'reilly/npm'"#),
            ("~user/bin/npm", "'~user/bin/npm'"),
            ("/Users/测试/bin/npm", "'/Users/测试/bin/npm'"),
        ] {
            assert_eq!(quote_path_if_spaced(unsafe_path), expected, "{unsafe_path}");
        }
    }

    #[test]
    fn grok_unified_install_commands_and_detection() {
        assert!(GROK_INSTALL_UNIX.contains("https://x.ai/cli/unified/install.sh"));
        assert!(!GROK_INSTALL_UNIX.contains("https://x.ai/cli/install.sh"));
        assert!(is_grok_native_install(
            "/Users/me/.local/bin/grok",
            "/Users/me/.grok/downloads/agent-host-2.0.31-macos-aarch64",
        ));
        let bootstrap = grok_install_windows_bootstrap_script(GROK_INSTALL_WINDOWS_URL);
        assert!(bootstrap.contains(GROK_INSTALL_WINDOWS_URL), "{bootstrap}");
        assert!(
            bootstrap.contains(
                "-NoProfile -NonInteractive -ExecutionPolicy Bypass -File $__cc_switch_ps1"
            ),
            "{bootstrap}"
        );
        assert!(
            bootstrap.contains("if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }"),
            "{bootstrap}"
        );
        assert!(
            !bootstrap.contains("Invoke-Expression") && !bootstrap.contains("| iex"),
            "{bootstrap}"
        );
        #[cfg(target_os = "windows")]
        {
            use std::io::{Read, Write};
            let wsl_install =
                wsl_tool_action_shell_command("grok", ToolLifecycleAction::Install).unwrap();
            let wsl_update =
                wsl_tool_action_shell_command("grok", ToolLifecycleAction::Update).unwrap();
            assert!(wsl_install.contains("https://x.ai/cli/unified/install.sh"));
            assert!(wsl_update.contains("https://x.ai/cli/unified/install.sh"));
            assert!(!wsl_update.contains("npm install -g"));

            // Serve a script mimicking unified install.ps1: exits 1 only when run via -File.
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let addr = listener.local_addr().unwrap();
            let server = std::thread::spawn(move || {
                let body = "$failure = $true\nif ($PSCommandPath) { exit 1 }\n";
                for _ in 0..2 {
                    let (mut stream, _) = listener.accept().unwrap();
                    let mut req = [0u8; 1024];
                    let _ = stream.read(&mut req);
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    stream.write_all(resp.as_bytes()).unwrap();
                }
            });
            let url = format!("http://{addr}/install.ps1");
            let encoded = powershell_encoded_command(&grok_install_windows_bootstrap_script(&url));

            let direct = std::process::Command::new("powershell")
                .args([
                    "-NoProfile",
                    "-NonInteractive",
                    "-ExecutionPolicy",
                    "Bypass",
                    "-EncodedCommand",
                    &encoded,
                ])
                .output()
                .unwrap();
            assert_eq!(direct.status.code(), Some(1), "{direct:?}");

            let chained = std::process::Command::new("cmd")
                .args(["/D", "/S", "/C"])
                .arg(format!(
                    "powershell -NoProfile -NonInteractive -ExecutionPolicy Bypass -EncodedCommand {encoded} || echo NPM_FALLBACK_OK"
                ))
                .output()
                .unwrap();
            server.join().unwrap();
            assert!(chained.status.success(), "{chained:?}");
            let stdout = String::from_utf8_lossy(&chained.stdout);
            assert!(stdout.contains("NPM_FALLBACK_OK"), "{stdout}");
        }
    }
}
