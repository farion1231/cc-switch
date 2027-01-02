use crate::commands::{
    agy_account::AgyAccountState, copilot::CopilotAuthState, xai_oauth::XaiOAuthState,
};
use indexmap::IndexMap;
use tauri::{Emitter, Manager, State};

use super::run_db_task;
use crate::app_config::AppType;
use crate::commands::grokbuild_desktop_account::GrokBuildDesktopAccountState;
use crate::error::AppError;
use crate::provider::{ClaudeDesktopMode, Provider, ProviderMeta};
use crate::provider_kind::ProviderKind;
use crate::services::grokbuild_desktop_account::{
    self, DesktopSyncNotice, GrokBuildDesktopAccountManager,
};
use crate::services::provider::{agy_direct, EditorSave, EditorView};
use crate::services::{
    EndpointLatency, ProviderService, ProviderSortUpdate, SpeedtestService, SwitchResult,
};
use crate::store::AppState;
use std::str::FromStr;

// 常量定义
const TEMPLATE_TYPE_GITHUB_COPILOT: &str = "github_copilot";
const TEMPLATE_TYPE_TOKEN_PLAN: &str = "token_plan";
const TEMPLATE_TYPE_BALANCE: &str = "balance";
const TEMPLATE_TYPE_OFFICIAL_SUBSCRIPTION: &str = "official_subscription";
const COPILOT_UNIT_PREMIUM: &str = "requests";

#[tauri::command]
pub async fn get_providers<R: tauri::Runtime>(
    app_handle: tauri::AppHandle<R>,
    state: State<'_, AppState>,
    app: String,
) -> Result<IndexMap<String, Provider>, String> {
    let app_type = AppType::from_str(&app)?;
    // 启动会话同步也使用同一个数据库连接，等待它的锁不能占住 UI 线程。
    let (accounts, _) = super::official_cards_sync::sync_saved_accounts(
        &app_handle,
        &state,
        &app_type,
        None,
        false,
    )
    .await?;
    run_db_task(&state, move |state| {
        use crate::services::provider::official_account_cards;
        let mut providers = ProviderService::list(state, app_type.clone())?;
        let local: std::collections::HashSet<_> = accounts.iter().map(|a| a.id.trim()).collect();
        official_account_cards::retain_local_accounts(&mut providers, &app_type, |id| {
            local.contains(id)
        });
        Ok::<_, AppError>(providers)
    })
    .await
}

/// Grok Build 切换 / 保存之后同步桌面端。CLI 已经生效，没同步上（或要重启桌面端）只发事件，
/// 由主界面统一弹提示；返回同一份提示给托盘用。
pub(crate) fn sync_grok_desktop<R: tauri::Runtime>(
    app: &tauri::AppHandle<R>,
    sync: impl FnOnce(&GrokBuildDesktopAccountManager) -> Option<DesktopSyncNotice>,
) -> Option<DesktopSyncNotice> {
    let accounts = app.state::<GrokBuildDesktopAccountState>();
    let notice = sync(&accounts.0)?;
    if let Err(e) = app.emit("grokbuild-desktop-sync", &notice) {
        log::error!("发射 grokbuild-desktop-sync 事件失败: {e}");
    }
    Some(notice)
}

/// Grok Build 的一张卡；读不出来时当没有，不能因为桌面端拦住保存、删除和模式切换。
fn grok_card(state: &AppState, id: &str) -> Option<Provider> {
    state
        .db
        .get_provider_by_id(id, &AppType::GrokBuild)
        .unwrap_or_else(|e| {
            log::warn!("读取 Grok Build 供应商 {id} 失败，跳过桌面端: {e}");
            None
        })
}

/// Grok Build 正在用的卡。路由模式下的官方卡不算：它不能走路由，桌面端也不跟着动。
fn grok_card_in_use(state: &AppState) -> Option<Provider> {
    let app = AppType::GrokBuild;
    let id =
        crate::mode::current::provider_for(&state.db, &app, crate::mode::current::Purpose::InUse)
            .unwrap_or_else(|e| {
            log::warn!("读取 Grok Build 当前供应商失败，跳过桌面端: {e}");
            None
        })?;
    let routed = crate::mode::current::is_proxy(&app);
    grok_card(state, &id).filter(|card| !(routed && card.has_official_category()))
}

/// Grok Build 进出路由、换路由目标之后，桌面端的 Key 跟着正在用的卡走。
pub(crate) async fn sync_grok_desktop_after_mode_change<R: tauri::Runtime>(
    app_handle: &tauri::AppHandle<R>,
    app: &AppType,
) {
    if *app != AppType::GrokBuild {
        return;
    }
    let handle = app_handle.clone();
    let synced = tauri::async_runtime::spawn_blocking(move || {
        if let Some(card) = grok_card_in_use(handle.state::<AppState>().inner()) {
            sync_grok_desktop(&handle, |accounts| {
                grokbuild_desktop_account::sync_after_mode_change(&card, accounts)
            });
        }
    })
    .await;
    if let Err(e) = synced {
        log::warn!("模式切换后同步 Grok Build Desktop 的任务失败: {e}");
    }
}

/// 提示里的「重试」：把正在用的卡再同步一次到桌面端。返回有没有同步上；没同步上时照旧发事件。
#[tauri::command]
pub async fn retry_grok_desktop_sync(app_handle: tauri::AppHandle) -> Result<bool, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let card = grok_card_in_use(app_handle.state::<AppState>().inner())
            .filter(grokbuild_desktop_account::follows_card);
        let Some(card) = card else {
            return false;
        };
        let notice = sync_grok_desktop(&app_handle, |accounts| {
            grokbuild_desktop_account::sync_after_switch(&card, accounts)
        });
        notice.is_none()
    })
    .await
    .map_err(|e| format!("同步 Grok Build Desktop 的任务失败: {e}"))
}

/// 库里读不出来的供应商（只给界面展示、删除）。
#[tauri::command]
pub async fn get_unreadable_providers(
    state: State<'_, AppState>,
    app: String,
) -> Result<Vec<crate::database::UnreadableEntry>, String> {
    let app_type = AppType::from_str(&app)?;
    let state = state.inner().clone();
    Ok(tauri::async_runtime::spawn_blocking(move || {
        ProviderService::list_unreadable(&state, app_type)
    })
    .await
    .map_err(|e| format!("读取供应商列表任务失败: {e}"))??)
}

#[tauri::command]
pub async fn get_current_provider(
    state: State<'_, AppState>,
    app: String,
) -> Result<String, String> {
    let app_type = AppType::from_str(&app)?;
    let state = state.inner().clone();
    Ok(
        tauri::async_runtime::spawn_blocking(move || ProviderService::current(&state, app_type))
            .await
            .map_err(|e| format!("读取当前供应商任务失败: {e}"))??,
    )
}

#[tauri::command]
pub async fn add_provider(
    app_handle: tauri::AppHandle,
    app: String,
    provider: Provider,
    #[allow(non_snake_case)] addToLive: Option<bool>,
    #[allow(non_snake_case)] editorSave: Option<EditorSave>,
) -> Result<crate::services::provider::ProviderMutationResult, String> {
    let app_type = AppType::from_str(&app)?;
    let add_to_live = addToLive.unwrap_or(true);
    tauri::async_runtime::spawn_blocking(move || {
        let state = app_handle
            .try_state::<AppState>()
            .ok_or_else(|| "应用状态不可用".to_string())?;
        if app_type == AppType::Agy && add_to_live {
            return agy_direct::save_from_editor_with_outcome(
                state.inner(),
                &app_handle.state::<AgyAccountState>().0,
                provider,
                editorSave,
            )
            .map_err(|e| e.to_string());
        }
        let desktop_target = if app_type == AppType::GrokBuild && add_to_live {
            let will_become_current = crate::mode::current::provider_for(
                &state.db,
                &AppType::GrokBuild,
                crate::mode::current::Purpose::Direct,
            )
            .map_err(|e| e.to_string())?
            .is_none();
            (will_become_current
                && !(crate::mode::current::is_proxy(&AppType::GrokBuild)
                    && provider.has_official_category()))
            .then(|| provider.clone())
        } else {
            None
        };
        let added = ProviderService::add_from_editor_with_outcome(
            state.inner(),
            app_type,
            provider,
            add_to_live,
            editorSave,
        )
        .map_err(|e| e.to_string())?;
        if let Some(target) = desktop_target.as_ref() {
            sync_grok_desktop(&app_handle, |accounts| {
                grokbuild_desktop_account::sync_after_switch(target, accounts)
            });
        }
        Ok(added)
    })
    .await
    .map_err(|e| format!("供应商添加任务执行失败: {e}"))?
}

