use indexmap::IndexMap;
use std::path::Path;

use crate::app_config::AppType;
use crate::config::write_text_file;
use crate::error::AppError;
use crate::prompt::Prompt;
use crate::prompt_files::{
    prompt_file_path, read_independent_prompt, validate_prompt_content, warn_if_prompt_shadowed,
    PromptFileAccess,
};
use crate::scope::Feature;
use crate::services::pi_prompt_files::PiAgentsFileGuard;
use crate::store::AppState;

/// 安全地获取当前 Unix 时间戳
fn get_unix_timestamp() -> Result<i64, AppError> {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .map_err(|e| AppError::Message(format!("Failed to get system time: {e}")))
}

pub struct PromptService;

fn project_prompt_set_to_path(
    prompts: &IndexMap<String, Prompt>,
    target_path: &Path,
) -> Result<Option<String>, AppError> {
    let enabled: Vec<(&String, &Prompt)> = prompts
        .iter()
        .filter(|(_, prompt)| prompt.enabled)
        .collect();

    if let Some((_, prompt)) = enabled.first() {
        write_text_file(target_path, &prompt.content)?;
    }
    // With nothing enabled, leave the target file untouched. This projection
    // only runs after a database restore, and the live file is not part of
    // the sync payload — clearing it here would wipe local content the
    // restored snapshot never contained. Disabling the last prompt from the
    // UI still clears the file via `PromptService::upsert_prompt`.

    if enabled.len() <= 1 {
        return Ok(None);
    }

    let ids = enabled
        .iter()
        .map(|(id, _)| id.as_str())
        .collect::<Vec<_>>()
        .join(", ");
    Ok(Some(format!(
        "多个 Prompt 同时启用，已按稳定顺序投影第一个；enabled IDs: {ids}"
    )))
}

impl PromptService {
    pub fn get_prompts(
        state: &AppState,
        app: AppType,
    ) -> Result<IndexMap<String, Prompt>, AppError> {
        // 功能关着或应用停用着不读应用的文件；重新打开后第一次读列表时再回填。
        if !Feature::Prompts.enabled_for(&app) {
            return state.db.get_prompts(&app);
        }
        let file_access = PromptFileAccess::acquire(&app)?;
        if file_access.detached {
            // A locally owned file is not the contents of the synced template.
            let mut prompts = state.db.get_prompts(&app)?;
            for prompt in prompts.values_mut() {
                prompt.enabled = false;
            }
            return Ok(prompts);
        }
        if matches!(app, AppType::Pi) {
            return get_pi_prompts(state);
        }
        // A restore replaces the DB before projecting it to live files. Keep
        // backfill outside that window, including calls outside the UI command.
        let Ok(_sync_guard) = super::sync_protocol::sync_mutex().try_lock() else {
            return state.db.get_prompts(&app);
        };
        let mut prompts = state.db.get_prompts(&app)?;
        // External editors change the live file without updating the saved
        // selection. Refresh only that selection; inactive templates are separate.
        if let Some(prompt) = prompts.values_mut().find(|prompt| prompt.enabled) {
            match Self::get_current_file_content(app.clone()) {
                Ok(Some(content)) if !content.trim().is_empty() && prompt.content != content => {
                    prompt.content = content;
                    prompt.updated_at = Some(get_unix_timestamp()?);
                    state.db.save_prompt(&app, prompt)?;
                }
                Ok(_) => {}
                Err(error) => log::warn!(
                    "Failed to refresh {} prompt from live file; keeping saved prompts: {error}",
                    app.as_str()
                ),
            }
        }
        Ok(prompts)
    }

    pub fn upsert_prompt(
        state: &AppState,
        app: AppType,
        id: &str,
        prompt: Prompt,
    ) -> Result<(), AppError> {
        Feature::Prompts.require_for(&app)?;
        let file_access = PromptFileAccess::acquire(&app)?;
        file_access.require_write()?;
        if file_access.detached && prompt.enabled {
            return Err(AppError::localized(
                "prompts.explicit_activation_required",
                "规则文件由你独立维护，请先启用模板再编辑已启用的提示词。",
                "The rule file is independently managed. Enable a template before editing an active prompt.",
            ));
        }
        if matches!(app, AppType::Pi) {
            return upsert_pi_prompt(state, id, prompt);
        }

        if matches!(app, AppType::Mcode | AppType::StepCode) {
            return upsert_atomic_prompt(state, &app, id, prompt, &prompt_file_path(&app)?);
        }

        validate_prompt_content(&app, &prompt.content)?;
        let prompts = state.db.get_prompts(&app)?;
        // 只有停用最后一条启用中的提示词时才清空文件；新建、导入或重存
        // 停用条目时，文件可能是用户自己写的，必须原样保留
        let clear_live = !file_access.detached
            && !prompt.enabled
            && prompts.get(id).is_some_and(|previous| previous.enabled)
            && !prompts
                .iter()
                .any(|(key, prompt)| key != id && prompt.enabled);
        state.db.save_prompt(&app, &prompt)?;

        if prompt.enabled {
            let target_path = prompt_file_path(&app)?;
            write_text_file(&target_path, &prompt.content)?;
        } else if clear_live {
            let target_path = prompt_file_path(&app)?;
            if target_path.exists() {
                write_text_file(&target_path, "")?;
            }
        }

        Ok(())
    }

    pub fn delete_prompt(state: &AppState, app: AppType, id: &str) -> Result<(), AppError> {
        Feature::Prompts.require_for(&app)?;
        let file_access = PromptFileAccess::acquire(&app)?;
        file_access.require_write()?;
        if matches!(app, AppType::Pi) {
            return delete_pi_prompt(state, id);
        }
        let _guard = prompt_write_lock(&app).map(crate::sync_utils::lock_file_operation);
        let prompts = state.db.get_prompts(&app)?;

        if !file_access.detached && prompts.get(id).is_some_and(|prompt| prompt.enabled) {
            return Err(AppError::InvalidInput("无法删除已启用的提示词".to_string()));
        }

        state.db.delete_prompt(&app, id)?;
        Ok(())
    }

    pub fn enable_prompt(state: &AppState, app: AppType, id: &str) -> Result<(), AppError> {
        Feature::Prompts.require_for(&app)?;
        let file_access = PromptFileAccess::acquire(&app)?;
        file_access.require_write()?;
        Self::enable_prompt_with_access(state, app, id, &file_access)
    }

