//! 升级前的 Node 版本检查。npm 包的新版本在 `engines.node` 里抬高 Node 要求后（OpenClaw
//! 2026.9.3 起要 24.16+），用旧 Node 升级必然失败：OpenClaw 自己的 `update` 预检和包的
//! preinstall 都会拒绝；没有自带检查的包则会被 npm 照装、装完跑不起来。所以「应用」页
//! 提前标出来、不给升级按钮，执行升级前再查一次。认不出、查不到时一律放行。

use super::*;

/// 新版本要求的 Node 和升级会用到的 Node 对不上。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct NodeRequirementGap {
    /// 目标版本的 `engines.node`，原样展示。
    required: String,
    /// 升级会用到的 node 的版本（不带 `v`）。
    current: String,
}

/// 升级到 `target` 会不会被 Node 版本挡住。只看 npm / pnpm 包、且默认那处由 node 运行的安装。
pub(super) async fn update_node_gap(
    client: &reqwest::Client,
    tool: &str,
    package: &str,
    target: &str,
) -> Option<NodeRequirementGap> {
    // MiniMax Code 的官方 installer 在系统 Node 不达标时会自带一份 Node。
    if tool == "mcode" {
        return None;
    }
    #[cfg(target_os = "windows")]
    if wsl_distro_for_tool(tool).is_some() {
        return None;
    }
    let owned = tool.to_string();
    let current = tokio::task::spawn_blocking(move || update_node_version(&owned))
        .await
        .ok()??;
    node_gap_for_version(client, package, target, current).await
}

pub(super) async fn selected_node_update_node_gap(
    client: &reqwest::Client,
    tool: &str,
    launcher: PathBuf,
    real: PathBuf,
    target: &str,
) -> Option<NodeRequirementGap> {
    if tool == "mcode" {
        return None;
    }
    let tool = tool.to_string();
    let (package, current) = tokio::task::spawn_blocking(move || {
        let (package, bins) = node_managed_install_package_and_bins(&tool, &launcher, &real)?;
        let refs: Vec<&Path> = bins.iter().map(PathBuf::as_path).collect();
        Some((package, node_version_near_dirs(&refs)?))
    })
    .await
    .ok()??;
    node_gap_for_version(client, package, target, current).await
}

fn node_gap_error(tool: &str, target: &str, gap: NodeRequirementGap) -> String {
    let name = tool_spec(tool).display_name;
    format!(
        "{name} {target} requires Node {}, but this installation runs on Node {}. Upgrade Node first, then update {name}.",
        gap.required, gap.current
    )
}

pub(super) async fn ensure_selected_update_node(plan: &ToolUpdatePlan) -> Result<(), String> {
    if !matches!(plan.source.as_str(), "npm" | "pnpm") {
        return Ok(());
    }
    #[cfg(target_os = "windows")]
    if wsl_distro_for_tool(&plan.tool).is_some() {
        return Ok(());
    }
    let tool = plan.tool.clone();
    let launcher = PathBuf::from(&plan.path);
    let real = PathBuf::from(&plan.real_path);
    let client = crate::proxy::http_client::get();
    let target = match plan.target_version.clone() {
        Some(target) => target,
        None => {
            let package = tokio::task::spawn_blocking(move || {
                node_managed_install_package_and_bins(&tool, &launcher, &real)
                    .map(|(package, _)| package)
            })
            .await
            .ok()
            .flatten();
            let Some(package) = package else {
                return Ok(());
            };
            let Some(latest) = fetch_npm_dist_tags(&client, package)
                .await
                .and_then(|tags| tags.get("latest")?.as_str().map(str::to_string))
            else {
                return Ok(());
            };
            latest
        }
    };
    match selected_node_update_node_gap(
        &client,
        &plan.tool,
        PathBuf::from(&plan.path),
        PathBuf::from(&plan.real_path),
        &target,
    )
    .await
    {
        Some(gap) => Err(node_gap_error(&plan.tool, &target, gap)),
        None => Ok(()),
    }
}

