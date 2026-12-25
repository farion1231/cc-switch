//! Background auto sync shared by the WebDAV and S3 backends: local DB
//! changes are debounced, then the snapshot is uploaded under the global
//! sync lock. Each backend supplies its settings and upload call through
//! [`AutoSyncBackend`].

use std::future::Future;
use std::marker::PhantomData;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use tauri::{AppHandle, Emitter, Manager, Runtime};
use tokio::sync::mpsc::error::TrySendError;
use tokio::sync::mpsc::{channel, Receiver, Sender};
use tokio::sync::Notify;

use crate::database::Database;
use crate::error::AppError;
use crate::services::sync_protocol::{run_with_sync_lock, should_trigger_auto_sync_for_table};
use crate::settings::WebDavSyncStatus;

const AUTO_SYNC_DEBOUNCE_MS: u64 = 1000;
const MAX_AUTO_SYNC_WAIT_MS: u64 = 10_000;

pub(crate) struct AutoSyncSchedule {
    pub anchor_ms: u64,
    pub interval_ms: u64,
}

impl AutoSyncSchedule {
    fn next_at(&self, now_ms: u64) -> u64 {
        if now_ms < self.anchor_ms {
            return self.anchor_ms;
        }
        now_ms.saturating_add(self.interval_ms - (now_ms - self.anchor_ms) % self.interval_ms)
    }
}

pub(crate) trait AutoSyncBackend: Send + Sync + 'static {
    type Settings: Send + 'static;
    /// Log prefix, e.g. `WebDAV`.
    const NAME: &'static str;
    /// Event the frontend listens to for auto sync results.
    const STATUS_EVENT: &'static str;
    fn poll_schedule() -> Option<AutoSyncSchedule> {
        None
    }
    fn now_ms() -> u64 {
        chrono::Utc::now().timestamp_millis().max(0) as u64
    }
    fn application_generation() -> u64 {
        0
    }

    fn state() -> &'static AutoSyncState;
    fn load() -> Option<Self::Settings>;
    fn wants_auto_sync(settings: &Self::Settings) -> bool;
    fn status_mut(settings: &mut Self::Settings) -> &mut WebDavSyncStatus;
    fn store_status(status: WebDavSyncStatus) -> Result<(), AppError>;
    fn upload<'a>(
        db: &'a Database,
        settings: &'a mut Self::Settings,
    ) -> impl Future<Output = Result<Value, AppError>> + Send + 'a;
}

/// Per-backend worker state.
pub(crate) struct AutoSyncState {
    tx: OnceLock<Sender<String>>,
    suppress_depth: AtomicUsize,
    schedule_changed: Notify,
}

impl AutoSyncState {
    pub(crate) const fn new() -> Self {
        Self {
            tx: OnceLock::new(),
            suppress_depth: AtomicUsize::new(0),
            schedule_changed: Notify::const_new(),
        }
    }
}

/// While alive, DB changes don't queue an auto upload for backend `B`.
pub(crate) struct SuppressionGuard<B: AutoSyncBackend>(PhantomData<B>);

impl<B: AutoSyncBackend> SuppressionGuard<B> {
    pub fn new() -> Self {
        B::state().suppress_depth.fetch_add(1, Ordering::SeqCst);
        Self(PhantomData)
    }
}

impl<B: AutoSyncBackend> Drop for SuppressionGuard<B> {
    fn drop(&mut self) {
        let _ =
            B::state()
                .suppress_depth
                .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |value| {
                    Some(value.saturating_sub(1))
                });
    }
}

pub(crate) fn is_suppressed<B: AutoSyncBackend>() -> bool {
    B::state().suppress_depth.load(Ordering::SeqCst) > 0
}

fn enqueue_change_signal(tx: &Sender<String>, table: &str) -> bool {
    match tx.try_send(table.to_string()) {
        Ok(()) => true,
        Err(TrySendError::Full(_)) | Err(TrySendError::Closed(_)) => false,
    }
}

fn auto_sync_wait_duration(started_at: Instant, now: Instant) -> Option<Duration> {
    let max_wait = Duration::from_millis(MAX_AUTO_SYNC_WAIT_MS);
    let debounce = Duration::from_millis(AUTO_SYNC_DEBOUNCE_MS);
    let elapsed = now.saturating_duration_since(started_at);
    if elapsed >= max_wait {
        return None;
    }
    Some(debounce.min(max_wait - elapsed))
}

