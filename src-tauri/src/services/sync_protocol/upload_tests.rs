use super::*;
use crate::services::{s3_sync, webdav_sync};
use crate::settings::{S3SyncSettings, WebDavSyncSettings};
use axum::{
    body::Bytes,
    http::{HeaderMap, Method, StatusCode, Uri},
    routing::any,
    Router,
};
use serde_json::Value;
use std::sync::{Arc, Mutex, MutexGuard};

#[derive(Clone, Copy)]
enum Drop {
    BeforeStoring,
    AfterStoring,
}

#[derive(Default)]
struct Store {
    files: BTreeMap<String, Bytes>,
    /// Answer PUTs to names with this suffix with the status, storing nothing.
    fail: Option<(&'static str, StatusCode)>,
    /// Like Alibaba Cloud OSS: 400 NotImplemented for a conditional PUT.
    no_conditions: bool,
    /// Close the connection of the next manifest PUT without a response.
    drop_manifest: Option<Drop>,
    deny_delete: bool,
    deny_list: bool,
    /// Another device publishes this manifest just before the next listing.
    manifest_before_list: Option<Bytes>,
}

impl Store {
    fn manifest(&mut self) -> &mut Bytes {
        self.files
            .iter_mut()
            .find(|(key, _)| key.ends_with(REMOTE_MANIFEST))
            .unwrap()
            .1
    }

    /// PROPFIND, or ListObjectsV2 with two keys per page.
    fn list(&mut self, uri: &Uri) -> (StatusCode, Bytes) {
        if self.deny_list {
            return (StatusCode::FORBIDDEN, Bytes::new());
        }
        if let Some(manifest) = self.manifest_before_list.take() {
            *self.manifest() = manifest;
        }
        let url = reqwest::Url::parse(&format!("http://test{uri}")).unwrap();
        let query: BTreeMap<_, _> = url.query_pairs().into_owned().collect();
        let Some(prefix) = query.get("prefix") else {
            let dir = self.files.keys().filter(|key| key.starts_with(uri.path()));
            let xml: String = dir.map(|key| format!("<D:href>{key}</D:href>")).collect();
            return (StatusCode::MULTI_STATUS, xml.into());
        };
        let prefix = format!("{}{prefix}", uri.path());
        let start = query
            .get("continuation-token")
            .map_or(0, |token| token.trim_end_matches("+/=").parse().unwrap());
        let keys: Vec<_> = self
            .files
            .keys()
            .filter(|key| key.starts_with(&prefix))
            .collect();
        let end = keys.len().min(start + 2);
        let mut xml: String = keys[start..end]
            .iter()
            .map(|key| format!("<Key>{key}</Key>"))
            .collect();
        if end < keys.len() {
            xml += &format!("<IsTruncated>true</IsTruncated><NextContinuationToken>{end}+/=</NextContinuationToken>");
        }
        (StatusCode::OK, xml.into())
    }

    /// Turn the remote manifest into what a client without generations wrote.
    fn strip_generations(&mut self) {
        let bytes = self.manifest();
        let mut manifest: Value = serde_json::from_slice(bytes).unwrap();
        let fields = manifest.as_object_mut().unwrap();
        fields.remove("generation");
        fields.remove("previousGeneration");
        *bytes = serde_json::to_vec(&manifest).unwrap().into();
    }

