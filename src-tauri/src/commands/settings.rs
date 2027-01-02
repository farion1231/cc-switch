use crate::app_config::AppType;
use crate::error::AppError;
use tauri::{AppHandle, Emitter};
use tauri_plugin_updater::UpdaterExt;

/// 应用更新下载进度（通过 `update-download-progress` 事件发给前端）。
#[derive(Clone, serde::Serialize)]
struct UpdateDownloadProgress {
    downloaded: u64,
    total: Option<u64>,
}

/// 开启统一会话历史后，后台把官方会话迁进共享组的那一轮跑完了（或失败）。
const CODEX_UNIFY_MIGRATION_FINISHED_EVENT: &str = "codex-unify-migration-finished";

#[derive(Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct CodexUnifyMigrationFinished {
    migrated_state_rows: usize,
    migrated_jsonl_files: usize,
    error: Option<String>,
}

fn merge_settings_for_save(
    mut incoming: crate::settings::AppSettings,
    existing: &crate::settings::AppSettings,
) -> crate::settings::AppSettings {
    match (&mut incoming.webdav_sync, &existing.webdav_sync) {
        // incoming 没有 webdav → 保留现有
        (None, _) => {
            incoming.webdav_sync = existing.webdav_sync.clone();
        }
        // incoming 有 webdav 但密码为空，且现有有密码 → 填回现有密码
        // （get_settings_for_frontend 总是清空密码，所以通过 save_settings
        //   传入的空密码意味着"保持现有"而非"用户主动清空"）
        (Some(incoming_sync), Some(existing_sync))
            if incoming_sync.password.is_empty() && !existing_sync.password.is_empty() =>
        {
            incoming_sync.password = existing_sync.password.clone();
        }
        _ => {}
    }
    match (&mut incoming.s3_sync, &existing.s3_sync) {
        // incoming 没有 s3 → 保留现有
        (None, _) => {
            incoming.s3_sync = existing.s3_sync.clone();
        }
        // incoming 有 s3 但密钥为空，且现有有密钥 → 填回现有密钥
        (Some(incoming_sync), Some(existing_sync))
            if incoming_sync.secret_access_key.is_empty()
                && !existing_sync.secret_access_key.is_empty() =>
        {
            incoming_sync.secret_access_key = existing_sync.secret_access_key.clone();
        }
        _ => {}
    }
    // local_migrations 是纯后端状态（迁移完成标记），前端没有合法的修改场景，
    // 无条件取现有值。若按 incoming 透传：后端清掉 marker（如关闭统一会话
    // 开关）后、前端 query 缓存刷新前的一次全量保存会把旧 marker 重放回来，
    // 重新开启时被"复活"的标记挡住而漏迁。
    incoming.local_migrations = existing.local_migrations.clone();
    // 客户端地址只经 set_proxy_client_host 保存（它还要重写客户端）；全量保存带的是前端
    // 缓存里的旧值，透传会把刚保存的地址冲掉。
    incoming.proxy_client_host = existing.proxy_client_host.clone();
    // 轻量模式状态只由进入 / 退出轻量模式时写，前端缓存里的值总是旧的。
    incoming.lightweight_mode = existing.lightweight_mode;
    // 这个开关要同时改 ~/.cursor/hooks.json，只经 set_grok_desktop_usage_enabled 改。
    incoming.grok_desktop_usage = existing.grok_desktop_usage;
    // 启用名单只经 set_app_managed 改（停用前要先退出路由）；全量保存带的是前端缓存里的旧值。
    incoming.managed_apps = existing.managed_apps.clone();
    // 功能开关同理，只经 set_feature_enabled 改（重新打开时要补一次同步）。
    incoming.disabled_features = existing.disabled_features.clone();
    incoming
}

/// [`set_app_managed`] 做了什么，界面据此提示。
#[derive(Debug, Clone, Default, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppManagedChange {
    /// 名单有没有变（本来就是这个状态时为 false）
    pub changed: bool,
    /// 停用前把这个应用从路由模式切回了直连
    pub exited_route_mode: bool,
}

/// 启用或停用一个应用（应用页的开关）。
///
/// 停用：应用从界面和托盘消失，后端不再读写它的客户端文件（见 [`crate::scope`]）；库里的数据
/// 和客户端文件原样留着。在路由模式的先切回直连，否则客户端会一直指着本地地址。
///
/// 启用：把客户端里已有的供应商导进来，再把库里的 MCP、Skills 投影过去，补上停用期间错过的
/// 同步（应用里已有的同名 MCP 先认领，不会被删）；提示词以应用里的文件为准。都是尽力而为，
/// 失败只记日志。
#[tauri::command]
pub async fn set_app_managed(
    handle: tauri::AppHandle,
    state: tauri::State<'_, crate::store::AppState>,
    app: String,
    managed: bool,
) -> Result<AppManagedChange, AppError> {
    let app_type = <AppType as std::str::FromStr>::from_str(&app)?;
    let mut change = AppManagedChange::default();

    if !managed {
        if !crate::scope::app_enabled(&app_type) {
            return Ok(change);
        }
        // 先确认停得掉（至少留一个应用），再动客户端文件。
        crate::settings::get_settings().managed_apps_after(&app_type, false)?;
        if app_type.spec().route_mode && crate::mode::current::is_proxy(&app_type) {
            crate::mode::controller::exit(&state, &app_type)
                .await
                .map_err(AppError::Message)?;
            change.exited_route_mode = true;
            crate::commands::sync_grok_desktop_after_mode_change(&handle, &app_type).await;
        }
        change.changed = crate::settings::set_app_managed(&app_type, false)?;
    } else {
        change.changed = crate::settings::set_app_managed(&app_type, true)?;
        if change.changed {
            // 导入、写文件都可能等库锁或切换锁，放到阻塞线程池里跑（同 `run_db_task`）。
            let task_state = state.inner().clone();
            let task_app = app_type.clone();
            let imported = tauri::async_runtime::spawn_blocking(move || {
                import_existing_for_app(&task_state, &task_app)
            })
            .await;
            if let Err(error) = imported {
                log::warn!("启用 {app}：导入任务失败: {error}");
            }
            {
                // 逐条写 MCP 是「读 → 改 → 写回」，和切换供应商、重新同步用同一把锁（`resync_mcp_to_apps`）。
                let _guard = state
                    .proxy_service
                    .lock_switch_for_app(app_type.as_str())
                    .await;
                if let Err(err) = crate::services::McpService::resume_for_app(&state, &app_type) {
                    log::warn!("启用 {app}：写入 MCP 失败: {err}");
                }
            }
            let task_state = state.inner().clone();
            let task_app = app_type.clone();
            let projected = tauri::async_runtime::spawn_blocking(move || {
                resume_skills_and_prompts(&task_state, &task_app)
            })
            .await;
            if let Err(error) = projected {
                log::warn!("启用 {app}：写入任务失败: {error}");
            }
            if app_type == AppType::Codex {
                // 停用期间后台检查不重写模型目录，这时 Codex 可能升级过
                crate::services::provider::codex_official_models::recheck_bundled();
            }
        }
    }

    if change.changed {
        if app_type == AppType::GrokBuild {
            reconcile_grok_desktop_usage().await;
        }
        crate::tray::refresh_tray_menu(&handle);
    }
    Ok(change)
}

