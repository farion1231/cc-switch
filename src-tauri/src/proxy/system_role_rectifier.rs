//! 中途 system 角色整流器（#8103）
//!
//! Claude Code / Desktop 每轮会在 `messages` 数组中途追加 `role: system` 条目。
//! Anthropic Messages 原生格式逐字节透传，而部分上游只接受 `user` / `assistant`，
//! 会用 400 拒收（`Invalid input at messages.N.role`、`Invalid discriminator value.
//! Expected 'user' | 'assistant' at messages.N.role`）。只有收到这类报错、并且请求体
//! 第 N 条确实是中途的 `system` 消息时才改写并重试一次；原生支持中途 system 的上游
//! 以及其他任何请求都保持逐字节不变。

use serde_json::Value;

use super::providers::transform::demote_mid_conversation_system_messages;

/// 从上游报错里找出被拒的 `messages.N.role` 下标（也认 `messages[N].role`）。
fn rejected_message_index(error_message: &str) -> Option<usize> {
    let lower = error_message.to_ascii_lowercase();
    let bytes = lower.as_bytes();
    let mut search_from = 0usize;
    while let Some(found) = lower[search_from..].find("messages") {
        let start = search_from + found;
        search_from = start + "messages".len();
        if start > 0 && matches!(bytes[start - 1], b'a'..=b'z' | b'0'..=b'9' | b'_') {
            continue;
        }
        let Some(rest) = lower.get(search_from..) else {
            continue;
        };
        let (digits, after) = if let Some(rest) = rest.strip_prefix('.') {
            let len = rest.bytes().take_while(u8::is_ascii_digit).count();
            (&rest[..len], &rest[len..])
        } else if let Some(rest) = rest.strip_prefix('[') {
            let Some(end) = rest.find(']') else {
                continue;
            };
            let digits = &rest[..end];
            if !digits.bytes().all(|b| b.is_ascii_digit()) {
                continue;
            }
            (digits, &rest[end + 1..])
        } else {
            continue;
        };
        if digits.is_empty() || !after.starts_with(".role") {
            continue;
        }
        if let Ok(index) = digits.parse::<usize>() {
            return Some(index);
        }
    }
    None
}

/// 收到 `messages.N.role` 拒收报错时，若请求体第 N 条确实是中途（领头连续 system
/// 之后）的 `system` 消息，就把中途 system 原位改成 `user` 并返回该下标；其他情况
/// 返回 `None`，请求体不动。
pub(crate) fn rectify_rejected_mid_conversation_system(
    error_message: Option<&str>,
    body: &mut Value,
) -> Option<usize> {
    let index = rejected_message_index(error_message?)?;
    {
        let messages = body.get("messages").and_then(Value::as_array)?;
        let leading = messages
            .iter()
            .take_while(|message| message.get("role").and_then(Value::as_str) == Some("system"))
            .count();
        // 领头的 system 是合法前缀，不算中途；被拒的下标必须指向其后的 system。
        if index < leading {
            return None;
        }
        let rejected = messages.get(index)?;
        if rejected.get("role").and_then(Value::as_str) != Some("system") {
            return None;
        }
    }
    demote_mid_conversation_system_messages(body);
    Some(index)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn rejected_message_index_extracts_the_indexed_role_field() {
        for (message, expected) in [
            ("Invalid input at messages.1.role", Some(1)),
            (
                "Invalid discriminator value. Expected 'user' | 'assistant' at messages.12.role",
                Some(12),
            ),
            (
                "messages.3.role: Input should be 'user' or 'assistant'",
                Some(3),
            ),
            ("MESSAGES.0.ROLE: bad role", Some(0)),
            (
                "messages[7].role: Input should be 'user' or 'assistant'",
                Some(7),
            ),
        ] {
            assert_eq!(rejected_message_index(message), expected, "{message}");
        }
    }

    #[test]
    fn rejected_message_index_ignores_unrelated_messages_errors() {
        for message in [
            "messages.1.content.0: Invalid `signature` in `thinking` block",
            "Invalid input at messages.role",
            "Invalid input at messages.1",
            "tool_messages.1.role must be user",
            "Invalid input at messages.999999999999999999999999999999.role",
        ] {
            assert_eq!(rejected_message_index(message), None, "{message}");
        }
    }

    fn body_with_mid_system() -> Value {
        json!({
            "model": "claude-sonnet-4-5",
            "messages": [
                { "role": "system", "content": "leading" },
                { "role": "user", "content": "hi" },
                { "role": "assistant", "content": "hello" },
                { "role": "system", "content": "mid" },
                { "role": "user", "content": "go on" }
            ]
        })
    }

    fn roles(body: &Value) -> Vec<&str> {
        body["messages"]
            .as_array()
            .unwrap()
            .iter()
            .map(|message| message["role"].as_str().unwrap())
            .collect()
    }

    #[test]
    fn rectifies_only_when_the_rejected_index_is_a_mid_conversation_system() {
        const ERROR: &str = "Invalid input at messages.3.role";

        // 被拒的下标确实指向中途 system：原位改成 user，领头 system 保留。
        let mut body = body_with_mid_system();
        assert_eq!(
            rectify_rejected_mid_conversation_system(Some(ERROR), &mut body),
            Some(3)
        );
        assert_eq!(
            roles(&body),
            ["system", "user", "assistant", "user", "user"]
        );
        assert_eq!(body["messages"][3]["content"], "mid");

        // 下标不是 system、是领头 system、越界、或没有 messages：原样不动。
        for (case, message, mut body) in [
            (
                "index_is_user",
                "Invalid input at messages.1.role",
                body_with_mid_system(),
            ),
            (
                "index_is_assistant",
                "Invalid input at messages.2.role",
                body_with_mid_system(),
            ),
            (
                "leading_system_is_valid",
                "Invalid input at messages.0.role",
                body_with_mid_system(),
            ),
            (
                "index_out_of_range",
                "Invalid input at messages.9.role",
                body_with_mid_system(),
            ),
            (
                "no_messages_array",
                "Invalid input at messages.0.role",
                json!({ "input": [] }),
            ),
            (
                "no_mid_system",
                "Invalid input at messages.1.role",
                json!({
                    "messages": [
                        { "role": "user", "content": "hi" },
                        { "role": "assistant", "content": "yo" }
                    ]
                }),
            ),
        ] {
            let original = body.clone();
            assert_eq!(
                rectify_rejected_mid_conversation_system(Some(message), &mut body),
                None,
                "{case}"
            );
            assert_eq!(body, original, "{case}");
        }

        // 没有报错信息：不改写。
        let mut body = body_with_mid_system();
        let original = body.clone();
        assert_eq!(
            rectify_rejected_mid_conversation_system(None, &mut body),
            None
        );
        assert_eq!(body, original);
    }

    #[test]
    fn empty_system_entries_are_dropped_only_on_the_rectified_retry() {
        let mut body = json!({
            "model": "claude-sonnet-4-5",
            "messages": [
                { "role": "user", "content": "hi" },
                { "role": "system", "content": "" },
                { "role": "system", "content": "keep me" },
                { "role": "user", "content": "go on" }
            ]
        });
        assert_eq!(
            rectify_rejected_mid_conversation_system(
                Some(
                    "Invalid discriminator value. Expected 'user' | 'assistant' at messages.1.role"
                ),
                &mut body
            ),
            Some(1)
        );
        let messages = body["messages"].as_array().unwrap();
        assert_eq!(messages.len(), 3);
        assert_eq!(messages[1]["role"], "user");
        assert_eq!(messages[1]["content"], "keep me");
    }
}
