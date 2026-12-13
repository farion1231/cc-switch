//! WSL runtime execution helpers for Antigravity (`agy`).
//!
//! When `agyConfigDir` points to a WSL UNC path (`\\wsl.localhost\<distro>\...`,
//! `\\wsl$\<distro>\...`, or `\\?\UNC\wsl...`) on Windows, CC Switch runs `agy`
//! inside that WSL distro for terminal launches, session resume, official `/usage`
//! quota checks, and `agy models` discovery.
//!
//! Safety invariants:
//! - Every `wsl.exe` invocation uses `--exec` (never `--`), avoiding premature
//!   expansion of inner shell variables by the distro's default `$SHELL -c` (#10371).
//! - All user-controlled paths, arguments, credentials, proxy URLs, and the POSIX
//!   payload itself cross into WSL via `WslEnvCarrier` (`CC_SWITCH_INTERNAL_WSL_*`
//!   + `WSLENV=.../u`), keeping `.bat` bytes and `wsl.exe` argv pure ASCII.

#[cfg(any(target_os = "windows", test))]
use std::path::Path;

/// Sentinel printed immediately before `agy --print /usage --output-format json`
/// inside WSL so login-shell MOTD / rc noise is stripped cleanly before JSON parsing.
pub(crate) const USAGE_OUTPUT_SENTINEL: &str = "__CCSWITCH_AGY_USAGE__";

/// Sentinel printed immediately before `agy models` inside WSL.
#[cfg(any(target_os = "windows", test))]
pub(crate) const MODELS_OUTPUT_SENTINEL: &str = "__CCSWITCH_AGY_MODELS__";

/// Strip any login-shell startup noise before the last sentinel line.
/// If the sentinel is absent (e.g. non-WSL output), returns `stdout` unchanged.
pub(crate) fn after_sentinel<'a>(stdout: &'a [u8], sentinel: &str) -> &'a [u8] {
    let needle = sentinel.as_bytes();
    if needle.is_empty() {
        return stdout;
    }
    let mut last_after: Option<usize> = None;
    let mut line_start = 0usize;
    while line_start <= stdout.len() {
        let rel_end = stdout[line_start..]
            .iter()
            .position(|&b| b == b'\n')
            .unwrap_or(stdout.len() - line_start);
        let line_end = line_start + rel_end;
        let line = stdout[line_start..line_end]
            .strip_suffix(b"\r")
            .unwrap_or(&stdout[line_start..line_end]);
        if line == needle {
            let next = if line_end < stdout.len() {
                line_end + 1
            } else {
                stdout.len()
            };
            last_after = Some(next);
        }
        if line_end == stdout.len() {
            break;
        }
        line_start = line_end + 1;
    }
    match last_after {
        Some(offset) => &stdout[offset..],
        None => stdout,
    }
}

/// Return `(distro, linux_root)` when `agyConfigDir` points to a WSL UNC root on Windows.
#[cfg(target_os = "windows")]
pub(crate) fn agy_wsl_target() -> Option<(String, String)> {
    let root = crate::agy_config::override_root_dir()?;
    crate::config::wsl_unc_to_linux(&root.to_string_lossy())
}

/// Single source of truth for whether Antigravity runs inside WSL on Windows.
/// Uses [`agy_wsl_target`] (`config::wsl_unc_to_linux`) so terminal launch, quota,
/// bound-account skipping, and tray routing never diverge on UNC syntax or distro validation.
pub(crate) fn agy_runs_in_wsl() -> bool {
    #[cfg(target_os = "windows")]
    {
        agy_wsl_target().is_some()
    }
    #[cfg(not(target_os = "windows"))]
    {
        false
    }
}

