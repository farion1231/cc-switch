use super::*;
use crate::error::AppError;
use crate::mode::current::{provider_for, Purpose};
use crate::scope::enable_only_for_test;

fn editor(state: &AppState, mut p: Provider) -> (Provider, EditorSave) {
    let base = ProviderService::editor_view(state, APP, &p.settings_config, None)
        .unwrap()
        .settings;
    let draft = std::mem::replace(&mut p.settings_config, base.clone());
    p.settings_config["auth"]["OPENAI_API_KEY"] = json!("edited");
    (
        p,
        EditorSave {
            base,
            draft: Some(draft),
            on_conflict: Default::default(),
        },
    )
}

fn refused<T>(result: std::result::Result<T, AppError>) {
    assert!(matches!(
        result,
        Err(AppError::Localized {
            key: "apps.not_enabled",
            ..
        })
    ));
}

#[test]
#[serial]
fn scope_add_and_editor_save_the_plan_and_report_live_changes() {
    let (_home, state) = setup(false);
    let _scope = enable_only_for_test(&[APP]);
    let mut p = codex("first");
    p.id = "first".into();
    let first = ProviderService::add_with_outcome(&state, APP, p, true).unwrap();
    assert!(first.client_config_changed);
    assert_eq!(
        provider_for(&state.db, &APP, Purpose::Direct)
            .unwrap()
            .as_deref(),
        Some("first")
    );
    let row = state.db.get_provider_by_id("first", &APP).unwrap().unwrap();
    assert!(matches!(
        usage_binding(&APP, &row),
        Some(Binding::Browser(_))
    ));
    assert_original(&state);

    let mut next = manual("mock-ak", "mock-sk");
    next.id = "second".into();
    let (p, edit) = editor(&state, next);
    let added =
        ProviderService::add_from_editor_with_outcome(&state, APP, p, true, Some(edit)).unwrap();
    assert!(!added.client_config_changed);
    let row = state
        .db
        .get_provider_by_id("second", &APP)
        .unwrap()
        .unwrap();
    assert_eq!(row.settings_config["auth"]["OPENAI_API_KEY"], "edited");
    assert!(matches!(
        usage_binding(&APP, &row),
        Some(Binding::Manual(..))
    ));
    assert_original(&state);
}

#[test]
#[serial]
fn scope_add_refuses_a_new_row_before_live_or_current_changes() {
    let (_home, state) = setup(false);
    let _scope = enable_only_for_test(&[AppType::Claude]);
    let mut p = codex("new");
    p.id = "new".into();
    refused(ProviderService::add(&state, APP, p, true));
    assert!(state.db.get_provider_by_id("new", &APP).unwrap().is_none());
    assert!(provider_for(&state.db, &APP, Purpose::Direct)
        .unwrap()
        .is_none());
    assert!(!crate::codex_config::get_codex_config_path().exists());
    assert!(!crate::codex_config::get_codex_auth_path().exists());
    assert_original(&state);
}

#[test]
#[serial]
fn scope_add_refuses_editor_upsert_before_session_or_live_changes() {
    let (_home, state) = setup(false);
    let (p, edit) = editor(&state, codex("original"));
    let _scope = enable_only_for_test(&[]);
    refused(ProviderService::add_from_editor(
        &state,
        APP,
        p,
        true,
        Some(edit),
    ));
    assert_original(&state);
    assert!(provider_for(&state.db, &APP, Purpose::Direct)
        .unwrap()
        .is_none());
    assert!(!crate::codex_config::get_codex_config_path().exists());
    assert!(!crate::codex_config::get_codex_auth_path().exists());
}

#[test]
#[serial]
fn scope_add_refuses_direct_agy_before_login_or_projection() {
    use crate::services::{agy_account::AgyAccountManager, provider::agy_direct};
    let (home, state) = setup(false);
    let accounts = AgyAccountManager::new(home.path().to_path_buf());
    let _scope = enable_only_for_test(&[APP]);
    let mut p = codex("original");
    p.settings_config = json!({
        "env": {"GEMINI_API_KEY": "mock", "GOOGLE_GEMINI_BASE_URL": PLAN_HOST},
        "config": {"model": {"name": "test-model"}}
    });
    refused(agy_direct::add_from_editor_with_outcome(
        &state, &accounts, p, None,
    ));
    assert!(state
        .db
        .get_provider_by_id(ID, &AppType::Agy)
        .unwrap()
        .is_none());
    assert!(provider_for(&state.db, &AppType::Agy, Purpose::Direct)
        .unwrap()
        .is_none());
    assert_original(&state);
}

#[test]
#[serial]
fn scope_add_refuses_import_upsert_and_precedes_kimi_validation() {
    let (_home, state) = setup(false);
    let mut kimi = codex("new");
    kimi.settings_config = json!({"provider":{"type":"kimi","oauth":{"key":"mock"}}});
    {
        let _scope = enable_only_for_test(&[]);
        refused(ProviderService::add_without_switching(
            &state,
            APP,
            codex("new"),
        ));
        refused(ProviderService::add_without_switching(
            &state,
            AppType::Kimi,
            kimi.clone(),
        ));
        assert_original(&state);
    }
    let _scope = enable_only_for_test(&[AppType::Kimi]);
    assert!(matches!(
        ProviderService::add(&state, AppType::Kimi, kimi, true),
        Err(AppError::InvalidInput(_))
    ));
    assert!(state
        .db
        .get_provider_by_id(ID, &AppType::Kimi)
        .unwrap()
        .is_none());
}
