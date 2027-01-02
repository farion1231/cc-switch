//! 使用统计相关命令

use crate::error::AppError;
use crate::services::model_pricing::{
    ModelCatalogSource, ModelPricingInfo, ModelsDevSyncConfig, ModelsDevSyncResult,
    ModelsDevSyncState,
};
use crate::services::usage_export::{UsageExportResult, UsageExportSpec};
use crate::services::usage_stats::*;
use crate::store::AppState;
use tauri::State;
use tauri_plugin_dialog::DialogExt;

/// 数据库操作放到阻塞线程池里跑：同步命令在 Tauri 2 里跑在主线程上。
/// 不仅聚合扫描会卡窗口，启动定价同步等小查询等待会话同步持有的锁时也会。
async fn run_db_query<T, F>(state: &State<'_, AppState>, query: F) -> Result<T, AppError>
where
    T: Send + 'static,
    F: FnOnce(&crate::database::Database) -> Result<T, AppError> + Send + 'static,
{
    let db = state.db.clone();
    tauri::async_runtime::spawn_blocking(move || query(&db))
        .await
        .map_err(|error| AppError::Message(format!("用量查询任务失败: {error}")))?
}

#[tauri::command]
pub async fn get_usage_summary(
    state: State<'_, AppState>,
    start_date: Option<i64>,
    end_date: Option<i64>,
    app_type: Option<String>,
    provider_name: Option<String>,
    model: Option<String>,
) -> Result<UsageSummary, AppError> {
    run_db_query(&state, move |db| {
        db.get_usage_summary(
            start_date,
            end_date,
            app_type.as_deref(),
            provider_name.as_deref(),
            model.as_deref(),
        )
    })
    .await
}

/// 获取单个会话的使用量汇总（会话阅读页头部）
#[tauri::command]
pub async fn get_session_usage_summary(
    state: State<'_, AppState>,
    app_type: String,
    session_id: String,
) -> Result<UsageSummary, AppError> {
    run_db_query(&state, move |db| {
        db.get_session_usage_summary(&app_type, &session_id)
    })
    .await
}

/// 获取按 app_type 拆分的使用量汇总
#[tauri::command]
pub async fn get_usage_summary_by_app(
    state: State<'_, AppState>,
    start_date: Option<i64>,
    end_date: Option<i64>,
    provider_name: Option<String>,
    model: Option<String>,
) -> Result<Vec<UsageSummaryByApp>, AppError> {
    run_db_query(&state, move |db| {
        db.get_usage_summary_by_app(
            start_date,
            end_date,
            provider_name.as_deref(),
            model.as_deref(),
        )
    })
    .await
}

#[tauri::command]
pub async fn get_usage_trends(
    state: State<'_, AppState>,
    start_date: Option<i64>,
    end_date: Option<i64>,
    app_type: Option<String>,
    provider_name: Option<String>,
    model: Option<String>,
    include_models: Option<bool>,
) -> Result<Vec<DailyStats>, AppError> {
    run_db_query(&state, move |db| {
        db.get_daily_trends(
            start_date,
            end_date,
            app_type.as_deref(),
            provider_name.as_deref(),
            model.as_deref(),
            include_models.unwrap_or_default(),
        )
    })
    .await
}

/// 获取最早有用量记录的日期（本地 `YYYY-MM-DD`），没有记录时为 null
#[tauri::command]
pub async fn get_usage_first_date(
    state: State<'_, AppState>,
    app_type: Option<String>,
    provider_name: Option<String>,
    model: Option<String>,
) -> Result<Option<String>, AppError> {
    run_db_query(&state, move |db| {
        db.get_first_usage_date(
            app_type.as_deref(),
            provider_name.as_deref(),
            model.as_deref(),
        )
    })
    .await
}

/// 获取用量按小时（本机时区）的分布，固定 24 项
#[tauri::command]
pub async fn get_usage_hour_distribution(
    state: State<'_, AppState>,
    start_date: Option<i64>,
    end_date: Option<i64>,
) -> Result<UsageHourDistribution, AppError> {
    run_db_query(&state, move |db| {
        db.get_usage_hour_distribution(start_date, end_date)
    })
    .await
}

#[tauri::command]
pub async fn get_provider_stats(
    state: State<'_, AppState>,
    start_date: Option<i64>,
    end_date: Option<i64>,
    app_type: Option<String>,
    provider_name: Option<String>,
    model: Option<String>,
) -> Result<Vec<ProviderStats>, AppError> {
    run_db_query(&state, move |db| {
        db.get_provider_stats(
            start_date,
            end_date,
            app_type.as_deref(),
            provider_name.as_deref(),
            model.as_deref(),
        )
    })
    .await
}

#[tauri::command]
pub async fn get_model_stats(
    state: State<'_, AppState>,
    start_date: Option<i64>,
    end_date: Option<i64>,
    app_type: Option<String>,
    provider_name: Option<String>,
    model: Option<String>,
) -> Result<Vec<ModelStats>, AppError> {
    run_db_query(&state, move |db| {
        db.get_model_stats(
            start_date,
            end_date,
            app_type.as_deref(),
            provider_name.as_deref(),
            model.as_deref(),
        )
    })
    .await
}

#[tauri::command]
pub async fn get_request_logs(
    state: State<'_, AppState>,
    filters: LogFilters,
    page: u32,
    page_size: u32,
) -> Result<PaginatedLogs, AppError> {
    run_db_query(&state, move |db| {
        db.get_request_logs(&filters, page, page_size)
    })
    .await
}

#[tauri::command]
pub async fn get_request_detail(
    state: State<'_, AppState>,
    request_id: String,
) -> Result<Option<RequestLogDetail>, AppError> {
    run_db_query(&state, move |db| db.get_request_detail(&request_id)).await
}

/// 导出用量统计与请求日志：由后端弹出原生保存对话框并写入文件。
/// 用户取消保存时返回 `None`；成功时返回保存路径与实际导出的请求日志条数。
#[tauri::command]
pub async fn export_usage_data<R: tauri::Runtime>(
    app: tauri::AppHandle<R>,
    state: State<'_, AppState>,
    format: String,
    scope: String,
    filters: Option<LogFilters>,
) -> Result<Option<UsageExportResult>, AppError> {
    let spec = UsageExportSpec::new(&format, &scope, filters)?;
    let default_name = spec.default_file_name(chrono::Local::now());
    let extension = spec.format.extension();
    let dialog_label = spec.format.dialog_label();
    let picked = tauri::async_runtime::spawn_blocking(move || {
        app.dialog()
            .file()
            .add_filter(dialog_label, &[extension])
            .set_file_name(&default_name)
            .blocking_save_file()
    })
    .await
    .map_err(|error| AppError::Message(format!("打开保存对话框失败: {error}")))?;

    let Some(picked) = picked else {
        return Ok(None);
    };
    let path = picked
        .into_path()
        .map_err(|error| AppError::Message(format!("无效的保存路径: {error}")))?;
    let path = ensure_export_extension(path, extension);
    let db = state.db.clone();
    let result = tauri::async_runtime::spawn_blocking(move || {
        crate::services::usage_export::export_usage_data(&db, &path, &spec)
    })
    .await
    .map_err(|error| AppError::Message(format!("导出用量数据失败: {error}")))??;
    Ok(Some(result))
}

/// 保存对话框筛选器不强制扩展名：没带正确扩展名时补上。补完的名字用户没在对话框里确认过，
/// 撞上已有文件就换一个，不覆盖。
fn ensure_export_extension(path: std::path::PathBuf, extension: &str) -> std::path::PathBuf {
    let already_has = path
        .extension()
        .and_then(|value| value.to_str())
        .is_some_and(|value| value.eq_ignore_ascii_case(extension));
    if already_has {
        return path;
    }
    let file_name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "usage-export".to_string());
    let mut candidate = path.with_file_name(format!("{file_name}.{extension}"));
    let mut index = 1;
    while candidate.exists() {
        candidate = path.with_file_name(format!("{file_name} ({index}).{extension}"));
        index += 1;
    }
    candidate
}