async fn node_gap_for_version(
    client: &reqwest::Client,
    package: &str,
    target: &str,
    current: String,
) -> Option<NodeRequirementGap> {
    let required = fetch_engines_node(client, package, target).await?;
    match node_range_satisfied(&required, &current) {
        Some(false) => Some(NodeRequirementGap { required, current }),
        _ => None,
    }
}

/// 执行升级前的检查：目标是 `latest`（`npm i -g <pkg>@latest` 与各家 self-update 的稳定通道）。
pub(super) async fn ensure_update_node(tool: &str) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    if wsl_distro_for_tool(tool).is_some() {
        return Ok(());
    }
    let version = if tool == "opencode" {
        tokio::task::spawn_blocking(|| local_tool_version("opencode"))
            .await
            .ok()
            .flatten()
    } else {
        None
    };
    let Some(package) = tool_version::npm_package_for_version(tool, version.as_deref()) else {
        return Ok(());
    };
    let client = crate::proxy::http_client::get();
    let Some(latest) = fetch_npm_dist_tags(&client, package)
        .await
        .and_then(|tags| tags.get("latest")?.as_str().map(str::to_string))
    else {
        return Ok(());
    };
    match update_node_gap(&client, tool, package, &latest).await {
        Some(gap) => Err(node_gap_error(tool, &latest, gap)),
        None => Ok(()),
    }
}

/// npm can report success even when a platform binary is missing. Only a
/// definite registry miss should block the update; probe failures are advisory.
pub(super) fn check_codex_platform_package(plan: &ToolUpdatePlan) -> Result<(), String> {
    // A broken installation has no probed version and uses the existing repair flow.
    if plan.tool != "codex" || plan.source != "npm" || plan.version.is_none() {
        return Ok(());
    }
    if platform_package_missing(plan) == Some(true) {
        return Err("CODEX_PLATFORM_PACKAGE_UNAVAILABLE".into());
    }
    Ok(())
}

fn platform_package_missing(plan: &ToolUpdatePlan) -> Option<bool> {
    let launcher = Path::new(&plan.path);
    let npm = selected_npm_executable(launcher)?;
    // Match npm install -g --prefix: each prefix can have its own registry in etc/npmrc.
    let (prefix, _) = npm_global_package(
        &plan.tool,
        launcher,
        Path::new(&plan.real_path),
        cfg!(target_os = "windows"),
    )?;
    #[cfg(target_os = "windows")]
    let prefix = windows_shell_compatible_path(&prefix);
    let prefix = prefix.to_str()?;
    let deadline = CommandDeadline::for_install_probe(None);
    let view = |spec: &str, field: &str| {
        let args = [
            "view",
            spec,
            field,
            "--json",
            "--global",
            "--prefix",
            prefix,
            "--prefer-online",
            "--fetch-retries=0",
        ];
        let mut cmd = manager_probe_command(&npm, &args)?;
        crate::services::claude_account::login::apply_global_proxy_env(&mut cmd);
        #[cfg(target_os = "windows")]
        apply_windows_system_proxy_env(&mut cmd);
        wait_child_output(cmd.spawn().ok()?, deadline).ok()
    };
    let package = tool_spec("codex").npm_package?;
    let target = plan.target_version.as_deref().unwrap_or("latest");
    let manifest = view(&format!("{package}@{target}"), "optionalDependencies")?;
    if !manifest.status.success() {
        return None;
    }
    let deps = serde_json::from_slice(&manifest.stdout).ok()?;
    let spec = codex_platform_spec(&deps, std::env::consts::OS, std::env::consts::ARCH)?;
    let output = view(&spec, "version")?;
    Some(
        !output.status.success()
            && (npm_not_found(&output.stdout) || npm_not_found(&output.stderr)),
    )
}

fn npm_not_found(bytes: &[u8]) -> bool {
    let Ok(json) = serde_json::from_slice::<serde_json::Value>(bytes) else {
        return false;
    };
    matches!(json["error"]["code"].as_str(), Some("E404" | "ETARGET"))
}

