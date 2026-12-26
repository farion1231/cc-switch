//! Codex OAuth (ChatGPT Plus/Pro) 账号预热服务
//!
//! ChatGPT Plus/Pro 的 5 小时与 7 天额度窗口在满额重置后不会自动计时，
//! 只有发出第一笔有效请求才会开始倒计时。本模块复用 CC Switch 自管的
//! `CodexOAuthManager`（不修改 `~/.codex/auth.json`，不影响当前激活主力号）：
//! 1. 先查询 `wham/usage`，默认跳过已开始计时的账号（防呆，避免白耗额度）
//! 2. 动态拉取该账号当前可用模型列表，优先选择最轻量的 `luna` / `mini` 模型
//! 3. 向 `chatgpt.com/backend-api/codex/responses` 发送极简流式请求（多样化短句）
//! 4. 预热完成后立即重查额度，让卡片与托盘立刻显示倒计时

use crate::proxy::providers::codex_oauth_auth::{
    CodexOAuthError, CodexOAuthManager, CODEX_OAUTH_CLIENT_VERSION, CODEX_OAUTH_ORIGINATOR,
};
use crate::proxy::providers::CHATGPT_CODEX_BASE_URL;
use crate::services::codex_oauth_models::fetch_models_with_token;
use crate::services::model_fetch::FetchedModel;
use crate::services::subscription::{query_codex_quota, CredentialStatus, SubscriptionQuota};
use futures::StreamExt;
use serde::Serialize;
use serde_json::{json, Value};
use std::time::Duration;
use uuid::Uuid;

const WARMUP_REQUEST_TIMEOUT_SECS: u64 = 45;
const FALLBACK_WARMUP_MODEL: &str = "gpt-6-luna";
const ERROR_BODY_MAX_CHARS: usize = 320;
const MAX_SSE_LINE_BYTES: usize = 64 * 1024;

/// 多样化极简短句，避免每次预热发出完全一致的机械探针文本
const WARMUP_PROMPTS: &[&str] = &[
    "Reply with OK.",
    "Say ok.",
    "Confirm ready with OK.",
    "Respond with one word: OK.",
    "Reply briefly with OK.",
];

/// 单账号预热结果状态
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CodexWarmupStatus {
    /// 成功发送极简请求完成预热
    Warmed,
    /// 账号窗口已开始计时，跳过重复预热
    AlreadyWarm,
    /// 预热失败（凭据过期、网络错误或上游拒绝）
    Failed,
}

/// 单个 Codex OAuth 账号的预热结果
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CodexWarmupAccountResult {
    pub account_id: String,
    pub email: String,
    pub status: CodexWarmupStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub quota: Option<SubscriptionQuota>,
}

/// 批量一键预热汇总结果
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CodexWarmupBatchResult {
    pub total: usize,
    pub warmed: usize,
    pub skipped: usize,
    pub failed: usize,
    pub results: Vec<CodexWarmupAccountResult>,
}

/// 从账号可用模型中挑选最轻量的预热模型
pub(crate) fn select_warmup_model(models: &[FetchedModel]) -> String {
    let available: Vec<&str> = models
        .iter()
        .map(|m| m.id.trim())
        .filter(|id| !id.is_empty() && !is_excluded_warmup_model(id))
        .collect();

    for preferred in [
        "gpt-6-luna",
        "gpt-5.6-luna",
        "gpt-5.4-mini",
        "gpt-5.1-codex-mini",
    ] {
        if let Some(found) = available
            .iter()
            .find(|id| id.eq_ignore_ascii_case(preferred))
        {
            return (*found).to_string();
        }
    }

    if let Some(found) = available
        .iter()
        .find(|id| id.to_ascii_lowercase().contains("luna"))
    {
        return (*found).to_string();
    }

    if let Some(found) = available
        .iter()
        .find(|id| id.to_ascii_lowercase().contains("mini"))
    {
        return (*found).to_string();
    }

    if let Some(first) = available.first() {
        return (*first).to_string();
    }

    FALLBACK_WARMUP_MODEL.to_string()
}

fn is_excluded_warmup_model(id: &str) -> bool {
    let lower = id.to_ascii_lowercase();
    lower.contains("auto-review") || lower.contains("reserve")
}

