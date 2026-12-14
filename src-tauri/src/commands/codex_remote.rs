use crate::codex_config::get_codex_auth_path;
use crate::services::codex_remote_sync::{
    self, CodexRemoteProbeReport, CodexRemoteSyncHostResult, SshConfigAlias,
};
use crate::settings::{self, CodexRemoteHost, CodexRemoteRestartPolicy};
use crate::store::AppState;

#[tauri::command]
pub async fn list_ssh_config_hosts() -> Result<Vec<SshConfigAlias>, String> {
    tauri::async_runtime::spawn_blocking(codex_remote_sync::list_ssh_config_hosts)
        .await
        .map_err(|e| format!("Failed listing SSH config hosts: {e}"))
}

#[tauri::command]
pub async fn probe_codex_remote_host(
    host: CodexRemoteHost,
) -> Result<CodexRemoteProbeReport, String> {
    tauri::async_runtime::spawn_blocking(move || codex_remote_sync::probe_host(&host))
        .await
        .map_err(|e| format!("Failed probing SSH host: {e}"))
}

#[tauri::command]
pub async fn sync_codex_remote_host(
    state: tauri::State<'_, AppState>,
    host: CodexRemoteHost,
    restart_policy: Option<CodexRemoteRestartPolicy>,
) -> Result<CodexRemoteSyncHostResult, String> {
    let remote_cfg = settings::codex_remote_sync();
    let auth_bytes = if remote_cfg.ssh_only {
        if let Some(ref provider_id) = remote_cfg.remote_provider_id {
            let db = state.db.clone();
            let pid = provider_id.clone();
            let manager = state.codex_oauth_manager.clone();
            let maybe_provider = tauri::async_runtime::spawn_blocking(move || {
                db.get_provider_by_id(&pid, &crate::app_config::AppType::Codex)
            })
            .await
            .map_err(|e| format!("Failed loading remote provider: {e}"))?
            .map_err(|e| e.to_string())?;
            if let Some(provider) = maybe_provider {
                let bytes = tauri::async_runtime::spawn_blocking(move || {
                    crate::services::provider::codex_direct::resolve_auth_bytes_for_provider(
                        &manager, &provider,
                    )
                })
                .await
                .map_err(|e| format!("Failed resolving remote provider auth: {e}"))?
                .map_err(|e| e.to_string())?;
                Some(bytes)
            } else {
                None
            }
        } else {
            None
        }
    } else {
        None
    };

    let auth_bytes = match auth_bytes {
        Some(bytes) => bytes,
        None => {
            let auth_path = get_codex_auth_path();
            let bytes = std::fs::read(&auth_path).map_err(|e| {
                format!(
                    "Local Codex auth file {} could not be read: {e}",
                    auth_path.display()
                )
            })?;
            if serde_json::from_slice::<serde_json::Value>(&bytes).is_err() {
                return Err(format!(
                    "Local Codex auth file {} is not valid JSON",
                    auth_path.display()
                ));
            }
            bytes
        }
    };
    let policy = restart_policy.unwrap_or(remote_cfg.restart_policy);
    let manager = state.codex_oauth_manager.clone();
    Ok(codex_remote_sync::sync_single_host(&host, &auth_bytes, &policy, Some(&manager)).await)
}

#[tauri::command]
pub async fn restart_codex_remote_host(host: CodexRemoteHost) -> Result<bool, String> {
    tauri::async_runtime::spawn_blocking(move || codex_remote_sync::restart_remote_host(&host))
        .await
        .map_err(|e| format!("Failed restarting remote Codex app-server: {e}"))?
}
