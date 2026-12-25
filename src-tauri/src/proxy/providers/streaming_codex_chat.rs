//! OpenAI Chat Completions SSE → OpenAI Responses SSE conversion.

use super::codex_responses_sse as sse;
use super::{
    codex_chat_common::{
        chat_content_segments, extract_reasoning_field_text, tool_call_extra_content,
        ChatContentSegment,
    },
    codex_compaction,
    inline_think::InlineThinkSplitter,
    transform_codex_chat::{
        chat_error_to_response_error, chat_reasoning_item_id, chat_response_status,
        chat_usage_to_responses_usage, custom_tool_input_from_chat_arguments,
        is_actionable_response_item, response_id_from_chat_id, response_message_item_id,
        response_tool_call_item_from_chat_name, response_tool_call_item_id_from_chat_name,
        CodexToolContext,
    },
};
use crate::proxy::json_canonical::canonicalize_tool_arguments_str;
use crate::proxy::sse::{strip_sse_field, SseBuffer};
use bytes::Bytes;
use futures::stream::{Stream, StreamExt};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Default)]
struct TextItemState {
    output_index: Option<u32>,
    item_id: String,
    text: String,
    added: bool,
    done: bool,
    /// Chat `tool_calls` indexes that first appeared while this text item was open.
    tools_started_after_text: BTreeSet<usize>,
}

#[derive(Debug, Default)]
struct ReasoningItemState {
    output_index: Option<u32>,
    item_id: String,
    text: String,
    added: bool,
    done: bool,
}

#[derive(Debug, Default)]
struct ToolCallState {
    output_index: Option<u32>,
    item_id: String,
    call_id: String,
    name: String,
    arguments: String,
    reasoning_content: String,
    /// 上游 tool call 的 `extra_content`（Gemini thought signature），完成时原样挂回。
    extra_content: Option<Value>,
    added: bool,
    done: bool,
}

#[derive(Debug)]
struct ChatToResponsesState {
    response_started: bool,
    completed: bool,
    response_id: String,
    model: String,
    created_at: u64,
    next_output_index: u32,
    text: TextItemState,
    reasoning: ReasoningItemState,
    inline_think: InlineThinkSplitter,
    tools: BTreeMap<usize, ToolCallState>,
    next_tool_index_to_add: usize,
    output_items: Vec<(u32, Value)>,
    latest_usage: Option<Value>,
    service_tier: Option<String>,
    finish_reason: Option<String>,
    tool_context: CodexToolContext,
    /// 本回合因缺少合法函数名而被丢弃的工具调用数（见 `finalize_tools`）。
    dropped_tool_calls: usize,
}

impl Default for ChatToResponsesState {
    fn default() -> Self {
        Self {
            response_started: false,
            completed: false,
            response_id: "resp_ccswitch".to_string(),
            model: String::new(),
            created_at: 0,
            next_output_index: 0,
            text: TextItemState::default(),
            reasoning: ReasoningItemState::default(),
            inline_think: InlineThinkSplitter::default(),
            tools: BTreeMap::new(),
            next_tool_index_to_add: 0,
            output_items: Vec::new(),
            latest_usage: None,
            service_tier: None,
            finish_reason: None,
            tool_context: CodexToolContext::default(),
            dropped_tool_calls: 0,
        }
    }
}

impl ChatToResponsesState {
    fn with_tool_context(tool_context: CodexToolContext) -> Self {
        Self {
            tool_context,
            ..Self::default()
        }
    }

    fn handle_chat_chunk(&mut self, chunk: &Value) -> Vec<Bytes> {
        let mut events = Vec::new();

        if let Some(id) = chunk.get("id").and_then(|v| v.as_str()) {
            self.response_id = response_id_from_chat_id(Some(id));
        }
        if let Some(model) = chunk.get("model").and_then(|v| v.as_str()) {
            if !model.is_empty() {
                self.model = model.to_string();
            }
        }
        if let Some(created) = chunk.get("created").and_then(|v| v.as_u64()) {
            self.created_at = created;
        }

        events.extend(self.ensure_response_started());

        if let Some(tier) = chunk
            .get("service_tier")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
        {
            self.service_tier = Some(tier.to_owned());
        }
        if let Some(usage) = chunk.get("usage").filter(|v| !v.is_null()) {
            self.latest_usage = Some(chat_usage_to_responses_usage(Some(usage)));
        }

        let Some(choice) = chunk
            .get("choices")
            .and_then(|v| v.as_array())
            .and_then(|choices| choices.first())
        else {
            return events;
        };

        if let Some(delta) = choice.get("delta") {
            if let Some(reasoning) = chat_delta_reasoning_text(delta) {
                events.extend(self.push_reasoning_delta(&reasoning));
                self.append_reasoning_to_active_tools(&reasoning);
            }

            // content 可能是分段数组（Mistral 的 thinking / text 段，#9902），按顺序处理。
            for segment in delta
                .get("content")
                .map(chat_content_segments)
                .unwrap_or_default()
            {
                match segment {
                    ChatContentSegment::Thinking(thinking) => {
                        events.extend(self.push_reasoning_delta(&thinking));
                        self.append_reasoning_to_active_tools(&thinking);
                    }
                    ChatContentSegment::Text(content) => {
                        events.extend(self.push_content_delta(&content));
                    }
                }
            }

            if let Some(tool_calls) = delta.get("tool_calls").and_then(|v| v.as_array()) {
                events.extend(self.flush_inline_think_at_boundary());
                if !tool_calls.is_empty() && self.text.added && !self.text.done {
                    for tool_call in tool_calls {
                        let chat_index = self.resolve_tool_key(tool_call);
                        if !self.tools.contains_key(&chat_index) {
                            self.text.tools_started_after_text.insert(chat_index);
                        }
                    }
                }
                let reasoning_for_tool_call = self.current_reasoning_text();
                events.extend(self.finalize_reasoning());
                for tool_call in tool_calls {
                    events.extend(
                        self.push_tool_call_delta(tool_call, reasoning_for_tool_call.as_deref()),
                    );
                }
            }
        }

        if let Some(finish_reason) = choice.get("finish_reason").and_then(|v| v.as_str()) {
            self.finish_reason = Some(finish_reason.to_string());
        }

        events
    }

    fn push_content_delta(&mut self, delta: &str) -> Vec<Bytes> {
        let parts = self.inline_think.push(delta);
        self.emit_inline_think_parts(parts)
    }

    fn flush_inline_think_at_boundary(&mut self) -> Vec<Bytes> {
        let parts = self.inline_think.flush();
        self.emit_inline_think_parts(parts)
    }

    /// 思考片段逐个追加到同一个 reasoning item；只有正文开始时才收尾，
    /// 否则第二个片段到达时 item 已经 done。
    fn emit_inline_think_parts(
        &mut self,
        (thinking, text): (Option<String>, Option<String>),
    ) -> Vec<Bytes> {
        let mut events = Vec::new();
        if let Some(thinking) = thinking {
            events.extend(self.push_reasoning_delta(&thinking));
        }
        if let Some(text) = text {
            events.extend(self.finalize_reasoning());
            events.extend(self.push_text_delta(&text));
        }
        events
    }

    fn ensure_response_started(&mut self) -> Vec<Bytes> {
        if self.response_started {
            return Vec::new();
        }

        self.response_started = true;
        let response = self.base_response("in_progress", Vec::new());

        vec![
            sse::response_created(&response),
            sse::response_in_progress(&response),
        ]
    }

    fn push_reasoning_delta(&mut self, delta: &str) -> Vec<Bytes> {
        let mut events = Vec::new();

        if !self.reasoning.added {
            let output_index = self.next_output_index();
            let item_id = chat_reasoning_item_id(&self.response_id, output_index);
            self.reasoning.output_index = Some(output_index);
            self.reasoning.item_id = item_id.clone();
            self.reasoning.added = true;

            events.push(sse::reasoning_item_added(output_index, &item_id));
            events.push(sse::reasoning_summary_part_added(output_index, &item_id));
        }

        self.reasoning.text.push_str(delta);
        let output_index = self.reasoning.output_index.unwrap_or(0);
        events.push(sse::reasoning_summary_text_delta(
            output_index,
            &self.reasoning.item_id,
            delta,
        ));

        events
    }

    fn push_text_delta(&mut self, delta: &str) -> Vec<Bytes> {
        let mut events = Vec::new();

        if !self.text.added {
            let output_index = self.next_output_index();
            let item_id = response_message_item_id(&self.response_id);
            self.text.output_index = Some(output_index);
            self.text.item_id = item_id.clone();
            self.text.added = true;

            events.push(sse::message_item_added(output_index, &item_id));
            events.push(sse::message_content_part_added(output_index, &item_id));
        }

        self.text.text.push_str(delta);
        let output_index = self.text.output_index.unwrap_or(0);
        events.push(sse::output_text_delta(
            output_index,
            &self.text.item_id,
            delta,
        ));

        events
    }

    fn current_reasoning_text(&self) -> Option<String> {
        (!self.reasoning.text.trim().is_empty()).then(|| self.reasoning.text.trim().to_string())
    }

    /// 上游未下发 `index` 时的 key 解析。
    ///
    /// `index` 在 OpenAI Chat Completions 协议里是必填字段，但部分第三方网关会省略。
    /// 缺了它就无法从帧结构上区分「同一调用的 arguments 续帧」和「一个新调用」，
    /// 所以这里只在**能确证是新调用**时才分配新 key：delta 带非空 `id`，且该 id 与
    /// 所有已知调用都不同。其余情况一律归入最后一个已知 key（空 map 时为 0），保持
    /// 既有行为——宁可两个并行调用坍缩成一个，也不能把一个调用的续帧炸成多个 item。
    fn resolve_tool_key(&self, tool_call: &Value) -> usize {
        match tool_call.get("index").and_then(Value::as_u64) {
            Some(index) => index as usize,
            None => self.resolve_tool_key_without_index(tool_call),
        }
    }

    fn resolve_tool_key_without_index(&self, tool_call: &Value) -> usize {
        let last_key = self.tools.keys().next_back().copied();

        let Some(id) = tool_call
            .get("id")
            .and_then(|v| v.as_str())
            .filter(|id| !id.is_empty())
        else {
            return last_key.unwrap_or(0);
        };

        if let Some((key, _)) = self.tools.iter().find(|(_, state)| state.call_id == id) {
            return *key;
        }

        // 上游可以先发一个显式 `index: usize::MAX` 再发无 index 的新 id。这段代码
        // 存在的理由就是应付畸形上游，所以不能用裸 `+1`（debug 下 panic、release 下
        // 回绕到 0 覆盖已有调用）。溢出时退回并入最后一个已知调用，与本函数
        // "宁可坍缩也不炸开" 的取向一致。
        match last_key {
            Some(key) => key.checked_add(1).unwrap_or(key),
            None => 0,
        }
    }

    fn push_tool_call_delta(&mut self, tool_call: &Value, reasoning: Option<&str>) -> Vec<Bytes> {
        let chat_index = self.resolve_tool_key(tool_call);
        let id_delta = tool_call
            .get("id")
            .and_then(|v| v.as_str())
            .map(str::to_string);
        let function = tool_call.get("function").unwrap_or(&Value::Null);
        let name_delta = function
            .get("name")
            .and_then(|v| v.as_str())
            .map(str::to_string);
        let args_delta = function
            .get("arguments")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();

        let mut output_index = None;
        let mut item_id = String::new();
        let current_name: String;

        {
            let state = self.tools.entry(chat_index).or_default();
            if let Some(ref id) = id_delta {
                if !id.is_empty() {
                    state.call_id.clone_from(id);
                }
            }
            if let Some(ref name) = name_delta {
                if !name.is_empty() {
                    state.name.clone_from(name);
                }
            }
            if !args_delta.is_empty() {
                state.arguments.push_str(&args_delta);
            }
            if let Some(extra) = tool_call_extra_content(tool_call) {
                state.extra_content = Some(extra.clone());
            }
            if state.reasoning_content.is_empty() {
                if let Some(reasoning) = reasoning.map(str::trim).filter(|value| !value.is_empty())
                {
                    state.reasoning_content = reasoning.to_string();
                }
            }

            if state.added {
                output_index = state.output_index;
                item_id = state.item_id.clone();
            }
            current_name = state.name.clone();
        }

        let is_custom_tool = self.tool_context.is_custom_tool_chat_name(&current_name);
        let mut events = Vec::new();

        if !args_delta.is_empty() && !is_custom_tool {
            if let Some(output_index) = output_index {
                events.push(sse::function_call_arguments_delta(
                    output_index,
                    &item_id,
                    &args_delta,
                ));
            }
        }

        events.extend(self.flush_ready_tool_calls());

        events
    }

