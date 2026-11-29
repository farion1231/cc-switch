//! 统一网关目录、令牌和接入状态命令。
//!
//! 命令层保持薄：读目录交给 DAO，规划交给 `gateway::service`，令牌明文只经
//! `gateway::local_store` 写入设备本地文件。

use crate::error::AppError;
use crate::gateway::local_store::{ensure_agent_token, rotate_agent_token};
use crate::gateway::types::{
    AccountRoutePolicy, GatewayAccount, GatewayAgentRoute, GatewayGroup, GatewayGroupMember,
    GatewayGroupModel, GatewayImportCandidate, GatewayModel, GatewayOffering, GatewayProvider,
    ModelRoutePolicy,
};
use crate::store::AppState;
use serde::Serialize;
use std::str::FromStr;

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GatewayOverview {
    pub running: bool,
    pub gateway_base_url: String,
    pub provider_count: usize,
    pub account_count: usize,
    pub model_count: usize,
    pub group_count: usize,
    pub attached_agents: Vec<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GatewayAgentStatus {
    pub agent_id: String,
    pub display_name: String,
    pub allowed: bool,
    pub token_configured: bool,
    pub default_group_id: Option<String>,
    pub enabled: bool,
}

fn database_error(error: AppError) -> String {
    error.to_string()
}

/// 真正接入统一网关的 Agent：模式状态为 gateway 且客户端投影已接上。
///
/// 只看网关路由组记录会把“在网关页配过默认组、但客户端仍在直连”的 Agent 误报为已接入。
fn attached_gateway_agents() -> Vec<String> {
    [
        ("claude", crate::app_config::AppType::Claude),
        ("codex", crate::app_config::AppType::Codex),
    ]
    .into_iter()
    .filter(|(_, app)| {
        let mode = crate::mode::current::mode_state(app);
        mode.is_gateway() && mode.attached
    })
    .map(|(agent, _)| agent.to_string())
    .collect()
}

async fn gateway_gateway_url(state: &AppState) -> Result<String, String> {
    let (origin, _) = state.proxy_service.build_proxy_urls().await?;
    Ok(format!("{origin}/gateway"))
}

#[tauri::command]
pub async fn gateway_get_overview(
    state: tauri::State<'_, AppState>,
) -> Result<GatewayOverview, String> {
    let db = state.db.clone();
    let running = state.proxy_service.is_running().await;
    let gateway_base_url = gateway_gateway_url(state.inner()).await?;
    let counts = db
        .run_blocking(|db| {
            Ok((
                db.gateway_list_providers()?.len(),
                db.gateway_list_accounts()?.len(),
                db.gateway_list_models()?.len(),
                db.gateway_list_groups()?.len(),
            ))
        })
        .await
        .map_err(database_error)?;
    let attached_agents = tauri::async_runtime::spawn_blocking(attached_gateway_agents)
        .await
        .map_err(|error| format!("读取网关接入状态失败: {error}"))?;
    Ok(GatewayOverview {
        running,
        gateway_base_url,
        provider_count: counts.0,
        account_count: counts.1,
        model_count: counts.2,
        group_count: counts.3,
        attached_agents,
    })
}

#[tauri::command]
pub async fn gateway_get_status(
    state: tauri::State<'_, AppState>,
) -> Result<crate::proxy::types::ProxyStatus, String> {
    state.proxy_service.get_status().await
}

/// 最近的网关路由轨迹。只存在运行中的进程内，重启后清空；不落库，也不含密钥。
#[tauri::command]
pub async fn gateway_list_traces(
    state: tauri::State<'_, AppState>,
    agent_id: Option<String>,
    limit: Option<usize>,
) -> Result<Vec<crate::gateway::types::GatewayTrace>, String> {
    let Some(runtime) = state.proxy_service.gateway_runtime().await else {
        return Ok(Vec::new());
    };
    Ok(runtime.recent_traces(agent_id.as_deref(), limit.unwrap_or(50)))
}

#[tauri::command]
pub async fn gateway_get_shared_pool(
    state: tauri::State<'_, AppState>,
) -> Result<Vec<String>, String> {
    let db = state.db.clone();
    db.run_blocking(crate::gateway::import::shared_provider_ids)
        .await
        .map_err(database_error)
}

#[tauri::command]
pub async fn gateway_set_shared_provider(
    state: tauri::State<'_, AppState>,
    provider_id: String,
    shared: bool,
) -> Result<(), String> {
    let db = state.db.clone();
    db.run_blocking(move |db| crate::gateway::import::set_shared_provider(db, &provider_id, shared))
        .await
        .map_err(database_error)
}

#[tauri::command]
pub async fn gateway_list_providers(
    state: tauri::State<'_, AppState>,
) -> Result<Vec<GatewayProvider>, String> {
    let db = state.db.clone();
    db.run_blocking(|db| db.gateway_list_providers())
        .await
        .map_err(database_error)
}

#[tauri::command]
pub async fn gateway_list_accounts(
    state: tauri::State<'_, AppState>,
) -> Result<Vec<GatewayAccount>, String> {
    let db = state.db.clone();
    db.run_blocking(|db| db.gateway_list_accounts())
        .await
        .map_err(database_error)
}

/// 把 Claude Code / Codex 的现有供应商读取为共享引用，返回当前共享池。
///
/// 这个操作是幂等的；不复制供应商、账号或密钥，只刷新引用和模型映射。
#[tauri::command]
pub async fn gateway_sync_shared_providers(
    state: tauri::State<'_, AppState>,
) -> Result<Vec<GatewayProvider>, String> {
    let db = state.db.clone();
    db.run_blocking(crate::gateway::import::sync_provider_sources)
        .await
        .map_err(database_error)
}

#[tauri::command]
pub async fn gateway_list_models(
    state: tauri::State<'_, AppState>,
) -> Result<Vec<GatewayModel>, String> {
    let db = state.db.clone();
    db.run_blocking(|db| db.gateway_list_models())
        .await
        .map_err(database_error)
}

#[tauri::command]
pub async fn gateway_list_offerings(
    state: tauri::State<'_, AppState>,
) -> Result<Vec<GatewayOffering>, String> {
    let db = state.db.clone();
    db.run_blocking(|db| db.gateway_list_offerings())
        .await
        .map_err(database_error)
}

#[tauri::command]
pub async fn gateway_list_groups(
    state: tauri::State<'_, AppState>,
) -> Result<Vec<GatewayGroup>, String> {
    let db = state.db.clone();
    db.run_blocking(|db| db.gateway_list_groups())
        .await
        .map_err(database_error)
}

#[tauri::command]
pub async fn gateway_get_group(
    state: tauri::State<'_, AppState>,
    group_id: String,
) -> Result<Option<GatewayGroup>, String> {
    let db = state.db.clone();
    db.run_blocking(move |db| {
        Ok(db
            .gateway_list_groups()?
            .into_iter()
            .find(|group| group.id == group_id))
    })
    .await
    .map_err(database_error)
}

#[tauri::command]
pub async fn gateway_upsert_provider(
    state: tauri::State<'_, AppState>,
    provider: GatewayProvider,
) -> Result<(), String> {
    let db = state.db.clone();
    db.run_blocking(move |db| db.gateway_upsert_provider(&provider))
        .await
        .map_err(database_error)
}

#[tauri::command]
pub async fn gateway_delete_provider(
    state: tauri::State<'_, AppState>,
    provider_id: String,
) -> Result<(), String> {
    let db = state.db.clone();
    db.run_blocking(move |db| db.gateway_delete_provider(&provider_id))
        .await
        .map_err(database_error)
}

#[tauri::command]
pub async fn gateway_delete_model(
    state: tauri::State<'_, AppState>,
    model_id: String,
) -> Result<(), String> {
    let db = state.db.clone();
    db.run_blocking(move |db| db.gateway_delete_model(&model_id))
        .await
        .map_err(database_error)
}

#[tauri::command]
pub async fn gateway_delete_offering(
    state: tauri::State<'_, AppState>,
    offering_id: String,
) -> Result<(), String> {
    let db = state.db.clone();
    db.run_blocking(move |db| db.gateway_delete_offering(&offering_id))
        .await
        .map_err(database_error)
}

#[tauri::command]
pub async fn gateway_delete_group(
    state: tauri::State<'_, AppState>,
    group_id: String,
) -> Result<(), String> {
    let db = state.db.clone();
    db.run_blocking(move |db| db.gateway_delete_group(&group_id))
        .await
        .map_err(database_error)
}

/// 实时拉取某个网关供应商的模型列表。供应商来自 Agent 卡片时现读原卡片的
/// 地址与凭据，不复制密钥；失败由调用方回退到已保存的 offering。
#[tauri::command]
pub async fn gateway_fetch_provider_models(
    state: tauri::State<'_, AppState>,
    provider_id: String,
) -> Result<Vec<String>, String> {
    let db = state.db.clone();
    let provider = db
        .run_blocking(move |db| {
            db.gateway_list_providers()
                .map(|items| items.into_iter().find(|item| item.id == provider_id))
        })
        .await
        .map_err(database_error)?
        .ok_or_else(|| "网关供应商不存在".to_string())?;
    let accounts = state
        .db
        .clone()
        .run_blocking(|db| db.gateway_list_accounts())
        .await
        .map_err(database_error)?;
    let account = accounts
        .into_iter()
        .find(|account| account.provider_id == provider.id && account.enabled)
        .ok_or_else(|| "这个供应商没有可用账号".to_string())?;
    let (base_url, api_key, api_format) = if let Some(source) =
        crate::gateway::executor::source_provider(&state.db, &account)
            .map_err(|error| error.to_string())?
    {
        let app = account
            .credential_key
            .strip_prefix("source://")
            .or_else(|| account.credential_key.strip_prefix("source-credential://"))
            .and_then(|value| value.split_once(':'))
            .and_then(|(app, _)| crate::app_config::AppType::from_str(app).ok())
            .ok_or_else(|| "来源账号格式无效".to_string())?;
        let (base_url, api_key) = source.resolve_usage_credentials(&app);
        let format = source
            .meta
            .as_ref()
            .and_then(|meta| meta.api_format.clone())
            .or_else(|| {
                source
                    .settings_config
                    .get("api_format")
                    .and_then(|value| value.as_str())
                    .map(str::to_string)
            });
        (base_url, api_key, format)
    } else {
        let secret = state
            .db
            .gateway_get_secret(&account.credential_key)
            .map_err(|error| error.to_string())?
            .and_then(|value| {
                value
                    .get("api_key")
                    .and_then(|key| key.as_str())
                    .map(str::to_string)
            })
            .unwrap_or_default();
        (provider.base_url.clone(), secret, None)
    };
    if base_url.trim().is_empty() {
        return Err("供应商没有可用的请求地址".to_string());
    }
    if api_key.trim().is_empty() {
        return Err("供应商没有可用的 API Key".to_string());
    }
    let api_format = match provider.protocol {
        crate::gateway::types::UpstreamProtocol::GeminiNative => {
            Some("google-generative-ai".to_string())
        }
        crate::gateway::types::UpstreamProtocol::OpenAiChat
        | crate::gateway::types::UpstreamProtocol::OpenAiResponses => {
            Some("openai-responses".to_string())
        }
        crate::gateway::types::UpstreamProtocol::AnthropicMessages => api_format,
    };
    let models = crate::services::model_fetch::fetch_models(
        &base_url,
        &api_key,
        false,
        None,
        None,
        api_format.as_deref(),
        None,
    )
    .await
    .map_err(|error| error.to_string())?;
    Ok(models.into_iter().map(|model| model.id).collect())
}

#[tauri::command]
pub async fn gateway_set_group_provider(
    state: tauri::State<'_, AppState>,
    group_id: String,
    provider_id: String,
    enabled: bool,
) -> Result<(), String> {
    let db = state.db.clone();
    db.run_blocking(move |db| {
        crate::gateway::service::set_group_provider(db, &group_id, &provider_id, enabled)
    })
    .await
    .map_err(database_error)
}

#[tauri::command]
pub async fn gateway_reorder_accounts(
    state: tauri::State<'_, AppState>,
    ordered_ids: Vec<String>,
) -> Result<(), String> {
    let db = state.db.clone();
    db.run_blocking(move |db| db.gateway_reorder_accounts(&ordered_ids))
        .await
        .map_err(database_error)
}

#[tauri::command]
pub async fn gateway_reorder_groups(
    state: tauri::State<'_, AppState>,
    ordered_ids: Vec<String>,
) -> Result<(), String> {
    let db = state.db.clone();
    db.run_blocking(move |db| db.gateway_reorder_groups(&ordered_ids))
        .await
        .map_err(database_error)
}

#[tauri::command]
pub async fn gateway_reorder_group_members(
    state: tauri::State<'_, AppState>,
    group_id: String,
    ordered_ids: Vec<String>,
) -> Result<(), String> {
    let db = state.db.clone();
    db.run_blocking(move |db| db.gateway_reorder_group_members(&group_id, &ordered_ids))
        .await
        .map_err(database_error)
}

#[tauri::command]
pub async fn gateway_list_group_members(
    state: tauri::State<'_, AppState>,
    group_id: String,
) -> Result<Vec<GatewayGroupMember>, String> {
    let db = state.db.clone();
    db.run_blocking(move |db| db.gateway_list_group_members(&group_id))
        .await
        .map_err(database_error)
}

#[tauri::command]
pub async fn gateway_get_agent_route(
    state: tauri::State<'_, AppState>,
    agent_id: String,
) -> Result<Option<GatewayAgentRoute>, String> {
    let db = state.db.clone();
    db.run_blocking(move |db| db.gateway_get_agent_route(&agent_id))
        .await
        .map_err(database_error)
}

#[tauri::command]
pub async fn gateway_upsert_account(
    state: tauri::State<'_, AppState>,
    account: GatewayAccount,
) -> Result<(), String> {
    let db = state.db.clone();
    db.run_blocking(move |db| db.gateway_upsert_account(&account))
        .await
        .map_err(database_error)
}

#[tauri::command]
pub async fn gateway_delete_account(
    state: tauri::State<'_, AppState>,
    account_id: String,
) -> Result<(), String> {
    let db = state.db.clone();
    db.run_blocking(move |db| db.gateway_delete_account(&account_id))
        .await
        .map_err(database_error)
}

#[tauri::command]
pub async fn gateway_set_account_secret(
    state: tauri::State<'_, AppState>,
    account_id: String,
    api_key: String,
) -> Result<(), String> {
    if api_key.trim().is_empty() {
        return Err("API Key 不能为空".to_string());
    }
    let db = state.db.clone();
    db.run_blocking(move |db| {
        let accounts = db.gateway_list_accounts()?;
        let account = accounts
            .into_iter()
            .find(|account| account.id == account_id)
            .ok_or_else(|| AppError::Config("网关账号不存在".to_string()))?;
        db.gateway_set_secret(
            &account.credential_key,
            account.kind,
            &serde_json::json!({ "api_key": api_key }),
        )
    })
    .await
    .map_err(database_error)
}

#[tauri::command]
pub async fn gateway_upsert_model(
    state: tauri::State<'_, AppState>,
    model: GatewayModel,
) -> Result<(), String> {
    let db = state.db.clone();
    db.run_blocking(move |db| db.gateway_upsert_model(&model))
        .await
        .map_err(database_error)
}

#[tauri::command]
pub async fn gateway_upsert_offering(
    state: tauri::State<'_, AppState>,
    offering: GatewayOffering,
) -> Result<(), String> {
    let db = state.db.clone();
    db.run_blocking(move |db| db.gateway_upsert_offering(&offering))
        .await
        .map_err(database_error)
}

#[tauri::command]
pub async fn gateway_upsert_group(
    state: tauri::State<'_, AppState>,
    group: GatewayGroup,
) -> Result<(), String> {
    let db = state.db.clone();
    db.run_blocking(move |db| db.gateway_upsert_group(&group))
        .await
        .map_err(database_error)
}

#[tauri::command]
pub async fn gateway_list_group_models(
    state: tauri::State<'_, AppState>,
    group_id: String,
) -> Result<Vec<GatewayGroupModel>, String> {
    let db = state.db.clone();
    db.run_blocking(move |db| db.gateway_list_group_models(&group_id))
        .await
        .map_err(database_error)
}

#[tauri::command]
pub async fn gateway_upsert_group_model(
    state: tauri::State<'_, AppState>,
    group_model: GatewayGroupModel,
) -> Result<(), String> {
    let db = state.db.clone();
    db.run_blocking(move |db| db.gateway_upsert_group_model(&group_model))
        .await
        .map_err(database_error)
}

#[tauri::command]
pub async fn gateway_delete_group_model(
    state: tauri::State<'_, AppState>,
    group_model_id: String,
) -> Result<(), String> {
    let db = state.db.clone();
    db.run_blocking(move |db| db.gateway_delete_group_model(&group_model_id))
        .await
        .map_err(database_error)
}

#[tauri::command]
pub async fn gateway_set_group_member(
    state: tauri::State<'_, AppState>,
    member: GatewayGroupMember,
) -> Result<(), String> {
    let db = state.db.clone();
    db.run_blocking(move |db| db.gateway_set_group_member(&member))
        .await
        .map_err(database_error)
}

#[tauri::command]
pub async fn gateway_set_agent_route(
    state: tauri::State<'_, AppState>,
    route: GatewayAgentRoute,
) -> Result<(), String> {
    let db = state.db.clone();
    db.run_blocking(move |db| db.gateway_upsert_agent_route(&route))
        .await
        .map_err(database_error)
}

#[tauri::command]
pub async fn gateway_ensure_token(
    state: tauri::State<'_, AppState>,
    agent_id: String,
) -> Result<GatewayAgentStatus, String> {
    if !agent_id.eq_ignore_ascii_case("claude") && !agent_id.eq_ignore_ascii_case("codex") {
        return Err("第一版只接入 Claude Code 与 Codex".to_string());
    }
    let db = state.db.clone();
    let agent = agent_id.clone();
    db.run_blocking(move |db| ensure_agent_token(db, &agent))
        .await
        .map_err(database_error)?;
    let db = state.db.clone();
    db.run_blocking(move |db| {
        let route = db.gateway_get_agent_route(&agent_id)?;
        Ok(GatewayAgentStatus {
            agent_id: agent_id.clone(),
            display_name: agent_id,
            allowed: true,
            token_configured: true,
            default_group_id: route.as_ref().and_then(|r| r.default_group_id.clone()),
            enabled: route.as_ref().is_some_and(|r| r.enabled),
        })
    })
    .await
    .map_err(database_error)
}

#[tauri::command]
pub async fn gateway_rotate_token(
    state: tauri::State<'_, AppState>,
    agent_id: String,
) -> Result<(), String> {
    let db = state.db.clone();
    db.run_blocking(move |db| rotate_agent_token(db, &agent_id))
        .await
        .map_err(database_error)
        .map(|_| ())
}

fn parse_policy(kind: &str, value: &str) -> Result<serde_json::Value, String> {
    serde_json::from_str(value).map_err(|error| format!("{kind} 策略 JSON 无效: {error}"))
}

#[tauri::command]
pub fn gateway_validate_model_policy(policy_json: String) -> Result<(), String> {
    let policy: ModelRoutePolicy = serde_json::from_value(parse_policy("模型层", &policy_json)?)
        .map_err(|error| format!("模型层策略结构无效: {error}"))?;
    crate::gateway::policy::validate_model_policy(&policy)
}

#[tauri::command]
pub fn gateway_validate_account_policy(policy_json: String) -> Result<(), String> {
    let policy: AccountRoutePolicy = serde_json::from_value(parse_policy("账号层", &policy_json)?)
        .map_err(|error| format!("账号层策略结构无效: {error}"))?;
    crate::gateway::policy::validate_account_policy(&policy)
}

/// 扫描 Claude Code / Codex 现有供应商与旧 UniversalProvider，返回可预览的导入候选。
#[tauri::command]
pub async fn gateway_scan_imports(
    state: tauri::State<'_, AppState>,
) -> Result<Vec<GatewayImportCandidate>, String> {
    let db = state.db.clone();
    db.run_blocking(move |db| {
        let existing = db.gateway_list_providers()?;
        let mut candidates = crate::gateway::import::scan_agent_providers(
            db,
            &crate::app_config::AppType::Claude,
            &existing,
        )?;
        candidates.extend(crate::gateway::import::scan_agent_providers(
            db,
            &crate::app_config::AppType::Codex,
            &existing,
        )?);
        candidates.extend(crate::gateway::import::scan_universal_providers(
            db, &existing,
        )?);
        Ok(candidates)
    })
    .await
    .map_err(database_error)
}

/// 应用用户勾选的候选。只创建 provider/account/model/offering，不复制 API Key。
#[tauri::command]
pub async fn gateway_apply_imports(
    state: tauri::State<'_, AppState>,
    candidates: Vec<GatewayImportCandidate>,
) -> Result<(), String> {
    let db = state.db.clone();
    db.run_blocking(move |db| {
        for candidate in &candidates {
            crate::gateway::import::apply_candidate(db, candidate)?;
        }
        Ok(())
    })
    .await
    .map_err(database_error)
}

#[tauri::command]
pub async fn gateway_upgrade_accounts_from_agent_providers(
    state: tauri::State<'_, AppState>,
    app_type: String,
) -> Result<Vec<GatewayProvider>, String> {
    let app = crate::app_config::AppType::from_str(&app_type)
        .map_err(|error| format!("无效的应用类型: {error}"))?;
    let db = state.db.clone();
    db.run_blocking(move |db| {
        let mut imported = Vec::new();
        for provider in db.get_all_providers(&app)?.values() {
            let base_url = provider
                .settings_config
                .pointer("/env/ANTHROPIC_BASE_URL")
                .and_then(|value| value.as_str())
                .or_else(|| {
                    provider
                        .settings_config
                        .get("base_url")
                        .and_then(|v| v.as_str())
                })
                .or_else(|| {
                    provider
                        .settings_config
                        .get("baseURL")
                        .and_then(|v| v.as_str())
                })
                .or_else(|| {
                    provider
                        .settings_config
                        .get("apiEndpoint")
                        .and_then(|v| v.as_str())
                });
            let Some(base_url) = base_url else {
                continue;
            };
            let id = format!("import-{}-{}", app.as_str(), provider.id);
            let entry = GatewayProvider {
                id: id.clone(),
                name: provider.name.clone(),
                protocol: crate::gateway::types::UpstreamProtocol::AnthropicMessages,
                base_url: base_url.to_string(),
                headers: std::collections::BTreeMap::new(),
                proxy_url: None,
                extra_body: serde_json::json!({}),
                enabled: true,
                source_kind: Some("agent_provider".into()),
                source_ref: Some(format!("{}:{}", app.as_str(), provider.id)),
                source_fingerprint: None,
                created_at: chrono::Utc::now().timestamp(),
                updated_at: chrono::Utc::now().timestamp(),
            };
            db.gateway_upsert_provider(&entry)?;
            imported.push(entry);
        }
        Ok(imported)
    })
    .await
    .map_err(database_error)
}

#[tauri::command]
pub async fn gateway_attach_agent(
    state: tauri::State<'_, AppState>,
    agent_id: String,
) -> Result<GatewayAgentStatus, String> {
    let app = crate::app_config::AppType::from_str(&agent_id)
        .map_err(|error| format!("无效的 Agent: {error}"))?;
    if !matches!(
        app,
        crate::app_config::AppType::Claude | crate::app_config::AppType::Codex
    ) {
        return Err("第一版只接入 Claude Code 与 Codex".to_string());
    }
    crate::mode::gateway::attach(state.inner(), &app).await?;
    let db = state.db.clone();
    let agent = agent_id.clone();
    db.run_blocking(move |db| {
        let route = db.gateway_get_agent_route(&agent)?;
        Ok(GatewayAgentStatus {
            agent_id: agent.clone(),
            display_name: agent,
            allowed: true,
            token_configured: true,
            default_group_id: route.as_ref().and_then(|r| r.default_group_id.clone()),
            enabled: route.as_ref().is_some_and(|r| r.enabled),
        })
    })
    .await
    .map_err(database_error)
}

#[tauri::command]
pub async fn gateway_detach_agent(
    state: tauri::State<'_, AppState>,
    agent_id: String,
) -> Result<(), String> {
    let app = crate::app_config::AppType::from_str(&agent_id)
        .map_err(|error| format!("无效的 Agent: {error}"))?;
    if !matches!(
        app,
        crate::app_config::AppType::Claude | crate::app_config::AppType::Codex
    ) {
        return Err("第一版只接入 Claude Code 与 Codex".to_string());
    }
    crate::mode::gateway::detach(state.inner(), &app).await
}

#[cfg(test)]
mod attached_state_tests {
    use super::attached_gateway_agents;
    use crate::app_config::AppType;
    use crate::live::engine::DeviceStore;
    use crate::mode::state::{self, Mode, ModeState};
    use crate::test_support::TempUserHome;
    use serial_test::serial;

    #[test]
    #[serial]
    fn overview_counts_only_agents_really_attached_to_the_gateway() {
        let _home = TempUserHome::new();
        let store = DeviceStore::for_device();

        // 只有网关路由组记录、客户端仍在直连：不能算已接入。
        assert!(attached_gateway_agents().is_empty());

        // 模式记为网关但客户端投影没接上：仍不能算已接入。
        state::update(&store, |live| {
            live.apps
                .entry(AppType::Claude.as_str().to_string())
                .or_default()
                .set_mode_state(ModeState {
                    mode: Some(Mode::Gateway),
                    attached: false,
                    ..ModeState::default()
                });
        })
        .unwrap();
        assert!(attached_gateway_agents().is_empty());

        // 模式为网关且投影已接上：只报 Claude，不把 Codex 一起算进去。
        state::update(&store, |live| {
            live.apps
                .entry(AppType::Claude.as_str().to_string())
                .or_default()
                .set_mode_state(ModeState {
                    mode: Some(Mode::Gateway),
                    attached: true,
                    ..ModeState::default()
                });
        })
        .unwrap();
        assert_eq!(attached_gateway_agents(), vec!["claude"]);
    }
}
