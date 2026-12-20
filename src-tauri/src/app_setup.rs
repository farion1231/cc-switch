//! Application bootstrap orchestration moved out of `lib::run`.
//!
//! The functions in this module are intentionally called in startup order from
//! [`setup`]. Each stage owns one side effect boundary so platform setup,
//! persistence recovery, imports and background workers can be reviewed
//! without reading the Tauri builder chain in `lib.rs`.

use super::*;

pub(super) fn setup(app: &mut tauri::App) -> Result<(), Box<dyn std::error::Error>> {
    prepare_runtime(app)?;

    let Some(db) = initialize_database(app) else {
        return Ok(());
    };
    let app_state = AppState::new(db);

    // 设置 AppHandle 用于代理故障转移时的 UI 更新
    app_state.proxy_service.set_app_handle(app.handle().clone());

    // 补完上次崩溃时写到一半的客户端文件（写前意图在 ~/.cc-switch/live-state.json），
    // 要在任何写客户端文件的启动步骤之前。
    crate::mode::operation::recover_on_startup(&app_state.db);
    // 上次退出或崩溃前没来得及删的 Claude 空值墓碑（切换时给开着的会话写的）接着删
    crate::services::provider::claude_direct::resume_tombstone_sweep();

    import_startup_data(&app_state);

    // 迁移旧的 app_config_dir 配置到 Store
    if let Err(e) = app_store::migrate_app_config_dir_from_settings(app.handle()) {
        log::warn!("迁移 app_config_dir 失败: {e}");
    }

    let startup_deeplink = register_deep_links(app);
    let _tray = build_tray(app, &app_state)?;
    #[cfg(target_os = "windows")]
    tray_compat::install(app.handle());
    register_runtime_state(app, app_state);

    // 自动更新：开关打开时后台定时检查并下载新版本（装不装由用户确认）
    crate::app_update::spawn_background_loop(app.handle().clone());
    spawn_startup_tasks(app.handle().clone());
    configure_main_window(app, startup_deeplink);

    Ok(())
}

/// Install process-wide crypto/logging hooks, app paths and desktop plugins.
fn prepare_runtime(app: &tauri::App) -> Result<(), Box<dyn std::error::Error>> {
    let _ = rustls::crypto::ring::default_provider().install_default();

    #[cfg(unix)]
    crate::config::ensure_private_default_app_config_dir(
        &crate::config::get_default_app_config_dir(),
    )?;

    // 预先刷新 Store 覆盖配置，确保后续路径读取正确（日志/数据库等）
    app_store::refresh_app_config_dir_override(app.handle());
    let app_config_dir = crate::config::get_app_config_dir();
    panic_hook::init_app_config_dir(app_config_dir);

    initialize_logging(app)?;

    #[cfg(unix)]
    raise_open_file_limit();

    // 首次读取覆盖路径时 logger 尚未可用；此处重放一次，
    // 让 Store 损坏或路径无效等启动警告能够真正落盘。
    let _ = app_store::refresh_app_config_dir_override(app.handle());

    #[cfg(target_os = "windows")]
    set_windows_app_user_model_id(app.handle());

    // 注册 Updater 插件（桌面端）；放在 logger 之后，确保失败可诊断。
    #[cfg(desktop)]
    {
        if let Err(e) = app
            .handle()
            .plugin(tauri_plugin_updater::Builder::new().build())
        {
            // 若配置不完整（如缺少 pubkey），跳过 Updater 而不中断应用
            log::warn!("初始化 Updater 插件失败，已跳过：{e}");
        }
    }

    // 注入 AppHandle 给 usage_events，让无 AppHandle 持有的写日志路径
    // 也能向前端推送 `usage-log-recorded`。
    // 放在日志系统初始化之后，确保 init 的日志能正常输出。
    usage_events::init(app.handle().clone());

    Ok(())
}

/// Initialize the rolling application log and install its global filter.
fn initialize_logging(app: &tauri::App) -> Result<(), Box<dyn std::error::Error>> {
    // 初始化日志（输出到 <app_config_dir>/logs/cc-switch.log）
    {
        use tauri_plugin_log::{RotationStrategy, Target, TargetKind, TimezoneStrategy};

        let log_dir = panic_hook::get_log_dir();

        // 确保日志目录存在
        if let Err(e) = std::fs::create_dir_all(&log_dir) {
            eprintln!("创建日志目录失败: {e}");
        }

        app.handle().plugin(
            tauri_plugin_log::Builder::default()
                // 底层保留 Trace 能力，便于加载用户配置后动态调高级别。
                // 插件注册后会立即把全局级别收紧到 Info，避免启动阶段全量 Trace。
                .level(log::LevelFilter::Trace)
                // plugin-log 的前端 command 会直达 logger，绕过 log 宏的全局
                // max_level；在分发层补一次过滤，确保动态总开关同样约束前端日志。
                .filter(|metadata| runtime_log_level_allows(metadata.level(), log::max_level()))
                .targets([
                    Target::new(TargetKind::Stdout),
                    Target::new(TargetKind::Folder {
                        path: log_dir,
                        file_name: Some("cc-switch".into()),
                    }),
                ])
                // KeepSome(4) 保留 4 个轮转归档，加上当前文件最多约 100 MiB。
                // 轮转仅按大小触发；跨重启继续追加，不再丢失上一次运行的日志。
                .rotation_strategy(RotationStrategy::KeepSome(4))
                .max_file_size(20 * 1024 * 1024)
                .timezone_strategy(TimezoneStrategy::UseLocal)
                .build(),
        )?;

        // 用户配置存在数据库中，数据库尚未打开时使用保守的 Info 级别。
        log::set_max_level(log::LevelFilter::Info);
        log::info!("=== CC Switch v{} started ===", env!("CARGO_PKG_VERSION"));
    }

    Ok(())
}

