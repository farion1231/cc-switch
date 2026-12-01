use super::{
    get_zcode_provider_config_path, provider_config_to_rule, read_provider_rules,
    read_zcode_provider_config, remove_provider_rule, upsert_provider_rule, with_zcode_file_lock,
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
const ROUTE_MODEL: &str = "cc-switch";

pub(crate) fn has_route_model(provider: &Provider) -> bool {
    provider.settings_config["models"]
        .as_object()
        .is_some_and(|models| !models.is_empty())
}

/// Project each retry candidate into the existing Messages adapter. The stable
/// client model follows the first configured model even across vendors.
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

/// Publish a stable default plus the card's explicit models, including their token limits.
fn route_profile(url: &str, provider: &Provider) -> Result<ZCodeProviderConfig, AppError> {
    let mut profile: ZCodeProviderConfig = serde_json::from_value(provider.settings_config.clone())
        .map_err(|error| AppError::InvalidInput(format!("Invalid ZCode provider: {error}")))?;
    let primary = profile
        .models
        .first()
        .ok_or_else(|| {
            AppError::InvalidInput("Configure at least one model for the ZCode route".into())
        })?
        .1
        .clone();
    profile.models.shift_insert(0, ROUTE_MODEL.into(), primary);
    Ok(ZCodeProviderConfig {
        kind: "anthropic".into(),
        name: Some("CC Switch".into()),
        enabled: Some(true),
        options: ZCodeProviderOptions {
            base_url: Some(format!("{url}/zcode/v1")),
            api_key: Some(PROXY_TOKEN_PLACEHOLDER.into()),
            ..Default::default()
        },
        models: profile.models,
        ..Default::default()
    })
}

pub(crate) fn write_route(
    db: &Database,
    op: &str,
    route: Option<(&str, &Provider)>,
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
        let selected = selection
            .as_ref()
            .is_some_and(|s| s["providerId"] == ROUTE_PROVIDER_ID);
        let existing = read_provider_rules(&doc)
            .into_iter()
            .find(|r| r["providerId"] == ROUTE_PROVIDER_ID);
        let owned = old.is_some()
            && existing.as_ref().is_some_and(|r| {
                r.pointer("/config/access/apiKey").and_then(Value::as_str)
                    == Some(PROXY_TOKEN_PLACEHOLDER)
            });
        if let Some((url, provider)) = route {
            if existing.is_some() && !owned {
                return Err(AppError::Config(format!(
                    "ZCode already has a provider named {ROUTE_PROVIDER_ID}"
                )));
            }
            let profile = route_profile(url, provider)?;
            let rule = provider_config_to_rule(ROUTE_PROVIDER_ID, &profile);
            if old.is_none() {
                restore.insert("fileExisted".into(), json!(path.exists()));
                if let Some(selection) = &selection {
                    restore.insert("selection".into(), selection.clone());
                }
            }
            upsert_provider_rule(
                &mut doc,
                ROUTE_PROVIDER_ID,
                rule.clone(),
                Some(&profile.models),
            )?;
            let model_id = selection.as_ref().and_then(|s| s["modelId"].as_str());
            if old.is_none()
                || (selected && !model_id.is_some_and(|id| profile.models.contains_key(id)))
            {
                // ZCode falls back to the first visible provider if reasoningLevel is absent.
                doc["config"]["defaultModelSelection"] = json!({"providerId":ROUTE_PROVIDER_ID, "modelId":ROUTE_MODEL, "options":{"reasoningLevel":"enabled"}});
            }
            pending.state.as_mut().expect("mode transition").contract = Some(Contract {
                version: crate::mode::contract::CONTRACT_VERSION,
                key: crate::live::engine::sha256_hex(rule.to_string().as_bytes()),
                exclusive: restore.clone(),
            });
        } else if owned {
            remove_provider_rule(&mut doc, ROUTE_PROVIDER_ID);
            if selected {
                if let Some(previous) = restore.get("selection") {
                    doc["config"]["defaultModelSelection"] = previous.clone();
                }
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
