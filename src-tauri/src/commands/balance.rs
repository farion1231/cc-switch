use crate::commands::UsageTestResult;

/// 用量配置弹窗的「测试」：拿表单里的地址和 Key 试查余额（见 [`UsageTestResult`]）。
#[tauri::command]
pub async fn get_balance(base_url: String, api_key: String) -> Result<UsageTestResult, String> {
    crate::services::balance::get_balance(&base_url, &api_key)
        .await
        .map(UsageTestResult::of)
}
