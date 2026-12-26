//! C-LINK (CorosLink desktop) 配置与安全凭据读写模块
//!
//! C-LINK 是 Electron 桌面应用，配置存放在 Electron `userData` 目录：
//! - Windows: `%APPDATA%\C-LINK`
//! - macOS: `~/Library/Application Support/C-LINK`
//! - Linux: `$XDG_CONFIG_HOME/C-LINK`（回退 `~/.config/C-LINK`）
//!
//! 主要文件：
//! - `ai.json`: 当前选中的供应商（`picked`）、各供应商模型（`models`）、推理强度（`efforts`）、
//!   本地/自定义 OpenAI 兼容端点（`localUrl`）、CLI 路径（`programs`）、默认模型（`defaults`）、
//!   教练自定义指令（`instructions`）和图表开关（`charts`）。
//! - `ai-secrets.bin`: Electron `safeStorage`（Chromium `os_crypt`）加密的 JSON 字典，
//!   键为供应商 ID（如 `openai`、`anthropic`、`local`、`chatgpt`）及 `mcp:<server_id>`。
//! - `mcp.json`: MCP 服务器列表（`{ "servers": [...] }`），敏感环境变量/请求头/令牌存于
//!   `ai-secrets.bin` 的 `mcp:<id>` 条目中。

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use url::Url;

use crate::config::{atomic_write, write_json_file};
use crate::error::AppError;
use crate::provider::Provider;
use crate::settings;
use crate::sync_utils::lock_file_operation;

const AI_CONFIG_FILE: &str = "ai.json";
const AI_SECRETS_FILE: &str = "ai-secrets.bin";
const MCP_CONFIG_FILE: &str = "mcp.json";
#[cfg(windows)]
const LOCAL_STATE_FILE: &str = "Local State";

/// C-LINK 支持的全部供应商 ID（与 C-LINK 主进程 `Vae` 目录表一一对应）。
pub const CLINK_PROVIDER_IDS: &[&str] = &[
    "chatgpt",
    "claude-code",
    "gemini-cli",
    "antigravity",
    "opencode",
    "openai",
    "anthropic",
    "gemini",
    "deepseek",
    "openrouter",
    "qwen",
    "qwen-cn",
    "mimo",
    "local",
];

/// API Key 型供应商（使用固定官方端点 + `ai-secrets.bin[id]`）
pub const CLINK_KEY_PROVIDERS: &[&str] = &[
    "openai",
    "anthropic",
    "gemini",
    "deepseek",
    "openrouter",
    "qwen",
    "qwen-cn",
    "mimo",
];

/// 账号 / 本地 CLI 型供应商（通过登录或本地 CLI 运行，不写 API Key）
pub const CLINK_ACCOUNT_PROVIDERS: &[&str] = &[
    "chatgpt",
    "claude-code",
    "gemini-cli",
    "antigravity",
    "opencode",
];

static CLINK_FILE_LOCK: Mutex<()> = Mutex::new(());

/// C-LINK 供应商卡片存储在 `Provider.settings_config` 里的字段结构。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CLinkProviderConfig {
    pub provider: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub api_key: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub base_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub program: Option<String>,
}

/// 判断字符串是否是 C-LINK 识别的供应商 ID。
pub fn is_valid_provider_id(id: &str) -> bool {
    CLINK_PROVIDER_IDS.contains(&id)
}

pub fn is_account_provider(id: &str) -> bool {
    CLINK_ACCOUNT_PROVIDERS.contains(&id)
}

pub fn is_key_provider(id: &str) -> bool {
    CLINK_KEY_PROVIDERS.contains(&id)
}

pub fn default_model_for(provider_id: &str) -> &'static str {
    match provider_id {
        "openai" => "gpt-5-mini",
        "anthropic" => "claude-haiku-5-5",
        "gemini" => "gemini-3.8-flash",
        "deepseek" => "deepseek-flash",
        "openrouter" => "openrouter/auto",
        "qwen" | "qwen-cn" => "qwen-plus",
        "mimo" => "mimo-v2.5-pro",
        _ => "",
    }
}

pub fn provider_display_name(provider_id: &str) -> &'static str {
    match provider_id {
        "chatgpt" => "ChatGPT",
        "claude-code" => "Claude Code",
        "gemini-cli" => "Gemini CLI",
        "antigravity" => "Antigravity",
        "opencode" => "OpenCode",
        "openai" => "OpenAI",
        "anthropic" => "Anthropic",
        "gemini" => "Gemini",
        "deepseek" => "DeepSeek",
        "openrouter" => "OpenRouter",
        "qwen" => "Qwen",
        "qwen-cn" => "Qwen (China)",
        "mimo" => "Xiaomi MiMo",
        "local" => "Custom / Local",
        _ => "C-LINK",
    }
}

/// 获取 C-LINK 数据目录。
///
/// 优先级：
/// 1. 环境变量 `CLINK_USER_DATA`（与 C-LINK 自身保持一致）
/// 2. 设置页自定义目录 `clinkConfigDir`
/// 3. 默认平台 `userData` 目录（Windows `%APPDATA%\C-LINK`，macOS `~/Library/Application Support/C-LINK`，Linux `$XDG_CONFIG_HOME/C-LINK` 或 `~/.config/C-LINK`）
pub fn data_dir() -> PathBuf {
    if let Ok(raw) = std::env::var("CLINK_USER_DATA") {
        let trimmed = raw.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed);
        }
    }
    if let Some(custom) = settings::get_clink_override_dir() {
        return custom;
    }
    default_data_dir()
}

