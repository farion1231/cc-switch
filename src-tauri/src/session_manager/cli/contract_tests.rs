//! 契约一致性：给 Agent 的文档 `docs/agent-skills/cc-switch-sessions/` 下的 `SKILL.md`（工作流与
//! 精简档字段）与 `reference.md`（完整参数、`--full` 才有的字段、`sync`、错误细节）合起来是 JSON
//! 契约的权威来源（D95），这里保证它们与 golden 文件、代码里的 `SCHEMA_VERSION` 不走样。
//!
//! 做法：读 `golden/` 下的每个文件（JSON 或逐行的 JSONL），取出所有字段名，要求每个字段名出现在
//! 两个文件之一的对应小节的表格行的第一列里；精简档 golden（文件名不含 `_full`、不以 `sync` 或
//! `error_` 开头）里的字段必须出现在 `SKILL.md` 里；`error_*.json` 里的 `error.code` 取值要出现在
//! 错误码表的第二列里；文档声明的 `schemaVersion`（在 `SKILL.md`）要等于代码常量；`SKILL.md` 不超过
//! [`SKILL_MAX_BYTES`]。字段名按小节核对，是为了让 `sessions`、`truncated` 这类在几个输出里同名的
//! 字段，在其中一处被删掉时也能发现。
//!
//! 两档输出（默认精简、`--full` 完整）：文件名含 `_full` 的 golden 是 `--full` 档，其余是精简档。
//! 表头里有 `Default` 与 `` `--full` `` 两列的表是分档的表，这两列写 `no` 表示该档不输出，写别的
//! （`yes` 或出现条件）表示输出。分档的表双向核对：
//!
//! - golden 里的字段，在文档里要有一行列出它，且这一行在该档不是 `no`；
//! - 文档里在某一档不是 `no` 的字段，要出现在同一命令（`list` / `search` / `show`）该档的 golden
//!   里（几个文件合起来算）。夹具覆盖了每个出现条件，所以删掉 golden 里的字段而不改文档会失败。

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use serde_json::Value;

use super::output::SCHEMA_VERSION;

const SKILL_DOC: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../docs/agent-skills/cc-switch-sessions/SKILL.md"
);
const REFERENCE_DOC: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../docs/agent-skills/cc-switch-sessions/reference.md"
);
/// `SKILL.md` 的字节上限：Agent 每次使用都要把它读进上下文
const SKILL_MAX_BYTES: usize = 16_000;
const GOLDEN_DIR: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/src/session_manager/cli/golden"
);
const ERRORS_SECTION: &str = "Errors and exit codes";

/// 几个文档里标题以 `#` 开头、以 `title` 结尾的小节正文（每个文档至多一节）；一份都没有时 panic
fn sections_in<'a>(docs: &[&'a str], title: &str) -> Vec<&'a str> {
    let found: Vec<&str> = docs.iter().filter_map(|doc| section(doc, title)).collect();
    assert!(
        !found.is_empty(),
        "no document has a section titled `{title}`"
    );
    found
}

/// 一个文档里标题以 `#` 开头、以 `title` 结尾的小节正文（到下一个标题为止）
fn section<'a>(doc: &'a str, title: &str) -> Option<&'a str> {
    let mut start = None;
    let mut offset = 0;
    for line in doc.split_inclusive('\n') {
        let is_heading = line.starts_with('#');
        if let Some(from) = start {
            if is_heading {
                return Some(&doc[from..offset]);
            }
        } else if is_heading && line.trim_end().ends_with(title) {
            start = Some(offset + line.len());
        }
        offset += line.len();
    }
    start.map(|from| &doc[from..])
}

/// 一行表格（以 `|` 开头）的各个单元格，已去掉首尾空白
fn cells(line: &str) -> Vec<&str> {
    line.trim()
        .trim_matches('|')
        .split('|')
        .map(str::trim)
        .collect()
}

/// 表格行（以 `|` 开头）的各个单元格，含表头与分隔行
fn table_rows(text: &str) -> Vec<Vec<&str>> {
    text.lines()
        .filter(|line| line.trim_start().starts_with('|'))
        .map(cells)
        .collect()
}

/// 输出档
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Tier {
    Compact,
    Full,
}

impl Tier {
    /// 分档的表里这一档的列名
    fn column(self) -> &'static str {
        match self {
            Self::Compact => "Default",
            Self::Full => "`--full`",
        }
    }

    fn of_golden(file_name: &str) -> Self {
        if file_name.contains("_full") {
            Self::Full
        } else {
            Self::Compact
        }
    }
}

/// 一张表：表头之后的数据行；`tiers` 为分档的表里两档的列号（精简、`--full`）
struct Table<'a> {
    rows: Vec<Vec<&'a str>>,
    tiers: Option<(usize, usize)>,
}

