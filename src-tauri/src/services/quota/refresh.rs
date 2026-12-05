//! 统一刷新入口：额度什么时候真的去查、查到的结果怎么落仓库，只在这里决定。
//!
//! [`refresh`] 只做三件事：
//! - 策略：自动触发、且开了「只手动查询额度」时，查官方账号接口的请求不取数，直接给现有快照；
//! - 时效：快照比 `max_age` 新就直接给它；
//! - 强制：`max_age` 为零时绕过时效（手动刷新同时绕过策略）。
//!
//! 取数本身仍是各服务现有的函数，按来源键分派（`super::fetch`）。结果先写仓库，再发
//! `usage-cache-updated` 事件，再合并刷新托盘。各额度命令、托盘悬停、托盘面板都从这里走；
//! `tests::quota_is_written_only_through_refresh` 守着“别处不直接写仓库”。

use std::collections::HashMap;
use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use serde::Deserialize;
use tauri::{Emitter, Manager};

use super::failure::{classify, QuotaFailureKind, QuotaFetchError};
use super::fetch::{
    drop_agy_quota_of_previous_login, fetch, fetch_agy_live, missing_state, normalized,
    note_agy_client_login_owner, reused_workbuddy_is_no_longer_current, scoped_to_agy_login,
    serial_gate, AgyLogin, Fetched, AGY_LIVE_FAILURES,
};
use super::interval::{SourceIntervals, FAILURE_MAX_AGE};
use super::key::{QuotaAccountService, QuotaSourceKey};
use super::source::{QuotaRuntime, QuotaSource};
use super::store::{QuotaEntry, QuotaRaw, QuotaShape, QuotaStore};
use super::view::{view_for_key, QuotaPresentation};
use crate::app_config::AppType;
use crate::services::claude_account::AccountPlan;
use crate::store::AppState;

/// 一次刷新是谁发起的。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum QuotaTrigger {
    /// 自己发起的：挂载、定时、窗口聚焦、托盘悬停、托盘面板弹出
    Auto,
    /// 用户点了刷新
    Manual,
}

/// 一次刷新要查谁，以及取数时用得上的附带信息。
#[derive(Debug, Clone)]
pub struct QuotaRequest {
    pub key: QuotaSourceKey,
    /// 顺带查套餐名（多一次请求）：授权中心的账号行要显示，托盘不用
    pub with_plan: bool,
    /// 套餐名用哪种语言（CodeBuddy）
    pub lang: Option<String>,
    /// 这次查的是不是官方账号的接口（「只手动查询额度」只拦这种）。账号、客户端登录的键
    /// 一定是；按供应商存的键看来源解析给的结果（见 [`Self::official_api`]）
    official: bool,
    /// 没查到的结果也按 `max_age` 复用，不另套 [`FAILURE_MAX_AGE`]
    failures_wait_full_interval: bool,
    /// 替一张卡查时它解析好的额度来源：脚本查询路径按它决定官方模板查哪个账号
    source: Option<QuotaSource>,
    /// 仓库里这个键下记着的失败不拿来复用（Antigravity：那次失败不是替 agy 现在这份登录
    /// 记的，见 `fetch::AgyLiveFailures`）
    cached_failures_stale: bool,
    /// 这次不看仓库里的快照新不新，一定取数（「只手动查询额度」照样拦）：要的东西和仓库里
    /// 那份不是一回事时用（CodeBuddy 换了界面语言，套餐名要按新语言重查）
    force: bool,
    /// 各来源的间隔表。一批请求（托盘悬停、托盘面板）共用一张时由调用方先算好带上；没带
    /// 的由刷新入口现算
    intervals: Option<Arc<SourceIntervals>>,
}

impl QuotaRequest {
    pub fn new(key: QuotaSourceKey) -> Self {
        let official = !matches!(key, QuotaSourceKey::Provider { .. });
        Self {
            key,
            with_plan: false,
            lang: None,
            official,
            failures_wait_full_interval: false,
            source: None,
            cached_failures_stale: false,
            force: false,
            intervals: None,
        }
    }

    /// 这次是替一张卡查的，`source` 是它解析好的来源：查的是不是官方接口以它为准，取数时
    /// 也带着它。
    pub fn resolved(mut self, source: &QuotaSource) -> Self {
        self = self.official_api(source.queries_official_api());
        self.source = Some(source.clone());
        self
    }

    /// 替一张卡查时它解析好的来源。
    pub fn source(&self) -> Option<&QuotaSource> {
        self.source.as_ref()
    }

    /// 按供应商存的键查的是不是官方账号接口：来源解析的结果说了算
    /// （`QuotaSource::queries_official_api`）。账号、客户端登录的键恒为是，这里改不了。
    pub fn official_api(mut self, official: bool) -> Self {
        if matches!(self.key, QuotaSourceKey::Provider { .. }) {
            self.official = official;
        }
        self
    }

    /// 这次查的是不是官方账号的接口。
    pub fn queries_official_api(&self) -> bool {
        self.official
    }

    /// 没查到的结果也在 `max_age` 内复用：托盘面板替不在用的卡补查，不论成败都按这张卡
    /// 自己的间隔，一直失败的卡不会每次弹出面板都再查一遍。
    pub fn failures_wait_full_interval(mut self) -> Self {
        self.failures_wait_full_interval = true;
        self
    }

    /// 这次一定取数，不看仓库里的快照新不新（见字段说明）。
    pub fn force(mut self) -> Self {
        self.force = true;
        self
    }

    /// 带上已经算好的间隔表（一批请求共用一张，不用每个请求各算一遍）。
    pub fn with_intervals(mut self, intervals: Arc<SourceIntervals>) -> Self {
        self.intervals = Some(intervals);
        self
    }

    /// 仓库里这个键下记着的失败这次不复用（成功的快照照常按 `max_age`）。
    pub(super) fn cached_failures_stale(mut self, stale: bool) -> Self {
        self.cached_failures_stale = stale;
        self
    }

    pub fn with_plan(mut self) -> Self {
        self.with_plan = true;
        self
    }

    pub fn lang(mut self, lang: Option<String>) -> Self {
        self.lang = lang;
        self
    }
}

impl From<QuotaSourceKey> for QuotaRequest {
    fn from(key: QuotaSourceKey) -> Self {
        Self::new(key)
    }
}

/// 一次刷新的结果。
#[derive(Debug, Clone)]
pub struct Refreshed {
    /// 取了数就是这次取到的那份（带失败类别；取数以确定性的报错告终时是仓库里那份失败
    /// 占位）；没取数就是仓库里现在该展示的那份，仓库里也没有时是一份对应形状的空结果。
    pub raw: QuotaRaw,
    /// 这次有没有真的去取数
    pub fetched: bool,
    /// 没取数、仓库里也没有这个键的快照（被「只手动查询额度」拦下、还没查过）：`raw` 是空结果
    // 界面的命令读刷新之后的展示模型（没有快照就是没有模型），不看这一项；测试用它核对
    // 「没查、也没有快照」
    #[cfg_attr(not(test), allow(dead_code))]
    pub absent: bool,
    /// 这次写了仓库里的哪些键
    pub written: Vec<QuotaSourceKey>,
    pub claude_plan: Option<AccountPlan>,
    pub(super) agy_live_account: Option<String>,
}

impl Refreshed {
    fn existing(store: &QuotaStore, key: &QuotaSourceKey) -> Self {
        // 条目在、但上一次成功已经过了展示窗口（或从没成功过）：给一份失败结果，界面才有
        // 失败提示和重试入口，不会整块消失
        let found = store.with_entry(key, |entry| match entry.shown() {
            Some(raw) => raw.clone(),
            None if classify(entry.raw()).is_some() => entry.raw().clone(),
            None => QuotaRaw::failure(
                key.shape(),
                entry.failure().unwrap_or(QuotaFailureKind::Transient),
                "",
            ),
        });
        let absent = found.is_none();
        Self {
            raw: found.unwrap_or_else(|| QuotaRaw::absent(key.shape())),
            fetched: false,
            absent,
            written: Vec::new(),
            claude_plan: None,
            agy_live_account: None,
        }
    }
}

pub(super) fn is_agy(key: &QuotaSourceKey) -> bool {
    match key {
        QuotaSourceKey::ClientLogin { app } => *app == AppType::Agy,
        QuotaSourceKey::Account { service, .. } => *service == QuotaAccountService::Agy,
        QuotaSourceKey::Provider { .. } => false,
    }
}

/// 只读现有快照，不取数。
pub fn read(store: &QuotaStore, key: &QuotaSourceKey) -> Option<QuotaEntry> {
    store.get(key)
}

/// 这个来源最后一次查到的额度数据，不取数（不读钥匙串、不起客户端、不发请求）。
///
/// 读的只有仓库（仓库自己落盘，重启后还在）。条目里现在记着的是一次没查成的结果时，
/// Antigravity、WorkBuddy 的账号仍给得出之前查到的那份（只有当前登着的号能实时查，切走
/// 的号要一直显示切走前查到的，见 [`QuotaEntry::last_known`]）。
pub fn last_known(app: &tauri::AppHandle, key: &QuotaSourceKey) -> Option<QuotaRaw> {
    app.try_state::<AppState>()?.quota_store.last_known(key)
}

/// [`last_known`] 给的那份数据画成什么（Antigravity 非当前登录的账号：授权中心只读它，
/// 不取数）；从没查到过为 `None`。仓库里这个键下记着的可能只是一次失败的占位，所以按
/// 数据本身画，不按条目现在的状态。
pub fn last_known_view(app: &tauri::AppHandle, key: &QuotaSourceKey) -> Option<QuotaPresentation> {
    let raw = last_known(app, key)?;
    view_of_last_known(key, raw)
}

/// 一份刚拿到、不进仓库的结果画成什么（用量配置弹窗的「测试」：试的是表单里还没保存
/// 的值）。和它被查到、写进仓库之后的展示模型是同一套规则。
pub fn preview_view(raw: QuotaRaw) -> QuotaPresentation {
    let scratch = QuotaStore::new();
    let key = QuotaSourceKey::provider(AppType::Claude, "preview");
    scratch.put(key.clone(), raw);
    view_for_key(&scratch, &key).expect("an entry that was just put")
}

/// 一份上一次查到的数据画成什么，和仓库里这个键下现在记着什么无关。
fn view_of_last_known(key: &QuotaSourceKey, raw: QuotaRaw) -> Option<QuotaPresentation> {
    let scratch = QuotaStore::new();
    scratch.restore(key.clone(), raw);
    view_for_key(&scratch, key)
}

/// 「只手动查询额度」拦不拦这次刷新：只拦自动触发的官方账号接口查询；第三方余额 / 套餐 /
/// 脚本不是官方账号，照常刷新。查的是不是官方接口由来源解析给出，不看键的种类——授权中心
/// 里定不出账号时回退到按供应商存的官方订阅查询同样要拦。
fn blocked_by_policy(request: &QuotaRequest, trigger: QuotaTrigger, manual_only: bool) -> bool {
    trigger == QuotaTrigger::Auto && manual_only && request.official
}

