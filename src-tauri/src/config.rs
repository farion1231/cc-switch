use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::fs;
use std::io::Write;
use std::path::{Component, Path, PathBuf};

use crate::error::AppError;

/// 获取用户主目录，带回退和日志
///
/// ## Windows 注意事项
///
/// - `dirs::home_dir()` 在 Windows 上使用 `SHGetKnownFolderPath(FOLDERID_Profile)`，
///   返回的是真实用户目录（类似 `C:\\Users\\Alice`），与 v3.10.2 行为一致。
/// - 不要直接使用 `HOME` 环境变量：它可能由 Git/Cygwin/MSYS 等第三方工具注入，
///   且不一定等于用户目录，可能导致 `.cc-switch/cc-switch.db` 路径变化，从而“看起来像数据丢失”。
///
/// ## 测试隔离
///
/// 为了让 Windows CI/本地测试能稳定隔离真实用户数据，可通过 `CC_SWITCH_TEST_HOME`
/// 显式覆盖 home dir（仅用于测试/调试场景）。
pub fn get_home_dir() -> PathBuf {
    if let Some(home) = test_home_override() {
        return home;
    }

    dirs::home_dir().unwrap_or_else(|| {
        log::warn!("无法获取用户主目录，回退到当前目录");
        PathBuf::from(".")
    })
}

/// Match a sealed application bundle against a known Apple Developer ID.
#[cfg(target_os = "macos")]
pub(crate) fn macos_has_developer_signature(bundle: &Path, identifier: &str, team: &str) -> bool {
    let requirement = format!(
        r#"=anchor apple generic and identifier "{identifier}" and certificate 1[field.1.2.840.113635.100.6.2.6] exists and certificate leaf[field.1.2.840.113635.100.6.1.13] exists and certificate leaf[subject.OU] = "{team}""#
    );
    std::process::Command::new("/usr/bin/codesign")
        .args(["--verify", "--strict", "-R", &requirement])
        .arg(bundle)
        .output()
        .is_ok_and(|output| output.status.success())
}

/// 检测路径是否为 WSL 网络路径（如 \\wsl$\Ubuntu\... 或 \\wsl.localhost\Ubuntu\...）
/// 注意：仅检测直接 UNC 路径，映射磁盘符（如 Z: -> \\wsl$\...）无法检测
#[cfg(windows)]
pub(crate) fn is_wsl_path(path: &Path) -> bool {
    use std::path::Prefix;
    if let Some(Component::Prefix(prefix)) = path.components().next() {
        match prefix.kind() {
            Prefix::UNC(server, _) | Prefix::VerbatimUNC(server, _) => {
                let s = server.to_string_lossy();
                s.eq_ignore_ascii_case("wsl$") || s.eq_ignore_ascii_case("wsl.localhost")
            }
            _ => false,
        }
    } else {
        false
    }
}

#[cfg(not(windows))]
pub(crate) fn is_wsl_path(_path: &Path) -> bool {
    false
}

fn strip_ascii_prefix_ignore_case<'a>(raw: &'a str, prefix: &str) -> Option<&'a str> {
    let bytes = raw.as_bytes().get(..prefix.len())?;
    bytes
        .eq_ignore_ascii_case(prefix.as_bytes())
        .then(|| &raw[prefix.len()..])
}

/// Convert a WSL UNC path (`\\wsl.localhost\<distro>\...`, `\\wsl$\<distro>\...`,
/// `//wsl.localhost/<distro>/...`, or `\\?\UNC\wsl.localhost\<distro>\...`) into
/// `(distro, linux_path)`. Safe for arbitrary UTF-8 (including characters whose
/// lowercase form changes byte length, such as `İ`), validates the distro name,
/// and rejects `.` / `..` / control characters.
pub(crate) fn wsl_unc_to_linux(raw: &str) -> Option<(String, String)> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.chars().any(char::is_control) {
        return None;
    }

    let after_unc = strip_ascii_prefix_ignore_case(trimmed, r"\\?\UNC\")
        .or_else(|| strip_ascii_prefix_ignore_case(trimmed, "//?/UNC/"))
        .or_else(|| trimmed.strip_prefix(r"\\"))
        .or_else(|| trimmed.strip_prefix("//"))?;

    let mut parts = after_unc.split(['\\', '/']);
    let server = parts.next()?;
    if !(server.eq_ignore_ascii_case("wsl.localhost") || server.eq_ignore_ascii_case("wsl$")) {
        return None;
    }

    let distro = parts.next()?;
    if distro.is_empty()
        || distro.len() > 64
        || !distro
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
    {
        return None;
    }

    let mut linux = String::new();
    for segment in parts {
        if segment.is_empty() {
            continue;
        }
        if segment == "." || segment == ".." {
            return None;
        }
        linux.push('/');
        linux.push_str(segment);
    }
    if linux.is_empty() {
        linux.push('/');
    }
    Some((distro.to_string(), linux))
}

/// Cross-platform check for a WSL UNC path string (including `\\?\UNC\wsl...`).
pub(crate) fn is_wsl_unc_str(raw: &str) -> bool {
    wsl_unc_to_linux(raw).is_some()
}

/// Map a Windows path (either a WSL UNC path for `distro`, or a local drive path
/// like `C:\Users\...` / `\\?\C:\...`) into a Linux path inside `distro`.
/// Returns `None` for paths belonging to a different WSL distro or unsupported UNC shares.
#[cfg(any(target_os = "windows", test))]
pub(crate) fn path_into_wsl(raw: &str, distro: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.chars().any(char::is_control) {
        return None;
    }

    if let Some((path_distro, linux)) = wsl_unc_to_linux(trimmed) {
        return path_distro.eq_ignore_ascii_case(distro).then_some(linux);
    }

    let without_verbatim = trimmed
        .strip_prefix(r"\\?\")
        .or_else(|| trimmed.strip_prefix("//?/"))
        .unwrap_or(trimmed);
    let bytes = without_verbatim.as_bytes();
    if bytes.len() < 2 || !bytes[0].is_ascii_alphabetic() || bytes[1] != b':' {
        return None;
    }
    if bytes.len() > 2 && bytes[2] != b'\\' && bytes[2] != b'/' {
        return None;
    }
    let drive = (bytes[0] as char).to_ascii_lowercase();
    let rest = &without_verbatim[2..];

    let mut linux = format!("/mnt/{drive}");
    for segment in rest.split(['\\', '/']) {
        if segment.is_empty() {
            continue;
        }
        if segment == "." || segment == ".." {
            return None;
        }
        linux.push('/');
        linux.push_str(segment);
    }
    Some(linux)
}

/// Verify that `path` stays inside `root`. Uses `canonicalize()` first (protecting
/// against symlink escapes on local filesystems), and falls back to lexical containment
/// only when `root` is a WSL UNC path whose 9P share fails `canonicalize()`.
pub(crate) fn path_stays_inside(root: &Path, path: &Path) -> Result<PathBuf, String> {
    match (root.canonicalize(), path.canonicalize()) {
        (Ok(canon_root), Ok(canon_path)) => {
            if canon_path.starts_with(&canon_root) {
                Ok(canon_path)
            } else {
                Err(format!(
                    "Path {} is outside {}",
                    path.display(),
                    root.display()
                ))
            }
        }
        (root_res, path_res) => {
            let is_wsl = is_wsl_path(root) || is_wsl_unc_str(&root.to_string_lossy());
            if is_wsl
                && !path
                    .components()
                    .any(|component| matches!(component, Component::ParentDir))
                && path_is_within(root, path)
            {
                return Ok(path.to_path_buf());
            }
            let err = root_res
                .err()
                .or_else(|| path_res.err())
                .map(|e| e.to_string())
                .unwrap_or_else(|| "canonicalize failed".to_string());
            Err(err)
        }
    }
}

/// 临时目录在 WSL 共享路径上时（WSL2 夜间测试），SQLite 拿不到文件锁，
/// 在磁盘上建 SQLite 夹具的测试只能跳过。
#[cfg(test)]
pub(crate) fn sqlite_unsupported_in_temp_dir() -> bool {
    let temp = std::env::temp_dir();
    let unsupported = is_wsl_path(&temp);
    if unsupported {
        eprintln!(
            "temp dir {} is a WSL share where SQLite cannot lock; skipping",
            temp.display()
        );
    }
    unsupported
}

/// `CC_SWITCH_TEST_HOME` 的覆盖值（测试/调试用的 home 覆盖）。
///
/// 返回 `Some` 即表示显式覆盖生效——此时任何基于“库里有没有 db”的启发式回退
/// 都不该再介入，否则测试会被引导到真实用户数据上。
///
/// 用 `var_os` 而非 `var`：非 Unicode 的取值只应让路径变 lossy，而不该让
/// “覆盖是否存在”的判断失效、进而退回真实用户目录。
pub(crate) fn test_home_override() -> Option<PathBuf> {
    let raw = std::env::var_os("CC_SWITCH_TEST_HOME")?;
    // to_string_lossy 的结果必须先绑住，否则 trim 借的是一个已释放的临时值。
    let lossy = raw.to_string_lossy();
    let trimmed = lossy.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(PathBuf::from(trimmed))
    }
}

