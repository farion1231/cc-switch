use super::*;

/// 获取单个工具的版本信息（内部实现）
/// 本机工具的版本（只探测本地，不联网）。
fn probe_local_version(
    tool: &str,
    wsl_distro: Option<&str>,
    wsl_shell: Option<&str>,
    wsl_shell_flag: Option<&str>,
) -> ShellProbe {
    if let Some(distro) = wsl_distro {
        try_get_version_wsl(tool, distro, wsl_shell, wsl_shell_flag)
    } else {
        #[cfg(target_os = "windows")]
        {
            // Probe the PATH-default entry (what `tool` resolves to in a
            // terminal) first, and only fall back to the directory scan when it
            // is genuinely absent (NotFound). Two goals:
            // 1. Keep the displayed "current version" aligned with the version
            //    the user actually runs — a stale shim in a hardcoded fallback
            //    dir (e.g. an old `%APPDATA%\npm`) must not override a newer
            //    PATH install (#4701: "updated but still shows the old version").
            // 2. Mirror the non-Windows structure (`try_get_version` →
            //    `scan_cli_version`).
            // `probe_path_default_version` executes only the real executable
            //    resolved by `where` (App Execution Aliases filtered out), so
            //    it never `cmd /C tool` into a protocol handler.
            match probe_path_default_version(tool) {
                ShellProbe::NotFound(_) => scan_cli_version(tool),
                found => found,
            }
        }

        #[cfg(not(target_os = "windows"))]
        {
            // PATH 第一个命令优先；只有它确实没装(NotFound)才去常见目录兜底扫描。
            match try_get_version(tool) {
                ShellProbe::NotFound(_) => scan_cli_version(tool),
                found => found,
            }
        }
    }
}

/// 本机实际安装的工具版本（和「关于」页探测的是同一个）；拿不到为 `None`。
pub(crate) fn local_tool_version(tool: &str) -> Option<String> {
    let (_, wsl_distro) = tool_env_type_and_wsl_distro(tool);
    match probe_local_version(tool, wsl_distro.as_deref(), None, None) {
        ShellProbe::Found(version) => Some(version),
        _ => None,
    }
}

pub(super) async fn get_single_tool_version_impl(
    tool: &str,
    wsl_shell: Option<&str>,
    wsl_shell_flag: Option<&str>,
) -> ToolVersion {
    debug_assert!(
        known_tool(tool).is_some(),
        "unexpected tool name in get_single_tool_version_impl: {tool}"
    );

    // 使用全局 HTTP 客户端（已包含代理配置）
    let client = crate::proxy::http_client::get();

    // 1. 本地版本（`where` + `--version` 子进程，阻塞）放进 blocking 线程池，
    //    与 latest 的网络请求并发：总耗时取两者较慢者，而不是相加；也不再占住
    //    async worker 线程，拖慢同时进行的其它工具的探测与 IPC。
    let local_probe = {
        let tool_owned = tool.to_string();
        let wsl_shell = wsl_shell.map(str::to_string);
        let wsl_shell_flag = wsl_shell_flag.map(str::to_string);
        tokio::task::spawn_blocking(move || {
            // 判断该工具的运行环境 & WSL distro（如有）
            let (env_type, wsl_distro) = tool_env_type_and_wsl_distro(&tool_owned);
            let probe = probe_local_version(
                &tool_owned,
                wsl_distro.as_deref(),
                wsl_shell.as_deref(),
                wsl_shell_flag.as_deref(),
            );
            // 读文件、找默认安装都会阻塞，和本地探测放在同一个线程里
            let update_channel = (tool_owned == "claude")
                .then(|| claude_effective_update_channel(wsl_distro.is_some()))
                .flatten();
            (env_type, wsl_distro, probe, update_channel)
        })
    };
    let (local_probe, prefetched) = tokio::join!(local_probe, prefetch_latest(&client, tool));
    let (env_type, wsl_distro, probe, update_channel) = match local_probe {
        Ok(result) => result,
        Err(e) => {
            let (env_type, wsl_distro) = tool_env_type_and_wsl_distro(tool);
            (
                env_type,
                wsl_distro,
                ShellProbe::NotFound(format!("version probe task failed: {e}")),
                None,
            )
        }
    };

    let (local_version, local_error, installed_but_broken) = match probe {
        ShellProbe::Found(v) => (Some(v), None, false),
        ShellProbe::FoundButFailed(e) => (None, Some(e), true),
        // 纯粹没装不带 error：版本列已显示「未安装」，再显示一行英文原因是重复的。
        // WSL 的 shell 参数非法、执行失败等其它原因仍照常上报。
        ShellProbe::NotFound(e) if e.ends_with(NOT_INSTALLED) => (None, None, false),
        ShellProbe::NotFound(e) => (None, Some(e), false),
    };

    // 2. 远程最新版本：网络部分已与本地探测并发拉回，这里只按本地版本做挑选 / 兜底
    //    （npm 工具在本地领先 latest 时按预发布通道补选，见 ToolSpec::npm_prerelease_tags）
    let local = local_version.as_deref();
    let latest_version =
        resolve_latest(&client, tool, prefetched, local, update_channel.as_deref()).await;

    // 3. 有新版本时，看新版本要求的 Node 与这处安装用的对不对得上
    let update_blocked_by_node = match (local, latest_version.as_deref()) {
        (Some(local), Some(latest))
            if compare_semver(local, latest) == Some(std::cmp::Ordering::Less) =>
        {
            tool_node_requirement::update_node_gap(&client, tool, latest).await
        }
        _ => None,
    };

    ToolVersion {
        name: tool.to_string(),
        version: local_version,
        latest_version,
        error: local_error,
        installed_but_broken,
        env_type,
        wsl_distro,
        update_blocked_by_node,
    }
}

