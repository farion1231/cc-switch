//! Opaque reasoning transport helpers shared by the Messages ↔ Responses bridge.
//!
//! The Anthropic Messages protocol has no field for an OpenAI Responses
//! `reasoning` item. To keep stateless tool loops lossless, the item is
//! carried in a versioned thinking signature/redacted-thinking payload and
//! restored when the client replays the assistant message.
//!
//! Only fields the Responses input schema accepts on a `reasoning` item are
//! transported. Backends periodically grow output-only fields on reasoning
//! items (the official Codex backend added `status` on 2026-10-03) and reject
//! them as unknown parameters once replayed into `input`, so both the storing
//! side and the restoring side keep the same whitelist. Restoring must stay
//! whitelisted forever: envelopes written before this constraint sit in
//! existing client histories and still carry the raw output fields.

use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use serde_json::{json, Value};

pub(crate) const OPENAI_REASONING_ITEM_PREFIX: &str = "ccswitch-openai-reasoning-v1:";

/// The only fields safe to send back as a `reasoning` input item:
/// `encrypted_content` is the stateless-replay payload for backends that support it (OpenAI),
/// `id`/`summary` are accepted context, and `content` is the plaintext payload
/// required by backends like DeepSeek when encrypted_content is absent.
const REPLAYABLE_REASONING_FIELDS: &[&str] =
    &["type", "id", "summary", "content", "encrypted_content"];

fn sanitize_reasoning_item(item: &Value) -> Value {
    let mut sanitized = serde_json::Map::new();
    let has_encrypted = item
        .get("encrypted_content")
        .and_then(Value::as_str)
        .is_some_and(|v| !v.is_empty());
    // OpenAI-compatible gateways (Volcano, DeepSeek-style Responses) emit an
    // opaque encrypted_content placeholder alongside real plaintext content;
    // there `content` is the replay payload and must survive the whitelist.
    let has_plaintext = item
        .get("content")
        .and_then(Value::as_array)
        .is_some_and(|parts| !parts.is_empty());

    for field in REPLAYABLE_REASONING_FIELDS {
        // Official OpenAI never emits plaintext `content` on reasoning items,
        // so on encrypted items without plaintext the `content` slot stays
        // output-only and is dropped to prevent unknown-parameter rejection.
        if *field == "content" && has_encrypted && !has_plaintext {
            continue;
        }
        if let Some(value) = item.get(*field) {
            sanitized.insert((*field).to_string(), value.clone());
        }
    }
    Value::Object(sanitized)
}

pub(crate) fn reasoning_summary_text(item: &Value) -> String {
    let summary = item
        .get("summary")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|part| {
            matches!(
                part.get("type").and_then(Value::as_str),
                Some("summary_text" | "reasoning_text")
            )
            .then(|| part.get("text").and_then(Value::as_str))
            .flatten()
        })
        .collect::<Vec<_>>()
        .join("");

    if !summary.is_empty() {
        return summary;
    }

    // DeepSeek and other plaintext Responses backends place plain-text reasoning
    // in `content` rather than `summary`.
    item.get("content")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|part| {
            matches!(
                part.get("type").and_then(Value::as_str),
                Some("reasoning_text" | "summary_text" | "text")
            )
            .then(|| part.get("text").and_then(Value::as_str))
            .flatten()
        })
        .collect::<Vec<_>>()
        .join("")
}

pub(crate) fn encode_openai_reasoning_item(item: &Value) -> Option<String> {
    if item.get("type").and_then(Value::as_str) != Some("reasoning") {
        return None;
    }
    let bytes = serde_json::to_vec(&sanitize_reasoning_item(item)).ok()?;
    Some(format!(
        "{OPENAI_REASONING_ITEM_PREFIX}{}",
        URL_SAFE_NO_PAD.encode(bytes)
    ))
}

pub(crate) fn decode_openai_reasoning_item(encoded: &str) -> Option<Value> {
    let payload = encoded.strip_prefix(OPENAI_REASONING_ITEM_PREFIX)?;
    let bytes = URL_SAFE_NO_PAD.decode(payload).ok()?;
    let item: Value = serde_json::from_slice(&bytes).ok()?;
    (item.get("type").and_then(Value::as_str) == Some("reasoning"))
        .then(|| sanitize_reasoning_item(&item))
}

pub(crate) fn anthropic_block_from_openai_reasoning_item(item: &Value) -> Option<Value> {
    if item.get("type").and_then(Value::as_str) != Some("reasoning") {
        return None;
    }

    let text = reasoning_summary_text(item);
    let has_encrypted_content = item
        .get("encrypted_content")
        .and_then(Value::as_str)
        .is_some_and(|value| !value.is_empty());

    if has_encrypted_content {
        // An encrypted-only item (no public summary) is carried as an empty
        // thinking block, the same shape Anthropic returns for omitted
        // thinking. Claude Code's VS Code extension cannot render
        // `redacted_thinking`, and replay decodes both carriers identically.
        let envelope = encode_openai_reasoning_item(item)?;
        return Some(json!({
            "type": "thinking",
            "thinking": text,
            "signature": envelope
        }));
    }

    if !text.is_empty() {
        if let Some(envelope) = encode_openai_reasoning_item(item) {
            return Some(json!({
                "type": "thinking",
                "thinking": text,
                "signature": envelope
            }));
        }
        return Some(json!({
            "type": "thinking",
            "thinking": text
        }));
    }

    None
}

