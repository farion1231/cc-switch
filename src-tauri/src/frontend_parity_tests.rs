//! Constants the frontend keeps its own copy of. `tests/config/backendConstants.json`
//! is generated here; `tests/config/backendConstants.test.ts` checks the frontend
//! copies against it, so changing either side alone fails a test. After an
//! intended change, regenerate with
//! `CC_SWITCH_UPDATE_GOLDEN=1 cargo test backend_constants_match_shared_fixture`
//! and update the frontend copy.
//!
//! `tests/config/quotaSources.json` is generated the same way by
//! `quota_sources_match_shared_fixture`: provider cards and the quota source the
//! real `quota::resolve` gives each of them. Frontend card tests read their
//! quota sources from it instead of re-implementing the backend's rules.
use crate::app_config::AppType;
use serde_json::{json, Map, Value};

/// Base URLs whose coding-plan detection both sides must agree on.
const CODING_PLAN_URLS: &[&str] = &[
    "https://api.kimi.com/coding/",
    "HTTPS://API.KIMI.COM/CODING/v1",
    // 海外/Global 变体（api.kimi.ai）：Kimi For Coding Global 预设，形态同国内
    "https://api.kimi.ai/coding",
    "https://api.kimi.ai/coding/",
    "HTTPS://API.KIMI.AI/CODING/v1",
    // 近似 host 出现在路径或子域里不算数（前端 regex 同样不命中）
    "https://api.kimi.ai.evil.example/coding",
    "https://open.bigmodel.cn/api/anthropic",
    "https://api.z.ai/api/anthropic",
    "https://api.minimaxi.com/anthropic",
    "https://api.minimax.io/anthropic",
    "https://api.minimax.cn/v1",
    "https://api.minimax.cn.example.com/v1",
    "https://zenmux.ai/api/anthropic",
    "https://ark.cn-beijing.volces.com/api/plan/v3",
    "https://ark.cn-beijing.volces.com/api/coding",
    "https://ark.cn-beijing.volces.com/api/v3",
    "https://opencode.ai/zen/go/v1",
    "https://opencode.ai/inference/go/anthropic",
    "https://opencode.ai/zen/v1",
    "https://api.commandcode.ai/provider",
    "https://api.commandcode.ai/provider/v1",
    // /providers continues past the /provider path boundary, so detection
    // must return null (same rule as the frontend regex).
    "https://api.commandcode.ai/providers",
    "https://ollama.com",
    "https://ollama.com/v1",
    // Local Ollama has no plan quota; a look-alike host or ollama.com in a
    // path must not be mistaken for Ollama Cloud.
    "http://localhost:11434",
    "https://ollama.com.example.com/v1",
    "https://proxy.example.com/ollama.com/v1",
    "https://token-plan-cn.xiaomimimo.com/anthropic",
    "https://token-plan-cn.xiaomimimo.com/v1",
    // MiMo pay-as-you-go uses a different key and is a balance provider, not a plan.
    "https://api.xiaomimimo.com/anthropic",
    "https://api.openai.com/v1",
    // Hosts are matched on label boundaries (port and trailing dot allowed);
    // a plan host inside a relay's path or query, or a look-alike suffix, is not.
    "https://api.kimi.com:443/coding/v1",
    "https://opencode.ai./zen/go",
    "https://relay.example.com/api.kimi.com/coding/v1",
    "https://relay.example.com/v1?upstream=https://open.bigmodel.cn",
    "https://api.z.ai.relay.example.com/api/anthropic",
    "https://zenmux.example.com/api",
    "https://relay.example.com/ark.cn-beijing.volces.com/api/plan/v3",
    "https://relay.example.com/api.commandcode.ai/provider",
    // A schemeless URL carrying a plan URL in its query is the relay, not the plan.
    "relay.example.com/v1?upstream=https://api.kimi.com/coding",
    "api.kimi.com/v1?next=https://relay.example.com/coding",
];

/// Base URLs whose balance-provider detection both sides must agree on.
const BALANCE_URLS: &[&str] = &[
    "https://api.deepseek.com",
    "https://api.deepseek.com/v1",
    "https://api.stepfun.ai/v1",
    "https://api.stepfun.com/v1",
    "https://api.siliconflow.cn/v1",
    "https://api.siliconflow.com/v1",
    "https://openrouter.ai/api/v1",
    "https://api.novita.ai/openai",
    "https://api.xiaomimimo.com/anthropic",
    "https://api.xiaomimimo.com/v1",
    // 88API answers on 88api.ai and on its mainland China domain 88api.net,
    // over HTTPS only.
    "https://api.88api.ai",
    "https://api.88api.net/v1",
    "https://88api.net./v1",
    "HTTPS://API.88API.NET:443/v1",
    "http://api.88api.net/v1",
    "https://88api.net.example.com/v1",
    "https://example.com/88api.net/v1",
    "api.88api.net/v1",
    // The MiMo Token Plan host takes a tp- key that cannot read the account balance.
    "https://token-plan-cn.xiaomimimo.com/v1",
    "HTTPS://API.DEEPSEEK.COM:443/v1",
    "https://api.deepseek.com./v1",
    // A balance host inside a relay's path or query, or a look-alike suffix, is the relay.
    "https://relay.example.com/openrouter.ai/api/v1",
    "https://relay.example.com/v1?upstream=https://api.novita.ai",
    "https://api.deepseek.com.relay.example.com/v1",
    "https://notopenrouter.ai/api/v1",
    "relay.example.com/v1?upstream=https://api.stepfun.ai",
    // Any URL scheme is stripped, not only http(s).
    "wss://api.deepseek.com/v1",
    "https://api.openai.com/v1",
];

/// Header values whose validity both sides must agree on: trimmed-empty means
/// unset, and only control characters other than tab are rejected.
const USER_AGENT_SAMPLES: &[&str] = &[
    "",
    "   ",
    "Mozilla/5.0 (X11; Linux x86_64)",
    " padded/1.0 ",
    "tab\tinside",
    "café/1.0",
    "客户端/2.0",
    "line\nbreak",
    "carriage\rreturn",
    "nul\u{0}byte",
    "escape\u{1b}[0m",
    "delete\u{7f}",
];

/// Cards whose "must route through the local proxy" answer both sides must
/// agree on, checked in every tray app.
fn routing_cards() -> Vec<(&'static str, Value)> {
    let codex_config = |wire_api: &str| {
        json!({
            "auth": {"OPENAI_API_KEY": "sk"},
            "config": format!(
                "model_provider = \"x\"\n[model_providers.x]\nbase_url = \"https://x.example/v1\"\nwire_api = \"{wire_api}\"\n"
            )
        })
    };
    let card = |meta: Value, settings: Value| json!({"id": "p1", "name": "P1", "settingsConfig": settings, "meta": meta});
    let mut official_copilot = card(json!({"providerType": "github_copilot"}), json!({}));
    official_copilot["category"] = json!("official");
    vec![
        ("plain", card(json!({}), json!({}))),
        (
            "copilot",
            card(json!({"providerType": "github_copilot"}), json!({})),
        ),
        (
            "openai_chat",
            card(json!({"apiFormat": "openai_chat"}), json!({})),
        ),
        (
            "anthropic",
            card(json!({"apiFormat": "anthropic"}), json!({})),
        ),
        ("full_url", card(json!({"isFullUrl": true}), json!({}))),
        ("codex_chat_wire", card(json!({}), codex_config("chat"))),
        (
            "codex_responses_wire",
            card(json!({}), codex_config("responses")),
        ),
        (
            "desktop_proxy_mode",
            card(json!({"claudeDesktopMode": "proxy"}), json!({})),
        ),
        ("official_copilot", official_copilot),
    ]
}

/// Saved `appOrder` values whose resolved order both sides must agree on.
const APP_ORDER_SAMPLES: &[&[&str]] = &[
    &[],
    &["codex", "claude", "agy", "grokbuild"],
    &["zcode", "gemini"],
    // 重复的、不认识的、别名（claude_desktop 不是应用 ID）都忽略
    &[
        "agy",
        "agy",
        "future-app",
        "claude_desktop",
        "claude-desktop",
    ],
];

/// 额度相关的枚举，前端各手抄了一份联合类型（`src/lib/api/subscription.ts`、
/// `src/types/subscription.ts`）并按展示方式、账号服务登记额度。每个函数里的 `match` 没有
/// `_` 分支：新增变体时这里编译不过，把它加进列表、重新生成夹具，前端的测试就会要求补上。
mod quota_enums {
    use crate::provider_identity::{AccountBinding, AccountUnresolved, CardKind, UsageTemplates};
    use crate::services::quota::{
        CardTierGroup, CopilotItem, QuotaAccountService, QuotaDisplay, QuotaFailureKind,
        QuotaLineSubject, QuotaLineValue, QuotaPlanDetail, QuotaPlanKind, QuotaShape,
        QuotaUnavailableReason, QuotaViewStatus, TierGroup,
    };
    use serde_json::{json, Value};

    fn account_services() -> Vec<QuotaAccountService> {
        use QuotaAccountService::*;
        let all = vec![Codex, Claude, Xai, Agy, Copilot, Kimi, Codebuddy, Workbuddy];
        for service in &all {
            match service {
                Codex | Claude | Xai | Agy | Copilot | Kimi | Codebuddy | Workbuddy => {}
            }
        }
        all
    }

    fn failure_kinds() -> Vec<QuotaFailureKind> {
        use QuotaFailureKind::*;
        let all = vec![
            LoginExpired,
            TokenRefreshPending,
            NoCredentials,
            ConfigError,
            Transient,
            Unavailable,
        ];
        for kind in &all {
            match kind {
                LoginExpired | TokenRefreshPending | NoCredentials | ConfigError | Transient
                | Unavailable => {}
            }
        }
        all
    }

    fn shapes() -> Vec<QuotaShape> {
        use QuotaShape::*;
        let all = vec![Subscription, Script, Copilot, Codebuddy, Workbuddy];
        for shape in &all {
            match shape {
                Subscription | Script | Copilot | Codebuddy | Workbuddy => {}
            }
        }
        all
    }

    fn displays() -> Vec<QuotaDisplay> {
        use QuotaDisplay::*;
        let id = || "a".to_string();
        let all = vec![
            CopilotCli {
                account_id: None,
                cli_login: None,
            },
            Copilot { account_id: None },
            CodexAccount { account_id: None },
            XaiAccount { account_id: None },
            Workbuddy { account_id: None },
            Codebuddy { account_id: None },
            Kimi { account_id: id() },
            ClaudeAccount { account_id: id() },
            AgyAccount { account_id: id() },
            ClientLogin,
            Script {
                multi_plan: false,
                tiered: false,
            },
        ];
        for display in &all {
            match display {
                CopilotCli { .. }
                | Copilot { .. }
                | CodexAccount { .. }
                | XaiAccount { .. }
                | Workbuddy { .. }
                | Codebuddy { .. }
                | Kimi { .. }
                | ClaudeAccount { .. }
                | AgyAccount { .. }
                | ClientLogin
                | Script { .. } => {}
            }
        }
        all
    }

    fn card_kinds() -> Vec<CardKind> {
        use CardKind::*;
        let all = vec![
            Plain,
            CopilotCliOfficial,
            CopilotProxy,
            CodexNativeLogin,
            CodexAccount,
            CodexOAuth,
            GrokAccount,
            XaiOAuth,
            WorkbuddyOfficial,
            CodebuddyOfficial,
            KimiOfficial,
            ClaudeAccount,
            AgyOfficial,
        ];
        for kind in &all {
            match kind {
                Plain | CopilotCliOfficial | CopilotProxy | CodexNativeLogin | CodexAccount
                | CodexOAuth | GrokAccount | XaiOAuth | WorkbuddyOfficial | CodebuddyOfficial
                | KimiOfficial | ClaudeAccount | AgyOfficial => {}
            }
        }
        all
    }

    fn account_bindings() -> Vec<AccountBinding> {
        use AccountBinding::*;
        let all = vec![Explicit, FollowsDefault, FollowsClientLogin];
        for binding in &all {
            match binding {
                Explicit | FollowsDefault | FollowsClientLogin => {}
            }
        }
        all
    }

    fn unresolved_reasons() -> Vec<AccountUnresolved> {
        use AccountUnresolved::*;
        let all = vec![
            NotBound,
            NoDefaultAccount,
            ClientNotSignedIn,
            ClientAccountNotInAuthCenter {
                login: "a".to_string(),
            },
            ClientLoginUnknown,
        ];
        for reason in &all {
            match reason {
                NotBound
                | NoDefaultAccount
                | ClientNotSignedIn
                | ClientAccountNotInAuthCenter { .. }
                | ClientLoginUnknown => {}
            }
        }
        all
    }

    fn usage_templates() -> Vec<UsageTemplates> {
        use UsageTemplates::*;
        let all = vec![Copilot, OfficialSubscription, Script];
        for templates in &all {
            match templates {
                Copilot | OfficialSubscription | Script => {}
            }
        }
        all
    }