#[tauri::command]
pub async fn update_provider<R: tauri::Runtime>(
    app_handle: tauri::AppHandle<R>,
    app: String,
    provider: Provider,
    #[allow(non_snake_case)] originalId: Option<String>,
    #[allow(non_snake_case)] editorSave: Option<EditorSave>,
) -> Result<crate::services::provider::ProviderMutationResult, String> {
    let app_type = AppType::from_str(&app)?;
    tauri::async_runtime::spawn_blocking(move || {
        let state = app_handle
            .try_state::<AppState>()
            .ok_or_else(|| "应用状态不可用".to_string())?;
        if app_type == AppType::Agy && originalId.as_ref().is_none_or(|id| id == &provider.id) {
            return agy_direct::save_from_editor_with_outcome(
                state.inner(),
                &app_handle.state::<AgyAccountState>().0,
                provider,
                editorSave,
            )
            .map_err(|e| e.to_string());
        }
        let desktop_change = if app_type == AppType::GrokBuild {
            let effective_id = originalId.as_deref().unwrap_or(provider.id.as_str());
            let current = grok_card_in_use(state.inner());
            grok_card(state.inner(), effective_id)
                .map(|previous| (previous, provider.clone(), current))
        } else {
            None
        };
        let updated = ProviderService::update_from_editor_with_outcome(
            state.inner(),
            app_type,
            originalId.as_deref(),
            provider,
            editorSave,
        )
        .map_err(|e| e.to_string())?;
        if let Some((previous, next, current)) = desktop_change.as_ref() {
            sync_grok_desktop(&app_handle, |accounts| match current {
                Some(current) if current.id == previous.id => {
                    grokbuild_desktop_account::sync_after_save(previous, next, accounts)
                }
                current => grokbuild_desktop_account::sync_after_idle_card_change(
                    previous,
                    Some(next),
                    current.as_ref(),
                    accounts,
                ),
            });
        }
        Ok(updated)
    })
    .await
    .map_err(|e| format!("供应商更新任务执行失败: {e}"))?
}

