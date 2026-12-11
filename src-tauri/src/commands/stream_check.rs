//! 供应商连通性检查命令
//!
//! 注意：本检查只探测 base_url 是否可达，不发真实大模型请求，也不触碰故障转移
//! 熔断器（熔断器由真实转发流量驱动）。详见 `services::stream_check`。

use crate::app_config::AppType;
use crate::commands::copilot::CopilotAuthState;
use crate::error::AppError;
use crate::services::stream_check::{StreamCheckConfig, StreamCheckResult, StreamCheckService};
use crate::store::AppState;
use tauri::State;

#[tauri::command]
pub(crate) async fn get_joycode_native_models(
    state: State<'_, AppState>,
) -> Result<Vec<crate::joycode_config::NativeModel>, String> {
    super::run_db_task(&state, |state| {
        let ids = state.db.get_provider_ids(&AppType::JoyCode)?;
        crate::joycode_config::native_models(&ids)
    })
    .await
}

#[tauri::command]
pub(crate) async fn check_joycode_native_model(
    state: State<'_, AppState>,
    model_id: String,
) -> Result<StreamCheckResult, String> {
    let models = get_joycode_native_models(state).await?;
    let url = crate::joycode_config::NativeModel::probe_url(models, &model_id)
        .map_err(|e| e.to_string())?;
    StreamCheckService::check_url(url.as_str(), &StreamCheckConfig::default(), None)
        .await
        .map_err(|e| e.to_string())
}

/// 连通性检查（单个供应商）
#[tauri::command]
pub async fn stream_check_provider(
    state: State<'_, AppState>,
    copilot_state: State<'_, CopilotAuthState>,
    app_type: String,
    provider_id: String,
) -> Result<StreamCheckResult, AppError> {
    let app_type: AppType = app_type.parse()?;
    let providers = state.db.get_provider_rows(&app_type)?;
    let provider = providers
        .get(&provider_id)?
        .ok_or_else(|| AppError::Message(format!("供应商 {provider_id} 不存在")))?;

    // Copilot 端点是动态的（随 OAuth token 解析），需预先取出 host 再探测；
    // 其余供应商传 None，由服务层从 settings_config 提取 base_url。无需鉴权。
    let base_url_override = resolve_copilot_base_url_override(provider, &copilot_state).await?;
    StreamCheckService::check_with_retry(
        &app_type,
        provider,
        &StreamCheckConfig::default(),
        base_url_override,
    )
    .await
}

