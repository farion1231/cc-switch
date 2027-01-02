use crate::init_status::{InitErrorPayload, SkillsMigrationPayload};
use indexmap::IndexSet;
use regex::Regex;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::str::FromStr;
use std::sync::Arc;
use std::sync::LazyLock;
use tauri::AppHandle;
use tool_lifecycle_progress::ToolLifecycleProgress;

#[path = "tool_discovery.rs"]
pub(super) mod tool_discovery;
#[path = "tool_lifecycle_command.rs"]
mod tool_lifecycle_command;
#[path = "tool_lifecycle_progress.rs"]
mod tool_lifecycle_progress;
#[path = "tool_node_requirement.rs"]
mod tool_node_requirement;
#[path = "tool_process.rs"]
pub(super) mod tool_process;
#[path = "tool_uninstall.rs"]
mod tool_uninstall;
#[path = "tool_version.rs"]
pub(super) mod tool_version;
use tool_discovery::*;
use tool_lifecycle_command::*;
use tool_process::*;
use tool_version::*;

#[cfg(target_os = "windows")]
use std::os::windows::process::CommandExt;

#[cfg(target_os = "windows")]
pub(super) const CREATE_NO_WINDOW: u32 = 0x08000000;

/// 打开外部链接
/// 外部链接白名单：只允许 `http:` / `https:` / `mailto:`。
/// 不带协议的裸域名（如 `example.com/docs`）按旧行为补 `https://`；
/// `javascript:`、`file:`、`data:` 及其他自定义协议一律拒绝（前端已过滤，这里是第二道）。
fn validate_external_url(raw: &str) -> Result<String, String> {
    let raw = raw.trim();
    let parsed = match url::Url::parse(raw) {
        Ok(parsed) => parsed,
        Err(url::ParseError::RelativeUrlWithoutBase) => {
            url::Url::parse(&format!("https://{raw}")).map_err(|_| "链接格式无效".to_string())?
        }
        Err(_) => return Err("链接格式无效".to_string()),
    };
    match parsed.scheme() {
        "http" | "https" if parsed.host_str().is_some_and(|h| !h.is_empty()) => Ok(parsed.into()),
        "mailto" => Ok(parsed.into()),
        "http" | "https" => Err("链接格式无效".to_string()),
        _ => Err("只能打开 http、https 或 mailto 链接".to_string()),
    }
}

#[tauri::command]
pub async fn open_external(app: AppHandle, url: String) -> Result<bool, String> {
    let url = validate_external_url(&url)?;

    crate::host_open::open_url(&app, &url).map_err(|e| format!("打开链接失败: {e}"))?;

    Ok(true)
}

#[tauri::command]
pub async fn copy_text_to_clipboard(text: String) -> Result<bool, String> {
    // Use spawn_blocking to avoid blocking the async runtime
    // Clipboard access can block on some platforms and may have thread/loop constraints
    tokio::task::spawn_blocking(move || {
        let mut clipboard =
            arboard::Clipboard::new().map_err(|e| format!("访问系统剪贴板失败: {e}"))?;
        clipboard
            .set_text(text)
            .map_err(|e| format!("写入系统剪贴板失败: {e}"))?;
        Ok(true)
    })
    .await
    .map_err(|e| format!("剪贴板任务执行失败: {e}"))?
}

#[tauri::command]
pub async fn check_for_updates(handle: AppHandle) -> Result<bool, String> {
    crate::host_open::open_url(
        &handle,
        "https://github.com/farion1231/cc-switch/releases/latest",
    )
    .map_err(|e| format!("打开更新页面失败: {e}"))?;

    Ok(true)
}

/// 便携版新版本压缩包的下载地址，命名与 release.yml 的「Prepare Windows Assets」一致：
/// `CC-Switch-v<版本>-Windows[-arm64]-Portable.zip`。版本号不像版本号时返回 None。
fn portable_zip_url(version: &str, arm64: bool) -> Option<String> {
    let version = version.trim().trim_start_matches('v');
    let looks_like_version = version.starts_with(|c: char| c.is_ascii_digit())
        && version
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '+'));
    if !looks_like_version {
        return None;
    }
    let suffix = if arm64 { "-arm64" } else { "" };
    Some(format!(
        "https://github.com/farion1231/cc-switch/releases/download/v{version}/CC-Switch-v{version}-Windows{suffix}-Portable.zip"
    ))
}

/// 便携版更新：直接下载对应架构的新版压缩包（解压覆盖即可，数据在 ~/.cc-switch 不受影响）。
/// 不做原地替换自身 exe：那样很容易被杀毒软件当成病毒拦截。
#[tauri::command]
pub async fn open_portable_update_download(
    handle: AppHandle,
    version: String,
) -> Result<bool, String> {
    let url = portable_zip_url(&version, cfg!(target_arch = "aarch64"))
        .unwrap_or_else(|| "https://github.com/farion1231/cc-switch/releases/latest".to_string());
    crate::host_open::open_url(&handle, &url).map_err(|e| format!("打开更新页面失败: {e}"))?;

    Ok(true)
}

/// 判断是否为便携版（绿色版）运行
#[tauri::command]
pub async fn is_portable_mode() -> Result<bool, String> {
    Ok(crate::app_update::is_portable())
}

/// 获取应用启动阶段的初始化错误（若有）。
/// 用于前端在早期主动拉取，避免事件订阅竞态导致的提示缺失。
#[tauri::command]
pub async fn get_init_error() -> Result<Option<InitErrorPayload>, String> {
    Ok(crate::init_status::get_init_error())
}

/// 获取 JSON→SQLite 迁移结果（若有）。
/// 只返回一次 true，之后返回 false，用于前端显示一次性 Toast 通知。
#[tauri::command]
pub async fn get_migration_result() -> Result<bool, String> {
    Ok(crate::init_status::take_migration_success())
}

/// 获取 Skills 自动导入（SSOT）迁移结果（若有）。
/// 只返回一次 Some({count})，之后返回 None，用于前端显示一次性 Toast 通知。
#[tauri::command]
pub async fn get_skills_migration_result() -> Result<Option<SkillsMigrationPayload>, String> {
    Ok(crate::init_status::take_skills_migration_result())
}

#[derive(serde::Serialize)]
pub struct ToolVersion {
    name: String,
    version: Option<String>,
    latest_version: Option<String>, // 新增字段：最新版本
    error: Option<String>,
    /// 已定位到可执行文件、但 `--version` 报错退出（装了却跑不起来，如 Node 版本不达标）。
    /// 供前端区分"未安装"与"已安装·无法运行"，无需匹配 error 文案反推语义。
    installed_but_broken: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    desktop_installation: Option<crate::codex_config::CodexDesktopInstallation>,
    desktop_managed: bool,
    /// 工具运行环境: "windows", "wsl", "macos", "linux", "unknown"
    env_type: String,
    /// 当 env_type 为 "wsl" 时，返回该工具绑定的 WSL distro（用于按 distro 探测 shells）
    wsl_distro: Option<String>,
    /// 有新版本、但新版本要求的 Node 比这处安装用的新：前端不给升级按钮，提示先升级 Node。
    update_blocked_by_node: Option<tool_node_requirement::NodeRequirementGap>,
    manual_update_only: bool,
}

/// 「应用」页管理的一个 CLI 工具。新增工具只在 `TOOLS` 里加一项。
struct ToolSpec {
    id: &'static str,
    display_name: &'static str,
    /// npm 上的包名：版本检查、Node 要求检查、锚定升级与卸载都读它。
    /// hermes 走自己的 CLI/installer，agy 不在 npm。
    npm_package: Option<&'static str>,
    /// `npm i -g` 能否装上它。omp 的入口是 bun 脚本，npm 装上也跑不起来。
    npm_installable: bool,
    /// `npm i -g` 时须追加的参数（前导空格已含），静态安装命令和锚定到某处 npm 的
    /// 升级命令共用。
    ///
    /// Claude Code / OpenCode 的 postinstall 把平台 optional dependency 中的原生程序放到
    /// bin/claude.exe / bin/opencode.exe。npm 12 拦截该脚本时会留下文本占位文件，
    /// Windows 执行后报“与 Windows 版本不兼容”。
    /// Grok Build 的 bin/grok 是 node launcher，postinstall 才把 optional dependency 里的
    /// 平台二进制解到 `~/.grok/bin/grok-<version>` 并 relink `grok`；被拦后 launcher 只要见到
    /// `~/.grok/bin/grok` 就直接运行它、不比对版本，于是 npm 升级 exit 0 却仍跑旧版。
    /// MiniMax Code 依赖 better-sqlite3 的安装脚本：npm 12 默认拦截依赖的 install 脚本，
    /// 只放行 `--allow-scripts` 列出的包（按注册表包名匹配），被拦后 SQLite 不可用；
    /// `--ignore-scripts=false` / `--include=optional` 抵消用户 npmrc 里的相反设置。
    /// npm 10/11 上这串参数无副作用（实测 exit 0、脚本照常执行）。整段 `--allow-scripts=…`
    /// 加双引号：逗号在 PowerShell 里会被当成数组分隔符，bash/cmd 都会剥掉这层引号。
    npm_install_args: &'static str,
    /// 工具自带的升级子命令。
    ///
    /// `omp update` 自己识别 brew / mise / nix / bun / npm / 预编译二进制并照原渠道升级，
    /// 非 TTY 下不询问，失败退出码非 0；Nix 安装它只打印提示就 exit 0，见
    /// `anchored_command_from_paths` 的 Nix 门控。
    /// MiniMax Code 虽有 `mcode update`，却刻意不填：它在 stdin/stdout 非 TTY 时只打印
    /// "No interactive confirmation is available" 就 exit 0、并不安装。静默 lifecycle 的
    /// `cmd.output()` 正是非 TTY，填上会让 `mcode update || <fallback>` 的兜底永不触发。
    official_update_args: Option<&'static str>,
    /// 该工具在 npm 上的预发布通道 tag(靠前者优先)。仅当本地版本已**严格领先**
    /// `latest` 时才会被补查 —— 让主动在抢先通道的用户(如走 Claude Code 的 `next`)
    /// 看到与所在通道对齐的"最新版本",同时绝不把稳定通道用户暴露给预发布版。
    /// 空切片表示该工具只看 `latest`、不补查。
    ///
    /// 为何不通用覆盖所有工具:各家预发布 tag 命名互不统一(codex=alpha/beta/native、
    /// gemini=nightly/preview、openclaw=alpha/beta),且 codex 的 beta/native 是
    /// `0.1.x` 时间戳式版本、gemini 有误发的 `false` tag —— 这些脏值虽会被
    /// `pick_latest_version` 的版本比较挡掉,但维护成本与误报风险不值当,故暂只为
    /// Claude Code 启用。
    npm_prerelease_tags: &'static [&'static str],
}

impl ToolSpec {
    const fn npm(id: &'static str, display_name: &'static str, package: &'static str) -> Self {
        Self {
            npm_package: Some(package),
            ..Self::not_on_npm(id, display_name)
        }
    }

    const fn not_on_npm(id: &'static str, display_name: &'static str) -> Self {
        Self {
            id,
            display_name,
            npm_package: None,
            npm_installable: true,
            npm_install_args: "",
            official_update_args: None,
            npm_prerelease_tags: &[],
        }
    }

    const fn npm_install_args(mut self, args: &'static str) -> Self {
        self.npm_install_args = args;
        self
    }

    const fn not_npm_installable(mut self) -> Self {
        self.npm_installable = false;
        self
    }

    const fn official_update(mut self, args: &'static str) -> Self {
        self.official_update_args = Some(args);
        self
    }

    const fn npm_prerelease(mut self, tags: &'static [&'static str]) -> Self {
        self.npm_prerelease_tags = tags;
        self
    }

    fn npm_install_command(&self) -> Option<String> {
        let package = self.npm_package.filter(|_| self.npm_installable)?;
        Some(format!(
            "npm i -g {package}@latest{}",
            self.npm_install_args
        ))
    }
}

/// 不认识的工具名：没有 npm 包、没有自升级命令。
static UNKNOWN_TOOL: ToolSpec = ToolSpec::not_on_npm("", "Unknown");

const OPENCODE_V2_NPM_PACKAGE: &str = "@opencode/cli";
const KIMI_V2_NPM_PACKAGE: &str = "@moonshot-ai/kimi";

/// 顺序即「应用」页与批量安装 / 升级的顺序。
static TOOLS: [ToolSpec; 18] = [
    ToolSpec::npm("claude", "Claude Code", "@anthropic-ai/claude-code")
        .npm_install_args(
            " --ignore-scripts=false --include=optional --allow-scripts=@anthropic-ai/claude-code",
        )
        .official_update("update")
        .npm_prerelease(&["next"]),
    ToolSpec::npm("codex", "Codex", "@openai/codex").official_update("update"),
    ToolSpec::npm("gemini", "Gemini CLI", "@google/gemini-cli"),
    ToolSpec::npm("grok", "Grok Build", "@xai-official/grok")
        .npm_install_args(
            " --ignore-scripts=false --include=optional --allow-scripts=@xai-official/grok",
        )
        .official_update("update"),
    ToolSpec::npm("opencode", "OpenCode", "opencode-ai")
        .npm_install_args(" --ignore-scripts=false --include=optional --allow-scripts=opencode-ai")
        .official_update("upgrade"),
    ToolSpec::npm("openclaw", "OpenClaw", "openclaw").official_update("update --yes"),
    ToolSpec::not_on_npm("hermes", "Hermes").official_update("update"),
    ToolSpec::npm("pi", "Pi", "@earendil-works/pi-coding-agent").official_update("update"),
    ToolSpec::npm("mcode", "MiniMax Code", "@minimax-ai/code").npm_install_args(
        " --ignore-scripts=false --include=optional \"--allow-scripts=@minimax-ai/code,better-sqlite3\"",
    ),
    ToolSpec::npm("kimi", "Kimi Code", "@moonshot-ai/kimi-code").official_update("upgrade --yes"),
    // dsh 0.3.x 的运行时依赖（subprocess-local / koffi / node-pty / protobufjs）在
    // install/postinstall 里准备原生模块；npm 新版默认拦截安装脚本，不放行会导致升级后
    // dsh 无法正常运行。npm 10/11 上该参数无副作用。
    ToolSpec::npm("dsh", "DeepSeek Harness", "@deepseek-ai/dsh").npm_install_args(
        " --engine-strict --allow-scripts=@deepseek-ai/dsh-subprocess-local,koffi,node-pty,protobufjs",
    ),
    ToolSpec::not_on_npm("agy", "Antigravity CLI").official_update("update"),
    ToolSpec::npm("omp", "Oh My Pi", "@oh-my-pi/pi-coding-agent")
        .not_npm_installable()
        .official_update("update"),
    ToolSpec::npm("copilot", "GitHub Copilot CLI", "@github/copilot")
        .npm_prerelease(&["prerelease"]),
    // `codebuddy update` 无交互确认：按自身安装方式升级（npm 会用 `--prefix` 钉在正在运行的
    // 那份上，pnpm/bun 各用自己的命令，原生版走官方 installer），装完核对版本；失败或认不出
    // 安装方式（会提示手动 `npm install -g`）时 exit 1，由 `|| <npm fallback>` 兜底。
    // 依赖没有 install 脚本，npm 12 不需要 `--allow-scripts`。
    ToolSpec::npm("codebuddy", "WorkBuddy Code", "@tencent-ai/codebuddy-code")
        .official_update("update"),
    // Qoder CLI 国际版 / 国内版是两个不同的 CLI（`qodercli` / `qoderclicn`），同一个应用按
    // `qoderEdition` 只管其中一个。新装走官方原生 installer；旧的 npm 安装照常锚定升级。
    ToolSpec::npm("qoder", "Qoder CLI", "@qoder-ai/qodercli").official_update("update"),
    ToolSpec::npm("qodercn", "Qoder CLI CN", "@qodercn-ai/qoderclicn").official_update("update"),
    ToolSpec::not_on_npm("step", "Step Code").official_update("update"),
];

/// 工具 ID 对应的可执行文件名。Qoder 的 `qoder` / `qodercn` 是和 IDE 共用的分发器，
/// 探测版本、定位、升级都看 CLI 本体，免得把只装了 IDE 当成装了 CLI。
pub(super) fn tool_executable(tool: &str) -> &str {
    match tool {
        "qoder" => "qodercli",
        "qodercn" => "qoderclicn",
        _ => tool,
    }
}

fn known_tool(id: &str) -> Option<&'static ToolSpec> {
    TOOLS.iter().find(|tool| tool.id == id)
}

fn tool_spec(id: &str) -> &'static ToolSpec {
    known_tool(id).unwrap_or(&UNKNOWN_TOOL)
}

/// 一处安装归属的 npm 包，以及 `npm i -g` 它时要追加的参数（前导空格已含）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct NpmPackage {
    pub(super) name: &'static str,
    pub(super) install_args: &'static str,
}

/// OpenCode 2 是与 1.x 并行发布的另一条线：npm 包 `@opencode/cli`、安装脚本
/// `opencode.ai/v2/install`、brew `anomalyco/tap/opencode-v2`，从 1.x 升上去要用户自己跑
/// `opencode upgrade --major`（首次启动会迁移共用的 opencode.db）。`TOOLS` 里登记的仍是 1.x
/// 的 `opencode-ai`，安装按钮也只装 1.x；应用页只跟着本地已装的那条线查版本、升级、卸载，
/// 从不替用户换线。两个包都提供 `opencode` 命令，pnpm 给 2.x 装 `opencode-ai` 会静默顶掉
/// 2.x 的入口（npm 则 EEXIST 失败），所以拼包管理器命令前必须先认对是哪条线。
pub(super) const OPENCODE_V2_NPM: NpmPackage = NpmPackage {
    name: "@opencode/cli",
    install_args: " --ignore-scripts=false --include=optional --allow-scripts=@opencode/cli",
};

/// 版本号是否属于 OpenCode 2 及以后（1.x 之外的线）。认不出的版本按 1.x 处理。
pub(super) fn is_opencode_v2_version(version: &str) -> bool {
    parse_semver(version).is_some_and(|([major, ..], _)| major >= 2)
}

/// 真身路径（或 Windows npm `.cmd` shim 的内容）是否落在 `@opencode/cli` 包里。
/// npm / pnpm / bun 的全局安装都形如 `.../node_modules/@opencode/cli/bin/opencode.exe`。
pub(super) fn mentions_opencode_v2_package(text: &str) -> bool {
    text.replace('\\', "/")
        .to_ascii_lowercase()
        .contains("node_modules/@opencode/cli/")
}

/// 看版本号挑 npm 包：版本探测、Node 要求检查用（此时只有 `--version` 的结果）。
pub(super) fn npm_package_for_version(tool: &str, version: Option<&str>) -> Option<NpmPackage> {
    if tool == "opencode" && version.is_some_and(is_opencode_v2_version) {
        return Some(OPENCODE_V2_NPM);
    }
    let spec = tool_spec(tool);
    spec.npm_package.map(|name| NpmPackage {
        name,
        install_args: spec.npm_install_args,
    })
}

/// 看安装位置挑 npm 包：锚定升级、卸载用。POSIX 只看真身路径（纯函数）；Windows 的
/// npm / pnpm 入口是 `.cmd` shim、不是软链，真身就是它自己，要读 shim 内容才知道指向哪个包。
/// Volta 的入口是它自己的 shim 程序，两边都看不出，按 1.x 处理。
pub(super) fn npm_package_for_install(
    tool: &str,
    bin_path: &str,
    real: &str,
) -> Option<NpmPackage> {
    if tool == "opencode"
        && (mentions_opencode_v2_package(real) || windows_shim_mentions_opencode_v2(bin_path))
    {
        return Some(OPENCODE_V2_NPM);
    }
    npm_package_for_version(tool, None)
}

#[cfg(target_os = "windows")]
fn windows_shim_mentions_opencode_v2(bin_path: &str) -> bool {
    bin_path.to_ascii_lowercase().ends_with(".cmd")
        && std::fs::read_to_string(bin_path).is_ok_and(|shim| mentions_opencode_v2_package(&shim))
}

#[cfg(not(target_os = "windows"))]
fn windows_shim_mentions_opencode_v2(_bin_path: &str) -> bool {
    false
}

#[derive(Debug, Clone, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WslShellPreferenceInput {
    #[serde(default)]
    pub wsl_shell: Option<String>,
    #[serde(default)]
    pub wsl_shell_flag: Option<String>,
}

// Keep platform-specific env detection in one place to avoid repeating cfg blocks.
#[cfg(target_os = "windows")]
fn tool_env_type_and_wsl_distro(tool: &str) -> (String, Option<String>) {
    if let Some(distro) = wsl_distro_for_tool(tool) {
        ("wsl".to_string(), Some(distro))
    } else {
        ("windows".to_string(), None)
    }
}

#[cfg(target_os = "macos")]
fn tool_env_type_and_wsl_distro(_tool: &str) -> (String, Option<String>) {
    ("macos".to_string(), None)
}

#[cfg(target_os = "linux")]
fn tool_env_type_and_wsl_distro(_tool: &str) -> (String, Option<String>) {
    ("linux".to_string(), None)
}

#[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
fn tool_env_type_and_wsl_distro(_tool: &str) -> (String, Option<String>) {
    ("unknown".to_string(), None)
}

/// 手动强刷时使宿主环境快照、包管理器目录缓存及探测结果缓存全部失效。
#[tauri::command]
pub fn refresh_tool_probe_env() {
    invalidate_tool_probe_caches();
    invalidate_manager_bin_cache();
}

#[tauri::command]
pub async fn get_tool_versions(
    tools: Option<Vec<String>>,
    wsl_shell_by_tool: Option<HashMap<String, WslShellPreferenceInput>>,
) -> Result<Vec<ToolVersion>, String> {
    let requested: Vec<&str> = match tools.as_deref() {
        Some(tools) => normalize_requested_tools(tools),
        None => TOOLS.iter().map(|tool| tool.id).collect(),
    };
    // 各工具互不依赖，并发探测：总耗时取最慢的那个，而不是逐个累加（启动后台检查一次
    // 传入全部工具）。join_all 保持输入顺序。
    let results = futures::future::join_all(requested.into_iter().map(|tool| {
        let pref = wsl_shell_by_tool.as_ref().and_then(|m| m.get(tool));
        let tool_wsl_shell = pref.and_then(|p| p.wsl_shell.as_deref());
        let tool_wsl_shell_flag = pref.and_then(|p| p.wsl_shell_flag.as_deref());
        get_single_tool_version_impl(tool, tool_wsl_shell, tool_wsl_shell_flag)
    }))
    .await;

    Ok(results)
}

// 不同工具仍可能共用 pnpm/npm 的全局目录。先保守地串行化所有安装写入，
// 并在排队前锁定工具，防止页面重挂或另一 IPC 调用重复提交同一工具。
struct ToolLifecycleCoordinator {
    tools: HashMap<&'static str, Arc<tokio::sync::Mutex<()>>>,
    execution: Arc<tokio::sync::Mutex<()>>,
}

impl Default for ToolLifecycleCoordinator {
    fn default() -> Self {
        Self {
            tools: TOOLS
                .iter()
                .map(|tool| tool.id)
                .chain(["claude-desktop"])
                .map(|id| (id, Arc::new(tokio::sync::Mutex::new(()))))
                .collect(),
            execution: Arc::new(tokio::sync::Mutex::new(())),
        }
    }
}

impl ToolLifecycleCoordinator {
    #[cfg(test)]
    async fn run<F>(&self, tools: Vec<&'static str>, operation: F) -> Result<(), String>
    where
        F: FnOnce(&[&str]) -> Result<(), String> + Send + 'static,
    {
        self.run_with_queue_notice(tools, || {}, operation).await
    }

    /// 按工具加锁后串行执行 `operation`；要等前一个工具的写入结束时先调用
    /// `on_queued`，让界面显示「排队中」而不是一直转圈。
    async fn run_with_queue_notice<Q, F>(
        &self,
        tools: Vec<&'static str>,
        on_queued: Q,
        operation: F,
    ) -> Result<(), String>
    where
        Q: FnOnce(),
        F: FnOnce(&[&str]) -> Result<(), String> + Send + 'static,
    {
        let tool_guards = tools
            .iter()
            .map(|tool| {
                self.tools
                    .get(tool)
                    .ok_or_else(|| format!("Unsupported tool action target: {tool}"))?
                    .clone()
                    .try_lock_owned()
                    // 稳定错误码供前端区分后台任务仍在进行与真正的执行失败。
                    .map_err(|_| "TOOL_ACTION_IN_PROGRESS".to_string())
            })
            .collect::<Result<Vec<_>, _>>()?;
        let execution_guard = match self.execution.clone().try_lock_owned() {
            Ok(guard) => guard,
            Err(_) => {
                on_queued();
                self.execution.clone().lock_owned().await
            }
        };

        // 必须把锁移进 blocking 任务：即使等待它的 IPC future 被取消，
        // 子进程仍会继续运行，直到它真正退出前都不能允许下一次写入。
        // 局部变量按声明的逆序释放：工具锁要先于执行锁放开，否则排队的下一个写入
        // 拿到执行锁、跑完之后，紧接着对这个工具的请求还会撞上没放开的工具锁。
        tokio::task::spawn_blocking(move || {
            let _execution_guard = execution_guard;
            let _tool_guards = tool_guards;
            let result = operation(&tools);
            // 安装/升级/卸载后可能变更了工具路径、版本或包管理器目录，失效所有探测缓存。
            invalidate_tool_probe_caches();
            invalidate_manager_bin_cache();
            result
        })
        .await
        .map_err(|e| format!("tool lifecycle task join error: {e}"))?
    }
}

static TOOL_LIFECYCLE: LazyLock<ToolLifecycleCoordinator> =
    LazyLock::new(ToolLifecycleCoordinator::default);

/// Display-only plan. Execution regenerates it under the lifecycle lock and rejects changes.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ToolUninstallPlan {
    tool: String,
    path: String,
    real_path: String,
    command: String,
    native: bool,
    wsl_distro: Option<String>,
}

/// One installation offered in the uninstall dialog: a plan, or why it must be removed manually.
#[derive(Debug, serde::Serialize)]
pub struct ToolUninstallCandidate {
    #[serde(flatten)]
    install: ToolInstallation,
    plan: Option<ToolUninstallPlan>,
    unavailable_reason: Option<String>,
    /// A copy the tool's own updater recreates (Grok in npm mode), so removing it alone is temporary.
    reinstalled_by_updater: bool,
}

