//! Windows shell/proxy/curl environment and shared tool-lifecycle output helpers.

#[allow(unused_imports)]
use super::*;

#[cfg(any(target_os = "windows", test))]
pub(crate) fn normalize_windows_proxy_url(raw: &str, cc_switch_port: u16) -> Option<String> {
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
pub(crate) fn parse_windows_system_proxy(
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
pub(crate) fn windows_proxy_override_to_no_proxy(override_str: Option<&str>) -> String {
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
pub(crate) fn find_git_bash_in_path(path_env: &str) -> Option<PathBuf> {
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
pub(crate) fn apply_windows_system_proxy_env(cmd: &mut std::process::Command) {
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
pub(crate) fn curlrc_sets_revocation_option(contents: &str) -> bool {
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
pub(crate) fn push_dot_and_underscore_curlrc(candidates: &mut Vec<PathBuf>, dir: &Path) {
    candidates.push(dir.join(".curlrc"));
    candidates.push(dir.join("_curlrc"));
}

#[cfg(any(target_os = "windows", test))]
pub(crate) fn push_unique_dir(dirs: &mut Vec<PathBuf>, dir: PathBuf) {
    if !dirs.iter().any(|existing| existing == &dir) {
        dirs.push(dir);
    }
}

#[cfg(any(target_os = "windows", test))]
pub(crate) fn scoop_shim_target_dir(shim_path: &Path) -> Option<PathBuf> {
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
pub(crate) fn find_curl_exe_dirs_in_path(path_env: &str) -> Vec<PathBuf> {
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
pub(crate) fn build_windows_curlrc_candidates(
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
pub(crate) fn find_existing_windows_curlrc(candidates: &[PathBuf]) -> Option<PathBuf> {
    candidates.iter().find(|path| path.is_file()).cloned()
}

/// Build a temporary `CURL_HOME` config enabling `ssl-revoke-best-effort` so Windows
/// `curl.exe` (Schannel) does not fail with `CRYPT_E_REVOCATION_OFFLINE` when CRL/OCSP
/// endpoints are unreachable behind a proxy or firewall. Preserves any existing user
/// curlrc and backs off if the user already configured revocation behavior or if the
/// existing file cannot be read.
#[cfg(any(target_os = "windows", test))]
pub(crate) fn prepare_windows_curl_home(
    script_dir: &Path,
    candidates: &[PathBuf],
) -> Option<PathBuf> {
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
pub(crate) fn windows_curlrc_candidates(effective_path: &str) -> Vec<PathBuf> {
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
pub(crate) fn windows_curl_home_path(path: &Path) -> PathBuf {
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
pub(crate) fn apply_windows_curl_revocation_env(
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
pub(crate) fn apply_windows_git_bash_env(cmd: &mut std::process::Command, effective_path: &str) {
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
pub(crate) fn run_tool_lifecycle_silently(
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

#[cfg(target_os = "windows")]
pub(crate) fn windows_lifecycle_command(
    bat_file: &Path,
    effective_path: &str,
) -> std::process::Command {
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

pub(crate) fn decode_clixml_error_segments(xml: &str, out: &mut Vec<String>) {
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

pub(crate) fn push_non_clixml_lines(plain: &str, out: &mut Vec<String>) {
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
pub(crate) fn clean_powershell_clixml(raw: &str) -> Option<String> {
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

pub(crate) fn is_generic_installer_failure(stderr: &str) -> bool {
    let trimmed = stderr.trim();
    trimmed.lines().count() == 1
        && trimmed
            .to_ascii_lowercase()
            .starts_with("installation failed")
}

/// 把子进程退出结果转成 `Result`：成功返回 `Ok`；失败提取 stderr（空则回退 stdout）
/// 的末尾若干行作为错误详情，避免把整段安装日志塞进 toast。
pub(crate) fn finish_lifecycle_output(output: &std::process::Output) -> Result<(), String> {
    if output.status.success() {
        return Ok(());
    }
    let stderr = decode_command_output(&output.stderr);
    let stdout = decode_command_output(&output.stdout);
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
pub(crate) fn append_npm_bin_collision_hint(detail: String, raw: &str) -> String {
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
pub(crate) fn npm_bin_collision_path(raw: &str) -> Option<&str> {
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
pub(crate) fn npm_bin_collision_detail(text: &str) -> Option<String> {
    let code = text.lines().find(|line| line.contains("EEXIST"))?;
    let exists = text.lines().find(|line| line.contains("File exists:"))?;
    Some(format!("{}\n{}", code.trim(), exists.trim()))
}

/// 取文本末尾最多 `n` 行（npm / pip 的关键错误通常出现在输出尾部）。
pub(crate) fn last_lines(text: &str, n: usize) -> String {
    let lines: Vec<&str> = text.lines().collect();
    let start = lines.len().saturating_sub(n);
    lines[start..].join("\n")
}

pub(crate) fn version_probe_error(detail: &str) -> String {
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
pub(crate) fn decode_windows_command_output(bytes: &[u8]) -> String {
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
pub(crate) fn win_double_quote(value: &str) -> String {
    format!("\"{}\"", value.replace('"', "\\\""))
}

#[cfg(target_os = "windows")]
pub(crate) fn windows_cmd_double_quote_arg(value: &str) -> String {
    win_double_quote(value)
}

/// WSL 未指定 shell 时依次尝试的 flag：交互式初始化（nvm 等写在 rc 里）优先。
/// 卸载探测（`tool_uninstall`）按同一顺序选 flag，否则两边可能命中不同的安装。
#[cfg(any(target_os = "windows", test))]
pub(crate) const WSL_AUTO_SHELL_FLAGS: [&str; 3] = ["-lic", "-lc", "-c"];

/// WSL 未指定 shell 时的版本检测命令（由外层 `sh -c` 执行）：在 `$SHELL` 里按
/// `WSL_AUTO_SHELL_FLAGS` 依次重试，或只用调用方已校验过的 `flag`。
#[cfg(any(target_os = "windows", test))]
pub(crate) fn wsl_auto_shell_command(payload: &str, flag: Option<&str>) -> String {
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
pub(crate) fn is_valid_wsl_distro_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.')
}

/// Validate that the given shell name is one of the allowed shells.
pub(crate) fn is_valid_shell(shell: &str) -> bool {
    matches!(
        shell.rsplit('/').next().unwrap_or(shell),
        "sh" | "bash" | "zsh" | "fish" | "dash"
    )
}

/// Validate that the given shell flag is one of the allowed flags.
#[cfg(target_os = "windows")]
pub(crate) fn is_valid_shell_flag(flag: &str) -> bool {
    matches!(flag, "-c" | "-lc" | "-lic")
}

/// Return the default invocation flag for the given shell.
pub(crate) fn default_flag_for_shell(shell: &str) -> &'static str {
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
pub(crate) fn effective_path_string() -> String {
    use winreg::enums::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};
    use winreg::RegKey;

    let process = std::env::var_os("PATH")
        .map(|value| value.to_string_lossy().into_owned())
        .unwrap_or_default();
    let user = RegKey::predef(HKEY_CURRENT_USER)
        .open_subkey("Environment")
        .and_then(|k| k.get_value::<String, &str>("Path"))
        .map(|raw| expand_env_chars(&raw))
        .unwrap_or_default();
    let machine = RegKey::predef(HKEY_LOCAL_MACHINE)
        .open_subkey("SYSTEM\\CurrentControlSet\\Control\\Session Manager\\Environment")
        .and_then(|k| k.get_value::<String, &str>("Path"))
        .map(|raw| expand_env_chars(&raw))
        .unwrap_or_default();
    let fnm = fnm_default_alias_dir_candidates(
        std::env::var_os("FNM_DIR"),
        &crate::config::get_home_dir(),
        dirs::data_dir(),
    )
    .into_iter()
    .filter(|dir| dir.is_dir())
    .map(|dir| dir.to_string_lossy().into_owned())
    .collect::<Vec<_>>()
    .join(";");
    merge_path_segments_win(&[&process, &user, &machine, &fnm])
}

/// Merge several Windows PATH strings (`;`-separated) in order, keeping only
/// the first occurrence of each segment (case-insensitive). Process segments
/// come first to respect runtime overrides, followed by user- and
/// machine-level registry segments.
#[cfg(target_os = "windows")]
pub(crate) fn merge_path_segments_win(parts: &[&str]) -> String {
    let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut merged: Vec<&str> = Vec::new();
    for part in parts {
        for seg in part.split(';') {
            let s = seg.trim();
            if s.is_empty() || !seen.insert(s.to_ascii_lowercase()) {
                continue;
            }
            merged.push(s);
        }
    }
    merged.join(";")
}

/// Convert a canonicalized Windows path back to the form accepted by shell
/// commands. `std::fs::canonicalize` prefixes local paths with `\\?\` (and UNC
/// paths with `\\?\UNC\`), but `cmd.exe` cannot `call` a batch file through
/// those verbatim paths and reports "The system cannot find the path
/// specified." Direct Win32 executable launches accept the prefix; batch
/// scripts do not.
#[cfg(any(target_os = "windows", test))]
pub(crate) fn windows_shell_compatible_path(path: &Path) -> std::path::PathBuf {
    let raw = path.to_string_lossy();
    if let Some(unc) = raw.strip_prefix(r"\\?\UNC\") {
        std::path::PathBuf::from(format!(r"\\{unc}"))
    } else if let Some(local) = raw.strip_prefix(r"\\?\") {
        std::path::PathBuf::from(local)
    } else {
        path.to_path_buf()
    }
}