/// 供应商编辑器底部 JSON 的显示内容：切到这个供应商之后配置文件会是什么样。
/// `settingsConfig` 是供应商的行（新增时传空对象）。
/// Codex draft metadata wins over the stored provider's metadata when supplied.
#[tauri::command]
pub async fn get_provider_editor_view(
    app_handle: tauri::AppHandle,
    app: String,
    #[allow(non_snake_case)] settingsConfig: serde_json::Value,
    category: Option<String>,
    #[allow(non_snake_case)] providerId: Option<String>,
    meta: Option<ProviderMeta>,
) -> Result<EditorView, String> {
    let app_type = AppType::from_str(&app)?;
    tauri::async_runtime::spawn_blocking(move || {
        let state = app_handle
            .try_state::<AppState>()
            .ok_or_else(|| "应用状态不可用".to_string())?;
        let category = ProviderService::editor_category(
            state.inner(),
            &app_type,
            providerId.as_deref(),
            category,
        )?;
        ProviderService::editor_view_with_meta(
            state.inner(),
            app_type,
            &settingsConfig,
            category.as_deref(),
            providerId.as_deref(),
            meta.as_ref(),
        )
        .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| format!("读取编辑器内容失败: {e}"))?
}

#[tauri::command]
pub async fn delete_provider<R: tauri::Runtime>(
    app_handle: tauri::AppHandle<R>,
    state: State<'_, AppState>,
    app: String,
    id: String,
) -> Result<crate::services::provider::ProviderMutationResult, String> {
    let app_type = AppType::from_str(&app)?;
    run_db_task(&state, move |state| {
        let removed = (app_type == AppType::GrokBuild)
            .then(|| grok_card(state, &id))
            .flatten();
        let outcome = ProviderService::delete_with_outcome(state, app_type, &id)?;
        if let Some(removed) = removed {
            let current = grok_card_in_use(state);
            sync_grok_desktop(&app_handle, |accounts| {
                grokbuild_desktop_account::sync_after_idle_card_change(
                    &removed,
                    None,
                    current.as_ref(),
                    accounts,
                )
            });
        }
        Ok::<_, AppError>(outcome)
    })
    .await
}

#[tauri::command]
pub async fn add_provider_to_live_config(
    state: tauri::State<'_, AppState>,
    app: String,
    id: String,
) -> Result<bool, String> {
    let app_type = AppType::from_str(&app)?;
    let state = state.inner().clone();
    Ok(tauri::async_runtime::spawn_blocking(move || {
        ProviderService::add_to_live_config(&state, app_type, &id).map(|_| true)
    })
    .await
    .map_err(|e| format!("供应商添加到应用任务失败: {e}"))??)
}

#[tauri::command]
pub async fn remove_provider_from_live_config(
    state: tauri::State<'_, AppState>,
    app: String,
    id: String,
) -> Result<bool, String> {
    let app_type = AppType::from_str(&app)?;
    let state = state.inner().clone();
    Ok(tauri::async_runtime::spawn_blocking(move || {
        ProviderService::remove_from_live_config(&state, app_type, &id).map(|_| true)
    })
    .await
    .map_err(|e| format!("供应商从应用移除任务失败: {e}"))??)
}

fn switch_provider_internal(
    state: &AppState,
    app_type: AppType,
    id: &str,
) -> Result<SwitchResult, AppError> {
    // Codex：切换前后各看一次新会话落在哪组，跨组时提示（另一组的旧会话不会跟着切换）。
    let codex_bucket_before = matches!(app_type, AppType::Codex)
        .then(crate::codex_history_migration::codex_live_history_bucket)
        .flatten();
    let mut result = ProviderService::switch(state, app_type.clone(), id)?;
    if matches!(app_type, AppType::Codex) {
        result.codex_history_split = crate::codex_history_migration::codex_history_split_hint(
            codex_bucket_before.as_deref(),
        );
    }
    Ok(result)
}

#[doc(hidden)]
pub fn switch_provider_test_hook(
    state: &AppState,
    app_type: AppType,
    id: &str,
) -> Result<SwitchResult, AppError> {
    switch_provider_internal(state, app_type, id)
}

#[tauri::command]
pub async fn switch_provider(
    app_handle: tauri::AppHandle,
    app: String,
    id: String,
) -> Result<SwitchResult, String> {
    let app_type = AppType::from_str(&app)?;
    let handle = app_handle.clone();
    let result = tauri::async_runtime::spawn_blocking(move || {
        let state = handle
            .try_state::<AppState>()
            .ok_or_else(|| "应用状态不可用".to_string())?;
        if app_type == AppType::Agy {
            return agy_direct::switch_with_login(
                state.inner(),
                &handle.state::<AgyAccountState>().0,
                &id,
            )
            .map_err(|e| e.to_string());
        }
        let desktop_target = if app_type == AppType::GrokBuild {
            state
                .db
                .get_provider_by_id(&id, &app_type)
                .map_err(|e| e.to_string())?
                .filter(|target| {
                    !(crate::mode::current::is_proxy(&AppType::GrokBuild)
                        && target.has_official_category())
                })
        } else {
            None
        };
        let result =
            switch_provider_internal(state.inner(), app_type, &id).map_err(|e| e.to_string())?;
        if let Some(target) = desktop_target.as_ref() {
            sync_grok_desktop(&handle, |accounts| {
                grokbuild_desktop_account::sync_after_switch(target, accounts)
            });
        }
        Ok(result)
    })
    .await
    .map_err(|e| format!("供应商切换任务执行失败: {e}"))??;
    Ok(result)
}

fn import_default_config_internal(state: &AppState, app_type: AppType) -> Result<bool, AppError> {
    if matches!(app_type, AppType::GrokBuild) {
        // 官方登录态（live 语法合法且无自定义模型表）+ 用户手动导入：
        // 导入的正确结果是让 Grok Official 成为当前供应商，而非报错。
        // 只挂在命令层 = 只有手动动作可达；启动自动导入走 service 层、
        // 官方态照旧报错静默跳过，删掉的官方条目不会被重启复活
        //（全项目惯例：启动自动导入只产出 default，从不产出官方条目）。
        if let Ok(settings) = crate::grok_config::read_grok_live_settings() {
            let config = settings
                .get("config")
                .and_then(serde_json::Value::as_str)
                .unwrap_or_default();
            if crate::grok_config::is_official_live_config(config) {
                state.db.ensure_official_seed_by_id(
                    crate::database::GROKBUILD_OFFICIAL_PROVIDER_ID,
                    AppType::GrokBuild,
                )?;
                state.db.set_current_provider(
                    &app_type,
                    crate::database::GROKBUILD_OFFICIAL_PROVIDER_ID,
                )?;
                crate::settings::set_current_provider(
                    &app_type,
                    Some(crate::database::GROKBUILD_OFFICIAL_PROVIDER_ID),
                )?;
                return Ok(true);
            }
        }

        // Safety net: 与 claude-desktop 导入同语义 —— 用户主动点导入是"重新
        // 整理该表"的隐式信号，把官方入口补回来。覆盖导入必然失败的场景
        //（live 文件缺失 / TOML 语法错误 / 残缺的自定义配置），避免
        // "报错 + 空列表"死胡同。失败只 warn，不影响导入主流程。
        if let Err(e) = state.db.ensure_official_seed_by_id(
            crate::database::GROKBUILD_OFFICIAL_PROVIDER_ID,
            AppType::GrokBuild,
        ) {
            log::warn!("Failed to ensure grokbuild-official seed during import: {e}");
        }
    }

    let imported = ProviderService::import_default_config(state, app_type.clone())?;

    if imported {
        // Extract common config snippet (mirrors old startup logic in lib.rs)
        if state.db.should_auto_extract_config_snippet(&app_type)? {
            match ProviderService::extract_common_config_snippet(state, app_type.clone()) {
                Ok(snippet) if !snippet.is_empty() && snippet != "{}" => {
                    let _ = state.db.set_config_snippet(&app_type, Some(snippet));
                    let _ = state.db.set_config_snippet_cleared(&app_type, false);
                }
                _ => {}
            }
        }

        ProviderService::migrate_legacy_common_config_usage_if_needed(state, app_type.clone())?;
    }

    Ok(imported)
}

#[doc(hidden)]
pub fn import_default_config_test_hook(
    state: &AppState,
    app_type: AppType,
) -> Result<bool, AppError> {
    import_default_config_internal(state, app_type)
}

#[tauri::command]
pub async fn import_default_config(
    state: State<'_, AppState>,
    app: String,
) -> Result<bool, String> {
    let app_type = AppType::from_str(&app)?;
    run_db_task(&state, move |state| {
        import_default_config_internal(state, app_type)
    })
    .await
}

#[tauri::command]
pub async fn get_claude_desktop_status(
    state: State<'_, AppState>,
) -> Result<crate::claude_desktop_config::ClaudeDesktopStatus, AppError> {
    let proxy_running = state.proxy_service.is_running().await;
    crate::claude_desktop_config::get_status(state.db.as_ref(), proxy_running)
}

#[tauri::command]
pub fn get_claude_desktop_default_routes(
) -> Vec<crate::claude_desktop_config::ClaudeDesktopDefaultRoute> {
    crate::claude_desktop_config::default_proxy_routes()
}

#[tauri::command]
pub async fn import_claude_desktop_providers_from_claude(
    state: State<'_, AppState>,
    replace_existing: Option<bool>,
) -> Result<usize, String> {
    let replace_existing = replace_existing.unwrap_or(false);
    run_db_task(&state, move |state| {
        import_claude_desktop_providers(state, replace_existing)
    })
    .await
}

fn import_claude_desktop_providers(
    state: &AppState,
    replace_existing: bool,
) -> Result<usize, String> {
    // 读不出来的 Claude 供应商没法转换，跳过；它在 Claude 那边原样保留。
    let claude_providers = state
        .db
        .get_provider_rows(&AppType::Claude)?
        .into_readable("从 Claude 导入 Claude Desktop 供应商");
    let existing_ids = state.db.get_provider_ids(&AppType::ClaudeDesktop)?;

    let mut imported = 0usize;
    for provider in claude_providers.values() {
        if existing_ids.contains(&provider.id) && !replace_existing {
            continue;
        }

        let mut desktop_provider = provider.clone();
        desktop_provider.in_failover_queue = false;
        let meta = desktop_provider.meta.get_or_insert_with(Default::default);

        if crate::claude_desktop_config::is_compatible_direct_provider(provider)
            && claude_provider_models_are_claude_safe(provider)
        {
            meta.claude_desktop_mode = Some(ClaudeDesktopMode::Direct);
        } else if let Some(routes) = suggested_claude_desktop_routes(provider) {
            meta.claude_desktop_mode = Some(ClaudeDesktopMode::Proxy);
            meta.claude_desktop_model_routes = routes;
        } else {
            continue;
        }

        if existing_ids.contains(&provider.id) {
            // Reuse the normal update path: current direct/proxy providers must
            // keep their live configuration and mode guards in sync with the row.
            ProviderService::update(state, AppType::ClaudeDesktop, None, desktop_provider)
                .map_err(|e| e.to_string())?;
        } else {
            state
                .db
                .save_provider(&AppType::ClaudeDesktop, &desktop_provider)?;
        }
        imported += 1;
    }

    // Safety net: 用户可能手动删除过 claude-desktop-official seed。
    // 用户主动点 import 是"重新整理 ClaudeDesktop 表"的隐式信号，把官方入口补回来。
    // 失败只 warn，不影响 imported 主流程；imported 计数语义保持纯净。
    if let Err(e) = state.db.ensure_official_seed_by_id(
        crate::database::CLAUDE_DESKTOP_OFFICIAL_PROVIDER_ID,
        AppType::ClaudeDesktop,
    ) {
        log::warn!("Failed to ensure claude-desktop-official seed during import: {e}");
    }

    Ok(imported)
}

#[tauri::command]
pub async fn ensure_claude_desktop_official_provider(
    state: State<'_, AppState>,
) -> Result<bool, String> {
    run_db_task(&state, |state| {
        state.db.ensure_official_seed_by_id(
            crate::database::CLAUDE_DESKTOP_OFFICIAL_PROVIDER_ID,
            AppType::ClaudeDesktop,
        )
    })
    .await
}

#[tauri::command]
pub async fn ensure_grokbuild_official_provider(
    state: State<'_, AppState>,
) -> Result<bool, String> {
    run_db_task(&state, |state| {
        state.db.ensure_official_seed_by_id(
            crate::database::GROKBUILD_OFFICIAL_PROVIDER_ID,
            AppType::GrokBuild,
        )
    })
    .await
}

fn claude_provider_models_are_claude_safe(provider: &Provider) -> bool {
    let Some(env) = provider
        .settings_config
        .get("env")
        .and_then(|value| value.as_object())
    else {
        return true;
    };

    [
        "ANTHROPIC_MODEL",
        "ANTHROPIC_DEFAULT_HAIKU_MODEL",
        "ANTHROPIC_DEFAULT_SONNET_MODEL",
        "ANTHROPIC_DEFAULT_OPUS_MODEL",
    ]
    .into_iter()
    .filter_map(|key| env.get(key).and_then(|value| value.as_str()))
    .map(str::trim)
    .filter(|value| !value.is_empty())
    .all(crate::claude_desktop_config::is_claude_safe_model_id)
}

pub(crate) fn suggested_claude_desktop_routes(
    provider: &Provider,
) -> Option<std::collections::HashMap<String, crate::provider::ClaudeDesktopModelRoute>> {
    let env = provider
        .settings_config
        .get("env")
        .and_then(|value| value.as_object())?;
    let mut routes = std::collections::HashMap::new();
    let supports_1m_default = ProviderKind::declared(provider).is_none();

    fn add_route(
        routes: &mut std::collections::HashMap<String, crate::provider::ClaudeDesktopModelRoute>,
        env: &serde_json::Map<String, serde_json::Value>,
        route_key: &str,
        env_key: &str,
        supports_1m_default: bool,
    ) {
        let Some(raw_model) = env
            .get(env_key)
            .and_then(|value| value.as_str())
            .map(str::trim)
            .filter(|value| !value.is_empty())
        else {
            return;
        };

        // Claude 端 env 值可能带 [1M] 后缀；Claude Desktop schema 不接受后缀，
        // 改用 supports1m 字段表达 1M 能力。在 import 边界做单向翻译。
        let marker = crate::claude_desktop_config::ONE_M_CONTEXT_MARKER.as_bytes();
        let raw_bytes = raw_model.as_bytes();
        let has_1m_marker = raw_bytes.len() >= marker.len()
            && raw_bytes[raw_bytes.len() - marker.len()..].eq_ignore_ascii_case(marker);
        let stripped_model: &str = if has_1m_marker {
            raw_model[..raw_model.len() - marker.len()].trim_end()
        } else {
            raw_model
        };
        if stripped_model.is_empty() {
            return;
        }
        let effective_supports_1m = supports_1m_default || has_1m_marker;
        let explicit_label_override = env
            .get(&format!("{env_key}_NAME"))
            .and_then(|value| value.as_str())
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string);
        let label_override = explicit_label_override.clone().or_else(|| {
            (!crate::claude_desktop_config::is_claude_safe_model_id(stripped_model))
                .then(|| stripped_model.to_string())
        });

        // 何时覆盖既有 label_override：原本为空 / 这次来的是 explicit _NAME /
        // 既有值只是 stripped_model 派生的占位（被 explicit 或更具体的值挤掉）。
        let should_overwrite = |existing: Option<&str>| {
            existing.is_none()
                || explicit_label_override.is_some()
                || existing == Some(stripped_model)
        };

        let merge_into = |existing: &mut crate::provider::ClaudeDesktopModelRoute| {
            let merged = existing.supports_1m.unwrap_or(false) || effective_supports_1m;
            existing.supports_1m = Some(merged);
            if should_overwrite(existing.label_override.as_deref()) {
                existing.label_override = label_override.clone();
            }
        };

        if let Some(existing) = routes
            .values_mut()
            .find(|existing| existing.model == stripped_model)
        {
            merge_into(existing);
            return;
        }

        routes
            .entry(route_key.to_string())
            .and_modify(merge_into)
            .or_insert_with(|| crate::provider::ClaudeDesktopModelRoute {
                model: stripped_model.to_string(),
                label_override,
                supports_1m: Some(effective_supports_1m),
            });
    }

    for spec in crate::claude_desktop_config::DEFAULT_PROXY_ROUTES {
        add_route(
            &mut routes,
            env,
            spec.route_id,
            spec.env_key,
            supports_1m_default,
        );
    }

    // 三个 default env_key 全空时用 ANTHROPIC_MODEL 派生兜底路由。
    if routes.is_empty() {
        let primary_route = crate::claude_desktop_config::DEFAULT_PROXY_ROUTES[0].route_id;
        add_route(
            &mut routes,
            env,
            primary_route,
            "ANTHROPIC_MODEL",
            supports_1m_default,
        );
    }

    (!routes.is_empty()).then_some(routes)
}

