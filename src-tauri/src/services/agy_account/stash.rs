//! agy 登录暂存 `agy-login-stash.json`：切号、终端「添加账号」要覆盖钥匙串时，钥匙串里那份
//! 没收录的登录（没见过的号、用户删过的号、认不出格式的）原样存在这里，不收进账号表——
//! 用户没点「收录」就不进授权中心，但也不能因为切走就弄丢。界面不显示，只是一份备份。
//!
//! 一个号一条（key 是识别出的账号 id，认不出格式的固定 [`UNRECOGNIZED_KEY`]），同一个号再暂存
//! 就覆盖，别的号的不动。旧版只存一条 `{raw, saved_at}`，读到时当作认不出格式的那一条。
//! 文件读不出来时不覆盖它（里面可能有别的号的登录），调用方的切换随之中止。

use std::collections::BTreeMap;
use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::error::AppError;

/// 认不出格式的登录在暂存里的 key（只留最近一份）。
pub(super) const UNRECOGNIZED_KEY: &str = "unrecognized";
const STASH_VERSION: u32 = 1;

#[derive(Debug, Default, Serialize, Deserialize)]
struct LoginStash {
    #[serde(default)]
    version: u32,
    #[serde(default)]
    logins: BTreeMap<String, StashedLogin>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct StashedLogin {
    /// 钥匙串条目的原文，写回时原样写
    raw: String,
    saved_at: i64,
}

/// 把这份登录原文存到 `key` 下（同 key 覆盖）。
pub(super) fn put(path: &Path, key: &str, raw: &str) -> Result<(), AppError> {
    let mut stash = load(path)?;
    stash.logins.insert(
        key.to_string(),
        StashedLogin {
            raw: raw.to_string(),
            saved_at: chrono::Utc::now().timestamp_millis(),
        },
    );
    save(path, stash)
}

/// 这个号已经正式收录了：删掉它的暂存。没有这条时不写文件。
pub(super) fn forget(path: &Path, key: &str) -> Result<(), AppError> {
    if !path.exists() {
        return Ok(());
    }
    let mut stash = load(path)?;
    if stash.logins.remove(key).is_none() {
        return Ok(());
    }
    save(path, stash)
}

/// 测试与排查用：某个 key 下暂存的原文。
#[cfg(test)]
pub(super) fn raw_of(path: &Path, key: &str) -> Option<String> {
    load(path)
        .ok()?
        .logins
        .get(key)
        .map(|login| login.raw.clone())
}

fn load(path: &Path) -> Result<LoginStash, AppError> {
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(LoginStash::default())
        }
        Err(error) => return Err(unreadable(path, &error.to_string())),
    };
    let value: Value =
        serde_json::from_slice(&bytes).map_err(|error| unreadable(path, &error.to_string()))?;
    if value.get("logins").is_some() {
        return serde_json::from_value(value).map_err(|error| unreadable(path, &error.to_string()));
    }
    // 旧版：只有一条认不出格式的登录
    let Some(raw) = value.get("raw").and_then(Value::as_str) else {
        return Err(unreadable(path, "missing `logins`"));
    };
    let saved_at = value.get("saved_at").and_then(Value::as_i64).unwrap_or(0);
    let mut stash = LoginStash::default();
    stash.logins.insert(
        UNRECOGNIZED_KEY.to_string(),
        StashedLogin {
            raw: raw.to_string(),
            saved_at,
        },
    );
    Ok(stash)
}

fn save(path: &Path, mut stash: LoginStash) -> Result<(), AppError> {
    stash.version = STASH_VERSION;
    let content =
        serde_json::to_vec_pretty(&stash).map_err(|source| AppError::JsonSerialize { source })?;
    crate::config::atomic_write_private_durable(path, &content)
}

fn unreadable(path: &Path, error: &str) -> AppError {
    AppError::localized(
        "agy.account.login_stash_unreadable",
        format!(
            "Antigravity 登录暂存 {} 无法解析（{error}）。这次要把钥匙串里没收录的登录存进去，照写会覆盖暂存里原有的登录。请修复或移走这个文件后重试，本次没有改动钥匙串",
            path.display()
        ),
        format!(
            "The Antigravity login stash {} cannot be parsed ({error}). This action needs to save the keychain's uncollected sign-in into it, and writing it would overwrite the sign-ins it already holds. Repair or move the file away and try again. The keychain was not changed",
            path.display()
        ),
    )
}
