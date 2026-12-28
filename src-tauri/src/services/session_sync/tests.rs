use super::*;

const ID: &str = "123e4567-e89b-12d3-a456-426614174000";
fn entry(revision: &str, device: &str) -> RemoteSession {
    RemoteSession {
        revision: revision.repeat(64),
        provider_id: "codex".into(),
        session_id: ID.into(),
        title: Some("Task".into()),
        project_dir: "/work".into(),
        created_at: 1,
        device_id: device.into(),
        modified_at: 1,
        size: 10,
        conflict: false,
        parent: None,
    }
}
#[test]
fn keeps_different_versions_and_marks_them_without_duplicate_copies() {
    let result = collect_sessions(vec![
        DeviceIndex {
            version: 1,
            device_id: ID.into(),
            entries: vec![entry("a", ID)],
        },
        DeviceIndex {
            version: 1,
            device_id: ID.into(),
            entries: vec![entry("b", ID), entry("a", ID)],
        },
    ]);
    assert_eq!(result.len(), 2);
    assert!(result.iter().all(|e| e.conflict));
}
#[test]
fn duplicate_revision_preserves_parent_from_another_device_in_either_order() {
    let peer = "223e4567-e89b-12d3-a456-426614174000";
    for reverse in [false, true] {
        let mut child = entry("b", peer);
        child.parent = Some("a".repeat(64));
        let mut indexes = vec![
            DeviceIndex {
                version: 1,
                device_id: ID.into(),
                entries: vec![entry("a", ID), entry("b", ID)],
            },
            DeviceIndex {
                version: 1,
                device_id: peer.into(),
                entries: vec![child],
            },
        ];
        if reverse {
            indexes.reverse();
        }
        let latest = collect_sessions(indexes);
        assert_eq!(latest.len(), 1);
        assert_eq!(latest[0].revision, "b".repeat(64));
        assert!(!latest[0].conflict);
    }
}

#[test]
fn circular_history_does_not_hide_sessions_or_independent_heads() {
    let mut a = entry("a", ID);
    let mut b = entry("b", ID);
    a.parent = Some(b.revision.clone());
    b.parent = Some(a.revision.clone());
    for entries in [vec![a.clone(), b.clone()], vec![a, b, entry("c", ID)]] {
        let count = entries.len();
        let result = collect_sessions(vec![DeviceIndex {
            entries,
            ..Default::default()
        }]);
        assert_eq!(result.len(), count);
        assert!(result.iter().all(|e| e.conflict));
    }
}

#[test]
fn disabled_clients_cannot_read_or_write_local_sessions() {
    let _scope = crate::scope::enable_only_for_test(&[crate::app_config::AppType::Codex]);
    assert!(publish::require_provider("claude").is_err());
    assert!(publish::require_provider("codex").is_ok());
    let _disabled = crate::scope::disable_features_for_test(&[Feature::Sessions]);
    assert!(publish::require_provider("codex").is_err());
    assert!(connect(Backend::Webdav).is_err());
}

#[test]
fn origin_tracks_each_destination_and_never_points_to_itself() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join(format!("{ID}.jsonl"));
    std::fs::write(&path, "before").unwrap();
    let source = || publish::Source::from_path("codex", path.clone(), root.path().into()).unwrap();
    let mut state = LocalState::default();
    let mut first = entry("b", ID);
    first.parent = Some("a".repeat(64));
    source().remember(&mut state, "webdav", &first);
    source().remember(&mut state, "s3", &entry("c", ID));
    let state: LocalState = serde_json::from_slice(&serde_json::to_vec(&state).unwrap()).unwrap();
    let before = source();
    let origin = before.origin(&state, "webdav").unwrap();
    assert_eq!(before.stamp, origin.stamp);
    let original_hash = before.content_hash().unwrap();
    assert_eq!(origin.clone().predecessor(&first.revision), first.parent);
    assert_eq!(
        origin.clone().predecessor(&"d".repeat(64)),
        Some(first.revision)
    );
    assert_eq!(
        before.origin(&state, "s3").unwrap().revision,
        "c".repeat(64)
    );
    std::fs::write(&path, "main changed").unwrap();
    assert_ne!(source().stamp, origin.stamp);
    assert!(source().origin(&state, "new").is_none());
    let changed_hash = source().content_hash().unwrap();
    assert_ne!(original_hash, changed_hash);
    let compressed = crate::codex_rollout_file::sibling(&path).unwrap();
    std::fs::write(
        &compressed,
        zstd::encode_all(&b"main changed"[..], 1).unwrap(),
    )
    .unwrap();
    let source = publish::Source::from_path("codex", compressed, root.path().into()).unwrap();
    assert_eq!(source.content_hash().unwrap(), changed_hash);
    assert_eq!(
        source.origin(&state, "webdav").unwrap().revision,
        origin.revision
    );
}

