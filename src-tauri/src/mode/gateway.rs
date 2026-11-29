//! 统一网关模式的客户端投影：接入、断开和模型目录。
//!
//! 网关没有“当前供应商”：客户端只拿到网关地址、Agent 专属令牌和目录里的模型。
//! 写入仍经各自的 live 引擎提交，失败可按 `live-state.json` 的 pending 回滚。

use serde_json::{json, Value};

use crate::app_config::AppType;
use crate::gateway::local_store::ensure_agent_token;
use crate::gateway::types::{GatewayGroup, GatewayGroupModel, GatewayModel, RoleModelMapping};
use crate::live::project::claude::ClaudeProjection;
use crate::mode::contract;
use crate::mode::state::{op, Contract, Mode, ModeState, PendingTarget};
use crate::services::provider::{claude_direct, codex_direct};
use crate::store::AppState;

/// Claude Code 的网关投影。模型菜单来自全局目录；`ANTHROPIC_AUTH_TOKEN` 是 Agent 专属
/// 网关令牌（不是上游 Key）。
pub fn claude_projection(
    proxy_url: &str,
    token: &str,
    models: &[GatewayModel],
    group: Option<&GatewayGroup>,
    group_models: &[GatewayGroupModel],
) -> ClaudeProjection {
    let mut env = serde_json::Map::new();
    env.insert(
        "ANTHROPIC_BASE_URL".into(),
        Value::String(format!("{proxy_url}/gateway")),
    );
    env.insert(
        "ANTHROPIC_AUTH_TOKEN".into(),
        Value::String(token.to_string()),
    );
    env.insert(
        "CLAUDE_CODE_ENABLE_GATEWAY_MODEL_DISCOVERY".into(),
        Value::String("1".into()),
    );
    env.insert(
        "CLAUDE_CODE_AUTO_MODE_SERVER".into(),
        Value::String("0".into()),
    );
    let first_group = group.filter(|group| group.enabled);
    let first_model = first_group
        .map(|group| group.client_id.clone())
        .or_else(|| {
            models
                .iter()
                .find(|model| model.enabled)
                .map(|model| model.client_id.clone())
        });
    if let Some(model) = first_model {
        env.insert("ANTHROPIC_MODEL".into(), Value::String(model));
    }
    if let Some(group) = first_group {
        apply_role_mapping(&mut env, group, models);
    }
    // 网关下客户端只应该看到当前路由组发布的模型；不再把其他组或全局目录混进菜单。
    let mut options: Vec<Value> = Vec::new();
    if let Some(group) = first_group {
        options.push(json!({
            "model": group.client_id,
            "label": group.name,
            "description": group.description.clone().unwrap_or_else(|| {
                "CC Switch 智能路由组".to_string()
            }),
        }));
        let mut seen = std::collections::HashSet::new();
        let mut sorted_models = group_models
            .iter()
            .filter(|item| item.enabled)
            .filter_map(|item| {
                models
                    .iter()
                    .find(|model| model.id == item.model_id && model.enabled)
                    .filter(|model| seen.insert(model.display_name.trim().to_string()))
            })
            .collect::<Vec<_>>();
        // 路由组内顺序负责规划优先级；客户端的模型选择菜单是给人浏览的，按显示名升序，
        // 与「模型与映射」页的候选列表一致。
        sorted_models.sort_by(|a, b| {
            a.display_name
                .to_lowercase()
                .cmp(&b.display_name.to_lowercase())
                .then_with(|| a.client_id.cmp(&b.client_id))
        });
        options.extend(sorted_models.into_iter().map(|model| {
            json!({
                "model": model.client_id,
                "label": model.display_name,
                "description": "CC Switch 网关模型",
            })
        }));
    } else {
        options.extend(models.iter().filter(|model| model.enabled).map(|model| {
            json!({
                "model": model.client_id,
                "label": model.display_name,
                "description": "CC Switch 网关模型",
            })
        }));
    }
    let mut top = serde_json::Map::new();
    if !options.is_empty() {
        top.insert(
            "modelPicker".into(),
            json!({ "replaceBuiltInOptions": true, "options": options }),
        );
    }
    ClaudeProjection {
        top,
        env,
        exclusive: serde_json::Map::new(),
    }
}

