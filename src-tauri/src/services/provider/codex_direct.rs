//! 写 Codex 的客户端文件：`config.toml` 只替换关键字段和独有字段，其余字节不碰；
//! `auth.json`、模型目录、托管账号的登录标记、登录暂存和它在同一个操作里提交，崩溃后按
//! pending 前滚或丢弃。
//!
//! 写 Codex live 的入口（切换、新增第一个供应商、编辑当前供应商、同步、统一供应商、
//! 进入 / 退出代理）都走这里。不回填、不合并通用配置片段、不补回 MCP：这些设置本来就
//! 留在 live 里。
//!
//! 分三步：
//! 1. [`prepare`]：拿写锁之前做要联网的事（取托管账号的 token、采纳 Codex CLI 轮换过的
//!    refresh token）；
//! 2. [`plan`]：在内存里算出 `config.toml` 的补丁、模型目录和代理契约，行有问题就在这里
//!    报错，什么都不写；
//! 3. [`run`]：拿写锁，读 live 的 `auth.json` 决定它的去向（见 `codex_login`），再按
//!    盘上有没有登录定下路由表的 `requires_openai_auth`，一起提交。

use serde_json::{Map, Value};
use toml_edit::{Item, Table, Value as TomlValue};

use crate::app_config::AppType;
use crate::codex_config::{
    apply_codex_auto_review_model, codex_bundled_models_loaded, codex_stack_third_party_rows,
    plan_codex_stack_catalog, CodexCatalogRow, CodexStackCatalogMember, CodexStackRoute,
};
use crate::codex_config::{
    codex_auth_has_credential_login_material, codex_config_auth_store_mode,
    codex_disables_web_search, codex_live_auth_is_managed_chatgpt_login,
    codex_live_auth_is_stale_third_party_residue, codex_managed_oauth_marker_bytes,
    extract_codex_auth_api_key, get_codex_auth_path, get_codex_auth_takeover_record_path,
    get_codex_config_path, get_codex_managed_oauth_live_auth_marker_path,
    get_codex_model_catalog_path, plan_codex_model_catalog, CodexAuthStoreMode,
};
use crate::config::sorted_json_bytes;
use crate::database::Database;
use crate::error::AppError;
use crate::live::engine::{digest, read_current, DeviceStore, LiveFile};
use crate::live::patch::toml::{value_text, TomlDocPatch, TomlSteps};
use crate::live::patch::{Guarded, LivePatch, WholeFile};
use crate::live::project::codex::{
    is_cc_switch_route_id, live_catalog_is_ours, official_mirror_table, proxy_route_table,
    requires_openai_auth, row_catalog_pointer, without_row_catalog, CodexConfigPatch,
    CodexProjection, KnownTable, Route, RouteAuth, RouteWrite, RowInput, ROUTE_ID,
    WEB_SEARCH_DISABLED,
};
use crate::mode::contract::CONTRACT_VERSION;
use crate::mode::operation::{AppWrite, FileChange, OperationReport};
use crate::mode::stack::Member;
use crate::mode::state::{op, Contract, PendingTarget};
use crate::provider::Provider;
use crate::proxy::providers::codex_oauth_auth::CodexLiveAuthSwitchGuard;
use crate::proxy::providers::codex_oauth_auth::CodexOAuthManager;
use crate::services::subscription::CodexKeychainLogin;
use std::sync::Arc;

use super::codex_login::{
    self, AuthInput, AuthPlan, AuthTarget, LoginStash, TakeoverIntent, TakeoverRecord,
    STASH_FILENAME,
};
use super::codex_official_models::{self, NativeRows, OfficialLogin, OfficialSkip};
use super::ProviderService;

fn app() -> &'static str {
    AppType::Codex.as_str()
}

/// 官方卡：`category == "official"`，或按 `is_codex_official_provider` 认出来的（早期
/// 绑定托管账号时没存 category 的卡）。
pub(crate) fn is_official(provider: &Provider) -> bool {
    provider.has_official_category()
        || crate::proxy::providers::is_codex_official_provider(provider)
}

fn managed_account(provider: &Provider) -> Option<String> {
    ProviderService::managed_codex_oauth_account_id(provider)
}

/// 本地代理给 Codex 的地址（带 `/v1`），不需要代理在运行：官方直连时写休眠表用。
pub(crate) fn configured_proxy_base_url(db: &Database) -> String {
    let (address, port) = db.get_proxy_client_endpoint_sync();
    let port = if port == 0 {
        crate::proxy::types::ProxyConfig::default().listen_port
    } else {
        port
    };
    format!(
        "{}/v1",
        crate::services::proxy::proxy_origin(&address, port)
    )
}

/// `config_text` 是不是代理的官方路由（指向本地代理，但不带占位 Key）。
pub(crate) fn routes_official_to_proxy(db: &Database, config_text: &str) -> bool {
    let (address, port) = db.get_proxy_client_endpoint_sync();
    crate::codex_config::codex_config_routes_official_to_proxy(config_text, |url| {
        is_proxy_base_url(url, &address, port)
    })
}

/// `url`（去掉末尾 `/`）是不是本地代理给 Codex 的地址。端口配成 0 时代理用系统分配的
/// 端口，只核对主机和路径。
fn is_proxy_base_url(url: &str, address: &str, port: u16) -> bool {
    let origin = crate::services::proxy::proxy_origin(address, port);
    if port != 0 {
        return url == format!("{origin}/v1");
    }
    // `http://127.0.0.1:0` → `http://127.0.0.1:`
    let host = origin.strip_suffix('0').unwrap_or(&origin);
    url.strip_prefix(host)
        .and_then(|rest| rest.strip_suffix("/v1"))
        .is_some_and(|port| !port.is_empty() && port.bytes().all(|b| b.is_ascii_digit()))
}

/// 写成什么样。
#[derive(Clone, Copy)]
pub(crate) enum Target<'a> {
    /// 直连：这个供应商（`None`：没有直连供应商，只清掉关键字段）。
    Direct(Option<&'a Provider>),
    /// 代理契约：路由供应商；`base_url` 是本地代理给 Codex 的地址（带 `/v1`）；`stack` 是
    /// 发布的 Stack 供应商（不含路由那家），为空时和没有 Stack 模型逐字节一致。
    Proxy {
        route: &'a Provider,
        base_url: &'a str,
        stack: &'a [Member],
    },
}

/// live 现在是谁写进去的：删它带进来的独有字段、认出要切走的托管账号、判断用户是不是
/// 登出了，都看它。
#[derive(Clone, Copy)]
pub(crate) enum Owner<'a> {
    Provider(&'a Provider),
    /// 代理契约，`route` 是契约对应的路由供应商（找得到时）。
    Contract {
        contract: &'a Contract,
        route: Option<&'a Provider>,
    },
    None,
}

impl<'a> Owner<'a> {
    fn provider(&self) -> Option<&'a Provider> {
        match self {
            Self::Provider(provider) => Some(provider),
            Self::Contract { route, .. } => *route,
            Self::None => None,
        }
    }
}

/// 拿写锁之前准备好的托管账号凭据和官方模型行。
#[derive(Default)]
pub(crate) struct Prepared {
    /// 目标托管账号和它的登录。
    target_login: Option<(String, Value)>,
    /// 要切走的托管账号，和采纳 CLI 轮换后记下的盘上 refresh token。
    outgoing: Option<(String, CodexLiveAuthSwitchGuard)>,
    /// 官方做路由、又发布了 Stack 模型时目录里的官方行（[`prepare_official_rows`]）。
    native: Option<NativeRows>,
    /// 钥匙串里 Codex 的登录，在拿锁之前读好（见 [`prepare_official_rows`]）：钥匙串不归
    /// 写锁管，`security` 还可能弹出授权对话框，不能让写锁等着用户点。锁里没有就当读不出。
    keychain: Option<CodexKeychainLogin>,
}

fn target_provider<'a>(target: &Target<'a>) -> Option<&'a Provider> {
    match target {
        Target::Direct(provider) => *provider,
        Target::Proxy { route, .. } => Some(route),
    }
}

fn target_account(target: &Target<'_>) -> Option<String> {
    target_provider(target)
        .filter(|provider| is_official(provider))
        .and_then(managed_account)
}

/// 取目标托管账号的登录（必要时刷新 token），并在切走托管账号前采纳 Codex CLI 轮换过的
/// refresh token。都可能联网，所以在拿写锁之前做。
pub(crate) fn prepare(
    manager: &Arc<CodexOAuthManager>,
    owner: &Owner<'_>,
    target: &Target<'_>,
) -> Result<Prepared, AppError> {
    let target_account = target_account(target);
    let target_login = match &target_account {
        Some(account) => Some((
            account.clone(),
            super::live::get_codex_managed_oauth_live_auth_value(manager.clone(), account.clone())?,
        )),
        None => None,
    };
    let outgoing = match owner
        .provider()
        .and_then(managed_account)
        .filter(|account| target_account.as_ref() != Some(account))
    {
        Some(account) => {
            let guard = super::live::prepare_codex_managed_oauth_live_auth_switch_away(
                manager.clone(),
                account.clone(),
            )?;
            Some((account, guard))
        }
        None => None,
    };
    Ok(Prepared {
        target_login,
        outgoing,
        ..Prepared::default()
    })
}

/// 官方做路由、又发布了 Stack 模型时，按操作之后 Codex 会用的登录取官方模型行。可能联网，
/// 所以和 [`prepare`] 一样在拿写锁之前做；登录是按未加锁读到的内容预测的，拿锁后在
/// [`run_with_edits`] 里按真实输入再核对一次。
///
/// 读钥匙串（`security` 可能等用户点授权框）和取官方行（跑 Codex 子进程、联网最多
/// 10 秒）放到阻塞线程池里做，不占异步运行时的工作线程。
pub(crate) async fn prepare_official_rows(
    db: &Database,
    owner: &Owner<'_>,
    target: &Target<'_>,
    prepared: &mut Prepared,
) -> Result<(), AppError> {
    let Target::Proxy { route, stack, .. } = target else {
        return Ok(());
    };
    if !needs_official_rows(route, stack) {
        return Ok(());
    }
    if matches!(
        codex_config_auth_store_mode(&read_config_text()),
        CodexAuthStoreMode::Keyring | CodexAuthStoreMode::Auto
    ) {
        prepared.keychain = Some(off_runtime(codex_official_models::keychain_login).await?);
    }
    let login = predicted_official_login(db, owner, target, prepared)?;
    let rows = off_runtime(move || codex_official_models::rows_for_switch(&login)).await?;
    // 取官方行最多要 10 秒，这期间 Codex 可能在钥匙串里换了号。取完再读一次，拿锁后按
    // 这次读到的核对（见 `run_with_edits`），换了号就停下。
    if rows.identity().is_some() && prepared.keychain.is_some() {
        prepared.keychain = Some(off_runtime(codex_official_models::keychain_login).await?);
    }
    prepared.native = Some(rows);
    Ok(())
}

