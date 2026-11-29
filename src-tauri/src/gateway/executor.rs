//! 把规划好的 attempt 转成现有转发器可消费的 Provider。
//!
//! 这一层只做「目录条目 → 一次请求的 Provider 克隆」和凭据注入，不自行重试，
//! 也不改写旧 ProviderRouter 的语义。

use crate::error::AppError;
use crate::gateway::types::{
    GatewayAccount, GatewayCredentialKind, GatewayOffering, GatewayProvider, UpstreamProtocol,
};
use crate::provider::{AuthBinding, AuthBindingSource, Provider, ProviderMeta};
use std::str::FromStr;

/// offering 的上游协议覆盖优先于 provider 默认协议。
pub fn offering_protocol(
    offering: &GatewayOffering,
    provider: &GatewayProvider,
) -> UpstreamProtocol {
    offering.protocol_override.unwrap_or(provider.protocol)
}

fn protocol_api_format(protocol: UpstreamProtocol) -> &'static str {
    match protocol {
        UpstreamProtocol::AnthropicMessages => "anthropic",
        UpstreamProtocol::OpenAiChat => "openai_chat",
        UpstreamProtocol::OpenAiResponses => "openai_responses",
        UpstreamProtocol::GeminiNative => "gemini_native",
    }
}

fn account_kind_meta(
    account: &GatewayAccount,
) -> Option<(Option<String>, Option<String>, Option<String>)> {
    match account.kind {
        GatewayCredentialKind::ApiKey => None,
        GatewayCredentialKind::ClaudeOauth => Some((
            Some("claude_oauth".into()),
            Some("claude_oauth".into()),
            account.managed_account_id.clone(),
        )),
        GatewayCredentialKind::CodexOauth => Some((
            Some("codex_oauth".into()),
            Some("codex_oauth".into()),
            account.managed_account_id.clone(),
        )),
        GatewayCredentialKind::Copilot => Some((
            Some("github_copilot".into()),
            Some("github_copilot".into()),
            account.managed_account_id.clone(),
        )),
        GatewayCredentialKind::XaiOauth => Some((
            Some("xai_oauth".into()),
            Some("xai_oauth".into()),
            account.managed_account_id.clone(),
        )),
    }
}

/// 来源引用账号：`source://<agent>:<provider_id>`。返回原供应商卡片，不复制凭据。
pub fn source_provider(
    db: &crate::database::Database,
    account: &GatewayAccount,
) -> Result<Option<Provider>, AppError> {
    let Some(source) = account
        .credential_key
        .strip_prefix("source://")
        .or_else(|| account.credential_key.strip_prefix("source-credential://"))
    else {
        return Ok(None);
    };
    let Some((app, provider_id)) = source.split_once(':') else {
        return Err(AppError::Config(format!(
            "来源账号 {} 的引用格式无效",
            account.label
        )));
    };
    let app_type = crate::app_config::AppType::from_str(app)
        .map_err(|error| AppError::Config(format!("来源账号的 Agent 无效: {error}")))?;
    let provider = db
        .get_provider_by_id(provider_id, &app_type)?
        .ok_or_else(|| {
            AppError::Config(format!("来源供应商 {provider_id} 已删除，请重新选择或导入"))
        })?;
    Ok(Some(provider))
}

/// 凭据值：API Key 从本机 secrets 取；来源账号从原供应商卡片现读；订阅账号只写入绑定。
fn credential_for(
    db: &crate::database::Database,
    account: &GatewayAccount,
) -> Result<Option<String>, AppError> {
    if source_provider(db, account)?.is_some() {
        return Ok(None);
    }
    if account.kind != GatewayCredentialKind::ApiKey {
        return Ok(None);
    }
    let secret = db
        .gateway_get_secret(&account.credential_key)?
        .ok_or_else(|| {
            AppError::Config(format!(
                "网关账号 {} 缺少本机 API Key，请在网关页补充凭据",
                account.label
            ))
        })?;
    let key = secret
        .get("api_key")
        .and_then(|value| value.as_str())
        .filter(|key| !key.trim().is_empty())
        .map(ToString::to_string)
        .ok_or_else(|| {
            AppError::Config(format!(
                "网关账号 {} 的 API Key 为空，请在网关页补充凭据",
                account.label
            ))
        })?;
    Ok(Some(key))
}

