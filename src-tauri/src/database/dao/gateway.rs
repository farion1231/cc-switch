//! 网关目录与本机运行态的 SQLite 读写。
//!
//! 命令层和服务层只经过这里写表；凭据、令牌和账号冷却属于本机数据，不进入
//! WebDAV/S3 同步。

use super::json_column;
use crate::database::{lock_conn, Database};
use crate::error::AppError;
use crate::gateway::policy::{
    interleave_next_member_warning, validate_account_policy, validate_model_policy,
};
use crate::gateway::types::{
    GatewayAccount, GatewayAccountState, GatewayAgentRoute, GatewayGroup, GatewayGroupMember,
    GatewayGroupModel, GatewayKey, GatewayModel, GatewayOffering, GatewayProvider, StageMode,
    UpstreamProtocol,
};
use rusqlite::{params, Connection, OptionalExtension};

fn optional_json_column<T: serde::de::DeserializeOwned>(
    row: &rusqlite::Row<'_>,
    index: usize,
    entry: &str,
) -> rusqlite::Result<Option<T>> {
    let raw: Option<String> = row.get(index)?;
    raw.map(|text| {
        serde_json::from_str(&text).map_err(|error| {
            let column = row.as_ref().column_name(index).unwrap_or("?");
            rusqlite::Error::FromSqlConversionFailure(
                index,
                rusqlite::types::Type::Text,
                format!("{entry} 的 {column} 无法解析: {error}").into(),
            )
        })
    })
    .transpose()
}

fn encode_json<T: serde::Serialize>(value: &T) -> rusqlite::Result<String> {
    serde_json::to_string(value).map_err(|error| {
        rusqlite::Error::ToSqlConversionFailure(Box::new(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            error,
        )))
    })
}

fn protocol_string(protocol: UpstreamProtocol) -> &'static str {
    match protocol {
        UpstreamProtocol::AnthropicMessages => "anthropic_messages",
        UpstreamProtocol::OpenAiChat => "open_ai_chat",
        UpstreamProtocol::OpenAiResponses => "open_ai_responses",
        UpstreamProtocol::GeminiNative => "gemini_native",
    }
}

fn decode_protocol_text(raw: &str) -> rusqlite::Result<UpstreamProtocol> {
    match raw {
        "anthropic_messages" => Ok(UpstreamProtocol::AnthropicMessages),
        "open_ai_chat" => Ok(UpstreamProtocol::OpenAiChat),
        "open_ai_responses" => Ok(UpstreamProtocol::OpenAiResponses),
        "gemini_native" => Ok(UpstreamProtocol::GeminiNative),
        other => Err(rusqlite::Error::FromSqlConversionFailure(
            0,
            rusqlite::types::Type::Text,
            format!("未知的上游协议 {other}").into(),
        )),
    }
}

fn credential_string(kind: crate::gateway::types::GatewayCredentialKind) -> &'static str {
    match kind {
        crate::gateway::types::GatewayCredentialKind::ApiKey => "api_key",
        crate::gateway::types::GatewayCredentialKind::ClaudeOauth => "claude_oauth",
        crate::gateway::types::GatewayCredentialKind::CodexOauth => "codex_oauth",
        crate::gateway::types::GatewayCredentialKind::Copilot => "copilot",
        crate::gateway::types::GatewayCredentialKind::XaiOauth => "xai_oauth",
    }
}

fn decode_credential(raw: &str) -> rusqlite::Result<crate::gateway::types::GatewayCredentialKind> {
    use crate::gateway::types::GatewayCredentialKind as Kind;
    match raw {
        "api_key" => Ok(Kind::ApiKey),
        "claude_oauth" => Ok(Kind::ClaudeOauth),
        "codex_oauth" => Ok(Kind::CodexOauth),
        "copilot" => Ok(Kind::Copilot),
        "xai_oauth" => Ok(Kind::XaiOauth),
        other => Err(rusqlite::Error::FromSqlConversionFailure(
            0,
            rusqlite::types::Type::Text,
            format!("未知的凭据类型 {other}").into(),
        )),
    }
}

fn decode_stage_mode(raw: &str) -> rusqlite::Result<StageMode> {
    match raw {
        "separate" => Ok(StageMode::Separate),
        "interleave" => Ok(StageMode::Interleave),
        other => Err(rusqlite::Error::FromSqlConversionFailure(
            0,
            rusqlite::types::Type::Text,
            format!("未知的展开方式 {other}").into(),
        )),
    }
}

fn upsert_provider(conn: &Connection, provider: &GatewayProvider) -> Result<(), AppError> {
    conn.execute(
        "INSERT INTO gateway_providers (
            id, name, protocol, base_url, headers_json, proxy_url, extra_body_json, enabled,
            source_kind, source_ref, source_fingerprint, created_at, updated_at
         ) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13)
         ON CONFLICT(id) DO UPDATE SET
            name=excluded.name, protocol=excluded.protocol, base_url=excluded.base_url,
            headers_json=excluded.headers_json, proxy_url=excluded.proxy_url,
            extra_body_json=excluded.extra_body_json, enabled=excluded.enabled,
            source_kind=excluded.source_kind, source_ref=excluded.source_ref,
            source_fingerprint=excluded.source_fingerprint, updated_at=excluded.updated_at",
        params![
            provider.id,
            provider.name,
            protocol_string(provider.protocol),
            provider.base_url,
            encode_json(&provider.headers)?,
            provider.proxy_url,
            encode_json(&provider.extra_body)?,
            provider.enabled,
            provider.source_kind,
            provider.source_ref,
            provider.source_fingerprint,
            provider.created_at,
            provider.updated_at,
        ],
    )
    .map_err(|e| AppError::Database(e.to_string()))?;
    Ok(())
}

