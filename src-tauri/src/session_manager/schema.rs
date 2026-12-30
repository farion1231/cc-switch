//! 会话索引库的表结构声明与加列式迁移（spec「设计 4」的「版本策略（两层）」）。
//!
//! 第一层是格式版本（`user_version`，即 `search::INDEX_VERSION`），只在正文索引的格式变化
//! 时加一。第二层在这里：其余改动（新增列、表、索引、`index_state` 的 key）不动格式版本，
//! 只在下面的 [`SCHEMA`] 清单里加一项。写连接打开时检测缺了什么并补上，只读路径遇到缺列
//! 按默认值读。为了让新旧程序在同一格式版本下共用一个库，以后的改动必须遵守：
//!
//! - 新增的列必须可空或带默认值；不改名、不删除、不改类型、不改主键——需要这些就升格式版本
//! - 所有 SQL 都写明列名，不用 `SELECT *`，不按位置插入
//! - 更新已有行时只更新自己认识的列（冲突时更新，不整行替换），不认识的列保持原值
//! - 库里有本程序不认识的列、表、`index_state` key 时照常读写已知部分，不删除、不重置
//!
//! FTS 虚拟表不能加列，它们的结构一变就是格式变化，所以清单里不列它们的列。

use rusqlite::Connection;

/// 一张本程序认识的表。
#[derive(Clone, Copy)]
pub(super) struct KnownTable {
    pub name: &'static str,
    /// 建表语句（`CREATE … IF NOT EXISTS`），不含索引
    pub create: &'static str,
    /// 已知列，按建表语句里的顺序；虚拟表为空
    pub columns: &'static [KnownColumn],
    /// 这张表上的已知索引
    pub indexes: &'static [KnownIndex],
    /// 属于正文索引：格式版本更低时删掉按当前格式重建；其余表保留
    pub content: bool,
}

/// 一个已知列。
#[derive(Clone, Copy)]
pub(super) struct KnownColumn {
    pub name: &'static str,
    /// `ALTER TABLE … ADD COLUMN` 用的列定义（类型与约束）。新增的列必须可空或带默认值
    pub definition: &'static str,
    /// 只读路径遇到这一列缺失时用来代替它的 SQL 表达式
    pub default: &'static str,
}

/// 一个已知索引。
#[derive(Clone, Copy)]
pub(super) struct KnownIndex {
    pub name: &'static str,
    pub create: &'static str,
}

/// 当前正文索引的收录范围，1 表示同时索引工具摘要和子代理，0 表示仅主会话正文。
pub(super) const CONTENT_EXTENDED: &str = "content_extended";

/// `index_state` 里「最近一次正文同步完整结束的时间」；正文被清空或重建时删除。
pub(super) const CONTENT_SYNCED_AT: &str = "content_synced_at";

/// `index_state` 里「最近一次完整同步里被跳过的来源数」；与 `content_synced_at` 一起写入、一起删除。
pub(super) const CONTENT_SKIPPED_SOURCES: &str = "content_skipped_sources";

/// `index_state` 里「最近一次完整同步所用的扫描里，这个来源扫描不完整」的 key 前缀，后面接来源 id，
/// 值恒为 1；与 `content_synced_at` 一起整组替换、一起删除。
pub(super) const CONTENT_INCOMPLETE_PROVIDER: &str = "content_incomplete_provider:";

/// `index_state` 里「正文处于批量建库中」（性能 spec「设计 1」），值恒为 1。一轮正文同步开始时
/// 正文为空就写入，某一轮完整结束、整理完才删除，所以中途停下或崩溃后下一轮接着按批量模式做；
/// 正文被清空或重建时与 `content_synced_at` 一起删除。
pub(super) const CONTENT_BULK_PENDING: &str = "content_bulk_pending";

const fn column(
    name: &'static str,
    definition: &'static str,
    default: &'static str,
) -> KnownColumn {
    KnownColumn {
        name,
        definition,
        default,
    }
}

