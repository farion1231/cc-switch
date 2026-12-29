use super::*;
use crate::services::{s3_sync, webdav_sync};
use crate::settings::{S3SyncSettings, WebDavSyncSettings};
use axum::{
    body::Bytes,
    http::{HeaderMap, Method, StatusCode, Uri},
    routing::any,
    Router,
};
use std::sync::{Arc, Mutex};

#[derive(Default)]
struct Store {
    files: BTreeMap<String, Bytes>,
    fail: Option<&'static str>,
}

#[tokio::test]
#[serial_test::serial]
async fn interrupted_upload_keeps_the_last_complete_snapshot() {
    let _home = crate::test_support::TestHome::new();
    let _ = rustls::crypto::ring::default_provider().install_default();
    let db = crate::Database::init().unwrap();
    for s3 in [false, true] {
        let storage = Arc::new(Mutex::new(Store::default()));
        let seen = storage.clone();
        let handler = move |method: Method, uri: Uri, headers: HeaderMap, body: Bytes| {
            let storage = storage.clone();
            async move {
                let key = uri.path().to_string();
                let mut store = storage.lock().unwrap();
                let empty = Bytes::new();
                let (code, bytes) = match method {
                    Method::PUT => {
                        if key.ends_with(REMOTE_MANIFEST) {
                            if store.files.contains_key(&key) {
                                assert_eq!(headers["if-match"], "\"original\"");
                            } else {
                                assert_eq!(headers["if-none-match"], "*");
                            }
                        }
                        if store.fail.is_some_and(|suffix| key.ends_with(suffix)) {
                            (StatusCode::PRECONDITION_FAILED, empty)
                        } else {
                            store.files.insert(key, body);
                            (StatusCode::CREATED, empty)
                        }
                    }
                    Method::GET | Method::HEAD => match store.files.get(&key) {
                        Some(b) => (StatusCode::OK, b.clone()),
                        None => (StatusCode::NOT_FOUND, empty),
                    },
                    Method::DELETE => {
                        store.files.remove(&key);
                        (StatusCode::NO_CONTENT, empty)
                    }
                    _ => (StatusCode::CREATED, empty),
                };
                (code, [("etag", "\"original\"")], bytes)
            }
        };
        let app = Router::new().route("/*path", any(handler));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = format!("http://{}", listener.local_addr().unwrap());
        let mut dav = WebDavSyncSettings {
            base_url: endpoint.clone(),
            username: "test".into(),
            ..Default::default()
        };
        let mut bucket = S3SyncSettings {
            endpoint,
            region: "test".into(),
            bucket: "test".into(),
            access_key_id: "test".into(),
            secret_access_key: "test".into(),
            ..Default::default()
        };
        let task = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let upload = async |dav: &mut WebDavSyncSettings, bucket: &mut S3SyncSettings| {
            if s3 {
                s3_sync::upload(&db, bucket, false).await
            } else {
                webdav_sync::upload(&db, dav, false).await
            }
        };
        // Three successful publications leave two generations and one manifest.
        for _ in 0..3 {
            upload(&mut dav, &mut bucket).await.unwrap();
        }
        assert_eq!(seen.lock().unwrap().files.len(), 5);
        for suffix in [REMOTE_DB_SQL, REMOTE_SKILLS_ZIP, REMOTE_MANIFEST] {
            db.save_prompt(
                &crate::AppType::Codex,
                &crate::Prompt {
                    id: "p".into(),
                    name: "Template".into(),
                    content: "changed".into(),
                    description: None,
                    enabled: false,
                    created_at: None,
                    updated_at: None,
                },
            )
            .unwrap();
            seen.lock().unwrap().fail = Some(suffix);
            assert!(upload(&mut dav, &mut bucket).await.is_err());
            if s3 {
                s3_sync::download(&db, &mut bucket).await.unwrap();
            } else {
                webdav_sync::download(&db, &mut dav).await.unwrap();
            }
            assert!(
                db.get_prompts(&crate::AppType::Codex).unwrap().is_empty(),
                "{suffix}"
            );
        }
        task.abort();
    }
}

#[test]
fn legacy_artifacts_keep_fixed_names_and_weak_etags_are_skipped() {
    assert_eq!(artifact_key(None, REMOTE_DB_SQL), "db.sql");
    assert_eq!(artifact_key(None, REMOTE_SKILLS_ZIP), "skills.zip");
    assert_eq!(manifest_condition(true, Some("W/\"old\"")), None);
}