fn upsert_model(conn: &Connection, model: &GatewayModel) -> Result<(), AppError> {
    conn.execute(
        "INSERT INTO gateway_models (
            id, client_id, display_name, family, context_window, max_output_tokens,
            input_modalities_json, reasoning_levels_json, default_reasoning_level,
            aliases_json, enabled, created_at, updated_at
         ) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13)
         ON CONFLICT(id) DO UPDATE SET
            client_id=excluded.client_id, display_name=excluded.display_name,
            family=excluded.family, context_window=excluded.context_window,
            max_output_tokens=excluded.max_output_tokens,
            input_modalities_json=excluded.input_modalities_json,
            reasoning_levels_json=excluded.reasoning_levels_json,
            default_reasoning_level=excluded.default_reasoning_level,
            aliases_json=excluded.aliases_json, enabled=excluded.enabled,
            updated_at=excluded.updated_at",
        params![
            model.id,
            model.client_id,
            model.display_name,
            model.family,
            model.context_window,
            model.max_output_tokens,
            encode_json(&model.input_modalities)?,
            encode_json(&model.reasoning_levels)?,
            model.default_reasoning_level,
            encode_json(&model.aliases)?,
            model.enabled,
            model.created_at,
            model.updated_at,
        ],
    )
    .map_err(|e| AppError::Database(e.to_string()))?;
    Ok(())
}

fn upsert_offering(conn: &Connection, offering: &GatewayOffering) -> Result<(), AppError> {
    conn.execute(
        "INSERT INTO gateway_offerings (
            id, provider_id, model_id, upstream_model, protocol_override, enabled,
            context_window_override, input_modalities_override_json,
            reasoning_levels_override_json, created_at, updated_at
         ) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11)
         ON CONFLICT(id) DO UPDATE SET
            provider_id=excluded.provider_id, model_id=excluded.model_id,
            upstream_model=excluded.upstream_model, protocol_override=excluded.protocol_override,
            enabled=excluded.enabled, context_window_override=excluded.context_window_override,
            input_modalities_override_json=excluded.input_modalities_override_json,
            reasoning_levels_override_json=excluded.reasoning_levels_override_json,
            updated_at=excluded.updated_at",
        params![
            offering.id,
            offering.provider_id,
            offering.model_id,
            offering.upstream_model,
            offering.protocol_override.map(protocol_string),
            offering.enabled,
            offering.context_window_override,
            offering
                .input_modalities_override
                .as_ref()
                .map(encode_json)
                .transpose()?,
            offering
                .reasoning_levels_override
                .as_ref()
                .map(encode_json)
                .transpose()?,
            offering.created_at,
            offering.updated_at,
        ],
    )
    .map_err(|e| AppError::Database(e.to_string()))?;
    Ok(())
}

fn upsert_account(conn: &Connection, account: &GatewayAccount) -> Result<(), AppError> {
    conn.execute(
        "INSERT INTO gateway_accounts (
            id, provider_id, label, kind, credential_key, auth_provider, managed_account_id,
            enabled, weight, priority, draining, source_kind, source_ref, source_fingerprint,
            created_at, updated_at
         ) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16)
         ON CONFLICT(id) DO UPDATE SET
            provider_id=excluded.provider_id, label=excluded.label, kind=excluded.kind,
            credential_key=excluded.credential_key, auth_provider=excluded.auth_provider,
            managed_account_id=excluded.managed_account_id, enabled=excluded.enabled,
            weight=excluded.weight, priority=excluded.priority, draining=excluded.draining,
            source_kind=excluded.source_kind, source_ref=excluded.source_ref,
            source_fingerprint=excluded.source_fingerprint, updated_at=excluded.updated_at",
        params![
            account.id,
            account.provider_id,
            account.label,
            credential_string(account.kind),
            account.credential_key,
            account.auth_provider,
            account.managed_account_id,
            account.enabled,
            account.weight,
            account.priority,
            account.draining,
            account.source_kind,
            account.source_ref,
            account.source_fingerprint,
            account.created_at,
            account.updated_at,
        ],
    )
    .map_err(|e| AppError::Database(e.to_string()))?;
    Ok(())
}

impl Database {
    /// 共享池的供应商级开关。与模型映射分离：订阅供应商可以还没有 offering，
    /// 仍然能被选中并保持选中；重新同步来源也不会覆盖用户的手动选择。
    pub fn gateway_set_shared_provider_record(
        &self,
        provider_id: &str,
        enabled: bool,
    ) -> Result<(), AppError> {
        let conn = lock_conn!(self.conn);
        conn.execute(
            "INSERT INTO gateway_shared_providers (provider_id, enabled, updated_at)
             VALUES (?1, ?2, ?3)
             ON CONFLICT(provider_id) DO UPDATE SET
                enabled=excluded.enabled, updated_at=excluded.updated_at",
            params![provider_id, enabled, chrono::Utc::now().timestamp()],
        )
        .map_err(|e| AppError::Database(e.to_string()))?;
        Ok(())
    }

