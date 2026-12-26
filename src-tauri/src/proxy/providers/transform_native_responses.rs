//! Compatibility fixes for native Responses API payloads.
//!
//! Native upstreams are normally passed through unchanged. Some compatible
//! gateways omit optional-looking fields that strict clients deserialize as
//! required, though. Grok CLI (#8387) fails the whole turn with
//! `missing field` when any of `output_text.annotations`,
//! `function_call.arguments` or an event's `sequence_number` is absent, and
//! some upstream nodes drop them intermittently.
//!
//! Every fix here only adds a field that is missing; existing values are never
//! touched. Keep them narrow and protocol-preserving.

use serde_json::{json, Map, Value};

/// Add the fields Grok CLI deserializes as required wherever an upstream
/// omitted them, anywhere in a response body or SSE event:
///
/// - `annotations: []` on `output_text` content parts;
/// - `arguments: ""` on `function_call` items (any status) and on
///   `response.function_call_arguments.done` events.
///
/// Late-arguments repair, when it runs, sits before this in the stream
/// pipeline, so a recoverable argument string is filled from the deltas first
/// and the empty string here is only the last resort.
pub(crate) fn ensure_required_response_fields(value: &mut Value) -> bool {
    let mut changed = false;
    match value {
        Value::Array(items) => {
            for item in items {
                changed |= ensure_required_response_fields(item);
            }
        }
        Value::Object(object) => {
            match object.get("type").and_then(Value::as_str) {
                Some("output_text") => {
                    changed |= insert_if_missing(object, "annotations", json!([]))
                }
                Some("function_call" | "response.function_call_arguments.done") => {
                    changed |= insert_if_missing(object, "arguments", json!(""))
                }
                _ => {}
            }
            for child in object.values_mut() {
                changed |= ensure_required_response_fields(child);
            }
        }
        _ => {}
    }
    changed
}

fn insert_if_missing(object: &mut Map<String, Value>, key: &str, value: Value) -> bool {
    if object.contains_key(key) {
        return false;
    }
    object.insert(key.to_string(), value);
    true
}

/// Per-stream `sequence_number` filler for Responses SSE events.
///
/// An event that already carries a numeric `sequence_number` keeps it and the
/// counter jumps past it; an event without one gets the next number. Filled
/// numbers therefore stay strictly increasing and never reuse a number the
/// upstream already sent earlier in the stream.
#[derive(Default)]
pub(crate) struct SequenceNumbers {
    next: u64,
}

impl SequenceNumbers {
    /// Apply to one top-level SSE event. Only Responses events (objects with a
    /// string `type`) are numbered; anything else is left alone.
    pub(crate) fn ensure(&mut self, event: &mut Value) -> bool {
        let Some(object) = event.as_object_mut() else {
            return false;
        };
        if !object.get("type").is_some_and(Value::is_string) {
            return false;
        }
        match object.get("sequence_number") {
            Some(existing) => {
                if let Some(number) = existing.as_u64() {
                    self.next = self.next.max(number.saturating_add(1));
                }
                false
            }
            None => {
                object.insert("sequence_number".to_string(), json!(self.next));
                self.next = self.next.saturating_add(1);
                true
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adds_annotations_to_nested_output_text_parts() {
        let mut response = json!({
            "type": "response.completed",
            "response": {
                "output": [{
                    "type": "message",
                    "content": [{"type": "output_text", "text": "hello"}]
                }]
            }
        });

        assert!(ensure_required_response_fields(&mut response));
        assert_eq!(
            response["response"]["output"][0]["content"][0]["annotations"],
            json!([])
        );
    }

    #[test]
    fn preserves_existing_annotations_and_ignores_delta_events() {
        let citations = json!([{"type": "url_citation", "url": "https://example.com"}]);
        let mut value = json!({
            "parts": [
                {"type": "output_text", "text": "cited", "annotations": citations},
                {"type": "response.output_text.delta", "delta": "x"}
            ]
        });

        assert!(!ensure_required_response_fields(&mut value));
        assert_eq!(value["parts"][0]["annotations"], citations);
        assert!(value["parts"][1].get("annotations").is_none());
    }

    #[test]
    fn adds_missing_function_call_arguments_in_items_and_done_events() {
        let mut added = json!({
            "type": "response.output_item.added",
            "item": {"type": "function_call", "id": "fc_1", "call_id": "c", "name": "ls",
                "status": "in_progress"}
        });
        assert!(ensure_required_response_fields(&mut added));
        assert_eq!(added["item"]["arguments"], "");

        let mut done = json!({"type": "response.function_call_arguments.done", "item_id": "fc_1"});
        assert!(ensure_required_response_fields(&mut done));
        assert_eq!(done["arguments"], "");

        let mut completed = json!({
            "type": "response.completed",
            "response": {"output": [
                {"type": "function_call", "id": "fc_1", "name": "ls"},
                {"type": "function_call", "id": "fc_2", "name": "ls", "arguments": "{\"a\":1}"}
            ]}
        });
        assert!(ensure_required_response_fields(&mut completed));
        assert_eq!(completed["response"]["output"][0]["arguments"], "");
        assert_eq!(completed["response"]["output"][1]["arguments"], "{\"a\":1}");
    }

    #[test]
    fn leaves_present_arguments_and_unrelated_events_alone() {
        let mut value = json!([
            {"type": "function_call", "id": "fc_1", "arguments": "{}"},
            {"type": "response.function_call_arguments.delta", "item_id": "fc_1", "delta": "{"},
            {"type": "custom_tool_call", "id": "ct_1", "input": "x"}
        ]);
        assert!(!ensure_required_response_fields(&mut value));
        assert!(value[1].get("arguments").is_none());
        assert!(value[2].get("arguments").is_none());
    }

    #[test]
    fn sequence_numbers_fill_gaps_and_follow_upstream_numbers() {
        let mut numbers = SequenceNumbers::default();
        let mut events = [
            json!({"type": "response.created"}),
            json!({"type": "response.in_progress"}),
            json!({"type": "response.output_text.delta", "sequence_number": 7}),
            json!({"type": "response.output_text.delta"}),
            json!({"type": "response.output_text.delta", "sequence_number": 3}),
            json!({"type": "response.completed"}),
        ];
        let changed: Vec<bool> = events.iter_mut().map(|e| numbers.ensure(e)).collect();

        assert_eq!(changed, [true, true, false, true, false, true]);
        let seq: Vec<Value> = events
            .iter()
            .map(|e| e["sequence_number"].clone())
            .collect();
        assert_eq!(
            seq,
            [json!(0), json!(1), json!(7), json!(8), json!(3), json!(9)]
        );
    }

    #[test]
    fn sequence_numbers_skip_non_events() {
        let mut numbers = SequenceNumbers::default();
        let mut untyped = json!({"delta": "x"});
        let mut scalar = json!("[DONE]");
        assert!(!numbers.ensure(&mut untyped));
        assert!(!numbers.ensure(&mut scalar));
        assert!(untyped.get("sequence_number").is_none());

        let mut first = json!({"type": "response.created"});
        assert!(numbers.ensure(&mut first));
        assert_eq!(first["sequence_number"], 0);
    }
}
