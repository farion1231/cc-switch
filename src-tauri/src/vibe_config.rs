//! Vibe（Mistral Vibe CLI）的原生配置：`$VIBE_HOME/config.toml` 和 `$VIBE_HOME/.env`。
//!
//! 官方卡是 Vibe 内置的 `mistral` 供应商：端点、Key、原生登录全归 Vibe 自己管，CC Switch
//! 只把 `active_model` 指过去。自定义卡写成一组 `[[providers]]` 条目加它自己的
//! `[[models]]` 条目，Key 只写进这张卡自己的 `.env` 变量：
//!
//! ```toml
//! active_model = "relay-fast"
//!
//! [[providers]]
//! name = "relay"
//! api_base = "https://relay.example/v1"
//! api_style = "openai"
//! backend = "generic"
//! api_key_env_var = "VIBE_RELAY_API_KEY"
//!
//! [[models]]
//! name = "gpt-5.5"
//! provider = "relay"
//! alias = "relay-fast"
//! ```
//!
//! 写的时候以现有文件为底（`toml_edit`）：注释、别的供应商、同一供应商下手写的模型、
//! 已有条目上我们不管的稀疏覆盖（`temperature`、`auto_compact_threshold` 这类键）都
//! 原样留着，只改自己点名的键。`[[models]]` 和 `[models.<别名>]` 两种写法都认，往哪种
//! 写取决于文件里已经是哪种；文件里没有时用 `[[models]]`。
//!
//! 几条硬规矩：
//!
//! - 读操作（[`live_state`]）不建目录、不建文件；文件坏了就报错，原样留着。
//! - 别名被别的供应商占着时不抢：整次操作失败，一个字节都不写。
//! - [`MISTRAL_API_KEY`] 是 Vibe 原生登录的变量，永不写入、永不删除。
//! - 移除当前默认时回到内置的 [`NATIVE_DEFAULT_MODEL`]，不留悬空别名。
//! - `.env`、`config.toml` 和数据库回调要么全成、要么全退：[`apply`] 记下写前内容，
//!   回调失败就恢复。

use crate::config::{atomic_write, atomic_write_private, get_home_dir, resolve_symlink_target};
use crate::error::AppError;
use crate::live::patch::dotenv::DotenvPatch;
use crate::live::patch::LivePatch;
use serde::Serialize;
use serde_json::{json, Map, Value};
use std::fs;
use std::path::{Path, PathBuf};
use toml_edit::{ArrayOfTables, DocumentMut, Item, Table, TableLike, Value as TomlValue};

/// 官方卡：Vibe 内置的 Mistral 供应商。
pub(crate) const OFFICIAL_PROVIDER_ID: &str = "mistral";

/// Vibe 内置的 Mistral 模型别名。官方卡的默认模型，也是移除自定义供应商后的安全回退。
pub(crate) const NATIVE_DEFAULT_MODEL: &str = "mistral-medium-3.5";

/// Mistral 自己的 Key 变量，由 Vibe 的原生登录维护，CC Switch 从不碰它。
const MISTRAL_API_KEY: &str = "MISTRAL_API_KEY";

/// Vibe 的配置目录：设置里指定的目录，没设就是 `$VIBE_HOME`，再没有就是家目录下的
/// `.vibe`。
///
/// 设了 `CC_SWITCH_TEST_HOME` 时一律是 `<test home>/.vibe`：测试不能读写开发机上真实的
/// `$VIBE_HOME` 和设置里的自定义目录，否则隔离的临时目录会被真实的供应商配置带偏。
pub(crate) fn config_dir() -> PathBuf {
    if crate::config::test_home_override().is_none() {
        if let Some(custom) = crate::settings::get_override_dir(&crate::app_config::AppType::Vibe) {
            return custom;
        }
        if let Some(dir) = std::env::var_os("VIBE_HOME").and_then(explicit_dir) {
            return dir;
        }
    }
    get_home_dir().join(".vibe")
}

fn explicit_dir(raw: std::ffi::OsString) -> Option<PathBuf> {
    if raw.is_empty() {
        return None;
    }
    let path = PathBuf::from(raw);
    let expanded = match path.strip_prefix("~") {
        Ok(relative) => get_home_dir().join(relative),
        Err(_) => path,
    };
    // The CLI resolves VIBE_HOME before changing to the session's working directory.
    std::path::absolute(expanded).ok()
}

fn config_path() -> PathBuf {
    config_dir().join("config.toml")
}

fn env_path() -> PathBuf {
    config_dir().join(".env")
}

/// Vibe Desktop can briefly lock the file. Never retry a database callback.
pub(crate) fn retry_windows_file_lock<T>(
    mut op: impl FnMut() -> Result<T, AppError>,
) -> Result<T, AppError> {
    #[cfg(windows)]
    for delay in [10, 20, 40, 80] {
        match op() {
            Err(AppError::Io { source, .. } | AppError::IoContext { source, .. })
                if matches!(source.raw_os_error(), Some(32 | 33)) =>
            {
                std::thread::sleep(std::time::Duration::from_millis(delay));
            }
            result => return result,
        }
    }
    op()
}

pub(crate) fn read_bytes(path: &Path) -> Result<Option<Vec<u8>>, AppError> {
    retry_windows_file_lock(|| read_optional_bytes_once(path))
}

fn read_optional_bytes_once(path: &Path) -> Result<Option<Vec<u8>>, AppError> {
    match fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(AppError::io(path, error)),
    }
}

/// 一次写盘要写的文件，带上写前内容：回滚靠它。
struct Write {
    path: PathBuf,
    before: Option<Vec<u8>>,
    after: Vec<u8>,
    private: bool,
}

impl Write {
    fn write(&self) -> Result<(), AppError> {
        retry_windows_file_lock(|| {
            if read_optional_bytes_once(&self.path)? != self.before {
                return Err(AppError::Config(format!(
                    "{} changed during the Vibe update. Retry the operation.",
                    self.path.display()
                )));
            }
            if self.private {
                atomic_write_private(&self.path, &self.after)
            } else {
                atomic_write(&self.path, &self.after)
            }
        })
    }

    /// 写前没有这个文件就删掉我们建的那份，有就写回原内容。
    fn restore(&self) {
        if let Err(error) = self.try_restore() {
            log::error!(
                "回滚 Vibe 配置文件 {} 失败，文件可能停在中间状态: {error}",
                self.path.display()
            );
        }
    }