/// 放到阻塞线程池里做，不占异步运行时的工作线程。
pub(crate) async fn off_runtime<T: Send + 'static>(
    work: impl FnOnce() -> T + Send + 'static,
) -> Result<T, AppError> {
    tauri::async_runtime::spawn_blocking(work)
        .await
        .map_err(|error| AppError::Message(format!("后台线程异常退出: {error}")))
}

/// 官方做路由、发布了 Stack 模型：目录里要写全官方模型。
pub(crate) fn needs_official_rows(route: &Provider, stack: &[Member]) -> bool {
    !stack.is_empty() && is_official(route)
}

/// 按未加锁读到的内容预测这次操作之后 Codex 会用的登录（能取官方列表的才是 `Ok`，否则带
/// 着取不到的原因）。钥匙串没预先读过（[`prepare_official_rows`] 之外的调用方）就在用到时
/// 读，调用方要在阻塞线程里。
pub(crate) fn predicted_official_login(
    db: &Database,
    owner: &Owner<'_>,
    target: &Target<'_>,
    prepared: &Prepared,
) -> Result<Result<OfficialLogin, OfficialSkip>, AppError> {
    let (auth_plan, live) = predicted_auth(db, owner, target, prepared)?;
    let keychain = || {
        prepared
            .keychain
            .clone()
            .unwrap_or_else(codex_official_models::keychain_login)
    };
    Ok(
        login_after(&auth_plan, live.as_ref(), &read_config_text(), keychain)
            .ok_or(OfficialSkip::NoLogin)
            .and_then(|auth| OfficialLogin::of(&auth)),
    )
}

/// 按未加锁读到的内容预测这次操作对 `auth.json` 的去向，和读到的 live `auth.json`。只读。
fn predicted_auth(
    db: &Database,
    owner: &Owner<'_>,
    target: &Target<'_>,
    prepared: &Prepared,
) -> Result<(AuthPlan, Option<Value>), AppError> {
    // 先按没有官方行算一遍，拿到这次对 auth.json 的去向（目录在第二遍才算）。
    let planned = plan(db, owner, target, prepared)?;
    let live = read_current(&get_codex_auth_path())
        .ok()
        .flatten()
        .map(|bytes| serde_json::from_slice::<Value>(&bytes).unwrap_or(Value::Null));
    let stash = load_stash(
        &DeviceStore::for_device(),
        &planned.official_logins,
        live.as_ref(),
    )
    .stash;
    let takeover = read_takeover();
    let auth_plan = codex_login::plan(AuthInput {
        live: live.as_ref(),
        live_is_managed: live_is_managed(prepared, live.as_ref()),
        third_party_keys: &planned.retired_keys,
        takeover: takeover.as_ref(),
        leaving_official: planned.leaving_official.as_ref(),
        target: auth_target(&planned.auth, op::SWITCH),
        stash,
        now: chrono::Utc::now().timestamp(),
    });
    Ok((auth_plan, live))
}

/// 切到 `target` 之后盘上 `auth.json` 的内容（没有文件为 `None`），按未加锁读到的内容
/// 预测、不写任何东西：编辑器显示用。官方卡行里存的登录是旧版留下的快照，Codex 轮换过
/// token 就和盘上的对不上，显示它会误导。
pub(crate) fn predicted_auth_file(
    db: &Database,
    owner: &Owner<'_>,
    target: &Target<'_>,
) -> Result<Option<Value>, AppError> {
    let (auth_plan, live) = predicted_auth(db, owner, target, &Prepared::default())?;
    Ok(file_after(&auth_plan, live.as_ref()))
}

/// 操作之后的 `auth.json`（没有文件为 `None`）。
fn file_after(auth_plan: &AuthPlan, live: Option<&Value>) -> Option<Value> {
    match &auth_plan.auth {
        None => live.cloned(),
        Some(None) => None,
        Some(Some(auth)) => Some(auth.clone()),
    }
}

/// 操作之后 Codex 实际会用的登录，按 `cli_auth_credentials_store`：file 看操作之后的
/// `auth.json`；keyring 看系统钥匙串（CC Switch 不改它）；auto 钥匙串里有就用它，确定
/// 没有才同 file（读不出钥匙串时 Codex 可能用着另一个登录，`auth.json` 不能顶替）；
/// ephemeral 和认不出的没有。`keychain` 只在要看钥匙串时调用。
fn login_after(
    auth_plan: &AuthPlan,
    live: Option<&Value>,
    config_text: &str,
    keychain: impl FnOnce() -> CodexKeychainLogin,
) -> Option<Value> {
    let from_file = || file_after(auth_plan, live);
    match codex_config_auth_store_mode(config_text) {
        CodexAuthStoreMode::File => from_file(),
        CodexAuthStoreMode::Keyring => match keychain() {
            CodexKeychainLogin::Found(login) => Some(login),
            CodexKeychainLogin::Missing | CodexKeychainLogin::Unknown => None,
        },
        CodexAuthStoreMode::Auto => match keychain() {
            CodexKeychainLogin::Found(login) => Some(login),
            CodexKeychainLogin::Missing => from_file(),
            CodexKeychainLogin::Unknown => None,
        },
        CodexAuthStoreMode::Ephemeral | CodexAuthStoreMode::Unknown => None,
    }
}

/// live 的 `config.toml`（读不出时为空）。
pub(crate) fn read_config_text() -> String {
    read_current(&get_codex_config_path())
        .ok()
        .flatten()
        .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
        .unwrap_or_default()
}

/// live 的 `auth.json` 是不是这次涉及的托管账号的登录（切走时要清掉，不进暂存）。已被
/// 删除的托管账号放弃了所有权：它留在盘上的登录按用户自己的登录处理。
fn live_is_managed(prepared: &Prepared, live: Option<&Value>) -> bool {
    let managed_accounts: Vec<&str> = prepared
        .outgoing
        .iter()
        .filter(|(_, guard)| !matches!(guard, CodexLiveAuthSwitchGuard::MissingAccount))
        .map(|(account, _)| account.as_str())
        .chain(
            prepared
                .target_login
                .iter()
                .map(|(account, _)| account.as_str()),
        )
        .collect();
    live.is_some_and(|auth| {
        managed_accounts
            .iter()
            .any(|account| codex_live_auth_is_managed_chatgpt_login(auth, account))
    })
}

/// 这次操作切到第三方时是否保留 `auth.json` 里的登录。退出 CC Switch 时的分离只是临时
/// 指回直连，下次启动还要接上代理：照保留登录开关删掉登录，CC Switch 关着时 Codex 桌面版
/// 没有 ChatGPT 登录就续不了会话，接上后也回不来（#8431）。
fn preserve_login(op_name: &str) -> bool {
    op_name == op::DETACH || crate::settings::preserve_codex_official_auth_on_switch()
}

fn auth_target<'a>(goal: &'a AuthGoal, op_name: &str) -> AuthTarget<'a> {
    match goal {
        AuthGoal::ThirdParty => AuthTarget::ThirdParty {
            preserve: preserve_login(op_name),
        },
        AuthGoal::KeepNative => AuthTarget::ProxyThirdParty {
            restore_last: op_name == op::ENTER || op_name == op::ATTACH,
        },
        AuthGoal::Official(row_auth) => AuthTarget::Official { row_auth },
        AuthGoal::Managed(auth) => AuthTarget::Managed { auth },
    }
}

pub(super) fn project(provider: &Provider) -> Result<CodexProjection, AppError> {
    CodexProjection::of(&RowInput {
        settings: &provider.settings_config,
        official: is_official(provider),
        proxy_injected_oauth: provider.uses_proxy_injected_oauth(),
    })
}

/// 这个供应商的独有字段，含 `web_search`（需要时为 `"disabled"`）。
pub(super) fn exclusive_of(
    provider: &Provider,
    projection: &CodexProjection,
) -> Vec<(String, TomlValue)> {
    let mut exclusive = projection.exclusive.clone();
    let profile = crate::proxy::providers::resolve_codex_catalog_tool_profile(provider);
    if codex_disables_web_search(
        &provider.settings_config,
        &projection.catalog_input_text(),
        profile,
    ) {
        exclusive.retain(|(key, _)| key != "web_search");
        exclusive.push((
            "web_search".to_string(),
            TomlValue::from(WEB_SEARCH_DISABLED),
        ));
    }
    exclusive
}

/// live 现在对应的那一家带进来的独有字段：切走时值还相同就删。
pub(crate) fn outgoing_exclusive(owner: &Owner<'_>) -> Vec<(String, TomlValue)> {
    match owner {
        Owner::Provider(provider) => match project(provider) {
            Ok(projection) => exclusive_of(provider, &projection),
            Err(err) => {
                log::warn!(
                    "无法投影 Codex 供应商 {} 的独有字段，切走时不清理它们: {err}",
                    provider.id
                );
                Vec::new()
            }
        },
        Owner::Contract { contract, .. } => contract
            .exclusive
            .iter()
            .filter_map(|(key, value)| {
                let literal = value.as_str()?.parse::<TomlValue>().ok()?;
                Some((key.clone(), literal))
            })
            .collect(),
        Owner::None => Vec::new(),
    }
}

/// 数据库里所有 Codex 行能证明的事：它们的投影写过哪些表、第三方的 Key、官方卡里存着的
/// 登录（登录暂存第一次建立时用）。
struct RowFacts {
    retired: Vec<KnownTable>,
    third_party_keys: Vec<String>,
    official_logins: Vec<Value>,
}