#[tauri::command]
pub async fn prepare_tool_uninstall(
    tool: String,
    wsl_shell_by_tool: Option<HashMap<String, WslShellPreferenceInput>>,
) -> Result<Vec<ToolUninstallCandidate>, String> {
    if known_tool(&tool).is_none() {
        return Err(format!("Unsupported tool action target: {tool}"));
    }
    tokio::task::spawn_blocking(move || {
        let pref = wsl_shell_by_tool
            .as_ref()
            .and_then(|prefs| prefs.get(&tool));
        tool_uninstall::candidates(&tool, pref)
    })
    .await
    .map_err(|e| format!("uninstall plan task join error: {e}"))?
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ToolUpdatePlan {
    tool: String,
    path: String,
    real_path: String,
    version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    target_version: Option<String>,
    source: String,
    command: String,
}

#[derive(serde::Serialize)]
pub struct ToolInstallationUpdate {
    installation: ToolInstallation,
    real_path: PathBuf,
    package_version: Option<String>,
    latest_version: Option<String>,
    update_blocked_by_node: Option<tool_node_requirement::NodeRequirementGap>,
    plan: Option<ToolUpdatePlan>,
}

#[tauri::command]
pub async fn get_tool_installation_updates(
    tool: String,
    path: Option<PathBuf>,
    include_latest: Option<bool>,
) -> Result<Vec<ToolInstallationUpdate>, String> {
    if known_tool(&tool).is_none() {
        return Err("Unsupported tool".into());
    }
    #[cfg(target_os = "windows")]
    if wsl_distro_for_tool(&tool).is_some() {
        return Ok(Vec::new());
    }
    let selected = tool.clone();
    let installs = {
        let _permit = local_probe_semaphore().acquire().await.ok();
        tokio::task::spawn_blocking(move || {
            let installs = enumerate_tool_installations_at(&selected, path.as_deref())?
                .into_iter()
                .map(|install| {
                    let launcher = Path::new(&install.path);
                    let package_version = (!install.runnable)
                        .then(|| global_node_package_version(&selected, launcher, &install.real))
                        .flatten();
                    let plan = plan_selected_tool_update(&selected, &install);
                    let can_check_latest = install.runnable
                        && (plan.is_some()
                            || tool_version::installation_supports_update_check(
                                &selected,
                                launcher,
                                &install.real,
                                install.version.as_deref(),
                            ));
                    (install, package_version, plan, can_check_latest)
                })
                .collect::<Vec<_>>();
            Ok::<_, String>(installs)
        })
        .await
        .map_err(|error| error.to_string())??
    };
    let client = crate::proxy::http_client::get();
    Ok(futures::future::join_all(installs.into_iter().map(
        |(install, package_version, plan, can_check_latest)| {
            let client = &client;
            let tool = &tool;
            async move {
                let latest_version = if include_latest.unwrap_or(true) && can_check_latest {
                    latest_version_for_installation(
                        client,
                        tool,
                        Path::new(&install.path),
                        &install.real,
                        install.version.as_deref(),
                    )
                    .await
                } else {
                    None
                };
                // The npm-family plan installs @latest. A newer prerelease shown by
                // discovery does not authorize that plan to install stable.
                // A copy already on a prerelease may move to the exact newer
                // prerelease: the unpinned plan was refused, so pin it here.
                let pinned_prerelease =
                    pinned_prerelease_update(install.version.as_deref(), latest_version.as_deref());
                let plan = match plan {
                    Some(plan)
                        if !is_node_package_manager_source(&plan.source)
                            || latest_version.is_none() =>
                    {
                        Some(plan)
                    }
                    Some(_) => plan_selected_tool_update_for_version(
                        tool,
                        &install,
                        latest_version.as_deref(),
                    ),
                    None if pinned_prerelease => plan_selected_tool_update_for_version(
                        tool,
                        &install,
                        latest_version.as_deref(),
                    )
                    .filter(|plan| is_node_package_manager_source(&plan.source)),
                    None => None,
                }
                .filter(|plan| {
                    !is_node_package_manager_source(&plan.source)
                        || pinned_prerelease
                        || !latest_version
                            .as_deref()
                            .is_some_and(tool_version::version_is_prerelease)
                });
                let update_blocked_by_node = match (
                    plan.as_ref(),
                    install.version.as_deref(),
                    latest_version.as_deref(),
                ) {
                    (Some(plan), Some(current), Some(target))
                        if matches!(plan.source.as_str(), "npm" | "pnpm")
                            && tool_version::compare_semver(current, target)
                                == Some(std::cmp::Ordering::Less) =>
                    {
                        tool_node_requirement::selected_node_update_node_gap(
                            client,
                            tool,
                            PathBuf::from(&install.path),
                            install.real.clone(),
                            target,
                        )
                        .await
                    }
                    _ => None,
                };
                ToolInstallationUpdate {
                    real_path: install.real.clone(),
                    installation: install,
                    package_version,
                    latest_version,
                    update_blocked_by_node,
                    plan,
                }
            }
        },
    ))
    .await)
}

/// Rebuild a confirmed plan under the lifecycle lock. Never execute preview text
/// received through IPC or fall back to a different installation.
fn matching_tool_update_plan(
    tool: &str,
    installs: &[ToolInstallation],
    confirmed: &ToolUpdatePlan,
) -> Option<ToolUpdatePlan> {
    installs
        .iter()
        .find(|install| install.path == confirmed.path)
        .and_then(|install| {
            plan_selected_tool_update_for_version(
                tool,
                install,
                confirmed.target_version.as_deref(),
            )
        })
        .filter(|plan| plan == confirmed)
}

fn checked_tool_update_command(tool: &str, confirmed: &ToolUpdatePlan) -> Result<String, String> {
    let installs = enumerate_tool_installations(tool)?;
    let plan = matching_tool_update_plan(tool, &installs, confirmed).ok_or(
        "Installation changed since the update preview. Check installations and confirm again.",
    )?;
    tool_node_requirement::check_codex_platform_package(&plan)?;
    // 已确认计划的执行路径也要过全局 scoop 权限闸门（#10452 复核意见）：缺管理员权限时
    // scoop 只打印 `You need admin rights...` 再 `exit 1`，而正式版 `scoop.cmd` 不传退出码
    // （返回 0），靠退出码判不了——所以拼 batch 行、执行之前先拦。文案与另一条执行路径共用
    // `scoop_global_update_denied`。
    #[cfg(target_os = "windows")]
    if let Some(error) = scoop_global_update_denied_for_path(&plan.path, process_elevated) {
        return Err(error);
    }
    #[cfg(target_os = "windows")]
    return Ok(format!(
        "@chcp 65001>nul\r\n@echo off\r\n{}\r\nexit /b %errorlevel%",
        windows_wrap_batch_command(&plan.command)
    ));
    #[cfg(not(target_os = "windows"))]
    Ok(format!("set -e\n{}", plan.command))
}

#[derive(Clone, Copy, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum InstallMethod {
    Curl,
    Homebrew,
    Powershell,
    Cmd,
    Npm,
    NpmLegacy,
    NpmModern,
    Pnpm,
    PnpmBuild,
    Yarn,
    Bun,
}

#[derive(serde::Deserialize)]
struct AppInstaller {
    platforms: Vec<String>,
    command: String,
}

type InstallCatalogue = HashMap<String, HashMap<String, AppInstaller>>;

static INSTALLERS: LazyLock<Result<InstallCatalogue, serde_json::Error>> =
    LazyLock::new(|| serde_json::from_str(include_str!("../../../src/config/appInstallers.json")));

pub(super) fn current_install_platform() -> &'static str {
    if cfg!(target_os = "macos") {
        "macos"
    } else if cfg!(target_os = "windows") {
        "windows"
    } else {
        "linux"
    }
}

pub(super) fn app_has_direct_installer(tool: &str, method: &str, platform: &str) -> bool {
    INSTALLERS
        .as_ref()
        .ok()
        .and_then(|catalogue| catalogue.get(tool))
        .and_then(|channels| channels.get(method))
        .is_some_and(|installer| installer.platforms.iter().any(|target| target == platform))
}

/// Whether `tool` documents `channel` on `platform` in CC Switch's install catalog
/// (`appInstallers.json` + `installCommands.ts`). This only decides which directories to
/// search and whether a channel CC Switch cannot update itself gets the Update Guide.
/// Never use it to decide whether an installation can be updated: the catalog lists what
/// we recommend, so gating on it silently hides updates for every channel it omits.
/// `resolve_update_command` answers that.
pub(super) fn tool_documents_install_channel(tool: &str, channel: &str, platform: &str) -> bool {
    match channel {
        "npm" => ["npm", "npm-legacy", "npm-modern"]
            .into_iter()
            .any(|method| app_has_direct_installer(tool, method, platform)),
        "volta" | "nvm" | "fnm" => tool_documents_install_channel(tool, "npm", platform),
        "pnpm" => ["pnpm", "pnpm-build"]
            .into_iter()
            .any(|method| app_has_direct_installer(tool, method, platform)),
        "yarn" | "bun" | "curl" => app_has_direct_installer(tool, channel, platform),
        "homebrew" => {
            app_has_direct_installer(tool, "homebrew", platform)
                || (platform == "linux" && tool == "copilot")
        }
        "powershell" => {
            app_has_direct_installer(tool, "powershell", platform)
                || app_has_direct_installer(tool, "cmd", platform)
        }
        "scoop" => platform == "windows" && matches!(tool, "claude" | "codex" | "opencode"),
        "winget" => {
            platform == "windows"
                && matches!(tool, "claude" | "codex" | "grok" | "opencode" | "copilot")
        }
        "choco" => platform == "windows" && tool == "opencode",
        "vite" => tool == "opencode",
        "mise" => tool == "opencode" || (matches!(platform, "macos" | "linux") && tool == "omp"),
        "nix" => {
            matches!(platform, "macos" | "linux") && matches!(tool, "openclaw" | "hermes" | "omp")
        }
        "macports" => platform == "macos" && tool == "gemini",
        "msi" => platform == "windows" && tool == "copilot",
        _ => false,
    }
}

fn app_install_command(
    app: &str,
    method: InstallMethod,
    platform: &str,
) -> Result<&'static str, String> {
    let method = match method {
        InstallMethod::Curl => "curl",
        InstallMethod::Homebrew => "homebrew",
        InstallMethod::Powershell => "powershell",
        InstallMethod::Cmd => "cmd",
        InstallMethod::Npm => "npm",
        InstallMethod::NpmLegacy => "npm-legacy",
        InstallMethod::NpmModern => "npm-modern",
        InstallMethod::Pnpm => "pnpm",
        InstallMethod::PnpmBuild => "pnpm-build",
        InstallMethod::Yarn => "yarn",
        InstallMethod::Bun => "bun",
    };
    INSTALLERS
        .as_ref()
        .map_err(|_| "Invalid bundled installation catalogue".to_string())?
        .get(app)
        .and_then(|channels| channels.get(method))
        .filter(|installer| installer.platforms.iter().any(|target| target == platform))
        .map(|installer| installer.command.as_str())
        .ok_or_else(|| {
            "This install method is unavailable for the selected app and platform.".into()
        })
}

/// Bind a bundled command to the manager resolved by PATH-only preflight.
#[cfg(any(target_os = "windows", test))]
fn bind_install_executable(
    command: &str,
    manager: &str,
    executable: &str,
) -> Result<String, String> {
    let arguments = command
        .strip_prefix(manager)
        .and_then(|tail| tail.strip_prefix(' '))
        .ok_or("The bundled command does not match the selected package manager.")?;
    Ok(format!("{executable} {arguments}"))
}

#[cfg(target_os = "windows")]
fn windows_manager_batch(command: &str, manager: &str, launcher: &Path) -> Result<String, String> {
    let launcher = windows_shell_compatible_path(launcher);
    // This is batch text, with no CALL reparse: percent needs one escaping pass.
    let executable = win_double_quote(&launcher.to_string_lossy().replace('%', "%%"));
    let bound = bind_install_executable(command, manager, &executable)?;
    // A .cmd manager tail-chains the batch; a native manager returns its exit
    // code at EOF. Neither needs CALL (which corrupts quoted caret paths).
    Ok(format!("@echo off\r\n@chcp 65001>nul\r\n{bound}\r\n"))
}

#[cfg(any(target_os = "windows", test))]
fn windows_terminal_method_allowed(
    method: InstallMethod,
    preferred_terminal: Option<&str>,
) -> bool {
    let terminal = preferred_terminal
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or("cmd");
    match method {
        InstallMethod::Powershell => matches!(terminal, "powershell" | "wt"),
        InstallMethod::Cmd => matches!(terminal, "cmd" | "wt"),
        _ => true,
    }
}

#[cfg(target_os = "windows")]
fn windows_system32_dir() -> PathBuf {
    PathBuf::from(
        std::env::var_os("SystemRoot").unwrap_or_else(|| std::ffi::OsString::from(r"C:\Windows")),
    )
    .join("System32")
}

#[cfg(target_os = "windows")]
fn windows_cmd_exe() -> PathBuf {
    windows_system32_dir().join("cmd.exe")
}

#[cfg(target_os = "windows")]
fn resolve_windows_powershell() -> Option<PathBuf> {
    if let Ok(Some(resolved)) = resolve_path_default_entry(
        "powershell",
        CommandDeadline::from_timeout(Some(std::time::Duration::from_secs(5))),
    ) {
        return Some(resolved.launcher);
    }
    let system_powershell = windows_system32_dir()
        .join("WindowsPowerShell")
        .join("v1.0")
        .join("powershell.exe");
    if system_powershell.is_file() {
        return Some(system_powershell);
    }
    resolve_path_default_entry(
        "pwsh",
        CommandDeadline::from_timeout(Some(std::time::Duration::from_secs(5))),
    )
    .ok()
    .flatten()
    .map(|resolved| resolved.launcher)
}

#[cfg(target_os = "windows")]
fn resolve_windows_curl() -> Option<PathBuf> {
    let path_curl = resolve_path_default_entry(
        "curl",
        CommandDeadline::from_timeout(Some(std::time::Duration::from_secs(5))),
    )
    .ok()
    .flatten()
    .map(|resolved| resolved.launcher);
    if let Some(launcher) = path_curl.as_ref().filter(|path| {
        path.extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"))
    }) {
        return Some(launcher.clone());
    }
    let system_curl = windows_system32_dir().join("curl.exe");
    if system_curl.is_file() {
        return Some(system_curl);
    }
    path_curl
}

#[cfg(any(target_os = "windows", test))]
fn extract_windows_powershell_installer_url(command: &str) -> Result<&str, String> {
    let trimmed = command.trim();
    let url = if let Some(url) = trimmed
        .strip_prefix("irm ")
        .and_then(|rest| rest.strip_suffix(" | iex"))
    {
        url
    } else if let Some(url) = trimmed
        .strip_prefix("iex (irm ")
        .and_then(|rest| rest.strip_suffix(')'))
    {
        url
    } else {
        return Err("Unsupported Windows PowerShell installer command.".into());
    };
    if !url.starts_with("https://")
        || url.chars().any(|ch| ch.is_whitespace() || ch.is_control())
        || url.contains('\'')
        || url.contains('"')
        || url.contains('`')
        || url.contains('$')
        || url.contains(';')
        || url.contains('|')
        || url.contains('&')
    {
        return Err("Unsupported Windows PowerShell installer URL.".into());
    }
    Ok(url)
}

#[cfg(any(target_os = "windows", test))]
const WINDOWS_POWERSHELL_PRELUDE: &str = concat!(
    r#"$env:PSModulePath = "$PSHOME\Modules;$env:PSModulePath"; "#,
    "$ProgressPreference = 'SilentlyContinue'; ",
    "$global:__cc_switch_read_host_counts = @{}; ",
    "$global:__cc_switch_read_host_total = 0; ",
    "function global:Read-Host { ",
    "param([Parameter(ValueFromRemainingArguments = $true)] $PromptArgs); ",
    "$global:__cc_switch_read_host_total++; ",
    "$key = [string]($PromptArgs -join ' '); ",
    "$count = if ($global:__cc_switch_read_host_counts.ContainsKey($key)) { $global:__cc_switch_read_host_counts[$key] + 1 } else { 1 }; ",
    "$global:__cc_switch_read_host_counts[$key] = $count; ",
    "if ($count -gt 3 -or $global:__cc_switch_read_host_total -gt 16) { ",
    "throw \"Non-interactive installer requires input: $key\" ",
    "}; ",
    "return '' ",
    "}; ",
);

#[cfg(any(target_os = "windows", test))]
fn windows_powershell_non_interactive_script(body: &str) -> String {
    format!(
        "{WINDOWS_POWERSHELL_PRELUDE}try {{ {body} }} catch {{ [Console]::Error.WriteLine($_.Exception.Message); $__cc_code = Get-Variable -Name LASTEXITCODE -ValueOnly -ErrorAction SilentlyContinue; if ($__cc_code -and $__cc_code -ne 0) {{ exit $__cc_code }} else {{ exit 1 }} }}"
    )
}

#[cfg(any(target_os = "windows", test))]
fn is_file_mode_powershell_installer_url(url: &str) -> bool {
    matches!(
        url,
        "https://grok.com/product/build/install.ps1" | "https://x.ai/cli/unified/install.ps1"
    )
}

#[cfg(any(target_os = "windows", test))]
fn windows_powershell_batch(command: &str, launcher: &Path) -> Result<String, String> {
    let url = extract_windows_powershell_installer_url(command)?;
    let launcher = windows_shell_compatible_path(launcher);
    let executable = win_double_quote(&launcher.to_string_lossy().replace('%', "%%"));
    // Scope ErrorAction Stop to the download so upstream install.ps1 non-terminating
    // errors keep their default behavior while network failures abort before running.
    // Grok's unified install.ps1 only calls `exit 1` when `$PSCommandPath` is non-empty
    // (exiting 0 under `irm | iex`), so stage it to a temporary `.ps1` and run `-File`.
    let body = if is_file_mode_powershell_installer_url(url) {
        let ps_single_quoted = launcher.to_string_lossy().replace('\'', "''");
        format!(
            "$__cc_switch_ps1 = Join-Path ([IO.Path]::GetTempPath()) ('cc-switch-install-' + [guid]::NewGuid().ToString('N') + '.ps1'); \
             try {{ \
               [Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12; \
               $__cc_switch_script = Invoke-RestMethod -Uri '{url}' -ErrorAction Stop; \
               [IO.File]::WriteAllText($__cc_switch_ps1, $__cc_switch_script, (New-Object Text.UTF8Encoding $true)); \
               & '{ps_single_quoted}' -NoProfile -NonInteractive -ExecutionPolicy Bypass -File $__cc_switch_ps1; \
               if ($LASTEXITCODE -ne 0) {{ exit $LASTEXITCODE }} \
             }} finally {{ \
               Remove-Item -LiteralPath $__cc_switch_ps1 -Force -ErrorAction SilentlyContinue \
             }}"
        )
    } else {
        format!(
            "$__cc_switch_script = Invoke-RestMethod -Uri '{url}' -ErrorAction Stop; Invoke-Expression $__cc_switch_script"
        )
    };
    let script = windows_powershell_non_interactive_script(&body);
    let encoded = tool_lifecycle_command::powershell_encoded_command(&script);
    Ok(format!(
        "@echo off\r\n@chcp 65001>nul\r\n{executable} -NoProfile -NonInteractive -ExecutionPolicy Bypass -EncodedCommand {encoded}\r\n"
    ))
}

#[cfg(any(target_os = "windows", test))]
fn extract_windows_cmd_installer_url(command: &str) -> Result<&str, String> {
    let rest = command
        .trim()
        .strip_prefix("curl -fsSL ")
        .ok_or_else(|| "Unsupported Windows CMD installer command.".to_string())?;
    let (url, tail) = rest
        .split_once(" -o install.cmd && install.cmd")
        .ok_or_else(|| "Unsupported Windows CMD installer command.".to_string())?;
    if !matches!(tail, "" | " && del install.cmd")
        || !url.starts_with("https://")
        || url.chars().any(char::is_whitespace)
        || url.contains('"')
        || url.contains('%')
        || url.contains('&')
        || url.contains('|')
    {
        return Err("Unsupported Windows CMD installer URL.".into());
    }
    Ok(url)
}

#[cfg(any(target_os = "windows", test))]
fn windows_cmd_batch(command: &str, curl_launcher: &Path) -> Result<String, String> {
    let url = extract_windows_cmd_installer_url(command)?;
    let curl_launcher = windows_shell_compatible_path(curl_launcher);
    let is_batch_shim = curl_launcher
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("cmd") || ext.eq_ignore_ascii_case("bat"));
    // `call` runs a second percent-expansion pass on batch wrappers, so double again.
    let escaped_path = if is_batch_shim {
        curl_launcher.to_string_lossy().replace('%', "%%%%")
    } else {
        curl_launcher.to_string_lossy().replace('%', "%%")
    };
    let executable = win_double_quote(&escaped_path);
    let curl_invocation = if is_batch_shim {
        format!("call {executable}")
    } else {
        executable
    };
    // Run inside the auto-cleaned temp script directory (%~dp0) rather than
    // System32, and tail-chain install.cmd without CALL.
    Ok(format!(
        "@echo off\r\n@chcp 65001>nul\r\ncd /d \"%~dp0\" || exit /b %errorlevel%\r\n{curl_invocation} -fsSL \"{url}\" -o \"%~dp0install.cmd\"\r\nif errorlevel 1 exit /b %errorlevel%\r\n\"%~dp0install.cmd\"\r\n"
    ))
}

/// Check only known package managers in the same PATH used by the installer.
#[tauri::command]
pub async fn get_install_manager_availability(
    methods: Vec<InstallMethod>,
) -> Result<HashMap<String, bool>, String> {
    tokio::task::spawn_blocking(move || install_manager_availability(&methods, true))
        .await
        .map_err(|error| error.to_string())
}

fn install_manager_availability(methods: &[InstallMethod], passive: bool) -> HashMap<String, bool> {
    let managers = [
        ("npm", "npm"),
        ("pnpm", "pnpm"),
        ("yarn", "yarn"),
        ("bun", "bun"),
        ("node", "node"),
        ("curl", "curl"),
        ("homebrew", "brew"),
    ];
    // 打开安装弹窗与执行安装前都强制重捕，避免刚在终端装好的 Node / 包管理器被旧快照遮住。
    let env = refresh_host_env_snapshot();
    #[cfg(not(target_os = "windows"))]
    let path = env.merged_path.to_string_lossy().into_owned();
    #[cfg(target_os = "windows")]
    let path = env.effective_path.clone();
    #[cfg(not(target_os = "windows"))]
    let vars = env
        .login_shell
        .as_ref()
        .map_or(&[][..], |env| env.vars.as_slice());
    #[cfg(target_os = "windows")]
    let vars = &[][..];
    let mut result: HashMap<String, bool> = managers
        .into_iter()
        .map(|(key, executable)| {
            #[cfg(not(target_os = "windows"))]
            let available = find_launchable_in_path(executable, &env.merged_path).is_some();
            #[cfg(target_os = "windows")]
            let available = windows_find_path_default_in(
                executable,
                &env.effective_path,
                env.pathext.as_deref(),
            )
            .is_some();
            let available = available
                && (key != "yarn"
                    || !methods.contains(&InstallMethod::Yarn)
                    || manager_query(&path, vars, "yarn", passive)
                        .map_or(passive, |version| is_yarn_classic(&version)));
            let available = available
                && (key != "pnpm"
                    || !methods.iter().any(|method| {
                        matches!(method, InstallMethod::Pnpm | InstallMethod::PnpmBuild)
                    })
                    || manager_query(&path, vars, "pnpm", passive)
                        .map_or(passive, |output| Path::new(output.trim()).is_absolute()));
            (key.to_owned(), available)
        })
        .collect();
    if methods
        .iter()
        .any(|method| matches!(method, InstallMethod::NpmLegacy | InstallMethod::NpmModern))
    {
        let modern = if result.get("npm") == Some(&true) && result.get("node") == Some(&true) {
            manager_query(&path, vars, "npm", passive)
                .and_then(|version| npm_supports_script_allowlist(&version))
        } else {
            None
        };
        result.insert("npm-legacy".into(), modern == Some(false));
        result.insert("npm-modern".into(), modern == Some(true));
    }
    if methods.contains(&InstallMethod::PnpmBuild) {
        let available = result.get("pnpm") == Some(&true)
            && manager_query(&path, vars, "pnpm-version", passive)
                .map_or(passive, |version| pnpm_supports_allow_build(&version));
        result.insert("pnpm-build".into(), available);
    }
    if methods.contains(&InstallMethod::Powershell) {
        #[cfg(target_os = "windows")]
        let available = resolve_windows_powershell().is_some();
        #[cfg(not(target_os = "windows"))]
        let available = false;
        result.insert("powershell".into(), available);
    }
    if methods.contains(&InstallMethod::Cmd) {
        #[cfg(target_os = "windows")]
        let available = windows_cmd_exe().is_file() && resolve_windows_curl().is_some();
        #[cfg(not(target_os = "windows"))]
        let available = false;
        result.insert("cmd".into(), available);
    }
    result
}

fn manager_query(
    path: &str,
    vars: &[(String, String)],
    manager: &'static str,
    passive: bool,
) -> Option<String> {
    let (executable, args): (&str, &[&str]) = match manager {
        "npm" => ("npm", &["--version"]),
        "yarn" => ("yarn", &["--version"]),
        "pnpm" => ("pnpm", &["bin", "-g"]),
        "pnpm-version" => ("pnpm", &["--version"]),
        "npm-prefix" => ("npm", &["prefix", "-g"]),
        "bun-bin" => ("bun", &["pm", "bin", "-g"]),
        "yarn-bin" => ("yarn", &["global", "bin"]),
        "yarn-dir" => ("yarn", &["global", "dir"]),
        _ => return None,
    };
    use std::process::Stdio;
    #[cfg(not(target_os = "windows"))]
    let mut command = std::process::Command::new(executable);
    #[cfg(not(target_os = "windows"))]
    command.args(args);
    #[cfg(target_os = "windows")]
    let query_script_dir = tempfile::Builder::new()
        .prefix("cc_switch_manager_")
        .tempdir()
        .ok()?;
    #[cfg(target_os = "windows")]
    let mut command = {
        let resolved = resolve_path_default_entry(
            executable,
            CommandDeadline::from_timeout(Some(std::time::Duration::from_secs(5))),
        )
        .ok()
        .flatten()?;
        let batch = query_script_dir.path().join("query.bat");
        let invocation = format!("{executable} {}", args.join(" "));
        std::fs::write(
            &batch,
            windows_manager_batch(&invocation, executable, &resolved.launcher).ok()?,
        )
        .ok()?;
        windows_lifecycle_command(&batch, path)
    };
    #[cfg(not(target_os = "windows"))]
    // Even read-only global queries may load project-local package-manager
    // plugins (for example .pnpmfile.cjs). Never inherit the launch project.
    command.current_dir(crate::config::get_home_dir());
    command
        .env("PATH", path)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(not(target_os = "windows"))]
    {
        apply_login_shell_vars(&mut command, vars);
        isolate_child_process_group(&mut command);
    }
    #[cfg(target_os = "windows")]
    let _ = vars;
    if passive {
        command.env("COREPACK_ENABLE_NETWORK", "0");
    }
    let child = command.spawn().ok()?;
    wait_child_output(
        child,
        CommandDeadline::from_timeout(Some(std::time::Duration::from_secs(5))),
    )
    .ok()
    .filter(|output| output.status.success())
    .map(|output| decode_command_output(&output.stdout))
}

const MANAGER_BIN_CACHE_TTL: std::time::Duration = std::time::Duration::from_secs(5 * 60);
/// 已安装的包管理器在冷启动时若偶发查询超时，仅做短 TTL 负缓存，避免 5 分钟内漏扫自定义全局目录。
const MANAGER_BIN_FAILURE_TTL: std::time::Duration = std::time::Duration::from_secs(30);

struct ManagerBinEntry {
    started: std::time::Instant,
    published: std::time::Instant,
    ttl: std::time::Duration,
    path: Option<PathBuf>,
}
type ManagerBinCache = HashMap<&'static str, ManagerBinEntry>;
static MANAGER_BIN_CACHE: LazyLock<std::sync::Mutex<ManagerBinCache>> =
    LazyLock::new(|| std::sync::Mutex::new(HashMap::new()));
static MANAGER_BIN_REFRESH_LOCK: LazyLock<std::sync::Mutex<()>> =
    LazyLock::new(|| std::sync::Mutex::new(()));

pub(super) fn invalidate_manager_bin_cache() {
    if let Ok(mut cache) = MANAGER_BIN_CACHE.lock() {
        // 只标过期、保留旧路径：批量更新排队中的下一个工具会在回填前再次枚举安装，
        // 兜底扫描也直接读这份缓存，清空会让自定义 prefix 安装短暂失联。
        for entry in cache.values_mut() {
            entry.ttl = std::time::Duration::ZERO;
        }
    }
}