/// 获取 Claude Code 配置目录路径
pub fn get_claude_config_dir() -> PathBuf {
    if let Some(custom) = crate::settings::get_override_dir(&crate::app_config::AppType::Claude) {
        return custom;
    }

    get_home_dir().join(".claude")
}

/// 默认 Claude MCP 配置文件路径 (~/.claude.json)
pub fn get_default_claude_mcp_path() -> PathBuf {
    get_home_dir().join(".claude.json")
}

fn normalize_path_lexically(path: &Path) -> PathBuf {
    let mut normalized = PathBuf::new();

    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                if !normalized.pop() {
                    normalized.push(component.as_os_str());
                }
            }
            Component::Normal(part) => normalized.push(part),
            Component::RootDir | Component::Prefix(_) => normalized.push(component.as_os_str()),
        }
    }

    normalized
}

fn comparable_path_key(path: &Path) -> String {
    let mut key = normalize_path_lexically(path).to_string_lossy().to_string();

    #[cfg(windows)]
    {
        key = key.replace('\\', "/");
    }

    while key.len() > 1 && key.ends_with('/') {
        key.pop();
    }

    #[cfg(windows)]
    {
        key.make_ascii_lowercase();
    }

    key
}

fn path_eq_lexical(left: &Path, right: &Path) -> bool {
    comparable_path_key(left) == comparable_path_key(right)
}

/// Returns true when `path` is lexically contained within `base`.
///
/// Both paths are normalized lexically (without hitting the filesystem), so
/// this works for non-existent paths. It is **not** a symlink defense: a
/// symlink inside `base` can still lead a resolved path outside it. Callers
/// that go on to open the file must canonicalize the existing path and
/// re-verify containment (see `resolve_cc_switch_catalog_path`).
/// On Windows the comparison is case-insensitive.
pub(crate) fn path_is_within(base: &Path, path: &Path) -> bool {
    let base_key = comparable_path_key(base);
    let path_key = comparable_path_key(path);

    if path_key == base_key {
        return true;
    }

    let prefix = format!("{base_key}/");
    path_key.starts_with(&prefix)
}

#[cfg(windows)]
fn derive_wsl_default_mcp_path(dir: &Path) -> Option<PathBuf> {
    use std::path::Prefix;

    let normalized = normalize_path_lexically(dir);
    let mut components = normalized.components();
    let prefix = match components.next()? {
        Component::Prefix(prefix) => prefix,
        _ => return None,
    };

    let server = match prefix.kind() {
        Prefix::UNC(server, _) | Prefix::VerbatimUNC(server, _) => server.to_string_lossy(),
        _ => return None,
    };

    if !server.eq_ignore_ascii_case("wsl$") && !server.eq_ignore_ascii_case("wsl.localhost") {
        return None;
    }

    let mut parts = Vec::new();
    for component in components {
        match component {
            Component::RootDir | Component::CurDir => {}
            Component::Normal(part) => parts.push(part.to_string_lossy().to_string()),
            Component::ParentDir | Component::Prefix(_) => return None,
        }
    }

    let is_wsl_home_default =
        parts.len() == 3 && parts[0] == "home" && !parts[1].is_empty() && parts[2] == ".claude";
    let is_wsl_root_default = parts.len() == 2 && parts[0] == "root" && parts[1] == ".claude";

    if is_wsl_home_default || is_wsl_root_default {
        return normalized
            .parent()
            .map(|parent| parent.join(".claude.json"));
    }

    None
}

/// Derive the WSL-side home directory from a WSL UNC path inside a user's
/// home: `\\wsl$\<distro>\home\<user>\...` -> `\\wsl$\<distro>\home\<user>`,
/// and `\\wsl.localhost\<distro>\root\...` -> `\\wsl.localhost\<distro>\root`.
/// Returns None for non-WSL paths and for WSL paths outside a home directory
/// (e.g. `\\wsl$\<distro>\etc`), where no home can be derived safely.
#[cfg(windows)]
pub(crate) fn derive_wsl_home_dir(dir: &Path) -> Option<PathBuf> {
    use std::path::Prefix;

    let normalized = normalize_path_lexically(dir);
    let mut components = normalized.components();
    let prefix = match components.next()? {
        Component::Prefix(prefix) => prefix,
        _ => return None,
    };

    let server = match prefix.kind() {
        Prefix::UNC(server, _) | Prefix::VerbatimUNC(server, _) => server.to_string_lossy(),
        _ => return None,
    };

    if !server.eq_ignore_ascii_case("wsl$") && !server.eq_ignore_ascii_case("wsl.localhost") {
        return None;
    }

    let mut parts = Vec::new();
    for component in components {
        match component {
            Component::RootDir | Component::CurDir => {}
            Component::Normal(part) => parts.push(part.to_string_lossy().to_string()),
            Component::ParentDir | Component::Prefix(_) => return None,
        }
    }

    let home_len = match parts.as_slice() {
        [home, user, ..] if home == "home" && !user.is_empty() => 2,
        [root, ..] if root == "root" => 1,
        _ => return None,
    };

    // Rebuild prefix + root + the first `home_len` components.
    let mut home_dir = PathBuf::new();
    let mut normal_seen = 0usize;
    for component in normalized.components() {
        match component {
            Component::Prefix(_) | Component::RootDir => home_dir.push(component.as_os_str()),
            Component::Normal(_) if normal_seen < home_len => {
                home_dir.push(component.as_os_str());
                normal_seen += 1;
            }
            _ => break,
        }
    }
    Some(home_dir)
}

fn default_mcp_path_for_config_dir(dir: &Path) -> Option<PathBuf> {
    let default_config_dir = get_home_dir().join(".claude");
    if path_eq_lexical(dir, &default_config_dir) {
        return Some(get_default_claude_mcp_path());
    }

    #[cfg(windows)]
    {
        if let Some(path) = derive_wsl_default_mcp_path(dir) {
            return Some(path);
        }
    }

    None
}

fn derive_mcp_path_from_override(dir: &Path) -> PathBuf {
    dir.join(".claude.json")
}

/// 获取 Claude MCP 配置文件路径
pub fn get_claude_mcp_path() -> PathBuf {
    if let Some(custom_dir) = crate::settings::get_override_dir(&crate::app_config::AppType::Claude)
    {
        if let Some(path) = default_mcp_path_for_config_dir(&custom_dir) {
            return path;
        }
        return derive_mcp_path_from_override(&custom_dir);
    }
    get_default_claude_mcp_path()
}

/// 获取 Claude Code 主配置文件路径
pub fn get_claude_settings_path() -> PathBuf {
    let dir = get_claude_config_dir();
    let settings = dir.join("settings.json");
    if settings.exists() {
        return settings;
    }
    // 兼容旧版命名：若存在旧文件则继续使用
    let legacy = dir.join("claude.json");
    if legacy.exists() {
        return legacy;
    }
    // 默认新建：回落到标准文件名 settings.json（不再生成 claude.json）
    settings
}

