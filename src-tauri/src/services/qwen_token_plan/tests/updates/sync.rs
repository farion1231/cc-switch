use super::*;
use crate::provider::UniversalProvider;

fn parent() -> UniversalProvider {
    let mut p = UniversalProvider::new(
        "plan".into(),
        "Shared".into(),
        "custom".into(),
        PLAN_HOST.into(),
        "mock-original".into(),
    );
    p.apps.codex = true;
    p.meta = codex("original").meta;
    p
}

#[tokio::test]
#[serial]
async fn universal_sync_only_revokes_on_committed_child_identity_change() {
    let (_home, state) = setup(false);
    let mut p = parent();
    let child = p.to_codex_provider().unwrap();
    let card = (APP, child.id.clone());
    seed(&state, APP, &child);
    let old = state.usage_cache.qwen.revision(&card);
    let sync = |p: &UniversalProvider| {
        ProviderService::upsert_universal(&state, p.clone()).unwrap();
        ProviderService::sync_universal_to_apps(&state, &p.id)
    };
    sync(&p).unwrap();
    assert_card(&state, APP, &child, true);
    p.api_key = "mock-changed".into();
    p.name = "Rejected".into();
    reject_write(&state, &p.name);
    assert!(sync(&p).is_err());
    assert_card(&state, APP, &child, true);
    assert!(lock_for_publish(old.clone(), 0).await.is_ok());
    p.name = "Updated".into();
    sync(&p).unwrap();
    assert!(matches!(lock_for_publish(old, 0).await, Err(CANCELLED)));
    assert_card(&state, APP, &child, false);
    assert_original(&state);
}

#[tokio::test]
#[serial]
async fn universal_child_removal_and_id_reuse_cancel_manual_reads() {
    let (_home, state) = setup(false);
    for delete_parent in [false, true] {
        let mut p = parent();
        p.meta = manual("mock-a", "mock-s").meta;
        let child = p.to_codex_provider().unwrap();
        ProviderService::upsert_universal(&state, p.clone()).unwrap();
        ProviderService::sync_universal_to_apps(&state, &p.id).unwrap();
        cache_plan(&state, APP, &child);
        let old = state.usage_cache.qwen.revision(&(APP, child.id.clone()));
        if delete_parent {
            ProviderService::delete_universal(&state, &p.id).unwrap();
        } else {
            p.apps.codex = false;
            ProviderService::upsert_universal(&state, p.clone()).unwrap();
            ProviderService::sync_universal_to_apps(&state, &p.id).unwrap();
        }
        assert!(state
            .db
            .get_provider_by_id(&child.id, &APP)
            .unwrap()
            .is_none());
        state.db.save_provider(&APP, &child).unwrap();
        assert!(matches!(lock_for_publish(old, 0).await, Err(CANCELLED)));
        assert_card(&state, APP, &child, false);
        assert_original(&state);
    }
}

#[tokio::test]
#[serial]
async fn native_pi_refresh_keeps_renames_but_supersedes_a_rotated_key() {
    let (_home, state) = setup(false);
    let _agent = crate::pi_config::test_support::TestAgentDir::new();
    let mut p = codex("original");
    p.settings_config = json!({
        "baseUrl": PLAN_HOST, "apiKey": "mock-original",
        "api":"openai-completions", "models":[{"id":"test"}]
    });
    seed(&state, AppType::Pi, &p);
    let old = state.usage_cache.qwen.revision(&(AppType::Pi, ID.into()));
    let mut config = p.settings_config.clone();
    config["name"] = json!("Renamed");
    crate::pi_config::insert_pi_provider(ID, &config).unwrap();
    ProviderService::list(&state, AppType::Pi).unwrap();
    assert!(lock_for_publish(old.clone(), 0).await.is_ok());
    assert_card(&state, AppType::Pi, &p, true);
    let mut changed = config.clone();
    changed["apiKey"] = json!("mock-changed");
    crate::pi_config::replace_pi_provider(ID, &config, &changed).unwrap();
    let rows = ProviderService::list(&state, AppType::Pi).unwrap();
    assert_eq!(rows[ID].settings_config, changed);
    assert!(matches!(lock_for_publish(old, 0).await, Err(CANCELLED)));
    assert_card(&state, AppType::Pi, &p, false);
    assert_original(&state);
}

