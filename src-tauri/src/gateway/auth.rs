//! 本机网关令牌：生成、摘要、校验与轮换。
//!
//! 数据库只保存令牌摘要和前缀；明文只保留在设备本地的 `gateway-local.json`（0600）。
//! 校验按摘要匹配，不把客户端令牌写进日志。

use crate::database::Database;
use crate::error::AppError;
use crate::gateway::types::GatewayKey;

pub const TOKEN_PREFIX: &str = "ccs_gw_";

pub fn generate_token(agent_id: &str) -> String {
    let first = uuid::Uuid::new_v4().simple().to_string();
    let second = uuid::Uuid::new_v4().simple().to_string();
    format!("{TOKEN_PREFIX}{agent_id}_{first}{second}")
}

pub fn hash_token(token: &str) -> String {
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(token.as_bytes());
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

pub fn token_prefix(token: &str) -> String {
    token.chars().take(24).collect()
}

/// 校验一个交给网关的明文令牌，返回它属于哪个 Agent。
///
/// 摘要比较是常量时间；撤销的键不匹配。令牌不能串用：未撤销键摘要是唯一映射。
pub fn verify_token(db: &Database, token: &str) -> Result<Option<GatewayKey>, AppError> {
    let token = token.trim();
    if token.is_empty() {
        return Ok(None);
    }
    let digest = hash_token(token);
    let key = db.gateway_find_active_key(&digest)?;
    match key {
        Some(key) => {
            use subtle::ConstantTimeEq;
            if key
                .token_hash
                .as_bytes()
                .ct_eq(digest.as_bytes())
                .unwrap_u8()
                == 1
            {
                Ok(Some(key))
            } else {
                Ok(None)
            }
        }
        None => Ok(None),
    }
}

/// 从三个兼容的认证头里提取令牌。`Authorization` 优先，其次 `x-api-key`，再次
/// `x-goog-api-key`。解析失败的头视为没有令牌。
pub fn extract_bearer_token(headers: &axum::http::HeaderMap) -> Option<String> {
    if let Some(value) = headers.get(axum::http::header::AUTHORIZATION) {
        if let Ok(text) = value.to_str() {
            let token = text
                .strip_prefix("Bearer ")
                .or_else(|| text.strip_prefix("bearer "))
                .unwrap_or(text)
                .trim();
            if !token.is_empty() {
                return Some(token.to_string());
            }
        }
    }
    for name in ["x-api-key", "x-goog-api-key"] {
        if let Some(value) = headers.get(name) {
            if let Ok(text) = value.to_str() {
                let token = text.trim();
                if !token.is_empty() {
                    return Some(token.to_string());
                }
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gateway::types::GatewayKey;

    fn add_key(db: &Database, agent: &str, token: &str) -> GatewayKey {
        let key = GatewayKey {
            id: format!("key-{agent}"),
            agent_id: agent.into(),
            token_hash: hash_token(token),
            token_prefix: token_prefix(token),
            created_at: 1,
            last_used_at: None,
            revoked_at: None,
        };
        db.gateway_upsert_key(&key).unwrap();
        key
    }

    #[test]
    fn generated_tokens_are_bound_to_agent_and_not_equal() {
        let a = generate_token("claude");
        let b = generate_token("claude");
        assert!(a.starts_with("ccs_gw_claude_"));
        assert_ne!(a, b);
    }

    #[test]
    fn verify_accepts_only_the_exact_active_token() {
        let db = Database::memory().unwrap();
        add_key(&db, "claude", "ccs_gw_claude_alpha");
        assert!(verify_token(&db, "ccs_gw_claude_alpha").unwrap().is_some());
        assert!(verify_token(&db, "ccs_gw_claude_beta").unwrap().is_none());
        assert!(verify_token(&db, "").unwrap().is_none());
    }

    #[test]
    fn revoked_token_is_rejected() {
        let db = Database::memory().unwrap();
        let mut key = add_key(&db, "codex", "ccs_gw_codex_old");
        key.revoked_at = Some(2);
        db.gateway_upsert_key(&key).unwrap();
        assert!(verify_token(&db, "ccs_gw_codex_old").unwrap().is_none());
    }

    #[test]
    fn rotating_a_key_revokes_old_and_keeps_agent_isolated() {
        let db = Database::memory().unwrap();
        add_key(&db, "claude", "ccs_gw_claude_old");
        add_key(&db, "codex", "ccs_gw_codex_keep");
        let new_key = GatewayKey {
            id: "key-claude-new".into(),
            agent_id: "claude".into(),
            token_hash: hash_token("ccs_gw_claude_new"),
            token_prefix: token_prefix("ccs_gw_claude_new"),
            created_at: 5,
            last_used_at: None,
            revoked_at: None,
        };
        db.gateway_replace_key(&new_key).unwrap();
        assert!(verify_token(&db, "ccs_gw_claude_old").unwrap().is_none());
        let current = verify_token(&db, "ccs_gw_claude_new").unwrap().unwrap();
        assert_eq!(current.agent_id, "claude");
        assert!(verify_token(&db, "ccs_gw_codex_keep").unwrap().is_some());
    }

    #[test]
    fn header_extraction_prefers_authorization_and_accepts_all_three() {
        use axum::http::{HeaderMap, HeaderValue};
        let mut headers = HeaderMap::new();
        headers.insert(
            "authorization",
            HeaderValue::from_static("Bearer ccs_gw_claude_x"),
        );
        headers.insert("x-api-key", HeaderValue::from_static("other"));
        assert_eq!(
            extract_bearer_token(&headers).as_deref(),
            Some("ccs_gw_claude_x")
        );
        let mut headers = HeaderMap::new();
        headers.insert("x-goog-api-key", HeaderValue::from_static("gemini-key"));
        assert_eq!(
            extract_bearer_token(&headers).as_deref(),
            Some("gemini-key")
        );
        assert!(extract_bearer_token(&HeaderMap::new()).is_none());
    }
}
