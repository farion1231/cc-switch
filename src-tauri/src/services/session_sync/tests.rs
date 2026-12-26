use super::*;

// Run each operation in a fresh process so settings and the origin map are
// reloaded exactly as they are after restarting CC Switch.
#[tokio::test]
#[ignore = "requires CC_SWITCH_SESSION_SYNC_REQUEST from scripts/test-session-sync.mjs"]
async fn session_sync_service_driver() {
    let path = std::path::PathBuf::from(
        std::env::var_os("CC_SWITCH_SESSION_SYNC_REQUEST").expect("request path"),
    );
    assert!(crate::config::test_home_override().is_some());
    let request: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    let backend: Backend = serde_json::from_value(request["backend"].clone()).unwrap();
    let started = std::time::Instant::now();
    let result: Result<serde_json::Value, String> = match request["action"].as_str().unwrap() {
        "upload" => upload(
            backend,
            serde_json::from_value(request["session"].clone()).unwrap(),
        )
        .await
        .map(|value| serde_json::to_value(value).unwrap()),
        "list" => list(backend)
            .await
            .map(|value| serde_json::to_value(value.sessions).unwrap()),
        "restore" => restore(
            backend,
            serde_json::from_value(request["session"].clone()).unwrap(),
            request["projectDir"].as_str().unwrap().into(),
        )
        .await
        .map(serde_json::Value::String),
        "preview" => preview(
            backend,
            serde_json::from_value(request["session"].clone()).unwrap(),
        )
        .await
        .map(|value| serde_json::to_value(value).unwrap()),
        "auto" => {
            crate::settings::set_session_cloud_sync(SyncOptions {
                enabled: true,
                auto_upload: true,
                backend,
            })
            .unwrap();
            start_worker();
            let mut revisions = Vec::new();
            let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(145);
            while tokio::time::Instant::now() < deadline {
                tokio::time::sleep(std::time::Duration::from_secs(2)).await;
                let entries = list(backend).await.unwrap_or_default().sessions;
                if let Some(entry) = entries
                    .first()
                    .filter(|entry| !revisions.contains(&entry.revision))
                {
                    revisions.push(entry.revision.clone());
                    if revisions.len() == 2 {
                        break;
                    }
                    // Only the subagent changes; the main transcript is untouched.
                    let source =
                        std::path::Path::new(request["session"]["sourcePath"].as_str().unwrap());
                    let directory = source.with_extension("").join("subagents");
                    std::fs::create_dir_all(&directory).unwrap();
                    std::fs::write(directory.join("agent-test.jsonl"), format!("{{\"type\":\"assistant\",\"sessionId\":\"{}\",\"message\":{{\"role\":\"assistant\",\"content\":\"Subagent continued\"}}}}\n", request["session"]["sessionId"].as_str().unwrap())).unwrap();
                }
            }
            if revisions.len() == 2 {
                Ok(serde_json::json!({"revisions":revisions,"intervalSeconds":60}))
            } else {
                Err("Automatic upload did not publish both main and subagent changes".into())
            }
        }
        action => panic!("unknown action: {action}"),
    };
    let response = match result {
        Ok(value) => serde_json::json!({"ok":true,"value":value}),
        Err(error) => serde_json::json!({"ok":false,"error":error}),
    };
    let mut response = response;
    response["elapsedMs"] = (started.elapsed().as_millis() as u64).into();
    std::fs::write(
        path.with_extension("response.json"),
        serde_json::to_vec(&response).unwrap(),
    )
    .unwrap();
}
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
fn scan_skips_unchanged_sources_and_retries_failed_uploads() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join(format!("{ID}.jsonl"));
    std::fs::write(&path, "main\n").unwrap();
    let source = path.to_str().unwrap().to_owned();
    let sessions = vec![crate::session_manager::SessionMeta {
        provider_id: "claude".into(),
        session_id: ID.into(),
        source_path: Some(source.clone()),
        title: None,
        summary: None,
        project_dir: None,
        created_at: None,
        last_active_at: None,
        resume_command: None,
    }];
    let (mut known, pending) = pending_uploads(sessions.clone(), KnownSources::new());
    assert_eq!(pending.len(), 1);
    known.insert(source.clone(), pending[0].1.clone());
    let (known, pending) = pending_uploads(sessions.clone(), known);
    assert!(pending.is_empty());
    let dir = path.with_extension("").join("subagents");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("agent-test.jsonl"), "changed\n").unwrap();
    let (known, changed) = pending_uploads(sessions.clone(), known);
    assert_eq!(changed.len(), 1);
    assert!(!known.contains_key(&source));
    let (_, retry) = pending_uploads(sessions, known);
    assert_eq!(retry.len(), 1);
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
#[test]
fn bounded_xml_listing_handles_namespaces_and_escaped_paths() {
    let webdav=br#"<d:multistatus xmlns:d="DAV:"><d:response><d:href>/sessions/indexes/a.bin</d:href></d:response><d:response><d:href>/sessions/indexes/</d:href></d:response></d:multistatus>"#;
    assert_eq!(listing::names(webdav, b"href", None, 2).unwrap(), ["a.bin"]);
    let s3=br#"<ListBucketResult><Contents><Key>indexes/a.bin</Key></Contents><IsTruncated>false</IsTruncated></ListBucketResult>"#;
    assert_eq!(
        listing::names(s3, b"Key", Some("indexes/"), 2).unwrap(),
        ["a.bin"]
    );
    assert!(listing::names(
        b"<ListBucketResult><IsTruncated>true</IsTruncated></ListBucketResult>",
        b"Key",
        None,
        2
    )
    .is_err());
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
    assert!(own_index(&shared, NEW).await.is_err());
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
    let source = temp.path().join("source.jsonl");
    let original=format!("{{\"type\":\"session_meta\",\"payload\":{{\"id\":\"{ID}\",\"cwd\":\"/source\",\"model_provider\":\"source\"}}}}\n{{\"type\":\"response_item\",\"payload\":{{\"type\":\"message\",\"role\":\"user\",\"content\":[{{\"type\":\"input_text\",\"text\":\"Remember this task\"}}]}}}}\n");
    std::fs::write(&source, &original).unwrap();
    // Construct the immutable archive through the same native decoder used by downloads.
    let records: Vec<serde_json::Value> = original
        .lines()
        .map(|s| serde_json::from_str(s).unwrap())
        .collect();
    let bytes=serde_json::to_vec(&serde_json::json!({"version":1,"providerId":"codex","sessionId":ID,"title":"Task","projectDir":"/source","createdAt":1,"records":records,"agents":{}})).unwrap();
    let mut meta = entry("a", ID);
    meta.revision = digest(&bytes);
    meta.size = bytes.len() as u64;
    storage
        .put(
            &object_name(&meta).unwrap(),
            encrypt(bytes.clone(), storage.passphrase()).await.unwrap(),
        )
        .await
        .unwrap();
    let index = DeviceIndex {
        version: 1,
        device_id: ID.into(),
        entries: vec![meta.clone()],
    };
    storage
        .put(
            &format!("indexes/{ID}.bin"),
            encrypt(serde_json::to_vec(&index).unwrap(), storage.passphrase())
                .await
                .unwrap(),
        )
        .await
        .unwrap();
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
    assert_ne!(text, original);
    let writes = writes.lock().await;
    assert!(writes[0].contains("objects/codex/"));
    assert!(writes[1].contains("indexes/"));
    assert!(objects
        .lock()
        .await
        .values()
        .all(|b| b.starts_with(b"CCSWITCH ENC v2")));
    server.abort();
}