    /// Artifacts stored without encryption.
    fn plaintext(&self) -> Vec<&str> {
        self.files
            .iter()
            .filter(|(key, bytes)| {
                !key.ends_with(REMOTE_MANIFEST) && !sync_crypto::is_encrypted(bytes)
            })
            .map(|(key, _)| key.rsplit('/').next().unwrap())
            .collect()
    }
}

fn etag(bytes: &Bytes) -> String {
    format!("\"{}\"", sha256_hex(bytes))
}

fn respond(
    store: &mut Store,
    method: Method,
    key: String,
    headers: &HeaderMap,
    body: Bytes,
) -> (StatusCode, Bytes) {
    let empty = Bytes::new();
    match method {
        Method::PUT => {
            let create = headers.get("if-none-match");
            let replace = headers.get("if-match");
            if store.no_conditions && (create.is_some() || replace.is_some()) {
                let body = "<Error><Code>NotImplemented</Code></Error>";
                return (StatusCode::BAD_REQUEST, Bytes::from_static(body.as_bytes()));
            }
            let current = store.files.get(&key).map(etag);
            if create.is_some() && current.is_some()
                || replace.is_some_and(|tag| Some(tag.to_str().unwrap()) != current.as_deref())
            {
                return (StatusCode::PRECONDITION_FAILED, empty);
            }
            if let Some((_, status)) = store.fail.filter(|(suffix, _)| key.ends_with(suffix)) {
                return (status, empty);
            }
            store.files.insert(key, body);
            (StatusCode::CREATED, empty)
        }
        Method::GET | Method::HEAD => match store.files.get(&key) {
            Some(bytes) => (StatusCode::OK, bytes.clone()),
            None => (StatusCode::NOT_FOUND, empty),
        },
        Method::DELETE if store.deny_delete => (StatusCode::FORBIDDEN, empty),
        Method::DELETE => {
            store.files.remove(&key);
            (StatusCode::NO_CONTENT, empty)
        }
        _ => (StatusCode::CREATED, empty),
    }
}

/// One device syncing with a fake remote over real HTTP.
struct Device {
    s3: bool,
    db: crate::Database,
    store: Arc<Mutex<Store>>,
    dav: WebDavSyncSettings,
    bucket: S3SyncSettings,
}

impl Device {
    async fn new(s3: bool) -> Self {
        let _ = rustls::crypto::ring::default_provider().install_default();
        let store = Arc::new(Mutex::new(Store::default()));
        let shared = store.clone();
        let handler = move |method: Method, uri: Uri, headers: HeaderMap, body: Bytes| {
            let shared = shared.clone();
            async move {
                let key = uri.path().to_string();
                let mut store = shared.lock().unwrap();
                if method.as_str() == "PROPFIND" || uri.query().is_some() {
                    let (status, bytes) = store.list(&uri);
                    return (status, [("etag", etag(&bytes))], bytes);
                }
                let dropped = (method == Method::PUT && key.ends_with(REMOTE_MANIFEST))
                    .then(|| store.drop_manifest.take())
                    .flatten();
                if !matches!(dropped, Some(Drop::BeforeStoring)) {
                    let (status, bytes) = respond(&mut store, method, key, &headers, body);
                    if dropped.is_none() {
                        return (status, [("etag", etag(&bytes))], bytes);
                    }
                }
                drop(store);
                // Ends the connection task, so the client gets no response.
                panic!("simulated connection drop");
            }
        };
        let app = Router::new().route("/*path", any(handler));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        Self {
            s3,
            db: crate::Database::init().unwrap(),
            store,
            dav: WebDavSyncSettings {
                base_url: endpoint.clone(),
                username: "test".into(),
                ..Default::default()
            },
            bucket: S3SyncSettings {
                endpoint,
                region: "test".into(),
                bucket: "test".into(),
                access_key_id: "test".into(),
                secret_access_key: "test".into(),
                ..Default::default()
            },
        }
    }

    /// A second device on the same remote, without any record of its own.
    fn peer(&self) -> Self {
        Self {
            s3: self.s3,
            db: crate::Database::init().unwrap(),
            store: self.store.clone(),
            dav: WebDavSyncSettings {
                status: Default::default(),
                ..self.dav.clone()
            },
            bucket: S3SyncSettings {
                status: Default::default(),
                ..self.bucket.clone()
            },
        }
    }

    fn store(&self) -> MutexGuard<'_, Store> {
        self.store.lock().unwrap()
    }

    fn encrypt(&mut self) {
        self.dav.encryption_key = "secret key".into();
        self.bucket.encryption_key = "secret key".into();
    }

    async fn upload(&mut self) -> Result<Value, AppError> {
        if self.s3 {
            s3_sync::upload(&self.db, &mut self.bucket, false).await
        } else {
            webdav_sync::upload(&self.db, &mut self.dav, false).await
        }
    }

    async fn download(&mut self) -> Result<Value, AppError> {
        if self.s3 {
            s3_sync::download(&self.db, &mut self.bucket).await
        } else {
            webdav_sync::download(&self.db, &mut self.dav).await
        }
    }

    fn add_prompt(&self) {
        let prompt = crate::Prompt {
            id: "p".into(),
            name: "Template".into(),
            content: "changed".into(),
            description: None,
            enabled: false,
            created_at: None,
            updated_at: None,
        };
        self.db
            .save_prompt(&crate::AppType::Codex, &prompt)
            .unwrap();
    }

    fn prompts(&self) -> usize {
        self.db.get_prompts(&crate::AppType::Codex).unwrap().len()
    }
}

