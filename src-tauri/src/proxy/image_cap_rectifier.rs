//! Limit images on the final upstream body, after protocol conversion.
//! Count and prune with the same walk so both passes see the same images,
//! including those inside tool outputs and JSON strings.

use super::media_sanitizer::{
    gemini_media_payload_is_image, is_image_block_type, replace_block_with_text_marker,
};
use super::tool_media::{
    chat_media_part_from_tool_part, is_tool_image, loose_image_url_mut, walk_tool_value, ToolEdit,
    ToolMediaScope,
};
use crate::provider::Provider;
use serde_json::Value;

/// Placeholder for a dropped image. Distinct from the media sanitizer's
/// `[Unsupported Image]`: this upstream accepts images, just not this many.
const IMAGE_DROPPED_MARKER: &str = "[Image dropped: request exceeded the image limit]";

/// Images dropped per pass. Dropping in batches keeps a session that adds one
/// screenshot at a time from rewriting its history on every turn.
const DISCARD_STEP: usize = 5;

/// This provider's image cap, or `None` when it sets none. Zero counts as unset.
fn provider_image_cap(provider: &Provider) -> Option<usize> {
    provider
        .meta
        .as_ref()
        .and_then(|meta| meta.image_cap)
        .filter(|cap| *cap > 0)
}

/// Drop the oldest images until the request carries at most `max_images`.
/// Returns the number of images replaced; when it returns 0 the body is
/// untouched.
///
/// Exceeding the cap by `k` drops `ceil(k / step) * step` images, where `step`
/// is [`DISCARD_STEP`] capped at the limit itself: a cap below five must not
/// drop a batch larger than the cap.
fn prune_excess_images(body: &mut Value, max_images: usize) -> usize {
    let total = Walk::run(body, None);
    if total <= max_images {
        return 0;
    }
    let step = DISCARD_STEP.min(max_images);
    let budget = (total - max_images).div_ceil(step) * step;
    Walk::run(body, Some(budget))
}

/// Prune under the provider's own cap. `None` means the provider sets no cap,
/// in which case the body is left untouched.
pub(super) fn prune_for_provider(body: &mut Value, provider: &Provider) -> Option<usize> {
    let cap = provider_image_cap(provider)?;
    Some(prune_excess_images(body, cap))
}

/// One pass over a request body. Counting changes nothing; pruning replaces
/// images in body order until the budget is spent. Both take `&mut Value` so
/// they share every traversal function.
struct Walk {
    /// Images still to drop, or `None` while counting.
    budget: Option<usize>,
    /// Images counted, or dropped when pruning.
    seen: usize,
}

impl Walk {
    fn run(body: &mut Value, budget: Option<usize>) -> usize {
        let mut walk = Self { budget, seen: 0 };
        walk.body(body);
        walk.seen
    }

    fn done(&self) -> bool {
        self.budget == Some(0)
    }

    /// Visit one image. Returns `true` when the caller must replace it.
    fn take(&mut self) -> bool {
        if let Some(left) = &mut self.budget {
            if *left == 0 {
                return false;
            }
            *left -= 1;
        }
        self.seen += 1;
        self.budget.is_some()
    }

    fn drop_block(&mut self, block: &mut Value, text_type: &str) {
        if self.take() {
            replace_block_with_text_marker(block, text_type, IMAGE_DROPPED_MARKER);
        }
    }

    fn document(&mut self, block: &mut Value, text_type: &str) -> usize {
        let before = self.seen;
        if let Some(nested) = block.pointer_mut("/source/content") {
            self.content(nested, text_type);
        }
        if self.budget.is_some() {
            self.seen - before
        } else {
            0
        }
    }