#[allow(non_snake_case)]
#[tauri::command]
pub async fn queryProviderUsage(
    app_handle: tauri::AppHandle,
    state: State<'_, AppState>,
    copilot_state: State<'_, CopilotAuthState>,
    xai_state: State<'_, XaiOAuthState>,
    #[allow(non_snake_case)] providerId: String, // 使用 camelCase 匹配前端
    app: String,
) -> Result<crate::provider::UsageResult, String> {
    let app_type = AppType::from_str(&app)?;
    // inner 可能以两种形式失败：
    //   1) 返回 Ok(UsageResult { success: false, .. }) —— 确定性失败（401、脚本
    //      报错、未知供应商等）。写进 UsageCache 并刷新托盘，让
    //      format_script_summary 的 success 守卫生效、suffix 自然消失。
    //   2) 返回 Err(String) —— 瞬时传输失败（网络/超时）及 DB/Copilot fetch 等。
    //      不写失败快照、不 emit：保留上一份托盘快照，与前端 react-query reject
    //      保留上次 data 的语义一致；否则失败快照会经 useUsageCacheBridge 盲写
    //      回 query 缓存，抹掉 reject 本该保留的旧值。
    let inner = query_provider_usage_inner(
        &state,
        &copilot_state,
        &xai_state,
        app_type.clone(),
        &providerId,
    )
    .await;
    if let Ok(snapshot) = &inner {
        let payload = serde_json::json!({
            "kind": "script",
            "appType": app_type.as_str(),
            "providerId": &providerId,
            "data": snapshot,
        });
        if let Err(e) = app_handle.emit("usage-cache-updated", payload) {
            log::error!("emit usage-cache-updated (script) 失败: {e}");
        }
        state
            .usage_cache
            .put_script(app_type, providerId, snapshot.clone());
        crate::tray::schedule_tray_refresh(&app_handle);
    }
    inner
}

/// Resolve `(base_url, api_key)` for native usage queries, delegating to the
/// per-app resolver on `Provider`. Missing provider → empty credentials.
fn resolve_native_credentials(app_type: &AppType, provider: Option<&Provider>) -> (String, String) {
    provider
        .map(|p| p.resolve_usage_credentials(app_type))
        .unwrap_or_default()
}

fn resolve_coding_plan_credentials(
    app_type: &AppType,
    provider: Option<&Provider>,
    usage_script: Option<&crate::provider::UsageScript>,
) -> (String, String) {
    let is_zenmux = usage_script
        .and_then(|s| s.coding_plan_provider.as_deref())
        .map(|provider| provider.eq_ignore_ascii_case("zenmux"))
        .unwrap_or(false);

    if !is_zenmux {
        return resolve_native_credentials(app_type, provider);
    }

    let script_base_url = usage_script
        .and_then(|s| s.base_url.as_deref())
        .unwrap_or("")
        .trim_end_matches('/')
        .to_string();
    let script_api_key = usage_script
        .and_then(|s| s.api_key.as_deref())
        .unwrap_or("")
        .to_string();

    if !script_base_url.is_empty() && !script_api_key.is_empty() {
        return (script_base_url, script_api_key);
    }

    let native = resolve_native_credentials(app_type, provider);
    if !native.0.is_empty() && !native.1.is_empty() {
        native
    } else {
        (script_base_url, script_api_key)
    }
}

