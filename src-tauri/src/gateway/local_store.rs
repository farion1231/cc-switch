//! 本机网关令牌明文存储。
//!
//! 明文只保存在 `~/.cc-switch/gateway-local.json`，权限 0600；数据库保存摘要。
//! 文件不参与 WebDAV/S3 同步，也不随配置数据库一起复制到其他设备。

use crate::config::{atomic_write_private, get_app_config_dir};
use crate::database::Database;
use crate::error::AppError;
use crate::gateway::auth::{generate_token, hash_token, token_prefix};
use crate::gateway::types::GatewayKey;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::PathBuf;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GatewayLocalFile {
    #[serde(default)]
    pub agents: BTreeMap<String, String>,
}

pub fn local_file_path() -> PathBuf {
    get_app_config_dir().join("gateway-local.json")
}

pub fn read_local_tokens() -> Result<GatewayLocalFile, AppError> {
    let path = local_file_path();
    if !path.exists() {
        return Ok(GatewayLocalFile::default());
    }
    let bytes = std::fs::read(&path).map_err(|error| AppError::io(&path, error))?;
    serde_json::from_slice(&bytes)
        .map_err(|error| AppError::Config(format!("网关本地令牌文件无法解析: {error}")))
}

pub fn write_local_tokens(file: &GatewayLocalFile) -> Result<(), AppError> {
    let path = local_file_path();
    let bytes = serde_json::to_vec_pretty(file)
        .map_err(|error| AppError::Config(format!("网关本地令牌序列化失败: {error}")))?;
    atomic_write_private(&path, &bytes)
}

/// 给某个 Agent 取现有明文令牌；没有就生成、保存摘要并把明文写入本机文件。
///
/// 数据库写入失败时不返回明文，避免客户端拿到一个无法通过网关校验的令牌。
pub fn ensure_agent_token(db: &Database, agent_id: &str) -> Result<String, AppError> {
    let mut file = read_local_tokens()?;
    if let Some(token) = file.agents.get(agent_id).filter(|token| !token.is_empty()) {
        // 确认本机文件与库里的有效摘要一致；不一致时按本机文件为准重建摘要。
        if let Some(key) = crate::gateway::auth::verify_token(db, token)? {
            if key.agent_id == agent_id {
                return Ok(token.clone());
            }
        }
        let key = GatewayKey {
            id: format!("gwkey-{agent_id}-{}", chrono::Utc::now().timestamp_millis()),
            agent_id: agent_id.to_string(),
            token_hash: hash_token(token),
            token_prefix: token_prefix(token),
            created_at: chrono::Utc::now().timestamp(),
            last_used_at: None,
            revoked_at: None,
        };
        db.gateway_replace_key(&key)?;
        return Ok(token.clone());
    }

    let token = generate_token(agent_id);
    let key = GatewayKey {
        id: format!("gwkey-{agent_id}-{}", chrono::Utc::now().timestamp_millis()),
        agent_id: agent_id.to_string(),
        token_hash: hash_token(&token),
        token_prefix: token_prefix(&token),
        created_at: chrono::Utc::now().timestamp(),
        last_used_at: None,
        revoked_at: None,
    };
    db.gateway_replace_key(&key)?;
    file.agents.insert(agent_id.to_string(), token.clone());
    write_local_tokens(&file)?;
    Ok(token)
}

/// 轮换令牌：撤销旧摘要、生成新令牌并覆盖本机明文。
pub fn rotate_agent_token(db: &Database, agent_id: &str) -> Result<String, AppError> {
    let token = generate_token(agent_id);
    let key = GatewayKey {
        id: format!(
            "gwkey-{agent_id}-rot-{}",
            chrono::Utc::now().timestamp_millis()
        ),
        agent_id: agent_id.to_string(),
        token_hash: hash_token(&token),
        token_prefix: token_prefix(&token),
        created_at: chrono::Utc::now().timestamp(),
        last_used_at: None,
        revoked_at: None,
    };
    db.gateway_replace_key(&key)?;
    let mut file = read_local_tokens()?;
    file.agents.insert(agent_id.to_string(), token.clone());
    write_local_tokens(&file)?;
    Ok(token)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gateway::auth::verify_token;
    use crate::test_support::TestHome;
    use serial_test::serial;

    #[test]
    #[serial]
    fn token_is_persisted_privately_and_verified() {
        let _home = TestHome::new();
        let db = Database::memory().unwrap();
        let token = ensure_agent_token(&db, "claude").unwrap();
        assert!(token.starts_with("ccs_gw_claude_"));
        assert!(verify_token(&db, &token).unwrap().is_some());
        let path = local_file_path();
        assert!(path.exists());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }
        let again = ensure_agent_token(&db, "claude").unwrap();
        assert_eq!(token, again, "重复接入不能换掉现有令牌");
    }

    #[test]
    #[serial]
    fn rotation_revokes_the_old_token_and_updates_the_file() {
        let _home = TestHome::new();
        let db = Database::memory().unwrap();
        let old = ensure_agent_token(&db, "codex").unwrap();
        let new = rotate_agent_token(&db, "codex").unwrap();
        assert_ne!(old, new);
        assert!(verify_token(&db, &old).unwrap().is_none());
        assert!(verify_token(&db, &new).unwrap().is_some());
        assert_eq!(read_local_tokens().unwrap().agents.get("codex"), Some(&new));
    }
}