/// 解析 "2.1.156" / "2.1.156-beta.1" → (主版本三段, 预发布段)。无法解析返回 None。
/// 与前端 `src/lib/version.ts` 的 parseVersion 语义对称(跨语言各实现一份)。
/// patch 用 u64 以容纳 codex 的 `0.1.2505172116` 时间戳式版本而不溢出。
pub(super) fn parse_semver(v: &str) -> Option<([u64; 3], Vec<String>)> {
    let v = v.trim();
    // `+local` 段命中开发构建形态(git describe `238.g<sha>`,或含 canary /
    // nightly / dev 等开发通道标识,如 Hermes main/canary 自报的
    // `0.22.1+238.g<sha>`)时,版本号可能低于最新 release、内容反而更新,与
    // release 不可比 —— 返回 None,调用方据此保守处理。普通 semver build
    // metadata(如 `1.0.0+linux.1`)按 semver 规范忽略后照常比较。
    if let Some((_, local)) = v.split_once('+') {
        if is_dev_local(local) {
            return None;
        }
    }
    let core_and_pre = v.split('+').next().unwrap_or("");
    let (core, pre) = match core_and_pre.split_once('-') {
        Some((c, p)) => (c, Some(p)),
        None => (core_and_pre, None),
    };
    let mut parts = core.split('.');
    let major = parts.next()?.parse::<u64>().ok()?;
    let minor = parts.next()?.parse::<u64>().ok()?;
    let patch = parts.next()?.parse::<u64>().ok()?;
    if parts.next().is_some() {
        return None; // 多于三段,非法
    }
    let pre_segments = pre
        .map(|p| p.split('.').map(|s| s.to_string()).collect())
        .unwrap_or_default();
    Some(([major, minor, patch], pre_segments))
}

/// local version 段的开发构建形态:git describe(`238.g<sha>`)或常见开发通道标识
/// (canary / nightly / dev / dirty / snapshot)。普通 semver build metadata
/// (如 `linux.1`)不命中 —— 与前端 `src/lib/version.ts` 的 DEV_LOCAL_RE 语义对称。
static DEV_LOCAL_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^\d+\.g[0-9a-f]{4,}|(^|\.)(canary|nightly|dev|dirty|snapshot)(\.|$)")
        .expect("Invalid dev-local regex")
});

fn is_dev_local(local: &str) -> bool {
    DEV_LOCAL_RE.is_match(local)
}

/// 比较两个版本号(遵循 semver:主版本三段优先;core 相等时有预发布 < 无预发布;
/// 预发布段逐段比 —— 数字段按数值、数字段 < 非数字段、非数字段按 ASCII、前缀相同
/// 则段更多者更大)。任一无法解析返回 None,调用方据此保守处理。
pub(super) fn compare_semver(a: &str, b: &str) -> Option<std::cmp::Ordering> {
    use std::cmp::Ordering;
    let (ac, ap) = parse_semver(a)?;
    let (bc, bp) = parse_semver(b)?;
    for i in 0..3 {
        match ac[i].cmp(&bc[i]) {
            Ordering::Equal => continue,
            other => return Some(other),
        }
    }
    match (ap.is_empty(), bp.is_empty()) {
        (true, true) => return Some(Ordering::Equal),
        (true, false) => return Some(Ordering::Greater),
        (false, true) => return Some(Ordering::Less),
        (false, false) => {}
    }
    for (x, y) in ap.iter().zip(bp.iter()) {
        let ord = match (x.parse::<u64>(), y.parse::<u64>()) {
            (Ok(xv), Ok(yv)) => xv.cmp(&yv),
            (Ok(_), Err(_)) => Ordering::Less, // 数字段 < 非数字段
            (Err(_), Ok(_)) => Ordering::Greater,
            (Err(_), Err(_)) => x.as_str().cmp(y.as_str()),
        };
        if ord != Ordering::Equal {
            return Some(ord);
        }
    }
    Some(ap.len().cmp(&bp.len()))
}

/// 从一次 registry 请求得到的完整 dist-tags 出发,挑选要展示的"最新版本"。
///
/// 规则:默认就是 `latest`;仅当本地版本已**严格领先** `latest`(说明用户主动在
/// 抢先通道)时,才把 `prerelease_tags` 指向的版本纳入比较,取其中能被解析、且
/// 高于 `latest` 的最高者。无法解析或不高于 latest 的脏 tag 一律落选。
fn pick_latest_version(
    dist_tags: &serde_json::Map<String, serde_json::Value>,
    prerelease_tags: &[&str],
    local_version: Option<&str>,
) -> Option<String> {
    use std::cmp::Ordering;
    let latest = dist_tags.get("latest").and_then(|v| v.as_str())?;

    // 本地是否严格领先 latest;任一无法解析则按"未领先"保守处理(只看 latest)。
    let local_ahead = local_version
        .and_then(|local| compare_semver(local, latest))
        .map(|ord| ord == Ordering::Greater)
        .unwrap_or(false);
    if prerelease_tags.is_empty() || !local_ahead {
        return Some(latest.to_string());
    }

    let mut best = latest.to_string();
    for tag in prerelease_tags {
        if let Some(candidate) = dist_tags.get(*tag).and_then(|v| v.as_str()) {
            if compare_semver(candidate, &best) == Some(Ordering::Greater) {
                best = candidate.to_string();
            }
        }
    }
    Some(best)
}

/// npm 包 dist-tags 专用端点的 URL。
///
/// 该端点的响应体就是 dist-tags 对象本身(几十到几千字节);而 `/{package}` 返回的是
/// 含每个历史版本元数据的完整 packument,codex / opencode / openclaw 这类高频发版的包
/// 已有十几到二十几 MB,一次刷新要下几十 MB(#7339)。scoped 包名的 `/` 按 registry
/// 约定转义成 `%2f`。
fn npm_dist_tags_url(package: &str) -> String {
    format!(
        "https://registry.npmjs.org/-/package/{}/dist-tags",
        package.replace('/', "%2f")
    )
}

/// 拉取 npm 包的完整 dist-tags(单次请求即含 latest/next/beta/...)。
///
/// 与 GitHub / PyPI 两条来源一样套 `LATEST_PROBE_TIMEOUT`:取不到就返回 None,由调用方
/// 显示「未知」,而不是沿用全局客户端的 600s 总超时让卡片一直「加载中」。包不存在时
/// 端点返回 404 与一个 JSON 字符串体,解析成 Map 失败,同样落到 None。
pub(super) async fn fetch_npm_dist_tags(
    client: &reqwest::Client,
    package: &str,
) -> Option<serde_json::Map<String, serde_json::Value>> {
    let resp = client
        .get(npm_dist_tags_url(package))
        .timeout(LATEST_PROBE_TIMEOUT)
        .send()
        .await
        .ok()?;
    resp.json::<serde_json::Map<String, serde_json::Value>>()
        .await
        .ok()
}

