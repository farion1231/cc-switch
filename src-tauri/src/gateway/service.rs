//! 网关目录快照和请求规划入口。
//!
//! 这里把数据库里的组、成员、offering、模型、供应商和账号状态读成不可变快照，
//! 再交给 `planner::plan`。规划过程不写库、不发请求；执行器只消费返回的计划。

use crate::database::Database;
use crate::error::AppError;
use crate::gateway::types::{
    GatewayAccountSnapshot, GatewayAgentRoute, GatewayGroupSnapshot, GatewayMemberSnapshot,
};

fn now_ts() -> i64 {
    chrono::Utc::now().timestamp()
}

/// 按组 id 或客户端 id 找组。先认 id，再认 `client_id`。
pub fn find_group(
    db: &Database,
    group_ref: &str,
) -> Result<Option<crate::gateway::types::GatewayGroup>, AppError> {
    let groups = db.gateway_list_groups()?;
    Ok(groups
        .into_iter()
        .find(|group| group.id == group_ref || group.client_id == group_ref))
}

/// 读取一个组的完整规划快照。
pub fn load_group_snapshot(
    db: &Database,
    group: crate::gateway::types::GatewayGroup,
) -> Result<GatewayGroupSnapshot, AppError> {
    let providers = db.gateway_list_providers()?;
    let models = db.gateway_list_models()?;
    let offerings = db.gateway_list_offerings()?;
    let accounts = db.gateway_list_accounts()?;
    let members = db.gateway_list_group_members(&group.id)?;
    let mut snapshots = Vec::new();
    for member in members {
        let Some(offering) = offerings
            .iter()
            .find(|offering| offering.id == member.offering_id)
        else {
            continue;
        };
        let Some(provider) = providers
            .iter()
            .find(|provider| provider.id == offering.provider_id)
        else {
            continue;
        };
        let Some(model) = models.iter().find(|model| model.id == offering.model_id) else {
            continue;
        };
        let mut account_snapshots = Vec::new();
        for account in accounts
            .iter()
            .filter(|account| account.provider_id == provider.id)
        {
            let state = db
                .gateway_get_account_state(&account.id)?
                .unwrap_or_else(|| crate::gateway::types::GatewayAccountState {
                    account_id: account.id.clone(),
                    updated_at: now_ts(),
                    ..Default::default()
                });
            account_snapshots.push(GatewayAccountSnapshot {
                account: account.clone(),
                state,
                latency_p95_ms: None,
                cost_usd: None,
                active_concurrency: 0,
                rpm_used: 0,
                quota_percent: None,
            });
        }
        snapshots.push(GatewayMemberSnapshot {
            member,
            offering: offering.clone(),
            provider: provider.clone(),
            model: model.clone(),
            accounts: account_snapshots,
        });
    }
    Ok(GatewayGroupSnapshot {
        group,
        members: snapshots,
    })
}

