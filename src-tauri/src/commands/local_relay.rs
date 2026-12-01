use crate::proxy::local_relay::{self, DiscoveryResult, LocalRelayConfig, ProbeResult};

#[tauri::command]
pub async fn discover_local_relay_models(
    config: LocalRelayConfig,
) -> Result<DiscoveryResult, String> {
    Ok(local_relay::discover(&config).await)
}

#[tauri::command]
pub async fn probe_local_relay_model(
    config: LocalRelayConfig,
    protocol: String,
    model: String,
) -> Result<ProbeResult, String> {
    local_relay::probe(&config, &protocol, &model).await
}

/// The standalone relay editor owns only this metadata block.
#[tauri::command]
pub async fn save_local_relay_config(
    state: tauri::State<'_, crate::store::AppState>,
    app: String,
    #[allow(non_snake_case)] providerId: String,
    config: LocalRelayConfig,
) -> Result<LocalRelayConfig, String> {
    use std::str::FromStr;
    let app_type = crate::app_config::AppType::from_str(&app)?;
    if config.enabled && config.local_key.len() < 16 {
        return Err("本地 API Key 至少需要 16 个字符".into());
    }
    if !["", "standard", "claude-code", "claude-desktop", "chatgpt"]
        .contains(&config.client_profile.as_str())
    {
        return Err("未知的模拟客户端".into());
    }
    let db = state.db.clone();
    tauri::async_runtime::spawn_blocking(move || {
        db.update_provider_local_relay(&app_type, &providerId, &config)
            .map_err(|e| e.to_string())?;
        Ok(config)
    })
    .await
    .map_err(|e| format!("路由配置保存任务执行失败: {e}"))?
}
