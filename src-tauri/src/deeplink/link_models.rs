//! Capabilities of the linked model, read from the provider link's `config` payload.
//!
//! A site can describe the model it links (`model=`) under `config.models`, either keyed by the
//! model id (`{"models": {"<id>": {...}}}`) or as a list (`{"models": [{"id": "<id>", ...}]}`),
//! using the app's own field names. Only the fields below are taken, each type-checked, and only
//! toward "supported" (a `false` or a text-only input list is never written), the same rule as the
//! provider forms' metadata fill. Anything else in the entry is ignored, so a link can't smuggle
//! other settings into the client config this way.

use serde_json::{json, Map, Value};

/// Token counts above this are treated as typos and dropped.
const MAX_LINK_TOKENS: u64 = 100_000_000;

/// Which app's model-entry vocabulary to read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ModelShape {
    /// OpenCode, MiniMax Code, DeepSeek Harness: `limit`, `modalities`, `reasoning`, `attachment`.
    OpenCode,
    /// ZCode: as OpenCode, but `reasoning` is `{ "enabled": true }`.
    ZCode,
    /// OpenClaw, Pi, Oh My Pi: `input`, `reasoning`, `contextWindow`, `maxTokens`.
    PiFamily,
    /// Hermes: `context_length`, `supports_vision`.
    Hermes,
    /// WorkBuddy: `maxInputTokens`, `maxOutputTokens`, `supportsImages`, `supportsReasoning`.
    WorkBuddy,
    /// Kimi Code: `max_context_size`, `capabilities`.
    Kimi,
}

/// Kimi capability names the link may add (`tool_use` is always written by the builder).
const KIMI_CAPABILITIES: &[&str] = &["image_in", "video_in", "thinking", "always_thinking"];

/// The entry for `model` under `config.models`, if the link carries one.
pub(super) fn linked_model_entry<'a>(
    config: Option<&'a Value>,
    model: &str,
) -> Option<&'a Map<String, Value>> {
    let models = config?.get("models")?;
    match models {
        Value::Object(map) => map.get(model)?.as_object(),
        Value::Array(list) => list
            .iter()
            .filter_map(Value::as_object)
            .find(|entry| entry.get("id").and_then(Value::as_str) == Some(model)),
        _ => None,
    }
}

fn tokens(entry: &Map<String, Value>, key: &str) -> Option<u64> {
    entry
        .get(key)?
        .as_u64()
        .filter(|n| (1..=MAX_LINK_TOKENS).contains(n))
}

fn is_true(entry: &Map<String, Value>, key: &str) -> bool {
    entry.get(key).and_then(Value::as_bool) == Some(true)
}

/// `true` when the list names `image` (only `text` / `image` are understood; others are ignored).
fn lists_image(value: Option<&Value>) -> bool {
    value
        .and_then(Value::as_array)
        .is_some_and(|items| items.iter().any(|v| v.as_str() == Some("image")))
}

/// Fields to merge into the model entry the builder writes. Empty when the link carries none.
pub(super) fn linked_model_fields(
    entry: Option<&Map<String, Value>>,
    shape: ModelShape,
) -> Map<String, Value> {
    let mut out = Map::new();
    let Some(entry) = entry else {
        return out;
    };
    match shape {
        ModelShape::OpenCode | ModelShape::ZCode => {
            if let Some(limit) = entry.get("limit").and_then(Value::as_object) {
                let mut clean = Map::new();
                for key in ["context", "output"] {
                    if let Some(n) = tokens(limit, key) {
                        clean.insert(key.to_string(), json!(n));
                    }
                }
                if !clean.is_empty() {
                    out.insert("limit".to_string(), clean.into());
                }
            }
            let input = entry.get("modalities").and_then(|m| m.get("input"));
            if lists_image(input) {
                out.insert(
                    "modalities".to_string(),
                    json!({ "input": ["text", "image"], "output": ["text"] }),
                );
            }
            let reasoning = entry.get("reasoning");
            let reasons = reasoning.and_then(Value::as_bool) == Some(true)
                || reasoning
                    .and_then(|r| r.get("enabled"))
                    .and_then(Value::as_bool)
                    == Some(true);
            if reasons {
                let value = if shape == ModelShape::ZCode {
                    json!({ "enabled": true })
                } else {
                    json!(true)
                };
                out.insert("reasoning".to_string(), value);
            }
            if shape == ModelShape::OpenCode && is_true(entry, "attachment") {
                out.insert("attachment".to_string(), json!(true));
            }
        }
        ModelShape::PiFamily => {
            if lists_image(entry.get("input")) {
                out.insert("input".to_string(), json!(["text", "image"]));
            }
            if is_true(entry, "reasoning") {
                out.insert("reasoning".to_string(), json!(true));
            }
            for key in ["contextWindow", "maxTokens"] {
                if let Some(n) = tokens(entry, key) {
                    out.insert(key.to_string(), json!(n));
                }
            }
        }
        ModelShape::Hermes => {
            if let Some(n) = tokens(entry, "context_length") {
                out.insert("context_length".to_string(), json!(n));
            }
            if is_true(entry, "supports_vision") {
                out.insert("supports_vision".to_string(), json!(true));
            }
        }
        ModelShape::WorkBuddy => {
            for key in ["maxInputTokens", "maxOutputTokens"] {
                if let Some(n) = tokens(entry, key) {
                    out.insert(key.to_string(), json!(n));
                }
            }
            for key in ["supportsImages", "supportsReasoning"] {
                if is_true(entry, key) {
                    out.insert(key.to_string(), json!(true));
                }
            }
        }
        ModelShape::Kimi => {
            if let Some(n) = tokens(entry, "max_context_size") {
                out.insert("max_context_size".to_string(), json!(n));
            }
            let caps: Vec<&str> = entry
                .get("capabilities")
                .and_then(Value::as_array)
                .map(|items| {
                    KIMI_CAPABILITIES
                        .iter()
                        .copied()
                        .filter(|cap| items.iter().any(|v| v.as_str() == Some(cap)))
                        .collect()
                })
                .unwrap_or_default();
            if !caps.is_empty() {
                out.insert("capabilities".to_string(), json!(caps));
            }
        }
    }
    out
}