pub fn default_data_dir() -> PathBuf {
    #[cfg(test)]
    if let Some(home) = std::env::var_os("CC_SWITCH_TEST_HOME").filter(|v| !v.is_empty()) {
        return PathBuf::from(home).join(".config").join("C-LINK");
    }

    dirs::config_dir()
        .unwrap_or_else(|| crate::config::get_home_dir().join(".config"))
        .join("C-LINK")
}

pub fn ai_config_path() -> PathBuf {
    data_dir().join(AI_CONFIG_FILE)
}

pub fn ai_secrets_path() -> PathBuf {
    data_dir().join(AI_SECRETS_FILE)
}

pub fn mcp_config_path() -> PathBuf {
    data_dir().join(MCP_CONFIG_FILE)
}

/// 按 C-LINK `localBase` 规则校验并归一化 `localUrl`：
/// - 必须为合法 URL，不允许带用户名/密码/query/fragment
/// - 任意 `https://` 地址均合法；`http://` 仅允许本机或局域网地址
/// - 去掉末尾斜杠
pub fn normalize_local_url(raw: &str) -> Result<String, AppError> {
    let trimmed = raw.trim();
    let url = Url::parse(trimmed).map_err(|_| {
        AppError::localized(
            "clink.local_url.invalid",
            "自定义端点 URL 格式无效，请填写合法的 http://（本机/局域网）或 https:// 地址",
            "Invalid custom endpoint URL. Use an https:// URL or a local/LAN http:// URL.",
        )
    })?;
    if !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(AppError::localized(
            "clink.local_url.disallowed_parts",
            "自定义端点 URL 不能包含用户名、密码、查询参数或片段",
            "Custom endpoint URL must not include credentials, query parameters, or fragments.",
        ));
    }
    let host = url
        .host_str()
        .unwrap_or("")
        .trim_start_matches('[')
        .trim_end_matches(']');
    let is_local_host = host.eq_ignore_ascii_case("localhost")
        || host.to_ascii_lowercase().ends_with(".local")
        || host == "::1"
        || host.starts_with("127.")
        || host.starts_with("10.")
        || host.starts_with("192.168.")
        || is_rfc1918_172(host)
        || host.to_ascii_lowercase().starts_with("fc")
        || host.to_ascii_lowercase().starts_with("fd");

    let scheme = url.scheme();
    if scheme != "https" && !(scheme == "http" && is_local_host) {
        return Err(AppError::localized(
            "clink.local_url.scheme_rejected",
            "C-LINK 仅允许 https:// 端点，或指向本机 / 局域网的 http:// 端点",
            "C-LINK only allows https:// endpoints or local/LAN http:// endpoints.",
        ));
    }
    Ok(url.as_str().trim_end_matches('/').to_string())
}

fn is_rfc1918_172(host: &str) -> bool {
    let Some(rest) = host.strip_prefix("172.") else {
        return false;
    };
    let Some((second, _)) = rest.split_once('.') else {
        return false;
    };
    second
        .parse::<u8>()
        .is_ok_and(|octet| (16..=31).contains(&octet))
}

fn default_ai_json() -> Map<String, Value> {
    let mut map = Map::new();
    map.insert("picked".to_string(), Value::Null);
    map.insert("models".to_string(), json!({}));
    map.insert("efforts".to_string(), json!({}));
    map.insert("localUrl".to_string(), Value::Null);
    map.insert("programs".to_string(), json!({}));
    map.insert("defaults".to_string(), json!({}));
    map.insert("instructions".to_string(), Value::String(String::new()));
    map.insert("charts".to_string(), Value::Bool(true));
    map
}

fn read_ai_json_map(dir: &Path) -> Result<Map<String, Value>, AppError> {
    let path = dir.join(AI_CONFIG_FILE);
    if !path.exists() {
        return Ok(default_ai_json());
    }
    let content = std::fs::read_to_string(&path).map_err(|e| AppError::io(&path, e))?;
    let value: Value = serde_json::from_str(&content).map_err(|e| AppError::json(&path, e))?;
    let mut map = default_ai_json();
    if let Some(obj) = value.as_object() {
        for (k, v) in obj {
            map.insert(k.clone(), v.clone());
        }
    }
    Ok(map)
}

fn write_ai_json_map(dir: &Path, map: &Map<String, Value>) -> Result<(), AppError> {
    if !dir.exists() {
        std::fs::create_dir_all(dir).map_err(|e| AppError::io(dir, e))?;
    }
    write_json_file(&dir.join(AI_CONFIG_FILE), &Value::Object(map.clone()))
}

fn ensure_object_field<'a>(
    map: &'a mut Map<String, Value>,
    key: &str,
) -> &'a mut Map<String, Value> {
    let needs_object = !map.get(key).is_some_and(Value::is_object);
    if needs_object {
        map.insert(key.to_string(), Value::Object(Map::new()));
    }
    map.get_mut(key)
        .and_then(Value::as_object_mut)
        .expect("object field just ensured")
}