fn manager_bin_queries(method: Option<InstallMethod>) -> &'static [&'static str] {
    match method {
        Some(InstallMethod::Npm | InstallMethod::NpmLegacy | InstallMethod::NpmModern) => {
            &["npm-prefix"]
        }
        Some(InstallMethod::Pnpm | InstallMethod::PnpmBuild) => &["pnpm"],
        Some(InstallMethod::Yarn) => &["yarn-bin", "yarn-dir"],
        Some(InstallMethod::Bun) => &["bun-bin"],
        Some(_) => &[],
        None => &["npm-prefix", "pnpm", "yarn-bin", "yarn-dir", "bun-bin"],
    }
}

pub(super) fn manager_bin_paths() -> Vec<PathBuf> {
    MANAGER_BIN_CACHE
        .lock()
        .ok()
        .map(|cache| {
            manager_bin_queries(None)
                .iter()
                .filter_map(|query| {
                    cache
                        .get(query)
                        .and_then(|entry| entry.path.clone())
                        .map(|path| {
                            if *query == "yarn-dir" {
                                path.join("node_modules/.bin")
                            } else {
                                path
                            }
                        })
                })
                .collect()
        })
        .unwrap_or_default()
}

pub(super) fn configured_yarn_global_dir() -> Option<PathBuf> {
    let _guard = MANAGER_BIN_REFRESH_LOCK.lock().ok()?;
    let fresh = MANAGER_BIN_CACHE
        .lock()
        .ok()?
        .get("yarn-dir")
        .is_some_and(|entry| entry.published.elapsed() < entry.ttl);
    if !fresh {
        refresh_manager_bins_locked(Some(InstallMethod::Yarn));
    }
    MANAGER_BIN_CACHE.lock().ok()?.get("yarn-dir")?.path.clone()
}

fn refresh_manager_bins(method: Option<InstallMethod>) {
    let Ok(_guard) = MANAGER_BIN_REFRESH_LOCK.lock() else {
        return;
    };
    refresh_manager_bins_locked(method);
}

fn refresh_manager_bins_locked(method: Option<InstallMethod>) {
    let queries = manager_bin_queries(method);
    let queries: Vec<_> = if method.is_none() {
        let Ok(cache) = MANAGER_BIN_CACHE.lock() else {
            return;
        };
        queries
            .iter()
            .copied()
            .filter(|query| {
                cache
                    .get(query)
                    .is_none_or(|entry| entry.published.elapsed() >= entry.ttl)
            })
            .collect()
    } else {
        queries.to_vec()
    };
    if queries.is_empty() {
        return;
    }
    let checked = std::time::Instant::now();
    let discovery = discover_manager_bins(&queries);
    if let Ok(mut cache) = MANAGER_BIN_CACHE.lock() {
        // 在写锁内复核代数，防止失效前的在途查询在缓存失效后回填旧目录。
        if host_env_generation() != discovery.observed_gen {
            return;
        }
        for item in discovery.entries {
            let query = item.query;
            if cache
                .get(query)
                .is_none_or(|entry| entry.started <= checked)
            {
                let path = item
                    .path
                    .or_else(|| cache.get(query).and_then(|entry| entry.path.clone()));
                let ttl = if item.transient_failure && path.is_none() {
                    MANAGER_BIN_FAILURE_TTL
                } else {
                    MANAGER_BIN_CACHE_TTL
                };
                cache.insert(
                    query,
                    ManagerBinEntry {
                        started: checked,
                        published: std::time::Instant::now(),
                        ttl,
                        path,
                    },
                );
            }
        }
    }
}

fn manager_executable_for_query(query: &str) -> Option<&'static str> {
    match query {
        "npm-prefix" => Some("npm"),
        "pnpm" => Some("pnpm"),
        "yarn-bin" | "yarn-dir" => Some("yarn"),
        "bun-bin" => Some("bun"),
        _ => None,
    }
}

fn process_env_var(name: &str) -> Option<String> {
    let value = std::env::var_os(name)?;
    let s = value.to_string_lossy();
    let trimmed = s.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_string())
}

fn login_env_var(vars: &[(String, String)], name: &str) -> Option<String> {
    vars.iter()
        .find(|(k, _)| k == name)
        .map(|(_, v)| v.trim().to_string())
        .filter(|v| !v.is_empty())
}

fn manager_env_var(vars: &[(String, String)], name: &str) -> Option<String> {
    process_env_var(name).or_else(|| login_env_var(vars, name))
}

/// 优先从进程环境或登录 shell 快照环境变量解析包管理器全局目录，避免为已有显式配置的
/// 管理器（如 `PNPM_HOME`、`BUN_INSTALL`、`npm_config_prefix`、`YARN_GLOBAL_FOLDER`）
/// 再起子进程查询。
fn manager_dir_from_env(query: &str, vars: &[(String, String)]) -> Option<PathBuf> {
    let dir = match query {
        "pnpm" => manager_env_var(vars, "PNPM_HOME").map(PathBuf::from),
        "bun-bin" => {
            manager_env_var(vars, "BUN_INSTALL").map(|root| PathBuf::from(root).join("bin"))
        }
        // npm 对 npm_config_* 大小写不敏感：先完整检查进程环境的两种写法，
        // 避免会话显式覆盖的 NPM_CONFIG_PREFIX 被登录 shell 的 npm_config_prefix 倒置覆盖。
        "npm-prefix" => process_env_var("npm_config_prefix")
            .or_else(|| process_env_var("NPM_CONFIG_PREFIX"))
            .or_else(|| login_env_var(vars, "npm_config_prefix"))
            .or_else(|| login_env_var(vars, "NPM_CONFIG_PREFIX"))
            .map(|prefix| {
                #[cfg(not(target_os = "windows"))]
                {
                    PathBuf::from(prefix).join("bin")
                }
                #[cfg(target_os = "windows")]
                {
                    PathBuf::from(prefix)
                }
            }),
        "yarn-dir" => manager_env_var(vars, "YARN_GLOBAL_FOLDER").map(PathBuf::from),
        _ => None,
    }?;
    (dir.is_absolute() && dir.is_dir()).then_some(dir)
}

struct DiscoveredManagerBin {
    query: &'static str,
    path: Option<PathBuf>,
    transient_failure: bool,
}

struct ManagerBinDiscovery {
    observed_gen: u64,
    entries: Vec<DiscoveredManagerBin>,
}

fn discover_manager_bins(queries: &[&'static str]) -> ManagerBinDiscovery {
    let env = host_env_snapshot();
    let observed_gen = env.generation;
    #[cfg(not(target_os = "windows"))]
    let path = env.merged_path.to_string_lossy().into_owned();
    #[cfg(target_os = "windows")]
    let path = env.effective_path.clone();
    #[cfg(not(target_os = "windows"))]
    let vars = env
        .login_shell
        .as_ref()
        .map_or(&[][..], |env| env.vars.as_slice());
    #[cfg(target_os = "windows")]
    let vars = &[][..];
    let mut entries = Vec::with_capacity(queries.len());
    let mut runnable_queries = Vec::with_capacity(queries.len());
    for &query in queries {
        if let Some(dir) = manager_dir_from_env(query, vars) {
            entries.push(DiscoveredManagerBin {
                query,
                path: Some(dir),
                transient_failure: false,
            });
            continue;
        }
        let installed = manager_executable_for_query(query).is_some_and(|executable| {
            #[cfg(not(target_os = "windows"))]
            {
                find_launchable_in_path(executable, &env.merged_path).is_some()
            }
            #[cfg(target_os = "windows")]
            {
                windows_find_path_default_in(
                    executable,
                    &env.effective_path,
                    env.pathext.as_deref(),
                )
                .is_some()
            }
        });
        if installed {
            runnable_queries.push(query);
        } else {
            entries.push(DiscoveredManagerBin {
                query,
                path: None,
                transient_failure: false,
            });
        }
    }
    if runnable_queries.is_empty() {
        return ManagerBinDiscovery {
            observed_gen,
            entries,
        };
    }
    let discovered: Vec<_> = std::thread::scope(|scope| {
        let handles: Vec<_> = runnable_queries
            .iter()
            .map(|&query| {
                let path = &path;
                scope.spawn(move || {
                    let directory = manager_query(path, vars, query, true)
                        .map(|output| PathBuf::from(output.trim()))
                        .filter(|directory| directory.is_absolute());
                    #[cfg(not(target_os = "windows"))]
                    let directory = directory.map(|directory| {
                        if query == "npm-prefix" {
                            directory.join("bin")
                        } else {
                            directory
                        }
                    });
                    let transient_failure = directory.is_none();
                    DiscoveredManagerBin {
                        query,
                        path: directory,
                        transient_failure,
                    }
                })
            })
            .collect();
        handles
            .into_iter()
            .filter_map(|handle| handle.join().ok())
            .collect()
    });
    entries.extend(discovered);
    ManagerBinDiscovery {
        observed_gen,
        entries,
    }
}

fn npm_supports_script_allowlist(version: &str) -> Option<bool> {
    let mut parts = version.trim().split('.');
    let major = parts.next()?.parse::<u32>().ok()?;
    let minor = parts.next()?.parse::<u32>().ok()?;
    let _patch = parts.next()?.parse::<u32>().ok()?;
    if parts.next().is_some() {
        return None;
    }
    Some((major, minor) >= (11, 16))
}

fn pnpm_supports_allow_build(version: &str) -> bool {
    let mut parts = version.trim().split('.');
    let parsed = parts
        .next()
        .and_then(|major| major.parse::<u32>().ok())
        .zip(parts.next().and_then(|minor| minor.parse::<u32>().ok()));
    parsed.is_some_and(|version| version >= (10, 4))
}

fn is_yarn_classic(version: &str) -> bool {
    let mut parts = version.trim().split('.');
    parts.next() == Some("1")
        && parts.next().is_some_and(|part| part.parse::<u32>().is_ok())
        && parts.next().is_some_and(|part| part.parse::<u32>().is_ok())
        && parts.next().is_none()
}

// Keep Tauri's optional IPC arguments compatible with existing callers.
#[allow(clippy::too_many_arguments)]
#[tauri::command]
pub async fn run_tool_lifecycle_action(
    app: AppHandle,
    tools: Vec<String>,
    action: String,
    wsl_shell_by_tool: Option<HashMap<String, WslShellPreferenceInput>>,
    uninstall_plan: Option<ToolUninstallPlan>,
    update_plan: Option<ToolUpdatePlan>,
    confirmed_update: Option<String>,
    install_method: Option<InstallMethod>,
) -> Result<(), String> {
    if let Some(method) = install_method {
        if action != "install"
            || tools.len() != 1
            || confirmed_update.is_some()
            || update_plan.is_some()
            || uninstall_plan.is_some()
        {
            return Err("Select one app and one installation method.".into());
        }
        let app_id = if tools[0] == "claude-desktop" {
            "claude-desktop"
        } else {
            normalize_requested_tools(&tools)
                .into_iter()
                .next()
                .ok_or("Unsupported installation target.")?
        };
        if cfg!(all(target_os = "windows", target_arch = "aarch64"))
            && matches!(app_id, "qoder" | "qodercn")
        {
            return Err("Qoder CLI does not support native Windows ARM64.".into());
        }
        let command = app_install_command(app_id, method, std::env::consts::OS)?.to_owned();
        #[cfg(target_os = "windows")]
        if !windows_terminal_method_allowed(
            method,
            crate::settings::get_preferred_terminal().as_deref(),
        ) {
            return Err("This terminal installation method is disabled because it does not match your preferred terminal.".into());
        }
        let requested = vec![app_id];
        let progress = ToolLifecycleProgress::from_app(app, &requested);
        let queued = progress.clone();
        return TOOL_LIFECYCLE
            .run_with_queue_notice(
                requested,
                move || queued.queued(),
                move |_| {
                    progress.running();
                    // Channel-specific installers run on the host, independently of WSL.
                    if app_id != "claude-desktop" {
                        ensure_installation_scan_complete(app_id)?;
                    }
                    let available = install_manager_availability(&[method], false);
                    let manager = match method {
                        InstallMethod::Npm
                        | InstallMethod::NpmLegacy
                        | InstallMethod::NpmModern => "npm",
                        InstallMethod::Pnpm | InstallMethod::PnpmBuild => "pnpm",
                        InstallMethod::Yarn => "yarn",
                        InstallMethod::Bun => "bun",
                        InstallMethod::Curl => "curl",
                        InstallMethod::Homebrew => "homebrew",
                        InstallMethod::Powershell => "powershell",
                        InstallMethod::Cmd => "cmd",
                    };
                    if !available.get(manager).copied().unwrap_or(false) {
                        return Err(if manager == "yarn" {
                            "Yarn Classic (1.x) is required for global installs.".into()
                        } else if manager == "pnpm" {
                            "pnpm global bin directory is unavailable. Run pnpm setup in your terminal and restart CC Switch.".into()
                        } else if manager == "powershell" {
                            "PowerShell is not available.".into()
                        } else if manager == "cmd" {
                            "Command Prompt (CMD) or curl is not available in PATH.".into()
                        } else {
                            format!("{manager} is not available in PATH.")
                        });
                    }
                    if matches!(method, InstallMethod::NpmLegacy | InstallMethod::NpmModern) {
                        let key = if method == InstallMethod::NpmLegacy { "npm-legacy" } else { "npm-modern" };
                        if available.get(key) != Some(&true) {
                            return Err("The selected installation command does not match the detected npm version.".into());
                        }
                    }
                    if manager == "npm" && !available.get("node").copied().unwrap_or(false) {
                        return Err("Node.js is not available in PATH.".into());
                    }
                    if method == InstallMethod::PnpmBuild && available.get("pnpm-build") != Some(&true) {
                        return Err("This installation requires pnpm 10.4 or newer.".into());
                    }
                    #[cfg(target_os = "windows")]
                    let command = match method {
                        InstallMethod::Powershell => {
                            let launcher = resolve_windows_powershell()
                                .ok_or_else(|| "PowerShell is no longer available.".to_string())?;
                            windows_powershell_batch(&command, &launcher)?
                        }
                        InstallMethod::Cmd => {
                            let launcher = resolve_windows_curl()
                                .ok_or_else(|| "curl is no longer available in PATH.".to_string())?;
                            windows_cmd_batch(&command, &launcher)?
                        }
                        _ => {
                            let resolved = resolve_path_default_entry(
                                manager,
                                CommandDeadline::from_timeout(Some(std::time::Duration::from_secs(5))),
                            )?
                            .ok_or_else(|| format!("{manager} is no longer available in PATH."))?;
                            windows_manager_batch(&command, manager, &resolved.launcher)?
                        }
                    };
                    run_tool_lifecycle_silently(&command, "tool_install", &progress)
                },
            )
            .await;
    }
    let requested = normalize_requested_tools(&tools);
    if requested.is_empty() {
        return Err("No supported tools selected".to_string());
    }

    if action == "uninstall" {
        if update_plan.is_some() || confirmed_update.is_some() {
            return Err("Uninstall requires only an uninstall plan.".into());
        }
        let plan = uninstall_plan.ok_or("Preview the uninstall plan before confirming.")?;
        if requested.len() != 1 || requested[0] != plan.tool {
            return Err("The uninstall plan does not match the selected tool.".into());
        }
        let progress = ToolLifecycleProgress::from_app(app, &requested);
        let queued = progress.clone();
        return TOOL_LIFECYCLE
            .run_with_queue_notice(
                requested,
                move || queued.queued(),
                move |tools| {
                    progress.running();
                    for tool in tools {
                        let pref = wsl_shell_by_tool
                            .as_ref()
                            .and_then(|prefs| prefs.get(*tool));
                        let removed_preference = plan
                            .wsl_distro
                            .is_none()
                            .then(|| {
                                let launcher = Path::new(&plan.path);
                                let verified_real = launcher
                                    .canonicalize()
                                    .ok()
                                    .filter(|real| real == Path::new(&plan.real_path));
                                crate::settings::cli_installation_policy(tool)
                                    .0
                                    .filter(|saved| {
                                        crate::settings::matches_cli_installation(
                                            saved,
                                            launcher,
                                            verified_real.as_deref(),
                                        )
                                    })
                            })
                            .flatten();
                        tool_uninstall::uninstall(tool, pref, &plan, &progress)?;
                        if let Some(saved) = removed_preference {
                            if let Err(err) =
                                crate::settings::clear_cli_preference_if_unchanged(tool, &saved)
                            {
                                log::warn!("Could not clear CLI preference for {tool}: {err}");
                            }
                        }
                    }
                    Ok(())
                },
            )
            .await;
    }
    let action = ToolLifecycleAction::from_str(&action)?;
    if let Some(plan) = &update_plan {
        if !matches!(action, ToolLifecycleAction::Update)
            || requested.as_slice() != [plan.tool.as_str()]
        {
            return Err("The update plan does not match the selected tool.".into());
        }
        tool_node_requirement::ensure_selected_update_node(plan).await?;
    } else if matches!(action, ToolLifecycleAction::Update) {
        for tool in &requested {
            tool_node_requirement::ensure_update_node(tool).await?;
        }
    }

    if confirmed_update.is_some()
        && (update_plan.is_some()
            || requested.len() != 1
            || !matches!(action, ToolLifecycleAction::Update))
    {
        return Err("Update confirmation must match one requested update.".into());
    }
    let label = match action {
        ToolLifecycleAction::Install => "tool_install",
        ToolLifecycleAction::Update => "tool_update",
    };

    // 排队结束后再探测安装目标，与执行一起持锁，避免读到另一升级的中间状态。
    let progress = ToolLifecycleProgress::from_app(app, &requested);
    let queued = progress.clone();
    let codex = requested.contains(&"codex");
    let result = TOOL_LIFECYCLE
        .run_with_queue_notice(
            requested,
            move || queued.queued(),
            move |tools| {
                progress.running();
                #[cfg(target_os = "windows")]
                let opencode_wsl =
                    if matches!(action, ToolLifecycleAction::Update) && tools == ["opencode"] {
                        wsl_distro_for_tool("opencode")
                    } else {
                        None
                    };
                #[cfg(target_os = "windows")]
                if let Some(distro) = opencode_wsl {
                    if confirmed_update.is_some() || update_plan.is_some() {
                        return Err(
                            "The installation environment changed. Confirm the update again."
                                .into(),
                        );
                    }
                    let pref = wsl_shell_by_tool
                        .as_ref()
                        .and_then(|prefs| prefs.get("opencode"));
                    let process = tool_uninstall::wsl_opencode_update_process(&distro, pref)?;
                    let output = tool_lifecycle_progress::run_with_progress(process, &progress)
                        .map_err(|e| format!("Cannot start the OpenCode WSL update: {e}"))?;
                    return finish_lifecycle_output(&output);
                }
                let command_line = if let Some(plan) = update_plan.as_ref() {
                    checked_tool_update_command(tools[0], plan)?
                } else {
                    build_tool_lifecycle_command(
                        tools,
                        action,
                        wsl_shell_by_tool.as_ref(),
                        confirmed_update.as_deref(),
                    )?
                };
                #[cfg(target_os = "windows")]
                if let Some(plan) = update_plan
                    .as_ref()
                    .filter(|plan| plan.tool == "agy" && plan.source == "powershell")
                {
                    // Upstream `agy update` aborts the 300+ MB download after a fixed
                    // ten-minute deadline; download the official binary ourselves instead.
                    // checked_tool_update_command has just revalidated the exact copy.
                    let curl = resolve_windows_curl()
                        .ok_or("curl.exe is required to update Antigravity CLI.")?;
                    let script = agy_update_windows_script(Path::new(&plan.path), &curl)
                        .ok_or("Unsupported Windows architecture for Antigravity CLI updates.")?;
                    return run_tool_lifecycle_powershell(&script, &progress);
                }
                #[cfg(target_os = "windows")]
                if let Some(plan) = update_plan
                    .as_ref()
                    .filter(|plan| plan.tool == "omp" && plan.source == "curl")
                {
                    // checked_tool_update_command has just revalidated the exact copy.
                    // Direct argv avoids cmd's 8191-character limit and path expansion.
                    let process = omp_native_update_process(
                        Path::new(&plan.path),
                        &crate::config::get_home_dir(),
                        &effective_path_os().unwrap_or_default(),
                    )
                    .ok_or("Cannot construct the selected Oh My Pi update process.")?;
                    let output = tool_lifecycle_progress::run_with_progress(process, &progress)
                        .map_err(|error| format!("Cannot start the Oh My Pi update: {error}"))?;
                    return finish_lifecycle_output(&output);
                }
                run_tool_lifecycle_silently(&command_line, label, &progress)
            },
        )
        .await;
    if codex && result.is_ok() {
        // 模型目录里的 GPT 行按 Codex 自带的列表写：升级后重读一次。
        crate::services::provider::codex_official_models::recheck_bundled();
    }
    result
}

/// 静默执行工具安装/更新脚本：直接捕获子进程输出并阻塞到命令真正结束，
/// 不再弹出可见终端窗口（与 `launch_terminal_running` 的"开窗即返回"形成对比，
/// 后者仍保留给 provider 切换等需要交互式终端的场景）。
/// 失败时回传 stderr/stdout 末尾若干行，供前端 toast 提示。
/// 不开终端窗口，但每行输出会经 `progress` 推给界面显示。
#[cfg(not(target_os = "windows"))]
fn run_tool_lifecycle_silently(
    command_line: &str,
    _label: &str,
    progress: &ToolLifecycleProgress,
) -> Result<(), String> {
    use std::process::Command;
    // command_line 是 bash 风格脚本（含 `set -e` 与多行命令）；强制用 bash 执行，
    // 避免用户默认 shell 为 fish/zsh 时 `set -e` 等语义不一致。
    let mut cmd = Command::new("bash");
    cmd.arg("-c")
        .arg(command_line)
        // Install/update is a user-global operation. Do not load project-local
        // Yarn delegation or package-manager configuration from an inherited CWD.
        .current_dir(crate::config::get_home_dir());
    // GUI 启动时，安装脚本的 node/npm 子进程也需要登录 shell 的 PATH 和 Vite+ 目录。
    let env = host_env_snapshot();
    if let Some(login_env) = env.login_shell.as_ref() {
        cmd.env("PATH", &env.merged_path);
        apply_login_shell_vars(&mut cmd, &login_env.vars);
    }
    // npm / 官方安装脚本只认 HTTPS_PROXY 这类变量，不读设置里的全局代理。
    crate::services::claude_account::login::apply_global_proxy_env(&mut cmd);
    let output = tool_lifecycle_progress::run_with_progress(cmd, progress)
        .map_err(|e| format!("启动安装进程失败: {e}"))?;
    finish_lifecycle_output(&output)
}

#[cfg(any(target_os = "windows", test))]
fn normalize_windows_proxy_url(raw: &str, cc_switch_port: u16) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let with_scheme = if trimmed.contains("://") {
        trimmed.to_string()
    } else {
        format!("http://{trimmed}")
    };
    let parsed = url::Url::parse(&with_scheme).ok()?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return None;
    }
    let host = parsed.host_str()?;
    let is_loopback = matches!(
        host.to_ascii_lowercase().as_str(),
        "localhost" | "127.0.0.1" | "::1" | "[::1]"
    );
    if is_loopback && parsed.port() == Some(cc_switch_port) {
        return None;
    }
    Some(with_scheme)
}

#[cfg(any(target_os = "windows", test))]
fn parse_windows_system_proxy(
    proxy_server: &str,
    cc_switch_port: u16,
) -> (Option<String>, Option<String>) {
    let trimmed = proxy_server.trim();
    if trimmed.is_empty() {
        return (None, None);
    }
    if !trimmed.contains('=') {
        let single = normalize_windows_proxy_url(trimmed, cc_switch_port);
        return (single.clone(), single);
    }
    let mut http_proxy = None;
    let mut https_proxy = None;
    for entry in trimmed.split(';') {
        let Some((scheme, value)) = entry.trim().split_once('=') else {
            continue;
        };
        match scheme.trim().to_ascii_lowercase().as_str() {
            "http" => {
                http_proxy = normalize_windows_proxy_url(value, cc_switch_port);
            }
            "https" => {
                https_proxy = normalize_windows_proxy_url(value, cc_switch_port);
            }
            _ => {}
        }
    }
    if https_proxy.is_none() {
        https_proxy = http_proxy.clone();
    }
    (http_proxy, https_proxy)
}

#[cfg(any(target_os = "windows", test))]
fn windows_proxy_override_to_no_proxy(override_str: Option<&str>) -> String {
    let mut entries = Vec::new();
    let mut push_unique = |item: &str| {
        if !item.is_empty() && !entries.iter().any(|existing| existing == item) {
            entries.push(item.to_string());
        }
    };
    if let Some(raw) = override_str {
        for part in raw.split(';') {
            let item = part.trim();
            if item.is_empty() {
                continue;
            }
            if item.eq_ignore_ascii_case("<local>") {
                push_unique("localhost");
                push_unique("127.0.0.1");
                push_unique("::1");
            } else {
                push_unique(item);
            }
        }
    }
    if entries.is_empty() {
        return "localhost,127.0.0.1,::1".to_string();
    }
    entries.join(",")
}

#[cfg(any(target_os = "windows", test))]
fn find_git_bash_in_path(path_env: &str) -> Option<PathBuf> {
    for dir in std::env::split_paths(path_env) {
        if !dir.join("git.exe").is_file() {
            continue;
        }
        let mut roots = vec![dir.clone()];
        if let Some(parent) = dir.parent() {
            roots.push(parent.to_path_buf());
            if let Some(grandparent) = parent.parent() {
                roots.push(grandparent.to_path_buf());
            }
        }
        for root in roots {
            for candidate in [
                root.join("bin").join("bash.exe"),
                root.join("usr").join("bin").join("bash.exe"),
            ] {
                if candidate.is_file() {
                    return Some(candidate);
                }
            }
        }
    }
    None
}

#[cfg(target_os = "windows")]
fn apply_windows_system_proxy_env(cmd: &mut std::process::Command) {
    use winreg::enums::HKEY_CURRENT_USER;
    use winreg::RegKey;

    if crate::proxy::http_client::get_current_proxy_url().is_some() {
        return;
    }
    if ["HTTPS_PROXY", "https_proxy", "HTTP_PROXY", "http_proxy"]
        .into_iter()
        .any(|key| std::env::var_os(key).is_some_and(|v| !v.is_empty()))
    {
        return;
    }
    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    let Ok(key) = hkcu.open_subkey(r"Software\Microsoft\Windows\CurrentVersion\Internet Settings")
    else {
        return;
    };
    let enabled: u32 = key.get_value("ProxyEnable").unwrap_or(0);
    if enabled != 1 {
        return;
    }
    let Ok(proxy_server): Result<String, _> = key.get_value("ProxyServer") else {
        return;
    };
    let cc_switch_port = crate::proxy::http_client::get_proxy_port();
    let (http_proxy, https_proxy) = parse_windows_system_proxy(&proxy_server, cc_switch_port);
    if http_proxy.is_none() && https_proxy.is_none() {
        return;
    }
    if let Some(url) = &http_proxy {
        cmd.env("HTTP_PROXY", url);
        cmd.env("http_proxy", url);
    }
    if let Some(url) = &https_proxy {
        cmd.env("HTTPS_PROXY", url);
        cmd.env("https_proxy", url);
    }
    if std::env::var_os("NO_PROXY").is_none_or(|v| v.is_empty())
        && std::env::var_os("no_proxy").is_none_or(|v| v.is_empty())
    {
        let proxy_override: Option<String> = key.get_value("ProxyOverride").ok();
        let no_proxy = windows_proxy_override_to_no_proxy(proxy_override.as_deref());
        cmd.env("NO_PROXY", &no_proxy);
        cmd.env("no_proxy", &no_proxy);
    }
}

