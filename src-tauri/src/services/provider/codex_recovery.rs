//! #8390 的恢复入口：把「Codex 登录态被占位 Key 覆盖」的现场检测出来，并从登录暂存
//! （`codex-login-stash.json`）或托管账号备份（`codex_oauth_auth.json`）一键还原。
//!
//! 自动还原只认「有归属证明」的新现场。4.0.12 / 4.0.13 写坏的旧现场没有证明，本模块不猜
//! 那份 Key 是谁写的，而是把**能还原的登录**列出来，由用户明确选择后再写入。
//!
//! 预览（[`preview`]）只读、只返回脱敏元数据；真正的写入在 [`restore_stash`] /
//! [`restore_managed`] 里，并且要求调用方回传预览时看到的文件摘要（快照），防止预览到提交
//! 之间文件被别的程序改过。

use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use serde::Serialize;
use serde_json::Value;

use crate::codex_config::{
    codex_auth_has_credential_login_material, codex_live_auth_is_stale_third_party_residue,
    codex_managed_oauth_marker_bytes, extract_codex_auth_api_key, get_codex_auth_path,
    get_codex_auth_takeover_record_path, get_codex_managed_oauth_live_auth_marker_path,
};
use crate::config::sorted_json_bytes;
use crate::database::Database;
use crate::error::AppError;
use crate::live::engine::{digest, read_current, DeviceStore};
use crate::live::patch::{Guarded, WholeFile};
use crate::mode::operation::{AppWrite, FileChange};
use crate::mode::state::PendingTarget;
use crate::provider::Provider;

use super::codex_login::{identity, LoginStash, TakeoverIntent, TakeoverRecord, STASH_FILENAME};

/// 纯 Key 登录在暂存里的共享槽位（和 `codex_login::identity()` 的约定一致）。
const API_KEY_SLOT: &str = "api-key";

/// 预览里的一条候选：只带元数据，不带 token / key。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub struct StashCandidate {
    /// 不透明 ID（身份字符串的摘要），提交时原样带回来。
    pub id: String,
    /// 脱敏用户。
    pub user: String,
    /// ChatGPT workspace（`tokens.account_id`）。
    pub account: String,
    /// access_token 的 `exp`（秒）；解不出为 `None`。
    ///
    /// 只用来提示「access token 已过期，恢复后由 Codex 自行刷新」，**不参与**「这份登录
    /// 能不能恢复」的判断：写回 `auth.json` 的是一份可刷新的登录。
    pub expires_at: Option<i64>,
}

/// 托管账号备份里的一条候选。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub struct ManagedCandidate {
    pub id: String,
    pub display_name: String,
    /// 旧账号缺少持久化的 id_token：需要重新登录一次才能用。
    pub reauth_required: bool,
    pub identity_snapshot: Option<String>,
}

/// 一次预览：候选 + 五个快照（提交时原样带回来做并发校验）。
///
/// `takeover_snapshot` 是接管期证明（`codex-auth-takeover.json`）的摘要。恢复提交会删掉
/// 这份证明，所以必须核对它是预览时的那一份：否则「预览 → 期间发生一次新的接管 → 点下
/// 确认」会把新接管写下的证明删掉，让新现场失去自动还原能力。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub struct RestorePreview {
    pub candidates: Vec<StashCandidate>,
    pub managed_candidates: Vec<ManagedCandidate>,
    pub auth_snapshot: Option<String>,
    pub stash_snapshot: Option<String>,
    pub takeover_snapshot: Option<String>,
    pub context_snapshot: Option<String>,
    pub managed_snapshot: Option<String>,
}

/// 登录态被占位 Key 覆盖的检测结果（给 UI 的横幅用）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TakeoverStatus {
    /// `auth.json` 现在是「只有纯 Key、没有任何登录材料」。
    pub placeholder: bool,
    /// 这份 Key 有归属证明，而且意图是临时接管（新现场，退出时会自动还原）。
    pub proven: bool,
    /// 这份 Key 就是**当前生效卡**声明的（用户自己配置的凭据，不是接管期占位）。
    /// 路由态下生效的是路由卡，不是直连指针指的那张（见 [`status`]）。
    pub declared_by_card: bool,
    /// 暂存里可还原的登录数。
    pub stash_candidates: usize,
    /// 托管账号备份里的账号数。
    pub managed_candidates: usize,
    /// 需要用户处理：**有证据**说明有登录被顶掉了（有接管证明，或本机存着可还原的登录）。
    /// 只是「auth.json 里是纯 Key」不算——那可能正是用户自己配置的凭据；当前生效卡自己
    /// 声明的 Key 也不算（路由运行期间 `auth.json` 就该是这张卡的 Key）。
    pub needs_recovery: bool,
}

/// 读登录暂存的真实结果：`Ok(None)` 是文件不存在，读到但解析不了是 `Err`。
///
/// 只读路径（预览、横幅、[`restore_stash`] 找候选）继续把坏文件当空的：不写就不丢东西。
/// 写入路径（[`commit_restore`]）必须拿到这个 `Err` 并停下——按空暂存写回会把坏文件里
/// 还读得出来的登录整份覆盖掉，而 `expected_pre` 只比「文件有没有变」，坏文件没变照样放行。
fn load_stash(path: &std::path::Path) -> Result<Option<LoginStash>, AppError> {
    let bytes = read_current(path).map_err(|err| {
        AppError::Message(format!(
            "读不出 Codex 登录暂存 {}：{err}。本次没有写入任何文件，请检查这个文件的权限后重试",
            path.display()
        ))
    })?;
    let Some(bytes) = bytes else {
        return Ok(None);
    };
    let mut stash: LoginStash = serde_json::from_slice(&bytes).map_err(|err| {
        AppError::Message(format!(
            "Codex 登录暂存 {} 无法解析（{err}）。里面可能还有能还原的登录，按空暂存写回会把它覆盖掉，所以本次没有写入任何文件；确认不再需要这份暂存后，删除这个文件再恢复",
            path.display()
        ))
    })?;
    stash.initialized = true;
    Ok(Some(stash))
}

/// 读登录暂存；文件不存在 / 解析不了时按空处理（预览不写，坏文件不阻塞）。
fn read_stash() -> LoginStash {
    let path = DeviceStore::for_device().file(STASH_FILENAME);
    let mut stash = load_stash(&path).ok().flatten().unwrap_or_default();
    stash.initialized = true;
    stash
}

fn read_record() -> Option<TakeoverRecord> {
    let path = get_codex_auth_takeover_record_path();
    read_current(&path)
        .ok()
        .flatten()
        .and_then(|bytes| serde_json::from_slice::<TakeoverRecord>(&bytes).ok())
}

fn live_auth() -> Option<Value> {
    read_current(&get_codex_auth_path())
        .ok()
        .flatten()
        .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
}

/// `auth.json` 里现在是不是「只有纯 Key、没有任何登录材料」。
fn is_placeholder(live: Option<&Value>) -> bool {
    live.is_some_and(codex_live_auth_is_stale_third_party_residue)
}

fn access_token_expiry(auth: &Value) -> Option<i64> {
    auth.pointer("/tokens/access_token")
        .and_then(Value::as_str)
        .and_then(|token| token.split('.').nth(1))
        .and_then(|payload| URL_SAFE_NO_PAD.decode(payload.trim_end_matches('=')).ok())
        .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
        .and_then(|claims| claims.get("exp").and_then(Value::as_i64))
}

/// 候选能不能恢复：**只看刷新凭据**，不看 access_token 的 `exp`。
///
/// 写回 `auth.json` 的是一份可刷新的登录：只要 `refresh_token` 还在，Codex CLI 会自己
/// 换一枚新的 access_token。所以「access token 过期」不是判死一份登录的理由——那正是本
/// 模块要救的现场。
fn candidate_is_restorable(auth: &Value) -> bool {
    auth.pointer("/tokens/refresh_token")
        .and_then(Value::as_str)
        .is_some_and(|token| !token.trim().is_empty())
}

