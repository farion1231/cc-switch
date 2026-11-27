//! 现有配置的一次性预览导入。
//!
//! 只扫描来源元数据并计算指纹；应用时只创建 provider/account 引用，不复制 API Key 或
//! OAuth 令牌。API Key 需要用户之后在网关页补填，订阅账号继续走授权中心。

use crate::app_config::AppType;
use crate::database::Database;
use crate::error::AppError;
use crate::gateway::types::{
    GatewayAccount, GatewayCredentialKind, GatewayImportCandidate, GatewayProvider,
    UpstreamProtocol,
};
use crate::provider::{Provider, UniversalProvider};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;

const SOURCE_AGENT: &str = "agent_provider";
const SOURCE_UNIVERSAL: &str = "universal_provider";

fn fingerprint(parts: &[&str]) -> String {
    let mut digest = Sha256::new();
    for part in parts {
        digest.update(part.as_bytes());
        digest.update([0]);
    }
    format!("{:x}", digest.finalize())
}

fn protocol_from_format(format: Option<&str>) -> UpstreamProtocol {
    match format {
        Some("openai_chat") => UpstreamProtocol::OpenAiChat,
        Some("openai_responses") => UpstreamProtocol::OpenAiResponses,
        Some("gemini_native") => UpstreamProtocol::GeminiNative,
        _ => UpstreamProtocol::AnthropicMessages,
    }
}

fn provider_format(provider: &Provider) -> Option<&str> {
    provider
        .meta
        .as_ref()
        .and_then(|meta| meta.api_format.as_deref())
        .or_else(|| {
            provider
                .settings_config
                .get("api_format")
                .and_then(|value| value.as_str())
        })
}

fn provider_base_url(provider: &Provider) -> Option<&str> {
    provider
        .settings_config
        .pointer("/env/ANTHROPIC_BASE_URL")
        .and_then(|value| value.as_str())
        .or_else(|| {
            provider
                .settings_config
                .get("base_url")
                .and_then(|value| value.as_str())
        })
        .or_else(|| {
            provider
                .settings_config
                .get("baseURL")
                .and_then(|value| value.as_str())
        })
        .or_else(|| {
            provider
                .settings_config
                .get("apiEndpoint")
                .and_then(|value| value.as_str())
        })
        .filter(|value| !value.trim().is_empty())
}

fn provider_models(provider: &Provider) -> Vec<String> {
    let mut models = Vec::new();
    for key in [
        "ANTHROPIC_MODEL",
        "ANTHROPIC_DEFAULT_HAIKU_MODEL",
        "ANTHROPIC_DEFAULT_SONNET_MODEL",
        "ANTHROPIC_DEFAULT_OPUS_MODEL",
        "ANTHROPIC_SMALL_FAST_MODEL",
    ] {
        if let Some(model) = provider
            .settings_config
            .pointer(&format!("/env/{key}"))
            .and_then(|value| value.as_str())
        {
            models.push(model.to_string());
        }
    }
    for custom in provider
        .meta
        .as_ref()
        .and_then(|meta| meta.stack_models.as_ref())
        .into_iter()
        .flatten()
    {
        models.push(custom.model.clone());
    }
    models.sort();
    models.dedup();
    models
}

fn universal_models(provider: &UniversalProvider) -> Vec<String> {
    let mut models = Vec::new();
    if let Some(config) = provider.models.claude.as_ref() {
        models.extend(
            [
                config.model.as_ref(),
                config.haiku_model.as_ref(),
                config.sonnet_model.as_ref(),
                config.opus_model.as_ref(),
            ]
            .into_iter()
            .flatten()
            .cloned(),
        );
    }
    if let Some(config) = provider.models.codex.as_ref() {
        models.extend(config.model.clone());
    }
    if let Some(config) = provider.models.gemini.as_ref() {
        models.extend(config.model.clone());
    }
    models.sort();
    models.dedup();
    models
}

