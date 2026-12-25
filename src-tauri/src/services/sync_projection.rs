//! Refresh derived live state after restoring shared configuration.

use std::sync::Mutex;

use crate::app_config::{AppType, InstalledSkill, McpServer};
use crate::database::Database;
use crate::error::AppError;
use crate::prompt::Prompt;
use crate::provider::Provider;
use crate::proxy::http_client;
use crate::services::{model_pricing, McpService, PromptService, ProviderService, SkillService};
use crate::settings;
use crate::store::AppState;

use super::webdav_merge::{
    acknowledge_projection_cleanup, application_generation, pending_projection_cleanup,
    ProjectionCleanup,
};

/// Call inside the sync lock, including when recovery applied data before a later error.
pub(crate) async fn project_sync_result(
    result: Result<serde_json::Value, AppError>,
    state: AppState,
    applied: bool,
) -> Result<serde_json::Value, AppError> {
    let applied = applied
        || result.as_ref().is_ok_and(|value| {
            value.get("applied").and_then(serde_json::Value::as_bool) == Some(true)
        });
    let cleanup_pending = pending_projection_cleanup(&state.db)
        .map(|pending| !pending.is_empty())
        .unwrap_or(true);
    if !applied && !cleanup_pending {
        return result;
    }
    let projection =
        tauri::async_runtime::spawn_blocking(move || run_post_import_sync(&state)).await;
    let warning = match projection {
        Ok(Ok(())) => None,
        Ok(Err(error)) => Some(error.to_string()),
        Err(error) => Some(error.to_string()),
    };
    if let Some(warning) = warning {
        log::warn!("[Sync] post-application projection failed: {warning}");
        if let Ok(mut value) = result {
            value["warning"] = serde_json::Value::String(warning);
            return Ok(value);
        }
    }
    result
}

/// Serialize database writes and proxy projection in the same order.
pub(crate) static PROXY_UPDATE: Mutex<()> = Mutex::new(());

/// Invalid restored routes fall back to a direct connection and report a warning.
pub(crate) fn reload_global_proxy_from_db(db: &Database) -> Result<(), String> {
    let _update = PROXY_UPDATE
        .lock()
        .map_err(|_| "Failed to lock global proxy update".to_string())?;
    let stored = db.get_global_proxy_url().map_err(|e| e.to_string())?;
    if let Err(error) = http_client::apply_proxy(stored.as_deref()) {
        let _ = http_client::apply_proxy(None);
        return Err(error);
    }
    Ok(())
}

fn cleanup_object<T: serde::de::DeserializeOwned>(
    cleanup: &ProjectionCleanup,
) -> Result<T, AppError> {
    cleanup
        .payload
        .get("object")
        .cloned()
        .and_then(|object| serde_json::from_value(object).ok())
        .ok_or_else(|| AppError::Config("Invalid persisted WebDAV cleanup object".into()))
}

fn cleanup_app(cleanup: &ProjectionCleanup) -> Result<AppType, AppError> {
    cleanup
        .payload
        .get("app_type")
        .and_then(serde_json::Value::as_str)
        .and_then(|app| app.parse().ok())
        .ok_or_else(|| AppError::Config("Invalid persisted WebDAV cleanup app".into()))
}

