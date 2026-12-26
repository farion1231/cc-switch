//! Muse Code 供应商编辑器：显示「切到这张卡之后 `settings.json` 的样子」，做法同
//! Claude Code、Antigravity 的编辑器。
//!
//! - 显示：在内存里对当前 live 做一次切换投影（和切换用同一个补丁）。
//! - 保存：供应商拥有的成员存回行；其余是 Muse 的全局设置，和打开时比出用户改过的键，
//!   经引擎写进 live（三方比较，冲突时由用户选保留哪一边）。

use std::path::Path;

use serde_json::{Map, Value};

use crate::database::Database;
use crate::error::AppError;
use crate::live::engine::read_current;
use crate::live::patch::json::{self as patch_json, value_at, JsonPatch};
use crate::live::patch::{KeyPath, LivePatch, LiveWriteError};
use crate::live::project::muse::{direct_patch, MANAGED_KEYS};
use crate::mode::state::{op, PendingTarget};
use crate::provider::Provider;

use super::claude_editor::{ConflictPolicy, EditorView, JsonChange};
use super::gemini_editor::diff_objects;
use super::muse_direct;

/// 编辑器显示的内容。读不了 live（比如手改坏了）时报错，界面退回显示保存的行。
pub fn view(settings_config: &Value) -> Result<EditorView, AppError> {
    let file = muse_direct::config_file();
    let pre = read_current(&file.path)?;
    let (mut doc, _) = patch_json::parse(&file.path, pre.as_deref())?;
    direct_patch(settings_config).apply_to(&file.path, &mut doc)?;
    Ok(EditorView {
        settings: doc,
        inactive: Vec::new(),
    })
}

/// 一份完整配置里归供应商行的部分。
pub(crate) fn row_of(settings: &Value) -> Value {
    let Some(map) = settings.as_object() else {
        return settings.clone();
    };
    let mut row = map.clone();
    row.retain(|key, _| MANAGED_KEYS.contains(&key.as_str()));
    Value::Object(row)
}

fn global_part(settings: &Value) -> Option<Map<String, Value>> {
    let mut map = settings.as_object()?.clone();
    map.retain(|key, _| !MANAGED_KEYS.contains(&key.as_str()));
    Some(map)
}

/// 一次编辑器保存要写进 `settings.json` 的全局改动。
#[derive(Debug, Clone, Default)]
pub(crate) struct MuseEdits {
    changes: Vec<JsonChange>,
    on_conflict: ConflictPolicy,
}

impl MuseEdits {
    pub(crate) fn is_empty(&self) -> bool {
        self.changes.is_empty()
    }
}

/// 一次编辑器保存：存进行的内容，和要写进 live 的全局改动。
pub(crate) struct MuseEditorPlan {
    pub row_settings: Value,
    pub edits: MuseEdits,
}

/// 把编辑器里的完整配置拆开：供应商成员存回行，其余和 `base` 比出用户改过的全局设置。
pub(crate) fn plan_save(
    edited: &Value,
    base: &Value,
    on_conflict: ConflictPolicy,
) -> Result<MuseEditorPlan, AppError> {
    let mut changes = Vec::new();
    if let (Some(before), Some(after)) = (global_part(base), global_part(edited)) {
        diff_objects(&KeyPath::root(), &before, &after, &mut changes);
    }
    Ok(MuseEditorPlan {
        row_settings: row_of(edited),
        edits: MuseEdits {
            changes,
            on_conflict,
        },
    })
}

/// 把编辑器保存的改动写进 live。`key_fields` 有值时（编辑的是当前卡，或新增第一张卡）
/// 关键字段在同一次写入里换进去；`set_pointer` 为新增第一张卡，指针随操作落定。
pub(crate) fn write_live(
    db: &Database,
    edits: &MuseEdits,
    key_fields: Option<&Provider>,
    set_pointer: bool,
) -> Result<(), AppError> {
    if key_fields.is_none() && edits.is_empty() {
        return Ok(());
    }
    let pointer = key_fields
        .filter(|_| set_pointer)
        .map(|target| target.id.clone());
    muse_direct::run(
        db,
        if pointer.is_some() {
            op::SWITCH
        } else {
            op::APPLY
        },
        key_fields,
        Some(edits),
        PendingTarget::pointer(pointer),
    )?;
    Ok(())
}

/// 写 `settings.json`：先按三方比较应用编辑器的全局改动，再换供应商成员。
pub(crate) struct ConfigWrite<'a> {
    pub edits: Option<&'a MuseEdits>,
    pub key_fields: Option<&'a JsonPatch>,
}

impl LivePatch for ConfigWrite<'_> {
    fn apply(&self, path: &Path, pre: Option<&[u8]>) -> Result<Vec<u8>, LiveWriteError> {
        let (mut doc, style) = patch_json::parse(path, pre)?;
        if let Some(edits) = self.edits.filter(|edits| !edits.is_empty()) {
            let accepted = edits.on_conflict.resolve(path, &edits.changes, |change| {
                change.conflicts_with(value_at(&doc, &change.path))
            })?;
            JsonChange::patch(&accepted).apply_to(path, &mut doc)?;
        }
        if let Some(key_fields) = self.key_fields {
            key_fields.apply_to(path, &mut doc)?;
        }
        patch_json::serialize(path, &doc, &style)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn base() -> Value {
        json!({"model": "m", "tui": {"welcome_shown": true, "theme": "dark"}})
    }

    #[test]
    fn owned_members_go_to_the_row_and_the_rest_becomes_global_changes() {
        let mut edited = base();
        edited["model"] = json!("n");
        edited["tui"]["theme"] = json!("light");
        let plan = plan_save(&edited, &base(), ConflictPolicy::Refuse).unwrap();
        assert_eq!(plan.row_settings, json!({"model": "n"}));
        assert_eq!(plan.edits.changes.len(), 1);
        assert_eq!(plan.edits.changes[0].path.to_string(), "tui.theme");
    }

    #[test]
    fn an_external_change_to_the_same_key_is_refused() {
        let mut edited = base();
        edited["tui"]["theme"] = json!("light");
        let plan = plan_save(&edited, &base(), ConflictPolicy::Refuse).unwrap();
        let write = ConfigWrite {
            edits: Some(&plan.edits),
            key_fields: None,
        };
        let path = Path::new("settings.json");
        let pre = base().to_string();
        let out: Value =
            serde_json::from_slice(&write.apply(path, Some(pre.as_bytes())).unwrap()).unwrap();
        assert_eq!(out["tui"]["theme"], "light");
        assert_eq!(out["tui"]["welcome_shown"], true);

        let theirs = pre.replace("\"dark\"", "\"solarized\"");
        let err = write.apply(path, Some(theirs.as_bytes())).unwrap_err();
        assert!(
            matches!(err, LiveWriteError::EditConflict { .. }),
            "{err:?}"
        );
    }
}
