//! 使用统计相关命令

use crate::error::AppError;
use crate::services::model_pricing::{
    ModelCatalogSource, ModelPricingInfo, ModelsDevSyncConfig, ModelsDevSyncResult,
    ModelsDevSyncState,
};
use crate::services::usage_stats::*;
use crate::store::AppState;
use tauri::State;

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
#[allow(clippy::too_many_arguments)]
pub async fn get_usage_summary(
    state: State<'_, AppState>,
    start_date: Option<i64>,
    end_date: Option<i64>,
    app_type: Option<String>,
    provider_app_type: Option<String>,
    provider_id: Option<String>,
    provider_name: Option<String>,
    model: Option<String>,
    project_key: Option<String>,
    project_keys: Option<Vec<String>>,
) -> Result<UsageSummary, AppError> {
    let projects = project_keys.or_else(|| project_key.map(|key| vec![key]));
    run_db_query(&state, move |db| {
        db.get_usage_summary(
            start_date,
            end_date,
            app_type.as_deref(),
            provider_app_type.as_deref(),
            provider_id.as_deref(),
            provider_name.as_deref(),
            model.as_deref(),
            projects.as_deref(),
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
#[allow(clippy::too_many_arguments)]
pub async fn get_usage_summary_by_app(
    state: State<'_, AppState>,
    start_date: Option<i64>,
    end_date: Option<i64>,
    provider_app_type: Option<String>,
    provider_id: Option<String>,
    provider_name: Option<String>,
    model: Option<String>,
    project_key: Option<String>,
    project_keys: Option<Vec<String>>,
) -> Result<Vec<UsageSummaryByApp>, AppError> {
    let projects = project_keys.or_else(|| project_key.map(|key| vec![key]));
    run_db_query(&state, move |db| {
        db.get_usage_summary_by_app(
            start_date,
            end_date,
            provider_app_type.as_deref(),
            provider_id.as_deref(),
            provider_name.as_deref(),
            model.as_deref(),
            projects.as_deref(),
        )
    })
    .await
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn get_usage_trends(
    state: State<'_, AppState>,
    start_date: Option<i64>,
    end_date: Option<i64>,
    app_type: Option<String>,
    provider_app_type: Option<String>,
    provider_id: Option<String>,
    provider_name: Option<String>,
    model: Option<String>,
    project_key: Option<String>,
    project_keys: Option<Vec<String>>,
) -> Result<Vec<DailyStats>, AppError> {
    let projects = project_keys.or_else(|| project_key.map(|key| vec![key]));
    run_db_query(&state, move |db| {
        db.get_daily_trends(
            start_date,
            end_date,
            app_type.as_deref(),
            provider_app_type.as_deref(),
            provider_id.as_deref(),
            provider_name.as_deref(),
            model.as_deref(),
            projects.as_deref(),
        )
    })
    .await
}

/// 获取最早有用量记录的日期（本地 `YYYY-MM-DD`），没有记录时为 null
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn get_usage_first_date(
    state: State<'_, AppState>,
    app_type: Option<String>,
    provider_app_type: Option<String>,
    provider_id: Option<String>,
    provider_name: Option<String>,
    model: Option<String>,
    project_key: Option<String>,
    project_keys: Option<Vec<String>>,
) -> Result<Option<String>, AppError> {
    let projects = project_keys.or_else(|| project_key.map(|key| vec![key]));
    run_db_query(&state, move |db| {
        db.get_first_usage_date(
            app_type.as_deref(),
            provider_app_type.as_deref(),
            provider_id.as_deref(),
            provider_name.as_deref(),
            model.as_deref(),
            projects.as_deref(),
        )
    })
    .await
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn get_provider_stats(
    state: State<'_, AppState>,
    start_date: Option<i64>,
    end_date: Option<i64>,
    app_type: Option<String>,
    provider_app_type: Option<String>,
    provider_id: Option<String>,
    provider_name: Option<String>,
    model: Option<String>,
    project_key: Option<String>,
    project_keys: Option<Vec<String>>,
) -> Result<Vec<ProviderStats>, AppError> {
    let projects = project_keys.or_else(|| project_key.map(|key| vec![key]));
    run_db_query(&state, move |db| {
        db.get_provider_stats(
            start_date,
            end_date,
            app_type.as_deref(),
            provider_app_type.as_deref(),
            provider_id.as_deref(),
            provider_name.as_deref(),
            model.as_deref(),
            projects.as_deref(),
        )
    })
    .await
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn get_model_stats(
    state: State<'_, AppState>,
    start_date: Option<i64>,
    end_date: Option<i64>,
    app_type: Option<String>,
    provider_app_type: Option<String>,
    provider_id: Option<String>,
    provider_name: Option<String>,
    model: Option<String>,
    project_key: Option<String>,
    project_keys: Option<Vec<String>>,
) -> Result<Vec<ModelStats>, AppError> {
    let projects = project_keys.or_else(|| project_key.map(|key| vec![key]));
    run_db_query(&state, move |db| {
        db.get_model_stats(
            start_date,
            end_date,
            app_type.as_deref(),
            provider_app_type.as_deref(),
            provider_id.as_deref(),
            provider_name.as_deref(),
            model.as_deref(),
            projects.as_deref(),
        )
    })
    .await
}

/// 获取项目维度统计
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn get_project_stats(
    state: State<'_, AppState>,
    start_date: Option<i64>,
    end_date: Option<i64>,
    app_type: Option<String>,
    provider_app_type: Option<String>,
    provider_id: Option<String>,
    provider_name: Option<String>,
    model: Option<String>,
    project_key: Option<String>,
    project_keys: Option<Vec<String>>,
) -> Result<Vec<ProjectStats>, AppError> {
    let projects = project_keys.or_else(|| project_key.map(|key| vec![key]));
    run_db_query(&state, move |db| {
        db.get_project_stats(
            start_date,
            end_date,
            app_type.as_deref(),
            provider_app_type.as_deref(),
            provider_id.as_deref(),
            provider_name.as_deref(),
            model.as_deref(),
            projects.as_deref(),
        )
    })
    .await
}

/// 获取项目 × 供应商统计
#[tauri::command]
pub async fn get_project_provider_stats(
    state: State<'_, AppState>,
    project_key: String,
    start_date: Option<i64>,
    end_date: Option<i64>,
    app_type: Option<String>,
) -> Result<Vec<ProviderStats>, AppError> {
    run_db_query(&state, move |db| {
        db.get_project_provider_stats(&project_key, start_date, end_date, app_type.as_deref())
    })
    .await
}

/// 获取项目筛选选项
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn get_usage_projects(
    state: State<'_, AppState>,
    start_date: Option<i64>,
    end_date: Option<i64>,
    app_type: Option<String>,
    provider_app_type: Option<String>,
    provider_id: Option<String>,
    provider_name: Option<String>,
    model: Option<String>,
) -> Result<Vec<ProjectOption>, AppError> {
    run_db_query(&state, move |db| {
        db.get_usage_projects(
            start_date,
            end_date,
            app_type.as_deref(),
            provider_app_type.as_deref(),
            provider_id.as_deref(),
            provider_name.as_deref(),
            model.as_deref(),
        )
    })
    .await
}

/// 获取数据质量（未识别供应商/项目请求数）
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn get_usage_data_quality(
    state: State<'_, AppState>,
    start_date: Option<i64>,
    end_date: Option<i64>,
    app_type: Option<String>,
    provider_app_type: Option<String>,
    provider_id: Option<String>,
    provider_name: Option<String>,
    model: Option<String>,
    project_key: Option<String>,
    project_keys: Option<Vec<String>>,
) -> Result<DataQualityStats, AppError> {
    let projects = project_keys.or_else(|| project_key.map(|key| vec![key]));
    run_db_query(&state, move |db| {
        db.get_usage_data_quality(
            start_date,
            end_date,
            app_type.as_deref(),
            provider_app_type.as_deref(),
            provider_id.as_deref(),
            provider_name.as_deref(),
            model.as_deref(),
            projects.as_deref(),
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

#[cfg(test)]
mod tests {
    use super::*;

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
