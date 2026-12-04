//! Qoder CLI 的模型配置命令。国际版 / 国内版是同一个应用，命令都按设置里选的版本
//! （`qoder_config::current_edition`）读写那一版的 `settings.json`。
use crate::{
    app_config::AppType,
    qoder_config,
    qoder_models::{self, QoderModels},
};
use crate::{provider::UsageScript, store::AppState};
use serde_json::Value;
use tauri::State;

#[tauri::command]
pub fn get_qoder_models(state: State<'_, AppState>) -> Result<QoderModels, String> {
    qoder_models::get(qoder_config::current_edition())
        .and_then(|models| qoder_models::with_metadata(&state.db, models))
        .map_err(|error| error.to_string())
}

#[tauri::command]
pub fn save_qoder_provider(
    state: State<'_, AppState>,
    id: String,
    provider: Value,
    expected: Option<Value>,
    make_default: bool,
) -> Result<QoderModels, String> {
    qoder_models::save_provider(
        qoder_config::current_edition(),
        &id,
        provider,
        expected,
        make_default,
    )
    .and_then(|models| qoder_models::with_metadata(&state.db, models))
    .map_err(|error| error.to_string())
}

#[tauri::command]
pub fn delete_qoder_provider(
    state: State<'_, AppState>,
    id: String,
    expected: Value,
) -> Result<QoderModels, String> {
    let models = qoder_models::delete_provider(qoder_config::current_edition(), &id, expected)
        .map_err(|error| error.to_string())?;
    state
        .db
        .delete_provider(&AppType::Qoder, &id)
        .map_err(|error| error.to_string())?;
    qoder_models::with_metadata(&state.db, models).map_err(|error| error.to_string())
}

#[tauri::command]
pub fn set_qoder_model(state: State<'_, AppState>, model: String) -> Result<QoderModels, String> {
    qoder_models::set_model(qoder_config::current_edition(), &model)
        .and_then(|models| qoder_models::with_metadata(&state.db, models))
        .map_err(|error| error.to_string())
}

#[tauri::command]
pub fn save_qoder_usage_script(
    state: State<'_, AppState>,
    id: String,
    script: UsageScript,
) -> Result<QoderModels, String> {
    qoder_models::save_usage_script(&state.db, qoder_config::current_edition(), &id, script)
        .map_err(|error| error.to_string())
}