#[test]
fn switching_the_cloud_folder_revokes_automatic_upload_consent() {
    let mut old = settings::AppSettings::default();
    old.session_cloud_sync.auto_upload = true;
    old.webdav_sync = Some(Default::default());
    let mut new = old.clone();
    new.webdav_sync.as_mut().unwrap().password = "updated".into();
    settings::stop_upload_on_destination_change(&old, &mut new);
    assert!(new.session_cloud_sync.auto_upload);
    new.webdav_sync.as_mut().unwrap().profile = "other".into();
    settings::stop_upload_on_destination_change(&old, &mut new);
    assert!(!new.session_cloud_sync.auto_upload);
}

#[test]
fn rejects_unknown_protocol_and_path_injection() {
    let mut index = DeviceIndex {
        version: 1,
        device_id: ID.into(),
        entries: vec![entry("a", ID)],
    };
    let bytes = serde_json::to_vec(&index).unwrap();
    assert!(decode_index(&bytes, ID).is_ok());
    index.version = 2;
    assert!(decode_index(&serde_json::to_vec(&index).unwrap(), ID).is_err());
    let mut meta = entry("a", ID);
    meta.session_id = "../secret".into();
    assert!(object_name(&meta).is_err());
}
#[tokio::test]
async fn reuses_shared_encryption_and_refuses_wrong_keys() {
    let plain = serde_json::to_vec(&DeviceIndex {
        version: 1,
        device_id: ID.into(),
        entries: vec![entry("a", ID)],
    })
    .unwrap();
    let encrypted = encrypt(plain.clone(), "cloud key").await.unwrap();
    assert!(encrypted.starts_with(b"CCSWITCH ENC v2"));
    assert_eq!(
        decrypt(encrypted.clone(), "cloud key").await.unwrap(),
        plain
    );
    assert!(decrypt(encrypted, "other key").await.is_err());
}

#[test]
fn linear_revisions_show_only_the_latest_and_divergent_devices_keep_both() {
    let a = entry("a", ID);
    let mut b = entry("b", ID);
    b.parent = Some(a.revision.clone());
    let result = collect_sessions(vec![DeviceIndex {
        version: 1,
        device_id: ID.into(),
        entries: vec![a.clone(), b.clone()],
    }]);
    assert_eq!(result.len(), 1);
    assert!(!result[0].conflict);
    let mut c = entry("c", ID);
    c.parent = Some(a.revision.clone());
    let result = collect_sessions(vec![DeviceIndex {
        version: 1,
        device_id: ID.into(),
        entries: vec![a, b, c],
    }]);
    assert_eq!(result.len(), 2);
    assert!(result.iter().all(|e| e.conflict));
}

#[tokio::test]
async fn unreadable_peers_do_not_hide_valid_sessions_or_allow_unverified_writes() {
    use axum::{http::StatusCode, response::IntoResponse};
    const BROKEN: &str = "00000000-0000-4000-8000-000000000001";
    const OLD: &str = "00000000-0000-4000-8000-000000000002";
    const OFFLINE: &str = "00000000-0000-4000-8000-000000000003";
    const NEW: &str = "00000000-0000-4000-8000-000000000004";
    let valid = serde_json::to_vec(&DeviceIndex {
        version: 1,
        device_id: ID.into(),
        entries: vec![entry("a", ID)],
    })
    .unwrap();
    let good = encrypt(valid.clone(), "shared").await.unwrap();
    let stale = encrypt(valid, "old").await.unwrap();
    let malformed = encrypt(b"not json".to_vec(), "shared").await.unwrap();
    let app = axum::Router::new().fallback(move |request: axum::extract::Request| {
        let good = good.clone();
        let stale = stale.clone();
        let malformed = malformed.clone();
        async move {
            if request.method().as_str() == "PROPFIND" {
                let items: String = [BROKEN, OLD, OFFLINE, ID]
                    .into_iter()
                    .map(|id| format!("<response><href>/indexes/{id}.bin</href></response>"))
                    .collect();
                return (
                    StatusCode::MULTI_STATUS,
                    format!("<multistatus>{items}</multistatus>"),
                )
                    .into_response();
            }
            let path = request.uri().path();
            if path.ends_with(&format!("{ID}.bin")) {
                good.into_response()
            } else if path.ends_with(&format!("{OLD}.bin")) {
                stale.into_response()
            } else if path.ends_with(&format!("{BROKEN}.bin")) {
                malformed.into_response()
            } else if path.ends_with(&format!("{OFFLINE}.bin")) {
                StatusCode::SERVICE_UNAVAILABLE.into_response()
            } else {
                StatusCode::NOT_FOUND.into_response()
            }
        }
    });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let storage = |key: &str| {
        Storage::Webdav(crate::settings::WebDavSyncSettings {
            base_url: format!("http://{address}"),
            username: "user".into(),
            password: "test".into(),
            encryption_key: key.into(),
            ..Default::default()
        })
    };
    let shared = storage("shared");
    let wrong = storage("unknown");
    assert!(own_index(&shared, BROKEN).await.is_err());
    assert!(own_index(&shared, NEW).await.unwrap().entries.is_empty());
    assert!(own_index(&wrong, NEW).await.is_err());
    assert!(read_indexes(&wrong).await.is_err());
    let listing = read_indexes(&shared).await.unwrap();
    assert_eq!(listing.skipped_devices, 3);
    assert_eq!(listing.sessions.len(), 1);
    assert_eq!(listing.sessions[0].device_id, ID);
    server.abort();
}

