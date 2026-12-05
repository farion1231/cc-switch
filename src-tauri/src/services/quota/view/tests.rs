use super::*;
use crate::app_config::AppType;
use crate::provider::Provider;
use crate::services::codebuddy_account::CodebuddyQuota;
use crate::services::quota::{resolve, QuotaRuntime};
use crate::services::quota::{QuotaAccountService, QuotaFetchError, KEEP_LAST_GOOD_MS};
use crate::services::subscription::{
    CredentialStatus, ExtraUsage, QuotaTier, ResetCredits, TIER_FIVE_HOUR, TIER_MONTHLY,
    TIER_SEVEN_DAY, TIER_SEVEN_DAY_FABLE, TIER_SEVEN_DAY_OPUS, TIER_SEVEN_DAY_SONNET,
    TIER_THIRTY_DAY,
};
use crate::services::workbuddy_account::{QuotaUnavailable, WorkBuddyQuota};
use serde_json::json;

fn tier(name: &str, utilization: f64) -> QuotaTier {
    QuotaTier {
        name: name.to_string(),
        utilization,
        resets_at: None,
        used_value_usd: None,
        max_value_usd: None,
    }
}

fn subscription(tiers: Vec<QuotaTier>) -> SubscriptionQuota {
    let mut quota = SubscriptionQuota::not_found("claude");
    quota.credential_status = CredentialStatus::Valid;
    quota.success = true;
    quota.tiers = tiers;
    quota.queried_at = Some(1_000);
    quota
}

fn usage(plan_name: Option<&str>) -> UsageData {
    UsageData {
        plan_name: plan_name.map(str::to_string),
        extra: None,
        is_valid: Some(true),
        invalid_message: None,
        total: None,
        used: None,
        remaining: None,
        unit: None,
    }
}

fn script(data: Vec<UsageData>) -> UsageResult {
    UsageResult {
        failure_kind: None,
        success: true,
        data: Some(data),
        error: None,
    }
}

fn key() -> QuotaSourceKey {
    QuotaSourceKey::provider(AppType::Claude, "card")
}

/// 放进仓库再按键读出来：失败类别、时间戳都是仓库条目上记的那份。
fn shown(raw: impl Into<QuotaRaw>) -> QuotaPresentation {
    let store = QuotaStore::new();
    store.seed(key(), raw);
    view_for_key(&store, &key()).expect("seeded entry")
}

/// 每行的 (这一行是什么, 取整后的剩余, 是不是组里用得最多的)。
fn summary(view: &QuotaPresentation) -> Vec<(String, f64, bool)> {
    view.lines
        .iter()
        .map(|line| {
            let subject = match &line.subject {
                QuotaLineSubject::Tier { tier, .. } => tier.clone(),
                other => serde_json::to_value(other).unwrap()["kind"]
                    .as_str()
                    .unwrap()
                    .to_string(),
            };
            (subject, line.left_rank(), line.group_worst)
        })
        .collect()
}

#[test]
fn tiers_are_ordered_by_group_and_the_most_used_of_each_group_is_marked() {
    let view = shown(subscription(vec![
        tier(TIER_SEVEN_DAY_FABLE, 30.0),
        tier(TIER_SEVEN_DAY_OPUS, 20.0),
        tier(TIER_SEVEN_DAY_SONNET, 95.0),
        tier(TIER_FIVE_HOUR, 12.4),
        tier("one_hour", 80.0),
    ]));
    assert_eq!(view.status, QuotaViewStatus::Lines);
    assert_eq!(view.shape, QuotaShape::Subscription);
    assert_eq!(
        summary(&view),
        [
            (TIER_FIVE_HOUR.to_string(), 88.0, true),
            (TIER_SEVEN_DAY_OPUS.to_string(), 80.0, false),
            (TIER_SEVEN_DAY_SONNET.to_string(), 5.0, true),
            (TIER_SEVEN_DAY_FABLE.to_string(), 70.0, true),
        ],
        "不认识的档名不画；每周的几个别名是一组，Fable 单列"
    );
    let sonnet = &view.lines[2];
    assert_eq!(
        sonnet.subject,
        QuotaLineSubject::Tier {
            group: TierGroup::Weekly,
            tier: TIER_SEVEN_DAY_SONNET.to_string(),
            card_group: None,
            window: 2,
        }
    );
    assert!(sonnet.almost_out && !sonnet.used_up);
    assert!(!view.stale && view.failure.is_none());
    assert_eq!(view.queried_at, Some(1_000));
}

/// 同组里并列最高时取后一个（月窗口和 30 天窗口并列时写的是后一个的档名和重置时间）。
#[test]
fn ties_within_a_group_go_to_the_later_tier() {
    let view = shown(subscription(vec![
        tier(TIER_MONTHLY, 40.0),
        tier(TIER_THIRTY_DAY, 40.0),
    ]));
    assert_eq!(
        summary(&view),
        [
            (TIER_MONTHLY.to_string(), 60.0, false),
            (TIER_THIRTY_DAY.to_string(), 60.0, true),
        ]
    );
}

#[test]
fn left_is_rounded_and_never_negative_and_used_up_is_not_almost_out() {
    assert_eq!(left_percent(15.4), 85.0);
    assert_eq!(left_percent(99.6), 0.0);
    assert_eq!(left_percent(130.0), 0.0);
    let view = shown(subscription(vec![
        tier(TIER_FIVE_HOUR, 100.0),
        tier(TIER_SEVEN_DAY, 85.0),
    ]));
    let flags: Vec<(bool, bool)> = view
        .lines
        .iter()
        .map(|line| (line.almost_out, line.used_up))
        .collect();
    assert_eq!(flags, [(false, true), (true, false)]);
    assert_eq!(worst_left([]), f64::INFINITY);
    assert!(is_almost_out(19.0) && !is_almost_out(20.0) && !is_almost_out(0.0));
}