/// Validate/upgrade the SQLite database, or return `None` after opening the
/// recovery UI for a database written by a newer application version.
fn initialize_database(app: &tauri::App) -> Option<Arc<Database>> {
    // 初始化数据库
    let app_config_dir = crate::config::get_app_config_dir();
    let db_path = app_config_dir.join("cc-switch.db");
    let json_path = app_config_dir.join("config.json");

    // 检查是否需要从 config.json 迁移到 SQLite
    let has_json = json_path.exists();
    let has_db = db_path.exists();

    // 如果需要迁移，先验证 config.json 是否可以加载（在创建数据库之前）
    // 这样如果加载失败用户选择退出，数据库文件还没被创建，下次可以正常重试
    let migration_config = if !has_db && has_json {
        log::info!("检测到旧版配置文件，验证配置文件...");

        // 循环：支持用户重试加载配置文件
        loop {
            match crate::app_config::MultiAppConfig::load() {
                Ok(config) => {
                    log::info!("✓ 配置文件加载成功");
                    break Some(config);
                }
                Err(e) => {
                    log::error!("加载旧配置文件失败: {e}");
                    // 弹出系统对话框让用户选择
                    if !show_migration_error_dialog(app.handle(), &e.to_string()) {
                        // 用户选择退出（此时数据库还没创建，下次启动可以重试）
                        log::info!("用户选择退出程序");
                        std::process::exit(1);
                    }
                    // 用户选择重试，继续循环
                    log::info!("用户选择重试加载配置文件");
                }
            }
        }
    } else {
        None
    };

    // 现在创建数据库（包含 Schema 迁移）
    //
    // 说明：从 v3.8.* 升级的用户通常会走到这里的 SQLite schema 迁移，
    // 若迁移失败（数据库损坏/权限不足/user_version 过新等），需要给用户明确提示，
    // 否则表现可能只是“应用打不开/闪退”。
    //
    // 预检：数据库版本过新时，必须先于任何 schema 写操作（create_tables 内含
    // DROP/ALTER 等 DDL）进入恢复界面，避免旧应用对读不懂的更新版 DB 落写。
    match crate::database::Database::stored_user_version_exceeds_supported(&db_path) {
        Ok(Some(version)) => {
            log::warn!("数据库版本过新（v{version}），引导用户在应用内升级应用");
            crate::init_status::set_init_error(crate::init_status::InitErrorPayload {
                path: db_path.display().to_string(),
                error: format!(
                    "数据库版本过新（{version}），当前应用仅支持 {}，请升级应用后再尝试。",
                    crate::database::SCHEMA_VERSION
                ),
                kind: Some("db_version_too_new".to_string()),
                db_version: Some(version),
                supported_version: Some(crate::database::SCHEMA_VERSION),
            });
            // 主窗口默认 visible:false，恢复界面必须强制显示
            if let Some(window) = app.get_webview_window("main") {
                #[cfg(target_os = "windows")]
                {
                    let _ = window.set_skip_taskbar(false);
                }
                #[cfg(not(target_os = "linux"))]
                window_fit::fit_to_work_area(&window);
                let _ = window.show();
                let _ = window.set_focus();
            }
            return None;
        }
        Ok(None) => {}
        Err(e) => {
            log::warn!("预检数据库版本失败，继续正常初始化流程: {e}");
        }
    }

    let db = loop {
        match crate::database::Database::init() {
            Ok(db) => break Arc::new(db),
            Err(e) => {
                log::error!("Failed to init database: {e}");

                if !show_database_init_error_dialog(app.handle(), &db_path, &e.to_string()) {
                    log::info!("用户选择退出程序");
                    std::process::exit(1);
                }

                log::info!("用户选择重试初始化数据库");
            }
        }
    };

    // 数据库可用后立即应用持久化日志级别，避免后续服务初始化
    // 继续使用启动阶段的 Info 回退。损坏配置显式 fail-closed 到 Info。
    match db.get_log_config() {
        Ok(log_config) => {
            log::set_max_level(log_config.to_level_filter());
            log::info!(
                "已加载日志配置: enabled={}, level={}",
                log_config.enabled,
                log_config.level
            );
        }
        Err(e) => {
            log::set_max_level(log::LevelFilter::Info);
            log::warn!("读取日志配置失败，已回退到 info: {e}");
        }
    }

    // 如果有预加载的配置，执行迁移
    if let Some(config) = migration_config {
        log::info!("开始执行数据迁移...");

        match db.migrate_from_json(&config) {
            Ok(_) => {
                log::info!("✓ 配置迁移成功");
                // 标记迁移成功，供前端显示 Toast
                crate::init_status::set_migration_success();
                // 归档旧配置文件（重命名而非删除，便于用户恢复）
                let archive_path = json_path.with_extension("json.migrated");
                if let Err(e) = std::fs::rename(&json_path, &archive_path) {
                    log::warn!("归档旧配置文件失败: {e}");
                } else {
                    log::info!("✓ 旧配置已归档为 config.json.migrated");
                }
            }
            Err(e) => {
                // 配置加载成功但迁移失败的情况极少（磁盘满等），仅记录日志
                log::error!("配置迁移失败: {e}，将从现有配置导入");
            }
        }
    }

    Some(db)
}

