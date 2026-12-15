//! Opt-in native Responses model discovery. Import only capabilities,
//! never prompts, headers, credentials or tools from the catalog.
use super::{FetchedModel, ModelsResponse};
use crate::codex_config::{codex_reasoning_level_description, CatalogExtras};
use serde_json::{json, Value};
use std::collections::HashSet;

pub(super) fn endpoint(candidate: &str) -> Result<String, String> {
    let mut url = url::Url::parse(candidate).map_err(|_| "Invalid Codex models URL")?;
    if !matches!(url.scheme(), "https" | "http")
        || !url.username().is_empty()
        || url.password().is_some()
        || url.fragment().is_some()
        || url.query().is_some()
    {
        return Err("Expected a Codex models URL without credentials, fragment or query".into());
    }
    url.query_pairs_mut()
        .append_pair("client_version", "0.177.3");
    Ok(url.into())
}

pub(super) fn parse(response: ModelsResponse) -> Result<Vec<FetchedModel>, String> {
    const INVALID: &str = "Incomplete or ambiguous Codex model catalog";
    let mut ids = HashSet::new();
    let mut out = Vec::new();
    let entries = response
        .models
        .as_ref()
        .and_then(Value::as_array)
        .ok_or(INVALID)?;
    for m in entries {
        if m["visibility"] != "list" || m["supported_in_api"] != true {
            continue;
        }
        let id = m["slug"]
            .as_str()
            .filter(|s| {
                !s.is_empty()
                    && s.len() <= 160
                    && s.bytes()
                        .all(|c| c.is_ascii_alphanumeric() || b"-._:/".contains(&c))
            })
            .ok_or(INVALID)?;
        if !ids.insert(id) {
            return Err(INVALID.into());
        }
        let mut levels = vec![];
        for level in m["supported_reasoning_levels"].as_array().ok_or(INVALID)? {
            let name = level["effort"].as_str().ok_or(INVALID)?;
            if (name == "persistent" || codex_reasoning_level_description(name).is_some())
                && !levels.contains(&name)
            {
                levels.push(name);
            }
        }
        let default = m["default_reasoning_level"]
            .as_str()
            .filter(|d| *d != "persistent" && levels.contains(d))
            .ok_or(INVALID)?;
        let window = m["context_window"]
            .as_u64()
            .filter(|v| *v > 0 && *v <= u32::MAX as u64)
            .ok_or(INVALID)?;
        let extras: CatalogExtras = serde_json::from_value(m.clone()).map_err(|_| INVALID)?;
        if !extras.valid(window) {
            return Err(INVALID.into());
        }
        let modalities: Vec<_> = m["input_modalities"]
            .as_array()
            .ok_or(INVALID)?
            .iter()
            .filter_map(Value::as_str)
            .filter(|v| matches!(*v, "text" | "image" | "audio"))
            .collect();
        if !modalities.contains(&"text") {
            return Err(INVALID.into());
        }
        let mut fields = json!({
            "contextWindow":window,
            "reasoningLevels":levels,
            "defaultReasoningLevel":default,
            "fast": extras.supports_fast(),
            "lite":m["use_responses_lite"].as_bool().unwrap_or(false),
            "inputModalities":modalities,
            "nativeCatalog":extras
        });
        if let Some(v) = m["supports_parallel_tool_calls"].as_bool() {
            fields["supportsParallelToolCalls"] = json!(v);
        }
        out.push(FetchedModel {
            id: id.to_string(),
            owned_by: None,
            codex: Some(fields),
        });
    }
    if out.is_empty() {
        return Err("No visible API models in this Codex catalog".into());
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn row() -> Value {
        json!({"slug":"gpt-6.3-astra","visibility":"list","supported_in_api":true,
            "supported_reasoning_levels":[{"effort":"medium"},{"effort":"ultra"},{"effort":"persistent"},{"effort":"unknown"}],
            "default_reasoning_level":"medium","context_window":272000,"max_context_window":872000,
            "input_modalities":["text","image","audio"],"use_responses_lite":true,
            "additional_speed_tiers":["fast"],"service_tiers":[{"id":"priority","name":"Fast","description":"Faster"}],
            "base_instructions":"DO-NOT-COPY","apiKey":"DO-NOT-COPY"})
    }
    fn read(models: Value) -> Result<Vec<FetchedModel>, String> {
        parse(ModelsResponse {
            data: None,
            models: Some(models),
        })
    }
    #[test]
    fn versioned_endpoint_preserves_provider_and_path() {
        assert_eq!(
            endpoint("https://example.org/api/v1/models").unwrap(),
            "https://example.org/api/v1/models?client_version=0.177.3"
        );
        for u in [
            "https://example.org/models?q=1",
            "https://user@example.org/models",
            "file:///models",
        ] {
            assert!(endpoint(u).is_err());
        }
    }
    #[test]
    fn authorized_catalog_keeps_only_capabilities() {
        let mut hidden = row();
        hidden["visibility"] = json!("hide");
        let mut denied = row();
        denied["supported_in_api"] = json!(false);
        let mut small = row();
        small["slug"] = json!("basic");
        small["supported_reasoning_levels"] = json!([{"effort":"medium"}]);
        small["service_tiers"] = json!([]);
        small["additional_speed_tiers"] = json!([]);
        let rows = read(json!([hidden, denied, row(), small])).unwrap();
        assert_eq!(rows.len(), 2);
        let first = rows[0].codex.as_ref().unwrap();
        assert_eq!(
            first["reasoningLevels"],
            json!(["medium", "ultra", "persistent"])
        );
        assert_eq!(first["nativeCatalog"]["max_context_window"], 872000);
        assert_eq!(first["fast"], true);
        assert_eq!(first["lite"], true);
        assert!(!first.to_string().contains("DO-NOT-COPY"));
        assert_eq!(
            rows[1].codex.as_ref().unwrap()["reasoningLevels"],
            json!(["medium"])
        );
        assert_eq!(rows[1].codex.as_ref().unwrap()["fast"], false);
    }
    #[test]
    fn broken_or_ambiguous_response_never_replaces_catalog() {
        assert!(read(json!([row(), row()])).is_err());
        for k in [
            "slug",
            "context_window",
            "default_reasoning_level",
            "supported_reasoning_levels",
        ] {
            let mut r = row();
            r[k] = Value::Null;
            assert!(read(json!([r])).is_err());
        }
        assert!(read(json!([])).is_err());
    }
}