    fn view_statuses() -> Vec<QuotaViewStatus> {
        use QuotaViewStatus::*;
        let all = vec![Lines, Failed, Hidden];
        for status in &all {
            match status {
                Lines | Failed | Hidden => {}
            }
        }
        all
    }

    fn tier_groups() -> Vec<TierGroup> {
        use TierGroup::*;
        let all = vec![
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
            AgyGeminiFiveHour,
            AgyGeminiWeekly,
            AgyThirdPartyFiveHour,
            AgyThirdPartyWeekly,
            AgyArgon,
        ];
        for group in &all {
            match group {
                FiveHour
                | Weekly
                | Fable
                | Monthly
                | KimiMonthlyTotal
                | KimiMonthlyCode
                | Credits
                | GeminiPro
                | GeminiFlash
                | GeminiFlashLite
                | Premium
                | AgyGeminiFiveHour
                | AgyGeminiWeekly
                | AgyThirdPartyFiveHour
                | AgyThirdPartyWeekly
                | AgyArgon => {}
            }
        }
        all
    }

    fn card_tier_groups() -> Vec<CardTierGroup> {
        use CardTierGroup::*;
        let all = vec![AgyGemini, AgyThirdParty, KimiMonthly];
        for group in &all {
            match group {
                AgyGemini | AgyThirdParty | KimiMonthly => {}
            }
        }
        all
    }

    fn plan_kinds() -> Vec<QuotaPlanKind> {
        use QuotaPlanKind::*;
        let all = vec![Expired, Balance, Used, None];
        for kind in &all {
            match kind {
                Expired | Balance | Used | None => {}
            }
        }
        all
    }

    fn unavailable_reasons() -> Vec<QuotaUnavailableReason> {
        use QuotaUnavailableReason::*;
        let all = vec![NotRunning, NotCurrent, NotSignedIn, Failed];
        for reason in &all {
            match reason {
                NotRunning | NotCurrent | NotSignedIn | Failed => {}
            }
        }
        all
    }

    fn copilot_items() -> Vec<CopilotItem> {
        use CopilotItem::*;
        let all = vec![Premium, Completions, Chat];
        for item in &all {
            match item {
                Premium | Completions | Chat => {}
            }
        }
        all
    }

    fn line_subjects() -> Vec<QuotaLineSubject> {
        use QuotaLineSubject::*;
        let all = vec![
            Tier {
                group: TierGroup::FiveHour,
                tier: "a".to_string(),
                card_group: Some(CardTierGroup::AgyGemini),
                window: 0,
            },
            Copilot {
                item: CopilotItem::Premium,
            },
            Plan {
                plan_name: Some("a".to_string()),
            },
            Credits { enterprise: true },
            CreditExpiry,
            CreditsBalance,
            ExtraUsage,
        ];
        for subject in &all {
            match subject {
                Tier { .. }
                | Copilot { .. }
                | Plan { .. }
                | Credits { .. }
                | CreditExpiry
                | CreditsBalance
                | ExtraUsage => {}
            }
        }
        all
    }

    fn line_values() -> Vec<QuotaLineValue> {
        use QuotaLineValue::*;
        let all = vec![
            Percent {
                used_percent: 25.0,
                left_percent: 75.0,
                used: Some(25.0),
                remaining: Some(75.0),
                total: Some(100.0),
                unit: Some("a".to_string()),
            },
            Balance {
                remaining: 1.5,
                unit: Some("a".to_string()),
            },
            Used {
                used: 1.5,
                limit: Some(10.0),
                unit: Some("a".to_string()),
            },
            Unlimited { used: Some(1.5) },
            NotIncluded {
                remaining: Some(0.0),
                total: Some(0.0),
            },
            Expired,
            Expiring {
                amount: 1.5,
                expires_at: Some(1),
            },
        ];
        for value in &all {
            match value {
                Percent { .. }
                | Balance { .. }
                | Used { .. }
                | Unlimited { .. }
                | NotIncluded { .. }
                | Expired
                | Expiring { .. } => {}
            }
        }
        all
    }

    /// 展示模型序列化出来的样子：每种行主体、每种行数值各一行（字段都填上），加一份
    /// `get_quota_view` 的完整结果（带失败）。前端按这些样本核对手抄类型的字段名。
    pub(super) fn view_samples() -> Value {
        use crate::commands::QuotaCardView;
        use crate::services::quota::{
            QuotaPresentation, QuotaSourceKey, QuotaSourceSummary, QuotaViewFailure, QuotaViewLine,
        };

        let line = |subject: QuotaLineSubject, value: QuotaLineValue| QuotaViewLine {
            subject,
            value,
            resets_at: Some("2027-01-01T00:00:00Z".to_string()),
            almost_out: false,
            used_up: false,
            group_worst: true,
            position: 1,
            card_shown: true,
            compact_only: false,
            approx_usd: Some(1.5),
        };
        let subjects = line_subjects();
        let values = line_values();
        let mut lines: Vec<QuotaViewLine> = subjects
            .iter()
            .map(|subject| line(subject.clone(), values[0].clone()))
            .collect();
        lines.extend(
            values
                .iter()
                .skip(1)
                .map(|value| line(subjects[0].clone(), value.clone())),
        );
        let card = QuotaCardView {
            source: QuotaSourceSummary {
                app: "claude".to_string(),
                provider_id: "a".to_string(),
                key: Some(QuotaSourceKey::account(QuotaAccountService::Claude, "a")),
                display_kind: "claudeAccount".to_string(),
                official_api: true,
            },
            view: Some(QuotaPresentation {
                status: QuotaViewStatus::Lines,
                shape: QuotaShape::Subscription,
                lines: lines.clone(),
                failure: Some(QuotaViewFailure {
                    kind: QuotaFailureKind::Transient,
                    message: Some("a".to_string()),
                }),
                plan_name: Some("a".to_string()),
                reset_credits: Some(1),
                queried_at: Some(1),
                last_success_at: Some(1),
                last_attempt_at: 2,
                stale: true,
                shown_until: Some(3),
                empty: false,
                reset_credit_expiries: Some(vec![Some("2027-01-01T00:00:00Z".to_string()), None]),
                unavailable: Some(unavailable_reasons()[0]),
                current_login: Some(true),
                plans: vec![QuotaPlanDetail {
                    kind: plan_kinds()[0],
                    name: Some("a".to_string()),
                    total: Some(10.0),
                    total_unlimited: false,
                    used: Some(1.5),
                    used_unlimited: false,
                    remaining: Some(8.5),
                    unit: Some("a".to_string()),
                    note: Some("a".to_string()),
                    invalid_message: Some("a".to_string()),
                    tier: Some(crate::services::quota::QuotaPlanTier {
                        used_percent: 1.5,
                        left_percent: 99.0,
                        card_group: Some(card_tier_groups()[0]),
                        card_shown: true,
                        window: 0,
                        resets_at: Some("2027-01-01T00:00:00Z".to_string()),
                    }),
                }],
                reset_date: Some("2027-01-01".to_string()),
                reported_tiers: vec![crate::services::quota::QuotaReportedTier {
                    tier: "a".to_string(),
                    used_percent: 1.5,
                }],
                refresh_minutes: Some(5),
            }),
        };
        let account = crate::commands::QuotaSourceView {
            view: card.view.clone(),
            plan: Some(crate::services::claude_account::AccountPlan {
                subscription_type: Some("a".to_string()),
                rate_limit_tier: Some("a".to_string()),
            }),
        };
        json!({ "lines": lines, "cardView": card, "sourceView": account })
    }

    /// 每个认识的档名在展示模型里是什么（分组、卡片分组、窗口次序）：前端测试按它拼档位行
    /// 的夹具，不手抄这张表。
    pub(super) fn tiers() -> Value {
        use crate::services::quota::QuotaRaw;
        use crate::services::subscription as s;
        use crate::services::subscription_agy as agy;
        let names = [
            s::TIER_FIVE_HOUR,
            s::TIER_WEEKLY_LIMIT,
            s::TIER_SEVEN_DAY,
            s::TIER_SEVEN_DAY_OPUS,
            s::TIER_SEVEN_DAY_SONNET,
            s::TIER_SEVEN_DAY_FABLE,
            s::TIER_MONTHLY,
            s::TIER_THIRTY_DAY,
            s::TIER_KIMI_MONTHLY_TOTAL,
            s::TIER_KIMI_MONTHLY_CODE,
            s::TIER_CREDITS,
            s::TIER_GEMINI_PRO,
            s::TIER_GEMINI_FLASH,
            s::TIER_GEMINI_FLASH_LITE,
            "premium",
            agy::TIER_AGY_GEMINI_FIVE_HOUR,
            agy::TIER_AGY_GEMINI_WEEKLY,
            agy::TIER_AGY_GEMINI_ARGON_WEEKLY,
            agy::TIER_AGY_THIRD_PARTY_FIVE_HOUR,
            agy::TIER_AGY_THIRD_PARTY_WEEKLY,
        ];
        let mut table = serde_json::Map::new();
        for name in names {
            let view = view_of(QuotaRaw::Subscription(subscription(&[(name, 0.0, None)])));
            let line = &view["lines"][0];
            assert_eq!(
                line["subject"]["tier"], name,
                "`{name}` is not a known tier"
            );
            table.insert(name.to_string(), line["subject"].clone());
        }
        Value::Object(table)
    }

    fn subscription(
        tiers: &[(&str, f64, Option<&str>)],
    ) -> crate::services::subscription::SubscriptionQuota {
        use crate::services::subscription::{CredentialStatus, QuotaTier, SubscriptionQuota};
        let mut quota = SubscriptionQuota::not_found("claude");
        quota.credential_status = CredentialStatus::Valid;
        quota.success = true;
        quota.queried_at = Some(1_000);
        quota.tiers = tiers
            .iter()
            .map(|(name, utilization, resets_at)| QuotaTier {
                name: name.to_string(),
                utilization: *utilization,
                resets_at: resets_at.map(str::to_string),
                used_value_usd: None,
                max_value_usd: None,
            })
            .collect();
        quota
    }

    /// 一份原始结果现在的展示模型（JSON）。两个时间戳是写进仓库的时刻，换成固定值。
    fn view_of(raw: crate::services::quota::QuotaRaw) -> Value {
        let mut view = serde_json::to_value(crate::services::quota::presentation_of(raw)).unwrap();
        if !view["lastSuccessAt"].is_null() {
            view["lastSuccessAt"] = json!(1_000);
        }
        view["lastAttemptAt"] = json!(1_000);
        // 脚本结果自己不记查询时间，模型里是写进仓库的时刻
        if view["shape"] == "script" && !view["queriedAt"].is_null() {
            view["queriedAt"] = json!(1_000);
        }
        view
    }