/// Import per-table defaults and live provider configurations after recovery.
fn import_startup_data(app_state: &AppState) {
    // ============================================================
    // 按表独立判断的导入逻辑（各类数据独立检查，互不影响）
    // ============================================================

    // 1. 初始化默认 Skills 仓库（已有内置检查：表非空则跳过）
    match app_state.db.init_default_skill_repos() {
        Ok(count) if count > 0 => {
            log::info!("✓ Initialized {count} default skill repositories");
        }
        Ok(_) => {} // 表非空，静默跳过
        Err(e) => log::warn!("✗ Failed to initialize default skill repos: {e}"),
    }

    // 1.1. Skills 统一管理迁移：当数据库迁移到 v3 结构后，自动从各应用目录导入到 SSOT
    // 触发条件由 schema 迁移设置 settings.skills_ssot_migration_pending = true 控制。
    match app_state.db.get_setting("skills_ssot_migration_pending") {
        Ok(Some(flag)) if flag == "true" || flag == "1" => {
            // 安全保护：如果用户已经有 v3 结构的 Skills 数据，就不要自动清空重建。
            let has_existing = app_state
                .db
                .get_all_installed_skills()
                .map(|skills| !skills.is_empty())
                .unwrap_or(false);

            if has_existing {
                log::info!(
                    "Detected skills_ssot_migration_pending but skills table not empty; skipping auto import."
                );
                let _ = app_state
                    .db
                    .set_setting("skills_ssot_migration_pending", "false");
            } else {
                match crate::services::skill::migrate_skills_to_ssot(&app_state.db) {
                    Ok(count) => {
                        log::info!("✓ Auto imported {count} skill(s) into SSOT");
                        if count > 0 {
                            crate::init_status::set_skills_migration_result(count);
                        }
                        let _ = app_state
                            .db
                            .set_setting("skills_ssot_migration_pending", "false");
                    }
                    Err(e) => {
                        log::warn!("✗ Failed to auto import legacy skills to SSOT: {e}");
                        crate::init_status::set_skills_migration_error(e.to_string());
                        // 保留 pending 标志，方便下次启动重试
                    }
                }
            }
        }
        Ok(_) => {} // 未开启迁移标志，静默跳过
        Err(e) => log::warn!("✗ Failed to read skills migration flag: {e}"),
    }

    // 1.5. 自动导入 live 配置 + seed 官方预设供应商（Claude / Codex / Gemini）
    //
    // 先 import 后 seed 是有意为之：先把用户手动配置的 settings.json / auth.json / .env
    // 落成 "default" provider 设为 current，再追加官方预设（is_current=false）。
    // 降级回旧版时，旧版的回填和整份写入仍靠这一行保住用户原来的 live 配置。
    //
    // 捕获首次运行快照：所有全新装用户都会看到欢迎弹窗介绍 CC Switch 的工作方式。
    // 读失败时默认不弹，宁可漏弹也不要因为故障打扰用户。
    let first_run_already_confirmed = crate::settings::get_settings()
        .first_run_notice_confirmed
        .unwrap_or(false);
    let fresh_install_at_startup = app_state.db.is_providers_empty().unwrap_or(false);

    for app_type in
        crate::app_config::AppType::all().filter(crate::services::provider::imports_default_config)
    {
        if !crate::services::provider::should_import_default_config_on_startup(app_state, &app_type)
            .unwrap_or(false)
        {
            log::debug!(
                "○ {} already has providers; live import skipped",
                app_type.as_str()
            );
            continue;
        }

        match crate::services::provider::import_default_config(app_state, app_type.clone()) {
            Ok(true) => log::info!(
                "✓ Imported live config for {} as default provider",
                app_type.as_str()
            ),
            Ok(false) => log::debug!(
                "○ {} already has providers; live import skipped",
                app_type.as_str()
            ),
            Err(e) => log::debug!("○ No live config to import for {}: {e}", app_type.as_str()),
        }
    }

    if let Err(error) = crate::services::provider::initialize_dsh_profiles(app_state) {
        log::warn!("Initializing DeepSeek Harness profiles failed: {error}");
    }

    match app_state.db.init_default_official_providers() {
        Ok(count) if count > 0 => {
            log::info!("✓ Seeded {count} official provider(s)");
        }
        Ok(_) => {}
        Err(e) => log::warn!("✗ Failed to seed official providers: {e}"),
    }

    {
        let db_for_codex_history_migration = app_state.db.clone();
        tauri::async_runtime::spawn_blocking(move || {
            match crate::codex_history_migration::maybe_migrate_codex_third_party_history_provider_bucket(
                &db_for_codex_history_migration,
            ) {
                Ok(outcome) => {
                    if let Some(reason) = outcome.skipped_reason {
                        log::debug!("○ Codex history provider bucket migration skipped: {reason}");
                    } else {
                        log::info!(
                            "✓ Codex history provider bucket migration completed: sources={}, jsonl_files={}, state_rows={}",
                            outcome.source_provider_ids.len(),
                            outcome.migrated_jsonl_files,
                            outcome.migrated_state_rows
                        );
                    }
                }
                Err(e) => {
                    log::warn!("✗ Codex history provider bucket migration failed: {e}");
                }
            }

            match crate::codex_history_migration::maybe_migrate_codex_provider_template_bucket(
                &db_for_codex_history_migration,
            ) {
                Ok(outcome) => {
                    if let Some(reason) = outcome.skipped_reason {
                        log::debug!("○ Codex provider template bucket migration skipped: {reason}");
                    } else if !outcome.migrated_provider_ids.is_empty() {
                        log::info!(
                            "✓ Codex provider template bucket migration completed: providers={}",
                            outcome.migrated_provider_ids.len()
                        );
                    }
                }
                Err(e) => {
                    log::warn!("✗ Codex provider template bucket migration failed: {e}");
                }
            }

            // 旧版官方路由桶（cc-switch-official）迁回 openai，须在统一迁移之前：
            // 开关开着时，紧接着的统一迁移会把它们按正常流程带进 custom。
            match crate::codex_history_migration::maybe_migrate_codex_legacy_official_history_to_openai_bucket() {
                Ok(outcome) => {
                    if let Some(reason) = outcome.skipped_reason {
                        log::debug!("○ Codex legacy official history bucket migration skipped: {reason}");
                    } else {
                        log::info!(
                            "✓ Codex legacy official history bucket migration completed: jsonl_files={}, state_rows={}",
                            outcome.migrated_jsonl_files,
                            outcome.migrated_state_rows
                        );
                    }
                }
                Err(e) => {
                    log::warn!("✗ Codex legacy official history bucket migration failed: {e}");
                }
            }

            // 统一会话开关的官方历史迁移：开关开着且勾选了迁入既有会话时，每次启动
            // 都把留在 openai 桶的会话迁进 custom（新版 Codex 会把它们锁成只读）；
            // 函数内部自门控，state DB 里没有 openai 线程时直接跳过。
            match crate::codex_history_migration::maybe_migrate_codex_official_history_to_unified_bucket() {
                Ok(outcome) => {
                    if let Some(reason) = outcome.skipped_reason {
                        log::debug!("○ Codex official history unify migration skipped: {reason}");
                    } else {
                        log::info!(
                            "✓ Codex official history unify migration completed: jsonl_files={}, state_rows={}",
                            outcome.migrated_jsonl_files,
                            outcome.migrated_state_rows
                        );
                    }
                }
                Err(e) => {
                    log::warn!("✗ Codex official history unify migration failed: {e}");
                }
            }
        });
    }

    // 老用户 / 已确认的路径由 `fresh_install_at_startup` 自行拦截，这里不做写入。
    // 字段只由前端在用户点击"我知道了"时 save_settings 回写，语义是"用户显式确认过"。
    if !first_run_already_confirmed && fresh_install_at_startup {
        log::info!("✓ First-run welcome notice pending");
    }

    // 尚未手动选过 WorkBuddy 版本且本机只安装了其中一版时，自动固定为该版本，
    // 避免非中文界面的老用户升级后按默认语言规则被切到另一版。
    if let Some(edition) = crate::workbuddy_config::init_edition_from_installed() {
        log::info!(
            "✓ Detected installed WorkBuddy edition: {}",
            edition.display_name()
        );
    }

    // 1.6. 自动同步累加模式应用的原生 providers 到数据库
    //
    // additive 模式的 import 函数按 id 幂等——
    // 新 id 执行导入，已有 id 则更新 settings 和 display name，所以每次
    // 启动都跑是安全的：既保证新装用户开箱可见 live 中的供应商，也让外部
    // 修改的 live 文件能在重启后同步到数据库（与之前依赖前端"导入当前配置"
    // 按钮手动触发不同）。
    //
    // 底层 read_*_config 在文件不存在时返回默认空配置，因此新装且无
    // live 文件的用户走 Ok(0) 路径，不会产生错误日志噪音。
    match crate::services::provider::import_opencode_providers_from_live(app_state) {
        Ok(count) if count > 0 => {
            log::info!("✓ Synced {count} OpenCode provider(s) from live config");
        }
        Ok(_) => log::debug!("○ No OpenCode provider changes from live config"),
        Err(e) => log::warn!("✗ Failed to import OpenCode providers: {e}"),
    }
    match crate::services::provider::import_openclaw_providers_from_live(app_state) {
        Ok(count) if count > 0 => {
            log::info!("✓ Synced {count} OpenClaw provider(s) from live config");
        }
        Ok(_) => log::debug!("○ No OpenClaw provider changes from live config"),
        Err(e) => log::warn!("✗ Failed to import OpenClaw providers: {e}"),
    }
    match crate::services::provider::import_hermes_providers_from_live(app_state) {
        Ok(count) if count > 0 => {
            log::info!("✓ Synced {count} Hermes provider(s) from live config");
        }
        Ok(_) => log::debug!("○ No Hermes provider changes from live config"),
        Err(e) => log::warn!("✗ Failed to import Hermes providers: {e}"),
    }
    match crate::services::provider::import_pi_providers_from_live(app_state) {
        Ok(count) if count > 0 => {
            log::info!("✓ Synced {count} Pi provider(s) from native config");
        }
        Ok(_) => log::debug!("○ No Pi provider changes from native config"),
        Err(e) => log::warn!("✗ Failed to import Pi providers: {e}"),
    }
    match crate::services::provider::import_omp_providers_from_live(app_state) {
        Ok(count) if count > 0 => {
            log::info!("✓ Synced {count} Oh My Pi provider(s) from native config");
        }
        Ok(_) => log::debug!("○ No Oh My Pi provider changes from native config"),
        Err(e) => log::warn!("✗ Failed to import Oh My Pi providers: {e}"),
    }
    match crate::services::provider::import_zcode_providers_from_live(app_state) {
        Ok(count) if count > 0 => {
            log::info!("✓ Synced {count} ZCode provider(s) from live config");
        }
        Ok(_) => log::debug!("○ No ZCode provider changes from live config"),
        Err(e) => log::warn!("✗ Failed to import ZCode providers: {e}"),
    }

    // 2. OMO 配置导入（当数据库中无 OMO provider 时，从本地文件导入）
    {
        let has_omo = app_state
            .db
            .get_all_providers(&AppType::OpenCode)
            .map(|providers| {
                providers
                    .values()
                    .any(|p| p.category.as_deref() == Some("omo"))
            })
            // 读不出 OpenCode 的供应商时不导入：没法确认已有，导入会每次启动都多加一份。
            .unwrap_or(true);
        if !has_omo {
            match crate::services::OmoService::import_from_local(
                app_state,
                &crate::services::omo::STANDARD,
            ) {
                Ok(provider) => {
                    log::info!(
                        "✓ Imported OMO config from local as provider '{}'",
                        provider.name
                    );
                }
                Err(AppError::OmoConfigNotFound) => {
                    log::debug!("○ No OMO config to import");
                }
                Err(e) => {
                    log::warn!("✗ Failed to import OMO config from local: {e}");
                }
            }
        }
    }

    // 2.3 OMO Slim config import (when no omo-slim provider in DB, import from local)
    {
        let has_omo_slim = app_state
            .db
            .get_all_providers(&AppType::OpenCode)
            .map(|providers| {
                providers
                    .values()
                    .any(|p| p.category.as_deref() == Some("omo-slim"))
            })
            // 读不出 OpenCode 的供应商时不导入：没法确认已有，导入会每次启动都多加一份。
            .unwrap_or(true);
        if !has_omo_slim {
            match crate::services::OmoService::import_from_local(
                app_state,
                &crate::services::omo::SLIM,
            ) {
                Ok(provider) => {
                    log::info!(
                        "✓ Imported OMO Slim config from local as provider '{}'",
                        provider.name
                    );
                }
                Err(AppError::OmoConfigNotFound) => {
                    log::debug!("○ No OMO Slim config to import");
                }
                Err(e) => {
                    log::warn!("✗ Failed to import OMO Slim config from local: {e}");
                }
            }
        }
    }

    // 3. 导入 MCP 服务器配置（表空时触发）
    if app_state.db.is_mcp_table_empty().unwrap_or(false) {
        log::info!("MCP table empty, importing from live configurations...");

        for (app, label) in [
            (crate::app_config::AppType::Claude, "Claude"),
            (crate::app_config::AppType::Codex, "Codex"),
            (crate::app_config::AppType::Gemini, "Gemini"),
            (crate::app_config::AppType::GrokBuild, "Grok Build"),
            (crate::app_config::AppType::OpenCode, "OpenCode"),
            (crate::app_config::AppType::Hermes, "Hermes"),
        ] {
            match crate::services::mcp::McpService::import_from_app(app_state, &app) {
                Ok(count) if count > 0 => {
                    log::info!("✓ Imported {count} MCP server(s) from {label}");
                }
                Ok(_) => log::debug!("○ No {label} MCP servers found to import"),
                Err(e) => log::warn!("✗ Failed to import {label} MCP: {e}"),
            }
        }
    }

    // 4. 导入提示词文件（表空时触发）
    if app_state.db.is_prompts_table_empty().unwrap_or(false) {
        log::info!("Prompts table empty, importing from live configurations...");

        for app in [
            crate::app_config::AppType::Claude,
            crate::app_config::AppType::Codex,
            crate::app_config::AppType::Gemini,
            crate::app_config::AppType::GrokBuild,
            crate::app_config::AppType::OpenCode,
            crate::app_config::AppType::OpenClaw,
            crate::app_config::AppType::Hermes,
            crate::app_config::AppType::Pi,
            crate::app_config::AppType::Mcode,
            crate::app_config::AppType::WorkBuddy,
            crate::app_config::AppType::Codebuddy,
        ] {
            match crate::services::prompt::PromptService::import_from_file_on_first_launch(
                app_state,
                app.clone(),
            ) {
                Ok(count) if count > 0 => {
                    log::info!("✓ Imported {count} prompt(s) for {}", app.as_str());
                }
                Ok(_) => log::debug!("○ No prompt file found for {}", app.as_str()),
                Err(e) => log::warn!("✗ Failed to import prompt for {}: {e}", app.as_str()),
            }
        }
    }
}

