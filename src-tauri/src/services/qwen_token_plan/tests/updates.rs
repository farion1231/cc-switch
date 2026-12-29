use super::*;
use crate::database::Database;
use crate::mode::operation::{self, failpoint};
use crate::provider::{ProviderMeta, UsageScript};
use crate::services::provider::{EditorSave, ProviderService};
use crate::store::AppState;
use crate::test_support::TempUserHome;
use serial_test::serial;

mod admission;
mod restore;
mod sync;

const APP: AppType = AppType::Codex;
const ID: &str = "plan";

fn script() -> UsageScript {
    serde_json::from_value(json!({
        "enabled": true, "language": "javascript", "code": "",
        "templateType": "token_plan", "codingPlanProvider": "qwen_token_plan"
    }))
    .unwrap()
}

fn codex(key: &str) -> Provider {
    let mut p = Provider::with_id(
        ID.into(),
        "Plan".into(),
        json!({
            "auth": {"OPENAI_API_KEY": key},
            "config": format!("model_provider = \"custom\"\n[model_providers.custom]\nname = \"custom\"\nbase_url = \"{PLAN_HOST}\"\nwire_api = \"responses\"\n")
        }),
        None,
    );
    p.meta = Some(ProviderMeta {
        usage_script: Some(script()),
        ..Default::default()
    });
    p
}

fn seed(state: &AppState, app: AppType, p: &Provider) -> Uuid {
    state.db.save_provider(&app, p).unwrap();
    let flow = seed_login(state, app.clone(), p);
    state.usage_cache.put_script(
        app,
        p.id.clone(),
        plan_usage(&json!({"per1MonthPercentage":0.74})).unwrap(),
    );
    flow
}

fn seed_login(state: &AppState, app: AppType, p: &Provider) -> Uuid {
    let flow = Uuid::new_v4();
    let expires = Utc::now() + chrono::Duration::hours(1);
    let auth = Credentials {
        bearer: "mock-root".into(),
        expires,
        console: Some("mock-derived".into()),
    };
    let session = Session {
        fingerprint: fingerprint(&app, p).unwrap(),
        flow,
        cancel: watch::channel(()).0,
        auth: Some(Arc::new(AsyncMutex::new(auth))),
        expires: Some(expires),
    };
    state
        .usage_cache
        .qwen
        .entries
        .lock()
        .unwrap()
        .insert((app.clone(), p.id.clone()), session);
    flow
}

fn setup(current: bool) -> (TempUserHome, AppState) {
    let home = TempUserHome::new();
    crate::settings::reload_settings().unwrap();
    let state = AppState::new(Arc::new(Database::memory().unwrap()));
    seed(&state, APP, &codex("original"));
    if current {
        state.db.set_current_provider(&APP, ID).unwrap();
    }
    (home, state)
}

fn manual(ak: &str, sk: &str) -> Provider {
    let mut p = codex("original");
    let usage = usage_mut(&mut p);
    usage.access_key_id = Some(ak.into());
    usage.secret_access_key = Some(sk.into());
    p
}

fn usage_mut(p: &mut Provider) -> &mut UsageScript {
    p.meta.as_mut().unwrap().usage_script.as_mut().unwrap()
}

fn cache_plan(state: &AppState, app: AppType, p: &Provider) {
    state.usage_cache.put_provider_script(
        app,
        p.id.clone(),
        Some(p),
        plan_usage(&json!({"per1MonthPercentage":0.3})).unwrap(),
    );
}

fn manual_setup(current: bool) -> (TempUserHome, AppState) {
    let (home, state) = setup(current);
    let card = (APP, ID.to_owned());
    assert!(state.usage_cache.qwen.remove(&card, None));
    let p = manual("mock-a", "mock-s");
    state.db.save_provider(&APP, &p).unwrap();
    cache_plan(&state, APP, &p);
    (home, state)
}