/// latest 查询中不依赖本地版本的网络部分，可与本地 `--version` 探测并发进行。
enum PrefetchedLatest {
    /// npm dist-tags：选哪个 tag 要看本地版本，等本地探测结束后由 `resolve_latest` 定。
    Npm(Option<serde_json::Map<String, serde_json::Value>>),
    /// OpenCode 1.x（`opencode-ai`）与 2.x（`@opencode/cli`）两条线的 dist-tags，并发拉回，
    /// 等本地版本出来再按主版本挑（见 `misc::OPENCODE_V2_NPM`）。
    OpenCode {
        v1: Option<serde_json::Map<String, serde_json::Value>>,
        v2: Option<serde_json::Map<String, serde_json::Value>>,
    },
    /// Hermes 的 GitHub Release；取不到时再按本地版本走 PyPI 兜底。
    Hermes(Option<String>),
    Resolved(Option<String>),
}

async fn prefetch_latest(client: &reqwest::Client, tool: &str) -> PrefetchedLatest {
    match (tool, tool_spec(tool).npm_package) {
        ("hermes", _) => PrefetchedLatest::Hermes(
            fetch_github_latest_version(client, "NousResearch/hermes-agent").await,
        ),
        ("agy", _) => PrefetchedLatest::Resolved(fetch_agy_latest_version(client).await),
        ("step", _) => PrefetchedLatest::Resolved(fetch_step_latest_version(client).await),
        ("opencode", Some(package)) => {
            let (v1, v2) = tokio::join!(
                fetch_npm_dist_tags(client, package),
                fetch_npm_dist_tags(client, OPENCODE_V2_NPM.name),
            );
            PrefetchedLatest::OpenCode { v1, v2 }
        }
        (_, Some(package)) => PrefetchedLatest::Npm(fetch_npm_dist_tags(client, package).await),
        (_, None) => PrefetchedLatest::Resolved(None),
    }
}

/// 结合本地版本得出要展示的"最新版本"。
///
/// npm 工具取 `latest`,本地版本领先时按工具的预发布通道(见 `ToolSpec::npm_prerelease_tags`)
/// 补选 —— 复用同一次 registry 响应,无额外请求;OpenCode 按本地主版本在 1.x / 2.x 两个包里挑,
/// 1.x 取不到时退到 GitHub。
/// Hermes 以 GitHub Releases 为主、PyPI 兜底:
/// cc-switch 安装/升级 Hermes 走的是官方 install.sh（`git clone` main 分支）与
/// `hermes update`（`git pull`），整条链路与 PyPI 无关；而 PyPI 的 `hermes-agent`
/// 自 0.19.0（2026-07-20）起停更，上游只在 GitHub Releases 发版
/// （#6475 / #6618 / #7033：「最新版本」长期停在 0.19.0、比当前还旧、升级按钮不出现）。
/// 仅当 GitHub 不可达或被限流时才退到 PyPI，且该值已被本地超过时不展示，宁可显示未知。
/// Claude Code 另按用户选的更新通道挑（见 `pick_claude_latest_version`）。
async fn resolve_latest(
    client: &reqwest::Client,
    tool: &str,
    prefetched: PrefetchedLatest,
    local_version: Option<&str>,
    update_channel: Option<&str>,
) -> Option<String> {
    match prefetched {
        PrefetchedLatest::Npm(dist_tags) if tool == "claude" => dist_tags
            .and_then(|tags| pick_claude_latest_version(&tags, update_channel, local_version)),
        PrefetchedLatest::Npm(dist_tags) => dist_tags.and_then(|tags| {
            pick_latest_version(&tags, tool_spec(tool).npm_prerelease_tags, local_version)
        }),
        PrefetchedLatest::OpenCode { v1, v2 } => {
            let picked = pick_opencode_latest(v1.as_ref(), v2.as_ref(), local_version);
            // GitHub 的 releases/latest 标在 1.x 上，只能给 1.x 兜底。
            if picked.is_none() && !local_version.is_some_and(is_opencode_v2_version) {
                fetch_github_latest_version(client, "anomalyco/opencode").await
            } else {
                picked
            }
        }
        PrefetchedLatest::Hermes(Some(version)) => Some(version),
        PrefetchedLatest::Hermes(None) => drop_latest_behind_local(
            fetch_pypi_latest_version(client, "hermes-agent").await,
            local_version,
        ),
        PrefetchedLatest::Resolved(version) => version,
    }
}

/// Claude Code 在 `settings.json` 里选的自动更新通道（`autoUpdatesChannel`）。
fn claude_update_channel() -> Option<String> {
    let text = std::fs::read_to_string(crate::config::get_claude_settings_path()).ok()?;
    let settings: serde_json::Value = serde_json::from_str(&text).ok()?;
    settings
        .get("autoUpdatesChannel")?
        .as_str()
        .map(|channel| channel.trim().to_ascii_lowercase())
}

/// 升级时真正起作用的 Claude 更新通道。Homebrew 装的升级走 `brew upgrade`，不看通道，
/// 返回 `None` 让它仍按 latest 比。WSL 里的那处不归本机 Homebrew 管，不查。
fn claude_effective_update_channel(in_wsl: bool) -> Option<String> {
    let channel = claude_update_channel()?;
    if channel == "stable" && !in_wsl && claude_is_brew_managed() {
        return None;
    }
    Some(channel)
}

/// 命令行里默认那个 `claude` 是不是 Homebrew 装的。Windows 没有 Homebrew。
#[cfg(target_os = "windows")]
fn claude_is_brew_managed() -> bool {
    false
}

/// 命令行里默认那个 `claude` 是不是 Homebrew 装的。
#[cfg(not(target_os = "windows"))]
fn claude_is_brew_managed() -> bool {
    locate_default_tool(
        "claude",
        CommandDeadline::from_timeout(Some(INSTALL_PROBE_TIMEOUT)),
    )
    .ok()
    .map(|path| std::fs::canonicalize(&path).unwrap_or(path))
    .is_some_and(|real| is_brew_managed_path(&real.to_string_lossy()))
}

