//! 切换时 Codex 的 `auth.json` 怎么办。
//!
//! `auth.json` 只留给官方登录：第三方的 Key 写在 `config.toml` 的路由表里。切换时它有
//! 四种去向（不动、整份写、删掉、换成托管账号的登录），由 [`plan`] 按目标供应商、live
//! 里现在的登录和保留登录开关算出来，是个纯函数。
//!
//! **登录暂存。**保留登录开关关闭时，切到第三方要删掉 `auth.json`（兼容期维持 v3.20.1
//! 的行为），切回官方卡时再还回去。以前靠切走时把 live 回填进官方卡的行，现在不回填：
//! 回填会让 token 随云同步走，而且行里的快照不会跟着 Codex CLI 轮换，过几天就作废。
//! 改为把 CC Switch 删掉或覆盖掉的那份原生登录存在这台设备上
//! （`~/.cc-switch/codex-login-stash.json`，0600，不同步），切回官方卡时原样还回去。
//! 托管账号的登录在账号管理器里，不进暂存。
//!
//! 官方卡的行里存着的 OAuth 登录（旧版回填进去的）只在暂存文件第一次建立时读一次，
//! 作为暂存的初始内容；之后以暂存为准，行里的快照不再使用。

use std::collections::{BTreeMap, BTreeSet};

use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::codex_config::{
    codex_auth_has_credential_login_material, codex_auth_has_login_material,
    codex_auth_has_openai_account_material, codex_live_auth_is_stale_third_party_residue,
    extract_codex_auth_api_key, extract_codex_auth_user_identity,
};
use crate::live::engine::digest;

pub(crate) const STASH_FILENAME: &str = "codex-login-stash.json";

/// 暂存文件的格式版本。1：按用户加 workspace 认人（4.0.7）；没有这个字段的是更早写的。
const STASH_VERSION: u32 = 1;

/// 这台设备上暂存的原生登录，按身份存。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub(crate) struct LoginStash {
    #[serde(default)]
    pub logins: BTreeMap<String, Value>,
    /// 最近一次暂存的是谁：切回没有自己登录的官方卡（行里 `auth` 为空）时还它。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last: Option<String>,
    #[serde(default)]
    pub version: u32,
    /// 暂存文件已经存在。为 `false` 时内容是刚从官方行里的快照初始化出来的，要写一次。
    #[serde(skip)]
    pub initialized: bool,
}

impl LoginStash {
    /// 暂存文件还不存在：用官方卡行里存着的 OAuth 登录初始化（旧版回填进去的）。
    pub fn seeded_from_rows<'a>(row_auths: impl IntoIterator<Item = &'a Value>) -> Self {
        let mut stash = Self {
            version: STASH_VERSION,
            ..Self::default()
        };
        for auth in row_auths {
            if let Some(id) = oauth_identity(auth) {
                stash.logins.entry(id).or_insert_with(|| auth.clone());
            }
        }
        stash
    }

    /// 读到的暂存文件：更早的版本先升级（见 [`Self::upgraded`]），升级过的要写一次。
    pub fn loaded<'a>(
        self,
        row_auths: impl IntoIterator<Item = &'a Value>,
        live: Option<&Value>,
    ) -> Self {
        if self.version >= STASH_VERSION {
            return Self {
                initialized: true,
                ..self
            };
        }
        self.upgraded(row_auths, live)
    }

    /// 4.0.7 以前只按用户认人：key 没有 workspace，同一个人的几个 workspace 只留下一份，
    /// 其余的只剩官方卡行里的快照。按现在的 [`identity`] 重算 key，再从行里补回这些
    /// workspace——只补暂存里或 live 里还有这个人的（他别的 workspace 还在用）。两处都没有
    /// 说明是在 Codex 里登出了，不补：登出不复活。
    fn upgraded<'a>(
        self,
        row_auths: impl IntoIterator<Item = &'a Value>,
        live: Option<&Value>,
    ) -> Self {
        let last = self
            .last
            .as_ref()
            .and_then(|id| self.logins.get(id))
            .map(identity);
        let mut logins: BTreeMap<String, Value> = self
            .logins
            .into_values()
            .map(|auth| (identity(&auth), auth))
            .collect();
        let live = live.filter(|auth| codex_auth_has_credential_login_material(auth));
        let users: BTreeSet<String> = logins
            .values()
            .chain(live)
            .filter_map(extract_codex_auth_user_identity)
            .collect();
        let live_id = live.map(identity);
        for auth in row_auths {
            let Some(id) = oauth_identity(auth) else {
                continue;
            };
            let same_user =
                extract_codex_auth_user_identity(auth).is_some_and(|user| users.contains(&user));
            if same_user && live_id.as_ref() != Some(&id) {
                logins.entry(id).or_insert_with(|| auth.clone());
            }
        }
        Self {
            logins,
            last,
            version: STASH_VERSION,
            initialized: false,
        }
    }

    pub(crate) fn put(&mut self, auth: &Value) {
        let id = identity(auth);
        self.logins.insert(id.clone(), auth.clone());
        self.last = Some(id);
    }

    pub(crate) fn take(&mut self, id: &str) -> Option<Value> {
        let auth = self.logins.remove(id)?;
        if self.last.as_deref() == Some(id) {
            self.last = None;
        }
        Some(auth)
    }
}

