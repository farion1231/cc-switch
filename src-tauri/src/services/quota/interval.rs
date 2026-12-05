//! 额度多久重查一次：间隔属于来源，只在这里定。
//!
//! 界面、托盘、托盘面板各自什么时候来「问」都行（挂载、定时、悬停），真的去不去查由统一
//! 刷新入口按来源的间隔裁决（`super::refresh`）：自动发起的请求，仓库里这个来源的快照
//! 比它的间隔新就直接给仓库里的。所以任何展示面问得再勤，也不会比间隔更频繁地打上游。
//! 用户点的刷新不看间隔。
//!
//! 一个来源的间隔怎么来（[`SourceIntervals`]）：
//! - 一张卡的间隔（`QuotaSource::auto_query_minutes`）：卡上用量配置里存的 > 设置里的全局
//!   默认（[`default_minutes`]）> 这种卡自己的默认。0 表示这张卡不定时重查（关了自动
//!   查询，或这种卡本来就只在打开时查）；全局默认只替换不为 0 的默认——不会让原本不定时
//!   查的卡开始定时查。
//! - 一个来源（键）的间隔：指向它的所有卡里最短的非零间隔；没有卡指向它、或指向它的卡
//!   都是 0 时，用全局默认（没设就是 [`DEFAULT_AUTO_QUERY_MINUTES`]）。也就是说 0 不参与
//!   合并：它只管「这张卡自己不定时来问」，别的面（授权中心的账号行、托盘悬停、卡片
//!   挂载）来问时，这个来源仍按默认间隔算新不新。
//!
//! 和额度有关的间隔、新鲜度窗口常量只在这个文件里：
//! `super::tests::quota_intervals_are_decided_only_here` 守着。

use std::collections::HashMap;
use std::time::Duration;

use super::fetch::normalized_key;
use super::key::QuotaSourceKey;
use super::source::{resolve, QuotaRuntime};
use crate::app_config::AppType;
use crate::database::Database;
use crate::provider::Provider;

/// 没存间隔、设置里也没有全局默认时，一个来源多久重查一次（分钟）。
pub(super) const DEFAULT_AUTO_QUERY_MINUTES: u64 = 5;

/// 没查到的结果最多复用这么久：挡住并发和反复触发，又不至于把失败卡太久。
pub(super) const FAILURE_MAX_AGE: Duration = Duration::from_secs(20);

/// 托盘悬停事件的合并：鼠标在托盘图标上移动会连着触发，这么短的时间里只处理一次。它
/// 不是新鲜度窗口——处理的那一次要不要真的去查，照样看来源的间隔。
pub const TRAY_HOVER_COALESCE: Duration = Duration::from_secs(10);

/// 间隔最长一天（分钟）。卡上存的、设置里填的都是外面来的数（手改文件、导入、深链接）：
/// 太大的没有意义，还会让界面的定时器、这里的秒数换算溢出。
pub(super) const MAX_AUTO_QUERY_MINUTES: u64 = 24 * 60;

/// 外面来的间隔收到能用的范围里：0 原样（不定时重查），其余落在 1 分钟到一天之间。所有
/// 间隔都经这里（卡上存的、全局默认、合并之后的）。
pub(super) fn clamp_minutes(minutes: u64) -> u64 {
    minutes.min(MAX_AUTO_QUERY_MINUTES)
}

/// 全局默认间隔（分钟）：设置里填了正数就是它，否则是 [`DEFAULT_AUTO_QUERY_MINUTES`]。
pub(super) fn default_minutes(configured: Option<u64>) -> u64 {
    configured
        .map(clamp_minutes)
        .filter(|minutes| *minutes > 0)
        .unwrap_or(DEFAULT_AUTO_QUERY_MINUTES)
}

/// 每个来源的间隔：照现在的全部卡片和设置算出来的一张表。每次刷新现算（读数据库里的
/// 供应商和几个小文件），所以卡片、账号、设置一改，下一次请求就按新的来。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceIntervals {
    by_key: HashMap<QuotaSourceKey, u64>,
    default: u64,
}

impl SourceIntervals {
    /// 照这些卡算：`cards` 是（应用，卡片）。
    pub fn of_cards<'a>(
        cards: impl IntoIterator<Item = (&'a AppType, &'a Provider)>,
        runtime: &QuotaRuntime,
    ) -> Self {
        let mut by_key: HashMap<QuotaSourceKey, u64> = HashMap::new();
        for (app, provider) in cards {
            let Some(source) = resolve(app, provider, runtime) else {
                continue;
            };
            let (Some(key), minutes) = (source.key, source.auto_query_minutes) else {
                continue;
            };
            // 0：这张卡不定时重查，不参与合并
            if minutes == 0 {
                continue;
            }
            by_key
                .entry(normalized_key(key))
                .and_modify(|shortest| *shortest = (*shortest).min(minutes))
                .or_insert(minutes);
        }
        Self {
            by_key,
            default: default_minutes(runtime.default_auto_query_minutes),
        }
    }

    /// 照数据库里现在的全部卡片算。读不出供应商的应用跳过（它的来源按默认间隔）。
    pub fn load(db: &Database, runtime: &QuotaRuntime) -> Self {
        let rows: Vec<(AppType, Provider)> = AppType::all()
            .flat_map(|app| {
                let providers = db
                    .get_provider_rows(&app)
                    .map(|rows| rows.readable)
                    .unwrap_or_default();
                providers
                    .into_iter()
                    .map(move |(_, provider)| (app.clone(), provider))
            })
            .collect();
        Self::of_cards(rows.iter().map(|(app, provider)| (app, provider)), runtime)
    }

    /// 这个来源多久重查一次（分钟，恒为正）。
    pub fn minutes(&self, key: &QuotaSourceKey) -> u64 {
        self.by_key
            .get(&normalized_key(key.clone()))
            .copied()
            .map(clamp_minutes)
            .filter(|minutes| *minutes > 0)
            .unwrap_or(self.default)
    }

    /// 自动发起的请求对这个来源的时效：仓库里的快照比它新就不取数。
    pub(super) fn max_age(&self, key: &QuotaSourceKey) -> Duration {
        Duration::from_secs(self.minutes(key) * 60)
    }
}

#[cfg(test)]
impl SourceIntervals {
    /// 测试里直接给一张表。
    pub(crate) fn fixed(
        default: u64,
        by_key: impl IntoIterator<Item = (QuotaSourceKey, u64)>,
    ) -> Self {
        Self {
            by_key: by_key.into_iter().collect(),
            default,
        }
    }
}