impl Table<'_> {
    /// 这一行在 `tier` 档输出：不分档的表总是；分档的表看该档的单元格是不是 `no`
    fn row_in_tier(&self, row: &[&str], tier: Tier) -> bool {
        let Some((compact, full)) = self.tiers else {
            return true;
        };
        let column = match tier {
            Tier::Compact => compact,
            Tier::Full => full,
        };
        row.get(column).is_some_and(|cell| *cell != "no")
    }
}

/// 小节里的表格：连续的表格行是一张表，第一行是表头，第二行是分隔行
fn tables(text: &str) -> Vec<Table<'_>> {
    let mut tables = Vec::new();
    let mut current: Vec<&str> = Vec::new();
    for line in text.lines().chain(std::iter::once("")) {
        if line.trim_start().starts_with('|') {
            current.push(line);
            continue;
        }
        if current.len() >= 2 {
            let header = cells(current[0]);
            let position = |tier: Tier| header.iter().position(|cell| *cell == tier.column());
            tables.push(Table {
                rows: current[2..].iter().map(|line| cells(line)).collect(),
                tiers: position(Tier::Compact).zip(position(Tier::Full)),
            });
        }
        current.clear();
    }
    tables
}

/// 单元格里用反引号括起来的片段
fn code_spans(cell: &str) -> Vec<&str> {
    cell.split('`').skip(1).step_by(2).collect()
}

/// 第一列的片段对应的 JSON 键：`hits[].matchCount` → `matchCount`
fn key_of(span: &str) -> &str {
    span.rsplit('.').next().unwrap_or(span)
}

/// 小节里是否有一行在 `tier` 档输出，且第一列里有一个片段等于 `name` 或以 `.name` 结尾
fn sections_list_field(sections: &[&str], name: &str, tier: Tier) -> bool {
    sections.iter().any(|section| {
        tables(section).iter().any(|table| {
            table.rows.iter().any(|row| {
                table.row_in_tier(row, tier)
                    && row.first().is_some_and(|cell| {
                        code_spans(cell).iter().any(|span| key_of(span) == name)
                    })
            })
        })
    })
}

/// 分档的表里在 `tier` 档输出的字段（JSON 键）
fn tiered_fields<'a>(sections: &[&'a str], tier: Tier) -> BTreeSet<&'a str> {
    let mut fields = BTreeSet::new();
    for section in sections {
        for table in tables(section).iter().filter(|table| table.tiers.is_some()) {
            for row in table.rows.iter().filter(|row| table.row_in_tier(row, tier)) {
                if let Some(cell) = row.first() {
                    fields.extend(code_spans(cell).into_iter().map(key_of));
                }
            }
        }
    }
    fields
}

fn collect_keys(value: &Value, keys: &mut BTreeSet<String>) {
    match value {
        Value::Object(map) => {
            for (key, inner) in map {
                keys.insert(key.clone());
                collect_keys(inner, keys);
            }
        }
        Value::Array(items) => items.iter().for_each(|item| collect_keys(item, keys)),
        _ => {}
    }
}

/// 一个 golden 文件里的所有文档（JSONL 为每行一个）
fn golden_documents(path: &Path) -> Vec<Value> {
    let text = std::fs::read_to_string(path).unwrap();
    text.lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| {
            serde_json::from_str(line)
                .unwrap_or_else(|e| panic!("{} is not valid JSON: {e}", path.display()))
        })
        .collect()
}

/// golden 文件名对应文档里的哪些小节
fn sections_for(file_name: &str) -> &'static [&'static str] {
    if file_name.starts_with("error_") {
        &["Output: envelope", ERRORS_SECTION]
    } else if file_name.starts_with("list") {
        &["Output: envelope", "Output: session", "Output: list"]
    } else if file_name.starts_with("search") {
        &["Output: envelope", "Output: session", "Output: search"]
    } else if file_name.starts_with("show") {
        &["Output: envelope", "Output: session", "Output: show"]
    } else if file_name.starts_with("sync") {
        &["Output: envelope", "Output: sync"]
    } else {
        panic!("golden file `{file_name}` has no matching section in SKILL.md; extend sections_for")
    }
}

