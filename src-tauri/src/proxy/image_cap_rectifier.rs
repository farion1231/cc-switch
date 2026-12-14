//! Request rectifier: cap the number of images in one request.
//!
//! Some upstreams reject a request that carries more than a fixed number of
//! images (Mistral's `deepseek-v4-1-flash-1017` stops at 20). Clients resend the
//! whole history every turn, compaction included, so once a session crosses the
//! limit every later request fails. Dropping the oldest images before the request
//! leaves keeps the session usable.
//!
//! The rectifier runs on the final upstream body, after protocol conversion, so
//! it sees whichever shape the proxy emits: Anthropic Messages, OpenAI Chat,
//! OpenAI Responses or Gemini. Images are recognised the way the media sanitizer
//! recognises them, including tool outputs (through [`super::tool_media`]) and
//! Gemini `functionResponse.parts`.
//!
//! Counting and pruning are one walk over the body: [`Walk`] either only counts,
//! or replaces images oldest-first until its budget runs out. The two passes
//! cannot disagree about which blocks are images.

use super::media_sanitizer::{
    gemini_media_payload_is_image, is_image_block_type, replace_block_with_text_marker,
};
use super::tool_media::{
    count_media_in_tool_value, strip_media_from_tool_value_up_to, ToolMediaScope,
};
use serde_json::{json, Value};

/// Placeholder for a dropped image. Distinct from the media sanitizer's
/// `[Unsupported Image]`: this upstream accepts images, just not this many.
pub const IMAGE_DROPPED_MARKER: &str = "[Image dropped: request exceeded the image limit]";