fn apply_projection_cleanup(state: &AppState, cleanup: &ProjectionCleanup) -> Result<(), AppError> {
    match cleanup.kind.as_str() {
        "mcp" => {
            let previous: McpServer = cleanup_object(cleanup)?;
            let mut failures = Vec::new();
            for app in previous.apps.enabled_apps() {
                let _guard = futures::executor::block_on(
                    state.proxy_service.lock_switch_for_app(app.as_str()),
                );
                if state.db.get_mcp_server_rows()?.get(&previous.id)?.is_some() {
                    return Ok(());
                }
                if let Err(error) = McpService::remove_server_from_app(&previous.id, &app) {
                    failures.push(format!("{} {error}", app.as_str()));
                }
            }
            if !failures.is_empty() {
                return Err(AppError::Message(failures.join("; ")));
            }
        }
        "skill" => {
            let previous: InstalledSkill = cleanup_object(cleanup)?;
            let mut failures = Vec::new();
            let source_hash = cleanup
                .payload
                .get("source_hash")
                .and_then(serde_json::Value::as_str);
            for app in previous.apps.enabled_apps() {
                if let Err(error) = SkillService::remove_deleted_deployment(
                    &state.db,
                    &previous.directory,
                    &app,
                    source_hash,
                ) {
                    failures.push(format!("{} {error}", app.as_str()));
                }
            }
            if !failures.is_empty() {
                return Err(AppError::Message(failures.join("; ")));
            }
        }
        "provider" => {
            let previous: Provider = cleanup_object(cleanup)?;
            let app = cleanup_app(cleanup)?;
            let was_current = cleanup
                .payload
                .get("was_current")
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(false);
            ProviderService::remove_deleted_projection(state, &app, &previous, was_current)?;
        }
        "prompt" => {
            let previous: Prompt = cleanup_object(cleanup)?;
            PromptService::remove_deleted_projection(state, &cleanup_app(cleanup)?, &previous)?;
        }
        _ => {
            return Err(AppError::Config(
                "Unknown persisted WebDAV cleanup kind".into(),
            ))
        }
    }
    Ok(())
}

fn run_projection_cleanup(state: &AppState, failures: &mut Vec<String>) {
    let pending = match pending_projection_cleanup(&state.db) {
        Ok(pending) => pending,
        Err(error) => {
            failures.push(format!("pending cleanup {error}"));
            return;
        }
    };
    for cleanup in pending {
        let result = apply_projection_cleanup(state, &cleanup)
            .and_then(|()| acknowledge_projection_cleanup(&state.db, &cleanup.id));
        if let Err(error) = result {
            failures.push(format!("{} cleanup {} {error}", cleanup.kind, cleanup.id));
        }
    }
}

/// Retry durable projection work before startup can import native configuration.
/// A failed cleanup must not be imported back into the database as a new object.
pub(crate) fn recover_before_startup_imports(state: &AppState) -> bool {
    let _sync_guard = futures::executor::block_on(super::sync_protocol::sync_mutex().lock());
    let pending = match pending_projection_cleanup(&state.db) {
        Ok(pending) => pending,
        Err(error) => {
            log::warn!(
                "[Sync] startup cleanup could not be read, native imports deferred: {error}"
            );
            return false;
        }
    };
    if !pending.is_empty() || application_generation() > 0 {
        if let Err(error) = run_post_import_sync(state) {
            log::warn!("[Sync] startup projection remains incomplete: {error}");
        }
    }
    match pending_projection_cleanup(&state.db) {
        Ok(pending) if pending.is_empty() => true,
        Ok(_) => {
            log::warn!("[Sync] pending cleanup remains, startup native imports deferred");
            false
        }
        Err(error) => {
            log::warn!(
                "[Sync] startup cleanup could not be read, native imports deferred: {error}"
            );
            false
        }
    }
}

