use crate::config::{atomic_write, get_app_config_dir};
use crate::database::{lock_conn, Database};
use crate::error::AppError;
use rusqlite::{params, Transaction};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::PathBuf;
use std::str::FromStr;
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

const MODEL_PRICING_FILE_NAME: &str = "model-pricing.json";
const MODEL_PRICING_FILE_VERSION: u32 = 1;

static MODEL_PRICING_FILE_LOCK: OnceLock<Mutex<()>> = OnceLock::new();

fn file_lock() -> &'static Mutex<()> {
    MODEL_PRICING_FILE_LOCK.get_or_init(|| Mutex::new(()))
}

fn default_true() -> bool {
    true
}

fn default_file_version() -> u32 {
    MODEL_PRICING_FILE_VERSION
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelPricingInfo {
    pub model_id: String,
    pub display_name: String,
    pub input_cost_per_million: String,
    pub output_cost_per_million: String,
    pub cache_read_cost_per_million: String,
    pub cache_creation_cost_per_million: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum ModelCatalogSource {
    #[default]
    #[serde(rename = "models.dev")]
    ModelsDev,
    #[serde(rename = "modelinfo.dev")]
    ModelInfoDev,
}

fn deserialize_model_catalog_source<'de, D>(deserializer: D) -> Result<ModelCatalogSource, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let raw: Option<String> = Option::deserialize(deserializer)?;
    Ok(match raw.as_deref() {
        Some("modelinfo.dev") => ModelCatalogSource::ModelInfoDev,
        _ => ModelCatalogSource::ModelsDev,
    })
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelsDevSyncConfig {
    #[serde(default, deserialize_with = "deserialize_model_catalog_source")]
    pub source: ModelCatalogSource,
    #[serde(default = "default_true")]
    pub auto_sync_enabled: bool,
    #[serde(default = "default_true")]
    pub include_common_models: bool,
    #[serde(default)]
    pub selected_model_keys: Vec<String>,
    #[serde(default)]
    pub excluded_common_model_keys: Vec<String>,
    #[serde(default)]
    pub last_sync_at: Option<i64>,
    #[serde(default)]
    pub last_sync_error: Option<String>,
}

impl Default for ModelsDevSyncConfig {
    fn default() -> Self {
        Self {
            source: ModelCatalogSource::ModelsDev,
            auto_sync_enabled: true,
            include_common_models: true,
            selected_model_keys: Vec::new(),
            excluded_common_model_keys: Vec::new(),
            last_sync_at: None,
            last_sync_error: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ModelPricingFile {
    #[serde(default = "default_file_version")]
    version: u32,
    #[serde(default)]
    models_dev_sync: ModelsDevSyncConfig,
    #[serde(default)]
    models: Vec<ModelPricingInfo>,
    #[serde(default)]
    deleted_model_ids: Vec<String>,
}

impl Default for ModelPricingFile {
    fn default() -> Self {
        Self {
            version: MODEL_PRICING_FILE_VERSION,
            models_dev_sync: ModelsDevSyncConfig::default(),
            models: Vec::new(),
            deleted_model_ids: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelsDevSyncState {
    pub config: ModelsDevSyncConfig,
    pub config_path: String,
}

pub fn model_pricing_file_path() -> PathBuf {
    get_app_config_dir().join(MODEL_PRICING_FILE_NAME)
}

fn normalize_decimal(label: &str, value: &str) -> Result<String, AppError> {
    let value = value.trim();
    let parsed = Decimal::from_str(value).map_err(|error| {
        AppError::localized(
            "usage.invalidPrice",
            format!("{label} 价格无效: {value} - {error}"),
            format!("{label} price is invalid: {value} - {error}"),
        )
    })?;
    if parsed < Decimal::ZERO {
        return Err(AppError::localized(
            "usage.invalidPrice",
            format!("{label} 价格必须为非负数: {value}"),
            format!("{label} price must be non-negative: {value}"),
        ));
    }
    Ok(value.to_string())
}

fn normalize_pricing(entry: ModelPricingInfo) -> Result<ModelPricingInfo, AppError> {
    let model_id = entry.model_id.trim().to_string();
    let display_name = entry.display_name.trim().to_string();
    if model_id.is_empty() {
        return Err(AppError::localized(
            "usage.modelIdRequired",
            "模型 ID 不能为空",
            "Model ID is required",
        ));
    }
    if display_name.is_empty() {
        return Err(AppError::localized(
            "usage.displayNameRequired",
            "显示名称不能为空",
            "Display name is required",
        ));
    }

    Ok(ModelPricingInfo {
        model_id,
        display_name,
        input_cost_per_million: normalize_decimal("input_cost", &entry.input_cost_per_million)?,
        output_cost_per_million: normalize_decimal("output_cost", &entry.output_cost_per_million)?,
        cache_read_cost_per_million: normalize_decimal(
            "cache_read_cost",
            &entry.cache_read_cost_per_million,
        )?,
        cache_creation_cost_per_million: normalize_decimal(
            "cache_creation_cost",
            &entry.cache_creation_cost_per_million,
        )?,
    })
}

fn normalize_key_list(values: Vec<String>) -> Vec<String> {
    values
        .into_iter()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect()
}

fn normalize_sync_config(mut config: ModelsDevSyncConfig) -> ModelsDevSyncConfig {
    config.selected_model_keys = normalize_key_list(config.selected_model_keys);
    config.excluded_common_model_keys = normalize_key_list(config.excluded_common_model_keys);
    config.last_sync_error = config.last_sync_error.and_then(|error| {
        let trimmed = error.trim();
        if trimmed.is_empty() {
            None
        } else {
            Some(trimmed.chars().take(1000).collect())
        }
    });
    config
}

fn normalize_file(mut file: ModelPricingFile) -> Result<ModelPricingFile, AppError> {
    if file.version > MODEL_PRICING_FILE_VERSION {
        return Err(AppError::Config(format!(
            "model-pricing.json version {} is newer than supported version {}",
            file.version, MODEL_PRICING_FILE_VERSION
        )));
    }

    let deleted = normalize_key_list(file.deleted_model_ids)
        .into_iter()
        .collect::<BTreeSet<_>>();
    let mut models = BTreeMap::new();
    for entry in file.models {
        let entry = normalize_pricing(entry)?;
        if !deleted.contains(&entry.model_id) {
            models.insert(entry.model_id.clone(), entry);
        }
    }

    file.version = MODEL_PRICING_FILE_VERSION;
    file.models_dev_sync = normalize_sync_config(file.models_dev_sync);
    file.models = models.into_values().collect();
    file.deleted_model_ids = deleted.into_iter().collect();
    Ok(file)
}

fn read_file_unlocked() -> Result<Option<ModelPricingFile>, AppError> {
    let path = model_pricing_file_path();
    if !path.exists() {
        return Ok(None);
    }
    let content = fs::read_to_string(&path).map_err(|error| AppError::io(&path, error))?;
    let file = serde_json::from_str(&content).map_err(|error| AppError::json(&path, error))?;
    normalize_file(file).map(Some)
}

fn write_file_unlocked(file: &ModelPricingFile) -> Result<(), AppError> {
    let path = model_pricing_file_path();
    let mut data = serde_json::to_vec_pretty(file)
        .map_err(|error| AppError::Config(format!("序列化模型定价配置失败: {error}")))?;
    data.push(b'\n');
    atomic_write(&path, &data)
}

fn load_or_create_file_unlocked() -> Result<ModelPricingFile, AppError> {
    if let Some(file) = read_file_unlocked()? {
        return Ok(file);
    }

    // The local file stores user/models.dev overrides only. Exporting the
    // complete seeded table here would turn built-in prices into overrides and
    // roll back future repair_current_model_pricing corrections on startup.
    let file = ModelPricingFile::default();
    write_file_unlocked(&file)?;
    Ok(file)
}

fn upsert_pricing(
    transaction: &Transaction<'_>,
    entry: &ModelPricingInfo,
) -> Result<usize, AppError> {
    transaction
        .execute(
            "INSERT INTO model_pricing (
                model_id, display_name, input_cost_per_million, output_cost_per_million,
                cache_read_cost_per_million, cache_creation_cost_per_million
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6)
            ON CONFLICT(model_id) DO UPDATE SET
                display_name = excluded.display_name,
                input_cost_per_million = excluded.input_cost_per_million,
                output_cost_per_million = excluded.output_cost_per_million,
                cache_read_cost_per_million = excluded.cache_read_cost_per_million,
                cache_creation_cost_per_million = excluded.cache_creation_cost_per_million
            WHERE display_name <> excluded.display_name
               OR input_cost_per_million <> excluded.input_cost_per_million
               OR output_cost_per_million <> excluded.output_cost_per_million
               OR cache_read_cost_per_million <> excluded.cache_read_cost_per_million
               OR cache_creation_cost_per_million <> excluded.cache_creation_cost_per_million",
            params![
                entry.model_id,
                entry.display_name,
                entry.input_cost_per_million,
                entry.output_cost_per_million,
                entry.cache_read_cost_per_million,
                entry.cache_creation_cost_per_million
            ],
        )
        .map_err(|error| AppError::Database(format!("更新模型定价失败: {error}")))
}

fn apply_file_to_database(
    db: &Database,
    file: &ModelPricingFile,
) -> Result<(usize, usize), AppError> {
    let mut conn = lock_conn!(db.conn);
    let transaction = conn.transaction()?;
    let mut upserted = 0;
    for entry in &file.models {
        upserted += upsert_pricing(&transaction, entry)?;
    }
    let mut deleted = 0;
    for model_id in &file.deleted_model_ids {
        deleted += transaction.execute(
            "DELETE FROM model_pricing WHERE model_id = ?1",
            params![model_id],
        )?;
    }
    transaction.commit()?;
    Ok((upserted, deleted))
}

/// Load user-maintained overrides from `~/.cc-switch/model-pricing.json`.
/// Built-in rows remain database-owned so application updates can repair them;
/// the file contains only explicit overrides and deletion tombstones.
pub fn sync_local_model_pricing(db: &Database) -> Result<usize, AppError> {
    let (upserted, deleted) = {
        let _file_guard = crate::sync_utils::lock_file_operation(file_lock());
        let file = load_or_create_file_unlocked()?;
        apply_file_to_database(db, &file)?
    };

    // Deleting pricing cannot make a zero-cost usage row calculable. In
    // particular, seeded rows covered by tombstones may be reinserted and
    // deleted on every startup; they must not trigger a full-table backfill.
    if upserted > 0 {
        if let Err(error) = db.backfill_missing_usage_costs() {
            log::warn!("本地模型定价同步后回填历史用量成本失败: {error}");
        }
    }
    Ok(upserted + deleted)
}

pub fn get_models_dev_sync_state(db: &Database) -> Result<ModelsDevSyncState, AppError> {
    sync_local_model_pricing(db)?;
    let _file_guard = crate::sync_utils::lock_file_operation(file_lock());
    let file = load_or_create_file_unlocked()?;
    Ok(ModelsDevSyncState {
        config: file.models_dev_sync,
        config_path: model_pricing_file_path().display().to_string(),
    })
}

pub fn save_models_dev_sync_config(
    db: &Database,
    config: ModelsDevSyncConfig,
) -> Result<(), AppError> {
    sync_local_model_pricing(db)?;
    let _file_guard = crate::sync_utils::lock_file_operation(file_lock());
    let mut file = load_or_create_file_unlocked()?;
    file.models_dev_sync = normalize_sync_config(config);
    write_file_unlocked(&file)
}

#[derive(Debug, Deserialize)]
#[serde(
    tag = "status",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum ModelsDevSyncResult {
    Success {
        synced_at: i64,
        entries: Vec<ModelPricingInfo>,
    },
    Failure {
        error: String,
    },
}

/// Compare the requested catalog under the same lock used to save the prices
/// and sync state. None means this request became obsolete, even on failure.
pub fn record_models_dev_sync_result(
    db: &Database,
    expected_source: ModelCatalogSource,
    force: bool,
    result: ModelsDevSyncResult,
) -> Result<Option<usize>, AppError> {
    sync_local_model_pricing(db)?;
    let changed = {
        let _file_guard = crate::sync_utils::lock_file_operation(file_lock());
        let mut file = load_or_create_file_unlocked()?;
        let config = &mut file.models_dev_sync;
        if config.source != expected_source || (!force && !config.auto_sync_enabled) {
            return Ok(None);
        }
        let entries = match result {
            ModelsDevSyncResult::Success { synced_at, entries } => {
                config.last_sync_at = Some(synced_at);
                config.last_sync_error = None;
                normalize_pricing_batch(entries)?
            }
            ModelsDevSyncResult::Failure { error } => {
                config.last_sync_error = Some(error);
                Vec::new()
            }
        };
        file.models_dev_sync = normalize_sync_config(file.models_dev_sync);
        if entries.is_empty() {
            write_file_unlocked(&file)?;
            return Ok(Some(0));
        }
        persist_pricing_batch_unlocked(db, file, &entries, false)?
    };
    if changed > 0 {
        if let Err(error) = db.backfill_missing_usage_costs() {
            log::warn!("批量更新模型定价后回填历史用量成本失败: {error}");
        }
    }
    Ok(Some(changed))
}

const MODELS_DEV_API_URL: &str = "https://models.dev/api.json";
const MODELINFO_DEV_MODELS_URL: &str = "https://modelinfo.dev/v1/models";
const MODELINFO_DEV_VENDORS_URL: &str = "https://modelinfo.dev/v1/vendors";
/// 整次请求（含读完响应体）的上限。gzip 后约 600KB，但跨境链路或代理慢时 15s 读不完，
/// 读到一半超时 reqwest 只报「error decoding response body」（#9262），所以放宽到 60s。
const MODELS_DEV_FETCH_TIMEOUT_SECS: u64 = 60;
/// 响应大小上限：目录 JSON 实际几 MB，超限视为异常响应
const MODELS_DEV_MAX_RESPONSE_BYTES: usize = 32 * 1024 * 1024;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelInfoDevPayload {
    pub models: String,
    pub vendors: Option<String>,
}

/// 校验目录响应大小是否超限
fn is_models_dev_response_too_large(len: usize) -> bool {
    len > MODELS_DEV_MAX_RESPONSE_BYTES
}

/// 拉取远程模型目录 JSON（走全局代理客户端，显式声明 gzip，并限制响应体积）。
async fn fetch_catalog_json(url: &str, source_label: &str) -> Result<String, String> {
    let client = crate::proxy::http_client::get();
    let mut response = client
        .get(url)
        .header(reqwest::header::ACCEPT_ENCODING, "gzip")
        .timeout(Duration::from_secs(MODELS_DEV_FETCH_TIMEOUT_SECS))
        .send()
        .await
        .map_err(|error| {
            format!(
                "Request to {source_label} failed: {}",
                crate::proxy::error::describe_reqwest_error(error)
            )
        })?;

    let status = response.status();
    if !status.is_success() {
        return Err(format!("{source_label} returned HTTP {status}"));
    }

    let encoding = crate::proxy::content_encoding::get_content_encoding(response.headers());

    if let Some(len) = response.content_length() {
        if is_models_dev_response_too_large(len as usize) {
            return Err(format!(
                "{source_label} response too large: {len} bytes (max {MODELS_DEV_MAX_RESPONSE_BYTES})"
            ));
        }
    }

    let mut buf: Vec<u8> = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|error| {
        format!(
            "Failed to read {source_label} response: {}",
            crate::proxy::error::describe_reqwest_error(error)
        )
    })? {
        if append_models_dev_chunk(&mut buf, &chunk).is_err() {
            return Err(format!(
                "{source_label} response too large: {} bytes (max {MODELS_DEV_MAX_RESPONSE_BYTES})",
                buf.len()
            ));
        }
    }

    let body = decode_models_dev_body(encoding.as_deref(), buf, source_label)?;
    Ok(String::from_utf8_lossy(&body).into_owned())
}

/// 拉取 models.dev 数据（api.json），定价同步与表单的模型参数补全共用。
///
/// 必须走全局代理客户端：WebView 直连只跟随系统代理，代理环境下会超时。
/// 全局客户端为透传禁用了自动解压，须显式声明 gzip——否则 5.9MB 的 api.json
/// 原样传输，代理环境下很容易在读响应体时超时。
/// 返回解压后的 JSON 字符串，由前端解析为 ModelsDevResponse。
pub async fn fetch_models_dev() -> Result<String, String> {
    fetch_catalog_json(MODELS_DEV_API_URL, "models.dev").await
}

/// 拉取 modelinfo.dev 数据（/v1/models 与 /v1/vendors）。
/// `/v1/vendors` 仅用于厂商显示名映射，失败时降级为 None，不影响 `/v1/models` 使用。
pub async fn fetch_modelinfo_dev() -> Result<ModelInfoDevPayload, String> {
    let (models_res, vendors_res) = tokio::join!(
        fetch_catalog_json(MODELINFO_DEV_MODELS_URL, "modelinfo.dev"),
        fetch_catalog_json(MODELINFO_DEV_VENDORS_URL, "modelinfo.dev"),
    );
    let models = models_res?;
    let vendors = match vendors_res {
        Ok(raw) => Some(raw),
        Err(error) => {
            log::warn!("拉取 modelinfo.dev /v1/vendors 失败，将回退使用 owned_by: {error}");
            None
        }
    };
    Ok(ModelInfoDevPayload { models, vendors })
}

/// 按响应声明的 content-encoding 解压目录响应体，解压输出同样受
/// `MODELS_DEV_MAX_RESPONSE_BYTES` 约束。请求只声明了 gzip，出现不支持的
/// 编码时直接报错，不能把压缩字节当 JSON 交给前端。
fn decode_models_dev_body(
    encoding: Option<&str>,
    body: Vec<u8>,
    source_label: &str,
) -> Result<Vec<u8>, String> {
    let Some(encoding) = encoding else {
        return Ok(body);
    };
    match crate::proxy::content_encoding::decompress_body_with_limit(
        encoding,
        &body,
        MODELS_DEV_MAX_RESPONSE_BYTES,
    ) {
        Ok(decompressed) => decompressed
            .ok_or_else(|| format!("Unsupported {source_label} content-encoding: {encoding}")),
        Err(error) => Err(format!(
            "Failed to decompress {source_label} response: {error}"
        )),
    }
}

/// 追加一个 chunk 并判断累计大小是否超限（读取过程中即时生效，避免 chunked 响应被整体缓冲）
fn append_models_dev_chunk(buf: &mut Vec<u8>, chunk: &[u8]) -> Result<(), ()> {
    if buf.len() > MODELS_DEV_MAX_RESPONSE_BYTES
        || chunk.len() > MODELS_DEV_MAX_RESPONSE_BYTES - buf.len()
    {
        // 超限时仍追加 chunk，便于调用方报告真实累计字节数
        buf.extend_from_slice(chunk);
        return Err(());
    }
    buf.extend_from_slice(chunk);
    Ok(())
}

fn normalize_pricing_batch(
    entries: Vec<ModelPricingInfo>,
) -> Result<Vec<ModelPricingInfo>, AppError> {
    let mut normalized = BTreeMap::new();
    for entry in entries {
        let entry = normalize_pricing(entry)?;
        normalized.insert(entry.model_id.clone(), entry);
    }
    Ok(normalized.into_values().collect())
}

// The caller holds file_lock through both the file write and the SQL commit.
fn persist_pricing_batch_unlocked(
    db: &Database,
    mut file: ModelPricingFile,
    entries: &[ModelPricingInfo],
    replace_case_variants: bool,
) -> Result<usize, AppError> {
    let mut file_models = file
        .models
        .into_iter()
        .map(|entry| (entry.model_id.clone(), entry))
        .collect::<BTreeMap<_, _>>();
    let updated_ids = entries
        .iter()
        .map(|entry| entry.model_id.clone())
        .collect::<BTreeSet<_>>();
    // Only an explicit edit may replace a differently cased manual price.
    if replace_case_variants {
        let updated_lower = entries
            .iter()
            .map(|entry| entry.model_id.to_ascii_lowercase())
            .collect::<BTreeSet<_>>();
        file_models.retain(|id, _| !updated_lower.contains(&id.to_ascii_lowercase()));
    }
    for entry in entries {
        file_models.insert(entry.model_id.clone(), entry.clone());
    }
    file.models = file_models.into_values().collect();
    file.deleted_model_ids
        .retain(|model_id| !updated_ids.contains(model_id));

    let mut conn = lock_conn!(db.conn);
    let transaction = conn.transaction()?;
    let mut changed = 0;
    for entry in entries {
        if replace_case_variants {
            transaction.execute(
                "DELETE FROM model_pricing WHERE model_id = ?1 COLLATE NOCASE AND model_id <> ?1",
                params![entry.model_id],
            )?;
        }
        changed += upsert_pricing(&transaction, entry)?;
    }
    crate::mcode_config::write_and_commit(
        &model_pricing_file_path(),
        || write_file_unlocked(&file),
        || transaction.commit().map_err(AppError::from),
    )?;
    Ok(changed)
}

pub fn update_model_pricing(db: &Database, entry: ModelPricingInfo) -> Result<usize, AppError> {
    let entry = normalize_pricing(entry)?;
    sync_local_model_pricing(db)?;
    let changed = {
        let _file_guard = crate::sync_utils::lock_file_operation(file_lock());
        let file = load_or_create_file_unlocked()?;
        persist_pricing_batch_unlocked(db, file, std::slice::from_ref(&entry), true)?
    };
    let model_id = entry.model_id;
    match db.backfill_missing_usage_costs_for_model(&model_id) {
        Ok(updated) if updated > 0 => {
            crate::usage_events::notify_log_recorded();
        }
        Ok(_) => {}
        Err(error) => {
            log::warn!("模型定价更新后回填历史用量成本失败 (model_id={model_id}): {error}");
        }
    }
    Ok(changed)
}

pub fn delete_model_pricing(db: &Database, model_id: &str) -> Result<(), AppError> {
    let model_id = model_id.trim();
    if model_id.is_empty() {
        return Err(AppError::localized(
            "usage.modelIdRequired",
            "模型 ID 不能为空",
            "Model ID is required",
        ));
    }

    sync_local_model_pricing(db)?;
    let _file_guard = crate::sync_utils::lock_file_operation(file_lock());
    let mut file = load_or_create_file_unlocked()?;
    file.models.retain(|entry| entry.model_id != model_id);
    if !file.deleted_model_ids.iter().any(|entry| entry == model_id) {
        file.deleted_model_ids.push(model_id.to_string());
        file.deleted_model_ids.sort();
    }

    let mut conn = lock_conn!(db.conn);
    let transaction = conn.transaction()?;
    transaction.execute(
        "DELETE FROM model_pricing WHERE model_id = ?1",
        params![model_id],
    )?;
    crate::mcode_config::write_and_commit(
        &model_pricing_file_path(),
        || write_file_unlocked(&file),
        || transaction.commit().map_err(AppError::from),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use serial_test::serial;

    fn with_test_home(test: impl FnOnce(&Database, &PathBuf)) {
        let temp = tempfile::tempdir().expect("tempdir");
        let env = crate::test_support::EnvVars::new().set("CC_SWITCH_TEST_HOME", temp.path());

        let db = Database::memory().expect("memory database");
        let path = model_pricing_file_path();
        test(&db, &path);

        drop(env);
    }

    fn sample_pricing() -> ModelPricingInfo {
        ModelPricingInfo {
            model_id: "custom-model".to_string(),
            display_name: "Custom Model".to_string(),
            input_cost_per_million: "1.25".to_string(),
            output_cost_per_million: "5".to_string(),
            cache_read_cost_per_million: "0.1".to_string(),
            cache_creation_cost_per_million: "1.5".to_string(),
        }
    }

    #[test]
    #[serial]
    fn failed_sql_commit_restores_pricing_file_for_update_and_delete() {
        with_test_home(|db, path| {
            update_model_pricing(db, sample_pricing()).unwrap();
            let original = fs::read(path).unwrap();
            #[cfg(unix)]
            let original_mode = {
                use std::os::unix::fs::PermissionsExt;
                fs::metadata(path).unwrap().permissions().mode()
            };
            let expected = original.clone();
            let checked_path = path.clone();
            // Let the initial file-to-DB sync commit, but reject the later
            // mutation once its new file is visible to SQLite's commit hook.
            db.conn
                .lock()
                .unwrap()
                .commit_hook(Some(move || fs::read(&checked_path).unwrap() != expected))
                .unwrap();
            let mut changed = sample_pricing();
            changed.input_cost_per_million = "9".into();
            let success: ModelsDevSyncResult = serde_json::from_value(serde_json::json!({
                "status": "success",
                "syncedAt": 456,
                "entries": [changed.clone()],
            }))
            .unwrap();
            assert!(record_models_dev_sync_result(
                db,
                ModelCatalogSource::ModelsDev,
                false,
                success
            )
            .is_err());
            // The failed batch must roll back the success timestamp along with the prices.
            assert_eq!(fs::read(path).unwrap(), original);
            assert!(update_model_pricing(db, changed).is_err());
            assert_eq!(fs::read(path).unwrap(), original);
            assert!(delete_model_pricing(db, "custom-model").is_err());
            assert_eq!(fs::read(path).unwrap(), original);
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                assert_eq!(
                    fs::metadata(path).unwrap().permissions().mode(),
                    original_mode
                );
            }
            let conn = db.conn.lock().unwrap();
            assert_eq!(conn.query_row("SELECT input_cost_per_million FROM model_pricing WHERE model_id = 'custom-model'", [], |row| row.get::<_, String>(0)).unwrap(), "1.25");
        });
    }

    #[test]
    #[serial]
    fn creates_local_file_with_auto_sync_enabled_by_default() {
        with_test_home(|db, path| {
            let state = get_models_dev_sync_state(db).expect("sync state");
            assert!(path.exists());
            assert!(state.config.auto_sync_enabled);
            assert!(state.config.include_common_models);
            assert_eq!(state.config_path, path.display().to_string());

            let content = fs::read_to_string(path).expect("read pricing file");
            let file: ModelPricingFile = serde_json::from_str(&content).expect("parse file");
            assert!(file.models.is_empty());
        });
    }

    #[test]
    #[serial]
    fn existing_file_with_auto_sync_disabled_stays_disabled() {
        with_test_home(|db, path| {
            // Files written before the default flipped carry an explicit `false`.
            fs::create_dir_all(path.parent().expect("pricing file parent"))
                .expect("create config dir");
            fs::write(
                path,
                r#"{"version":1,"modelsDevSync":{"autoSyncEnabled":false}}"#,
            )
            .expect("write pricing file");

            let state = get_models_dev_sync_state(db).expect("sync state");
            assert!(!state.config.auto_sync_enabled);
            assert_eq!(state.config.source, ModelCatalogSource::ModelsDev);
        });
    }

    #[test]
    #[serial]
    fn persists_model_catalog_source_selection() {
        with_test_home(|db, path| {
            let config = ModelsDevSyncConfig {
                source: ModelCatalogSource::ModelInfoDev,
                ..ModelsDevSyncConfig::default()
            };
            save_models_dev_sync_config(db, config).expect("save source");

            let state = get_models_dev_sync_state(db).expect("reload source");
            assert_eq!(state.config.source, ModelCatalogSource::ModelInfoDev);

            let content = fs::read_to_string(path).expect("read pricing file");
            assert!(content.contains(r#""source": "modelinfo.dev""#));
        });
    }

    #[test]
    #[serial]
    fn unknown_or_null_catalog_source_falls_back_to_models_dev() {
        with_test_home(|db, path| {
            fs::create_dir_all(path.parent().expect("pricing file parent"))
                .expect("create config dir");

            for raw_source in ["null", r#""future-source""#] {
                fs::write(
                    path,
                    format!(r#"{{"version":1,"modelsDevSync":{{"source":{raw_source}}}}}"#),
                )
                .expect("write pricing file");

                let state = get_models_dev_sync_state(db).expect("load sync state");
                assert_eq!(state.config.source, ModelCatalogSource::ModelsDev);
            }
        });
    }

    #[test]
    #[serial]
    fn empty_override_file_does_not_roll_back_builtin_pricing_repairs() {
        with_test_home(|db, path| {
            get_models_dev_sync_state(db).expect("create override file");
            {
                let conn = db.conn.lock().expect("lock test database");
                assert_eq!(
                    conn.execute(
                        "UPDATE model_pricing
                         SET input_cost_per_million = '99'
                         WHERE model_id = 'claude-sonnet-5'",
                        [],
                    )
                    .expect("simulate built-in pricing repair"),
                    1
                );
            }

            assert_eq!(sync_local_model_pricing(db).expect("reload overrides"), 0);

            let conn = db.conn.lock().expect("lock test database");
            let input: String = conn
                .query_row(
                    "SELECT input_cost_per_million
                     FROM model_pricing WHERE model_id = 'claude-sonnet-5'",
                    [],
                    |row| row.get(0),
                )
                .expect("query repaired pricing");
            drop(conn);
            assert_eq!(input, "99");

            let content = fs::read_to_string(path).expect("read override file");
            let file: ModelPricingFile = serde_json::from_str(&content).expect("parse file");
            assert!(file.models.is_empty());
        });
    }

    #[test]
    #[serial]
    fn models_dev_batch_sync_overwrites_existing_manual_pricing() {
        with_test_home(|db, path| {
            let mut manual = sample_pricing();
            manual.input_cost_per_million = "9".to_string();
            manual.output_cost_per_million = "18".to_string();
            update_model_pricing(db, manual).expect("save manual pricing");

            let synced = sample_pricing();
            let success = ModelsDevSyncResult::Success {
                synced_at: 123,
                entries: vec![synced.clone()],
            };
            assert_eq!(
                record_models_dev_sync_result(db, ModelCatalogSource::ModelsDev, false, success)
                    .expect("sync models.dev pricing"),
                Some(1)
            );

            let conn = db.conn.lock().expect("lock test database");
            let input: String = conn
                .query_row(
                    "SELECT input_cost_per_million FROM model_pricing WHERE model_id = ?1",
                    params!["custom-model"],
                    |row| row.get(0),
                )
                .expect("query synced pricing");
            drop(conn);
            assert_eq!(input, synced.input_cost_per_million);

            let content = fs::read_to_string(path).expect("read pricing file");
            let file: ModelPricingFile = serde_json::from_str(&content).expect("parse file");
            let saved = file
                .models
                .iter()
                .find(|entry| entry.model_id == "custom-model")
                .expect("saved synced pricing");
            assert_eq!(saved, &synced);
        });
    }

    #[test]
    #[serial]
    fn catalog_sync_and_replay_preserve_mixed_case_manual_price() {
        with_test_home(|db, path| {
            let manual = ModelPricingInfo {
                model_id: "MiniMax-M9".into(),
                input_cost_per_million: "1".into(),
                ..sample_pricing()
            };
            let catalog = ModelPricingInfo {
                model_id: "minimax-m9".into(),
                input_cost_per_million: "5".into(),
                ..sample_pricing()
            };
            update_model_pricing(db, manual.clone()).unwrap();
            record_models_dev_sync_result(
                db,
                ModelCatalogSource::ModelsDev,
                false,
                ModelsDevSyncResult::Success {
                    synced_at: 123,
                    entries: vec![catalog.clone()],
                },
            )
            .unwrap();

            let file: ModelPricingFile = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
            assert_eq!(file.models, [manual, catalog]);
            let input_rate = || {
                let conn = db.conn.lock().unwrap();
                crate::services::usage_stats::find_model_pricing_row(&conn, "minimax-m9")
                    .unwrap()
                    .unwrap()
                    .0
            };
            assert_eq!(input_rate(), "1");
            assert_eq!(sync_local_model_pricing(db).unwrap(), 0);
            assert_eq!(input_rate(), "1");
        });
    }

    #[test]
    #[serial]
    fn batch_update_and_delete_are_persisted_to_local_file() {
        with_test_home(|db, path| {
            assert_eq!(
                record_models_dev_sync_result(
                    db,
                    ModelCatalogSource::ModelsDev,
                    false,
                    ModelsDevSyncResult::Success {
                        synced_at: 123,
                        entries: vec![sample_pricing()],
                    }
                )
                .expect("batch update"),
                Some(1)
            );
            let content = fs::read_to_string(path).expect("read pricing file");
            let file: ModelPricingFile = serde_json::from_str(&content).expect("parse file");
            assert!(file
                .models
                .iter()
                .any(|entry| entry.model_id == "custom-model"));

            delete_model_pricing(db, "custom-model").expect("delete pricing");
            let content = fs::read_to_string(path).expect("read updated file");
            let file: ModelPricingFile =
                serde_json::from_str(&content).expect("parse updated file");
            assert!(!file
                .models
                .iter()
                .any(|entry| entry.model_id == "custom-model"));
            assert!(file
                .deleted_model_ids
                .iter()
                .any(|entry| entry == "custom-model"));
        });
    }

    #[test]
    #[serial]
    fn reloads_manual_file_edits_and_deletion_tombstones() {
        with_test_home(|db, path| {
            get_models_dev_sync_state(db).expect("create pricing file");
            let content = fs::read_to_string(path).expect("read pricing file");
            let mut file: ModelPricingFile =
                serde_json::from_str(&content).expect("parse pricing file");
            file.models.push(sample_pricing());
            fs::write(
                path,
                serde_json::to_vec_pretty(&file).expect("serialize file"),
            )
            .expect("write manual edit");

            assert_eq!(sync_local_model_pricing(db).expect("reload file"), 1);
            {
                let conn = db.conn.lock().expect("lock test database");
                let input: String = conn
                    .query_row(
                        "SELECT input_cost_per_million FROM model_pricing WHERE model_id = ?1",
                        params!["custom-model"],
                        |row| row.get(0),
                    )
                    .expect("query manually added pricing");
                assert_eq!(input, "1.25");
            }

            let content = fs::read_to_string(path).expect("read updated pricing file");
            let mut file: ModelPricingFile =
                serde_json::from_str(&content).expect("parse updated pricing file");
            file.deleted_model_ids.push("custom-model".to_string());
            fs::write(
                path,
                serde_json::to_vec_pretty(&file).expect("serialize tombstone"),
            )
            .expect("write tombstone");

            assert_eq!(sync_local_model_pricing(db).expect("apply tombstone"), 1);
            let conn = db.conn.lock().expect("lock test database");
            let count: i64 = conn
                .query_row(
                    "SELECT COUNT(*) FROM model_pricing WHERE model_id = ?1",
                    params!["custom-model"],
                    |row| row.get(0),
                )
                .expect("query deleted pricing");
            assert_eq!(count, 0);
        });
    }

    #[test]
    #[serial]
    fn legacy_case_duplicates_keep_paid_rates_and_replay_once() {
        with_test_home(|db, _| {
            let mut paid = sample_pricing();
            paid.model_id = "Custom-Model".into();
            let zero = ModelPricingInfo {
                input_cost_per_million: "0.00".into(),
                output_cost_per_million: "0".into(),
                cache_read_cost_per_million: "0".into(),
                cache_creation_cost_per_million: "0".into(),
                ..sample_pricing()
            };
            let file = ModelPricingFile {
                models: vec![paid, zero],
                ..Default::default()
            };
            write_file_unlocked(&file).unwrap();

            // Both original spellings survive. Replaying them again changes nothing.
            assert_eq!(sync_local_model_pricing(db).unwrap(), 2);
            assert_eq!(sync_local_model_pricing(db).unwrap(), 0);
            let conn = db.conn.lock().unwrap();
            let rate = crate::services::usage_stats::find_model_pricing_row(&conn, "custom-model")
                .unwrap()
                .unwrap();
            assert_eq!(rate.0, "1.25");
        });
    }

    #[test]
    #[serial]
    fn deleting_mixed_case_override_survives_builtin_reseeding() {
        with_test_home(|db, _| {
            delete_model_pricing(db, "qwen4-max").unwrap();
            let mut manual = sample_pricing();
            manual.model_id = "Qwen4-Max".into();
            update_model_pricing(db, manual.clone()).unwrap();
            // Simulate the same override saved before case-insensitive tombstone cleanup.
            write_file_unlocked(&ModelPricingFile {
                models: vec![manual],
                deleted_model_ids: vec!["qwen4-max".into()],
                ..Default::default()
            })
            .unwrap();
            db.ensure_model_pricing_seeded().unwrap();
            assert_eq!(sync_local_model_pricing(db).unwrap(), 1);
            {
                let conn = db.conn.lock().unwrap();
                let rate = crate::services::usage_stats::find_model_pricing_row(&conn, "qwen4-max")
                    .unwrap()
                    .unwrap();
                assert_eq!(rate.0, "1.25");
            }
            delete_model_pricing(db, "Qwen4-Max").unwrap();
            db.ensure_model_pricing_seeded().unwrap();
            sync_local_model_pricing(db).unwrap();
            let conn = db.conn.lock().unwrap();
            assert!(
                crate::services::usage_stats::find_model_pricing_row(&conn, "qwen4-max")
                    .unwrap()
                    .is_none()
            );
        });
    }

    #[test]
    #[serial]
    fn delete_model_pricing_preserves_differently_cased_sibling() {
        with_test_home(|db, path| {
            let manual = ModelPricingInfo {
                model_id: "MiniMax-M9".into(),
                input_cost_per_million: "1".into(),
                ..sample_pricing()
            };
            let catalog = ModelPricingInfo {
                model_id: "minimax-m9".into(),
                input_cost_per_million: "5".into(),
                ..sample_pricing()
            };
            let sync_catalog = || {
                record_models_dev_sync_result(
                    db,
                    ModelCatalogSource::ModelsDev,
                    false,
                    ModelsDevSyncResult::Success {
                        synced_at: 123,
                        entries: vec![catalog.clone()],
                    },
                )
                .unwrap();
            };
            let input_rate = || {
                let conn = db.conn.lock().unwrap();
                crate::services::usage_stats::find_model_pricing_row(&conn, "minimax-m9")
                    .unwrap()
                    .unwrap()
                    .0
            };

            // Deleting the synced lowercase row keeps the manual mixed-case price.
            update_model_pricing(db, manual.clone()).unwrap();
            sync_catalog();
            delete_model_pricing(db, "minimax-m9").unwrap();
            let file: ModelPricingFile = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
            assert_eq!(file.models, [manual]);
            assert_eq!(file.deleted_model_ids, ["minimax-m9"]);
            assert_eq!(input_rate(), "1");

            // Deleting the manual mixed-case row falls back to the synced lowercase price.
            sync_catalog();
            delete_model_pricing(db, "MiniMax-M9").unwrap();
            let file: ModelPricingFile = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
            assert_eq!(file.models, [catalog]);
            assert_eq!(file.deleted_model_ids, ["MiniMax-M9"]);
            assert_eq!(input_rate(), "5");
        });
    }

    #[test]
    #[serial]
    fn legacy_mixed_case_tombstone_preserves_builtin_pricing_on_upgrade() {
        with_test_home(|db, path| {
            let builtin = {
                let conn = db.conn.lock().unwrap();
                crate::services::usage_stats::find_model_pricing_row(&conn, "glm-5.3")
                    .unwrap()
                    .expect("built-in glm-5.3 exists")
            };
            write_file_unlocked(&ModelPricingFile {
                deleted_model_ids: vec!["GLM-5.3".into()],
                ..Default::default()
            })
            .unwrap();

            assert_eq!(sync_local_model_pricing(db).unwrap(), 0);
            db.ensure_model_pricing_seeded().unwrap();
            assert_eq!(sync_local_model_pricing(db).unwrap(), 0);

            let conn = db.conn.lock().unwrap();
            assert_eq!(
                crate::services::usage_stats::find_model_pricing_row(&conn, "glm-5.3").unwrap(),
                Some(builtin)
            );
            drop(conn);

            let file: ModelPricingFile = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
            assert_eq!(file.deleted_model_ids, ["GLM-5.3"]);
        });
    }

    #[test]
    #[serial]
    fn repeated_seeded_tombstone_deletion_does_not_backfill_unrelated_usage() {
        with_test_home(|db, _path| {
            get_models_dev_sync_state(db).expect("create override file");
            {
                let conn = db.conn.lock().expect("lock test database");
                conn.execute(
                    "INSERT INTO proxy_request_logs (
                        request_id, provider_id, app_type, model, request_model,
                        input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
                        input_cost_usd, output_cost_usd, cache_read_cost_usd,
                        cache_creation_cost_usd, total_cost_usd, latency_ms,
                        status_code, created_at, data_source
                    ) VALUES (
                        'pending-cost', 'test-provider', 'codex', 'gpt-5', 'gpt-5',
                        1000000, 0, 0, 0, '0', '0', '0', '0', '0', 100, 200, 1, 'proxy'
                    )",
                    [],
                )
                .expect("insert zero-cost usage");
            }

            delete_model_pricing(db, "claude-sonnet-5").expect("create tombstone");
            db.ensure_model_pricing_seeded()
                .expect("reseed built-in pricing");
            assert_eq!(sync_local_model_pricing(db).expect("apply tombstone"), 1);

            let conn = db.conn.lock().expect("lock test database");
            let deleted_count: i64 = conn
                .query_row(
                    "SELECT COUNT(*) FROM model_pricing
                     WHERE model_id = 'claude-sonnet-5'",
                    [],
                    |row| row.get(0),
                )
                .expect("query tombstoned pricing");
            let total_cost: f64 = conn
                .query_row(
                    "SELECT CAST(total_cost_usd AS REAL)
                     FROM proxy_request_logs WHERE request_id = 'pending-cost'",
                    [],
                    |row| row.get(0),
                )
                .expect("query pending usage cost");
            assert_eq!(deleted_count, 0);
            assert_eq!(total_cost, 0.0);
        });
    }

    #[test]
    #[serial]
    fn recording_sync_result_preserves_user_selection_and_switches() {
        with_test_home(|db, _path| {
            let config = ModelsDevSyncConfig {
                source: ModelCatalogSource::ModelInfoDev,
                auto_sync_enabled: false,
                include_common_models: false,
                selected_model_keys: vec!["relay/custom-model".to_string()],
                excluded_common_model_keys: vec!["openai/gpt-5".to_string()],
                last_sync_at: Some(123),
                last_sync_error: Some("old error".to_string()),
            };
            save_models_dev_sync_config(db, config.clone()).expect("save sync config");

            let success = || ModelsDevSyncResult::Success {
                synced_at: 456,
                entries: Vec::new(),
            };
            assert_eq!(
                record_models_dev_sync_result(db, config.source, false, success()).unwrap(),
                None
            );
            assert_eq!(get_models_dev_sync_state(db).unwrap().config, config);
            assert_eq!(
                record_models_dev_sync_result(db, config.source, true, success())
                    .expect("record success"),
                Some(0)
            );
            let state = get_models_dev_sync_state(db).expect("read sync state");
            assert_eq!(state.config.source, config.source);
            assert_eq!(state.config.auto_sync_enabled, config.auto_sync_enabled);
            assert_eq!(
                state.config.include_common_models,
                config.include_common_models
            );
            assert_eq!(state.config.selected_model_keys, config.selected_model_keys);
            assert_eq!(
                state.config.excluded_common_model_keys,
                config.excluded_common_model_keys
            );
            assert_eq!(state.config.last_sync_at, Some(456));
            assert_eq!(state.config.last_sync_error, None);

            let failure = ModelsDevSyncResult::Failure {
                error: "offline".into(),
            };
            record_models_dev_sync_result(db, config.source, true, failure)
                .expect("record failure");
            let state = get_models_dev_sync_state(db).expect("read failure state");
            assert_eq!(state.config.last_sync_at, Some(456));
            assert_eq!(state.config.last_sync_error.as_deref(), Some("offline"));
        });
    }

    #[test]
    #[serial]
    fn switched_catalog_rejects_prices_and_outcomes_from_the_previous_source() {
        with_test_home(|db, path| {
            let config = ModelsDevSyncConfig {
                source: ModelCatalogSource::ModelInfoDev,
                ..Default::default()
            };
            save_models_dev_sync_config(db, config.clone()).unwrap();
            let original = fs::read(path).unwrap();
            let success = || ModelsDevSyncResult::Success {
                synced_at: 456,
                entries: vec![sample_pricing()],
            };
            let failure = ModelsDevSyncResult::Failure {
                error: "offline".into(),
            };
            for result in [success(), failure] {
                assert_eq!(
                    record_models_dev_sync_result(db, ModelCatalogSource::ModelsDev, true, result)
                        .unwrap(),
                    None,
                );
                assert_eq!(fs::read(path).unwrap(), original);
            }
            let count = || {
                db.conn
                    .lock()
                    .unwrap()
                    .query_row(
                        "SELECT count(*) FROM model_pricing WHERE model_id = 'custom-model'",
                        [],
                        |row| row.get::<_, i64>(0),
                    )
                    .unwrap()
            };
            assert_eq!(count(), 0);
            assert_eq!(
                record_models_dev_sync_result(db, config.source, false, success()).unwrap(),
                Some(1)
            );
            assert_eq!(count(), 1);
            let file: ModelPricingFile = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
            assert_eq!(file.models, vec![sample_pricing()]);
            assert_eq!(file.models_dev_sync.last_sync_at, Some(456));
        });
    }

    #[test]
    fn models_dev_size_cap_rejects_oversized_content_length() {
        assert!(!is_models_dev_response_too_large(
            MODELS_DEV_MAX_RESPONSE_BYTES
        ));
        assert!(is_models_dev_response_too_large(
            MODELS_DEV_MAX_RESPONSE_BYTES + 1
        ));
    }

    #[test]
    fn models_dev_size_cap_enforced_while_streaming() {
        let mut buf = Vec::with_capacity(MODELS_DEV_MAX_RESPONSE_BYTES);
        buf.resize(MODELS_DEV_MAX_RESPONSE_BYTES - 1, 0);
        assert!(append_models_dev_chunk(&mut buf, &[1]).is_ok());
        assert_eq!(buf.len(), MODELS_DEV_MAX_RESPONSE_BYTES);
        // 超过上限时 chunk 仍被追加，调用方才能报告真实的累计字节数
        assert!(append_models_dev_chunk(&mut buf, &[1]).is_err());
        assert_eq!(buf.len(), MODELS_DEV_MAX_RESPONSE_BYTES + 1);
    }

    #[test]
    fn models_dev_decode_passes_through_plain_body() {
        let body = br#"{"schema_version":1}"#.to_vec();
        let decoded =
            decode_models_dev_body(None, body.clone(), "models.dev").expect("pass through");
        assert_eq!(decoded, body);
    }

    #[test]
    fn models_dev_decode_gunzips_response() {
        let payload = br#"{"schema_version":1}"#;
        let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        std::io::Write::write_all(&mut encoder, payload).expect("gzip encode");
        let compressed = encoder.finish().expect("finish gzip");

        let decoded =
            decode_models_dev_body(Some("gzip"), compressed, "models.dev").expect("gunzip");
        assert_eq!(decoded, payload);
    }

    #[test]
    fn models_dev_decode_rejects_unsupported_encoding() {
        // 不能把压缩字节当 JSON 透传给前端
        let err = decode_models_dev_body(Some("snappy"), vec![0, 1, 2], "models.dev")
            .expect_err("reject");
        assert!(err.contains("Unsupported models.dev content-encoding"));
    }

    #[test]
    fn models_dev_decode_rejects_decompressed_bomb() {
        // 请求声明了 gzip，解压输出必须同样受 32MB 上限约束
        let payload = vec![0u8; MODELS_DEV_MAX_RESPONSE_BYTES + 1];
        let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        std::io::Write::write_all(&mut encoder, &payload).expect("gzip encode");
        let compressed = encoder.finish().expect("finish gzip");

        let err =
            decode_models_dev_body(Some("gzip"), compressed, "models.dev").expect_err("too large");
        assert!(err.contains("Failed to decompress models.dev response"));
    }

    #[test]
    #[serial]
    fn update_model_pricing_backfills_raw_prefixed_and_colon_tagged_logs() {
        with_test_home(|db, _path| {
            {
                let conn = db.conn.lock().expect("lock test database");
                for (req_id, model) in [
                    ("req-raw-slash", "kimi/kimi-1218-preview"),
                    ("req-raw-colon", "qwen3:32b"),
                ] {
                    conn.execute(
                        "INSERT INTO proxy_request_logs (
                            request_id, provider_id, app_type, model, request_model,
                            input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
                            input_cost_usd, output_cost_usd, cache_read_cost_usd,
                            cache_creation_cost_usd, total_cost_usd, latency_ms,
                            status_code, created_at, data_source
                        ) VALUES (
                            ?1, 'test-provider', 'kimi', ?2, ?2,
                            1000000, 500000, 0, 0,
                            '0', '0', '0', '0', '0', 100, 200, 1, 'kimi_session'
                        )",
                        params![req_id, model],
                    )
                    .expect("insert unpriced raw model log");
                }
            }

            crate::usage_events::take_test_notify_count();
            update_model_pricing(
                db,
                ModelPricingInfo {
                    model_id: "kimi/kimi-1218-preview".to_string(),
                    display_name: "Kimi 1218 Preview".to_string(),
                    input_cost_per_million: "1".to_string(),
                    output_cost_per_million: "4".to_string(),
                    cache_read_cost_per_million: "0".to_string(),
                    cache_creation_cost_per_million: "0".to_string(),
                },
            )
            .expect("save slash pricing");
            assert_eq!(crate::usage_events::take_test_notify_count(), 1);

            update_model_pricing(
                db,
                ModelPricingInfo {
                    model_id: "qwen3:32b".to_string(),
                    display_name: "Qwen3 32B".to_string(),
                    input_cost_per_million: "2".to_string(),
                    output_cost_per_million: "6".to_string(),
                    cache_read_cost_per_million: "0".to_string(),
                    cache_creation_cost_per_million: "0".to_string(),
                },
            )
            .expect("save colon pricing");
            assert_eq!(crate::usage_events::take_test_notify_count(), 1);

            let conn = db.conn.lock().expect("lock test database");
            let slash_total: String = conn
                .query_row(
                    "SELECT total_cost_usd FROM proxy_request_logs WHERE request_id = 'req-raw-slash'",
                    [],
                    |row| row.get(0),
                )
                .expect("query slash total");
            let colon_total: String = conn
                .query_row(
                    "SELECT total_cost_usd FROM proxy_request_logs WHERE request_id = 'req-raw-colon'",
                    [],
                    |row| row.get(0),
                )
                .expect("query colon total");
            assert_eq!(slash_total, "3.000000");
            assert_eq!(colon_total, "5.000000");
        });
    }

    #[test]
    #[serial]
    fn update_model_pricing_replaces_case_variant_zero_cost_row_and_backfills() {
        with_test_home(|db, path| {
            {
                let conn = db.conn.lock().expect("lock test database");
                conn.execute(
                    "INSERT INTO model_pricing (
                        model_id, display_name, input_cost_per_million, output_cost_per_million,
                        cache_read_cost_per_million, cache_creation_cost_per_million
                    ) VALUES ('custom-case-flash', 'Zero', '0', '0', '0', '0')",
                    [],
                )
                .expect("insert lowercase zero-cost row");
                conn.execute(
                    "INSERT INTO proxy_request_logs (
                        request_id, provider_id, app_type, model, request_model,
                        input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
                        input_cost_usd, output_cost_usd, cache_read_cost_usd,
                        cache_creation_cost_usd, total_cost_usd, latency_ms,
                        status_code, created_at, data_source
                    ) VALUES (
                        'req-case-dup', 'test-provider', 'claude', 'Custom-Case-Flash', 'Custom-Case-Flash',
                        1000000, 0, 0, 0, '0', '0', '0', '0', '0', 100, 200, 1, 'proxy'
                    )",
                    [],
                )
                .expect("insert unpriced mixed-case log");
            }

            // 先写一条小写覆盖记录到文件，确保文件侧也做大小写去重
            update_model_pricing(
                db,
                ModelPricingInfo {
                    model_id: "custom-case-flash".to_string(),
                    display_name: "Zero".to_string(),
                    input_cost_per_million: "0".to_string(),
                    output_cost_per_million: "0".to_string(),
                    cache_read_cost_per_million: "0".to_string(),
                    cache_creation_cost_per_million: "0".to_string(),
                },
            )
            .expect("seed lowercase override");

            crate::usage_events::take_test_notify_count();
            update_model_pricing(
                db,
                ModelPricingInfo {
                    model_id: "Custom-Case-Flash".to_string(),
                    display_name: "Custom Case Flash".to_string(),
                    input_cost_per_million: "1.5".to_string(),
                    output_cost_per_million: "3".to_string(),
                    cache_read_cost_per_million: "0".to_string(),
                    cache_creation_cost_per_million: "0".to_string(),
                },
            )
            .expect("replace with mixed-case pricing");
            assert_eq!(crate::usage_events::take_test_notify_count(), 1);

            let conn = db.conn.lock().expect("lock test database");
            let count: i64 = conn
                .query_row(
                    "SELECT COUNT(*) FROM model_pricing WHERE model_id = 'custom-case-flash' COLLATE NOCASE",
                    [],
                    |row| row.get(0),
                )
                .expect("count case-insensitive rows");
            assert_eq!(count, 1);
            let stored_id: String = conn
                .query_row(
                    "SELECT model_id FROM model_pricing WHERE model_id = 'custom-case-flash' COLLATE NOCASE",
                    [],
                    |row| row.get(0),
                )
                .expect("query stored id");
            assert_eq!(stored_id, "Custom-Case-Flash");
            let total_cost: String = conn
                .query_row(
                    "SELECT total_cost_usd FROM proxy_request_logs WHERE request_id = 'req-case-dup'",
                    [],
                    |row| row.get(0),
                )
                .expect("query backfilled cost");
            assert_eq!(total_cost, "1.500000");
            drop(conn);

            let file: ModelPricingFile =
                serde_json::from_slice(&fs::read(path).expect("read pricing file"))
                    .expect("parse pricing file");
            let matching_file_rows: Vec<_> = file
                .models
                .iter()
                .filter(|entry| entry.model_id.eq_ignore_ascii_case("custom-case-flash"))
                .collect();
            assert_eq!(matching_file_rows.len(), 1);
            assert_eq!(matching_file_rows[0].model_id, "Custom-Case-Flash");
        });
    }
}
