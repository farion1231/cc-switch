//! Codex OAuth model list service.
//!
//! ChatGPT Codex exposes models through `chatgpt.com/backend-api/codex/models`,
//! which is not an OpenAI-compatible `/v1/models` endpoint.

use crate::proxy::providers::codex_oauth_auth::{
    CODEX_OAUTH_CLIENT_VERSION, CODEX_OAUTH_ORIGINATOR,
};
use serde::Serialize;

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CodexFetchedModel {
    pub id: String,
    pub owned_by: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reasoning_efforts: Option<Vec<String>>,
}
use serde_json::Value;
use std::time::Duration;

pub(crate) const CODEX_OAUTH_MODELS_URL: &str = "https://chatgpt.com/backend-api/codex/models";
const CODEX_OAUTH_FETCH_TIMEOUT_SECS: u64 = 15;
const ERROR_BODY_MAX_CHARS: usize = 512;

pub async fn fetch_models_with_token(
    token: &str,
    account_id: &str,
) -> Result<Vec<CodexFetchedModel>, String> {
    let client = crate::proxy::http_client::get();
    let response = build_models_request(&client, token, account_id)
        .send()
        .await
        .map_err(|e| format!("Request failed: {e}"))?;

    let status = response.status();
    if !status.is_success() {
        let body = truncate_body(response.text().await.unwrap_or_default());
        return Err(format!("HTTP {status}: {body}"));
    }

    let value: Value = response
        .json()
        .await
        .map_err(|e| format!("Failed to parse response: {e}"))?;

    Ok(parse_models(value))
}

fn build_models_request(
    client: &reqwest::Client,
    token: &str,
    account_id: &str,
) -> reqwest::RequestBuilder {
    client
        .get(CODEX_OAUTH_MODELS_URL)
        .query(&[("client_version", CODEX_OAUTH_CLIENT_VERSION)])
        .header("Authorization", format!("Bearer {token}"))
        .header("originator", CODEX_OAUTH_ORIGINATOR)
        .header("version", CODEX_OAUTH_CLIENT_VERSION)
        .header("chatgpt-account-id", account_id)
        .timeout(Duration::from_secs(CODEX_OAUTH_FETCH_TIMEOUT_SECS))
}

fn parse_models(value: Value) -> Vec<CodexFetchedModel> {
    let entries = value
        .get("data")
        .and_then(Value::as_array)
        .or_else(|| value.get("models").and_then(Value::as_array))
        .or_else(|| value.get("items").and_then(Value::as_array))
        .or_else(|| value.as_array());

    let mut models = Vec::new();

    if let Some(entries) = entries {
        for entry in entries {
            push_model_entry(&mut models, entry, None);
        }
    }

    if let Some(model_map) = value.get("models").and_then(Value::as_object) {
        for (key, entry) in model_map {
            push_model_entry(&mut models, entry, Some(key));
        }
    }

    // ID-only fallbacks must not shadow a later explicit capability declaration.
    models.sort_by(|a, b| {
        a.id.cmp(&b.id).then_with(|| {
            a.reasoning_efforts
                .is_none()
                .cmp(&b.reasoning_efforts.is_none())
        })
    });
    models.dedup_by(|a, b| a.id == b.id);
    models
}