    /// 几份有代表性的原始结果和后端替它们算出的展示模型：前端的渲染测试拿 `view` 当输入，
    /// 断言画出来的文字——「原始结果 → 模型」这一段是后端算的，不在测试里手写。
    pub(super) fn view_scenarios() -> Value {
        use crate::services::quota::QuotaRaw;
        use crate::services::subscription::{
            self as s, CredentialStatus, ExtraUsage, ResetCredits, SubscriptionQuota,
        };
        use crate::services::subscription_agy as agy;
        // 时刻都取 UTC 正午前后：界面把它们写成本地日期，换个时区跑测试也是同一天
        const RESET: Option<&str> = Some("2099-01-01T12:00:00Z");
        let scenarios = std::cell::RefCell::new(serde_json::Map::new());
        // 只带后端算出的模型：原始结果就写在下面，前端没有读它的地方
        let add_raw = |name: &str, raw: QuotaRaw| {
            let view = view_of(raw);
            let previous = scenarios
                .borrow_mut()
                .insert(name.to_string(), json!({ "view": view }));
            assert!(previous.is_none(), "duplicate scenario `{name}`");
        };
        let add = |name: &str, mut quota: SubscriptionQuota| {
            // 失败结果自己记的是现在的时间：换成固定值，夹具才不会每次生成都变
            quota.queried_at = quota.queried_at.map(|_| 1_000);
            add_raw(name, QuotaRaw::Subscription(quota));
        };

        // Claude：四档加额外用量；Sonnet 每周卡片上不列
        let mut claude = subscription(&[
            (s::TIER_FIVE_HOUR, 38.0, RESET),
            (s::TIER_SEVEN_DAY, 64.0, RESET),
            (s::TIER_SEVEN_DAY_SONNET, 10.0, None),
            (s::TIER_SEVEN_DAY_OPUS, 81.0, None),
        ]);
        claude.plan_name = Some("Max".to_string());
        claude.extra_usage = Some(ExtraUsage {
            is_enabled: true,
            monthly_limit: Some(50.0),
            used_credits: Some(3.2),
            utilization: None,
            currency: Some("USD".to_string()),
        });
        add("claudeTiers", claude);

        // ChatGPT 订阅：一档用完，带 Credits 余额和存下的重置次数
        let mut codex = subscription(&[
            (s::TIER_FIVE_HOUR, 100.0, RESET),
            (s::TIER_SEVEN_DAY, 36.0, RESET),
        ]);
        codex.plan_name = Some("Plus".to_string());
        codex.credits_balance = Some(62_500.0);
        codex.reset_credits = Some(ResetCredits {
            expires_at: vec![
                Some("2099-01-01T11:00:00Z".to_string()),
                Some("2099-01-01T13:00:00Z".to_string()),
                None,
            ],
        });
        add("codexCredits", codex.clone());
        // 没有哪一档用完时卡片上不占 Credits 的位置
        codex.tiers[0].utilization = 20.0;
        add("codexCreditsIdle", codex);

        // Antigravity：两组各有几档，卡片上各留一行、附下拉
        add(
            "agyTiers",
            subscription(&[
                (agy::TIER_AGY_GEMINI_FIVE_HOUR, 0.0, RESET),
                (agy::TIER_AGY_GEMINI_WEEKLY, 58.0, RESET),
                (agy::TIER_AGY_GEMINI_ARGON_WEEKLY, 12.0, None),
                (agy::TIER_AGY_THIRD_PARTY_FIVE_HOUR, 86.0, RESET),
                (agy::TIER_AGY_THIRD_PARTY_WEEKLY, 40.0, None),
            ]),
        );

        // 查成功但没有认识的档
        add("emptySuccess", subscription(&[("one_hour", 10.0, None)]));

        let failed = |status: CredentialStatus, message: &str| {
            SubscriptionQuota::error("claude", status, message.to_string())
        };
        add("loginExpired", failed(CredentialStatus::Expired, "expired"));
        add(
            "tokenRefreshPending",
            failed(CredentialStatus::RefreshPending, "pending"),
        );
        add("failedWithMessage", failed(CredentialStatus::Valid, "boom"));
        add("notSignedIn", SubscriptionQuota::not_found("claude"));
        // 没有报错原文、只有凭据说明的失败：主窗口写通用的「查询失败」
        let mut silent = failed(CredentialStatus::Valid, "");
        silent.error = None;
        silent.credential_message = Some("token looks odd".to_string());
        add("failedWithoutError", silent);

        // 同名的档出现两次：卡片上只留用得多的那个，附逐档的下拉
        add(
            "duplicateTiers",
            subscription(&[
                (s::TIER_FIVE_HOUR, 10.0, RESET),
                (s::TIER_FIVE_HOUR, 70.0, RESET),
                (s::TIER_SEVEN_DAY, 20.0, None),
            ]),
        );
        // 认识的档和不认识的档混着：额度行只有认识的，「测试」逐档报的是全部
        add(
            "mixedTiers",
            subscription(&[(s::TIER_FIVE_HOUR, 12.4, RESET), ("one_hour", 55.5, None)]),
        );
        // Kimi：5 小时加两个月额度池，卡片上月额度合成一行
        let mut kimi = subscription(&[
            (s::TIER_FIVE_HOUR, 10.0, RESET),
            (s::TIER_KIMI_MONTHLY_TOTAL, 30.0, RESET),
            (s::TIER_KIMI_MONTHLY_CODE, 55.0, None),
        ]);
        kimi.plan_name = Some("Allegretto".to_string());
        add("kimiTiers", kimi);
        // Kimi 没订阅的号：查成功，一档都没有
        add("noTiers", subscription(&[]));

        script_scenarios(&add_raw);
        copilot_scenarios(&add_raw);
        codebuddy_scenarios(&add_raw);
        workbuddy_scenarios(&add_raw);

        // 取数以传输层报错告终、这个键从没查到过：仓库里只有失败占位（没有原始结果可给界面）
        let account = |service| crate::services::quota::QuotaSourceKey::account(service, "a");
        for (name, key) in [
            (
                "transportErrorNeverFetched",
                account(QuotaAccountService::Codex),
            ),
            (
                "copilotTransportError",
                account(QuotaAccountService::Copilot),
            ),
            (
                "codebuddyTransportError",
                account(QuotaAccountService::Codebuddy),
            ),
            (
                "workbuddyTransportError",
                account(QuotaAccountService::Workbuddy),
            ),
            (
                "scriptTransportError",
                crate::services::quota::QuotaSourceKey::provider(crate::AppType::Claude, "a"),
            ),
        ] {
            let mut view = serde_json::to_value(
                crate::services::quota::presentation_of_transport_error(key, "offline"),
            )
            .unwrap();
            view["lastAttemptAt"] = json!(1_000);
            scenarios
                .borrow_mut()
                .insert(name.to_string(), json!({ "raw": null, "view": view }));
        }
        Value::Object(scenarios.into_inner())
    }

    /// 前端测试里写的原始额度结果（服务方 / 后端取数处给的那种 JSON）和后端替它们算出的
    /// 展示模型。前端测试照旧写「服务方回了什么」，界面拿到的模型到这里按原始结果查
    /// （`tests/utils/quotaRawCases.ts`）——测试用到的原始结果都要先列在这几张表里。
    /// 表里省掉的项按各自的缺省值补（成功、凭据有效、没有附加项）。会到期的积分、重置都用
    /// 很远的将来：积分到没到期是生成夹具时算的。
    pub(super) fn raw_cases() -> Value {
        use crate::services::codebuddy_account::CodebuddyQuota;
        use crate::services::quota::{CopilotQuota, QuotaRaw};
        use crate::services::subscription::{CredentialStatus, SubscriptionQuota};
        use crate::services::workbuddy_account::quota::{QuotaUnavailable, WorkBuddyQuota};

        fn parse(table: &str) -> Vec<Value> {
            serde_json::from_str(table).expect("raw case table is valid JSON")
        }
        /// `input` 里给了的项盖掉 `base` 里的缺省值。
        fn over(mut base: Value, input: &Value) -> Value {
            for (key, value) in input.as_object().expect("a raw case is an object") {
                base[key] = value.clone();
            }
            base
        }
        let pair = |raw: QuotaRaw| json!({ "raw": raw.to_json(), "view": view_of(raw) });
        let text = |value: &Value| value.as_str().map(str::to_string);
        let status = |value: &Value| -> CredentialStatus {
            serde_json::from_value(value.clone()).expect("credential status")
        };

        let subscription: Vec<Value> = parse(SUBSCRIPTION_CASES)
            .iter()
            .map(|input| {
                let mut quota = over(
                    json!({
                        "tool": "test", "credentialStatus": "valid", "credentialMessage": null,
                        "success": true, "tiers": [], "extraUsage": null, "error": null,
                        "queriedAt": 1_000,
                    }),
                    input,
                );
                for tier in quota["tiers"].as_array_mut().expect("tiers") {
                    if tier.get("resetsAt").is_none() {
                        tier["resetsAt"] = Value::Null;
                    }
                }
                let quota: SubscriptionQuota =
                    serde_json::from_value(quota).expect("subscription case");
                pair(QuotaRaw::Subscription(quota))
            })
            .collect();

        let copilot: Vec<Value> = parse(COPILOT_CASES)
            .iter()
            .map(|input| {
                let unlimited = json!({
                    "entitlement": 0, "remaining": 0, "percent_remaining": 100.0,
                    "unlimited": true,
                });
                let usage = input
                    .get("usage")
                    .filter(|usage| !usage.is_null())
                    .map(|usage| {
                        let mut usage = usage.clone();
                        for item in ["premium_interactions", "completions", "chat"] {
                            let detail = &mut usage["quota_snapshots"][item];
                            *detail = if detail.is_null() {
                                unlimited.clone()
                            } else {
                                over(
                                    json!({ "percent_remaining": 0.0, "unlimited": false }),
                                    detail,
                                )
                            };
                        }
                        serde_json::from_value(usage).expect("copilot usage case")
                    });
                let failure_kind = input
                    .get("failureKind")
                    .filter(|kind| !kind.is_null())
                    .map(|kind| serde_json::from_value(kind.clone()).expect("failure kind"));
                pair(QuotaRaw::Copilot(CopilotQuota {
                    queried_at: usage.as_ref().map(|_| 1_000),
                    usage,
                    failure_kind,
                    error: input.get("error").and_then(text),
                }))
            })
            .collect();

        let codebuddy: Vec<Value> = parse(CODEBUDDY_CASES)
            .iter()
            .map(|input| {
                let field = |name: &str| input.get(name).cloned().unwrap_or(Value::Null);
                let number = |name: &str| field(name).as_f64().unwrap_or(0.0);
                let flag = |name: &str, default: bool| field(name).as_bool().unwrap_or(default);
                let credential = field("credentialStatus");
                let mut quota = CodebuddyQuota::failed(
                    if credential.is_null() {
                        CredentialStatus::Valid
                    } else {
                        status(&credential)
                    },
                    "",
                );
                quota.success = flag("success", true);
                quota.plan_name = text(&field("planName"));
                quota.is_paid = quota.plan_name.is_some();
                quota.enterprise = flag("enterprise", false);
                quota.unlimited = flag("unlimited", false);
                quota.total = number("total");
                quota.remaining = number("remaining");
                quota.used = number("used");
                quota.expiries = match field("expiries") {
                    Value::Null => None,
                    list => Some(serde_json::from_value(list).expect("expiries")),
                };
                quota.error = text(&field("error"));
                quota.failure_kind = match field("failureKind") {
                    Value::Null => None,
                    kind => Some(serde_json::from_value(kind).expect("failure kind")),
                };
                quota.queried_at = Some(1_000);
                pair(QuotaRaw::Codebuddy(quota))
            })
            .collect();

        let workbuddy: Vec<Value> = parse(WORKBUDDY_CASES)
            .iter()
            .map(|input| {
                let snapshot = input
                    .get("snapshot")
                    .filter(|snapshot| !snapshot.is_null())
                    .map(|snapshot| {
                        serde_json::from_value(over(json!({ "queriedAt": 1_000 }), snapshot))
                            .expect("workbuddy snapshot case")
                    });
                let unavailable = input
                    .get("unavailable")
                    .and_then(Value::as_str)
                    .map(|reason| match reason {
                        "not_running" => QuotaUnavailable::NotRunning,
                        "not_current" => QuotaUnavailable::NotCurrent,
                        "not_signed_in" => QuotaUnavailable::NotSignedIn,
                        "failed" => QuotaUnavailable::Failed,
                        other => panic!("unknown unavailable reason `{other}`"),
                    });
                pair(QuotaRaw::Workbuddy(WorkBuddyQuota {
                    snapshot,
                    current: input
                        .get("current")
                        .and_then(Value::as_bool)
                        .unwrap_or(false),
                    unavailable,
                    error: input.get("error").and_then(text),
                }))
            })
            .collect();

        let script: Vec<Value> = parse(SCRIPT_CASES)
            .into_iter()
            .map(|input| {
                let result: crate::provider::UsageResult =
                    serde_json::from_value(input).expect("script case");
                pair(QuotaRaw::Script(result))
            })
            .collect();

        json!({
            "script": script,
            "subscription": subscription,
            "copilot": copilot,
            "codebuddy": codebuddy,
            "workbuddy": workbuddy,
        })
    }