    fn flush_ready_tool_calls(&mut self) -> Vec<Bytes> {
        // Release consecutive Chat indexes so late identity fragments cannot reorder calls.
        let mut events = Vec::new();
        loop {
            let key = self.next_tool_index_to_add;
            let Some(state) = self.tools.get(&key) else {
                break;
            };
            if state.added || state.done {
                self.next_tool_index_to_add += 1;
                continue;
            }
            if state.call_id.is_empty() || state.name.is_empty() {
                break;
            }

            let assigned = self.next_output_index();
            let Some(state) = self.tools.get_mut(&key) else {
                continue;
            };
            state.added = true;
            state.output_index = Some(assigned);
            state.item_id = response_tool_call_item_id_from_chat_name(
                &state.call_id,
                &state.name,
                &self.tool_context,
            );

            let item = response_tool_call_item_from_chat_name(
                &state.item_id,
                "in_progress",
                &state.call_id,
                &state.name,
                "",
                Some(&state.reasoning_content),
                &self.tool_context,
            );

            events.push(sse::output_item_added(assigned, &item));

            if !state.arguments.is_empty()
                && !self.tool_context.is_custom_tool_chat_name(&state.name)
            {
                events.push(sse::function_call_arguments_delta(
                    assigned,
                    &state.item_id,
                    &state.arguments,
                ));
            }
            self.next_tool_index_to_add += 1;
        }

        events
    }

    fn append_reasoning_to_active_tools(&mut self, delta: &str) {
        if delta.trim().is_empty() {
            return;
        }

        for state in self.tools.values_mut().filter(|state| !state.done) {
            if state.reasoning_content.is_empty() {
                state.reasoning_content = delta.trim_start().to_string();
            } else {
                state.reasoning_content.push_str(delta);
            }
        }
    }

    fn has_substantive_output(&self) -> bool {
        !self.text.text.trim().is_empty()
            || self.inline_think.has_pending_content()
            || self.has_actionable_output()
            || self
                .tools
                .values()
                .any(|state| !state.name.trim().is_empty())
    }

    /// Whether finalized output contains at least one user-visible assistant
    /// message or usable tool call (as opposed to reasoning-only output).
    fn has_actionable_output(&self) -> bool {
        self.output_items
            .iter()
            .any(|(_, item)| is_actionable_response_item(item))
    }

    /// 本回合最终产出里是否至少有一个可被 Codex 识别的工具调用 item。
    fn has_emitted_tool_call(&self) -> bool {
        self.output_items.iter().any(|(_, item)| {
            matches!(
                item.get("type").and_then(|v| v.as_str()),
                Some("function_call" | "custom_tool_call" | "tool_search_call")
            )
        })
    }

    fn finalize(&mut self) -> Vec<Bytes> {
        if self.completed {
            return Vec::new();
        }

        let mut events = self.ensure_response_started();
        events.extend(self.flush_inline_think_at_boundary());
        events.extend(self.finalize_reasoning());
        events.extend(self.finalize_text());
        events.extend(self.finalize_tools());

        if self.tool_context.is_compaction_request() {
            return self.finish_compaction(events);
        }

        let (status, incomplete_reason) = chat_response_status(self.finish_reason.as_deref());

        // 丢弃过工具调用、且最终一个工具调用都没剩下时，Codex 会收到一个
        // "status=completed 但 output 里没有任何工具调用" 的回合，agent loop 必然
        // 静默收尾——这正是 #4341「答一句就停、零报错」的形态。此时如实报错，
        // 而不是谎报成功。只要还剩下任何一个合法工具调用，Codex 本来就会继续，
        // 判据不成立，行为保持不变。
        //
        // 🔴 只对本应 `completed` 的回合生效：`finish_reason=length`（含流提前断开后
        // 合成的 length）有自己正当的终止解释，工具调用没拿到 name 是截断的后果而非
        // 上游发了畸形数据——报成 tool_call_dropped 会给出错误的归因，而本修复的全部
        // 意义就在于诊断信息的准确性。
        if status == "completed" && self.dropped_tool_calls > 0 && !self.has_emitted_tool_call() {
            let dropped = self.dropped_tool_calls;
            let message = format!(
                "Upstream returned {dropped} tool call(s) without a function name, \
                 leaving no usable tool call in this turn"
            );
            events.push(self.failed_event(message, Some("upstream_tool_call_dropped".to_string())));
            return events;
        }

        let has_actionable_output = self.has_actionable_output();
        let output = self.completed_output_items();
        if status == "completed" && self.reasoning.added && !has_actionable_output {
            events.push(
                self.failed_event(
                    "Upstream returned reasoning without any assistant message or tool call"
                        .to_string(),
                    Some("upstream_reasoning_only_turn".to_string()),
                ),
            );
            return events;
        }

        let mut response = self.base_response(status, output);
        if let Some(reason) = incomplete_reason {
            response["incomplete_details"] = json!({ "reason": reason });
            if reason == "content_filter" || !has_actionable_output {
                events.push(sse::response_incomplete(&response));
                self.completed = true;
                return events;
            }
        }

        events.push(sse::response_completed(&response));
        self.completed = true;
        events
    }

    /// Codex 远程压缩回合：在 completed 之前交回唯一一个 compaction 条目（见
    /// `codex_compaction`）。截断、内容过滤等非正常结束或没有摘要正文时报可重试的错误，
    /// 不能让 Codex 装上半截或空的摘要。
    fn finish_compaction(&mut self, mut events: Vec<Bytes>) -> Vec<Bytes> {
        if let Some(reason) =
            codex_compaction::compaction_incomplete_reason(self.finish_reason.as_deref())
        {
            let mut response = self.base_response("incomplete", self.completed_output_items());
            response["incomplete_details"] = json!({ "reason": reason });
            events.push(sse::response_incomplete(&response));
            self.completed = true;
            return events;
        }
        let summary = codex_compaction::summary_from_output_items(&self.completed_output_items());
        if summary.is_empty() {
            events.push(self.failed_event(
                "Upstream returned no summary text for the compaction turn".to_string(),
                Some("compaction_summary_empty".to_string()),
            ));
            return events;
        }
        let item = codex_compaction::compaction_output_item(&summary);
        let output_index = self.next_output_index();
        events.push(sse::output_item_done(output_index, &item));
        self.output_items.push((output_index, item));
        let response = self.base_response("completed", self.completed_output_items());
        events.push(sse::response_completed(&response));
        self.completed = true;
        events
    }

    fn finalize_reasoning(&mut self) -> Vec<Bytes> {
        if !self.reasoning.added || self.reasoning.done {
            return Vec::new();
        }

        let output_index = self.reasoning.output_index.unwrap_or(0);
        let item_id = self.reasoning.item_id.clone();
        let text = self.reasoning.text.clone();
        let (events, item) = sse::reasoning_close(output_index, &item_id, &text);
        self.output_items.push((output_index, item));
        self.reasoning.done = true;
        events
    }

    fn text_item_phase(&self) -> Option<&'static str> {
        let named_tool_after_text = self.text.tools_started_after_text.iter().any(|index| {
            self.tools
                .get(index)
                .is_some_and(|tool| !tool.name.trim().is_empty())
        });
        if named_tool_after_text {
            Some("commentary")
        } else if self.finish_reason.as_deref() == Some("stop") {
            Some("final_answer")
        } else {
            None
        }
    }

    fn finalize_text(&mut self) -> Vec<Bytes> {
        if !self.text.added || self.text.done {
            return Vec::new();
        }

        let output_index = self.text.output_index.unwrap_or(0);
        let item_id = self.text.item_id.clone();
        let text = self.text.text.clone();
        let (events, item) =
            sse::message_close_with_phase(output_index, &item_id, &text, self.text_item_phase());
        self.output_items.push((output_index, item));
        self.text.done = true;
        events
    }

    fn finalize_tools(&mut self) -> Vec<Bytes> {
        let mut events = Vec::new();
        let keys: Vec<usize> = self.tools.keys().copied().collect();

        for key in keys {
            let mut add_event: Option<Bytes> = None;
            if self.tools.get(&key).map(|state| state.done).unwrap_or(true) {
                continue;
            }

            // Skip tool calls with missing names (defensive: some models generate
            // tool call deltas without providing a valid function name)
            // 纯空白名同样对应不到任何已发布工具，必须与空名同等对待——否则它会
            // 伪装成"本回合还有工具调用"，绕过下面 finalize 里的失败判据。
            let has_bad_name = self
                .tools
                .get(&key)
                .map(|state| state.name.trim().is_empty())
                .unwrap_or(true);
            if has_bad_name {
                let (call_id_empty, args_bytes) = self
                    .tools
                    .get(&key)
                    .map(|state| (state.call_id.is_empty(), state.arguments.len()))
                    .unwrap_or((true, 0));
                if let Some(state) = self.tools.get_mut(&key) {
                    state.done = true;
                }
                self.dropped_tool_calls += 1;
                // 只记结构信息：arguments 内容可能包含用户代码，且前端日志出口是
                // allowlist 脱敏，新字段不进白名单就不会被处理，因此只输出字节数。
                log::warn!(
                    "[Codex] dropped streaming tool call: model={} chat_index={} \
                     call_id_empty={} args_bytes={} finish_reason={} tools_total={}",
                    self.model,
                    key,
                    call_id_empty,
                    args_bytes,
                    self.finish_reason.as_deref().unwrap_or("<none>"),
                    self.tools.len()
                );
                continue;
            }

            if self
                .tools
                .get(&key)
                .map(|state| !state.added && !state.done)
                .unwrap_or(false)
            {
                let assigned = self.next_output_index();
                let Some(state) = self.tools.get_mut(&key) else {
                    continue;
                };
                state.added = true;
                if state.call_id.is_empty() {
                    state.call_id = format!("call_{key}");
                }
                state.output_index = Some(assigned);
                state.item_id = response_tool_call_item_id_from_chat_name(
                    &state.call_id,
                    &state.name,
                    &self.tool_context,
                );
                let item = response_tool_call_item_from_chat_name(
                    &state.item_id,
                    "in_progress",
                    &state.call_id,
                    &state.name,
                    "",
                    Some(&state.reasoning_content),
                    &self.tool_context,
                );
                add_event = Some(sse::output_item_added(assigned, &item));
            }

            if let Some(event) = add_event {
                events.push(event);
            }

            let Some(state) = self.tools.get_mut(&key) else {
                continue;
            };
            let output_index = state.output_index.unwrap_or(0);
            let arguments = canonicalize_tool_arguments_str(&state.arguments);
            let is_custom_tool = self.tool_context.is_custom_tool_chat_name(&state.name);
            let mut item = response_tool_call_item_from_chat_name(
                &state.item_id,
                "completed",
                &state.call_id,
                &state.name,
                &arguments,
                Some(&state.reasoning_content),
                &self.tool_context,
            );
            if let (Some(extra), Some(obj)) = (&state.extra_content, item.as_object_mut()) {
                obj.insert("extra_content".to_string(), extra.clone());
            }
            state.done = true;
            self.output_items.push((output_index, item.clone()));

            if is_custom_tool {
                let input = custom_tool_input_from_chat_arguments(&arguments);
                if !input.is_empty() {
                    events.push(sse::custom_tool_call_input_delta(
                        output_index,
                        &state.item_id,
                        &input,
                    ));
                }
                events.push(sse::custom_tool_call_input_done(
                    output_index,
                    &state.item_id,
                    &input,
                ));
            } else {
                events.push(sse::function_call_arguments_done(
                    output_index,
                    &state.item_id,
                    &arguments,
                ));
            }
            events.push(sse::output_item_done(output_index, &item));
        }

        events
    }

    fn completed_output_items(&self) -> Vec<Value> {
        let mut output_items = self.output_items.clone();
        output_items.sort_by_key(|(output_index, _)| *output_index);
        output_items
            .into_iter()
            .map(|(_, item)| item)
            .collect::<Vec<_>>()
    }

    fn base_response(&self, status: &str, output: Vec<Value>) -> Value {
        let mut response = json!({
            "id": self.response_id,
            "object": "response",
            "created_at": self.created_at,
            "status": status,
            "model": self.model,
            "output": output,
            "usage": self
                .latest_usage
                .clone()
                .unwrap_or_else(|| chat_usage_to_responses_usage(None))
        });
        if let Some(tier) = &self.service_tier {
            response["service_tier"] = json!(tier);
        }
        response
    }

    fn next_output_index(&mut self) -> u32 {
        let index = self.next_output_index;
        self.next_output_index += 1;
        index
    }

    fn failed_event(&mut self, message: String, error_type: Option<String>) -> Bytes {
        let mut error = json!({ "message": message });
        if let Some(error_type) = error_type.filter(|value| !value.is_empty()) {
            error["type"] = json!(error_type);
        }
        self.failed_event_with_error(error)
    }

    fn failed_event_with_error(&mut self, mut error: Value) -> Bytes {
        // Codex expects Option<String>; other JSON types would hide the upstream message.
        if let Some(code) = error
            .get_mut("code")
            .filter(|code| !code.is_string() && !code.is_null())
        {
            *code = json!(code.to_string());
        }
        // Grok Build 的 Responses 错误解析器要求 code 是字符串：缺失报
        // "missing field `code`"，null 报 "invalid type: null"。上游自带 code 时
        // 原样保留，否则按 type 补一个。
        let has_code = error
            .get("code")
            .and_then(Value::as_str)
            .is_some_and(|code| !code.is_empty());
        if !has_code {
            if let Some(object) = error.as_object_mut() {
                let code = sse::error_code_for(
                    object
                        .get("type")
                        .and_then(Value::as_str)
                        .filter(|value| !value.is_empty()),
                    None,
                );
                object.insert("code".to_string(), json!(code));
            }
        }

        self.completed = true;

        let mut response = self.base_response("failed", self.completed_output_items());
        response["error"] = error;

        sse::response_failed(&response)
    }
}