    /// Project application is idempotent only while the file is still managed.
    /// A restored enabled bit alone must not skip explicit adoption after protection.
    pub fn enable_prompt_if_needed(
        state: &AppState,
        app: AppType,
        id: &str,
    ) -> Result<(), AppError> {
        Feature::Prompts.require_for(&app)?;
        let file_access = PromptFileAccess::acquire(&app)?;
        file_access.require_write()?;
        if !file_access.detached
            && state
                .db
                .get_prompts(&app)?
                .get(id)
                .is_some_and(|p| p.enabled)
        {
            return Ok(());
        }
        Self::enable_prompt_with_access(state, app, id, &file_access)
    }

    fn enable_prompt_with_access(
        state: &AppState,
        app: AppType,
        id: &str,
        file_access: &PromptFileAccess,
    ) -> Result<(), AppError> {
        if matches!(app, AppType::Pi) {
            return enable_pi_prompt(state, id);
        }
        if matches!(app, AppType::Mcode | AppType::StepCode) {
            return enable_atomic_prompt(state, &app, id, &prompt_file_path(&app)?);
        }

        // Do not adopt or back up private text for a missing/invalid target.
        let target = state
            .db
            .get_prompts(&app)?
            .get(id)
            .cloned()
            .ok_or_else(|| AppError::InvalidInput(format!("提示词 {id} 不存在")))?;
        validate_prompt_content(&app, &target.content)?;

        // 回填当前 live 文件内容到已启用的提示词，或创建备份
        let target_path = prompt_file_path(&app)?;
        let existing = if file_access.detached {
            read_independent_prompt(&target_path)?
        } else {
            std::fs::read_to_string(&target_path).ok()
        };
        if let Some(live_content) = existing {
            let has_content = if file_access.detached {
                !live_content.is_empty()
            } else {
                !live_content.trim().is_empty()
            };
            if has_content {
                let mut prompts = state.db.get_prompts(&app)?;

                // 尝试回填到当前已启用的提示词
                if let Some((enabled_id, enabled_prompt)) = prompts
                    .iter_mut()
                    .find(|(_, p)| p.enabled && !file_access.detached)
                    .map(|(id, p)| (id.clone(), p))
                {
                    let timestamp = get_unix_timestamp()?;
                    enabled_prompt.content = live_content.clone();
                    enabled_prompt.updated_at = Some(timestamp);
                    log::info!("回填 live 提示词内容到已启用项: {enabled_id}");
                    state.db.save_prompt(&app, enabled_prompt)?;
                } else {
                    // 没有已启用的提示词，则创建一次备份（避免重复备份）
                    let content_exists = prompts.values().any(|p| {
                        if file_access.detached {
                            p.content == live_content
                        } else {
                            p.content.trim() == live_content.trim()
                        }
                    });
                    if !content_exists {
                        let timestamp = std::time::SystemTime::now()
                            .duration_since(std::time::UNIX_EPOCH)
                            .unwrap_or_default()
                            .as_secs() as i64;
                        let backup_id = if file_access.detached {
                            format!("backup-{timestamp}-{}", uuid::Uuid::new_v4())
                        } else {
                            format!("backup-{timestamp}")
                        };
                        let backup_prompt = Prompt {
                            id: backup_id.clone(),
                            name: format!(
                                "原始提示词 {}",
                                chrono::Local::now().format("%Y-%m-%d %H:%M")
                            ),
                            content: live_content,
                            description: Some("自动备份的原始提示词".to_string()),
                            enabled: false,
                            created_at: Some(timestamp),
                            updated_at: Some(timestamp),
                        };
                        log::info!("回填 live 提示词内容，创建备份: {backup_id}");
                        state.db.save_prompt(&app, &backup_prompt)?;
                    }
                }
            }
        }

        // 启用目标提示词并写入文件
        let mut prompts = state.db.get_prompts(&app)?;

        for prompt in prompts.values_mut() {
            prompt.enabled = false;
        }

        if let Some(prompt) = prompts.get_mut(id) {
            validate_prompt_content(&app, &prompt.content)?;
            prompt.enabled = true;
            write_text_file(&target_path, &prompt.content)?; // 原子写入
            state.db.save_prompt(&app, prompt)?;
        } else {
            return Err(AppError::InvalidInput(format!("提示词 {id} 不存在")));
        }

        // Save all prompts to disable others
        for (_, prompt) in prompts.iter() {
            state.db.save_prompt(&app, prompt)?;
        }

        file_access.record_managed_write(&app)?;

        Ok(())
    }

    pub fn import_from_file(state: &AppState, app: AppType) -> Result<String, AppError> {
        let content = if matches!(app, AppType::Pi) {
            PiAgentsFileGuard::acquire()?
                .read()?
                .content
                .ok_or_else(|| AppError::Message("提示词文件不存在".to_string()))?
        } else {
            let file_path = prompt_file_path(&app)?;
            if !file_path.exists() {
                return Err(AppError::Message("提示词文件不存在".to_string()));
            }
            std::fs::read_to_string(&file_path).map_err(|e| AppError::io(&file_path, e))?
        };
        let timestamp = get_unix_timestamp()?;

        let id = format!("imported-{timestamp}");
        let prompt = Prompt {
            id: id.clone(),
            name: format!(
                "导入的提示词 {}",
                chrono::Local::now().format("%Y-%m-%d %H:%M")
            ),
            content,
            description: Some("从现有配置文件导入".to_string()),
            enabled: false,
            created_at: Some(timestamp),
            updated_at: Some(timestamp),
        };

        Self::upsert_prompt(state, app, &id, prompt)?;
        Ok(id)
    }

    pub fn get_current_file_content(app: AppType) -> Result<Option<String>, AppError> {
        if matches!(app, AppType::Pi) {
            return Ok(PiAgentsFileGuard::acquire()?.read()?.content);
        }
        let file_path = prompt_file_path(&app)?;
        if !file_path.exists() {
            return Ok(None);
        }
        let content =
            std::fs::read_to_string(&file_path).map_err(|e| AppError::io(&file_path, e))?;
        Ok(Some(content))
    }

