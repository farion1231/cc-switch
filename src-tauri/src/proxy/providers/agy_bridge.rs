//! AGY sends Gemini generateContent. Normalize its parts to Responses once,
//! then reuse the Codex adapters for Messages and Chat, including SSE.
use super::{
    streaming_codex_anthropic::create_responses_sse_stream_from_anthropic_with_context,
    streaming_codex_chat::create_responses_sse_stream_from_chat_with_context,
    transform_codex_anthropic as messages, transform_codex_chat as chat,
};
use crate::{
    provider::Provider,
    proxy::{
        error::ProxyError,
        hyper_client::MAX_RESPONSE_BODY_BYTES,
        response_processor::strip_entity_headers_for_rebuilt_body,
        sse::{split_sse_lines, strip_sse_field, SseBuffer},
    },
};
use axum::{
    body::{to_bytes, Body, Bytes},
    response::Response,
};
use futures::{StreamExt, TryStreamExt};
use serde_json::{json, Value};
use std::io;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Bridge {
    Responses,
    Messages,
    Chat,
}

fn invalid() -> ProxyError {
    ProxyError::InvalidRequest("Invalid or unsupported Antigravity content".into())
}

fn image(part: &Value) -> Result<Value, ProxyError> {
    let blob = &part["inlineData"];
    let mime = blob["mimeType"]
        .as_str()
        .filter(|m| m.starts_with("image/"))
        .ok_or_else(invalid)?;
    let data = blob["data"]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or_else(invalid)?;
    Ok(json!({"type":"input_image","image_url":format!("data:{mime};base64,{data}")}))
}

// Gemini uses enum names like OBJECT and STRING. Never lowercase a property name or enum value.
fn normalize_schema(value: &mut Value) {
    match value {
        Value::Object(obj) => {
            if let Some(Value::String(t)) = obj.get_mut("type") {
                t.make_ascii_lowercase();
            }
            obj.values_mut().for_each(normalize_schema);
        }
        Value::Array(a) => a.iter_mut().for_each(normalize_schema),
        _ => {}
    }
}

fn input_items(body: &Value) -> Result<Vec<Value>, ProxyError> {
    let mut input = Vec::new();
    // AGY can omit both IDs on replay. Match repeated names in call order
    // and assign stable IDs so the next request reuses the same prefix.
    let mut pending = Vec::new();
    for turn in body["contents"].as_array().ok_or_else(invalid)? {
        let role = match turn["role"].as_str() {
            Some("model") => "assistant",
            Some("user" | "function") | None => "user",
            _ => return Err(invalid()),
        };
        for part in turn["parts"].as_array().ok_or_else(invalid)? {
            if part["thought"] == true {
                continue;
            }
            if let Some(text) = part["text"].as_str() {
                if !text.is_empty() {
                    input.push(json!({"role":role,"content":text}));
                }
            } else if let Some(call) = part.get("functionCall") {
                let name = call["name"].as_str().ok_or_else(invalid)?;
                let id = call["id"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned)
                    .unwrap_or_else(|| format!("call_agy_{}", input.len()));
                let args = call.get("args").cloned().unwrap_or_else(|| json!({}));
                if !args.is_object() {
                    return Err(invalid());
                }
                input.push(json!({"type":"function_call","name":name,"arguments":args.to_string(),"call_id":id}));
                pending.push((name, id));
            } else if let Some(result) = part.get("functionResponse") {
                let name = result["name"].as_str().ok_or_else(invalid)?;
                let id = result["id"].as_str().filter(|s| !s.is_empty());
                let index = pending
                    .iter()
                    .position(|(n, k)| *n == name && id.is_none_or(|i| i == k))
                    .ok_or_else(invalid)?;
                let (_, id) = pending.remove(index);
                let text = result.get("response").ok_or_else(invalid)?.to_string();
                let mut output = Value::String(text);
                if let Some(parts) = result["parts"].as_array() {
                    let mut blocks = vec![json!({"type":"input_text","text":output})];
                    for media in parts {
                        blocks.push(image(media)?);
                    }
                    output = Value::Array(blocks);
                }
                input.push(json!({"type":"function_call_output","call_id":id,"output":output}));
            } else {
                input.push(json!({"role":role,"content":[image(part)?]}));
            }
        }
    }
    if !pending.is_empty() || input.is_empty() {
        return Err(invalid());
    }
    Ok(input)
}

