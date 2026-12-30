//! 数据库模块测试
//!
//! 包含 Schema 迁移和基本功能的测试。

use super::*;
use crate::app_config::{AppType, MultiAppConfig};
use crate::provider::{Provider, ProviderManager};
use indexmap::IndexMap;
use rusqlite::{params, Connection};
use serde_json::json;
use std::collections::HashMap;
use tempfile::NamedTempFile;

// Startup must reject a database created by a newer app before create_tables
// changes even one schema object. Test only uses a synthetic SQLite file.
#[test]
#[serial_test::serial]
fn database_init_rejects_future_version_before_any_schema_write() -> Result<(), AppError> {
    struct RestoreTestHome(Option<std::ffi::OsString>);
    impl Drop for RestoreTestHome {
        fn drop(&mut self) {
            match &self.0 {
                Some(value) => std::env::set_var("CC_SWITCH_TEST_HOME", value),
                None => std::env::remove_var("CC_SWITCH_TEST_HOME"),
            }
        }
    }

    let temp = tempfile::tempdir().expect("synthetic future-version home");
    let _restore = RestoreTestHome(std::env::var_os("CC_SWITCH_TEST_HOME"));
    std::env::set_var("CC_SWITCH_TEST_HOME", temp.path());
    let config_dir = crate::config::get_app_config_dir();
    assert!(config_dir.starts_with(temp.path()));
    std::fs::create_dir_all(&config_dir).expect("create synthetic config");
    let db_path = config_dir.join("cc-switch.db");
    let conn = Connection::open(&db_path)?;
    conn.execute_batch(
        "CREATE TABLE future_only_sentinel (marker TEXT NOT NULL);\
         INSERT INTO future_only_sentinel VALUES ('preserve-newer-data');",
    )?;
    Database::set_user_version(&conn, SCHEMA_VERSION + 1)?;
    drop(conn);

    let rejected = Database::init();
    assert!(
        rejected.is_err(),
        "unsupported future schema must be rejected"
    );
    let conn = Connection::open(&db_path)?;
    assert_eq!(Database::get_user_version(&conn)?, SCHEMA_VERSION + 1);
    assert!(
        !Database::table_exists(&conn, "providers")?,
        "future-version startup must not create even normal app tables"
    );
    let marker: String = conn.query_row("SELECT marker FROM future_only_sentinel", [], |row| {
        row.get(0)
    })?;
    assert_eq!(marker, "preserve-newer-data");
    Ok(())
}

// An upgrade safety backup must capture committed rows still living in the
// source database's WAL, not merely the checkpointed main .db image.
#[test]
#[serial_test::serial]
fn pre_migration_backup_wal_rows_remain_recoverable() -> Result<(), AppError> {
    struct RestoreTestHome(Option<std::ffi::OsString>);
    impl Drop for RestoreTestHome {
        fn drop(&mut self) {
            match &self.0 {
                Some(value) => std::env::set_var("CC_SWITCH_TEST_HOME", value),
                None => std::env::remove_var("CC_SWITCH_TEST_HOME"),
            }
        }
    }

    let temp = tempfile::tempdir().expect("synthetic WAL database home");
    let _restore = RestoreTestHome(std::env::var_os("CC_SWITCH_TEST_HOME"));
    std::env::set_var("CC_SWITCH_TEST_HOME", temp.path());
    let config_dir = crate::config::get_app_config_dir();
    assert!(config_dir.starts_with(temp.path()));
    std::fs::create_dir_all(&config_dir).expect("create synthetic config");
    let db_path = config_dir.join("cc-switch.db");

    // Keep this writer connection open: its committed sentinel must still be
    // available in the WAL when Database::init takes the safety snapshot.
    let conn = Connection::open(&db_path)?;
    let journal_mode: String = conn.query_row("PRAGMA journal_mode = WAL", [], |row| row.get(0))?;
    assert_eq!(journal_mode.to_ascii_lowercase(), "wal");
    Database::create_tables_on_conn(&conn)?;
    conn.execute_batch("ALTER TABLE mcp_servers DROP COLUMN enabled_omp; ALTER TABLE mcp_servers DROP COLUMN enabled_dsh; ALTER TABLE skills DROP COLUMN enabled_dsh;")?;
    conn.execute(
        "INSERT INTO mcp_servers (id, name, server_config) VALUES (?1, ?2, ?3)",
        params!["wal-safety-sentinel", "committed-in-wal", "{}"],
    )?;
    Database::set_user_version(&conn, 22)?;
    assert!(
        db_path.with_file_name("cc-switch.db-wal").exists(),
        "fixture should retain WAL while writer connection is open"
    );

    // Block backup creation without touching a real profile or live DB.
    let backup_dir = config_dir.join("backups");
    std::fs::write(&backup_dir, b"synthetic blocked backups directory").expect("block backup");
    let refused = Database::init();
    assert!(
        refused.is_err(),
        "migration must refuse an existing WAL database when backup fails"
    );
    assert_eq!(Database::get_user_version(&conn)?, 22);
    assert!(!Database::has_column(&conn, "mcp_servers", "enabled_omp")?);
    assert!(!Database::has_column(&conn, "mcp_servers", "enabled_dsh")?);
    let before: String = conn.query_row(
        "SELECT name FROM mcp_servers WHERE id = 'wal-safety-sentinel'",
        [],
        |row| row.get(0),
    )?;
    assert_eq!(before, "committed-in-wal");

    std::fs::remove_file(&backup_dir).expect("clear synthetic obstruction");
    let upgraded = Database::init()?;
    drop(upgraded);
    let after = Connection::open(&db_path)?;
    assert_eq!(Database::get_user_version(&after)?, SCHEMA_VERSION);
    let marker: String = after.query_row(
        "SELECT name FROM mcp_servers WHERE id = 'wal-safety-sentinel'",
        [],
        |row| row.get(0),
    )?;
    assert_eq!(marker, "committed-in-wal");

    let mut found_recoverable_snapshot = false;
    for entry in std::fs::read_dir(&backup_dir).expect("list synthetic backups") {
        let path = entry.expect("backup entry").path();
        if path.extension().is_none_or(|ext| ext != "db") {
            continue;
        }
        let saved = Connection::open(&path)?;
        if Database::get_user_version(&saved)? != 22 {
            continue;
        }
        let preserved: String = saved.query_row(
            "SELECT name FROM mcp_servers WHERE id = 'wal-safety-sentinel'",
            [],
            |row| row.get(0),
        )?;
        assert_eq!(preserved, "committed-in-wal");
        assert!(!Database::has_column(&saved, "mcp_servers", "enabled_omp")?);
        assert!(!Database::has_column(&saved, "mcp_servers", "enabled_dsh")?);
        found_recoverable_snapshot = true;
    }
    assert!(
        found_recoverable_snapshot,
        "pre-migration v22 safety backup must include committed WAL rows"
    );
    Ok(())
}

const LEGACY_SCHEMA_SQL: &str = r#"
    CREATE TABLE providers (
        id TEXT NOT NULL,
        app_type TEXT NOT NULL,
        name TEXT NOT NULL,
        settings_config TEXT NOT NULL,
        PRIMARY KEY (id, app_type)
    );
    CREATE TABLE provider_endpoints (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        provider_id TEXT NOT NULL,
        app_type TEXT NOT NULL,
        url TEXT NOT NULL
    );
    CREATE TABLE mcp_servers (
        id TEXT PRIMARY KEY,
        name TEXT NOT NULL,
        server_config TEXT NOT NULL
    );
    CREATE TABLE prompts (
        id TEXT NOT NULL,
        app_type TEXT NOT NULL,
        name TEXT NOT NULL,
        content TEXT NOT NULL,
        PRIMARY KEY (id, app_type)
    );
    CREATE TABLE skills (
        key TEXT PRIMARY KEY,
        installed BOOLEAN NOT NULL DEFAULT 0
    );
    CREATE TABLE skill_repos (
        owner TEXT NOT NULL,
        name TEXT NOT NULL,
        PRIMARY KEY (owner, name)
    );
    CREATE TABLE settings (
        key TEXT PRIMARY KEY,
        value TEXT
    );
"#;

// v3.8.x（schema v1）的真实表结构快照：用于验证从 v3.8.* 升级到当前版本的迁移链路
// 参考：tag v3.8.3 的 src-tauri/src/database/schema.rs
pub(super) const V3_8_SCHEMA_V1_SQL: &str = r#"
    CREATE TABLE providers (
        id TEXT NOT NULL,
        app_type TEXT NOT NULL,
        name TEXT NOT NULL,
        settings_config TEXT NOT NULL,
        website_url TEXT,
        category TEXT,
        created_at INTEGER,
        sort_index INTEGER,
        notes TEXT,
        icon TEXT,
        icon_color TEXT,
        meta TEXT NOT NULL DEFAULT '{}',
        is_current BOOLEAN NOT NULL DEFAULT 0,
        PRIMARY KEY (id, app_type)
    );
    CREATE TABLE provider_endpoints (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        provider_id TEXT NOT NULL,
        app_type TEXT NOT NULL,
        url TEXT NOT NULL,
        added_at INTEGER,
        FOREIGN KEY (provider_id, app_type) REFERENCES providers(id, app_type) ON DELETE CASCADE
    );
    CREATE TABLE mcp_servers (
        id TEXT PRIMARY KEY,
        name TEXT NOT NULL,
        server_config TEXT NOT NULL,
        description TEXT,
        homepage TEXT,
        docs TEXT,
        tags TEXT NOT NULL DEFAULT '[]',
        enabled_claude BOOLEAN NOT NULL DEFAULT 0,
        enabled_codex BOOLEAN NOT NULL DEFAULT 0,
        enabled_gemini BOOLEAN NOT NULL DEFAULT 0
    );
    CREATE TABLE prompts (
        id TEXT NOT NULL,
        app_type TEXT NOT NULL,
        name TEXT NOT NULL,
        content TEXT NOT NULL,
        description TEXT,
        enabled BOOLEAN NOT NULL DEFAULT 1,
        created_at INTEGER,
        updated_at INTEGER,
        PRIMARY KEY (id, app_type)
    );
    CREATE TABLE skills (
        key TEXT PRIMARY KEY,
        installed BOOLEAN NOT NULL DEFAULT 0,
        installed_at INTEGER NOT NULL DEFAULT 0
    );
    CREATE TABLE skill_repos (
        owner TEXT NOT NULL,
        name TEXT NOT NULL,
        branch TEXT NOT NULL DEFAULT 'main',
        enabled BOOLEAN NOT NULL DEFAULT 1,
        PRIMARY KEY (owner, name)
    );
    CREATE TABLE settings (
        key TEXT PRIMARY KEY,
        value TEXT
    );
"#;

#[derive(Debug)]
struct ColumnInfo {
    r#type: String,
    notnull: i64,
    default: Option<String>,
}

fn get_column_info(conn: &Connection, table: &str, column: &str) -> ColumnInfo {
    let mut stmt = conn
        .prepare(&format!("PRAGMA table_info(\"{table}\");"))
        .expect("prepare pragma");
    let mut rows = stmt.query([]).expect("query pragma");
    while let Some(row) = rows.next().expect("read row") {
        let column_name: String = row.get(1).expect("name");
        if column_name.eq_ignore_ascii_case(column) {
            return ColumnInfo {
                r#type: row.get::<_, String>(2).expect("type"),
                notnull: row.get::<_, i64>(3).expect("notnull"),
                default: row.get::<_, Option<String>>(4).ok().flatten(),
            };
        }
    }
    panic!("column {table}.{column} not found");
}

fn normalize_default(default: &Option<String>) -> Option<String> {
    default
        .as_ref()
        .map(|s| s.trim_matches('\'').trim_matches('"').to_string())
}

#[test]
fn deleted_default_skill_repo_is_not_restored() {
    let db = Database::memory().expect("create memory db");

    assert_eq!(db.init_default_skill_repos().expect("initialize repos"), 4);
    for repo in db.get_skill_repos().expect("get initialized repos") {
        db.delete_skill_repo(&repo.owner, &repo.name)
            .expect("delete repo");
    }
    assert!(db.get_skill_repos().expect("get deleted repos").is_empty());

    assert_eq!(
        db.init_default_skill_repos().expect("reinitialize repos"),
        0
    );
    assert!(db.get_skill_repos().expect("get repos").is_empty());
}

#[test]
fn existing_skill_repo_selection_is_not_supplemented() {
    let db = Database::memory().expect("create memory db");
    let default_store = crate::services::skill::SkillStore::default();
    db.save_skill_repo(&default_store.repos[0])
        .expect("save existing repo");

    assert_eq!(db.init_default_skill_repos().expect("initialize repos"), 0);
    assert_eq!(db.get_skill_repos().expect("get repos").len(), 1);
    assert!(db
        .get_bool_flag("default_skill_repos_initialized")
        .expect("get initialized flag"));
}