fn codex_platform_spec(deps: &serde_json::Value, os: &str, arch: &str) -> Option<String> {
    let os = match os {
        "windows" => "win32",
        "macos" => "darwin",
        "linux" => "linux",
        _ => return None,
    };
    let arch = match arch {
        "x86_64" => "x64",
        "aarch64" => "arm64",
        _ => return None,
    };
    let key = format!("{}-{os}-{arch}", tool_spec("codex").npm_package?);
    let dep = deps.get(&key)?.as_str()?;
    // The dependency key can be an alias for a version of the main package.
    let (name, version) = match dep.strip_prefix("npm:") {
        Some(alias) => alias.rsplit_once('@')?,
        None => (key.as_str(), dep),
    };
    let spec = format!("{name}@{version}");
    (name.starts_with("@openai/")
        && is_safe_tool_command_arg(&spec)
        && parse_semver(version).is_some())
    .then_some(spec)
}

fn push_unique_dir(dirs: &mut Vec<PathBuf>, dir: Option<PathBuf>) {
    if let Some(dir) = dir.filter(|d| !d.as_os_str().is_empty()) {
        if !dirs.iter().any(|existing| existing == &dir) {
            dirs.push(dir);
        }
    }
}

/// 校验 `launcher`/`real` 是否归 npm 或 pnpm 全局管理，返回其包名及按执行顺序排列的
/// `node` 查找目录（先查对应包管理器/入口同级目录，找不到再退回 PATH 默认 `node`）。
/// Volta（按包绑定 Node）与 Homebrew formula/cask（自管运行时）不走此检查。
fn node_managed_install_package_and_bins(
    tool: &str,
    launcher: &Path,
    real: &Path,
) -> Option<(&'static str, Vec<PathBuf>)> {
    if verified_volta_manager(launcher).is_some() {
        return None;
    }
    #[cfg(not(target_os = "windows"))]
    if is_brew_managed_path(&real.to_string_lossy()) {
        return None;
    }
    if let Some((_, manifest)) =
        npm_global_package(tool, launcher, real, cfg!(target_os = "windows"))
    {
        let name = manifest.get("name")?.as_str()?;
        let package = npm_package_candidates(tool).find(|candidate| *candidate == name)?;
        let mut bins = Vec::new();
        push_unique_dir(
            &mut bins,
            tool_lifecycle_command::selected_npm_executable(launcher)
                .and_then(|npm| npm.parent().map(Path::to_path_buf)),
        );
        push_unique_dir(&mut bins, launcher.parent().map(Path::to_path_buf));
        return Some((package, bins));
    }
    if let Some((pnpm_home, package, _)) = pnpm_global_package(tool, launcher, real) {
        let mut bins = Vec::new();
        push_unique_dir(&mut bins, launcher.parent().map(Path::to_path_buf));
        push_unique_dir(&mut bins, Some(pnpm_home.clone()));
        push_unique_dir(
            &mut bins,
            tool_lifecycle_command::selected_pnpm_executable(&pnpm_home, launcher)
                .and_then(|pnpm| pnpm.parent().map(Path::to_path_buf)),
        );
        return Some((package, bins));
    }
    None
}

/// 升级默认那处时用到的 node 版本：与锚定升级同源，先找安装旁边的 node，再按 PATH 找。
/// 默认那处不由 node 运行（原生二进制、Homebrew 管、bun、volta）时返回 None。
fn update_node_version(tool: &str) -> Option<String> {
    let installs = enumerate_tool_installations(tool).ok()?;
    let inst = default_install(&installs)?;
    update_node_version_for_install(tool, inst)
}

fn update_node_version_for_install(tool: &str, inst: &ToolInstallation) -> Option<String> {
    if matches!(inst.source.as_str(), "bun" | "volta") {
        return None;
    }
    let launcher = Path::new(&inst.path);
    if let Some((_, bins)) = node_managed_install_package_and_bins(tool, launcher, &inst.real) {
        let refs: Vec<&Path> = bins.iter().map(PathBuf::as_path).collect();
        return node_version_near_dirs(&refs);
    }
    let real = inst.real.to_string_lossy();
    if !real.replace('\\', "/").contains("/node_modules/") {
        return None;
    }
    #[cfg(not(target_os = "windows"))]
    if is_brew_managed_path(&real) {
        return None;
    }

    node_version_near(launcher.parent()?)
}