/// 校验并解析 `Provider.settings_config` 为 `CLinkProviderConfig`。
pub fn parse_provider_config(settings: &Value) -> Result<CLinkProviderConfig, AppError> {
    let config: CLinkProviderConfig = serde_json::from_value(settings.clone())
        .map_err(|e| AppError::InvalidInput(format!("无效的 C-LINK 供应商配置: {e}")))?;
    let provider_id = config.provider.trim();
    if !is_valid_provider_id(provider_id) {
        return Err(AppError::localized(
            "clink.provider.invalid",
            format!("不支持的 C-LINK 供应商类型: {provider_id}"),
            format!("Unsupported C-LINK provider type: {provider_id}"),
        ));
    }
    if provider_id == "local" {
        if let Some(url) = config
            .base_url
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            normalize_local_url(url)?;
        }
    }
    Ok(CLinkProviderConfig {
        provider: provider_id.to_string(),
        model: config.model.map(|s| s.trim().to_string()),
        api_key: config.api_key.map(|s| s.trim().to_string()),
        base_url: config.base_url.map(|s| s.trim().to_string()),
        effort: config.effort.map(|s| s.trim().to_string()),
        program: config.program.map(|s| s.trim().to_string()),
    })
}

/// 把选中的供应商写入 C-LINK 的 `ai.json` 和（如有 API Key）`ai-secrets.bin`。
pub fn apply_provider(provider: &Provider) -> Result<(), AppError> {
    let _guard = lock_file_operation(&CLINK_FILE_LOCK);
    apply_provider_in(&data_dir(), provider)
}

pub(crate) fn apply_provider_in(dir: &Path, provider: &Provider) -> Result<(), AppError> {
    let cfg = parse_provider_config(&provider.settings_config)?;

    // 1. 先处理凭据库（需要写 Key 但无法访问保险库时，在改 ai.json 之前就报错，保持一致）
    let api_key = cfg.api_key.as_deref().unwrap_or("");
    if !is_account_provider(&cfg.provider) {
        if !api_key.is_empty() {
            set_secret_in(dir, &cfg.provider, Some(api_key))?;
        } else if cfg.provider == "local" && dir.join(AI_SECRETS_FILE).exists() {
            // 切换到无需 API Key 的本地服务器（如 Ollama/LM Studio）时清掉旧的 local key，
            // 避免向本地服务发送多余的 Authorization 头。
            if let Err(err) = set_secret_in(dir, "local", None) {
                log::warn!("清除 C-LINK local API key 失败（继续写入 ai.json）: {err}");
            }
        }
    }

    // 2. 更新 ai.json，保留其它字段（instructions、charts、defaults、其它供应商的 model/effort/program）
    let mut ai = read_ai_json_map(dir)?;
    ai.insert("picked".to_string(), Value::String(cfg.provider.clone()));

    if let Some(model) = cfg.model.as_deref() {
        let models = ensure_object_field(&mut ai, "models");
        if !model.is_empty() {
            models.insert(cfg.provider.clone(), Value::String(model.to_string()));
        } else if !models.contains_key(&cfg.provider) {
            let fallback = default_model_for(&cfg.provider);
            if !fallback.is_empty() {
                models.insert(cfg.provider.clone(), Value::String(fallback.to_string()));
            }
        }
    }

    if cfg.provider == "local" {
        if let Some(raw_url) = cfg.base_url.as_deref().filter(|s| !s.is_empty()) {
            let normalized = normalize_local_url(raw_url)?;
            ai.insert("localUrl".to_string(), Value::String(normalized));
        }
    }

    if let Some(effort) = cfg.effort.as_deref() {
        let efforts = ensure_object_field(&mut ai, "efforts");
        if effort.is_empty() {
            efforts.remove(&cfg.provider);
        } else {
            efforts.insert(cfg.provider.clone(), Value::String(effort.to_string()));
        }
    }

    if is_account_provider(&cfg.provider) {
        if let Some(program) = cfg.program.as_deref() {
            let programs = ensure_object_field(&mut ai, "programs");
            if program.is_empty() {
                programs.remove(&cfg.provider);
            } else {
                programs.insert(cfg.provider.clone(), Value::String(program.to_string()));
            }
        }
    }

    write_ai_json_map(dir, &ai)
}

/// 读取当前 C-LINK 的 live 配置，投影为 CC Switch `settingsConfig` 对象。
pub fn read_live_settings() -> Result<Value, AppError> {
    let _guard = lock_file_operation(&CLINK_FILE_LOCK);
    read_live_settings_in(&data_dir())
}