/// 扫描现有 Agent 供应商。只返回有可用 Base URL 的卡片。
pub fn scan_agent_providers(
    db: &Database,
    app: &AppType,
    existing: &[GatewayProvider],
) -> Result<Vec<GatewayImportCandidate>, AppError> {
    let providers = db.get_all_providers(app)?;
    let mut out = Vec::new();
    for provider in providers.values() {
        let Some(base_url) = provider_base_url(provider) else {
            continue;
        };
        let source_ref = format!("{}:{}", app.as_str(), provider.id);
        let models = provider_models(provider);
        let fp = fingerprint(&[
            "agent",
            &source_ref,
            base_url,
            provider_format(provider).unwrap_or("anthropic"),
            &models.join(","),
        ]);
        let current = existing.iter().find(|item| {
            item.source_kind.as_deref() == Some(SOURCE_AGENT)
                && item.source_ref.as_deref() == Some(source_ref.as_str())
        });
        let changed = current
            .and_then(|item| item.source_fingerprint.as_deref())
            .is_some_and(|old| old != fp);
        out.push(GatewayImportCandidate {
            source_kind: SOURCE_AGENT.into(),
            source_ref,
            display_name: provider.name.clone(),
            protocol: protocol_from_format(provider_format(provider)),
            base_url: base_url.to_string(),
            models,
            auth_kind: GatewayCredentialKind::ApiKey,
            auth_provider: None,
            managed_account_id: None,
            fingerprint: fp,
            already_imported: current.is_some(),
            changed,
            needs_api_key: true,
        });
    }
    Ok(out)
}

/// 扫描旧 UniversalProvider。只做单向导入，不反向同步。
pub fn scan_universal_providers(
    db: &Database,
    existing: &[GatewayProvider],
) -> Result<Vec<GatewayImportCandidate>, AppError> {
    let providers = db.get_all_universal_providers()?;
    let mut out = Vec::new();
    for provider in providers.values() {
        if provider.base_url.trim().is_empty() {
            continue;
        }
        let source_ref = provider.id.clone();
        let models = universal_models(provider);
        let fp = fingerprint(&[
            "universal",
            &source_ref,
            &provider.base_url,
            &models.join(","),
        ]);
        let current = existing.iter().find(|item| {
            item.source_kind.as_deref() == Some(SOURCE_UNIVERSAL)
                && item.source_ref.as_deref() == Some(source_ref.as_str())
        });
        out.push(GatewayImportCandidate {
            source_kind: SOURCE_UNIVERSAL.into(),
            source_ref,
            display_name: provider.name.clone(),
            protocol: UpstreamProtocol::AnthropicMessages,
            base_url: provider.base_url.clone(),
            models,
            auth_kind: GatewayCredentialKind::ApiKey,
            auth_provider: None,
            managed_account_id: None,
            fingerprint: fp.clone(),
            already_imported: current.is_some(),
            changed: current
                .and_then(|item| item.source_fingerprint.as_deref())
                .is_some_and(|old| old != fp),
            needs_api_key: true,
        });
    }
    Ok(out)
}