/// Copilot 供应商的 base_url 需要从 OAuth 管理器动态解析（按账号或默认端点）。
/// `is_full_url` 的供应商已是完整地址，无需解析。
async fn resolve_copilot_base_url_override(
    provider: &crate::provider::Provider,
    copilot_state: &State<'_, CopilotAuthState>,
) -> Result<Option<String>, AppError> {
    let is_copilot = provider.is_github_copilot();
    let is_full_url = provider
        .meta
        .as_ref()
        .and_then(|meta| meta.is_full_url)
        .unwrap_or(false);

    if !is_copilot || is_full_url {
        return Ok(None);
    }

    let auth_manager = copilot_state.0.read().await;
    let account_id = provider
        .meta
        .as_ref()
        .and_then(|meta| meta.managed_account_id_for("github_copilot"));

    let endpoint = match account_id.as_deref() {
        Some(id) => auth_manager.get_api_endpoint(id).await,
        None => auth_manager.get_default_api_endpoint().await,
    };

    Ok(Some(endpoint))
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use serde_json::json;

    use super::CopilotAuthState;
    use crate::app_config::AppType;
    use crate::database::Database;
    use crate::provider::Provider;
    use crate::proxy::providers::copilot_auth::CopilotAuthManager;
    use crate::store::AppState;

    #[tokio::test]
    #[serial_test::serial]
    async fn joycode_checks_saved_and_native_endpoints_without_credentials() {
        use crate::test_support::{EnvVars, TestHome};
        use tauri::Manager;
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let home = TestHome::new();
        let _env = EnvVars::new().set("JOYCODE_HOME", home.path());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move {
            for path in ["/explicit/messages", "/gateway/v1/chat/completions"] {
                let (mut socket, _) = listener.accept().await.unwrap();
                let mut data = vec![0; 8192];
                let n = socket.read(&mut data).await.unwrap();
                let headers = String::from_utf8_lossy(&data[..n]).to_lowercase();
                assert!(headers.starts_with(&format!("get {path} http/1.1\r\n")));
                assert!(!headers.contains("authorization:") && !headers.contains("test-secret"));
                socket.write_all(b"HTTP/1.1 401 Unauthorized\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").await.unwrap();
            }
        });
        let db = Arc::new(Database::memory().unwrap());
        db.save_provider(
            &AppType::JoyCode,
            &Provider::with_id(
                "card".into(),
                "Ds".into(),
                json!({"requestUrl":format!("{base}/explicit/messages"), "apiKey":"test-secret",
                   "protocol":"anthropic","models":["deepseek"]}),
                None,
            ),
        )
        .unwrap();
        let registry = json!({
            "version":1, "providers":{"native":{"name":"Ds", "base_url":format!("{base}/gateway/v1"),
                "api_key":"test-secret","http_headers":{"x-test-header":"test-secret"}}},
            "models":[{"id":"custom/ds","model":"deepseek","label":"DeepSeek","provider":"native",
                "protocol":"openai_chat","endpoint":"chat/completions","capabilities":{"input_modalities":["text"]}}]
        });
        let path = crate::joycode_config::registry_path();
        std::fs::write(&path, registry.to_string()).unwrap();
        let app = tauri::test::mock_builder()
            .manage(AppState::new(db.clone()))
            .manage(CopilotAuthState(Arc::new(tokio::sync::RwLock::new(
                CopilotAuthManager::new(home.path().into()),
            ))))
            .build(tauri::test::mock_context(tauri::test::noop_assets()))
            .unwrap();
        let models =
            serde_json::to_value(super::get_joycode_native_models(app.state()).await.unwrap())
                .unwrap();
        assert_eq!(
            models,
            json!([{"id":"custom/ds","label":"DeepSeek","model":"deepseek","protocol":"openai_chat","providerName":"Ds","enabled":true}])
        );
        let saved =
            super::stream_check_provider(app.state(), app.state(), "joycode".into(), "card".into())
                .await
                .unwrap();
        let native = super::check_joycode_native_model(app.state(), "custom/ds".into())
            .await
            .unwrap();
        assert!(saved.success && native.success);
        assert_eq!(
            (saved.http_status, native.http_status),
            (Some(401), Some(401))
        );
        server.await.unwrap();
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            registry.to_string()
        );
        assert_eq!(db.get_provider_ids(&AppType::JoyCode).unwrap().len(), 1);
        std::fs::remove_file(path).unwrap();
        assert!(super::get_joycode_native_models(app.state())
            .await
            .unwrap()
            .is_empty());
        assert!(
            super::check_joycode_native_model(app.state(), "custom/ds".into())
                .await
                .is_err()
        );
    }

    /// The frontend reaches this command over IPC with `appType`, so it must
    /// accept the same app ids (aliases, any case) as the other commands.
    #[test]
    fn app_type_arg_accepts_the_same_ids_as_other_commands() {
        let db = Arc::new(Database::memory().unwrap());
        // Official providers fail before any network probe, which shows the
        // lookup found the provider under the right app.
        for app in [
            AppType::Claude,
            AppType::Kimi,
            AppType::Omp,
            AppType::Copilot,
            AppType::WorkBuddy,
            AppType::Codebuddy,
        ] {
            let mut provider = Provider::with_id(
                format!("official-{app}"),
                "Official".into(),
                json!({}),
                None,
            );
            provider.category = Some("official".into());
            db.save_provider(&app, &provider).unwrap();
        }
        let home = tempfile::tempdir().unwrap();
        let app = tauri::test::mock_builder()
            .manage(AppState::new(db))
            .manage(CopilotAuthState(Arc::new(tokio::sync::RwLock::new(
                CopilotAuthManager::new(home.path().to_path_buf()),
            ))))
            .invoke_handler(tauri::generate_handler![super::stream_check_provider])
            .build(tauri::test::mock_context(tauri::test::noop_assets()))
            .unwrap();
        let webview = tauri::WebviewWindowBuilder::new(&app, "main", Default::default())
            .build()
            .unwrap();
        let check = |app_type: &str, provider_id: &str| {
            tauri::test::get_ipc_response(
                &webview,
                tauri::webview::InvokeRequest {
                    cmd: "stream_check_provider".into(),
                    callback: tauri::ipc::CallbackFn(0),
                    error: tauri::ipc::CallbackFn(1),
                    url: "http://tauri.localhost".parse().unwrap(),
                    body: tauri::ipc::InvokeBody::Json(
                        json!({"appType": app_type, "providerId": provider_id}),
                    ),
                    headers: Default::default(),
                    invoke_key: tauri::test::INVOKE_KEY.to_string(),
                },
            )
            .unwrap_err()
        };

        let official = json!("Official providers do not expose a reachability-check target");
        for (app_type, provider_id) in [
            ("claude", "official-claude"),
            ("Claude", "official-claude"),
            (" CLAUDE ", "official-claude"),
            ("kimi-code", "official-kimi"),
            ("oh-my-pi", "official-omp"),
            ("github-copilot", "official-copilot"),
            ("work_buddy", "official-workbuddy"),
            ("codebuddy-code", "official-codebuddy"),
        ] {
            assert_eq!(check(app_type, provider_id), official, "{app_type}");
        }

        let unknown = check("open-code", "official-claude");
        let unknown = unknown.as_str().unwrap();
        assert!(
            unknown.contains("Unsupported app id: 'open-code'"),
            "{unknown}"
        );
    }
}