pub(crate) fn read_live_settings_in(dir: &Path) -> Result<Value, AppError> {
    let path = dir.join(AI_CONFIG_FILE);
    if !path.exists() {
        return Err(AppError::localized(
            "clink.config.missing",
            format!("C-LINK 配置文件不存在: {}", path.display()),
            format!("C-LINK config file not found: {}", path.display()),
        ));
    }
    let ai = read_ai_json_map(dir)?;
    let picked = ai
        .get("picked")
        .and_then(Value::as_str)
        .filter(|id| is_valid_provider_id(id))
        .map(str::to_string)
        .or_else(|| {
            // 若用户还没显式选中 picked，回退到 models 中第一个合法供应商
            ai.get("models")
                .and_then(Value::as_object)
                .and_then(|models| {
                    models
                        .keys()
                        .find(|id| is_valid_provider_id(id.as_str()))
                        .cloned()
                })
        });

    let Some(provider_id) = picked else {
        return Ok(json!({}));
    };

    let model = ai
        .get("models")
        .and_then(Value::as_object)
        .and_then(|m| m.get(&provider_id))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);

    let effort = ai
        .get("efforts")
        .and_then(Value::as_object)
        .and_then(|m| m.get(&provider_id))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);

    let program = ai
        .get("programs")
        .and_then(Value::as_object)
        .and_then(|m| m.get(&provider_id))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);

    let base_url = if provider_id == "local" {
        ai.get("localUrl")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
    } else {
        None
    };

    let api_key = if !is_account_provider(&provider_id) {
        read_secret_in(dir, &provider_id).ok().flatten()
    } else {
        None
    };

    let mut out = Map::new();
    out.insert("provider".to_string(), Value::String(provider_id));
    if let Some(m) = model {
        out.insert("model".to_string(), Value::String(m));
    }
    if let Some(k) = api_key {
        out.insert("apiKey".to_string(), Value::String(k));
    }
    if let Some(u) = base_url {
        out.insert("baseUrl".to_string(), Value::String(u));
    }
    if let Some(e) = effort {
        out.insert("effort".to_string(), Value::String(e));
    }
    if let Some(p) = program {
        out.insert("program".to_string(), Value::String(p));
    }
    Ok(Value::Object(out))
}

/// 读取 `ai.json` 中的教练自定义指令（`instructions`）。
pub fn read_instructions() -> Result<Option<String>, AppError> {
    let _guard = lock_file_operation(&CLINK_FILE_LOCK);
    read_instructions_in(&data_dir())
}

pub(crate) fn read_instructions_in(dir: &Path) -> Result<Option<String>, AppError> {
    let path = dir.join(AI_CONFIG_FILE);
    if !path.exists() {
        return Ok(None);
    }
    let ai = read_ai_json_map(dir)?;
    Ok(Some(
        ai.get("instructions")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string(),
    ))
}

/// 写入 `ai.json` 中的教练自定义指令（`instructions`），保留其它字段。
pub fn write_instructions(content: &str) -> Result<(), AppError> {
    let _guard = lock_file_operation(&CLINK_FILE_LOCK);
    write_instructions_in(&data_dir(), content)
}

pub(crate) fn write_instructions_in(dir: &Path, content: &str) -> Result<(), AppError> {
    let mut ai = read_ai_json_map(dir)?;
    ai.insert(
        "instructions".to_string(),
        Value::String(content.to_string()),
    );
    write_ai_json_map(dir, &ai)
}

// ============================================================================
// MCP storage helpers (mcp.json + ai-secrets.bin `mcp:<id>`)
// ============================================================================

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CLinkMcpFile {
    #[serde(default)]
    pub servers: Vec<Value>,
}

pub(crate) fn read_mcp_file_in(dir: &Path) -> Result<CLinkMcpFile, AppError> {
    let path = dir.join(MCP_CONFIG_FILE);
    if !path.exists() {
        return Ok(CLinkMcpFile {
            servers: Vec::new(),
        });
    }
    let content = std::fs::read_to_string(&path).map_err(|e| AppError::io(&path, e))?;
    if content.trim().is_empty() {
        return Ok(CLinkMcpFile {
            servers: Vec::new(),
        });
    }
    serde_json::from_str(&content).map_err(|e| AppError::json(&path, e))
}

pub(crate) fn write_mcp_file_in(dir: &Path, file: &CLinkMcpFile) -> Result<(), AppError> {
    if !dir.exists() {
        std::fs::create_dir_all(dir).map_err(|e| AppError::io(dir, e))?;
    }
    let value = serde_json::to_value(file)
        .map_err(|e| AppError::Message(format!("序列化 C-LINK mcp.json 失败: {e}")))?;
    write_json_file(&dir.join(MCP_CONFIG_FILE), &value)
}

pub(crate) fn with_file_lock<T>(f: impl FnOnce() -> Result<T, AppError>) -> Result<T, AppError> {
    let _guard = lock_file_operation(&CLINK_FILE_LOCK);
    f()
}

// ============================================================================
// Desktop app detection
// ============================================================================

/// 检测本机 C-LINK 桌面端安装状态、路径和版本。
pub fn desktop_status() -> crate::desktop_app::DesktopAppStatus {
    crate::desktop_app::DesktopAppStatus::from_detected(detect_desktop())
}

/// 返回 C-LINK 桌面端启动目标路径（供 DesktopApps 优雅重启服务使用）。
pub fn desktop_launch_target() -> Option<PathBuf> {
    detect_desktop().map(|(path, _)| path)
}

pub fn is_app_installed() -> bool {
    detect_desktop().is_some()
}

#[cfg(windows)]
fn detect_desktop() -> Option<crate::desktop_app::DetectedApp> {
    crate::desktop_app::detect_windows_candidates(
        "C-LINK",
        &["C-LINK.exe"],
        &["C-LINK", r"CorosLink\C-LINK"],
    )
}

#[cfg(target_os = "macos")]
fn detect_desktop() -> Option<crate::desktop_app::DetectedApp> {
    crate::desktop_app::detect("C-LINK", "C-LINK")
}

