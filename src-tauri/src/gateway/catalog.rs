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

/// Anthropic Messages 的模型发现形状。Claude Code 用 `GET /v1/models` 读取。
pub fn claude_models_response(db: &Database) -> Result<serde_json::Value, AppError> {
    let data: Vec<serde_json::Value> = published_models(db)?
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

/// OpenAI / Codex 的模型列表形状。
pub fn openai_models_response(db: &Database) -> Result<serde_json::Value, AppError> {
    let now = chrono::Utc::now().timestamp();
    let data: Vec<serde_json::Value> = published_models(db)?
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
    fn claude_and_openai_shapes_have_their_own_envelopes() {
        let db = Database::memory().unwrap();
        let claude = claude_models_response(&db).unwrap();
        assert!(claude.get("data").is_some());
        let openai = openai_models_response(&db).unwrap();
        assert_eq!(openai["object"], "list");
    }
}