/// 登录的身份：id_token 里的用户加 ChatGPT workspace，缺一个就用另一个；API Key 登录共用
/// 一个位置。同一个人的 Plus 和 Team 是两个登录（codex-rs `same_owner` 也按用户加 workspace 认）。
pub(crate) fn identity(auth: &Value) -> String {
    let user = extract_codex_auth_user_identity(auth);
    let account = auth
        .pointer("/tokens/account_id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|id| !id.is_empty());
    match (user, account) {
        (Some(user), Some(account)) => format!("{user}|account:{account}"),
        (Some(user), None) => user,
        (None, Some(account)) => format!("account:{account}"),
        (None, None) if extract_codex_auth_api_key(auth).is_some() => "api-key".to_string(),
        (None, None) => "unknown".to_string(),
    }
}

/// 行里存的是 OAuth 登录（不是 API Key）时，它的身份。
fn oauth_identity(auth: &Value) -> Option<String> {
    codex_auth_has_credential_login_material(auth).then(|| identity(auth))
}

/// 这次写入为什么把纯 Key 放进 `auth.json`。只看 Key 摘要分不清「接管期临时顶掉登录」
/// 和「这张官方卡本来就声明了一个 API Key」（review #8929 的 P2-2），所以写入侧把意图
/// 也记下来，退出 / 分离时按意图决定是还原登录还是保留卡里的 Key。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum TakeoverIntent {
    /// 临时接管。退出时尝试还原登录，未能还原时保留与占位匹配的证明。
    Takeover,
    /// 切到一张声明了 API Key 的官方卡：这是卡自己声明的凭据，退出时保留。
    OfficialApiKey,
}

/// CC Switch 把纯 Key 写进 `auth.json` 时留下的归属证明（#8390）。
///
/// 只看「行里声明的 Key 对得上 live」分不清接管期占位和用户自己配置的 Key（review
/// #8929 的 P2-1）：两种情况下 live 都是同一份纯 Key。写入侧因此在这里记下写进去的 Key
/// 的摘要、**意图**、声明它的行，以及它换下去的那个原生登录；退出路由 / 回到直连时只有
/// 摘要和行都对得上、而且意图是临时接管，才把暂存里的登录还回去。
///
/// 用户自己 `codex login --api-key` 写的 Key 没有这份证明，永远按原生登录处理。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct TakeoverRecord {
    pub version: u32,
    /// 写进 `auth.json` 的那个 Key 的 SHA-256（十六进制）：live 里的 Key 对得上才是它写的。
    pub key_sha256: String,
    /// 为什么写：临时接管（要还原登录）还是官方卡自己声明的 Key（要保留）。
    pub intent: TakeoverIntent,
    /// 记录写入时的供应商行，仅用于诊断，不参与 Key 归属判断。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_id: Option<String>,
    /// 写这份 Key 时 `auth.json` 里被换下去的原生登录身份（还在暂存里就还原它）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub displaced: Option<String>,
}

impl TakeoverRecord {
    /// 2：加入 `intent`（1 版没有意图，无法区分两种写入，一律不认——保守）。
    pub(crate) const VERSION: u32 = 2;

    /// 这份证明认不认 live 里的这个 Key：版本对得上、摘要对得上。
    ///
    /// **不比对供应商行**：Key 是设备级的，证明跟着 Key 走。接管期用户完全可能切到另一张
    /// 卡（甚至同一份 Key 被多张卡共用），那时如果还要求行相等，退出时就认不出占位、不会
    /// 还原登录（review 指出的跨卡场景）。「这是卡自己声明的 Key」由 `intent` 区分，不靠行。
    pub(crate) fn owns(&self, key: &str) -> bool {
        self.version == Self::VERSION
            && digest(Some(key.as_bytes())).is_some_and(|digest| digest == self.key_sha256)
    }
}

/// live 里的纯 Key 是不是 CC Switch 写的**接管期占位**：形状上是残留（只有
/// `OPENAI_API_KEY`、没有任何登录材料），证明对得上，而且意图是临时接管。官方卡自己声明
/// 的 Key（`OfficialApiKey`）不是占位，退出时保留。没有证明的纯 Key 只可能是用户自己的。
pub(super) fn is_taken_over(auth: &Value, takeover: Option<&TakeoverRecord>) -> bool {
    codex_live_auth_is_stale_third_party_residue(auth)
        && extract_codex_auth_api_key(auth).is_some_and(|key| {
            takeover.is_some_and(|record| {
                record.intent == TakeoverIntent::Takeover && record.owns(&key)
            })
        })
}

/// 把证明里记下的那份原生登录从暂存里取回来。access_token 已经过期的不还：那是很久没
/// 用的旧登录，还回去 Codex 会拿它刷新、失败后卡在登录页（#8573 的理由同样适用）。
fn take_displaced(
    stash: &mut LoginStash,
    takeover: Option<&TakeoverRecord>,
    now: i64,
) -> Option<Value> {
    let id = takeover?.displaced.as_deref()?;
    let saved = stash.logins.get(id)?;
    if access_token_expired(saved, now) {
        return None;
    }
    stash.take(id)
}

/// 官方卡要 `auth.json` 里是谁：行里 OAuth 登录的身份，或 API Key 的摘要；行里没存登录
/// （跟随 Codex 当前的登录）时为空。算进代理契约：两张官方卡要的账号不同，契约就不同，
/// 代理模式下换路由才会像直连一样换登录。
pub(crate) fn official_login_requirement(row_auth: &Value) -> Option<String> {
    if is_api_key_credential(row_auth) {
        return extract_codex_auth_api_key(row_auth)
            .and_then(|key| crate::live::engine::digest(Some(key.as_bytes())))
            .map(|key| format!("api-key:{key}"));
    }
    oauth_identity(row_auth)
}

/// 官方卡的行里存的是 API Key（直连 OpenAI API）：静态凭据，不会过期，照写。
fn is_api_key_credential(auth: &Value) -> bool {
    extract_codex_auth_api_key(auth).is_some() && !codex_auth_has_credential_login_material(auth)
}

/// 旧版切到第三方时写进 `auth.json` 的 Key（只有 `OPENAI_API_KEY`，而且就是某个第三方
/// 供应商的 Key）。能证明是 CC Switch 写的才算残留；用户自己 `codex login --api-key`
/// 登录的 Key 不算。
fn is_residue(auth: &Value, third_party_keys: &[String]) -> bool {
    codex_live_auth_is_stale_third_party_residue(auth)
        && extract_codex_auth_api_key(auth).is_some_and(|key| third_party_keys.contains(&key))
}

/// 只读取 JWT 的过期时间；缺少或无法解析 exp 时由调用方决定如何处理。
pub(super) fn access_token_expiry(auth: &Value) -> Option<i64> {
    auth.pointer("/tokens/access_token")
        .and_then(Value::as_str)
        .and_then(|token| token.split('.').nth(1))
        .and_then(|payload| URL_SAFE_NO_PAD.decode(payload.trim_end_matches('=')).ok())
        .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
        .and_then(|claims| claims.get("exp").and_then(Value::as_i64))
}

