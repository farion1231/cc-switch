use super::json_file::JsonMcpFile;
use crate::app_config::AppType;
use crate::error::AppError;
use crate::store::AppState;
use serde_json::Value;
use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::SystemTime,
};

struct CachedDocument {
    path: PathBuf,
    modified: SystemTime,
    len: u64,
    document: Arc<Value>,
}

static DOCUMENT_CACHE: Mutex<Option<CachedDocument>> = Mutex::new(None);

/// Called under FILE.lock. Cache only the native document, never the database
/// flags: imports and toggles can change those even when the file is unchanged.
fn read_cached_document(
    path: &Path,
    cache: &mut Option<CachedDocument>,
) -> Result<Arc<Value>, AppError> {
    let fingerprint = || {
        let metadata = std::fs::metadata(path).ok()?;
        Some((metadata.modified().ok()?, metadata.len()))
    };
    let before = fingerprint();
    if let (Some(cached), Some((modified, len))) = (cache.as_ref(), before) {
        if cached.path == path && cached.modified == modified && cached.len == len {
            return Ok(cached.document.clone());
        }
    }
    // Missing/unreadable/malformed files must not reuse a previous document.
    *cache = None;
    let document = Arc::new(FILE.read(path)?);
    if let Some((modified, len)) = before.filter(|_| before == fingerprint()) {
        *cache = Some(CachedDocument {
            path: path.to_owned(),
            modified,
            len,
            document: document.clone(),
        });
    }
    Ok(document)
}

static FILE: JsonMcpFile = JsonMcpFile {
    label: "Kimi Code",
    import_label: "Kimi Code",
    app: AppType::Kimi,
    path: || crate::kimi_config::data_dir().join("mcp.json"),
    transport_key: true,
    lock: Mutex::new(()),
};

pub fn sync(id: &str, spec: Option<&Value>) -> Result<(), AppError> {
    FILE.sync(id, spec)
}

pub(crate) fn sync_and_commit<T>(
    id: &str,
    spec: Option<&Value>,
    previous: Option<&Value>,
    commit: impl FnOnce() -> Result<T, AppError>,
) -> Result<T, AppError> {
    FILE.sync_and_commit(id, spec, previous, commit)
}

pub(crate) fn discover_ids() -> Result<Vec<String>, AppError> {
    let document = FILE.read(&(FILE.path)())?;
    Ok(document["mcpServers"]
        .as_object()
        .into_iter()
        .flatten()
        .filter(|(_, native)| {
            super::validation::validate_server_spec(&FILE.unified_spec(native)).is_ok()
        })
        .map(|(id, _)| id.clone())
        .collect())
}

pub fn import(state: &AppState, selection: super::ImportSelection<'_>) -> Result<usize, AppError> {
    FILE.import(state, selection)
}