/// 打开或关掉一项功能（见 [`crate::scope::Feature`]）。返回名单有没有变。
///
/// 关掉只改设置：入口从界面消失，后端不再为它读写文件，已经写进各应用的内容原样留着。路由和聚合
/// 例外：正在用的应用要先退回直连，有一个退不出来就报错、开关不变。
/// 重新打开时补上关着那段时间错过的：库里还空着就先导入；MCP、Skills 再按库里的开关写一遍
/// （提示词不写，见下）。
#[tauri::command]
pub async fn set_feature_enabled(
    handle: tauri::AppHandle,
    state: tauri::State<'_, crate::store::AppState>,
    feature: String,
    enabled: bool,
) -> Result<bool, AppError> {
    use crate::scope::Feature;

    let feature = <Feature as std::str::FromStr>::from_str(&feature)?;
    if matches!(feature, Feature::Routing | Feature::Stack) {
        let changed = if enabled {
            // 不自动进路由：要用时用户自己去供应商页切
            crate::settings::set_feature_enabled(feature, true)
        } else {
            crate::mode::controller::turn_off_feature(state.inner(), feature).await
        };
        crate::tray::refresh_tray_menu(&handle);
        return changed;
    }
    let changed = crate::settings::set_feature_enabled(feature, enabled)?;
    if changed && feature == Feature::Usage {
        reconcile_grok_desktop_usage().await;
    }
    if !changed || !enabled {
        return Ok(changed);
    }
    match feature {
        Feature::Mcp => {
            let task_state = state.inner().clone();
            let imported = tauri::async_runtime::spawn_blocking(move || {
                crate::services::McpService::import_when_empty(&task_state)
            })
            .await;
            if let Err(error) = imported {
                log::warn!("打开 MCP 功能：导入任务失败: {error}");
            }
            // 和「立即重新同步」一样逐应用拿切换锁再写
            for app in crate::services::McpService::live_sync_apps() {
                let _guard = state.proxy_service.lock_switch_for_app(app.as_str()).await;
                if let Err(err) = crate::services::McpService::resume_for_app(&state, &app) {
                    log::warn!("打开 MCP 功能：写入 {} 失败: {err}", app.as_str());
                }
            }
        }
        Feature::Skills => {
            let db = state.db.clone();
            let synced = tauri::async_runtime::spawn_blocking(move || {
                crate::services::SkillService::resync_all_apps(&db)
            })
            .await;
            if let Err(error) = synced {
                log::warn!("打开 Skills 功能：同步任务失败: {error}");
            }
        }
        Feature::Prompts => {
            // 不重写文件：启用的那条提示词以应用里的文件为准（`PromptService::get_prompts`
            // 每次读列表都把文件里的改动回填进来），关着时手改的内容和开着时手改的一样读回来。
            // 只有勾选了共用提示词的应用要补写共用部分：关着时它可能随云同步变了
            let task_state = state.inner().clone();
            let imported = tauri::async_runtime::spawn_blocking(move || {
                crate::services::PromptService::resume_shared(&task_state);
                crate::services::PromptService::import_when_empty(&task_state)
            })
            .await;
            if let Err(error) = imported {
                log::warn!("打开提示词功能：导入任务失败: {error}");
            }
        }
        // 插件和授权中心关着时只隐藏入口；会话列表下次打开时现扫；用量由后台定时同步和用量页
        // 自己补上
        Feature::Plugins
        | Feature::Sessions
        | Feature::Auth
        | Feature::Usage
        | Feature::Routing
        | Feature::Stack => {}
    }
    Ok(changed)
}

/// 首启的初始设置：写下要管的应用（`None`＝全部，跳过教程时就是这样）和关掉的功能，再按
/// 这个范围跑启动时推迟的导入（`run_startup_imports`）。
///
/// 只在全新安装时可用，其他时候什么都不做，返回 false：老用户在教程里选、存过之后又改，都走 `set_app_managed` / `set_feature_enabled`，
/// 它们会处理路由模式、补同步这些这里用不到的情况。
#[tauri::command]
pub async fn complete_initial_setup(
    handle: tauri::AppHandle,
    state: tauri::State<'_, crate::store::AppState>,
    apps: Option<Vec<String>>,
    disabled_features: Vec<String>,
) -> Result<bool, AppError> {
    use std::str::FromStr;

    if !crate::scope::initial_setup_pending() {
        return Ok(false);
    }
    let apps = apps
        .map(|ids| {
            ids.iter()
                .map(|id| AppType::from_str(id))
                .collect::<Result<Vec<_>, _>>()
        })
        .transpose()?;
    let disabled = disabled_features
        .iter()
        .map(|id| crate::scope::Feature::from_str(id))
        .collect::<Result<Vec<_>, _>>()?;
    crate::settings::apply_initial_setup(apps.as_deref(), &disabled)?;
    // 并发的第二次调用（比如点了下一步又马上关教程）只写设置，导入只跑一次
    if !crate::scope::finish_initial_setup() {
        return Ok(false);
    }
    let task_state = state.inner().clone();
    if let Err(error) =
        tauri::async_runtime::spawn_blocking(move || crate::run_startup_imports(&task_state)).await
    {
        log::warn!("初始设置：导入任务失败: {error}");
    }
    reconcile_grok_desktop_usage().await;
    crate::tray::refresh_tray_menu(&handle);
    Ok(true)
}

/// 应用或功能的开关变了：Grok Build Desktop 的用量 hook 跟着装上或去掉（尽力而为）。
async fn reconcile_grok_desktop_usage() {
    let _ = tauri::async_runtime::spawn_blocking(crate::grok_desktop_usage::reconcile_logged).await;
}

/// 用量设置里「Grok Build Desktop 用量」一行的状态。
#[tauri::command]
pub async fn get_grok_desktop_usage_status(
) -> Result<crate::grok_desktop_usage::GrokDesktopUsageStatus, AppError> {
    tauri::async_runtime::spawn_blocking(crate::grok_desktop_usage::status)
        .await
        .map_err(|e| AppError::Message(e.to_string()))
}

/// 打开或关掉 Grok Build Desktop 的用量记录（往 `~/.cursor/hooks.json` 加 / 去掉我们的 hook）。
#[tauri::command]
pub async fn set_grok_desktop_usage_enabled(enabled: bool) -> Result<(), AppError> {
    tauri::async_runtime::spawn_blocking(move || crate::grok_desktop_usage::set_enabled(enabled))
        .await
        .map_err(|e| AppError::Message(e.to_string()))?
}

/// 正在用 CC Switch 管着的应用：在路由模式、有当前供应商，或者（累加式）添加过供应商。
/// 教程默认勾选用：装在探测不到的地方（WSL、自定义路径）的也不能让用户一路点下去就停用了。
#[tauri::command]
pub async fn get_apps_in_use(
    state: tauri::State<'_, crate::store::AppState>,
) -> Result<Vec<String>, AppError> {
    let db = state.db.clone();
    tauri::async_runtime::spawn_blocking(move || apps_in_use(&db))
        .await
        .map_err(|e| AppError::Message(e.to_string()))?
}

fn apps_in_use(db: &crate::database::Database) -> Result<Vec<String>, AppError> {
    use crate::mode::current::{is_proxy, provider_for, Purpose};

    let mut ids = Vec::new();
    for app in crate::scope::enabled_apps() {
        // 官方卡是启动时给每个应用都放的，不算用过
        let in_use = if app.spec().additive {
            db.has_non_official_seed_provider(&app)?
        } else {
            is_proxy(&app) || provider_for(db, &app, Purpose::InUse)?.is_some()
        };
        if in_use {
            ids.push(app.as_str().to_string());
        }
    }
    Ok(ids)
}

/// 应用刚启用：把客户端里已有的供应商导进数据库（只读客户端文件）。
fn import_existing_for_app(state: &crate::store::AppState, app: &AppType) {
    use crate::services::provider;

    let name = app.as_str();
    if provider::should_import_default_config_on_enable(state, app).unwrap_or(false) {
        if let Err(err) = provider::import_default_config(state, app.clone()) {
            log::debug!("启用 {name}：没有可导入的现有配置: {err}");
        }
    }
    if let Some(Err(err)) = provider::import_additive_providers_from_live(state, app) {
        log::warn!("启用 {name}：导入已有供应商失败: {err}");
    }
    if *app == AppType::Dsh {
        if let Err(err) = provider::initialize_dsh_profiles(state) {
            log::warn!("启用 {name}：初始化 profile 失败: {err}");
        }
    }
}

