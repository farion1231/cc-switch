use super::*;
use std::io::{BufRead, Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar};
use std::thread::JoinHandle;

use crate::app_config::{McpApps, McpServer};
use crate::test_support::TestHome;
use serial_test::serial;

#[derive(Default)]
struct ServerState {
    files: BTreeMap<String, Vec<u8>>,
    head_writes: usize,
    ignore_conditions: bool,
    weak_etags: bool,
    fail_suffix: Option<String>,
    lose_head_response: bool,
    fail_head_reads: usize,
    replace_head_before_put: Option<Vec<u8>>,
    during_upload: Option<Box<dyn FnOnce() + Send>>,
    head_gate: Option<Arc<(Mutex<usize>, Condvar)>>,
    head_gate_remaining: usize,
    successor_after_lost_response: Option<SyncSnapshot>,
}

struct RemoteServer {
    url: String,
    state: Arc<Mutex<ServerState>>,
    stopped: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl RemoteServer {
    fn new() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let state = Arc::new(Mutex::new(ServerState::default()));
        let stopped = Arc::new(AtomicBool::new(false));
        let server_state = state.clone();
        let server_stopped = stopped.clone();
        let thread = std::thread::spawn(move || {
            let mut connections = Vec::new();
            while !server_stopped.load(Ordering::SeqCst) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        let state = server_state.clone();
                        connections.push(std::thread::spawn(move || respond(stream, &state)));
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(2));
                    }
                    Err(error) => panic!("test server accept failed: {error}"),
                }
            }
            for connection in connections {
                connection.join().unwrap();
            }
        });
        Self {
            url,
            state,
            stopped,
            thread: Some(thread),
        }
    }

    fn settings(&self) -> WebDavSyncSettings {
        WebDavSyncSettings {
            enabled: true,
            base_url: self.url.clone(),
            username: "test".into(),
            ..Default::default()
        }
    }

    fn head(&self) -> Option<Vec<u8>> {
        self.state
            .lock()
            .unwrap()
            .files
            .get("/cc-switch-sync/v3/default/head.json")
            .cloned()
    }
}

impl Drop for RemoteServer {
    fn drop(&mut self) {
        self.stopped.store(true, Ordering::SeqCst);
        self.thread.take().unwrap().join().unwrap();
    }
}