#[cfg(any(target_os = "windows", test))]
fn curlrc_sets_revocation_option(contents: &str) -> bool {
    let contents = contents.strip_prefix('\u{feff}').unwrap_or(contents);
    contents.lines().any(|line| {
        let trimmed = line.trim_start();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            return false;
        }
        let token = trimmed.strip_prefix("--").unwrap_or(trimmed);
        let option = token
            .split(|c: char| c.is_ascii_whitespace() || c == '=' || c == ':')
            .next()
            .unwrap_or("");
        matches!(
            option,
            "ssl-revoke-best-effort"
                | "no-ssl-revoke-best-effort"
                | "ssl-no-revoke"
                | "no-ssl-no-revoke"
        )
    })
}

#[cfg(any(target_os = "windows", test))]
fn push_dot_and_underscore_curlrc(candidates: &mut Vec<PathBuf>, dir: &Path) {
    candidates.push(dir.join(".curlrc"));
    candidates.push(dir.join("_curlrc"));
}

#[cfg(any(target_os = "windows", test))]
fn push_unique_dir(dirs: &mut Vec<PathBuf>, dir: PathBuf) {
    if !dirs.iter().any(|existing| existing == &dir) {
        dirs.push(dir);
    }
}

#[cfg(any(target_os = "windows", test))]
fn scoop_shim_target_dir(shim_path: &Path) -> Option<PathBuf> {
    let text = std::fs::read_to_string(shim_path).ok()?;
    let target = scoop_target_path_from_shim_text(&text)?;
    let target_path = Path::new(&target);
    let resolved = if target_path.is_absolute() {
        target_path.to_path_buf()
    } else {
        shim_path.parent()?.join(target_path)
    };
    resolved
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .map(windows_shell_compatible_path)
}

#[cfg(any(target_os = "windows", test))]
fn find_curl_exe_dirs_in_path(path_env: &str) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    for dir in std::env::split_paths(path_env) {
        if !dir.is_absolute() {
            continue;
        }
        let candidate = dir.join("curl.exe");
        if candidate.is_file() {
            // Scoop 的 shim exe 会启动 `.shim` 指向的真身 `curl.exe`，真身读取的是
            // 其自身所在目录的 `.curlrc`/`_curlrc`，因此真身目录必须排在 shim 目录前面。
            if let Some(shim_dir) = scoop_shim_target_dir(&dir.join("curl.shim")) {
                push_unique_dir(&mut dirs, shim_dir);
            }
            push_unique_dir(&mut dirs, dir.clone());
            if let Ok(real) = candidate.canonicalize() {
                if let Some(real_dir) = real.parent() {
                    push_unique_dir(&mut dirs, windows_shell_compatible_path(real_dir));
                }
            }
            break;
        }
    }
    dirs
}

/// Match curl's Windows config lookup order (`tool_findfile.c`):
/// `CURL_HOME` (`.curlrc`/`_curlrc`) → `XDG_CONFIG_HOME` (`curlrc`, no dot) →
/// `HOME` → `USERPROFILE` → `APPDATA` → `USERPROFILE\Application Data` →
/// `HOME\.config\curlrc` (when `XDG_CONFIG_HOME` is unset) → `curl.exe` directory.
#[cfg(any(target_os = "windows", test))]
fn build_windows_curlrc_candidates(
    curl_home: Option<&Path>,
    xdg_config_home: Option<&Path>,
    home: Option<&Path>,
    userprofile: Option<&Path>,
    appdata: Option<&Path>,
    curl_exe_dirs: &[PathBuf],
) -> Vec<PathBuf> {
    let mut candidates = Vec::new();
    if let Some(dir) = curl_home {
        push_dot_and_underscore_curlrc(&mut candidates, dir);
    }
    if let Some(dir) = xdg_config_home {
        candidates.push(dir.join("curlrc"));
    }
    if let Some(dir) = home {
        push_dot_and_underscore_curlrc(&mut candidates, dir);
    }
    if let Some(dir) = userprofile {
        push_dot_and_underscore_curlrc(&mut candidates, dir);
    }
    if let Some(dir) = appdata {
        push_dot_and_underscore_curlrc(&mut candidates, dir);
    }
    if let Some(dir) = userprofile {
        push_dot_and_underscore_curlrc(&mut candidates, &dir.join("Application Data"));
    }
    if xdg_config_home.is_none() {
        if let Some(dir) = home {
            candidates.push(dir.join(".config").join("curlrc"));
        }
    }
    for dir in curl_exe_dirs {
        push_dot_and_underscore_curlrc(&mut candidates, dir);
    }
    candidates
}

#[cfg(any(target_os = "windows", test))]
fn find_existing_windows_curlrc(candidates: &[PathBuf]) -> Option<PathBuf> {
    candidates.iter().find(|path| path.is_file()).cloned()
}

/// Build a temporary `CURL_HOME` config enabling `ssl-revoke-best-effort` so Windows
/// `curl.exe` (Schannel) does not fail with `CRYPT_E_REVOCATION_OFFLINE` when CRL/OCSP
/// endpoints are unreachable behind a proxy or firewall. Preserves any existing user
/// curlrc and backs off if the user already configured revocation behavior or if the
/// existing file cannot be read.
#[cfg(any(target_os = "windows", test))]
fn prepare_windows_curl_home(script_dir: &Path, candidates: &[PathBuf]) -> Option<PathBuf> {
    let content = if let Some(existing) = find_existing_windows_curlrc(candidates) {
        let raw = std::fs::read_to_string(&existing).ok()?;
        let raw = raw.strip_prefix('\u{feff}').unwrap_or(&raw);
        if curlrc_sets_revocation_option(raw) {
            return None;
        }
        if raw.is_empty() {
            "ssl-revoke-best-effort\n".to_string()
        } else if raw.ends_with('\n') {
            format!("{raw}ssl-revoke-best-effort\n")
        } else {
            format!("{raw}\nssl-revoke-best-effort\n")
        }
    } else {
        "ssl-revoke-best-effort\n".to_string()
    };

    for name in ["_curlrc", ".curlrc"] {
        std::fs::write(script_dir.join(name), content.as_bytes()).ok()?;
    }
    Some(script_dir.to_path_buf())
}

#[cfg(target_os = "windows")]
fn windows_curlrc_candidates(effective_path: &str) -> Vec<PathBuf> {
    let env_dir = |key: &str| {
        std::env::var_os(key)
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
    };
    let curl_home = env_dir("CURL_HOME");
    let xdg_config_home = env_dir("XDG_CONFIG_HOME");
    let home = env_dir("HOME");
    let userprofile = env_dir("USERPROFILE");
    let appdata = env_dir("APPDATA");
    let mut curl_exe_dirs = find_curl_exe_dirs_in_path(effective_path);
    if curl_exe_dirs.is_empty() {
        let system32 = windows_system32_dir();
        if system32.join("curl.exe").is_file() {
            curl_exe_dirs.push(system32);
        }
    }
    build_windows_curlrc_candidates(
        curl_home.as_deref(),
        xdg_config_home.as_deref(),
        home.as_deref(),
        userprofile.as_deref(),
        appdata.as_deref(),
        &curl_exe_dirs,
    )
}

/// Windows `curl.exe` resolves `CURL_HOME` via ANSI file APIs and fails to open `_curlrc`
/// when `CURL_HOME` contains non-ASCII characters (such as localized user profile names).
/// Convert non-ASCII paths to their 8.3 short path when available.
#[cfg(target_os = "windows")]
fn windows_curl_home_path(path: &Path) -> PathBuf {
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    use windows_sys::Win32::Storage::FileSystem::GetShortPathNameW;

    let compatible = windows_shell_compatible_path(path);
    if compatible.to_string_lossy().is_ascii() {
        return compatible;
    }
    let wide: Vec<u16> = compatible
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let needed = unsafe { GetShortPathNameW(wide.as_ptr(), std::ptr::null_mut(), 0) };
    if needed == 0 {
        return compatible;
    }
    let mut buf = vec![0u16; needed as usize];
    let written = unsafe { GetShortPathNameW(wide.as_ptr(), buf.as_mut_ptr(), needed) };
    if written == 0 || written >= needed {
        return compatible;
    }
    PathBuf::from(std::ffi::OsString::from_wide(&buf[..written as usize]))
}

#[cfg(target_os = "windows")]
fn apply_windows_curl_revocation_env(
    cmd: &mut std::process::Command,
    script_dir: &Path,
    effective_path: &str,
) {
    let resolved_home = windows_curl_home_path(script_dir);
    if !resolved_home.to_string_lossy().is_ascii() {
        return;
    }
    let candidates = windows_curlrc_candidates(effective_path);
    if prepare_windows_curl_home(script_dir, &candidates).is_some() {
        cmd.env("CURL_HOME", resolved_home);
    }
}

#[cfg(target_os = "windows")]
fn apply_windows_git_bash_env(cmd: &mut std::process::Command, effective_path: &str) {
    if std::env::var_os("CLAUDE_CODE_GIT_BASH_PATH").is_some_and(|v| !v.is_empty()) {
        return;
    }
    if let Some(bash_path) = find_git_bash_in_path(effective_path) {
        cmd.env("CLAUDE_CODE_GIT_BASH_PATH", bash_path);
    }
}

/// Windows 静默执行：command_line 是 .bat 内容（chcp 65001 + @echo off + call/wsl 行，CRLF 分隔），
/// 写临时 .bat 后用 `cmd /C` 执行，`CREATE_NO_WINDOW` 抑制 console 窗口。
#[cfg(target_os = "windows")]
fn run_tool_lifecycle_silently(
    command_line: &str,
    label: &str,
    progress: &ToolLifecycleProgress,
) -> Result<(), String> {
    // 每次调用使用独立目录，避免同进程并发升级时覆盖或删除另一工具的脚本。
    let script_dir = tempfile::Builder::new()
        .prefix("cc_switch_lifecycle_")
        .tempdir()
        .map_err(|e| format!("创建批处理目录失败: {e}"))?;
    let bat_file = script_dir.path().join(format!("{label}.bat"));
    std::fs::write(&bat_file, command_line).map_err(|e| format!("写入批处理文件失败: {e}"))?;

    let effective_path = effective_path_string();
    let mut command = windows_lifecycle_command(&bat_file, &effective_path);
    // npm / 官方安装脚本只认 HTTPS_PROXY 这类变量，不读设置里的全局代理（WSL 里的安装不经这里）。
    crate::services::claude_account::login::apply_global_proxy_env(&mut command);
    apply_windows_system_proxy_env(&mut command);
    apply_windows_git_bash_env(&mut command, &effective_path);
    apply_windows_curl_revocation_env(&mut command, script_dir.path(), &effective_path);
    let output = tool_lifecycle_progress::run_with_progress(command, progress);

    finish_lifecycle_output(&output.map_err(|e| format!("启动安装进程失败: {e}"))?)
}

/// 静默执行一段 PowerShell 脚本：写成带 BOM 的 UTF-16LE `.ps1` 文件后用 `-File` 运行，
/// 避免大段脚本受 cmd.exe 8191 字符命令行长度限制。脚本文件放在自动清理的临时目录里。
#[cfg(target_os = "windows")]
fn run_tool_lifecycle_powershell(
    script: &str,
    progress: &ToolLifecycleProgress,
) -> Result<(), String> {
    let script_dir = tempfile::Builder::new()
        .prefix("cc_switch_lifecycle_")
        .tempdir()
        .map_err(|e| format!("创建脚本目录失败: {e}"))?;
    let ps_file = script_dir.path().join("tool_update.ps1");
    let mut bytes = Vec::with_capacity(2 + script.len() * 2);
    bytes.extend_from_slice(&[0xFF, 0xFE]);
    for unit in script.encode_utf16() {
        bytes.extend_from_slice(&unit.to_le_bytes());
    }
    std::fs::write(&ps_file, bytes).map_err(|e| format!("写入脚本文件失败: {e}"))?;

    let effective_path = effective_path_string();
    let powershell = resolve_windows_powershell().ok_or("PowerShell is not available.")?;
    let mut command = std::process::Command::new(powershell);
    command
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-ExecutionPolicy",
            "Bypass",
            "-File",
        ])
        .arg(windows_shell_compatible_path(&ps_file))
        .env("PATH", &effective_path)
        .env("NoDefaultCurrentDirectoryInExePath", "1")
        .current_dir(script_dir.path())
        .creation_flags(CREATE_NO_WINDOW);
    crate::services::claude_account::login::apply_global_proxy_env(&mut command);
    apply_windows_system_proxy_env(&mut command);
    apply_windows_curl_revocation_env(&mut command, script_dir.path(), &effective_path);
    let output = tool_lifecycle_progress::run_with_progress(command, progress);

    finish_lifecycle_output(&output.map_err(|e| format!("启动升级进程失败: {e}"))?)
}

#[cfg(target_os = "windows")]
fn windows_lifecycle_command(bat_file: &Path, effective_path: &str) -> std::process::Command {
    let system_dir = PathBuf::from(
        std::env::var_os("SystemRoot").unwrap_or_else(|| std::ffi::OsString::from(r"C:\Windows")),
    )
    .join("System32");
    let mut command = std::process::Command::new(system_dir.join("cmd.exe"));
    command
        // 用户目录含空格加括号、`&`、`^` 等字符时（%TEMP% 随之带上），`cmd /C "<路径>"`
        // 按 `cmd /?` 的引号规则会剥掉首尾引号，把路径在空格处切开，报
        // "'C:\Users\<名字前半>' 不是内部或外部命令"（#10067）。`/S` 固定只剥最外层一对，
        // 内层引号原样保留；路径经子进程环境变量展开，展开结果不会再被解析 `%`/`^`。
        .args(["/D", "/V:OFF", "/S", "/C"])
        .raw_arg("\"\"%CC_SWITCH_LIFECYCLE_SCRIPT%\"\"")
        .env(
            "CC_SWITCH_LIFECYCLE_SCRIPT",
            windows_shell_compatible_path(bat_file),
        )
        // MSI 自动重启可能丢失用户 PATH（#8171）。执行与探测共用补全后的 PATH，
        // 让裸 npm 兜底及工具内部启动的 node/npm 都能找到；仅设置子进程环境。
        .env("PATH", effective_path)
        .env("NoDefaultCurrentDirectoryInExePath", "1")
        .current_dir(system_dir)
        .creation_flags(CREATE_NO_WINDOW);
    command
}

fn decode_clixml_error_segments(xml: &str, out: &mut Vec<String>) {
    let mut rest = xml;
    while let Some(start) = rest.find("<S S=\"Error\">") {
        let after_open = &rest[start + "<S S=\"Error\">".len()..];
        let Some(end) = after_open.find("</S>") else {
            break;
        };
        let segment = after_open[..end]
            .replace("_x000D__x000A_", "\n")
            .replace("_x000A_", "\n")
            .replace("_x000D_", "\n")
            .replace("&lt;", "<")
            .replace("&gt;", ">")
            .replace("&quot;", "\"")
            .replace("&apos;", "'")
            .replace("&amp;", "&");
        let trimmed = segment.trim_matches(['\r', '\n']);
        if !trimmed.is_empty() {
            out.push(trimmed.to_string());
        }
        rest = &after_open[end + "</S>".len()..];
    }
}

fn push_non_clixml_lines(plain: &str, out: &mut Vec<String>) {
    for line in plain.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed == "#< CLIXML" {
            continue;
        }
        out.push(line.trim_end_matches('\r').to_string());
    }
}

/// Windows PowerShell 5.1 writes `#< CLIXML` and `<Objs ...>...</Objs>` envelopes to piped
/// stderr whenever `-EncodedCommand` runs. Native child processes (such as `curl.exe`) and
/// `[Console]::Error.WriteLine` still write plain text outside those `<Objs>` envelopes.
/// Strip the CLIXML markers and progress/information/warning envelopes while preserving both
/// plain-text stderr lines and `<S S="Error">` records; return `Some("")` if stderr contained
/// only CLIXML noise so `finish_lifecycle_output` can fall back to stdout.
fn clean_powershell_clixml(raw: &str) -> Option<String> {
    if !raw.contains("#< CLIXML") {
        return None;
    }
    let mut parts = Vec::new();
    let mut rest = raw;
    while let Some(start) = rest.find("<Objs ") {
        push_non_clixml_lines(&rest[..start], &mut parts);
        let xml_rest = &rest[start..];
        if let Some(end) = xml_rest.find("</Objs>") {
            let block = &xml_rest[..end + "</Objs>".len()];
            decode_clixml_error_segments(block, &mut parts);
            rest = &xml_rest[end + "</Objs>".len()..];
        } else {
            decode_clixml_error_segments(xml_rest, &mut parts);
            rest = "";
            break;
        }
    }
    push_non_clixml_lines(rest, &mut parts);
    Some(parts.join("\n").trim().to_string())
}

fn is_generic_installer_failure(stderr: &str) -> bool {
    let trimmed = stderr.trim();
    trimmed.lines().count() == 1
        && trimmed
            .to_ascii_lowercase()
            .starts_with("installation failed")
}

/// 把子进程退出结果转成 `Result`：成功返回 `Ok`；失败提取 stderr（空则回退 stdout）
/// 的末尾若干行作为错误详情，避免把整段安装日志塞进 toast。
fn finish_lifecycle_output(output: &std::process::Output) -> Result<(), String> {
    if output.status.success() {
        return Ok(());
    }
    let stderr = collapse_progress_updates(&decode_command_output(&output.stderr));
    let stdout = collapse_progress_updates(&decode_command_output(&output.stdout));
    let cleaned_stderr = clean_powershell_clixml(&stderr);
    let stderr_text = cleaned_stderr.as_deref().unwrap_or(stderr.as_str()).trim();
    let stdout_text = stdout.trim();
    let combined;
    let raw = if stderr_text.is_empty() {
        stdout_text
    } else if is_generic_installer_failure(stderr_text) && !stdout_text.is_empty() {
        combined = format!("{}\n{stderr_text}", last_lines(stdout_text, 6));
        combined.as_str()
    } else {
        stderr_text
    };
    let detail = npm_bin_collision_detail(raw).unwrap_or_else(|| last_lines(raw, 8));
    Err(if detail.is_empty() {
        format!("命令执行失败 (exit code: {:?})", output.status.code())
    } else {
        append_npm_bin_collision_hint(detail, raw)
    })
}

/// npm 全局安装在链接可执行文件时若目标路径已被其他安装方式留下的启动器
/// 占用，会以 EEXIST 失败，原始输出只建议 `--force` 覆盖（#9173）。识别这种
/// bin 路径冲突后在原始输出后追加可执行提示：指出冲突文件、给出安全的
/// 备份改名/改用原安装方式两条路，并明确提醒不要盲目 `--force`。
/// 非此类失败原样返回，不改变既有错误文案。
fn append_npm_bin_collision_hint(detail: String, raw: &str) -> String {
    let Some(path) = npm_bin_collision_path(raw) else {
        return detail;
    };
    format!(
        "{detail}\n\nHint: npm could not create the executable because {path} already exists. \
         If it is a launcher from another installation, back it up or rename it \
         (for example to {path}.bak) and try again, or update the tool with the \
         installation method that created it. Do not use npm --force unless you \
         mean to overwrite the existing file."
    )
}

/// 从 npm 输出里提取 bin 冲突路径：要求同时出现 `EEXIST` 与
/// `File exists: <path>` 行，避免把其他含 EEXIST 字样的失败误判为路径冲突。
fn npm_bin_collision_path(raw: &str) -> Option<&str> {
    if !raw.contains("EEXIST") {
        return None;
    }
    raw.lines().find_map(|line| {
        line.split_once("File exists:")
            .map(|(_, path)| path.trim())
            .filter(|path| !path.is_empty())
    })
}

/// npm 链接可执行文件撞上不归它管的同名文件时以 EEXIST 退出（#9173）。关键的两行
/// 可能被尾部的 `--force` 建议、更新通知和日志路径挤出最后 8 行，这里单独保留，
/// 前端据此换成可操作的提示。
fn npm_bin_collision_detail(text: &str) -> Option<String> {
    let code = text.lines().find(|line| line.contains("EEXIST"))?;
    let exists = text.lines().find(|line| line.contains("File exists:"))?;
    Some(format!("{}\n{}", code.trim(), exists.trim()))
}

/// 取文本末尾最多 `n` 行（npm / pip 的关键错误通常出现在输出尾部）。
fn last_lines(text: &str, n: usize) -> String {
    let lines: Vec<&str> = text.lines().collect();
    let start = lines.len().saturating_sub(n);
    lines[start..].join("\n")
}

/// curl `--progress-bar` 等原地刷新输出用 `\r` 覆盖同一行，但 `last_lines` 只按 `\n`
/// 分行；失败时整段进度条会被当成一行塞进错误提示。这里把每行收敛到最后一次 `\r`
/// 之后的内容（保留普通 `\r\n` 行尾语义），原始进度事件已在 `read_lines` 中按 `\r` 上报，
/// 不受影响。
fn collapse_progress_updates(text: &str) -> String {
    text.split('\n')
        .map(|line| {
            let line = line.trim_end_matches('\r');
            line.rsplit('\r').next().unwrap_or(line)
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn version_probe_error(detail: &str) -> String {
    // Node's exception line comes before the stack, so taking the tail often
    // hides the reason the launcher failed.
    if let Some(line) = detail.lines().map(str::trim).find(|line| {
        [
            "Error:",
            "TypeError:",
            "SyntaxError:",
            "ReferenceError:",
            "RangeError:",
        ]
        .iter()
        .any(|prefix| line.starts_with(prefix))
    }) {
        return line.chars().take(400).collect();
    }
    last_lines(detail.trim(), 4)
}

pub(crate) fn decode_command_output(bytes: &[u8]) -> String {
    #[cfg(target_os = "windows")]
    {
        decode_windows_command_output(bytes)
    }

    #[cfg(not(target_os = "windows"))]
    {
        String::from_utf8_lossy(bytes).into_owned()
    }
}

#[cfg(target_os = "windows")]
fn decode_windows_command_output(bytes: &[u8]) -> String {
    if bytes.is_empty() {
        return String::new();
    }

    if let Ok(text) = std::str::from_utf8(bytes) {
        return text.to_string();
    }

    use windows_sys::Win32::Globalization::{GetACP, GetOEMCP, MultiByteToWideChar};

    fn decode_codepage(bytes: &[u8], codepage: u32) -> Option<String> {
        if codepage == 0 {
            return None;
        }

        let input_len = i32::try_from(bytes.len()).ok()?;
        unsafe {
            let wide_len = MultiByteToWideChar(
                codepage,
                0,
                bytes.as_ptr(),
                input_len,
                std::ptr::null_mut(),
                0,
            );
            if wide_len <= 0 {
                return None;
            }

            let mut wide = vec![0u16; wide_len as usize];
            let written = MultiByteToWideChar(
                codepage,
                0,
                bytes.as_ptr(),
                input_len,
                wide.as_mut_ptr(),
                wide_len,
            );
            if written <= 0 {
                return None;
            }

            Some(String::from_utf16_lossy(&wide[..written as usize]))
        }
    }

    let oem_cp = unsafe { GetOEMCP() };
    if let Some(decoded) = decode_codepage(bytes, oem_cp) {
        return decoded;
    }

    let ansi_cp = unsafe { GetACP() };
    if ansi_cp != oem_cp {
        if let Some(decoded) = decode_codepage(bytes, ansi_cp) {
            return decoded;
        }
    }

    String::from_utf8_lossy(bytes).into_owned()
}

/// Windows 双引号包裹基础原语:无条件加引号 + 内部 `"` 转义为 `\"`。
/// `windows_cmd_double_quote_arg`(给 wsl.exe 传 bash 命令字符串用)与
/// `win_quote_path_for_batch`(给锚定路径用)都基于它,避免两份 quoter 各自演化、
/// 未来对同一路径产生不一致引用形态。镜像 POSIX 侧 `shell_single_quote` 与
/// `quote_path_if_spaced` 的"重量基础 + 轻量条件包装"两层结构。
#[cfg(any(target_os = "windows", test))]
fn win_double_quote(value: &str) -> String {
    format!("\"{}\"", value.replace('"', "\\\""))
}

#[cfg(target_os = "windows")]
pub(super) fn windows_cmd_double_quote_arg(value: &str) -> String {
    win_double_quote(value)
}

/// WSL 未指定 shell 时依次尝试的 flag：交互式初始化（nvm 等写在 rc 里）优先。
/// 卸载探测（`tool_uninstall`）按同一顺序选 flag，否则两边可能命中不同的安装。
#[cfg(any(target_os = "windows", test))]
const WSL_AUTO_SHELL_FLAGS: [&str; 3] = ["-lic", "-lc", "-c"];

/// WSL 未指定 shell 时的版本检测命令（由外层 `sh -c` 执行）：在 `$SHELL` 里按
/// `WSL_AUTO_SHELL_FLAGS` 依次重试，或只用调用方已校验过的 `flag`。
#[cfg(any(target_os = "windows", test))]
pub(super) fn wsl_auto_shell_command(payload: &str, flag: Option<&str>) -> String {
    let flags = flag.map_or(WSL_AUTO_SHELL_FLAGS.to_vec(), |flag| vec![flag]);
    let last = flags.len() - 1;
    flags
        .iter()
        .enumerate()
        .map(|(i, flag)| {
            // 只有最后一次尝试保留 stderr，供报错展示
            let quiet = if i < last { " 2>/dev/null" } else { "" };
            format!("\"${{SHELL:-sh}}\" {flag} '{payload}'{quiet}")
        })
        .collect::<Vec<_>>()
        .join(" || ")
}

/// 校验 WSL 发行版名称是否合法
/// WSL 发行版名称只允许字母、数字、连字符、下划线和点（如 `Ubuntu-22.04`）
#[cfg(target_os = "windows")]
pub(super) fn is_valid_wsl_distro_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.')
}

/// Validate that the given shell name is one of the allowed shells.
pub(super) fn is_valid_shell(shell: &str) -> bool {
    matches!(
        shell.rsplit('/').next().unwrap_or(shell),
        "sh" | "bash" | "zsh" | "fish" | "dash"
    )
}

/// Validate that the given shell flag is one of the allowed flags.
#[cfg(target_os = "windows")]
fn is_valid_shell_flag(flag: &str) -> bool {
    matches!(flag, "-c" | "-lc" | "-lic")
}

/// Return the default invocation flag for the given shell.
fn default_flag_for_shell(shell: &str) -> &'static str {
    match shell.rsplit('/').next().unwrap_or(shell) {
        "dash" | "sh" => "-c",
        "fish" => "-lc",
        _ => "-lic",
    }
}

/// The "effective PATH" used for CLI detection and lifecycle commands. On Windows
/// the inherited process PATH can be incomplete — most notably after an in-app self-update,
/// where the MSI/WiX-auto-launched process inherits only the machine-level PATH
/// and drops the user-level PATH (see #6061). Any CLI installed in a user-PATH
/// location (winget Claude `%LOCALAPPDATA%\Programs\claude`, the standalone
/// Codex installer `%LOCALAPPDATA%\Programs\OpenAI\Codex\bin`, a custom npm
/// prefix `D:\npm-global`, …) then reads as "not installed".
///
/// Reconstruct the effective PATH by merging the process PATH with the machine
/// and user registry PATH values (`REG_EXPAND_SZ` expanded), so detection sees
/// the same installations a freshly logged-in shell would — regardless of how
/// the current process was launched. Process entries are kept first (a runtime
/// override wins); registry entries fill whatever the process is missing;
/// duplicates are removed.
///
/// See `env_checker::check_system_env` for the same set of registry keys; here
/// referenced variables also fall back to these keys if absent from the process.
///
/// fnm's default Node alias is appended last (see `fnm_default_alias_dir_candidates`),
/// so a Node that only exists in `fnm env` shells is still visible, while every
/// explicit PATH entry keeps precedence.
#[cfg(target_os = "windows")]
pub(super) fn effective_path_string() -> String {
    use winreg::enums::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};
    use winreg::RegKey;

    let process = std::env::var_os("PATH")
        .map(|value| value.to_string_lossy().into_owned())
        .unwrap_or_default();
    let user_env = RegKey::predef(HKEY_CURRENT_USER)
        .open_subkey("Environment")
        .ok();
    let machine_env = RegKey::predef(HKEY_LOCAL_MACHINE)
        .open_subkey("SYSTEM\\CurrentControlSet\\Control\\Session Manager\\Environment")
        .ok();
    let user = user_env
        .as_ref()
        .and_then(|k| k.get_value::<String, &str>("Path").ok())
        .map(|raw| expand_env_chars(&raw))
        .unwrap_or_default();
    let machine = machine_env
        .as_ref()
        .and_then(|k| k.get_value::<String, &str>("Path").ok())
        .map(|raw| expand_env_chars(&raw))
        .unwrap_or_default();
    let fnm_dir = std::env::var_os("FNM_DIR")
        .filter(|value| !value.is_empty() && value.to_str().is_none_or(|s| !s.trim().is_empty()))
        .or_else(|| {
            user_env
                .as_ref()
                .and_then(|k| k.get_value::<String, _>("FNM_DIR").ok())
                .or_else(|| {
                    machine_env
                        .as_ref()
                        .and_then(|k| k.get_value::<String, _>("FNM_DIR").ok())
                })
                .map(|raw| expand_env_chars(&raw))
                .filter(|value| !value.trim().is_empty())
                .map(std::ffi::OsString::from)
        });
    let home = crate::config::get_home_dir();
    let rg_enforced = crate::windows_launch_guard::is_redirection_trust_enforced();
    let fnm = collect_existing_fnm_dirs_with(
        fnm_default_alias_dir_candidates(fnm_dir, &home, dirs::data_dir()),
        rg_enforced,
        |dir| dir.is_dir(),
    );
    let merged = merge_path_segments_win(&[&process, &user, &machine, &fnm]);
    if rg_enforced {
        expand_reparse_path_segments_win(&merged)
    } else {
        merged
    }
}

