use super::codex_oauth::{is_transient_token_error, CodexOAuthState};
use crate::proxy::providers::codex_oauth_auth::{
    CodexOAuthError, CODEX_OAUTH_CLIENT_VERSION, CODEX_OAUTH_ORIGINATOR,
};
use crate::proxy::sse::{split_sse_lines, strip_sse_field, SseBuffer};
use serde_json::{json, Value};
use std::time::Duration;

#[derive(Debug, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Probe {
    Available,
    Capacity,
    PolicyCapacity,
    Quota,
    Rate,
    Auth,
    Network,
    Rejected,
    Unknown,
}

fn token_failure(error: &CodexOAuthError) -> Probe {
    if is_transient_token_error(error) {
        Probe::Network
    } else {
        Probe::Auth
    }
}

// Never log the upstream body, OAuth errors, account identifiers or headers.
fn unknown(status: u16, stage: &'static str) -> Probe {
    log::debug!("[CodexProbe] inconclusive result: status={status}, stage={stage}");
    Probe::Unknown
}

fn failure(status: u16, body: &Value) -> Probe {
    if matches!(status, 401 | 403) {
        return Probe::Auth;
    }
    let error = body
        .pointer("/response/error")
        .or_else(|| body.get("error"))
        .or_else(|| body.get("detail"))
        .unwrap_or(body);
    let text = ["code", "type", "message"]
        .iter()
        .filter_map(|key| error.get(*key)?.as_str())
        .chain(error.as_str())
        .collect::<Vec<_>>()
        .join(" ")
        .to_ascii_lowercase();
    if text.contains("usage_limit_reached")
        || text.contains("usage limit")
        || text.contains("insufficient_quota")
    {
        Probe::Quota
    } else if text.contains("policy_capacity_unavailable")
        || text.contains("policy-restricted capacity")
    {
        Probe::PolicyCapacity
    } else if text.contains("at capacity")
        || text.contains("server_is_overloaded")
        || text.contains("capacity_exceeded")
        || text.contains("capacity_limit")
        || text.contains("capacity_unavailable")
        || text.contains("no available capacity")
    {
        Probe::Capacity
    } else if text.contains("invalid_token") || text.contains("token_expired") {
        Probe::Auth
    } else if status == 429 || text.contains("rate_limit") {
        Probe::Rate
    } else if matches!(status, 400 | 422)
        || text.contains("model_not_found")
        || text.contains("unsupported_model")
        || (text.contains("model") && text.contains("not supported"))
    {
        Probe::Rejected
    } else {
        unknown(status, "unclassified_error")
    }
}

fn event(block: &str) -> Option<Probe> {
    let data = split_sse_lines(block)
        .into_iter()
        .filter_map(|line| strip_sse_field(line, "data"))
        .collect::<Vec<_>>()
        .join("\n");
    let body: Value = serde_json::from_str(&data).ok()?;
    match body["type"].as_str() {
        Some("response.completed")
            if body["response"]["status"] == "completed" && body["response"]["error"].is_null() =>
        {
            Some(Probe::Available)
        }
        Some("error" | "response.failed" | "response.incomplete" | "response.completed") => {
            Some(failure(200, &body))
        }
        _ if !body["error"].is_null() => Some(failure(200, &body)),
        _ => None,
    }
}

async fn read_probe(mut response: reqwest::Response) -> reqwest::Result<Probe> {
    let status = response.status();
    let mut stream = SseBuffer::new();
    let mut raw = Vec::new();
    let mut size = 0;
    while let Some(chunk) = response.chunk().await? {
        size += chunk.len();
        if size > 256 * 1024 {
            return Ok(unknown(status.as_u16(), "response_too_large"));
        }
        if !status.is_success() {
            raw.extend_from_slice(&chunk);
            continue;
        }
        stream.push_bytes(&chunk);
        while let Some(block) = stream.next_block() {
            if let Some(result) = event(block) {
                return Ok(result);
            }
        }
    }
    if status.is_success() {
        let tail = stream.pending();
        return Ok(
            event(tail).unwrap_or_else(|| match serde_json::from_str::<Value>(tail) {
                Ok(body) => failure(status.as_u16(), &body),
                Err(_) => unknown(status.as_u16(), "no_terminal_event"),
            }),
        );
    }
    let body = serde_json::from_slice(&raw)
        .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&raw).into_owned()));
    Ok(failure(status.as_u16(), &body))
}