async fn query_provider_usage_inner(
    state: &AppState,
    copilot_state: &CopilotAuthState,
    xai_state: &XaiOAuthState,
    app_type: AppType,
    provider_id: &str,
) -> Result<crate::provider::UsageResult, String> {
    // 从数据库读取供应商信息，检查特殊模板类型
    let providers = state
        .db
        .get_provider_rows(&app_type)
        .map_err(|e| format!("Failed to get providers: {e}"))?;
    let provider = providers
        .get(provider_id)
        .map_err(|e| format!("Failed to get providers: {e}"))?;
    let usage_script = provider
        .and_then(|p| p.meta.as_ref())
        .and_then(|m| m.usage_script.as_ref());
    let template_type = usage_script
        .and_then(|s| s.template_type.as_deref())
        .unwrap_or("");
    // Coding Plan / 余额查询发往这家供应商：跟随它的代理（未配置时同全局）
    let provider_proxy = provider.and_then(|p| p.proxy_url(&app_type));

    // ── GitHub Copilot 专用路径 ──
    // 新建的 Copilot 反代卡不存用量配置（入口已隐藏），按卡认；托盘按同一规则查它（#10106）。
    let copilot_proxy =
        app_type != AppType::Copilot && provider.is_some_and(|p| p.is_github_copilot());
    if template_type == TEMPLATE_TYPE_GITHUB_COPILOT || copilot_proxy {
        let copilot_account_id = provider
            .and_then(|p| p.meta.as_ref())
            .and_then(|m| m.managed_account_id_for(TEMPLATE_TYPE_GITHUB_COPILOT));

        let auth_manager = copilot_state.0.read().await;
        let usage = match copilot_account_id.as_deref() {
            Some(account_id) => auth_manager
                .fetch_usage_for_account(account_id)
                .await
                .map_err(|e| format!("Failed to fetch Copilot usage: {e}"))?,
            None => auth_manager
                .fetch_usage()
                .await
                .map_err(|e| format!("Failed to fetch Copilot usage: {e}"))?,
        };
        let premium = &usage.quota_snapshots.premium_interactions;
        let used = premium.entitlement - premium.remaining;

        return Ok(crate::provider::UsageResult {
            success: true,
            data: Some(vec![crate::provider::UsageData {
                pace_window: Default::default(),
                plan_name: Some(usage.copilot_plan),
                remaining: Some(premium.remaining as f64),
                remaining_kind: None,
                total: Some(premium.entitlement as f64),
                used: Some(used as f64),
                unit: Some(COPILOT_UNIT_PREMIUM.to_string()),
                is_valid: Some(true),
                invalid_message: None,
                extra: Some(format!("Reset: {}", usage.quota_reset_date)),
            }]),
            error: None,
        });
    }

    // ── Coding Plan 专用路径 ──
    if template_type == TEMPLATE_TYPE_TOKEN_PLAN {
        let (base_url, api_key) =
            resolve_coding_plan_credentials(&app_type, provider, usage_script);

        // 火山方舟用账号 AK/SK 签名查询用量（存于 usage_script，与推理 api_key 分离）；
        // 其他供应商为 None，service 层沿用 api_key。
        let access_key_id = usage_script.and_then(|s| s.access_key_id.clone());
        let secret_access_key = usage_script.and_then(|s| s.secret_access_key.clone());
        // 智谱团队版：显式 provider 标识 + 组织/项目 ID（与个人版智谱 base_url 相同，
        // 靠 coding_plan_provider == "zhipu_team" 在 service 层路由）。
        let coding_plan_provider = usage_script.and_then(|s| s.coding_plan_provider.clone());
        let team_organization_id = usage_script.and_then(|s| s.team_organization_id.clone());
        let team_project_id = usage_script.and_then(|s| s.team_project_id.clone());

        let outcome = crate::proxy::http_client::scope_provider_proxy(
            provider_proxy,
            crate::services::coding_plan::query_coding_plan(
                &base_url,
                &api_key,
                access_key_id.as_deref(),
                secret_access_key.as_deref(),
                coding_plan_provider.as_deref(),
                team_organization_id.as_deref(),
                team_project_id.as_deref(),
            ),
        )
        .await
        .map_err(|e| format!("Failed to query coding plan: {e}"))?;

        // 智谱按量账户没有 Coding Plan：有套餐显示套餐，没有就显示账户余额（#8465），
        // 不再显示「查询失败」让人以为供应商坏了。卡片和托盘都按余额样式显示这条结果。
        let quota = match outcome {
            crate::services::coding_plan::CodingPlanOutcome::Quota(quota) => quota,
            crate::services::coding_plan::CodingPlanOutcome::ZhipuNoPlan(_) => {
                return crate::proxy::http_client::scope_provider_proxy(
                    provider_proxy,
                    crate::services::balance::query_zhipu_balance(&base_url, &api_key),
                )
                .await
                .map_err(|e| format!("Failed to query balance: {e}"));
            }
            // MiniMax 按量 Key 没有套餐，余额要用另填的 Admin Key 查
            crate::services::coding_plan::CodingPlanOutcome::MiniMaxPayg(_) => {
                return crate::proxy::http_client::scope_provider_proxy(
                    provider_proxy,
                    crate::services::balance::query_minimax_balance(
                        &base_url,
                        usage_script.and_then(|s| s.access_token.as_deref()),
                    ),
                )
                .await
                .map_err(|e| format!("Failed to query balance: {e}"));
            }
        };

        // 将 SubscriptionQuota 转换为 UsageResult
        if !quota.success {
            return Ok(crate::provider::UsageResult {
                success: false,
                data: None,
                error: quota.error,
            });
        }

        // ZenMux 的 tier 携带 USD 额度信息，需要编码为 JSON extra
        let has_usd = quota
            .tiers
            .first()
            .map(|t| t.used_value_usd.is_some())
            .unwrap_or(false);
        let plan_label = quota
            .credential_message
            .as_deref()
            .and_then(|msg| msg.split(' ').next())
            .map(|tier| format!("ZenMux·{}", tier.to_uppercase()));
        let mut first_tier = true;

        let data: Vec<crate::provider::UsageData> = quota
            .tiers
            .iter()
            .map(|tier| {
                let total = 100.0;
                let used = tier.utilization;
                let remaining = total - used;
                let extra = if has_usd {
                    let mut extra_json = serde_json::json!({
                        "resetsAt": tier.resets_at,
                    });
                    if let Some(v) = tier.used_value_usd {
                        extra_json["usedValueUsd"] = serde_json::json!(v);
                    }
                    if let Some(v) = tier.max_value_usd {
                        extra_json["maxValueUsd"] = serde_json::json!(v);
                    }
                    if first_tier {
                        if let Some(ref label) = plan_label {
                            extra_json["planLabel"] = serde_json::json!(label);
                        }
                        first_tier = false;
                    }
                    Some(extra_json.to_string())
                } else {
                    tier.resets_at.clone()
                };
                crate::provider::UsageData {
                    pace_window: tier.pace_window,
                    plan_name: Some(tier.name.clone()),
                    remaining: Some(remaining),
                    remaining_kind: None,
                    total: Some(total),
                    used: Some(used),
                    unit: Some("%".to_string()),
                    is_valid: Some(true),
                    invalid_message: None,
                    extra,
                }
            })
            .collect();

        return Ok(crate::provider::UsageResult {
            success: true,
            data: if data.is_empty() { None } else { Some(data) },
            error: None,
        });
    }

    // ── 官方余额查询路径 ──
    if template_type == TEMPLATE_TYPE_BALANCE {
        // 按 app 区分的凭据存储格式提取 Base URL 与 API Key
        let (base_url, api_key) = resolve_native_credentials(&app_type, provider);

        return crate::proxy::http_client::scope_provider_proxy(provider_proxy, async {
            // MiniMax 的余额接口不收推理 Key，用另填的 Admin Key
            if crate::services::balance::is_minimax(&base_url) {
                crate::services::balance::query_minimax_balance(
                    &base_url,
                    usage_script.and_then(|s| s.access_token.as_deref()),
                )
                .await
            } else {
                crate::services::balance::get_balance(&base_url, &api_key).await
            }
        })
        .await
        .map_err(|e| format!("Failed to query balance: {e}"));
    }

    // ── 官方订阅额度查询路径 ──
    if template_type == TEMPLATE_TYPE_OFFICIAL_SUBSCRIPTION {
        if !usage_script.map(|s| s.enabled).unwrap_or(false) {
            return Ok(crate::provider::UsageResult {
                success: false,
                data: None,
                error: Some("Usage query is disabled".to_string()),
            });
        }

        // xAI OAuth 托管供应商的额度属绑定的 SuperGrok 账号，而非所在 app 的
        // CLI 凭据（对 codex/claude 而言 CLI 凭据是 ChatGPT/Claude 订阅，跨了
        // 订阅体系，查出来的数字张冠李戴）。
        // 绑了授权中心账号的 Grok 官方卡同理：额度就是这个号的。
        let xai_account = match provider {
            Some(p) if p.is_xai_oauth() => Some(
                p.meta
                    .as_ref()
                    .and_then(|m| m.managed_account_id_for("xai_oauth")),
            ),
            Some(p) if matches!(app_type, AppType::GrokBuild) => {
                crate::services::provider::grok_direct::bound_account(p).map(Some)
            }
            _ => None,
        };
        let quota = if let Some(account_id) = xai_account {
            crate::commands::xai_oauth::query_xai_oauth_quota_for(xai_state, account_id, false)
                .await?
        } else if matches!(app_type, AppType::GrokBuild) {
            crate::commands::xai_oauth::query_grokbuild_quota_with_managed_fallback(
                Some(xai_state),
                false,
            )
            .await
            .map_err(|e| format!("Failed to query subscription quota: {e}"))?
        } else {
            crate::services::subscription::get_subscription_quota(app_type.as_str())
                .await
                .map_err(|e| format!("Failed to query subscription quota: {e}"))?
        };

        if !quota.success {
            return Ok(crate::provider::UsageResult {
                success: false,
                data: None,
                error: quota.error.or(quota.credential_message),
            });
        }

        let data: Vec<crate::provider::UsageData> = quota
            .tiers
            .iter()
            .map(|tier| crate::provider::UsageData {
                pace_window: tier.pace_window,
                plan_name: Some(tier.name.clone()),
                remaining: Some(100.0 - tier.utilization),
                remaining_kind: None,
                total: Some(100.0),
                used: Some(tier.utilization),
                unit: Some("%".to_string()),
                is_valid: Some(true),
                invalid_message: None,
                extra: tier.resets_at.clone(),
            })
            .collect();

        return Ok(crate::provider::UsageResult {
            success: true,
            data: if data.is_empty() { None } else { Some(data) },
            error: None,
        });
    }

    // ── 通用 JS 脚本路径 ──
    Ok(ProviderService::query_usage(state, app_type, provider_id).await?)
}

