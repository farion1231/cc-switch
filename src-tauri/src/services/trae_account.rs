//! Trae 账号管理（API Key 模式，可扩展到真实登录）。
//!
//! Trae 桌面端的具体凭据机制尚未在本机核实，这里先实现「API Key 账号」
//! 的完整管理：把命名账号（端点 + Key + 是否默认）存进 CC Switch 自己的
//! 配置目录（`trae_accounts.json`，0600，不参与云同步）。切换某个账号时，
//! 把它的端点 / Key 写进 Trae 的供应商 live 配置（`trae_config`），让
//! `~/.trae/models.json` 里的条目用上这个账号。
//!
//! 设计成可扩展的：将来若确认 Trae 有自己的登录凭据文件（类比 WorkBuddy
//! 的快照式），只需新增 `import_current` / 凭据还原，`switch_to` 走凭据
//! 文件而不是 API Key。现在的 API-Key 账号不依赖未核实的登录机制，
//! 行为完全可测。
use crate::error::AppError;
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    path::PathBuf,
};

/// 账号存储文件名（放在 `get_app_config_dir()` 下）。
const STORE_FILENAME: &str = "trae_accounts.json";

/// 一个 Trae API Key 账号。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct TraeAccount {
    pub id: String,
    pub name: String,
    /// OpenAI Chat Completions 端点（完整 `/chat/completions` 地址）。
    pub url: String,
    /// API Key。只存本机配置目录，不出库、不进日志。
    #[serde(skip_serializing_if = "String::is_empty")]
    pub api_key: String,
    /// 厂商 / 标签。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vendor: Option<String>,
    /// 收录时间（秒）。
    #[serde(default)]
    pub added_at: i64,
}

impl TraeAccount {
    /// 界面上显示的名字。
    pub fn label(&self) -> String {
        self.name.clone()
    }
}

/// 账号表：`id → 账号`，外加一个「默认账号」指针。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct StoreFile {
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    accounts: BTreeMap<String, TraeAccount>,
    /// 当前默认（切换）的账号 id。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    default_account: Option<String>,
}

/// Trae 账号管理器。文件操作全同步，调用方放到阻塞线程池里跑（见命令层）。
pub struct TraeAccountManager {
    store_path: PathBuf,
}

impl TraeAccountManager {
    pub fn new(config_dir: PathBuf) -> Self {
        Self {
            store_path: config_dir.join(STORE_FILENAME),
        }
    }

    /// 测试用：把存储指向任意目录。
    pub fn with_store_path(store_path: PathBuf) -> Self {
        Self { store_path }
    }

    fn load(&self) -> StoreFile {
        crate::config::load_json_or_set_aside(&self.store_path, "TraeAccount")
    }