/// 订阅额度的附带项：套餐名、重置次数、Credits 余额、额外用量。一档都没有时整块不显示。
#[test]
fn subscription_extras_follow_the_tiers() {
    let mut quota = subscription(vec![tier(TIER_FIVE_HOUR, 10.0)]);
    quota.plan_name = Some(" Pro 200 ".to_string());
    quota.credits_balance = Some(12.5);
    quota.reset_credits = Some(ResetCredits {
        expires_at: vec![Some("2027-01-01T00:00:00Z".to_string()), None],
    });
    quota.extra_usage = Some(ExtraUsage {
        is_enabled: true,
        monthly_limit: Some(50.0),
        used_credits: Some(3.2),
        utilization: None,
        currency: Some("USD".to_string()),
    });
    let view = shown(quota.clone());
    assert_eq!(view.plan_name.as_deref(), Some("Pro 200"));
    assert_eq!(view.reset_credits, Some(2));
    assert_eq!(
        view.lines[1],
        QuotaViewLine {
            subject: QuotaLineSubject::CreditsBalance,
            value: QuotaLineValue::Balance {
                remaining: 12.5,
                unit: None
            },
            resets_at: None,
            almost_out: false,
            used_up: false,
            group_worst: true,
            position: 1,
            card_shown: true,
            compact_only: false,
            approx_usd: Some(0.5),
        }
    );
    assert_eq!(
        view.reset_credit_expiries,
        Some(vec![Some("2027-01-01T00:00:00Z".to_string()), None]),
        "重置次数的各个到期时间原样给出（界面按到期日分组）"
    );
    assert_eq!(
        view.lines[2].value,
        QuotaLineValue::Used {
            used: 3.2,
            limit: Some(50.0),
            unit: Some("USD".to_string())
        }
    );

    quota.tiers = vec![tier("one_hour", 10.0)];
    let empty = shown(quota);
    assert_eq!(empty.status, QuotaViewStatus::Hidden);
    assert!(empty.lines.is_empty());
    assert_eq!(empty.reset_credits, None);
    assert_eq!(empty.reset_credit_expiries, None);
    assert!(empty.empty && empty.failure.is_none(), "查成功但没有可画的");
}

/// 脚本结果：扁平化的档位恢复成档位行（带 `extra` 里的重置时间），其余一条一行——余额、
/// 只有已用、套餐过期。脚本结果里没有 Copilot 的行：Copilot 的额度只按账号存原始用量，单位
/// 写着 `requests` 的一条就是脚本自己的余额。
#[test]
fn script_results_become_tier_and_plan_lines() {
    let resets = "2027-01-01T00:00:00+00:00";
    let flattened = UsageData {
        total: Some(100.0),
        used: Some(25.0),
        remaining: Some(75.0),
        extra: Some(json!({ "resetsAt": resets }).to_string()),
        ..usage(Some(TIER_FIVE_HOUR))
    };
    let balance = UsageData {
        remaining: Some(82.1),
        unit: Some(" CNY ".to_string()),
        ..usage(Some("Main"))
    };
    let overdrawn = UsageData {
        remaining: Some(-3.0),
        ..usage(None)
    };
    let used_only = UsageData {
        used: Some(3.2),
        total: Some(-1.0),
        unit: Some("USD".to_string()),
        ..usage(None)
    };
    let expired = UsageData {
        is_valid: Some(false),
        remaining: Some(5.0),
        ..usage(Some("Old"))
    };
    let requests = UsageData {
        total: Some(300.0),
        remaining: Some(30.0),
        unit: Some("requests".to_string()),
        ..usage(Some("copilot_pro"))
    };
    let view = shown(script(vec![
        balance, flattened, overdrawn, used_only, expired, requests,
    ]));
    assert_eq!(view.shape, QuotaShape::Script);
    let plan = |name: Option<&str>| QuotaLineSubject::Plan {
        plan_name: name.map(str::to_string),
    };
    assert_eq!(view.lines.len(), 6);
    // 档位在前
    assert_eq!(view.lines[0].resets_at.as_deref(), Some(resets));
    assert_eq!(view.lines[0].left_rank(), 75.0);
    assert_eq!(view.lines[1].subject, plan(Some("Main")));
    assert_eq!(
        view.lines[1].value,
        QuotaLineValue::Balance {
            remaining: 82.1,
            unit: Some("CNY".to_string())
        }
    );
    // 余额没有比例：没用完不算快用完，用完（含欠费）才算用完
    assert!(!view.lines[1].almost_out && !view.lines[1].used_up);
    assert_eq!(view.lines[1].left_rank(), f64::INFINITY);
    assert!(view.lines[2].used_up);
    assert_eq!(view.lines[2].left_rank(), 0.0);
    assert_eq!(
        view.lines[3].value,
        QuotaLineValue::Used {
            used: 3.2,
            limit: None,
            unit: Some("USD".to_string())
        }
    );
    assert_eq!(view.lines[4].subject, plan(Some("Old")));
    assert_eq!(view.lines[4].value, QuotaLineValue::Expired);
    assert!(!view.lines[4].used_up && view.lines[4].left_rank() < 0.0);
    assert_eq!(view.lines[5].subject, plan(Some("copilot_pro")));
    assert_eq!(
        view.lines[5].value,
        QuotaLineValue::Balance {
            remaining: 30.0,
            unit: Some("requests".to_string())
        }
    );
    assert_eq!(
        view.queried_at, view.last_success_at,
        "脚本结果不记查询时间"
    );
}

/// Copilot 账号的原始用量：三项各一行，共用重置日期；不限量的不出行，计划不含的写「不含」。
#[test]
fn copilot_usage_lists_the_three_items() {
    let detail = |entitlement: i64, remaining: i64, unlimited: bool, has_quota: Option<bool>| {
        json!({
            "entitlement": entitlement, "remaining": remaining, "percent_remaining": 0.0,
            "unlimited": unlimited, "has_quota": has_quota,
        })
    };
    let quota = |sku: &str, plan: &str, premium, completions, chat| {
        CopilotQuota::fetched(
            serde_json::from_value(json!({
                "copilot_plan": plan,
                "access_type_sku": sku,
                "quota_reset_date": "2026-12-01",
                "quota_snapshots": {
                    "premium_interactions": premium, "completions": completions, "chat": chat,
                },
            }))
            .expect("usage fixture"),
        )
    };
    let unlimited = || detail(0, 0, true, None);

    let pro = shown(quota(
        "monthly_subscriber_quota",
        "individual",
        detail(300, 30, false, Some(true)),
        unlimited(),
        unlimited(),
    ));
    assert_eq!(pro.plan_name.as_deref(), Some("Pro"));
    assert_eq!(pro.lines.len(), 1);
    assert_eq!(
        pro.lines[0].value,
        QuotaLineValue::Percent {
            used_percent: 90.0,
            left_percent: 10.0,
            used: Some(270.0),
            remaining: Some(30.0),
            total: Some(300.0),
            unit: None,
        }
    );
    assert_eq!(pro.lines[0].resets_at.as_deref(), Some("2026-12-01"));
    assert_eq!(pro.reset_date.as_deref(), Some("2026-12-01"));
    assert!(pro.lines[0].almost_out);

    let free = shown(quota(
        "free_limited_copilot",
        "individual",
        detail(0, 0, false, Some(false)),
        detail(2000, 500, false, Some(true)),
        detail(50, 50, false, Some(true)),
    ));
    assert_eq!(free.plan_name.as_deref(), Some("Free"));
    let items: Vec<_> = free
        .lines
        .iter()
        .map(|line| (line.subject.clone(), line.left_rank()))
        .collect();
    let subject = |item| QuotaLineSubject::Copilot { item };
    assert_eq!(
        items,
        [
            (subject(CopilotItem::Premium), f64::INFINITY),
            (subject(CopilotItem::Completions), 25.0),
            (subject(CopilotItem::Chat), 100.0),
        ]
    );
    assert_eq!(
        free.lines[0].value,
        QuotaLineValue::NotIncluded {
            remaining: Some(0.0),
            total: Some(0.0),
        }
    );

    // Credits 标着不限量 / 不含、却带着总额：逐项列出的展示面照旧不列 / 写「不含」，
    // 托盘照旧按总额写百分比——那一行只给位置紧的展示面
    for (premium, listed) in [
        (detail(300, 30, true, Some(true)), None),
        (
            detail(300, 30, false, Some(false)),
            Some(QuotaLineValue::NotIncluded {
                remaining: Some(30.0),
                total: Some(300.0),
            }),
        ),
    ] {
        let view = shown(quota(
            "monthly_subscriber_quota",
            "individual",
            premium,
            unlimited(),
            unlimited(),
        ));
        let (compact, drawn): (Vec<_>, Vec<_>) =
            view.lines.iter().partition(|line| line.compact_only);
        assert_eq!(compact.len(), 1);
        assert_eq!(compact[0].left_rank(), 10.0);
        assert_eq!(drawn.first().map(|line| line.value.clone()), listed);
    }

    // 旧响应没有 has_quota：总额 0 的 Credits 不出行，一行都没有就不显示
    let none = shown(quota(
        "",
        "business",
        detail(0, 0, false, None),
        unlimited(),
        unlimited(),
    ));
    assert_eq!(none.status, QuotaViewStatus::Hidden);
    assert_eq!(none.plan_name.as_deref(), Some("Business"));
}