#[allow(non_snake_case)]
#[allow(clippy::too_many_arguments)]
#[tauri::command]
pub async fn testUsageScript(
    state: State<'_, AppState>,
    #[allow(non_snake_case)] providerId: String,
    app: String,
    #[allow(non_snake_case)] scriptCode: String,
    timeout: Option<u64>,
    #[allow(non_snake_case)] apiKey: Option<String>,
    #[allow(non_snake_case)] baseUrl: Option<String>,
    #[allow(non_snake_case)] accessToken: Option<String>,
    #[allow(non_snake_case)] userId: Option<String>,
    #[allow(non_snake_case)] templateType: Option<String>,
) -> Result<crate::provider::UsageResult, AppError> {
    let app_type = AppType::from_str(&app)?;
    ProviderService::test_usage_script(
        state.inner(),
        app_type,
        &providerId,
        &scriptCode,
        timeout.unwrap_or(10),
        apiKey.as_deref(),
        baseUrl.as_deref(),
        accessToken.as_deref(),
        userId.as_deref(),
        templateType.as_deref(),
    )
    .await
}

#[tauri::command]
pub fn read_live_provider_settings(app: String) -> Result<serde_json::Value, AppError> {
    let app_type = AppType::from_str(&app)?;
    ProviderService::read_live_settings(app_type)
}

#[tauri::command]
pub async fn test_api_endpoints(
    urls: Vec<String>,
    #[allow(non_snake_case)] timeoutSecs: Option<u64>,
    #[allow(non_snake_case)] proxyUrl: Option<String>,
) -> Result<Vec<EndpointLatency>, AppError> {
    SpeedtestService::test_endpoints(urls, timeoutSecs, proxyUrl.as_deref()).await
}

#[tauri::command]
pub async fn get_custom_endpoints(
    state: State<'_, AppState>,
    app: String,
    #[allow(non_snake_case)] providerId: String,
) -> Result<Vec<crate::settings::CustomEndpoint>, String> {
    let app_type = AppType::from_str(&app)?;
    run_db_task(&state, move |state| {
        ProviderService::get_custom_endpoints(state, app_type, &providerId)
    })
    .await
}

#[tauri::command]
pub async fn add_custom_endpoint(
    state: State<'_, AppState>,
    app: String,
    #[allow(non_snake_case)] providerId: String,
    url: String,
) -> Result<(), String> {
    let app_type = AppType::from_str(&app)?;
    run_db_task(&state, move |state| {
        ProviderService::add_custom_endpoint(state, app_type, &providerId, url)
    })
    .await
}

#[tauri::command]
pub async fn remove_custom_endpoint(
    state: State<'_, AppState>,
    app: String,
    #[allow(non_snake_case)] providerId: String,
    url: String,
) -> Result<(), String> {
    let app_type = AppType::from_str(&app)?;
    run_db_task(&state, move |state| {
        ProviderService::remove_custom_endpoint(state, app_type, &providerId, url)
    })
    .await
}

/// 排序就是故障转移队列的优先级，托盘按它列队列：改完重建托盘。聚合名单也跟着重排，
/// 客户端看到的聚合模型顺序才和界面一致。
///
/// 整段串行：异步命令不再在主线程排队，两次拖动的逐行写入会交错成哪次都不是的顺序。
/// 聚合名单发布失败时报错（排序已经存下），再拖一次就会重试发布。
#[tauri::command]
pub async fn update_providers_sort_order(
    app_handle: tauri::AppHandle,
    state: State<'_, AppState>,
    app: String,
    updates: Vec<ProviderSortUpdate>,
) -> Result<bool, String> {
    static SORT_ORDER_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let app_type = AppType::from_str(&app)?;
    let _serial = SORT_ORDER_LOCK.lock().await;
    let changed = ProviderService::update_sort_order(state.inner(), app_type.clone(), updates)?;
    let synced = crate::mode::controller::sync_stack_order(state.inner(), &app_type).await;
    crate::tray::refresh_tray_menu(&app_handle);
    synced.map_err(|error| {
        format!("排序已保存，但聚合模型顺序没能更新: {error} (Sort order saved, but the aggregated model order could not be updated)")
    })?;
    Ok(changed)
}

use crate::provider::UniversalProvider;
use std::collections::HashMap;
use tauri::AppHandle;

#[derive(Clone, serde::Serialize)]
pub struct UniversalProviderSyncedEvent {
    pub action: String,
    pub id: String,
}

fn emit_universal_provider_synced(app: &AppHandle, action: &str, id: &str) {
    let _ = app.emit(
        "universal-provider-synced",
        UniversalProviderSyncedEvent {
            action: action.to_string(),
            id: id.to_string(),
        },
    );
}

#[tauri::command]
pub async fn get_universal_providers(
    state: State<'_, AppState>,
) -> Result<HashMap<String, UniversalProvider>, String> {
    run_db_task(&state, ProviderService::list_universal).await
}

/// 保存 / 删除是读整份映射再写回，同步按映射重写子供应商：主线程不再替它们排队，
/// 连点「复制」会读到同一份旧映射、后写者覆盖前者，同步与删除交错会留下孤儿子供应商。
pub(super) static UNIVERSAL_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

pub(super) async fn universal_mutation<T, E, F>(
    state: &State<'_, AppState>,
    task: F,
) -> Result<T, String>
where
    T: Send + 'static,
    E: Into<String> + Send + 'static,
    F: FnOnce(&AppState) -> Result<T, E> + Send + 'static,
{
    let _serial = UNIVERSAL_LOCK.lock().await;
    run_db_task(state, task).await
}

#[tauri::command]
pub async fn upsert_universal_provider(
    app: AppHandle,
    state: State<'_, AppState>,
    provider: UniversalProvider,
) -> Result<bool, String> {
    let id = provider.id.clone();
    let result = universal_mutation(&state, move |state| {
        ProviderService::upsert_universal(state, provider)
    })
    .await?;

    emit_universal_provider_synced(&app, "upsert", &id);

    Ok(result)
}

#[tauri::command]
pub async fn delete_universal_provider(
    app: AppHandle,
    state: State<'_, AppState>,
    id: String,
) -> Result<bool, String> {
    let target = id.clone();
    let result = universal_mutation(&state, move |state| {
        ProviderService::delete_universal(state, &target)
    })
    .await?;

    emit_universal_provider_synced(&app, "delete", &id);

    Ok(result)
}

#[tauri::command]
pub async fn sync_universal_provider(
    app: AppHandle,
    state: State<'_, AppState>,
    id: String,
) -> Result<bool, String> {
    let target = id.clone();
    let result = universal_mutation(&state, move |state| {
        ProviderService::sync_universal_to_apps(state, &target)
    })
    .await?;

    emit_universal_provider_synced(&app, "sync", &id);

    Ok(result)
}

#[tauri::command]
pub async fn import_opencode_providers_from_live(
    state: State<'_, AppState>,
) -> Result<usize, String> {
    run_db_task(&state, |state| {
        crate::services::provider::import_opencode_providers_from_live(state)
    })
    .await
}

#[tauri::command]
pub fn get_opencode_live_provider_ids() -> Result<Vec<String>, AppError> {
    crate::opencode_config::get_providers().map(|providers| providers.keys().cloned().collect())
}

/// OpenCode 顶层 `model`（`<provider>/<model>`）
#[tauri::command]
pub fn get_opencode_default_model() -> Result<Option<String>, AppError> {
    crate::opencode_config::get_default_model()
}