#[cfg(target_os = "windows")]
fn collect_existing_fnm_dirs_with(
    candidates: Vec<PathBuf>,
    rg_enforced: bool,
    is_dir: impl Fn(&Path) -> bool,
) -> String {
    candidates
        .into_iter()
        .filter(|dir| {
            if rg_enforced {
                resolve_windows_reparse_path(dir)
                    .as_deref()
                    .map_or_else(|| is_dir(dir), &is_dir)
            } else {
                is_dir(dir)
            }
        })
        .map(|dir| dir.to_string_lossy().into_owned())
        .collect::<Vec<_>>()
        .join(";")
}

#[cfg(any(target_os = "windows", test))]
fn normalize_windows_path_segment(raw: &str) -> Option<(String, String)> {
    let mut s = raw.trim();
    if s.len() >= 2 && s.starts_with('"') && s.ends_with('"') {
        s = s[1..s.len() - 1].trim();
    }
    if s.is_empty() {
        return None;
    }

    let has_unc_prefix = s.starts_with(r"\\");
    let rest = if has_unc_prefix {
        s.trim_start_matches('\\')
    } else {
        s
    };
    let mut collapsed = String::with_capacity(s.len());
    if has_unc_prefix {
        collapsed.push_str(r"\\");
    }
    let mut prev_slash = false;
    for ch in rest.chars() {
        if ch == '\\' {
            if !prev_slash {
                collapsed.push('\\');
            }
            prev_slash = true;
        } else {
            collapsed.push(ch);
            prev_slash = false;
        }
    }

    let is_drive_root = collapsed.len() == 3
        && collapsed.as_bytes()[0].is_ascii_alphabetic()
        && collapsed.as_bytes()[1] == b':'
        && collapsed.ends_with('\\');
    let dedup = if is_drive_root || collapsed == r"\\" || collapsed == r"\" {
        collapsed.as_str()
    } else {
        collapsed.trim_end_matches('\\')
    };
    let key = dedup.to_ascii_lowercase();
    Some((collapsed, key))
}

/// Merge several Windows PATH strings (`;`-separated) in order, keeping only
/// the first occurrence of each segment (case-insensitive). Process segments
/// come first to respect runtime overrides, followed by user- and
/// machine-level registry segments.
#[cfg(any(target_os = "windows", test))]
pub(super) fn merge_path_segments_win(parts: &[&str]) -> String {
    let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut merged: Vec<String> = Vec::new();
    for part in parts {
        for seg in part.split(';') {
            let Some((normalized, key)) = normalize_windows_path_segment(seg) else {
                continue;
            };
            if !seen.insert(key) {
                continue;
            }
            merged.push(normalized);
        }
    }
    merged.join(";")
}

/// Resolve Windows directory reparse points (NTFS junctions / symlinks) in
/// each PATH segment and prepend the physical target directory before the
/// original entry.
///
/// Uses component-wise `symlink_metadata` + `read_link` (which opens with
/// `FILE_FLAG_OPEN_REPARSE_POINT` rather than traversing), so resolution still
/// succeeds even when the current process is restricted by RedirectionGuard
/// (`ProcessRedirectionTrustPolicy`, #8891), where `std::fs::canonicalize`
/// fails with `ERROR_UNTRUSTED_MOUNT_POINT`.
#[cfg(target_os = "windows")]
fn expand_reparse_path_segments_win(path_list: &str) -> String {
    expand_reparse_path_segments_win_with(path_list, resolve_windows_reparse_path)
}

#[cfg(target_os = "windows")]
fn expand_reparse_path_segments_win_with(
    path_list: &str,
    resolve: impl Fn(&Path) -> Option<PathBuf>,
) -> String {
    let mut expanded: Vec<String> = Vec::new();
    for seg in path_list.split(';') {
        let Some((s, _)) = normalize_windows_path_segment(seg) else {
            continue;
        };
        if let Some(resolved) = resolve(Path::new(&s)) {
            let resolved_str = resolved.to_string_lossy().into_owned();
            if !resolved_str.is_empty() {
                expanded.push(resolved_str);
            }
        }
        expanded.push(s);
    }
    let refs: Vec<&str> = expanded.iter().map(String::as_str).collect();
    merge_path_segments_win(&refs)
}