const MAX_USAGE_POSTER_BYTES: usize = 25 * 1024 * 1024;
const PNG_SIGNATURE: &[u8; 8] = b"\x89PNG\r\n\x1a\n";

fn decode_validated_png_base64(input: &str) -> Result<Vec<u8>, AppError> {
    use base64::Engine as _;

    let trimmed = input.trim();
    let payload = trimmed
        .strip_prefix("data:image/png;base64,")
        .unwrap_or(trimmed);
    if payload.is_empty() {
        return Err(AppError::InvalidInput("PNG 数据为空".to_string()));
    }
    let estimated_bytes = payload.len() / 4 * 3;
    if estimated_bytes > MAX_USAGE_POSTER_BYTES + 3 {
        return Err(AppError::InvalidInput("PNG 数据过大".to_string()));
    }
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(payload)
        .map_err(|error| AppError::InvalidInput(format!("PNG Base64 解码失败: {error}")))?;
    if bytes.len() > MAX_USAGE_POSTER_BYTES {
        return Err(AppError::InvalidInput("PNG 数据过大".to_string()));
    }
    if bytes.len() < PNG_SIGNATURE.len() || &bytes[..PNG_SIGNATURE.len()] != PNG_SIGNATURE {
        return Err(AppError::InvalidInput("无效的 PNG 文件头".to_string()));
    }
    Ok(bytes)
}

