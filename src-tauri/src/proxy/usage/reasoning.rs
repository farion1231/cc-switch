//! Read explicit reasoning settings while respecting Claude's thinking switch.

use serde_json::Value;

pub(crate) fn reasoning_effort(body: &Value) -> Option<String> {
    match body.pointer("/thinking/type").and_then(Value::as_str) {
        Some("disabled") => return Some("none".into()),
        // Claude can send an effort preference even when thinking is off.
        None if body.get("output_config").is_some()
            && !body
                .get("model")
                .and_then(Value::as_str)
                .is_some_and(crate::proxy::thinking_optimizer::adaptive_thinking_is_default) =>
        {
            return Some("none".into());
        }
        _ => {}
    }
    // Codex keeps the session's starting effort at the top level after a mid-session switch.
    if let Some(effort) = crate::proxy::providers::codex_configuration_update_effort(body) {
        return Some(effort.trim().to_ascii_lowercase());
    }
    [
        "/reasoning/effort",
        "/reasoning_effort",
        "/output_config/effort",
        "/generationConfig/thinkingConfig/thinkingLevel",
        "/generation_config/thinking_config/thinking_level",
    ]
    .iter()
    .filter_map(|path| body.pointer(path).and_then(Value::as_str))
    .map(str::trim)
    .find(|effort| !effort.is_empty())
    .map(str::to_ascii_lowercase)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn reads_explicit_reasoning_effort_across_request_formats() {
        for (body, expected) in [
            (json!({"reasoning": {"effort": "xhigh"}}), "xhigh"),
            (json!({"reasoning_effort": "none"}), "none"),
            (
                json!({"thinking": {"type": "adaptive"}, "output_config": {"effort": "max"}}),
                "max",
            ),
            (
                json!({"generationConfig": {"thinkingConfig": {"thinkingLevel": "HIGH"}}}),
                "high",
            ),
            (
                json!({"generation_config": {"thinking_config": {"thinking_level": "low"}}}),
                "low",
            ),
            (
                json!({"reasoning": {"effort": " "}, "reasoning_effort": " high "}),
                "high",
            ),
        ] {
            assert_eq!(reasoning_effort(&body).as_deref(), Some(expected));
        }
    }

    #[test]
    fn respects_claude_thinking_state_before_reading_effort() {
        for (body, expected) in [
            (
                json!({"thinking": {"type": "disabled"}, "output_config": {"effort": "high"}}),
                Some("none"),
            ),
            (json!({"output_config": {"effort": "medium"}}), Some("none")),
            (
                json!({"model": "claude-opus-4-6", "output_config": {"effort": "high"}}),
                Some("none"),
            ),
            (
                json!({"model": "claude-sonnet-5", "output_config": {"effort": "high"}}),
                Some("high"),
            ),
            (
                json!({"model": "claude-sonnet-5", "thinking": {"type": "disabled"}, "output_config": {"effort": "high"}}),
                Some("none"),
            ),
            (
                json!({"thinking": {"type": "enabled", "budget_tokens": 8192}, "output_config": {"effort": "medium"}}),
                Some("medium"),
            ),
            (
                json!({"thinking": {"type": "adaptive"}, "output_config": {"effort": "max"}}),
                Some("max"),
            ),
            (json!({"thinking": {"type": "disabled"}}), Some("none")),
            (json!({"model": "claude-sonnet-5"}), None),
        ] {
            assert_eq!(reasoning_effort(&body).as_deref(), expected, "{body}");
        }
    }

    /// Codex 中途切换档位只追加 `configuration_update`，顶层仍是会话起始档位（#11005）。
    #[test]
    fn codex_mid_session_updates_override_the_starting_effort() {
        let update =
            |effort: &str| json!({"type": "configuration_update", "reasoning": {"effort": effort}});
        let user = json!({"type": "message", "role": "user", "content": "hi"});
        for (input, expected) in [
            (json!([user, update("high"), user]), "high"),
            (json!([update("high"), user, update("LOW"), user]), "low"),
            (json!([update("none"), user]), "none"),
            (json!([update("high"), update(" "), user]), "high"),
            (
                json!([update(""), {"type": "configuration_update"}]),
                "medium",
            ),
            // 只认更新条目，别的条目带 reasoning 不算。
            (
                json!([{"type": "message", "reasoning": {"effort": "high"}}]),
                "medium",
            ),
            (json!([user]), "medium"),
            (json!("hi"), "medium"),
        ] {
            let body = json!({"reasoning": {"effort": "medium"}, "input": input});
            assert_eq!(reasoning_effort(&body).as_deref(), Some(expected), "{body}");
        }
        let body = json!({"input": [update("high")]});
        assert_eq!(reasoning_effort(&body).as_deref(), Some("high"));
    }

    #[test]
    fn does_not_infer_reasoning_effort_from_model_or_token_budget() {
        for body in [
            json!({"model": "gpt-5"}),
            json!({"thinking": {"type": "enabled", "budget_tokens": 8192}}),
            json!({"reasoning": {"effort": null}}),
            json!({"reasoning_effort": 123}),
        ] {
            assert_eq!(reasoning_effort(&body), None);
        }
    }
}
