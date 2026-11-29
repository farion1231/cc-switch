//! 网关模型目录：把全局模型和路由组发布成客户端可选的模型列表。

use crate::database::Database;
use crate::error::AppError;
use crate::gateway::types::{GatewayGroup, GatewayModel};

#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct PublishedModel {
    pub id: String,
    pub display_name: String,
    pub description: String,
}

/// Agent 当前路由组发布的模型：组本身作为 auto 入口，其余是组内模型。
///
/// 只发布这个 Agent 已选组的内容；没有选组时回落到全局目录，避免接入后空白。
pub fn published_models_for_agent(
    db: &Database,
    agent_id: &str,
) -> Result<Vec<PublishedModel>, AppError> {
    let Some(route) = db.gateway_get_agent_route(agent_id)? else {
        return published_models(db);
    };
    let Some(group_id) = route.default_group_id else {
        return published_models(db);
    };
    let Some(group) = db
        .gateway_list_groups()?
        .into_iter()
        .find(|group| group.id == group_id && group.enabled)
    else {
        return published_models(db);
    };
    let models = db.gateway_list_models()?;
    let group_models = db.gateway_list_group_models(&group.id)?;
    let members = db.gateway_list_group_members(&group.id)?;
    let mut out = vec![PublishedModel {
        id: group.client_id.clone(),
        display_name: group.name.clone(),
        description: "按网关层策略自动选择模型".to_string(),
    }];
    let mut seen_names = std::collections::HashSet::new();
    let mut group_entries = Vec::new();
    for group_model in group_models.into_iter().filter(|item| item.enabled) {
        if !members.iter().any(|member| {
            member.enabled && member.group_model_id.as_deref() == Some(group_model.id.as_str())
        }) {
            continue;
        }
        if let Some(model) = models
            .iter()
            .find(|model| model.id == group_model.model_id && model.enabled)
        {
            // 完全相同的标准名只发布一次；大小写不同是两个不同的标准模型。
            if seen_names.insert(model.display_name.trim().to_string()) {
                group_entries.push(model_entry(model));
            }
        }
    }
    // 组本身固定是 auto 入口；其余模型按显示名升序。
    group_entries.sort_by(|a, b| {
        a.display_name
            .to_lowercase()
            .cmp(&b.display_name.to_lowercase())
            .then_with(|| a.id.cmp(&b.id))
    });
    out.extend(group_entries);
    Ok(out)
}

/// 可发布给客户端的模型：启用的模型 + 启用的组。组的 `client_id` 和模型
/// `client_id` 都能被请求选择。
pub fn published_models(db: &Database) -> Result<Vec<PublishedModel>, AppError> {
    let models = db.gateway_list_models()?;
    let groups = db.gateway_list_groups()?;
    let mut out = Vec::new();
    for model in models.into_iter().filter(|model| model.enabled) {
        out.push(model_entry(&model));
    }
    for group in groups.into_iter().filter(|group| group.enabled) {
        out.push(group_entry(&group));
    }
    Ok(out)
}

fn model_entry(model: &GatewayModel) -> PublishedModel {
    PublishedModel {
        id: model.client_id.clone(),
        display_name: model.display_name.clone(),
        description: format!("CC Switch 网关 · {}", model.display_name),
    }
}

fn group_entry(group: &GatewayGroup) -> PublishedModel {
    PublishedModel {
        id: group.client_id.clone(),
        display_name: group.name.clone(),
        description: group
            .description
            .clone()
            .unwrap_or_else(|| "CC Switch 智能路由组".to_string()),
    }
}

pub fn claude_models_response_for_agent(
    db: &Database,
    agent_id: Option<&str>,
) -> Result<serde_json::Value, AppError> {
    let models = match agent_id {
        Some(agent_id) => published_models_for_agent(db, agent_id)?,
        None => published_models(db)?,
    };
    let data: Vec<serde_json::Value> = models
        .into_iter()
        .map(|model| {
            serde_json::json!({
                "type": "model",
                "id": model.id,
                "display_name": model.display_name,
                "description": model.description,
            })
        })
        .collect();
    Ok(serde_json::json!({ "data": data, "has_more": false }))
}

