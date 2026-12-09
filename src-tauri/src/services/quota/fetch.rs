//! 按服务取数：每种来源键、每家账号服务怎么查，以及取数前后跟具体服务有关的那些事
//! （慢查询排队、Antigravity 客户端登录键归谁、WorkBuddy 的「是不是当前登录」）。
//!
//! 什么时候查、结果怎么落仓库不在这里：那是刷新入口（`super::refresh`）的事，本文件不写仓库。

use tauri::Manager;

use super::copilot::CopilotQuota;
use super::failure::{classify, QuotaFailureKind, QuotaFetchError};
use super::interval::FAILURE_MAX_AGE;
use super::key::{QuotaAccountService, QuotaSourceKey};
use super::refresh::{is_agy, last_known, QuotaRequest};
use super::store::{QuotaRaw, QuotaStore};
use crate::app_config::AppType;
use crate::proxy::providers::copilot_auth::CopilotAuthError;
use crate::services::agy_account::CurrentLogin;
use crate::services::claude_account::AccountPlan;

/// 取数处给出的一次结果。
pub(crate) struct Fetched {
    pub raw: QuotaRaw,
    /// 同一份结果还属于这些键（agy 当前登录的号：客户端登录的键和它的账号键是同一份）
    pub also: Vec<QuotaSourceKey>,
    /// Claude 账号凭据里记的套餐，随结果带回给命令
    pub claude_plan: Option<AccountPlan>,
    /// Antigravity：这份结果是替 agy 登着的哪个号实时查的（不知道是哪个号时为 `None`）
    pub agy_live_account: Option<String>,
}

impl<T: Into<QuotaRaw>> From<T> for Fetched {
    fn from(raw: T) -> Self {
        Self {
            raw: raw.into(),
            also: Vec::new(),
            claude_plan: None,
            agy_live_account: None,
        }
    }
}

/// Antigravity 起 agy 进程的查询一次只跑一个（一次七八秒）。
static AGY_LIVE_GATE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
/// WorkBuddy 的本地通道一次只开一条会话。
static WORKBUDDY_GATE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// 客户端登录的键下那份 Antigravity 额度是替哪个号查的（不知道是哪个号时为 `None`）。
/// agy 的登录会在别处被换掉（切号、终端里 `/login`），键还是那个键，额度已经是别人的了。
static AGY_CLIENT_LOGIN_OWNER: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

/// agy 现在登着哪个号。一次刷新只读一次钥匙串（[`AgyLogin::read`]），清上一个号的额度、
/// 排队、取数都用这一次读到的。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum AgyLogin {
    /// 这次查的不是 Antigravity，或者没有账号管理器：没读
    NotRead,
    /// 钥匙串读不出来：不知道登着谁
    Unreadable,
    /// 读到了：登着的号（没登录、登着的号没收录时为 `None`；不能切号的平台恒为 `None`），
    /// 连同这份登录的记号——没收录的登录也靠它认得出「换了」
    Current(CurrentLogin),
}

impl AgyLogin {
    /// 查 Antigravity 的键读一次 agy 现在的登录，别的键不读。
    pub(super) async fn read(app: &tauri::AppHandle, key: &QuotaSourceKey) -> Self {
        if !is_agy(key) {
            return Self::NotRead;
        }
        let Some(accounts) = app.try_state::<crate::commands::AgyAccountState>() else {
            return Self::NotRead;
        };
        match accounts.0.try_current_login().await {
            Ok(current) => Self::Current(current),
            Err(error) => {
                log::warn!("[AgyAccount] 读取 agy 当前登录失败: {error}");
                Self::Unreadable
            }
        }
    }

    /// 登着的号；没读、读不出来时为 `None`。
    fn account(&self) -> Option<&str> {
        match self {
            Self::Current(current) => current.account_id.as_deref(),
            Self::NotRead | Self::Unreadable => None,
        }
    }
}

/// 客户端登录的键被清掉了（切号、换卡）：归属跟着清，下一次写那个键时重新记。
pub(super) fn forget_agy_client_login_owner() {
    if let Ok(mut owner) = AGY_CLIENT_LOGIN_OWNER.lock() {
        *owner = None;
    }
    AGY_LIVE_FAILURES.clear();
}

/// 这次刷新写了客户端登录的键：记下那份额度是替哪个号查的。没写到那个键（按账号查、
/// 没查到）时不动——那个键下还是上一份结果，归属也还是上一个号。
pub(super) fn note_agy_client_login_owner(
    written: &[QuotaSourceKey],
    live_account: &Option<String>,
) {
    let client_login = QuotaSourceKey::client_login(AppType::Agy);
    if !written.contains(&client_login) {
        return;
    }
    if let Ok(mut owner) = AGY_CLIENT_LOGIN_OWNER.lock() {
        owner.clone_from(live_account);
    }
}

/// agy 换了登录之后，客户端登录的键下那份额度是上一个号的：清掉，不拿来复用也不再显示。
///
/// 只清确实是额度数据的条目。失败占位不清：它不是谁的额度，清了反而丢掉「刚查过、没查到」
/// 的记录，agy 一直超时的时候每次悬停都会再起一次 agy。登录读不出来时也不清：不知道换没换。
pub(super) fn drop_agy_quota_of_previous_login(
    store: &QuotaStore,
    key: &QuotaSourceKey,
    login: &AgyLogin,
) {
    // 不能切号的平台不知道登着谁，也就谈不上换了号
    if crate::services::agy_account::keychain::supported() {
        drop_quota_of_previous_login(store, key, login);
    }
}

fn drop_quota_of_previous_login(store: &QuotaStore, key: &QuotaSourceKey, login: &AgyLogin) {
    let client_login = matches!(key, QuotaSourceKey::ClientLogin { app } if *app == AppType::Agy);
    let AgyLogin::Current(current) = login else {
        return;
    };
    if !client_login {
        return;
    }
    // 「查不了、给的是上次查到的」那种带着失败类别，本来就不复用，每次都会重读
    let holds_quota = store
        .with_entry(key, |entry| classify(entry.raw()).is_none())
        .unwrap_or(false);
    if !holds_quota {
        return;
    }
    let owner = AGY_CLIENT_LOGIN_OWNER
        .lock()
        .map(|owner| owner.clone())
        .unwrap_or_default();
    if owner != current.account_id {
        store.invalidate(key);
    }
}