fn load_if_auto_sync<B: AutoSyncBackend>() -> Option<B::Settings> {
    B::load().filter(B::wants_auto_sync)
}

fn persist_auto_sync_error<B: AutoSyncBackend>(settings: &mut B::Settings, error: &AppError) {
    let status = B::status_mut(settings);
    status.last_error = Some(error.to_string());
    status.last_error_source = Some("auto".to_string());
    let _ = B::store_status(status.clone());
}

fn emit_auto_sync_status_updated<B: AutoSyncBackend, R: Runtime>(
    app: &AppHandle<R>,
    status: &str,
    error: Option<&str>,
    applied: bool,
) {
    let payload = match error {
        Some(message) => json!({
            "source": "auto",
            "status": status,
            "error": message,
            "applied": applied,
        }),
        None => json!({
            "source": "auto",
            "status": status,
            "applied": applied,
        }),
    };

    if let Err(err) = app.emit(B::STATUS_EVENT, payload) {
        log::debug!(
            "[{}] failed to emit sync status update event: {err}",
            B::NAME
        );
    }
}

async fn run_auto_sync_upload<B: AutoSyncBackend, R: Runtime>(
    db: &Database,
    app: &AppHandle<R>,
) -> Result<(), AppError> {
    if load_if_auto_sync::<B>().is_none() {
        return Ok(());
    }
    // Re-read the settings under the sync lock so a "clear config" or "turn
    // off auto sync" that got the lock first is honoured instead of uploading
    // with the stale credentials captured before waiting.
    let outcome = run_with_sync_lock(async {
        let Some(mut sync_settings) = load_if_auto_sync::<B>() else {
            return Ok(None);
        };
        let before = B::application_generation();
        let mut result = B::upload(db, &mut sync_settings).await;
        let applied = B::application_generation() != before
            || result
                .as_ref()
                .is_ok_and(|value| value.get("applied").and_then(Value::as_bool) == Some(true));
        let state = app
            .try_state::<crate::store::AppState>()
            .map(|state| state.inner().clone());
        if let Some(state) = state {
            result = super::sync_projection::project_sync_result(result, state, applied).await;
        }
        Ok(Some((sync_settings, result, applied)))
    })
    .await?;
    let Some((mut sync_settings, result, applied)) = outcome else {
        return Ok(());
    };
    match result {
        Ok(value) => {
            let status = if value.get("status").and_then(Value::as_str) == Some("conflicts") {
                "conflicts"
            } else {
                "success"
            };
            emit_auto_sync_status_updated::<B, R>(
                app,
                status,
                value.get("warning").and_then(Value::as_str),
                applied,
            );
            Ok(())
        }
        Err(err) => {
            persist_auto_sync_error::<B>(&mut sync_settings, &err);
            emit_auto_sync_status_updated::<B, R>(app, "error", Some(&err.to_string()), applied);
            Err(err)
        }
    }
}

pub fn notify_db_changed<B: AutoSyncBackend>(table: &str) {
    if is_suppressed::<B>() {
        return;
    }
    if !should_trigger_auto_sync_for_table(table) {
        return;
    }
    request_sync::<B>(table);
}

pub(crate) fn request_sync<B: AutoSyncBackend>(reason: &str) {
    let Some(tx) = B::state().tx.get() else {
        return;
    };
    let _ = enqueue_change_signal(tx, reason);
}

pub(crate) fn refresh_schedule<B: AutoSyncBackend>() {
    B::state().schedule_changed.notify_one();
}

pub fn start_worker<B: AutoSyncBackend>(db: Arc<Database>, app: AppHandle) {
    if B::state().tx.get().is_some() {
        return;
    }

    // Buffer size 1 is enough: we only need "dirty" signals, not every event.
    let (tx, rx) = channel::<String>(1);
    if B::state().tx.set(tx).is_err() {
        return;
    }

    tauri::async_runtime::spawn(async move {
        run_worker_loop::<B, _>(db, rx, app).await;
    });
}

