use indexmap::IndexMap;
use std::path::Path;

use crate::app_config::AppType;
use crate::config::write_text_file;
use crate::error::AppError;
use crate::prompt::Prompt;
use crate::prompt_files::{prompt_file_path, validate_prompt_content};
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
    /// Clear only the unchanged live content owned by a deleted local selection.
    pub(crate) fn remove_deleted_projection(
        state: &AppState,
        app: &AppType,
        previous: &Prompt,
    ) -> Result<(), AppError> {
        if *app == AppType::Pi {
            let guard = PiAgentsFileGuard::acquire()?;
            let prompts = state.db.get_prompts(app)?;
            if prompts.contains_key(&previous.id) || prompts.values().any(|prompt| prompt.enabled) {
                return Ok(());
            }
            let snapshot = guard.read()?;
            match snapshot.content.as_deref() {
                Some(content) if content == previous.content => guard.delete(&snapshot.revision)?,
                Some(_) => return Err(deleted_prompt_changed()),
                None => {}
            }
            return Ok(());
        }
        if !previous.enabled {
            return Ok(());
        }
        let _guard = lock_prompt_operations(app);
        let prompts = state.db.get_prompts(app)?;
        if prompts.contains_key(&previous.id) || prompts.values().any(|prompt| prompt.enabled) {
            return Ok(());
        }
        let path = prompt_file_path(app)?;
        match std::fs::read_to_string(&path) {
            Ok(content) if content == previous.content => {
                #[cfg(test)]
                if let Some(checkpoint) = BEFORE_DELETED_PROMPT_CLEAR.lock().unwrap().take() {
                    checkpoint();
                }
                write_text_file(&path, "")
            }
            Ok(content) if content.is_empty() => Ok(()),
            Ok(_) => Err(deleted_prompt_changed()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(AppError::io(&path, error)),
        }
    }

    pub fn get_prompts(
        state: &AppState,
        app: AppType,
    ) -> Result<IndexMap<String, Prompt>, AppError> {
        if matches!(app, AppType::Pi) {
            return get_pi_prompts(state);
        }
        // A restore replaces the DB before projecting it to live files. Keep
        // backfill outside that window, including calls outside the UI command.
        let Ok(_sync_guard) = super::sync_protocol::sync_mutex().try_lock() else {
            return state.db.get_prompts(&app);
        };
        let _guard = lock_prompt_operations(&app);
        let mut prompts = state.db.get_prompts(&app)?;
        // External editors change the live file without updating the saved
        // selection. Refresh only that selection; inactive templates are separate.
        if let Some(prompt) = prompts.values_mut().find(|prompt| prompt.enabled) {
            match read_prompt_file_content(&app) {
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
        if matches!(app, AppType::Pi) {
            return upsert_pi_prompt(state, id, prompt);
        }

        if app == AppType::Mcode {
            return upsert_mcode_prompt(state, id, prompt, &prompt_file_path(&app)?);
        }

        let _guard = lock_prompt_operations(&app);
        validate_prompt_content(&app, &prompt.content)?;
        let prompts = state.db.get_prompts(&app)?;
        // 只有停用最后一条启用中的提示词时才清空文件；新建、导入或重存
        // 停用条目时，文件可能是用户自己写的，必须原样保留
        let clear_live = !prompt.enabled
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
        if matches!(app, AppType::Pi) {
            return delete_pi_prompt(state, id);
        }
        let _guard = lock_prompt_operations(&app);
        let prompts = state.db.get_prompts(&app)?;

        if let Some(prompt) = prompts.get(id) {
            if prompt.enabled {
                return Err(AppError::InvalidInput("无法删除已启用的提示词".to_string()));
            }
        }

        state.db.delete_prompt(&app, id)?;
        Ok(())
    }

    pub fn enable_prompt(state: &AppState, app: AppType, id: &str) -> Result<(), AppError> {
        if matches!(app, AppType::Pi) {
            return enable_pi_prompt(state, id);
        }
        if app == AppType::Mcode {
            return enable_mcode_prompt(state, id, &prompt_file_path(&app)?);
        }

        let _guard = lock_prompt_operations(&app);
        // 回填当前 live 文件内容到已启用的提示词，或创建备份
        let target_path = prompt_file_path(&app)?;
        if target_path.exists() {
            if let Ok(live_content) = std::fs::read_to_string(&target_path) {
                if !live_content.trim().is_empty() {
                    let mut prompts = state.db.get_prompts(&app)?;

                    // 尝试回填到当前已启用的提示词
                    if let Some((enabled_id, enabled_prompt)) = prompts
                        .iter_mut()
                        .find(|(_, p)| p.enabled)
                        .map(|(id, p)| (id.clone(), p))
                    {
                        let timestamp = get_unix_timestamp()?;
                        enabled_prompt.content = live_content.clone();
                        enabled_prompt.updated_at = Some(timestamp);
                        log::info!("回填 live 提示词内容到已启用项: {enabled_id}");
                        state.db.save_prompt(&app, enabled_prompt)?;
                    } else {
                        // 没有已启用的提示词，则创建一次备份（避免重复备份）
                        let content_exists = prompts
                            .values()
                            .any(|p| p.content.trim() == live_content.trim());
                        if !content_exists {
                            let timestamp = std::time::SystemTime::now()
                                .duration_since(std::time::UNIX_EPOCH)
                                .unwrap_or_default()
                                .as_secs() as i64;
                            let backup_id = format!("backup-{timestamp}");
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
        let _guard = lock_prompt_operations(&app);
        read_prompt_file_content(&app)
    }

    /// Project the database SSOT to one application's managed prompt file.
    ///
    /// This deliberately does not call `enable_prompt`: restore paths must not
    /// read stale live content and write it back into the freshly imported DB.
    pub fn sync_to_live(state: &AppState, app: AppType) -> Result<(), AppError> {
        // Pi derives activation from its native AGENTS.md; its persisted prompt
        // rows are intentionally disabled and must not drive generic projection.
        if matches!(app, AppType::ClaudeDesktop | AppType::Pi) {
            return Ok(());
        }

        let _guard = lock_prompt_operations(&app);
        Self::sync_to_live_locked(state, app)
    }

    fn sync_to_live_locked(state: &AppState, app: AppType) -> Result<(), AppError> {
        let prompts = state.db.get_prompts(&app)?;
        let target_path = prompt_file_path(&app)?;
        if let Some(prompt) = prompts.values().find(|prompt| prompt.enabled) {
            validate_prompt_content(&app, &prompt.content)?;
        }
        if let Some(warning) = project_prompt_set_to_path(&prompts, &target_path)? {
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
        if matches!(app, AppType::ClaudeDesktop | AppType::Pi) {
            return Ok(());
        }

        let _guard = lock_prompt_operations(&app);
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

        Self::sync_to_live_locked(state, app)
    }

    /// Best-effort projection for every Prompt-capable application.
    pub fn sync_all_to_live(state: &AppState) -> Result<(), AppError> {
        let mut failures = Vec::new();
        for app in AppType::all() {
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

    /// 首次启动时从现有提示词文件自动导入（如果存在）
    /// 返回导入的数量
    pub fn import_from_file_on_first_launch(
        state: &AppState,
        app: AppType,
    ) -> Result<usize, AppError> {
        let pi_guard = if app == AppType::Pi {
            Some(PiAgentsFileGuard::acquire()?)
        } else {
            None
        };
        let _guard = (app != AppType::Pi).then(|| lock_prompt_operations(&app));
        // 幂等性保护：该应用已有提示词则跳过
        let existing = state.db.get_prompts(&app)?;
        if !existing.is_empty() {
            return Ok(0);
        }

        let file_path = prompt_file_path(&app)?;

        // 读取文件内容。Pi 与交互式管理路径共用限长读取和协调锁。
        let content = if let Some(guard) = pi_guard.as_ref() {
            match guard.read() {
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
        if state.db.save_prompt_from_first_launch(&app, &prompt)? {
            log::info!("自动导入完成: {}", app.as_str());
            Ok(1)
        } else {
            Ok(0)
        }
    }
}

fn deleted_prompt_changed() -> AppError {
    AppError::Conflict("Deleted prompt's native content changed outside CC Switch".into())
}

static MCODE_PROMPT_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
static PROMPT_OPERATION_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
#[cfg(test)]
static BEFORE_DELETED_PROMPT_CLEAR: std::sync::Mutex<Option<Box<dyn FnOnce() + Send>>> =
    std::sync::Mutex::new(None);
#[cfg(test)]
static PROMPT_LOCK_CONTENTION: std::sync::Mutex<Option<std::sync::mpsc::Sender<bool>>> =
    std::sync::Mutex::new(None);

/// File ownership checks, DB selection changes, and projection writes share this
/// guard. Pi uses its native guard and MiniMax Code retains its existing lock.
fn lock_prompt_operations(app: &AppType) -> std::sync::MutexGuard<'static, ()> {
    let lock = if *app == AppType::Mcode {
        &MCODE_PROMPT_LOCK
    } else {
        &PROMPT_OPERATION_LOCK
    };
    #[cfg(test)]
    if let Some(observer) = PROMPT_LOCK_CONTENTION.lock().unwrap().take() {
        let blocked = matches!(lock.try_lock(), Err(std::sync::TryLockError::WouldBlock));
        observer.send(blocked).unwrap();
    }
    crate::sync_utils::lock_file_operation(lock)
}

fn read_prompt_file_content(app: &AppType) -> Result<Option<String>, AppError> {
    let file_path = prompt_file_path(app)?;
    match std::fs::read_to_string(&file_path) {
        Ok(content) => Ok(Some(content)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(AppError::io(&file_path, error)),
    }
}

fn upsert_mcode_prompt(
    state: &AppState,
    id: &str,
    prompt: Prompt,
    target_path: &Path,
) -> Result<(), AppError> {
    let _guard = crate::sync_utils::lock_file_operation(&MCODE_PROMPT_LOCK);
    validate_prompt_content(&AppType::Mcode, &prompt.content)?;
    let prompts = state.db.get_prompts(&AppType::Mcode)?;
    let clear_live = !prompt.enabled
        && prompts.get(id).is_some_and(|previous| previous.enabled)
        && !prompts
            .iter()
            .any(|(key, prompt)| key != id && prompt.enabled)
        && target_path.exists();
    if !prompt.enabled && !clear_live {
        return state.db.save_prompt(&AppType::Mcode, &prompt);
    }
    crate::mcode_config::write_and_commit(
        target_path,
        || write_text_file(target_path, if clear_live { "" } else { &prompt.content }),
        || state.db.save_prompt(&AppType::Mcode, &prompt),
    )
}

fn enable_mcode_prompt(state: &AppState, id: &str, target_path: &Path) -> Result<(), AppError> {
    let _guard = crate::sync_utils::lock_file_operation(&MCODE_PROMPT_LOCK);
    let mut prompts = state.db.get_prompts(&AppType::Mcode)?;
    let target = prompts
        .get(id)
        .ok_or_else(|| AppError::InvalidInput(format!("提示词 {id} 不存在")))?;
    validate_prompt_content(&AppType::Mcode, &target.content)?;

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
    let content = &prompts[id].content;
    validate_prompt_content(&AppType::Mcode, content)?;
    crate::mcode_config::write_and_commit(
        target_path,
        || write_text_file(target_path, content),
        || state.db.save_mcode_prompts(&prompts),
    )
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
    use super::project_prompt_set_to_path;
    use crate::app_config::AppType;
    use crate::prompt::Prompt;
    use indexmap::IndexMap;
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

    #[test]
    #[serial_test::serial]
    fn deleted_prompt_cleanup_serializes_with_activation_and_enabled_edits() {
        use super::{PromptService, BEFORE_DELETED_PROMPT_CLEAR, PROMPT_LOCK_CONTENTION};
        use crate::{database::Database, store::AppState};
        use std::sync::{mpsc, Arc};
        use std::time::Duration;

        let _home = crate::test_support::TestHome::new();
        for enable_existing in [true, false] {
            let state = Arc::new(AppState::new(Arc::new(Database::memory().unwrap())));
            let previous = prompt("deleted", "old body", true);
            let next = prompt("next", "new body", false);
            state.db.save_prompt(&AppType::Claude, &next).unwrap();
            let path = crate::prompt_files::prompt_file_path(&AppType::Claude).unwrap();
            crate::config::write_text_file(&path, &previous.content).unwrap();
            let (read, after_read) = mpsc::channel();
            let (resume, resumed) = mpsc::channel();
            *BEFORE_DELETED_PROMPT_CLEAR.lock().unwrap() = Some(Box::new(move || {
                read.send(()).unwrap();
                resumed.recv().unwrap();
            }));
            let cleanup_state = state.clone();
            let cleanup = std::thread::spawn(move || {
                PromptService::remove_deleted_projection(
                    &cleanup_state,
                    &AppType::Claude,
                    &previous,
                )
            });
            after_read.recv_timeout(Duration::from_secs(5)).unwrap();
            let writer_state = state.clone();
            let (contended, contention) = mpsc::channel();
            *PROMPT_LOCK_CONTENTION.lock().unwrap() = Some(contended);
            let writer = std::thread::spawn(move || {
                if enable_existing {
                    PromptService::enable_prompt(&writer_state, AppType::Claude, "next")?;
                } else {
                    PromptService::upsert_prompt(
                        &writer_state,
                        AppType::Claude,
                        "next",
                        prompt("next", "new body", true),
                    )?;
                }
                Ok::<_, crate::error::AppError>(())
            });
            let writer_waited_for_cleanup = contention.recv_timeout(Duration::from_secs(5));
            resume.send(()).unwrap();
            cleanup.join().unwrap().unwrap();
            writer.join().unwrap().unwrap();
            assert!(writer_waited_for_cleanup.unwrap());
            assert_eq!(std::fs::read_to_string(&path).unwrap(), "new body");
            let saved = state.db.get_prompts(&AppType::Claude).unwrap();
            assert!(saved["next"].enabled);
            assert_eq!(saved["next"].content, "new body");
        }
    }

    #[test]
    fn mcode_prompt_database_failure_restores_edits_disables_and_new_files() {
        use super::upsert_mcode_prompt;
        use crate::{database::Database, store::AppState};
        use std::sync::Arc;

        let temp = tempdir().unwrap();
        let path = temp.path().join("AGENTS.md");
        let state = AppState::new(Arc::new(Database::memory().unwrap()));
        state
            .db
            .save_prompt(&AppType::Mcode, &prompt("active", "original", true))
            .unwrap();
        std::fs::write(&path, "native original").unwrap();
        state
            .db
            .conn
            .lock()
            .unwrap()
            .execute_batch("PRAGMA query_only = ON")
            .unwrap();
        for changed in [
            prompt("active", "edited", true),
            prompt("active", "original", false),
        ] {
            assert!(upsert_mcode_prompt(&state, "active", changed, &path).is_err());
            assert_eq!(std::fs::read_to_string(&path).unwrap(), "native original");
            let saved = state.db.get_prompts(&AppType::Mcode).unwrap();
            assert!(saved["active"].enabled);
            assert_eq!(saved["active"].content, "original");
        }
        std::fs::remove_file(&path).unwrap();
        assert!(
            upsert_mcode_prompt(&state, "new", prompt("new", "new content", true), &path).is_err()
        );
        assert!(!path.exists());
        assert!(!state
            .db
            .get_prompts(&AppType::Mcode)
            .unwrap()
            .contains_key("new"));
        state
            .db
            .conn
            .lock()
            .unwrap()
            .execute_batch("PRAGMA query_only = OFF")
            .unwrap();
        upsert_mcode_prompt(&state, "active", prompt("active", "edited", true), &path).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "edited");
        upsert_mcode_prompt(&state, "active", prompt("active", "edited", false), &path).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "");
        assert!(!state.db.get_prompts(&AppType::Mcode).unwrap()["active"].enabled);
    }

    #[test]
    fn mcode_prompt_activation_rolls_back_partial_database_writes_and_retries() {
        use super::enable_mcode_prompt;
        use crate::{database::Database, store::AppState};
        use std::sync::Arc;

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
        assert!(enable_mcode_prompt(&state, "z-target", &path).is_err());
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
        enable_mcode_prompt(&state, "z-target", &path).unwrap();
        let saved = state.db.get_prompts(&AppType::Mcode).unwrap();
        assert_eq!(saved["a-current"].content, "native edit");
        assert!(!saved["a-current"].enabled);
        assert!(saved["z-target"].enabled);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "target");
    }

    #[test]
    fn mcode_prompt_activation_preserves_unmanaged_file_when_database_is_read_only() {
        use super::enable_mcode_prompt;
        use crate::{database::Database, store::AppState};
        use std::sync::Arc;

        let temp = tempdir().unwrap();
        let path = temp.path().join("AGENTS.md");
        let state = AppState::new(Arc::new(Database::memory().unwrap()));
        state
            .db
            .save_prompt(&AppType::Mcode, &prompt("target", "managed", false))
            .unwrap();
        std::fs::write(&path, "unmanaged").unwrap();
        state
            .db
            .conn
            .lock()
            .unwrap()
            .execute_batch("PRAGMA query_only = ON")
            .unwrap();
        assert!(enable_mcode_prompt(&state, "target", &path).is_err());
        assert_eq!(state.db.get_prompts(&AppType::Mcode).unwrap().len(), 1);
        assert!(!state.db.get_prompts(&AppType::Mcode).unwrap()["target"].enabled);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "unmanaged");
        state
            .db
            .conn
            .lock()
            .unwrap()
            .execute_batch("PRAGMA query_only = OFF")
            .unwrap();
        enable_mcode_prompt(&state, "target", &path).unwrap();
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
