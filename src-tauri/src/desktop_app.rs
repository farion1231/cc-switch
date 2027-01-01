//! 桌面应用在本机装没装、装在哪、什么版本。只查本机，不联网。
//!
//! ZCode、WorkBuddy 没有命令可探，配置文件又要等客户端用过才有，装了没打开过时只看配置文件会
//! 误报「未安装」；Antigravity 和 DeepSeek Harness 则是命令行之外另有桌面版，还要显示路径和版本。

use serde::Serialize;
use std::path::{Path, PathBuf};

/// 「应用」页桌面版子行的数据。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DesktopAppStatus {
    pub supported: bool,
    pub installed: bool,
    pub version: Option<String>,
    pub install_path: Option<String>,
}

/// 检测到的安装路径（macOS 是 `.app`，Windows 是主程序）和版本。
pub(crate) type DetectedApp = (PathBuf, Option<String>);

impl DesktopAppStatus {
    pub(crate) fn from_detected(detected: Option<DetectedApp>) -> Self {
        let (install_path, version) = detected.unzip();
        Self {
            supported: cfg!(any(target_os = "macos", windows, target_os = "linux")),
            installed: install_path.is_some(),
            version: version.flatten(),
            install_path: install_path.map(|path| path.to_string_lossy().into_owned()),
        }
    }
}

/// 本机有没有装名为 `product_name` 的桌面应用。
///
/// - macOS 认 `/Applications` 和 `~/Applications` 下的应用包。
/// - Windows 认系统「已安装的应用」列表（卸载注册表），用户改过安装位置也查得到。
/// - Linux 没有固定的安装位置，一律返回 `false`，由调用方按配置文件判断。
pub fn is_installed(product_name: &str) -> bool {
    #[cfg(target_os = "macos")]
    {
        bundle_in(
            &[
                PathBuf::from("/Applications"),
                crate::config::get_home_dir().join("Applications"),
            ],
            product_name,
        )
    }
    #[cfg(windows)]
    {
        !read_windows_uninstall_entries(|name| is_display_name_of(name, product_name)).is_empty()
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        let _ = product_name;
        false
    }
}

#[cfg(any(target_os = "macos", test))]
pub(crate) fn is_macos_bundle(path: &Path) -> bool {
    path.is_dir() && path.join("Contents/Info.plist").is_file()
}

#[cfg(any(target_os = "macos", test))]
pub(crate) fn find_macos_bundle_in(
    dirs: &[PathBuf],
    bundle_name: &str,
    predicate: impl Fn(&Path) -> bool,
) -> Option<PathBuf> {
    dirs.iter()
        .map(|dir| dir.join(bundle_name))
        .find(|bundle| is_macos_bundle(bundle) && predicate(bundle))
}

#[cfg(target_os = "macos")]
fn bundle_in(applications: &[PathBuf], product_name: &str) -> bool {
    let bundle = format!("{product_name}.app");
    applications
        .iter()
        .any(|dir| is_macos_bundle(&dir.join(&bundle)))
}

/// 卸载注册表里的一项。
#[cfg(any(windows, test))]
#[derive(Debug, Clone, Default)]
pub(crate) struct UninstallEntry {
    display_name: String,
    display_version: Option<String>,
    display_icon: Option<String>,
    install_location: Option<String>,
    uninstall_string: Option<String>,
}

#[cfg(windows)]
pub(crate) fn read_windows_uninstall_entries(
    predicate: impl Fn(&str) -> bool,
) -> Vec<UninstallEntry> {
    use winreg::enums::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};
    use winreg::RegKey;

    let roots = [
        (
            HKEY_CURRENT_USER,
            r"Software\Microsoft\Windows\CurrentVersion\Uninstall",
        ),
        (
            HKEY_LOCAL_MACHINE,
            r"Software\Microsoft\Windows\CurrentVersion\Uninstall",
        ),
        (
            HKEY_LOCAL_MACHINE,
            r"Software\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall",
        ),
    ];
    let mut entries = Vec::new();
    for (hive, subkey) in roots {
        let Ok(parent) = RegKey::predef(hive).open_subkey(subkey) else {
            continue;
        };
        for key in parent.enum_keys().flatten() {
            let Ok(item) = parent.open_subkey(&key) else {
                continue;
            };
            let value = |name: &str| item.get_value::<String, _>(name).ok();
            let Some(display_name) = value("DisplayName").filter(|name| predicate(name)) else {
                continue;
            };
            entries.push(UninstallEntry {
                display_name,
                display_version: value("DisplayVersion"),
                display_icon: value("DisplayIcon"),
                install_location: value("InstallLocation"),
                uninstall_string: value("UninstallString"),
            });
        }
    }
    entries
}

/// 卸载列表里的显示名是不是这个应用：产品名本身，或后面只跟 `Desktop` 或版本号
/// （electron-builder 默认写 `ZCode 4.0.0`）。`WorkBuddy AI 5.9.4` 是另一个应用，数据目录也不同，不能算成 WorkBuddy。
#[cfg(any(windows, test))]
pub(crate) fn is_display_name_of(display_name: &str, product_name: &str) -> bool {
    let name = display_name.trim().to_ascii_lowercase();
    let Some(rest) = name.strip_prefix(&product_name.to_ascii_lowercase()) else {
        return false;
    };
    let rest = rest.strip_prefix(" desktop").unwrap_or(rest);
    if rest.is_empty() {
        return true;
    }
    rest.strip_prefix(' ').is_some_and(|version| {
        let version = version.trim_start();
        version
            .strip_prefix('v')
            .unwrap_or(version)
            .starts_with(|c: char| c.is_ascii_digit())
    })
}

#[cfg(any(windows, test))]
fn unquote(raw: &str) -> &str {
    raw.trim().trim_matches('"').trim()
}

/// `DisplayIcon` 里的主程序路径，去掉引号和 `,0` 这样的图标序号；指向别的程序时不算。
#[cfg(any(windows, test))]
fn exe_from_display_icon(raw: &str, exe_name: &str) -> Option<PathBuf> {
    let trimmed = unquote(raw);
    let path = match trimmed.rsplit_once(',') {
        Some((head, index))
            if !index.is_empty()
                && index
                    .trim()
                    .trim_start_matches('-')
                    .chars()
                    .all(|c| c.is_ascii_digit()) =>
        {
            unquote(head)
        }
        _ => trimmed,
    };
    let path = PathBuf::from(path);
    path.file_name()
        .is_some_and(|name| name.eq_ignore_ascii_case(exe_name))
        .then_some(path)
}

#[cfg(any(windows, test))]
fn uninstaller_dir(raw: &str) -> Option<PathBuf> {
    let trimmed = raw.trim();
    let exe = match trimmed.strip_prefix('"') {
        Some(rest) => rest.split_once('"')?.0,
        None => trimmed.split_whitespace().next()?,
    };
    Path::new(exe).parent().map(Path::to_path_buf)
}

/// 先按卸载注册表找 `<product_name>.exe`，再看默认安装位置。
#[cfg(test)]
fn detect_windows(
    product_name: &str,
    entries: &[UninstallEntry],
    default_exes: &[PathBuf],
) -> Option<DetectedApp> {
    let exe_name = format!("{product_name}.exe");
    detect_windows_exes(product_name, &[exe_name.as_str()], entries, default_exes)
}

