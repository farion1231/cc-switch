//! 现有配置的一次性预览导入。
//!
//! 只扫描来源元数据并计算指纹；应用时只创建 provider/account 引用，不复制 API Key 或
//! OAuth 令牌。API Key 需要用户之后在网关页补填，订阅账号继续走授权中心。

use crate::app_config::AppType;
use crate::database::Database;
use crate::error::AppError;
use crate::gateway::types::{
    AccountRoutePolicy, GatewayAccount, GatewayCredentialKind, GatewayGroup, GatewayGroupMember,
    GatewayGroupModel, GatewayImportCandidate, GatewayProvider, ModelRoutePolicy, StageMode,
    UpstreamProtocol,
};
use crate::provider::{Provider, UniversalProvider};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap, HashSet};

const SOURCE_AGENT: &str = "agent_provider";
const SOURCE_SHARED_AGENT: &str = "shared_provider";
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
    if let Some(config) = provider
        .settings_config
        .get("config")
        .and_then(|value| value.as_str())
    {
        models.extend(crate::codex_config::codex_published_models(
            &provider.settings_config,
            config,
        ));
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
    if let Some(catalog) = provider
        .settings_config
        .pointer("/modelCatalog/models")
        .and_then(|value| value.as_array())
    {
        for item in catalog {
            if let Some(model) = item.get("model").and_then(|value| value.as_str()) {
                models.push(model.to_string());
            }
        }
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

fn provider_id_for(source_kind: &str, source_ref: &str) -> String {
    format!("import-{}-{}", source_kind, source_ref.replace(':', "-"))
}

/// 只有来源的全部模型映射都落库才算导入完成。上次失败可能已写入 provider 和部分
/// offering；把它继续当作“已导入”会让用户无法补齐，必须重新暴露为可导入。
fn fully_imported(
    db: &Database,
    source_kind: &str,
    source_ref: &str,
    models: &[String],
) -> Result<bool, AppError> {
    let provider_id = provider_id_for(source_kind, source_ref);
    if db
        .gateway_list_providers()?
        .iter()
        .all(|provider| provider.id != provider_id)
    {
        return Ok(false);
    }
    let offerings = db.gateway_list_offerings()?;
    let covered: HashSet<&str> = offerings
        .iter()
        .filter(|offering| offering.provider_id == provider_id)
        .map(|offering| offering.upstream_model.as_str())
        .collect();
    Ok(models.iter().all(|model| covered.contains(model.as_str())))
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
        let imported = fully_imported(db, SOURCE_AGENT, &source_ref, &models)?;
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
            already_imported: imported,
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
        let imported = fully_imported(db, SOURCE_UNIVERSAL, &source_ref, &models)?;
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
            already_imported: imported,
            changed: current
                .and_then(|item| item.source_fingerprint.as_deref())
                .is_some_and(|old| old != fp),
            needs_api_key: true,
        });
    }
    Ok(out)
}

fn canonical_shared_provider_id(
    display_name: &str,
    protocol: UpstreamProtocol,
    base_url: &str,
) -> String {
    let protocol = match protocol {
        UpstreamProtocol::AnthropicMessages => "anthropic_messages",
        UpstreamProtocol::OpenAiChat => "open_ai_chat",
        UpstreamProtocol::OpenAiResponses => "open_ai_responses",
        UpstreamProtocol::GeminiNative => "gemini_native",
    };
    let key = fingerprint(&[
        "shared-provider",
        &display_name.trim().to_ascii_lowercase(),
        protocol,
        base_url.trim().trim_end_matches('/'),
    ]);
    format!("shared-{}", &key[..24])
}

fn shared_identity_url(url: &str) -> String {
    url.trim().trim_end_matches('/').to_lowercase()
}

/// 历史同步曾把同名或同一上游的卡片各建一行（Claude 与 Codex 各一张）。
/// 这里把它们真正合并成一行：账号、映射和共享开关都迁到保留的那行，
/// 后续同步只维护这一个来源身份。
pub fn consolidate_shared_providers(db: &Database) -> Result<(), AppError> {
    let providers = db.gateway_list_providers()?;
    if providers.len() < 2 {
        // 只有一张供应商卡时没有合并工作，但同一卡下仍可能残留旧导入空壳
        // 与真实 source:// 账号并存；收敛必须独立于“是否需要合并”执行。
        converge_source_accounts(db)?;
        return Ok(());
    }
    let accounts = db.gateway_list_accounts()?;
    let offerings = db.gateway_list_offerings()?;
    let mut parent: Vec<usize> = (0..providers.len()).collect();
    fn find(parent: &mut [usize], index: usize) -> usize {
        if parent[index] == index {
            index
        } else {
            parent[index] = find(parent, parent[index]);
            parent[index]
        }
    }
    let mut first_by_name: HashMap<String, usize> = HashMap::new();
    let mut first_by_url: HashMap<String, usize> = HashMap::new();
    for (index, provider) in providers.iter().enumerate() {
        let name = provider.name.trim().to_lowercase();
        let url = shared_identity_url(&provider.base_url);
        if !name.is_empty() {
            if let Some(first) = first_by_name.get(&name).copied() {
                let (a, b) = (find(&mut parent, first), find(&mut parent, index));
                if a != b {
                    parent[b] = a;
                }
            } else {
                first_by_name.insert(name, index);
            }
        }
        if !url.is_empty() {
            if let Some(first) = first_by_url.get(&url).copied() {
                let (a, b) = (find(&mut parent, first), find(&mut parent, index));
                if a != b {
                    parent[b] = a;
                }
            } else {
                first_by_url.insert(url, index);
            }
        }
    }
    let mut groups: HashMap<usize, Vec<usize>> = HashMap::new();
    for index in 0..providers.len() {
        let root = find(&mut parent, index);
        groups.entry(root).or_default().push(index);
    }
    for mut indexes in groups.into_values() {
        if indexes.len() < 2 {
            continue;
        }
        let has_source_reference = |index: usize| {
            accounts.iter().any(|account| {
                account.provider_id == providers[index].id
                    && account
                        .source_ref
                        .as_deref()
                        .is_some_and(|source_ref| source_ref.contains(':'))
                    && account.credential_key.starts_with("source://")
            })
        };
        let weight = |index: usize| {
            let id = &providers[index].id;
            accounts
                .iter()
                .filter(|item| &item.provider_id == id)
                .count()
                + offerings
                    .iter()
                    .filter(|item| &item.provider_id == id)
                    .count()
        };
        indexes.sort_by_key(|index| {
            (
                // 真实 Agent 来源账号优先于导入时生成的本机密钥账号；数据量只在
                // 同类来源之间作次级比较。否则旧导入卡带着更多模型时会成为目标，
                // 把有效的 `source://` 账号随重复卡一起删掉。
                !has_source_reference(*index),
                std::cmp::Reverse(weight(*index)),
                providers[*index].created_at,
                providers[*index].id.clone(),
            )
        });
        let canonical_index = indexes[0];
        let mut canonical = providers[canonical_index].clone();
        // 同一上游的授权中心名通常更长（ChatGPT / Codex 订阅）；卡片标题
        // 取最短的拉丁名，但实体仍是保留的那一行。
        if let Some(shortest) = indexes
            .iter()
            .map(|index| providers[*index].name.trim())
            .filter(|name| !name.is_empty() && name.chars().any(|c| c.is_ascii_alphabetic()))
            .min_by_key(|name| name.len())
        {
            if shortest != canonical.name {
                canonical.name = shortest.to_string();
                canonical.updated_at = chrono::Utc::now().timestamp();
                db.gateway_upsert_provider(&canonical)?;
            }
        }
        for index in indexes
            .into_iter()
            .filter(|index| *index != canonical_index)
        {
            let duplicate = providers[index].clone();
            merge_provider_into(db, &canonical, &duplicate)?;
        }
    }
    converge_source_accounts(db)?;
    Ok(())
}