/// Claude Code 要展示的最新版。用户选了 stable 通道时，`claude update` 只装 `stable`
/// 那个 tag；拿 `latest` 比会一直提示「可更新」，点了却不变（#7102）。
fn pick_claude_latest_version(
    dist_tags: &serde_json::Map<String, serde_json::Value>,
    channel: Option<&str>,
    local_version: Option<&str>,
) -> Option<String> {
    if channel == Some("stable") {
        if let Some(stable) = dist_tags.get("stable").and_then(|v| v.as_str()) {
            return Some(stable.to_string());
        }
    }
    pick_latest_version(
        dist_tags,
        tool_spec("claude").npm_prerelease_tags,
        local_version,
    )
}

/// OpenCode 的「最新版本」跟着本地那条线走：装的是 2.x 看 `@opencode/cli`，否则（含没装、
/// 版本认不出）看 1.x 的 `opencode-ai`。2.x 用户若拿 1.x 的 latest 比，永远「已是最新」。
fn pick_opencode_latest(
    v1: Option<&serde_json::Map<String, serde_json::Value>>,
    v2: Option<&serde_json::Map<String, serde_json::Value>>,
    local_version: Option<&str>,
) -> Option<String> {
    if local_version.is_some_and(is_opencode_v2_version) {
        return v2.and_then(|tags| pick_latest_version(tags, &[], local_version));
    }
    v1.and_then(|tags| {
        pick_latest_version(
            tags,
            tool_spec("opencode").npm_prerelease_tags,
            local_version,
        )
    })
}

/// 版本探测请求的请求级超时。全局客户端是给代理转发用的（总超时 600s / 连接 30s），
/// 探测 latest 若沿用它，api.github.com / pypi.org 被阻断或握手后挂起时，Hermes 卡片
/// 与「刷新 / 全部升级」按钮会一直等；探测拿不到就退到下一来源或显示未知即可。
pub(super) const LATEST_PROBE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(15);

/// Helper function to fetch latest version from GitHub releases
/// Antigravity CLI 的 installer 和自升级共用的发布清单：`manifests/<平台>.json` 的 `version`。
async fn fetch_agy_latest_version(client: &reqwest::Client) -> Option<String> {
    let os = match std::env::consts::OS {
        "macos" => "darwin",
        "linux" => "linux",
        "windows" => "windows",
        _ => return None,
    };
    let arch = match std::env::consts::ARCH {
        "x86_64" => "amd64",
        "aarch64" => "arm64",
        _ => return None,
    };
    let url = format!(
        "https://antigravity-cli-auto-updater-974169037036.us-central1.run.app/manifests/{os}_{arch}.json"
    );
    let resp = client
        .get(&url)
        .timeout(LATEST_PROBE_TIMEOUT)
        .send()
        .await
        .ok()?
        .error_for_status()
        .ok()?;
    let json = resp.json::<serde_json::Value>().await.ok()?;
    json.get("version")
        .and_then(|v| v.as_str())
        .and_then(release_display_version)
}

/// Step Code 官方发布清单（与 `install.sh` / `install.ps1` / `step update` 共用）的 `version` 字段。
const STEP_LATEST_MANIFEST_URL: &str = "https://static-openapi.stepfun.com/stepcode/latest.json";

fn step_release_version_from_json(json: &serde_json::Value) -> Option<String> {
    let raw = json.get("version")?.as_str()?.trim();
    let normalized = raw.strip_prefix("refs/tags/").unwrap_or(raw);
    let normalized = normalized
        .strip_prefix("step-v")
        .or_else(|| normalized.strip_prefix('v'))
        .unwrap_or(normalized);
    release_display_version(normalized)
}

async fn fetch_step_latest_version(client: &reqwest::Client) -> Option<String> {
    let resp = client
        .get(STEP_LATEST_MANIFEST_URL)
        .timeout(LATEST_PROBE_TIMEOUT)
        .send()
        .await
        .ok()?
        .error_for_status()
        .ok()?;
    let json = resp.json::<serde_json::Value>().await.ok()?;
    step_release_version_from_json(&json)
}

async fn fetch_github_latest_version(client: &reqwest::Client, repo: &str) -> Option<String> {
    let url = format!("https://api.github.com/repos/{repo}/releases/latest");
    let resp = client
        .get(&url)
        .header("User-Agent", "cc-switch")
        .header("Accept", "application/vnd.github+json")
        .timeout(LATEST_PROBE_TIMEOUT)
        .send()
        .await
        .ok()?;
    let json = resp.json::<serde_json::Value>().await.ok()?;
    github_release_version_from_json(&json)
}

/// 从 GitHub latest release 的 JSON 中提取展示用版本号。
///
/// 优先取 release `name` 里能解析为语义版本的数字，其次才是 `tag_name`（去 `v` 前缀）：
/// Hermes 的 tag 是日历式（`v2026.8.31`），CLI 自报的语义版本 `0.21.0` 只出现在
/// name（"Hermes Agent v0.21.0 (v2026.8.31)"）里。两条路都经 `release_display_version`
/// 过滤——日历式数字若被当成版本号，前端三段解析会成功（2026 > 0）并永久判定
/// "有可用更新"，点升级后版本不变又触发"版本未变"误报；拿不到语义版本宁可返回
/// None，让调用方退到别的来源。限流（403 JSON 只有 message）同样落到 None。
fn github_release_version_from_json(json: &serde_json::Value) -> Option<String> {
    let from_name = json
        .get("name")
        .and_then(|v| v.as_str())
        .and_then(|name| release_display_version(&extract_version(name)));
    from_name.or_else(|| {
        json.get("tag_name")
            .and_then(|v| v.as_str())
            .and_then(|tag| release_display_version(tag.strip_prefix('v').unwrap_or(tag)))
    })
}

/// 只接受能按语义版本解析、且首段不像年份（< 1000）的字符串作展示版本。
fn release_display_version(candidate: &str) -> Option<String> {
    match parse_semver(candidate) {
        Some(([major, ..], _)) if major < 1000 => Some(candidate.to_string()),
        _ => None,
    }
}

/// 兜底来源给出的 latest 若已被本地版本严格超过，则不展示（返回 None）——
/// 展示一个比当前还旧的"最新版本"只会复现用户报告的"最新 < 当前"矛盾。
/// 任一侧无法解析时按"未领先"保守处理，照常展示。
fn drop_latest_behind_local(latest: Option<String>, local_version: Option<&str>) -> Option<String> {
    let latest = latest?;
    let local_leads = local_version
        .and_then(|local| compare_semver(local, &latest))
        .is_some_and(|ord| ord == std::cmp::Ordering::Greater);
    (!local_leads).then_some(latest)
}