fn respond(mut stream: TcpStream, state: &Mutex<ServerState>) {
    stream
        .set_read_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    let mut reader = std::io::BufReader::new(&mut stream);
    let mut line = String::new();
    if reader.read_line(&mut line).unwrap_or(0) == 0 {
        return;
    }
    let mut parts = line.split_whitespace();
    let method = parts.next().unwrap().to_owned();
    let path = parts.next().unwrap().to_owned();
    let mut headers = BTreeMap::new();
    loop {
        line.clear();
        if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
            break;
        }
        if let Some((name, value)) = line.split_once(':') {
            headers.insert(name.to_ascii_lowercase(), value.trim().to_owned());
        }
    }
    let len = headers
        .get("content-length")
        .and_then(|s| s.parse::<usize>().ok())
        .unwrap_or(0);
    let mut body = vec![0; len];
    if reader.read_exact(&mut body).is_err() {
        return;
    }
    drop(reader);
    let callback = if method == "PUT" && path.ends_with("/config.json") {
        state.lock().unwrap().during_upload.take()
    } else {
        None
    };
    if let Some(callback) = callback {
        callback();
    }
    let gate = {
        let mut state = state.lock().unwrap();
        if method == "PUT" && path.ends_with("/head.json") && state.head_gate_remaining > 0 {
            state.head_gate_remaining -= 1;
            state.head_gate.clone()
        } else {
            None
        }
    };
    if let Some(gate) = gate {
        let (entered, ready) = &*gate;
        let mut count = entered.lock().unwrap();
        *count += 1;
        ready.notify_all();
        let (_count, timed_out) = ready
            .wait_timeout_while(count, Duration::from_secs(5), |count| *count < 2)
            .unwrap();
        assert!(
            !timed_out.timed_out(),
            "both clients must reach conditional publication"
        );
    }
    let mut state = state.lock().unwrap();
    let head = path.ends_with("/head.json");
    let mut response_body = Vec::new();
    let mut etag = None;
    let status = if state
        .fail_suffix
        .as_ref()
        .is_some_and(|suffix| path.ends_with(suffix))
    {
        "500 Internal Server Error"
    } else {
        match method.as_str() {
            "MKCOL" => "201 Created",
            "PROPFIND" => "207 Multi-Status",
            "DELETE" => {
                state.files.remove(&path);
                "204 No Content"
            }
            "GET" | "HEAD" => {
                if head && state.fail_head_reads > 0 {
                    state.fail_head_reads -= 1;
                    "500 Internal Server Error"
                } else if let Some(bytes) = state.files.get(&path) {
                    etag = Some(format!(
                        "{}\"{}\"",
                        if state.weak_etags { "W/" } else { "" },
                        sha256_hex(bytes)
                    ));
                    if method == "GET" {
                        response_body = bytes.clone();
                    }
                    "200 OK"
                } else {
                    "404 Not Found"
                }
            }
            "PUT" => {
                if head {
                    if let Some(competing_head) = state.replace_head_before_put.take() {
                        state.files.insert(path.clone(), competing_head);
                    }
                }
                let existing = state.files.get(&path);
                let condition_failed = !state.ignore_conditions
                    && (headers.get("if-none-match").is_some_and(|s| s == "*")
                        && existing.is_some()
                        || headers.get("if-match").is_some_and(|expected| {
                            existing.is_none_or(|bytes| {
                                expected != &format!("\"{}\"", sha256_hex(bytes))
                            })
                        }));
                if condition_failed {
                    "412 Precondition Failed"
                } else {
                    state.files.insert(path, body);
                    if head {
                        state.head_writes += 1;
                        if state.lose_head_response {
                            state.lose_head_response = false;
                            if let Some(successor) = state.successor_after_lost_response.take() {
                                publish_successor(&mut state, &successor);
                            }
                            let _ = stream.shutdown(Shutdown::Both);
                            return;
                        }
                    }
                    "201 Created"
                }
            }
            _ => "405 Method Not Allowed",
        }
    };
    let mut response = format!(
        "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n",
        response_body.len()
    );
    if let Some(etag) = etag {
        response.push_str(&format!("ETag: {etag}\r\n"));
    }
    response.push_str("\r\n");
    let _ = stream.write_all(response.as_bytes());
    let _ = stream.write_all(&response_body);
    let _ = stream.shutdown(Shutdown::Both);
}

fn publish_successor(state: &mut ServerState, snapshot: &SyncSnapshot) {
    let head_path = "/cc-switch-sync/v3/default/head.json";
    let parent: Head = serde_json::from_slice(&state.files[head_path]).unwrap();
    let id = uuid::Uuid::new_v4().to_string();
    let config = serde_json::to_vec(&snapshot.document).unwrap();
    let mut artifacts = BTreeMap::new();
    for (name, bytes) in [
        (CONFIG_FILE, config),
        (SKILLS_FILE, snapshot.skills_zip.clone()),
    ] {
        artifacts.insert(
            name.to_owned(),
            ArtifactMeta {
                sha256: sha256_hex(&bytes),
                size: bytes.len() as u64,
            },
        );
        state.files.insert(
            format!("/cc-switch-sync/v3/default/snapshots/{id}/{name}"),
            bytes,
        );
    }
    let manifest = Manifest {
        common: SyncManifest {
            format: PROTOCOL_FORMAT.into(),
            version: VERSION,
            db_compat_version: None,
            device_name: "Second client".into(),
            created_at: Utc::now().to_rfc3339(),
            artifacts,
            snapshot_id: id.clone(),
            encryption: None,
        },
        revision: parent.revision + 1,
        parent: Some(parent),
    };
    let bytes = serde_json::to_vec(&manifest).unwrap();
    let head = Head {
        format: PROTOCOL_FORMAT.into(),
        version: VERSION,
        snapshot_id: id.clone(),
        revision: manifest.revision,
        manifest_sha256: sha256_hex(&bytes),
    };
    state.files.insert(
        format!("/cc-switch-sync/v3/default/snapshots/{id}/{MANIFEST_FILE}"),
        bytes,
    );
    state
        .files
        .insert(head_path.into(), serde_json::to_vec(&head).unwrap());
    state.head_writes += 1;
}