#[test]
#[serial]
fn browser_draft_keeps_the_manual_tray_snapshot_until_commit() {
    let (_home, state) = manual_setup(false);
    let cache = &state.usage_cache;
    let card = (APP, ID.to_owned());
    let p = saved(&state);
    let snapshot = || cache.with_provider_script(&APP, ID, &p, |_, at| at);
    let before = snapshot().unwrap();
    // Login and closing without Save both affect only browser-bound usage.
    cache.invalidate_qwen_browser(&APP, ID);
    let draft = seed_login(&state, APP, &p);
    assert!(cache.qwen.matches_snapshot(&APP, &p));
    assert_eq!(snapshot(), Some(before));
    assert!(cache
        .with_provider_script(&APP, ID, &manual("mock-a", "rotated"), |_, _| ())
        .is_none());
    assert!(cache.qwen.remove(&card, Some(draft)));
    cache.invalidate_qwen_browser(&APP, ID);
    assert_eq!(snapshot(), Some(before));

    let flow = seed_login(&state, APP, &p);
    let mut rejected = codex("original");
    rejected.settings_config["auth"] = Value::Null;
    assert!(ProviderService::update(&state, APP, None, rejected).is_err());
    assert_eq!(snapshot(), Some(before));
    ProviderService::update(&state, APP, None, codex("original")).unwrap();
    assert!(cache.with_script(&APP, ID, |_, _| ()).is_none());
    assert!(cache.qwen.connected_flow(&card, &saved(&state), flow));
    cache_plan(&state, APP, &saved(&state));
    cache.invalidate_qwen_browser(&APP, ID);
    assert!(cache.with_script(&APP, ID, |_, _| ()).is_none());
}

#[tokio::test]
#[serial]
async fn manual_rotations_supersede_only_the_changed_card() {
    let (_home, state) = manual_setup(false);
    let cache = &state.usage_cache;
    let revision = cache.qwen.revision(&(APP, ID.into()));
    let siblings = [(APP, "other".to_owned()), (AppType::Claude, ID.to_owned())];
    let other = siblings.each_ref().map(|card| cache.qwen.revision(card));
    for (app, id) in &siblings {
        cache.put_script(
            app.clone(),
            id.clone(),
            plan_usage(&json!({"per1MonthPercentage":0.2})).unwrap(),
        );
    }
    for next in [manual("mock-b", "mock-s"), manual("mock-b", "mock-t")] {
        let version = revision.version();
        ProviderService::update(&state, APP, None, next).unwrap();
        assert_eq!(revision.version(), version + 1);
        assert!(matches!(
            lock_for_publish(revision.clone(), version).await,
            Err(CANCELLED)
        ));
        assert!(cache.with_script(&APP, ID, |_, _| ()).is_none());
        cache_plan(&state, APP, &saved(&state));
        for ((app, id), rev) in siblings.iter().zip(&other) {
            assert_eq!(rev.version(), 0);
            assert!(cache.with_script(app, id, |_, _| ()).is_some());
        }
    }
}

#[tokio::test]
#[serial]
async fn manual_inflight_first_read_cannot_overwrite_newer_result_after_aba() {
    let (_home, state) = manual_setup(false);
    let card = (APP, ID.to_owned());
    let cache = &state.usage_cache;
    cache.invalidate_script(&APP, ID);
    // Pause a cache miss after reading the row, without a login or a cached result.
    let (resume, paused) = tokio::sync::oneshot::channel();
    let old = async {
        let revision = cache.qwen.revision(&card);
        let (_, guard) = cache.qwen.saved_provider(&state.db, &card).await.unwrap();
        let version = guard.version;
        drop(guard);
        paused.await.unwrap();
        let _guard = lock_for_publish(revision, version).await?;
        cache.put_script(
            APP,
            ID.into(),
            plan_usage(&json!({"per1MonthPercentage":0.1})).unwrap(),
        );
        Ok::<_, &'static str>(())
    };
    tokio::pin!(old);
    assert!(futures::poll!(&mut old).is_pending());
    ProviderService::update(&state, APP, None, manual("mock-b", "mock-s")).unwrap();
    ProviderService::update(&state, APP, None, manual("mock-a", "mock-s")).unwrap();
    let latest = plan_usage(&json!({"per1MonthPercentage":0.9})).unwrap();
    cache.put_script(APP, ID.into(), latest.clone());
    resume.send(()).unwrap();
    assert_eq!(old.await, Err(CANCELLED));
    assert_eq!(
        cache.with_script(&APP, ID, |r, _| json!(r)),
        Some(json!(latest))
    );
}

#[tokio::test]
#[serial]
async fn manual_equivalent_saves_keep_cache_and_reader() {
    let (_home, state) = manual_setup(false);
    let rev = state.usage_cache.qwen.revision(&(APP, ID.into()));
    let mut equivalent = manual(" mock-a ", "\tmock-s\n");
    usage_mut(&mut equivalent).coding_plan_provider = None;
    equivalent.notes = Some("Updated".into());
    for p in [saved(&state), equivalent] {
        ProviderService::update(&state, APP, None, p).unwrap();
        assert!(lock_for_publish(rev.clone(), 0).await.is_ok());
        assert!(state
            .usage_cache
            .with_provider_script(&APP, ID, &saved(&state), |_, _| ())
            .is_some());
    }
}

