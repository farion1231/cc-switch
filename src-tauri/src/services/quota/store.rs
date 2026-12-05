//! 额度快照仓库本体：来源键 → 最近一次查询结果。
//!
//! 仓库在内存里改；带着落盘（[`QuotaStore::open`]）时每次变更之后由后台线程把整份写进
//! 应用配置目录下的文件（见 [`super::persist`]），启动时读回——条目的全部状态（数据、
//! 两个时间戳、失败类别和那次失败的报错）原样往返，所以重启之后新不新、上一次的结果还
//! 展不展示、失败怎么显示都按记下的时间接着算，没有「刚启动」的特殊分支。

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, RwLock};

use serde::{Deserialize, Serialize};

use super::copilot::CopilotQuota;
use super::failure::{classify, QuotaFailureKind, QuotaFetchError, KEEP_LAST_GOOD_MS};
use super::key::{QuotaAccountService, QuotaSourceKey};
use super::persist::{self, Loaded, Writer};
use crate::provider::UsageResult;
use crate::services::codebuddy_account::CodebuddyQuota;
use crate::services::subscription::{CredentialStatus, SubscriptionQuota};
use crate::services::workbuddy_account::{QuotaUnavailable, WorkBuddyQuota};

/// 原始查询结果，现有类型原样保存。条目只活在仓库的 map 里，不为省这点体积再多一次堆分配。
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone)]
pub enum QuotaRaw {
    Subscription(SubscriptionQuota),
    Script(UsageResult),
    /// GitHub Copilot 账号的原始用量（三项额度各带次数）
    Copilot(CopilotQuota),
    /// CodeBuddy 账号的套餐与积分
    Codebuddy(CodebuddyQuota),
    /// WorkBuddy 账号的套餐与积分（带这次没刷新成的原因）
    Workbuddy(WorkBuddyQuota),
}

/// 原始结果是哪种形状。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum QuotaShape {
    Subscription,
    Script,
    Copilot,
    Codebuddy,
    Workbuddy,
}

impl QuotaRaw {
    /// 原始结果自己标的成败（脚本结果、订阅额度的 `success`）；带了失败类别的成功数据
    /// （给的是上次查到的）也算，类别看 [`classify`]。
    pub fn success(&self) -> bool {
        match self {
            Self::Subscription(quota) => quota.success,
            Self::Script(result) => result.success,
            Self::Copilot(quota) => quota.usage.is_some(),
            Self::Codebuddy(quota) => quota.success,
            Self::Workbuddy(quota) => quota.snapshot.is_some(),
        }
    }

    pub fn shape(&self) -> QuotaShape {
        match self {
            Self::Subscription(_) => QuotaShape::Subscription,
            Self::Script(_) => QuotaShape::Script,
            Self::Copilot(_) => QuotaShape::Copilot,
            Self::Codebuddy(_) => QuotaShape::Codebuddy,
            Self::Workbuddy(_) => QuotaShape::Workbuddy,
        }
    }

    /// WorkBuddy 的结果里带着「是不是当前登录」，那是查的时候盖的：之后换了号，还标着
    /// 当前登录的改成「不是当前登录、现在查不了」，数据留着。返回改没改。
    pub(super) fn workbuddy_no_longer_current(&mut self) -> bool {
        match self {
            Self::Workbuddy(quota) if quota.current => {
                quota.current = false;
                quota.unavailable = Some(QuotaUnavailable::NotCurrent);
                true
            }
            _ => false,
        }
    }

    pub fn as_subscription(&self) -> Option<&SubscriptionQuota> {
        match self {
            Self::Subscription(quota) => Some(quota),
            _ => None,
        }
    }

    pub fn as_script(&self) -> Option<&UsageResult> {
        match self {
            Self::Script(result) => Some(result),
            _ => None,
        }
    }

    /// 把归好的失败类别写回结果里，随结果下发给界面（WorkBuddy 的结果自己带着原因）。
    pub fn stamped(mut self) -> Self {
        let kind = classify(&self);
        match &mut self {
            Self::Subscription(quota) => quota.failure_kind = kind,
            Self::Script(result) => result.failure_kind = kind,
            Self::Copilot(quota) => quota.failure_kind = kind,
            Self::Codebuddy(quota) => quota.failure_kind = kind,
            Self::Workbuddy(_) => {}
        }
        self
    }

    pub fn into_subscription(self) -> Option<SubscriptionQuota> {
        match self {
            Self::Subscription(quota) => Some(quota),
            _ => None,
        }
    }

    /// 原始结果的 JSON（取数处给的那种形状）：测试和夹具用，界面拿到的是展示模型。
    #[cfg(test)]
    pub fn to_json(&self) -> serde_json::Value {
        let json = match self {
            Self::Subscription(quota) => serde_json::to_value(quota),
            Self::Script(result) => serde_json::to_value(result),
            Self::Copilot(quota) => serde_json::to_value(quota),
            Self::Codebuddy(quota) => serde_json::to_value(quota),
            Self::Workbuddy(quota) => serde_json::to_value(quota),
        };
        json.unwrap_or(serde_json::Value::Null)
    }

    /// 没查到的结果里带的报错原文。成功的结果没有失败文案（它的凭据说明、提示不算）；
    /// WorkBuddy 的结果把上一次的数据和这一次没查成的报错放在一起，报错照给。
    pub fn failure_message(&self) -> Option<String> {
        let message = match self {
            Self::Workbuddy(quota) => quota.error.clone(),
            _ if self.success() => None,
            // 只给报错原文；凭据说明（`credential_message`）不算报错：主窗口没有报错原文时
            // 写通用的「查询失败」
            Self::Subscription(quota) => quota.error.clone(),
            Self::Script(result) => result.error.clone(),
            Self::Copilot(quota) => quota.error.clone(),
            Self::Codebuddy(quota) => quota.error.clone(),
        };
        message.filter(|message| !message.trim().is_empty())
    }

    /// 这份结果自己记的查询时间；脚本结果不记。
    pub fn queried_at(&self) -> Option<i64> {
        match self {
            Self::Subscription(quota) => quota.queried_at,
            Self::Script(_) => None,
            Self::Copilot(quota) => quota.queried_at,
            Self::Codebuddy(quota) => quota.queried_at,
            Self::Workbuddy(quota) => quota.snapshot.as_ref().map(|snapshot| snapshot.queried_at),
        }
    }

    pub fn as_copilot(&self) -> Option<&CopilotQuota> {
        match self {
            Self::Copilot(quota) => Some(quota),
            _ => None,
        }
    }

    pub fn into_workbuddy(self) -> Option<WorkBuddyQuota> {
        match self {
            Self::Workbuddy(quota) => Some(quota),
            _ => None,
        }
    }

    /// 没取数、仓库里也没有快照时给命令返回的空结果：什么额度都没有，界面不显示。
    pub(super) fn absent(shape: QuotaShape) -> Self {
        match shape {
            QuotaShape::Subscription => Self::Subscription(SubscriptionQuota::not_found("")),
            QuotaShape::Script => Self::Script(UsageResult {
                failure_kind: Some(QuotaFailureKind::Unavailable),
                success: false,
                data: None,
                error: None,
            }),
            // 和订阅额度的空结果一样按「没有凭据」给：界面收到了不显示，不写成查询失败
            QuotaShape::Copilot => {
                Self::Copilot(CopilotQuota::failed(QuotaFailureKind::NoCredentials, None))
            }
            QuotaShape::Codebuddy => {
                let mut quota = CodebuddyQuota::failed(CredentialStatus::NotFound, "");
                quota.error = None;
                Self::Codebuddy(quota)
            }
            QuotaShape::Workbuddy => Self::Workbuddy(WorkBuddyQuota {
                snapshot: None,
                current: false,
                unavailable: None,
                error: None,
            }),
        }
    }

    /// 取数以报错告终、没有结果时的占位：仓库里记下“查过、因为什么没查到”，托盘和诊断命令
    /// 才看得到。凭据状态跟着类别走，托盘按它决定不显示、提示登录过期还是按失败显示。
    pub(super) fn failure(shape: QuotaShape, kind: QuotaFailureKind, message: &str) -> Self {
        let status = match kind {
            QuotaFailureKind::NoCredentials => CredentialStatus::NotFound,
            QuotaFailureKind::LoginExpired => CredentialStatus::Expired,
            QuotaFailureKind::TokenRefreshPending => CredentialStatus::RefreshPending,
            QuotaFailureKind::ConfigError
            | QuotaFailureKind::Transient
            | QuotaFailureKind::Unavailable => CredentialStatus::Valid,
        };
        match shape {
            QuotaShape::Subscription => {
                let mut quota = SubscriptionQuota::error("", status, message.to_string());
                quota.failure_kind = Some(kind);
                Self::Subscription(quota)
            }
            QuotaShape::Script => Self::Script(UsageResult {
                failure_kind: Some(kind),
                success: false,
                data: None,
                error: Some(message.to_string()),
            }),
            QuotaShape::Copilot => {
                Self::Copilot(CopilotQuota::failed(kind, Some(message.to_string())))
            }
            QuotaShape::Codebuddy => {
                let mut quota = CodebuddyQuota::failed(status, message);
                quota.failure_kind = Some(kind);
                Self::Codebuddy(quota)
            }
            // WorkBuddy 的结果只分「没登录」和「没查成」，类别另记在条目上
            QuotaShape::Workbuddy => Self::Workbuddy(WorkBuddyQuota {
                snapshot: None,
                current: false,
                unavailable: Some(match kind {
                    QuotaFailureKind::NoCredentials => QuotaUnavailable::NotSignedIn,
                    _ => QuotaUnavailable::Failed,
                }),
                error: Some(message.to_string()),
            }),
        }
    }
}

impl From<SubscriptionQuota> for QuotaRaw {
    fn from(quota: SubscriptionQuota) -> Self {
        Self::Subscription(quota)
    }
}

impl From<UsageResult> for QuotaRaw {
    fn from(result: UsageResult) -> Self {
        Self::Script(result)
    }
}

impl From<CopilotQuota> for QuotaRaw {
    fn from(quota: CopilotQuota) -> Self {
        Self::Copilot(quota)
    }
}

impl From<CodebuddyQuota> for QuotaRaw {
    fn from(quota: CodebuddyQuota) -> Self {
        Self::Codebuddy(quota)
    }
}

impl From<WorkBuddyQuota> for QuotaRaw {
    fn from(quota: WorkBuddyQuota) -> Self {
        Self::Workbuddy(quota)
    }
}

/// 仓库里的一条快照。
#[derive(Debug, Clone)]
pub struct QuotaEntry {
    raw: QuotaRaw,
    last_success_at: Option<i64>,
    last_attempt_at: i64,
    failure: Option<QuotaFailureKind>,
    /// 瞬时失败落在留着的结果上时，那次失败的报错原文：留着的原始结果里没有它，过了展示
    /// 窗口按失败显示时界面要写。其余情况为 `None`（报错就在原始结果里）
    transient_message: Option<String>,
    /// 只有当前登着的号能实时查的服务（Antigravity、WorkBuddy）：这个号最后一次查到的数据。
    /// 平时就是 `raw` 自己（这里为 `None`）；`raw` 被一次没查成的结果换掉时把原来那份留在
    /// 这里——切走的号要一直显示切走前查到的（见 [`Self::last_known`]）
    last_known: Option<Box<QuotaRaw>>,
    /// 按供应商存的来源：这份结果是照哪份配置查的（`QuotaSource::revision`）。卡上的用量
    /// 配置、地址、Key 改了之后它就对不上了：清掉、重查。别的键、这一项出现之前落盘的
    /// 条目没有
    revision: Option<String>,
    /// 最近一次没查成的那份结果是什么时候查的：结果自己记着就用它，不记的（脚本结果）
    /// 是写进仓库的时刻。取数以传输层报错告终、没有结果时为 `None`；最近一次成功也是 `None`
    failure_queried_at: Option<i64>,
}