/// 把 Claude 的模型档位写到网关投影里。只写用户明确配置的档位；未配置的档位
/// 保持 Claude 原生别名，交给网关层按 auto 策略选模型，不能把所有档位都压成同一个模型。
fn apply_role_mapping(
    env: &mut serde_json::Map<String, Value>,
    group: &GatewayGroup,
    models: &[GatewayModel],
) {
    let client_id = |model_id: &String| {
        models
            .iter()
            .find(|model| &model.id == model_id && model.enabled)
            .map(|model| model.client_id.clone())
    };
    let RoleModelMapping {
        sonnet,
        opus,
        fable,
        haiku,
        subagent,
    } = &group.role_mapping;
    for (key, mapping) in [
        ("ANTHROPIC_DEFAULT_SONNET_MODEL", sonnet),
        ("ANTHROPIC_DEFAULT_OPUS_MODEL", opus),
        ("ANTHROPIC_DEFAULT_FABLE_MODEL", fable),
        ("ANTHROPIC_DEFAULT_HAIKU_MODEL", haiku),
        ("CLAUDE_CODE_SUBAGENT_MODEL", subagent),
    ] {
        if let Some(id) = mapping.as_ref().and_then(client_id) {
            env.insert(key.into(), Value::String(id));
        }
    }
}

fn claude_contract(projection: &ClaudeProjection) -> Contract {
    contract::claude(projection)
}

fn gateway_state(contract: Contract) -> ModeState {
    ModeState {
        mode: Some(Mode::Gateway),
        attached: true,
        proxy_route: None,
        contract: Some(contract),
    }
}

fn direct_state() -> ModeState {
    ModeState {
        mode: Some(Mode::Direct),
        attached: false,
        proxy_route: None,
        contract: None,
    }
}

fn selected_group_for_agent(
    db: &crate::database::Database,
    agent_id: &str,
) -> Result<Option<(GatewayGroup, Vec<GatewayGroupModel>)>, String> {
    let route = db
        .gateway_get_agent_route(agent_id)
        .map_err(|e| e.to_string())?;
    let groups = db.gateway_list_groups().map_err(|e| e.to_string())?;
    let group = route
        .as_ref()
        .and_then(|route| route.default_group_id.as_deref())
        .and_then(|id| groups.iter().find(|group| group.id == id && group.enabled))
        .cloned()
        .or_else(|| groups.into_iter().find(|group| group.enabled));
    let Some(group) = group else {
        return Ok(None);
    };
    let group_models = db
        .gateway_list_group_models(&group.id)
        .map_err(|e| e.to_string())?;
    Ok(Some((group, group_models)))
}