/// Refresh only flags for known, matching native entries; never adopt a
/// conflicting transport or rewrite the user's Kimi configuration.
pub fn reconcile_enabled(state: &AppState, path: &Path) -> Result<(), AppError> {
    let _guard = crate::sync_utils::lock_file_operation(&FILE.lock);
    let document = read_cached_document(
        path,
        &mut DOCUMENT_CACHE.lock().unwrap_or_else(|e| e.into_inner()),
    )?;
    let servers = state.db.get_all_mcp_servers()?;
    for (id, server) in servers {
        let Some(native) = document["mcpServers"].get(&id) else {
            continue;
        };
        let spec = FILE.unified_spec(native);
        if super::validation::validate_server_spec(&spec).is_err()
            || FILE.transport_spec(&server.server) != FILE.transport_spec(&spec)
        {
            continue;
        }
        let enabled = match native.get("enabled") {
            None => true,
            Some(Value::Bool(enabled)) => *enabled,
            Some(_) => continue,
        };
        if server.apps.kimi != enabled {
            state.db.update_mcp_server_app_enabled(
                &id,
                &crate::app_config::AppType::Kimi,
                enabled,
            )?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app_config::{McpApps, McpServer};
    use serde_json::json;
    use std::fs;

    #[test]
    fn native_document_cache_reuses_unchanged_files_and_refreshes_changes() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("mcp.json");
        let mut cache = None;
        fs::write(&path, r#"{"mcpServers":{"one":{"command":"node"}}}"#).unwrap();
        let first = read_cached_document(&path, &mut cache).unwrap();
        let second = read_cached_document(&path, &mut cache).unwrap();
        assert!(std::sync::Arc::ptr_eq(&first, &second));

        // Same-length edits must invalidate by mtime, not just file size.
        fs::write(&path, r#"{"mcpServers":{"one":{"command":"ruby"}}}"#).unwrap();
        let modified =
            fs::metadata(&path).unwrap().modified().unwrap() + std::time::Duration::from_secs(2);
        fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_times(fs::FileTimes::new().set_modified(modified))
            .unwrap();
        assert_eq!(
            read_cached_document(&path, &mut cache).unwrap()["mcpServers"]["one"]["command"],
            "ruby"
        );

        fs::write(
            &path,
            r#"{"mcpServers":{"one":{"command":"node","enabled":false}}}"#,
        )
        .unwrap();
        let changed = read_cached_document(&path, &mut cache).unwrap();
        assert_eq!(changed["mcpServers"]["one"]["enabled"], false);
        fs::remove_file(&path).unwrap();
        assert_eq!(
            read_cached_document(&path, &mut cache).unwrap()["mcpServers"],
            json!({})
        );
        fs::write(&path, "{invalid").unwrap();
        assert!(read_cached_document(&path, &mut cache).is_err());
        fs::write(&path, r#"{"mcpServers":{"one":{"command":"python"}}}"#).unwrap();
        assert_eq!(
            read_cached_document(&path, &mut cache).unwrap()["mcpServers"]["one"]["command"],
            "python"
        );

        let other = dir.path().join("other.json");
        fs::write(&other, r#"{"mcpServers":{}}"#).unwrap();
        assert_eq!(
            read_cached_document(&other, &mut cache).unwrap()["mcpServers"],
            json!({})
        );
    }

    #[test]
    fn kimi_mcp_converts_transports_and_preserves_native_options() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("mcp.json");
        fs::write(&path, json!({"custom":"keep","mcpServers":{"server":{"url":"https://old.example.com","enabled":false,"deferred":true,"toolTimeoutMs":1234},"other":{"command":"node","args":["server.js"]}}}).to_string()).unwrap();
        FILE.sync_file(
            &path,
            "server",
            Some(
                &json!({"type":"sse","url":"https://example.com/sse","headers":{"X-Test":"keep"}}),
            ),
        )
        .unwrap();
        let value = FILE.read(&path).unwrap();
        assert_eq!(value["mcpServers"]["server"]["transport"], "sse");
        assert_eq!(value["mcpServers"]["server"]["enabled"], true);
        assert_eq!(value["mcpServers"]["server"]["deferred"], true);
        assert_eq!(value["mcpServers"]["server"]["toolTimeoutMs"], 1234);
        assert_eq!(
            FILE.unified_spec(&value["mcpServers"]["server"])["type"],
            "sse"
        );
        FILE.sync_file(
            &path,
            "server",
            Some(&json!({"type":"stdio","command":"node","args":["new.js"]})),
        )
        .unwrap();
        let value = FILE.read(&path).unwrap();
        assert!(value["mcpServers"]["server"].get("url").is_none());
        assert!(value["mcpServers"]["server"].get("transport").is_none());
        assert_eq!(value["mcpServers"]["other"]["command"], "node");
        assert_eq!(value["custom"], "keep");
    }

    #[test]
    fn kimi_mcp_preserves_malformed_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("mcp.json");
        fs::write(&path, "{invalid").unwrap();
        assert!(FILE
            .sync_file(&path, "test", Some(&json!({"command":"node"})))
            .is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), "{invalid");
    }
    #[test]
    fn reconcile_updates_only_matching_servers_flags() {
        let cases = [
            ("default enabled", json!({"command":"node"}), false, true),
            (
                "explicit disabled",
                json!({"command":"node","enabled":false}),
                true,
                false,
            ),
            (
                "conflicting command",
                json!({"command":"other"}),
                false,
                false,
            ),
            (
                "disabled conflict",
                json!({"command":"other","enabled":false}),
                true,
                true,
            ),
            (
                "conflicting cwd",
                json!({"command":"node","cwd":"/other"}),
                false,
                false,
            ),
            ("invalid entry", json!({"type":"sse"}), false, false),
            (
                "invalid enabled value",
                json!({"command":"node","enabled":"false"}),
                false,
                false,
            ),
            ("null entry", Value::Null, false, false),
        ];
        for (name, native, initial_enabled, expected_enabled) in cases {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("mcp.json");
            let original =
                json!({"mcpServers":{"shared":native,"unknown":{"command":"node"}}}).to_string();
            fs::write(&path, &original).unwrap();
            let state = AppState::new(std::sync::Arc::new(
                crate::database::Database::memory().unwrap(),
            ));
            let spec = json!({"type":"stdio","command":"node","toolTimeoutMs":1000});
            state
                .db
                .save_mcp_server(&McpServer {
                    id: "shared".into(),
                    name: "Shared".into(),
                    server: spec.clone(),
                    apps: McpApps {
                        kimi: initial_enabled,
                        claude: true,
                        ..Default::default()
                    },
                    description: Some("keep metadata".into()),
                    homepage: None,
                    docs: None,
                    tags: vec!["shared".into()],
                })
                .unwrap();

            reconcile_enabled(&state, &path).unwrap();

            let servers = state.db.get_all_mcp_servers().unwrap();
            let server = &servers["shared"];
            assert_eq!(server.apps.kimi, expected_enabled, "{name}");
            assert!(server.apps.claude, "{name}");
            assert_eq!(server.server, spec, "{name}");
            assert_eq!(
                server.description.as_deref(),
                Some("keep metadata"),
                "{name}"
            );
            assert_eq!(server.tags, vec!["shared"], "{name}");
            assert_eq!(servers.len(), 1, "{name}");
            assert_eq!(fs::read_to_string(&path).unwrap(), original, "{name}");

            if name == "default enabled" {
                // A database-only edit still needs reconciliation on a cache hit.
                state
                    .db
                    .update_mcp_server_app_enabled("shared", &AppType::Kimi, false)
                    .unwrap();
                reconcile_enabled(&state, &path).unwrap();
                assert!(state.db.get_all_mcp_servers().unwrap()["shared"].apps.kimi);
            }
        }
    }

    #[test]
    #[serial_test::serial]
    fn resync_after_reconcile_preserves_native_only_cwd() {
        let home = crate::test_support::TestHome::new();
        let _env = crate::test_support::EnvVars::new().set("KIMI_CODE_HOME", home.path());
        let path = home.path().join("mcp.json");
        let state = AppState::new(Arc::new(crate::database::Database::memory().unwrap()));
        let mut server = McpServer {
            id: "shared".into(),
            name: "Shared".into(),
            server: json!({"command":"node","args":["server.js"]}),
            apps: McpApps {
                kimi: true,
                ..Default::default()
            },
            description: None,
            homepage: None,
            docs: None,
            tags: vec![],
        };
        state.db.save_mcp_server(&server).unwrap();
        let native = json!({"command":"node","args":["server.js"],"cwd":"/work"});
        fs::write(&path, json!({"mcpServers":{"shared":native}}).to_string()).unwrap();

        reconcile_enabled(&state, &path).unwrap();
        let stored = &state.db.get_all_mcp_servers().unwrap()["shared"];
        assert!(stored.apps.kimi);
        assert_eq!(stored.server, server.server);
        assert_eq!(FILE.read(&path).unwrap()["mcpServers"]["shared"], native);

        let resync = || {
            let outcome = crate::services::McpService::resync_app(&state, &AppType::Kimi);
            assert!(outcome.ok, "{:?}", outcome.error);
            FILE.read(&path).unwrap()["mcpServers"]["shared"].clone()
        };
        let written = resync();
        assert_eq!(written["enabled"], true);
        assert_eq!(written["cwd"], "/work");
        assert_eq!(written["args"], json!(["server.js"]));

        // An explicit working directory in the database still takes precedence.
        server.server["cwd"] = json!("/updated");
        state.db.save_mcp_server(&server).unwrap();
        assert_eq!(resync()["cwd"], "/updated");

        // Kimi can disable an entry without deleting it. Clearing its managed
        // directory while re-enabling it in the editor omits the cwd key.
        let mut document = FILE.read(&path).unwrap();
        document["mcpServers"]["shared"]["enabled"] = json!(false);
        fs::write(&path, document.to_string()).unwrap();
        reconcile_enabled(&state, &path).unwrap();
        assert!(!state.db.get_all_mcp_servers().unwrap()["shared"].apps.kimi);
        server.server.as_object_mut().unwrap().remove("cwd");
        crate::services::McpService::upsert_server(&state, server.clone()).unwrap();
        let written = FILE.read(&path).unwrap();
        assert_eq!(written["mcpServers"]["shared"]["enabled"], true);
        assert!(written["mcpServers"]["shared"].get("cwd").is_none());

        // A directory changed outside the editor no longer belongs to the old spec.
        server.server["cwd"] = json!("/managed");
        crate::services::McpService::upsert_server(&state, server.clone()).unwrap();
        let mut document = FILE.read(&path).unwrap();
        document["mcpServers"]["shared"]["cwd"] = json!("/external");
        fs::write(&path, document.to_string()).unwrap();
        server.server.as_object_mut().unwrap().remove("cwd");
        crate::services::McpService::upsert_server(&state, server).unwrap();
        assert_eq!(
            FILE.read(&path).unwrap()["mcpServers"]["shared"]["cwd"],
            "/external"
        );
    }

    #[test]
    fn switching_away_from_stdio_removes_cwd() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("mcp.json");
        for spec in [
            json!({"url":"https://example.com/mcp"}),
            json!({"type":"sse","url":"https://example.com/sse"}),
        ] {
            fs::write(
                &path,
                r#"{"mcpServers":{"shared":{"command":"node","cwd":"/work"}}}"#,
            )
            .unwrap();
            FILE.sync_file(&path, "shared", Some(&spec)).unwrap();
            let written = FILE.read(&path).unwrap();
            let entry = &written["mcpServers"]["shared"];
            assert!(entry.get("cwd").is_none());
            assert_eq!(FILE.transport_spec(entry), FILE.transport_spec(&spec));
        }
    }

    #[test]
    fn reconcile_preserves_flags_when_native_file_or_entry_is_missing() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("mcp.json");
        let state = AppState::new(std::sync::Arc::new(
            crate::database::Database::memory().unwrap(),
        ));
        state
            .db
            .save_mcp_server(&McpServer {
                id: "managed".into(),
                name: "Managed".into(),
                server: json!({"command":"node"}),
                apps: McpApps {
                    kimi: true,
                    ..Default::default()
                },
                description: None,
                homepage: None,
                docs: None,
                tags: vec![],
            })
            .unwrap();

        reconcile_enabled(&state, &path).unwrap();
        assert!(state.db.get_all_mcp_servers().unwrap()["managed"].apps.kimi);
        assert!(!path.exists());

        fs::write(&path, r#"{"mcpServers":{}}"#).unwrap();
        reconcile_enabled(&state, &path).unwrap();
        assert!(state.db.get_all_mcp_servers().unwrap()["managed"].apps.kimi);

        fs::write(&path, "{invalid").unwrap();
        assert!(reconcile_enabled(&state, &path).is_err());
        assert!(state.db.get_all_mcp_servers().unwrap()["managed"].apps.kimi);
        assert_eq!(fs::read_to_string(&path).unwrap(), "{invalid");
    }
}
