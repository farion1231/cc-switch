//! 网关目录快照和请求规划入口。
//!
//! 这里把数据库里的组、成员、offering、模型、供应商和账号状态读成不可变快照，
//! 再交给 `planner::plan`。规划过程不写库、不发请求；执行器只消费返回的计划。

use crate::database::Database;
use crate::error::AppError;
use crate::gateway::types::{
    GatewayAccountSnapshot, GatewayAgentRoute, GatewayGroupMember, GatewayGroupModel,
    GatewayGroupSnapshot, GatewayMemberSnapshot,
};

fn now_ts() -> i64 {
    chrono::Utc::now().timestamp()
}

/// 把授权中心的一个托管账号同步为网关账号引用。
///
/// 只记录引用，不复制令牌；账号实体仍由授权中心管理。删除账号时只停用引用，保住历史
/// trace 的关联。
pub fn sync_managed_account(
    db: &Database,
    auth_provider: &str,
    account_id: &str,
    label: &str,
    enabled: bool,
) -> Result<(), AppError> {
    let provider_name = match auth_provider {
        "claude_official" => "Claude 官方账号",
        "codex_oauth" => "ChatGPT / Codex 订阅",
        "github_copilot" => "GitHub Copilot",
        "xai_oauth" => "xAI / Grok",
        _ => auth_provider,
    };
    let base_url = match auth_provider {
        "claude_official" => "https://api.anthropic.com",
        "codex_oauth" => "https://chatgpt.com/backend-api/codex",
        "github_copilot" => "https://api.githubcopilot.com",
        "xai_oauth" => "https://api.x.ai/v1",
        _ => "",
    };
    let protocol = match auth_provider {
        "claude_official" => crate::gateway::types::UpstreamProtocol::AnthropicMessages,
        _ => crate::gateway::types::UpstreamProtocol::OpenAiResponses,
    };
    let now = now_ts();
    let providers = db.gateway_list_providers()?;
    // 同上游已经由 Agent 卡片同步成一行时，授权中心的账号挂到那一行，
    // 不再另建 auth-* 供应商，避免共享池出现两张同地址的卡。
    let canonical = providers
        .iter()
        .find(|provider| {
            !provider.base_url.trim().is_empty()
                && provider
                    .base_url
                    .trim_end_matches('/')
                    .eq_ignore_ascii_case(base_url.trim_end_matches('/'))
        })
        .or_else(|| {
            providers
                .iter()
                .find(|provider| provider.name.eq_ignore_ascii_case(provider_name))
        });
    let provider_id = canonical
        .map(|provider| provider.id.clone())
        .unwrap_or_else(|| format!("auth-{auth_provider}"));
    if canonical.is_none() && !providers.iter().any(|provider| provider.id == provider_id) {
        db.gateway_upsert_provider(&crate::gateway::types::GatewayProvider {
            id: provider_id.clone(),
            name: provider_name.to_string(),
            protocol,
            base_url: base_url.to_string(),
            headers: Default::default(),
            proxy_url: None,
            extra_body: serde_json::json!({}),
            enabled: true,
            source_kind: Some("auth_center".into()),
            source_ref: Some(auth_provider.to_string()),
            source_fingerprint: None,
            created_at: now,
            updated_at: now,
        })?;
    }
    let accounts = db.gateway_list_accounts()?;
    let existing = accounts.iter().find(|account| {
        account.managed_account_id.as_deref() == Some(account_id)
            && account.auth_provider.as_deref() == Some(auth_provider)
    });
    // 托管账号可能已经作为 Agent 卡片的来源账号挂在同一供应商下。
    // 复用那一行，不再新增第二行；之后的续期/停用都落在原记录上。
    let reused = accounts.iter().find(|account| {
        account.provider_id == provider_id
            && account.managed_account_id.as_deref() == Some(account_id)
    });
    let id = existing
        .or(reused)
        .map(|account| account.id.clone())
        .unwrap_or_else(|| format!("auth-{auth_provider}-{account_id}"));
    let credential_key = existing
        .or(reused)
        .map(|account| account.credential_key.clone())
        .unwrap_or_else(|| format!("managed-{auth_provider}-{account_id}"));
    let kind = match auth_provider {
        "claude_official" => crate::gateway::types::GatewayCredentialKind::ClaudeOauth,
        "codex_oauth" => crate::gateway::types::GatewayCredentialKind::CodexOauth,
        "github_copilot" => crate::gateway::types::GatewayCredentialKind::Copilot,
        "xai_oauth" => crate::gateway::types::GatewayCredentialKind::XaiOauth,
        _ => crate::gateway::types::GatewayCredentialKind::ApiKey,
    };
    db.gateway_upsert_account(&crate::gateway::types::GatewayAccount {
        id,
        provider_id,
        label: label.to_string(),
        kind,
        credential_key,
        auth_provider: Some(auth_provider.to_string()),
        managed_account_id: Some(account_id.to_string()),
        enabled,
        weight: existing
            .or(reused)
            .map(|account| account.weight)
            .unwrap_or(1),
        priority: existing
            .or(reused)
            .map(|account| account.priority)
            .unwrap_or(0),
        draining: false,
        source_kind: existing
            .or(reused)
            .and_then(|account| account.source_kind.clone())
            .or_else(|| Some("auth_center".into())),
        source_ref: existing
            .or(reused)
            .and_then(|account| account.source_ref.clone())
            .or_else(|| Some(format!("{auth_provider}:{account_id}"))),
        source_fingerprint: existing
            .or(reused)
            .and_then(|account| account.source_fingerprint.clone()),
        created_at: existing
            .or(reused)
            .map(|account| account.created_at)
            .unwrap_or(now),
        updated_at: now,
    })?;
    Ok(())
}