/// agy 实时查询（起 agy 问 `/usage`）最近一次没查到的结果，连同当时 agy 登着谁。
///
/// 一份登录只有这一个位置，不按键分：客户端登录的键和当前登录那个号的账号键问的是同一次
/// `/usage`，其中一个刚超时，另一个（包括排在同一把锁后面的）在失败复用窗口里直接拿这次
/// 的结果，不再起一次 agy（上游 #10232 的 `LAST_LIVE_QUERY`）。
///
/// 仓库里 Antigravity 键下记着的失败能不能复用也看它：只有它是替 agy 现在这份登录记的、
/// 且还在窗口里才复用。登录一变（登录完成、收录、切号、登出）就对不上，下一次照常去查，
/// 不把上一份登录的「请先登录」「超时」再给出去。
pub(super) struct AgyLiveFailures(std::sync::Mutex<Option<AgyLiveFailure>>);

struct AgyLiveFailure {
    login: AgyLogin,
    at: i64,
    outcome: Result<QuotaRaw, QuotaFetchError>,
}

pub(super) static AGY_LIVE_FAILURES: AgyLiveFailures = AgyLiveFailures::new();

impl AgyLiveFailures {
    pub(super) const fn new() -> Self {
        Self(std::sync::Mutex::new(None))
    }

    /// 替 `login` 这份登录记下、还在失败复用窗口里的那次结果。窗口是 `max_age` 和
    /// [`FAILURE_MAX_AGE`] 里短的那个：手动刷新（`max_age` 为零）从不复用。
    fn held(
        &self,
        login: &AgyLogin,
        max_age: std::time::Duration,
        now: i64,
    ) -> Option<Result<QuotaRaw, QuotaFetchError>> {
        if *login == AgyLogin::NotRead {
            return None;
        }
        let slot = self.0.lock().ok()?;
        let failure = slot.as_ref()?;
        let age = now.saturating_sub(failure.at);
        let window = max_age.min(FAILURE_MAX_AGE).as_millis();
        (failure.login == *login && age >= 0 && (age as u128) < window)
            .then(|| failure.outcome.clone())
    }

    /// 实时查询的结果出来了：没查到就记下，查到了就清掉；「这个号现在查不了」（查询期间
    /// 换了号）不是这份登录的结果，不动。
    fn record(&self, login: &AgyLogin, outcome: &Result<Fetched, QuotaFetchError>, now: i64) {
        let failed = match outcome {
            Err(error) => Some(Err(error.clone())),
            Ok(fetched) => match classify(&fetched.raw) {
                None => None,
                Some(QuotaFailureKind::Unavailable) => return,
                Some(_) => Some(Ok(fetched.raw.clone())),
            },
        };
        if let Ok(mut slot) = self.0.lock() {
            *slot = failed
                .filter(|_| *login != AgyLogin::NotRead)
                .map(|outcome| AgyLiveFailure {
                    login: login.clone(),
                    at: now,
                    outcome,
                });
        }
    }

    fn clear(&self) {
        if let Ok(mut slot) = self.0.lock() {
            *slot = None;
        }
    }
}

fn now_millis() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

/// 这次请求按 agy 现在的登录来看：仓库里这个键下记着的失败，只有是替这份登录记的、还在
/// 窗口里才复用（见 [`AgyLiveFailures`]）。不是 Antigravity 的请求原样返回。
pub(super) fn scoped_to_agy_login(
    request: &QuotaRequest,
    failures: &AgyLiveFailures,
    login: &AgyLogin,
    max_age: std::time::Duration,
) -> QuotaRequest {
    if *login == AgyLogin::NotRead {
        return request.clone();
    }
    let reusable = failures.held(login, max_age, now_millis()).is_some();
    request.clone().cached_failures_stale(!reusable)
}

/// 起 agy 的那一次取数：这份登录刚有一次没查到、还在窗口里，就给那次的结果，不起 agy；
/// 否则真的去查，并把结果记进 `failures`。
pub(super) async fn fetch_agy_live<F, Fut>(
    failures: &AgyLiveFailures,
    login: &AgyLogin,
    max_age: std::time::Duration,
    fetch: F,
) -> Result<Fetched, QuotaFetchError>
where
    F: FnOnce() -> Fut,
    Fut: std::future::Future<Output = Result<Fetched, QuotaFetchError>>,
{
    if let Some(outcome) = failures.held(login, max_age, now_millis()) {
        return outcome.map(|raw| Fetched {
            agy_live_account: login.account().map(str::to_string),
            ..Fetched::from(raw)
        });
    }
    let outcome = fetch().await;
    failures.record(login, &outcome, now_millis());
    outcome
}

/// 这个键的查询要不要排队。只有慢查询串行（Claude 账号的锁在它自己的取数函数里），
/// 其余靠界面的查询库去重。
pub(super) async fn serial_gate(
    app: &tauri::AppHandle,
    key: &QuotaSourceKey,
    agy_login: &AgyLogin,
) -> Option<&'static tokio::sync::Mutex<()>> {
    match key {
        QuotaSourceKey::Account {
            service: QuotaAccountService::Workbuddy,
            ..
        } => Some(&WORKBUDDY_GATE),
        _ if is_agy(key) => {
            let account_id = match key {
                QuotaSourceKey::Account { account_id, .. } => Some(account_id.as_str()),
                _ => None,
            };
            // 只给快照的号（不是 agy 当前登录、或网关在用）不起 agy，不用排队
            app.try_state::<crate::commands::AgyAccountState>()?;
            crate::commands::agy_queries_live(account_id, agy_login.account())
                .await
                .then_some(&AGY_LIVE_GATE)
        }
        _ => None,
    }
}

pub(super) fn missing_state(name: &str) -> String {
    format!("{name} state is unavailable")
}

