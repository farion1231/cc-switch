use std::collections::HashMap;

use serde::{Deserialize, Serialize};

/// Codex Responses -> Chat Completions 的 reasoning 能力描述。
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
pub struct CodexChatReasoningConfig {
    #[serde(rename = "supportsThinking", skip_serializing_if = "Option::is_none")]
    pub supports_thinking: Option<bool>,
    #[serde(rename = "supportsEffort", skip_serializing_if = "Option::is_none")]
    pub supports_effort: Option<bool>,
    #[serde(rename = "thinkingParam", skip_serializing_if = "Option::is_none")]
    pub thinking_param: Option<String>,
    #[serde(rename = "effortParam", skip_serializing_if = "Option::is_none")]
    pub effort_param: Option<String>,
    #[serde(rename = "effortValueMode", skip_serializing_if = "Option::is_none")]
    pub effort_value_mode: Option<String>,
    /// 声明性字段：标注上游 reasoning 的回传位置（reasoning_content / reasoning /
    /// reasoning_details / think_tags）。当前响应侧 `extract_reasoning_field_text`
    /// 靠穷举字段提取、并不读取本字段；保留作文档说明与未来按格式分发（如 think_tags）的预留。
    #[serde(rename = "outputFormat", skip_serializing_if = "Option::is_none")]
    pub output_format: Option<String>,
    /// 运行时字段（不持久化、不进 meta）：当前请求模型在平台侧声明的合法 effort
    /// 档位，由 resolve 按请求模型从供应商 `settings_config.modelCatalog` 的
    /// `reasoningLevels`（逐模型声明，见 #6228）查表填充。仅 "zen" 值映射消费：
    /// Some → 钳到合法档；None → 不发 effort 字段（模型未收录或为 toggle 型）。
    #[serde(skip)]
    pub effort_levels: Option<Vec<String>>,
}

/// Local proxy request overrides applied after route/protocol transforms.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct LocalProxyRequestOverrides {
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub headers: HashMap<String, String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub body: Option<serde_json::Value>,
}

impl LocalProxyRequestOverrides {
    pub fn is_empty(&self) -> bool {
        self.headers.is_empty() && self.body.is_none()
    }
}

#[cfg(test)]
mod tests {
    use super::{CodexChatReasoningConfig, LocalProxyRequestOverrides};
    use serde_json::json;
    use std::collections::HashMap;

    #[test]
    fn codex_chat_reasoning_config_roundtrips_and_skips_runtime_effort_levels() {
        let cfg = CodexChatReasoningConfig {
            supports_thinking: Some(true),
            supports_effort: Some(true),
            thinking_param: Some("thinking".into()),
            effort_param: Some("reasoning_effort".into()),
            effort_value_mode: Some("zen".into()),
            output_format: Some("reasoning_content".into()),
            effort_levels: Some(vec!["low".into(), "high".into()]),
        };

        let value = serde_json::to_value(&cfg).unwrap();
        assert_eq!(value["supportsThinking"], true);
        assert_eq!(value["supportsEffort"], true);
        assert_eq!(value["thinkingParam"], "thinking");
        assert_eq!(value["effortParam"], "reasoning_effort");
        assert_eq!(value["effortValueMode"], "zen");
        assert_eq!(value["outputFormat"], "reasoning_content");
        assert!(value.get("effort_levels").is_none());
        assert!(value.get("effortLevels").is_none());

        let decoded: CodexChatReasoningConfig = serde_json::from_value(value).unwrap();
        assert_eq!(decoded.supports_thinking, Some(true));
        assert_eq!(decoded.effort_value_mode.as_deref(), Some("zen"));
        assert_eq!(decoded.effort_levels, None);
    }

    #[test]
    fn local_proxy_request_overrides_is_empty_and_omits_empty_fields() {
        let empty = LocalProxyRequestOverrides::default();
        assert!(empty.is_empty());
        assert_eq!(serde_json::to_value(&empty).unwrap(), json!({}));

        let with_header = LocalProxyRequestOverrides {
            headers: HashMap::from([("X-Test".into(), "1".into())]),
            body: None,
        };
        assert!(!with_header.is_empty());
        assert_eq!(
            serde_json::to_value(&with_header).unwrap(),
            json!({ "headers": { "X-Test": "1" } })
        );

        let with_body = LocalProxyRequestOverrides {
            headers: HashMap::new(),
            body: Some(json!({ "temperature": 0.2 })),
        };
        assert!(!with_body.is_empty());
        assert_eq!(
            serde_json::to_value(&with_body).unwrap(),
            json!({ "body": { "temperature": 0.2 } })
        );
    }
}