/// 用授权中心的当前账号表刷新网关引用：新增/更新现有账号，停用已不存在的账号。
///
/// 该函数幂等；不读取也不保存令牌。
pub fn sync_managed_accounts(
    db: &Database,
    auth_provider: &str,
    accounts: &[(String, String, bool)],
) -> Result<(), AppError> {
    for (id, label, enabled) in accounts {
        sync_managed_account(db, auth_provider, id, label, *enabled)?;
    }
    let present: std::collections::HashSet<&str> =
        accounts.iter().map(|(id, _, _)| id.as_str()).collect();
    for existing in db.gateway_list_accounts()? {
        if existing.auth_provider.as_deref() != Some(auth_provider) {
            continue;
        }
        let Some(managed_id) = existing.managed_account_id.as_deref() else {
            continue;
        };
        if !present.contains(managed_id) && existing.enabled {
            disable_managed_account(db, auth_provider, managed_id)?;
        }
    }
    Ok(())
}

/// 账号从授权中心删除：只停用引用并标记需要重新登录，不删除 provider/offering。
pub fn disable_managed_account(
    db: &Database,
    auth_provider: &str,
    account_id: &str,
) -> Result<(), AppError> {
    let accounts = db.gateway_list_accounts()?;
    let Some(account) = accounts.iter().find(|account| {
        account.managed_account_id.as_deref() == Some(account_id)
            && account.auth_provider.as_deref() == Some(auth_provider)
    }) else {
        return Ok(());
    };
    db.gateway_upsert_account(&crate::gateway::types::GatewayAccount {
        enabled: false,
        ..account.clone()
    })?;
    db.gateway_set_account_state(&crate::gateway::types::GatewayAccountState {
        account_id: account.id.clone(),
        needs_reauth: true,
        updated_at: now_ts(),
        ..crate::gateway::types::GatewayAccountState::default()
    })?;
    Ok(())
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
    let group_models = db.gateway_list_group_models(&group.id)?;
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
        group_models,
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

/// 为一个路由组独立启用或停用某个供应商，并把该供应商的 offering 同步为该组的
/// 组内模型与成员。只改当前组，不触碰共享组或其他组。
pub fn set_group_provider(
    db: &Database,
    group_id: &str,
    provider_id: &str,
    enabled: bool,
) -> Result<(), AppError> {
    let group = db
        .gateway_list_groups()?
        .into_iter()
        .find(|group| group.id == group_id)
        .ok_or_else(|| AppError::InvalidInput("路由组不存在".into()))?;
    let offerings: Vec<_> = db
        .gateway_list_offerings()?
        .into_iter()
        .filter(|offering| offering.provider_id == provider_id && offering.enabled)
        .collect();
    if offerings.is_empty() {
        return Err(AppError::InvalidInput("该供应商没有可用模型映射".into()));
    }
    let now = chrono::Utc::now().timestamp();
    let existing_group_models = db.gateway_list_group_models(group_id)?;
    let all_models = db.gateway_list_models()?;
    let display_name = |model_id: &str| {
        all_models
            .iter()
            .find(|model| model.id == model_id)
            .map(|model| model.display_name.trim().to_string())
            .unwrap_or_else(|| model_id.to_string())
    };
    let mut group_model_by_name: std::collections::HashMap<String, String> = existing_group_models
        .iter()
        .map(|group_model| (display_name(&group_model.model_id), group_model.id.clone()))
        .collect();
    let existing_members = db.gateway_list_group_members(group_id)?;
    let provider_offering_ids: std::collections::HashSet<&str> = offerings
        .iter()
        .map(|offering| offering.id.as_str())
        .collect();
    if !enabled {
        for member in existing_members {
            let Some(offering) = db
                .gateway_list_offerings()?
                .into_iter()
                .find(|offering| offering.id == member.offering_id)
            else {
                continue;
            };
            if provider_offering_ids.contains(offering.id.as_str()) && member.enabled {
                db.gateway_set_group_member(&GatewayGroupMember {
                    enabled: false,
                    updated_at: now,
                    ..member
                })?;
            }
        }
        let active_members = db.gateway_list_group_members(group_id)?;
        for group_model in db.gateway_list_group_models(group_id)? {
            if !active_members.iter().any(|member| {
                member.enabled && member.group_model_id.as_deref() == Some(group_model.id.as_str())
            }) {
                db.gateway_delete_group_model(&group_model.id)?;
            }
        }
        return Ok(());
    }
    let first_priority = existing_members
        .iter()
        .filter(|member| member.enabled)
        .count() as i64;
    for (offset, offering) in offerings.into_iter().enumerate() {
        let priority = first_priority + offset as i64;
        let model_key = display_name(&offering.model_id);
        let group_model_id = if let Some(id) = group_model_by_name.get(&model_key).cloned() {
            id
        } else {
            let id = format!("{group_id}-model-{}", offering.model_id);
            db.gateway_upsert_group_model(&GatewayGroupModel {
                id: id.clone(),
                group_id: group_id.into(),
                model_id: offering.model_id.clone(),
                priority,
                weight: 1,
                enabled: true,
                model_policy: group.model_policy.clone(),
                created_at: now,
                updated_at: now,
            })?;
            group_model_by_name.insert(model_key, id.clone());
            id
        };
        let member_id = format!("{group_id}-member-{}", offering.id);
        let existing = existing_members
            .iter()
            .find(|member| member.id == member_id);
        db.gateway_set_group_member(&GatewayGroupMember {
            id: member_id,
            group_id: group_id.into(),
            group_model_id: Some(group_model_id),
            offering_id: offering.id.clone(),
            priority: existing.map(|member| member.priority).unwrap_or(priority),
            weight: existing.map(|member| member.weight).unwrap_or(1),
            enabled: true,
            account_policy_override: existing
                .and_then(|member| member.account_policy_override.clone()),
            created_at: existing.map(|member| member.created_at).unwrap_or(now),
            updated_at: now,
        })?;
    }
    Ok(())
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
            priority: 0,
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
        db.gateway_set_group_member(&GatewayGroupMember {
            id: "gm".into(),
            group_id: "g".into(),
            offering_id: "o".into(),
            priority: 0,
            weight: 1,
            enabled: true,
            group_model_id: None,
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
    fn group_provider_selection_is_scoped_to_one_group() {
        let db = Database::memory().unwrap();
        seed(&db);
        db.gateway_upsert_group(&GatewayGroup {
            id: "second".into(),
            client_id: "second".into(),
            name: "Second".into(),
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
            created_at: 1,
            updated_at: 1,
        })
        .unwrap();

        set_group_provider(&db, "second", "p", true).unwrap();

        assert_eq!(db.gateway_list_group_members("second").unwrap().len(), 1);
        assert_eq!(
            db.gateway_list_group_members("second")
                .unwrap()
                .iter()
                .filter(|member| member.enabled)
                .count(),
            1
        );
        assert_eq!(
            db.gateway_list_group_members("g")
                .unwrap()
                .iter()
                .filter(|member| member.enabled)
                .count(),
            1
        );

        set_group_provider(&db, "second", "p", false).unwrap();
        assert_eq!(
            db.gateway_list_group_members("second")
                .unwrap()
                .iter()
                .filter(|member| member.enabled)
                .count(),
            0
        );
        assert_eq!(
            db.gateway_list_group_members("g")
                .unwrap()
                .iter()
                .filter(|member| member.enabled)
                .count(),
            1
        );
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

#[cfg(test)]
mod managed_account_sync_tests {
    use super::*;

    #[test]
    fn auth_center_account_becomes_a_gateway_reference_without_a_token() {
        let db = Database::memory().unwrap();
        sync_managed_account(&db, "codex_oauth", "acct-1", "me@example", true).unwrap();
        let accounts = db.gateway_list_accounts().unwrap();
        assert_eq!(accounts.len(), 1);
        assert_eq!(accounts[0].managed_account_id.as_deref(), Some("acct-1"));
        assert_eq!(
            accounts[0].kind,
            crate::gateway::types::GatewayCredentialKind::CodexOauth
        );
        assert!(db
            .gateway_get_secret(&accounts[0].credential_key)
            .unwrap()
            .is_none());
        disable_managed_account(&db, "codex_oauth", "acct-1").unwrap();
        let disabled = db.gateway_list_accounts().unwrap();
        assert!(!disabled[0].enabled);
        assert!(
            db.gateway_get_account_state(&disabled[0].id)
                .unwrap()
                .unwrap()
                .needs_reauth
        );
    }

    #[test]
    fn resync_keeps_account_id_and_weight() {
        let db = Database::memory().unwrap();
        sync_managed_account(&db, "claude_official", "acct-1", "first", true).unwrap();
        let before = db.gateway_list_accounts().unwrap()[0].id.clone();
        sync_managed_account(&db, "claude_official", "acct-1", "renamed", true).unwrap();
        let after = db.gateway_list_accounts().unwrap();
        assert_eq!(after.len(), 1, "同一授权账号不能重复建引用");
        assert_eq!(after[0].id, before);
        assert_eq!(after[0].label, "renamed");
    }
}

#[cfg(test)]
mod managed_account_refresh_tests {
    use super::*;

    #[test]
    fn refresh_adds_new_and_disables_missing_accounts() {
        let db = Database::memory().unwrap();
        sync_managed_accounts(
            &db,
            "codex_oauth",
            &[
                ("a".into(), "A".into(), true),
                ("b".into(), "B".into(), true),
            ],
        )
        .unwrap();
        assert_eq!(db.gateway_list_accounts().unwrap().len(), 2);

        sync_managed_accounts(&db, "codex_oauth", &[("b".into(), "B2".into(), true)]).unwrap();
        let accounts = db.gateway_list_accounts().unwrap();
        let a = accounts
            .iter()
            .find(|account| account.managed_account_id.as_deref() == Some("a"))
            .unwrap();
        let b = accounts
            .iter()
            .find(|account| account.managed_account_id.as_deref() == Some("b"))
            .unwrap();
        assert!(!a.enabled, "removed auth account must be disabled");
        assert!(b.enabled);
        assert_eq!(b.label, "B2");
    }
}
