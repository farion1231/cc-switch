//! Qoder CLI 的供应商命令。卡片的增删改、添加 / 移除走通用供应商命令
//! （`services::provider::qoder`），这里只有「设为默认」：Qoder 的一家供应商可以有多个模型，
//! 要连模型一起选。
use crate::services::ProviderService;
use crate::store::AppState;
use tauri::State;

/// 把所选版本的默认模型（`model.name`）设为这张卡：自带模型卡用 `model`（不传时用它的默认模型），
/// 官方账号卡改回 `auto`。
#[tauri::command]
pub fn set_qoder_default_model(
    state: State<'_, AppState>,
    #[allow(non_snake_case)] providerId: String,
    model: Option<String>,
) -> Result<(), String> {
    ProviderService::set_qoder_default(&state, &providerId, model.as_deref())
        .map_err(|error| error.to_string())
}