/// 仓库里的快照还够不够新。成功的结果在 `max_age` 内算新；没查到的结果最多复用
/// [`FAILURE_MAX_AGE`]（`failures_wait_full_interval` 时和成功的一样按 `max_age`）。`max_age`
/// 为零时什么都不算新。新不新按最近一次尝试的时间算，不论那次成败。
///
/// 「这个号现在查不了」的结果从不算新：再问一次只是读它上次查到的（不起 agy、不连
/// WorkBuddy），而它一旦变成当前登录的号（切了号、客户端开起来了），下一次就该真的去查。
fn is_fresh(
    entry: &QuotaEntry,
    max_age: Duration,
    failures_wait_full_interval: bool,
    now: i64,
) -> bool {
    let limit = match entry.failure() {
        None => max_age,
        Some(QuotaFailureKind::Unavailable) => Duration::ZERO,
        Some(_) if failures_wait_full_interval => max_age,
        Some(_) => max_age.min(FAILURE_MAX_AGE),
    };
    let age = now.saturating_sub(entry.last_attempt_at());
    age >= 0 && (age as u128) < limit.as_millis()
}

fn now_millis() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

/// 这次刷新不用取数时给出的结果：被策略拦下，或者快照还够新。
fn reusable(
    store: &QuotaStore,
    manual_only: bool,
    request: &QuotaRequest,
    max_age: Duration,
    trigger: QuotaTrigger,
) -> Option<Refreshed> {
    let key = &request.key;
    let fresh = || {
        store
            .with_entry(key, |entry| {
                !(request.cached_failures_stale && entry.failure().is_some())
                    && is_fresh(
                        entry,
                        max_age,
                        request.failures_wait_full_interval,
                        now_millis(),
                    )
            })
            .unwrap_or(false)
    };
    (blocked_by_policy(request, trigger, manual_only) || fresh())
        .then(|| Refreshed::existing(store, key))
}

/// 刷新入口的核心（不碰应用句柄，方便测试）：策略、时效、强制、取数、写仓库。
///
/// `gate` 是慢查询的串行锁：排到之后先再看一眼时效，前一个请求刚查完就直接用它的结果，
/// 不另查一次。取数报错时按报错带的类别在仓库里记一次失败：
/// - 瞬时（传输层失败）：已有数据不动，原样返回 `Err`——界面的查询以 reject 保留上次的结果；
/// - 其余类别是确定性的：覆盖旧数据，返回 `Ok`，结果就是仓库里那份带类别的失败占位，
///   和取到一份失败结果一样往下走（发事件、界面立刻收掉旧额度）。
pub(crate) async fn refresh_with<F, Fut>(
    store: &QuotaStore,
    manual_only: bool,
    request: &QuotaRequest,
    max_age: Duration,
    trigger: QuotaTrigger,
    gate: Option<&tokio::sync::Mutex<()>>,
    fetch: F,
) -> Result<Refreshed, QuotaFetchError>
where
    F: FnOnce() -> Fut,
    Fut: Future<Output = Result<Fetched, QuotaFetchError>>,
{
    let key = &request.key;
    // 仓库里那份是照别的配置查的（卡上的用量配置、地址、Key 改过了）：它不是这张卡现在的
    // 额度，清掉——不在间隔内接着用，这次查不成也不拿它当「上一次的结果」
    let revision = request.source().and_then(QuotaSource::revision);
    if let Some(revision) = revision {
        store.forget_other_revisions(&HashMap::from([(key.clone(), revision.to_string())]));
    }
    if let Some(existing) = reusable(store, manual_only, request, max_age, trigger) {
        return Ok(existing);
    }
    let _serial = match gate {
        Some(gate) => {
            let guard = gate.lock().await;
            if let Some(existing) = reusable(store, manual_only, request, max_age, trigger) {
                return Ok(existing);
            }
            Some(guard)
        }
        None => None,
    };

    let outcome = fetch().await;
    let tag = || {
        if let Some(revision) = revision {
            store.tag_revision(key, revision);
        }
    };
    match outcome {
        Ok(fetched) => {
            let raw = fetched.raw.stamped();
            let mut written = vec![key.clone()];
            store.put(key.clone(), raw.clone());
            tag();
            // 只有真的查到了才算别的键的结果
            if classify(&raw).is_none() {
                for sibling in fetched.also {
                    store.put(sibling.clone(), raw.clone());
                    written.push(sibling);
                }
            }
            Ok(Refreshed {
                raw,
                fetched: true,
                absent: false,
                written,
                claude_plan: fetched.claude_plan,
                agy_live_account: fetched.agy_live_account,
            })
        }
        Err(error) => {
            let entry = store.put_error(key.clone(), &error);
            tag();
            if error.kind == QuotaFailureKind::Transient {
                return Err(error);
            }
            let raw = entry
                .map(|entry| entry.raw().clone())
                .unwrap_or_else(|| QuotaRaw::failure(key.shape(), error.kind, &error.message));
            Ok(Refreshed {
                raw,
                fetched: true,
                absent: false,
                written: vec![key.clone()],
                claude_plan: None,
                agy_live_account: None,
            })
        }
    }
}

fn shape_name(shape: QuotaShape) -> &'static str {
    match shape {
        QuotaShape::Subscription => "subscription",
        QuotaShape::Script => "script",
        QuotaShape::Copilot => "copilot",
        QuotaShape::Codebuddy => "codebuddy",
        QuotaShape::Workbuddy => "workbuddy",
    }
}

/// 通知界面：仓库里这个键有了新结果（`useUsageCacheBridge` 按键同步到它的查询缓存）。
/// 事件里带着这个键现在的展示模型（`view`，连同这个来源的间隔）——界面缓存的就是它，
/// 不用再问一次；不带原始结果。`kind` 是原始结果的形状，只作标识。
fn emit_updated(
    app: &tauri::AppHandle,
    key: &QuotaSourceKey,
    raw: &QuotaRaw,
    intervals: Option<&SourceIntervals>,
) {
    let view = app
        .try_state::<AppState>()
        .and_then(|state| view_for_key(&state.quota_store, key))
        .map(|view| match intervals {
            Some(intervals) => view.refreshed_every(intervals.minutes(key)),
            None => view,
        });
    let payload = serde_json::json!({
        "kind": shape_name(raw.shape()),
        "key": key,
        "view": view,
    });
    if let Err(e) = app.emit("usage-cache-updated", payload) {
        log::error!("emit usage-cache-updated 失败: {e}");
    }
}

/// 各来源现在的间隔表：请求带着就用它的，没带就现算（读数据库里的卡片和几个小文件，放到
/// 阻塞线程上）。算不出来（没有应用状态）时为 `None`：按每次都查处理。
///
/// 被「只手动查询额度」拦下的请求不算（`trigger` 给了才看）：它不取数，用不着判新不新，
/// 不为它读一遍所有卡片。
async fn intervals_for(
    app: &tauri::AppHandle,
    request: &QuotaRequest,
    trigger: QuotaTrigger,
) -> Option<Arc<SourceIntervals>> {
    if let Some(intervals) = &request.intervals {
        return Some(Arc::clone(intervals));
    }
    let manual_only = crate::settings::get_settings().official_quota_manual_only;
    if blocked_by_policy(request, trigger, manual_only) {
        return None;
    }
    let db = Arc::clone(&app.try_state::<AppState>()?.db);
    tauri::async_runtime::spawn_blocking(move || {
        Arc::new(SourceIntervals::load(&db, &QuotaRuntime::load()))
    })
    .await
    .ok()
}

/// 这次刷新对这个来源用多长的时效：用户点的刷新、点名要重查的为零（一定取数）；自动发起
/// 的是这个来源的间隔——谁来问、问得多勤都一样。
fn max_age_for(
    request: &QuotaRequest,
    trigger: QuotaTrigger,
    intervals: Option<&SourceIntervals>,
) -> Duration {
    match (trigger, intervals) {
        (QuotaTrigger::Manual, _) | (_, None) => Duration::ZERO,
        (QuotaTrigger::Auto, _) if request.force => Duration::ZERO,
        (QuotaTrigger::Auto, Some(intervals)) => intervals.max_age(&request.key),
    }
}

/// 刷新一个来源的额度。额度命令、托盘悬停、托盘面板都走这一个入口。
///
/// - `trigger` 为自动、且开了「只手动查询额度」时，查官方账号接口的请求不取数，返回现有快照；
/// - 自动发起的：仓库里的快照比这个来源的间隔新就直接返回它（见 `super::interval`）；
///   用户点的刷新不看间隔，每次都查；
/// - 取了数：先写仓库，再发 `usage-cache-updated`，再合并刷新托盘。
///
/// `Err` 只有一种：取数以瞬时的报错告终（传输层失败：网络、超时）。仓库里记一次瞬时
/// 失败，不发事件——界面的查询以 reject 保留上次的结果，事件会把它盲写掉。其余类别的报错
/// 是确定性的，和失败结果一样以 `Ok` 返回（带类别的失败占位），照常写仓库、发事件。
pub async fn refresh(
    app: &tauri::AppHandle,
    request: impl Into<QuotaRequest>,
    trigger: QuotaTrigger,
) -> Result<Refreshed, String> {
    let request = normalized(request.into());
    let intervals = intervals_for(app, &request, trigger).await;
    let max_age = max_age_for(&request, trigger, intervals.as_deref());
    let mut refreshed =
        refresh_request(app, &request, max_age, trigger, intervals.as_deref()).await?;
    if !refreshed.fetched
        && reused_workbuddy_is_no_longer_current(app, &request.key, &refreshed.raw).await
    {
        // 复用的 WorkBuddy 快照还标着「当前登录」而登录已经换了：这次给出的结果和仓库里
        // 的那份一起改（命令读的是仓库里的展示模型），界面、托盘跟着更新
        refreshed.raw.workbuddy_no_longer_current();
        if let Some(state) = app.try_state::<AppState>() {
            if state.quota_store.mark_workbuddy_not_current(&request.key) {
                emit_updated(app, &request.key, &refreshed.raw, intervals.as_deref());
                crate::tray::schedule_tray_refresh(app);
            }
        }
    }
    Ok(refreshed)
}