    fn try_restore(&self) -> Result<(), AppError> {
        retry_windows_file_lock(|| {
            if read_optional_bytes_once(&self.path)?.as_deref() != Some(self.after.as_slice()) {
                log::warn!("Vibe file changed during rollback: {}", self.path.display());
                return Ok(());
            }
            match &self.before {
                Some(bytes) if self.private => atomic_write_private(&self.path, bytes),
                Some(bytes) => atomic_write(&self.path, bytes),
                None => match fs::remove_file(resolve_symlink_target(&self.path)) {
                    Ok(()) => Ok(()),
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
                    Err(error) => Err(AppError::io(&self.path, error)),
                },
            }
        })
    }
}

/// 一次操作能看的 live 状态。
///
/// `providerIds` 里内置的 `mistral` 永远算「已添加」（Vibe 自带，不需要写进文件）；
/// `activeModel` 是 `config.toml` 里的 `active_model`（没有就是空串，表示跟随 Vibe 自己
/// 的默认）；`activeProviderId` 是这个别名背后的供应商，指向 Vibe 内置模型别名时归官方卡。
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct LiveState {
    provider_ids: Vec<String>,
    active_model: String,
    pub(crate) active_provider_id: Option<String>,
}

impl LiveState {
    pub(crate) fn contains(&self, id: &str) -> bool {
        self.provider_ids.iter().any(|item| item == id)
    }
}

pub(crate) fn read_live_state() -> Result<LiveState, AppError> {
    let doc = read_config()?.unwrap_or_default();
    let mut provider_ids = vec![OFFICIAL_PROVIDER_ID.to_owned()];
    for name in provider_names(&doc)? {
        if !provider_ids.contains(&name) {
            provider_ids.push(name);
        }
    }
    let active_model = active_model_of(&doc);
    Ok(LiveState {
        active_provider_id: active_provider_of(&doc, &active_model)?,
        active_model,
        provider_ids,
    })
}

pub(crate) fn live_state() -> Result<Value, AppError> {
    Ok(json!(read_live_state()?))
}

/// 校验一张卡能不能落进 Vibe 的配置。只做不碰文件的结构校验，别名和别的卡冲突要到
/// [`apply`] 里看文件才知道。
pub(crate) fn validate(id: &str, settings: &Value) -> Result<(), AppError> {
    Card::from_settings(id, settings).map(|_| ())
}

/// 要做的操作。`Add` 只把卡写进 live 配置，`SetDefault` 再把它设成当前默认。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Operation {
    Add,
    SetDefault,
    Remove,
}

static CONFIG_WRITE_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

pub(crate) fn config_write_guard() -> Result<std::sync::MutexGuard<'static, ()>, AppError> {
    CONFIG_WRITE_LOCK
        .lock()
        .map_err(|_| AppError::Config("Vibe configuration write lock poisoned".into()))
}

/// 把一张卡落到 `config.toml` 和 `.env`，再跑数据库回调。
///
/// 三件事要么全成、要么全退：两个文件都记下写前内容，任何一步失败（包括 `commit`）就
/// 按相反顺序恢复。坏 TOML、别名冲突、形状不对都在写盘之前失败，所以那时一个字节都
/// 还没动。
pub(crate) fn apply(
    id: &str,
    settings: &Value,
    previous: Option<&Value>,
    operation: Operation,
    commit: impl FnOnce() -> Result<(), AppError>,
) -> Result<(), AppError> {
    let _guard = config_write_guard()?;
    let card = Card::from_settings(id, settings)?;
    // 旧设置坏了不该挡住这次操作：清理是尽力而为，解析不了就当没有上一次。
    let previous = previous.and_then(|value| match Card::from_settings(id, value) {
        Ok(card) => Some(card),
        Err(error) => {
            log::warn!("Vibe 供应商 '{id}' 的旧设置解析不了，跳过清理: {error}");
            None
        }
    });

    let config = config_path();
    let env = env_path();
    let before_config = read_bytes(&config)?;
    let (after_config, update_credentials) = plan_config(
        before_config.as_deref(),
        &card,
        previous.as_ref(),
        operation,
    )?;
    let (before_env, after_env) = if update_credentials {
        let before = read_bytes(&env)?;
        let after = plan_env(
            before.as_deref(),
            &card,
            previous.as_ref(),
            operation,
            &after_config,
        )?;
        (before, after)
    } else {
        (None, None)
    };

    let mut writes = Vec::new();
    // 文件不存在时，算出来还是空的就别建它（官方卡的 Add 什么都不写）。
    let config_changed = match &before_config {
        Some(bytes) => bytes != after_config.as_bytes(),
        None => !after_config.is_empty(),
    };
    if config_changed {
        writes.push(Write {
            path: config,
            before: before_config,
            after: after_config.into_bytes(),
            private: false,
        });
    }
    if let Some(bytes) = after_env {
        writes.push(Write {
            path: env,
            before: before_env,
            after: bytes,
            private: true,
        });
    }

    commit_writes(&writes, commit)
}

/// MCP and providers share the same lock, revision check and rollback semantics.
pub(crate) fn edit_config<T>(
    path: &Path,
    edit: impl FnOnce(&str) -> Result<String, AppError>,
    commit: impl FnOnce() -> Result<T, AppError>,
) -> Result<T, AppError> {
    let _guard = config_write_guard()?;
    let before = read_bytes(path)?;
    let old = std::str::from_utf8(before.as_deref().unwrap_or_default())
        .map_err(|_| AppError::Config("Vibe config.toml must be UTF-8".into()))?;
    let new = edit(old)?;
    if new == old {
        return commit();
    }
    let write = Write {
        path: path.into(),
        before,
        after: new.into_bytes(),
        private: true,
    };
    commit_writes(&[write], commit)
}

fn commit_writes<T>(
    writes: &[Write],
    commit: impl FnOnce() -> Result<T, AppError>,
) -> Result<T, AppError> {
    let mut written = 0;
    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        for write in writes {
            write.write()?;
            written += 1;
        }
        commit()
    }));
    let rollback = || {
        for write in writes[..written].iter().rev() {
            write.restore();
        }
        Ok(())
    };
    let result = crate::sync_utils::resume_after_rollback(outcome, rollback);
    if result.is_err() {
        rollback()?;
    }
    result
}