/// 当前格式的全部表，按建表顺序。
pub(super) static SCHEMA: &[KnownTable] = &[
    // 会话列表元数据：不受「搜索消息正文」开关控制
    KnownTable {
        name: "session_meta",
        create: "CREATE TABLE IF NOT EXISTS session_meta (
                 provider_id     TEXT NOT NULL,
                 session_id      TEXT NOT NULL,
                 source_path     TEXT NOT NULL DEFAULT '',
                 title           TEXT,
                 summary         TEXT,
                 project_dir     TEXT,
                 created_at      INTEGER,
                 last_active_at  INTEGER,
                 resume_command  TEXT,
                 list_modified_ns INTEGER,
                 list_len         INTEGER,
                 PRIMARY KEY (provider_id, session_id, source_path)
             ) WITHOUT ROWID;",
        columns: &[
            column("provider_id", "TEXT NOT NULL", "NULL"),
            column("session_id", "TEXT NOT NULL", "NULL"),
            column("source_path", "TEXT NOT NULL DEFAULT ''", "''"),
            column("title", "TEXT", "NULL"),
            column("summary", "TEXT", "NULL"),
            column("project_dir", "TEXT", "NULL"),
            column("created_at", "INTEGER", "NULL"),
            column("last_active_at", "INTEGER", "NULL"),
            column("resume_command", "TEXT", "NULL"),
            column("list_modified_ns", "INTEGER", "NULL"),
            column("list_len", "INTEGER", "NULL"),
        ],
        indexes: &[
            KnownIndex {
                name: "session_meta_source",
                create: "CREATE INDEX IF NOT EXISTS session_meta_source
                 ON session_meta (provider_id, source_path);",
            },
            KnownIndex {
                name: "session_meta_active",
                create:
                    "CREATE INDEX IF NOT EXISTS session_meta_active ON session_meta (last_active_at DESC);",
            },
        ],
        content: false,
    },
    // 正文来源与正文指纹；子来源另记父会话与 agent 标识（spec「设计 3」）
    KnownTable {
        name: "indexed_sources",
        create: "CREATE TABLE IF NOT EXISTS indexed_sources (
                 id INTEGER PRIMARY KEY,
                 provider_id TEXT NOT NULL,
                 source_path TEXT NOT NULL,
                 modified_ns INTEGER,
                 len INTEGER NOT NULL,
                 parent_path TEXT,
                 agent TEXT,
                 UNIQUE (provider_id, source_path)
             );",
        columns: &[
            column("id", "INTEGER", "NULL"),
            column("provider_id", "TEXT NOT NULL", "NULL"),
            column("source_path", "TEXT NOT NULL", "NULL"),
            column("modified_ns", "INTEGER", "NULL"),
            column("len", "INTEGER NOT NULL", "NULL"),
            // 子来源（子代理转录）才有值：父会话的 source_path 与 回读子转录用的标识
            column("parent_path", "TEXT", "NULL"),
            column("agent", "TEXT", "NULL"),
        ],
        indexes: &[KnownIndex {
            name: "indexed_sources_parent",
            create: "CREATE INDEX IF NOT EXISTS indexed_sources_parent
                 ON indexed_sources (provider_id, parent_path)
                 WHERE parent_path IS NOT NULL;",
        }],
        content: true,
    },
    // 正文只存一份原文；id 与两张 FTS 表的 rowid 相同
    KnownTable {
        name: "message_body",
        create: "CREATE TABLE IF NOT EXISTS message_body (
                 id   INTEGER PRIMARY KEY,
                 role TEXT NOT NULL,
                 text TEXT NOT NULL
             );",
        columns: &[
            column("id", "INTEGER", "NULL"),
            column("role", "TEXT NOT NULL", "NULL"),
            column("text", "TEXT NOT NULL", "NULL"),
        ],
        indexes: &[],
        content: true,
    },
    // contentless：只建倒排，不存 normalized
    KnownTable {
        name: "message_text",
        create: "CREATE VIRTUAL TABLE IF NOT EXISTS message_text USING fts5(
                 normalized, content='', contentless_delete=1,
                 tokenize='trigram case_sensitive 1');",
        columns: &[],
        indexes: &[],
        content: true,
    },
    KnownTable {
        name: "message_short",
        create: "CREATE VIRTUAL TABLE IF NOT EXISTS message_short USING fts5(
                 grams, content='', contentless_delete=1, detail=none, tokenize='ascii');",
        columns: &[],
        indexes: &[],
        content: true,
    },
    // 范围 tool：主会话的工具行（spec「设计 1」「设计 4」）；定义与 message_* 只差表名
    KnownTable {
        name: "tool_body",
        create: "CREATE TABLE IF NOT EXISTS tool_body (
                 id   INTEGER PRIMARY KEY,
                 role TEXT NOT NULL,
                 text TEXT NOT NULL
             );",
        columns: &[
            column("id", "INTEGER", "NULL"),
            column("role", "TEXT NOT NULL", "NULL"),
            column("text", "TEXT NOT NULL", "NULL"),
        ],
        indexes: &[],
        content: true,
    },
    KnownTable {
        name: "tool_text",
        create: "CREATE VIRTUAL TABLE IF NOT EXISTS tool_text USING fts5(
                 normalized, content='', contentless_delete=1,
                 tokenize='trigram case_sensitive 1');",
        columns: &[],
        indexes: &[],
        content: true,
    },
    KnownTable {
        name: "tool_short",
        create: "CREATE VIRTUAL TABLE IF NOT EXISTS tool_short USING fts5(
                 grams, content='', contentless_delete=1, detail=none, tokenize='ascii');",
        columns: &[],
        indexes: &[],
        content: true,
    },
    // 范围 agent：子代理转录的正文行；定义与 message_* 只差表名
    KnownTable {
        name: "agent_body",
        create: "CREATE TABLE IF NOT EXISTS agent_body (
                 id   INTEGER PRIMARY KEY,
                 role TEXT NOT NULL,
                 text TEXT NOT NULL
             );",
        columns: &[
            column("id", "INTEGER", "NULL"),
            column("role", "TEXT NOT NULL", "NULL"),
            column("text", "TEXT NOT NULL", "NULL"),
        ],
        indexes: &[],
        content: true,
    },
    KnownTable {
        name: "agent_text",
        create: "CREATE VIRTUAL TABLE IF NOT EXISTS agent_text USING fts5(
                 normalized, content='', contentless_delete=1,
                 tokenize='trigram case_sensitive 1');",
        columns: &[],
        indexes: &[],
        content: true,
    },
    KnownTable {
        name: "agent_short",
        create: "CREATE VIRTUAL TABLE IF NOT EXISTS agent_short USING fts5(
                 grams, content='', contentless_delete=1, detail=none, tokenize='ascii');",
        columns: &[],
        indexes: &[],
        content: true,
    },
    // 库内状态；不认识的 key 一律忽略、不删除
    KnownTable {
        name: "index_state",
        create: "CREATE TABLE IF NOT EXISTS index_state (
                 key TEXT PRIMARY KEY,
                 value INTEGER NOT NULL
             ) WITHOUT ROWID;",
        columns: &[
            column("key", "TEXT", "NULL"),
            column("value", "INTEGER NOT NULL", "NULL"),
        ],
        indexes: &[],
        content: false,
    },
];