#[tauri::command(rename_all = "camelCase")]
pub async fn check_codex_capacity(
    account_id: String,
    model: String,
    state: tauri::State<'_, CodexOAuthState>,
) -> Result<Probe, String> {
    let model = model.trim();
    if account_id.trim().is_empty() || model.is_empty() || model.len() > 128 {
        return Err("Missing account or invalid model".into());
    }
    let manager = &state.0;
    let Ok(account) = manager.chatgpt_account_id_for_account(&account_id).await else {
        return Ok(Probe::Auth);
    };
    let token = match manager.get_valid_token_for_account(&account_id).await {
        Ok(token) => token,
        Err(error) => return Ok(token_failure(&error)),
    };
    let request = probe_request(&crate::proxy::http_client::get(), &token, &account, model);
    Ok(match request.send().await {
        Ok(response) => read_probe(response).await.unwrap_or(Probe::Network),
        Err(_) => Probe::Network,
    })
}

fn probe_request(
    client: &reqwest::Client,
    token: &str,
    account: &str,
    model: &str,
) -> reqwest::RequestBuilder {
    // Direct request: no provider routing, failover or default-account fallback.
    client
        .post("https://chatgpt.com/backend-api/codex/responses")
        .bearer_auth(token)
        .header("chatgpt-account-id", account)
        .header("originator", CODEX_OAUTH_ORIGINATOR)
        .header("version", CODEX_OAUTH_CLIENT_VERSION)
        .header("accept", "text/event-stream")
        .timeout(Duration::from_secs(20))
        .json(&json!({
            "model": model,
            "store": false,
            "stream": true,
            "tools": [],
            "parallel_tool_calls": true,
            "include": ["reasoning.encrypted_content"],
            "instructions": "Reply only OK.",
            "input": [{"type":"message","role":"user","content":[{"type":"input_text","text":"OK"}]}]
        }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn distinguishes_reauthentication_from_transient_token_errors() {
        use CodexOAuthError::*;
        for error in [
            RefreshTokenInvalid,
            AccountUnavailable("test".into()),
            AccountNotFound("test".into()),
        ] {
            assert_eq!(token_failure(&error), Probe::Auth);
        }
        for error in [
            NetworkError("test".into()),
            TokenFetchFailed("test".into()),
            IoError("test".into()),
        ] {
            assert_eq!(token_failure(&error), Probe::Network);
        }
    }

    #[test]
    fn builds_direct_codex_request_for_selected_account() {
        let client = reqwest::Client::new();
        let req = probe_request(&client, "test", "chosen", "test-model")
            .build()
            .unwrap();
        assert_eq!(
            req.url().as_str(),
            "https://chatgpt.com/backend-api/codex/responses"
        );
        assert_eq!(req.headers()["chatgpt-account-id"], "chosen");
        assert_eq!(req.headers()["authorization"], "Bearer test");
        assert_eq!(req.headers()["accept"], "text/event-stream");
        let body: Value = serde_json::from_slice(req.body().unwrap().as_bytes().unwrap()).unwrap();
        assert_eq!(body["model"], "test-model");
        assert_eq!(body["stream"], true);
        assert_eq!(body["store"], false);
        assert_eq!(body["tools"], json!([]));
        assert_eq!(body["parallel_tool_calls"], true);
        assert_eq!(body["include"], json!(["reasoning.encrypted_content"]));
        assert_eq!(body["input"][0]["role"], "user");
        assert!(!body["instructions"].as_str().unwrap().is_empty());
    }

    #[test]
    fn distinguishes_limits() {
        let busy = json!({"error":{"message":"Model is at capacity"}});
        assert_eq!(failure(429, &busy), Probe::Capacity);
        assert_eq!(failure(403, &busy), Probe::Auth);
        assert_eq!(failure(429, &Value::Null), Probe::Rate);
        assert_eq!(failure(503, &Value::Null), Probe::Unknown);
        assert_eq!(failure(400, &Value::Null), Probe::Rejected);
        assert_eq!(
            failure(404, &json!({"error":{"code":"model_not_found"}})),
            Probe::Rejected
        );
        let overload = json!({"error":{"code":"server_is_overloaded"}});
        assert_eq!(failure(503, &overload), Probe::Capacity);
        let policy = json!({"code":"policy_capacity_unavailable"});
        assert_eq!(failure(429, &policy), Probe::PolicyCapacity);
        let quota = json!({"detail":{"code":"usage_limit_reached"}});
        assert_eq!(failure(429, &quota), Probe::Quota);
    }

    #[test]
    fn waits_for_terminal_event() {
        assert_eq!(event(r#"data: {"type":"response.created"}"#), None);
        assert_eq!(event("data: [DONE]"), None);
        let failed =
            r#"data: {"type":"response.failed","response":{"error":{"code":"capacity_exceeded"}}}"#;
        assert_eq!(event(failed), Some(Probe::Capacity));
        let done = r#"data: {"type":"response.completed","response":{"status":"completed"}}"#;
        assert_eq!(event(done), Some(Probe::Available));
    }
}