/// 合并循环使用启动时的账号快照，同一来源的两个账号可能分别来自
/// 不同的旧供应商卡，刚迁入的来源账号不会出现在后续循环的 `target_accounts`
/// 中。合并结束后按“同供应商 + 同来源引用”再做一次确定性收敛：
/// 一个 `source://` 账号存在时，同来源、非 source 的导入空壳必须删除。
fn converge_source_accounts(db: &Database) -> Result<(), AppError> {
    let accounts = db.gateway_list_accounts()?;
    let mut source_refs = std::collections::HashMap::new();
    for account in &accounts {
        if account.credential_key.starts_with("source://") {
            if let Some(source_ref) = account.source_ref.as_deref() {
                source_refs.insert((account.provider_id.clone(), source_ref.to_string()), true);
            }
        }
    }
    for account in accounts {
        if account.credential_key.starts_with("source://") {
            continue;
        }
        let Some(source_ref) = account.source_ref.as_deref() else {
            continue;
        };
        if source_refs.contains_key(&(account.provider_id.clone(), source_ref.to_string())) {
            db.gateway_delete_account(&account.id)?;
        }
    }
    Ok(())
}

/// 来源账号优先于导入时生成的本机密钥账号。两者可能同属一个旧供应商卡，
/// 但前者能读取原供应商卡的真实凭据，后者通常只是缺少 secret 的空壳。
fn source_account_preferred(left: &GatewayAccount, right: &GatewayAccount) -> bool {
    left.credential_key.starts_with("source://") && !right.credential_key.starts_with("source://")
}

fn merge_provider_into(
    db: &Database,
    target: &GatewayProvider,
    duplicate: &GatewayProvider,
) -> Result<(), AppError> {
    let now = chrono::Utc::now().timestamp();
    let accounts = db
        .gateway_list_accounts()?
        .into_iter()
        .filter(|account| account.provider_id == duplicate.id)
        .collect::<Vec<_>>();
    let offerings = db
        .gateway_list_offerings()?
        .into_iter()
        .filter(|offering| offering.provider_id == duplicate.id)
        .collect::<Vec<_>>();
    let mut target_offerings = db
        .gateway_list_offerings()?
        .into_iter()
        .filter(|offering| offering.provider_id == target.id)
        .collect::<Vec<_>>();
    for offering in offerings {
        let effective = offering.protocol_override.unwrap_or(duplicate.protocol);
        let existing = target_offerings
            .iter()
            .find(|item| item.upstream_model == offering.upstream_model)
            .cloned();
        if let Some(existing) = existing {
            let members = db.gateway_list_group_members_by_offering(&offering.id)?;
            let kept = db.gateway_list_group_members_by_offering(&existing.id)?;
            for member in members {
                if let Some(counterpart) = kept.iter().find(|item| item.group_id == member.group_id)
                {
                    db.gateway_delete_group_member(&member.id)?;
                    db.gateway_set_group_member(&GatewayGroupMember {
                        enabled: counterpart.enabled || member.enabled,
                        account_policy_override: counterpart
                            .account_policy_override
                            .clone()
                            .or_else(|| member.account_policy_override.clone()),
                        updated_at: now,
                        ..counterpart.clone()
                    })?;
                } else {
                    db.gateway_repoint_group_member(&member.id, &existing.id)?;
                }
            }
        } else {
            db.gateway_upsert_offering(&crate::gateway::types::GatewayOffering {
                provider_id: target.id.clone(),
                protocol_override: if effective != target.protocol {
                    Some(effective)
                } else {
                    offering.protocol_override
                },
                updated_at: now,
                ..offering.clone()
            })?;
            target_offerings.push(crate::gateway::types::GatewayOffering {
                provider_id: target.id.clone(),
                ..offering
            });
        }
    }
    let target_accounts = db
        .gateway_list_accounts()?
        .into_iter()
        .filter(|account| account.provider_id == target.id)
        .collect::<Vec<_>>();
    for account in accounts {
        if let Some(existing) = target_accounts.iter().find(|item| {
            (item.source_ref.is_some() && item.source_ref == account.source_ref)
                || item.credential_key == account.credential_key
                || (item.managed_account_id.is_some()
                    && item.managed_account_id == account.managed_account_id)
        }) {
            // 目标行若是导入时生成的空壳，而来源行指向真实 Agent 卡片，
            // 先让来源行接替目标 id/凭据，再删掉旧行。这样状态和历史归属
            // 仍保留在同一个账号身份上，但路由会使用可用的来源凭据。
            if source_account_preferred(&account, existing) {
                db.gateway_upsert_account(&crate::gateway::types::GatewayAccount {
                    id: existing.id.clone(),
                    credential_key: account.credential_key.clone(),
                    kind: account.kind,
                    auth_provider: account.auth_provider.clone(),
                    managed_account_id: account.managed_account_id.clone(),
                    source_kind: account.source_kind.clone(),
                    source_ref: account.source_ref.clone(),
                    source_fingerprint: account.source_fingerprint.clone(),
                    updated_at: now,
                    ..existing.clone()
                })?;
                if db.gateway_get_account_state(&account.id)?.is_some() {
                    db.gateway_delete_account(&account.id)?;
                    continue;
                }
            }
            if db.gateway_get_account_state(&existing.id)?.is_none() {
                if let Some(state) = db.gateway_get_account_state(&account.id)? {
                    db.gateway_set_account_state(&crate::gateway::types::GatewayAccountState {
                        account_id: existing.id.clone(),
                        ..state
                    })?;
                }
            }
            db.gateway_delete_account(&account.id)?;
        } else {
            db.gateway_upsert_account(&crate::gateway::types::GatewayAccount {
                provider_id: target.id.clone(),
                updated_at: now,
                ..account.clone()
            })?;
        }
    }
    let target_shared = db.gateway_shared_provider_enabled(&target.id)?;
    let duplicate_shared = db.gateway_shared_provider_enabled(&duplicate.id)?;
    let shared = target_shared.unwrap_or(false) || duplicate_shared.unwrap_or(false);
    db.gateway_set_shared_provider_record(&target.id, shared)?;
    db.gateway_delete_provider(&duplicate.id)?;
    Ok(())
}

fn source_account_kind(
    provider: &Provider,
) -> (GatewayCredentialKind, Option<String>, Option<String>) {
    let meta = provider.meta.as_ref();
    let auth_provider = meta.and_then(|meta| {
        meta.auth_binding
            .as_ref()
            .and_then(|binding| binding.auth_provider.clone())
    });
    let managed_account_id = meta
        .and_then(|meta| meta.auth_binding.as_ref())
        .and_then(|binding| binding.account_id.clone());
    let kind = match crate::provider_kind::ProviderKind::of(provider) {
        Some(crate::provider_kind::ProviderKind::CodexOAuth) => GatewayCredentialKind::CodexOauth,
        Some(crate::provider_kind::ProviderKind::GitHubCopilot) => GatewayCredentialKind::Copilot,
        Some(crate::provider_kind::ProviderKind::XaiOAuth) => GatewayCredentialKind::XaiOauth,
        None if auth_provider.as_deref() == Some("claude_official") => {
            GatewayCredentialKind::ClaudeOauth
        }
        None => GatewayCredentialKind::ApiKey,
    };
    (kind, auth_provider, managed_account_id)
}