/// access_token 是否已经过期（或根本解不出有效期）。
///
/// 只影响提示文案，不影响 [`candidate_is_restorable`] 的结论。
fn access_token_is_expired(expires_at: Option<i64>, now: i64) -> bool {
    expires_at.is_none_or(|expiry| expiry <= now)
}

fn candidate_id(identity: &str) -> String {
    digest(Some(identity.as_bytes())).unwrap_or_default()
}

/// 暂存里能还原的登录：形状完整（用户 + workspace + refresh token）而且能解出身份。
///
/// 注意这里**不按 `exp` 过滤**：access_token 过期、或 `exp` 解不出来的条目照样是候选，
/// 因为它们带着 refresh_token，写回去之后由 Codex 自己刷新。
fn stash_candidates(stash: &LoginStash) -> Vec<(StashCandidate, String)> {
    stash
        .logins
        .iter()
        .filter_map(|(key, auth)| {
            if !codex_auth_has_credential_login_material(auth)
                || !candidate_is_restorable(auth)
                || identity(auth) != *key
            {
                return None;
            }
            let account = auth
                .pointer("/tokens/account_id")
                .and_then(Value::as_str)?
                .trim()
                .to_string();
            let user = crate::codex_config::extract_codex_auth_user_identity(auth)
                .unwrap_or_else(|| "-".to_string());
            Some((
                StashCandidate {
                    id: candidate_id(key),
                    user,
                    account,
                    expires_at: access_token_expiry(auth),
                },
                key.clone(),
            ))
        })
        .collect()
}

/// 预览：只读，返回候选和五个文件快照。
pub async fn preview(
    manager: &crate::proxy::providers::codex_oauth_auth::CodexOAuthManager,
) -> Result<RestorePreview, AppError> {
    let stash = read_stash();
    let store = DeviceStore::for_device();
    // 账号字段和令牌代次都取自 manager 的**同一次** `accounts.read()`：先收账号、再逐个取代次
    // 的写法会让两次读之间的一次刷新混进同一份指纹，提交核对于是误报「预览之后换过」。
    //
    // 预览时还没有取令牌，代次就按当前存储里的值记（取凭据时若发生轮换，提交前那次核对
    // 就会发现）。
    let managed_candidates = manager
        .account_identities()
        .await
        .into_iter()
        .map(|identity| {
            let account = identity.account;
            ManagedCandidate {
                identity_snapshot: Some(account_fingerprint(
                    &account.id,
                    &account.login,
                    account.authenticated_at,
                    account.reauth_required,
                    identity.token_generation,
                )),
                id: account.id,
                display_name: account.login,
                reauth_required: account.reauth_required,
            }
        })
        .collect();

    Ok(RestorePreview {
        candidates: stash_candidates(&stash)
            .into_iter()
            .map(|(c, _)| c)
            .collect(),
        managed_candidates,
        auth_snapshot: digest(
            read_current(&get_codex_auth_path())
                .ok()
                .flatten()
                .as_deref(),
        ),
        stash_snapshot: digest(
            read_current(&store.file(STASH_FILENAME))
                .ok()
                .flatten()
                .as_deref(),
        ),
        takeover_snapshot: digest(
            read_current(&get_codex_auth_takeover_record_path())
                .ok()
                .flatten()
                .as_deref(),
        ),
        context_snapshot: digest(read_current(&store.state_path()).ok().flatten().as_deref()),
        managed_snapshot: digest(
            read_current(&crate::config::get_app_config_dir().join("codex_oauth_auth.json"))
                .ok()
                .flatten()
                .as_deref(),
        ),
    })
}

/// 现在 Codex 的客户端文件照着的那张卡：接上代理时是路由卡，其余情况（直连、退出 CC Switch
/// 时的分离）是直连指针指向的那张。
///
/// 不能直接用 `mode::current::provider_in_use`：它在 `mode == Proxy` 时一律回路由卡，而分离
/// 之后客户端文件其实指向直连卡（`attached == false`，`DETACH` 写的就是直连卡），那时
/// `auth.json` 里的 Key 来自直连卡，拿路由卡去比会把正常状态又报成「被覆盖」。
fn effective_card(db: &Database) -> Option<Provider> {
    let app = crate::app_config::AppType::Codex;
    let mode = crate::mode::current::mode_state(&app);
    if mode.is_proxy() && mode.attached {
        if let Some(route) = mode.proxy_route.as_deref() {
            if let Ok(Some(provider)) = db.get_provider_by_id(route, &app) {
                return Some(provider);
            }
        }
    }
    crate::mode::current::direct_provider(db, &app)
        .ok()
        .flatten()
}

/// 检测：给 UI 横幅用。
///
/// 横幅不能只看「`auth.json` 里是纯 Key」：用户自己 `codex login --api-key`、或者卡里就是
/// 声明了一个 Key 时，形状完全一样。所以 `needs_recovery` 必须有证据——有接管证明，或者
/// 本机存着可还原的登录——才为真；`declared_by_card` 则让文案能承认「这是卡里声明的 Key」。
pub async fn status(
    db: &Database,
    manager: &crate::proxy::providers::codex_oauth_auth::CodexOAuthManager,
) -> TakeoverStatus {
    let live = live_auth();
    let placeholder = is_placeholder(live.as_ref());
    // 声明这份 Key 的卡要按**当前生效**的那张取：路由态下生效的是路由卡（写入侧
    // `Target::Proxy` 用 `AuthGoal::Official(row_auth(route))` 写的就是它的 Key），直连指针
    // 指的可能是另一张。只读直连指针时路由运行期间取到的卡根本不声明这份 Key，
    // `declared_by_card` 落空，横幅就把正常状态报成「被覆盖」。
    let declared_key = if placeholder {
        effective_card(db).and_then(|provider| {
            provider
                .settings_config
                .get("auth")
                .and_then(extract_codex_auth_api_key)
        })
    } else {
        None
    };
    // 两个候选都只在占位形状下才去看文件 / 账号列表（`classify` 里也会再收敛一次）。
    let stash_candidates = if placeholder {
        stash_candidates(&read_stash()).len()
    } else {
        0
    };
    let managed_candidates = if placeholder {
        manager.list_accounts().await.len()
    } else {
        0
    };
    let record = if placeholder { read_record() } else { None };
    // 路由是不是真的挂着：只有这种状态下「卡里声明了这个 Key」才是**预期**的
    // （`Target::Proxy` 把路由卡的 Key 写进 `auth.json`）。没接路由时，同样的形态要按老现场
    // 处理——卡里也声明着那份占位 Key 正是 4.0.12 / 4.0.13 写坏的样子。
    let routing_active = {
        let app = crate::app_config::AppType::Codex;
        let mode = crate::mode::current::mode_state(&app);
        mode.is_proxy() && mode.attached
    };
    classify(
        live.as_ref(),
        record.as_ref(),
        declared_key.as_deref(),
        stash_candidates,
        managed_candidates,
        routing_active,
    )
}