fn push_model_entry(models: &mut Vec<CodexFetchedModel>, entry: &Value, fallback_id: Option<&str>) {
    if let Some(id) = entry.as_str().map(str::trim).filter(|id| !id.is_empty()) {
        models.push(CodexFetchedModel {
            id: id.to_string(),
            owned_by: Some("Codex".to_string()),
            reasoning_efforts: None,
        });
        return;
    }

    let Some(obj) = entry.as_object() else {
        if let Some(id) = fallback_id.map(str::trim).filter(|id| !id.is_empty()) {
            models.push(CodexFetchedModel {
                id: id.to_string(),
                owned_by: Some("Codex".to_string()),
                reasoning_efforts: None,
            });
        }
        return;
    };

    let Some(id) = string_field(obj, &["slug", "id", "model", "name"]).or_else(|| {
        fallback_id
            .map(str::trim)
            .filter(|id| !id.is_empty())
            .map(str::to_string)
    }) else {
        return;
    };
    let owned_by = string_field(
        obj,
        &[
            "owned_by", "ownedBy", "provider", "vendor", "category", "owner",
        ],
    )
    .or_else(|| Some("Codex".to_string()));

    let levels = entry
        .get("supported_reasoning_levels")
        .and_then(Value::as_array);
    let mut reasoning_efforts = Vec::new();
    for level in levels.into_iter().flatten() {
        let Some(effort) = level.get("effort").and_then(Value::as_str) else {
            continue;
        };
        let effort = effort.trim();
        // Preserve new upstream values as data. Dropping them would turn an
        // unsupported reasoning model into an apparently non-reasoning one.
        if !effort.is_empty() && !reasoning_efforts.iter().any(|value| value == effort) {
            reasoning_efforts.push(effort.to_owned());
        }
    }
    models.push(CodexFetchedModel {
        id,
        owned_by,
        reasoning_efforts: levels.and_then(|levels| {
            // A malformed nonempty declaration is unknown, not an explicit
            // declaration that the model cannot reason.
            (levels.is_empty() || !reasoning_efforts.is_empty()).then_some(reasoning_efforts)
        }),
    });
}

fn string_field(obj: &serde_json::Map<String, Value>, keys: &[&str]) -> Option<String> {
    keys.iter()
        .filter_map(|key| obj.get(*key))
        .filter_map(Value::as_str)
        .map(str::trim)
        .find(|value| !value.is_empty())
        .map(str::to_string)
}