#[tauri::command]
pub fn set_opencode_default_model(model: String) -> Result<(), AppError> {
    crate::opencode_config::set_default_model(&model)
}

// ============================================================================
// OpenClaw 专属命令 → 已迁移至 commands/openclaw.rs
// ============================================================================

#[cfg(test)]
mod import_claude_desktop_tests {
    use super::suggested_claude_desktop_routes;
    use crate::provider::{Provider, ProviderMeta};
    use crate::AppType;
    use serde_json::json;

    fn make_provider(env: serde_json::Value, provider_type: Option<&str>) -> Provider {
        let mut p = Provider::with_id(
            "test-claude".to_string(),
            "Test".to_string(),
            json!({ "env": env }),
            None,
        );
        if let Some(pt) = provider_type {
            p.meta = Some(ProviderMeta {
                provider_type: Some(pt.to_string()),
                ..ProviderMeta::default()
            });
        }
        p
    }

    #[test]
    #[serial_test::serial]
    fn reimport_replaces_matching_rows_only_after_opt_in() {
        let db = std::sync::Arc::new(crate::Database::memory().unwrap());
        let state = crate::AppState::new(db.clone());
        let source = make_provider(
            json!({
                "ANTHROPIC_AUTH_TOKEN": "new-token",
                "ANTHROPIC_BASE_URL": "https://example.com"
            }),
            None,
        );
        let mut old = source.clone();
        old.name = "Desktop local edit".into();
        db.save_provider(&AppType::Claude, &source).unwrap();
        db.save_provider(&AppType::ClaudeDesktop, &old).unwrap();
        let mut desktop_only = old.clone();
        desktop_only.id = "desktop-only".into();
        db.save_provider(&AppType::ClaudeDesktop, &desktop_only)
            .unwrap();

        assert_eq!(
            super::import_claude_desktop_providers(&state, false).unwrap(),
            0
        );
        assert_eq!(
            db.get_provider_by_id(&source.id, &AppType::ClaudeDesktop)
                .unwrap()
                .unwrap()
                .name,
            "Desktop local edit"
        );
        assert_eq!(
            super::import_claude_desktop_providers(&state, true).unwrap(),
            1
        );
        assert_eq!(
            db.get_provider_by_id(&source.id, &AppType::ClaudeDesktop)
                .unwrap()
                .unwrap()
                .name,
            source.name
        );
        assert_eq!(
            db.get_provider_by_id("desktop-only", &AppType::ClaudeDesktop)
                .unwrap()
                .unwrap()
                .name,
            desktop_only.name
        );
    }

    #[test]
    fn route_resolution_handles_1m_suffix_labels_and_provider_defaults() {
        // [1M] suffix is stripped, claude-* prefix isn't duplicated, label_override is omitted for claude-*
        let claude = make_provider(
            json!({ "ANTHROPIC_DEFAULT_SONNET_MODEL": "claude-sonnet-4-5-20250929[1M]" }),
            None,
        );
        let routes = suggested_claude_desktop_routes(&claude).unwrap();
        assert!(!routes.contains_key("claude-claude-sonnet-4-5-20250929"));
        let r = routes.get("claude-sonnet-5").unwrap();
        assert_eq!(r.model, "claude-sonnet-4-5-20250929");
        assert_eq!(r.label_override, None);
        assert_eq!(r.supports_1m, Some(true));

        // Explicit model name overrides label; default provider_type defaults supports_1m to true
        let named = make_provider(
            json!({
                "ANTHROPIC_DEFAULT_SONNET_MODEL": "kimi-k2",
                "ANTHROPIC_DEFAULT_SONNET_MODEL_NAME": "Kimi K2",
            }),
            None,
        );
        let r = &suggested_claude_desktop_routes(&named).unwrap()["claude-sonnet-5"];
        assert_eq!(r.model, "kimi-k2");
        assert_eq!(r.label_override.as_deref(), Some("Kimi K2"));
        assert_eq!(r.supports_1m, Some(true));

        // github_copilot defaults supports_1m=false unless overridden by [1M] suffix
        let copilot = make_provider(
            json!({ "ANTHROPIC_DEFAULT_SONNET_MODEL": "gpt-5-codex" }),
            Some("github_copilot"),
        );
        assert_eq!(
            suggested_claude_desktop_routes(&copilot).unwrap()["claude-sonnet-5"].supports_1m,
            Some(false)
        );
        let copilot_1m = make_provider(
            json!({ "ANTHROPIC_DEFAULT_SONNET_MODEL": "gpt-5-codex[1M]" }),
            Some("github_copilot"),
        );
        let r = &suggested_claude_desktop_routes(&copilot_1m).unwrap()["claude-sonnet-5"];
        assert_eq!(r.model, "gpt-5-codex");
        assert_eq!(r.supports_1m, Some(true));
    }

    #[test]
    fn route_aggregation_merges_shared_upstream_and_falls_back_to_anthropic_model() {
        // Shared upstream across aliases merges into one route with OR-aggregated supports_1m
        let merged = make_provider(
            json!({
                "ANTHROPIC_DEFAULT_SONNET_MODEL": "MiniMax-M2[1M]",
                "ANTHROPIC_DEFAULT_OPUS_MODEL": "MiniMax-M2",
                "ANTHROPIC_DEFAULT_HAIKU_MODEL": "MiniMax-M2",
            }),
            Some("github_copilot"),
        );
        let routes = suggested_claude_desktop_routes(&merged).unwrap();
        assert_eq!(routes.len(), 1);
        let r = &routes["claude-sonnet-5"];
        assert_eq!(r.model, "MiniMax-M2");
        assert_eq!(r.supports_1m, Some(true));

        // Distinct upstreams produce separate routes
        let separate = make_provider(
            json!({
                "ANTHROPIC_DEFAULT_SONNET_MODEL": "GLM-4.6",
                "ANTHROPIC_DEFAULT_OPUS_MODEL": "GLM-4-Air",
                "ANTHROPIC_DEFAULT_HAIKU_MODEL": "GLM-4-Flash",
            }),
            None,
        );
        let routes = suggested_claude_desktop_routes(&separate).unwrap();
        assert_eq!(routes.len(), 3);
        assert_eq!(routes["claude-sonnet-5"].model, "GLM-4.6");
        assert_eq!(routes["claude-opus-5"].model, "GLM-4-Air");
        assert_eq!(routes["claude-haiku-4-5"].model, "GLM-4-Flash");

        // ANTHROPIC_MODEL fallback triggers when all tier defaults are absent
        let fallback = make_provider(json!({ "ANTHROPIC_MODEL": "kimi-k2" }), None);
        let routes = suggested_claude_desktop_routes(&fallback).unwrap();
        assert_eq!(routes.len(), 1);
        assert_eq!(routes["claude-sonnet-5"].model, "kimi-k2");
        assert_eq!(
            routes["claude-sonnet-5"].label_override.as_deref(),
            Some("kimi-k2")
        );
    }
}

#[cfg(test)]
mod native_query_credentials_tests {
    use super::{resolve_coding_plan_credentials, resolve_native_credentials};
    use crate::app_config::AppType;
    use crate::provider::{Provider, UsageScript};
    use serde_json::json;

    fn usage_script(
        coding_plan_provider: Option<&str>,
        base_url: Option<&str>,
        api_key: Option<&str>,
    ) -> UsageScript {
        UsageScript {
            enabled: true,
            language: "javascript".to_string(),
            code: String::new(),
            timeout: Some(10),
            api_key: api_key.map(str::to_string),
            base_url: base_url.map(str::to_string),
            access_token: None,
            user_id: None,
            template_type: Some("token_plan".to_string()),
            auto_query_interval: None,
            coding_plan_provider: coding_plan_provider.map(str::to_string),
            access_key_id: None,
            secret_access_key: None,
            team_organization_id: None,
            team_project_id: None,
        }
    }