/// 应用刚启用：把库里开着的 Skills 写过去，补上停用期间错过的同步。提示词以应用里的文件
/// 为准，停用期间手改的内容不会被盖掉（见 `PromptService::resume_for_app`）。
fn resume_skills_and_prompts(state: &crate::store::AppState, app: &AppType) {
    let name = app.as_str();
    if let Err(err) = crate::services::SkillService::sync_to_app(&state.db, app) {
        log::warn!("启用 {name}：写入 Skills 失败: {err:#}");
    }
    if let Err(err) = crate::services::PromptService::resume_for_app(state, app.clone()) {
        log::warn!("启用 {name}：恢复提示词失败: {err}");
    }
}

/// 尽力而为：某一项写不进去只记日志，下次开关或编辑时还会再写。
fn reproject_qoder_edition(state: &crate::store::AppState) {
    // Skills、提示词的同步自己看功能开关和应用启用；MCP 这里直接调的是应用自己的写入，要先问一句
    if crate::scope::Feature::Mcp.enabled_for(&AppType::Qoder) {
        if let Err(err) = crate::mcp::qoder::sync_enabled(state) {
            log::warn!("切换 Qoder 版本后写入 MCP 失败: {err}");
        }
    }
    if let Err(err) =
        crate::services::SkillService::sync_to_app(&state.db, &crate::app_config::AppType::Qoder)
    {
        log::warn!("切换 Qoder 版本后写入 Skills 失败: {err:#}");
    }
    if let Err(err) =
        crate::services::PromptService::sync_to_live(state, crate::app_config::AppType::Qoder)
    {
        log::warn!("切换 Qoder 版本后写入提示词失败: {err}");
    }
}

/// 尽力而为：切换 WorkBuddy 版本后把已开启的 MCP、Skills、提示词重新写进选中版本的目录。
fn reproject_workbuddy_edition(state: &crate::store::AppState) {
    if crate::scope::Feature::Mcp.enabled_for(&AppType::WorkBuddy) {
        if let Err(err) = crate::mcp::workbuddy::sync_enabled(state) {
            log::warn!("切换 WorkBuddy 版本后写入 MCP 失败: {err}");
        }
    }
    if let Err(err) = crate::services::SkillService::sync_to_app(
        &state.db,
        &crate::app_config::AppType::WorkBuddy,
    ) {
        log::warn!("切换 WorkBuddy 版本后写入 Skills 失败: {err:#}");
    }
    if let Err(err) = crate::services::PromptService::sync_to_live_preserving_existing(
        state,
        crate::app_config::AppType::WorkBuddy,
    ) {
        log::warn!("切换 WorkBuddy 版本后写入提示词失败: {err}");
    }
}

#[tauri::command]
pub async fn get_settings() -> Result<crate::settings::AppSettings, String> {
    Ok(crate::settings::get_settings_for_frontend())
}

