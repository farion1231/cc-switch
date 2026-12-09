//! Data Access Object layer
//!
//! Database access operations for each domain

pub mod custom_icons;
pub mod failover;
pub mod mcp;
pub mod profiles;
pub mod prompts;
pub mod providers;
pub mod providers_seed;
pub mod proxy;
pub mod settings;
pub mod skills;
pub mod stream_check;
pub mod universal_providers;
pub mod usage_rollup;

// 所有 DAO 方法都通过 Database impl 提供，无需单独导出
// 导出 FailoverQueueItem / Profile 供外部使用
pub use failover::FailoverQueueItem;
pub use profiles::Profile;

use crate::app_config::AppType;
use crate::error::AppError;
use indexmap::IndexMap;
use rusqlite::types::{ToSql, ToSqlOutput};
use std::sync::OnceLock;

/// 解析一行里存的 JSON 列。解析失败就报错并点名是哪一行哪一列：不能换成默认值，
/// 否则下一次保存会把默认值写回去，盖掉库里原来的数据（比如新版本写入、旧版本认不出的字段）。
pub(crate) fn json_column<T: serde::de::DeserializeOwned>(
    row: &rusqlite::Row<'_>,
    index: usize,
    entry: &str,
) -> rusqlite::Result<T> {
    let raw: String = row.get(index)?;
    serde_json::from_str(&raw).map_err(|error| {
        let column = row.as_ref().column_name(index).unwrap_or("?").to_string();
        rusqlite::Error::FromSqlConversionFailure(
            index,
            rusqlite::types::Type::Text,
            format!("{entry} 的 {column} 无法解析，已保持原样未改动: {error}").into(),
        )
    })
}

/// 库里有、但存的 JSON 读不出来的一行（比如新版本写入、旧版本认不出的字段）。
/// 只给界面展示和删除：它没有能编辑、切换或写回的内容，库里的原始字节保持不动。
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UnreadableEntry {
    pub id: String,
    pub name: String,
    pub error: String,
}

/// 一次列表读取的结果：能读的行，和读不出来的行。
pub struct Rows<T> {
    pub readable: IndexMap<String, T>,
    pub unreadable: Vec<UnreadableEntry>,
}

impl<T> Rows<T> {
    /// 有读不出来的行就整体报错，点名第一行。会据此写库或写 live 的调用方用这个：
    /// 把读不出来的行当成「不存在」，就可能按同一个 id 新建一行盖掉它。
    pub fn into_strict(self) -> Result<IndexMap<String, T>, AppError> {
        match self.unreadable.into_iter().next() {
            Some(entry) => Err(AppError::Database(entry.error)),
            None => Ok(self.readable),
        }
    }

    /// 只读、不写的地方：读不出来的行记一条警告后跳过，不拖累其余各行。
    pub fn into_readable(self, purpose: &str) -> IndexMap<String, T> {
        for entry in &self.unreadable {
            log::warn!("{purpose}: 跳过读不出来的 {}: {}", entry.id, entry.error);
        }
        self.readable
    }

    /// 导入用：能读的行，加上读不出来的那些 id。导入要跳过这些 id 并报告，
    /// 不能当成「没有」再按同一个 id 新建一行盖掉它。
    pub fn into_readable_and_unreadable_ids(self) -> (IndexMap<String, T>, Vec<String>) {
        let ids = self.unreadable.into_iter().map(|entry| entry.id).collect();
        (self.readable, ids)
    }

    /// 只要其中一行：它本身读不出来就报错并点名，别的行坏了不影响。
    pub fn get(&self, id: &str) -> Result<Option<&T>, AppError> {
        if let Some(entry) = self.unreadable.iter().find(|entry| entry.id == id) {
            return Err(AppError::Database(entry.error.clone()));
        }
        Ok(self.readable.get(id))
    }
}

/// 读一行；[`json_column`] 报的解析失败变成 [`UnreadableEntry`]（`id`、`name` 在第 0、1 列），
/// 其他 SQL 错误照常上抛。
pub(crate) fn read_row<T>(
    row: &rusqlite::Row<'_>,
    decode: impl FnOnce(&rusqlite::Row<'_>) -> rusqlite::Result<T>,
) -> rusqlite::Result<Result<T, UnreadableEntry>> {
    match decode(row) {
        Ok(value) => Ok(Ok(value)),
        Err(rusqlite::Error::FromSqlConversionFailure(_, _, error)) => Ok(Err(UnreadableEntry {
            id: row.get(0)?,
            name: row.get(1)?,
            error: error.to_string(),
        })),
        Err(error) => Err(error),
    }
}

/// 库里 `app_type` 列存的就是 [`AppType::as_str`]，DAO 直接绑定 `&AppType`。
impl ToSql for AppType {
    fn to_sql(&self) -> rusqlite::Result<ToSqlOutput<'_>> {
        self.as_str().to_sql()
    }
}