fn truncate_body(body: String) -> String {
    if body.chars().count() <= ERROR_BODY_MAX_CHARS {
        body
    } else {
        let mut s: String = body.chars().take(ERROR_BODY_MAX_CHARS).collect();
        s.push_str("...");
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn codex_oauth_model_discovery_uses_current_client_identity() {
        let request = build_models_request(&reqwest::Client::new(), "test-token", "test-account")
            .build()
            .unwrap();
        assert_eq!(request.headers()["authorization"], "Bearer test-token");
        assert_eq!(request.headers()["chatgpt-account-id"], "test-account");
        assert_eq!(request.headers()["originator"], "codex_cli_rs");
        let version = request
            .url()
            .query_pairs()
            .find(|(key, _)| key == "client_version")
            .unwrap()
            .1
            .into_owned();
        let parts: Vec<u32> = version
            .split('.')
            .map(|part| part.parse().unwrap())
            .collect();
        // The catalog gate can exceed a model's advertised minimal_client_version.
        assert!(parts.as_slice() >= [0, 169, 0].as_slice());
        assert_eq!(request.headers()["version"], version);
        let models = parse_models(json!({"models": [
            {"slug": "gpt-6.1-sol", "minimal_client_version": "0.153.0"},
            {"slug": "gpt-6-sol", "minimal_client_version": "0.155.0"}
        ]}));
        assert_eq!(models[0].id, "gpt-6-sol");
        assert_eq!(models[1].id, "gpt-6.1-sol");
    }

    #[test]
    fn preserves_declared_reasoning_wire_values() {
        let models = parse_models(
            json!({"models": [{"slug":"example", "supported_reasoning_levels":[
                {"effort":"low"}, {"effort":"high"}, {"effort":"max"},
                {"effort":"low"}, {"effort":"unknown"}, {}, {"effort":false}
            ]}]}),
        );
        assert_eq!(
            models[0].reasoning_efforts,
            Some(vec![
                "low".into(),
                "high".into(),
                "max".into(),
                "unknown".into()
            ])
        );
        let unknown = parse_models(json!({"models":["unknown"]}));
        assert!(unknown[0].reasoning_efforts.is_none());
        assert!(serde_json::to_value(&unknown[0])
            .unwrap()
            .get("reasoningEfforts")
            .is_none());
    }

    #[test]
    fn prefers_declared_capabilities_over_id_only_duplicate_entries() {
        for value in [
            json!({"models":["example",{"slug":"example","supported_reasoning_levels":[{"effort":"low"}]}]}),
            json!({"data":["example"],"models":{"example":{"supported_reasoning_levels":[]}}}),
        ] {
            let models = parse_models(value);
            assert_eq!(models.len(), 1);
            assert!(models[0].reasoning_efforts.is_some());
        }
    }

    #[test]
    fn distinguishes_missing_capabilities_from_explicit_empty_or_unsupported_levels() {
        let models = parse_models(json!({"models":[
            {"slug":"absent"},
            {"slug":"empty","supported_reasoning_levels":[]},
            {"slug":"future","supported_reasoning_levels":[{"effort":"unsupported"}]},
            {"slug":"ultra","supported_reasoning_levels":[{"effort":"ultra"}]}
        ]}));
        assert_eq!(models[0].reasoning_efforts, None);
        assert_eq!(models[1].reasoning_efforts, Some(vec![]));
        assert_eq!(
            models[2].reasoning_efforts,
            Some(vec!["unsupported".into()])
        );
        assert_eq!(models[3].reasoning_efforts, Some(vec!["ultra".into()]));
        assert_eq!(
            serde_json::to_value(&models[1]).unwrap()["reasoningEfforts"],
            json!([])
        );
        let malformed = parse_models(json!({"models":[
            {"slug":"malformed","supported_reasoning_levels":[{}, {"effort":false}, {"effort":"  "}]}
        ]}));
        assert_eq!(malformed[0].reasoning_efforts, None);
    }

    #[test]
    fn parse_codex_oauth_models_preserves_gpt_6_2_astra() {
        let models = parse_models(json!({
            "models": [
                { "slug": "gpt-6.2-astra", "display_name": "GPT-6.2 Astra" }
            ]
        }));

        assert_eq!(models.len(), 1);
        assert_eq!(models[0].id, "gpt-6.2-astra");
        assert_eq!(models[0].owned_by.as_deref(), Some("Codex"));
    }

    #[test]
    fn parse_codex_oauth_models_accepts_openai_style_data() {
        let models = parse_models(json!({
            "data": [
                { "id": "gpt-5.4", "owned_by": "openai" },
                { "id": "gpt-5.4-mini", "ownedBy": "openai" }
            ]
        }));

        assert_eq!(models.len(), 2);
        assert_eq!(models[0].id, "gpt-5.4");
        assert_eq!(models[0].owned_by.as_deref(), Some("openai"));
        assert_eq!(models[1].id, "gpt-5.4-mini");
        assert_eq!(models[1].owned_by.as_deref(), Some("openai"));
    }

    #[test]
    fn parse_codex_oauth_models_accepts_model_list_shape() {
        let models = parse_models(json!({
            "models": [
                { "slug": "gpt-5.3-codex", "display_name": "GPT-5.3 Codex" },
                "gpt-5.5"
            ]
        }));

        assert_eq!(
            models.into_iter().map(|model| model.id).collect::<Vec<_>>(),
            vec!["gpt-5.3-codex".to_string(), "gpt-5.5".to_string()]
        );
    }

    #[test]
    fn parse_codex_oauth_models_deduplicates_ids() {
        let models = parse_models(json!({
            "data": [
                { "id": "gpt-5.4" },
                { "model": "gpt-5.4" }
            ]
        }));

        assert_eq!(models.len(), 1);
        assert_eq!(models[0].id, "gpt-5.4");
    }

    #[test]
    fn parse_codex_oauth_models_accepts_model_map_shape() {
        let models = parse_models(json!({
            "models": {
                "gpt-5.4": { "display_name": "GPT-5.4" },
                "gpt-5.5": { "slug": "gpt-5.5" }
            }
        }));

        assert_eq!(
            models.into_iter().map(|model| model.id).collect::<Vec<_>>(),
            vec!["gpt-5.4".to_string(), "gpt-5.5".to_string()]
        );
    }
}