/// Manifest, two fixed names, and two objects per generation.
const ONE_GENERATION: usize = 5;
const TWO_GENERATIONS: usize = 7;

#[tokio::test]
#[serial_test::serial]
async fn interrupted_upload_keeps_the_last_complete_snapshot() {
    let _home = crate::test_support::TestHome::new();
    for s3 in [false, true] {
        let mut device = Device::new(s3).await;
        for _ in 0..3 {
            device.upload().await.unwrap();
        }
        assert_eq!(device.store().files.len(), TWO_GENERATIONS);
        // The manifest only names the generated keys, so match those.
        for suffix in ["-db.sql", "-skills.zip", REMOTE_MANIFEST] {
            device.add_prompt();
            device.store().fail = Some((suffix, StatusCode::FORBIDDEN));
            assert!(device.upload().await.is_err());
            // A refused upload leaves nothing behind.
            assert_eq!(device.store().files.len(), TWO_GENERATIONS, "{suffix}");
            device.download().await.unwrap();
            assert_eq!(device.prompts(), 0, "{suffix}");
        }
    }
}

#[tokio::test]
#[serial_test::serial]
async fn server_without_conditional_put_can_still_publish() {
    let _home = crate::test_support::TestHome::new();
    for s3 in [false, true] {
        let mut device = Device::new(s3).await;
        device.store().no_conditions = true;
        device.upload().await.unwrap();
        device.add_prompt();
        device.upload().await.unwrap();
        device.download().await.unwrap();
        assert_eq!(device.prompts(), 1);
    }
}

#[tokio::test]
#[serial_test::serial]
async fn concurrent_manifest_change_is_a_conflict_and_is_not_overwritten() {
    let _home = crate::test_support::TestHome::new();
    for s3 in [false, true] {
        let mut device = Device::new(s3).await;
        device.upload().await.unwrap();
        let before = device.store().files.clone();
        device.store().fail = Some((REMOTE_MANIFEST, StatusCode::PRECONDITION_FAILED));
        assert!(device.upload().await.is_err());
        assert_eq!(device.store().files, before);
    }
}

#[tokio::test]
#[serial_test::serial]
async fn clients_without_generations_can_read_every_new_snapshot() {
    let _home = crate::test_support::TestHome::new();
    for s3 in [false, true] {
        let mut device = Device::new(s3).await;
        device.upload().await.unwrap();
        device.add_prompt();
        device.upload().await.unwrap();
        // Such a client ignores the generation fields and reads the fixed names.
        device.store().strip_generations();
        device.download().await.unwrap();
        assert_eq!(device.prompts(), 1);
    }
}

#[tokio::test]
#[serial_test::serial]
async fn generations_replaced_by_an_older_client_are_deleted() {
    let _home = crate::test_support::TestHome::new();
    for s3 in [false, true] {
        let mut device = Device::new(s3).await;
        device.upload().await.unwrap();
        device.upload().await.unwrap();
        device.store().strip_generations();
        device.upload().await.unwrap();
        assert_eq!(device.store().files.len(), ONE_GENERATION);
    }
}

#[tokio::test]
#[serial_test::serial]
async fn enabling_encryption_removes_plaintext_from_the_remote() {
    let _home = crate::test_support::TestHome::new();
    for s3 in [false, true] {
        for older_client in [false, true] {
            let mut device = Device::new(s3).await;
            device.upload().await.unwrap();
            device.upload().await.unwrap();
            if older_client {
                device.store().strip_generations();
            }
            device.encrypt();
            let result = device.upload().await.unwrap();
            assert!(result.get("warning").is_none(), "{result}");
            assert!(device.store().plaintext().is_empty());
            device.download().await.unwrap();
        }
    }
}

#[tokio::test]
#[serial_test::serial]
async fn plaintext_that_cannot_be_deleted_is_reported_until_it_is_gone() {
    let _home = crate::test_support::TestHome::new();
    for s3 in [false, true] {
        let mut device = Device::new(s3).await;
        device.upload().await.unwrap();
        device.encrypt();
        device.store().deny_delete = true;
        for _ in 0..2 {
            let result = device.upload().await.unwrap();
            let warning = result["warning"].as_str().expect("user must be told");
            let left = device.store().plaintext().join(", ");
            assert!(!left.is_empty() && warning.contains(&left), "{warning}");
        }
        device.store().deny_delete = false;
        let result = device.upload().await.unwrap();
        assert!(result.get("warning").is_none(), "{result}");
        assert!(device.store().plaintext().is_empty());
        assert_eq!(device.store().files.len(), TWO_GENERATIONS);
    }
}