    fn save(&self, store: &StoreFile) -> Result<(), AppError> {
        if let Some(parent) = self.store_path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| AppError::io(parent, e))?;
        }
        let json =
            serde_json::to_string_pretty(store).map_err(|e| AppError::JsonSerialize {
                source: e,
            })?;
        // 账号里有 Key，按 0600 写。
        crate::config::atomic_write_private(&self.store_path, json.as_bytes())
    }

    /// 新增或更新一个账号。`id` 已存在则覆盖（保留 `added_at`）。
    pub fn upsert_account(&self, account: &TraeAccount) -> Result<(), AppError> {
        let mut store = self.load();
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);
        let existed = store
            .accounts
            .get(&account.id)
            .map(|a| a.added_at)
            .filter(|ts| *ts != 0)
            .unwrap_or(now);
        let mut merged = account.clone();
        merged.added_at = if existed > 0 { existed } else { now };
        store.accounts.insert(account.id.clone(), merged);
        self.save(&store)?;
        Ok(())
    }

    /// 列出全部账号（按 id 排序）。
    pub fn list_accounts(&self) -> Result<Vec<TraeAccount>, AppError> {
        let store = self.load();
        Ok(store.accounts.values().cloned().collect())
    }

    /// 删除一个账号。若删的是默认账号，默认指针清空。
    pub fn remove_account(&self, id: &str) -> Result<bool, AppError> {
        let mut store = self.load();
        let removed = store.accounts.remove(id).is_some();
        if store.default_account.as_deref() == Some(id) {
            store.default_account = None;
        }
        if removed {
            self.save(&store)?;
        }
        Ok(removed)
    }

    /// 当前默认（切换）账号。
    pub fn default_account_id(&self) -> Result<Option<String>, AppError> {
        let store = self.load();
        Ok(store.default_account)
    }

    /// 把指定账号设为默认，并把它写进 Trae 供应商 live 配置。
    ///
    /// 「切换」的落地方式：用一个以 `<id>` 为 provider key 的供应商条目，
    /// 端点 / Key 取这个账号。这样 `~/.trae/models.json` 里该条目的连接
    /// 指向这个账号。
    pub fn switch_to(&self, id: &str) -> Result<(), AppError> {
        let mut store = self.load();
        let account = store
            .accounts
            .get(id)
            .ok_or_else(|| AppError::InvalidInput(format!("Trae 账号 '{id}' 不存在")))?
            .clone();
        store.default_account = Some(id.to_string());
        self.save(&store)?;

        // 把账号写进 Trae live 配置：provider key 用账号 id。
        let settings = serde_json::json!({
            "name": account.name,
            "vendor": account.vendor.clone().unwrap_or_else(|| account.name.clone()),
            "url": account.url,
            "apiKey": account.api_key,
        });
        crate::trae_config::set_provider(&account.id, settings)?;
        Ok(())
    }

    /// 从磁盘存储里取某账号的副本。
    pub fn get_account(&self, id: &str) -> Result<Option<TraeAccount>, AppError> {
        let store = self.load();
        Ok(store.accounts.get(id).cloned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn account(id: &str, name: &str, url: &str, key: &str) -> TraeAccount {
        TraeAccount {
            id: id.into(),
            name: name.into(),
            url: url.into(),
            api_key: key.into(),
            vendor: None,
            added_at: 0,
        }
    }

    #[test]
    fn upsert_list_remove_default() {
        let _lock = crate::trae_config::TRAE_ENV_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let dir = tempfile::tempdir().unwrap();
        let _env = crate::test_support::EnvVars::new().set("TRAE_CONFIG_DIR", dir.path());
        let manager = TraeAccountManager::with_store_path(dir.path().join(STORE_FILENAME));

        manager
            .upsert_account(&account(
                "a",
                "Acme",
                "https://api.acme.com/v1/chat/completions",
                "k1",
            ))
            .unwrap();
        manager
            .upsert_account(&account(
                "b",
                "Beta",
                "https://api.beta.com/v1/chat/completions",
                "k2",
            ))
            .unwrap();
        assert_eq!(manager.list_accounts().unwrap().len(), 2);

        assert!(manager.remove_account("a").unwrap());
        assert_eq!(manager.list_accounts().unwrap().len(), 1);
    }

    #[test]
    fn default_pointer_cleared_when_default_removed() {
        let _lock = crate::trae_config::TRAE_ENV_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let dir = tempfile::tempdir().unwrap();
        let _env = crate::test_support::EnvVars::new().set("TRAE_CONFIG_DIR", dir.path());
        let manager = TraeAccountManager::with_store_path(dir.path().join(STORE_FILENAME));

        manager
            .upsert_account(&account(
                "a",
                "Acme",
                "https://api.acme.com/v1/chat/completions",
                "k1",
            ))
            .unwrap();
        manager.switch_to("a").unwrap();
        assert_eq!(
            manager.default_account_id().unwrap().as_deref(),
            Some("a")
        );

        assert!(manager.remove_account("a").unwrap());
        assert_eq!(manager.default_account_id().unwrap(), None);
    }

    #[test]
    fn switch_writes_trae_live_provider() {
        // 用独立目录 + 进程级锁，避免和别的 trae 测试抢同一份 models.json。
        let _guard = crate::trae_config::TRAE_ENV_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let dir = tempfile::tempdir().unwrap();
        let _env = crate::test_support::EnvVars::new().set("TRAE_CONFIG_DIR", dir.path());
        let manager = TraeAccountManager::with_store_path(dir.path().join(STORE_FILENAME));

        manager
            .upsert_account(&account(
                "acme",
                "Acme",
                "https://api.acme.com/v1/chat/completions",
                "secret",
            ))
            .unwrap();
        manager.switch_to("acme").unwrap();

        // 切换后临时目录里的 models.json 应有一条以账号 id 为 key 的模型
        let providers = crate::trae_config::get_providers().unwrap();
        assert!(
            providers.contains_key("acme"),
            "provider 'acme' should exist"
        );
        let cfg = &providers["acme"];
        assert_eq!(
            cfg.get("url").and_then(serde_json::Value::as_str),
            Some("https://api.acme.com/v1/chat/completions")
        );
        assert_eq!(
            cfg.get("apiKey").and_then(serde_json::Value::as_str),
            Some("secret")
        );
    }
}