#[tokio::test]
#[serial]
async fn manual_mode_changes_invalidate_without_a_browser_session() {
    let (_home, state) = manual_setup(false);
    let cache = &state.usage_cache;
    let rev = cache.qwen.revision(&(APP, ID.into()));
    let mut disabled = manual("mock-a", "mock-s");
    usage_mut(&mut disabled).enabled = false;
    let mut other = codex("original");
    usage_mut(&mut other).template_type = Some("custom".into());
    for p in [
        disabled,
        manual("mock-a", "mock-s"),
        other,
        manual("mock-a", "mock-s"),
        codex("original"),
        manual("mock-a", "mock-s"),
        manual("mock-a", ""),
        manual("", "mock-s"),
        manual("  ", "\t"),
    ] {
        let before = rev.version();
        cache_plan(&state, APP, &saved(&state));
        ProviderService::update(&state, APP, None, p).unwrap();
        assert!(matches!(
            lock_for_publish(rev.clone(), before).await,
            Err(CANCELLED)
        ));
        assert!(cache.with_script(&APP, ID, |_, _| ()).is_none());
    }
}

#[tokio::test]
#[serial]
async fn manual_same_id_add_and_import_cannot_bypass_the_card_lock() {
    let (_home, state) = manual_setup(true);
    let cache = &state.usage_cache;
    let rev = cache.qwen.revision(&(APP, ID.into()));
    ProviderService::add(&state, APP, manual("mock-b", "mock-s"), false).unwrap();
    assert!(matches!(
        lock_for_publish(rev.clone(), 0).await,
        Err(CANCELLED)
    ));
    cache_plan(&state, APP, &saved(&state));
    ProviderService::add_without_switching(&state, APP, manual("mock-a", "mock-s")).unwrap();
    assert!(matches!(lock_for_publish(rev, 1).await, Err(CANCELLED)));
    assert!(cache.with_script(&APP, ID, |_, _| ()).is_none());
}

#[tokio::test]
#[serial]
async fn manual_pi_metadata_rotation_and_delete_cancel_old_reads() {
    let (_home, state) = manual_setup(false);
    let _pi = crate::pi_config::test_support::TestAgentDir::new();
    let mut p = manual("mock-a", "mock-s");
    p.settings_config = json!({"baseUrl": PLAN_HOST, "apiKey": "mock", "api": "openai-completions", "models": [{"id":"a"}]});
    usage_mut(&mut p).coding_plan_provider = None;
    state.db.save_provider(&AppType::Pi, &p).unwrap();
    let cache = &state.usage_cache;
    let rev = cache.qwen.revision(&(AppType::Pi, ID.into()));
    cache_plan(&state, AppType::Pi, &p);
    let usage = usage_mut(&mut p);
    usage.secret_access_key = Some("mock-t".into());
    ProviderService::update_pi_usage_script(&state, AppType::Pi, ID, usage.clone()).unwrap();
    assert!(matches!(
        lock_for_publish(rev.clone(), 0).await,
        Err(CANCELLED)
    ));
    assert!(cache.with_script(&AppType::Pi, ID, |_, _| ()).is_none());
    cache_plan(&state, AppType::Pi, &p);
    ProviderService::delete(&state, AppType::Pi, ID).unwrap();
    assert!(matches!(lock_for_publish(rev, 1).await, Err(CANCELLED)));
    assert!(cache.with_script(&AppType::Pi, ID, |_, _| ()).is_none());
    assert!(cache.with_script(&APP, ID, |_, _| ()).is_some());
}