#[cfg(all(not(windows), not(target_os = "macos")))]
fn detect_desktop() -> Option<crate::desktop_app::DetectedApp> {
    // Linux: 常见安装位置或已有用户数据目录
    let candidates = [
        PathBuf::from("/opt/C-LINK/clink-desktop"),
        PathBuf::from("/usr/bin/clink-desktop"),
        crate::config::get_home_dir().join(".local/bin/clink-desktop"),
    ];
    candidates
        .into_iter()
        .find(|path| path.is_file())
        .map(|path| (path, None))
}

// ============================================================================
// Encrypted secrets vault (`ai-secrets.bin`, Chromium `os_crypt` format)
// ============================================================================

pub(crate) fn read_all_secrets_in(dir: &Path) -> Result<BTreeMap<String, String>, AppError> {
    let path = dir.join(AI_SECRETS_FILE);
    if !path.exists() {
        return Ok(BTreeMap::new());
    }
    let blob = std::fs::read(&path).map_err(|e| AppError::io(&path, e))?;
    if blob.is_empty() {
        return Ok(BTreeMap::new());
    }
    let plaintext = vault::decrypt_blob(dir, &blob)?;
    let parsed: Value = serde_json::from_str(&plaintext)
        .map_err(|e| AppError::Message(format!("解析 C-LINK ai-secrets.bin JSON 失败: {e}")))?;
    let mut out = BTreeMap::new();
    if let Some(obj) = parsed.as_object() {
        for (k, v) in obj {
            if let Some(s) = v.as_str() {
                out.insert(k.clone(), s.to_string());
            }
        }
    }
    Ok(out)
}

pub(crate) fn read_secret_in(dir: &Path, key: &str) -> Result<Option<String>, AppError> {
    let map = read_all_secrets_in(dir)?;
    Ok(map.get(key).cloned())
}

pub(crate) fn set_secret_in(dir: &Path, key: &str, value: Option<&str>) -> Result<(), AppError> {
    let mut map = read_all_secrets_in(dir)?;
    match value {
        Some(v) => {
            map.insert(key.to_string(), v.to_string());
        }
        None => {
            if map.remove(key).is_none() && !dir.join(AI_SECRETS_FILE).exists() {
                return Ok(());
            }
        }
    }
    let json = serde_json::to_string(&map)
        .map_err(|e| AppError::Message(format!("序列化 C-LINK 凭据失败: {e}")))?;
    let encrypted = vault::encrypt_blob(dir, &json)?;
    if !dir.exists() {
        std::fs::create_dir_all(dir).map_err(|e| AppError::io(dir, e))?;
    }
    atomic_write(&dir.join(AI_SECRETS_FILE), &encrypted)
}

mod vault {
    use super::*;

    /// 测试环境允许用 `CC_SWITCH_CLINK_TEST_KEY`（64 位十六进制，即 32 字节 AES-256-GCM 密钥）
    /// 隔离真实系统密钥链 / DPAPI，确保跨平台单测可完整覆盖加解密往返。
    #[cfg(test)]
    fn test_override_key() -> Option<[u8; 32]> {
        let hex = std::env::var("CC_SWITCH_CLINK_TEST_KEY").ok()?;
        let trimmed = hex.trim();
        if trimmed.len() != 64 {
            return None;
        }
        let mut out = [0u8; 32];
        for (i, slot) in out.iter_mut().enumerate() {
            *slot = u8::from_str_radix(&trimmed[i * 2..i * 2 + 2], 16).ok()?;
        }
        Some(out)
    }

    #[cfg(not(test))]
    fn test_override_key() -> Option<[u8; 32]> {
        None
    }

    fn encrypt_aes_256_gcm_v10(key: &[u8; 32], plaintext: &str) -> Result<Vec<u8>, AppError> {
        use ring::aead::{Aad, LessSafeKey, Nonce, UnboundKey, AES_256_GCM};
        use ring::rand::{SecureRandom, SystemRandom};

        let mut nonce_bytes = [0u8; 12];
        SystemRandom::new()
            .fill(&mut nonce_bytes)
            .map_err(|_| AppError::Message("生成加密随机数失败".into()))?;
        let unbound = UnboundKey::new(&AES_256_GCM, key)
            .map_err(|_| AppError::Message("初始化 AES-256-GCM 密钥失败".into()))?;
        let sealing_key = LessSafeKey::new(unbound);
        let mut in_out = plaintext.as_bytes().to_vec();
        sealing_key
            .seal_in_place_append_tag(
                Nonce::assume_unique_for_key(nonce_bytes),
                Aad::empty(),
                &mut in_out,
            )
            .map_err(|_| AppError::Message("加密 C-LINK ai-secrets.bin 失败".into()))?;
        let mut result = Vec::with_capacity(3 + 12 + in_out.len());
        result.extend_from_slice(b"v10");
        result.extend_from_slice(&nonce_bytes);
        result.extend_from_slice(&in_out);
        Ok(result)
    }