    fn tool_payload(&mut self, payload: &mut Value, text_type: &str, allow_file_refs: bool) {
        let limit = self.budget.unwrap_or(usize::MAX);
        walk_tool_value(payload, limit, false, &mut |part, in_json_string| {
            if !in_json_string && part.get("type").and_then(Value::as_str) == Some("document") {
                return Some(ToolEdit::Handled(self.document(part, text_type)));
            }
            if part.is_object() && part.get("type").is_none() {
                let url = loose_image_url_mut(part)?;
                if self.take() {
                    *url = Value::from(IMAGE_DROPPED_MARKER);
                    return Some(ToolEdit::ReplacedField);
                }
                return None;
            }
            // Serialized tool text can describe a remote image or file without
            // sending one. Only count images embedded in the text itself.
            if in_json_string && part.is_object() {
                chat_media_part_from_tool_part(part, ToolMediaScope::InlineImagesOnly)?;
            } else if !is_tool_image(part, allow_file_refs) {
                return None;
            }
            if !self.take() {
                return Some(ToolEdit::Handled(0));
            }
            match part {
                Value::String(text) => *text = IMAGE_DROPPED_MARKER.to_string(),
                Value::Object(fields) if in_json_string => {
                    // Tool JSON can carry unrelated fields such as a license.
                    let payload = match fields["type"].as_str() {
                        Some("image") if fields.contains_key("source") => "source",
                        Some("image") => "data",
                        _ => "image_url",
                    };
                    fields.remove(payload);
                    fields.insert("type".into(), Value::from(text_type));
                    fields
                        .entry("text")
                        .or_insert_with(|| Value::from(IMAGE_DROPPED_MARKER));
                }
                _ => replace_block_with_text_marker(part, text_type, IMAGE_DROPPED_MARKER),
            }
            Some(ToolEdit::Handled(1))
        });
    }

    fn body(&mut self, body: &mut Value) {
        if let Some(messages) = body.get_mut("messages").and_then(Value::as_array_mut) {
            for message in messages {
                if self.done() {
                    return;
                }
                let is_tool = message.get("role").and_then(Value::as_str) == Some("tool");
                if let Some(content) = message.get_mut("content") {
                    if is_tool {
                        self.tool_payload(content, "text", false);
                    } else {
                        self.content(content, "text");
                    }
                }
            }
        }
        if let Some(input) = body.get_mut("input") {
            self.responses_input(input);
        }
        if let Some(contents) = body.get_mut("contents").and_then(Value::as_array_mut) {
            for content in contents {
                let Some(parts) = content.get_mut("parts").and_then(Value::as_array_mut) else {
                    continue;
                };
                for part in parts {
                    if self.done() {
                        return;
                    }
                    self.gemini_part(part);
                }
            }
        }
    }

    fn content(&mut self, content: &mut Value, text_type: &str) {
        let Some(blocks) = content.as_array_mut() else {
            return;
        };
        for block in blocks {
            if self.done() {
                return;
            }
            let block_type = block.get("type").and_then(Value::as_str);
            if is_image_block_type(block_type) {
                self.drop_block(block, text_type);
            } else if matches!(block_type, Some("tool_result" | "mcp_tool_result")) {
                if let Some(nested) = block.get_mut("content") {
                    self.tool_payload(nested, text_type, true);
                }
            } else if block_type == Some("document") {
                self.document(block, text_type);
            }
        }
    }

    /// Responses `input`: top-level `input_image` items, message content, and
    /// tool outputs such as `function_call_output`.
    fn responses_input(&mut self, input: &mut Value) {
        let items: &mut [Value] = if input.is_object() {
            std::slice::from_mut(input)
        } else if let Some(items) = input.as_array_mut() {
            items
        } else {
            return;
        };
        for item in items {
            if self.done() {
                return;
            }
            if item.get("type").and_then(Value::as_str) == Some("input_image") {
                self.drop_block(item, "input_text");
                continue;
            }
            if let Some(content) = item.get_mut("content") {
                self.content(content, "input_text");
            }
            if let Some(output) = item.get_mut("output") {
                self.tool_payload(output, "input_text", true);
            }
        }
    }

    /// A Gemini part. A media part becomes a text part that keeps the part's
    /// other fields: a `thoughtSignature` on a model-generated image must still
    /// be sent back. Images in `functionResponse.parts` are removed from that
    /// list instead, so the tool response keeps its name, id and payload; the
    /// response records the drop in `cc_switch_media`.
    fn gemini_part(&mut self, part: &mut Value) {
        if gemini_part_is_image(part) {
            if self.take() {
                replace_gemini_media_with_text(part);
            }
            return;
        }
        let key = if part.get("functionResponse").is_some() {
            "functionResponse"
        } else {
            "function_response"
        };
        let Some(response) = part.get_mut(key) else {
            return;
        };
        let Some(parts) = response.get_mut("parts").and_then(Value::as_array_mut) else {
            return;
        };
        let before = parts.len();
        parts.retain(|nested| !gemini_part_is_image(nested) || !self.take());
        if parts.len() < before {
            if let Some(payload) = response.get_mut("response").and_then(Value::as_object_mut) {
                payload
                    .entry("cc_switch_media")
                    .or_insert_with(|| Value::from(IMAGE_DROPPED_MARKER));
            }
        }
    }
}