    /// Project the database SSOT to one application's managed prompt file.
    ///
    /// This deliberately does not call `enable_prompt`: restore paths must not
    /// read stale live content and write it back into the freshly imported DB.
    pub fn sync_to_live(state: &AppState, app: AppType) -> Result<(), AppError> {
        // Pi derives activation from its native AGENTS.md; its persisted prompt
        // rows are intentionally disabled and must not drive generic projection.
        // 停用的应用（`crate::scope`）不写提示词文件，重新启用时走 `resume_for_app`。
        if matches!(app, AppType::ClaudeDesktop | AppType::Pi)
            || !Feature::Prompts.enabled_for(&app)
        {
            return Ok(());
        }
        let file_access = PromptFileAccess::acquire(&app)?;
        if file_access.protected {
            return Ok(());
        }

        let _guard = prompt_write_lock(&app).map(crate::sync_utils::lock_file_operation);
        let prompts = state.db.get_prompts(&app)?;
        let target_path = prompt_file_path(&app)?;
        if let Some(prompt) = prompts.values().find(|prompt| prompt.enabled) {
            validate_prompt_content(&app, &prompt.content)?;
            warn_if_prompt_shadowed(&app, &target_path);
        }
        let warning = project_prompt_set_to_path(&prompts, &target_path)?;
        if prompts.values().any(|prompt| prompt.enabled) {
            file_access.record_managed_write(&app)?;
        }
        if let Some(warning) = warning {
            return Err(AppError::Message(warning));
        }
        Ok(())
    }

    /// 切换客户端版本前调用：若目标版本目录已有未被库记录的非空提示词文件，且库里当前有
    /// 启用项将会覆盖它，则先存成一条未启用的备份（不修改已启用项本身），再执行投影。
    pub fn sync_to_live_preserving_existing(
        state: &AppState,
        app: AppType,
    ) -> Result<(), AppError> {
        // 功能关着或应用停用着，连备份要读的目标文件也不碰
        if matches!(app, AppType::ClaudeDesktop | AppType::Pi)
            || !Feature::Prompts.enabled_for(&app)
        {
            return Ok(());
        }

        let prompts = state.db.get_prompts(&app)?;
        if prompts.values().any(|prompt| prompt.enabled) {
            let target_path = prompt_file_path(&app)?;
            if target_path.exists() {
                let live_content = std::fs::read_to_string(&target_path)
                    .map_err(|e| AppError::io(&target_path, e))?;
                let content_exists = prompts
                    .values()
                    .any(|prompt| prompt.content.trim() == live_content.trim());
                if !live_content.trim().is_empty() && !content_exists {
                    let timestamp = get_unix_timestamp()?;
                    let backup_id = unique_pi_backup_id(&prompts, timestamp);
                    let backup_prompt = Prompt {
                        id: backup_id.clone(),
                        name: format!(
                            "原始提示词 {}",
                            chrono::Local::now().format("%Y-%m-%d %H:%M")
                        ),
                        content: live_content,
                        description: Some("自动备份的原始提示词".to_string()),
                        enabled: false,
                        created_at: Some(timestamp),
                        updated_at: Some(timestamp),
                    };
                    log::info!(
                        "切换 {} 版本前备份目标提示词文件: {backup_id}",
                        app.as_str()
                    );
                    state.db.save_prompt(&app, &backup_prompt)?;
                }
            }
        }

        Self::sync_to_live(state, app)
    }

    /// 应用重新启用时调。文件还在就以它为准：停用期间手改的内容读回启用的那条，不拿库里的
    /// 旧内容盖它（和重新打开提示词功能一致）；文件不在才按库里启用的那条写一份。
    pub fn resume_for_app(state: &AppState, app: AppType) -> Result<(), AppError> {
        if matches!(app, AppType::ClaudeDesktop | AppType::Pi)
            || !Feature::Prompts.enabled_for(&app)
        {
            return Ok(());
        }
        if prompt_file_path(&app)?.exists() {
            return Self::get_prompts(state, app).map(|_| ());
        }
        Self::sync_to_live(state, app)
    }

    /// Best-effort projection for every Prompt-capable application.
    pub fn sync_all_to_live(state: &AppState) -> Result<(), AppError> {
        let mut failures = Vec::new();
        for app in Feature::Prompts.apps() {
            if matches!(app, AppType::ClaudeDesktop) {
                continue;
            }
            if let Err(error) = Self::sync_to_live(state, app.clone()) {
                log::warn!("同步 Prompt 到 {app:?} 失败: {error}");
                failures.push(format!("{}: {error}", app.as_str()));
            }
        }

        if failures.is_empty() {
            Ok(())
        } else {
            Err(AppError::Message(format!(
                "部分应用 Prompt 同步失败: {}",
                failures.join("; ")
            )))
        }
    }

    /// 库里一条提示词都没有时，把这些应用现有的提示词文件各导成一条。启动时调，重新打开
    /// 提示词功能时也调。只读客户端文件；功能关着或应用停用的自动跳过。
    pub fn import_when_empty(state: &AppState) {
        if !state.db.is_prompts_table_empty().unwrap_or(false) {
            return;
        }
        log::info!("Prompts table empty, importing from live configurations...");
        for app in [
            AppType::Claude,
            AppType::Codex,
            AppType::Gemini,
            AppType::GrokBuild,
            AppType::OpenCode,
            AppType::OpenClaw,
            AppType::Hermes,
            AppType::Pi,
            AppType::Mcode,
            AppType::WorkBuddy,
            AppType::Codebuddy,
            AppType::StepCode,
        ] {
            if !Feature::Prompts.enabled_for(&app) {
                continue;
            }
            match Self::import_from_file_on_first_launch(state, app.clone()) {
                Ok(count) if count > 0 => {
                    log::info!("✓ Imported {count} prompt(s) for {}", app.as_str());
                }
                Ok(_) => log::debug!("○ No prompt file found for {}", app.as_str()),
                Err(e) => log::warn!("✗ Failed to import prompt for {}: {e}", app.as_str()),
            }
        }
    }

    /// 首次启动时从现有提示词文件自动导入（如果存在）
    /// 返回导入的数量
    pub fn import_from_file_on_first_launch(
        state: &AppState,
        app: AppType,
    ) -> Result<usize, AppError> {
        let file_access = PromptFileAccess::acquire(&app)?;
        if file_access.detached {
            return Ok(0);
        }
        // 幂等性保护：该应用已有提示词则跳过
        let existing = state.db.get_prompts(&app)?;
        if !existing.is_empty() {
            return Ok(0);
        }

        let file_path = prompt_file_path(&app)?;

        // 读取文件内容。Pi 与交互式管理路径共用限长读取和协调锁。
        let content = if matches!(app, AppType::Pi) {
            match PiAgentsFileGuard::acquire().and_then(|guard| guard.read()) {
                Ok(snapshot) => match snapshot.content {
                    Some(content) => content,
                    None => return Ok(0),
                },
                Err(error) => {
                    log::warn!("读取提示词文件失败: {file_path:?}, 错误: {error}");
                    return Ok(0);
                }
            }
        } else {
            if !file_path.exists() {
                return Ok(0);
            }
            match std::fs::read_to_string(&file_path) {
                Ok(content) => content,
                Err(error) => {
                    log::warn!("读取提示词文件失败: {file_path:?}, 错误: {error}");
                    return Ok(0);
                }
            }
        };

        validate_prompt_content(&app, &content)?;
        // 检查内容是否为空
        if content.trim().is_empty() {
            return Ok(0);
        }

        log::info!("发现提示词文件，自动导入: {file_path:?}");

        // 创建提示词对象
        let timestamp = get_unix_timestamp()?;
        let id = format!("auto-imported-{timestamp}");
        let prompt = Prompt {
            id: id.clone(),
            name: format!(
                "Auto-imported Prompt {}",
                chrono::Local::now().format("%Y-%m-%d %H:%M")
            ),
            content,
            description: Some("Automatically imported on first launch".to_string()),
            // Pi derives active state from AGENTS.md. Other apps retain their
            // established persisted prompt selection.
            enabled: !matches!(app, AppType::Pi),
            created_at: Some(timestamp),
            updated_at: Some(timestamp),
        };

        // 保存到数据库
        state.db.save_prompt(&app, &prompt)?;

        log::info!("自动导入完成: {}", app.as_str());
        Ok(1)
    }
}

