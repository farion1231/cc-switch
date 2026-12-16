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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelsDevSyncConfig {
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

/// 写入一条模型定价，返回是否真的改动了**价格**。
///
/// `display_name` 每次同步都会跟着 models.dev 的文案变，所以它不参与变更判定：
/// 否则每次自动同步都会把「改名」当成「改价」，让所有历史用量行白做一遍
/// 清零＋重算。返回 0 表示价格四项都没变，调用方据此跳过重算。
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
            WHERE input_cost_per_million <> excluded.input_cost_per_million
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

/// Persist only the outcome of a models.dev sync. Keeping this separate from
/// `save_models_dev_sync_config` prevents a slow startup fetch from restoring
/// stale switches or model selections that the user changed in the meantime.
pub fn record_models_dev_sync_result(
    db: &Database,
    synced_at: Option<i64>,
    error: Option<String>,
) -> Result<(), AppError> {
    sync_local_model_pricing(db)?;
    let _file_guard = crate::sync_utils::lock_file_operation(file_lock());
    let mut file = load_or_create_file_unlocked()?;
    if let Some(synced_at) = synced_at {
        file.models_dev_sync.last_sync_at = Some(synced_at);
    }
    file.models_dev_sync.last_sync_error = error;
    file.models_dev_sync = normalize_sync_config(file.models_dev_sync);
    write_file_unlocked(&file)
}

const MODELS_DEV_API_URL: &str = "https://models.dev/api.json";
/// 整次请求（含读完响应体）的上限。gzip 后约 600KB，但跨境链路或代理慢时 15s 读不完，
/// 读到一半超时 reqwest 只报「error decoding response body」（#9262），所以放宽到 60s。
const MODELS_DEV_FETCH_TIMEOUT_SECS: u64 = 60;
/// 响应大小上限：models.dev api.json 实际几 MB，超限视为异常响应
const MODELS_DEV_MAX_RESPONSE_BYTES: usize = 32 * 1024 * 1024;

/// 校验 models.dev 响应大小是否超限
fn is_models_dev_response_too_large(len: usize) -> bool {
    len > MODELS_DEV_MAX_RESPONSE_BYTES
}

/// 拉取 models.dev 数据（api.json），定价同步与表单的模型参数补全共用。
///
/// 必须走全局代理客户端：WebView 直连只跟随系统代理，代理环境下会超时。
/// 全局客户端为透传禁用了自动解压，须显式声明 gzip——否则 5.9MB 的 api.json
/// 原样传输，代理环境下很容易在读响应体时超时。
/// 返回解压后的 JSON 字符串，由前端解析为 ModelsDevResponse。
pub async fn fetch_models_dev() -> Result<String, String> {
    let client = crate::proxy::http_client::get();
    let mut response = client
        .get(MODELS_DEV_API_URL)
        .header(reqwest::header::ACCEPT_ENCODING, "gzip")
        .timeout(Duration::from_secs(MODELS_DEV_FETCH_TIMEOUT_SECS))
        .send()
        .await
        .map_err(|error| {
            format!(
                "Request to models.dev failed: {}",
                crate::proxy::error::describe_reqwest_error(error)
            )
        })?;

    let status = response.status();
    if !status.is_success() {
        return Err(format!("models.dev returned HTTP {status}"));
    }

    let encoding = crate::proxy::content_encoding::get_content_encoding(response.headers());

    if let Some(len) = response.content_length() {
        if is_models_dev_response_too_large(len as usize) {
            return Err(format!(
                "models.dev response too large: {len} bytes (max {MODELS_DEV_MAX_RESPONSE_BYTES})"
            ));
        }
    }

    let mut buf: Vec<u8> = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|error| {
        format!(
            "Failed to read models.dev response: {}",
            crate::proxy::error::describe_reqwest_error(error)
        )
    })? {
        if append_models_dev_chunk(&mut buf, &chunk).is_err() {
            return Err(format!(
                "models.dev response too large: {} bytes (max {MODELS_DEV_MAX_RESPONSE_BYTES})",
                buf.len()
            ));
        }
    }

    let body = decode_models_dev_body(encoding.as_deref(), buf)?;
    Ok(String::from_utf8_lossy(&body).into_owned())
}