impl QuotaEntry {
    pub fn raw(&self) -> &QuotaRaw {
        &self.raw
    }

    /// 最近一次瞬时失败的报错原文，只在它落在留着的结果上时有（见字段说明）。
    pub fn transient_message(&self) -> Option<&str> {
        self.transient_message.as_deref()
    }

    /// 这个来源最后一次查到的数据，不论最近一次查没查成（只有 Antigravity、WorkBuddy 的
    /// 账号在没查成之后还留着它；别的来源没查成时为 `None`）。
    pub fn last_known(&self) -> Option<&QuotaRaw> {
        if self.raw.success() {
            Some(&self.raw)
        } else {
            self.last_known.as_deref()
        }
    }

    /// 最近一次没查成的那份结果的查询时间（见字段说明）。
    pub fn failure_queried_at(&self) -> Option<i64> {
        self.failure_queried_at
    }

    /// 最近一次成功结果的写入时间（毫秒时间戳）；这个键还没成功过为 `None`。
    pub fn last_success_at(&self) -> Option<i64> {
        self.last_success_at
    }

    /// 最近一次写入的时间（毫秒时间戳），不论成败。
    pub fn last_attempt_at(&self) -> i64 {
        self.last_attempt_at
    }

    /// 最近一次查询的失败类别；`None` 表示最近一次是成功的。
    pub fn failure(&self) -> Option<QuotaFailureKind> {
        self.failure
    }

    /// 现在该拿来展示的原始结果。瞬时失败时仓库里留着上一次成功的结果：成功后
    /// [`KEEP_LAST_GOOD_MS`] 内照常展示它；过了、或者根本没有成功过，返回 `None`，按失败
    /// 显示。其余情况就是最近一次的结果（确定性失败的结果里带着原因）。
    pub fn shown_at(&self, now: i64) -> Option<&QuotaRaw> {
        if self.failure != Some(QuotaFailureKind::Transient) {
            return Some(&self.raw);
        }
        let trusted = classify(&self.raw).is_none()
            && self
                .last_success_at
                .is_some_and(|at| now.saturating_sub(at) < KEEP_LAST_GOOD_MS);
        trusted.then_some(&self.raw)
    }

    /// 同 [`Self::shown_at`]，按现在的时间。
    pub fn shown(&self) -> Option<&QuotaRaw> {
        self.shown_at(now_millis())
    }
}

fn now_millis() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

/// 诊断用的快照摘要：不带原始结果（里面有报错文案、套餐、凭据提示）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct QuotaEntrySummary {
    pub key: QuotaSourceKey,
    pub shape: QuotaShape,
    pub success: bool,
    pub last_success_at: Option<i64>,
    pub last_attempt_at: i64,
    pub failure: Option<QuotaFailureKind>,
    /// 这个条目现在还拿不拿来展示（见 [`QuotaEntry::shown`]）：瞬时失败后上一次成功的结果
    /// 过了展示窗口、或从没成功过时为否，界面和托盘按失败显示
    pub shown: bool,
}

/// 一份没查成的结果是什么时候查的：结果自己记着就用它（Copilot、没有上次数据的 WorkBuddy
/// 不记，界面也就不写时间）；脚本结果从不记时间，用写进仓库的时刻。
fn failed_at(raw: &QuotaRaw, now: i64) -> Option<i64> {
    raw.queried_at()
        .or((raw.shape() == QuotaShape::Script).then_some(now))
}

/// 瞬时失败的结果来了，条目里原有的原始结果留不留：上一次成功的数据留着继续显示；
/// 已有的确定性失败也留着（见 [`transient_over`]）。
fn keeps_through_transient(entry: &QuotaEntry) -> bool {
    classify(&entry.raw).is_none()
        || entry
            .failure
            .is_some_and(QuotaFailureKind::is_deterministic)
}

/// 瞬时失败落在已有条目上、条目里留着的是一次确定性失败时，那次失败是什么时候查的
/// （界面写的仍是那次失败和它的时间）；留着的是数据时为 `None`。
fn kept_failure_time(entry: &QuotaEntry) -> Option<i64> {
    entry
        .failure
        .filter(|kind| kind.is_deterministic())
        .and(entry.failure_queried_at)
}

/// 瞬时失败落在已有条目上之后的失败类别：已有的确定性失败不降级（「登录过期」不会因为
/// 后来一次断网变成笼统的失败），其余记成瞬时。
fn transient_over(entry: &QuotaEntry) -> Option<QuotaFailureKind> {
    entry
        .failure
        .filter(|kind| kind.is_deterministic())
        .or(Some(QuotaFailureKind::Transient))
}

/// 没查成的结果换掉原来的数据时，原来那份要不要留着（见 [`QuotaEntry::last_known`]）：
/// 只有当前登着的号才能实时查的两种账号留。
fn carried_last_known(
    key: &QuotaSourceKey,
    previous: Option<&QuotaEntry>,
    raw: &QuotaRaw,
) -> Option<Box<QuotaRaw>> {
    let keeps = matches!(
        key,
        QuotaSourceKey::Account {
            service: QuotaAccountService::Agy | QuotaAccountService::Workbuddy,
            ..
        }
    );
    if !keeps || raw.success() {
        return None;
    }
    previous?.last_known().cloned().map(Box::new)
}

/// 读回来的客户端登录的额度按「上次查到的」算：那个键下是「这个客户端现在登着的号」的
/// 额度，没有记是哪个号的——应用关着的时候登录可能在别处换了（终端里重新登录、别的工具
/// 切了号），重启后不知道它还是不是现在这个号的。照常显示，但不算新，下一次刷新一定
/// 重查。账号键、按供应商存的键记着自己是谁的，原样按时间算。
fn demote_client_logins(entries: &mut HashMap<QuotaSourceKey, QuotaEntry>) {
    for (key, entry) in entries.iter_mut() {
        if !matches!(key, QuotaSourceKey::ClientLogin { .. }) || entry.failure.is_some() {
            continue;
        }
        if let QuotaRaw::Subscription(quota) = &entry.raw {
            entry.raw = QuotaRaw::Subscription(quota.clone().unavailable());
            entry.failure = classify(&entry.raw);
        }
    }
}

/// 落盘的原始结果：带着形状的标记，字段就是各结果类型自己的。
#[derive(Serialize, Deserialize)]
#[serde(tag = "shape", content = "data", rename_all = "camelCase")]
enum StoredRaw {
    Subscription(SubscriptionQuota),
    Script(UsageResult),
    Copilot(CopilotQuota),
    /// 套餐名是按哪种语言查的要记着（界面换了语言要重查），它不随结果下发给界面
    Codebuddy {
        quota: CodebuddyQuota,
        lang: String,
    },
    Workbuddy(WorkBuddyQuota),
}

impl StoredRaw {
    /// 落盘的那份：报错原文里可能带出凭据的片段先去掉（见 [`persist::scrub`]）。
    fn of(raw: &QuotaRaw) -> Self {
        // 报错原文：去掉可能带出凭据的片段并截短；别的自由文本（服务方 / 脚本给的套餐名、
        // 附注、单位）：只去掉形似密钥的片段
        let scrub = |message: &mut Option<String>| {
            if let Some(text) = message {
                *text = persist::scrub(text);
            }
        };
        let scrub_text = |text: &mut Option<String>| {
            if let Some(value) = text {
                *value = persist::scrub_text(value);
            }
        };
        match raw.clone() {
            QuotaRaw::Subscription(mut quota) => {
                scrub(&mut quota.error);
                scrub(&mut quota.credential_message);
                scrub_text(&mut quota.plan_name);
                Self::Subscription(quota)
            }
            QuotaRaw::Script(mut result) => {
                scrub(&mut result.error);
                for plan in result.data.iter_mut().flatten() {
                    scrub(&mut plan.invalid_message);
                    scrub_text(&mut plan.plan_name);
                    scrub_text(&mut plan.extra);
                    scrub_text(&mut plan.unit);
                }
                Self::Script(result)
            }
            QuotaRaw::Copilot(mut quota) => {
                scrub(&mut quota.error);
                Self::Copilot(quota)
            }
            QuotaRaw::Codebuddy(mut quota) => {
                scrub(&mut quota.error);
                scrub_text(&mut quota.plan_name);
                Self::Codebuddy {
                    lang: quota.lang.to_string(),
                    quota,
                }
            }
            QuotaRaw::Workbuddy(mut quota) => {
                scrub(&mut quota.error);
                if let Some(snapshot) = quota.snapshot.as_mut() {
                    scrub_text(&mut snapshot.plan_name);
                }
                Self::Workbuddy(quota)
            }
        }
    }

    fn into_raw(self) -> QuotaRaw {
        match self {
            Self::Subscription(quota) => QuotaRaw::Subscription(quota),
            Self::Script(result) => QuotaRaw::Script(result),
            Self::Copilot(quota) => QuotaRaw::Copilot(quota),
            Self::Codebuddy { mut quota, lang } => {
                if !lang.is_empty() {
                    quota.lang = crate::services::codebuddy_account::quota_lang(&lang);
                }
                QuotaRaw::Codebuddy(quota)
            }
            Self::Workbuddy(quota) => QuotaRaw::Workbuddy(quota),
        }
    }
}

/// 落盘的一条：来源键加条目的全部状态。
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct StoredEntry {
    key: QuotaSourceKey,
    raw: StoredRaw,
    last_success_at: Option<i64>,
    last_attempt_at: i64,
    failure: Option<QuotaFailureKind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    transient_message: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    failure_queried_at: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    last_known: Option<StoredRaw>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    revision: Option<String>,
}

impl StoredEntry {
    fn of(key: &QuotaSourceKey, entry: &QuotaEntry) -> Self {
        Self {
            key: key.clone(),
            raw: StoredRaw::of(&entry.raw),
            last_success_at: entry.last_success_at,
            last_attempt_at: entry.last_attempt_at,
            failure: entry.failure,
            transient_message: entry.transient_message.as_deref().map(persist::scrub),
            failure_queried_at: entry.failure_queried_at,
            last_known: entry.last_known.as_deref().map(StoredRaw::of),
            revision: entry.revision.clone(),
        }
    }

    /// 读回来的一条。形状和键对不上的（文件被改过、键的形状以后变了）不要。
    fn into_entry(self) -> Option<(QuotaSourceKey, QuotaEntry)> {
        let raw = self.raw.into_raw();
        if raw.shape() != self.key.shape() {
            return None;
        }
        let last_known = self
            .last_known
            .map(StoredRaw::into_raw)
            .filter(|kept| kept.shape() == self.key.shape())
            .map(Box::new);
        Some((
            self.key,
            QuotaEntry {
                raw,
                last_success_at: self.last_success_at,
                last_attempt_at: self.last_attempt_at,
                failure: self.failure,
                transient_message: self.transient_message,
                last_known,
                revision: self.revision,
                failure_queried_at: self.failure_queried_at,
            },
        ))
    }
}