/// GitHub 的套餐名，照 VS Code 的认法：先看订阅 SKU 认出 Free、学生，其余看计划类型。
/// Free 的计划类型也是 `individual`，所以没有 SKU 时不把它当 Pro。
#[test]
fn copilot_plan_names_come_from_the_sku_before_the_plan() {
    for (sku, plan, expected) in [
        (Some("free_limited_copilot"), "individual", Some("Free")),
        (
            Some("free_educational_quota"),
            "individual",
            Some("Student"),
        ),
        (Some("monthly_subscriber_quota"), "individual", Some("Pro")),
        (
            Some("plus_monthly_subscriber_quota"),
            "individual_pro",
            Some("Pro+"),
        ),
        (
            Some("max_monthly_subscriber_quota"),
            "individual_max",
            Some("Max"),
        ),
        (Some("copilot_business_seat"), "business", Some("Business")),
        (None, "individual_edu", Some("Student")),
        (None, "enterprise", Some("Enterprise")),
        // 旧版响应不带 SKU：`individual` 认不出是 Free 还是 Pro
        (None, "individual", None),
        (None, "individual_max", Some("Max")),
        (Some("something_new"), "something_new", None),
    ] {
        assert_eq!(copilot_plan_label(sku, plan), expected, "{sku:?} / {plan}");
    }
}

/// CodeBuddy / WorkBuddy 的套餐积分：积分一行，加还没到期的各笔；不限量的只知道已用。
#[test]
fn buddy_credits_and_their_expiries() {
    let now = now_millis();
    let day = 24 * 3600 * 1000;
    let snapshot = |unlimited: bool| {
        json!({
            "planName": "体验版", "total": 1000.0, "remaining": 150.0, "used": 850.0,
            "unlimited": unlimited, "queriedAt": 5_000,
            "expiries": [
                { "credits": 20.0, "expiresAt": now - day },
                { "credits": 100.0, "expiresAt": now + day },
                { "credits": 30.0, "expiresAt": null },
            ],
        })
    };
    let workbuddy = |unlimited: bool, unavailable: Option<QuotaUnavailable>| {
        QuotaRaw::Workbuddy(WorkBuddyQuota {
            snapshot: Some(serde_json::from_value(snapshot(unlimited)).expect("snapshot")),
            current: unavailable.is_none(),
            unavailable,
            error: None,
        })
    };

    let fresh = shown(workbuddy(false, None));
    assert_eq!(fresh.status, QuotaViewStatus::Lines);
    assert_eq!(fresh.shape, QuotaShape::Workbuddy);
    assert_eq!(fresh.plan_name.as_deref(), Some("体验版"));
    assert_eq!(fresh.queried_at, Some(5_000));
    assert!(!fresh.stale);
    assert_eq!(fresh.lines.len(), 3, "过了到期时间的那笔不再算");
    assert_eq!(
        fresh.lines[0].subject,
        QuotaLineSubject::Credits { enterprise: false }
    );
    assert_eq!(
        fresh.lines[0].value,
        QuotaLineValue::Percent {
            used_percent: 85.0,
            left_percent: 15.0,
            used: Some(850.0),
            remaining: Some(150.0),
            total: Some(1000.0),
            unit: None,
        }
    );
    assert!(fresh.lines[0].almost_out);
    assert_eq!(
        fresh.lines[1].value,
        QuotaLineValue::Expiring {
            amount: 100.0,
            expires_at: Some(now + day)
        }
    );
    assert_eq!(
        fresh.lines[2].value,
        QuotaLineValue::Expiring {
            amount: 30.0,
            expires_at: None
        }
    );

    // 这个号现在查不了：画的是上一次查到的，带着原因
    let last_known = shown(workbuddy(false, Some(QuotaUnavailable::NotCurrent)));
    assert_eq!(last_known.status, QuotaViewStatus::Lines);
    assert!(last_known.stale);
    assert_eq!(
        last_known.failure.map(|failure| failure.kind),
        Some(QuotaFailureKind::Unavailable)
    );

    let unlimited = shown(workbuddy(true, None));
    assert_eq!(
        unlimited.lines[0].value,
        QuotaLineValue::Unlimited { used: Some(850.0) }
    );

    // 从没查到过
    let never = shown(QuotaRaw::Workbuddy(WorkBuddyQuota {
        snapshot: None,
        current: false,
        unavailable: Some(QuotaUnavailable::NotCurrent),
        error: None,
    }));
    assert_eq!(never.status, QuotaViewStatus::Failed);
    assert_eq!(
        never.failure.map(|failure| failure.kind),
        Some(QuotaFailureKind::Unavailable)
    );

    let mut codebuddy = CodebuddyQuota::failed(CredentialStatus::Valid, "");
    codebuddy.success = true;
    codebuddy.error = None;
    codebuddy.total = 0.0;
    codebuddy.remaining = 0.0;
    let empty = shown(codebuddy.clone());
    assert_eq!(empty.shape, QuotaShape::Codebuddy);
    assert_eq!(empty.lines.len(), 1);
    assert!(empty.lines[0].used_up && !empty.lines[0].almost_out);

    // 积分按实际的比例上色，不取整（主窗口原来的规则）：19.6% 写出来是「剩余 20%」，仍算
    // 快用完；剩 0.4% 还有积分，不算用完；剩余积分为零才算
    for (remaining, left, almost_out, used_up) in [
        (250.0, 25.0, false, false),
        (196.0, 20.0, true, false),
        (194.0, 19.0, true, false),
        (4.0, 0.0, true, false),
        (0.0, 0.0, false, true),
    ] {
        codebuddy.total = 1000.0;
        codebuddy.remaining = remaining;
        let line = &shown(codebuddy.clone()).lines[0];
        assert_eq!(
            (line.left_rank(), line.almost_out, line.used_up),
            (left, almost_out, used_up),
            "{remaining}"
        );
    }

    // 企业版账号：没有套餐名时界面的标签写「企业版」
    codebuddy.enterprise = true;
    assert_eq!(
        shown(codebuddy).lines[0].subject,
        QuotaLineSubject::Credits { enterprise: true }
    );
}