    pub fn gateway_shared_provider_records(&self) -> Result<Vec<String>, AppError> {
        let conn = lock_conn!(self.conn);
        let mut stmt = conn
            .prepare(
                "SELECT provider_id FROM gateway_shared_providers
                 WHERE enabled = 1 ORDER BY provider_id",
            )
            .map_err(|e| AppError::Database(e.to_string()))?;
        let rows = stmt
            .query_map([], |row| row.get::<_, String>(0))
            .map_err(|e| AppError::Database(e.to_string()))?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|e| AppError::Database(e.to_string()))
    }

    /// 读取单个供应商的共享开关；没有记录时返回 `None`（按首次同步处理）。
    pub fn gateway_shared_provider_enabled(
        &self,
        provider_id: &str,
    ) -> Result<Option<bool>, AppError> {
        let conn = lock_conn!(self.conn);
        conn.query_row(
            "SELECT enabled FROM gateway_shared_providers WHERE provider_id = ?1",
            params![provider_id],
            |row| row.get::<_, bool>(0),
        )
        .optional()
        .map_err(|e| AppError::Database(e.to_string()))
    }

    pub fn gateway_consolidate_shared_providers(&self) -> Result<(), AppError> {
        crate::gateway::import::consolidate_shared_providers(self)
    }

    pub fn gateway_upsert_provider(&self, provider: &GatewayProvider) -> Result<(), AppError> {
        let conn = lock_conn!(self.conn);
        upsert_provider(&conn, provider)
    }

    pub fn gateway_list_providers(&self) -> Result<Vec<GatewayProvider>, AppError> {
        let conn = lock_conn!(self.conn);
        let mut stmt = conn
            .prepare(
                "SELECT id, name, protocol, base_url, headers_json, proxy_url, extra_body_json,
                        enabled, source_kind, source_ref, source_fingerprint, created_at, updated_at
                 FROM gateway_providers ORDER BY updated_at DESC, id",
            )
            .map_err(|e| AppError::Database(e.to_string()))?;
        let rows = stmt
            .query_map([], |row| {
                Ok(GatewayProvider {
                    id: row.get(0)?,
                    name: row.get(1)?,
                    protocol: decode_protocol_text(&row.get::<_, String>(2)?)?,
                    base_url: row.get(3)?,
                    headers: json_column(row, 4, "gateway_providers")?,
                    proxy_url: row.get(5)?,
                    extra_body: json_column(row, 6, "gateway_providers")?,
                    enabled: row.get(7)?,
                    source_kind: row.get(8)?,
                    source_ref: row.get(9)?,
                    source_fingerprint: row.get(10)?,
                    created_at: row.get(11)?,
                    updated_at: row.get(12)?,
                })
            })
            .map_err(|e| AppError::Database(e.to_string()))?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|e| AppError::Database(e.to_string()))
    }

    pub fn gateway_upsert_model(&self, model: &GatewayModel) -> Result<(), AppError> {
        let conn = lock_conn!(self.conn);
        upsert_model(&conn, model)
    }

    pub fn gateway_list_models(&self) -> Result<Vec<GatewayModel>, AppError> {
        let conn = lock_conn!(self.conn);
        let mut stmt = conn
            .prepare(
                "SELECT id, client_id, display_name, family, context_window, max_output_tokens,
                        input_modalities_json, reasoning_levels_json, default_reasoning_level,
                        aliases_json, enabled, created_at, updated_at
                 FROM gateway_models ORDER BY display_name, id",
            )
            .map_err(|e| AppError::Database(e.to_string()))?;
        let rows = stmt
            .query_map([], |row| {
                Ok(GatewayModel {
                    id: row.get(0)?,
                    client_id: row.get(1)?,
                    display_name: row.get(2)?,
                    family: row.get(3)?,
                    context_window: row.get(4)?,
                    max_output_tokens: row.get(5)?,
                    input_modalities: json_column(row, 6, "gateway_models")?,
                    reasoning_levels: json_column(row, 7, "gateway_models")?,
                    default_reasoning_level: row.get(8)?,
                    aliases: json_column(row, 9, "gateway_models")?,
                    enabled: row.get(10)?,
                    created_at: row.get(11)?,
                    updated_at: row.get(12)?,
                })
            })
            .map_err(|e| AppError::Database(e.to_string()))?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|e| AppError::Database(e.to_string()))
    }

    pub fn gateway_upsert_offering(&self, offering: &GatewayOffering) -> Result<(), AppError> {
        let conn = lock_conn!(self.conn);
        upsert_offering(&conn, offering)
    }

    pub fn gateway_list_offerings(&self) -> Result<Vec<GatewayOffering>, AppError> {
        let conn = lock_conn!(self.conn);
        let mut stmt = conn
            .prepare(
                "SELECT id, provider_id, model_id, upstream_model, protocol_override, enabled,
                        context_window_override, input_modalities_override_json,
                        reasoning_levels_override_json, created_at, updated_at
                 FROM gateway_offerings ORDER BY provider_id, upstream_model",
            )
            .map_err(|e| AppError::Database(e.to_string()))?;
        let rows = stmt
            .query_map([], |row| {
                let protocol: Option<String> = row.get(4)?;
                Ok(GatewayOffering {
                    id: row.get(0)?,
                    provider_id: row.get(1)?,
                    model_id: row.get(2)?,
                    upstream_model: row.get(3)?,
                    protocol_override: protocol.as_deref().map(decode_protocol_text).transpose()?,
                    enabled: row.get(5)?,
                    context_window_override: row.get(6)?,
                    input_modalities_override: optional_json_column(row, 7, "gateway_offerings")?,
                    reasoning_levels_override: optional_json_column(row, 8, "gateway_offerings")?,
                    created_at: row.get(9)?,
                    updated_at: row.get(10)?,
                })
            })
            .map_err(|e| AppError::Database(e.to_string()))?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|e| AppError::Database(e.to_string()))
    }

    pub fn gateway_upsert_group(&self, group: &GatewayGroup) -> Result<(), AppError> {
        validate_model_policy(&group.gateway_policy)
            .map_err(|error| AppError::InvalidInput(format!("网关层策略无效: {error}")))?;
        validate_model_policy(&group.model_policy)
            .map_err(|error| AppError::InvalidInput(format!("模型层策略无效: {error}")))?;
        validate_account_policy(&group.account_policy)
            .map_err(|error| AppError::InvalidInput(format!("账号层策略无效: {error}")))?;
        if let Some(warning) =
            interleave_next_member_warning(group.stage_mode, &group.account_policy)
        {
            log::warn!("网关组 {}: {warning}", group.id);
        }
        let conn = lock_conn!(self.conn);
        conn.execute(
            "INSERT INTO gateway_groups (
                id, client_id, name, description, default_model_id, role_mapping_json,
                gateway_policy_json, model_policy_json, account_policy_json, stage_mode,
                auto_generated, source_model_id, enabled, created_at, updated_at
             ) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15)
             ON CONFLICT(id) DO UPDATE SET
                client_id=excluded.client_id, name=excluded.name, description=excluded.description,
                default_model_id=excluded.default_model_id,
                role_mapping_json=excluded.role_mapping_json,
                gateway_policy_json=excluded.gateway_policy_json,
                model_policy_json=excluded.model_policy_json,
                account_policy_json=excluded.account_policy_json, stage_mode=excluded.stage_mode,
                auto_generated=excluded.auto_generated, source_model_id=excluded.source_model_id,
                enabled=excluded.enabled, updated_at=excluded.updated_at",
            params![
                group.id,
                group.client_id,
                group.name,
                group.description,
                group.default_model_id,
                encode_json(&group.role_mapping)?,
                encode_json(&group.gateway_policy)?,
                encode_json(&group.model_policy)?,
                encode_json(&group.account_policy)?,
                match group.stage_mode {
                    StageMode::Separate => "separate",
                    StageMode::Interleave => "interleave",
                },
                group.auto_generated,
                group.source_model_id,
                group.enabled,
                group.created_at,
                group.updated_at,
            ],
        )
        .map_err(|e| AppError::Database(e.to_string()))?;
        Ok(())
    }

    pub fn gateway_list_groups(&self) -> Result<Vec<GatewayGroup>, AppError> {
        let conn = lock_conn!(self.conn);
        let mut stmt = conn
            .prepare(
                "SELECT id, client_id, name, description, default_model_id, role_mapping_json,
                        gateway_policy_json, model_policy_json, account_policy_json, stage_mode,
                        auto_generated, source_model_id, enabled, created_at, updated_at
                 FROM gateway_groups
                 ORDER BY COALESCE((SELECT sort_order FROM gateway_group_order o
                                    WHERE o.group_id = gateway_groups.id), 999999),
                          name, id",
            )
            .map_err(|e| AppError::Database(e.to_string()))?;
        let rows = stmt
            .query_map([], |row| {
                Ok(GatewayGroup {
                    id: row.get(0)?,
                    client_id: row.get(1)?,
                    name: row.get(2)?,
                    description: row.get(3)?,
                    default_model_id: row.get(4)?,
                    role_mapping: json_column(row, 5, "gateway_groups")?,
                    gateway_policy: json_column(row, 6, "gateway_groups")?,
                    model_policy: json_column(row, 7, "gateway_groups")?,
                    account_policy: json_column(row, 8, "gateway_groups")?,
                    stage_mode: decode_stage_mode(&row.get::<_, String>(9)?)?,
                    auto_generated: row.get(10)?,
                    source_model_id: row.get(11)?,
                    enabled: row.get(12)?,
                    created_at: row.get(13)?,
                    updated_at: row.get(14)?,
                })
            })
            .map_err(|e| AppError::Database(e.to_string()))?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|e| AppError::Database(e.to_string()))
    }

    pub fn gateway_upsert_group_model(
        &self,
        group_model: &GatewayGroupModel,
    ) -> Result<(), AppError> {
        validate_model_policy(&group_model.model_policy)
            .map_err(|error| AppError::InvalidInput(format!("模型层策略无效: {error}")))?;
        let conn = lock_conn!(self.conn);
        conn.execute(
            "INSERT INTO gateway_group_models (
                id, group_id, model_id, priority, weight, enabled, model_policy_json,
                created_at, updated_at
             ) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9)
             ON CONFLICT(group_id, model_id) DO UPDATE SET
                priority=excluded.priority, weight=excluded.weight, enabled=excluded.enabled,
                model_policy_json=excluded.model_policy_json, updated_at=excluded.updated_at",
            params![
                group_model.id,
                group_model.group_id,
                group_model.model_id,
                group_model.priority,
                group_model.weight,
                group_model.enabled,
                encode_json(&group_model.model_policy)?,
                group_model.created_at,
                group_model.updated_at,
            ],
        )
        .map_err(|e| AppError::Database(e.to_string()))?;
        Ok(())
    }

    pub fn gateway_list_group_models(
        &self,
        group_id: &str,
    ) -> Result<Vec<GatewayGroupModel>, AppError> {
        let conn = lock_conn!(self.conn);
        let mut stmt = conn
            .prepare(
                "SELECT id, group_id, model_id, priority, weight, enabled,
                        model_policy_json, created_at, updated_at
                 FROM gateway_group_models WHERE group_id = ?1 ORDER BY priority, id",
            )
            .map_err(|e| AppError::Database(e.to_string()))?;
        let rows = stmt
            .query_map(params![group_id], |row| {
                Ok(GatewayGroupModel {
                    id: row.get(0)?,
                    group_id: row.get(1)?,
                    model_id: row.get(2)?,
                    priority: row.get(3)?,
                    weight: row.get(4)?,
                    enabled: row.get(5)?,
                    model_policy: json_column(row, 6, "gateway_group_models")?,
                    created_at: row.get(7)?,
                    updated_at: row.get(8)?,
                })
            })
            .map_err(|e| AppError::Database(e.to_string()))?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|e| AppError::Database(e.to_string()))
    }

    pub fn gateway_delete_group_model(&self, id: &str) -> Result<(), AppError> {
        let conn = lock_conn!(self.conn);
        conn.execute(
            "DELETE FROM gateway_group_models WHERE id = ?1",
            params![id],
        )
        .map_err(|e| AppError::Database(e.to_string()))?;
        Ok(())
    }

    pub fn gateway_set_group_member(&self, member: &GatewayGroupMember) -> Result<(), AppError> {
        let conn = lock_conn!(self.conn);
        conn.execute(
            "INSERT INTO gateway_group_members (
                id, group_id, group_model_id, offering_id, priority, weight, enabled,
                account_policy_override_json, created_at, updated_at
             ) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)
             ON CONFLICT(group_id, offering_id) DO UPDATE SET
                group_model_id=excluded.group_model_id,
                priority=excluded.priority, weight=excluded.weight, enabled=excluded.enabled,
                account_policy_override_json=excluded.account_policy_override_json,
                updated_at=excluded.updated_at",
            params![
                member.id,
                member.group_id,
                member.group_model_id,
                member.offering_id,
                member.priority,
                member.weight,
                member.enabled,
                member
                    .account_policy_override
                    .as_ref()
                    .map(encode_json)
                    .transpose()?,
                member.created_at,
                member.updated_at,
            ],
        )
        .map_err(|e| AppError::Database(e.to_string()))?;
        Ok(())
    }

    pub fn gateway_list_group_members_by_offering(
        &self,
        offering_id: &str,
    ) -> Result<Vec<GatewayGroupMember>, AppError> {
        let conn = lock_conn!(self.conn);
        let mut stmt = conn
            .prepare(
                "SELECT id, group_id, group_model_id, offering_id, priority, weight, enabled,
                        account_policy_override_json, created_at, updated_at
                 FROM gateway_group_members WHERE offering_id = ?1",
            )
            .map_err(|e| AppError::Database(e.to_string()))?;
        let rows = stmt
            .query_map(params![offering_id], |row| {
                Ok(GatewayGroupMember {
                    id: row.get(0)?,
                    group_id: row.get(1)?,
                    group_model_id: row.get(2)?,
                    offering_id: row.get(3)?,
                    priority: row.get(4)?,
                    weight: row.get(5)?,
                    enabled: row.get(6)?,
                    account_policy_override: optional_json_column(row, 7, "gateway_group_members")?,
                    created_at: row.get(8)?,
                    updated_at: row.get(9)?,
                })
            })
            .map_err(|e| AppError::Database(e.to_string()))?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|e| AppError::Database(e.to_string()))
    }

    pub fn gateway_repoint_group_member(
        &self,
        id: &str,
        offering_id: &str,
    ) -> Result<(), AppError> {
        let conn = lock_conn!(self.conn);
        conn.execute(
            "UPDATE gateway_group_members SET offering_id = ?1, updated_at = ?2 WHERE id = ?3",
            params![offering_id, chrono::Utc::now().timestamp(), id],
        )
        .map_err(|e| AppError::Database(e.to_string()))?;
        Ok(())
    }

    pub fn gateway_delete_group_member(&self, id: &str) -> Result<(), AppError> {
        let conn = lock_conn!(self.conn);
        conn.execute(
            "DELETE FROM gateway_group_members WHERE id = ?1",
            params![id],
        )
        .map_err(|e| AppError::Database(e.to_string()))?;
        Ok(())
    }

    pub fn gateway_list_group_members(
        &self,
        group_id: &str,
    ) -> Result<Vec<GatewayGroupMember>, AppError> {
        let conn = lock_conn!(self.conn);
        let mut stmt = conn
            .prepare(
                "SELECT id, group_id, group_model_id, offering_id, priority, weight, enabled,
                        account_policy_override_json, created_at, updated_at
                 FROM gateway_group_members WHERE group_id = ?1 ORDER BY priority, id",
            )
            .map_err(|e| AppError::Database(e.to_string()))?;
        let rows = stmt
            .query_map(params![group_id], |row| {
                Ok(GatewayGroupMember {
                    id: row.get(0)?,
                    group_id: row.get(1)?,
                    group_model_id: row.get(2)?,
                    offering_id: row.get(3)?,
                    priority: row.get(4)?,
                    weight: row.get(5)?,
                    enabled: row.get(6)?,
                    account_policy_override: optional_json_column(row, 7, "gateway_group_members")?,
                    created_at: row.get(8)?,
                    updated_at: row.get(9)?,
                })
            })
            .map_err(|e| AppError::Database(e.to_string()))?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|e| AppError::Database(e.to_string()))
    }

    pub fn gateway_upsert_agent_route(&self, route: &GatewayAgentRoute) -> Result<(), AppError> {
        let conn = lock_conn!(self.conn);
        conn.execute(
            "INSERT INTO gateway_agent_routes (
                agent_id, display_name, default_group_id, default_model_id,
                allowed_group_ids_json, enabled, updated_at
             ) VALUES (?1,?2,?3,?4,?5,?6,?7)
             ON CONFLICT(agent_id) DO UPDATE SET
                display_name=excluded.display_name, default_group_id=excluded.default_group_id,
                default_model_id=excluded.default_model_id,
                allowed_group_ids_json=excluded.allowed_group_ids_json,
                enabled=excluded.enabled, updated_at=excluded.updated_at",
            params![
                route.agent_id,
                route.display_name,
                route.default_group_id,
                route.default_model_id,
                encode_json(&route.allowed_group_ids)?,
                route.enabled,
                route.updated_at,
            ],
        )
        .map_err(|e| AppError::Database(e.to_string()))?;
        Ok(())
    }

    pub fn gateway_get_agent_route(
        &self,
        agent_id: &str,
    ) -> Result<Option<GatewayAgentRoute>, AppError> {
        let conn = lock_conn!(self.conn);
        conn.query_row(
            "SELECT agent_id, display_name, default_group_id, default_model_id,
                    allowed_group_ids_json, enabled, updated_at
             FROM gateway_agent_routes WHERE agent_id = ?1",
            params![agent_id],
            |row| {
                Ok(GatewayAgentRoute {
                    agent_id: row.get(0)?,
                    display_name: row.get(1)?,
                    default_group_id: row.get(2)?,
                    default_model_id: row.get(3)?,
                    allowed_group_ids: json_column(row, 4, "gateway_agent_routes")?,
                    enabled: row.get(5)?,
                    updated_at: row.get(6)?,
                })
            },
        )
        .optional()
        .map_err(|e| AppError::Database(e.to_string()))
    }

    pub fn gateway_set_account_state(&self, state: &GatewayAccountState) -> Result<(), AppError> {
        let conn = lock_conn!(self.conn);
        conn.execute(
            "INSERT INTO gateway_account_state (
                account_id, cooldown_until, consecutive_failures, last_success_at, last_failure_at,
                last_error, window_start, request_count, token_count, weighted_cursor,
                round_robin_cursor, needs_reauth, updated_at
             ) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13)
             ON CONFLICT(account_id) DO UPDATE SET
                cooldown_until=excluded.cooldown_until,
                consecutive_failures=excluded.consecutive_failures,
                last_success_at=excluded.last_success_at, last_failure_at=excluded.last_failure_at,
                last_error=excluded.last_error, window_start=excluded.window_start,
                request_count=excluded.request_count, token_count=excluded.token_count,
                weighted_cursor=excluded.weighted_cursor,
                round_robin_cursor=excluded.round_robin_cursor,
                needs_reauth=excluded.needs_reauth, updated_at=excluded.updated_at",
            params![
                state.account_id,
                state.cooldown_until,
                state.consecutive_failures,
                state.last_success_at,
                state.last_failure_at,
                state.last_error,
                state.window_start,
                state.request_count,
                state.token_count,
                state.weighted_cursor,
                state.round_robin_cursor,
                state.needs_reauth,
                state.updated_at,
            ],
        )
        .map_err(|e| AppError::Database(e.to_string()))?;
        Ok(())
    }

    pub fn gateway_get_account_state(
        &self,
        account_id: &str,
    ) -> Result<Option<GatewayAccountState>, AppError> {
        let conn = lock_conn!(self.conn);
        conn.query_row(
            "SELECT account_id, cooldown_until, consecutive_failures, last_success_at,
                    last_failure_at, last_error, window_start, request_count, token_count,
                    weighted_cursor, round_robin_cursor, needs_reauth, updated_at
             FROM gateway_account_state WHERE account_id = ?1",
            params![account_id],
            |row| {
                Ok(GatewayAccountState {
                    account_id: row.get(0)?,
                    cooldown_until: row.get(1)?,
                    consecutive_failures: row.get(2)?,
                    last_success_at: row.get(3)?,
                    last_failure_at: row.get(4)?,
                    last_error: row.get(5)?,
                    window_start: row.get(6)?,
                    request_count: row.get(7)?,
                    token_count: row.get(8)?,
                    weighted_cursor: row.get(9)?,
                    round_robin_cursor: row.get(10)?,
                    needs_reauth: row.get(11)?,
                    updated_at: row.get(12)?,
                })
            },
        )
        .optional()
        .map_err(|e| AppError::Database(e.to_string()))
    }

    pub fn gateway_set_secret(
        &self,
        credential_key: &str,
        kind: crate::gateway::types::GatewayCredentialKind,
        secret: &serde_json::Value,
    ) -> Result<(), AppError> {
        let conn = lock_conn!(self.conn);
        conn.execute(
            "INSERT INTO gateway_account_secrets (credential_key, kind, secret_json, updated_at)
             VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(credential_key) DO UPDATE SET
                kind=excluded.kind, secret_json=excluded.secret_json, updated_at=excluded.updated_at",
            params![
                credential_key,
                credential_string(kind),
                encode_json(secret)?,
                chrono::Utc::now().timestamp(),
            ],
        )
        .map_err(|e| AppError::Database(e.to_string()))?;
        Ok(())
    }

    pub fn gateway_get_secret(
        &self,
        credential_key: &str,
    ) -> Result<Option<serde_json::Value>, AppError> {
        let conn = lock_conn!(self.conn);
        let raw: Option<String> = conn
            .query_row(
                "SELECT secret_json FROM gateway_account_secrets WHERE credential_key = ?1",
                params![credential_key],
                |row| row.get(0),
            )
            .optional()
            .map_err(|e| AppError::Database(e.to_string()))?;
        raw.map(|text| {
            serde_json::from_str(&text).map_err(|e| {
                AppError::Database(format!("凭据 {credential_key} 的 JSON 无法解析: {e}"))
            })
        })
        .transpose()
    }

    pub fn gateway_upsert_key(&self, key: &GatewayKey) -> Result<(), AppError> {
        let conn = lock_conn!(self.conn);
        conn.execute(
            "INSERT INTO gateway_keys (
                id, agent_id, token_hash, token_prefix, created_at, last_used_at, revoked_at
             ) VALUES (?1,?2,?3,?4,?5,?6,?7)
             ON CONFLICT(id) DO UPDATE SET
                agent_id=excluded.agent_id, token_hash=excluded.token_hash,
                token_prefix=excluded.token_prefix, last_used_at=excluded.last_used_at,
                revoked_at=excluded.revoked_at",
            params![
                key.id,
                key.agent_id,
                key.token_hash,
                key.token_prefix,
                key.created_at,
                key.last_used_at,
                key.revoked_at,
            ],
        )
        .map_err(|e| AppError::Database(e.to_string()))?;
        Ok(())
    }

    pub fn gateway_list_keys_for_agent(&self, agent_id: &str) -> Result<Vec<GatewayKey>, AppError> {
        let conn = lock_conn!(self.conn);
        let mut stmt = conn
            .prepare(
                "SELECT id, agent_id, token_hash, token_prefix, created_at, last_used_at, revoked_at
                 FROM gateway_keys WHERE agent_id = ?1 ORDER BY created_at DESC, id",
            )
            .map_err(|e| AppError::Database(e.to_string()))?;
        let rows = stmt
            .query_map(params![agent_id], |row| {
                Ok(GatewayKey {
                    id: row.get(0)?,
                    agent_id: row.get(1)?,
                    token_hash: row.get(2)?,
                    token_prefix: row.get(3)?,
                    created_at: row.get(4)?,
                    last_used_at: row.get(5)?,
                    revoked_at: row.get(6)?,
                })
            })
            .map_err(|e| AppError::Database(e.to_string()))?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|e| AppError::Database(e.to_string()))
    }

    pub fn gateway_upsert_account(&self, account: &GatewayAccount) -> Result<(), AppError> {
        let conn = lock_conn!(self.conn);
        upsert_account(&conn, account)
    }

    pub fn gateway_list_accounts(&self) -> Result<Vec<GatewayAccount>, AppError> {
        let conn = lock_conn!(self.conn);
        let mut stmt = conn
            .prepare(
                "SELECT id, provider_id, label, kind, credential_key, auth_provider,
                        managed_account_id, enabled, weight, priority, draining, source_kind,
                        source_ref, source_fingerprint, created_at, updated_at
                 FROM gateway_accounts ORDER BY provider_id, priority, label, id",
            )
            .map_err(|e| AppError::Database(e.to_string()))?;
        let rows = stmt
            .query_map([], |row| {
                Ok(GatewayAccount {
                    id: row.get(0)?,
                    provider_id: row.get(1)?,
                    label: row.get(2)?,
                    kind: decode_credential(&row.get::<_, String>(3)?)?,
                    credential_key: row.get(4)?,
                    auth_provider: row.get(5)?,
                    managed_account_id: row.get(6)?,
                    enabled: row.get(7)?,
                    weight: row.get(8)?,
                    priority: row.get(9)?,
                    draining: row.get(10)?,
                    source_kind: row.get(11)?,
                    source_ref: row.get(12)?,
                    source_fingerprint: row.get(13)?,
                    created_at: row.get(14)?,
                    updated_at: row.get(15)?,
                })
            })
            .map_err(|e| AppError::Database(e.to_string()))?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|e| AppError::Database(e.to_string()))
    }

    pub fn gateway_delete_account(&self, id: &str) -> Result<(), AppError> {
        let conn = lock_conn!(self.conn);
        conn.execute("DELETE FROM gateway_accounts WHERE id = ?1", params![id])
            .map_err(|e| AppError::Database(e.to_string()))?;
        Ok(())
    }

    pub fn gateway_delete_provider(&self, id: &str) -> Result<(), AppError> {
        let conn = lock_conn!(self.conn);
        conn.execute("DELETE FROM gateway_providers WHERE id = ?1", params![id])
            .map_err(|e| AppError::Database(e.to_string()))?;
        Ok(())
    }

    pub fn gateway_delete_model(&self, id: &str) -> Result<(), AppError> {
        let conn = lock_conn!(self.conn);
        conn.execute("DELETE FROM gateway_models WHERE id = ?1", params![id])
            .map_err(|e| AppError::Database(e.to_string()))?;
        Ok(())
    }

    pub fn gateway_delete_offering(&self, id: &str) -> Result<(), AppError> {
        let conn = lock_conn!(self.conn);
        conn.execute("DELETE FROM gateway_offerings WHERE id = ?1", params![id])
            .map_err(|e| AppError::Database(e.to_string()))?;
        Ok(())
    }

    /// 同供应商账号按给定顺序重排；只改 `priority`，不增删账号。
    pub fn gateway_reorder_accounts(&self, ordered_ids: &[String]) -> Result<(), AppError> {
        let conn = lock_conn!(self.conn);
        let now = chrono::Utc::now().timestamp();
        for (priority, id) in ordered_ids.iter().enumerate() {
            conn.execute(
                "UPDATE gateway_accounts SET priority = ?1, updated_at = ?2 WHERE id = ?3",
                params![priority as i64, now, id],
            )
            .map_err(|e| AppError::Database(e.to_string()))?;
        }
        Ok(())
    }

    pub fn gateway_delete_group(&self, id: &str) -> Result<(), AppError> {
        let conn = lock_conn!(self.conn);
        conn.execute("DELETE FROM gateway_groups WHERE id = ?1", params![id])
            .map_err(|e| AppError::Database(e.to_string()))?;
        Ok(())
    }

    /// 网关页的路由组展示顺序。只写展示用的顺序表，不改策略或成员。
    pub fn gateway_reorder_groups(&self, ordered_ids: &[String]) -> Result<(), AppError> {
        let conn = lock_conn!(self.conn);
        for (sort_order, id) in ordered_ids.iter().enumerate() {
            conn.execute(
                "INSERT INTO gateway_group_order (group_id, sort_order)
                 VALUES (?1, ?2)
                 ON CONFLICT(group_id) DO UPDATE SET sort_order = excluded.sort_order",
                params![id, sort_order as i64],
            )
            .map_err(|e| AppError::Database(e.to_string()))?;
        }
        Ok(())
    }

    /// 组成员按给定顺序重排：列表里的 `(id, priority)` 逐条写入。只改优先级，不增删成员。
    pub fn gateway_reorder_group_members(
        &self,
        group_id: &str,
        ordered_ids: &[String],
    ) -> Result<(), AppError> {
        let conn = lock_conn!(self.conn);
        for (priority, id) in ordered_ids.iter().enumerate() {
            conn.execute(
                "UPDATE gateway_group_members SET priority = ?1, updated_at = ?2
                 WHERE group_id = ?3 AND id = ?4",
                params![
                    priority as i64,
                    chrono::Utc::now().timestamp(),
                    group_id,
                    id
                ],
            )
            .map_err(|e| AppError::Database(e.to_string()))?;
        }
        Ok(())
    }
}

