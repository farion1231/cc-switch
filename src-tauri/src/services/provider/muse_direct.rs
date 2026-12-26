//! 写 Muse Code 的 `settings.json`：只替换供应商拥有的成员，其余不碰。
//!
//! 和 Gemini CLI、Antigravity 一样，切换、新增第一个供应商、编辑当前供应商、同步都走
//! 这里：拿应用写锁，经 `mode::operation` 记下 pending，文件和指针在同一个操作里提交。

use crate::app_config::AppType;
use crate::database::Database;
use crate::error::AppError;
use crate::live::engine::LiveFile;
use crate::mode::operation::{AppWrite, FileChange, OperationReport};
use crate::mode::state::{op, PendingTarget};
use crate::provider::Provider;

use super::muse_editor::{ConfigWrite, MuseEdits};

/// `settings.json`：卡片可能带 Key，按 0600 写。
pub(crate) fn config_file() -> LiveFile {
    LiveFile::private(crate::muse_config::config_path())
}

/// 切到 `target`：同一个操作里写 live、再把当前供应商改成它。
pub(crate) fn switch_to(db: &Database, target: &Provider) -> Result<OperationReport, AppError> {
    run(
        db,
        op::SWITCH,
        Some(target),
        None,
        PendingTarget::pointer(Some(target.id.clone())),
    )
}

/// 把当前供应商重新投影到 live，不改指针。
pub(crate) fn reapply(db: &Database, target: &Provider) -> Result<OperationReport, AppError> {
    run(db, op::APPLY, Some(target), None, PendingTarget::default())
}

/// 把 `key_fields` 的关键字段和编辑器的全局改动写进 `settings.json`，和 `pointer` 在同一个
/// 操作里提交。行过不了校验时什么都不写。
pub(crate) fn run(
    db: &Database,
    op: &str,
    key_fields: Option<&Provider>,
    edits: Option<&MuseEdits>,
    pointer: PendingTarget,
) -> Result<OperationReport, AppError> {
    let key_fields = key_fields
        .map(|provider| {
            crate::muse_config::validate_settings(&provider.settings_config)?;
            Ok::<_, AppError>(crate::live::project::muse::direct_patch(
                &provider.settings_config,
            ))
        })
        .transpose()?;
    let write = AppWrite::begin(db, AppType::Muse.as_str())?;
    let patch = ConfigWrite {
        edits,
        key_fields: key_fields.as_ref(),
    };
    write.run(
        op,
        &[FileChange {
            file: config_file(),
            patch: &patch,
        }],
        pointer,
    )
}