    fn decrypt_aes_256_gcm_v10(key: &[u8; 32], blob: &[u8]) -> Result<String, AppError> {
        use ring::aead::{Aad, LessSafeKey, Nonce, UnboundKey, AES_256_GCM};

        if blob.len() < 3 + 12 + 16 || &blob[..3] != b"v10" {
            return Err(AppError::Message(
                "C-LINK ai-secrets.bin 格式不受支持（缺少 v10 头）".into(),
            ));
        }
        let mut nonce_bytes = [0u8; 12];
        nonce_bytes.copy_from_slice(&blob[3..15]);
        let unbound = UnboundKey::new(&AES_256_GCM, key)
            .map_err(|_| AppError::Message("初始化 AES-256-GCM 密钥失败".into()))?;
        let opening_key = LessSafeKey::new(unbound);
        let mut in_out = blob[15..].to_vec();
        let plain = opening_key
            .open_in_place(
                Nonce::assume_unique_for_key(nonce_bytes),
                Aad::empty(),
                &mut in_out,
            )
            .map_err(|_| {
                AppError::localized(
                    "clink.secrets.decrypt_failed",
                    "无法解密 C-LINK ai-secrets.bin，请确认当前系统用户与 C-LINK 一致",
                    "Failed to decrypt C-LINK ai-secrets.bin. Make sure you are running as the same OS user.",
                )
            })?;
        String::from_utf8(plain.to_vec())
            .map_err(|e| AppError::Message(format!("C-LINK ai-secrets.bin 不是有效 UTF-8: {e}")))
    }

    #[cfg(windows)]
    fn windows_master_key(dir: &Path) -> Result<[u8; 32], AppError> {
        use base64::Engine;
        use windows_sys::Win32::Foundation::LocalFree;
        use windows_sys::Win32::Security::Cryptography::{CryptUnprotectData, CRYPT_INTEGER_BLOB};

        let ls_path = dir.join(LOCAL_STATE_FILE);
        if !ls_path.exists() {
            return Err(AppError::localized(
                "clink.local_state.missing",
                format!(
                    "未找到 C-LINK 密钥文件 ({})，请先启动一次 C-LINK 以初始化安全凭据库",
                    ls_path.display()
                ),
                format!(
                    "C-LINK Local State file not found ({}). Launch C-LINK once to initialize its secure vault.",
                    ls_path.display()
                ),
            ));
        }
        let content = std::fs::read_to_string(&ls_path).map_err(|e| AppError::io(&ls_path, e))?;
        let ls: Value = serde_json::from_str(&content).map_err(|e| AppError::json(&ls_path, e))?;
        let encoded = ls
            .pointer("/os_crypt/encrypted_key")
            .and_then(Value::as_str)
            .ok_or_else(|| {
                AppError::Message("C-LINK Local State 缺少 os_crypt.encrypted_key".into())
            })?;
        let raw = base64::engine::general_purpose::STANDARD
            .decode(encoded.trim())
            .map_err(|e| AppError::Message(format!("解码 Local State 密钥失败: {e}")))?;
        if raw.len() <= 5 || &raw[..5] != b"DPAPI" {
            return Err(AppError::Message(
                "C-LINK Local State 密钥不是 DPAPI 格式".into(),
            ));
        }
        let mut encrypted_slice = raw[5..].to_vec();
        let in_blob = CRYPT_INTEGER_BLOB {
            cbData: encrypted_slice.len() as u32,
            pbData: encrypted_slice.as_mut_ptr(),
        };
        let mut out_blob = CRYPT_INTEGER_BLOB {
            cbData: 0,
            pbData: std::ptr::null_mut(),
        };
        // SAFETY: Windows DPAPI decrypts a CurrentUser-protected blob; pbData is freed via LocalFree.
        let ok = unsafe {
            CryptUnprotectData(
                &in_blob,
                std::ptr::null_mut(),
                std::ptr::null(),
                std::ptr::null_mut(),
                std::ptr::null(),
                0,
                &mut out_blob,
            )
        };
        if ok == 0 || out_blob.pbData.is_null() {
            return Err(AppError::localized(
                "clink.dpapi.failed",
                "Windows DPAPI 解密 C-LINK 主密钥失败",
                "Failed to unwrap C-LINK master key via Windows DPAPI.",
            ));
        }
        let key_bytes = unsafe {
            let slice = std::slice::from_raw_parts(out_blob.pbData, out_blob.cbData as usize);
            let vec = slice.to_vec();
            LocalFree(out_blob.pbData as _);
            vec
        };
        if key_bytes.len() != 32 {
            return Err(AppError::Message(format!(
                "C-LINK 主密钥长度异常: 期望 32 字节，实际 {} 字节",
                key_bytes.len()
            )));
        }
        let mut key = [0u8; 32];
        key.copy_from_slice(&key_bytes);
        Ok(key)
    }

    #[cfg(not(windows))]
    fn derive_cbc_key(password: &str, iterations: u32) -> [u8; 16] {
        use std::num::NonZeroU32;
        let mut key = [0u8; 16];
        ring::pbkdf2::derive(
            ring::pbkdf2::PBKDF2_HMAC_SHA1,
            NonZeroU32::new(iterations.max(1)).expect("non-zero"),
            b"saltysalt",
            password.as_bytes(),
            &mut key,
        );
        key
    }