#[cfg(target_os = "windows")]
fn resolve_windows_reparse_path(path: &Path) -> Option<PathBuf> {
    use std::os::windows::fs::MetadataExt;
    use std::path::Component;

    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
    const MAX_REPARSE_HOPS: usize = 16;

    let mut current = path.to_path_buf();
    let mut saw_reparse = false;

    for _ in 0..MAX_REPARSE_HOPS {
        let mut rebuilt = PathBuf::new();
        let mut redirected = false;

        let mut components = current.components();
        while let Some(comp) = components.next() {
            match comp {
                Component::Prefix(p) => rebuilt.push(p.as_os_str()),
                Component::RootDir => rebuilt.push(comp.as_os_str()),
                Component::CurDir => {}
                Component::ParentDir => {
                    rebuilt.pop();
                }
                Component::Normal(part) => {
                    rebuilt.push(part);
                    let Ok(meta) = std::fs::symlink_metadata(&rebuilt) else {
                        rebuilt.extend(components);
                        break;
                    };
                    if (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0
                        || meta.file_type().is_symlink()
                    {
                        if let Ok(raw_target) = std::fs::read_link(&rebuilt) {
                            if let Some(target) = normalize_windows_reparse_target(&raw_target) {
                                if target.is_absolute() {
                                    rebuilt = target;
                                } else {
                                    rebuilt.pop();
                                    rebuilt.push(target);
                                }
                                rebuilt.extend(components);
                                redirected = true;
                                saw_reparse = true;
                                break;
                            }
                        }
                    }
                }
            }
        }

        if redirected {
            current = rebuilt;
        } else {
            return (saw_reparse
                && !rebuilt
                    .to_string_lossy()
                    .eq_ignore_ascii_case(&path.to_string_lossy()))
            .then_some(rebuilt);
        }
    }

    (saw_reparse
        && !current
            .to_string_lossy()
            .eq_ignore_ascii_case(&path.to_string_lossy()))
    .then_some(current)
}

/// Convert a canonicalized Windows path back to the form accepted by shell
/// commands. `std::fs::canonicalize` prefixes local paths with `\\?\` (and UNC
/// paths with `\\?\UNC\`), but `cmd.exe` cannot `call` a batch file through
/// those verbatim paths and reports "The system cannot find the path
/// specified." Direct Win32 executable launches accept the prefix; batch
/// scripts do not.
#[cfg(any(target_os = "windows", test))]
fn strip_windows_reparse_prefix(path: &Path) -> std::path::PathBuf {
    let raw = path.to_string_lossy();
    if let Some(unc) = raw
        .strip_prefix(r"\\?\UNC\")
        .or_else(|| raw.strip_prefix(r"\??\UNC\"))
    {
        std::path::PathBuf::from(format!(r"\\{unc}"))
    } else if let Some(local) = raw
        .strip_prefix(r"\\?\")
        .or_else(|| raw.strip_prefix(r"\??\"))
    {
        let bytes = local.as_bytes();
        if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
            std::path::PathBuf::from(local)
        } else {
            path.to_path_buf()
        }
    } else {
        path.to_path_buf()
    }
}

#[cfg(target_os = "windows")]
fn normalize_windows_reparse_target(raw_target: &Path) -> Option<PathBuf> {
    let normalized = strip_windows_reparse_prefix(raw_target);
    let raw = normalized.to_string_lossy();
    if raw.starts_with(r"\\?\") || raw.starts_with(r"\??\") {
        return None;
    }
    Some(normalized)
}

#[cfg(any(target_os = "windows", test))]
pub(crate) fn windows_shell_compatible_path(path: &Path) -> std::path::PathBuf {
    strip_windows_reparse_prefix(path)
}

/// 一次"探测工具安装分布"的结果：枚举到的所有安装 + 各项衍生判定。同时服务两条
/// 路径——诊断展示（`is_conflict`）与升级确认（`needs_confirmation`/`command`/`anchored`）。
/// 字段保持 snake_case（与 `ToolInstallation` 一致），前端按同名读取。
#[derive(Debug, serde::Serialize)]
pub struct ToolInstallationReport {
    tool: String,
    /// 该工具枚举到的所有安装。
    installs: Vec<ToolInstallation>,
    /// 严阈值：≥2 且(版本分歧或运行态混合)。诊断按钮/自动补诊据此展示冲突。
    is_conflict: bool,
    /// 宽阈值：≥2 处。升级确认据此弹窗（升级只动一处，任何多处都该让用户知情）。
    needs_confirmation: bool,
    confirmation_token: Option<String>,
    /// 锚定后将执行的升级命令。执行时重新生成并核对已确认的安装。
    command: String,
    /// 是否成功锚定到某处具体安装。false = 退到裸 fallback 命令（无法确定命令行实际
    /// 命中哪处，或该处无同级 npm）；前端据此给出"默认入口无法确定"的诚实文案。
    anchored: bool,
    /// 默认那处是认不出安装渠道的原生可执行文件（见 `UpdateCommand::Unmanaged`）：
    /// 不会执行升级，此时 `command` 为空；前端跳过该工具并提示用原安装方式升级。
    unmanaged: bool,
    // The manifest version for the same default installation shown in Apps.
    #[serde(skip_serializing_if = "Option::is_none")]
    package_version: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    update_plan: Option<ToolUpdatePlan>,
}

/// 探测各工具的安装分布：枚举所有安装、标记冲突、生成锚定升级命令。只读、无副作用。
/// 诊断按钮、升级前确认、升级后补诊共用此命令，各取所需字段——避免对同一份枚举结果
/// 散落多套下游判定。
#[tauri::command]
pub async fn probe_tool_installations(
    tools: Vec<String>,
    native_only: Option<bool>,
    install_method: Option<InstallMethod>,
    include_latest: Option<bool>,
) -> Result<Vec<ToolInstallationReport>, String> {
    tool_installation_reports(
        tools,
        false,
        native_only.unwrap_or(false),
        install_method,
        include_latest.unwrap_or(false),
    )
    .await
}

async fn tool_installation_reports(
    tools: Vec<String>,
    apps_listing: bool,
    native_only: bool,
    install_method: Option<InstallMethod>,
    pin_updates: bool,
) -> Result<Vec<ToolInstallationReport>, String> {
    let requested = normalize_requested_tools(&tools);
    if requested.is_empty() {
        return Err("No supported tools selected".to_string());
    }
    let mut reports: Vec<ToolInstallationReport> = {
        let _permit = local_probe_semaphore().acquire().await.ok();
        tokio::task::spawn_blocking(move || {
            // 诊断与更新复查也可能在 MANAGER_BIN_CACHE 标记过期后运行；缓存未过期时
            // refresh_manager_bins(None) 会直接返回，过期或缺失后则重新填充自定义全局目录。
            refresh_manager_bins(
                if matches!(
                    install_method,
                    Some(InstallMethod::Curl | InstallMethod::Powershell)
                ) && requested.contains(&"openclaw")
                {
                    Some(InstallMethod::Npm)
                } else {
                    install_method
                },
            );
            let tools = requested.into_iter();
            // The Apps row already has a signed desktop installation.
            // Independent CLI probes remain available via explicit diagnostics.
            #[cfg(target_os = "macos")]
            let tools = tools.filter(|&tool| {
                !(apps_listing
                    && tool == "codex"
                    && crate::codex_config::codex_macos_official_installation().is_some())
            });
            #[cfg(not(target_os = "macos"))]
            let _ = apps_listing;
            #[cfg(not(target_os = "windows"))]
            let _ = native_only;

            tools
                .map(|tool| {
                    // WSL lifecycle actions resolve inside the configured distro. Windows
                    // paths cannot describe that installation or confirm its update plan.
                    #[cfg(target_os = "windows")]
                    let uses_wsl = !native_only && wsl_distro_for_tool(tool).is_some();
                    #[cfg(not(target_os = "windows"))]
                    let uses_wsl = false;
                    let installs = if uses_wsl {
                        Vec::new()
                    } else {
                        enumerate_tool_installations(tool)?
                    };
                    let package_version = default_install(&installs)
                        .filter(|install| !install.runnable)
                        .and_then(|install| {
                            global_node_package_version(
                                tool,
                                Path::new(&install.path),
                                &install.real,
                            )
                        });
                    let update_plan = default_install(&installs)
                        .and_then(|install| plan_selected_tool_update(tool, install));
                    let (update, needs_confirmation) = if uses_wsl {
                        #[cfg(target_os = "windows")]
                        let cmd = wsl_tool_action_shell_command(tool, ToolLifecycleAction::Update)
                            .map_or(UpdateCommand::Unmanaged, |_| {
                                UpdateCommand::Static(String::new())
                            });
                        #[cfg(not(target_os = "windows"))]
                        let cmd = UpdateCommand::Static(String::new());
                        (cmd, false)
                    } else {
                        plan_command_for(tool, &installs)
                    };
                    let (command, anchored, unmanaged) = if let Some(plan) = update_plan.as_ref() {
                        (plan.command.clone(), true, false)
                    } else {
                        match update {
                            UpdateCommand::Anchored(command) => (command, true, false),
                            UpdateCommand::Static(command) => (command, false, false),
                            UpdateCommand::Unmanaged => (String::new(), false, true),
                        }
                    };
                    let is_conflict = is_conflicting(&installs);
                    Ok(ToolInstallationReport {
                        tool: tool.to_string(),
                        confirmation_token: (!unmanaged
                            && (needs_confirmation
                                || (!apps_listing
                                    && !uses_wsl
                                    && default_install(&installs).is_some())))
                        .then(|| update_confirmation_token(tool, &command, &installs)),
                        installs,
                        is_conflict,
                        needs_confirmation,
                        command,
                        anchored,
                        unmanaged,
                        package_version,
                        update_plan,
                    })
                })
                // The Apps page also loads per-tool overviews with partial paths and errors.
                // Keep other tools' details, but fail closed for explicit action previews.
                .filter(|report| !apps_listing || report.is_ok())
                .collect::<Result<Vec<_>, String>>()
        })
        .await
        .map_err(|e| format!("probe task join error: {e}"))??
    };
    if pin_updates {
        let client = crate::proxy::http_client::get();
        for report in &mut reports {
            let Some(plan) = report
                .update_plan
                .as_ref()
                .filter(|p| is_node_package_manager_source(&p.source))
            else {
                continue;
            };
            let Some(install) = report
                .installs
                .iter()
                .find(|i| i.path == plan.path && i.runnable)
            else {
                continue;
            };
            let latest = latest_version_for_installation(
                &client,
                &report.tool,
                Path::new(&install.path),
                &install.real,
                install.version.as_deref(),
            )
            .await;
            report.update_plan = latest
                .as_deref()
                .filter(|v| !tool_version::version_is_prerelease(v))
                .and_then(|target| {
                    plan_selected_tool_update_for_version(&report.tool, install, Some(target))
                });
            if let Some(plan) = &report.update_plan {
                report.command = plan.command.clone();
                report.confirmation_token = Some(update_confirmation_token(
                    &report.tool,
                    &report.command,
                    &report.installs,
                ));
            } else {
                report.command.clear();
                report.unmanaged = true;
                report.confirmation_token = None;
            }
        }
    }
    Ok(reports)
}

/// 「应用」页的安装概览：每个工具装在哪几处、来源和命令行默认那处。只定位、不跑命令，
/// 用来在版本探测回来之前先把工具分进「已安装 / 未安装」。
#[derive(Debug, serde::Serialize)]
pub struct ToolInstallationOverview {
    tool: &'static str,
    installs: Vec<ToolInstallLocation>,
    #[cfg(target_os = "macos")]
    desktop_installed: bool,
    /// 这个工具跑在 WSL 里：本机清单说明不了 WSL 里装没装，前端等版本探测再分组。
    is_wsl: bool,
    /// 扫描不完整（例如路径访问被拒绝）：空清单不能作为未安装的证据。
    error: Option<String>,
}

/// 「应用」页展示路径、来源和多处安装。和升级前的预检是同一份定位，但不对每处安装跑
/// `--version`（那一步留给诊断和升级预检），打开页面不必等每个命令行工具启动一遍。
/// 各工具的定位各要开一个登录 shell / `where`，互不依赖，并发进行。
#[tauri::command]
pub async fn list_tool_installations(
    tools: Vec<String>,
) -> Result<Vec<ToolInstallationOverview>, String> {
    let requested = normalize_requested_tools(&tools);
    // 先预热宿主环境快照与包管理器全局目录（5 分钟 TTL + 环境变量快路径 + 单飞），
    // 既避免 18 个并发任务在冷启动时堆在 HOST_ENV_INIT_LOCK 上，也防止前端按概览过滤
    // get_tool_installation_reports 时漏扫自定义全局目录。
    let _ = tokio::task::spawn_blocking(|| {
        let _ = host_env_snapshot();
        refresh_manager_bins(None);
    })
    .await;
    let tasks = requested.into_iter().map(|tool| {
        tokio::task::spawn_blocking(move || {
            let (installs, error) = list_tool_install_locations(tool);
            ToolInstallationOverview {
                tool,
                installs,
                #[cfg(target_os = "macos")]
                desktop_installed: tool == "codex"
                    && crate::codex_config::codex_macos_official_installation().is_some(),
                is_wsl: tool_runs_in_wsl(tool),
                error,
            }
        })
    });
    futures::future::join_all(tasks)
        .await
        .into_iter()
        .map(|result| result.map_err(|e| format!("installation listing task join error: {e}")))
        .collect()
}

#[tauri::command]
pub async fn get_tool_installation_reports(
    tools: Vec<String>,
) -> Result<Vec<ToolInstallationReport>, String> {
    tool_installation_reports(tools, true, false, None, false).await
}

fn tool_uses_cli_preference(tool: &str) -> bool {
    matches!(
        tool,
        "claude"
            | "codex"
            | "grok"
            | "opencode"
            | "openclaw"
            | "pi"
            | "mcode"
            | "agy"
            | "qoder"
            | "qodercn"
    )
}

fn supports_cli_preference(tool: &str) -> bool {
    let supported = tool_uses_cli_preference(tool);
    #[cfg(target_os = "windows")]
    return supported && wsl_distro_for_tool(tool).is_none();
    #[cfg(not(target_os = "windows"))]
    supported
}

#[derive(Debug, serde::Serialize)]
#[serde(rename_all = "snake_case")]
enum CliSelection {
    Automatic,
    Explicit,
    Bundled,
    Unavailable,
    Disabled,
    Ambiguous,
    Unknown,
}

#[derive(Debug, serde::Serialize)]
pub struct PreferredToolInstallation {
    supported: bool,
    bundled_available: bool,
    path: Option<String>,
    disabled_paths: Vec<String>,
    disabled_real_paths: Vec<PathBuf>,
    selected_path: Option<String>,
    selected_real_path: Option<String>,
    selection: CliSelection,
}

fn preferred_tool_installation(tool: &str) -> PreferredToolInstallation {
    let (path, disabled_paths) = crate::settings::cli_installation_policy(tool);
    let supported = supports_cli_preference(tool);
    let bundled = supported.then(|| verified_bundled_cli(tool)).flatten();
    let bundled_available = bundled.is_some();
    // Explicit bundle preference is macOS-only; runtime fallback also exists on Windows and Linux.
    #[cfg(any(target_os = "windows", target_os = "linux"))]
    let runtime_bundle = supported.then(|| runtime_bundled_cli(tool)).flatten();
    #[cfg(not(any(target_os = "windows", target_os = "linux")))]
    let runtime_bundle = bundled.clone();
    let bundled_real = runtime_bundle
        .as_ref()
        .and_then(|path| path.canonicalize().ok());
    let (selected_path, mut selection) = if supported {
        let deadline = CommandDeadline::from_timeout(Some(INSTALL_PROBE_TIMEOUT));
        match resolve_cli_installation(
            tool,
            deadline,
            path.as_deref(),
            &disabled_paths,
            || runtime_bundle,
            |path| cli_installation_is_runnable(path, deadline),
        ) {
            Ok((selected, selection)) => (Some(selected), selection),
            Err(CliLookupError::Missing | CliLookupError::Unrunnable) => {
                (None, CliSelection::Unavailable)
            }
            Err(CliLookupError::Disabled) => (None, CliSelection::Disabled),
            Err(CliLookupError::Ambiguous) => (None, CliSelection::Ambiguous),
            Err(CliLookupError::Probe(_)) => (None, CliSelection::Unknown),
        }
    } else {
        (None, CliSelection::Unknown)
    };
    let selected_real = selected_path
        .as_ref()
        .and_then(|path| path.canonicalize().ok());
    if matches!(selection, CliSelection::Automatic)
        && bundled_real.is_some()
        && bundled_real == selected_real
    {
        selection = CliSelection::Bundled;
    }
    let selected_real_path = selected_real.map(|path| path.to_string_lossy().into_owned());
    let disabled_real_paths = disabled_paths
        .iter()
        .map(Path::new)
        .filter(|path| path.is_absolute())
        .filter_map(|path| path.canonicalize().ok())
        .collect();
    let selected_path = selected_path.map(|path| path.to_string_lossy().into_owned());
    PreferredToolInstallation {
        supported,
        bundled_available,
        path,
        disabled_paths,
        disabled_real_paths,
        selected_path,
        selected_real_path,
        selection,
    }
}

#[tauri::command]
pub async fn get_preferred_tool_installation(
    tool: String,
) -> Result<PreferredToolInstallation, String> {
    tokio::task::spawn_blocking(move || preferred_tool_installation(&tool))
        .await
        .map_err(|error| error.to_string())
}

#[tauri::command]
pub async fn set_preferred_tool_installation(
    tool: String,
    path: Option<String>,
    enabled: Option<bool>,
) -> Result<PreferredToolInstallation, String> {
    if known_tool(&tool).is_none() {
        return Err("Unsupported tool".into());
    }
    if enabled.is_some() && path.is_none() {
        return Err("Select an installation to change its status.".into());
    }
    tokio::task::spawn_blocking(move || {
        if let Some(path) = &path {
            if !supports_cli_preference(&tool) {
                return Err("This environment does not support a CLI preference.".into());
            }
            let available = if path == BUNDLED_CLI_PREFERENCE {
                enabled.is_none() && verified_bundled_cli(&tool).is_some()
            } else {
                is_discovered_tool_launcher(&tool, Path::new(path))
                    && (enabled.is_some()
                        || enumerate_tool_installations(&tool)?
                            .iter()
                            .any(|entry| entry.path == *path && entry.runnable))
            };
            if !available {
                return Err("The selected CLI is no longer available.".into());
            }
        }
        crate::settings::set_cli_installation_policy(tool.clone(), path, enabled)
            .map_err(|error| error.to_string())?;
        Ok(preferred_tool_installation(&tool))
    })
    .await
    .map_err(|error| error.to_string())?
}

/// Signed official desktop apps own their updates; installation is independent of configuration.
#[derive(serde::Serialize)]
pub struct OfficialDesktopInstallation {
    path: PathBuf,
    version: Option<String>,
}

async fn official_desktop_installation(
    name: &'static str,
    identifier: &'static str,
    team: &'static str,
) -> Option<OfficialDesktopInstallation> {
    #[cfg(target_os = "macos")]
    {
        tokio::task::spawn_blocking(move || {
            let paths = std::iter::once(PathBuf::from("/Applications").join(name))
                .chain(dirs::home_dir().map(|home| home.join("Applications").join(name)));
            let path = paths.filter(|path| path.is_dir()).find(|path| {
                crate::config::macos_has_developer_signature(path, identifier, team)
            })?;
            let version = plist::Value::from_file(path.join("Contents/Info.plist"))
                .ok()
                .and_then(|info| {
                    info.as_dictionary()?
                        .get("CFBundleShortVersionString")?
                        .as_string()
                        .map(str::to_owned)
                });
            Some(OfficialDesktopInstallation { path, version })
        })
        .await
        .ok()
        .flatten()
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (name, identifier, team);
        None
    }
}

#[tauri::command]
pub async fn get_official_claude_desktop_installation() -> Option<OfficialDesktopInstallation> {
    official_desktop_installation("Claude.app", "com.anthropic.claudefordesktop", "Q6L2SF6YDW")
        .await
}

#[tauri::command]
pub async fn get_official_workbuddy_installation(
    edition: crate::workbuddy_config::WorkBuddyEdition,
) -> Option<OfficialDesktopInstallation> {
    for name in edition.mac_app_bundle_names() {
        if let Some(installation) =
            official_desktop_installation(name, edition.mac_bundle_id(), "FN2V63AD2J").await
        {
            return Some(installation);
        }
    }
    None
}

/// 解析并校验本机已安装的 Step Code 可执行文件（排除同名的 Smallstep CLI）。
pub(crate) fn resolve_verified_step_binary() -> Option<PathBuf> {
    tool_discovery::locate_verified_step_binary()
}

/// 这个工具的配置目录是不是指向 WSL（只有 Windows 上会是）。
pub(crate) fn tool_runs_in_wsl(tool: &str) -> bool {
    #[cfg(target_os = "windows")]
    {
        wsl_distro_for_tool(tool).is_some()
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = tool;
        false
    }
}

#[cfg(target_os = "windows")]
pub(super) fn wsl_distro_for_tool(tool: &str) -> Option<String> {
    let override_dir = match known_tool(tool)?.id {
        "qoder" => {
            crate::settings::get_qoder_override_dir(crate::qoder_config::QoderEdition::Global)?
        }
        "qodercn" => {
            crate::settings::get_qoder_override_dir(crate::qoder_config::QoderEdition::Cn)?
        }
        "step" => crate::settings::get_override_dir(&crate::app_config::AppType::StepCode)?,
        id => {
            let app = id.parse::<crate::app_config::AppType>().ok()?;
            crate::settings::get_override_dir(&app)?
        }
    };

    wsl_distro_from_path(&override_dir)
}

/// 从 UNC 路径中提取 WSL 发行版名称
/// 支持 `\\wsl$\Ubuntu\...` 和 `\\wsl.localhost\Ubuntu\...` 两种格式
#[cfg(target_os = "windows")]
fn wsl_distro_from_path(path: &Path) -> Option<String> {
    use std::path::{Component, Prefix};
    let Some(Component::Prefix(prefix)) = path.components().next() else {
        return None;
    };
    match prefix.kind() {
        Prefix::UNC(server, share) | Prefix::VerbatimUNC(server, share) => {
            let server_name = server.to_string_lossy();
            if server_name.eq_ignore_ascii_case("wsl$")
                || server_name.eq_ignore_ascii_case("wsl.localhost")
            {
                let distro = share.to_string_lossy().to_string();
                if !distro.is_empty() {
                    return Some(distro);
                }
            }
            None
        }
        _ => None,
    }
}

#[cfg_attr(windows, allow(dead_code))]
pub(super) fn shell_single_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\"'\"'"))
}

/// 设置窗口主题（Windows/macOS 标题栏颜色）
/// theme: "dark" | "light" | "system"
#[tauri::command]
pub async fn set_window_theme(window: tauri::Window, theme: String) -> Result<(), String> {
    use tauri::Theme;

    let tauri_theme = match theme.as_str() {
        "dark" => Some(Theme::Dark),
        "light" => Some(Theme::Light),
        _ => None, // system default
    };

    window.set_theme(tauri_theme).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    #[test]
    fn dsh_install_command_allows_runtime_dependency_scripts() {
        let command = super::tool_spec("dsh")
            .npm_install_command()
            .expect("dsh should have an npm install command");
        assert!(command.contains("--engine-strict"), "{command}");
        assert!(
            command.contains(
                "--allow-scripts=@deepseek-ai/dsh-subprocess-local,koffi,node-pty,protobufjs"
            ),
            "{command}"
        );
    }

    #[test]
    #[serial_test::serial]
    fn manager_dir_from_env_resolves_existing_absolute_dirs() {
        struct EnvGuard(Vec<(&'static str, Option<std::ffi::OsString>)>);
        impl Drop for EnvGuard {
            fn drop(&mut self) {
                for (name, value) in &self.0 {
                    match value {
                        Some(v) => unsafe { std::env::set_var(name, v) },
                        None => unsafe { std::env::remove_var(name) },
                    }
                }
            }
        }
        let keys = [
            "PNPM_HOME",
            "BUN_INSTALL",
            "npm_config_prefix",
            "NPM_CONFIG_PREFIX",
            "YARN_GLOBAL_FOLDER",
        ];
        let _guard = EnvGuard(
            keys.iter()
                .map(|&name| {
                    let prev = std::env::var_os(name);
                    unsafe { std::env::remove_var(name) };
                    (name, prev)
                })
                .collect(),
        );

        let dir = tempfile::tempdir().unwrap();
        let pnpm = dir.path().join("pnpm");
        let bun = dir.path().join("bun");
        let bun_bin = bun.join("bin");
        let npm_prefix = dir.path().join("npm");
        let npm_bin = npm_prefix.join("bin");
        let yarn = dir.path().join("yarn");
        for path in [&pnpm, &bun_bin, &npm_bin, &yarn] {
            std::fs::create_dir_all(path).unwrap();
        }
        let vars = vec![
            ("PNPM_HOME".to_string(), pnpm.to_string_lossy().into_owned()),
            (
                "BUN_INSTALL".to_string(),
                bun.to_string_lossy().into_owned(),
            ),
            (
                "npm_config_prefix".to_string(),
                npm_prefix.to_string_lossy().into_owned(),
            ),
            (
                "YARN_GLOBAL_FOLDER".to_string(),
                yarn.to_string_lossy().into_owned(),
            ),
        ];
        assert_eq!(manager_dir_from_env("pnpm", &vars), Some(pnpm));
        assert_eq!(manager_dir_from_env("bun-bin", &vars), Some(bun_bin));
        #[cfg(not(target_os = "windows"))]
        assert_eq!(manager_dir_from_env("npm-prefix", &vars), Some(npm_bin));
        #[cfg(target_os = "windows")]
        assert_eq!(
            manager_dir_from_env("npm-prefix", &vars),
            Some(npm_prefix.clone())
        );
        assert_eq!(manager_dir_from_env("yarn-dir", &vars), Some(yarn));
        assert_eq!(manager_dir_from_env("yarn-bin", &vars), None);

        // 进程环境任一大小写写法都应优先于登录 shell 快照中的另一种写法。
        let session_prefix = dir.path().join("session-npm");
        let session_bin = session_prefix.join("bin");
        std::fs::create_dir_all(&session_bin).unwrap();
        #[cfg(not(target_os = "windows"))]
        let expected_session = session_bin;
        #[cfg(target_os = "windows")]
        let expected_session = session_prefix.clone();

        unsafe { std::env::set_var("NPM_CONFIG_PREFIX", &session_prefix) };
        let lower_login_vars = vec![(
            "npm_config_prefix".to_string(),
            npm_prefix.to_string_lossy().into_owned(),
        )];
        assert_eq!(
            manager_dir_from_env("npm-prefix", &lower_login_vars),
            Some(expected_session.clone())
        );

        unsafe {
            std::env::remove_var("NPM_CONFIG_PREFIX");
            std::env::set_var("npm_config_prefix", &session_prefix);
        }
        let upper_login_vars = vec![(
            "NPM_CONFIG_PREFIX".to_string(),
            npm_prefix.to_string_lossy().into_owned(),
        )];
        assert_eq!(
            manager_dir_from_env("npm-prefix", &upper_login_vars),
            Some(expected_session)
        );
    }

    #[cfg(unix)]
    #[test]
    #[serial_test::serial]
    fn manager_metadata_queries_run_outside_the_launch_project() {
        use std::os::unix::fs::PermissionsExt;
        let home = crate::test_support::TestHome::new();
        let bin = home.path().join("bin");
        std::fs::create_dir(&bin).unwrap();
        for manager in ["npm", "pnpm", "yarn", "bun"] {
            let executable = bin.join(manager);
            std::fs::write(&executable, "#!/bin/sh\n/bin/pwd -P\n").unwrap();
            std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let expected = crate::config::get_home_dir().canonicalize().unwrap();
        assert_ne!(
            std::env::current_dir().unwrap().canonicalize().unwrap(),
            expected
        );
        for query in [
            "npm",
            "pnpm",
            "pnpm-version",
            "npm-prefix",
            "bun-bin",
            "yarn",
            "yarn-bin",
            "yarn-dir",
        ] {
            let cwd = manager_query(bin.to_str().unwrap(), &[], query, true).unwrap();
            assert_eq!(std::path::Path::new(cwd.trim()), expected, "{query}");
        }
    }

    #[test]
    fn installer_binding_keeps_arguments_and_rejects_other_managers() {
        assert_eq!(
            bind_install_executable(
                "npm install -g @openai/codex@latest",
                "npm",
                r#""C:\node tools\npm.cmd""#
            )
            .unwrap(),
            r#""C:\node tools\npm.cmd" install -g @openai/codex@latest"#
        );
        assert!(bind_install_executable("npm-extra install x", "npm", "npm.cmd").is_err());
        assert!(bind_install_executable("yarn global add x", "npm", "npm.cmd").is_err());
    }

    #[cfg(unix)]
    #[test]
    fn confirmed_homebrew_update_cannot_change_destination_or_command() {
        let dir = tempfile::tempdir().unwrap();
        let brew = dir.path().join("bin/brew");
        std::fs::create_dir_all(brew.parent().unwrap()).unwrap();
        std::fs::write(&brew, "").unwrap();
        let install = ToolInstallation {
            path: dir.path().join("bin/claude").display().to_string(),
            version: Some("2.1.323".into()),
            runnable: true,
            error: None,
            source: "homebrew".into(),
            is_path_default: false,
            real: dir.path().join("Caskroom/claude-code/2.1.323/claude"),
            exited_with_error: false,
        };
        let plan = plan_selected_tool_update("claude", &install).unwrap();
        assert_eq!(plan.source, "homebrew");
        assert!(plan.command.contains("upgrade --cask 'claude-code'"));
        assert!(
            matching_tool_update_plan("claude", std::slice::from_ref(&install), &plan).is_some()
        );

        let mut altered = plan.clone();
        altered.command.push_str(" && another-command");
        assert!(
            matching_tool_update_plan("claude", std::slice::from_ref(&install), &altered).is_none()
        );
        altered = plan;
        altered.real_path = "/elsewhere/claude".into();
        assert!(matching_tool_update_plan("claude", &[install], &altered).is_none());
    }

    use super::*;

    #[tokio::test]
    async fn preferred_cli_rejects_launchers_outside_discovery() {
        let dir = tempfile::tempdir().unwrap();
        for tool in ["codex", "claude"] {
            assert!(supports_cli_preference(tool));
            let launcher = dir.path().join(tool);
            std::fs::write(&launcher, b"unsupported launcher").unwrap();
            let error = set_preferred_tool_installation(
                tool.into(),
                Some(launcher.to_str().unwrap().into()),
                Some(false),
            )
            .await
            .unwrap_err();
            assert_eq!(error, "The selected CLI is no longer available.");
        }
        for tool in [
            "gemini",
            "hermes",
            "kimi",
            "dsh",
            "omp",
            "copilot",
            "codebuddy",
        ] {
            assert!(!supports_cli_preference(tool), "{tool}");
        }
        let launcher = dir.path().join("dsh");
        std::fs::write(&launcher, b"unsupported launcher").unwrap();
        let error = set_preferred_tool_installation(
            "dsh".into(),
            Some(launcher.to_str().unwrap().into()),
            Some(false),
        )
        .await
        .unwrap_err();
        assert_eq!(error, "This environment does not support a CLI preference.");
    }

    #[test]
    fn npm_channel_version_matches_script_allowlist_support() {
        assert_eq!(npm_supports_script_allowlist("10.9.4"), Some(false));
        assert_eq!(npm_supports_script_allowlist("11.15.0"), Some(false));
        assert_eq!(npm_supports_script_allowlist("11.16.0\n"), Some(true));
        assert_eq!(npm_supports_script_allowlist("12.0.0"), Some(true));
        assert_eq!(npm_supports_script_allowlist("unknown"), None);
    }

    #[test]
    fn yarn_global_installs_require_classic() {
        assert!(is_yarn_classic("1.22.22\n"));
        for version in ["2.0.0", "4.5.1", "unknown", ""] {
            assert!(!is_yarn_classic(version));
        }
    }

    #[test]
    fn direct_install_commands_match_the_selected_app_and_platform() {
        assert_eq!(
            app_install_command("codex", InstallMethod::Homebrew, "macos"),
            Ok("brew install --cask codex")
        );
        assert_eq!(
            app_install_command("opencode", InstallMethod::Homebrew, "linux"),
            Ok("brew install anomalyco/tap/opencode-v2")
        );
        assert!(app_install_command("codex", InstallMethod::Curl, "linux")
            .unwrap()
            .contains("https://chatgpt.com/codex/install.sh"));
        for (app, command) in [
            ("codex", "brew install --cask codex"),
            ("claude", "brew install --cask claude-code"),
        ] {
            assert_eq!(
                app_install_command(app, InstallMethod::Homebrew, "linux"),
                Ok(command)
            );
            assert!(app_install_command(app, InstallMethod::Homebrew, "windows").is_err());
        }
        assert!(app_install_command("codex", InstallMethod::Curl, "windows").is_err());
        assert_eq!(
            app_install_command("grok", InstallMethod::Powershell, "windows"),
            Ok("irm https://grok.com/product/build/install.ps1 | iex")
        );
        for platform in ["macos", "linux"] {
            let cmd = app_install_command("grok", InstallMethod::Curl, platform).unwrap();
            assert!(cmd.contains("https://x.ai/cli/unified/install.sh"), "{cmd}");
            assert!(!cmd.contains("https://x.ai/cli/install.sh"), "{cmd}");
        }
        assert_eq!(
            app_install_command("codebuddy", InstallMethod::Npm, "windows"),
            Ok("npm install -g @tencent-ai/codebuddy-code")
        );
        assert_eq!(
            app_install_command("codebuddy", InstallMethod::Pnpm, "linux"),
            Ok("pnpm add -g @tencent-ai/codebuddy-code")
        );
        assert_eq!(
            app_install_command("claude", InstallMethod::PnpmBuild, "windows"),
            Ok("pnpm add -g --allow-build=@anthropic-ai/claude-code @anthropic-ai/claude-code@latest")
        );
        assert_eq!(
            app_install_command("codex", InstallMethod::Pnpm, "windows"),
            Ok("pnpm add -g @openai/codex@latest")
        );
        assert_eq!(
            app_install_command("codex", InstallMethod::Yarn, "macos"),
            Ok("yarn global add @openai/codex")
        );
        assert_eq!(
            app_install_command("codex", InstallMethod::Bun, "linux"),
            Ok("bun install -g @openai/codex@latest")
        );
        assert_eq!(
            app_install_command("openclaw", InstallMethod::PnpmBuild, "windows"),
            Ok("pnpm add -g --allow-build=openclaw openclaw@latest")
        );
        assert_eq!(
            app_install_command("agy", InstallMethod::Homebrew, "macos"),
            Ok("brew install --cask antigravity-cli")
        );
        assert!(app_install_command("agy", InstallMethod::Homebrew, "linux").is_err());
        assert_eq!(
            app_install_command("omp", InstallMethod::Homebrew, "linux"),
            Ok("brew install can1357/tap/omp")
        );
        assert_eq!(
            app_install_command("copilot", InstallMethod::Homebrew, "macos"),
            Ok("brew install --cask copilot-cli")
        );
        assert!(app_install_command("copilot", InstallMethod::Homebrew, "linux").is_err());
        for method in [
            InstallMethod::NpmLegacy,
            InstallMethod::NpmModern,
            InstallMethod::Bun,
            InstallMethod::PnpmBuild,
            InstallMethod::Yarn,
        ] {
            let cmd = app_install_command("opencode", method, "windows")
                .expect("opencode v2 package manager should be available on windows");
            assert!(cmd.contains("@opencode/cli"));
        }
        for method in [
            InstallMethod::Npm,
            InstallMethod::Curl,
            InstallMethod::Homebrew,
        ] {
            assert!(app_install_command("opencode", method, "windows").is_err());
        }
        assert!(!pnpm_supports_allow_build("10.3.0"));
        assert!(pnpm_supports_allow_build("10.4.0"));
        assert!(app_install_command("workbuddy", InstallMethod::Homebrew, "macos").is_err());
        for platform in ["macos", "linux", "windows"] {
            assert!(app_install_command("dsh", InstallMethod::Yarn, platform).is_err());
        }
        for platform in ["macos", "linux"] {
            assert_eq!(
                app_install_command("qoder", InstallMethod::Homebrew, platform),
                Ok("brew install --cask qoderai/qoder/qodercli")
            );
            assert!(app_install_command("qodercn", InstallMethod::Homebrew, platform).is_err());
        }
        for (tool, url, package) in [
            ("qoder", "https://qoder.com/install", "@qoder-ai/qodercli"),
            (
                "qodercn",
                "https://qoder.cn/install",
                "@qodercn-ai/qoderclicn",
            ),
        ] {
            for platform in ["macos", "linux"] {
                assert!(app_install_command(tool, InstallMethod::Curl, platform)
                    .unwrap()
                    .contains(url));
            }
            assert!(app_install_command(tool, InstallMethod::Curl, "windows").is_err());
            assert_eq!(
                app_install_command(tool, InstallMethod::Npm, "windows").unwrap(),
                format!("npm install -g {package}@latest")
            );
        }
        for app in [
            "claude",
            "codebuddy",
            "codex",
            "grok",
            "openclaw",
            "hermes",
            "pi",
            "mcode",
            "kimi",
            "agy",
            "omp",
            "qoder",
            "qodercn",
        ] {
            let cmd = app_install_command(app, InstallMethod::Powershell, "windows").unwrap();
            assert!(!cmd.is_empty(), "{app}");
            assert!(app_install_command(app, InstallMethod::Powershell, "macos").is_err());
            assert!(app_install_command(app, InstallMethod::Powershell, "linux").is_err());
        }
        for app in ["claude", "qoder", "qodercn"] {
            let cmd = app_install_command(app, InstallMethod::Cmd, "windows").unwrap();
            assert!(cmd.contains("install.cmd"), "{app}");
            assert!(app_install_command(app, InstallMethod::Cmd, "macos").is_err());
            assert!(app_install_command(app, InstallMethod::Cmd, "linux").is_err());
        }
    }

    #[test]
    fn windows_terminal_install_method_follows_preferred_terminal() {
        assert!(!windows_terminal_method_allowed(
            InstallMethod::Powershell,
            None
        ));
        assert!(!windows_terminal_method_allowed(
            InstallMethod::Powershell,
            Some("")
        ));
        assert!(!windows_terminal_method_allowed(
            InstallMethod::Powershell,
            Some("cmd")
        ));
        assert!(windows_terminal_method_allowed(
            InstallMethod::Powershell,
            Some("powershell")
        ));
        assert!(windows_terminal_method_allowed(
            InstallMethod::Powershell,
            Some("wt")
        ));
        assert!(!windows_terminal_method_allowed(
            InstallMethod::Powershell,
            Some("unknown")
        ));

        assert!(windows_terminal_method_allowed(InstallMethod::Cmd, None));
        assert!(windows_terminal_method_allowed(
            InstallMethod::Cmd,
            Some("")
        ));
        assert!(windows_terminal_method_allowed(
            InstallMethod::Cmd,
            Some("cmd")
        ));
        assert!(!windows_terminal_method_allowed(
            InstallMethod::Cmd,
            Some("powershell")
        ));
        assert!(windows_terminal_method_allowed(
            InstallMethod::Cmd,
            Some("wt")
        ));
        assert!(!windows_terminal_method_allowed(
            InstallMethod::Cmd,
            Some("unknown")
        ));

        for terminal in [None, Some(""), Some("cmd"), Some("powershell"), Some("wt")] {
            assert!(windows_terminal_method_allowed(
                InstallMethod::Npm,
                terminal
            ));
        }
    }

    #[test]
    fn windows_terminal_install_batches_handle_paths_and_urls() {
        use base64::{engine::general_purpose::STANDARD, Engine as _};

        let decode_ps_script = |batch: &str| {
            let encoded = batch.trim_end().rsplit_once(" -EncodedCommand ").unwrap().1;
            let bytes = STANDARD.decode(encoded).unwrap();
            let units: Vec<u16> = bytes
                .chunks_exact(2)
                .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
                .collect();
            String::from_utf16(&units).unwrap()
        };

        let ps_launcher = Path::new(r"\\?\C:\Users\o'brien%20\powershell.exe");
        for app in [
            "claude",
            "codebuddy",
            "codex",
            "grok",
            "openclaw",
            "hermes",
            "pi",
            "mcode",
            "kimi",
            "agy",
            "omp",
            "qoder",
            "qodercn",
        ] {
            let cmd = app_install_command(app, InstallMethod::Powershell, "windows").unwrap();
            let batch = windows_powershell_batch(cmd, ps_launcher).unwrap();
            assert!(!batch.contains(r"\\?\"), "{batch}");
            assert!(
                batch.contains(r#""C:\Users\o'brien%%20\powershell.exe""#),
                "{batch}"
            );
            assert!(
                batch.contains(
                    "-NoProfile -NonInteractive -ExecutionPolicy Bypass -EncodedCommand "
                ),
                "{batch}"
            );
            assert!(!batch.contains("call "), "{batch}");
            let script = decode_ps_script(&batch);
            assert!(!script.contains("$ErrorActionPreference"), "{script}");
            assert!(
                script.contains("$ProgressPreference = 'SilentlyContinue'"),
                "{script}"
            );
            assert!(script.contains("function global:Read-Host"), "{script}");
            assert!(
                script.contains("Invoke-RestMethod -Uri 'https://"),
                "{script}"
            );
            if app == "grok" {
                assert!(
                    script.contains("' -ErrorAction Stop;")
                        && script.contains(
                            "& 'C:\\Users\\o''brien%20\\powershell.exe' -NoProfile -NonInteractive -ExecutionPolicy Bypass -File $__cc_switch_ps1"
                        )
                        && script.contains("if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }")
                        && !script.contains("Invoke-Expression"),
                    "{script}"
                );
            } else {
                assert!(
                    script.contains("' -ErrorAction Stop; Invoke-Expression $__cc_switch_script"),
                    "{script}"
                );
            }
        }

        for bad in [
            "irm http://insecure.example/install.ps1 | iex",
            "irm https://example.com/a'b.ps1 | iex",
            "irm https://example.com/a.ps1; calc | iex",
            "curl -fsSL https://example.com/install.sh | bash",
        ] {
            assert!(windows_powershell_batch(bad, ps_launcher).is_err(), "{bad}");
        }

        let curl_launcher = Path::new(r"\\?\C:\Windows\System32\curl%1.exe");
        for app in ["claude", "qoder", "qodercn"] {
            let cmd = app_install_command(app, InstallMethod::Cmd, "windows").unwrap();
            let batch = windows_cmd_batch(cmd, curl_launcher).unwrap();
            assert!(!batch.contains(r"\\?\"), "{batch}");
            assert!(
                batch.contains(r#"cd /d "%~dp0" || exit /b %errorlevel%"#),
                "{batch}"
            );
            assert!(
                batch.contains(r#""C:\Windows\System32\curl%%1.exe" -fsSL "https://"#),
                "{batch}"
            );
            assert!(batch.contains(r#"-o "%~dp0install.cmd""#), "{batch}");
            assert!(batch.ends_with("\"%~dp0install.cmd\"\r\n"), "{batch}");
            assert!(!batch.contains("call "), "{batch}");
        }

        let curl_shim = Path::new(r"\\?\C:\tools\bin%1\curl.cmd");
        let shim_batch = windows_cmd_batch(
            app_install_command("claude", InstallMethod::Cmd, "windows").unwrap(),
            curl_shim,
        )
        .unwrap();
        assert!(shim_batch.contains(r#"call "C:\tools\bin%%%%1\curl.cmd" -fsSL "https://claude.ai/install.cmd" -o "%~dp0install.cmd""#), "{shim_batch}");
        assert!(
            shim_batch.ends_with("\"%~dp0install.cmd\"\r\n"),
            "{shim_batch}"
        );

        for bad in [
            "curl -fsSL http://insecure.example/install.cmd -o install.cmd && install.cmd",
            "curl -fsSL https://example.com/a&b.cmd -o install.cmd && install.cmd",
            "curl -fsSL https://example.com/a%20b.cmd -o install.cmd && install.cmd",
            "powershell -c irm https://example.com/install.ps1",
        ] {
            assert!(windows_cmd_batch(bad, curl_launcher).is_err(), "{bad}");
        }
    }

    /// 前端「应用」页的工具表（`TOOL_NAMES` / `TOOL_DISPLAY_NAMES`）对照
    /// `tests/config/tools.json`，这份文件由这里从 [`TOOLS`] 生成。改了 `TOOLS` 后用
    /// `CC_SWITCH_UPDATE_GOLDEN=1 cargo test tools_match_shared_fixture` 重新生成。
    #[test]
    fn tools_match_shared_fixture() {
        let path =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../tests/config/tools.json");
        let tools: serde_json::Map<String, serde_json::Value> = TOOLS
            .iter()
            .map(|tool| (tool.id.to_string(), tool.display_name.into()))
            .collect();
        let expected = serde_json::to_string_pretty(&tools).unwrap() + "\n";
        if std::env::var_os("CC_SWITCH_UPDATE_GOLDEN").is_some() {
            std::fs::write(&path, &expected).unwrap();
        }
        let actual = std::fs::read_to_string(&path).unwrap();
        assert_eq!(
            actual, expected,
            "tests/config/tools.json 和 TOOLS 不一致；确认改动后用 CC_SWITCH_UPDATE_GOLDEN=1 重新生成，再同步前端 TOOL_DISPLAY_NAMES"
        );
    }

    #[test]
    fn portable_zip_url_matches_release_asset_names() {
        assert_eq!(
            portable_zip_url("4.0.12", false).as_deref(),
            Some("https://github.com/farion1231/cc-switch/releases/download/v4.0.12/CC-Switch-v4.0.12-Windows-Portable.zip")
        );
        assert_eq!(
            portable_zip_url("v4.1.0-beta.1", true).as_deref(),
            Some("https://github.com/farion1231/cc-switch/releases/download/v4.1.0-beta.1/CC-Switch-v4.1.0-beta.1-Windows-arm64-Portable.zip")
        );
        for bad in ["", "v", "latest", "4.0/../x", "4.0.0?x=1"] {
            assert!(portable_zip_url(bad, false).is_none(), "{bad}");
        }
    }

    #[test]
    fn external_url_whitelist() {
        assert_eq!(
            validate_external_url("https://example.com/a").unwrap(),
            "https://example.com/a"
        );
        assert!(validate_external_url("http://localhost:3000").is_ok());
        assert!(validate_external_url("mailto:a@example.com").is_ok());
        assert_eq!(
            validate_external_url("example.com/docs").unwrap(),
            "https://example.com/docs"
        );
        for bad in [
            "javascript:alert(1)",
            "JavaScript:alert(1)",
            " javascript:alert(1)",
            "file:///etc/passwd",
            "data:text/html,<script>alert(1)</script>",
            "vscode://open",
            "https://",
            "",
        ] {
            assert!(validate_external_url(bad).is_err(), "{bad}");
        }
    }
    use std::path::{Path, PathBuf};

    #[tokio::test]
    async fn lifecycle_coordinator_serializes_writes_and_rejects_duplicate_tools() {
        let coordinator = Arc::new(ToolLifecycleCoordinator::default());
        let output_dir = tempfile::tempdir().unwrap();
        let output = output_dir.path().join("installed.txt");
        let (started_tx, started_rx) = tokio::sync::oneshot::channel();
        let (finish_tx, finish_rx) = std::sync::mpsc::channel();
        let first = {
            let coordinator = coordinator.clone();
            let output = output.clone();
            tokio::spawn(async move {
                coordinator
                    .run(vec!["codex"], move |_| {
                        started_tx.send(()).unwrap();
                        finish_rx.recv().unwrap();
                        std::fs::write(output, "codex").unwrap();
                        Ok(())
                    })
                    .await
            })
        };
        started_rx.await.unwrap();

        // 独立调用者（例如重挂后的页面）不能重复启动正在执行的工具。
        assert_eq!(
            coordinator
                .run(vec!["codex"], |_| panic!("duplicate must not execute"))
                .await
                .unwrap_err(),
            "TOOL_ACTION_IN_PROGRESS"
        );
        // 批次部分取锁失败时，已取得的其他工具锁也必须释放。
        assert!(coordinator
            .run(vec!["claude", "codex"], |_| panic!(
                "batch must not execute"
            ))
            .await
            .is_err());

        let second_output = output.clone();
        let second = coordinator.run(vec!["claude"], move |_| {
            assert_eq!(std::fs::read_to_string(&second_output).unwrap(), "codex");
            std::fs::write(second_output, "codex,claude").unwrap();
            Ok(())
        });
        tokio::pin!(second);
        assert!(futures::poll!(second.as_mut()).is_pending());
        assert!(!output.exists(), "first write has not finished yet");
        assert_eq!(
            coordinator
                .run(vec!["claude"], |_| panic!(
                    "queued duplicate must not execute"
                ))
                .await
                .unwrap_err(),
            "TOOL_ACTION_IN_PROGRESS"
        );

        finish_tx.send(()).unwrap();
        first.await.unwrap().unwrap();
        second.await.unwrap();
        assert_eq!(std::fs::read_to_string(output).unwrap(), "codex,claude");
    }

    #[tokio::test]
    async fn lifecycle_coordinator_reports_queue_only_while_waiting() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let coordinator = Arc::new(ToolLifecycleCoordinator::default());
        let queued = Arc::new(AtomicUsize::new(0));
        let notice = |count: &Arc<AtomicUsize>| {
            let count = count.clone();
            move || {
                count.fetch_add(1, Ordering::SeqCst);
            }
        };

        // 没有别的写入在跑时直接执行，不显示排队
        coordinator
            .run_with_queue_notice(vec!["codex"], notice(&queued), |_| Ok(()))
            .await
            .unwrap();
        assert_eq!(queued.load(Ordering::SeqCst), 0);

        let (started_tx, started_rx) = tokio::sync::oneshot::channel();
        let (finish_tx, finish_rx) = std::sync::mpsc::channel::<()>();
        let first = {
            let coordinator = coordinator.clone();
            tokio::spawn(async move {
                coordinator
                    .run(vec!["codex"], move |_| {
                        started_tx.send(()).unwrap();
                        finish_rx.recv().unwrap();
                        Ok(())
                    })
                    .await
            })
        };
        started_rx.await.unwrap();
        let second = coordinator.run_with_queue_notice(vec!["claude"], notice(&queued), |_| Ok(()));
        tokio::pin!(second);
        assert!(futures::poll!(second.as_mut()).is_pending());
        assert_eq!(queued.load(Ordering::SeqCst), 1);

        finish_tx.send(()).unwrap();
        first.await.unwrap().unwrap();
        second.await.unwrap();
        assert_eq!(queued.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn lifecycle_coordinator_keeps_running_locks_when_caller_is_cancelled() {
        let coordinator = Arc::new(ToolLifecycleCoordinator::default());
        let (started_tx, started_rx) = tokio::sync::oneshot::channel();
        let (finish_tx, finish_rx) = std::sync::mpsc::channel();
        let first = {
            let coordinator = coordinator.clone();
            tokio::spawn(async move {
                coordinator
                    .run(vec!["codex"], move |_| {
                        started_tx.send(()).unwrap();
                        finish_rx.recv().unwrap();
                        Ok(())
                    })
                    .await
            })
        };
        started_rx.await.unwrap();
        first.abort();
        assert!(first.await.unwrap_err().is_cancelled());
        assert!(coordinator
            .run(vec!["codex"], |_| panic!(
                "running duplicate must not execute"
            ))
            .await
            .is_err());

        {
            let cancelled = coordinator.run(vec!["claude"], |_| {
                panic!("cancelled queued operation must not execute")
            });
            tokio::pin!(cancelled);
            assert!(futures::poll!(cancelled.as_mut()).is_pending());
        }
        // 尚未开始的排队请求取消后可以重试，但仍须等待正在运行的子任务退出。
        let retry = coordinator.run(vec!["claude"], |_| Ok(()));
        tokio::pin!(retry);
        assert!(futures::poll!(retry.as_mut()).is_pending());
        finish_tx.send(()).unwrap();
        retry.await.unwrap();
        coordinator.run(vec!["codex"], |_| Ok(())).await.unwrap();
    }

    #[tokio::test]
    async fn lifecycle_coordinator_releases_locks_after_error_or_panic() {
        let coordinator = ToolLifecycleCoordinator::default();
        assert_eq!(
            coordinator
                .run(vec!["claude"], |_| Err("installer failed".to_string()))
                .await,
            Err("installer failed".to_string())
        );
        coordinator.run(vec!["claude"], |_| Ok(())).await.unwrap();
        assert!(coordinator
            .run(vec!["claude"], |_| panic!("installer panicked"))
            .await
            .unwrap_err()
            .contains("tool lifecycle task join error"));
        coordinator.run(vec!["claude"], |_| Ok(())).await.unwrap();
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn concurrent_lifecycle_runs_use_independent_scripts() {
        let output_dir = tempfile::tempdir().unwrap();
        let outputs = [
            output_dir.path().join("first.txt"),
            output_dir.path().join("second.txt"),
        ];
        let barrier = std::sync::Barrier::new(2);
        std::thread::scope(|scope| {
            for output in &outputs {
                let barrier = &barrier;
                scope.spawn(move || {
                    let command = format!("@echo off\r\n>\"{}\" echo %~f0\r\n", output.display());
                    barrier.wait();
                    let progress = ToolLifecycleProgress::noop();
                    run_tool_lifecycle_silently(&command, "tool_update", &progress).unwrap();
                });
            }
        });
        let script_paths =
            outputs.map(|output| PathBuf::from(std::fs::read_to_string(output).unwrap().trim()));
        assert_ne!(script_paths[0], script_paths[1]);
        for script_path in script_paths {
            assert!(!script_path.exists(), "temporary script must be cleaned up");
            assert!(
                !script_path.parent().unwrap().exists(),
                "temporary directory must be cleaned up"
            );
        }
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn windows_manager_paths_with_carets_and_percent_keep_exit_status() {
        let temp = tempfile::tempdir().unwrap();
        let managers = temp.path().join("manager ^ literal%PATH% tools");
        let scripts = temp.path().join("scripts^literal%PATH%cache");
        std::fs::create_dir_all(&managers).unwrap();
        std::fs::create_dir_all(&scripts).unwrap();
        let system_dir = PathBuf::from(std::env::var_os("SystemRoot").unwrap()).join("System32");
        let native = managers.join("bun.exe");
        std::fs::copy(system_dir.join("cmd.exe"), &native).unwrap();
        let shim = managers.join("npm.cmd");
        std::fs::write(&shim, "@exit /b 17\r\n").unwrap();
        for (manager, path, args, expected) in [
            ("bun", native, "/D /C exit 23", 23),
            ("npm", shim, "--version", 17),
        ] {
            let text = windows_manager_batch(&format!("{manager} {args}"), manager, &path).unwrap();
            assert!(!text.contains("call "));
            let batch = scripts.join(format!("{manager}.bat"));
            std::fs::write(&batch, text).unwrap();
            let output = windows_lifecycle_command(&batch, system_dir.to_str().unwrap())
                .output()
                .unwrap();
            assert_eq!(output.status.code(), Some(expected), "{output:?}");
        }
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn windows_lifecycle_ignores_a_project_local_manager() {
        let temp = tempfile::tempdir().unwrap();
        let project = temp.path().join("untrusted-project");
        let managers = temp.path().join("trusted-managers");
        std::fs::create_dir_all(&project).unwrap();
        std::fs::create_dir_all(&managers).unwrap();
        std::fs::write(project.join("npm.cmd"), "@echo wrong-project-manager\r\n").unwrap();
        std::fs::write(managers.join("npm.cmd"), "@echo verified-path-manager\r\n").unwrap();
        let batch = temp.path().join("install.bat");
        std::fs::write(&batch, "@echo off\r\ncall npm --version\r\n").unwrap();
        let system_dir = PathBuf::from(std::env::var_os("SystemRoot").unwrap()).join("System32");
        let effective = format!("{};{}", managers.display(), system_dir.display());
        let mut command = windows_lifecycle_command(&batch, &effective);
        assert_eq!(
            command.get_program(),
            system_dir.join("cmd.exe").as_os_str()
        );
        assert_eq!(command.get_current_dir(), Some(system_dir.as_path()));
        // Even an explicitly overridden CWD must not become an executable lookup root.
        let output = command.current_dir(&project).output().unwrap();
        assert!(output.status.success(), "{output:?}");
        assert_eq!(
            decode_command_output(&output.stdout).trim(),
            "verified-path-manager"
        );
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn windows_lifecycle_restores_user_path_for_npm_and_its_child() {
        let root = tempfile::tempdir().unwrap();
        let npm_dir = root.path().join("npm 用户 & tools");
        let node_dir = root.path().join("node 用户 tools");
        std::fs::create_dir_all(&npm_dir).unwrap();
        std::fs::create_dir_all(&node_dir).unwrap();
        std::fs::write(
            npm_dir.join("npm.cmd"),
            "@echo off\r\ncmd /D /C cc_switch_lifecycle_test_node.cmd\r\nexit /b %errorlevel%\r\n",
        )
        .unwrap();
        std::fs::write(
            node_dir.join("cc_switch_lifecycle_test_node.cmd"),
            "@echo restored-user-path\r\n@exit /b 0\r\n",
        )
        .unwrap();
        let script = root.path().join("update.bat");
        std::fs::write(&script, "@echo off\r\ncall npm --version\r\n").unwrap();

        // Model an MSI-launched process with only the system directory on PATH.
        // Inject the registry contribution without modifying the real registry
        // or the test runner's process environment.
        let system_path = PathBuf::from(std::env::var_os("SystemRoot").unwrap()).join("System32");
        let inherited = system_path.to_str().unwrap();
        let user_path = format!("{};{}", npm_dir.display(), node_dir.display());
        let effective = merge_path_segments_win(&[inherited, &user_path]);
        let parent_path = std::env::var_os("PATH");

        let missing = windows_lifecycle_command(&script, inherited)
            .current_dir(root.path())
            .output()
            .unwrap();
        assert!(
            !missing.status.success(),
            "npm must be absent on the narrow PATH"
        );

        let restored = windows_lifecycle_command(&script, &effective)
            .current_dir(root.path())
            .output()
            .unwrap();
        assert!(restored.status.success(), "{restored:?}");
        assert_eq!(
            decode_command_output(&restored.stdout).trim(),
            "restored-user-path"
        );
        assert_eq!(std::env::var_os("PATH"), parent_path);
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn windows_lifecycle_runs_script_under_path_with_spaces_and_special_chars() {
        // %TEMP% 继承用户目录名，空格 + 括号会让 `cmd /C "<路径>"` 剥掉引号（#10067）。
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("Name With (Space) & 100% ^caret!");
        std::fs::create_dir_all(&dir).unwrap();
        let script = dir.join("tool_install.bat");
        std::fs::write(&script, "@echo off\r\necho lifecycle-ran\r\nexit /b 0\r\n").unwrap();

        let output = windows_lifecycle_command(&script, &effective_path_string())
            .current_dir(std::env::var_os("SystemRoot").unwrap())
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        assert_eq!(
            decode_command_output(&output.stdout).trim(),
            "lifecycle-ran"
        );
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn windows_lifecycle_preserves_process_path_priority_and_failure() {
        let root = tempfile::tempdir().unwrap();
        let preferred = root.path().join("process tools");
        let fallback = root.path().join("registry tools");
        std::fs::create_dir_all(&preferred).unwrap();
        std::fs::create_dir_all(&fallback).unwrap();
        std::fs::write(
            preferred.join("npm.cmd"),
            "@echo process-npm-failed 1>&2\r\n@exit /b 23\r\n",
        )
        .unwrap();
        std::fs::write(
            fallback.join("npm.cmd"),
            "@echo registry-npm\r\n@exit /b 0\r\n",
        )
        .unwrap();
        let script = root.path().join("update.bat");
        std::fs::write(&script, "@echo off\r\ncall npm --version\r\n").unwrap();
        let effective =
            merge_path_segments_win(&[preferred.to_str().unwrap(), fallback.to_str().unwrap()]);

        // 断言整段 stderr：临时目录在 \\wsl.localhost 下时（WSL2 nightly）以它为工作目录，
        // cmd 会先往 stderr 打一段「UNC paths are not supported」，所以换成系统目录
        let output = windows_lifecycle_command(&script, &effective)
            .current_dir(std::env::var_os("SystemRoot").unwrap())
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(23));
        assert_eq!(
            finish_lifecycle_output(&output).unwrap_err(),
            "process-npm-failed"
        );
    }

    #[test]
    fn npm_bin_collision_detection_and_hint() {
        let raw = [
            "npm error code EEXIST",
            "npm error path /home/me/.local/bin/pi",
            "npm error EEXIST: file already exists",
            "npm error File exists: /home/me/.local/bin/pi",
            "npm error Remove the existing file and try again, or run npm",
            "npm error with --force to overwrite files recklessly.",
            "npm notice",
            "npm notice New major version of npm available! 10.9.2 -> 11.6.0",
            "npm error A complete log of this run can be found in: /tmp/debug-0.log",
        ]
        .join("\n");
        let detail = append_npm_bin_collision_hint("npm error code EEXIST".to_string(), &raw);
        assert!(detail.contains("/home/me/.local/bin/pi.bak"));
        assert!(detail.contains("Do not use npm --force"));
        assert_eq!(
            npm_bin_collision_detail(&raw).as_deref(),
            Some("npm error code EEXIST\nnpm error File exists: /home/me/.local/bin/pi")
        );

        let win_raw =
            "npm error code EEXIST\nnpm error File exists: C:\\Users\\me\\AppData\\Roaming\\npm\\pi.cmd";
        assert_eq!(
            npm_bin_collision_path(win_raw),
            Some("C:\\Users\\me\\AppData\\Roaming\\npm\\pi.cmd")
        );

        // Non-collision errors are untouched.
        let other = "some tool failed with EEXIST while writing its cache";
        assert_eq!(
            append_npm_bin_collision_hint("cache write failed".to_string(), other),
            "cache write failed"
        );
        assert_eq!(npm_bin_collision_detail("npm error code E404"), None);
        assert_eq!(npm_bin_collision_detail("EEXIST without a path"), None);
    }

    #[test]
    fn finish_lifecycle_output_decodes_powershell_clixml_stderr() {
        #[cfg(unix)]
        use std::os::unix::process::ExitStatusExt;
        #[cfg(windows)]
        use std::os::windows::process::ExitStatusExt;
        use std::process::Output;

        let failed_status = std::process::ExitStatus::from_raw(1);
        let clixml_with_error = concat!(
            "#< CLIXML\n",
            "<Objs Version=\"1.1.0.1\" xmlns=\"http://schemas.microsoft.com/powershell/2004/04\">",
            "<Obj S=\"progress\"><PR N=\"Record\"><AV>Preparing</AV></PR></Obj>",
            "<Obj S=\"information\"><ToString>Pi was installed</ToString></Obj>",
            "<S S=\"Error\">Write-Error : &lt;boom&gt; &amp; &amp;lt;tag&amp;gt;_x000D__x000A_</S>",
            "<S S=\"Error\">At line:1 char:1_x000D__x000A_</S>",
            "</Objs>"
        );
        let output = Output {
            status: failed_status,
            stdout: b"ignored stdout".to_vec(),
            stderr: clixml_with_error.as_bytes().to_vec(),
        };
        let err = finish_lifecycle_output(&output).unwrap_err();
        assert!(!err.contains("#< CLIXML"), "{err}");
        assert!(!err.contains("<Objs"), "{err}");
        assert!(err.contains("Write-Error : <boom> & &lt;tag&gt;"), "{err}");
        assert!(err.contains("At line:1 char:1"), "{err}");

        let clixml_info_only = concat!(
            "#< CLIXML\n",
            "<Objs Version=\"1.1.0.1\" xmlns=\"http://schemas.microsoft.com/powershell/2004/04\">",
            "<Obj S=\"progress\"><PR N=\"Record\"><AV>Preparing</AV></PR></Obj>",
            "<Obj S=\"information\"><ToString>Pi was installed</ToString></Obj>",
            "</Objs>"
        );
        let fallback_output = Output {
            status: failed_status,
            stdout: b"installer failed on stdout\n".to_vec(),
            stderr: clixml_info_only.as_bytes().to_vec(),
        };
        assert_eq!(
            finish_lifecycle_output(&fallback_output).unwrap_err(),
            "installer failed on stdout"
        );

        let generic_wrapper = Output {
            status: failed_status,
            stdout: b"line 1\nnetwork timeout reaching downloads.claude.ai\n".to_vec(),
            stderr: b"Installation failed (exit code 1)\n".to_vec(),
        };
        assert_eq!(
            finish_lifecycle_output(&generic_wrapper).unwrap_err(),
            "line 1\nnetwork timeout reaching downloads.claude.ai\nInstallation failed (exit code 1)"
        );

        let mixed_plain_and_clixml = concat!(
            "#< CLIXML\r\n",
            "curl: (35) schannel: next InitializeSecurityContext failed: CRYPT_E_REVOCATION_OFFLINE\r\n",
            "error: Node.js archive download failed validation.\r\n",
            "<Objs Version=\"1.1.0.1\" xmlns=\"http://schemas.microsoft.com/powershell/2004/04\">",
            "<Obj S=\"progress\"><PR N=\"Record\"><AV>Preparing</AV></PR></Obj>",
            "<S S=\"warning\">Node.js archive download failed (attempt 1/3)</S>",
            "</Objs>\r\n",
            "MiniMax Code installation failed.\r\n"
        );
        let mixed_output = Output {
            status: failed_status,
            stdout: b"==> Downloading https://nodejs.org/dist/v22.19.0/node-v22.19.0-win-x64.zip\n"
                .to_vec(),
            stderr: mixed_plain_and_clixml.as_bytes().to_vec(),
        };
        let mixed_err = finish_lifecycle_output(&mixed_output).unwrap_err();
        assert!(!mixed_err.contains("#< CLIXML"), "{mixed_err}");
        assert!(!mixed_err.contains("<Objs"), "{mixed_err}");
        assert!(!mixed_err.contains("attempt 1/3"), "{mixed_err}");
        assert!(
            mixed_err.contains("CRYPT_E_REVOCATION_OFFLINE"),
            "{mixed_err}"
        );
        assert!(
            mixed_err.contains("error: Node.js archive download failed validation."),
            "{mixed_err}"
        );
        assert!(
            mixed_err.contains("MiniMax Code installation failed."),
            "{mixed_err}"
        );

        let plain_before_clixml = concat!(
            "native stderr before marker\n",
            "#< CLIXML\n",
            "<Objs Version=\"1.1.0.1\"><S S=\"Error\">script error_x000D__x000A_</S></Objs>\n"
        );
        let pre_marker_output = Output {
            status: failed_status,
            stdout: Vec::new(),
            stderr: plain_before_clixml.as_bytes().to_vec(),
        };
        assert_eq!(
            finish_lifecycle_output(&pre_marker_output).unwrap_err(),
            "native stderr before marker\nscript error"
        );
    }

    #[test]
    fn finish_lifecycle_output_collapses_curl_progress_updates() {
        #[cfg(unix)]
        use std::os::unix::process::ExitStatusExt;
        #[cfg(windows)]
        use std::os::windows::process::ExitStatusExt;
        use std::process::Output;

        let frames = (1..=5000)
            .map(|i| format!("### {i}%"))
            .collect::<Vec<_>>()
            .join("\r");
        let stderr = format!("{frames}\r\ncurl: (28) Operation timed out\n");
        let output = Output {
            status: std::process::ExitStatus::from_raw(1),
            stdout: Vec::new(),
            stderr: stderr.into_bytes(),
        };
        let err = finish_lifecycle_output(&output).unwrap_err();
        assert_eq!(err, "### 5000%\ncurl: (28) Operation timed out");
    }

    #[test]
    fn windows_curl_revocation_config_preserves_user_curlrc_and_respects_explicit_choice() {
        assert!(!curlrc_sets_revocation_option(
            "# ssl-no-revoke\nproxy = http://127.0.0.1:7890\n"
        ));
        assert!(curlrc_sets_revocation_option("ssl-revoke-best-effort\n"));
        assert!(curlrc_sets_revocation_option(
            "  --no-ssl-revoke-best-effort\n"
        ));
        assert!(curlrc_sets_revocation_option("ssl-no-revoke\n"));
        assert!(curlrc_sets_revocation_option("--no-ssl-no-revoke\n"));
        assert!(curlrc_sets_revocation_option("\u{feff}ssl-no-revoke\n"));

        let root = tempfile::tempdir().unwrap();
        let empty_home = root.path().join("empty_home");
        let script_dir = root.path().join("script_fresh");
        std::fs::create_dir_all(&empty_home).unwrap();
        std::fs::create_dir_all(&script_dir).unwrap();
        let empty_candidates =
            build_windows_curlrc_candidates(None, None, None, Some(&empty_home), None, &[]);
        assert_eq!(
            prepare_windows_curl_home(&script_dir, &empty_candidates),
            Some(script_dir.clone())
        );
        assert_eq!(
            std::fs::read_to_string(script_dir.join("_curlrc")).unwrap(),
            "ssl-revoke-best-effort\n"
        );
        assert_eq!(
            std::fs::read_to_string(script_dir.join(".curlrc")).unwrap(),
            "ssl-revoke-best-effort\n"
        );

        let user_home = root.path().join("user_home");
        let script_merge = root.path().join("script_merge");
        std::fs::create_dir_all(&user_home).unwrap();
        std::fs::create_dir_all(&script_merge).unwrap();
        std::fs::write(
            user_home.join("_curlrc"),
            "\u{feff}# custom\nconnect-timeout = 20",
        )
        .unwrap();
        let user_candidates =
            build_windows_curlrc_candidates(None, None, None, Some(&user_home), None, &[]);
        assert_eq!(
            prepare_windows_curl_home(&script_merge, &user_candidates),
            Some(script_merge.clone())
        );
        assert_eq!(
            std::fs::read_to_string(script_merge.join("_curlrc")).unwrap(),
            "# custom\nconnect-timeout = 20\nssl-revoke-best-effort\n"
        );

        // XDG_CONFIG_HOME uses `curlrc` without a leading dot (not `.curlrc` / `_curlrc`).
        let xdg_dir = root.path().join("xdg");
        let script_xdg = root.path().join("script_xdg");
        std::fs::create_dir_all(&xdg_dir).unwrap();
        std::fs::create_dir_all(&script_xdg).unwrap();
        std::fs::write(xdg_dir.join(".curlrc"), "proxy = http://ignored:1\n").unwrap();
        std::fs::write(xdg_dir.join("_curlrc"), "proxy = http://ignored:2\n").unwrap();
        let xdg_candidates =
            build_windows_curlrc_candidates(None, Some(&xdg_dir), None, None, None, &[]);
        assert_eq!(find_existing_windows_curlrc(&xdg_candidates), None);
        std::fs::write(xdg_dir.join("curlrc"), "proxy = http://127.0.0.1:7890\n").unwrap();
        assert_eq!(
            prepare_windows_curl_home(&script_xdg, &xdg_candidates),
            Some(script_xdg.clone())
        );
        assert_eq!(
            std::fs::read_to_string(script_xdg.join("_curlrc")).unwrap(),
            "proxy = http://127.0.0.1:7890\nssl-revoke-best-effort\n"
        );

        // When XDG_CONFIG_HOME is unset, `HOME/.config/curlrc` is checked after `USERPROFILE`.
        let home_dir = root.path().join("home");
        let up_dir = root.path().join("userprofile");
        std::fs::create_dir_all(home_dir.join(".config")).unwrap();
        std::fs::create_dir_all(&up_dir).unwrap();
        std::fs::write(
            home_dir.join(".config").join("curlrc"),
            "proxy = http://home-cfg\n",
        )
        .unwrap();
        let home_cfg_candidates =
            build_windows_curlrc_candidates(None, None, Some(&home_dir), Some(&up_dir), None, &[]);
        assert_eq!(
            find_existing_windows_curlrc(&home_cfg_candidates),
            Some(home_dir.join(".config").join("curlrc"))
        );
        std::fs::write(up_dir.join("_curlrc"), "proxy = http://up\n").unwrap();
        assert_eq!(
            find_existing_windows_curlrc(&home_cfg_candidates),
            Some(up_dir.join("_curlrc"))
        );

        // Directory containing `curl.exe` on PATH is checked last for `.curlrc` / `_curlrc`,
        // skipping relative/empty PATH entries and following a Scoop `curl.shim` target dir.
        let curl_bin = root.path().join("curl_bin");
        let script_exe = root.path().join("script_exe");
        std::fs::create_dir_all(&curl_bin).unwrap();
        std::fs::create_dir_all(&script_exe).unwrap();
        std::fs::write(curl_bin.join("curl.exe"), b"").unwrap();
        std::fs::write(curl_bin.join("_curlrc"), "proxy = http://127.0.0.1:9999\n").unwrap();
        let path_env = std::env::join_paths([Path::new(""), Path::new("."), &curl_bin]).unwrap();
        let exe_dirs = find_curl_exe_dirs_in_path(&path_env.to_string_lossy());
        let exe_candidates =
            build_windows_curlrc_candidates(None, None, None, None, None, &exe_dirs);
        assert_eq!(
            prepare_windows_curl_home(&script_exe, &exe_candidates),
            Some(script_exe.clone())
        );
        assert_eq!(
            std::fs::read_to_string(script_exe.join("_curlrc")).unwrap(),
            "proxy = http://127.0.0.1:9999\nssl-revoke-best-effort\n"
        );

        let scoop_shims = root.path().join("scoop_shims");
        let scoop_real = root.path().join("scoop_curl_bin");
        std::fs::create_dir_all(&scoop_shims).unwrap();
        std::fs::create_dir_all(&scoop_real).unwrap();
        std::fs::write(scoop_shims.join("curl.exe"), b"").unwrap();
        // UTF-8 BOM in curl.shim (old Scoop / PowerShell 5.1 Set-Content) must still parse,
        // and the real Scoop curl dir must take priority over the shim dir when both have curlrc.
        std::fs::write(
            scoop_shims.join("curl.shim"),
            format!(
                "\u{feff}path = \"{}\"\r\n",
                scoop_real.join("curl.exe").display()
            ),
        )
        .unwrap();
        std::fs::write(scoop_shims.join("_curlrc"), "proxy = http://shim-dir\n").unwrap();
        std::fs::write(scoop_real.join("_curlrc"), "proxy = http://scoop-curl\n").unwrap();
        let scoop_path = std::env::join_paths([&scoop_shims]).unwrap();
        let scoop_dirs = find_curl_exe_dirs_in_path(&scoop_path.to_string_lossy());
        assert_eq!(scoop_dirs.first(), Some(&scoop_real));
        let scoop_candidates =
            build_windows_curlrc_candidates(None, None, None, None, None, &scoop_dirs);
        assert_eq!(
            find_existing_windows_curlrc(&scoop_candidates),
            Some(scoop_real.join("_curlrc"))
        );

        let explicit_home = root.path().join("explicit_home");
        let script_skip = root.path().join("script_skip");
        std::fs::create_dir_all(&explicit_home).unwrap();
        std::fs::create_dir_all(&script_skip).unwrap();
        std::fs::write(explicit_home.join(".curlrc"), "no-ssl-revoke-best-effort\n").unwrap();
        let explicit_candidates =
            build_windows_curlrc_candidates(Some(&explicit_home), None, None, None, None, &[]);
        assert_eq!(
            prepare_windows_curl_home(&script_skip, &explicit_candidates),
            None
        );
        assert!(!script_skip.join("_curlrc").exists());

        #[cfg(target_os = "windows")]
        {
            let unicode_dir = root.path().join("cc_switch_测试_curl");
            std::fs::create_dir_all(&unicode_dir).unwrap();
            let resolved = windows_curl_home_path(&unicode_dir);
            assert!(resolved.is_dir(), "{resolved:?}");
            assert_eq!(
                resolved.canonicalize().unwrap(),
                unicode_dir.canonicalize().unwrap()
            );
        }
    }

    #[test]
    fn windows_system_proxy_and_git_bash_helpers_handle_common_layouts() {
        assert_eq!(
            parse_windows_system_proxy("127.0.0.1:10809", 15721),
            (
                Some("http://127.0.0.1:10809".to_string()),
                Some("http://127.0.0.1:10809".to_string()),
            )
        );
        assert_eq!(
            parse_windows_system_proxy(
                "http=127.0.0.1:8080;https=127.0.0.1:8443;socks=127.0.0.1:1080",
                15721
            ),
            (
                Some("http://127.0.0.1:8080".to_string()),
                Some("http://127.0.0.1:8443".to_string()),
            )
        );
        assert_eq!(
            parse_windows_system_proxy("127.0.0.1:15721", 15721),
            (None, None)
        );
        assert_eq!(
            windows_proxy_override_to_no_proxy(Some("localhost;192.168.*;<local>;127.0.0.1")),
            "localhost,192.168.*,127.0.0.1,::1"
        );
        assert_eq!(
            windows_proxy_override_to_no_proxy(None),
            "localhost,127.0.0.1,::1"
        );

        let root = tempfile::tempdir().unwrap();
        let git_root = root.path().join("Git");
        let git_cmd = git_root.join("cmd");
        let git_bin = git_root.join("bin");
        std::fs::create_dir_all(&git_cmd).unwrap();
        std::fs::create_dir_all(&git_bin).unwrap();
        std::fs::write(git_cmd.join("git.exe"), "").unwrap();
        let bash = git_bin.join("bash.exe");
        std::fs::write(&bash, "").unwrap();
        let joined = std::env::join_paths([git_cmd]).unwrap();
        assert_eq!(find_git_bash_in_path(&joined.to_string_lossy()), Some(bash));
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn windows_powershell_prelude_accepts_default_read_host_and_breaks_prompt_loops() {
        let launcher = resolve_windows_powershell().expect("PowerShell should exist on Windows");
        let launcher_path = windows_shell_compatible_path(&launcher);
        let exe = win_double_quote(&launcher_path.to_string_lossy().replace('%', "%%"));
        let root = tempfile::tempdir().unwrap();
        let system_dir = std::env::var_os("SystemRoot").unwrap();

        let accept_body = concat!(
            "Set-StrictMode -Version Latest; ",
            "$answer = Read-Host 'Add C:\\pi\\bin to your user PATH now? [Y/n]'; ",
            "if (-not $answer -or $answer -notmatch '^(n|no)$') { Write-Output 'PATH_ACCEPTED' } else { exit 2 }"
        );
        let accept_encoded = tool_lifecycle_command::powershell_encoded_command(
            &windows_powershell_non_interactive_script(accept_body),
        );
        let accept_bat = root.path().join("accept.bat");
        std::fs::write(
            &accept_bat,
            format!(
                "@echo off\r\n@chcp 65001>nul\r\n{exe} -NoProfile -NonInteractive -ExecutionPolicy Bypass -EncodedCommand {accept_encoded}\r\n"
            ),
        )
        .unwrap();
        let accept_out = windows_lifecycle_command(&accept_bat, &effective_path_string())
            .current_dir(&system_dir)
            .output()
            .unwrap();
        assert!(accept_out.status.success(), "{accept_out:?}");
        assert_eq!(
            decode_command_output(&accept_out.stdout).trim(),
            "PATH_ACCEPTED"
        );

        let loop_body = "Set-StrictMode -Version Latest; while ($true) { $a = Read-Host 'Enter y'; if ($a -eq 'y') { break } }";
        let loop_encoded = tool_lifecycle_command::powershell_encoded_command(
            &windows_powershell_non_interactive_script(loop_body),
        );
        let loop_bat = root.path().join("loop.bat");
        std::fs::write(
            &loop_bat,
            format!(
                "@echo off\r\n@chcp 65001>nul\r\n{exe} -NoProfile -NonInteractive -ExecutionPolicy Bypass -EncodedCommand {loop_encoded}\r\n"
            ),
        )
        .unwrap();
        let loop_out = windows_lifecycle_command(&loop_bat, &effective_path_string())
            .current_dir(&system_dir)
            .output()
            .unwrap();
        assert!(!loop_out.status.success());
        let err = finish_lifecycle_output(&loop_out).unwrap_err();
        assert!(
            err.contains("Non-interactive installer requires input: Enter y"),
            "{err}"
        );
        assert!(!err.contains("#< CLIXML"), "{err}");

        let claude_like_body = "Set-StrictMode -Version Latest; $ErrorActionPreference = 'Stop'; Write-Output 'real error from binary'; Write-Error 'Installation failed (exit code 1)'; exit 1";
        let claude_encoded = tool_lifecycle_command::powershell_encoded_command(
            &windows_powershell_non_interactive_script(claude_like_body),
        );
        let claude_bat = root.path().join("claude_like.bat");
        std::fs::write(
            &claude_bat,
            format!(
                "@echo off\r\n@chcp 65001>nul\r\n{exe} -NoProfile -NonInteractive -ExecutionPolicy Bypass -EncodedCommand {claude_encoded}\r\n"
            ),
        )
        .unwrap();
        let claude_out = windows_lifecycle_command(&claude_bat, &effective_path_string())
            .current_dir(&system_dir)
            .output()
            .unwrap();
        assert!(!claude_out.status.success());
        let claude_stderr = decode_command_output(&claude_out.stderr);
        assert!(!claude_stderr.contains("#< CLIXML"), "{claude_stderr}");
        assert!(!claude_stderr.contains("_total -gt 16"), "{claude_stderr}");
        assert_eq!(
            finish_lifecycle_output(&claude_out).unwrap_err(),
            "real error from binary\nInstallation failed (exit code 1)"
        );
    }

    fn mcode_custom_install(
        root_name: &str,
        layout: McodeLayout,
    ) -> (tempfile::TempDir, String, String) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("apps").join(root_name);
        let entry = match layout {
            McodeLayout::Posix => root.join("bin").join("mcode"),
            McodeLayout::Windows => root.join("mcode.cmd"),
        };
        std::fs::create_dir_all(entry.parent().unwrap()).unwrap();
        std::fs::write(&entry, "").unwrap();
        (
            dir,
            root.to_string_lossy().to_string(),
            entry.to_string_lossy().to_string(),
        )
    }

    fn write_mcode_receipt(root: &str, product: &str, owner: &str, prefix: &str, bom: bool) {
        let json = serde_json::json!({
            "schemaVersion": 2,
            "product": product,
            "updateOwner": owner,
            "prefix": prefix,
        })
        .to_string();
        let text = if bom { format!("\u{feff}{json}") } else { json };
        std::fs::write(Path::new(root).join("install.json"), text).unwrap();
    }

    #[test]
    fn mcode_receipt_validation() {
        // Claims custom POSIX/Windows dirs (including root named `bin` and UTF-8 BOM).
        for (root_name, layout, bom) in [
            ("mcode", McodeLayout::Posix, false),
            ("bin", McodeLayout::Posix, false),
            ("mcode", McodeLayout::Windows, true),
            ("bin", McodeLayout::Windows, false),
        ] {
            let (_dir, root, entry) = mcode_custom_install(root_name, layout);
            write_mcode_receipt(&root, "minimax-code", "npm-prefix", &root, bom);
            assert_eq!(
                mcode_receipt_install_root(&entry, layout).as_deref(),
                Some(root.as_str()),
                "{root_name} / {layout:?}"
            );
        }

        // End-to-end: single install reruns installer in place instead of global npm.
        let (_dir, root, entry) = mcode_custom_install("mcode", McodeLayout::NATIVE);
        write_mcode_receipt(&root, "minimax-code", "npm-prefix", &root, false);
        let installs = vec![ToolInstallation {
            path: entry.clone(),
            version: Some("0.5.3".to_string()),
            runnable: true,
            error: None,
            exited_with_error: false,
            source: infer_install_source(Path::new(&entry)).to_string(),
            is_path_default: false,
            real: PathBuf::from(&entry),
        }];
        assert_eq!(
            installs_anchored_command("mcode", &installs),
            Some(mcode_installer_update_command(&root))
        );

        // Missing, foreign, or copied-prefix receipts are rejected.
        let layout = McodeLayout::NATIVE;
        let (_dir, _root, no_receipt) = mcode_custom_install("mcode", layout);
        assert_eq!(mcode_receipt_install_root(&no_receipt, layout), None);
        for (product, owner) in [
            ("other", "npm-prefix"),
            ("minimax-code", "managed-installer"),
        ] {
            let (_dir, root, entry) = mcode_custom_install("mcode", layout);
            write_mcode_receipt(&root, product, owner, &root, false);
            assert_eq!(mcode_receipt_install_root(&entry, layout), None);
        }
        let elsewhere = tempfile::tempdir().unwrap();
        let (_dir, root, entry) = mcode_custom_install("mcode", layout);
        write_mcode_receipt(
            &root,
            "minimax-code",
            "npm-prefix",
            &elsewhere.path().to_string_lossy(),
            false,
        );
        assert_eq!(mcode_receipt_install_root(&entry, layout), None);
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn wsl_validation_and_path_helpers() {
        for ok in ["bash", "zsh", "sh", "fish", "dash", "/usr/bin/bash"] {
            assert!(is_valid_shell(ok), "{ok}");
        }
        for bad in ["powershell", "cmd", ""] {
            assert!(!is_valid_shell(bad), "{bad}");
        }
        assert!(
            is_valid_shell_flag("-c") && is_valid_shell_flag("-lc") && is_valid_shell_flag("-lic")
        );
        assert!(!is_valid_shell_flag("-x") && !is_valid_shell_flag("--login"));
        assert_eq!(default_flag_for_shell("/bin/dash"), "-c");
        assert_eq!(default_flag_for_shell("fish"), "-lc");
        assert_eq!(default_flag_for_shell("/usr/bin/zsh"), "-lic");

        assert!(is_valid_wsl_distro_name("Ubuntu-22.04") && is_valid_wsl_distro_name("my_distro"));
        assert!(
            !is_valid_wsl_distro_name("")
                && !is_valid_wsl_distro_name("distro with spaces")
                && !is_valid_wsl_distro_name(&"a".repeat(65))
        );
    }

    #[test]
    fn merge_path_segments_win_normalizes_and_deduplicates() {
        assert_eq!(
            merge_path_segments_win(&[r"C:\a;C:\B;%SystemRoot%\system32", r"C:\b;C:\a", "",]),
            r"C:\a;C:\B;%SystemRoot%\system32"
        );
        assert_eq!(
            merge_path_segments_win(&[
                r#" "C:\Users\me\AppData\Local\Author Software\nvm\\.nodejs" ; C:\tools\ ; \\server\share\\bin "#,
                r"c:\tools;c:\users\me\appdata\local\author software\nvm\.nodejs;C:\;c:\",
            ]),
            r"C:\Users\me\AppData\Local\Author Software\nvm\.nodejs;C:\tools\;\\server\share\bin;C:\"
        );
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn effective_path_keeps_process_entries_with_non_unicode_path() {
        use std::os::windows::ffi::OsStringExt;

        const CHILD: &str = "CC_SWITCH_TEST_NON_UNICODE_PATH";
        if std::env::var_os(CHILD).is_some() {
            assert!(std::env::var("PATH").is_err());
            let effective = effective_path_string();
            assert!(effective.starts_with(r"C:\cc-switch-path-test;"));
            assert!(effective.contains(r";D:\cc-switch-path-test"));
            return;
        }
        let mut path: Vec<u16> = r"C:\cc-switch-path-test;C:\".encode_utf16().collect();
        path.push(0xD800); // Unpaired UTF-16 surrogate.
        path.extend(r";D:\cc-switch-path-test".encode_utf16());
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "commands::misc::tests::effective_path_keeps_process_entries_with_non_unicode_path",
                "--nocapture",
            ])
            .env(CHILD, "1")
            .env("PATH", std::ffi::OsString::from_wide(&path))
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        assert!(String::from_utf8_lossy(&output.stdout).contains("1 passed"));
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn expand_reparse_path_segments_win_prepends_resolved_targets_and_dedupes() {
        let expanded = expand_reparse_path_segments_win_with(
            r"C:\Tools;C:\nvm\.nodejs;C:\Windows\system32;C:\nvm\.shim",
            |path| {
                if path == Path::new(r"C:\nvm\.nodejs") {
                    Some(PathBuf::from(r"C:\nvm\.shim"))
                } else {
                    None
                }
            },
        );
        assert_eq!(
            expanded,
            r"C:\Tools;C:\nvm\.shim;C:\nvm\.nodejs;C:\Windows\system32"
        );
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn resolve_windows_reparse_path_dereferences_junction_and_nested_bin() {
        use std::os::windows::process::CommandExt;

        let dir = tempfile::tempdir().expect("temp dir should be created");
        let real_root = dir.path().join("real_shim");
        let real_bin = real_root.join("bin");
        std::fs::create_dir_all(&real_bin).expect("real_bin should be created");

        let junction = dir.path().join(".nodejs");
        let cmd_status = std::process::Command::new("cmd")
            .args(["/D", "/C", "mklink", "/J"])
            .arg(&junction)
            .arg(&real_root)
            .creation_flags(CREATE_NO_WINDOW)
            .status()
            .expect("mklink /J should execute");
        assert!(cmd_status.success(), "mklink /J failed: {cmd_status}");

        let resolved_junction =
            resolve_windows_reparse_path(&junction).expect("junction should resolve");
        assert_eq!(
            resolved_junction.to_string_lossy().to_ascii_lowercase(),
            windows_shell_compatible_path(&real_root)
                .to_string_lossy()
                .to_ascii_lowercase()
        );

        let nested_via_junction = junction.join("bin");
        let resolved_nested = resolve_windows_reparse_path(&nested_via_junction)
            .expect("child under junction should resolve");
        assert_eq!(
            resolved_nested.to_string_lossy().to_ascii_lowercase(),
            windows_shell_compatible_path(&real_bin)
                .to_string_lossy()
                .to_ascii_lowercase()
        );

        // Plain directories and missing paths should not be rewritten.
        assert_eq!(resolve_windows_reparse_path(&real_bin), None);
        assert_eq!(
            resolve_windows_reparse_path(&dir.path().join("nonexistent")),
            None
        );

        let double_slash_junction = PathBuf::from(format!(r"{}\\.nodejs", dir.path().display()));
        let expanded = expand_reparse_path_segments_win(&format!(
            "{};{}",
            double_slash_junction.display(),
            real_bin.display()
        ));
        let segments: Vec<&str> = expanded.split(';').collect();
        assert_eq!(
            segments.len(),
            3,
            "expected resolved, junction, real_bin: {expanded}"
        );
        assert!(
            segments[0]
                .eq_ignore_ascii_case(&windows_shell_compatible_path(&real_root).to_string_lossy()),
            "expected resolved real_root first: {expanded}"
        );
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn resolve_windows_reparse_path_succeeds_under_redirection_guard() {
        use std::os::windows::process::CommandExt;
        use windows::Win32::System::SystemServices::PROCESS_MITIGATION_REDIRECTION_TRUST_POLICY;
        use windows::Win32::System::Threading::{
            ProcessRedirectionTrustPolicy, SetProcessMitigationPolicy,
        };

        const CHILD_JUNCTION: &str = "CC_SWITCH_TEST_RG_JUNCTION";
        const CHILD_EXPECTED: &str = "CC_SWITCH_TEST_RG_EXPECTED";
        if let (Some(junction), Some(expected)) = (
            std::env::var_os(CHILD_JUNCTION),
            std::env::var_os(CHILD_EXPECTED),
        ) {
            let mut policy = PROCESS_MITIGATION_REDIRECTION_TRUST_POLICY::default();
            policy.Anonymous.Flags = 0x1;
            unsafe {
                SetProcessMitigationPolicy(
                    ProcessRedirectionTrustPolicy,
                    &policy as *const _ as *const std::ffi::c_void,
                    std::mem::size_of::<PROCESS_MITIGATION_REDIRECTION_TRUST_POLICY>(),
                )
            }
            .expect("SetProcessMitigationPolicy should succeed");

            let junction_path = PathBuf::from(&junction);
            let resolved = resolve_windows_reparse_path(&junction_path)
                .expect("read_link-based resolution must succeed under RedirectionGuard");
            assert_eq!(
                resolved.to_string_lossy().to_ascii_lowercase(),
                PathBuf::from(&expected)
                    .to_string_lossy()
                    .to_ascii_lowercase()
            );
            let expanded = expand_reparse_path_segments_win(&junction_path.to_string_lossy());
            let segments: Vec<&str> = expanded.split(';').collect();
            assert!(
                segments[0]
                    .eq_ignore_ascii_case(PathBuf::from(&expected).to_string_lossy().as_ref()),
                "expanded PATH should put physical target first under RedirectionGuard: {expanded}"
            );
            return;
        }

        let dir = tempfile::tempdir().expect("temp dir should be created");
        let real_root = dir.path().join("real_shim");
        std::fs::create_dir_all(&real_root).expect("real_root should be created");
        let junction = dir.path().join(".nodejs");
        let cmd_status = std::process::Command::new("cmd")
            .args(["/D", "/C", "mklink", "/J"])
            .arg(&junction)
            .arg(&real_root)
            .creation_flags(CREATE_NO_WINDOW)
            .status()
            .expect("mklink /J should execute");
        assert!(cmd_status.success(), "mklink /J failed: {cmd_status}");

        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "commands::misc::tests::resolve_windows_reparse_path_succeeds_under_redirection_guard",
                "--nocapture",
            ])
            .env(CHILD_JUNCTION, &junction)
            .env(CHILD_EXPECTED, windows_shell_compatible_path(&real_root))
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        assert!(String::from_utf8_lossy(&output.stdout).contains("1 passed"));
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn strip_windows_reparse_prefix_preserves_volume_guid_and_skips_in_normalization() {
        let verbatim_vol = r"\\?\Volume{12345678-1234-1234-1234-1234567890ab}\";
        let nt_vol = r"\??\Volume{12345678-1234-1234-1234-1234567890ab}\";
        assert_eq!(
            strip_windows_reparse_prefix(Path::new(verbatim_vol)),
            PathBuf::from(verbatim_vol)
        );
        assert_eq!(
            strip_windows_reparse_prefix(Path::new(nt_vol)),
            PathBuf::from(nt_vol)
        );
        assert_eq!(
            normalize_windows_reparse_target(Path::new(verbatim_vol)),
            None
        );
        assert_eq!(normalize_windows_reparse_target(Path::new(nt_vol)), None);

        assert_eq!(
            normalize_windows_reparse_target(Path::new(r"\??\C:\nvm\v22")),
            Some(PathBuf::from(r"C:\nvm\v22"))
        );
        assert_eq!(
            normalize_windows_reparse_target(Path::new(r"\??\UNC\server\share\node")),
            Some(PathBuf::from(r"\\server\share\node"))
        );
        assert_eq!(
            normalize_windows_reparse_target(Path::new(r"..\v22")),
            Some(PathBuf::from(r"..\v22"))
        );
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn effective_path_string_gates_reparse_expansion_and_resolves_fnm_junction_under_rg() {
        use std::os::windows::process::CommandExt;
        use windows::Win32::System::SystemServices::PROCESS_MITIGATION_REDIRECTION_TRUST_POLICY;
        use windows::Win32::System::Threading::{
            ProcessRedirectionTrustPolicy, SetProcessMitigationPolicy,
        };

        const CHILD_MODE: &str = "CC_SWITCH_TEST_EFFECTIVE_PATH_MODE";
        const CHILD_PATH_JUNCTION: &str = "CC_SWITCH_TEST_PATH_JUNCTION";
        const CHILD_PATH_REAL: &str = "CC_SWITCH_TEST_PATH_REAL";
        const CHILD_FNM_DEFAULT: &str = "CC_SWITCH_TEST_FNM_DEFAULT";
        const CHILD_FNM_REAL: &str = "CC_SWITCH_TEST_FNM_REAL";

        if let Some(mode) = std::env::var_os(CHILD_MODE) {
            let path_junction = std::env::var(CHILD_PATH_JUNCTION).unwrap();
            let path_real = std::env::var(CHILD_PATH_REAL).unwrap();
            let fnm_default = std::env::var(CHILD_FNM_DEFAULT).unwrap();
            let fnm_real = std::env::var(CHILD_FNM_REAL).unwrap();

            if mode == "rg" {
                let mut policy = PROCESS_MITIGATION_REDIRECTION_TRUST_POLICY::default();
                policy.Anonymous.Flags = 0x1;
                unsafe {
                    SetProcessMitigationPolicy(
                        ProcessRedirectionTrustPolicy,
                        &policy as *const _ as *const std::ffi::c_void,
                        std::mem::size_of::<PROCESS_MITIGATION_REDIRECTION_TRUST_POLICY>(),
                    )
                }
                .expect("SetProcessMitigationPolicy should succeed");
                assert!(crate::windows_launch_guard::is_redirection_trust_enforced());

                // Verify the fnm filter keeps the junction even when direct `dir.is_dir()`
                // on the junction returns false (ERROR_UNTRUSTED_MOUNT_POINT).
                let junction_path = PathBuf::from(&fnm_default);
                let real_path = PathBuf::from(&fnm_real);
                assert_eq!(
                    collect_existing_fnm_dirs_with(vec![junction_path.clone()], false, |p| {
                        p != junction_path && p.is_dir()
                    }),
                    ""
                );
                assert_eq!(
                    collect_existing_fnm_dirs_with(vec![junction_path.clone()], true, |p| {
                        p != junction_path && p.is_dir()
                    }),
                    fnm_default
                );
                assert!(real_path.is_dir());

                let effective = effective_path_string();
                let segments: Vec<&str> = effective.split(';').collect();
                let pos_path_real = segments
                    .iter()
                    .position(|s| s.eq_ignore_ascii_case(&path_real))
                    .expect("resolved PATH target should be present under RG");
                let pos_path_junction = segments
                    .iter()
                    .position(|s| s.eq_ignore_ascii_case(&path_junction))
                    .expect("original PATH junction should remain under RG");
                assert!(pos_path_real < pos_path_junction);

                let pos_fnm_real = segments
                    .iter()
                    .position(|s| s.eq_ignore_ascii_case(&fnm_real))
                    .expect("resolved fnm target should not be filtered out under RG");
                let pos_fnm_default = segments
                    .iter()
                    .position(|s| s.eq_ignore_ascii_case(&fnm_default))
                    .expect("fnm aliases\\default junction should not be filtered out under RG");
                assert!(pos_fnm_real < pos_fnm_default);
            } else {
                assert!(!crate::windows_launch_guard::is_redirection_trust_enforced());
                let effective = effective_path_string();
                let segments: Vec<&str> = effective.split(';').collect();
                assert!(
                    segments
                        .iter()
                        .any(|s| s.eq_ignore_ascii_case(&path_junction)),
                    "junction should remain in PATH without RedirectionGuard: {effective}"
                );
                assert!(
                    !segments.iter().any(|s| s.eq_ignore_ascii_case(&path_real)),
                    "resolved physical dir should not be prepended without RedirectionGuard: {effective}"
                );
                assert!(
                    segments
                        .iter()
                        .any(|s| s.eq_ignore_ascii_case(&fnm_default)),
                    "fnm junction should remain in PATH without RedirectionGuard: {effective}"
                );
                assert!(
                    !segments.iter().any(|s| s.eq_ignore_ascii_case(&fnm_real)),
                    "fnm physical dir should not be prepended without RedirectionGuard: {effective}"
                );
            }
            return;
        }

        let dir = tempfile::tempdir().expect("temp dir should be created");
        let path_real = dir.path().join("path_real");
        let path_junction = dir.path().join("path_junction");
        std::fs::create_dir_all(&path_real).unwrap();

        let fnm_dir = dir.path().join("fnm");
        let fnm_real = fnm_dir
            .join("node-versions")
            .join("v22.0.0")
            .join("installation");
        let fnm_aliases = fnm_dir.join("aliases");
        let fnm_default = fnm_aliases.join("default");
        std::fs::create_dir_all(&fnm_real).unwrap();
        std::fs::create_dir_all(&fnm_aliases).unwrap();

        for (junction, target) in [(&path_junction, &path_real), (&fnm_default, &fnm_real)] {
            let status = std::process::Command::new("cmd")
                .args(["/D", "/C", "mklink", "/J"])
                .arg(junction)
                .arg(target)
                .creation_flags(CREATE_NO_WINDOW)
                .status()
                .expect("mklink /J should execute");
            assert!(status.success(), "mklink /J failed: {status}");
        }

        let exe = std::env::current_exe().unwrap();
        for mode in ["normal", "rg"] {
            let output = std::process::Command::new(&exe)
                .args([
                    "--exact",
                    "commands::misc::tests::effective_path_string_gates_reparse_expansion_and_resolves_fnm_junction_under_rg",
                    "--nocapture",
                ])
                .env(CHILD_MODE, mode)
                .env("PATH", &path_junction)
                .env("FNM_DIR", &fnm_dir)
                .env(CHILD_PATH_JUNCTION, windows_shell_compatible_path(&path_junction))
                .env(CHILD_PATH_REAL, windows_shell_compatible_path(&path_real))
                .env(CHILD_FNM_DEFAULT, windows_shell_compatible_path(&fnm_default))
                .env(CHILD_FNM_REAL, windows_shell_compatible_path(&fnm_real))
                .output()
                .unwrap();
            assert!(output.status.success(), "mode={mode} failed: {output:?}");
            assert!(String::from_utf8_lossy(&output.stdout).contains("1 passed"));
        }
    }

    #[test]
    #[serial_test::serial]
    fn invalidate_manager_bin_cache_marks_entries_stale_without_dropping_paths() {
        let dir = tempfile::tempdir().unwrap();
        let custom_bin = dir.path().join("bin");
        std::fs::create_dir_all(&custom_bin).unwrap();
        let previous = MANAGER_BIN_CACHE.lock().unwrap().insert(
            "npm-prefix",
            ManagerBinEntry {
                started: std::time::Instant::now(),
                published: std::time::Instant::now(),
                ttl: MANAGER_BIN_CACHE_TTL,
                path: Some(custom_bin.clone()),
            },
        );

        invalidate_manager_bin_cache();

        assert!(manager_bin_paths().contains(&custom_bin));
        let ttl = MANAGER_BIN_CACHE
            .lock()
            .unwrap()
            .get("npm-prefix")
            .unwrap()
            .ttl;
        assert_eq!(ttl, std::time::Duration::ZERO);

        let mut cache = MANAGER_BIN_CACHE.lock().unwrap();
        match previous {
            Some(entry) => {
                cache.insert("npm-prefix", entry);
            }
            None => {
                cache.remove("npm-prefix");
            }
        }
    }

    #[test]
    fn tool_documents_install_channel_matches_official_catalog() {
        for (tool, channel, platform, expected) in [
            ("claude", "npm", "windows", true),
            ("claude", "scoop", "windows", true),
            ("claude", "winget", "windows", true),
            ("claude", "choco", "windows", false),
            ("codex", "scoop", "windows", true),
            ("codex", "winget", "windows", true),
            ("opencode", "vite", "macos", true),
            ("opencode", "vite", "windows", true),
            ("opencode", "choco", "windows", true),
            ("opencode", "scoop", "windows", true),
            ("opencode", "homebrew", "macos", true),
            ("openclaw", "bun", "macos", true),
            ("openclaw", "bun", "windows", false),
            ("openclaw", "nix", "linux", true),
            ("openclaw", "nix", "windows", false),
            ("mcode", "npm", "windows", true),
            ("mcode", "bun", "macos", false),
            ("mcode", "pnpm", "windows", false),
            ("dsh", "yarn", "macos", false),
            ("dsh", "bun", "windows", true),
            ("hermes", "nix", "macos", true),
            ("hermes", "npm", "macos", false),
            ("agy", "homebrew", "macos", true),
            ("agy", "homebrew", "linux", false),
            ("agy", "npm", "windows", false),
            ("omp", "scoop", "windows", false),
            ("omp", "nix", "linux", true),
            ("omp", "mise", "macos", true),
            ("omp", "mise", "windows", false),
            ("gemini", "macports", "macos", true),
            ("gemini", "macports", "linux", false),
            ("copilot", "winget", "windows", true),
            ("copilot", "msi", "windows", true),
            ("copilot", "msi", "macos", false),
            ("claude", "msi", "windows", false),
            ("copilot", "homebrew", "macos", true),
            ("copilot", "homebrew", "linux", true),
            ("copilot", "homebrew", "windows", false),
        ] {
            assert_eq!(
                tool_documents_install_channel(tool, channel, platform),
                expected,
                "{tool} {channel} {platform}"
            );
        }
    }
}