impl Database {
    /// 按令牌摘要查未撤销的网关键。只返回摘要匹配的行，不扫描明文。
    pub fn gateway_find_active_key(
        &self,
        token_hash: &str,
    ) -> Result<Option<GatewayKey>, AppError> {
        let conn = lock_conn!(self.conn);
        conn.query_row(
            "SELECT id, agent_id, token_hash, token_prefix, created_at, last_used_at, revoked_at
             FROM gateway_keys WHERE token_hash = ?1 AND revoked_at IS NULL",
            params![token_hash],
            |row| {
                Ok(GatewayKey {
                    id: row.get(0)?,
                    agent_id: row.get(1)?,
                    token_hash: row.get(2)?,
                    token_prefix: row.get(3)?,
                    created_at: row.get(4)?,
                    last_used_at: row.get(5)?,
                    revoked_at: row.get(6)?,
                })
            },
        )
        .optional()
        .map_err(|e| AppError::Database(e.to_string()))
    }

    /// 把同一 Agent 的旧令牌全部撤销，并写入新的摘要。
    pub fn gateway_replace_key(&self, key: &GatewayKey) -> Result<(), AppError> {
        let conn = lock_conn!(self.conn);
        conn.execute(
            "UPDATE gateway_keys SET revoked_at = ?2 WHERE agent_id = ?1 AND revoked_at IS NULL",
            params![key.agent_id, key.created_at],
        )
        .map_err(|e| AppError::Database(e.to_string()))?;
        conn.execute(
            "INSERT INTO gateway_keys (id, agent_id, token_hash, token_prefix, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                key.id,
                key.agent_id,
                key.token_hash,
                key.token_prefix,
                key.created_at
            ],
        )
        .map_err(|e| AppError::Database(e.to_string()))?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gateway::types::{
        AccountRoutePolicy, GatewayCredentialKind, GatewayModel, ModelRoutePolicy, StageMode,
        UpstreamProtocol,
    };
    use serde_json::json;
    use std::collections::BTreeMap;

