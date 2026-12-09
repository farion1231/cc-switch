//! 额度的展示模型：仓库里的一条快照 → 「要画什么」，不带任何文案。
//!
//! 原始结果有五种形状（[`QuotaRaw`]），每种怎么读出档位、百分比、重置时间、余额、套餐名、
//! 失败原因，只在这里解释一遍。展示面（托盘菜单、托盘面板，以及以后的小组件、状态栏、命令行、
//! 本地 HTTP）拿到的是 [`QuotaPresentation`]：每一行是什么（[`QuotaLineSubject`]）、数值
//! （[`QuotaLineValue`]）、什么时候重置、是不是快用完，外加套餐名、失败类别、查询时间、
//! 给的是不是上一次的结果。各展示面只把它换成自己语言的文字，不再看原始结果。
//!
//! 入口：[`view_for_key`]（按来源键），只读仓库。

use serde::Serialize;

use super::copilot::CopilotQuota;
use super::failure::{QuotaFailureKind, KEEP_LAST_GOOD_MS};
use super::key::QuotaSourceKey;
use super::store::{QuotaEntry, QuotaRaw, QuotaShape, QuotaStore};
use crate::provider::{UsageData, UsageResult};
use crate::proxy::providers::copilot_auth::QuotaDetail;
use crate::services::subscription::SubscriptionQuota;
use crate::services::workbuddy_account::quota::{QuotaUnavailable, WorkBuddyCreditExpiry};

/// 额度剩余不到这个百分比算「快用完」（和前端 `quotaRules.WARN_BELOW_PERCENT` 一致）。
pub const WARN_BELOW_PERCENT: f64 = 20.0;

/// 合并显示的档：周限额的几个别名是一组，Fable 单列；月窗口里 Codex 免费版的 30 天窗口也算
/// （#3651）。只画一行的展示面每组只画用得最多的那一档（[`QuotaViewLine::group_worst`]）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum TierGroup {
    FiveHour,
    Weekly,
    Fable,
    Monthly,
    KimiMonthlyTotal,
    KimiMonthlyCode,
    Credits,
    GeminiPro,
    GeminiFlash,
    GeminiFlashLite,
    Premium,
    /// Antigravity：Gemini、Claude/GPT（共用额度）各有 5 小时和每周两档，Pro 档另有 Argon 每周。
    /// 每档自成一组、各画一行，同主界面卡片（曾按模型合成一组、只画用得多的那档，周限就看不到了）。
    AgyGeminiFiveHour,
    AgyGeminiWeekly,
    AgyThirdPartyFiveHour,
    AgyThirdPartyWeekly,
    AgyArgon,
}

/// 每组认哪些档名；额度行按这里的顺序排。
const TIER_GROUPS: &[(TierGroup, &[&str])] = {
    use crate::services::subscription as s;
    &[
        (TierGroup::FiveHour, &[s::TIER_FIVE_HOUR]),
        (
            TierGroup::Weekly,
            &[
                s::TIER_WEEKLY_LIMIT,
                s::TIER_SEVEN_DAY,
                s::TIER_SEVEN_DAY_OPUS,
                s::TIER_SEVEN_DAY_SONNET,
            ],
        ),
        (TierGroup::Fable, &[s::TIER_SEVEN_DAY_FABLE]),
        (TierGroup::Monthly, &[s::TIER_MONTHLY, s::TIER_THIRTY_DAY]),
        (TierGroup::KimiMonthlyTotal, &[s::TIER_KIMI_MONTHLY_TOTAL]),
        (TierGroup::KimiMonthlyCode, &[s::TIER_KIMI_MONTHLY_CODE]),
        (TierGroup::Credits, &[s::TIER_CREDITS]),
        (TierGroup::GeminiPro, &[s::TIER_GEMINI_PRO]),
        (TierGroup::GeminiFlash, &[s::TIER_GEMINI_FLASH]),
        (TierGroup::GeminiFlashLite, &[s::TIER_GEMINI_FLASH_LITE]),
        (TierGroup::Premium, &["premium"]),
        (
            TierGroup::AgyGeminiFiveHour,
            &[crate::services::subscription_agy::TIER_AGY_GEMINI_FIVE_HOUR],
        ),
        (
            TierGroup::AgyGeminiWeekly,
            &[crate::services::subscription_agy::TIER_AGY_GEMINI_WEEKLY],
        ),
        (
            TierGroup::AgyThirdPartyFiveHour,
            &[crate::services::subscription_agy::TIER_AGY_THIRD_PARTY_FIVE_HOUR],
        ),
        (
            TierGroup::AgyThirdPartyWeekly,
            &[crate::services::subscription_agy::TIER_AGY_THIRD_PARTY_WEEKLY],
        ),
        (
            TierGroup::AgyArgon,
            &[crate::services::subscription_agy::TIER_AGY_GEMINI_ARGON_WEEKLY],
        ),
    ]
};

fn is_known_tier(name: &str) -> bool {
    TIER_GROUPS.iter().any(|(_, names)| names.contains(&name))
}

/// 卡片右侧位置紧，这几档合成一行：只画其中一档（[`shown_on_card`]；展开、授权中心仍
/// 逐档列出，卡片上另有下拉）。和托盘的分组（[`TierGroup`]）不是一回事：Antigravity 的
/// Gemini 三档在卡片上是一行，在托盘上各占一行。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum CardTierGroup {
    /// Antigravity 的 Gemini：5 小时、每周、Argon 每周
    AgyGemini,
    /// Antigravity 的 Claude：5 小时、每周
    AgyThirdParty,
    /// Kimi 的两个月额度池
    KimiMonthly,
}

fn card_group_of(tier: &str) -> Option<CardTierGroup> {
    use crate::services::subscription as s;
    use crate::services::subscription_agy as agy;
    if [
        agy::TIER_AGY_GEMINI_FIVE_HOUR,
        agy::TIER_AGY_GEMINI_WEEKLY,
        agy::TIER_AGY_GEMINI_ARGON_WEEKLY,
    ]
    .contains(&tier)
    {
        Some(CardTierGroup::AgyGemini)
    } else if [
        agy::TIER_AGY_THIRD_PARTY_FIVE_HOUR,
        agy::TIER_AGY_THIRD_PARTY_WEEKLY,
    ]
    .contains(&tier)
    {
        Some(CardTierGroup::AgyThirdParty)
    } else if [s::TIER_KIMI_MONTHLY_TOTAL, s::TIER_KIMI_MONTHLY_CODE].contains(&tier) {
        Some(CardTierGroup::KimiMonthly)
    } else {
        None
    }
}