#[tokio::test]
#[serial]
async fn manual_failed_validation_persistence_and_rollback_keep_the_saved_binding() {
    for failure in ["validation", "write", "mark", "pending"] {
        let (_home, state) = manual_setup(true);
        let cache = &state.usage_cache;
        let rev = cache.qwen.revision(&(APP, ID.into()));
        let mut next = manual("mock-a", "mock-t");
        match failure {
            "validation" => next.settings_config["auth"] = Value::Null,
            "write" => reject_write(&state, "Plan"),
            point => failpoint::crash_at(Some(point)),
        }
        let result = ProviderService::update(&state, APP, None, next);
        failpoint::crash_at(None);
        let error = result.unwrap_err().to_string();
        if matches!(failure, "mark" | "pending") {
            assert!(error.contains(&format!("injected crash at {failure}")));
        }
        let kept = failure != "pending";
        assert_eq!(
            binding(&APP, &saved(&state)) == binding(&APP, &manual("mock-a", "mock-s")),
            kept
        );
        assert_eq!(lock_for_publish(rev, 0).await.is_ok(), kept);
        assert_eq!(cache.with_script(&APP, ID, |_, _| ()).is_some(), kept);
        if !kept {
            operation::settle(&state.db, APP.as_str()).unwrap();
        }
    }
}

fn saved(state: &AppState) -> Provider {
    state.db.get_provider_by_id(ID, &APP).unwrap().unwrap()
}

fn assert_card(state: &AppState, app: AppType, original: &Provider, kept: bool) {
    let cache = &state.usage_cache;
    let card = (app.clone(), original.id.clone());
    // Check for actual eviction before connected() can lazily remove a mismatch.
    assert_eq!(cache.qwen.entries.lock().unwrap().contains_key(&card), kept);
    assert_eq!(cache.qwen.connected(&card, original), kept);
    assert_eq!(
        cache.with_script(&app, &card.1, |r, _| r.success),
        kept.then_some(true)
    );
}

fn assert_original(state: &AppState) {
    let original = codex("original");
    assert_eq!(saved(state).settings_config, original.settings_config);
    assert_card(state, APP, &original, true);
}

fn reject_write(state: &AppState, name: &str) {
    state
        .db
        .conn
        .lock()
        .unwrap()
        .execute_batch(&format!(
            "CREATE TEMP TRIGGER reject_write BEFORE UPDATE ON providers WHEN NEW.name = '{name}'
         BEGIN SELECT RAISE(ABORT, 'injected save failure'); END;"
        ))
        .unwrap();
}

#[test]
#[serial]
fn rejected_validation_preserves_session_and_cache() {
    let (_home, state) = setup(false);
    let mut p = codex("changed");
    p.settings_config["auth"] = Value::Null;
    assert!(ProviderService::update(&state, APP, None, p).is_err());
    assert_original(&state);
}

#[test]
#[serial]
fn failed_db_save_preserves_session_and_cache() {
    let (_home, state) = setup(false);
    reject_write(&state, "Plan");
    let error = ProviderService::update(&state, APP, None, codex("changed")).unwrap_err();
    assert!(
        error.to_string().contains("injected save failure"),
        "{error}"
    );
    assert_original(&state);
}

fn interrupted(state: &AppState, point: &str, editor: bool) -> String {
    let mut p = codex("changed");
    p.name = "Changed".into();
    let edit = editor.then(|| {
        let base = ProviderService::editor_view(state, APP, &saved(state).settings_config, None)
            .unwrap()
            .settings;
        p.settings_config = base.clone();
        p.settings_config["auth"]["OPENAI_API_KEY"] = json!("changed");
        EditorSave {
            base,
            draft: None,
            on_conflict: Default::default(),
        }
    });
    failpoint::crash_at(Some(point));
    let result = ProviderService::update_from_editor(state, APP, None, p, edit);
    failpoint::crash_at(None);
    let error = result.unwrap_err().to_string();
    assert!(
        error.contains(&format!("injected crash at {point}")),
        "{error}"
    );
    error
}

#[tokio::test]
#[serial]
async fn live_rollback_keeps_the_next_quota_query_working() {
    let (_home, state) = setup(true);
    interrupted(&state, "mark", false);
    assert!(!operation::has_pending(APP.as_str()));
    assert_original(&state);

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/gateway", listener.local_addr().unwrap());
    let app = Router::new()
        .route("/gateway", route(gateway))
        .with_state(Arc::new(Calls::default()));
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let endpoints = Endpoints {
        gateway: &url,
        issuer: &url,
        ..QIANWEN
    };
    let card = (APP, ID.into());
    let (provider, guard) = state
        .usage_cache
        .qwen
        .saved_provider(&state.db, &card)
        .await
        .unwrap();
    let result = state
        .usage_cache
        .qwen
        .query_at(&endpoints, &card, &provider, guard)
        .await
        .unwrap();
    assert!(result.success);
    assert_eq!(result.data.unwrap()[0].used, Some(74.0));
    server.abort();
}