#[tokio::test]
async fn listing_downloads_only_encrypted_device_indexes_for_both_transports() {
    use axum::{
        body::{to_bytes, Body},
        http::{Request, StatusCode},
        response::IntoResponse,
    };
    use std::sync::Arc;
    let metadata = serde_json::to_vec(&DeviceIndex {
        version: 1,
        device_id: ID.into(),
        entries: vec![entry("a", ID)],
    })
    .unwrap();
    let encrypted = Arc::new(sync_crypto::encrypt(&metadata, "cloud key").unwrap());
    let requests = Arc::new(tokio::sync::Mutex::new(Vec::new()));
    let app = axum::Router::new().fallback({
        let encrypted = encrypted.clone();
        let requests = requests.clone();
        move |request: Request<Body>| {
            let encrypted = encrypted.clone();
            let requests = requests.clone();
            async move {
                let (parts, body) = request.into_parts();
                let _ = to_bytes(body, 1024 * 1024).await.unwrap();
                requests.lock().await.push((parts.method.clone(), parts.uri.to_string(), parts.headers.clone()));
                if parts.method.as_str() == "PROPFIND" {
                    return (StatusCode::MULTI_STATUS, format!("<d:multistatus xmlns:d='DAV:'><d:response><d:href>/root/sessions/v1/default/indexes/{ID}.bin</d:href></d:response></d:multistatus>")).into_response();
                }
                if parts.uri.query().is_some_and(|q| q.contains("list-type")) {
                    return (StatusCode::OK, format!("<ListBucketResult><Contents><Key>root/sessions/v1/default/indexes/{ID}.bin</Key></Contents><IsTruncated>false</IsTruncated></ListBucketResult>")).into_response();
                }
                if parts.uri.path().ends_with(&format!("indexes/{ID}.bin")) {
                    return (StatusCode::OK, encrypted.as_ref().clone()).into_response();
                }
                (StatusCode::INTERNAL_SERVER_ERROR, "payload should not be requested").into_response()
            }
        }
    });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    let webdav = Storage::Webdav(crate::settings::WebDavSyncSettings {
        base_url: format!("http://{address}"),
        username: "user".into(),
        password: "password".into(),
        remote_root: "root".into(),
        encryption_key: "cloud key".into(),
        ..Default::default()
    });
    let s3 = Storage::S3(crate::settings::S3SyncSettings {
        endpoint: format!("http://{address}"),
        region: "region".into(),
        bucket: "bucket".into(),
        access_key_id: "access".into(),
        secret_access_key: "secret".into(),
        remote_root: "root".into(),
        encryption_key: "cloud key".into(),
        ..Default::default()
    });
    for storage in [&webdav, &s3] {
        let listing = read_indexes(storage).await.unwrap();
        assert_eq!(listing.skipped_devices, 0);
        assert_eq!(listing.sessions.len(), 1);
        assert_eq!(listing.sessions[0].revision, "a".repeat(64));
    }
    let calls = requests.lock().await;
    assert_eq!(calls.len(), 4);
    assert!(calls.iter().all(|(_, path, _)| !path.contains("objects/")));
    assert!(calls[0].2["authorization"]
        .to_str()
        .unwrap()
        .starts_with("Basic "));
    assert!(calls[2].2["authorization"]
        .to_str()
        .unwrap()
        .starts_with("AWS4-HMAC-SHA256 "));
    server.abort();
}