/// 弹出原生保存对话框并保存年度报告 PNG 海报；用户取消时返回 `None`。
#[tauri::command]
pub async fn save_usage_poster<R: tauri::Runtime>(
    app: tauri::AppHandle<R>,
    default_name: String,
    png_base64: String,
) -> Result<Option<String>, AppError> {
    let bytes = decode_validated_png_base64(&png_base64)?;
    let trimmed_name = default_name.trim();
    let file_name = if trimmed_name.is_empty() {
        "cc-switch-wrapped.png".to_string()
    } else {
        trimmed_name.to_string()
    };

    let picked = tauri::async_runtime::spawn_blocking(move || {
        app.dialog()
            .file()
            .add_filter("PNG Image", &["png"])
            .set_file_name(&file_name)
            .blocking_save_file()
    })
    .await
    .map_err(|error| AppError::Message(format!("打开保存对话框失败: {error}")))?;

    let Some(picked) = picked else {
        return Ok(None);
    };
    let path = picked
        .into_path()
        .map_err(|error| AppError::Message(format!("无效的保存路径: {error}")))?;
    let path = ensure_export_extension(path, "png");
    let saved_path = path.to_string_lossy().into_owned();
    tauri::async_runtime::spawn_blocking(move || {
        std::fs::write(&path, &bytes)
            .map_err(|error| AppError::Message(format!("保存海报失败: {error}")))
    })
    .await
    .map_err(|error| AppError::Message(format!("保存海报任务失败: {error}")))??;

    Ok(Some(saved_path))
}

#[tauri::command]
pub async fn get_model_pricing(
    state: State<'_, AppState>,
) -> Result<Vec<ModelPricingInfo>, AppError> {
    run_db_query(&state, get_model_pricing_blocking).await
}

fn get_model_pricing_blocking(
    db: &crate::database::Database,
) -> Result<Vec<ModelPricingInfo>, AppError> {
    log::info!("获取模型定价列表");
    db.ensure_model_pricing_seeded()?;
    crate::services::model_pricing::sync_local_model_pricing(db)?;

    let conn = crate::database::lock_conn!(db.conn);

    // 检查表是否存在
    let table_exists: bool = conn
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name='model_pricing'",
            [],
            |row| row.get::<_, i64>(0).map(|count| count > 0),
        )
        .unwrap_or(false);

    if !table_exists {
        log::error!("model_pricing 表不存在,可能需要重启应用以触发数据库迁移");
        return Ok(Vec::new());
    }

    let mut stmt = conn.prepare(
        "SELECT model_id, display_name, input_cost_per_million, output_cost_per_million,
                cache_read_cost_per_million, cache_creation_cost_per_million
         FROM model_pricing
         ORDER BY COALESCE(NULLIF(display_name, ''), model_id) COLLATE NOCASE,
                  model_id COLLATE NOCASE, model_id",
    )?;

    let rows = stmt.query_map([], |row| {
        Ok(ModelPricingInfo {
            model_id: row.get(0)?,
            display_name: row.get(1)?,
            input_cost_per_million: row.get(2)?,
            output_cost_per_million: row.get(3)?,
            cache_read_cost_per_million: row.get(4)?,
            cache_creation_cost_per_million: row.get(5)?,
        })
    })?;

    let mut pricing = Vec::new();
    for row in rows {
        pricing.push(row?);
    }

    log::info!("成功获取 {} 条模型定价数据", pricing.len());
    Ok(pricing)
}