#[test]
#[serial]
fn pending_or_failed_rollback_keeps_new_row_and_revokes_old_identity() {
    for point in ["pending", "published:0", "mark"] {
        let (_home, state) = setup(true);
        if point == "mark" {
            reject_write(&state, "Plan");
        }
        let error = interrupted(&state, point, false);
        if point == "mark" {
            assert!(error.contains("injected save failure"), "{error}");
            assert!(!operation::has_pending(APP.as_str()));
        } else {
            assert!(operation::has_pending(APP.as_str()));
            assert_card(&state, APP, &codex("original"), false);
            operation::settle(&state.db, APP.as_str()).unwrap();
            assert!(!operation::has_pending(APP.as_str()));
        }
        assert_eq!(
            saved(&state).settings_config,
            codex("changed").settings_config
        );
        assert_card(&state, APP, &codex("original"), false);
    }
}

#[test]
#[serial]
fn editor_rollback_preserves_but_committed_key_change_revokes() {
    let (_home, state) = setup(true);
    interrupted(&state, "mark", true);
    assert_original(&state);
    let mut p = saved(&state);
    let base = ProviderService::editor_view(&state, APP, &p.settings_config, None)
        .unwrap()
        .settings;
    p.settings_config = base.clone();
    p.settings_config["auth"]["OPENAI_API_KEY"] = json!("changed");
    let edit = EditorSave {
        base,
        draft: None,
        on_conflict: Default::default(),
    };
    ProviderService::update_from_editor(&state, APP, None, p, Some(edit)).unwrap();
    assert_eq!(saved(&state).resolve_usage_credentials(&APP).1, "changed");
    assert_card(&state, APP, &codex("original"), false);
}

#[test]
#[serial]
fn agy_direct_editor_reconciles_only_the_saved_identity() {
    use crate::services::agy_account::AgyAccountManager;
    use crate::services::provider::agy_direct;

    let (home, state) = setup(false);
    let accounts = AgyAccountManager::new(home.path().to_path_buf());
    let app = AppType::Agy;
    let mut original = codex("original");
    original.settings_config = json!({
        "env": {"GEMINI_API_KEY": "original", "GOOGLE_GEMINI_BASE_URL": PLAN_HOST},
        "config": {"model": {"name": "test-model"}}
    });
    seed(&state, app.clone(), &original);
    let mut edited = original.clone();
    edited.settings_config["env"]["GEMINI_API_KEY"] = json!("changed");
    failpoint::crash_at(Some("mark"));
    let result = agy_direct::save_from_editor(&state, &accounts, edited.clone(), None);
    failpoint::crash_at(None);
    assert!(result
        .unwrap_err()
        .to_string()
        .contains("injected crash at mark"));
    let key = || {
        state
            .db
            .get_provider_by_id(ID, &app)
            .unwrap()
            .unwrap()
            .resolve_usage_credentials(&app)
            .1
    };
    assert_eq!(key(), "original");
    assert_card(&state, app.clone(), &original, true);
    agy_direct::save_from_editor(&state, &accounts, edited, None).unwrap();
    assert_eq!(key(), "changed");
    assert_card(&state, app, &original, false);
    assert_original(&state);
}

#[test]
#[serial]
fn committed_incompatible_edits_revoke_only_the_target_card() {
    let (_home, state) = setup(false);
    let other = provider(PLAN_HOST, "other");
    let other = Provider {
        id: ID.into(),
        ..other
    };
    seed(&state, AppType::Claude, &other);
    for change in ["key", "endpoint", "disable", "auth"] {
        let original = codex("original");
        seed(&state, APP, &original);
        let mut p = original.clone();
        let s = p.meta.as_mut().unwrap().usage_script.as_mut().unwrap();
        match change {
            "key" => p = codex("changed"),
            "endpoint" => {
                p.settings_config["config"] = json!(p.settings_config["config"]
                    .as_str()
                    .unwrap()
                    .replace(PLAN_HOST, "https://dashscope.aliyuncs.com/v1"))
            }
            "disable" => s.enabled = false,
            _ => s.access_key_id = Some("mock".into()),
        }
        ProviderService::update(&state, APP, None, p).unwrap();
        assert_card(&state, APP, &original, false);
        assert!(!state
            .usage_cache
            .qwen
            .connected(&(APP, ID.into()), &saved(&state)));
        assert_card(&state, AppType::Claude, &other, true);
    }
}