#[tauri::command]
pub async fn save_settings(
    app: tauri::AppHandle,
    state: tauri::State<'_, crate::store::AppState>,
    settings: crate::settings::AppSettings,
) -> Result<bool, String> {
    let existing = crate::settings::get_settings();
    let merged = merge_settings_for_save(settings, &existing);
    let unify_codex_changed =
        merged.unify_codex_session_history != existing.unify_codex_session_history;
    let unify_codex_enabled = merged.unify_codex_session_history;
    // 经典子 agent 开关、聚合子 agent 模型/强度和聚合自动审批模型都只影响 Stack 模式下
    // 写给 Codex 的内容。
    let stack_settings_changed = merged.codex_stack_classic_tools
        != existing.codex_stack_classic_tools
        || merged.codex_stack_subagent_model != existing.codex_stack_subagent_model
        || merged.codex_stack_subagent_reasoning_effort
            != existing.codex_stack_subagent_reasoning_effort
        || merged.codex_stack_auto_review_model != existing.codex_stack_auto_review_model;
    let tray_style_changed = merged.native_tray_menu != existing.native_tray_menu;
    let visible_apps_changed = merged.visible_apps.clone().unwrap_or_default()
        != existing.visible_apps.clone().unwrap_or_default();
    let auto_update_disabled = existing.auto_update_enabled && !merged.auto_update_enabled;
    let without_login_changed =
        merged.codex_proxy_without_official_login != existing.codex_proxy_without_official_login;
    let preserve_login_changed = merged.preserve_codex_official_auth_on_switch
        != existing.preserve_codex_official_auth_on_switch;
    let safeguards_classifier_changed =
        merged.safeguards_classifier != existing.safeguards_classifier;
    let previous_safeguards_classifier = existing.safeguards_classifier.clone();
    let prev_qoder_edition = crate::qoder_config::edition_for(&existing);
    let next_qoder_edition = crate::qoder_config::edition_for(&merged);
    let qoder_edition_changed = next_qoder_edition != prev_qoder_edition;
    let qoder_dir_changed = match next_qoder_edition {
        crate::qoder_config::QoderEdition::Global => {
            merged.qoder_config_dir != existing.qoder_config_dir
        }
        crate::qoder_config::QoderEdition::Cn => {
            merged.qoder_cn_config_dir != existing.qoder_cn_config_dir
        }
    };
    let prev_workbuddy_edition = crate::workbuddy_config::edition_for(&existing);
    let next_workbuddy_edition = crate::workbuddy_config::edition_for(&merged);
    let workbuddy_edition_changed = next_workbuddy_edition != prev_workbuddy_edition;
    let workbuddy_dir_changed = match next_workbuddy_edition {
        crate::workbuddy_config::WorkBuddyEdition::Cn => {
            merged.workbuddy_config_dir != existing.workbuddy_config_dir
        }
        crate::workbuddy_config::WorkBuddyEdition::Global => {
            merged.workbuddy_ai_config_dir != existing.workbuddy_ai_config_dir
        }
    };
    let next_copilot_vscode = merged.copilot_vscode.clone();
    let previous_copilot_vscode = existing.copilot_vscode.clone();
    tauri::async_runtime::spawn_blocking(move || {
        crate::copilot_config::save_vscode_settings(
            &previous_copilot_vscode,
            &next_copilot_vscode,
            || crate::settings::update_settings_from_frontend(merged),
        )
    })
    .await
    .map_err(|error| format!("Settings save task failed: {error}"))??;

    // Qoder / WorkBuddy 只写选中的那个版本：换了版本或目录就把 MCP、Skills、提示词重新写进目标目录。
    if qoder_edition_changed || qoder_dir_changed {
        reproject_qoder_edition(state.inner());
    }
    if workbuddy_edition_changed || workbuddy_dir_changed {
        reproject_workbuddy_edition(state.inner());
    }

    // 原生托盘菜单 / 托盘面板当场切换，不用重启。
    if tray_style_changed {
        crate::tray::apply_tray_style(&app);
    } else if visible_apps_changed
        || qoder_edition_changed
        || qoder_dir_changed
        || workbuddy_edition_changed
        || workbuddy_dir_changed
    {
        // 托盘只列应用页里开着的应用：不管从哪条路径保存（侧栏「从侧栏隐藏」不会再调
        // update_tray_menu），开关一变就重建托盘。Qoder / WorkBuddy 的「已添加」按当前版本的文件现算，
        // 换了版本或目录也要重建。
        crate::tray::refresh_tray_menu(&app);
    }

    // 关闭自动更新时立即释放内存里已下载的安装包字节，避免几十 MB 常驻进程。
    if auto_update_disabled {
        crate::app_update::discard_pending(&app);
    }

    // 分类器开关会影响代理路由里是否下发 `CLAUDE_CODE_AUTO_MODE_SERVER=0`：
    // 立即按新设置重写 Claude 代理契约，失败时回滚设置。
    if safeguards_classifier_changed {
        if let Err(err) = crate::mode::controller::resync_route(
            state.inner(),
            &crate::app_config::AppType::Claude,
        )
        .await
        {
            log::warn!("安全检查分类器设置变更后重写 Claude 配置失败，回滚设置: {err}");
            let mut rollback = crate::settings::get_settings();
            rollback.safeguards_classifier = previous_safeguards_classifier;
            if let Err(rollback_err) = crate::settings::update_settings(rollback) {
                log::error!("回滚安全检查分类器设置失败: {rollback_err}");
            }
            return Err(format!(
                "安全检查分类器设置未生效（Claude 配置重写失败） (The safety classifier setting did not take effect: rewriting the Claude config failed): {err}"
            ));
        }
    }

    // 立即重写，失败时回滚设置，免得界面显示已改好、客户端还是旧的。
    if stack_settings_changed {
        if let Err(err) = crate::mode::controller::resync_codex_stack_catalog(state.inner()).await {
            log::warn!("Codex 聚合设置变更后重写客户端配置失败，回滚设置: {err}");
            let mut rollback = crate::settings::get_settings();
            rollback.codex_stack_classic_tools = existing.codex_stack_classic_tools;
            rollback.codex_stack_subagent_model = existing.codex_stack_subagent_model.clone();
            rollback.codex_stack_subagent_reasoning_effort =
                existing.codex_stack_subagent_reasoning_effort.clone();
            rollback.codex_stack_auto_review_model = existing.codex_stack_auto_review_model.clone();
            if let Err(rollback_err) = crate::settings::update_settings_from_frontend(rollback) {
                log::error!("回滚 Codex 聚合设置失败: {rollback_err}");
            }
            return Err(format!(
                "聚合设置未生效（Codex 配置重写失败） (The aggregation setting did not take effect: rewriting the Codex config failed): {err}"
            ));
        }
    }

    // 「暂停使用官方登录」只影响路由 / 聚合模式下写给 Codex 的内容：立即重写，失败回滚。
    if without_login_changed {
        if let Err(err) = crate::mode::controller::resync_codex_proxy(state.inner()).await {
            log::warn!("「暂停使用官方登录」变更后重写 Codex 配置失败，回滚设置: {err}");
            let mut rollback = crate::settings::get_settings();
            rollback.codex_proxy_without_official_login =
                existing.codex_proxy_without_official_login;
            if let Err(rollback_err) = crate::settings::update_settings_from_frontend(rollback) {
                log::error!("回滚「暂停使用官方登录」设置失败: {rollback_err}");
            }
            return Err(format!(
                "「暂停使用官方登录」未生效（Codex 配置重写失败） (\"Pause the official login\" did not take effect: rewriting the Codex config failed): {err}"
            ));
        }
    }

    // 「非接管切换时保留官方登录」只影响直连切到第三方：当前就是直连第三方时立即重写，
    // 不必先切回官方卡再切回来；失败回滚。
    if preserve_login_changed {
        if let Err(err) =
            crate::services::provider::reapply_current_codex_third_party_live(state.inner())
        {
            log::warn!("「非接管切换时保留官方登录」变更后重写 Codex 配置失败，回滚设置: {err}");
            let mut rollback = crate::settings::get_settings();
            rollback.preserve_codex_official_auth_on_switch =
                existing.preserve_codex_official_auth_on_switch;
            if let Err(rollback_err) = crate::settings::update_settings_from_frontend(rollback) {
                log::error!("回滚「非接管切换时保留官方登录」设置失败: {rollback_err}");
            }
            return Err(format!(
                "「非接管切换时保留官方登录」未生效（Codex 配置重写失败） (\"Keep official login for direct switches\" did not take effect: rewriting the Codex config failed): {err}"
            ));
        }
    }

    // 统一会话开关变更时立即重写当前官方 Codex 供应商的 live 配置，
    // 不必等下一次切换才生效。
    if unify_codex_changed {
        // live 重写失败时回滚设置并把保存整体报失败：若设置保持已切换状态，
        // live 仍跑旧桶，后续的历史迁移/还原会让会话再次分裂（开启=历史
        // 迁走而新会话仍写 openai 桶；关闭=会话还原而 live 仍写 custom）。
        // 报错让前端 saved=false 短路还原；回滚是整次保存的事务语义
        // （本开关的保存只携带开关相关字段）。
        if let Err(err) =
            crate::services::provider::reapply_current_codex_official_live(state.inner())
        {
            log::warn!("统一 Codex 会话历史开关变更后重写 live 配置失败，回滚设置: {err}");
            if let Err(rollback_err) = crate::settings::update_settings_from_frontend(existing) {
                log::error!("回滚统一会话开关设置失败: {rollback_err}");
            }
            return Err(format!(
                "统一 Codex 会话历史开关未生效（live 配置重写失败）: {err}"
            ));
        }

        if unify_codex_enabled {
            // 后台把留在 openai 桶的会话迁进 custom 桶（仅当用户勾选了迁入既有
            // 会话，函数内部自门控）。大会话目录可能要读数秒，不能阻塞设置保存；
            // 失败时下次启动自动重试。
            // 迁完（或失败）发事件给前端提示：「开启统一」时前端只说了“后台迁入中”，
            // 用户要等到这一刻再重启 Codex，旧会话才会解锁。
            let app = app.clone();
            tauri::async_runtime::spawn_blocking(move || {
                // Codex 停用着就不动它的会话；重新启用后，下次启动会补迁
                if !crate::scope::app_enabled(&AppType::Codex) {
                    return;
                }
                let finished = match crate::codex_history_migration::maybe_migrate_codex_official_history_to_unified_bucket() {
                    Ok(outcome) => {
                        if let Some(reason) = outcome.skipped_reason {
                            log::debug!("○ Codex official history unify migration skipped: {reason}");
                            None
                        } else {
                            log::info!(
                                "✓ Codex official history unify migration completed: jsonl_files={}, state_rows={}",
                                outcome.migrated_jsonl_files,
                                outcome.migrated_state_rows
                            );
                            Some(CodexUnifyMigrationFinished {
                                migrated_state_rows: outcome.migrated_state_rows,
                                migrated_jsonl_files: outcome.migrated_jsonl_files,
                                error: None,
                            })
                        }
                    }
                    Err(e) => {
                        log::warn!("✗ Codex official history unify migration failed: {e}");
                        Some(CodexUnifyMigrationFinished {
                            migrated_state_rows: 0,
                            migrated_jsonl_files: 0,
                            error: Some(e.to_string()),
                        })
                    }
                };
                if let Some(payload) = finished {
                    if let Err(e) = app.emit(CODEX_UNIFY_MIGRATION_FINISHED_EVENT, payload) {
                        log::warn!("发送 Codex 统一迁移完成事件失败: {e}");
                    }
                }
            });
        } else {
            // 清除标记与迁移意愿，让重新开启并再次勾选时能补迁
            // 关闭期间落入 openai 桶的官方会话。
            if let Err(err) = crate::settings::clear_codex_official_history_unify_migration() {
                log::warn!("清除统一会话迁移标记失败: {err}");
            }
            if let Err(err) = crate::settings::clear_codex_unify_migrate_existing() {
                log::warn!("清除统一会话迁移意愿失败: {err}");
            }
        }
    }
    Ok(true)
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CodexUnifyHistoryRestoreResult {
    pub restored_jsonl_files: usize,
    pub restored_state_rows: usize,
    /// 还原被跳过的原因（如当前目录没有账本），前端据此提示而非报"成功 0 项"。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub skipped_reason: Option<String>,
}

/// 是否存在统一会话开关的迁移备份（决定关闭弹窗里是否显示"恢复备份"勾选）。
#[tauri::command]
pub async fn has_codex_unify_history_backup() -> Result<bool, String> {
    Ok(crate::codex_history_migration::has_codex_official_history_unify_backup())
}

/// Codex 的 `config.toml` 是不是用 `[features] multi_agent_v2` 强制了新版子 agent 工具
/// （这时「经典子 agent 工具」开关不生效，界面上提示）。
#[tauri::command]
pub async fn codex_forces_multi_agent_v2() -> Result<bool, String> {
    let text = crate::codex_config::read_codex_config_text()?;
    Ok(crate::codex_config::codex_config_forces_multi_agent_v2(
        &text,
    ))
}

/// Codex 会话压缩开关（`[features] local_thread_store_compression`）当前是否开启。
#[tauri::command]
pub async fn get_codex_session_compression() -> Result<bool, AppError> {
    crate::services::codex_session_compression::is_enabled()
}

/// 开关 Codex 会话压缩，返回写入后的状态。
#[tauri::command]
pub async fn set_codex_session_compression(
    state: tauri::State<'_, crate::store::AppState>,
    enabled: bool,
) -> Result<bool, String> {
    let db = state.db.clone();
    Ok(tauri::async_runtime::spawn_blocking(move || {
        crate::services::codex_session_compression::set_enabled(&db, enabled)
    })
    .await
    .map_err(|e| e.to_string())??)
}

/// Codex 会话目录（sessions + archived_sessions）当前占用的字节数。
#[tauri::command]
pub async fn get_codex_sessions_disk_usage() -> Result<u64, String> {
    tauri::async_runtime::spawn_blocking(
        crate::services::codex_session_compression::sessions_disk_usage,
    )
    .await
    .map_err(|e| e.to_string())
}

/// 按迁移备份账本把当时迁入共享桶的官方会话还原回 "openai" 桶。
/// 由关闭统一会话开关的确认弹窗触发；幂等，可安全重试。
#[tauri::command]
pub async fn restore_codex_unified_history() -> Result<CodexUnifyHistoryRestoreResult, String> {
    let outcome = tauri::async_runtime::spawn_blocking(|| {
        crate::codex_history_migration::restore_codex_official_history_from_backups()
    })
    .await
    .map_err(|e| e.to_string())??;

    if let Some(reason) = &outcome.skipped_reason {
        log::debug!("○ Codex official history restore skipped: {reason}");
    } else {
        log::info!(
            "✓ Codex official history restored from backups: jsonl_files={}, state_rows={}",
            outcome.restored_jsonl_files,
            outcome.restored_state_rows
        );
    }

    Ok(CodexUnifyHistoryRestoreResult {
        restored_jsonl_files: outcome.restored_jsonl_files,
        restored_state_rows: outcome.restored_state_rows,
        skipped_reason: outcome.skipped_reason,
    })
}

/// 重启应用程序（当 app_config_dir 变更后使用）
#[tauri::command]
pub async fn restart_app(app: AppHandle) -> Result<bool, String> {
    crate::save_window_state_before_exit(&app);

    // 在后台延迟重启，让函数有时间返回响应
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(tokio::time::Duration::from_millis(100)).await;
        // 本命令用于 app_config_dir 变更后的重启：新实例会切到新数据库，拿不到
        // 旧库里的 Live 备份，无法恢复被接管的 Live 配置。因此必须趁旧实例的
        // 事件循环仍存活，在这里同步完成恢复（保留代理状态，新实例启动时自动
        // 重新接管）。
        crate::cleanup_before_exit(&app).await;
        // 与自更新共用 restart_process，而不是 app.restart()：macOS 上经
        // LaunchServices 启动，新窗口才能回到前台。
        crate::restart_process(&app);
    });
    Ok(true)
}