pub(crate) fn get_default_app_config_dir() -> PathBuf {
    get_home_dir().join(".cc-switch")
}

/// 获取应用配置目录路径 (~/.cc-switch)
pub fn get_app_config_dir() -> PathBuf {
    if let Some(custom) = crate::app_store::get_app_config_dir_override() {
        return custom;
    }

    let default_dir = get_default_app_config_dir();

    // 兼容 v3.10.3：当用户环境存在 `HOME` 且与真实用户目录不同，
    // v3.10.3 可能在 `HOME/.cc-switch/` 下创建/使用了数据库。
    // 这里仅在“默认位置没有数据库”时回退到旧位置，避免再次出现“供应商消失”问题，
    // 同时也避免新安装因为 `HOME` 被设置而写入非预期路径。
    //
    // `CC_SWITCH_TEST_HOME` 是测试用的显式 home 覆盖，必须在这里短路：测试的临时
    // 目录本来就不带 cc-switch.db，若不先返回，下面的 HOME 回退会把测试指向真实
    // 用户库（Windows 上 runner 的 HOME 下常常确实有该 db），既污染用户数据，又让
    // 隔离测试读到别人写的状态而失败。
    #[cfg(windows)]
    if test_home_override().is_some() {
        return default_dir;
    }

    #[cfg(windows)]
    {
        let default_db = default_dir.join("cc-switch.db");
        if !default_db.exists() {
            if let Ok(home_env) = std::env::var("HOME") {
                let trimmed = home_env.trim();
                if !trimmed.is_empty() {
                    let legacy_dir = PathBuf::from(trimmed).join(".cc-switch");
                    if legacy_dir.join("cc-switch.db").exists() {
                        log::info!(
                            "Detected v3.10.3 legacy database at {}, using it instead of {}",
                            legacy_dir.display(),
                            default_dir.display()
                        );
                        return legacy_dir;
                    }
                }
            }
        }
    }

    default_dir
}

#[cfg(unix)]
pub(crate) fn ensure_private_default_app_config_dir(dir: &Path) -> Result<(), AppError> {
    use std::io::ErrorKind;
    use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};

    match fs::DirBuilder::new().mode(0o700).create(dir) {
        Ok(()) => {}
        Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
        Err(error) => return Err(AppError::io(dir, error)),
    }

    // Treat a symlink as a user-managed location. Open the directory itself so
    // a concurrent replacement cannot redirect the permission change.
    let metadata = fs::symlink_metadata(dir).map_err(|error| AppError::io(dir, error))?;
    // SAFETY: geteuid takes no arguments and has no memory preconditions.
    let uid = unsafe { libc::geteuid() };
    if metadata.is_symlink() || metadata.uid() != uid {
        return Ok(());
    }
    let open_directory = |flags| {
        fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | flags)
            .open(dir)
    };
    let (directory, path_only) = match open_directory(0) {
        Ok(directory) => (directory, false),
        #[cfg(target_os = "linux")]
        Err(error) if error.kind() == ErrorKind::PermissionDenied => (
            open_directory(libc::O_PATH).map_err(|error| AppError::io(dir, error))?,
            true,
        ),
        #[cfg(target_os = "macos")]
        Err(error) if error.kind() == ErrorKind::PermissionDenied => (
            open_directory(libc::O_SEARCH).map_err(|error| AppError::io(dir, error))?,
            false,
        ),
        Err(error) => return Err(AppError::io(dir, error)),
    };
    let metadata = directory
        .metadata()
        .map_err(|error| AppError::io(dir, error))?;
    if metadata.uid() == uid && metadata.mode() & 0o7777 != 0o700 {
        let permissions = fs::Permissions::from_mode(0o700);
        let result = if path_only {
            set_path_only_directory_permissions(&directory, permissions)
        } else {
            directory.set_permissions(permissions)
        };
        result.map_err(|error| AppError::io(dir, error))?;
    }
    Ok(())
}

#[cfg(unix)]
fn set_path_only_directory_permissions(
    directory: &fs::File,
    permissions: fs::Permissions,
) -> std::io::Result<()> {
    use std::os::fd::AsRawFd;
    use std::os::unix::fs::PermissionsExt;

    // Linux fchmod rejects O_PATH descriptors. Resolving "." through the
    // descriptor only needs search access and keeps the operation on that directory.
    let fd = directory.as_raw_fd();
    let mode = permissions.mode() as libc::mode_t;
    // SAFETY: the directory keeps fd open, and c"." is NUL-terminated.
    if unsafe { libc::fchmodat(fd, c".".as_ptr(), mode, 0) } == 0 {
        return Ok(());
    }
    let error = std::io::Error::last_os_error();
    if error.kind() != std::io::ErrorKind::PermissionDenied {
        return Err(error);
    }

    // With search access also missing, use the procfs link to the same descriptor.
    fs::set_permissions(format!("/proc/self/fd/{fd}"), permissions)
}

/// 获取应用配置文件路径
pub fn get_app_config_path() -> PathBuf {
    get_app_config_dir().join("config.json")
}

/// 读取 JSON 配置文件
pub fn read_json_file<T: for<'a> Deserialize<'a>>(path: &Path) -> Result<T, AppError> {
    if !path.exists() {
        return Err(AppError::Config(format!("文件不存在: {}", path.display())));
    }

    let content = fs::read_to_string(path).map_err(|e| AppError::io(path, e))?;

    serde_json::from_str(&content).map_err(|e| AppError::json(path, e))
}

/// Create a directory and provide a useful error when a Windows directory
/// reparse point exists but its target cannot be reached. Besides a missing
/// target, a process running under RedirectionGuard (inherited from `msiexec`)
/// cannot follow the link either, so the message also suggests a restart.
pub fn ensure_dir_exists(path: &Path) -> Result<(), AppError> {
    match fs::create_dir_all(path) {
        Ok(()) => Ok(()),
        #[cfg(windows)]
        Err(_) if is_unreachable_directory_reparse_point(path) => Err(AppError::localized(
            "config.directory_junction_unreachable",
            format!(
                "无法访问配置目录链接指向的位置：{}。请确认目标磁盘已挂载、目录还在；如果目录能正常打开，请完全退出 CC Switch 后重新打开。",
                path.display()
            ),
            format!(
                "Cannot access the location that the configuration directory link points to: {}. Make sure the target drive is mounted and the directory still exists. If the directory opens normally, quit CC Switch completely and open it again.",
                path.display()
            ),
        )),
        Err(error) => Err(AppError::io(path, error)),
    }
}

#[cfg(windows)]
fn is_unreachable_directory_reparse_point(path: &Path) -> bool {
    use std::os::windows::fs::MetadataExt;

    const FILE_ATTRIBUTE_DIRECTORY: u32 = 0x10;
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;

    let Ok(metadata) = fs::symlink_metadata(path) else {
        return false;
    };
    let attributes = metadata.file_attributes();

    attributes & FILE_ATTRIBUTE_DIRECTORY != 0
        && attributes & FILE_ATTRIBUTE_REPARSE_POINT != 0
        && fs::metadata(path).is_err()
}

/// 递归排序 JSON 对象的键（按字母顺序），确保序列化输出是确定性的
fn sort_json_keys(value: &Value) -> Value {
    match value {
        Value::Object(map) => {
            let mut sorted_map = Map::new();
            let mut keys: Vec<_> = map.keys().collect();
            keys.sort();
            for key in keys {
                sorted_map.insert(key.clone(), sort_json_keys(&map[key]));
            }
            Value::Object(sorted_map)
        }
        Value::Array(arr) => Value::Array(arr.iter().map(sort_json_keys).collect()),
        other => other.clone(),
    }
}