/// 先按卸载注册表找 `exe_names` 里的任意主程序，再看默认安装位置。
#[cfg(test)]
fn detect_windows_exes(
    product_name: &str,
    exe_names: &[&str],
    entries: &[UninstallEntry],
    default_exes: &[PathBuf],
) -> Option<DetectedApp> {
    detect_windows_exes_matching(product_name, exe_names, entries, default_exes, |_| true)
}

/// 先按卸载注册表找 `exe_names` 里满足 `is_valid_exe` 的任意主程序，再看默认安装位置。
#[cfg(test)]
fn detect_windows_exes_matching<F>(
    product_name: &str,
    exe_names: &[&str],
    entries: &[UninstallEntry],
    default_exes: &[PathBuf],
    is_valid_exe: F,
) -> Option<DetectedApp>
where
    F: Fn(&Path) -> bool,
{
    detect_windows_exes_with_scoop(
        product_name,
        exe_names,
        entries,
        default_exes,
        &[],
        is_valid_exe,
    )
}

/// 先按卸载注册表找 `exe_names` 里满足 `is_valid_exe` 的任意主程序，再看默认安装位置与 Scoop 目录。
#[cfg(any(windows, test))]
fn detect_windows_exes_with_scoop<F>(
    product_name: &str,
    exe_names: &[&str],
    entries: &[UninstallEntry],
    default_exes: &[PathBuf],
    scoop_apps_dirs: &[PathBuf],
    is_valid_exe: F,
) -> Option<DetectedApp>
where
    F: Fn(&Path) -> bool,
{
    let is_app = |exe: &Path| {
        exe.is_file() && exe.parent().is_some_and(|dir| !is_vscode_ide(dir)) && is_valid_exe(exe)
    };
    let mut pathless_version = None;
    for entry in entries {
        if !is_display_name_of(&entry.display_name, product_name) {
            continue;
        }
        let version = entry
            .display_version
            .as_deref()
            .and_then(sanitize_version)
            .or_else(|| {
                let rest = entry.display_name.trim().get(product_name.len()..)?;
                let trimmed = rest.trim_start();
                let after_desktop = if trimmed
                    .get(..7)
                    .is_some_and(|prefix| prefix.eq_ignore_ascii_case("desktop"))
                {
                    trimmed.get(7..)?
                } else {
                    rest
                };
                sanitize_version(after_desktop)
            });
        let mut candidates: Vec<PathBuf> = Vec::new();
        for exe_name in exe_names {
            candidates.extend(
                [
                    entry
                        .display_icon
                        .as_deref()
                        .and_then(|icon| exe_from_display_icon(icon, exe_name)),
                    entry
                        .install_location
                        .as_deref()
                        .map(unquote)
                        .filter(|dir| !dir.is_empty())
                        .map(|dir| Path::new(dir).join(exe_name)),
                    entry
                        .uninstall_string
                        .as_deref()
                        .and_then(uninstaller_dir)
                        .map(|dir| dir.join(exe_name)),
                ]
                .into_iter()
                .flatten(),
            );
        }
        if let Some(exe) = candidates.iter().find(|exe| is_app(exe)) {
            return Some((exe.clone(), version));
        }
        // 只在注册表项未记录明确路径时，才把版本号留给默认路径兜底；
        // 明确指向旧路径但文件已不存在的残留项不能污染新安装的版本号。
        if candidates.is_empty() && pathless_version.is_none() {
            pathless_version = version;
        }
    }
    if let Some(exe) = default_exes.iter().find(|exe| is_app(exe)) {
        return Some((exe.clone(), pathless_version));
    }
    let (exe, scoop_version) = find_windows_scoop_app_in(scoop_apps_dirs, exe_names, is_app)?;
    Some((exe, scoop_version.or(pathless_version)))
}

#[cfg(any(target_os = "macos", test))]
fn detect_macos(bundles: &[PathBuf]) -> Option<DetectedApp> {
    let bundle = bundles.iter().find(|bundle| {
        bundle.join("Contents/Info.plist").is_file()
            && !bundle.join("Contents/Resources/app/product.json").is_file()
    })?;
    let version = std::fs::read_to_string(bundle.join("Contents/Info.plist"))
        .ok()
        .and_then(|xml| info_plist_version(&xml));
    Some((bundle.clone(), version))
}

/// 从 `Info.plist` XML 提取 `CFBundleShortVersionString`。二进制 plist 返回 `None`。
#[cfg(any(target_os = "macos", test))]
fn info_plist_version(content: &str) -> Option<String> {
    let after_key = content
        .split_once("<key>CFBundleShortVersionString</key>")?
        .1;
    let after_open = after_key.split_once("<string>")?.1;
    sanitize_version(after_open.split_once("</string>")?.0)
}

/// Windows 上支持多个候选主程序名与默认安装目录名的探测（如 OpenCode Desktop 新旧安装包）。
#[cfg(windows)]
pub(crate) fn detect_windows_candidates(
    product_name: &str,
    exe_names: &[&str],
    windows_dirs: &[&str],
) -> Option<DetectedApp> {
    detect_windows_candidates_matching(product_name, exe_names, windows_dirs, |_| true)
}

/// Windows 上支持多个候选主程序名、默认安装目录名及自定义校验条件的探测。
#[cfg(windows)]
pub(crate) fn detect_windows_candidates_matching<F>(
    product_name: &str,
    exe_names: &[&str],
    windows_dirs: &[&str],
    is_valid_exe: F,
) -> Option<DetectedApp>
where
    F: Fn(&Path) -> bool,
{
    let roots: Vec<PathBuf> = [
        dirs::data_local_dir().map(|dir| dir.join("Programs")),
        std::env::var_os("ProgramFiles")
            .filter(|dir| !dir.is_empty())
            .map(PathBuf::from),
    ]
    .into_iter()
    .flatten()
    .collect();
    let mut default_exes = Vec::new();
    for windows_dir in windows_dirs {
        for root in &roots {
            for exe_name in exe_names {
                default_exes.push(root.join(windows_dir).join(exe_name));
            }
        }
    }
    detect_windows_exes_with_scoop(
        product_name,
        exe_names,
        &read_windows_uninstall_entries(|name| is_display_name_of(name, product_name)),
        &default_exes,
        &windows_scoop_apps_dirs(),
        is_valid_exe,
    )
}

/// 限制 Scoop `manifest.json` / `config.json` 读取大小，避免损坏文件造成大内存分配。
#[cfg(any(windows, test))]
const MAX_SCOOP_JSON_BYTES: u64 = 256 * 1024;