fn row_facts(db: &Database) -> Result<RowFacts, AppError> {
    let mut facts = RowFacts {
        retired: Vec::new(),
        third_party_keys: Vec::new(),
        official_logins: Vec::new(),
    };
    // 写的是另一行：读不出来的行没有能认出来的内容（和旧版把它读成空配置一样），跳过。
    for provider in db
        .get_provider_rows(&AppType::Codex)?
        .into_readable("Codex 写入前收集各行的凭据")
        .values()
    {
        let auth = provider.settings_config.get("auth");
        if is_official(provider) {
            if managed_account(provider).is_none() {
                if let Some(auth) =
                    auth.filter(|auth| codex_auth_has_credential_login_material(auth))
                {
                    facts.official_logins.push(auth.clone());
                }
            }
            continue;
        }
        // 只收真的指向第三方上游的行的 Key（路由表，或旧版顶层的 `openai_base_url`）。首启从
        // `codex login --with-api-key` 导入的 default 行也是非官方，但它的 config 没有路由，
        // Key 就是用户自己的登录：收进来会把 live 里这份登录认成残留，切到第三方时删掉、不进
        // 暂存，切回官方也还不回来（#10195）。
        let routes_elsewhere =
            crate::proxy::providers::has_explicit_codex_third_party_upstream(provider)
                || provider
                    .settings_config
                    .get("config")
                    .and_then(Value::as_str)
                    .and_then(|text| text.parse::<toml_edit::DocumentMut>().ok())
                    .and_then(|doc| doc.get("openai_base_url")?.as_str().map(str::to_string))
                    .is_some_and(|url| !url.trim().is_empty());
        if routes_elsewhere {
            if let Some(key) = auth.and_then(extract_codex_auth_api_key) {
                facts.third_party_keys.push(key);
            }
        }
        let Some(doc) = provider
            .settings_config
            .get("config")
            .and_then(Value::as_str)
            .and_then(|text| text.parse::<toml_edit::DocumentMut>().ok())
        else {
            continue;
        };
        let providers = doc.get("model_providers").and_then(Item::as_table_like);
        let base_url_of = |id: &str| {
            providers
                .and_then(|table| table.get(id))
                .and_then(Item::as_table_like)
                .and_then(|table| table.get("base_url"))
                .and_then(Item::as_str)
                .map(|url| url.trim().to_string())
        };
        // 旧版整份写入时，路由表用的是行自己的 id。只收 CC Switch 自己用过的 id（旧版预设、
        // 旧版归一的名字，见 `is_cc_switch_route_id`；记在这些 id 下的会话已经迁到 custom
        // 组）；用户自己起的 id 原样写，那张表是用户的，删了记在它下面的会话就续不上。
        let selector = doc
            .get("model_provider")
            .and_then(Item::as_str)
            .map(str::trim)
            .filter(|id| *id != ROUTE_ID && is_cc_switch_route_id(id));
        if let Some((id, base_url)) = selector.and_then(|id| Some((id, base_url_of(id)?))) {
            facts.retired.push(KnownTable {
                id: id.to_string(),
                base_url,
            });
        }
        if let Some(base_url) = doc
            .get("openai_base_url")
            .and_then(Item::as_str)
            .map(|url| url.trim().to_string())
            .filter(|url| !url.is_empty())
        {
            facts.retired.push(KnownTable {
                id: "cc-switch".to_string(),
                base_url,
            });
        }
    }
    Ok(facts)
}

/// `auth.json` 的去向（拥有所有权的版本，[`run`] 里转成 `codex_login::AuthTarget`）。
#[derive(Debug, Clone)]
enum AuthGoal {
    ThirdParty,
    /// 代理的第三方路由，或者没有直连供应商：不动原生登录，只清托管账号的登录。
    KeepNative,
    Official(Value),
    Managed(Value),
}

/// 行里的 `auth`（没有时是空对象）。
fn row_auth(provider: &Provider) -> Value {
    provider
        .settings_config
        .get("auth")
        .cloned()
        .unwrap_or_else(|| Value::Object(Map::new()))
}

/// 在内存里算好的一次 Codex 写入。
pub(crate) struct Planned {
    config: CodexConfigPatch,
    /// 第三方路由表的凭据来源：写入时按盘上有没有登录定 `requires_openai_auth`。
    stamp: Option<RouteAuth>,
    catalog: Option<Vec<u8>>,
    auth: AuthGoal,
    /// 切走的是没绑托管账号的官方卡：它行里的 `auth`。
    leaving_official: Option<Value>,
    /// 目标的供应商 id（写接管期占位的归属证明时记下来，诊断用）。
    provider_id: Option<String>,
    retired_keys: Vec<String>,
    official_logins: Vec<Value>,
    /// 目录里的官方行取自哪个登录的官方列表：拿写锁后和实际的目标登录核对。
    native_identity: Option<String>,
    /// 代理的第三方路由可以和官方路由一样写成内置 openai（不写选路，顶层 `openai_base_url`
    /// 指向本地代理）时的代理地址。写入时盘上有登录才这样写，否则仍写 custom 表：内置 openai
    /// 没有登录会卡在登录页。这样路由 / 聚合模式下换哪一家，新会话都记在 `openai` 组，
    /// 官方和第三方之间换路由时旧会话也都跟着走（Codex 续聊用线程自己记的 provider id）。
    /// 代理负责把请求带着的 ChatGPT 身份剥掉、换上第三方的 Key。
    openai_route: Option<String>,
    /// 代理契约（直连时也算，没有用处）。
    pub contract: Contract,
}

impl Planned {
    /// `config.toml` 的补丁（编辑器显示用：在内存里对 live 做一次切换投影）。
    pub(crate) fn config(&self) -> &CodexConfigPatch {
        &self.config
    }
}

