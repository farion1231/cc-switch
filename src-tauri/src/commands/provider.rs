use indexmap::IndexMap;
use tauri::{Emitter, Manager, State};

use super::run_db_task;
use crate::app_config::AppType;
use crate::commands::agy_account::AgyAccountState;
use crate::commands::xai_oauth::XaiOAuthState;
use crate::error::AppError;
use crate::provider::{usage_template, ClaudeDesktopMode, Provider, ProviderMeta};
use crate::provider_identity::{self, CardIdentity};
use crate::provider_kind::ProviderKind;
use crate::services::provider::{agy_direct, EditorSave, EditorView};
use crate::services::quota::{self, QuotaFetchError, QuotaRuntime, QuotaSource};
use crate::services::{
    EndpointLatency, ProviderService, ProviderSortUpdate, SpeedtestService, SwitchResult,
};
use crate::store::AppState;
use std::str::FromStr;

#[tauri::command]
pub async fn get_providers(
    state: State<'_, AppState>,
    app: String,
) -> Result<IndexMap<String, Provider>, String> {
    let app_type = AppType::from_str(&app)?;
    // 启动会话同步也使用同一个数据库连接，等待它的锁不能占住 UI 线程。
    let state = state.inner().clone();
    Ok(
        tauri::async_runtime::spawn_blocking(move || ProviderService::list(&state, app_type))
            .await
            .map_err(|e| format!("读取供应商列表任务失败: {e}"))??,
    )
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
) -> Result<bool, String> {
    let app_type = AppType::from_str(&app)?;
    let add_to_live = addToLive.unwrap_or(true);
    tauri::async_runtime::spawn_blocking(move || {
        let state = app_handle
            .try_state::<AppState>()
            .ok_or_else(|| "应用状态不可用".to_string())?;
        if app_type == AppType::Agy && add_to_live {
            return agy_direct::save_from_editor(
                state.inner(),
                &app_handle.state::<AgyAccountState>().0,
                provider,
                editorSave,
            )
            .map_err(|e| e.to_string());
        }
        ProviderService::add_from_editor(state.inner(), app_type, provider, add_to_live, editorSave)
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| format!("供应商添加任务执行失败: {e}"))?
}

/// 供应商改过或删了之后：这个应用下已经没有卡指向的额度快照立即清掉（关了用量查询、
/// 换了来源、卡被删），不等托盘下次重建。
pub(super) fn forget_unused_quota(state: &AppState, app_type: &AppType) {
    // 只读数据库里的行（不合并原生配置、不碰文件）；读不到就不清，留给下一次改动
    let Ok(providers) = state.db.get_all_providers(app_type) else {
        return;
    };
    quota::forget_unused(
        &state.quota_store,
        app_type,
        providers.values(),
        &QuotaRuntime::load(),
    );
}

/// 通用供应商的子供应商落在这几个应用下：删除、同步之后各清一遍。
const UNIVERSAL_CHILD_APPS: [AppType; 3] = [AppType::Claude, AppType::Codex, AppType::Gemini];

/// 一次供应商写入的结果原样往下传；写成了就清掉 `apps` 下已经没有卡指向的额度快照。
pub(super) fn forgetting_unused_quota<T, E>(
    state: &AppState,
    apps: &[AppType],
    written: Result<T, E>,
) -> Result<T, E> {
    if written.is_ok() {
        for app_type in apps {
            forget_unused_quota(state, app_type);
        }
    }
    written
}

#[tauri::command]
pub async fn update_provider(
    app_handle: tauri::AppHandle,
    app: String,
    provider: Provider,
    #[allow(non_snake_case)] originalId: Option<String>,
    #[allow(non_snake_case)] editorSave: Option<EditorSave>,
) -> Result<bool, String> {
    let app_type = AppType::from_str(&app)?;
    tauri::async_runtime::spawn_blocking(move || {
        let state = app_handle
            .try_state::<AppState>()
            .ok_or_else(|| "应用状态不可用".to_string())?;
        let updated = if app_type == AppType::Agy
            && originalId.as_ref().is_none_or(|id| id == &provider.id)
        {
            agy_direct::save_from_editor(
                state.inner(),
                &app_handle.state::<AgyAccountState>().0,
                provider,
                editorSave,
            )
        } else {
            ProviderService::update_from_editor(
                state.inner(),
                app_type.clone(),
                originalId.as_deref(),
                provider,
                editorSave,
            )
        };
        if updated.is_ok() {
            forget_unused_quota(state.inner(), &app_type);
        }
        updated.map_err(|e| e.to_string())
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
pub async fn delete_provider(
    state: State<'_, AppState>,
    app: String,
    id: String,
) -> Result<bool, String> {
    let app_type = AppType::from_str(&app)?;
    let state = state.inner().clone();
    Ok(tauri::async_runtime::spawn_blocking(move || {
        ProviderService::delete(&state, app_type.clone(), &id)?;
        forget_unused_quota(&state, &app_type);
        Ok::<_, AppError>(true)
    })
    .await
    .map_err(|e| format!("供应商删除任务失败: {e}"))??)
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
        let removed = ProviderService::remove_from_live_config(&state, app_type.clone(), &id);
        forgetting_unused_quota(&state, &[app_type], removed).map(|_| true)
    })
    .await
    .map_err(|e| format!("供应商从应用移除任务失败: {e}"))??)
}

fn switch_provider_internal(
    state: &AppState,
    app_type: AppType,
    id: &str,
) -> Result<SwitchResult, AppError> {
    // Codex：切换前后各看一次新会话落在哪组，跨组时提示（新版 Codex 会锁住另一组）。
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

#[cfg_attr(not(feature = "test-hooks"), doc(hidden))]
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
        switch_provider_internal(state.inner(), app_type, &id).map_err(|e| e.to_string())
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

#[cfg_attr(not(feature = "test-hooks"), doc(hidden))]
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
) -> Result<usize, String> {
    run_db_task(&state, import_claude_desktop_providers_from_claude_blocking).await
}

fn import_claude_desktop_providers_from_claude_blocking(state: &AppState) -> Result<usize, String> {
    // 读不出来的 Claude 供应商没法转换，跳过；它在 Claude 那边原样保留。
    let claude_providers = state
        .db
        .get_provider_rows(&AppType::Claude)?
        .into_readable("从 Claude 导入 Claude Desktop 供应商");
    let existing_ids = state.db.get_provider_ids(&AppType::ClaudeDesktop)?;

    let mut imported = 0usize;
    for provider in claude_providers.values() {
        if existing_ids.contains(&provider.id) {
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

        state
            .db
            .save_provider(&AppType::ClaudeDesktop, &desktop_provider)?;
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

/// 供应商列表里的一张卡：卡片本身，连同后端对它的判断。
#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderCard {
    pub provider: Provider,
    /// 这张卡是谁的：是不是官方卡、用哪个账号、按哪种卡画、用量配置入口和默认开关
    pub identity: CardIdentity,
    /// 额度来源；`null` 表示这张卡不查额度
    pub quota_source: Option<QuotaSource>,
    /// 用量配置弹窗的「测试」查的来源：把额度查询打开后这张卡会查的那份；「测试」拿表单
    /// 里的值试查的卡为 `null`
    pub quota_test_source: Option<QuotaSource>,
}

impl ProviderCard {
    fn of(app: &AppType, provider: &Provider, runtime: &QuotaRuntime) -> Self {
        let identity = provider_identity::identify(app, provider, runtime);
        Self {
            quota_source: quota::resolve_identified(app, provider, &identity, runtime),
            quota_test_source: quota::resolve_as_enabled(app, provider, runtime),
            identity,
            provider: provider.clone(),
        }
    }
}

/// 这个应用下的供应商列表，每张卡带着它的身份和额度来源。卡片的副标题、用量配置入口、
/// 额度区都按这份结果画，不再读卡上的字段自己判断；身份和来源出自同一次解析，和托盘用
/// 的是同一个 `provider_identity::identify` / `quota::resolve`。
#[tauri::command]
pub async fn get_provider_cards(
    state: State<'_, AppState>,
    app: String,
) -> Result<IndexMap<String, ProviderCard>, String> {
    let app_type = AppType::from_str(&app)?;
    let state = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        // 和 `get_providers` 读同一份列表：Kimi 等应用的卡片是和原生配置合并出来的
        let providers =
            ProviderService::list(&state, app_type.clone()).map_err(|e| e.to_string())?;
        let runtime = QuotaRuntime::load();
        Ok(providers
            .iter()
            .map(|(id, provider)| (id.clone(), ProviderCard::of(&app_type, provider, &runtime)))
            .collect())
    })
    .await
    .map_err(|e| format!("读取供应商列表任务失败: {e}"))?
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

/// 按这张卡存的用量配置查一次（Coding Plan、官方余额、官方订阅、自定义脚本）。Copilot 的
/// 额度不经这里：它按 GitHub 账号查（`quota::refresh` 的账号键）。
/// 只取数，不写仓库、不发事件：那些由统一刷新入口做。
///
/// `source` 是这张卡解析好的额度来源（刷新请求带过来的）：官方模板查哪个账号以它为准，
/// 这里不再按卡上的绑定另判一次。
pub(crate) async fn query_usage_by_script(
    app_handle: &tauri::AppHandle,
    app_type: &AppType,
    provider_id: &str,
    source: Option<&QuotaSource>,
) -> Result<crate::provider::UsageResult, QuotaFetchError> {
    let state = app_handle.state::<AppState>();
    let xai_state = app_handle.state::<XaiOAuthState>();
    // 从数据库读取供应商信息，检查特殊模板类型
    let providers = state
        .db
        .get_provider_rows(app_type)
        .map_err(|e| QuotaFetchError::config(format!("Failed to get providers: {e}")))?;
    let provider = providers
        .get(provider_id)
        .map_err(|e| QuotaFetchError::config(format!("Failed to get providers: {e}")))?;
    query_usage_for(&state, &xai_state, app_type, provider_id, provider, source).await
}

/// 订阅额度换成脚本结果的形状：每档一条，百分比。
fn subscription_as_usage(
    quota: crate::services::subscription::SubscriptionQuota,
) -> crate::provider::UsageResult {
    if !quota.success {
        return crate::provider::UsageResult {
            failure_kind: crate::services::quota::classify(&quota.clone().into()),
            success: false,
            data: None,
            error: quota.error.or(quota.credential_message),
        };
    }

    let data: Vec<crate::provider::UsageData> = quota
        .tiers
        .iter()
        .map(|tier| crate::provider::UsageData {
            plan_name: Some(tier.name.clone()),
            remaining: Some(100.0 - tier.utilization),
            total: Some(100.0),
            used: Some(tier.utilization),
            unit: Some("%".to_string()),
            is_valid: Some(true),
            invalid_message: None,
            extra: tier.resets_at.clone(),
        })
        .collect();

    crate::provider::UsageResult {
        failure_kind: None,
        success: true,
        data: if data.is_empty() { None } else { Some(data) },
        error: None,
    }
}

/// Coding Plan 的额度换成脚本结果的形状（卡片按供应商存的就是它）：每档一条，百分比。
pub(crate) fn coding_plan_as_usage(
    quota: crate::services::subscription::SubscriptionQuota,
) -> crate::provider::UsageResult {
    if !quota.success {
        return crate::provider::UsageResult {
            failure_kind: crate::services::quota::classify(&quota.clone().into()),
            success: false,
            data: None,
            error: quota.error,
        };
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
                plan_name: Some(tier.name.clone()),
                remaining: Some(remaining),
                total: Some(total),
                used: Some(used),
                unit: Some("%".to_string()),
                is_valid: Some(true),
                invalid_message: None,
                extra,
            }
        })
        .collect();

    crate::provider::UsageResult {
        failure_kind: None,
        success: true,
        data: if data.is_empty() { None } else { Some(data) },
        error: None,
    }
}