async fn run_worker_loop<B: AutoSyncBackend, R: Runtime>(
    db: Arc<Database>,
    mut rx: Receiver<String>,
    app: AppHandle<R>,
) {
    loop {
        let deadline = B::poll_schedule().map(|schedule| schedule.next_at(B::now_ms()));
        // Recheck wall time at least once a minute after sleep or a clock adjustment.
        let wait = Duration::from_millis(
            deadline.map_or(60_000, |at| at.saturating_sub(B::now_ms()).min(60_000)),
        );
        let first_table = tokio::select! {
            message = rx.recv() => match message {
                Some(message) => message,
                None => return,
            },
            _ = B::state().schedule_changed.notified() => continue,
            _ = tokio::time::sleep(wait), if deadline.is_some() => {
                if B::now_ms() < deadline.unwrap() {
                    continue;
                }
                "poll".to_string()
            },
        };
        let started_at = Instant::now();
        let mut merged_count = 1usize;

        if first_table != "poll" {
            while let Some(wait_for) = auto_sync_wait_duration(started_at, Instant::now()) {
                let timeout = tokio::time::timeout(wait_for, rx.recv()).await;

                match timeout {
                    Ok(Some(_)) => merged_count += 1,
                    Ok(None) => return,
                    Err(_) => break,
                }
            }
        }

        log::debug!(
            "[{}][AutoSync] Triggered by table={first_table}, merged_changes={merged_count}",
            B::NAME
        );

        if let Err(err) = run_auto_sync_upload::<B, R>(&db, &app).await {
            log::warn!("[{}][AutoSync] Upload failed: {err}", B::NAME);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        auto_sync_wait_duration, run_worker_loop, AutoSyncBackend, AUTO_SYNC_DEBOUNCE_MS,
        MAX_AUTO_SYNC_WAIT_MS,
    };
    use crate::database::Database;
    use crate::error::AppError;
    use crate::services::s3_auto_sync::S3AutoSync;
    use crate::services::sync_protocol::sync_mutex;
    use crate::services::webdav_auto_sync::WebDavAutoSync;
    use crate::settings::{self, AppSettings, S3SyncSettings, WebDavSyncSettings};
    use crate::test_support::EnvVars;
    use serial_test::serial;
    use std::io::{BufRead, BufReader, Read, Write};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;
    use std::time::{Duration, Instant};
    use tokio::sync::mpsc::channel;

    struct PollingBackend;
    static POLLING_STATE: super::AutoSyncState = super::AutoSyncState::new();
    static POLLING_CALLS: AtomicUsize = AtomicUsize::new(0);
    static POLLING_START: std::sync::Mutex<Option<tokio::time::Instant>> =
        std::sync::Mutex::new(None);
    static POLLING_INTERVAL_MS: std::sync::atomic::AtomicU64 =
        std::sync::atomic::AtomicU64::new(60_000);
    static POLLING_UPLOAD_MS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    static POLLING_ENABLED: std::sync::atomic::AtomicBool =
        std::sync::atomic::AtomicBool::new(true);

    fn reset_polling() {
        POLLING_CALLS.store(0, Ordering::SeqCst);
        POLLING_INTERVAL_MS.store(60_000, Ordering::SeqCst);
        POLLING_UPLOAD_MS.store(0, Ordering::SeqCst);
        POLLING_ENABLED.store(true, Ordering::SeqCst);
        *POLLING_START.lock().unwrap() = Some(tokio::time::Instant::now());
    }

    async fn advance_polling(milliseconds: u64) {
        tokio::time::advance(Duration::from_millis(milliseconds)).await;
        tokio::task::yield_now().await;
    }

    impl AutoSyncBackend for PollingBackend {
        type Settings = WebDavSyncSettings;
        const NAME: &'static str = "Polling test";
        const STATUS_EVENT: &'static str = "polling-test-updated";
        fn poll_schedule() -> Option<super::AutoSyncSchedule> {
            POLLING_ENABLED
                .load(Ordering::SeqCst)
                .then(|| super::AutoSyncSchedule {
                    anchor_ms: 17_000,
                    interval_ms: POLLING_INTERVAL_MS.load(Ordering::SeqCst),
                })
        }
        fn now_ms() -> u64 {
            POLLING_START.lock().unwrap().unwrap().elapsed().as_millis() as u64
        }

        fn state() -> &'static super::AutoSyncState {
            &POLLING_STATE
        }
        fn load() -> Option<Self::Settings> {
            Some(WebDavSyncSettings::default())
        }
        fn wants_auto_sync(_: &Self::Settings) -> bool {
            true
        }
        fn status_mut(settings: &mut Self::Settings) -> &mut crate::settings::WebDavSyncStatus {
            &mut settings.status
        }
        fn store_status(_: crate::settings::WebDavSyncStatus) -> Result<(), AppError> {
            Ok(())
        }
        async fn upload(
            _: &Database,
            _: &mut Self::Settings,
        ) -> Result<serde_json::Value, AppError> {
            POLLING_CALLS.fetch_add(1, Ordering::SeqCst);
            tokio::time::sleep(Duration::from_millis(
                POLLING_UPLOAD_MS.load(Ordering::SeqCst),
            ))
            .await;
            Ok(serde_json::json!({ "status": "unchanged", "applied": false }))
        }
    }

    #[tokio::test(start_paused = true)]
    #[serial]
    async fn polls_without_local_database_notifications() {
        reset_polling();
        let db = Arc::new(Database::memory().expect("memory database"));
        let app = tauri::test::mock_app();
        let (tx, rx) = channel::<String>(1);
        let worker = tokio::spawn(run_worker_loop::<PollingBackend, _>(
            db,
            rx,
            app.handle().clone(),
        ));
        tokio::task::yield_now().await;
        tokio::time::advance(Duration::from_secs(60)).await;
        tokio::task::yield_now().await;
        tokio::time::advance(Duration::from_millis(AUTO_SYNC_DEBOUNCE_MS)).await;
        tokio::task::yield_now().await;
        assert_eq!(POLLING_CALLS.load(Ordering::SeqCst), 1);
        drop(tx);
        worker.await.expect("worker completed");
    }

    #[test]
    fn schedule_keeps_phase_across_restarts_interval_changes_and_clock_changes() {
        let mut schedule = super::AutoSyncSchedule {
            anchor_ms: 17_000,
            interval_ms: 60_000,
        };
        assert_eq!(schedule.next_at(0), 17_000);
        assert_eq!(schedule.next_at(17_000), 77_000);
        assert_eq!(schedule.next_at(76_999), 77_000);
        assert_eq!(schedule.next_at(142_000), 197_000);
        assert_eq!(schedule.next_at(1_000), 17_000);
        schedule.interval_ms = 300_000;
        assert_eq!(schedule.next_at(142_000), 317_000);
    }

    #[tokio::test(start_paused = true)]
    #[serial]
    async fn schedule_refreshes_without_upload_and_local_changes_keep_poll_phase() {
        reset_polling();
        let db = Arc::new(Database::memory().unwrap());
        let app = tauri::test::mock_app();
        let (tx, rx) = channel(1);
        let worker = tokio::spawn(run_worker_loop::<PollingBackend, _>(
            db,
            rx,
            app.handle().clone(),
        ));
        tokio::task::yield_now().await;
        advance_polling(16_999).await;
        assert_eq!(POLLING_CALLS.load(Ordering::SeqCst), 0);
        advance_polling(1).await;
        assert_eq!(POLLING_CALLS.load(Ordering::SeqCst), 1);
        tx.send("providers".into()).await.unwrap();
        tokio::task::yield_now().await;
        advance_polling(AUTO_SYNC_DEBOUNCE_MS).await;
        assert_eq!(POLLING_CALLS.load(Ordering::SeqCst), 2);
        advance_polling(59_000).await;
        assert_eq!(POLLING_CALLS.load(Ordering::SeqCst), 3);

        POLLING_INTERVAL_MS.store(180_000, Ordering::SeqCst);
        super::refresh_schedule::<PollingBackend>();
        tokio::task::yield_now().await;
        advance_polling(60_000).await;
        assert_eq!(POLLING_CALLS.load(Ordering::SeqCst), 3);
        advance_polling(60_000).await;
        assert_eq!(POLLING_CALLS.load(Ordering::SeqCst), 4);
        POLLING_ENABLED.store(false, Ordering::SeqCst);
        super::refresh_schedule::<PollingBackend>();
        tokio::task::yield_now().await;
        advance_polling(360_000).await;
        assert_eq!(POLLING_CALLS.load(Ordering::SeqCst), 4);
        POLLING_ENABLED.store(true, Ordering::SeqCst);
        super::refresh_schedule::<PollingBackend>();
        tokio::task::yield_now().await;
        assert_eq!(POLLING_CALLS.load(Ordering::SeqCst), 4);
        advance_polling(60_000).await;
        advance_polling(60_000).await;
        advance_polling(60_000).await;
        assert_eq!(POLLING_CALLS.load(Ordering::SeqCst), 5);
        drop(tx);
        worker.await.unwrap();
    }

    #[tokio::test(start_paused = true)]
    #[serial]
    async fn slow_sync_skips_missed_ticks_and_restart_preserves_next_tick() {
        reset_polling();
        POLLING_UPLOAD_MS.store(125_000, Ordering::SeqCst);
        let db = Arc::new(Database::memory().unwrap());
        let app = tauri::test::mock_app();
        let (_tx, rx) = channel(1);
        let worker = tokio::spawn(run_worker_loop::<PollingBackend, _>(
            Arc::clone(&db),
            rx,
            app.handle().clone(),
        ));
        tokio::task::yield_now().await;
        advance_polling(17_000).await;
        assert_eq!(POLLING_CALLS.load(Ordering::SeqCst), 1);
        advance_polling(125_000).await;
        assert_eq!(POLLING_CALLS.load(Ordering::SeqCst), 1);
        worker.abort();
        let _ = worker.await;
        POLLING_UPLOAD_MS.store(0, Ordering::SeqCst);
        let (tx, rx) = channel(1);
        let worker = tokio::spawn(run_worker_loop::<PollingBackend, _>(
            db,
            rx,
            app.handle().clone(),
        ));
        tokio::task::yield_now().await;
        advance_polling(54_999).await;
        assert_eq!(POLLING_CALLS.load(Ordering::SeqCst), 1);
        advance_polling(1).await;
        assert_eq!(POLLING_CALLS.load(Ordering::SeqCst), 2);
        drop(tx);
        worker.await.unwrap();
    }

    #[test]
    fn max_wait_caps_flush_latency_for_continuous_events() {
        let started = Instant::now();
        let later = started + Duration::from_millis(MAX_AUTO_SYNC_WAIT_MS + 1);
        assert!(auto_sync_wait_duration(started, later).is_none());
    }

    #[test]
    fn service_layer_does_not_depend_on_commands_layer() {
        let needle = ["crate", "commands", ""].join("::");
        for source in [
            include_str!("auto_sync.rs"),
            include_str!("webdav_auto_sync.rs"),
            include_str!("s3_auto_sync.rs"),
        ] {
            assert!(
                !source.contains(&needle),
                "services layer should not depend on commands layer"
            );
        }
    }

    /// A remote that answers 200 to every request and counts them.
    fn counting_remote() -> (String, Arc<AtomicUsize>) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind local listener");
        let url = format!("http://{}", listener.local_addr().expect("local addr"));
        let hits = Arc::new(AtomicUsize::new(0));
        let hits_in_thread = Arc::clone(&hits);
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { continue };
                hits_in_thread.fetch_add(1, Ordering::SeqCst);
                let mut reader = BufReader::new(stream.try_clone().expect("clone stream"));
                let mut body_len = 0;
                loop {
                    let mut line = String::new();
                    if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                        break;
                    }
                    if let Some(value) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                        body_len = value.trim().parse().unwrap_or(0);
                    }
                }
                let _ = reader.read_exact(&mut vec![0; body_len]);
                let _ = stream.write_all(
                    b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                );
            }
        });
        (url, hits)
    }

    fn webdav_settings(remote: &str, enabled: bool, auto_sync: bool) -> WebDavSyncSettings {
        WebDavSyncSettings {
            enabled,
            auto_sync,
            base_url: remote.to_string(),
            username: "alice".to_string(),
            password: "secret".to_string(),
            ..WebDavSyncSettings::default()
        }
    }

    fn s3_settings(remote: &str, enabled: bool, auto_sync: bool) -> S3SyncSettings {
        S3SyncSettings {
            enabled,
            auto_sync,
            region: "us-east-1".to_string(),
            bucket: "bucket".to_string(),
            access_key_id: "AKID".to_string(),
            secret_access_key: "SECRET".to_string(),
            endpoint: remote.to_string(),
            ..S3SyncSettings::default()
        }
    }

    /// What the user does while the auto upload waits for the sync lock.
    enum UserChange {
        Nothing,
        /// Saves the same config with these `(enabled, auto_sync)` flags.
        Save(bool, bool),
        /// Clears the saved config.
        Clear,
    }

    /// Points settings at a fresh home for one test and puts the old one back.
    struct IsolatedHome {
        _env: EnvVars,
        _dir: tempfile::TempDir,
    }

    impl IsolatedHome {
        fn new() -> Self {
            let dir = tempfile::tempdir().expect("create test home");
            let env = EnvVars::new().set("CC_SWITCH_TEST_HOME", dir.path());
            settings::update_settings(AppSettings::default()).expect("reset settings");
            Self {
                _env: env,
                _dir: dir,
            }
        }
    }

    impl Drop for IsolatedHome {
        fn drop(&mut self) {
            let _ = settings::update_settings(AppSettings::default());
        }
    }

    /// A DB change queues an auto upload while another sync operation holds
    /// the lock. While it waits, the user makes `change`. Returns how many
    /// requests reached the remote.
    async fn requests_after_queued_upload<B: AutoSyncBackend>(
        store: fn(Option<B::Settings>) -> Result<(), AppError>,
        settings_for: fn(&str, bool, bool) -> B::Settings,
        change: UserChange,
    ) -> usize {
        let _home = IsolatedHome::new();
        let (remote, hits) = counting_remote();
        store(Some(settings_for(&remote, true, true))).expect("seed settings");

        let db = Arc::new(Database::memory().expect("memory db"));
        let app = tauri::test::mock_app();
        let (tx, rx) = channel::<String>(1);

        let other_sync = sync_mutex().lock().await;
        let worker = tokio::spawn(run_worker_loop::<B, _>(db, rx, app.handle().clone()));
        tx.send("providers".to_string())
            .await
            .expect("queue change");
        // Past the debounce, so the upload is queued on the sync lock.
        tokio::time::sleep(Duration::from_millis(AUTO_SYNC_DEBOUNCE_MS + 300)).await;

        match change {
            UserChange::Nothing => {}
            UserChange::Save(enabled, auto_sync) => {
                store(Some(settings_for(&remote, enabled, auto_sync))).expect("save settings")
            }
            UserChange::Clear => store(None).expect("clear settings"),
        }
        drop(other_sync);
        drop(tx);
        tokio::time::timeout(Duration::from_secs(10), worker)
            .await
            .expect("worker should finish")
            .expect("worker should not panic");
        hits.load(Ordering::SeqCst)
    }

    macro_rules! queued_upload_tests {
        ($name:ident, $backend:ty, $store:path, $settings:path) => {
            mod $name {
                use super::*;

                async fn requests(change: UserChange) -> usize {
                    requests_after_queued_upload::<$backend>($store, $settings, change).await
                }

                #[tokio::test]
                #[serial]
                async fn queued_upload_runs_when_settings_are_unchanged() {
                    let requests = requests(UserChange::Nothing).await;
                    assert!(requests > 0, "the queued upload should reach the remote");
                }

                #[tokio::test]
                #[serial]
                async fn queued_upload_is_dropped_after_auto_sync_is_turned_off() {
                    let requests = requests(UserChange::Save(true, false)).await;
                    assert_eq!(
                        requests, 0,
                        "nothing may be uploaded after auto sync is off"
                    );
                }

                #[tokio::test]
                #[serial]
                async fn queued_upload_is_dropped_after_sync_is_disabled() {
                    let requests = requests(UserChange::Save(false, true)).await;
                    assert_eq!(
                        requests, 0,
                        "nothing may be uploaded after sync is disabled"
                    );
                }

                #[tokio::test]
                #[serial]
                async fn queued_upload_is_dropped_after_config_is_cleared() {
                    let requests = requests(UserChange::Clear).await;
                    assert_eq!(
                        requests, 0,
                        "nothing may be uploaded after the config is cleared"
                    );
                }
            }
        };
    }

    queued_upload_tests!(
        webdav,
        WebDavAutoSync,
        settings::set_webdav_sync_settings,
        webdav_settings
    );
    queued_upload_tests!(s3, S3AutoSync, settings::set_s3_sync_settings, s3_settings);
}