/// 算出写入内容；行有问题（比如会把官方登录发给第三方）就在这里报错，什么都不写。
pub(crate) fn plan(
    db: &Database,
    owner: &Owner<'_>,
    target: &Target<'_>,
    prepared: &Prepared,
) -> Result<Planned, AppError> {
    let facts = row_facts(db)?;
    let provider = target_provider(target);
    let projection = provider.map(project).transpose()?;

    let (top, mut nested, mut exclusive) = match (&projection, provider) {
        (Some(projection), Some(provider)) => (
            projection.top.clone(),
            projection.nested.clone(),
            exclusive_of(provider, projection),
        ),
        _ => (Vec::new(), Vec::new(), Vec::new()),
    };

    let official = provider.is_some_and(is_official);
    let managed_login = prepared.target_login.as_ref().map(|(_, auth)| auth.clone());
    let mut openai_route = None;
    // 「暂停使用官方登录」只管代理契约：直连照常。
    let without_login = matches!(target, Target::Proxy { .. })
        && crate::settings::codex_proxy_without_official_login();
    let (route, stamp, auth) = match (target, &projection) {
        (Target::Direct(None), _) | (_, None) => (RouteWrite::Default, None, AuthGoal::KeepNative),
        (Target::Direct(Some(provider)), Some(projection)) => {
            let auth = match &managed_login {
                Some(login) => AuthGoal::Managed(login.clone()),
                None if official => AuthGoal::Official(row_auth(provider)),
                None => AuthGoal::ThirdParty,
            };
            match &projection.route {
                Route::Official if crate::settings::unify_codex_session_history() => (
                    RouteWrite::OfficialMirror {
                        supports_websockets: projection
                            .official_supports_websockets
                            .unwrap_or(true),
                    },
                    None,
                    auth,
                ),
                Route::Official => (
                    RouteWrite::Official {
                        dormant_base_url: configured_proxy_base_url(db),
                    },
                    None,
                    auth,
                ),
                Route::Custom {
                    id,
                    table,
                    auth: kind,
                } if id == ROUTE_ID => (RouteWrite::Custom(table.clone()), Some(*kind), auth),
                // 用户自己起的 id：选路和表都用它，旧会话和新会话留在同一组。
                Route::Custom {
                    id,
                    table,
                    auth: kind,
                } => (
                    RouteWrite::Own {
                        id: id.clone(),
                        table: table.clone(),
                        dormant_base_url: configured_proxy_base_url(db),
                    },
                    Some(*kind),
                    auth,
                ),
                Route::BuiltIn { id, table } => (
                    RouteWrite::BuiltIn {
                        id: id.clone(),
                        table: table.clone(),
                    },
                    None,
                    auth,
                ),
                Route::Default => (RouteWrite::Default, None, auth),
            }
        }
        (
            Target::Proxy {
                route, base_url, ..
            },
            Some(projection),
        ) => {
            if official {
                let auth = match &managed_login {
                    Some(login) => AuthGoal::Managed(login.clone()),
                    None => AuthGoal::Official(row_auth(route)),
                };
                // 暂停使用官方登录：官方路由也写成不要求登录的 custom 表（Codex 就不按登录
                // 账号的额度锁发送键），登录照常留在 auth.json；代理在本地拒绝官方请求，
                // 聚合里的第三方成员照常可用。
                let route = if without_login {
                    RouteWrite::Custom(proxy_route_table(ROUTE_ID, base_url, false))
                } else {
                    RouteWrite::OfficialProxy {
                        base_url: base_url.to_string(),
                        unified: crate::settings::unify_codex_session_history(),
                    }
                };
                (route, None, auth)
            } else {
                // The proxy owns its URL/auth, but the route still owns the remote
                // compaction preference. Preserve the existing UI's OpenAI-name
                // toggle and Codex's explicit override (including "unsupported").
                let mut proxy_table = proxy_route_table(ROUTE_ID, base_url, false);
                // 写完后盘上有登录时，改成和官方路由一样的写法（见 `Planned::openai_route`）。
                // 行里写了内置 openai 表达不了的客户端设置时仍写 custom 表，统一会话历史开着时
                // 本来就全在 custom 组。
                let client_owned = match &projection.route {
                    Route::Custom { table, .. } => {
                        PROXY_KEPT_CLIENT_KEYS
                            .iter()
                            .any(|key| table.contains_key(key))
                            || table
                                .get("capabilities")
                                .and_then(|capabilities| capabilities.get("remote_compaction"))
                                .is_some()
                    }
                    _ => false,
                };
                if !client_owned
                    && !without_login
                    && !crate::settings::unify_codex_session_history()
                {
                    openai_route = Some(base_url.to_string());
                }
                if let Route::Custom { table, .. } = &projection.route {
                    if table.get("name").and_then(Item::as_str) == Some("OpenAI") {
                        proxy_table.insert("name", toml_edit::value("OpenAI"));
                    }
                    if let Some(compaction) = table
                        .get("capabilities")
                        .and_then(|capabilities| capabilities.get("remote_compaction"))
                    {
                        let mut capabilities = Table::new();
                        capabilities.insert("remote_compaction", compaction.clone());
                        proxy_table.insert("capabilities", Item::Table(capabilities));
                    }
                    // 重试次数和流空闲超时是 Codex 客户端自己的行为（对本地路由同样生效），
                    // 照搬行里的值；旧版接管只改地址，这几个键一直留着（#8265）。
                    for key in PROXY_KEPT_CLIENT_KEYS {
                        if let Some(value) = table.get(key) {
                            proxy_table.insert(key, value.clone());
                        }
                    }
                }
                (
                    RouteWrite::Custom(proxy_table),
                    // 暂停使用官方登录时不按盘上的登录补 `requires_openai_auth`，恒为 false。
                    (!without_login).then_some(RouteAuth::Bearer),
                    AuthGoal::KeepNative,
                )
            }
        }
    };

    let stack = match target {
        Target::Proxy { stack, .. } => *stack,
        Target::Direct(_) => &[],
    };
    // 聚合模式下不写行里的子代理设置：行里是路由那家的模型名，主模型换成别家的 Stack 模型
    // 后，子代理会被悄悄发回路由那家。改用聚合面板的设备级设置（见 [`stack_subagent_nested`]）。
    if !stack.is_empty() {
        nested.retain(|(path, _)| !is_subagent_key(path));
    }
    let mut stack_catalog = match (provider, &projection) {
        (Some(provider), Some(projection)) => stack_catalog(provider, projection, stack, prepared)?,
        _ => None,
    };
    if let Some(catalog) = stack_catalog.as_mut() {
        // 聚合下的自动审批模型用聚合设置里的（卡上的只在直连、路由下用），不在合并目录里就
        // 不写，用 Codex 的默认。
        if let Some(model) = crate::settings::codex_stack_auto_review_model() {
            apply_codex_auto_review_model(catalog, &model);
        }
    }
    if let Some(catalog) = &stack_catalog {
        let (model, effort) = crate::settings::codex_stack_subagent();
        // 原生 slug 只对应官方默认那家：默认换成第三方后，同名的第三方模型不能顶替。
        let model = model.filter(|m| m.starts_with("ccs-") || provider.is_some_and(is_official));
        nested.extend(stack_subagent_nested(
            catalog,
            model.as_deref(),
            effort.as_deref(),
        ));
    }
    let catalog = match (stack_catalog, provider, &projection) {
        (Some(catalog), _, _) => {
            // 窗口类全局键会覆盖目录里的每一行，改由各家写进自己的行。
            exclusive.retain(|(key, _)| !STACK_SUNK_WINDOW_KEYS.contains(&key.as_str()));
            Some(catalog)
        }
        (None, Some(provider), Some(projection)) => {
            plan_codex_model_catalog(
                &provider.settings_config,
                &projection.catalog_input_text(),
                crate::proxy::providers::resolve_codex_catalog_tool_profile(provider),
            )?
            .catalog
        }
        _ => None,
    };
    let catalog = catalog
        .map(|catalog| sorted_json_bytes(&catalog))
        .transpose()?;

    let leaving_official = owner
        .provider()
        .filter(|provider| is_official(provider) && managed_account(provider).is_none())
        .map(row_auth);

    let config = CodexConfigPatch {
        top,
        nested,
        exclusive,
        outgoing: outgoing_exclusive(owner),
        route,
        catalog: catalog.is_some(),
        retired: facts.retired,
    };
    let official_login = match &auth {
        AuthGoal::Official(row_auth) => codex_login::official_login_requirement(row_auth),
        _ => None,
    };
    let contract = contract_of(
        target,
        &config,
        catalog.as_deref(),
        prepared,
        official_login.as_deref(),
        openai_route.is_some(),
        without_login,
    );
    Ok(Planned {
        config,
        stamp,
        openai_route,
        catalog,
        auth,
        leaving_official,
        provider_id: provider.map(|provider| provider.id.clone()),
        retired_keys: facts.third_party_keys,
        official_logins: facts.official_logins,
        native_identity: prepared
            .native
            .as_ref()
            .and_then(NativeRows::identity)
            .map(str::to_string),
        contract,
    })
}

/// 能不能加进 Stack：配置要能解析。之后才坏掉的成员在目录里跳过（见 [`stack_catalog`]）。
pub(crate) fn check_stack_member(provider: &Provider) -> Result<(), AppError> {
    project(provider).map(|_| ()).map_err(|error| {
        AppError::Message(format!(
            "「{name}」的配置有问题，不能加入聚合 (The configuration of \"{name}\" is invalid, so it cannot join the aggregation): {error}",
            name = provider.name
        ))
    })
}

/// 路由那家的行指定了自己管理的模型目录文件（`model_catalog_json`）：Codex 只读那个
/// 文件，Stack 模型合并不进去。
pub(crate) fn route_owns_catalog(route: &Provider) -> bool {
    project(route).is_ok_and(|projection| row_catalog_pointer(&projection.top).is_some())
}

/// 去掉路由那家行里自己指定的模型目录指针之后的 `settings_config`；行里没有时为 `None`。
pub(crate) fn settings_without_row_catalog(route: &Provider) -> Option<Value> {
    let text = without_row_catalog(route.settings_config.get("config")?.as_str()?)?;
    let mut settings = route.settings_config.clone();
    settings
        .as_object_mut()?
        .insert("config".to_string(), Value::String(text));
    Some(settings)
}

/// 代理契约的路由表从行的路由表照搬的客户端键：Codex 自己的重试和流空闲超时。
pub(super) const PROXY_KEPT_CLIENT_KEYS: &[&str] = &[
    "request_max_retries",
    "stream_max_retries",
    "stream_idle_timeout_ms",
];

/// 发布了 Stack 模型时不写进 `config.toml` 的全局键：Codex 拿它们覆盖目录里的每一行。
const STACK_SUNK_WINDOW_KEYS: &[&str] = &["model_context_window", "model_auto_compact_token_limit"];

/// `[agents]` 里的子代理模型和推理强度（`floor::CODEX_FLOOR_NESTED` 的前两项）。
fn is_subagent_key(path: &[String]) -> bool {
    path.first().is_some_and(|table| table == "agents")
}

/// 聚合面板选的子代理模型和推理强度，按合并目录校验后写进 `[agents]`。Codex 在整张目录里按
/// slug 找子代理模型，找不到、或者推理强度不在那个模型的档位里，每次派子代理都会直接失败
/// （codex-rs `agent/child_config.rs`）：模型不在目录里（成员移除、模型不再发布）就都不写，
/// 子代理跟随主模型；强度不在档位里只写模型，用模型的默认档。父 agent 用新版工具时 Codex
/// 不接受 `multi_agent_version = "disabled"` 的模型，这种也不写。
fn stack_subagent_nested(
    catalog: &Value,
    model: Option<&str>,
    effort: Option<&str>,
) -> Vec<(Vec<String>, TomlValue)> {
    let Some(model) = model else {
        return Vec::new();
    };
    let Some(entry) = catalog
        .get("models")
        .and_then(Value::as_array)
        .and_then(|models| {
            models
                .iter()
                .find(|entry| entry.get("slug").and_then(Value::as_str) == Some(model))
        })
    else {
        return Vec::new();
    };
    if entry.get("multi_agent_version").and_then(Value::as_str) == Some("disabled") {
        return Vec::new();
    }
    let path = |key: &str| vec!["agents".to_string(), key.to_string()];
    let mut nested = vec![(path("default_subagent_model"), TomlValue::from(model))];
    if let Some(effort) = effort.filter(|effort| catalog_entry_efforts(entry).any(|e| e == *effort))
    {
        nested.push((
            path("default_subagent_reasoning_effort"),
            TomlValue::from(effort),
        ));
    }
    nested
}

/// 聚合面板「子代理模型」下拉的选项：发布 Stack 模型的成员（按名单顺序）发布的每个模型，
/// 带上它在合并目录里的推理强度档位。和 [`stack_catalog`] 用同一份第三方行，
/// 配置坏掉的成员同样跳过。官方行见 [`published_official_subagent_choices`]。
pub(crate) fn stack_subagent_choices(
    members: &[Member],
) -> Vec<crate::mode::stack::StackSubagentModel> {
    let mut choices = Vec::new();
    for member in members {
        let Ok(projection) = project(&member.provider) else {
            continue;
        };
        let config_text = projection.catalog_input_text();
        let row = CodexCatalogRow {
            settings: &member.provider.settings_config,
            config_text: &config_text,
            profile: crate::proxy::providers::resolve_codex_catalog_tool_profile(&member.provider),
        };
        let Ok(entries) = codex_stack_third_party_rows(&row) else {
            continue;
        };
        for entry in &entries {
            let Some(model) = entry.get("slug").and_then(Value::as_str) else {
                continue;
            };
            let display = entry
                .get("display_name")
                .and_then(Value::as_str)
                .unwrap_or(model);
            choices.push(crate::mode::stack::StackSubagentModel {
                id: crate::mode::stack::encode(&AppType::Codex, &member.key, model, false),
                provider_id: member.provider.id.clone(),
                display_name: crate::mode::stack::display_name(display, &member.provider.name),
                efforts: catalog_entry_efforts(entry).map(str::to_string).collect(),
                default_effort: entry
                    .get("default_reasoning_level")
                    .and_then(Value::as_str)
                    .map(str::to_string),
            });
        }
    }
    choices
}