/// [`status`] 的判定部分：输入是已经读好的事实，方便直接单测（构造 `Database` + manager
/// 太贵，而且判定本身与它们无关）。
///
/// 三层证据各自独立：
/// - `proven`：「CC Switch 在接管期写进来的占位」。必须同时对上版本、意图是接管、**摘要等于
///   live 里这份 Key**。只看 intent 的话，一份指向旧 Key 的残留证明就会把用户自己的合法 Key
///   报成被覆盖（review 第 4 条）。
/// - `declared_by_card`：live 里的 Key 就是当前生效卡声明的凭据。**只有在路由挂着的**时候它
///   才说明「这是预期状态」（`Target::Proxy` 写的就是路由卡的 Key）。没接路由时同样的形态要按
///   老现场处理：卡里声明着那份占位 Key 正是 4.0.12 / 4.0.13 写坏的样子，而「本机还有可还原
///   的登录」就是要提示的那件事（`issue_8390_an_old_site_is_detected` 锁的就是这条）。
/// - `needs_recovery`：`proven` / 暂存 / 托管三者之一 + **路由挂着时排除 `declared_by_card`**。
///   一次进入路由 / 接上代理的写操作会把意图记成 `Takeover`（`takeover_after` 对
///   `ENTER`/`ATTACH` 的单向升级），所以路由到一张声明了 API Key 的官方卡时，`proven` 在路由
///   运行**全程**为真；此时 `auth.json` 就是这张卡自己的 Key，报成「被覆盖」并给出恢复按钮，
///   会把 OAuth 登录写进修好的 `auth.json`，而 `config.toml` 还指着本地代理。
///
///   写侧**故意**保留那份 `Takeover` 意图（`codex_direct::takeover_op` 只排除 `DETACH`）：
///   它是退出路由时把暂存里的原生登录还回去的唯一凭据。所以「卡自己的 Key 被记成接管」由这里
///   的 `declared_by_card` + `routing_active` 兜住，而不是回头去改写入侧的意图。
fn classify(
    live: Option<&Value>,
    record: Option<&TakeoverRecord>,
    declared_key: Option<&str>,
    stash_candidates: usize,
    managed_candidates: usize,
    routing_active: bool,
) -> TakeoverStatus {
    let placeholder = is_placeholder(live);
    let live_key = live.and_then(extract_codex_auth_api_key);
    let proven = placeholder
        && live_key.as_deref().is_some_and(|key| {
            record
                .is_some_and(|record| record.intent == TakeoverIntent::Takeover && record.owns(key))
        });
    let declared_by_card = placeholder
        && live_key
            .as_deref()
            .is_some_and(|key| declared_key == Some(key));
    // 证明自己说「这份 Key 是卡自己的凭据」（`OfficialApiKey`，分离 / 普通切卡写的）：
    // 那是终态，不是把登录顶掉的占位。老现场没有证明，所以不受这条影响。
    let proved_card_owned = placeholder
        && live_key.as_deref().is_some_and(|key| {
            record.is_some_and(|record| {
                record.intent == TakeoverIntent::OfficialApiKey && record.owns(key)
            })
        });
    let (stash_candidates, managed_candidates) = if placeholder {
        (stash_candidates, managed_candidates)
    } else {
        (0, 0)
    };
    TakeoverStatus {
        placeholder,
        proven,
        declared_by_card,
        stash_candidates,
        managed_candidates,
        // 三种「预期状态」都不报：
        // - 证明说这份 Key 是卡自己的（`OfficialApiKey`，分离 / 普通切卡的终态）；
        // - 路由挂着、且这份 Key 就是路由卡声明的（进路由时写下的占位属正常）；
        // - 不是占位形状。
        // 老现场（没有证明）不受前两条影响，仍然给出恢复入口。
        needs_recovery: placeholder
            && !proved_card_owned
            && !(routing_active && declared_by_card)
            && (proven || stash_candidates > 0 || managed_candidates > 0),
    }
}

/// 预览到提交之间的文件快照校验：**读一次**，既用来给友好报错，也作为 `Guarded` 的写入
/// 前提原样交回去。
///
/// 不能「先检查、再重新读一遍当前提」：中间那一小段里 Codex 若更新了登录，第二次读到的
/// 摘要就成了写入前提，恢复会心安理得地覆盖掉那次更新（review 指出的并发覆盖窗口）。
fn expected_pre(
    label: &str,
    snapshot: Option<&str>,
    path: &std::path::Path,
) -> Result<Option<String>, AppError> {
    let actual = digest(read_current(path).ok().flatten().as_deref());
    if actual.as_deref() != snapshot {
        return Err(AppError::Message(format!(
            "{label} 在预览之后被改过，本次没有写入任何文件。请重新打开恢复对话框"
        )));
    }
    Ok(actual)
}

/// 不做写入前提的只读核对（托管账号备份只读不写）。
fn ensure_unchanged(
    label: &str,
    expected: Option<&str>,
    path: &std::path::Path,
) -> Result<(), AppError> {
    expected_pre(label, expected, path).map(|_| ())
}

/// 托管账号的指纹：账号 id、显示名、认证时间、「是否需要重新登录」，以及**令牌代次**
/// （`token_updated_at_ms`）一起摘要。
///
/// 只摘要 `account_id` 认不出「同一个 id 被删掉又重建」；只看显示名 / 认证时间认不出
/// 「令牌被刷新轮换」——轮换时这几个字段都不变，只有代次会前进。所以代次必须在指纹里。
fn account_fingerprint(
    id: &str,
    login: &str,
    authenticated_at: i64,
    reauth_required: bool,
    token_generation: i64,
) -> String {
    let material =
        format!("{id}\n{login}\n{authenticated_at}\n{reauth_required}\n{token_generation}");
    digest(Some(material.as_bytes())).unwrap_or_default()
}

/// 当前这份账号的指纹；账号不在了就是 `None`。
///
/// 指纹的每个字段和令牌代次都来自 manager 的同一次读取
/// （`CodexOAuthManager::account_identity`），不会出现「代次是新一代、显示名是旧一代」的
/// 拼接。账号已经不存在时返回 `None`——不能把代次按 0 算出一份假指纹，那会把「账号已被
/// 删掉」和「账号换过」混成一回事。
async fn current_account_fingerprint(
    manager: &crate::proxy::providers::codex_oauth_auth::CodexOAuthManager,
    account_id: &str,
) -> Option<String> {
    manager.account_identity(account_id).await.map(|identity| {
        let account = identity.account;
        account_fingerprint(
            &account.id,
            &account.login,
            account.authenticated_at,
            account.reauth_required,
            identity.token_generation,
        )
    })
}

/// 账号身份快照：预览时记的是上面那个指纹，对不上就拒绝。
fn ensure_account_identity(
    identity_snapshot: Option<&str>,
    current: Option<&str>,
) -> Result<(), AppError> {
    if current != identity_snapshot {
        return Err(AppError::Message(
            "这个托管账号在预览之后换过（或对话框来自另一份账号列表），本次没有写入任何文件。请重新打开恢复对话框"
                .into(),
        ));
    }
    Ok(())
}

/// 纯 Key 在登录暂存里的槽位。
///
/// `api-key` 是 `codex_login::identity()` 给纯 Key 的唯一位置，切回 API Key 卡时按它写回去。
/// 恢复要覆盖 `auth.json`，所以**当前这份** Key 必须进共享槽（对话框承诺「保存当前 API
/// Key」，而只有共享槽会被写回来）。共享槽原本躺着**另一份** Key 时，先把那份挪到
/// `api-key:<摘要前 16 位>` 归档——两份都在本机，谁也不丢，当前这份仍然可被写回。
fn place_current_key(stash: &mut LoginStash, current: Value) {
    if let Some(existing) = stash.logins.get(API_KEY_SLOT) {
        if *existing != current {
            let archived = existing.clone();
            stash.logins.insert(archive_slot(&archived), archived);
        }
    }
    stash.logins.insert(API_KEY_SLOT.to_string(), current);
}

/// 归档槽位：`api-key:<sha256 前 16 位>`。只保存、不自动写回（写回只认共享槽）。
fn archive_slot(auth: &Value) -> String {
    let suffix = digest(Some(auth.to_string().as_bytes()))
        .unwrap_or_default()
        .chars()
        .take(16)
        .collect::<String>();
    format!("{API_KEY_SLOT}:{suffix}")
}