/// Register the OS deep-link handlers and return whether a cold-start URL was
/// already dispatched while registering them.
fn register_deep_links(app: &tauri::App) -> bool {
    // 注册 deep-link URL 处理器（使用正确的 DeepLinkExt API）
    log::info!("=== Registering deep-link URL handler ===");

    // Linux 和 Windows 调试模式需要显式注册
    #[cfg(any(target_os = "linux", all(debug_assertions, windows)))]
    {
        #[cfg(target_os = "linux")]
        {
            // Use Tauri's path API: on Linux data_dir() is $XDG_DATA_HOME or ~/.local/share
            // tauri-plugin-deep-link writes to: ~/.local/share/applications/cc-switch-handler.desktop
            // Only register if .desktop file doesn't exist to avoid overwriting user customizations
            let should_register = app
                .path()
                .data_dir()
                .map(|d| !d.join("applications/cc-switch-handler.desktop").exists())
                .unwrap_or(true);

            if should_register {
                if let Err(e) = app.deep_link().register_all() {
                    log::error!("✗ Failed to register deep link schemes: {}", e);
                } else {
                    log::info!("✓ Deep link schemes registered (Linux)");
                }
            } else {
                log::info!("⊘ Deep link handler already exists, skipping registration");
            }
        }

        #[cfg(all(debug_assertions, windows))]
        {
            if let Err(e) = app.deep_link().register_all() {
                log::error!("✗ Failed to register deep link schemes: {}", e);
            } else {
                log::info!("✓ Deep link schemes registered (Windows debug)");
            }
        }
    }

    // 注册 URL 处理回调（所有平台通用）
    app.deep_link().on_open_url({
        let app_handle = app.handle().clone();
        move |event| {
            log::info!("=== Deep Link Event Received (on_open_url) ===");
            let urls = event.urls();
            log::info!("Received {} URL(s)", urls.len());

            if crate::lightweight::is_lightweight_mode() {
                if let Err(e) = crate::lightweight::exit_lightweight_mode(&app_handle) {
                    log::error!("退出轻量模式重建窗口失败: {e}");
                }
            }

            for (i, url) in urls.iter().enumerate() {
                let url_str = url.as_str();
                log::debug!("  URL[{i}]: {}", url_for_log(url_str));

                if handle_deeplink_url(&app_handle, url_str, true, "on_open_url") {
                    break; // Process only first ccswitch:// URL
                }
            }
        }
    });
    log::info!("✓ Deep-link URL handler registered");

    // 冷启动补取：Windows/Linux 上插件在自身初始化时就解析了启动参数并发出事件，
    // macOS 的 Opened 也可能早于这里，都赶在上面的回调注册之前，只能从 get_current 取。
    // 万一两边都处理了同一条链接也无妨：暂存区只留最新一条，前端处理完就清除。
    let mut startup_deeplink = false;
    match app.deep_link().get_current() {
        Ok(Some(urls)) => {
            for url in urls {
                if handle_deeplink_url(app.handle(), url.as_str(), true, "get_current") {
                    startup_deeplink = true;
                    break;
                }
            }
        }
        Ok(None) => {}
        Err(e) => log::warn!("读取启动时的深链接失败: {e}"),
    }
    startup_deeplink
}