/// Only the active official route may expose unprefixed catalog models.
pub(crate) fn published_official_subagent_choices(
    provider: &Provider,
) -> Vec<crate::mode::stack::StackSubagentModel> {
    if !is_official(provider) || route_owns_catalog(provider) {
        return Vec::new();
    }
    crate::config::read_json_file::<Value>(&get_codex_model_catalog_path())
        .map(|catalog| official_subagent_choices(&catalog, provider))
        .unwrap_or_default()
}

fn official_subagent_choices(
    catalog: &Value,
    provider: &Provider,
) -> Vec<crate::mode::stack::StackSubagentModel> {
    catalog
        .get("models")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|entry| entry.get("visibility").and_then(Value::as_str) == Some("list"))
        .filter(|entry| {
            entry.get("multi_agent_version").and_then(Value::as_str) != Some("disabled")
        })
        .filter_map(|entry| {
            let model = entry.get("slug")?.as_str()?;
            // Keep this aligned with the UI's reserved-prefix filtering, including
            // incomplete ccs-* names that the router treats as plain models.
            if model.starts_with("ccs-") {
                return None;
            }
            let display = entry
                .get("display_name")
                .and_then(Value::as_str)
                .unwrap_or(model);
            Some(crate::mode::stack::StackSubagentModel {
                id: model.to_string(),
                provider_id: provider.id.clone(),
                display_name: crate::mode::stack::display_name(display, &provider.name),
                efforts: catalog_entry_efforts(entry).map(str::to_string).collect(),
                default_effort: entry
                    .get("default_reasoning_level")
                    .and_then(Value::as_str)
                    .map(str::to_string),
            })
        })
        .collect()
}

/// 目录条目支持的推理强度（`supported_reasoning_levels[].effort`）。
fn catalog_entry_efforts(entry: &Value) -> impl Iterator<Item = &str> {
    entry
        .get("supported_reasoning_levels")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|level| level.get("effort").and_then(Value::as_str))
}

/// 发布了 Stack 模型时的合并目录（路由那家的行在前，Stack 里的在后）；没有要发布的 Stack 模型，
/// 或者这次发布不了时为 `None`，目录照原来的规则算。
fn stack_catalog(
    route: &Provider,
    projection: &CodexProjection,
    stack: &[Member],
    prepared: &Prepared,
) -> Result<Option<serde_json::Value>, AppError> {
    if stack.is_empty() {
        return Ok(None);
    }
    // 路由那家的行指定了自己管理的目录文件：Codex 只读那个文件，合并不进去（界面上
    // 由 `route_owns_catalog` 给出提示）。
    if row_catalog_pointer(&projection.top).is_some() {
        log::warn!(
            "Codex 路由供应商 {} 使用自己的模型目录文件，Stack 模型不发布",
            route.id
        );
        return Ok(None);
    }
    let route_text = projection.catalog_input_text();
    let route_row = if is_official(route) {
        // 写了目录之后 Codex 只认文件里的模型：拿不到官方行时不能写出只有 Stack 模型的目录。
        match prepared.native.as_ref().and_then(NativeRows::rows) {
            Some(rows) => CodexStackRoute::Official {
                native: rows.to_vec(),
                config_text: &route_text,
            },
            None => {
                if prepared.native.is_some() {
                    log::warn!("读取不到 Codex 模型列表，Stack 模型暂不发布");
                }
                return Ok(None);
            }
        }
    } else {
        CodexStackRoute::ThirdParty(CodexCatalogRow {
            settings: &route.settings_config,
            config_text: &route_text,
            profile: crate::proxy::providers::resolve_codex_catalog_tool_profile(route),
        })
    };

    // 一家的配置坏了（比如云同步带来的行解析不了）只跳过这一家：报错会让进出代理、换
    // 路由、启动时接上这些 Codex 写入全部失败。
    let inputs: Vec<_> = stack
        .iter()
        .filter_map(|member| match project(&member.provider) {
            Ok(projection) => Some((
                member,
                projection.catalog_input_text(),
                crate::proxy::providers::resolve_codex_catalog_tool_profile(&member.provider),
            )),
            Err(error) => {
                log::warn!(
                    "Stack 模型「{}」的配置有问题，这次不发布它: {error}",
                    member.provider.name
                );
                None
            }
        })
        .collect();
    let members: Vec<CodexStackCatalogMember<'_>> = inputs
        .iter()
        .map(|(member, config_text, profile)| CodexStackCatalogMember {
            key: &member.key,
            provider_name: &member.provider.name,
            row: CodexCatalogRow {
                settings: &member.provider.settings_config,
                config_text,
                profile: *profile,
            },
        })
        .collect();
    plan_codex_stack_catalog(
        route_row,
        &members,
        crate::settings::codex_stack_classic_tools(),
    )
    .map(Some)
}

fn table_text(table: &Table) -> String {
    let mut table = table.clone();
    table.remove("requires_openai_auth");
    let mut doc = toml_edit::DocumentMut::new();
    doc.insert("t", Item::Table(table));
    doc.to_string()
}

/// 代理契约：路由供应商在客户端那一侧的全部要求。摘要相同，换路由时客户端文件就不读
/// 也不写。`requires_openai_auth` 跟着盘上的登录走，不算进契约；官方路由要的是谁的登录
/// （托管账号，或 `official_login`：没绑托管账号的官方卡行里的账号）算进去。
fn contract_of(
    target: &Target<'_>,
    config: &CodexConfigPatch,
    catalog: Option<&[u8]>,
    prepared: &Prepared,
    official_login: Option<&str>,
    openai_route: bool,
    without_login: bool,
) -> Contract {
    let base_url = match target {
        Target::Proxy { base_url, .. } => *base_url,
        Target::Direct(_) => "",
    };
    let (selector, table) = match &config.route {
        RouteWrite::Custom(table) => (ROUTE_ID, table_text(table)),
        RouteWrite::Own { id, table, .. } => (id.as_str(), table_text(table)),
        RouteWrite::OfficialProxy {
            base_url,
            unified: true,
        } => (
            ROUTE_ID,
            table_text(&official_mirror_table(Some(base_url), false)),
        ),
        // 不写选路，改道写在顶层（地址已经在 `url` 里）。
        RouteWrite::OfficialProxy { unified: false, .. } => ("", "openai_base_url".to_string()),
        _ => ("", String::new()),
    };
    let pairs = |entries: &[(String, TomlValue)]| -> Vec<Value> {
        let mut pairs: Vec<Value> = entries
            .iter()
            .map(|(key, value)| serde_json::json!([key, value_text(value)]))
            .collect();
        pairs.sort_by_key(|pair| pair[0].as_str().unwrap_or_default().to_string());
        pairs
    };
    let nested: Vec<Value> = config
        .nested
        .iter()
        .map(|(path, value)| serde_json::json!([path.join("."), value_text(value)]))
        .collect();
    let mut parts = serde_json::json!({
        "app": "codex",
        "version": CONTRACT_VERSION,
        "url": base_url,
        "top": pairs(&config.top),
        "nested": nested,
        "exclusive": pairs(&config.exclusive),
        "selector": selector,
        "table": table,
        "catalog": digest(catalog),
        "managed": prepared.target_login.as_ref().map(|(account, _)| account),
        "login": official_login,
    });
    // 第三方路由按登录写成内置 openai：和以前只写 custom 表的契约区分开，升级后接上时重写一次。
    if openai_route {
        parts["openai_route"] = Value::Bool(true);
    }
    // 暂停使用官方登录改的是不进契约的 `requires_openai_auth`：单独记一笔，开关一动就重写。
    if without_login {
        parts["without_login"] = Value::Bool(true);
    }
    let key = digest(Some(
        &serde_json::to_vec(&parts).expect("contract parts serialize"),
    ))
    .expect("digest");
    Contract {
        version: CONTRACT_VERSION,
        key,
        exclusive: config
            .exclusive
            .iter()
            .map(|(key, value)| (key.clone(), Value::String(value_text(value))))
            .collect(),
    }
}

/// 读到的登录暂存。
struct LoadedStash {
    stash: LoginStash,
    pre: Option<Vec<u8>>,
    /// 文件在但解析不了（截断、半截拷贝）：里面可能还有登录，不能覆盖。按空的用，这次
    /// 要往里存登录就停下。
    unreadable: Option<String>,
}

/// 读登录暂存。`live` 是现在的 `auth.json`：升级更早版本的暂存时要用（见 `LoginStash::loaded`）。
fn load_stash(store: &DeviceStore, official_logins: &[Value], live: Option<&Value>) -> LoadedStash {
    let path = store.file(STASH_FILENAME);
    let pre = read_current(&path).ok().flatten();
    let (stash, unreadable) = match pre.as_deref().map(serde_json::from_slice::<LoginStash>) {
        Some(Ok(stash)) => (stash.loaded(official_logins, live), None),
        Some(Err(err)) => {
            log::warn!("Codex 登录暂存 {} 无法解析: {err}", path.display());
            (
                LoginStash {
                    initialized: true,
                    ..LoginStash::default()
                },
                Some(err.to_string()),
            )
        }
        None => (LoginStash::seeded_from_rows(official_logins), None),
    };
    LoadedStash {
        stash,
        pre,
        unreadable,
    }
}

fn guarded(pre: Option<&[u8]>, then: WholeFile) -> Guarded {
    Guarded {
        expected_pre: digest(pre),
        then,
    }
}

/// 读 CC Switch 写接管期占位时留下的归属证明（#8390）。没有、读不出来、或者解析不了时
/// 为 `None`：认不出就不认这份 `auth.json` 是 CC Switch 写的，宁可保守。
fn read_takeover() -> Option<TakeoverRecord> {
    let path = get_codex_auth_takeover_record_path();
    let bytes = read_current(&path).ok().flatten()?;
    match serde_json::from_slice::<TakeoverRecord>(&bytes) {
        Ok(record) => Some(record),
        Err(err) => {
            log::warn!(
                "Codex 接管凭据证明 {} 无法解析，这次不按占位处理: {err}",
                path.display()
            );
            None
        }
    }
}