/// 这张卡实际要用的模型别名：Vibe 启动和切默认都用它。
pub(crate) fn launch_model(id: &str, settings: &Value) -> Result<String, AppError> {
    let card = Card::from_settings(id, settings)?;
    let alias = card.default_alias.ok_or_else(|| {
        AppError::localized(
            "vibe.validation.missing_default_model",
            "Vibe 供应商没有可用的模型别名",
            "Vibe provider has no usable model alias",
        )
    })?;
    let doc = read_config()?.unwrap_or_default();
    let owner = active_provider_of(&doc, &alias)?;
    if owner.as_deref() != Some(id)
        || (!card.official && !provider_names(&doc)?.iter().any(|name| name == id))
    {
        return Err(AppError::Config(format!(
            "Vibe model {alias} is not configured for provider {id}"
        )));
    }
    Ok(alias)
}

/// 读 `config.toml`；没有文件就是 `None`（读操作因此不会建文件）。
pub(crate) fn read_config() -> Result<Option<DocumentMut>, AppError> {
    // Readers must see the completed update, including a possible database rollback.
    // Callers already holding this guard use read_bytes directly.
    let _guard = config_write_guard()?;
    let path = config_path();
    let Some(bytes) = read_bytes(&path)? else {
        return Ok(None);
    };
    crate::live::patch::toml::parse(&path, Some(&bytes))
        .map(Some)
        .map_err(AppError::from)
}

fn active_model_of(doc: &DocumentMut) -> String {
    doc.as_table()
        .get("active_model")
        .and_then(Item::as_value)
        .and_then(TomlValue::as_str)
        .unwrap_or_default()
        .trim()
        .to_string()
}

fn active_provider_of(doc: &DocumentMut, active_model: &str) -> Result<Option<String>, AppError> {
    if active_model.is_empty() {
        return Ok(None);
    }
    for model in models_in(doc)? {
        if model.alias.as_deref() == Some(active_model) {
            return Ok(Some(
                model
                    .provider
                    .unwrap_or_else(|| OFFICIAL_PROVIDER_ID.to_string()),
            ));
        }
    }
    // 没有对应条目：手改成了 Vibe 内置的 Mistral 模型别名（`mistral-medium-3.5`、
    // `mistral-large-4` 这类），归内置的官方卡。
    Ok(Some(OFFICIAL_PROVIDER_ID.to_string()))
}

/// 文件里已有的模型条目，`[[models]]` 和 `[models.<别名>]` 两种写法都算。
struct ExistingModel {
    name: Option<String>,
    /// 别名；`[models.<别名>]` 的键就是别名，条目里再写一个以条目里的为准。
    alias: Option<String>,
    provider: Option<String>,
}