async fn refresh_request(
    app: &tauri::AppHandle,
    request: &QuotaRequest,
    max_age: Duration,
    trigger: QuotaTrigger,
    intervals: Option<&SourceIntervals>,
) -> Result<Refreshed, QuotaFetchError> {
    let state = app
        .try_state::<AppState>()
        .ok_or_else(|| QuotaFetchError::config(missing_state("App")))?;
    let manual_only = crate::settings::get_settings().official_quota_manual_only;
    // 被策略拦下的先放行：下面几步要读 agy 的登录（钥匙串）
    if blocked_by_policy(request, trigger, manual_only) {
        log_decision(request, trigger, "blocked");
        return Ok(Refreshed::existing(&state.quota_store, &request.key));
    }
    // agy 的登录一次刷新只读一次钥匙串，清旧号的额度、排队、取数都用这一次读到的
    let agy_login = AgyLogin::read(app, &request.key).await;
    drop_agy_quota_of_previous_login(&state.quota_store, &request.key, &agy_login);
    // 没查到的记录只在还是同一份登录时复用：登录刚完成、换了号，下一次就真的去查
    let request = &scoped_to_agy_login(request, &AGY_LIVE_FAILURES, &agy_login, max_age);
    if let Some(existing) = reusable(&state.quota_store, manual_only, request, max_age, trigger) {
        log_decision(request, trigger, "reused");
        return Ok(existing);
    }
    let gate = serial_gate(app, &request.key, &agy_login).await;
    // 要起 agy 的查询：同一份登录刚超时 / 没查到时，另一个键（和排在锁后面的）用那次的结果
    let agy_live = gate.is_some() && is_agy(&request.key);
    let outcome = refresh_with(
        &state.quota_store,
        manual_only,
        request,
        max_age,
        trigger,
        gate,
        || async {
            if agy_live {
                let live = || fetch(app, request, &agy_login);
                fetch_agy_live(&AGY_LIVE_FAILURES, &agy_login, max_age, live).await
            } else {
                fetch(app, request, &agy_login).await
            }
        },
    )
    .await;
    match &outcome {
        Ok(refreshed) if refreshed.fetched => {
            match classify(&refreshed.raw) {
                None => log_decision(request, trigger, "fetched"),
                Some(kind) => log_decision(request, trigger, &format!("fetched {kind:?}")),
            }
            note_agy_client_login_owner(&refreshed.written, &refreshed.agy_live_account);
            for key in &refreshed.written {
                emit_updated(app, key, &refreshed.raw, intervals);
            }
            crate::tray::schedule_tray_refresh(app);
        }
        // 排队时前一个请求刚查完：用的是它的结果
        Ok(_) => log_decision(request, trigger, "reused"),
        Err(error) => {
            log_decision(request, trigger, &format!("err {:?}", error.kind));
            crate::tray::schedule_tray_refresh(app);
        }
    }
    outcome
}

/// 诊断日志里怎么称呼一个来源：只有键的种类和它属于哪个服务 / 应用，不带账号、供应商 id。
fn source_label(key: &QuotaSourceKey) -> String {
    match key {
        QuotaSourceKey::ClientLogin { app } => format!("clientLogin/{}", app.as_str()),
        QuotaSourceKey::Account { service, .. } => format!("account/{service:?}"),
        QuotaSourceKey::Provider { app, .. } => format!("provider/{}", app.as_str()),
    }
}

/// 刷新入口每次的决定记一条调试日志：谁发起的、查的是哪类来源、结果是被策略拦下、复用了
/// 快照、取了数（带失败类别）还是报错。不记账号 id、令牌和原始结果。
fn log_decision(request: &QuotaRequest, trigger: QuotaTrigger, outcome: &str) {
    log::debug!(
        "[Quota] {} official={} trigger={trigger:?} -> {outcome}",
        source_label(&request.key),
        request.official,
    );
}

/// 替一张卡刷新一次，再给它现在的展示模型（`get_quota_view` 命令用）。`read_only` 时不
/// 刷新，只读仓库里现有的快照。来源没有键（定不出账号）、仓库里还没有它的快照时为 `None`。
///
/// 刷新和读用的是同一个键：先按平台归一（不能切号的平台 Antigravity 账号的额度存在客户端
/// 登录的键下），再刷新、再读。模型里带着这个来源的间隔（界面据此安排下一次什么时候问）。
pub async fn refresh_view(
    app: &tauri::AppHandle,
    source: &QuotaSource,
    trigger: QuotaTrigger,
    read_only: bool,
) -> Result<Option<QuotaPresentation>, String> {
    let Some(request) = source.request() else {
        return Ok(None);
    };
    Ok(refresh_key_view(app, request, trigger, read_only).await?.0)
}

/// 按来源键刷新一次，再给这个键现在的展示模型（`get_source_quota_view` 命令：授权中心的
/// 账号、客户端登录）。`read_only` 时不刷新，只读仓库里现在记着的。刷新结果里顺带的东西
/// （Claude 账号的套餐）原样带回。
pub async fn refresh_key_view(
    app: &tauri::AppHandle,
    request: QuotaRequest,
    trigger: QuotaTrigger,
    read_only: bool,
) -> Result<(Option<QuotaPresentation>, Option<AccountPlan>), String> {
    let state = app
        .try_state::<AppState>()
        .ok_or_else(|| missing_state("App"))?;
    let request = normalized(request);
    // 只读不取数、也就不用判新不新：不算间隔表（这份模型不带间隔，界面照卡片的间隔排）
    let intervals = if read_only {
        None
    } else {
        intervals_for(app, &request, trigger).await
    };
    let request = match &intervals {
        Some(intervals) => request.with_intervals(Arc::clone(intervals)),
        None => request,
    };
    let key = request.key.clone();
    let mut plan = None;
    let view = refresh_view_with(&state.quota_store, request, read_only, |request| async {
        let refreshed = refresh(app, request, trigger).await?;
        plan = refreshed.claude_plan.clone();
        Ok::<_, String>(refreshed)
    })
    .await?;
    let view = view.map(|view| match &intervals {
        Some(intervals) => view.refreshed_every(intervals.minutes(&key)),
        None => view,
    });
    Ok((view, plan))
}