    const SCRIPT_CASES: &str = r#"[
        {"success": true, "data": [{"planName": "Zhipu GLM", "remaining": 14.68, "unit": "CNY"}]},
        {"success": true, "data": [{"planName": "five_hour", "total": 100, "used": 20, "remaining": 80, "unit": "%"}]},
        {"success": true, "data": [{"planName": "five_hour", "total": 100, "used": 0, "remaining": 100, "unit": "%"}, {"planName": "seven_day", "total": 100, "used": 30, "remaining": 70, "unit": "%"}]},
        {"success": true, "data": [{"planName": "Plan A", "remaining": 10, "unit": "USD"}, {"planName": "Plan B", "remaining": 20, "unit": "USD"}]},
        {"success": true, "data": [{"planName": "five_hour", "total": 100, "remaining": 40, "unit": "%"}]},
        {"success": true, "data": [{"planName": "five_hour", "used": 23, "unit": "%"}, {"planName": "kimi_monthly_total", "used": 40, "unit": "%"}, {"planName": "kimi_monthly_code", "used": 35, "unit": "%"}]},
        {"success": true, "data": [{"isValid": true, "remaining": 1, "unit": "CNY"}]}
    ]"#;

    const SUBSCRIPTION_CASES: &str = r#"[
        {"tiers": [{"name": "five_hour", "utilization": 12}, {"name": "seven_day", "utilization": 25}, {"name": "seven_day_fable", "utilization": 95, "resetsAt": "2026-09-12T00:00:00Z"}]},
        {"tiers": [{"name": "five_hour", "utilization": 12}, {"name": "seven_day", "utilization": 25}, {"name": "seven_day_fable", "utilization": 95}]},
        {"tiers": [{"name": "five_hour", "utilization": 12}, {"name": "seven_day", "utilization": 25}, {"name": "seven_day_fable", "utilization": 100, "resetsAt": "2026-09-12T00:00:00Z"}]},
        {"tiers": [{"name": "five_hour", "utilization": 12}, {"name": "seven_day", "utilization": 25}]},
        {"tiers": [{"name": "seven_day_fable", "utilization": 0}]},
        {"tiers": [{"name": "seven_day_fable", "utilization": 37}]},
        {"tiers": [{"name": "five_hour", "utilization": 23}, {"name": "kimi_monthly_total", "utilization": 40}, {"name": "kimi_monthly_code", "utilization": 35}]},
        {"tiers": [{"name": "five_hour", "utilization": 23}, {"name": "kimi_monthly_total", "utilization": 40}, {"name": "kimi_monthly_code", "utilization": 80, "resetsAt": "2026-09-12T00:00:00Z"}]},
        {"tiers": [{"name": "agy_gemini_five_hour", "utilization": 10}, {"name": "agy_gemini_weekly", "utilization": 40, "resetsAt": "2026-09-12T00:00:00Z"}, {"name": "agy_third_party_five_hour", "utilization": 95}, {"name": "agy_third_party_weekly", "utilization": 20}]},
        {"tiers": [{"name": "agy_gemini_five_hour", "utilization": 10}, {"name": "agy_gemini_weekly", "utilization": 40, "resetsAt": "2026-09-12T00:00:00Z"}, {"name": "agy_gemini_argon_weekly", "utilization": 70}, {"name": "agy_third_party_five_hour", "utilization": 95}, {"name": "agy_third_party_weekly", "utilization": 20}]},
        {"tiers": [{"name": "five_hour", "utilization": 10}]},
        {"success": false, "credentialStatus": "refresh_pending", "error": "raw backend message"},
        {"success": false, "credentialStatus": "expired", "error": "raw backend message"},
        {"success": false, "credentialStatus": "expired"},
        {"tiers": [{"name": "five_hour", "utilization": 12}, {"name": "seven_day", "utilization": 25}], "resetCredits": {"expiresAt": ["2026-09-20T00:00:00Z", null]}},
        {"tiers": [{"name": "five_hour", "utilization": 12}, {"name": "seven_day", "utilization": 25}], "resetCredits": {"expiresAt": []}},
        {"tiers": [{"name": "five_hour", "utilization": 12}, {"name": "seven_day", "utilization": 25}], "resetCredits": {"expiresAt": ["2026-09-20T00:00:00Z", null]}, "creditsBalance": 62500},
        {"tiers": [{"name": "five_hour", "utilization": 100}, {"name": "seven_day", "utilization": 25}], "resetCredits": {"expiresAt": ["2026-09-20T00:00:00Z", null]}, "creditsBalance": 62500},
        {"tiers": [{"name": "seven_day", "utilization": 100}], "resetCredits": {"expiresAt": ["2026-09-20T00:00:00Z", null]}, "creditsBalance": 62500},
        {"tiers": [{"name": "five_hour", "utilization": 12}, {"name": "seven_day", "utilization": 25}], "resetCredits": {"expiresAt": ["2026-09-20T00:00:00Z"]}, "creditsBalance": 62500},
        {"tiers": [{"name": "five_hour", "utilization": 100}, {"name": "seven_day", "utilization": 25}]},
        {"tiers": [{"name": "five_hour", "utilization": 12}]},
        {"tiers": [{"name": "five_hour", "utilization": 38}, {"name": "seven_day", "utilization": 95}]},
        {"tiers": [{"name": "five_hour", "utilization": 12}], "planName": "Plus"},
        {"success": false, "error": "HTTP 500"},
        {"success": false, "error": "API error (HTTP 500)"},
        {"tiers": [{"name": "agy_gemini_five_hour", "utilization": 30}]},
        {"tiers": [{"name": "agy_gemini_five_hour", "utilization": 10}]},
        {"success": false, "credentialStatus": "not_found"},
        {"tiers": [{"name": "agy_gemini_five_hour", "utilization": 15}]},
        {"tiers": [{"name": "agy_gemini_five_hour", "utilization": 40}]},
        {"tiers": [{"name": "agy_gemini_five_hour", "utilization": 20}]},
        {"tiers": [{"name": "agy_gemini_five_hour", "utilization": 25}]},
        {"tiers": [{"name": "agy_gemini_five_hour", "utilization": 85, "resetsAt": "2020-01-01T00:00:00Z"}]},
        {"tiers": [{"name": "agy_gemini_five_hour", "utilization": 50}]},
        {"tiers": [{"name": "agy_gemini_five_hour", "utilization": 60}]},
        {"success": false, "credentialStatus": "not_found", "failureKind": "unavailable"},
        {"tiers": [{"name": "agy_gemini_five_hour", "utilization": 30}], "failureKind": "unavailable"}
    ]"#;

    const COPILOT_CASES: &str = r#"[
        {"usage": {"copilot_plan": "individual", "access_type_sku": "free_limited_copilot", "quota_reset_date": "2099-01-01", "quota_snapshots": {"premium_interactions": {"entitlement": 0, "remaining": 0, "has_quota": false}, "completions": {"entitlement": 2000, "remaining": 500, "has_quota": true}, "chat": {"entitlement": 200, "remaining": 200, "has_quota": true}}}},
        {"usage": {"copilot_plan": "individual", "quota_reset_date": "2099-01-01", "quota_snapshots": {"premium_interactions": {"entitlement": 0, "remaining": 0}, "completions": {"entitlement": 2000, "remaining": 2000, "has_quota": true}, "chat": {"entitlement": 0, "remaining": 0, "unlimited": true, "has_quota": true}}}},
        {"usage": {"copilot_plan": "individual_max", "quota_reset_date": "2099-01-01", "quota_snapshots": {"premium_interactions": {"entitlement": 20000, "remaining": 20000, "has_quota": true}, "completions": {"entitlement": 0, "remaining": 0, "unlimited": true, "has_quota": true}, "chat": {"entitlement": 0, "remaining": 0, "unlimited": true, "has_quota": true}}}},
        {"usage": {"copilot_plan": "individual_max", "quota_reset_date": "2099-01-01", "quota_snapshots": {"premium_interactions": {"entitlement": 20000, "remaining": 19500, "has_quota": true}, "completions": {"entitlement": 2000, "remaining": 500, "has_quota": true}, "chat": {"entitlement": 0, "remaining": 0, "unlimited": true, "has_quota": true}}}},
        {"failureKind": "loginExpired", "error": "401"},
        {"failureKind": "configError", "error": "HTTP 403"},
        {"failureKind": "transient"},
        {"failureKind": "noCredentials", "error": "x"}
    ]"#;

    const CODEBUDDY_CASES: &str = r#"[
        {"planName": "体验版", "total": 200, "remaining": 150, "used": 50},
        {"planName": "体验版", "total": 200, "remaining": 150, "used": 50, "expiries": [{"credits": 120, "expiresAt": 4070952000000}, {"credits": 30, "expiresAt": 4072161600000}]},
        {"success": false, "credentialStatus": "refresh_pending", "total": 200, "remaining": 150, "used": 50}
    ]"#;

    const WORKBUDDY_CASES: &str = r#"[
        {"snapshot": {"planName": "体验版", "total": 1500, "remaining": 300, "used": 1200}, "current": true},
        {"snapshot": {"total": 0, "remaining": 0, "used": 12.5, "unlimited": true}, "current": true},
        {"snapshot": {"planName": "体验版", "total": 1500, "remaining": 300, "used": 1200}, "current": true, "unavailable": "not_running"},
        {"current": true, "unavailable": "not_running"},
        {"current": true, "unavailable": "failed"},
        {"snapshot": {"planName": "体验版", "total": 1500, "remaining": 0, "used": 1500}, "current": true},
        {"current": true, "unavailable": "failed", "error": "boom"},
        {"snapshot": {"planName": "体验版", "total": 1500, "remaining": 300, "used": 1200, "expiries": [{"credits": 50, "expiresAt": 4066545600000}, {"credits": 496.52, "expiresAt": 4068187200000}, {"credits": 3.48, "expiresAt": 4068187260000}, {"credits": 1500, "expiresAt": 4069224000000}, {"credits": 120, "expiresAt": null}]}, "current": true},
        {"snapshot": {"planName": "体验版", "total": 1500, "remaining": 300, "used": 1200, "expiries": [{"credits": 10, "expiresAt": 4066804800000}]}, "current": true, "unavailable": "not_running"},
        {"snapshot": {"planName": "体验版", "total": 1500, "remaining": 300, "used": 1200, "expiries": [{"credits": 50, "expiresAt": 4066545600000}, {"credits": 496.52, "expiresAt": 4068187200000}, {"credits": 3.48, "expiresAt": 4068187260000}, {"credits": 1500, "expiresAt": 4069224000000}, {"credits": 120, "expiresAt": null}]}, "current": true, "unavailable": "not_running"},
        {"unavailable": "not_current"},
        {"snapshot": {"planName": "体验版", "total": 1500, "remaining": 300, "used": 1200, "expiries": []}, "current": true},
        {"current": true, "unavailable": "not_signed_in"},
        {"snapshot": {"planName": "体验版", "total": 1500, "remaining": 300, "used": 1200, "expiries": [{"credits": 5, "expiresAt": null}]}, "current": true},
        {"snapshot": {"planName": "体验版", "total": 1500, "remaining": 750, "used": 750}, "current": true, "unavailable": "not_running"}
    ]"#;

    /// 脚本形状的结果（第三方余额 / Coding Plan 套餐 / 自定义脚本 / 卡上存着的官方模板）：
    /// 样本名和后端取数处给的那份 JSON。
    const SCRIPT_SCENARIOS: &str = r#"[
        ["scriptBalance", {"success": true, "data": [{"remaining": 82.1, "unit": "USD"}]}],
        ["scriptBalanceOfTotal", {"success": true, "data": [{"planName": "Pay as you go", "remaining": 12.345, "total": 50, "used": 37.655, "unit": "CNY"}]}],
        ["scriptBalanceOwed", {"success": true, "data": [{"remaining": -3.5, "unit": "USD"}]}],
        ["scriptBalanceZero", {"success": true, "data": [{"remaining": 0, "unit": "USD", "extra": "top up"}]}],
        ["scriptMultiPlan", {"success": true, "data": [
            {"planName": "Pro", "remaining": 12.5, "total": 100, "used": 87.5, "unit": "USD", "extra": "renews monthly"},
            {"planName": "Bonus", "remaining": 3, "total": -1, "unit": "credits"},
            {"planName": "Old", "isValid": false, "invalidMessage": "expired on 2026-01-01"},
            {"planName": "Gone", "isValid": false},
            {"planName": "Metered", "used": 42.125, "unit": "USD"},
            {"planName": "Unlimited", "used": -1},
            {"used": 7},
            {"planName": "Nothing"}
        ]}],
        ["scriptExpiredOnly", {"success": true, "data": [{"isValid": false, "invalidMessage": "账户欠费"}]}],
        ["scriptNothingToDraw", {"success": true, "data": [{"planName": "Nothing"}]}],
        ["scriptTokenPlan", {"success": true, "data": [
            {"planName": "five_hour", "remaining": 62, "total": 100, "used": 38, "unit": "%", "isValid": true, "extra": "2099-01-01T12:00:00Z"},
            {"planName": "weekly_limit", "remaining": 5, "total": 100, "used": 95, "unit": "%", "isValid": true, "extra": "2099-01-03T12:00:00Z"},
            {"planName": "monthly", "remaining": 100, "total": 100, "used": 0, "unit": "%", "isValid": true}
        ]}],
        ["scriptTokenPlanSingle", {"success": true, "data": [
            {"planName": "five_hour", "remaining": 0, "total": 100, "used": 100, "unit": "%", "isValid": true, "extra": "2099-01-01T12:00:00Z"}
        ]}],
        ["scriptTokenPlanKimi", {"success": true, "data": [
            {"planName": "five_hour", "remaining": 77, "total": 100, "used": 23, "unit": "%", "isValid": true},
            {"planName": "kimi_monthly_total", "remaining": 60, "total": 100, "used": 40, "unit": "%", "isValid": true},
            {"planName": "kimi_monthly_code", "remaining": 20, "total": 100, "used": 80, "unit": "%", "isValid": true, "extra": "2099-01-01T12:00:00Z"}
        ]}],
        ["scriptTokenPlanZenmux", {"success": true, "data": [
            {"planName": "five_hour", "remaining": 87.6, "total": 100, "used": 12.4, "unit": "%", "isValid": true, "extra": "{\"resetsAt\":\"2099-01-01T12:00:00Z\",\"usedValueUsd\":1.5,\"maxValueUsd\":20,\"planLabel\":\"ZenMux·PRO\"}"},
            {"planName": "weekly_limit", "remaining": 44.5, "total": 100, "used": 55.5, "unit": "%", "isValid": true, "extra": "{\"resetsAt\":null,\"usedValueUsd\":30,\"maxValueUsd\":60}"}
        ]}],
        ["scriptTokenPlanOddTiers", {"success": true, "data": [
            {"planName": "five_hour", "used": 10, "unit": "%"},
            {"planName": "five_hour", "used": 70, "unit": "%", "extra": "not a date"},
            {"planName": "one_hour", "used": 33.3, "unit": "%"},
            {"planName": "seven_day", "unit": "%"},
            {"used": 5, "unit": "%"}
        ]}],
        ["scriptTokenPlanBalanceFallback", {"success": true, "data": [{"planName": "账户余额", "remaining": 18.6, "unit": "CNY"}]}],
        ["scriptOfficialTemplate", {"success": true, "data": [
            {"planName": "five_hour", "remaining": 62, "total": 100, "used": 38, "unit": "%", "isValid": true, "extra": "2099-01-01T12:00:00Z"},
            {"planName": "seven_day", "remaining": 36, "total": 100, "used": 64, "unit": "%", "isValid": true}
        ]}],
        ["scriptTierWithoutTotal", {"success": true, "data": [
            {"planName": "five_hour", "used": 30, "unit": "%"},
            {"planName": "monthly", "remaining": 9.5, "unit": "USD"}
        ]}],
        ["scriptEmpty", {"success": true, "data": []}],
        ["scriptFailed", {"success": false, "error": "HTTP 401"}],
        ["scriptFailedWithoutMessage", {"success": false}],
        ["scriptFailedTransient", {"success": false, "error": "API error (HTTP 503)", "failureKind": "transient"}],
        ["scriptFailedNoCredentials", {"success": false, "error": "API key is empty", "failureKind": "noCredentials"}]
    ]"#;

    fn script_scenarios(add: &dyn Fn(&str, crate::services::quota::QuotaRaw)) {
        let table: Vec<(String, crate::provider::UsageResult)> =
            serde_json::from_str(SCRIPT_SCENARIOS).expect("script scenario table");
        for (name, result) in table {
            add(&name, crate::services::quota::QuotaRaw::Script(result));
        }
    }

    /// 2099-01-01T12:00:00Z（毫秒）
    const FAR: i64 = 4_070_952_000_000;
    const HOUR: i64 = 3_600_000;

    fn copilot_scenarios(add: &dyn Fn(&str, crate::services::quota::QuotaRaw)) {
        use crate::services::quota::CopilotQuota;
        use crate::services::quota::QuotaRaw;
        let detail =
            |entitlement: i64, remaining: i64, unlimited: bool, has_quota: Option<bool>| {
                json!({
                    "entitlement": entitlement, "remaining": remaining, "percent_remaining": 0.0,
                    "unlimited": unlimited, "has_quota": has_quota,
                })
            };
        let unlimited = || detail(0, 0, true, None);
        let fetched =
            |sku: Option<&str>, plan: &str, premium: Value, completions: Value, chat: Value| {
                let usage = serde_json::from_value(json!({
                    "copilot_plan": plan,
                    "access_type_sku": sku,
                    "quota_reset_date": "2099-01-01",
                    "quota_snapshots": {
                        "premium_interactions": premium, "completions": completions, "chat": chat,
                    },
                }))
                .expect("usage fixture");
                let quota = CopilotQuota {
                    usage: Some(usage),
                    failure_kind: None,
                    error: None,
                    queried_at: Some(1_000),
                };
                QuotaRaw::Copilot(quota)
            };
        // Pro：只有 Credits 有额度，快用完
        add(
            "copilotPro",
            fetched(
                Some("monthly_subscriber_quota"),
                "individual",
                detail(300, 30, false, Some(true)),
                unlimited(),
                unlimited(),
            ),
        );
        // Free：Credits 不含，补全和聊天各有月上限
        add(
            "copilotFree",
            fetched(
                Some("free_limited_copilot"),
                "individual",
                detail(0, 0, false, Some(false)),
                detail(2000, 500, false, Some(true)),
                detail(50, 0, false, Some(true)),
            ),
        );
        // 三项都有额度（旧响应没有 has_quota）
        add(
            "copilotAllCounted",
            fetched(
                None,
                "individual_pro",
                detail(1500, 1200, false, None),
                detail(4000, 4000, false, None),
                detail(100, 55, false, None),
            ),
        );
        // 三项都不限量：没有可画的行
        add(
            "copilotUnlimited",
            fetched(None, "business", unlimited(), unlimited(), unlimited()),
        );
        // Credits 标着不限量却带着总额：那一行只给托盘
        add(
            "copilotPremiumUnlimitedWithTotal",
            fetched(
                None,
                "enterprise",
                detail(300, 30, true, Some(true)),
                unlimited(),
                unlimited(),
            ),
        );
        let failed = |kind: QuotaFailureKind, message: Option<&str>| {
            QuotaRaw::Copilot(CopilotQuota::failed(kind, message.map(str::to_string)))
        };
        add(
            "copilotLoginExpired",
            failed(QuotaFailureKind::LoginExpired, Some("401")),
        );
        add(
            "copilotTokenRefreshPending",
            failed(QuotaFailureKind::TokenRefreshPending, None),
        );
        add(
            "copilotFailed",
            failed(QuotaFailureKind::ConfigError, Some("HTTP 404")),
        );
        add(
            "copilotFailedWithoutMessage",
            failed(QuotaFailureKind::ConfigError, None),
        );
        // 没有凭据（账号不在了）：不显示
        add(
            "copilotNoCredentials",
            failed(QuotaFailureKind::NoCredentials, Some("no GitHub account")),
        );
    }

    fn expiry(credits: f64, expires_at: Option<i64>) -> Value {
        json!({ "credits": credits, "expiresAt": expires_at })
    }

    fn codebuddy_scenarios(add: &dyn Fn(&str, crate::services::quota::QuotaRaw)) {
        use crate::services::codebuddy_account::CodebuddyQuota;
        use crate::services::quota::QuotaRaw;
        use crate::services::subscription::CredentialStatus;
        let failed = |status: CredentialStatus, message: &str| {
            let mut quota = CodebuddyQuota::failed(status, message);
            quota.queried_at = Some(1_000);
            quota
        };
        let ok = |plan: Option<&str>, total: f64, remaining: f64, expiries: Option<Value>| {
            let mut quota = failed(CredentialStatus::Valid, "");
            quota.success = true;
            quota.error = None;
            quota.plan_name = plan.map(str::to_string);
            quota.is_paid = plan.is_some();
            quota.total = total;
            quota.remaining = remaining;
            quota.used = total - remaining;
            quota.expiries = expiries.map(|value| serde_json::from_value(value).unwrap());
            quota
        };
        let put = |name: &str, quota: CodebuddyQuota| add(name, QuotaRaw::Codebuddy(quota));

        // 个人版：快用完；两笔同一天到期、一笔下个月、一笔不过期
        put(
            "codebuddyPaid",
            ok(
                Some("专业版"),
                1000.0,
                150.0,
                Some(json!([
                    expiry(60.0, Some(FAR)),
                    expiry(40.0, Some(FAR + HOUR)),
                    expiry(30.5, Some(FAR + 31 * 24 * HOUR)),
                    expiry(19.5, None),
                ])),
            ),
        );
        // 只有一笔会到期的积分；一万以上写成紧凑的数
        put(
            "codebuddyLarge",
            ok(
                Some("Pro"),
                250_000.0,
                123_456.0,
                Some(json!([expiry(123_456.0, Some(FAR))])),
            ),
        );
        // 没查到套餐明细：只有总量
        put("codebuddyNoDetail", ok(Some("体验版"), 500.0, 500.0, None));
        put(
            "codebuddyUsedUp",
            ok(Some("体验版"), 500.0, 0.0, Some(json!([]))),
        );
        // 企业版：没有套餐名
        let mut enterprise = ok(
            None,
            2000.0,
            1500.0,
            Some(json!([expiry(1500.0, Some(FAR))])),
        );
        enterprise.enterprise = true;
        put("codebuddyEnterprise", enterprise.clone());
        enterprise.unlimited = true;
        enterprise.total = 0.0;
        enterprise.remaining = 0.0;
        enterprise.used = 321.0;
        enterprise.expiries = None;
        put("codebuddyEnterpriseUnlimited", enterprise);

        put(
            "codebuddyLoginExpired",
            failed(CredentialStatus::Expired, "expired"),
        );
        put(
            "codebuddyRefreshPending",
            failed(CredentialStatus::RefreshPending, "pending"),
        );
        put("codebuddyFailed", failed(CredentialStatus::Valid, "boom"));
        put(
            "codebuddyFailedWithoutMessage",
            failed(CredentialStatus::Valid, ""),
        );
        put(
            "codebuddyNotFound",
            failed(CredentialStatus::NotFound, "no account"),
        );
    }

    fn workbuddy_scenarios(add: &dyn Fn(&str, crate::services::quota::QuotaRaw)) {
        use crate::services::quota::QuotaRaw;
        use crate::services::workbuddy_account::quota::{QuotaUnavailable, WorkBuddyQuota};
        let snapshot = |plan: Option<&str>, total: f64, remaining: f64, expiries: Option<Value>| {
            serde_json::from_value(json!({
                "planName": plan,
                "isPaid": plan.is_some(),
                "total": total,
                "remaining": remaining,
                "used": total - remaining,
                "queriedAt": 1_000,
                "expiries": expiries,
            }))
            .expect("snapshot fixture")
        };
        let quota = |snapshot,
                     current: bool,
                     unavailable: Option<QuotaUnavailable>,
                     error: Option<&str>| {
            QuotaRaw::Workbuddy(WorkBuddyQuota {
                snapshot,
                current,
                unavailable,
                error: error.map(str::to_string),
            })
        };
        let expiries = || {
            json!([
                expiry(120.0, Some(FAR)),
                expiry(376.0, Some(FAR + 40 * 24 * HOUR)),
                expiry(4.0, None),
            ])
        };
        let paid = || Some(snapshot(Some("专业版"), 1000.0, 500.0, Some(expiries())));
        // 刚查到的
        add("workbuddyFresh", quota(paid(), true, None, None));
        // 没有套餐名、没有会到期的积分、快用完
        add(
            "workbuddyPlain",
            quota(Some(snapshot(None, 200.0, 20.0, None)), true, None, None),
        );
        add(
            "workbuddyUsedUp",
            quota(
                Some(snapshot(Some("体验版"), 200.0, 0.0, Some(json!([])))),
                true,
                None,
                None,
            ),
        );
        // 不限额的企业号：只写已用
        let mut unlimited: crate::services::workbuddy_account::quota::WorkBuddyQuotaSnapshot =
            snapshot(Some("企业版"), 0.0, 0.0, None);
        unlimited.unlimited = true;
        unlimited.used = 321.0;
        add(
            "workbuddyUnlimited",
            quota(Some(unlimited), true, None, None),
        );
        // 显示的是上一次的结果，各有原因
        for (name, current, reason, error) in [
            (
                "workbuddyStaleNotRunning",
                true,
                QuotaUnavailable::NotRunning,
                None,
            ),
            (
                "workbuddyStaleNotCurrent",
                false,
                QuotaUnavailable::NotCurrent,
                None,
            ),
            (
                "workbuddyStaleNotSignedIn",
                true,
                QuotaUnavailable::NotSignedIn,
                None,
            ),
            (
                "workbuddyStaleFailed",
                true,
                QuotaUnavailable::Failed,
                Some("ipc boom"),
            ),
        ] {
            add(name, quota(paid(), current, Some(reason), error));
        }
        // 还没有任何结果
        for (name, current, reason, error) in [
            (
                "workbuddyNotRunning",
                true,
                QuotaUnavailable::NotRunning,
                None,
            ),
            (
                "workbuddyNotRunningOther",
                false,
                QuotaUnavailable::NotRunning,
                None,
            ),
            (
                "workbuddyNotCurrent",
                false,
                QuotaUnavailable::NotCurrent,
                None,
            ),
            (
                "workbuddyNotSignedIn",
                true,
                QuotaUnavailable::NotSignedIn,
                None,
            ),
            (
                "workbuddyFailed",
                true,
                QuotaUnavailable::Failed,
                Some("ipc boom"),
            ),
            (
                "workbuddyFailedWithoutMessage",
                true,
                QuotaUnavailable::Failed,
                None,
            ),
        ] {
            add(name, quota(None, current, Some(reason), error));
        }
    }

    /// 各枚举序列化给前端的全部取值。
    pub(super) fn fixture() -> Value {
        let display_kinds: Vec<Value> = displays()
            .iter()
            .map(|display| serde_json::to_value(display).unwrap()["kind"].clone())
            .collect();
        let unresolved_reasons: Vec<Value> = unresolved_reasons()
            .iter()
            .map(|reason| serde_json::to_value(reason).unwrap()["reason"].clone())
            .collect();
        let kinds = |values: Vec<Value>| -> Vec<Value> {
            values.iter().map(|value| value["kind"].clone()).collect()
        };
        let line_subject_kinds = kinds(
            line_subjects()
                .iter()
                .map(|subject| serde_json::to_value(subject).unwrap())
                .collect(),
        );
        let line_value_kinds = kinds(
            line_values()
                .iter()
                .map(|value| serde_json::to_value(value).unwrap())
                .collect(),
        );
        json!({
            "displayKinds": display_kinds,
            "accountServices": account_services(),
            "failureKinds": failure_kinds(),
            "shapes": shapes(),
            "cardKinds": card_kinds(),
            "accountBindings": account_bindings(),
            "accountUnresolvedReasons": unresolved_reasons,
            "usageTemplates": usage_templates(),
            "viewStatuses": view_statuses(),
            "tierGroups": tier_groups(),
            "copilotItems": copilot_items(),
            "cardTierGroups": card_tier_groups(),
            "planKinds": plan_kinds(),
            "unavailableReasons": unavailable_reasons(),
            "lineSubjectKinds": line_subject_kinds,
            "lineValueKinds": line_value_kinds,
        })
    }
}