pub fn openai_models_response_for_agent(
    db: &Database,
    agent_id: Option<&str>,
) -> Result<serde_json::Value, AppError> {
    let now = chrono::Utc::now().timestamp();
    let models = match agent_id {
        Some(agent_id) => published_models_for_agent(db, agent_id)?,
        None => published_models(db)?,
    };
    let data: Vec<serde_json::Value> = models
        .into_iter()
        .map(|model| {
            serde_json::json!({
                "id": model.id,
                "object": "model",
                "created": now,
                "owned_by": "cc-switch",
            })
        })
        .collect();
    Ok(serde_json::json!({ "object": "list", "data": data }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gateway::types::{AccountRoutePolicy, GatewayGroup, ModelRoutePolicy, StageMode};

    #[test]
    fn catalogue_contains_only_enabled_models_and_groups() {
        let db = Database::memory().unwrap();
        let now = chrono::Utc::now().timestamp();
        for (id, enabled) in [("m1", true), ("m2", false)] {
            db.gateway_upsert_model(&GatewayModel {
                id: id.into(),
                client_id: format!("{id}-client"),
                display_name: id.into(),
                family: None,
                context_window: None,
                max_output_tokens: None,
                input_modalities: vec![],
                reasoning_levels: vec![],
                default_reasoning_level: None,
                aliases: vec![],
                enabled,
                created_at: now,
                updated_at: now,
            })
            .unwrap();
        }
        db.gateway_upsert_group(&GatewayGroup {
            id: "g".into(),
            client_id: "group-client".into(),
            name: "Group".into(),
            description: None,
            default_model_id: None,
            role_mapping: Default::default(),
            gateway_policy: Default::default(),
            model_policy: ModelRoutePolicy::default(),
            account_policy: AccountRoutePolicy::default(),
            stage_mode: StageMode::Separate,
            auto_generated: false,
            source_model_id: None,
            enabled: true,
            created_at: now,
            updated_at: now,
        })
        .unwrap();
        let models = published_models(&db).unwrap();
        let ids: Vec<&str> = models.iter().map(|model| model.id.as_str()).collect();
        assert_eq!(ids, ["m1-client", "group-client"]);
    }

    #[test]
    fn duplicate_display_names_are_published_once_per_agent() {
        let db = Database::memory().unwrap();
        let now = chrono::Utc::now().timestamp();
        for id in ["m1", "m2"] {
            db.gateway_upsert_model(&GatewayModel {
                id: id.into(),
                client_id: format!("{id}-client"),
                display_name: "DeepSeek-V4.1-Flash".into(),
                family: None,
                context_window: None,
                max_output_tokens: None,
                input_modalities: vec![],
                reasoning_levels: vec![],
                default_reasoning_level: None,
                aliases: vec![],
                enabled: true,
                created_at: now,
                updated_at: now,
            })
            .unwrap();
        }
        db.gateway_upsert_provider(&crate::gateway::types::GatewayProvider {
            id: "p".into(),
            name: "Provider".into(),
            protocol: crate::gateway::types::UpstreamProtocol::AnthropicMessages,
            base_url: "https://example.test".into(),
            headers: Default::default(),
            proxy_url: None,
            extra_body: serde_json::json!({}),
            enabled: true,
            source_kind: None,
            source_ref: None,
            source_fingerprint: None,
            created_at: now,
            updated_at: now,
        })
        .unwrap();
        for id in ["m1", "m2"] {
            db.gateway_upsert_offering(&crate::gateway::types::GatewayOffering {
                id: format!("offering-{id}"),
                provider_id: "p".into(),
                model_id: id.into(),
                upstream_model: id.into(),
                protocol_override: None,
                enabled: true,
                context_window_override: None,
                input_modalities_override: None,
                reasoning_levels_override: None,
                created_at: now,
                updated_at: now,
            })
            .unwrap();
        }
        db.gateway_upsert_group(&GatewayGroup {
            id: "g".into(),
            client_id: "gateway".into(),
            name: "Gateway".into(),
            description: None,
            default_model_id: None,
            role_mapping: Default::default(),
            gateway_policy: Default::default(),
            model_policy: ModelRoutePolicy::default(),
            account_policy: AccountRoutePolicy::default(),
            stage_mode: StageMode::Separate,
            auto_generated: false,
            source_model_id: None,
            enabled: true,
            created_at: now,
            updated_at: now,
        })
        .unwrap();
        for (index, model_id) in ["m1", "m2"].into_iter().enumerate() {
            let group_model_id = format!("gm-{model_id}");
            db.gateway_upsert_group_model(&crate::gateway::types::GatewayGroupModel {
                id: group_model_id.clone(),
                group_id: "g".into(),
                model_id: model_id.into(),
                priority: index as i64,
                weight: 1,
                enabled: true,
                model_policy: ModelRoutePolicy::default(),
                created_at: now,
                updated_at: now,
            })
            .unwrap();
            db.gateway_set_group_member(&crate::gateway::types::GatewayGroupMember {
                id: format!("member-{model_id}"),
                group_id: "g".into(),
                group_model_id: Some(group_model_id),
                offering_id: format!("offering-{model_id}"),
                priority: index as i64,
                weight: 1,
                enabled: true,
                account_policy_override: None,
                created_at: now,
                updated_at: now,
            })
            .unwrap();
        }
        db.gateway_upsert_agent_route(&crate::gateway::types::GatewayAgentRoute {
            agent_id: "claude".into(),
            display_name: "Claude Code".into(),
            default_group_id: Some("g".into()),
            default_model_id: None,
            allowed_group_ids: vec!["g".into()],
            enabled: true,
            updated_at: now,
        })
        .unwrap();

        let published = published_models_for_agent(&db, "claude").unwrap();
        assert_eq!(
            published
                .iter()
                .filter(|model| model.display_name == "DeepSeek-V4.1-Flash")
                .count(),
            1
        );
    }

    #[test]
    fn standard_names_are_distinct_when_case_differs() {
        let db = Database::memory().unwrap();
        let now = chrono::Utc::now().timestamp();
        for (id, name) in [("upper", "Kimi-k3"), ("lower", "kimi-k3")] {
            db.gateway_upsert_model(&GatewayModel {
                id: id.into(),
                client_id: format!("{id}-client"),
                display_name: name.into(),
                family: None,
                context_window: None,
                max_output_tokens: None,
                input_modalities: vec![],
                reasoning_levels: vec![],
                default_reasoning_level: None,
                aliases: vec![],
                enabled: true,
                created_at: now,
                updated_at: now,
            })
            .unwrap();
        }
        db.gateway_upsert_provider(&crate::gateway::types::GatewayProvider {
            id: "p".into(),
            name: "Provider".into(),
            protocol: crate::gateway::types::UpstreamProtocol::AnthropicMessages,
            base_url: "https://example.test".into(),
            headers: Default::default(),
            proxy_url: None,
            extra_body: serde_json::json!({}),
            enabled: true,
            source_kind: None,
            source_ref: None,
            source_fingerprint: None,
            created_at: now,
            updated_at: now,
        })
        .unwrap();
        for id in ["upper", "lower"] {
            db.gateway_upsert_offering(&crate::gateway::types::GatewayOffering {
                id: format!("offering-{id}"),
                provider_id: "p".into(),
                model_id: id.into(),
                upstream_model: id.into(),
                protocol_override: None,
                enabled: true,
                context_window_override: None,
                input_modalities_override: None,
                reasoning_levels_override: None,
                created_at: now,
                updated_at: now,
            })
            .unwrap();
        }
        db.gateway_upsert_group(&GatewayGroup {
            id: "g".into(),
            client_id: "gateway".into(),
            name: "Gateway".into(),
            description: None,
            default_model_id: None,
            role_mapping: Default::default(),
            gateway_policy: Default::default(),
            model_policy: ModelRoutePolicy::default(),
            account_policy: AccountRoutePolicy::default(),
            stage_mode: StageMode::Separate,
            auto_generated: false,
            source_model_id: None,
            enabled: true,
            created_at: now,
            updated_at: now,
        })
        .unwrap();
        for (index, id) in ["upper", "lower"].into_iter().enumerate() {
            let group_model_id = format!("gm-{id}");
            db.gateway_upsert_group_model(&crate::gateway::types::GatewayGroupModel {
                id: group_model_id.clone(),
                group_id: "g".into(),
                model_id: id.into(),
                priority: index as i64,
                weight: 1,
                enabled: true,
                model_policy: ModelRoutePolicy::default(),
                created_at: now,
                updated_at: now,
            })
            .unwrap();
            db.gateway_set_group_member(&crate::gateway::types::GatewayGroupMember {
                id: format!("member-{id}"),
                group_id: "g".into(),
                group_model_id: Some(group_model_id),
                offering_id: format!("offering-{id}"),
                priority: index as i64,
                weight: 1,
                enabled: true,
                account_policy_override: None,
                created_at: now,
                updated_at: now,
            })
            .unwrap();
        }
        db.gateway_upsert_agent_route(&crate::gateway::types::GatewayAgentRoute {
            agent_id: "claude".into(),
            display_name: "Claude Code".into(),
            default_group_id: Some("g".into()),
            default_model_id: None,
            allowed_group_ids: vec!["g".into()],
            enabled: true,
            updated_at: now,
        })
        .unwrap();

        let names: Vec<String> = published_models_for_agent(&db, "claude")
            .unwrap()
            .into_iter()
            .map(|model| model.display_name)
            .filter(|name| name.to_lowercase() == "kimi-k3")
            .collect();
        assert_eq!(names.len(), 2, "大小写不同必须发布成两个标准模型");
    }

    #[test]
    fn agent_catalog_sorts_model_names_ascending_after_auto_group() {
        let db = Database::memory().unwrap();
        let now = chrono::Utc::now().timestamp();
        for (id, name) in [("z", "Zulu"), ("a", "Alpha"), ("b", "Beta")] {
            db.gateway_upsert_model(&GatewayModel {
                id: id.into(),
                client_id: format!("{id}-client"),
                display_name: name.into(),
                family: None,
                context_window: None,
                max_output_tokens: None,
                input_modalities: vec![],
                reasoning_levels: vec![],
                default_reasoning_level: None,
                aliases: vec![],
                enabled: true,
                created_at: now,
                updated_at: now,
            })
            .unwrap();
        }
        db.gateway_upsert_provider(&crate::gateway::types::GatewayProvider {
            id: "p".into(),
            name: "Provider".into(),
            protocol: crate::gateway::types::UpstreamProtocol::AnthropicMessages,
            base_url: "https://example.test".into(),
            headers: Default::default(),
            proxy_url: None,
            extra_body: serde_json::json!({}),
            enabled: true,
            source_kind: None,
            source_ref: None,
            source_fingerprint: None,
            created_at: now,
            updated_at: now,
        })
        .unwrap();
        db.gateway_upsert_group(&GatewayGroup {
            id: "g".into(),
            client_id: "gateway".into(),
            name: "Gateway".into(),
            description: None,
            default_model_id: None,
            role_mapping: Default::default(),
            gateway_policy: Default::default(),
            model_policy: ModelRoutePolicy::default(),
            account_policy: AccountRoutePolicy::default(),
            stage_mode: StageMode::Separate,
            auto_generated: false,
            source_model_id: None,
            enabled: true,
            created_at: now,
            updated_at: now,
        })
        .unwrap();
        for (index, id) in ["z", "a", "b"].into_iter().enumerate() {
            db.gateway_upsert_offering(&crate::gateway::types::GatewayOffering {
                id: format!("offering-{id}"),
                provider_id: "p".into(),
                model_id: id.into(),
                upstream_model: id.into(),
                protocol_override: None,
                enabled: true,
                context_window_override: None,
                input_modalities_override: None,
                reasoning_levels_override: None,
                created_at: now,
                updated_at: now,
            })
            .unwrap();
            db.gateway_upsert_group_model(&crate::gateway::types::GatewayGroupModel {
                id: format!("gm-{id}"),
                group_id: "g".into(),
                model_id: id.into(),
                priority: index as i64,
                weight: 1,
                enabled: true,
                model_policy: ModelRoutePolicy::default(),
                created_at: now,
                updated_at: now,
            })
            .unwrap();
            db.gateway_set_group_member(&crate::gateway::types::GatewayGroupMember {
                id: format!("member-{id}"),
                group_id: "g".into(),
                group_model_id: Some(format!("gm-{id}")),
                offering_id: format!("offering-{id}"),
                priority: index as i64,
                weight: 1,
                enabled: true,
                account_policy_override: None,
                created_at: now,
                updated_at: now,
            })
            .unwrap();
        }
        db.gateway_upsert_agent_route(&crate::gateway::types::GatewayAgentRoute {
            agent_id: "claude".into(),
            display_name: "Claude Code".into(),
            default_group_id: Some("g".into()),
            default_model_id: None,
            allowed_group_ids: vec!["g".into()],
            enabled: true,
            updated_at: now,
        })
        .unwrap();

        let models = published_models_for_agent(&db, "claude").unwrap();
        let names: Vec<&str> = models
            .iter()
            .map(|model| model.display_name.as_str())
            .collect();
        assert_eq!(names, ["Gateway", "Alpha", "Beta", "Zulu"]);
    }

    #[test]
    fn claude_and_openai_shapes_have_their_own_envelopes() {
        let db = Database::memory().unwrap();
        let claude = claude_models_response_for_agent(&db, None).unwrap();
        assert!(claude.get("data").is_some());
        let openai = openai_models_response_for_agent(&db, None).unwrap();
        assert_eq!(openai["object"], "list");
    }
}