/// WorkBuddy 的结果自己带着上一次查到的数据和这次没查成的原因：模型把原因、是不是当前登着
/// 的号带给界面；带着数据就一直照画，不套瞬时失败的展示窗口。
#[test]
fn workbuddy_views_carry_why_the_account_cannot_be_queried_now() {
    let snapshot = || {
        serde_json::from_value(json!({
            "total": 100.0, "remaining": 40.0, "used": 60.0, "queriedAt": 5_000,
        }))
        .expect("snapshot")
    };
    let quota = |with_data: bool, current: bool, unavailable| {
        QuotaRaw::Workbuddy(WorkBuddyQuota {
            snapshot: with_data.then(snapshot),
            current,
            unavailable,
            error: Some("boom".to_string()),
        })
    };

    let live = shown(quota(true, true, None));
    assert_eq!((live.unavailable, live.current_login), (None, Some(true)));

    let closed = shown(quota(false, true, Some(QuotaUnavailable::NotRunning)));
    assert_eq!(closed.status, QuotaViewStatus::Failed);
    assert_eq!(closed.unavailable, Some(QuotaUnavailableReason::NotRunning));
    assert_eq!(closed.current_login, Some(true));

    let signed_out = shown(quota(false, false, Some(QuotaUnavailable::NotSignedIn)));
    assert_eq!(signed_out.status, QuotaViewStatus::Hidden);
    assert_eq!(
        signed_out.unavailable,
        Some(QuotaUnavailableReason::NotSignedIn)
    );

    // 这次查询失败、带着上一次的数据：过了瞬时失败的展示窗口也照画，没有截止时刻
    let store = QuotaStore::new();
    let now = now_millis();
    store.put_at(
        key(),
        quota(true, true, Some(QuotaUnavailable::Failed)),
        now - 3 * KEEP_LAST_GOOD_MS,
    );
    let stale = QuotaPresentation::of_entry(&store.get(&key()).expect("entry"), now);
    assert_eq!(stale.status, QuotaViewStatus::Lines);
    assert!(stale.stale);
    assert_eq!(stale.shown_until, None);
    assert_eq!(stale.unavailable, Some(QuotaUnavailableReason::Failed));
    assert_eq!(
        stale.failure,
        Some(QuotaViewFailure {
            kind: QuotaFailureKind::Transient,
            message: Some("boom".to_string()),
        })
    );
    assert_eq!(stale.queried_at, Some(5_000));

    // 一份数据都没有的失败照常按失败
    let failed = shown(quota(false, true, Some(QuotaUnavailable::Failed)));
    assert_eq!(failed.status, QuotaViewStatus::Failed);
    assert_eq!(failed.unavailable, Some(QuotaUnavailableReason::Failed));
}

/// 主窗口逐档列出、按服务方给的顺序排：每一行带着它在原始结果里的先后。卡片右侧位置紧：
/// 并进同一个卡片分组的只画用得最多的那档（并列留先出现的），Sonnet 每周不列；窗口的
/// 长短次序随档名给出。托盘的分组（`group_worst`）不受影响。
#[test]
fn tiers_carry_their_original_order_card_grouping_and_window() {
    use crate::services::subscription::{TIER_KIMI_MONTHLY_CODE, TIER_KIMI_MONTHLY_TOTAL};
    use crate::services::subscription_agy::{
        TIER_AGY_GEMINI_ARGON_WEEKLY, TIER_AGY_GEMINI_FIVE_HOUR, TIER_AGY_GEMINI_WEEKLY,
        TIER_AGY_THIRD_PARTY_FIVE_HOUR, TIER_AGY_THIRD_PARTY_WEEKLY,
    };
    let facts = |view: &QuotaPresentation| -> Vec<(String, u32, Option<CardTierGroup>, bool, u8)> {
        let mut rows: Vec<_> = view
            .lines
            .iter()
            .filter_map(|line| match &line.subject {
                QuotaLineSubject::Tier {
                    tier,
                    card_group,
                    window,
                    ..
                } => Some((
                    tier.clone(),
                    line.position,
                    *card_group,
                    line.card_shown,
                    *window,
                )),
                _ => None,
            })
            .collect();
        rows.sort_by_key(|row| row.1);
        rows
    };
    let row = |tier: &str, position, group, shown, window| {
        (tier.to_string(), position, group, shown, window)
    };

    // Claude：服务方的顺序是 5 小时、每周、Sonnet、Opus；Sonnet 卡片上不列
    let claude = shown(subscription(vec![
        tier(TIER_FIVE_HOUR, 10.0),
        tier("one_hour", 99.0),
        tier(TIER_SEVEN_DAY, 20.0),
        tier(TIER_SEVEN_DAY_SONNET, 90.0),
        tier(TIER_SEVEN_DAY_OPUS, 30.0),
    ]));
    assert_eq!(
        facts(&claude),
        vec![
            row(TIER_FIVE_HOUR, 0, None, true, 0),
            row(TIER_SEVEN_DAY, 2, None, true, 2),
            row(TIER_SEVEN_DAY_SONNET, 3, None, false, 2),
            row(TIER_SEVEN_DAY_OPUS, 4, None, true, 2),
        ],
        "不认识的档不画，但认识的档仍记着它们在原始结果里的位置"
    );

    // Antigravity：Gemini 三档、Claude 两档在卡片上各留一行，固定是 5 小时档——每周 / Argon
    // 用得更多也不换（上游 #10169：两行不在「5 小时」和「每周」之间来回跳）
    let gemini = Some(CardTierGroup::AgyGemini);
    let third = Some(CardTierGroup::AgyThirdParty);
    let agy = shown(subscription(vec![
        tier(TIER_AGY_GEMINI_FIVE_HOUR, 40.0),
        tier(TIER_AGY_GEMINI_WEEKLY, 60.0),
        tier(TIER_AGY_GEMINI_ARGON_WEEKLY, 60.0),
        tier(TIER_AGY_THIRD_PARTY_FIVE_HOUR, 5.0),
        tier(TIER_AGY_THIRD_PARTY_WEEKLY, 5.0),
    ]));
    assert_eq!(
        facts(&agy),
        vec![
            row(TIER_AGY_GEMINI_FIVE_HOUR, 0, gemini, true, 0),
            row(TIER_AGY_GEMINI_WEEKLY, 1, gemini, false, UNKNOWN_WINDOW),
            row(TIER_AGY_GEMINI_ARGON_WEEKLY, 2, gemini, false, 2),
            row(TIER_AGY_THIRD_PARTY_FIVE_HOUR, 3, third, true, 0),
            row(TIER_AGY_THIRD_PARTY_WEEKLY, 4, third, false, UNKNOWN_WINDOW),
        ]
    );
    assert!(
        agy.lines.iter().all(|line| line.group_worst),
        "托盘上这五档各自成组、各占一行"
    );

    // 结果里没有 5 小时档：退回组内用得最多的那一档
    let no_five_hour = shown(subscription(vec![
        tier(TIER_AGY_GEMINI_WEEKLY, 60.0),
        tier(TIER_AGY_GEMINI_ARGON_WEEKLY, 70.0),
    ]));
    assert_eq!(
        facts(&no_five_hour),
        vec![
            row(TIER_AGY_GEMINI_WEEKLY, 0, gemini, false, UNKNOWN_WINDOW),
            row(TIER_AGY_GEMINI_ARGON_WEEKLY, 1, gemini, true, 2),
        ]
    );

    // Kimi 的两个月额度池在卡片上只留用得多的那个
    let kimi = shown(subscription(vec![
        tier(TIER_KIMI_MONTHLY_TOTAL, 10.0),
        tier(TIER_KIMI_MONTHLY_CODE, 70.0),
    ]));
    let monthly = Some(CardTierGroup::KimiMonthly);
    assert_eq!(
        facts(&kimi),
        vec![
            row(TIER_KIMI_MONTHLY_TOTAL, 0, monthly, false, 3),
            row(TIER_KIMI_MONTHLY_CODE, 1, monthly, true, 3),
        ]
    );
}