fn resolve_node_executable(bins: &[&Path]) -> Option<PathBuf> {
    let node_name = if cfg!(target_os = "windows") {
        "node.exe"
    } else {
        "node"
    };
    let sibling = bins
        .iter()
        .map(|bin| bin.join(node_name))
        .find(|candidate| candidate.is_file());
    let node = match sibling {
        Some(node) => node,
        None => resolve_path_default(
            "node",
            CommandDeadline::from_timeout(Some(INSTALL_PROBE_TIMEOUT)),
        )
        .ok()
        .flatten()?,
    };
    #[cfg(target_os = "windows")]
    let node = windows_shell_compatible_path(&node);
    Some(node)
}

fn node_version_near(bin: &Path) -> Option<String> {
    node_version_near_dirs(&[bin])
}

fn node_version_near_dirs(bins: &[&Path]) -> Option<String> {
    let node = resolve_node_executable(bins)?;
    let dir = node.parent()?;
    #[cfg(not(target_os = "windows"))]
    let path = prepend_search_dir_to_path(dir, &effective_path_os().unwrap_or_default());
    #[cfg(target_os = "windows")]
    let path = format!("{};{}", dir.display(), effective_path_string());
    let output = run_probe_version_command(
        &node,
        &path,
        CommandDeadline::from_timeout(Some(INSTALL_PROBE_TIMEOUT)),
    )
    .ok()?;
    if !output.status.success() {
        return None;
    }
    let text = decode_command_output(&output.stdout);
    VERSION_RE.find(&text).map(|m| m.as_str().to_string())
}

/// 读 `<package>@<version>` 的 `engines.node`。单个版本的元数据，不是整份 packument。
async fn fetch_engines_node(
    client: &reqwest::Client,
    package: &str,
    version: &str,
) -> Option<String> {
    let url = format!(
        "https://registry.npmjs.org/{}/{version}",
        package.replace('/', "%2f")
    );
    let json = client
        .get(url)
        .timeout(LATEST_PROBE_TIMEOUT)
        .send()
        .await
        .ok()?
        .json::<serde_json::Value>()
        .await
        .ok()?;
    let range = json.get("engines")?.get("node")?.as_str()?.trim();
    (!range.is_empty()).then(|| range.to_string())
}

type Core = [u64; 3];

#[derive(Debug, Clone, Copy)]
enum Bound {
    Ge(Core),
    Gt(Core),
    Le(Core),
    Lt(Core),
}

impl Bound {
    fn admits(self, v: Core) -> bool {
        match self {
            Bound::Ge(b) => v >= b,
            Bound::Gt(b) => v > b,
            Bound::Le(b) => v <= b,
            Bound::Lt(b) => v < b,
        }
    }
}

/// `version` 是否满足 npm 版本范围 `range`。支持比较符、`^`、`~`、x 通配、`a - b` 与 `||`；
/// 认不出的写法返回 None，调用方按「不确定」放行。
fn node_range_satisfied(range: &str, version: &str) -> Option<bool> {
    let (version, _) = parse_semver(version.trim().trim_start_matches('v'))?;
    let mut unknown = false;
    for set in range.split("||") {
        match comparator_set_admits(set, version) {
            Some(true) => return Some(true),
            Some(false) => {}
            None => unknown = true,
        }
    }
    (!unknown).then_some(false)
}

