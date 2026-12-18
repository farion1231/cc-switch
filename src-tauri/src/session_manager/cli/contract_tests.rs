//! 契约一致性：给 Agent 的文档 `docs/agent-skills/cc-switch-sessions/SKILL.md` 是 JSON 契约的
//! 权威来源，这里保证它与 golden 文件、代码里的 `SCHEMA_VERSION` 不走样。
//!
//! 做法：读 `golden/` 下的每个文件（JSON 或逐行的 JSONL），取出所有字段名，要求每个字段名出现在
//! 文档中对应小节的表格行的第一列里；`error_*.json` 里的 `error.code` 取值要出现在错误码表的
//! 第二列里；文档声明的 `schemaVersion` 要等于代码常量。字段名按小节核对，是为了让 `sessions`、
//! `truncated` 这类在几个输出里同名的字段，在其中一处被删掉时也能发现。

use std::collections::BTreeSet;
use std::path::Path;

use serde_json::Value;

use super::output::SCHEMA_VERSION;

const SKILL_DOC: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../docs/agent-skills/cc-switch-sessions/SKILL.md"
);
const GOLDEN_DIR: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/src/session_manager/cli/golden"
);
const ERRORS_SECTION: &str = "Errors and exit codes";

/// 文档里标题以 `#` 开头、以 `title` 结尾的小节正文（到下一个标题为止）
fn section<'a>(doc: &'a str, title: &str) -> &'a str {
    let mut start = None;
    let mut offset = 0;
    for line in doc.split_inclusive('\n') {
        let is_heading = line.starts_with('#');
        if let Some(from) = start {
            if is_heading {
                return &doc[from..offset];
            }
        } else if is_heading && line.trim_end().ends_with(title) {
            start = Some(offset + line.len());
        }
        offset += line.len();
    }
    match start {
        Some(from) => &doc[from..],
        None => panic!("SKILL.md has no section titled `{title}`"),
    }
}

/// 表格行（以 `|` 开头）的各个单元格，已去掉首尾空白
fn table_rows(text: &str) -> Vec<Vec<&str>> {
    text.lines()
        .filter(|line| line.trim_start().starts_with('|'))
        .map(|line| {
            line.trim()
                .trim_matches('|')
                .split('|')
                .map(str::trim)
                .collect()
        })
        .collect()
}

/// 单元格里用反引号括起来的片段
fn code_spans(cell: &str) -> Vec<&str> {
    cell.split('`').skip(1).step_by(2).collect()
}

/// 小节里是否有一行，其 `column` 列里有一个片段等于 `name`，或以 `.name` 结尾（`hits[].matchCount`）
fn section_lists_field(section: &str, column: usize, name: &str) -> bool {
    let suffix = format!(".{name}");
    table_rows(section).iter().any(|row| {
        row.get(column).is_some_and(|cell| {
            code_spans(cell)
                .iter()
                .any(|span| *span == name || span.ends_with(&suffix))
        })
    })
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
    let mut entries: Vec<_> = std::fs::read_dir(GOLDEN_DIR)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect();
    entries.sort();

    for path in entries {
        let file_name = path.file_name().unwrap().to_string_lossy().into_owned();
        let sections = sections_for(&file_name);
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
        for key in &keys {
            let listed = sections
                .iter()
                .any(|title| section_lists_field(section(&doc, title), 0, key));
            if !listed {
                missing.push(format!(
                    "{file_name}: field `{key}` (looked in {sections:?})"
                ));
            }
        }
        checked_files += 1;
    }

    // 错误码取值在错误码表的第二列里
    let errors = section(&doc, ERRORS_SECTION);
    for code in &error_codes {
        let listed = table_rows(errors).iter().any(|row| {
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
        "SKILL.md is out of step with the golden files:\n{}",
        missing.join("\n")
    );
}