/// 应用状态没注册：程序内部的问题，重试也一样。
fn no_state(name: &str) -> QuotaFetchError {
    QuotaFetchError::config(missing_state(name))
}

/// 按来源键分派到对应的取数函数。每种键、每家账号服务都要在这里有一条。
pub(super) async fn fetch(
    app: &tauri::AppHandle,
    request: &QuotaRequest,
    agy_login: &AgyLogin,
) -> Result<Fetched, QuotaFetchError> {
    use crate::commands;

    match &request.key {
        QuotaSourceKey::ClientLogin { app: app_type } => match app_type {
            AppType::Agy => fetch_agy(app, None, agy_login).await,
            AppType::GrokBuild => {
                let xai = app.try_state::<commands::XaiOAuthState>();
                commands::query_grokbuild_quota_with_managed_fallback(
                    xai.as_deref(),
                    request.with_plan,
                )
                .await
                .map(Fetched::from)
            }
            _ => crate::services::subscription::get_subscription_quota(app_type.as_str())
                .await
                .map(Fetched::from),
        },
        QuotaSourceKey::Account {
            service,
            account_id,
        } => match service {
            QuotaAccountService::Codex => {
                let state = app
                    .try_state::<commands::CodexOAuthState>()
                    .ok_or_else(|| no_state("Codex OAuth"))?;
                commands::query_codex_oauth_quota_for(&state.0, account_id)
                    .await
                    .map(Fetched::from)
            }
            QuotaAccountService::Claude => {
                let found = crate::services::subscription::get_claude_account_quota(
                    crate::config::get_app_config_dir(),
                    account_id.clone(),
                )
                .await?;
                Ok(Fetched {
                    claude_plan: found.plan,
                    ..Fetched::from(found.quota)
                })
            }
            QuotaAccountService::Xai => {
                let state = app
                    .try_state::<commands::XaiOAuthState>()
                    .ok_or_else(|| no_state("xAI OAuth"))?;
                commands::query_xai_oauth_quota_for(
                    &state,
                    Some(account_id.clone()),
                    request.with_plan,
                )
                .await
                .map(Fetched::from)
            }
            QuotaAccountService::Agy => fetch_agy(app, Some(account_id), agy_login).await,
            QuotaAccountService::Copilot => {
                let state = app
                    .try_state::<commands::CopilotAuthState>()
                    .ok_or_else(|| no_state("Copilot"))?;
                fetch_copilot(&state, account_id).await.map(Fetched::from)
            }
            QuotaAccountService::Kimi => {
                let state = app
                    .try_state::<crate::services::kimi_oauth::KimiOAuthManager>()
                    .ok_or_else(|| no_state("Kimi OAuth"))?;
                state.quota(account_id).await.map(Fetched::from)
            }
            QuotaAccountService::Codebuddy => {
                let state = app
                    .try_state::<commands::CodebuddyAccountState>()
                    .ok_or_else(|| no_state("CodeBuddy"))?;
                state
                    .0
                    .quota(account_id, request.lang.as_deref().unwrap_or("zh"))
                    .await
                    .map(Fetched::from)
            }
            QuotaAccountService::Workbuddy => {
                let state = app
                    .try_state::<commands::WorkBuddyAccountState>()
                    .ok_or_else(|| no_state("WorkBuddy"))?;
                workbuddy_quota_with(
                    std::sync::Arc::clone(&state.0),
                    account_id,
                    last_known(app, &request.key),
                )
                .await
                .map(Fetched::from)
            }
        },
        QuotaSourceKey::Provider {
            app: app_type,
            provider_id,
        } => commands::query_usage_by_script(app, app_type, provider_id, request.source())
            .await
            .map(Fetched::from),
    }
}

/// WorkBuddy 账号的额度。查不到新的时给的「上次结果」是 `last_known`：仓库里这个键下
/// 最后一次查到的那份。
pub(crate) async fn workbuddy_quota_with(
    manager: std::sync::Arc<crate::services::workbuddy_account::WorkBuddyAccountManager>,
    account_id: &str,
    last_known: Option<QuotaRaw>,
) -> Result<crate::services::workbuddy_account::WorkBuddyQuota, QuotaFetchError> {
    let last = last_known
        .and_then(QuotaRaw::into_workbuddy)
        .and_then(|quota| quota.snapshot);
    crate::services::workbuddy_account::account_quota(manager, account_id.to_string(), last).await
}

/// 查一个 GitHub 账号的 Copilot 用量。只有按账号键刷新时走这里：卡片、授权中心、托盘替哪张
/// 卡查都是同一个键、同一次取数，结果按账号存（`tests::copilot_quota_is_stored_only_under_
/// copilot_account_keys` 守着，别处不调它）。
async fn fetch_copilot(
    state: &crate::commands::CopilotAuthState,
    account_id: &str,
) -> Result<CopilotQuota, QuotaFetchError> {
    let auth_manager = state.0.read().await;
    match auth_manager.fetch_usage_for_account(account_id).await {
        Ok(usage) => Ok(CopilotQuota::fetched(usage)),
        Err(error) => Err(QuotaFetchError::new(
            copilot_usage_failure(&error),
            error.to_string(),
        )),
    }
}

/// Copilot 额度没查到时归哪一类：连不上是瞬时；没有这个账号是没登录；GitHub 拒了令牌是
/// 登录过期；其余按上游状态码或配置错误算。
fn copilot_usage_failure(error: &CopilotAuthError) -> QuotaFailureKind {
    match error {
        CopilotAuthError::NetworkError(_) => QuotaFailureKind::Transient,
        CopilotAuthError::UsageRequestFailed { status, .. } => {
            QuotaFailureKind::from_http_status(*status)
        }
        CopilotAuthError::AccountNotFound(_)
        | CopilotAuthError::DeviceFlowNotStarted
        | CopilotAuthError::AuthorizationPending => QuotaFailureKind::NoCredentials,
        CopilotAuthError::GitHubTokenInvalid
        | CopilotAuthError::ModelsUnauthorized
        | CopilotAuthError::AccessDenied
        | CopilotAuthError::ExpiredToken => QuotaFailureKind::LoginExpired,
        CopilotAuthError::CopilotTokenFetchFailed(_)
        | CopilotAuthError::ParseError(_)
        | CopilotAuthError::IoError(_)
        | CopilotAuthError::NoCopilotSubscription
        | CopilotAuthError::InvalidDomain(_) => QuotaFailureKind::ConfigError,
    }
}