static MCODE_PROMPT_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
static STEPCODE_PROMPT_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn prompt_write_lock(app: &AppType) -> Option<&'static std::sync::Mutex<()>> {
    match app {
        AppType::Mcode => Some(&MCODE_PROMPT_LOCK),
        AppType::StepCode => Some(&STEPCODE_PROMPT_LOCK),
        _ => None,
    }
}

fn save_prompts_in_transaction(
    db: &crate::database::Database,
    app: &AppType,
    prompts: &IndexMap<String, Prompt>,
) -> Result<(), AppError> {
    if *app == AppType::Mcode {
        return db.save_mcode_prompts(prompts);
    }
    let mut conn = crate::database::lock_recovering(&db.conn)?;
    let transaction = conn
        .transaction()
        .map_err(|e| AppError::Database(e.to_string()))?;
    for prompt in prompts.values() {
        transaction
            .execute(
                "INSERT OR REPLACE INTO prompts (
                    id, app_type, name, content, description, enabled, created_at, updated_at
                ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                rusqlite::params![
                    prompt.id,
                    app,
                    prompt.name,
                    prompt.content,
                    prompt.description,
                    prompt.enabled,
                    prompt.created_at,
                    prompt.updated_at,
                ],
            )
            .map_err(|e| AppError::Database(e.to_string()))?;
    }
    transaction
        .commit()
        .map_err(|e| AppError::Database(e.to_string()))
}

fn write_and_commit_prompt(
    app: &AppType,
    target_path: &Path,
    content: &str,
    commit: impl FnOnce() -> Result<(), AppError>,
) -> Result<(), AppError> {
    validate_prompt_content(app, content)?;
    warn_if_prompt_shadowed(app, target_path);
    crate::mcode_config::write_and_commit(
        target_path,
        || write_text_file(target_path, content),
        commit,
    )
}

fn upsert_atomic_prompt(
    state: &AppState,
    app: &AppType,
    id: &str,
    prompt: Prompt,
    target_path: &Path,
) -> Result<(), AppError> {
    let _guard = prompt_write_lock(app).map(crate::sync_utils::lock_file_operation);
    validate_prompt_content(app, &prompt.content)?;
    let prompts = state.db.get_prompts(app)?;
    let clear_live = !prompt.enabled
        && prompts.get(id).is_some_and(|previous| previous.enabled)
        && !prompts
            .iter()
            .any(|(key, prompt)| key != id && prompt.enabled)
        && target_path.exists();
    if !prompt.enabled && !clear_live {
        return state.db.save_prompt(app, &prompt);
    }
    write_and_commit_prompt(
        app,
        target_path,
        if clear_live { "" } else { &prompt.content },
        || state.db.save_prompt(app, &prompt),
    )
}

fn enable_atomic_prompt(
    state: &AppState,
    app: &AppType,
    id: &str,
    target_path: &Path,
) -> Result<(), AppError> {
    let _guard = prompt_write_lock(app).map(crate::sync_utils::lock_file_operation);
    let mut prompts = state.db.get_prompts(app)?;
    let target = prompts
        .get(id)
        .ok_or_else(|| AppError::InvalidInput(format!("提示词 {id} 不存在")))?;
    validate_prompt_content(app, &target.content)?;

    let live_content = match std::fs::read_to_string(target_path) {
        Ok(content) => content,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(error) => return Err(AppError::io(target_path, error)),
    };
    if !live_content.trim().is_empty() {
        let timestamp = get_unix_timestamp()?;
        if let Some(current) = prompts.values_mut().find(|prompt| prompt.enabled) {
            current.content = live_content;
            current.updated_at = Some(timestamp);
        } else if !prompts
            .values()
            .any(|prompt| prompt.content.trim() == live_content.trim())
        {
            let backup_id = format!("backup-{}", uuid::Uuid::new_v4());
            prompts.insert(
                backup_id.clone(),
                Prompt {
                    id: backup_id,
                    name: format!(
                        "原始提示词 {}",
                        chrono::Local::now().format("%Y-%m-%d %H:%M")
                    ),
                    content: live_content,
                    description: Some("自动备份的原始提示词".to_string()),
                    enabled: false,
                    created_at: Some(timestamp),
                    updated_at: Some(timestamp),
                },
            );
        }
    }
    for (key, prompt) in &mut prompts {
        prompt.enabled = key == id;
    }
    write_and_commit_prompt(app, target_path, &prompts[id].content, || {
        save_prompts_in_transaction(&state.db, app, &prompts)
    })
}

fn pi_active_prompt_id(
    prompts: &IndexMap<String, Prompt>,
    live_content: Option<&str>,
) -> Option<String> {
    let live_content = live_content?;
    prompts
        .iter()
        .find(|(_, prompt)| prompt.content == live_content)
        .map(|(id, _)| id.clone())
}

fn unique_pi_backup_id(prompts: &IndexMap<String, Prompt>, timestamp: i64) -> String {
    let base = format!("backup-{timestamp}");
    if !prompts.contains_key(&base) {
        return base;
    }
    for suffix in 2_u64.. {
        let candidate = format!("{base}-{suffix}");
        if !prompts.contains_key(&candidate) {
            return candidate;
        }
    }
    unreachable!("the backup suffix space is finite only after u64 exhaustion")
}

