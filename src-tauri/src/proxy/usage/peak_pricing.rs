//! DeepSeek 峰谷计价：高峰时段的单价是空闲时段的两倍。
//! https://api-docs.deepseek.com/quick_start/pricing
//!
//! 路由请求和会话日志导入共用。供应商开没开、用哪套时段看 [`schedule_of`]；价格表里
//! 每个模型只有一行，存的可能是高峰价（内置）也可能是空闲价（models.dev 同步），
//! [`adjust`] 认出是哪一档再换算，所以两边都不用改价格表。

use super::calculator::ModelPricing;
use crate::app_config::AppType;
use crate::error::AppError;
use chrono::{DateTime, Datelike, NaiveDate, Timelike, Utc, Weekday};
use rusqlite::{Connection, OptionalExtension};
use rust_decimal::Decimal;
use serde_json::Value;

/// 峰谷从北京时间 2026-08-17 零点起生效，更早的请求（首次导入旧日志）不分时段。
const STARTED_AT: i64 = 1_786_896_000;

/// DSH 用 DeepSeek 账号登录时的占位供应商：扣的是 DeepSeek 开放平台的余额，按官方时段。
pub(crate) const DSH_ACCOUNT_PROVIDER_ID: &str = "_dsh_account_session";
/// DSH 用 DeepSeek 官方 API Key（保留路由 `deepseek-official`）时的占位供应商：
/// 同样走 DeepSeek 开放平台计费，按官方时段。
pub(crate) const DSH_OFFICIAL_PROVIDER_ID: &str = "_dsh_official_session";

/// 中国法定节假日里落在周一到周五的日子，官方全天按空闲价；调休上班的周末也是空闲价，
/// 不用列。国务院办公厅每年 11 月公布下一年的安排，届时补上；没有列出的年份只看星期几。
/// 2026 年只列峰谷生效之后的。2027 年：https://www.gov.cn/zhengce/content/202611/content_7085101.htm
#[rustfmt::skip]
const HOLIDAYS: &[(i32, u32, u32)] = &[
    (2026, 9, 25),
    (2026, 10, 1), (2026, 10, 2), (2026, 10, 5), (2026, 10, 6), (2026, 10, 7),
    (2027, 1, 1),
    (2027, 2, 5), (2027, 2, 8), (2027, 2, 9), (2027, 2, 10), (2027, 2, 11), (2027, 2, 12),
    (2027, 4, 5),
    (2027, 5, 3), (2027, 5, 4), (2027, 5, 5),
    (2027, 6, 9),
    (2027, 9, 15),
    (2027, 10, 1), (2027, 10, 4), (2027, 10, 5), (2027, 10, 6), (2027, 10, 7),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PeakTier {
    Peak,
    OffPeak,
}

impl PeakTier {
    /// 存进 `proxy_request_logs.pricing_tier` 的值
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Peak => "peak",
            Self::OffPeak => "off_peak",
        }
    }

    pub(crate) fn parse(tier: Option<&str>) -> Option<Self> {
        match tier {
            Some("peak") => Some(Self::Peak),
            Some("off_peak") => Some(Self::OffPeak),
            _ => None,
        }
    }
}

/// 各家的高峰时段（UTC）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Schedule {
    /// DeepSeek 官方：周一到周五 01:00–04:00、06:00–10:00，中国法定节假日除外
    DeepSeek,
    /// 同样的两段，节假日照常算高峰
    Weekdays,
    /// 同样的两段，周末也算
    Daily,
    /// Ollama Cloud：周一到周五 12:00–18:00
    Ollama,
}