/// Antigravity 的额度只来自 `agy -p /usage`。agy 现在登着的号实时查到的那份，客户端登录
/// 的键和它的账号键是同一份，两个键都写；不能切号的平台不按账号写。
async fn fetch_agy(
    app: &tauri::AppHandle,
    account_id: Option<&str>,
    login: &AgyLogin,
) -> Result<Fetched, QuotaFetchError> {
    let Some(accounts) = app.try_state::<crate::commands::AgyAccountState>() else {
        return crate::services::subscription_agy::get_agy_subscription_quota()
            .await
            .map(Fetched::from);
    };
    let fetched =
        crate::commands::fetch_agy_quota(&accounts.0, account_id, login.account()).await?;
    let quota = match fetched.quota {
        crate::commands::AgyQuota::Live(quota) => quota,
        // 这个号现在查不了：给它最后一次查到的，从仓库拿
        crate::commands::AgyQuota::LastKnown { account_id } => {
            let last = match account_id {
                Some(id) => {
                    let key = QuotaSourceKey::account(QuotaAccountService::Agy, &id);
                    last_known(app, &key).and_then(QuotaRaw::into_subscription)
                }
                None => None,
            };
            crate::commands::AgyQuota::last_known(last)
        }
    };
    let also = match (account_id, &fetched.live_account) {
        (None, Some(current)) => vec![QuotaSourceKey::account(QuotaAccountService::Agy, current)],
        (Some(_), Some(_)) => vec![QuotaSourceKey::client_login(AppType::Agy)],
        (_, None) => Vec::new(),
    };
    Ok(Fetched {
        also,
        agy_live_account: fetched.live_account,
        ..Fetched::from(quota)
    })
}

/// 不能切号的平台查到的是 agy 自己的 `/usage`，不是哪个账号的：按客户端登录的键存。
pub(super) fn normalized(mut request: QuotaRequest) -> QuotaRequest {
    request.key = normalized_key(request.key);
    request
}

/// 同 [`normalized`]，只换键。
pub(super) fn normalized_key(key: QuotaSourceKey) -> QuotaSourceKey {
    let agy_account = matches!(
        key,
        QuotaSourceKey::Account {
            service: QuotaAccountService::Agy,
            ..
        }
    );
    if agy_account && !crate::services::agy_account::keychain::supported() {
        QuotaSourceKey::client_login(AppType::Agy)
    } else {
        key
    }
}

