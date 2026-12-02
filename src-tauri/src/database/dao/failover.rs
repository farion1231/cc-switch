//! 故障转移队列 DAO
//!
//! 管理代理模式下的故障转移队列（基于 providers 表的 in_failover_queue 字段）

use crate::app_config::AppType;
use crate::database::{lock_conn, Database, RecoverPoisoned};
use crate::error::AppError;
use crate::provider::Provider;
use rusqlite::{params, types::ValueRef, Connection, OpenFlags};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{collections::HashMap, path::Path};

use super::providers::{FAILOVER_PROVIDER_SELECT, PROVIDER_ENDPOINTS_SELECT};

// Use a separate WAL reader so routing never needs the writer mutex to check for commits.
pub(in crate::database) struct FailoverReader {
    conn: Connection,
    queues: HashMap<String, FailoverSnapshot>,
}

struct FailoverSnapshot {
    data_version: i64,
    digest: [u8; 32],
    providers: Vec<Provider>,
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
        Ok(Self {
            conn,
            queues: HashMap::new(),
        })
    }

    fn get(
        &mut self,
        app_type: &AppType,
        pointers: Option<RoutePointers>,
    ) -> Result<(Option<Provider>, Vec<Provider>), AppError> {
        let data_version = self
            .conn
            .prepare_cached("PRAGMA main.data_version")?
            .query_row([], |row| row.get(0))?;
        let key = app_type.as_str();
        let previous = self.queues.get_mut(key);
        if let Some(entry) = previous
            .as_ref()
            .filter(|entry| entry.data_version == data_version && entry.pointers == pointers)
        {
            return Ok((entry.current.clone(), entry.providers.clone()));
        }

        // Read current policy and retry targets from the same SQLite snapshot.
        let tx = self.conn.transaction()?;
        let current = match &pointers {
            Some(pointers) => pointers.read(&tx, app_type)?,
            None => None,
        };
        let mut digest = Sha256::new();
        digest_rows(
            &tx,
            FAILOVER_PROVIDER_SELECT.as_str(),
            [app_type],
            &mut digest,
        )?;
        digest_rows(
            &tx,
            PROVIDER_ENDPOINTS_SELECT,
            params![app_type, true],
            &mut digest,
        )?;
        let digest = digest.finalize().into();
        if let Some(entry) = previous.filter(|entry| entry.digest == digest) {
            tx.commit()?;
            entry.data_version = data_version;
            entry.current = current.clone();
            entry.pointers = pointers;
            return Ok((current, entry.providers.clone()));
        }

        let providers = load_failover_providers(&tx, app_type)?;
        tx.commit()?;
        self.queues.insert(
            key.to_owned(),
            FailoverSnapshot {
                data_version,
                digest,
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

fn digest_rows(
    conn: &Connection,
    query: &str,
    params: impl rusqlite::Params,
    digest: &mut Sha256,
) -> rusqlite::Result<()> {
    let mut stmt = conn.prepare_cached(query)?;
    let columns = stmt.column_count();
    let mut rows = stmt.query(params)?;
    while let Some(row) = rows.next()? {
        digest.update([1]);
        for index in 0..columns {
            match row.get_ref(index)? {
                ValueRef::Null => digest.update([0]),
                ValueRef::Integer(value) => {
                    digest.update([1]);
                    digest.update(value.to_le_bytes());
                }
                ValueRef::Real(value) => {
                    digest.update([2]);
                    digest.update(value.to_le_bytes());
                }
                value @ (ValueRef::Text(bytes) | ValueRef::Blob(bytes)) => {
                    digest.update([if matches!(value, ValueRef::Text(_)) {
                        3
                    } else {
                        4
                    }]);
                    digest.update((bytes.len() as u64).to_le_bytes());
                    digest.update(bytes);
                }
            }
        }
    }
    digest.update([0]);
    Ok(())
}

fn load_failover_providers(
    conn: &Connection,
    app_type: &AppType,
) -> Result<Vec<Provider>, AppError> {
    // 路由不写库：一个成员读不出来就跳过它，用其余成员照常转发。
    Ok(Database::load_providers_on_conn(conn, app_type, true)?
        .into_readable("故障转移队列")
        .into_values()
        .collect())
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

    /// 获取故障转移队列中的供应商（完整 Provider 信息，与队列的排序一致）
    pub fn get_failover_providers(&self, app_type: &AppType) -> Result<Vec<Provider>, AppError> {
        if let Some(reader) = &self.read_cache.failover_reader {
            return lock_conn!(reader)
                .get(app_type, None)
                .map(|(_, queue)| queue);
        }

        self.read_cache.failover.get_or_load(app_type.as_str(), || {
            let conn = lock_conn!(self.conn);
            load_failover_providers(&conn, app_type)
        })
    }

    pub(crate) fn get_failover_route(
        &self,
        app_type: &AppType,
        proxy_id: Option<String>,
        local_id: Option<String>,
    ) -> Result<(Option<Provider>, Vec<Provider>), AppError> {
        let pointers = RoutePointers { proxy_id, local_id };
        if let Some(reader) = &self.read_cache.failover_reader {
            return lock_conn!(reader).get(app_type, Some(pointers));
        }

        let mut conn = lock_conn!(self.conn);
        let tx = conn.transaction()?;
        let current = pointers.read(&tx, app_type)?;
        let queue = load_failover_providers(&tx, app_type)?;
        tx.commit()?;
        Ok((current, queue))
    }

    /// 添加供应商到故障转移队列
    pub fn add_to_failover_queue(
        &self,
        app_type: &AppType,
        provider_id: &str,
    ) -> Result<(), AppError> {
        let conn = lock_conn!(self.conn);

        conn.execute(
            "UPDATE providers SET in_failover_queue = 1 WHERE id = ?1 AND app_type = ?2",
            rusqlite::params![provider_id, app_type],
        )
        .map_err(|e| AppError::Database(e.to_string()))?;

        Ok(())
    }

    /// 从故障转移队列中移除供应商
    pub fn remove_from_failover_queue(
        &self,
        app_type: &AppType,
        provider_id: &str,
    ) -> Result<(), AppError> {
        let conn = lock_conn!(self.conn);

        // 1. 从队列中移除
        conn.execute(
            "UPDATE providers SET in_failover_queue = 0 WHERE id = ?1 AND app_type = ?2",
            rusqlite::params![provider_id, app_type],
        )
        .map_err(|e| AppError::Database(e.to_string()))?;

        // 2. 清除该供应商的健康状态（退出队列后不再需要健康监控）
        conn.execute(
            "DELETE FROM provider_health WHERE provider_id = ?1 AND app_type = ?2",
            rusqlite::params![provider_id, app_type],
        )
        .map_err(|e| AppError::Database(e.to_string()))?;

        log::info!("已从故障转移队列移除供应商 {provider_id} ({app_type}), 并清除其健康状态");

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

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
        let cached_providers = || {
            let reader = db
                .read_cache
                .failover_reader
                .as_ref()
                .unwrap()
                .lock()
                .unwrap();
            let entry = &reader.queues["codex"];
            (entry.data_version, entry.providers.as_ptr() as usize)
        };
        let (initial_version, initial_providers) = cached_providers();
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
        let (updated_version, updated_providers) = cached_providers();
        assert_ne!(updated_version, initial_version);
        assert_eq!(updated_providers, initial_providers);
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
        let queued = db.get_failover_providers(&AppType::Claude).unwrap();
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
        for provider in &queued {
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