    #[cfg(not(windows))]
    fn encrypt_aes_128_cbc(
        prefix: &[u8; 3],
        key: &[u8; 16],
        plaintext: &str,
    ) -> Result<Vec<u8>, AppError> {
        use aes::Aes128;
        use cbc::cipher::{block_padding::Pkcs7, BlockEncryptMut, KeyIvInit};

        type Aes128CbcEnc = cbc::Encryptor<Aes128>;
        let iv = [b' '; 16];
        let enc = Aes128CbcEnc::new(key.into(), &iv.into());
        let ct = enc.encrypt_padded_vec_mut::<Pkcs7>(plaintext.as_bytes());
        let mut out = Vec::with_capacity(3 + ct.len());
        out.extend_from_slice(prefix);
        out.extend_from_slice(&ct);
        Ok(out)
    }

    #[cfg(not(windows))]
    fn decrypt_aes_128_cbc(key: &[u8; 16], blob: &[u8]) -> Result<String, AppError> {
        use aes::Aes128;
        use cbc::cipher::{block_padding::Pkcs7, BlockDecryptMut, KeyIvInit};

        type Aes128CbcDec = cbc::Decryptor<Aes128>;
        if blob.len() <= 3 || (&blob[..3] != b"v10" && &blob[..3] != b"v11") {
            return Err(AppError::Message(
                "C-LINK ai-secrets.bin 缺少 v10/v11 头".into(),
            ));
        }
        let iv = [b' '; 16];
        let dec = Aes128CbcDec::new(key.into(), &iv.into());
        let plain = dec
            .decrypt_padded_vec_mut::<Pkcs7>(&blob[3..])
            .map_err(|_| AppError::Message("解密 C-LINK ai-secrets.bin 失败".into()))?;
        String::from_utf8(plain)
            .map_err(|e| AppError::Message(format!("C-LINK ai-secrets.bin UTF-8 无效: {e}")))
    }

    #[cfg(target_os = "macos")]
    fn macos_keychain_password() -> Result<String, AppError> {
        use std::process::Command;
        for name in ["CorosLink", "C-LINK"] {
            let service = format!("{name} Safe Storage");
            let account = format!("{name} Key");
            if let Ok(output) = Command::new("/usr/bin/security")
                .args([
                    "find-generic-password",
                    "-w",
                    "-s",
                    &service,
                    "-a",
                    &account,
                ])
                .output()
            {
                if output.status.success() {
                    let pass = String::from_utf8_lossy(&output.stdout)
                        .trim_end_matches('\n')
                        .to_string();
                    if !pass.is_empty() {
                        return Ok(pass);
                    }
                }
            }
        }
        Err(AppError::localized(
            "clink.keychain.missing",
            "未在 macOS 钥匙串中找到 C-LINK 密钥，请先启动一次 C-LINK",
            "C-LINK Safe Storage key not found in macOS Keychain. Launch C-LINK once first.",
        ))
    }

    #[cfg(target_os = "linux")]
    fn linux_secret_password() -> Option<String> {
        use std::process::Command;
        for app in ["c-link", "coroslink"] {
            if let Ok(output) = Command::new("secret-tool")
                .args([
                    "lookup",
                    "xdg:schema",
                    "chrome_libsecret_os_crypt_password_v2",
                    "application",
                    app,
                ])
                .output()
            {
                if output.status.success() {
                    let pass = String::from_utf8_lossy(&output.stdout)
                        .trim_end_matches('\n')
                        .to_string();
                    if !pass.is_empty() {
                        return Some(pass);
                    }
                }
            }
        }
        None
    }

    pub fn decrypt_blob(dir: &Path, blob: &[u8]) -> Result<String, AppError> {
        if let Some(test_key) = test_override_key() {
            return decrypt_aes_256_gcm_v10(&test_key, blob);
        }
        #[cfg(windows)]
        {
            let key = windows_master_key(dir)?;
            decrypt_aes_256_gcm_v10(&key, blob)
        }
        #[cfg(target_os = "macos")]
        {
            let _ = dir;
            let pass = macos_keychain_password()?;
            let key = derive_cbc_key(&pass, 1003);
            decrypt_aes_128_cbc(&key, blob)
        }
        #[cfg(target_os = "linux")]
        {
            let _ = dir;
            if blob.starts_with(b"v10") {
                let key = derive_cbc_key("peanuts", 1);
                return decrypt_aes_128_cbc(&key, blob);
            }
            let pass = linux_secret_password().ok_or_else(|| {
                AppError::localized(
                    "clink.keychain.missing",
                    "未在系统密钥环中找到 C-LINK 密钥",
                    "C-LINK key not found in Linux keyring.",
                )
            })?;
            let key = derive_cbc_key(&pass, 1);
            decrypt_aes_128_cbc(&key, blob)
        }
        #[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
        {
            let _ = (dir, blob);
            Err(AppError::Message("当前平台不支持解密 C-LINK 凭据".into()))
        }
    }