/// Codex Credits 余额：有余额才出行，带着约合的美元数；零、负数不画。
#[test]
fn credits_balance_needs_a_positive_balance_and_carries_its_dollar_value() {
    let with_balance = |balance: f64| {
        let mut quota = subscription(vec![tier(TIER_FIVE_HOUR, 10.0)]);
        quota.credits_balance = Some(balance);
        shown(quota)
    };
    let view = with_balance(62_500.0);
    assert_eq!(view.lines[1].subject, QuotaLineSubject::CreditsBalance);
    assert_eq!(view.lines[1].approx_usd, Some(2_500.0));
    for balance in [0.0, -3.0, f64::NAN] {
        assert_eq!(with_balance(balance).lines.len(), 1, "{balance}");
    }
}

/// 脚本结果的每一行带着这一条的明细（原文、原值、按套餐画时画成什么）和它在结果里的
/// 先后：主窗口按套餐逐条画、悬停写总额和已用时用它。不限量（-1）不当数值给。
#[test]
fn script_lines_carry_the_plan_detail_and_position() {
    let view = shown(script(vec![
        UsageData {
            remaining: Some(12.5),
            total: Some(-1.0),
            used: Some(3.0),
            unit: Some(" USD".to_string()),
            extra: Some("到 12 月".to_string()),
            ..usage(Some("Pro"))
        },
        UsageData {
            total: Some(100.0),
            used: Some(62.0),
            remaining: Some(38.0),
            unit: Some("%".to_string()),
            extra: Some(
                json!({ "resetsAt": "2027-01-01T00:00:00Z", "planLabel": "ZenMux·PRO" })
                    .to_string(),
            ),
            ..usage(Some(TIER_FIVE_HOUR))
        },
        UsageData {
            is_valid: Some(false),
            invalid_message: Some("欠费".to_string()),
            ..usage(None)
        },
        UsageData {
            used: Some(-1.0),
            ..usage(Some("only-used"))
        },
        usage(Some("nothing")),
    ]));
    let by_position = |position: u32| {
        view.lines
            .iter()
            .find(|line| line.position == position)
            .unwrap_or_else(|| panic!("line {position}"))
    };
    assert_eq!(view.lines.len(), 4, "没有数可写的那条不出行");
    // 明细每一条都给，没有数可写的也在
    assert_eq!(view.plans.len(), 5);
    assert_eq!(
        view.plans[0],
        QuotaPlanDetail {
            kind: QuotaPlanKind::Balance,
            name: Some("Pro".to_string()),
            total: None,
            total_unlimited: true,
            used: Some(3.0),
            used_unlimited: false,
            remaining: Some(12.5),
            unit: Some(" USD".to_string()),
            note: Some("到 12 月".to_string()),
            invalid_message: None,
            tier: None,
        }
    );
    // 按档名认成档位的那条：档位行带着数量，明细照给
    let five_hour = by_position(1);
    assert!(matches!(
        five_hour.subject,
        QuotaLineSubject::Tier {
            group: TierGroup::FiveHour,
            ..
        }
    ));
    assert_eq!(
        five_hour.value,
        QuotaLineValue::Percent {
            used_percent: 62.0,
            left_percent: 38.0,
            used: Some(62.0),
            remaining: Some(38.0),
            total: Some(100.0),
            unit: Some("%".to_string()),
        }
    );
    assert_eq!(five_hour.resets_at.as_deref(), Some("2027-01-01T00:00:00Z"));
    let detail = &view.plans[1];
    assert_eq!(detail.kind, QuotaPlanKind::Balance);
    assert_eq!(detail.name.as_deref(), Some(TIER_FIVE_HOUR));
    // 单位是 % 的条目另带按档画时的样子
    assert_eq!(
        detail.tier,
        Some(QuotaPlanTier {
            used_percent: 62.0,
            left_percent: 38.0,
            card_group: None,
            card_shown: true,
            window: 0,
            resets_at: Some("2027-01-01T00:00:00Z".to_string()),
        })
    );
    let expired = &view.plans[2];
    assert_eq!(expired.kind, QuotaPlanKind::Expired);
    assert_eq!(expired.invalid_message.as_deref(), Some("欠费"));
    let used = &view.plans[3];
    assert_eq!(
        (used.kind, used.used, used.used_unlimited),
        (QuotaPlanKind::Used, None, true)
    );
    assert_eq!(view.plans[4].kind, QuotaPlanKind::None);

    // 套餐标签只在第一条的附带信息里找（Token Plan 带美元额度的结果）
    assert_eq!(view.plan_name, None);
    let labelled = shown(script(vec![UsageData {
        total: Some(100.0),
        used: Some(10.0),
        remaining: Some(90.0),
        unit: Some("%".to_string()),
        extra: Some(json!({ "resetsAt": null, "planLabel": "ZenMux·PRO" }).to_string()),
        ..usage(Some(TIER_FIVE_HOUR))
    }]));
    assert_eq!(labelled.plan_name.as_deref(), Some("ZenMux·PRO"));
}