/// 判断查询到的配额是否需要预热：
/// - 只有查询成功且存在至少一个窗口时才能准确判定
/// - 优先检查 5 小时窗口 (`five_hour`)；若缺失则检查首个窗口
/// - 当该窗口使用率为 0 且未开始倒计时 (`resets_at.is_none()`) 时需要预热
pub(crate) fn quota_needs_warmup(quota: &SubscriptionQuota) -> bool {
    if !quota.success || quota.tiers.is_empty() {
        return true;
    }

    let primary = quota
        .tiers
        .iter()
        .find(|tier| tier.name == "five_hour")
        .or_else(|| quota.tiers.first());

    match primary {
        Some(tier) => tier.utilization <= 0.0 && tier.resets_at.is_none(),
        None => true,
    }
}

/// 生成符合 ChatGPT Codex 反代协议契约的极简 Responses API 请求体
pub(crate) fn build_warmup_payload(model: &str, prompt: &str) -> Value {
    json!({
        "model": model,
        "instructions": "Reply briefly.",
        "input": [
            {
                "type": "message",
                "role": "user",
                "content": [
                    {
                        "type": "input_text",
                        "text": prompt
                    }
                ]
            }
        ],
        "tools": [],
        "tool_choice": "auto",
        "parallel_tool_calls": false,
        "reasoning": {
            "effort": "low"
        },
        "store": false,
        "stream": true,
        "include": ["reasoning.encrypted_content"]
    })
}

fn pick_warmup_prompt() -> &'static str {
    let bytes = Uuid::new_v4().into_bytes();
    let idx = (bytes[0] as usize) % WARMUP_PROMPTS.len();
    WARMUP_PROMPTS[idx]
}

/// 批量预热多个账号时的随机错峰抖动（1200ms–2200ms）
pub(crate) fn next_batch_jitter_delay() -> Duration {
    let bytes = Uuid::new_v4().into_bytes();
    let offset_ms = u64::from(u16::from_le_bytes([bytes[0], bytes[1]])) % 1001;
    Duration::from_millis(1200 + offset_ms)
}

/// 解析 SSE `data: ...` 行，若包含上游错误事件则返回错误信息
pub(crate) fn extract_sse_error(line: &str) -> Option<String> {
    let trimmed = line.trim();
    let payload = trimmed.strip_prefix("data:")?.trim();
    if payload.is_empty() || payload == "[DONE]" {
        return None;
    }
    let value: Value = serde_json::from_str(payload).ok()?;
    let event_type = value.get("type").and_then(Value::as_str).unwrap_or("");
    if event_type == "error" || event_type == "response.failed" {
        let message = value
            .pointer("/error/message")
            .or_else(|| value.pointer("/response/error/message"))
            .or_else(|| value.get("message"))
            .and_then(Value::as_str)
            .unwrap_or("Upstream returned error event");
        return Some(truncate_text(message, ERROR_BODY_MAX_CHARS));
    }
    None
}

fn truncate_text(raw: &str, max_chars: usize) -> String {
    if raw.chars().count() <= max_chars {
        raw.to_string()
    } else {
        let mut s: String = raw.chars().take(max_chars).collect();
        s.push_str("...");
        s
    }
}

fn build_warmup_request(
    client: &reqwest::Client,
    token: &str,
    chatgpt_account_id: &str,
    payload: &Value,
) -> reqwest::RequestBuilder {
    let url = format!("{CHATGPT_CODEX_BASE_URL}/responses");
    client
        .post(url)
        .header("Authorization", format!("Bearer {token}"))
        .header("chatgpt-account-id", chatgpt_account_id)
        .header("originator", CODEX_OAUTH_ORIGINATOR)
        .header("version", CODEX_OAUTH_CLIENT_VERSION)
        .header("Accept", "text/event-stream")
        .header("Content-Type", "application/json")
        .timeout(Duration::from_secs(WARMUP_REQUEST_TIMEOUT_SECS))
        .json(payload)
}

/// 向 ChatGPT Codex 反代发送一次极简流式预热请求，并完整消费 SSE 流
async fn send_minimal_warmup_request(
    token: &str,
    chatgpt_account_id: &str,
    model: &str,
) -> Result<(), String> {
    let client = crate::proxy::http_client::get();
    let payload = build_warmup_payload(model, pick_warmup_prompt());

    let response = build_warmup_request(&client, token, chatgpt_account_id, &payload)
        .send()
        .await
        .map_err(|e| format!("Warmup request failed: {e}"))?;

    let status = response.status();
    if !status.is_success() {
        let body = response.text().await.unwrap_or_default();
        return Err(format!(
            "HTTP {status}: {}",
            truncate_text(body.trim(), ERROR_BODY_MAX_CHARS)
        ));
    }

    let mut stream = response.bytes_stream();
    let mut line_buf = String::new();
    while let Some(chunk_res) = stream.next().await {
        let chunk = chunk_res.map_err(|e| format!("Failed to read warmup stream: {e}"))?;
        let text = String::from_utf8_lossy(&chunk);
        for ch in text.chars() {
            if ch == '\n' {
                if let Some(err_msg) = extract_sse_error(&line_buf) {
                    return Err(err_msg);
                }
                line_buf.clear();
            } else if line_buf.len() < MAX_SSE_LINE_BYTES {
                line_buf.push(ch);
            }
        }
    }
    if !line_buf.is_empty() {
        if let Some(err_msg) = extract_sse_error(&line_buf) {
            return Err(err_msg);
        }
    }

    Ok(())
}