fn get_pi_prompts(state: &AppState) -> Result<IndexMap<String, Prompt>, AppError> {
    let guard = PiAgentsFileGuard::acquire()?;
    let mut prompts = state.db.get_prompts(&AppType::Pi)?;
    let snapshot = guard.read()?;
    let active_id = pi_active_prompt_id(&prompts, snapshot.content.as_deref());

    for (id, prompt) in &mut prompts {
        prompt.enabled = active_id.as_ref() == Some(id);
    }
    Ok(prompts)
}

fn upsert_pi_prompt(state: &AppState, id: &str, prompt: Prompt) -> Result<(), AppError> {
    if prompt.id != id {
        return Err(AppError::InvalidInput(
            "Pi prompt id does not match the requested id".to_string(),
        ));
    }

    let guard = PiAgentsFileGuard::acquire()?;
    let prompts = state.db.get_prompts(&AppType::Pi)?;
    let snapshot = guard.read()?;
    let was_active =
        pi_active_prompt_id(&prompts, snapshot.content.as_deref()).as_deref() == Some(id);
    let previous = prompts.get(id).cloned();
    let requested_active = prompt.enabled;
    let mut stored = prompt;
    stored.enabled = false;

    if requested_active && !was_active {
        return Err(AppError::Conflict(
            "Pi AGENTS.md changed outside CC Switch; reload before editing it".to_string(),
        ));
    }

    persist_pi_prompt_with_native_update(state, id, &stored, previous.as_ref(), || {
        if requested_active {
            guard.replace(&snapshot.revision, &stored.content)
        } else if was_active {
            guard.delete(&snapshot.revision)
        } else {
            Ok(())
        }
    })
}

fn persist_pi_prompt_with_native_update(
    state: &AppState,
    id: &str,
    stored: &Prompt,
    previous: Option<&Prompt>,
    update_native: impl FnOnce() -> Result<(), AppError>,
) -> Result<(), AppError> {
    state.db.save_prompt(&AppType::Pi, stored)?;
    let rollback = || match previous {
        Some(previous) => state.db.save_prompt(&AppType::Pi, previous),
        None => state.db.delete_prompt(&AppType::Pi, id),
    };
    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(update_native));
    if let Err(native_error) = crate::sync_utils::resume_after_rollback(outcome, rollback) {
        if let Err(rollback_error) = rollback() {
            return Err(AppError::Message(format!(
                "Pi prompt update failed ({native_error}); database rollback also failed: {rollback_error}"
            )));
        }
        return Err(native_error);
    }
    Ok(())
}

fn enable_pi_prompt(state: &AppState, id: &str) -> Result<(), AppError> {
    let guard = PiAgentsFileGuard::acquire()?;
    let prompts = state.db.get_prompts(&AppType::Pi)?;
    let target = prompts
        .get(id)
        .cloned()
        .ok_or_else(|| AppError::InvalidInput(format!("提示词 {id} 不存在")))?;
    let snapshot = guard.read()?;

    if let Some(content) = snapshot.content.as_ref() {
        let already_saved = prompts.values().any(|prompt| prompt.content == *content);
        if !content.trim().is_empty() && !already_saved {
            let timestamp = get_unix_timestamp()?;
            let backup = Prompt {
                id: unique_pi_backup_id(&prompts, timestamp),
                name: format!(
                    "原始提示词 {}",
                    chrono::Local::now().format("%Y-%m-%d %H:%M")
                ),
                content: content.clone(),
                description: Some("自动备份的原始提示词".to_string()),
                enabled: false,
                created_at: Some(timestamp),
                updated_at: Some(timestamp),
            };
            state.db.save_prompt(&AppType::Pi, &backup)?;
        }
    }

    guard.replace(&snapshot.revision, &target.content)
}

