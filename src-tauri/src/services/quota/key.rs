//! 额度来源键：一份额度快照属于谁。

use serde::{Deserialize, Serialize};

use super::store::QuotaShape;
use crate::app_config::AppType;

/// 登录中心托管账号所属的服务。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum QuotaAccountService {
    Codex,
    Claude,
    Xai,
    Agy,
    /// GitHub Copilot 账号：Copilot 反代卡、Copilot CLI 官方卡
    Copilot,
    Kimi,
    Codebuddy,
    Workbuddy,
}

#[cfg(test)]
impl QuotaAccountService {
    /// 全部成员（测试里遍历用）。加了成员没加进来时 `tests::all_lists_every_service` 失败。
    pub(crate) const ALL: [Self; 8] = [
        Self::Codex,
        Self::Claude,
        Self::Xai,
        Self::Agy,
        Self::Copilot,
        Self::Kimi,
        Self::Codebuddy,
        Self::Workbuddy,
    ];
}

/// 额度来源键。同一个账号只对应一个键；绑了账号的卡读不到自己的键时不回退到别的键（#7267）。
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum QuotaSourceKey {
    /// 客户端自己的登录（应用级）
    ClientLogin {
        #[serde(with = "app_type_str")]
        app: AppType,
    },
    /// 登录中心的托管账号，`account_id` 为具体账号
    Account {
        service: QuotaAccountService,
        account_id: String,
    },
    /// 第三方余额 / 套餐 / 自定义脚本，按供应商存
    Provider {
        #[serde(with = "app_type_str")]
        app: AppType,
        provider_id: String,
    },
}

impl QuotaSourceKey {
    pub fn client_login(app: AppType) -> Self {
        Self::ClientLogin { app }
    }

    /// 账号键里的账号 id 一律去掉首尾空白：卡上的绑定、命令参数、授权中心的账号表哪边多带了
    /// 空白，读和写落在同一个键上。调用方不用各自去。
    pub fn account(service: QuotaAccountService, account_id: impl AsRef<str>) -> Self {
        Self::Account {
            service,
            account_id: account_id.as_ref().trim().to_string(),
        }
    }

    pub fn provider(app: AppType, provider_id: impl Into<String>) -> Self {
        Self::Provider {
            app,
            provider_id: provider_id.into(),
        }
    }

    /// 这个键下存的原始结果是哪种形状。
    pub fn shape(&self) -> QuotaShape {
        match self {
            Self::ClientLogin { .. } => QuotaShape::Subscription,
            Self::Account { service, .. } => match service {
                QuotaAccountService::Codex
                | QuotaAccountService::Claude
                | QuotaAccountService::Xai
                | QuotaAccountService::Agy
                | QuotaAccountService::Kimi => QuotaShape::Subscription,
                QuotaAccountService::Copilot => QuotaShape::Copilot,
                QuotaAccountService::Codebuddy => QuotaShape::Codebuddy,
                QuotaAccountService::Workbuddy => QuotaShape::Workbuddy,
            },
            Self::Provider { .. } => QuotaShape::Script,
        }
    }
}

/// `AppType` 不走 serde：输出用 `as_str`，解析只走 `FromStr`。
mod app_type_str {
    use std::str::FromStr;

    use serde::{Deserialize, Deserializer, Serializer};

    use crate::app_config::AppType;

    pub fn serialize<S: Serializer>(app: &AppType, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(app.as_str())
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<AppType, D::Error> {
        let raw = String::deserialize(deserializer)?;
        AppType::from_str(&raw).map_err(serde::de::Error::custom)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn keys_serialize_tagged_camel_case_and_round_trip() {
        let cases = [
            (
                QuotaSourceKey::client_login(AppType::Claude),
                json!({ "kind": "clientLogin", "app": "claude" }),
            ),
            (
                QuotaSourceKey::account(QuotaAccountService::Xai, "user-1"),
                json!({ "kind": "account", "service": "xai", "accountId": "user-1" }),
            ),
            (
                QuotaSourceKey::provider(AppType::Codex, "pid"),
                json!({ "kind": "provider", "app": "codex", "providerId": "pid" }),
            ),
        ];
        for (key, expected) in cases {
            let value = serde_json::to_value(&key).expect("serialize key");
            assert_eq!(value, expected);
            let back: QuotaSourceKey = serde_json::from_value(value).expect("deserialize key");
            assert_eq!(back, key);
        }
    }

    #[test]
    fn all_lists_every_service() {
        // 这里不写 `_ =>`：加了成员编译不过，补上序号后下面的断言要求它也在 `ALL` 里
        let position = |service: QuotaAccountService| match service {
            QuotaAccountService::Codex => 0,
            QuotaAccountService::Claude => 1,
            QuotaAccountService::Xai => 2,
            QuotaAccountService::Agy => 3,
            QuotaAccountService::Copilot => 4,
            QuotaAccountService::Kimi => 5,
            QuotaAccountService::Codebuddy => 6,
            QuotaAccountService::Workbuddy => 7,
        };
        let mut seen = [false; 8];
        for service in QuotaAccountService::ALL {
            seen[position(service)] = true;
        }
        assert!(seen.iter().all(|seen| *seen), "ALL is missing a service");
    }

    /// 账号 id 带不带首尾空白都是同一个键：写的一方和读的一方不用各自去空白。
    #[test]
    fn account_keys_ignore_surrounding_whitespace() {
        let plain = QuotaSourceKey::account(QuotaAccountService::Claude, "work:org");
        for spelled in [" work:org", "work:org ", "\twork:org\n"] {
            assert_eq!(
                QuotaSourceKey::account(QuotaAccountService::Claude, spelled),
                plain,
                "{spelled:?}"
            );
        }
        // 中间的空白是 id 的一部分
        assert_ne!(
            QuotaSourceKey::account(QuotaAccountService::Claude, "work: org"),
            plain
        );
    }
}