/// 托管恢复要随 `auth.json` 一起写下的标记字节。
///
/// 纯函数，只做「这次恢复该不该写标记」和标记内容的计算：`managed_account` 给的是托管账号
/// 的本地 ID 就是托管恢复，照 [`codex_managed_oauth_marker_bytes`] 的形状生成；从登录暂存
/// 恢复（`None`）不写标记——那里面的登录可能本来就是原生的，没有任何账号认领它。
///
/// 生成不出来（`auth` 不是托管账号的登录形状、或 `id_token` 里没有稳定用户身份）就报错，
/// 而不是「登录照写、不带标记」：标记缺失的托管 `auth.json` 认不出主人——
/// [`crate::codex_config::codex_live_auth_is_managed_chatgpt_login`] 直接返回 `false`，
/// Codex CLI 自己轮换出的 refresh token 采纳不回来（管理器缓存过期后只能重新登录），删账号
/// 时也清不掉这份 live auth。宁可这次恢复不写。
fn restore_marker_bytes(
    login: &Value,
    managed_account: Option<&str>,
) -> Result<Option<Vec<u8>>, AppError> {
    let Some(account_id) = managed_account else {
        return Ok(None);
    };
    let bytes = codex_managed_oauth_marker_bytes(login, account_id)
        .map_err(|err| {
            AppError::Message(format!(
                "写不出这个托管账号的托管标记：{err}。本次没有写入任何文件，请在认证中心重新登录这个账号"
            ))
        })?
        .ok_or_else(|| {
            AppError::Message(
                "恢复出来的登录不是托管账号的登录形状，写不出托管标记。本次没有写入任何文件，请在认证中心重新登录这个账号"
                    .into(),
            )
        })?;
    Ok(Some(bytes))
}

/// 把一份登录写回 `auth.json`：同时把当前那份纯 Key 存进暂存的 `api-key` 槽（不丢），
/// 并删掉接管期证明。所有文件都在同一个写事务里提交。
///
/// 参数多是因为两条恢复路径（登录暂存 / 托管账号备份）都要把预览时的快照全部带回来核对；
/// 拆结构体只会让调用方更难读。
#[allow(clippy::too_many_arguments)]
fn commit_restore(
    db: &Database,
    login: Value,
    consumed: Option<&str>,
    managed_account: Option<&str>,
    auth_snapshot: Option<&str>,
    stash_snapshot: Option<&str>,
    takeover_snapshot: Option<&str>,
    verify: Option<&dyn Fn() -> Result<(), AppError>>,
) -> Result<(), AppError> {
    let store = DeviceStore::for_device();
    let auth_path = get_codex_auth_path();
    let stash_path = store.file(STASH_FILENAME);
    let record_path = get_codex_auth_takeover_record_path();

    // 三个文件的摘要各读一次：检查用它，`Guarded` 的写入前提也用它。
    let auth_pre = expected_pre("auth.json", auth_snapshot, &auth_path)?;
    let stash_pre = expected_pre("Codex 登录暂存", stash_snapshot, &stash_path)?;
    // 证明文件也要对得上：期间发生过新的接管时，这里会直接拒绝，不删掉那份新证明。
    let record_pre = expected_pre("Codex 接管凭据证明", takeover_snapshot, &record_path)?;

    // 坏的暂存按空写回，会把里面还读得出来的登录一起覆盖掉（`expected_pre` 只管「文件有
    // 没有变」，坏文件从预览到提交没变照样放行）。文件不存在才是真的空暂存，可以建；
    // 读不出 / 解析不了就停在这里，一个文件都不写。
    let mut stash = load_stash(&stash_path)?.unwrap_or_default();
    if let Some(current) = live_auth() {
        if extract_codex_auth_api_key(&current).is_some()
            && !codex_auth_has_credential_login_material(&current)
        {
            // 当前这份纯 Key 也要留在本机（对话框承诺「保存当前 API Key」）。
            place_current_key(&mut stash, current);
        }
    }
    // 还原出去的那份登录要从暂存里**取走**：留着的话，Codex 之后刷新并轮换了令牌，用户
    // 再点一次恢复就会把已经作废的旧令牌写回去（review 指出的重复恢复隐患）。
    // 用 `take` 而不是 `remove`：它会顺带清掉指向这条的 `last`，否则 `last` 会指向一个
    // 已经不存在的身份，后续「跟随 Codex 登录」的卡会找不到任何可还原的登录。
    if let Some(id) = consumed {
        stash.take(id);
    }
    let stash_bytes = serde_json::to_vec_pretty(&stash)
        .map_err(|e| AppError::Message(format!("序列化 Codex 登录暂存失败: {e}")))?;
    let auth_bytes = sorted_json_bytes(&login)
        .map_err(|e| AppError::Message(format!("序列化 Codex 登录失败: {e}")))?;
    // 托管恢复：标记必须和 `auth.json` 一起落盘（同一批 `FileChange`），否则恢复出来的登录
    // 认不出主人——所有权谓词只看标记。生成不出来就在写任何文件之前停下。
    let marker_bytes = restore_marker_bytes(&login, managed_account)?;

    let auth_patch = Guarded {
        expected_pre: auth_pre,
        then: WholeFile::Write(auth_bytes),
    };
    let stash_patch = Guarded {
        expected_pre: stash_pre,
        then: WholeFile::Write(stash_bytes),
    };
    // 删除证明时也按预览快照做前提：`None` 表示预览时没有证明，期间冒出来的会被
    // `Guarded` 判成 Conflict（整批不写）。
    let record_patch = Guarded {
        expected_pre: record_pre,
        then: WholeFile::Delete,
    };
    // 标记不在预览快照里（预览只报五个快照），所以拿**提交时读到的那一份**当前提：读一次，
    // 既当检查也当 `Guarded` 的前提，读到写之间被别的程序改过就判 Conflict（整批不写）。
    // 不用 `None`（「预期不存在」）：那会把一份残留标记当成冲突，让恢复被它卡死；而
    // `auth.json` 已经换成这个账号的登录之后，标记跟着换成这个账号的正是要的语义。
    let marker_path = get_codex_managed_oauth_live_auth_marker_path();
    let marker_patch = match marker_bytes {
        Some(bytes) => Some(Guarded {
            expected_pre: digest(read_current(&marker_path)?.as_deref()),
            then: WholeFile::Write(bytes),
        }),
        // 从登录暂存恢复：不碰标记（连读都不读）。
        None => None,
    };

    let write = AppWrite::begin(db, "codex")?;
    // 最后一次核对放在写锁里、提交前的最后一步：账号代次 / 路由状态在这之后不可能再变
    // （托管路径还在账号刷新锁里，见 `with_valid_token_bundle`）。
    if let Some(verify) = verify {
        verify()?;
    }
    let mut changes: Vec<FileChange<'_>> = vec![
        FileChange {
            file: crate::live::engine::LiveFile::private(&auth_path),
            patch: &auth_patch,
        },
        FileChange {
            file: crate::live::engine::LiveFile::private(&stash_path),
            patch: &stash_patch,
        },
    ];
    changes.push(FileChange {
        file: crate::live::engine::LiveFile::private(&record_path),
        patch: &record_patch,
    });
    // 标记放最后：发布按顺序进行，`auth.json` 先落地，标记失败时不会留下「标记载着这个账号、
    // `auth.json` 还是占位 Key」的半成品。
    if let Some(patch) = &marker_patch {
        changes.push(FileChange {
            file: crate::live::engine::LiveFile::private(&marker_path),
            patch,
        });
    }
    write
        .run("restore-login", &changes, PendingTarget::pointer(None))
        .map(|_| ())
}