#[cfg(any(target_os = "windows", test))]
fn is_valid_distro(distro: &str) -> bool {
    !distro.is_empty()
        && distro.len() <= 64
        && distro
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

#[cfg(any(target_os = "windows", test))]
fn is_valid_env_name(name: &str) -> bool {
    let mut chars = name.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    (first.is_ascii_alphabetic() || first == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// Packs arbitrary UTF-8 values into `CC_SWITCH_INTERNAL_WSL_{n}` variables and
/// produces the matching `WSLENV` entry (`/u`, Windows -> Linux UTF-8 transfer).
#[cfg(any(target_os = "windows", test))]
#[derive(Debug, Default)]
pub(crate) struct WslEnvCarrier {
    vars: Vec<(String, String)>,
}

#[cfg(any(target_os = "windows", test))]
impl WslEnvCarrier {
    pub(crate) fn new() -> Self {
        Self { vars: Vec::new() }
    }

    pub(crate) fn push(&mut self, value: impl Into<String>) -> String {
        let name = format!("CC_SWITCH_INTERNAL_WSL_{}", self.vars.len());
        self.vars.push((name.clone(), value.into()));
        name
    }

    pub(crate) fn into_env_with_base(self, base_wslenv: Option<&str>) -> Vec<(String, String)> {
        let mut entries: Vec<String> = base_wslenv
            .unwrap_or_default()
            .split(':')
            .filter(|part| !part.is_empty())
            .map(str::to_string)
            .collect();
        for (name, _) in &self.vars {
            entries.push(format!("{name}/u"));
        }
        let mut out = self.vars;
        out.push(("WSLENV".to_string(), entries.join(":")));
        out
    }

    #[cfg(target_os = "windows")]
    pub(crate) fn into_env(self) -> Vec<(String, String)> {
        self.into_env_with_base(std::env::var("WSLENV").ok().as_deref())
    }
}

/// Outer `sh -c` snippet executed via `wsl.exe -d <distro> --exec sh -c ...`.
///
/// Loads the user's login shell environment (`bash`/`zsh` via `-lic`, `fish` via
/// `-lc`, `dash`/`sh` via `-c`) and hands the POSIX payload stored in
/// `$payload_var` to `exec sh -c "$payload_var"`. Using `'exec sh -c "$VAR"'`
/// keeps the inner quote identical across both POSIX shells and `fish` (zero
/// backslashes or inner single quotes), while running the payload in POSIX `sh`
/// with TTY stdin preserved.
#[cfg(any(target_os = "windows", test))]
pub(crate) fn wsl_login_inner(payload_var: &str) -> Result<String, String> {
    if !is_valid_env_name(payload_var) {
        return Err(format!("Invalid WSL payload variable name: {payload_var}"));
    }
    Ok(format!(
        "s=${{SHELL:-/bin/sh}}; case ${{s##*/}} in bash|zsh) f=-lic;; fish) f=-lc;; *) f=-c;; esac; exec $s $f 'exec sh -c \"${payload_var}\"'"
    ))
}

/// Direct argv for `Command::new("wsl.exe")` (background `/usage` and `models`).
/// Always uses `--exec` (never `--`).
#[cfg(any(target_os = "windows", test))]
pub(crate) fn wsl_login_argv(distro: &str, payload_var: &str) -> Result<Vec<String>, String> {
    if !is_valid_distro(distro) {
        return Err(format!("Invalid WSL distro name: {distro}"));
    }
    let inner = wsl_login_inner(payload_var)?;
    Ok(vec![
        "-d".to_string(),
        distro.to_string(),
        "--exec".to_string(),
        "sh".to_string(),
        "-c".to_string(),
        inner,
    ])
}

/// Single-line pure-ASCII `.bat` invocation for interactive Windows terminals.
/// Always uses `--exec` (never `--`) and keeps cmd.exe double-quote parity valid.
#[cfg(any(target_os = "windows", test))]
pub(crate) fn wsl_login_batch_line(distro: &str, payload_var: &str) -> Result<String, String> {
    if !is_valid_distro(distro) {
        return Err(format!("Invalid WSL distro name: {distro}"));
    }
    let inner = wsl_login_inner(payload_var)?;
    let quoted = format!("\"{}\"", inner.replace('"', "\\\""));
    Ok(format!("wsl.exe -d {distro} --exec sh -c {quoted}"))
}

#[cfg(any(target_os = "windows", test))]
const PREPEND_LOCAL_BIN: &str = r#"if [ -d "$HOME/.local/bin" ]; then case ":$PATH:" in *":$HOME/.local/bin:"*) ;; *) PATH="$HOME/.local/bin:$PATH"; export PATH;; esac; fi"#;

/// Sync every entry in `"$shared_var/config"` (except `config.json`) as a symlink
/// inside `"$private_var/config"`, preserving the card's private Enterprise Gateway
/// `config.json` and any non-symlink files created by `agy`, while pruning stale links.
#[cfg(any(target_os = "windows", test))]
fn wsl_private_config_sync_snippet(shared_var: &str, private_var: &str) -> String {
    format!(
        "_s=\"${shared_var}/config\"; _p=\"${private_var}/config\"; mkdir -p -- \"$_p\"; \
         if [ -d \"$_s\" ]; then \
           for _e in \"$_s\"/* \"$_s\"/.[!.]* \"$_s\"/..?*; do \
             [ -e \"$_e\" ] || [ -L \"$_e\" ] || continue; \
             _n=${{_e##*/}}; [ \"$_n\" = \"config.json\" ] && continue; \
             _l=\"$_p/$_n\"; \
             if [ -L \"$_l\" ] || [ ! -e \"$_l\" ]; then ln -sfn -- \"$_e\" \"$_l\"; fi; \
           done; \
           for _l in \"$_p\"/* \"$_p\"/.[!.]* \"$_p\"/..?*; do \
             [ -L \"$_l\" ] || continue; \
             _n=${{_l##*/}}; \
             if [ \"$_n\" = \"config.json\" ] || {{ [ ! -e \"$_s/$_n\" ] && [ ! -L \"$_s/$_n\" ]; }}; then rm -f -- \"$_l\"; fi; \
           done; \
         fi"
    )
}

#[cfg(any(target_os = "windows", test))]
fn append_proxy_exports(
    parts: &mut Vec<String>,
    carrier: &mut WslEnvCarrier,
    proxy_env: &[(&str, String)],
    respect_existing: bool,
) {
    for (key, value) in proxy_env {
        if !is_valid_env_name(key) {
            continue;
        }
        let var = carrier.push(value.clone());
        if respect_existing {
            parts.push(format!(
                "[ -z \"${{{key}:-}}\" ] && export {key}=\"${var}\""
            ));
        } else {
            parts.push(format!("export {key}=\"${var}\""));
        }
    }
}

#[cfg(any(target_os = "windows", test))]
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AgyWslTerminalSpec {
    pub batch_line: String,
    pub env: Vec<(String, String)>,
}

/// Build the pure-ASCII `.bat` line and `WSLENV`-bridged environment for launching
/// `agy` inside `distro` (covering official cards, Key-mode private Enterprise
/// Gateway profiles, and session resume).
#[cfg(any(target_os = "windows", test))]
#[allow(clippy::too_many_arguments)]
pub(crate) fn build_agy_wsl_terminal_spec(
    distro: &str,
    shared_linux_root: &str,
    private_dir: Option<&Path>,
    args: &[String],
    cleared_env: &[&str],
    proxy_env: &[(&str, String)],
    cwd: Option<&Path>,
    base_wslenv: Option<&str>,
) -> Result<AgyWslTerminalSpec, String> {
    if !is_valid_distro(distro) {
        return Err(format!("Invalid WSL distro name: {distro}"));
    }

    let mut carrier = WslEnvCarrier::new();
    let mut parts = vec![PREPEND_LOCAL_BIN.to_string()];

    let unset_names: Vec<&str> = cleared_env
        .iter()
        .copied()
        .filter(|name| is_valid_env_name(name))
        .collect();
    if !unset_names.is_empty() {
        parts.push(format!("unset {}", unset_names.join(" ")));
    }

    append_proxy_exports(&mut parts, &mut carrier, proxy_env, true);

    if let Some(private_dir) = private_dir {
        let private_linux = crate::config::path_into_wsl(&private_dir.to_string_lossy(), distro)
            .ok_or_else(|| {
                format!(
                    "Cannot map Antigravity private profile into WSL ({distro}): {}",
                    private_dir.display()
                )
            })?;
        if private_linux != shared_linux_root {
            let shared_var = carrier.push(shared_linux_root.to_string());
            let private_var = carrier.push(private_linux);
            parts.push(wsl_private_config_sync_snippet(&shared_var, &private_var));
        }
    }

    if let Some(cwd) = cwd {
        if let Some(cwd_linux) = crate::config::path_into_wsl(&cwd.to_string_lossy(), distro) {
            let cwd_var = carrier.push(cwd_linux);
            parts.push(format!("cd -- \"${cwd_var}\""));
        }
    }

    let mut cmd_words = vec!["exec".to_string(), "agy".to_string()];
    let mut has_gemini_dir = false;
    for arg in args {
        let mapped = if let Some(raw_dir) = arg.strip_prefix("--gemini_dir=") {
            has_gemini_dir = true;
            let linux_dir = if raw_dir.starts_with('/')
                && !raw_dir.chars().any(char::is_control)
                && !raw_dir.split('/').any(|s| s == "." || s == "..")
            {
                raw_dir.to_string()
            } else {
                crate::config::path_into_wsl(raw_dir, distro).ok_or_else(|| {
                    format!("Cannot map --gemini_dir into WSL ({distro}): {raw_dir}")
                })?
            };
            format!("--gemini_dir={linux_dir}")
        } else {
            arg.clone()
        };
        let var = carrier.push(mapped);
        cmd_words.push(format!("\"${var}\""));
    }
    if !has_gemini_dir {
        let var = carrier.push(format!("--gemini_dir={shared_linux_root}"));
        cmd_words.push(format!("\"${var}\""));
    }
    parts.push(cmd_words.join(" "));

    let payload = parts.join("; ");
    let payload_var = carrier.push(payload);
    let batch_line = wsl_login_batch_line(distro, &payload_var)?;
    Ok(AgyWslTerminalSpec {
        batch_line,
        env: carrier.into_env_with_base(base_wslenv),
    })
}

#[cfg(any(target_os = "windows", test))]
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AgyWslCommandSpec {
    pub argv: Vec<String>,
    pub env: Vec<(String, String)>,
}

/// Build `wsl.exe` argv + `WSLENV` environment for background `agy --print /usage --output-format json`.
#[cfg(any(target_os = "windows", test))]
pub(crate) fn build_agy_wsl_usage_spec(
    distro: &str,
    shared_linux_root: &str,
    proxy_env: &[(&str, String)],
    base_wslenv: Option<&str>,
) -> Result<AgyWslCommandSpec, String> {
    let mut carrier = WslEnvCarrier::new();
    let mut parts = vec![
        PREPEND_LOCAL_BIN.to_string(),
        "export AGY_CLI_DISABLE_AUTO_UPDATE=true".to_string(),
        "unset GEMINI_API_KEY GOOGLE_GEMINI_BASE_URL".to_string(),
    ];
    append_proxy_exports(&mut parts, &mut carrier, proxy_env, true);
    let root_var = carrier.push(format!("--gemini_dir={shared_linux_root}"));
    parts.push(format!("printf '%s\\n' '{USAGE_OUTPUT_SENTINEL}'"));
    parts.push(format!(
        "exec agy \"${root_var}\" --print /usage --output-format json"
    ));

    let payload_var = carrier.push(parts.join("; "));
    let argv = wsl_login_argv(distro, &payload_var)?;
    Ok(AgyWslCommandSpec {
        argv,
        env: carrier.into_env_with_base(base_wslenv),
    })
}

/// Build `wsl.exe` argv + `WSLENV` environment for background `agy models`.
#[cfg(any(target_os = "windows", test))]
pub(crate) fn build_agy_wsl_models_spec(
    distro: &str,
    shared_linux_root: &str,
    api_key: Option<&str>,
    base_url: Option<&str>,
    proxy_env: &[(&str, String)],
    base_wslenv: Option<&str>,
) -> Result<AgyWslCommandSpec, String> {
    let mut carrier = WslEnvCarrier::new();
    let mut parts = vec![
        PREPEND_LOCAL_BIN.to_string(),
        "export AGY_CLI_DISABLE_AUTO_UPDATE=true".to_string(),
    ];
    append_proxy_exports(&mut parts, &mut carrier, proxy_env, true);

    if let Some(key) = api_key {
        let key_var = carrier.push(key.to_string());
        parts.push(format!("export GEMINI_API_KEY=\"${key_var}\""));
        if let Some(url) = base_url {
            let url_var = carrier.push(url.to_string());
            parts.push(format!("export GOOGLE_GEMINI_BASE_URL=\"${url_var}\""));
        } else {
            parts.push("unset GOOGLE_GEMINI_BASE_URL".to_string());
        }
        parts.push(
            "_d=$(mktemp -d) || exit 1; trap 'rm -rf -- \"$_d\"' EXIT; \
             mkdir -p -- \"$_d/antigravity-cli\" && \
             printf '{\"modelProvider\":\"gemini\"}' > \"$_d/antigravity-cli/settings.json\" || exit 1"
                .to_string(),
        );
        parts.push(format!("printf '%s\\n' '{MODELS_OUTPUT_SENTINEL}'"));
        // Do not `exec` here so the EXIT trap cleans up `$_d`.
        parts.push("agy --gemini_dir=\"$_d\" models".to_string());
    } else {
        parts.push("unset GEMINI_API_KEY GOOGLE_GEMINI_BASE_URL".to_string());
        let root_var = carrier.push(format!("--gemini_dir={shared_linux_root}"));
        parts.push(format!("printf '%s\\n' '{MODELS_OUTPUT_SENTINEL}'"));
        parts.push(format!("exec agy \"${root_var}\" models"));
    }

    let payload_var = carrier.push(parts.join("; "));
    let argv = wsl_login_argv(distro, &payload_var)?;
    Ok(AgyWslCommandSpec {
        argv,
        env: carrier.into_env_with_base(base_wslenv),
    })
}

/// Collect global proxy env pairs for background `agy` runs in WSL.
#[cfg(target_os = "windows")]
pub(crate) fn background_proxy_env() -> Vec<(&'static str, String)> {
    let Some(url) = crate::proxy::http_client::get_current_proxy_url() else {
        return Vec::new();
    };
    crate::services::claude_account::login::global_proxy_env(&url, true, |key| {
        std::env::var_os(key).is_some()
    })
}

/// Build a `tokio::process::Command` for running `agy --print /usage --output-format json` inside WSL.
#[cfg(target_os = "windows")]
pub(crate) fn build_wsl_usage_command() -> Result<Option<tokio::process::Command>, String> {
    let Some((distro, shared_linux_root)) = agy_wsl_target() else {
        return Ok(None);
    };
    let proxy_env = background_proxy_env();
    let spec = build_agy_wsl_usage_spec(
        &distro,
        &shared_linux_root,
        &proxy_env,
        std::env::var("WSLENV").ok().as_deref(),
    )?;
    let mut command = tokio::process::Command::new("wsl.exe");
    command.args(&spec.argv).envs(spec.env);
    Ok(Some(command))
}

/// Build a `tokio::process::Command` for running `agy models` inside WSL.
#[cfg(target_os = "windows")]
pub(crate) fn build_wsl_models_command(
    api_key: Option<&str>,
    base_url: Option<&str>,
) -> Result<Option<tokio::process::Command>, String> {
    let Some((distro, shared_linux_root)) = agy_wsl_target() else {
        return Ok(None);
    };
    let proxy_env = background_proxy_env();
    let spec = build_agy_wsl_models_spec(
        &distro,
        &shared_linux_root,
        api_key,
        base_url,
        &proxy_env,
        std::env::var("WSLENV").ok().as_deref(),
    )?;
    let mut command = tokio::process::Command::new("wsl.exe");
    command.args(&spec.argv).envs(spec.env);
    Ok(Some(command))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn after_sentinel_strips_motd_and_keeps_payload_when_absent() {
        let noisy = b"Welcome to Ubuntu 24.04\r\n\x1b]0;title\x07\n__CCSWITCH_AGY_USAGE__\r\n{\"status\":\"SUCCESS\"}\n";
        assert_eq!(
            after_sentinel(noisy, USAGE_OUTPUT_SENTINEL),
            b"{\"status\":\"SUCCESS\"}\n"
        );
        let plain = b"{\"status\":\"SUCCESS\"}\n";
        assert_eq!(after_sentinel(plain, USAGE_OUTPUT_SENTINEL), plain);
    }

    #[test]
    fn wsl_login_uses_exec_never_double_dash_and_preserves_batch_quote_parity() {
        let argv = wsl_login_argv("Ubuntu-24.04", "CC_SWITCH_INTERNAL_WSL_0").unwrap();
        assert_eq!(&argv[..5], &["-d", "Ubuntu-24.04", "--exec", "sh", "-c"]);
        assert!(!argv.contains(&"--".to_string()));

        let line = wsl_login_batch_line("Ubuntu-24.04", "CC_SWITCH_INTERNAL_WSL_0").unwrap();
        assert!(line.starts_with("wsl.exe -d Ubuntu-24.04 --exec sh -c \""));
        assert!(!line.contains(" -- "));
        // Even number of double quotes ensures cmd.exe never leaves `|` unquoted.
        assert_eq!(line.matches('"').count() % 2, 0, "line={line}");
        assert!(wsl_login_argv("bad distro", "CC_SWITCH_INTERNAL_WSL_0").is_err());
        assert!(wsl_login_argv("Ubuntu", "BAD;VAR").is_err());
    }

    #[test]
    fn wsl_terminal_non_ascii_and_secrets_stay_out_of_batch_line_and_flow_via_wslenv() {
        let spec = build_agy_wsl_terminal_spec(
            "Ubuntu-26.04",
            "/home/İ_用户/.gemini",
            Some(Path::new(r"C:\Users\İ_用户\.cc-switch\agy\relay")),
            &[
                r"--gemini_dir=C:\Users\İ_用户\.cc-switch\agy\relay".to_string(),
                "--conversation=abc-123".to_string(),
                "--extra=hello 'world' %PATH%".to_string(),
            ],
            &["AGY_LLM_GATEWAY_API_KEY", "GEMINI_API_KEY"],
            &[("HTTPS_PROXY", "http://127.0.0.1:7890".to_string())],
            Some(Path::new(r"\\wsl.localhost\Ubuntu-26.04\home\İ_用户\项目")),
            Some("EXISTING/p"),
        )
        .unwrap();

        assert!(spec.batch_line.is_ascii());
        assert!(!spec.batch_line.contains("relay"));
        assert!(!spec.batch_line.contains("abc-123"));
        assert!(!spec.batch_line.contains("7890"));

        let wslenv = spec
            .env
            .iter()
            .find(|(k, _)| k == "WSLENV")
            .map(|(_, v)| v.as_str())
            .expect("WSLENV set");
        assert!(wslenv.starts_with("EXISTING/p:CC_SWITCH_INTERNAL_WSL_0/u"));
        assert!(spec
            .env
            .iter()
            .any(|(_, v)| v == "--gemini_dir=/mnt/c/Users/İ_用户/.cc-switch/agy/relay"));
        assert!(spec.env.iter().any(|(_, v)| v == "/home/İ_用户/项目"));
    }

    #[cfg(unix)]
    #[test]
    fn wsl_key_profile_payload_syncs_shared_config_entries_without_touching_private_gateway() {
        use std::os::unix::fs::PermissionsExt;
        use std::process::Command;

        let dir = tempfile::tempdir().unwrap();
        let fake_bin = dir.path().join("bin");
        let shared = dir.path().join("shared_root");
        let private = dir.path().join("private_root");
        let work = dir.path().join("work_中文");
        std::fs::create_dir_all(&fake_bin).unwrap();
        std::fs::create_dir_all(shared.join("config/skills/demo")).unwrap();
        std::fs::create_dir_all(private.join("config")).unwrap();
        std::fs::create_dir_all(&work).unwrap();

        std::fs::write(shared.join("config/config.json"), b"{\"shared\":true}").unwrap();
        std::fs::write(shared.join("config/mcp_config.json"), b"{\"mcp\":1}").unwrap();
        std::fs::write(shared.join("config/AGENTS.md"), b"rules").unwrap();
        std::fs::write(private.join("config/config.json"), b"{\"gateway\":true}").unwrap();
        std::fs::write(private.join("config/local_only.txt"), b"keep").unwrap();
        // Seed a stale symlink that should be pruned.
        std::os::unix::fs::symlink(shared.join("config/gone"), private.join("config/stale"))
            .unwrap();

        let agy_stub = fake_bin.join("agy");
        std::fs::write(
            &agy_stub,
            "#!/bin/sh\nprintf 'PWD=%s\\nKEY=%s\\nPROXY=%s\\n' \"$PWD\" \"${GEMINI_API_KEY:-}\" \"${HTTPS_PROXY:-}\"\nfor a in \"$@\"; do printf 'ARG=%s\\n' \"$a\"; done\n",
        )
        .unwrap();
        let mut perms = std::fs::metadata(&agy_stub).unwrap().permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&agy_stub, perms).unwrap();

        let mut carrier = WslEnvCarrier::new();
        let shared_var = carrier.push(shared.to_string_lossy().into_owned());
        let private_var = carrier.push(private.to_string_lossy().into_owned());
        let cwd_var = carrier.push(work.to_string_lossy().into_owned());
        let arg_dir = carrier.push(format!("--gemini_dir={}", private.display()));
        let arg_extra = carrier.push("space 'quote' $HOME".to_string());
        let proxy_var = carrier.push("http://127.0.0.1:7890".to_string());

        let payload = [
            "unset GEMINI_API_KEY".to_string(),
            format!("[ -z \"${{HTTPS_PROXY:-}}\" ] && export HTTPS_PROXY=\"${proxy_var}\""),
            wsl_private_config_sync_snippet(&shared_var, &private_var),
            format!("cd -- \"${cwd_var}\""),
            format!("exec agy \"${arg_dir}\" \"${arg_extra}\""),
        ]
        .join("; ");
        let payload_var = carrier.push(payload);
        let inner = wsl_login_inner(&payload_var).unwrap();

        let path_env = format!(
            "{}:{}",
            fake_bin.display(),
            std::env::var("PATH").unwrap_or_default()
        );
        let output = Command::new("sh")
            .args(["-c", &inner])
            .env("SHELL", "/bin/sh")
            .env("PATH", &path_env)
            .env("GEMINI_API_KEY", "leaked-key")
            .env_remove("HTTPS_PROXY")
            .envs(carrier.into_env_with_base(None))
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "stderr={}",
            String::from_utf8_lossy(&output.stderr)
        );
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            stdout.contains(&format!("PWD={}\n", work.display())),
            "{stdout}"
        );
        assert!(stdout.contains("KEY=\n"), "{stdout}");
        assert!(stdout.contains("PROXY=http://127.0.0.1:7890\n"), "{stdout}");
        assert!(
            stdout.contains(&format!("ARG=--gemini_dir={}\n", private.display())),
            "{stdout}"
        );
        assert!(stdout.contains("ARG=space 'quote' $HOME\n"), "{stdout}");

        // Private gateway config.json and local_only.txt stayed untouched; shared items linked; stale pruned.
        assert_eq!(
            std::fs::read_to_string(private.join("config/config.json")).unwrap(),
            "{\"gateway\":true}"
        );
        assert_eq!(
            std::fs::read_to_string(private.join("config/local_only.txt")).unwrap(),
            "keep"
        );
        assert!(
            std::fs::symlink_metadata(private.join("config/mcp_config.json"))
                .unwrap()
                .file_type()
                .is_symlink()
        );
        assert!(std::fs::symlink_metadata(private.join("config/skills"))
            .unwrap()
            .file_type()
            .is_symlink());
        assert!(std::fs::symlink_metadata(private.join("config/AGENTS.md"))
            .unwrap()
            .file_type()
            .is_symlink());
        assert!(std::fs::symlink_metadata(private.join("config/stale")).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn wsl_usage_and_models_payloads_execute_cleanly_through_login_wrapper() {
        use std::os::unix::fs::PermissionsExt;
        use std::process::Command;

        let dir = tempfile::tempdir().unwrap();
        let fake_bin = dir.path().join("bin");
        std::fs::create_dir_all(&fake_bin).unwrap();
        let agy_stub = fake_bin.join("agy");
        std::fs::write(
            &agy_stub,
            "#!/bin/sh\nif [ \"$2\" = \"models\" ]; then\n  printf 'gemini-3.8\\tGemini 3.8\\n'\n  printf 'KEY=%s\\n' \"${GEMINI_API_KEY:-}\"\nelse\n  printf '{\"status\":\"SUCCESS\",\"dir\":\"%s\",\"key\":\"%s\",\"upd\":\"%s\"}\\n' \"$1\" \"${GEMINI_API_KEY:-}\" \"${AGY_CLI_DISABLE_AUTO_UPDATE:-}\"\nfi\n",
        )
        .unwrap();
        let mut perms = std::fs::metadata(&agy_stub).unwrap().permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&agy_stub, perms).unwrap();
        let path_env = format!(
            "{}:{}",
            fake_bin.display(),
            std::env::var("PATH").unwrap_or_default()
        );

        let usage = build_agy_wsl_usage_spec("Ubuntu", "/home/alice/.gemini", &[], None).unwrap();
        let out = Command::new("sh")
            .args(&usage.argv[4..])
            .env("SHELL", "/bin/sh")
            .env("PATH", &path_env)
            .env("GEMINI_API_KEY", "should-unset")
            .envs(usage.env)
            .output()
            .unwrap();
        assert!(out.status.success());
        let body = after_sentinel(&out.stdout, USAGE_OUTPUT_SENTINEL);
        let parsed: serde_json::Value = serde_json::from_slice(body).unwrap();
        assert_eq!(parsed["dir"], "--gemini_dir=/home/alice/.gemini");
        assert_eq!(parsed["key"], "");
        assert_eq!(parsed["upd"], "true");

        let models = build_agy_wsl_models_spec(
            "Ubuntu",
            "/home/alice/.gemini",
            Some("secret-key"),
            Some("https://relay.example.test"),
            &[],
            None,
        )
        .unwrap();
        let out2 = Command::new("sh")
            .args(&models.argv[4..])
            .env("SHELL", "/bin/sh")
            .env("PATH", &path_env)
            .envs(models.env)
            .output()
            .unwrap();
        assert!(out2.status.success());
        let body2 = String::from_utf8_lossy(after_sentinel(&out2.stdout, MODELS_OUTPUT_SENTINEL));
        assert!(body2.contains("gemini-3.8\tGemini 3.8"), "{body2}");
        assert!(body2.contains("KEY=secret-key"), "{body2}");
    }
}