fn save(db: &Database, id: &str, name: &str) {
    db.save_mcp_server(&McpServer {
        id: id.into(),
        name: name.into(),
        server: json!({"command":"node","args":[id]}),
        apps: McpApps::default(),
        description: None,
        homepage: None,
        docs: None,
        tags: vec![],
    })
    .unwrap();
}

fn names(db: &Database) -> Vec<String> {
    let mut result = db
        .get_all_mcp_servers()
        .unwrap()
        .into_values()
        .map(|s| s.name)
        .collect::<Vec<_>>();
    result.sort();
    result
}

#[tokio::test]
#[serial]
async fn v3_first_sync_preserves_hidden_skills_files_and_local_history() {
    let _home = TestHome::new();
    let server = RemoteServer::new();
    let mut settings = server.settings();
    let db = Database::memory().unwrap();
    let skills = crate::services::skill::SkillService::get_ssot_dir().unwrap();
    for (path, bytes) in [
        ("one/SKILL.md", b"skill".as_slice()),
        ("one/.env", b"TOKEN=local".as_slice()),
        ("one/.metadata/config.json", b"metadata".as_slice()),
        ("one/.git/config", b"local-history".as_slice()),
        ("one/.cache/result", b"local-cache".as_slice()),
    ] {
        let path = skills.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, bytes).unwrap();
    }

    synchronize(&db, &mut settings, None).await.unwrap();

    assert_eq!(
        std::fs::read(skills.join("one/.env")).unwrap(),
        b"TOKEN=local"
    );
    assert_eq!(
        std::fs::read(skills.join("one/.metadata/config.json")).unwrap(),
        b"metadata"
    );
    assert_eq!(
        std::fs::read(skills.join("one/.git/config")).unwrap(),
        b"local-history"
    );
    assert_eq!(
        std::fs::read(skills.join("one/.cache/result")).unwrap(),
        b"local-cache"
    );
    let remote = read_remote(&settings, &auth(&settings))
        .await
        .unwrap()
        .unwrap();
    assert!(remote.snapshot.document.files.contains_key("one/.env"));
    assert!(remote
        .snapshot
        .document
        .files
        .contains_key("one/.metadata/config.json"));
    assert!(!remote
        .snapshot
        .document
        .files
        .contains_key("one/.git/config"));
    assert!(!remote
        .snapshot
        .document
        .files
        .contains_key("one/.cache/result"));
}

#[tokio::test]
#[serial]
async fn independent_offline_additions_and_deletions_converge_in_either_order() {
    let _home = TestHome::new();
    for reverse in [false, true] {
        let server = RemoteServer::new();
        let mut settings = server.settings();
        let a = Database::memory().unwrap();
        let b = Database::memory().unwrap();
        for db in [&a, &b] {
            for id in ["common", "old-a", "old-b"] {
                save(db, id, id);
            }
        }
        synchronize(&a, &mut settings, None).await.unwrap();
        synchronize(&b, &mut settings, None).await.unwrap();
        a.delete_mcp_server("old-a").unwrap();
        b.delete_mcp_server("old-b").unwrap();
        save(&a, "new-a", "new-a");
        save(&b, "new-b", "new-b");
        let order = if reverse { [&b, &a, &b] } else { [&a, &b, &a] };
        for db in order {
            synchronize(db, &mut settings, None).await.unwrap();
        }
        assert_eq!(names(&a), ["common", "new-a", "new-b"]);
        assert_eq!(names(&b), ["common", "new-a", "new-b"]);
        let previous = server.head();
        assert_eq!(
            synchronize(&a, &mut settings, None).await.unwrap()["status"],
            "unchanged"
        );
        assert_eq!(server.head(), previous);
    }
}

