//! Muse Code 的投影：供应商行 → `settings.json` 里供应商拥有的顶层成员。
//!
//! 行里有的成员整个换进去，行里没有的从 live 删掉；其余成员（`tui`、权限、MCP……）
//! 不在补丁里，原样保留。

use serde_json::{json, Value};

use crate::live::patch::json::JsonPatch;
use crate::live::patch::KeyPath;

/// 供应商拥有的顶层成员。
pub const MANAGED_KEYS: [&str; 4] = ["provider", "model", "model_catalog", "endpoint_transport"];

/// `settings.json` 自己的格式版本（不是 CC Switch 的数据库版本）：缺了才补。
const SETTINGS_SCHEMA_VERSION: u64 = 1;

/// 把 `row` 的关键字段写进 `settings.json` 的补丁。
pub fn direct_patch(row: &Value) -> JsonPatch {
    let mut patch = JsonPatch::default();
    for key in MANAGED_KEYS {
        let path = KeyPath::new(&[key]);
        match row.get(key) {
            Some(value) => patch.set.push((path, value.clone())),
            None => patch.remove.push(path),
        }
    }
    patch.seed.push((
        KeyPath::new(&["schema_version"]),
        json!(SETTINGS_SCHEMA_VERSION),
    ));
    patch
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::live::patch::LivePatch;
    use std::path::Path;

    fn apply(row: &Value, pre: Option<&str>) -> String {
        String::from_utf8(
            direct_patch(row)
                .apply(Path::new("settings.json"), pre.map(str::as_bytes))
                .unwrap(),
        )
        .unwrap()
    }

    #[test]
    fn a_switch_replaces_the_owned_members_in_place_and_keeps_the_rest() {
        let pre = r#"{"schema_version":1,"model":"old","tui":{"welcome_shown":true},"model_catalog":[{"model_id":"old"}]}"#;
        let out = apply(&json!({"model": "new", "provider": "meta"}), Some(pre));
        let doc: Value = serde_json::from_str(&out).unwrap();
        assert_eq!(
            doc,
            json!({"schema_version": 1, "model": "new", "tui": {"welcome_shown": true}, "provider": "meta"})
        );
        // Existing members keep their position.
        assert!(out.find("\"model\"").unwrap() < out.find("\"tui\"").unwrap());
    }

    #[test]
    fn a_missing_file_starts_with_the_settings_schema_version() {
        let out = apply(&json!({"model": "m"}), None);
        let doc: Value = serde_json::from_str(&out).unwrap();
        assert_eq!(doc, json!({"model": "m", "schema_version": 1}));
    }
}
