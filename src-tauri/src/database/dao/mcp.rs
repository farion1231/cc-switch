//! MCP 服务器数据访问对象
//!
//! 提供 MCP 服务器的 CRUD 操作。

use super::{flag_column_list, mcp_flag_columns, placeholders, Rows, UnreadableEntry};
use crate::app_config::{AppType, McpApps, McpServer};
use crate::database::{lock_conn, Database};
use crate::error::AppError;
use indexmap::IndexMap;
use rusqlite::{params, params_from_iter, OptionalExtension, Row, ToSql};
use std::sync::OnceLock;

/// 开关列之前的固定列；[`row_to_mcp_server`] 按这个顺序取下标（`read_row` 也要求 id、name 在最前）。
const MCP_SERVER_BASE_COLUMNS: &str = "id, name, server_config, description, homepage, docs, tags";

const MCP_SERVER_BASE_COLUMN_COUNT: usize = 7;

/// `SELECT <固定列>, <开关列…> FROM mcp_servers`，开关列由 [`mcp_flag_columns`] 生成。
fn mcp_server_select() -> &'static str {
    static SQL: OnceLock<String> = OnceLock::new();
    SQL.get_or_init(|| {
        format!(
            "SELECT {MCP_SERVER_BASE_COLUMNS}, {} FROM mcp_servers",
            flag_column_list(mcp_flag_columns())
        )
    })
}

fn row_to_mcp_server(row: &Row<'_>) -> rusqlite::Result<(String, McpServer)> {
    let id: String = row.get(0)?;
    let name: String = row.get(1)?;
    let description: Option<String> = row.get(3)?;
    let homepage: Option<String> = row.get(4)?;
    let docs: Option<String> = row.get(5)?;

    let entry = format!("MCP 服务器 {id}");
    let server = super::json_column(row, 2, &entry)?;
    let tags = super::json_column(row, 6, &entry)?;

    // 开关列紧跟在固定列后面，顺序与 SELECT 一样都来自 `mcp_flag_columns`，按下标读即可（按列名查约慢 8 倍）
    let mut apps = McpApps::default();
    for (i, (app, _)) in mcp_flag_columns().iter().enumerate() {
        apps.set_enabled_for(app, row.get::<_, bool>(MCP_SERVER_BASE_COLUMN_COUNT + i)?);
    }

    Ok((
        id.clone(),
        McpServer {
            id,
            name,
            server,
            apps,
            description,
            homepage,
            docs,
            tags,
        },
    ))
}

/// 应用对应的 `enabled_*` 列；不管 MCP 的应用（Claude Desktop、OpenClaw）在库里没有这一列。
fn mcp_flag_column(app: &AppType) -> Option<&'static str> {
    mcp_flag_columns()
        .iter()
        .find(|(candidate, _)| candidate == app)
        .map(|(_, column)| column.as_str())
}

impl Database {
    /// 获取所有 MCP 服务器。一行读不出来就整体报错（见 [`super::Rows::into_strict`]）；
    /// 只展示、不写的地方用 [`Self::get_mcp_server_rows`]。
    pub fn get_all_mcp_servers(&self) -> Result<IndexMap<String, McpServer>, AppError> {
        self.get_mcp_server_rows()?.into_strict()
    }

    /// 能读的 MCP 服务器照常返回，读不出来的单独列出。
    pub fn get_mcp_server_rows(&self) -> Result<Rows<McpServer>, AppError> {
        let conn = lock_conn!(self.conn);
        let mut stmt = conn
            .prepare(&format!(
                "{} ORDER BY name ASC, id ASC",
                mcp_server_select()
            ))
            .map_err(|e| AppError::Database(e.to_string()))?;

        let server_iter = stmt
            .query_map([], |row| super::read_row(row, row_to_mcp_server))
            .map_err(|e| AppError::Database(e.to_string()))?;

        let mut rows = Rows {
            readable: IndexMap::new(),
            unreadable: Vec::new(),
        };
        for server_res in server_iter {
            match server_res.map_err(|e| AppError::Database(e.to_string()))? {
                Ok((id, server)) => {
                    rows.readable.insert(id, server);
                }
                Err(entry) => rows.unreadable.push(entry),
            }
        }
        Ok(rows)
    }

    /// 这一行在库里、但存的 JSON 读不出来。
    pub fn get_unreadable_mcp_server(&self, id: &str) -> Result<Option<UnreadableEntry>, AppError> {
        let conn = lock_conn!(self.conn);
        let result = conn
            .query_row(
                &format!("{} WHERE id = ?1", mcp_server_select()),
                params![id],
                |row| super::read_row(row, row_to_mcp_server),
            )
            .optional()
            .map_err(|e| AppError::Database(e.to_string()))?;
        Ok(result.and_then(Result::err))
    }