/// Build the tray icon; the returned handle must stay alive for the app's lifetime.
fn build_tray(
    app: &tauri::App,
    app_state: &AppState,
) -> Result<tauri::tray::TrayIcon, Box<dyn std::error::Error>> {
    // 构建托盘：Windows 左键打开主界面，右键默认弹出面板；macOS 左右键默认都弹出面板。
    // 设置里打开「原生托盘菜单」就挂原生菜单（`tray::apply_tray_style` 运行时切换）。
    // Linux（AppIndicator）不派发点击事件，只能出原生菜单，菜单里有一项打开面板。
    let native_menu = tray_panel::uses_native_menu();
    let mut tray_builder = TrayIconBuilder::with_id(tray::TRAY_ID)
        .on_tray_icon_event(tray::handle_tray_icon_event)
        .on_menu_event(|app, event| {
            tray::handle_tray_menu_event(app, &event.id.0);
        })
        .show_menu_on_left_click(tray::native_menu_on_left_click(native_menu));
    // 鼠标悬停提示（macOS 不设，见 `tray::TRAY_TOOLTIP_ENABLED`）
    if tray::TRAY_TOOLTIP_ENABLED {
        tray_builder = tray_builder.tooltip(tray::DEFAULT_TRAY_TOOLTIP);
    }
    if native_menu {
        let menu = tray::create_tray_menu(app.handle(), app_state)?;
        tray_builder = tray_builder.menu(&menu);
    }

    // 使用平台对应的托盘图标（macOS 使用模板图标适配深浅色）；出问题时 tray.rs 换成带圆点的那张
    if let Some((icon, template)) = tray::base_tray_icon(app.handle()) {
        tray_builder = tray_builder.icon(icon).icon_as_template(template);
    }

    // Linux 托盘需要把图标写入磁盘。WSL 的 XDG_RUNTIME_DIR 可能指向
    // 不存在或不可写的目录，使用应用缓存目录避免因此中止启动。
    #[cfg(target_os = "linux")]
    {
        tray_builder = tray_builder.temp_dir_path(app.path().app_cache_dir()?.join("tray-icon"));
    }

    Ok(tray_builder.build(app)?)
}

