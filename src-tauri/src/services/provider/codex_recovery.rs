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
    extract_codex_auth_api_key, get_codex_auth_path, get_codex_auth_takeover_record_path,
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
    /// access_token 的 `exp`（秒）；解不出为 `None`（按不可用处理）。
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
    /// 这份 Key 就是当前卡片里声明的（用户自己配置的凭据，不是接管期占位）。
    pub declared_by_card: bool,
    /// 暂存里可还原的登录数。
    pub stash_candidates: usize,
    /// 托管账号备份里的账号数。
    pub managed_candidates: usize,
    /// 需要用户处理：**有证据**说明有登录被顶掉了（有接管证明，或本机存着可还原的登录）。
    /// 只是「auth.json 里是纯 Key」不算——那可能正是用户自己配置的凭据。
    pub needs_recovery: bool,
}

/// 读登录暂存；文件不存在 / 解析不了时按空处理（预览不写，坏文件不阻塞）。
fn read_stash() -> LoginStash {
    let path = DeviceStore::for_device().file(STASH_FILENAME);
    let mut stash: LoginStash = read_current(&path)
        .ok()
        .flatten()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default();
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

fn candidate_id(identity: &str) -> String {
    digest(Some(identity.as_bytes())).unwrap_or_default()
}

/// 暂存里能还原的登录：形状完整（用户 + workspace + refresh token）而且能解出身份。
fn stash_candidates(stash: &LoginStash) -> Vec<(StashCandidate, String)> {
    stash
        .logins
        .iter()
        .filter_map(|(key, auth)| {
            if !codex_auth_has_credential_login_material(auth)
                || auth
                    .pointer("/tokens/refresh_token")?
                    .as_str()?
                    .trim()
                    .is_empty()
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
    let accounts = manager.list_accounts().await;
    let mut token_generations = std::collections::HashMap::new();
    for account in &accounts {
        if let Some(generation) = manager.account_token_generation(&account.id).await {
            token_generations.insert(account.id.clone(), generation);
        }
    }

    Ok(RestorePreview {
        candidates: stash_candidates(&stash)
            .into_iter()
            .map(|(c, _)| c)
            .collect(),
        managed_candidates: accounts
            .into_iter()
            .map(|account| ManagedCandidate {
                // 预览时还没有取令牌，代次按当前存储里的值记（取凭据时若发生轮换，
                // 提交前那次核对就会发现）。
                identity_snapshot: Some(account_fingerprint(
                    &account.id,
                    &account.login,
                    account.authenticated_at,
                    account.reauth_required,
                    token_generations
                        .get(&account.id)
                        .copied()
                        .unwrap_or_default(),
                )),
                id: account.id,
                display_name: account.login,
                reauth_required: account.reauth_required,
            })
            .collect(),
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
    // 「有证明」必须同时对得上三件事：版本、意图是接管、**摘要等于 live 里这份 Key**。
    // 只看 intent 的话，一份指向旧 Key 的残留证明就会让横幅把用户自己的合法 Key 报成
    // 被覆盖（review 第 4 条）。
    let proven = placeholder
        && live.as_ref().is_some_and(|live| {
            extract_codex_auth_api_key(live).is_some_and(|key| {
                read_record().is_some_and(|record| {
                    record.intent == TakeoverIntent::Takeover && record.owns(&key)
                })
            })
        });
    let declared_by_card = placeholder
        && live.as_ref().is_some_and(|live| {
            let key = extract_codex_auth_api_key(live);
            key.is_some()
                && crate::mode::current::direct_provider(db, &crate::app_config::AppType::Codex)
                    .ok()
                    .flatten()
                    .and_then(|provider| {
                        provider
                            .settings_config
                            .get("auth")
                            .and_then(extract_codex_auth_api_key)
                    })
                    == key
        });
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
    TakeoverStatus {
        placeholder,
        proven,
        declared_by_card,
        stash_candidates,
        managed_candidates,
        needs_recovery: placeholder && (proven || stash_candidates > 0 || managed_candidates > 0),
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
async fn current_account_fingerprint(
    manager: &crate::proxy::providers::codex_oauth_auth::CodexOAuthManager,
    account_id: &str,
) -> Option<String> {
    let generation = manager.account_token_generation(account_id).await;
    manager
        .list_accounts()
        .await
        .into_iter()
        .find(|account| account.id == account_id)
        .map(|account| {
            account_fingerprint(
                &account.id,
                &account.login,
                account.authenticated_at,
                account.reauth_required,
                generation.unwrap_or_default(),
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

/// 把一份登录写回 `auth.json`：同时把当前那份纯 Key 存进暂存的 `api-key` 槽（不丢），
/// 并删掉接管期证明。所有文件都在同一个写事务里提交。
fn commit_restore(
    db: &Database,
    login: Value,
    consumed: Option<&str>,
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

    let mut stash = read_stash();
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
    let stash = read_stash();
    let (candidate, key) = stash_candidates(&stash)
        .into_iter()
        .find(|(candidate, _)| candidate.id == selected_id)
        .ok_or_else(|| AppError::Message("这份登录已经不在暂存里，请重新打开恢复对话框".into()))?;
    let now = chrono::Utc::now().timestamp();
    if candidate.expires_at.is_none_or(|expiry| expiry <= now) {
        return Err(AppError::Message(
            "这份登录已经过期或无法判断有效期，请重新在 Codex 里登录".into(),
        ));
    }
    let login = stash
        .logins
        .get(&key)
        .cloned()
        .ok_or_else(|| AppError::Message("这份登录已经不在暂存里".into()))?;
    commit_restore(
        db,
        login,
        Some(&key),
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
    // 托管账号的凭据本来就不在登录暂存里，所以没有要消费的条目。
    commit_restore(
        db,
        login,
        None,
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
        let header = URL_SAFE_NO_PAD.encode(br#"{"alg":"none"}"#);
        let payload = URL_SAFE_NO_PAD.encode(json!({ "exp": 1_900_000_000 }).to_string());
        let mut auth = login("ws");
        auth["tokens"]["access_token"] = json!(format!("{header}.{payload}."));
        assert_eq!(access_token_expiry(&auth), Some(1_900_000_000));
        assert_eq!(access_token_expiry(&login("plain")), None);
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
            .account_token_generation("acct")
            .await
            .expect("the account has a generation");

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
            .account_token_generation("acct")
            .await
            .expect("generation");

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
}