impl Bridge {
    pub(crate) fn for_provider(provider: &Provider, endpoint: &str) -> Option<Self> {
        let path = endpoint
            .split('?')
            .next()?
            .strip_prefix("/v1beta/models/")?;
        if !matches!(
            path.rsplit_once(':')?.1,
            "generateContent" | "streamGenerateContent"
        ) {
            return None;
        }
        match provider.meta.as_ref()?.api_format.as_deref()? {
            "openai_responses" => Some(Self::Responses),
            "anthropic" => Some(Self::Messages),
            "openai_chat" => Some(Self::Chat),
            _ => None,
        }
    }

    pub(crate) fn endpoint(self) -> &'static str {
        match self {
            Self::Responses => "/v1/responses",
            Self::Messages => "/v1/messages",
            Self::Chat => "/v1/chat/completions",
        }
    }

    pub(crate) fn request(self, endpoint: &str, body: Value) -> Result<Value, ProxyError> {
        let path = endpoint.split('?').next().ok_or_else(invalid)?;
        let model = super::agy::request_model_id(path, &body).ok_or_else(invalid)?;
        let mut out = json!({
            "model": model, "input": input_items(&body)?, "store": false,
            "stream": path.ends_with(":streamGenerateContent")
        });
        if let Some(parts) = body["systemInstruction"]["parts"].as_array() {
            let text = parts
                .iter()
                .map(|p| p["text"].as_str().ok_or_else(invalid))
                .collect::<Result<Vec<_>, _>>()?;
            out["instructions"] = json!(text.join("\n"));
        }
        let config = &body["generationConfig"];
        if let Some(max) = config.get("maxOutputTokens") {
            out["max_output_tokens"] = max.clone();
        }
        if let Some(level) = config["thinkingConfig"]["thinkingLevel"].as_str() {
            out["reasoning"] = json!({"effort":level.to_ascii_lowercase()});
        }
        let mut tools = Vec::new();
        for group in body["tools"].as_array().into_iter().flatten() {
            for f in group["functionDeclarations"]
                .as_array()
                .ok_or_else(invalid)?
            {
                let name = f["name"].as_str().ok_or_else(invalid)?;
                let mut schema = f
                    .get("parametersJsonSchema")
                    .or_else(|| f.get("parameters"))
                    .cloned()
                    .unwrap_or_else(|| json!({"type":"object","properties":{}}));
                normalize_schema(&mut schema);
                tools.push(json!({
                    "type": "function", "name": name, "strict": false,
                    "description": f["description"].as_str().unwrap_or_default(),
                    "parameters": schema
                }));
            }
        }
        if !tools.is_empty() {
            out["tools"] = Value::Array(tools);
        }
        match self {
            Self::Responses => {
                if let Some(key) =
                    super::transform_responses::derive_stable_responses_prompt_cache_key(&out)
                {
                    out["prompt_cache_key"] = json!(key);
                }
                Ok(out)
            }
            Self::Chat => chat::responses_to_chat_completions_with_reasoning(out, None, false),
            Self::Messages => messages::responses_request_to_anthropic(
                out,
                messages::DEFAULT_CODEX_ANTHROPIC_MAX_TOKENS,
            ),
        }
    }

    pub(crate) async fn reply(
        self,
        upstream: Response,
        sse: bool,
        stream: bool,
    ) -> Result<Response, ProxyError> {
        let (mut parts, body) = upstream.into_parts();
        strip_entity_headers_for_rebuilt_body(&mut parts.headers);
        parts.headers.insert(
            http::header::CONTENT_TYPE,
            http::HeaderValue::from_static(if stream {
                "text/event-stream"
            } else {
                "application/json"
            }),
        );
        let mut reply = Reply::default();
        let body = if sse {
            let source = body.into_data_stream().map_err(io::Error::other);
            let events = match self {
                Self::Messages => create_responses_sse_stream_from_anthropic_with_context(
                    source,
                    Default::default(),
                )
                .boxed(),
                Self::Chat => {
                    create_responses_sse_stream_from_chat_with_context(source, Default::default())
                        .boxed()
                }
                Self::Responses => source.boxed(),
            };
            let output = reply.events(events, stream);
            if stream {
                Body::from_stream(output)
            } else {
                let data = to_bytes(Body::from_stream(output), MAX_RESPONSE_BODY_BYTES)
                    .await
                    .map_err(|_| upstream_error())?;
                Body::from(data)
            }
        } else {
            let bytes = to_bytes(body, MAX_RESPONSE_BODY_BYTES)
                .await
                .map_err(|_| upstream_error())?;
            let mut response: Value =
                serde_json::from_slice(&bytes).map_err(|_| upstream_error())?;
            if self == Self::Messages {
                response = messages::anthropic_response_to_responses_with_context(
                    response,
                    &Default::default(),
                )?;
            } else if self == Self::Chat {
                response =
                    chat::chat_completion_to_response_with_context(response, &Default::default())?;
            }
            let data = reply
                .finish(&response, stream)
                .map_err(|_| upstream_error())?;
            Body::from(data)
        };
        Ok(Response::from_parts(parts, body))
    }
}