/// Start auto-sync workers and register shared managers in the Tauri state container.
fn register_runtime_state(app: &tauri::App, app_state: AppState) {
    crate::services::auto_sync::start_worker::<crate::services::webdav_auto_sync::WebDavAutoSync>(
        app_state.db.clone(),
        app.handle().clone(),
    );
    crate::services::auto_sync::start_worker::<crate::services::s3_auto_sync::S3AutoSync>(
        app_state.db.clone(),
        app.handle().clone(),
    );
    // 将同一个实例注入到全局状态，避免重复创建导致的不一致
    app.manage(app_state);
    app.manage(services::kimi_oauth::KimiOAuthManager::default());
    app.manage(commands::QoderAuthState::default());

    // 初始化 SkillService
    let skill_service = SkillService::new();
    app.manage(commands::skill::SkillServiceState(Arc::new(skill_service)));

    // 初始化 CopilotAuthManager
    {
        use crate::proxy::providers::copilot_auth::CopilotAuthManager;
        use commands::CopilotAuthState;
        use tokio::sync::RwLock;

        let app_config_dir = crate::config::get_app_config_dir();
        let copilot_auth_manager = CopilotAuthManager::new(app_config_dir);
        app.manage(CopilotAuthState(Arc::new(RwLock::new(
            copilot_auth_manager,
        ))));
        log::info!("✓ CopilotAuthManager initialized");
    }

    // 初始化 CodexOAuthManager (ChatGPT Plus/Pro 反代)
    {
        use commands::CodexOAuthState;

        let codex_oauth_manager = app.state::<AppState>().codex_oauth_manager.clone();
        app.manage(CodexOAuthState(codex_oauth_manager));
        log::info!("✓ CodexOAuthManager initialized");
    }

    // 初始化 xAI OAuthManager (Grok API 反代)
    {
        use commands::XaiOAuthState;

        let xai_oauth_manager = app.state::<AppState>().xai_oauth_manager.clone();
        app.manage(XaiOAuthState(xai_oauth_manager));
        log::info!("✓ XaiOAuthManager initialized");
    }

    // Antigravity 官方账号（授权中心加号、切 agy 的全局登录）
    {
        use crate::services::agy_account::AgyAccountManager;
        let manager = AgyAccountManager::new(crate::config::get_app_config_dir());
        app.manage(commands::AgyAccountState(Arc::new(manager)));
    }

    // WorkBuddy 官方账号（授权中心收录、切换桌面端登录的快照）
    {
        use crate::services::workbuddy_account::WorkBuddyAccountManager;
        let manager = WorkBuddyAccountManager::new(crate::config::get_app_config_dir());
        app.manage(commands::WorkBuddyAccountState(Arc::new(manager)));
    }
    // CodeBuddy 官方账号（授权中心收录、切 CodeBuddy 的全局登录）
    {
        use crate::services::codebuddy_account::CodebuddyAccountManager;
        let manager = Arc::new(CodebuddyAccountManager::new(
            crate::config::get_app_config_dir(),
        ));
        app.manage(commands::CodebuddyAccountState(manager.clone()));
        // 上次退出时终端登录还没登完：删掉 CC Switch 写的登出标记，恢复原来的登录
        tauri::async_runtime::spawn(async move {
            match manager.recover_stale_marker().await {
                Ok(true) => log::info!("[CodebuddyAccount] 已恢复上次未完成登录前的登录"),
                Ok(false) => {}
                Err(error) => {
                    log::warn!("[CodebuddyAccount] 恢复上次登录前的登出标记失败: {error}")
                }
            }
        });
    }

    // Claude Code 官方订阅账号（授权中心加号；每个账号一个 CLAUDE_CONFIG_DIR）
    {
        use crate::services::claude_account::ClaudeAccountManager;
        let data_dir = crate::config::get_app_config_dir();
        let manager = ClaudeAccountManager::new(data_dir.clone());
        app.manage(commands::ClaudeAccountState(Arc::new(manager)));
        let db = app.state::<AppState>().db.clone();
        std::thread::spawn(move || {
            // 上次切换登录时崩溃、断电：先补完（配置操作在前面已补完，指针已落定）
            crate::services::provider::claude_official::recover_login_switch(&db);
            // 默认目录的设置、MCP 可能在 CC Switch 没运行时改过
            crate::services::claude_account::sync_all_shared(&data_dir)
        });
    }

    // 初始化全局出站代理 HTTP 客户端
    {
        let db = &app.state::<AppState>().db;
        let proxy_url = db.get_global_proxy_url().ok().flatten();

        if let Err(e) = crate::proxy::http_client::init(proxy_url.as_deref()) {
            log::error!("[GlobalProxy] [GP-005] Failed to initialize with saved config: {e}");

            // 清除无效的代理配置
            if proxy_url.is_some() {
                log::warn!("[GlobalProxy] [GP-006] Clearing invalid proxy config from database");
                if let Err(clear_err) = db.set_global_proxy_url(None) {
                    log::error!(
                        "[GlobalProxy] [GP-007] Failed to clear invalid config: {clear_err}"
                    );
                }
            }

            // 使用直连模式重新初始化
            if let Err(fallback_err) = crate::proxy::http_client::init(None) {
                log::error!(
                    "[GlobalProxy] [GP-008] Failed to initialize direct connection: {fallback_err}"
                );
            }
        }
    }
}

