//! State machine for converting OpenAI streaming chunks into Anthropic SSE frames.

use super::*;
use std::collections::{HashMap, HashSet};

#[derive(Default)]
pub(super) struct AnthropicSseState {
    message_id: Option<String>,
    current_model: Option<String>,
    next_content_index: u32,
    has_sent_message_start: bool,
    has_emitted_message_delta: bool,
    pending_message_delta: Option<(Option<String>, Option<Value>)>,
    latest_usage: Option<Value>,
    current_non_tool_block_type: Option<&'static str>,
    current_non_tool_block_index: Option<u32>,
    inline_think: InlineThinkSplitter,
    tool_blocks_by_index: HashMap<usize, ToolBlockState>,
    open_tool_block_indices: HashSet<u32>,
}

impl AnthropicSseState {
    pub(super) fn flush_inline_think(&mut self, out: &mut Vec<Bytes>) {
        let (thinking, text) = self.inline_think.flush();
        for (block_type, delta) in [("thinking", thinking), ("text", text)] {
            if let Some(delta) = &delta {
                for sse_data in non_tool_block_events(
                    block_type,
                    delta,
                    &mut self.next_content_index,
                    &mut self.current_non_tool_block_type,
                    &mut self.current_non_tool_block_index,
                ) {
                    out.push(Bytes::from(sse_data));
                }
            }
        }
    }