/// 瞬时失败后照常画的上一次结果带着展示到什么时候为止：界面缓存着这份模型，过了这个时刻
/// 自己按失败显示，不用另记窗口多长。
#[test]
fn kept_last_good_lines_say_until_when_they_are_shown() {
    let store = QuotaStore::new();
    let now = now_millis();
    let succeeded_at = now - 60_000;
    store.put_at(
        key(),
        subscription(vec![tier(TIER_FIVE_HOUR, 30.0)]).into(),
        succeeded_at,
    );
    let fresh = QuotaPresentation::of_entry(&store.get(&key()).expect("entry"), now);
    assert_eq!(fresh.shown_until, None);

    store.put_error_at(key(), &QuotaFetchError::transient("offline"), now);
    let kept = QuotaPresentation::of_entry(&store.get(&key()).expect("entry"), now);
    assert_eq!(kept.status, QuotaViewStatus::Lines);
    assert!(kept.stale);
    assert_eq!(kept.shown_until, Some(succeeded_at + KEEP_LAST_GOOD_MS));
}

/// 失败怎么画：没登录不显示；登录过期、令牌待刷新、配置错误带着类别和报错原文；瞬时失败
/// 后上一次成功的结果在展示窗口内照常画并标 `stale`，过了窗口、或从没成功过按失败。
#[test]
fn failures_carry_their_kind_and_transient_ones_keep_the_last_good_lines() {
    let failed = |status: CredentialStatus| {
        shown(SubscriptionQuota::error(
            "claude",
            status,
            "boom".to_string(),
        ))
    };
    let kind = |view: &QuotaPresentation| view.failure.as_ref().map(|failure| failure.kind);

    let hidden = failed(CredentialStatus::NotFound);
    assert_eq!(hidden.status, QuotaViewStatus::Hidden);
    assert_eq!(kind(&hidden), Some(QuotaFailureKind::NoCredentials));

    for (status, expected) in [
        (CredentialStatus::Expired, QuotaFailureKind::LoginExpired),
        (
            CredentialStatus::RefreshPending,
            QuotaFailureKind::TokenRefreshPending,
        ),
        (CredentialStatus::Valid, QuotaFailureKind::ConfigError),
    ] {
        let view = failed(status);
        assert_eq!(view.status, QuotaViewStatus::Failed);
        assert_eq!(kind(&view), Some(expected));
        assert_eq!(
            view.failure.and_then(|failure| failure.message).as_deref(),
            Some("boom")
        );
        assert!(view.lines.is_empty() && !view.stale);
        // 没查到的结果自己记着这次是什么时候查的（界面写「xx 前查询」）
        assert!(view.queried_at.is_some());
        assert!(view.reported_tiers.is_empty());
    }

    // 没有报错原文、只有凭据说明的失败：不拿凭据说明当报错（主窗口写通用的「查询失败」）
    let mut silent = SubscriptionQuota::error("claude", CredentialStatus::Valid, String::new());
    silent.error = None;
    silent.credential_message = Some("token looks odd".to_string());
    let silent = shown(silent);
    assert_eq!(silent.status, QuotaViewStatus::Failed);
    assert_eq!(silent.failure.unwrap().message, None);

    // 从没成功过的瞬时失败：取数以传输层报错告终，没有结果、也就没有查询时间
    let store = QuotaStore::new();
    store.seed_error(key(), "timed out");
    let never = view_for_key(&store, &key()).unwrap();
    assert_eq!(never.status, QuotaViewStatus::Failed);
    assert_eq!(kind(&never), Some(QuotaFailureKind::Transient));
    assert_eq!(never.last_success_at, None);
    assert_eq!(never.queried_at, None);
    assert_eq!(
        never.failure.and_then(|failure| failure.message).as_deref(),
        Some("timed out")
    );
    // 带类别的取数报错（登录过期）留下的占位照常记着时间
    let account = QuotaSourceKey::account(QuotaAccountService::Codex, "acct");
    let store = QuotaStore::new();
    store.seed_fetch_error(account.clone(), &QuotaFetchError::login_expired("401"));
    assert!(view_for_key(&store, &account).unwrap().queried_at.is_some());
    // 订阅额度、CodeBuddy 的失败占位平时都记时间；传输层报错的那份不记
    for service in [QuotaAccountService::Codex, QuotaAccountService::Codebuddy] {
        let account = QuotaSourceKey::account(service, "acct");
        let store = QuotaStore::new();
        store.seed_error(account.clone(), "timed out");
        assert_eq!(view_for_key(&store, &account).unwrap().queried_at, None);
    }

    // 成功之后的瞬时失败：照常画上一次的，标 stale；过了展示窗口按失败
    let store = QuotaStore::new();
    store.seed(key(), script(vec![usage(None)]));
    store.seed(
        key(),
        script(vec![UsageData {
            remaining: Some(5.0),
            ..usage(None)
        }]),
    );
    store.seed_error(key(), "timed out");
    let (kept, expired) = store
        .with_entry(&key(), |entry| {
            let at = entry.last_success_at().expect("succeeded once");
            (
                QuotaPresentation::of_entry(entry, at + 1),
                QuotaPresentation::of_entry(entry, at + KEEP_LAST_GOOD_MS),
            )
        })
        .unwrap();
    assert_eq!(kept.status, QuotaViewStatus::Lines);
    assert!(kept.stale);
    assert_eq!(kind(&kept), Some(QuotaFailureKind::Transient));
    // 留着的结果里没有这次失败的文案：报错原文另记着，过了窗口按失败显示时界面照写
    assert_eq!(
        kept.failure.as_ref().unwrap().message.as_deref(),
        Some("timed out")
    );
    assert_eq!(kept.lines.len(), 1);
    assert_eq!(expired.status, QuotaViewStatus::Failed);
    assert!(expired.lines.is_empty() && !expired.stale);
    assert_eq!(
        expired.failure.as_ref().unwrap().message.as_deref(),
        Some("timed out")
    );
    // 仓库里留着的是上一次成功的结果，它的时间不是这次失败的查询时间；这次是传输层报错，
    // 没有结果、也就没有查询时间
    assert_eq!(expired.queried_at, None);

    // 画着上一次成功的结果时，失败原因里不带那份成功结果自己的凭据说明
    let store = QuotaStore::new();
    let mut good = subscription(vec![tier(TIER_FIVE_HOUR, 10.0)]);
    good.credential_message = Some("token expires in 3 days".to_string());
    store.seed(key(), good.clone());
    assert!(view_for_key(&store, &key()).unwrap().failure.is_none());
    store.seed_error(key(), "timed out");
    let stale = view_for_key(&store, &key()).unwrap();
    assert!(stale.stale);
    assert_eq!(
        stale.failure,
        Some(QuotaViewFailure {
            kind: QuotaFailureKind::Transient,
            message: Some("timed out".to_string())
        })
    );
    // 上游 5xx 之类以结果返回的瞬时失败同样：留着上一次的数据，报错原文是这次失败的
    let mut busy = SubscriptionQuota::error(
        "claude",
        CredentialStatus::Valid,
        "API error (HTTP 503)".to_string(),
    );
    busy.failure_kind = Some(QuotaFailureKind::Transient);
    store.seed(key(), busy);
    let stale = view_for_key(&store, &key()).unwrap();
    assert!(stale.stale);
    assert_eq!(
        stale.failure.unwrap().message.as_deref(),
        Some("API error (HTTP 503)")
    );
    // 过了展示窗口按失败显示：写那次失败的结果自己记的查询时间
    let expired = store
        .with_entry(&key(), |entry| {
            let at = entry.last_success_at().expect("succeeded once");
            QuotaPresentation::of_entry(entry, at + KEEP_LAST_GOOD_MS)
        })
        .unwrap();
    assert_eq!(expired.status, QuotaViewStatus::Failed);
    assert!(expired.queried_at.is_some());
    assert_eq!(
        expired.failure.unwrap().message.as_deref(),
        Some("API error (HTTP 503)")
    );
    // 再查成功：不留着上一次失败的文案
    store.seed(key(), good.clone());
    assert!(view_for_key(&store, &key()).unwrap().failure.is_none());
    // 「现在查不了、给的是上次查到的」同样是一份成功的数据
    let store = QuotaStore::new();
    store.seed(key(), good.unavailable());
    let last_known = view_for_key(&store, &key()).unwrap();
    assert!(last_known.stale);
    assert_eq!(last_known.failure.unwrap().message, None);
    // WorkBuddy 把上一次的数据和这次的报错放在一个结果里：报错照给
    let store = QuotaStore::new();
    store.seed(
        key(),
        QuotaRaw::Workbuddy(WorkBuddyQuota {
            snapshot: Some(
                serde_json::from_value(json!({
                    "total": 10.0, "remaining": 4.0, "used": 6.0, "queriedAt": 1
                }))
                .expect("snapshot"),
            ),
            current: true,
            unavailable: Some(QuotaUnavailable::Failed),
            error: Some("ipc refused".to_string()),
        }),
    );
    let workbuddy = view_for_key(&store, &key()).unwrap();
    assert_eq!(
        workbuddy
            .failure
            .and_then(|failure| failure.message)
            .as_deref(),
        Some("ipc refused")
    );

    // 没登录之后断网：还是「没登录」，不显示
    let store = QuotaStore::new();
    store.seed_fetch_error(key(), &QuotaFetchError::no_credentials("no account"));
    store.seed_error(key(), "Network error");
    assert_eq!(
        view_for_key(&store, &key()).unwrap().status,
        QuotaViewStatus::Hidden
    );
}