fn upstream_error() -> ProxyError {
    ProxyError::TransformError("Missing or invalid upstream completion".into())
}

fn genai_usage(usage: &Value) -> Value {
    let count = |v: &Value| v.as_u64().or_else(|| v.as_str()?.parse().ok()).unwrap_or(0);
    let input = count(&usage["input_tokens"]);
    let output = count(&usage["output_tokens"]);
    let thoughts = count(&usage["output_tokens_details"]["reasoning_tokens"]).min(output);
    json!({
        "promptTokenCount":input,
        "cachedContentTokenCount":count(&usage["input_tokens_details"]["cached_tokens"]).min(input),
        "candidatesTokenCount":output-thoughts,"thoughtsTokenCount":thoughts,
        "totalTokenCount":input.saturating_add(output)
    })
}

// Keep complete calls until the terminal event: never execute truncated JSON.
#[derive(Default)]
struct Reply {
    calls: Vec<Value>,
    text: String,
}

impl Reply {
    fn packet(
        stream: bool,
        parts: Vec<Value>,
        finish: Option<&str>,
        usage: Option<&Value>,
    ) -> String {
        let mut candidate = json!({"index":0,"content":{"role":"model","parts":parts}});
        if let Some(reason) = finish {
            candidate["finishReason"] = json!(reason);
        }
        let mut packet = json!({"candidates":[candidate]});
        if let Some(u) = usage.filter(|u| u.is_object()) {
            packet["usageMetadata"] = genai_usage(u);
        }
        if stream {
            format!("data: {packet}\n\n")
        } else {
            packet.to_string()
        }
    }

    fn add_call(&mut self, item: &Value) -> io::Result<()> {
        let missing = || io::Error::other("incomplete upstream tool call");
        let id = item["call_id"]
            .as_str()
            .filter(|s| !s.is_empty())
            .ok_or_else(missing)?;
        if self
            .calls
            .iter()
            .any(|call| call["functionCall"]["id"] == id)
        {
            return Ok(());
        }
        let name = item["name"]
            .as_str()
            .filter(|s| !s.is_empty())
            .ok_or_else(missing)?;
        let args: Value = serde_json::from_str(item["arguments"].as_str().ok_or_else(missing)?)?;
        if !args.is_object() {
            return Err(missing());
        }
        self.calls
            .push(json!({"functionCall":{"name":name,"id":id,"args":args}}));
        Ok(())
    }

    fn finish(&mut self, response: &Value, stream: bool) -> io::Result<String> {
        if matches!(
            response["status"].as_str(),
            Some("failed" | "cancelled" | "in_progress")
        ) || !response["error"].is_null()
        {
            return Err(io::Error::other("upstream response failed"));
        }
        let incomplete = response["status"] == "incomplete";
        let mut final_text = String::new();
        for item in response["output"].as_array().into_iter().flatten() {
            if item["type"] == "function_call" && !incomplete && item["status"] != "incomplete" {
                self.add_call(item)?;
            }
            if item["type"] == "message" {
                for part in item["content"].as_array().into_iter().flatten() {
                    if let Some(text) = part["text"].as_str().or_else(|| part["refusal"].as_str()) {
                        final_text.push_str(text);
                    }
                }
            }
        }
        let mut parts = Vec::new();
        let suffix = final_text.strip_prefix(&self.text).unwrap_or_default();
        if !stream {
            self.text.push_str(suffix);
        }
        let text = if stream { suffix } else { &self.text };
        if !text.is_empty() {
            parts.push(json!({"text":text}));
        }
        let reason = if !incomplete {
            parts.append(&mut self.calls);
            if parts.is_empty() && self.text.is_empty() {
                return Err(io::Error::other("empty upstream completion"));
            }
            "STOP"
        } else if response["incomplete_details"]["reason"] == "content_filter" {
            "SAFETY"
        } else {
            "MAX_TOKENS"
        };
        Ok(Self::packet(
            stream,
            parts,
            Some(reason),
            response.get("usage"),
        ))
    }