/// 读回来的条目超过这么久没再查过就不要了：没有卡、没有账号行再读它（账号在 CC Switch
/// 之外没了、卡早就删了），不让文件一直长下去。还在用的来源每次刷新都会更新时间。
const STALE_AFTER_MS: i64 = 30 * 24 * 60 * 60 * 1000;

type Entries = Arc<RwLock<HashMap<QuotaSourceKey, QuotaEntry>>>;

#[derive(Default)]
pub struct QuotaStore {
    entries: Entries,
    /// 落盘的那一头；不落盘的仓库（测试、临时算展示模型用的）为 `None`
    writer: Option<Arc<Writer>>,
}

impl QuotaStore {
    /// 只在内存里的仓库：不读、不写任何文件。
    pub fn new() -> Self {
        Self::default()
    }

    /// 落盘的仓库：读回 `dir`（应用配置目录）下的仓库文件，之后每次变更由后台线程写回去。
    /// 文件读不出来就从空开始，不报错。
    ///
    /// 这一版之前仓库不落盘，Antigravity、WorkBuddy 的账号表里各自备份着每个号最后一次
    /// 查到的额度：仓库文件还不存在时把那些备份导入一次（之后只认仓库文件）。
    pub fn open(dir: &Path) -> Self {
        Self::open_at(dir, now_millis())
    }

    fn open_at(dir: &Path, now: i64) -> Self {
        let path = dir.join(persist::FILE_NAME);
        let mut entries = HashMap::new();
        let mut imported = false;
        match persist::load::<StoredEntry>(&path) {
            Loaded::Entries(stored) => {
                let total = stored.len();
                entries.extend(
                    stored
                        .into_iter()
                        .filter_map(StoredEntry::into_entry)
                        .filter(|(_, entry)| {
                            now.saturating_sub(entry.last_attempt_at) < STALE_AFTER_MS
                        }),
                );
                if entries.len() != total {
                    log::info!(
                        "[Quota] 额度仓库文件里有 {} 条没有载入（太久没查过，或形状对不上）",
                        total - entries.len()
                    );
                    imported = true;
                }
                demote_client_logins(&mut entries);
            }
            Loaded::Missing => {
                for (key, raw) in legacy_backups(dir) {
                    let failure = classify(&raw);
                    entries.insert(
                        key,
                        QuotaEntry {
                            raw,
                            last_success_at: None,
                            last_attempt_at: now,
                            failure,
                            transient_message: None,
                            last_known: None,
                            revision: None,
                            failure_queried_at: None,
                        },
                    );
                }
                if !entries.is_empty() {
                    log::info!(
                        "[Quota] 从账号表导入了 {} 个账号上一次查到的额度",
                        entries.len()
                    );
                }
                imported = true;
            }
        }
        let entries: Entries = Arc::new(RwLock::new(entries));
        let writer = Writer::start(path, {
            let entries = Arc::clone(&entries);
            move || {
                // 锁中毒读不出来：这一次不写（不能把文件写成空的）
                let entries = entries.read().ok()?;
                Some(
                    entries
                        .iter()
                        .filter_map(|(key, entry)| {
                            serde_json::to_value(StoredEntry::of(key, entry)).ok()
                        })
                        .collect(),
                )
            }
        });
        // 第一次落盘（或者载入时丢了几条）：把文件写成现在的样子
        if imported {
            writer.mark_dirty();
        }
        Self {
            entries,
            writer: Some(writer),
        }
    }

    /// 这个来源最后一次查到的数据（见 [`QuotaEntry::last_known`]）。最近一次没查成、给的
    /// 是另外留着的那份时，带着「现在查不了」的类别：它是以前查到的，不是这一次的结果。
    pub fn last_known(&self, key: &QuotaSourceKey) -> Option<QuotaRaw> {
        self.with_entry(key, |entry| {
            if entry.raw.success() {
                return Some(entry.raw.clone());
            }
            let kept = entry.last_known.as_deref()?.clone();
            Some(match kept {
                QuotaRaw::Subscription(quota) => QuotaRaw::Subscription(quota.unavailable()),
                other => other,
            })
        })
        .flatten()
    }

    /// 仓库变了：叫落盘的那一头记一笔（不做 IO）。
    fn changed(&self) {
        if let Some(writer) = &self.writer {
            writer.mark_dirty();
        }
    }

    /// 把还没写下去的变更现在写进文件（应用退出前调；不落盘的仓库什么都不做）。
    pub fn flush(&self) {
        if let Some(writer) = &self.writer {
            writer.flush();
        }
    }

    /// 写入一次查询结果，返回写入后的快照。
    /// - 成功：覆盖原始数据，推进两个时间戳。
    /// - 瞬时失败：上一次成功的数据留着（见 [`QuotaEntry::shown_at`]），只记失败类别和
    ///   这次尝试的时间；没有成功数据可留时才存这次的失败结果。
    /// - 其余失败：覆盖原始数据（旧额度已不可信，托盘据此收掉数字、给出原因）。
    ///
    /// 只有统一刷新入口（`super::refresh`）写仓库，别处拿不到这个方法。
    pub(super) fn put(&self, key: QuotaSourceKey, raw: impl Into<QuotaRaw>) -> Option<QuotaEntry> {
        self.put_at(key, raw.into(), now_millis())
    }

    /// 取数以报错告终（没有结果）：按报错带的类别记一次失败。
    /// - 瞬时（传输层失败）：只记这次尝试，已有的数据不动；
    /// - 其余：和确定性失败的结果一样，覆盖原始数据。
    pub(super) fn put_error(
        &self,
        key: QuotaSourceKey,
        error: &QuotaFetchError,
    ) -> Option<QuotaEntry> {
        self.put_error_at(key, error, now_millis())
    }

    /// 放一份「以前查到的」数据：只在这个键还没有快照时放，已有的不动；返回放没放。
    /// 它不算一次成功的查询（`last_success_at` 为空），带着「现在查不了」的类别，所以
    /// 从不算新。只给临时仓库用（`super::refresh::view_of_last_known` 拿它算展示模型）。
    pub(super) fn restore(&self, key: QuotaSourceKey, raw: QuotaRaw) -> bool {
        let raw = raw.stamped();
        let failure = classify(&raw);
        let Ok(mut entries) = self.entries.write() else {
            return false;
        };
        if entries.contains_key(&key) {
            return false;
        }
        entries.insert(
            key,
            QuotaEntry {
                raw,
                last_success_at: None,
                last_attempt_at: now_millis(),
                failure,
                transient_message: None,
                last_known: None,
                revision: None,
                failure_queried_at: None,
            },
        );
        drop(entries);
        self.changed();
        true
    }

    /// 测试里往仓库放一份结果（等同刷新入口取到它）。
    #[cfg(test)]
    pub fn seed(&self, key: QuotaSourceKey, raw: impl Into<QuotaRaw>) {
        self.put(key, raw);
    }

    /// 测试里记一次取数报错（传输层失败）。
    #[cfg(test)]
    pub fn seed_error(&self, key: QuotaSourceKey, message: &str) {
        self.put_error(key, &QuotaFetchError::transient(message));
    }

    /// 测试里记一次带类别的取数报错。
    #[cfg(test)]
    pub fn seed_fetch_error(&self, key: QuotaSourceKey, error: &QuotaFetchError) {
        self.put_error(key, error);
    }

    pub(super) fn put_at(
        &self,
        key: QuotaSourceKey,
        raw: QuotaRaw,
        now: i64,
    ) -> Option<QuotaEntry> {
        let raw = raw.stamped();
        let failure = classify(&raw);
        let mut entries = self.entries.write().ok()?;
        let previous = entries.get(&key);
        let last_success_at = match failure {
            None => Some(now),
            Some(_) => previous.and_then(|entry| entry.last_success_at),
        };
        let transient = failure == Some(QuotaFailureKind::Transient);
        let entry = match previous {
            Some(entry) if transient && keeps_through_transient(entry) => QuotaEntry {
                raw: entry.raw.clone(),
                last_success_at,
                last_attempt_at: now,
                failure: transient_over(entry),
                transient_message: raw.failure_message(),
                last_known: entry.last_known.clone(),
                revision: entry.revision.clone(),
                // 留着的是一次确定性失败：界面写的还是它，时间也还是它的
                failure_queried_at: kept_failure_time(entry).or(failed_at(&raw, now)),
            },
            _ => QuotaEntry {
                failure_queried_at: failure.and_then(|_| failed_at(&raw, now)),
                last_known: carried_last_known(&key, previous, &raw),
                revision: previous.and_then(|entry| entry.revision.clone()),
                raw,
                last_success_at,
                last_attempt_at: now,
                failure,
                transient_message: None,
            },
        };
        entries.insert(key, entry.clone());
        drop(entries);
        self.changed();
        Some(entry)
    }

    pub(super) fn put_error_at(
        &self,
        key: QuotaSourceKey,
        error: &QuotaFetchError,
        now: i64,
    ) -> Option<QuotaEntry> {
        let mut entries = self.entries.write().ok()?;
        let previous = entries.get(&key);
        let last_success_at = previous.and_then(|entry| entry.last_success_at);
        let transient = error.kind == QuotaFailureKind::Transient;
        let entry = match previous {
            // 传输报错不知道这个键现在怎样：数据留着，只记这次尝试
            Some(entry) if transient => QuotaEntry {
                raw: entry.raw.clone(),
                last_success_at,
                last_attempt_at: now,
                failure: transient_over(entry),
                transient_message: Some(error.message.clone())
                    .filter(|message| !message.trim().is_empty()),
                last_known: entry.last_known.clone(),
                revision: entry.revision.clone(),
                // 传输层报错没有结果、也就没有「什么时候查的」；条目里留着的是一次确定性
                // 失败时，界面写的还是那次失败，它的时间留着
                failure_queried_at: kept_failure_time(entry),
            },
            _ => {
                let raw = QuotaRaw::failure(key.shape(), error.kind, &error.message);
                QuotaEntry {
                    // 带类别的报错换成一份失败结果给界面，算查到了一份结果；传输层报错没有
                    failure_queried_at: (!transient).then(|| failed_at(&raw, now)).flatten(),
                    last_known: carried_last_known(&key, previous, &raw),
                    revision: previous.and_then(|entry| entry.revision.clone()),
                    raw,
                    last_success_at,
                    last_attempt_at: now,
                    failure: Some(error.kind),
                    transient_message: None,
                }
            }
        };
        entries.insert(key, entry.clone());
        drop(entries);
        self.changed();
        Some(entry)
    }

    /// 仓库里这个 WorkBuddy 账号的结果还标着「当前登录」、而 WorkBuddy 已经换了号：改成
    /// 「不是当前登录」（见 [`QuotaRaw::workbuddy_no_longer_current`]），失败类别跟着变成
    /// 「现在查不了」，时间不动——这不是一次查询。返回改没改。和 [`Self::put`] 一样只有
    /// 统一刷新入口调（复用快照、没取数的时候）。
    pub(super) fn mark_workbuddy_not_current(&self, key: &QuotaSourceKey) -> bool {
        let changed = self.entries.write().is_ok_and(|mut entries| {
            let Some(entry) = entries.get_mut(key) else {
                return false;
            };
            if !entry.raw.workbuddy_no_longer_current() {
                return false;
            }
            entry.failure = classify(&entry.raw);
            true
        });
        if changed {
            self.changed();
        }
        changed
    }

