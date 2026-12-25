//! Opt-in conversion for Antigravity's OpenAI Chat wire. The provider owns
//! the upstream format, including when the next failover attempt switches it.
use super::{
    streaming_codex_anthropic::create_responses_sse_stream_from_anthropic_with_context,
    transform_codex_anthropic as messages,
};
use crate::{
    live::project::agy::{row_wire_protocol, WIRE_OPENAI},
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
}

impl Bridge {
    pub(crate) fn for_provider(provider: &Provider, endpoint: &str) -> Option<Self> {
        if endpoint.split('?').next()? != "/v1/chat/completions"
            || row_wire_protocol(&provider.settings_config) != WIRE_OPENAI
        {
            return None;
        }
        match provider
            .settings_config
            .pointer("/gateway/upstreamFormat")?
            .as_str()?
        {
            "responses" => Some(Self::Responses),
            "anthropic" => Some(Self::Messages),
            _ => None,
        }
    }

    pub(crate) fn endpoint(self, original: &str) -> String {
        original.replacen(
            "/v1/chat/completions",
            match self {
                Self::Responses => "/v1/responses",
                Self::Messages => "/v1/messages",
            },
            1,
        )
    }

    pub(crate) fn request(self, chat: Value) -> Result<Value, ProxyError> {
        let mut input = Vec::new();
        let invalid =
            || ProxyError::InvalidRequest("Invalid Antigravity Chat message or function".into());
        for message in chat["messages"].as_array().ok_or_else(invalid)? {
            let role = message["role"].as_str().ok_or_else(invalid)?;
            let content = &message["content"];
            if role == "tool" {
                let id = message["tool_call_id"].as_str().ok_or_else(invalid)?;
                let output = content
                    .as_str()
                    .map(str::to_owned)
                    .unwrap_or_else(|| content.to_string());
                input.push(json!({"type":"function_call_output","call_id":id,"output":output}));
                continue;
            }
            if !content.is_null() && content != "" {
                let content = match content {
                    Value::String(_) => content.clone(),
                    Value::Array(parts) => {
                        let mut result = Vec::new();
                        for part in parts {
                            result.push(match part["type"].as_str(){
                                Some("text")=>json!({"type":if role=="assistant" {"output_text"} else {"input_text"},"text":part["text"]}),
                                Some("image_url")=>json!({"type":"input_image","image_url":part["image_url"]["url"]}),
                                _=>return Err(invalid()),
                            });
                        }
                        Value::Array(result)
                    }
                    _ => return Err(invalid()),
                };
                input.push(json!({"role":role,"content":content}));
            }
            for call in message["tool_calls"].as_array().into_iter().flatten() {
                let f = &call["function"];
                input.push(json!({"type":"function_call","call_id":call["id"].as_str().ok_or_else(invalid)?,
                    "name":f["name"].as_str().ok_or_else(invalid)?,
                    "arguments":f["arguments"].as_str().ok_or_else(invalid)?}));
            }
        }
        let mut body = json!({"model":chat["model"],"input":input,"store":false,"stream":chat["stream"]==true});
        for key in [
            "parallel_tool_calls",
            "prompt_cache_key",
            "prompt_cache_options",
        ] {
            if let Some(value) = chat.get(key) {
                body[key] = value.clone();
            }
        }
        if let Some(max) = chat
            .get("max_completion_tokens")
            .or_else(|| chat.get("max_tokens"))
        {
            body["max_output_tokens"] = max.clone();
        }
        if let Some(effort) = chat["reasoning_effort"].as_str() {
            body["reasoning"] = json!({"effort":effort});
        }
        if let Some(tools) = chat["tools"].as_array() {
            let mut functions = Vec::with_capacity(tools.len());
            for tool in tools {
                if tool["type"] != "function" || !tool["function"]["name"].is_string() {
                    return Err(invalid());
                }
                let mut f = tool["function"].clone();
                f["type"] = json!("function");
                // Responses defaults can otherwise make optional Chat parameters required.
                if f.get("strict").is_none() {
                    f["strict"] = json!(false);
                }
                functions.push(f);
            }
            body["tools"] = Value::Array(functions);
        }
        if let Some(choice) = chat.get("tool_choice") {
            body["tool_choice"] = if choice["type"] == "function" {
                json!({"type":"function","name":choice["function"]["name"]})
            } else {
                choice.clone()
            };
        }
        match self {
            Self::Responses => Ok(body),
            Self::Messages => messages::responses_request_to_anthropic(
                body,
                messages::DEFAULT_CODEX_ANTHROPIC_MAX_TOKENS,
            ),
        }
    }