#[test]
fn skill_document_lists_every_golden_field_and_the_schema_version() {
    let doc = std::fs::read_to_string(SKILL_DOC)
        .unwrap_or_else(|e| panic!("cannot read {SKILL_DOC}: {e}"));
    let reference = std::fs::read_to_string(REFERENCE_DOC)
        .unwrap_or_else(|e| panic!("cannot read {REFERENCE_DOC}: {e}"));
    // 两个文件合起来是契约；精简档的字段只认 SKILL.md
    let both = [doc.as_str(), reference.as_str()];
    let skill_only = [doc.as_str()];

    // 主文件的体量上限，加上它指向 reference.md 的那句话
    assert!(
        doc.len() <= SKILL_MAX_BYTES,
        "SKILL.md is {} bytes, the limit is {SKILL_MAX_BYTES}; move detail to reference.md",
        doc.len()
    );
    assert!(
        doc.contains("cc-switch-sessions docs reference"),
        "SKILL.md must point to reference.md"
    );

    // 头部：name 与 description
    let front_matter = doc
        .strip_prefix("---\n")
        .and_then(|rest| rest.split_once("\n---\n"))
        .map(|(head, _)| head)
        .expect("SKILL.md must start with a front matter block");
    assert!(front_matter
        .lines()
        .any(|l| l == "name: cc-switch-sessions"));
    assert!(front_matter
        .lines()
        .any(|l| l.starts_with("description: ") && l.len() > "description: ".len()));

    // 文档声明的 schemaVersion 等于代码常量
    let declared: u32 = doc
        .lines()
        .find_map(|line| line.strip_prefix("Current schema version: `"))
        .and_then(|rest| rest.strip_suffix('`'))
        .expect("SKILL.md must declare `Current schema version: `N``")
        .parse()
        .expect("the declared schema version must be a number");
    assert_eq!(
        declared, SCHEMA_VERSION,
        "SKILL.md declares schema version {declared}, the code has {SCHEMA_VERSION}"
    );

    let mut missing = Vec::new();
    let mut checked_files = 0;
    let mut error_codes = BTreeSet::new();
    // 按「命令 + 档」合起来的 golden 字段（只算 list / search / show）
    let mut by_command: BTreeMap<(String, Tier), BTreeSet<String>> = BTreeMap::new();
    let mut entries: Vec<_> = std::fs::read_dir(GOLDEN_DIR)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect();
    entries.sort();

    for path in entries {
        let file_name = path.file_name().unwrap().to_string_lossy().into_owned();
        let sections = sections_for(&file_name);
        let tier = Tier::of_golden(&file_name);
        let mut keys = BTreeSet::new();
        for document in golden_documents(&path) {
            collect_keys(&document, &mut keys);
            if let Some(code) = document.pointer("/error/code").and_then(Value::as_str) {
                error_codes.insert(code.to_owned());
            }
            // 每个文档（含 JSONL 的汇总行）都声明同一个 schemaVersion；结果行没有
            if let Some(version) = document.get("schemaVersion") {
                assert_eq!(version, &Value::from(SCHEMA_VERSION), "{file_name}");
            }
        }
        // 精简档 golden（不含 sync 与错误）的字段必须在 SKILL.md 里，其余在两个文件之一里
        let compact_golden = tier == Tier::Compact
            && !file_name.starts_with("sync")
            && !file_name.starts_with("error_");
        let docs: &[&str] = if compact_golden { &skill_only } else { &both };
        for key in &keys {
            let listed = sections
                .iter()
                .any(|title| sections_list_field(&sections_in(docs, title), key, tier));
            if !listed {
                missing.push(format!(
                    "{file_name}: field `{key}` (looked in {sections:?} of {} for the {tier:?} tier)",
                    if compact_golden { "SKILL.md" } else { "SKILL.md and reference.md" }
                ));
            }
        }
        let command = file_name.split(['_', '.']).next().unwrap_or_default();
        if ["list", "search", "show"].contains(&command) {
            by_command
                .entry((command.to_string(), tier))
                .or_default()
                .extend(keys);
        }
        checked_files += 1;
    }

    // 分档的表里在某一档输出的字段，出现在同一命令该档的 golden 里
    for command in ["list", "search", "show"] {
        for tier in [Tier::Compact, Tier::Full] {
            let Some(keys) = by_command.get(&(command.to_string(), tier)) else {
                missing.push(format!("no {tier:?} golden file for `{command}`"));
                continue;
            };
            for title in sections_for(command) {
                for field in tiered_fields(&sections_in(&both, title), tier) {
                    if !keys.contains(field) {
                        missing.push(format!(
                            "SKILL.md section `{title}` lists `{field}` in the {tier:?} tier, \
                             but no {tier:?} golden file of `{command}` has it"
                        ));
                    }
                }
            }
        }
    }

    // 错误码取值在错误码表的第二列里
    let errors = sections_in(&both, ERRORS_SECTION);
    for code in &error_codes {
        let listed = errors.iter().flat_map(|text| table_rows(text)).any(|row| {
            row.get(1)
                .is_some_and(|cell| code_spans(cell).contains(&code.as_str()))
        });
        if !listed {
            missing.push(format!("error code `{code}` is not in the exit code table"));
        }
    }

    assert!(
        checked_files >= 10,
        "found only {checked_files} golden files"
    );
    assert!(
        error_codes.len() >= 9,
        "expected every error code in golden files, found {error_codes:?}"
    );
    assert!(
        missing.is_empty(),
        "SKILL.md and reference.md are out of step with the golden files:\n{}",
        missing.join("\n")
    );
}