/// 订阅额度里卡片上不画的档（展开、授权中心照列）。
const HIDDEN_ON_CARD: &[&str] = &[crate::services::subscription::TIER_SEVEN_DAY_SONNET];

/// 排不进窗口长短的档（见 [`window_rank`]）。
pub const UNKNOWN_WINDOW: u8 = 9;

/// 档位窗口的长短，越小越短：卡片放不下逐档各一行时，第一行固定写窗口最短的那档。
/// Antigravity 的两个每周档在卡片上总是并进各自的组，没有排进来。
fn window_rank(tier: &str) -> u8 {
    use crate::services::subscription as s;
    use crate::services::subscription_agy as agy;
    const RANKS: &[(u8, &[&str])] = &[
        (
            0,
            &[
                s::TIER_FIVE_HOUR,
                agy::TIER_AGY_GEMINI_FIVE_HOUR,
                agy::TIER_AGY_THIRD_PARTY_FIVE_HOUR,
            ],
        ),
        (
            1,
            &[
                s::TIER_GEMINI_PRO,
                s::TIER_GEMINI_FLASH,
                s::TIER_GEMINI_FLASH_LITE,
            ],
        ),
        (
            2,
            &[
                s::TIER_SEVEN_DAY,
                s::TIER_SEVEN_DAY_FABLE,
                s::TIER_SEVEN_DAY_OPUS,
                s::TIER_SEVEN_DAY_SONNET,
                agy::TIER_AGY_GEMINI_ARGON_WEEKLY,
                s::TIER_WEEKLY_LIMIT,
            ],
        ),
        (
            3,
            &[
                s::TIER_THIRTY_DAY,
                s::TIER_MONTHLY,
                s::TIER_KIMI_MONTHLY_TOTAL,
                s::TIER_KIMI_MONTHLY_CODE,
                s::TIER_CREDITS,
                "premium",
            ],
        ),
    ];
    RANKS
        .iter()
        .find(|(_, names)| names.contains(&tier))
        .map_or(UNKNOWN_WINDOW, |(rank, _)| *rank)
}

/// Codex Credits 按 API 价计量：官方价目表每百万 token 的 Credits 数 = API 美元价 × 25，
/// 即 1 Credit = $0.04。接口不给这个比例，OpenAI 改价时只改这里。
pub const CODEX_USD_PER_CREDIT: f64 = 0.04;

/// GitHub Copilot 的三项额度。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum CopilotItem {
    /// Credits（高级请求，接口里叫 premium_interactions）
    Premium,
    Completions,
    Chat,
}

/// 这一行是什么。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum QuotaLineSubject {
    /// 一个周期窗口：属于哪一组、原始档名（`five_hour`、`30_day`…）、卡片上并进哪一组
    /// （不并为 `None`）、窗口的长短次序（越小越短，排不进的是 [`UNKNOWN_WINDOW`]）
    Tier {
        group: TierGroup,
        tier: String,
        card_group: Option<CardTierGroup>,
        window: u8,
    },
    /// GitHub Copilot 的一项额度
    Copilot { item: CopilotItem },
    /// 脚本结果里的一条（余额、已用、套餐过期）；`plan_name` 是这一条自己带的套餐名
    Plan { plan_name: Option<String> },
    /// CodeBuddy / WorkBuddy 本周期的套餐积分；`enterprise`：企业版账号（没有套餐名时
    /// 标签写「企业版」而不是「积分」）
    Credits { enterprise: bool },
    /// CodeBuddy / WorkBuddy 的一笔会到期的积分
    CreditExpiry,
    /// ChatGPT 订阅买的 Codex Credits 余额（额度用完后才扣）
    CreditsBalance,
    /// 订阅的额外用量
    ExtraUsage,
}

/// 这一行的数值。没有比例、不限量、过期这些情况各是一种，不用特殊的浮点数表示。
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum QuotaLineValue {
    /// 按比例的额度：已用百分比（原值）、剩余百分比（取整，最小 0）；知道数量时带上
    Percent {
        used_percent: f64,
        left_percent: f64,
        used: Option<f64>,
        remaining: Option<f64>,
        total: Option<f64>,
        unit: Option<String>,
    },
    /// 余额：只知道还剩多少，没有总额可比（欠费时是负数）
    Balance {
        remaining: f64,
        unit: Option<String>,
    },
    /// 只知道用了多少；有上限时带上
    Used {
        used: f64,
        limit: Option<f64>,
        unit: Option<String>,
    },
    /// 不限量；知道用了多少时带上
    Unlimited { used: Option<f64> },
    /// 当前套餐不含这一项；服务方照样给了数量时带上（Copilot Free 的 Credits）
    NotIncluded {
        remaining: Option<f64>,
        total: Option<f64>,
    },
    /// 套餐已过期
    Expired,
    /// 一笔积分：数量和到期时刻（毫秒时间戳；不会过期为 `None`）
    Expiring {
        amount: f64,
        expires_at: Option<i64>,
    },
}

/// 脚本结果里的一条怎么画（照卡片的规则：套餐过期 > 有余额 > 只有已用）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum QuotaPlanKind {
    Expired,
    Balance,
    Used,
    /// 这一条没有可写的数（不按套餐画时不出行）
    None,
}

/// 脚本结果里的一条按档画时是什么（单位是 `%` 的条目：Coding Plan 模板每档一条）。
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct QuotaPlanTier {
    /// 已用百分比：就是这一条的 `used`（没给算 0）
    pub used_percent: f64,
    /// 剩余百分比（取整，最小 0）
    pub left_percent: f64,
    /// 卡片上并进哪一组（见 [`CardTierGroup`]）
    pub card_group: Option<CardTierGroup>,
    /// 卡片右侧画不画这一条：同一组（没有卡片分组的按档名）只留用得最多的，并列留先出现的
    pub card_shown: bool,
    /// 窗口的长短次序（见 [`window_rank`]）
    pub window: u8,
    /// 下次重置的时间：附带信息是 JSON 时取里面的 `resetsAt`，否则就是附带信息原文
    pub resets_at: Option<String>,
}