fn delete_pi_prompt(state: &AppState, id: &str) -> Result<(), AppError> {
    let guard = PiAgentsFileGuard::acquire()?;
    let prompts = state.db.get_prompts(&AppType::Pi)?;
    let snapshot = guard.read()?;
    if pi_active_prompt_id(&prompts, snapshot.content.as_deref()).as_deref() == Some(id) {
        return Err(AppError::InvalidInput("无法删除已启用的提示词".to_string()));
    }
    state.db.delete_prompt(&AppType::Pi, id)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{
        enable_atomic_prompt, project_prompt_set_to_path, upsert_atomic_prompt, PromptService,
    };
    use crate::app_config::AppType;
    use crate::database::Database;
    use crate::prompt::Prompt;
    use crate::store::AppState;
    use indexmap::IndexMap;
    use std::sync::Arc;
    use tempfile::tempdir;

    fn prompt(id: &str, content: &str, enabled: bool) -> Prompt {
        Prompt {
            id: id.to_string(),
            name: id.to_string(),
            content: content.to_string(),
            description: None,
            enabled,
            created_at: None,
            updated_at: None,
        }
    }

    fn set_query_only(state: &AppState, on: bool) {
        let sql = if on {
            "PRAGMA query_only = ON"
        } else {
            "PRAGMA query_only = OFF"
        };
        state.db.conn.lock().unwrap().execute_batch(sql).unwrap();
    }

    #[test]
    #[serial_test::serial]
    fn prompt_list_leaves_the_file_alone_while_the_prompts_feature_is_off() {
        use super::{prompt_file_path, PromptService};
        use crate::scope::{disable_features_for_test, Feature};
        use crate::{database::Database, store::AppState};
        use std::sync::Arc;

        let _home = crate::test_support::TempUserHome::new();
        let state = AppState::new(Arc::new(Database::memory().unwrap()));
        state
            .db
            .save_prompt(&AppType::Claude, &prompt("active", "saved", true))
            .unwrap();
        let path = prompt_file_path(&AppType::Claude).unwrap();
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, "edited by hand").unwrap();

        {
            let _off = disable_features_for_test(&[Feature::Prompts]);
            let listed = PromptService::get_prompts(&state, AppType::Claude).unwrap();
            assert_eq!(listed["active"].content, "saved");
            let stored = state.db.get_prompts(&AppType::Claude).unwrap();
            assert_eq!(stored["active"].content, "saved");
        }

        // 重新打开后第一次读列表才回填，文件本身始终没被改
        let listed = PromptService::get_prompts(&state, AppType::Claude).unwrap();
        assert_eq!(listed["active"].content, "edited by hand");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "edited by hand");
    }

    #[test]
    #[serial_test::serial]
    fn resuming_an_app_keeps_a_hand_edited_file_and_only_creates_a_missing_one() {
        use super::{prompt_file_path, PromptService};
        use crate::{database::Database, store::AppState};
        use std::sync::Arc;

        let _home = crate::test_support::TempUserHome::new();
        for app in [AppType::Claude, AppType::StepCode] {
            let state = AppState::new(Arc::new(Database::memory().unwrap()));
            state
                .db
                .save_prompt(&app, &prompt("active", "saved", true))
                .unwrap();
            let path = prompt_file_path(&app).unwrap();
            assert!(!path.exists());

            PromptService::resume_for_app(&state, app.clone()).unwrap();
            assert_eq!(std::fs::read_to_string(&path).unwrap(), "saved", "{app:?}");

            std::fs::write(&path, "edited by hand").unwrap();
            PromptService::resume_for_app(&state, app.clone()).unwrap();
            assert_eq!(
                std::fs::read_to_string(&path).unwrap(),
                "edited by hand",
                "{app:?}"
            );
            // 读回启用的那条，也不另存备份
            let stored = state.db.get_prompts(&app).unwrap();
            assert_eq!(stored.len(), 1, "{app:?}");
            assert_eq!(stored["active"].content, "edited by hand", "{app:?}");
        }
    }

    #[test]
    fn mcode_prompt_database_failure_restores_edits_disables_and_new_files() {
        let temp = tempdir().unwrap();
        let path = temp.path().join("AGENTS.md");
        let state = AppState::new(Arc::new(Database::memory().unwrap()));
        state
            .db
            .save_prompt(&AppType::Mcode, &prompt("active", "original", true))
            .unwrap();
        std::fs::write(&path, "native original").unwrap();
        set_query_only(&state, true);
        for changed in [
            prompt("active", "edited", true),
            prompt("active", "original", false),
        ] {
            assert!(
                upsert_atomic_prompt(&state, &AppType::Mcode, "active", changed, &path).is_err()
            );
            assert_eq!(std::fs::read_to_string(&path).unwrap(), "native original");
            let saved = state.db.get_prompts(&AppType::Mcode).unwrap();
            assert!(saved["active"].enabled);
            assert_eq!(saved["active"].content, "original");
        }
        std::fs::remove_file(&path).unwrap();
        assert!(upsert_atomic_prompt(
            &state,
            &AppType::Mcode,
            "new",
            prompt("new", "new content", true),
            &path
        )
        .is_err());
        assert!(!path.exists());
        assert!(!state
            .db
            .get_prompts(&AppType::Mcode)
            .unwrap()
            .contains_key("new"));
        set_query_only(&state, false);
        upsert_atomic_prompt(
            &state,
            &AppType::Mcode,
            "active",
            prompt("active", "edited", true),
            &path,
        )
        .unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "edited");
        upsert_atomic_prompt(
            &state,
            &AppType::Mcode,
            "active",
            prompt("active", "edited", false),
            &path,
        )
        .unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "");
        assert!(!state.db.get_prompts(&AppType::Mcode).unwrap()["active"].enabled);
    }

    #[test]
    fn mcode_prompt_activation_rolls_back_partial_database_writes_and_retries() {
        let temp = tempdir().unwrap();
        let path = temp.path().join("AGENTS.md");
        let state = AppState::new(Arc::new(Database::memory().unwrap()));
        state
            .db
            .save_prompt(&AppType::Mcode, &prompt("a-current", "stored", true))
            .unwrap();
        state
            .db
            .save_prompt(&AppType::Mcode, &prompt("z-target", "target", false))
            .unwrap();
        std::fs::write(&path, "native edit").unwrap();
        state
            .db
            .conn
            .lock()
            .unwrap()
            .execute_batch(
                "CREATE TRIGGER reject_target BEFORE INSERT ON prompts
             WHEN NEW.app_type = 'mcode' AND NEW.id = 'z-target'
             BEGIN SELECT RAISE(ABORT, 'test write failure'); END;",
            )
            .unwrap();
        assert!(enable_atomic_prompt(&state, &AppType::Mcode, "z-target", &path).is_err());
        let saved = state.db.get_prompts(&AppType::Mcode).unwrap();
        assert_eq!(saved["a-current"].content, "stored");
        assert!(saved["a-current"].enabled);
        assert!(!saved["z-target"].enabled);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "native edit");
        state
            .db
            .conn
            .lock()
            .unwrap()
            .execute_batch("DROP TRIGGER reject_target;")
            .unwrap();
        enable_atomic_prompt(&state, &AppType::Mcode, "z-target", &path).unwrap();
        let saved = state.db.get_prompts(&AppType::Mcode).unwrap();
        assert_eq!(saved["a-current"].content, "native edit");
        assert!(!saved["a-current"].enabled);
        assert!(saved["z-target"].enabled);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "target");
    }

    #[test]
    fn mcode_prompt_activation_preserves_unmanaged_file_when_database_is_read_only() {
        let temp = tempdir().unwrap();
        let path = temp.path().join("AGENTS.md");
        let state = AppState::new(Arc::new(Database::memory().unwrap()));
        state
            .db
            .save_prompt(&AppType::Mcode, &prompt("target", "managed", false))
            .unwrap();
        std::fs::write(&path, "unmanaged").unwrap();
        set_query_only(&state, true);
        assert!(enable_atomic_prompt(&state, &AppType::Mcode, "target", &path).is_err());
        assert_eq!(state.db.get_prompts(&AppType::Mcode).unwrap().len(), 1);
        assert!(!state.db.get_prompts(&AppType::Mcode).unwrap()["target"].enabled);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "unmanaged");
        set_query_only(&state, false);
        enable_atomic_prompt(&state, &AppType::Mcode, "target", &path).unwrap();
        let saved = state.db.get_prompts(&AppType::Mcode).unwrap();
        assert_eq!(saved.len(), 2);
        assert!(saved
            .values()
            .any(|prompt| !prompt.enabled && prompt.content == "unmanaged"));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "managed");
    }

    #[test]
    fn restored_prompt_projection_writes_the_enabled_content() {
        let temp = tempdir().expect("tempdir");
        let path = temp.path().join("AGENTS.md");
        let mut prompts = IndexMap::new();
        prompts.insert("off".to_string(), prompt("off", "old", false));
        prompts.insert("on".to_string(), prompt("on", "restored", true));

        let warning = project_prompt_set_to_path(&prompts, &path).expect("project prompt");
        assert!(warning.is_none());
        assert_eq!(
            std::fs::read_to_string(path).expect("read prompt"),
            "restored"
        );
    }

    #[test]
    fn restored_prompt_projection_preserves_the_live_file_when_none_are_enabled() {
        let temp = tempdir().expect("tempdir");
        let path = temp.path().join("AGENTS.md");
        std::fs::write(&path, "local content").expect("seed live prompt file");
        let mut prompts = IndexMap::new();
        prompts.insert("off".to_string(), prompt("off", "managed", false));

        let warning = project_prompt_set_to_path(&prompts, &path).expect("project prompt");
        assert!(warning.is_none());
        // The live file is not part of the sync payload, so a restore with no
        // enabled prompt must not wipe local content it never contained.
        assert_eq!(
            std::fs::read_to_string(path).expect("read prompt"),
            "local content"
        );
    }

    #[test]
    fn restored_prompt_projection_selects_the_first_enabled_prompt_deterministically() {
        let temp = tempdir().expect("tempdir");
        let path = temp.path().join("AGENTS.md");
        let mut prompts = IndexMap::new();
        prompts.insert("first".to_string(), prompt("first", "first body", true));
        prompts.insert("second".to_string(), prompt("second", "second body", true));

        let warning = project_prompt_set_to_path(&prompts, &path)
            .expect("project prompt")
            .expect("duplicate enabled prompts should warn");
        assert!(warning.contains("first, second"));
        assert_eq!(
            std::fs::read_to_string(path).expect("read prompt"),
            "first body"
        );
    }

    #[test]
    #[serial_test::serial]
    fn stepcode_prompt_atomic_write_and_commit_rolls_back_on_db_failure() {
        let _agent = crate::stepcode_config::test_support::TestAgentDir::new();
        let path = crate::prompt_files::prompt_file_path(&AppType::StepCode).unwrap();
        std::fs::write(
            path.parent().unwrap().join("AGENTS.override.md"),
            "override",
        )
        .unwrap();

        let state = AppState::new(Arc::new(Database::memory().unwrap()));
        state
            .db
            .save_prompt(&AppType::StepCode, &prompt("active", "original", true))
            .unwrap();
        state
            .db
            .save_prompt(&AppType::StepCode, &prompt("target", "switched", false))
            .unwrap();
        std::fs::write(&path, "native original").unwrap();

        set_query_only(&state, true);
        assert!(PromptService::upsert_prompt(
            &state,
            AppType::StepCode,
            "active",
            prompt("active", "edited", true),
        )
        .is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "native original");
        assert!(PromptService::enable_prompt(&state, AppType::StepCode, "target").is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "native original");
        assert!(!state.db.get_prompts(&AppType::StepCode).unwrap()["target"].enabled);

        set_query_only(&state, false);
        PromptService::enable_prompt(&state, AppType::StepCode, "target").unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "switched");
        let saved = state.db.get_prompts(&AppType::StepCode).unwrap();
        assert!(!saved["active"].enabled);
        assert_eq!(saved["active"].content, "native original");
        assert!(saved["target"].enabled);
    }
}