/// 证明跟随写入的 Key。重复接管沿用原身份，除非这次实际换下了新的 OAuth 登录。
/// 退出时若原登录未能还原，不把仍在使用的占位 Key 误认成用户主动选择的凭据。
fn takeover_after(
    auth: &Option<Option<Value>>,
    op_name: &str,
    provider_id: Option<String>,
    live: Option<&Value>,
    previous: Option<&TakeoverRecord>,
    pre: Option<&[u8]>,
) -> Result<Option<Guarded>, AppError> {
    match auth {
        Some(Some(written)) if codex_live_auth_is_stale_third_party_residue(written) => {
            let key = extract_codex_auth_api_key(written)
                .ok_or_else(|| AppError::Message("纯 Key 的 auth.json 没有 Key".into()))?;
            let key_sha256 = digest(Some(key.as_bytes()))
                .ok_or_else(|| AppError::Message("纯 Key 的 auth.json 没有摘要".into()))?;
            let fresh = live
                .filter(|auth| codex_auth_has_credential_login_material(auth))
                .map(codex_login::identity);
            let same_key = previous.filter(|record| {
                record.version == TakeoverRecord::VERSION && record.key_sha256 == key_sha256
            });
            // 只保留仍与磁盘占位相符、确实换下过登录的证明。普通切卡仍以卡的 Key 为准。
            let pending = matches!(op_name, op::EXIT | op::DETACH)
                && same_key.is_some_and(|record| record.displaced.is_some())
                && live.is_some_and(|auth| codex_login::is_taken_over(auth, same_key));
            let entering = matches!(op_name, op::ENTER | op::ATTACH)
                && (fresh.is_some()
                    || same_key.is_none_or(|record| record.intent == TakeoverIntent::Takeover));
            let intent = if entering || pending {
                TakeoverIntent::Takeover
            } else {
                TakeoverIntent::OfficialApiKey
            };
            // 仅当磁盘上的 Key 仍属于旧证明时才继承身份，避免把旧账号带入新的接管。
            let displaced = fresh.or_else(|| {
                let old = previous?;
                let current = extract_codex_auth_api_key(live?)?;
                if old.owns(&current) {
                    old.displaced.clone()
                } else {
                    None
                }
            });
            let record = TakeoverRecord {
                version: TakeoverRecord::VERSION,
                key_sha256,
                intent,
                provider_id,
                displaced,
            };
            if previous == Some(&record) {
                return Ok(None);
            }
            let bytes = serde_json::to_vec_pretty(&record)
                .map_err(|e| AppError::Message(format!("序列化 Codex 接管凭据证明失败: {e}")))?;
            Ok(Some(guarded(pre, WholeFile::Write(bytes))))
        }
        // 写了真登录（还回去了）或删掉了文件：证明作废。
        Some(_) => Ok(pre.map(|bytes| guarded(Some(bytes), WholeFile::Delete))),
        // 这次不动 auth.json：证明照旧。
        None => Ok(None),
    }
}

/// 执行一次 Codex 写入：拿写锁，决定 `auth.json` 的去向，和 `config.toml`、模型目录、
/// 托管账号标记、登录暂存一起提交，最后落定 `pending`（指针、模式状态）。
pub(crate) fn run(
    db: &Database,
    op: &str,
    planned: Planned,
    prepared: &Prepared,
    pending: PendingTarget,
) -> Result<OperationReport, AppError> {
    run_with_edits(db, op, planned, prepared, pending, None)
}

/// 同 [`run`]，另把编辑器里对全局设置的改动在同一次 `config.toml` 写入里应用。
pub(crate) fn run_with_edits(
    db: &Database,
    op: &str,
    planned: Planned,
    prepared: &Prepared,
    pending: PendingTarget,
    edits: Option<&super::editor_toml::TomlEdits>,
) -> Result<OperationReport, AppError> {
    // 先补完上一次的操作，再读 auth.json 和登录暂存：补完会改写它们，按补完前读到的内容
    // 写下去会被当成外部修改；`owner` 也是调用方按补完前的指针定的。
    let write = AppWrite::begin(db, app())?;
    let store = &write.store;

    // 切走的托管账号：采纳之后 CLI 又刷新了就停下，免得删掉新 token。
    if let Some((account, outgoing)) = &prepared.outgoing {
        outgoing.ensure_unchanged(account)?;
    }

    // auth.json 读不了（比如被换成了目录）：不碰它，其余照常写。
    let auth_path = get_codex_auth_path();
    let (auth_pre, auth_readable) = match read_current(&auth_path) {
        Ok(pre) => (pre, true),
        Err(err) => {
            log::warn!("读取 Codex auth.json 失败，这次不改动它: {err}");
            (None, false)
        }
    };
    let live_auth = auth_pre
        .as_deref()
        .map(|bytes| serde_json::from_slice::<Value>(bytes).unwrap_or(Value::Null));
    let live_is_managed = live_is_managed(prepared, live_auth.as_ref());
    let outgoing_missing = prepared
        .outgoing
        .as_ref()
        .is_some_and(|(_, guard)| matches!(guard, CodexLiveAuthSwitchGuard::MissingAccount));

    let LoadedStash {
        stash,
        pre: stash_pre,
        unreadable: stash_unreadable,
    } = load_stash(store, &planned.official_logins, live_auth.as_ref());
    // 接管期占位的归属证明：只有摘要对得上，这份纯 Key 才算 CC Switch 写的（#8390）。
    let takeover_path = get_codex_auth_takeover_record_path();
    let takeover_pre = read_current(&takeover_path)?;
    let takeover_record = takeover_pre
        .as_deref()
        .and_then(|bytes| serde_json::from_slice::<TakeoverRecord>(bytes).ok());
    let preserve = preserve_login(op);
    let auth_plan = codex_login::plan(AuthInput {
        live: live_auth.as_ref(),
        live_is_managed,
        third_party_keys: &planned.retired_keys,
        takeover: takeover_record.as_ref(),
        leaving_official: planned.leaving_official.as_ref(),
        target: auth_target(&planned.auth, op),
        stash,
        now: chrono::Utc::now().timestamp(),
    });
    let config_text = read_config_text();
    // 目录里的官方行是按拿锁前预测的登录取的：实际的目标登录换了人（Codex 恰好重新登录、
    // settle 补完了上一次操作），就停下，什么都不写。不能换成别的来源：目录已经算进契约。
    // 钥匙串用取完官方行后读到的那次（见 `prepare_official_rows`），不在锁里读。
    if let Some(expected) = &planned.native_identity {
        let keychain = || {
            prepared
                .keychain
                .clone()
                .unwrap_or(CodexKeychainLogin::Unknown)
        };
        let actual = login_after(&auth_plan, live_auth.as_ref(), &config_text, keychain)
            .and_then(|auth| OfficialLogin::of(&auth).ok())
            .map(|login| login.identity);
        if actual.as_deref() != Some(expected.as_str()) {
            return Err(AppError::localized(
                "codex.official_models_login_changed",
                "Codex 的登录在这次操作期间变了，官方模型列表对不上新的登录。本次没有写入任何文件，请重试",
                "The Codex login changed during this operation, so the official model list no longer matches it. Nothing was written; please try again",
            ));
        }
    }
    // 暂存坏了只当它是空的读；要往里存登录（`auth.json` 里的登录要被删掉或换掉）时照写
    // 会覆盖掉里面原有的登录，停下。
    if let (Some(err), Some(_)) = (&stash_unreadable, &auth_plan.stash) {
        let path = store.file(STASH_FILENAME);
        return Err(AppError::localized(
            "codex.login_stash_unreadable",
            format!(
                "Codex 登录暂存 {} 无法解析（{err}）。这次切换要把 auth.json 里的登录存进去，照写会覆盖暂存里原有的登录。请修复或移走这个文件后重试。本次没有写入任何文件",
                path.display()
            ),
            format!(
                "The Codex login stash {} cannot be parsed ({err}). This switch needs to save the login from auth.json into it, and writing it would overwrite the logins it already holds. Repair or move the file away and try again. Nothing was written",
                path.display()
            ),
        ));
    }

    // Codex 把登录存在哪由 `cli_auth_credentials_store` 决定：只存 auth.json 时看它；
    // 存在系统钥匙串（keyring、auto）或认不出时看不到登录，直连按保留登录开关、代理按
    // 「登录不动」处理；ephemeral 从不落盘，当成没登录。
    let login = match codex_config_auth_store_mode(&config_text) {
        CodexAuthStoreMode::File => auth_plan.login_on_disk,
        CodexAuthStoreMode::Ephemeral => false,
        CodexAuthStoreMode::Keyring | CodexAuthStoreMode::Auto | CodexAuthStoreMode::Unknown => {
            !matches!(planned.auth, AuthGoal::ThirdParty) || preserve
        }
    };
    let mut config = planned.config;
    if let Some(base_url) = planned.openai_route.filter(|_| login) {
        config.route = RouteWrite::OfficialProxy {
            base_url,
            unified: false,
        };
    }
    if let (Some(kind), RouteWrite::Custom(table) | RouteWrite::Own { table, .. }) =
        (planned.stamp, &mut config.route)
    {
        if matches!(kind, RouteAuth::Bearer | RouteAuth::EnvKey) {
            table.insert(
                "requires_openai_auth",
                toml_edit::value(requires_openai_auth(kind, login)),
            );
        }
    }

    let auth_patch = auth_plan
        .auth
        .clone()
        .filter(|_| auth_readable)
        .map(|auth| {
            let then = match auth {
                Some(auth) => sorted_json_bytes(&auth).map(WholeFile::Write),
                None => Ok(WholeFile::Delete),
            };
            then.map(|then| guarded(auth_pre.as_deref(), then))
        });
    let auth_patch = auth_patch.transpose()?;

    let marker_path = get_codex_managed_oauth_live_auth_marker_path();
    let marker_pre = read_current(&marker_path)?;
    let marker_patch = match (&prepared.target_login, &auth_plan.auth) {
        (Some((account, login)), Some(Some(written))) if written == login => {
            codex_managed_oauth_marker_bytes(login, account)?
                .map(|bytes| guarded(marker_pre.as_deref(), WholeFile::Write(bytes)))
        }
        _ if marker_pre.is_some()
            && ((live_is_managed && auth_plan.auth == Some(None)) || outgoing_missing) =>
        {
            Some(guarded(marker_pre.as_deref(), WholeFile::Delete))
        }
        _ => None,
    };

    let stash_patch = auth_plan
        .stash
        .as_ref()
        .map(|stash| {
            serde_json::to_vec_pretty(stash)
                .map(|bytes| guarded(stash_pre.as_deref(), WholeFile::Write(bytes)))
                .map_err(|e| AppError::Message(format!("序列化 Codex 登录暂存失败: {e}")))
        })
        .transpose()?;
    let takeover_patch = takeover_after(
        &auth_plan.auth,
        op,
        planned.provider_id.clone(),
        live_auth.as_ref().filter(|_| !live_is_managed),
        takeover_record.as_ref(),
        takeover_pre.as_deref(),
    )?;
    let catalog_patch = planned.catalog.map(WholeFile::Write);
    // 先应用编辑器里的全局改动（有的话），再换关键字段。
    let mut config_steps: Vec<&dyn TomlDocPatch> = Vec::new();
    if let Some(edits) = edits {
        config_steps.push(edits);
    }
    config_steps.push(&config);
    let config_patch = TomlSteps(config_steps);

    let mut changes: Vec<FileChange<'_>> = Vec::new();
    // auth.json 放第一个：Codex CLI 恰好在这时刷新了登录，就在发布任何文件之前停下。
    if let Some(patch) = &auth_patch {
        changes.push(FileChange {
            file: LiveFile::private(&auth_path),
            patch: patch as &dyn LivePatch,
        });
    }
    changes.push(FileChange {
        file: LiveFile::private(get_codex_config_path()),
        patch: &config_patch,
    });
    if let Some(patch) = &catalog_patch {
        changes.push(FileChange {
            file: LiveFile::shared(get_codex_model_catalog_path()),
            patch,
        });
    }
    if let Some(patch) = &marker_patch {
        changes.push(FileChange {
            file: LiveFile::private(&marker_path),
            patch,
        });
    }
    if let Some(patch) = &stash_patch {
        changes.push(FileChange {
            file: LiveFile::private(store.file(STASH_FILENAME)),
            patch,
        });
    }
    if let Some(patch) = &takeover_patch {
        changes.push(FileChange {
            file: LiveFile::private(&takeover_path),
            patch,
        });
    }

    let report = write.run(op, &changes, pending);
    // 按磁盘上的实际内容记新启动的 Codex 会读到的目录：失败时可能已经发布了一部分。
    super::codex_client_catalog::observe(store);
    report
}