/// 把 Claude Code / Codex 的现有供应商卡片同步成共享供应商引用。
///
/// 不复制 Key 或 OAuth 令牌：账号只记来源 `app:provider_id`，请求时从原供应商卡片读取。
/// 同一名称、协议与地址的卡片归到同一个供应商，多个账号成为该供应商的账号池。
pub fn sync_provider_sources(db: &Database) -> Result<Vec<GatewayProvider>, AppError> {
    consolidate_shared_providers(db)?;
    let shared_group = ensure_shared_group(db)?;
    let now = chrono::Utc::now().timestamp();
    let mut shared = Vec::new();
    for app in [AppType::Claude, AppType::Codex] {
        let providers = db.get_all_providers(&app)?;
        for source in providers.values() {
            let resolved_base_url;
            let base_url = match provider_base_url(source) {
                Some(base_url) => base_url,
                None => {
                    let (base_url, _) = source.resolve_usage_credentials(&app);
                    if base_url.trim().is_empty() {
                        continue;
                    }
                    resolved_base_url = base_url;
                    resolved_base_url.as_str()
                }
            };
            let models = provider_models(source);
            if models.is_empty() {
                continue;
            }
            let source_protocol = protocol_from_format(provider_format(source));
            let canonical_id =
                canonical_shared_provider_id(&source.name, source_protocol, base_url);
            let existing = db.gateway_list_providers()?.into_iter().find(|provider| {
                provider.id == canonical_id
                    || provider.name.eq_ignore_ascii_case(&source.name)
                    || provider
                        .base_url
                        .trim_end_matches('/')
                        .eq_ignore_ascii_case(base_url.trim_end_matches('/'))
            });
            let provider_id = existing
                .as_ref()
                .map(|provider| provider.id.clone())
                .unwrap_or(canonical_id.clone());
            // 一个合并后的供应商可以同时承接同一家的 Claude 与 Codex 卡片：
            // 协议留在各自的 offering 上，供应商行本身沿用第一次建立时的协议。
            let protocol = existing
                .as_ref()
                .map(|provider| provider.protocol)
                .unwrap_or(source_protocol);
            let entry = GatewayProvider {
                id: provider_id.clone(),
                name: source.name.clone(),
                protocol,
                base_url: base_url.to_string(),
                headers: existing
                    .as_ref()
                    .map(|provider| provider.headers.clone())
                    .unwrap_or_default(),
                proxy_url: existing
                    .as_ref()
                    .and_then(|provider| provider.proxy_url.clone()),
                extra_body: existing
                    .as_ref()
                    .map(|provider| provider.extra_body.clone())
                    .unwrap_or_else(|| serde_json::json!({})),
                enabled: source.category.as_deref() != Some("disabled"),
                source_kind: Some("shared_provider".into()),
                source_ref: Some(provider_id.clone()),
                source_fingerprint: Some(fingerprint(&[
                    "shared",
                    app.as_str(),
                    &source.id,
                    base_url,
                    &models.join(","),
                ])),
                created_at: existing
                    .as_ref()
                    .map(|provider| provider.created_at)
                    .unwrap_or(now),
                updated_at: now,
            };
            db.gateway_upsert_provider(&entry)?;

            // 首次看到这个供应商时默认加入共享池；之后同步只刷新来源，
            // 不覆盖用户在共享池里取消勾选的选择。
            if db.gateway_shared_provider_enabled(&provider_id)?.is_none() {
                db.gateway_set_shared_provider_record(&provider_id, true)?;
            }
            let shared_enabled = db
                .gateway_shared_provider_enabled(&provider_id)?
                .unwrap_or(true);

            let source_ref = format!("{}:{}", app.as_str(), source.id);
            let (kind, auth_provider, managed_account_id) = source_account_kind(source);
            let account_id = format!(
                "source-{}",
                &fingerprint(&["source-account", &source_ref])[..28]
            );
            let existing_account = db.gateway_list_accounts()?.into_iter().find(|account| {
                account.provider_id == provider_id
                    && account.source_ref.as_deref() == Some(source_ref.as_str())
            });
            db.gateway_upsert_account(&GatewayAccount {
                id: existing_account
                    .as_ref()
                    .map(|account| account.id.clone())
                    .unwrap_or(account_id),
                provider_id: provider_id.clone(),
                label: source.name.clone(),
                kind,
                credential_key: format!("source://{source_ref}"),
                auth_provider,
                managed_account_id,
                enabled: true,
                weight: existing_account
                    .as_ref()
                    .map(|account| account.weight)
                    .unwrap_or(1),
                priority: existing_account
                    .as_ref()
                    .map(|account| account.priority)
                    .unwrap_or(0),
                draining: false,
                source_kind: Some("agent_provider".into()),
                source_ref: Some(source_ref.clone()),
                source_fingerprint: Some(fingerprint(&[
                    "source-account",
                    app.as_str(),
                    &source.id,
                    base_url,
                ])),
                created_at: existing_account
                    .as_ref()
                    .map(|account| account.created_at)
                    .unwrap_or(now),
                updated_at: now,
            })?;

            for (priority, model) in models.iter().enumerate() {
                let existing_models = db.gateway_list_models()?;
                let model_id = existing_models
                    .iter()
                    .find(|item| item.client_id == *model)
                    .map(|item| item.id.clone())
                    .unwrap_or_else(|| format!("{provider_id}-{model}"));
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
                let offering_id = format!("{provider_id}-offering-{}", model);
                if db
                    .gateway_list_offerings()?
                    .iter()
                    .all(|item| item.id != offering_id)
                {
                    db.gateway_upsert_offering(&crate::gateway::types::GatewayOffering {
                        id: offering_id.clone(),
                        provider_id: provider_id.clone(),
                        model_id: model_id.clone(),
                        upstream_model: model.clone(),
                        protocol_override: (source_protocol != protocol).then_some(source_protocol),
                        enabled: true,
                        context_window_override: None,
                        input_modalities_override: None,
                        reasoning_levels_override: None,
                        created_at: now,
                        updated_at: now,
                    })?;
                }
                let group_model = db
                    .gateway_list_group_models(SHARED_GROUP_ID)?
                    .into_iter()
                    .find(|group_model| group_model.model_id == model_id);
                let group_model_id = group_model
                    .as_ref()
                    .map(|group_model| group_model.id.clone())
                    .unwrap_or_else(|| format!("shared-model-{model_id}"));
                if group_model.is_none() {
                    db.gateway_upsert_group_model(&GatewayGroupModel {
                        id: group_model_id.clone(),
                        group_id: SHARED_GROUP_ID.into(),
                        model_id,
                        priority: priority as i64,
                        weight: 1,
                        enabled: true,
                        model_policy: shared_group.model_policy.clone(),
                        created_at: now,
                        updated_at: now,
                    })?;
                }
                let member_id = format!("shared-member-{offering_id}");
                let existing_member = db
                    .gateway_list_group_members(SHARED_GROUP_ID)?
                    .into_iter()
                    .find(|member| member.id == member_id);
                db.gateway_set_group_member(&GatewayGroupMember {
                    id: member_id,
                    group_id: SHARED_GROUP_ID.into(),
                    group_model_id: Some(group_model_id),
                    offering_id,
                    priority: existing_member
                        .as_ref()
                        .map(|member| member.priority)
                        .unwrap_or(priority as i64),
                    weight: existing_member
                        .as_ref()
                        .map(|member| member.weight)
                        .unwrap_or(1),
                    enabled: shared_enabled,
                    account_policy_override: existing_member
                        .as_ref()
                        .and_then(|member| member.account_policy_override.clone()),
                    created_at: existing_member
                        .as_ref()
                        .map(|member| member.created_at)
                        .unwrap_or(now),
                    updated_at: now,
                })?;
            }
            shared.push(entry);
        }
    }
    Ok(shared)
}

/// 共享模型池的组 ID。所有 Agent 默认使用它；供应商加入/移出都只改这个组的成员。
pub const SHARED_GROUP_ID: &str = "gateway-shared";
pub const SHARED_GROUP_CLIENT_ID: &str = "gateway";

