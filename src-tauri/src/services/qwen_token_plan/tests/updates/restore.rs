use super::*;

#[tokio::test]
#[serial]
async fn restore_supersedes_live_revisions_even_without_sessions_or_cache() {
    let (_home, state) = manual_setup(false);
    let cache = &state.usage_cache;
    cache.invalidate_script(&APP, ID);
    let cards = [
        (APP, ID.into()),
        (AppType::Claude, ID.into()),
        (APP, "other".into()),
    ];
    let readers = cards.each_ref().map(|card| cache.qwen.revision(card));
    cache.invalidate_all();
    for (card, old) in cards.iter().zip(readers) {
        assert!(matches!(lock_for_publish(old, 0).await, Err(CANCELLED)));
        let fresh = cache.qwen.revision(card);
        let version = fresh.version();
        assert!(lock_for_publish(fresh, version).await.is_ok());
    }
}

#[tokio::test]
#[serial]
async fn restore_imported_manual_result_wins_when_old_read_finishes_last() {
    let (_home, state) = manual_setup(false);
    let card = (APP, ID.to_owned());
    let cache = &state.usage_cache;
    let events = Mutex::new(Vec::new());
    let (resume, paused) = tokio::sync::oneshot::channel();
    let (card, events, db) = (&card, &events, &state.db);
    let read = |fraction, wait: Option<tokio::sync::oneshot::Receiver<()>>| async move {
        let revision = cache.qwen.revision(card);
        let (row, guard) = cache.qwen.saved_provider(db, card).await.unwrap();
        let version = guard.version;
        drop(guard);
        if let Some(wait) = wait {
            wait.await.unwrap();
        }
        let snapshot = plan_usage(&json!({"per1MonthPercentage": fraction})).unwrap();
        cache
            .publish_script(
                card.clone(),
                Some(&row),
                revision,
                version,
                Ok(snapshot),
                |event| {
                    // A concurrent restore cannot pass the write barrier between
                    // validating the ticket and notifying the frontend/tray.
                    assert!(cache.qwen.generation.try_write().is_err());
                    events.lock().unwrap().push(event);
                },
            )
            .await
    };
    let old = read(0.1, Some(paused));
    tokio::pin!(old);
    assert!(futures::poll!(&mut old).is_pending());
    let source = Database::memory().unwrap();
    let b = manual("mock-b", "mock-s");
    source.save_provider(&APP, &b).unwrap();
    state
        .db
        .import_sql_string(&source.export_sql_string().unwrap())
        .unwrap();
    assert!(cache.with_script(&APP, ID, |_, _| ()).is_none());
    assert!(usage_binding(&APP, &saved(&state)) == usage_binding(&APP, &b));
    let prior = cache.next_script_sequence();
    let latest = read(0.9, None).await.unwrap();
    resume.send(()).unwrap();
    assert!(matches!(old.await, Err(e) if e == CANCELLED));
    assert_eq!(
        *events.lock().unwrap(),
        [json!({
            "kind": "script", "generation": 1, "sequence": prior + 1,
            "appType": "codex", "providerId": ID, "data": latest,
        })]
    );
    assert_eq!(
        cache.with_provider_script(&APP, ID, &b, |r, _| json!(r)),
        Some(json!(latest))
    );
    assert!(cache
        .with_provider_script(&APP, ID, &manual("mock-a", "mock-s"), |_, _| ())
        .is_none());
}

#[tokio::test]
#[serial]
async fn rotation_marker_survives_reader_release_but_not_a_restore() {
    let (_home, state) = manual_setup(false);
    let cache = &state.usage_cache;
    let db = &state.db;
    let card = (APP, ID.to_owned());
    let mut other = manual("mock-other", "mock-s");
    other.id = "other".into();
    db.save_provider(&APP, &other).unwrap();
    let publish = |card: Card| async move {
        let revision = cache.qwen.revision(&card);
        let (row, guard) = cache.qwen.saved_provider(db, &card).await.unwrap();
        let version = guard.version;
        drop(guard);
        let mut event = serde_json::Value::Null;
        cache
            .publish_script(
                card,
                Some(&row),
                revision,
                version,
                Ok(plan_usage(&json!({"per1MonthPercentage": 0.5})).unwrap()),
                |payload| event = payload,
            )
            .await
            .unwrap();
        event
    };
    let reset = cache.next_script_sequence() + 1;
    let rotated = manual("mock-b", "mock-s");
    db.save_provider(&APP, &rotated).unwrap();
    let fresh = publish(card.clone()).await;
    assert_eq!(fresh["resetSequence"], reset);
    assert_eq!(fresh["sequence"], reset + 1);
    db.save_provider(&APP, &rotated).unwrap();
    assert_eq!(publish(card.clone()).await["resetSequence"], reset);
    assert!(publish((APP, other.id))
        .await
        .get("resetSequence")
        .is_none());
    cache.invalidate_all();
    let restored = publish(card).await;
    assert_eq!(restored["generation"], 1);
    assert!(restored.get("resetSequence").is_none());
}