/// 脚本结果里一条的明细：主窗口按套餐逐条画、悬停写总额和已用时要的原文和原值。结果里的
/// 每一条都给（[`QuotaPresentation::plans`]，按原来的先后），没有数可写、托盘不出行的也在。
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct QuotaPlanDetail {
    /// 按套餐画时这一条画成什么
    pub kind: QuotaPlanKind,
    /// 这一条自己的套餐名（原文）
    pub name: Option<String>,
    /// 总额；不限量（脚本给 -1）时为 `None`、`total_unlimited` 为真
    pub total: Option<f64>,
    pub total_unlimited: bool,
    /// 已用；脚本给 -1 时同上
    pub used: Option<f64>,
    pub used_unlimited: bool,
    pub remaining: Option<f64>,
    /// 单位（原文，不去空白）
    pub unit: Option<String>,
    /// 脚本附带的一句说明（`extra` 原文）
    pub note: Option<String>,
    /// 套餐失效时脚本给的原因
    pub invalid_message: Option<String>,
    /// 按档画时这一条是什么；单位不是 `%` 的为 `None`
    pub tier: Option<QuotaPlanTier>,
}

/// 一行额度。
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct QuotaViewLine {
    pub subject: QuotaLineSubject,
    pub value: QuotaLineValue,
    /// 这一行下次重置的时间（ISO 8601）
    pub resets_at: Option<String>,
    /// 快用完：还有剩余，但不到 [`WARN_BELOW_PERCENT`]。余额没有比例，不算
    pub almost_out: bool,
    /// 已用完（余额为零或欠费也算）
    pub used_up: bool,
    /// 档位行：这一档是不是它那一组里用得最多的。位置紧的展示面（托盘）每组只画这一档；
    /// 逐档列出的展示面不用看它。不是档位的行恒为 `true`
    pub group_worst: bool,
    /// 在原始结果里的先后（档位、脚本结果的各条从 0 起；附加的行接在后面）。`lines` 按
    /// 分组的顺序排，逐行列出的展示面（主窗口）按它排回服务方给的顺序
    pub position: u32,
    /// 卡片右侧画不画这一行：并进卡片分组（[`CardTierGroup`]）后不是组里用得最多的那档、
    /// 或卡片上不列的档为 `false`。展开、授权中心逐档列出，不看它
    pub card_shown: bool,
    /// 只给位置紧的展示面（托盘）画的行，逐行列出的展示面不画：Copilot 的 Credits 标着
    /// 不限量 / 不含、却带着总额时，托盘照旧写百分比，主窗口照旧不列
    pub compact_only: bool,
    /// Codex Credits 余额约合多少美元（[`CODEX_USD_PER_CREDIT`]）；别的行为 `None`
    pub approx_usd: Option<f64>,
}

/// 百分比怎么取整成「剩余」：四舍五入，最小 0。各展示面写的「剩余 x%」都是这个值。
fn left_percent(used_percent: f64) -> f64 {
    (100.0 - used_percent).round().max(0.0)
}

/// 「快用完」的判断：还有剩余、但不到 [`WARN_BELOW_PERCENT`]。用完时额度本身写「已用完」，
/// 不算快用完。
pub fn is_almost_out(left: f64) -> bool {
    left > 0.0 && left < WARN_BELOW_PERCENT
}

/// 几行里剩得最少的那个（见 [`QuotaViewLine::left_rank`]）；一行都没有时是无穷大。
pub fn worst_left(lefts: impl IntoIterator<Item = f64>) -> f64 {
    lefts.into_iter().fold(f64::INFINITY, f64::min)
}

impl QuotaViewLine {
    fn new(subject: QuotaLineSubject, value: QuotaLineValue) -> Self {
        let mut line = Self {
            subject,
            value,
            resets_at: None,
            almost_out: false,
            used_up: false,
            group_worst: true,
            position: 0,
            card_shown: true,
            compact_only: false,
            approx_usd: None,
        };
        let left = line.left_rank();
        line.almost_out = is_almost_out(left);
        line.used_up = left <= 0.0 && line.value != QuotaLineValue::Expired;
        line
    }

    /// 按比例的一行，只知道百分比。
    fn percent(subject: QuotaLineSubject, used_percent: f64) -> Self {
        Self::new(
            subject,
            QuotaLineValue::Percent {
                used_percent,
                left_percent: left_percent(used_percent),
                used: None,
                remaining: None,
                total: None,
                unit: None,
            },
        )
    }

    /// 按比例的一行，知道数量：百分比由数量算出。
    fn counted(
        subject: QuotaLineSubject,
        remaining: f64,
        total: f64,
        unit: Option<String>,
    ) -> Self {
        let used_percent = (total - remaining) / total * 100.0;
        Self::new(
            subject,
            QuotaLineValue::Percent {
                used_percent,
                left_percent: left_percent(used_percent),
                used: Some(total - remaining),
                remaining: Some(remaining),
                total: Some(total),
                unit,
            },
        )
    }

    fn resets_at(mut self, resets_at: Option<String>) -> Self {
        self.resets_at = resets_at;
        self
    }

    fn position(mut self, position: usize) -> Self {
        self.position = position as u32;
        self
    }

    fn compact_only(mut self) -> Self {
        self.compact_only = true;
        self
    }

    /// 比较谁剩得少用的剩余量：按比例的行是剩余百分比；余额没有比例，没用完时排最后
    /// （无穷大），用完是 0；只知道已用、不限量、不含的同样排最后；套餐过期排最前（负数）。
    /// 只用来排序和判断快用完 / 已用完，不下发给界面。
    pub fn left_rank(&self) -> f64 {
        match &self.value {
            QuotaLineValue::Percent { left_percent, .. } => *left_percent,
            QuotaLineValue::Balance { remaining, .. } if *remaining <= 0.0 => 0.0,
            QuotaLineValue::Expired => -1.0,
            QuotaLineValue::Balance { .. }
            | QuotaLineValue::Used { .. }
            | QuotaLineValue::Unlimited { .. }
            | QuotaLineValue::NotIncluded { .. }
            | QuotaLineValue::Expiring { .. } => f64::INFINITY,
        }
    }
}

/// 这份额度现在画成什么。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum QuotaViewStatus {
    /// 有额度行可画（[`QuotaPresentation::lines`]）
    Lines,
    /// 没查到：写「额度查询失败」加原因（[`QuotaPresentation::failure`]）
    Failed,
    /// 不显示：没登录、读不到凭据，或查成功但没有认识的额度
    Hidden,
}

/// 最近一次查询为什么没拿到新结果。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct QuotaViewFailure {
    pub kind: QuotaFailureKind,
    /// 取数处给的报错原文（不翻译）；没有时为 `None`
    pub message: Option<String>,
}