#[tokio::test]
async fn content_addressed_publish_and_restore_work_without_conditional_put() {
    use axum::{
        body::{to_bytes, Body},
        http::{Request, StatusCode},
        response::IntoResponse,
    };
    use std::sync::Arc;
    let objects = Arc::new(tokio::sync::Mutex::new(BTreeMap::<String, Vec<u8>>::new()));
    let writes = Arc::new(tokio::sync::Mutex::new(Vec::new()));
    let app = axum::Router::new().fallback({
        let objects = objects.clone();
        let writes = writes.clone();
        move |request: Request<Body>| {
            let objects = objects.clone();
            let writes = writes.clone();
            async move {
                let (parts, body) = request.into_parts();
                let bytes = to_bytes(body, MAX_TRANSFER_BYTES).await.unwrap();
                let path = parts.uri.path().to_string();
                if parts.method.as_str() == "MKCOL" {
                    return StatusCode::CREATED.into_response();
                }
                if parts.method.as_str() == "PUT" {
                    assert!(!parts.headers.contains_key("if-none-match"));
                    writes.lock().await.push(path.clone());
                    objects.lock().await.insert(path, bytes.to_vec());
                    return StatusCode::CREATED.into_response();
                }
                if parts.method.as_str() == "GET" {
                    return match objects.lock().await.get(&path) {
                        Some(bytes) => (StatusCode::OK, bytes.clone()).into_response(),
                        None => StatusCode::NOT_FOUND.into_response(),
                    };
                }
                StatusCode::METHOD_NOT_ALLOWED.into_response()
            }
        }
    });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    let storage = Storage::Webdav(crate::settings::WebDavSyncSettings {
        base_url: format!("http://{address}"),
        username: "user".into(),
        password: "password".into(),
        remote_root: "root".into(),
        encryption_key: "cloud key".into(),
        ..Default::default()
    });
    let temp = tempfile::tempdir().unwrap();
    let bytes = serde_json::to_vec(&serde_json::json!({
        "version":1,"providerId":"codex","sessionId":ID,"title":"Task",
        "projectDir":"/source","createdAt":1,"agents":{},"records":[
            {"type":"session_meta","payload":{"id":ID,"cwd":"/source","model_provider":"source"}},
            {"type":"response_item","payload":{"type":"message","role":"user",
             "content":[{"type":"input_text","text":"Remember this task"}]}}
        ]
    }))
    .unwrap();
    let mut meta = entry("a", ID);
    meta.revision = digest(&bytes);
    let mut batch = publish::Batch::new(
        &storage,
        DeviceIndex {
            version: 1,
            device_id: ID.into(),
            entries: Vec::new(),
        },
    );
    for _ in 0..2 {
        batch.stage(meta.clone(), bytes.clone()).await.unwrap();
    }
    batch.commit().await.unwrap();
    let index = own_index(&storage, ID).await.unwrap();
    assert_eq!(index.entries.len(), 1);
    let meta = index.entries[0].clone();
    let object = writes.lock().await[0].clone();
    objects.lock().await.remove(&object);
    assert!(download(&storage, &meta).await.is_err());
    let mut repair = publish::Batch::new(&storage, index);
    repair.stage(meta.clone(), bytes.clone()).await.unwrap();
    repair.commit().await.unwrap();
    let remote = download(&storage, &meta).await.unwrap();
    // Exercise JSON path escaping on Unix as well as Windows.
    let project = temp.path().join(r"project\workspace");
    std::fs::create_dir_all(&project).unwrap();
    let restored = archive::restore_into(
        remote,
        &project,
        &temp.path().join("codex"),
        Some("destination"),
    )
    .unwrap();
    let text = std::fs::read_to_string(restored).unwrap();
    let records: Vec<serde_json::Value> = text
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(records[0]["payload"]["cwd"], project.to_str().unwrap());
    assert_eq!(records[0]["payload"]["model_provider"], "destination");
    assert_eq!(
        records[1]["payload"]["content"][0]["text"],
        "Remember this task"
    );
    let writes = writes.lock().await;
    assert_eq!(writes.len(), 3);
    assert_eq!(writes[0], writes[2]);
    assert!(writes[0].contains("objects/codex/"));
    assert!(writes[1].contains("indexes/"));
    assert!(objects
        .lock()
        .await
        .values()
        .all(|b| b.starts_with(b"CCSWITCH ENC v2")));
    drop(writes);
    objects.lock().await.insert(object, vec![0; 10]);
    let mut retry = publish::Batch::new(&storage, own_index(&storage, ID).await.unwrap());
    assert!(retry.stage(meta, bytes).await.is_err());
    server.abort();
}
