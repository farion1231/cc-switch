//! Append configured instructions to a fresh outbound request after protocol conversion.
use serde_json::{json, Value};

pub fn append_system_prompt(body: &mut Value, protocol: &str, text: &str) -> Result<bool, String> {
    if text.trim().is_empty() {
        return Ok(false);
    }
    let object = body.as_object_mut().ok_or("请求体必须是 JSON 对象")?;
    match protocol {
        "chat" => {
            let messages = object
                .get_mut("messages")
                .and_then(Value::as_array_mut)
                .ok_or("Chat Completions 的 messages 必须是数组")?;
            if let Some(message) = messages.iter_mut().rev().find(|m| {
                matches!(
                    m.get("role").and_then(Value::as_str),
                    Some("system" | "developer")
                )
            }) {
                let content = message
                    .as_object_mut()
                    .ok_or("系统消息必须是对象")?
                    .entry("content")
                    .or_insert(Value::Null);
                append_text(content, text, "系统消息 content")?;
            } else {
                messages.insert(0, json!({"role":"system", "content":text}));
            }
        }
        "responses" => {
            let instructions = object.entry("instructions").or_insert(Value::Null);
            match instructions {
                Value::String(_) | Value::Null => append_text(instructions, text, "instructions")?,
                _ => return Err("Responses 的 instructions 必须是字符串或 null".into()),
            }
        }
        "anthropic" => {
            append_text(
                object.entry("system").or_insert(Value::Null),
                text,
                "system",
            )?;
        }
        _ => return Ok(false),
    }
    Ok(true)
}

fn append_text(value: &mut Value, text: &str, label: &str) -> Result<(), String> {
    match value {
        Value::Null => *value = Value::String(text.into()),
        Value::String(existing) => {
            if !existing.is_empty() {
                existing.push_str("\n\n");
            }
            existing.push_str(text);
        }
        Value::Array(blocks) => blocks.push(json!({"type":"text", "text":text})),
        _ => return Err(format!("{label} 必须是字符串、内容块数组或 null")),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn local_relay_append_chat_preserves_developer_and_tools() {
        let mut body = json!({"messages":[{"role":"system","content":"original"},
            {"role":"developer","content":"developer"},{"role":"user","content":"hello"}],
            "tools":[{"type":"function"}],"stream":true});
        append_system_prompt(&mut body, "chat", "added").unwrap();
        assert_eq!(body["messages"][0]["content"], "original");
        assert_eq!(body["messages"][1]["content"], "developer\n\nadded");
        assert_eq!(body["tools"], json!([{"type":"function"}]));
        assert_eq!(body["stream"], true);
    }
    #[test]
    fn local_relay_append_preserves_blocks() {
        for protocol in ["chat", "anthropic"] {
            let block =
                json!({"type":"text","text":"existing","cache_control":{"type":"ephemeral"}});
            let mut body = if protocol == "chat" {
                json!({"messages":[{"role":"system","content":[block.clone()]}]})
            } else {
                json!({"system":[block.clone()]})
            };
            append_system_prompt(&mut body, protocol, "appended").unwrap();
            let blocks = if protocol == "chat" {
                &body["messages"][0]["content"]
            } else {
                &body["system"]
            };
            assert_eq!(blocks[0], block);
            assert_eq!(blocks[1]["text"], "appended");
        }
    }
    #[test]
    fn local_relay_append_creates_missing_instructions() {
        for protocol in ["chat", "responses", "anthropic"] {
            let mut body = json!({"messages":[{"role":"user","content":"hello"}],"input":"hello"});
            append_system_prompt(&mut body, protocol, "append").unwrap();
            let result = match protocol {
                "chat" => &body["messages"][0]["content"],
                "responses" => &body["instructions"],
                _ => &body["system"],
            };
            assert_eq!(result, "append");
        }
    }
    #[test]
    fn local_relay_append_responses_preserves_original() {
        let mut body = json!({"instructions":"original","input":[{"role":"user","content":"hi"}]});
        append_system_prompt(&mut body, "responses", "extra").unwrap();
        assert_eq!(body["instructions"], "original\n\nextra");
        assert_eq!(body["input"][0]["content"], "hi");
    }
    #[test]
    fn local_relay_append_empty_is_exact_noop() {
        let mut body = json!({"system":43});
        let before = body.clone();
        assert!(!append_system_prompt(&mut body, "anthropic", " \n ").unwrap());
        assert_eq!(body, before);
    }
    #[test]
    fn local_relay_append_rejects_invalid_types_without_overwrite() {
        for (protocol, mut body) in [
            ("responses", json!({"instructions":["existing"]})),
            ("anthropic", json!({"system":7})),
            ("chat", json!({"messages":"bad"})),
        ] {
            let before = body.clone();
            assert!(append_system_prompt(&mut body, protocol, "x").is_err());
            assert_eq!(body, before);
        }
    }
    #[test]
    fn local_relay_append_retry_uses_fresh_request() {
        let original = json!({"system":"original"});
        for _ in 0..3 {
            let mut request = original.clone();
            append_system_prompt(&mut request, "anthropic", "append").unwrap();
            assert_eq!(request["system"], "original\n\nappend");
        }
    }
}