/// 直连写入：`prepare` → `plan` → `run`。
pub(crate) fn write_direct(
    db: &Database,
    manager: &Arc<CodexOAuthManager>,
    op: &str,
    owner: Owner<'_>,
    target: Option<&Provider>,
    pending: PendingTarget,
) -> Result<OperationReport, AppError> {
    let target = Target::Direct(target);
    let prepared = prepare(manager, &owner, &target)?;
    let planned = plan(db, &owner, &target, &prepared)?;
    run(db, op, planned, &prepared, pending)
}

/// 直连的当前供应商：按现在的官方列表重算模型目录，和盘上的不同就只换目录文件，返回换了
/// 没有。不走 [`write_direct`]：顶层 `model` 会被换回行里的，冲掉用户在 Codex 里选的模型。
/// 客户端没指向 CC Switch 的目录，或者还没读到过 Codex 的列表（照写会退回通用模板）时不动。
/// 调用方持有切换锁。
pub(crate) fn refresh_catalog(db: &Database, provider: &Provider) -> Result<bool, AppError> {
    if !codex_bundled_models_loaded() || !live_catalog_is_ours(&read_config_text()) {
        return Ok(false);
    }
    let projection = project(provider)?;
    let Some(catalog) = plan_codex_model_catalog(
        &provider.settings_config,
        &projection.catalog_input_text(),
        crate::proxy::providers::resolve_codex_catalog_tool_profile(provider),
    )?
    .catalog
    else {
        return Ok(false);
    };
    let patch = WholeFile::Write(sorted_json_bytes(&catalog)?);
    let write = AppWrite::begin(db, app())?;
    let changes = [FileChange {
        file: LiveFile::shared(get_codex_model_catalog_path()),
        patch: &patch,
    }];
    let report = write.run(op::APPLY, &changes, PendingTarget::default());
    super::codex_client_catalog::observe(&write.store);
    report.map(|report| !report.changed.is_empty())
}