/// 确保共享组存在（幂等）。成员由供应商加入/移出维护。
pub fn ensure_shared_group(db: &Database) -> Result<GatewayGroup, AppError> {
    let now = chrono::Utc::now().timestamp();
    let existing = db
        .gateway_list_groups()?
        .into_iter()
        .find(|group| group.id == SHARED_GROUP_ID);
    let group = GatewayGroup {
        id: SHARED_GROUP_ID.into(),
        client_id: SHARED_GROUP_CLIENT_ID.into(),
        name: "共享网关模型池".into(),
        description: Some("所有已接入 Agent 共用；按模型和两级策略选择供应商与账号".into()),
        default_model_id: None,
        role_mapping: Default::default(),
        gateway_policy: Default::default(),
        model_policy: existing
            .as_ref()
            .map(|group| group.model_policy.clone())
            .unwrap_or_else(ModelRoutePolicy::default),
        account_policy: existing
            .as_ref()
            .map(|group| group.account_policy.clone())
            .unwrap_or_else(AccountRoutePolicy::default),
        stage_mode: existing
            .as_ref()
            .map(|group| group.stage_mode)
            .unwrap_or(StageMode::Separate),
        auto_generated: true,
        source_model_id: None,
        enabled: true,
        created_at: existing.map(|group| group.created_at).unwrap_or(now),
        updated_at: now,
    };
    db.gateway_upsert_group(&group)?;
    Ok(group)
}

/// 把一个供应商的全部模型映射加入或移出共享模型池。只改成员关系，不删供应商。
pub fn set_shared_provider(
    db: &Database,
    provider_id: &str,
    enabled: bool,
) -> Result<(), AppError> {
    ensure_shared_group(db)?;
    if db
        .gateway_list_providers()?
        .iter()
        .all(|provider| provider.id != provider_id)
    {
        return Ok(());
    }
    db.gateway_set_shared_provider_record(provider_id, enabled)?;
    let now = chrono::Utc::now().timestamp();
    let offerings: Vec<_> = db
        .gateway_list_offerings()?
        .into_iter()
        .filter(|offering| offering.provider_id == provider_id)
        .collect();
    let existing_members = db.gateway_list_group_members(SHARED_GROUP_ID)?;
    let existing_group_models = db.gateway_list_group_models(SHARED_GROUP_ID)?;
    for (priority, offering) in offerings.iter().enumerate() {
        let member_id = format!("shared-{}", offering.id);
        if !enabled {
            // 没有删除命令时用禁用表示移出；重新加入会重新启用并刷新顺序。
            if let Some(member) = existing_members.iter().find(|m| m.id == member_id) {
                db.gateway_set_group_member(&GatewayGroupMember {
                    enabled: false,
                    updated_at: now,
                    ..member.clone()
                })?;
            }
            continue;
        }
        let group_model = existing_group_models
            .iter()
            .find(|group_model| group_model.model_id == offering.model_id);
        let group_model_id = group_model
            .map(|group_model| group_model.id.clone())
            .unwrap_or_else(|| format!("shared-model-{}", offering.model_id));
        if group_model.is_none() {
            let group = ensure_shared_group(db)?;
            db.gateway_upsert_group_model(&GatewayGroupModel {
                id: group_model_id.clone(),
                group_id: SHARED_GROUP_ID.into(),
                model_id: offering.model_id.clone(),
                priority: priority as i64,
                weight: 1,
                enabled: true,
                model_policy: group.model_policy.clone(),
                created_at: now,
                updated_at: now,
            })?;
        }
        let existing = existing_members.iter().find(|m| m.id == member_id);
        db.gateway_set_group_member(&GatewayGroupMember {
            id: member_id,
            group_id: SHARED_GROUP_ID.into(),
            offering_id: offering.id.clone(),
            priority: existing
                .map(|member| member.priority)
                .unwrap_or(priority as i64),
            weight: existing.map(|member| member.weight).unwrap_or(1),
            enabled: true,
            group_model_id: Some(group_model_id),
            account_policy_override: existing
                .and_then(|member| member.account_policy_override.clone()),
            created_at: existing.map(|member| member.created_at).unwrap_or(now),
            updated_at: now,
        })?;
    }
    Ok(())
}

/// 共享池里当前启用的供应商 ID（去重，按成员优先级）。
pub fn shared_provider_ids(db: &Database) -> Result<Vec<String>, AppError> {
    db.gateway_shared_provider_records()
}

/// 给没有默认组的 Agent 指向共享池。
#[cfg(test)]
pub fn ensure_agent_defaults(db: &Database) -> Result<(), AppError> {
    let now = chrono::Utc::now().timestamp();
    let shared = ensure_shared_group(db)?;
    for (agent, name) in [("claude", "Claude Code"), ("codex", "Codex")] {
        if db.gateway_get_agent_route(agent)?.is_none() {
            db.gateway_upsert_agent_route(&crate::gateway::types::GatewayAgentRoute {
                agent_id: agent.into(),
                display_name: name.into(),
                default_group_id: Some(shared.id.clone()),
                default_model_id: None,
                allowed_group_ids: vec![shared.id.clone()],
                enabled: true,
                updated_at: now,
            })?;
        }
    }
    Ok(())
}

/// 应用一个已勾选的候选：创建 provider，再按来源创建账号引用。
/// 不读取、不复制来源里的 API Key。
fn remove_legacy_import_account_for_source(
    db: &Database,
    candidate: &GatewayImportCandidate,
) -> Result<(), AppError> {
    let Some(provider) = db.gateway_list_providers()?.into_iter().find(|provider| {
        provider.source_kind.as_deref() == Some(candidate.source_kind.as_str())
            && provider.source_ref.as_deref() == Some(candidate.source_ref.as_str())
    }) else {
        return Ok(());
    };
    let legacy_suffix = "-credential";
    let accounts = db.gateway_list_accounts()?;
    let has_source = accounts.iter().any(|account| {
        account.provider_id == provider.id && account.credential_key.starts_with("source://")
    });
    if !has_source {
        return Ok(());
    }
    for account in accounts.into_iter().filter(|account| {
        account.provider_id == provider.id
            && account.credential_key.ends_with(legacy_suffix)
            && !account.credential_key.starts_with("source://")
    }) {
        db.gateway_delete_account(&account.id)?;
    }
    Ok(())
}