    #[test]
    fn resolve_native_credentials_reads_codex_or_empty_when_missing() {
        let provider = Provider::with_id(
            "test".to_string(),
            "Test".to_string(),
            json!({
                "auth": { "OPENAI_API_KEY": "sk-codex" },
                "config": "model_provider = \"deepseek\"\n\
                           [model_providers.deepseek]\n\
                           base_url = \"https://api.deepseek.com\"\n",
            }),
            None,
        );
        assert_eq!(
            resolve_native_credentials(&AppType::Codex, Some(&provider)),
            (
                "https://api.deepseek.com".to_string(),
                "sk-codex".to_string()
            )
        );
        assert_eq!(
            resolve_native_credentials(&AppType::Codex, None),
            (String::new(), String::new())
        );
    }

    #[test]
    fn resolve_coding_plan_credentials_prefers_script_and_falls_back_to_provider() {
        let provider = Provider::with_id(
            "test".to_string(),
            "Test".to_string(),
            json!({
                "env": {
                    "ANTHROPIC_BASE_URL": "https://provider.zenmux.example/v1",
                    "ANTHROPIC_AUTH_TOKEN": "sk-provider"
                }
            }),
            None,
        );
        let with_script_key = usage_script(
            Some("zenmux"),
            Some("https://script.zenmux.example/api/usage/"),
            Some("sk-script"),
        );
        assert_eq!(
            resolve_coding_plan_credentials(
                &AppType::Claude,
                Some(&provider),
                Some(&with_script_key)
            ),
            (
                "https://script.zenmux.example/api/usage".to_string(),
                "sk-script".to_string()
            )
        );

        let without_script_key =
            usage_script(Some("zenmux"), Some("https://script.zenmux.example"), None);
        assert_eq!(
            resolve_coding_plan_credentials(
                &AppType::Claude,
                Some(&provider),
                Some(&without_script_key)
            ),
            (
                "https://provider.zenmux.example/v1".to_string(),
                "sk-provider".to_string()
            )
        );
    }
}

#[cfg(test)]
mod delete_official_account_tests {
    use super::*;
    use crate::commands::official_cards_sync::sync_official_cards_and_emit;
    use crate::database::Database;
    use crate::provider::{AuthBinding, AuthBindingSource, Provider, ProviderMeta};
    use crate::services::provider::official_account_cards::{
        official_account_card_id, sync_app_cards, OfficialAccountEntry,
    };
    use crate::test_support::{EnvVars, TempUserHome};
    use serial_test::serial;
    use std::sync::Arc;

    #[test]
    #[serial]
    fn delete_provider_rejects_auto_and_user_created_bound_account_cards() {
        let home = TempUserHome::new();
        let _env = EnvVars::new().set("CC_SWITCH_TEST_HOME", home.path());
        let db = Arc::new(Database::memory().unwrap());
        let app_state = AppState::new(db.clone());

        let accounts = vec![
            OfficialAccountEntry {
                id: "acc-1".into(),
                login: "alice@example.com".into(),
            },
            OfficialAccountEntry {
                id: "acc-2".into(),
                login: "bob@example.com".into(),
            },
        ];
        sync_app_cards(&db, &AppType::Claude, &accounts).unwrap();

        let card_1 = official_account_card_id(&AppType::Claude, "acc-1");
        let card_2 = official_account_card_id(&AppType::Claude, "acc-2");

        let mut shared_card = Provider::with_id(
            "custom-shared-acc2".into(),
            "Shared Bob".into(),
            serde_json::json!({ "env": {} }),
            None,
        );
        shared_card.category = Some("official".into());
        shared_card.meta = Some(ProviderMeta {
            auth_binding: Some(AuthBinding {
                source: AuthBindingSource::ManagedAccount,
                auth_provider: Some("claude_official".into()),
                account_id: Some("acc-2".into()),
            }),
            ..Default::default()
        });
        db.save_provider(&AppType::Claude, &shared_card).unwrap();

        let app = tauri::test::mock_builder()
            .manage(app_state)
            .build(tauri::test::mock_context(tauri::test::noop_assets()))
            .unwrap();

        for id in [&card_1, &card_2, &shared_card.id] {
            let error = tauri::async_runtime::block_on(super::delete_provider(
                app.handle().clone(),
                app.state(),
                "claude".into(),
                id.clone(),
            ))
            .unwrap_err();
            assert!(error.contains("授权中心"));
            assert!(db
                .get_provider_by_id(id, &AppType::Claude)
                .unwrap()
                .is_some());
        }
        let state_ref = app.state::<AppState>();
        tauri::async_runtime::block_on(sync_official_cards_and_emit(
            app.handle(),
            state_ref.inner(),
            &AppType::Claude,
            None,
            false,
        ));
        assert_eq!(db.get_all_providers(&AppType::Claude).unwrap().len(), 3);
    }

    #[test]
    #[serial]
    fn get_providers_hides_unavailable_accounts_and_service_rejects_rebinding() {
        let home = TempUserHome::new();
        let _env = EnvVars::new().set("CC_SWITCH_TEST_HOME", home.path());
        let db = Arc::new(Database::memory().unwrap());
        let app_state = AppState::new(db.clone());

        let mut unbound_official = Provider::with_id(
            "claude-official".into(),
            "Claude Official".into(),
            serde_json::json!({ "env": {} }),
            None,
        );
        unbound_official.category = Some("official".into());
        db.save_provider(&AppType::Claude, &unbound_official)
            .unwrap();

        let accounts = vec![OfficialAccountEntry {
            id: "acc-1".into(),
            login: "alice@example.com".into(),
        }];
        sync_app_cards(&db, &AppType::Claude, &accounts).unwrap();

        let app = tauri::test::mock_builder()
            .manage(app_state)
            .build(tauri::test::mock_context(tauri::test::noop_assets()))
            .unwrap();

        // No local account manager: hide bound cards, retain native-login cards and stored rows.
        let listed = tauri::async_runtime::block_on(super::get_providers(
            app.handle().clone(),
            app.state(),
            "claude".into(),
        ))
        .unwrap();
        let card_1_id = official_account_card_id(&AppType::Claude, "acc-1");
        assert!(!listed.contains_key(&card_1_id));
        assert!(listed.contains_key(&unbound_official.id));
        let mut card_1 = db
            .get_provider_by_id(&card_1_id, &AppType::Claude)
            .unwrap()
            .unwrap();

        // Editing name/notes with the same account binding succeeds.
        card_1.name = "Work Claude".into();
        tauri::async_runtime::block_on(super::update_provider(
            app.handle().clone(),
            "claude".into(),
            card_1.clone(),
            None,
            None,
        ))
        .unwrap();

        let switched_meta = |account: &str| {
            Some(ProviderMeta {
                auth_binding: Some(AuthBinding {
                    source: AuthBindingSource::ManagedAccount,
                    auth_provider: Some("claude_official".into()),
                    account_id: Some(account.into()),
                }),
                ..Default::default()
            })
        };

        // Switching the card's bound account is rejected by ProviderService::update directly too.
        let mut switched = card_1.clone();
        switched.meta = switched_meta("acc-2");
        let err = ProviderService::update(
            app.state::<AppState>().inner(),
            AppType::Claude,
            None,
            switched.clone(),
        )
        .unwrap_err()
        .to_string();
        assert!(err.contains("不支持切换账号"));

        let err = tauri::async_runtime::block_on(super::update_provider(
            app.handle().clone(),
            "claude".into(),
            switched,
            None,
            None,
        ))
        .unwrap_err();
        assert!(err.contains("不支持切换账号"));

        // An unbound official card left from before the upgrade may be bound once...
        let mut bind_unbound = unbound_official.clone();
        bind_unbound.meta = switched_meta("acc-1");
        tauri::async_runtime::block_on(super::update_provider(
            app.handle().clone(),
            "claude".into(),
            bind_unbound.clone(),
            None,
            None,
        ))
        .unwrap();

        // ...after which it can neither be moved to another account nor unbound.
        let mut rebind = bind_unbound.clone();
        rebind.meta = switched_meta("acc-2");
        let err = tauri::async_runtime::block_on(super::update_provider(
            app.handle().clone(),
            "claude".into(),
            rebind,
            None,
            None,
        ))
        .unwrap_err();
        assert!(err.contains("不支持切换账号"));
        let mut unbind = bind_unbound;
        unbind.meta = None;
        let err = tauri::async_runtime::block_on(super::update_provider(
            app.handle().clone(),
            "claude".into(),
            unbind,
            None,
            None,
        ))
        .unwrap_err();
        assert!(err.contains("不支持切换账号"));
    }
}