fn comparator_set_admits(set: &str, version: Core) -> Option<bool> {
    let tokens: Vec<&str> = set.split_whitespace().collect();
    let mut bounds = Vec::new();
    if let [low, "-", high] = tokens.as_slice() {
        bounds.extend(comparator(">=", &parse_partial(low)?)?);
        bounds.extend(comparator("<=", &parse_partial(high)?)?);
    } else {
        // `>= 24` 这种比较符与版本之间带空格的写法也合法。
        let mut pending: Option<&str> = None;
        for token in tokens {
            let (op, rest) = split_operator(token);
            let op = match pending.take() {
                Some(_) if !op.is_empty() => return None,
                Some(pending) => pending,
                None => op,
            };
            if rest.is_empty() {
                pending = Some(op);
                continue;
            }
            bounds.extend(comparator(op, &parse_partial(rest)?)?);
        }
        if pending.is_some() {
            return None;
        }
    }
    Some(bounds.into_iter().all(|bound| bound.admits(version)))
}

fn split_operator(token: &str) -> (&str, &str) {
    for op in [">=", "<=", ">", "<", "=", "^", "~"] {
        if let Some(rest) = token.strip_prefix(op) {
            return (op, rest);
        }
    }
    ("", token)
}

/// `24` / `24.16` / `24.16.0` / `24.x` / `*` → 写出来的那几段；`v` 前缀与预发布段忽略。
fn parse_partial(raw: &str) -> Option<Vec<u64>> {
    let core = raw.trim_start_matches('v').split(['-', '+']).next()?;
    let mut parts = Vec::new();
    for segment in core.split('.') {
        if matches!(segment, "x" | "X" | "*") {
            break;
        }
        parts.push(segment.parse().ok()?);
    }
    (parts.len() <= 3).then_some(parts)
}