/// `mcp_servers` / `skills` 上某个应用的启用开关列：`enabled_<应用 ID>`。
///
/// 列清单不再手写：哪些应用有列由 [`AppType::spec`] 的 `mcp` / `skills` 决定，SQL 由
/// [`mcp_flag_columns`] / [`skill_flag_columns`] 生成。列名直接拼进 SQL，所以有列的应用 ID
/// 只能含小写字母、数字和下划线（`claude-desktop` 这种带连字符的不行），由
/// `flag_columns_are_plain_identifiers` 测试兜底。
fn app_flag_column(app: &AppType) -> String {
    format!("enabled_{}", app.as_str())
}

/// 应用及其开关列，进程内只生成一次。
pub(crate) type FlagColumns = [(AppType, String)];

/// 在 `mcp_servers` 上有启用开关列的应用，按 [`AppType::all`] 的顺序。
pub(crate) fn mcp_flag_columns() -> &'static FlagColumns {
    static COLUMNS: OnceLock<Vec<(AppType, String)>> = OnceLock::new();
    COLUMNS.get_or_init(|| {
        AppType::all()
            .filter(|app| app.spec().mcp)
            .map(|app| {
                let column = app_flag_column(&app);
                (app, column)
            })
            .collect()
    })
}

/// 在 `skills` 上有启用开关列的应用：Pi 一族的启用状态按原生目录现算，不入库。
pub(crate) fn skill_flag_columns() -> &'static FlagColumns {
    static COLUMNS: OnceLock<Vec<(AppType, String)>> = OnceLock::new();
    COLUMNS.get_or_init(|| {
        AppType::all()
            .filter(|app| {
                let spec = app.spec();
                spec.skills && !spec.skill_state_from_dir
            })
            .map(|app| {
                let column = app_flag_column(&app);
                (app, column)
            })
            .collect()
    })
}

/// 开关列清单，逗号分隔。
pub(crate) fn flag_column_list(columns: &FlagColumns) -> String {
    columns
        .iter()
        .map(|(_, column)| column.as_str())
        .collect::<Vec<_>>()
        .join(", ")
}

/// `?1, ?2, …, ?n`
fn placeholders(count: usize) -> String {
    (1..=count)
        .map(|i| format!("?{i}"))
        .collect::<Vec<_>>()
        .join(", ")
}

/// 整行保存用的 UPSERT：`INSERT … ON CONFLICT(id) DO UPDATE SET <列> = excluded.<列>`。
///
/// 不用 `INSERT OR REPLACE`：REPLACE 会先删掉旧行，本版本不认识的列（例如更新的版本加的
/// `enabled_<新应用>`）就被清回默认值。这里只更新列出的列，其余列保持原值。
pub(crate) fn upsert_sql(table: &str, base_columns: &str, flags: &FlagColumns) -> String {
    let columns: Vec<&str> = base_columns
        .split(',')
        .map(str::trim)
        .chain(flags.iter().map(|(_, column)| column.as_str()))
        .collect();
    let updates = columns
        .iter()
        .filter(|column| **column != "id")
        .map(|column| format!("{column} = excluded.{column}"))
        .collect::<Vec<_>>()
        .join(", ");
    format!(
        "INSERT INTO {table} ({}) VALUES ({}) ON CONFLICT(id) DO UPDATE SET {updates}",
        columns.join(", "),
        placeholders(columns.len())
    )
}

#[cfg(test)]
mod flag_column_tests {
    use super::*;

    #[test]
    fn flag_columns_are_plain_identifiers() {
        for (_, column) in mcp_flag_columns().iter().chain(skill_flag_columns()) {
            assert!(
                column
                    .chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_'),
                "{column} 不能直接拼进 SQL"
            );
        }
    }