/// 写入 JSON 配置文件并返回实际写入的字节。
pub fn write_json_file_with_contents<T: Serialize>(
    path: &Path,
    data: &T,
) -> Result<Vec<u8>, AppError> {
    // 确保目录存在
    if let Some(parent) = path.parent() {
        ensure_dir_exists(parent)?;
    }

    let contents = sorted_json_bytes(data)?;
    atomic_write(path, &contents)?;
    Ok(contents)
}

pub(crate) fn sorted_json_bytes<T: Serialize>(data: &T) -> Result<Vec<u8>, AppError> {
    let value = serde_json::to_value(data).map_err(|e| AppError::JsonSerialize { source: e })?;
    let sorted_value = sort_json_keys(&value);
    let json = serde_json::to_string_pretty(&sorted_value)
        .map_err(|e| AppError::JsonSerialize { source: e })?;
    Ok(json.into_bytes())
}

/// 写入 JSON 配置文件（键按字母排序，确保确定性输出）
pub fn write_json_file<T: Serialize>(path: &Path, data: &T) -> Result<(), AppError> {
    write_json_file_with_contents(path, data).map(|_| ())
}

/// 同 [`write_json_file`]，用于含凭据的 live 文件（Codex `auth.json`、Claude Code
/// `settings.json`）：Unix 下新文件和替换文件都是 0600。普通写入新建文件时按 umask
/// 落成 0644，Key 就对同机其他用户可读。
pub fn write_json_file_private<T: Serialize>(path: &Path, data: &T) -> Result<(), AppError> {
    atomic_write_private(path, &sorted_json_bytes(data)?)
}

/// 原子写入文本文件（用于 TOML/纯文本）
pub fn write_text_file(path: &Path, data: &str) -> Result<(), AppError> {
    if let Some(parent) = path.parent() {
        ensure_dir_exists(parent)?;
    }
    atomic_write(path, data.as_bytes())
}

/// 同 [`write_text_file`]，用于含凭据的 live 文件（Codex / Grok Build 的
/// `config.toml`，第三方 Key 就写在里面）：Unix 下 0600。
pub fn write_text_file_private(path: &Path, data: &str) -> Result<(), AppError> {
    atomic_write_private(path, data.as_bytes())
}

/// 读 CC Switch 自己的 JSON 数据文件（账号表这类）。没有文件时是默认值；读不了或
/// 解析不了时先把它改名成 `<文件名>.unreadable-<毫秒时间戳>` 留着，再按默认值继续——
/// 否则下一次保存会用空表把里面的数据整份覆盖掉。
pub(crate) fn load_json_or_set_aside<T: serde::de::DeserializeOwned + Default>(
    path: &Path,
    tag: &str,
) -> T {
    let error = match fs::read(path) {
        Ok(bytes) => match serde_json::from_slice(&bytes) {
            Ok(value) => return value,
            Err(error) => error.to_string(),
        },
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return T::default(),
        Err(error) => error.to_string(),
    };
    let mut aside = path.as_os_str().to_owned();
    aside.push(format!(
        ".unreadable-{}",
        chrono::Utc::now().timestamp_millis()
    ));
    let aside = PathBuf::from(aside);
    match fs::rename(path, &aside) {
        Ok(()) => log::warn!(
            "[{tag}] {} 读不了（{error}），已改名为 {} 保留，按空表继续",
            path.display(),
            aside.display()
        ),
        Err(rename_error) => log::warn!(
            "[{tag}] {} 读不了（{error}），改名保留也失败（{rename_error}），按空表继续",
            path.display()
        ),
    }
    T::default()
}

/// 原子写入：写入临时文件后 rename 替换，避免半写状态
pub fn atomic_write(path: &Path, data: &[u8]) -> Result<(), AppError> {
    atomic_write_with_unix_mode(path, data, None)
}

/// 原子写入包含凭据的文件。Unix 上新文件和替换文件始终使用 0600。
pub fn atomic_write_private(path: &Path, data: &[u8]) -> Result<(), AppError> {
    atomic_write_with_unix_mode(path, data, Some(0o600))
}

pub(crate) fn atomic_write_with_unix_mode(
    path: &Path,
    data: &[u8],
    unix_mode: Option<u32>,
) -> Result<(), AppError> {
    stage_write(path, data, unix_mode, false)?.commit()
}

/// 已写好、还没替换目标的临时文件。原子写的前半步：写入引擎先把一次操作涉及的
/// 所有文件都备好临时文件、记下写前意图，再逐个 [`StagedWrite::commit`]。
#[derive(Debug)]
pub struct StagedWrite {
    tmp: PathBuf,
    path: PathBuf,
}

impl StagedWrite {
    pub fn tmp_path(&self) -> &Path {
        &self.tmp
    }

    /// 提交时实际被替换的文件（目标是软链接时为它最终指向的文件）。
    pub fn target(&self) -> &Path {
        &self.path
    }

    /// 放弃这次写入，删掉临时文件。
    pub fn discard(self) {
        let _ = fs::remove_file(&self.tmp);
    }

    /// 用临时文件替换目标（失败时删掉临时文件）。
    pub fn commit(self) -> Result<(), AppError> {
        commit_staged(&self.tmp, &self.path).inspect_err(|_| {
            let _ = fs::remove_file(&self.tmp);
        })
    }
}

/// 写入临时文件：Unix 下 `unix_mode` 为 `None` 时沿用目标文件现有的权限位。
/// `durable` 为真时写完先 fsync，崩溃恢复要靠这份临时文件前滚。
pub(crate) fn stage_write(
    path: &Path,
    data: &[u8],
    unix_mode: Option<u32>,
    durable: bool,
) -> Result<StagedWrite, AppError> {
    #[cfg(not(unix))]
    let _ = unix_mode;

    let resolved = resolve_symlink_target(path);
    let path = resolved.as_path();

    if let Some(parent) = path.parent() {
        ensure_dir_exists(parent)?;
    }

    let parent = path
        .parent()
        .ok_or_else(|| AppError::Config("无效的路径".to_string()))?;
    let file_name = path
        .file_name()
        .ok_or_else(|| AppError::Config("无效的文件名".to_string()))?
        .to_string_lossy()
        .to_string();
    let ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    static TEMP_COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let (tmp, mut file) = (|| -> Result<(PathBuf, fs::File), AppError> {
        let mut last_collision = None;
        for _ in 0..16 {
            let counter = TEMP_COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let candidate = parent.join(format!(
                "{file_name}.tmp.{}.{ts}.{counter}",
                std::process::id()
            ));
            let mut options = fs::OpenOptions::new();
            options.write(true).create_new(true);
            #[cfg(unix)]
            if let Some(mode) = unix_mode {
                use std::os::unix::fs::OpenOptionsExt;
                options.mode(mode);
            }
            match options.open(&candidate) {
                Ok(file) => return Ok((candidate, file)),
                Err(source) if source.kind() == std::io::ErrorKind::AlreadyExists => {
                    last_collision = Some((candidate, source));
                }
                Err(source) => return Err(AppError::io(&candidate, source)),
            }
        }

        let (candidate, source) = last_collision.expect("temporary filename loop must run");
        Err(AppError::io(&candidate, source))
    })()?;

    let written = file
        .write_all(data)
        .and_then(|_| file.flush())
        .and_then(|_| if durable { file.sync_all() } else { Ok(()) });
    if let Err(source) = written {
        drop(file);
        let _ = fs::remove_file(&tmp);
        return Err(AppError::io(&tmp, source));
    }
    drop(file);

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if let Some(mode) = unix_mode {
            if let Err(source) = fs::set_permissions(&tmp, fs::Permissions::from_mode(mode)) {
                let _ = fs::remove_file(&tmp);
                return Err(AppError::io(&tmp, source));
            }
        } else if let Ok(meta) = fs::metadata(path) {
            let perm = meta.permissions().mode();
            let _ = fs::set_permissions(&tmp, fs::Permissions::from_mode(perm));
        }
    }

    Ok(StagedWrite {
        tmp,
        path: path.to_path_buf(),
    })
}