#[test]
fn migration_v26_to_v27_adds_skill_repo_host() {
    let conn = Connection::open_in_memory().expect("open memory db");
    conn.execute_batch(
        r#"
        CREATE TABLE skills (
            id TEXT PRIMARY KEY,
            name TEXT NOT NULL,
            directory TEXT NOT NULL,
            repo_owner TEXT,
            repo_name TEXT
        );
        INSERT INTO skills (id, name, directory, repo_owner, repo_name)
        VALUES ('owner/repo:demo', 'Demo', 'demo', 'owner', 'repo');

        CREATE TABLE skill_repos (
            owner TEXT NOT NULL, name TEXT NOT NULL, branch TEXT NOT NULL DEFAULT 'main',
            enabled BOOLEAN NOT NULL DEFAULT 1, PRIMARY KEY (owner, name)
        );
        INSERT INTO skill_repos (owner, name, branch, enabled)
        VALUES ('owner', 'repo', 'develop', 0);
        "#,
    )
    .expect("seed v26 skill tables");
    Database::set_user_version(&conn, 26).expect("set user_version=26");

    Database::apply_schema_migrations_on_conn(&conn).expect("apply migrations");

    assert_eq!(
        Database::get_user_version(&conn).expect("version after migration"),
        SCHEMA_VERSION
    );
    // 已有仓库原样保留，主机靠列默认值落成 github.com
    let (host, branch, enabled): (String, String, bool) = conn
        .query_row("SELECT host, branch, enabled FROM skill_repos", [], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?))
        })
        .expect("migrated repo");
    assert_eq!(
        (host.as_str(), branch.as_str(), enabled),
        ("github.com", "develop", false)
    );
    // 已安装的技能不回填：NULL 就按 github.com 读
    let repo_host: Option<String> = conn
        .query_row("SELECT repo_host FROM skills", [], |row| row.get(0))
        .expect("migrated skill");
    assert_eq!(repo_host, None);
}