/// 解析 Agent 默认组，或请求指定的组引用。
pub fn resolve_agent_group(
    db: &Database,
    agent_id: &str,
    requested_group: Option<&str>,
) -> Result<Option<(GatewayAgentRoute, crate::gateway::types::GatewayGroup)>, AppError> {
    let route = db.gateway_get_agent_route(agent_id)?;
    let group_ref = requested_group.map(str::to_string).or_else(|| {
        route
            .as_ref()
            .and_then(|route| route.default_group_id.clone())
    });
    let Some(group_ref) = group_ref else {
        return Ok(None);
    };
    let Some(group) = find_group(db, &group_ref)? else {
        return Ok(None);
    };
    let route = route.unwrap_or_else(|| GatewayAgentRoute {
        agent_id: agent_id.to_string(),
        display_name: agent_id.to_string(),
        default_group_id: Some(group.id.clone()),
        default_model_id: None,
        allowed_group_ids: vec![group.id.clone()],
        enabled: true,
        updated_at: now_ts(),
    });
    Ok(Some((route, group)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gateway::planner;
    use crate::gateway::types::GatewayPlanInput;
    use crate::gateway::types::{
        AccountRoutePolicy, GatewayAccount, GatewayAgentRoute, GatewayCredentialKind, GatewayGroup,
        GatewayGroupMember, GatewayModel, GatewayOffering, GatewayProvider, ModelRoutePolicy,
        StageMode, UpstreamProtocol,
    };
    use serde_json::json;
    use std::collections::BTreeMap;

    fn seed(db: &Database) {
        let now = now_ts();
        db.gateway_upsert_provider(&GatewayProvider {
            id: "p".into(),
            name: "Provider".into(),
            protocol: UpstreamProtocol::AnthropicMessages,
            base_url: "https://example.test".into(),
            headers: BTreeMap::new(),
            proxy_url: None,
            extra_body: json!({}),
            enabled: true,
            source_kind: None,
            source_ref: None,
            source_fingerprint: None,
            created_at: now,
            updated_at: now,
        })
        .unwrap();
        db.gateway_upsert_model(&GatewayModel {
            id: "m".into(),
            client_id: "model-client".into(),
            display_name: "Model".into(),
            family: None,
            context_window: Some(100_000),
            max_output_tokens: Some(8_000),
            input_modalities: vec!["text".into()],
            reasoning_levels: vec![],
            default_reasoning_level: None,
            aliases: vec![],
            enabled: true,
            created_at: now,
            updated_at: now,
        })
        .unwrap();
        db.gateway_upsert_offering(&GatewayOffering {
            id: "o".into(),
            provider_id: "p".into(),
            model_id: "m".into(),
            upstream_model: "upstream".into(),
            protocol_override: None,
            enabled: true,
            context_window_override: None,
            input_modalities_override: None,
            reasoning_levels_override: None,
            created_at: now,
            updated_at: now,
        })
        .unwrap();
        db.gateway_upsert_account(&GatewayAccount {
            id: "a".into(),
            provider_id: "p".into(),
            label: "Account".into(),
            kind: GatewayCredentialKind::ApiKey,
            credential_key: "cred".into(),
            auth_provider: None,
            managed_account_id: None,
            enabled: true,
            weight: 1,
            draining: false,
            source_kind: None,
            source_ref: None,
            source_fingerprint: None,
            created_at: now,
            updated_at: now,
        })
        .unwrap();
        db.gateway_upsert_group(&GatewayGroup {
            id: "g".into(),
            client_id: "coding".into(),
            name: "Coding".into(),
            description: None,
            default_model_id: Some("m".into()),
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
        db.gateway_set_group_member(&GatewayGroupMember {
            id: "gm".into(),
            group_id: "g".into(),
            offering_id: "o".into(),
            priority: 0,
            weight: 1,
            enabled: true,
            account_policy_override: None,
            created_at: now,
            updated_at: now,
        })
        .unwrap();
        db.gateway_upsert_agent_route(&GatewayAgentRoute {
            agent_id: "claude".into(),
            display_name: "Claude Code".into(),
            default_group_id: Some("g".into()),
            default_model_id: None,
            allowed_group_ids: vec!["g".into()],
            enabled: true,
            updated_at: now,
        })
        .unwrap();
    }

    #[test]
    fn resolves_group_by_client_id_and_plans_an_attempt() {
        let db = Database::memory().unwrap();
        seed(&db);
        let group = find_group(&db, "coding").unwrap().unwrap();
        let snapshot = load_group_snapshot(&db, group).unwrap();
        let plan = planner::plan(
            &GatewayPlanInput {
                app: "claude".into(),
                agent_id: "claude".into(),
                group_id: snapshot.group.id.clone(),
                requested_model: "coding".into(),
                session_id: "session".into(),
                request_tokens: None,
                has_images: false,
                reasoning_effort: None,
                now: now_ts(),
            },
            &snapshot,
        );
        assert_eq!(plan.trace.group_id, "g");
        assert_eq!(plan.attempts.len(), 1);
        assert_eq!(plan.attempts[0].account_id, "a");
        assert_eq!(plan.attempts[0].upstream_model, "upstream");
    }

    #[test]
    fn missing_group_returns_none_not_a_default() {
        let db = Database::memory().unwrap();
        seed(&db);
        assert!(find_group(&db, "does-not-exist").unwrap().is_none());
        assert!(resolve_agent_group(&db, "claude", Some("does-not-exist"))
            .unwrap()
            .is_none());
    }
}