/// 从登录暂存还原选中的登录。
pub fn restore_stash(
    db: &Database,
    selected_id: &str,
    auth_snapshot: Option<&str>,
    stash_snapshot: Option<&str>,
    takeover_snapshot: Option<&str>,
) -> Result<(), AppError> {
    if !is_placeholder(live_auth().as_ref()) {
        return Err(AppError::Message(
            "Codex 当前的 auth.json 不是占位 Key，不需要恢复（可能已经在 Codex 里重新登录）".into(),
        ));
    }
    // 候选查找也要拿到真实的读取结果：坏暂存当成空的话，用户只会反复看到「这份登录已经
    // 不在暂存里」，而真正的原因（文件解析不了）永远说不出口。
    let stash = load_stash(&DeviceStore::for_device().file(STASH_FILENAME))?.unwrap_or_default();
    let (candidate, key) = stash_candidates(&stash)
        .into_iter()
        .find(|(candidate, _)| candidate.id == selected_id)
        .ok_or_else(|| AppError::Message("这份登录已经不在暂存里，请重新打开恢复对话框".into()))?;
    let login = stash
        .logins
        .get(&key)
        .cloned()
        .ok_or_else(|| AppError::Message("这份登录已经不在暂存里".into()))?;
    // 唯一能拒绝的理由是没有刷新凭据：access_token 过期并不等于这份登录没用，写回
    // `auth.json` 的是一份**可刷新**的登录，Codex 会自己换一枚新的 access_token。
    // `stash_candidates()` 已经把这种条目滤掉了，这里再挡一次是因为暂存是本机文件、可能
    // 被手改过；真到这一步也要给出明确提示，而不是写一份刷不动的登录进 `auth.json`。
    if !candidate_is_restorable(&login) {
        return Err(AppError::Message(
            "这份登录没有 refresh token，写回去也刷新不了，请在 Codex 里重新登录".into(),
        ));
    }
    if access_token_is_expired(candidate.expires_at, chrono::Utc::now().timestamp()) {
        log::info!("恢复的登录 access_token 已过期，写回后由 Codex 自行刷新");
    }
    commit_restore(
        db,
        login,
        Some(&key),
        // 从登录暂存恢复：不写托管标记。
        None,
        auth_snapshot,
        stash_snapshot,
        takeover_snapshot,
        None,
    )
}

/// 从托管账号备份还原选中的账号。可能联网刷新 token，也可能轮换 refresh token。
///
/// 参数多是因为要把预览时看到的每个快照都带回来核对；调用方是 Tauri 命令，拆结构体只会
/// 让前端契约更难读。
#[allow(clippy::too_many_arguments)]
pub async fn restore_managed(
    db: &Database,
    manager: &crate::proxy::providers::codex_oauth_auth::CodexOAuthManager,
    account_id: &str,
    identity_snapshot: Option<&str>,
    context_snapshot: Option<&str>,
    managed_snapshot: Option<&str>,
    auth_snapshot: Option<&str>,
    stash_snapshot: Option<&str>,
    takeover_snapshot: Option<&str>,
) -> Result<(), AppError> {
    if !is_placeholder(live_auth().as_ref()) {
        return Err(AppError::Message(
            "Codex 当前的 auth.json 不是占位 Key，不需要恢复".into(),
        ));
    }
    // 账号身份、路由上下文、托管账号备份先跟预览时对一遍（#10342 review 第 1 条）。
    // 这三样都在**取凭据之前**核对：取凭据这一步自己可能刷新 token 并改写托管备份。
    let before = current_account_fingerprint(manager, account_id).await;
    ensure_account_identity(identity_snapshot, before.as_deref())?;
    ensure_unchanged(
        "Codex 路由状态",
        context_snapshot,
        &DeviceStore::for_device().state_path(),
    )?;
    ensure_unchanged(
        "Codex 托管账号备份",
        managed_snapshot,
        &crate::config::get_app_config_dir().join("codex_oauth_auth.json"),
    )?;
    // 暂存坏了就别往下走：取凭据那一步可能刷新并轮换令牌（还会改写托管账号备份），
    // 白轮换一次才在提交里被拒。这里只确认「读得出」，写入前提仍在 `commit_restore` 里。
    let _ = load_stash(&DeviceStore::for_device().file(STASH_FILENAME))?;
    // 拿锁但**不取凭据**：此刻代次还没被本次调用推进，可以再比一次（缩小
    // 「核对 → 拿锁」之间被别人刷新的窗口）。锁一拿到，另一次刷新就只能排在提交之后。
    let lock = manager.lock_account(account_id).await?;
    let after_lock = current_account_fingerprint(manager, account_id).await;
    if after_lock.as_deref() != before.as_deref() {
        return Err(AppError::Message(
            "这个托管账号在取凭据之前变了（令牌被刷新或账号重新登录过），本次没有写入任何文件。请重试"
                .into(),
        ));
    }
    // 取凭据：这一步自己引发的刷新（推进代次、轮换 refresh_token）属于本次调用，不再拿
    // 代次和预览比——那种比对只该用来拒绝**别人**在预览之后做的改动。
    let bundle = manager.bundle_for_locked_account(&lock, account_id).await?;
    if bundle.refresh_token.trim().is_empty() {
        return Err(AppError::Message(
            "这个托管账号没有可用的 refresh token，请在 CC Switch 里重新登录".into(),
        ));
    }
    let bundle = &bundle;
    let login = serde_json::json!({
        "auth_mode": "chatgpt",
        "OPENAI_API_KEY": null,
        "tokens": {
            "id_token": bundle.id_token,
            "access_token": bundle.access_token,
            "refresh_token": bundle.refresh_token,
            "account_id": bundle.chatgpt_account_id,
        },
        "last_refresh": bundle.last_refresh,
    });
    // 托管备份只读不写：取凭据时可能刚被这次刷新改写，所以按**当前**文件取前提，`verify`
    // 在应用写锁内、落盘前再核对一次「这期间没人再动过」。
    let managed_path = crate::config::get_app_config_dir().join("codex_oauth_auth.json");
    let managed_pre = digest(read_current(&managed_path).ok().flatten().as_deref());
    let verify = || {
        ensure_unchanged(
            "Codex 路由状态",
            context_snapshot,
            &DeviceStore::for_device().state_path(),
        )?;
        ensure_unchanged("Codex 托管账号备份", managed_pre.as_deref(), &managed_path)
    };
    // 托管账号的凭据本来就不在登录暂存里，所以没有要消费的条目；但这次是托管恢复，
    // `auth.json` 要连同托管标记一起写（否则恢复出来的登录认不出主人）。
    commit_restore(
        db,
        login,
        None,
        Some(account_id),
        auth_snapshot,
        stash_snapshot,
        takeover_snapshot,
        Some(&verify),
    )?;
    // 账号锁在这里才 drop：提交已经在账号锁内完成。
    drop(lock);
    Ok(())
}