#[test]
fn personal_metadata_columns_on_fresh_and_current_databases() -> Result<(), AppError> {
    let db = Database::memory()?;
    let conn = db.conn.lock().unwrap();
    conn.execute_batch(
        "INSERT INTO skills (id, name, directory) VALUES ('s', 'demo', 'demo');
         INSERT INTO mcp_servers (id, name, server_config, tags) VALUES ('m', 'demo', '{}', '[\"old\"]');",
    )?;
    let read = || -> rusqlite::Result<(Option<String>, String, Option<String>, String)> {
        conn.query_row(
            "SELECT s.notes, s.tags, m.notes, m.tags FROM skills s CROSS JOIN mcp_servers m",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
    };
    let defaults = (None, "[]".into(), None, r#"["old"]"#.into());
    assert_eq!(read()?, defaults);

    conn.execute_batch(
        "ALTER TABLE skills DROP COLUMN notes;
         ALTER TABLE skills DROP COLUMN tags;
         ALTER TABLE mcp_servers DROP COLUMN notes;",
    )?;
    Database::set_user_version(&conn, SCHEMA_VERSION)?;
    Database::create_tables_on_conn(&conn)?;
    Database::apply_schema_migrations_on_conn(&conn)?;
    assert_eq!(read()?, defaults);

    conn.execute_batch(
        "UPDATE skills SET notes = 'keep', tags = '[\"new\"]';
                        UPDATE mcp_servers SET notes = 'saved';",
    )?;
    Database::apply_schema_migrations_on_conn(&conn)?;
    assert_eq!(
        read()?,
        (
            Some("keep".into()),
            r#"["new"]"#.into(),
            Some("saved".into()),
            r#"["old"]"#.into()
        )
    );
    assert_eq!(Database::get_user_version(&conn)?, SCHEMA_VERSION);
    Ok(())
}

#[test]
fn schema_migration_sets_user_version_when_missing() {
    let conn = Connection::open_in_memory().expect("open memory db");

    Database::create_tables_on_conn(&conn).expect("create tables");
    assert_eq!(
        Database::get_user_version(&conn).expect("read version before"),
        0
    );

    Database::apply_schema_migrations_on_conn(&conn).expect("apply migration");

    assert_eq!(
        Database::get_user_version(&conn).expect("read version after"),
        SCHEMA_VERSION
    );
}

#[test]
fn schema_migration_rejects_future_version() {
    let conn = Connection::open_in_memory().expect("open memory db");
    Database::create_tables_on_conn(&conn).expect("create tables");
    Database::set_user_version(&conn, SCHEMA_VERSION + 1).expect("set future version");

    let err =
        Database::apply_schema_migrations_on_conn(&conn).expect_err("should reject higher version");
    assert!(
        err.to_string().contains("数据库版本过新"),
        "unexpected error: {err}"
    );
}

#[test]
fn schema_migration_adds_missing_columns_for_providers() {
    let conn = Connection::open_in_memory().expect("open memory db");

    // 创建旧版 providers 表，缺少新增列
    conn.execute_batch(LEGACY_SCHEMA_SQL)
        .expect("seed old schema");

    Database::apply_schema_migrations_on_conn(&conn).expect("apply migrations");

    // 验证关键新增列已补齐
    for (table, column) in [
        ("providers", "meta"),
        ("providers", "is_current"),
        ("provider_endpoints", "added_at"),
        ("mcp_servers", "enabled_gemini"),
        ("prompts", "updated_at"),
        ("skills", "installed_at"),
        ("skill_repos", "enabled"),
    ] {
        assert!(
            Database::has_column(&conn, table, column).expect("check column"),
            "{table}.{column} should exist after migration"
        );
    }

    // 验证 meta 列约束保持一致
    let meta = get_column_info(&conn, "providers", "meta");
    assert_eq!(meta.notnull, 1, "meta should be NOT NULL");
    assert_eq!(
        normalize_default(&meta.default).as_deref(),
        Some("{}"),
        "meta default should be '{{}}'"
    );

    assert_eq!(
        Database::get_user_version(&conn).expect("version after migration"),
        SCHEMA_VERSION
    );
}

#[test]
fn schema_migration_aligns_column_defaults_and_types() {
    let conn = Connection::open_in_memory().expect("open memory db");
    conn.execute_batch(LEGACY_SCHEMA_SQL)
        .expect("seed old schema");

    Database::apply_schema_migrations_on_conn(&conn).expect("apply migrations");

    let is_current = get_column_info(&conn, "providers", "is_current");
    assert_eq!(is_current.r#type, "BOOLEAN");
    assert_eq!(is_current.notnull, 1);
    assert_eq!(normalize_default(&is_current.default).as_deref(), Some("0"));

    let tags = get_column_info(&conn, "mcp_servers", "tags");
    assert_eq!(tags.r#type, "TEXT");
    assert_eq!(tags.notnull, 1);
    assert_eq!(normalize_default(&tags.default).as_deref(), Some("[]"));

    let enabled = get_column_info(&conn, "prompts", "enabled");
    assert_eq!(enabled.r#type, "BOOLEAN");
    assert_eq!(enabled.notnull, 1);
    assert_eq!(normalize_default(&enabled.default).as_deref(), Some("1"));

    let installed_at = get_column_info(&conn, "skills", "installed_at");
    assert_eq!(installed_at.r#type, "INTEGER");
    assert_eq!(installed_at.notnull, 1);
    assert_eq!(
        normalize_default(&installed_at.default).as_deref(),
        Some("0")
    );

    let branch = get_column_info(&conn, "skill_repos", "branch");
    assert_eq!(branch.r#type, "TEXT");
    assert_eq!(normalize_default(&branch.default).as_deref(), Some("main"));

    let skill_repo_enabled = get_column_info(&conn, "skill_repos", "enabled");
    assert_eq!(skill_repo_enabled.r#type, "BOOLEAN");
    assert_eq!(skill_repo_enabled.notnull, 1);
    assert_eq!(
        normalize_default(&skill_repo_enabled.default).as_deref(),
        Some("1")
    );
}

#[test]
fn schema_create_tables_include_pricing_model_columns() {
    let conn = Connection::open_in_memory().expect("open memory db");
    Database::create_tables_on_conn(&conn).expect("create tables");

    let multiplier = get_column_info(&conn, "proxy_config", "default_cost_multiplier");
    assert_eq!(multiplier.r#type, "TEXT");
    assert_eq!(multiplier.notnull, 1);
    assert_eq!(normalize_default(&multiplier.default).as_deref(), Some("1"));

    let pricing_source = get_column_info(&conn, "proxy_config", "pricing_model_source");
    assert_eq!(pricing_source.r#type, "TEXT");
    assert_eq!(pricing_source.notnull, 1);
    assert_eq!(
        normalize_default(&pricing_source.default).as_deref(),
        Some("response")
    );

    let request_model = get_column_info(&conn, "proxy_request_logs", "request_model");
    assert_eq!(request_model.r#type, "TEXT");
    assert_eq!(request_model.notnull, 0);
}

#[test]
fn schema_migration_v4_adds_pricing_model_columns() {
    let conn = Connection::open_in_memory().expect("open memory db");
    conn.execute_batch(
        r#"
        CREATE TABLE providers (
            id TEXT NOT NULL,
            app_type TEXT NOT NULL,
            name TEXT NOT NULL,
            settings_config TEXT NOT NULL DEFAULT '{}',
            meta TEXT NOT NULL DEFAULT '{}',
            PRIMARY KEY (id, app_type)
        );
        CREATE TABLE proxy_config (app_type TEXT PRIMARY KEY);
        CREATE TABLE proxy_request_logs (request_id TEXT PRIMARY KEY, model TEXT NOT NULL);
        CREATE TABLE mcp_servers (
            id TEXT PRIMARY KEY,
            name TEXT NOT NULL,
            server_config TEXT NOT NULL,
            enabled_claude INTEGER NOT NULL DEFAULT 0,
            enabled_codex INTEGER NOT NULL DEFAULT 0,
            enabled_gemini INTEGER NOT NULL DEFAULT 0,
            enabled_opencode INTEGER NOT NULL DEFAULT 0
        );
        "#,
    )
    .expect("seed v4 schema");

    Database::set_user_version(&conn, 4).expect("set user_version=4");
    Database::apply_schema_migrations_on_conn(&conn).expect("apply migrations");

    let multiplier = get_column_info(&conn, "proxy_config", "default_cost_multiplier");
    assert_eq!(multiplier.r#type, "TEXT");
    assert_eq!(multiplier.notnull, 1);
    assert_eq!(normalize_default(&multiplier.default).as_deref(), Some("1"));

    let pricing_source = get_column_info(&conn, "proxy_config", "pricing_model_source");
    assert_eq!(pricing_source.r#type, "TEXT");
    assert_eq!(pricing_source.notnull, 1);
    assert_eq!(
        normalize_default(&pricing_source.default).as_deref(),
        Some("response")
    );

    let request_model = get_column_info(&conn, "proxy_request_logs", "request_model");
    assert_eq!(request_model.r#type, "TEXT");
    assert_eq!(request_model.notnull, 0);

    assert_eq!(
        Database::get_user_version(&conn).expect("version after migration"),
        SCHEMA_VERSION
    );
}

#[test]
fn migration_v10_to_v11_rebuilds_rollups_with_request_model_dimension() {
    let conn = Connection::open_in_memory().expect("open memory db");

    // 模拟 v10 形状的 rollup 表（主键不含 request_model）+ 一行历史聚合数据，
    // 以及 v10 形状的明细表（无 pricing_model 列）
    conn.execute_batch(
        r#"
        CREATE TABLE proxy_request_logs (
            request_id TEXT PRIMARY KEY,
            model TEXT NOT NULL,
            request_model TEXT
        );
        CREATE TABLE usage_daily_rollups (
            date TEXT NOT NULL,
            app_type TEXT NOT NULL,
            provider_id TEXT NOT NULL,
            model TEXT NOT NULL,
            request_count INTEGER NOT NULL DEFAULT 0,
            success_count INTEGER NOT NULL DEFAULT 0,
            input_tokens INTEGER NOT NULL DEFAULT 0,
            output_tokens INTEGER NOT NULL DEFAULT 0,
            cache_read_tokens INTEGER NOT NULL DEFAULT 0,
            cache_creation_tokens INTEGER NOT NULL DEFAULT 0,
            total_cost_usd TEXT NOT NULL DEFAULT '0',
            avg_latency_ms INTEGER NOT NULL DEFAULT 0,
            PRIMARY KEY (date, app_type, provider_id, model)
        );
        INSERT INTO usage_daily_rollups
            (date, app_type, provider_id, model, request_count, success_count,
             input_tokens, output_tokens, total_cost_usd, avg_latency_ms)
        VALUES ('2026-05-01', 'claude', 'p1', 'kimi-k2', 7, 7, 1000, 500, '0.07', 120);
        "#,
    )
    .expect("seed v10 rollup table");

    Database::set_user_version(&conn, 10).expect("set user_version=10");
    Database::apply_schema_migrations_on_conn(&conn).expect("apply migrations");

    // 新列存在且 NOT NULL DEFAULT ''
    let request_model = get_column_info(&conn, "usage_daily_rollups", "request_model");
    assert_eq!(request_model.r#type, "TEXT");
    assert_eq!(request_model.notnull, 1);
    let rollup_pricing_model = get_column_info(&conn, "usage_daily_rollups", "pricing_model");
    assert_eq!(rollup_pricing_model.r#type, "TEXT");
    assert_eq!(rollup_pricing_model.notnull, 1);

    // 明细表补上 pricing_model 列（可空，历史行 NULL）
    let pricing_model = get_column_info(&conn, "proxy_request_logs", "pricing_model");
    assert_eq!(pricing_model.r#type, "TEXT");
    assert_eq!(pricing_model.notnull, 0);

    // 历史行保留，request_model 填 ''（未知）
    let (rm, count, input, cost): (String, i64, i64, String) = conn
        .query_row(
            "SELECT request_model, request_count, input_tokens, total_cost_usd
             FROM usage_daily_rollups WHERE model = 'kimi-k2'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .expect("migrated row");
    assert_eq!(rm, "");
    assert_eq!(count, 7);
    assert_eq!(input, 1000);
    assert_eq!(cost, "0.07");

    // 主键包含 request_model：同 model 不同别名可共存
    conn.execute(
        "INSERT INTO usage_daily_rollups
            (date, app_type, provider_id, model, request_model, request_count)
         VALUES ('2026-05-01', 'claude', 'p1', 'kimi-k2', 'claude-sonnet-4-6', 1)",
        [],
    )
    .expect("insert row with same model but different request_model");

    assert_eq!(
        Database::get_user_version(&conn).expect("version after migration"),
        SCHEMA_VERSION
    );
}

#[test]
fn schema_create_tables_repairs_dev_global_profile_marker() {
    let conn = Connection::open_in_memory().expect("open memory db");

    // 模拟跑过未发布开发版的库：user_version 已是 12（迁移不会再跑），
    // 但 current 标记还是全局 key（现按应用分组）
    conn.execute_batch(
        r#"
        CREATE TABLE profiles (
            id TEXT PRIMARY KEY,
            name TEXT NOT NULL,
            payload TEXT NOT NULL,
            sort_order INTEGER,
            created_at INTEGER,
            updated_at INTEGER
        );
        INSERT INTO profiles (id, name, payload) VALUES ('p1', 'Project A', '{}');
        CREATE TABLE settings (key TEXT PRIMARY KEY, value TEXT);
        INSERT INTO settings (key, value) VALUES ('current_profile_id', 'p1');
        "#,
    )
    .expect("seed dev v12 shape");
    Database::set_user_version(&conn, 12).expect("set user_version=12");

    Database::create_tables_on_conn(&conn).expect("create tables should repair marker");

    // 全局 current 标记改名为 claude 组标记，旧 key 删除
    let claude_marker: String = conn
        .query_row(
            "SELECT value FROM settings WHERE key = 'current_profile_id_claude'",
            [],
            |row| row.get(0),
        )
        .expect("scoped current marker");
    assert_eq!(claude_marker, "p1");
    let old_marker: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM settings WHERE key = 'current_profile_id'",
            [],
            |row| row.get(0),
        )
        .expect("count old marker");
    assert_eq!(old_marker, 0);

    // 修复必须幂等：再跑一遍不应破坏已迁移的标记
    Database::create_tables_on_conn(&conn).expect("repair is idempotent");
    let claude_marker: String = conn
        .query_row(
            "SELECT value FROM settings WHERE key = 'current_profile_id_claude'",
            [],
            |row| row.get(0),
        )
        .expect("scoped current marker survives");
    assert_eq!(claude_marker, "p1");
}

#[test]
fn schema_create_tables_repairs_legacy_proxy_config_singleton_to_per_app() {
    let conn = Connection::open_in_memory().expect("open memory db");

    // 模拟测试版 v2：user_version=2，但 proxy_config 仍是单例结构（无 app_type）
    Database::set_user_version(&conn, 2).expect("set user_version");
    conn.execute_batch(
        r#"
        CREATE TABLE proxy_config (
            id INTEGER PRIMARY KEY,
            enabled INTEGER NOT NULL DEFAULT 0,
            listen_address TEXT NOT NULL DEFAULT '127.0.0.1',
            listen_port INTEGER NOT NULL DEFAULT 5000,
            max_retries INTEGER NOT NULL DEFAULT 3,
            request_timeout INTEGER NOT NULL DEFAULT 300,
            enable_logging INTEGER NOT NULL DEFAULT 1,
            target_app TEXT NOT NULL DEFAULT 'claude',
            created_at TEXT NOT NULL DEFAULT (datetime('now')),
            updated_at TEXT NOT NULL DEFAULT (datetime('now'))
        );
        INSERT INTO proxy_config (id, enabled) VALUES (1, 1);
        "#,
    )
    .expect("seed legacy proxy_config");

    Database::create_tables_on_conn(&conn).expect("create tables should repair proxy_config");

    assert!(
        Database::has_column(&conn, "proxy_config", "app_type").expect("check app_type"),
        "proxy_config should be migrated to per-app structure"
    );

    let count: i32 = conn
        .query_row("SELECT COUNT(*) FROM proxy_config", [], |r| r.get(0))
        .expect("count rows");
    assert_eq!(count, 4, "per-app proxy_config should have 4 rows");

    // 新结构下应能按 app_type 查询
    let _: i32 = conn
        .query_row(
            "SELECT COUNT(*) FROM proxy_config WHERE app_type = 'claude'",
            [],
            |r| r.get(0),
        )
        .expect("query by app_type");
}

#[test]
fn migration_from_v3_8_schema_v1_to_current_schema_v3() {
    let conn = Connection::open_in_memory().expect("open memory db");
    conn.execute("PRAGMA foreign_keys = ON;", [])
        .expect("enable foreign keys");

    // 模拟 v3.8.* 用户的数据库（schema v1）
    conn.execute_batch(V3_8_SCHEMA_V1_SQL)
        .expect("seed v3.8 schema v1");
    Database::set_user_version(&conn, 1).expect("set user_version=1");

    // 插入一条旧版 Provider + Skill（用于验证迁移不会破坏既有数据）
    conn.execute(
        "INSERT INTO providers (
            id, app_type, name, settings_config, website_url, category,
            created_at, sort_index, notes, icon, icon_color, meta, is_current
        ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
        params![
            "p1",
            "claude",
            "Test Provider",
            serde_json::to_string(&json!({ "anthropicApiKey": "sk-test" })).unwrap(),
            Option::<String>::None,
            Option::<String>::None,
            Option::<i64>::None,
            Option::<usize>::None,
            Option::<String>::None,
            Option::<String>::None,
            Option::<String>::None,
            "{}",
            1,
        ],
    )
    .expect("seed provider");

    conn.execute(
        "INSERT INTO skills (key, installed, installed_at) VALUES (?1, ?2, ?3)",
        params!["claude:demo-skill", 1, 1700000000i64],
    )
    .expect("seed legacy skill");

    // 按应用启动流程：先 create_tables（补齐新增表），再 apply_schema_migrations（按 user_version 迁移）
    Database::create_tables_on_conn(&conn).expect("create tables");
    Database::apply_schema_migrations_on_conn(&conn).expect("apply migrations");

    assert_eq!(
        Database::get_user_version(&conn).expect("user_version after migration"),
        SCHEMA_VERSION
    );

    // v1 -> v2：providers 新增字段必须补齐
    for column in [
        "cost_multiplier",
        "limit_daily_usd",
        "limit_monthly_usd",
        "provider_type",
        "in_failover_queue",
    ] {
        assert!(
            Database::has_column(&conn, "providers", column).expect("check column"),
            "providers.{column} should exist after migration"
        );
    }

    // 旧 provider 不应丢失，且新增字段应有默认值
    let provider_count: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM providers WHERE id = 'p1' AND app_type = 'claude'",
            [],
            |r| r.get(0),
        )
        .expect("count providers");
    assert_eq!(provider_count, 1);

    let cost_multiplier: String = conn
        .query_row(
            "SELECT cost_multiplier FROM providers WHERE id = 'p1' AND app_type = 'claude'",
            [],
            |r| r.get(0),
        )
        .expect("read cost_multiplier");
    assert_eq!(cost_multiplier, "1.0");

    // v2 -> v3：skills 表重建为统一结构，并设置 pending 标记（后续由启动时扫描文件系统重建数据）
    assert!(
        Database::has_column(&conn, "skills", "enabled_claude").expect("check skills v3 column"),
        "skills table should be migrated to v3 structure"
    );
    assert!(Database::has_column(&conn, "skills", "notes").unwrap());
    assert!(Database::has_column(&conn, "skills", "tags").unwrap());
    let skills_count: i64 = conn
        .query_row("SELECT COUNT(*) FROM skills", [], |r| r.get(0))
        .expect("count skills");
    assert_eq!(skills_count, 0, "skills table should be rebuilt empty");

    let pending: Option<String> = conn
        .query_row(
            "SELECT value FROM settings WHERE key = 'skills_ssot_migration_pending'",
            [],
            |r| r.get(0),
        )
        .ok();
    assert!(
        matches!(pending.as_deref(), Some("true") | Some("1")),
        "skills_ssot_migration_pending should be set after v2->v3 migration"
    );
    let snapshot: Option<String> = conn
        .query_row(
            "SELECT value FROM settings WHERE key = 'skills_ssot_migration_snapshot'",
            [],
            |r| r.get(0),
        )
        .ok();
    let snapshot = snapshot.expect("skills migration snapshot should be recorded");
    let snapshot_rows: serde_json::Value =
        serde_json::from_str(&snapshot).expect("parse skills migration snapshot");
    assert!(
        snapshot_rows
            .as_array()
            .is_some_and(|rows| rows.iter().any(|row| {
                row.get("directory").and_then(|v| v.as_str()) == Some("demo-skill")
                    && row.get("app_type").and_then(|v| v.as_str()) == Some("claude")
            })),
        "skills migration snapshot should preserve legacy app mapping"
    );

    // v3.9+ 新增：proxy_config 三行 seed 必须存在（否则 UI 会查不到默认值）
    let proxy_rows: i64 = conn
        .query_row("SELECT COUNT(*) FROM proxy_config", [], |r| r.get(0))
        .expect("count proxy_config rows");
    assert_eq!(proxy_rows, 5);

    // model_pricing 应具备默认数据（迁移时会 seed）
    let pricing_rows: i64 = conn
        .query_row("SELECT COUNT(*) FROM model_pricing", [], |r| r.get(0))
        .expect("count model_pricing rows");
    assert!(pricing_rows > 0, "model_pricing should be seeded");
}

#[test]
fn json_migration_accepts_minimal_config() {
    // Create minimal valid config for migration
    let mut apps = HashMap::new();
    apps.insert("claude".to_string(), ProviderManager::default());

    let config = MultiAppConfig {
        version: 2,
        apps,
        mcp: Default::default(),
        prompts: Default::default(),
        skills: Default::default(),
        common_config_snippets: Default::default(),
        claude_common_config_snippet: None,
    };

    let db = Database::memory().expect("create memory db");
    let result = db.migrate_from_json(&config);
    assert!(
        result.is_ok(),
        "Migration should succeed with valid config: {result:?}"
    );
}

#[test]
fn json_migration_imports_provider_data() {
    // Create config with actual provider data
    let mut providers = IndexMap::new();
    providers.insert(
        "test-provider".to_string(),
        Provider {
            id: "test-provider".to_string(),
            name: "Test Provider".to_string(),
            settings_config: json!({
                "anthropicApiKey": "sk-test-123",
            }),
            website_url: None,
            category: None,
            created_at: Some(1234567890),
            sort_index: None,
            notes: None,
            meta: None,
            icon: None,
            icon_color: None,
            in_failover_queue: false,
        },
    );

    let manager = ProviderManager {
        providers,
        current: "test-provider".to_string(),
    };

    let mut apps = HashMap::new();
    apps.insert("claude".to_string(), manager);

    let config = MultiAppConfig {
        version: 2,
        apps,
        mcp: Default::default(),
        prompts: Default::default(),
        skills: Default::default(),
        common_config_snippets: Default::default(),
        claude_common_config_snippet: None,
    };

    let db = Database::memory().expect("create memory db");
    let result = db.migrate_from_json(&config);
    assert!(
        result.is_ok(),
        "Migration should succeed with provider data: {result:?}"
    );
    let migrated = db
        .get_all_providers(&AppType::Claude)
        .expect("read providers");
    assert_eq!(migrated["test-provider"].name, "Test Provider");
}

#[test]
fn schema_model_pricing_seeds_gpt_63_astra() {
    let db = Database::memory().expect("create memory db");
    let conn = db.conn.lock().expect("lock conn");
    let price: (String, String, String, String) = conn
        .query_row(
            "SELECT input_cost_per_million, output_cost_per_million,
                    cache_read_cost_per_million, cache_creation_cost_per_million
             FROM model_pricing WHERE model_id = 'gpt-6.3-astra'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .expect("query GPT-6.3 Astra price");
    assert_eq!(
        price,
        (
            "8".to_string(),
            "40".to_string(),
            "0.40".to_string(),
            "10".to_string()
        )
    );
}

#[test]
fn schema_model_pricing_is_seeded_on_init() {
    let db = Database::memory().expect("create memory db");

    let conn = db.conn.lock().expect("lock conn");

    let count: i64 = conn
        .query_row("SELECT COUNT(*) FROM model_pricing", [], |row| row.get(0))
        .expect("count pricing");

    assert!(
        count > 0,
        "模型定价数据应该在初始化时自动填充，实际数量: {}",
        count
    );

    // 验证包含 Claude 模型
    let claude_count: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM model_pricing WHERE model_id LIKE 'claude-%'",
            [],
            |row| row.get(0),
        )
        .expect("check claude");
    assert!(
        claude_count > 0,
        "应该包含 Claude 模型定价，实际数量: {}",
        claude_count
    );

    // 验证包含 GPT 模型
    let gpt_count: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM model_pricing WHERE model_id LIKE 'gpt-%'",
            [],
            |row| row.get(0),
        )
        .expect("check gpt");
    assert!(
        gpt_count > 0,
        "应该包含 GPT 模型定价，实际数量: {}",
        gpt_count
    );

    // 验证包含 Gemini 模型
    let gemini_count: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM model_pricing WHERE model_id LIKE 'gemini-%'",
            [],
            |row| row.get(0),
        )
        .expect("check gemini");
    assert!(
        gemini_count > 0,
        "应该包含 Gemini 模型定价，实际数量: {}",
        gemini_count
    );
}

#[test]
fn model_pricing_repair_restores_deepseek_v4_pro_after_retracted_cutover() {
    let db = Database::memory().expect("create memory db");

    {
        let conn = db.conn.lock().expect("lock conn");
        // v3.20.3 已发货形态：09-11 条目提前把 V4 Pro 推到了 V4.1 Flash 高峰档
        conn.execute(
            "UPDATE model_pricing
             SET input_cost_per_million = '0.3',
                 output_cost_per_million = '1.2',
                 cache_read_cost_per_million = '0.006',
                 cache_creation_cost_per_million = '0'
             WHERE model_id = 'deepseek-v4-pro'",
            [],
        )
        .expect("restore v3.20.3 DeepSeek V4 Pro price");
    }

    // 连跑两次：锁住修回后价格稳定，不会在两档之间来回改写
    for _ in 0..2 {
        db.ensure_model_pricing_seeded()
            .expect("ensure pricing seeded");
    }

    let conn = db.conn.lock().expect("lock conn");
    let price: (String, String, String) = conn
        .query_row(
            "SELECT input_cost_per_million, output_cost_per_million, cache_read_cost_per_million
             FROM model_pricing WHERE model_id = 'deepseek-v4-pro'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .expect("query DeepSeek V4 Pro price");
    assert_eq!(
        price,
        ("1.32".to_string(), "3.96".to_string(), "0.044".to_string())
    );
}

#[test]
fn model_pricing_seed_repairs_known_outdated_builtin_prices() {
    let db = Database::memory().expect("create memory db");

    {
        let conn = db.conn.lock().expect("lock conn");
        conn.execute(
            "UPDATE model_pricing
             SET input_cost_per_million = '1.68',
                 output_cost_per_million = '3.36',
                 cache_read_cost_per_million = '0.14',
                 cache_creation_cost_per_million = '0'
             WHERE model_id = 'deepseek-v4-pro'",
            [],
        )
        .expect("restore old DeepSeek price");
        conn.execute(
            "UPDATE model_pricing
             SET input_cost_per_million = '9',
                 output_cost_per_million = '9',
                 cache_read_cost_per_million = '9',
                 cache_creation_cost_per_million = '0'
             WHERE model_id = 'glm-5.1'",
            [],
        )
        .expect("set custom GLM price");
        // <v3.19 老库形态：cache_write 仍是最初 seed 的 0（07-12 条目才补成 6.25）
        conn.execute(
            "UPDATE model_pricing
             SET input_cost_per_million = '5',
                 output_cost_per_million = '30',
                 cache_read_cost_per_million = '0.50',
                 cache_creation_cost_per_million = '0'
             WHERE model_id = 'gpt-5.6-sol'",
            [],
        )
        .expect("restore pre-v3.19 GPT-5.6 Sol price");
        // 最早 seed 的 M2.5 价（bb7c83c2 时代）
        conn.execute(
            "UPDATE model_pricing
             SET input_cost_per_million = '0.12',
                 output_cost_per_million = '0.95',
                 cache_read_cost_per_million = '0.03',
                 cache_creation_cost_per_million = '0'
             WHERE model_id = 'minimax-m2.5'",
            [],
        )
        .expect("restore oldest MiniMax M2.5 price");
        // 2026-07-31 之前的 V4 Flash 形态（cache_read 尚未修正为 0.0028）
        conn.execute(
            "UPDATE model_pricing
             SET input_cost_per_million = '0.14',
                 output_cost_per_million = '0.28',
                 cache_read_cost_per_million = '0.028',
                 cache_creation_cost_per_million = '0'
             WHERE model_id = 'deepseek-v4-flash'",
            [],
        )
        .expect("restore oldest DeepSeek V4 Flash price");
    }

    db.ensure_model_pricing_seeded()
        .expect("ensure pricing seeded");

    let conn = db.conn.lock().expect("lock conn");
    let deepseek: (String, String, String) = conn
        .query_row(
            "SELECT input_cost_per_million, output_cost_per_million, cache_read_cost_per_million
             FROM model_pricing WHERE model_id = 'deepseek-v4-pro'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .expect("query DeepSeek price");
    // 从远古价 1.68/3.36/0.14 出发要连跳两级才能到位：
    //   1.68/3.36/0.14 →(2026-07 条目)→ 0.435/0.87/0.003625
    //                  →(2026-08-16 峰谷调价条目)→ 1.32/3.96/0.044
    // 这同时锁住了 repair 条目的顺序：新条目必须排在旧条目之后，
    // 否则老库会停在中间价位，本断言即会失败。v3.20.3 错价的修回另见
    // model_pricing_repair_restores_deepseek_v4_pro_after_retracted_cutover。
    assert_eq!(
        deepseek,
        ("1.32".to_string(), "3.96".to_string(), "0.044".to_string())
    );

    let glm: (String, String, String) = conn
        .query_row(
            "SELECT input_cost_per_million, output_cost_per_million, cache_read_cost_per_million
             FROM model_pricing WHERE model_id = 'glm-5.1'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .expect("query GLM price");
    assert_eq!(glm, ("9".to_string(), "9".to_string(), "9".to_string()));

    // 2026-09-06 条目同样依赖顺序：
    //   gpt-5.6-sol  5/30/0.50/0 →(07-12 补 cache_write)→ 5/30/0.50/6.25（12-02 促销结束，
    //   「挂牌→促销」条目已删，停在挂牌价；促销价行的修回见 model_pricing_repair_reverts_expired_promotions）
    //   minimax-m2.5 0.12/0.95/0.03/0 →(0.12→0.15 条目)→ 0.15/… →(09-06 官方价)→ 0.30/1.20/0.03/0.375
    let sol: (String, String, String, String) = conn
        .query_row(
            "SELECT input_cost_per_million, output_cost_per_million,
                    cache_read_cost_per_million, cache_creation_cost_per_million
             FROM model_pricing WHERE model_id = 'gpt-5.6-sol'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .expect("query GPT-5.6 Sol price");
    assert_eq!(
        sol,
        (
            "5".to_string(),
            "30".to_string(),
            "0.50".to_string(),
            "6.25".to_string()
        )
    );
    let m25: (String, String, String, String) = conn
        .query_row(
            "SELECT input_cost_per_million, output_cost_per_million,
                    cache_read_cost_per_million, cache_creation_cost_per_million
             FROM model_pricing WHERE model_id = 'minimax-m2.5'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .expect("query MiniMax M2.5 price");
    assert_eq!(
        m25,
        (
            "0.30".to_string(),
            "1.20".to_string(),
            "0.03".to_string(),
            "0.375".to_string()
        )
    );

    // 2026-09-11 条目是 DeepSeek V4 Flash 链条的第三级，从最老形态出发要连跳三级：
    //   0.14/0.28/0.028 →(2026-07 修 cache_read)→ 0.14/0.28/0.0028
    //                   →(2026-08-16 峰谷调价)→ 0.44/1.32/0.014
    //                   →(2026-09-11 V4.1 Flash 承接)→ 0.3/1.2/0.006
    // 任一条目被挪到前面，老库都会停在中间价位，本断言即失败。
    let flash: (String, String, String, String) = conn
        .query_row(
            "SELECT input_cost_per_million, output_cost_per_million,
                    cache_read_cost_per_million, cache_creation_cost_per_million
             FROM model_pricing WHERE model_id = 'deepseek-v4-flash'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .expect("query DeepSeek V4 Flash price");
    assert_eq!(
        flash,
        (
            "0.3".to_string(),
            "1.2".to_string(),
            "0.006".to_string(),
            "0".to_string()
        )
    );
}

#[test]
fn model_pricing_seed_covers_deepseek_v41_flash_aliases() {
    let db = Database::memory().expect("create memory db");
    let conn = db.conn.lock().expect("lock conn");

    // 官方定价页（2026-09-11）：deepseek-flash 是唯一推荐名，两个 legacy 名仍被接受
    // 但均由 V4.1-Flash 承接并按 Flash 价计费 → 四行同价（本表统一录高峰档）。
    // 查价前缀兜底是 LIKE '{id}-%'，只命中更长的行，任一行缺失都会静默按 0 计费。
    for model_id in [
        "deepseek-flash",
        "deepseek-v4.1-flash",
        "deepseek-v4.1-flash-1017",
        "deepseek-v4.1-flash-1214",
        "deepseek-v4-flash",
        "deepseek-v4-flash-0731",
        "deepseek-v4-flash-vision-exp",
    ] {
        let price: (String, String, String, String) = conn
            .query_row(
                "SELECT input_cost_per_million, output_cost_per_million,
                        cache_read_cost_per_million, cache_creation_cost_per_million
                 FROM model_pricing WHERE model_id = ?1",
                [model_id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )
            .expect("query DeepSeek V4.1 Flash family price");
        assert_eq!(
            price,
            (
                "0.3".to_string(),
                "1.2".to_string(),
                "0.006".to_string(),
                "0".to_string()
            ),
            "{model_id}"
        );
    }
}

#[test]
fn model_pricing_seed_includes_claude_fable_and_mythos_5_2() {
    let db = Database::memory().expect("create memory db");
    let conn = db.conn.lock().expect("lock conn");

    for model_id in ["claude-fable-5-2", "claude-mythos-5-2"] {
        let price: (String, String, String, String) = conn
            .query_row(
                "SELECT input_cost_per_million, output_cost_per_million,
                        cache_read_cost_per_million, cache_creation_cost_per_million
                 FROM model_pricing WHERE model_id = ?1",
                [model_id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )
            .unwrap_or_else(|e| panic!("query {model_id} price: {e}"));

        assert_eq!(
            price,
            (
                "8".to_string(),
                "40".to_string(),
                "0.20".to_string(),
                "10".to_string(),
            ),
            "{model_id}"
        );
    }
}

#[test]
fn model_pricing_seed_includes_claude_5_1_and_standard_sonnet_5_prices() {
    let db = Database::memory().expect("create memory db");
    let conn = db.conn.lock().expect("lock conn");

    for model_id in ["claude-fable-5-1", "claude-mythos-5-1"] {
        let price: (String, String, String, String) = conn
            .query_row(
                "SELECT input_cost_per_million, output_cost_per_million,
                        cache_read_cost_per_million, cache_creation_cost_per_million
                 FROM model_pricing WHERE model_id = ?1",
                [model_id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )
            .expect("query Fable 5.1 family price");
        // 缓存读 0.025x = $0.25，不是 Fable 5 的 $1
        assert_eq!(
            price,
            (
                "10".to_string(),
                "50".to_string(),
                "0.25".to_string(),
                "12.50".to_string(),
            ),
            "{model_id}"
        );
    }

    let sonnet: (String, String, String, String) = conn
        .query_row(
            "SELECT input_cost_per_million, output_cost_per_million,
                    cache_read_cost_per_million, cache_creation_cost_per_million
             FROM model_pricing WHERE model_id = 'claude-sonnet-5'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .expect("query Sonnet 5 price");
    // $2/$10 介绍价已转为正式价（原定 2026-09-01 涨至 $3/$15 取消）
    assert_eq!(
        sonnet,
        (
            "2".to_string(),
            "10".to_string(),
            "0.20".to_string(),
            "2.50".to_string(),
        )
    );
}

#[test]
fn model_pricing_seed_includes_claude_opus_5_5() {
    let db = Database::memory().expect("create memory db");
    let conn = db.conn.lock().expect("lock conn");

    let price: (String, String, String, String) = conn
        .query_row(
            "SELECT input_cost_per_million, output_cost_per_million,
                    cache_read_cost_per_million, cache_creation_cost_per_million
             FROM model_pricing WHERE model_id = 'claude-opus-5-5'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .expect("query Opus 5.5 price");

    // 缓存读 0.05x = $0.20：不是常规 0.1x 的 $0.40，也不是 Opus 5 的 $0.50
    assert_eq!(
        price,
        (
            "4".to_string(),
            "20".to_string(),
            "0.20".to_string(),
            "5".to_string(),
        )
    );
}

#[test]
fn model_pricing_seed_includes_claude_sonnet_5_5_and_haiku_5_5() {
    let db = Database::memory().expect("create memory db");
    let conn = db.conn.lock().expect("lock conn");

    let price_of = |model_id: &str| -> (String, String, String, String) {
        conn.query_row(
            "SELECT input_cost_per_million, output_cost_per_million,
                    cache_read_cost_per_million, cache_creation_cost_per_million
             FROM model_pricing WHERE model_id = ?1",
            [model_id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .unwrap_or_else(|e| panic!("query {model_id} price: {e}"))
    };

    // 缓存读 0.05x = $0.10：不是 Sonnet 5 的 $0.20
    assert_eq!(
        price_of("claude-sonnet-5-5"),
        (
            "2".to_string(),
            "10".to_string(),
            "0.10".to_string(),
            "2.50".to_string(),
        )
    );
    // 10 万 token 以内的标准档
    assert_eq!(
        price_of("claude-haiku-5-5"),
        (
            "0.10".to_string(),
            "0.50".to_string(),
            "0.01".to_string(),
            "0.125".to_string(),
        )
    );
}

#[test]
fn model_pricing_seed_includes_claude_5_6_and_mistral_5() {
    let db = Database::memory().expect("create memory db");
    let conn = db.conn.lock().expect("lock conn");

    for (model_id, expected) in [
        ("claude-opus-5-6", ["4", "20", "0.20", "5"]),
        ("claude-sonnet-5-6", ["2", "10", "0.10", "2.50"]),
        ("mistral-5-flash", ["0.21", "0.60", "0.025", "0"]),
        ("mistral-5-0-flash", ["0.21", "0.60", "0.025", "0"]),
        ("mistral-5-nano", ["0.105", "0.30", "0.0125", "0"]),
        ("mistral-5-0-nano", ["0.105", "0.30", "0.0125", "0"]),
    ] {
        let price: [String; 4] = conn
            .query_row(
                "SELECT input_cost_per_million, output_cost_per_million,
                        cache_read_cost_per_million, cache_creation_cost_per_million
                 FROM model_pricing WHERE model_id = ?1",
                [model_id],
                |row| Ok([row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?]),
            )
            .unwrap_or_else(|e| panic!("query {model_id} price: {e}"));
        assert_eq!(price, expected, "{model_id}");
    }
}

#[test]
fn model_pricing_refresh_finishes_old_repair_chains_and_preserves_custom_prices() {
    let db = Database::memory().expect("create memory db");
    {
        let conn = db.conn.lock().unwrap();
        conn.execute_batch(
            "UPDATE model_pricing SET input_cost_per_million = '0.09',
                output_cost_per_million = '0.29', cache_read_cost_per_million = '0.009',
                cache_creation_cost_per_million = '0' WHERE model_id = 'mimo-v2.5';
             UPDATE model_pricing SET input_cost_per_million = '9.99' WHERE model_id = 'o3-mini';",
        )
        .unwrap();
    }
    db.ensure_model_pricing_seeded().unwrap();
    for _ in 0..2 {
        {
            let conn = db.conn.lock().unwrap();
            let output: String = conn
                .query_row(
                    "SELECT output_cost_per_million FROM model_pricing WHERE model_id = 'mimo-v2.5'",
                    [],
                    |row| row.get(0),
                )
                .unwrap();
            assert_eq!(output, "0.28");
            let custom: String = conn
                .query_row(
                    "SELECT input_cost_per_million FROM model_pricing WHERE model_id = 'o3-mini'",
                    [],
                    |row| row.get(0),
                )
                .unwrap();
            assert_eq!(custom, "9.99");
        }
        db.ensure_model_pricing_seeded().unwrap();
    }
}

#[test]
fn model_pricing_2026_12_15_audit_seeds_and_repairs_old_prices() {
    type Price = (String, String, String, String);
    fn price(db: &Database, model_id: &str) -> Price {
        let conn = db.conn.lock().expect("lock conn");
        conn.query_row(
            "SELECT input_cost_per_million, output_cost_per_million,
                    cache_read_cost_per_million, cache_creation_cost_per_million
             FROM model_pricing WHERE model_id = ?1",
            [model_id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .unwrap_or_else(|e| panic!("query {model_id} price: {e}"))
    }
    fn set_price(db: &Database, model_id: &str, p: [&str; 4]) {
        let conn = db.conn.lock().expect("lock conn");
        let changed = conn
            .execute(
                "UPDATE model_pricing SET input_cost_per_million = ?2,
                    output_cost_per_million = ?3, cache_read_cost_per_million = ?4,
                    cache_creation_cost_per_million = ?5 WHERE model_id = ?1",
                rusqlite::params![model_id, p[0], p[1], p[2], p[3]],
            )
            .expect("set price");
        assert_eq!(changed, 1, "{model_id}");
    }
    let owned = |p: [&str; 4]| -> Price {
        let [a, b, c, d] = p.map(str::to_string);
        (a, b, c, d)
    };

    let db = Database::memory().expect("create memory db");
    for (model_id, expected) in [
        ("mistral-large-4", ["0.70", "2.10", "0.07", "0"]),
        ("minimax-m4-highspeed", ["1.60", "6.20", "0.10", "0"]),
        ("step-5", ["1.00", "2.70", "0.10", "0"]),
    ] {
        assert_eq!(price(&db, model_id), owned(expected), "{model_id}");
    }

    // 每个曾随正式版写入的旧价都要能走到新价，含缓存列还是 0 的最早形态
    for (model_id, old, expected) in [
        (
            "qwen3.6-plus",
            ["0.325", "1.95", "0", "0"],
            ["0.50", "3", "0.05", "0.625"],
        ),
        (
            "qwen3.6-plus",
            ["0.325", "1.95", "0.065", "0"],
            ["0.50", "3", "0.05", "0.625"],
        ),
        (
            "qwen3.5-plus",
            ["0.26", "1.56", "0", "0"],
            ["0.40", "2.40", "0.04", "0.50"],
        ),
        (
            "qwen3.5-plus",
            ["0.26", "1.56", "0.052", "0"],
            ["0.40", "2.40", "0.04", "0.50"],
        ),
        (
            "qwen3.6-flash",
            ["0.1875", "1.125", "0.0375", "0"],
            ["0.25", "1.50", "0.025", "0.3125"],
        ),
        (
            "qwen3-coder-flash",
            ["0.195", "0.975", "0", "0"],
            ["0.30", "1.50", "0.06", "0.375"],
        ),
        (
            "qwen3-coder-flash",
            ["0.195", "0.975", "0.039", "0"],
            ["0.30", "1.50", "0.06", "0.375"],
        ),
        (
            "qwen3.7-max",
            ["2.50", "7.50", "0.25", "0"],
            ["2.50", "7.50", "0.50", "3.125"],
        ),
        (
            "qwen3.7-plus",
            ["0.40", "1.60", "0.08", "0"],
            ["0.40", "1.60", "0.08", "0.50"],
        ),
        (
            "step-5-preview",
            ["0.98", "2.80", "0.05", "0"],
            ["1.00", "2.70", "0.10", "0"],
        ),
        (
            "step-5-preview",
            ["0.98", "2.80", "0.10", "0"],
            ["1.00", "2.70", "0.10", "0"],
        ),
        (
            "step-3.7-flash",
            ["0.19", "1.13", "0.04", "0"],
            ["0.20", "1.15", "0.04", "0"],
        ),
    ] {
        assert_eq!(price(&db, model_id), owned(expected), "{model_id} seed");
        set_price(&db, model_id, old);
        // 跑两遍：结果须稳定，不能来回改写
        for _ in 0..2 {
            db.ensure_model_pricing_seeded().expect("repair pricing");
            assert_eq!(
                price(&db, model_id),
                owned(expected),
                "{model_id} from {old:?}"
            );
        }
    }

    // 用户手填的价格不动
    let custom = ["0.325", "1.95", "0.01", "0"];
    set_price(&db, "qwen3.6-plus", custom);
    db.ensure_model_pricing_seeded().expect("repair pricing");
    assert_eq!(price(&db, "qwen3.6-plus"), owned(custom));
}

#[test]
fn model_pricing_seed_includes_qwen4_max() {
    let db = Database::memory().expect("create memory db");
    let conn = db.conn.lock().expect("lock conn");

    let price: (String, String, String, String) = conn
        .query_row(
            "SELECT input_cost_per_million, output_cost_per_million,
                    cache_read_cost_per_million, cache_creation_cost_per_million
             FROM model_pricing WHERE model_id = 'qwen4-max'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .expect("query Qwen4 Max price");

    assert_eq!(
        price,
        (
            "1.50".to_string(),
            "4.50".to_string(),
            "0.075".to_string(),
            "1.875".to_string(),
        )
    );
}

#[test]
fn model_pricing_seed_includes_gpt_6_astra() {
    let db = Database::memory().expect("create memory db");
    let conn = db.conn.lock().expect("lock conn");

    let price: (String, String, String, String) = conn
        .query_row(
            "SELECT input_cost_per_million, output_cost_per_million,
                    cache_read_cost_per_million, cache_creation_cost_per_million
             FROM model_pricing WHERE model_id = 'gpt-6-astra'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .expect("query GPT-6 Astra price");

    assert_eq!(
        price,
        (
            "10".to_string(),
            "50".to_string(),
            "1".to_string(),
            "12.5".to_string(),
        )
    );
}

#[test]
fn model_pricing_seed_includes_glm_5_3_flash() {
    let db = Database::memory().expect("create memory db");
    let conn = db.conn.lock().expect("lock conn");

    let price: (String, String, String, String) = conn
        .query_row(
            "SELECT input_cost_per_million, output_cost_per_million,
                    cache_read_cost_per_million, cache_creation_cost_per_million
             FROM model_pricing WHERE model_id = 'glm-5.3-flash'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .expect("query GLM-5.3-Flash price");

    assert_eq!(
        price,
        (
            "0.15".to_string(),
            "0.50".to_string(),
            "0.03".to_string(),
            "0".to_string(),
        )
    );
}

#[test]
fn model_pricing_seed_includes_gemini_4_neon() {
    let db = Database::memory().expect("create memory db");
    let conn = db.conn.lock().expect("lock conn");

    let price: (String, String, String, String) = conn
        .query_row(
            "SELECT input_cost_per_million, output_cost_per_million,
                    cache_read_cost_per_million, cache_creation_cost_per_million
             FROM model_pricing WHERE model_id = 'gemini-4-neon'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .expect("query Gemini 4 Neon price");

    assert_eq!(
        price,
        (
            "3.00".to_string(),
            "15.00".to_string(),
            "0.15".to_string(),
            "0".to_string(),
        )
    );
}

#[test]
fn model_pricing_repair_reverts_expired_promotions() {
    // 2026-12-02：GPT-5.6 Sol 促销价、Gemini 4 Argon / Carbon 介绍价到期，gemini-2.5-pro 停用后按
    // 3.8 Flash 计费。老库里停在旧价的行应被改回；用户手改过的行（这里是 gpt-5.6-low）不动。
    let db = Database::memory().expect("create memory db");
    let set = |conn: &rusqlite::Connection, id: &str, p: [&str; 4]| {
        conn.execute(
            "UPDATE model_pricing
             SET input_cost_per_million = ?2,
                 output_cost_per_million = ?3,
                 cache_read_cost_per_million = ?4,
                 cache_creation_cost_per_million = ?5
             WHERE model_id = ?1",
            rusqlite::params![id, p[0], p[1], p[2], p[3]],
        )
        .expect("set old price");
    };
    {
        let conn = db.conn.lock().expect("lock conn");
        for id in ["gpt-5.6-sol", "gpt-5.6", "gpt-5.6-high"] {
            set(&conn, id, ["4", "20", "0.40", "5"]);
        }
        set(&conn, "gpt-5.6-low", ["3", "18", "0.30", "4"]);
        for id in ["gemini-4-argon", "gemini-4-carbon"] {
            set(&conn, id, ["2.00", "10.00", "0.10", "0"]);
        }
        set(&conn, "gemini-2.5-pro", ["1.25", "10", "0.125", "0"]);
    }

    // 跑两次：确认 repair 条目之间不会来回改（旧的「挂牌→促销」条目若还在，就会跟新条目互相覆盖）
    db.ensure_model_pricing_seeded()
        .expect("ensure pricing seeded");
    db.ensure_model_pricing_seeded()
        .expect("ensure pricing seeded again");

    let conn = db.conn.lock().expect("lock conn");
    let get = |id: &str| -> (String, String, String, String) {
        conn.query_row(
            "SELECT input_cost_per_million, output_cost_per_million,
                    cache_read_cost_per_million, cache_creation_cost_per_million
             FROM model_pricing WHERE model_id = ?1",
            [id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .expect("query price")
    };
    let owned = |p: [&str; 4]| {
        (
            p[0].to_string(),
            p[1].to_string(),
            p[2].to_string(),
            p[3].to_string(),
        )
    };
    for id in ["gpt-5.6-sol", "gpt-5.6", "gpt-5.6-high"] {
        assert_eq!(get(id), owned(["5", "30", "0.50", "6.25"]), "{id}");
    }
    assert_eq!(get("gpt-5.6-low"), owned(["3", "18", "0.30", "4"]));
    for id in ["gemini-4-argon", "gemini-4-carbon"] {
        assert_eq!(get(id), owned(["4.00", "20.00", "0.20", "0"]), "{id}");
    }
    assert_eq!(get("gemini-2.5-pro"), owned(["0.75", "3.75", "0.075", "0"]));
}

#[test]
fn model_pricing_seed_includes_gemini_4_argon() {
    let db = Database::memory().expect("create memory db");
    let conn = db.conn.lock().expect("lock conn");

    let price: (String, String, String, String) = conn
        .query_row(
            "SELECT input_cost_per_million, output_cost_per_million,
                    cache_read_cost_per_million, cache_creation_cost_per_million
             FROM model_pricing WHERE model_id = 'gemini-4-argon'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .expect("query Gemini 4 Argon price");

    assert_eq!(
        price,
        (
            "4.00".to_string(),
            "20.00".to_string(),
            "0.20".to_string(),
            "0".to_string(),
        )
    );
}

#[test]
fn model_pricing_seed_includes_gemini_4_carbon() {
    let db = Database::memory().expect("create memory db");
    let conn = db.conn.lock().expect("lock conn");

    let price: (String, String, String, String) = conn
        .query_row(
            "SELECT input_cost_per_million, output_cost_per_million,
                    cache_read_cost_per_million, cache_creation_cost_per_million
             FROM model_pricing WHERE model_id = 'gemini-4-carbon'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .expect("query Gemini 4 Carbon price");

    assert_eq!(
        price,
        (
            "4.00".to_string(),
            "20.00".to_string(),
            "0.20".to_string(),
            "0".to_string(),
        )
    );
}

#[test]
fn model_pricing_seed_includes_gemini_helium() {
    let db = Database::memory().expect("create memory db");
    let conn = db.conn.lock().expect("lock conn");

    let price: (String, String, String, String) = conn
        .query_row(
            "SELECT input_cost_per_million, output_cost_per_million,
                    cache_read_cost_per_million, cache_creation_cost_per_million
             FROM model_pricing WHERE model_id = 'gemini-helium'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .expect("query Gemini Helium price");

    assert_eq!(
        price,
        (
            "1.50".to_string(),
            "7.50".to_string(),
            "0.075".to_string(),
            "0".to_string(),
        )
    );
}

#[test]
fn model_pricing_seed_includes_gemini_3_8_flash() {
    let db = Database::memory().expect("create memory db");
    let conn = db.conn.lock().expect("lock conn");

    let price: (String, String, String, String) = conn
        .query_row(
            "SELECT input_cost_per_million, output_cost_per_million,
                    cache_read_cost_per_million, cache_creation_cost_per_million
             FROM model_pricing WHERE model_id = 'gemini-3.8-flash'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .expect("query Gemini 3.8 Flash price");

    assert_eq!(
        price,
        (
            "0.75".to_string(),
            "3.75".to_string(),
            "0.075".to_string(),
            "0".to_string(),
        )
    );
}

#[test]
fn model_pricing_seed_repairs_sonnet_5_list_price_but_keeps_custom_price() {
    let db = Database::memory().expect("create memory db");

    {
        let conn = db.conn.lock().expect("lock conn");
        // 旧 seed 按 list 价录入的行 → 应被修正
        conn.execute(
            "UPDATE model_pricing
             SET input_cost_per_million = '3',
                 output_cost_per_million = '15',
                 cache_read_cost_per_million = '0.30',
                 cache_creation_cost_per_million = '3.75'
             WHERE model_id = 'claude-sonnet-5'",
            [],
        )
        .expect("restore old Sonnet 5 list price");
    }

    db.ensure_model_pricing_seeded()
        .expect("ensure pricing seeded");

    {
        let conn = db.conn.lock().expect("lock conn");
        let sonnet: (String, String, String, String) = conn
            .query_row(
                "SELECT input_cost_per_million, output_cost_per_million,
                        cache_read_cost_per_million, cache_creation_cost_per_million
                 FROM model_pricing WHERE model_id = 'claude-sonnet-5'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )
            .expect("query repaired Sonnet 5 price");
        assert_eq!(
            sonnet,
            (
                "2".to_string(),
                "10".to_string(),
                "0.20".to_string(),
                "2.50".to_string(),
            )
        );

        // 用户手改过的价（不匹配旧 seed 值）不动
        conn.execute(
            "UPDATE model_pricing
             SET input_cost_per_million = '9',
                 output_cost_per_million = '9',
                 cache_read_cost_per_million = '9',
                 cache_creation_cost_per_million = '9'
             WHERE model_id = 'claude-sonnet-5'",
            [],
        )
        .expect("set custom Sonnet 5 price");
    }

    db.ensure_model_pricing_seeded()
        .expect("ensure pricing seeded again");

    let conn = db.conn.lock().expect("lock conn");
    let custom: (String, String, String, String) = conn
        .query_row(
            "SELECT input_cost_per_million, output_cost_per_million,
                    cache_read_cost_per_million, cache_creation_cost_per_million
             FROM model_pricing WHERE model_id = 'claude-sonnet-5'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .expect("query custom Sonnet 5 price");
    assert_eq!(
        custom,
        (
            "9".to_string(),
            "9".to_string(),
            "9".to_string(),
            "9".to_string(),
        )
    );
}

#[test]
fn ensure_incremental_auto_vacuum_rebuilds_existing_file_db() {
    let temp = NamedTempFile::new().expect("create temp db file");
    let path = temp.path().to_path_buf();

    let conn = Connection::open(&path).expect("open temp db");
    conn.execute("PRAGMA auto_vacuum = NONE;", [])
        .expect("set none auto_vacuum");
    Database::create_tables_on_conn(&conn).expect("create tables");

    assert_eq!(
        Database::get_auto_vacuum_mode(&conn).expect("auto_vacuum before rebuild"),
        0,
        "existing file db should start with NONE auto_vacuum"
    );

    let rebuilt =
        Database::ensure_incremental_auto_vacuum_on_conn(&conn).expect("enable incremental mode");
    assert!(rebuilt, "existing db should require rebuild via VACUUM");
    drop(conn);

    let reopened = Connection::open(&path).expect("reopen temp db");
    assert_eq!(
        Database::get_auto_vacuum_mode(&reopened).expect("auto_vacuum after rebuild"),
        2,
        "file db should persist INCREMENTAL auto_vacuum after VACUUM rebuild"
    );
}

fn vacuum_fixture() -> (NamedTempFile, Mutex<Connection>) {
    let temp = NamedTempFile::new().expect("create temp db file");
    let conn = Connection::open(temp.path()).expect("open temp db");
    conn.execute_batch("PRAGMA page_size = 4096; PRAGMA auto_vacuum = INCREMENTAL;")
        .expect("set page size and incremental auto_vacuum");
    Database::configure_connection(&conn).expect("enable WAL");
    conn.execute_batch(
        "CREATE TABLE bulk (payload BLOB);
         WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 2400)
         INSERT INTO bulk SELECT zeroblob(4096) FROM n;
         DELETE FROM bulk WHERE rowid > 1000;",
    )
    .expect("leave both free pages and live rows");
    assert!(freelist_count(&conn) > 2 * VACUUM_BATCH_PAGES);
    (temp, Mutex::new(conn))
}

fn freelist_count(conn: &Connection) -> u32 {
    conn.query_row("PRAGMA freelist_count", [], |row| row.get(0))
        .unwrap()
}

#[test]
fn incremental_vacuum_reclaims_entire_freelist() {
    let (temp, shared) = vacuum_fixture();
    let observer = Connection::open(temp.path()).unwrap();
    let initial = freelist_count(&observer);
    let mut previous = initial;

    Database::incremental_vacuum_in_batches(&shared, || {
        let conn = shared
            .try_lock()
            .expect("yield the connection between batches");
        let remaining = freelist_count(&conn);
        assert_eq!(previous - remaining, VACUUM_BATCH_PAGES);
        assert_eq!(
            freelist_count(&observer),
            remaining,
            "batch must be committed"
        );
        previous = remaining;
    })
    .unwrap();

    assert!(previous < initial, "expected at least one handoff");
    assert_eq!(freelist_count(&observer), 0);
    let kept: u32 = observer
        .query_row("SELECT count(*) FROM bulk", [], |row| row.get(0))
        .unwrap();
    assert_eq!(kept, 1000);
}

#[test]
fn incremental_vacuum_limits_each_pass_and_resumes_after_reopen() {
    let (temp, shared) = vacuum_fixture();
    Database::incremental_vacuum_in_batches(&shared, || {
        let conn = shared.try_lock().expect("allow writes between batches");
        conn.execute("DELETE FROM bulk", []).unwrap();
    })
    .unwrap();
    drop(shared);

    let reopened = Connection::open(temp.path()).unwrap();
    assert!(freelist_count(&reopened) > 0, "do not chase new deletions");
    let shared = Mutex::new(reopened);
    Database::incremental_vacuum_in_batches(&shared, || {}).unwrap();
    assert_eq!(freelist_count(&shared.lock().unwrap()), 0);
}

/// v22 已随 v4.0.19 发布：从它升级必须补上 `mcp_servers.enabled_omp`，否则读 MCP 列表报
/// `no such column`。Skills 没有 omp 列（启用状态按原生目录现算）。
#[test]
fn migration_v22_to_v23_adds_enabled_omp_to_mcp_servers_only() {
    let conn = Connection::open_in_memory().expect("open memory db");
    Database::create_tables_on_conn(&conn).expect("create tables");
    conn.execute_batch("ALTER TABLE mcp_servers DROP COLUMN enabled_omp;")
        .expect("rewind mcp_servers to v22 shape");
    conn.execute(
        "INSERT INTO mcp_servers (id, name, server_config, enabled_pi) VALUES ('mcp-1', 'm', '{}', 1)",
        [],
    )
    .expect("seed mcp row");
    Database::set_user_version(&conn, 22).expect("set user_version=22");

    Database::apply_schema_migrations_on_conn(&conn).expect("apply migrations");

    assert_eq!(Database::get_user_version(&conn).unwrap(), SCHEMA_VERSION);
    assert!(Database::has_column(&conn, "mcp_servers", "enabled_omp").unwrap());
    assert!(!Database::has_column(&conn, "skills", "enabled_omp").unwrap());
    let (pi, omp): (i64, i64) = conn
        .query_row(
            "SELECT enabled_pi, enabled_omp FROM mcp_servers WHERE id = 'mcp-1'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .expect("read mcp row");
    assert_eq!((pi, omp), (1, 0));
}
// The companion case is genuinely new installation: no existing DB means
// there is no user data to protect, even when backups/ is obstructed.
#[test]
#[serial_test::serial]
fn pre_migration_backup_gate_allows_brand_new_database() -> Result<(), AppError> {
    struct RestoreTestHome(Option<std::ffi::OsString>);
    impl Drop for RestoreTestHome {
        fn drop(&mut self) {
            match &self.0 {
                Some(value) => std::env::set_var("CC_SWITCH_TEST_HOME", value),
                None => std::env::remove_var("CC_SWITCH_TEST_HOME"),
            }
        }
    }
    let temp = tempfile::tempdir().expect("synthetic new-install home");
    let _restore = RestoreTestHome(std::env::var_os("CC_SWITCH_TEST_HOME"));
    std::env::set_var("CC_SWITCH_TEST_HOME", temp.path());
    let config_dir = crate::config::get_app_config_dir();
    assert!(config_dir.starts_with(temp.path()));
    std::fs::create_dir_all(&config_dir).expect("make synthetic config");
    let backup_dir = config_dir.join("backups");
    std::fs::write(&backup_dir, b"synthetic directory obstruction").expect("block backups");
    let db_path = config_dir.join("cc-switch.db");
    assert!(
        !db_path.exists(),
        "fixture must represent a new installation"
    );
    let db = Database::init()?;
    drop(db);
    let conn = Connection::open(&db_path)?;
    assert_eq!(Database::get_user_version(&conn)?, SCHEMA_VERSION);
    assert_eq!(
        std::fs::read(&backup_dir).expect("unchanged obstruction"),
        b"synthetic directory obstruction"
    );
    Ok(())
}

// An existing unversioned SQLite file can contain real legacy records.
// Treat it differently from a genuinely new install when deciding whether
// a failed pre-migration backup may block startup.
#[test]
#[serial_test::serial]
fn pre_migration_backup_failure_guards_existing_unversioned_database() -> Result<(), AppError> {
    struct RestoreTestHome(Option<std::ffi::OsString>);
    impl Drop for RestoreTestHome {
        fn drop(&mut self) {
            match &self.0 {
                Some(value) => std::env::set_var("CC_SWITCH_TEST_HOME", value),
                None => std::env::remove_var("CC_SWITCH_TEST_HOME"),
            }
        }
    }
    let temp = tempfile::tempdir().expect("synthetic pre-migration home");
    let _restore = RestoreTestHome(std::env::var_os("CC_SWITCH_TEST_HOME"));
    std::env::set_var("CC_SWITCH_TEST_HOME", temp.path());
    let config_dir = crate::config::get_app_config_dir();
    assert!(config_dir.starts_with(temp.path()));
    std::fs::create_dir_all(&config_dir).expect("make synthetic config");
    let db_path = config_dir.join("cc-switch.db");
    let conn = Connection::open(&db_path)?;
    Database::create_tables_on_conn(&conn)?;
    conn.execute(
        "INSERT INTO mcp_servers (id, name, server_config) VALUES (?1, ?2, ?3)",
        params!["legacy-v0-sentinel", "unversioned", "{}"],
    )?;
    // SQLite defaults user_version to 0: no explicit PRAGMA write.
    assert_eq!(Database::get_user_version(&conn)?, 0);
    drop(conn);

    let backup_dir = config_dir.join("backups");
    std::fs::write(&backup_dir, b"synthetic directory obstruction").expect("block backup");
    let attempted = Database::init();
    assert!(
        attempted.is_err(),
        "existing unversioned DB must not upgrade without a backup"
    );
    let conn = Connection::open(&db_path)?;
    assert_eq!(Database::get_user_version(&conn)?, 0);
    let unchanged: String = conn.query_row(
        "SELECT name FROM mcp_servers WHERE id = 'legacy-v0-sentinel'",
        [],
        |row| row.get(0),
    )?;
    assert_eq!(unchanged, "unversioned");
    drop(conn);

    std::fs::remove_file(&backup_dir).expect("clear synthetic obstruction");
    let upgraded = Database::init()?;
    drop(upgraded);
    let conn = Connection::open(&db_path)?;
    assert_eq!(Database::get_user_version(&conn)?, SCHEMA_VERSION);
    let preserved: String = conn.query_row(
        "SELECT name FROM mcp_servers WHERE id = 'legacy-v0-sentinel'",
        [],
        |row| row.get(0),
    )?;
    assert_eq!(preserved, "unversioned");
    drop(conn);
    let mut saw_v0_snapshot = false;
    for entry in std::fs::read_dir(&backup_dir).expect("backups after successful upgrade") {
        let path = entry.expect("backup entry").path();
        if path.extension().is_some_and(|ext| ext == "db") {
            let backup = Connection::open(path)?;
            if Database::get_user_version(&backup)? == 0 {
                saw_v0_snapshot = true;
            }
        }
    }
    assert!(
        saw_v0_snapshot,
        "recoverable v0 snapshot must exist before migration"
    );
    Ok(())
}

// An installed v23 database must not be upgraded to v24 unless a readable
// pre-migration backup is secured. Both phases use only synthetic data.
#[test]
#[serial_test::serial]
fn pre_migration_backup_failure_preserves_database_until_safe_retry() -> Result<(), AppError> {
    struct RestoreTestHome(Option<std::ffi::OsString>);
    impl Drop for RestoreTestHome {
        fn drop(&mut self) {
            match &self.0 {
                Some(value) => std::env::set_var("CC_SWITCH_TEST_HOME", value),
                None => std::env::remove_var("CC_SWITCH_TEST_HOME"),
            }
        }
    }

    let temp = tempfile::tempdir().expect("isolated test home");
    let _restore = RestoreTestHome(std::env::var_os("CC_SWITCH_TEST_HOME"));
    std::env::set_var("CC_SWITCH_TEST_HOME", temp.path());
    let config_dir = crate::config::get_app_config_dir();
    assert!(
        config_dir.starts_with(temp.path()),
        "must never use real user home"
    );
    std::fs::create_dir_all(&config_dir).expect("create synthetic config dir");
    let db_path = config_dir.join("cc-switch.db");

    // Published v23 fixture: the new v24 DSH columns have not been created.
    let conn = Connection::open(&db_path)?;
    Database::create_tables_on_conn(&conn)?;
    conn.execute_batch("ALTER TABLE mcp_servers DROP COLUMN enabled_dsh; ALTER TABLE skills DROP COLUMN enabled_dsh;")?;
    conn.execute(
        "INSERT INTO mcp_servers (id, name, server_config) VALUES (?1, ?2, ?3)",
        params!["synthetic-provider", "synthetic", "{}"],
    )?;
    Database::set_user_version(&conn, 23)?;
    drop(conn);

    // A regular file at the backup path deterministically makes mkdir fail.
    let backup_dir = config_dir.join("backups");
    std::fs::write(&backup_dir, b"synthetic directory obstruction").expect("set up backup failure");
    let attempted = Database::init();
    assert!(
        attempted.is_err(),
        "upgrading without a recoverable pre-migration backup must fail closed"
    );

    let conn = Connection::open(&db_path)?;
    assert_eq!(
        Database::get_user_version(&conn)?,
        23,
        "failed backup must leave schema version unchanged"
    );
    assert!(Database::has_column(&conn, "mcp_servers", "enabled_omp")?);
    assert!(!Database::has_column(&conn, "mcp_servers", "enabled_dsh")?);
    assert!(!Database::has_column(&conn, "skills", "enabled_dsh")?);
    let sentinel: String = conn.query_row(
        "SELECT name FROM mcp_servers WHERE id = 'synthetic-provider'",
        [],
        |row| row.get(0),
    )?;
    assert_eq!(sentinel, "synthetic");
    drop(conn);

    // Remove only the synthetic obstruction. A verified backup must then
    // allow the migration, preserving user rows and the pre-upgrade snapshot.
    std::fs::remove_file(&backup_dir).expect("clear synthetic obstruction");
    let upgraded = Database::init()?;
    drop(upgraded);
    let conn = Connection::open(&db_path)?;
    assert_eq!(Database::get_user_version(&conn)?, SCHEMA_VERSION);
    assert!(Database::has_column(&conn, "mcp_servers", "enabled_omp")?);
    assert!(Database::has_column(&conn, "mcp_servers", "enabled_dsh")?);
    assert!(Database::has_column(&conn, "skills", "enabled_dsh")?);
    let preserved: String = conn.query_row(
        "SELECT name FROM mcp_servers WHERE id = 'synthetic-provider'",
        [],
        |row| row.get(0),
    )?;
    assert_eq!(preserved, "synthetic");

    // The startup auto-vacuum path may create a later post-upgrade backup
    // too. Require at least one original v23 snapshot, not that an arbitrary
    // directory iteration entry is necessarily the pre-migration snapshot.
    let mut found_pre_migration = false;
    for entry in std::fs::read_dir(&backup_dir).expect("verified backup directory") {
        let path = entry.expect("backup directory entry").path();
        if path.extension().is_none_or(|ext| ext != "db") {
            continue;
        }
        let saved = Connection::open(&path)?;
        if Database::get_user_version(&saved)? == 23 {
            assert!(Database::has_column(&saved, "mcp_servers", "enabled_omp")?);
            assert!(!Database::has_column(&saved, "mcp_servers", "enabled_dsh")?);
            assert!(!Database::has_column(&saved, "skills", "enabled_dsh")?);
            found_pre_migration = true;
        }
    }
    assert!(
        found_pre_migration,
        "at least one readable pre-upgrade v23 database backup must remain"
    );
    Ok(())
}

// Retrying cannot repair a damaged database, so the user must be able to
// upgrade without the backup.
#[test]
#[serial_test::serial]
fn pre_migration_backup_failure_can_be_skipped_for_a_damaged_database() -> Result<(), AppError> {
    let _home = crate::test_support::TempUserHome::new();
    let config_dir = crate::config::get_app_config_dir();
    std::fs::create_dir_all(&config_dir).expect("create config dir");
    let db_path = config_dir.join("cc-switch.db");
    {
        let conn = Connection::open(&db_path)?;
        Database::create_tables_on_conn(&conn)?;
        conn.execute(
            "INSERT INTO mcp_servers (id, name, server_config) VALUES ('kept', 'kept', '{}')",
            [],
        )?;
        // A NULL in a NOT NULL column makes `PRAGMA quick_check` fail.
        conn.execute_batch(
            "CREATE TABLE damaged (value TEXT);
             INSERT INTO damaged VALUES (NULL);
             PRAGMA writable_schema = ON;
             UPDATE sqlite_master SET sql = 'CREATE TABLE damaged (value TEXT NOT NULL)'
             WHERE name = 'damaged';",
        )?;
        Database::set_user_version(&conn, SCHEMA_VERSION - 1)?;
    }

    for _ in 0..2 {
        assert!(matches!(
            Database::init(),
            Err(AppError::PreMigrationBackup(_))
        ));
        let conn = Connection::open(&db_path)?;
        assert_eq!(Database::get_user_version(&conn)?, SCHEMA_VERSION - 1);
    }

    drop(Database::init_allowing_failed_backup()?);
    let conn = Connection::open(&db_path)?;
    assert_eq!(Database::get_user_version(&conn)?, SCHEMA_VERSION);
    let kept: i64 = conn.query_row(
        "SELECT COUNT(*) FROM mcp_servers WHERE id = 'kept'",
        [],
        |row| row.get(0),
    )?;
    assert_eq!(kept, 1);
    Ok(())
}

#[test]
fn migration_v23_to_v24_adds_dsh_flags_without_changing_omp_or_skill_state() {
    let conn = Connection::open_in_memory().expect("open memory db");
    Database::create_tables_on_conn(&conn).expect("create tables");
    conn.execute_batch(
        "ALTER TABLE mcp_servers DROP COLUMN enabled_dsh;
         ALTER TABLE skills DROP COLUMN enabled_dsh;
         ALTER TABLE mcp_servers DROP COLUMN enabled_copilot;
         ALTER TABLE skills DROP COLUMN enabled_copilot;
         ALTER TABLE mcp_servers DROP COLUMN enabled_codebuddy;
         ALTER TABLE skills DROP COLUMN enabled_codebuddy;
         INSERT INTO mcp_servers (id, name, server_config, enabled_omp)
         VALUES ('shared', 'Shared MCP', '{}', 1);
         INSERT INTO skills (id, name, directory, enabled_kimi)
         VALUES ('skill', 'Skill', 'skill', 1);",
    )
    .expect("seed v23 database");
    Database::set_user_version(&conn, 23).expect("set user_version=23");

    Database::apply_schema_migrations_on_conn(&conn).expect("upgrade v23 database");
    assert_eq!(Database::get_user_version(&conn).unwrap(), SCHEMA_VERSION);
    let mcp_flags: (bool, bool) = conn
        .query_row(
            "SELECT enabled_omp, enabled_dsh FROM mcp_servers WHERE id = 'shared'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .expect("read migrated MCP flags");
    let skill_flags: (bool, bool) = conn
        .query_row(
            "SELECT enabled_kimi, enabled_dsh FROM skills WHERE id = 'skill'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .expect("read migrated skill flags");
    assert_eq!(mcp_flags, (true, false));
    assert_eq!(skill_flags, (true, false));

    conn.execute("UPDATE mcp_servers SET enabled_dsh = 1", [])
        .unwrap();
    Database::apply_schema_migrations_on_conn(&conn).expect("reopen migrated database");
    assert!(conn
        .query_row("SELECT enabled_dsh FROM mcp_servers", [], |row| row
            .get::<_, bool>(0))
        .unwrap());
}

#[test]
fn migration_from_v24_adds_copilot_and_workbuddy_flags_without_changing_dsh_state() {
    let conn = Connection::open_in_memory().expect("open memory db");
    Database::create_tables_on_conn(&conn).expect("create tables");
    conn.execute_batch(
        "ALTER TABLE mcp_servers DROP COLUMN enabled_copilot;
         ALTER TABLE skills DROP COLUMN enabled_copilot;
         ALTER TABLE mcp_servers DROP COLUMN enabled_workbuddy;
         ALTER TABLE skills DROP COLUMN enabled_workbuddy;
         ALTER TABLE mcp_servers DROP COLUMN enabled_codebuddy;
         ALTER TABLE skills DROP COLUMN enabled_codebuddy;
         INSERT INTO mcp_servers (id, name, server_config, enabled_dsh)
         VALUES ('shared', 'Shared MCP', '{}', 1);
         INSERT INTO skills (id, name, directory, enabled_dsh)
         VALUES ('skill', 'Skill', 'skill', 1);",
    )
    .expect("seed v24 database");
    Database::set_user_version(&conn, 24).expect("set user_version=24");

    Database::apply_schema_migrations_on_conn(&conn).expect("upgrade v24 database");
    // v24 → v25（Copilot）→ v26（WorkBuddy）
    assert_eq!(Database::get_user_version(&conn).unwrap(), SCHEMA_VERSION);
    for table in ["mcp_servers", "skills"] {
        let flags: (bool, bool, bool, bool) = conn
            .query_row(
                &format!(
                    "SELECT enabled_dsh, enabled_copilot, enabled_workbuddy, enabled_codebuddy FROM {table}"
                ),
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )
            .expect("read migrated flags");
        assert_eq!(flags, (true, false, false, false), "{table}");
    }

    conn.execute("UPDATE skills SET enabled_copilot = 1", [])
        .unwrap();
    Database::apply_schema_migrations_on_conn(&conn).expect("reopen migrated database");
    assert!(conn
        .query_row("SELECT enabled_copilot FROM skills", [], |row| row
            .get::<_, bool>(0))
        .unwrap());
}

#[test]
fn fresh_install_has_dsh_copilot_and_workbuddy_flags_at_current_version() {
    // 与 Database::init 的全新安装路径一致：先建表，再从 user_version=0 跑迁移。
    let conn = Connection::open_in_memory().expect("open memory db");
    Database::create_tables_on_conn(&conn).expect("create tables");
    Database::apply_schema_migrations_on_conn(&conn).expect("apply migrations");
    assert_eq!(Database::get_user_version(&conn).unwrap(), SCHEMA_VERSION);
    for table in ["mcp_servers", "skills"] {
        for column in [
            "enabled_dsh",
            "enabled_copilot",
            "enabled_workbuddy",
            "enabled_codebuddy",
        ] {
            assert!(
                Database::has_column(&conn, table, column).expect("inspect column"),
                "{table}.{column} missing on fresh install"
            );
        }
    }
}

#[test]
fn recovers_after_a_panic_poisons_the_connection_lock() {
    let db = std::sync::Arc::new(Database::memory().expect("memory db"));
    db.set_setting("kept", "1").expect("seed");

    let poisoner = std::sync::Arc::clone(&db);
    let joined = std::thread::spawn(move || {
        let conn = poisoner.conn.lock().expect("lock conn");
        conn.execute_batch("BEGIN; INSERT INTO settings (key, value) VALUES ('lost', '1');")
            .expect("open transaction");
        panic!("task panics while holding the lock");
    })
    .join();
    assert!(joined.is_err());
    assert!(db.conn.is_poisoned());

    // 中毒后仍能读写，半截事务被回滚
    assert_eq!(
        db.get_setting("kept")
            .expect("read after poison")
            .as_deref(),
        Some("1")
    );
    assert_eq!(db.get_setting("lost").expect("read after poison"), None);
    db.set_setting("after", "1").expect("write after poison");
    assert!(!db.conn.is_poisoned());
}

#[test]
fn keeps_the_lock_poisoned_when_rollback_fails() {
    use rusqlite::hooks::{AuthAction, AuthContext, Authorization, TransactionOperation};
    let db = std::sync::Arc::new(Database::memory().expect("memory db"));

    let poisoner = std::sync::Arc::clone(&db);
    let joined = std::thread::spawn(move || {
        let conn = poisoner.conn.lock().expect("lock conn");
        conn.execute_batch("BEGIN").expect("open transaction");
        conn.authorizer(Some(|ctx: AuthContext<'_>| match ctx.action {
            AuthAction::Transaction {
                operation: TransactionOperation::Rollback,
            } => Authorization::Deny,
            _ => Authorization::Allow,
        }));
        panic!("task panics while holding the lock");
    })
    .join();
    assert!(joined.is_err());

    assert!(db.get_setting("kept").is_err());
    assert!(db.conn.is_poisoned());
}

#[tokio::test]
async fn proxy_dao_calls_survive_a_poisoned_lock() {
    let db = std::sync::Arc::new(Database::memory().expect("memory db"));
    db.set_proxy_flags_sync(&AppType::Claude, true, true)
        .expect("set flags");
    let mut proxy = db.get_global_proxy_config().await.expect("set port");
    proxy.listen_port = 25721;
    db.update_global_proxy_config(proxy)
        .await
        .expect("set port");

    // 每次调用前都重新毒化，确保每个调用点自己完成恢复
    let poison = || {
        let poisoner = std::sync::Arc::clone(&db);
        let joined = std::thread::spawn(move || {
            let _conn = poisoner.conn.lock().expect("lock conn");
            panic!("task panics while holding the lock");
        })
        .join();
        assert!(joined.is_err());
        assert!(db.conn.is_poisoned());
    };

    poison();
    db.set_proxy_flags_sync(&AppType::Claude, true, false)
        .expect("set flags after poison");
    poison();
    assert_eq!(
        db.get_proxy_flags_sync(&AppType::Claude),
        (true, false),
        "get_proxy_flags_sync after poison"
    );
    poison();
    assert_eq!(
        db.get_proxy_client_endpoint_sync().1,
        25721,
        "get_proxy_client_endpoint_sync after poison"
    );
    poison();
    db.set_pricing_model_source(&AppType::Claude, "request")
        .await
        .expect("set pricing source after poison");
    assert_eq!(
        db.get_pricing_model_source(&AppType::Claude)
            .await
            .expect("read pricing source"),
        "request"
    );
}

/// 早期开发版把 enabled_codebuddy 记作 v27，库里没有上游 v26→v27 的 GitLab 列；
/// 升到 v28 要把它们补上，并保留已有的 codebuddy 开关。
#[test]
fn migration_from_dev_v27_fills_skill_repo_host_and_keeps_codebuddy_flag() {
    let conn = Connection::open_in_memory().expect("open memory db");
    conn.execute_batch(
        r#"
        CREATE TABLE mcp_servers (id TEXT PRIMARY KEY, enabled_workbuddy BOOLEAN NOT NULL DEFAULT 0, enabled_codebuddy BOOLEAN NOT NULL DEFAULT 0);
        CREATE TABLE skills (id TEXT PRIMARY KEY, enabled_workbuddy BOOLEAN NOT NULL DEFAULT 0, enabled_codebuddy BOOLEAN NOT NULL DEFAULT 0);
        CREATE TABLE skill_repos (owner TEXT NOT NULL, name TEXT NOT NULL, PRIMARY KEY (owner, name));
        INSERT INTO mcp_servers (id, enabled_codebuddy) VALUES ('m', 1);
        INSERT INTO skills (id, enabled_codebuddy) VALUES ('s', 1);
        INSERT INTO skill_repos (owner, name) VALUES ('o', 'r');
        "#,
    )
    .expect("seed dev v27 database");
    Database::set_user_version(&conn, 27).expect("set user_version=27");

    Database::apply_schema_migrations_on_conn(&conn).expect("upgrade dev v27 database");
    assert_eq!(Database::get_user_version(&conn).unwrap(), SCHEMA_VERSION);

    for table in ["mcp_servers", "skills"] {
        let enabled: bool = conn
            .query_row(
                &format!("SELECT enabled_codebuddy FROM {table}"),
                [],
                |row| row.get(0),
            )
            .expect("read codebuddy flag");
        assert!(enabled, "{table}");
    }
    let repo_host: Option<String> = conn
        .query_row("SELECT repo_host FROM skills", [], |row| row.get(0))
        .expect("skills.repo_host exists");
    assert_eq!(repo_host, None);
    let host: String = conn
        .query_row("SELECT host FROM skill_repos", [], |row| row.get(0))
        .expect("skill_repos.host exists");
    assert_eq!(host, "github.com");
}

#[test]
fn proxy_config_rebuild_fills_nulls_left_in_legacy_rows() {
    // #10558：旧库 proxy_config 的列里有空值，v29 -> v30 重建表时原样拷进 NOT NULL 的新表，
    // 整次迁移回滚、应用起不来。拷贝时要用列默认值兜底。
    let conn = Connection::open_in_memory().expect("open memory db");
    conn.execute_batch(
        r#"
        CREATE TABLE proxy_config (
            app_type TEXT PRIMARY KEY CHECK (app_type IN ('claude','codex','gemini','grokbuild')),
            proxy_enabled INTEGER,
            listen_address TEXT,
            listen_port INTEGER,
            enable_logging INTEGER,
            enabled INTEGER,
            auto_failover_enabled INTEGER,
            max_retries INTEGER,
            streaming_first_byte_timeout INTEGER,
            streaming_idle_timeout INTEGER,
            non_streaming_timeout INTEGER,
            circuit_failure_threshold INTEGER,
            circuit_success_threshold INTEGER,
            circuit_timeout_seconds INTEGER,
            circuit_error_rate_threshold REAL,
            circuit_min_requests INTEGER,
            default_cost_multiplier TEXT,
            pricing_model_source TEXT,
            live_takeover_active INTEGER,
            created_at TEXT,
            updated_at TEXT
        );
        INSERT INTO proxy_config (app_type, max_retries) VALUES ('claude', 5);
        "#,
    )
    .expect("seed v29 proxy_config with nulls");
    Database::set_user_version(&conn, 29).expect("set user_version=29");

    Database::apply_schema_migrations_on_conn(&conn).expect("upgrade v29 database");
    assert_eq!(Database::get_user_version(&conn).unwrap(), SCHEMA_VERSION);

    let (multiplier, source, port, retries): (String, String, i64, i64) = conn
        .query_row(
            "SELECT default_cost_multiplier, pricing_model_source, listen_port, max_retries
             FROM proxy_config WHERE app_type = 'claude'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .expect("read migrated claude row");
    assert_eq!(multiplier, "1");
    assert_eq!(source, "response");
    assert_eq!(port, 15721);
    assert_eq!(retries, 5, "non-null values are kept");
    let agy_rows: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM proxy_config WHERE app_type = 'agy'",
            [],
            |row| row.get(0),
        )
        .expect("count agy rows");
    assert_eq!(agy_rows, 1);
}