/// 一份额度快照的展示模型（与语言无关）。
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct QuotaPresentation {
    pub status: QuotaViewStatus,
    /// 原始结果的形状（诊断用；画的时候不用看它）
    pub shape: QuotaShape,
    /// 要画的行；`status` 不是 `lines` 时为空
    pub lines: Vec<QuotaViewLine>,
    /// 最近一次查询的失败；`None` 表示最近一次是成功的。`status` 为 `lines` 时它也可能有值：
    /// 这次没查成，画的是上一次的结果（见 `stale`）
    pub failure: Option<QuotaViewFailure>,
    /// 套餐名（服务方给的原文）
    pub plan_name: Option<String>,
    /// ChatGPT 订阅存下的额度重置次数；没有这项数据时为 `None`
    pub reset_credits: Option<usize>,
    /// 画的这份额度是什么时候查到的（毫秒时间戳）。没查到（`status` 为 `failed`）时是
    /// 那份失败结果自己记的查询时间（界面写「xx 前查询」）；取数以传输层报错告终、没有
    /// 结果，或失败结果不记时间（Copilot）时为 `None`
    pub queried_at: Option<i64>,
    /// 这个来源最近一次查成功的时间
    pub last_success_at: Option<i64>,
    /// 这个来源最近一次查询的时间，不论成败
    pub last_attempt_at: i64,
    /// 画的是上一次查到的结果：最近一次没查成（瞬时失败后还在展示窗口内），或这个号现在
    /// 查不了
    pub stale: bool,
    /// 上一次的结果展示到什么时候为止（毫秒时间戳）：瞬时失败后只在展示窗口内照常画，
    /// 过了这个时刻按失败显示。界面缓存着这份模型时按它判断，不用另记窗口多长。不是这种
    /// 情况为 `None`
    pub shown_until: Option<i64>,
    /// 查成功了，但没有可画的额度（档名都不认识、没订阅）。`status` 为 `hidden`；有的
    /// 展示面这时写一句说明（Kimi 没订阅的号）
    pub empty: bool,
    /// ChatGPT 订阅存下的每一次额度重置的到期时间（ISO 8601，先到期的在前，不过期的是
    /// `null` 排最后）；没有这项数据、或没有额度可画时为 `None`
    pub reset_credit_expiries: Option<Vec<Option<String>>>,
    /// 这个号现在为什么查不了新的（只有 WorkBuddy 给）：界面据此说明画的是上一次的结果，
    /// 或提示打开客户端
    pub unavailable: Option<QuotaUnavailableReason>,
    /// 这个号是不是客户端现在登着的（只有 WorkBuddy 给）
    pub current_login: Option<bool>,
    /// 脚本结果里的每一条（第三方余额 / 套餐 / 自定义脚本），按原来的先后：主窗口按套餐
    /// 逐条画、展开多套餐时用它（`lines` 是托盘的画法：按档名认出来的并成档位）。没查成、
    /// 或不是脚本结果时为空
    pub plans: Vec<QuotaPlanDetail>,
    /// 整份额度共用的重置日期（服务方给的原文；只有 Copilot 给）：三项都不限量、一行都
    /// 没有时界面也能报它
    pub reset_date: Option<String>,
    /// 订阅额度里服务方给的每一档，按原来的先后，不认识的档名也在（`lines` 只有认识的）。
    /// 用量配置弹窗的「测试」逐档报一遍用它；画额度不用看。最近一次没查成、或不是订阅额度
    /// 时为空
    pub reported_tiers: Vec<QuotaReportedTier>,
    /// 这个来源多久重查一次（分钟）。额度命令和事件给界面的模型里才有：界面按
    /// `last_attempt_at` 加它安排下一次什么时候来问，在那之前问了后端也只给仓库里这份。
    /// 只读仓库算出来的模型（托盘、夹具）没有
    #[serde(skip_serializing_if = "Option::is_none")]
    pub refresh_minutes: Option<u64>,
}

impl QuotaPresentation {
    /// 带上这个来源的间隔（见 [`Self::refresh_minutes`]）。
    pub fn refreshed_every(mut self, minutes: u64) -> Self {
        self.refresh_minutes = Some(minutes);
        self
    }
}

/// 服务方给的一档和它用掉的百分比（原值），不论这个档名认不认识。
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct QuotaReportedTier {
    pub tier: String,
    pub used_percent: f64,
}

/// 这个号现在查不了新额度的原因（同 WorkBuddy 的 `QuotaUnavailable`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum QuotaUnavailableReason {
    /// 客户端没在运行
    NotRunning,
    /// 不是客户端现在登着的号
    NotCurrent,
    /// 客户端没登录
    NotSignedIn,
    /// 这次查询失败了
    Failed,
}

impl From<QuotaUnavailable> for QuotaUnavailableReason {
    fn from(reason: QuotaUnavailable) -> Self {
        match reason {
            QuotaUnavailable::NotRunning => Self::NotRunning,
            QuotaUnavailable::NotCurrent => Self::NotCurrent,
            QuotaUnavailable::NotSignedIn => Self::NotSignedIn,
            QuotaUnavailable::Failed => Self::Failed,
        }
    }
}

