//! ChatGPT workspace（组织）名称查询。
//!
//! 名称不在 id_token 里：claims 里 `organizations[].title` 是另一套组织，ID 对不上
//! `chatgpt_account_id`。Codex 自己也是从 `wham/accounts/check` 取的。

use serde::Deserialize;
use std::collections::HashMap;
use std::time::Duration;

const ACCOUNTS_CHECK_URL: &str = "https://chatgpt.com/backend-api/wham/accounts/check";

#[derive(Deserialize)]
struct AccountsCheckResponse {
    accounts: Vec<WorkspaceEntry>,
}

#[derive(Deserialize)]
struct WorkspaceEntry {
    id: String,
    /// 个人空间没有名称（null）
    #[serde(default)]
    name: Option<String>,
}

/// 这个登录能看到的全部 workspace：`chatgpt_account_id -> 名称`。
pub(crate) async fn fetch_workspace_names(
    token: &str,
    chatgpt_account_id: &str,
) -> Result<HashMap<String, Option<String>>, String> {
    let response = crate::proxy::http_client::get()
        .get(ACCOUNTS_CHECK_URL)
        .header("Authorization", format!("Bearer {token}"))
        .header("User-Agent", "codex-cli")
        .header("Accept", "application/json")
        .header("ChatGPT-Account-Id", chatgpt_account_id)
        .timeout(Duration::from_secs(15))
        .send()
        .await
        .map_err(|e| format!("Network error: {e}"))?;
    let status = response.status();
    if !status.is_success() {
        return Err(format!("HTTP {status}"));
    }
    let body = response
        .bytes()
        .await
        .map_err(|e| format!("Failed to read response: {e}"))?;
    parse_workspace_names(&body)
}

fn parse_workspace_names(body: &[u8]) -> Result<HashMap<String, Option<String>>, String> {
    let parsed: AccountsCheckResponse =
        serde_json::from_slice(body).map_err(|e| format!("Failed to parse response: {e}"))?;
    Ok(parsed
        .accounts
        .into_iter()
        .map(|entry| {
            let name = entry
                .name
                .map(|name| name.trim().to_string())
                .filter(|name| !name.is_empty());
            (entry.id, name)
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_named_and_personal_workspaces() {
        let names = parse_workspace_names(
            br#"{"accounts":[
                {"id":"ws-team","structure":"workspace","plan_type":"team","name":" Acme "},
                {"id":"ws-personal","structure":"personal","plan_type":"pro","name":null},
                {"id":"ws-blank","name":""}
            ],"default_account_id":"ws-team","account_ordering":[]}"#,
        )
        .unwrap();

        assert_eq!(names["ws-team"].as_deref(), Some("Acme"));
        assert_eq!(names["ws-personal"], None);
        assert_eq!(names["ws-blank"], None);
        assert!(parse_workspace_names(b"<html>").is_err());
    }
}
