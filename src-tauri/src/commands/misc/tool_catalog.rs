//! CLI tool catalog, version probing and uninstall/update planning.

#[allow(unused_imports)]
use super::*;

#[derive(serde::Serialize)]
pub struct ToolVersion {
    pub(crate) name: String,
    pub(crate) version: Option<String>,
    pub(crate) latest_version: Option<String>, // 新增字段：最新版本
    pub(crate) error: Option<String>,
    /// 已定位到可执行文件、但 `--version` 报错退出（装了却跑不起来，如 Node 版本不达标）。
    /// 供前端区分"未安装"与"已安装·无法运行"，无需匹配 error 文案反推语义。
    pub(crate) installed_but_broken: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) desktop_installation: Option<crate::codex_config::CodexDesktopInstallation>,
    pub(crate) desktop_managed: bool,
    /// 工具运行环境: "windows", "wsl", "macos", "linux", "unknown"
    pub(crate) env_type: String,
    /// 当 env_type 为 "wsl" 时，返回该工具绑定的 WSL distro（用于按 distro 探测 shells）
    pub(crate) wsl_distro: Option<String>,
    /// 有新版本、但新版本要求的 Node 比这处安装用的新：前端不给升级按钮，提示先升级 Node。
    pub(crate) update_blocked_by_node: Option<tool_node_requirement::NodeRequirementGap>,
    pub(crate) manual_update_only: bool,
}

/// 「应用」页管理的一个 CLI 工具。新增工具只在 `TOOLS` 里加一项。
pub(crate) struct ToolSpec {
    pub(crate) id: &'static str,
    pub(crate) display_name: &'static str,
    /// npm 上的包名：版本检查、Node 要求检查、锚定升级与卸载都读它。
    /// hermes 走自己的 CLI/installer，agy 不在 npm。
    pub(crate) npm_package: Option<&'static str>,
    /// `npm i -g` 能否装上它。omp 的入口是 bun 脚本，npm 装上也跑不起来。
    pub(crate) npm_installable: bool,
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
    pub(crate) npm_install_args: &'static str,
    /// 工具自带的升级子命令。
    ///
    /// `omp update` 自己识别 brew / mise / nix / bun / npm / 预编译二进制并照原渠道升级，
    /// 非 TTY 下不询问，失败退出码非 0；Nix 安装它只打印提示就 exit 0，见
    /// `anchored_command_from_paths` 的 Nix 门控。
    /// MiniMax Code 虽有 `mcode update`，却刻意不填：它在 stdin/stdout 非 TTY 时只打印
    /// "No interactive confirmation is available" 就 exit 0、并不安装。静默 lifecycle 的
    /// `cmd.output()` 正是非 TTY，填上会让 `mcode update || <fallback>` 的兜底永不触发。
    pub(crate) official_update_args: Option<&'static str>,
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
    pub(crate) npm_prerelease_tags: &'static [&'static str],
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

    pub(crate) fn npm_install_command(&self) -> Option<String> {
        let package = self.npm_package.filter(|_| self.npm_installable)?;
        Some(format!(
            "npm i -g {package}@latest{}",
            self.npm_install_args
        ))
    }
}

/// 不认识的工具名：没有 npm 包、没有自升级命令。
pub(crate) static UNKNOWN_TOOL: ToolSpec = ToolSpec::not_on_npm("", "Unknown");

pub(crate) const OPENCODE_V2_NPM_PACKAGE: &str = "@opencode/cli";
pub(crate) const KIMI_V2_NPM_PACKAGE: &str = "@moonshot-ai/kimi";

/// 顺序即「应用」页与批量安装 / 升级的顺序。
pub(crate) static TOOLS: [ToolSpec; 17] = [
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
    ToolSpec::npm("dsh", "DeepSeek Harness", "@deepseek-ai/dsh").npm_install_args(" --engine-strict"),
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
    ToolSpec::npm("codebuddy", "CodeBuddy CLI", "@tencent-ai/codebuddy-code")
        .official_update("update"),
    // Qoder CLI 国际版 / 国内版是两个不同的 CLI（`qodercli` / `qoderclicn`），同一个应用按
    // `qoderEdition` 只管其中一个。新装走官方原生 installer；旧的 npm 安装照常锚定升级。
    ToolSpec::npm("qoder", "Qoder CLI", "@qoder-ai/qodercli").official_update("update"),
    ToolSpec::npm("qodercn", "Qoder CLI CN", "@qodercn-ai/qoderclicn").official_update("update"),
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

pub(crate) fn known_tool(id: &str) -> Option<&'static ToolSpec> {
    TOOLS.iter().find(|tool| tool.id == id)
}

pub(crate) fn tool_spec(id: &str) -> &'static ToolSpec {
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
pub(crate) fn windows_shim_mentions_opencode_v2(bin_path: &str) -> bool {
    bin_path.to_ascii_lowercase().ends_with(".cmd")
        && std::fs::read_to_string(bin_path).is_ok_and(|shim| mentions_opencode_v2_package(&shim))
}