pub(crate) fn run_post_import_sync(app_state: &AppState) -> Result<(), AppError> {
    let mut failures = Vec::new();

    run_projection_cleanup(app_state, &mut failures);

    if let Err(error) = ProviderService::sync_current_to_live(app_state) {
        failures.push(format!("live configuration: {error}"));
    }
    if let Err(error) = PromptService::sync_all_to_live(app_state) {
        failures.push(format!("prompts: {error}"));
    }
    if let Err(error) = McpService::sync_all_enabled(app_state) {
        failures.push(format!("MCP: {error}"));
    }
    for outcome in SkillService::resync_all_apps(&app_state.db) {
        if !outcome.ok {
            failures.push(format!(
                "Skills {}: {}",
                outcome.app,
                outcome.error.unwrap_or_else(|| outcome
                    .failed_skills
                    .into_iter()
                    .map(|skill| format!("{} {}", skill.directory, skill.error))
                    .collect::<Vec<_>>()
                    .join(", "))
            ));
        }
    }
    if let Err(error) = model_pricing::sync_local_model_pricing(&app_state.db) {
        failures.push(format!("model pricing: {error}"));
    }
    if let Err(error) = settings::reload_settings() {
        failures.push(format!("settings cache: {error}"));
    }

    match app_state.db.get_log_config() {
        Ok(log_config) => log::set_max_level(log_config.to_level_filter()),
        Err(error) => {
            log::set_max_level(log::LevelFilter::Info);
            failures.push(format!("runtime log level: {error}"));
        }
    }
    if let Err(error) = reload_global_proxy_from_db(&app_state.db) {
        failures.push(format!("global proxy: {error}"));
    }
    app_state.usage_cache.invalidate_all();

    if failures.is_empty() {
        Ok(())
    } else {
        Err(AppError::Message(format!(
            "部分导入后同步失败: {}",
            failures.join("; ")
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app_config::{AppType, McpApps, McpServer};
    use crate::test_support::TestHome;
    use serde_json::json;
    use serial_test::serial;
    use std::sync::Arc;

    fn queue(db: &Database, entries: serde_json::Value) {
        let conn = db.conn.lock().unwrap();
        crate::services::webdav_merge::create_sync_state_table(&conn).unwrap();
        conn.execute(
            "INSERT OR REPLACE INTO webdav_sync_state(scope,phase,captured) VALUES('__projection_cleanup__','projection_cleanup',?1)",
            [entries.to_string()],
        )
        .unwrap();
    }

    fn queue_deleted_provider(db: &Database, app: &AppType, previous: &Provider) {
        queue(
            db,
            json!([{
                "id":"deleted-provider",
                "kind":"provider",
                "payload":{"object":previous,"app_type":app.as_str(),"was_current":false}
            }]),
        );
    }

    #[test]
    #[serial]
    fn startup_native_import_preserves_deletion_until_explicit_import_restores_it() {
        let _home = TestHome::new();
        let state = AppState::new(Arc::new(Database::memory().unwrap()));
        let previous = Provider::with_id(
            "removed".into(),
            "Removed".into(),
            json!({"npm":"@ai-sdk/openai-compatible","options":{"baseURL":"https://example.invalid/v1","apiKey":"test"},"models":{"model":{"name":"Model"}}}),
            None,
        );
        crate::opencode_config::set_provider(&previous.id, previous.settings_config.clone())
            .unwrap();
        queue_deleted_provider(&state.db, &AppType::OpenCode, &previous);

        assert_eq!(
            crate::services::provider::import_native_on_startup(&state, &AppType::OpenCode)
                .unwrap(),
            0
        );
        assert!(!state
            .db
            .provider_exists(&previous.id, &AppType::OpenCode)
            .unwrap());
        assert!(crate::opencode_config::get_providers()
            .unwrap()
            .contains_key(&previous.id));

        assert_eq!(
            crate::services::provider::import_opencode_providers_from_live(&state).unwrap(),
            1
        );
        assert!(state
            .db
            .provider_exists(&previous.id, &AppType::OpenCode)
            .unwrap());
        let mut updated = previous.settings_config.clone();
        updated["models"]["model"]["name"] = json!("Updated Model");
        crate::opencode_config::set_provider(&previous.id, updated.clone()).unwrap();
        assert_eq!(
            crate::services::provider::import_native_on_startup(&state, &AppType::OpenCode)
                .unwrap(),
            1
        );
        assert_eq!(
            state
                .db
                .get_provider_by_id(&previous.id, &AppType::OpenCode)
                .unwrap()
                .unwrap()
                .settings_config,
            updated
        );
    }

    #[test]
    #[serial]
    fn automatic_grok_import_preserves_deleted_seed_and_explicit_import_can_restore_it() {
        let _home = TestHome::new();
        let state = AppState::new(Arc::new(Database::memory().unwrap()));
        let app = AppType::GrokBuild;
        let seed_id = crate::database::GROKBUILD_OFFICIAL_PROVIDER_ID;
        state
            .db
            .ensure_official_seed_by_id(seed_id, app.clone())
            .unwrap();
        let previous = state.db.get_provider_by_id(seed_id, &app).unwrap().unwrap();
        state.db.delete_provider(&app, seed_id).unwrap();
        queue_deleted_provider(&state.db, &app, &previous);
        let path = crate::grok_config::get_grok_config_path();
        crate::config::write_text_file(
            &path,
            r#"[models]
default = "grok-4.5"

[model."grok-4.5"]
model = "grok-4.5"
base_url = "https://example.invalid/v1"
name = "Imported"
api_key = "test"
api_backend = "responses"
context_window = 500000
"#,
        )
        .unwrap();

        assert!(
            crate::services::provider::import_default_config_on_startup(&state, app.clone())
                .unwrap()
        );
        assert!(state.db.provider_exists("default", &app).unwrap());
        state.db.init_default_official_providers().unwrap();
        assert!(!state.db.provider_exists(seed_id, &app).unwrap());

        state.db.delete_provider(&app, "default").unwrap();
        assert!(crate::services::provider::import_default_config(&state, app.clone()).unwrap());
        assert!(state.db.provider_exists(seed_id, &app).unwrap());
    }

    #[test]
    #[serial]
    fn pi_list_does_not_reimport_a_deleted_native_provider() {
        let _home = TestHome::new();
        let state = AppState::new(Arc::new(Database::memory().unwrap()));
        let previous = Provider::with_id(
            "removed".into(),
            "Removed".into(),
            json!({"name":"Removed","baseUrl":"https://example.invalid/v1","apiKey":"test","api":"openai-completions","models":[{"id":"model","name":"Model"}]}),
            None,
        );
        crate::pi_config::insert_pi_provider(&previous.id, &previous.settings_config).unwrap();
        queue_deleted_provider(&state.db, &AppType::Pi, &previous);

        assert!(!ProviderService::list(&state, AppType::Pi)
            .unwrap()
            .contains_key(&previous.id));
        assert!(!state
            .db
            .provider_exists(&previous.id, &AppType::Pi)
            .unwrap());
        assert!(crate::pi_config::pi_provider_exists(&previous.id).unwrap());

        state.db.save_provider(&AppType::Pi, &previous).unwrap();
        assert!(ProviderService::list(&state, AppType::Pi)
            .unwrap()
            .contains_key(&previous.id));
    }

    #[test]
    #[serial]
    fn omo_startup_keeps_deleted_variant_out_of_the_database_and_preserves_its_file() {
        let _home = TestHome::new();
        let state = AppState::new(Arc::new(Database::memory().unwrap()));
        let mut previous = Provider::with_id(
            format!("omo-{}", uuid::Uuid::new_v4()),
            "Removed OMO".into(),
            json!({"agents":{"planner":{"model":"custom/model"}}}),
            None,
        );
        previous.category = Some("omo".into());
        crate::services::OmoService::write_provider_config_to_file(
            &previous,
            &crate::services::omo::STANDARD,
        )
        .unwrap();
        let native =
            crate::services::OmoService::read_local_file(&crate::services::omo::STANDARD).unwrap();
        let before = std::fs::read(&native.file_path).unwrap();
        queue_deleted_provider(&state.db, &AppType::OpenCode, &previous);

        assert!(crate::services::OmoService::import_from_local_on_startup(
            &state,
            &crate::services::omo::STANDARD
        )
        .unwrap()
        .is_none());
        assert!(state
            .db
            .get_all_providers(&AppType::OpenCode)
            .unwrap()
            .is_empty());
        assert!(state
            .db
            .get_current_omo_provider(&AppType::OpenCode, "omo")
            .unwrap()
            .is_none());
        assert_eq!(std::fs::read(&native.file_path).unwrap(), before);
    }

    #[test]
    #[serial]
    fn passive_official_account_sync_respects_deletions_and_explicit_sign_in_restores_cards() {
        use crate::services::provider::official_account_cards::{
            official_account_card_id, sync_app_cards, sync_app_cards_automatically,
            OfficialAccountEntry, OFFICIAL_CARD_APPS,
        };
        let _home = TestHome::new();
        let state = AppState::new(Arc::new(Database::memory().unwrap()));
        let accounts = [OfficialAccountEntry {
            id: "saved-account".into(),
            login: "Saved account".into(),
        }];
        for (app, _) in OFFICIAL_CARD_APPS {
            assert_eq!(sync_app_cards(&state.db, app, &accounts).unwrap(), 1);
            let id = official_account_card_id(app, "saved-account");
            let previous = state.db.get_provider_by_id(&id, app).unwrap().unwrap();
            state.db.delete_provider(app, &id).unwrap();
            queue_deleted_provider(&state.db, app, &previous);

            assert_eq!(
                sync_app_cards_automatically(&state.db, app, &accounts).unwrap(),
                0
            );
            assert!(!state.db.provider_exists(&id, app).unwrap());
            assert_eq!(sync_app_cards(&state.db, app, &accounts).unwrap(), 1);
            assert!(state.db.provider_exists(&id, app).unwrap());
        }
    }

    #[test]
    #[serial]
    fn passive_agy_login_fallback_respects_deletion_while_explicit_fallback_can_restore_it() {
        use crate::services::provider::official_account_cards::{
            ensure_agy_native_login_card, native_login_card,
        };
        let _home = TestHome::new();
        let state = AppState::new(Arc::new(Database::memory().unwrap()));
        let relay = Provider::with_id("relay".into(), "Relay".into(), json!({}), None);
        state.db.save_provider(&AppType::Agy, &relay).unwrap();
        assert!(ensure_agy_native_login_card(&state.db, |_| false).unwrap());
        let previous = state
            .db
            .get_provider_by_id("agy-official", &AppType::Agy)
            .unwrap()
            .unwrap();
        state
            .db
            .delete_provider(&AppType::Agy, &previous.id)
            .unwrap();
        queue_deleted_provider(&state.db, &AppType::Agy, &previous);

        assert!(!ensure_agy_native_login_card(&state.db, |_| false).unwrap());
        assert!(!state
            .db
            .provider_exists(&previous.id, &AppType::Agy)
            .unwrap());
        let mut providers = state.db.get_all_providers(&AppType::Agy).unwrap();
        let restored = native_login_card(&state.db, &AppType::Agy, &mut providers).unwrap();
        assert_eq!(restored.id, previous.id);
        assert!(state
            .db
            .provider_exists(&previous.id, &AppType::Agy)
            .unwrap());
    }

    #[test]
    #[serial]
    fn qoder_list_keeps_deleted_account_cards_out_until_an_explicit_account_action() {
        use crate::qoder_accounts::{AccountProfile, AccountStore, Credential};
        let _home = TestHome::new();
        let state = AppState::new(Arc::new(Database::memory().unwrap()));
        let edition = crate::qoder_config::current_edition();
        let root = crate::qoder_accounts::absolute_root(edition).unwrap();
        let scope = crate::qoder_accounts::scope(edition, &root);
        let credential: Credential = serde_json::from_value(
            json!({"machineId":"fixture-machine","encryptedUser":"opaque-test-credential"}),
        )
        .unwrap();
        let mut store = AccountStore::load().unwrap();
        let account_id = store.import(
            &scope,
            credential,
            AccountProfile {
                email: Some("fixture@example.invalid".into()),
                ..Default::default()
            },
            None,
        );
        store.save().unwrap();
        let card_id = crate::services::provider::qoder::official_card_id(&account_id);
        ProviderService::list(&state, AppType::Qoder).unwrap();
        let previous = state
            .db
            .get_provider_by_id(&card_id, &AppType::Qoder)
            .unwrap()
            .unwrap();
        state.db.delete_provider(&AppType::Qoder, &card_id).unwrap();
        queue_deleted_provider(&state.db, &AppType::Qoder, &previous);

        assert!(!ProviderService::list(&state, AppType::Qoder)
            .unwrap()
            .contains_key(&card_id));
        assert!(!state.db.provider_exists(&card_id, &AppType::Qoder).unwrap());
        crate::services::provider::qoder::restore_official_card(&state, edition, &account_id)
            .unwrap();
        assert!(ProviderService::list(&state, AppType::Qoder)
            .unwrap()
            .contains_key(&card_id));
        assert!(state.db.provider_exists(&card_id, &AppType::Qoder).unwrap());
    }

    #[test]
    #[serial]
    fn projection_cleanup_removes_deleted_mcp_only_from_previously_enabled_apps() {
        let _home = TestHome::new();
        // Native writers skip applications that have never been initialized.
        std::fs::create_dir_all(crate::config::get_claude_config_dir()).unwrap();
        std::fs::create_dir_all(crate::gemini_config::get_gemini_dir()).unwrap();
        let state = AppState::new(Arc::new(Database::memory().unwrap()));
        let previous = McpServer {
            id: "removed".into(),
            name: "removed".into(),
            server: json!({"command":"echo","args":["removed"]}),
            apps: McpApps::only(&AppType::Claude),
            description: None,
            homepage: None,
            docs: None,
            tags: Vec::new(),
        };
        let mut unrelated = previous.clone();
        unrelated.id = "unrelated".into();
        crate::mcp::sync_single_server_to_claude(&previous.id, &previous.server).unwrap();
        crate::mcp::sync_single_server_to_claude(&unrelated.id, &unrelated.server).unwrap();
        crate::mcp::sync_single_server_to_gemini(&previous.id, &previous.server).unwrap();
        let initial_claude = crate::claude_mcp::read_mcp_servers_map().unwrap();
        assert!(initial_claude.contains_key("removed"));
        assert!(initial_claude.contains_key("unrelated"));
        assert!(crate::gemini_mcp::read_mcp_servers_map()
            .unwrap()
            .contains_key("removed"));
        queue(
            &state.db,
            json!([{
                "id":"deleted-mcp",
                "kind":"mcp",
                "payload":{"object":previous}
            }]),
        );

        let _ = run_post_import_sync(&state);

        let mut claude = crate::app_config::MultiAppConfig::default();
        crate::mcp::import_from_claude(&mut claude).unwrap();
        let servers = claude.mcp.servers.unwrap();
        assert!(!servers.contains_key("removed"));
        assert!(servers.contains_key("unrelated"));
        let mut gemini = crate::app_config::MultiAppConfig::default();
        crate::mcp::import_from_gemini(&mut gemini).unwrap();
        assert!(gemini.mcp.servers.unwrap().contains_key("removed"));
        assert!(pending_projection_cleanup(&state.db).unwrap().is_empty());
    }

    fn prompt(id: &str, enabled: bool) -> Prompt {
        Prompt {
            id: id.into(),
            name: id.into(),
            content: "owned prompt".into(),
            description: None,
            enabled,
            created_at: None,
            updated_at: None,
        }
    }

    #[test]
    #[serial]
    fn projection_cleanup_clears_deleted_prompt_and_preserves_external_content_for_retry() {
        let _home = TestHome::new();
        let state = AppState::new(Arc::new(Database::memory().unwrap()));
        let previous = prompt("removed", true);
        let path = crate::prompt_files::prompt_file_path(&AppType::Claude).unwrap();
        crate::config::write_text_file(&path, "external prompt").unwrap();
        queue(
            &state.db,
            json!([{"id":"deleted-prompt","kind":"prompt","payload":{"object":previous,"app_type":"claude"}}]),
        );

        let mut failures = Vec::new();
        run_projection_cleanup(&state, &mut failures);
        assert_eq!(failures.len(), 1);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "external prompt");
        assert_eq!(pending_projection_cleanup(&state.db).unwrap().len(), 1);

        crate::config::write_text_file(&path, &previous.content).unwrap();
        failures.clear();
        run_projection_cleanup(&state, &mut failures);
        assert!(failures.is_empty());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "");
        assert!(pending_projection_cleanup(&state.db).unwrap().is_empty());
    }

    #[test]
    #[serial]
    fn projection_cleanup_handles_pi_prompt_with_disabled_database_flag() {
        let _home = TestHome::new();
        let state = AppState::new(Arc::new(Database::memory().unwrap()));
        let previous = prompt("removed", false);
        let path = crate::prompt_files::prompt_file_path(&AppType::Pi).unwrap();
        crate::config::write_text_file(&path, &previous.content).unwrap();
        queue(
            &state.db,
            json!([{"id":"deleted-pi-prompt","kind":"prompt","payload":{"object":previous,"app_type":"pi"}}]),
        );

        let mut failures = Vec::new();
        run_projection_cleanup(&state, &mut failures);

        assert!(failures.is_empty());
        assert!(!path.exists());
        assert!(pending_projection_cleanup(&state.db).unwrap().is_empty());
    }

    #[test]
    #[serial]
    fn projection_cleanup_preserves_recreated_prompt_and_new_selection() {
        let _home = TestHome::new();
        let state = AppState::new(Arc::new(Database::memory().unwrap()));
        let previous = prompt("removed", true);
        let mut current = prompt("new-selection", true);
        current.content = "new selection".into();
        state.db.save_prompt(&AppType::Claude, &current).unwrap();
        let path = crate::prompt_files::prompt_file_path(&AppType::Claude).unwrap();
        crate::config::write_text_file(&path, &current.content).unwrap();
        queue(
            &state.db,
            json!([{"id":"deleted-prompt","kind":"prompt","payload":{"object":previous,"app_type":"claude"}}]),
        );

        let mut failures = Vec::new();
        run_projection_cleanup(&state, &mut failures);
        assert!(failures.is_empty());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), current.content);

        state
            .db
            .delete_prompt(&AppType::Claude, &current.id)
            .unwrap();
        state.db.save_prompt(&AppType::Claude, &previous).unwrap();
        queue(
            &state.db,
            json!([{"id":"deleted-prompt","kind":"prompt","payload":{"object":previous,"app_type":"claude"}}]),
        );
        run_projection_cleanup(&state, &mut failures);
        assert!(failures.is_empty());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), current.content);
    }

    #[test]
    #[serial]
    fn projection_cleanup_persists_across_restart_and_blocks_startup_reimport_on_failure() {
        let _home = TestHome::new();
        let previous = prompt("removed", true);
        let path = crate::prompt_files::prompt_file_path(&AppType::Claude).unwrap();
        crate::config::write_text_file(&path, "external prompt").unwrap();
        {
            let db = Database::init().unwrap();
            queue(
                &db,
                json!([{"id":"deleted-prompt","kind":"prompt","payload":{"object":previous,"app_type":"claude"}}]),
            );
        }
        let state = AppState::new(Arc::new(Database::init().unwrap()));

        assert!(!recover_before_startup_imports(&state));
        assert_eq!(pending_projection_cleanup(&state.db).unwrap().len(), 1);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "external prompt");

        crate::config::write_text_file(&path, &previous.content).unwrap();
        assert!(recover_before_startup_imports(&state));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "");
        assert!(pending_projection_cleanup(&state.db).unwrap().is_empty());
    }

    #[test]
    #[serial]
    fn projection_cleanup_invalid_state_blocks_startup_native_imports() {
        let _home = TestHome::new();
        let state = AppState::new(Arc::new(Database::memory().unwrap()));
        queue(
            &state.db,
            json!([{"id":"invalid-task","kind":"unknown","payload":{}}]),
        );

        assert!(!recover_before_startup_imports(&state));
        assert_eq!(pending_projection_cleanup(&state.db).unwrap().len(), 1);
    }

    fn skill(directory: &str) -> InstalledSkill {
        InstalledSkill {
            id: format!("local:{directory}"),
            name: directory.into(),
            description: None,
            directory: directory.into(),
            repo_host: None,
            repo_owner: None,
            repo_name: None,
            repo_branch: None,
            readme_url: None,
            apps: crate::app_config::SkillApps::only(&AppType::Claude),
            installed_at: 1,
            content_hash: None,
            updated_at: 0,
        }
    }

    #[test]
    #[serial]
    fn projection_cleanup_deleted_skill_copy_uses_saved_full_tree_hash() {
        let _home = TestHome::new();
        let state = AppState::new(Arc::new(Database::memory().unwrap()));
        let previous = skill("removed");
        let source = SkillService::get_ssot_dir()
            .unwrap()
            .join(&previous.directory);
        let native = SkillService::get_app_skills_dir(&AppType::Claude)
            .unwrap()
            .join(&previous.directory);
        for directory in [&source, &native] {
            std::fs::create_dir_all(directory.join(".config")).unwrap();
            std::fs::write(directory.join("SKILL.md"), "# owned skill").unwrap();
            std::fs::write(directory.join(".config/settings.json"), "owned").unwrap();
        }
        let source_hash = SkillService::cleanup_source_hash(&previous.directory)
            .unwrap()
            .unwrap();
        std::fs::remove_dir_all(&source).unwrap();
        std::fs::write(native.join(".config/settings.json"), "external").unwrap();
        queue(
            &state.db,
            json!([{"id":"deleted-skill","kind":"skill","payload":{"object":previous,"source_hash":source_hash}}]),
        );

        let mut failures = Vec::new();
        run_projection_cleanup(&state, &mut failures);
        assert_eq!(failures.len(), 1);
        assert_eq!(pending_projection_cleanup(&state.db).unwrap().len(), 1);
        assert_eq!(
            std::fs::read_to_string(native.join(".config/settings.json")).unwrap(),
            "external"
        );

        std::fs::write(native.join(".config/settings.json"), "owned").unwrap();
        failures.clear();
        run_projection_cleanup(&state, &mut failures);
        assert!(failures.is_empty());
        assert!(!native.exists());
        assert!(pending_projection_cleanup(&state.db).unwrap().is_empty());
    }

    #[test]
    #[serial]
    fn projection_cleanup_keeps_skill_recreated_at_the_same_directory() {
        let _home = TestHome::new();
        let state = AppState::new(Arc::new(Database::memory().unwrap()));
        let previous = skill("removed");
        let mut recreated = previous.clone();
        recreated.id = "local:recreated".into();
        state.db.save_skill(&recreated).unwrap();
        let native = SkillService::get_app_skills_dir(&AppType::Claude)
            .unwrap()
            .join(&previous.directory);
        std::fs::create_dir_all(&native).unwrap();
        std::fs::write(native.join("SKILL.md"), "newly created").unwrap();
        queue(
            &state.db,
            json!([{"id":"deleted-skill","kind":"skill","payload":{"object":previous,"source_hash":"old-hash"}}]),
        );

        let mut failures = Vec::new();
        run_projection_cleanup(&state, &mut failures);

        assert!(failures.is_empty());
        assert_eq!(
            std::fs::read_to_string(native.join("SKILL.md")).unwrap(),
            "newly created"
        );
        assert!(pending_projection_cleanup(&state.db).unwrap().is_empty());
    }

    #[tokio::test]
    #[serial]
    async fn projection_cleanup_retries_when_the_next_sync_is_unchanged() {
        let _home = TestHome::new();
        let state = AppState::new(Arc::new(Database::memory().unwrap()));
        let previous = prompt("removed", true);
        let path = crate::prompt_files::prompt_file_path(&AppType::Claude).unwrap();
        crate::config::write_text_file(&path, &previous.content).unwrap();
        queue(
            &state.db,
            json!([{"id":"deleted-prompt","kind":"prompt","payload":{"object":previous,"app_type":"claude"}}]),
        );

        let result = project_sync_result(Ok(json!({"status":"unchanged"})), state.clone(), false)
            .await
            .unwrap();

        assert_eq!(result["status"], "unchanged");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "");
        assert!(pending_projection_cleanup(&state.db).unwrap().is_empty());
    }
}
