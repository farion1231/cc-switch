use super::run_db_task;
use crate::error::AppError;
use crate::services::ProviderService;
use crate::stepcode_config as cfg;
use crate::store::AppState;
use serde::Serialize;
use std::collections::BTreeSet;
use tauri::State;

/// Extends the Pi state with Step Code's credential availability and routing rules.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct StepCodeCurrentState {
    pub enabled_provider_ids: Vec<String>,
    pub default_provider_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default_model: Option<String>,
    pub native_auth_provider_ids: Vec<String>,
    pub reserved_default_model_ids: BTreeSet<String>,
}

fn current_state(state: &AppState) -> Result<StepCodeCurrentState, AppError> {
    let _guard = futures::executor::block_on(state.proxy_service.lock_switch_for_app("stepcode"));
    let providers = cfg::get_providers()?;
    let reserved_default_model_ids = providers
        .values()
        .flat_map(cfg::model_ids)
        .filter(|id| cfg::is_builtin_model(id))
        .map(str::to_owned)
        .collect();
    let (default_provider_id, default_model) = match cfg::read_stepcode_native_defaults() {
        Ok(defaults) => (defaults.default_provider, defaults.default_model),
        Err(error) => {
            // `read_stepcode_native_defaults` returns sanitized errors without TOML source
            // snippets; collapse any internal newlines so log output stays single-line.
            let sanitized = error.to_string().replace(['\r', '\n'], " ");
            log::warn!("Failed to read Step Code default provider: {sanitized}");
            (None, None)
        }
    };
    Ok(StepCodeCurrentState {
        enabled_provider_ids: providers.into_keys().collect(),
        default_provider_id,
        default_model,
        native_auth_provider_ids: cfg::native_auth_provider_ids(),
        reserved_default_model_ids,
    })
}

#[tauri::command]
pub(crate) async fn get_stepcode_current_state(
    state: State<'_, AppState>,
) -> Result<StepCodeCurrentState, String> {
    run_db_task(&state, |state| {
        current_state(state).map_err(|error| error.to_string())
    })
    .await
}

#[tauri::command]
pub(crate) async fn set_stepcode_default_model(
    state: State<'_, AppState>,
    provider_id: String,
    model_id: Option<String>,
) -> Result<bool, String> {
    run_db_task(&state, move |state| {
        ProviderService::set_stepcode_default_model(state, &provider_id, model_id.as_deref())
            .map(|()| true)
            .map_err(|error| error.to_string())
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::database::Database;
    use crate::stepcode_config::test_support::TestAgentDir;
    use serial_test::serial;
    use std::fs;
    use std::sync::Arc;

    fn write(models: &str, config: &str) {
        let root = crate::stepcode_config::get_stepcode_config_root().unwrap();
        fs::create_dir_all(&root).unwrap();
        fs::write(root.join("models.json"), models).unwrap();
        fs::write(root.join("config.toml"), config).unwrap();
    }

    #[test]
    #[serial]
    fn state_reports_routing_conflicts_and_auth_ids_without_credentials() {
        let _agent = TestAgentDir::new();
        let _env = crate::test_support::EnvVars::new().remove("STEPCODE_AUTH_PATH");
        let state = AppState::new(Arc::new(Database::memory().unwrap()));
        write(
            r#"{"providers":{"custom":{"models":[{"id":"STEP-3.5-FLASH:high"},{"id":"step-5"}]}}}"#,
            "",
        );
        fs::write(
            cfg::get_stepcode_auth_path().unwrap(),
            r#"{
            "step":{"type":"oauth","access":"fixture"},
            "custom":{"type":"api_key","key":"fixture"},
            "inactive":{"type":"oauth","access":"fixture"},
            "empty":{"type":"api_key","key":" "},
            "invalid":{"type":"oauth","key":"fixture"}
        }"#,
        )
        .unwrap();
        let data = serde_json::to_value(current_state(&state).unwrap()).unwrap();
        assert_eq!(
            data["reservedDefaultModelIds"],
            serde_json::json!(["STEP-3.5-FLASH:high"])
        );
        assert_eq!(
            data["nativeAuthProviderIds"],
            serde_json::json!(["custom", "inactive"])
        );
        assert!(!data.to_string().contains("fixture"));
    }

    #[test]
    #[serial]
    fn state_exposes_explicit_providers_and_tolerates_builtin_default() {
        let _agent = TestAgentDir::new();
        let state = AppState::new(Arc::new(Database::memory().unwrap()));
        write(
            r#"{"providers":{"managed":{"baseUrl":"https://api.example.com/v1","api":"openai-completions","models":[{"id":"model-a"}]},"native":{"baseUrl":"https://native.example"}}}"#,
            "defaultProvider = \"managed\"\ndefaultModel = \"model-a\"\n",
        );
        let current = current_state(&state).unwrap();
        assert_eq!(current.enabled_provider_ids, vec!["managed", "native"]);
        assert_eq!(current.default_provider_id.as_deref(), Some("managed"));
        assert_eq!(current.default_model.as_deref(), Some("model-a"));

        write(
            r#"{"providers":{}}"#,
            "defaultProvider = \"step\"\ndefaultModel = \"step-3.5-flash\"\n",
        );
        let builtin = current_state(&state).unwrap();
        assert!(builtin.enabled_provider_ids.is_empty());
        assert_eq!(builtin.default_provider_id.as_deref(), Some("step"));
        assert_eq!(builtin.default_model.as_deref(), Some("step-3.5-flash"));

        // Malformed config.toml degrades gracefully without failing state reads
        write(
            r#"{"providers":{"managed":{"baseUrl":"https://api.example.com/v1"}}}"#,
            "apiKey = \"sk-secret\" = broken\n",
        );
        let degraded = current_state(&state).unwrap();
        assert_eq!(degraded.enabled_provider_ids, vec!["managed"]);
        assert_eq!(degraded.default_provider_id, None);
        assert_eq!(degraded.default_model, None);
    }
}