/// 库里缺少的已知表、列、索引。
pub(super) struct Missing<'a> {
    pub tables: Vec<&'a KnownTable>,
    pub columns: Vec<(&'a KnownTable, &'a KnownColumn)>,
    pub indexes: Vec<&'a KnownIndex>,
}

impl Missing<'_> {
    pub fn is_empty(&self) -> bool {
        self.tables.is_empty() && self.columns.is_empty() && self.indexes.is_empty()
    }
}

fn exists(conn: &Connection, kind: &str, name: &str) -> rusqlite::Result<bool> {
    conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = ?1 AND name = ?2)",
        [kind, name],
        |row| row.get(0),
    )
}

/// 库里有没有这张表（含虚拟表）。
pub(super) fn table_exists(conn: &Connection, name: &str) -> rusqlite::Result<bool> {
    exists(conn, "table", name)
}

fn column_names(conn: &Connection, table: &str) -> rusqlite::Result<Vec<String>> {
    let mut stmt = conn.prepare("SELECT name FROM pragma_table_info(?1)")?;
    let names = stmt.query_map([table], |row| row.get(0))?;
    names.collect()
}

fn has_column(present: &[String], column: &KnownColumn) -> bool {
    present
        .iter()
        .any(|name| name.eq_ignore_ascii_case(column.name))
}

/// 用 `PRAGMA table_info` 与 `sqlite_master` 找出 `schema` 里库中还没有的表、列、索引。只读。
pub(super) fn missing<'a>(
    conn: &Connection,
    schema: &'a [KnownTable],
) -> rusqlite::Result<Missing<'a>> {
    let mut missing = Missing {
        tables: Vec::new(),
        columns: Vec::new(),
        indexes: Vec::new(),
    };
    for table in schema {
        if table_exists(conn, table.name)? {
            let present = column_names(conn, table.name)?;
            for column in table.columns {
                if !has_column(&present, column) {
                    missing.columns.push((table, column));
                }
            }
        } else {
            missing.tables.push(table);
        }
        for index in table.indexes {
            if !exists(conn, "index", index.name)? {
                missing.indexes.push(index);
            }
        }
    }
    Ok(missing)
}

