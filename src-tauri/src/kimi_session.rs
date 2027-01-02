//! Request metadata shared by Kimi's session reader and usage importer.
use crate::services::session_usage::estimated_latency_ms;
use serde_json::Value;
use std::collections::HashMap;

#[derive(Debug, Default)]
pub(crate) struct RequestInfo {
    pub model: Option<String>,
    /// The `config.toml` provider key, which is also the CC Switch provider id. Taken from
    /// `modelAlias` (`<key>/<model>`): the `provider` fields only name the wire protocol.
    pub provider: Option<String>,
    /// `thinkingEffort` of the final `llm.request` attempt for this step, or the level the
    /// session was set to when the step began if the wire has no request events.
    pub reasoning_effort: Option<String>,
    pub latency_ms: i64,
    pub first_token_ms: Option<i64>,
    /// When the final `llm.request` attempt for this step started. Committed messages carry
    /// the batch-commit time instead, so imports date requests from this.
    pub request_ms: Option<i64>,
}

#[derive(Default)]
struct Step {
    uuid: String,
    turn_step: Option<String>,
    model: Option<String>,
    provider: Option<String>,
    reasoning_effort: Option<String>,
    /// The session's thinking level when the step began.
    session_effort: Option<String>,
    request_ms: Option<i64>,
    response_ms: Option<i64>,
    has_tools: bool,
}

/// The human projection contains the synthetic model `agent-loop`. Resolve actual models
/// from loop requests, then join the completed step to its committed message by messageId.
/// Keep only metadata; never retain prompts, tool arguments, or response content here.
#[derive(Default)]
pub(crate) struct RequestIndex {
    /// The agent whose wire is being read; `None` means the main agent.
    agent: Option<String>,
    /// The session's thinking level, set by `profile.bind` and changed by `config.update`.
    reasoning_effort: Option<String>,
    step: Option<Step>,
    messages: HashMap<String, RequestInfo>,
}

pub(crate) fn timestamp_ms(value: &Value) -> Option<i64> {
    let time = value
        .as_f64()
        .filter(|time| time.is_finite() && *time > 0.0)?;
    let millis = if time < 1e12 { time * 1000.0 } else { time };
    (millis < i64::MAX as f64).then_some(millis as i64)
}

fn model_name(value: &Value) -> Option<&str> {
    value
        .as_str()
        .filter(|name| !name.trim().is_empty() && !matches!(*name, "agent-loop" | "unknown"))
}

fn provider_key(alias: &str) -> Option<&str> {
    alias.split_once('/').map(|(provider, _)| provider)
}

/// The model part of a `<provider key>/<model>` alias. The model may contain slashes itself.
pub(crate) fn alias_model(alias: &str) -> &str {
    alias
        .split_once('/')
        .map(|(_, model)| model)
        .filter(|model| !model.trim().is_empty())
        .unwrap_or(alias)
}

/// Kimi writes `off` when thinking is disabled; other apps record that as `none`.
fn thinking_effort(value: &Value) -> Option<String> {
    let effort = value.as_str()?.trim().to_ascii_lowercase();
    match effort.as_str() {
        "" => None,
        "off" => Some("none".into()),
        _ => Some(effort),
    }
}

fn duration_ms(value: &Value) -> Option<i64> {
    let value = value.as_f64()?;
    (value.is_finite() && (0.0..=3_600_000.0).contains(&value)).then_some(value.round() as i64)
}

impl RequestIndex {
    /// Index a subagent's own wire (`agents/<agent>/wire.jsonl`).
    pub fn for_agent(agent: &str) -> Self {
        Self {
            agent: Some(agent.into()),
            ..Default::default()
        }
    }