impl QuotaPresentation {
    /// 仓库里的一条快照现在画成什么。和卡片、托盘原来各自的规则一致：
    /// - 瞬时失败后上一次成功的结果还在展示窗口内：照常画，标 `stale`；过了窗口、或从没
    ///   成功过：按失败；
    /// - 没登录 / 读不到凭据：不显示；其余失败带着类别；
    /// - 查成功但一行都画不出来（档名都不认识、计划不含）：不显示。
    pub fn of_entry(entry: &QuotaEntry, now: i64) -> Self {
        let failure_kind = entry.failure();
        // WorkBuddy 的结果自己带着上一次查到的数据：不论这次为什么没查成、隔了多久，都照画
        // （主窗口另写「xx 更新」），不套瞬时失败的展示窗口
        let bundled = matches!(entry.raw(), QuotaRaw::Workbuddy(quota) if quota.snapshot.is_some());
        let shown = entry
            .shown_at(now)
            .or_else(|| bundled.then_some(entry.raw()));
        let raw = shown.unwrap_or(entry.raw());
        // 画的是上一次成功的结果时，结果里没有这次失败的文案：那次瞬时失败的报错原文另记在
        // 条目上
        let message = entry
            .raw()
            .failure_message()
            .or_else(|| entry.transient_message().map(str::to_string));
        let (unavailable, current_login) = match entry.raw() {
            QuotaRaw::Workbuddy(quota) => (
                quota
                    .unavailable
                    .map(QuotaUnavailableReason::from)
                    .or((failure_kind == Some(QuotaFailureKind::Transient))
                        .then_some(QuotaUnavailableReason::Failed)),
                Some(quota.current),
            ),
            _ => (None, None),
        };
        // 订阅额度「这个号现在查不了」又从没查到过（Antigravity：Enterprise Gateway 在用、
        // 不是 agy 当前登录的号）：没有可画的，重试也查不到，和没有凭据一样不显示，不写成
        // 查询失败（上游 #10259）。WorkBuddy 的同类结果自己带着原因（`unavailable`），照旧
        let nothing_to_say = |kind: QuotaFailureKind| {
            kind == QuotaFailureKind::NoCredentials
                || (kind == QuotaFailureKind::Unavailable
                    && matches!(raw, QuotaRaw::Subscription(_)))
        };
        let failed = |kind: QuotaFailureKind| Self {
            status: if shown.is_some() && nothing_to_say(kind) {
                QuotaViewStatus::Hidden
            } else {
                QuotaViewStatus::Failed
            },
            shape: raw.shape(),
            lines: Vec::new(),
            failure: Some(QuotaViewFailure {
                kind,
                message: message.clone(),
            }),
            plan_name: None,
            reset_credits: None,
            // 这次失败的结果是什么时候查的（取数以传输层报错告终、没有结果时没有）
            queried_at: entry.failure_queried_at(),
            last_success_at: entry.last_success_at(),
            last_attempt_at: entry.last_attempt_at(),
            stale: false,
            shown_until: None,
            empty: false,
            reset_credit_expiries: None,
            unavailable,
            current_login,
            plans: Vec::new(),
            reset_date: None,
            reported_tiers: Vec::new(),
            refresh_minutes: None,
        };
        if shown.is_none() {
            return failed(failure_kind.unwrap_or(QuotaFailureKind::Transient));
        }
        if !raw.success() {
            return failed(failure_kind.unwrap_or(QuotaFailureKind::ConfigError));
        }
        let lines = lines_of(raw, now);
        let drawn = !lines.is_empty();
        // 画的是上一次的结果：这次没查成、留着的那份还在展示。托盘画不出行（`lines` 为空）
        // 时主窗口仍可能按套餐逐条画（`plans`），所以不看画没画出行
        let stale = failure_kind.is_some();
        Self {
            status: if drawn {
                QuotaViewStatus::Lines
            } else {
                QuotaViewStatus::Hidden
            },
            shape: raw.shape(),
            failure: failure_kind.map(|kind| QuotaViewFailure { kind, message }),
            plan_name: plan_name(raw),
            reset_credits: reset_credits(raw).filter(|_| drawn),
            queried_at: raw.queried_at().or(entry.last_success_at()),
            last_success_at: entry.last_success_at(),
            last_attempt_at: entry.last_attempt_at(),
            stale,
            shown_until: entry
                .last_success_at()
                .filter(|_| stale && !bundled && failure_kind == Some(QuotaFailureKind::Transient))
                .map(|at| at.saturating_add(KEEP_LAST_GOOD_MS)),
            empty: !drawn,
            reset_credit_expiries: raw
                .as_subscription()
                .and_then(|quota| quota.reset_credits.as_ref())
                .filter(|_| drawn)
                .map(|credits| credits.expires_at.clone()),
            unavailable,
            current_login,
            plans: script_plans(raw),
            reset_date: raw
                .as_copilot()
                .and_then(|quota| quota.usage.as_ref())
                .map(|usage| usage.quota_reset_date.clone()),
            reported_tiers: reported_tiers(raw)
                .filter(|_| failure_kind.is_none())
                .unwrap_or_default(),
            refresh_minutes: None,
            lines,
        }
    }
}

fn reported_tiers(raw: &QuotaRaw) -> Option<Vec<QuotaReportedTier>> {
    let quota = raw.as_subscription()?;
    Some(
        quota
            .tiers
            .iter()
            .map(|tier| QuotaReportedTier {
                tier: tier.name.clone(),
                used_percent: tier.utilization,
            })
            .collect(),
    )
}

/// 一份成功的原始结果要画的行。
fn lines_of(raw: &QuotaRaw, now: i64) -> Vec<QuotaViewLine> {
    match raw {
        QuotaRaw::Subscription(quota) => subscription_lines(quota),
        // coding_plan / balance / 自定义脚本
        QuotaRaw::Script(result) => script_lines(result),
        QuotaRaw::Copilot(quota) => copilot_lines(quota),
        QuotaRaw::Codebuddy(quota) => {
            let credits = Credits {
                total: quota.total,
                remaining: quota.remaining,
                used: quota.used,
                unlimited: quota.unlimited,
                enterprise: quota.enterprise,
                expiries: quota.expiries.as_deref(),
            };
            credits.lines(now)
        }
        QuotaRaw::Workbuddy(quota) => match &quota.snapshot {
            Some(snapshot) => {
                let credits = Credits {
                    total: snapshot.total,
                    remaining: snapshot.remaining,
                    used: snapshot.used,
                    unlimited: snapshot.unlimited,
                    enterprise: false,
                    expiries: snapshot.expiries.as_deref(),
                };
                credits.lines(now)
            }
            None => Vec::new(),
        },
    }
}

struct TierEntry<'a> {
    name: &'a str,
    utilization: f64,
    resets_at: Option<String>,
    /// 在原始结果里排第几
    position: usize,
}

/// 卡片分组里固定画的那一档：Antigravity 的两组固定画 5 小时档（每周 / Argon 在下拉明细里），
/// 两行不会在「5 小时」和「每周」之间来回跳；别的分组没有，画用得最多的。
fn card_preferred_tier(group: CardTierGroup) -> Option<&'static str> {
    use crate::services::subscription_agy as agy;
    match group {
        CardTierGroup::AgyGemini => Some(agy::TIER_AGY_GEMINI_FIVE_HOUR),
        CardTierGroup::AgyThirdParty => Some(agy::TIER_AGY_THIRD_PARTY_FIVE_HOUR),
        CardTierGroup::KimiMonthly => None,
    }
}