#[tauri::command]
pub async fn update_model_pricing(
    state: State<'_, AppState>,
    model_id: String,
    display_name: String,
    input_cost: String,
    output_cost: String,
    cache_read_cost: String,
    cache_creation_cost: String,
) -> Result<(), AppError> {
    run_db_query(&state, move |db| {
        crate::services::model_pricing::update_model_pricing(
            db,
            ModelPricingInfo {
                model_id,
                display_name,
                input_cost_per_million: input_cost,
                output_cost_per_million: output_cost,
                cache_read_cost_per_million: cache_read_cost,
                cache_creation_cost_per_million: cache_creation_cost,
            },
        )?;
        Ok(())
    })
    .await
}

#[tauri::command]
pub async fn get_models_dev_sync_config(
    state: State<'_, AppState>,
) -> Result<ModelsDevSyncState, AppError> {
    run_db_query(
        &state,
        crate::services::model_pricing::get_models_dev_sync_state,
    )
    .await
}

#[tauri::command]
pub async fn save_models_dev_sync_config(
    state: State<'_, AppState>,
    config: ModelsDevSyncConfig,
) -> Result<(), AppError> {
    run_db_query(&state, move |db| {
        crate::services::model_pricing::save_models_dev_sync_config(db, config)
    })
    .await
}

#[tauri::command]
pub async fn record_models_dev_sync_result(
    state: State<'_, AppState>,
    expected_source: ModelCatalogSource,
    force: bool,
    result: ModelsDevSyncResult,
) -> Result<Option<usize>, AppError> {
    run_db_query(&state, move |db| {
        crate::services::model_pricing::record_models_dev_sync_result(
            db,
            expected_source,
            force,
            result,
        )
    })
    .await
}

/// 拉取 models.dev 数据，走后端代理感知 HTTP 客户端，避免 WebView 直连在代理环境下超时
#[tauri::command]
pub async fn fetch_models_dev() -> Result<String, String> {
    crate::services::model_pricing::fetch_models_dev().await
}

/// 拉取 modelinfo.dev 数据（/v1/models 与 /v1/vendors），走后端代理感知 HTTP 客户端
#[tauri::command]
pub async fn fetch_modelinfo_dev(
) -> Result<crate::services::model_pricing::ModelInfoDevPayload, String> {
    crate::services::model_pricing::fetch_modelinfo_dev().await
}

#[tauri::command]
pub async fn delete_model_pricing(
    state: State<'_, AppState>,
    model_id: String,
) -> Result<(), AppError> {
    run_db_query(&state, move |db| {
        crate::services::model_pricing::delete_model_pricing(db, &model_id)?;
        log::info!("已删除模型定价: {model_id}");
        Ok(())
    })
    .await
}

/// 手动触发会话日志同步
#[tauri::command]
pub async fn sync_session_usage(
    state: State<'_, AppState>,
) -> Result<crate::services::session_usage::SessionSyncResult, AppError> {
    let db = state.db.clone();
    let _guard = crate::services::session_usage::session_sync_mutex()
        .lock()
        .await;
    tauri::async_runtime::spawn_blocking(move || {
        crate::services::session_usage::sync_all_unlocked(&db)
    })
    .await
    .map_err(|error| AppError::Message(format!("会话用量同步任务失败: {error}")))
}

/// 会话日志扫描（后台定时或手动同步）最近一次完成的时间，毫秒时间戳；
/// 本次启动后还没扫过时为 `null`。
#[tauri::command]
pub fn get_session_usage_last_sync() -> Option<i64> {
    crate::services::session_usage::last_sync_completed_at()
}