#[cfg(test)]
mod pi_prompt_tests {
    use super::*;
    use crate::database::Database;
    use crate::pi_config::test_support::TestAgentDir;
    use serial_test::serial;
    use std::sync::Arc;

    fn prompt(enabled: bool) -> Prompt {
        Prompt {
            id: "test-prompt".to_string(),
            name: "Test prompt".to_string(),
            content: "managed content".to_string(),
            description: None,
            enabled,
            created_at: Some(1),
            updated_at: Some(1),
        }
    }

    #[test]
    #[serial]
    fn pi_active_prompt_is_derived_from_agents_file() {
        let _agent = TestAgentDir::new();
        let state = AppState::new(Arc::new(
            Database::memory().expect("create in-memory database"),
        ));
        state
            .db
            .save_prompt(&AppType::Pi, &prompt(true))
            .expect("save prompt");

        let saved = PromptService::get_prompts(&state, AppType::Pi).expect("load prompts");
        assert!(!saved["test-prompt"].enabled);

        let path = prompt_file_path(&AppType::Pi).expect("prompt path");
        write_text_file(&path, "managed content").expect("write AGENTS.md");
        let active = PromptService::get_prompts(&state, AppType::Pi).expect("load prompts");
        assert!(active["test-prompt"].enabled);

        write_text_file(&path, "external edit").expect("edit AGENTS.md externally");
        let drifted = PromptService::get_prompts(&state, AppType::Pi).expect("load prompts");
        assert!(!drifted["test-prompt"].enabled);
        assert!(
            PromptService::upsert_prompt(&state, AppType::Pi, "test-prompt", prompt(true),)
                .is_err()
        );
        assert_eq!(
            std::fs::read_to_string(&path).expect("read AGENTS.md"),
            "external edit"
        );

        write_text_file(&path, "managed content").expect("restore AGENTS.md");
        PromptService::upsert_prompt(&state, AppType::Pi, "test-prompt", prompt(false))
            .expect("disable prompt");
        assert!(!path.exists());
    }

    #[test]
    #[serial]
    fn generic_prompt_projection_does_not_rewrite_pi_agents_file() {
        let _agent = TestAgentDir::new();
        let state = AppState::new(Arc::new(
            Database::memory().expect("create in-memory database"),
        ));
        state
            .db
            .save_prompt(&AppType::Pi, &prompt(false))
            .expect("save Pi prompt");

        let path = prompt_file_path(&AppType::Pi).expect("prompt path");
        write_text_file(&path, "native instructions").expect("write AGENTS.md");

        PromptService::sync_to_live(&state, AppType::Pi).expect("sync prompts");

        assert_eq!(
            std::fs::read_to_string(path).expect("read AGENTS.md"),
            "native instructions"
        );
    }

    #[test]
    #[serial]
    fn editing_an_inactive_duplicate_pi_prompt_preserves_agents_file() {
        let _agent = TestAgentDir::new();
        let state = AppState::new(Arc::new(
            Database::memory().expect("create in-memory database"),
        ));
        let first = prompt(false);
        let mut duplicate = first.clone();
        duplicate.id = "duplicate-prompt".to_string();
        duplicate.name = "Duplicate prompt".to_string();
        duplicate.created_at = Some(2);
        state
            .db
            .save_prompt(&AppType::Pi, &first)
            .expect("save first prompt");
        state
            .db
            .save_prompt(&AppType::Pi, &duplicate)
            .expect("save duplicate prompt");
        let path = prompt_file_path(&AppType::Pi).expect("prompt path");
        write_text_file(&path, "managed content").expect("write AGENTS.md");

        let hydrated = PromptService::get_prompts(&state, AppType::Pi).expect("load prompts");
        assert!(hydrated["test-prompt"].enabled);
        assert!(!hydrated["duplicate-prompt"].enabled);

        duplicate.content = "edited duplicate".to_string();
        PromptService::upsert_prompt(&state, AppType::Pi, "duplicate-prompt", duplicate)
            .expect("edit inactive duplicate");

        assert_eq!(
            std::fs::read_to_string(&path).expect("read AGENTS.md"),
            "managed content"
        );
        let refreshed = PromptService::get_prompts(&state, AppType::Pi).expect("reload prompts");
        assert!(refreshed["test-prompt"].enabled);
        assert!(!refreshed["duplicate-prompt"].enabled);
    }