/// 只校验，不写：切换前用它挡住会被拒绝的目标（行有问题时指针不能先动）。
pub(crate) fn preflight(db: &Database, provider: &Provider) -> Result<(), AppError> {
    let target = Target::Direct(Some(provider));
    plan(db, &Owner::None, &target, &Prepared::default()).map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::{
        is_proxy_base_url, official_subagent_choices, stack_subagent_nested, takeover_after,
        Provider, TakeoverRecord,
    };
    use crate::live::engine::digest;
    use crate::live::patch::WholeFile;
    use crate::mode::state::op;
    use serde_json::{json, Value};

    /// #8390：写了纯 Key 才留下归属证明，记下被换下去的那个原生登录；写了真登录或删掉
    /// 文件就把证明作废；这次不动 auth.json 就什么都不碰。
    #[test]
    fn takeover_record_follows_what_the_operation_writes() {
        let key_only = json!({ "OPENAI_API_KEY": "wbk-placeholder" });
        let other_key = json!({ "OPENAI_API_KEY": "wbk-other" });
        let login = json!({
            "auth_mode": "chatgpt",
            "tokens": { "access_token": "access-1", "account_id": "account-1" },
        });

        // 进入路由时写纯 Key：记下摘要、意图和换下去的登录。
        let written = takeover_after(
            &Some(Some(key_only.clone())),
            op::ENTER,
            Some("codex-official".into()),
            Some(&login),
            None,
            None,
        )
        .expect("the record serializes")
        .expect("writing a key-only file leaves a record");
        assert_eq!(written.expected_pre, None, "no record existed");
        let WholeFile::Write(bytes) = written.then else {
            panic!("the record is written");
        };
        let record: Value = serde_json::from_slice(&bytes).expect("the record parses");
        assert_eq!(record["version"], 2);
        assert_eq!(record["intent"], "takeover");
        assert_eq!(record["provider_id"], "codex-official");
        assert_eq!(
            record["displaced"], "account:account-1",
            "the record names the login the key displaced"
        );
        assert_eq!(
            record["key_sha256"].as_str().map(str::len),
            Some(64),
            "the record binds the key by its digest"
        );

        // 普通切到一张声明了 API Key 的官方卡：同样的纯 Key，意图不同。
        let switched = takeover_after(
            &Some(Some(key_only.clone())),
            op::SWITCH,
            Some("codex-official".into()),
            Some(&login),
            None,
            None,
        )
        .expect("the record serializes")
        .expect("a switch writes a record too");
        let WholeFile::Write(bytes) = switched.then else {
            panic!("the record is written");
        };
        let switched: Value = serde_json::from_slice(&bytes).expect("the record parses");
        assert_eq!(
            switched["intent"], "official_api_key",
            "a plain switch must not claim a takeover"
        );

        // 写了真登录（还回去了）：证明作废。
        let deleted = takeover_after(
            &Some(Some(login.clone())),
            op::EXIT,
            Some("codex-official".into()),
            Some(&key_only),
            None,
            Some(b"old"),
        )
        .expect("the delete is planned")
        .expect("an existing record is deleted");
        assert_eq!(deleted.then, WholeFile::Delete);

        // 删掉 auth.json 也一样。
        let deleted = takeover_after(
            &Some(None),
            op::EXIT,
            None,
            Some(&key_only),
            None,
            Some(b"old"),
        )
        .expect("the delete is planned")
        .expect("an existing record is deleted");
        assert_eq!(deleted.then, WholeFile::Delete);

        // 没有证明、这次也不删：不留空操作。
        assert!(
            takeover_after(&Some(None), op::EXIT, None, Some(&key_only), None, None)
                .expect("nothing to do")
                .is_none()
        );
        // 这次不动 auth.json：证明照旧。
        assert!(
            takeover_after(&None, op::EXIT, None, Some(&login), None, Some(b"old"))
                .expect("nothing to do")
                .is_none()
        );

        // 规则 1：同一份 Key 再写一次（重复进入路由），旧证明原样保留。
        let previous: TakeoverRecord = serde_json::from_value(record.clone()).expect("parse");
        assert!(
            takeover_after(
                &Some(Some(key_only.clone())),
                op::ENTER,
                Some("codex-official".into()),
                Some(&key_only),
                Some(&previous),
                Some(b"old"),
            )
            .expect("no error")
            .is_none(),
            "re-entering with the same key keeps the proof"
        );

        // 规则 2a：换成另一份 Key，但 live 里没有原生登录：沿用旧的 displaced。
        let WholeFile::Write(bytes) = takeover_after(
            &Some(Some(other_key.clone())),
            op::ENTER,
            Some("codex-official".into()),
            Some(&key_only),
            Some(&previous),
            Some(b"old"),
        )
        .expect("the record serializes")
        .expect("a new key rewrites the record")
        .then
        else {
            panic!("the record is written");
        };
        let rewritten: Value = serde_json::from_slice(&bytes).expect("the record parses");
        assert_eq!(
            rewritten["displaced"], "account:account-1",
            "the original login must survive key rotation"
        );
        assert_ne!(
            rewritten["key_sha256"], record["key_sha256"],
            "the digest follows the key that is on disk"
        );

        // 规则 2b：换成另一份 Key，而且 live 里确实有一份原生登录：替换 displaced。
        let bob = json!({
            "auth_mode": "chatgpt",
            "tokens": { "access_token": "access-2", "account_id": "account-2" },
        });
        let WholeFile::Write(bytes) = takeover_after(
            &Some(Some(other_key.clone())),
            op::ENTER,
            Some("codex-official".into()),
            Some(&bob),
            Some(&previous),
            Some(b"old"),
        )
        .expect("the record serializes")
        .expect("a new key rewrites the record")
        .then
        else {
            panic!("the record is written");
        };
        let rewritten: Value = serde_json::from_slice(&bytes).expect("the record parses");
        assert_eq!(
            rewritten["displaced"], "account:account-2",
            "a native login on disk replaces the displaced identity"
        );
    }

    /// review #10342 第 1 条：分离（`DETACH`）写的是终态，目标卡自己声明的 Key 不能被记成
    /// 接管证明——否则下一次切回这张卡时 `official()` 会先用暂存里的登录顶掉它，并消费掉
    /// 那条暂存。
    #[test]
    fn detaching_onto_the_cards_own_key_is_not_a_takeover() {
        let key_only = json!({ "OPENAI_API_KEY": "wbk-card-key" });
        let alice = json!({
            "auth_mode": "chatgpt",
            "tokens": { "access_token": "access-1", "account_id": "account-1" },
        });

        let written = takeover_after(
            &Some(Some(key_only.clone())),
            op::DETACH,
            Some("codex-official".into()),
            Some(&alice),
            None,
            None,
        )
        .expect("the record serializes")
        .expect("detach writes a record");

        let WholeFile::Write(bytes) = written.then else {
            panic!("the record is written");
        };
        let record: Value = serde_json::from_slice(&bytes).expect("the record parses");
        assert_eq!(
            record["intent"], "official_api_key",
            "detaching onto a card's own key is the end state, not a takeover"
        );
        assert_eq!(
            record["displaced"], "account:account-1",
            "the displaced login is still recorded for diagnostics"
        );
    }

    /// review #10342 复查的**另一半**：进入路由 / 接上代理写纯 Key 时，即使这份 Key 就是卡
    /// 自己声明的凭据，也仍然记 `takeover`——进路由那一刻被换下去的很可能是一份原生 ChatGPT
    /// 登录，它躺在登录暂存里等退出时还原，而 `codex_login::official` 只在
    /// `intent == Takeover` 时才 `take_displaced`。误报留给读侧 `declared_by_card` 兜住，
    /// 写侧不收窄。
    #[test]
    fn enter_writing_a_card_key_still_records_a_takeover() {
        let card_key = json!({ "OPENAI_API_KEY": "wbk-card-key" });
        let alice = json!({
            "auth_mode": "chatgpt",
            "tokens": { "access_token": "access-1", "account_id": "account-1" },
        });

        // 进路由和接上代理是同一件事，两条都钉住。
        for op_name in [op::ENTER, op::ATTACH] {
            let written = takeover_after(
                &Some(Some(card_key.clone())),
                op_name,
                Some("codex-official".into()),
                Some(&alice),
                None,
                None,
            )
            .expect("the record serializes")
            .expect("writing a key-only file leaves a record");
            let WholeFile::Write(bytes) = written.then else {
                panic!("{op_name} leaves a record");
            };
            let record: Value = serde_json::from_slice(&bytes).expect("the record parses");
            assert_eq!(
                record["intent"], "takeover",
                "{op_name} is a temporary takeover: the displaced login must stay restorable"
            );
            assert_eq!(
                record["displaced"], "account:account-1",
                "{op_name} names the login the written key displaced"
            );
        }
    }

    #[test]
    fn issue_8390_same_key_records_a_fresh_login() {
        let key = json!({"OPENAI_API_KEY": "wbk-card-key"});
        let previous = TakeoverRecord {
            version: TakeoverRecord::VERSION,
            key_sha256: digest(Some(b"wbk-card-key")).expect("digest"),
            intent: super::TakeoverIntent::Takeover,
            provider_id: Some("official".into()),
            displaced: Some("account:old".into()),
        };
        let fresh =
            json!({"auth_mode":"chatgpt","tokens":{"access_token":"new","account_id":"new"}});
        let patch = takeover_after(
            &Some(Some(key)),
            op::ATTACH,
            previous.provider_id.clone(),
            Some(&fresh),
            Some(&previous),
            Some(b"old"),
        )
        .expect("plan")
        .expect("replace the old identity");
        let WholeFile::Write(bytes) = patch.then else {
            panic!("expected updated proof")
        };
        let record: TakeoverRecord = serde_json::from_slice(&bytes).expect("record");
        assert_eq!(record.displaced.as_deref(), Some("account:new"));
        assert_eq!(record.intent, super::TakeoverIntent::Takeover);
    }

    /// review #8390 第 4 条：同一份 Key 在不同操作之间复用时，归属证明的**意图**必须跟着
    /// 这次操作走，否则退出时会按过期的意图做决定。
    #[test]
    fn a_plain_switch_demotes_a_takeover_proof_so_the_card_key_survives() {
        let key_only = json!({ "OPENAI_API_KEY": "wbk-placeholder" });
        let takeover = TakeoverRecord {
            version: TakeoverRecord::VERSION,
            key_sha256: digest(Some(b"wbk-placeholder")).expect("the key has a digest"),
            intent: super::TakeoverIntent::Takeover,
            provider_id: Some("codex-official".into()),
            displaced: Some("account:account-1".into()),
        };

        // 之后普通切到这张卡（同一份 Key）：意图要降级，退出时保留卡里的 Key，不能把
        // OAuth 还回去顶掉用户配置的凭据。
        let demoted = takeover_after(
            &Some(Some(key_only.clone())),
            op::SWITCH,
            Some("codex-official".into()),
            Some(&key_only),
            Some(&takeover),
            Some(b"old"),
        )
        .expect("the record serializes")
        .expect("the intent changes, so the record is rewritten");
        let WholeFile::Write(bytes) = demoted.then else {
            panic!("the record is written");
        };
        let demoted: Value = serde_json::from_slice(&bytes).expect("the record parses");
        assert_eq!(
            demoted["intent"], "official_api_key",
            "a plain switch demotes the takeover intent"
        );
        assert_eq!(
            demoted["displaced"], "account:account-1",
            "demoting keeps the login that was displaced"
        );

        // 反过来：卡里本来就声明这个 Key，进出路由不改变意图，也不重写证明。
        let official: TakeoverRecord = serde_json::from_value(demoted).expect("parse");
        assert!(
            takeover_after(
                &Some(Some(key_only.clone())),
                op::ENTER,
                Some("codex-official".into()),
                Some(&key_only),
                Some(&official),
                Some(b"old"),
            )
            .expect("no error")
            .is_none(),
            "routing does not turn a card's own key into a takeover"
        );
    }

    #[test]
    fn official_subagent_choices_only_offer_published_usable_native_models() {
        let provider = Provider::with_id("official".into(), "OpenAI".into(), json!({}), None);
        let catalog = json!({"models": [
            {"slug": "gpt-official", "visibility": "list", "display_name": "GPT", "supported_reasoning_levels": [{"effort": "high"}], "default_reasoning_level": "high"},
            {"slug": "hidden", "visibility": "hide"},
            {"slug": "disabled", "visibility": "list", "multi_agent_version": "disabled"},
            {"slug": "ccs-other/gpt", "visibility": "list"},
            {"slug": "ccs-malformed", "visibility": "list"},
            {"visibility": "list"}
        ]});
        let choices = official_subagent_choices(&catalog, &provider);
        assert_eq!(choices.len(), 1);
        assert_eq!(choices[0].id, "gpt-official");
        assert_eq!(choices[0].provider_id, "official");
        assert_eq!(choices[0].display_name, "GPT（OpenAI）");
        assert_eq!(choices[0].efforts, vec!["high"]);
        assert_eq!(choices[0].default_effort.as_deref(), Some("high"));
        assert!(official_subagent_choices(&json!({}), &provider).is_empty());
    }

    /// 子代理设置按合并目录校验：不在目录里、或者父 agent 用新版工具时会拒收的
    /// （`multi_agent_version = "disabled"`）都不写；强度不在档位里只写模型。
    #[test]
    fn stack_subagent_is_written_only_when_the_catalog_accepts_it() {
        let catalog = json!({ "models": [
            { "slug": "ccs-ds/v4", "supported_reasoning_levels": [
                { "effort": "low" }, { "effort": "high" }
            ]},
            { "slug": "ccs-ds/off", "multi_agent_version": "disabled" },
        ]});
        let written = |model: Option<&str>, effort: Option<&str>| -> Vec<(String, String)> {
            stack_subagent_nested(&catalog, model, effort)
                .into_iter()
                .map(|(path, value)| (path.join("."), value.as_str().unwrap().to_string()))
                .collect()
        };
        let model = (
            "agents.default_subagent_model".to_string(),
            "ccs-ds/v4".to_string(),
        );
        let effort = (
            "agents.default_subagent_reasoning_effort".to_string(),
            "high".to_string(),
        );

        assert_eq!(
            written(Some("ccs-ds/v4"), Some("high")),
            vec![model.clone(), effort]
        );
        assert_eq!(
            written(Some("ccs-ds/v4"), Some("xhigh")),
            vec![model.clone()]
        );
        assert_eq!(written(Some("ccs-ds/v4"), None), vec![model]);
        assert!(written(Some("ccs-gone/v4"), Some("high")).is_empty());
        assert!(written(Some("ccs-ds/off"), None).is_empty());
        assert!(written(None, Some("high")).is_empty());
    }

    #[test]
    fn the_proxy_base_url_matches_the_listen_address() {
        assert!(is_proxy_base_url(
            "http://127.0.0.1:15721/v1",
            "127.0.0.1",
            15721
        ));
        assert!(is_proxy_base_url(
            "http://127.0.0.1:15721/v1",
            "0.0.0.0",
            15721
        ));
        assert!(!is_proxy_base_url(
            "http://127.0.0.1:10531/v1",
            "127.0.0.1",
            15721
        ));
        assert!(is_proxy_base_url("http://[::1]:15721/v1", "::", 15721));
        // 端口 0：系统分配的端口，只核对主机和路径。
        assert!(is_proxy_base_url(
            "http://127.0.0.1:54321/v1",
            "127.0.0.1",
            0
        ));
        assert!(!is_proxy_base_url("http://127.0.0.1:/v1", "127.0.0.1", 0));
        assert!(!is_proxy_base_url(
            "http://127.0.0.1:54321/v2",
            "127.0.0.1",
            0
        ));
        assert!(!is_proxy_base_url(
            "http://10.0.0.1:54321/v1",
            "127.0.0.1",
            0
        ));
    }
}