/// Spawn post-startup recovery, maintenance and periodic sync workers.
fn spawn_startup_tasks(app_handle: tauri::AppHandle) {
    // 异常退出恢复 + 代理状态自动恢复
    tauri::async_runtime::spawn(async move {
        let state = app_handle.state::<AppState>();

        // 必须排在 auto-extract 之前：先把历史泄漏进 Gemini 共享片段的凭据
        // 清干净，否则紧接着的提取会基于被污染的 live 再写一遍。
        if let Err(e) =
            crate::services::provider::ProviderService::scrub_leaked_gemini_common_config(&state)
                .await
        {
            log::warn!("清理 Gemini 通用配置泄漏凭据失败: {e}");
        }

        initialize_common_config_snippets(&state);

        // 定下各应用的直连 / 代理模式（处理旧版遗留的接管状态），再把代理模式的
        // 应用接上。要排在通用配置片段的自动提取之后：它读的是直连的 live。
        crate::mode::controller::startup(&state).await;
        // #8268 测试版给 agy 装过包装脚本、改过 shell 启动文件，撤掉带标记的部分。
        if let Err(e) = crate::services::provider::agy_direct::migrate_legacy_launcher(&state.db) {
            log::warn!("清理旧版 agy 启动器失败: {e}");
        }
        // 启动流程走完：托盘这时才开始报「路由服务没在运行」，并记下退回直连的应用。
        crate::tray::mark_startup_settled(&app_handle);
        // AGY 读不了链接进 skills 目录的技能（Windows 扫描时跳过，agy 1.5.29 起读文件被拦），
        // 后台把旧版本建的链接修复为真实目录。
        {
            let db_for_agy_skills = state.db.clone();
            tauri::async_runtime::spawn_blocking(move || {
                match crate::services::SkillService::repair_agy_skill_links(&db_for_agy_skills) {
                    Ok(count) if count > 0 => {
                        log::info!("✓ AGY Skill 链接自愈完成，共修复 {count} 个");
                    }
                    Ok(_) => {}
                    Err(e) => log::warn!("AGY Skill 链接自愈失败: {e}"),
                }
            });
        }
        // Codex 官方做路由、发布了 Stack 模型时，官方模型列表过期就在后台刷新。
        crate::services::provider::codex_official_models::start_background_checks(
            state.inner().clone(),
        );
        // 为本机已保存的官方账号补齐卡片，保留其他设备同步来的卡片配置。
        let sync_handle = app_handle.clone();
        tauri::async_runtime::spawn(async move {
            crate::commands::official_cards_sync::sync_all_official_account_cards_on_startup(
                &sync_handle,
            )
            .await;
        });

        // Backup and log maintenance can hold the database lock for a
        // long time. Keep disk work off both the UI and async workers.
        // The first interval tick runs startup maintenance; later ticks
        // run daily, without a catch-up burst after sleep.
        let db_for_timer = state.db.clone();
        tauri::async_runtime::spawn(async move {
            const PERIODIC_MAINTENANCE_INTERVAL_SECS: u64 = 24 * 60 * 60;
            let mut interval = tokio::time::interval(std::time::Duration::from_secs(
                PERIODIC_MAINTENANCE_INTERVAL_SECS,
            ));
            interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            loop {
                interval.tick().await;
                let db = db_for_timer.clone();
                match tauri::async_runtime::spawn_blocking(move || db.periodic_backup_if_needed())
                    .await
                {
                    Ok(Ok(())) => {}
                    Ok(Err(e)) => log::warn!("Periodic maintenance failed: {e}"),
                    Err(e) => log::warn!("Periodic maintenance task failed: {e}"),
                }
            }
        });

        // Session log usage sync: 启动时同步一次，之后每 10 分钟兜底一次（防 CLI 清理旧会话
        // 文件前漏导入）；用量页打开时由前端按所选间隔加扫
        let db_for_session_sync = state.db.clone();
        tauri::async_runtime::spawn(async move {
            const SESSION_SYNC_INTERVAL_SECS: u64 = 10 * 60;

            async fn run_session_sync(
                db: std::sync::Arc<crate::database::Database>,
                backfill: bool,
            ) {
                // 手动扫描模式下跳过定时扫描；backfill 轮（启动首轮）仍进入，
                // 费用回填只修补数据库既有行（含代理记账行），不读会话文件
                if !backfill && !crate::settings::get_settings().session_auto_sync_enabled {
                    return;
                }
                let _guard = crate::services::session_usage::session_sync_mutex()
                    .lock()
                    .await;
                let task = tauri::async_runtime::spawn_blocking(move || {
                    if backfill {
                        if let Err(error) = db.backfill_missing_usage_costs() {
                            log::warn!("Usage cost startup backfill failed: {error}");
                        }
                    }
                    let result = if crate::settings::get_settings().session_auto_sync_enabled {
                        crate::services::session_usage::sync_all_unlocked(&db)
                    } else {
                        crate::services::session_usage::SessionSyncResult::default()
                    };
                    // 仅在低频后台定时同步与启动回填结束后回收 SQLite 页缓存，
                    // 不影响前台用量页高频自动刷新的热缓存。
                    db.shrink_memory();
                    result
                });
                match task.await {
                    Ok(result) if !result.errors.is_empty() => {
                        log::warn!(
                            "Session usage sync completed with {} error(s)",
                            result.errors.len()
                        );
                    }
                    Ok(_) => {}
                    Err(error) => log::warn!("Session usage blocking task failed: {error}"),
                }
            }

            // 首次同步（含费用回填）
            run_session_sync(db_for_session_sync.clone(), true).await;

            // 定期同步
            let mut interval =
                tokio::time::interval(std::time::Duration::from_secs(SESSION_SYNC_INTERVAL_SECS));
            interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            interval.tick().await; // skip immediate first tick
            loop {
                interval.tick().await;
                run_session_sync(db_for_session_sync.clone(), false).await;
            }
        });
    });
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StartupWindowMode {
    Lightweight,
    Silent,
    Normal,
}

/// Decide how the main window should start. A cold-start deep link always wins
/// so its import dialog is visible; lightweight mode takes precedence over
/// silent mode when both persisted switches happen to be enabled.
fn startup_window_mode(
    lightweight_mode: bool,
    silent_startup: bool,
    startup_deeplink: bool,
) -> StartupWindowMode {
    if startup_deeplink {
        StartupWindowMode::Normal
    } else if lightweight_mode {
        StartupWindowMode::Lightweight
    } else if silent_startup {
        StartupWindowMode::Silent
    } else {
        StartupWindowMode::Normal
    }
}

/// Apply decorated-window preferences and the requested startup visibility mode.
fn configure_main_window(app: &tauri::App, startup_deeplink: bool) {
    // 静默启动：根据设置决定是否显示主窗口
    let settings = crate::settings::get_settings();
    if let Some(window) = app.get_webview_window("main") {
        // 在窗口首次显示前同步装饰状态，避免前端加载后再切换导致标题栏闪烁
        // Linux：由设置决定（解决 Wayland 下系统窗口按钮不可用的问题）
        #[cfg(target_os = "linux")]
        let _ = window.set_decorations(!settings.use_app_window_controls);
        // Windows：一律去掉系统标题栏，用页头里的应用内窗口按钮；保留阴影和边缘缩放
        #[cfg(target_os = "windows")]
        {
            let _ = window.set_decorations(false);
            let _ = window.set_shadow(true);
        }
        // window-state 插件恢复的位置可能压在任务栏 / Dock 下面，首次显示前收回工作区。
        // 放在装饰设置之后，按最终的窗口外框计算。
        #[cfg(not(target_os = "linux"))]
        window_fit::fit_to_work_area(&window);
        // 上次退出时在轻量模式 / 开了静默启动：照旧只留托盘。由深链接冷启动的要给用户看
        // 导入对话框，两种都按正常启动处理：上面 get_current 已经显示过窗口，在 Windows /
        // Linux 上是同步显示的，这里再 hide 就会把导入对话框藏起来。
        match startup_window_mode(
            settings.lightweight_mode,
            settings.silent_startup,
            startup_deeplink,
        ) {
            StartupWindowMode::Lightweight => {
                if let Err(e) = crate::lightweight::enter_lightweight_mode(app.handle()) {
                    log::error!("启动时恢复轻量模式失败: {e}");
                } else {
                    log::info!("上次退出时在轻量模式，启动后已恢复");
                }
            }
            StartupWindowMode::Silent => {
                // 静默启动模式：保持窗口隐藏
                if window.hide().is_ok() {
                    let _ = window.emit("main-window-visibility-changed", ());
                }
                #[cfg(target_os = "windows")]
                let _ = window.set_skip_taskbar(true);
                #[cfg(target_os = "macos")]
                tray::apply_tray_policy(app.handle(), false);
                log::info!("静默启动模式：主窗口已隐藏");
            }
            StartupWindowMode::Normal => {
                // 正常启动模式：显示窗口
                #[cfg(not(target_os = "windows"))]
                if window.show().is_ok() {
                    let _ = window.emit("main-window-visibility-changed", ());
                }
                #[cfg(target_os = "windows")]
                log::info!("正常启动模式：等待主页面加载完成后显示主窗口");
                #[cfg(not(target_os = "windows"))]
                log::info!("正常启动模式：主窗口已显示");

                // Linux: 解决首次启动 UI 无响应问题（Tauri #10746 + wry #637）。
                // 激活焦点并重新分配 WebView 的 GTK 布局。
                #[cfg(target_os = "linux")]
                {
                    linux_fix::nudge_main_window(window.clone(), "startup");
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn startup_window_mode_preserves_deeplink_and_lightweight_precedence() {
        assert_eq!(
            startup_window_mode(false, false, false),
            StartupWindowMode::Normal
        );
        assert_eq!(
            startup_window_mode(false, true, false),
            StartupWindowMode::Silent
        );
        assert_eq!(
            startup_window_mode(true, true, false),
            StartupWindowMode::Lightweight
        );
        assert_eq!(
            startup_window_mode(true, true, true),
            StartupWindowMode::Normal
        );
    }
}
