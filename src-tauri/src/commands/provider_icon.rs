//! 从供应商官网地址发现并下载图标（表单里「获取网站图标」按钮调用）。

/// 按官网地址发现并下载图标，返回核对过类型的 data URI；失败时返回前端可映射的 i18n key。
#[tauri::command]
pub async fn fetch_site_icon(url: String) -> Result<String, String> {
    crate::services::provider::site_icon::fetch_site_icon(&url).await
}