#[test]
#[serial]
fn expired_session_cache_is_cleared_only_on_committed_change() {
    let (_home, state) = setup(false);
    let card = (APP, ID.into());
    let cache = &state.usage_cache;
    // An expired session can be removed by a read before the next refresh.
    cache
        .qwen
        .entries
        .lock()
        .unwrap()
        .get_mut(&card)
        .unwrap()
        .expires = Some(DateTime::<Utc>::UNIX_EPOCH);
    assert!(!cache.qwen.connected(&card, &saved(&state)));
    let mut rejected = codex("changed");
    rejected.settings_config["auth"] = Value::Null;
    assert!(ProviderService::update(&state, APP, None, rejected).is_err());
    assert_eq!(cache.with_script(&APP, ID, |r, _| r.success), Some(true));
    ProviderService::update(&state, APP, None, codex("changed")).unwrap();
    assert!(cache.with_script(&APP, ID, |_, _| ()).is_none());
}

#[test]
#[serial]
fn enabling_matching_draft_and_editing_notes_preserve_the_flow() {
    let (_home, state) = setup(false);
    let mut p = codex("original");
    p.meta = None;
    let flow = seed(&state, APP, &p);
    let sessions = &state.usage_cache.qwen;
    let card = (APP, ID.into());
    let mut rejected = codex("changed");
    rejected.settings_config["auth"] = Value::Null;
    assert!(ProviderService::update(&state, APP, None, rejected).is_err());
    assert!(sessions.connected_flow(&card, &p, flow));
    ProviderService::update(&state, APP, None, codex("original")).unwrap();
    assert!(sessions.connected_flow(&card, &saved(&state), flow));
    // The previous script's snapshot is unrelated to this new browser query.
    assert!(state.usage_cache.with_script(&APP, ID, |_, _| ()).is_none());
    state.usage_cache.put_script(
        APP,
        ID.into(),
        plan_usage(&json!({"per1MonthPercentage":0.74})).unwrap(),
    );
    let mut renamed = saved(&state);
    renamed.name = "New name".into();
    renamed.notes = Some("Notes".into());
    ProviderService::update(&state, APP, None, renamed).unwrap();
    assert_eq!(saved(&state).notes.as_deref(), Some("Notes"));
    assert_card(&state, APP, &p, true);
    assert!(state.usage_cache.qwen.remove(&(APP, ID.into()), Some(flow)));
}

#[test]
#[serial]
fn enabling_manual_usage_instead_of_the_draft_login_revokes_the_flow() {
    let (_home, state) = setup(false);
    let mut disabled = codex("original");
    let mut off = script();
    off.enabled = false;
    disabled.meta.as_mut().unwrap().usage_script = Some(off);
    seed(&state, APP, &disabled);
    let mut manual = codex("original");
    let mut credentials = script();
    credentials.access_key_id = Some("mock".into());
    manual.meta.as_mut().unwrap().usage_script = Some(credentials);
    ProviderService::update(&state, APP, None, manual).unwrap();
    assert_card(&state, APP, &disabled, false);
}

#[test]
#[serial]
fn deleting_an_unreadable_card_revokes_its_session_before_id_reuse() {
    let (_home, state) = setup(false);
    state
        .db
        .conn
        .lock()
        .unwrap()
        .execute(
            "UPDATE providers SET settings_config = '{' WHERE app_type = ?1 AND id = ?2",
            [APP.as_str(), ID],
        )
        .unwrap();
    assert!(state.db.get_provider_by_id(ID, &APP).is_err());
    ProviderService::delete(&state, APP, ID).unwrap();
    assert!(!state.db.provider_exists(ID, &APP).unwrap());
    let original = codex("original");
    state.db.save_provider(&APP, &original).unwrap();
    assert_card(&state, APP, &original, false);
}