/// 已知分峰谷的供应商，按地址认（域名含子域，可带路径前缀），从上往下取第一个匹配的。
/// 2026-12-19 对照 models.dev 的 `cost.multipliers`；默认打开的另外逐家核对过价格页。
/// 没列出的供应商打开开关后用官方时段。
///
/// 最后一列是没动过开关时是否默认打开，前端 `PeakPricingField.tsx` 有同一份名单
/// （`backend_constants_match_shared_fixture` 校验）。只给在售的 DeepSeek 都分峰谷的供应商
/// 打开；AIHubMix、火山方舟、腾讯云等有的型号或站点是固定价，留给用户自己开。
const KNOWN_PROVIDERS: &[(&str, Schedule, bool)] = &[
    ("api.deepseek.com", Schedule::DeepSeek, true),
    // 2026-12-18 起和官方一致（models.dev 还是旧时段）：
    // https://help.aliyun.com/zh/model-studio/model-pricing
    ("aliyuncs.com", Schedule::DeepSeek, true),
    // https://platform.minimax.io/docs/guides/pricing-paygo
    ("api.minimax.cn", Schedule::DeepSeek, true),
    ("api.minimaxi.com", Schedule::DeepSeek, true),
    ("api.minimax.io", Schedule::DeepSeek, true),
    // 价格页分两档但没写时段：https://docs.cline.bot/getting-started/clinepass
    ("api.cline.bot", Schedule::DeepSeek, true),
    // https://ollama.com/pricing
    ("ollama.com", Schedule::Ollama, true),
    // https://commandcode.ai/docs/resources/pricing-limits
    ("api.commandcode.ai", Schedule::Weekdays, true),
    // OpenCode Go 分峰谷，同域名的 Zen 是固定价：https://opencode.ai/console/go#pricing
    ("opencode.ai/zen/go", Schedule::Weekdays, true),
    ("opencode.ai/inference/go", Schedule::Weekdays, true),
    ("opencode.ai", Schedule::Weekdays, false),
    ("aihubmix.com", Schedule::Daily, false),
    ("teamorouter.com", Schedule::Weekdays, false),
    ("volces.com", Schedule::Weekdays, false),
    ("bytepluses.com", Schedule::Weekdays, false),
    ("tencent.com", Schedule::Weekdays, false),
    ("tencentmaas.com", Schedule::Weekdays, false),
    ("tencentmaas.cn", Schedule::Weekdays, false),
    ("tencentcloudmaas.com", Schedule::Weekdays, false),
];

impl Schedule {
    fn is_peak(self, at: DateTime<Utc>) -> bool {
        let hour = at.hour();
        let weekday = !matches!(at.weekday(), Weekday::Sat | Weekday::Sun);
        let window = (1..4).contains(&hour) || (6..10).contains(&hour);
        match self {
            Self::DeepSeek => window && weekday && !is_holiday(at.date_naive()),
            Self::Weekdays => window && weekday,
            Self::Daily => window,
            Self::Ollama => weekday && (12..18).contains(&hour),
        }
    }

    /// 请求在 `started_at`（Unix 秒）开始时算哪一档；峰谷生效之前是 `None`。
    pub(crate) fn tier_at(self, started_at: i64) -> Option<PeakTier> {
        if started_at < STARTED_AT {
            return None;
        }
        let at = DateTime::<Utc>::from_timestamp(started_at, 0)?;
        Some(if self.is_peak(at) {
            PeakTier::Peak
        } else {
            PeakTier::OffPeak
        })
    }
}

/// 高峰都在 UTC 01:00–10:00，和北京时间是同一天，直接比 UTC 日期。
fn is_holiday(date: NaiveDate) -> bool {
    HOLIDAYS.contains(&(date.year(), date.month(), date.day()))
}

/// 供应商按哪套时段计价；`None` = 不分峰谷。
///
/// `explicit` 是表单里的开关（`ProviderMeta::peak_pricing`）；没动过时看
/// [`KNOWN_PROVIDERS`] 的默认值。地址直接在配置里找，不按应用各解析一遍。
pub(crate) fn schedule_of(settings: &Value, explicit: Option<bool>) -> Option<Schedule> {
    let known = KNOWN_PROVIDERS
        .iter()
        .find(|(address, ..)| has_address(settings, address));
    let on = explicit.unwrap_or_else(|| known.is_some_and(|(.., default_on)| *default_on));
    on.then(|| known.map_or(Schedule::DeepSeek, |(_, schedule, _)| *schedule))
}