/// 目标是软链接时返回它最终指向的文件（逐跳 `read_link`，相对目标按链接所在目录解析），
/// 否则原样返回。原子写要替换的是这个最终文件：rename 到软链接本身会把链接换成普通
/// 文件（Unix），Windows 的 `ReplaceFileW` 则直接报 os error 1464。只解析最后一段，
/// 不碰路径里的目录软链；除相对目标带 `..` 外不做 `canonicalize`（Windows 上会把路径
/// 改写成 `\\?\` 形式），普通文件原样返回。
/// 悬空链接照样返回它指向的路径，写入时会在那里新建文件、链接保留。
pub(crate) fn resolve_symlink_target(path: &Path) -> PathBuf {
    // 与 Linux 的 MAXSYMLINKS 一致，防止链接成环时死循环。
    const MAX_HOPS: usize = 40;
    let mut current = path.to_path_buf();
    for _ in 0..MAX_HOPS {
        let is_link = fs::symlink_metadata(&current)
            .map(|meta| meta.file_type().is_symlink())
            .unwrap_or(false);
        if !is_link {
            return current;
        }
        let Ok(target) = fs::read_link(&current) else {
            return current;
        };
        current = if target.is_absolute() {
            target
        } else {
            match current.parent() {
                Some(parent) => join_link_target(parent, &target),
                None => target,
            }
        };
    }
    log::warn!("软链接层数过多，按原路径写入: {}", path.display());
    path.to_path_buf()
}

/// 把相对链接目标接到链接所在目录上。目标里有 `..` 时先把目录解析成真实路径再逐段
/// 回退：Windows 按字面折叠 `..`，链接所在目录本身是 junction / 目录软链时会退到
/// 错误的上级目录（Unix 内核按真实路径解析，结果一样）。
fn join_link_target(parent: &Path, target: &Path) -> PathBuf {
    if !target
        .components()
        .any(|component| matches!(component, Component::ParentDir))
    {
        return parent.join(target);
    }
    let Ok(mut resolved) = fs::canonicalize(parent) else {
        return parent.join(target);
    };
    for component in target.components() {
        match component {
            Component::ParentDir => {
                // 已走过的段里也可能有目录软链，回退前先解析成真实路径。
                if let Ok(real) = fs::canonicalize(&resolved) {
                    resolved = real;
                }
                resolved.pop();
            }
            Component::CurDir => {}
            other => resolved.push(other.as_os_str()),
        }
    }
    resolved
}