#[cfg(any(windows, test))]
fn read_bounded_scoop_file(path: &Path) -> Option<Vec<u8>> {
    use std::io::Read;

    let metadata = std::fs::metadata(path).ok()?;
    if !metadata.is_file() || metadata.len() > MAX_SCOOP_JSON_BYTES {
        return None;
    }
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .ok()?
        .take(MAX_SCOOP_JSON_BYTES + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() > MAX_SCOOP_JSON_BYTES as usize {
        return None;
    }
    if bytes.starts_with(b"\xef\xbb\xbf") {
        bytes.drain(..3);
    }
    Some(bytes)
}

/// 新版 Scoop 把清单写为 `scoop-manifest.json`（旧版为 `manifest.json`）。
#[cfg(any(windows, test))]
const SCOOP_MANIFEST_FILENAMES: &[&str] = &["scoop-manifest.json", "manifest.json"];

#[cfg(any(windows, test))]
fn read_scoop_manifest_bytes(current_dir: &Path) -> Option<Vec<u8>> {
    SCOOP_MANIFEST_FILENAMES
        .iter()
        .find_map(|name| read_bounded_scoop_file(&current_dir.join(name)))
}

#[cfg(any(windows, test))]
fn read_scoop_manifest_version(current_dir: &Path) -> Option<String> {
    let bytes = read_scoop_manifest_bytes(current_dir)?;
    let json: serde_json::Value = serde_json::from_slice(&bytes).ok()?;
    json.get("version")
        .and_then(serde_json::Value::as_str)
        .and_then(sanitize_version)
}

/// 把 Scoop 清单里的相对路径安全拼到 `base` 下；拒绝绝对路径、盘符和 `..` 越界。
#[cfg(any(windows, test))]
fn safe_relative_join(base: &Path, raw: &str) -> Option<PathBuf> {
    let trimmed = unquote(raw);
    if trimmed.is_empty() || trimmed.starts_with(['\\', '/']) {
        return None;
    }
    let mut joined = base.to_path_buf();
    let mut segments = 0usize;
    for part in trimmed.split(['\\', '/']) {
        if part.is_empty() || part == "." {
            continue;
        }
        if part == ".." || (segments == 0 && part.contains(':')) {
            return None;
        }
        joined.push(part);
        segments += 1;
    }
    (segments > 0).then_some(joined)
}

#[cfg(any(windows, test))]
fn collect_scoop_shortcuts(value: Option<&serde_json::Value>, out: &mut Vec<String>) {
    let Some(entries) = value.and_then(serde_json::Value::as_array) else {
        return;
    };
    for entry in entries {
        if let Some(target) = entry
            .as_array()
            .and_then(|arr| arr.first())
            .and_then(serde_json::Value::as_str)
        {
            out.push(target.to_string());
        }
    }
}

#[cfg(any(windows, test))]
fn collect_scoop_bins(value: Option<&serde_json::Value>, out: &mut Vec<String>) {
    let Some(value) = value else {
        return;
    };
    match value {
        serde_json::Value::String(target) => out.push(target.clone()),
        serde_json::Value::Array(entries) => {
            for entry in entries {
                match entry {
                    serde_json::Value::String(target) => out.push(target.clone()),
                    serde_json::Value::Array(arr) => {
                        if let Some(target) = arr.first().and_then(serde_json::Value::as_str) {
                            out.push(target.to_string());
                        }
                    }
                    _ => {}
                }
            }
        }
        _ => {}
    }
}

#[cfg(any(windows, test))]
fn scoop_manifest_relative_targets(json: &serde_json::Value) -> Vec<String> {
    let mut targets = Vec::new();
    // 优先认 GUI 的 shortcuts，再兜底 bin
    collect_scoop_shortcuts(json.get("shortcuts"), &mut targets);
    if let Some(arch) = json
        .get("architecture")
        .and_then(serde_json::Value::as_object)
    {
        let mut keys: Vec<&str> = arch.keys().map(String::as_str).collect();
        keys.sort_unstable();
        for key in &keys {
            collect_scoop_shortcuts(
                arch.get(*key).and_then(|obj| obj.get("shortcuts")),
                &mut targets,
            );
        }
        collect_scoop_bins(json.get("bin"), &mut targets);
        for key in &keys {
            collect_scoop_bins(arch.get(*key).and_then(|obj| obj.get("bin")), &mut targets);
        }
    } else {
        collect_scoop_bins(json.get("bin"), &mut targets);
    }
    targets
}

#[cfg(any(windows, test))]
fn parse_app_version_key(dir_name: &str) -> Vec<u64> {
    dir_name
        .get(4..)
        .unwrap_or_default()
        .split(|c: char| !c.is_ascii_digit())
        .filter(|part| !part.is_empty())
        .filter_map(|part| part.parse::<u64>().ok())
        .collect()
}

#[cfg(any(windows, test))]
fn find_scoop_exe_in_current<F>(
    current_dir: &Path,
    exe_names: &[&str],
    lowered_exes: &[String],
    is_valid_exe: &F,
) -> Option<DetectedApp>
where
    F: Fn(&Path) -> bool,
{
    for exe_name in exe_names {
        let candidate = current_dir.join(exe_name);
        if candidate.is_file() && is_valid_exe(&candidate) {
            return Some((candidate, read_scoop_manifest_version(current_dir)));
        }
    }

    if current_dir.join("Update.exe").is_file() {
        if let Ok(entries) = std::fs::read_dir(current_dir) {
            let mut app_dirs: Vec<(Vec<u64>, String, PathBuf)> = entries
                .flatten()
                .filter_map(|entry| {
                    let path = entry.path();
                    if !path.is_dir() {
                        return None;
                    }
                    let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
                    if !name.starts_with("app-") {
                        return None;
                    }
                    Some((parse_app_version_key(&name), name, path))
                })
                .collect();
            app_dirs.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.cmp(&a.1)));
            for (_, _, app_dir) in app_dirs {
                for exe_name in exe_names {
                    let candidate = app_dir.join(exe_name);
                    if candidate.is_file() && is_valid_exe(&candidate) {
                        return Some((candidate, read_scoop_manifest_version(current_dir)));
                    }
                }
            }
        }
    }

    let bytes = read_scoop_manifest_bytes(current_dir)?;
    let text = std::str::from_utf8(&bytes).ok()?;
    let lower = text.to_ascii_lowercase();
    if !lowered_exes.iter().any(|exe| lower.contains(exe)) {
        return None;
    }
    let json: serde_json::Value = serde_json::from_str(text).ok()?;
    let version = json
        .get("version")
        .and_then(serde_json::Value::as_str)
        .and_then(sanitize_version);
    for raw_target in scoop_manifest_relative_targets(&json) {
        let (_, file_name) = split_windows_path(&raw_target);
        if !exe_names
            .iter()
            .any(|expected| file_name.eq_ignore_ascii_case(expected))
        {
            continue;
        }
        let Some(candidate) = safe_relative_join(current_dir, &raw_target) else {
            continue;
        };
        if candidate.is_file() && is_valid_exe(&candidate) {
            return Some((candidate, version));
        }
    }
    None
}

/// 从指定的 Scoop `<root>\apps` 目录列表里查找便携版桌面应用及其 `manifest.json` 版本号。
///
/// 所有候选都必须通过 `is_valid_exe`，以排除同名 CLI（如 `claude.exe`、`codex.exe`、`opencode.exe`）
/// 或普通 IDE。
#[cfg(any(windows, test))]
pub(crate) fn find_windows_scoop_app_in<F>(
    scoop_apps_dirs: &[PathBuf],
    exe_names: &[&str],
    is_valid_exe: F,
) -> Option<DetectedApp>
where
    F: Fn(&Path) -> bool,
{
    if exe_names.is_empty() {
        return None;
    }
    let lowered_exes: Vec<String> = exe_names
        .iter()
        .map(|name| name.to_ascii_lowercase())
        .collect();

    for apps_dir in scoop_apps_dirs {
        let Ok(entries) = std::fs::read_dir(apps_dir) else {
            continue;
        };
        let mut pkg_dirs: Vec<PathBuf> = entries
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| path.is_dir())
            .collect();
        pkg_dirs.sort_by_key(|path| {
            path.file_name()
                .map(|name| name.to_string_lossy().to_ascii_lowercase())
                .unwrap_or_default()
        });
        for pkg_dir in pkg_dirs {
            let current = pkg_dir.join("current");
            if !current.is_dir() {
                continue;
            }
            if let Some(found) =
                find_scoop_exe_in_current(&current, exe_names, &lowered_exes, &is_valid_exe)
            {
                return Some(found);
            }
        }
    }
    None
}

