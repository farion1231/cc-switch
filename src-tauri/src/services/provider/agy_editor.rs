//! Antigravity 供应商编辑器：底部显示「切到这张卡之后 `~/.gemini/config/config.json` 的样子」。
//!
//! - 显示：在内存里对当前 live 做一次切换投影（和切换用同一个补丁）：`gateway`、`models`、
//!   `caCertPath` 换成这张卡的，其余（`plugins`、`sidecars`、`userSettings`…）是 live 原样。
//!   投影放在行的 [`LIVE_CONFIG_KEY`] 下交给前端；行本身的形状不变（旧版同步过来照样能用）。
//! - 保存：关键字段由表单上的选项决定（地址、Key、协议、模型、CA 证书都在行里），编辑器里
//!   这几个键改了也不存，前端每次改选项都会重新投影覆盖它们。其余改动是 agy 的全局设置，经
//!   引擎写进 live，只改用户动过的键。编辑的是当前卡时，关键字段在同一次写入里也换进 live。
//! - 三方比较：每个改动都带着打开编辑器时的原值，live 里已经被别的程序改成了第三个值就算
//!   冲突，由用户选保留哪一边。改动的粒度同 Gemini CLI 的 settings.json：按叶子。

use std::path::Path;

use serde_json::{Map, Value};

use crate::error::AppError;
use crate::live::engine::read_current;
use crate::live::floor;
use crate::live::patch::json::{self as patch_json, value_at, JsonPatch};
use crate::live::patch::{KeyPath, LivePatch, LiveWriteError};
use crate::live::project::agy::direct_patch;
use crate::store::AppState;

use super::agy_direct;
use super::claude_editor::{ConflictPolicy, EditorView, JsonChange};
use super::gemini_editor::diff_objects;

/// 编辑器显示的 `config.json` 放在行的这个键下；存行前去掉。
pub const LIVE_CONFIG_KEY: &str = "liveConfig";

/// CC Switch 在 `config.json` 里拥有的顶层键：关键字段和独有字段。
fn owned_top(key: &str) -> bool {
    floor::agy_floor_top(key) || floor::AGY_EXCLUSIVE_TOP.contains(&key)
}

/// 行里去掉编辑器显示用的 [`LIVE_CONFIG_KEY`]。
pub fn strip_live_config(row: &Value) -> Value {
    let mut row = row.clone();
    if let Some(map) = row.as_object_mut() {
        map.shift_remove(LIVE_CONFIG_KEY);
    }
    row
}

/// 编辑器显示的内容。`settings_config` 是这张卡的行；`category` 用来认出官方卡。
///
/// 行本身过不了校验（比如 OpenAI 协议没填地址）时照原样显示行，保存时再报错。
pub fn view(
    state: &AppState,
    settings_config: &Value,
    category: Option<&str>,
) -> Result<EditorView, AppError> {
    let row = strip_live_config(settings_config);
    let official = crate::provider::is_official_category(category);
    let Ok(target) = agy_direct::projection_of(&row, official) else {
        return Ok(EditorView {
            settings: row,
            inactive: Vec::new(),
        });
    };

    let file = agy_direct::config_file();
    let pre = read_current(&file.path)?;
    let (mut doc, _) = patch_json::parse(&file.path, pre.as_deref())?;
    // 上一家带进来的独有字段（CA 证书路径）切走时会删掉，预览也一样。
    let prev = crate::mode::current::direct_provider(&state.db, &crate::app_config::AppType::Agy)?
        .and_then(|prev| agy_direct::projection(&prev).ok());
    direct_patch(prev.as_ref(), &target).apply_to(&file.path, &mut doc)?;

    let mut shown = row.as_object().cloned().unwrap_or_default();
    shown.insert(LIVE_CONFIG_KEY.to_string(), doc);
    Ok(EditorView {
        settings: Value::Object(shown),
        inactive: Vec::new(),
    })
}

/// 一次编辑器保存要写进 `config.json` 的全局改动。
#[derive(Debug, Clone, Default)]
pub(crate) struct AgyEdits {
    changes: Vec<JsonChange>,
    on_conflict: ConflictPolicy,
}

impl AgyEdits {
    pub(crate) fn is_empty(&self) -> bool {
        self.changes.is_empty()
    }

    #[cfg(test)]
    fn paths(&self) -> Vec<String> {
        self.changes
            .iter()
            .map(|change| change.path.to_string())
            .collect()
    }
}

/// 一次编辑器保存：存进行的内容，和要写进 live 的全局改动。
pub(crate) struct AgyEditorPlan {
    pub row_settings: Value,
    pub edits: AgyEdits,
}

/// 显示的 `config.json` 去掉 CC Switch 拥有的顶层键。不是对象（没有、或用户改成了别的）
/// 时为 `None`。
fn global_part(row: &Value) -> Option<Map<String, Value>> {
    let mut doc = row.get(LIVE_CONFIG_KEY)?.as_object()?.clone();
    doc.retain(|key, _| !owned_top(key));
    Some(doc)
}