/// Helper function to fetch latest version from PyPI
async fn fetch_pypi_latest_version(client: &reqwest::Client, package: &str) -> Option<String> {
    let url = format!("https://pypi.org/pypi/{package}/json");
    match client.get(&url).timeout(LATEST_PROBE_TIMEOUT).send().await {
        Ok(resp) => {
            if let Ok(json) = resp.json::<serde_json::Value>().await {
                json.get("info")
                    .and_then(|info| info.get("version"))
                    .and_then(|v| v.as_str())
                    .map(|s| s.to_string())
            } else {
                None
            }
        }
        Err(_) => None,
    }
}

/// 预编译的版本号正则表达式。末尾的 `(\+[\w.-]+)?` 保留 PEP 440 local version
/// 段(git describe 风格,如 Hermes main/canary 开发构建 `0.22.1+238.g<sha>`),
/// 让前端能据此识别开发构建,避免把"版本号更低但内容更新"误报成"有新版本"。
pub(super) static VERSION_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\d+\.\d+\.\d+(-[\w.]+)?(\+[\w.-]+)?").expect("Invalid version regex")
});

/// WSL 版本探测载荷先打印的哨兵。用户 shell 的启动文件（Ubuntu 的 update-motd、
/// `/etc/bash.bashrc` 的 sudo 提示、nvm 的 `Using Node vX.Y.Z` 等）输出都在它前面，
/// 解析时只看它之后的内容（#7347）。
#[cfg_attr(not(windows), allow(dead_code))]
const VERSION_PROBE_SENTINEL: &str = "__CCSWITCH_VERSION__";

/// 版本探测交给用户 shell 执行的命令：先打哨兵，再跑 `--version`。
/// 不含单引号，可以直接嵌进外层 `'...'`。
#[cfg_attr(not(windows), allow(dead_code))]
fn version_probe_payload(tool: &str) -> String {
    format!("echo {VERSION_PROBE_SENTINEL}; {tool} --version")
}
/// 取哨兵**最后一次**出现之后的输出。
///
/// 取最后一次：兜底链 `-lic || -lc || -c` 失败重试时会多次打印哨兵。
/// 按子串而非整行查找：OSC 序列可能没有换行、直接粘在哨兵前面。
/// 找不到哨兵（shell 在执行载荷之前就失败）时原样返回，保持原有行为。
#[cfg_attr(not(windows), allow(dead_code))]
fn after_version_sentinel(output: &str) -> &str {
    match output.rfind(VERSION_PROBE_SENTINEL) {
        Some(i) => output[i + VERSION_PROBE_SENTINEL.len()..].trim(),
        None => output,
    }
}

/// 判断 shell 输出是否表示"找不到该命令"。
/// 只认各 shell 的固定格式，避免把工具自身的 `module not found` 之类错误当成没装：
/// bash/zsh `command not found`，dash/sh `<tool>: not found`，fish `Unknown command`。
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
fn is_shell_command_missing(err: &str, tool: &str) -> bool {
    err.contains("command not found")
        || err.contains(&format!("{tool}: not found"))
        || err.contains("Unknown command")
}

/// 从版本输出中提取纯版本号
pub(super) fn extract_version(raw: &str) -> String {
    VERSION_RE
        .find(raw)
        .map(|m| m.as_str().to_string())
        .unwrap_or_else(|| raw.to_string())
}

/// `step` 在部分开发机 PATH 上会与 Smallstep CLI (`smallstep/cli`) 撞名：
/// Smallstep 的 `--version` 输出 `Smallstep CLI/<ver> (...)`，而 Step Code 输出纯 semver。
/// 拒绝 Smallstep 的输出，避免版本探测、安装枚举与卸载误认。
pub(super) fn is_foreign_tool_version_output(tool: &str, raw: &str) -> bool {
    tool == "step" && raw.to_ascii_lowercase().contains("smallstep")
}

/// 工具未安装时的统一错误文案；WSL 路径会再拼上 `[WSL:{distro}] ` 前缀。
pub(super) const NOT_INSTALLED: &str = "not installed or not executable";

/// 已定位到的可执行文件跑 `--version` 却什么都没输出时的诊断。文件在、拿不到版本，
/// 就是「装了但跑不起来」：安装位置列表照样会列出它，这里若报没装，同一行会既在
/// 「已安装」组里、又显示「未安装」和安装按钮。
pub(super) fn silent_version_probe_detail(status: std::process::ExitStatus) -> String {
    match status.code() {
        Some(0) => "`--version` printed nothing".to_string(),
        Some(code) => format!("`--version` exited with code {code} and printed nothing"),
        None => "`--version` was terminated and printed nothing".to_string(),
    }
}

/// 已定位到的可执行文件启动失败（文件损坏、被安全软件拦截、不是有效程序等）时的诊断。
pub(super) fn launch_failure_detail(tool_path: &Path, err: &std::io::Error) -> String {
    format!("failed to launch {}: {err}", tool_path.display())
}

/// CLI 版本探测的三态结果，跨平台统一各 probe（`try_get_version` /
/// `try_get_version_wsl` / `scan_cli_version`）的返回，进而在 `ToolVersion` 上给出
/// 结构化的 `installed_but_broken` 信号——避免前端靠匹配错误文案反推语义。
///
/// 关键区分"没装"与"装了但 `--version` 自身报错退出"（如工具要求更高的 Node 版本）：
/// 后者必须如实上报、不去别处捞旧版掩盖，否则"升级到新版却跑不起来"会被旧版盖住，
/// 表现为"升级成功但版本号不变"。
pub(super) enum ShellProbe {
    /// 成功拿到版本号
    Found(String),
    /// 可执行存在、但 `--version` 非零退出（携带诊断信息，如 stderr 末尾若干行）
    FoundButFailed(String),
    /// 没找到该命令（携带描述性消息，供 UI 展示）
    NotFound(String),
}