#[test]
fn backend_constants_match_shared_fixture() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../tests/config/backendConstants.json");
    let coding_plan: Map<String, Value> = CODING_PLAN_URLS
        .iter()
        .map(|url| {
            let id = crate::services::coding_plan::detect_provider_id(url);
            (url.to_string(), json!(id))
        })
        .collect();
    let balance: Map<String, Value> = BALANCE_URLS
        .iter()
        .map(|url| {
            let id = crate::services::balance::detect_provider_id(url);
            (url.to_string(), json!(id))
        })
        .collect();
    let profile_scope: Map<String, Value> = AppType::all()
        .map(|app| {
            let scope = crate::services::profile::ProfileScope::for_app(&app);
            (app.as_str().to_string(), json!(scope.map(|s| s.as_str())))
        })
        .collect();
    let session_provider_label: Map<String, Value> = AppType::all()
        .map(|app| {
            let label = crate::services::usage_stats::session_provider_label(&app);
            (app.as_str().to_string(), json!(label))
        })
        .collect();
    let user_agent: Map<String, Value> = USER_AGENT_SAMPLES
        .iter()
        .map(|ua| {
            let valid = crate::provider::parse_custom_user_agent(Some(ua)).is_ok();
            (ua.to_string(), json!(valid))
        })
        .collect();
    let routing: Vec<Value> = routing_cards()
        .into_iter()
        .map(|(name, card)| {
            let provider: crate::provider::Provider = serde_json::from_value(card.clone()).unwrap();
            let by_app: Map<String, Value> = crate::tray::TRAY_APPS
                .iter()
                .map(|app| {
                    let needs = crate::tray::provider_needs_routing(app, &provider);
                    (app.as_str().to_string(), json!(needs))
                })
                .collect();
            json!({"name": name, "provider": card, "needsRouting": by_app})
        })
        .collect();
    let app_order: Vec<Value> = APP_ORDER_SAMPLES
        .iter()
        .map(|saved| {
            let saved: Vec<String> = saved.iter().map(|id| id.to_string()).collect();
            let ordered: Vec<String> = AppType::ordered(Some(&saved))
                .iter()
                .map(|app| app.as_str().to_string())
                .collect();
            json!({"saved": saved, "ordered": ordered})
        })
        .collect();
    let constants = json!({
        "copilotReasoningEfforts": crate::copilot_config::REASONING_EFFORTS,
        "codexReservedModelProviderIds": crate::codex_config::CODEX_RESERVED_MODEL_PROVIDER_IDS,
        "codexWireApis": {
            "chat": crate::codex_config::CHAT_WIRE_APIS,
            "anthropic": crate::codex_config::ANTHROPIC_WIRE_APIS,
        },
        "hermesProviderSource": {
            "field": crate::hermes_config::PROVIDER_SOURCE_FIELD,
            "customList": crate::hermes_config::PROVIDER_SOURCE_CUSTOM_LIST,
            "dict": crate::hermes_config::PROVIDER_SOURCE_DICT,
        },
        "codingPlanProviderByUrl": coding_plan,
        "balanceProviderByUrl": balance,
        "kimiMonthlyTiers": [
            crate::services::subscription::TIER_KIMI_MONTHLY_TOTAL,
            crate::services::subscription::TIER_KIMI_MONTHLY_CODE,
        ],
        "quotaWarnBelowPercent": crate::services::quota::WARN_BELOW_PERCENT,
        "quotaKeepLastGoodMs": crate::services::quota::KEEP_LAST_GOOD_MS,
        "exchangeRateCurrencies": crate::services::exchange_rates::TARGET_CURRENCIES,
        "customIcon": {
            "prefix": crate::services::provider::icon::CUSTOM_ICON_PREFIX,
            "maxLength": crate::services::provider::icon::MAX_CUSTOM_ICON_LENGTH,
            "maxDimension": crate::services::provider::icon::MAX_CUSTOM_ICON_DIMENSION,
        },
        "profileScopeByApp": profile_scope,
        "sessionProviderLabelByApp": session_provider_label,
        "userAgentValid": user_agent,
        "providerNeedsRouting": routing,
        "appOrder": app_order,
        "quotaEnums": quota_enums::fixture(),
        "quotaViewSamples": quota_enums::view_samples(),
        "quotaTiers": quota_enums::tiers(),
        "quotaViewScenarios": quota_enums::view_scenarios(),
        "quotaRawCases": quota_enums::raw_cases(),
    });
    let expected = fixture_text(&constants);
    if std::env::var_os("CC_SWITCH_UPDATE_GOLDEN").is_some() {
        std::fs::write(&path, &expected).unwrap();
    }
    let actual = std::fs::read_to_string(&path).unwrap();
    assert_eq!(
        actual, expected,
        "tests/config/backendConstants.json is out of date; after an intended change, regenerate it with CC_SWITCH_UPDATE_GOLDEN=1 and update the frontend copy"
    );
}

