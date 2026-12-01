use super::{
    clear_leaf, get_zcode_provider_config_path, is_exact_model_rule, provider_config_to_rule,
    read_provider_rules, read_zcode_provider_config, remove_provider_rule, set_leaf,
    upsert_provider_rule, with_zcode_file_lock,
};
use crate::database::Database;
use crate::error::AppError;
use crate::live::engine::LiveFile;
use crate::live::patch::WholeFile;
use crate::live::project::claude::PROXY_TOKEN_PLACEHOLDER;
use crate::mode::operation::{AppWrite, FileChange};
use crate::mode::state::{mode_state, Contract, PendingTarget};
use crate::provider::{Provider, ZCodeProviderConfig, ZCodeProviderOptions};
use serde_json::{json, Value};

pub(crate) const ROUTE_PROVIDER_ID: &str = "cc-switch-route";
const STACK_PREFIX: &str = "cc-switch-stack:";

pub(crate) fn is_route_provider_id(id: &str) -> bool {
    id == ROUTE_PROVIDER_ID || id.starts_with(STACK_PREFIX)
}

const EFFORT_PATH: &[&str] = &["config", "optionSpecs", "reasoningLevel"];
// ZCode evaluates this map for the selected tier. The Messages adapter reads both
// fields: output_config.effort with thinking disabled would be forwarded as low.
const EFFORT_MAP: &str =
    r#"{ "thinking": { "type": "adaptive" }, "output_config": { "effort": reasoningLevel } }"#;

pub(crate) fn has_route_model(provider: &Provider) -> bool {
    provider.settings_config["models"]
        .as_object()
        .is_some_and(|models| !models.is_empty())
}

/// Keep the selected upstream model when available, including across retries.
pub(crate) fn prepare_upstream(provider: &mut Provider, requested: &str) {
    let config = &provider.settings_config;
    let models = config["models"].as_object();
    let model = models.and_then(|models| {
        if models.contains_key(requested) {
            Some(requested)
        } else {
            models.keys().next().map(String::as_str)
        }
    });
    let format = match config["kind"].as_str() {
        Some("openai") => "openai_responses",
        Some("openai-compatible") => "openai_chat",
        _ => "anthropic",
    };
    provider.settings_config = json!({
        "env": {
            "ANTHROPIC_BASE_URL": config.pointer("/options/baseURL"),
            "ANTHROPIC_API_KEY": config.pointer("/options/apiKey"),
            "ANTHROPIC_MODEL": model,
        },
        "api_format": format,
    });
}

/// Publish only models configured on this card. Older clients may still send the
/// former default alias; prepare_upstream handles it like any stale model ID.
fn route_profile(url: &str, provider: &Provider) -> Result<ZCodeProviderConfig, AppError> {
    let profile: ZCodeProviderConfig = serde_json::from_value(provider.settings_config.clone())
        .map_err(|error| AppError::InvalidInput(format!("Invalid ZCode provider: {error}")))?;
    if profile.models.is_empty() {
        return Err(AppError::InvalidInput(
            "Configure at least one model for the ZCode route".into(),
        ));
    }
    Ok(ZCodeProviderConfig {
        kind: "anthropic".into(),
        name: Some(provider.name.clone()),
        enabled: Some(true),
        options: ZCodeProviderOptions {
            base_url: Some(url.to_owned()),
            api_key: Some(PROXY_TOKEN_PLACEHOLDER.into()),
            ..Default::default()
        },
        models: profile.models,
        ..Default::default()
    })
}