fn models_in(doc: &DocumentMut) -> Result<Vec<ExistingModel>, AppError> {
    let Some(item) = doc.as_table().get("models") else {
        return Ok(Vec::new());
    };
    if let Some(array) = item.as_array() {
        return array
            .iter()
            .map(|value| {
                value
                    .as_inline_table()
                    .map(|row| model_of(row, None))
                    .ok_or_else(|| shape_error("models"))
            })
            .collect();
    }
    if let Item::ArrayOfTables(array) = item {
        return Ok(array.iter().map(|table| model_of(table, None)).collect());
    }
    match item.as_table_like() {
        Some(models) => Ok(model_entries(models)),
        None => Err(shape_error("models")),
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct ConfiguredModelInfo {
    pub name: Option<String>,
    pub provider: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct UsageConfigSnapshot {
    /// Non-ambiguous alias -> upstream model name and explicit provider id.
    pub models: std::collections::BTreeMap<String, ConfiguredModelInfo>,
    /// Normalized provider api_base -> custom provider id.
    pub provider_endpoints: std::collections::BTreeMap<String, String>,
}

/// Normalize a Vibe provider `api_base` URL for endpoint matching:
/// trim whitespace, lowercase `scheme://host`, and strip trailing `/`.
pub(crate) fn normalize_api_base(raw: &str) -> Option<String> {
    let trimmed = raw.trim().trim_end_matches('/');
    if trimmed.is_empty() {
        return None;
    }
    if let Some((scheme, rest)) = trimmed.split_once("://") {
        let (host, path) = rest.split_once('/').unwrap_or((rest, ""));
        let mut normalized = format!(
            "{}://{}",
            scheme.to_ascii_lowercase(),
            host.to_ascii_lowercase()
        );
        if !path.is_empty() {
            normalized.push('/');
            normalized.push_str(path);
        }
        Some(normalized)
    } else {
        Some(trimmed.to_ascii_lowercase())
    }
}

/// Read-only snapshot of configured model aliases and custom provider endpoints
/// from `$VIBE_HOME/config.toml`. Used by usage sync without mutating disk.
pub(crate) fn usage_config_snapshot() -> Result<UsageConfigSnapshot, AppError> {
    let mut snapshot = UsageConfigSnapshot::default();
    let Some(doc) = read_config()? else {
        return Ok(snapshot);
    };

    let mut ambiguous = std::collections::HashSet::new();
    for m in models_in(&doc)? {
        if let Some(alias) = m.alias {
            let info = ConfiguredModelInfo {
                name: m.name,
                provider: m.provider,
            };
            if snapshot.models.insert(alias.clone(), info).is_some() {
                ambiguous.insert(alias);
            }
        }
    }
    snapshot
        .models
        .retain(|alias, _| !ambiguous.contains(alias));

    if let Some(item) = doc.as_table().get("providers") {
        let mut record_provider = |table: &dyn TableLike| {
            if let (Some(name), Some(api_base)) = (
                text_of(table, "name"),
                text_of(table, "api_base").and_then(|v| normalize_api_base(&v)),
            ) {
                snapshot.provider_endpoints.entry(api_base).or_insert(name);
            }
        };
        if let Some(array) = item.as_array() {
            for row in array.iter() {
                let table = row
                    .as_inline_table()
                    .ok_or_else(|| shape_error("providers"))?;
                record_provider(table);
            }
        } else if let Item::ArrayOfTables(array) = item {
            for table in array.iter() {
                record_provider(table);
            }
        } else {
            return Err(shape_error("providers"));
        }
    }

    Ok(snapshot)
}

fn model_entries(models: &dyn TableLike) -> Vec<ExistingModel> {
    models
        .iter()
        .filter_map(|(alias, item)| Some(model_of(item.as_table_like()?, Some(alias))))
        .collect()
}

fn model_of(entry: &dyn TableLike, alias_key: Option<&str>) -> ExistingModel {
    ExistingModel {
        name: text_of(entry, "name"),
        alias: text_of(entry, "alias").or_else(|| alias_key.map(str::to_string)),
        provider: text_of(entry, "provider"),
    }
}

/// 表里的一个非空字符串字段。
fn text_of(table: &dyn TableLike, key: &str) -> Option<String> {
    let value = table.get(key)?.as_value()?.as_str()?.trim();
    (!value.is_empty()).then(|| value.to_string())
}

fn provider_names(doc: &DocumentMut) -> Result<Vec<String>, AppError> {
    let Some(item) = doc.as_table().get("providers") else {
        return Ok(Vec::new());
    };
    if let Some(array) = item.as_array() {
        let mut ids = Vec::new();
        for row in array.iter() {
            if let Some(id) = text_of(
                row.as_inline_table()
                    .ok_or_else(|| shape_error("providers"))?,
                "name",
            ) {
                ids.push(id);
            }
        }
        return Ok(ids);
    }
    let Item::ArrayOfTables(array) = item else {
        return Err(shape_error("providers"));
    };
    Ok(array
        .iter()
        .filter_map(|table| text_of(table, "name"))
        .collect())
}

/// 一张卡解析出来的样子：要写的字段都是 TOML 字面量的原料。
struct Card {
    id: String,
    /// 官方卡：不写 `[[providers]]`、不碰 `.env`。
    official: bool,
    /// 要写进 `[[providers]]` 的字段；官方卡是 `None`。
    provider: Option<Vec<(String, Value)>>,
    models: Vec<DesiredModel>,
    /// 设成当前默认时要固定的别名。
    default_alias: Option<String>,
    /// 卡片自带的 Key，只写这张卡自己的 `.env` 变量。
    api_key: Option<String>,
    /// 卡片显式指定的环境变量名（外部引用就尊重它，不另生成）。
    env_var: Option<String>,
}

struct DesiredModel {
    alias: String,
    provider: String,
    fields: Vec<(String, Value)>,
}

impl Card {
    fn from_settings(id: &str, settings: &Value) -> Result<Self, AppError> {
        let id = id.trim();
        if id.is_empty() {
            return Err(AppError::localized(
                "vibe.validation.missing_id",
                "Vibe 供应商缺少 id",
                "Vibe provider is missing its id",
            ));
        }
        let empty = Map::new();
        let object = match settings {
            Value::Null => &empty,
            Value::Object(map) => map,
            _ => {
                return Err(AppError::localized(
                    "vibe.validation.settings",
                    "Vibe 供应商设置必须是对象",
                    "Vibe provider settings must be an object",
                ))
            }
        };
        if id == OFFICIAL_PROVIDER_ID {
            return Self::official(id, object);
        }
        Self::custom(id, object)
    }

    /// 官方卡：只认 `defaultModel`，其余字段一律不落盘。
    fn official(id: &str, object: &Map<String, Value>) -> Result<Self, AppError> {
        for key in ["provider", "models"] {
            if object.get(key).is_some_and(|value| !value.is_null()) {
                return Err(AppError::localized(
                    "vibe.validation.official_custom",
                    "Vibe 官方卡的登录交给 Vibe 自己，不能带自定义供应商字段",
                    "The Vibe official card signs in through Vibe itself and takes no custom provider fields",
                ));
            }
        }
        let default_alias = match object.get("defaultModel") {
            None | Some(Value::Null) => NATIVE_DEFAULT_MODEL.to_string(),
            Some(value) => required_text(value, "defaultModel")?,
        };
        Ok(Self {
            id: id.to_string(),
            official: true,
            provider: None,
            models: Vec::new(),
            default_alias: Some(default_alias),
            api_key: None,
            env_var: None,
        })
    }

    fn custom(id: &str, object: &Map<String, Value>) -> Result<Self, AppError> {
        let provider = object
            .get("provider")
            .and_then(Value::as_object)
            .ok_or_else(|| {
                AppError::localized(
                    "vibe.validation.provider_missing",
                    "Vibe 自定义供应商缺少 provider 配置",
                    "Vibe custom provider is missing its provider settings",
                )
            })?;

        if let Some(name) = provider.get("name") {
            let name = name.as_str().map(str::trim).unwrap_or_default();
            if name != id {
                return Err(AppError::localized(
                    "vibe.validation.provider_name",
                    format!("Vibe 供应商的 provider.name（{name}）必须与 id（{id}）一致"),
                    format!("Vibe provider.name ({name}) must equal the provider id ({id})"),
                ));
            }
        }
        // Vibe 靠 api_base 找端点，没有它这张卡落不了地。
        required_field(provider, "api_base", "provider.api_base")?;
        for key in ["api_style", "backend"] {
            if provider.get(key).is_some_and(|value| !value.is_null()) {
                required_field(provider, key, &format!("provider.{key}"))?;
            }
        }

        let api_key = optional_text(object.get("apiKey"));
        let env_var = provider
            .get("api_key_env_var")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .map(str::to_string);
        if let Some(var) = &env_var {
            let mut bytes = var.bytes();
            if !bytes
                .next()
                .is_some_and(|b| b.is_ascii_alphabetic() || b == b'_')
                || !bytes.all(|b| b.is_ascii_alphanumeric() || b == b'_')
            {
                return Err(AppError::Config(
                    "Invalid Vibe credential environment variable name".into(),
                ));
            }
        }
        if env_var
            .as_deref()
            .is_some_and(|var| var.eq_ignore_ascii_case(MISTRAL_API_KEY))
        {
            return Err(AppError::localized(
                "vibe.validation.mistral_api_key",
                format!(
                    "{MISTRAL_API_KEY} 由 Vibe 的原生登录维护，CC Switch 不会写入它；请换一个 api_key_env_var"
                ),
                format!(
                    "{MISTRAL_API_KEY} belongs to Vibe's own sign-in; CC Switch never writes it — use another api_key_env_var"
                ),
            ));
        }

        let mut fields = vec![("name".to_string(), Value::String(id.to_string()))];
        for (key, value) in provider {
            if key == "name" || key == "api_key_env_var" || value.is_null() {
                continue;
            }
            fields.push((key.clone(), value.clone()));
        }
        // 有 Key 要写，或者只是引用一个外部变量，都得让 Vibe 知道变量名。
        let written_env_var = match (&api_key, &env_var) {
            (_, Some(named)) => Some(named.clone()),
            (Some(_), None) => Some(generated_env_var(id)),
            (None, None) => None,
        };
        if let Some(var) = written_env_var {
            fields.push(("api_key_env_var".to_string(), Value::String(var)));
        }

        let models = Self::models_of(id, object)?;
        let default_alias = match object.get("defaultModel") {
            None | Some(Value::Null) => models.first().map(|model| model.alias.clone()),
            Some(value) => {
                let alias = required_text(value, "defaultModel")?;
                if !models.iter().any(|model| model.alias == alias) {
                    return Err(AppError::localized(
                        "vibe.validation.default_model",
                        format!("defaultModel（{alias}）必须是这张卡里某个模型的别名"),
                        format!(
                            "defaultModel ({alias}) must be the alias of one of this card's models"
                        ),
                    ));
                }
                Some(alias)
            }
        };

        Ok(Self {
            id: id.to_string(),
            official: false,
            provider: Some(fields),
            models,
            default_alias,
            api_key,
            env_var,
        })
    }

    fn models_of(id: &str, object: &Map<String, Value>) -> Result<Vec<DesiredModel>, AppError> {
        let entries = object
            .get("models")
            .and_then(Value::as_array)
            .ok_or_else(|| {
                AppError::localized(
                    "vibe.validation.models_missing",
                    "Vibe 自定义供应商缺少 models 列表",
                    "Vibe custom provider is missing its models list",
                )
            })?;
        if entries.is_empty() {
            return Err(AppError::localized(
                "vibe.validation.models_empty",
                "Vibe 自定义供应商至少要有一个模型，Vibe 才有得可选",
                "A Vibe custom provider needs at least one model to be selectable",
            ));
        }

        let mut models = Vec::new();
        let mut aliases: Vec<String> = Vec::new();
        for entry in entries {
            let model = entry.as_object().ok_or_else(|| {
                AppError::localized(
                    "vibe.validation.model_shape",
                    "Vibe 供应商的 models[] 必须是对象",
                    "Vibe provider models[] entries must be objects",
                )
            })?;
            let name = required_field(model, "name", "models[].name")?;
            let alias = required_field(model, "alias", "models[].alias")?;
            if matches!(alias.as_str(), NATIVE_DEFAULT_MODEL | "mistral-large-4-0") {
                return Err(AppError::Config(format!(
                    "The alias {alias} is reserved for the native Mistral provider"
                )));
            }
            if let Some(provider) = optional_text(model.get("provider")) {
                if provider != id {
                    return Err(AppError::localized(
                        "vibe.validation.model_provider",
                        format!("模型的 provider（{provider}）必须与供应商 id（{id}）一致"),
                        format!(
                            "The model provider ({provider}) must equal the provider id ({id})"
                        ),
                    ));
                }
            }
            if aliases.contains(&alias) {
                return Err(AppError::localized(
                    "vibe.validation.model_alias_duplicate",
                    format!("同一张卡里别名 {alias} 重复了，Vibe 里别名必须唯一"),
                    format!(
                        "The alias {alias} repeats inside this card; Vibe requires unique aliases"
                    ),
                ));
            }
            aliases.push(alias.clone());

            let mut fields = vec![("name".to_string(), Value::String(name.clone()))];
            for (key, value) in model {
                if matches!(key.as_str(), "name" | "provider" | "alias") || value.is_null() {
                    continue;
                }
                fields.push((key.clone(), value.clone()));
            }
            fields.push(("provider".to_string(), Value::String(id.to_string())));
            fields.push(("alias".to_string(), Value::String(alias.clone())));

            models.push(DesiredModel {
                alias,
                provider: id.to_string(),
                fields,
            });
        }
        Ok(models)
    }
}

fn required_text(value: &Value, label: &str) -> Result<String, AppError> {
    value
        .as_str()
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(str::to_string)
        .ok_or_else(|| {
            AppError::localized(
                "vibe.validation.required",
                format!("Vibe 供应商缺少 {label}"),
                format!("Vibe provider is missing {label}"),
            )
        })
}

fn required_field(object: &Map<String, Value>, key: &str, label: &str) -> Result<String, AppError> {
    required_text(object.get(key).unwrap_or(&Value::Null), label)
}

fn optional_text(value: Option<&Value>) -> Option<String> {
    value
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(str::to_string)
}

/// CC Switch 给一张卡生成的 `.env` 变量名：`VIBE_<ID>_API_KEY`。
fn generated_env_var(id: &str) -> String {
    use std::fmt::Write;
    let mut name = String::from("VIBE_");
    for byte in id.bytes() {
        if byte.is_ascii_lowercase() || byte.is_ascii_digit() {
            name.push(byte.to_ascii_uppercase() as char);
        } else {
            // Encode separators and uppercase bytes so e.g. "my-a" and "my_a" never share a key.
            write!(&mut name, "_{byte:02X}").expect("writing to String");
        }
    }
    name.push_str("_API_KEY");
    name
}

/// Only a value written by this card can be removed. A user may have rotated
/// the key in Vibe or provided it independently in the meantime.
fn owned_credential(card: &Card) -> Option<(String, Vec<String>)> {
    let key = card.api_key.as_ref()?;
    let var = card
        .env_var
        .clone()
        .unwrap_or_else(|| generated_env_var(&card.id));
    let literal = env_literal(key);
    let written = literal
        .strip_prefix('"')
        .and_then(|text| text.strip_suffix('"'))
        .unwrap_or(&literal);
    Some((var, vec![key.clone(), written.to_string()]))
}

/// 算出 `.env` 的新内容；`None` 表示这次不用写它（也不会因此建文件）。
fn plan_env(
    before: Option<&[u8]>,
    card: &Card,
    previous: Option<&Card>,
    operation: Operation,
    config: &str,
) -> Result<Option<Vec<u8>>, AppError> {
    let mut patch = DotenvPatch::default();
    match operation {
        Operation::Remove => {
            if let Some(owned) = owned_credential(card) {
                patch.remove_if.push(owned);
            }
        }
        Operation::Add | Operation::SetDefault => {
            let written = card.api_key.as_ref().map(|_| {
                card.env_var
                    .clone()
                    .unwrap_or_else(|| generated_env_var(&card.id))
            });
            if let (Some(var), Some(key)) = (written.as_deref(), card.api_key.as_deref()) {
                patch.set.push((var.to_string(), env_literal(key)));
            }
            // 上一次写过的变量：这次不写它了就清掉（Key 被清空、换名字都算）。
            if let Some(owned) = previous.and_then(owned_credential) {
                if Some(owned.0.as_str()) != written.as_deref() {
                    patch.remove_if.push(owned);
                }
            }
        }
    }

    // 兜底：`MISTRAL_API_KEY` 归 Vibe 的原生登录，任何情况下都不写不改。
    patch.set.retain(|(var, _)| var != MISTRAL_API_KEY);
    patch.remove_if.retain(|(var, _)| var != MISTRAL_API_KEY);

    if patch.set.is_empty() && patch.remove.is_empty() && patch.remove_if.is_empty() {
        return Ok(None);
    }
    // An explicitly shared environment reference belongs to every provider using it.
    let doc: DocumentMut = config
        .parse()
        .map_err(|_| AppError::Config("Invalid Vibe configuration".into()))?;
    let other_vars: Vec<_> = doc
        .get("providers")
        .and_then(Item::as_array_of_tables)
        .into_iter()
        .flatten()
        .filter(|row| text_of(*row, "name").as_deref() != Some(&card.id))
        .filter_map(|row| text_of(row, "api_key_env_var"))
        .collect();
    let shared = |name: &str| {
        other_vars
            .iter()
            .any(|other| other.eq_ignore_ascii_case(name))
    };
    if patch.set.iter().any(|(name, _)| shared(name)) {
        return Err(AppError::Config("Another Vibe provider uses this credential variable. Choose a separate name or reference it without supplying a key.".into()));
    }
    patch.remove_if.retain(|(name, _)| !shared(name));
    let bytes = patch.apply(&env_path(), before).map_err(AppError::from)?;
    if before == Some(bytes.as_slice()) {
        return Ok(None);
    }
    Ok(Some(bytes))
}

/// dotenv 里读回来还是原值的写法：有空白、`#`、引号或反斜杠时才加引号。
fn env_literal(value: &str) -> String {
    let needs_quotes = value.is_empty()
        || value.chars().any(|character| {
            character.is_whitespace() || matches!(character, '#' | '"' | '\'' | '\\')
        });
    if !needs_quotes {
        return value.to_string();
    }
    let mut out = String::from("\"");
    for character in value.chars() {
        match character {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            character => out.push(character),
        }
    }
    out.push('"');
    out
}

/// 算出 `config.toml` 的新全文。
fn plan_config(
    before: Option<&[u8]>,
    card: &Card,
    previous: Option<&Card>,
    operation: Operation,
) -> Result<(String, bool), AppError> {
    let path = config_path();
    let mut doc = crate::live::patch::toml::parse(&path, before).map_err(AppError::from)?;
    // `active_model` 没有原位可改时要补在文件最前面（根键必须排在第一个表头之前）。
    let mut prefix = String::new();
    let crlf = uses_crlf(before);

    if operation == Operation::SetDefault
        && (card.official || provider_names(&doc)?.contains(&card.id))
    {
        let alias = card.default_alias.as_deref().expect("validated Vibe model");
        if active_provider_of(&doc, alias)?.as_deref() != Some(&card.id) {
            return Err(AppError::Config(format!(
                "Vibe model {alias} is not configured for {}",
                card.id
            )));
        }
        if active_model_of(&doc) == alias {
            return Ok((
                String::from_utf8_lossy(before.unwrap_or_default()).into_owned(),
                false,
            ));
        }
        pin_active_model(&mut doc, alias, &mut prefix, crlf)?;
        return Ok((with_prefix(&doc.to_string(), &prefix), false));
    }
    if !card.official {
        for key in ["providers", "models"] {
            if let Some(Item::Value(TomlValue::Array(array))) = doc.get(key) {
                let mut rows = ArrayOfTables::new();
                for row in array.iter() {
                    rows.push(
                        row.as_inline_table()
                            .ok_or_else(|| shape_error(key))?
                            .clone()
                            .into_table(),
                    );
                }
                replace_item(&mut doc, key, Item::ArrayOfTables(rows));
            }
        }
    }
    match operation {
        Operation::Remove => {
            if !card.official {
                let removed = remove_card(&mut doc, card)?;
                let active = active_model_of(&doc);
                if !active.is_empty() && removed.iter().any(|alias| alias == &active) {
                    pin_active_model(&mut doc, NATIVE_DEFAULT_MODEL, &mut prefix, crlf)?;
                }
            }
        }
        Operation::Add | Operation::SetDefault => {
            let active = active_model_of(&doc);
            let replacing_active = previous.is_some_and(|old| {
                old.models.iter().any(|model| model.alias == active)
                    && !card.models.iter().any(|model| model.alias == active)
            }) && active_provider_of(&doc, &active)?.as_deref()
                == Some(&card.id);
            check_alias_conflicts(&doc, card)?;
            upsert_provider(&mut doc, card, previous)?;
            if let Some(previous) = previous {
                prune_models(&mut doc, card, previous)?;
            }
            upsert_models(&mut doc, card, previous)?;
            if operation == Operation::SetDefault || replacing_active {
                if let Some(alias) = card.default_alias.as_deref() {
                    pin_active_model(&mut doc, alias, &mut prefix, crlf)?;
                }
            }
        }
    }

    Ok((with_prefix(&doc.to_string(), &prefix), !card.official))
}

fn uses_crlf(before: Option<&[u8]>) -> bool {
    before.is_some_and(|bytes| String::from_utf8_lossy(bytes).contains("\r\n"))
}

/// 补在最前面的根键要排在 BOM 之后、任何表头之前。
fn with_prefix(text: &str, prefix: &str) -> String {
    if prefix.is_empty() {
        return text.to_string();
    }
    match text.strip_prefix('\u{feff}') {
        Some(rest) => format!("\u{feff}{prefix}{rest}"),
        None => format!("{prefix}{text}"),
    }
}

/// 别名在 Vibe 里唯一：被别的供应商占着时整次操作失败，不去抢人家的条目。
fn check_alias_conflicts(doc: &DocumentMut, card: &Card) -> Result<(), AppError> {
    if card.models.is_empty() {
        if let Some(alias) = &card.default_alias {
            if active_provider_of(doc, alias)?.is_some_and(|id| id != OFFICIAL_PROVIDER_ID) {
                return Err(AppError::Config(format!(
                    "Vibe alias {alias} belongs to a custom provider"
                )));
            }
        }
        return Ok(());
    }
    for existing in models_in(doc)? {
        let Some(alias) = existing.alias.as_deref() else {
            continue;
        };
        if existing.provider.as_deref() == Some(card.id.as_str()) {
            continue;
        }
        if !card.models.iter().any(|model| model.alias == alias) {
            continue;
        }
        let owner = existing.provider.as_deref().unwrap_or("未标注");
        return Err(AppError::localized(
            "vibe.conflict.alias",
            format!("别名 {alias} 已经被另一个供应商（{owner}）的模型占用，Vibe 里别名必须唯一；为避免覆盖你的配置，没有写入"),
            format!("The alias {alias} is already taken by a model of another provider ({owner}); Vibe requires unique aliases, so nothing was written"),
        ));
    }
    Ok(())
}

fn upsert_provider(
    doc: &mut DocumentMut,
    card: &Card,
    previous: Option<&Card>,
) -> Result<(), AppError> {
    let Some(fields) = card.provider.as_ref() else {
        return Ok(());
    };
    let rebuilt = match doc.as_table().get("providers") {
        None => {
            let mut array = ArrayOfTables::new();
            array.push(table_from_fields(fields)?);
            array
        }
        Some(Item::ArrayOfTables(array)) => {
            let mut rebuilt = ArrayOfTables::new();
            let mut merged = false;
            for table in array.iter() {
                if !merged && text_of(table, "name").as_deref() == Some(card.id.as_str()) {
                    let mut table = table.clone();
                    merge_fields(
                        &mut table,
                        fields,
                        previous.and_then(|card| card.provider.as_deref()),
                    )?;
                    rebuilt.push(table);
                    merged = true;
                } else {
                    rebuilt.push(table.clone());
                }
            }
            if !merged {
                rebuilt.push(table_from_fields(fields)?);
            }
            rebuilt
        }
        Some(_) => return Err(shape_error("providers")),
    };
    replace_item(doc, "providers", Item::ArrayOfTables(rebuilt));
    Ok(())
}

fn upsert_models(
    doc: &mut DocumentMut,
    card: &Card,
    previous: Option<&Card>,
) -> Result<(), AppError> {
    if card.models.is_empty() {
        return Ok(());
    }
    match doc.as_table().get("models") {
        None => {
            let mut array = ArrayOfTables::new();
            for model in &card.models {
                array.push(table_from_fields(&model.fields)?);
            }
            replace_item(doc, "models", Item::ArrayOfTables(array));
        }
        Some(Item::ArrayOfTables(array)) => {
            let rebuilt = upsert_array_models(array, &card.models, previous)?;
            replace_item(doc, "models", Item::ArrayOfTables(rebuilt));
        }
        Some(Item::Table(table)) => {
            let rebuilt = upsert_table_models(table, &card.models, previous)?;
            replace_item(doc, "models", Item::Table(rebuilt));
        }
        Some(_) => return Err(shape_error("models")),
    }
    Ok(())
}

fn upsert_array_models(
    array: &ArrayOfTables,
    models: &[DesiredModel],
    previous: Option<&Card>,
) -> Result<ArrayOfTables, AppError> {
    let mut rebuilt = ArrayOfTables::new();
    let mut merged = vec![false; models.len()];
    for table in array.iter() {
        let existing = model_of(table, None);
        let mut table = table.clone();
        for (index, desired) in models.iter().enumerate() {
            if merged[index] || !matches_model(&existing, desired) {
                continue;
            }
            merge_fields(
                &mut table,
                &desired.fields,
                previous_fields(previous, &desired.alias),
            )?;
            merged[index] = true;
            break;
        }
        rebuilt.push(table);
    }
    // 还没落地的模型接在后面；文件名下的顺序保持文件原来的样子。
    for (index, desired) in models.iter().enumerate() {
        if !merged[index] {
            rebuilt.push(table_from_fields(&desired.fields)?);
        }
    }
    Ok(rebuilt)
}

fn upsert_table_models(
    table: &Table,
    models: &[DesiredModel],
    previous: Option<&Card>,
) -> Result<Table, AppError> {
    let mut rebuilt = table.clone();
    for desired in models {
        let target = table.iter().find_map(|(alias, item)| {
            let entry = item.as_table_like()?;
            matches_model(&model_of(entry, Some(alias)), desired).then(|| alias.to_string())
        });
        match target {
            Some(alias) => {
                let Some(item) = table.get(&alias) else {
                    continue;
                };
                let mut item = item.clone();
                if let Some(entry) = item.as_table_like_mut() {
                    merge_fields(
                        entry,
                        &desired.fields,
                        previous_fields(previous, &desired.alias),
                    )?;
                }
                match rebuilt.get_mut(&alias) {
                    Some(slot) => *slot = item,
                    None => {
                        rebuilt.insert(&alias, item);
                    }
                }
            }
            None => {
                if rebuilt.contains_key(&desired.alias) {
                    return Err(AppError::Config(format!("Vibe model table [{}] is already occupied; the existing entry was preserved", desired.alias)));
                }
                rebuilt.insert(
                    &desired.alias,
                    Item::Table(table_from_fields(&desired.fields)?),
                );
            }
        }
    }
    Ok(rebuilt)
}

/// Different aliases may legitimately share the same upstream model.
fn matches_model(existing: &ExistingModel, desired: &DesiredModel) -> bool {
    if existing.provider.as_deref() != Some(desired.provider.as_str()) {
        return false;
    }
    existing.alias.as_deref() == Some(desired.alias.as_str())
}

/// 上次由 CC Switch 写进去、这次设置里没有了的条目，才删。
fn prune_models(doc: &mut DocumentMut, card: &Card, previous: &Card) -> Result<(), AppError> {
    let doomed: Vec<String> = previous
        .models
        .iter()
        .filter(|old| !card.models.iter().any(|new| new.alias == old.alias))
        .map(|old| old.alias.clone())
        .collect();
    if doomed.is_empty() {
        return Ok(());
    }

    match doc.as_table().get("models") {
        Some(Item::ArrayOfTables(array)) => {
            let mut rebuilt = ArrayOfTables::new();
            for table in array.iter() {
                if is_doomed(&model_of(table, None), &card.id, &doomed) {
                    continue;
                }
                rebuilt.push(table.clone());
            }
            replace_item(doc, "models", Item::ArrayOfTables(rebuilt));
        }
        Some(Item::Table(table)) => {
            let mut rebuilt = table.clone();
            let vanished: Vec<String> = table
                .iter()
                .filter_map(|(alias, item)| {
                    let entry = item.as_table_like()?;
                    is_doomed(&model_of(entry, Some(alias)), &card.id, &doomed)
                        .then(|| alias.to_string())
                })
                .collect();
            for alias in vanished {
                rebuilt.remove(&alias);
            }
            replace_item(doc, "models", Item::Table(rebuilt));
        }
        _ => {}
    }
    Ok(())
}

fn is_doomed(existing: &ExistingModel, id: &str, doomed: &[String]) -> bool {
    existing.provider.as_deref() == Some(id)
        && existing
            .alias
            .as_ref()
            .is_some_and(|alias| doomed.contains(alias))
}

/// 删掉这张卡的供应商条目和模型条目，返回被删掉的别名（用来判断当前默认是不是它）。
fn remove_card(doc: &mut DocumentMut, card: &Card) -> Result<Vec<String>, AppError> {
    if let Some(Item::ArrayOfTables(array)) = doc.as_table().get("providers") {
        let mut kept = ArrayOfTables::new();
        for table in array.iter() {
            if text_of(table, "name").as_deref() != Some(card.id.as_str()) {
                kept.push(table.clone());
            }
        }
        replace_item(doc, "providers", Item::ArrayOfTables(kept));
    }

    let mut removed = Vec::new();
    match doc.as_table().get("models") {
        Some(Item::ArrayOfTables(array)) => {
            let mut kept = ArrayOfTables::new();
            for table in array.iter() {
                let existing = model_of(table, None);
                if existing.provider.as_deref() == Some(card.id.as_str()) {
                    removed.extend(existing.alias);
                    continue;
                }
                kept.push(table.clone());
            }
            replace_item(doc, "models", Item::ArrayOfTables(kept));
        }
        Some(Item::Table(table)) => {
            let mut kept = table.clone();
            for (key, item) in table.iter() {
                let Some(entry) = item.as_table_like() else {
                    continue;
                };
                let existing = model_of(entry, Some(key));
                if existing.provider.as_deref() == Some(card.id.as_str()) {
                    kept.remove(key);
                    removed.extend(existing.alias);
                }
            }
            replace_item(doc, "models", Item::Table(kept));
        }
        _ => {}
    }
    Ok(removed)
}

/// 把 `active_model` 指到这个别名。没有原位可改时留给 [`with_prefix`] 补在最前面。
fn pin_active_model(
    doc: &mut DocumentMut,
    alias: &str,
    prefix: &mut String,
    crlf: bool,
) -> Result<(), AppError> {
    let mut value = TomlValue::from(alias);
    let decor = doc
        .as_table()
        .get("active_model")
        .and_then(Item::as_value)
        .map(|old| old.decor().clone());
    if doc.as_table().get("active_model").is_some() {
        if let Some(decor) = decor {
            *value.decor_mut() = decor;
        }
        replace_item(doc, "active_model", Item::Value(value));
    } else {
        let eol = if crlf { "\r\n" } else { "\n" };
        prefix.push_str(&format!("active_model = {value}{eol}"));
    }
    Ok(())
}

/// 换掉一个键的值，接着用原来的键（连它前面那行注释一起保留）。
fn replace_item(doc: &mut DocumentMut, key: &str, item: Item) {
    match doc.as_table_mut().get_mut(key) {
        Some(slot) => *slot = item,
        None => {
            doc.as_table_mut().insert(key, item);
        }
    }
}

/// 把受管字段合并进已有条目：原位改值（沿用原来的空白和行尾注释），缺的键补上，其他键
/// 一个不碰。
fn previous_fields<'a>(previous: Option<&'a Card>, alias: &str) -> Option<&'a [(String, Value)]> {
    previous?
        .models
        .iter()
        .find(|model| model.alias == alias)
        .map(|model| model.fields.as_slice())
}

fn merge_fields(
    table: &mut dyn TableLike,
    fields: &[(String, Value)],
    previous: Option<&[(String, Value)]>,
) -> Result<(), AppError> {
    for (key, _) in previous.unwrap_or_default() {
        if !fields.iter().any(|(new, _)| new == key) {
            table.remove(key);
        }
    }
    for (key, value) in fields {
        let mut value = toml_value(value)?;
        match table.get_mut(key) {
            Some(Item::Value(slot)) => {
                *value.decor_mut() = slot.decor().clone();
                *slot = value;
            }
            Some(slot) => *slot = Item::Value(value),
            None => {
                table.insert(key, Item::Value(value));
            }
        }
    }
    Ok(())
}

fn shape_error(key: &str) -> AppError {
    AppError::localized(
        "vibe.shape",
        format!("Vibe config.toml 里的 {key} 不是预期的形状，为避免覆盖你的配置，没有写入"),
        format!("{key} in Vibe config.toml does not have the expected shape; nothing was written, so your configuration is unchanged"),
    )
}

fn table_from_fields(fields: &[(String, Value)]) -> Result<Table, AppError> {
    let mut table = Table::new();
    merge_fields(&mut table, fields, None)?;
    Ok(table)
}

fn toml_value(value: &Value) -> Result<TomlValue, AppError> {
    value
        .serialize(toml_edit::ser::ValueSerializer::new())
        .map_err(|error| AppError::Config(format!("Invalid Vibe TOML value: {error}")))
}

#[cfg(test)]
mod tests;