/// 一张卡的额度画成什么：键由来源解析给出，再按键读（命令、托盘都是这两步）。
fn view_for_card(
    app: &AppType,
    provider: &Provider,
    runtime: &QuotaRuntime,
    store: &QuotaStore,
) -> Option<QuotaPresentation> {
    let key = resolve(app, provider, runtime)?.key?;
    view_for_key(store, &key)
}

/// 按卡片读：键由来源解析给出，只读这张卡自己的键（#7267）——绑了账号的卡读不到自己的键
/// 时，客户端登录、供应商脚本、别的号留下的快照都不拿来顶替；不查额度的卡没有展示模型。
#[test]
fn a_card_reads_only_its_own_key() {
    let bound: Provider = serde_json::from_value(json!({
        "id": "managed-codex",
        "name": "Managed Codex",
        "settingsConfig": { "auth": {}, "config": "" },
        "category": "official",
        "meta": { "authBinding": {
            "source": "managed_account", "authProvider": "codex_oauth", "accountId": "acct-1",
        } },
    }))
    .expect("provider fixture");
    let runtime = QuotaRuntime::default();
    let store = QuotaStore::new();
    let read = |store: &QuotaStore| view_for_card(&AppType::Codex, &bound, &runtime, store);
    let good = || subscription(vec![tier(TIER_FIVE_HOUR, 25.0)]);

    store.seed(QuotaSourceKey::client_login(AppType::Codex), good());
    store.seed(
        QuotaSourceKey::provider(AppType::Codex, "managed-codex"),
        script(vec![usage(None)]),
    );
    store.seed(
        QuotaSourceKey::account(QuotaAccountService::Codex, "acct-2"),
        good(),
    );
    assert_eq!(read(&store), None);

    store.seed(
        QuotaSourceKey::account(QuotaAccountService::Codex, "acct-1"),
        good(),
    );
    let view = read(&store).expect("its own key");
    assert_eq!(summary(&view), [(TIER_FIVE_HOUR.to_string(), 75.0, true)]);

    let plain: Provider = serde_json::from_value(json!({
        "id": "relay",
        "name": "Relay",
        "settingsConfig": { "env": { "ANTHROPIC_BASE_URL": "https://relay.example.test" } },
    }))
    .expect("provider fixture");
    store.seed(QuotaSourceKey::provider(AppType::Claude, "relay"), good());
    assert_eq!(
        view_for_card(&AppType::Claude, &plain, &runtime, &store),
        None
    );
}

/// 下发给界面的 JSON：camelCase，行的主体和数值都带 `kind`。
#[test]
fn the_model_serializes_camel_case_with_tagged_lines() {
    let mut quota = subscription(vec![tier(TIER_THIRTY_DAY, 85.0)]);
    quota.tiers[0].resets_at = Some("2027-01-01T00:00:00Z".to_string());
    let mut value = serde_json::to_value(shown(quota)).unwrap();
    for stamp in ["lastSuccessAt", "lastAttemptAt"] {
        assert!(value[stamp].is_i64(), "{stamp}");
        value[stamp] = json!(0);
    }
    assert_eq!(
        value,
        json!({
            "status": "lines",
            "shape": "subscription",
            "lines": [{
                "subject": {
                    "kind": "tier", "group": "monthly", "tier": "30_day",
                    "cardGroup": null, "window": 3,
                },
                "value": {
                    "kind": "percent", "usedPercent": 85.0, "leftPercent": 15.0,
                    "used": null, "remaining": null, "total": null, "unit": null,
                },
                "resetsAt": "2027-01-01T00:00:00Z",
                "almostOut": true,
                "usedUp": false,
                "groupWorst": true,
                "position": 0,
                "cardShown": true,
                "compactOnly": false,
                "approxUsd": null,
            }],
            "failure": null,
            "planName": null,
            "resetCredits": null,
            "queriedAt": 1_000,
            "lastSuccessAt": 0,
            "lastAttemptAt": 0,
            "stale": false,
            "shownUntil": null,
            "empty": false,
            "resetCreditExpiries": null,
            "unavailable": null,
            "currentLogin": null,
            "plans": [],
            "resetDate": null,
            "reportedTiers": [{ "tier": "30_day", "usedPercent": 85.0 }],
        })
    );
}