    pub fn encrypt_blob(dir: &Path, plaintext: &str) -> Result<Vec<u8>, AppError> {
        if let Some(test_key) = test_override_key() {
            return encrypt_aes_256_gcm_v10(&test_key, plaintext);
        }
        #[cfg(windows)]
        {
            let key = windows_master_key(dir)?;
            encrypt_aes_256_gcm_v10(&key, plaintext)
        }
        #[cfg(target_os = "macos")]
        {
            let _ = dir;
            let pass = macos_keychain_password()?;
            let key = derive_cbc_key(&pass, 1003);
            encrypt_aes_128_cbc(b"v10", &key, plaintext)
        }
        #[cfg(target_os = "linux")]
        {
            let _ = dir;
            if let Some(pass) = linux_secret_password() {
                let key = derive_cbc_key(&pass, 1);
                encrypt_aes_128_cbc(b"v11", &key, plaintext)
            } else {
                let key = derive_cbc_key("peanuts", 1);
                encrypt_aes_128_cbc(b"v10", &key, plaintext)
            }
        }
        #[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
        {
            let _ = (dir, plaintext);
            Err(AppError::Message("当前平台不支持加密 C-LINK 凭据".into()))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serial_test::serial;

    const TEST_HEX_KEY: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

    fn sample_provider(settings: Value) -> Provider {
        Provider::with_id("p1".to_string(), "Test".to_string(), settings, None)
    }

    #[test]
    fn normalize_local_url_matches_clink_rules() {
        assert_eq!(
            normalize_local_url("https://api.example.com/v1/").unwrap(),
            "https://api.example.com/v1"
        );
        assert_eq!(
            normalize_local_url("http://localhost:11434/v1/").unwrap(),
            "http://localhost:11434/v1"
        );
        assert_eq!(
            normalize_local_url("http://127.0.0.1:8080/v1").unwrap(),
            "http://127.0.0.1:8080/v1"
        );
        assert_eq!(
            normalize_local_url("http://192.168.1.5:1234/v1").unwrap(),
            "http://192.168.1.5:1234/v1"
        );
        assert!(normalize_local_url("http://api.example.com/v1").is_err());
        assert!(normalize_local_url("https://user:pass@api.example.com/v1").is_err());
        assert!(normalize_local_url("https://api.example.com/v1?foo=bar").is_err());
    }

    #[test]
    #[serial]
    fn apply_provider_updates_ai_json_and_preserves_other_secrets_and_fields() {
        let _env =
            crate::test_support::EnvVars::new().set("CC_SWITCH_CLINK_TEST_KEY", TEST_HEX_KEY);
        let dir = tempfile::tempdir().unwrap();

        // Seed existing ai.json with instructions, charts=false, and another provider's model
        let existing_ai = json!({
            "picked": "antigravity",
            "models": { "antigravity": "gemini-3.5" },
            "efforts": { "antigravity": "high" },
            "localUrl": null,
            "programs": {},
            "defaults": { "antigravity": "gemini-3.5" },
            "instructions": "Keep advice brief.",
            "charts": false
        });
        write_json_file(&dir.path().join(AI_CONFIG_FILE), &existing_ai).unwrap();
        // Seed existing MCP OAuth secret
        set_secret_in(
            dir.path(),
            "mcp:coros123",
            Some("{\"oauth\":{\"token\":\"keep\"}}"),
        )
        .unwrap();

        // Switch to custom OpenAI-compatible provider via `local`
        let provider = sample_provider(json!({
            "provider": "local",
            "baseUrl": "https://relay.example.com/v1/",
            "apiKey": "sk-relay-secret",
            "model": "gpt-5-mini"
        }));
        apply_provider_in(dir.path(), &provider).unwrap();

        let live = read_live_settings_in(dir.path()).unwrap();
        assert_eq!(live["provider"], "local");
        assert_eq!(live["baseUrl"], "https://relay.example.com/v1");
        assert_eq!(live["apiKey"], "sk-relay-secret");
        assert_eq!(live["model"], "gpt-5-mini");

        // Verify untouched fields and untouched secrets are preserved
        let raw_ai: Value = serde_json::from_str(
            &std::fs::read_to_string(dir.path().join(AI_CONFIG_FILE)).unwrap(),
        )
        .unwrap();
        assert_eq!(raw_ai["instructions"], "Keep advice brief.");
        assert_eq!(raw_ai["charts"], false);
        assert_eq!(raw_ai["models"]["antigravity"], "gemini-3.5");
        assert_eq!(
            read_secret_in(dir.path(), "mcp:coros123")
                .unwrap()
                .as_deref(),
            Some("{\"oauth\":{\"token\":\"keep\"}}")
        );
    }

    #[test]
    #[serial]
    fn instructions_round_trip_preserves_ai_json() {
        let dir = tempfile::tempdir().unwrap();
        write_json_file(
            &dir.path().join(AI_CONFIG_FILE),
            &json!({
                "picked": "deepseek",
                "models": { "deepseek": "deepseek-chat" },
                "instructions": "old",
                "charts": true
            }),
        )
        .unwrap();

        assert_eq!(
            read_instructions_in(dir.path()).unwrap().as_deref(),
            Some("old")
        );
        write_instructions_in(dir.path(), "Focus on marathon pacing.").unwrap();
        assert_eq!(
            read_instructions_in(dir.path()).unwrap().as_deref(),
            Some("Focus on marathon pacing.")
        );
        let raw: Value = serde_json::from_str(
            &std::fs::read_to_string(dir.path().join(AI_CONFIG_FILE)).unwrap(),
        )
        .unwrap();
        assert_eq!(raw["picked"], "deepseek");
        assert_eq!(raw["models"]["deepseek"], "deepseek-chat");
    }
}