/// 没取数、给的是仓库里那份 WorkBuddy 快照时，它带着的「是不是当前登录」是查的时候盖
/// 的：之后换了号，它就不是当前登录了。这里只读本地登录状态（不连 WorkBuddy），说这份
/// 还标着当前登录的快照是不是已经过时——是的话由刷新入口改掉结果和仓库里的那份。
pub(super) async fn reused_workbuddy_is_no_longer_current(
    app: &tauri::AppHandle,
    key: &QuotaSourceKey,
    raw: &QuotaRaw,
) -> bool {
    let QuotaSourceKey::Account {
        service: QuotaAccountService::Workbuddy,
        account_id,
    } = key
    else {
        return false;
    };
    if !matches!(raw, QuotaRaw::Workbuddy(quota) if quota.current) {
        return false;
    }
    let Some(state) = app.try_state::<crate::commands::WorkBuddyAccountState>() else {
        return false;
    };
    !crate::services::workbuddy_account::is_current_account(
        std::sync::Arc::clone(&state.0),
        account_id.clone(),
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::quota::failure::QuotaFailureKind;
    use crate::services::quota::refresh::{refresh_with, QuotaTrigger};
    use crate::services::subscription::{CredentialStatus, SubscriptionQuota};
    use std::time::Duration;

    fn good(plan: &str) -> SubscriptionQuota {
        let mut quota = SubscriptionQuota::not_found("codex");
        quota.credential_status = CredentialStatus::Valid;
        quota.success = true;
        quota.plan_name = Some(plan.to_string());
        quota
    }

    fn failed(kind: QuotaFailureKind) -> SubscriptionQuota {
        let mut quota =
            SubscriptionQuota::error("codex", CredentialStatus::Valid, "boom".to_string());
        quota.failure_kind = Some(kind);
        quota
    }

    fn plan_of(raw: &QuotaRaw) -> Option<&str> {
        raw.as_subscription()?.plan_name.as_deref()
    }

    /// 客户端登录键的归属是进程里的一个全局：碰它的用例一个一个跑。
    static OWNER_TESTS: std::sync::Mutex<()> = std::sync::Mutex::new(());

    fn owner_tests() -> std::sync::MutexGuard<'static, ()> {
        OWNER_TESTS.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn set_owner(account: Option<&str>) {
        *AGY_CLIENT_LOGIN_OWNER.lock().unwrap() = account.map(str::to_string);
    }

    fn owner() -> Option<String> {
        AGY_CLIENT_LOGIN_OWNER.lock().unwrap().clone()
    }

    /// agy 登着一个已收录的号（`None`：没登录）。
    fn logged_in(account: Option<&str>) -> AgyLogin {
        AgyLogin::Current(CurrentLogin {
            account_id: account.map(str::to_string),
            mark: account.map(|account| account.len() as u64 + 1),
        })
    }

    /// agy 登着一个没收录的号：账号是 `None`，只有记号认得出它。
    fn uncollected_login(mark: u64) -> AgyLogin {
        AgyLogin::Current(CurrentLogin {
            account_id: None,
            mark: Some(mark),
        })
    }

    /// 和刷新入口对 Antigravity 键做的一样：先按现在的登录看失败能不能复用，再排队、取数。
    /// `calls` 数的是真的起了几次 agy。
    #[allow(clippy::too_many_arguments)]
    async fn agy_refresh(
        store: &QuotaStore,
        failures: &AgyLiveFailures,
        gate: &tokio::sync::Mutex<()>,
        login: &AgyLogin,
        key: &QuotaSourceKey,
        trigger: QuotaTrigger,
        calls: &std::sync::atomic::AtomicUsize,
        result: Result<SubscriptionQuota, QuotaFetchError>,
    ) -> Result<crate::services::quota::refresh::Refreshed, QuotaFetchError> {
        // 同刷新入口：手动一律重查，自动的按这个来源的间隔（这里是默认的 5 分钟）
        let max_age = match trigger {
            QuotaTrigger::Manual => Duration::ZERO,
            QuotaTrigger::Auto => Duration::from_secs(300),
        };
        let request =
            scoped_to_agy_login(&QuotaRequest::new(key.clone()), failures, login, max_age);
        refresh_with(store, false, &request, max_age, trigger, Some(gate), || {
            fetch_agy_live(failures, login, max_age, || async {
                calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                tokio::task::yield_now().await;
                result.map(Fetched::from)
            })
        })
        .await
    }

    fn sign_in_first() -> SubscriptionQuota {
        SubscriptionQuota::error(
            "agy",
            CredentialStatus::Expired,
            "Sign in with Antigravity before checking quota.".to_string(),
        )
    }

    /// 没绑号的 Antigravity 官方卡、钥匙串是空的：自动查询记下「请先登录」。20 秒内登录
    /// 完成（收录了、或登了个没收录的号）再问，不能把那次失败再给出去——它是替上一份登录
    /// （没登录）记的。登录没变时照常复用，不反复起 agy。
    #[tokio::test]
    async fn a_failure_recorded_before_signing_in_is_not_served_after_the_login_changed() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let client_login = QuotaSourceKey::client_login(AppType::Agy);
        for signed_in in [logged_in(Some("bob")), uncollected_login(7)] {
            let store = QuotaStore::new();
            let failures = AgyLiveFailures::new();
            let gate = tokio::sync::Mutex::new(());
            let calls = AtomicUsize::new(0);
            let signed_out = logged_in(None);
            let ask = |login, result| {
                let (store, failures, gate, calls) = (&store, &failures, &gate, &calls);
                let key = &client_login;
                async move {
                    agy_refresh(
                        store,
                        failures,
                        gate,
                        login,
                        key,
                        QuotaTrigger::Auto,
                        calls,
                        result,
                    )
                    .await
                    .unwrap()
                }
            };

            let first = ask(&signed_out, Ok(sign_in_first())).await;
            assert_eq!(
                classify(&first.raw),
                Some(QuotaFailureKind::LoginExpired),
                "{signed_in:?}"
            );
            // 还没登录：20 秒内再问，复用，不起 agy
            let again = ask(&signed_out, Ok(good("pro"))).await;
            assert!(!again.fetched && !again.raw.success(), "{signed_in:?}");
            assert_eq!(calls.load(Ordering::SeqCst), 1, "{signed_in:?}");

            // 登录完成：立刻真的去查
            let after = ask(&signed_in, Ok(good("pro"))).await;
            assert!(after.fetched, "{signed_in:?}");
            assert_eq!(plan_of(&after.raw), Some("pro"), "{signed_in:?}");
            assert_eq!(calls.load(Ordering::SeqCst), 2, "{signed_in:?}");
        }
    }

    /// 换了号、登出同样让记着的失败失效；按账号键记下的失败也一样——那个号不再是当前登录
    /// 之后，不把它当时的失败再给出去。登录读不出来时不知道换没换，照常复用。
    #[tokio::test]
    async fn cached_agy_failures_are_reused_only_for_the_login_they_were_recorded_for() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let alice_key = QuotaSourceKey::account(QuotaAccountService::Agy, "alice");
        let store = QuotaStore::new();
        let failures = AgyLiveFailures::new();
        let gate = tokio::sync::Mutex::new(());
        let calls = AtomicUsize::new(0);
        let timeout = || {
            Err(QuotaFetchError::transient(
                "Antigravity quota query timed out",
            ))
        };
        let ask = |login, result| {
            let (store, failures, gate, calls, key) =
                (&store, &failures, &gate, &calls, &alice_key);
            async move {
                agy_refresh(
                    store,
                    failures,
                    gate,
                    login,
                    key,
                    QuotaTrigger::Auto,
                    calls,
                    result,
                )
                .await
            }
        };
        let alice = logged_in(Some("alice"));

        assert!(ask(&alice, timeout()).await.is_err());
        // 同一份登录：复用
        let reused = ask(&alice, Ok(good("pro"))).await.unwrap();
        assert!(!reused.fetched);
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        // 钥匙串这次读不出来：不知道换没换，不当成换了……
        let unreadable = ask(&AgyLogin::Unreadable, timeout()).await;
        assert_eq!(
            calls.load(Ordering::SeqCst),
            2,
            "记录是替 alice 记的，对不上"
        );
        assert!(unreadable.is_err());
        // ……之后一直读不出来时，照样只挡 20 秒，不每次都起 agy
        let still = ask(&AgyLogin::Unreadable, Ok(good("pro"))).await.unwrap();
        assert!(!still.fetched);
        assert_eq!(calls.load(Ordering::SeqCst), 2);

        // 又读得出来了：最近那次失败是替「读不出来」记的，alice 重新查
        let back = ask(&alice, Ok(good("pro"))).await.unwrap();
        assert!(back.fetched);
        assert_eq!(plan_of(&back.raw), Some("pro"));
        assert_eq!(calls.load(Ordering::SeqCst), 3);
    }

    /// 客户端登录的键和当前登录那个号的账号键问的是同一次 `/usage`：一个超时了，另一个
    /// （排在同一把锁后面的也算）在 20 秒内拿到同一个超时，agy 只起一次（上游 #10232）。
    /// 手动刷新不吃这份记录；换了登录也不吃。
    #[tokio::test]
    async fn keys_of_the_same_login_share_one_failed_live_query() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let client_login = QuotaSourceKey::client_login(AppType::Agy);
        let alice_key = QuotaSourceKey::account(QuotaAccountService::Agy, "alice");
        let store = QuotaStore::new();
        let failures = AgyLiveFailures::new();
        let gate = tokio::sync::Mutex::new(());
        let calls = AtomicUsize::new(0);
        let alice = logged_in(Some("alice"));
        let message = "Antigravity quota query timed out";
        let ask = |login, key, trigger, result| {
            let (store, failures, gate, calls) = (&store, &failures, &gate, &calls);
            async move { agy_refresh(store, failures, gate, login, key, trigger, calls, result).await }
        };
        let timeout = || Err(QuotaFetchError::transient(message));

        // 两个键同时来，agy 卡住直到超时：只起一次，两边都拿到这次超时
        let (first, second) = tokio::join!(
            ask(&alice, &client_login, QuotaTrigger::Auto, timeout()),
            ask(&alice, &alice_key, QuotaTrigger::Auto, Ok(good("pro"))),
        );
        assert_eq!(calls.load(Ordering::SeqCst), 1, "agy 只起一次");
        assert_eq!(first.unwrap_err().message, message);
        assert_eq!(second.unwrap_err().message, message);
        // 各自的键下都记了这次尝试，托盘读哪个键都知道刚查过、没查到
        for key in [&client_login, &alice_key] {
            assert_eq!(
                store.get(key).and_then(|entry| entry.failure()),
                Some(QuotaFailureKind::Transient),
                "{key:?}"
            );
        }

        // 之后 20 秒内再问哪个键都不起 agy
        for key in [&client_login, &alice_key] {
            let reused = ask(&alice, key, QuotaTrigger::Auto, Ok(good("pro"))).await;
            assert!(!reused.unwrap().fetched, "{key:?}");
        }
        assert_eq!(calls.load(Ordering::SeqCst), 1);

        // 确定性的失败同样共用：它说的是这份登录，两个键指的是同一份
        let store = QuotaStore::new();
        let failures = AgyLiveFailures::new();
        let ask = |login, key, trigger, result| {
            let (store, failures, gate, calls) = (&store, &failures, &gate, &calls);
            async move { agy_refresh(store, failures, gate, login, key, trigger, calls, result).await }
        };
        let before = calls.load(Ordering::SeqCst);
        ask(
            &alice,
            &client_login,
            QuotaTrigger::Auto,
            Ok(sign_in_first()),
        )
        .await
        .unwrap();
        let shared = ask(&alice, &alice_key, QuotaTrigger::Auto, Ok(good("pro")))
            .await
            .unwrap();
        assert_eq!(calls.load(Ordering::SeqCst), before + 1);
        assert_eq!(classify(&shared.raw), Some(QuotaFailureKind::LoginExpired));

        // 换了登录：bob 的账号键不吃 alice 那份登录的失败
        let bob_key = QuotaSourceKey::account(QuotaAccountService::Agy, "bob");
        let bob = logged_in(Some("bob"));
        let other = ask(&bob, &bob_key, QuotaTrigger::Auto, Ok(good("bob")))
            .await
            .unwrap();
        assert_eq!(plan_of(&other.raw), Some("bob"));
        assert_eq!(calls.load(Ordering::SeqCst), before + 2);

        // 手动刷新绕过这份记录（仍然排队）；查到了就清掉记录，另一个键下一次也真的去查
        ask(&bob, &client_login, QuotaTrigger::Auto, timeout())
            .await
            .unwrap_err();
        let recorded = calls.load(Ordering::SeqCst);
        let manual = ask(&bob, &bob_key, QuotaTrigger::Manual, Ok(good("fresh")))
            .await
            .unwrap();
        assert!(manual.fetched);
        assert_eq!(plan_of(&manual.raw), Some("fresh"));
        assert_eq!(calls.load(Ordering::SeqCst), recorded + 1);
        let after = ask(&bob, &client_login, QuotaTrigger::Auto, Ok(good("fresh")))
            .await
            .unwrap();
        assert!(
            after.fetched,
            "失败记录已清，客户端登录键下那次超时不再复用"
        );
    }

    /// 那份记录只在失败复用窗口（20 秒）里有效，窗口再长也一样；「这个号现在查不了」不算
    /// 这份登录的失败，不记。
    #[test]
    fn live_failure_record_expires_with_the_failure_window() {
        let failures = AgyLiveFailures::new();
        let alice = logged_in(Some("alice"));
        let five_minutes = Duration::from_secs(300);
        let timeout: Result<Fetched, QuotaFetchError> =
            Err(QuotaFetchError::transient("timed out"));
        failures.record(&alice, &timeout, 0);
        assert!(failures.held(&alice, five_minutes, 19_999).is_some());
        assert!(failures.held(&alice, five_minutes, 20_000).is_none());
        assert!(failures
            .held(&alice, Duration::from_secs(10), 10_000)
            .is_none());
        assert!(
            failures.held(&alice, Duration::ZERO, 0).is_none(),
            "手动刷新"
        );
        assert!(failures
            .held(&logged_in(Some("bob")), five_minutes, 0)
            .is_none());
        assert!(failures.held(&AgyLogin::NotRead, five_minutes, 0).is_none());

        // 查询期间换了号给的「查不了」：原来的记录不动
        failures.record(&alice, &Ok(Fetched::from(good("last").unavailable())), 5);
        assert!(failures.held(&alice, five_minutes, 6).is_some());
        // 查到了：清掉
        failures.record(&alice, &Ok(Fetched::from(good("pro"))), 7);
        assert!(failures.held(&alice, five_minutes, 8).is_none());
    }

    /// agy 换了登录：客户端登录键下那份上一个号的额度清掉；还是同一个号、查的是别的键、
    /// 登录读不出来时都不动。
    #[test]
    fn previous_logins_quota_is_dropped_once_agy_signs_in_as_someone_else() {
        let _serial = owner_tests();
        let client_login = QuotaSourceKey::client_login(AppType::Agy);
        let alice = QuotaSourceKey::account(QuotaAccountService::Agy, "alice");
        let seeded = || {
            let store = QuotaStore::new();
            store.seed(client_login.clone(), good("alice"));
            store.seed(alice.clone(), good("alice"));
            set_owner(Some("alice"));
            store
        };

        let store = seeded();
        drop_quota_of_previous_login(&store, &client_login, &logged_in(Some("alice")));
        assert!(store.contains(&client_login), "还是同一个号");

        drop_quota_of_previous_login(&store, &client_login, &logged_in(Some("bob")));
        assert!(!store.contains(&client_login), "换了号：上一个号的额度不留");
        assert!(store.contains(&alice), "账号键下那份还是 alice 自己的");

        let store = seeded();
        drop_quota_of_previous_login(&store, &client_login, &logged_in(None));
        assert!(!store.contains(&client_login), "登出了：同样不留");

        for unknown in [AgyLogin::Unreadable, AgyLogin::NotRead] {
            let store = seeded();
            drop_quota_of_previous_login(&store, &client_login, &unknown);
            assert!(
                store.contains(&client_login),
                "{unknown:?}：不知道换没换，不清"
            );
        }

        // 按账号查、别的应用的客户端登录：不归这里管
        let store = seeded();
        let claude = QuotaSourceKey::client_login(AppType::Claude);
        store.seed(claude.clone(), good("claude"));
        for key in [&alice, &claude] {
            drop_quota_of_previous_login(&store, key, &logged_in(Some("bob")));
            assert!(store.contains(key), "{key:?}");
        }
    }

    /// 条目里是失败占位（不是谁的额度）时不清：条目留着，托盘、诊断照常读到「刚查过、
    /// 没查到」；「给的是上次查到的」同样不清。留着不等于还拿来复用：复不复用看那次失败
    /// 是不是替 agy 现在这份登录记的（[`AgyLiveFailures`]，见
    /// `a_failure_recorded_before_signing_in_is_not_served_after_the_login_changed`）——
    /// 登录没变时 agy 一直超时仍然只挡 20 秒一次，登录变了下一次就重查。
    #[test]
    fn failure_placeholders_survive_a_login_change() {
        let _serial = owner_tests();
        let client_login = QuotaSourceKey::client_login(AppType::Agy);
        let bob = logged_in(Some("bob"));

        // 从没查到过，agy 超时：条目是瞬时失败的占位，归属还是空的
        let store = QuotaStore::new();
        set_owner(None);
        store.seed_error(client_login.clone(), "agy /usage timed out");
        let attempted = store.get(&client_login).unwrap().last_attempt_at();
        drop_quota_of_previous_login(&store, &client_login, &bob);
        let entry = store.get(&client_login).expect("失败占位留着");
        assert_eq!(entry.last_attempt_at(), attempted, "那次尝试的时间也留着");

        // 确定性失败的占位、带着「查不了」的上次结果
        for raw in [
            failed(QuotaFailureKind::ConfigError),
            good("alice").unavailable(),
        ] {
            let store = QuotaStore::new();
            set_owner(Some("alice"));
            store.seed(client_login.clone(), raw);
            drop_quota_of_previous_login(&store, &client_login, &bob);
            assert!(store.contains(&client_login));
        }

        // 成功数据后面跟了一次瞬时失败：数据还是上一个号的额度，照清
        let store = QuotaStore::new();
        set_owner(Some("alice"));
        store.seed(client_login.clone(), good("alice"));
        store.seed_error(client_login.clone(), "timed out");
        drop_quota_of_previous_login(&store, &client_login, &bob);
        assert!(!store.contains(&client_login));
    }

    /// 客户端登录的键被清掉（切号、换卡）时归属一起清，只清 Antigravity 的。
    #[test]
    fn forgetting_the_agy_client_login_also_forgets_its_owner() {
        use crate::services::quota::forget_client_login;
        let _serial = owner_tests();
        let store = QuotaStore::new();
        let client_login = QuotaSourceKey::client_login(AppType::Agy);
        store.seed(client_login.clone(), good("alice"));

        set_owner(Some("alice"));
        forget_client_login(&store, &AppType::Claude);
        assert_eq!(owner().as_deref(), Some("alice"), "别的应用不碰它");

        forget_client_login(&store, &AppType::Agy);
        assert!(!store.contains(&client_login));
        assert_eq!(owner(), None);
    }

    #[test]
    fn agy_login_is_only_known_when_it_was_read() {
        assert_eq!(logged_in(Some("alice")).account(), Some("alice"));
        assert_eq!(logged_in(None).account(), None);
        assert_eq!(AgyLogin::Unreadable.account(), None);
        assert_eq!(AgyLogin::NotRead.account(), None);
    }

    /// Antigravity：客户端登录键下那份额度归谁，只在这次结果确实写进那个键时才更新。
    /// 切号后第一次按账号查没查到（那个键没写），归属还是上一个号——下一次按客户端登录查
    /// 时才认得出那份额度是上一个号的。
    // 测试运行时是单线程的，这把锁只在碰全局归属的用例之间排队
    #[allow(clippy::await_holding_lock)]
    #[tokio::test]
    async fn agy_client_login_owner_follows_what_was_written_under_that_key() {
        let _serial = owner_tests();
        let client_login = QuotaSourceKey::client_login(AppType::Agy);
        let bob = QuotaSourceKey::account(QuotaAccountService::Agy, "bob");
        let fetch = |raw: SubscriptionQuota| {
            let also = vec![client_login.clone()];
            move || async move {
                Ok(Fetched {
                    also,
                    agy_live_account: Some("bob".to_string()),
                    ..Fetched::from(raw)
                })
            }
        };
        let store = QuotaStore::new();
        store.seed(client_login.clone(), good("alice"));
        set_owner(Some("alice"));
        let by_account = QuotaRequest::new(bob.clone());

        // 切到 bob 之后第一次按账号查，没查到：客户端登录的键没写，还是 alice 的
        let failed_first = refresh_with(
            &store,
            false,
            &by_account,
            Duration::ZERO,
            QuotaTrigger::Manual,
            None,
            fetch(failed(QuotaFailureKind::ConfigError)),
        )
        .await
        .unwrap();
        note_agy_client_login_owner(&failed_first.written, &failed_first.agy_live_account);
        assert_eq!(failed_first.written, vec![bob.clone()]);
        assert_eq!(owner().as_deref(), Some("alice"));
        assert_eq!(
            store.with_entry(&client_login, |e| plan_of(e.raw()).map(str::to_string)),
            Some(Some("alice".to_string()))
        );

        // 查到了：两个键都写，归属换成 bob
        let succeeded = refresh_with(
            &store,
            false,
            &by_account,
            Duration::ZERO,
            QuotaTrigger::Manual,
            None,
            fetch(good("bob")),
        )
        .await
        .unwrap();
        note_agy_client_login_owner(&succeeded.written, &succeeded.agy_live_account);
        assert_eq!(succeeded.written, vec![bob, client_login.clone()]);
        assert_eq!(owner().as_deref(), Some("bob"));

        // 不知道是哪个号查的（不能切号的平台）：写了就记成不知道
        note_agy_client_login_owner(&[client_login], &None);
        assert_eq!(owner(), None);
    }

    /// WorkBuddy：复用窗口里（或被策略拦下时）给出的快照，「是不是当前登录」按现在的登录
    /// 重新盖：换了号就不再标成当前登录，数据照给。
    #[test]
    fn reused_workbuddy_snapshot_is_restamped_with_the_current_login() {
        use crate::services::workbuddy_account::{QuotaUnavailable, WorkBuddyQuota};
        let snapshot = || {
            serde_json::from_value(serde_json::json!({
                "total": 10.0, "remaining": 4.0, "used": 6.0, "queriedAt": 1
            }))
            .expect("snapshot fixture")
        };
        let live = || {
            QuotaRaw::Workbuddy(WorkBuddyQuota {
                snapshot: Some(snapshot()),
                current: true,
                unavailable: None,
                error: None,
            })
        };
        let stamp = |mut raw: QuotaRaw, still_current: bool| {
            if !still_current {
                raw.workbuddy_no_longer_current();
            }
            match raw {
                QuotaRaw::Workbuddy(quota) => {
                    (quota.current, quota.unavailable, quota.snapshot.is_some())
                }
                other => panic!("unexpected shape: {other:?}"),
            }
        };
        assert_eq!(stamp(live(), true), (true, None, true), "还是当前号：原样");
        assert_eq!(
            stamp(live(), false),
            (false, Some(QuotaUnavailable::NotCurrent), true),
            "换了号：不再标成当前登录"
        );

        // 本来就不是当前号的、别的形状的结果都不动
        let not_current = QuotaRaw::Workbuddy(WorkBuddyQuota {
            snapshot: Some(snapshot()),
            current: false,
            unavailable: Some(QuotaUnavailable::NotRunning),
            error: None,
        });
        assert_eq!(
            stamp(not_current, false),
            (false, Some(QuotaUnavailable::NotRunning), true)
        );
        let mut other: QuotaRaw = good("pro").into();
        assert!(!other.workbuddy_no_longer_current());
        assert_eq!(plan_of(&other), Some("pro"));
    }
}