    pub(crate) async fn reply(
        self,
        upstream: Response,
        sse: bool,
        stream: bool,
        model: &str,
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
        let mut chat = ChatReply::new(model);
        let body = if sse {
            let source = body.into_data_stream().map_err(io::Error::other);
            let events = match self {
                Self::Messages => create_responses_sse_stream_from_anthropic_with_context(
                    source,
                    Default::default(),
                )
                .boxed(),
                Self::Responses => source.boxed(),
            };
            let output = chat.events(events, stream);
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
            }
            let data = chat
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

fn chat_usage(usage: &Value) -> Value {
    let mut result = json!({"prompt_tokens":usage["input_tokens"],"completion_tokens":usage["output_tokens"],"total_tokens":usage["total_tokens"]});
    for (src, dst) in [
        ("input_tokens_details", "prompt_tokens_details"),
        ("output_tokens_details", "completion_tokens_details"),
    ] {
        if let Some(details) = usage.get(src) {
            result[dst] = details.clone();
        }
    }
    result
}

// Buffer complete function calls until the terminal event. A truncated
// arguments string must never reach the agent as an executable tool call.
struct ChatReply {
    meta: Value,
    calls: Vec<Value>,
    text: String,
}

impl ChatReply {
    fn new(model: &str) -> Self {
        Self {
            meta: json!({"id":format!("chatcmpl-{}",uuid::Uuid::new_v4()),"model":model,"created":chrono::Utc::now().timestamp()}),
            calls: Vec::new(),
            text: String::new(),
        }
    }

    fn packet(&self, stream: bool, content: Value, finish: Value, usage: Option<&Value>) -> String {
        let mut packet = self.meta.clone();
        let (object, key) = if stream {
            ("chat.completion.chunk", "delta")
        } else {
            ("chat.completion", "message")
        };
        packet["object"] = json!(object);
        packet["choices"] = json!([{"index":0,(key):content,"finish_reason":finish}]);
        if let Some(u) = usage.filter(|u| u.is_object()) {
            packet["usage"] = chat_usage(u);
        }
        if stream {
            format!("data: {packet}\n\n")
        } else {
            packet.to_string()
        }
    }

    fn add_call(&mut self, item: &Value) -> io::Result<()> {
        let invalid = || io::Error::other("incomplete upstream tool call");
        let id = item["call_id"]
            .as_str()
            .filter(|s| !s.is_empty())
            .ok_or_else(invalid)?;
        if self.calls.iter().any(|call| call["id"] == id) {
            return Ok(());
        }
        let name = item["name"]
            .as_str()
            .filter(|s| !s.is_empty())
            .ok_or_else(invalid)?;
        let args = item["arguments"].as_str().ok_or_else(invalid)?;
        if !serde_json::from_str::<Value>(args).is_ok_and(|args| args.is_object()) {
            return Err(invalid());
        }
        self.calls
            .push(json!({"type":"function","id":id,"function":{"name":name,"arguments":args}}));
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
        if incomplete {
            self.calls.clear();
        }
        let suffix = final_text.strip_prefix(&self.text).unwrap_or_default();
        if self.text.is_empty() && suffix.is_empty() && self.calls.is_empty() && !incomplete {
            return Err(io::Error::other("upstream completion is empty"));
        }
        let reason = if incomplete {
            "length"
        } else if !self.calls.is_empty() {
            "tool_calls"
        } else {
            "stop"
        };
        let mut message = json!({});
        if !stream || self.text.is_empty() {
            message["role"] = json!("assistant");
        }
        if !stream {
            message["content"] = json!(format!("{}{suffix}", self.text));
        } else if !suffix.is_empty() {
            message["content"] = json!(suffix);
        }
        if !self.calls.is_empty() {
            if stream {
                for (index, call) in self.calls.iter_mut().enumerate() {
                    call["index"] = json!(index);
                }
            }
            message["tool_calls"] = json!(self.calls);
        }
        let mut output = self.packet(stream, message, json!(reason), response.get("usage"));
        if stream {
            output.push_str("data: [DONE]\n\n");
        }
        Ok(output)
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
                                    let mut delta = json!({"content":text});
                                    if self.text.is_empty() {
                                        delta["role"] = json!("assistant");
                                    }
                                    yield Bytes::from(self.packet(true, delta, Value::Null, None));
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

    fn chat() -> Value {
        json!({
            "model":"claude-opus-5-6", "stream":true, "reasoning_effort":"medium",
            "prompt_cache_key":"same-session",
            "tools":[{"type":"function","function":{"name":"read","parameters":{"type":"object"}}}],
            "messages":[
                {"role":"system","content":"instructions"},
                {"role":"user","content":[{"type":"text","text":"read a file"}]},
                {"role":"assistant","tool_calls":[{"id":"call_1","type":"function","function":{"name":"read","arguments":"{}"}}]},
                {"role":"tool","tool_call_id":"call_1","content":"result"}
            ]
        })
    }

    #[test]
    fn only_explicit_chat_routes_convert() {
        let path = "/v1/chat/completions?mode=test";
        let mut p = Provider::with_id(
            "a".into(),
            "a".into(),
            json!({"gateway":{"wireProtocol":"openai"}}),
            None,
        );
        assert_eq!(Bridge::for_provider(&p, path), None);
        p.settings_config["gateway"]["upstreamFormat"] = json!("responses");
        assert_eq!(
            Bridge::for_provider(&p, path).unwrap().endpoint(path),
            "/v1/responses?mode=test"
        );
        assert_eq!(Bridge::for_provider(&p, "/v1/models"), None);
        p.settings_config["gateway"]["upstreamFormat"] = json!("anthropic");
        assert_eq!(
            Bridge::for_provider(&p, path).unwrap().endpoint(path),
            "/v1/messages?mode=test"
        );
        p.settings_config["gateway"]["wireProtocol"] = json!("genai");
        assert_eq!(Bridge::for_provider(&p, path), None);
    }

    #[test]
    fn converts_agent_tool_round_trips_and_effort() {
        let r = Bridge::Responses.request(chat()).unwrap();
        assert_eq!(r["input"][2]["type"], "function_call");
        assert_eq!(r["input"][3]["call_id"], "call_1");
        assert_eq!(r["tools"][0]["strict"], false);
        assert_eq!(r["reasoning"]["effort"], "medium");
        assert_eq!(r["prompt_cache_key"], "same-session");
        assert!(r.get("messages").is_none());
        let m = Bridge::Messages.request(chat()).unwrap();
        assert_eq!(m["thinking"]["type"], "adaptive");
        assert_eq!(m["messages"][2]["content"][0]["tool_use_id"], "call_1");
        assert_eq!(m["tools"][0]["name"], "read");
        assert!(m.get("reasoning_effort").is_none());
    }

    #[tokio::test]
    async fn streamed_chat_keeps_usage_and_emits_each_tool_once() {
        let call = json!({"type":"function_call","name":"read","call_id":"c","arguments":"{}"});
        let events = [
            json!({"type":"response.output_text.delta","delta":"你好"}),
            json!({"type":"response.output_item.done","item":call}),
            json!({"type":"response.completed","response":{"output":[call],"usage":{
                "input_tokens":23084,"output_tokens":22,"total_tokens":23106,
                "input_tokens_details":{"cached_tokens":21856}}}}),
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
        let body = Body::from_stream(futures::stream::iter(fragments));
        let upstream = Response::builder()
            .header("content-length", "1")
            .body(body)
            .unwrap();
        let r = Bridge::Responses
            .reply(upstream, true, true, "m")
            .await
            .unwrap();
        assert!(!r.headers().contains_key("content-length"));
        let bytes = to_bytes(r.into_body(), 8192).await.unwrap();
        let data = std::str::from_utf8(&bytes).unwrap();
        assert!(data.ends_with("data: [DONE]\n\n"));
        assert_eq!(data.matches("你好").count(), 1);
        assert_eq!(data.matches("\"id\":\"c\"").count(), 1);
        let end: Value =
            serde_json::from_str(data.lines().nth(2).unwrap().strip_prefix("data: ").unwrap())
                .unwrap();
        assert_eq!(end["usage"]["prompt_tokens"], 23084);
        assert_eq!(
            end["usage"]["prompt_tokens_details"]["cached_tokens"],
            21856
        );
        assert_eq!(end["choices"][0]["finish_reason"], "tool_calls");
    }

    #[tokio::test]
    async fn messages_json_and_failed_or_truncated_streams() {
        let upstream = json!({"id":"msg_123","type":"message","stop_reason":"end_turn",
            "model":"claude-opus-5-6","content":[{"type":"text","text":"answer"}],
            "usage":{"input_tokens":7,"output_tokens":1,"cache_read_input_tokens":1024}});
        let r = Bridge::Messages
            .reply(
                Response::new(Body::from(upstream.to_string())),
                false,
                false,
                "m",
            )
            .await
            .unwrap();
        let completion: Value =
            serde_json::from_slice(&to_bytes(r.into_body(), 8192).await.unwrap()).unwrap();
        assert_eq!(completion["choices"][0]["message"]["content"], "answer");
        assert_eq!(completion["usage"]["prompt_tokens"], 1031);
        assert_eq!(
            completion["usage"]["prompt_tokens_details"]["cached_tokens"],
            1024
        );
        for data in [
            "data: {\"type\":\"response.failed\"}\n\n",
            "data: [DONE]\n\n",
        ] {
            let r = Bridge::Responses
                .reply(Response::new(Body::from(data)), true, true, "m")
                .await
                .unwrap();
            assert!(to_bytes(r.into_body(), 8192).await.is_err());
        }
    }

    #[tokio::test]
    async fn agy_routing_uses_selected_wire_and_credentials() {
        use crate::{
            app_config::AppType,
            database::Database,
            proxy::{handlers::handle_agy, server::ProxyState},
        };
        use axum::{
            extract::State,
            http::{HeaderMap, Request, Uri},
            Json,
        };
        use std::sync::Arc;
        let _ = rustls::crypto::ring::default_provider().install_default();
        let (tx, mut requests) = tokio::sync::mpsc::unbounded_channel();
        let mock = axum::Router::new().fallback(move |uri: Uri, headers: HeaderMap, Json(body): Json<Value>| {
            tx.send(body.clone()).unwrap();
            async move {
                assert_eq!(body["model"],"claude-opus-5-6");
                if uri.path()=="/v1/messages" {
                    assert_eq!(headers["x-api-key"],"fixture");
                    assert_eq!(headers["anthropic-version"],"2023-06-01");
                    assert!(!headers.contains_key("authorization"));
                    assert_eq!(body["thinking"]["type"],"adaptive");
                    Json(json!({"type":"message","stop_reason":"end_turn","content":[{"type":"text","text":"anthropic"}]}))
                } else {
                    assert_eq!(uri.path(),"/v1/responses");
                    assert_eq!(headers["authorization"], "Bearer fixture");
                    assert_eq!(body["reasoning"]["effort"],"medium");
                    Json(json!({"status":"completed","output":[{"type":"message","content":[{"type":"output_text","text":"responses"}]}]}))
                }
            }
        });
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move { axum::serve(listener, mock).await.unwrap() });
        for (format, cache_injection) in [
            ("responses", true),
            ("anthropic", true),
            ("anthropic", false),
        ] {
            let db = Arc::new(Database::memory().unwrap());
            let p = Provider::with_id(
                "a".into(),
                "a".into(),
                json!({
                    "env":{"GOOGLE_GEMINI_BASE_URL":format!("http://{addr}/v1"),"GEMINI_API_KEY":"fixture"},
                    "gateway":{"wireProtocol":"openai","upstreamFormat":format}
                }),
                None,
            );
            db.save_provider(&AppType::Agy, &p).unwrap();
            db.set_current_provider(&AppType::Agy, "a").unwrap();
            db.set_optimizer_config(&crate::proxy::types::OptimizerConfig {
                cache_injection,
                ..Default::default()
            })
            .unwrap();
            let mut input = chat();
            input["stream"] = json!(false);
            let req = Request::post("/agy/v1/chat/completions")
                .header("authorization", "Bearer placeholder")
                .body(Body::from(input.to_string()))
                .unwrap();
            let r = handle_agy(State(ProxyState::for_test(db)), req.uri().clone(), req)
                .await
                .unwrap();
            let data: Value =
                serde_json::from_slice(&to_bytes(r.into_body(), 8192).await.unwrap()).unwrap();
            assert_eq!(data["choices"][0]["message"]["content"], format);
            let sent = requests.try_recv().unwrap();
            if format == "anthropic" && cache_injection {
                for block in [
                    &sent["tools"][0],
                    &sent["system"][0],
                    &sent["messages"][2]["content"][0],
                ] {
                    assert_eq!(block["cache_control"], json!({"type":"ephemeral"}));
                }
            } else {
                assert!(!sent.to_string().contains("cache_control"));
            }
        }
        server.abort();
    }
}