/// 额度样本那几节展开到第几层：再往里一份样本写成一行。
const SAMPLE_SECTIONS: &[(&str, usize)] = &[
    ("quotaViewSamples", 2),
    ("quotaTiers", 1),
    ("quotaViewScenarios", 1),
    ("quotaRawCases", 2),
];

/// `backendConstants.json` 的文本：照常逐字段展开，只有额度样本那几节一份样本一行。它们
/// 是机器生成、机器读的，逐字段展开有一万两千多行，改一条规则就是上千行的差异；一行一份
/// 时差异正好是受影响的那几份。
fn fixture_text(constants: &Value) -> String {
    let sections: Vec<String> = constants
        .as_object()
        .expect("the fixture is an object")
        .iter()
        .map(|(name, value)| {
            let text = match SAMPLE_SECTIONS.iter().find(|(section, _)| section == name) {
                Some((_, depth)) => one_per_line(value, *depth, 1),
                None => serde_json::to_string_pretty(value)
                    .unwrap()
                    .replace('\n', "\n  "),
            };
            format!("  {}: {text}", serde_json::to_string(name).unwrap())
        })
        .collect();
    format!("{{\n{}\n}}\n", sections.join(",\n"))
}

/// 往里展开 `depth` 层（一项一行），再往里写成紧凑的一行。
fn one_per_line(value: &Value, depth: usize, indent: usize) -> String {
    let compact = |value: &Value| serde_json::to_string(value).unwrap();
    let pad = "  ".repeat(indent + 1);
    let close = "  ".repeat(indent);
    match value {
        Value::Object(map) if depth > 0 && !map.is_empty() => {
            let items: Vec<String> = map
                .iter()
                .map(|(key, item)| {
                    let key = serde_json::to_string(key).unwrap();
                    format!("{pad}{key}: {}", one_per_line(item, depth - 1, indent + 1))
                })
                .collect();
            format!("{{\n{}\n{close}}}", items.join(",\n"))
        }
        Value::Array(items) if depth > 0 && !items.is_empty() => {
            let items: Vec<String> = items
                .iter()
                .map(|item| format!("{pad}{}", one_per_line(item, depth - 1, indent + 1)))
                .collect();
            format!("[\n{}\n{close}]", items.join(",\n"))
        }
        other => compact(other),
    }
}

#[test]
fn fixture_text_expands_only_the_outer_levels_of_sample_sections() {
    let text = fixture_text(&json!({
        "plain": {"a": [1, 2]},
        "quotaViewScenarios": {"one": {"view": {"lines": [1, 2]}}, "two": {"view": null}},
        "quotaRawCases": {"script": [{"raw": {"x": 1}}, {"raw": {"x": 2}}]},
    }));
    assert_eq!(
        text,
        "{\n  \"plain\": {\n    \"a\": [\n      1,\n      2\n    ]\n  },\n  \"quotaViewScenarios\": {\n    \"one\": {\"view\":{\"lines\":[1,2]}},\n    \"two\": {\"view\":null}\n  },\n  \"quotaRawCases\": {\n    \"script\": [\n      {\"raw\":{\"x\":1}},\n      {\"raw\":{\"x\":2}}\n    ]\n  }\n}\n"
    );
    let parsed: Value = serde_json::from_str(&text).expect("still JSON");
    assert_eq!(parsed["quotaRawCases"]["script"][1]["raw"]["x"], 2);
}

/// 供应商卡片 → 后端算出的身份和额度来源，前端卡片测试用的夹具。
mod quota_sources {
    use crate::app_config::AppType;
    use crate::provider::Provider;
    use crate::provider_identity;
    use crate::services::quota::{self, QuotaRuntime};
    use serde_json::{json, Map, Value};
    use std::str::FromStr;