#[tokio::test]
#[serial]
async fn conflict_choices_are_bound_to_the_compared_content() {
    let _home = TestHome::new();
    let server = RemoteServer::new();
    let mut settings = server.settings();
    let a = Database::memory().unwrap();
    let b = Database::memory().unwrap();
    save(&a, "same", "original");
    synchronize(&a, &mut settings, None).await.unwrap();
    synchronize(&b, &mut settings, None).await.unwrap();
    save(&a, "same", "edited-a");
    save(&b, "same", "edited-b");
    synchronize(&a, &mut settings, None).await.unwrap();
    let conflict = synchronize(&b, &mut settings, None).await.unwrap();
    assert_eq!(conflict["status"], "conflicts");
    assert_eq!(names(&b), ["edited-b"]);
    assert!(!conflict.to_string().contains("command"));
    let choices = conflict["conflicts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| (item["id"].as_str().unwrap().to_owned(), "remote".to_owned()))
        .collect();
    let resolution = ResolutionRequest {
        token: conflict["token"].as_str().unwrap().into(),
        choices,
    };
    save(&b, "same", "edited-again");
    let refreshed = synchronize(&b, &mut settings, Some(resolution))
        .await
        .unwrap();
    assert_eq!(refreshed["status"], "conflicts");
    assert_ne!(refreshed["token"], conflict["token"]);
    let choices = refreshed["conflicts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| (item["id"].as_str().unwrap().to_owned(), "remote".to_owned()))
        .collect();
    let resolution = ResolutionRequest {
        token: refreshed["token"].as_str().unwrap().into(),
        choices,
    };
    synchronize(&b, &mut settings, Some(resolution))
        .await
        .unwrap();
    assert_eq!(names(&b), ["edited-a"]);
}

#[tokio::test]
#[serial]
async fn interrupted_artifact_upload_keeps_the_published_snapshot_unchanged() {
    let _home = TestHome::new();
    let server = RemoteServer::new();
    let mut settings = server.settings();
    let db = Database::memory().unwrap();
    save(&db, "original", "original");
    synchronize(&db, &mut settings, None).await.unwrap();
    let previous = server.head();
    save(&db, "new", "new");
    server.state.lock().unwrap().fail_suffix = Some("/skills.zip".into());
    assert!(synchronize(&db, &mut settings, None).await.is_err());
    assert_eq!(server.head(), previous);
    assert_eq!(names(&db), ["new", "original"]);
    assert!(
        webdav_merge::load_state(&db, &scope_key(&settings).unwrap())
            .unwrap()
            .pending
            .is_some()
    );
    server.state.lock().unwrap().fail_suffix = None;
    synchronize(&db, &mut settings, None).await.unwrap();
    assert_ne!(server.head(), previous);
}

#[tokio::test]
#[serial]
async fn a_lost_commit_response_is_reconciled_without_replaying_the_head_put() {
    let _home = TestHome::new();
    let server = RemoteServer::new();
    let mut settings = server.settings();
    let db = Database::memory().unwrap();
    save(&db, "new", "new");
    server.state.lock().unwrap().lose_head_response = true;
    let result = synchronize(&db, &mut settings, None).await.unwrap();
    assert_eq!(result["status"], "synced");
    assert_eq!(server.state.lock().unwrap().head_writes, 1);
    assert!(
        webdav_merge::load_state(&db, &scope_key(&settings).unwrap())
            .unwrap()
            .pending
            .is_none()
    );
}

#[tokio::test]
#[serial]
async fn a_prepared_transaction_recovers_a_committed_head_after_restart() {
    let _home = TestHome::new();
    let server = RemoteServer::new();
    let mut settings = server.settings();
    let db = Database::memory().unwrap();
    save(&db, "new", "new");
    server.state.lock().unwrap().lose_head_response = true;
    // A failed follow-up read is injected after the initial missing-head read.
    let state = server.state.clone();
    server.state.lock().unwrap().during_upload = Some(Box::new(move || {
        state.lock().unwrap().fail_head_reads = 1;
    }));
    assert!(synchronize(&db, &mut settings, None).await.is_err());
    let scope = scope_key(&settings).unwrap();
    assert!(
        !webdav_merge::load_state(&db, &scope)
            .unwrap()
            .pending
            .unwrap()
            .remote_committed
    );
    synchronize(&db, &mut settings, None).await.unwrap();
    assert!(webdav_merge::load_state(&db, &scope)
        .unwrap()
        .pending
        .is_none());
    assert_eq!(server.state.lock().unwrap().head_writes, 1);
}

#[tokio::test]
#[serial]
async fn a_confirmed_remote_commit_finishes_local_recovery_before_network_access() {
    let _home = TestHome::new();
    let server = RemoteServer::new();
    let mut settings = server.settings();
    let db = Database::memory().unwrap();
    let remote_db = Database::memory().unwrap();
    save(&db, "before", "before");
    save(&remote_db, "committed", "committed");
    let captured = webdav_merge::capture_local(&db).unwrap();
    let target = webdav_merge::capture_local(&remote_db).unwrap();
    let scope = scope_key(&settings).unwrap();
    let id = uuid::Uuid::new_v4().to_string();
    webdav_merge::prepare_transaction(&db, &scope, &id, &captured.document, &target).unwrap();
    let head = upload_snapshot(&settings, &auth(&settings), &id, None, &target)
        .await
        .unwrap();
    put_bytes_conditional(
        &file_url(&settings, HEAD_FILE).unwrap(),
        &auth(&settings),
        serde_json::to_vec(&head).unwrap(),
        None,
    )
    .await
    .unwrap();
    webdav_merge::mark_remote_committed(&db, &scope, &id).unwrap();
    server.state.lock().unwrap().fail_suffix = Some("/head.json".into());
    assert!(synchronize(&db, &mut settings, None).await.is_err());
    assert_eq!(names(&db), ["committed"]);
    let state = webdav_merge::load_state(&db, &scope).unwrap();
    assert!(state.pending.is_none());
    assert_eq!(state.baseline.as_ref(), Some(&target.document));
}

#[tokio::test]
#[serial]
async fn local_edits_during_upload_are_preserved_and_published() {
    let _home = TestHome::new();
    let server = RemoteServer::new();
    let mut settings = server.settings();
    let db = Arc::new(Database::memory().unwrap());
    save(&db, "initial", "initial");
    let editing = db.clone();
    server.state.lock().unwrap().during_upload =
        Some(Box::new(move || save(&editing, "late", "late")));
    synchronize(&db, &mut settings, None).await.unwrap();
    assert_eq!(names(&db), ["initial", "late"]);
    let another = Database::memory().unwrap();
    synchronize(&another, &mut settings, None).await.unwrap();
    assert_eq!(names(&another), ["initial", "late"]);
}

#[tokio::test]
#[serial]
async fn a_competing_commit_rebases_independent_changes() {
    let _home = TestHome::new();
    let server = RemoteServer::new();
    let mut settings = server.settings();
    let a = Database::memory().unwrap();
    let b = Database::memory().unwrap();
    save(&a, "initial", "initial");
    synchronize(&a, &mut settings, None).await.unwrap();
    synchronize(&b, &mut settings, None).await.unwrap();
    save(&b, "competitor", "competitor");
    let current = read_remote(&settings, &auth(&settings))
        .await
        .unwrap()
        .unwrap();
    let b_snapshot = webdav_merge::capture_local(&b).unwrap();
    let competing = upload_snapshot(
        &settings,
        &auth(&settings),
        &uuid::Uuid::new_v4().to_string(),
        Some(current.head),
        &b_snapshot,
    )
    .await
    .unwrap();
    server.state.lock().unwrap().replace_head_before_put =
        Some(serde_json::to_vec(&competing).unwrap());
    save(&a, "mine", "mine");
    synchronize(&a, &mut settings, None).await.unwrap();
    synchronize(&b, &mut settings, None).await.unwrap();
    assert_eq!(names(&a), ["competitor", "initial", "mine"]);
    assert_eq!(names(&b), ["competitor", "initial", "mine"]);
}

#[tokio::test]
#[serial]
async fn two_clients_publishing_the_same_etag_converge_after_conditional_retry() {
    let _home = TestHome::new();
    let server = RemoteServer::new();
    let mut settings_a = server.settings();
    let mut settings_b = server.settings();
    let a = Database::memory().unwrap();
    let b = Database::memory().unwrap();
    save(&a, "common", "common");
    synchronize(&a, &mut settings_a, None).await.unwrap();
    synchronize(&b, &mut settings_b, None).await.unwrap();
    save(&a, "a", "a");
    save(&b, "b", "b");
    {
        let mut state = server.state.lock().unwrap();
        state.head_gate = Some(Arc::new((Mutex::new(0), Condvar::new())));
        state.head_gate_remaining = 2;
    }
    let (result_a, result_b) = tokio::time::timeout(Duration::from_secs(15), async {
        tokio::join!(
            synchronize(&a, &mut settings_a, None),
            synchronize(&b, &mut settings_b, None)
        )
    })
    .await
    .unwrap();
    result_a.unwrap();
    result_b.unwrap();
    synchronize(&a, &mut settings_a, None).await.unwrap();
    synchronize(&b, &mut settings_b, None).await.unwrap();
    assert_eq!(names(&a), ["a", "b", "common"]);
    assert_eq!(names(&b), ["a", "b", "common"]);
    assert_eq!(server.state.lock().unwrap().head_writes, 3);
}

#[tokio::test]
#[serial]
async fn a_lost_response_followed_by_another_commit_recovers_through_ancestry() {
    let _home = TestHome::new();
    let server = RemoteServer::new();
    let mut settings = server.settings();
    let a = Database::memory().unwrap();
    let successor = Database::memory().unwrap();
    save(&a, "mine", "mine");
    save(&successor, "mine", "mine");
    save(&successor, "successor", "successor");
    let successor_snapshot = webdav_merge::capture_local(&successor).unwrap();
    {
        let mut state = server.state.lock().unwrap();
        state.lose_head_response = true;
        state.successor_after_lost_response = Some(successor_snapshot);
    }
    synchronize(&a, &mut settings, None).await.unwrap();
    assert_eq!(names(&a), ["mine", "successor"]);
    assert_eq!(server.state.lock().unwrap().head_writes, 2);
    assert!(webdav_merge::load_state(&a, &scope_key(&settings).unwrap())
        .unwrap()
        .pending
        .is_none());
}

#[tokio::test]
#[serial]
async fn corrupted_remote_artifacts_are_rejected_without_changing_local_data() {
    let _home = TestHome::new();
    let server = RemoteServer::new();
    let mut settings = server.settings();
    let source = Database::memory().unwrap();
    let destination = Database::memory().unwrap();
    save(&source, "remote", "remote");
    save(&destination, "local", "local");
    synchronize(&source, &mut settings, None).await.unwrap();
    let head: Head = serde_json::from_slice(&server.head().unwrap()).unwrap();
    server.state.lock().unwrap().files.insert(
        format!(
            "/cc-switch-sync/v3/default/snapshots/{}/config.json",
            head.snapshot_id
        ),
        b"tampered".to_vec(),
    );
    assert!(synchronize(&destination, &mut settings, None)
        .await
        .is_err());
    assert_eq!(names(&destination), ["local"]);
    assert!(
        webdav_merge::load_state(&destination, &scope_key(&settings).unwrap())
            .unwrap()
            .baseline
            .is_none()
    );
}

#[tokio::test]
#[serial]
async fn explicit_download_restores_local_data_without_changing_the_remote_head() {
    let _home = TestHome::new();
    let server = RemoteServer::new();
    let mut settings = server.settings();
    let source = Database::memory().unwrap();
    let destination = Database::memory().unwrap();
    save(&source, "remote", "remote");
    save(&destination, "local", "local");
    synchronize(&source, &mut settings, None).await.unwrap();
    let before = server.head();
    overwrite_download(&destination, &mut settings)
        .await
        .unwrap();
    assert_eq!(names(&destination), ["remote"]);
    assert_eq!(server.head(), before);
}

#[tokio::test]
#[serial]
async fn restoring_an_old_backup_rejoins_without_resurrecting_remote_deletions() {
    let _home = TestHome::new();
    let server = RemoteServer::new();
    let mut settings = server.settings();
    let db = Database::memory().unwrap();
    save(&db, "keep", "keep");
    save(&db, "deleted", "deleted");
    synchronize(&db, &mut settings, None).await.unwrap();
    let backup = db.export_sql_string().unwrap();
    db.delete_mcp_server("deleted").unwrap();
    synchronize(&db, &mut settings, None).await.unwrap();
    let published = server.head();
    db.import_sql_string(&backup).unwrap();
    assert_eq!(names(&db), ["deleted", "keep"]);
    let restored_state = webdav_merge::load_state(&db, &scope_key(&settings).unwrap()).unwrap();
    assert!(restored_state.baseline.is_none());
    assert!(restored_state.pending.is_none());
    synchronize(&db, &mut settings, None).await.unwrap();
    assert_eq!(names(&db), ["keep"]);
    assert_eq!(server.head(), published);
}

#[tokio::test]
#[serial]
async fn encryption_mismatch_is_rejected_before_any_local_or_remote_commit() {
    let _home = TestHome::new();
    let server = RemoteServer::new();
    let mut settings = server.settings();
    settings.encryption_key = "shared-key".into();
    let source = Database::memory().unwrap();
    let destination = Database::memory().unwrap();
    save(&source, "remote", "remote");
    save(&destination, "local", "local");
    synchronize(&source, &mut settings, None).await.unwrap();
    let published = server.head();
    settings.encryption_key = "different-key".into();
    assert!(synchronize(&destination, &mut settings, None)
        .await
        .is_err());
    assert_eq!(names(&destination), ["local"]);
    assert_eq!(server.head(), published);
    settings.encryption_key = "shared-key".into();
    synchronize(&destination, &mut settings, None)
        .await
        .unwrap();
    assert_eq!(names(&destination), ["local", "remote"]);
}

#[tokio::test]
#[serial]
async fn a_missing_published_head_does_not_turn_into_an_empty_remote_bootstrap() {
    let _home = TestHome::new();
    let server = RemoteServer::new();
    let mut settings = server.settings();
    let db = Database::memory().unwrap();
    save(&db, "keep", "keep");
    synchronize(&db, &mut settings, None).await.unwrap();
    server
        .state
        .lock()
        .unwrap()
        .files
        .remove("/cc-switch-sync/v3/default/head.json");
    assert!(synchronize(&db, &mut settings, None).await.is_err());
    assert!(server.head().is_none());
    assert_eq!(names(&db), ["keep"]);
}

#[tokio::test]
#[serial]
async fn unsafe_conditional_write_servers_are_rejected_before_publishing() {
    let _home = TestHome::new();
    for weak in [false, true] {
        let server = RemoteServer::new();
        {
            let mut state = server.state.lock().unwrap();
            state.ignore_conditions = !weak;
            state.weak_etags = weak;
        }
        assert!(check_connection(&server.settings()).await.is_err());
        assert!(server.head().is_none());
    }
}

#[tokio::test]
#[serial]
async fn existing_v2_is_migrated_without_replacing_the_local_database() {
    let _home = TestHome::new();
    let server = RemoteServer::new();
    let mut settings = server.settings();
    let legacy = Database::memory().unwrap();
    let local = Database::memory().unwrap();
    save(&legacy, "remote", "remote");
    save(&local, "local", "local");
    let snapshot = super::super::sync_protocol::build_local_snapshot(&legacy, "").unwrap();
    {
        let mut state = server.state.lock().unwrap();
        for (name, bytes) in [
            ("db.sql", snapshot.db_sql),
            ("skills.zip", snapshot.skills_zip),
            ("manifest.json", snapshot.manifest_bytes),
        ] {
            state
                .files
                .insert(format!("/cc-switch-sync/v2/db-v6/default/{name}"), bytes);
        }
    }
    synchronize(&local, &mut settings, None).await.unwrap();
    assert_eq!(names(&local), ["local", "remote"]);
    assert!(server.head().is_some());
    assert!(server
        .state
        .lock()
        .unwrap()
        .files
        .contains_key("/cc-switch-sync/v2/db-v6/default/db.sql"));
}

#[test]
fn snapshot_paths_reject_non_uuid_identifiers() {
    let settings = WebDavSyncSettings {
        base_url: "https://example.com/dav".into(),
        ..Default::default()
    };
    assert!(snapshot_url(&settings, "../other", CONFIG_FILE).is_err());
    assert!(snapshot_url(&settings, "https://other.example", CONFIG_FILE).is_err());
}