/// 下载并安装应用更新，然后由后端直接重启应用。
///
/// 自动更新已经在后台下好同一版本时直接用缓存的包（见 `app_update`）；检查更新失败
/// （离线）但手里有下好的包，也装那个包。
#[tauri::command]
pub async fn install_update_and_restart(app: AppHandle) -> Result<bool, String> {
    // 弹窗、关于页、托盘可能先后点了安装：第二次直接拒绝，避免两次安装同时替换应用、做退出清理
    let Some(_installing) = crate::app_update::begin_install() else {
        return Err("正在安装更新，请稍候".to_string());
    };
    let checked = match crate::app_update::build_updater(&app)?.check().await {
        Ok(update) => update,
        Err(e) => {
            if let Some((update, bytes)) = crate::app_update::any_pending() {
                log::warn!("检查更新失败（{e}），改装已下载的 {}", update.version);
                return install_and_restart(app, update, bytes).await;
            }
            return Err(format!("检查更新失败: {e}"));
        }
    };
    let Some(update) = checked else {
        // 已是最新（下好的版本被撤回了）：缓存的包不能再装，提示和托盘入口一起收起
        crate::app_update::discard_pending(&app);
        return Ok(false);
    };

    let bytes = match crate::app_update::pending_bytes_for(&update.version) {
        Some(bytes) => {
            log::info!("使用已下载的应用更新: {}", update.version);
            bytes
        }
        None => {
            log::info!("开始下载应用更新: {}", update.version);
            let progress_handle = app.clone();
            let mut downloaded: u64 = 0;
            update
                .download(
                    move |chunk_len, content_len| {
                        downloaded = downloaded.saturating_add(chunk_len as u64);
                        let _ = progress_handle.emit(
                            "update-download-progress",
                            UpdateDownloadProgress {
                                downloaded,
                                total: content_len,
                            },
                        );
                    },
                    || {},
                )
                .await
                .map_err(|e| format!("下载更新失败: {e}"))?
        }
    };

    install_and_restart(app, update, bytes).await
}

/// macOS 更新会原地替换 `.app` bundle。如果先返回前端、再让旧 WebView 调
/// `process.relaunch()`，旧进程可能已经处在 bundle 被替换后的不稳定窗口期。
/// 这里把退出清理、安装和重启串在同一个后端流程中，避免依赖旧前端继续执行。
async fn install_and_restart(
    app: AppHandle,
    update: tauri_plugin_updater::Update,
    bytes: Vec<u8>,
) -> Result<bool, String> {
    log::info!("开始安装应用更新: {}", update.version);

    #[cfg(target_os = "windows")]
    {
        // Windows updater 会在 install() 内启动安装器并直接退出当前进程
        // （插件内部 std::process::exit(0)，绕过 TrayIcon::drop、不发
        // NIM_DELETE，会残留死图标——与托盘"退出"路径相同的问题）。
        // 因此清理只能放在 install 前执行，且必须显式移除托盘图标。
        crate::save_window_state_before_exit(&app);
        crate::cleanup_before_exit(&app).await;
        crate::remove_tray_icon_before_exit(&app);
        crate::destroy_single_instance_lock(&app);
        tokio::time::sleep(tokio::time::Duration::from_millis(100)).await;
        update.install(bytes).map_err(|e| {
            format!(
                "Windows 更新安装失败: {e}。已执行退出前清理，代理或 Live 接管可能已暂停；请重启应用或重新开启代理后再试。"
            )
        })?;
        Ok(true)
    }

    #[cfg(not(target_os = "windows"))]
    {
        // macOS/Linux install() 会返回；先安装，避免安装失败时误停代理/撤回接管。
        crate::app_update::install_update(&update, &bytes)
            .map_err(|e| format!("安装更新失败: {e}"))?;

        crate::save_window_state_before_exit(&app);
        crate::cleanup_before_exit(&app).await;

        log::info!("应用更新安装完成，正在重启应用");
        tokio::time::sleep(tokio::time::Duration::from_millis(100)).await;
        crate::restart_process(&app);
    }
}

/// 自动更新的状态：能不能自动安装、是否在下载、已下好待装的版本。
#[tauri::command]
pub async fn get_auto_update_status(
    state: tauri::State<'_, crate::store::AppState>,
) -> Result<crate::app_update::AutoUpdateStatus, String> {
    Ok(crate::app_update::status(crate::tray::routing_in_use(
        state.inner(),
    )))
}

/// 立刻在后台检查并下载最新版本（打开自动更新开关时调用）。不支持自动安装的机器直接返回空。
#[tauri::command]
pub async fn download_app_update(
    app: AppHandle,
) -> Result<Option<crate::app_update::ReadyUpdate>, String> {
    if !crate::app_update::auto_install_supported() {
        return Ok(None);
    }
    crate::app_update::download_latest(&app).await
}

/// 检查是否有可用的应用更新，返回可用的新版本号（无更新时返回 None）。
///
/// 数据库版本过新的恢复界面用它判断：升级应用能否解决问题。若返回 None，说明
/// 已是最新版本，但数据库仍不兼容（通常由第三方客户端或更高版本创建），应提示用户
/// 升级无法解决，而不是让其反复尝试。
#[tauri::command]
pub async fn check_app_update_available(app: AppHandle) -> Result<Option<String>, String> {
    let updater = app
        .updater_builder()
        .build()
        .map_err(|e| format!("初始化更新器失败: {e}"))?;
    let update = updater
        .check()
        .await
        .map_err(|e| format!("检查更新失败: {e}"))?;
    Ok(update.map(|u| u.version))
}