/// 没动过开关时，这个地址是否默认打开。
#[cfg(test)]
pub(crate) fn on_by_default(base_url: &str) -> bool {
    schedule_of(&Value::String(base_url.to_string()), None).is_some()
}

/// 配置的任意一个字符串里（含 Codex 的整段 TOML）有没有指向 `address` 的网址。
/// MCP 服务的地址不算：百炼、MiniMax 的 MCP 和模型接口在同一个域名下。
fn has_address(value: &Value, address: &str) -> bool {
    match value {
        Value::String(text) => {
            let mut in_mcp = false;
            text.lines().any(|line| {
                let line = line.trim_start();
                if line.starts_with('[') {
                    in_mcp = line.trim_start_matches('[').starts_with("mcp_servers");
                }
                !in_mcp
                    && line
                        .split("://")
                        .skip(1)
                        .any(|rest| is_address(rest, address))
            })
        }
        Value::Array(items) => items.iter().any(|item| has_address(item, address)),
        Value::Object(map) => map
            .iter()
            .any(|(key, item)| key != "mcpServers" && has_address(item, address)),
        _ => false,
    }
}

/// `rest` 是 `://` 之后的内容，网址后面可能还跟着别的字。
fn is_address(rest: &str, address: &str) -> bool {
    let url = rest
        .split(|c: char| matches!(c, '"' | '\'' | '?' | '#') || c.is_whitespace())
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase();
    let (authority, path) = url.split_once('/').unwrap_or((&url, ""));
    let (host, prefix) = address.split_once('/').unwrap_or((address, ""));
    let name = authority.split(':').next().unwrap_or_default();
    let same_host = name
        .strip_suffix(host)
        .is_some_and(|sub| sub.is_empty() || sub.ends_with('.'));
    let same_path = prefix.is_empty()
        || path
            .strip_prefix(prefix)
            .is_some_and(|tail| tail.is_empty() || tail.starts_with('/'));
    same_host && same_path
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Family {
    Flash,
    Pro,
}

/// 有峰谷的只有 V4 起的 Flash 和 Pro；V3、R1 等旧模型各家都不分时段。各家写法不同：
/// `deepseek-flash`、`deepseek/deepseek-v4.1-flash`、`deepseek-v4-1-flash-261214`、
/// `global:deepseek-v4-pro`。
fn family(model: &str) -> Option<Family> {
    let model = model.to_ascii_lowercase();
    let rest = model.rsplit_once("deepseek-")?.1;
    let rest = match rest.strip_prefix("v4") {
        Some(rest) => [".1", "-1", "p1"]
            .iter()
            .find_map(|minor| rest.strip_prefix(minor))
            .unwrap_or(rest)
            .strip_prefix('-')?,
        None => rest,
    };
    let name = rest.split(['-', ':', '[', '@']).next()?;
    match name {
        "flash" => Some(Family::Flash),
        "pro" => Some(Family::Pro),
        _ => None,
    }
}

pub(crate) fn has_peak_hours(model: &str) -> bool {
    family(model).is_some()
}

/// 官方高峰价：输入、输出、缓存读，美元 / 百万 token。和 `schema.rs` 的内置价格相同
/// （`seeded_prices_are_the_peak_rates` 锁住），官方调价时两处一起改。
fn peak_rates(family: Family) -> [Decimal; 3] {
    match family {
        Family::Flash => [Decimal::new(3, 1), Decimal::new(12, 1), Decimal::new(6, 3)],
        Family::Pro => [
            Decimal::new(132, 2),
            Decimal::new(396, 2),
            Decimal::new(44, 3),
        ],
    }
}

/// 把价格表里的单价换成 `tier` 这一档。表里正好是官方高峰价时，空闲时段减半；否则
/// （同步来的空闲价、用户自己填的价）当作空闲价，高峰时段翻倍。改的是每次请求的副本。
pub(crate) fn adjust(price: &mut ModelPricing, model: &str, tier: PeakTier) {
    let Some(family) = family(model) else {
        return;
    };
    let table_is_peak = [
        price.input_cost_per_million,
        price.output_cost_per_million,
        price.cache_read_cost_per_million,
    ] == peak_rates(family);
    let factor = match (tier, table_is_peak) {
        (PeakTier::Peak, false) => Decimal::TWO,
        (PeakTier::OffPeak, true) => Decimal::new(5, 1),
        _ => return,
    };
    price.input_cost_per_million *= factor;
    price.output_cost_per_million *= factor;
    price.cache_read_cost_per_million *= factor;
    price.cache_creation_cost_per_million *= factor;
}

/// 这次请求算哪一档；不是有峰谷的模型，或供应商不分峰谷时是 `None`。
pub(crate) fn tier(schedule: Option<Schedule>, model: &str, started_at: i64) -> Option<PeakTier> {
    family(model)?;
    schedule?.tier_at(started_at)
}

/// 会话日志里的请求算哪一档。日志不记请求地址，按模型反推：这个应用里提供 DeepSeek 的
/// 供应商设置都一样，就不必知道是哪一家；不一样时看日志记下的供应商（`provider_id`），
/// 再看现在正在用的那家，都对不上就不分峰谷。
pub(crate) fn session_tier(
    conn: &Connection,
    app: &str,
    provider_id: &str,
    model: &str,
    started_at: i64,
) -> Result<Option<PeakTier>, AppError> {
    if family(model).is_none() || started_at < STARTED_AT {
        return Ok(None);
    }
    Ok(session_schedule(conn, app, provider_id, model)?
        .and_then(|schedule| schedule.tier_at(started_at)))
}

struct Card {
    id: String,
    schedule: Option<Schedule>,
}

fn card(id: String, settings: &str, meta: &str) -> Card {
    let settings = serde_json::from_str(settings).unwrap_or(Value::Null);
    let explicit = serde_json::from_str::<Value>(meta)
        .ok()
        .and_then(|meta| meta.get("peakPricing")?.as_bool());
    Card {
        id,
        schedule: schedule_of(&settings, explicit),
    }
}

fn session_schedule(
    conn: &Connection,
    app: &str,
    provider_id: &str,
    model: &str,
) -> Result<Option<Schedule>, AppError> {
    if matches!(
        provider_id,
        DSH_ACCOUNT_PROVIDER_ID | DSH_OFFICIAL_PROVIDER_ID
    ) {
        return Ok(Some(Schedule::DeepSeek));
    }
    let recorded = conn
        .query_row(
            "SELECT settings_config, COALESCE(meta, '{}') FROM providers
             WHERE app_type = ?1 AND id = ?2",
            [app, provider_id],
            |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
        )
        .optional()?;
    if let Some((settings, meta)) = recorded {
        return Ok(card(provider_id.to_string(), &settings, &meta).schedule);
    }

    let Ok(app) = app.parse::<AppType>() else {
        return Ok(None);
    };
    // 这几个应用自己的账号也提供 DeepSeek，扣的是它们的额度：模型名和卡里写的一字不差，
    // 才算走了用户加的供应商。
    let own_models = matches!(
        app,
        AppType::Codebuddy | AppType::WorkBuddy | AppType::Copilot | AppType::Mcode
    );
    let mut cards = deepseek_cards(conn, &app, own_models.then_some(model))?;
    let mut app = app;
    // Claude Desktop 的 Code 会话和 Claude Code 写在同一处，都记成 claude
    if cards.is_empty() && app == AppType::Claude {
        app = AppType::ClaudeDesktop;
        cards = deepseek_cards(conn, &app, None)?;
    }
    Ok(agreed_schedule(&cards, || {
        crate::mode::current::id_in_use(&app)
    }))
}

/// 几家设置都一样就用它；不一样时用正在用的那家，它不在其中就不分峰谷。
fn agreed_schedule(cards: &[Card], in_use: impl FnOnce() -> Option<String>) -> Option<Schedule> {
    let first = cards.first()?;
    if cards.iter().all(|card| card.schedule == first.schedule) {
        return first.schedule;
    }
    let in_use = in_use()?;
    cards.iter().find(|card| card.id == in_use)?.schedule
}

/// 提供 DeepSeek 的供应商：地址或模型里写着 deepseek，或者用户打开了峰谷开关
/// （火山方舟等用 `ark-code-latest` 这样的别名）。
fn deepseek_cards(
    conn: &Connection,
    app: &AppType,
    exact_model: Option<&str>,
) -> Result<Vec<Card>, AppError> {
    let mut stmt = conn.prepare_cached(
        "SELECT id, settings_config, COALESCE(meta, '{}') FROM providers
         WHERE app_type = ?1
           AND (settings_config LIKE '%deepseek%'
                OR COALESCE(meta, '') LIKE '%deepseek%'
                OR COALESCE(meta, '') LIKE '%\"peakPricing\":true%')
         ORDER BY id",
    )?;
    let rows = stmt.query_map([app.as_str()], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, String>(2)?,
        ))
    })?;
    let exact_model = exact_model.map(|model| format!("\"{}\"", model.to_ascii_lowercase()));
    let mut cards = Vec::new();
    for row in rows {
        let (id, settings, meta) = row?;
        if exact_model
            .as_ref()
            .is_some_and(|model| !settings.to_ascii_lowercase().contains(model))
        {
            continue;
        }
        cards.push(card(id, &settings, &meta));
    }
    Ok(cards)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::database::{lock_conn, Database};
    use serde_json::json;
    use PeakTier::{OffPeak, Peak};

    fn at(text: &str) -> i64 {
        DateTime::parse_from_rfc3339(text).unwrap().timestamp()
    }

    #[test]
    fn official_windows_skip_weekends_and_holidays() {
        for (time, expected) in [
            // 2026-12-21 是周一，时间都写北京时间
            ("2026-12-21T08:59:59+08:00", Some(OffPeak)),
            ("2026-12-21T09:00:00+08:00", Some(Peak)),
            ("2026-12-21T11:59:59+08:00", Some(Peak)),
            ("2026-12-21T12:00:00+08:00", Some(OffPeak)),
            ("2026-12-21T14:00:00+08:00", Some(Peak)),
            ("2026-12-21T17:59:59+08:00", Some(Peak)),
            ("2026-12-21T18:00:00+08:00", Some(OffPeak)),
            // 周六；国庆；调休上班的周日
            ("2026-12-19T10:00:00+08:00", Some(OffPeak)),
            ("2026-10-01T10:00:00+08:00", Some(OffPeak)),
            ("2026-09-20T10:00:00+08:00", Some(OffPeak)),
            ("2027-02-12T10:00:00+08:00", Some(OffPeak)),
            ("2027-02-15T10:00:00+08:00", Some(Peak)),
            // 峰谷从 08-17（周一）起
            ("2026-08-14T10:00:00+08:00", None),
            ("2026-08-17T00:00:00+08:00", Some(OffPeak)),
            ("2026-08-17T10:00:00+08:00", Some(Peak)),
        ] {
            assert_eq!(Schedule::DeepSeek.tier_at(at(time)), expected, "{time}");
        }
        // 列出来的都得是工作日，周末不用列
        for (year, month, day) in HOLIDAYS {
            let date = NaiveDate::from_ymd_opt(*year, *month, *day).unwrap();
            assert!(
                !matches!(date.weekday(), Weekday::Sat | Weekday::Sun),
                "{date}"
            );
        }
    }

    #[test]
    fn other_providers_have_their_own_windows() {
        let holiday = at("2026-10-01T02:00:00Z");
        let saturday = at("2026-12-19T02:00:00Z");
        assert_eq!(Schedule::Weekdays.tier_at(holiday), Some(Peak));
        assert_eq!(Schedule::Weekdays.tier_at(saturday), Some(OffPeak));
        assert_eq!(Schedule::Daily.tier_at(saturday), Some(Peak));
        assert_eq!(
            Schedule::Ollama.tier_at(at("2026-12-21T12:00:00Z")),
            Some(Peak)
        );
        assert_eq!(
            Schedule::Ollama.tier_at(at("2026-12-21T18:00:00Z")),
            Some(OffPeak)
        );
    }

    #[test]
    fn only_v4_generation_models_have_peak_hours() {
        for model in [
            "deepseek-flash",
            "DeepSeek-V4-Flash",
            "deepseek/deepseek-v4.1-flash",
            "deepseek-v4-1-flash-261214",
            "deepseek-v4-flash-0731",
            "deepseek-v4-flash-vision-exp",
            "global:deepseek-v4.1-flash",
            "accounts/fireworks/models/deepseek-v4p1-flash",
        ] {
            assert_eq!(family(model), Some(Family::Flash), "{model}");
        }
        for model in ["deepseek-v4-pro", "deepseek-pro", "deepseek-v4-pro[1m]"] {
            assert_eq!(family(model), Some(Family::Pro), "{model}");
        }
        for model in [
            "deepseek-v3.2",
            "deepseek-r1",
            "deepseek-chat",
            "deepseek-v4",
            "deepseek-v5-flash",
            "gemini-3.5-flash",
            "gpt-6-pro",
        ] {
            assert_eq!(family(model), None, "{model}");
        }
    }

    #[test]
    fn switch_defaults_to_the_provider_address() {
        let url = |url: &str| json!({"env":{"ANTHROPIC_BASE_URL":url}});
        for (address, schedule) in [
            ("https://api.deepseek.com/anthropic", Schedule::DeepSeek),
            (
                "https://dashscope.aliyuncs.com/apps/anthropic",
                Schedule::DeepSeek,
            ),
            ("https://api.minimax.io/anthropic", Schedule::DeepSeek),
            ("https://api.cline.bot/api/v1", Schedule::DeepSeek),
            ("https://ollama.com", Schedule::Ollama),
            ("https://api.commandcode.ai/provider", Schedule::Weekdays),
            ("https://opencode.ai/zen/go", Schedule::Weekdays),
            ("https://opencode.ai/inference/go/v1", Schedule::Weekdays),
        ] {
            assert_eq!(schedule_of(&url(address), None), Some(schedule));
            assert_eq!(schedule_of(&url(address), Some(false)), None);
        }
        for (address, schedule) in [
            ("https://relay.example/api.deepseek.com", Schedule::DeepSeek),
            ("https://notapi.deepseek.com.example", Schedule::DeepSeek),
            ("https://opencode.ai/zen/v1", Schedule::Weekdays),
            ("https://opencode.ai/zen/gold", Schedule::Weekdays),
            ("https://aihubmix.com/v1", Schedule::Daily),
        ] {
            assert_eq!(schedule_of(&url(address), None), None, "{address}");
            assert_eq!(schedule_of(&url(address), Some(true)), Some(schedule));
        }
    }

    #[test]
    fn mcp_server_addresses_do_not_identify_the_provider() {
        let codex = |base_url: &str| {
            json!({"config": format!(
                r#"[mcp_servers.search]
url = "https://dashscope.aliyuncs.com/api/v1/mcps/WebSearch/mcp"
[mcp_servers.minimax.env]
MINIMAX_API_HOST = "https://api.minimax.cn"
[model_providers.custom]
base_url = "{base_url}"
"#
            )})
        };
        assert_eq!(schedule_of(&codex("https://relay.example/v1"), None), None);
        assert_eq!(
            schedule_of(&codex("https://ollama.com/v1"), None),
            Some(Schedule::Ollama)
        );
        let gemini = json!({"config":{"mcpServers":{"a":{"url":"https://api.minimax.cn/mcp"}}}});
        assert_eq!(schedule_of(&gemini, None), None);
    }

    fn price(values: [&str; 3]) -> ModelPricing {
        ModelPricing::from_strings(values[0], values[1], values[2], "0").unwrap()
    }

    fn adjusted(values: [&str; 3], model: &str, tier: PeakTier) -> [String; 3] {
        let mut price = price(values);
        adjust(&mut price, model, tier);
        [
            price.input_cost_per_million,
            price.output_cost_per_million,
            price.cache_read_cost_per_million,
        ]
        .map(|value| value.normalize().to_string())
    }

    #[test]
    fn table_price_is_read_as_whichever_rate_it_is() {
        let model = "deepseek-v4.1-flash";
        let (peak, off_peak) = (["0.3", "1.2", "0.006"], ["0.15", "0.6", "0.003"]);
        for table in [peak, off_peak] {
            assert_eq!(adjusted(table, model, Peak), peak);
            assert_eq!(adjusted(table, model, OffPeak), off_peak);
        }
        // 用户自己填的价当作空闲价
        assert_eq!(adjusted(["1", "2", "0.1"], model, Peak), ["2", "4", "0.2"]);
        assert_eq!(
            adjusted(["1", "2", "0.1"], model, OffPeak),
            ["1", "2", "0.1"]
        );
        assert_eq!(adjusted(peak, "deepseek-v3.2", Peak), peak);
    }

    #[test]
    fn seeded_prices_are_the_peak_rates() -> Result<(), AppError> {
        let db = Database::memory()?;
        let conn = lock_conn!(db.conn);
        for model in [
            "deepseek-v4.1-flash",
            "deepseek-v4-flash",
            "deepseek-v4-pro",
        ] {
            let price = crate::services::usage_stats::find_model_pricing(&conn, model).unwrap();
            assert_eq!(
                [
                    price.input_cost_per_million,
                    price.output_cost_per_million,
                    price.cache_read_cost_per_million
                ],
                peak_rates(family(model).unwrap()),
                "{model}"
            );
        }
        Ok(())
    }

    const OFFICIAL: &str = r#"{"url":"https://api.deepseek.com","m":"deepseek-v4.1-flash"}"#;
    const RELAY: &str = r#"{"url":"https://relay.example","m":"deepseek-v4.1-flash"}"#;

    fn add(conn: &Connection, app: &str, id: &str, settings: &str, meta: &str) {
        conn.execute(
            "INSERT INTO providers (id, app_type, name, settings_config, meta)
             VALUES (?1, ?2, ?1, ?3, ?4)",
            [id, app, settings, meta],
        )
        .unwrap();
    }

    #[test]
    fn direct_requests_are_attributed_by_model() -> Result<(), AppError> {
        let db = Database::memory()?;
        let conn = lock_conn!(db.conn);
        let peak = at("2026-12-21T10:00:00+08:00");
        let tier = |app: &str, provider: &str, model: &str| {
            session_tier(&conn, app, provider, model, peak).unwrap()
        };
        let flash = "deepseek-v4.1-flash";

        assert_eq!(tier("codex", "_codex_session", flash), None);
        add(
            &conn,
            "codex",
            "other",
            r#"{"url":"https://other.example"}"#,
            "{}",
        );
        add(&conn, "codex", "official", OFFICIAL, "{}");
        assert_eq!(tier("codex", "_codex_session", flash), Some(Peak));
        assert_eq!(tier("codex", "_codex_session", "gpt-6.3-astra"), None);

        // 日志记下了供应商：以它为准
        add(&conn, "pi", "official", OFFICIAL, "{}");
        add(&conn, "pi", "relay", RELAY, "{}");
        assert_eq!(tier("pi", "official", flash), Some(Peak));
        assert_eq!(tier("pi", "relay", flash), None);

        // Claude Desktop 的会话记在 claude 名下
        add(&conn, "claude-desktop", "official", OFFICIAL, "{}");
        assert_eq!(tier("claude", "_session", flash), Some(Peak));
        add(&conn, "claude", "relay", RELAY, "{}");
        assert_eq!(tier("claude", "_session", flash), None);

        // 配置里没有 deepseek 字样的供应商，打开开关就算
        add(
            &conn,
            "gemini",
            "alias",
            r#"{"url":"https://ark.cn-beijing.volces.com"}"#,
            r#"{"peakPricing":true}"#,
        );
        assert_eq!(tier("gemini", "_gemini_session", flash), Some(Peak));

        // CodeBuddy 自己的账号也有 DeepSeek，模型名对不上就不是用户加的供应商
        add(&conn, "codebuddy", "official", OFFICIAL, "{}");
        assert_eq!(tier("codebuddy", "_codebuddy_session", flash), Some(Peak));
        assert_eq!(
            tier("codebuddy", "_codebuddy_session", "deepseek-v4-pro"),
            None
        );

        assert_eq!(
            tier("dsh", DSH_ACCOUNT_PROVIDER_ID, "deepseek-flash"),
            Some(Peak)
        );
        assert_eq!(
            tier("dsh", DSH_OFFICIAL_PROVIDER_ID, "deepseek-flash"),
            Some(Peak)
        );
        Ok(())
    }

    #[test]
    fn conflicting_providers_fall_back_to_the_one_in_use() {
        let cards = [
            Card {
                id: "official".into(),
                schedule: Some(Schedule::DeepSeek),
            },
            Card {
                id: "relay".into(),
                schedule: None,
            },
        ];
        let pick = |id: Option<&str>| agreed_schedule(&cards, || id.map(str::to_string));
        assert_eq!(pick(Some("official")), Some(Schedule::DeepSeek));
        assert_eq!(pick(Some("relay")), None);
        assert_eq!(pick(Some("gpt")), None);
        assert_eq!(pick(None), None);
        assert_eq!(
            agreed_schedule(&cards[..1], || unreachable!()),
            Some(Schedule::DeepSeek)
        );
    }

    /// 入库后重算、补全流式中间值、缺价回填，三条路都按同一档。
    #[test]
    fn session_rows_keep_their_tier() -> Result<(), AppError> {
        let db = Database::memory()?;
        {
            let conn = lock_conn!(db.conn);
            add(&conn, "claude", "official", OFFICIAL, "{}");
            let insert = |id: &str, model: &str, time: &str| {
                conn.execute(
                    "INSERT INTO proxy_request_logs (
                        request_id, provider_id, app_type, model, request_model,
                        input_tokens, output_tokens, cache_read_tokens, total_cost_usd,
                        latency_ms, status_code, created_at, data_source
                     ) VALUES (?1, '_session', 'claude', ?2, ?2, 1000000, 1000000, 1000000,
                        '9', 60000, 200, ?3, 'session_log')",
                    rusqlite::params![id, model, at(time)],
                )
                .unwrap();
                Database::apply_session_peak_pricing(&conn, id, model, None, None).unwrap();
            };
            // 12:00:30 结束、跑了一分钟：开始时还在高峰
            insert("peak", "deepseek-v4.1-flash", "2026-12-21T12:00:30+08:00");
            insert("off", "deepseek-v4.1-flash", "2026-12-21T13:00:00+08:00");
            insert(
                "unpriced",
                "deepseek-v4.1-flash",
                "2026-12-21T10:00:00+08:00",
            );
            insert("other", "glm-5", "2026-12-21T10:00:00+08:00");
            conn.execute(
                "UPDATE proxy_request_logs SET total_cost_usd = '0' WHERE request_id = 'unpriced'",
                [],
            )?;
            // 补全时供应商已经删了，仍按入库时的档位
            conn.execute(
                "UPDATE proxy_request_logs SET output_tokens = 2000000 WHERE request_id = 'peak'",
                [],
            )?;
            conn.execute("DELETE FROM providers", [])?;
            Database::apply_session_peak_pricing(&conn, "peak", "deepseek-v4.1-flash", None, None)?;
        }
        db.backfill_missing_usage_costs()?;
        let conn = lock_conn!(db.conn);
        let row = |id: &str| -> (Option<String>, f64) {
            conn.query_row(
                "SELECT pricing_tier, CAST(total_cost_usd AS REAL) FROM proxy_request_logs
                 WHERE request_id = ?1",
                [id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap()
        };
        for (id, tier, total) in [
            ("peak", Some("peak"), 2.706),
            ("off", Some("off_peak"), 0.753),
            ("unpriced", Some("peak"), 1.506),
            ("other", None, 9.0),
        ] {
            let (stored, cost) = row(id);
            assert_eq!(stored.as_deref(), tier, "{id}");
            assert!((cost - total).abs() < 1e-9, "{id}: {cost}");
        }
        Ok(())
    }
}
