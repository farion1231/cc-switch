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
    fail_method: Option<String>,
    failed_requests: Vec<(String, String)>,
    lose_head_response: bool,
    fail_head_reads: usize,
    replace_head_before_put: Option<Vec<u8>>,
    during_upload: Option<Box<dyn FnOnce() + Send>>,
    head_gate: Option<Arc<(Mutex<usize>, Condvar)>>,
    head_gate_remaining: usize,
    successor_after_lost_response: Option<SyncSnapshot>,
    block_requests: Vec<(String, usize)>,
    block_head_unsupported: bool,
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
    // Accepted sockets inherit the listener's nonblocking mode on Windows.
    stream.set_nonblocking(false).unwrap();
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
    if path.contains("/blocks/") {
        let transferred = if method == "PUT" {
            body.len()
        } else if method == "GET" {
            state.files.get(&path).map_or(0, Vec::len)
        } else {
            0
        };
        state.block_requests.push((method.clone(), transferred));
    }
    let mut response_body = Vec::new();
    let mut etag = None;
    let status = if state
        .fail_suffix
        .as_ref()
        .is_some_and(|suffix| path.ends_with(suffix))
        && state
            .fail_method
            .as_ref()
            .is_none_or(|expected| expected == &method)
    {
        state.failed_requests.push((method.clone(), path.clone()));
        "500 Internal Server Error"
    } else {
        match method.as_str() {
            "HEAD" if path.contains("/blocks/") && state.block_head_unsupported => {
                "405 Method Not Allowed"
            }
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
                    state.files.insert(path.clone(), body);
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
        if method == "HEAD" {
            state.files.get(&path).map_or(0, Vec::len)
        } else {
            response_body.len()
        }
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
            version: LEGACY_VERSION,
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
        version: LEGACY_VERSION,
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

fn mutate_published_manifest(server: &RemoteServer, mutate: impl FnOnce(&mut Manifest)) {
    let mut state = server.state.lock().unwrap();
    let head_path = "/cc-switch-sync/v3/default/head.json";
    let mut head: Head = serde_json::from_slice(&state.files[head_path]).unwrap();
    let manifest_path = format!(
        "/cc-switch-sync/v3/default/snapshots/{}/manifest.json",
        head.snapshot_id
    );
    let mut manifest: Manifest = serde_json::from_slice(&state.files[&manifest_path]).unwrap();
    mutate(&mut manifest);
    let bytes = serde_json::to_vec(&manifest).unwrap();
    head.manifest_sha256 = sha256_hex(&bytes);
    state.files.insert(manifest_path, bytes);
    state
        .files
        .insert(head_path.to_string(), serde_json::to_vec(&head).unwrap());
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

fn block_bytes(server: &RemoteServer, method: &str) -> usize {
    server
        .state
        .lock()
        .unwrap()
        .block_requests
        .iter()
        .filter(|(actual, _)| actual == method)
        .map(|(_, bytes)| bytes)
        .sum()
}

fn clear_block_cache(settings: &WebDavSyncSettings) {
    let path = crate::config::get_app_config_dir()
        .join("cache/webdav-blocks")
        .join(scope_key(settings).unwrap());
    if let Ok(entries) = std::fs::read_dir(path) {
        for entry in entries {
            std::fs::remove_file(entry.unwrap().path()).unwrap();
        }
    }
}

fn sample_bytes(len: usize) -> Vec<u8> {
    let mut state = 0x12345678u32;
    (0..len)
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            state as u8
        })
        .collect()
}

#[tokio::test]
#[serial]
async fn blocks_reuse_shifted_content_and_download_only_missing_or_corrupt_cache_entries() {
    let _home = TestHome::new();
    let server = RemoteServer::new();
    let settings = server.settings();
    let auth = auth(&settings);
    let mut reader = settings.clone();
    reader.username = "second-client".into();
    let archive = sample_bytes(16 * 1024 * 1024);
    let index = blocks::Index::parse(
        &blocks::upload(&settings, &auth, &archive, None)
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(block_bytes(&server, "PUT"), archive.len());
    assert_eq!(
        blocks::download(&reader, &auth, &index, false)
            .await
            .unwrap(),
        archive
    );
    assert_eq!(block_bytes(&server, "GET"), archive.len());
    server.state.lock().unwrap().block_requests.clear();
    assert_eq!(
        blocks::download(&reader, &auth, &index, false)
            .await
            .unwrap(),
        archive
    );
    assert_eq!(block_bytes(&server, "GET"), 0);

    let mut edited = archive.clone();
    edited.splice(
        8 * 1024 * 1024..8 * 1024 * 1024,
        b"inserted content".iter().copied(),
    );
    let updated = blocks::Index::parse(
        &blocks::upload(&settings, &auth, &edited, Some(&index))
            .await
            .unwrap(),
    )
    .unwrap();
    let uploaded = block_bytes(&server, "PUT");
    assert!(
        uploaded < edited.len() / 2,
        "uploaded {uploaded} of {}",
        edited.len()
    );
    assert_eq!(
        blocks::download(&reader, &auth, &updated, false)
            .await
            .unwrap(),
        edited
    );
    assert_eq!(block_bytes(&server, "GET"), uploaded);
    eprintln!(
        "CDC insertion: archive_bytes={}, uploaded_bytes={uploaded}, downloaded_bytes={}",
        edited.len(),
        block_bytes(&server, "GET")
    );

    let value = serde_json::to_value(&updated).unwrap();
    let first = &value["blocks"][0];
    let cache = crate::config::get_app_config_dir()
        .join("cache/webdav-blocks")
        .join(scope_key(&reader).unwrap());
    std::fs::write(
        cache.join(first["sha256"].as_str().unwrap()),
        vec![0; first["size"].as_u64().unwrap() as usize],
    )
    .unwrap();
    let obsolete = sha256_hex(b"obsolete");
    std::fs::write(cache.join(&obsolete), b"obsolete").unwrap();
    server.state.lock().unwrap().block_requests.clear();
    assert_eq!(
        blocks::download(&reader, &auth, &updated, false)
            .await
            .unwrap(),
        edited
    );
    assert_eq!(
        block_bytes(&server, "GET") as u64,
        first["size"].as_u64().unwrap()
    );
    assert!(!cache.join(obsolete).exists());
    let mut invalid = value;
    invalid["archive"]["sha256"] = json!(sha256_hex(b"wrong archive"));
    let invalid = blocks::Index::parse(&serde_json::to_vec(&invalid).unwrap()).unwrap();
    assert!(blocks::download(&reader, &auth, &invalid, false)
        .await
        .is_err());
}

#[tokio::test]
#[serial]
async fn block_reuse_falls_back_to_upload_when_head_is_unsupported() {
    let _home = TestHome::new();
    let server = RemoteServer::new();
    let settings = server.settings();
    let archive = b"small archive";
    let first = blocks::Index::parse(
        &blocks::upload(&settings, &auth(&settings), archive, None)
            .await
            .unwrap(),
    )
    .unwrap();
    {
        let mut state = server.state.lock().unwrap();
        state.block_requests.clear();
        state.block_head_unsupported = true;
    }
    let next = blocks::Index::parse(
        &blocks::upload(&settings, &auth(&settings), archive, Some(&first))
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(block_bytes(&server, "PUT"), archive.len());
    clear_block_cache(&settings);
    assert_eq!(
        blocks::download(&settings, &auth(&settings), &next, false)
            .await
            .unwrap(),
        archive
    );
}

#[tokio::test]
#[serial]
async fn block_sync_reuses_skills_for_config_changes_and_repairs_missing_objects() {
    let _home = TestHome::new();
    let server = RemoteServer::new();
    let mut settings = server.settings();
    let db = Database::memory().unwrap();
    let skills = crate::services::skill::SkillService::get_ssot_dir().unwrap();
    std::fs::create_dir_all(skills.join("one")).unwrap();
    let data = sample_bytes(12 * 1024 * 1024);
    for (i, bytes) in data.chunks(1024 * 1024).enumerate() {
        std::fs::write(skills.join(format!("one/{i:02}.bin")), bytes).unwrap();
    }
    synchronize(&db, &mut settings, None).await.unwrap();
    let initial = block_bytes(&server, "PUT");
    assert!(initial >= data.len());
    let old_head = server.head();
    server.state.lock().unwrap().block_requests.clear();
    save(&db, "config-only", "config-only");
    synchronize(&db, &mut settings, None).await.unwrap();
    assert_ne!(server.head(), old_head);
    assert_eq!(block_bytes(&server, "PUT"), 0);
    assert_eq!(block_bytes(&server, "GET"), 0);

    let mut edited = std::fs::read(skills.join("one/05.bin")).unwrap();
    edited.splice(100..100, b"a small skill edit".iter().copied());
    std::fs::write(skills.join("one/05.bin"), &edited).unwrap();
    server.state.lock().unwrap().block_requests.clear();
    synchronize(&db, &mut settings, None).await.unwrap();
    let uploaded = block_bytes(&server, "PUT");
    assert!(
        uploaded > 0 && uploaded < initial * 3 / 4,
        "uploaded {uploaded} of {initial}"
    );
    eprintln!("ZIP skill edit: archive_bytes={initial}, uploaded_bytes={uploaded}");
    let remote = read_remote(&settings, &auth(&settings))
        .await
        .unwrap()
        .unwrap();
    let index = serde_json::to_value(remote.index.as_ref().unwrap()).unwrap();
    let missing = &index["blocks"][0];
    {
        let mut state = server.state.lock().unwrap();
        state.files.remove(&format!(
            "/cc-switch-sync/v3/default/blocks/{}.bin",
            missing["object"].as_str().unwrap()
        ));
        state.block_requests.clear();
    }
    save(&db, "repair", "repair");
    synchronize(&db, &mut settings, None).await.unwrap();
    assert_eq!(
        block_bytes(&server, "PUT") as u64,
        missing["size"].as_u64().unwrap()
    );
    clear_block_cache(&settings);
    let repaired = read_remote(&settings, &auth(&settings))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        repaired.snapshot.unwrap().skills_zip,
        remote.snapshot.unwrap().skills_zip
    );
    assert_eq!(std::fs::read(skills.join("one/05.bin")).unwrap(), edited);
}

#[tokio::test]
#[serial]
async fn failed_block_upload_keeps_the_old_head_and_retry_preserves_local_edits() {
    let _home = TestHome::new();
    let server = RemoteServer::new();
    let mut settings = server.settings();
    let db = Database::memory().unwrap();
    synchronize(&db, &mut settings, None).await.unwrap();
    let published = server.head();
    let skills = crate::services::skill::SkillService::get_ssot_dir().unwrap();
    std::fs::create_dir_all(skills.join("one")).unwrap();
    std::fs::write(skills.join("one/SKILL.md"), b"local skill edit").unwrap();
    {
        let mut state = server.state.lock().unwrap();
        state.fail_suffix = Some(".bin".into());
        state.fail_method = Some("PUT".into());
    }
    assert!(synchronize(&db, &mut settings, None).await.is_err());
    assert_eq!(server.head(), published);
    assert_eq!(
        std::fs::read(skills.join("one/SKILL.md")).unwrap(),
        b"local skill edit"
    );
    {
        let mut state = server.state.lock().unwrap();
        state.fail_suffix = None;
        state.fail_method = None;
    }
    synchronize(&db, &mut settings, None).await.unwrap();
    clear_block_cache(&settings);
    let remote = read_remote(&settings, &auth(&settings))
        .await
        .unwrap()
        .unwrap();
    assert!(remote
        .snapshot
        .unwrap()
        .document
        .files
        .contains_key("one/SKILL.md"));
}

#[tokio::test]
#[serial]
async fn encrypted_blocks_round_trip_and_reject_remote_corruption() {
    let _home = TestHome::new();
    let server = RemoteServer::new();
    let mut settings = server.settings();
    settings.encryption_key = "shared-key".into();
    let archive = sample_bytes(1024 * 1024);
    let index = blocks::Index::parse(
        &blocks::upload(&settings, &auth(&settings), &archive, None)
            .await
            .unwrap(),
    )
    .unwrap();
    let value = serde_json::to_value(&index).unwrap();
    let path = format!(
        "/cc-switch-sync/v3/default/blocks/{}.bin",
        value["blocks"][0]["object"].as_str().unwrap()
    );
    assert!(sync_crypto::is_encrypted(
        &server.state.lock().unwrap().files[&path]
    ));
    clear_block_cache(&settings);
    assert_eq!(
        blocks::download(&settings, &auth(&settings), &index, true)
            .await
            .unwrap(),
        archive
    );
    clear_block_cache(&settings);
    settings.encryption_key = "wrong-key".into();
    assert!(blocks::download(&settings, &auth(&settings), &index, true)
        .await
        .is_err());
    settings.encryption_key = "shared-key".into();
    server.state.lock().unwrap().files.get_mut(&path).unwrap()[100] ^= 1;
    assert!(blocks::download(&settings, &auth(&settings), &index, true)
        .await
        .is_err());
    settings.encryption_key.clear();
    let plain = blocks::Index::parse(
        &blocks::upload(&settings, &auth(&settings), &archive, None)
            .await
            .unwrap(),
    )
    .unwrap();
    clear_block_cache(&settings);
    assert_eq!(
        blocks::download(&settings, &auth(&settings), &plain, false)
            .await
            .unwrap(),
        archive
    );
}

#[tokio::test]
#[serial]
async fn changing_encryption_mode_publishes_new_blocks_without_reusing_the_previous_mode() {
    let _home = TestHome::new();
    let server = RemoteServer::new();
    let mut settings = server.settings();
    let db = Database::memory().unwrap();
    synchronize(&db, &mut settings, None).await.unwrap();
    for encrypted in [true, false] {
        server.state.lock().unwrap().block_requests.clear();
        settings.encryption_key = if encrypted {
            "shared-key".into()
        } else {
            String::new()
        };
        overwrite_upload(&db, &mut settings, !encrypted)
            .await
            .unwrap();
        assert!(block_bytes(&server, "PUT") > 0);
        clear_block_cache(&settings);
        let remote = read_remote(&settings, &auth(&settings))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(remote.manifest.common.encryption.is_some(), encrypted);
        let index = serde_json::to_value(remote.index.unwrap()).unwrap();
        let path = format!(
            "/cc-switch-sync/v3/default/blocks/{}.bin",
            index["blocks"][0]["object"].as_str().unwrap()
        );
        assert_eq!(
            sync_crypto::is_encrypted(&server.state.lock().unwrap().files[&path]),
            encrypted
        );
    }
}

#[tokio::test]
#[serial]
async fn legacy_v3_snapshots_remain_readable_and_upgrade_on_the_next_publication() {
    let _home = TestHome::new();
    let server = RemoteServer::new();
    let mut settings = server.settings();
    let source = Database::memory().unwrap();
    save(&source, "legacy", "legacy");
    synchronize(&source, &mut settings, None).await.unwrap();
    let snapshot = webdav_merge::capture_local(&source).unwrap();
    publish_successor(&mut server.state.lock().unwrap(), &snapshot);
    let head: Head = serde_json::from_slice(&server.head().unwrap()).unwrap();
    assert_eq!(head.version, LEGACY_VERSION);
    let destination = Database::memory().unwrap();
    synchronize(&destination, &mut settings, None)
        .await
        .unwrap();
    assert_eq!(names(&destination), ["legacy"]);
    save(&destination, "new", "new");
    synchronize(&destination, &mut settings, None)
        .await
        .unwrap();
    let upgraded = read_remote(&settings, &auth(&settings))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(upgraded.head.version, VERSION);
    assert_eq!(upgraded.manifest.parent.unwrap().version, LEGACY_VERSION);
    assert!(upgraded.index.is_some());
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
    let remote = remote.snapshot.unwrap();
    assert!(remote.document.files.contains_key("one/.env"));
    assert!(remote
        .document
        .files
        .contains_key("one/.metadata/config.json"));
    assert!(!remote.document.files.contains_key("one/.git/config"));
    assert!(!remote.document.files.contains_key("one/.cache/result"));
}

#[tokio::test]
#[serial]
async fn independent_offline_additions_and_deletions_converge_in_either_order() {
    let _home = TestHome::new();
    let database_path = crate::config::get_app_config_dir().join("cc-switch.db");
    std::fs::create_dir_all(database_path.parent().unwrap()).unwrap();
    std::fs::write(database_path, b"").unwrap();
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
        let generation = webdav_merge::application_generation();
        let backup_names = || {
            Database::list_backups()
                .unwrap()
                .into_iter()
                .map(|entry| entry.filename)
                .collect::<std::collections::BTreeSet<_>>()
        };
        let previous_backups = backup_names();
        assert!(!previous_backups.is_empty());
        let repeated = synchronize(&a, &mut settings, None).await.unwrap();
        assert_eq!(repeated["status"], "unchanged");
        assert_eq!(repeated["applied"], false);
        assert_eq!(webdav_merge::application_generation(), generation);
        assert_eq!(backup_names(), previous_backups);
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
    {
        let mut state = server.state.lock().unwrap();
        state.fail_suffix = Some(format!("/{SKILLS_INDEX_FILE}"));
        state.fail_method = Some("PUT".into());
    }
    assert!(synchronize(&db, &mut settings, None).await.is_err());
    assert_eq!(server.head(), previous);
    assert_eq!(names(&db), ["new", "original"]);
    let pending = webdav_merge::load_state(&db, &scope_key(&settings).unwrap())
        .unwrap()
        .pending
        .expect("an interrupted upload must retain its prepared transaction");
    assert!(!pending.remote_committed);
    {
        let mut state = server.state.lock().unwrap();
        assert!(!state.failed_requests.is_empty());
        for (method, path) in &state.failed_requests {
            assert_eq!(method, "PUT");
            assert_eq!(
                path,
                &format!(
                    "/cc-switch-sync/v3/default/snapshots/{}/{SKILLS_INDEX_FILE}",
                    pending.id
                )
            );
        }
        state.fail_suffix = None;
        state.fail_method = None;
    }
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
    let head = upload_snapshot(&settings, &auth(&settings), &id, None, &target, None)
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
async fn a_prepared_remote_commit_is_recovered_before_repairing_missing_artifacts() {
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
    let head = upload_snapshot(&settings, &auth(&settings), &id, None, &target, None)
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
    server.state.lock().unwrap().files.remove(&format!(
        "/cc-switch-sync/v3/default/snapshots/{id}/{CONFIG_FILE}"
    ));
    overwrite_upload(&db, &mut settings, false).await.unwrap();
    let repaired = read_remote(&settings, &auth(&settings))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(repaired.manifest.parent.unwrap().snapshot_id, id);
    assert_eq!(names(&db), ["committed"]);
    assert!(webdav_merge::load_state(&db, &scope)
        .unwrap()
        .pending
        .is_none());
    assert_eq!(server.state.lock().unwrap().head_writes, 2);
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
        current.index.as_ref(),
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
async fn explicit_plaintext_upload_requires_confirmation_when_the_remote_key_is_missing() {
    let _home = TestHome::new();
    let server = RemoteServer::new();
    let mut settings = server.settings();
    settings.encryption_key = "shared-key".into();
    let source = Database::memory().unwrap();
    let destination = Database::memory().unwrap();
    save(&source, "remote", "remote");
    save(&source, "known-deleted", "known-deleted");
    save(&source, "delete-now", "delete-now");
    save(&destination, "local", "local");
    synchronize(&source, &mut settings, None).await.unwrap();
    source.delete_mcp_server("known-deleted").unwrap();
    synchronize(&source, &mut settings, None).await.unwrap();
    synchronize(&destination, &mut settings, None)
        .await
        .unwrap();
    destination.delete_mcp_server("remote").unwrap();
    destination.delete_mcp_server("delete-now").unwrap();
    let published = server.head();
    let old_head: Head = serde_json::from_slice(published.as_ref().unwrap()).unwrap();
    settings.encryption_key.clear();
    assert!(synchronize(&destination, &mut settings, None)
        .await
        .is_err());
    assert!(overwrite_download(&destination, &mut settings)
        .await
        .is_err());
    assert!(overwrite_upload(&destination, &mut settings, false)
        .await
        .is_err());
    assert_eq!(server.head(), published);
    assert_eq!(names(&destination), ["local"]);

    overwrite_upload(&destination, &mut settings, true)
        .await
        .unwrap();
    let repaired = read_remote(&settings, &auth(&settings))
        .await
        .unwrap()
        .unwrap();
    assert!(repaired.manifest.common.encryption.is_none());
    assert_eq!(repaired.head.revision, old_head.revision + 1);
    assert_eq!(
        repaired.manifest.parent.unwrap().snapshot_id,
        old_head.snapshot_id
    );
    let snapshot = repaired.snapshot.unwrap();
    assert_eq!(snapshot.document.entities["mcp_servers"].len(), 1);
    for id in ["known-deleted", "delete-now", "remote"] {
        assert!(
            snapshot
                .document
                .tombstones
                .contains(&format!("mcp_servers/[\"{id}\"]")),
            "{id}"
        );
    }
    assert_eq!(names(&destination), ["local"]);
}

#[tokio::test]
#[serial]
async fn explicit_upload_repairs_unreadable_artifacts_and_retains_known_deletions() {
    let _home = TestHome::new();
    for damage in [
        "missing-config",
        "corrupt-config",
        "missing-skills",
        "corrupt-skills",
        "http-error",
    ] {
        let server = RemoteServer::new();
        let mut settings = server.settings();
        if damage == "corrupt-config" {
            settings.encryption_key = "shared-key".into();
        }
        let db = Database::memory().unwrap();
        for id in ["keep", "known-deleted", "delete-now"] {
            save(&db, id, id);
        }
        synchronize(&db, &mut settings, None).await.unwrap();
        db.delete_mcp_server("known-deleted").unwrap();
        synchronize(&db, &mut settings, None).await.unwrap();
        db.delete_mcp_server("delete-now").unwrap();
        let published = server.head();
        let old_head: Head = serde_json::from_slice(published.as_ref().unwrap()).unwrap();
        let artifact = if damage.ends_with("skills") {
            SKILLS_INDEX_FILE
        } else {
            CONFIG_FILE
        };
        let path = format!(
            "/cc-switch-sync/v3/default/snapshots/{}/{artifact}",
            old_head.snapshot_id
        );
        {
            let mut state = server.state.lock().unwrap();
            match damage {
                "missing-config" | "missing-skills" => {
                    state.files.remove(&path);
                }
                "http-error" => state.fail_suffix = Some(path),
                _ => {
                    state.files.insert(path, b"corrupt".to_vec());
                }
            }
        }
        assert!(
            synchronize(&db, &mut settings, None).await.is_err(),
            "{damage}"
        );
        assert!(
            overwrite_download(&db, &mut settings).await.is_err(),
            "{damage}"
        );
        assert_eq!(server.head(), published, "{damage}");
        assert_eq!(names(&db), ["keep"], "{damage}");

        overwrite_upload(&db, &mut settings, false).await.unwrap();
        let repaired = read_remote(&settings, &auth(&settings))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            repaired.manifest.parent.unwrap().snapshot_id,
            old_head.snapshot_id,
            "{damage}"
        );
        let snapshot = repaired.snapshot.unwrap();
        assert!(
            snapshot
                .document
                .tombstones
                .contains("mcp_servers/[\"known-deleted\"]"),
            "{damage}"
        );
        assert!(
            snapshot
                .document
                .tombstones
                .contains("mcp_servers/[\"delete-now\"]"),
            "{damage}"
        );
        assert_eq!(
            snapshot.document.entities["mcp_servers"].len(),
            1,
            "{damage}"
        );
        assert_eq!(names(&db), ["keep"], "{damage}");
    }
}

#[tokio::test]
#[serial]
async fn explicit_upload_retains_readable_remote_deletion_history_for_every_entity_kind() {
    let _home = TestHome::new();
    let server = RemoteServer::new();
    let mut settings = server.settings();
    let source = Database::memory().unwrap();
    let destination = Database::memory().unwrap();
    save(&source, "remote-only", "remote-only");
    save(&destination, "local", "local");
    synchronize(&source, &mut settings, None).await.unwrap();
    let mut remote = read_remote(&settings, &auth(&settings))
        .await
        .unwrap()
        .unwrap()
        .snapshot
        .unwrap();
    let history = [
        "providers/[\"claude\",\"deleted\"]",
        "provider_endpoints/[\"claude\",\"deleted\",\"https://example.test\"]",
        "mcp_servers/[\"deleted\"]",
        "prompts/[\"claude\",\"deleted\"]",
        "skills/[\"deleted\"]",
        "skill_repos/[\"owner\",\"deleted\"]",
        "profiles/[\"deleted\"]",
        "settings/[\"deleted\"]",
        "proxy_config/[\"deleted\"]",
        "files/deleted/SKILL.md",
    ]
    .map(str::to_string);
    remote.document.tombstones.extend(history.clone());
    publish_successor(&mut server.state.lock().unwrap(), &remote);
    overwrite_upload(&destination, &mut settings, false)
        .await
        .unwrap();
    let uploaded = read_remote(&settings, &auth(&settings))
        .await
        .unwrap()
        .unwrap()
        .snapshot
        .unwrap();
    for identity in history {
        assert!(
            uploaded.document.tombstones.contains(&identity),
            "{identity}"
        );
    }
    assert!(uploaded
        .document
        .tombstones
        .contains("mcp_servers/[\"remote-only\"]"));
    assert_eq!(uploaded.document.entities["mcp_servers"].len(), 1);
    assert_eq!(names(&destination), ["local"]);
}

#[tokio::test]
#[serial]
async fn explicit_upload_keeps_encryption_rejections_even_with_plaintext_confirmation() {
    let _home = TestHome::new();
    let server = RemoteServer::new();
    let mut settings = server.settings();
    settings.encryption_key = "shared-key".into();
    let source = Database::memory().unwrap();
    let destination = Database::memory().unwrap();
    save(&source, "remote", "remote");
    save(&destination, "local", "local");
    synchronize(&source, &mut settings, None).await.unwrap();
    let original_files = server.state.lock().unwrap().files.clone();
    for invalid in [
        "wrong-key",
        "unsupported-version",
        "malformed-salt",
        "malformed-key-check",
        "malformed-with-key",
    ] {
        server.state.lock().unwrap().files = original_files.clone();
        settings.encryption_key = if invalid == "wrong-key" {
            "different-key".into()
        } else if invalid == "malformed-with-key" {
            "shared-key".into()
        } else {
            String::new()
        };
        if invalid != "wrong-key" {
            mutate_published_manifest(&server, |manifest| {
                let encryption = manifest.common.encryption.as_mut().unwrap();
                match invalid {
                    "unsupported-version" => encryption.version += 1,
                    "malformed-key-check" => encryption.key_check = "abcd".into(),
                    _ => encryption.salt = "not-hex".into(),
                }
            });
        }
        let published = server.head();
        assert!(
            overwrite_upload(&destination, &mut settings, true)
                .await
                .is_err(),
            "{invalid}"
        );
        assert_eq!(server.head(), published, "{invalid}");
        assert_eq!(names(&destination), ["local"], "{invalid}");
        assert!(
            webdav_merge::load_state(&destination, &scope_key(&settings).unwrap())
                .unwrap()
                .pending
                .is_none()
        );
    }
    assert_eq!(server.state.lock().unwrap().head_writes, 1);
}

#[tokio::test]
#[serial]
async fn explicit_upload_never_downgrades_head_or_manifest_validation() {
    let _home = TestHome::new();
    let server = RemoteServer::new();
    let mut settings = server.settings();
    let source = Database::memory().unwrap();
    let destination = Database::memory().unwrap();
    save(&source, "remote", "remote");
    save(&destination, "local", "local");
    synchronize(&source, &mut settings, None).await.unwrap();
    let original_files = server.state.lock().unwrap().files.clone();
    for invalid in [
        "manifest-hash",
        "manifest-version",
        "missing-manifest",
        "parent-revision",
        "artifact-hash",
        "artifact-size",
        "weak-etag",
        "head-version",
    ] {
        {
            let mut state = server.state.lock().unwrap();
            state.files = original_files.clone();
            state.weak_etags = invalid == "weak-etag";
        }
        if matches!(
            invalid,
            "manifest-version" | "parent-revision" | "artifact-hash" | "artifact-size"
        ) {
            mutate_published_manifest(&server, |manifest| match invalid {
                "manifest-version" => manifest.common.version += 1,
                "parent-revision" => {
                    manifest.parent = Some(Head {
                        format: PROTOCOL_FORMAT.to_string(),
                        version: VERSION,
                        snapshot_id: uuid::Uuid::new_v4().to_string(),
                        revision: manifest.revision,
                        manifest_sha256: sha256_hex(b"parent"),
                    })
                }
                "artifact-hash" => {
                    manifest
                        .common
                        .artifacts
                        .get_mut(CONFIG_FILE)
                        .unwrap()
                        .sha256 = "invalid".into()
                }
                _ => manifest.common.artifacts.get_mut(CONFIG_FILE).unwrap().size = u64::MAX,
            });
        } else if matches!(invalid, "manifest-hash" | "missing-manifest") {
            let head: Head = serde_json::from_slice(&server.head().unwrap()).unwrap();
            let path = format!(
                "/cc-switch-sync/v3/default/snapshots/{}/manifest.json",
                head.snapshot_id
            );
            let mut state = server.state.lock().unwrap();
            if invalid == "missing-manifest" {
                state.files.remove(&path);
            } else {
                state.files.insert(path, b"tampered".to_vec());
            }
        } else if invalid == "head-version" {
            let mut head: Head = serde_json::from_slice(&server.head().unwrap()).unwrap();
            head.version += 1;
            server.state.lock().unwrap().files.insert(
                "/cc-switch-sync/v3/default/head.json".into(),
                serde_json::to_vec(&head).unwrap(),
            );
        }
        let published = server.head();
        assert!(
            overwrite_upload(&destination, &mut settings, true)
                .await
                .is_err(),
            "{invalid}"
        );
        assert_eq!(server.head(), published, "{invalid}");
        assert_eq!(names(&destination), ["local"], "{invalid}");
    }
    assert_eq!(server.state.lock().unwrap().head_writes, 1);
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
async fn corrupt_baselines_rejoin_and_keep_remote_deletions() {
    let _home = TestHome::new();
    for corrupt_schema in [false, true] {
        let server = RemoteServer::new();
        let mut settings = server.settings();
        let db = Database::memory().unwrap();
        save(&db, "keep", "keep");
        save(&db, "deleted", "deleted");
        synchronize(&db, &mut settings, None).await.unwrap();
        db.delete_mcp_server("deleted").unwrap();
        synchronize(&db, &mut settings, None).await.unwrap();
        let head = server.head();
        let scope = scope_key(&settings).unwrap();
        let invalid = if corrupt_schema {
            let mut document = webdav_merge::load_state(&db, &scope)
                .unwrap()
                .baseline
                .unwrap();
            document.schema_version = 2;
            serde_json::to_string(&document).unwrap()
        } else {
            "{broken".into()
        };
        db.conn
            .lock()
            .unwrap()
            .execute(
                "UPDATE webdav_sync_state SET baseline=?1 WHERE scope=?2",
                rusqlite::params![invalid, scope],
            )
            .unwrap();
        save(&db, "deleted", "stale native copy");
        let state = webdav_merge::load_state(&db, &scope).unwrap();
        assert!(state.baseline.is_none());
        assert!(state.head.is_some());
        synchronize(&db, &mut settings, None).await.unwrap();
        assert_eq!(names(&db), ["keep"]);
        assert_eq!(server.head(), head);
    }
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
    db.conn
        .lock()
        .unwrap()
        .execute(
            "UPDATE webdav_sync_state SET baseline='{broken' WHERE scope=?1",
            [scope_key(&settings).unwrap()],
        )
        .unwrap();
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
