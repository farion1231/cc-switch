//! Grok Build Desktop（Cursor 内核）的 BYOK（自带 API Key）配置读写与同步。
//!
//! Desktop 的 BYOK 配置分布在两处：
//! 1. `~/.grok/build-desktop/byok.json`（Molten 引擎）：
//!    - 明文结构：`openAIKey`、`claudeKey`、`googleKey`、`useOpenAIKey`、`useClaudeKey`、
//!      `useGoogleKey`、`openAIBaseUrl`、`useAzure`、`azureBaseUrl`、`azureDeployment`、
//!      `azureApiKey`、`useBedrock`、`bedrockRegion`、`bedrockAccessKey`、`bedrockSecretKey`、
//!      `teamBedrock`、`secretsImported`。
//!    - 若引擎曾将其加密存盘，文件会变成 `{"sealed": "<base64>"}`；写入时按明文 JSON 写出
//!      （Molten 引擎启动加载时原生支持直接读取明文 JSON）。
//! 2. `<Cursor 用户目录>/User/globalStorage/state.vscdb`（`ItemTable`）：
//!    - `src.vs.platform.reactivestorage.browser.reactiveStorageServiceImpl.persistentStorage.applicationUser`
//!      中的 `useOpenAIKey`、`openAIBaseUrl`、`useClaudeKey`、`useGoogleKey`、`azureState`、
//!      `bedrockState`、`aiSettings.userAddedModels`、`aiSettings.modelOverrideEnabled`。
//!    - `cursorAuth/{openAIKey,claudeKey,googleKey}`（清掉旧 `secret://cursorAuth/*Key` 后写入
//!      明文键，Desktop 下次启动会自动 hydrate 进系统密钥库）。
//!
//! 安全规则：写 `state.vscdb` 前若检测到 Desktop 进程正在运行，直接拒绝并提示用户手动关闭后重试，
//! 绝不主动结束 Desktop 进程。

use std::collections::BTreeSet;
use std::path::Path;
use std::time::Duration;

use rusqlite::{Connection, OpenFlags, TransactionBehavior};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};

use crate::config::atomic_write_private;
use crate::error::AppError;
use crate::provider::Provider;

const APPLICATION_USER_KEY: &str =
    "src.vs.platform.reactivestorage.browser.reactiveStorageServiceImpl.persistentStorage.applicationUser";

const SECRET_KEY_MAPPINGS: [(&str, &str); 3] = [
    ("cursorAuth/openAIKey", "openAIKey"),
    ("cursorAuth/claudeKey", "claudeKey"),
    ("cursorAuth/googleKey", "googleKey"),
];