    #[test]
    #[serial]
    fn failed_pi_native_update_restores_the_previous_database_prompt() {
        let _agent = TestAgentDir::new();
        let state = AppState::new(Arc::new(
            Database::memory().expect("create in-memory database"),
        ));
        let previous = prompt(false);
        state
            .db
            .save_prompt(&AppType::Pi, &previous)
            .expect("save previous prompt");
        let mut edited = previous.clone();
        edited.content = "edited content".to_string();

        let result = persist_pi_prompt_with_native_update(
            &state,
            &edited.id,
            &edited,
            Some(&previous),
            || Err(AppError::Message("native write failed".to_string())),
        );

        assert!(result.is_err());
        let saved = state.db.get_prompts(&AppType::Pi).expect("reload prompts");
        assert_eq!(saved["test-prompt"].content, "managed content");
    }

    #[test]
    #[serial]
    fn panicking_pi_native_update_restores_the_database_prompt() {
        let _agent = TestAgentDir::new();
        let state = AppState::new(Arc::new(Database::memory().unwrap()));
        let previous = prompt(false);
        state.db.save_prompt(&AppType::Pi, &previous).unwrap();
        let mut edited = previous.clone();
        edited.content = "interrupted edit".to_string();
        assert!(std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _ = persist_pi_prompt_with_native_update(
                &state,
                &edited.id,
                &edited,
                Some(&previous),
                || panic!("native write interrupted"),
            );
        }))
        .is_err());
        assert_eq!(
            state.db.get_prompts(&AppType::Pi).unwrap()[&previous.id].content,
            previous.content
        );
    }

    #[test]
    fn pi_backup_ids_do_not_replace_an_existing_same_second_backup() {
        let mut prompts = IndexMap::new();
        let mut first = prompt(false);
        first.id = "backup-42".to_string();
        prompts.insert(first.id.clone(), first);
        let mut second = prompt(false);
        second.id = "backup-42-2".to_string();
        prompts.insert(second.id.clone(), second);

        assert_eq!(unique_pi_backup_id(&prompts, 42), "backup-42-3");
    }

    #[test]
    #[serial]
    fn workbuddy_sync_preserving_existing_backs_up_target_before_overwrite() {
        let home = crate::test_support::TestHome::new();
        let prev = crate::settings::get_settings();

        let settings = crate::settings::AppSettings {
            workbuddy_edition: Some(crate::workbuddy_config::WorkBuddyEdition::Global),
            ..Default::default()
        };
        crate::settings::update_settings(settings).unwrap();

        let state = AppState::new(Arc::new(
            Database::memory().expect("create in-memory database"),
        ));
        let enabled = Prompt {
            id: "enabled".to_string(),
            name: "Enabled".to_string(),
            content: "cn active prompt".to_string(),
            description: None,
            enabled: true,
            created_at: Some(1),
            updated_at: Some(1),
        };
        state
            .db
            .save_prompt(&AppType::WorkBuddy, &enabled)
            .expect("save enabled prompt");

        let ai_memory = home.path().join(".workbuddy-ai/MEMORY.md");
        write_text_file(&ai_memory, "handwritten global memory").expect("write target MEMORY.md");

        PromptService::sync_to_live_preserving_existing(&state, AppType::WorkBuddy)
            .expect("sync with backup");

        // 目标文件被启用的提示词覆盖，原内容进了未启用备份，且启用项内容未被回填改写
        assert_eq!(
            std::fs::read_to_string(&ai_memory).expect("read target MEMORY.md"),
            "cn active prompt"
        );
        let saved = state
            .db
            .get_prompts(&AppType::WorkBuddy)
            .expect("load prompts");
        assert_eq!(saved["enabled"].content, "cn active prompt");
        assert!(saved["enabled"].enabled);
        let backups: Vec<_> = saved
            .values()
            .filter(|p| p.id.starts_with("backup-"))
            .collect();
        assert_eq!(backups.len(), 1);
        assert!(!backups[0].enabled);
        assert_eq!(backups[0].content, "handwritten global memory");

        // 再次同步若内容已匹配库内提示词，不重复备份
        write_text_file(&ai_memory, "handwritten global memory").expect("rewrite same content");
        PromptService::sync_to_live_preserving_existing(&state, AppType::WorkBuddy)
            .expect("second sync without duplicate backup");
        let saved_again = state
            .db
            .get_prompts(&AppType::WorkBuddy)
            .expect("reload prompts");
        assert_eq!(
            saved_again
                .values()
                .filter(|p| p.id.starts_with("backup-"))
                .count(),
            1
        );

        crate::settings::update_settings(prev).unwrap();
    }

    #[test]
    #[serial]
    fn workbuddy_sync_preserving_existing_leaves_target_untouched_when_none_enabled() {
        let home = crate::test_support::TestHome::new();
        let prev = crate::settings::get_settings();

        let settings = crate::settings::AppSettings {
            workbuddy_edition: Some(crate::workbuddy_config::WorkBuddyEdition::Global),
            ..Default::default()
        };
        crate::settings::update_settings(settings).unwrap();

        let state = AppState::new(Arc::new(
            Database::memory().expect("create in-memory database"),
        ));
        let disabled = Prompt {
            id: "disabled".to_string(),
            name: "Disabled".to_string(),
            content: "unused".to_string(),
            description: None,
            enabled: false,
            created_at: Some(1),
            updated_at: Some(1),
        };
        state
            .db
            .save_prompt(&AppType::WorkBuddy, &disabled)
            .expect("save disabled prompt");

        let ai_memory = home.path().join(".workbuddy-ai/MEMORY.md");
        write_text_file(&ai_memory, "keep me untouched").expect("write target MEMORY.md");

        PromptService::sync_to_live_preserving_existing(&state, AppType::WorkBuddy)
            .expect("sync without enabled prompt");

        assert_eq!(
            std::fs::read_to_string(&ai_memory).expect("read target MEMORY.md"),
            "keep me untouched"
        );
        let saved = state
            .db
            .get_prompts(&AppType::WorkBuddy)
            .expect("load prompts");
        assert_eq!(saved.len(), 1);

        crate::settings::update_settings(prev).unwrap();
    }
}