/// Claude Code 接入网关。
pub async fn attach_claude(state: &AppState) -> Result<(), String> {
    if !state.proxy_service.is_running().await {
        state.proxy_service.start().await?;
    }
    let (proxy_url, _) = state.proxy_service.build_proxy_urls().await?;
    let token = ensure_agent_token(&state.db, "claude").map_err(|e| e.to_string())?;
    let models = state.db.gateway_list_models().map_err(|e| e.to_string())?;
    let selected = selected_group_for_agent(&state.db, "claude")?;
    let group = selected.as_ref().map(|(group, _)| group);
    let group_models = selected
        .as_ref()
        .map(|(_, group_models)| group_models.as_slice())
        .unwrap_or(&[]);
    let projection = claude_projection(&proxy_url, &token, &models, group, group_models);
    let contract = claude_contract(&projection);
    let mode = crate::mode::current::mode_state(&AppType::Claude);
    let prev = mode.contract.as_ref().map(|contract| ClaudeProjection {
        exclusive: contract.exclusive.clone(),
        ..ClaudeProjection::default()
    });
    let patch = crate::live::project::claude::direct_patch(prev.as_ref(), &projection);
    claude_direct::run(
        &state.db,
        op::GATEWAY_ATTACH,
        Some(&patch),
        PendingTarget {
            state: Some(gateway_state(contract)),
            ..PendingTarget::default()
        },
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

/// Claude Code 断开网关：把直连那家写回去。
pub fn detach_claude(state: &AppState) -> Result<(), String> {
    let direct = crate::mode::current::direct_provider(&state.db, &AppType::Claude)
        .map_err(|e| e.to_string())?;
    let empty = ClaudeProjection::default();
    let target = direct
        .as_ref()
        .map(|provider| ClaudeProjection::of(&provider.settings_config))
        .unwrap_or(empty);
    let patch = crate::live::project::claude::direct_patch(None, &target);
    claude_direct::run(
        &state.db,
        op::GATEWAY_DETACH,
        Some(&patch),
        PendingTarget {
            state: Some(direct_state()),
            ..PendingTarget::default()
        },
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

/// Codex 的网关供应商行。它只存在于写入流程中，不落 `providers` 表；网关目录才是
/// 唯一事实源。
pub fn codex_gateway_provider(
    proxy_url: &str,
    token: &str,
    models: &[GatewayModel],
    group: Option<&GatewayGroup>,
    group_models: &[GatewayGroupModel],
) -> crate::provider::Provider {
    let mut catalog_models: Vec<Value> = Vec::new();
    if let Some(group) = group.filter(|group| group.enabled) {
        catalog_models.push(json!({
            "model": group.client_id,
            "displayName": group.name,
        }));
        catalog_models.extend(
            group_models
                .iter()
                .filter(|item| item.enabled)
                .filter_map(|item| {
                    models
                        .iter()
                        .find(|model| model.id == item.model_id && model.enabled)
                        .map(|model| {
                            let mut entry = json!({
                                "model": model.client_id,
                                "displayName": model.display_name,
                            });
                            if let Some(window) = model.context_window {
                                entry["contextWindow"] = json!(window);
                            }
                            entry
                        })
                }),
        );
    } else {
        catalog_models.extend(models.iter().filter(|model| model.enabled).map(|model| {
            let mut entry = json!({
                "model": model.client_id,
                "displayName": model.display_name,
            });
            if let Some(window) = model.context_window {
                entry["contextWindow"] = json!(window);
            }
            entry
        }));
    }
    let first_model = catalog_models
        .first()
        .and_then(|entry| entry.get("model"))
        .and_then(Value::as_str)
        .unwrap_or("cc-switch-gateway");
    let config = format!(
        "model_provider = \"custom\"\nmodel = \"{first_model}\"\n\n[model_providers.custom]\nname = \"CC Switch Gateway\"\nbase_url = \"{proxy_url}/gateway/v1\"\nwire_api = \"responses\"\n"
    );
    let mut provider = crate::provider::Provider::with_id(
        "cc-switch-gateway".to_string(),
        "CC Switch Gateway".to_string(),
        json!({
            "auth": { "OPENAI_API_KEY": token },
            "config": config,
            "modelCatalog": { "models": catalog_models },
        }),
        None,
    );
    provider.category = Some("gateway".to_string());
    provider
}

/// Codex 接入网关。模型目录由 `codex_direct` 现有的目录生成器写入。
pub async fn attach_codex(state: &AppState) -> Result<(), String> {
    if !state.proxy_service.is_running().await {
        state.proxy_service.start().await?;
    }
    let (proxy_url, _) = state.proxy_service.build_proxy_urls().await?;
    let token = ensure_agent_token(&state.db, "codex").map_err(|e| e.to_string())?;
    let models = state.db.gateway_list_models().map_err(|e| e.to_string())?;
    let selected = selected_group_for_agent(&state.db, "codex")?;
    let group = selected.as_ref().map(|(group, _)| group);
    let group_models = selected
        .as_ref()
        .map(|(_, group_models)| group_models.as_slice())
        .unwrap_or(&[]);
    let provider = codex_gateway_provider(&proxy_url, &token, &models, group, group_models);
    let mode = crate::mode::current::mode_state(&AppType::Codex);
    let owner = match mode.contract.as_ref() {
        Some(contract) => codex_direct::Owner::Contract {
            contract,
            route: None,
        },
        None => codex_direct::Owner::None,
    };
    let planned = {
        let target = codex_direct::Target::Proxy {
            route: &provider,
            base_url: &format!("{proxy_url}/gateway/v1"),
            stack: &[],
        };
        let prepared = codex_direct::prepare(&state.codex_oauth_manager, &owner, &target)
            .map_err(|e| e.to_string())?;
        codex_direct::plan(&state.db, &owner, &target, &prepared).map_err(|e| e.to_string())?
    };
    let pending = PendingTarget {
        state: Some(gateway_state(planned.contract.clone())),
        ..PendingTarget::default()
    };
    // 重新计算 prepared 给 run 使用（prepare 不写盘，可安全重复）。
    let target = codex_direct::Target::Proxy {
        route: &provider,
        base_url: &format!("{proxy_url}/gateway/v1"),
        stack: &[],
    };
    let prepared = codex_direct::prepare(&state.codex_oauth_manager, &owner, &target)
        .map_err(|e| e.to_string())?;
    codex_direct::run(&state.db, op::GATEWAY_ATTACH, planned, &prepared, pending)
        .map_err(|e| e.to_string())?;
    Ok(())
}

/// Codex 断开网关：写回直连供应商。
pub fn detach_codex(state: &AppState) -> Result<(), String> {
    let direct = crate::mode::current::direct_provider(&state.db, &AppType::Codex)
        .map_err(|e| e.to_string())?;
    let mode = crate::mode::current::mode_state(&AppType::Codex);
    let owner = match mode.contract.as_ref() {
        Some(contract) => codex_direct::Owner::Contract {
            contract,
            route: None,
        },
        None => codex_direct::Owner::None,
    };
    codex_direct::write_direct(
        &state.db,
        &state.codex_oauth_manager,
        op::GATEWAY_DETACH,
        owner,
        direct.as_ref(),
        PendingTarget {
            state: Some(direct_state()),
            ..PendingTarget::default()
        },
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

pub async fn attach(state: &AppState, app: &AppType) -> Result<(), String> {
    match app {
        AppType::Claude => attach_claude(state).await,
        AppType::Codex => attach_codex(state).await,
        _ => Err(format!("{} 暂不支持统一网关", app.as_str())),
    }
}

pub async fn detach(state: &AppState, app: &AppType) -> Result<(), String> {
    match app {
        AppType::Claude => detach_claude(state),
        AppType::Codex => detach_codex(state),
        _ => Err(format!("{} 暂不支持统一网关", app.as_str())),
    }
}

/// 模型目录规模，用来提示“目录为空、接入后没有模型可选”。
pub fn catalog_counts(state: &AppState) -> Result<(usize, usize), String> {
    Ok((
        state
            .db
            .gateway_list_models()
            .map_err(|e| e.to_string())?
            .len(),
        state
            .db
            .gateway_list_groups()
            .map_err(|e| e.to_string())?
            .len(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gateway::types::{
        AccountRoutePolicy, GatewayGroup, GatewayModel, ModelRoutePolicy, StageMode,
    };

    fn model(id: &str, client_id: &str, enabled: bool) -> GatewayModel {
        GatewayModel {
            id: id.into(),
            client_id: client_id.into(),
            display_name: "Model".into(),
            family: None,
            context_window: Some(200_000),
            max_output_tokens: Some(8_000),
            input_modalities: vec!["text".into()],
            reasoning_levels: vec![],
            default_reasoning_level: None,
            aliases: vec![],
            enabled,
            created_at: 1,
            updated_at: 1,
        }
    }

    fn group(client_id: &str) -> GatewayGroup {
        GatewayGroup {
            id: "g".into(),
            client_id: client_id.into(),
            name: "Coding".into(),
            description: Some("coding group".into()),
            default_model_id: Some("m".into()),
            role_mapping: Default::default(),
            gateway_policy: Default::default(),
            model_policy: ModelRoutePolicy::default(),
            account_policy: AccountRoutePolicy::default(),
            stage_mode: StageMode::Separate,
            auto_generated: false,
            source_model_id: None,
            enabled: true,
            created_at: 1,
            updated_at: 1,
        }
    }

    #[test]
    fn claude_projection_points_to_gateway_with_model_menu() {
        let mut role_group = group("coding");
        role_group.role_mapping.sonnet = Some("m".into());
        role_group.role_mapping.opus = Some("m2".into());
        let projection = claude_projection(
            "http://127.0.0.1:15721",
            "ccs_gw_claude_token",
            &[
                model("m", "coding-model", true),
                model("m2", "coding-model-2", true),
            ],
            Some(&role_group),
            &[GatewayGroupModel {
                id: "gm".into(),
                group_id: "g".into(),
                model_id: "m".into(),
                priority: 0,
                weight: 1,
                enabled: true,
                model_policy: ModelRoutePolicy::default(),
                created_at: 1,
                updated_at: 1,
            }],
        );
        assert_eq!(
            projection.env["ANTHROPIC_BASE_URL"],
            "http://127.0.0.1:15721/gateway"
        );
        assert_eq!(
            projection.env["ANTHROPIC_AUTH_TOKEN"],
            "ccs_gw_claude_token"
        );
        assert_eq!(
            projection.env["CLAUDE_CODE_ENABLE_GATEWAY_MODEL_DISCOVERY"],
            "1"
        );
        assert_eq!(projection.env["ANTHROPIC_MODEL"], "coding");
        let picker = projection.top.get("modelPicker").unwrap();
        let options = picker["options"].as_array().unwrap();
        assert_eq!(options[0]["model"], "coding");
        assert_eq!(options[1]["model"], "coding-model");
        assert_eq!(options.len(), 2);
        assert_eq!(
            projection.env["ANTHROPIC_DEFAULT_SONNET_MODEL"],
            "coding-model"
        );
        assert_eq!(
            projection.env["ANTHROPIC_DEFAULT_OPUS_MODEL"],
            "coding-model-2"
        );
        assert!(
            projection
                .env
                .get("ANTHROPIC_DEFAULT_HAIKU_MODEL")
                .is_none(),
            "未配置的档位必须保持 Claude 原生别名"
        );
    }

    #[test]
    fn claude_model_menu_sorts_model_names_ascending_after_auto_group() {
        let mut group = group("coding");
        group.role_mapping = Default::default();
        let models = [
            model("z", "zeta", true),
            model("a", "alpha", true),
            model("b", "beta", true),
        ];
        let mut zeta = models[0].clone();
        zeta.display_name = "Zulu".into();
        let mut alpha = models[1].clone();
        alpha.display_name = "Alpha".into();
        let mut beta = models[2].clone();
        beta.display_name = "Beta".into();
        let group_models = [("z", 2), ("a", 1), ("b", 0)]
            .into_iter()
            .map(|(model_id, priority)| GatewayGroupModel {
                id: format!("gm-{model_id}"),
                group_id: "g".into(),
                model_id: model_id.into(),
                priority,
                weight: 1,
                enabled: true,
                model_policy: ModelRoutePolicy::default(),
                created_at: 1,
                updated_at: 1,
            })
            .collect::<Vec<_>>();

        let projection = claude_projection(
            "http://127.0.0.1:15721",
            "ccs_gw_claude_token",
            &[zeta, alpha, beta],
            Some(&group),
            &group_models,
        );
        let labels: Vec<&str> = projection.top["modelPicker"]["options"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|option| option["label"].as_str())
            .collect();
        assert_eq!(labels, ["Coding", "Alpha", "Beta", "Zulu"]);
    }

    #[test]
    fn codex_provider_has_gateway_url_and_catalog() {
        let provider = codex_gateway_provider(
            "http://127.0.0.1:15721",
            "ccs_gw_codex_token",
            &[model("m", "coding-model", true)],
            Some(&group("coding")),
            &[GatewayGroupModel {
                id: "gm".into(),
                group_id: "g".into(),
                model_id: "m".into(),
                priority: 0,
                weight: 1,
                enabled: true,
                model_policy: ModelRoutePolicy::default(),
                created_at: 1,
                updated_at: 1,
            }],
        );
        let config = provider.settings_config["config"].as_str().unwrap();
        assert!(config.contains("http://127.0.0.1:15721/gateway/v1"));
        assert!(config.contains("wire_api = \"responses\""));
        assert_eq!(
            provider.settings_config["auth"]["OPENAI_API_KEY"],
            "ccs_gw_codex_token"
        );
        let models = provider.settings_config["modelCatalog"]["models"]
            .as_array()
            .unwrap();
        assert_eq!(models[0]["model"], "coding");
        assert_eq!(models[1]["model"], "coding-model");
    }
}

#[cfg(test)]
#[path = "gateway_tests.rs"]
mod gateway_file_tests;