/// 在本机 Scoop（用户 / 全局 / 自定义根）的 `apps` 目录中查找满足 `is_valid_exe` 的桌面应用。
#[cfg(windows)]
pub(crate) fn find_windows_scoop_app<F>(exe_names: &[&str], is_valid_exe: F) -> Option<DetectedApp>
where
    F: Fn(&Path) -> bool,
{
    find_windows_scoop_app_in(&windows_scoop_apps_dirs(), exe_names, is_valid_exe)
}

/// 区分 Claude Desktop（Electron / Squirrel 桌面应用）与同名的 Claude Code CLI（单文件 `claude.exe`）。
#[cfg(any(windows, test))]
pub(crate) fn is_claude_desktop_exe(exe: &Path) -> bool {
    let Some(parent) = exe.parent() else {
        return false;
    };
    if parent.join("resources").join("app.asar").is_file() {
        return true;
    }
    if parent.join("Update.exe").is_file() {
        if let Ok(entries) = std::fs::read_dir(parent) {
            return entries.flatten().any(|entry| {
                let path = entry.path();
                path.is_dir()
                    && entry
                        .file_name()
                        .to_str()
                        .is_some_and(|name| name.to_ascii_lowercase().starts_with("app-"))
                    && (path.join("resources").join("app.asar").is_file()
                        || path.join("Claude.exe").is_file())
            });
        }
    }
    false
}

/// 读取 Scoop `config.json` 里的 `root_path` / `global_path`（大小写不敏感）。
#[cfg(any(windows, test))]
fn read_scoop_config_roots(config_path: &Path) -> Vec<PathBuf> {
    let Some(bytes) = read_bounded_scoop_file(config_path) else {
        return Vec::new();
    };
    let Ok(serde_json::Value::Object(map)) = serde_json::from_slice(&bytes) else {
        return Vec::new();
    };
    let mut roots = Vec::new();
    for target_key in ["root_path", "global_path"] {
        for (key, value) in &map {
            if key.eq_ignore_ascii_case(target_key) {
                if let Some(raw) = value.as_str() {
                    let trimmed = unquote(raw);
                    if !trimmed.is_empty() {
                        roots.push(PathBuf::from(trimmed));
                    }
                }
            }
        }
    }
    roots
}

/// 从 `PATH` 里的 Scoop `shims` 目录反推出对应的 `<scoop_root>`，兼容仅将自定义 Scoop
/// 目录加入 `PATH`、未设 `SCOOP` 环境变量或 `config.json` 的安装方式。
#[cfg(any(windows, test))]
fn scoop_root_from_shims_dir(dir: &Path) -> Option<PathBuf> {
    if !dir
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.eq_ignore_ascii_case("shims"))
    {
        return None;
    }
    let root = dir.parent()?;
    if !root.join("apps").is_dir() {
        return None;
    }
    let root_is_scoop = root
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.eq_ignore_ascii_case("scoop"));
    let has_scoop_launcher = dir.join("scoop.cmd").is_file() || dir.join("scoop.ps1").is_file();
    (root_is_scoop || has_scoop_launcher).then(|| root.to_path_buf())
}

#[cfg(windows)]
fn expand_windows_env_vars(
    raw: &str,
    user_env: Option<&winreg::RegKey>,
    machine_env: Option<&winreg::RegKey>,
) -> String {
    fn expand_inner(
        raw: &str,
        user_env: Option<&winreg::RegKey>,
        machine_env: Option<&winreg::RegKey>,
        expanding: &mut Vec<String>,
    ) -> String {
        let mut out = String::with_capacity(raw.len());
        let mut rest = raw;
        while let Some(open) = rest.find('%') {
            out.push_str(&rest[..open]);
            let after = &rest[open + 1..];
            let Some(close) = after.find('%') else {
                out.push('%');
                out.push_str(after);
                rest = "";
                break;
            };
            let name = &after[..close];
            let is_ident =
                !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
            let value = if is_ident {
                std::env::var(name).ok().or_else(|| {
                    if expanding.len() >= 32
                        || expanding.iter().any(|var| var.eq_ignore_ascii_case(name))
                    {
                        return None;
                    }
                    let reg_val = user_env
                        .and_then(|key| key.get_value::<String, _>(name).ok())
                        .or_else(|| {
                            machine_env.and_then(|key| key.get_value::<String, _>(name).ok())
                        })?;
                    expanding.push(name.to_owned());
                    let expanded = expand_inner(&reg_val, user_env, machine_env, expanding);
                    expanding.pop();
                    Some(expanded)
                })
            } else {
                None
            };
            match value {
                Some(val) => out.push_str(&val),
                None => {
                    out.push('%');
                    out.push_str(name);
                    out.push('%');
                }
            }
            rest = &after[close + 1..];
        }
        out.push_str(rest);
        out
    }
    expand_inner(raw, user_env, machine_env, &mut Vec::new())
}

/// 收集 Windows 本机所有存在的 Scoop `<root>\apps` 目录（去重保序）：
/// 1. `SCOOP` / `SCOOP_GLOBAL`（进程环境变量优先，缺失时查用户与系统注册表）
/// 2. Scoop `config.json`（`root_path` / `global_path`）
/// 3. 进程与注册表 `PATH` 中可确认的 Scoop `shims` 父目录
/// 4. 默认用户根 `<home>\scoop` 与默认全局根 `%ProgramData%\scoop`
#[cfg(windows)]
pub(crate) fn windows_scoop_apps_dirs() -> Vec<PathBuf> {
    use std::collections::HashSet;
    use winreg::enums::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};
    use winreg::RegKey;

    let mut apps_dirs = Vec::new();
    let mut seen = HashSet::new();
    let mut push_root = |root: PathBuf| {
        if !root.is_absolute() {
            return;
        }
        let apps = root.join("apps");
        if !apps.is_dir() {
            return;
        }
        let key = apps
            .to_string_lossy()
            .replace('/', "\\")
            .trim_end_matches('\\')
            .to_ascii_lowercase();
        if seen.insert(key) {
            apps_dirs.push(apps);
        }
    };

    if let Some(test_home) = crate::config::test_home_override() {
        for root in
            read_scoop_config_roots(&test_home.join(".config").join("scoop").join("config.json"))
        {
            push_root(root);
        }
        push_root(test_home.join("scoop"));
        return apps_dirs;
    }

    let user_env = RegKey::predef(HKEY_CURRENT_USER)
        .open_subkey("Environment")
        .ok();
    let machine_env = RegKey::predef(HKEY_LOCAL_MACHINE)
        .open_subkey(r"SYSTEM\CurrentControlSet\Control\Session Manager\Environment")
        .ok();
    let env_var = |name: &str| -> Option<String> {
        if let Some(val) = std::env::var(name).ok().filter(|v| !v.trim().is_empty()) {
            return Some(val);
        }
        user_env
            .as_ref()
            .and_then(|key| key.get_value::<String, _>(name).ok())
            .or_else(|| {
                machine_env
                    .as_ref()
                    .and_then(|key| key.get_value::<String, _>(name).ok())
            })
            .map(|raw| expand_windows_env_vars(&raw, user_env.as_ref(), machine_env.as_ref()))
            .filter(|v| !v.trim().is_empty())
    };

    for name in ["SCOOP", "SCOOP_GLOBAL"] {
        if let Some(raw) = env_var(name) {
            let trimmed = unquote(&raw);
            if !trimmed.is_empty() {
                push_root(PathBuf::from(trimmed));
            }
        }
    }

    let home = crate::config::get_home_dir();
    if let Some(xdg) = env_var("XDG_CONFIG_HOME") {
        let xdg_path = PathBuf::from(unquote(&xdg));
        if xdg_path.is_absolute() {
            for root in read_scoop_config_roots(&xdg_path.join("scoop").join("config.json")) {
                let expanded = expand_windows_env_vars(
                    &root.to_string_lossy(),
                    user_env.as_ref(),
                    machine_env.as_ref(),
                );
                push_root(PathBuf::from(expanded));
            }
        }
    }
    if !home.as_os_str().is_empty() {
        for root in read_scoop_config_roots(&home.join(".config").join("scoop").join("config.json"))
        {
            let expanded = expand_windows_env_vars(
                &root.to_string_lossy(),
                user_env.as_ref(),
                machine_env.as_ref(),
            );
            push_root(PathBuf::from(expanded));
        }
    }

    let mut path_sources = Vec::new();
    if let Some(proc_path) = std::env::var_os("PATH") {
        path_sources.push(proc_path);
    }
    for env_key in [user_env.as_ref(), machine_env.as_ref()]
        .into_iter()
        .flatten()
    {
        if let Ok(raw) = env_key.get_value::<String, _>("Path") {
            let expanded = expand_windows_env_vars(&raw, user_env.as_ref(), machine_env.as_ref());
            if !expanded.trim().is_empty() {
                path_sources.push(std::ffi::OsString::from(expanded));
            }
        }
    }
    for path_var in path_sources {
        for dir in std::env::split_paths(&path_var) {
            if let Some(root) = scoop_root_from_shims_dir(&dir) {
                push_root(root);
            }
        }
    }

    if !home.as_os_str().is_empty() {
        push_root(home.join("scoop"));
    }

    let program_data = env_var("ProgramData")
        .map(|raw| PathBuf::from(unquote(&raw)))
        .filter(|path| path.is_absolute())
        .unwrap_or_else(|| PathBuf::from(r"C:\ProgramData"));
    push_root(program_data.join("scoop"));

    apps_dirs
}