fn comparator(op: &str, parts: &[u64]) -> Option<Vec<Bound>> {
    let at = |i: usize| parts.get(i).copied().unwrap_or(0);
    let floor = [at(0), at(1), at(2)];
    // 最后写出的那段 +1、其后归零：`24` → 25.0.0，`24.16` → 24.17.0。
    let next = || {
        let mut core = floor;
        core[parts.len() - 1] += 1;
        for slot in core.iter_mut().skip(parts.len()) {
            *slot = 0;
        }
        core
    };
    let exact = parts.len() == 3;
    if parts.is_empty() {
        return matches!(op, "" | "=" | ">=" | "<=" | "^" | "~").then(Vec::new);
    }
    Some(match op {
        "" | "=" if exact => vec![Bound::Ge(floor), Bound::Le(floor)],
        "" | "=" => vec![Bound::Ge(floor), Bound::Lt(next())],
        ">=" => vec![Bound::Ge(floor)],
        ">" if exact => vec![Bound::Gt(floor)],
        ">" => vec![Bound::Ge(next())],
        "<" => vec![Bound::Lt(floor)],
        "<=" if exact => vec![Bound::Le(floor)],
        "<=" => vec![Bound::Lt(next())],
        "~" if parts.len() == 1 => vec![Bound::Ge(floor), Bound::Lt([at(0) + 1, 0, 0])],
        "~" => vec![Bound::Ge(floor), Bound::Lt([at(0), at(1) + 1, 0])],
        "^" => {
            let upper = if at(0) > 0 || parts.len() == 1 {
                [at(0) + 1, 0, 0]
            } else if at(1) > 0 || parts.len() == 2 {
                [0, at(1) + 1, 0]
            } else {
                [0, 0, at(2) + 1]
            };
            vec![Bound::Ge(floor), Bound::Lt(upper)]
        }
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codex_platform_dependency_uses_the_published_alias_or_exact_version() {
        for (os, platform) in [
            ("windows", "win32"),
            ("macos", "darwin"),
            ("linux", "linux"),
        ] {
            for (arch, cpu) in [("x86_64", "x64"), ("aarch64", "arm64")] {
                let key = format!("@openai/codex-{platform}-{cpu}");
                let deps = serde_json::json!({(key.clone()): "npm:@openai/codex@2.0.0-other"});
                assert_eq!(
                    codex_platform_spec(&deps, os, arch).as_deref(),
                    Some("@openai/codex@2.0.0-other")
                );
                let deps = serde_json::json!({(key.clone()): "3.0.0"});
                assert_eq!(
                    codex_platform_spec(&deps, os, arch),
                    Some(format!("{key}@3.0.0"))
                );
            }
        }
        for value in [
            "latest",
            "^1.0.0",
            "npm:@openai/codex@2.0.0-x&echo",
            "file:local",
        ] {
            let deps = serde_json::json!({"@openai/codex-linux-x64": value});
            assert_eq!(codex_platform_spec(&deps, "linux", "x86_64"), None);
        }
    }

    #[test]
    fn codex_platform_check_only_blocks_definite_registry_misses() {
        for code in [
            "E404",
            "ETARGET",
            "ETIMEDOUT",
            "ENOTFOUND",
            "ECONNRESET",
            "E401",
            "E503",
        ] {
            let json = serde_json::json!({"error":{"code":code}});
            assert_eq!(
                npm_not_found(json.to_string().as_bytes()),
                matches!(code, "E404" | "ETARGET")
            );
        }
        assert!(!npm_not_found(b"unstructured error 404"));
    }

    #[cfg(unix)]
    #[test]
    fn selected_npm_bins_probe_their_own_node_versions() {
        use std::os::unix::fs::PermissionsExt;

        let temp = tempfile::tempdir().unwrap();
        for version in ["22.23.2", "24.16.0"] {
            let bin = temp.path().join(version);
            std::fs::create_dir(&bin).unwrap();
            let npm = bin.join("npm");
            std::fs::write(&npm, "").unwrap();
            let node = bin.join("node");
            std::fs::write(&node, format!("#!/bin/sh\nprintf 'v{version}\\n'\n")).unwrap();
            std::fs::set_permissions(&node, std::fs::Permissions::from_mode(0o755)).unwrap();
            let selected = tool_lifecycle_command::selected_npm_executable(&bin.join("codex"));
            assert_eq!(selected.as_deref(), Some(npm.as_path()));
            assert_eq!(
                node_version_near(selected.as_deref().unwrap().parent().unwrap()).as_deref(),
                Some(version),
            );
        }
    }

    #[test]
    fn node_managed_install_recognizes_npm_and_pnpm_shims_without_node_modules_real_path() {
        let temp = tempfile::tempdir().unwrap();

        // 1. npm global installation (Windows `.cmd` shim has `real == launcher`, no `/node_modules/`).
        let npm_prefix = temp.path().join("npm-root");
        let (npm_bin, npm_pkg_dir) = if cfg!(windows) {
            (
                npm_prefix.clone(),
                npm_prefix.join("node_modules/@deepseek-ai/dsh"),
            )
        } else {
            (
                npm_prefix.join("bin"),
                npm_prefix.join("lib/node_modules/@deepseek-ai/dsh"),
            )
        };
        std::fs::create_dir_all(&npm_bin).unwrap();
        std::fs::create_dir_all(&npm_pkg_dir).unwrap();
        std::fs::write(
            npm_pkg_dir.join("package.json"),
            r#"{"name":"@deepseek-ai/dsh","version":"0.2.1-rc.5"}"#,
        )
        .unwrap();
        let entry = npm_pkg_dir.join("cli.js");
        std::fs::write(&entry, "console.log('dsh')").unwrap();
        std::fs::write(
            npm_bin.join(if cfg!(windows) { "npm.cmd" } else { "npm" }),
            "fixture npm",
        )
        .unwrap();
        let dsh_launcher = npm_bin.join(if cfg!(windows) { "dsh.cmd" } else { "dsh" });
        std::fs::write(
            &dsh_launcher,
            "@\"%~dp0\\node_modules\\@deepseek-ai\\dsh\\cli.js\" %*\r\n",
        )
        .unwrap();
        let dsh_real = if cfg!(windows) {
            dsh_launcher.canonicalize().unwrap()
        } else {
            entry.canonicalize().unwrap()
        };
        let (pkg, bins) =
            node_managed_install_package_and_bins("dsh", &dsh_launcher, &dsh_real).unwrap();
        assert_eq!(pkg, "@deepseek-ai/dsh");
        assert!(
            bins.contains(&npm_bin),
            "expected {} in {:?}",
            npm_bin.display(),
            bins
        );

        // 2. pnpm global installation (both POSIX script and Windows `.cmd` shim lack `/node_modules/` in `real`).
        let pnpm_home = temp.path().join("pnpm");
        let pnpm_global = pnpm_home.join("global/5");
        let pnpm_pkg = pnpm_global.join("node_modules/openclaw");
        std::fs::create_dir_all(&pnpm_pkg).unwrap();
        std::fs::write(
            pnpm_global.join("package.json"),
            r#"{"dependencies":{"openclaw":"2026.9.2"}}"#,
        )
        .unwrap();
        std::fs::write(
            pnpm_pkg.join("package.json"),
            r#"{"name":"openclaw","version":"2026.9.2"}"#,
        )
        .unwrap();
        std::fs::write(
            pnpm_home.join(if cfg!(windows) { "pnpm.cmd" } else { "pnpm" }),
            "fixture pnpm",
        )
        .unwrap();
        let openclaw_launcher = pnpm_home.join(if cfg!(windows) {
            "openclaw.cmd"
        } else {
            "openclaw"
        });
        std::fs::write(
            &openclaw_launcher,
            "\"$basedir/global/5/node_modules/openclaw/bin/openclaw.js\" \"$@\"\n",
        )
        .unwrap();
        let openclaw_real = openclaw_launcher.canonicalize().unwrap();
        let (pnpm_pkg_name, pnpm_bins) =
            node_managed_install_package_and_bins("openclaw", &openclaw_launcher, &openclaw_real)
                .unwrap();
        assert_eq!(pnpm_pkg_name, "openclaw");
        assert!(
            pnpm_bins.contains(&pnpm_home),
            "expected {} in {:?}",
            pnpm_home.display(),
            pnpm_bins
        );

        // 3. Unrelated native binary must not be classified as Node-managed.
        let native = temp.path().join(if cfg!(windows) {
            "native/openclaw.exe"
        } else {
            "native/openclaw"
        });
        std::fs::create_dir_all(native.parent().unwrap()).unwrap();
        std::fs::write(&native, b"MZ\x90\x00").unwrap();
        let native_real = native.canonicalize().unwrap();
        assert!(node_managed_install_package_and_bins("openclaw", &native, &native_real).is_none());
    }

    #[cfg(unix)]
    #[test]
    fn update_node_version_for_install_probes_pnpm_script_and_skips_bun_and_volta() {
        use std::os::unix::fs::PermissionsExt;

        let temp = tempfile::tempdir().unwrap();
        let pnpm_home = temp.path().join("pnpm");
        let pnpm_global = pnpm_home.join("global/5");
        let pnpm_pkg = pnpm_global.join("node_modules/openclaw");
        std::fs::create_dir_all(&pnpm_pkg).unwrap();
        std::fs::write(
            pnpm_global.join("package.json"),
            r#"{"dependencies":{"openclaw":"2026.9.2"}}"#,
        )
        .unwrap();
        std::fs::write(
            pnpm_pkg.join("package.json"),
            r#"{"name":"openclaw","version":"2026.9.2"}"#,
        )
        .unwrap();
        std::fs::write(pnpm_home.join("pnpm"), "#!/bin/sh\n").unwrap();
        let node = pnpm_home.join("node");
        std::fs::write(&node, "#!/bin/sh\nprintf 'v22.23.2\\n'\n").unwrap();
        std::fs::set_permissions(&node, std::fs::Permissions::from_mode(0o755)).unwrap();
        let launcher = pnpm_home.join("openclaw");
        std::fs::write(
            &launcher,
            "#!/bin/sh\nexec node \"$basedir/global/5/node_modules/openclaw/bin/openclaw.js\"\n",
        )
        .unwrap();
        let real = launcher.canonicalize().unwrap();

        let inst = ToolInstallation {
            path: launcher.to_string_lossy().into_owned(),
            version: Some("2026.9.2".into()),
            runnable: true,
            error: None,
            exited_with_error: false,
            source: "pnpm".into(),
            is_path_default: true,
            real: real.clone(),
        };
        assert_eq!(
            update_node_version_for_install("openclaw", &inst).as_deref(),
            Some("22.23.2")
        );

        for skipped_source in ["bun", "volta"] {
            let skipped = ToolInstallation {
                source: skipped_source.into(),
                ..ToolInstallation {
                    path: launcher.to_string_lossy().into_owned(),
                    version: Some("2026.9.2".into()),
                    runnable: true,
                    error: None,
                    exited_with_error: false,
                    source: "pnpm".into(),
                    is_path_default: true,
                    real: real.clone(),
                }
            };
            assert_eq!(update_node_version_for_install("openclaw", &skipped), None);
        }
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn resolve_node_executable_strips_windows_verbatim_prefix() {
        let temp = tempfile::tempdir().unwrap();
        let bin = temp.path().join("nodejs");
        std::fs::create_dir_all(&bin).unwrap();
        let node = bin.join("node.exe");
        std::fs::write(&node, b"MZ\x90\x00").unwrap();
        let canonical_bin = bin.canonicalize().unwrap();
        assert!(canonical_bin.to_string_lossy().starts_with(r"\\?\"));

        let resolved = resolve_node_executable(&[canonical_bin.as_path()]).unwrap();
        let display = resolved.to_string_lossy();
        assert!(
            !display.starts_with(r"\\?\"),
            "verbatim prefix leaked into resolved node path: {display}"
        );
        assert!(resolved.is_file());
    }

    #[test]
    fn common_engine_ranges() {
        let openclaw = ">=24.16.0 <25 || >=26.1.0";
        assert_eq!(node_range_satisfied(openclaw, "22.23.2"), Some(false));
        assert_eq!(node_range_satisfied(openclaw, "v24.15.9"), Some(false));
        assert_eq!(node_range_satisfied(openclaw, "24.16.0"), Some(true));
        assert_eq!(node_range_satisfied(openclaw, "25.0.0"), Some(false));
        assert_eq!(node_range_satisfied(openclaw, "26.1.0"), Some(true));

        assert_eq!(node_range_satisfied(">=20", "20.0.0"), Some(true));
        assert_eq!(node_range_satisfied(">=20", "18.20.8"), Some(false));
        assert_eq!(node_range_satisfied(">= 22.0.0", "22.1.0"), Some(true));
        assert_eq!(
            node_range_satisfied("^20.19.0 || >=22.12.0", "21.0.0"),
            Some(false)
        );
        assert_eq!(
            node_range_satisfied("^20.19.0 || >=22.12.0", "20.19.4"),
            Some(true)
        );
        assert_eq!(node_range_satisfied("~18.17", "18.18.0"), Some(false));
        assert_eq!(node_range_satisfied("18.x", "18.20.8"), Some(true));
        assert_eq!(node_range_satisfied("18 - 20", "20.9.0"), Some(true));
        assert_eq!(node_range_satisfied("18 - 20", "21.0.0"), Some(false));
        assert_eq!(node_range_satisfied(">18", "18.9.0"), Some(false));
        assert_eq!(node_range_satisfied("<=20", "20.9.0"), Some(true));
        assert_eq!(node_range_satisfied("*", "4.0.0"), Some(true));
        assert_eq!(node_range_satisfied("^0.2.3", "0.3.0"), Some(false));
    }

    #[test]
    fn unknown_syntax_never_blocks() {
        assert_eq!(node_range_satisfied("node >= 20", "18.0.0"), None);
        assert_eq!(node_range_satisfied(">=", "18.0.0"), None);
        // 一侧认不出、另一侧满足时仍算满足。
        assert_eq!(node_range_satisfied("lts/* || >=18", "20.0.0"), Some(true));
        assert_eq!(node_range_satisfied(">=20", "not-a-version"), None);
    }

    #[tokio::test]
    async fn step_skips_node_requirement_gate() {
        assert!(ensure_update_node("step").await.is_ok());
        assert_eq!(
            tool_version::npm_package_for_version("step", Some("1.0.0")),
            None
        );
    }
}