/// [`refresh_view`] 的核心（不碰应用句柄，方便测试）：`refresh` 是这一次刷新。刷新报错
/// （只有瞬时的传输层失败）原样返回；别的结果都已经落在仓库里，读出来就是。
pub(crate) async fn refresh_view_with<F, Fut, E>(
    store: &QuotaStore,
    request: QuotaRequest,
    read_only: bool,
    refresh: F,
) -> Result<Option<QuotaPresentation>, E>
where
    F: FnOnce(QuotaRequest) -> Fut,
    Fut: Future<Output = Result<Refreshed, E>>,
{
    let request = normalized(request);
    let key = request.key.clone();
    if !read_only {
        refresh(request).await?;
    }
    Ok(view_for_key(store, &key))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::provider::UsageResult;
    use crate::services::quota::copilot::CopilotQuota;
    use crate::services::quota::failure::KEEP_LAST_GOOD_MS;
    use crate::services::quota::QuotaFailureKind;
    use crate::services::subscription::{CredentialStatus, SubscriptionQuota};
    use std::sync::atomic::{AtomicUsize, Ordering};

    const MINUTE: Duration = Duration::from_secs(60);

    /// 自动发起的请求对这个键的时效：没有卡给它定间隔时的默认（5 分钟）。
    fn auto_max_age(key: &QuotaSourceKey) -> Duration {
        max_age_for(
            &QuotaRequest::new(key.clone()),
            QuotaTrigger::Auto,
            Some(&SourceIntervals::fixed(5, [])),
        )
    }

    fn official() -> QuotaSourceKey {
        QuotaSourceKey::account(QuotaAccountService::Codex, "acct")
    }

    fn third_party() -> QuotaSourceKey {
        QuotaSourceKey::provider(AppType::Claude, "relay")
    }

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

    fn script(success: bool) -> UsageResult {
        UsageResult {
            failure_kind: None,
            success,
            data: None,
            error: None,
        }
    }

    fn plan_of(raw: &QuotaRaw) -> Option<&str> {
        raw.as_subscription()?.plan_name.as_deref()
    }

    fn copilot_account() -> QuotaSourceKey {
        QuotaSourceKey::account(QuotaAccountService::Copilot, "gh-1")
    }

    fn copilot(remaining: i64) -> CopilotQuota {
        CopilotQuota::fetched(crate::services::quota::copilot_usage_fixture(
            300, remaining,
        ))
    }

    fn credits_left(raw: &QuotaRaw) -> Option<i64> {
        let usage = raw.as_copilot()?.usage.as_ref()?;
        Some(usage.quota_snapshots.premium_interactions.remaining)
    }

    /// Copilot 账号的额度和别的官方账号一样受刷新入口约束：开了「只手动查询额度」时自动
    /// 触发的（卡片轮询、托盘悬停、托盘面板）不发请求，给现有快照或标明没查过；手动刷新
    /// 照常查。确定性的报错换成带类别的失败占位，瞬时的报错留着上一次查到的用量。
    #[tokio::test]
    async fn copilot_account_quota_follows_policy_and_failure_rules() {
        let store = QuotaStore::new();
        let fetcher = Fetcher::new();
        let key = copilot_account();
        assert!(QuotaRequest::new(key.clone()).queries_official_api());

        let blocked = fetcher
            .run(
                &store,
                true,
                &key,
                Duration::ZERO,
                QuotaTrigger::Auto,
                Ok(copilot(180).into()),
            )
            .await
            .unwrap();
        assert_eq!(fetcher.calls(), 0, "只手动：自动触发不发请求");
        assert!(blocked.absent && !blocked.fetched);
        assert_eq!(blocked.raw.shape(), QuotaShape::Copilot);
        // 还没查过：命令原样返回这份空结果，类别是「没有凭据」，界面不显示（不写成查询失败）
        assert_eq!(
            classify(&blocked.raw),
            Some(QuotaFailureKind::NoCredentials)
        );
        assert!(!store.contains(&key));

        let manual = fetcher
            .run(
                &store,
                true,
                &key,
                Duration::ZERO,
                QuotaTrigger::Manual,
                Ok(copilot(180).into()),
            )
            .await
            .unwrap();
        assert_eq!(fetcher.calls(), 1, "手动刷新不受这个开关限制");
        assert_eq!(credits_left(&manual.raw), Some(180));
        assert_eq!(manual.written, vec![key.clone()]);

        let reused = fetcher
            .run(
                &store,
                true,
                &key,
                Duration::ZERO,
                QuotaTrigger::Auto,
                Ok(copilot(10).into()),
            )
            .await
            .unwrap();
        assert_eq!(fetcher.calls(), 1);
        assert!(!reused.absent && !reused.fetched);
        assert_eq!(credits_left(&reused.raw), Some(180), "给的是现有快照");

        // 没开只手动：自动触发照常查。瞬时报错原样返回，用量留着
        let transient = fetcher
            .run(
                &store,
                false,
                &key,
                Duration::ZERO,
                QuotaTrigger::Auto,
                Err(QuotaFetchError::transient("timed out")),
            )
            .await;
        assert_eq!(fetcher.calls(), 2);
        assert_eq!(transient.unwrap_err().kind, QuotaFailureKind::Transient);
        let entry = store.get(&key).unwrap();
        assert_eq!(entry.failure(), Some(QuotaFailureKind::Transient));
        assert_eq!(entry.shown().and_then(credits_left), Some(180));

        // 确定性的报错：带类别的失败占位，旧用量不再留
        let expired = fetcher
            .run(
                &store,
                false,
                &key,
                Duration::ZERO,
                QuotaTrigger::Auto,
                Err(QuotaFetchError::login_expired("token rejected")),
            )
            .await
            .unwrap();
        assert!(expired.fetched && !expired.raw.success());
        assert_eq!(classify(&expired.raw), Some(QuotaFailureKind::LoginExpired));
        assert_eq!(
            store.get(&key).unwrap().failure(),
            Some(QuotaFailureKind::LoginExpired)
        );
    }

    /// 取数函数：数一数被调了几次，每次给出 `result`。
    struct Fetcher {
        calls: AtomicUsize,
    }

    impl Fetcher {
        fn new() -> Self {
            Self {
                calls: AtomicUsize::new(0),
            }
        }

        fn calls(&self) -> usize {
            self.calls.load(Ordering::SeqCst)
        }

        async fn run(
            &self,
            store: &QuotaStore,
            manual_only: bool,
            key: &QuotaSourceKey,
            max_age: Duration,
            trigger: QuotaTrigger,
            result: Result<QuotaRaw, QuotaFetchError>,
        ) -> Result<Refreshed, QuotaFetchError> {
            self.request(
                store,
                manual_only,
                &QuotaRequest::new(key.clone()),
                max_age,
                trigger,
                result,
            )
            .await
        }

        async fn request(
            &self,
            store: &QuotaStore,
            manual_only: bool,
            request: &QuotaRequest,
            max_age: Duration,
            trigger: QuotaTrigger,
            result: Result<QuotaRaw, QuotaFetchError>,
        ) -> Result<Refreshed, QuotaFetchError> {
            refresh_with(
                store,
                manual_only,
                request,
                max_age,
                trigger,
                None,
                || async {
                    self.calls.fetch_add(1, Ordering::SeqCst);
                    result.map(Fetched::from)
                },
            )
            .await
        }
    }

    /// 策略：自动触发 + 只手动 + 官方键 → 不取数，返回现有快照（没有快照时是一份空结果）。
    #[tokio::test]
    async fn manual_only_blocks_automatic_refresh_of_official_keys() {
        let store = QuotaStore::new();
        let fetcher = Fetcher::new();
        let key = official();

        let empty = fetcher
            .run(
                &store,
                true,
                &key,
                Duration::ZERO,
                QuotaTrigger::Auto,
                Ok(good("new").into()),
            )
            .await
            .unwrap();
        assert!(!empty.fetched && empty.absent && empty.written.is_empty());
        assert!(!empty.raw.success(), "没有快照时不编造额度");
        assert!(!store.contains(&key), "策略拦下的刷新不写仓库");

        store.put(key.clone(), good("cached"));
        let cached = fetcher
            .run(
                &store,
                true,
                &key,
                Duration::ZERO,
                QuotaTrigger::Auto,
                Ok(good("new").into()),
            )
            .await
            .unwrap();
        assert!(!cached.fetched && !cached.absent);
        assert_eq!(plan_of(&cached.raw), Some("cached"), "已有缓存照常给出");
        assert_eq!(fetcher.calls(), 0);

        // 客户端自己的登录也是官方账号
        let client = QuotaSourceKey::client_login(AppType::Claude);
        let blocked = fetcher
            .run(
                &store,
                true,
                &client,
                Duration::ZERO,
                QuotaTrigger::Auto,
                Ok(good("new").into()),
            )
            .await
            .unwrap();
        assert!(!blocked.fetched);
        assert_eq!(fetcher.calls(), 0);
    }

    /// 策略只拦自动触发的官方键：手动刷新照查，第三方余额 / 脚本不受影响，没开开关时都查。
    #[tokio::test]
    async fn policy_leaves_manual_refresh_and_third_party_keys_alone() {
        let cases = [
            ("手动刷新官方键", true, official(), QuotaTrigger::Manual),
            ("自动刷新第三方键", true, third_party(), QuotaTrigger::Auto),
            (
                "手动刷新第三方键",
                true,
                third_party(),
                QuotaTrigger::Manual,
            ),
            (
                "没开只手动：自动刷新官方键",
                false,
                official(),
                QuotaTrigger::Auto,
            ),
        ];
        for (name, manual_only, key, trigger) in cases {
            let store = QuotaStore::new();
            let fetcher = Fetcher::new();
            let raw: QuotaRaw = match key.shape() {
                QuotaShape::Script => script(true).into(),
                _ => good("new").into(),
            };
            let refreshed = fetcher
                .run(&store, manual_only, &key, Duration::ZERO, trigger, Ok(raw))
                .await
                .unwrap();
            assert!(refreshed.fetched, "{name}");
            assert_eq!(refreshed.written, vec![key.clone()], "{name}");
            assert_eq!(fetcher.calls(), 1, "{name}");
            assert!(store.contains(&key), "{name}");
        }
    }

    /// 时效：快照比 `max_age` 新就直接返回；过了、或 `max_age` 为零（强制）就重查。
    #[tokio::test]
    async fn snapshot_newer_than_max_age_is_reused_and_zero_forces_a_fetch() {
        let store = QuotaStore::new();
        let fetcher = Fetcher::new();
        let key = official();
        let now = now_millis();
        store.put_at(key.clone(), good("cached").into(), now - 30_000);

        let reused = fetcher
            .run(
                &store,
                false,
                &key,
                MINUTE,
                QuotaTrigger::Auto,
                Ok(good("new").into()),
            )
            .await
            .unwrap();
        assert!(!reused.fetched);
        assert_eq!(plan_of(&reused.raw), Some("cached"));
        assert_eq!(fetcher.calls(), 0);

        // 30 秒前查的，时效 20 秒：过期，重查
        let stale = fetcher
            .run(
                &store,
                false,
                &key,
                Duration::from_secs(20),
                QuotaTrigger::Auto,
                Ok(good("newer").into()),
            )
            .await
            .unwrap();
        assert!(stale.fetched);
        assert_eq!(plan_of(&stale.raw), Some("newer"));
        assert_eq!(fetcher.calls(), 1);

        // 刚查过，但时效为零：强制重查
        let forced = fetcher
            .run(
                &store,
                false,
                &key,
                Duration::ZERO,
                QuotaTrigger::Manual,
                Ok(good("forced").into()),
            )
            .await
            .unwrap();
        assert!(forced.fetched);
        assert_eq!(plan_of(&forced.raw), Some("forced"));
        assert_eq!(fetcher.calls(), 2);
        assert_eq!(
            store.with_entry(&key, |e| plan_of(e.raw()).map(str::to_string)),
            Some(Some("forced".to_string()))
        );
    }

    /// 没查到的结果最多复用 20 秒，时效再长也一样。
    #[test]
    fn failed_snapshots_are_reused_for_twenty_seconds_at_most() {
        let store = QuotaStore::new();
        let key = official();
        let entry_at = |raw: SubscriptionQuota, at| {
            store.put_at(key.clone(), raw.into(), at);
            store.get(&key).unwrap()
        };
        let five_minutes = 5 * MINUTE;

        let ok = entry_at(good("x"), 0);
        assert!(is_fresh(&ok, five_minutes, false, 299_999));
        assert!(!is_fresh(&ok, five_minutes, false, 300_000));
        assert!(
            !is_fresh(&ok, Duration::ZERO, false, 0),
            "时效为零什么都不算新"
        );

        for kind in [
            QuotaFailureKind::LoginExpired,
            QuotaFailureKind::NoCredentials,
            QuotaFailureKind::ConfigError,
            QuotaFailureKind::Transient,
        ] {
            let failed = entry_at(failed(kind), 0);
            assert!(is_fresh(&failed, five_minutes, false, 19_999), "{kind:?}");
            assert!(!is_fresh(&failed, five_minutes, false, 20_000), "{kind:?}");
            assert!(
                !is_fresh(&failed, Duration::from_secs(10), false, 10_000),
                "{kind:?}：时效比 20 秒短时按时效"
            );
            // 托盘面板补查：失败的结果也按这张卡自己的间隔
            assert!(is_fresh(&failed, five_minutes, true, 299_999), "{kind:?}");
            assert!(!is_fresh(&failed, five_minutes, true, 300_000), "{kind:?}");
        }
    }

    /// 托盘面板替不在用的卡补查：一直失败的卡在它自己的间隔内不再查（看的是最近一次尝试
    /// 的时间，不论成败）；过了间隔再查。别的触发方仍然 20 秒后就重试。
    #[tokio::test]
    async fn panel_refresh_throttles_a_failing_card_by_its_own_interval() {
        let store = QuotaStore::new();
        let fetcher = Fetcher::new();
        let key = third_party();
        let interval = 5 * MINUTE;
        let panel = QuotaRequest::new(key.clone()).failures_wait_full_interval();
        let now = now_millis();

        for (name, failure) in [
            ("确定性失败的结果", None),
            ("传输报错", Some(QuotaFetchError::transient("timed out"))),
        ] {
            store.invalidate(&key);
            match &failure {
                None => store.put_at(key.clone(), script(false).into(), now - 60_000),
                Some(error) => store.put_error_at(key.clone(), error, now - 60_000),
            };
            let before = fetcher.calls();
            let reused = fetcher
                .request(
                    &store,
                    false,
                    &panel,
                    interval,
                    QuotaTrigger::Auto,
                    Ok(script(true).into()),
                )
                .await
                .unwrap();
            assert!(!reused.fetched, "{name}：间隔内不再查");
            assert_eq!(fetcher.calls(), before, "{name}");

            // 同一份失败，卡片自己的自动查询 20 秒后就重试
            let retried = fetcher
                .run(
                    &store,
                    false,
                    &key,
                    interval,
                    QuotaTrigger::Auto,
                    Ok(script(false).into()),
                )
                .await
                .unwrap();
            assert!(retried.fetched, "{name}");
        }

        // 过了间隔：面板也重查
        store.put_at(
            key.clone(),
            script(false).into(),
            now - interval.as_millis() as i64 - 1,
        );
        let due = fetcher
            .request(
                &store,
                false,
                &panel,
                interval,
                QuotaTrigger::Auto,
                Ok(script(true).into()),
            )
            .await
            .unwrap();
        assert!(due.fetched);
    }

    /// 「只手动查询额度」看的是这次查询打不打官方账号接口，不是键的种类：授权中心里定不出
    /// 账号、回退到按供应商存的官方订阅查询同样不自动查；手动刷新照查。
    #[tokio::test]
    async fn manual_only_blocks_official_queries_stored_under_a_provider_key() {
        let key = third_party();
        let official = QuotaRequest::new(key.clone()).official_api(true);
        let script_only = QuotaRequest::new(key.clone()).official_api(false);
        assert!(blocked_by_policy(&official, QuotaTrigger::Auto, true));
        assert!(!blocked_by_policy(&official, QuotaTrigger::Manual, true));
        assert!(!blocked_by_policy(&official, QuotaTrigger::Auto, false));
        assert!(!blocked_by_policy(&script_only, QuotaTrigger::Auto, true));
        // 账号、客户端登录的键恒为官方接口，改不成不是
        for key in [official_key_of_client(), self::official()] {
            let request = QuotaRequest::new(key).official_api(false);
            assert!(blocked_by_policy(&request, QuotaTrigger::Auto, true));
        }

        let store = QuotaStore::new();
        let fetcher = Fetcher::new();
        let blocked = fetcher
            .request(
                &store,
                true,
                &official,
                Duration::ZERO,
                QuotaTrigger::Auto,
                Ok(script(true).into()),
            )
            .await
            .unwrap();
        assert!(!blocked.fetched && blocked.written.is_empty());
        assert_eq!(fetcher.calls(), 0);
        assert!(!store.contains(&key));

        let manual = fetcher
            .request(
                &store,
                true,
                &official,
                Duration::ZERO,
                QuotaTrigger::Manual,
                Ok(script(true).into()),
            )
            .await
            .unwrap();
        assert!(manual.fetched);
        assert_eq!(fetcher.calls(), 1);
    }

    fn official_key_of_client() -> QuotaSourceKey {
        QuotaSourceKey::client_login(AppType::Claude)
    }

    /// 取数以报错告终：按报错带的类别记。只有传输层失败是瞬时——旧数据留着，报错原样
    /// 往上传（界面以 reject 保留上次的结果）。没有账号、登录过期、配置错误是确定性的：
    /// 覆盖旧数据，以 `Ok` 返回仓库里那份带类别的失败占位（界面和托盘一起收掉旧额度）。
    #[tokio::test]
    async fn fetch_errors_are_recorded_under_their_own_kind() {
        use QuotaFailureKind::*;
        let cases: Vec<(&str, QuotaFetchError, QuotaFailureKind)> = vec![
            (
                "网络错误",
                QuotaFetchError::transient("Network error: timed out"),
                Transient,
            ),
            (
                "授权中心里没有这个号",
                QuotaFetchError::no_credentials("account not found"),
                NoCredentials,
            ),
            (
                "上游 401",
                QuotaFetchError::login_expired("HTTP 401"),
                LoginExpired,
            ),
            (
                "供应商不存在",
                QuotaFetchError::config("provider not found"),
                ConfigError,
            ),
            (
                "程序内部的问题",
                QuotaFetchError::config("Codex OAuth state is unavailable"),
                ConfigError,
            ),
        ];
        let workbuddy = QuotaSourceKey::account(QuotaAccountService::Workbuddy, "wb");
        let codebuddy = QuotaSourceKey::account(QuotaAccountService::Codebuddy, "cb");
        for key in [third_party(), official(), workbuddy, codebuddy] {
            for (name, error, kind) in &cases {
                let store = QuotaStore::new();
                let fetcher = Fetcher::new();
                if let Some(good) = good_of(key.shape()) {
                    store.put(key.clone(), good);
                }

                let outcome = fetcher
                    .run(
                        &store,
                        false,
                        &key,
                        Duration::ZERO,
                        QuotaTrigger::Manual,
                        Err(error.clone()),
                    )
                    .await;
                let entry = store.get(&key).unwrap();
                assert_eq!(entry.failure(), Some(*kind), "{name}");

                if *kind == Transient {
                    assert_eq!(&outcome.unwrap_err(), error, "{name}：报错原样往上传");
                    if good_of(key.shape()).is_some() {
                        assert!(entry.raw().success(), "{name}：旧数据留着");
                    }
                    continue;
                }
                let refreshed =
                    outcome.unwrap_or_else(|e| panic!("{name}：确定性失败不走 Err: {e}"));
                assert!(refreshed.fetched && !refreshed.absent, "{name}");
                assert_eq!(refreshed.written, vec![key.clone()], "{name}：照常发事件");
                assert!(!refreshed.raw.success(), "{name}");
                assert_eq!(refreshed.raw.shape(), key.shape(), "{name}");
                assert!(
                    refreshed.raw.to_json().to_string().contains(&error.message),
                    "{name}：报错文案在结果里"
                );
                assert!(!entry.raw().success(), "{name}：旧数据被覆盖");
                // WorkBuddy 的结果只分「没登录」和「没查成」，类别记在条目上
                if key.shape() != QuotaShape::Workbuddy {
                    assert_eq!(classify(&refreshed.raw), Some(*kind), "{name}");
                    assert_eq!(classify(entry.raw()), Some(*kind), "{name}");
                }
            }
        }
    }

    /// 这种形状的一份成功结果（WorkBuddy、CodeBuddy 的测试里不造）。
    fn good_of(shape: QuotaShape) -> Option<QuotaRaw> {
        match shape {
            QuotaShape::Script => Some(script(true).into()),
            QuotaShape::Subscription => Some(good("cached").into()),
            QuotaShape::Copilot => Some(copilot(180).into()),
            QuotaShape::Codebuddy | QuotaShape::Workbuddy => None,
        }
    }

    /// 没取数（被策略拦下、复用）时给出的结果：仓库里没有这个键是空结果并标明 `absent`；
    /// 条目在、但上一次成功已经过了展示窗口（或从没成功过）时是一份失败结果，不是空结果
    /// ——不然卡片的额度区整块消失、没有失败提示。
    #[test]
    fn existing_snapshot_is_a_failure_once_the_last_good_data_has_expired() {
        let now = now_millis();
        for key in [third_party(), official(), copilot_account()] {
            let good = good_of(key.shape()).unwrap();
            let store = QuotaStore::new();

            let nothing = Refreshed::existing(&store, &key);
            assert!(nothing.absent && !nothing.fetched);
            assert!(!nothing.raw.success());

            // 刚成功过，又瞬时失败：窗口内照常给上一次成功的
            store.put_at(key.clone(), good.clone(), now - 60_000);
            store.put_error_at(key.clone(), &QuotaFetchError::transient("timed out"), now);
            let kept = Refreshed::existing(&store, &key);
            assert!(!kept.absent);
            assert!(kept.raw.success(), "{key:?}");

            // 上一次成功已经过了展示窗口
            store.invalidate(&key);
            store.put_at(key.clone(), good, now - KEEP_LAST_GOOD_MS - 1);
            store.put_error_at(key.clone(), &QuotaFetchError::transient("timed out"), now);
            assert!(store
                .with_entry(&key, |entry| entry.shown().is_none())
                .unwrap());
            let expired = Refreshed::existing(&store, &key);
            assert!(!expired.absent, "条目还在：不是「没查过」");
            assert!(!expired.raw.success(), "{key:?}");
            assert_eq!(expired.raw.shape(), key.shape());
            assert_eq!(classify(&expired.raw), Some(QuotaFailureKind::Transient));

            // 从没成功过，一上来就连不上：给那次失败本身（带着报错文案）
            store.invalidate(&key);
            store.put_error_at(key.clone(), &QuotaFetchError::transient("dns failure"), now);
            let never = Refreshed::existing(&store, &key);
            assert!(!never.absent && !never.raw.success());
            assert_eq!(classify(&never.raw), Some(QuotaFailureKind::Transient));
            assert!(never.raw.to_json().to_string().contains("dns failure"));
        }
    }

    /// 只手动查询额度：展示为脚本、但脚本查询路径打的是官方账号接口的卡（第三方卡上存着
    /// 开着的官方订阅模板），主窗口的自动轮询不发请求——没有快照时标明「没查过」，
    /// 有快照时照常给；用户点刷新照查。普通第三方脚本卡照常自动查。
    #[tokio::test]
    async fn manual_only_stops_auto_polling_of_script_cards_that_query_official_apis() {
        use crate::provider::Provider;
        use crate::services::quota::{resolve, QuotaDisplay, QuotaRuntime};
        use serde_json::json;

        let card = |template: &str| -> Provider {
            serde_json::from_value(json!({
                "id": "relay",
                "name": "Relay",
                "category": "third_party",
                "settingsConfig": {
                    "env": { "ANTHROPIC_BASE_URL": "https://relay.example.test" },
                },
                "meta": { "usage_script": {
                    "enabled": true,
                    "language": "javascript",
                    "code": "",
                    "templateType": template,
                } },
            }))
            .expect("provider fixture")
        };
        let request_of = |template: &str| {
            let source = resolve(&AppType::Claude, &card(template), &QuotaRuntime::default())
                .expect("card queries its usage");
            assert!(
                matches!(source.display, QuotaDisplay::Script { .. }),
                "{template}：界面按脚本额度画"
            );
            let request = source.request().expect("stored by provider");
            assert_eq!(request.key, third_party());
            (request, source.queries_official_api())
        };

        {
            let template = "official_subscription";
            let (request, official_api) = request_of(template);
            assert!(official_api, "{template}");
            let store = QuotaStore::new();
            let fetcher = Fetcher::new();
            let poll = |trigger| {
                fetcher.request(
                    &store,
                    true,
                    &request,
                    Duration::ZERO,
                    trigger,
                    Ok(script(true).into()),
                )
            };

            let idle = poll(QuotaTrigger::Auto).await.unwrap();
            assert!(!idle.fetched && idle.absent, "{template}：没查过");
            assert_eq!(fetcher.calls(), 0, "{template}：自动轮询不发官方请求");

            let manual = poll(QuotaTrigger::Manual).await.unwrap();
            assert!(manual.fetched && manual.raw.success(), "{template}");
            assert_eq!(fetcher.calls(), 1);

            let shown = poll(QuotaTrigger::Auto).await.unwrap();
            assert!(!shown.fetched && !shown.absent, "{template}");
            assert!(shown.raw.success(), "{template}：已有结果照常显示");
            assert_eq!(fetcher.calls(), 1);

            // 没开「只手动查询」：照常自动查
            let fetched = fetcher
                .request(
                    &store,
                    false,
                    &request,
                    Duration::ZERO,
                    QuotaTrigger::Auto,
                    Ok(script(true).into()),
                )
                .await
                .unwrap();
            assert!(fetched.fetched);
        }

        // 第三方余额 / 自定义脚本不是官方账号：只手动查询不拦它
        for template in ["balance", "custom"] {
            let (request, official_api) = request_of(template);
            assert!(!official_api, "{template}");
            let store = QuotaStore::new();
            let fetcher = Fetcher::new();
            let polled = fetcher
                .request(
                    &store,
                    true,
                    &request,
                    Duration::ZERO,
                    QuotaTrigger::Auto,
                    Ok(script(true).into()),
                )
                .await
                .unwrap();
            assert!(polled.fetched && !polled.absent, "{template}");
            assert_eq!(fetcher.calls(), 1, "{template}");
        }
    }

    /// 「这个号现在查不了」的结果从不复用：它变成当前登录的号之后，下一次就要真的去查。
    #[tokio::test]
    async fn unavailable_snapshots_are_never_reused() {
        let store = QuotaStore::new();
        let fetcher = Fetcher::new();
        let key = QuotaSourceKey::account(QuotaAccountService::Agy, "alice");
        store.put(key.clone(), good("last").unavailable());
        assert!(!is_fresh(
            &store.get(&key).unwrap(),
            5 * MINUTE,
            false,
            now_millis()
        ));

        let refreshed = fetcher
            .run(
                &store,
                false,
                &key,
                5 * MINUTE,
                QuotaTrigger::Auto,
                Ok(good("live").into()),
            )
            .await
            .unwrap();
        assert!(refreshed.fetched);
        assert_eq!(plan_of(&refreshed.raw), Some("live"));
    }

    /// 失败不覆盖成功数据的时间戳：瞬时失败（结果或报错）只推进尝试时间，成功数据和它的
    /// 时间都留着；命令拿到的是这次的失败（界面自己决定要不要继续显示上一次的）。
    #[tokio::test]
    async fn transient_failures_record_the_attempt_without_touching_the_good_data() {
        let store = QuotaStore::new();
        let fetcher = Fetcher::new();
        let key = third_party();
        let now = now_millis();
        let success_at = now - 60_000;
        store.put_at(key.clone(), script(true).into(), success_at);

        let mut busy = script(false);
        busy.failure_kind = Some(QuotaFailureKind::Transient);
        let refreshed = fetcher
            .run(
                &store,
                false,
                &key,
                Duration::ZERO,
                QuotaTrigger::Auto,
                Ok(busy.into()),
            )
            .await
            .unwrap();
        assert!(refreshed.fetched);
        assert!(!refreshed.raw.success(), "返回的是这次的失败");
        let entry = store.get(&key).unwrap();
        assert_eq!(entry.failure(), Some(QuotaFailureKind::Transient));
        assert_eq!(entry.last_success_at(), Some(success_at));
        assert!(entry.last_attempt_at() >= now);
        assert!(entry.raw().success(), "仓库里留着上一次成功的数据");

        // 取数报错：同样只记一次尝试，报错原样往上传
        let error = fetcher
            .run(
                &store,
                false,
                &key,
                Duration::ZERO,
                QuotaTrigger::Manual,
                Err(QuotaFetchError::transient("Network error: timed out")),
            )
            .await
            .unwrap_err();
        assert_eq!(
            error,
            QuotaFetchError::transient("Network error: timed out")
        );
        let entry = store.get(&key).unwrap();
        assert_eq!(entry.failure(), Some(QuotaFailureKind::Transient));
        assert_eq!(entry.last_success_at(), Some(success_at));
        assert!(entry.raw().success());
        assert!(entry.shown_at(success_at + KEEP_LAST_GOOD_MS - 1).is_some());
        assert!(entry.shown_at(success_at + KEEP_LAST_GOOD_MS).is_none());

        // 确定性失败覆盖旧数据
        fetcher
            .run(
                &store,
                false,
                &key,
                Duration::ZERO,
                QuotaTrigger::Manual,
                Ok(script(false).into()),
            )
            .await
            .unwrap();
        let entry = store.get(&key).unwrap();
        assert_eq!(entry.failure(), Some(QuotaFailureKind::ConfigError));
        assert!(!entry.raw().success());
        assert_eq!(entry.last_success_at(), Some(success_at));
    }

    /// 取到的结果带着归好的失败类别返回（随命令、随事件下发给界面）。
    #[tokio::test]
    async fn fetched_results_carry_their_failure_kind() {
        let store = QuotaStore::new();
        let fetcher = Fetcher::new();
        let expired = SubscriptionQuota::error("codex", CredentialStatus::Expired, "x".into());
        let refreshed = fetcher
            .run(
                &store,
                false,
                &official(),
                Duration::ZERO,
                QuotaTrigger::Manual,
                Ok(expired.into()),
            )
            .await
            .unwrap();
        assert_eq!(
            refreshed.raw.as_subscription().unwrap().failure_kind,
            Some(QuotaFailureKind::LoginExpired)
        );
    }

    /// 同一份结果属于几个键（agy 当前登录）：查到了都写；没查到只记在被查的那个键上——
    /// 仓库不替没被问到的键记失败（它下面可能还留着可信的数据）。另一个键在失败复用窗口
    /// 里被问到时不会再起一次 agy：那由 `fetch::AgyLiveFailures` 按登录共用，见
    /// `fetch::tests::keys_of_the_same_login_share_one_failed_live_query`。
    #[tokio::test]
    async fn sibling_keys_get_the_result_only_when_it_succeeded() {
        let requested = QuotaSourceKey::client_login(AppType::Agy);
        let sibling = QuotaSourceKey::account(QuotaAccountService::Agy, "alice");
        let fetch = |raw: SubscriptionQuota| {
            let sibling = sibling.clone();
            move || async move {
                Ok(Fetched {
                    also: vec![sibling],
                    ..Fetched::from(raw)
                })
            }
        };

        let store = QuotaStore::new();
        let refreshed = refresh_with(
            &store,
            false,
            &QuotaRequest::new(requested.clone()),
            Duration::ZERO,
            QuotaTrigger::Manual,
            None,
            fetch(good("pro")),
        )
        .await
        .unwrap();
        assert_eq!(refreshed.written, vec![requested.clone(), sibling.clone()]);
        assert!(store.contains(&sibling));

        let store = QuotaStore::new();
        let refreshed = refresh_with(
            &store,
            false,
            &QuotaRequest::new(requested.clone()),
            Duration::ZERO,
            QuotaTrigger::Manual,
            None,
            fetch(failed(QuotaFailureKind::NoCredentials)),
        )
        .await
        .unwrap();
        assert_eq!(refreshed.written, vec![requested.clone()]);
        assert!(!store.contains(&sibling));
    }

    /// 慢查询串行：同时来的两个请求，后一个排到时前一个刚查完，直接用它的结果。
    #[tokio::test]
    async fn queued_slow_queries_reuse_the_result_fetched_ahead_of_them() {
        let store = QuotaStore::new();
        let gate = tokio::sync::Mutex::new(());
        let calls = AtomicUsize::new(0);
        let key = QuotaSourceKey::client_login(AppType::Agy);
        let request = QuotaRequest::new(key.clone());
        let query = || {
            refresh_with(
                &store,
                false,
                &request,
                Duration::from_secs(20),
                QuotaTrigger::Auto,
                Some(&gate),
                || async {
                    calls.fetch_add(1, Ordering::SeqCst);
                    tokio::task::yield_now().await;
                    Ok(Fetched::from(good("pro")))
                },
            )
        };
        let (first, second) = tokio::join!(query(), query());
        let (first, second) = (first.unwrap(), second.unwrap());
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert!(first.fetched != second.fetched, "只有一个真的去查了");
        assert_eq!(plan_of(&first.raw), Some("pro"));
        assert_eq!(plan_of(&second.raw), Some("pro"));

        // 强制刷新不吃前一个的结果，但仍然排队
        let forced = refresh_with(
            &store,
            false,
            &request,
            Duration::ZERO,
            QuotaTrigger::Manual,
            Some(&gate),
            || async {
                calls.fetch_add(1, Ordering::SeqCst);
                Ok(Fetched::from(good("pro")))
            },
        )
        .await
        .unwrap();
        assert!(forced.fetched);
        assert_eq!(calls.load(Ordering::SeqCst), 2);
    }

    fn agy_quota(utilization: f64) -> SubscriptionQuota {
        let mut quota = good("agy");
        quota.tiers = vec![crate::services::subscription::QuotaTier {
            name: "agy_gemini_five_hour".to_string(),
            utilization,
            resets_at: None,
            used_value_usd: None,
            max_value_usd: None,
        }];
        quota
    }

    fn utilization_of(raw: &QuotaRaw) -> Option<f64> {
        Some(raw.as_subscription()?.tiers.first()?.utilization)
    }

    /// Antigravity 的 `/usage` 超时（取数报错、没有结果）和别的失败一样只挡 20 秒：这段
    /// 时间里排队的、托盘悬停的请求不再起 agy；过了 20 秒就重查，托盘的 5 分钟窗口也不例外。
    /// 查到之后在窗口内复用。（上游 #10232 的 `LAST_LIVE_QUERY` 缓存在这里由仓库承担。）
    #[tokio::test]
    async fn agy_timeouts_are_reused_for_twenty_seconds_even_within_the_tray_window() {
        let store = QuotaStore::new();
        let fetcher = Fetcher::new();
        let key = QuotaSourceKey::account(QuotaAccountService::Agy, "alice");
        let tray = auto_max_age(&key);
        assert_eq!(tray, Duration::from_secs(300));
        let timeout = "Antigravity quota query timed out";
        let auto = |result| fetcher.run(&store, false, &key, tray, QuotaTrigger::Auto, result);

        // 1. 超时在 20 秒内复用：不再起 agy，给出的还是那次超时
        let first = auto(Err(QuotaFetchError::transient(timeout))).await;
        assert_eq!(first.unwrap_err().message, timeout);
        assert_eq!(fetcher.calls(), 1);

        let cached_fail = auto(Ok(agy_quota(50.0).into())).await.unwrap();
        assert!(!cached_fail.fetched && !cached_fail.raw.success());
        assert_eq!(
            classify(&cached_fail.raw),
            Some(QuotaFailureKind::Transient)
        );
        assert_eq!(
            cached_fail.raw.as_subscription().unwrap().error.as_deref(),
            Some(timeout)
        );
        assert_eq!(fetcher.calls(), 1);

        // 2. 过了 20 秒失败过期（托盘窗口是 300 秒也一样），重新查
        store.put_error_at(
            key.clone(),
            &QuotaFetchError::transient(timeout),
            now_millis() - 25_000,
        );
        let retried_fail = auto(Ok(SubscriptionQuota::error(
            "agy",
            CredentialStatus::Valid,
            "failed".into(),
        )
        .into()))
        .await
        .unwrap();
        assert!(retried_fail.fetched && !retried_fail.raw.success());
        assert_eq!(fetcher.calls(), 2);

        // 3. 查成功的写进仓库，25 秒后仍在 300 秒的复用窗口内
        store.put_at(
            key.clone(),
            SubscriptionQuota::error("agy", CredentialStatus::Valid, "failed".into()).into(),
            now_millis() - 25_000,
        );
        let ok = auto(Ok(agy_quota(35.0).into())).await.unwrap();
        assert!(ok.fetched && ok.raw.success());
        assert_eq!(fetcher.calls(), 3);

        store.put_at(key.clone(), agy_quota(35.0).into(), now_millis() - 25_000);
        let cached = auto(Ok(agy_quota(99.0).into())).await.unwrap();
        assert!(!cached.fetched);
        assert_eq!(utilization_of(&cached.raw), Some(35.0));
        assert_eq!(fetcher.calls(), 3);
    }

    /// 手动刷新（上游 #10101 的 `force`）跳过仓库里刚记下的失败和成功，自动触发照常复用。
    #[tokio::test]
    async fn agy_manual_refresh_bypasses_cached_failure_and_success_while_auto_reuses() {
        let store = QuotaStore::new();
        let fetcher = Fetcher::new();
        let key = QuotaSourceKey::account(QuotaAccountService::Agy, "alice");
        let tray = auto_max_age(&key);
        let run = |trigger, result| {
            let max_age = match trigger {
                QuotaTrigger::Manual => Duration::ZERO,
                QuotaTrigger::Auto => tray,
            };
            fetcher.run(&store, false, &key, max_age, trigger, result)
        };

        // 1. 记下一次失败
        let fail = run(
            QuotaTrigger::Auto,
            Ok(SubscriptionQuota::not_found("agy").into()),
        )
        .await
        .unwrap();
        assert!(!fail.raw.success());
        assert_eq!(fetcher.calls(), 1);

        // 自动触发在 20 秒内仍复用失败
        let reused_fail = run(QuotaTrigger::Auto, Ok(agy_quota(10.0).into()))
            .await
            .unwrap();
        assert!(!reused_fail.raw.success());
        assert_eq!(fetcher.calls(), 1);

        // 手动刷新跳过失败，并把最新的成功结果写回仓库
        let forced_ok = run(QuotaTrigger::Manual, Ok(agy_quota(20.0).into()))
            .await
            .unwrap();
        assert!(forced_ok.fetched && forced_ok.raw.success());
        assert_eq!(utilization_of(&forced_ok.raw), Some(20.0));
        assert_eq!(forced_ok.written, vec![key.clone()]);
        assert_eq!(fetcher.calls(), 2);

        // 自动触发复用刚写回的成功结果
        let reused_ok = run(QuotaTrigger::Auto, Ok(agy_quota(80.0).into()))
            .await
            .unwrap();
        assert_eq!(utilization_of(&reused_ok.raw), Some(20.0));
        assert!(!reused_ok.fetched && reused_ok.written.is_empty());
        assert_eq!(fetcher.calls(), 2);

        // 手动刷新同样跳过成功的结果
        let forced_refresh = run(QuotaTrigger::Manual, Ok(agy_quota(45.0).into()))
            .await
            .unwrap();
        assert_eq!(utilization_of(&forced_refresh.raw), Some(45.0));
        assert!(forced_refresh.fetched);
        assert_eq!(fetcher.calls(), 3);
    }

    /// 时效只看是谁发起的和这个来源的间隔，不看是哪个展示面来问的：用户点的刷新一律为零；
    /// 自动的是这个来源的间隔（没有哪种来源有自己的窗口）；点名要重查的为零。
    #[test]
    fn max_age_is_the_source_interval_for_auto_and_zero_for_manual() {
        let account = |service| QuotaSourceKey::account(service, "a");
        let shared = account(QuotaAccountService::Codex);
        let intervals = SourceIntervals::fixed(5, [(shared.clone(), 2)]);
        for key in [
            QuotaSourceKey::client_login(AppType::Claude),
            QuotaSourceKey::client_login(AppType::Agy),
            account(QuotaAccountService::Agy),
            account(QuotaAccountService::Claude),
            account(QuotaAccountService::Copilot),
            account(QuotaAccountService::Codebuddy),
            account(QuotaAccountService::Workbuddy),
            third_party(),
        ] {
            let request = QuotaRequest::new(key.clone());
            assert_eq!(
                max_age_for(&request, QuotaTrigger::Auto, Some(&intervals)),
                Duration::from_secs(300),
                "{key:?}"
            );
            assert_eq!(
                max_age_for(&request, QuotaTrigger::Manual, Some(&intervals)),
                Duration::ZERO,
                "{key:?}"
            );
            assert_eq!(
                max_age_for(
                    &request.clone().force(),
                    QuotaTrigger::Auto,
                    Some(&intervals)
                ),
                Duration::ZERO
            );
        }
        let request = QuotaRequest::new(shared);
        assert_eq!(
            max_age_for(&request, QuotaTrigger::Auto, Some(&intervals)),
            Duration::from_secs(120)
        );
    }

    /// 自动发起的请求在来源的间隔内不取数，不论谁来问、问几次（卡片挂载、定时、授权中心
    /// 的账号行、托盘悬停、托盘面板都是同一个入口、同一个时效）；过了间隔才取；用户点的
    /// 刷新每次都取。「只手动查询额度」下自动的从不取数，过了间隔也一样。
    #[tokio::test]
    async fn auto_requests_never_fetch_more_often_than_the_source_interval() {
        let key = official();
        let intervals = SourceIntervals::fixed(5, [(key.clone(), 2)]);
        let request = QuotaRequest::new(key.clone());
        let max_age = |trigger| max_age_for(&request, trigger, Some(&intervals));
        let store = QuotaStore::new();
        let fetcher = Fetcher::new();
        let ask = |manual_only: bool, trigger: QuotaTrigger| {
            let (store, fetcher, key) = (&store, &fetcher, &key);
            let max_age = max_age(trigger);
            async move {
                fetcher
                    .run(
                        store,
                        manual_only,
                        key,
                        max_age,
                        trigger,
                        Ok(good("pro").into()),
                    )
                    .await
                    .unwrap()
            }
        };

        // 没查过：第一次问就取
        assert!(ask(false, QuotaTrigger::Auto).await.fetched);
        // 间隔内问得再勤也只给仓库里的
        for _ in 0..20 {
            assert!(!ask(false, QuotaTrigger::Auto).await.fetched);
        }
        assert_eq!(fetcher.calls(), 1);
        // 用户点的刷新不看间隔
        assert!(ask(false, QuotaTrigger::Manual).await.fetched);
        assert_eq!(fetcher.calls(), 2);

        // 差一点到间隔：还不取；过了间隔：取
        let now = now_millis();
        store.put_at(key.clone(), good("pro").into(), now - 119_000);
        assert!(!ask(false, QuotaTrigger::Auto).await.fetched);
        store.put_at(key.clone(), good("pro").into(), now - 121_000);
        assert!(ask(false, QuotaTrigger::Auto).await.fetched);
        assert_eq!(fetcher.calls(), 3);

        // 「只手动查询额度」：自动的过了间隔也不取，手动照取
        store.put_at(key.clone(), good("pro").into(), now - 3_600_000);
        for _ in 0..5 {
            assert!(!ask(true, QuotaTrigger::Auto).await.fetched);
        }
        assert_eq!(fetcher.calls(), 3);
        assert!(ask(true, QuotaTrigger::Manual).await.fetched);
        assert_eq!(fetcher.calls(), 4);
    }

    #[test]
    fn read_returns_the_snapshot_without_fetching() {
        let store = QuotaStore::new();
        let key = official();
        assert!(read(&store, &key).is_none());
        store.put(key.clone(), good("cached"));
        let entry = read(&store, &key).unwrap();
        assert_eq!(plan_of(entry.raw()), Some("cached"));
    }

    /// 命令给界面的是仓库里的展示模型：复用的 WorkBuddy 快照被改成「不是当前登录」之后，
    /// 模型里也是（之前只改了刷新返回的那份结果，模型仍说它是当前登录、查得了）。
    #[test]
    fn a_reused_workbuddy_snapshot_marked_not_current_shows_in_the_view() {
        use crate::services::quota::{QuotaUnavailableReason, QuotaViewStatus};
        use crate::services::workbuddy_account::WorkBuddyQuota;

        let key = QuotaSourceKey::account(QuotaAccountService::Workbuddy, "u-1");
        let store = QuotaStore::new();
        let snapshot = serde_json::from_value(serde_json::json!({
            "planName": "Pro", "isPaid": true, "total": 10.0, "remaining": 4.0,
            "used": 6.0, "queriedAt": 1
        }))
        .expect("snapshot fixture");
        store.put(
            key.clone(),
            WorkBuddyQuota {
                snapshot: Some(snapshot),
                current: true,
                unavailable: None,
                error: None,
            },
        );
        let view = view_for_key(&store, &key).unwrap();
        assert_eq!((view.current_login, view.unavailable), (Some(true), None));

        assert!(store.mark_workbuddy_not_current(&key));
        let view = view_for_key(&store, &key).unwrap();
        assert_eq!(view.status, QuotaViewStatus::Lines, "数据照常显示");
        assert_eq!(view.current_login, Some(false));
        assert_eq!(view.unavailable, Some(QuotaUnavailableReason::NotCurrent));
        // 「现在查不了」的条目从不算新：下一次刷新照常去问（非当前号不连 WorkBuddy）
        let entry = read(&store, &key).unwrap();
        assert!(!is_fresh(&entry, MINUTE, true, entry.last_attempt_at()));
    }

    /// 「这个号最后一次查到的」只读仓库：最近一次查成了就是它；Antigravity、WorkBuddy 的
    /// 账号在之后一次没查成（确定性失败、传输层报错）把数据换掉时，之前查到的那份还给得
    /// 出，失败的记录也留着；别的来源没查成就没有。
    #[test]
    fn last_known_survives_a_failed_query_for_accounts_only_the_current_login_can_query() {
        let plan = |store: &QuotaStore, key: &QuotaSourceKey| {
            store
                .last_known(key)
                .as_ref()
                .and_then(|raw| plan_of(raw).map(str::to_string))
        };
        let agy = QuotaSourceKey::account(QuotaAccountService::Agy, "alice");
        let store = QuotaStore::new();
        assert!(store.last_known(&agy).is_none());

        store.put(agy.clone(), good("live"));
        assert_eq!(plan(&store, &agy).as_deref(), Some("live"));

        // 确定性失败换掉了数据：之前那份还在，条目本身是这次失败
        store.put_error(agy.clone(), &QuotaFetchError::config("agy not installed"));
        let entry = read(&store, &agy).unwrap();
        assert_eq!(entry.failure(), Some(QuotaFailureKind::ConfigError));
        assert!(!entry.raw().success());
        assert_eq!(plan(&store, &agy).as_deref(), Some("live"));
        // 再失败一次（这次是带着结果的失败）也不丢
        store.put(agy.clone(), failed(QuotaFailureKind::ConfigError));
        assert_eq!(plan(&store, &agy).as_deref(), Some("live"));
        // 查成了：就是新的那份，不再另外留
        store.put(agy.clone(), good("newer"));
        assert_eq!(plan(&store, &agy).as_deref(), Some("newer"));

        // 别的来源每个号都能实时查，没查成就没有「上一次的」
        let codex = QuotaSourceKey::account(QuotaAccountService::Codex, "alice");
        store.put(codex.clone(), good("live"));
        store.put_error(codex.clone(), &QuotaFetchError::config("signed out"));
        assert!(store.last_known(&codex).is_none());
    }

    /// 上游 #10259：Enterprise Gateway 在用（或这个号不是 agy 当前登录）时不起 agy，取数
    /// 那一步只给仓库里它上一次查到的（`fetch_agy` 对 `AgyQuota::LastKnown` 的处理）。这里
    /// 把那一步照样做一遍，走完 取数 → 仓库 → 展示模型：
    /// - 从没查到过：不显示，类别是「现在查不了」——不是查询失败，也不是「没有凭据」；
    ///   这份结果从不算新，下一次自动问照样再问一遍（成了当前号就能真的查到）；
    /// - 查到过：照画上一次的数字，标着是留着的旧结果。
    #[tokio::test]
    async fn agy_last_known_goes_through_the_store_into_the_view() {
        use crate::commands::AgyQuota;
        use crate::services::quota::QuotaViewStatus::{Hidden, Lines};
        use crate::services::subscription::QuotaTier;

        let store: &'static QuotaStore = Box::leak(Box::new(QuotaStore::new()));
        // 不能切号的平台按客户端登录的键存：和刷新入口用同一个键
        let key = normalized(QuotaRequest::new(QuotaSourceKey::account(
            QuotaAccountService::Agy,
            "alice",
        )))
        .key;
        let fetches = AtomicUsize::new(0);
        let ask = |live: Option<SubscriptionQuota>, max_age: Duration| {
            let (key, fetches) = (key.clone(), &fetches);
            async move {
                // `fetch_agy`：实时查到的原样给；查不了的给仓库里上一次查到的
                let quota = live.unwrap_or_else(|| {
                    AgyQuota::last_known(
                        store.last_known(&key).and_then(QuotaRaw::into_subscription),
                    )
                });
                refresh_view_with(store, QuotaRequest::new(key), false, |request| async move {
                    refresh_with(
                        store,
                        false,
                        &request,
                        max_age,
                        QuotaTrigger::Auto,
                        None,
                        || async move {
                            fetches.fetch_add(1, Ordering::SeqCst);
                            Ok::<_, QuotaFetchError>(Fetched::from(QuotaRaw::from(quota)))
                        },
                    )
                    .await
                })
                .await
                .unwrap()
                .expect("the refresh wrote an entry")
            }
        };
        let kind = |view: &QuotaPresentation| view.failure.as_ref().map(|failure| failure.kind);

        // 没查到过
        let never = ask(None, 5 * MINUTE).await;
        assert_eq!(never.status, Hidden);
        assert_eq!(kind(&never), Some(QuotaFailureKind::Unavailable));
        assert!(never.lines.is_empty());
        // 还在间隔内，也再问一遍
        let again = ask(None, 5 * MINUTE).await;
        assert_eq!(again.status, Hidden);
        assert_eq!(fetches.load(Ordering::SeqCst), 2, "「现在查不了」从不算新");

        // 成了当前号、实时查到了
        let mut live = good("pro");
        live.tiers = vec![QuotaTier {
            name: crate::services::subscription_agy::TIER_AGY_GEMINI_FIVE_HOUR.to_string(),
            utilization: 35.0,
            resets_at: None,
            used_value_usd: None,
            max_value_usd: None,
        }];
        let fresh = ask(Some(live), 5 * MINUTE).await;
        assert_eq!(fresh.status, Lines);
        assert_eq!(kind(&fresh), None);
        assert_eq!(fresh.lines.len(), 1);

        // 又查不了了（网关开了 / 切走了）：画的还是那份数字
        // （刚查到的那份还在间隔内，这里按间隔已过来问）
        let kept = ask(None, Duration::ZERO).await;
        assert_eq!(kept.status, Lines);
        assert_eq!(kind(&kept), Some(QuotaFailureKind::Unavailable));
        assert!(kept.stale);
        assert_eq!(kept.lines[0].left_rank(), fresh.lines[0].left_rank());
        assert_eq!(fetches.load(Ordering::SeqCst), 4);
    }

    /// `get_quota_view` 的核心：替一张卡刷新一次再读展示模型，和别的额度命令守同样的规矩。
    /// - 自动触发、开了「只手动查询额度」：官方来源不取数，给仓库里现有的（没有就是空）；
    ///   第三方脚本照查；手动照查；
    /// - 确定性失败以 `Ok` 返回，展示模型是失败 / 不显示；
    /// - 瞬时的传输层失败是 `Err`，仓库里上一次的结果不动，只读再读一次就是它；
    /// - 只读时不取数。
    #[tokio::test]
    async fn refresh_view_follows_the_refresh_policies_and_reads_the_refreshed_key() {
        use crate::services::subscription::QuotaTier;
        let tiers = |used: f64| {
            let mut quota = good("pro");
            quota.tiers = vec![QuotaTier {
                name: crate::services::subscription::TIER_FIVE_HOUR.to_string(),
                utilization: used,
                resets_at: None,
                used_value_usd: None,
                max_value_usd: None,
            }];
            quota
        };
        let fetches = AtomicUsize::new(0);
        // 一次刷新：`outcome` 是取数函数这次的结果
        let view = |store: &'static QuotaStore,
                    key: QuotaSourceKey,
                    manual_only: bool,
                    trigger: QuotaTrigger,
                    read_only: bool,
                    outcome: Result<QuotaRaw, QuotaFetchError>| {
            let fetches = &fetches;
            async move {
                refresh_view_with(
                    store,
                    QuotaRequest::new(key),
                    read_only,
                    |request| async move {
                        // 这个来源还没查过、或上一次已经过了间隔：自动的也取数
                        let max_age = Duration::ZERO;
                        refresh_with(
                            store,
                            manual_only,
                            &request,
                            max_age,
                            trigger,
                            None,
                            || async move {
                                fetches.fetch_add(1, Ordering::SeqCst);
                                outcome.map(Fetched::from)
                            },
                        )
                        .await
                    },
                )
                .await
            }
        };
        let fresh = || -> &'static QuotaStore { Box::leak(Box::new(QuotaStore::new())) };
        let left = |view: &QuotaPresentation| view.lines[0].left_rank();
        use crate::services::quota::QuotaViewStatus::{Failed, Hidden, Lines};

        // 「只手动查询额度」：自动触发的官方来源不取数
        let store = fresh();
        let blocked = view(
            store,
            official(),
            true,
            QuotaTrigger::Auto,
            false,
            Ok(tiers(10.0).into()),
        )
        .await
        .unwrap();
        assert!(blocked.is_none(), "没查过：没有展示模型");
        assert_eq!(fetches.load(Ordering::SeqCst), 0);
        // 手动照查
        let manual = view(
            store,
            official(),
            true,
            QuotaTrigger::Manual,
            false,
            Ok(tiers(10.0).into()),
        )
        .await
        .unwrap()
        .expect("fetched");
        assert_eq!((manual.status, left(&manual)), (Lines, 90.0));
        assert_eq!(fetches.load(Ordering::SeqCst), 1);
        // 之后自动触发仍不取数，给现有的
        let kept = view(
            store,
            official(),
            true,
            QuotaTrigger::Auto,
            false,
            Ok(tiers(50.0).into()),
        )
        .await
        .unwrap()
        .expect("existing snapshot");
        assert_eq!(left(&kept), 90.0);
        assert_eq!(fetches.load(Ordering::SeqCst), 1);
        // 第三方脚本不受这个开关约束
        let script_ok = UsageResult {
            failure_kind: None,
            success: true,
            data: Some(vec![crate::provider::UsageData {
                plan_name: None,
                extra: None,
                is_valid: Some(true),
                invalid_message: None,
                total: None,
                used: None,
                remaining: Some(5.0),
                unit: None,
            }]),
            error: None,
        };
        let relay = view(
            store,
            third_party(),
            true,
            QuotaTrigger::Auto,
            false,
            Ok(script_ok.into()),
        )
        .await
        .unwrap()
        .expect("script fetched");
        assert_eq!(relay.status, Lines);
        assert_eq!(fetches.load(Ordering::SeqCst), 2);

        // 确定性失败：Ok，展示模型按失败 / 不显示
        let store = fresh();
        for (error, status, kind) in [
            (
                QuotaFetchError::login_expired("rejected"),
                Failed,
                QuotaFailureKind::LoginExpired,
            ),
            (
                QuotaFetchError::config("HTTP 403"),
                Failed,
                QuotaFailureKind::ConfigError,
            ),
            (
                QuotaFetchError::no_credentials("no account"),
                Hidden,
                QuotaFailureKind::NoCredentials,
            ),
        ] {
            let message = error.message.clone();
            let failed = view(
                store,
                official(),
                false,
                QuotaTrigger::Manual,
                false,
                Err(error),
            )
            .await
            .expect("deterministic failures are Ok")
            .expect("failure placeholder");
            assert_eq!(failed.status, status, "{kind:?}");
            let failure = failed.failure.expect("failure");
            assert_eq!(failure.kind, kind);
            assert_eq!(failure.message.as_deref(), Some(message.as_str()));
        }
        let failed_result = view(
            store,
            official(),
            false,
            QuotaTrigger::Manual,
            false,
            Ok(failed(QuotaFailureKind::ConfigError).into()),
        )
        .await
        .unwrap()
        .unwrap();
        assert_eq!(failed_result.status, Failed);

        // 瞬时的传输层失败：Err；上一次的结果不动，只读读到的是它（标成上一次的）
        let store = fresh();
        let query = |outcome, read_only| {
            view(
                store,
                official(),
                false,
                QuotaTrigger::Manual,
                read_only,
                outcome,
            )
        };
        query(Ok(tiers(25.0).into()), false).await.unwrap();
        let before = fetches.load(Ordering::SeqCst);
        let error = query(Err(QuotaFetchError::transient("timed out")), false)
            .await
            .expect_err("transient errors are Err");
        assert_eq!(error.kind, QuotaFailureKind::Transient);
        assert_eq!(fetches.load(Ordering::SeqCst), before + 1);
        let read = query(Ok(tiers(99.0).into()), true)
            .await
            .unwrap()
            .expect("last good snapshot");
        assert_eq!((read.status, left(&read), read.stale), (Lines, 75.0, true));
        assert_eq!(fetches.load(Ordering::SeqCst), before + 1, "只读不取数");
        // 从没查过的键只读：没有展示模型
        assert!(view(
            store,
            third_party(),
            false,
            QuotaTrigger::Manual,
            true,
            Ok(tiers(1.0).into())
        )
        .await
        .unwrap()
        .is_none());
    }

    #[test]
    fn trigger_is_read_from_the_command_argument() {
        let parse = |text: &str| serde_json::from_str::<QuotaTrigger>(text).ok();
        assert_eq!(parse("\"auto\""), Some(QuotaTrigger::Auto));
        assert_eq!(parse("\"manual\""), Some(QuotaTrigger::Manual));
        assert_eq!(parse("\"force\""), None);
    }
    /// 授权中心里不是当前登录的 Antigravity 账号只读上一次查到的：仓库里这个键下记着的
    /// 可能是它后来一次没查成的占位，画的仍是那份数据。
    #[test]
    fn last_known_data_is_drawn_whatever_the_store_holds_now() {
        use crate::services::quota::QuotaViewStatus;

        let key = QuotaSourceKey::account(QuotaAccountService::Agy, "acct");
        let mut quota = SubscriptionQuota::not_found("agy");
        quota.credential_status = CredentialStatus::Valid;
        quota.success = true;
        quota.queried_at = Some(1_000);
        quota.tiers = vec![crate::services::subscription::QuotaTier {
            name: crate::services::subscription::TIER_FIVE_HOUR.to_string(),
            utilization: 30.0,
            resets_at: None,
            used_value_usd: None,
            max_value_usd: None,
        }];
        let view =
            view_of_last_known(&key, QuotaRaw::Subscription(quota.unavailable())).expect("drawn");
        assert_eq!(view.status, QuotaViewStatus::Lines);
        assert_eq!(view.lines.len(), 1);
        assert_eq!(view.queried_at, Some(1_000));
        // 不套瞬时失败的展示窗口：切走的号一直显示切走前查到的
        assert_eq!(view.shown_until, None);
    }
    /// 用量配置弹窗「测试」的结果不进仓库，画成什么和它被查到、写进仓库之后一样。
    #[test]
    fn a_previewed_result_is_drawn_like_a_stored_one() {
        use crate::services::quota::QuotaViewStatus;

        let result: UsageResult = serde_json::from_value(serde_json::json!({
            "success": true,
            "data": [
                { "planName": "five_hour", "used": 38.0, "total": 100.0, "unit": "%" },
                { "planName": "Pro", "remaining": 12.5, "unit": "USD" },
            ],
        }))
        .unwrap();
        let view = preview_view(result.clone().into());
        assert_eq!(view.status, QuotaViewStatus::Lines);
        assert_eq!(view.plans.len(), 2);
        assert!(view.failure.is_none() && !view.stale);

        let store = QuotaStore::new();
        let key = QuotaSourceKey::provider(AppType::Codex, "card");
        store.seed(key.clone(), result);
        let stored = view_for_key(&store, &key).unwrap();
        assert_eq!(view.lines, stored.lines);
        assert_eq!(view.plans, stored.plans);

        // 试跑失败：按失败画，带着报错原文
        let failed = preview_view(
            UsageResult {
                failure_kind: None,
                success: false,
                data: None,
                error: Some("boom".to_string()),
            }
            .into(),
        );
        assert_eq!(failed.status, QuotaViewStatus::Failed);
        assert_eq!(failed.failure.unwrap().message.as_deref(), Some("boom"));
    }
}