#[tokio::test]
#[serial]
async fn restore_sync_removal_and_recreation_cannot_revive_an_old_login_or_read() {
    let (_home, state) = setup(false);
    let card = (APP, ID.to_owned());
    let cache = &state.usage_cache;
    let old = cache.qwen.revision(&card);
    let cancel = cache.qwen.entries.lock().unwrap()[&card].cancel.subscribe();
    let empty = Database::memory()
        .unwrap()
        .export_sql_string_for_sync()
        .unwrap();
    state.db.import_sql_string_for_sync(&empty).unwrap();
    assert!(state.db.get_provider_by_id(ID, &APP).unwrap().is_none());
    assert!(cancel.has_changed().is_err());
    assert_card(&state, APP, &codex("original"), false);
    let latest = seed(&state, APP, &codex("original"));
    assert!(matches!(lock_for_publish(old, 0).await, Err(CANCELLED)));
    assert!(cache.qwen.connected_flow(&card, &saved(&state), latest));
    assert_original(&state);
}

#[tokio::test]
#[serial]
async fn restore_rejected_import_keeps_readers_but_identical_replacement_revokes_them() {
    let (_home, state) = setup(false);
    let card = (APP, ID.to_owned());
    let old = state.usage_cache.qwen.revision(&card);
    assert!(state.db.import_sql_string("BEGIN;").is_err());
    assert!(state.db.restore_from_backup("missing.db").is_err());
    assert_original(&state);
    assert!(lock_for_publish(old.clone(), 0).await.is_ok());
    state
        .db
        .import_sql_string(&state.db.export_sql_string().unwrap())
        .unwrap();
    assert_card(&state, APP, &codex("original"), false);
    assert!(matches!(lock_for_publish(old, 0).await, Err(CANCELLED)));
}

#[tokio::test]
#[serial]
async fn restore_backup_after_import_rejects_both_old_generations_even_on_aba() {
    let _home = TempUserHome::new();
    crate::settings::reload_settings().unwrap();
    let state = AppState::new(Arc::new(Database::init().unwrap()));
    let db = state.db.as_ref().clone();
    let cache = &state.usage_cache;
    let card = (APP, ID.to_owned());
    let a = manual("mock-a", "mock-s");
    db.save_provider(&APP, &a).unwrap();
    let backup = db.backup_database_file().unwrap().unwrap();
    let old_a = cache.qwen.revision(&card);
    let source = Database::memory().unwrap();
    let b = manual("mock-b", "mock-t");
    source.save_provider(&APP, &b).unwrap();
    db.import_sql_string(&source.export_sql_string().unwrap())
        .unwrap();
    let old_b = cache.qwen.revision(&card);
    cache_plan(&state, APP, &b);
    db.restore_from_backup(backup.file_name().unwrap().to_str().unwrap())
        .unwrap();
    assert!(usage_binding(&APP, &saved(&state)) == usage_binding(&APP, &a));
    assert!(cache.with_script(&APP, ID, |_, _| ()).is_none());
    for reader in [old_a, old_b] {
        assert!(matches!(lock_for_publish(reader, 0).await, Err(CANCELLED)));
    }
    let fresh = cache.qwen.revision(&card);
    assert!(lock_for_publish(fresh, 0).await.is_ok());
}

#[tokio::test]
#[serial]
async fn restore_neither_splits_nor_waits_on_a_card_being_saved() {
    let (_home, state) = manual_setup(false);
    let card = (APP, ID.to_owned());
    let cache = &state.usage_cache;
    let old = cache.qwen.revision(&card);
    let fresh = with_provider_change(&state, card.clone(), || {
        cache.invalidate_all();
        let fresh = cache.qwen.revision(&card);
        assert!(Arc::ptr_eq(&old.card, &fresh.card));
        assert!(fresh.card.serial.try_lock().is_err());
        state
            .db
            .save_provider(&APP, &manual("mock-b", "mock-s"))
            .unwrap();
        fresh
    });
    assert!(matches!(lock_for_publish(old, 0).await, Err(CANCELLED)));
    let version = fresh.version();
    assert_eq!(version, 1);
    assert!(lock_for_publish(fresh, version).await.is_ok());
}

#[tokio::test]
#[serial]
async fn restore_cancels_a_browser_read_without_removing_the_next_login() {
    let (_home, state) = setup(false);
    let card = (APP, ID.to_owned());
    let cache = &state.usage_cache;
    let sessions = &cache.qwen;
    let (p, guard) = sessions.saved_provider(&state.db, &card).await.unwrap();
    // Pause before HTTP by holding the session's credential lock.
    let auth = sessions
        .current(&card, &p, None, |s| s.auth.clone().unwrap())
        .unwrap();
    let _paused = auth.lock().await;
    let read = sessions.query(&card, &p, guard);
    tokio::pin!(read);
    assert!(futures::poll!(&mut read).is_pending());
    cache.invalidate_all();
    let new_flow = seed(&state, APP, &p);
    assert!(matches!(read.await, Err(CANCELLED)));
    assert!(sessions.connected_flow(&card, &p, new_flow));
    assert_original(&state);
}

#[tokio::test]
#[serial]
async fn restore_between_snapshot_and_browser_registration_cannot_recreate_a_flow() {
    let (_home, state) = setup(false);
    let card = (APP, ID.to_owned());
    let cache = &state.usage_cache;
    let (p, guard) = cache.qwen.saved_provider(&state.db, &card).await.unwrap();
    cache.invalidate_all();
    let offline = Endpoints {
        code: "invalid",
        ..QIANWEN
    };
    let login = cache
        .qwen
        .login_at(&offline, &card, &p, Uuid::new_v4(), guard, |_| {
            panic!("stale login opened a browser")
        });
    assert!(matches!(login.await, Err(CANCELLED)));
    assert_card(&state, APP, &p, false);
}