    pub fn observe(&mut self, record: &Value) {
        // Each agent writes its own wire; ignore requests attributed to any other agent.
        let own = self.agent.as_deref().unwrap_or("main");
        if record["agentId"].as_str().is_some_and(|id| id != own) {
            return;
        }
        match record["type"].as_str() {
            Some("agent.switched" | "agent.turn.started") => self.step = None,
            // Newer wires have no `llm.request`. A step keeps the level it began with; later
            // changes only reach the next one.
            Some("profile.bind" | "config.update") => {
                if let Some(effort) = thinking_effort(&record["thinkingEffort"])
                    .or_else(|| thinking_effort(&record["thinkingLevel"]))
                {
                    self.reasoning_effort = Some(effort);
                }
            }
            Some("llm.request") => {
                if record["kind"].as_str().is_some_and(|kind| kind != "loop") {
                    return;
                }
                if let Some(step) = &mut self.step {
                    if let (Some(expected), Some(actual)) =
                        (step.turn_step.as_deref(), record["turnStep"].as_str())
                    {
                        if expected != actual {
                            return;
                        }
                    }
                    // Retries replace the failed attempt; native timing belongs to the final one.
                    step.model = model_name(&record["model"]).map(str::to_owned);
                    step.provider = record["modelAlias"]
                        .as_str()
                        .and_then(provider_key)
                        .map(str::to_owned);
                    step.reasoning_effort = thinking_effort(&record["thinkingEffort"]);
                    step.request_ms = timestamp_ms(&record["time"]);
                    step.response_ms = None;
                    step.has_tools = false;
                }
            }
            Some("context.append_loop_event") => {
                let event = &record["event"];
                match event["type"].as_str() {
                    Some("step.begin") => {
                        self.step = event["uuid"].as_str().map(|uuid| Step {
                            uuid: uuid.into(),
                            session_effort: self.reasoning_effort.clone(),
                            turn_step: event["turnId"]
                                .as_str()
                                .zip(event["step"].as_u64())
                                .map(|(turn, step)| format!("{turn}.{step}")),
                            ..Default::default()
                        });
                    }
                    Some("content.part" | "tool.call") => {
                        if let Some(step) = &mut self.step {
                            if event["stepUuid"].as_str() != Some(step.uuid.as_str()) {
                                return;
                            }
                            if event["type"] == "tool.call" {
                                step.has_tools = true;
                            } else {
                                // These are completed parts, not first-token notifications.
                                step.response_ms =
                                    step.response_ms.max(timestamp_ms(&record["time"]));
                            }
                        }
                    }
                    Some("step.end") => {
                        if self
                            .step
                            .as_ref()
                            .is_some_and(|step| event["uuid"].as_str() != Some(step.uuid.as_str()))
                        {
                            return;
                        }
                        let step = self.step.take().unwrap_or_default();
                        let Some(id) = event["messageId"].as_str().filter(|id| !id.is_empty())
                        else {
                            return;
                        };
                        let first_token_ms = duration_ms(&event["llmFirstTokenLatencyMs"]);
                        // step.end can be delayed by tool execution. Prefer the native request
                        // durations, which exclude tools, hooks, and client idle time.
                        let native_latency = first_token_ms
                            .zip(duration_ms(&event["llmStreamDurationMs"]))
                            .and_then(|(first, stream)| estimated_latency_ms(0, first + stream));
                        let end_ms = step.response_ms.or_else(|| {
                            (!step.has_tools)
                                .then(|| timestamp_ms(&record["time"]))
                                .flatten()
                        });
                        let latency_ms = native_latency
                            .or_else(|| estimated_latency_ms(step.request_ms?, end_ms?))
                            .unwrap_or(0);
                        // A fork can repeat a step without the original request events.
                        let info = self.messages.entry(id.into()).or_default();
                        info.model = step.model.or_else(|| info.model.take());
                        info.provider = step.provider.or_else(|| info.provider.take());
                        info.reasoning_effort = step
                            .reasoning_effort
                            .or_else(|| info.reasoning_effort.take())
                            .or(step.session_effort);
                        info.request_ms = step.request_ms.or(info.request_ms);
                        if latency_ms > 0 {
                            info.latency_ms = latency_ms;
                            info.first_token_ms = first_token_ms
                                .filter(|first| *first <= latency_ms)
                                .or(info.first_token_ms.filter(|first| *first <= latency_ms));
                        }
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }

    pub fn get(&self, meta: &Value) -> Option<&RequestInfo> {
        self.messages.get(meta["messageId"].as_str()?)
    }

    pub fn model<'a>(&'a self, meta: &'a Value) -> Option<&'a str> {
        self.get(meta)
            .and_then(|info| info.model.as_deref())
            .or_else(|| model_name(&meta["model"]["model"]))
    }

    /// The provider key of the request, see [`RequestInfo::provider`]. Wires without request
    /// events still carry it as the prefix of the recorded model alias.
    pub fn provider<'a>(&'a self, meta: &'a Value) -> Option<&'a str> {
        self.get(meta)
            .and_then(|info| info.provider.as_deref())
            .or_else(|| provider_key(meta["model"]["alias"].as_str()?))
            .or_else(|| provider_key(self.model(meta)?))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn loop_event(time: i64, event: Value) -> Value {
        json!({"type":"context.append_loop_event","time":time,"event":event})
    }

    fn start(index: &mut RequestIndex) {
        index.observe(&loop_event(
            1_700_000_000_000,
            json!({"type":"step.begin","uuid":"step","turnId":"1","step":2}),
        ));
        index.observe(&json!({"type":"llm.request","time":1_700_000_000_010i64,"kind":"loop","turnStep":"1.2","model":"first-model"}));
    }

    #[test]
    fn kimi_request_metadata_matches_final_attempt_and_ignores_unrelated_requests() {
        let mut index = RequestIndex::default();
        start(&mut index);
        index.observe(&json!({"type":"llm.request","time":1_700_000_010_000i64,"kind":"loop","turnStep":"1.2","model":"retry-model"}));
        for other in [
            json!({"type":"llm.request","kind":"compaction","model":"summary-model"}),
            json!({"type":"llm.request","agentId":"child","kind":"loop","model":"child-model"}),
            json!({"type":"llm.request","kind":"loop","turnStep":"1.1","model":"stale-model"}),
        ] {
            index.observe(&other);
        }
        index.observe(&loop_event(1_700_000_012_000, json!({"type":"step.end","uuid":"step","messageId":"message","llmFirstTokenLatencyMs":300,"llmStreamDurationMs":1_700})));
        let meta = json!({"messageId":"message","model":{"model":"agent-loop"}});
        assert_eq!(index.model(&meta), Some("retry-model"));
        let info = index.get(&meta).unwrap();
        assert_eq!((info.latency_ms, info.first_token_ms), (2_000, Some(300)));
        assert_eq!(
            index.model(&json!({"messageId":"unrelated","model":{"model":"agent-loop"}})),
            None
        );
        assert_eq!(
            index.model(&json!({"model":{"model":"legacy-real-model"}})),
            Some("legacy-real-model")
        );
    }

    #[test]
    fn kimi_reasoning_effort_follows_final_attempt() {
        for (retry, expected) in [
            (json!("MAX"), Some("max")),
            (json!("off"), Some("none")),
            (json!(" "), None),
            (Value::Null, None),
        ] {
            let mut index = RequestIndex::default();
            index.observe(&loop_event(
                1_700_000_000_000,
                json!({"type":"step.begin","uuid":"step","turnId":"1","step":2}),
            ));
            index.observe(&json!({"type":"llm.request","time":1_700_000_000_010i64,"kind":"loop","turnStep":"1.2","model":"m","thinkingEffort":"on"}));
            index.observe(&json!({"type":"llm.request","time":1_700_000_001_000i64,"kind":"loop","turnStep":"1.2","model":"m","thinkingEffort":retry}));
            index.observe(&loop_event(
                1_700_000_002_000,
                json!({"type":"step.end","uuid":"step","messageId":"message"}),
            ));
            let info = index.get(&json!({"messageId":"message"})).unwrap();
            assert_eq!(info.reasoning_effort.as_deref(), expected, "{retry}");
        }
    }

    #[test]
    fn kimi_reasoning_effort_falls_back_to_the_level_the_step_began_with() {
        let mut index = RequestIndex::default();
        let mut step = |id: &str, during: Value| {
            index.observe(&loop_event(
                1_700_000_000_000,
                json!({"type":"step.begin","uuid":id,"turnId":"1","step":1}),
            ));
            index.observe(&during);
            index.observe(&loop_event(
                1_700_000_002_000,
                json!({"type":"step.end","uuid":id,"messageId":id}),
            ));
            let info = index.get(&json!({"messageId":id})).unwrap();
            info.reasoning_effort.clone()
        };
        let update =
            |effort: &str| json!({"type":"config.update","agentId":"main","thinkingEffort":effort});
        assert_eq!(
            step(
                "a",
                json!({"type":"profile.bind","agentId":"main","modelAlias":"p/m","thinkingEffort":"max"})
            ),
            None
        );
        assert_eq!(step("b", update("off")).as_deref(), Some("max"));
        // Updates of other settings leave the level alone; other agents have their own.
        assert_eq!(
            step(
                "c",
                json!({"type":"config.update","agentId":"main","modelAlias":"p/n"})
            )
            .as_deref(),
            Some("none")
        );
        assert_eq!(
            step(
                "d",
                json!({"type":"config.update","agentId":"agent-0","thinkingEffort":"low"})
            )
            .as_deref(),
            Some("none")
        );
        // A request event still wins over the session's level.
        assert_eq!(
            step("e", json!({"type":"llm.request","kind":"loop","turnStep":"1.1","model":"m","thinkingEffort":"high"})).as_deref(),
            Some("high")
        );
        // A fork repeating that step without its request event keeps the recorded level.
        assert_eq!(step("e", update("low")).as_deref(), Some("high"));
    }

    #[test]
    fn kimi_alias_model_drops_only_the_provider_key() {
        for (alias, model) in [
            ("Kimi For Coding/k3.2-flash", "k3.2-flash"),
            ("relay/vendor/model", "vendor/model"),
            ("plain", "plain"),
            ("relay/", "relay/"),
        ] {
            assert_eq!(alias_model(alias), model);
        }
    }

    #[test]
    fn kimi_request_timing_uses_completed_parts_only_for_end_and_excludes_tools() {
        let mut index = RequestIndex::default();
        start(&mut index);
        index.observe(&loop_event(1_700_000_002_000, json!({"type":"content.part","stepUuid":"step","part":{"type":"think","think":"reasoning"}})));
        index.observe(&loop_event(
            1_700_000_003_010,
            json!({"type":"content.part","stepUuid":"step","part":{"type":"text","text":"result"}}),
        ));
        // A mismatched step and a later tool result must not extend the model's window.
        index.observe(&loop_event(
            1_700_000_010_000,
            json!({"type":"content.part","stepUuid":"other"}),
        ));
        index.observe(&loop_event(
            1_700_000_020_000,
            json!({"type":"tool.call","stepUuid":"step"}),
        ));
        index.observe(&loop_event(
            1_700_000_030_000,
            json!({"type":"tool.result","stepUuid":"step"}),
        ));
        index.observe(&loop_event(
            1_700_000_040_000,
            json!({"type":"step.end","uuid":"step","messageId":"message"}),
        ));
        let meta = json!({"messageId":"message"});
        let info = index.get(&meta).unwrap();
        assert_eq!((info.latency_ms, info.first_token_ms), (3_000, None));

        // With tool calls but no completion marker, step.end is too late to estimate.
        start(&mut index);
        index.observe(&loop_event(
            1_700_000_020_000,
            json!({"type":"tool.call","stepUuid":"step"}),
        ));
        index.observe(&loop_event(
            1_700_000_040_000,
            json!({"type":"step.end","uuid":"step","messageId":"tool-only"}),
        ));
        assert_eq!(
            index
                .get(&json!({"messageId":"tool-only"}))
                .unwrap()
                .latency_ms,
            0
        );
    }

    #[test]
    fn kimi_request_timing_rejects_invalid_or_missing_evidence() {
        for (end, first) in [
            (1_699_999_999_000, json!(5_000)),
            (1_700_000_000_050, json!(-1)),
            (1_700_003_700_000, json!(null)),
        ] {
            let mut index = RequestIndex::default();
            start(&mut index);
            index.observe(&loop_event(
                end,
                json!({"type":"step.end","uuid":"step","messageId":"message","llmFirstTokenLatencyMs":first}),
            ));
            let meta = json!({"messageId":"message"});
            let info = index.get(&meta).unwrap();
            assert_eq!((info.latency_ms, info.first_token_ms), (0, None));
        }
        let mut index = RequestIndex::default();
        start(&mut index);
        index.observe(&loop_event(
            1_700_000_002_010,
            json!({"type":"step.end","uuid":"step","messageId":"message","llmFirstTokenLatencyMs":9_000}),
        ));
        assert_eq!(
            index
                .get(&json!({"messageId":"message"}))
                .unwrap()
                .first_token_ms,
            None
        );
    }

    #[test]
    fn kimi_request_metadata_does_not_leak_across_branch_switches_or_steps() {
        let mut index = RequestIndex::default();
        start(&mut index);
        index.observe(&json!({"type":"agent.switched","branch":"fork"}));
        index.observe(&loop_event(
            1_700_000_002_000,
            json!({"type":"step.end","uuid":"step","messageId":"message"}),
        ));
        let meta = json!({"messageId":"message","model":{"model":"agent-loop"}});
        assert_eq!(index.model(&meta), None);
        assert_eq!(index.get(&meta).unwrap().latency_ms, 0);
    }
}