    /// 只开一个应用的开关，存进去再读出来：落到的正好是这个应用的列，读回的也只有它。
    #[test]
    fn each_app_flag_round_trips_through_its_own_column() {
        use crate::app_config::{InstalledSkill, McpApps, McpServer, SkillApps};
        let db = crate::database::Database::memory().unwrap();

        let enabled_columns = |table: &str, id: &str| -> Vec<String> {
            let conn = db.conn.lock().unwrap();
            let names: Vec<String> = conn
                .prepare(&format!("SELECT name FROM pragma_table_info('{table}')"))
                .unwrap()
                .query_map([], |row| row.get::<_, String>(0))
                .unwrap()
                .map(Result::unwrap)
                .filter(|name| name.starts_with("enabled_"))
                .collect();
            names
                .into_iter()
                .filter(|name| {
                    conn.query_row(
                        &format!("SELECT {name} FROM {table} WHERE id = ?1"),
                        [id],
                        |row| row.get::<_, bool>(0),
                    )
                    .unwrap()
                })
                .collect()
        };

        for (app, column) in mcp_flag_columns() {
            let server = McpServer {
                id: format!("mcp-{app}"),
                name: "m".into(),
                server: serde_json::json!({ "command": "echo" }),
                apps: McpApps::only(app),
                description: None,
                homepage: None,
                docs: None,
                tags: vec![],
            };
            db.save_mcp_server(&server).unwrap();
            assert_eq!(
                enabled_columns("mcp_servers", &server.id),
                vec![column.clone()]
            );
            let loaded = db
                .get_all_mcp_servers()
                .unwrap()
                .swap_remove(&server.id)
                .unwrap();
            assert_eq!(loaded.apps, McpApps::only(app), "{app} 读回不一致");
            assert!(db
                .mcp_server_ids_enabled_for(app)
                .unwrap()
                .contains(&server.id));
        }

        for (app, column) in skill_flag_columns() {
            let mut skill = InstalledSkill {
                id: format!("skill-{app}"),
                name: "s".into(),
                description: None,
                directory: format!("dir-{app}"),
                repo_host: None,
                repo_owner: None,
                repo_name: None,
                repo_branch: None,
                readme_url: None,
                apps: SkillApps::default(),
                installed_at: 1,
                content_hash: None,
                updated_at: 0,
            };
            db.save_skill(&skill).unwrap();
            assert!(enabled_columns("skills", &skill.id).is_empty());

            skill.apps = SkillApps::only(app);
            assert!(db.update_skill_apps(&skill.id, &skill.apps).unwrap());
            assert_eq!(enabled_columns("skills", &skill.id), vec![column.clone()]);
            let loaded = db.get_installed_skill(&skill.id).unwrap().unwrap();
            assert_eq!(loaded.apps, SkillApps::only(app), "{app} 读回不一致");
        }
    }

    fn column_exists(db: &crate::database::Database, table: &str, column: &str) -> bool {
        let conn = db.conn.lock().unwrap();
        crate::database::Database::has_column(&conn, table, column).unwrap()
    }

    fn sample_server(
        id: &str,
        name: &str,
        apps: crate::app_config::McpApps,
    ) -> crate::app_config::McpServer {
        crate::app_config::McpServer {
            id: id.into(),
            name: name.into(),
            server: serde_json::json!({ "command": "echo" }),
            apps,
            description: None,
            homepage: None,
            docs: None,
            tags: vec![],
        }
    }

    /// 更新的版本加的开关列（这里用 `enabled_future` 模拟），本版本保存同一行时不能清零。
    #[test]
    fn saving_keeps_flag_columns_this_version_does_not_know() {
        use crate::app_config::{InstalledSkill, McpApps, SkillApps};
        let db = crate::database::Database::memory().unwrap();
        {
            let conn = db.conn.lock().unwrap();
            conn.execute_batch(
                "ALTER TABLE mcp_servers ADD COLUMN enabled_future BOOLEAN NOT NULL DEFAULT 0;
                 ALTER TABLE skills ADD COLUMN enabled_future BOOLEAN NOT NULL DEFAULT 0;",
            )
            .unwrap();
        }

        db.save_mcp_server(&sample_server("m", "old", McpApps::only(&AppType::Claude)))
            .unwrap();
        let mut skill = InstalledSkill {
            id: "s".into(),
            name: "old".into(),
            description: None,
            directory: "s".into(),
            repo_host: None,
            repo_owner: None,
            repo_name: None,
            repo_branch: None,
            readme_url: None,
            apps: SkillApps::only(&AppType::Claude),
            installed_at: 1,
            content_hash: None,
            updated_at: 0,
        };
        db.save_skill(&skill).unwrap();
        db.conn
            .lock()
            .unwrap()
            .execute_batch(
                "UPDATE mcp_servers SET enabled_future = 1; UPDATE skills SET enabled_future = 1;",
            )
            .unwrap();

        db.save_mcp_server(&sample_server("m", "new", McpApps::only(&AppType::Codex)))
            .unwrap();
        skill.name = "new".into();
        skill.apps = SkillApps::only(&AppType::Codex);
        db.save_skill(&skill).unwrap();

        let conn = db.conn.lock().unwrap();
        for table in ["mcp_servers", "skills"] {
            let row: (String, bool, bool, bool) = conn
                .query_row(
                    &format!(
                        "SELECT name, enabled_claude, enabled_codex, enabled_future FROM {table}"
                    ),
                    [],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
                )
                .unwrap();
            assert_eq!(row, ("new".to_string(), false, true, true), "{table}");
        }
    }