    /// 记下这个键下的结果是照哪份配置查的（刷新入口写完结果之后调）。
    pub(super) fn tag_revision(&self, key: &QuotaSourceKey, revision: &str) {
        let tagged = self
            .entries
            .write()
            .is_ok_and(|mut entries| match entries.get_mut(key) {
                Some(entry) if entry.revision.as_deref() != Some(revision) => {
                    entry.revision = Some(revision.to_string());
                    true
                }
                _ => false,
            });
        if tagged {
            self.changed();
        }
    }

    /// 清掉照别的配置查的快照：`current` 是各键现在的配置指纹，条目上记着的和它对不上
    /// （卡上的用量配置、地址、Key 改过了）就清。没记指纹的条目、不在 `current` 里的键
    /// 不动。返回清没清。
    pub(super) fn forget_other_revisions(&self, current: &HashMap<QuotaSourceKey, String>) -> bool {
        let removed = self.entries.write().is_ok_and(|mut entries| {
            let before = entries.len();
            entries.retain(|key, entry| match (current.get(key), &entry.revision) {
                (Some(now), Some(then)) => now == then,
                _ => true,
            });
            entries.len() != before
        });
        if removed {
            self.changed();
        }
        removed
    }

    /// 这个键现在的快照（整条拷贝）。
    pub fn get(&self, key: &QuotaSourceKey) -> Option<QuotaEntry> {
        self.with_entry(key, QuotaEntry::clone)
    }

    /// 以借用形式暴露快照，避免托盘每次重建时深拷贝整条原始结果。
    pub fn with_entry<R>(
        &self,
        key: &QuotaSourceKey,
        f: impl FnOnce(&QuotaEntry) -> R,
    ) -> Option<R> {
        self.entries.read().ok().and_then(|r| r.get(key).map(f))
    }

    pub fn contains(&self, key: &QuotaSourceKey) -> bool {
        self.entries.read().is_ok_and(|r| r.contains_key(key))
    }

    pub fn invalidate(&self, key: &QuotaSourceKey) {
        // 热路径会对每个禁用脚本的 provider 在托盘重建时调用一次：先走读锁
        // `contains_key` 快速放行"本来就不在仓库里"的常见情况，避免无谓的写锁升级。
        if !self.contains(key) {
            return;
        }
        if let Ok(mut w) = self.entries.write() {
            w.remove(key);
        }
        self.changed();
    }

    /// 清掉键满足条件的快照（账号登出、卡片关掉查询之后，见 `super::forget`）。
    pub(super) fn remove_where(&self, gone: impl Fn(&QuotaSourceKey) -> bool) {
        let removed = self.entries.write().is_ok_and(|mut entries| {
            let before = entries.len();
            entries.retain(|key, _| !gone(key));
            entries.len() != before
        });
        if removed {
            self.changed();
        }
    }

    /// Drop all process-local quota snapshots after a database/provider restore.
    pub fn invalidate_all(&self) {
        if let Ok(mut entries) = self.entries.write() {
            entries.clear();
        }
        self.changed();
    }

    /// 诊断用：列出每个键的形状、时间戳和成败，最近写入的在前。
    pub fn snapshot(&self) -> Vec<QuotaEntrySummary> {
        self.snapshot_at(now_millis())
    }

    fn snapshot_at(&self, now: i64) -> Vec<QuotaEntrySummary> {
        let Ok(entries) = self.entries.read() else {
            return Vec::new();
        };
        let mut summaries: Vec<_> = entries
            .iter()
            .map(|(key, entry)| QuotaEntrySummary {
                key: key.clone(),
                shape: entry.raw.shape(),
                success: entry.raw.success(),
                last_success_at: entry.last_success_at,
                last_attempt_at: entry.last_attempt_at,
                failure: entry.failure,
                shown: entry.shown_at(now).is_some(),
            })
            .collect();
        summaries.sort_by_key(|summary| std::cmp::Reverse(summary.last_attempt_at));
        summaries
    }
}