/// 构造一次网关尝试的 Provider。模型名强制使用 offering 的 upstream_model，
/// 让现有转发器跳过按旧供应商配置改写模型的逻辑。
pub fn materialize_provider(
    db: &crate::database::Database,
    provider: &GatewayProvider,
    offering: &GatewayOffering,
    model_client_id: &str,
    account: &GatewayAccount,
) -> Result<Provider, AppError> {
    let protocol = offering_protocol(offering, provider);
    if let Some(mut source) = source_provider(db, account)? {
        // 共享池只保存引用：原卡片的地址、Key、OAuth 绑定和请求头都在这里现读。
        // 只改这份临时 Provider 的模型投影，原供应商卡片保持不动。
        source.id = format!("gw:{}:{}:{}", provider.id, offering.id, account.id);
        source.name = provider.name.clone();
        source.category = Some("gateway".to_string());
        source.settings_config["model"] =
            serde_json::Value::String(offering.upstream_model.clone());
        if let Some(meta) = source.meta.as_mut() {
            meta.api_format = Some(protocol_api_format(protocol).to_string());
        }

        // 来源卡可以是另一个 Agent 的格式：Codex 行把地址放在 TOML 的
        // `[model_providers.<active>].base_url`，Key 放在 `auth.OPENAI_API_KEY`。
        // 转发器用 Claude 适配器时只认通用投影字段，必须在临时副本上补齐；
        // 原卡片不改，凭据也不复制回网关目录。
        let source_app = account
            .credential_key
            .strip_prefix("source://")
            .or_else(|| account.credential_key.strip_prefix("source-credential://"))
            .and_then(|value| value.split_once(':'))
            .and_then(|(app, _)| crate::app_config::AppType::from_str(app).ok());
        if let Some(app) = source_app {
            let (base_url, api_key) = source.resolve_usage_credentials(&app);
            if !base_url.is_empty() {
                let settings = source.settings_config.as_object_mut().ok_or_else(|| {
                    AppError::Config("来源供应商的 settingsConfig 必须是对象".into())
                })?;
                let env = settings
                    .entry("env")
                    .or_insert_with(|| serde_json::Value::Object(serde_json::Map::new()));
                if let Some(env) = env.as_object_mut() {
                    env.entry("ANTHROPIC_BASE_URL")
                        .or_insert_with(|| serde_json::Value::String(base_url.clone()));
                    if !api_key.is_empty() {
                        env.entry("ANTHROPIC_AUTH_TOKEN")
                            .or_insert_with(|| serde_json::Value::String(api_key.clone()));
                    }
                }
                settings
                    .entry("base_url")
                    .or_insert_with(|| serde_json::Value::String(base_url.clone()));
                settings
                    .entry("baseURL")
                    .or_insert_with(|| serde_json::Value::String(base_url));
                if !api_key.is_empty() {
                    settings
                        .entry("apiKey")
                        .or_insert_with(|| serde_json::Value::String(api_key));
                }
            }
        }
        source
            .settings_config
            .as_object_mut()
            .ok_or_else(|| AppError::Config("来源供应商的 settingsConfig 必须是对象".into()))?
            .insert(
                "clientModel".to_string(),
                serde_json::Value::String(model_client_id.to_string()),
            );
        return Ok(source);
    }
    let api_key = credential_for(db, account)?;
    let mut meta = ProviderMeta {
        api_format: Some(protocol_api_format(protocol).to_string()),
        ..ProviderMeta::default()
    };
    if let Some((provider_type, auth_provider, account_id)) = account_kind_meta(account) {
        meta.provider_type = provider_type;
        meta.auth_binding = Some(AuthBinding {
            source: AuthBindingSource::ManagedAccount,
            auth_provider,
            account_id,
        });
    }
    if protocol == UpstreamProtocol::AnthropicMessages {
        meta.api_key_field = Some("ANTHROPIC_AUTH_TOKEN".to_string());
    }

    let mut settings_config = serde_json::json!({
        "env": {
            "ANTHROPIC_BASE_URL": provider.base_url,
            "ANTHROPIC_MODEL": offering.upstream_model,
        },
        "base_url": provider.base_url,
        "baseURL": provider.base_url,
        "api_format": protocol_api_format(protocol),
        "apiFormat": protocol_api_format(protocol),
        "model": offering.upstream_model,
        "clientModel": model_client_id,
    });
    if let Some(api_key) = api_key {
        settings_config["env"]["ANTHROPIC_AUTH_TOKEN"] = serde_json::Value::String(api_key.clone());
        settings_config["env"]["ANTHROPIC_API_KEY"] = serde_json::Value::String(api_key.clone());
        settings_config["env"]["OPENAI_API_KEY"] = serde_json::Value::String(api_key.clone());
        settings_config["apiKey"] = serde_json::Value::String(api_key);
    }
    Ok(Provider {
        id: format!("gw:{}:{}:{}", provider.id, offering.id, account.id),
        name: provider.name.clone(),
        settings_config,
        website_url: None,
        category: Some("gateway".to_string()),
        created_at: Some(provider.created_at),
        sort_index: None,
        notes: None,
        meta: Some(meta),
        icon: None,
        icon_color: None,
        in_failover_queue: false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gateway::types::{GatewayAccount, GatewayCredentialKind};
    use std::collections::BTreeMap;

    fn provider(protocol: UpstreamProtocol) -> GatewayProvider {
        GatewayProvider {
            id: "p".into(),
            name: "Provider".into(),
            protocol,
            base_url: "https://example.test".into(),
            headers: BTreeMap::new(),
            proxy_url: None,
            extra_body: serde_json::json!({}),
            enabled: true,
            source_kind: None,
            source_ref: None,
            source_fingerprint: None,
            created_at: 1,
            updated_at: 1,
        }
    }

    fn account(kind: GatewayCredentialKind) -> GatewayAccount {
        GatewayAccount {
            id: "a".into(),
            provider_id: "p".into(),
            label: "Account".into(),
            kind,
            credential_key: "cred".into(),
            auth_provider: None,
            managed_account_id: Some("managed".into()),
            enabled: true,
            weight: 1,
            priority: 0,
            draining: false,
            source_kind: None,
            source_ref: None,
            source_fingerprint: None,
            created_at: 1,
            updated_at: 1,
        }
    }

    fn offering(model_id: &str) -> GatewayOffering {
        GatewayOffering {
            id: "o".into(),
            provider_id: "p".into(),
            model_id: model_id.into(),
            upstream_model: "upstream".into(),
            protocol_override: None,
            enabled: true,
            context_window_override: None,
            input_modalities_override: None,
            reasoning_levels_override: None,
            created_at: 1,
            updated_at: 1,
        }
    }

    #[test]
    fn codex_source_account_materializes_claude_base_url_and_key() {
        let db = crate::database::Database::memory().unwrap();
        let source = crate::provider::Provider::with_id(
            "codex-source".into(),
            "APUS-Codex".into(),
            serde_json::json!({
                "auth": { "OPENAI_API_KEY": "sk-source" },
                "config": "model_provider = \"custom\"\n[model_providers.custom]\nbase_url = \"https://coding.apuscn.com/v1\"\nwire_api = \"responses\"\n"
            }),
            None,
        );
        db.save_provider(&crate::app_config::AppType::Codex, &source)
            .unwrap();
        let mut source_account = account(GatewayCredentialKind::ApiKey);
        source_account.credential_key = "source://codex:codex-source".into();
        let materialized = materialize_provider(
            &db,
            &provider(UpstreamProtocol::OpenAiResponses),
            &offering("m"),
            "client-model",
            &source_account,
        )
        .unwrap();

        use crate::proxy::providers::{ClaudeAdapter, ProviderAdapter};
        let adapter = ClaudeAdapter::new();
        assert_eq!(
            adapter.extract_base_url(&materialized).unwrap(),
            "https://coding.apuscn.com/v1"
        );
        assert_eq!(
            adapter.extract_auth(&materialized).unwrap().api_key,
            "sk-source"
        );
    }

    #[test]
    fn api_key_account_requires_local_secret() {
        let db = crate::database::Database::memory().unwrap();
        let err = materialize_provider(
            &db,
            &provider(UpstreamProtocol::AnthropicMessages),
            &offering("m"),
            "model",
            &account(GatewayCredentialKind::ApiKey),
        )
        .unwrap_err();
        assert!(err.to_string().contains("缺少本机 API Key"));
    }

    #[test]
    fn api_key_account_gets_upstream_model_and_protocol() {
        let db = crate::database::Database::memory().unwrap();
        db.gateway_set_secret(
            "cred",
            GatewayCredentialKind::ApiKey,
            &serde_json::json!({"api_key": "secret"}),
        )
        .unwrap();
        let provider = materialize_provider(
            &db,
            &provider(UpstreamProtocol::OpenAiChat),
            &offering("m"),
            "client-model",
            &account(GatewayCredentialKind::ApiKey),
        )
        .unwrap();
        assert_eq!(
            provider
                .settings_config
                .get("env")
                .and_then(|env| env.get("ANTHROPIC_BASE_URL"))
                .and_then(|value| value.as_str()),
            Some("https://example.test")
        );
        assert_eq!(
            provider
                .settings_config
                .get("model")
                .and_then(|value| value.as_str()),
            Some("upstream")
        );
        assert_eq!(
            provider.meta.as_ref().unwrap().api_format.as_deref(),
            Some("openai_chat")
        );
    }

    #[test]
    fn subscription_account_uses_binding_not_a_copied_token() {
        let db = crate::database::Database::memory().unwrap();
        let provider = materialize_provider(
            &db,
            &provider(UpstreamProtocol::AnthropicMessages),
            &offering("m"),
            "model",
            &account(GatewayCredentialKind::ClaudeOauth),
        )
        .unwrap();
        let meta = provider.meta.as_ref().unwrap();
        assert_eq!(meta.provider_type.as_deref(), Some("claude_oauth"));
        let binding = meta.auth_binding.as_ref().unwrap();
        assert_eq!(binding.auth_provider.as_deref(), Some("claude_oauth"));
        assert_eq!(binding.account_id.as_deref(), Some("managed"));
        assert!(!provider
            .settings_config
            .to_string()
            .contains("gateway_managed"));
    }
}