/// 在非 Windows 平台用用户 shell 执行 `{tool} --version` 探测版本。
///
/// Windows 不走此路径：`cmd /C {tool}` 可能误触发 App Execution Alias /
/// 协议处理器（曾导致 Windows 版整体被禁用），那里改由 `scan_cli_version`
/// 只执行已定位到的真实可执行文件。
#[cfg(not(target_os = "windows"))]
fn try_get_version(tool: &str) -> ShellProbe {
    use std::process::{Command, Stdio};
    let exe = super::tool_executable(tool);

    let output = {
        let shell = std::env::var("SHELL")
            .ok()
            .filter(|s| is_valid_shell(s))
            .unwrap_or_else(|| "sh".to_string());
        let flag = default_flag_for_shell(&shell);
        let mut cmd = Command::new(shell);
        cmd.arg(flag)
            .arg(format!("{exe} --version"))
            // 与 `resolve_path_default` 相同：交互式 shell（-lic）不能读到继承来的
            // stdin，也不能因持有控制终端被 SIGTTIN 停住（从终端启动时整个应用卡死）。
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        isolate_child_process_group(&mut cmd);
        cmd.spawn().map_err(|e| e.to_string()).and_then(|child| {
            wait_child_output(
                child,
                CommandDeadline::from_timeout(Some(INSTALL_PROBE_TIMEOUT)),
            )
        })
    };

    match output {
        Ok(out) => {
            let stdout = decode_command_output(&out.stdout).trim().to_string();
            let stderr = decode_command_output(&out.stderr).trim().to_string();
            if out.status.success() {
                let raw = if stdout.is_empty() { &stderr } else { &stdout };
                if raw.is_empty() || is_foreign_tool_version_output(tool, raw) {
                    ShellProbe::NotFound(NOT_INSTALLED.to_string())
                } else {
                    ShellProbe::Found(extract_version(raw))
                }
            } else {
                // exit 127 = shell 找不到命令（可放心 fallback 到搜索路径）；其它非零码
                // = 命令存在但 --version 自身报错退出，须如实上报、不 fallback 掩盖。
                let err = if stderr.is_empty() { stdout } else { stderr };
                if out.status.code() == Some(127)
                    || err.is_empty()
                    || is_foreign_tool_version_output(tool, &err)
                {
                    ShellProbe::NotFound(NOT_INSTALLED.to_string())
                } else {
                    ShellProbe::FoundButFailed(last_lines(err.trim(), 4))
                }
            }
        }
        Err(_) => ShellProbe::NotFound(NOT_INSTALLED.to_string()),
    }
}
#[cfg(target_os = "windows")]
fn try_get_version_wsl(
    tool: &str,
    distro: &str,
    force_shell: Option<&str>,
    force_shell_flag: Option<&str>,
) -> ShellProbe {
    use std::process::Command;

    // 防御性断言：tool 只能是预定义的值
    debug_assert!(known_tool(tool).is_some(), "unexpected tool name: {tool}");

    // 校验 distro 名称，防止命令注入
    if !is_valid_wsl_distro_name(distro) {
        return ShellProbe::NotFound(format!("[WSL:{distro}] invalid distro name"));
    }

    // 构建 Shell 脚本检测逻辑
    let (shell, flag, cmd) = if let Some(shell) = force_shell {
        // Defensive validation: never allow an arbitrary executable name here.
        if !is_valid_shell(shell) {
            return ShellProbe::NotFound(format!("[WSL:{distro}] invalid shell: {shell}"));
        }
        let shell = shell.rsplit('/').next().unwrap_or(shell);
        let flag = if let Some(flag) = force_shell_flag {
            if !is_valid_shell_flag(flag) {
                return ShellProbe::NotFound(format!("[WSL:{distro}] invalid shell flag: {flag}"));
            }
            flag
        } else {
            default_flag_for_shell(shell)
        };

        (shell.to_string(), flag, version_probe_payload(tool))
    } else {
        if let Some(flag) = force_shell_flag {
            if !is_valid_shell_flag(flag) {
                return ShellProbe::NotFound(format!("[WSL:{distro}] invalid shell flag: {flag}"));
            }
        }
        let cmd = wsl_auto_shell_command(&version_probe_payload(tool), force_shell_flag);

        ("sh".to_string(), "-c", cmd)
    };

    let output = Command::new("wsl.exe")
        .args(["-d", distro, "--", &shell, flag, &cmd])
        .creation_flags(CREATE_NO_WINDOW)
        .output();

    match output {
        Ok(out) => {
            let stdout = decode_command_output(&out.stdout).trim().to_string();
            let stderr = decode_command_output(&out.stderr).trim().to_string();
            // 启动文件的输出都在哨兵之前，只看它之后（#7347）
            let payload_out = after_version_sentinel(&stdout).to_string();
            if out.status.success() {
                let raw = if payload_out.is_empty() {
                    &stderr
                } else {
                    &payload_out
                };
                if raw.is_empty() || is_foreign_tool_version_output(tool, raw) {
                    ShellProbe::NotFound(format!("[WSL:{distro}] {NOT_INSTALLED}"))
                } else {
                    ShellProbe::Found(extract_version(raw))
                }
            } else {
                let err = if stderr.is_empty() {
                    payload_out
                } else {
                    stderr
                };
                // wsl.exe 透传的退出码不总可靠，故同时用 exit 127 与 shell 的"找不到命令"
                // 文本兜底判别"没装"；其余非零退出视作"装了但 --version 报错"。
                let not_found = err.is_empty()
                    || out.status.code() == Some(127)
                    || is_shell_command_missing(&err, tool)
                    || is_foreign_tool_version_output(tool, &err);
                if not_found {
                    ShellProbe::NotFound(format!("[WSL:{distro}] {NOT_INSTALLED}"))
                } else {
                    ShellProbe::FoundButFailed(format!(
                        "[WSL:{distro}] {}",
                        last_lines(err.trim(), 4)
                    ))
                }
            }
        }
        Err(e) => ShellProbe::NotFound(format!("[WSL:{distro}] exec failed: {e}")),
    }
}