/// 命令、提交、构建测试、MCP、Skill、子代理的次数，范围是秒级时间戳
#[tauri::command]
pub async fn get_agent_activity_summary(
    state: State<'_, AppState>,
    start_date: Option<i64>,
    end_date: Option<i64>,
) -> Result<crate::services::agent_activity::AgentActivitySummary, AppError> {
    run_db_query(&state, move |db| {
        db.get_agent_activity_summary(start_date, end_date)
    })
    .await
}

/// Codex reset 成功后，无论重导是否导入新行或返回错误，都必须通知前端刷新。
/// 调用方应只在 reset 成功后调用，避免把未发生的数据变更误报为重建完成。
fn finish_codex_rebuild(
    result: Result<crate::services::session_usage::SessionSyncResult, AppError>,
) -> Result<crate::services::session_usage::SessionSyncResult, AppError> {
    crate::usage_events::notify_log_recorded();
    result
}

/// 备份数据库后，仅重建 Codex session 用量。锁覆盖 backup → reset → import
/// 整个序列，避免后台同步在清理和重导之间插入数据。
#[tauri::command]
pub async fn rebuild_codex_usage(
    state: State<'_, AppState>,
) -> Result<crate::services::session_usage::SessionSyncResult, AppError> {
    let db = state.db.clone();
    let _guard = crate::services::session_usage::session_sync_mutex()
        .lock()
        .await;
    tauri::async_runtime::spawn_blocking(move || {
        db.backup_database_file()?;
        db.reset_codex_usage()?;
        let result = crate::services::session_usage_codex::sync_codex_usage(&db);
        finish_codex_rebuild(result)
    })
    .await
    .map_err(|error| AppError::Message(format!("Codex 用量重建任务失败: {error}")))?
}

/// 取 USD 对各显示币种的汇率：主源 open.er-api.com，失败退 floatrates.com。
/// 只用于金额换算显示；失败时前端保留上次缓存或手填的汇率。
#[tauri::command]
pub async fn fetch_exchange_rates(
) -> Result<crate::services::exchange_rates::FetchedExchangeRates, AppError> {
    crate::services::exchange_rates::fetch_usd_rates().await
}

/// 本机用量拉取接口的连接信息（给本机其他程序读取用量时配置用）。
#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageApiInfo {
    /// 代理监听地址（回环地址，端口跟随代理设置）
    pub base_url: String,
    /// Bearer 令牌，与 Claude Desktop gateway 共用
    pub token: String,
    /// 快照端点完整 URL
    pub snapshot_url: String,
    /// 请求日志端点完整 URL
    pub logs_url: String,
}