/// 把编辑器里的内容拆开：行去掉显示用的 `config.json`；`config.json` 去掉关键字段后和
/// `base` 比，得出用户改过的全局设置。
pub(crate) fn plan_save(
    edited: &Value,
    base: &Value,
    on_conflict: ConflictPolicy,
) -> Result<AgyEditorPlan, AppError> {
    let mut changes = Vec::new();
    if let Some(shown) = edited.get(LIVE_CONFIG_KEY) {
        let Some(after) = global_part(edited) else {
            return Err(AppError::localized(
                "provider.agy.editor.invalid_shape",
                format!("config.json 必须是 JSON 对象，现在是：{shown}"),
                format!("config.json must be a JSON object, got: {shown}"),
            ));
        };
        // 底读不出来（打开时投影失败）就没有可比的，全局设置一个都不写。
        if let Some(before) = global_part(base) {
            diff_objects(&KeyPath::root(), &before, &after, &mut changes);
        }
    }
    Ok(AgyEditorPlan {
        row_settings: strip_live_config(edited),
        edits: AgyEdits {
            changes,
            on_conflict,
        },
    })
}

/// 写 `config.json`：先按三方比较应用编辑器的全局改动，再换关键字段。全局改动不含
/// CC Switch 拥有的顶层键，两步互不覆盖。
pub(crate) struct ConfigWrite<'a> {
    pub edits: Option<&'a AgyEdits>,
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

    fn shown(config: Value) -> Value {
        json!({
            "env": { "GEMINI_API_KEY": "k", "GOOGLE_GEMINI_BASE_URL": "https://relay.example" },
            "gateway": { "models": ["m1"] },
            LIVE_CONFIG_KEY: config,
        })
    }

    const BASE: &str = r#"{
        "plugins": { "a": { "enabled": true } },
        "userSettings": { "theme": "dark", "font": 12 },
        "gateway": { "enabled": true, "url": "https://relay.example", "apiKey": "k" },
        "models": { "defaultModelId": "m1", "list": [{ "modelId": "m1" }] }
    }"#;

    #[test]
    fn global_changes_skip_the_keys_cc_switch_owns() {
        let base: Value = serde_json::from_str(BASE).unwrap();
        let mut edited = base.clone();
        edited["userSettings"]["theme"] = json!("light");
        edited["gateway"]["url"] = json!("https://elsewhere.example");
        edited["models"]["defaultModelId"] = json!("m2");
        edited["caCertPath"] = json!("/tmp/ca.pem");
        edited["sidecars"] = json!({ "x": 1 });
        let plan = plan_save(&shown(edited), &shown(base), ConflictPolicy::Refuse).unwrap();
        assert_eq!(plan.edits.paths(), vec!["userSettings.theme", "sidecars"]);
        assert!(plan.row_settings.get(LIVE_CONFIG_KEY).is_none());
        assert_eq!(plan.row_settings["gateway"], json!({ "models": ["m1"] }));
    }

    #[test]
    fn rows_without_a_shown_config_save_as_they_are() {
        let row = json!({ "env": { "GEMINI_API_KEY": "k" } });
        let plan = plan_save(&row, &json!({}), ConflictPolicy::Refuse).unwrap();
        assert_eq!(plan.row_settings, row);
        assert!(plan.edits.is_empty());
    }

    #[test]
    fn a_non_object_config_is_rejected() {
        assert!(plan_save(
            &shown(json!([1])),
            &shown(json!({})),
            ConflictPolicy::Refuse
        )
        .is_err());
    }

    #[test]
    fn edits_and_key_fields_land_in_one_write_and_conflicts_are_refused() {
        let base: Value = serde_json::from_str(BASE).unwrap();
        let mut edited = base.clone();
        edited["userSettings"]["theme"] = json!("light");
        let plan = plan_save(&shown(edited), &shown(base), ConflictPolicy::Refuse).unwrap();
        let key_fields = JsonPatch {
            set: vec![(KeyPath::new(&["models"]), json!({ "defaultModelId": "m9" }))],
            ..JsonPatch::default()
        };
        let write = ConfigWrite {
            edits: Some(&plan.edits),
            key_fields: Some(&key_fields),
        };
        let path = Path::new("config.json");
        let out = write.apply(path, Some(BASE.as_bytes())).unwrap();
        let doc: Value = serde_json::from_slice(&out).unwrap();
        assert_eq!(doc["userSettings"]["theme"], "light");
        assert_eq!(doc["userSettings"]["font"], 12);
        assert_eq!(doc["models"]["defaultModelId"], "m9");
        assert_eq!(doc["plugins"]["a"]["enabled"], true);

        // 打开编辑器之后 agy 自己把 theme 改成了第三个值
        let theirs = BASE.replace("\"dark\"", "\"solarized\"");
        let err = write.apply(path, Some(theirs.as_bytes())).unwrap_err();
        assert!(
            matches!(err, LiveWriteError::EditConflict { .. }),
            "{err:?}"
        );
    }
}