const ALL_BYOK_SECRET_KEYS: [&str; 6] = [
    "openAIKey",
    "claudeKey",
    "googleKey",
    "azureApiKey",
    "bedrockAccessKey",
    "bedrockSecretKey",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ByokWritePlan {
    Apply(Box<GrokDesktopByokConfig>),
    DisableAll,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GrokDesktopByokConfig {
    #[serde(rename = "openAIKey", default)]
    pub open_ai_key: String,
    #[serde(default)]
    pub claude_key: String,
    #[serde(default)]
    pub google_key: String,
    #[serde(rename = "useOpenAIKey", default)]
    pub use_open_ai_key: bool,
    #[serde(default)]
    pub use_claude_key: bool,
    #[serde(default)]
    pub use_google_key: bool,
    #[serde(rename = "openAIBaseUrl", default)]
    pub open_ai_base_url: Option<String>,
    #[serde(default)]
    pub use_azure: bool,
    #[serde(default)]
    pub azure_base_url: String,
    #[serde(default)]
    pub azure_deployment: String,
    #[serde(default)]
    pub azure_api_key: String,
    #[serde(default)]
    pub use_bedrock: bool,
    #[serde(default)]
    pub bedrock_region: String,
    #[serde(default)]
    pub bedrock_access_key: String,
    #[serde(default)]
    pub bedrock_secret_key: String,
    #[serde(default)]
    pub team_bedrock: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub custom_models: Vec<String>,
}

impl GrokDesktopByokConfig {
    pub fn normalized(&self) -> Self {
        let mut seen = BTreeSet::new();
        let mut custom_models = Vec::new();
        for model in &self.custom_models {
            let trimmed = model.trim();
            if !trimmed.is_empty() && seen.insert(trimmed.to_string()) {
                custom_models.push(trimmed.to_string());
            }
        }
        Self {
            open_ai_key: self.open_ai_key.trim().to_string(),
            claude_key: self.claude_key.trim().to_string(),
            google_key: self.google_key.trim().to_string(),
            use_open_ai_key: self.use_open_ai_key,
            use_claude_key: self.use_claude_key,
            use_google_key: self.use_google_key,
            open_ai_base_url: self
                .open_ai_base_url
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string),
            use_azure: self.use_azure,
            azure_base_url: self.azure_base_url.trim().to_string(),
            azure_deployment: self.azure_deployment.trim().to_string(),
            azure_api_key: self.azure_api_key.trim().to_string(),
            use_bedrock: self.use_bedrock,
            bedrock_region: self.bedrock_region.trim().to_string(),
            bedrock_access_key: self.bedrock_access_key.trim().to_string(),
            bedrock_secret_key: self.bedrock_secret_key.trim().to_string(),
            team_bedrock: self.team_bedrock,
            custom_models,
        }
    }

    fn key_for_slot(&self, slot: &str) -> &str {
        match slot {
            "openAIKey" => &self.open_ai_key,
            "claudeKey" => &self.claude_key,
            "googleKey" => &self.google_key,
            _ => "",
        }
    }

    pub fn any_enabled(&self) -> bool {
        self.use_open_ai_key
            || self.use_claude_key
            || self.use_google_key
            || self.use_azure
            || self.use_bedrock
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GrokDesktopByokLiveState {
    pub config: GrokDesktopByokConfig,
    pub sealed: bool,
    pub exists: bool,
    pub running: bool,
}

fn sqlite_value_to_string(value: rusqlite::types::Value) -> Option<String> {
    match value {
        rusqlite::types::Value::Text(s) => Some(s),
        rusqlite::types::Value::Blob(bytes) => String::from_utf8(bytes).ok(),
        _ => None,
    }
}

fn read_application_user(db_path: &Path) -> Result<Option<Map<String, Value>>, AppError> {
    if !db_path.is_file() {
        return Ok(None);
    }
    let conn = Connection::open_with_flags(
        db_path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(|e| AppError::Config(format!("打开 state.vscdb 失败: {e}")))?;
    conn.busy_timeout(Duration::from_secs(2))
        .map_err(|e| AppError::Config(format!("设置 state.vscdb busy_timeout 失败: {e}")))?;

    let raw: Option<rusqlite::types::Value> = match conn.query_row(
        "SELECT value FROM ItemTable WHERE key = ?1",
        rusqlite::params![APPLICATION_USER_KEY],
        |row| row.get(0),
    ) {
        Ok(val) => Some(val),
        Err(rusqlite::Error::QueryReturnedNoRows) => None,
        Err(e) => {
            if e.to_string().contains("no such table") {
                return Ok(None);
            }
            return Err(AppError::Config(format!("查询 applicationUser 失败: {e}")));
        }
    };

    let Some(text) = raw.and_then(sqlite_value_to_string) else {
        return Ok(None);
    };
    let Ok(Value::Object(map)) = serde_json::from_str::<Value>(&text) else {
        return Ok(None);
    };
    Ok(Some(map))
}

fn hydrate_from_application_user(
    app_user: &Map<String, Value>,
    config: &mut GrokDesktopByokConfig,
    hydrate_flags: bool,
) {
    if hydrate_flags {
        if let Some(v) = app_user.get("useOpenAIKey").and_then(Value::as_bool) {
            config.use_open_ai_key = v;
        }
        if let Some(v) = app_user.get("openAIBaseUrl").and_then(Value::as_str) {
            let trimmed = v.trim();
            config.open_ai_base_url = (!trimmed.is_empty()).then(|| trimmed.to_string());
        }
        if let Some(v) = app_user.get("useClaudeKey").and_then(Value::as_bool) {
            config.use_claude_key = v;
        }
        if let Some(v) = app_user.get("useGoogleKey").and_then(Value::as_bool) {
            config.use_google_key = v;
        }
        if let Some(azure) = app_user.get("azureState").and_then(Value::as_object) {
            if let Some(v) = azure.get("useAzure").and_then(Value::as_bool) {
                config.use_azure = v;
            }
            if let Some(v) = azure.get("baseUrl").and_then(Value::as_str) {
                config.azure_base_url = v.trim().to_string();
            }
            if let Some(v) = azure.get("deployment").and_then(Value::as_str) {
                config.azure_deployment = v.trim().to_string();
            }
        }
        if let Some(bedrock) = app_user.get("bedrockState").and_then(Value::as_object) {
            if let Some(v) = bedrock.get("useBedrock").and_then(Value::as_bool) {
                config.use_bedrock = v;
            }
            if let Some(v) = bedrock.get("region").and_then(Value::as_str) {
                config.bedrock_region = v.trim().to_string();
            }
        }
    }

    if let Some(models) = app_user
        .get("aiSettings")
        .and_then(Value::as_object)
        .and_then(|ai| ai.get("userAddedModels"))
        .and_then(Value::as_array)
    {
        let mut seen = BTreeSet::new();
        let mut collected = Vec::new();
        for item in models {
            if let Some(s) = item.as_str().map(str::trim).filter(|s| !s.is_empty()) {
                if seen.insert(s.to_string()) {
                    collected.push(s.to_string());
                }
            }
        }
        config.custom_models = collected;
    }
}

fn merge_custom_models_vec(target: &mut Vec<String>, additions: Vec<String>) {
    let mut seen: BTreeSet<String> = target.iter().cloned().collect();
    for item in additions {
        let trimmed = item.trim();
        if !trimmed.is_empty() && seen.insert(trimmed.to_string()) {
            target.push(trimmed.to_string());
        }
    }
}

fn read_run_modes_custom_models(run_modes_path: &Path) -> Vec<String> {
    let Ok(raw) = std::fs::read_to_string(run_modes_path) else {
        return Vec::new();
    };
    let Ok(Value::Object(obj)) = serde_json::from_str::<Value>(&raw) else {
        return Vec::new();
    };
    let Some(models) = obj.get("userAddedModels").and_then(Value::as_array) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let mut seen = BTreeSet::new();
    for item in models {
        if let Some(s) = item.as_str().map(str::trim).filter(|s| !s.is_empty()) {
            if seen.insert(s.to_string()) {
                out.push(s.to_string());
            }
        }
    }
    out
}

fn update_run_modes_custom_models(
    run_modes_path: &Path,
    additions: &[String],
) -> Result<(), AppError> {
    if additions.is_empty() || !run_modes_path.is_file() {
        return Ok(());
    }
    let raw =
        std::fs::read_to_string(run_modes_path).map_err(|e| AppError::io(run_modes_path, e))?;
    let Ok(Value::Object(mut obj)) = serde_json::from_str::<Value>(&raw) else {
        return Ok(());
    };
    ensure_string_list_contains(&mut obj, "userAddedModels", additions);
    if let Some(Value::Array(pending)) = obj.get_mut("importPending") {
        pending.retain(|item| item.as_str() != Some("userAddedModels"));
    }
    if let Some(Value::Object(glass_seen)) = obj.get_mut("glassSeen") {
        ensure_string_list_contains(glass_seen, "userAddedModels", additions);
    }
    let mut bytes = serde_json::to_vec_pretty(&Value::Object(obj))
        .map_err(|e| AppError::Config(format!("序列化 run-modes.json 失败: {e}")))?;
    bytes.push(b'\n');
    atomic_write_private(run_modes_path, &bytes)
}

fn prefs_models_enabled(prefs_path: &Path, models: &[String]) -> bool {
    if models.is_empty() || !prefs_path.is_file() {
        return true;
    }
    let Ok(raw) = std::fs::read_to_string(prefs_path) else {
        return false;
    };
    let Ok(Value::Object(obj)) = serde_json::from_str::<Value>(&raw) else {
        return false;
    };
    let Some(toggles) = obj.get("modelToggles").and_then(Value::as_object) else {
        return false;
    };
    models
        .iter()
        .all(|m| toggles.get(m).and_then(Value::as_bool) == Some(true))
}

fn update_prefs_model_toggles(prefs_path: &Path, additions: &[String]) -> Result<(), AppError> {
    if additions.is_empty() || !prefs_path.is_file() {
        return Ok(());
    }
    let raw = std::fs::read_to_string(prefs_path).map_err(|e| AppError::io(prefs_path, e))?;
    let Ok(Value::Object(mut obj)) = serde_json::from_str::<Value>(&raw) else {
        return Ok(());
    };
    let toggles = obj
        .entry("modelToggles".to_string())
        .or_insert_with(|| Value::Object(Map::new()));
    if !toggles.is_object() {
        *toggles = Value::Object(Map::new());
    }
    if let Some(toggles_obj) = toggles.as_object_mut() {
        for model in additions {
            toggles_obj.insert(model.clone(), json!(true));
        }
    }
    let mut bytes = serde_json::to_vec_pretty(&Value::Object(obj))
        .map_err(|e| AppError::Config(format!("序列化 prefs.json 失败: {e}")))?;
    bytes.push(b'\n');
    atomic_write_private(prefs_path, &bytes)
}

fn invalidate_model_catalog_cache(model_catalog_path: &Path) {
    if !model_catalog_path.is_file() {
        return;
    }
    if let Err(err) = std::fs::remove_file(model_catalog_path) {
        if err.kind() != std::io::ErrorKind::NotFound {
            log::warn!(
                "清理 Grok Build Desktop 模型目录缓存失败 ({}): {err}",
                model_catalog_path.display()
            );
        }
    }
}

/// 读取当前本机 Grok Build Desktop BYOK 配置。
pub fn read_live_byok() -> Result<GrokDesktopByokLiveState, AppError> {
    read_live_byok_at(
        &crate::grok_desktop::grok_build_desktop_byok_path(),
        &crate::grok_desktop::grok_build_desktop_run_modes_path(),
        &crate::grok_desktop::desktop_state_db_path(),
        crate::grok_desktop::is_desktop_running(),
    )
}

pub(crate) fn read_live_byok_at(
    byok_path: &Path,
    run_modes_path: &Path,
    db_path: &Path,
    running: bool,
) -> Result<GrokDesktopByokLiveState, AppError> {
    let mut config = GrokDesktopByokConfig::default();
    let mut sealed = false;
    let mut exists = false;

    match std::fs::read_to_string(byok_path) {
        Ok(raw) => {
            exists = true;
            if let Ok(Value::Object(obj)) = serde_json::from_str::<Value>(&raw) {
                if obj.get("sealed").and_then(Value::as_str).is_some() {
                    sealed = true;
                } else if let Ok(parsed) =
                    serde_json::from_value::<GrokDesktopByokConfig>(Value::Object(obj))
                {
                    config = parsed;
                }
            }
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(AppError::io(byok_path, e)),
    }

    if let Some(app_user) = read_application_user(db_path)? {
        hydrate_from_application_user(&app_user, &mut config, sealed || !exists);
    }
    let run_modes_models = read_run_modes_custom_models(run_modes_path);
    if !run_modes_models.is_empty() {
        merge_custom_models_vec(&mut config.custom_models, run_modes_models);
    }

    Ok(GrokDesktopByokLiveState {
        config: config.normalized(),
        sealed,
        exists,
        running,
    })
}

fn ensure_string_list_contains(obj: &mut Map<String, Value>, key: &str, additions: &[String]) {
    let arr = obj
        .entry(key.to_string())
        .or_insert_with(|| Value::Array(Vec::new()));
    if !arr.is_array() {
        *arr = Value::Array(Vec::new());
    }
    if let Some(items) = arr.as_array_mut() {
        let mut existing: BTreeSet<String> = items
            .iter()
            .filter_map(Value::as_str)
            .map(str::to_string)
            .collect();
        for model in additions {
            if existing.insert(model.clone()) {
                items.push(Value::String(model.clone()));
            }
        }
    }
}

fn update_application_user_object(app_user: &mut Map<String, Value>, cfg: &GrokDesktopByokConfig) {
    app_user.insert("useOpenAIKey".to_string(), json!(cfg.use_open_ai_key));
    app_user.insert(
        "openAIBaseUrl".to_string(),
        match &cfg.open_ai_base_url {
            Some(url) => Value::String(url.clone()),
            None => Value::Null,
        },
    );
    app_user.insert("useClaudeKey".to_string(), json!(cfg.use_claude_key));
    app_user.insert("useGoogleKey".to_string(), json!(cfg.use_google_key));

    let azure = app_user
        .entry("azureState".to_string())
        .or_insert_with(|| Value::Object(Map::new()));
    if !azure.is_object() {
        *azure = Value::Object(Map::new());
    }
    if let Some(azure_obj) = azure.as_object_mut() {
        azure_obj.insert("useAzure".to_string(), json!(cfg.use_azure));
        if cfg.use_azure {
            azure_obj.insert("baseUrl".to_string(), json!(cfg.azure_base_url));
            azure_obj.insert("deployment".to_string(), json!(cfg.azure_deployment));
            azure_obj.insert("apiKey".to_string(), json!(cfg.azure_api_key));
        }
    }

    let bedrock = app_user
        .entry("bedrockState".to_string())
        .or_insert_with(|| Value::Object(Map::new()));
    if !bedrock.is_object() {
        *bedrock = Value::Object(Map::new());
    }
    if let Some(bedrock_obj) = bedrock.as_object_mut() {
        bedrock_obj.insert("useBedrock".to_string(), json!(cfg.use_bedrock));
        if cfg.use_bedrock {
            bedrock_obj.insert("region".to_string(), json!(cfg.bedrock_region));
            bedrock_obj.insert("accessKey".to_string(), json!(cfg.bedrock_access_key));
            bedrock_obj.insert("secretKey".to_string(), json!(cfg.bedrock_secret_key));
        }
    }

    if !cfg.custom_models.is_empty() {
        let ai_settings = app_user
            .entry("aiSettings".to_string())
            .or_insert_with(|| Value::Object(Map::new()));
        if !ai_settings.is_object() {
            *ai_settings = Value::Object(Map::new());
        }
        if let Some(ai_obj) = ai_settings.as_object_mut() {
            ensure_string_list_contains(ai_obj, "userAddedModels", &cfg.custom_models);
            ensure_string_list_contains(ai_obj, "modelOverrideEnabled", &cfg.custom_models);
        }
    }
}

fn serialize_byok_json(cfg: &GrokDesktopByokConfig) -> Result<Vec<u8>, AppError> {
    let payload = json!({
        "openAIKey": cfg.open_ai_key,
        "claudeKey": cfg.claude_key,
        "googleKey": cfg.google_key,
        "useOpenAIKey": cfg.use_open_ai_key,
        "useClaudeKey": cfg.use_claude_key,
        "useGoogleKey": cfg.use_google_key,
        "openAIBaseUrl": cfg.open_ai_base_url,
        "useAzure": cfg.use_azure,
        "azureBaseUrl": cfg.azure_base_url,
        "azureDeployment": cfg.azure_deployment,
        "azureApiKey": cfg.azure_api_key,
        "useBedrock": cfg.use_bedrock,
        "bedrockRegion": cfg.bedrock_region,
        "bedrockAccessKey": cfg.bedrock_access_key,
        "bedrockSecretKey": cfg.bedrock_secret_key,
        "teamBedrock": cfg.team_bedrock,
        "secretsImported": true,
    });
    let mut bytes = serde_json::to_vec_pretty(&payload)
        .map_err(|e| AppError::Config(format!("序列化 byok.json 失败: {e}")))?;
    bytes.push(b'\n');
    Ok(bytes)
}

fn desktop_running_error() -> AppError {
    AppError::localized(
        "grokbuild.desktop.running",
        "Grok Build 桌面端正在运行，请先手动关闭桌面端后再重试。",
        "Grok Build Desktop is running. Please close it manually and try again.",
    )
}

fn disable_application_user_toggles(app_user: &mut Map<String, Value>) {
    app_user.insert("useOpenAIKey".to_string(), json!(false));
    app_user.insert("useClaudeKey".to_string(), json!(false));
    app_user.insert("useGoogleKey".to_string(), json!(false));
    if let Some(Value::Object(azure_obj)) = app_user.get_mut("azureState") {
        azure_obj.insert("useAzure".to_string(), json!(false));
    }
    if let Some(Value::Object(bedrock_obj)) = app_user.get_mut("bedrockState") {
        bedrock_obj.insert("useBedrock".to_string(), json!(false));
    }
}

/// 将 BYOK 配置写入 `byok.json`、`molten/run-modes.json`、`molten/prefs.json` 与 `state.vscdb`。
/// 若 Desktop 正在运行，先拒绝并返回提示（绝不杀进程）。
pub fn write_live_byok(config: &GrokDesktopByokConfig) -> Result<(), AppError> {
    write_live_byok_at(
        config,
        &crate::grok_desktop::grok_build_desktop_byok_path(),
        &crate::grok_desktop::grok_build_desktop_run_modes_path(),
        &crate::grok_desktop::grok_build_desktop_prefs_path(),
        &crate::grok_desktop::grok_build_desktop_model_catalog_path(),
        &crate::grok_desktop::desktop_state_db_path(),
        crate::grok_desktop::is_desktop_running,
    )
}

pub(crate) fn write_live_byok_at(
    config: &GrokDesktopByokConfig,
    byok_path: &Path,
    run_modes_path: &Path,
    prefs_path: &Path,
    model_catalog_path: &Path,
    db_path: &Path,
    is_running: fn() -> bool,
) -> Result<(), AppError> {
    if is_running() {
        return Err(desktop_running_error());
    }

    let cfg = config.normalized();
    let byok_bytes = serialize_byok_json(&cfg)?;
    atomic_write_private(byok_path, &byok_bytes)?;
    update_run_modes_custom_models(run_modes_path, &cfg.custom_models)?;
    update_prefs_model_toggles(prefs_path, &cfg.custom_models)?;
    if !cfg.custom_models.is_empty() {
        invalidate_model_catalog_cache(model_catalog_path);
    }

    if !db_path.is_file() {
        return Ok(());
    }

    let mut conn = Connection::open(db_path)
        .map_err(|e| AppError::Config(format!("打开 state.vscdb 失败: {e}")))?;
    conn.busy_timeout(Duration::from_secs(3))
        .map_err(|e| AppError::Config(format!("设置 state.vscdb busy_timeout 失败: {e}")))?;

    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| AppError::Config(format!("开启 state.vscdb 事务失败: {e}")))?;

    let existing_app_user: Option<rusqlite::types::Value> = match tx.query_row(
        "SELECT value FROM ItemTable WHERE key = ?1",
        rusqlite::params![APPLICATION_USER_KEY],
        |row| row.get(0),
    ) {
        Ok(val) => Some(val),
        Err(rusqlite::Error::QueryReturnedNoRows) => None,
        Err(e) => {
            if e.to_string().contains("no such table") {
                return Ok(());
            }
            return Err(AppError::Config(format!("读取 applicationUser 失败: {e}")));
        }
    };

    if let Some(text) = existing_app_user.and_then(sqlite_value_to_string) {
        if let Ok(Value::Object(mut app_user)) = serde_json::from_str::<Value>(&text) {
            update_application_user_object(&mut app_user, &cfg);
            let serialized = serde_json::to_string(&Value::Object(app_user))
                .map_err(|e| AppError::Config(format!("序列化 applicationUser 失败: {e}")))?;
            tx.execute(
                "INSERT OR REPLACE INTO ItemTable (key, value) VALUES (?1, ?2)",
                rusqlite::params![APPLICATION_USER_KEY, serialized],
            )
            .map_err(|e| AppError::Config(format!("更新 applicationUser 失败: {e}")))?;
        }
    }

    for slot in ALL_BYOK_SECRET_KEYS {
        let secret_key = format!("secret://cursorAuth/{slot}");
        tx.execute(
            "DELETE FROM ItemTable WHERE key = ?1",
            rusqlite::params![secret_key],
        )
        .map_err(|e| AppError::Config(format!("清理 {secret_key} 失败: {e}")))?;
    }

    for (db_key, slot) in SECRET_KEY_MAPPINGS {
        let val = cfg.key_for_slot(slot);
        if val.is_empty() {
            tx.execute(
                "DELETE FROM ItemTable WHERE key = ?1",
                rusqlite::params![db_key],
            )
            .map_err(|e| AppError::Config(format!("删除 {db_key} 失败: {e}")))?;
        } else {
            tx.execute(
                "INSERT OR REPLACE INTO ItemTable (key, value) VALUES (?1, ?2)",
                rusqlite::params![db_key, val],
            )
            .map_err(|e| AppError::Config(format!("写入 {db_key} 失败: {e}")))?;
        }
    }

    tx.commit()
        .map_err(|e| AppError::Config(format!("提交 BYOK state.vscdb 事务失败: {e}")))?;
    let _ = conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);");
    Ok(())
}

pub(crate) fn disable_all_byok_at(
    byok_path: &Path,
    db_path: &Path,
    is_running: fn() -> bool,
) -> Result<(), AppError> {
    if is_running() {
        return Err(desktop_running_error());
    }

    let mut wrote_from_existing = false;
    if let Ok(raw) = std::fs::read_to_string(byok_path) {
        if let Ok(Value::Object(mut obj)) = serde_json::from_str::<Value>(&raw) {
            if obj.get("sealed").and_then(Value::as_str).is_none() {
                obj.insert("useOpenAIKey".to_string(), json!(false));
                obj.insert("useClaudeKey".to_string(), json!(false));
                obj.insert("useGoogleKey".to_string(), json!(false));
                obj.insert("useAzure".to_string(), json!(false));
                obj.insert("useBedrock".to_string(), json!(false));
                obj.insert("secretsImported".to_string(), json!(true));
                let mut bytes = serde_json::to_vec_pretty(&Value::Object(obj))
                    .map_err(|e| AppError::Config(format!("序列化 byok.json 失败: {e}")))?;
                bytes.push(b'\n');
                atomic_write_private(byok_path, &bytes)?;
                wrote_from_existing = true;
            }
        }
    }
    if !wrote_from_existing {
        let bytes = serialize_byok_json(&GrokDesktopByokConfig::default())?;
        atomic_write_private(byok_path, &bytes)?;
    }

    if !db_path.is_file() {
        return Ok(());
    }

    let mut conn = Connection::open(db_path)
        .map_err(|e| AppError::Config(format!("打开 state.vscdb 失败: {e}")))?;
    conn.busy_timeout(Duration::from_secs(3))
        .map_err(|e| AppError::Config(format!("设置 state.vscdb busy_timeout 失败: {e}")))?;

    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| AppError::Config(format!("开启 state.vscdb 事务失败: {e}")))?;

    let existing_app_user: Option<rusqlite::types::Value> = match tx.query_row(
        "SELECT value FROM ItemTable WHERE key = ?1",
        rusqlite::params![APPLICATION_USER_KEY],
        |row| row.get(0),
    ) {
        Ok(val) => Some(val),
        Err(rusqlite::Error::QueryReturnedNoRows) => None,
        Err(e) => {
            if e.to_string().contains("no such table") {
                return Ok(());
            }
            return Err(AppError::Config(format!("读取 applicationUser 失败: {e}")));
        }
    };

    if let Some(text) = existing_app_user.and_then(sqlite_value_to_string) {
        if let Ok(Value::Object(mut app_user)) = serde_json::from_str::<Value>(&text) {
            disable_application_user_toggles(&mut app_user);
            let serialized = serde_json::to_string(&Value::Object(app_user))
                .map_err(|e| AppError::Config(format!("序列化 applicationUser 失败: {e}")))?;
            tx.execute(
                "INSERT OR REPLACE INTO ItemTable (key, value) VALUES (?1, ?2)",
                rusqlite::params![APPLICATION_USER_KEY, serialized],
            )
            .map_err(|e| AppError::Config(format!("更新 applicationUser 失败: {e}")))?;
        }
    }

    tx.commit()
        .map_err(|e| AppError::Config(format!("提交 BYOK state.vscdb 事务失败: {e}")))?;
    let _ = conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);");
    Ok(())
}

fn byok_matches_live(target: &GrokDesktopByokConfig, live: &GrokDesktopByokLiveState) -> bool {
    if live.sealed || !live.exists {
        return false;
    }
    let a = target;
    let b = &live.config;
    a.open_ai_key == b.open_ai_key
        && a.claude_key == b.claude_key
        && a.google_key == b.google_key
        && a.use_open_ai_key == b.use_open_ai_key
        && a.use_claude_key == b.use_claude_key
        && a.use_google_key == b.use_google_key
        && a.open_ai_base_url == b.open_ai_base_url
        && a.use_azure == b.use_azure
        && a.azure_base_url == b.azure_base_url
        && a.azure_deployment == b.azure_deployment
        && a.azure_api_key == b.azure_api_key
        && a.use_bedrock == b.use_bedrock
        && a.bedrock_region == b.bedrock_region
        && a.bedrock_access_key == b.bedrock_access_key
        && a.bedrock_secret_key == b.bedrock_secret_key
        && a.team_bedrock == b.team_bedrock
        && a.custom_models
            .iter()
            .all(|m| b.custom_models.iter().any(|live_m| live_m == m))
}

pub fn preflight_byok_plan(plan: &ByokWritePlan) -> Result<bool, AppError> {
    preflight_byok_plan_at(
        plan,
        &crate::grok_desktop::grok_build_desktop_byok_path(),
        &crate::grok_desktop::grok_build_desktop_run_modes_path(),
        &crate::grok_desktop::grok_build_desktop_prefs_path(),
        &crate::grok_desktop::desktop_state_db_path(),
        crate::grok_desktop::is_desktop_running,
    )
}

pub(crate) fn preflight_byok_plan_at(
    plan: &ByokWritePlan,
    byok_path: &Path,
    run_modes_path: &Path,
    prefs_path: &Path,
    db_path: &Path,
    is_running: fn() -> bool,
) -> Result<bool, AppError> {
    let running = is_running();
    let live = read_live_byok_at(byok_path, run_modes_path, db_path, running)?;
    let needs_write = match plan {
        ByokWritePlan::DisableAll => live.sealed || live.config.any_enabled(),
        ByokWritePlan::Apply(target) => {
            let normalized = target.normalized();
            !byok_matches_live(&normalized, &live)
                || !prefs_models_enabled(prefs_path, &normalized.custom_models)
        }
    };
    if !needs_write {
        return Ok(false);
    }
    if running {
        return Err(desktop_running_error());
    }
    Ok(true)
}

pub fn apply_byok_plan(plan: &ByokWritePlan) -> Result<(), AppError> {
    apply_byok_plan_at(
        plan,
        &crate::grok_desktop::grok_build_desktop_byok_path(),
        &crate::grok_desktop::grok_build_desktop_run_modes_path(),
        &crate::grok_desktop::grok_build_desktop_prefs_path(),
        &crate::grok_desktop::grok_build_desktop_model_catalog_path(),
        &crate::grok_desktop::desktop_state_db_path(),
        crate::grok_desktop::is_desktop_running,
    )
}

pub(crate) fn apply_byok_plan_at(
    plan: &ByokWritePlan,
    byok_path: &Path,
    run_modes_path: &Path,
    prefs_path: &Path,
    model_catalog_path: &Path,
    db_path: &Path,
    is_running: fn() -> bool,
) -> Result<(), AppError> {
    if !preflight_byok_plan_at(
        plan,
        byok_path,
        run_modes_path,
        prefs_path,
        db_path,
        is_running,
    )? {
        return Ok(());
    }
    match plan {
        ByokWritePlan::DisableAll => disable_all_byok_at(byok_path, db_path, is_running),
        ByokWritePlan::Apply(cfg) => write_live_byok_at(
            cfg,
            byok_path,
            run_modes_path,
            prefs_path,
            model_catalog_path,
            db_path,
            is_running,
        ),
    }
}

fn url_host(raw: &str) -> &str {
    let trimmed = raw.trim();
    let after_scheme = trimmed.split("://").nth(1).unwrap_or(trimmed);
    let authority = after_scheme.split(['/', '?', '#']).next().unwrap_or("");
    authority.split(':').next().unwrap_or("")
}

fn is_official_anthropic_url(base_url: &str) -> bool {
    url_host(base_url).eq_ignore_ascii_case("api.anthropic.com")
}

fn is_official_google_url(base_url: &str) -> bool {
    url_host(base_url).eq_ignore_ascii_case("generativelanguage.googleapis.com")
}

/// 若供应商卡片开启了 Desktop BYOK 同步，解析出写入计划（应用 BYOK 或仅关闭官方卡的 BYOK 开关）。
pub fn byok_plan_from_provider(provider: &Provider) -> Option<ByokWritePlan> {
    let meta = provider.meta.as_ref()?;
    if meta.grok_desktop_byok_sync != Some(true) {
        return None;
    }
    if provider.has_official_category() {
        return Some(ByokWritePlan::DisableAll);
    }
    if let Some(explicit) = meta.grok_desktop_byok.as_ref() {
        return Some(ByokWritePlan::Apply(Box::new(explicit.normalized())));
    }
    let config_toml = provider
        .settings_config
        .get("config")
        .and_then(Value::as_str)?;
    let model_cfg = crate::grok_config::extract_model_config(config_toml)?;
    let (base_url, api_key) = crate::grok_config::extract_credentials(config_toml)?;
    let model_lower = model_cfg.model.to_ascii_lowercase();
    let api_format = meta.api_format.as_deref();

    let cfg = if model_lower.starts_with("claude-") || api_format == Some("anthropic") {
        GrokDesktopByokConfig {
            claude_key: api_key,
            use_claude_key: true,
            open_ai_base_url: (!is_official_anthropic_url(&base_url)).then_some(base_url),
            custom_models: vec![model_cfg.model],
            ..Default::default()
        }
    } else if model_lower.starts_with("gemini-") && model_lower != "gemini-1.5-preview" {
        GrokDesktopByokConfig {
            google_key: api_key,
            use_google_key: true,
            open_ai_base_url: (!is_official_google_url(&base_url)).then_some(base_url),
            custom_models: vec![model_cfg.model],
            ..Default::default()
        }
    } else {
        GrokDesktopByokConfig {
            open_ai_key: api_key,
            use_open_ai_key: true,
            open_ai_base_url: Some(base_url),
            custom_models: vec![model_cfg.model],
            ..Default::default()
        }
    };
    Some(ByokWritePlan::Apply(Box::new(cfg.normalized())))
}

/// 若供应商卡片开启了 Desktop BYOK 同步，解析出应写入 Desktop 的 BYOK 配置。
pub fn byok_from_provider(provider: &Provider) -> Option<GrokDesktopByokConfig> {
    match byok_plan_from_provider(provider)? {
        ByokWritePlan::Apply(cfg) => Some(*cfg),
        ByokWritePlan::DisableAll => Some(GrokDesktopByokConfig::default()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn create_test_db(path: &Path, entries: &[(&str, &str)]) {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        let conn = Connection::open(path).unwrap();
        conn.execute(
            "CREATE TABLE IF NOT EXISTS ItemTable (key TEXT UNIQUE ON CONFLICT REPLACE, value BLOB)",
            [],
        )
        .unwrap();
        for (k, v) in entries {
            conn.execute(
                "INSERT OR REPLACE INTO ItemTable (key, value) VALUES (?1, ?2)",
                rusqlite::params![k, v],
            )
            .unwrap();
        }
    }

    fn read_db_key(path: &Path, key: &str) -> Option<String> {
        let conn = Connection::open(path).unwrap();
        conn.query_row(
            "SELECT value FROM ItemTable WHERE key = ?1",
            rusqlite::params![key],
            |row| row.get::<_, rusqlite::types::Value>(0),
        )
        .ok()
        .and_then(sqlite_value_to_string)
    }

    fn not_running() -> bool {
        false
    }

    fn is_running() -> bool {
        true
    }

    #[test]
    fn writes_byok_json_and_updates_state_vscdb_preserving_unrelated_fields() {
        let dir = tempfile::tempdir().unwrap();
        let byok_path = dir.path().join("build-desktop/byok.json");
        let model_catalog_path = dir.path().join("build-desktop/model-catalog.json");
        let run_modes_path = dir.path().join("Cursor/molten/run-modes.json");
        let prefs_path = dir.path().join("Cursor/molten/prefs.json");
        let db_path = dir.path().join("Cursor/User/globalStorage/state.vscdb");

        let app_user_initial = json!({
            "useOpenAIKey": false,
            "openAIBaseUrl": null,
            "customKeepMe": { "hello": "world" },
            "aiSettings": {
                "userAddedModels": ["existing-model"],
                "modelOverrideEnabled": ["existing-model"]
            }
        })
        .to_string();
        create_test_db(
            &db_path,
            &[
                (APPLICATION_USER_KEY, &app_user_initial),
                ("secret://cursorAuth/openAIKey", "old-encrypted-blob"),
                ("secret://cursorAuth/azureApiKey", "old-azure-blob"),
                ("secret://cursorAuth/bedrockAccessKey", "old-bedrock-blob"),
            ],
        );
        std::fs::create_dir_all(run_modes_path.parent().unwrap()).unwrap();
        std::fs::write(
            &run_modes_path,
            json!({
                "mode": "ask_every_time",
                "userAddedModels": ["run-mode-model"],
                "importPending": ["userAddedModels", "otherSetting"],
                "glassSeen": {
                    "userAddedModels": ["run-mode-model"]
                }
            })
            .to_string(),
        )
        .unwrap();
        std::fs::write(
            &prefs_path,
            json!({
                "keepFlag": true,
                "modelToggles": {
                    "grok-4.5": false
                }
            })
            .to_string(),
        )
        .unwrap();
        std::fs::create_dir_all(model_catalog_path.parent().unwrap()).unwrap();
        std::fs::write(&model_catalog_path, r#"{"accounts":{}}"#).unwrap();

        let cfg = GrokDesktopByokConfig {
            open_ai_key: "sk-openai-test".to_string(),
            claude_key: "sk-ant-test".to_string(),
            use_open_ai_key: true,
            use_claude_key: true,
            open_ai_base_url: Some("https://relay.example.com/v1".to_string()),
            custom_models: vec!["grok-4.7".to_string(), "existing-model".to_string()],
            ..Default::default()
        };

        write_live_byok_at(
            &cfg,
            &byok_path,
            &run_modes_path,
            &prefs_path,
            &model_catalog_path,
            &db_path,
            not_running,
        )
        .unwrap();

        assert!(!model_catalog_path.exists());
        let raw_byok = std::fs::read_to_string(&byok_path).unwrap();
        let byok_json: Value = serde_json::from_str(&raw_byok).unwrap();
        assert_eq!(byok_json["openAIKey"], "sk-openai-test");
        assert_eq!(byok_json["useOpenAIKey"], true);
        assert_eq!(byok_json["openAIBaseUrl"], "https://relay.example.com/v1");
        assert_eq!(byok_json["claudeKey"], "sk-ant-test");
        assert_eq!(byok_json["useClaudeKey"], true);
        assert_eq!(byok_json["secretsImported"], true);
        assert!(byok_json.get("customModels").is_none());

        assert_eq!(read_db_key(&db_path, "secret://cursorAuth/openAIKey"), None);
        assert_eq!(
            read_db_key(&db_path, "secret://cursorAuth/azureApiKey"),
            None
        );
        assert_eq!(
            read_db_key(&db_path, "secret://cursorAuth/bedrockAccessKey"),
            None
        );
        assert_eq!(
            read_db_key(&db_path, "cursorAuth/openAIKey").as_deref(),
            Some("sk-openai-test")
        );
        assert_eq!(
            read_db_key(&db_path, "cursorAuth/claudeKey").as_deref(),
            Some("sk-ant-test")
        );

        let updated_user: Value =
            serde_json::from_str(&read_db_key(&db_path, APPLICATION_USER_KEY).unwrap()).unwrap();
        assert_eq!(updated_user["customKeepMe"]["hello"], "world");
        assert_eq!(updated_user["useOpenAIKey"], true);
        assert_eq!(
            updated_user["openAIBaseUrl"],
            "https://relay.example.com/v1"
        );
        assert_eq!(updated_user["useClaudeKey"], true);
        assert_eq!(
            updated_user["aiSettings"]["userAddedModels"],
            json!(["existing-model", "grok-4.7"])
        );

        let run_modes: Value =
            serde_json::from_str(&std::fs::read_to_string(&run_modes_path).unwrap()).unwrap();
        assert_eq!(run_modes["mode"], "ask_every_time");
        assert_eq!(
            run_modes["userAddedModels"],
            json!(["run-mode-model", "grok-4.7", "existing-model"])
        );
        assert_eq!(run_modes["importPending"], json!(["otherSetting"]));
        assert_eq!(
            run_modes["glassSeen"]["userAddedModels"],
            json!(["run-mode-model", "grok-4.7", "existing-model"])
        );

        let prefs: Value =
            serde_json::from_str(&std::fs::read_to_string(&prefs_path).unwrap()).unwrap();
        assert_eq!(prefs["keepFlag"], true);
        assert_eq!(prefs["modelToggles"]["grok-4.5"], false);
        assert_eq!(prefs["modelToggles"]["grok-4.7"], true);
        assert_eq!(prefs["modelToggles"]["existing-model"], true);

        let live = read_live_byok_at(&byok_path, &run_modes_path, &db_path, false).unwrap();
        assert!(!live.sealed);
        assert!(live.exists);
        assert_eq!(live.config.open_ai_key, "sk-openai-test");
        assert_eq!(
            live.config.custom_models,
            vec!["existing-model", "grok-4.7", "run-mode-model"]
        );

        // If a new model toggle is missing from prefs.json, preflight requires write even if byok/run-modes match
        std::fs::write(
            &prefs_path,
            json!({
                "keepFlag": true,
                "modelToggles": {
                    "grok-4.5": false
                }
            })
            .to_string(),
        )
        .unwrap();
        assert!(preflight_byok_plan_at(
            &ByokWritePlan::Apply(Box::new(cfg.clone())),
            &byok_path,
            &run_modes_path,
            &prefs_path,
            &db_path,
            not_running,
        )
        .unwrap());
        apply_byok_plan_at(
            &ByokWritePlan::Apply(Box::new(cfg.clone())),
            &byok_path,
            &run_modes_path,
            &prefs_path,
            &model_catalog_path,
            &db_path,
            not_running,
        )
        .unwrap();
        assert!(!preflight_byok_plan_at(
            &ByokWritePlan::Apply(Box::new(cfg)),
            &byok_path,
            &run_modes_path,
            &prefs_path,
            &db_path,
            is_running,
        )
        .unwrap());
    }

    #[test]
    fn detects_sealed_byok_file_and_hydrates_flags_from_state_db() {
        let dir = tempfile::tempdir().unwrap();
        let byok_path = dir.path().join("build-desktop/byok.json");
        let run_modes_path = dir.path().join("Cursor/molten/run-modes.json");
        let db_path = dir.path().join("Cursor/User/globalStorage/state.vscdb");
        std::fs::create_dir_all(byok_path.parent().unwrap()).unwrap();
        std::fs::write(&byok_path, r#"{"sealed":"base64-ciphertext"}"#).unwrap();
        create_test_db(
            &db_path,
            &[(
                APPLICATION_USER_KEY,
                r#"{"useOpenAIKey":true,"openAIBaseUrl":"https://api.example/v1","aiSettings":{"userAddedModels":["m1"]}}"#,
            )],
        );

        let live = read_live_byok_at(&byok_path, &run_modes_path, &db_path, false).unwrap();
        assert!(live.sealed);
        assert!(live.exists);
        assert!(live.config.use_open_ai_key);
        assert_eq!(
            live.config.open_ai_base_url.as_deref(),
            Some("https://api.example/v1")
        );
        assert_eq!(live.config.custom_models, vec!["m1"]);
    }

    #[test]
    fn blocks_write_when_desktop_is_running() {
        let dir = tempfile::tempdir().unwrap();
        let byok_path = dir.path().join("build-desktop/byok.json");
        let run_modes_path = dir.path().join("Cursor/molten/run-modes.json");
        let prefs_path = dir.path().join("Cursor/molten/prefs.json");
        let model_catalog_path = dir.path().join("build-desktop/model-catalog.json");
        let db_path = dir.path().join("Cursor/User/globalStorage/state.vscdb");
        create_test_db(&db_path, &[(APPLICATION_USER_KEY, "{}")]);

        let err = write_live_byok_at(
            &GrokDesktopByokConfig::default(),
            &byok_path,
            &run_modes_path,
            &prefs_path,
            &model_catalog_path,
            &db_path,
            is_running,
        )
        .unwrap_err();
        assert!(err.to_string().contains("关闭") || err.to_string().contains("close"));
        assert!(!byok_path.exists());
    }

    #[test]
    fn derives_byok_from_provider_modes_and_model_prefixes() {
        let make_custom = |model: &str, base_url: &str, api_format: Option<&str>| {
            let mut custom = Provider::with_id(
                "p1".into(),
                "Relay".into(),
                json!({
                    "config": format!(
                        "[models]\ndefault = \"{model}\"\n\n[model.\"{model}\"]\nmodel = \"{model}\"\nbase_url = \"{base_url}\"\nname = \"Relay\"\napi_key = \"sk-relay\"\napi_backend = \"responses\"\ncontext_window = 500000\n"
                    )
                }),
                None,
            );
            custom.category = Some("custom".into());
            let meta = custom.meta.get_or_insert_with(Default::default);
            meta.grok_desktop_byok_sync = Some(true);
            meta.api_format = api_format.map(str::to_string);
            custom
        };

        // Claude model routes to claudeKey + relay openAIBaseUrl
        let claude_relay = make_custom("claude-sonnet-4-6", "https://relay.test/v1", None);
        let mapped_claude = byok_from_provider(&claude_relay).unwrap();
        assert!(mapped_claude.use_claude_key);
        assert!(!mapped_claude.use_open_ai_key);
        assert_eq!(mapped_claude.claude_key, "sk-relay");
        assert_eq!(
            mapped_claude.open_ai_base_url.as_deref(),
            Some("https://relay.test/v1")
        );

        // Official Anthropic base URL leaves openAIBaseUrl None
        let claude_official_url = make_custom(
            "claude-sonnet-4-6",
            "https://api.anthropic.com",
            Some("anthropic"),
        );
        let mapped_claude_off = byok_from_provider(&claude_official_url).unwrap();
        assert!(mapped_claude_off.use_claude_key);
        assert_eq!(mapped_claude_off.open_ai_base_url, None);

        // Gemini model routes to googleKey (except gemini-1.5-preview)
        let gemini_relay = make_custom(
            "gemini-2.5-pro",
            "https://generativelanguage.googleapis.com/v1beta",
            None,
        );
        let mapped_gemini = byok_from_provider(&gemini_relay).unwrap();
        assert!(mapped_gemini.use_google_key);
        assert_eq!(mapped_gemini.google_key, "sk-relay");
        assert_eq!(mapped_gemini.open_ai_base_url, None);

        let gemini_legacy = make_custom("gemini-1.5-preview", "https://relay.test/v1", None);
        let mapped_legacy = byok_from_provider(&gemini_legacy).unwrap();
        assert!(mapped_legacy.use_open_ai_key);
        assert!(!mapped_legacy.use_google_key);

        // Standard Grok model routes to openAIKey
        let grok_relay = make_custom("grok-4.7", "https://relay.test/v1", None);
        let mapped_grok = byok_from_provider(&grok_relay).unwrap();
        assert!(mapped_grok.use_open_ai_key);
        assert_eq!(mapped_grok.open_ai_key, "sk-relay");
        assert_eq!(
            mapped_grok.open_ai_base_url.as_deref(),
            Some("https://relay.test/v1")
        );

        // Official card resolves to DisableAll plan
        let mut official = Provider::with_id(
            "grokbuild-official".into(),
            "Grok Official".into(),
            json!({ "config": "" }),
            None,
        );
        official.category = Some("official".into());
        official
            .meta
            .get_or_insert_with(Default::default)
            .grok_desktop_byok_sync = Some(true);
        assert_eq!(
            byok_plan_from_provider(&official),
            Some(ByokWritePlan::DisableAll)
        );
    }

    #[test]
    fn disable_all_preserves_plaintext_keys_and_skips_preflight_when_already_disabled() {
        let dir = tempfile::tempdir().unwrap();
        let byok_path = dir.path().join("build-desktop/byok.json");
        let model_catalog_path = dir.path().join("build-desktop/model-catalog.json");
        let run_modes_path = dir.path().join("Cursor/molten/run-modes.json");
        let prefs_path = dir.path().join("Cursor/molten/prefs.json");
        let db_path = dir.path().join("Cursor/User/globalStorage/state.vscdb");

        create_test_db(
            &db_path,
            &[
                (
                    APPLICATION_USER_KEY,
                    r#"{"useOpenAIKey":true,"useClaudeKey":true,"azureState":{"useAzure":true},"bedrockState":{"useBedrock":true}}"#,
                ),
                ("cursorAuth/openAIKey", "sk-keep-me"),
                ("secret://cursorAuth/claudeKey", "enc-keep-me"),
            ],
        );

        let cfg = GrokDesktopByokConfig {
            open_ai_key: "sk-keep-me".to_string(),
            claude_key: "sk-ant-keep".to_string(),
            use_open_ai_key: true,
            use_claude_key: true,
            open_ai_base_url: Some("https://relay.test/v1".to_string()),
            ..Default::default()
        };
        write_live_byok_at(
            &cfg,
            &byok_path,
            &run_modes_path,
            &prefs_path,
            &model_catalog_path,
            &db_path,
            not_running,
        )
        .unwrap();

        // While enabled, DisableAll preflight fails if Desktop is running
        assert!(preflight_byok_plan_at(
            &ByokWritePlan::DisableAll,
            &byok_path,
            &run_modes_path,
            &prefs_path,
            &db_path,
            is_running,
        )
        .is_err());

        // Apply DisableAll when stopped: turns off switches without erasing plaintext keys or baseUrl
        apply_byok_plan_at(
            &ByokWritePlan::DisableAll,
            &byok_path,
            &run_modes_path,
            &prefs_path,
            &model_catalog_path,
            &db_path,
            not_running,
        )
        .unwrap();

        let live = read_live_byok_at(&byok_path, &run_modes_path, &db_path, false).unwrap();
        assert!(!live.config.any_enabled());
        assert_eq!(live.config.open_ai_key, "sk-keep-me");
        assert_eq!(live.config.claude_key, "sk-ant-keep");
        assert_eq!(
            live.config.open_ai_base_url.as_deref(),
            Some("https://relay.test/v1")
        );
        assert_eq!(
            read_db_key(&db_path, "cursorAuth/openAIKey").as_deref(),
            Some("sk-keep-me")
        );

        // Once already disabled, preflight returns Ok(false) even when Desktop is running
        assert!(!preflight_byok_plan_at(
            &ByokWritePlan::DisableAll,
            &byok_path,
            &run_modes_path,
            &prefs_path,
            &db_path,
            is_running,
        )
        .unwrap());
    }
}
