//! 故障转移队列 DAO
//!
//! 管理代理模式下的故障转移队列（基于 providers 表的 in_failover_queue 字段）

use crate::app_config::AppType;
use crate::database::{lock_conn, Database, RecoverPoisoned};
use crate::error::AppError;
use crate::provider::Provider;
use crate::proxy::provider_router::{provider_supports_failover, same_wire_protocol};
use rusqlite::{params, Connection, OpenFlags, TransactionBehavior};
use serde::{Deserialize, Serialize};
use std::{collections::HashMap, path::Path, sync::Arc, time::Duration};

pub(crate) type FailoverQueue = Arc<[Provider]>;

/// Data-version changes can be unrelated writes (including request logs).
/// Compare the actual ordered queue and routing eligibility, not the DB version.
pub(crate) fn same_failover_queue(app: &AppType, old: &FailoverQueue, new: &FailoverQueue) -> bool {
    Arc::ptr_eq(old, new)
        || (old.len() == new.len()
            && old.iter().zip(new.iter()).all(|(old, new)| {
                old.id == new.id
                    && provider_supports_failover(app, old) == provider_supports_failover(app, new)
                    && same_wire_protocol(app, old, new)
            }))
}

// Use a separate WAL reader so routing never needs the writer mutex to check for commits.
pub(in crate::database) struct FailoverReader {
    conn: Connection,
    queues: HashMap<String, FailoverSnapshot>,
}

struct FailoverSnapshot {
    data_version: i64,
    providers: FailoverQueue,
    current: Option<Provider>,
    pointers: Option<RoutePointers>,
}

#[derive(PartialEq, Eq)]
struct RoutePointers {
    proxy_id: Option<String>,
    local_id: Option<String>,
}

impl RoutePointers {
    fn read(&self, conn: &Connection, app_type: &AppType) -> Result<Option<Provider>, AppError> {
        Database::routing_current_on_conn(
            conn,
            app_type,
            self.proxy_id.as_deref(),
            self.local_id.as_deref(),
        )
    }
}

impl FailoverReader {
    pub(in crate::database) fn open(path: &Path) -> Result<Self, AppError> {
        let conn = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        conn.busy_timeout(Duration::from_secs(5))?;
        Ok(Self {
            conn,
            queues: HashMap::new(),
        })
    }

    fn get(
        &mut self,
        app_type: &AppType,
        pointers: Option<RoutePointers>,
    ) -> Result<(Option<Provider>, FailoverQueue), AppError> {
        let data_version = self
            .conn
            .prepare_cached("PRAGMA main.data_version")?
            .query_row([], |row| row.get(0))?;
        let key = app_type.as_str();
        if let Some(entry) = self.queues.get(key).filter(|entry| {
            entry.data_version == data_version && (pointers.is_none() || entry.pointers == pointers)
        }) {
            let current = pointers.is_some().then(|| entry.current.clone()).flatten();
            return Ok((current, entry.providers.clone()));
        }

        // Read current policy and retry targets from the same SQLite snapshot.
        let tx = self.conn.transaction()?;
        let current = match &pointers {
            Some(pointers) => pointers.read(&tx, app_type)?,
            None => None,
        };
        let providers: FailoverQueue = load_failover_providers(&tx, app_type)?.into();
        tx.commit()?;
        self.queues.insert(
            key.to_owned(),
            FailoverSnapshot {
                data_version,
                providers: providers.clone(),
                current: current.clone(),
                pointers,
            },
        );
        Ok((current, providers))
    }
}

impl RecoverPoisoned for FailoverReader {
    fn recover_poisoned(&mut self) -> Result<(), AppError> {
        self.queues.clear();
        self.conn.recover_poisoned()
    }
}

pub(super) fn load_failover_providers(
    conn: &Connection,
    app_type: &AppType,
) -> Result<Vec<Provider>, AppError> {
    // 路由不写库：一个成员读不出来就跳过它，用其余成员照常转发。
    Ok(Database::load_providers_on_conn(conn, app_type, true)?
        .into_readable("故障转移队列")
        .into_values()
        .collect())
}

