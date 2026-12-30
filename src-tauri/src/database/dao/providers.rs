use super::{Rows, UnreadableEntry};
use crate::app_config::AppType;
use crate::database::{lock_conn, Database};
use crate::error::AppError;
use crate::provider::{Provider, ProviderMeta};
use indexmap::IndexMap;
use rusqlite::{params, OptionalExtension};
use std::{collections::HashSet, sync::LazyLock};

#[cfg(test)]
#[path = "providers_tests.rs"]
mod tests;

type OmoProviderRow = (
    String,
    String,
    String,
    Option<String>,
    Option<i64>,
    Option<usize>,
    Option<String>,
    String,
);

/// Validate the previous row while holding the same connection/transaction as the write.
fn validate_credential_write(
    conn: &rusqlite::Connection,
    app: &AppType,
    previous_id: &str,
    next: &Provider,
) -> Result<(), AppError> {
    let stored: Option<(String, String, Option<String>)> = conn
        .query_row(
            "SELECT settings_config, meta, category FROM providers WHERE id = ?1 AND app_type = ?2",
            params![previous_id, app],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()
        .map_err(|e| AppError::Database(e.to_string()))?;
    if let Some((settings, meta, category)) = stored {
        let meta: ProviderMeta = serde_json::from_str(&meta)
            .map_err(|_| AppError::Config("Cannot read provider metadata".into()))?;
        if meta.credential_edit_protected == Some(true) {
            let settings = serde_json::from_str(&settings)
                .map_err(|_| AppError::Config("Cannot read protected provider settings".into()))?;
            let mut previous = Provider::with_id(previous_id.into(), String::new(), settings, None);
            previous.meta = Some(meta);
            previous.category = category;
            if let Some(meta) = &next.meta {
                for endpoint in meta.custom_endpoints.values() {
                    let exists: bool = conn.query_row(
                        "SELECT EXISTS(SELECT 1 FROM provider_endpoints WHERE provider_id = ?1 AND app_type = ?2 AND url = ?3)",
                        params![previous_id, app, endpoint.url], |row| row.get(0),
                    ).map_err(|e| AppError::Database(e.to_string()))?;
                    if !exists {
                        return Err(crate::credential_edit_guard::conflict());
                    }
                }
            }
            return crate::credential_edit_guard::validate_update(app, &previous, next);
        }
        if crate::credential_edit_guard::is_protected(next) {
            return Err(crate::credential_edit_guard::conflict());
        }
    }
    if crate::credential_edit_guard::is_protected(next) {
        crate::credential_edit_guard::validate_supported(app, next)?;
    }
    Ok(())
}

fn reject_protected_endpoint_edit(
    conn: &rusqlite::Connection,
    app: &AppType,
    id: &str,
) -> Result<(), AppError> {
    let meta: Option<String> = conn
        .query_row(
            "SELECT meta FROM providers WHERE id = ?1 AND app_type = ?2",
            params![id, app],
            |row| row.get(0),
        )
        .optional()
        .map_err(|e| AppError::Database(e.to_string()))?;
    if meta
        .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok())
        .is_some_and(|value| {
            value
                .get("credentialEditProtected")
                .and_then(serde_json::Value::as_bool)
                == Some(true)
        })
    {
        return Err(crate::credential_edit_guard::conflict());
    }
    Ok(())
}

const PROVIDER_SELECT: &str = "SELECT id, name, settings_config, website_url, category, created_at, sort_index, notes, icon, icon_color, meta, in_failover_queue FROM providers";

/// 按 [`PROVIDER_SELECT`] 的列序（`id, name, settings_config, website_url, category, created_at, sort_index, notes, icon,
/// icon_color, meta, in_failover_queue`）读一行供应商。
fn row_to_provider(row: &rusqlite::Row<'_>) -> rusqlite::Result<Provider> {
    let id: String = row.get(0)?;
    let entry = format!("供应商 {id}");
    Ok(Provider {
        settings_config: super::json_column(row, 2, &entry)?,
        meta: Some(super::json_column::<ProviderMeta>(row, 10, &entry)?),
        id,
        name: row.get(1)?,
        website_url: row.get(3)?,
        category: row.get(4)?,
        created_at: row.get(5)?,
        sort_index: row.get(6)?,
        notes: row.get(7)?,
        icon: row.get(8)?,
        icon_color: row.get(9)?,
        in_failover_queue: row.get(11)?,
    })
}