fn replace_gemini_media_with_text(part: &mut Value) {
    if let Some(object) = part.as_object_mut() {
        for key in ["inlineData", "inline_data", "fileData", "file_data"] {
            object.remove(key);
        }
        object.insert(
            "text".to_string(),
            Value::String(IMAGE_DROPPED_MARKER.to_string()),
        );
    }
}

fn gemini_part_is_image(part: &Value) -> bool {
    gemini_media_payload_is_image(part.get("inlineData").or_else(|| part.get("inline_data")))
        || gemini_media_payload_is_image(part.get("fileData").or_else(|| part.get("file_data")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn image(data: &str) -> Value {
        json!({
            "type": "image",
            "source": { "type": "base64", "media_type": "image/png", "data": data }
        })
    }

    fn image_url(data: &str) -> Value {
        json!({ "type": "image_url", "image_url": { "url": format!("data:image/png;base64,{data}") } })
    }

    fn input_image(data: &str) -> Value {
        json!({ "type": "input_image", "image_url": format!("data:image/png;base64,{data}") })
    }

    fn inline(data: &str) -> Value {
        json!({ "inlineData": { "mimeType": "image/png", "data": data } })
    }

    fn marker(text_type: &str) -> Value {
        json!({ "type": text_type, "text": IMAGE_DROPPED_MARKER })
    }

    fn provider(meta: Value) -> Provider {
        let mut provider = Provider::with_id("test".into(), "Test".into(), json!({}), None);
        provider.meta = Some(serde_json::from_value(meta).unwrap());
        provider
    }

    fn anthropic_images(count: usize) -> Value {
        let content: Vec<Value> = (0..count).map(|i| image(&format!("img{i}"))).collect();
        json!({ "messages": [{ "role": "user", "content": content }] })
    }

    fn count(body: &Value) -> usize {
        Walk::run(&mut body.clone(), None)
    }

    fn anthropic_tool_result_body() -> Value {
        json!({
            "messages": [{
                "role": "user",
                "content": [{
                    "type": "tool_result",
                    "tool_use_id": "toolu_1",
                    "content": [
                        { "type": "image", "source": { "type": "file", "file_id": "file_1" } },
                        image("b"),
                        { "type": "text", "text": "caption" }
                    ]
                }, image("c")]
            }]
        })
    }

    fn chat_tool_body() -> Value {
        let first = json!({ "content": [
            { "type": "text", "text": "rendered" }, image_url("a"), image_url("b")
        ] });
        let second = json!({ "content": [image_url("c")] });
        json!({
            "messages": [
                { "role": "tool", "tool_call_id": "call_1", "content": first.to_string() },
                { "role": "tool", "tool_call_id": "call_2", "content": [second.to_string(), image_url("d")] },
                { "role": "user", "content": [{ "type": "text", "text": "and this" }, image_url("e"), image_url("f")] }
            ]
        })
    }

    fn responses_body() -> Value {
        json!({
            "input": [
                input_image("a"),
                { "type": "message", "role": "user", "content": [
                    { "type": "input_text", "text": "look" },
                    input_image("b")
                ] },
                { "type": "function_call_output", "call_id": "call_1", "output": [
                    { "type": "input_image", "file_id": "file-1" }, input_image("d")
                ] },
                { "type": "custom_tool_call_output", "call_id": "call_2", "output": [image_url("e")] }
            ]
        })
    }

    fn gemini_body() -> Value {
        json!({
            "contents": [
                { "role": "user", "parts": [{ "text": "look" }, inline("a")] },
                { "role": "user", "parts": [{
                    "functionResponse": {
                        "name": "read_image",
                        "id": "call_1",
                        "response": { "result": "ok" },
                        "parts": [inline("b"), inline("c"), inline("d")]
                    }
                }] }
            ]
        })
    }

    #[test]
    fn leaves_requests_within_the_cap_untouched() {
        for images in [0, 1, 19, 20] {
            let mut body = anthropic_images(images);
            let before = body.clone();
            assert_eq!(prune_excess_images(&mut body, 20), 0, "images={images}");
            assert_eq!(body, before, "images={images}");
        }
    }

    #[test]
    fn drops_in_multiples_of_five() {
        for (images, dropped) in [(21, 5), (25, 5), (26, 10), (31, 15)] {
            let mut body = anthropic_images(images);
            assert_eq!(
                prune_excess_images(&mut body, 20),
                dropped,
                "images={images}"
            );
            assert_eq!(count(&body), images - dropped, "images={images}");
        }
    }

    #[test]
    fn zero_disables_the_provider_cap() {
        let original = anthropic_images(3);
        let mut body = original.clone();
        let disabled = provider(json!({ "imageCap": 0 }));
        assert_eq!(prune_for_provider(&mut body, &disabled), None);
        assert_eq!(body, original);
    }

    #[test]
    fn drops_the_oldest_images_first() {
        // Cap 3 caps the step at 3 too: exceeding by 5 drops two batches of 3.
        let mut body = anthropic_images(8);
        assert_eq!(prune_excess_images(&mut body, 3), 6);
        let content = body["messages"][0]["content"].as_array().unwrap();
        for (index, block) in content.iter().enumerate().take(6) {
            assert_eq!(*block, marker("text"), "index={index}");
        }
        for (index, block) in content.iter().enumerate().skip(6) {
            assert_eq!(*block, image(&format!("img{index}")), "index={index}");
        }
    }

    #[test]
    fn replacement_keeps_cache_control_and_neighbouring_blocks() {
        let mut cached = image("a");
        cached["cache_control"] = json!({ "type": "ephemeral" });
        let mut body = json!({
            "messages": [{ "role": "user", "content": [
                { "type": "text", "text": "before" }, cached, { "type": "text", "text": "after" }, image("b")
            ] }]
        });
        assert_eq!(prune_excess_images(&mut body, 1), 1);
        let mut expected = marker("text");
        expected["cache_control"] = json!({ "type": "ephemeral" });
        assert_eq!(
            body["messages"][0]["content"],
            json!([{ "type": "text", "text": "before" }, expected, { "type": "text", "text": "after" }, image("b")])
        );
    }

    #[test]
    fn anthropic_tool_results_keep_their_shape() {
        let mut body = anthropic_tool_result_body();
        // The file-backed image carries no inline payload but still counts.
        assert_eq!(count(&body), 3);
        assert_eq!(prune_excess_images(&mut body, 1), 2);
        let tool_result = &body["messages"][0]["content"][0];
        assert_eq!(tool_result["tool_use_id"], "toolu_1");
        assert_eq!(
            tool_result["content"],
            json!([marker("text"), marker("text"), { "type": "text", "text": "caption" }])
        );
        assert_eq!(body["messages"][0]["content"][1], image("c"));
    }

    #[test]
    fn anthropic_nested_images_share_the_message_budget() {
        let doc = json!({"type":"document", "source":{"type":"content","content":[image("b")]}});
        let mut body = json!({"messages":[
            {"role":"assistant","content":[
                {"type":"mcp_tool_result","tool_use_id":"m","content":[image("a")]}
            ]},
            {"role":"user","content":[doc,
                {"type":"tool_result","tool_use_id":"t","content":[doc]}, image("new")
            ]}
        ]});
        assert_eq!(prune_excess_images(&mut body, 1), 3);
        let messages = &body["messages"];
        assert_eq!(messages[0]["content"][0]["tool_use_id"], "m");
        assert_eq!(messages[0]["content"][0]["content"][0], marker("text"));
        let content = &messages[1]["content"];
        assert_eq!(content[0]["source"]["content"][0], marker("text"));
        assert_eq!(
            content[1]["content"][0]["source"]["content"][0],
            marker("text")
        );
        assert_eq!(content[2], image("new"));
    }

    #[test]
    fn chat_file_references_are_text_after_conversion() {
        let body = json!({"messages":[
            {"role":"user","content":[image("a")]},
            {"role":"assistant","content":[{"type":"tool_use","id":"t","name":"read","input":{}}]},
            {"role":"user","content":[{"type":"tool_result","tool_use_id":"t","content":[
                {"type":"image","source":{"type":"file","file_id":"file_1"}}
            ]}]}
        ]});
        let mut chat =
            crate::proxy::providers::transform::anthropic_to_openai_with_reasoning_content(
                body, false,
            )
            .unwrap();
        assert_eq!(chat["messages"][0]["content"][0]["type"], "image_url");
        assert!(chat["messages"][2]["content"]
            .as_str()
            .unwrap()
            .contains("file_1"));
        let original = chat.clone();
        assert_eq!(prune_excess_images(&mut chat, 1), 0);
        assert_eq!(chat, original);
    }

    #[test]
    fn chat_tool_payloads_stay_strings_and_keep_order() {
        let mut body = chat_tool_body();
        assert_eq!(count(&body), 6);
        // Cap 1 drops five: every image in the oldest tool messages, keeping the
        // last user image.
        assert_eq!(prune_excess_images(&mut body, 1), 5);

        let first: Value =
            serde_json::from_str(body["messages"][0]["content"].as_str().unwrap()).unwrap();
        assert_eq!(first["content"][1], marker("text"));
        assert_eq!(first["content"][2], marker("text"));
        let second = body["messages"][1]["content"].as_array().unwrap();
        let rewritten: Value = serde_json::from_str(second[0].as_str().unwrap()).unwrap();
        assert_eq!(rewritten["content"][0], marker("text"));
        assert_eq!(second[1], marker("text"));
        assert_eq!(body["messages"][2]["content"][1], marker("text"));
        assert_eq!(body["messages"][2]["content"][2], image_url("f"));
    }

    #[test]
    fn tool_json_is_rewritten_only_when_an_image_is_dropped() {
        let payload = r#" { "content": [
            {"type":"image","source":{"url":"https://example.com/cover.png"},"license":"CC0"},
            {"type":"image","source":{"type":"base64","media_type":"image/png","data":"YQ=="},"cache_control":{"type":"ephemeral"},"license":"CC0"},
            {"type":"image_url","image_url":{"url":"data:image/png;base64,Yg=="}}
        ] } "#;
        let mut body =
            json!({"messages": [{"role":"tool","tool_call_id":"call_1","content":payload}]});
        assert_eq!(prune_excess_images(&mut body, 2), 0);
        assert_eq!(body["messages"][0]["content"], payload);
        assert_eq!(prune_excess_images(&mut body, 1), 1);

        let mut expected: Value = serde_json::from_str(payload).unwrap();
        expected["content"][1] = json!({
            "type": "text", "text": IMAGE_DROPPED_MARKER, "cache_control": { "type": "ephemeral" }, "license":"CC0"
        });
        let text = body["messages"][0]["content"].as_str().unwrap();
        assert_eq!(serde_json::from_str::<Value>(text).unwrap(), expected);
    }

    #[test]
    fn only_native_tool_outputs_count_remote_images_and_file_ids() {
        let images = json!([
            {"type":"input_image","image_url":"https://example.com/cover.png"},
            {"type":"input_image","file_id":"file_1"}
        ]);
        let mut body = json!({"input":[
            {"type":"function_call_output","call_id":"a","output":images.to_string()},
            {"type":"function_call_output","call_id":"b","output":images},
            {"role":"user","content":[input_image("new")]}
        ]});
        assert_eq!(prune_excess_images(&mut body, 1), 2);
        assert_eq!(body["input"][0]["output"], images.to_string());
        assert_eq!(
            body["input"][1]["output"],
            json!([marker("input_text"), marker("input_text")])
        );
        assert_eq!(body["input"][2]["content"][0], input_image("new"));
    }

    #[test]
    fn loose_tool_images_keep_sibling_fields_and_nested_content() {
        let tool = json!({
            "id":42, "answer":"invoice", "image_url":"data:image/png;base64,YQ==",
            "content":[{"image_url":"data:text/plain;base64,SGk="},input_image("new")]
        });
        let mut body = json!({"input":[{"type":"function_call_output","call_id":"t","output":tool.to_string()}]});
        assert_eq!(prune_excess_images(&mut body, 1), 1);
        let mut expected = tool;
        expected["image_url"] = json!(IMAGE_DROPPED_MARKER);
        let output = body["input"][0]["output"].as_str().unwrap();
        assert_eq!(serde_json::from_str::<Value>(output).unwrap(), expected);
    }

    #[test]
    fn responses_items_content_and_tool_outputs() {
        let mut body = responses_body();
        assert_eq!(count(&body), 5);
        assert_eq!(prune_excess_images(&mut body, 1), 4);
        let input = &body["input"];
        assert_eq!(input[0], marker("input_text"));
        assert_eq!(input[1]["content"][1], marker("input_text"));
        assert_eq!(input[2]["call_id"], "call_1");
        assert_eq!(input[2]["output"][0], marker("input_text"));
        assert_eq!(input[2]["output"][1], marker("input_text"));
        assert_eq!(input[3]["output"][0], image_url("e"));
    }

    #[test]
    fn gemini_media_parts_become_text_parts() {
        let mut body = json!({
            "contents": [{ "role": "model", "parts": [
                { "text": "look" },
                { "inlineData": { "mimeType": "image/png", "data": "a" }, "thoughtSignature": "sig_a" },
                { "fileData": { "mimeType": "image/jpeg", "fileUri": "gs://bucket/b.jpg" } }
            ] }]
        });
        assert_eq!(count(&body), 2);
        assert_eq!(prune_excess_images(&mut body, 1), 1);
        assert_eq!(
            body["contents"][0]["parts"],
            json!([
                { "text": "look" },
                { "text": IMAGE_DROPPED_MARKER, "thoughtSignature": "sig_a" },
                { "fileData": { "mimeType": "image/jpeg", "fileUri": "gs://bucket/b.jpg" } }
            ])
        );
    }

    #[test]
    fn gemini_function_responses_keep_their_identity() {
        let mut body = gemini_body();
        assert_eq!(count(&body), 4);
        assert_eq!(prune_excess_images(&mut body, 2), 2);
        assert_eq!(
            body["contents"][0]["parts"][1],
            json!({ "text": IMAGE_DROPPED_MARKER })
        );
        let response = &body["contents"][1]["parts"][0]["functionResponse"];
        assert_eq!(response["name"], "read_image");
        assert_eq!(response["id"], "call_1");
        assert_eq!(response["response"]["result"], "ok");
        assert_eq!(
            response["response"]["cc_switch_media"],
            IMAGE_DROPPED_MARKER
        );
        assert_eq!(response["parts"], json!([inline("c"), inline("d")]));

        let mut body = gemini_body();
        body["contents"][1]["parts"][0]["functionResponse"]["response"]["cc_switch_media"] =
            json!("tool data");
        assert_eq!(prune_excess_images(&mut body, 1), 3);
        assert_eq!(
            body["contents"][1]["parts"][0]["functionResponse"]["response"]["cc_switch_media"],
            "tool data"
        );
    }

    #[test]
    fn one_budget_spans_every_shape() {
        let mut body = json!({
            "messages": [{ "role": "user", "content": [image("a")] }],
            "contents": [{ "parts": [inline("b")] }]
        });
        assert_eq!(count(&body), 2);
        assert_eq!(prune_excess_images(&mut body, 1), 1);
        assert_eq!(count(&body), 1);
    }

    /// Counting and pruning share one walk: after pruning, the body never keeps
    /// more than the cap, and never loses more than one discard step below it.
    #[test]
    fn pruning_never_leaves_more_than_the_cap() {
        for (name, body) in [
            ("anthropic", anthropic_images(8)),
            ("anthropic_tool_result", anthropic_tool_result_body()),
            ("chat_tool", chat_tool_body()),
            ("responses", responses_body()),
            ("gemini", gemini_body()),
        ] {
            let total = count(&body);
            assert!(total > 0, "{name}");
            for cap in 1..=total {
                let mut pruned = body.clone();
                let removed = prune_excess_images(&mut pruned, cap);
                let left = count(&pruned);
                assert_eq!(left, total - removed, "{name} cap={cap}");
                assert!(left <= cap, "{name} cap={cap} left={left}");
                let step = DISCARD_STEP.min(cap);
                assert!(left + step > cap, "{name} cap={cap} left={left}");
            }
        }
    }

    /// The cap lives on the provider: a provider without one sends its body
    /// through untouched, even when another provider in the same app is capped.
    #[test]
    fn only_the_capped_provider_prunes() {
        let capped = provider(json!({ "imageCap": 3 }));
        let uncapped = provider(json!({}));

        let mut capped_body = anthropic_images(8);
        let mut uncapped_body = capped_body.clone();
        let original = uncapped_body.clone();

        assert_eq!(prune_for_provider(&mut capped_body, &capped), Some(6));
        assert_eq!(count(&capped_body), 2);
        assert_eq!(prune_for_provider(&mut uncapped_body, &uncapped), None);
        assert_eq!(uncapped_body, original);
    }

    #[test]
    fn bodies_without_images_are_left_alone() {
        for body in [
            json!({}),
            json!({ "messages": "not an array" }),
            json!({ "messages": [{ "role": "user", "content": "plain text" }] }),
            json!({ "messages": [{ "role": "tool", "content": "plain tool output" }] }),
            json!({ "input": "plain text" }),
            json!({ "contents": [{ "role": "user" }] }),
        ] {
            let mut pruned = body.clone();
            assert_eq!(prune_excess_images(&mut pruned, 1), 0, "body={body}");
            assert_eq!(pruned, body);
        }
    }
}