/// 获取用量拉取接口的连接信息；首次调用会生成并持久化令牌。
#[tauri::command]
pub async fn get_usage_api_info(state: State<'_, AppState>) -> Result<UsageApiInfo, AppError> {
    let (host, port) = state.db.get_proxy_client_endpoint_sync();
    let token = crate::claude_desktop_config::get_or_create_gateway_token(state.db.as_ref())?;
    let base_url = crate::services::proxy::proxy_origin(&host, port);

    Ok(UsageApiInfo {
        snapshot_url: format!("{base_url}/api/usage/snapshot"),
        logs_url: format!("{base_url}/api/usage/logs"),
        base_url,
        token,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decode_validated_png_base64_accepts_valid_png_and_rejects_invalid_payloads() {
        use base64::Engine as _;

        let sample_png = [
            0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d,
        ];
        let raw_b64 = base64::engine::general_purpose::STANDARD.encode(sample_png);
        let data_url = format!("data:image/png;base64,{raw_b64}");

        assert_eq!(decode_validated_png_base64(&raw_b64).unwrap(), sample_png);
        assert_eq!(decode_validated_png_base64(&data_url).unwrap(), sample_png);
        assert!(decode_validated_png_base64("").is_err());
        assert!(decode_validated_png_base64("data:image/png;base64,").is_err());

        let fake_b64 = base64::engine::general_purpose::STANDARD.encode(b"not-a-png-file");
        assert!(decode_validated_png_base64(&fake_b64).is_err());
        assert!(decode_validated_png_base64("!!!invalid-base64!!!").is_err());
    }

    #[test]
    fn export_extension_is_added_only_when_missing_or_different() {
        assert_eq!(
            ensure_export_extension(std::path::PathBuf::from("usage.xlsx"), "xlsx"),
            std::path::PathBuf::from("usage.xlsx")
        );
        assert_eq!(
            ensure_export_extension(std::path::PathBuf::from("usage.CSV"), "csv"),
            std::path::PathBuf::from("usage.CSV")
        );
        assert_eq!(
            ensure_export_extension(std::path::PathBuf::from("usage"), "csv"),
            std::path::PathBuf::from("usage.csv")
        );
        assert_eq!(
            ensure_export_extension(std::path::PathBuf::from("usage.txt"), "xlsx"),
            std::path::PathBuf::from("usage.txt.xlsx")
        );

        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("usage.csv"), b"keep me").unwrap();
        assert_eq!(
            ensure_export_extension(dir.path().join("usage"), "csv"),
            dir.path().join("usage (1).csv")
        );
        assert_eq!(
            ensure_export_extension(dir.path().join("usage.csv"), "csv"),
            dir.path().join("usage.csv")
        );
    }

    #[test]
    #[serial_test::serial]
    fn model_pricing_orders_display_names_case_insensitively_with_stable_fallbacks() {
        let _home = crate::test_support::TestHome::new();
        let db = crate::database::Database::memory().unwrap();
        let fixtures = [
            ("pricing-sort-b", "Same"),
            ("pricing-sort-z", "Zed"),
            ("pricing-sort-gpt", "GPT"),
            ("pricing-sort-B", "same"),
            ("middle-empty-pricing-sort", ""),
            ("pricing-sort-a", "Same"),
            ("pricing-sort-deepseek", "deepseek-ai/DeepSeek-V4.1-Flash"),
        ];
        {
            let conn = db.conn.lock().unwrap();
            for (model_id, display_name) in fixtures {
                // Insert directly to cover legacy rows with an empty display name.
                conn.execute(
                    "INSERT INTO model_pricing (
                        model_id, display_name, input_cost_per_million, output_cost_per_million,
                        cache_read_cost_per_million, cache_creation_cost_per_million
                     ) VALUES (?1, ?2, '1.25', '5', '0.1', '1.5')",
                    rusqlite::params![model_id, display_name],
                )
                .unwrap();
            }
        }

        let pricing = get_model_pricing_blocking(&db).unwrap();
        let custom: Vec<_> = pricing
            .iter()
            .filter(|row| fixtures.iter().any(|(id, _)| *id == row.model_id))
            .collect();
        assert_eq!(
            custom
                .iter()
                .map(|row| row.model_id.as_str())
                .collect::<Vec<_>>(),
            [
                "pricing-sort-deepseek",
                "pricing-sort-gpt",
                "middle-empty-pricing-sort",
                "pricing-sort-a",
                "pricing-sort-B",
                "pricing-sort-b",
                "pricing-sort-z",
            ]
        );
        for row in custom {
            let (_, display_name) = fixtures.iter().find(|(id, _)| *id == row.model_id).unwrap();
            assert_eq!(row.display_name, *display_name);
            assert_eq!(row.input_cost_per_million, "1.25");
            assert_eq!(row.output_cost_per_million, "5");
            assert_eq!(row.cache_read_cost_per_million, "0.1");
            assert_eq!(row.cache_creation_cost_per_million, "1.5");
        }
    }

    #[test]
    fn codex_rebuild_notifies_on_empty_or_failed_reimport() {
        crate::usage_events::take_test_notify_count();
        let result = finish_codex_rebuild(Ok(
            crate::services::session_usage::SessionSyncResult::default(),
        ))
        .expect("空重导应成功");
        assert_eq!(result.imported, 0);
        assert_eq!(crate::usage_events::take_test_notify_count(), 1);

        let err = finish_codex_rebuild(Err(AppError::Message(
            "synthetic reimport failure".to_string(),
        )));
        assert!(err.is_err());
        assert_eq!(crate::usage_events::take_test_notify_count(), 1);
    }
}