pub fn apply_candidate(db: &Database, candidate: &GatewayImportCandidate) -> Result<(), AppError> {
    if candidate.base_url.trim().is_empty() {
        return Err(AppError::Config("导入候选缺少 Base URL".into()));
    }
    // 旧版本先按本机密钥建账号，来源同步又在同一供应商下建了 source:// 账号。
    // 先清理同来源的空壳，避免导入完成后的规划器优先选中没有 secret 的那一行。
    remove_legacy_import_account_for_source(db, candidate)?;
    let now = chrono::Utc::now().timestamp();
    let provider = GatewayProvider {
        id: provider_id_for(&candidate.source_kind, &candidate.source_ref),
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
    // 现有 Agent 卡片的凭据引用是 `source://<agent>:<provider_id>`；UniversalProvider
    // 没有对应 Agent 卡片，只能按本机 key 保存。两类来源不能混成同一种账号。
    let source_credential = matches!(
        candidate.source_kind.as_str(),
        SOURCE_AGENT | SOURCE_SHARED_AGENT
    );
    let source_ref = if source_credential {
        Some(candidate.source_ref.clone())
    } else {
        None
    };
    let credential_key = if source_credential {
        format!("source://{}", candidate.source_ref)
    } else {
        format!("{}-credential", provider.id)
    };
    let existing_account = existing.iter().find(|account| {
        account.provider_id == provider.id
            && ((source_ref.is_some() && account.source_ref == source_ref)
                || account.credential_key == credential_key)
    });
    if existing_account.is_none() {
        db.gateway_upsert_account(&GatewayAccount {
            id: account_id,
            provider_id: provider.id.clone(),
            label: candidate.display_name.clone(),
            kind: candidate.auth_kind,
            credential_key,
            auth_provider: candidate.auth_provider.clone(),
            managed_account_id: candidate.managed_account_id.clone(),
            enabled: true,
            weight: 1,
            priority: 0,
            draining: false,
            source_kind: Some(candidate.source_kind.clone()),
            source_ref,
            source_fingerprint: Some(candidate.fingerprint.clone()),
            created_at: now,
            updated_at: now,
        })?;
    }
    for model in &candidate.models {
        // 客户端模型 ID 全局唯一：多个供应商提供同一个模型时复用同一行，
        // 由 offering 表达“这家供应商如何提供它”，而不是为每家再造一份模型。
        let existing_models = db.gateway_list_models()?;
        let model_id = existing_models
            .iter()
            .find(|item| item.client_id == *model)
            .map(|item| item.id.clone())
            .unwrap_or_else(|| format!("{}-{}", provider.id, model));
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
    fn importing_two_providers_with_the_same_client_model_reuses_one_model() {
        let db = Database::memory().unwrap();
        let candidate = |provider: &str, base: &str| GatewayImportCandidate {
            source_kind: "agent_provider".into(),
            source_ref: format!("claude:{provider}"),
            display_name: provider.into(),
            protocol: UpstreamProtocol::OpenAiResponses,
            base_url: base.into(),
            models: vec!["example-client-model".into()],
            auth_kind: GatewayCredentialKind::ApiKey,
            auth_provider: None,
            managed_account_id: None,
            fingerprint: format!("fp-{provider}"),
            already_imported: false,
            changed: false,
            needs_api_key: true,
        };
        apply_candidate(&db, &candidate("one", "https://one.example")).unwrap();
        apply_candidate(&db, &candidate("two", "https://two.example"))
            .expect("两个供应商共享同一客户端模型 ID 时不能撞唯一约束");
        let models = db.gateway_list_models().unwrap();
        assert_eq!(models.len(), 1);
        assert_eq!(models[0].client_id, "example-client-model");
        assert_eq!(db.gateway_list_offerings().unwrap().len(), 2);
    }

    #[test]
    fn merging_legacy_import_account_keeps_the_source_account() {
        let db = Database::memory().unwrap();
        let now = chrono::Utc::now().timestamp();
        let source = Provider::with_id(
            "kimi-source".into(),
            "Kimi For Coding My".into(),
            json!({
                "env": {
                    "ANTHROPIC_BASE_URL": "https://api.kimi.com/coding/",
                    "ANTHROPIC_MODEL": "k3.1-pro",
                    "ANTHROPIC_AUTH_TOKEN": "sk-kimi-source"
                }
            }),
            None,
        );
        db.save_provider(&AppType::Claude, &source).unwrap();
        let provider = |id: &str, kind: &str, source_ref: &str| GatewayProvider {
            id: id.into(),
            name: "Kimi For Coding My".into(),
            protocol: UpstreamProtocol::AnthropicMessages,
            base_url: "https://api.kimi.com/coding/".into(),
            headers: BTreeMap::new(),
            proxy_url: None,
            extra_body: json!({}),
            enabled: true,
            source_kind: Some(kind.into()),
            source_ref: Some(source_ref.into()),
            source_fingerprint: None,
            created_at: now,
            updated_at: now,
        };
        db.gateway_upsert_provider(&provider(
            "legacy-import",
            "shared_provider",
            "legacy-import",
        ))
        .unwrap();
        db.gateway_upsert_provider(&provider(
            "source-provider",
            "agent_provider",
            "claude:kimi-source",
        ))
        .unwrap();
        let account =
            |id: &str, provider_id: &str, credential_key: &str, source_ref: Option<&str>| {
                GatewayAccount {
                    id: id.into(),
                    provider_id: provider_id.into(),
                    label: "Kimi For Coding My".into(),
                    kind: GatewayCredentialKind::ApiKey,
                    credential_key: credential_key.into(),
                    auth_provider: None,
                    managed_account_id: None,
                    enabled: true,
                    weight: 1,
                    priority: 0,
                    draining: false,
                    source_kind: Some("agent_provider".into()),
                    source_ref: source_ref.map(str::to_string),
                    source_fingerprint: None,
                    created_at: now,
                    updated_at: now,
                }
            };
        db.gateway_upsert_account(&account(
            "legacy-import-account",
            "legacy-import",
            "legacy-import-credential",
            Some("claude:kimi-source"),
        ))
        .unwrap();
        db.gateway_upsert_account(&account(
            "source-account",
            "source-provider",
            "source://claude:kimi-source",
            Some("claude:kimi-source"),
        ))
        .unwrap();

        consolidate_shared_providers(&db).unwrap();

        let accounts = db.gateway_list_accounts().unwrap();
        assert_eq!(accounts.len(), 1);
        assert_eq!(accounts[0].credential_key, "source://claude:kimi-source");
        assert_eq!(
            accounts[0].source_ref.as_deref(),
            Some("claude:kimi-source")
        );
    }

    #[test]
    fn source_convergence_removes_an_empty_shell_even_without_provider_merge() {
        let db = Database::memory().unwrap();
        let now = chrono::Utc::now().timestamp();
        let provider = GatewayProvider {
            id: "provider".into(),
            name: "Kimi For Coding My".into(),
            protocol: UpstreamProtocol::AnthropicMessages,
            base_url: "https://api.kimi.com/coding/".into(),
            headers: BTreeMap::new(),
            proxy_url: None,
            extra_body: json!({}),
            enabled: true,
            source_kind: Some("shared_provider".into()),
            source_ref: Some("provider".into()),
            source_fingerprint: None,
            created_at: now,
            updated_at: now,
        };
        db.gateway_upsert_provider(&provider).unwrap();
        let account = |id: &str, key: &str, source_ref: &str| GatewayAccount {
            id: id.into(),
            provider_id: "provider".into(),
            label: "Kimi For Coding My".into(),
            kind: GatewayCredentialKind::ApiKey,
            credential_key: key.into(),
            auth_provider: None,
            managed_account_id: None,
            enabled: true,
            weight: 1,
            priority: 0,
            draining: false,
            source_kind: Some("agent_provider".into()),
            source_ref: Some(source_ref.into()),
            source_fingerprint: None,
            created_at: now,
            updated_at: now,
        };
        db.gateway_upsert_account(&account(
            "empty-shell",
            "import-credential",
            "claude:source",
        ))
        .unwrap();
        db.gateway_upsert_account(&account(
            "source-account",
            "source://claude:source",
            "claude:source",
        ))
        .unwrap();
        consolidate_shared_providers(&db).unwrap();
        let accounts = db.gateway_list_accounts().unwrap();
        assert_eq!(accounts.len(), 1);
        assert_eq!(accounts[0].credential_key, "source://claude:source");
    }

    #[test]
    fn startup_consolidation_repairs_legacy_duplicate_account_ids_for_real_database_shapes() {
        // This fixture mirrors a real database: the source account and the
        // legacy empty-key account live under different provider cards, while
        // the target has models. It must end with exactly one usable source.
        let db = Database::memory().unwrap();
        let now = chrono::Utc::now().timestamp();
        let provider =
            |id: &str, name: &str, source_kind: &str, source_ref: &str| GatewayProvider {
                id: id.into(),
                name: name.into(),
                protocol: UpstreamProtocol::AnthropicMessages,
                base_url: "https://api.kimi.com/coding/".into(),
                headers: BTreeMap::new(),
                proxy_url: None,
                extra_body: json!({}),
                enabled: true,
                source_kind: Some(source_kind.into()),
                source_ref: Some(source_ref.into()),
                source_fingerprint: None,
                created_at: now,
                updated_at: now,
            };
        db.gateway_upsert_provider(&provider(
            "legacy",
            "Kimi For Coding My",
            "shared_provider",
            "legacy",
        ))
        .unwrap();
        db.gateway_upsert_provider(&provider(
            "real",
            "Kimi For Coding My",
            "agent_provider",
            "claude:real",
        ))
        .unwrap();
        let account =
            |id: &str, provider_id: &str, credential_key: &str, source_ref: &str| GatewayAccount {
                id: id.into(),
                provider_id: provider_id.into(),
                label: "Kimi For Coding My".into(),
                kind: GatewayCredentialKind::ApiKey,
                credential_key: credential_key.into(),
                auth_provider: None,
                managed_account_id: None,
                enabled: true,
                weight: 1,
                priority: 0,
                draining: false,
                source_kind: Some("agent_provider".into()),
                source_ref: Some(source_ref.into()),
                source_fingerprint: None,
                created_at: now,
                updated_at: now,
            };
        db.gateway_upsert_account(&account(
            "legacy-account",
            "legacy",
            "legacy-credential",
            "claude:real",
        ))
        .unwrap();
        db.gateway_upsert_account(&account(
            "real-account",
            "real",
            "source://claude:real",
            "claude:real",
        ))
        .unwrap();
        consolidate_shared_providers(&db).unwrap();
        let accounts = db.gateway_list_accounts().unwrap();
        assert_eq!(accounts.len(), 1, "合并后只能保留一个来源账号");
        assert_eq!(accounts[0].credential_key, "source://claude:real");
        assert_eq!(accounts[0].source_ref.as_deref(), Some("claude:real"));
    }

    #[test]
    fn consolidation_keeps_the_source_account_when_the_import_has_more_models() {
        let db = Database::memory().unwrap();
        let now = chrono::Utc::now().timestamp();
        let provider = |id: &str, kind: &str, source_ref: &str| GatewayProvider {
            id: id.into(),
            name: "Kimi For Coding My".into(),
            protocol: UpstreamProtocol::AnthropicMessages,
            base_url: "https://api.kimi.com/coding/".into(),
            headers: BTreeMap::new(),
            proxy_url: None,
            extra_body: json!({}),
            enabled: true,
            source_kind: Some(kind.into()),
            source_ref: Some(source_ref.into()),
            source_fingerprint: None,
            created_at: now,
            updated_at: now,
        };
        db.gateway_upsert_provider(&provider("import", "shared_provider", "import"))
            .unwrap();
        db.gateway_upsert_provider(&provider("source", "agent_provider", "claude:source"))
            .unwrap();
        let account = |id: &str, provider_id: &str, key: &str, source_ref: &str| GatewayAccount {
            id: id.into(),
            provider_id: provider_id.into(),
            label: "Kimi For Coding My".into(),
            kind: GatewayCredentialKind::ApiKey,
            credential_key: key.into(),
            auth_provider: None,
            managed_account_id: None,
            enabled: true,
            weight: 1,
            priority: 0,
            draining: false,
            source_kind: Some("agent_provider".into()),
            source_ref: Some(source_ref.into()),
            source_fingerprint: None,
            created_at: now,
            updated_at: now,
        };
        db.gateway_upsert_account(&account(
            "import-account",
            "import",
            "import-credential",
            "claude:source",
        ))
        .unwrap();
        db.gateway_upsert_account(&account(
            "source-account",
            "source",
            "source://claude:source",
            "claude:source",
        ))
        .unwrap();
        let model = crate::gateway::types::GatewayModel {
            id: "model".into(),
            client_id: "k3.1-pro".into(),
            display_name: "k3.1-pro".into(),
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
        };
        db.gateway_upsert_model(&model).unwrap();
        for (offering_id, provider_id) in [("o1", "import"), ("o2", "import")] {
            db.gateway_upsert_offering(&crate::gateway::types::GatewayOffering {
                id: offering_id.into(),
                provider_id: provider_id.into(),
                model_id: "model".into(),
                upstream_model: format!("m-{offering_id}"),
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
        consolidate_shared_providers(&db).unwrap();
        let accounts = db.gateway_list_accounts().unwrap();
        assert_eq!(accounts.len(), 1);
        assert_eq!(accounts[0].credential_key, "source://claude:source");
        assert_eq!(accounts[0].source_ref.as_deref(), Some("claude:source"));
    }

    #[test]
    fn agent_import_creates_a_source_account_instead_of_an_empty_local_key_account() {
        let db = Database::memory().unwrap();
        let provider = Provider::with_id(
            "kimi-my".into(),
            "Kimi For Coding My".into(),
            json!({
                "env": {
                    "ANTHROPIC_BASE_URL": "https://api.kimi.com/coding/",
                    "ANTHROPIC_MODEL": "k3.1-pro",
                    "ANTHROPIC_AUTH_TOKEN": "sk-kimi-secret"
                }
            }),
            None,
        );
        db.save_provider(&AppType::Claude, &provider).unwrap();

        let candidate = scan_agent_providers(&db, &AppType::Claude, &[])
            .unwrap()
            .remove(0);
        apply_candidate(&db, &candidate).unwrap();

        let accounts = db.gateway_list_accounts().unwrap();
        assert_eq!(accounts.len(), 1);
        assert_eq!(
            accounts[0].credential_key, "source://claude:kimi-my",
            "现有 Agent 配置必须引用原供应商卡，不能创建缺少本机密钥的空账号"
        );
        assert_eq!(
            accounts[0].source_ref.as_deref(),
            Some("claude:kimi-my"),
            "来源引用必须对应原供应商，不能对应生成的显示名"
        );
    }

    #[test]
    fn shared_agent_import_reuses_one_source_account() {
        let db = Database::memory().unwrap();
        let candidate = GatewayImportCandidate {
            source_kind: "shared_provider".into(),
            source_ref: "claude:shared-kimi".into(),
            display_name: "Kimi For Coding My".into(),
            protocol: UpstreamProtocol::AnthropicMessages,
            base_url: "https://api.kimi.com/coding/".into(),
            models: vec!["k3.1-pro".into()],
            auth_kind: GatewayCredentialKind::ApiKey,
            auth_provider: None,
            managed_account_id: None,
            fingerprint: "fp-shared".into(),
            already_imported: false,
            changed: false,
            needs_api_key: false,
        };
        apply_candidate(&db, &candidate).unwrap();
        apply_candidate(&db, &candidate).unwrap();

        let accounts = db.gateway_list_accounts().unwrap();
        assert_eq!(accounts.len(), 1, "重复导入不能新增第二个账号");
        assert_eq!(accounts[0].credential_key, "source://claude:shared-kimi");
        assert_eq!(
            accounts[0].source_ref.as_deref(),
            Some("claude:shared-kimi")
        );
    }

    #[test]
    fn universal_import_keeps_a_manual_local_key_account() {
        let db = Database::memory().unwrap();
        let provider = UniversalProvider::new(
            "u1".into(),
            "Universal".into(),
            "custom".into(),
            "https://universal.example/v1".into(),
            "sk-universal-secret".into(),
        );
        db.save_universal_provider(&provider).unwrap();
        let candidate = scan_universal_providers(&db, &[]).unwrap().remove(0);
        apply_candidate(&db, &candidate).unwrap();

        let accounts = db.gateway_list_accounts().unwrap();
        assert_eq!(accounts.len(), 1);
        assert_eq!(accounts[0].kind, GatewayCredentialKind::ApiKey);
        assert_eq!(accounts[0].source_ref, None);
        assert!(accounts[0].credential_key.ends_with("-credential"));
    }

    #[test]
    fn shared_pool_collects_providers_and_serves_both_agents() {
        let db = Database::memory().unwrap();
        let candidate = |provider: &str, base: &str| GatewayImportCandidate {
            source_kind: "agent_provider".into(),
            source_ref: format!("claude:{provider}"),
            display_name: provider.into(),
            protocol: UpstreamProtocol::OpenAiResponses,
            base_url: base.into(),
            models: vec!["example-client-model".into()],
            auth_kind: GatewayCredentialKind::ApiKey,
            auth_provider: None,
            managed_account_id: None,
            fingerprint: format!("fp-{provider}"),
            already_imported: false,
            changed: false,
            needs_api_key: true,
        };
        apply_candidate(&db, &candidate("one", "https://one.example")).unwrap();
        apply_candidate(&db, &candidate("two", "https://two.example")).unwrap();
        let providers = db.gateway_list_providers().unwrap();
        for provider in &providers {
            set_shared_provider(&db, &provider.id, true).unwrap();
        }
        ensure_agent_defaults(&db).unwrap();
        assert_eq!(shared_provider_ids(&db).unwrap().len(), 2);
        for agent in ["claude", "codex"] {
            let route = db.gateway_get_agent_route(agent).unwrap().unwrap();
            assert_eq!(route.default_group_id.as_deref(), Some(SHARED_GROUP_ID));
        }
        let first = &providers[0].id;
        set_shared_provider(&db, first, false).unwrap();
        assert_eq!(shared_provider_ids(&db).unwrap().len(), 1);
    }

    #[test]
    fn shared_state_is_provider_level_for_auth_only_providers() {
        let db = Database::memory().unwrap();
        // 订阅供应商可以还没有 offering（例如刚登录、尚未导入模型），
        // 仍然必须能加入共享池并保持勾选。
        db.gateway_upsert_provider(&GatewayProvider {
            id: "auth-codex_oauth".into(),
            name: "ChatGPT / Codex 订阅".into(),
            protocol: UpstreamProtocol::OpenAiResponses,
            base_url: "https://chatgpt.com/backend-api/codex".into(),
            headers: BTreeMap::new(),
            proxy_url: None,
            extra_body: json!({}),
            enabled: true,
            source_kind: Some("auth_center".into()),
            source_ref: Some("codex_oauth".into()),
            source_fingerprint: None,
            created_at: 1,
            updated_at: 1,
        })
        .unwrap();
        assert!(db.gateway_list_offerings().unwrap().is_empty());

        set_shared_provider(&db, "auth-codex_oauth", true).unwrap();
        assert_eq!(
            shared_provider_ids(&db).unwrap(),
            vec!["auth-codex_oauth".to_string()]
        );
        assert_eq!(
            db.gateway_shared_provider_enabled("auth-codex_oauth")
                .unwrap(),
            Some(true)
        );

        set_shared_provider(&db, "auth-codex_oauth", false).unwrap();
        assert!(shared_provider_ids(&db).unwrap().is_empty());
        assert_eq!(
            db.gateway_shared_provider_enabled("auth-codex_oauth")
                .unwrap(),
            Some(false),
            "取消共享必须写成显式的 false，不能只删记录"
        );
    }

    #[test]
    fn resync_does_not_reenable_a_provider_the_user_removed() {
        let db = Database::memory().unwrap();
        let provider = Provider::with_id(
            "p1".into(),
            "Relay".into(),
            json!({
                "env": {
                    "ANTHROPIC_BASE_URL": "https://relay.example",
                    "ANTHROPIC_MODEL": "model-a",
                }
            }),
            None,
        );
        db.save_provider(&AppType::Claude, &provider).unwrap();
        sync_provider_sources(&db).unwrap();
        let gateway_provider = db.gateway_list_providers().unwrap().remove(0);
        assert!(shared_provider_ids(&db)
            .unwrap()
            .contains(&gateway_provider.id));

        set_shared_provider(&db, &gateway_provider.id, false).unwrap();
        sync_provider_sources(&db).unwrap();

        assert!(!shared_provider_ids(&db)
            .unwrap()
            .contains(&gateway_provider.id));
        assert_eq!(
            db.gateway_shared_provider_enabled(&gateway_provider.id)
                .unwrap(),
            Some(false)
        );
        assert_eq!(
            db.gateway_list_providers().unwrap().len(),
            1,
            "同一来源重复同步不能新增第二张供应商卡"
        );
        assert!(db
            .gateway_list_group_members(SHARED_GROUP_ID)
            .unwrap()
            .iter()
            .all(|member| !member.enabled));
    }

    #[test]
    fn resync_merges_same_name_or_same_upstream_into_one_provider_card() {
        let db = Database::memory().unwrap();
        let save =
            |app: AppType, id: &str, name: &str, base_url: &str, format: &str, model: &str| {
                let provider = Provider::with_id(
                    id.into(),
                    name.into(),
                    json!({
                        "env": {
                            "ANTHROPIC_BASE_URL": base_url,
                            "ANTHROPIC_MODEL": model,
                        },
                        "api_format": format,
                    }),
                    None,
                );
                db.save_provider(&app, &provider).unwrap();
            };
        save(
            AppType::Claude,
            "volc-claude",
            "火山 Agent Plan",
            "https://ark.example/api/plan",
            "anthropic",
            "glm-anthropic",
        );
        save(
            AppType::Codex,
            "volc-codex",
            "火山 Agent Plan",
            "https://ark.example/api/plan/v3",
            "openai_responses",
            "glm-responses",
        );
        save(
            AppType::Claude,
            "codex-claude",
            "Codex",
            "https://chatgpt.com/backend-api/codex",
            "openai_responses",
            "gpt-6-sol",
        );
        save(
            AppType::Claude,
            "codex-auth-clone",
            "ChatGPT / Codex 订阅",
            "https://chatgpt.com/backend-api/codex/",
            "openai_responses",
            "gpt-6-luna",
        );

        sync_provider_sources(&db).unwrap();
        let names = db
            .gateway_list_providers()
            .unwrap()
            .into_iter()
            .map(|provider| provider.name)
            .collect::<HashSet<_>>();
        assert_eq!(
            names,
            HashSet::from(["火山 Agent Plan".to_string(), "Codex".to_string()])
        );
        let codex = db
            .gateway_list_providers()
            .unwrap()
            .into_iter()
            .find(|provider| provider.name == "Codex")
            .unwrap();
        assert_eq!(
            db.gateway_list_accounts()
                .unwrap()
                .iter()
                .filter(|account| account.provider_id == codex.id)
                .count(),
            2,
            "同上游的两个来源应成为一张卡下的两个账号"
        );
        let codex_offerings = db
            .gateway_list_offerings()
            .unwrap()
            .into_iter()
            .filter(|offering| offering.provider_id == codex.id)
            .count();
        assert!(codex_offerings >= 2);

        let before = db.gateway_list_providers().unwrap().len();
        sync_provider_sources(&db).unwrap();
        assert_eq!(
            db.gateway_list_providers().unwrap().len(),
            before,
            "重复点击同步不能新增卡"
        );
    }

    #[test]
    fn consolidation_keeps_accounts_and_models_of_same_upstream_sources() {
        let db = Database::memory().unwrap();
        let now = chrono::Utc::now().timestamp();
        let provider = |id: &str, name: &str, protocol: UpstreamProtocol| GatewayProvider {
            id: id.into(),
            name: name.into(),
            protocol,
            base_url: "https://ark.cn-beijing.volces.com/api/plan".into(),
            headers: BTreeMap::new(),
            proxy_url: None,
            extra_body: serde_json::json!({}),
            enabled: true,
            source_kind: Some("shared_provider".into()),
            source_ref: Some(id.into()),
            source_fingerprint: None,
            created_at: now,
            updated_at: now,
        };
        let claude = provider(
            "claude-source",
            "火山 Agent Plan",
            UpstreamProtocol::AnthropicMessages,
        );
        let codex = provider(
            "codex-source",
            "火山 Agent Plan",
            UpstreamProtocol::OpenAiResponses,
        );
        db.gateway_upsert_provider(&claude).unwrap();
        db.gateway_upsert_provider(&codex).unwrap();
        let model = crate::gateway::types::GatewayModel {
            id: "model".into(),
            client_id: "glm-5.3-flash".into(),
            display_name: "GLM-5.3-Flash".into(),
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
        };
        db.gateway_upsert_model(&model).unwrap();
        for (id, provider_id, upstream) in [
            ("o-claude", "claude-source", "glm-5.3-flash[1M]"),
            ("o-codex", "codex-source", "glm-5.3"),
        ] {
            db.gateway_upsert_offering(&crate::gateway::types::GatewayOffering {
                id: id.into(),
                provider_id: provider_id.into(),
                model_id: model.id.clone(),
                upstream_model: upstream.into(),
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
        let account = |id: &str, provider_id: &str| crate::gateway::types::GatewayAccount {
            id: id.into(),
            provider_id: provider_id.into(),
            label: id.into(),
            kind: GatewayCredentialKind::ApiKey,
            credential_key: format!("secret-{id}"),
            auth_provider: None,
            managed_account_id: None,
            enabled: true,
            weight: 1,
            priority: 0,
            draining: false,
            source_kind: Some("agent_provider".into()),
            source_ref: Some(id.into()),
            source_fingerprint: None,
            created_at: now,
            updated_at: now,
        };
        db.gateway_upsert_account(&account("a-claude", "claude-source"))
            .unwrap();
        db.gateway_upsert_account(&account("a-codex", "codex-source"))
            .unwrap();
        db.gateway_set_shared_provider_record("claude-source", true)
            .unwrap();
        db.gateway_set_shared_provider_record("codex-source", false)
            .unwrap();

        consolidate_shared_providers(&db).unwrap();

        let providers = db.gateway_list_providers().unwrap();
        assert_eq!(providers.len(), 1);
        assert_eq!(providers[0].id, "claude-source");
        assert_eq!(
            db.gateway_list_offerings().unwrap().len(),
            2,
            "两个协议的上游映射都要保留"
        );
        assert_eq!(db.gateway_list_accounts().unwrap().len(), 2);
        assert!(db
            .gateway_list_accounts()
            .unwrap()
            .iter()
            .all(|item| item.provider_id == "claude-source"));
        assert_eq!(
            db.gateway_shared_provider_records().unwrap(),
            vec!["claude-source".to_string()]
        );
    }

    #[test]
    fn consolidation_never_drops_shared_group_members() {
        let db = Database::memory().unwrap();
        let now = chrono::Utc::now().timestamp();
        let provider = |id: &str| GatewayProvider {
            id: id.into(),
            name: "Relay".into(),
            protocol: UpstreamProtocol::OpenAiResponses,
            base_url: "https://relay.example".into(),
            headers: BTreeMap::new(),
            proxy_url: None,
            extra_body: serde_json::json!({}),
            enabled: true,
            source_kind: Some("shared_provider".into()),
            source_ref: Some(id.into()),
            source_fingerprint: None,
            created_at: now,
            updated_at: now,
        };
        db.gateway_upsert_provider(&provider("p1")).unwrap();
        db.gateway_upsert_provider(&provider("p2")).unwrap();
        let model = crate::gateway::types::GatewayModel {
            id: "m".into(),
            client_id: "client".into(),
            display_name: "Client".into(),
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
        };
        db.gateway_upsert_model(&model).unwrap();
        for (offering_id, provider_id) in [("o1", "p1"), ("o2", "p2")] {
            db.gateway_upsert_offering(&crate::gateway::types::GatewayOffering {
                id: offering_id.into(),
                provider_id: provider_id.into(),
                model_id: "m".into(),
                upstream_model: "model".into(),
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
        let group = ensure_shared_group(&db).unwrap();
        db.gateway_upsert_group_model(&crate::gateway::types::GatewayGroupModel {
            id: "gm".into(),
            group_id: group.id.clone(),
            model_id: "m".into(),
            priority: 0,
            weight: 1,
            enabled: true,
            model_policy: group.model_policy.clone(),
            created_at: now,
            updated_at: now,
        })
        .unwrap();
        for (member_id, offering_id) in [("mem1", "o1"), ("mem2", "o2")] {
            db.gateway_set_group_member(&GatewayGroupMember {
                id: member_id.into(),
                group_id: group.id.clone(),
                group_model_id: Some("gm".into()),
                offering_id: offering_id.into(),
                priority: 0,
                weight: 1,
                enabled: true,
                account_policy_override: None,
                created_at: now,
                updated_at: now,
            })
            .unwrap();
        }
        db.gateway_set_shared_provider_record("p1", true).unwrap();

        consolidate_shared_providers(&db).unwrap();

        let members = db.gateway_list_group_members(&group.id).unwrap();
        assert_eq!(members.len(), 1, "同一组里的同模型重复映射应合并成一个成员");
        assert!(members[0].enabled, "合并后共享池成员必须仍然可用");
        let offerings = db.gateway_list_offerings().unwrap();
        assert!(
            offerings
                .iter()
                .any(|item| item.id == members[0].offering_id),
            "成员必须指向一个有效的上游映射"
        );
    }

    #[test]
    fn shared_pool_membership_for_an_offering_follows_the_provider_switch() {
        let db = Database::memory().unwrap();
        let candidate = |provider: &str, base: &str| GatewayImportCandidate {
            source_kind: "agent_provider".into(),
            source_ref: format!("claude:{provider}"),
            display_name: provider.into(),
            protocol: UpstreamProtocol::OpenAiResponses,
            base_url: base.into(),
            models: vec!["example-client-model".into()],
            auth_kind: GatewayCredentialKind::ApiKey,
            auth_provider: None,
            managed_account_id: None,
            fingerprint: format!("fp-{provider}"),
            already_imported: false,
            changed: false,
            needs_api_key: true,
        };
        apply_candidate(&db, &candidate("one", "https://one.example")).unwrap();
        let provider = db.gateway_list_providers().unwrap().remove(0);

        set_shared_provider(&db, &provider.id, true).unwrap();
        assert!(db
            .gateway_list_group_members(SHARED_GROUP_ID)
            .unwrap()
            .iter()
            .all(|member| member.enabled));

        set_shared_provider(&db, &provider.id, false).unwrap();
        assert!(db
            .gateway_list_group_members(SHARED_GROUP_ID)
            .unwrap()
            .iter()
            .all(|member| !member.enabled));
    }

    #[test]
    fn partially_imported_source_is_offered_again() {
        let db = Database::memory().unwrap();
        let provider = Provider::with_id(
            "p1".into(),
            "Relay".into(),
            json!({
                "env": {
                    "ANTHROPIC_BASE_URL": "https://relay.example",
                    "ANTHROPIC_MODEL": "model-a",
                    "ANTHROPIC_DEFAULT_SONNET_MODEL": "model-b",
                }
            }),
            None,
        );
        db.save_provider(&AppType::Claude, &provider).unwrap();
        let candidate = scan_agent_providers(&db, &AppType::Claude, &[])
            .unwrap()
            .remove(0);
        assert_eq!(candidate.models.len(), 2);

        // 模拟上一轮在写第二个映射时失败：provider 和第一个映射已落库。
        let mut partial = candidate.clone();
        partial.models = vec!["model-a".into()];
        apply_candidate(&db, &partial).unwrap();

        let rescan =
            scan_agent_providers(&db, &AppType::Claude, &db.gateway_list_providers().unwrap())
                .unwrap()
                .remove(0);
        assert!(
            !rescan.already_imported,
            "缺模型映射的半成品不能标成已导入，否则无法补全"
        );
        apply_candidate(&db, &rescan).unwrap();
        let offerings = db.gateway_list_offerings().unwrap();
        assert_eq!(offerings.len(), 2);
        let complete =
            scan_agent_providers(&db, &AppType::Claude, &db.gateway_list_providers().unwrap())
                .unwrap()
                .remove(0);
        assert!(complete.already_imported);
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