#[cfg(not(target_os = "windows"))]
pub(crate) fn windows_shim_mentions_opencode_v2(_bin_path: &str) -> bool {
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
pub(crate) fn tool_env_type_and_wsl_distro(tool: &str) -> (String, Option<String>) {
    if let Some(distro) = wsl_distro_for_tool(tool) {
        ("wsl".to_string(), Some(distro))
    } else {
        ("windows".to_string(), None)
    }
}

#[cfg(target_os = "macos")]
pub(crate) fn tool_env_type_and_wsl_distro(_tool: &str) -> (String, Option<String>) {
    ("macos".to_string(), None)
}

#[cfg(target_os = "linux")]
pub(crate) fn tool_env_type_and_wsl_distro(_tool: &str) -> (String, Option<String>) {
    ("linux".to_string(), None)
}

#[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
pub(crate) fn tool_env_type_and_wsl_distro(_tool: &str) -> (String, Option<String>) {
    ("unknown".to_string(), None)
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
pub(crate) struct ToolLifecycleCoordinator {
    pub(crate) tools: HashMap<&'static str, Arc<tokio::sync::Mutex<()>>>,
    pub(crate) execution: Arc<tokio::sync::Mutex<()>>,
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
    pub(crate) async fn run<F>(&self, tools: Vec<&'static str>, operation: F) -> Result<(), String>
    where
        F: FnOnce(&[&str]) -> Result<(), String> + Send + 'static,
    {
        self.run_with_queue_notice(tools, || {}, operation).await
    }

    /// 按工具加锁后串行执行 `operation`；要等前一个工具的写入结束时先调用
    /// `on_queued`，让界面显示「排队中」而不是一直转圈。
    pub(crate) async fn run_with_queue_notice<Q, F>(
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
            operation(&tools)
        })
        .await
        .map_err(|e| format!("tool lifecycle task join error: {e}"))?
    }
}

pub(crate) static TOOL_LIFECYCLE: LazyLock<ToolLifecycleCoordinator> =
    LazyLock::new(ToolLifecycleCoordinator::default);

/// Display-only plan. Execution regenerates it under the lifecycle lock and rejects changes.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ToolUninstallPlan {
    pub(crate) tool: String,
    pub(crate) path: String,
    pub(crate) real_path: String,
    pub(crate) command: String,
    pub(crate) native: bool,
    pub(crate) wsl_distro: Option<String>,
}

/// One installation offered in the uninstall dialog: a plan, or why it must be removed manually.
#[derive(Debug, serde::Serialize)]
pub struct ToolUninstallCandidate {
    #[serde(flatten)]
    pub(crate) install: ToolInstallation,
    pub(crate) plan: Option<ToolUninstallPlan>,
    pub(crate) unavailable_reason: Option<String>,
    /// A copy the tool's own updater recreates (Grok in npm mode), so removing it alone is temporary.
    pub(crate) reinstalled_by_updater: bool,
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
    pub(crate) tool: String,
    pub(crate) path: String,
    pub(crate) real_path: String,
    pub(crate) version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) target_version: Option<String>,
    pub(crate) source: String,
    pub(crate) command: String,
}

#[derive(serde::Serialize)]
pub struct ToolInstallationUpdate {
    pub(crate) installation: ToolInstallation,
    pub(crate) real_path: PathBuf,
    pub(crate) package_version: Option<String>,
    pub(crate) latest_version: Option<String>,
    pub(crate) update_blocked_by_node: Option<tool_node_requirement::NodeRequirementGap>,
    pub(crate) plan: Option<ToolUpdatePlan>,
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
    let installs = tokio::task::spawn_blocking(move || {
        enumerate_tool_installations_at(&selected, path.as_deref())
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
            .collect::<Vec<_>>()
    })
    .await
    .map_err(|error| error.to_string())?;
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
                        if plan.source == "npm"
                            && tool_version::compare_semver(current, target)
                                == Some(std::cmp::Ordering::Less) =>
                    {
                        tool_node_requirement::selected_npm_update_node_gap(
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
pub(crate) fn matching_tool_update_plan(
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

pub(crate) fn checked_tool_update_command(
    tool: &str,
    confirmed: &ToolUpdatePlan,
) -> Result<String, String> {
    let installs = enumerate_tool_installations(tool);
    let plan = matching_tool_update_plan(tool, &installs, confirmed).ok_or(
        "Installation changed since the update preview. Check installations and confirm again.",
    )?;
    #[cfg(target_os = "windows")]
    return Ok(format!(
        "@chcp 65001>nul\r\n@echo off\r\n{}\r\nexit /b %errorlevel%",
        windows_wrap_batch_command(&plan.command)
    ));
    #[cfg(not(target_os = "windows"))]
    Ok(format!("set -e\n{}", plan.command))
}