    /// 给某个应用开着的 MCP 服务器 id。只读布尔列、不解码 JSON，所以存坏的行也能判断归属。
    pub fn mcp_server_ids_enabled_for(&self, app: &AppType) -> Result<Vec<String>, AppError> {
        let Some(column) = mcp_flag_column(app) else {
            return Ok(Vec::new());
        };
        let conn = lock_conn!(self.conn);
        // `column` 只来自 `mcp_flag_columns`，由应用 ID 拼成，见 `app_flag_column`。
        let mut stmt = conn
            .prepare(&format!("SELECT id FROM mcp_servers WHERE {column} <> 0"))
            .map_err(|e| AppError::Database(e.to_string()))?;
        let ids = stmt
            .query_map([], |row| row.get(0))
            .map_err(|e| AppError::Database(e.to_string()))?
            .collect::<Result<_, _>>()
            .map_err(|e| AppError::Database(e.to_string()))?;
        Ok(ids)
    }

    /// Atomically update one application's flag and return the authoritative row.
    ///
    /// The update and read share the same connection lock, so concurrent toggles
    /// for different applications cannot overwrite one another through a stale
    /// whole-row snapshot. A row that can't be read back rolls the flag change back.
    pub fn update_mcp_server_app_enabled(
        &self,
        id: &str,
        app: &AppType,
        enabled: bool,
    ) -> Result<Option<McpServer>, AppError> {
        let mut conn = lock_conn!(self.conn);
        let conn = conn
            .transaction()
            .map_err(|e| AppError::Database(e.to_string()))?;
        if let Some(column) = mcp_flag_column(app) {
            // `column` 只来自 `mcp_flag_columns`，由应用 ID 拼成，见 `app_flag_column`。
            let sql = format!("UPDATE mcp_servers SET {column} = ?1 WHERE id = ?2");
            let affected = conn
                .execute(&sql, params![enabled, id])
                .map_err(|e| AppError::Database(e.to_string()))?;
            if affected == 0 {
                return Ok(None);
            }
        }

        let server = conn
            .query_row(
                &format!("{} WHERE id = ?1", mcp_server_select()),
                params![id],
                |row| row_to_mcp_server(row).map(|(_, server)| server),
            )
            .optional()
            .map_err(|e| AppError::Database(e.to_string()))?;
        conn.commit()
            .map_err(|e| AppError::Database(e.to_string()))?;
        Ok(server)
    }

    /// 保存 MCP 服务器
    pub fn save_mcp_server(&self, server: &McpServer) -> Result<(), AppError> {
        static SQL: OnceLock<String> = OnceLock::new();
        let sql = SQL.get_or_init(|| {
            let columns = mcp_flag_columns();
            format!(
                "INSERT OR REPLACE INTO mcp_servers ({MCP_SERVER_BASE_COLUMNS}, {}) VALUES ({})",
                flag_column_list(columns),
                placeholders(MCP_SERVER_BASE_COLUMN_COUNT + columns.len())
            )
        });

        let server_config = serde_json::to_string(&server.server)
            .map_err(|e| AppError::Database(format!("Failed to serialize server config: {e}")))?;
        let tags = serde_json::to_string(&server.tags)
            .map_err(|e| AppError::Database(format!("Failed to serialize tags: {e}")))?;
        let flags: Vec<bool> = mcp_flag_columns()
            .iter()
            .map(|(app, _)| server.apps.is_enabled_for(app))
            .collect();

        let mut values: Vec<&dyn ToSql> = vec![
            &server.id,
            &server.name,
            &server_config,
            &server.description,
            &server.homepage,
            &server.docs,
            &tags,
        ];
        values.extend(flags.iter().map(|flag| flag as &dyn ToSql));

        let conn = lock_conn!(self.conn);
        conn.execute(sql, params_from_iter(values))
            .map_err(|e| AppError::Database(e.to_string()))?;
        Ok(())
    }