/// 按响应声明的 content-encoding 解压 models.dev 响应体，解压输出同样受
/// `MODELS_DEV_MAX_RESPONSE_BYTES` 约束。请求只声明了 gzip，出现不支持的
/// 编码时直接报错，不能把压缩字节当 JSON 交给前端。
fn decode_models_dev_body(encoding: Option<&str>, body: Vec<u8>) -> Result<Vec<u8>, String> {
    let Some(encoding) = encoding else {
        return Ok(body);
    };
    match crate::proxy::content_encoding::decompress_body_with_limit(
        encoding,
        &body,
        MODELS_DEV_MAX_RESPONSE_BYTES,
    ) {
        Ok(decompressed) => decompressed
            .ok_or_else(|| format!("Unsupported models.dev content-encoding: {encoding}")),
        Err(error) => Err(format!("Failed to decompress models.dev response: {error}")),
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

fn update_model_pricing_batch_inner(
    db: &Database,
    entries: Vec<ModelPricingInfo>,
    backfill_all: bool,
) -> Result<usize, AppError> {
    if entries.is_empty() {
        return Ok(0);
    }
    let mut normalized = BTreeMap::new();
    for entry in entries {
        let entry = normalize_pricing(entry)?;
        normalized.insert(entry.model_id.clone(), entry);
    }
    let entries = normalized.into_values().collect::<Vec<_>>();
    let model_ids = entries
        .iter()
        .map(|entry| entry.model_id.clone())
        .collect::<Vec<_>>();

    sync_local_model_pricing(db)?;
    let (changed, repriced_model_ids) = {
        let _file_guard = crate::sync_utils::lock_file_operation(file_lock());
        let mut file = load_or_create_file_unlocked()?;
        let mut file_models = file
            .models
            .into_iter()
            .map(|entry| (entry.model_id.clone(), entry))
            .collect::<BTreeMap<_, _>>();
        let updated_ids = entries
            .iter()
            .map(|entry| entry.model_id.clone())
            .collect::<BTreeSet<_>>();
        for entry in &entries {
            file_models.insert(entry.model_id.clone(), entry.clone());
        }
        file.models = file_models.into_values().collect();
        file.deleted_model_ids
            .retain(|model_id| !updated_ids.contains(model_id));

        let mut conn = lock_conn!(db.conn);
        let transaction = conn.transaction()?;
        let mut changed = 0;
        let mut repriced_model_ids = Vec::new();
        for entry in &entries {
            let updated = upsert_pricing(&transaction, entry)?;
            if updated > 0 {
                repriced_model_ids.push(entry.model_id.clone());
            }
            changed += updated;
        }
        crate::mcode_config::write_and_commit(
            &model_pricing_file_path(),
            || write_file_unlocked(&file),
            || transaction.commit().map_err(AppError::from),
        )?;
        (changed, repriced_model_ids)
    };

    if changed > 0 {
        if backfill_all {
            // models.dev 批量同步改价后，历史行可能仍带着启动回填按旧价固化的
            // 成本；零成本回填碰不到它们，必须先清零再按新价补回。
            for model_id in &repriced_model_ids {
                if let Err(error) = db.reprice_usage_costs_for_model(model_id) {
                    log::warn!("模型改价后重算历史用量成本失败 (model_id={model_id}): {error}");
                }
            }
            if let Err(error) = db.backfill_missing_usage_costs() {
                log::warn!("批量更新模型定价后回填历史用量成本失败: {error}");
            }
        } else {
            for model_id in model_ids {
                if let Err(error) = db.backfill_missing_usage_costs_for_model(&model_id) {
                    log::warn!("模型定价更新后回填历史用量成本失败 (model_id={model_id}): {error}");
                }
            }
        }
    }
    Ok(changed)
}

pub fn update_model_pricing(db: &Database, entry: ModelPricingInfo) -> Result<usize, AppError> {
    update_model_pricing_batch_inner(db, vec![entry], false)
}

pub fn update_model_pricing_batch(
    db: &Database,
    entries: Vec<ModelPricingInfo>,
) -> Result<usize, AppError> {
    update_model_pricing_batch_inner(db, entries, true)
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
                .commit_hook(Some(move || fs::read(&checked_path).unwrap() != expected));
            let mut changed = sample_pricing();
            changed.input_cost_per_million = "9".into();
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
            update_model_pricing_batch(db, vec![synced.clone()]).expect("sync models.dev pricing");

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
    fn batch_update_and_delete_are_persisted_to_local_file() {
        with_test_home(|db, path| {
            assert_eq!(
                update_model_pricing_batch(db, vec![sample_pricing()]).expect("batch update"),
                1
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
                auto_sync_enabled: false,
                include_common_models: false,
                selected_model_keys: vec!["relay/custom-model".to_string()],
                excluded_common_model_keys: vec!["openai/gpt-5".to_string()],
                last_sync_at: Some(123),
                last_sync_error: Some("old error".to_string()),
            };
            save_models_dev_sync_config(db, config.clone()).expect("save sync config");

            record_models_dev_sync_result(db, Some(456), None).expect("record success");
            let state = get_models_dev_sync_state(db).expect("read sync state");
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

            record_models_dev_sync_result(db, None, Some("offline".to_string()))
                .expect("record failure");
            let state = get_models_dev_sync_state(db).expect("read failure state");
            assert_eq!(state.config.last_sync_at, Some(456));
            assert_eq!(state.config.last_sync_error.as_deref(), Some("offline"));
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
        let decoded = decode_models_dev_body(None, body.clone()).expect("pass through");
        assert_eq!(decoded, body);
    }

    #[test]
    fn models_dev_decode_gunzips_response() {
        let payload = br#"{"schema_version":1}"#;
        let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        std::io::Write::write_all(&mut encoder, payload).expect("gzip encode");
        let compressed = encoder.finish().expect("finish gzip");

        let decoded = decode_models_dev_body(Some("gzip"), compressed).expect("gunzip");
        assert_eq!(decoded, payload);
    }

    #[test]
    fn models_dev_decode_rejects_unsupported_encoding() {
        // 不能把压缩字节当 JSON 透传给前端
        let err = decode_models_dev_body(Some("snappy"), vec![0, 1, 2]).expect_err("reject");
        assert!(err.contains("Unsupported models.dev content-encoding"));
    }

    #[test]
    fn models_dev_decode_rejects_decompressed_bomb() {
        // 请求声明了 gzip，解压输出必须同样受 32MB 上限约束
        let payload = vec![0u8; MODELS_DEV_MAX_RESPONSE_BYTES + 1];
        let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        std::io::Write::write_all(&mut encoder, &payload).expect("gzip encode");
        let compressed = encoder.finish().expect("finish gzip");

        let err = decode_models_dev_body(Some("gzip"), compressed).expect_err("too large");
        assert!(err.contains("Failed to decompress models.dev response"));
    }

    // ---- 改价重算 ------------------------------------------------------------
    //
    // 这批测试锁住「models.dev 同步改价后历史行按新价重算」的行为：
    // 启动回填按旧价固化的成本，必须在改价后清零重算，否则永久停留在旧价。

    /// 插入一条零成本用量行，交给回填按当时的定价算成本。
    fn insert_usage_row(
        conn: &rusqlite::Connection,
        request_id: &str,
        model: &str,
        data_source: &str,
    ) -> usize {
        conn.execute(
            "INSERT INTO proxy_request_logs (
                request_id, provider_id, app_type, model, request_model,
                input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
                input_cost_usd, output_cost_usd, cache_read_cost_usd,
                cache_creation_cost_usd, total_cost_usd, latency_ms,
                status_code, created_at, data_source
            ) VALUES (
                ?1, 'test-provider', 'claude', ?2, ?2,
                1000000, 1000000, 500000, 250000, '0', '0', '0', '0', '0', 100, 200, 1, ?3
            )",
            params![request_id, model, data_source],
        )
        .expect("insert usage row")
    }

    fn usage_costs(conn: &rusqlite::Connection, request_id: &str) -> String {
        conn.query_row(
            "SELECT input_cost_usd, output_cost_usd, cache_read_cost_usd,
                    cache_creation_cost_usd, total_cost_usd
             FROM proxy_request_logs WHERE request_id = ?1",
            params![request_id],
            |row| {
                Ok(format!(
                    "{},{},{},{},{}",
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, String>(4)?
                ))
            },
        )
        .expect("query usage costs")
    }

    /// v2 定价：v1 的每一项都不同，确保重算真的换了价而不是碰巧相同。
    fn repriced_pricing() -> ModelPricingInfo {
        ModelPricingInfo {
            model_id: "custom-model".to_string(),
            display_name: "Custom Model".to_string(),
            input_cost_per_million: "4".to_string(),
            output_cost_per_million: "8".to_string(),
            cache_read_cost_per_million: "0.2".to_string(),
            cache_creation_cost_per_million: "3".to_string(),
        }
    }

    // sample_pricing() = 1.25/5/0.1/1.5 百万价 × (1M,1M,0.5M,0.25M) tokens
    const V1_COSTS: &str = "1.250000,5.000000,0.050000,0.375000,6.675000";
    // repriced_pricing() = 4/8/0.2/3
    const V2_COSTS: &str = "4.000000,8.000000,0.100000,0.750000,12.850000";

    #[test]
    #[serial]
    fn batch_reprice_recalculates_history_rows_at_new_price() {
        with_test_home(|db, _path| {
            {
                let conn = db.conn.lock().expect("lock test database");
                insert_usage_row(&conn, "reprice-target", "custom-model", "proxy");
            }
            // 启动回填语义：先按旧价把零成本行固化成成本。
            update_model_pricing(db, sample_pricing()).expect("seed v1 pricing");
            {
                let conn = db.conn.lock().expect("lock test database");
                assert_eq!(usage_costs(&conn, "reprice-target"), V1_COSTS);
            }

            // models.dev 批量同步改价：历史行必须按新价重算。
            assert_eq!(
                update_model_pricing_batch(db, vec![repriced_pricing()]).expect("batch reprice"),
                1
            );
            let conn = db.conn.lock().expect("lock test database");
            assert_eq!(usage_costs(&conn, "reprice-target"), V2_COSTS);
        });
    }

    #[test]
    #[serial]
    fn batch_reprice_leaves_unchanged_models_untouched() {
        with_test_home(|db, _path| {
            let steady = ModelPricingInfo {
                model_id: "steady-model".to_string(),
                display_name: "Steady Model".to_string(),
                input_cost_per_million: "1.25".to_string(),
                output_cost_per_million: "5".to_string(),
                cache_read_cost_per_million: "0.1".to_string(),
                cache_creation_cost_per_million: "1.5".to_string(),
            };
            {
                let conn = db.conn.lock().expect("lock test database");
                insert_usage_row(&conn, "reprice-target", "custom-model", "proxy");
                insert_usage_row(&conn, "steady-row", "steady-model", "proxy");
            }
            update_model_pricing_batch(db, vec![sample_pricing(), steady.clone()])
                .expect("seed batch v1");
            {
                let conn = db.conn.lock().expect("lock test database");
                assert_eq!(usage_costs(&conn, "reprice-target"), V1_COSTS);
                assert_eq!(usage_costs(&conn, "steady-row"), V1_COSTS);
            }

            // steady 的价格原样重发：upsert 判定未变化，不得触发重算。
            update_model_pricing_batch(db, vec![repriced_pricing(), steady])
                .expect("batch with unchanged steady");
            let conn = db.conn.lock().expect("lock test database");
            assert_eq!(usage_costs(&conn, "reprice-target"), V2_COSTS);
            assert_eq!(usage_costs(&conn, "steady-row"), V1_COSTS);
        });
    }

    #[test]
    #[serial]
    fn display_name_only_change_does_not_trigger_reprice() {
        with_test_home(|db, _path| {
            {
                let conn = db.conn.lock().expect("lock test database");
                insert_usage_row(&conn, "rename-target", "custom-model", "proxy");
            }
            update_model_pricing(db, sample_pricing()).expect("seed v1 pricing");
            {
                let conn = db.conn.lock().expect("lock test database");
                assert_eq!(usage_costs(&conn, "rename-target"), V1_COSTS);
            }

            // models.dev 只改了展示名：价格没变，历史成本必须原样保留。
            let mut renamed = sample_pricing();
            renamed.display_name = "Custom Model (renamed)".to_string();
            assert_eq!(
                update_model_pricing_batch(db, vec![renamed]).expect("batch rename"),
                0
            );
            let conn = db.conn.lock().expect("lock test database");
            assert_eq!(usage_costs(&conn, "rename-target"), V1_COSTS);
        });
    }

    #[test]
    #[serial]
    fn manual_single_price_edit_keeps_existing_costs() {
        with_test_home(|db, _path| {
            {
                let conn = db.conn.lock().expect("lock test database");
                insert_usage_row(&conn, "manual-target", "custom-model", "proxy");
            }
            update_model_pricing(db, sample_pricing()).expect("seed v1 pricing");

            // 手动单条改价行为不变：只补零成本行，已有成本分毫不动。
            update_model_pricing(db, repriced_pricing()).expect("manual reprice");
            let conn = db.conn.lock().expect("lock test database");
            assert_eq!(usage_costs(&conn, "manual-target"), V1_COSTS);
        });
    }

    #[test]
    #[serial]
    fn deleting_pricing_does_not_touch_existing_costs() {
        with_test_home(|db, _path| {
            {
                let conn = db.conn.lock().expect("lock test database");
                insert_usage_row(&conn, "delete-target", "custom-model", "proxy");
            }
            update_model_pricing(db, sample_pricing()).expect("seed v1 pricing");
            {
                let conn = db.conn.lock().expect("lock test database");
                assert_eq!(usage_costs(&conn, "delete-target"), V1_COSTS);
            }

            delete_model_pricing(db, "custom-model").expect("delete pricing");
            let conn = db.conn.lock().expect("lock test database");
            assert_eq!(usage_costs(&conn, "delete-target"), V1_COSTS);
        });
    }

    #[test]
    #[serial]
    fn batch_reprice_preserves_provider_reported_costs() {
        // 会话导入器可能写入上游自带费用，改价重算不能把它们清零后用本地
        // 定价覆盖。覆盖范围见 usage_stats::PROVIDER_REPORTED_COST_SOURCES。
        with_test_home(|db, _path| {
            {
                let conn = db.conn.lock().expect("lock test database");
                // 普通代理行：本地计价 → 参与重算。
                insert_usage_row(&conn, "proxy-target", "custom-model", "proxy");
                // 五个可能带上游账单的会话来源，逐一验证被跳过。
                for (request_id, data_source) in [
                    ("pi-reported", "pi_session"),
                    ("grok-reported", "grok_session"),
                    ("omp-reported", "omp_session"),
                    ("opencode-reported", "opencode_session"),
                    ("mcode-reported", "mcode_session"),
                ] {
                    conn.execute(
                        "INSERT INTO proxy_request_logs (
                            request_id, provider_id, app_type, model, request_model,
                            input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
                            input_cost_usd, output_cost_usd, cache_read_cost_usd,
                            cache_creation_cost_usd, total_cost_usd, latency_ms,
                            status_code, created_at, data_source
                        ) VALUES (
                            ?1, 'reported-provider', 'pi', ?2, ?2,
                            1000000, 1000000, 500000, 250000,
                            '0.50', '2.00', '0.10', '0.75', '3.35', 100, 200, 1, ?3
                        )",
                        params![request_id, "custom-model", data_source],
                    )
                    .expect("insert provider-reported row");
                }
            }

            // 旧价回填：普通代理行被填成 v1。
            update_model_pricing(db, sample_pricing()).expect("seed v1 pricing");
            {
                let conn = db.conn.lock().expect("lock test database");
                assert_eq!(usage_costs(&conn, "proxy-target"), V1_COSTS);
            }

            // 批量改价：代理行换成 v2，上游账单行原样保留。
            update_model_pricing_batch(db, vec![repriced_pricing()]).expect("batch reprice");
            let conn = db.conn.lock().expect("lock test database");
            assert_eq!(usage_costs(&conn, "proxy-target"), V2_COSTS);
            for request_id in [
                "pi-reported",
                "grok-reported",
                "omp-reported",
                "opencode-reported",
                "mcode-reported",
            ] {
                assert_eq!(
                    usage_costs(&conn, request_id),
                    "0.50,2.00,0.10,0.75,3.35",
                    "{request_id} must keep its provider-reported costs"
                );
            }
        });
    }
}