/// 服务方给的每一档都报（不认识的档名也在，原来的先后）；额度行只有认识的。
#[test]
fn reported_tiers_list_every_tier_the_service_gave() {
    let view = shown(subscription(vec![
        tier("one_hour", 55.5),
        tier(TIER_FIVE_HOUR, 12.4),
    ]));
    let reported: Vec<(&str, f64)> = view
        .reported_tiers
        .iter()
        .map(|tier| (tier.tier.as_str(), tier.used_percent))
        .collect();
    assert_eq!(reported, [("one_hour", 55.5), (TIER_FIVE_HOUR, 12.4)]);
    assert_eq!(view.lines.len(), 1);

    // 一档都不认识：不画，但照报
    let unknown = shown(subscription(vec![tier("one_hour", 10.0)]));
    assert_eq!(unknown.status, QuotaViewStatus::Hidden);
    assert_eq!(unknown.reported_tiers.len(), 1);

    // 画着上一次的结果（这次没查成）时不报：「测试」报的是这一次查询
    let store = QuotaStore::new();
    store.seed(key(), subscription(vec![tier(TIER_FIVE_HOUR, 10.0)]));
    store.seed_error(key(), "timed out");
    let stale = view_for_key(&store, &key()).unwrap();
    assert!(stale.stale && stale.reported_tiers.is_empty());
}

/// Coding Plan 模板的结果每档一条、都按百分比给：按档画时卡片上同一组只留用得最多的
/// （并列留先出现的），不认识的档名各自成组、照画；已用就是这一条的 `used`，没给算 0。
/// 认识的档名没给总额时托盘不出行，明细里照样有它。
#[test]
fn percent_plans_say_how_they_draw_as_tiers() {
    use crate::services::subscription::{TIER_KIMI_MONTHLY_CODE, TIER_KIMI_MONTHLY_TOTAL};
    let percent = |name: &str, used: Option<f64>, extra: Option<&str>| UsageData {
        used,
        unit: Some("%".to_string()),
        extra: extra.map(str::to_string),
        ..usage(Some(name))
    };
    let view = shown(script(vec![
        percent(TIER_FIVE_HOUR, Some(23.4), Some("not a date")),
        percent(TIER_KIMI_MONTHLY_TOTAL, Some(40.0), None),
        percent(TIER_KIMI_MONTHLY_CODE, Some(40.0), None),
        percent("mystery", None, Some("{broken")),
        UsageData {
            remaining: Some(5.0),
            ..usage(Some("Balance"))
        },
    ]));
    let tiers: Vec<_> = view
        .plans
        .iter()
        .map(|plan| {
            plan.tier.as_ref().map(|tier| {
                (
                    tier.used_percent,
                    tier.left_percent,
                    tier.card_group,
                    tier.card_shown,
                    tier.window,
                    tier.resets_at.as_deref(),
                )
            })
        })
        .collect();
    assert_eq!(
        tiers,
        [
            Some((23.4, 77.0, None, true, 0, Some("not a date"))),
            Some((40.0, 60.0, Some(CardTierGroup::KimiMonthly), true, 3, None)),
            Some((40.0, 60.0, Some(CardTierGroup::KimiMonthly), false, 3, None)),
            Some((0.0, 100.0, None, true, UNKNOWN_WINDOW, Some("{broken"))),
            None,
        ]
    );
    // 没给总额的档托盘不出行（只有余额那一条），明细五条都在
    assert_eq!(view.lines.len(), 1);
    assert_eq!(view.plans.len(), 5);
}

/// 没查成的结果是什么时候查的：脚本结果自己不记时间，用写进仓库的时刻；Copilot 的失败
/// 不记时间；取数以传输层报错告终没有结果，也就没有时间。
#[test]
fn failures_say_when_they_were_queried_only_if_there_was_a_result() {
    let account = |service| QuotaSourceKey::account(service, "acct");
    let store = QuotaStore::new();
    let provider = QuotaSourceKey::provider(AppType::Claude, "relay");
    store.seed(
        provider.clone(),
        QuotaRaw::Script(UsageResult {
            failure_kind: None,
            success: false,
            data: None,
            error: Some("HTTP 401".to_string()),
        }),
    );
    let failed = view_for_key(&store, &provider).unwrap();
    assert_eq!(failed.status, QuotaViewStatus::Failed);
    assert_eq!(failed.queried_at, Some(failed.last_attempt_at));
    assert!(failed.plans.is_empty());

    let copilot = account(QuotaAccountService::Copilot);
    store.seed(
        copilot.clone(),
        QuotaRaw::Copilot(CopilotQuota::failed(QuotaFailureKind::LoginExpired, None)),
    );
    assert_eq!(view_for_key(&store, &copilot).unwrap().queried_at, None);
    store.seed_fetch_error(copilot.clone(), &QuotaFetchError::config("boom"));
    assert_eq!(view_for_key(&store, &copilot).unwrap().queried_at, None);

    let script = QuotaSourceKey::provider(AppType::Claude, "other");
    store.seed_fetch_error(script.clone(), &QuotaFetchError::config("boom"));
    assert!(view_for_key(&store, &script).unwrap().queried_at.is_some());
    store.seed_error(QuotaSourceKey::provider(AppType::Claude, "offline"), "x");
    assert_eq!(
        view_for_key(
            &store,
            &QuotaSourceKey::provider(AppType::Claude, "offline")
        )
        .unwrap()
        .queried_at,
        None
    );
}

/// 脚本查成功但没有可画的：`data` 是空表、或者根本没给 `data`，都是「查到了、没有额度」——
/// 不显示、标着 `empty`，不算失败（前端夹具里只留了空表那一份 `scriptEmpty`）。
#[test]
fn a_successful_script_result_without_data_is_hidden_and_empty() {
    let no_data = UsageResult {
        failure_kind: None,
        success: true,
        data: None,
        error: None,
    };
    for raw in [no_data, script(Vec::new())] {
        let view = shown(raw);
        assert_eq!(view.status, QuotaViewStatus::Hidden);
        assert!(view.empty);
        assert!(view.failure.is_none());
        assert!(view.lines.is_empty() && view.plans.is_empty());
    }
}