/// Reject a mutation only if it would make a usable, enabled queue unusable.
/// Check against the same transaction as the mutation, including external writers.
pub(super) fn guard_failover_queue_removal(
    conn: &Connection,
    app: &AppType,
    provider_id: &str,
    replacement: Option<&Provider>,
) -> Result<(), AppError> {
    if !app.spec().local_proxy
        || !conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM proxy_config WHERE app_type = ?1 AND auto_failover_enabled != 0)
                AND EXISTS(SELECT 1 FROM providers WHERE app_type = ?1 AND id = ?2 AND in_failover_queue = 1)",
            params![app, provider_id],
            |row| row.get::<_, bool>(0),
        )?
    {
        return Ok(());
    }
    let route = if *app == AppType::Agy {
        let mode = crate::mode::current::mode_state(app);
        let proxy_id = if mode.is_proxy() {
            mode.proxy_route
        } else {
            None
        };
        let local_id = crate::mode::current::local_direct_pointer(app);
        Database::routing_current_on_conn(conn, app, proxy_id.as_deref(), local_id.as_deref())?
    } else {
        None
    };
    let eligible = |provider: &Provider, route: Option<&Provider>| {
        provider_supports_failover(app, provider)
            && route.is_none_or(|route| same_wire_protocol(app, route, provider))
    };
    let queue = load_failover_providers(conn, app)?;
    if !queue
        .iter()
        .any(|provider| provider.id == provider_id && eligible(provider, route.as_ref()))
    {
        return Ok(());
    }
    let new_route = if route.as_ref().is_some_and(|route| route.id == provider_id) {
        replacement.or(route.as_ref())
    } else {
        route.as_ref()
    };
    if replacement.is_some_and(|provider| eligible(provider, new_route))
        || queue
            .iter()
            .any(|provider| provider.id != provider_id && eligible(provider, new_route))
    {
        return Ok(());
    }
    Err(AppError::localized(
        "failover.queue.last_provider",
        "自动故障转移已开启。请先加入另一个可用供应商，或关闭自动故障转移。",
        "Automatic failover is enabled. Add another eligible provider or turn off automatic failover first.",
    ))
}

/// 故障转移队列条目（简化版，用于前端展示）
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FailoverQueueItem {
    pub provider_id: String,
    pub provider_name: String,
    pub sort_index: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub provider_notes: Option<String>,
}

impl Database {
    /// 获取故障转移队列（按 sort_index 排序）
    pub fn get_failover_queue(
        &self,
        app_type: &AppType,
    ) -> Result<Vec<FailoverQueueItem>, AppError> {
        let conn = lock_conn!(self.conn);

        let mut stmt = conn
            .prepare(
                "SELECT id, name, sort_index, notes
                 FROM providers
                 WHERE app_type = ?1 AND in_failover_queue = 1
                 ORDER BY COALESCE(sort_index, 999999), id ASC",
            )
            .map_err(|e| AppError::Database(e.to_string()))?;

        let items = stmt
            .query_map([app_type], |row| {
                Ok(FailoverQueueItem {
                    provider_id: row.get(0)?,
                    provider_name: row.get(1)?,
                    sort_index: row.get(2)?,
                    provider_notes: row.get(3)?,
                })
            })
            .map_err(|e| AppError::Database(e.to_string()))?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| AppError::Database(e.to_string()))?;