fn format_token_error(error: &CodexOAuthError) -> String {
    format!("Codex OAuth token unavailable: {error}")
}

/// 预热单个托管 Codex OAuth 账号
pub async fn warmup_account(
    manager: &CodexOAuthManager,
    account_id: &str,
    email_hint: Option<String>,
    force: bool,
) -> CodexWarmupAccountResult {
    let email = email_hint.unwrap_or_else(|| account_id.to_string());

    let token = match manager.get_valid_token_for_account(account_id).await {
        Ok(t) => t,
        Err(e) => {
            return CodexWarmupAccountResult {
                account_id: account_id.to_string(),
                email,
                status: CodexWarmupStatus::Failed,
                model: None,
                error: Some(format_token_error(&e)),
                quota: None,
            };
        }
    };

    let chatgpt_account_id = match manager.chatgpt_account_id_for_account(account_id).await {
        Ok(id) => id,
        Err(e) => {
            return CodexWarmupAccountResult {
                account_id: account_id.to_string(),
                email,
                status: CodexWarmupStatus::Failed,
                model: None,
                error: Some(e.to_string()),
                quota: None,
            };
        }
    };

    // 1. 先检查当前额度窗口：已过期直接报失败；非强制模式下若已开始计时则跳过
    let before_quota = query_codex_quota(
        &token,
        Some(&chatgpt_account_id),
        "codex_oauth",
        "Codex OAuth access token expired or rejected. Please re-login via cc-switch.",
    )
    .await;

    if let Ok(ref quota) = before_quota {
        if matches!(quota.credential_status, CredentialStatus::Expired) {
            return CodexWarmupAccountResult {
                account_id: account_id.to_string(),
                email,
                status: CodexWarmupStatus::Failed,
                model: None,
                error: quota
                    .error
                    .clone()
                    .or_else(|| Some("Codex OAuth credential expired".to_string())),
                quota: Some(quota.clone()),
            };
        }
        if !force && !quota_needs_warmup(quota) {
            return CodexWarmupAccountResult {
                account_id: account_id.to_string(),
                email,
                status: CodexWarmupStatus::AlreadyWarm,
                model: None,
                error: None,
                quota: Some(quota.clone()),
            };
        }
    }

    // 2. 自动选择当前账号最轻量的可用模型
    let model = match fetch_models_with_token(&token, &chatgpt_account_id).await {
        Ok(models) => select_warmup_model(&models),
        Err(e) => {
            log::debug!(
                "Codex warmup model list fetch failed for {account_id}, using fallback {FALLBACK_WARMUP_MODEL}: {e}"
            );
            FALLBACK_WARMUP_MODEL.to_string()
        }
    };

    // 3. 发送极简预热请求
    if let Err(err) = send_minimal_warmup_request(&token, &chatgpt_account_id, &model).await {
        return CodexWarmupAccountResult {
            account_id: account_id.to_string(),
            email,
            status: CodexWarmupStatus::Failed,
            model: Some(model),
            error: Some(err),
            quota: before_quota.ok(),
        };
    }

    // 4. 预热后立即重查额度，获取已启动的倒计时
    let after_quota = query_codex_quota(
        &token,
        Some(&chatgpt_account_id),
        "codex_oauth",
        "Codex OAuth access token expired or rejected. Please re-login via cc-switch.",
    )
    .await
    .ok()
    .or_else(|| before_quota.ok());

    CodexWarmupAccountResult {
        account_id: account_id.to_string(),
        email,
        status: CodexWarmupStatus::Warmed,
        model: Some(model),
        error: None,
        quota: after_quota,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::subscription::QuotaTier;

    fn make_model(id: &str) -> FetchedModel {
        FetchedModel {
            id: id.to_string(),
            owned_by: Some("Codex".to_string()),
        }
    }

    fn make_quota(tiers: Vec<QuotaTier>) -> SubscriptionQuota {
        SubscriptionQuota {
            tool: "codex_oauth".to_string(),
            credential_status: CredentialStatus::Valid,
            credential_message: None,
            success: true,
            tiers,
            extra_usage: None,
            reset_credits: None,
            credits_balance: None,
            plan_name: Some("Plus".to_string()),
            error: None,
            queried_at: Some(1_700_000_000_000),
        }
    }

    #[test]
    fn select_warmup_model_prefers_lightweight_luna_and_skips_hidden() {
        let models = vec![
            make_model("codex-auto-review"),
            make_model("gpt-reserve"),
            make_model("gpt-6.3-astra"),
            make_model("gpt-6-luna"),
            make_model("gpt-5.6-luna"),
        ];
        assert_eq!(select_warmup_model(&models), "gpt-6-luna");

        let fallback_models = vec![make_model("gpt-6.3-astra"), make_model("gpt-7-mini")];
        assert_eq!(select_warmup_model(&fallback_models), "gpt-7-mini");

        let only_excluded = vec![make_model("codex-auto-review"), make_model("gpt-reserve")];
        assert_eq!(select_warmup_model(&only_excluded), FALLBACK_WARMUP_MODEL);
    }

    #[test]
    fn quota_needs_warmup_only_when_primary_window_unstarted() {
        let unstarted = make_quota(vec![QuotaTier {
            name: "five_hour".to_string(),
            utilization: 0.0,
            resets_at: None,
            pace_window: Default::default(),
            used_value_usd: None,
            max_value_usd: None,
        }]);
        assert!(quota_needs_warmup(&unstarted));

        let started_zero_pct = make_quota(vec![QuotaTier {
            name: "five_hour".to_string(),
            utilization: 0.0,
            resets_at: Some("2026-12-26T07:50:27Z".to_string()),
            pace_window: Default::default(),
            used_value_usd: None,
            max_value_usd: None,
        }]);
        assert!(!quota_needs_warmup(&started_zero_pct));

        let used_window = make_quota(vec![QuotaTier {
            name: "five_hour".to_string(),
            utilization: 12.0,
            resets_at: None,
            pace_window: Default::default(),
            used_value_usd: None,
            max_value_usd: None,
        }]);
        assert!(!quota_needs_warmup(&used_window));
    }

    #[test]
    fn build_warmup_payload_matches_chatgpt_codex_contract() {
        let payload = build_warmup_payload("gpt-6-luna", "Reply with OK.");
        assert_eq!(payload["model"], "gpt-6-luna");
        assert_eq!(payload["store"], false);
        assert_eq!(payload["stream"], true);
        assert_eq!(payload["parallel_tool_calls"], false);
        assert_eq!(payload["reasoning"]["effort"], "low");
        assert_eq!(payload["include"], json!(["reasoning.encrypted_content"]));
        assert!(payload.get("max_output_tokens").is_none());
        assert!(payload.get("temperature").is_none());
        assert!(payload.get("top_p").is_none());
    }

    #[test]
    fn extract_sse_error_detects_upstream_errors() {
        assert_eq!(
            extract_sse_error(r#"data: {"type":"error","error":{"message":"model_not_found"}}"#),
            Some("model_not_found".to_string())
        );
        assert_eq!(
            extract_sse_error(
                r#"data: {"type":"response.failed","response":{"error":{"message":"quota exceeded"}}}"#
            ),
            Some("quota exceeded".to_string())
        );
        assert_eq!(
            extract_sse_error(r#"data: {"type":"response.completed"}"#),
            None
        );
        assert_eq!(extract_sse_error("data: [DONE]"), None);
    }

    #[test]
    fn build_warmup_request_includes_codex_oauth_headers() {
        let payload = build_warmup_payload("gpt-6-luna", "Say ok.");
        let req = build_warmup_request(&reqwest::Client::new(), "tok-1", "acct-1", &payload)
            .build()
            .unwrap();
        assert_eq!(
            req.url().as_str(),
            "https://chatgpt.com/backend-api/codex/responses"
        );
        assert_eq!(req.headers()["authorization"], "Bearer tok-1");
        assert_eq!(req.headers()["chatgpt-account-id"], "acct-1");
        assert_eq!(req.headers()["originator"], CODEX_OAUTH_ORIGINATOR);
        assert_eq!(req.headers()["version"], CODEX_OAUTH_CLIENT_VERSION);
    }
}