fn subscription_efforts(provider: &Provider, model: &str) -> Vec<String> {
    use crate::proxy::providers::transform::{
        supports_max_reasoning_effort, supports_reasoning_effort,
    };
    const STANDARD: &[&str] = &["low", "medium", "high", "xhigh", "max"];
    if let Some(declared) = provider.settings_config["models"][model]
        .pointer("/reasoning/variants")
        .and_then(Value::as_array)
    {
        // Only expose tiers the Messages → Responses converter can carry. Codex
        // Ultra is a client-side multi-agent alias, not an ordinary inference tier.
        if (provider.is_xai_oauth() || provider.is_codex_oauth())
            && supports_reasoning_effort(model)
        {
            return declared
                .iter()
                .filter_map(Value::as_str)
                .filter(|level| {
                    STANDARD.contains(level)
                        && (*level != "max" || supports_max_reasoning_effort(model))
                })
                .map(str::to_owned)
                .collect();
        }
    }
    let levels = if provider.is_xai_oauth() {
        // Grok 4.5 supports up to high; 4.6 and 4.7 add xhigh, including fast/build variants.
        match model
            .strip_prefix("grok-")
            .and_then(|s| s.split('-').next())
        {
            Some("4.5") => &STANDARD[..3],
            Some("4.6" | "4.7") => &STANDARD[..4],
            _ => return Vec::new(),
        }
    } else if provider.is_codex_oauth() && supports_reasoning_effort(model) {
        if supports_max_reasoning_effort(model) {
            STANDARD
        } else {
            let mut levels = crate::codex_config::official_model_reasoning_levels(model);
            levels.retain(|level| STANDARD[..4].contains(&level.as_str()));
            return levels;
        }
    } else {
        return Vec::new();
    };
    levels.iter().map(|level| (*level).to_owned()).collect()
}

fn publish_efforts(doc: &mut Value, id: &str, provider: &Provider, profile: &ZCodeProviderConfig) {
    let rules = doc["config"]["modelConfigRules"]["providerModelRules"]
        .as_array_mut()
        .expect("upsert_provider_rule validated the model rules");
    // A new upstream can reuse the same model ID. Remove our old recommendations,
    // keeping unrelated properties and ZCode's separate manual rules.
    rules.retain_mut(|rule| {
        if rule["providerId"] == id
            && rule
                .pointer("/config/optionSpecs/reasoningLevel/map")
                .and_then(Value::as_str)
                == Some(EFFORT_MAP)
        {
            clear_leaf(rule, EFFORT_PATH);
            return rule.get("config").is_some();
        }
        true
    });
    for model in profile.models.keys() {
        let levels = subscription_efforts(provider, model);
        if levels.is_empty() {
            continue;
        }
        let index = rules
            .iter()
            .position(|r| is_exact_model_rule(r, id, model))
            .unwrap_or_else(|| {
                rules.push(json!({"providerId":id, "modelId":model}));
                rules.len() - 1
            });
        set_leaf(
            &mut rules[index],
            EFFORT_PATH,
            json!({"values":levels,"map": EFFORT_MAP}),
        );
    }
}

fn default_selection(
    doc: &Value,
    id: &str,
    profile: &ZCodeProviderConfig,
    previous: Option<&Value>,
) -> Value {
    let model = previous
        .and_then(|s| s["modelId"].as_str())
        .filter(|id| profile.models.contains_key(*id))
        .unwrap_or_else(|| profile.models.first().expect("nonempty route").0);
    let previous = previous.filter(|s| s["modelId"] == model);
    let old_level = previous
        .and_then(|s| s.pointer("/options/reasoningLevel"))
        .and_then(Value::as_str);
    let rules = &doc["config"]["modelConfigRules"];
    let levels = ["manualProviderModelRules", "providerModelRules"]
        .iter()
        .find_map(|key| {
            rules[key]
                .as_array()?
                .iter()
                .find(|r| is_exact_model_rule(r, id, model))?
                .pointer("/config/optionSpecs/reasoningLevel/values")?
                .as_array()
        });
    let catalog_default = profile.models[model]
        .reasoning
        .as_ref()
        .and_then(|r| r["defaultVariant"].as_str());
    let level = match levels {
        Some(levels) => old_level
            .filter(|old| levels.iter().any(|v| v == old))
            .or_else(|| catalog_default.filter(|d| levels.iter().any(|v| v == d)))
            .or_else(|| {
                levels
                    .iter()
                    .find(|v| **v == "high")
                    .or_else(|| levels.first())
                    .and_then(Value::as_str)
            }),
        None => old_level,
    }
    .unwrap_or("enabled");
    let mut selection = previous
        .cloned()
        .unwrap_or_else(|| json!({"providerId":id,"modelId":model}));
    selection["providerId"] = json!(id);
    selection["options"]["reasoningLevel"] = json!(level);
    selection
}

struct PublishedProfile<'a> {
    id: String,
    card: &'a Provider,
    profile: ZCodeProviderConfig,
}