    fn provider() -> GatewayProvider {
        GatewayProvider {
            id: "p".into(),
            name: "Provider".into(),
            protocol: UpstreamProtocol::AnthropicMessages,
            base_url: "https://api.example.test".into(),
            headers: BTreeMap::new(),
            proxy_url: None,
            extra_body: json!({}),
            enabled: true,
            source_kind: None,
            source_ref: None,
            source_fingerprint: None,
            created_at: 1,
            updated_at: 1,
        }
    }

    fn model() -> GatewayModel {
        GatewayModel {
            id: "m".into(),
            client_id: "model".into(),
            display_name: "Model".into(),
            family: Some("test".into()),
            context_window: Some(100_000),
            max_output_tokens: Some(10_000),
            input_modalities: vec!["text".into(), "image".into()],
            reasoning_levels: vec!["off".into(), "high".into()],
            default_reasoning_level: Some("high".into()),
            aliases: vec!["m-alias".into()],
            enabled: true,
            created_at: 1,
            updated_at: 1,
        }
    }

    #[test]
    fn provider_model_membership_and_state_roundtrip() {
        let db = Database::memory().unwrap();
        db.gateway_upsert_provider(&provider()).unwrap();
        db.gateway_upsert_model(&model()).unwrap();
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
            created_at: 1,
            updated_at: 1,
        })
        .unwrap();
        db.gateway_upsert_group(&GatewayGroup {
            id: "g".into(),
            client_id: "group".into(),
            name: "Group".into(),
            description: None,
            default_model_id: Some("m".into()),
            role_mapping: Default::default(),
            gateway_policy: Default::default(),
            model_policy: ModelRoutePolicy::default(),
            account_policy: AccountRoutePolicy::default(),
            stage_mode: StageMode::Separate,
            auto_generated: true,
            source_model_id: Some("m".into()),
            enabled: true,
            created_at: 1,
            updated_at: 1,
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
            created_at: 1,
            updated_at: 1,
        })
        .unwrap();
        db.gateway_upsert_agent_route(&GatewayAgentRoute {
            agent_id: "claude".into(),
            display_name: "Claude Code".into(),
            default_group_id: Some("g".into()),
            default_model_id: None,
            allowed_group_ids: vec!["g".into()],
            enabled: true,
            updated_at: 1,
        })
        .unwrap();
        db.gateway_set_secret(
            "cred",
            GatewayCredentialKind::ApiKey,
            &json!({"api_key": "secret-value"}),
        )
        .unwrap();
        db.gateway_set_account_state(&GatewayAccountState {
            account_id: "a".into(),
            consecutive_failures: 2,
            needs_reauth: true,
            updated_at: 5,
            ..Default::default()
        })
        .unwrap();

        let providers = db.gateway_list_providers().unwrap();
        assert_eq!(providers.len(), 1);
        assert_eq!(providers[0].protocol, UpstreamProtocol::AnthropicMessages);
        assert_eq!(db.gateway_list_models().unwrap()[0].aliases, ["m-alias"]);
        let offerings = db.gateway_list_offerings().unwrap();
        assert_eq!(offerings.len(), 1);
        assert_eq!(offerings[0].upstream_model, "upstream");
        let groups = db.gateway_list_groups().unwrap();
        assert_eq!(
            groups[0].model_policy.strategy,
            crate::gateway::types::ModelStrategy::Smart
        );
        assert_eq!(db.gateway_list_group_members("g").unwrap().len(), 1);
        assert_eq!(
            db.gateway_get_agent_route("claude")
                .unwrap()
                .unwrap()
                .allowed_group_ids,
            ["g"]
        );
        db.gateway_reorder_group_members("g", &["gm".into()])
            .unwrap();
        assert_eq!(db.gateway_list_group_members("g").unwrap()[0].priority, 0);

        db.gateway_delete_offering("o").unwrap();
        assert!(db.gateway_list_offerings().unwrap().is_empty());
        db.gateway_delete_group("g").unwrap();
        assert!(db.gateway_list_groups().unwrap().is_empty());
        db.gateway_delete_model("m").unwrap();
        assert!(db.gateway_list_models().unwrap().is_empty());
        db.gateway_delete_provider("p").unwrap();
        assert!(db.gateway_list_providers().unwrap().is_empty());
        assert!(db
            .gateway_get_secret("cred")
            .unwrap()
            .unwrap()
            .get("api_key")
            .is_some());
        let state = db.gateway_get_account_state("a").unwrap().unwrap();
        assert_eq!(state.consecutive_failures, 2);
        assert!(state.needs_reauth);

        db.gateway_upsert_provider(&GatewayProvider {
            name: "Updated".into(),
            created_at: 1,
            updated_at: 2,
            ..provider()
        })
        .unwrap();
        let updated = db.gateway_list_providers().unwrap();
        assert_eq!(updated[0].name, "Updated");
        assert_eq!(updated[0].created_at, 1, "更新不能重置创建时间");

        db.gateway_upsert_key(&GatewayKey {
            id: "k".into(),
            agent_id: "claude".into(),
            token_hash: "hash".into(),
            token_prefix: "ccs_gw_claude".into(),
            created_at: 1,
            last_used_at: None,
            revoked_at: None,
        })
        .unwrap();
        assert_eq!(db.gateway_list_keys_for_agent("claude").unwrap().len(), 1);
    }

    #[test]
    fn reordering_groups_changes_listing_order() {
        let db = Database::memory().unwrap();
        let group = |id: &str, name: &str| GatewayGroup {
            id: id.into(),
            client_id: name.to_lowercase(),
            name: name.into(),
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
        };
        db.gateway_upsert_group(&group("a", "Alpha")).unwrap();
        db.gateway_upsert_group(&group("b", "Bravo")).unwrap();

        // 未排序前按名称；写入展示顺序后按用户拖拽结果返回。
        let ids = |db: &Database| {
            db.gateway_list_groups()
                .unwrap()
                .into_iter()
                .map(|group| group.id)
                .collect::<Vec<_>>()
        };
        assert_eq!(ids(&db), vec!["a", "b"]);
        db.gateway_reorder_groups(&["b".into(), "a".into()])
            .unwrap();
        assert_eq!(ids(&db), vec!["b", "a"]);
    }

    #[test]
    fn deleting_provider_cascades_accounts_and_offerings_but_not_local_secrets(
    ) -> Result<(), AppError> {
        let db = Database::memory().unwrap();
        db.gateway_upsert_provider(&provider()).unwrap();
        db.gateway_upsert_model(&model()).unwrap();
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
            created_at: 1,
            updated_at: 1,
        })
        .unwrap();
        db.gateway_set_secret(
            "cred",
            GatewayCredentialKind::ApiKey,
            &json!({"api_key": "x"}),
        )
        .unwrap();
        let conn = lock_conn!(db.conn);
        conn.execute(
            "INSERT INTO gateway_accounts (id, provider_id, label, kind, credential_key, created_at, updated_at)
             VALUES ('a', 'p', 'Account', 'api_key', 'cred', 1, 1)",
            [],
        )
        .unwrap();
        drop(conn);
        db.gateway_delete_provider("p").unwrap();
        let conn = lock_conn!(db.conn);
        let counts: (i64, i64) = conn
            .query_row(
                "SELECT (SELECT COUNT(*) FROM gateway_accounts), (SELECT COUNT(*) FROM gateway_offerings)",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(counts, (0, 0));
        let secret: i64 = conn
            .query_row("SELECT COUNT(*) FROM gateway_account_secrets", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(secret, 1, "删除供应商不得隐式删掉本机凭据");
        Ok(())
    }
}