    /// 删除 MCP 服务器
    pub fn delete_mcp_server(&self, id: &str) -> Result<(), AppError> {
        let conn = lock_conn!(self.conn);
        conn.execute("DELETE FROM mcp_servers WHERE id = ?1", params![id])
            .map_err(|e| AppError::Database(e.to_string()))?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::sync::{Arc, Barrier};
    use std::thread;

    fn test_server() -> McpServer {
        McpServer {
            id: "shared-server".to_string(),
            name: "Shared Server".to_string(),
            server: json!({ "command": "echo", "args": ["hello"] }),
            apps: McpApps {
                gemini: true,
                ..McpApps::default()
            },
            description: Some("description".to_string()),
            homepage: Some("https://example.com".to_string()),
            docs: None,
            tags: vec!["shared".to_string()],
        }
    }

    #[test]
    fn app_flag_updates_preserve_other_flags_and_return_authoritative_row() {
        let db = Database::memory().expect("create memory db");
        db.save_mcp_server(&test_server()).expect("seed server");

        let after_claude = db
            .update_mcp_server_app_enabled("shared-server", &AppType::Claude, true)
            .expect("enable Claude")
            .expect("server exists");
        assert!(after_claude.apps.claude);
        assert!(after_claude.apps.gemini);

        let after_codex = db
            .update_mcp_server_app_enabled("shared-server", &AppType::Codex, true)
            .expect("enable Codex")
            .expect("server exists");
        assert!(after_codex.apps.claude);
        assert!(after_codex.apps.codex);
        assert!(after_codex.apps.gemini);
        assert_eq!(after_codex.description.as_deref(), Some("description"));
        assert_eq!(after_codex.tags, vec!["shared"]);

        let stored = db
            .get_all_mcp_servers()
            .expect("read servers")
            .shift_remove("shared-server")
            .expect("stored server");
        assert_eq!(stored.apps, after_codex.apps);
    }

    #[test]
    fn concurrent_app_flag_updates_do_not_lose_each_other() {
        let db = Arc::new(Database::memory().expect("create memory db"));
        db.save_mcp_server(&test_server()).expect("seed server");
        let barrier = Arc::new(Barrier::new(3));

        let handles = [AppType::Claude, AppType::Codex].map(|app| {
            let db = Arc::clone(&db);
            let barrier = Arc::clone(&barrier);
            thread::spawn(move || {
                barrier.wait();
                db.update_mcp_server_app_enabled("shared-server", &app, true)
                    .expect("update app flag")
                    .expect("server exists");
            })
        });

        barrier.wait();
        for handle in handles {
            handle.join().expect("join app toggle");
        }

        let stored = db
            .get_all_mcp_servers()
            .expect("read servers")
            .shift_remove("shared-server")
            .expect("stored server");
        assert!(stored.apps.claude);
        assert!(stored.apps.codex);
        assert!(stored.apps.gemini);
    }

    #[test]
    fn app_flag_update_does_not_insert_a_missing_server() {
        let db = Database::memory().expect("create memory db");

        let updated = db
            .update_mcp_server_app_enabled("missing", &AppType::Claude, true)
            .expect("update missing server");

        assert!(updated.is_none());
        assert!(db.get_all_mcp_servers().expect("read servers").is_empty());
    }

    #[test]
    fn unsupported_mcp_apps_keep_the_existing_noop_semantics() {
        let db = Database::memory().expect("create memory db");
        let original = test_server();
        db.save_mcp_server(&original).expect("seed server");

        for app in [AppType::ClaudeDesktop, AppType::OpenClaw] {
            let returned = db
                .update_mcp_server_app_enabled("shared-server", &app, true)
                .expect("toggle unsupported app")
                .expect("server exists");
            assert_eq!(returned.apps, original.apps);
        }
    }

    #[test]
    fn pi_mcp_flag_round_trips_through_the_database() {
        let db = Database::memory().expect("create memory db");
        db.save_mcp_server(&test_server()).expect("seed server");
        let returned = db
            .update_mcp_server_app_enabled("shared-server", &AppType::Pi, true)
            .expect("toggle pi")
            .expect("server exists");
        assert!(returned.apps.pi);
        assert!(db.get_all_mcp_servers().unwrap()["shared-server"].apps.pi);
    }

    #[test]
    fn unreadable_stored_server_config_is_reported_and_left_untouched() {
        let db = Database::memory().unwrap();
        db.save_mcp_server(&test_server()).unwrap();
        let read_raw = |db: &Database| -> (String, String) {
            db.conn
                .lock()
                .unwrap()
                .query_row(
                    "SELECT server_config, tags FROM mcp_servers WHERE id = 'shared-server'",
                    [],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .unwrap()
        };
        db.conn
            .lock()
            .unwrap()
            .execute(
                "UPDATE mcp_servers SET server_config = '{\"command\":' WHERE id = 'shared-server'",
                [],
            )
            .unwrap();
        let stored = read_raw(&db);

        let error = db.get_all_mcp_servers().unwrap_err().to_string();
        assert!(
            error.contains("shared-server") && error.contains("server_config"),
            "{error}"
        );
        assert_eq!(read_raw(&db), stored);
    }

    /// 开关列按下标读，下标从固定列个数算起：常量和列清单必须对得上
    #[test]
    fn base_column_count_matches_column_list() {
        assert_eq!(
            super::MCP_SERVER_BASE_COLUMNS.split(',').count(),
            super::MCP_SERVER_BASE_COLUMN_COUNT
        );
    }
}