#[tokio::test]
#[serial_test::serial]
async fn plaintext_of_another_device_is_removed_or_reported() {
    let _home = crate::test_support::TestHome::new();
    for s3 in [false, true] {
        let mut a = Device::new(s3).await;
        a.upload().await.unwrap();
        a.upload().await.unwrap();
        // Uploaded by an older version, so B cannot learn A's generations.
        a.store().strip_generations();
        let mut b = a.peer();
        b.encrypt();

        b.store().deny_list = true;
        let result = b.upload().await.unwrap();
        assert!(result["warning"].as_str().unwrap().contains("ListBucket"));
        assert_eq!(b.store().plaintext().len(), 4);

        b.store().deny_list = false;
        b.store().deny_delete = true;
        let result = b.upload().await.unwrap();
        let warning = result["warning"].as_str().unwrap();
        for name in b.store().plaintext() {
            assert!(warning.contains(name), "{name}: {warning}");
        }

        b.store().deny_delete = false;
        let result = b.upload().await.unwrap();
        assert!(result.get("warning").is_none(), "{result}");
        assert!(b.store().plaintext().is_empty());
        b.download().await.unwrap();
    }
}

#[tokio::test]
#[serial_test::serial]
async fn cleanup_keeps_objects_another_device_is_using() {
    let _home = crate::test_support::TestHome::new();
    for s3 in [false, true] {
        let mut a = Device::new(s3).await;
        a.upload().await.unwrap();
        let published = a.store().manifest().clone();
        a.store().strip_generations();

        // An encrypted upload whose manifest is not published yet.
        let pending = {
            let mut store = a.store();
            let key = store.files.keys().find(|key| key.ends_with("-db.sql"));
            let dir = key.unwrap().rsplit_once('/').unwrap().0;
            let pending = format!("{dir}/{}-db.sql", uuid::Uuid::new_v4());
            let bytes = sync_crypto::encrypt(b"db", "secret key").unwrap();
            store.files.insert(pending.clone(), bytes.into());
            pending
        };

        // A's plaintext snapshot becomes the live one again during B's cleanup.
        let mut b = a.peer();
        b.encrypt();
        b.store().manifest_before_list = Some(published);
        let result = b.upload().await.unwrap();
        assert!(result["warning"].as_str().unwrap().contains("-db.sql"));
        assert!(b.store().files.contains_key(&pending));
        a.download().await.unwrap();
    }
}

#[tokio::test]
#[serial_test::serial]
async fn dropped_manifest_response_is_resolved_by_reading_it_back() {
    let _home = crate::test_support::TestHome::new();
    for s3 in [false, true] {
        for dropped in [Drop::AfterStoring, Drop::BeforeStoring] {
            let mut device = Device::new(s3).await;
            device.upload().await.unwrap();
            device.add_prompt();
            device.store().drop_manifest = Some(dropped);
            device.upload().await.unwrap();
            assert!(device.store().drop_manifest.is_none());
            device.download().await.unwrap();
            assert_eq!(device.prompts(), 1);
            assert_eq!(device.store().files.len(), TWO_GENERATIONS);
        }
    }
}

#[tokio::test]
#[serial_test::serial]
async fn unclear_failures_do_not_pile_up_objects() {
    let _home = crate::test_support::TestHome::new();
    for s3 in [false, true] {
        let mut device = Device::new(s3).await;
        device.upload().await.unwrap();
        device.store().fail = Some((REMOTE_MANIFEST, StatusCode::GATEWAY_TIMEOUT));
        for _ in 0..3 {
            assert!(device.upload().await.is_err());
        }
        // Kept, because the server may still have stored the manifest.
        assert!(device.store().files.len() > ONE_GENERATION);
        device.store().fail = None;
        device.upload().await.unwrap();
        assert_eq!(device.store().files.len(), TWO_GENERATIONS);
    }
}

#[test]
fn legacy_artifacts_keep_fixed_names_and_weak_etags_are_skipped() {
    assert_eq!(artifact_key(None, REMOTE_DB_SQL), "db.sql");
    assert_eq!(artifact_key(None, REMOTE_SKILLS_ZIP), "skills.zip");
    assert_eq!(manifest_condition(true, Some("W/\"old\"")), None);
}