#[test]
#[serial]
fn refused_delete_preserves_and_pi_rename_or_delete_revokes() {
    let (_home, state) = setup(true);
    assert!(ProviderService::delete(&state, APP, ID).is_err());
    assert_original(&state);
    let _pi = crate::pi_config::test_support::TestAgentDir::new();
    let mut p = codex("original");
    p.settings_config = json!({"baseUrl": PLAN_HOST, "apiKey": "mock", "api": "openai-completions", "models": [{"id":"a"}]});
    let app = AppType::Pi;
    seed(&state, app.clone(), &p);
    let mut renamed = p.clone();
    renamed.id = "renamed".into();
    ProviderService::update(&state, app.clone(), Some(ID), renamed.clone()).unwrap();
    assert!(state.db.get_provider_by_id(ID, &app).unwrap().is_none());
    assert_card(&state, app.clone(), &p, false);
    assert!(!state
        .usage_cache
        .qwen
        .connected(&(app.clone(), renamed.id.clone()), &renamed));
    seed(&state, app.clone(), &renamed);
    let mut disabled = script();
    disabled.enabled = false;
    let mut invalid = disabled.clone();
    invalid.auto_query_interval = Some(1441);
    assert!(
        ProviderService::update_pi_usage_script(&state, app.clone(), &renamed.id, invalid).is_err()
    );
    assert_card(&state, app.clone(), &renamed, true);
    ProviderService::update_pi_usage_script(&state, app.clone(), &renamed.id, disabled).unwrap();
    assert_card(&state, app.clone(), &renamed, false);
    seed(&state, app.clone(), &renamed);
    ProviderService::delete(&state, app.clone(), &renamed.id).unwrap();
    assert_card(&state, app, &renamed, false);
    assert_original(&state);
}

// Poll the same read as the IPC command while a different row is visible.
// The hook runs synchronously on the writer thread, so no scheduler timing is involved.
#[tokio::test]
#[serial]
async fn staged_row_cannot_evict_a_session_or_publish_stale_usage() {
    use futures::FutureExt;
    let (_home, state) = setup(true);
    let card = (APP, ID.to_string());
    let revision = state.usage_cache.qwen.revision(&card);
    let version = revision.version();
    let reader = state.clone();
    let waiting = Arc::new(AtomicUsize::new(0));
    let observed = waiting.clone();
    failpoint::on_before_publish(Some(Box::new(move |_, _| {
        assert_eq!(saved(&reader).resolve_usage_credentials(&APP).1, "changed");
        let card = (APP, ID.to_string());
        let sessions = &reader.usage_cache.qwen;
        assert!(sessions
            .saved_provider(&reader.db, &card)
            .now_or_never()
            .is_none());
        assert!(sessions.entries.lock().unwrap().contains_key(&card));
        assert!(!sessions.matches_snapshot(&APP, &saved(&reader)));
        let mut disabled = codex("original");
        disabled
            .meta
            .as_mut()
            .unwrap()
            .usage_script
            .as_mut()
            .unwrap()
            .enabled = false;
        assert!(!sessions.matches_snapshot(&APP, &disabled));
        observed.fetch_add(1, Ordering::SeqCst);
    })));
    interrupted(&state, "mark", false);
    failpoint::on_before_publish(None);
    assert_eq!(waiting.load(Ordering::SeqCst), 1);
    assert!(lock_for_publish(revision.clone(), version).await.is_ok());
    {
        let sessions = &state.usage_cache.qwen;
        let (p, _guard) = sessions.saved_provider(&state.db, &card).await.unwrap();
        assert!(sessions.connected(&card, &p));
    }
    assert_original(&state);
    assert!(state
        .usage_cache
        .qwen
        .matches_snapshot(&APP, &saved(&state)));

    // A request completed just before the save but hasn't published yet.
    ProviderService::update(&state, APP, None, codex("changed")).unwrap();
    assert!(matches!(
        lock_for_publish(revision, version).await,
        Err(CANCELLED)
    ));
    assert_card(&state, APP, &codex("original"), false);
}

#[test]
#[serial]
fn old_response_and_disconnect_cannot_remove_a_new_login() {
    let (_home, state) = setup(false);
    let old = codex("original");
    let stale = seed(&state, APP, &old);
    let card = (APP, ID.into());
    let sessions = &state.usage_cache.qwen;
    let cancelled = sessions
        .current(&card, &old, Some(stale), |s| s.cancel.subscribe())
        .unwrap();
    let changed = codex("changed");
    ProviderService::update(&state, APP, None, changed.clone()).unwrap();
    assert!(cancelled.has_changed().is_err());
    let fresh = seed(&state, APP, &changed);
    assert_eq!(
        sessions.current(&card, &old, Some(stale), |_| ()),
        Err(CANCELLED)
    );
    assert!(!sessions.remove(&card, Some(stale)));
    assert!(sessions.connected_flow(&card, &changed, fresh));
    assert_card(&state, APP, &changed, true);
}