    /// Process one `data:` payload. Returns true when `[DONE]` terminated the stream.
    pub(super) fn process_data(&mut self, data: &str, out: &mut Vec<Bytes>) -> bool {
        if data.trim() == "[DONE]" {
            log::debug!("[Claude/OpenRouter] <<< OpenAI SSE: [DONE]");

            // 流结束边界：冲刷 inline think 残留（幂等，通常已在前面的
            // finish_reason 边界冲刷过）。
            let (thinking, text) = self.inline_think.flush();
            for (block_type, delta) in [("thinking", thinking), ("text", text)] {
                if let Some(delta) = &delta {
                    for sse_data in non_tool_block_events(
                        block_type,
                        delta,
                        &mut self.next_content_index,
                        &mut self.current_non_tool_block_type,
                        &mut self.current_non_tool_block_index,
                    ) {
                        out.push(Bytes::from(sse_data));
                    }
                }
            }

            // [DONE] 边界：补关仍开着的块。finish_reason 缺失
            //（部分上游只发 [DONE]）或其后又来迟到增量重开了块时，
            // 终止事件前必须有配对的 content_block_stop。
            for sse_data in open_block_stop_events(
                &mut self.current_non_tool_block_index,
                &mut self.current_non_tool_block_type,
                &mut self.open_tool_block_indices,
            ) {
                out.push(Bytes::from(sse_data));
            }

            // 流正常结束，发出缓存的 message_delta（含完整 usage）。
            if let Some((stop_reason, usage_json)) = self.pending_message_delta.take() {
                let event = build_message_delta_event(stop_reason, usage_json);
                let sse_data = format!(
                    "event: message_delta\ndata: {}\n\n",
                    serde_json::to_string(&event).unwrap_or_default()
                );
                log::debug!("[Claude/OpenRouter] >>> Anthropic SSE: message_delta (from pending)");
                out.push(Bytes::from(sse_data));
            }

            let event = json!({"type": "message_stop"});
            let sse_data = format!(
                "event: message_stop\ndata: {}\n\n",
                serde_json::to_string(&event).unwrap_or_default()
            );
            log::debug!("[Claude/OpenRouter] >>> Anthropic SSE: message_stop");
            out.push(Bytes::from(sse_data));
            // [DONE] is terminal; do not read or emit anything after message_stop.
            return true;
        }

        if let Ok(chunk) = serde_json::from_str::<OpenAIStreamChunk>(data) {
            log::debug!("[Claude/OpenRouter] <<< SSE chunk received");

            if self.message_id.is_none() && !chunk.id.is_empty() {
                self.message_id = Some(chunk.id.clone());
            }
            if self.current_model.is_none() && !chunk.model.is_empty() {
                self.current_model = Some(chunk.model.clone());
            }

            let chunk_usage_json = chunk.usage.as_ref().and_then(|usage| {
                if !usage.has_any_tokens() && self.latest_usage.is_some() {
                    None
                } else {
                    Some(build_anthropic_usage_json(usage))
                }
            });
            if let Some(usage_json) = &chunk_usage_json {
                self.latest_usage = Some(usage_json.clone());
                if let Some((_, pending_usage)) = self.pending_message_delta.as_mut() {
                    *pending_usage = Some(usage_json.clone());
                }
            }

            if let Some(choice) = chunk.choices.first() {
                if !self.has_sent_message_start {
                    // Build usage with cache tokens if available from first chunk
                    let mut start_usage = json!({
                        "input_tokens": 0,
                        "output_tokens": 0
                    });
                    if let Some(u) = &chunk.usage {
                        let cached = extract_cache_read_tokens(u).unwrap_or(0);
                        let cache_creation = extract_cache_write_tokens(u).unwrap_or(0);
                        let input = u
                            .prompt_tokens
                            .saturating_sub(cached)
                            .saturating_sub(cache_creation);
                        start_usage["input_tokens"] = json!(input);
                        if cached > 0 {
                            start_usage["cache_read_input_tokens"] = json!(cached);
                        }
                        if cache_creation > 0 {
                            start_usage["cache_creation_input_tokens"] = json!(cache_creation);
                        }
                    }

                    let event = json!({
                        "type": "message_start",
                        "message": {
                            "id": self.message_id.clone().unwrap_or_default(),
                            "type": "message",
                            "role": "assistant",
                            "model": self.current_model.clone().unwrap_or_default(),
                            "content": [],
                            "usage": start_usage
                        }
                    });
                    let sse_data = format!(
                        "event: message_start\ndata: {}\n\n",
                        serde_json::to_string(&event).unwrap_or_default()
                    );
                    out.push(Bytes::from(sse_data));
                    self.has_sent_message_start = true;
                }

                // 处理 reasoning（thinking）
                // 某些上游始终填充 reasoning_content，输出正文时也带上空字符串。空值会匹配
                // Some("") 进入本分支，与下方 content 分支轮流改写 self.current_non_tool_block_type，
                // 导致单个 chunk 内 text/thinking 块被反复关闭重开，正文碎片化。
                // 非流式路径 openai_to_anthropic 已对 reasoning_content 做同样的空值过滤，
                // 此处与之保持一致（也与下方 content 分支的 !content.is_empty() 对称）。
                if let Some(reasoning) = choice.delta.reasoning.as_ref().filter(|r| !r.is_empty()) {
                    for sse_data in non_tool_block_events(
                        "thinking",
                        reasoning,
                        &mut self.next_content_index,
                        &mut self.current_non_tool_block_type,
                        &mut self.current_non_tool_block_index,
                    ) {
                        out.push(Bytes::from(sse_data));
                    }
                }

                // 处理文本内容。content 可能是分段数组（Mistral 的
                // thinking / text 段），按顺序拆开：thinking 段直接下发为
                // thinking；正文里流首内联的 <think>/<thinking> 块
                // （DeepSeek 系、MiniMax M3 等 Chat 兼容上游）先剥离为
                // thinking，剩余正文按原逻辑下发。
                let segments = choice
                    .delta
                    .content
                    .as_ref()
                    .map(chat_content_segments)
                    .unwrap_or_default();
                for segment in segments {
                    let (thinking, text) = match segment {
                        ChatContentSegment::Thinking(thinking) => (Some(thinking), None),
                        ChatContentSegment::Text(content) => self.inline_think.push(&content),
                    };
                    for (block_type, delta) in [("thinking", thinking), ("text", text)] {
                        if let Some(delta) = &delta {
                            for sse_data in non_tool_block_events(
                                block_type,
                                delta,
                                &mut self.next_content_index,
                                &mut self.current_non_tool_block_type,
                                &mut self.current_non_tool_block_index,
                            ) {
                                out.push(Bytes::from(sse_data));
                            }
                        }
                    }
                }

                // 处理工具调用
                if let Some(tool_calls) = &choice.delta.tool_calls {
                    if !tool_calls.is_empty() {
                        // 工具调用边界：先冲刷 inline think 残留再关块。
                        // 拖到 finish_reason 才下发的话，这些内容会在
                        // 工具块打开之后才开块，顺序颠倒且块交叠。
                        let (thinking, text) = self.inline_think.flush();
                        for (block_type, delta) in [("thinking", thinking), ("text", text)] {
                            if let Some(delta) = &delta {
                                for sse_data in non_tool_block_events(
                                    block_type,
                                    delta,
                                    &mut self.next_content_index,
                                    &mut self.current_non_tool_block_type,
                                    &mut self.current_non_tool_block_index,
                                ) {
                                    out.push(Bytes::from(sse_data));
                                }
                            }
                        }

                        if let Some(index) = self.current_non_tool_block_index.take() {
                            let event = json!({
                                "type": "content_block_stop",
                                "index": index
                            });
                            let sse_data = format!(
                                "event: content_block_stop\ndata: {}\n\n",
                                serde_json::to_string(&event).unwrap_or_default()
                            );
                            out.push(Bytes::from(sse_data));
                        }
                        self.current_non_tool_block_type = None;

                        for tool_call in tool_calls {
                            let (
                                anthropic_index,
                                id,
                                name,
                                should_start,
                                pending_after_start,
                                immediate_delta,
                            ) = {
                                let state = self
                                    .tool_blocks_by_index
                                    .entry(tool_call.index)
                                    .or_insert_with(|| {
                                        let index = self.next_content_index;
                                        self.next_content_index += 1;
                                        ToolBlockState {
                                            anthropic_index: index,
                                            id: String::new(),
                                            name: String::new(),
                                            started: false,
                                            pending_args: String::new(),
                                            consecutive_whitespace: 0,
                                            aborted: false,
                                        }
                                    });

                                // 如果此 tool call 已被中止（无限空白 bug），跳过后续处理
                                if state.aborted {
                                    continue;
                                }

                                if let Some(id) = &tool_call.id {
                                    state.id = id.clone();
                                }
                                if let Some(function) = &tool_call.function {
                                    if let Some(name) = &function.name {
                                        state.name = name.clone();
                                    }
                                }

                                let should_start = !state.started
                                    && !state.id.is_empty()
                                    && !state.name.is_empty();
                                if should_start {
                                    state.started = true;
                                }
                                let pending_after_start =
                                    if should_start && !state.pending_args.is_empty() {
                                        Some(std::mem::take(&mut state.pending_args))
                                    } else {
                                        None
                                    };
                                let args_delta = tool_call
                                    .function
                                    .as_ref()
                                    .and_then(|f| f.arguments.clone());
                                let immediate_delta = if let Some(args) = args_delta {
                                    // 无限空白 bug 检测：跟踪连续空白字符
                                    for ch in args.chars() {
                                        if ch.is_whitespace() {
                                            state.consecutive_whitespace += 1;
                                        } else {
                                            state.consecutive_whitespace = 0;
                                        }
                                    }
                                    if state.consecutive_whitespace >= INFINITE_WHITESPACE_THRESHOLD
                                    {
                                        log::warn!(
                                                                    "[Copilot] 检测到无限空白 bug (tool: {}), 中止此 tool call 流",
                                                                    state.name
                                                                );
                                        state.aborted = true;
                                        None
                                    } else if state.started {
                                        Some(args)
                                    } else {
                                        state.pending_args.push_str(&args);
                                        None
                                    }
                                } else {
                                    None
                                };
                                (
                                    state.anthropic_index,
                                    state.id.clone(),
                                    state.name.clone(),
                                    should_start,
                                    pending_after_start,
                                    immediate_delta,
                                )
                            };

                            if should_start {
                                let event = json!({
                                    "type": "content_block_start",
                                    "index": anthropic_index,
                                    "content_block": {
                                        "type": "tool_use",
                                        "id": id,
                                        "name": name
                                    }
                                });
                                let sse_data = format!(
                                    "event: content_block_start\ndata: {}\n\n",
                                    serde_json::to_string(&event).unwrap_or_default()
                                );
                                out.push(Bytes::from(sse_data));
                                self.open_tool_block_indices.insert(anthropic_index);
                            }

                            if let Some(args) = pending_after_start {
                                let event = json!({
                                    "type": "content_block_delta",
                                    "index": anthropic_index,
                                    "delta": {
                                        "type": "input_json_delta",
                                        "partial_json": args
                                    }
                                });
                                let sse_data = format!(
                                    "event: content_block_delta\ndata: {}\n\n",
                                    serde_json::to_string(&event).unwrap_or_default()
                                );
                                out.push(Bytes::from(sse_data));
                            }

                            if let Some(args) = immediate_delta {
                                let event = json!({
                                    "type": "content_block_delta",
                                    "index": anthropic_index,
                                    "delta": {
                                        "type": "input_json_delta",
                                        "partial_json": args
                                    }
                                });
                                let sse_data = format!(
                                    "event: content_block_delta\ndata: {}\n\n",
                                    serde_json::to_string(&event).unwrap_or_default()
                                );
                                out.push(Bytes::from(sse_data));
                            }
                        }
                    }
                }

                // 处理 finish_reason。
                // 注意：OpenRouter 某些 provider 会发送多个带 finish_reason 的 chunk
                // （第一个 usage 为 null，后续才补全）。此处只做缓存，不立即发送，
                // 等到 [DONE] 或流末尾再统一发出，确保 usage 完整且只发一次。
                // 有的上游每个 chunk 都带 `"finish_reason": ""`（#5087），
                // 空串不是结束信号，当成没有。
                if let Some(finish_reason) = choice
                    .finish_reason
                    .as_deref()
                    .filter(|reason| !reason.is_empty())
                {
                    let stop_reason = map_stop_reason(Some(finish_reason));
                    let usage_json = chunk_usage_json
                        .clone()
                        .or_else(|| self.latest_usage.clone());

                    if self.has_emitted_message_delta {
                        // 更新缓存的 message_delta usage（如果有更完整的 usage）
                        if let (Some((_, ref mut usage)), Some(uj)) =
                            (&mut self.pending_message_delta, usage_json)
                        {
                            *usage = Some(uj);
                        }
                        return false;
                    }
                    self.has_emitted_message_delta = true;

                    // finish_reason 边界：冲刷 inline think 残留
                    // （未闭合的 think 块按思考内容下发），再统一关块。
                    let (thinking, text) = self.inline_think.flush();
                    for (block_type, delta) in [("thinking", thinking), ("text", text)] {
                        if let Some(delta) = &delta {
                            for sse_data in non_tool_block_events(
                                block_type,
                                delta,
                                &mut self.next_content_index,
                                &mut self.current_non_tool_block_type,
                                &mut self.current_non_tool_block_index,
                            ) {
                                out.push(Bytes::from(sse_data));
                            }
                        }
                    }

                    if let Some(index) = self.current_non_tool_block_index.take() {
                        let event = json!({
                            "type": "content_block_stop",
                            "index": index
                        });
                        let sse_data = format!(
                            "event: content_block_stop\ndata: {}\n\n",
                            serde_json::to_string(&event).unwrap_or_default()
                        );
                        out.push(Bytes::from(sse_data));
                    }
                    self.current_non_tool_block_type = None;

                    // Late start for blocks that accumulated args before id/name arrived.
                    let mut late_tool_starts: Vec<(u32, String, String, String)> = Vec::new();
                    for (tool_idx, state) in self.tool_blocks_by_index.iter_mut() {
                        if state.started {
                            continue;
                        }
                        let has_payload = !state.pending_args.is_empty()
                            || !state.id.is_empty()
                            || !state.name.is_empty();
                        if !has_payload {
                            continue;
                        }
                        let fallback_id = if state.id.is_empty() {
                            format!("tool_call_{tool_idx}")
                        } else {
                            state.id.clone()
                        };
                        let fallback_name = if state.name.is_empty() {
                            "unknown_tool".to_string()
                        } else {
                            state.name.clone()
                        };
                        state.started = true;
                        let pending = std::mem::take(&mut state.pending_args);
                        late_tool_starts.push((
                            state.anthropic_index,
                            fallback_id,
                            fallback_name,
                            pending,
                        ));
                    }
                    late_tool_starts.sort_unstable_by_key(|(index, _, _, _)| *index);
                    for (index, id, name, pending) in late_tool_starts {
                        let event = json!({
                            "type": "content_block_start",
                            "index": index,
                            "content_block": {
                                "type": "tool_use",
                                "id": id,
                                "name": name
                            }
                        });
                        let sse_data = format!(
                            "event: content_block_start\ndata: {}\n\n",
                            serde_json::to_string(&event).unwrap_or_default()
                        );
                        out.push(Bytes::from(sse_data));
                        self.open_tool_block_indices.insert(index);
                        if !pending.is_empty() {
                            let delta_event = json!({
                                "type": "content_block_delta",
                                "index": index,
                                "delta": {
                                    "type": "input_json_delta",
                                    "partial_json": pending
                                }
                            });
                            let delta_sse = format!(
                                "event: content_block_delta\ndata: {}\n\n",
                                serde_json::to_string(&delta_event).unwrap_or_default()
                            );
                            out.push(Bytes::from(delta_sse));
                        }
                    }

                    if !self.open_tool_block_indices.is_empty() {
                        let mut tool_indices: Vec<u32> =
                            self.open_tool_block_indices.iter().copied().collect();
                        tool_indices.sort_unstable();
                        for index in tool_indices {
                            let event = json!({
                                "type": "content_block_stop",
                                "index": index
                            });
                            let sse_data = format!(
                                "event: content_block_stop\ndata: {}\n\n",
                                serde_json::to_string(&event).unwrap_or_default()
                            );
                            out.push(Bytes::from(sse_data));
                        }
                        self.open_tool_block_indices.clear();
                    }

                    // 缓存 message_delta，等到 [DONE] 时发送（以便收集完整的 usage）
                    self.pending_message_delta = Some((stop_reason, usage_json));
                }
            }
        }
        false
    }