/// 旧现场的兜底提醒（#8390 第 1 条）：`auth.json` 还停在纯 Key 上时，如果暂存里有一份
/// 没被认领的原生登录，说明这台设备可能还留着 4.0.12 / 4.0.13 写坏的现场。
///
/// 提示**只说明哪里有入口**，不承诺「切一次官方卡就会还原」：旧现场没有归属证明，自动
/// 还原不会碰它，必须由用户在恢复对话框里明确选择，或者在 Codex 里重新登录。
pub fn warn_if_auth_left_as_key_placeholder(direct: Option<&Provider>) {
    let live = live_auth();
    if !is_placeholder(live.as_ref()) {
        return;
    }
    let key = live.as_ref().and_then(extract_codex_auth_api_key);
    let declared = direct
        .and_then(|provider| provider.settings_config.get("auth"))
        .and_then(extract_codex_auth_api_key);
    if key.is_some() && key == declared {
        log::debug!("Codex auth.json 保留直连卡声明的 API key（没有 ChatGPT 登录）");
        return;
    }
    let pending = !stash_candidates(&read_stash()).is_empty();
    if pending {
        log::warn!(
            "退出后 Codex auth.json 仍只有 API key、没有任何 ChatGPT 登录材料。这不是自动能修好的现场：请在 CC Switch 的 Codex 卡片里点「恢复已保存的登录」并确认，或者在 Codex 里重新登录"
        );
    } else {
        log::warn!(
            "退出后 Codex auth.json 仍只有 API key、没有任何 ChatGPT 登录材料，登录暂存里也没有可还原的登录。请在 Codex 里重新登录"
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn login(account: &str) -> Value {
        json!({
            "auth_mode": "chatgpt",
            "tokens": {
                "access_token": format!("access-{account}"),
                "refresh_token": format!("refresh-{account}"),
                "account_id": account,
            },
        })
    }

    /// 托管恢复必须把托管标记和 `auth.json` 一起写下：所有权谓词
    /// （[`crate::codex_config::codex_live_auth_is_managed_chatgpt_login`]）只看标记，标记
    /// 不存在就直接 `false`——CLI 自己轮换出的 refresh token 采纳不回来，删账号时也清不掉
    /// live auth。
    ///
    /// 这里断言的是那个谓词真正比的三样：本地账号 ID、workspace ID、`id_token` 里的用户
    /// 身份；以及「从登录暂存恢复不写标记」「没有稳定用户身份就不写」。
    #[test]
    fn a_managed_restore_builds_a_marker_that_matches_the_login() {
        let mut managed = login("ws-team");
        managed["tokens"]["id_token"] = json!(crate::codex_config::test_codex_id_token("user-1"));
        let identity =
            crate::codex_config::extract_codex_auth_user_identity(&managed).expect("identity");

        let bytes = restore_marker_bytes(&managed, Some("acct"))
            .expect("a managed login can be marked")
            .expect("a managed restore writes the marker");
        let marker: Value = serde_json::from_slice(&bytes).expect("marker json");
        assert_eq!(marker["version"], json!(3), "v3 markers carry the identity");
        assert_eq!(marker["account_id"], json!("acct"));
        assert_eq!(
            marker["chatgpt_account_id"],
            json!("ws-team"),
            "the workspace id from tokens.account_id"
        );
        assert_eq!(marker["user_identity"], json!(identity));

        // 从登录暂存恢复：暂存里的登录可能本来就是原生的，不写标记。
        assert!(restore_marker_bytes(&managed, None)
            .expect("the stash path never fails here")
            .is_none());

        // 旧账号缺 id_token：没有稳定用户身份，写不出能认主人的标记，这次恢复必须失败
        // （而不是写一份没有标记的托管 auth.json）。
        assert!(restore_marker_bytes(&login("ws-team"), Some("acct")).is_err());
    }

    /// 造一枚带 `exp` 的（未签名）access_token。
    fn access_token_with_exp(exp: i64) -> String {
        let header = URL_SAFE_NO_PAD.encode(br#"{"alg":"none"}"#);
        let payload = URL_SAFE_NO_PAD.encode(json!({ "exp": exp }).to_string());
        format!("{header}.{payload}.")
    }

    #[test]
    fn a_key_only_live_file_is_a_placeholder() {
        assert!(is_placeholder(Some(&json!({ "OPENAI_API_KEY": "wbk" }))));
        assert!(!is_placeholder(Some(&login("a"))));
        assert!(!is_placeholder(None));
    }

    #[test]
    fn stash_candidates_are_metadata_only() {
        let mut stash = LoginStash::default();
        stash.put(&login("ws-plus"));
        stash.put(&login("ws-team"));
        stash
            .logins
            .insert("api-key".into(), json!({ "OPENAI_API_KEY": "sk-own" }));

        let candidates = stash_candidates(&stash);
        assert_eq!(
            candidates.len(),
            2,
            "the api-key slot is not a restorable login"
        );
        for (candidate, _) in &candidates {
            assert_eq!(candidate.id.len(), 64, "opaque digest id");
            assert!(candidate.account.starts_with("ws-"));
        }
        let serialized = serde_json::to_string(&candidates).unwrap();
        assert!(!serialized.contains("refresh-"), "no tokens in the preview");
        assert!(!serialized.contains("access-"), "no tokens in the preview");
    }

    #[test]
    fn an_incomplete_login_is_not_a_candidate() {
        let mut stash = LoginStash::default();
        let mut no_refresh = login("ws-a");
        no_refresh["tokens"]["refresh_token"] = json!("");
        stash.logins.insert(identity(&no_refresh), no_refresh);
        let mut mismatched = login("ws-b");
        mismatched["tokens"]["account_id"] = json!("ws-other");
        stash.logins.insert("not-the-identity".into(), mismatched);
        assert!(stash_candidates(&stash).is_empty());
    }

    #[test]
    fn expiry_is_read_from_the_access_token() {
        let mut auth = login("ws");
        auth["tokens"]["access_token"] = json!(access_token_with_exp(1_900_000_000));
        assert_eq!(access_token_expiry(&auth), Some(1_900_000_000));
        assert_eq!(access_token_expiry(&login("plain")), None);
    }

    /// access_token 过期不解死一份登录：写回 `auth.json` 的是一份可刷新登录，`exp` 只
    /// 影响提示文案。真正不能恢复的只有「没有 refresh token」一种。
    #[test]
    fn an_expired_access_token_is_still_restorable() {
        let now = 1_700_000_000;
        let mut expired = login("ws-expired");
        expired["tokens"]["access_token"] = json!(access_token_with_exp(1_600_000_000));
        assert_eq!(access_token_expiry(&expired), Some(1_600_000_000));
        assert!(
            access_token_is_expired(access_token_expiry(&expired), now),
            "the token itself is past its exp"
        );
        assert!(
            candidate_is_restorable(&expired),
            "an expired access token is still refreshable, so it stays restorable"
        );

        // `exp` 解不出来：只是「判断不了」，同样可恢复。
        let unreadable = login("ws-plain");
        assert_eq!(access_token_expiry(&unreadable), None);
        assert!(access_token_is_expired(None, now));
        assert!(candidate_is_restorable(&unreadable));

        // 没有刷新凭据才是真的不可恢复。
        let mut no_refresh = login("ws-a");
        no_refresh["tokens"]["refresh_token"] = json!("  ");
        assert!(!candidate_is_restorable(&no_refresh));
    }

    /// 过期候选照样出现在预览列表里（`restore_stash()` 就是在这个列表里找候选的）：
    /// `expires_at` 带给前端做提示，但不因此把候选滤掉。
    #[test]
    fn an_expired_candidate_still_shows_up_in_the_preview() {
        let mut stash = LoginStash::default();
        let mut expired = login("ws-old");
        expired["tokens"]["access_token"] = json!(access_token_with_exp(1_600_000_000));
        stash.logins.insert(identity(&expired), expired);

        let candidates = stash_candidates(&stash);
        assert_eq!(
            candidates.len(),
            1,
            "an expired access token must not drop the candidate"
        );
        assert_eq!(candidates[0].0.expires_at, Some(1_600_000_000));
        assert!(access_token_is_expired(
            candidates[0].0.expires_at,
            chrono::Utc::now().timestamp()
        ));
    }

    /// review #8390 第 1 条（并发）：`lock_account` 交出的 guard 没 drop 之前，同一个账号
    /// 的锁不能被别人拿到——这就是「取凭据到写盘之间不会被轮换」的保证。
    ///
    /// 顺带钉住 #10342 review 第 1 条要求的**顺序**：取凭据（[`bundle_for_locked_account`]，
    /// 可能刷新并推进令牌代次）在锁内完成，而且它不会释放锁。
    #[tokio::test]
    async fn the_account_lock_is_held_until_the_guard_drops() {
        let dir = std::env::temp_dir().join(format!("cc8390-lock-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp dir");
        let manager =
            crate::proxy::providers::codex_oauth_auth::CodexOAuthManager::new(dir.clone());
        manager
            .add_test_account_with_user_identity("acct", "access", "user")
            .await
            .expect("seed account");

        let lock = manager.lock_account("acct").await.expect("first lock");
        let bundle = manager
            .bundle_for_locked_account(&lock, "acct")
            .await
            .expect("bundle under lock");
        assert!(!bundle.refresh_token.is_empty());
        // 有人在等同一把锁时，它必须等——这里用超时证明「没拿到」。
        let blocked = tokio::time::timeout(
            std::time::Duration::from_millis(150),
            manager.lock_account("acct"),
        )
        .await;
        assert!(blocked.is_err(), "the account lock must be exclusive");

        drop(lock);
        let after = tokio::time::timeout(
            std::time::Duration::from_secs(2),
            manager.lock_account("acct"),
        )
        .await
        .expect("the lock is released");
        assert!(after.is_ok(), "the next holder gets the lock");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// #10342 review 第 1 条：取凭据这一步自己推进会推进令牌代次（刷新轮换），这**不是**
    /// 「账号在取凭据期间被别人改了」。校验必须在锁内、取凭据之前做完；取凭据之后代次变了
    /// 也必须能拿到 bundle，否则恢复会被自己触发的刷新拒掉。
    #[tokio::test]
    async fn a_generation_advance_inside_the_lock_still_yields_the_bundle() {
        let dir = std::env::temp_dir().join(format!("cc8390-gen-lock-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp dir");
        let manager =
            crate::proxy::providers::codex_oauth_auth::CodexOAuthManager::new(dir.clone());
        manager
            .add_test_account_with_user_identity("acct", "access", "user")
            .await
            .expect("seed account");
        let generation = manager
            .account_identity("acct")
            .await
            .expect("the account has a generation")
            .token_generation;

        let lock = manager.lock_account("acct").await.expect("lock");
        // 锁内、取凭据之前做身份核对（恢复了 restore_managed 里的那一步）。
        let before = current_account_fingerprint(&manager, "acct").await;
        // 模拟「取凭据时的刷新」推进代次：这正是旧实现误判为「期间被别人改了」的那种变化。
        manager
            .test_set_token_updated_at_ms("acct", generation + 1)
            .await;
        let after = current_account_fingerprint(&manager, "acct").await;
        assert_ne!(before, after, "a refresh advances the fingerprint");

        let bundle = manager
            .bundle_for_locked_account(&lock, "acct")
            .await
            .expect("the bundle is still available after the self-inflicted advance");
        assert!(!bundle.access_token.is_empty());
        drop(lock);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// review #8390 第 1 条：恢复用**令牌代次**判断「还是不是预览时那一代」。刷新一次就
    /// 换一代，指纹必须跟着变，否则轮换过的旧令牌会被当成同一代写回去。
    #[tokio::test]
    async fn a_rotated_token_changes_the_account_fingerprint() {
        let dir = std::env::temp_dir().join(format!("cc8390-gen-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp dir");
        let manager =
            crate::proxy::providers::codex_oauth_auth::CodexOAuthManager::new(dir.clone());
        manager
            .add_test_account_with_user_identity("acct", "access", "user")
            .await
            .expect("seed account");

        let before = current_account_fingerprint(&manager, "acct")
            .await
            .expect("fingerprint");
        let generation = manager
            .account_identity("acct")
            .await
            .expect("generation")
            .token_generation;

        // 同一份状态：指纹稳定。
        assert_eq!(
            current_account_fingerprint(&manager, "acct")
                .await
                .as_deref(),
            Some(before.as_str())
        );
        // 换一代（模拟刷新轮换）：指纹必须变。
        let rotated = account_fingerprint("acct", "user", 0, false, generation + 1);
        assert_ne!(
            rotated, before,
            "a rotated token must change the fingerprint"
        );

        // 账号消失：指纹为 None → 恢复会拒绝。
        manager.remove_account("acct").await.expect("remove");
        assert_eq!(current_account_fingerprint(&manager, "acct").await, None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// review #8390 第 2 条：恢复会覆盖 `auth.json`，所以当前那份纯 Key 必须留在本机。
    /// 共享槽里已经是**另一份** Key 时要把它挪进归档槽，两份都不丢；而且当前这份要进共享槽
    /// （只有共享槽会被 `official()` 写回来）。
    #[test]
    fn the_current_key_survives_a_different_key_in_the_shared_slot() {
        let a = json!({ "OPENAI_API_KEY": "sk-card-a" });
        let b = json!({ "OPENAI_API_KEY": "sk-manual-b" });

        // 空暂存：当前这份进共享槽。
        let mut empty = LoginStash::default();
        place_current_key(&mut empty, b.clone());
        assert_eq!(empty.logins[API_KEY_SLOT], b);

        // 槽里就是自己：还是共享槽。
        let mut same = LoginStash::default();
        same.logins.insert(API_KEY_SLOT.into(), b.clone());
        place_current_key(&mut same, b.clone());
        assert_eq!(same.logins.len(), 1, "the same key is not duplicated");
        assert_eq!(same.logins[API_KEY_SLOT], b);

        // 槽里是另一份 Key：旧的进归档槽，当前这份进共享槽，两份都还在。
        let mut different = LoginStash::default();
        different.logins.insert(API_KEY_SLOT.into(), a.clone());
        place_current_key(&mut different, b.clone());
        assert_eq!(different.logins.len(), 2, "both keys survive");
        assert_eq!(
            different.logins[API_KEY_SLOT], b,
            "the current key is written back"
        );
        let archived = archive_slot(&a);
        assert_eq!(
            different.logins[&archived], a,
            "the older key is archived, not dropped"
        );
        assert_ne!(archived, API_KEY_SLOT);
        assert_eq!(
            archived.len(),
            API_KEY_SLOT.len() + 1 + 16,
            "api-key:<16 hex>"
        );
    }

    /// 拼一份归属证明（和 `codex_direct::takeover_after` 写出来的形状一致）。
    fn record_of(key: &str, intent: TakeoverIntent, provider: &str) -> TakeoverRecord {
        TakeoverRecord {
            version: TakeoverRecord::VERSION,
            key_sha256: digest(Some(key.as_bytes())).expect("key digest"),
            intent,
            provider_id: Some(provider.to_string()),
            displaced: Some("alice|account:ws".to_string()),
        }
    }

    /// 路由正常运行期间的现场：路由到一张声明了 API Key 的官方卡。
    ///
    /// `auth.json` 里就是这张卡自己的 Key（`AuthGoal::Official(row_auth(route))`），进入路由的
    /// 写操作把意图记成 `Takeover`，被顶掉的 OAuth 登录照旧躺在暂存里。以前只看 `proven`，
    /// 于是每次轮询都报「被占位 Key 覆盖」并给恢复按钮；恢复会把 OAuth 写进 `auth.json`，而
    /// `config.toml` 还指着本地代理。
    #[test]
    fn a_route_card_own_key_is_not_a_takeover() {
        let live = json!({ "OPENAI_API_KEY": "sk-route-card" });
        let record = record_of(
            "sk-route-card",
            TakeoverIntent::Takeover,
            "codex-route-official",
        );

        let status = classify(
            Some(&live),
            Some(&record),
            Some("sk-route-card"),
            1, // 被顶掉的登录还在暂存里，等退出路由时自动还原
            0,
            true, // 路由挂着
        );

        assert!(status.placeholder);
        assert!(status.proven, "the record does own the live key");
        assert!(status.declared_by_card, "the route card declares it");
        assert!(
            !status.needs_recovery,
            "a card's own key is the normal state of a running route, not a takeover"
        );
        assert_eq!(status.stash_candidates, 1);
    }

    /// 旧现场照旧要报：没有证明的纯 Key（4.0.12 / 4.0.13 写坏的），而本机存着能还原的登录。
    #[test]
    fn an_unproven_key_with_a_stashed_login_is_still_reported() {
        let live = json!({ "OPENAI_API_KEY": "sk-old-third-party" });

        let status = classify(Some(&live), None, None, 1, 0, false);

        assert!(status.placeholder);
        assert!(!status.proven, "no record, no proof");
        assert!(!status.declared_by_card, "no card declares that key");
        assert!(status.needs_recovery, "a restorable login is waiting");
    }

    /// 证明指向**另一份** Key（live 已经被换掉）：不算 proven，但暂存里的登录还在，照样要报。
    #[test]
    fn a_record_for_another_key_does_not_clear_the_report() {
        let live = json!({ "OPENAI_API_KEY": "sk-live" });
        let record = record_of("sk-older", TakeoverIntent::Takeover, "codex-official");

        let status = classify(Some(&live), Some(&record), None, 1, 0, false);

        assert!(!status.proven, "the digest must match the live key");
        assert!(status.needs_recovery);
    }

    /// 只有 `Takeover` 才是占位：官方卡自己声明的 Key（`OfficialApiKey`）永远不算被覆盖，
    /// 哪怕卡没取到（`declared_key` 为空）也不因此翻成「需要恢复」——它连暂存候选都没有。
    #[test]
    fn an_official_api_key_intent_is_never_a_takeover() {
        let live = json!({ "OPENAI_API_KEY": "sk-card" });
        let record = record_of("sk-card", TakeoverIntent::OfficialApiKey, "codex-official");

        let status = classify(Some(&live), Some(&record), None, 0, 0, false);

        assert!(status.placeholder);
        assert!(!status.proven);
        assert!(!status.needs_recovery);
    }

    /// 托管账号备份里有账号也算证据：证明 / 暂存都没有时，仍然要给出恢复入口。
    #[test]
    fn a_managed_account_is_evidence_on_its_own() {
        let live = json!({ "OPENAI_API_KEY": "sk-unknown" });

        let status = classify(Some(&live), None, None, 0, 2, false);

        assert!(status.needs_recovery);
        assert_eq!(status.managed_candidates, 2);
    }

    /// 不是占位形状（真登录 / 文件不存在）时，候选数一律收敛为 0：横幅和恢复入口都不该出现。
    #[test]
    fn a_native_login_never_needs_recovery() {
        let live = login("ws-a");
        let status = classify(Some(&live), None, Some("sk-card"), 3, 2, false);

        assert!(!status.placeholder);
        assert!(!status.declared_by_card);
        assert_eq!((status.stash_candidates, status.managed_candidates), (0, 0));
        assert!(!status.needs_recovery);

        let missing = classify(None, None, Some("sk-card"), 3, 2, false);
        assert!(!missing.placeholder);
        assert!(!missing.needs_recovery);
    }

    /// 老现场（4.0.12 / 4.0.13 写坏的行）：卡里也声明着那份占位 Key、**路由没挂**、暂存里有
    /// 可还原的登录。这时候仍然必须给恢复入口——「卡声明了这个 Key」只有在路由挂着时才是预期
    /// 状态（见 [`classify`]）。
    #[test]
    fn a_card_key_without_routing_is_still_the_old_site() {
        let live = json!({ "OPENAI_API_KEY": "wbk-placeholder" });

        let status = classify(Some(&live), None, Some("wbk-placeholder"), 1, 0, false);

        assert!(status.placeholder);
        assert!(!status.proven, "no ownership proof on an old site");
        assert!(status.declared_by_card, "the broken row declares that key");
        assert!(
            status.needs_recovery,
            "without routing this is the old site: offer the stashed login"
        );

        // 同样的事实，只是路由挂着：这时 Key 是路由卡写的，属于预期状态，不提示。
        let routing = classify(Some(&live), None, Some("wbk-placeholder"), 1, 0, true);
        assert!(routing.declared_by_card);
        assert!(
            !routing.needs_recovery,
            "a running route's own key is normal"
        );
    }

    /// 分离 / 普通切卡写下的 `OfficialApiKey` 证明：这是终态，暂存里就算还躺着别的登录，
    /// 也不该每三秒弹一次「登录被覆盖」。
    #[test]
    fn a_detached_card_key_does_not_raise_the_banner() {
        let live = json!({ "OPENAI_API_KEY": "wbk-card-key" });
        let record = record_of(
            "wbk-card-key",
            TakeoverIntent::OfficialApiKey,
            "codex-official",
        );

        let status = classify(
            Some(&live),
            Some(&record),
            Some("wbk-card-key"),
            1, // 暂存里那份登录是分离时存进去的，等用户切回 OAuth 卡才用得上
            0,
            false, // 已经分离，没接路由
        );

        assert!(status.placeholder);
        assert!(!status.proven, "OfficialApiKey is not a takeover");
        assert!(status.declared_by_card);
        assert!(
            !status.needs_recovery,
            "a detached card's own key is the end state, not a takeover"
        );
    }

    /// 反例：同样写着 `OfficialApiKey`，但摘要对不上 live 里这份 Key（换了 Key 或证明陈旧），
    /// 那就不能拿它当「卡自己的凭据」把提示压掉。
    #[test]
    fn a_stale_official_key_record_does_not_suppress_the_banner() {
        let live = json!({ "OPENAI_API_KEY": "wbk-someone-elses-key" });
        let record = record_of(
            "wbk-card-key",
            TakeoverIntent::OfficialApiKey,
            "codex-official",
        );

        let status = classify(Some(&live), Some(&record), None, 1, 0, false);

        assert!(!status.proven);
        assert!(!status.declared_by_card, "no card declares this key");
        assert!(
            status.needs_recovery,
            "a record for another key proves nothing about this one"
        );
    }

    /// review #10342（补）：坏暂存不能当空暂存读——`expected_pre` 只比「文件有没有变」，
    /// 坏文件从预览到提交没变照样放行，于是暂存里还能救的登录会被覆盖成只剩当前 Key。
    /// 这里钉 `load_stash` 的判定：**不存在** ≠ **读不出来**。
    #[test]
    fn an_unreadable_stash_is_not_an_absent_one() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join("codex-login-stash.json");

        // 不存在：真空暂存，允许创建。
        assert!(load_stash(&path)
            .expect("a missing stash is not an error")
            .is_none());

        // 合法：读得出来。
        std::fs::write(&path, br#"{"logins":{},"version":1}"#).expect("valid stash");
        assert!(load_stash(&path).expect("a valid stash").is_some());

        // 截断（reviewer 的场景）、空文件、`logins` 不是对象：都是错误，不是空暂存。
        let truncated: &[u8] =
            br#"{"logins":{"account:account-1":{"tokens":{"refresh_token":"salvageable"}}},"#;
        let not_an_object: &[u8] = br#"{"logins":[],"version":1}"#;
        let empty: &[u8] = b"";
        for broken in [truncated, empty, not_an_object] {
            std::fs::write(&path, broken).expect("broken stash");
            let error = load_stash(&path).expect_err("a broken stash must not read as empty");
            let text = error.to_string();
            assert!(text.contains("登录暂存"), "{text}");
            assert!(text.contains("没有写入"), "{text}");
            assert_eq!(
                std::fs::read(&path).expect("stash still there"),
                broken,
                "reading a broken stash writes nothing"
            );
        }
    }

    /// review #10342（补）：写入路径本身必须拒写。直接打 `commit_restore`：坏暂存 +
    /// 快照按**当前**字节取（这正是「坏文件从预览到提交没变」，摘要校验会放行的那种）
    /// → 拒绝，且暂存 / `auth.json` / 接管证明一个字节都不动。
    #[test]
    #[serial_test::serial]
    fn a_restore_refuses_to_overwrite_an_unreadable_stash() {
        let _home = crate::test_support::TestHome::new();
        let db = Database::memory().expect("memory db");
        let store = DeviceStore::for_device();
        let stash_path = store.file(STASH_FILENAME);
        let auth_path = get_codex_auth_path();
        let record_path = get_codex_auth_takeover_record_path();
        std::fs::create_dir_all(stash_path.parent().expect("stash dir")).expect("dirs");
        std::fs::create_dir_all(auth_path.parent().expect("auth dir")).expect("dirs");

        let broken =
            br#"{"logins":{"account:account-1":{"tokens":{"refresh_token":"salvageable"}}},"#;
        std::fs::write(&stash_path, broken).expect("broken stash");
        let live = json!({ "OPENAI_API_KEY": "wbk-current" });
        std::fs::write(&auth_path, live.to_string()).expect("auth.json");

        let snapshot =
            |path: &std::path::Path| digest(read_current(path).ok().flatten().as_deref());
        let auth_pre = snapshot(&auth_path);
        let stash_pre = snapshot(&stash_path);
        let record_pre = snapshot(&record_path);
        let error = commit_restore(
            &db,
            login("ws-target"),
            None,
            None,
            auth_pre.as_deref(),
            stash_pre.as_deref(),
            record_pre.as_deref(),
            None,
        )
        .expect_err("an unreadable stash must stop the restore");

        assert!(error.to_string().contains("登录暂存"), "{error}");
        assert_eq!(
            std::fs::read(&stash_path).expect("stash still there"),
            broken,
            "the logins a user could still salvage by hand are kept"
        );
        assert_eq!(
            serde_json::from_slice::<Value>(&std::fs::read(&auth_path).expect("auth.json"))
                .expect("json"),
            live,
            "auth.json is untouched"
        );
        assert!(!record_path.exists(), "no proof was written");
    }
}
