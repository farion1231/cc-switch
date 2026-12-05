use super::run_db_task;
use crate::error::AppError;
use crate::services::pi_state::PiCurrentState;
use crate::services::ProviderService;
use crate::store::AppState;
use tauri::State;

/// Explicit providers in `models.json`, plus `defaultProvider` / `defaultModel` from `config.toml`
/// (which may name the built-in `step` provider with no explicit node). Same shape as Pi/OMP state.
fn current_state(state: &AppState) -> Result<PiCurrentState, AppError> {
    let _guard = futures::executor::block_on(state.proxy_service.lock_switch_for_app("stepcode"));
    let enabled_provider_ids = crate::stepcode_config::get_providers()?
        .into_keys()
        .collect();
    let (default_provider_id, default_model) =
        match crate::stepcode_config::read_stepcode_native_defaults() {
            Ok(defaults) => (defaults.default_provider, defaults.default_model),
            Err(error) => {
                // `read_stepcode_native_defaults` returns sanitized errors without TOML source
                // snippets; collapse any internal newlines so log output stays single-line.
                let sanitized = error.to_string().replace(['\r', '\n'], " ");
                log::warn!("Failed to read Step Code default provider: {sanitized}");
                (None, None)
            }
        };
    Ok(PiCurrentState {
        enabled_provider_ids,
        default_provider_id,
        default_model,
    })
}

#[tauri::command]
pub(crate) async fn get_stepcode_current_state(
    state: State<'_, AppState>,
) -> Result<PiCurrentState, String> {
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