/// 非 Windows 平台的 WSL 版本检测存根
/// 注意：此函数实际上不会被调用，因为 `wsl_distro_from_path` 在非 Windows 平台总是返回 None。
/// 保留此函数是为了保持 API 一致性，防止未来重构时遗漏。
#[cfg(not(target_os = "windows"))]
fn try_get_version_wsl(
    _tool: &str,
    _distro: &str,
    _force_shell: Option<&str>,
    _force_shell_flag: Option<&str>,
) -> ShellProbe {
    ShellProbe::NotFound("WSL check not supported on this platform".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shell_command_missing_and_version_sentinel() {
        for msg in [
            "bash: line 1: claude: command not found",
            "zsh:1: command not found: claude",
            "sh: 1: claude: not found",
            "fish: Unknown command: claude",
        ] {
            assert!(is_shell_command_missing(msg, "claude"), "{msg}");
        }
        assert!(!is_shell_command_missing(
            "Error: Cannot find module 'x'\nmodule not found",
            "claude"
        ));
        assert!(!is_shell_command_missing("config file not found", "claude"));

        assert_eq!(
            version_probe_payload("claude"),
            "echo __CCSWITCH_VERSION__; claude --version"
        );
        let motd = "Welcome to Ubuntu 24.04.4 LTS\n__CCSWITCH_VERSION__\n2.1.270 (Claude Code)";
        assert_eq!(after_version_sentinel(motd), "2.1.270 (Claude Code)");
        assert_eq!(
            after_version_sentinel("__CCSWITCH_VERSION__\nwarn\n__CCSWITCH_VERSION__\n1.2.3"),
            "1.2.3"
        );
        assert_eq!(
            after_version_sentinel(
                "\x1b]1337;RemoteHost=u@198.51.100.23\x07__CCSWITCH_VERSION__\n0.154.0"
            ),
            "0.154.0"
        );
        assert_eq!(after_version_sentinel("__CCSWITCH_VERSION__\n"), "");
        assert_eq!(
            after_version_sentinel("sh: 1: bad: not found"),
            "sh: 1: bad: not found"
        );
    }

    #[test]
    fn version_extraction_and_semver_comparison() {
        use std::cmp::Ordering;

        assert_eq!(extract_version("claude 1.0.20"), "1.0.20");
        assert_eq!(extract_version("v2.3.4-beta.1"), "2.3.4-beta.1");
        assert_eq!(
            extract_version("Hermes Agent v0.22.1+238.g8211bb9 (2026.9.24) · upstream 8211bb96"),
            "0.22.1+238.g8211bb9"
        );
        assert_eq!(extract_version("no version here"), "no version here");

        // Dev builds with git/canary local metadata are incomparable; standard build metadata is ignored.
        assert!(parse_semver("0.22.1+238.g8211bb9").is_none());
        assert!(parse_semver("0.22.1+canary.20261015T070051Z").is_none());
        assert!(compare_semver("0.22.2", "0.22.1+238.g8211bb9").is_none());
        assert_eq!(
            compare_semver("1.0.1", "1.0.0+linux.1"),
            Some(Ordering::Greater)
        );
        assert_eq!(
            compare_semver("2.1.156-beta.1", "2.1.156"),
            Some(Ordering::Less)
        );
        assert_eq!(
            compare_semver("0.45.0-nightly.1", "0.44.1"),
            Some(Ordering::Greater)
        );
        assert_eq!(
            compare_semver("0.1.2505172116", "0.135.0"),
            Some(Ordering::Less)
        );
        assert_eq!(compare_semver("false", "1.0.0"), None);
    }

    #[test]
    fn step_version_parsing_and_smallstep_disambiguation() {
        assert_eq!(extract_version("0.1.0"), "0.1.0");
        assert_eq!(extract_version("step-v0.4.2"), "0.4.2");
        assert!(is_foreign_tool_version_output(
            "step",
            "Smallstep CLI/0.27.4 (darwin/arm64)\nRelease Date: 2024-09-12T17:58:23Z"
        ));
        assert!(!is_foreign_tool_version_output("step", "0.4.2"));
        assert!(!is_foreign_tool_version_output("step", "step-v0.4.2"));
        assert!(!is_foreign_tool_version_output(
            "claude",
            "Smallstep CLI/0.27.4"
        ));

        for (payload, expected) in [
            (serde_json::json!({ "version": "0.4.2" }), Some("0.4.2")),
            (serde_json::json!({ "version": "v0.4.2" }), Some("0.4.2")),
            (
                serde_json::json!({ "version": "step-v0.4.2" }),
                Some("0.4.2"),
            ),
            (
                serde_json::json!({ "version": "refs/tags/step-v0.4.2" }),
                Some("0.4.2"),
            ),
            (serde_json::json!({ "version": "2026.1.1" }), None),
            (serde_json::json!({}), None),
        ] {
            assert_eq!(
                step_release_version_from_json(&payload).as_deref(),
                expected,
                "{payload}"
            );
        }
    }

    #[test]
    fn github_release_version_extracts_semver_and_rejects_calendar_or_errors() {
        for (payload, expected) in [
            (
                serde_json::json!({ "name": "Hermes Agent v0.20.4 (2026.8.18)", "tag_name": "v2026.8.18" }),
                Some("0.20.4"),
            ),
            (
                serde_json::json!({ "name": "Hermes Agent v0.21.0 (v2026.8.31)", "tag_name": "v2026.8.31" }),
                Some("0.21.0"),
            ),
            (
                serde_json::json!({ "name": "August refresh", "tag_name": "v1.18.18" }),
                Some("1.18.18"),
            ),
            (serde_json::json!({ "tag_name": "v1.2.3" }), Some("1.2.3")),
            (
                serde_json::json!({ "name": "Hermes Agent (2026.8.31)", "tag_name": "v2026.8.31" }),
                None,
            ),
            (serde_json::json!({ "tag_name": "v2026.8.16.2" }), None),
            (
                serde_json::json!({ "message": "API rate limit exceeded for 1.2.3.4." }),
                None,
            ),
            (serde_json::json!({}), None),
        ] {
            assert_eq!(
                github_release_version_from_json(&payload).as_deref(),
                expected,
                "{payload}"
            );
        }
    }

    #[test]
    fn drop_latest_behind_local_hides_stale_fallback() {
        let pypi = || Some("0.19.0".to_string());
        assert_eq!(drop_latest_behind_local(pypi(), Some("0.21.0")), None);
        assert_eq!(
            drop_latest_behind_local(pypi(), Some("0.19.0")).as_deref(),
            Some("0.19.0")
        );
        assert_eq!(
            drop_latest_behind_local(pypi(), Some("0.18.2")).as_deref(),
            Some("0.19.0")
        );
        assert_eq!(
            drop_latest_behind_local(pypi(), None).as_deref(),
            Some("0.19.0")
        );
        assert_eq!(
            drop_latest_behind_local(pypi(), Some("unknown")).as_deref(),
            Some("0.19.0")
        );
    }

    #[test]
    fn claude_latest_follows_stable_channel() {
        use serde_json::json;
        let tags = json!({ "latest": "2.1.259", "stable": "2.1.236", "next": "2.1.260" });
        let map = tags.as_object().unwrap();
        assert_eq!(
            pick_claude_latest_version(map, Some("stable"), Some("2.1.236")),
            Some("2.1.236".to_string())
        );
        assert_eq!(
            pick_claude_latest_version(map, None, Some("2.1.236")),
            Some("2.1.259".to_string())
        );
        assert_eq!(
            pick_claude_latest_version(map, Some("latest"), Some("2.1.236")),
            Some("2.1.259".to_string())
        );
        // 没有 stable tag 时回到原规则
        let no_stable = json!({ "latest": "2.1.259" });
        assert_eq!(
            pick_claude_latest_version(no_stable.as_object().unwrap(), Some("stable"), None),
            Some("2.1.259".to_string())
        );
    }

    #[test]
    fn pick_latest_version_respects_prerelease_channels_and_filters_dirty_tags() {
        let tags = serde_json::json!({
            "latest": "2.1.154",
            "next": "2.1.156",
            "stable": "2.1.145"
        });
        let map = tags.as_object().unwrap();
        assert_eq!(
            pick_latest_version(map, &["next"], Some("2.1.156")).as_deref(),
            Some("2.1.156")
        );
        assert_eq!(
            pick_latest_version(map, &["next"], Some("2.1.154")).as_deref(),
            Some("2.1.154")
        );
        assert_eq!(
            pick_latest_version(map, &["next"], Some("2.1.145")).as_deref(),
            Some("2.1.154")
        );
        assert_eq!(
            pick_latest_version(map, &[], Some("2.1.156")).as_deref(),
            Some("2.1.154")
        );
        assert_eq!(
            pick_latest_version(map, &["next"], None).as_deref(),
            Some("2.1.154")
        );

        let dirty = serde_json::json!({ "latest": "0.135.0", "beta": "0.1.2505172116" });
        assert_eq!(
            pick_latest_version(dirty.as_object().unwrap(), &["beta"], Some("0.200.0")).as_deref(),
            Some("0.135.0")
        );
    }

    /// 2.x 是另一个 npm 包：拿 1.x 的 latest 比，2.x 用户永远「已是最新」、收不到 2.x 的更新。
    #[test]
    fn opencode_latest_follows_the_installed_release_line() {
        // 2026-11-25 两个包的真实 dist-tags（节选）。
        let v1 = serde_json::json!({ "latest": "1.19.6", "beta": "0.0.0-beta-202608110357" });
        let v2 = serde_json::json!({ "latest": "2.4.2", "beta": "0.0.0-beta-19507" });
        let (v1, v2) = (v1.as_object(), v2.as_object());
        assert_eq!(extract_version("opencode v2.4.1"), "2.4.1");

        assert_eq!(
            pick_opencode_latest(v1, v2, Some("2.4.1")).as_deref(),
            Some("2.4.2")
        );
        assert_eq!(
            pick_opencode_latest(v1, v2, Some("1.19.5")).as_deref(),
            Some("1.19.6")
        );
        // 没装、版本认不出：安装按钮装的是 1.x，就按 1.x 看。
        assert_eq!(
            pick_opencode_latest(v1, v2, None).as_deref(),
            Some("1.19.6")
        );
        assert_eq!(
            pick_opencode_latest(v1, v2, Some("dev")).as_deref(),
            Some("1.19.6")
        );
        // 2.x 那条线取不到时不回退 1.x 的版本。
        assert_eq!(pick_opencode_latest(v1, None, Some("2.4.1")), None);
    }

    #[cfg(not(target_os = "windows"))]
    #[test]
    fn scan_cli_version_reports_present_but_silent_executable_as_broken() {
        use std::os::unix::fs::PermissionsExt;

        let root = tempfile::tempdir().expect("temp dir should be created");
        let make_dir = |name: &str, script: Option<&str>| {
            let dir = root.path().join(name);
            std::fs::create_dir_all(&dir).unwrap();
            let tool = dir.join("kimi");
            match script {
                Some(body) => {
                    std::fs::write(&tool, format!("#!/bin/sh\n{body}\n")).unwrap();
                    std::fs::set_permissions(&tool, std::fs::Permissions::from_mode(0o755))
                        .unwrap();
                }
                None => std::fs::write(&tool, "").unwrap(),
            }
            dir
        };
        let silent = make_dir("silent", Some("exit 0"));
        let silent_failure = make_dir("silent-failure", Some("exit 3"));
        let not_executable = make_dir("not-executable", None);
        let loud_failure = make_dir("loud-failure", Some("echo boom >&2\nexit 1"));
        let working = make_dir("working", Some("echo 'kimi 1.2.3'"));
        let empty = root.path().join("empty");
        std::fs::create_dir_all(&empty).unwrap();
        let same_name_dir = root.path().join("same-name-dir");
        std::fs::create_dir_all(same_name_dir.join("kimi")).unwrap();

        let broken_detail = |paths: &[PathBuf]| match scan_cli_version_in("kimi", paths) {
            ShellProbe::FoundButFailed(detail) => detail,
            ShellProbe::Found(v) => panic!("expected broken, got version {v}"),
            ShellProbe::NotFound(e) => panic!("expected broken, got not found: {e}"),
        };

        assert!(broken_detail(std::slice::from_ref(&silent)).contains("printed nothing"));
        assert!(broken_detail(std::slice::from_ref(&silent_failure))
            .contains("exited with code 3 and printed nothing"));
        assert!(
            broken_detail(std::slice::from_ref(&not_executable)).starts_with("failed to launch")
        );
        assert_eq!(broken_detail(&[silent.clone(), loud_failure]), "boom");
        assert!(matches!(
            scan_cli_version_in("kimi", &[silent, working]),
            ShellProbe::Found(v) if v == "1.2.3"
        ));
        assert!(matches!(
            scan_cli_version_in("kimi", &[empty, same_name_dir]),
            ShellProbe::NotFound(_)
        ));
    }
}