#[tokio::test]
#[serial]
async fn direct_config_aba_revokes_a_paused_login_without_waiting_on_its_guard() {
    let (_home, state) = setup(false);
    let mut p = codex("original");
    p.id = "native".into();
    seed(&state, APP, &p);
    let sessions = &state.usage_cache.qwen;
    let card = (APP, p.id.clone());
    let revision = sessions.revision(&card);
    let (row, guard) = sessions.saved_provider(&state.db, &card).await.unwrap();
    // A native refresh can hold the switch lock while the editor owns the
    // card lock. The DB callback must not try to acquire the card lock.
    for key in ["other", "original"] {
        state
            .db
            .update_provider_settings_config(&APP, &p.id, &codex(key).settings_config)
            .unwrap();
    }
    assert_eq!(revision.version(), 2);
    assert_eq!(
        sessions
            .login(&card, &row, Uuid::new_v4(), guard, |_| panic!(
                "stale login opened"
            ))
            .await,
        Err(CANCELLED)
    );
    assert!(matches!(
        lock_for_publish(revision.clone(), 0).await,
        Err(CANCELLED)
    ));
    assert!(lock_for_publish(revision, 2).await.is_ok());
    assert_card(&state, APP, &p, false);
    assert_original(&state);
}

#[tokio::test]
#[serial]
async fn direct_rename_and_batch_delete_revoke_only_committed_rows() {
    let (_home, state) = setup(false);
    let mut p = codex("original");
    p.id = "source".into();
    seed(&state, APP, &p);
    let sessions = &state.usage_cache.qwen;
    let old = sessions.revision(&(APP, p.id.clone()));
    // The destination already exists. The failing insert rolls everything back.
    assert!(state
        .db
        .replace_provider_id(&APP, &p.id, &codex("other"))
        .is_err());
    assert!(lock_for_publish(old.clone(), 0).await.is_ok());
    assert_card(&state, APP, &p, true);
    let mut renamed = p.clone();
    renamed.id = "destination".into();
    let target = sessions.revision(&(APP, renamed.id.clone()));
    state.db.replace_provider_id(&APP, &p.id, &renamed).unwrap();
    assert!(matches!(lock_for_publish(old, 0).await, Err(CANCELLED)));
    assert_card(&state, APP, &p, false);
    assert_eq!(target.version(), 1);
    seed(&state, APP, &renamed);
    state
        .db
        .delete_provider_rows(&APP, &[renamed.id.clone(), "absent".into()])
        .unwrap();
    assert!(matches!(lock_for_publish(target, 1).await, Err(CANCELLED)));
    assert_card(&state, APP, &renamed, false);
    assert_original(&state);
}

#[tokio::test]
#[serial]
async fn removing_a_managed_account_only_revokes_cards_whose_credentials_changed() {
    let (_home, state) = setup(false);
    let mut p = codex("original");
    p.id = "bound".into();
    p.meta.as_mut().unwrap().auth_binding = Some(crate::provider::AuthBinding {
        source: crate::provider::AuthBindingSource::ManagedAccount,
        auth_provider: Some("codex_oauth".into()),
        account_id: Some("mock-account".into()),
    });
    seed(&state, APP, &p);
    let old = state.usage_cache.qwen.revision(&(APP, p.id.clone()));
    assert!(state
        .db
        .unbind_codex_managed_accounts(&["unrelated".into()])
        .unwrap()
        .is_empty());
    assert!(lock_for_publish(old.clone(), 0).await.is_ok());
    assert_eq!(
        state
            .db
            .unbind_codex_managed_accounts(&["mock-account".into()])
            .unwrap(),
        ["bound"]
    );
    assert!(matches!(lock_for_publish(old, 0).await, Err(CANCELLED)));
    assert_card(&state, APP, &p, false);
    assert_original(&state);
}