/// 桌面应用 `product_name` 的安装位置和版本。`windows_dir` 是 Windows 默认安装目录名。
/// Linux 的安装方式各应用不同，由各自的配置模块检测。
#[cfg(any(target_os = "macos", windows))]
pub(crate) fn detect(product_name: &str, windows_dir: &str) -> Option<DetectedApp> {
    #[cfg(target_os = "macos")]
    {
        let _ = windows_dir;
        let bundle = format!("{product_name}.app");
        detect_macos(&[
            PathBuf::from("/Applications").join(&bundle),
            crate::config::get_home_dir()
                .join("Applications")
                .join(&bundle),
        ])
    }
    #[cfg(windows)]
    {
        let exe_name = format!("{product_name}.exe");
        detect_windows_candidates(product_name, &[exe_name.as_str()], &[windows_dir])
    }
}

/// VS Code 系 IDE 的安装目录包含 `resources/app/product.json`，用来和同名的 Electron
/// 桌面应用（如 Antigravity IDE 与 Antigravity）区分。
#[cfg(any(windows, target_os = "linux", test))]
pub(crate) fn is_vscode_ide(dir: &Path) -> bool {
    dir.join("resources/app/product.json").is_file()
}

pub(crate) fn sanitize_version(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    let version = trimmed.strip_prefix(['v', 'V']).unwrap_or(trimmed);
    (version.len() <= 64
        && version.starts_with(|c: char| c.is_ascii_digit())
        && !version.chars().any(char::is_control))
    .then(|| version.to_string())
}

#[cfg(windows)]
pub(crate) fn windows_package_roots(filter: impl Fn(&str) -> bool) -> Vec<(String, PathBuf)> {
    use winreg::enums::HKEY_CURRENT_USER;
    use winreg::RegKey;

    const SUBKEY: &str = r"Software\Classes\Local Settings\Software\Microsoft\Windows\CurrentVersion\AppModel\Repository\Packages";
    let Ok(parent) = RegKey::predef(HKEY_CURRENT_USER).open_subkey(SUBKEY) else {
        return Vec::new();
    };
    let mut packages = Vec::new();
    for full_name in parent.enum_keys().flatten() {
        if !filter(&full_name) {
            continue;
        }
        let Ok(item) = parent.open_subkey(&full_name) else {
            continue;
        };
        let Ok(root) = item.get_value::<String, _>("PackageRootFolder") else {
            continue;
        };
        let trimmed = root.trim();
        if !trimmed.is_empty() {
            packages.push((full_name, PathBuf::from(trimmed)));
        }
    }
    packages
}

#[cfg(any(windows, test))]
fn split_windows_path(path: &str) -> (Option<&str>, &str) {
    let trimmed = path.trim_end_matches(['\\', '/']);
    match trimmed.rfind(['\\', '/']) {
        Some(idx) => {
            let parent = &trimmed[..idx];
            let name = &trimmed[idx + 1..];
            let parent = if parent.is_empty() {
                None
            } else if parent.ends_with(':') {
                Some(&trimmed[..=idx])
            } else {
                Some(parent)
            };
            (parent, name)
        }
        None => (None, trimmed),
    }
}

#[cfg(any(windows, test))]
fn parse_display_icon_exe(raw: &str, exe_names: &[&str]) -> Option<PathBuf> {
    let trimmed = unquote(raw);
    let path_str = match trimmed.rsplit_once(',') {
        Some((head, idx))
            if !idx.is_empty()
                && idx
                    .trim()
                    .trim_start_matches('-')
                    .chars()
                    .all(|c| c.is_ascii_digit()) =>
        {
            unquote(head)
        }
        _ => trimmed,
    };
    if path_str.is_empty() {
        return None;
    }
    let (_, file_name) = split_windows_path(path_str);
    exe_names
        .iter()
        .any(|expected| file_name.eq_ignore_ascii_case(expected))
        .then(|| PathBuf::from(path_str))
}

#[cfg(any(windows, test))]
fn join_windows_path(dir: &str, child: &str) -> PathBuf {
    let trimmed = dir.trim_end_matches(['\\', '/']);
    if trimmed.is_empty() {
        PathBuf::from(child)
    } else {
        PathBuf::from(format!("{trimmed}\\{child}"))
    }
}

#[cfg(any(windows, test))]
fn parse_uninstall_dir(raw: &str) -> Option<&str> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let exe_str = if let Some(rest) = trimmed.strip_prefix('"') {
        rest.split_once('"')?.0
    } else if let Some(idx) = trimmed.to_ascii_lowercase().find(".exe") {
        &trimmed[..idx + 4]
    } else {
        trimmed.split_whitespace().next()?
    };
    split_windows_path(exe_str).0
}