fn chat_delta_reasoning_text(delta: &Value) -> Option<String> {
    extract_reasoning_field_text(delta)
}

/// Create a stream that converts Chat Completions SSE chunks into Responses SSE
/// events while restoring Codex tool namespace/custom/tool_search metadata.
pub fn create_responses_sse_stream_from_chat_with_context<E: std::error::Error + Send + 'static>(
    stream: impl Stream<Item = Result<Bytes, E>> + Send + 'static,
    tool_context: CodexToolContext,
) -> impl Stream<Item = Result<Bytes, std::io::Error>> + Send {
    async_stream::stream! {
        let mut sse = SseBuffer::new();
        let mut state = ChatToResponsesState::with_tool_context(tool_context);
        let mut stream_failed = false;

        // Some relays omit the blank line after the last complete JSON event.
        // Flush it through the normal parser only on EOF, never after an I/O error.
        let stream = stream.chain(futures::stream::once(async { Ok(Bytes::from_static(b"\n\n")) }));
        tokio::pin!(stream);

        while let Some(chunk) = stream.next().await {
            match chunk {
                Ok(bytes) => {
                    if let Err(error) = sse.try_push_bytes(&bytes) {
                        yield Ok(state.failed_event(error.to_string(), Some("stream_error".to_string())));
                        return;
                    }

                    while let Some(block) = sse.next_block() {
                        if block.trim().is_empty() {
                            continue;
                        }

                        let mut event_name: Option<String> = None;
                        let mut data_parts: Vec<String> = Vec::new();
                        for line in block.lines() {
                            if let Some(event) = strip_sse_field(line, "event") {
                                event_name = Some(event.trim().to_string());
                            }
                            if let Some(data) = strip_sse_field(line, "data") {
                                data_parts.push(data.to_string());
                            }
                        }

                        if data_parts.is_empty() {
                            continue;
                        }

                        let data = data_parts.join("\n");
                        if data.trim() == "[DONE]" {
                            for event in state.finalize() {
                                yield Ok(event);
                            }
                            // [DONE] is terminal, including failed/incomplete finalization.
                            return;
                        }

                        let chunk: Value = match serde_json::from_str(&data) {
                            Ok(value) => value,
                            Err(_) => continue,
                        };

                        // one-api 系网关每个 chunk 都带 "error": null，不算上游报错
                        if event_name.as_deref() == Some("error")
                            || chunk.get("error").is_some_and(|error| !error.is_null())
                        {
                            let normalized = chat_error_to_response_error(Some(&chunk));
                            yield Ok(state.failed_event_with_error(normalized["error"].clone()));
                            stream_failed = true;
                            break;
                        }

                        for event in state.handle_chat_chunk(&chunk) {
                            yield Ok(event);
                        }
                    }

                    if stream_failed {
                        break;
                    }
                }
                Err(e) => {
                    yield Ok(state.failed_event(
                        format!("Stream error: {e}"),
                        Some("stream_error".to_string()),
                    ));
                    stream_failed = true;
                    break;
                }
            }
        }

        if !stream_failed {
            if state.completed || state.finish_reason.is_some() {
                for event in state.finalize() {
                    yield Ok(event);
                }
            } else if state.has_substantive_output() {
                state.finish_reason = Some("length".to_string());
                for event in state.finalize() {
                    yield Ok(event);
                }
            } else {
                yield Ok(state.failed_event(
                    "Upstream Chat Completions stream ended before sending finish_reason".to_string(),
                    Some("stream_truncated".to_string()),
                ));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures::{stream, StreamExt};

    async fn collect(chunks: Vec<&str>) -> String {
        collect_with_context(chunks, CodexToolContext::default()).await
    }

    async fn collect_with_context(chunks: Vec<&str>, tool_context: CodexToolContext) -> String {
        let chunks: Vec<Result<Bytes, std::io::Error>> = chunks
            .into_iter()
            .map(|chunk| Ok(Bytes::copy_from_slice(chunk.as_bytes())))
            .collect();
        let upstream = stream::iter(chunks);
        let converted = create_responses_sse_stream_from_chat_with_context(upstream, tool_context);
        // 与 handlers 的 Chat 出口一致：转换器之上再套序号盖章，测试路径贴近生产。
        let converted = sse::stamp_sequence_numbers(converted);
        let bytes: Vec<Bytes> = converted.map(|item| item.unwrap()).collect().await;
        String::from_utf8(bytes.concat()).unwrap()
    }

    fn parse_sse_events(output: &str) -> Vec<Value> {
        output
            .split("\n\n")
            .filter_map(|block| {
                let data = block.lines().find_map(|line| line.strip_prefix("data: "))?;
                serde_json::from_str(data).ok()
            })
            .collect()
    }

    #[tokio::test]
    async fn relay_usage_keeps_chat_final_delta_and_cache_at_clean_eof() {
        let last = r#"data: {"choices":[{"delta":{"content":"!"},"finish_reason":"stop"}],"usage":{"prompt_tokens":8652,"completion_tokens":3,"prompt_tokens_details":{"cached_tokens":8558}}}"#;
        for suffix in ["", "\n", "\r\n", "\n\n"] {
            let output = collect(vec![
                "data: {\"choices\":[{\"delta\":{\"content\":\"OK\"}}]}\n\n",
                &last[..13],
                &format!("{}{suffix}", &last[13..]),
            ])
            .await;
            let events = parse_sse_events(&output);
            let terminal = events.last().unwrap();
            assert_eq!(terminal["type"], "response.completed");
            assert_eq!(
                terminal["response"]["output"][0]["content"][0]["text"],
                "OK!"
            );
            assert_eq!(
                terminal["response"]["usage"]["input_tokens_details"]["cached_tokens"],
                8558
            );
        }
    }

    #[tokio::test]
    async fn relay_usage_does_not_swallow_a_final_chat_error_or_complete_bad_json() {
        let first = "data: {\"choices\":[{\"delta\":{\"content\":\"partial\"}}]}\n\n";
        let output = collect(vec![first, r#"data: {"error":{"message":"overloaded"}}"#]).await;
        assert!(output.contains("response.failed"));
        assert!(output.contains("overloaded"));
        let broken = collect(vec![first, r#"data: {"choices":[{"finish_reason":"stop"#]).await;
        // The existing Chat bridge delivers usable partial text via a
        // completed event with an incomplete response status.
        let events = parse_sse_events(&broken);
        let response = &events.last().unwrap()["response"];
        assert_eq!(response["status"], "incomplete");
        assert_eq!(response["output"][0]["content"][0]["text"], "partial");
    }

    #[tokio::test]
    async fn null_error_field_is_not_an_upstream_error() {
        let output = collect(vec![
            "data: {\"id\":\"c1\",\"created\":1,\"model\":\"m\",\"error\":null,\"choices\":[{\"delta\":{\"content\":\"Hi\"}}]}\n\n",
            "data: {\"id\":\"c1\",\"created\":1,\"model\":\"m\",\"error\":null,\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n",
            "data: [DONE]\n\n",
        ])
        .await;

        assert!(!output.contains("response.failed"), "{output}");
        assert!(output.contains("event: response.completed"), "{output}");
        assert!(output.contains("\"delta\":\"Hi\""), "{output}");
    }

    #[tokio::test]
    async fn error_object_without_a_message_still_fails_the_stream() {
        let output = collect(vec![
            "data: {\"id\":\"c1\",\"created\":1,\"model\":\"m\",\"choices\":[{\"delta\":{\"content\":\"Hi\"}}]}\n\n",
            "data: {\"error\":{\"code\":\"overloaded\"}}\n\n",
        ])
        .await;

        assert!(output.contains("event: response.failed"), "{output}");
        assert!(!output.contains("response.completed"), "{output}");
    }

    #[tokio::test]
    async fn converts_text_chat_sse_to_responses_sse() {
        let output = collect(vec![
            "data: {\"service_tier\":\"priority\",\"id\":\"chatcmpl_1\",\"created\":123,\"model\":\"gpt-5.4\",\"choices\":[{\"delta\":{\"content\":\"Hel\"}}]}\n\n",
            "data: {\"id\":\"chatcmpl_1\",\"created\":123,\"model\":\"gpt-5.4\",\"choices\":[{\"delta\":{\"content\":\"lo\"},\"finish_reason\":\"stop\"}],\"usage\":{\"prompt_tokens\":4,\"completion_tokens\":2,\"total_tokens\":6,\"prompt_tokens_details\":{\"cached_tokens\":0},\"cache_read_input_tokens\":2}}\n\n",
            "data: [DONE]\n\n",
        ])
        .await;
        let events = parse_sse_events(&output);
        let completed = events
            .iter()
            .find(|event| event["type"] == "response.completed")
            .unwrap();

        assert_eq!(completed["response"]["service_tier"], "priority");
        assert!(output.contains("event: response.created"));
        assert!(output.contains("event: response.output_text.delta"));
        assert!(output.contains("\"text\":\"Hello\""));
        assert!(output.contains("event: response.completed"));
        assert!(output.contains("\"input_tokens\":4"));
        assert_eq!(
            completed["response"]["usage"]["input_tokens_details"]["cached_tokens"],
            2
        );
        assert_eq!(completed["response"]["usage"]["cache_read_input_tokens"], 2);
    }

    #[tokio::test]
    async fn streamed_message_item_id_uses_msg_prefix() {
        // Regression test for #9054 (streaming path): the message item ID
        // must begin with `msg_`, not `resp_..._msg`.
        let output = collect(vec![
            "data: {\"id\":\"chatcmpl_1\",\"created\":123,\"model\":\"gpt-5.4\",\"choices\":[{\"delta\":{\"content\":\"Hi\"},\"finish_reason\":\"stop\"}]}\n\n",
            "data: [DONE]\n\n",
        ])
        .await;
        let events = parse_sse_events(&output);
        let done = events
            .iter()
            .find(|event| {
                event["type"] == "response.output_item.done" && event["item"]["type"] == "message"
            })
            .unwrap();
        assert_eq!(done["item"]["id"], "msg_chatcmpl_1");
    }

    #[tokio::test]
    async fn converts_mistral_chunked_content_to_reasoning_and_text() {
        // #9902：Mistral 开思考后 delta.content 在分段数组和字符串之间切换，
        // 修复前只按字符串读，数组段全部丢失，流式回复为空。
        let output = collect(vec![
            "data: {\"id\":\"c1\",\"created\":1,\"model\":\"mistral-large-4\",\"choices\":[{\"delta\":{\"role\":\"assistant\",\"content\":\"\"}}]}\n\n",
            "data: {\"id\":\"c1\",\"created\":1,\"model\":\"mistral-large-4\",\"choices\":[{\"delta\":{\"content\":[{\"type\":\"thinking\",\"thinking\":[{\"type\":\"text\",\"text\":\"We \"}]}]}}]}\n\n",
            "data: {\"id\":\"c1\",\"created\":1,\"model\":\"mistral-large-4\",\"choices\":[{\"delta\":{\"content\":[{\"type\":\"thinking\",\"thinking\":[{\"type\":\"text\",\"text\":\"add\"}],\"closed\":true},{\"type\":\"text\",\"text\":\"39\"}]}}]}\n\n",
            "data: {\"id\":\"c1\",\"created\":1,\"model\":\"mistral-large-4\",\"choices\":[{\"delta\":{\"content\":\"1\"},\"finish_reason\":\"stop\"}]}\n\n",
            "data: [DONE]\n\n",
        ])
        .await;
        let events = parse_sse_events(&output);
        let completed = events
            .iter()
            .find(|event| event["type"] == "response.completed")
            .unwrap();
        let items = completed["response"]["output"].as_array().unwrap();

        assert_eq!(items.len(), 2);
        assert_eq!(items[0]["type"], "reasoning");
        assert_eq!(items[0]["summary"][0]["text"], "We add");
        assert_eq!(items[1]["type"], "message");
        assert_eq!(items[1]["content"][0]["text"], "391");
    }

    #[tokio::test]
    async fn converts_reasoning_content_chat_sse_to_responses_reasoning_events() {
        let output = collect(vec![
            "data: {\"id\":\"chatcmpl_reason\",\"created\":123,\"model\":\"deepseek-reasoner\",\"choices\":[{\"delta\":{\"reasoning_content\":\"Need context. \"}}]}\n\n",
            "data: {\"id\":\"chatcmpl_reason\",\"created\":123,\"model\":\"deepseek-reasoner\",\"choices\":[{\"delta\":{\"reasoning\":\"Now answer. \"}}]}\n\n",
            "data: {\"id\":\"chatcmpl_reason\",\"created\":123,\"model\":\"deepseek-reasoner\",\"choices\":[{\"delta\":{\"content\":\"Done\"},\"finish_reason\":\"stop\"}],\"usage\":{\"prompt_tokens\":4,\"completion_tokens\":6,\"total_tokens\":10,\"completion_tokens_details\":{\"reasoning_tokens\":3}}}\n\n",
            "data: [DONE]\n\n",
        ])
        .await;

        assert!(output.contains("event: response.reasoning_summary_part.added"));
        assert!(output.contains("event: response.reasoning_summary_text.delta"));
        assert!(output.contains("event: response.reasoning_summary_text.done"));
        assert!(output.contains("Need context. Now answer. "));
        assert!(output.contains("\"type\":\"reasoning\""));
        assert!(output.contains("\"text\":\"Done\""));
        assert!(output.contains("\"reasoning_tokens\":3"));

        let reasoning_pos = output.find("\"type\":\"reasoning\"").unwrap();
        let message_pos = output.find("\"type\":\"message\"").unwrap();
        assert!(reasoning_pos < message_pos);
    }

    #[tokio::test]
    async fn converts_copilot_reasoning_text_chat_sse_to_responses_reasoning_events() {
        // #10242：GitHub Copilot 的思考流在 delta.reasoning_text，签名另走 reasoning_opaque。
        let output = collect(vec![
            "data: {\"id\":\"chatcmpl_copilot\",\"model\":\"gemini-4-neon\",\"choices\":[{\"delta\":{\"role\":\"assistant\",\"reasoning_text\":\"Check the config. \"}}]}\n\n",
            "data: {\"id\":\"chatcmpl_copilot\",\"model\":\"gemini-4-neon\",\"choices\":[{\"delta\":{\"reasoning_opaque\":\"opaque-signature\"}}]}\n\n",
            "data: {\"id\":\"chatcmpl_copilot\",\"model\":\"gemini-4-neon\",\"choices\":[{\"delta\":{\"content\":\"Done\"},\"finish_reason\":\"stop\"}]}\n\n",
            "data: [DONE]\n\n",
        ])
        .await;

        assert!(output.contains("event: response.reasoning_summary_text.delta"));
        assert!(output.contains("Check the config. "));
        assert!(!output.contains("opaque-signature"));
        let reasoning_pos = output.find("\"type\":\"reasoning\"").unwrap();
        let message_pos = output.find("\"type\":\"message\"").unwrap();
        assert!(reasoning_pos < message_pos);
    }

    #[tokio::test]
    async fn reasoning_item_id_is_never_a_bare_hex_official_lookup_shape() {
        // #9054：有的上游回复 id 是 32 位十六进制，旧格式 `rs_resp_<32hex>` 在直连切回
        // 官方时会被按 id 回查 404。带序号后不再被回查；added、done、completed 三处要一致，
        // Codex 靠它把思考摘要对到进行中的条目上。
        let output = collect(vec![
            "data: {\"id\":\"dba7d7f2a5431337cbcef8bcb6e27b76\",\"created\":1,\"model\":\"glm-5\",\"choices\":[{\"delta\":{\"reasoning_content\":\"Think.\"}}]}\n\n",
            "data: {\"id\":\"dba7d7f2a5431337cbcef8bcb6e27b76\",\"created\":1,\"model\":\"glm-5\",\"choices\":[{\"delta\":{\"content\":\"Done\"},\"finish_reason\":\"stop\"}]}\n\n",
            "data: [DONE]\n\n",
        ])
        .await;
        let events = parse_sse_events(&output);
        let reasoning_item_id = |event_type: &str| {
            events
                .iter()
                .find(|event| event["type"] == event_type && event["item"]["type"] == "reasoning")
                .map(|event| event["item"]["id"].clone())
                .unwrap()
        };
        let expected = "rs_resp_dba7d7f2a5431337cbcef8bcb6e27b76_0";
        assert_eq!(reasoning_item_id("response.output_item.added"), expected);
        assert_eq!(reasoning_item_id("response.output_item.done"), expected);
        let summary_done = events
            .iter()
            .find(|event| event["type"] == "response.reasoning_summary_text.done")
            .unwrap();
        assert_eq!(summary_done["item_id"], expected);
        let completed = events
            .iter()
            .find(|event| event["type"] == "response.completed")
            .unwrap();
        assert_eq!(completed["response"]["output"][0]["id"], expected);
    }

    #[tokio::test]
    async fn converts_inline_think_chat_sse_to_reasoning_without_leaking_tags() {
        let output = collect(vec![
            "data: {\"id\":\"chatcmpl_minimax\",\"created\":123,\"model\":\"MiniMax-M2.7\",\"choices\":[{\"delta\":{\"role\":\"assistant\",\"content\":\"<think>\\nNeed\"}}]}\n\n",
            "data: {\"id\":\"chatcmpl_minimax\",\"created\":123,\"model\":\"MiniMax-M2.7\",\"choices\":[{\"delta\":{\"content\":\" context.</think>\\n\\npong\"},\"finish_reason\":\"stop\"}]}\n\n",
            "data: {\"id\":\"chatcmpl_minimax\",\"created\":123,\"model\":\"MiniMax-M2.7\",\"choices\":[],\"usage\":{\"prompt_tokens\":4,\"completion_tokens\":6,\"total_tokens\":10,\"completion_tokens_details\":{\"reasoning_tokens\":3}}}\n\n",
        ])
        .await;

        assert!(output.contains("event: response.reasoning_summary_text.delta"));
        assert!(output.contains("Need context."));
        assert!(output.contains("\"text\":\"pong\""));
        assert!(output.contains("\"reasoning_tokens\":3"));
        assert!(!output.contains("<think>"));
        assert!(!output.contains("</think>"));
        assert!(output.contains("event: response.completed"));
    }

    #[tokio::test]
    async fn converts_inline_thinking_tag_variant_to_reasoning() {
        let output = collect(vec![
            "data: {\"id\":\"chatcmpl_ds\",\"created\":123,\"model\":\"deepseek-v4.1-flash\",\"choices\":[{\"delta\":{\"content\":\"<thin\"}}]}\n\n",
            "data: {\"id\":\"chatcmpl_ds\",\"created\":123,\"model\":\"deepseek-v4.1-flash\",\"choices\":[{\"delta\":{\"content\":\"king>tool call</thin\"}}]}\n\n",
            "data: {\"id\":\"chatcmpl_ds\",\"created\":123,\"model\":\"deepseek-v4.1-flash\",\"choices\":[{\"delta\":{\"content\":\"king>\\npong\"},\"finish_reason\":\"stop\"}]}\n\n",
            "data: [DONE]\n\n",
        ])
        .await;
        let events = parse_sse_events(&output);
        let completed = events
            .iter()
            .find(|event| event["type"] == "response.completed")
            .unwrap();
        let items = &completed["response"]["output"];

        assert_eq!(items[0]["type"], "reasoning");
        assert_eq!(items[0]["summary"][0]["text"], "tool call");
        assert_eq!(items[1]["type"], "message");
        assert_eq!(items[1]["content"][0]["text"], "pong");
        assert!(!output.contains("thinking>"));
    }

    #[test]
    fn inline_think_reasoning_is_emitted_before_the_close_tag_arrives() {
        // 外层的静默超时量的是转换后的流：思考期间每个上游增量都必须有输出，
        // 整段缓冲到闭合标签才下发会让长思考被判成上游卡死。
        let chunk = |content: &str| {
            json!({
                "id": "chatcmpl_long_think",
                "model": "MiniMax-M2.7",
                "choices": [{"delta": {"content": content}}]
            })
        };
        let mut state = ChatToResponsesState::default();
        state.handle_chat_chunk(&chunk("<think>"));

        for step in ["step one", " step two", " step three"] {
            let output = String::from_utf8(state.handle_chat_chunk(&chunk(step)).concat()).unwrap();
            let events = parse_sse_events(&output);
            let delta = events
                .last()
                .unwrap_or_else(|| panic!("no output for {step:?}"));
            assert_eq!(delta["type"], "response.reasoning_summary_text.delta");
            assert_eq!(delta["delta"], step);
        }

        // 思考片段都落在同一个 reasoning item 里，正文开始时才收尾，且只收尾一次
        let mut output = state.handle_chat_chunk(&chunk("</think>\n\npong"));
        output.extend(state.finalize());
        let output = String::from_utf8(output.concat()).unwrap();
        let events = parse_sse_events(&output);
        let reasoning_done: Vec<&Value> = events
            .iter()
            .filter(|event| {
                event["type"] == "response.output_item.done" && event["item"]["type"] == "reasoning"
            })
            .collect();

        assert_eq!(reasoning_done.len(), 1);
        assert_eq!(
            reasoning_done[0]["item"]["summary"][0]["text"],
            "step one step two step three"
        );
        assert!(output.contains("\"text\":\"pong\""));
    }

    #[tokio::test]
    async fn chat_sse_terminal_events() {
        for (case, chunks, present, absent) in [
            (
                "converts_tool_call_chat_sse_to_responses_sse",
                vec![
                    "data: {\"id\":\"chatcmpl_2\",\"model\":\"gpt-5.4\",\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_1\",\"type\":\"function\",\"function\":{\"name\":\"get_weather\"}}]}}]}\n\n",
                    "data: {\"id\":\"chatcmpl_2\",\"model\":\"gpt-5.4\",\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"arguments\":\"{\\\"city\\\":\\\"Tokyo\\\"}\"}}]},\"finish_reason\":\"tool_calls\"}]}\n\n",
                    "data: [DONE]\n\n",
                ],
                vec!["event: response.function_call_arguments.delta", "event: response.function_call_arguments.done", "\"type\":\"function_call\"", "\"call_id\":\"call_1\""],
                vec![],
            ),
            // #4341：上游只给出畸形工具调用时，丢弃后本回合一个工具调用都不剩，
            // Codex 会把它当成正常完成而静默收尾。此时必须如实报错。
            // 已经推给客户端的文本增量不受影响，用户仍能看到模型说了什么。
            (
                "dropped_only_tool_call_emits_failed_without_completed",
                vec![
                    "data: {\"id\":\"chatcmpl_drop\",\"model\":\"kimi-k3\",\"choices\":[{\"delta\":{\"content\":\"让我继续处理这个文件\"}}]}\n\n",
                    "data: {\"id\":\"chatcmpl_drop\",\"model\":\"kimi-k3\",\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_bad\",\"type\":\"function\",\"function\":{\"arguments\":\"{}\"}}]},\"finish_reason\":\"tool_calls\"}]}\n\n",
                    "data: [DONE]\n\n",
                ],
                vec!["event: response.failed", "upstream_tool_call_dropped", "让我继续处理这个文件"],
                vec!["event: response.completed"],
            ),
            (
                "stream_end_with_output_without_finish_reason_emits_incomplete_without_failed",
                vec![
                    "data: {\"id\":\"chatcmpl_truncated\",\"model\":\"gpt-5.4\",\"choices\":[{\"delta\":{\"content\":\"partial\"}}]}\n\n",
                ],
                vec!["event: response.completed", "\"status\":\"incomplete\"", "\"incomplete_details\":{\"reason\":\"max_output_tokens\"}"],
                vec!["event: response.failed"],
            ),
            (
                "chat_sse_error_event_emits_failed_without_completed",
                vec![
                    "event: error\ndata: {\"error\":{\"message\":\"bad request\",\"type\":\"invalid_request_error\"}}\n\n",
                    "data: [DONE]\n\n",
                ],
                vec!["event: response.failed", "bad request", "invalid_request_error"],
                vec!["event: response.completed"],
            ),
            (
                "chat_sse_data_only_error_emits_failed_without_completed",
                vec![
                    "data: {\"error\":{\"message\":\"quota exceeded\",\"code\":\"rate_limit_exceeded\"}}\n\n",
                    "data: [DONE]\n\n",
                ],
                vec!["event: response.failed", "quota exceeded", "rate_limit_exceeded"],
                vec!["event: response.completed"],
            ),
        ] {
            let output = collect(chunks).await;

            for text in present {
                assert!(output.contains(text), "{case}: missing {text}");
            }
            for text in absent {
                assert!(!output.contains(text), "{case}: unexpected {text}");
            }
        }
    }

    #[tokio::test]
    async fn keeps_gemini_tool_call_extra_content_on_done_item() {
        let output = collect(vec![
            "data: {\"id\":\"chatcmpl_gemini\",\"model\":\"gemini-4-argon\",\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_1\",\"type\":\"function\",\"function\":{\"name\":\"exec_command\",\"arguments\":\"{\\\"cmd\\\":\\\"ls\\\"}\"},\"extra_content\":{\"google\":{\"thought_signature\":\"sig-abc\"}}}]},\"finish_reason\":\"tool_calls\"}]}\n\n",
            "data: [DONE]\n\n",
        ])
        .await;

        let events = parse_sse_events(&output);
        let done = events
            .iter()
            .find(|event| {
                event["type"] == "response.output_item.done"
                    && event["item"]["type"] == "function_call"
            })
            .unwrap();
        assert_eq!(
            done["item"]["extra_content"]["google"]["thought_signature"],
            "sig-abc"
        );
        let completed = events
            .iter()
            .find(|event| event["type"] == "response.completed")
            .unwrap();
        assert_eq!(
            completed["response"]["output"][0]["extra_content"]["google"]["thought_signature"],
            "sig-abc"
        );
    }

    fn message_done_item(events: &[Value]) -> &Value {
        events
            .iter()
            .find(|event| {
                event["type"] == "response.output_item.done" && event["item"]["type"] == "message"
            })
            .expect("message done event")
    }

    fn completed_output(events: &[Value]) -> &[Value] {
        events
            .iter()
            .find(|event| event["type"] == "response.completed")
            .and_then(|event| event["response"]["output"].as_array())
            .map(Vec::as_slice)
            .expect("completed output")
    }

    #[tokio::test]
    async fn progress_text_then_named_tool_uses_commentary_phase() {
        let output = collect(vec![
            "data: {\"id\":\"chatcmpl_progress_then_tool\",\"model\":\"gpt-5.4\",\"choices\":[{\"delta\":{\"content\":\"Listing files in src next.\"}}]}\n\n",
            "data: {\"id\":\"chatcmpl_progress_then_tool\",\"model\":\"gpt-5.4\",\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_ls_1\",\"type\":\"function\",\"function\":{\"name\":\"list_dir\",\"arguments\":\"{\\\"path\\\":\\\"src\\\"}\"}}]},\"finish_reason\":\"tool_calls\"}]}\n\n",
            "data: [DONE]\n\n",
        ])
        .await;
        let events = parse_sse_events(&output);
        let added = events
            .iter()
            .find(|event| {
                event["type"] == "response.output_item.added" && event["item"]["type"] == "message"
            })
            .expect("message added event");
        assert_eq!(added["item"].get("phase"), None);

        assert_eq!(message_done_item(&events)["item"]["phase"], "commentary");
        let items = completed_output(&events);
        assert_eq!(items[0]["content"][0]["text"], "Listing files in src next.");
        assert_eq!(items[0]["phase"], "commentary");
        assert_eq!(items[1]["name"], "list_dir");
        assert_eq!(items[1].get("phase"), None);
    }

    #[tokio::test]
    async fn stop_reason_plain_text_uses_final_answer_phase() {
        let output = collect(vec![
            "data: {\"id\":\"chatcmpl_plain_stop\",\"model\":\"gpt-5.4\",\"choices\":[{\"delta\":{\"content\":\"Ready to continue.\"},\"finish_reason\":\"stop\"}]}\n\n",
            "data: [DONE]\n\n",
        ])
        .await;
        let events = parse_sse_events(&output);
        assert_eq!(message_done_item(&events)["item"]["phase"], "final_answer");
        assert_eq!(completed_output(&events)[0]["phase"], "final_answer");
    }

    #[tokio::test]
    async fn tool_opened_before_text_does_not_switch_to_commentary() {
        let output = collect(vec![
            "data: {\"id\":\"chatcmpl_tool_then_text\",\"model\":\"gpt-5.4\",\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_sh_9\",\"type\":\"function\",\"function\":{\"name\":\"exec_command\",\"arguments\":\"{\"}}]}}]}\n\n",
            "data: {\"id\":\"chatcmpl_tool_then_text\",\"model\":\"gpt-5.4\",\"choices\":[{\"delta\":{\"content\":\"Command finished.\"}}]}\n\n",
            "data: {\"id\":\"chatcmpl_tool_then_text\",\"model\":\"gpt-5.4\",\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"arguments\":\"}\"}}]},\"finish_reason\":\"stop\"}]}\n\n",
            "data: [DONE]\n\n",
        ])
        .await;
        let events = parse_sse_events(&output);
        let items = completed_output(&events);
        let message = items
            .iter()
            .find(|item| item["type"] == "message")
            .expect("assistant message");
        assert_eq!(message["content"][0]["text"], "Command finished.");
        assert_eq!(message["phase"], "final_answer");
    }

    #[tokio::test]
    async fn omitted_index_after_open_text_still_marks_commentary() {
        let output = collect(vec![
            "data: {\"id\":\"chatcmpl_omit_index\",\"model\":\"gpt-5.4\",\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_a\",\"type\":\"function\",\"function\":{\"name\":\"exec_command\",\"arguments\":\"{}\"}}]}}]}\n\n",
            "data: {\"id\":\"chatcmpl_omit_index\",\"model\":\"gpt-5.4\",\"choices\":[{\"delta\":{\"content\":\"Listing files next.\"}}]}\n\n",
            "data: {\"id\":\"chatcmpl_omit_index\",\"model\":\"gpt-5.4\",\"choices\":[{\"delta\":{\"tool_calls\":[{\"id\":\"call_b\",\"type\":\"function\",\"function\":{\"name\":\"list_dir\",\"arguments\":\"{\\\"path\\\":\\\"src\\\"}\"}}]},\"finish_reason\":\"tool_calls\"}]}\n\n",
            "data: [DONE]\n\n",
        ])
        .await;
        let events = parse_sse_events(&output);
        let items = completed_output(&events);
        let message = items
            .iter()
            .find(|item| item["type"] == "message")
            .expect("assistant message");
        assert_eq!(message["content"][0]["text"], "Listing files next.");
        assert_eq!(message["phase"], "commentary");
        let calls: Vec<&Value> = items
            .iter()
            .filter(|item| item["type"] == "function_call")
            .collect();
        assert_eq!(calls.len(), 2);
        assert_eq!(calls[0]["call_id"], "call_a");
        assert_eq!(calls[1]["call_id"], "call_b");
    }

    #[tokio::test]
    async fn truncated_stream_does_not_set_a_message_phase() {
        let output = collect(vec![
            "data: {\"id\":\"chatcmpl_truncated\",\"model\":\"gpt-5.4\",\"choices\":[{\"delta\":{\"content\":\"Working on the patch\"},\"finish_reason\":\"length\"}]}\n\n",
            "data: [DONE]\n\n",
        ])
        .await;
        let events = parse_sse_events(&output);
        assert_eq!(message_done_item(&events)["item"].get("phase"), None);
        let completed = events
            .iter()
            .find(|event| event["type"] == "response.completed")
            .expect("completed event");
        assert_eq!(completed["response"]["status"], "incomplete");
        assert_eq!(completed["response"]["output"][0].get("phase"), None);
    }

    #[tokio::test]
    async fn preserves_tool_identity_across_empty_continuation_deltas() {
        let output = collect(vec![
            "data: {\"id\":\"chatcmpl_dashscope\",\"model\":\"deepseek-v4-pro\",\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_dashscope\",\"type\":\"function\",\"function\":{\"name\":\"exec_command\",\"arguments\":\"{\"}}]}}]}\n\n",
            "data: {\"id\":\"chatcmpl_dashscope\",\"model\":\"deepseek-v4-pro\",\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"\",\"type\":\"function\",\"function\":{\"name\":\"\",\"arguments\":\"\\\"cmd\\\":\\\"date\\\"}\"}}]},\"finish_reason\":\"tool_calls\"}]}\n\n",
            "data: [DONE]\n\n",
        ])
        .await;
        let events = parse_sse_events(&output);
        let added = events
            .iter()
            .filter(|event| event["type"] == "response.output_item.added")
            .collect::<Vec<_>>();
        let done = events
            .iter()
            .find(|event| event["type"] == "response.output_item.done")
            .unwrap();
        let completed = events
            .iter()
            .find(|event| event["type"] == "response.completed")
            .unwrap();

        assert_eq!(added.len(), 1);
        for item in [&done["item"], &completed["response"]["output"][0]] {
            assert_eq!(item["type"], "function_call");
            assert_eq!(item["name"], "exec_command");
            assert_eq!(item["call_id"], "call_dashscope");
            assert_eq!(item["arguments"], r#"{"cmd":"date"}"#);
        }
        assert!(!output.contains(r#""name":"""#));
        assert!(!output.contains(r#""call_id":"""#));
    }

    #[tokio::test]
    async fn preserves_parallel_tool_order_when_earlier_name_arrives_late() {
        let output = collect(vec![
            "data: {\"id\":\"chatcmpl_parallel\",\"model\":\"deepseek-v4-pro\",\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_first\",\"type\":\"function\",\"function\":{\"name\":\"\",\"arguments\":\"{\"}}]}}]}\n\n",
            "data: {\"id\":\"chatcmpl_parallel\",\"model\":\"deepseek-v4-pro\",\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":1,\"id\":\"call_second\",\"type\":\"function\",\"function\":{\"name\":\"second_tool\",\"arguments\":\"{\\\"value\\\":2}\"}}]}}]}\n\n",
            "data: {\"id\":\"chatcmpl_parallel\",\"model\":\"deepseek-v4-pro\",\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"name\":\"first_tool\",\"arguments\":\"\\\"value\\\":1}\"}}]},\"finish_reason\":\"tool_calls\"}]}\n\n",
            "data: [DONE]\n\n",
        ])
        .await;
        let events = parse_sse_events(&output);
        let added = events
            .iter()
            .filter(|event| event["type"] == "response.output_item.added")
            .collect::<Vec<_>>();
        let completed = events
            .iter()
            .find(|event| event["type"] == "response.completed")
            .unwrap();
        let items = completed["response"]["output"].as_array().unwrap();

        assert_eq!(added.len(), 2);
        assert_eq!(added[0]["output_index"], 0);
        assert_eq!(added[0]["item"]["name"], "first_tool");
        assert_eq!(added[1]["output_index"], 1);
        assert_eq!(added[1]["item"]["name"], "second_tool");
        assert_eq!(items[0]["name"], "first_tool");
        assert_eq!(items[0]["call_id"], "call_first");
        assert_eq!(items[0]["arguments"], r#"{"value":1}"#);
        assert_eq!(items[1]["name"], "second_tool");
        assert_eq!(items[1]["call_id"], "call_second");
        assert_eq!(items[1]["arguments"], r#"{"value":2}"#);
    }

    #[tokio::test]
    async fn tool_call_fragments_are_grouped_by_call() {
        for (case, chunks, name, call_id, arguments, absent) in [
            (
                "finalization_keeps_valid_call_after_unnamed_earlier_call",
                vec![
                    "data: {\"id\":\"chatcmpl_parallel_missing\",\"model\":\"deepseek-v4-pro\",\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_missing\",\"type\":\"function\",\"function\":{\"arguments\":\"{}\"}}]}}]}\n\n",
                    "data: {\"id\":\"chatcmpl_parallel_missing\",\"model\":\"deepseek-v4-pro\",\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":1,\"id\":\"call_valid\",\"type\":\"function\",\"function\":{\"name\":\"exec_command\",\"arguments\":\"{\\\"cmd\\\":\\\"date\\\"}\"}}]},\"finish_reason\":\"tool_calls\"}]}\n\n",
                    "data: [DONE]\n\n",
                ],
                Some("exec_command"),
                "call_valid",
                r#"{"cmd":"date"}"#,
                vec!["call_missing"],
            ),
            // 上游省略 `index` 时，不带 id 的 arguments 续帧必须归入同一个调用，
            // 不能被当成新调用炸成多个 item。
            (
                "missing_index_argument_fragments_stay_in_one_call",
                vec![
                    "data: {\"id\":\"chatcmpl_frag\",\"model\":\"deepseek-v4-pro\",\"choices\":[{\"delta\":{\"tool_calls\":[{\"id\":\"call_a\",\"type\":\"function\",\"function\":{\"name\":\"read_file\",\"arguments\":\"{\\\"path\\\":\"}}]}}]}\n\n",
                    "data: {\"id\":\"chatcmpl_frag\",\"model\":\"deepseek-v4-pro\",\"choices\":[{\"delta\":{\"tool_calls\":[{\"type\":\"function\",\"function\":{\"arguments\":\"\\\"a.txt\\\"}\"}}]},\"finish_reason\":\"tool_calls\"}]}\n\n",
                    "data: [DONE]\n\n",
                ],
                None,
                "call_a",
                r#"{"path":"a.txt"}"#,
                vec![],
            ),
            // 上游省略 `index` 且重复下发同一个 id（部分网关每帧重复整个头部）时，
            // 不得被判成新调用。
            (
                "missing_index_repeated_same_id_stays_in_one_call",
                vec![
                    "data: {\"id\":\"chatcmpl_rep\",\"model\":\"deepseek-v4-pro\",\"choices\":[{\"delta\":{\"tool_calls\":[{\"id\":\"call_a\",\"type\":\"function\",\"function\":{\"name\":\"read_file\",\"arguments\":\"{\\\"path\\\":\"}}]}}]}\n\n",
                    "data: {\"id\":\"chatcmpl_rep\",\"model\":\"deepseek-v4-pro\",\"choices\":[{\"delta\":{\"tool_calls\":[{\"id\":\"call_a\",\"type\":\"function\",\"function\":{\"name\":\"read_file\",\"arguments\":\"\\\"a.txt\\\"}\"}}]},\"finish_reason\":\"tool_calls\"}]}\n\n",
                    "data: [DONE]\n\n",
                ],
                None,
                "call_a",
                r#"{"path":"a.txt"}"#,
                vec![],
            ),
            (
                "finalization_keeps_non_contiguous_tool_index",
                vec![
                    "data: {\"id\":\"chatcmpl_sparse\",\"model\":\"deepseek-v4-pro\",\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":2,\"id\":\"call_sparse\",\"type\":\"function\",\"function\":{\"name\":\"read_file\",\"arguments\":\"{\\\"path\\\":\\\"README.md\\\"}\"}}]},\"finish_reason\":\"tool_calls\"}]}\n\n",
                    "data: [DONE]\n\n",
                ],
                Some("read_file"),
                "call_sparse",
                r#"{"path":"README.md"}"#,
                vec![],
            ),
        ] {
            let output = collect(chunks).await;
            let events = parse_sse_events(&output);
            let completed = events
                .iter()
                .find(|event| event["type"] == "response.completed")
                .unwrap();
            let items = completed["response"]["output"].as_array().unwrap();

            assert_eq!(items.len(), 1, "{case}");
            if let Some(name) = name {
                assert_eq!(items[0]["name"], name, "{case}");
            }
            assert_eq!(items[0]["call_id"], call_id, "{case}");
            assert_eq!(items[0]["arguments"], arguments, "{case}");
            for text in absent {
                assert!(!output.contains(text), "{case}: unexpected {text}");
            }
        }
    }

    #[tokio::test]
    async fn streamed_turn_edge_cases() {
        for (case, chunks, present, absent) in [
            // `finish_reason=length`（token 截断）时工具调用往往只到一半就没了 name。
            // 这不是"上游发了畸形数据"，而是截断——归因必须是 incomplete，不能报成
            // tool_call_dropped，否则诊断信息本身就是错的。
            (
                "truncated_turn_stays_incomplete_instead_of_failed",
                vec![
                    "data: {\"id\":\"chatcmpl_trunc\",\"model\":\"kimi-k3\",\"choices\":[{\"delta\":{\"content\":\"我来看看\"}}]}\n\n",
                    "data: {\"id\":\"chatcmpl_trunc\",\"model\":\"kimi-k3\",\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_cut\",\"type\":\"function\",\"function\":{\"arguments\":\"{\\\"pa\"}}]},\"finish_reason\":\"length\"}]}\n\n",
                    "data: [DONE]\n\n",
                ],
                vec!["event: response.completed", "\"status\":\"incomplete\""],
                vec!["event: response.failed"],
            ),
            // 纯空白函数名对应不到任何已发布工具，必须与空名同等对待，
            // 否则它会伪装成"本回合还有工具调用"而绕过判据。
            (
                "whitespace_only_tool_name_is_dropped",
                vec![
                    "data: {\"id\":\"chatcmpl_ws\",\"model\":\"kimi-k3\",\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_ws\",\"type\":\"function\",\"function\":{\"name\":\"   \",\"arguments\":\"{}\"}}]},\"finish_reason\":\"tool_calls\"}]}\n\n",
                    "data: [DONE]\n\n",
                ],
                vec!["event: response.failed", "upstream_tool_call_dropped"],
                vec!["event: response.completed"],
            ),
            (
                "preserves_reasoning_content_on_streamed_tool_call_items",
                vec![
                    "data: {\"id\":\"chatcmpl_tool_reasoning\",\"model\":\"deepseek-v4-flash\",\"choices\":[{\"delta\":{\"reasoning_content\":\"Need file.\"}}]}\n\n",
                    "data: {\"id\":\"chatcmpl_tool_reasoning\",\"model\":\"deepseek-v4-flash\",\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_1\",\"type\":\"function\",\"function\":{\"name\":\"read_file\"}}]}}]}\n\n",
                    "data: {\"id\":\"chatcmpl_tool_reasoning\",\"model\":\"deepseek-v4-flash\",\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"arguments\":\"{\\\"path\\\":\\\"README.md\\\"}\"}}]},\"finish_reason\":\"tool_calls\"}]}\n\n",
                    "data: [DONE]\n\n",
                ],
                vec!["event: response.output_item.done", "\"type\":\"function_call\"", "\"reasoning_content\":\"Need file.\""],
                vec![],
            ),
            (
                "preserves_late_reasoning_content_on_streamed_tool_call_items",
                vec![
                    "data: {\"id\":\"chatcmpl_tool_late_reasoning\",\"model\":\"deepseek-v4-flash\",\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_1\",\"type\":\"function\",\"function\":{\"name\":\"read_file\"}}]}}]}\n\n",
                    "data: {\"id\":\"chatcmpl_tool_late_reasoning\",\"model\":\"deepseek-v4-flash\",\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"arguments\":\"{\\\"path\\\":\\\"README.md\\\"}\"}}]}}]}\n\n",
                    "data: {\"id\":\"chatcmpl_tool_late_reasoning\",\"model\":\"deepseek-v4-flash\",\"choices\":[{\"delta\":{\"reasoning_content\":\"Need file.\"}}]}\n\n",
                    "data: {\"id\":\"chatcmpl_tool_late_reasoning\",\"model\":\"deepseek-v4-flash\",\"choices\":[{\"delta\":{},\"finish_reason\":\"tool_calls\"}]}\n\n",
                    "data: [DONE]\n\n",
                ],
                vec!["event: response.output_item.done", "\"type\":\"function_call\"", "\"reasoning_content\":\"Need file.\""],
                vec![],
            ),
            (
                "stream_end_without_output_or_finish_reason_emits_failed_without_completed",
                vec![
                    "data: {\"id\":\"chatcmpl_truncated\",\"model\":\"gpt-5.4\",\"choices\":[{\"delta\":{}}]}\n\n",
                ],
                vec!["event: response.failed", "stream_truncated"],
                vec!["event: response.completed"],
            ),
        ] {
            let output = collect(chunks).await;

            for text in present {
                assert!(output.contains(text), "{case}: missing {text}");
            }
            for text in absent {
                assert!(!output.contains(text), "{case}: unexpected {text}");
            }
        }
    }

    /// `finish_reason=length`（token 截断）时工具调用往往只到一半就没了 name。
    /// 这不是"上游发了畸形数据"，而是截断——归因必须是 incomplete，不能报成
    /// tool_call_dropped，否则诊断信息本身就是错的。
    #[tokio::test]
    async fn truncated_turn_stays_incomplete_instead_of_failed() {
        let output = collect(vec![
            "data: {\"id\":\"chatcmpl_trunc\",\"model\":\"kimi-k3\",\"choices\":[{\"delta\":{\"content\":\"我来看看\"}}]}\n\n",
            "data: {\"id\":\"chatcmpl_trunc\",\"model\":\"kimi-k3\",\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_cut\",\"type\":\"function\",\"function\":{\"arguments\":\"{\\\"pa\"}}]},\"finish_reason\":\"length\"}]}\n\n",
            "data: [DONE]\n\n",
        ])
        .await;

        assert!(output.contains("event: response.completed"));
        assert!(output.contains("\"status\":\"incomplete\""));
        assert!(!output.contains("event: response.failed"));
    }

    #[tokio::test]
    async fn reasoning_only_length_truncated_turn_emits_response_incomplete() {
        let output = collect(vec![
            "data: {\"id\":\"chatcmpl_think_cap\",\"model\":\"gemini-4-argon\",\"choices\":[{\"delta\":{\"reasoning_content\":\"looping thought\"}}]}\n\n",
            "data: {\"id\":\"chatcmpl_think_cap\",\"model\":\"gemini-4-argon\",\"choices\":[{\"delta\":{},\"finish_reason\":\"length\"}],\"usage\":{\"prompt_tokens\":100,\"completion_tokens\":65536,\"total_tokens\":65636,\"completion_tokens_details\":{\"reasoning_tokens\":65533}}}\n\n",
            "data: [DONE]\n\n",
        ])
        .await;
        let events = parse_sse_events(&output);
        let last = events.last().unwrap();

        assert!(output.contains("event: response.incomplete"));
        assert!(!output.contains("event: response.completed"));
        assert!(!output.contains("event: response.failed"));
        assert_eq!(last["type"], "response.incomplete");
        assert_eq!(last["response"]["status"], "incomplete");
        assert_eq!(
            last["response"]["incomplete_details"]["reason"],
            "max_output_tokens"
        );
        assert_eq!(last["response"]["usage"]["output_tokens"], 65536);
    }

    #[tokio::test]
    async fn truncated_and_filtered_turns_preserve_reason_and_text() {
        for (finish_reason, text, terminal_type, reason) in [
            ("length", "\n", "response.incomplete", "max_output_tokens"),
            (
                "length",
                " partial ",
                "response.completed",
                "max_output_tokens",
            ),
            (
                "content_filter",
                "",
                "response.incomplete",
                "content_filter",
            ),
            (
                "content_filter",
                " partial ",
                "response.incomplete",
                "content_filter",
            ),
        ] {
            let chunk = json!({"choices":[{"delta":{"reasoning_content":"thinking","content":text},
                "finish_reason":finish_reason}]});
            let frame = format!("data: {chunk}\n\n");
            let output = collect(vec![&frame, "data: [DONE]\n\n"]).await;
            let events = parse_sse_events(&output);
            let last = events.last().unwrap();
            assert_eq!(last["type"], terminal_type);
            assert_eq!(last["response"]["incomplete_details"]["reason"], reason);
            if !text.is_empty() {
                assert_eq!(last["response"]["output"][1]["content"][0]["text"], text);
            }
        }
    }

    #[tokio::test]
    async fn reasoning_only_completed_turn_emits_failed_instead_of_silent_complete() {
        let output = collect(vec![
            "data: {\"id\":\"chatcmpl_think_stop\",\"model\":\"gemini-4-argon\",\"choices\":[{\"delta\":{\"reasoning_content\":\"only thinking\"},\"finish_reason\":\"stop\"}]}\n\n",
            "data: [DONE]\n\n",
        ])
        .await;

        assert!(output.contains("event: response.failed"));
        assert!(output.contains("upstream_reasoning_only_turn"));
        assert!(!output.contains("event: response.completed"));
    }

    #[tokio::test]
    async fn stream_end_with_reasoning_only_without_finish_reason_emits_failed() {
        let output = collect(vec![
            "data: {\"id\":\"chatcmpl_think_eof\",\"model\":\"gemini-4-argon\",\"choices\":[{\"delta\":{\"reasoning_content\":\"partial thought\"}}]}\n\n",
        ])
        .await;

        assert!(output.contains("event: response.failed"));
        assert!(output.contains("stream_truncated"));
        assert!(!output.contains("event: response.completed"));
    }
    /// 纯空白函数名对应不到任何已发布工具，必须与空名同等对待，
    /// 否则它会伪装成"本回合还有工具调用"而绕过判据。
    #[tokio::test]
    async fn whitespace_only_tool_name_is_dropped() {
        let output = collect(vec![
            "data: {\"id\":\"chatcmpl_ws\",\"model\":\"kimi-k3\",\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_ws\",\"type\":\"function\",\"function\":{\"name\":\"   \",\"arguments\":\"{}\"}}]},\"finish_reason\":\"tool_calls\"}]}\n\n",
            "data: [DONE]\n\n",
        ])
        .await;

        assert!(output.contains("event: response.failed"));
        assert!(output.contains("upstream_tool_call_dropped"));
        assert!(!output.contains("event: response.completed"));
    }

    /// 纯文本回合（从未出现过工具调用增量）不受判据影响。
    #[tokio::test]
    async fn text_only_turn_still_completes() {
        let output = collect(vec![
            "data: {\"id\":\"chatcmpl_text\",\"model\":\"kimi-k3\",\"choices\":[{\"delta\":{\"content\":\"完成了\"},\"finish_reason\":\"stop\"}]}\n\n",
            "data: [DONE]\n\n",
        ])
        .await;
        let events = parse_sse_events(&output);

        assert!(output.contains("event: response.completed"));
        assert!(!output.contains("event: response.failed"));
        for event_type in ["response.created", "response.completed"] {
            let event = events
                .iter()
                .find(|event| event["type"] == event_type)
                .unwrap();
            assert_eq!(
                event["response"]["usage"]["input_tokens_details"]["cached_tokens"],
                0
            );
        }
    }

    /// 上游省略 `index` 时，两个 id 不同的调用不得坍缩成一个。
    #[tokio::test]
    async fn missing_index_with_distinct_ids_keeps_calls_separate() {
        let output = collect(vec![
            "data: {\"id\":\"chatcmpl_noidx\",\"model\":\"deepseek-v4-pro\",\"choices\":[{\"delta\":{\"tool_calls\":[{\"id\":\"call_a\",\"type\":\"function\",\"function\":{\"name\":\"read_file\",\"arguments\":\"{\\\"path\\\":\\\"a.txt\\\"}\"}}]}}]}\n\n",
            "data: {\"id\":\"chatcmpl_noidx\",\"model\":\"deepseek-v4-pro\",\"choices\":[{\"delta\":{\"tool_calls\":[{\"id\":\"call_b\",\"type\":\"function\",\"function\":{\"name\":\"exec_command\",\"arguments\":\"{\\\"cmd\\\":\\\"ls\\\"}\"}}]},\"finish_reason\":\"tool_calls\"}]}\n\n",
            "data: [DONE]\n\n",
        ])
        .await;
        let events = parse_sse_events(&output);
        let completed = events
            .iter()
            .find(|event| event["type"] == "response.completed")
            .unwrap();
        let items = completed["response"]["output"].as_array().unwrap();

        assert_eq!(items.len(), 2);
        assert_eq!(items[0]["call_id"], "call_a");
        assert_eq!(items[0]["name"], "read_file");
        assert_eq!(items[0]["arguments"], r#"{"path":"a.txt"}"#);
        assert_eq!(items[1]["call_id"], "call_b");
        assert_eq!(items[1]["name"], "exec_command");
        assert_eq!(items[1]["arguments"], r#"{"cmd":"ls"}"#);
    }

    #[tokio::test]
    async fn restores_custom_tool_input_stream_events() {
        let request = json!({
            "model": "gpt-5.4",
            "tools": [{ "type": "custom", "name": "exec" }]
        });
        let context =
            super::super::transform_codex_chat::build_codex_tool_context_from_request(&request);
        let output = collect_with_context(
            vec![
                "data: {\"id\":\"chatcmpl_custom\",\"model\":\"gpt-5.4\",\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_custom\",\"type\":\"function\",\"function\":{\"name\":\"exec\"}}]}}]}\n\n",
                "data: {\"id\":\"chatcmpl_custom\",\"model\":\"gpt-5.4\",\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"arguments\":\"{\\\"input\\\":\"}}]}}]}\n\n",
                "data: {\"id\":\"chatcmpl_custom\",\"model\":\"gpt-5.4\",\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"arguments\":\"\\\"ls -la\\\"}\"}}]},\"finish_reason\":\"tool_calls\"}]}\n\n",
                "data: [DONE]\n\n",
            ],
            context,
        )
        .await;

        assert!(output.contains("event: response.custom_tool_call_input.delta"));
        assert!(output.contains("event: response.custom_tool_call_input.done"));
        assert!(!output.contains("event: response.function_call_arguments.delta"));
        assert!(!output.contains("event: response.function_call_arguments.done"));
        assert!(output.contains("\"id\":\"ctc_call_custom\""));
        assert!(output.contains("\"type\":\"custom_tool_call\""));
        assert!(output.contains("\"name\":\"exec\""));
        assert!(output.contains("\"input\":\"ls -la\""));
    }

    #[tokio::test]
    async fn canonicalizes_streamed_tool_call_arguments_on_done_events() {
        let output = collect(vec![
            "data: {\"id\":\"chatcmpl_args\",\"model\":\"gpt-5.4\",\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_1\",\"type\":\"function\",\"function\":{\"name\":\"lookup\"}}]}}]}\n\n",
            "data: {\"id\":\"chatcmpl_args\",\"model\":\"gpt-5.4\",\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"arguments\":\"{ \\\"b\\\": 2,\"}}]}}]}\n\n",
            "data: {\"id\":\"chatcmpl_args\",\"model\":\"gpt-5.4\",\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"arguments\":\" \\\"a\\\": 1 }\"}}]},\"finish_reason\":\"tool_calls\"}]}\n\n",
            "data: [DONE]\n\n",
        ])
        .await;

        assert!(output.contains(r#""arguments":"{\"a\":1,\"b\":2}""#));
    }

    #[tokio::test]
    async fn restores_namespace_on_streamed_tool_call_items() {
        let request = json!({
            "model": "gpt-5.4",
            "input": [{
                "type": "tool_search_output",
                "call_id": "call_tool_search_1",
                "tools": [{
                    "type": "namespace",
                    "name": "mcp__codex_apps__gmail",
                    "tools": [{
                        "type": "function",
                        "name": "_search_emails",
                        "description": "Search Gmail.",
                        "parameters": {"type": "object"}
                    }]
                }]
            }]
        });
        let context =
            super::super::transform_codex_chat::build_codex_tool_context_from_request(&request);
        let output = collect_with_context(
            vec![
                "data: {\"id\":\"chatcmpl_gmail\",\"model\":\"gpt-5.4\",\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_gmail\",\"type\":\"function\",\"function\":{\"name\":\"mcp__codex_apps__gmail___search_emails\"}}]}}]}\n\n",
                "data: {\"id\":\"chatcmpl_gmail\",\"model\":\"gpt-5.4\",\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"arguments\":\"{\\\"query\\\":\\\"in:inbox\\\"}\"}}]},\"finish_reason\":\"tool_calls\"}]}\n\n",
                "data: [DONE]\n\n",
            ],
            context,
        )
        .await;

        assert!(output.contains("\"type\":\"function_call\""));
        assert!(output.contains("\"namespace\":\"mcp__codex_apps__gmail\""));
        assert!(output.contains("\"name\":\"_search_emails\""));
        assert!(output.contains(r#""arguments":"{\"query\":\"in:inbox\"}""#));
    }

    #[tokio::test]
    async fn restores_tool_search_on_streamed_tool_call_items() {
        let request = json!({
            "model": "gpt-5.4",
            "tools": [{"type": "tool_search"}],
            "input": "Search for Gmail tools."
        });
        let context =
            super::super::transform_codex_chat::build_codex_tool_context_from_request(&request);
        let output = collect_with_context(
            vec![
                "data: {\"id\":\"chatcmpl_tool_search\",\"model\":\"gpt-5.4\",\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_tool_search_1\",\"type\":\"function\",\"function\":{\"name\":\"tool_search\"}}]}}]}\n\n",
                "data: {\"id\":\"chatcmpl_tool_search\",\"model\":\"gpt-5.4\",\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"arguments\":\"{\\\"query\\\":\\\"Gmail search emails\\\",\\\"limit\\\":10}\"}}]},\"finish_reason\":\"tool_calls\"}]}\n\n",
                "data: [DONE]\n\n",
            ],
            context,
        )
        .await;

        assert!(output.contains("\"type\":\"tool_search_call\""));
        assert!(output.contains("\"execution\":\"client\""));
        assert!(output.contains("\"call_id\":\"call_tool_search_1\""));
        assert!(output.contains("\"query\":\"Gmail search emails\""));
    }

    #[tokio::test]
    async fn stream_error_emits_failed_without_completed() {
        let upstream = stream::iter(vec![Err::<Bytes, std::io::Error>(std::io::Error::other(
            "boom",
        ))]);
        let converted = create_responses_sse_stream_from_chat_with_context(
            upstream,
            CodexToolContext::default(),
        );
        let bytes: Vec<Bytes> = converted.map(|item| item.unwrap()).collect().await;
        let output = String::from_utf8(bytes.concat()).unwrap();

        assert!(output.contains("event: response.failed"));
        assert!(!output.contains("event: response.completed"));
    }

    #[tokio::test]
    async fn gemini_sse_numeric_error_code_preserves_message() {
        for prefix in ["", "event: error\n"] {
            let chunk = format!(
                "{prefix}data: {{\"error\":{{\"code\":429,\"status\":\"RESOURCE_EXHAUSTED\",\"message\":\"Quota exceeded for metric\"}}}}\n\n"
            );
            let output = collect(vec![&chunk, "data: [DONE]\n\n"]).await;
            let events = parse_sse_events(&output);
            let failed = events
                .iter()
                .find(|event| event["type"] == "response.failed")
                .unwrap();

            assert_eq!(failed["response"]["error"]["code"], "429");
            assert_eq!(
                failed["response"]["error"]["message"],
                "Quota exceeded for metric"
            );
            assert!(!output.contains("event: response.completed"));
        }
    }

    #[tokio::test]
    async fn gemini_sse_overflow_preserves_the_code_codex_uses_for_compaction() {
        let output = collect(vec![
            "data: {\"error\":{\"code\":400,\"status\":\"INVALID_ARGUMENT\",\"message\":\"The input token count exceeds the maximum number of tokens allowed 1048576.\"}}\n\n",
            "data: [DONE]\n\n",
        ]).await;
        let events = parse_sse_events(&output);
        let failed = events
            .iter()
            .find(|event| event["type"] == "response.failed")
            .unwrap();
        assert_eq!(
            failed["response"]["error"]["code"],
            "context_length_exceeded"
        );
        assert!(!output.contains("event: response.completed"));
    }

    fn compaction_context() -> CodexToolContext {
        super::super::transform_codex_chat::build_codex_tool_context_from_request(&json!({
            "input": [
                { "type": "message", "role": "user", "content": "hi" },
                { "type": "compaction_trigger" }
            ]
        }))
    }

    #[tokio::test]
    async fn compaction_turn_emits_exactly_one_compaction_item_before_completed() {
        let output = collect_with_context(
            vec![
                "data: {\"id\":\"chatcmpl_c\",\"model\":\"kimi-k3\",\"choices\":[{\"delta\":{\"reasoning_content\":\"think\"}}]}\n\n",
                "data: {\"id\":\"chatcmpl_c\",\"model\":\"kimi-k3\",\"choices\":[{\"delta\":{\"content\":\"Progress: done A.\"},\"finish_reason\":\"stop\"}]}\n\n",
                "data: [DONE]\n\n",
            ],
            compaction_context(),
        )
        .await;
        let events = parse_sse_events(&output);
        let compaction_items: Vec<&Value> = events
            .iter()
            .filter(|event| event["type"] == "response.output_item.done")
            .map(|event| &event["item"])
            .filter(|item| item["type"] == "compaction")
            .collect();
        assert_eq!(compaction_items.len(), 1);
        assert_eq!(
            super::super::codex_compaction::decode_compaction_summary(
                compaction_items[0]["encrypted_content"].as_str().unwrap()
            )
            .as_deref(),
            Some("Progress: done A.")
        );
        let last = events.last().unwrap();
        assert_eq!(last["type"], "response.completed");
        assert_eq!(last["response"]["status"], "completed");
        assert!(last["response"]["output"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item["type"] == "compaction"));
    }

    #[tokio::test]
    async fn truncated_or_empty_compaction_turn_is_reported_as_retryable() {
        let truncated = collect_with_context(
            vec![
                "data: {\"id\":\"chatcmpl_c\",\"choices\":[{\"delta\":{\"content\":\"half\"},\"finish_reason\":\"length\"}]}\n\n",
                "data: [DONE]\n\n",
            ],
            compaction_context(),
        )
        .await;
        assert!(truncated.contains("event: response.incomplete"));
        assert!(!truncated.contains("event: response.completed"));
        assert!(!truncated.contains("\"type\":\"compaction\""));

        // 输出了半段摘要后被内容过滤截断：普通回合算完成，压缩回合必须报未完成，
        // 否则 Codex 会拿半截摘要覆盖历史。
        for reason in ["content_filter", "sensitive"] {
            let filtered = collect_with_context(
                vec![
                    &format!("data: {{\"id\":\"chatcmpl_c\",\"choices\":[{{\"delta\":{{\"content\":\"Progress: half\"}},\"finish_reason\":\"{reason}\"}}]}}\n\n"),
                    "data: [DONE]\n\n",
                ],
                compaction_context(),
            )
            .await;
            let events = parse_sse_events(&filtered);
            let last = events.last().unwrap();
            assert_eq!(last["type"], "response.incomplete", "{reason}");
            assert_eq!(
                last["response"]["incomplete_details"]["reason"],
                "content_filter"
            );
            assert!(!filtered.contains("\"type\":\"compaction\""), "{reason}");
            assert!(!filtered.contains("event: response.completed"), "{reason}");
        }

        let empty = collect_with_context(
            vec![
                "data: {\"id\":\"chatcmpl_c\",\"choices\":[{\"delta\":{\"reasoning_content\":\"only thinking\"},\"finish_reason\":\"stop\"}]}\n\n",
                "data: [DONE]\n\n",
            ],
            compaction_context(),
        )
        .await;
        assert!(empty.contains("event: response.failed"));
        assert!(empty.contains("compaction_summary_empty"));
        assert!(!empty.contains("event: response.completed"));
    }

    async fn terminal_boundary_output(prefix: String, tail: Option<&str>) -> String {
        let mut chunks = vec![Ok(Bytes::from(prefix))];
        match tail {
            Some("transport") => chunks.push(Err(std::io::Error::new(
                std::io::ErrorKind::ConnectionReset,
                "late reset",
            ))),
            Some(data) => chunks.push(Ok(Bytes::from(data.to_owned()))),
            None => {}
        }
        create_responses_sse_stream_from_chat_with_context(
            futures::stream::iter(chunks),
            CodexToolContext::default(),
        )
        .map(|chunk| String::from_utf8(chunk.unwrap().to_vec()).unwrap())
        .collect::<Vec<_>>()
        .await
        .concat()
    }

    #[tokio::test]
    async fn done_preserves_terminal_result_against_late_input() {
        for reason in ["stop", "length"] {
            let prefix = format!(
                "data: {{\"id\":\"fixed\",\"model\":\"test\",\"choices\":[{{\"delta\":{{\"content\":\"visible\"}},\"finish_reason\":\"{reason}\"}}]}}\n\n\
                 data: {{\"choices\":[],\"usage\":{{\"prompt_tokens\":7,\"completion_tokens\":11}}}}\n\n\
                 data: [DONE]\n\n"
            );
            let expected = terminal_boundary_output(prefix.clone(), None).await;
            assert_eq!(expected.matches("event: response.completed\n").count(), 1);
            assert!(expected.contains("\"output_tokens\":11"));
            assert!(expected.contains("\"input_tokens\":7"));
            for tail in [
                "transport",
                "data: [DONE]\n\n",
                "data: {\"choices\":[{\"delta\":{\"content\":\"late\"}}]}\n\n",
                "event: error\ndata: {\"error\":{\"message\":\"late error\"}}\n\n",
            ] {
                let actual = terminal_boundary_output(prefix.clone(), Some(tail)).await;
                assert_eq!(actual, expected, "{reason}, {tail}");
                if tail != "transport" {
                    let actual = terminal_boundary_output(format!("{prefix}{tail}"), None).await;
                    assert_eq!(actual, expected, "same chunk: {reason}, {tail}");
                }
            }
        }
    }

    #[tokio::test]
    async fn finish_reason_without_done_still_reports_transport_error() {
        let prefix = "data: {\"id\":\"fixed\",\"choices\":[{\"delta\":{\"content\":\"visible\"},\"finish_reason\":\"stop\"}]}\n\n";
        let actual = terminal_boundary_output(prefix.to_owned(), Some("transport")).await;
        assert_eq!(actual.matches("event: response.failed\n").count(), 1);
        assert!(!actual.contains("event: response.completed\n"));
    }

    #[tokio::test]
    async fn done_closes_without_waiting_for_upstream_eof() {
        let upstream = futures::stream::once(async {
            Ok::<_, std::io::Error>(Bytes::from_static(b"data: [DONE]\n\n"))
        })
        .chain(futures::stream::pending());
        tokio::time::timeout(
            std::time::Duration::from_secs(1),
            create_responses_sse_stream_from_chat_with_context(
                upstream,
                CodexToolContext::default(),
            )
            .collect::<Vec<_>>(),
        )
        .await
        .expect("a terminal response must not await another upstream chunk");
    }

    async fn terminal_special_output(compact: bool, prefix: &str, late: bool) -> String {
        let context = super::super::transform_codex_chat::build_codex_tool_context_from_request(
            &if compact {
                json!({"input":[{"type":"compaction_trigger"}]})
            } else {
                json!({})
            },
        );
        let mut input = vec![Ok(Bytes::from(prefix.to_owned()))];
        if late {
            input.push(Err(std::io::Error::new(
                std::io::ErrorKind::ConnectionReset,
                "late reset",
            )));
        }
        create_responses_sse_stream_from_chat_with_context(stream::iter(input), context)
            .map(|b| String::from_utf8(b.unwrap().to_vec()).unwrap())
            .collect::<Vec<_>>()
            .await
            .concat()
    }

    #[tokio::test]
    async fn incomplete_compaction_must_ignore_late_transport() {
        let prefix = concat!(
            "data: {\"id\":\"fixed\",\"choices\":[{",
            "\"delta\":{\"content\":\"summary\"},\"finish_reason\":\"length\"}]}\n\n",
            "data: [DONE]\n\n",
        );
        let expected = terminal_special_output(true, prefix, false).await;
        assert!(expected.contains("event: response.incomplete"));
        assert_eq!(terminal_special_output(true, prefix, true).await, expected);
    }

    #[tokio::test]
    async fn failed_compaction_must_ignore_late_transport() {
        let prefix = concat!(
            "data: {\"id\":\"fixed\",\"choices\":[{",
            "\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n",
            "data: [DONE]\n\n",
        );
        let expected = terminal_special_output(true, prefix, false).await;
        assert_eq!(expected.matches("event: response.failed").count(), 1);
        assert_eq!(terminal_special_output(true, prefix, true).await, expected);
    }

    #[tokio::test]
    async fn dropped_tool_failed_must_ignore_late_transport() {
        let prefix = concat!(
            "data: {\"id\":\"fixed\",\"choices\":[{\"delta\":{\"tool_calls\":[{",
            "\"index\":0,\"id\":\"c\",\"type\":\"function\",",
            "\"function\":{\"arguments\":\"{}\"}}]},\"finish_reason\":\"tool_calls\"}]}\n\n",
            "data: [DONE]\n\n",
        );
        let expected = terminal_special_output(false, prefix, false).await;
        assert_eq!(expected.matches("event: response.failed").count(), 1);
        assert_eq!(terminal_special_output(false, prefix, true).await, expected);
    }

    #[tokio::test]
    async fn events_carry_monotonic_sequence_number() {
        // 回归保护：Grok Build 新版解析器要求每个 SSE 事件带顶层
        // sequence_number，且从 0 开始连续递增。
        let output = collect(vec![
            "data: {\"id\":\"chatcmpl_1\",\"created\":123,\"model\":\"gpt-5.4\",\"choices\":[{\"delta\":{\"content\":\"Hel\"}}]}\n\n",
            "data: {\"id\":\"chatcmpl_1\",\"created\":123,\"model\":\"gpt-5.4\",\"choices\":[{\"delta\":{\"content\":\"lo\"},\"finish_reason\":\"stop\"}],\"usage\":{\"prompt_tokens\":4,\"completion_tokens\":2,\"total_tokens\":6}}\n\n",
            "data: [DONE]\n\n",
        ])
        .await;

        let events = parse_sse_events(&output);
        let seqs: Vec<u64> = events
            .iter()
            .map(|e| {
                e["sequence_number"]
                    .as_u64()
                    .expect("event missing sequence_number")
            })
            .collect();
        let expected: Vec<u64> = (0..events.len() as u64).collect();
        assert_eq!(seqs, expected);
    }

    fn failed_error(output: &str) -> Value {
        parse_sse_events(output)
            .into_iter()
            .find(|event| event["type"] == "response.failed")
            .expect("response.failed event missing")["response"]["error"]
            .clone()
    }

    #[tokio::test]
    async fn failed_event_includes_error_code_field() {
        // 回归保护：上游错误只带 type 不带 code 时，代理也必须补 code，
        // 否则 Grok Build 报 "missing field `code`"。
        let output = collect(vec![
            "data: {\"error\":{\"message\":\"boom\",\"type\":\"rate_limit_error\"}}\n\n",
            "data: [DONE]\n\n",
        ])
        .await;

        let error = failed_error(&output);
        assert_eq!(error["code"], "rate_limit_exceeded");
        assert_eq!(error["type"], "rate_limit_error");
        assert!(!output.contains("event: response.completed"));
    }

    #[tokio::test]
    async fn failed_event_replaces_null_error_code() {
        // 上游显式给 code: null 时 Grok Build 报 "invalid type: null"，同样要补。
        let output = collect(vec![
            "data: {\"error\":{\"message\":\"boom\",\"type\":\"server_error\",\"code\":null}}\n\n",
            "data: [DONE]\n\n",
        ])
        .await;

        assert_eq!(failed_error(&output)["code"], "server_error");
    }

    #[tokio::test]
    async fn failed_event_preserves_upstream_error_code() {
        // 上游错误自带具体 code 时必须原样保留，不能被 type 映射覆盖
        //（与非流式转换的行为一致）。
        let output = collect(vec![
            "data: {\"error\":{\"message\":\"boom\",\"type\":\"invalid_request_error\",\"code\":\"model_not_found\"}}\n\n",
            "data: [DONE]\n\n",
        ])
        .await;

        let error = failed_error(&output);
        assert_eq!(error["code"], "model_not_found");
        assert_eq!(error["type"], "invalid_request_error");
    }

    #[tokio::test]
    async fn proxy_generated_failure_carries_error_code() {
        // 代理自己产生的失败（上游没出任何内容、也没发 finish_reason 就断流）也要带 code。
        let output = collect(vec![
            "data: {\"id\":\"chatcmpl_1\",\"choices\":[{\"delta\":{\"role\":\"assistant\"}}]}\n\n",
        ])
        .await;

        assert_eq!(failed_error(&output)["code"], "stream_truncated");
    }
}