/// 这一版之前落在账号表里的额度备份 → 仓库的键和原始结果（带着「现在查不了」的类别：
/// 它是以前查到的，不算一次查询）。读不成对应类型的跳过。
fn legacy_backups(dir: &Path) -> Vec<(QuotaSourceKey, QuotaRaw)> {
    persist::legacy_backups(dir)
        .into_iter()
        .filter_map(|(file, account_id, quota)| {
            if file.starts_with("agy") {
                let quota: SubscriptionQuota = serde_json::from_value(quota).ok()?;
                Some((
                    QuotaSourceKey::account(QuotaAccountService::Agy, account_id),
                    QuotaRaw::Subscription(quota.unavailable()).stamped(),
                ))
            } else {
                Some((
                    QuotaSourceKey::account(QuotaAccountService::Workbuddy, account_id),
                    QuotaRaw::Workbuddy(WorkBuddyQuota {
                        snapshot: Some(serde_json::from_value(quota).ok()?),
                        current: false,
                        unavailable: Some(QuotaUnavailable::NotCurrent),
                        error: None,
                    }),
                ))
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app_config::AppType;
    use crate::services::quota::QuotaAccountService;
    use crate::services::subscription::CredentialStatus;

    fn fake_quota(success: bool) -> SubscriptionQuota {
        SubscriptionQuota {
            failure_kind: None,
            tool: "claude".to_string(),
            credential_status: CredentialStatus::Valid,
            credential_message: Some("secret hint".to_string()),
            success,
            tiers: vec![],
            extra_usage: None,
            reset_credits: None,
            credits_balance: None,
            plan_name: None,
            error: (!success).then(|| "boom".to_string()),
            queried_at: Some(0),
        }
    }

    fn fake_result() -> UsageResult {
        UsageResult {
            failure_kind: None,
            success: true,
            data: None,
            error: None,
        }
    }

    fn success_of(store: &QuotaStore, key: &QuotaSourceKey) -> Option<bool> {
        store.with_entry(key, |entry| entry.raw().success())
    }

    #[test]
    fn subscription_round_trip() {
        let store = QuotaStore::new();
        let claude = QuotaSourceKey::client_login(AppType::Claude);
        assert!(success_of(&store, &claude).is_none());
        store.put(claude.clone(), fake_quota(true));
        assert_eq!(success_of(&store, &claude), Some(true));
        assert_eq!(
            store.with_entry(&claude, |entry| entry.raw().shape()),
            Some(QuotaShape::Subscription)
        );
        assert!(success_of(&store, &QuotaSourceKey::client_login(AppType::Codex)).is_none());
    }

    #[test]
    fn script_round_trip_and_invalidate() {
        let store = QuotaStore::new();
        let key = QuotaSourceKey::provider(AppType::Codex, "pid");
        assert!(success_of(&store, &key).is_none());
        store.put(key.clone(), fake_result());
        assert_eq!(
            store.with_entry(&key, |entry| entry.raw().as_script().is_some()),
            Some(true)
        );
        store.invalidate(&key);
        assert!(!store.contains(&key));
        // 不在仓库里的键再清一次也没事
        store.invalidate(&key);
    }

    fn copilot(remaining: i64) -> CopilotQuota {
        CopilotQuota::fetched(crate::services::quota::copilot::tests::usage(
            300, remaining,
        ))
    }

    fn copilot_remaining(store: &QuotaStore, key: &QuotaSourceKey) -> Option<i64> {
        store
            .with_entry(key, |entry| {
                let usage = entry.shown()?.as_copilot()?.usage.as_ref()?;
                Some(usage.quota_snapshots.premium_interactions.remaining)
            })
            .flatten()
    }

    /// Copilot 账号键下只有一种形状：GitHub 的原始用量。写进去读得回来，成败和失败类别
    /// 都按它自己的规则归。
    #[test]
    fn copilot_account_keys_hold_the_raw_usage() {
        let store = QuotaStore::new();
        let key = QuotaSourceKey::account(QuotaAccountService::Copilot, "gh");
        assert_eq!(key.shape(), QuotaShape::Copilot);

        store.put_at(key.clone(), copilot(180).into(), 1_000);
        let entry = store.get(&key).unwrap();
        assert_eq!(entry.raw().shape(), QuotaShape::Copilot);
        assert!(entry.raw().success());
        assert_eq!(entry.failure(), None);
        assert_eq!(entry.last_success_at(), Some(1_000));
        assert_eq!(copilot_remaining(&store, &key), Some(180));
        assert_eq!(
            entry.raw().to_json()["usage"]["quota_snapshots"]["premium_interactions"]["remaining"],
            serde_json::json!(180)
        );

        // 瞬时失败：上一次查到的用量留着，窗口内照常展示
        store.put_error_at(key.clone(), &transport("timed out"), 2_000);
        let entry = store.get(&key).unwrap();
        assert_eq!(entry.failure(), Some(QuotaFailureKind::Transient));
        assert!(entry.shown_at(1_000 + KEEP_LAST_GOOD_MS - 1).is_some());
        assert!(entry.shown_at(1_000 + KEEP_LAST_GOOD_MS).is_none());
        assert_eq!(
            copilot_remaining(&store, &key),
            None,
            "真实时间早过了展示窗口"
        );

        // 确定性失败：换成带类别的失败占位，旧用量不再留
        store.put_error_at(
            key.clone(),
            &QuotaFetchError::login_expired("token rejected"),
            3_000,
        );
        let entry = store.get(&key).unwrap();
        assert_eq!(entry.raw().shape(), QuotaShape::Copilot);
        assert!(!entry.raw().success());
        assert_eq!(entry.failure(), Some(QuotaFailureKind::LoginExpired));
        assert_eq!(
            entry.raw().as_copilot().and_then(|q| q.error.as_deref()),
            Some("token rejected")
        );

        // 诊断快照里看得到这一条
        let summary = &store.snapshot_at(3_000)[0];
        assert_eq!(
            (summary.key.clone(), summary.shape, summary.success),
            (key, QuotaShape::Copilot, false)
        );
        assert_eq!(summary.failure, Some(QuotaFailureKind::LoginExpired));
    }

    #[test]
    fn provider_keys_isolated_by_app() {
        let store = QuotaStore::new();
        store.put(
            QuotaSourceKey::provider(AppType::Claude, "same"),
            fake_result(),
        );
        assert!(store.contains(&QuotaSourceKey::provider(AppType::Claude, "same")));
        assert!(!store.contains(&QuotaSourceKey::provider(AppType::Codex, "same")));
    }

    #[test]
    fn account_keys_isolated_by_service() {
        let store = QuotaStore::new();
        store.put(
            QuotaSourceKey::account(QuotaAccountService::Codex, "same"),
            fake_quota(true),
        );
        for other in [
            QuotaAccountService::Claude,
            QuotaAccountService::Xai,
            QuotaAccountService::Agy,
        ] {
            assert!(!store.contains(&QuotaSourceKey::account(other, "same")));
        }
        assert!(store.contains(&QuotaSourceKey::account(QuotaAccountService::Codex, "same")));
    }

    /// 🔴 #7267：同一个 id 的账号键、应用级键、供应商键互不相通。
    #[test]
    fn key_kinds_never_alias_each_other() {
        let store = QuotaStore::new();
        store.put(
            QuotaSourceKey::client_login(AppType::Codex),
            fake_quota(true),
        );
        store.put(
            QuotaSourceKey::provider(AppType::Codex, "id"),
            fake_result(),
        );
        assert!(!store.contains(&QuotaSourceKey::account(QuotaAccountService::Codex, "id")));

        store.invalidate(&QuotaSourceKey::client_login(AppType::Codex));
        assert!(store.contains(&QuotaSourceKey::provider(AppType::Codex, "id")));
    }

    #[test]
    fn failed_result_replaces_raw_but_keeps_last_success_time() {
        let store = QuotaStore::new();
        let key = QuotaSourceKey::account(QuotaAccountService::Claude, "a");

        store.put_at(key.clone(), fake_quota(false).into(), 100);
        let times = |store: &QuotaStore| {
            store
                .with_entry(&key, |e| (e.last_success_at(), e.last_attempt_at()))
                .unwrap()
        };
        assert_eq!(times(&store), (None, 100));

        store.put_at(key.clone(), fake_quota(true).into(), 200);
        assert_eq!(times(&store), (Some(200), 200));

        store.put_at(key.clone(), fake_quota(false).into(), 300);
        assert_eq!(times(&store), (Some(200), 300));
        // 确定性失败照样覆盖原始数据：读到的是这次的失败，不是上次的成功
        assert_eq!(success_of(&store, &key), Some(false));
        assert_eq!(
            store.with_entry(&key, |e| e.failure()),
            Some(Some(QuotaFailureKind::ConfigError))
        );

        store.put_at(key.clone(), fake_quota(true).into(), 400);
        assert_eq!(times(&store), (Some(400), 400));

        // 清掉再写，成功时间不沿用
        store.invalidate(&key);
        store.put_at(key.clone(), fake_quota(false).into(), 500);
        assert_eq!(times(&store), (None, 500));
    }

    fn transient_quota() -> SubscriptionQuota {
        SubscriptionQuota {
            failure_kind: Some(QuotaFailureKind::Transient),
            ..fake_quota(false)
        }
    }

    /// 瞬时失败不覆盖上一次成功的数据：窗口内照常展示，过了按失败显示。
    #[test]
    fn transient_failure_keeps_the_last_good_result_for_ten_minutes() {
        let store = QuotaStore::new();
        let key = QuotaSourceKey::client_login(AppType::Claude);
        store.put_at(key.clone(), fake_quota(true).into(), 1_000);
        store.put_at(key.clone(), transient_quota().into(), 2_000);

        let entry = store.get(&key).unwrap();
        assert_eq!(entry.failure(), Some(QuotaFailureKind::Transient));
        assert_eq!(
            (entry.last_success_at(), entry.last_attempt_at()),
            (Some(1_000), 2_000)
        );
        assert!(entry.raw().success(), "上一次成功的数据还在");
        let shown = |now| entry.shown_at(now).map(QuotaRaw::success);
        assert_eq!(shown(1_000 + KEEP_LAST_GOOD_MS - 1), Some(true));
        assert_eq!(shown(1_000 + KEEP_LAST_GOOD_MS), None, "到 10 分钟就过期");

        // 之后的确定性失败立即透出，旧数据不再留
        store.put_at(key.clone(), fake_quota(false).into(), 3_000);
        let entry = store.get(&key).unwrap();
        assert_eq!(entry.failure(), Some(QuotaFailureKind::ConfigError));
        assert_eq!(entry.shown_at(3_000).map(QuotaRaw::success), Some(false));
        // 再来一次瞬时失败也不会把已经失效的旧额度带回来，原因也还是那次确定性失败
        store.put_at(key.clone(), transient_quota().into(), 4_000);
        let entry = store.get(&key).unwrap();
        assert_eq!(entry.failure(), Some(QuotaFailureKind::ConfigError));
        assert_eq!(entry.last_attempt_at(), 4_000);
        assert_eq!(entry.shown_at(4_000).map(QuotaRaw::success), Some(false));
    }

    /// 从没成功过的瞬时失败：没有可展示的值，按失败显示。
    #[test]
    fn transient_failure_without_a_good_result_shows_as_failed() {
        let store = QuotaStore::new();
        let key = QuotaSourceKey::client_login(AppType::Claude);
        store.put_at(key.clone(), transient_quota().into(), 1_000);
        let entry = store.get(&key).unwrap();
        assert_eq!(entry.last_success_at(), None);
        assert!(entry.shown_at(1_001).is_none());
    }

    /// 取数报错（没有结果）：记一次瞬时失败的尝试，已有的成功数据和它的时间不动。
    #[test]
    fn transport_error_records_the_attempt_and_keeps_existing_data() {
        let store = QuotaStore::new();
        let key = QuotaSourceKey::provider(AppType::Codex, "pid");
        store.put_at(key.clone(), fake_result().into(), 1_000);
        store.put_error_at(key.clone(), &transport("Network error: timed out"), 2_000);

        let entry = store.get(&key).unwrap();
        assert_eq!(entry.failure(), Some(QuotaFailureKind::Transient));
        assert_eq!(
            (entry.last_success_at(), entry.last_attempt_at()),
            (Some(1_000), 2_000)
        );
        assert!(entry.raw().success());
        assert!(entry.shown_at(2_000).is_some());

        // 再成功一次，失败类别清掉
        store.put_at(key.clone(), fake_result().into(), 3_000);
        let entry = store.get(&key).unwrap();
        assert_eq!(entry.failure(), None);
        assert_eq!(entry.last_success_at(), Some(3_000));
    }

    /// 还没有任何快照就报错：存一份对应形状的失败占位，诊断命令和托盘看得到这次尝试。
    #[test]
    fn transport_error_on_an_empty_key_stores_a_failed_placeholder_of_its_shape() {
        let store = QuotaStore::new();
        let keys = [
            (
                QuotaSourceKey::client_login(AppType::Claude),
                QuotaShape::Subscription,
            ),
            (
                QuotaSourceKey::provider(AppType::Codex, "pid"),
                QuotaShape::Script,
            ),
            (
                QuotaSourceKey::account(QuotaAccountService::Copilot, "gh"),
                QuotaShape::Copilot,
            ),
            (
                QuotaSourceKey::account(QuotaAccountService::Codebuddy, "cb"),
                QuotaShape::Codebuddy,
            ),
            (
                QuotaSourceKey::account(QuotaAccountService::Workbuddy, "wb"),
                QuotaShape::Workbuddy,
            ),
        ];
        for (key, shape) in keys {
            store.put_error_at(key.clone(), &transport("boom"), 5);
            let entry = store.get(&key).unwrap();
            assert_eq!(entry.raw().shape(), shape, "{key:?}");
            assert!(!entry.raw().success());
            assert_eq!(entry.failure(), Some(QuotaFailureKind::Transient));
            assert_eq!(entry.last_success_at(), None);
            assert!(entry.shown_at(6).is_none());
        }
    }

    fn transport(message: &str) -> QuotaFetchError {
        QuotaFetchError::transient(message)
    }

    fn expired_quota() -> SubscriptionQuota {
        SubscriptionQuota {
            credential_status: CredentialStatus::Expired,
            ..fake_quota(false)
        }
    }

    /// 确定性的报错（没有账号、上游拒了凭据、配置不对）按它的类别记，覆盖旧数据；
    /// 每种形状的占位都读得出这个类别。
    #[test]
    fn classified_errors_are_stored_under_their_own_kind() {
        use QuotaFailureKind::*;
        let keys = [
            QuotaSourceKey::client_login(AppType::Claude),
            QuotaSourceKey::provider(AppType::Codex, "pid"),
            QuotaSourceKey::account(QuotaAccountService::Copilot, "gh"),
            QuotaSourceKey::account(QuotaAccountService::Codebuddy, "cb"),
        ];
        for key in keys {
            for kind in [NoCredentials, LoginExpired, ConfigError] {
                let store = QuotaStore::new();
                match key.shape() {
                    QuotaShape::Script => store.put_at(key.clone(), fake_result().into(), 1_000),
                    QuotaShape::Subscription => {
                        store.put_at(key.clone(), fake_quota(true).into(), 1_000)
                    }
                    QuotaShape::Copilot => store.put_at(key.clone(), copilot(180).into(), 1_000),
                    _ => None,
                };
                store.put_error_at(key.clone(), &QuotaFetchError::new(kind, "boom"), 2_000);
                let entry = store.get(&key).unwrap();
                assert_eq!(entry.failure(), Some(kind), "{key:?}");
                assert_eq!(classify(entry.raw()), Some(kind), "{key:?}");
                assert!(!entry.raw().success(), "{key:?} {kind:?}：旧数据不再留");
                assert_eq!(entry.last_attempt_at(), 2_000);
                assert_eq!(
                    entry.shown_at(2_000).map(QuotaRaw::success),
                    Some(false),
                    "{key:?} {kind:?}：确定性失败立即透出"
                );
            }
        }

        // WorkBuddy 的结果自己只分「没登录」和「没查成」，类别记在条目上
        let key = QuotaSourceKey::account(QuotaAccountService::Workbuddy, "wb");
        let store = QuotaStore::new();
        store.put_error_at(key.clone(), &QuotaFetchError::no_credentials("gone"), 1);
        let entry = store.get(&key).unwrap();
        assert_eq!(entry.failure(), Some(NoCredentials));
        assert_eq!(classify(entry.raw()), Some(NoCredentials));
    }

    /// 已经是确定性失败的条目，后来的瞬时失败（报错或结果）不把它降级：原因、原始结果都
    /// 留着，只推进尝试时间。
    #[test]
    fn transient_failures_do_not_downgrade_a_deterministic_failure() {
        use QuotaFailureKind::*;
        let key = QuotaSourceKey::account(QuotaAccountService::Codex, "a");
        let cases: [(&str, SubscriptionQuota, QuotaFailureKind); 3] = [
            ("登录过期", expired_quota(), LoginExpired),
            (
                "没登录",
                SubscriptionQuota::not_found("codex"),
                NoCredentials,
            ),
            ("配置错误", fake_quota(false), ConfigError),
        ];
        for (name, raw, kind) in cases {
            for by_error in [true, false] {
                let store = QuotaStore::new();
                store.put_at(key.clone(), raw.clone().into(), 1_000);
                if by_error {
                    store.put_error_at(key.clone(), &transport("timed out"), 2_000);
                } else {
                    store.put_at(key.clone(), transient_quota().into(), 2_000);
                }
                let entry = store.get(&key).unwrap();
                assert_eq!(entry.failure(), Some(kind), "{name}");
                assert_eq!(classify(entry.raw()), Some(kind), "{name}");
                assert_eq!(entry.last_attempt_at(), 2_000, "{name}");
                assert!(entry.shown_at(2_000).is_some(), "{name}：照旧按原因显示");
            }
        }

        // 确定性的报错落在已有的确定性失败上：换成新的原因
        let store = QuotaStore::new();
        store.put_at(key.clone(), expired_quota().into(), 1_000);
        store.put_error_at(key.clone(), &QuotaFetchError::no_credentials("gone"), 2_000);
        assert_eq!(store.get(&key).unwrap().failure(), Some(NoCredentials));
    }

    /// 带着「查不了」类别的成功数据（给的是上次查到的）：照常展示，但不算一次新的成功。
    #[test]
    fn unavailable_result_is_shown_without_counting_as_a_success() {
        let store = QuotaStore::new();
        let key = QuotaSourceKey::account(QuotaAccountService::Agy, "a");
        store.put_at(key.clone(), fake_quota(true).unavailable().into(), 1_000);
        let entry = store.get(&key).unwrap();
        assert_eq!(entry.failure(), Some(QuotaFailureKind::Unavailable));
        assert_eq!(entry.last_success_at(), None);
        assert_eq!(
            entry
                .shown_at(1_000 + KEEP_LAST_GOOD_MS * 3)
                .map(QuotaRaw::success),
            Some(true)
        );
    }

    #[test]
    fn put_stamps_the_current_time() {
        let store = QuotaStore::new();
        let key = QuotaSourceKey::provider(AppType::Claude, "p");
        let before = chrono::Utc::now().timestamp_millis();
        store.put(key.clone(), fake_result());
        let (success_at, attempt_at) = store
            .with_entry(&key, |e| (e.last_success_at(), e.last_attempt_at()))
            .unwrap();
        assert!(attempt_at >= before);
        assert_eq!(success_at, Some(attempt_at));
    }

    #[test]
    fn invalidate_all_clears_every_kind_of_key() {
        let store = QuotaStore::new();
        let keys = [
            QuotaSourceKey::client_login(AppType::Claude),
            QuotaSourceKey::account(QuotaAccountService::Codex, "account-1"),
            QuotaSourceKey::account(QuotaAccountService::Claude, "account-1"),
            QuotaSourceKey::account(QuotaAccountService::Xai, "account-1"),
            QuotaSourceKey::account(QuotaAccountService::Agy, "account-1"),
        ];
        for key in &keys {
            store.put(key.clone(), fake_quota(true));
        }
        let script = QuotaSourceKey::provider(AppType::Codex, "provider");
        store.put(script.clone(), fake_result());
        assert_eq!(store.snapshot().len(), keys.len() + 1);

        store.invalidate_all();

        assert!(keys.iter().all(|key| !store.contains(key)));
        assert!(!store.contains(&script));
        assert!(store.snapshot().is_empty());
    }

    #[test]
    fn snapshot_lists_newest_first_without_raw_content() {
        let store = QuotaStore::new();
        let failed = QuotaSourceKey::client_login(AppType::Claude);
        let script = QuotaSourceKey::provider(AppType::Codex, "pid");
        store.put_at(failed.clone(), fake_quota(false).into(), 10);
        store.put_at(script.clone(), fake_result().into(), 20);

        let snapshot = store.snapshot();
        assert_eq!(
            snapshot,
            vec![
                QuotaEntrySummary {
                    key: script,
                    shape: QuotaShape::Script,
                    success: true,
                    last_success_at: Some(20),
                    last_attempt_at: 20,
                    failure: None,
                    shown: true,
                },
                QuotaEntrySummary {
                    key: failed,
                    shape: QuotaShape::Subscription,
                    success: false,
                    last_success_at: None,
                    last_attempt_at: 10,
                    failure: Some(QuotaFailureKind::ConfigError),
                    shown: true,
                },
            ]
        );
        let json = serde_json::to_string(&snapshot).expect("serialize snapshot");
        assert!(!json.contains("boom") && !json.contains("secret hint"));
        assert!(json.contains("\"lastAttemptAt\":10") && json.contains("\"kind\":\"provider\""));
    }

    /// 摘要里的「还在不在展示」：瞬时失败后，上一次成功的结果过了展示窗口就不再展示。
    #[test]
    fn snapshot_says_whether_each_entry_is_still_shown() {
        let store = QuotaStore::new();
        let key = QuotaSourceKey::provider(AppType::Codex, "pid");
        store.put_at(key.clone(), fake_result().into(), 0);
        store.put_error_at(key.clone(), &QuotaFetchError::transient("timed out"), 1_000);

        let shown = |now| store.snapshot_at(now)[0].shown;
        assert!(shown(KEEP_LAST_GOOD_MS - 1));
        assert!(!shown(KEEP_LAST_GOOD_MS));
        let summary = &store.snapshot_at(KEEP_LAST_GOOD_MS)[0];
        assert!(summary.success, "仓库里留着的还是那份成功数据");
        assert_eq!(summary.failure, Some(QuotaFailureKind::Transient));
    }

    /// 条目里留着一次确定性失败（界面写着「登录过期 · xx 前查询」）时再来瞬时失败：写的
    /// 还是那次失败，它的时间也留着——不论这次瞬时失败是带结果的还是传输层报错。留着的
    /// 是数据时，传输层报错没有「什么时候查的」。
    #[test]
    fn a_kept_deterministic_failure_keeps_its_query_time_through_transient_failures() {
        let store = QuotaStore::new();
        let key = QuotaSourceKey::client_login(AppType::Claude);
        let mut expired = expired_quota();
        expired.queried_at = Some(900);
        store.put_at(key.clone(), expired.into(), 1_000);
        assert_eq!(store.get(&key).unwrap().failure_queried_at(), Some(900));

        store.put_error_at(key.clone(), &transport("offline"), 2_000);
        let entry = store.get(&key).unwrap();
        assert_eq!(entry.failure(), Some(QuotaFailureKind::LoginExpired));
        assert_eq!(entry.last_attempt_at(), 2_000);
        assert_eq!(entry.failure_queried_at(), Some(900), "时间戳没有消失");

        let mut flaky = transient_quota();
        flaky.queried_at = Some(2_900);
        store.put_at(key.clone(), flaky.into(), 3_000);
        let entry = store.get(&key).unwrap();
        assert_eq!(entry.failure(), Some(QuotaFailureKind::LoginExpired));
        assert_eq!(entry.failure_queried_at(), Some(900));

        // 留着的是上一次成功的数据：带结果的瞬时失败记它自己的时间，传输层报错没有
        let good = QuotaSourceKey::client_login(AppType::Codex);
        store.put_at(good.clone(), fake_quota(true).into(), 1_000);
        let mut flaky = transient_quota();
        flaky.queried_at = Some(1_900);
        store.put_at(good.clone(), flaky.into(), 2_000);
        assert_eq!(store.get(&good).unwrap().failure_queried_at(), Some(1_900));
        store.put_error_at(good.clone(), &transport("offline"), 3_000);
        assert_eq!(store.get(&good).unwrap().failure_queried_at(), None);
    }

    /// 复用的 WorkBuddy 快照还标着「当前登录」而登录已经换了：仓库里那份改成「不是当前
    /// 登录、现在查不了」，数据和时间留着；改过一次、别的形状、不在仓库里的键都不动。
    #[test]
    fn a_stored_workbuddy_snapshot_can_be_marked_as_no_longer_current() {
        let store = QuotaStore::new();
        let key = QuotaSourceKey::account(QuotaAccountService::Workbuddy, "u-1");
        store.put_at(key.clone(), workbuddy(4.0).into(), 1_000);
        assert_eq!(store.get(&key).unwrap().failure(), None);

        assert!(store.mark_workbuddy_not_current(&key));
        let entry = store.get(&key).unwrap();
        assert_eq!(entry.failure(), Some(QuotaFailureKind::Unavailable));
        assert_eq!(
            (entry.last_success_at(), entry.last_attempt_at()),
            (Some(1_000), 1_000),
            "不是一次查询：时间不动"
        );
        let Some(QuotaRaw::Workbuddy(quota)) = entry.shown_at(1_000).cloned() else {
            panic!("still shown");
        };
        assert!(!quota.current);
        assert_eq!(quota.unavailable, Some(QuotaUnavailable::NotCurrent));
        assert_eq!(quota.snapshot, workbuddy(4.0).snapshot);

        assert!(!store.mark_workbuddy_not_current(&key), "已经改过");
        let other = QuotaSourceKey::client_login(AppType::Claude);
        store.put_at(other.clone(), fake_quota(true).into(), 1_000);
        assert!(!store.mark_workbuddy_not_current(&other));
        assert_eq!(store.get(&other).unwrap().failure(), None);
        let missing = QuotaSourceKey::account(QuotaAccountService::Workbuddy, "nobody");
        assert!(!store.mark_workbuddy_not_current(&missing));
        assert!(!store.contains(&missing));
    }

    // ---------- 落盘 ----------

    use crate::services::codebuddy_account::CodebuddyQuota;
    use crate::services::workbuddy_account::quota::WorkBuddyQuotaSnapshot;

    fn codebuddy(lang: &'static str) -> CodebuddyQuota {
        let mut quota = CodebuddyQuota::failed(CredentialStatus::Valid, "");
        quota.success = true;
        quota.error = None;
        quota.plan_name = Some("Pro".to_string());
        quota.total = 100.0;
        quota.remaining = 40.0;
        quota.used = 60.0;
        quota.queried_at = Some(5);
        quota.lang = lang;
        quota
    }

    fn workbuddy(remaining: f64) -> WorkBuddyQuota {
        WorkBuddyQuota {
            snapshot: Some(WorkBuddyQuotaSnapshot {
                plan_name: Some("体验版".to_string()),
                is_paid: false,
                total: 10.0,
                remaining,
                used: 10.0 - remaining,
                unlimited: false,
                queried_at: 7,
                expiries: None,
            }),
            current: true,
            unavailable: None,
            error: None,
        }
    }

    fn script_result() -> UsageResult {
        serde_json::from_value(serde_json::json!({
            "success": true,
            "data": [
                { "planName": "five_hour", "used": 38.0, "total": 100.0, "unit": "%" },
                { "planName": "extra", "isValid": false, "invalidMessage": "expired" }
            ]
        }))
        .expect("script fixture")
    }

    /// 仓库现在的全部内容，按落盘的样子（键的 JSON → 条目的 JSON），拿来比两个仓库一不一样。
    fn stored(store: &QuotaStore) -> std::collections::BTreeMap<String, serde_json::Value> {
        store
            .entries
            .read()
            .unwrap()
            .iter()
            .map(|(key, entry)| {
                (
                    serde_json::to_string(key).unwrap(),
                    serde_json::to_value(StoredEntry::of(key, entry)).unwrap(),
                )
            })
            .collect()
    }

    fn file_text(dir: &Path) -> String {
        std::fs::read_to_string(dir.join(persist::FILE_NAME)).expect("store file")
    }

    /// 每种形状的结果连同条目的全部状态（成功、瞬时失败盖在成功上、确定性失败、传输层
    /// 报错、另外留着的上一次数据）写下去再读回来，一样不差。
    #[test]
    fn persisted_store_round_trips_every_shape_with_its_whole_state() {
        let dir = tempfile::tempdir().unwrap();
        let store = QuotaStore::open_at(dir.path(), 10_000);
        assert!(stored(&store).is_empty());

        let claude = QuotaSourceKey::client_login(AppType::Claude);
        let script = QuotaSourceKey::provider(AppType::Codex, "pid");
        let copilot_key = QuotaSourceKey::account(QuotaAccountService::Copilot, "octo");
        let codebuddy_key = QuotaSourceKey::account(QuotaAccountService::Codebuddy, "cb");
        let workbuddy_key = QuotaSourceKey::account(QuotaAccountService::Workbuddy, "wb");
        let agy = QuotaSourceKey::account(QuotaAccountService::Agy, "alice");
        let failed_key = QuotaSourceKey::account(QuotaAccountService::Codex, "expired");
        let transport_key = QuotaSourceKey::provider(AppType::Claude, "offline");

        // 成功之后一次瞬时失败：数据、两个时间、那次失败的报错和时间都在
        store.put_at(claude.clone(), fake_quota(true).into(), 1_000);
        store.put_at(claude.clone(), transient_quota().into(), 2_000);
        store.put_at(script.clone(), script_result().into(), 1_100);
        store.put_at(copilot_key.clone(), copilot(120).into(), 1_200);
        store.put_at(codebuddy_key.clone(), codebuddy("en").into(), 1_300);
        store.put_at(workbuddy_key.clone(), workbuddy(4.0).into(), 1_400);
        // 只有当前登着的号能查的账号：没查成之后上一次的数据另外留着
        store.put_at(agy.clone(), fake_quota(true).into(), 1_500);
        store.put_error_at(
            agy.clone(),
            &QuotaFetchError::config("agy not installed"),
            1_600,
        );
        store.put_at(failed_key.clone(), expired_quota().into(), 1_700);
        store.put_error_at(transport_key.clone(), &transport("connection reset"), 1_800);

        let before = stored(&store);
        assert_eq!(before.len(), 8);
        store.flush();
        let file: serde_json::Value = serde_json::from_str(&file_text(dir.path())).unwrap();
        assert_eq!(file["version"], 1);
        assert_eq!(file["entries"].as_array().map(Vec::len), Some(8));

        let reopened = QuotaStore::open_at(dir.path(), 10_000);
        assert_eq!(stored(&reopened), before);

        let entry = reopened.get(&claude).unwrap();
        assert_eq!(entry.failure(), Some(QuotaFailureKind::Transient));
        assert_eq!(
            (entry.last_success_at(), entry.last_attempt_at()),
            (Some(1_000), 2_000)
        );
        assert!(entry.raw().success());
        assert_eq!(entry.transient_message(), Some("boom"));
        for (key, shape) in [
            (&script, QuotaShape::Script),
            (&copilot_key, QuotaShape::Copilot),
            (&codebuddy_key, QuotaShape::Codebuddy),
            (&workbuddy_key, QuotaShape::Workbuddy),
        ] {
            let entry = reopened.get(key).unwrap();
            assert_eq!(entry.raw().shape(), shape);
            assert!(entry.raw().success(), "{key:?}");
            assert_eq!(entry.failure(), None, "{key:?}");
        }
        assert_eq!(copilot_remaining(&reopened, &copilot_key), Some(120));
        // 套餐名是按哪种语言查的不随结果下发，落盘时另外记着
        let lang = reopened.with_entry(&codebuddy_key, |entry| match entry.raw() {
            QuotaRaw::Codebuddy(quota) => quota.lang,
            _ => "",
        });
        assert_eq!(lang, Some("en"));
        let entry = reopened.get(&agy).unwrap();
        assert_eq!(entry.failure(), Some(QuotaFailureKind::ConfigError));
        assert!(!entry.raw().success());
        assert!(reopened.last_known(&agy).is_some_and(|raw| raw.success()));
        assert_eq!(
            reopened.get(&failed_key).unwrap().failure(),
            Some(QuotaFailureKind::LoginExpired)
        );
        let entry = reopened.get(&transport_key).unwrap();
        assert_eq!(entry.failure(), Some(QuotaFailureKind::Transient));
        assert_eq!(
            entry.raw().failure_message().as_deref(),
            Some("connection reset")
        );
    }

    /// 重启之后「上一次的结果再显示 10 分钟」按记下的成功时间接着算，不是从重启那一刻
    /// 重新算。
    #[test]
    fn keep_last_good_window_continues_from_the_recorded_time_after_a_restart() {
        let dir = tempfile::tempdir().unwrap();
        let key = QuotaSourceKey::client_login(AppType::Claude);
        {
            let store = QuotaStore::open_at(dir.path(), 2_000);
            store.put_at(key.clone(), fake_quota(true).into(), 1_000);
            store.put_at(key.clone(), transient_quota().into(), 2_000);
            // 不显式落盘：仓库没了的时候补最后一次写
        }
        let restarted_at = 1_000 + KEEP_LAST_GOOD_MS - 60_000;
        let reopened = QuotaStore::open_at(dir.path(), restarted_at);
        let entry = reopened.get(&key).expect("loaded");
        assert_eq!(
            (entry.last_success_at(), entry.last_attempt_at()),
            (Some(1_000), 2_000)
        );
        let shown = |now| entry.shown_at(now).map(QuotaRaw::success);
        assert_eq!(shown(restarted_at), Some(true));
        assert_eq!(shown(1_000 + KEEP_LAST_GOOD_MS - 1), Some(true));
        assert_eq!(
            shown(1_000 + KEEP_LAST_GOOD_MS),
            None,
            "窗口没有因为重启变长"
        );
        // 诊断里也是原来的时间
        let summary = reopened.snapshot_at(restarted_at);
        assert_eq!(summary[0].last_success_at, Some(1_000));
        assert!(summary[0].shown);
    }

    /// 读不出来的文件不挡启动：损坏、版本不认识的整份不要，单条坏的只跳过那一条；之后
    /// 照常写。
    #[test]
    fn unreadable_store_files_are_ignored_and_bad_entries_skipped() {
        let key = QuotaSourceKey::client_login(AppType::Claude);
        let good = {
            let store = QuotaStore::new();
            store.put_at(key.clone(), fake_quota(true).into(), 1_000);
            let entries = store.entries.read().unwrap();
            serde_json::to_value(StoredEntry::of(&key, &entries[&key])).unwrap()
        };
        let open_with = |text: &str| {
            let dir = tempfile::tempdir().unwrap();
            std::fs::write(dir.path().join(persist::FILE_NAME), text).unwrap();
            let store = QuotaStore::open_at(dir.path(), 2_000);
            (dir, store)
        };

        for broken in ["", "not json", "{\"version\":1", "[]", "{\"version\":1}"] {
            let (dir, store) = open_with(broken);
            assert!(stored(&store).is_empty(), "{broken}");
            // 坏文件不挡后面的写
            store.put_at(key.clone(), fake_quota(true).into(), 3_000);
            store.flush();
            assert!(QuotaStore::open_at(dir.path(), 4_000).contains(&key));
        }

        let future = serde_json::json!({ "version": 2, "entries": [good] }).to_string();
        assert!(stored(&open_with(&future).1).is_empty());

        // 单条坏的：不是对象、缺字段、键认不出来、形状认不出来、形状和键对不上
        let mut wrong_shape = good.clone();
        wrong_shape["raw"] = serde_json::json!({ "shape": "script", "data": { "success": true } });
        let mut unknown_shape = good.clone();
        unknown_shape["raw"]["shape"] = "telepathy".into();
        let mut unknown_key = good.clone();
        unknown_key["key"] = serde_json::json!({ "kind": "nowhere" });
        let mixed = serde_json::json!({
            "version": 1,
            "entries": [
                7,
                { "key": good["key"] },
                wrong_shape,
                unknown_shape,
                unknown_key,
                good,
            ]
        })
        .to_string();
        let (_dir, store) = open_with(&mixed);
        assert_eq!(stored(&store).len(), 1);
        assert_eq!(store.get(&key).unwrap().last_success_at(), Some(1_000));
    }

    /// 清掉的快照文件里也没有了（`forget_*` 走的都是这几个方法）。
    #[test]
    fn forgotten_entries_leave_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let store = QuotaStore::open_at(dir.path(), 1_000);
        let keys = [
            QuotaSourceKey::client_login(AppType::Claude),
            QuotaSourceKey::account(QuotaAccountService::Codex, "alice"),
            QuotaSourceKey::account(QuotaAccountService::Codex, "bob"),
            QuotaSourceKey::provider(AppType::Claude, "pid"),
        ];
        let held = |dir: &Path| -> Vec<bool> {
            let reopened = QuotaStore::open_at(dir, 1_000);
            keys.iter().map(|key| reopened.contains(key)).collect()
        };
        store.put_at(keys[0].clone(), fake_quota(true).into(), 1_000);
        store.put_at(keys[1].clone(), fake_quota(true).into(), 1_000);
        store.put_at(keys[2].clone(), fake_quota(true).into(), 1_000);
        store.put_at(keys[3].clone(), fake_result().into(), 1_000);
        store.flush();
        assert_eq!(held(dir.path()), [true, true, true, true]);

        store.invalidate(&keys[0]);
        store.flush();
        assert_eq!(held(dir.path()), [false, true, true, true]);

        store.remove_where(|key| matches!(key, QuotaSourceKey::Account { .. }));
        store.flush();
        assert_eq!(held(dir.path()), [false, false, false, true]);

        store.invalidate_all();
        store.flush();
        assert_eq!(held(dir.path()), [false, false, false, false]);
        let file: serde_json::Value = serde_json::from_str(&file_text(dir.path())).unwrap();
        assert_eq!(file["entries"], serde_json::json!([]));
    }

    fn object_keys(value: &serde_json::Value, into: &mut Vec<String>) {
        match value {
            serde_json::Value::Object(map) => {
                for (key, value) in map {
                    into.push(key.clone());
                    object_keys(value, into);
                }
            }
            serde_json::Value::Array(items) => {
                items.iter().for_each(|item| object_keys(item, into))
            }
            _ => {}
        }
    }

    /// 文件里没有凭据：没有哪个字段是放令牌 / Key / 脚本的，报错原文里带出来的也在落盘
    /// 前去掉了（内存里、界面上的那份原样）。
    #[test]
    fn the_store_file_holds_no_credentials() {
        const SECRET: &str = "sk-live-0123456789abcdefSECRET";
        let dir = tempfile::tempdir().unwrap();
        let store = QuotaStore::open_at(dir.path(), 1_000);
        let leaky = format!(
            "error sending request for url (https://api.example.com/usage?key={SECRET}): \
             Authorization: Bearer {SECRET}"
        );

        let mut quota = fake_quota(false);
        quota.error = Some(leaky.clone());
        quota.credential_message = Some(format!("token={SECRET}"));
        let login = QuotaSourceKey::client_login(AppType::Claude);
        store.put_at(login.clone(), quota.into(), 1_000);

        let mut result = script_result();
        result.success = false;
        result.error = Some(leaky.clone());
        if let Some(plans) = result.data.as_mut() {
            plans[1].invalid_message = Some(leaky.clone());
            // 脚本自己给的自由文本也可能带出 Key
            plans[0].plan_name = Some(format!("plan {SECRET}"));
            plans[0].extra = Some(format!("api_key={SECRET}"));
            plans[0].unit = Some(SECRET.to_string());
        }
        store.put_at(
            QuotaSourceKey::provider(AppType::Claude, "pid"),
            result.into(),
            1_000,
        );

        let mut copilot_failed = copilot(1);
        copilot_failed.usage = None;
        copilot_failed.error = Some(leaky.clone());
        store.put_at(
            QuotaSourceKey::account(QuotaAccountService::Copilot, "octo"),
            copilot_failed.into(),
            1_000,
        );
        let mut codebuddy_failed = codebuddy("zh");
        codebuddy_failed.success = false;
        codebuddy_failed.error = Some(leaky.clone());
        store.put_at(
            QuotaSourceKey::account(QuotaAccountService::Codebuddy, "cb"),
            codebuddy_failed.into(),
            1_000,
        );
        let mut workbuddy_failed = workbuddy(4.0);
        workbuddy_failed.unavailable = Some(QuotaUnavailable::Failed);
        workbuddy_failed.error = Some(leaky.clone());
        store.put_at(
            QuotaSourceKey::account(QuotaAccountService::Workbuddy, "wb"),
            workbuddy_failed.into(),
            1_000,
        );
        // 传输层报错、瞬时失败盖在成功上的那句报错、另外留着的上一次数据
        store.put_error_at(
            QuotaSourceKey::provider(AppType::Codex, "offline"),
            &transport(&leaky),
            1_000,
        );
        let kept = QuotaSourceKey::client_login(AppType::Codex);
        store.put_at(kept.clone(), fake_quota(true).into(), 1_000);
        let mut transient = transient_quota();
        transient.error = Some(leaky.clone());
        store.put_at(kept, transient.into(), 1_100);
        let agy = QuotaSourceKey::account(QuotaAccountService::Agy, "alice");
        store.put_at(agy.clone(), fake_quota(true).into(), 1_000);
        store.put_error_at(agy, &QuotaFetchError::config(leaky.clone()), 1_100);
        store.flush();

        let text = file_text(dir.path());
        assert!(!text.contains(SECRET), "{text}");
        assert!(!text.contains("0123456789abcdef"), "{text}");
        // 内存里那份不动：界面照常显示原文
        let shown = store.with_entry(&login, |entry| entry.raw().failure_message());
        assert_eq!(shown.flatten().as_deref(), Some(leaky.as_str()));

        // 没有放凭据、脚本的字段（凭据的状态和提示语是描述，不是凭据）
        let mut keys = Vec::new();
        object_keys(&serde_json::from_str(&text).unwrap(), &mut keys);
        assert!(keys.len() > 50, "{keys:?}");
        const FORBIDDEN: [&str; 11] = [
            "token",
            "secret",
            "password",
            "cookie",
            "apikey",
            "api_key",
            "authorization",
            "bearer",
            "script",
            "code",
            "credential",
        ];
        const DESCRIPTIONS: [&str; 2] = ["credential_status", "credential_message"];
        for key in keys {
            let lower = key.to_ascii_lowercase();
            let snake = lower.replace("credentialstatus", "credential_status");
            let snake = snake.replace("credentialmessage", "credential_message");
            assert!(
                DESCRIPTIONS.contains(&snake.as_str())
                    || !FORBIDDEN.iter().any(|word| lower.contains(word)),
                "field `{key}` looks like it could hold a credential"
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn the_store_file_is_private() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        let store = QuotaStore::open_at(dir.path(), 1_000);
        store.put_at(
            QuotaSourceKey::client_login(AppType::Claude),
            fake_quota(true).into(),
            1_000,
        );
        store.flush();
        let mode = std::fs::metadata(dir.path().join(persist::FILE_NAME))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
    }

    /// 变更之后不用谁来催，后台线程自己把它写下去；几个线程同时改，最后落在文件里的是
    /// 全部改完之后的样子（不丢最后一次）。
    #[test]
    fn concurrent_changes_all_reach_the_file() {
        const WRITERS: usize = 8;
        const ROUNDS: i64 = 40;
        let dir = tempfile::tempdir().unwrap();
        let store = QuotaStore::open_at(dir.path(), 1_000);
        let key = |writer: usize| QuotaSourceKey::provider(AppType::Claude, format!("p{writer}"));
        std::thread::scope(|scope| {
            for writer in 0..WRITERS {
                let store = &store;
                scope.spawn(move || {
                    for round in 1..=ROUNDS {
                        store.put_at(key(writer), fake_result().into(), round);
                        if round % 7 == 0 {
                            store.flush();
                        }
                    }
                });
            }
        });
        let last_attempts = |dir: &Path| -> Vec<Option<i64>> {
            let reopened = QuotaStore::new();
            if let Loaded::Entries(entries) =
                persist::load::<StoredEntry>(&dir.join(persist::FILE_NAME))
            {
                let mut held = reopened.entries.write().unwrap();
                held.extend(entries.into_iter().filter_map(StoredEntry::into_entry));
            }
            (0..WRITERS)
                .map(|writer| {
                    reopened
                        .get(&key(writer))
                        .map(|entry| entry.last_attempt_at())
                })
                .collect()
        };
        // 没有显式落盘：等后台线程（去抖之后）写完
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        let expected = vec![Some(ROUNDS); WRITERS];
        while last_attempts(dir.path()) != expected {
            assert!(
                std::time::Instant::now() < deadline,
                "the background writer never wrote the final state: {:?}",
                last_attempts(dir.path())
            );
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        // 写下去之后再改一次、马上落盘：文件里就是这最后一次
        store.put_at(key(0), fake_result().into(), ROUNDS + 1);
        store.flush();
        assert_eq!(last_attempts(dir.path())[0], Some(ROUNDS + 1));
    }

    /// 只在内存里的仓库（测试、临时算展示模型用的）不碰任何文件。
    #[test]
    fn the_in_memory_store_never_touches_the_disk() {
        let store = QuotaStore::new();
        assert!(store.writer.is_none());
        store.put(
            QuotaSourceKey::client_login(AppType::Claude),
            fake_quota(true),
        );
        store.flush();
        let state_store = crate::store::AppState::new(std::sync::Arc::new(
            crate::database::Database::memory().expect("memory db"),
        ))
        .quota_store;
        assert!(state_store.writer.is_none());
    }

    /// 太久没查过的条目载入时不要（没有卡、没有账号再读它）；丢了之后文件跟着更新。
    #[test]
    fn entries_nobody_refreshed_for_a_month_are_dropped_on_load() {
        let dir = tempfile::tempdir().unwrap();
        let old = QuotaSourceKey::account(QuotaAccountService::Codex, "old");
        let recent = QuotaSourceKey::account(QuotaAccountService::Codex, "recent");
        let store = QuotaStore::open_at(dir.path(), 0);
        store.put_at(old.clone(), fake_quota(true).into(), 1_000);
        store.put_at(recent.clone(), fake_quota(true).into(), 2_000);
        drop(store);

        let reopened = QuotaStore::open_at(dir.path(), 1_000 + STALE_AFTER_MS);
        assert!(!reopened.contains(&old));
        assert!(reopened.contains(&recent));
        reopened.flush();
        assert!(!file_text(dir.path()).contains("\"old\""));
    }

    /// 这一版之前落在账号表里的额度备份：仓库文件还不存在时导入一次，带着「现在查不了」
    /// （不算一次查询，下一次刷新照常去查）；账号文件原样不动；之后只认仓库文件。
    #[test]
    fn legacy_account_file_backups_are_imported_once() {
        let dir = tempfile::tempdir().unwrap();
        let agy_file = dir.path().join("agy_accounts.json");
        let workbuddy_file = dir.path().join("workbuddy_accounts.json");
        let agy_text = serde_json::json!({
            "accounts": {
                "alice": {
                    "sub": "alice",
                    "credential": { "refresh_token": "keep-me" },
                    "authenticated_at": 1,
                    "last_quota": fake_quota(true),
                },
                "bob": { "sub": "bob", "credential": {}, "authenticated_at": 1 },
                "carol": { "sub": "carol", "credential": {}, "last_quota": "garbage" }
            }
        })
        .to_string();
        let workbuddy_text = serde_json::json!({
            "accounts": {
                "u-1": { "bundle": {}, "quota": workbuddy(4.0).snapshot },
                "u-2": { "bundle": {} }
            }
        })
        .to_string();
        std::fs::write(&agy_file, &agy_text).unwrap();
        std::fs::write(&workbuddy_file, &workbuddy_text).unwrap();

        let alice = QuotaSourceKey::account(QuotaAccountService::Agy, "alice");
        let u1 = QuotaSourceKey::account(QuotaAccountService::Workbuddy, "u-1");
        let store = QuotaStore::open_at(dir.path(), 5_000);
        assert_eq!(stored(&store).len(), 2);
        let entry = store.get(&alice).unwrap();
        assert_eq!(entry.failure(), Some(QuotaFailureKind::Unavailable));
        assert_eq!(entry.last_success_at(), None, "不算一次成功的查询");
        assert!(entry.shown_at(5_000).is_some(), "照常展示");
        assert!(store.last_known(&alice).is_some());
        let entry = store.get(&u1).unwrap();
        assert_eq!(entry.failure(), Some(QuotaFailureKind::Unavailable));
        let snapshot = store
            .last_known(&u1)
            .and_then(QuotaRaw::into_workbuddy)
            .and_then(|quota| quota.snapshot);
        assert_eq!(snapshot, workbuddy(4.0).snapshot);
        drop(store);

        // 账号文件一个字节都没动；仓库文件里没有账号文件的别的字段
        assert_eq!(std::fs::read_to_string(&agy_file).unwrap(), agy_text);
        assert_eq!(
            std::fs::read_to_string(&workbuddy_file).unwrap(),
            workbuddy_text
        );
        assert!(!file_text(dir.path()).contains("keep-me"));

        // 仓库文件有了之后不再导入：清掉的不会从账号文件里回来
        let store = QuotaStore::open_at(dir.path(), 6_000);
        assert_eq!(stored(&store).len(), 2);
        store.invalidate(&alice);
        drop(store);
        let store = QuotaStore::open_at(dir.path(), 7_000);
        assert!(!store.contains(&alice));
        assert!(store.contains(&u1));
    }

    /// 读回来的客户端登录的额度（哪个应用的都一样）按「上次查到的」算：照常显示，不算
    /// 新——应用关着的时候登录可能换了。账号键、按供应商存的键、客户端登录键下的失败
    /// 记录原样。
    #[test]
    fn reloaded_client_login_quota_counts_as_last_known() {
        let dir = tempfile::tempdir().unwrap();
        let logins = [
            AppType::Agy,
            AppType::Claude,
            AppType::Codex,
            AppType::GrokBuild,
        ]
        .map(QuotaSourceKey::client_login);
        let failed = QuotaSourceKey::client_login(AppType::Gemini);
        let account = QuotaSourceKey::account(QuotaAccountService::Codex, "alice");
        let provider = QuotaSourceKey::provider(AppType::Claude, "relay");
        let store = QuotaStore::open_at(dir.path(), 1_000);
        for key in logins.iter().chain([&account]) {
            store.put_at(key.clone(), fake_quota(true).into(), 1_000);
        }
        store.put_at(failed.clone(), expired_quota().into(), 1_000);
        store.put_at(provider.clone(), fake_result().into(), 1_000);
        drop(store);

        let reopened = QuotaStore::open_at(dir.path(), 2_000);
        for key in &logins {
            let entry = reopened.get(key).unwrap();
            assert!(
                entry.shown_at(2_000).is_some_and(QuotaRaw::success),
                "{key:?}"
            );
            assert_eq!(
                entry.failure(),
                Some(QuotaFailureKind::Unavailable),
                "{key:?}"
            );
            assert_eq!(entry.last_attempt_at(), 1_000);
        }
        assert_eq!(reopened.get(&account).unwrap().failure(), None);
        assert_eq!(reopened.get(&provider).unwrap().failure(), None);
        assert_eq!(
            reopened.get(&failed).unwrap().failure(),
            Some(QuotaFailureKind::LoginExpired)
        );
    }
}