async fn query_usage_for(
    state: &AppState,
    xai_state: &XaiOAuthState,
    app_type: &AppType,
    provider_id: &str,
    provider: Option<&Provider>,
    source: Option<&QuotaSource>,
) -> Result<crate::provider::UsageResult, QuotaFetchError> {
    let usage_script = provider
        .and_then(|p| p.meta.as_ref())
        .and_then(|m| m.usage_script.as_ref());
    let template_type = usage_script
        .and_then(|s| s.template_type.as_deref())
        .unwrap_or("");

    // ── GitHub Copilot ──
    // Copilot 的额度是 GitHub 账号的，按账号键查、按账号键存；来源解析不会把这种卡解析到
    // 按供应商存的键上，界面和托盘也不替它走这条路径。真走到这里也不取数：脚本路径的结果
    // 是按供应商存的脚本形状，Copilot 的用量不能落在那里
    if provider.is_some_and(|p| provider_identity::copilot_evidence(app_type, p).is_some()) {
        return Err(QuotaFetchError::config(format!(
            "Provider {provider_id} reports its Copilot quota through its GitHub account, not the usage script"
        )));
    }

    // ── Coding Plan 专用路径 ──
    if template_type == usage_template::TOKEN_PLAN {
        let (base_url, api_key) = resolve_coding_plan_credentials(app_type, provider, usage_script);

        // 火山方舟用账号 AK/SK 签名查询用量（存于 usage_script，与推理 api_key 分离）；
        // 其他供应商为 None，service 层沿用 api_key。
        let access_key_id = usage_script.and_then(|s| s.access_key_id.clone());
        let secret_access_key = usage_script.and_then(|s| s.secret_access_key.clone());
        // 智谱团队版：显式 provider 标识 + 组织/项目 ID（与个人版智谱 base_url 相同，
        // 靠 coding_plan_provider == "zhipu_team" 在 service 层路由）。
        let coding_plan_provider = usage_script.and_then(|s| s.coding_plan_provider.clone());
        let team_organization_id = usage_script.and_then(|s| s.team_organization_id.clone());
        let team_project_id = usage_script.and_then(|s| s.team_project_id.clone());

        let outcome = crate::services::coding_plan::query_coding_plan(
            &base_url,
            &api_key,
            access_key_id.as_deref(),
            secret_access_key.as_deref(),
            coding_plan_provider.as_deref(),
            team_organization_id.as_deref(),
            team_project_id.as_deref(),
        )
        .await
        .map_err(|e| QuotaFetchError::transient(format!("Failed to query coding plan: {e}")))?;

        // 智谱按量账户没有 Coding Plan：有套餐显示套餐，没有就显示账户余额（#8465），
        // 不再显示「查询失败」让人以为供应商坏了。卡片和托盘都按余额样式显示这条结果。
        let quota = match outcome {
            crate::services::coding_plan::CodingPlanOutcome::Quota(quota) => quota,
            crate::services::coding_plan::CodingPlanOutcome::ZhipuNoPlan(_) => {
                return crate::services::balance::query_zhipu_balance(&base_url, &api_key)
                    .await
                    .map_err(|e| {
                        QuotaFetchError::transient(format!("Failed to query balance: {e}"))
                    });
            }
        };

        return Ok(coding_plan_as_usage(quota));
    }

    // ── 官方余额查询路径 ──
    if template_type == usage_template::BALANCE {
        // 按 app 区分的凭据存储格式提取 Base URL 与 API Key
        let (base_url, api_key) = resolve_native_credentials(app_type, provider);

        return crate::services::balance::get_balance(&base_url, &api_key)
            .await
            .map_err(|e| QuotaFetchError::transient(format!("Failed to query balance: {e}")));
    }

    // ── 官方订阅额度查询路径 ──
    if template_type == usage_template::OFFICIAL_SUBSCRIPTION {
        if !usage_script.map(|s| s.enabled).unwrap_or(false) {
            return Ok(crate::provider::UsageResult {
                failure_kind: None,
                success: false,
                data: None,
                error: Some("Usage query is disabled".to_string()),
            });
        }

        // xAI OAuth 托管供应商、绑了授权中心账号的 Grok 官方卡：额度属于授权中心的 xAI
        // 账号，而非所在 app 的 CLI 凭据（对 codex/claude 而言 CLI 凭据是 ChatGPT/Claude
        // 订阅，跨了订阅体系，查出来的数字张冠李戴）。是不是这种卡、是哪个号都读来源解析
        // 的结果；能定出账号时这张卡按账号键取数、不到这里，到这里的是授权中心里还定不出
        // 账号的回退：不指定账号（没有默认账号时结果是「没有凭据」）。
        let quota = if source.is_some_and(QuotaSource::belongs_to_xai_account) {
            let account_id = source
                .and_then(QuotaSource::xai_account)
                .map(str::to_string);
            crate::commands::xai_oauth::query_xai_oauth_quota_for(xai_state, account_id, false)
                .await?
        } else if matches!(app_type, AppType::GrokBuild) {
            crate::commands::xai_oauth::query_grokbuild_quota_with_managed_fallback(
                Some(xai_state),
                false,
            )
            .await
            .map_err(|e| e.context("Failed to query subscription quota"))?
        } else {
            crate::services::subscription::get_subscription_quota(app_type.as_str())
                .await
                .map_err(|e| e.context("Failed to query subscription quota"))?
        };

        return Ok(subscription_as_usage(quota));
    }

    // ── 通用 JS 脚本路径 ──
    ProviderService::query_usage(state, app_type.clone(), provider_id)
        .await
        .map_err(crate::services::provider::usage_fetch_error)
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
) -> Result<UsageTestResult, AppError> {
    let app_type = AppType::from_str(&app)?;
    let result = ProviderService::test_usage_script(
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
    .await?;
    Ok(UsageTestResult::of(result))
}

/// 用量配置弹窗「测试」的结果：试跑 / 试查拿到的脚本结果（弹窗把它写成一句摘要），连同
/// 这份结果画成什么（`view`：测试成功后弹窗把它写进这张卡的额度缓存，卡片立刻看得到）。
/// 试的是表单里还没保存的值，结果不进额度仓库。
#[derive(Debug, Clone, serde::Serialize)]
pub struct UsageTestResult {
    #[serde(flatten)]
    pub result: crate::provider::UsageResult,
    pub view: quota::QuotaPresentation,
}

impl UsageTestResult {
    pub fn of(result: crate::provider::UsageResult) -> Self {
        Self {
            view: quota::preview_view(result.clone().into()),
            result,
        }
    }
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
) -> Result<Vec<EndpointLatency>, AppError> {
    SpeedtestService::test_endpoints(urls, timeoutSecs).await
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
        forgetting_unused_quota(
            state,
            &UNIVERSAL_CHILD_APPS,
            ProviderService::delete_universal(state, &target),
        )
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
        forgetting_unused_quota(
            state,
            &UNIVERSAL_CHILD_APPS,
            ProviderService::sync_universal_to_apps(state, &target),
        )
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
mod forget_unused_quota_tests {
    use super::{forget_unused_quota, forgetting_unused_quota, UNIVERSAL_CHILD_APPS};
    use crate::app_config::AppType;
    use crate::error::AppError;
    use crate::provider::{Provider, UniversalProvider};
    use crate::services::quota::QuotaSourceKey;
    use crate::services::ProviderService;
    use crate::store::AppState;
    use serde_json::json;
    use std::sync::Arc;

    fn state() -> AppState {
        AppState::new(Arc::new(crate::database::Database::memory().unwrap()))
    }

    /// 一张第三方卡，用量脚本开着或关着。
    fn script_card(id: &str, enabled: bool) -> Provider {
        serde_json::from_value(json!({
            "id": id,
            "name": id,
            "category": "third_party",
            "settingsConfig": { "env": { "ANTHROPIC_BASE_URL": "https://relay.example.test" } },
            "meta": {
                "usage_script": { "enabled": enabled, "language": "javascript", "code": "" },
            },
        }))
        .expect("provider fixture")
    }

    fn seed(state: &AppState, key: &QuotaSourceKey) {
        state.quota_store.seed(
            key.clone(),
            crate::provider::UsageResult {
                failure_kind: None,
                success: true,
                data: None,
                error: None,
            },
        );
    }

    /// 供应商写入之后的清快照：写成了才清，只清传进来的那些应用下已经没有卡指向的键。
    /// Pi 保存用量配置、从应用里移除供应商、通用供应商的删除与同步都经这一个函数。
    #[test]
    fn a_successful_provider_write_drops_snapshots_no_card_points_at() {
        let state = state();
        let on = QuotaSourceKey::provider(AppType::Claude, "on");
        let off = QuotaSourceKey::provider(AppType::Claude, "off");
        let gone = QuotaSourceKey::provider(AppType::Claude, "gone");
        let codex = QuotaSourceKey::provider(AppType::Codex, "gone");
        state
            .db
            .save_provider(&AppType::Claude, &script_card("on", true))
            .unwrap();
        state
            .db
            .save_provider(&AppType::Claude, &script_card("off", false))
            .unwrap();
        let seed_all = || {
            for key in [&on, &off, &gone, &codex] {
                seed(&state, key);
            }
        };

        seed_all();
        let failed: Result<(), AppError> = Err(AppError::Message("write failed".into()));
        assert!(forgetting_unused_quota(&state, &[AppType::Claude], failed).is_err());
        for key in [&on, &off, &gone, &codex] {
            assert!(state.quota_store.contains(key), "写入没成：不清 {key:?}");
        }

        let written = forgetting_unused_quota(&state, &[AppType::Claude], Ok::<_, AppError>(7));
        assert_eq!(written.unwrap(), 7, "写入的结果原样返回");
        assert!(state.quota_store.contains(&on));
        assert!(!state.quota_store.contains(&off), "关了用量查询的卡");
        assert!(!state.quota_store.contains(&gone), "已经删掉的卡");
        assert!(state.quota_store.contains(&codex), "没传进来的应用不动");

        forget_unused_quota(&state, &AppType::Codex);
        assert!(!state.quota_store.contains(&codex));
    }

    /// 删除通用供应商会连带删掉它在 Claude / Codex / Gemini 下生成的子供应商：这些卡的
    /// 额度快照跟着清，别的卡的不动。
    #[test]
    fn deleting_a_universal_provider_drops_its_childrens_snapshots() {
        let state = state();
        let universal: UniversalProvider = serde_json::from_value(json!({
            "id": "u1",
            "name": "Universal",
            "providerType": "custom",
            "apps": { "claude": true, "codex": true, "gemini": false },
            "baseUrl": "https://relay.example.test",
            "apiKey": "sk-test",
        }))
        .expect("universal provider fixture");
        state.db.save_universal_provider(&universal).unwrap();
        for app in [AppType::Claude, AppType::Codex] {
            let child = script_card(&format!("universal-{}-u1", app.as_str()), true);
            state.db.save_provider(&app, &child).unwrap();
        }
        state
            .db
            .save_provider(&AppType::Claude, &script_card("own", true))
            .unwrap();

        let claude_child = QuotaSourceKey::provider(AppType::Claude, "universal-claude-u1");
        let codex_child = QuotaSourceKey::provider(AppType::Codex, "universal-codex-u1");
        let own = QuotaSourceKey::provider(AppType::Claude, "own");
        for key in [&claude_child, &codex_child, &own] {
            seed(&state, key);
        }

        let deleted = forgetting_unused_quota(
            &state,
            &UNIVERSAL_CHILD_APPS,
            ProviderService::delete_universal(&state, "u1"),
        );

        assert!(deleted.unwrap());
        assert!(!state.quota_store.contains(&claude_child));
        assert!(!state.quota_store.contains(&codex_child));
        assert!(state.quota_store.contains(&own));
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

    /// 界面按这几个键读每张卡：卡片本身、身份、额度来源、「测试」查的来源。
    #[test]
    fn provider_card_serializes_identity_and_sources_next_to_the_provider() {
        use super::ProviderCard;
        use crate::services::quota::QuotaRuntime;

        let provider: Provider = serde_json::from_value(json!({
            "id": "claude-work",
            "name": "Claude Work",
            "category": "official",
            "settingsConfig": { "env": {} },
            "meta": { "authBinding": {
                "source": "managed_account",
                "authProvider": "claude_official",
                "accountId": "acct-1",
            } },
        }))
        .expect("provider fixture");
        let card = serde_json::to_value(ProviderCard::of(
            &AppType::Claude,
            &provider,
            &QuotaRuntime::default(),
        ))
        .expect("serialize card");

        assert_eq!(card["provider"]["id"], "claude-work");
        assert_eq!(card["provider"]["settingsConfig"], json!({ "env": {} }));
        assert_eq!(card["identity"]["kind"], "claudeAccount");
        assert_eq!(card["identity"]["account"]["accountId"], "acct-1");
        assert_eq!(
            card["quotaSource"]["display"],
            json!({ "kind": "claudeAccount", "accountId": "acct-1" })
        );
        // 身份和来源出自同一次解析：来源查的就是身份里的那个号
        assert_eq!(card["quotaSource"]["key"]["accountId"], "acct-1");
        assert_eq!(card["quotaTestSource"], card["quotaSource"]);
        let mut keys: Vec<&str> = card
            .as_object()
            .expect("card object")
            .keys()
            .map(String::as_str)
            .collect();
        keys.sort_unstable();
        assert_eq!(
            keys,
            ["identity", "provider", "quotaSource", "quotaTestSource"]
        );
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
mod usage_test_result_tests {
    use super::{coding_plan_as_usage, UsageTestResult};
    use serde_json::json;

    /// 试跑 / 试查的结果下发时：脚本结果的各项原样在顶层（弹窗照旧读它写摘要），另带 `view`。
    #[test]
    fn serializes_the_raw_result_flat_with_its_view() {
        let result: crate::provider::UsageResult = serde_json::from_value(json!({
            "success": true,
            "data": [{ "remaining": 5.0, "unit": "USD" }],
        }))
        .unwrap();
        let value = serde_json::to_value(UsageTestResult::of(result)).unwrap();
        assert_eq!(value["success"], true);
        assert_eq!(value["data"][0]["remaining"], 5.0);
        assert_eq!(value["view"]["status"], "lines");
        assert_eq!(value["view"]["plans"][0]["kind"], "balance");
    }

    /// Coding Plan 的额度换成卡片存的那种形状：每档一条、百分比，重置时间在附带信息里。
    #[test]
    fn coding_plan_tiers_become_percent_plans() {
        let quota: crate::services::subscription::SubscriptionQuota =
            serde_json::from_value(json!({
                "tool": "coding_plan", "credentialStatus": "valid", "credentialMessage": null,
                "success": true, "extraUsage": null, "error": null, "queriedAt": 1,
                "tiers": [
                    { "name": "five_hour", "utilization": 38.0, "resetsAt": "2099-01-01T00:00:00Z" },
                    { "name": "weekly_limit", "utilization": 5.0, "resetsAt": null },
                ],
            }))
            .unwrap();
        let usage = coding_plan_as_usage(quota);
        let data = usage.data.expect("tiers");
        assert_eq!(data.len(), 2);
        assert_eq!(data[0].plan_name.as_deref(), Some("five_hour"));
        assert_eq!((data[0].used, data[0].total), (Some(38.0), Some(100.0)));
        assert_eq!(data[0].unit.as_deref(), Some("%"));
        assert_eq!(data[0].extra.as_deref(), Some("2099-01-01T00:00:00Z"));
        let view = crate::services::quota::preview_view(
            crate::provider::UsageResult {
                failure_kind: None,
                success: true,
                data: Some(data),
                error: None,
            }
            .into(),
        );
        assert!(view.plans.iter().all(|plan| plan.tier.is_some()));
    }
}