/// 应用一个已勾选的候选：创建 provider，再按来源创建账号引用。
/// 不读取、不复制来源里的 API Key。
pub fn apply_candidate(db: &Database, candidate: &GatewayImportCandidate) -> Result<(), AppError> {
    if candidate.base_url.trim().is_empty() {
        return Err(AppError::Config("导入候选缺少 Base URL".into()));
    }
    let now = chrono::Utc::now().timestamp();
    let provider = GatewayProvider {
        id: format!(
            "import-{}-{}",
            candidate.source_kind,
            candidate.source_ref.replace(':', "-")
        ),
        name: candidate.display_name.clone(),
        protocol: candidate.protocol,
        base_url: candidate.base_url.clone(),
        headers: BTreeMap::new(),
        proxy_url: None,
        extra_body: serde_json::json!({}),
        enabled: true,
        source_kind: Some(candidate.source_kind.clone()),
        source_ref: Some(candidate.source_ref.clone()),
        source_fingerprint: Some(candidate.fingerprint.clone()),
        created_at: now,
        updated_at: now,
    };
    db.gateway_upsert_provider(&provider)?;
    let account_id = format!("{}-account", provider.id);
    let existing = db.gateway_list_accounts()?;
    if existing.iter().all(|account| account.id != account_id) {
        db.gateway_upsert_account(&GatewayAccount {
            id: account_id,
            provider_id: provider.id.clone(),
            label: candidate.display_name.clone(),
            kind: GatewayCredentialKind::ApiKey,
            credential_key: format!("{}-credential", provider.id),
            auth_provider: None,
            managed_account_id: None,
            enabled: true,
            weight: 1,
            draining: false,
            source_kind: Some(candidate.source_kind.clone()),
            source_ref: Some(candidate.source_ref.clone()),
            source_fingerprint: Some(candidate.fingerprint.clone()),
            created_at: now,
            updated_at: now,
        })?;
    }
    for model in &candidate.models {
        let model_id = format!("{}-{}", provider.id, model);
        let existing_models = db.gateway_list_models()?;
        if existing_models.iter().all(|item| item.id != model_id) {
            db.gateway_upsert_model(&crate::gateway::types::GatewayModel {
                id: model_id.clone(),
                client_id: model.clone(),
                display_name: model.clone(),
                family: None,
                context_window: None,
                max_output_tokens: None,
                input_modalities: vec!["text".into()],
                reasoning_levels: vec![],
                default_reasoning_level: None,
                aliases: vec![],
                enabled: true,
                created_at: now,
                updated_at: now,
            })?;
        }
        let offering_id = format!("{}-offering-{}", provider.id, model);
        let existing_offerings = db.gateway_list_offerings()?;
        if existing_offerings.iter().all(|item| item.id != offering_id) {
            db.gateway_upsert_offering(&crate::gateway::types::GatewayOffering {
                id: offering_id,
                provider_id: provider.id.clone(),
                model_id,
                upstream_model: model.clone(),
                protocol_override: None,
                enabled: true,
                context_window_override: None,
                input_modalities_override: None,
                reasoning_levels_override: None,
                created_at: now,
                updated_at: now,
            })?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::provider::Provider;
    use serde_json::json;

    #[test]
    fn agent_candidate_never_carries_the_api_key_and_detects_fingerprint_change() {
        let db = Database::memory().unwrap();
        let provider = Provider::with_id(
            "p1".into(),
            "Relay".into(),
            json!({
                "env": {
                    "ANTHROPIC_BASE_URL": "https://relay.example",
                    "ANTHROPIC_AUTH_TOKEN": "sk-secret",
                    "ANTHROPIC_MODEL": "claude-x",
                }
            }),
            None,
        );
        db.save_provider(&AppType::Claude, &provider).unwrap();
        let candidates = scan_agent_providers(&db, &AppType::Claude, &[]).unwrap();
        assert_eq!(candidates.len(), 1);
        let encoded = serde_json::to_string(&candidates[0]).unwrap();
        assert!(!encoded.contains("sk-secret"), "{encoded}");
        assert_eq!(candidates[0].models, ["claude-x"]);
        assert!(candidates[0].needs_api_key);
        assert!(!candidates[0].already_imported);

        apply_candidate(&db, &candidates[0]).unwrap();
        let second =
            scan_agent_providers(&db, &AppType::Claude, &db.gateway_list_providers().unwrap())
                .unwrap();
        assert!(second[0].already_imported);
        assert!(!second[0].changed);
        assert!(db.gateway_list_accounts().unwrap().iter().all(|account| {
            db.gateway_get_secret(&account.credential_key)
                .unwrap()
                .is_none()
        }));
    }

    #[test]
    fn universal_provider_is_imported_once_without_a_copied_key() {
        let db = Database::memory().unwrap();
        let provider = UniversalProvider::new(
            "u1".into(),
            "Universal".into(),
            "custom".into(),
            "https://universal.example/v1".into(),
            "sk-universal-secret".into(),
        );
        db.save_universal_provider(&provider).unwrap();
        let candidates = scan_universal_providers(&db, &[]).unwrap();
        assert_eq!(candidates.len(), 1);
        assert!(!serde_json::to_string(&candidates[0])
            .unwrap()
            .contains("sk-universal-secret"));
        apply_candidate(&db, &candidates[0]).unwrap();
        let again = scan_universal_providers(&db, &db.gateway_list_providers().unwrap()).unwrap();
        assert!(again[0].already_imported);
        assert_eq!(db.gateway_list_providers().unwrap().len(), 1);
    }
}