/// 获取 app_config_dir 覆盖配置 (从 Store)
#[tauri::command]
pub async fn get_app_config_dir_override(app: AppHandle) -> Result<Option<String>, String> {
    Ok(crate::app_store::refresh_app_config_dir_override(&app)
        .map(|p| p.to_string_lossy().to_string()))
}

/// 设置 app_config_dir 覆盖配置 (到 Store)
#[tauri::command]
pub async fn set_app_config_dir_override(
    app: AppHandle,
    path: Option<String>,
) -> Result<bool, String> {
    crate::app_store::set_app_config_dir_to_store(&app, path.as_deref())?;
    Ok(true)
}

#[tauri::command]
pub async fn set_auto_launch(enabled: bool) -> Result<bool, String> {
    if enabled {
        crate::auto_launch::enable_auto_launch().map_err(|e| format!("启用开机自启失败: {e}"))?;
    } else {
        crate::auto_launch::disable_auto_launch().map_err(|e| format!("禁用开机自启失败: {e}"))?;
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::merge_settings_for_save;
    use crate::settings::{
        AppSettings, CodexOfficialHistoryUnifyMigration, CodexProviderTemplateMigration,
        CodexThirdPartyHistoryProviderBucketMigration, LocalMigrations, S3SyncSettings,
        WebDavSyncSettings,
    };

    #[test]
    #[serial_test::serial]
    fn frontend_save_keeps_latest_current_provider_of_every_app() {
        use crate::app_config::AppType;
        use crate::settings;

        let _home = crate::test_support::TestHome::new();
        let set_all = |id: Option<&str>| {
            for app in AppType::all() {
                settings::set_current_provider(&app, id).unwrap();
            }
        };
        set_all(Some("old"));
        // 没有当前供应商概念的应用写不进去，不用查。
        let apps: Vec<AppType> = AppType::all()
            .filter(|app| settings::get_current_provider(app).is_some())
            .collect();
        assert!(apps.contains(&AppType::Claude) && apps.contains(&AppType::Agy));
        let mut stale = settings::get_settings_for_frontend();
        stale.language = Some("en".into());

        for target in [Some("new"), None] {
            let merged = merge_settings_for_save(stale.clone(), &settings::get_settings());
            // 切换也可能发生在命令合并快照之后、实际落盘之前。
            set_all(target);
            settings::update_settings_from_frontend(merged).unwrap();
            settings::reload_settings().unwrap();
            for app in &apps {
                assert_eq!(
                    settings::get_current_provider(app).as_deref(),
                    target,
                    "{}",
                    app.as_str()
                );
            }
            assert_eq!(settings::get_settings().language.as_deref(), Some("en"));
        }
    }

    #[test]
    fn save_settings_preserves_backend_owned_fields_and_omitted_sync_configs() {
        let existing = AppSettings {
            lightweight_mode: true,
            grok_desktop_usage: false,
            proxy_client_host: Some("172.25.144.1".to_string()),
            webdav_sync: Some(WebDavSyncSettings {
                base_url: "https://dav.example.com".to_string(),
                username: "alice".to_string(),
                password: "secret".to_string(),
                ..WebDavSyncSettings::default()
            }),
            s3_sync: Some(S3SyncSettings {
                bucket: "bucket".to_string(),
                access_key_id: "ak".to_string(),
                secret_access_key: "s3-secret".to_string(),
                ..S3SyncSettings::default()
            }),
            ..AppSettings::default()
        };

        let merged = merge_settings_for_save(AppSettings::default(), &existing);
        assert!(merged.lightweight_mode);
        assert!(!merged.grok_desktop_usage);
        assert_eq!(merged.proxy_client_host.as_deref(), Some("172.25.144.1"));
        assert_eq!(
            merged.webdav_sync.as_ref().map(|v| v.base_url.as_str()),
            Some("https://dav.example.com")
        );
        assert_eq!(
            merged
                .s3_sync
                .as_ref()
                .map(|v| v.secret_access_key.as_str()),
            Some("s3-secret")
        );

        // Explicit incoming sync settings replace the previous values.
        let incoming = AppSettings {
            webdav_sync: Some(WebDavSyncSettings {
                base_url: "https://dav.new.example.com".to_string(),
                username: "new".to_string(),
                password: "new-pass".to_string(),
                ..WebDavSyncSettings::default()
            }),
            ..AppSettings::default()
        };
        let replaced = merge_settings_for_save(incoming, &existing);
        assert_eq!(
            replaced.webdav_sync.as_ref().map(|v| v.base_url.as_str()),
            Some("https://dav.new.example.com")
        );
        assert_eq!(
            replaced.webdav_sync.as_ref().map(|v| v.password.as_str()),
            Some("new-pass")
        );
    }

    /// Frontend receives redacted empty secrets from `get_settings_for_frontend()`;
    /// saving a spread settings object must never wipe stored credentials.
    #[test]
    fn save_settings_preserves_existing_secrets_when_incoming_is_empty() {
        let existing = AppSettings {
            webdav_sync: Some(WebDavSyncSettings {
                base_url: "https://dav.example.com".to_string(),
                username: "alice".to_string(),
                password: "secret".to_string(),
                ..WebDavSyncSettings::default()
            }),
            s3_sync: Some(S3SyncSettings {
                bucket: "bucket".to_string(),
                access_key_id: "ak".to_string(),
                secret_access_key: "s3-secret".to_string(),
                ..S3SyncSettings::default()
            }),
            ..AppSettings::default()
        };
        let incoming = AppSettings {
            webdav_sync: Some(WebDavSyncSettings {
                base_url: "https://dav.example.com".to_string(),
                username: "alice".to_string(),
                password: String::new(),
                ..WebDavSyncSettings::default()
            }),
            s3_sync: Some(S3SyncSettings {
                bucket: "bucket".to_string(),
                access_key_id: "ak".to_string(),
                secret_access_key: String::new(),
                ..S3SyncSettings::default()
            }),
            ..AppSettings::default()
        };
        let merged = merge_settings_for_save(incoming.clone(), &existing);
        assert_eq!(
            merged.webdav_sync.as_ref().map(|v| v.password.as_str()),
            Some("secret")
        );
        assert_eq!(
            merged
                .s3_sync
                .as_ref()
                .map(|v| v.secret_access_key.as_str()),
            Some("s3-secret")
        );

        // Both empty stays empty without panicking.
        let both_empty = merge_settings_for_save(incoming.clone(), &incoming);
        assert_eq!(
            both_empty.webdav_sync.as_ref().map(|v| v.password.as_str()),
            Some("")
        );
    }

    #[test]
    fn save_settings_always_keeps_backend_local_migrations_authoritative() {
        let sample_migrations = LocalMigrations {
            codex_third_party_history_provider_bucket_v1: Some(
                CodexThirdPartyHistoryProviderBucketMigration {
                    completed_at: "2026-05-20T00:00:00Z".to_string(),
                    target_provider_id: "custom".to_string(),
                    source_provider_ids: vec!["rightcode".to_string()],
                    migrated_jsonl_files: 2,
                    migrated_state_rows: 3,
                    scanned_history_files: true,
                },
            ),
            codex_provider_template_v1: Some(CodexProviderTemplateMigration {
                completed_at: "2026-05-20T00:01:00Z".to_string(),
                migrated_provider_ids: vec!["legacy".to_string()],
            }),
            codex_official_history_unify_v1: Some(CodexOfficialHistoryUnifyMigration {
                completed_at: "2026-06-12T00:00:00Z".to_string(),
                target_provider_id: "custom".to_string(),
                migrated_jsonl_files: 5,
                migrated_state_rows: 7,
                codex_config_dir: None,
            }),
            ..LocalMigrations::default()
        };

        let existing = AppSettings {
            local_migrations: Some(sample_migrations.clone()),
            ..AppSettings::default()
        };
        // Both omitted and empty incoming `local_migrations` preserve backend markers.
        for incoming_migrations in [None, Some(LocalMigrations::default())] {
            let incoming = AppSettings {
                local_migrations: incoming_migrations,
                ..AppSettings::default()
            };
            let merged = merge_settings_for_save(incoming, &existing);
            let m = merged.local_migrations.as_ref().unwrap();
            assert!(m.codex_third_party_history_provider_bucket_v1.is_some());
            assert!(m.codex_provider_template_v1.is_some());
            assert!(m.codex_official_history_unify_v1.is_some());
        }

        // Stale incoming markers cannot resurrect cleared backend markers.
        let stale_incoming = AppSettings {
            local_migrations: Some(sample_migrations),
            ..AppSettings::default()
        };
        assert!(
            merge_settings_for_save(stale_incoming, &AppSettings::default())
                .local_migrations
                .is_none()
        );
    }

    #[test]
    #[serial_test::serial]
    fn frontend_save_keeps_app_and_feature_changes_made_after_the_merge() {
        use crate::app_config::AppType;
        use crate::settings;

        let _home = crate::test_support::TestHome::new();
        let merged = merge_settings_for_save(
            settings::get_settings_for_frontend(),
            &settings::get_settings(),
        );
        // 合并快照之后、落盘之前停用了 Codex、关掉了 MCP
        assert!(settings::set_app_managed(&AppType::Codex, false).unwrap());
        assert!(settings::set_feature_enabled(crate::scope::Feature::Mcp, false).unwrap());
        settings::update_settings_from_frontend(merged).unwrap();
        assert!(!settings::get_settings().manages(&AppType::Codex));
        assert!(settings::get_settings().manages(&AppType::Claude));
        assert!(settings::feature_disabled(crate::scope::Feature::Mcp));
    }

    #[test]
    fn full_save_cannot_change_the_disabled_features_list() {
        let existing = AppSettings {
            disabled_features: Some(vec!["mcp".into()]),
            ..AppSettings::default()
        };
        // 前端缓存里是旧名单：整份保存不改它，只有 set_feature_enabled 能改。
        for stale in [None, Some(vec!["skills".to_string()])] {
            let incoming = AppSettings {
                disabled_features: stale,
                ..AppSettings::default()
            };
            assert_eq!(
                merge_settings_for_save(incoming, &existing).disabled_features,
                existing.disabled_features
            );
        }
    }

    #[test]
    fn full_save_cannot_change_the_managed_apps_list() {
        let existing = AppSettings {
            managed_apps: Some(vec!["claude".into(), "codex".into()]),
            ..AppSettings::default()
        };
        // 前端缓存里是旧名单（或没有名单）：整份保存不改它，只有 set_app_managed 能改。
        for stale in [None, Some(vec!["claude".to_string()])] {
            let incoming = AppSettings {
                managed_apps: stale,
                ..AppSettings::default()
            };
            assert_eq!(
                merge_settings_for_save(incoming, &existing).managed_apps,
                existing.managed_apps
            );
        }
    }
}

#[tauri::command]
pub async fn get_rectifier_config(
    state: tauri::State<'_, crate::AppState>,
) -> Result<crate::proxy::types::RectifierConfig, AppError> {
    state.db.get_rectifier_config()
}

#[tauri::command]
pub async fn set_rectifier_config(
    state: tauri::State<'_, crate::AppState>,
    config: crate::proxy::types::RectifierConfig,
) -> Result<bool, String> {
    state.db.set_rectifier_config(&config)?;
    Ok(true)
}

#[tauri::command]
pub async fn get_optimizer_config(
    state: tauri::State<'_, crate::AppState>,
) -> Result<crate::proxy::types::OptimizerConfig, AppError> {
    state.db.get_optimizer_config()
}

#[tauri::command]
pub async fn set_optimizer_config(
    state: tauri::State<'_, crate::AppState>,
    config: crate::proxy::types::OptimizerConfig,
) -> Result<bool, String> {
    state.db.set_optimizer_config(&config)?;
    Ok(true)
}

#[tauri::command]
pub async fn get_privacy_filter_config(
    state: tauri::State<'_, crate::AppState>,
) -> Result<crate::proxy::types::PrivacyFilterConfig, AppError> {
    let mut config = state.db.get_privacy_filter_config()?;
    crate::proxy::privacy_filter::normalize_config(&mut config);
    Ok(config)
}

#[tauri::command]
pub async fn set_privacy_filter_config(
    state: tauri::State<'_, crate::AppState>,
    mut config: crate::proxy::types::PrivacyFilterConfig,
) -> Result<bool, String> {
    crate::proxy::privacy_filter::normalize_config(&mut config);
    let errors = crate::proxy::privacy_filter::validate_config(&config);
    if let Some(first) = errors.first() {
        return Err(format!("{}: {}", first.rule_id, first.message));
    }
    state.db.set_privacy_filter_config(&config)?;
    if config.enabled {
        // 规则编译有一次性耗时，仅在总开关开启时后台预热，不压到第一个请求上
        std::thread::spawn(move || {
            crate::proxy::privacy_filter::warm_up_with_config(config);
        });
    }
    Ok(true)
}

#[tauri::command]
pub async fn get_privacy_filter_builtin_rules(
) -> Result<Vec<crate::proxy::types::PrivacyBuiltinRuleInfo>, String> {
    tokio::task::spawn_blocking(crate::proxy::privacy_filter::builtin_rules)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn preview_privacy_filter(
    config: crate::proxy::types::PrivacyFilterConfig,
    sample_text: String,
    language: Option<String>,
) -> Result<crate::proxy::types::PrivacyFilterPreviewResult, String> {
    tokio::task::spawn_blocking(move || {
        let lang = language.unwrap_or_else(crate::tray::tray_language);
        let placeholders = crate::proxy::privacy_filter::Placeholders::for_language(&lang);
        crate::proxy::privacy_filter::preview(&config, &sample_text, placeholders)
    })
    .await
    .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn get_log_config(
    state: tauri::State<'_, crate::AppState>,
) -> Result<crate::proxy::types::LogConfig, AppError> {
    state.db.get_log_config()
}

#[tauri::command]
pub async fn set_log_config(
    state: tauri::State<'_, crate::AppState>,
    config: crate::proxy::types::LogConfig,
) -> Result<bool, String> {
    state.db.set_log_config(&config)?;
    log::set_max_level(config.to_level_filter());
    log::info!(
        "日志配置已更新: enabled={}, level={}",
        config.enabled,
        config.level
    );
    Ok(true)
}

#[cfg(test)]
mod enable_later_tests {
    use std::sync::Arc;

    use super::{import_existing_for_app, resume_skills_and_prompts};
    use crate::app_config::AppType;
    use crate::database::Database;
    use crate::scope::Feature;
    use crate::services::McpService;
    use crate::store::AppState;
    use crate::test_support::TestHome;

    /// 全新安装时只选了 Claude Code，别的应用里也已经有用户自己的配置。
    fn only_claude_chosen(home: &TestHome) -> AppState {
        for (path, text) in [
            (
                ".claude.json",
                r#"{"mcpServers":{"shared":{"type":"stdio","command":"npx"}}}"#,
            ),
            (
                ".claude/settings.json",
                r#"{"env":{"ANTHROPIC_BASE_URL":"https://a.example","ANTHROPIC_AUTH_TOKEN":"key-a"}}"#,
            ),
            (".codex/auth.json", r#"{"OPENAI_API_KEY":"key-codex"}"#),
            (
                ".codex/config.toml",
                r#"model_provider = "relay"

[model_providers.relay]
name = "relay"
base_url = "https://relay.example/v1"
wire_api = "responses"

[mcp_servers.shared]
command = "npx"

[mcp_servers.own]
command = "own"
"#,
            ),
            (".gemini/.env", "GEMINI_API_KEY=key-gemini\n"),
            (
                ".gemini/settings.json",
                r#"{"mcpServers":{"shared":{"command":"npx"},"own":{"command":"own"}}}"#,
            ),
            (
                ".grok/config.toml",
                "[mcp_servers.shared]\ncommand = \"npx\"\n\n[mcp_servers.own]\ncommand = \"own\"\n",
            ),
            (
                ".config/opencode/opencode.json",
                r#"{"mcp":{"shared":{"type":"local","command":["npx"]},"own":{"type":"local","command":["own"]}}}"#,
            ),
            (
                ".hermes/config.yaml",
                "mcp_servers:\n  shared:\n    command: npx\n  own:\n    command: own\n",
            ),
        ] {
            let file = home.path().join(path);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, text).unwrap();
        }
        let state = AppState::new(Arc::new(Database::memory().unwrap()));
        crate::settings::apply_initial_setup(Some(&[AppType::Claude]), &[]).unwrap();
        crate::run_startup_imports(&state);
        state
    }

    /// `set_app_managed(app, true)` 里碰数据库和客户端文件的那几步。
    fn enable(state: &AppState, app: &AppType) {
        assert!(crate::settings::set_app_managed(app, true).unwrap());
        import_existing_for_app(state, app);
        McpService::resume_for_app(state, app).unwrap();
        resume_skills_and_prompts(state, app);
    }

    fn mcp_ids(home: &TestHome, path: &str) -> (bool, bool) {
        let text = std::fs::read_to_string(home.path().join(path)).unwrap();
        (text.contains("shared"), text.contains("own"))
    }

    #[test]
    #[serial_test::serial]
    fn enabling_an_app_later_keeps_its_own_mcp_servers() {
        let home = TestHome::new();
        let state = only_claude_chosen(&home);

        for (app, path) in [
            (AppType::Codex, ".codex/config.toml"),
            (AppType::Gemini, ".gemini/settings.json"),
            (AppType::GrokBuild, ".grok/config.toml"),
            (AppType::OpenCode, ".config/opencode/opencode.json"),
            (AppType::Hermes, ".hermes/config.yaml"),
        ] {
            let name = app.as_str();
            enable(&state, &app);
            assert_eq!(mcp_ids(&home, path), (true, true), "{name}");
            // 以后切换供应商还会再投影一次，同样不能删
            McpService::sync_enabled_for_app(&state, &app).unwrap();
            assert_eq!(mcp_ids(&home, path), (true, true), "{name}");

            let servers = McpService::get_all_servers(&state).unwrap();
            assert!(servers["shared"].apps.is_enabled_for(&app), "{name}");
            // 应用里独有的留给 MCP 页提示导入
            assert!(!servers.contains_key("own"), "{name}");
        }
    }

    fn claude_only_skill(id: &str, directory: &str) -> crate::app_config::InstalledSkill {
        crate::app_config::InstalledSkill {
            id: id.into(),
            name: directory.into(),
            description: None,
            directory: directory.into(),
            repo_host: None,
            repo_owner: None,
            repo_name: None,
            repo_branch: None,
            readme_url: None,
            apps: crate::app_config::SkillApps::only(&AppType::Claude),
            installed_at: 1,
            content_hash: None,
            updated_at: 0,
        }
    }

    #[test]
    #[serial_test::serial]
    fn enabling_an_app_later_keeps_its_own_skill_of_the_same_name() {
        use crate::services::SkillService;

        let home = TestHome::new();
        let state = only_claude_chosen(&home);
        let write = |path: &str, text: &str| {
            let file = home.path().join(path);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, text).unwrap();
        };
        // 只启用 Claude 时装了 foo、bar。Codex 里有用户自己的 foo；bar 是以前同步过去的副本
        for name in ["foo", "bar"] {
            write(&format!(".cc-switch/skills/{name}/SKILL.md"), "managed");
            state
                .db
                .save_skill(&claude_only_skill(&format!("local:{name}"), name))
                .unwrap();
        }
        write(".codex/skills/foo/SKILL.md", "user copy");
        write(".codex/skills/foo/notes.txt", "only here");
        write(".codex/skills/bar/SKILL.md", "managed");
        let notes = home.path().join(".codex/skills/foo/notes.txt");

        enable(&state, &AppType::Codex);
        assert!(notes.exists(), "启用后");
        assert!(
            !home.path().join(".codex/skills/bar").exists(),
            "CC Switch 放的、已关掉的副本照常清理"
        );
        // 以后切换供应商还会再同步一次
        SkillService::sync_to_app(&state.db, &AppType::Codex).unwrap();
        assert!(notes.exists(), "再次同步后");
        // 没给 Codex 勾选，卸载也不该带走它自己的
        SkillService::uninstall(&state.db, "local:foo").unwrap();
        assert!(notes.exists(), "卸载后");
        assert!(!home.path().join(".cc-switch/skills/foo").exists());
    }

    #[test]
    #[serial_test::serial]
    fn apps_in_use_leave_out_the_official_seeds() {
        let home = TestHome::new();
        let state = AppState::new(Arc::new(Database::memory().unwrap()));
        state.db.init_default_official_providers().unwrap();
        assert!(super::apps_in_use(&state.db).unwrap().is_empty());

        // 官方卡被设为当前＝在用；累加式应用看有没有添加过供应商
        crate::settings::set_current_provider(&AppType::Codex, Some("codex-official")).unwrap();
        state
            .db
            .save_provider(
                &AppType::OpenCode,
                &crate::provider::Provider::with_id(
                    "mine".into(),
                    "Mine".into(),
                    serde_json::json!({}),
                    None,
                ),
            )
            .unwrap();
        assert_eq!(
            super::apps_in_use(&state.db).unwrap(),
            ["codex", "opencode"]
        );
        drop(home);
    }

    #[test]
    #[serial_test::serial]
    fn turning_mcp_back_on_keeps_servers_of_apps_enabled_meanwhile() {
        let home = TestHome::new();
        let state = only_claude_chosen(&home);

        crate::settings::set_feature_enabled(Feature::Mcp, false).unwrap();
        enable(&state, &AppType::Codex);
        let shared = &McpService::get_all_servers(&state).unwrap()["shared"];
        assert!(!shared.apps.codex, "MCP 关着时不认领");

        crate::settings::set_feature_enabled(Feature::Mcp, true).unwrap();
        for app in McpService::live_sync_apps() {
            McpService::resume_for_app(&state, &app).unwrap();
        }
        assert_eq!(mcp_ids(&home, ".codex/config.toml"), (true, true));
    }

    #[test]
    #[serial_test::serial]
    fn enabling_an_app_later_imports_its_provider_despite_the_official_seed() {
        let home = TestHome::new();
        let state = only_claude_chosen(&home);
        let ids = |app: &AppType| {
            let mut ids: Vec<_> = state
                .db
                .get_all_providers(app)
                .unwrap()
                .into_keys()
                .collect();
            ids.sort();
            ids
        };

        for (app, seed, key) in [
            (AppType::Codex, "codex-official", "key-codex"),
            (AppType::Gemini, "gemini-official", "key-gemini"),
        ] {
            assert_eq!(ids(&app), [seed]);
            enable(&state, &app);
            assert_eq!(ids(&app).len(), 2);
            let imported = state.db.get_provider_by_id("default", &app).unwrap();
            assert!(imported.unwrap().settings_config.to_string().contains(key));
            assert_eq!(
                crate::settings::get_current_provider(&app).as_deref(),
                Some("default")
            );
        }
    }

    #[test]
    #[serial_test::serial]
    fn re_enabling_an_app_on_its_official_card_imports_nothing() {
        let home = TestHome::new();
        let state = only_claude_chosen(&home);
        let app = AppType::Codex;
        // 停用前用的就是官方卡
        state
            .db
            .set_current_provider(&app, "codex-official")
            .unwrap();
        crate::settings::set_current_provider(&app, Some("codex-official")).unwrap();

        enable(&state, &app);

        assert_eq!(state.db.get_all_providers(&app).unwrap().len(), 1);
        assert_eq!(
            crate::settings::get_current_provider(&app).as_deref(),
            Some("codex-official")
        );
    }
}