        Ok(items)
    }

    /// Full queued provider rows in retry order, from committed storage.
    pub(crate) fn failover_queue_snapshot(
        &self,
        app_type: &AppType,
    ) -> Result<FailoverQueue, AppError> {
        if let Some(reader) = &self.read_cache.failover_reader {
            return lock_conn!(reader)
                .get(app_type, None)
                .map(|(_, queue)| queue);
        }

        self.read_cache.failover.get_or_load(app_type.as_str(), || {
            let conn = lock_conn!(self.conn);
            Ok(load_failover_providers(&conn, app_type)?.into())
        })
    }

    pub(crate) fn get_failover_route(
        &self,
        app_type: &AppType,
        proxy_id: Option<String>,
        local_id: Option<String>,
    ) -> Result<(Option<Provider>, FailoverQueue), AppError> {
        let pointers = RoutePointers { proxy_id, local_id };
        if let Some(reader) = &self.read_cache.failover_reader {
            return lock_conn!(reader).get(app_type, Some(pointers));
        }

        let mut conn = lock_conn!(self.conn);
        let tx = conn.transaction()?;
        let current = pointers.read(&tx, app_type)?;
        let queue = load_failover_providers(&tx, app_type)?;
        tx.commit()?;
        Ok((current, queue.into()))
    }

    /// 添加供应商到故障转移队列
    pub fn add_to_failover_queue(
        &self,
        app_type: &AppType,
        provider_id: &str,
    ) -> Result<(), AppError> {
        let conn = lock_conn!(self.conn);

        conn.execute(
            "UPDATE providers SET in_failover_queue = 1 WHERE id = ?1 AND app_type = ?2 AND in_failover_queue = 0",
            rusqlite::params![provider_id, app_type],
        )
        .map_err(|e| AppError::Database(e.to_string()))?;

        Ok(())
    }

    pub(crate) fn check_failover_queue_removal(
        &self,
        app: &AppType,
        provider_id: &str,
    ) -> Result<(), AppError> {
        let conn = lock_conn!(self.conn);
        guard_failover_queue_removal(&conn, app, provider_id, None)
    }

    /// 从故障转移队列中移除供应商
    pub fn remove_from_failover_queue(
        &self,
        app_type: &AppType,
        provider_id: &str,
    ) -> Result<(), AppError> {
        let mut conn = lock_conn!(self.conn);
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        guard_failover_queue_removal(&tx, app_type, provider_id, None)?;
        tx.execute(
            "UPDATE providers SET in_failover_queue = 0 WHERE id = ?1 AND app_type = ?2 AND in_failover_queue = 1",
            params![provider_id, app_type],
        )?;
        tx.execute(
            "DELETE FROM provider_health WHERE provider_id = ?1 AND app_type = ?2",
            params![provider_id, app_type],
        )?;
        tx.commit()?;

        log::info!("已从故障转移队列移除供应商 {provider_id} ({app_type}), 并清除其健康状态");

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn enabled_queue_keeps_its_last_provider_on_removal_or_deletion() {
        let db = Database::memory().unwrap();
        let app = &AppType::Claude;
        for id in ["a", "b"] {
            db.save_provider(
                app,
                &Provider::with_id(id.into(), id.into(), json!({}), None),
            )
            .unwrap();
        }
        let mut official = Provider::with_id("official".into(), "Official".into(), json!({}), None);
        official.category = Some("official".into());
        official.in_failover_queue = true;
        db.save_provider(app, &official).unwrap();
        db.add_to_failover_queue(app, "a").unwrap();
        db.set_auto_failover_enabled_sync(app, true).unwrap();

        for result in [
            db.remove_from_failover_queue(app, "a"),
            db.delete_provider(app, "a"),
        ] {
            assert!(matches!(
                result,
                Err(AppError::Localized {
                    key: "failover.queue.last_provider",
                    ..
                })
            ));
        }
        assert!(db
            .get_failover_queue(app)
            .unwrap()
            .iter()
            .any(|p| p.provider_id == "a"));
        db.remove_from_failover_queue(app, "official").unwrap();
        db.add_to_failover_queue(app, "b").unwrap();
        db.delete_provider(app, "a").unwrap();
        assert!(!db.provider_exists("a", app).unwrap());
        db.set_auto_failover_enabled_sync(app, false).unwrap();
        db.remove_from_failover_queue(app, "b").unwrap();
        assert!(db.get_failover_queue(app).unwrap().is_empty());
    }

    #[tokio::test]
    #[serial_test::serial]
    async fn external_queue_edit_updates_live_responses() {
        use crate::proxy::{server::ProxyServer, types::ProxyConfig};
        use axum::{extract::Path, response::IntoResponse, routing::post, Router};
        use std::sync::Arc;

        if crate::config::sqlite_unsupported_in_temp_dir() {
            return;
        }
        let _ = rustls::crypto::ring::default_provider().install_default();
        let home = crate::test_support::TestHome::new();
        let db = Arc::new(Database::init().unwrap());
        let writer = Connection::open(home.path().join(".cc-switch/cc-switch.db")).unwrap();
        let app = AppType::Codex;
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let upstream = Router::new().route(
            "/:card/v1/responses",
            post(|Path(card): Path<String>| async move { card.into_response() }),
        );
        let upstream_task =
            tokio::spawn(async move { axum::serve(listener, upstream).await.unwrap() });
        for (sort, id) in ["a", "b", "c"].into_iter().enumerate() {
            let mut provider = Provider::with_id(
                id.into(),
                id.into(),
                json!({
                    "auth": {"OPENAI_API_KEY": "test-key"},
                    "base_url": format!("{base}/{id}/v1")
                }),
                None,
            );
            provider.in_failover_queue = id != "c";
            provider.sort_index = Some(sort);
            db.save_provider(&app, &provider).unwrap();
        }
        let mut config = db.get_proxy_config_for_app(&app).await.unwrap();
        config.auto_failover_enabled = true;
        db.update_proxy_config_for_app(config).await.unwrap();

        let proxy = ProxyServer::new(
            ProxyConfig {
                listen_port: 0,
                ..Default::default()
            },
            db.clone(),
            None,
        );
        let port = proxy.start().await.unwrap().port;
        let client = reqwest::Client::builder()
            .no_proxy()
            .timeout(std::time::Duration::from_secs(5))
            .build()
            .unwrap();
        let send = || async {
            client
                .post(format!("http://127.0.0.1:{port}/v1/responses"))
                .header("session_id", "same-session")
                .json(&json!({"model":"fixture","input":"ping","stream":false}))
                .send()
                .await
                .unwrap()
                .error_for_status()
                .unwrap()
                .text()
                .await
                .unwrap()
        };
        assert_eq!(send().await, "a");
        writer
            .execute_batch(
                "
            BEGIN;
            UPDATE providers SET in_failover_queue=0 WHERE id='a' AND app_type='codex';
            ROLLBACK;
            INSERT INTO proxy_request_logs
                (request_id, provider_id, app_type, model, latency_ms, status_code, created_at)
                VALUES ('fixture', 'a', 'codex', 'fixture', 1, 200, 0);
        ",
            )
            .unwrap();
        assert_eq!(send().await, "a");
        writer
            .execute_batch(
                "BEGIN;
                 UPDATE providers SET in_failover_queue=0 WHERE id='a' AND app_type='codex';
                 UPDATE providers SET in_failover_queue=1, sort_index=0 WHERE id='c' AND app_type='codex';
                 COMMIT;",
            )
            .unwrap();
        assert_eq!(
            db.get_failover_queue(&app)
                .unwrap()
                .into_iter()
                .map(|entry| entry.provider_id)
                .collect::<Vec<_>>(),
            ["c", "b"]
        );
        assert_eq!(send().await, "c");
        writer
            .execute(
                "UPDATE providers SET settings_config=json_set(settings_config, '$.base_url', ?1)
                 WHERE id='c' AND app_type='codex'",
                [format!("{base}/c-updated/v1")],
            )
            .unwrap();
        assert_eq!(send().await, "c-updated");
        writer
            .execute(
                "UPDATE providers SET sort_index=2 WHERE id='c' AND app_type='codex'",
                [],
            )
            .unwrap();
        assert_eq!(send().await, "b");
        db.remove_from_failover_queue(&app, "b").unwrap();
        assert_eq!(send().await, "c-updated");
        proxy.stop().await.unwrap();
        upstream_task.abort();
    }

    #[test]
    fn provider_loading_preserves_list_and_queue_order_with_app_local_endpoints() {
        let db = Database::memory().unwrap();
        for (id, created_at, queued) in [("b", 1, true), ("a", 2, true), ("outside", 0, false)] {
            let mut provider =
                Provider::with_id(id.to_string(), id.to_string(), json!({"model": id}), None);
            provider.sort_index = Some(1);
            provider.created_at = Some(created_at);
            provider.in_failover_queue = queued;
            db.save_provider(&AppType::Claude, &provider).unwrap();
            db.add_custom_endpoint(&AppType::Claude, id, &format!("https://{id}.example.com"))
                .unwrap();
        }
        let other_app = Provider::with_id("a".into(), "other app".into(), json!({}), None);
        db.save_provider(&AppType::Codex, &other_app).unwrap();
        db.add_custom_endpoint(&AppType::Codex, "a", "https://codex.example.com")
            .unwrap();

        let all = db.get_all_providers(&AppType::Claude).unwrap();
        assert_eq!(
            all.keys().map(String::as_str).collect::<Vec<_>>(),
            ["outside", "b", "a"]
        );
        let queued = db.failover_queue_snapshot(&AppType::Claude).unwrap();
        let queue = db.get_failover_queue(&AppType::Claude).unwrap();
        assert_eq!(
            queued.iter().map(|p| p.id.as_str()).collect::<Vec<_>>(),
            queue
                .iter()
                .map(|p| p.provider_id.as_str())
                .collect::<Vec<_>>()
        );
        assert_eq!(queued[0].id, "a");
        assert_eq!(queued[1].id, "b");
        for provider in queued.iter() {
            let meta = provider.meta.as_ref().unwrap();
            let url = format!("https://{}.example.com", provider.id);
            assert_eq!(meta.custom_endpoints.len(), 1);
            assert_eq!(meta.custom_endpoints[&url].url, url);
            assert!(meta.custom_endpoints[&url].added_at > 0);
            assert_eq!(
                provider.settings_config["model"].as_str(),
                Some(provider.id.as_str())
            );
            assert!(provider.in_failover_queue);
            let listed = &all[&provider.id].meta.as_ref().unwrap().custom_endpoints;
            assert_eq!(listed.len(), 1);
            assert_eq!(listed[&url].url, url);
            assert_eq!(listed[&url].added_at, meta.custom_endpoints[&url].added_at);
        }
    }
}