/// Drop the oldest images until the request carries at most `max_images`.
/// Returns the number of images replaced; when it returns 0 the body is
/// untouched.
///
/// Exceeding the cap by `k` drops `ceil(k / discard_step) * discard_step`
/// images, so a session that adds screenshots one at a time is trimmed every
/// few turns instead of on every turn.
pub fn prune_excess_images(body: &mut Value, max_images: usize, discard_step: usize) -> usize {
    let total = Walk::count(body);
    if total <= max_images {
        return 0;
    }
    let step = discard_step.max(1);
    let budget = ((total - max_images).div_ceil(step) * step).min(total);
    Walk::prune(body, budget)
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
    fn count(body: &mut Value) -> usize {
        let mut walk = Self {
            budget: None,
            seen: 0,
        };
        walk.body(body);
        walk.seen
    }

    fn prune(body: &mut Value, budget: usize) -> usize {
        let mut walk = Self {
            budget: Some(budget),
            seen: 0,
        };
        walk.body(body);
        walk.seen
    }

    fn done(&self) -> bool {
        self.budget == Some(0)
    }

    /// Visit one image. Returns `true` when the caller must replace it.
    fn take(&mut self) -> bool {
        match &mut self.budget {
            None => {
                self.seen += 1;
                false
            }
            Some(0) => false,
            Some(left) => {
                *left -= 1;
                self.seen += 1;
                true
            }
        }
    }

    fn drop_block(&mut self, block: &mut Value, text_type: &str) {
        if self.take() {
            replace_block_with_text_marker(block, text_type, IMAGE_DROPPED_MARKER);
        }
    }

    /// Visit a tool-output value under the shared tool-media rules: typed media
    /// parts, JSON encoded in strings, and loose image data URLs.
    fn tool_payload(&mut self, payload: &mut Value, text_type: &str) {
        match self.budget {
            None => self.seen += count_media_in_tool_value(payload, ToolMediaScope::ImagesOnly),
            Some(0) => {}
            Some(left) => {
                let replacement = json!({ "type": text_type, "text": IMAGE_DROPPED_MARKER });
                let dropped = strip_media_from_tool_value_up_to(
                    payload,
                    &mut Vec::new(),
                    ToolMediaScope::ImagesOnly,
                    &replacement,
                    IMAGE_DROPPED_MARKER,
                    left,
                );
                self.budget = Some(left - dropped);
                self.seen += dropped;
            }
        }
    }

    fn body(&mut self, body: &mut Value) {
        if let Some(messages) = body.get_mut("messages").and_then(Value::as_array_mut) {
            for message in messages {
                if self.done() {
                    return;
                }
                let is_tool = message.get("role").and_then(Value::as_str) == Some("tool");
                if let Some(content) = message.get_mut("content") {
                    self.content(content, "text", is_tool);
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

    /// Content blocks in order. Typed image blocks are replaced in place, which
    /// keeps `cache_control` and also covers file-backed images; a `tool_result`
    /// recurses as tool output.
    ///
    /// `tool_output` marks content that may also hide media in untyped shapes
    /// (Chat tool messages, Anthropic tool results). There, every other block,
    /// and content that is not an array, goes through the shared tool-media
    /// rules, in the same order.
    fn content(&mut self, content: &mut Value, text_type: &str, tool_output: bool) {
        if !content.is_array() {
            if tool_output {
                self.tool_payload(content, text_type);
            }
            return;
        }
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
            } else if block_type == Some("tool_result") {
                if let Some(nested) = block.get_mut("content") {
                    self.content(nested, text_type, true);
                }
            } else if tool_output {
                self.tool_payload(block, text_type);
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
                self.content(content, "input_text", false);
            }
            if let Some(output) = item.get_mut("output") {
                self.tool_payload(output, "input_text");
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
        let mut dropped = 0usize;
        parts.retain(|nested| {
            let drop = gemini_part_is_image(nested) && self.take();
            dropped += usize::from(drop);
            !drop
        });
        if dropped > 0 {
            if let Some(payload) = response.get_mut("response").and_then(Value::as_object_mut) {
                payload.insert(
                    "cc_switch_media".to_string(),
                    Value::String(IMAGE_DROPPED_MARKER.to_string()),
                );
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

    fn anthropic_images(count: usize) -> Value {
        let content: Vec<Value> = (0..count).map(|i| image(&format!("img{i}"))).collect();
        json!({ "messages": [{ "role": "user", "content": content }] })
    }

    fn count(body: &Value) -> usize {
        Walk::count(&mut body.clone())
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
        let payload =
            json!({ "content": [{ "type": "text", "text": "rendered" }, image_url("a")] });
        json!({
            "messages": [
                { "role": "tool", "tool_call_id": "call_1", "content": payload.to_string() },
                { "role": "tool", "tool_call_id": "call_2", "content": [
                    json!({ "content": [image_url("b")] }).to_string(),
                    image_url("c")
                ] },
                { "role": "user", "content": [{ "type": "text", "text": "and this" }, image_url("d")] }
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
                { "type": "function_call_output", "call_id": "call_1", "output": [input_image("c"), input_image("d")] },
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
            assert_eq!(prune_excess_images(&mut body, 20, 5), 0, "images={images}");
            assert_eq!(body, before, "images={images}");
        }
    }

    #[test]
    fn drops_in_multiples_of_the_step() {
        for (images, dropped) in [(21, 5), (25, 5), (26, 10), (31, 15)] {
            let mut body = anthropic_images(images);
            assert_eq!(
                prune_excess_images(&mut body, 20, 5),
                dropped,
                "images={images}"
            );
            assert_eq!(count(&body), images - dropped, "images={images}");
        }
        let mut body = anthropic_images(23);
        assert_eq!(prune_excess_images(&mut body, 20, 1), 3);
    }

    #[test]
    fn degenerate_caps_and_steps() {
        // A step above the overflow never drops more images than exist.
        let mut body = anthropic_images(3);
        assert_eq!(prune_excess_images(&mut body, 1, 5), 3);
        // A step of zero behaves as one.
        let mut body = anthropic_images(3);
        assert_eq!(prune_excess_images(&mut body, 1, 0), 2);
        // A cap of zero drops every image.
        let mut body = anthropic_images(3);
        assert_eq!(prune_excess_images(&mut body, 0, 1), 3);
        assert_eq!(count(&body), 0);
    }

    #[test]
    fn drops_the_oldest_images_first() {
        let mut body = json!({
            "messages": [
                { "role": "user", "content": [image("old")] },
                { "role": "assistant", "content": [{ "type": "text", "text": "seen" }] },
                { "role": "user", "content": [image("new")] }
            ]
        });
        assert_eq!(prune_excess_images(&mut body, 1, 1), 1);
        assert_eq!(body["messages"][0]["content"][0], marker("text"));
        assert_eq!(body["messages"][2]["content"][0], image("new"));
    }

    #[test]
    fn replacement_keeps_cache_control_and_neighbouring_blocks() {
        let mut cached = image("a");
        cached["cache_control"] = json!({ "type": "ephemeral" });
        let mut body = json!({
            "messages": [{ "role": "user", "content": [
                { "type": "text", "text": "before" }, cached, { "type": "text", "text": "after" }
            ] }]
        });
        assert_eq!(prune_excess_images(&mut body, 0, 1), 1);
        let mut expected = marker("text");
        expected["cache_control"] = json!({ "type": "ephemeral" });
        assert_eq!(
            body["messages"][0]["content"],
            json!([{ "type": "text", "text": "before" }, expected, { "type": "text", "text": "after" }])
        );
    }

    #[test]
    fn anthropic_tool_results_keep_their_shape() {
        let mut body = anthropic_tool_result_body();
        // The file-backed image carries no inline payload but still counts.
        assert_eq!(count(&body), 3);
        assert_eq!(prune_excess_images(&mut body, 1, 1), 2);
        let tool_result = &body["messages"][0]["content"][0];
        assert_eq!(tool_result["tool_use_id"], "toolu_1");
        assert_eq!(
            tool_result["content"],
            json!([marker("text"), marker("text"), { "type": "text", "text": "caption" }])
        );
        assert_eq!(body["messages"][0]["content"][1], image("c"));
    }

    #[test]
    fn chat_tool_payloads_stay_strings_and_keep_order() {
        let mut body = chat_tool_body();
        assert_eq!(count(&body), 4);
        assert_eq!(prune_excess_images(&mut body, 2, 1), 2);

        let first: Value =
            serde_json::from_str(body["messages"][0]["content"].as_str().unwrap()).unwrap();
        assert_eq!(first["content"][1], marker("text"));
        // Within one tool message the older string payload goes before the
        // newer typed part.
        let second = body["messages"][1]["content"].as_array().unwrap();
        let rewritten: Value = serde_json::from_str(second[0].as_str().unwrap()).unwrap();
        assert_eq!(rewritten["content"][0], marker("text"));
        assert_eq!(second[1], image_url("c"));
        assert_eq!(body["messages"][2]["content"][1], image_url("d"));
    }

    #[test]
    fn responses_items_content_and_tool_outputs() {
        let mut body = responses_body();
        assert_eq!(count(&body), 5);
        assert_eq!(prune_excess_images(&mut body, 2, 1), 3);
        let input = &body["input"];
        assert_eq!(input[0], marker("input_text"));
        assert_eq!(input[1]["content"][1], marker("input_text"));
        assert_eq!(input[2]["call_id"], "call_1");
        assert_eq!(input[2]["output"][0], marker("input_text"));
        assert_eq!(input[2]["output"][1], input_image("d"));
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
        assert_eq!(prune_excess_images(&mut body, 0, 1), 2);
        assert_eq!(
            body["contents"][0]["parts"],
            json!([
                { "text": "look" },
                { "text": IMAGE_DROPPED_MARKER, "thoughtSignature": "sig_a" },
                { "text": IMAGE_DROPPED_MARKER }
            ])
        );
    }

    #[test]
    fn gemini_function_responses_keep_their_identity() {
        let mut body = gemini_body();
        assert_eq!(count(&body), 4);
        assert_eq!(prune_excess_images(&mut body, 2, 1), 2);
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
    }

    #[test]
    fn one_budget_spans_every_shape() {
        let mut body = json!({
            "messages": [{ "role": "user", "content": [image("a")] }],
            "contents": [{ "parts": [inline("b")] }]
        });
        assert_eq!(count(&body), 2);
        assert_eq!(prune_excess_images(&mut body, 1, 1), 1);
        assert_eq!(count(&body), 1);
    }

    /// Counting and pruning share one walk, so pruning to any cap lands exactly
    /// on it, for every shape the rectifier handles.
    #[test]
    fn pruning_lands_exactly_on_the_cap() {
        for (name, body) in [
            ("anthropic", anthropic_images(6)),
            ("anthropic_tool_result", anthropic_tool_result_body()),
            ("chat_tool", chat_tool_body()),
            ("responses", responses_body()),
            ("gemini", gemini_body()),
        ] {
            let total = count(&body);
            assert!(total > 0, "{name}");
            for cap in 0..total {
                let mut pruned = body.clone();
                assert_eq!(
                    prune_excess_images(&mut pruned, cap, 1),
                    total - cap,
                    "{name} cap={cap}"
                );
                assert_eq!(count(&pruned), cap, "{name} cap={cap}");
            }
        }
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
            assert_eq!(prune_excess_images(&mut pruned, 0, 1), 0, "body={body}");
            assert_eq!(pruned, body);
        }
    }
}