/// 原子写的后半步：用 `tmp` 替换 `path`。崩溃恢复也用它提交上次留下的临时文件。
/// `path` 是软链接时替换它指向的文件，链接本身保留。
///
/// 失败时临时文件留在原处：写入引擎的 pending 指着它，下次恢复要靠它前滚（目标文件被
/// 占用、只读这类失败，过后多半能补完）。只做一次性原子写的调用方自己删。
pub(crate) fn commit_staged(tmp: &Path, path: &Path) -> Result<(), AppError> {
    let resolved = resolve_symlink_target(path);
    let path = resolved.as_path();
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        use windows_sys::Win32::{
            Foundation::ERROR_NOT_SUPPORTED, Storage::FileSystem::ReplaceFileW,
        };

        // WSL UNC paths reject ReplaceFileW with ERROR_NOT_SUPPORTED (50) on
        // every attempt; treat it as failed up front and let the rename
        // fallback below do the work, instead of burning the syscall (and the
        // retry loop) on each write.
        let skip_replace = is_wsl_path(path);

        let replaced: Vec<u16> = path
            .as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        let replacement: Vec<u16> = tmp
            .as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        let mut completed = false;
        let mut last_error = None;

        for _ in 0..3 {
            // SAFETY: both path buffers are NUL-terminated UTF-16 and remain alive for the
            // duration of the call. Backup, exclusion, and reserved pointers are intentionally null.
            let replaced_ok = if skip_replace {
                0
            } else {
                unsafe {
                    ReplaceFileW(
                        replaced.as_ptr(),
                        replacement.as_ptr(),
                        std::ptr::null(),
                        0,
                        std::ptr::null(),
                        std::ptr::null(),
                    )
                }
            };
            if replaced_ok != 0 {
                completed = true;
                break;
            }

            let replace_error = std::io::Error::last_os_error();
            // WSL UNC paths reject ReplaceFileW with ERROR_NOT_SUPPORTED (50).
            // std::fs::rename uses a different replace-existing API on Windows.
            let replace_not_supported =
                skip_replace || replace_error.raw_os_error() == Some(ERROR_NOT_SUPPORTED as i32);
            if replace_error.kind() != std::io::ErrorKind::NotFound && !replace_not_supported {
                last_error = Some(replace_error);
                break;
            }

            match fs::rename(tmp, path) {
                Ok(()) => {
                    completed = true;
                    break;
                }
                Err(source)
                    if matches!(
                        source.kind(),
                        std::io::ErrorKind::AlreadyExists | std::io::ErrorKind::PermissionDenied
                    ) =>
                {
                    last_error = Some(source);
                }
                Err(source) => {
                    last_error = Some(source);
                    break;
                }
            }
        }

        if !completed {
            let source = last_error.unwrap_or_else(std::io::Error::last_os_error);
            return Err(AppError::IoContext {
                context: format!("原子替换失败: {} -> {}", tmp.display(), path.display()),
                source,
            });
        }
    }

    #[cfg(not(windows))]
    {
        if let Err(source) = fs::rename(tmp, path) {
            return Err(AppError::IoContext {
                context: format!("原子替换失败: {} -> {}", tmp.display(), path.display()),
                source,
            });
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 共享的环境变量互斥锁：改 `HOME` / `CC_SWITCH_TEST_HOME` 这类进程级
    /// 状态的测试都必须经它（配合 `#[serial_test::serial]`）。锁必须放在
    /// 函数里经 `OnceLock` 取用——写成某个测试函数体内的 `static` 只对那一个
    /// 测试可见，等于没有互斥。
    ///
    /// 目前唯一使用者是下面的 Windows 回归测试，故同样 cfg 掉，避免在
    /// Linux/macOS 的 `clippy -D warnings` 里变成 never-used。
    #[cfg(windows)]
    fn env_lock() -> &'static std::sync::Mutex<()> {
        use std::sync::OnceLock;
        static LOCK: OnceLock<std::sync::Mutex<()>> = OnceLock::new();
        LOCK.get_or_init(|| std::sync::Mutex::new(()))
    }

    fn assert_atomic_write_replaces_existing_file(dir: &Path) {
        let path = dir.join("atomic-write-contract.json");
        std::fs::write(&path, b"old contents").unwrap();

        atomic_write(&path, b"new contents").unwrap();

        assert_eq!(std::fs::read(&path).unwrap(), b"new contents");
        let tmp_prefix = "atomic-write-contract.json.tmp.";
        let leftovers: Vec<_> = std::fs::read_dir(dir)
            .unwrap()
            .map(|entry| entry.unwrap())
            .filter(|entry| entry.file_name().to_string_lossy().starts_with(tmp_prefix))
            .map(|entry| entry.path())
            .collect();
        assert!(
            leftovers.is_empty(),
            "temporary files remain: {leftovers:?}"
        );
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn atomic_write_replaces_existing_file() {
        let dir = tempfile::tempdir().unwrap();
        assert_atomic_write_replaces_existing_file(dir.path());
    }

    #[cfg(unix)]
    #[test]
    fn default_app_config_dir_is_private_on_creation_and_upgrade() {
        use std::os::unix::fs::PermissionsExt;

        let home = tempfile::tempdir().unwrap();
        let dir = home.path().join(".cc-switch");
        ensure_private_default_app_config_dir(&dir).unwrap();
        assert_eq!(
            fs::metadata(&dir).unwrap().permissions().mode() & 0o777,
            0o700
        );

        let data = dir.join("existing-data");
        fs::write(&data, b"existing contents").unwrap();
        let upgrade_modes = [
            0o755,
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            0o300,
            #[cfg(target_os = "linux")]
            0o000,
        ];
        for mode in upgrade_modes {
            fs::set_permissions(&dir, fs::Permissions::from_mode(mode)).unwrap();
            ensure_private_default_app_config_dir(&dir).unwrap();

            assert_eq!(
                fs::metadata(&dir).unwrap().permissions().mode() & 0o777,
                0o700
            );
            assert_eq!(fs::read(&data).unwrap(), b"existing contents");
        }
    }

    #[cfg(unix)]
    #[test]
    fn default_app_config_dir_preserves_symlink_target_permissions() {
        use std::os::unix::fs::{symlink, PermissionsExt};

        let home = tempfile::tempdir().unwrap();
        let target = home.path().join("shared-config");
        fs::create_dir(&target).unwrap();
        fs::set_permissions(&target, fs::Permissions::from_mode(0o755)).unwrap();
        let dir = home.path().join(".cc-switch");
        symlink(&target, &dir).unwrap();

        ensure_private_default_app_config_dir(&dir).unwrap();

        assert_eq!(fs::read_link(&dir).unwrap(), target);
        assert_eq!(
            fs::metadata(&target).unwrap().permissions().mode() & 0o777,
            0o755
        );
    }

    #[test]
    fn a_failed_replace_keeps_the_staged_file_for_recovery() {
        let dir = tempfile::tempdir().unwrap();
        // 目标是个非空目录：替换一定失败。
        let path = dir.path().join("target");
        std::fs::create_dir(&path).unwrap();
        std::fs::write(path.join("occupied"), b"x").unwrap();
        let staged = stage_write(&path, b"new contents", Some(0o600), false).unwrap();
        let tmp = staged.tmp_path().to_path_buf();

        assert!(commit_staged(&tmp, &path).is_err());
        assert_eq!(std::fs::read(&tmp).unwrap(), b"new contents");

        // 一次性的原子写不留临时文件。
        assert!(staged.commit().is_err());
        assert!(!tmp.exists());
    }

    /// dotfiles 用户把 settings.json 等配置软链到别的目录（#6764 / #9283）：原子写要
    /// 写透到链接指向的文件，链接本身保留，临时文件建在目标旁边、不留残留。
    #[cfg(unix)]
    #[test]
    fn atomic_write_writes_through_symlinks_and_keeps_them() {
        let dir = tempfile::tempdir().unwrap();
        let dotfiles = dir.path().join("dotfiles");
        let home = dir.path().join("home");
        std::fs::create_dir_all(&dotfiles).unwrap();
        std::fs::create_dir_all(&home).unwrap();
        let real = dotfiles.join("settings.json");
        std::fs::write(&real, b"old contents").unwrap();
        // 相对链接 + 两跳：home/settings.json -> home/hop.json -> ../dotfiles/settings.json
        let hop = home.join("hop.json");
        let link = home.join("settings.json");
        std::os::unix::fs::symlink("../dotfiles/settings.json", &hop).unwrap();
        std::os::unix::fs::symlink("hop.json", &link).unwrap();

        atomic_write_private(&link, b"new contents").unwrap();

        assert!(std::fs::symlink_metadata(&link)
            .unwrap()
            .file_type()
            .is_symlink());
        assert!(std::fs::symlink_metadata(&hop)
            .unwrap()
            .file_type()
            .is_symlink());
        assert_eq!(std::fs::read(&real).unwrap(), b"new contents");
        for d in [&dotfiles, &home] {
            let leftovers: Vec<_> = std::fs::read_dir(d)
                .unwrap()
                .map(|entry| entry.unwrap().file_name().to_string_lossy().to_string())
                .filter(|name| name.contains(".tmp."))
                .collect();
            assert!(
                leftovers.is_empty(),
                "temporary files remain: {leftovers:?}"
            );
        }

        // 写入引擎的两步写（以及崩溃前滚）拿的也是链接路径。
        let staged = stage_write(&link, b"engine contents", None, false).unwrap();
        assert_eq!(
            staged.tmp_path().parent().unwrap().canonicalize().unwrap(),
            dotfiles.canonicalize().unwrap()
        );
        let tmp = staged.tmp_path().to_path_buf();
        commit_staged(&tmp, &link).unwrap();
        assert!(std::fs::symlink_metadata(&link)
            .unwrap()
            .file_type()
            .is_symlink());
        assert_eq!(std::fs::read(&real).unwrap(), b"engine contents");
    }

    /// 链接所在目录本身是目录软链、相对目标带 `..` 时，`..` 要按真实目录回退。
    #[cfg(unix)]
    #[test]
    fn symlink_parent_dir_is_resolved_before_walking_up() {
        let dir = tempfile::tempdir().unwrap();
        let sync = dir.path().join("sync");
        let real_dir = sync.join("claude");
        std::fs::create_dir_all(&real_dir).unwrap();
        let real = sync.join("settings.json");
        std::fs::write(&real, b"old").unwrap();
        std::os::unix::fs::symlink("../settings.json", real_dir.join("settings.json")).unwrap();
        let home = dir.path().join("home");
        std::fs::create_dir_all(&home).unwrap();
        std::os::unix::fs::symlink(&real_dir, home.join(".claude")).unwrap();
        let link = home.join(".claude").join("settings.json");

        assert_eq!(resolve_symlink_target(&link), real.canonicalize().unwrap());
        atomic_write(&link, b"new").unwrap();
        assert_eq!(std::fs::read(&real).unwrap(), b"new");

        // 目标里先经过一个目录软链再回退：`sub/../other.json`，sub -> sync/claude。
        let other = sync.join("other.json");
        std::fs::write(&other, b"old").unwrap();
        std::os::unix::fs::symlink(&real_dir, home.join("sub")).unwrap();
        let link2 = home.join("other.json");
        std::os::unix::fs::symlink("sub/../other.json", &link2).unwrap();
        assert_eq!(
            resolve_symlink_target(&link2),
            other.canonicalize().unwrap()
        );
    }

    #[cfg(unix)]
    #[test]
    fn atomic_write_creates_the_target_of_a_dangling_symlink() {
        let dir = tempfile::tempdir().unwrap();
        let real = dir.path().join("real.json");
        let link = dir.path().join("link.json");
        std::os::unix::fs::symlink(&real, &link).unwrap();

        atomic_write(&link, b"contents").unwrap();

        assert!(std::fs::symlink_metadata(&link)
            .unwrap()
            .file_type()
            .is_symlink());
        assert_eq!(std::fs::read(&real).unwrap(), b"contents");
    }

    #[cfg(windows)]
    #[test]
    fn atomic_write_preserves_destination_when_windows_replace_fails() {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_SHARE_READ;

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        std::fs::write(&path, b"old contents").unwrap();
        let held_file = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ)
            .open(&path)
            .unwrap();

        let result = atomic_write(&path, b"new contents");

        assert!(result.is_err());
        drop(held_file);
        assert_eq!(std::fs::read(&path).unwrap(), b"old contents");
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[cfg(windows)]
    #[test]
    #[ignore = "requires CC_SWITCH_WSL_TEST_DIR to point to a WSL2 UNC directory"]
    fn atomic_write_replaces_existing_wsl_unc_file() {
        let root = PathBuf::from(
            std::env::var_os("CC_SWITCH_WSL_TEST_DIR").expect("CC_SWITCH_WSL_TEST_DIR must be set"),
        );
        let home = get_home_dir();
        let temp = std::env::temp_dir();
        for (name, path) in [
            ("test root", root.as_path()),
            ("test home", home.as_path()),
            ("temporary directory", temp.as_path()),
        ] {
            let unc = path.to_string_lossy();
            assert!(
                unc.starts_with(r"\\wsl.localhost\") || unc.starts_with(r"\\wsl$\"),
                "expected {name} to be a WSL UNC path, got {unc}"
            );
            assert!(
                path.starts_with(&root),
                "expected {name} to be under {}, got {unc}",
                root.display()
            );
        }

        let dir = tempfile::Builder::new()
            .prefix("atomic-write-contract-")
            .tempdir_in(&root)
            .unwrap();
        assert_atomic_write_replaces_existing_file(dir.path());
    }

    #[cfg(windows)]
    #[test]
    fn write_text_file_supports_existing_directory_junction() {
        let temp = tempfile::tempdir().expect("create temp dir");
        let target = temp.path().join("target");
        let junction = temp.path().join("junction");
        fs::create_dir(&target).expect("create junction target");

        let status = std::process::Command::new("cmd")
            .args(["/c", "mklink", "/J"])
            .arg(&junction)
            .arg(&target)
            .status()
            .expect("run mklink");
        assert!(status.success(), "create directory junction");

        fs::create_dir_all(&junction)
            .expect("standard create_dir_all accepts a reachable directory junction");

        let file = junction.join("config.toml");
        write_text_file(&file, "model = \"gpt-test\"\n").expect("write through directory junction");
        assert_eq!(
            fs::read_to_string(target.join("config.toml")).expect("read target file"),
            "model = \"gpt-test\"\n"
        );

        write_text_file_private(&file, "model = \"gpt-private-test\"\n")
            .expect("write private config through directory junction");
        assert_eq!(
            fs::read_to_string(target.join("config.toml")).expect("read private target file"),
            "model = \"gpt-private-test\"\n"
        );

        fs::remove_dir(&junction).expect("remove directory junction");
    }

    #[cfg(windows)]
    #[test]
    fn write_text_file_reports_unreachable_directory_junction_target() {
        let temp = tempfile::tempdir().expect("create temp dir");
        let target = temp.path().join("target");
        let junction = temp.path().join("junction");
        fs::create_dir(&target).expect("create junction target");

        let status = std::process::Command::new("cmd")
            .args(["/c", "mklink", "/J"])
            .arg(&junction)
            .arg(&target)
            .status()
            .expect("run mklink");
        assert!(status.success(), "create directory junction");
        fs::remove_dir(&target).expect("remove junction target");

        let file = junction.join("config.toml");
        for result in [
            write_text_file(&file, "model = \"gpt-test\"\n"),
            write_text_file_private(&file, "model = \"gpt-test\"\n"),
        ] {
            let error = result.expect_err("an unreachable junction target must fail");
            match error {
                AppError::Localized { key, zh, en } => {
                    assert_eq!(key, "config.directory_junction_unreachable");
                    assert!(zh.contains(&junction.display().to_string()));
                    assert!(zh.contains("无法访问配置目录链接指向的位置"));
                    assert!(en.contains(&junction.display().to_string()));
                    assert!(en.contains("Cannot access the location"));
                }
                other => panic!("expected localized junction diagnostic, got {other:?}"),
            }
        }

        fs::remove_dir(&junction).expect("remove directory junction");
    }

    #[test]
    fn derive_mcp_path_from_override_uses_config_dir_for_custom_path() {
        let override_dir = PathBuf::from("/tmp/profile/.claude");
        let derived = derive_mcp_path_from_override(&override_dir);
        assert_eq!(derived, PathBuf::from("/tmp/profile/.claude/.claude.json"));
    }

    #[test]
    fn derive_mcp_path_from_override_uses_config_dir_for_non_hidden_folder() {
        let override_dir = PathBuf::from("/data/claude-config");
        let derived = derive_mcp_path_from_override(&override_dir);
        assert_eq!(derived, PathBuf::from("/data/claude-config/.claude.json"));
    }

    #[test]
    fn derive_mcp_path_from_override_supports_relative_rootless_dir() {
        let override_dir = PathBuf::from("claude");
        let derived = derive_mcp_path_from_override(&override_dir);
        assert_eq!(derived, PathBuf::from("claude/.claude.json"));
    }

    #[test]
    fn derive_mcp_path_from_root_like_dir_uses_root_file() {
        let override_dir = PathBuf::from("/");
        let derived = derive_mcp_path_from_override(&override_dir);
        assert_eq!(derived, PathBuf::from("/.claude.json"));
    }

    #[test]
    fn derive_mcp_path_from_override_preserves_leading_parent_dirs() {
        let override_dir = PathBuf::from("../../profiles/work/.claude");
        let derived = derive_mcp_path_from_override(&override_dir);
        assert_eq!(derived, override_dir.join(".claude.json"));
    }

    #[cfg(windows)]
    #[test]
    fn wsl_unc_home_default_uses_split_mcp_path() {
        let override_dir = PathBuf::from(r"\\wsl$\Ubuntu\home\travis\.claude");
        let derived = default_mcp_path_for_config_dir(&override_dir)
            .expect("WSL home default should use split MCP path");
        assert_eq!(
            derived,
            PathBuf::from(r"\\wsl$\Ubuntu\home\travis\.claude.json")
        );
    }

    #[cfg(windows)]
    #[test]
    fn wsl_unc_root_default_uses_split_mcp_path() {
        let override_dir = PathBuf::from(r"\\wsl.localhost\Ubuntu\root\.claude");
        let derived = default_mcp_path_for_config_dir(&override_dir)
            .expect("WSL root default should use split MCP path");
        assert_eq!(
            derived,
            PathBuf::from(r"\\wsl.localhost\Ubuntu\root\.claude.json")
        );
    }

    #[cfg(windows)]
    #[test]
    fn derive_wsl_home_dir_from_opencode_config_dir() {
        let dir = PathBuf::from(r"\\wsl.localhost\Ubuntu-26.04\home\travis\.config\opencode");
        let home = derive_wsl_home_dir(&dir).expect("WSL home should be derived");
        assert_eq!(
            home,
            PathBuf::from(r"\\wsl.localhost\Ubuntu-26.04\home\travis")
        );
    }

    #[cfg(windows)]
    #[test]
    fn derive_wsl_home_dir_supports_wsl_dollar_and_root() {
        let dir = PathBuf::from(r"\\wsl$\Ubuntu\root\.config\opencode");
        let home = derive_wsl_home_dir(&dir).expect("WSL root home should be derived");
        assert_eq!(home, PathBuf::from(r"\\wsl$\Ubuntu\root"));
    }

    #[cfg(windows)]
    #[test]
    fn derive_wsl_home_dir_rejects_non_home_and_non_wsl_paths() {
        assert_eq!(
            derive_wsl_home_dir(&PathBuf::from(r"\\wsl$\Ubuntu\etc\opencode")),
            None
        );
        assert_eq!(
            derive_wsl_home_dir(&PathBuf::from(r"C:\Users\travis\.config\opencode")),
            None
        );
    }

    #[cfg(windows)]
    #[test]
    fn wsl_unc_custom_dir_uses_nested_mcp_path() {
        let override_dir = PathBuf::from(r"\\wsl$\Ubuntu\opt\claude\.claude");
        assert!(default_mcp_path_for_config_dir(&override_dir).is_none());
        assert_eq!(
            derive_mcp_path_from_override(&override_dir),
            PathBuf::from(r"\\wsl$\Ubuntu\opt\claude\.claude\.claude.json")
        );
    }

    #[test]
    fn sort_json_keys_sorts_top_level_object() {
        let input = serde_json::json!({
            "z": 1,
            "a": 2,
            "m": 3,
        });
        let sorted = sort_json_keys(&input);
        let serialized = serde_json::to_string(&sorted).unwrap();
        assert_eq!(serialized, r#"{"a":2,"m":3,"z":1}"#);
    }

    #[test]
    fn sort_json_keys_recurses_into_nested_objects() {
        let input = serde_json::json!({
            "outer_b": {"z": 1, "a": 2},
            "outer_a": {"y": 3, "b": 4},
        });
        let sorted = sort_json_keys(&input);
        let serialized = serde_json::to_string(&sorted).unwrap();
        assert_eq!(
            serialized,
            r#"{"outer_a":{"b":4,"y":3},"outer_b":{"a":2,"z":1}}"#
        );
    }

    #[test]
    fn sort_json_keys_preserves_array_order() {
        let input = serde_json::json!([3, 1, 2]);
        let sorted = sort_json_keys(&input);
        let serialized = serde_json::to_string(&sorted).unwrap();
        assert_eq!(serialized, "[3,1,2]");
    }

    #[test]
    fn sort_json_keys_sorts_objects_inside_arrays_but_keeps_array_order() {
        let input = serde_json::json!([
            {"z": 1, "a": 2},
            {"y": 3, "b": 4},
        ]);
        let sorted = sort_json_keys(&input);
        let serialized = serde_json::to_string(&sorted).unwrap();
        assert_eq!(serialized, r#"[{"a":2,"z":1},{"b":4,"y":3}]"#);
    }

    #[test]
    fn sort_json_keys_passes_through_primitives() {
        let cases = vec![
            serde_json::json!("hello"),
            serde_json::json!(42),
            serde_json::json!(3.5),
            serde_json::json!(true),
            serde_json::json!(null),
        ];
        for value in cases {
            let sorted = sort_json_keys(&value);
            assert_eq!(sorted, value);
        }
    }

    #[test]
    fn sort_json_keys_handles_empty_collections() {
        let empty_obj = serde_json::json!({});
        assert_eq!(
            serde_json::to_string(&sort_json_keys(&empty_obj)).unwrap(),
            "{}"
        );

        let empty_arr = serde_json::json!([]);
        assert_eq!(
            serde_json::to_string(&sort_json_keys(&empty_arr)).unwrap(),
            "[]"
        );
    }

    #[test]
    fn sort_json_keys_produces_identical_output_for_different_insertion_orders() {
        // 核心保证：同一逻辑配置无论键的插入顺序如何，写出的字节序列必须一致。
        let mut a = Map::new();
        a.insert("env".to_string(), serde_json::json!({"PATH": "/usr/bin"}));
        a.insert("model".to_string(), serde_json::json!("claude-sonnet-4-5"));
        a.insert("permissions".to_string(), serde_json::json!({"allow": []}));

        let mut b = Map::new();
        b.insert("permissions".to_string(), serde_json::json!({"allow": []}));
        b.insert("model".to_string(), serde_json::json!("claude-sonnet-4-5"));
        b.insert("env".to_string(), serde_json::json!({"PATH": "/usr/bin"}));

        let sorted_a = sort_json_keys(&Value::Object(a));
        let sorted_b = sort_json_keys(&Value::Object(b));

        assert_eq!(
            serde_json::to_string(&sorted_a).unwrap(),
            serde_json::to_string(&sorted_b).unwrap(),
        );
    }

    /// 回归：`CC_SWITCH_TEST_HOME` 必须盖过 v3.10.3 的 `HOME` 兼容回退。
    ///
    /// Windows 上回退只看"默认位置有没有 cc-switch.db"，而测试临时目录里通常没有，
    /// 于是会被引向 `HOME/.cc-switch`——runner 的 HOME 下往往真有一份 db，测试就此
    /// 读写到真实用户数据（既污染用户库，又让断言读到别人写下的状态）。
    #[cfg(windows)]
    #[test]
    #[serial_test::serial]
    fn test_home_short_circuits_the_home_legacy_fallback() {
        // 进程级环境变量的读写必须与同样改它们的测试互斥。锁是模块级共享的
        // （写成测试函数体内的 static 只能锁住自己，等于没锁），见
        // `proxy::http_client` 里同一套 env_lock() 用法。
        use crate::sync_utils::MutexExt;
        let _guard = env_lock().lock_recover();

        // 假装 HOME 指向另一处，并且那里有一份 db——正是会触发回退的形状
        let legacy_home = tempfile::tempdir().expect("tempdir");
        let legacy_dir = legacy_home.path().join(".cc-switch");
        std::fs::create_dir_all(&legacy_dir).expect("create legacy dir");
        std::fs::write(legacy_dir.join("cc-switch.db"), b"legacy").expect("seed legacy db");

        let test_home = tempfile::tempdir().expect("tempdir");
        let env = crate::test_support::EnvVars::new()
            .set("HOME", legacy_home.path())
            .set("CC_SWITCH_TEST_HOME", test_home.path());

        let dir = get_app_config_dir();

        drop(env);

        let expected = test_home.path().join(".cc-switch");
        assert_eq!(
            dir, expected,
            "测试 home 优先：不得回退到 HOME 下的旧库目录"
        );
    }

    #[test]
    fn non_ascii_paths_do_not_panic_and_parse_wsl_unc_roots() {
        assert_eq!(
            wsl_unc_to_linux(r"\\wsl.localhost\Ubuntu-26.04\home\İ_用户\.gemini"),
            Some(("Ubuntu-26.04".into(), "/home/İ_用户/.gemini".into()))
        );
        assert_eq!(
            wsl_unc_to_linux(r"\\wsl$\Ubuntu\home\alice\.gemini\"),
            Some(("Ubuntu".into(), "/home/alice/.gemini".into()))
        );
        assert_eq!(
            wsl_unc_to_linux(r"\\?\UNC\WSL.LOCALHOST\Ubuntu-24.04\home\中文\.gemini"),
            Some(("Ubuntu-24.04".into(), "/home/中文/.gemini".into()))
        );
        assert_eq!(
            wsl_unc_to_linux(r"\\wsl.localhost\Ubuntu-24.04"),
            Some(("Ubuntu-24.04".into(), "/".into()))
        );
        assert_eq!(
            wsl_unc_to_linux(r"\\wsl.localhost\Ubuntu\home\..\etc"),
            None
        );
        assert_eq!(
            wsl_unc_to_linux(r"\\wsl.localhost\bad distro\home\alice"),
            None
        );
        assert_eq!(wsl_unc_to_linux(r"C:\Users\İ_用户\.gemini"), None);

        assert_eq!(
            path_into_wsl(r"C:\Users\İ_用户\项目", "Ubuntu-24.04"),
            Some("/mnt/c/Users/İ_用户/项目".into())
        );
        assert_eq!(
            path_into_wsl(r"\\?\D:\work\repo", "Ubuntu-24.04"),
            Some("/mnt/d/work/repo".into())
        );
        assert_eq!(
            path_into_wsl(
                r"\\wsl.localhost\Ubuntu-24.04\home\alice\repo",
                "ubuntu-24.04"
            ),
            Some("/home/alice/repo".into())
        );
        assert_eq!(
            path_into_wsl(r"\\wsl.localhost\Debian\home\alice\repo", "Ubuntu-24.04"),
            None
        );
        assert_eq!(path_into_wsl(r"C:\Users\..\Windows", "Ubuntu-24.04"), None);
    }

    #[test]
    fn path_stays_inside_allows_lexical_wsl_unc_and_rejects_escape() {
        let root = Path::new(r"\\wsl.localhost\Ubuntu-24.04\home\alice\.gemini\antigravity-cli");
        let inside = root.join("conversations").join("abc.db");
        assert_eq!(path_stays_inside(root, &inside).unwrap(), inside);

        let escape = root.join("..").join("secret.db");
        assert!(path_stays_inside(root, &escape).is_err());

        let outside = Path::new(r"\\wsl.localhost\Ubuntu-24.04\home\alice\other.db");
        assert!(path_stays_inside(root, outside).is_err());
    }
}

/// 复制文件
pub fn copy_file(from: &Path, to: &Path) -> Result<(), AppError> {
    fs::copy(from, to).map_err(|e| AppError::IoContext {
        context: format!("复制文件失败 ({} -> {})", from.display(), to.display()),
        source: e,
    })?;
    Ok(())
}

/// 删除文件
pub fn delete_file(path: &Path) -> Result<(), AppError> {
    if path.exists() {
        fs::remove_file(path).map_err(|e| AppError::io(path, e))?;
    }
    Ok(())
}

/// 检查 Claude Code 配置状态
#[derive(Serialize, Deserialize)]
pub struct ConfigStatus {
    pub exists: bool,
    pub path: String,
}

/// 获取 Claude Code 配置状态
pub fn get_claude_config_status() -> ConfigStatus {
    let path = get_claude_settings_path();
    ConfigStatus {
        exists: path.exists(),
        path: path.to_string_lossy().to_string(),
    }
}