    /// 库里缺了当前应用需要的开关列（例如老版本建的库）：迁移后补上，原有数据不变，版本号不升；
    /// 重复执行不报错。
    #[test]
    fn migrations_add_missing_flag_columns_idempotently() {
        use crate::app_config::McpApps;
        let db = crate::database::Database::memory().unwrap();
        let mut apps = McpApps::only(&AppType::Claude);
        apps.qoder = true;
        db.save_mcp_server(&sample_server("m", "m", apps)).unwrap();
        {
            let conn = db.conn.lock().unwrap();
            conn.execute_batch(
                "ALTER TABLE mcp_servers DROP COLUMN enabled_qoder;
                 ALTER TABLE skills DROP COLUMN enabled_zcode;",
            )
            .unwrap();
        }
        assert!(!column_exists(&db, "mcp_servers", "enabled_qoder"));

        for _ in 0..2 {
            let conn = db.conn.lock().unwrap();
            crate::database::Database::apply_schema_migrations_on_conn(&conn).unwrap();
            let version: i32 = conn
                .query_row("PRAGMA user_version", [], |row| row.get(0))
                .unwrap();
            assert_eq!(version, crate::database::SCHEMA_VERSION);
        }
        assert!(column_exists(&db, "mcp_servers", "enabled_qoder"));
        assert!(column_exists(&db, "skills", "enabled_zcode"));
        assert!(!column_exists(&db, "skills", "enabled_pi"));

        let loaded = db.get_all_mcp_servers().unwrap().swap_remove("m").unwrap();
        assert_eq!(loaded.apps, McpApps::only(&AppType::Claude));
    }

    /// SQL 备份：缺列的导入后补上；多出的列（更新版本的应用）原样保留。
    #[test]
    fn sql_import_fills_missing_and_keeps_extra_flag_columns() {
        use crate::app_config::McpApps;
        let source = crate::database::Database::memory().unwrap();
        source
            .save_mcp_server(&sample_server("m", "m", McpApps::only(&AppType::Claude)))
            .unwrap();
        source
            .conn
            .lock()
            .unwrap()
            .execute_batch(
                "ALTER TABLE mcp_servers DROP COLUMN enabled_qoder;
                 ALTER TABLE mcp_servers ADD COLUMN enabled_future BOOLEAN NOT NULL DEFAULT 0;
                 UPDATE mcp_servers SET enabled_future = 1;",
            )
            .unwrap();
        let dump = source.export_sql_string().unwrap();

        let target = crate::database::Database::memory().unwrap();
        target.import_sql_string(&dump).unwrap();
        assert!(column_exists(&target, "mcp_servers", "enabled_qoder"));
        let loaded = target
            .get_all_mcp_servers()
            .unwrap()
            .swap_remove("m")
            .unwrap();
        assert_eq!(loaded.apps, McpApps::only(&AppType::Claude));
        let future: bool = target
            .conn
            .lock()
            .unwrap()
            .query_row("SELECT enabled_future FROM mcp_servers", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert!(future);
    }

    /// 数据库里已有的开关列，改了 `AppSpec` 的 `mcp` / `skills` 时这里会提醒：
    /// 删掉一列（或给新应用加一列）都要配套的迁移或补列。
    #[test]
    fn flag_columns_match_existing_schema() {
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        crate::database::Database::create_tables_on_conn(&conn).unwrap();
        crate::database::Database::apply_schema_migrations_on_conn(&conn).unwrap();
        for (table, apps) in [
            ("mcp_servers", mcp_flag_columns()),
            ("skills", skill_flag_columns()),
        ] {
            let mut stmt = conn
                .prepare(&format!("SELECT name FROM pragma_table_info('{table}')"))
                .unwrap();
            let mut actual: Vec<String> = stmt
                .query_map([], |row| row.get::<_, String>(0))
                .unwrap()
                .map(Result::unwrap)
                .filter(|name| name.starts_with("enabled_"))
                .collect();
            let mut expected: Vec<String> = apps.iter().map(|(_, c)| c.clone()).collect();
            actual.sort();
            expected.sort();
            assert_eq!(actual, expected, "{table} 的开关列与 AppSpec 不一致");
        }
    }
}