    /// Flush buffered content and emit delayed success termination events.
    pub(super) fn finish(&mut self, stream_ended_with_error: bool, out: &mut Vec<Bytes>) {
        self.flush_inline_think(out);
        // 流自然结束（含上游截断、无 finish_reason/[DONE]）也冲刷 inline think
        // 残留：已收到的内容必须下发，不得整段留在缓冲区丢弃。
        let (thinking, text) = self.inline_think.flush();
        for (block_type, delta) in [("thinking", thinking), ("text", text)] {
            if let Some(delta) = &delta {
                for sse_data in non_tool_block_events(
                    block_type,
                    delta,
                    &mut self.next_content_index,
                    &mut self.current_non_tool_block_type,
                    &mut self.current_non_tool_block_index,
                ) {
                    out.push(Bytes::from(sse_data));
                }
            }
        }

        // 流自然结束但未收到 [DONE] 时，确保发送缓存的 message_delta 和 message_stop。
        // 若上游已显式报错，则只保留 error 事件，避免把失败伪装成成功完成。
        // 无 finish_reason 的纯截断不发终止事件（既有方向），也不在此补关块。
        if !stream_ended_with_error {
            let emitted_pending_message_delta = if let Some((stop_reason, usage_json)) =
                self.pending_message_delta.take()
            {
                // 发终止事件前补关仍开着的块（finish 处理完后又来迟到增量重开块的场景）。
                for sse_data in open_block_stop_events(
                    &mut self.current_non_tool_block_index,
                    &mut self.current_non_tool_block_type,
                    &mut self.open_tool_block_indices,
                ) {
                    out.push(Bytes::from(sse_data));
                }
                let event = build_message_delta_event(stop_reason, usage_json);
                let sse_data = format!(
                    "event: message_delta\ndata: {}\n\n",
                    serde_json::to_string(&event).unwrap_or_default()
                );
                log::debug!("[Claude/OpenRouter] >>> Anthropic SSE: message_delta (at stream end)");
                out.push(Bytes::from(sse_data));
                true
            } else {
                false
            };

            if emitted_pending_message_delta {
                let event = json!({"type": "message_stop"});
                let sse_data = format!(
                    "event: message_stop\ndata: {}\n\n",
                    serde_json::to_string(&event).unwrap_or_default()
                );
                log::debug!("[Claude/OpenRouter] >>> Anthropic SSE: message_stop (at stream end)");
                out.push(Bytes::from(sse_data));
            }
        }
    }
}