#[cfg(any(windows, test))]
pub(crate) fn windows_exe_candidates_from_uninstall(
    entry: &UninstallEntry,
    exe_names: &[&str],
) -> Vec<PathBuf> {
    let mut candidates = Vec::new();
    let mut push_unique = |path: PathBuf| {
        if !candidates.contains(&path) {
            candidates.push(path);
        }
    };
    if let Some(icon_exe) = entry
        .display_icon
        .as_deref()
        .and_then(|raw| parse_display_icon_exe(raw, exe_names))
    {
        push_unique(icon_exe);
    }
    for dir in [
        entry
            .install_location
            .as_deref()
            .map(unquote)
            .filter(|s| !s.is_empty()),
        entry
            .uninstall_string
            .as_deref()
            .and_then(parse_uninstall_dir),
    ]
    .into_iter()
    .flatten()
    {
        for exe in exe_names {
            push_unique(join_windows_path(dir, exe));
        }
    }
    candidates
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uninstall_entry_collects_icon_install_and_uninstall_candidates() {
        let entry = UninstallEntry {
            display_icon: Some(r#""D:\Apps\Claude\Claude.exe",0"#.to_string()),
            install_location: Some(r#""D:\Apps\Claude""#.to_string()),
            uninstall_string: Some(r#""D:\Apps\Claude\Uninstall.exe" /S"#.to_string()),
            ..Default::default()
        };
        let candidates = windows_exe_candidates_from_uninstall(&entry, &["Claude.exe"]);
        assert_eq!(
            candidates,
            vec![PathBuf::from(r"D:\Apps\Claude\Claude.exe")]
        );

        let distinct = UninstallEntry {
            display_icon: Some(r#""D:\Icon\Claude\Claude.exe",0"#.to_string()),
            install_location: Some(r#""D:\Install\Claude""#.to_string()),
            uninstall_string: Some(r#""D:\Uninstall\Claude\Uninstall.exe" /S"#.to_string()),
            ..Default::default()
        };
        assert_eq!(
            windows_exe_candidates_from_uninstall(&distinct, &["Claude.exe"]),
            vec![
                PathBuf::from(r"D:\Icon\Claude\Claude.exe"),
                PathBuf::from(r"D:\Install\Claude\Claude.exe"),
                PathBuf::from(r"D:\Uninstall\Claude\Claude.exe"),
            ]
        );
    }

    #[test]
    fn display_name_matches_the_product_with_or_without_a_version() {
        for name in ["ZCode", "zcode", " ZCode 4.0.0 ", "ZCode v4.0.0"] {
            assert!(is_display_name_of(name, "ZCode"), "{name}");
        }
        assert!(is_display_name_of("WorkBuddy 5.12.1", "WorkBuddy"));
        for name in ["WorkBuddy AI", "WorkBuddy AI 5.9.4", "WorkBuddyX", ""] {
            assert!(!is_display_name_of(name, "WorkBuddy"), "{name}");
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn finds_the_app_bundle_in_any_applications_dir() {
        let tmp = tempfile::tempdir().unwrap();
        let dirs = [tmp.path().join("system"), tmp.path().join("user")];
        // 同名前缀的另一个应用、没有 Info.plist 的空壳都不算
        let contents = |dir: &PathBuf, app: &str| dir.join(app).join("Contents");
        std::fs::create_dir_all(contents(&dirs[0], "WorkBuddy.app")).unwrap();
        let other = contents(&dirs[0], "WorkBuddy AI.app");
        std::fs::create_dir_all(&other).unwrap();
        std::fs::write(other.join("Info.plist"), "").unwrap();
        assert!(!is_macos_bundle(&dirs[0].join("WorkBuddy.app")));
        assert!(is_macos_bundle(&dirs[0].join("WorkBuddy AI.app")));

        let installed = contents(&dirs[1], "WorkBuddy.app");
        std::fs::create_dir_all(&installed).unwrap();
        std::fs::write(installed.join("Info.plist"), "").unwrap();
        assert!(bundle_in(&dirs, "WorkBuddy"));
    }

    fn entry(name: &str, version: Option<&str>, icon: Option<String>) -> UninstallEntry {
        UninstallEntry {
            display_name: name.into(),
            display_version: version.map(Into::into),
            display_icon: icon,
            ..Default::default()
        }
    }

    #[test]
    fn windows_detection_matches_registry_and_ignores_ide_or_stale_entries() {
        for name in [
            "Antigravity",
            "Antigravity 2.34.0",
            "Antigravity v2.34.0",
            "Antigravity Desktop",
        ] {
            assert!(is_display_name_of(name, "Antigravity"), "{name}");
        }
        for name in [
            "Antigravity IDE",
            "Antigravity IDE 1.0.0",
            "Antigravity CLI",
        ] {
            assert!(!is_display_name_of(name, "Antigravity"), "{name}");
        }
        for name in [
            "DeepSeek Harness CLI",
            "深度求索 Harness",
            "DeepSeek Harness 测试",
        ] {
            assert!(!is_display_name_of(name, "DeepSeek Harness"), "{name}");
        }

        let tmp = tempfile::tempdir().unwrap();
        let app = |dir: &str| {
            let dir = tmp.path().join(dir);
            std::fs::create_dir_all(dir.join("resources/app")).unwrap();
            let exe = dir.join("Antigravity.exe");
            std::fs::write(&exe, b"mz").unwrap();
            exe
        };
        let exe = app("custom");
        let ide_exe = app("ide");
        std::fs::write(tmp.path().join("ide/resources/app/product.json"), "{}").unwrap();
        let icon = |exe: &Path| Some(format!("\"{}\",0", exe.display()));
        let detect = |entries: &[UninstallEntry], defaults: &[PathBuf]| {
            detect_windows("Antigravity", entries, defaults)
        };

        let other = entry("Antigravity IDE 1.0.0", Some("1.0.0"), icon(&exe));
        let ide = entry("Antigravity", Some("1.9.0"), icon(&ide_exe));
        let gone = tmp.path().join("gone/Antigravity.exe");
        let stale = entry("Antigravity 2.33.0", Some("2.33.0"), icon(&gone));
        let current = entry("Antigravity 2.34.0", None, icon(&exe));
        assert_eq!(
            detect(&[other, ide.clone(), stale.clone(), current], &[]),
            Some((exe.clone(), Some("2.34.0".into())))
        );
        assert_eq!(detect(&[ide], &[ide_exe]), None);

        // 残留项不算装了，它的版本号也不能安到默认位置的新安装上
        let default = std::slice::from_ref(&exe);
        assert_eq!(detect(std::slice::from_ref(&stale), &[]), None);
        assert_eq!(detect(&[stale], default), Some((exe.clone(), None)));
        assert_eq!(detect(&[], default), Some((exe.clone(), None)));
        let pathless = entry("Antigravity 2.34.0", Some("2.34.0"), None);
        assert_eq!(
            detect(&[pathless], default),
            Some((exe.clone(), Some("2.34.0".into())))
        );

        // electron-builder 的 DisplayIcon 可能是 uninstallerIcon.ico，这时靠卸载程序所在目录
        let by_uninstaller = UninstallEntry {
            uninstall_string: Some(format!(
                "\"{}\" /currentuser",
                exe.with_file_name("Uninstall Antigravity.exe").display()
            )),
            ..entry(
                "Antigravity",
                Some("2.34.0"),
                icon(&exe.with_file_name("uninstallerIcon.ico")),
            )
        };
        assert_eq!(
            detect(&[by_uninstaller], &[]),
            Some((exe, Some("2.34.0".into())))
        );
    }

    #[test]
    fn windows_detection_supports_multiple_exe_names_and_desktop_version_prefix() {
        for name in [
            "OpenCode",
            "OpenCode Desktop",
            "OpenCode 2.6.4",
            "OpenCode Desktop 2.6.4",
            "OpenCode Desktop v2.6.4",
        ] {
            assert!(is_display_name_of(name, "OpenCode"), "{name}");
        }
        for name in [
            "OpenCode DesktopFoo",
            "OpenCode CLI",
            "OpenCode Desktop CLI",
        ] {
            assert!(!is_display_name_of(name, "OpenCode"), "{name}");
        }

        let tmp = tempfile::tempdir().unwrap();
        let v26_dir = tmp.path().join("ai.opencode.desktop");
        std::fs::create_dir_all(&v26_dir).unwrap();
        let v26_exe = v26_dir.join("opencode-desktop.exe");
        std::fs::write(&v26_exe, b"mz").unwrap();

        let v25_dir = tmp.path().join("@opencode-aidesktop");
        std::fs::create_dir_all(&v25_dir).unwrap();
        let v25_exe = v25_dir.join("OpenCode.exe");
        std::fs::write(&v25_exe, b"mz").unwrap();

        let exe_names = ["opencode-desktop.exe", "OpenCode.exe"];
        let icon = |exe: &Path| Some(format!("\"{}\",0", exe.display()));

        // v2.6.x via DisplayIcon (version parsed from "OpenCode Desktop 2.6.4")
        let by_icon = entry("OpenCode Desktop 2.6.4", None, icon(&v26_exe));
        assert_eq!(
            detect_windows_exes("OpenCode", &exe_names, &[by_icon], &[]),
            Some((v26_exe.clone(), Some("2.6.4".into())))
        );

        // v2.6.x via InstallLocation
        let by_location = UninstallEntry {
            install_location: Some(format!("\"{}\"", v26_dir.display())),
            ..entry("OpenCode Desktop", Some("2.6.4"), None)
        };
        assert_eq!(
            detect_windows_exes("OpenCode", &exe_names, &[by_location], &[]),
            Some((v26_exe.clone(), Some("2.6.4".into())))
        );

        // v2.6.x via UninstallString
        let by_uninstaller = UninstallEntry {
            uninstall_string: Some(format!(
                "\"{}\" /S",
                v26_dir.join("uninstall.exe").display()
            )),
            ..entry("OpenCode", Some("2.6.4"), None)
        };
        assert_eq!(
            detect_windows_exes("OpenCode", &exe_names, &[by_uninstaller], &[]),
            Some((v26_exe.clone(), Some("2.6.4".into())))
        );

        // v2.6.x via default_exes when registry has only a stale entry
        let stale = entry(
            "OpenCode Desktop 2.6.0",
            Some("2.6.0"),
            icon(&tmp.path().join("gone/opencode-desktop.exe")),
        );
        assert_eq!(
            detect_windows_exes(
                "OpenCode",
                &exe_names,
                &[stale],
                &[v26_exe.clone(), v25_exe.clone()],
            ),
            Some((v26_exe, None))
        );

        // Legacy v2.5.x via DisplayIcon
        let legacy = entry("OpenCode 2.5.1", Some("2.5.1"), icon(&v25_exe));
        assert_eq!(
            detect_windows_exes("OpenCode", &exe_names, &[legacy], &[]),
            Some((v25_exe, Some("2.5.1".into())))
        );
    }

    #[test]
    fn windows_detection_matching_rejects_standalone_cli_registry_entry_and_version_leak() {
        let tmp = tempfile::tempdir().unwrap();
        let winget_dir = tmp.path().join("winget/opencode");
        let winget_exe = winget_dir.join("opencode.exe");
        std::fs::create_dir_all(&winget_dir).unwrap();
        std::fs::write(&winget_exe, b"").unwrap();

        let desktop_dir = tmp.path().join("Programs/ai.opencode.desktop");
        let desktop_exe = desktop_dir.join("opencode-desktop.exe");
        std::fs::create_dir_all(&desktop_dir).unwrap();
        std::fs::write(&desktop_exe, b"").unwrap();

        let is_desktop_exe = |exe: &Path| {
            exe.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.eq_ignore_ascii_case("opencode-desktop.exe"))
        };
        let exe_names = ["opencode-desktop.exe", "OpenCode.exe"];
        let winget_entry = UninstallEntry {
            display_name: "opencode".into(),
            display_version: Some("1.9.9".into()),
            display_icon: Some(format!("\"{}\",0", winget_exe.display())),
            ..Default::default()
        };

        assert_eq!(
            detect_windows_exes_matching(
                "OpenCode",
                &exe_names,
                std::slice::from_ref(&winget_entry),
                &[],
                is_desktop_exe,
            ),
            None
        );

        // Must not leak the rejected Winget entry's version onto the fallback desktop exe.
        assert_eq!(
            detect_windows_exes_matching(
                "OpenCode",
                &exe_names,
                &[winget_entry],
                std::slice::from_ref(&desktop_exe),
                is_desktop_exe,
            ),
            Some((desktop_exe, None))
        );
    }

    #[test]
    fn macos_detection_reads_info_plist_and_ignores_missing_or_ide_bundles() {
        let tmp = tempfile::tempdir().unwrap();
        let bundle = |name: &str, version: &str| {
            let bundle = tmp.path().join(name);
            std::fs::create_dir_all(bundle.join("Contents/Resources/app")).unwrap();
            std::fs::write(
                bundle.join("Contents/Info.plist"),
                format!("<plist><dict><key>CFBundleName</key><string>App</string>\n<key>CFBundleShortVersionString</key>\n<string>{version}</string></dict></plist>"),
            )
            .unwrap();
            bundle
        };
        let empty = tmp.path().join("Empty.app");
        std::fs::create_dir_all(&empty).unwrap();
        let ide = bundle("IDE.app", "1.0.0");
        std::fs::write(ide.join("Contents/Resources/app/product.json"), "{}").unwrap();
        let app = bundle("DeepSeek Harness.app", "0.3.0-rc.2");
        assert_eq!(
            detect_macos(&[tmp.path().join("Missing.app"), empty, ide, app.clone()]),
            Some((app, Some("0.3.0-rc.2".into())))
        );
        assert_eq!(info_plist_version("bplist00..."), None);
    }

    #[test]
    fn windows_scoop_detection_finds_portable_desktop_apps_and_reads_manifest_version() {
        let tmp = tempfile::tempdir().unwrap();
        let apps = tmp.path().join("scoop/apps");

        // 同名 Antigravity IDE（VS Code 系）应被忽略
        let ide_dir = apps.join("antigravity-ide/current");
        std::fs::create_dir_all(ide_dir.join("resources/app")).unwrap();
        std::fs::write(ide_dir.join("Antigravity.exe"), b"mz").unwrap();
        std::fs::write(ide_dir.join("resources/app/product.json"), "{}").unwrap();
        std::fs::write(ide_dir.join("manifest.json"), r#"{"version":"1.0.0"}"#).unwrap();

        // 真正的 Antigravity Desktop（新版 Scoop 的 scoop-manifest.json，带 UTF-8 BOM）
        let agy_dir = apps.join("antigravity/current");
        std::fs::create_dir_all(agy_dir.join("resources")).unwrap();
        let agy_exe = agy_dir.join("Antigravity.exe");
        std::fs::write(&agy_exe, b"mz").unwrap();
        std::fs::write(
            agy_dir.join("scoop-manifest.json"),
            b"\xef\xbb\xbf{\"version\":\"v2.35.1\"}",
        )
        .unwrap();

        assert_eq!(
            detect_windows_exes_with_scoop(
                "Antigravity",
                &["Antigravity.exe"],
                &[],
                &[],
                std::slice::from_ref(&apps),
                |_| true,
            ),
            Some((agy_exe.clone(), Some("2.35.1".into())))
        );

        // 残留注册表项不应覆盖 Scoop 清单里的版本，且默认安装位置优先于 Scoop
        let default_exe = tmp.path().join("Programs/antigravity/Antigravity.exe");
        std::fs::create_dir_all(default_exe.parent().unwrap()).unwrap();
        std::fs::write(&default_exe, b"mz").unwrap();
        let stale = entry(
            "Antigravity 2.0.0",
            Some("2.0.0"),
            Some(format!(
                "\"{}\",0",
                tmp.path().join("gone/Antigravity.exe").display()
            )),
        );
        assert_eq!(
            detect_windows_exes_with_scoop(
                "Antigravity",
                &["Antigravity.exe"],
                std::slice::from_ref(&stale),
                &[],
                std::slice::from_ref(&apps),
                |_| true,
            ),
            Some((agy_exe, Some("2.35.1".into())))
        );
        assert_eq!(
            detect_windows_exes_with_scoop(
                "Antigravity",
                &["Antigravity.exe"],
                &[stale],
                std::slice::from_ref(&default_exe),
                std::slice::from_ref(&apps),
                |_| true,
            ),
            Some((default_exe, None))
        );
    }

    #[test]
    fn windows_scoop_detection_supports_nested_shortcuts_squirrel_and_rejects_cli_or_traversal() {
        let tmp = tempfile::tempdir().unwrap();
        let apps = tmp.path().join("scoop/apps");

        // Claude Code CLI（独立 claude.exe，无 resources/app.asar / Update.exe）必须被拒绝
        let cli_dir = apps.join("claude-code/current");
        std::fs::create_dir_all(&cli_dir).unwrap();
        std::fs::write(cli_dir.join("Claude.exe"), b"mz").unwrap();
        std::fs::write(cli_dir.join("manifest.json"), r#"{"version":"2.1.0"}"#).unwrap();

        assert_eq!(
            find_windows_scoop_app_in(
                std::slice::from_ref(&apps),
                &["Claude.exe"],
                is_claude_desktop_exe,
            ),
            None
        );

        // manifest.json 里带越界路径的恶意项必须被拒绝
        let outside = tmp.path().join("evil");
        std::fs::create_dir_all(outside.join("resources")).unwrap();
        std::fs::write(outside.join("Claude.exe"), b"mz").unwrap();
        std::fs::write(outside.join("resources/app.asar"), b"asar").unwrap();
        let traversal_dir = apps.join("a-traversal/current");
        std::fs::create_dir_all(&traversal_dir).unwrap();
        std::fs::write(
            traversal_dir.join("manifest.json"),
            r#"{"version":"9.9.9","shortcuts":[["..\\..\\..\\evil\\Claude.exe","Claude"]]}"#,
        )
        .unwrap();
        assert_eq!(
            find_windows_scoop_app_in(
                std::slice::from_ref(&apps),
                &["Claude.exe"],
                is_claude_desktop_exe,
            ),
            None
        );

        // 未拍平子目录（architecture.64bit.shortcuts -> lib\net45\Claude.exe）应命中
        let nested_dir = apps.join("claude-desktop/current");
        let nested_exe = nested_dir.join("lib/net45/Claude.exe");
        std::fs::create_dir_all(nested_dir.join("lib/net45/resources")).unwrap();
        std::fs::write(&nested_exe, b"mz").unwrap();
        std::fs::write(nested_dir.join("lib/net45/resources/app.asar"), b"asar").unwrap();
        std::fs::write(
            nested_dir.join("manifest.json"),
            r#"{"version":"0.14.2","architecture":{"64bit":{"shortcuts":[["lib\\net45\\Claude.exe","Claude"]]}}}"#,
        )
        .unwrap();
        assert_eq!(
            find_windows_scoop_app_in(
                std::slice::from_ref(&apps),
                &["Claude.exe"],
                is_claude_desktop_exe,
            ),
            Some((nested_exe, Some("0.14.2".into())))
        );

        // Squirrel 布局（Update.exe + app-*，选版本号最高的 app-0.15.0）
        let squirrel_apps = tmp.path().join("scoop2/apps");
        let sq_dir = squirrel_apps.join("claude/current");
        std::fs::create_dir_all(sq_dir.join("app-0.9.0/resources")).unwrap();
        std::fs::create_dir_all(sq_dir.join("app-0.15.0/resources")).unwrap();
        std::fs::write(sq_dir.join("Update.exe"), b"mz").unwrap();
        std::fs::write(sq_dir.join("app-0.9.0/Claude.exe"), b"mz").unwrap();
        std::fs::write(sq_dir.join("app-0.9.0/resources/app.asar"), b"asar").unwrap();
        let newest_sq_exe = sq_dir.join("app-0.15.0/Claude.exe");
        std::fs::write(&newest_sq_exe, b"mz").unwrap();
        std::fs::write(sq_dir.join("app-0.15.0/resources/app.asar"), b"asar").unwrap();
        std::fs::write(sq_dir.join("manifest.json"), r#"{"version":"0.15.0"}"#).unwrap();
        assert_eq!(
            find_windows_scoop_app_in(&[squirrel_apps], &["Claude.exe"], is_claude_desktop_exe,),
            Some((newest_sq_exe, Some("0.15.0".into())))
        );
    }

    #[test]
    fn scoop_config_and_shims_root_resolution_handles_bom_and_ignores_non_scoop() {
        let tmp = tempfile::tempdir().unwrap();
        let config_path = tmp.path().join("config.json");
        std::fs::write(
            &config_path,
            b"\xef\xbb\xbf{\"ROOT_PATH\":\"D:\\\\Scoop\",\"global_path\":\"E:\\\\ScoopGlobal\"}",
        )
        .unwrap();
        assert_eq!(
            read_scoop_config_roots(&config_path),
            vec![PathBuf::from(r"D:\Scoop"), PathBuf::from(r"E:\ScoopGlobal")]
        );

        let custom_scoop = tmp.path().join("my-tools");
        let custom_shims = custom_scoop.join("shims");
        std::fs::create_dir_all(custom_scoop.join("apps")).unwrap();
        std::fs::create_dir_all(&custom_shims).unwrap();
        // 没有 scoop.cmd / scoop.ps1 且父目录不叫 scoop 时不误认
        assert_eq!(scoop_root_from_shims_dir(&custom_shims), None);

        std::fs::write(custom_shims.join("scoop.cmd"), "").unwrap();
        assert_eq!(scoop_root_from_shims_dir(&custom_shims), Some(custom_scoop));

        let mise_shims = tmp.path().join("mise/shims");
        std::fs::create_dir_all(&mise_shims).unwrap();
        assert_eq!(scoop_root_from_shims_dir(&mise_shims), None);
    }

    #[cfg(windows)]
    #[test]
    #[serial_test::serial]
    fn windows_scoop_apps_dirs_respects_test_home_isolation_and_config_json() {
        let tmp = tempfile::tempdir().unwrap();
        let custom_root = tmp.path().join("custom-scoop");
        std::fs::create_dir_all(custom_root.join("apps")).unwrap();
        std::fs::create_dir_all(tmp.path().join("scoop/apps")).unwrap();
        std::fs::create_dir_all(tmp.path().join(".config/scoop")).unwrap();
        std::fs::write(
            tmp.path().join(".config/scoop/config.json"),
            serde_json::json!({ "root_path": custom_root.to_string_lossy() }).to_string(),
        )
        .unwrap();

        let _env = crate::test_support::EnvVars::new().set("CC_SWITCH_TEST_HOME", tmp.path());
        assert_eq!(
            windows_scoop_apps_dirs(),
            vec![custom_root.join("apps"), tmp.path().join("scoop/apps")]
        );
    }
}