fn access_token_expired(auth: &Value, now: i64) -> bool {
    access_token_expiry(auth).is_some_and(|exp| exp <= now)
}

/// 目标供应商对 `auth.json` 的要求。
#[derive(Debug, Clone, Copy)]
pub(crate) enum AuthTarget<'a> {
    /// 直连的第三方：保留登录开关关闭时删掉 `auth.json`。
    ThirdParty { preserve: bool },
    /// 代理的第三方路由：不动用户的原生登录（请求凭据由代理注入）。`restore_last`：进入或
    /// 接上代理时 `auth.json` 里没有登录，就把最近暂存的那份还回去。Codex 桌面版续会话要
    /// ChatGPT 登录，旧版退出 CC Switch 时分离会把它暂存走，接上时又不还（#8431）。
    /// access_token 已过期的不还：那是很久没用的旧登录，还回去 Codex 会拿它刷新、失败后
    /// 卡在登录页，比没有登录更糟（#8573）。它留在暂存里，切回官方卡时照常还。
    ProxyThirdParty { restore_last: bool },
    /// 没绑托管账号的官方卡（直连，或代理的官方路由）。
    Official { row_auth: &'a Value },
    /// 托管账号：整份写它的登录。
    Managed { auth: &'a Value },
}

pub(crate) struct AuthInput<'a> {
    /// live 的 `auth.json`（文件不存在为 `None`，解析不了的按非对象处理）。
    pub live: Option<&'a Value>,
    /// live 里是某个托管账号的登录（切走时要清掉，不进暂存）。
    pub live_is_managed: bool,
    /// 第三方供应商行里的 Key，用来认出旧版留下的残留。
    pub third_party_keys: &'a [String],
    /// CC Switch 写纯 Key 时留下的归属证明（#8390）：live 里的 Key 对得上它，这份文件就是
    /// 接管期占位，不是原生登录。
    ///
    /// 证明只按 Key 摘要认（见 [`TakeoverRecord::owns`]），不看目标卡：接管期用户可能切到
    /// 另一张卡，那时仍要认得出这是占位。
    pub takeover: Option<&'a TakeoverRecord>,
    /// 切走的是没绑托管账号的官方卡（它的行 `auth`）：live 里没有登录，说明用户在
    /// Codex 里登出了，暂存里对应的登录也作废，免得切回来又登上。
    pub leaving_official: Option<&'a Value>,
    pub target: AuthTarget<'a>,
    pub stash: LoginStash,
    /// 现在的 Unix 时间（秒），判断暂存的登录过没过期。
    pub now: i64,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct AuthPlan {
    /// `None` 不动；`Some(None)` 删掉；`Some(Some(v))` 整份写 `v`。
    pub auth: Option<Option<Value>>,
    /// 暂存有变化时的新内容。
    pub stash: Option<LoginStash>,
    /// 写完之后 `auth.json` 里有没有登录（第三方路由表的 `requires_openai_auth` 跟着它；
    /// 登录存在系统钥匙串里时另算，见 `codex_direct`）。
    pub login_on_disk: bool,
}

pub(crate) fn plan(input: AuthInput<'_>) -> AuthPlan {
    let original = input.stash.clone();
    let mut stash = input.stash;
    let managed = input.live_is_managed;
    let residue = input
        .live
        .is_some_and(|auth| !managed && is_residue(auth, input.third_party_keys));
    // CC Switch 写的纯 Key 占位：不是用户的登录，暂存里的原生登录还原回来（#8390）。
    let taken_over = input
        .live
        .is_some_and(|auth| !managed && is_taken_over(auth, input.takeover));
    let native = input
        .live
        .filter(|auth| !managed && !residue && !taken_over && codex_auth_has_login_material(auth));

    if let Some(row_auth) = input.leaving_official {
        // 已确认的第三方 API Key 残留、CC Switch 自己写的占位，都不代表用户主动登出，
        // 不能因此使暂存的原生 OAuth 登录失效。
        if native.is_none() && !managed && !residue && !taken_over {
            match oauth_identity(row_auth) {
                Some(id) => {
                    stash.take(&id);
                }
                None => {
                    if let Some(last) = stash.last.take() {
                        stash.logins.remove(&last);
                    }
                }
            }
            stash.last = None;
        }
    }

    let auth = match input.target {
        AuthTarget::ThirdParty { preserve } => {
            if let Some(live) = native.filter(|_| !preserve) {
                stash.put(live);
            }
            // 占位不是用户的登录：接管期换下去的登录还回去，没有可还原的就不留任何
            // auth.json（写 `{}` 不等于登出）。
            //
            // 只有「保留登录」才还：`preserve: false` 是用户要的第三方直连现场，照
            // v3.20.1 删掉 `auth.json`（占位 Key 一起没），被换下去的登录留在暂存里，
            // 切回官方卡时照常还原。退出应用时的分离（`DETACH`）由
            // `codex_direct::preserve_login` 强制折算成 `preserve: true`，不在此列；
            // 用户手动退出路由（`EXIT`）带的是设置值，默认关闭。
            let restored = (taken_over && preserve)
                .then(|| take_displaced(&mut stash, input.takeover, input.now))
                .flatten();
            match restored {
                Some(restored) => Some(Some(restored)),
                None => (managed || residue || taken_over || (!preserve && input.live.is_some()))
                    .then_some(None),
            }
        }
        AuthTarget::ProxyThirdParty { restore_last } => {
            let restored = (restore_last && !managed && native.is_none())
                .then(|| stash.last.clone())
                .flatten()
                .filter(|id| {
                    stash
                        .logins
                        .get(id)
                        .is_some_and(|auth| !access_token_expired(auth, input.now))
                })
                .and_then(|id| stash.take(&id));
            match restored {
                Some(saved) => Some(Some(saved)),
                None => managed.then_some(None),
            }
        }
        AuthTarget::Managed { auth } => {
            if let Some(live) = native {
                stash.put(live);
            }
            Some(Some(auth.clone()))
        }
        AuthTarget::Official { row_auth } => official(
            row_auth,
            native,
            managed || residue || taken_over,
            taken_over,
            input.takeover,
            &mut stash,
            input.now,
        ),
    };

    // 只算 Codex 会拿来登录的东西（OAuth token、API Key 等），Bedrock 凭据和元数据不算。
    let login_on_disk = match &auth {
        None => native.is_some_and(codex_auth_has_openai_account_material),
        Some(None) => false,
        Some(Some(auth)) => codex_auth_has_openai_account_material(auth),
    };
    let changed = stash != original || !original.initialized;
    AuthPlan {
        auth,
        stash: changed.then_some(LoginStash {
            initialized: true,
            ..stash
        }),
        login_on_disk,
    }
}

/// 切到没绑托管账号的官方卡。`clearable` 表示 live 里是要清掉的东西（托管账号的登录、
/// 旧版的第三方 Key 残留、CC Switch 写的纯 Key 占位）。`taken_over` 为真时 live 里的纯
/// Key 能证明是 CC Switch 写的，那就把接管期换下去的原生登录还回去（#8390）。
#[allow(clippy::too_many_arguments)]
fn official(
    row_auth: &Value,
    native: Option<&Value>,
    clearable: bool,
    taken_over: bool,
    takeover: Option<&TakeoverRecord>,
    stash: &mut LoginStash,
    now: i64,
) -> Option<Option<Value>> {
    if taken_over {
        // 接管期占位：被换下去的原生登录还在暂存里就还回去。还原之后行里声明的 Key 仍留
        // 在行里，切回这张卡时照常写回来。
        if let Some(restored) = take_displaced(stash, takeover, now) {
            return Some(Some(restored));
        }
        // 没有可还原的登录：按行里的 Key 处理（和没有登录时一样，不动是现状）。
    }
    if is_api_key_credential(row_auth) {
        if let Some(live) = native.filter(|live| *live != row_auth) {
            stash.put(live);
        }
        return Some(Some(row_auth.clone()));
    }

    let wanted = oauth_identity(row_auth);
    if let Some(live) = native {
        // 行里没存登录：跟随 Codex 当前的登录。存的就是当前这个人：不动。
        let id = wanted.filter(|id| identity(live) != *id)?;
        // 行里存的是另一个人：暂存里有他才换，否则不动（行里的快照可能早已作废，也可能是
        // 在 Codex 里登出了）。旧版漏掉的 workspace 在读暂存时补回（见 `LoginStash::upgraded`）。
        let saved = stash.take(&id)?;
        stash.put(live);
        return Some(Some(saved));
    }

    let restored = match wanted {
        Some(id) => stash.take(&id),
        None => stash.last.clone().and_then(|id| stash.take(&id)),
    };
    match restored {
        Some(saved) => Some(Some(saved)),
        None => clearable.then_some(None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// 一个人一个 workspace 的登录（id_token 是真的 JWT，和 Codex 写出的一样能解出用户）。
    fn login(account: &str) -> Value {
        workspace_login(&format!("user-{account}"), account)
    }

    fn workspace_login(user: &str, account: &str) -> Value {
        json!({
            "auth_mode": "chatgpt",
            "OPENAI_API_KEY": null,
            "tokens": {
                "id_token": crate::codex_config::test_codex_id_token(user),
                "access_token": format!("access-{account}"),
                "refresh_token": format!("refresh-{account}"),
                "account_id": account,
            },
        })
    }

    fn key(account: &str) -> String {
        format!("sub:user-{account}|account:{account}")
    }

    fn input<'a>(
        live: Option<&'a Value>,
        target: AuthTarget<'a>,
        stash: LoginStash,
    ) -> AuthInput<'a> {
        AuthInput {
            live,
            live_is_managed: false,
            third_party_keys: &[],
            takeover: None,
            leaving_official: None,
            target,
            stash,
            now: NOW,
        }
    }

    const NOW: i64 = 1_800_000_000;

    /// access_token 换成带 `exp` 的 JWT。
    fn with_access_exp(mut auth: Value, exp: i64) -> Value {
        let header = URL_SAFE_NO_PAD.encode(br#"{"alg":"none"}"#);
        let payload = URL_SAFE_NO_PAD.encode(serde_json::json!({ "exp": exp }).to_string());
        auth["tokens"]["access_token"] = Value::String(format!("{header}.{payload}."));
        auth
    }

    fn ready() -> LoginStash {
        LoginStash {
            version: STASH_VERSION,
            initialized: true,
            ..LoginStash::default()
        }
    }

    #[test]
    fn preservation_off_stashes_the_login_and_gives_it_back_on_the_way_to_official() {
        let alice = login("alice");
        let empty = json!({});

        let away = plan(input(
            Some(&alice),
            AuthTarget::ThirdParty { preserve: false },
            ready(),
        ));
        assert_eq!(away.auth, Some(None), "auth.json is deleted");
        assert!(!away.login_on_disk);
        let stash = away.stash.expect("login stashed");

        let back = plan(input(
            None,
            AuthTarget::Official { row_auth: &empty },
            stash,
        ));
        assert_eq!(back.auth, Some(Some(alice)), "the same login comes back");
        assert!(back.stash.expect("stash emptied").logins.is_empty());
    }

    #[test]
    fn preservation_on_leaves_the_login_alone() {
        let alice = login("alice");
        let away = plan(input(
            Some(&alice),
            AuthTarget::ThirdParty { preserve: true },
            ready(),
        ));
        assert_eq!(away.auth, None);
        assert!(away.login_on_disk);
        assert_eq!(away.stash, None);
    }

    #[test]
    fn third_party_residue_does_not_invalidate_stashed_oauth_when_leaving_official() {
        let alice = login("alice");

        // 模拟 auth.json 中残留的 DeepSeek API Key。
        let relay_key = "sk-relay";
        let residue = json!({
            "OPENAI_API_KEY": relay_key
        });

        // 模拟数据库中的官方卡也保存了同一个 Key。
        let official_row_auth = residue.clone();

        let third_party_keys = vec![relay_key.to_string()];

        // 原本已经暂存的 ChatGPT OAuth 登录。
        let mut stash = ready();
        stash.put(&alice);
        let stash_before = stash.clone();

        let alice_id = key("alice");

        // 模拟：从官方卡切换到第三方供应商。
        let away = plan(AuthInput {
            third_party_keys: &third_party_keys,
            leaving_official: Some(&official_row_auth),
            ..input(
                Some(&residue),
                AuthTarget::ThirdParty { preserve: true },
                stash,
            )
        });

        // 第三方残留 Key 应当从 auth.json 清除。
        assert_eq!(away.auth, Some(None));
        assert!(!away.login_on_disk);

        // 关键断言：不能因为第三方 Key 残留而删除 Alice 的 OAuth。
        let resulting_stash = away.stash.as_ref().unwrap_or(&stash_before);

        assert_eq!(
            resulting_stash.logins.get(&alice_id),
            Some(&alice),
            "third-party API key residue must not invalidate the stashed OAuth login"
        );

        assert_eq!(
            resulting_stash.last.as_deref(),
            Some(alice_id.as_str()),
            "the last stashed OAuth identity must remain intact"
        );
    }

    #[test]
    fn logging_out_on_the_official_card_sticks() {
        let alice = login("alice");
        let empty = json!({});
        let mut stash = ready();
        stash.put(&alice);

        // 在官方卡上登出后切走：暂存里的登录作废。
        let away = plan(AuthInput {
            leaving_official: Some(&empty),
            ..input(None, AuthTarget::ThirdParty { preserve: false }, stash)
        });
        let stash = away.stash.expect("stash updated");
        assert!(stash.logins.is_empty());

        let back = plan(input(
            None,
            AuthTarget::Official { row_auth: &empty },
            stash,
        ));
        assert_eq!(back.auth, None, "stays logged out");
    }

    #[test]
    fn stale_row_snapshots_are_only_a_one_time_seed() {
        let alice = login("alice");
        let stash = LoginStash::seeded_from_rows([&alice]);
        assert!(!stash.initialized);

        // 升级前切到第三方时旧版删了 auth.json、把登录回填进了官方行：第一次切回官方时还回去。
        let back = plan(input(
            None,
            AuthTarget::Official { row_auth: &alice },
            stash,
        ));
        assert_eq!(back.auth, Some(Some(alice.clone())));
        let stash = back.stash.expect("stash file created");
        assert!(stash.initialized && stash.logins.is_empty());

        // 之后在 Codex 里登出，再切回这张卡：行里的旧快照不再使用。
        let again = plan(input(
            None,
            AuthTarget::Official { row_auth: &alice },
            stash,
        ));
        assert_eq!(again.auth, None);
    }

    #[test]
    fn switching_between_official_cards_of_different_accounts_swaps_logins() {
        let alice = login("alice");
        let bob = login("bob");
        let stash = LoginStash::seeded_from_rows([&alice, &bob]);

        let to_bob = plan(input(
            Some(&alice),
            AuthTarget::Official { row_auth: &bob },
            stash,
        ));
        assert_eq!(to_bob.auth, Some(Some(bob.clone())));
        let stash = to_bob.stash.unwrap();
        assert!(stash.logins.contains_key(&key("alice")), "alice stashed");

        // bob 的登录在 live 里被 CLI 轮换过：切回 alice 时存下的是轮换后的那份。
        let mut rotated_bob = bob.clone();
        rotated_bob["tokens"]["refresh_token"] = json!("refresh-bob-2");
        let to_alice = plan(input(
            Some(&rotated_bob),
            AuthTarget::Official { row_auth: &alice },
            stash,
        ));
        assert_eq!(to_alice.auth, Some(Some(alice)));
        assert_eq!(
            to_alice.stash.unwrap().logins[&key("bob")],
            rotated_bob,
            "the rotated login is what gets stashed"
        );
    }

    /// #8054：同一个邮箱登录的 Plus 和 Team 用户相同、workspace 不同，是两个登录。
    #[test]
    fn workspaces_of_the_same_person_are_separate_logins() {
        let plus = workspace_login("same-person", "ws-plus");
        let team = workspace_login("same-person", "ws-team");
        let stash = LoginStash::seeded_from_rows([&plus, &team]);
        assert_eq!(stash.logins.len(), 2, "both workspaces are seeded");

        let to_team = plan(input(
            Some(&plus),
            AuthTarget::Official { row_auth: &team },
            stash,
        ));
        assert_eq!(to_team.auth, Some(Some(team.clone())));
        let stash = to_team.stash.unwrap();
        assert_eq!(
            stash.logins["sub:same-person|account:ws-plus"], plus,
            "the Plus login is stashed, not taken for the Team one"
        );

        let back = plan(input(
            Some(&team),
            AuthTarget::Official { row_auth: &plus },
            stash,
        ));
        assert_eq!(back.auth, Some(Some(plus)));
    }

    /// 在官方卡上登出、切到别人再切回来：行里的旧快照不拿来用，登出不复活。
    #[test]
    fn a_logged_out_login_is_not_revived_from_the_row() {
        let alice = login("alice");
        let bob = login("bob");
        let mut stash = ready();
        stash.put(&bob);

        let to_bob = plan(AuthInput {
            leaving_official: Some(&alice),
            ..input(None, AuthTarget::Official { row_auth: &bob }, stash)
        });
        assert_eq!(to_bob.auth, Some(Some(bob.clone())));

        let back = plan(input(
            Some(&bob),
            AuthTarget::Official { row_auth: &alice },
            to_bob.stash.unwrap(),
        ));
        assert_eq!(back.auth, None, "alice stays logged out");
    }

    /// 4.0.7 以前写的暂存：key 只有用户，同一个人的几个 workspace 只剩一份。
    fn stash_file(logins: Value) -> LoginStash {
        serde_json::from_value(json!({ "logins": logins })).unwrap()
    }

    #[test]
    fn older_stash_files_get_the_merged_workspaces_back_from_the_rows() {
        let plus = workspace_login("same-person", "ws-plus");
        let team1 = workspace_login("same-person", "ws-team1");
        let team2 = workspace_login("same-person", "ws-team2");
        let mut team1_row = team1.clone();
        team1_row["tokens"]["refresh_token"] = json!("refresh-old");

        let stash = stash_file(json!({ "sub:same-person": team1 }))
            .loaded([&plus, &team1_row, &team2], Some(&plus));
        assert_eq!(stash.version, STASH_VERSION);
        assert!(!stash.initialized, "the upgraded stash is written once");
        assert_eq!(
            stash.logins.keys().collect::<Vec<_>>(),
            [
                "sub:same-person|account:ws-team1",
                "sub:same-person|account:ws-team2"
            ],
            "the live workspace is not stashed"
        );
        assert_eq!(
            stash.logins["sub:same-person|account:ws-team1"], team1,
            "the stash beats the row snapshot"
        );

        let to_team2 = plan(input(
            Some(&plus),
            AuthTarget::Official { row_auth: &team2 },
            stash,
        ));
        assert_eq!(to_team2.auth, Some(Some(team2)));
    }

    #[test]
    fn upgrading_an_older_stash_does_not_revive_logged_out_people() {
        let alice = login("alice");
        let bob = login("bob");
        // alice 在 Codex 里登出后切到了 bob：暂存里没有她，live 里是 bob。
        let stash = stash_file(json!({})).loaded([&alice, &bob], Some(&bob));
        assert!(stash.logins.is_empty());
    }

    #[test]
    fn upgraded_stash_files_are_left_as_they_are() {
        let plus = workspace_login("same-person", "ws-plus");
        let team = workspace_login("same-person", "ws-team");
        let stash = ready().loaded([&plus, &team], Some(&plus));
        assert!(stash.initialized);
        assert!(
            stash.logins.is_empty(),
            "a later logout of the Team login sticks"
        );
    }

    #[test]
    fn a_card_without_its_own_login_follows_the_live_one() {
        let alice = login("alice");
        let empty = json!({});
        let plan = plan(input(
            Some(&alice),
            AuthTarget::Official { row_auth: &empty },
            ready(),
        ));
        assert_eq!(plan.auth, None);
    }

    #[test]
    fn an_api_key_official_card_always_writes_its_key_and_stashes_the_login() {
        let alice = login("alice");
        let api = json!({ "OPENAI_API_KEY": "sk-openai" });
        let plan = plan(input(
            Some(&alice),
            AuthTarget::Official { row_auth: &api },
            ready(),
        ));
        assert_eq!(plan.auth, Some(Some(api)));
        assert!(plan.stash.unwrap().logins.contains_key(&key("alice")));
    }

    #[test]
    fn only_provable_residue_is_deleted() {
        let empty = json!({});
        let keys = vec!["sk-relay".to_string()];
        let residue = json!({ "OPENAI_API_KEY": "sk-relay" });
        let own = json!({ "OPENAI_API_KEY": "sk-my-own-openai-key" });

        let cleared = plan(AuthInput {
            third_party_keys: &keys,
            ..input(
                Some(&residue),
                AuthTarget::Official { row_auth: &empty },
                ready(),
            )
        });
        assert_eq!(cleared.auth, Some(None), "old third-party key is removed");

        let kept = plan(AuthInput {
            third_party_keys: &keys,
            ..input(
                Some(&own),
                AuthTarget::Official { row_auth: &empty },
                ready(),
            )
        });
        assert_eq!(kept.auth, None, "the user's own API key login stays");
    }

    /// 拼一份证明：key 的摘要 + 意图 + 声明它的行 + 被换下去的登录。
    fn record_of(
        written: &Value,
        intent: TakeoverIntent,
        provider: &str,
        displaced: Option<String>,
    ) -> TakeoverRecord {
        let key = extract_codex_auth_api_key(written).expect("a key-only payload");
        TakeoverRecord {
            version: TakeoverRecord::VERSION,
            key_sha256: digest(Some(key.as_bytes())).expect("digest"),
            intent,
            provider_id: Some(provider.to_string()),
            displaced,
        }
    }

    /// CC Switch 写接管期占位时留下的证明：key 的摘要 + 被换下去的登录。
    fn takeover_of(written: &Value, displaced: &Value) -> TakeoverRecord {
        record_of(
            written,
            TakeoverIntent::Takeover,
            "codex-official",
            Some(identity(displaced)),
        )
    }

    /// #8390：接管期把原生登录换成占位 Key，退出 / 回到直连时把登录还回去。
    ///
    /// review #10342（补）：只有「保留登录」才还。关闭保留时手动退出路由（`EXIT`，不是退出
    /// 应用的 `DETACH`）照设置删掉 `auth.json`，被换下去的登录留在暂存里，切回官方卡时照常
    /// 还原。
    #[test]
    fn a_taken_over_placeholder_is_not_a_native_login() {
        let alice = login("alice");
        // 官方卡行里声明的是那个占位 Key（旧版写脏的行）。
        let row = json!({ "OPENAI_API_KEY": "wbk-placeholder" });
        // 进入路由时 CC Switch 写下的占位：只有 Key，没有登录材料。
        let placeholder = json!({ "OPENAI_API_KEY": "wbk-placeholder" });
        let record = takeover_of(&placeholder, &alice);
        let mut stash = ready();
        stash.put(&alice);

        for target in [
            AuthTarget::Official { row_auth: &row },
            AuthTarget::ThirdParty { preserve: true },
        ] {
            let back = plan(AuthInput {
                takeover: Some(&record),
                ..input(Some(&placeholder), target, stash.clone())
            });
            assert_eq!(
                back.auth,
                Some(Some(alice.clone())),
                "{target:?}: the displaced login comes back"
            );
            assert!(
                back.stash.expect("stash emptied").logins.is_empty(),
                "{target:?}: the login is taken, not copied"
            );
            assert!(back.login_on_disk, "{target:?}");
        }

        // review #10342：保留登录**关闭**时手动退出路由（`EXIT`，不是退出应用的
        // `DETACH`）不能还——那是用户要的第三方直连现场，照 v3.20.1 删掉 `auth.json`
        //（占位 Key 一起没），被换下去的原生登录留在暂存里。
        let exit = plan(AuthInput {
            takeover: Some(&record),
            ..input(
                Some(&placeholder),
                AuthTarget::ThirdParty { preserve: false },
                stash.clone(),
            )
        });
        assert_eq!(
            exit.auth,
            Some(None),
            "preserve off deletes auth.json, the placeholder key included"
        );
        assert_eq!(
            exit.stash, None,
            "the displaced login is neither taken nor rewritten"
        );
        assert!(!exit.login_on_disk, "no login is left on disk");

        // 原登录没被取走：切回一张跟随 Codex 登录的官方卡照常还原（#8390 的目的还在）。
        let empty_row = json!({});
        let back = plan(input(
            None,
            AuthTarget::Official {
                row_auth: &empty_row,
            },
            stash,
        ));
        assert_eq!(
            back.auth,
            Some(Some(alice)),
            "the login is still stashed after a preservation-off exit"
        );
    }

    /// 没有归属证明的纯 Key 是用户自己的登录（`codex login --api-key`）：按原生登录处理，
    /// 行里的 Key 照写，登录进暂存（review #8929 的 P2-1）。
    #[test]
    fn a_key_only_live_without_proof_stays_native() {
        let own = json!({ "OPENAI_API_KEY": "sk-my-own" });
        let row = json!({ "OPENAI_API_KEY": "wbk-placeholder" });
        let record = takeover_of(&row, &workspace_login("someone", "ws-other"));
        // 摘要对不上的证明也不算。
        let back = plan(AuthInput {
            takeover: Some(&record),
            ..input(Some(&own), AuthTarget::Official { row_auth: &row }, ready())
        });
        assert_eq!(
            back.auth,
            Some(Some(row)),
            "the card's own key is what a direct detach writes"
        );
        let stash = back.stash.expect("the user's own login is stashed");
        assert!(stash.logins.contains_key("api-key"), "stashed, not lost");
    }

    /// 证明只能证明「这份 Key 是 CC Switch 写的」；占位本身不是登出，离开官方卡时不能
    /// 因此作废暂存里的登录（报告者实测的 `logins 1 → 0`）。
    #[test]
    fn a_taken_over_placeholder_does_not_invalidate_the_stash() {
        let alice = login("alice");
        let row = json!({ "OPENAI_API_KEY": "wbk-placeholder" });
        let placeholder = json!({ "OPENAI_API_KEY": "wbk-placeholder" });
        let record = takeover_of(&placeholder, &alice);
        let mut stash = ready();
        stash.put(&alice);

        let away = plan(AuthInput {
            takeover: Some(&record),
            leaving_official: Some(&row),
            ..input(
                Some(&placeholder),
                AuthTarget::ThirdParty { preserve: true },
                stash,
            )
        });
        assert_eq!(away.auth, Some(Some(alice.clone())));
        assert!(away.stash.expect("stash written").logins.is_empty());
    }

    /// 暂存里没有可还原的登录时照旧按行里的 Key 处理，不会写出一份空 auth.json。
    #[test]
    fn a_taken_over_placeholder_without_a_stashed_login_keeps_the_row_key() {
        let row = json!({ "OPENAI_API_KEY": "wbk-placeholder" });
        let placeholder = json!({ "OPENAI_API_KEY": "wbk-placeholder" });
        let record = record_of(
            &placeholder,
            TakeoverIntent::Takeover,
            "codex-official",
            None,
        );

        let back = plan(AuthInput {
            takeover: Some(&record),
            ..input(
                Some(&placeholder),
                AuthTarget::Official { row_auth: &row },
                ready(),
            )
        });
        assert_eq!(back.auth, Some(Some(row)));
        assert_eq!(back.stash, None);
    }

    /// 暂存里的登录已经过期：不还回去（#8573 的理由），留在暂存里等切回官方卡。
    #[test]
    fn an_expired_displaced_login_is_not_restored() {
        let stale = with_access_exp(login("alice"), NOW - 60);
        let row = json!({ "OPENAI_API_KEY": "wbk-placeholder" });
        let placeholder = json!({ "OPENAI_API_KEY": "wbk-placeholder" });
        let record = takeover_of(&placeholder, &stale);
        let mut stash = ready();
        stash.put(&stale);

        let back = plan(AuthInput {
            takeover: Some(&record),
            ..input(
                Some(&placeholder),
                AuthTarget::Official { row_auth: &row },
                stash.clone(),
            )
        });
        assert_eq!(back.auth, Some(Some(row)), "the row key stays");
        assert_eq!(back.stash, None, "the stale login stays stashed");
    }

    /// 证明的版本认不出：不认它是 CC Switch 写的。
    #[test]
    fn a_record_from_another_version_does_not_own_the_key() {
        let placeholder = json!({ "OPENAI_API_KEY": "wbk-placeholder" });
        let mut record = takeover_of(&placeholder, &login("alice"));
        record.version += 1;
        assert!(!record.owns("wbk-placeholder"));
    }

    /// review #8390 第 2 条：官方 API Key 卡自己声明的 Key 与「接管期占位」是两种意图。
    /// 意图是 `OfficialApiKey` 时退出不还原登录——卡里的 Key 是用户配置的凭据。
    #[test]
    fn an_official_api_key_record_keeps_the_card_key() {
        let alice = login("alice");
        let row = json!({ "OPENAI_API_KEY": "sk-official" });
        let record = record_of(
            &row,
            TakeoverIntent::OfficialApiKey,
            "codex-official",
            Some(identity(&alice)),
        );
        let mut stash = ready();
        stash.put(&alice);

        let back = plan(AuthInput {
            takeover: Some(&record),
            ..input(Some(&row), AuthTarget::Official { row_auth: &row }, stash)
        });
        assert_eq!(
            back.auth,
            Some(Some(row.clone())),
            "the card's own key is what the target card declares"
        );
        assert_eq!(back.stash, None, "the stashed login is untouched");
    }

    /// review #8390 第 3 条：**证明跟着 Key 走，不跟着卡走**。接管期用户切到另一张卡
    /// （两张卡共用同一份 Key）时，退出仍要认得出这是占位、把被顶掉的登录还回来；否则
    /// 客户端会停在「直连地址 + 占位 Key」上继续 401。
    #[test]
    fn a_record_follows_the_key_across_cards() {
        let alice = login("alice");
        let row = json!({ "OPENAI_API_KEY": "wbk-placeholder" });
        let record = takeover_of(&row, &alice);
        assert_eq!(record.provider_id.as_deref(), Some("codex-official"));
        assert!(
            record.owns("wbk-placeholder"),
            "the proof is bound to the key, not to the card"
        );

        let mut stash = ready();
        stash.put(&alice);
        let back = plan(AuthInput {
            takeover: Some(&record),
            ..input(Some(&row), AuthTarget::Official { row_auth: &row }, stash)
        });
        assert_eq!(
            back.auth,
            Some(Some(alice)),
            "switching to another card still restores the displaced login"
        );
    }

    /// review #8390 第 2 条：恢复把当前 Key 放进共享槽之后，**从恢复回到一次切卡**要真的
    /// 能用上它。`official()` 在行里没有登录（跟随 Codex 登录）时取 `stash.last`，所以
    /// 共享槽必须能被 `last` 指到、并被写回 `auth.json`。
    #[test]
    fn the_shared_api_key_slot_is_written_back_when_the_card_follows_codex() {
        let key = json!({ "OPENAI_API_KEY": "sk-restored" });
        let empty_row = json!({});
        let mut stash = ready();
        stash.logins.insert("api-key".to_string(), key.clone());
        stash.last = Some("api-key".to_string());

        let back = plan(input(
            None,
            AuthTarget::Official {
                row_auth: &empty_row,
            },
            stash,
        ));
        assert_eq!(
            back.auth,
            Some(Some(key)),
            "the saved key comes back when the card follows Codex's login"
        );
    }

    /// 取走一条登录时必须顺带清掉指向它的 `last`，否则后续「跟随 Codex 登录」的卡会拿着
    /// 一个不存在的身份去取，谁也还原不了。
    #[test]
    fn taking_a_login_clears_the_matching_last_pointer() {
        let alice = login("alice");
        let mut stash = ready();
        stash.put(&alice);
        let id = identity(&alice);
        assert_eq!(stash.last.as_deref(), Some(id.as_str()));

        assert!(stash.take(&id).is_some());
        assert_eq!(stash.last, None, "last no longer points at a removed login");
        assert!(stash.logins.is_empty());
    }

    #[test]
    fn managed_logins_are_cleared_and_never_stashed() {
        let managed = login("managed");
        let empty = json!({});
        for target in [
            AuthTarget::ThirdParty { preserve: true },
            AuthTarget::ProxyThirdParty {
                restore_last: false,
            },
            AuthTarget::Official { row_auth: &empty },
        ] {
            let plan = plan(AuthInput {
                live_is_managed: true,
                ..input(Some(&managed), target, ready())
            });
            assert_eq!(plan.auth, Some(None), "{target:?}");
            assert_eq!(plan.stash, None, "{target:?}");
        }
    }

    #[test]
    fn the_proxy_never_touches_the_native_login() {
        let alice = login("alice");
        let bob = login("bob");
        let mut stash = ready();
        stash.put(&bob);
        for restore_last in [false, true] {
            let plan = plan(input(
                Some(&alice),
                AuthTarget::ProxyThirdParty { restore_last },
                stash.clone(),
            ));
            assert_eq!(plan.auth, None, "restore_last={restore_last}");
            assert_eq!(plan.stash, None, "restore_last={restore_last}");
            assert!(plan.login_on_disk);
        }
    }

    /// 旧版退出时分离把登录暂存走了：进入、接上代理时还回去，只还一次（#8431）。
    #[test]
    fn attaching_the_proxy_gives_back_the_last_stashed_login() {
        let alice = login("alice");
        let mut stash = ready();
        stash.put(&alice);

        let attach = plan(input(
            None,
            AuthTarget::ProxyThirdParty { restore_last: true },
            stash.clone(),
        ));
        assert_eq!(attach.auth, Some(Some(alice.clone())));
        assert!(attach.login_on_disk);
        let after = attach.stash.expect("stash emptied");
        assert!(after.logins.is_empty() && after.last.is_none());

        // 换路由等其它代理写入照旧不动 auth.json。
        let route = plan(input(
            None,
            AuthTarget::ProxyThirdParty {
                restore_last: false,
            },
            stash,
        ));
        assert_eq!(route.auth, None);
        assert!(!route.login_on_disk);

        // 暂存里没有最近一次的登录：什么都不写。
        let nothing = plan(input(
            None,
            AuthTarget::ProxyThirdParty { restore_last: true },
            ready(),
        ));
        assert_eq!(nothing.auth, None);
    }

    #[test]
    fn an_expired_stashed_login_is_not_given_back_to_the_proxy() {
        let stale = with_access_exp(login("alice"), NOW - 60);
        let mut stash = ready();
        stash.put(&stale);

        let attach = plan(input(
            None,
            AuthTarget::ProxyThirdParty { restore_last: true },
            stash.clone(),
        ));
        assert_eq!(attach.auth, None, "auth.json stays absent");
        assert!(!attach.login_on_disk);
        assert_eq!(attach.stash, None, "the login stays in the stash");

        // 切回官方卡照常还回去（Codex 自己会提示重新登录）。
        let empty = json!({});
        let back = plan(input(
            None,
            AuthTarget::Official { row_auth: &empty },
            stash,
        ));
        assert_eq!(back.auth, Some(Some(stale)));

        // 还没过期的照还。
        let fresh = with_access_exp(login("bob"), NOW + 3600);
        let mut stash = ready();
        stash.put(&fresh);
        let attach = plan(input(
            None,
            AuthTarget::ProxyThirdParty { restore_last: true },
            stash,
        ));
        assert_eq!(attach.auth, Some(Some(fresh)));
    }
}