/// 卡片上各档画不画：并进同一个卡片分组的只留一档——分组有固定画的档（见
/// [`card_preferred_tier`]）且结果里有它就留它，否则留用得最多的那一档（并列时留先出现的）；
/// 没有卡片分组的档按档名自成一组。`hidden` 是卡片上不列的档。
fn shown_on_card(entries: &[TierEntry<'_>], hidden: &[&str]) -> Vec<usize> {
    let mut kept: Vec<(Result<CardTierGroup, &str>, &TierEntry<'_>)> = Vec::new();
    for entry in entries
        .iter()
        .filter(|entry| is_known_tier(entry.name) && !hidden.contains(&entry.name))
    {
        let group = card_group_of(entry.name).ok_or(entry.name);
        let preferred = group.ok().and_then(card_preferred_tier);
        match kept.iter_mut().find(|(seen, _)| *seen == group) {
            Some((_, current)) if preferred == Some(entry.name) => *current = entry,
            Some((_, current)) if preferred == Some(current.name) => {}
            Some((_, current)) if entry.utilization > current.utilization => *current = entry,
            Some(_) => {}
            None => kept.push((group, entry)),
        }
    }
    kept.into_iter().map(|(_, entry)| entry.position).collect()
}

/// 已知档位 → 额度行：按组的顺序排，同组的按原来的先后；每组里用得最多的那一档标
/// `group_worst`（并列时取后一个）。不认识的档名、算不出比例的不画。
fn tier_lines(entries: &[TierEntry<'_>], hidden_on_card: &[&str]) -> Vec<QuotaViewLine> {
    let on_card = shown_on_card(entries, hidden_on_card);
    let mut lines = Vec::new();
    for &(group, names) in TIER_GROUPS {
        let members: Vec<&TierEntry<'_>> = entries
            .iter()
            .filter(|entry| names.contains(&entry.name) && entry.utilization.is_finite())
            .collect();
        let worst = members
            .iter()
            .enumerate()
            .max_by(|(_, a), (_, b)| {
                a.utilization
                    .partial_cmp(&b.utilization)
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
            .map(|(index, _)| index);
        for (index, entry) in members.iter().enumerate() {
            let subject = QuotaLineSubject::Tier {
                group,
                tier: entry.name.to_string(),
                card_group: card_group_of(entry.name),
                window: window_rank(entry.name),
            };
            let mut line = QuotaViewLine::percent(subject, entry.utilization)
                .resets_at(entry.resets_at.clone())
                .position(entry.position);
            line.group_worst = worst == Some(index);
            line.card_shown = on_card.contains(&entry.position);
            lines.push(line);
        }
    }
    lines
}

/// 订阅额度：各档，再加 Credits 余额和额外用量（一档都没有时整块不画，这两项也不单独出来）。
fn subscription_lines(quota: &SubscriptionQuota) -> Vec<QuotaViewLine> {
    let entries: Vec<TierEntry<'_>> = quota
        .tiers
        .iter()
        .enumerate()
        .map(|(position, tier)| TierEntry {
            name: tier.name.as_str(),
            utilization: tier.utilization,
            resets_at: tier.resets_at.clone(),
            position,
        })
        .collect();
    let mut lines = tier_lines(&entries, HIDDEN_ON_CARD);
    if lines.is_empty() {
        return lines;
    }
    // 有余额才出行（零、负数、不是数都不画，同卡片原来的规则）
    if let Some(balance) = quota
        .credits_balance
        .filter(|balance| balance.is_finite() && *balance > 0.0)
    {
        let mut line = QuotaViewLine::new(
            QuotaLineSubject::CreditsBalance,
            QuotaLineValue::Balance {
                remaining: balance,
                unit: None,
            },
        )
        .position(entries.len());
        line.approx_usd = Some(balance * CODEX_USD_PER_CREDIT);
        lines.push(line);
    }
    if let Some(extra) = quota.extra_usage.as_ref().filter(|extra| extra.is_enabled) {
        lines.push(
            QuotaViewLine::new(
                QuotaLineSubject::ExtraUsage,
                QuotaLineValue::Used {
                    used: extra.used_credits.unwrap_or(0.0),
                    limit: extra.monthly_limit,
                    unit: extra.currency.clone(),
                },
            )
            .position(entries.len() + 1),
        );
    }
    lines
}

fn tier_pct(data: &UsageData) -> Option<f64> {
    match (data.used, data.total) {
        (Some(used), Some(total)) if total > 0.0 => Some(used / total * 100.0),
        _ => None,
    }
}

/// 脚本结果里 `extra` 带的重置时间：Token Plan 是 JSON 的 `resetsAt`，官方订阅是原样的时间串。
fn resets_at_from_extra(extra: Option<&str>) -> Option<String> {
    let extra = extra?.trim();
    if extra.starts_with('{') {
        return extra_text(Some(extra), "resetsAt");
    }
    chrono::DateTime::parse_from_rfc3339(extra)
        .ok()
        .map(|_| extra.to_string())
}

fn trimmed_unit(unit: Option<&str>) -> Option<String> {
    unit.map(str::trim)
        .filter(|unit| !unit.is_empty())
        .map(str::to_string)
}

/// 不认识档名的一条脚本结果（余额、自定义脚本），照卡片 `UsageFooter.planLine`。
fn plan_line(data: &UsageData) -> Option<QuotaViewLine> {
    let plan = || QuotaLineSubject::Plan {
        plan_name: data.plan_name.clone(),
    };
    if data.is_valid == Some(false) {
        return Some(QuotaViewLine::new(plan(), QuotaLineValue::Expired));
    }
    let unit = data.unit.as_deref();
    let total = data.total.filter(|total| *total != -1.0);
    if let Some(remaining) = data.remaining {
        // 余额不提示「快用完」，只有用完才算（和卡片 `quotaRules.balanceLine` 一致）；
        // 用完也照给金额（欠费就是负数，#8812）
        return Some(QuotaViewLine::new(
            plan(),
            QuotaLineValue::Balance {
                remaining,
                unit: trimmed_unit(unit),
            },
        ));
    }
    data.used.map(|used| {
        QuotaViewLine::new(
            plan(),
            QuotaLineValue::Used {
                used,
                limit: total,
                unit: trimmed_unit(unit),
            },
        )
    })
}

/// 脚本结果里 `extra` 是 JSON 时（Token Plan 带美元额度的那种）里面的一项文字。
fn extra_text(extra: Option<&str>, field: &str) -> Option<String> {
    let extra = extra?.trim();
    if !extra.starts_with('{') {
        return None;
    }
    serde_json::from_str::<serde_json::Value>(extra)
        .ok()?
        .get(field)?
        .as_str()
        .map(str::to_string)
}

/// 脚本结果里一条的明细（见 [`QuotaPlanDetail`]）。
fn plan_detail(data: &UsageData) -> QuotaPlanDetail {
    // 脚本用 -1 表示不限量
    let amount = |value: Option<f64>| (value.filter(|v| *v != -1.0), value == Some(-1.0));
    let (total, total_unlimited) = amount(data.total);
    let (used, used_unlimited) = amount(data.used);
    QuotaPlanDetail {
        kind: if data.is_valid == Some(false) {
            QuotaPlanKind::Expired
        } else if data.remaining.is_some() {
            QuotaPlanKind::Balance
        } else if data.used.is_some() {
            QuotaPlanKind::Used
        } else {
            QuotaPlanKind::None
        },
        name: data.plan_name.clone(),
        total,
        total_unlimited,
        used,
        used_unlimited,
        remaining: data.remaining,
        unit: data.unit.clone(),
        note: data.extra.clone(),
        invalid_message: data.invalid_message.clone(),
        tier: None,
    }
}

/// 按档画时这一条的重置时间：附带信息是 JSON（Token Plan 带美元额度的那种）时取里面的
/// `resetsAt`，否则附带信息原文就是重置时间。
fn plan_resets_at(extra: Option<&str>) -> Option<String> {
    let extra = extra.filter(|extra| !extra.is_empty())?;
    if extra.starts_with('{') {
        if let Ok(parsed) = serde_json::from_str::<serde_json::Value>(extra) {
            return parsed
                .get("resetsAt")
                .and_then(|value| value.as_str())
                .filter(|value| !value.is_empty())
                .map(str::to_string);
        }
    }
    Some(extra.to_string())
}

/// 脚本结果里每一条的明细；单位是 `%` 的另带按档画时的样子，卡片上哪几条合成一行在这里
/// 定（同订阅额度的 [`shown_on_card`]，不认识的档名各自成组，没有不列的档）。
fn script_plans(raw: &QuotaRaw) -> Vec<QuotaPlanDetail> {
    let QuotaRaw::Script(result) = raw else {
        return Vec::new();
    };
    let data = result.data.as_deref().unwrap_or_default();
    let mut plans: Vec<QuotaPlanDetail> = data.iter().map(plan_detail).collect();
    let tiers: Vec<(usize, &str, f64)> = data
        .iter()
        .enumerate()
        .filter(|(_, d)| d.unit.as_deref() == Some("%"))
        .map(|(index, d)| {
            let used = d.used.filter(|used| !used.is_nan()).unwrap_or(0.0);
            (index, d.plan_name.as_deref().unwrap_or(""), used)
        })
        .collect();
    let mut kept: Vec<(Result<CardTierGroup, &str>, usize, f64)> = Vec::new();
    for &(index, name, used) in &tiers {
        let group = card_group_of(name).ok_or(name);
        match kept.iter_mut().find(|(seen, ..)| *seen == group) {
            Some((_, shown, most)) if used > *most => (*shown, *most) = (index, used),
            Some(_) => {}
            None => kept.push((group, index, used)),
        }
    }
    for (index, name, used) in tiers {
        plans[index].tier = Some(QuotaPlanTier {
            used_percent: used,
            left_percent: left_percent(used),
            card_group: card_group_of(name),
            card_shown: kept.iter().any(|(_, shown, _)| *shown == index),
            window: window_rank(name),
            resets_at: plan_resets_at(data[index].extra.as_deref()),
        });
    }
    plans
}

/// 脚本结果要画的行（托盘的画法）。每一行带着它在结果里的先后。
fn script_lines(result: &UsageResult) -> Vec<QuotaViewLine> {
    let Some(data) = result.data.as_ref() else {
        return Vec::new();
    };
    // commands::provider 的 token_plan / official_subscription 分支把每档扁平化成一条
    // UsageData（plan_name 是档名），按档名恢复成档位；其余（余额、Copilot、自定义脚本）一条一行。
    let entries: Vec<TierEntry<'_>> = data
        .iter()
        .enumerate()
        .filter_map(|(position, d)| {
            let name = d.plan_name.as_deref()?;
            if !is_known_tier(name) {
                return None;
            }
            Some(TierEntry {
                name,
                utilization: tier_pct(d)?,
                resets_at: resets_at_from_extra(d.extra.as_deref()),
                position,
            })
        })
        .collect();
    let mut lines = tier_lines(&entries, &[]);
    lines.extend(
        data.iter()
            .enumerate()
            .filter(|(_, d)| !d.plan_name.as_deref().is_some_and(is_known_tier))
            .filter_map(|(position, d)| {
                Some(
                    plan_line(d)?
                        .resets_at(resets_at_from_extra(d.extra.as_deref()))
                        .position(position),
                )
            }),
    );
    for line in &mut lines {
        let entry = &data[line.position as usize];
        // 档位行带上数量：界面按套餐逐条画时写「总 / 已用」
        if let QuotaLineValue::Percent {
            used,
            remaining,
            total,
            unit,
            ..
        } = &mut line.value
        {
            (*used, *remaining, *total) = (entry.used, entry.remaining, entry.total);
            *unit = trimmed_unit(entry.unit.as_deref());
        }
    }
    lines
}

/// GitHub 的套餐名：先看订阅 SKU（Free 也报 `individual`），再看计划类型；认不出为 `None`。
fn copilot_plan_label(sku: Option<&str>, plan: &str) -> Option<&'static str> {
    match sku {
        Some("free_limited_copilot") => return Some("Free"),
        Some("free_educational_quota") => return Some("Student"),
        _ => {}
    }
    match plan {
        "individual" => sku.map(|_| "Pro"),
        "individual_pro" => Some("Pro+"),
        "individual_max" => Some("Max"),
        "individual_edu" => Some("Student"),
        "business" => Some("Business"),
        "enterprise" => Some("Enterprise"),
        _ => None,
    }
}

/// Copilot 账号的原始用量：Credits、补全、聊天三项，共用一个重置日期。付费计划的补全、
/// 聊天不限量，不出行；Free 没有 Credits，留一行写「不含」。
fn copilot_lines(quota: &CopilotQuota) -> Vec<QuotaViewLine> {
    let Some(usage) = quota.usage.as_ref() else {
        return Vec::new();
    };
    let snapshots = &usage.quota_snapshots;
    let resets_at = Some(usage.quota_reset_date.clone());
    let subject = |item| QuotaLineSubject::Copilot { item };
    let counted = |item, detail: &QuotaDetail| {
        QuotaViewLine::counted(
            subject(item),
            detail.remaining as f64,
            detail.entitlement as f64,
            None,
        )
        .resets_at(resets_at.clone())
    };
    let not_included = |item, detail: &QuotaDetail| {
        QuotaViewLine::new(
            subject(item),
            QuotaLineValue::NotIncluded {
                remaining: Some(detail.remaining as f64),
                total: Some(detail.entitlement as f64),
            },
        )
        .resets_at(resets_at.clone())
    };
    let mut lines = Vec::new();
    for (item, detail) in [
        (CopilotItem::Premium, &snapshots.premium_interactions),
        (CopilotItem::Completions, &snapshots.completions),
        (CopilotItem::Chat, &snapshots.chat),
    ] {
        // 逐项列出的展示面：不限量的不出行，计划不含的留一行，其余有总额才画
        let listed = if detail.unlimited {
            false
        } else if detail.has_quota == Some(false) {
            lines.push(not_included(item, detail));
            false
        } else {
            detail.entitlement > 0
        };
        if listed {
            lines.push(counted(item, detail));
        } else if item == CopilotItem::Premium && quota.premium_utilization().is_some() {
            // 托盘的 Credits 一行只看有没有总额（和原来一样）：标着不限量 / 不含却带着
            // 总额时，这一行只给托盘
            lines.push(counted(item, detail).compact_only());
        }
    }
    for (position, line) in lines.iter_mut().enumerate() {
        line.position = position as u32;
    }
    lines
}

/// CodeBuddy / WorkBuddy 的套餐积分（同一套计费后端，形状一样）。
struct Credits<'a> {
    total: f64,
    remaining: f64,
    used: f64,
    unlimited: bool,
    enterprise: bool,
    expiries: Option<&'a [WorkBuddyCreditExpiry]>,
}

impl Credits<'_> {
    /// 积分一行，加上还没到期的各笔积分（已经过了到期时间的不再算；不会过期的也列）。
    fn lines(&self, now: i64) -> Vec<QuotaViewLine> {
        let subject = QuotaLineSubject::Credits {
            enterprise: self.enterprise,
        };
        let credits = if self.unlimited {
            // 不限量的企业号：没有比例，只知道用了多少
            QuotaViewLine::new(
                subject,
                QuotaLineValue::Unlimited {
                    used: Some(self.used),
                },
            )
        } else {
            let left = if self.total > 0.0 {
                (self.remaining / self.total * 100.0).clamp(0.0, 100.0)
            } else {
                0.0
            };
            let used_percent = 100.0 - left;
            let mut line = QuotaViewLine::new(
                subject,
                QuotaLineValue::Percent {
                    used_percent,
                    left_percent: left_percent(used_percent),
                    used: Some(self.used),
                    remaining: Some(self.remaining),
                    total: Some(self.total),
                    unit: None,
                },
            );
            // 积分按实际的比例上色，不取整（同卡片、授权中心原来的规则）：剩余积分为零就算
            // 用完，不到警戒线就算快用完
            line.used_up = self.remaining <= 0.0 || left <= 0.0;
            line.almost_out = !line.used_up && left < WARN_BELOW_PERCENT;
            line
        };
        let expiries = self
            .expiries
            .unwrap_or_default()
            .iter()
            .filter(|expiry| expiry.expires_at.is_none_or(|at| at > now))
            .enumerate()
            .map(|(index, expiry)| {
                QuotaViewLine::new(
                    QuotaLineSubject::CreditExpiry,
                    QuotaLineValue::Expiring {
                        amount: expiry.credits,
                        expires_at: expiry.expires_at,
                    },
                )
                .position(index + 1)
            });
        std::iter::once(credits).chain(expiries).collect()
    }
}

fn plan_name(raw: &QuotaRaw) -> Option<String> {
    let name = match raw {
        QuotaRaw::Subscription(quota) => quota.plan_name.clone(),
        // Token Plan 带美元额度的结果（ZenMux）在第一档的 `extra` 里附着套餐标签
        QuotaRaw::Script(result) => result
            .data
            .as_ref()
            .and_then(|data| data.first())
            .and_then(|first| extra_text(first.extra.as_deref(), "planLabel")),
        QuotaRaw::Copilot(quota) => quota.usage.as_ref().and_then(|usage| {
            copilot_plan_label(usage.access_type_sku.as_deref(), &usage.copilot_plan)
                .map(str::to_string)
        }),
        QuotaRaw::Codebuddy(quota) => quota.plan_name.clone(),
        QuotaRaw::Workbuddy(quota) => quota
            .snapshot
            .as_ref()
            .and_then(|snapshot| snapshot.plan_name.clone()),
    };
    name.map(|name| name.trim().to_string())
        .filter(|name| !name.is_empty())
}

fn reset_credits(raw: &QuotaRaw) -> Option<usize> {
    let credits = raw.as_subscription()?.reset_credits.as_ref()?;
    Some(credits.expires_at.len())
}

fn now_millis() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

/// 这个来源键下的额度现在画成什么；仓库里没有它的快照时为 `None`。只读仓库，不取数。
pub fn view_for_key(store: &QuotaStore, key: &QuotaSourceKey) -> Option<QuotaPresentation> {
    store.with_entry(key, |entry| {
        QuotaPresentation::of_entry(entry, now_millis())
    })
}

/// 测试夹具用：一份原始结果刚查到时的展示模型（经仓库走一遍，失败类别、时间戳都是条目上
/// 记的那份）。
#[cfg(test)]
pub(crate) fn presentation_of(raw: QuotaRaw) -> QuotaPresentation {
    let store = QuotaStore::new();
    let key = QuotaSourceKey::client_login(crate::app_config::AppType::Claude);
    store.seed(key.clone(), raw);
    view_for_key(&store, &key).expect("seeded entry")
}

/// 测试夹具用：这个键从没查到过、取数又以传输层报错告终时的展示模型。
#[cfg(test)]
pub(crate) fn presentation_of_transport_error(
    key: QuotaSourceKey,
    message: &str,
) -> QuotaPresentation {
    let store = QuotaStore::new();
    store.seed_error(key.clone(), message);
    view_for_key(&store, &key).expect("seeded entry")
}

#[cfg(test)]
mod tests;