impl Database {
    /// Detach non-official Codex providers bound to deleted local accounts, atomically.
    /// Logout keeps official cards bound. Explicit removal deletes them separately.
    /// Only this device's account IDs are passed in: provider rows sync across
    /// devices, and a row bound to another device's account must stay bound.
    /// Keep raw JSON so unrelated and future metadata survives the update.
    pub(crate) fn unbind_codex_managed_accounts(
        &self,
        account_ids: &[String],
    ) -> Result<Vec<String>, AppError> {
        if account_ids.is_empty() {
            return Ok(Vec::new());
        }
        let mut conn = lock_conn!(self.conn);
        let tx = conn
            .transaction()
            .map_err(|e| AppError::Database(e.to_string()))?;
        let rows = {
            let mut stmt = tx
                .prepare(
                    "SELECT id, meta, settings_config, category,
                        trim(json_extract(meta, '$.authBinding.accountId')) FROM providers
                 WHERE app_type = 'codex'
                   AND json_extract(meta, '$.authBinding.source') = 'managed_account'
                   AND json_extract(meta, '$.authBinding.authProvider') = 'codex_oauth'
                 ORDER BY id",
                )
                .map_err(|e| AppError::Database(e.to_string()))?;
            let rows = stmt
                .query_map([], |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                        row.get::<_, Option<String>>(3)?,
                        row.get::<_, Option<String>>(4)?,
                    ))
                })
                .map_err(|e| AppError::Database(e.to_string()))?;
            rows.collect::<Result<Vec<_>, _>>()
                .map_err(|e| AppError::Database(e.to_string()))?
        };
        let mut affected = Vec::new();
        for (id, meta_text, settings_text, category, bound) in rows {
            if !bound.is_some_and(|bound| account_ids.iter().any(|id| id.trim() == bound)) {
                continue;
            }
            let parse_error = |error: serde_json::Error| {
                AppError::Database(format!("供应商 {id} 配置无效: {error}"))
            };
            let mut meta: serde_json::Value =
                serde_json::from_str(&meta_text).map_err(parse_error)?;
            let mut settings: serde_json::Value =
                serde_json::from_str(&settings_text).map_err(parse_error)?;
            let mut provider = Provider::with_id(id.clone(), String::new(), settings.clone(), None);
            provider.category = category;
            provider.meta = Some(serde_json::from_value(meta.clone()).map_err(parse_error)?);
            // Official account cards are never converted to unbound cards.
            // Otherwise they would become native-login cards and appear on every device.
            if crate::services::provider::codex_direct::is_official(&provider) {
                continue;
            }
            meta.as_object_mut()
                .ok_or_else(|| AppError::Config(format!("供应商 {id} 的 meta 必须是对象")))?
                .remove("authBinding");
            settings
                .as_object_mut()
                .ok_or_else(|| {
                    AppError::Config(format!("供应商 {id} 的 settings_config 必须是对象"))
                })?
                .insert("auth".to_string(), serde_json::json!({}));
            tx.execute(
                "UPDATE providers SET meta = ?1, settings_config = ?2, category = ?3
                 WHERE app_type = 'codex' AND id = ?4",
                params![
                    meta.to_string(),
                    settings.to_string(),
                    provider.category,
                    id
                ],
            )
            .map_err(|e| AppError::Database(e.to_string()))?;
            affected.push(id);
        }
        tx.commit().map_err(|e| AppError::Database(e.to_string()))?;
        Ok(affected)
    }

    /// 一行读不出来就整体报错（见 [`super::Rows::into_strict`]）。只展示、不写的地方用
    /// [`Self::get_provider_rows`]。
    pub fn get_all_providers(
        &self,
        app_type: &AppType,
    ) -> Result<IndexMap<String, Provider>, AppError> {
        self.load_providers(app_type, false)?.into_strict()
    }

    /// 能读的供应商照常返回，读不出来的单独列出，不让一行坏数据拖垮整个列表。
    pub fn get_provider_rows(&self, app_type: &AppType) -> Result<Rows<Provider>, AppError> {
        self.load_providers(app_type, false)
    }

    /// 这一行在库里、但存的 JSON 读不出来。
    pub fn get_unreadable_provider(
        &self,
        app_type: &AppType,
        id: &str,
    ) -> Result<Option<UnreadableEntry>, AppError> {
        Ok(self.read_provider(app_type, id)?.and_then(Result::err))
    }

    /// 按 id 读一行，读不出来时放在内层的 `Err` 里：调用方可以把它当成跳过的一项，
    /// 不必让整个操作失败。
    pub fn read_provider(
        &self,
        app_type: &AppType,
        id: &str,
    ) -> Result<Option<Result<Provider, UnreadableEntry>>, AppError> {
        let conn = lock_conn!(self.conn);
        conn.query_row(
            &format!("{PROVIDER_SELECT} WHERE id = ?1 AND app_type = ?2"),
            params![id, app_type],
            |row| super::read_row(row, row_to_provider),
        )
        .optional()
        .map_err(|e| AppError::Database(e.to_string()))
    }

    /// 库里有没有这一行，不解析它存的 JSON：只问「在不在」的地方（指针校验、种子、
    /// 起名查重）不该因为这一行读不出来就失败。
    pub fn provider_exists(&self, id: &str, app_type: &AppType) -> Result<bool, AppError> {
        self.read_cache
            .provider_exists
            .get_or_load(&format!("{app_type}:{id}"), || {
                self.provider_exists_uncached(id, app_type)
            })
    }

    fn provider_exists_uncached(&self, id: &str, app_type: &AppType) -> Result<bool, AppError> {
        let conn = lock_conn!(self.conn);
        conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM providers WHERE id = ?1 AND app_type = ?2)",
            params![id, app_type],
            |row| row.get(0),
        )
        .map_err(|e| AppError::Database(e.to_string()))
    }

    pub(super) fn routing_current_on_conn(
        conn: &rusqlite::Connection,
        app_type: &AppType,
        proxy_id: Option<&str>,
        local_id: Option<&str>,
    ) -> Result<Option<Provider>, AppError> {
        // Match mode::current's pointer precedence within the routing snapshot.
        static QUERY: LazyLock<String> = LazyLock::new(|| {
            format!(
                "{PROVIDER_SELECT}
                 WHERE app_type = ?1 AND id = COALESCE(
                     (SELECT id FROM providers WHERE app_type = ?1 AND id = ?2),
                     (SELECT id FROM providers WHERE app_type = ?1 AND id = ?3),
                     (SELECT id FROM providers WHERE app_type = ?1 AND is_current = 1 LIMIT 1)
                 )"
            )
        });
        let current = conn
            .prepare_cached(&QUERY)?
            .query_row(params![app_type, proxy_id, local_id], |row| {
                super::read_row(row, row_to_provider)
            })
            .optional()?;
        match current {
            Some(Ok(provider)) => Ok(Some(provider)),
            Some(Err(entry)) => {
                log::warn!(
                    "故障转移: 跳过读不出来的当前供应商 {}: {}",
                    entry.id,
                    entry.error
                );
                Ok(None)
            }
            None => Ok(None),
        }
    }

    /// 路由只加载故障转移队列；端点一次批量读取，避免每张卡再查一次。
    pub(super) fn load_providers(
        &self,
        app_type: &AppType,
        failover_only: bool,
    ) -> Result<Rows<Provider>, AppError> {
        let conn = lock_conn!(self.conn);
        Self::load_providers_on_conn(&conn, app_type, failover_only)
    }

    pub(super) fn load_providers_on_conn(
        conn: &rusqlite::Connection,
        app_type: &AppType,
        failover_only: bool,
    ) -> Result<Rows<Provider>, AppError> {
        let query = if failover_only {
            format!(
                "{PROVIDER_SELECT} WHERE app_type = ?1 AND in_failover_queue = 1
                 ORDER BY COALESCE(sort_index, 999999), id ASC"
            )
        } else {
            format!(
                "{PROVIDER_SELECT} WHERE app_type = ?1
                 ORDER BY COALESCE(sort_index, 999999), created_at ASC, id ASC"
            )
        };
        let mut stmt = conn
            .prepare_cached(&query)
            .map_err(|e| AppError::Database(e.to_string()))?;

        let provider_iter = stmt
            .query_map(params![app_type], |row| {
                super::read_row(row, row_to_provider)
            })
            .map_err(|e| AppError::Database(e.to_string()))?;

        let mut providers = IndexMap::new();
        let mut unreadable = Vec::new();
        for provider_res in provider_iter {
            let mut provider = match provider_res.map_err(|e| AppError::Database(e.to_string()))? {
                Ok(provider) => provider,
                Err(entry) => {
                    unreadable.push(entry);
                    continue;
                }
            };
            if let Some(meta) = &mut provider.meta {
                // The endpoint table is authoritative, including when it is empty.
                meta.custom_endpoints.clear();
            }
            providers.insert(provider.id.clone(), provider);
        }

        if providers.is_empty() {
            return Ok(Rows {
                readable: providers,
                unreadable,
            });
        }

        let mut stmt_endpoints = conn
            .prepare_cached(
                "SELECT e.provider_id, e.url, e.added_at
             FROM provider_endpoints e
             INNER JOIN providers p ON p.id = e.provider_id AND p.app_type = e.app_type
             WHERE e.app_type = ?1 AND (?2 = 0 OR p.in_failover_queue = 1)
             ORDER BY e.added_at ASC, e.url ASC",
            )
            .map_err(|e| AppError::Database(e.to_string()))?;
        let endpoints = stmt_endpoints
            .query_map(params![app_type, failover_only], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, Option<i64>>(2)?,
                ))
            })
            .map_err(|e| AppError::Database(e.to_string()))?;

        for endpoint in endpoints {
            let (provider_id, url, added_at) =
                endpoint.map_err(|e| AppError::Database(e.to_string()))?;
            if let Some(meta) = providers
                .get_mut(&provider_id)
                .and_then(|provider| provider.meta.as_mut())
            {
                meta.custom_endpoints.insert(
                    url.clone(),
                    crate::settings::CustomEndpoint {
                        url,
                        added_at: added_at.unwrap_or(0),
                        last_used: None,
                    },
                );
            }
        }

        Ok(Rows {
            readable: providers,
            unreadable,
        })
    }

    pub fn get_current_provider(&self, app_type: &AppType) -> Result<Option<String>, AppError> {
        self.read_cache
            .current_provider
            .get_or_load(app_type.as_str(), || {
                self.get_current_provider_uncached(app_type)
            })
    }

    fn get_current_provider_uncached(
        &self,
        app_type: &AppType,
    ) -> Result<Option<String>, AppError> {
        let conn = lock_conn!(self.conn);
        let mut stmt = conn
            .prepare("SELECT id FROM providers WHERE app_type = ?1 AND is_current = 1 LIMIT 1")
            .map_err(|e| AppError::Database(e.to_string()))?;

        let mut rows = stmt
            .query(params![app_type])
            .map_err(|e| AppError::Database(e.to_string()))?;

        if let Some(row) = rows.next().map_err(|e| AppError::Database(e.to_string()))? {
            Ok(Some(
                row.get(0).map_err(|e| AppError::Database(e.to_string()))?,
            ))
        } else {
            Ok(None)
        }
    }

    pub fn get_provider_by_id(
        &self,
        id: &str,
        app_type: &AppType,
    ) -> Result<Option<Provider>, AppError> {
        self.read_cache
            .providers
            .get_or_load(&format!("{app_type}:{id}"), || {
                self.get_provider_by_id_uncached(id, app_type)
            })
    }

    fn get_provider_by_id_uncached(
        &self,
        id: &str,
        app_type: &AppType,
    ) -> Result<Option<Provider>, AppError> {
        let conn = lock_conn!(self.conn);
        let result = conn.query_row(
            &format!("{PROVIDER_SELECT} WHERE id = ?1 AND app_type = ?2"),
            params![id, app_type],
            row_to_provider,
        );

        match result {
            Ok(provider) => Ok(Some(provider)),
            Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
            Err(e) => Err(AppError::Database(e.to_string())),
        }
    }

    /// 只改排序：一个事务里按 id 更新 `sort_index`，不存在的行跳过。不经整行快照保存，
    /// 和删除、编辑并发时既不会复活删掉的行，也不会盖掉别处刚存的字段。
    pub fn update_provider_sort_indexes(
        &self,
        app_type: &AppType,
        updates: &[(String, usize)],
    ) -> Result<(), AppError> {
        let mut conn = lock_conn!(self.conn);
        let tx = conn
            .transaction()
            .map_err(|e| AppError::Database(e.to_string()))?;
        for (id, sort_index) in updates {
            tx.execute(
                "UPDATE providers SET sort_index = ?1 WHERE id = ?2 AND app_type = ?3",
                params![sort_index, id, app_type],
            )
            .map_err(|e| AppError::Database(e.to_string()))?;
        }
        tx.commit().map_err(|e| AppError::Database(e.to_string()))
    }

    pub fn save_provider(&self, app_type: &AppType, provider: &Provider) -> Result<(), AppError> {
        let mut conn = lock_conn!(self.conn);
        let tx = conn
            .transaction()
            .map_err(|e| AppError::Database(e.to_string()))?;

        validate_credential_write(&tx, app_type, &provider.id, provider)?;
        let mut meta_clone = provider.meta.clone().unwrap_or_default();
        let endpoints = std::mem::take(&mut meta_clone.custom_endpoints);
        let mut meta_json = serde_json::to_string(&meta_clone)
            .map_err(|e| AppError::Database(format!("Failed to serialize meta: {e}")))?;

        let existing: Option<(bool, bool, String)> = tx
            .query_row(
                "SELECT is_current, in_failover_queue, meta FROM providers WHERE id = ?1 AND app_type = ?2",
                params![provider.id, app_type],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .ok();

        let is_update = existing.is_some();
        let (is_current, in_failover_queue) = match existing {
            Some((current, queued, stored_meta)) => {
                // Metadata contains HashMaps (headers/model routes), whose key
                // order can change after every read. Keep equivalent stored JSON
                // so the no-op UPDATE predicate does not emit a spurious change.
                // Only parse on a byte mismatch; normal refreshes stay cheap.
                if meta_json != stored_meta
                    && matches!(
                        (
                            serde_json::from_str::<serde_json::Value>(&meta_json),
                            serde_json::from_str::<serde_json::Value>(&stored_meta),
                        ),
                        (Ok(new), Ok(old)) if new == old
                    )
                {
                    meta_json = stored_meta;
                }
                (current, queued)
            }
            None => (false, provider.in_failover_queue),
        };

        if is_update {
            // Native-provider list refreshes also pass through this method. An
            // unchanged row must not dirty the database or enqueue cloud sync.
            tx.execute(
                "UPDATE providers SET
                    name = ?1,
                    settings_config = ?2,
                    website_url = ?3,
                    category = ?4,
                    created_at = ?5,
                    sort_index = ?6,
                    notes = ?7,
                    icon = ?8,
                    icon_color = ?9,
                    meta = ?10,
                    is_current = ?11,
                    in_failover_queue = ?12
                WHERE id = ?13 AND app_type = ?14
                  AND (name IS NOT ?1 OR settings_config IS NOT ?2
                       OR website_url IS NOT ?3 OR category IS NOT ?4
                       OR created_at IS NOT ?5 OR sort_index IS NOT ?6
                       OR notes IS NOT ?7 OR icon IS NOT ?8 OR icon_color IS NOT ?9
                       OR meta IS NOT ?10 OR is_current IS NOT ?11
                       OR in_failover_queue IS NOT ?12)",
                params![
                    provider.name,
                    serde_json::to_string(&provider.settings_config).map_err(|e| {
                        AppError::Database(format!("Failed to serialize settings_config: {e}"))
                    })?,
                    provider.website_url,
                    provider.category,
                    provider.created_at,
                    provider.sort_index,
                    provider.notes,
                    provider.icon,
                    provider.icon_color,
                    meta_json,
                    is_current,
                    in_failover_queue,
                    provider.id,
                    app_type,
                ],
            )
            .map_err(|e| AppError::Database(e.to_string()))?;
        } else {
            tx.execute(
                "INSERT INTO providers (
                    id, app_type, name, settings_config, website_url, category,
                    created_at, sort_index, notes, icon, icon_color, meta, is_current, in_failover_queue
                ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)",
                params![
                    provider.id,
                    app_type,
                    provider.name,
                    serde_json::to_string(&provider.settings_config)
                        .map_err(|e| AppError::Database(format!("Failed to serialize settings_config: {e}")))?,
                    provider.website_url,
                    provider.category,
                    provider.created_at,
                    provider.sort_index,
                    provider.notes,
                    provider.icon,
                    provider.icon_color,
                    meta_json,
                    is_current,
                    in_failover_queue,
                ],
            )
            .map_err(|e| AppError::Database(e.to_string()))?;

            for (url, endpoint) in endpoints {
                tx.execute(
                    "INSERT INTO provider_endpoints (provider_id, app_type, url, added_at)
                     VALUES (?1, ?2, ?3, ?4)",
                    params![provider.id, app_type, url, endpoint.added_at],
                )
                .map_err(|e| AppError::Database(e.to_string()))?;
            }
        }

        tx.commit().map_err(|e| AppError::Database(e.to_string()))?;
        Ok(())
    }

    /// Delete all cards for one removed account in a single statement, including their endpoints.
    pub(crate) fn delete_provider_rows(
        &self,
        app_type: &AppType,
        ids: &[String],
    ) -> Result<(), AppError> {
        if !ids.is_empty() {
            let ids =
                serde_json::to_string(ids).map_err(|source| AppError::JsonSerialize { source })?;
            lock_conn!(self.conn).execute(
                "DELETE FROM providers WHERE app_type = ?1 AND id IN (SELECT value FROM json_each(?2))",
                params![app_type, ids],
            )?;
        }
        Ok(())
    }

    /// Replace a provider's catalog key and all database-owned references atomically.
    pub fn replace_provider_id(
        &self,
        app_type: &AppType,
        original_id: &str,
        provider: &Provider,
    ) -> Result<(), AppError> {
        let mut conn = lock_conn!(self.conn);
        let tx = conn
            .transaction()
            .map_err(|e| AppError::Database(e.to_string()))?;
        let (is_current, in_failover_queue): (bool, bool) = tx
            .query_row(
                "SELECT is_current, in_failover_queue FROM providers WHERE id = ?1 AND app_type = ?2",
                params![original_id, app_type],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .map_err(|e| AppError::Database(e.to_string()))?;

        validate_credential_write(&tx, app_type, original_id, provider)?;
        let mut meta = provider.meta.clone().unwrap_or_default();
        // Custom endpoints are stored in their own table and copied below.
        meta.custom_endpoints.clear();
        tx.execute(
            "INSERT INTO providers (
                id, app_type, name, settings_config, website_url, category,
                created_at, sort_index, notes, icon, icon_color, meta, is_current, in_failover_queue
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)",
            params![
                provider.id,
                app_type,
                provider.name,
                serde_json::to_string(&provider.settings_config).map_err(
                    |e| AppError::Database(format!("Failed to serialize settings_config: {e}"))
                )?,
                provider.website_url,
                provider.category,
                provider.created_at,
                provider.sort_index,
                provider.notes,
                provider.icon,
                provider.icon_color,
                serde_json::to_string(&meta)
                    .map_err(|e| AppError::Database(format!("Failed to serialize meta: {e}")))?,
                is_current,
                in_failover_queue,
            ],
        )
        .map_err(|e| AppError::Database(e.to_string()))?;
        tx.execute(
            "UPDATE provider_endpoints SET provider_id = ?1 WHERE provider_id = ?2 AND app_type = ?3",
            params![provider.id, original_id, app_type],
        )
        .map_err(|e| AppError::Database(e.to_string()))?;
        tx.execute(
            "UPDATE provider_health SET provider_id = ?1 WHERE provider_id = ?2 AND app_type = ?3",
            params![provider.id, original_id, app_type],
        )
        .map_err(|e| AppError::Database(e.to_string()))?;
        tx.execute(
            "DELETE FROM providers WHERE id = ?1 AND app_type = ?2",
            params![original_id, app_type],
        )
        .map_err(|e| AppError::Database(e.to_string()))?;
        tx.commit().map_err(|e| AppError::Database(e.to_string()))
    }

    pub fn delete_provider(&self, app_type: &AppType, id: &str) -> Result<(), AppError> {
        let conn = lock_conn!(self.conn);
        conn.execute(
            "DELETE FROM providers WHERE id = ?1 AND app_type = ?2",
            params![id, app_type],
        )
        .map_err(|e| AppError::Database(e.to_string()))?;
        Ok(())
    }

    pub fn set_current_provider(&self, app_type: &AppType, id: &str) -> Result<(), AppError> {
        let mut conn = lock_conn!(self.conn);
        let tx = conn
            .transaction()
            .map_err(|e| AppError::Database(e.to_string()))?;

        tx.execute(
            "UPDATE providers SET is_current = 0 WHERE app_type = ?1",
            params![app_type],
        )
        .map_err(|e| AppError::Database(e.to_string()))?;

        tx.execute(
            "UPDATE providers SET is_current = 1 WHERE id = ?1 AND app_type = ?2",
            params![id, app_type],
        )
        .map_err(|e| AppError::Database(e.to_string()))?;

        tx.commit().map_err(|e| AppError::Database(e.to_string()))?;
        Ok(())
    }

    /// Explicit local user action; never called by a generic save or a remote callback.
    /// Only change this metadata field, leaving credentials, live files and unknown metadata intact.
    pub(crate) fn remove_provider_credential_protection(
        &self,
        app: &AppType,
        id: &str,
    ) -> Result<(), AppError> {
        let conn = lock_conn!(self.conn);
        let text: String = conn
            .query_row(
                "SELECT meta FROM providers WHERE id = ?1 AND app_type = ?2",
                params![id, app],
                |row| row.get(0),
            )
            .map_err(|_| AppError::Config("Provider not found".into()))?;
        let mut meta: serde_json::Value = serde_json::from_str(&text)
            .map_err(|_| AppError::Config("Cannot read provider metadata".into()))?;
        let object = meta
            .as_object_mut()
            .ok_or_else(|| AppError::Config("Cannot read provider metadata".into()))?;
        object.remove("credentialEditProtected");
        conn.execute(
            "UPDATE providers SET meta = ?1 WHERE id = ?2 AND app_type = ?3",
            params![meta.to_string(), id, app],
        )
        .map_err(|e| AppError::Database(e.to_string()))?;
        Ok(())
    }

    pub fn update_provider_settings_config(
        &self,
        app_type: &AppType,
        provider_id: &str,
        settings_config: &serde_json::Value,
    ) -> Result<(), AppError> {
        let conn = lock_conn!(self.conn);
        let meta: Option<(String, Option<String>)> = conn
            .query_row(
                "SELECT meta, category FROM providers WHERE id = ?1 AND app_type = ?2",
                params![provider_id, app_type],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()
            .map_err(|e| AppError::Database(e.to_string()))?;
        if let Some((meta, category)) = meta.filter(|(text, _)| {
            serde_json::from_str::<serde_json::Value>(text)
                .ok()
                .is_some_and(|value| {
                    value
                        .get("credentialEditProtected")
                        .and_then(serde_json::Value::as_bool)
                        == Some(true)
                })
        }) {
            let mut next = Provider::with_id(
                provider_id.into(),
                String::new(),
                settings_config.clone(),
                None,
            );
            next.meta = Some(
                serde_json::from_str(&meta)
                    .map_err(|_| AppError::Config("Cannot read provider metadata".into()))?,
            );
            next.category = category;
            validate_credential_write(&conn, app_type, provider_id, &next)?;
        }
        conn.execute(
            "UPDATE providers SET settings_config = ?1 WHERE id = ?2 AND app_type = ?3",
            params![
                serde_json::to_string(settings_config).map_err(|e| AppError::Database(format!(
                    "Failed to serialize settings_config: {e}"
                )))?,
                provider_id,
                app_type
            ],
        )
        .map_err(|e| AppError::Database(e.to_string()))?;
        Ok(())
    }

    pub fn add_custom_endpoint(
        &self,
        app_type: &AppType,
        provider_id: &str,
        url: &str,
    ) -> Result<(), AppError> {
        let conn = lock_conn!(self.conn);
        reject_protected_endpoint_edit(&conn, app_type, provider_id)?;
        let added_at = chrono::Utc::now().timestamp_millis();
        conn.execute(
            "INSERT INTO provider_endpoints (provider_id, app_type, url, added_at) VALUES (?1, ?2, ?3, ?4)",
            params![provider_id, app_type, url, added_at],
        ).map_err(|e| AppError::Database(e.to_string()))?;
        Ok(())
    }

    pub fn remove_custom_endpoint(
        &self,
        app_type: &AppType,
        provider_id: &str,
        url: &str,
    ) -> Result<(), AppError> {
        let conn = lock_conn!(self.conn);
        reject_protected_endpoint_edit(&conn, app_type, provider_id)?;
        conn.execute(
            "DELETE FROM provider_endpoints WHERE provider_id = ?1 AND app_type = ?2 AND url = ?3",
            params![provider_id, app_type, url],
        )
        .map_err(|e| AppError::Database(e.to_string()))?;
        Ok(())
    }

    pub fn set_omo_provider_current(
        &self,
        app_type: &AppType,
        provider_id: &str,
        category: &str,
    ) -> Result<(), AppError> {
        let mut conn = lock_conn!(self.conn);
        let tx = conn
            .transaction()
            .map_err(|e| AppError::Database(e.to_string()))?;
        tx.execute(
            "UPDATE providers SET is_current = 0 WHERE app_type = ?1 AND category = ?2",
            params![app_type, category],
        )
        .map_err(|e| AppError::Database(e.to_string()))?;
        // OMO ↔ OMO Slim mutually exclusive: deactivate the opposite category
        let opposite = match category {
            "omo" => Some("omo-slim"),
            "omo-slim" => Some("omo"),
            _ => None,
        };
        if let Some(opp) = opposite {
            tx.execute(
                "UPDATE providers SET is_current = 0 WHERE app_type = ?1 AND category = ?2",
                params![app_type, opp],
            )
            .map_err(|e| AppError::Database(e.to_string()))?;
        }
        let updated = tx
            .execute(
                "UPDATE providers SET is_current = 1 WHERE id = ?1 AND app_type = ?2 AND category = ?3",
                params![provider_id, app_type, category],
            )
            .map_err(|e| AppError::Database(e.to_string()))?;
        if updated != 1 {
            return Err(AppError::Database(format!(
                "Failed to set {category} provider current: provider '{provider_id}' not found in app '{app_type}'"
            )));
        }
        tx.commit().map_err(|e| AppError::Database(e.to_string()))?;
        Ok(())
    }

    pub fn is_omo_provider_current(
        &self,
        app_type: &AppType,
        provider_id: &str,
        category: &str,
    ) -> Result<bool, AppError> {
        let conn = lock_conn!(self.conn);
        match conn.query_row(
            "SELECT is_current FROM providers
             WHERE id = ?1 AND app_type = ?2 AND category = ?3",
            params![provider_id, app_type, category],
            |row| row.get(0),
        ) {
            Ok(is_current) => Ok(is_current),
            Err(rusqlite::Error::QueryReturnedNoRows) => Ok(false),
            Err(e) => Err(AppError::Database(e.to_string())),
        }
    }

    pub fn clear_omo_provider_current(
        &self,
        app_type: &AppType,
        provider_id: &str,
        category: &str,
    ) -> Result<(), AppError> {
        let conn = lock_conn!(self.conn);
        conn.execute(
            "UPDATE providers SET is_current = 0
             WHERE id = ?1 AND app_type = ?2 AND category = ?3",
            params![provider_id, app_type, category],
        )
        .map_err(|e| AppError::Database(e.to_string()))?;
        Ok(())
    }

    /// 这一类（`omo` / `omo-slim`）全部取消启用。只改 `is_current`，不读各行存的 JSON。
    pub fn clear_omo_category_current(
        &self,
        app_type: &AppType,
        category: &str,
    ) -> Result<(), AppError> {
        let conn = lock_conn!(self.conn);
        conn.execute(
            "UPDATE providers SET is_current = 0 WHERE app_type = ?1 AND category = ?2",
            params![app_type, category],
        )
        .map_err(|e| AppError::Database(e.to_string()))?;
        Ok(())
    }

    /// 这一类（`omo` / `omo-slim`）当前项的 id。只读 id，不解析各行存的 JSON。
    pub fn get_current_omo_provider_id(
        &self,
        app_type: &AppType,
        category: &str,
    ) -> Result<Option<String>, AppError> {
        let conn = lock_conn!(self.conn);
        match conn.query_row(
            "SELECT id FROM providers
             WHERE app_type = ?1 AND category = ?2 AND is_current = 1
             LIMIT 1",
            params![app_type, category],
            |row| row.get(0),
        ) {
            Ok(id) => Ok(Some(id)),
            Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
            Err(e) => Err(AppError::Database(e.to_string())),
        }
    }

    pub fn get_current_omo_provider(
        &self,
        app_type: &AppType,
        category: &str,
    ) -> Result<Option<Provider>, AppError> {
        let conn = lock_conn!(self.conn);
        let row_data: Result<OmoProviderRow, rusqlite::Error> = conn.query_row(
            "SELECT id, name, settings_config, category, created_at, sort_index, notes, meta
             FROM providers
             WHERE app_type = ?1 AND category = ?2 AND is_current = 1
             LIMIT 1",
            params![app_type, category],
            |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                    row.get(5)?,
                    row.get(6)?,
                    row.get(7)?,
                ))
            },
        );

        let (id, name, settings_config_str, _row_category, created_at, sort_index, notes, meta_str) =
            match row_data {
                Ok(v) => v,
                Err(rusqlite::Error::QueryReturnedNoRows) => return Ok(None),
                Err(e) => return Err(AppError::Database(e.to_string())),
            };

        let settings_config = serde_json::from_str(&settings_config_str).map_err(|e| {
            AppError::Database(format!(
                "Failed to parse {category} provider settings_config (provider_id={id}): {e}"
            ))
        })?;
        let meta: crate::provider::ProviderMeta = if meta_str.trim().is_empty() {
            crate::provider::ProviderMeta::default()
        } else {
            serde_json::from_str(&meta_str).map_err(|e| {
                AppError::Database(format!(
                    "Failed to parse {category} provider meta (provider_id={id}): {e}"
                ))
            })?
        };

        Ok(Some(Provider {
            id,
            name,
            settings_config,
            website_url: None,
            category: Some(category.to_string()),
            created_at,
            sort_index,
            notes,
            meta: Some(meta),
            icon: None,
            icon_color: None,
            in_failover_queue: false,
        }))
    }

    /// 判断 providers 表是否为空（全 app_type 一起算）。
    ///
    /// 用于区分"全新安装"和"升级用户"：在启动流程 import/seed 之前调用。
    /// 使用 `EXISTS` 短路查询，比 `COUNT(*)` 在将来表变大时更高效。
    pub fn is_providers_empty(&self) -> Result<bool, AppError> {
        let conn = lock_conn!(self.conn);
        let exists: bool = conn
            .query_row("SELECT EXISTS(SELECT 1 FROM providers)", [], |row| {
                row.get(0)
            })
            .map_err(|e| AppError::Database(e.to_string()))?;
        Ok(!exists)
    }

    /// 仅获取指定 app 下所有 provider 的 id 集合。
    ///
    /// 比 `get_all_providers` 轻量得多：只读 id 列、无 endpoint 子查询。
    /// 用于只需要做存在性检查的场景（如 additive 模式的 live 同步去重）。
    pub fn get_provider_ids(&self, app_type: &AppType) -> Result<HashSet<String>, AppError> {
        let conn = lock_conn!(self.conn);
        let mut stmt = conn
            .prepare("SELECT id FROM providers WHERE app_type = ?1")
            .map_err(|e| AppError::Database(e.to_string()))?;
        let rows = stmt
            .query_map(params![app_type], |row| row.get::<_, String>(0))
            .map_err(|e| AppError::Database(e.to_string()))?;
        let mut ids = HashSet::new();
        for row in rows {
            ids.insert(row.map_err(|e| AppError::Database(e.to_string()))?);
        }
        Ok(ids)
    }

    /// 判断指定 app 下是否已存在任意 provider。
    ///
    /// 启动阶段的 live import 需要使用这个更严格的判断：
    /// 只要该 app 已经有任何 provider（包括官方 seed），就不应再自动导入 `default`。
    pub fn has_any_provider_for_app(&self, app_type: &AppType) -> Result<bool, AppError> {
        let conn = lock_conn!(self.conn);
        let exists: bool = conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM providers WHERE app_type = ?1)",
                params![app_type],
                |row| row.get(0),
            )
            .map_err(|e| AppError::Database(e.to_string()))?;
        Ok(exists)
    }

    /// 判断指定 app 下是否存在非官方种子的供应商。
    ///
    /// 比 `get_all_providers` 轻量得多：只读 id 列、无 endpoint 子查询、首条命中即返回。
    /// 用于 `import_default_config` 决定是否跳过 live 导入。
    pub fn has_non_official_seed_provider(&self, app_type: &AppType) -> Result<bool, AppError> {
        use crate::database::dao::providers_seed::{
            is_official_account_card_id, is_official_seed_id,
        };
        let conn = lock_conn!(self.conn);
        let mut stmt = conn
            .prepare("SELECT id FROM providers WHERE app_type = ?1")
            .map_err(|e| AppError::Database(e.to_string()))?;
        let mut rows = stmt
            .query(params![app_type])
            .map_err(|e| AppError::Database(e.to_string()))?;
        while let Some(row) = rows.next().map_err(|e| AppError::Database(e.to_string()))? {
            let id: String = row.get(0).map_err(|e| AppError::Database(e.to_string()))?;
            if !is_official_seed_id(&id) && !is_official_account_card_id(&id) {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// 计算指定 app 下一个可用的 sort_index（追加到末尾）。
    pub(crate) fn next_sort_index_for_app(&self, app_type: &AppType) -> Result<usize, AppError> {
        let conn = lock_conn!(self.conn);
        let max: Option<i64> = conn
            .query_row(
                "SELECT MAX(sort_index) FROM providers WHERE app_type = ?1",
                params![app_type],
                |row| row.get(0),
            )
            .map_err(|e| AppError::Database(e.to_string()))?;
        Ok(max.map(|v| (v + 1) as usize).unwrap_or(0))
    }

    /// 启动时调用：补齐缺失的官方预设供应商（Claude / Claude Desktop / Codex / Gemini / Grok Build）。
    ///
    /// 使用 settings flag `official_providers_seeded` 保证每个数据库只执行一次：
    /// - 全新用户：seed 五条官方预设（见 `OFFICIAL_SEEDS`）
    /// - 老用户升级：同样会触发一次（flag 不存在），追加到末尾，不影响已有排序
    /// - 用户删除 seed 后：不再重建（flag 已为 true），尊重用户意图
    ///
    /// 与 `Database::save_provider` 的 UPSERT 语义配合，即使被意外重复调用
    /// 也不会覆盖用户当前激活的供应商（is_current 字段会被保留）。
    pub fn init_default_official_providers(&self) -> Result<usize, AppError> {
        use crate::database::dao::providers_seed::OFFICIAL_SEEDS;

        if self
            .get_bool_flag("official_providers_seeded")
            .unwrap_or(false)
        {
            return Ok(0);
        }

        let mut inserted = 0_usize;
        let now_ms = chrono::Utc::now().timestamp_millis();

        for seed in OFFICIAL_SEEDS {
            let app_type = &seed.app_type;

            // 若该 id 已存在（极端情况：用户曾手动用过同 id），跳过
            if self.provider_exists(seed.id, app_type)? {
                continue;
            }

            let next_sort_index = self.next_sort_index_for_app(app_type)?;

            let settings_config: serde_json::Value =
                serde_json::from_str(seed.settings_config_json).map_err(|e| {
                    AppError::Database(format!("Seed JSON parse failed for {}: {e}", seed.id))
                })?;

            let mut provider = Provider::with_id(
                seed.id.to_string(),
                seed.name.to_string(),
                settings_config,
                Some(seed.website_url.to_string()),
            );
            provider.category = Some("official".to_string());
            provider.icon = Some(seed.icon.to_string());
            provider.icon_color = Some(seed.icon_color.to_string());
            provider.sort_index = Some(next_sort_index);
            provider.created_at = Some(now_ms);

            self.save_provider(app_type, &provider)?;
            inserted += 1;
            log::info!("✓ Seeded official provider: {} ({app_type})", seed.name);
        }

        // 即使 inserted=0（例如用户手动创建过同 id）也设置 flag 防止反复检查
        self.set_setting("official_providers_seeded", "true")?;

        Ok(inserted)
    }

    /// 按 id 兜底插入单条 official seed（仅当目标表中该 id 不存在时插入）。
    ///
    /// 与 `init_default_official_providers` 不同：
    /// - 不触碰 `official_providers_seeded` 全局 flag，是 on-demand 修复
    /// - 只处理一条 seed，由调用方决定 id + app_type
    /// - 已存在则尊重用户自定义，不覆盖
    ///
    /// 返回 Ok(true) 表示插入了新行，Ok(false) 表示已存在被跳过。
    pub fn ensure_official_seed_by_id(
        &self,
        seed_id: &str,
        app_type: crate::app_config::AppType,
    ) -> Result<bool, AppError> {
        use crate::database::dao::providers_seed::OFFICIAL_SEEDS;

        let seed = OFFICIAL_SEEDS
            .iter()
            .find(|s| s.id == seed_id && s.app_type == app_type)
            .ok_or_else(|| {
                AppError::Database(format!(
                    "unknown official seed: id={seed_id}, app_type={app_type}"
                ))
            })?;

        if self.provider_exists(seed_id, &app_type)? {
            return Ok(false);
        }

        let settings_config: serde_json::Value = serde_json::from_str(seed.settings_config_json)
            .map_err(|e| {
                AppError::Database(format!("Seed JSON parse failed for {}: {e}", seed.id))
            })?;

        let next_sort_index = self.next_sort_index_for_app(&app_type)?;
        let now_ms = chrono::Utc::now().timestamp_millis();

        let mut provider = Provider::with_id(
            seed.id.to_string(),
            seed.name.to_string(),
            settings_config,
            Some(seed.website_url.to_string()),
        );
        provider.category = Some("official".to_string());
        provider.icon = Some(seed.icon.to_string());
        provider.icon_color = Some(seed.icon_color.to_string());
        provider.sort_index = Some(next_sort_index);
        provider.created_at = Some(now_ms);

        self.save_provider(&app_type, &provider)?;

        Ok(true)
    }
}

#[cfg(test)]
mod ensure_official_seed_tests {
    use crate::app_config::AppType;
    use crate::database::{
        Database, CLAUDE_DESKTOP_OFFICIAL_PROVIDER_ID, CODEX_OFFICIAL_PROVIDER_ID,
        GROKBUILD_OFFICIAL_PROVIDER_ID,
    };

    #[test]
    fn ensure_inserts_when_missing() {
        let db = Database::memory().expect("memory db");
        let inserted = db
            .ensure_official_seed_by_id(CLAUDE_DESKTOP_OFFICIAL_PROVIDER_ID, AppType::ClaudeDesktop)
            .expect("ensure ok");
        assert!(inserted, "should insert when missing");

        let provider = db
            .get_provider_by_id(CLAUDE_DESKTOP_OFFICIAL_PROVIDER_ID, &AppType::ClaudeDesktop)
            .expect("query ok")
            .expect("provider exists after ensure");

        assert_eq!(provider.id, CLAUDE_DESKTOP_OFFICIAL_PROVIDER_ID);
        assert_eq!(provider.name, "Claude Desktop Official");
        assert_eq!(provider.category.as_deref(), Some("official"));
        assert_eq!(provider.icon.as_deref(), Some("anthropic"));
        assert_eq!(provider.icon_color.as_deref(), Some("#D4915D"));
    }

    #[test]
    fn ensure_skips_when_present_and_preserves_customization() {
        let db = Database::memory().expect("memory db");
        db.init_default_official_providers().expect("seed");

        let mut renamed = db
            .get_provider_by_id(CLAUDE_DESKTOP_OFFICIAL_PROVIDER_ID, &AppType::ClaudeDesktop)
            .expect("query ok")
            .expect("seed present");
        renamed.name = "My Custom Backup".to_string();
        db.save_provider(&AppType::ClaudeDesktop, &renamed)
            .expect("save customization");

        let inserted = db
            .ensure_official_seed_by_id(CLAUDE_DESKTOP_OFFICIAL_PROVIDER_ID, AppType::ClaudeDesktop)
            .expect("ensure ok");
        assert!(!inserted, "should skip when present");

        let after = db
            .get_provider_by_id(CLAUDE_DESKTOP_OFFICIAL_PROVIDER_ID, &AppType::ClaudeDesktop)
            .expect("query ok")
            .expect("still present");
        assert_eq!(
            after.name, "My Custom Backup",
            "customization must not be overwritten"
        );
    }

    #[test]
    fn ensure_recreates_codex_official_seed_after_deletion() {
        let db = Database::memory().expect("memory db");
        db.init_default_official_providers().expect("seed");
        db.delete_provider(&AppType::Codex, CODEX_OFFICIAL_PROVIDER_ID)
            .expect("delete Codex official");

        let inserted = db
            .ensure_official_seed_by_id(CODEX_OFFICIAL_PROVIDER_ID, AppType::Codex)
            .expect("ensure Codex official");
        assert!(inserted);
        let provider = db
            .get_provider_by_id(CODEX_OFFICIAL_PROVIDER_ID, &AppType::Codex)
            .expect("query")
            .expect("Codex official restored");
        assert_eq!(provider.category.as_deref(), Some("official"));
        assert_eq!(provider.settings_config["auth"], serde_json::json!({}));
    }

    #[test]
    fn ensure_recreates_grokbuild_official_seed_after_deletion() {
        let db = Database::memory().expect("memory db");
        db.init_default_official_providers().expect("seed");
        db.delete_provider(&AppType::GrokBuild, GROKBUILD_OFFICIAL_PROVIDER_ID)
            .expect("delete Grok Build official");

        let inserted = db
            .ensure_official_seed_by_id(GROKBUILD_OFFICIAL_PROVIDER_ID, AppType::GrokBuild)
            .expect("ensure Grok Build official");
        assert!(inserted);
        let provider = db
            .get_provider_by_id(GROKBUILD_OFFICIAL_PROVIDER_ID, &AppType::GrokBuild)
            .expect("query")
            .expect("Grok Build official restored");
        assert_eq!(provider.category.as_deref(), Some("official"));
        // 空 config：切换时不注入自定义模型表，Grok CLI 回落到自带 OAuth 登录
        assert_eq!(provider.settings_config["config"], serde_json::json!(""));
    }

    #[test]
    fn ensure_rejects_unknown_seed() {
        let db = Database::memory().expect("memory db");
        let result = db.ensure_official_seed_by_id("nonexistent-id", AppType::ClaudeDesktop);
        assert!(result.is_err(), "unknown seed id should be Err");
    }

    #[test]
    fn ensure_rejects_seed_app_type_mismatch() {
        let db = Database::memory().expect("memory db");
        let result =
            db.ensure_official_seed_by_id(CLAUDE_DESKTOP_OFFICIAL_PROVIDER_ID, AppType::Claude);
        assert!(result.is_err(), "(id, app_type) mismatch should be Err");
    }
}