pub(crate) fn openai_reasoning_item_from_anthropic_block(block: &Value) -> Option<Value> {
    match block.get("type").and_then(Value::as_str) {
        Some("thinking") => block
            .get("signature")
            .and_then(Value::as_str)
            .and_then(decode_openai_reasoning_item),
        Some("redacted_thinking") => block
            .get("data")
            .and_then(Value::as_str)
            .and_then(decode_openai_reasoning_item),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn openai_reasoning_item_round_trips_through_thinking_signature() {
        let item = json!({
            "id": "rs_1",
            "type": "reasoning",
            "summary": [{"type": "summary_text", "text": "Need a tool."}],
            "encrypted_content": "opaque"
        });
        let block = anthropic_block_from_openai_reasoning_item(&item).unwrap();
        assert_eq!(block["type"], "thinking");
        assert_eq!(
            openai_reasoning_item_from_anthropic_block(&block),
            Some(item)
        );
    }

    #[test]
    fn encrypted_item_without_summary_uses_empty_thinking() {
        let item = json!({
            "id": "rs_2",
            "type": "reasoning",
            "summary": [],
            "encrypted_content": "opaque"
        });
        let block = anthropic_block_from_openai_reasoning_item(&item).unwrap();
        assert_eq!(block["type"], "thinking");
        assert_eq!(block["thinking"], "");
        assert_eq!(
            openai_reasoning_item_from_anthropic_block(&block),
            Some(item.clone())
        );
        // Histories written by older versions still carry redacted_thinking.
        assert_eq!(
            openai_reasoning_item_from_anthropic_block(&json!({
                "type": "redacted_thinking",
                "data": block["signature"]
            })),
            Some(item)
        );
    }

    #[test]
    fn replay_drops_backend_only_fields() {
        // Backend-only fields like `status` must still be dropped, while
        // non-empty plaintext `content` is preserved alongside
        // `encrypted_content` for OpenAI-compatible gateways.
        let item = json!({
            "id": "rs_3",
            "type": "reasoning",
            "summary": [{"type": "summary_text", "text": "Need a tool."}],
            "encrypted_content": "opaque",
            "status": "completed",
            "content": [{"type": "reasoning_text", "text": "output-only plaintext"}]
        });
        let block = anthropic_block_from_openai_reasoning_item(&item).unwrap();
        assert_eq!(
            openai_reasoning_item_from_anthropic_block(&block),
            Some(json!({
                "id": "rs_3",
                "type": "reasoning",
                "summary": [{"type": "summary_text", "text": "Need a tool."}],
                "encrypted_content": "opaque",
                "content": [{"type": "reasoning_text", "text": "output-only plaintext"}]
            }))
        );
    }

    #[test]
    fn decode_strips_fields_from_legacy_envelopes() {
        // Envelopes written before the whitelist kept the backend output item
        // verbatim (e.g. `status`, plaintext `content`); replay must still
        // drop backend-only fields like `status` while preserving non-empty
        // plaintext `content`.
        let legacy = json!({
            "id": "rs_4",
            "type": "reasoning",
            "summary": [],
            "encrypted_content": "opaque",
            "status": "completed",
            "content": [{"type": "reasoning_text", "text": "legacy"}]
        });
        let encoded = format!(
            "{OPENAI_REASONING_ITEM_PREFIX}{}",
            URL_SAFE_NO_PAD.encode(serde_json::to_vec(&legacy).unwrap())
        );
        let expected = json!({
            "id": "rs_4",
            "type": "reasoning",
            "summary": [],
            "encrypted_content": "opaque",
            "content": [{"type": "reasoning_text", "text": "legacy"}]
        });
        assert_eq!(
            decode_openai_reasoning_item(&encoded),
            Some(expected.clone())
        );
        // Same guarantee through the redacted_thinking carrier.
        assert_eq!(
            openai_reasoning_item_from_anthropic_block(&json!({
                "type": "redacted_thinking",
                "data": encoded
            })),
            Some(expected)
        );
    }

    #[test]
    fn deepseek_plaintext_reasoning_item_round_trips_through_thinking_signature() {
        // DeepSeek Responses API returns reasoning items with plaintext content
        // and empty summary, without encrypted_content.
        let item = json!({
            "id": "fixture_reasoning",
            "type": "reasoning",
            "summary": [],
            "content": [
                {"type": "reasoning_text", "text": "Need to call lookup."}
            ]
        });
        let block = anthropic_block_from_openai_reasoning_item(&item).unwrap();
        assert_eq!(block["type"], "thinking");
        assert_eq!(block["thinking"], "Need to call lookup.");
        assert!(block["signature"]
            .as_str()
            .unwrap()
            .starts_with(OPENAI_REASONING_ITEM_PREFIX));

        let restored = openai_reasoning_item_from_anthropic_block(&block);
        assert_eq!(restored, Some(item));
    }

    #[test]
    fn both_fields_item_preserves_plaintext_content() {
        // OpenAI-compatible gateways (e.g. Volcano) emit an opaque
        // encrypted_content placeholder alongside real plaintext content.
        let item = json!({
            "id": "rs_volc",
            "type": "reasoning",
            "summary": [],
            "encrypted_content": "uuid-placeholder",
            "content": [{"type": "reasoning_text", "text": "volcano plaintext"}]
        });
        let block = anthropic_block_from_openai_reasoning_item(&item).unwrap();
        assert_eq!(block["type"], "thinking");
        assert_eq!(block["thinking"], "volcano plaintext");
        assert_eq!(
            openai_reasoning_item_from_anthropic_block(&block),
            Some(item)
        );
    }
}