    /// 一张夹具卡：在哪些应用下解析，以及卡片本身（前端测试里的卡和它在身份、来源解析读
    /// 的那些字段上一致：id、category、settingsConfig、providerType、绑定账号、用量开关与
    /// 模板）。
    fn card(
        apps: &[&'static str],
        id: &str,
        category: Option<&str>,
        settings: Value,
        meta: Value,
    ) -> (Vec<&'static str>, Value) {
        let mut provider = json!({"id": id, "name": id, "settingsConfig": settings, "meta": meta});
        if let Some(category) = category {
            provider["category"] = json!(category);
        }
        (apps.to_vec(), provider)
    }

    fn binding(auth_provider: &str, account_id: &str) -> Value {
        json!({"source": "managed_account", "authProvider": auth_provider, "accountId": account_id})
    }

    fn script(enabled: bool, template: &str) -> Value {
        json!({"enabled": enabled, "language": "javascript", "code": "", "templateType": template})
    }

    /// 授权中心的状态：(夹具里的名字, 状态, 只在 Antigravity 下解析)。
    fn runtimes() -> Vec<(&'static str, QuotaRuntime, bool)> {
        let signed_out = |agy_can_switch| QuotaRuntime {
            codex_default_account: None,
            copilot_default_account: None,
            xai_default_account: None,
            copilot_cli_account: None,
            copilot_cli_login: None,
            agy_current_account: None,
            agy_can_switch,
            default_auto_query_minutes: None,
            qoder_native: None,
        };
        vec![
            ("signedOut", signed_out(true), false),
            (
                "signedIn",
                QuotaRuntime {
                    codex_default_account: Some("cx-default".into()),
                    copilot_default_account: Some("gh-default".into()),
                    xai_default_account: Some("xai-default".into()),
                    copilot_cli_account: Some("gh-cli".into()),
                    copilot_cli_login: Some("octo".into()),
                    agy_current_account: Some("agy-active".into()),
                    agy_can_switch: true,
                    default_auto_query_minutes: None,
                    qoder_native: None,
                },
                false,
            ),
            // 不能切 agy 登录的平台：绑了号的 Antigravity 官方卡也读 agy 当前登录
            ("signedOutNoAgySwitch", signed_out(false), true),
        ]
    }

    fn runtime_json(runtime: &QuotaRuntime) -> Value {
        json!({
            "codexDefaultAccount": runtime.codex_default_account,
            "copilotDefaultAccount": runtime.copilot_default_account,
            "xaiDefaultAccount": runtime.xai_default_account,
            "copilotCliAccount": runtime.copilot_cli_account,
            "copilotCliLogin": runtime.copilot_cli_login,
            "agyCurrentAccount": runtime.agy_current_account,
            "agyCanSwitch": runtime.agy_can_switch,
        })
    }

    /// 夹具卡片表。前端卡片测试用到的每一种卡都要在这里；另有几张覆盖测试里没单独画、
    /// 但规则上要守住的情形（各账号类型、Copilot 反代、授权中心里定不出账号时的回退）。
    fn cards() -> Vec<(Vec<&'static str>, Value)> {
        let relay = || json!({"env": {"ANTHROPIC_BASE_URL": "https://relay.example"}});
        let codebuddy = crate::codebuddy_config::OFFICIAL_AUTH_PROVIDER;
        vec![
            // ── tests/components/ProviderCard.*.test.tsx 里的卡 ──
            card(
                &["claude"],
                "cached-usage-provider",
                Some("custom"),
                json!({"env": {"ANTHROPIC_BASE_URL": "https://example.com"}}),
                json!({"usage_script": {"enabled": false, "language": "javascript", "code": "", "templateType": "custom"}}),
            ),
            card(
                &["claude"],
                "cached-usage-provider",
                Some("custom"),
                json!({"env": {"ANTHROPIC_BASE_URL": "https://example.com"}}),
                json!({"usage_script": {"enabled": true, "language": "javascript", "code": "", "templateType": "custom"}}),
            ),
            card(
                &["claude"],
                "cached-usage-provider",
                Some("custom"),
                json!({"env": {"ANTHROPIC_BASE_URL": "https://example.com"}}),
                json!({"usage_script": {"enabled": true, "language": "javascript", "code": "", "templateType": "github_copilot"}}),
            ),
            card(
                &["claude"],
                "cached-usage-provider",
                Some("custom"),
                json!({"env": {"ANTHROPIC_BASE_URL": "https://example.com"}}),
                json!({"usage_script": {"enabled": true, "language": "javascript", "code": "", "templateType": "official_subscription"}}),
            ),
            card(
                &["claude"],
                "cached-usage-provider",
                Some("custom"),
                json!({"env": {"ANTHROPIC_BASE_URL": "https://example.com"}}),
                json!({"usage_script": {"enabled": true, "language": "javascript", "code": "", "templateType": "token_plan"}}),
            ),
            card(
                &["agy"],
                "agy-official",
                Some("official"),
                json!({"config": {}}),
                json!({}),
            ),
            card(
                &["claude"],
                "cached-usage-provider",
                Some("official"),
                json!({"env": {"ANTHROPIC_BASE_URL": "https://example.com"}}),
                json!({"usage_script": {"enabled": true, "language": "javascript", "code": "", "templateType": "custom"}}),
            ),
            card(
                &["claude"],
                "cached-usage-provider",
                Some("official"),
                json!({"env": {"ANTHROPIC_BASE_URL": "https://example.com"}}),
                json!({"usage_script": {"enabled": true, "language": "javascript", "code": "", "templateType": "official_subscription"}}),
            ),
            card(
                &["claude"],
                "claude-official",
                Some("official"),
                json!({"env": {}}),
                json!({"usage_script": {"enabled": true, "language": "javascript", "code": "", "templateType": "official_subscription"}}),
            ),
            card(
                &["codex"],
                "codex-official",
                Some("official"),
                json!({"auth": {}, "config": ""}),
                json!({}),
            ),
            card(
                &["grokbuild"],
                "grokbuild-official",
                Some("official"),
                json!({"config": ""}),
                json!({"usage_script": {"enabled": false, "language": "javascript", "code": "", "templateType": "official_subscription"}}),
            ),
            card(
                &["grokbuild"],
                "grokbuild-official",
                Some("official"),
                json!({"config": ""}),
                json!({"usage_script": {"enabled": true, "language": "javascript", "code": "", "templateType": "official_subscription"}}),
            ),
            card(
                &["codex"],
                "legacy-api-key",
                Some("official"),
                json!({"auth": {"OPENAI_API_KEY": "sk-stored"}, "config": ""}),
                json!({}),
            ),
            card(
                &["codex"],
                "legacy-unbound",
                Some("official"),
                json!({"auth": {}, "config": ""}),
                json!({"providerType": "codex_oauth"}),
            ),
            card(
                &["agy"],
                "official",
                Some("official"),
                json!({"config": {}}),
                json!({"usage_script": {"enabled": false, "language": "javascript", "code": "", "templateType": "official_subscription"}}),
            ),
            card(
                &["agy"],
                "official",
                Some("official"),
                json!({"config": {}}),
                json!({"usage_script": {"enabled": true, "language": "javascript", "code": "", "templateType": "official_subscription"}}),
            ),
            card(
                &["claude"],
                "managed-official",
                Some("third_party"),
                json!({"env": {"ANTHROPIC_BASE_URL": "https://chatgpt.com/backend-api/codex"}}),
                json!({"providerType": "codex_oauth"}),
            ),
            card(
                &["codex"],
                "deepseek",
                None,
                json!({"auth": {"OPENAI_API_KEY": "sk-test"}, "config": "base_url = \"https://api.deepseek.com\""}),
                json!({}),
            ),
            card(
                &["agy"],
                "relay",
                None,
                json!({"config": {"model": {"name": "Gemini 3.1 Pro (High)"}}, "env": {"GEMINI_API_KEY": "k", "GOOGLE_GEMINI_BASE_URL": "https://relay.example.com"}, "gateway": {"defaultModel": "gemini-3.8-flash", "models": ["gemini-3.6-pro", "gemini-3.8-flash"]}}),
                json!({}),
            ),
            card(
                &["agy", "gemini"],
                "relay",
                None,
                json!({"config": {"model": {"name": "Gemini 3.1 Pro (High)"}}, "env": {"GEMINI_API_KEY": "k", "GOOGLE_GEMINI_BASE_URL": "https://relay.example.com"}}),
                json!({}),
            ),
            card(
                &["agy"],
                "relay",
                None,
                json!({"env": {"GEMINI_MODEL": "Gemini 3.8 Flash (Low)"}}),
                json!({}),
            ),
            card(
                &["codex"],
                "codex-official",
                Some("official"),
                json!({"auth": {}, "config": ""}),
                json!({"providerType": "codex_oauth", "authBinding": {"accountId": "account-long", "authProvider": "codex_oauth", "source": "managed_account"}}),
            ),
            card(
                &["codex"],
                "managed-official",
                Some("official"),
                json!({"auth": {}, "config": ""}),
                json!({"providerType": "codex_oauth", "authBinding": {"accountId": "account-long", "authProvider": "codex_oauth", "source": "managed_account"}}),
            ),
            card(
                &["codex"],
                "managed-official",
                Some("official"),
                json!({"auth": {}, "config": ""}),
                json!({"providerType": "codex_oauth", "authBinding": {"accountId": "account-long", "authProvider": "codex_oauth", "source": "managed_account"}, "usage_script": {"enabled": false, "language": "javascript", "code": "", "templateType": "official_subscription", "autoQueryInterval": 12}}),
            ),
            card(
                &["codex"],
                "managed-official",
                Some("official"),
                json!({"auth": {}, "config": ""}),
                json!({"providerType": "codex_oauth", "authBinding": {"accountId": "account-long", "authProvider": "codex_oauth", "source": "managed_account"}, "usage_script": {"enabled": true, "language": "javascript", "code": "", "templateType": "official_subscription", "autoQueryInterval": 12}}),
            ),
            card(
                &["codex"],
                "managed-official",
                Some("official"),
                json!({"auth": {}, "config": ""}),
                json!({"providerType": "codex_oauth", "authBinding": {"accountId": "account-long", "authProvider": "codex_oauth", "source": "managed_account"}, "usage_script": {"enabled": false, "language": "javascript", "code": ""}}),
            ),
            card(
                &["codex"],
                "managed-official",
                Some("official"),
                json!({"auth": {}, "config": ""}),
                json!({"authBinding": {"accountId": "account-long", "authProvider": "codex_oauth", "source": "managed_account"}}),
            ),
            card(
                &["claude", "claude-desktop"],
                "managed-official",
                Some("third_party"),
                json!({"env": {"ANTHROPIC_BASE_URL": "https://chatgpt.com/backend-api/codex"}}),
                json!({"providerType": "codex_oauth", "authBinding": {"accountId": "account-long", "authProvider": "codex_oauth", "source": "managed_account"}}),
            ),
            card(
                &["agy"],
                "agy-official",
                Some("official"),
                json!({"config": {}}),
                json!({"authBinding": {"accountId": "agy-other", "authProvider": "agy_oauth", "source": "managed_account"}}),
            ),
            card(
                &["codex"],
                "managed-official",
                Some("official"),
                json!({"auth": {}, "config": ""}),
                json!({"providerType": "codex_oauth", "authBinding": {"accountId": "deleted-account", "authProvider": "codex_oauth", "source": "managed_account"}}),
            ),
            card(
                &["claude"],
                "managed-official",
                Some("third_party"),
                json!({"env": {"ANTHROPIC_BASE_URL": "https://chatgpt.com/backend-api/codex"}}),
                json!({"providerType": "codex_oauth", "authBinding": {"accountId": "deleted-account", "authProvider": "codex_oauth", "source": "managed_account"}}),
            ),
            card(
                &["agy"],
                "official",
                Some("official"),
                json!({"config": {}}),
                json!({"authBinding": {"accountId": "sub-b", "authProvider": "agy_oauth", "source": "managed_account"}, "usage_script": {"enabled": true, "language": "javascript", "code": "", "templateType": "official_subscription"}}),
            ),
            card(
                &["claude"],
                "claude-work",
                Some("official"),
                json!({"env": {}}),
                json!({"authBinding": {"accountId": "work:org", "authProvider": "claude_official", "source": "managed_account"}}),
            ),
            card(
                &["claude"],
                "claude-work",
                Some("official"),
                json!({"env": {}}),
                json!({"authBinding": {"accountId": "work:org", "authProvider": "claude_official", "source": "managed_account"}, "usage_script": {"enabled": false, "language": "javascript", "code": "", "templateType": "official_subscription"}}),
            ),
            card(
                &["grokbuild"],
                "grokbuild-official",
                Some("official"),
                json!({"config": ""}),
                json!({"authBinding": {"accountId": "xai-1", "authProvider": "xai_oauth", "source": "managed_account"}}),
            ),
            card(
                &["grokbuild"],
                "grokbuild-official",
                Some("official"),
                json!({"config": ""}),
                json!({"authBinding": {"accountId": "xai-1", "authProvider": "xai_oauth", "source": "managed_account"}, "usage_script": {"enabled": true, "language": "javascript", "code": "", "templateType": "official_subscription", "autoQueryInterval": 15}}),
            ),
            card(
                &["grokbuild"],
                "grokbuild-official",
                Some("official"),
                json!({"config": ""}),
                json!({"authBinding": {"accountId": "xai-1", "authProvider": "xai_oauth", "source": "managed_account"}, "usage_script": {"enabled": false, "language": "javascript", "code": "", "templateType": "official_subscription"}}),
            ),
            card(
                &["grokbuild"],
                "grokbuild-official",
                Some("official"),
                json!({"config": ""}),
                json!({"authBinding": {"accountId": "xai-1", "authProvider": "xai_oauth", "source": "managed_account"}, "usage_script": {"enabled": false, "language": "javascript", "code": ""}}),
            ),
            card(
                &["claude"],
                "claude-official",
                Some("official"),
                json!({"env": {}}),
                json!({"usage_script": script(false, "official_subscription")}),
            ),
            // ── Copilot 反代卡：恒查，绑了号按绑定的号，没绑跟默认账号 ──
            card(
                &["claude", "codex"],
                "copilot-proxy",
                None,
                json!({}),
                json!({"providerType": "github_copilot"}),
            ),
            card(
                &["claude"],
                "copilot-proxy-bound",
                None,
                json!({}),
                json!({"providerType": "github_copilot", "authBinding": binding("github_copilot", "gh-1")}),
            ),
            // ── 不是反代卡、用量查询却查 Copilot 额度的卡：照普通卡有用量开关，开着时按
            //    GitHub 账号查（卡上绑的，没绑跟默认账号），定不出账号时没有键 ──
            card(
                &["claude"],
                "copilot-legacy-url",
                Some("third_party"),
                json!({"env": {"ANTHROPIC_BASE_URL": "https://api.githubcopilot.com"}}),
                json!({"usage_script": script(true, "custom")}),
            ),
            card(
                &["copilot"],
                "copilot-byok-stale-template",
                None,
                json!({"provider": {"type": "openai", "baseUrl": "https://relay.example"}}),
                json!({"authBinding": binding("github_copilot", "gh-1"), "usage_script": script(true, "github_copilot")}),
            ),
            // ── Copilot CLI 官方卡：绑了号默认显示，没绑的打开后跟 CLI 当前登录 ──
            card(
                &["copilot"],
                "copilot-cli-bound",
                Some("official"),
                json!({"env": {"COPILOT_MODEL": "gpt-5"}}),
                json!({"authBinding": binding("github_copilot", "gh-1")}),
            ),
            card(
                &["copilot"],
                "copilot-cli-unbound",
                Some("official"),
                json!({"env": {"COPILOT_MODEL": "gpt-5"}}),
                json!({"usage_script": script(true, "custom")}),
            ),
            // ── xAI OAuth / Codex OAuth 卡：授权中心里没有账号时回退到按供应商存 ──
            card(
                &["claude", "codex"],
                "xai-oauth",
                Some("third_party"),
                relay(),
                json!({"providerType": "xai_oauth", "usage_script": script(true, "official_subscription")}),
            ),
            card(
                &["claude"],
                "xai-oauth-no-usage",
                Some("third_party"),
                relay(),
                json!({"providerType": "xai_oauth"}),
            ),
            card(
                &["claude"],
                "codex-oauth-with-template",
                Some("third_party"),
                relay(),
                json!({"providerType": "codex_oauth", "usage_script": script(true, "official_subscription")}),
            ),
            // ── WorkBuddy / CodeBuddy 官方登录卡 ──
            card(
                &["workbuddy"],
                "workbuddy-official",
                Some("official"),
                json!({}),
                json!({"authBinding": binding("workbuddy_account", "wb-1")}),
            ),
            card(
                &["codebuddy"],
                "codebuddy-official",
                Some("official"),
                json!({}),
                json!({"authBinding": binding(codebuddy, "cb-1")}),
            ),
            // ── tests/components/ProviderCard.xaiAccount.test.tsx 里的 xAI OAuth 卡 ──
            card(
                &["claude"],
                "xai-grok",
                Some("third_party"),
                json!({"env": {}}),
                json!({"providerType": "xai_oauth"}),
            ),
            card(
                &["claude"],
                "xai-grok",
                Some("third_party"),
                json!({"env": {}}),
                json!({"providerType": "xai_oauth", "authBinding": binding("xai_oauth", "xai-1")}),
            ),
            card(
                &["claude"],
                "xai-grok",
                Some("third_party"),
                json!({"env": {}}),
                json!({"providerType": "xai_oauth", "authBinding": binding("xai_oauth", "deleted-account")}),
            ),
            // 旧数据里用量模板是 github_copilot 的 xAI OAuth 卡：先认成 Copilot 卡
            card(
                &["claude"],
                "xai-grok",
                Some("third_party"),
                json!({"env": {}}),
                json!({"providerType": "xai_oauth", "authBinding": binding("xai_oauth", "xai-1"), "usage_script": script(true, "github_copilot")}),
            ),
            // 同一个测试里不是 xAI OAuth 的普通卡（Copilot 卡的测试在 Claude Desktop 下也用它）
            card(
                &["claude", "claude-desktop"],
                "plain",
                Some("custom"),
                json!({}),
                Value::Null,
            ),
            // ── tests/components/ProviderCard.copilotAccount.test.tsx 里的 Copilot 反代卡 ──
            card(
                &["claude-desktop"],
                "copilot-x",
                Some("custom"),
                json!({}),
                json!({"providerType": "github_copilot"}),
            ),
            card(
                &["claude-desktop"],
                "copilot-x",
                Some("custom"),
                json!({}),
                json!({"providerType": "github_copilot", "authBinding": binding("github_copilot", "acc-1")}),
            ),
            card(
                &["claude-desktop"],
                "copilot-x",
                Some("custom"),
                json!({}),
                json!({"providerType": "github_copilot", "authBinding": binding("github_copilot", "deleted-account")}),
            ),
            // ── tests/components/ProviderCard.codebuddyOfficial.test.tsx 里的卡 ──
            card(
                &["codebuddy"],
                "codebuddy-official-1",
                Some("official"),
                json!({}),
                json!({"authBinding": binding(codebuddy, "1@www.codebuddy.cn")}),
            ),
            card(
                &["codebuddy"],
                "codebuddy-official-1",
                Some("official"),
                json!({}),
                json!({"authBinding": binding(codebuddy, "9@www.codebuddy.ai")}),
            ),
            card(
                &["codebuddy"],
                "glm-4.6",
                Some("custom"),
                json!({"id": "glm-4.6", "url": "https://example.com"}),
                Value::Null,
            ),
            // ── tests/components/UsageScriptModal.test.tsx 里的卡 ──
            card(
                &["claude"],
                "sub2api-site",
                None,
                json!({"env": {"ANTHROPIC_BASE_URL": "https://api.example.com", "ANTHROPIC_AUTH_TOKEN": "sk-test"}}),
                json!({"usage_script": {"enabled": true, "language": "javascript", "code": ""}}),
            ),
            card(
                &["claude"],
                "claude-bound",
                Some("official"),
                json!({"env": {}}),
                json!({"authBinding": binding("claude_official", "acct-1")}),
            ),
            card(
                &["grokbuild"],
                "grok-bound",
                Some("official"),
                json!({}),
                json!({"authBinding": binding("xai_oauth", "xai-acct-1")}),
            ),
            card(
                &["claude"],
                "relay-official-template",
                Some("third_party"),
                relay(),
                json!({"usage_script": script(true, "official_subscription")}),
            ),
            card(
                &["claude"],
                "relay-official-template",
                Some("third_party"),
                relay(),
                json!({"usage_script": script(false, "official_subscription")}),
            ),
            // ── 类型或绑定已经是别的、用量模板还留着 Copilot 的旧卡：副标题写实际用的账号，
            //    额度仍是 Copilot 的（xAI OAuth 那张见上面 xai-grok）──
            card(
                &["claude"],
                "stale-copilot-codex-oauth",
                Some("third_party"),
                relay(),
                json!({"providerType": "codex_oauth", "authBinding": binding("codex_oauth", "cx-1"), "usage_script": script(true, "github_copilot")}),
            ),
            card(
                &["codex"],
                "stale-copilot-codex-official",
                Some("official"),
                json!({"auth": {}, "config": ""}),
                json!({"authBinding": binding("codex_oauth", "cx-1"), "usage_script": script(true, "github_copilot")}),
            ),
            card(
                &["claude"],
                "stale-copilot-claude-bound",
                Some("official"),
                json!({"env": {}}),
                json!({"authBinding": binding("claude_official", "acct-1"), "usage_script": script(true, "github_copilot")}),
            ),
            card(
                &["grokbuild"],
                "stale-copilot-grok-bound",
                Some("official"),
                json!({"config": ""}),
                json!({"authBinding": binding("xai_oauth", "xai-1"), "usage_script": script(true, "github_copilot")}),
            ),
            card(
                &["workbuddy"],
                "stale-copilot-workbuddy",
                Some("official"),
                json!({}),
                json!({"authBinding": binding("workbuddy_account", "wb-1"), "usage_script": script(true, "github_copilot")}),
            ),
            card(
                &["codebuddy"],
                "stale-copilot-codebuddy",
                Some("official"),
                json!({}),
                json!({"authBinding": binding(codebuddy, "cb-1"), "usage_script": script(true, "github_copilot")}),
            ),
            // ── tests/components/UsagePolling.test.tsx 里的脚本额度卡 ──
            card(
                &["claude", "opencode"],
                "usage-provider",
                Some("custom"),
                json!({"env": {"ANTHROPIC_BASE_URL": "https://example.com"}}),
                json!({"usage_script": {"enabled": true, "language": "javascript", "code": "", "autoQueryInterval": 1}}),
            ),
            card(
                &["claude"],
                "usage-provider",
                Some("custom"),
                json!({"env": {"ANTHROPIC_BASE_URL": "https://example.com"}}),
                json!({"usage_script": {"enabled": true, "language": "javascript", "code": "", "autoQueryInterval": 0}}),
            ),
            card(
                &["claude"],
                "usage-provider",
                Some("custom"),
                json!({"env": {"ANTHROPIC_BASE_URL": "https://example.com"}}),
                json!({"usage_script": {"enabled": true, "language": "javascript", "code": ""}}),
            ),
            card(
                &["claude"],
                "usage-provider",
                Some("custom"),
                json!({"env": {"ANTHROPIC_BASE_URL": "https://example.com"}}),
                json!({"usage_script": {"enabled": false, "language": "javascript", "code": "", "autoQueryInterval": 1}}),
            ),
            // ── Kimi：官方账号卡（账号就是供应商 id）与第三方卡 ──
            card(
                &["kimi"],
                crate::kimi_config::OFFICIAL_PROVIDER_ID,
                Some("official"),
                json!({"provider": {"type": "kimi", "oauth": {"storage": "file", "key": "oauth/kimi-code"}}}),
                json!({}),
            ),
            card(
                &["kimi"],
                "kimi-relay",
                None,
                json!({"provider": {"type": "openai", "base_url": "https://relay.example", "api_key": "sk"}}),
                json!({"usage_script": script(true, "balance")}),
            ),
            // ── 「是不是官方卡」两边容易判岔的卡：没写 category，按配置认 ──
            card(
                &["claude"],
                "claude-no-category",
                None,
                json!({"env": {}}),
                json!({}),
            ),
            card(
                &["claude"],
                "claude-blank-base-url",
                None,
                json!({"env": {"ANTHROPIC_BASE_URL": "  "}}),
                json!({}),
            ),
            card(
                &["codex"],
                "codex-no-category",
                None,
                json!({"auth": {"OPENAI_API_KEY": ""}, "config": ""}),
                json!({}),
            ),
            card(
                &["codex"],
                "codex-bearer-token",
                None,
                json!({"auth": {}, "config": "model_provider = \"x\"\n[model_providers.x]\nbase_url = \"https://x.example/v1\"\nexperimental_bearer_token = \"tok\"\n"}),
                json!({}),
            ),
            card(
                &["gemini", "agy"],
                "google-login",
                None,
                json!({"env": {}}),
                json!({}),
            ),
            card(
                &["gemini", "agy"],
                "google-api-key",
                None,
                json!({"env": {"GEMINI_API_KEY": "k"}}),
                json!({}),
            ),
            card(
                &["copilot"],
                "copilot-no-category",
                None,
                json!({"env": {"COPILOT_MODEL": "gpt-5"}}),
                json!({}),
            ),
            card(
                &["copilot"],
                "copilot-byok",
                None,
                json!({"provider": {"type": "openai", "baseUrl": "https://relay.example"}}),
                json!({}),
            ),
            card(
                &["copilot"],
                "copilot-legacy-byok",
                None,
                json!({"env": {"COPILOT_PROVIDER_BASE_URL": "https://relay.example"}}),
                json!({}),
            ),
            card(
                &["grokbuild", "opencode", "claude-desktop"],
                "no-category-elsewhere",
                None,
                json!({}),
                json!({}),
            ),
            // ── 第三方余额：按供应商存，多套餐可展开 ──
            card(
                &["claude"],
                "relay-balance",
                Some("third_party"),
                relay(),
                json!({"usage_script": {"enabled": true, "language": "javascript", "code": "", "templateType": "balance", "autoQueryInterval": 30}}),
            ),
            // ── Qoder CLI（累加式）：官方账号卡不查额度、点了跳应用页；自带模型卡照普通
            //    第三方卡，开了用量查询按供应商存 ──
            card(
                &["qoder"],
                "qoder-official-acct",
                Some("official"),
                json!({}),
                json!({}),
            ),
            card(
                &["qoder"],
                "qoder-relay",
                Some("custom"),
                json!({"baseUrl": "https://relay.example/v1", "apiKey": "k"}),
                json!({"usage_script": {"enabled": true, "language": "javascript", "code": "", "templateType": "balance"}}),
            ),
        ]
    }

    /// 前端卡片测试从 `tests/config/quotaSources.json` 取每张卡的身份和额度来源（和
    /// `get_provider_cards` 下发的是同一份计算）；确认改动后用
    /// `CC_SWITCH_UPDATE_GOLDEN=1 cargo test quota_sources_match_shared_fixture` 重新生成。
    #[test]
    fn quota_sources_match_shared_fixture() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../tests/config/quotaSources.json");
        let runtimes = runtimes();
        let cards: Vec<Value> = cards()
            .into_iter()
            .map(|(apps, card)| {
                let provider: Provider =
                    serde_json::from_value(card.clone()).expect("fixture card is a provider");
                let resolved: Map<String, Value> = apps
                    .into_iter()
                    .map(|app| {
                        let app_type = AppType::from_str(app).expect("fixture app");
                        let by_runtime: Map<String, Value> = runtimes
                            .iter()
                            .filter(|(_, _, agy_only)| !agy_only || app_type == AppType::Agy)
                            .map(|(name, runtime, _)| {
                                let identity =
                                    provider_identity::identify(&app_type, &provider, runtime);
                                let source = quota::resolve_identified(
                                    &app_type, &provider, &identity, runtime,
                                );
                                let test_source =
                                    quota::resolve_as_enabled(&app_type, &provider, runtime);
                                let resolved = json!({
                                    "identity": identity,
                                    "quotaSource": source,
                                    "quotaTestSource": test_source,
                                });
                                (name.to_string(), resolved)
                            })
                            .collect();
                        (app.to_string(), Value::Object(by_runtime))
                    })
                    .collect();
                json!({"provider": card, "resolved": resolved})
            })
            .collect();
        let runtimes: Map<String, Value> = runtimes
            .iter()
            .map(|(name, runtime, _)| (name.to_string(), runtime_json(runtime)))
            .collect();
        // 一张卡一行：这份夹具是机器生成、机器读的，逐字段展开有八千多行，改一条规则就是
        // 上百行的差异；一行一张卡时差异正好是受影响的那几张卡
        let card_lines: Vec<String> = cards
            .iter()
            .map(|card| format!("    {}", serde_json::to_string(card).unwrap()))
            .collect();
        let expected = format!(
            "{{\n  \"runtimes\": {},\n  \"cards\": [\n{}\n  ]\n}}\n",
            serde_json::to_string(&Value::Object(runtimes)).unwrap(),
            card_lines.join(",\n")
        );
        if std::env::var_os("CC_SWITCH_UPDATE_GOLDEN").is_some() {
            std::fs::write(&path, &expected).unwrap();
        }
        let actual = std::fs::read_to_string(&path).unwrap();
        assert_eq!(
            actual, expected,
            "tests/config/quotaSources.json is out of date; after an intended change, regenerate it with CC_SWITCH_UPDATE_GOLDEN=1"
        );
    }
}