/// 补上缺的表、列、索引。由调用方开写事务、持写入租约。
pub(super) fn add_missing(conn: &Connection, missing: &Missing<'_>) -> rusqlite::Result<()> {
    for table in &missing.tables {
        conn.execute_batch(table.create)?;
    }
    for (table, column) in &missing.columns {
        conn.execute_batch(&format!(
            "ALTER TABLE {} ADD COLUMN {} {}",
            table.name, column.name, column.definition
        ))?;
    }
    for index in &missing.indexes {
        conn.execute_batch(index.create)?;
    }
    Ok(())
}

/// 删掉 `schema` 里属于正文索引的表（格式版本更低时重建用）；其余表原样保留。
/// 由调用方开写事务、持写入租约。
pub(super) fn drop_content_tables(
    conn: &Connection,
    schema: &[KnownTable],
) -> rusqlite::Result<()> {
    for table in schema.iter().rev().filter(|table| table.content) {
        conn.execute_batch(&format!("DROP TABLE IF EXISTS {}", table.name))?;
    }
    Ok(())
}

fn quote(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

/// 删掉库里的全部视图与表（损坏后的库内重建用），包括本程序不认识的。
/// 先删虚拟表，它们的影子表随之删除。由调用方开写事务、持写入租约。
pub(super) fn drop_everything(conn: &Connection) -> rusqlite::Result<()> {
    let objects: Vec<(String, String, bool)> = {
        let mut stmt = conn.prepare(
            "SELECT type, name, coalesce(sql LIKE 'CREATE VIRTUAL TABLE%', 0) FROM sqlite_master
             WHERE type IN ('table', 'view') AND name NOT LIKE 'sqlite_%'",
        )?;
        let rows = stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?;
        rows.collect::<rusqlite::Result<_>>()?
    };
    for (kind, name, _) in objects.iter().filter(|(kind, _, _)| kind == "view") {
        conn.execute_batch(&format!(
            "DROP {} IF EXISTS {}",
            kind.to_uppercase(),
            quote(name)
        ))?;
    }
    for (_, name, _) in objects
        .iter()
        .filter(|(kind, _, virt)| kind == "table" && *virt)
    {
        conn.execute_batch(&format!("DROP TABLE IF EXISTS {}", quote(name)))?;
    }
    for (_, name, _) in objects
        .iter()
        .filter(|(kind, _, virt)| kind == "table" && !*virt)
    {
        conn.execute_batch(&format!("DROP TABLE IF EXISTS {}", quote(name)))?;
    }
    Ok(())
}

/// 只读路径读一张已知表时用的列清单：库里有的列照常取，缺的列用默认值代替
/// （`NULL AS title` 这样），列的顺序与 `table.columns` 相同。表本身不存在时返回 `None`，
/// 由调用方按「没有数据」处理。不改动库。
pub(super) fn select_list(
    conn: &Connection,
    table: &KnownTable,
) -> rusqlite::Result<Option<String>> {
    if !table_exists(conn, table.name)? {
        return Ok(None);
    }
    let present = column_names(conn, table.name)?;
    let list: Vec<String> = table
        .columns
        .iter()
        .map(|column| {
            if has_column(&present, column) {
                column.name.to_string()
            } else {
                format!("{} AS {}", column.default, column.name)
            }
        })
        .collect();
    Ok(Some(list.join(", ")))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 清单里的列与建表语句一致：新建的库不缺任何东西，列的名字和顺序与 table_info 相同
    #[test]
    fn known_columns_match_the_create_statements() {
        let conn = Connection::open_in_memory().unwrap();
        let before = missing(&conn, SCHEMA).unwrap();
        assert_eq!(before.tables.len(), SCHEMA.len());
        add_missing(&conn, &before).unwrap();
        assert!(missing(&conn, SCHEMA).unwrap().is_empty());
        for table in SCHEMA.iter().filter(|table| !table.columns.is_empty()) {
            let names: Vec<&str> = table.columns.iter().map(|column| column.name).collect();
            assert_eq!(
                column_names(&conn, table.name).unwrap(),
                names,
                "{}",
                table.name
            );
            assert_eq!(
                select_list(&conn, table).unwrap().unwrap(),
                names.join(", "),
                "{}",
                table.name
            );
        }
    }
}