#[cfg(test)]
mod copilot_usage_failure_tests {
    use super::copilot_usage_failure;
    use crate::proxy::providers::copilot_auth::CopilotAuthError;
    use crate::services::quota::QuotaFailureKind::{self, *};

    /// Copilot 额度没查到时的类别：只有连不上和上游 5xx / 429 是瞬时；没有账号是没登录，
    /// GitHub 拒了令牌是登录过期，其余是配置错误。
    #[test]
    fn copilot_usage_errors_map_to_their_failure_kind() {
        let http = |status| CopilotAuthError::UsageRequestFailed {
            status,
            body: String::new(),
        };
        let cases: Vec<(CopilotAuthError, QuotaFailureKind)> = vec![
            (CopilotAuthError::NetworkError("reset".into()), Transient),
            (http(500), Transient),
            (http(503), Transient),
            (http(429), Transient),
            (http(403), ConfigError),
            (http(404), ConfigError),
            (CopilotAuthError::GitHubTokenInvalid, LoginExpired),
            (CopilotAuthError::ModelsUnauthorized, LoginExpired),
            (CopilotAuthError::AccessDenied, LoginExpired),
            (CopilotAuthError::ExpiredToken, LoginExpired),
            (
                CopilotAuthError::AccountNotFound("gh".into()),
                NoCredentials,
            ),
            (CopilotAuthError::DeviceFlowNotStarted, NoCredentials),
            (CopilotAuthError::AuthorizationPending, NoCredentials),
            (CopilotAuthError::NoCopilotSubscription, ConfigError),
            (CopilotAuthError::ParseError("bad json".into()), ConfigError),
            (CopilotAuthError::IoError("disk".into()), ConfigError),
            (CopilotAuthError::InvalidDomain("x".into()), ConfigError),
            (
                CopilotAuthError::CopilotTokenFetchFailed("HTTP 500".into()),
                ConfigError,
            ),
        ];
        for (error, expected) in cases {
            assert_eq!(copilot_usage_failure(&error), expected, "{error:?}");
        }
    }

    /// 指定的账号不在授权中心里（刚被删、卡上绑着一个已经没有的号）：是「没登录」，不是
    /// 登录过期或瞬时失败，也不发请求。
    #[tokio::test]
    async fn copilot_usage_for_a_missing_account_is_no_credentials() {
        use crate::commands::CopilotAuthState;
        use crate::proxy::providers::copilot_auth::CopilotAuthManager;

        let dir = tempfile::tempdir().expect("temp dir");
        let state = CopilotAuthState(std::sync::Arc::new(tokio::sync::RwLock::new(
            CopilotAuthManager::new(dir.path().to_path_buf()),
        )));
        let error = super::fetch_copilot(&state, "missing")
            .await
            .expect_err("no account to query");
        assert_eq!(error.kind, NoCredentials, "{error}");
    }
}
