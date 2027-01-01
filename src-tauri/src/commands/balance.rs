use crate::provider::UsageResult;

#[tauri::command]
pub async fn get_balance(
    state: tauri::State<'_, crate::store::AppState>,
    dsh_provider_id: Option<String>,
    base_url: String,
    api_key: String,
    proxy_url: Option<String>,
) -> Result<UsageResult, String> {
    let (base_url, api_key) = super::provider::resolve_usage_preview(
        &state.db,
        dsh_provider_id.as_deref(),
        base_url,
        api_key,
        None,
    )?;
    crate::proxy::http_client::scope_provider_proxy(
        proxy_url.as_deref(),
        crate::services::balance::get_balance(&base_url, &api_key),
    )
    .await
}