    fn events(
        mut self,
        mut source: futures::stream::BoxStream<'static, io::Result<Bytes>>,
        stream: bool,
    ) -> impl futures::Stream<Item = io::Result<Bytes>> + Send {
        async_stream::try_stream! {
            let mut frames = SseBuffer::with_max_pending_bytes(MAX_RESPONSE_BODY_BYTES);
            let mut remaining = MAX_RESPONSE_BODY_BYTES;
            loop {
                let end = match source.next().await {
                    Some(next) => {
                        let bytes = next?;
                        remaining = remaining
                            .checked_sub(bytes.len())
                            .ok_or_else(|| io::Error::other("upstream stream too large"))?;
                        frames.try_push_bytes(&bytes)?;
                        false
                    }
                    None => {
                        frames.try_push_bytes(b"\n\n")?;
                        true
                    }
                };
                while let Some(frame) = frames.next_block() {
                    let data = split_sse_lines(frame)
                        .into_iter()
                        .filter_map(|line| strip_sse_field(line, "data"))
                        .collect::<Vec<_>>()
                        .join("\n");
                    if data.is_empty() || data == "[DONE]" {
                        continue;
                    }
                    let event: Value = serde_json::from_str(&data).map_err(io::Error::other)?;
                    match event["type"].as_str() {
                        Some("response.output_text.delta" | "response.refusal.delta") => {
                            if let Some(text) = event["delta"].as_str().filter(|s| !s.is_empty()) {
                                if stream {
                                    yield Bytes::from(Self::packet(true,vec![json!({"text":text})],None,None));
                                }
                                self.text.push_str(text);
                            }
                        }
                        Some("response.output_item.done")
                            if event["item"]["type"] == "function_call"
                                && event["item"]["status"] != "incomplete" =>
                        {
                            self.add_call(&event["item"])?;
                        }
                        Some("response.completed" | "response.incomplete") => {
                            let mut response = event["response"].clone();
                            if !response.is_object() {
                                Err(io::Error::other("missing response object"))?;
                            }
                            if event["type"] == "response.incomplete" {
                                response["status"] = json!("incomplete");
                            }
                            yield Bytes::from(self.finish(&response, stream)?);
                            return;
                        }
                        Some("response.failed" | "error") => {
                            Err(io::Error::other("upstream stream failed"))?
                        }
                        _ if !event["error"].is_null() => Err(io::Error::other("upstream error envelope"))?,
                        _ => {}
                    }
                }
                if end {
                    Err(io::Error::other("upstream stream missing terminal event"))?;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::provider::ProviderMeta;
    use crate::services::provider::agy_direct;

    const PATH: &str = "/v1beta/models/claude-opus-5-6:streamGenerateContent?alt=sse";

    fn request() -> Value {
        let image = json!({"inlineData":{"mimeType":"image/png","data":"YWJj"}});
        json!({
            "systemInstruction":{"parts":[{"text":"instructions"}]},
            "tools":[{"functionDeclarations":[{"name":"read","parameters":{"type":"OBJECT",
                "properties":{"Path":{"type":"STRING"}}}}]}],
            "generationConfig":{"thinkingConfig":{"thinkingLevel":"MEDIUM"}},
            "contents":[
                {"role":"user","parts":[{"text":"read"},image]},
                {"role":"model","parts":[{"functionCall":{"name":"read","args":{"Path":"a"}}}]},
                {"role":"user","parts":[{"functionResponse":{"name":"read","response":{"output":"ok"},"parts":[image]}}]}
            ]
        })
    }

    #[test]
    fn media_and_idless_tool_round_trip() {
        let gpt = PATH.replace("claude-opus-5-6", "gpt-6.3-astra");
        let r = Bridge::Responses.request(&gpt, request()).unwrap();
        assert!(r["prompt_cache_key"].is_string());
        assert_eq!(r["input"][2]["call_id"], r["input"][3]["call_id"]);
        assert_eq!(
            r["tools"][0]["parameters"]["properties"]["Path"]["type"],
            "string"
        );
        assert_eq!(r["reasoning"]["effort"], "medium");
        assert_eq!(
            r["input"][3]["output"][1]["image_url"],
            "data:image/png;base64,YWJj"
        );
        let m = Bridge::Messages.request(PATH, request()).unwrap();
        assert_eq!(m["thinking"]["type"], "adaptive");
        assert_eq!(
            m["messages"][2]["content"][0]["content"][1]["source"]["data"],
            "YWJj"
        );
        let c = Bridge::Chat.request(PATH, request()).unwrap();
        assert!(c["messages"]
            .to_string()
            .contains("data:image/png;base64,YWJj"));
        let mut bad = request();
        bad["contents"][2]["parts"][0]["functionResponse"]["name"] = json!("other");
        assert!(Bridge::Messages.request(PATH, bad).is_err());
    }

    #[test]
    fn only_generation_on_converted_cards_uses_the_bridge() {
        let mut p = Provider::with_id(
            "a".into(),
            "a".into(),
            json!({
                "env":{"GOOGLE_GEMINI_BASE_URL":"https://example.test","GEMINI_API_KEY":"fixture"},
                "gateway":{"models":["m"]}
            }),
            None,
        );
        assert!(Bridge::for_provider(&p, PATH).is_none());
        assert!(agy_direct::direct_projection(&p).is_ok());
        let route = agy_direct::projection(&p).unwrap();
        let mut contract = crate::live::project::agy::AgyProjection::proxy_contract(
            &route,
            "http://localhost",
            "test",
        );
        assert!(!contract.top.contains_key("models"));
        contract.append_stack_models(&[json!({"modelId":"ccs-test--m","supportsImages":true})]);
        assert_eq!(contract.top["models"]["list"][1]["supportsImages"], true);
        for format in ["openai_responses", "anthropic", "openai_chat"] {
            p.meta = Some(ProviderMeta {
                api_format: Some(format.into()),
                ..Default::default()
            });
            assert!(agy_direct::direct_projection(&p).is_err());
            assert!(agy_direct::can_route(&p));
            assert!(Bridge::for_provider(&p, PATH).is_some());
            for path in [
                "/v1beta/models",
                "/v1beta/models/m:countTokens",
                "/v1/chat/completions",
            ] {
                assert!(Bridge::for_provider(&p, path).is_none());
            }
        }
        p.settings_config["gateway"]["caCertPath"] = json!("custom.pem");
        assert!(!agy_direct::can_route(&p));
    }

    #[tokio::test]
    async fn sse_emits_one_complete_call_and_preserves_usage() {
        let call = json!({"type":"function_call","name":"read","call_id":"c","arguments":"{}"});
        let events = [
            json!({"type":"response.output_text.delta","delta":"你好"}),
            json!({"type":"response.output_item.done","item":call}),
            json!({"type":"response.completed","response":{"output":[call],"usage":{
                "input_tokens":23084,"output_tokens":22,"input_tokens_details":{"cached_tokens":21856}}}}),
        ];
        let data = events
            .iter()
            .map(|e| format!("data: {e}"))
            .collect::<Vec<_>>()
            .join("\r\n\r\n");
        let fragments = data
            .bytes()
            .map(|b| Ok::<_, io::Error>(Bytes::from(vec![b])))
            .collect::<Vec<_>>();
        let r = Bridge::Responses
            .reply(
                Response::new(Body::from_stream(futures::stream::iter(fragments))),
                true,
                true,
            )
            .await
            .unwrap();
        let bytes = to_bytes(r.into_body(), 8192).await.unwrap();
        let data = std::str::from_utf8(&bytes).unwrap();
        assert_eq!(data.matches("你好").count(), 1);
        assert_eq!(data.matches("functionCall").count(), 1);
        assert!(data.contains("\"cachedContentTokenCount\":21856"));
        for data in [
            "data: {\"type\":\"response.failed\"}\n\n",
            "data: [DONE]\n\n",
        ] {
            let r = Bridge::Responses
                .reply(Response::new(Body::from(data)), true, true)
                .await
                .unwrap();
            assert!(to_bytes(r.into_body(), 8192).await.is_err());
        }
    }
}