fn published_profiles<'a>(
    route: Option<(&str, &'a Provider)>,
    members: &'a [crate::mode::stack::Member],
) -> Result<Vec<PublishedProfile<'a>>, AppError> {
    let Some((url, default)) = route else {
        return Ok(Vec::new());
    };
    if members.is_empty() {
        return Ok(vec![PublishedProfile {
            id: ROUTE_PROVIDER_ID.into(),
            card: default,
            profile: route_profile(&format!("{url}/zcode/v1"), default)?,
        }]);
    }
    members
        .iter()
        .map(|member| {
            let mut profile = route_profile(
                &format!("{url}/zcode/stack/{}/v1", member.key),
                &member.provider,
            )?;
            if members
                .iter()
                .any(|other| other.key != member.key && other.provider.name == member.provider.name)
            {
                profile.name = Some(format!("{} ({})", member.provider.name, member.provider.id));
            }
            Ok(PublishedProfile {
                id: format!("{STACK_PREFIX}{}", member.key),
                card: &member.provider,
                profile,
            })
        })
        .collect()
}

pub(crate) fn write_route(
    db: &Database,
    op: &str,
    route: Option<(&str, &Provider)>,
    members: &[crate::mode::stack::Member],
    mut pending: PendingTarget,
) -> Result<bool, AppError> {
    let path = get_zcode_provider_config_path();
    with_zcode_file_lock(&path, || {
        let write = AppWrite::begin(db, "zcode")?;
        let old = mode_state(&write.store, "zcode")?.contract;
        let mut restore = old
            .as_ref()
            .map(|c| c.exclusive.clone())
            .unwrap_or_default();
        let before = read_zcode_provider_config()?;
        let mut doc = before.clone();
        let selection = doc.pointer("/config/defaultModelSelection").cloned();
        let selected_id = selection.as_ref().and_then(|s| s["providerId"].as_str());
        // Older single-route contracts predate the explicit ownership list.
        let previous_ids: Vec<&str> = match restore.get("providerIds").and_then(Value::as_array) {
            Some(ids) => ids.iter().filter_map(Value::as_str).collect(),
            None if old.is_some() => vec![ROUTE_PROVIDER_ID],
            None => Vec::new(),
        };
        let existing = read_provider_rules(&doc);
        let owned = |rule: &Value| {
            rule["providerId"]
                .as_str()
                .is_some_and(|id| previous_ids.contains(&id))
                && rule
                    .pointer("/config/access/apiKey")
                    .and_then(Value::as_str)
                    == Some(PROXY_TOKEN_PLACEHOLDER)
        };
        let selected_owned = existing
            .iter()
            .any(|rule| owned(rule) && rule["providerId"].as_str() == selected_id);
        let cards = published_profiles(route, members)?;

        for rule in existing.iter().filter(|rule| owned(rule)) {
            let id = rule["providerId"].as_str().expect("owned rule has an ID");
            if !cards.iter().any(|card| card.id == id) {
                remove_provider_rule(&mut doc, id);
            }
        }

        if let Some((_, default)) = route {
            let default_card = cards
                .iter()
                .find(|card| card.card.id == default.id)
                .ok_or_else(|| {
                    AppError::Config("Missing default ZCode aggregation member".into())
                })?;
            let previous_default = restore
                .get("defaultId")
                .and_then(Value::as_str)
                .unwrap_or(ROUTE_PROVIDER_ID);
            let mut chosen = default_card;
            let mut contract_rules = Vec::new();
            for card in &cards {
                let PublishedProfile {
                    id,
                    card: provider,
                    profile,
                } = card;
                if existing.iter().any(|r| r["providerId"] == *id && !owned(r)) {
                    return Err(AppError::Config(format!(
                        "ZCode already has a provider named {id}"
                    )));
                }
                let rule = provider_config_to_rule(id, profile);
                upsert_provider_rule(&mut doc, id, rule.clone(), Some(&profile.models))?;
                publish_efforts(&mut doc, id, provider, profile);
                contract_rules.push(rule);
                if selected_id == Some(id) && selected_id != Some(previous_default) {
                    chosen = card;
                }
            }
            if old.is_none() || selected_owned {
                doc["config"]["defaultModelSelection"] = default_selection(
                    &doc,
                    &chosen.id,
                    &chosen.profile,
                    selection.as_ref().filter(|_| selected_owned),
                );
            }
            if old.is_none() {
                restore.insert("fileExisted".into(), json!(path.exists()));
                if let Some(selection) = &selection {
                    restore.insert("selection".into(), selection.clone());
                }
            }
            restore.insert(
                "providerIds".into(),
                json!(cards.iter().map(|card| &card.id).collect::<Vec<_>>()),
            );
            restore.insert("defaultId".into(), json!(default_card.id));
            pending.state.as_mut().expect("mode transition").contract = Some(Contract {
                version: crate::mode::contract::CONTRACT_VERSION,
                key: crate::live::engine::sha256_hex(json!(contract_rules).to_string().as_bytes()),
                exclusive: restore.clone(),
            });
        } else if selected_owned {
            if let Some(previous) = restore.get("selection") {
                doc["config"]["defaultModelSelection"] = previous.clone();
            }
        }
        let empty = json!({"schemaVersion":1,"config":{"providerConfigRules":{"providerRules":[]},
            "modelConfigRules":{"providerModelRules":[],"manualProviderModelRules":[]}}});
        let patch = if route.is_none()
            && restore.get("fileExisted") == Some(&Value::Bool(false))
            && doc == empty
        {
            WholeFile::Delete
        } else {
            WholeFile::Write(
                serde_json::to_vec_pretty(&doc)
                    .map_err(|source| AppError::JsonSerialize { source })?,
            )
        };
        let changes = (doc != before).then(|| FileChange {
            file: LiveFile::private(&path),
            patch: &patch,
        });
        let report = write.run(op, changes.as_slice(), pending)?;
        Ok(!report.changed.is_empty())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::proxy::providers::transform_responses::anthropic_to_responses;

    #[test]
    fn picker_and_responses_use_the_same_model_and_effort() {
        let mut doc = json!({});
        for (kind, name, model, expected) in [
            (
                "codex_oauth",
                "My ChatGPT",
                "gpt-6.2-astra",
                vec!["low", "medium", "high", "xhigh", "max"],
            ),
            (
                "xai_oauth",
                "My Grok",
                "grok-4.7",
                vec!["low", "medium", "high", "xhigh"],
            ),
        ] {
            let mut card = Provider::with_id(
                "sub".into(),
                name.into(),
                json!({"kind":"openai","models":{model: {"limit":{"context":272000}}}}),
                None,
            );
            card.meta.get_or_insert_with(Default::default).provider_type = Some(kind.into());
            let profile = route_profile("http://localhost", &card).unwrap();
            let rule = provider_config_to_rule(ROUTE_PROVIDER_ID, &profile);
            assert_eq!(rule["providerName"], name);
            assert_eq!(rule["config"]["modelOrder"], json!([model]));
            upsert_provider_rule(&mut doc, ROUTE_PROVIDER_ID, rule, Some(&profile.models)).unwrap();
            publish_efforts(&mut doc, ROUTE_PROVIDER_ID, &card, &profile);
            let smart = doc["config"]["modelConfigRules"]["providerModelRules"]
                .as_array()
                .unwrap();
            assert_eq!(smart.len(), 1);
            assert_eq!(smart[0]["config"]["properties"]["contextWindow"], 272000);
            assert_eq!(
                smart[0].pointer("/config/optionSpecs/reasoningLevel/values"),
                Some(&json!(expected))
            );
            let legacy = json!({"providerId":ROUTE_PROVIDER_ID,"modelId":"cc-switch","options":{"reasoningLevel":"enabled"}});
            let new = default_selection(&doc, ROUTE_PROVIDER_ID, &profile, Some(&legacy));
            assert_eq!(new["modelId"], model);
            assert_eq!(new["options"]["reasoningLevel"], "high");
            for level in expected {
                let pick = json!({"providerId":ROUTE_PROVIDER_ID,"modelId":model,"options":{"reasoningLevel":level}});
                assert_eq!(
                    default_selection(&doc, ROUTE_PROVIDER_ID, &profile, Some(&pick)),
                    pick
                );
                let request = json!({"model":model,"messages":[{"role":"user","content":"ok"}],"thinking":{"type":"adaptive"},"output_config":{"effort":level}});
                let wire =
                    anthropic_to_responses(request, None, card.is_codex_oauth(), false).unwrap();
                assert_eq!(wire["reasoning"]["effort"], level);
            }
        }
    }
}
