use super::{
    detect_provider, detect_provider_id, kimi_quota_base, parse_afp_tiers, parse_coding_plan_tiers,
    parse_command_code_quota, parse_mimo_token_plan_tiers, parse_minimax_tiers,
    parse_ollama_cloud_tiers, parse_opencode_go_tiers, parse_zhipu_token_tiers,
    query_command_code_at, query_kimi_at, query_openkodo_at, query_zhipu_at, query_zhipu_team_at,
    volcengine_canonical_query, volcengine_is_auth_error_code, volcengine_plan, volcengine_region,
    volcengine_response_error, volcengine_sign, zhipu_outcome_from_body, zhipu_quota_base,
    CodingPlanOutcome, CodingPlanProvider, CredentialStatus, VolcenginePlan, TIER_CREDITS,
    TIER_FIVE_HOUR, TIER_MONTHLY, TIER_WEEKLY_LIMIT,
};
use serde_json::json;

#[tokio::test]
async fn kimi_global_monthly_tiers_do_not_invent_weekly_quota() {
    ensure_no_proxy_for_loopback();
    let body = json!({
        "limits": [{"detail": {"limit": "100", "remaining": "77",
            "resetTime": "2030-01-01T05:00:00Z"}}],
        "usages": {
            "limit_5h": {"used_ratio": 0.23, "reset_time": "2030-01-01T05:00:00Z"},
            "limit_month_total": {"used_ratio": 0.4, "reset_time": "2030-02-01T00:00:00Z"},
            "limit_month_code": {"used_ratio": 0.35, "reset_time": "2030-02-01T00:00:00Z"}
        }
    });
    let (base, paths, handle) =
        spawn_sequence_server(vec![Some(http_response("200 OK", &body.to_string()))]);
    let quota = query_kimi_at(&format!("{base}/coding/v1/"), "test-key")
        .await
        .unwrap();
    handle.join().unwrap();

    assert_eq!(*paths.lock().unwrap(), ["/coding/v1/usages"]);
    assert!(quota.success);
    assert_eq!(quota.tiers.len(), 3);
    for (tier, (name, used, reset)) in quota.tiers.iter().zip([
        (TIER_FIVE_HOUR, 23.0, "2030-01-01T05:00:00Z"),
        ("kimi_monthly_total", 40.0, "2030-02-01T00:00:00Z"),
        ("kimi_monthly_code", 35.0, "2030-02-01T00:00:00Z"),
    ]) {
        assert_eq!(tier.name, name);
        assert!((tier.utilization - used).abs() < 1e-9);
        assert_eq!(tier.resets_at.as_deref(), Some(reset));
    }
}

#[tokio::test]
async fn kimi_ratio_only_tiers_support_weekly_and_zero_usage() {
    ensure_no_proxy_for_loopback();
    let body = json!({"usages": {
        "limit_5h": {"used_ratio": 0, "reset_time": "2030-01-01T05:00:00Z"},
        "limit_7d": {"used_ratio": "0.6", "reset_time": "2030-01-08T00:00:00Z"}
    }});
    let (base, handle) = spawn_once_server(Some(http_response("200 OK", &body.to_string())));
    let quota = query_kimi_at(&base, "test-key").await.unwrap();
    handle.join().unwrap();

    assert_eq!(quota.tiers.len(), 2);
    assert_eq!(quota.tiers[0].name, TIER_FIVE_HOUR);
    assert_eq!(quota.tiers[0].utilization, 0.0);
    assert_eq!(quota.tiers[1].name, TIER_WEEKLY_LIMIT);
    assert_eq!(quota.tiers[1].utilization, 60.0);
    assert_eq!(
        quota.tiers[1].resets_at.as_deref(),
        Some("2030-01-08T00:00:00Z")
    );
}

#[tokio::test]
async fn kimi_legacy_counters_take_precedence_without_duplicate_tiers() {
    ensure_no_proxy_for_loopback();
    let body = json!({
        "limits": [{"detail": {"limit": "100", "remaining": "75"}}],
        "usage": {"limit": "100", "remaining": "40"},
        "usages": {"limit_5h": {"used_ratio": 0}, "limit_7d": {"used_ratio": 0}}
    });
    let (base, handle) = spawn_once_server(Some(http_response("200 OK", &body.to_string())));
    let quota = query_kimi_at(&base, "test-key").await.unwrap();
    handle.join().unwrap();

    assert_eq!(quota.tiers.len(), 2);
    assert_eq!(quota.tiers[0].name, TIER_FIVE_HOUR);
    assert_eq!(quota.tiers[0].utilization, 25.0);
    assert_eq!(quota.tiers[1].name, TIER_WEEKLY_LIMIT);
    assert_eq!(quota.tiers[1].utilization, 60.0);
}

#[tokio::test]
async fn kimi_invalid_ratio_fields_do_not_create_quota_tiers() {
    ensure_no_proxy_for_loopback();
    let body = json!({"usages": {
        "limit_5h": null,
        "limit_7d": {"reset_time": "2030-01-08T00:00:00Z"},
        "limit_month_total": {"used_ratio": "NaN"},
        "limit_month_code": {"used_ratio": -0.1}
    }});
    let (base, handle) = spawn_once_server(Some(http_response("200 OK", &body.to_string())));
    let quota = query_kimi_at(&base, "test-key").await.unwrap();
    handle.join().unwrap();

    assert!(quota.success);
    assert!(quota.tiers.is_empty());
}

#[test]
fn kimi_detects_cn_and_global_hosts() {
    // 国内站（kimi.com）与海外站（kimi.ai，「Kimi For Coding Global」）都命中；
    // 大小写不敏感；各 app 的 base_url 形态（带不带 /v1、尾斜杠）都要认
    for base_url in [
        "https://api.kimi.com/coding/",
        "https://api.kimi.com/coding/v1",
        "https://api.kimi.ai/coding",
        "https://api.kimi.ai/coding/",
        "https://api.kimi.ai/coding/v1",
        "HTTPS://API.KIMI.AI/CODING/v1",
    ] {
        assert!(
            matches!(detect_provider(base_url), Some(CodingPlanProvider::Kimi)),
            "{base_url} must detect as Kimi"
        );
    }
    // 近似 host 不命中（与前端 regex 一致）
    assert!(detect_provider("https://api.kimi.ai.evil.example/coding").is_none());
    assert!(detect_provider("https://api.kimi.com.evil.example/coding").is_none());
}

#[test]
fn kimi_quota_base_follows_region_and_normalizes_path() {
    // 海外 base_url（含 Claude Code 式 `…/coding/` 尾斜杠写法）归一到全球根
    for base_url in [
        "https://api.kimi.ai/coding",
        "https://api.kimi.ai/coding/",
        "HTTPS://API.KIMI.AI.:443/CODING/v1",
    ] {
        assert_eq!(kimi_quota_base(base_url), "https://api.kimi.ai/coding/v1");
    }
    // 国内 base_url 归一到国内根
    for base_url in [
        "https://api.kimi.com/coding",
        "https://api.kimi.com/coding/",
        "https://api.kimi.com/coding/v1",
        "https://api.kimi.com/coding/v1?region=api.kimi.ai",
    ] {
        assert_eq!(kimi_quota_base(base_url), "https://api.kimi.com/coding/v1");
    }
}

#[test]
fn minimax_cn_detects_current_and_legacy_hosts() {
    for base_url in [
        "https://api.minimax.cn/v1",
        "https://API.MINIMAX.CN/anthropic",
        "https://api.minimaxi.com/v1",
    ] {
        assert!(matches!(
            detect_provider(base_url),
            Some(CodingPlanProvider::MiniMaxCn)
        ));
    }
    assert!(matches!(
        detect_provider("https://api.minimax.io/v1"),
        Some(CodingPlanProvider::MiniMaxEn)
    ));
    assert!(detect_provider("https://api.minimax.cn.example.com/v1").is_none());
    assert!(detect_provider("https://api.minimax.io.example.com/v1").is_none());
}

#[test]
fn command_code_detects_both_provider_base_variants() {
    assert!(matches!(
        detect_provider("https://api.commandcode.ai/provider"),
        Some(CodingPlanProvider::CommandCode)
    ));
    assert!(matches!(
        detect_provider("https://api.commandcode.ai/provider/v1"),
        Some(CodingPlanProvider::CommandCode)
    ));
    assert!(matches!(
        detect_provider("https://API.CommandCode.ai/provider?x=1"),
        Some(CodingPlanProvider::CommandCode)
    ));
    assert!(detect_provider("https://commandcode.ai/provider").is_none());
    assert!(detect_provider("https://api.commandcode.ai/providers").is_none());
    assert!(detect_provider("https://api.commandcode.ai/provider-v2").is_none());
}

#[test]
fn command_code_maps_balance_and_window_limits() {
    let credits = json!({
        "credits": {
            "planId": "provider",
            "monthlyCredits": 12.5,
            "purchasedCredits": 3.0,
            "freeCredits": 0.5,
            "windowLimits": {
                "limited": true,
                "fiveHour": {
                    "used": 4.0,
                    "cap": 14.0,
                    "resetAt": "2026-09-12T18:00:00.000Z"
                },
                "weekly": {
                    "used": 12.0,
                    "cap": 40.0,
                    "resetAt": "2026-09-16T00:00:00.000Z"
                }
            }
        }
    });
    let subscription = json!({
        "data": {
            "planId": "goat",
            "status": "active",
            "currentPeriodStart": "2027-01-31T00:00:00.000Z",
            "currentPeriodEnd": "2027-02-28T00:00:00.000Z"
        }
    });
    let summary = json!({ "totalCost": 7.0 });

    let quota = parse_command_code_quota(&credits, Some(&subscription), &summary);

    assert!(quota.success);
    assert!(matches!(quota.credential_status, CredentialStatus::Valid));
    assert_eq!(quota.credential_message.as_deref(), Some("goat"));
    assert_eq!(quota.tiers.len(), 3);
    assert_eq!(quota.tiers[0].name, TIER_FIVE_HOUR);
    assert!((quota.tiers[0].utilization - (4.0 / 14.0 * 100.0)).abs() < 1e-9);
    assert_eq!(
        quota.tiers[0].resets_at.as_deref(),
        Some("2026-09-12T18:00:00.000Z")
    );
    assert_eq!(quota.tiers[1].name, TIER_WEEKLY_LIMIT);
    assert!((quota.tiers[1].utilization - 30.0).abs() < 1e-9);
    assert_eq!(quota.tiers[2].name, TIER_MONTHLY);
    assert_eq!(
        quota.tiers[2].pace_window,
        super::PaceWindow::Seconds(28 * 86400)
    );
    assert!((quota.tiers[2].utilization - (7.0 / 23.0 * 100.0)).abs() < 1e-9);
    assert_eq!(quota.tiers[2].used_value_usd, None);
    assert_eq!(quota.tiers[2].max_value_usd, None);
    assert_eq!(
        quota.tiers[2].resets_at.as_deref(),
        Some("2027-02-28T00:00:00.000Z")
    );
}

#[test]
fn command_code_parses_real_goat_subscription_shape() {
    let credits = json!({
        "credits": {
            "belowThreshold": false,
            "creditThreshold": 0,
            "monthlyCredits": 70,
            "purchasedCredits": 0,
            "freeCredits": 0
        },
        "windowLimits": {
            "limited": true,
            "exceeded": null,
            "fiveHour": {
                "used": 0,
                "cap": 14,
                "exceeded": false,
                "resetAt": 0
            },
            "weekly": {
                "used": 0,
                "cap": 35,
                "exceeded": false,
                "resetAt": 0
            }
        }
    });
    let subscription = json!({
        "success": true,
        "data": {
            "status": "active",
            "currentPeriodStart": "2026-09-13T01:01:27.000Z",
            "currentPeriodEnd": "2026-10-13T01:01:27.000Z",
            "planId": "individual-goat"
        }
    });
    let summary = json!({
        "totalCost": 0,
        "periodBasis": "billing-period"
    });

    let quota = parse_command_code_quota(&credits, Some(&subscription), &summary);

    assert!(quota.success);
    assert!(matches!(quota.credential_status, CredentialStatus::Valid));
    assert_eq!(quota.credential_message.as_deref(), Some("individual-goat"));
    assert_eq!(quota.tiers.len(), 3);
    assert_eq!(quota.tiers[0].name, TIER_FIVE_HOUR);
    assert!((quota.tiers[0].utilization - 0.0).abs() < 1e-9);
    assert!(quota.tiers[0].resets_at.is_none());
    assert_eq!(quota.tiers[1].name, TIER_WEEKLY_LIMIT);
    assert!((quota.tiers[1].utilization - 0.0).abs() < 1e-9);
    assert!(quota.tiers[1].resets_at.is_none());
    assert_eq!(quota.tiers[2].name, TIER_MONTHLY);
    assert!((quota.tiers[2].utilization - 0.0).abs() < 1e-9);
    assert_eq!(quota.tiers[2].used_value_usd, None);
    assert_eq!(quota.tiers[2].max_value_usd, None);
    assert_eq!(
        quota.tiers[2].resets_at.as_deref(),
        Some("2026-10-13T01:01:27.000Z")
    );
}

#[test]
fn command_code_pay_as_you_go_has_balance_without_subscription() {
    let credits = json!({
        "credits": {
            "planId": "provider",
            "monthlyCredits": 0,
            "purchasedCredits": 18.25,
            "freeCredits": 0,
            "windowLimits": { "limited": false }
        }
    });

    let quota = parse_command_code_quota(
        &credits,
        None,
        &json!({
            "totalCost": 0
        }),
    );

    assert!(quota.success);
    assert_eq!(quota.credential_message.as_deref(), Some("provider"));
    assert_eq!(quota.tiers.len(), 1);
    assert_eq!(quota.tiers[0].name, TIER_MONTHLY);
    assert!((quota.tiers[0].utilization - 0.0).abs() < 1e-9);
    assert_eq!(quota.tiers[0].used_value_usd, None);
    assert_eq!(quota.tiers[0].max_value_usd, None);
    assert!(quota.tiers[0].resets_at.is_none());
}

#[test]
fn command_code_expired_subscription_without_credits_is_used_up() {
    // #10414：订阅到期、三类 credits 全为 0、本期没有花费时，月度档不能显示成剩余 100%。
    let credits = json!({
        "credits": {
            "creditThreshold": 0,
            "belowThreshold": false,
            "monthlyCredits": 0,
            "purchasedCredits": 0,
            "freeCredits": 0
        },
        "windowLimits": {
            "limited": false,
            "exceeded": null,
            "fiveHour": null,
            "weekly": null
        }
    });
    let subscription = json!({ "success": true, "data": null });
    let summary = json!({
        "totalCount": 0,
        "totalCost": 0,
        "periodBasis": "last-30-days"
    });

    let quota = parse_command_code_quota(&credits, Some(&subscription), &summary);

    assert!(quota.success);
    assert_eq!(quota.tiers.len(), 1);
    assert_eq!(quota.tiers[0].name, TIER_MONTHLY);
    assert!((quota.tiers[0].utilization - 100.0).abs() < 1e-9);
    assert!(quota.tiers[0].resets_at.is_none());
}

#[test]
fn command_code_skips_malformed_windows() {
    let credits = json!({
        "credits": {
            "monthlyCredits": 1,
            "purchasedCredits": 0,
            "freeCredits": 0,
            "windowLimits": {
                "limited": true,
                "fiveHour": { "used": 1, "cap": 0 },
                "weekly": { "used": 1, "cap": 10, "resetAt": "2026-09-16T00:00:00Z" }
            }
        }
    });

    let quota = parse_command_code_quota(
        &credits,
        None,
        &json!({
            "totalCost": 1
        }),
    );

    assert!(quota.success);
    assert_eq!(quota.tiers.len(), 2);
    assert_eq!(quota.tiers[0].name, TIER_WEEKLY_LIMIT);
    assert_eq!(quota.tiers[1].name, TIER_MONTHLY);
}

#[test]
fn command_code_missing_credits_is_deterministic_error() {
    let quota = parse_command_code_quota(&json!({}), None, &json!({}));
    assert!(!quota.success);
    assert!(quota
        .error
        .expect("error")
        .contains("Missing 'credits' field"));
}

#[test]
fn command_code_missing_total_cost_is_deterministic_error() {
    let quota = parse_command_code_quota(&json!({ "credits": {} }), None, &json!({}));

    assert!(!quota.success);
    assert!(quota
        .error
        .expect("error")
        .contains("Missing 'totalCost' field"));
}

#[tokio::test]
async fn command_code_401_maps_to_expired_credentials() {
    ensure_no_proxy_for_loopback();
    let (base_url, handle) = spawn_once_server(Some(http_response("401 Unauthorized", "{}")));

    let quota = query_command_code_at(&base_url, "k")
        .await
        .expect("auth failure must be deterministic");

    assert!(!quota.success);
    assert!(matches!(quota.credential_status, CredentialStatus::Expired));
    assert!(quota
        .error
        .expect("error")
        .contains("Authentication failed (HTTP 401"));
    handle.join().expect("server thread");
}

#[tokio::test]
async fn command_code_403_is_reported_with_body() {
    ensure_no_proxy_for_loopback();
    let (base_url, handle) = spawn_once_server(Some(http_response(
        "403 Forbidden",
        r#"{"error":{"code":"upgrade_required"}}"#,
    )));

    let quota = query_command_code_at(&base_url, "k")
        .await
        .expect("403 must be deterministic");

    assert!(!quota.success);
    assert!(quota.error.expect("error").contains("HTTP 403"));
    handle.join().expect("server thread");
}

#[tokio::test]
async fn command_code_429_is_reported_as_deterministic_error() {
    ensure_no_proxy_for_loopback();
    let (base_url, handle) =
        spawn_once_server(Some(http_response("429 Too Many Requests", "slow down")));

    let quota = query_command_code_at(&base_url, "k")
        .await
        .expect("non-2xx must remain a deterministic result");

    assert!(!quota.success);
    assert!(quota.error.expect("error").contains("HTTP 429"));
    handle.join().expect("server thread");
}

#[tokio::test]
async fn command_code_invalid_json_is_deterministic_parse_error() {
    ensure_no_proxy_for_loopback();
    let (base_url, handle) = spawn_once_server(Some(http_response("200 OK", "not-json")));

    let quota = query_command_code_at(&base_url, "k")
        .await
        .expect("invalid JSON must be deterministic");

    assert!(!quota.success);
    assert!(quota
        .error
        .expect("error")
        .contains("Failed to parse response"));
    handle.join().expect("server thread");
}

#[tokio::test]
async fn command_code_subscription_transient_is_err() {
    ensure_no_proxy_for_loopback();
    let responses = vec![
        Some(http_response(
            "200 OK",
            r#"{"success":true,"user":{"id":"u-1"},"org":{"id":"org-1"}}"#,
        )),
        Some(http_response(
            "200 OK",
            r#"{"credits":{"monthlyCredits":70,"purchasedCredits":0,"freeCredits":0},"windowLimits":{"limited":true,"fiveHour":{"used":0,"cap":14},"weekly":{"used":0,"cap":35}}}"#,
        )),
        None,
    ];
    let (base_url, _, handle) = spawn_sequence_server(responses);

    query_command_code_at(&base_url, "k")
        .await
        .expect_err("subscription 传输失败必须返回 Err，不能降级成无订阅");
    handle.join().expect("server thread");
}

#[tokio::test]
async fn command_code_summary_transient_is_err() {
    ensure_no_proxy_for_loopback();
    let responses = vec![
        Some(http_response(
            "200 OK",
            r#"{"success":true,"user":{"id":"u-1"},"org":{"id":"org-1"}}"#,
        )),
        Some(http_response(
            "200 OK",
            r#"{"credits":{"monthlyCredits":70,"purchasedCredits":0,"freeCredits":0},"windowLimits":{"limited":true,"fiveHour":{"used":0,"cap":14},"weekly":{"used":0,"cap":35}}}"#,
        )),
        Some(http_response(
            "200 OK",
            r#"{"success":true,"data":{"status":"active","currentPeriodStart":"2026-09-13T01:01:27.000Z","currentPeriodEnd":"2026-10-13T01:01:27.000Z","planId":"individual-goat"}}"#,
        )),
        None,
    ];
    let (base_url, _, handle) = spawn_sequence_server(responses);

    query_command_code_at(&base_url, "k")
        .await
        .expect_err("summary 传输失败必须返回 Err，不能把已用量降级成 0");
    handle.join().expect("server thread");
}

#[tokio::test]
async fn command_code_summary_http_error_is_deterministic() {
    ensure_no_proxy_for_loopback();
    let responses = vec![
        Some(http_response(
            "200 OK",
            r#"{"success":true,"user":{"id":"u-1"},"org":{"id":"org-1"}}"#,
        )),
        Some(http_response(
            "200 OK",
            r#"{"credits":{"monthlyCredits":70,"purchasedCredits":0,"freeCredits":0},"windowLimits":{"limited":true,"fiveHour":{"used":0,"cap":14},"weekly":{"used":0,"cap":35}}}"#,
        )),
        Some(http_response(
            "200 OK",
            r#"{"success":true,"data":{"status":"active","currentPeriodStart":"2026-09-13T01:01:27.000Z","currentPeriodEnd":"2026-10-13T01:01:27.000Z","planId":"individual-goat"}}"#,
        )),
        Some(http_response("500 Internal Server Error", "{}")),
    ];
    let (base_url, _, handle) = spawn_sequence_server(responses);

    let quota = query_command_code_at(&base_url, "k")
        .await
        .expect("summary 非 2xx 必须是确定性结果");
    assert!(!quota.success);
    assert!(quota.error.expect("error").contains("HTTP 500"));
    handle.join().expect("server thread");
}

#[tokio::test]
async fn command_code_queries_all_four_alpha_endpoints_in_order() {
    ensure_no_proxy_for_loopback();
    let responses = vec![
        Some(http_response(
            "200 OK",
            r#"{"success":true,"user":{"id":"u-1"},"org":{"id":"org-1"}}"#,
        )),
        Some(http_response(
            "200 OK",
            r#"{"credits":{"belowThreshold":false,"creditThreshold":0,"monthlyCredits":70,"purchasedCredits":0,"freeCredits":0},"windowLimits":{"limited":true,"exceeded":null,"fiveHour":{"used":0,"cap":14,"exceeded":false,"resetAt":0},"weekly":{"used":0,"cap":35,"exceeded":false,"resetAt":0}}}"#,
        )),
        Some(http_response(
            "200 OK",
            r#"{"success":true,"data":{"status":"active","currentPeriodStart":"2026-09-13T01:01:27.000Z","currentPeriodEnd":"2026-10-13T01:01:27.000Z","planId":"individual-goat"}}"#,
        )),
        Some(http_response(
            "200 OK",
            r#"{"totalCost":0,"periodBasis":"billing-period"}"#,
        )),
    ];
    let (base_url, captured_paths, handle) = spawn_sequence_server(responses);

    let quota = query_command_code_at(&base_url, "k")
        .await
        .expect("完整链路必须返回成功");

    let paths = captured_paths.lock().unwrap().clone();
    assert_eq!(
        paths,
        vec![
            "/alpha/whoami?limits=1",
            "/alpha/billing/credits?orgId=org-1",
            "/alpha/billing/subscriptions?orgId=org-1",
            "/alpha/usage/summary?since=2026-09-13T01%3A01%3A27.000Z&orgId=org-1"
        ]
    );
    assert!(quota.success);
    assert_eq!(quota.tiers.len(), 3);
    assert_eq!(quota.tiers[0].name, TIER_FIVE_HOUR);
    assert_eq!(quota.tiers[1].name, TIER_WEEKLY_LIMIT);
    assert_eq!(quota.tiers[2].name, TIER_MONTHLY);
    handle.join().expect("server thread");
}

#[test]
fn opencode_go_detects_current_and_legacy_bases_but_not_zen() {
    // Claude Desktop 预设 base 是 /inference/go/anthropic，Codex/OpenCode/Pi
    // 是 /inference/go/v1；旧入口 /zen/go[/v1] 仍可用，也要命中；Zen 按量版
    // （/zen/v1）无用量 API，不得命中。
    assert!(matches!(
        detect_provider("https://opencode.ai/inference/go/anthropic"),
        Some(CodingPlanProvider::OpencodeGo)
    ));
    assert!(matches!(
        detect_provider("https://opencode.ai/inference/go/v1"),
        Some(CodingPlanProvider::OpencodeGo)
    ));
    assert!(matches!(
        detect_provider("https://opencode.ai/zen/go"),
        Some(CodingPlanProvider::OpencodeGo)
    ));
    assert!(matches!(
        detect_provider("https://opencode.ai/zen/go/v1"),
        Some(CodingPlanProvider::OpencodeGo)
    ));
    assert!(detect_provider("https://opencode.ai/zen/v1").is_none());
    assert!(detect_provider("https://opencode.ai/inference/v1").is_none());
}

#[test]
fn mimo_token_plan_detects_plan_host_only() {
    for base_url in [
        "https://token-plan-cn.xiaomimimo.com/anthropic",
        "https://token-plan-cn.xiaomimimo.com/v1",
        "HTTPS://TOKEN-PLAN-CN.XIAOMIMIMO.COM/",
    ] {
        assert!(matches!(
            detect_provider(base_url),
            Some(CodingPlanProvider::MimoTokenPlan)
        ));
        assert_eq!(detect_provider_id(base_url), Some("mimo"));
    }
    // 按量付费地址走余额查询；中转站路径里带着套餐域名也不算
    assert!(detect_provider("https://api.xiaomimimo.com/anthropic").is_none());
    assert!(detect_provider("https://relay.example.com/token-plan-cn.xiaomimimo.com/v1").is_none());
    assert!(detect_provider("https://token-plan-cn.xiaomimimo.com.example.com/v1").is_none());
}

/// 官方文档示例原文（mimo.mi.com/docs/zh-CN/api/asset/credits-get，2026-11-03）。
#[test]
fn mimo_token_plan_maps_credits_to_one_tier_with_utc_period_end() {
    let body = json!({
        "object": "token_plan",
        "plan_code": "pro",
        "period": { "start_at": "2026-09-21 23:59:59", "end_at": "2027-09-21 23:59:59" },
        "quota": {
            "total_credits": 10000000,
            "used_credits": 1500000,
            "remaining_credits": 8500000
        },
        "auto_renew": false,
        "claw_enabled": false
    });
    let tiers = parse_mimo_token_plan_tiers(&body);
    assert_eq!(tiers.len(), 1);
    assert_eq!(tiers[0].name, TIER_CREDITS);
    assert!((tiers[0].utilization - 15.0).abs() < 1e-9);
    assert_eq!(
        tiers[0].resets_at.as_deref(),
        Some("2027-09-21T23:59:59+00:00")
    );

    // 只给剩余也能算；超用封顶 100%
    let tiers = parse_mimo_token_plan_tiers(&json!({
        "quota": { "total_credits": 200, "remaining_credits": 50 }
    }));
    assert!((tiers[0].utilization - 75.0).abs() < 1e-9);
    assert!(tiers[0].resets_at.is_none());
    let tiers = parse_mimo_token_plan_tiers(&json!({
        "quota": { "total_credits": 100, "used_credits": 120 }
    }));
    assert!((tiers[0].utilization - 100.0).abs() < 1e-9);
}

#[test]
fn mimo_token_plan_without_credits_has_no_tier() {
    for body in [
        json!({}),
        json!({ "quota": { "total_credits": 0, "used_credits": 0 } }),
        json!({ "quota": { "total_credits": 100 } }),
        json!({ "error": { "message": "Invalid API key" } }),
    ] {
        assert!(parse_mimo_token_plan_tiers(&body).is_empty(), "{body}");
    }
}

/// 响应取自官方文档示例（openkodo.ai/docs/api）。
#[tokio::test]
async fn openkodo_shows_plan_shares_not_money() {
    ensure_no_proxy_for_loopback();
    let body = json!({
        "api_version": 1,
        "plan": "Pro",
        "credits_remaining_micros": 201731189,
        "credits_included_micros": 250000000,
        "cost_5h_micros": 35400000,
        "plan_used_pct": 19.3,
        "window_5h_used_pct": 94.4,
        "window_7d_used_pct": 38.6,
        "resets_5h_at": "2026-11-30T16:11:44Z",
        "resets_7d_at": "0001-01-01T00:00:00Z",
        "period_end": "2026-12-30T10:02:22Z"
    });
    let (base, paths, handle) =
        spawn_sequence_server(vec![Some(http_response("200 OK", &body.to_string()))]);
    let quota = query_openkodo_at(&format!("{base}/api/plugin/usage"), "ok_live_test")
        .await
        .unwrap();
    handle.join().unwrap();

    assert_eq!(*paths.lock().unwrap(), ["/api/plugin/usage"]);
    assert!(quota.success);
    assert_eq!(quota.plan_name.as_deref(), Some("Pro"));
    assert!(quota.credits_balance.is_none());
    let tiers: Vec<_> = quota
        .tiers
        .iter()
        .map(|tier| {
            assert!(tier.used_value_usd.is_none() && tier.max_value_usd.is_none());
            (
                tier.name.as_str(),
                tier.utilization,
                tier.resets_at.as_deref(),
            )
        })
        .collect();
    assert_eq!(
        tiers,
        [
            (TIER_FIVE_HOUR, 94.4, Some("2026-11-30T16:11:44Z")),
            // Go 的零值时间不当成重置时间
            (TIER_WEEKLY_LIMIT, 38.6, None),
            (TIER_MONTHLY, 19.3, Some("2026-12-30T10:02:22Z")),
        ]
    );
}

#[tokio::test]
async fn openkodo_reports_missing_plan_bad_key_and_unknown_shape() {
    ensure_no_proxy_for_loopback();
    let no_plan = json!({"plan": "No plan", "credits_included_micros": 0, "plan_used_pct": 0});
    for (status, body, expired, message) in [
        ("200 OK", no_plan, false, "No active OpenKodo plan"),
        ("200 OK", json!({"plan": "Go"}), false, "Unexpected usage"),
        ("401 Unauthorized", json!({"error": {}}), true, "HTTP 401"),
        (
            "429 Too Many Requests",
            json!({"error": {}}),
            false,
            "HTTP 429",
        ),
    ] {
        let (base, handle) = spawn_once_server(Some(http_response(status, &body.to_string())));
        let quota = query_openkodo_at(&base, "ok_live_test").await.unwrap();
        handle.join().unwrap();
        assert!(!quota.success && quota.tiers.is_empty(), "{status}");
        assert_eq!(
            matches!(quota.credential_status, CredentialStatus::Expired),
            expired,
            "{status}"
        );
        let error = quota.error.unwrap();
        assert!(error.contains(message), "{error}");
    }
}

#[test]
fn ollama_cloud_detects_cloud_host_only() {
    for base_url in [
        "https://ollama.com",
        "https://ollama.com/v1",
        "https://OLLAMA.com/",
    ] {
        assert!(matches!(
            detect_provider(base_url),
            Some(CodingPlanProvider::OllamaCloud)
        ));
    }
    assert!(detect_provider("http://localhost:11434").is_none());
    assert!(detect_provider("http://127.0.0.1:11434/v1").is_none());
    assert!(detect_provider("https://ollama.com.example.com/v1").is_none());
}

#[test]
fn ollama_cloud_current_plan_maps_included_credit_to_monthly() {
    let body = json!({
        "included": {
            "balance_usd": 72.5,
            "allowance_usd": 100,
            "period": {
                "from": "2026-11-01T00:00:00Z",
                "until": "2026-12-01T00:00:00Z"
            }
        },
        "purchased": { "balance_usd": 25 }
    });
    let tiers = parse_ollama_cloud_tiers(&body);
    assert_eq!(tiers.len(), 1);
    assert_eq!(tiers[0].name, TIER_MONTHLY);
    assert!((tiers[0].utilization - 27.5).abs() < 1e-9);
    assert_eq!(tiers[0].pace_window, super::PaceWindow::Seconds(30 * 86400));
    assert_eq!(tiers[0].resets_at.as_deref(), Some("2026-12-01T00:00:00Z"));
}

#[test]
fn ollama_cloud_legacy_plan_maps_session_and_weekly() {
    let body = json!({
        "included": {
            "session": { "remaining_percent": 80, "resets_at": "2026-11-10T13:00:00Z" },
            "weekly": { "remaining_percent": 35.5, "resets_at": "2026-11-14T00:00:00Z" }
        }
    });
    let tiers = parse_ollama_cloud_tiers(&body);
    assert_eq!(tiers.len(), 2);
    assert_eq!(tiers[0].name, TIER_FIVE_HOUR);
    assert!((tiers[0].utilization - 20.0).abs() < 1e-9);
    assert_eq!(tiers[1].name, TIER_WEEKLY_LIMIT);
    assert!((tiers[1].utilization - 64.5).abs() < 1e-9);
    assert_eq!(tiers[1].resets_at.as_deref(), Some("2026-11-14T00:00:00Z"));
    assert!(parse_ollama_cloud_tiers(&json!({})).is_empty());
}

#[test]
fn opencode_go_three_windows_map_to_known_tiers() {
    let body = json!({
        "usage": {
            "rolling": { "status": "ok", "percent": 37, "resetsAt": "2026-08-26T14:12:03.000Z" },
            "weekly":  { "status": "ok", "percent": 62, "resetsAt": "2026-08-31T00:00:00.000Z" },
            "monthly": { "status": "rate-limited", "percent": 100, "resetsAt": "2026-09-11T00:00:00.000Z" }
        }
    });
    let tiers = parse_opencode_go_tiers(&body);
    assert_eq!(tiers.len(), 3);
    assert_eq!(tiers[0].name, TIER_FIVE_HOUR);
    assert_eq!(tiers[0].utilization, 37.0);
    assert_eq!(
        tiers[0].resets_at.as_deref(),
        Some("2026-08-26T14:12:03.000Z")
    );
    assert_eq!(tiers[1].name, TIER_WEEKLY_LIMIT);
    assert_eq!(tiers[1].utilization, 62.0);
    assert_eq!(tiers[2].name, TIER_MONTHLY);
    assert_eq!(tiers[2].utilization, 100.0);
}

#[test]
fn opencode_go_zero_percent_drops_placeholder_reset_time() {
    // percent==0 时上游 resetsAt 是 now+窗口时长的占位值（整窗早已清零），
    // 不能当真实重置时刻展示倒计时。
    let body = json!({
        "usage": {
            "rolling": { "status": "ok", "percent": 0, "resetsAt": "2026-08-26T15:00:00.000Z" }
        }
    });
    let tiers = parse_opencode_go_tiers(&body);
    assert_eq!(tiers.len(), 1);
    assert_eq!(tiers[0].utilization, 0.0);
    assert!(tiers[0].resets_at.is_none());
}

#[test]
fn opencode_go_partial_windows_skip_malformed() {
    // 防御：未文档化端点上线当天就改过形态——坏窗口跳过、好窗口保留，
    // percent 兼容字符串数字。
    let body = json!({
        "usage": {
            "rolling": { "status": "ok" },
            "weekly":  { "status": "ok", "percent": "12" },
            "monthly": null
        }
    });
    let tiers = parse_opencode_go_tiers(&body);
    assert_eq!(tiers.len(), 1);
    assert_eq!(tiers[0].name, TIER_WEEKLY_LIMIT);
    assert_eq!(tiers[0].utilization, 12.0);
}

#[test]
fn opencode_go_legacy_flat_shape_returns_empty() {
    // 2026-08-11 上线当天仅存在 53 分钟的旧扁平形态：不兼容，返回空
    // 由调用方按「响应形态不认识」报错。
    let body = json!({
        "useBalance": false,
        "rollingUsage": { "status": "ok", "usagePercent": 37, "resetInSec": 3600 }
    });
    assert!(parse_opencode_go_tiers(&body).is_empty());
}

#[test]
fn zhipu_new_plan_two_tiers_sorted_by_reset_time() {
    // 新套餐：两条 TOKENS_LIMIT，nextResetTime 较近的归 five_hour、较远的归 weekly_limit。
    // 故意把"周限"放数组前面，验证不依赖输入顺序。
    let data = json!({
        "limits": [
            { "type": "TOKENS_LIMIT", "percentage": 53.0, "nextResetTime": 2_000_000_000_000_i64 },
            { "type": "TOKENS_LIMIT", "percentage": 44.0, "nextResetTime": 1_000_000_000_000_i64 },
            { "type": "TIME_LIMIT",   "percentage":  7.0 },
        ]
    });
    let tiers = parse_zhipu_token_tiers(&data);
    assert_eq!(tiers.len(), 2);
    assert_eq!(tiers[0].name, TIER_FIVE_HOUR);
    assert_eq!(tiers[0].utilization, 44.0);
    assert_eq!(tiers[1].name, TIER_WEEKLY_LIMIT);
    assert_eq!(tiers[1].utilization, 53.0);
}

#[test]
fn zhipu_old_plan_single_tier_falls_back_to_five_hour() {
    // 老套餐（2026-02-12 前订阅）：仅一条 TOKENS_LIMIT，无周限。
    let data = json!({
        "limits": [
            {
                "type": "TOKENS_LIMIT",
                "percentage": 2.0,
                "nextResetTime": 1_774_967_594_803_i64
            },
            { "type": "TIME_LIMIT", "percentage": 0.0 }
        ]
    });
    let tiers = parse_zhipu_token_tiers(&data);
    assert_eq!(tiers.len(), 1);
    assert_eq!(tiers[0].name, TIER_FIVE_HOUR);
    assert_eq!(tiers[0].utilization, 2.0);
}

#[test]
fn zhipu_no_token_limits_returns_empty() {
    let data = json!({ "limits": [{ "type": "TIME_LIMIT", "percentage": 5.0 }] });
    assert!(parse_zhipu_token_tiers(&data).is_empty());
}

#[test]
fn zhipu_missing_reset_time_is_five_hour_when_weekly_has_reset() {
    // 真实反馈：5 小时桶为 0% 时可能没有 nextResetTime；每周桶带 reset。
    // 这种形态不能按 reset 升序把每周桶误判为 five_hour。
    let data = json!({
        "limits": [
            { "type": "TOKENS_LIMIT", "percentage": 25.0, "nextResetTime": 2_000_000_000_000_i64 },
            { "type": "TOKENS_LIMIT", "percentage": 0.0 }
        ]
    });
    let tiers = parse_zhipu_token_tiers(&data);
    assert_eq!(tiers.len(), 2);
    assert_eq!(tiers[0].name, TIER_FIVE_HOUR);
    assert_eq!(tiers[0].utilization, 0.0);
    assert!(tiers[0].resets_at.is_none());
    assert_eq!(tiers[1].name, TIER_WEEKLY_LIMIT);
    assert_eq!(tiers[1].utilization, 25.0);
    assert!(tiers[1].resets_at.is_some());
}

#[test]
fn zhipu_type_is_case_insensitive() {
    // 防御性：上游若把 "TOKENS_LIMIT" 改成 "tokens_limit"（仅大小写变化）仍能识别。
    // 注意：分隔符差异（如 "TokensLimit" 去掉下划线）不在兼容范围。
    let data = json!({
        "limits": [
            { "type": "tokens_limit", "percentage": 12.0, "nextResetTime": 1_000_000_000_000_i64 },
            { "type": "Tokens_Limit", "percentage": 34.0, "nextResetTime": 2_000_000_000_000_i64 }
        ]
    });
    let tiers = parse_zhipu_token_tiers(&data);
    assert_eq!(tiers.len(), 2);
    assert_eq!(tiers[0].name, TIER_FIVE_HOUR);
    assert_eq!(tiers[0].utilization, 12.0);
    assert_eq!(tiers[1].name, TIER_WEEKLY_LIMIT);
    assert_eq!(tiers[1].utilization, 34.0);
}

#[test]
fn zhipu_invalid_percentage_falls_back_to_zero() {
    // percentage 为字符串或 null 时不应崩溃，按 0 处理（仍展示 tier，但用量为 0）。
    let data = json!({
        "limits": [
            { "type": "TOKENS_LIMIT", "percentage": "invalid", "nextResetTime": 1_000_000_000_000_i64 },
            { "type": "TOKENS_LIMIT", "percentage": null,      "nextResetTime": 2_000_000_000_000_i64 }
        ]
    });
    let tiers = parse_zhipu_token_tiers(&data);
    assert_eq!(tiers.len(), 2);
    assert_eq!(tiers[0].utilization, 0.0);
    assert_eq!(tiers[1].utilization, 0.0);
}

#[test]
fn zhipu_unit_field_overrides_reset_order_when_weekly_resets_sooner() {
    // 真实案例（issue #3036，2026-06-10 再次复现）：每周周期末尾，周桶比
    // 5 小时桶更早重置。官网真实值：5h 用 1%（约 5h 后重置）、每周用 42%
    // （约 1h 后重置）。旧逻辑按 reset 升序必然标反，unit 字段须优先。
    let data = json!({
        "limits": [
            { "type": "TOKENS_LIMIT", "unit": 6, "number": 7, "percentage": 42.0, "nextResetTime": 1_000_003_600_000_i64 },
            { "type": "TOKENS_LIMIT", "unit": 3, "number": 5, "percentage": 1.0,  "nextResetTime": 1_000_018_000_000_i64 }
        ]
    });
    let tiers = parse_zhipu_token_tiers(&data);
    assert_eq!(tiers.len(), 2);
    assert_eq!(tiers[0].name, TIER_FIVE_HOUR);
    assert_eq!(tiers[0].utilization, 1.0);
    assert_eq!(tiers[1].name, TIER_WEEKLY_LIMIT);
    assert_eq!(tiers[1].utilization, 42.0);
}

#[test]
fn zhipu_weekly_unit_six_number_one_variant() {
    // z.ai 也观测过 (unit:6, number:1) 表示每周窗口（按"1 周"计），
    // 分类只看 unit，number 取值不影响。
    let data = json!({
        "limits": [
            { "type": "TOKENS_LIMIT", "unit": 6, "number": 1, "percentage": 30.0, "nextResetTime": 1_000_000_000_000_i64 },
            { "type": "TOKENS_LIMIT", "unit": 3, "number": 5, "percentage": 10.0, "nextResetTime": 2_000_000_000_000_i64 }
        ]
    });
    let tiers = parse_zhipu_token_tiers(&data);
    assert_eq!(tiers.len(), 2);
    assert_eq!(tiers[0].name, TIER_FIVE_HOUR);
    assert_eq!(tiers[0].utilization, 10.0);
    assert_eq!(tiers[1].name, TIER_WEEKLY_LIMIT);
    assert_eq!(tiers[1].utilization, 30.0);
}

#[test]
fn zhipu_partial_unit_fields_fill_remaining_slot() {
    // 只有周桶带 unit 时，缺 unit 的另一条应填入剩下的 five_hour 槽位，
    // 即便它的 reset 更晚——显式分类结果不受时间排序干扰。
    let data = json!({
        "limits": [
            { "type": "TOKENS_LIMIT", "unit": 6, "number": 7, "percentage": 42.0, "nextResetTime": 1_000_000_000_000_i64 },
            { "type": "TOKENS_LIMIT", "percentage": 1.0, "nextResetTime": 2_000_000_000_000_i64 }
        ]
    });
    let tiers = parse_zhipu_token_tiers(&data);
    assert_eq!(tiers[0].pace_window, super::PaceWindow::Unknown);
    assert_eq!(tiers[1].pace_window, super::PaceWindow::ByTier);
    assert_eq!(tiers.len(), 2);
    assert_eq!(tiers[0].name, TIER_FIVE_HOUR);
    assert_eq!(tiers[0].utilization, 1.0);
    assert_eq!(tiers[1].name, TIER_WEEKLY_LIMIT);
    assert_eq!(tiers[1].utilization, 42.0);
}

#[test]
fn zhipu_unknown_unit_values_fall_back_to_reset_order() {
    // 未识别的 unit 枚举值不猜语义，整体回落旧的重置时间启发式。
    let data = json!({
        "limits": [
            { "type": "TOKENS_LIMIT", "unit": 9, "percentage": 44.0, "nextResetTime": 1_000_000_000_000_i64 },
            { "type": "TOKENS_LIMIT", "unit": 9, "percentage": 53.0, "nextResetTime": 2_000_000_000_000_i64 }
        ]
    });
    let tiers = parse_zhipu_token_tiers(&data);
    assert!(tiers
        .iter()
        .all(|tier| tier.pace_window == super::PaceWindow::Unknown));
    assert_eq!(tiers.len(), 2);
    assert_eq!(tiers[0].name, TIER_FIVE_HOUR);
    assert_eq!(tiers[0].utilization, 44.0);
    assert_eq!(tiers[1].name, TIER_WEEKLY_LIMIT);
    assert_eq!(tiers[1].utilization, 53.0);
}

#[test]
fn zhipu_duplicate_unit_classification_fills_other_slot() {
    // 防御性：两条都标成 5 小时窗（上游异常）时，第一条占 five_hour，
    // 第二条降级走兜底填入 weekly，保证不丢数据也不 panic。
    let data = json!({
        "limits": [
            { "type": "TOKENS_LIMIT", "unit": 3, "number": 5, "percentage": 10.0, "nextResetTime": 1_000_000_000_000_i64 },
            { "type": "TOKENS_LIMIT", "unit": 3, "number": 5, "percentage": 20.0, "nextResetTime": 2_000_000_000_000_i64 }
        ]
    });
    let tiers = parse_zhipu_token_tiers(&data);
    assert_eq!(tiers.len(), 2);
    assert_eq!(tiers[0].name, TIER_FIVE_HOUR);
    assert_eq!(tiers[0].utilization, 10.0);
    assert_eq!(tiers[1].name, TIER_WEEKLY_LIMIT);
    assert_eq!(tiers[1].utilization, 20.0);
}

#[test]
fn zhipu_more_than_two_token_limits_keeps_first_two() {
    // 防御性：智谱当前最多两条 TOKENS_LIMIT，若上游意外增加第三条应被丢弃，避免命名空缺。
    let data = json!({
        "limits": [
            { "type": "TOKENS_LIMIT", "percentage": 1.0, "nextResetTime": 1_000_000_000_000_i64 },
            { "type": "TOKENS_LIMIT", "percentage": 2.0, "nextResetTime": 2_000_000_000_000_i64 },
            { "type": "TOKENS_LIMIT", "percentage": 3.0, "nextResetTime": 3_000_000_000_000_i64 }
        ]
    });
    let tiers = parse_zhipu_token_tiers(&data);
    assert_eq!(tiers.len(), 2);
    assert_eq!(tiers[0].name, TIER_FIVE_HOUR);
    assert_eq!(tiers[1].name, TIER_WEEKLY_LIMIT);
}

// ── MiniMax ──

#[test]
fn minimax_general_two_tiers_from_remaining_percent() {
    // 主路径:general 桶 5h 剩 98% / weekly 剩 95% → 已用 2% / 5%
    let body = json!({
        "model_remains": [
            {
                "model_name": "general",
                "current_interval_remaining_percent": 98.0,
                "current_weekly_remaining_percent": 95.0,
                "current_interval_status": 1,
                "current_weekly_status": 1,
                "end_time": 1_780_329_600_000_i64,
                "weekly_end_time": 1_780_848_000_000_i64
            },
            {
                "model_name": "video",
                "current_interval_remaining_percent": 100.0,
                "current_weekly_remaining_percent": 100.0
            }
        ],
        "base_resp": { "status_code": 0, "status_msg": "success" }
    });
    let tiers = parse_minimax_tiers(&body);
    assert_eq!(tiers.len(), 2);
    assert_eq!(tiers[0].name, TIER_FIVE_HOUR);
    assert_eq!(tiers[0].utilization, 2.0);
    assert!(tiers[0].resets_at.is_some());
    assert_eq!(tiers[1].name, TIER_WEEKLY_LIMIT);
    assert_eq!(tiers[1].utilization, 5.0);
    assert!(tiers[1].resets_at.is_some());
}

#[test]
fn minimax_skips_video_and_finds_general_in_any_position() {
    // 防御性:即使 video 排在数组前面,general 排在后面,仍应被定位到。
    let body = json!({
        "model_remains": [
            {
                "model_name": "video",
                "current_interval_remaining_percent": 50.0,
                "current_weekly_remaining_percent": 50.0
            },
            {
                "model_name": "general",
                "current_interval_remaining_percent": 80.0,
                "current_weekly_remaining_percent": 70.0,
                "current_interval_status": 1,
                "current_weekly_status": 1
            }
        ]
    });
    let tiers = parse_minimax_tiers(&body);
    assert_eq!(tiers.len(), 2);
    // 取的是 general 桶,不是 video(20%/30% 而非 50%/50%)
    assert_eq!(tiers[0].utilization, 20.0);
    assert_eq!(tiers[1].utilization, 30.0);
}

#[test]
fn minimax_missing_general_returns_empty() {
    // model_remains 只有 video / 空 / 缺字段 → 不应崩溃,tiers 为空
    let body = json!({
        "model_remains": [
            {
                "model_name": "video",
                "current_interval_remaining_percent": 100.0,
                "current_weekly_remaining_percent": 100.0
            }
        ]
    });
    assert!(parse_minimax_tiers(&body).is_empty());

    let body_empty: serde_json::Value = json!({ "model_remains": [] });
    assert!(parse_minimax_tiers(&body_empty).is_empty());

    let body_no_field = json!({});
    assert!(parse_minimax_tiers(&body_no_field).is_empty());
}

#[test]
fn minimax_missing_percent_fields_skips_tier() {
    // 字段缺失时只跳过对应桶,另一边仍能展示
    let body = json!({
        "model_remains": [{
            "model_name": "general",
            "current_interval_remaining_percent": 60.0,
            "current_weekly_status": 1
            // 缺 current_weekly_remaining_percent
        }]
    });
    let tiers = parse_minimax_tiers(&body);
    assert_eq!(tiers.len(), 1);
    assert_eq!(tiers[0].name, TIER_FIVE_HOUR);
    assert_eq!(tiers[0].utilization, 40.0);
}

#[test]
fn minimax_weekly_status_3_skips_weekly_tier() {
    // 无周限额套餐:current_weekly_status=3,remaining_percent 恒为 100,
    // 不应推 weekly_limit tier(否则会显示"0% 已用"的假周桶)
    let body = json!({
        "model_remains": [
            {
                "model_name": "general",
                "start_time": 1_780_347_600_000_i64,
                "end_time": 1_780_365_600_000_i64,
                "remains_time": 4_161_372_i64,
                "current_interval_remaining_percent": 99,
                "current_interval_status": 1,
                "current_weekly_total_count": 0,
                "current_weekly_usage_count": 0,
                "weekly_start_time": 1_780_243_200_000_i64,
                "weekly_end_time": 1_780_848_000_000_i64,
                "weekly_remains_time": 486_561_372_i64,
                "current_weekly_status": 3,
                "current_weekly_remaining_percent": 100
            },
            {
                "model_name": "video",
                "current_interval_remaining_percent": 100,
                "current_weekly_status": 3,
                "current_weekly_remaining_percent": 100
            }
        ],
        "base_resp": { "status_code": 0, "status_msg": "success" }
    });
    let tiers = parse_minimax_tiers(&body);
    assert_eq!(tiers.len(), 1);
    assert_eq!(tiers[0].name, TIER_FIVE_HOUR);
    assert_eq!(tiers[0].utilization, 1.0);
    assert!(tiers[0].resets_at.is_some());
}

#[test]
fn minimax_weekly_status_2_keeps_exhausted_weekly_tier() {
    // status=2:周额度已耗尽(实测 remaining_percent=0,官方控制台显示
    // 红条并按周限额限流),周桶照常展示成已用完,不能跳过
    let body = json!({
        "model_remains": [{
            "model_name": "general",
            "current_interval_remaining_percent": 80.0,
            "current_weekly_remaining_percent": 0.0,
            "current_weekly_status": 2
        }]
    });
    let tiers = parse_minimax_tiers(&body);
    assert_eq!(tiers.len(), 2);
    assert_eq!(tiers[0].name, TIER_FIVE_HOUR);
    assert_eq!(tiers[0].utilization, 20.0);
    assert_eq!(tiers[1].name, TIER_WEEKLY_LIMIT);
    assert_eq!(tiers[1].utilization, 100.0);
}

#[test]
fn zhipu_quota_base_picks_endpoint_by_url() {
    for (case, base_url, expected) in [
        (
            "zhipu_quota_base_routes_bigmodel_url_to_cn_endpoint",
            "https://open.bigmodel.cn/api/paas/v4",
            "https://open.bigmodel.cn",
        ),
        (
            "zhipu_quota_base_routes_z_ai_url_to_en_endpoint",
            "https://api.z.ai/api/paas/v4",
            "https://api.z.ai",
        ),
        // 没有明显 Zhipu 域名特征时,默认走国际站(更通用的入口)
        (
            "zhipu_quota_base_defaults_to_en_for_unknown_url",
            "https://example.com/zhipu",
            "https://api.z.ai",
        ),
    ] {
        assert_eq!(zhipu_quota_base(base_url), expected, "{case}");
    }
}

#[test]
fn zhipu_quota_base_routes_uppercase_cn_url_to_cn_endpoint() {
    // 大小写不敏感:与 detect_provider 保持一致的约定,避免大写 preset URL 静默路由到国际站
    assert_eq!(
        zhipu_quota_base("HTTPS://OPEN.BIGMODEL.CN/api/paas/v4"),
        "https://open.bigmodel.cn"
    );
    assert_eq!(
        zhipu_quota_base("https://Open.BigModel.cn/api/paas/v4"),
        "https://open.bigmodel.cn"
    );
}

// ── 火山方舟 Agent Plan / Coding Plan ──

#[test]
fn volcengine_afp_three_windows_from_official_example() {
    // 官方文档 GetAFPUsage 返回示例（逐字）：5h 25% / weekly 30% / monthly
    // 42.525%；AFPDaily 被控制台隐藏，应跳过。
    let result = json!({
        "PlanType": "Large",
        "AFPFiveHour": { "Quota": 50.0,   "Used": 12.5,  "SubscribeTime": 1778788800000_i64, "ResetTime": 1778806800000_i64 },
        "AFPDaily":    { "Quota": 100.0,  "Used": 22.5,  "SubscribeTime": 1778716800000_i64, "ResetTime": 1778803200000_i64 },
        "AFPWeekly":   { "Quota": 500.0,  "Used": 150.0, "SubscribeTime": 1778457600000_i64, "ResetTime": 1779062400000_i64 },
        "AFPMonthly":  { "Quota": 2000.0, "Used": 850.5, "SubscribeTime": 1777939200000_i64, "ResetTime": 1780531200000_i64 }
    });
    let tiers = parse_afp_tiers(&result);
    assert_eq!(tiers.len(), 3, "daily 应被跳过，只剩 5h/周/月");
    assert_eq!(tiers[0].name, TIER_FIVE_HOUR);
    assert!((tiers[0].utilization - 25.0).abs() < 1e-9);
    assert!(tiers[0].resets_at.is_some());
    assert_eq!(tiers[1].name, TIER_WEEKLY_LIMIT);
    assert!((tiers[1].utilization - 30.0).abs() < 1e-9);
    assert_eq!(tiers[2].name, TIER_MONTHLY);
    assert!((tiers[2].utilization - 42.525).abs() < 1e-9);
    assert!(tiers[2].resets_at.is_some());
}

#[test]
fn volcengine_afp_zero_quota_windows_treated_as_unbound() {
    // 已鉴权但无 Agent Plan：窗口 Quota=0 → 空结果，调用方据此回落 Coding Plan。
    let result = json!({
        "PlanType": "",
        "AFPFiveHour": { "Quota": 0.0, "Used": 0.0 },
        "AFPWeekly":   { "Quota": 0.0, "Used": 0.0 },
        "AFPMonthly":  { "Quota": 0.0, "Used": 0.0 }
    });
    assert!(parse_afp_tiers(&result).is_empty());
}

#[test]
fn volcengine_afp_partial_windows_only_subscribed_ones() {
    // 仅 5h 窗口有额度（缺周/月）→ 只产出一个 tier。
    let result = json!({
        "AFPFiveHour": { "Quota": 40.0, "Used": 10.0, "ResetTime": 1778806800000_i64 },
        "AFPWeekly":   { "Quota": 0.0,  "Used": 0.0 }
    });
    let tiers = parse_afp_tiers(&result);
    assert_eq!(tiers.len(), 1);
    assert_eq!(tiers[0].name, TIER_FIVE_HOUR);
    assert!((tiers[0].utilization - 25.0).abs() < 1e-9);
}

#[test]
fn volcengine_coding_plan_real_response_levels() {
    // 真实 GetCodingPlanUsage 响应（用户实测 2026-06-21）：字段名是 `Level`（非 `Type`），
    // 仅百分比，秒级 ResetTimestamp；session 无活跃窗口回 -1 → 无重置时间。
    let result = json!({
        "Status": "Running",
        "UpdateTimestamp": 1782053286_i64,
        "QuotaUsage": [
            { "Level": "session", "Percent": 0.0,      "ResetTimestamp": -1_i64 },
            { "Level": "weekly",  "Percent": 1.672568, "ResetTimestamp": 1782057600_i64 },
            { "Level": "monthly", "Percent": 0.836284, "ResetTimestamp": 1784303999_i64 }
        ]
    });
    let tiers = parse_coding_plan_tiers(&result);
    assert_eq!(tiers.len(), 3);
    assert_eq!(tiers[0].name, TIER_FIVE_HOUR);
    assert!((tiers[0].utilization - 0.0).abs() < 1e-9);
    assert!(
        tiers[0].resets_at.is_none(),
        "session ResetTimestamp=-1 应无重置时间"
    );
    assert_eq!(tiers[1].name, TIER_WEEKLY_LIMIT);
    assert!((tiers[1].utilization - 1.672568).abs() < 1e-6);
    assert!(tiers[1].resets_at.is_some());
    assert_eq!(tiers[2].name, TIER_MONTHLY);
    assert!((tiers[2].utilization - 0.836284).abs() < 1e-6);
}

#[test]
fn volcengine_coding_plan_unknown_window_skipped_and_missing_array_empty() {
    let result = json!({
        "QuotaUsage": [
            { "Level": "daily", "Percent": 9.0 },
            { "Level": "weekly", "Percent": 20.0 }
        ]
    });
    let tiers = parse_coding_plan_tiers(&result);
    assert_eq!(tiers.len(), 1, "未知 daily 窗口跳过");
    assert_eq!(tiers[0].name, TIER_WEEKLY_LIMIT);

    assert!(parse_coding_plan_tiers(&json!({})).is_empty());
}

#[test]
fn volcengine_plan_follows_base_url_path() {
    // #6070：两个套餐共用 AK/SK，查哪个只能看卡片地址。
    for url in [
        "https://ark.cn-beijing.volces.com/api/plan",
        "https://ark.cn-beijing.volces.com/api/plan/v3",
        "https://ark.cn-beijing.volces.com/api/plan/",
    ] {
        assert_eq!(volcengine_plan(url), Some(VolcenginePlan::Agent), "{url}");
    }
    for url in [
        "https://ark.cn-beijing.volces.com/api/coding",
        "https://ark.cn-beijing.volces.com/api/coding/v3",
        "https://ark.cn-shanghai.volces.com/api/coding/",
    ] {
        assert_eq!(volcengine_plan(url), Some(VolcenginePlan::Coding), "{url}");
    }
    assert_eq!(
        volcengine_plan("https://ark.cn-beijing.volces.com/api/v3"),
        None
    );
}

#[test]
fn volcengine_region_derivation() {
    assert_eq!(
        volcengine_region("https://ark.cn-beijing.volces.com/api/coding"),
        "cn-beijing"
    );
    // 其他 region 的数据面域名按段提取。
    assert_eq!(
        volcengine_region("https://ark.cn-shanghai.volces.com/api/coding/v3"),
        "cn-shanghai"
    );
    // 无可识别 region 段时回落默认 cn-beijing。
    assert_eq!(
        volcengine_region("https://example.com/api/coding"),
        "cn-beijing"
    );
}

#[test]
fn volcengine_canonical_query_is_sorted_and_encoded() {
    // 按 key 字母序：Action < Region < Version；值含 `-` 属 unreserved，不编码。
    assert_eq!(
        volcengine_canonical_query("GetAFPUsage", "cn-beijing"),
        "Action=GetAFPUsage&Region=cn-beijing&Version=2024-01-01"
    );
}

#[test]
fn volcengine_sign_structure_and_determinism() {
    // 没有服务端金标准向量时，锁定签名的结构契约 + 确定性（足以抓住 header 顺序、
    // scope 后缀、algorithm 前缀、空 body hash 等实现错误）。真实正确性靠用户实测。
    let now = chrono::DateTime::parse_from_rfc3339("2024-06-21T00:00:00Z")
        .unwrap()
        .with_timezone(&chrono::Utc);
    let region = "cn-beijing";
    let query = volcengine_canonical_query("GetAFPUsage", region);
    let (auth, x_date, x_content) =
        volcengine_sign("AKLTtest", "secretkey", region, &query, b"", now);

    // 空 body 的 SHA-256（固定值），证明走的是空 body。
    assert_eq!(
        x_content,
        "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
    );
    // X-Date 形如 20240621T000000Z。
    assert_eq!(x_date, "20240621T000000Z");
    // Authorization 结构：算法无 AWS4 前缀、scope 结尾 ark/request、固定 SignedHeaders。
    assert!(
        auth.starts_with("HMAC-SHA256 Credential=AKLTtest/20240621/cn-beijing/ark/request,"),
        "unexpected credential/scope: {auth}"
    );
    assert!(
        auth.contains("SignedHeaders=host;x-date;x-content-sha256;content-type,"),
        "unexpected signed headers: {auth}"
    );
    // Signature 是 64 位十六进制。
    let sig = auth.rsplit("Signature=").next().unwrap();
    assert_eq!(sig.len(), 64);
    assert!(sig.bytes().all(|b| b.is_ascii_hexdigit()));

    // 确定性：同输入同输出。
    let (auth2, _, _) = volcengine_sign("AKLTtest", "secretkey", region, &query, b"", now);
    assert_eq!(auth, auth2);
}

#[test]
fn volcengine_auth_error_code_detection_and_extraction() {
    assert!(volcengine_is_auth_error_code("AccessDenied"));
    assert!(volcengine_is_auth_error_code("SignatureDoesNotMatch"));
    assert!(volcengine_is_auth_error_code("InvalidAuthorization"));
    assert!(volcengine_is_auth_error_code("Unauthorized"));
    assert!(!volcengine_is_auth_error_code("InvalidParameter.Action"));
    assert!(!volcengine_is_auth_error_code("InternalError"));

    // ResponseMetadata.Error 抽取
    let body = json!({
        "ResponseMetadata": { "RequestId": "x", "Error": { "Code": "AccessDenied", "Message": "no permission" } }
    });
    let (code, msg) = volcengine_response_error(&body).expect("应抽到 Error");
    assert_eq!(code, "AccessDenied");
    assert_eq!(msg, "no permission");

    // 无 Error 时返回 None
    let ok_body = json!({ "ResponseMetadata": { "RequestId": "x" }, "Result": {} });
    assert!(volcengine_response_error(&ok_body).is_none());
}

// ── 传输层错误通道语义：瞬时 → Err（前端 reject/retry），确定性 → Ok(success:false) ──
//
// ZenMux 直接请求 base_url，用本地 listener 驱动它的真实 HTTP
// 路径，锁定 send 失败 / 读体中断 / 4xx / 非法 JSON 各自落在哪条通道。
// balance / subscription 服务与本文件共用同一折叠模式，这里的用例同时充当
// 三个服务的语义回归锚。

use super::{get_coding_plan_quota, query_zenmux};
use std::io::{Read, Write};

/// 测试进程内可能有其他用例临时 set_var HTTP_PROXY（http_client 的
/// loopback 检测测试），NO_PROXY 保证本地回环请求始终直连。
fn ensure_no_proxy_for_loopback() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        std::env::set_var("NO_PROXY", "127.0.0.1,localhost");
        std::env::set_var("no_proxy", "127.0.0.1,localhost");
    });
}

/// 起一个只服务一次连接的本地 HTTP server。`response=None` 表示读完请求
/// 直接断开（模拟响应前连接中断）。返回它的 base_url。
fn spawn_once_server(response: Option<String>) -> (String, std::thread::JoinHandle<()>) {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind local listener");
    let port = listener.local_addr().expect("local addr").port();
    let handle = std::thread::spawn(move || {
        if let Ok((mut stream, _)) = listener.accept() {
            let mut buf = [0u8; 2048];
            let _ = stream.read(&mut buf);
            if let Some(resp) = response {
                let _ = stream.write_all(resp.as_bytes());
                let _ = stream.flush();
            }
        }
    });
    (format!("http://127.0.0.1:{port}"), handle)
}

fn http_response(status_line: &str, body: &str) -> String {
    format!(
            "HTTP/1.1 {status_line}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
            body.len()
        )
}

/// 起一个本地 HTTP server，按顺序返回 responses，并记录每次请求的 path。
fn spawn_sequence_server(
    responses: Vec<Option<String>>,
) -> (
    String,
    std::sync::Arc<std::sync::Mutex<Vec<String>>>,
    std::thread::JoinHandle<()>,
) {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind local listener");
    let port = listener.local_addr().expect("local addr").port();
    let captured_paths = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let captured_paths_clone = captured_paths.clone();
    let handle = std::thread::spawn(move || {
        for response in responses {
            if let Ok((mut stream, _)) = listener.accept() {
                let mut buf = [0u8; 2048];
                let _ = stream.read(&mut buf);
                let text = String::from_utf8_lossy(&buf).to_string();
                let path = text
                    .lines()
                    .next()
                    .and_then(|line| line.split_whitespace().nth(1))
                    .map(|path| path.to_string())
                    .unwrap_or_default();
                captured_paths_clone.lock().unwrap().push(path);
                if let Some(response) = response {
                    let _ = stream.write_all(response.as_bytes());
                    let _ = stream.flush();
                }
            }
        }
    });
    (format!("http://127.0.0.1:{port}"), captured_paths, handle)
}

#[tokio::test]
async fn transient_connection_refused_returns_err() {
    ensure_no_proxy_for_loopback();
    // 绑定后立刻释放端口 → 连接被拒（send 失败）
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
    let port = listener.local_addr().expect("local addr").port();
    drop(listener);

    let result = query_zenmux(&format!("http://127.0.0.1:{port}"), "k").await;
    let err = result.expect_err("send 失败必须走 Err 通道（瞬时，前端 reject 后重试）");
    assert!(err.contains("Network error"), "err={err}");
}

#[tokio::test]
async fn transient_connection_closed_before_response_returns_err() {
    ensure_no_proxy_for_loopback();
    let (base_url, handle) = spawn_once_server(None);

    let result = query_zenmux(&base_url, "k").await;
    let err = result.expect_err("响应前连接中断必须走 Err 通道（瞬时）");
    assert!(err.contains("Network error"), "err={err}");
    handle.join().expect("server thread");
}

#[tokio::test]
async fn transient_truncated_body_returns_err() {
    ensure_no_proxy_for_loopback();
    // 声明 content-length: 100 但只写一小段就断开 → 读体中断。
    // 锁定 bytes() 先于解析：这类失败必须走 Err（瞬时），不能因 reqwest 把
    // 读体错误包成 decode 而被误判成确定性的 "Failed to parse response"。
    let (base_url, handle) = spawn_once_server(Some(
        "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: 100\r\n\r\npartial"
            .to_string(),
    ));

    let result = query_zenmux(&base_url, "k").await;
    let err = result.expect_err("读体中断必须走 Err 通道（瞬时，前端 reject 后重试）");
    assert!(err.contains("Failed to read response"), "err={err}");
    handle.join().expect("server thread");
}

#[tokio::test]
async fn deterministic_http_401_stays_ok_with_auth_error() {
    ensure_no_proxy_for_loopback();
    let (base_url, handle) = spawn_once_server(Some(http_response("401 Unauthorized", "{}")));

    let quota = query_zenmux(&base_url, "k")
        .await
        .expect("鉴权失败是确定性失败，必须保持 Ok(success:false) 展示文案");
    assert!(!quota.success);
    assert!(matches!(quota.credential_status, CredentialStatus::Expired));
    let err = quota.error.expect("应有错误文案");
    assert!(err.contains("Authentication failed (HTTP 401"), "err={err}");
    handle.join().expect("server thread");
}

#[tokio::test]
async fn deterministic_http_429_stays_ok_with_status_in_error() {
    ensure_no_proxy_for_loopback();
    let (base_url, handle) =
        spawn_once_server(Some(http_response("429 Too Many Requests", "slow down")));

    let quota = query_zenmux(&base_url, "k")
        .await
        .expect("非 2xx 保持 Ok(success:false)，状态码留在文案里交前端分类");
    assert!(!quota.success);
    // 前端 isTransientUsageError 靠 /http\s+(\d{3})/ 提取状态码把 429 归瞬时，
    // 文案格式是跨层契约，勿改。
    let err = quota.error.expect("应有错误文案");
    assert!(err.contains("HTTP 429"), "err={err}");
    handle.join().expect("server thread");
}

#[tokio::test]
async fn deterministic_invalid_json_body_stays_ok_with_parse_error() {
    ensure_no_proxy_for_loopback();
    // 完整读到响应体但不是 JSON → is_decode → 确定性解析失败
    let (base_url, handle) = spawn_once_server(Some(http_response("200 OK", "not-json")));

    let quota = query_zenmux(&base_url, "k")
        .await
        .expect("完整但非法的响应体是确定性失败，必须保持 Ok(success:false)");
    assert!(!quota.success);
    let err = quota.error.expect("应有错误文案");
    assert!(err.contains("Failed to parse response"), "err={err}");
    handle.join().expect("server thread");
}

// ── 智谱团队套餐（Team Plan）──

/// 起一个只服务一次连接的本地 HTTP server，捕获原始请求文本（请求行 + 头），
/// 用于断言 team 查询发出的 URL query 与组织/项目请求头。`response=None` 时只捕获不回包。
fn spawn_request_capturing_server(
    response: Option<String>,
) -> (
    String,
    std::sync::Arc<std::sync::Mutex<Option<String>>>,
    std::thread::JoinHandle<()>,
) {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind local listener");
    let port = listener.local_addr().expect("local addr").port();
    let captured = std::sync::Arc::new(std::sync::Mutex::new(None::<String>));
    let captured_clone = captured.clone();
    let handle = std::thread::spawn(move || {
        if let Ok((mut stream, _)) = listener.accept() {
            let mut buf: Vec<u8> = Vec::new();
            let mut tmp = [0u8; 4096];
            // GET 无 body，读到 header 末尾（\r\n\r\n）即可
            while !buf.windows(4).any(|w| w == b"\r\n\r\n") {
                match stream.read(&mut tmp) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        buf.extend_from_slice(&tmp[..n]);
                        if buf.len() > 16 * 1024 {
                            break;
                        }
                    }
                }
            }
            *captured_clone.lock().unwrap() = Some(String::from_utf8_lossy(&buf).into_owned());
            if let Some(resp) = response {
                let _ = stream.write_all(resp.as_bytes());
                let _ = stream.flush();
            }
        }
    });
    (format!("http://127.0.0.1:{port}/team"), captured, handle)
}

#[tokio::test]
async fn zhipu_team_missing_creds_returns_not_found() {
    // 团队版必需 api_key + 组织 ID + 项目 ID，缺任一在触网前返回 NotFound（不联网）。
    let cases: [(&str, Option<&str>, Option<&str>); 3] = [
        ("key", Some("org"), None),        // 缺 project
        ("key", None, Some("proj")),       // 缺 organization
        ("  ", Some("org"), Some("proj")), // 空 api_key
    ];
    for (api_key, org, project) in cases {
        let q = get_coding_plan_quota(
            "https://open.bigmodel.cn/api/coding",
            api_key,
            None,
            None,
            Some("zhipu_team"),
            org,
            project,
        )
        .await
        .expect("凭据缺失是确定性失败，保持 Ok(success:false)");
        assert!(!q.success, "应失败: api_key={api_key:?}");
        assert!(
            matches!(q.credential_status, CredentialStatus::NotFound),
            "应为 NotFound: api_key={api_key:?}"
        );
    }

    // 标识大小写不敏感（eq_ignore_ascii_case），大写仍命中 team 分支并返回引导文案。
    let msg = get_coding_plan_quota(
        "https://open.bigmodel.cn/api/coding",
        "key",
        None,
        None,
        Some("Zhipu_Team"),
        None,
        None,
    )
    .await
    .expect("ok")
    .error
    .expect("应有错误文案");
    assert!(
        msg.contains("API key + organization ID + project ID"),
        "err={msg}"
    );
}

#[tokio::test]
async fn zhipu_team_request_carries_type2_and_org_project_headers() {
    ensure_no_proxy_for_loopback();
    // 响应 shape 与个人版一致：两条 TOKENS_LIMIT（unit 3/6）→ five_hour + weekly。
    let body = serde_json::json!({
        "success": true,
        "data": {
            "level": "max",
            "limits": [
                { "type": "TOKENS_LIMIT", "unit": 3, "number": 5, "percentage": 26.0 },
                { "type": "TOKENS_LIMIT", "unit": 6, "number": 1, "percentage": 5.0 }
            ]
        }
    });
    let body_str = body.to_string();
    let resp = format!(
            "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body_str}",
            body_str.len()
        );
    let (base, captured, handle) = spawn_request_capturing_server(Some(resp));

    let quota = query_zhipu_team_at(&base, "team-key", "org-xxx", "proj_xxx")
        .await
        .expect("2xx + 合法 body 应成功");
    handle.join().expect("server thread");

    // 请求形状契约（与 token-monitor zaiTeamLimits 对齐）：
    // 同路径加 ?type=2 + bigmodel-organization / bigmodel-project 头 + 鉴权头。
    // reqwest/hyper 发头会小写化，故整体转小写做包含匹配。
    let raw = captured.lock().unwrap().clone().expect("应捕获到请求");
    let raw_lc = raw.to_lowercase();
    assert!(raw_lc.contains("/team?type=2"), "缺 ?type=2: {raw}");
    assert!(
        raw_lc.contains("bigmodel-organization: org-xxx"),
        "缺组织头: {raw}"
    );
    assert!(
        raw_lc.contains("bigmodel-project: proj_xxx"),
        "缺项目头: {raw}"
    );
    assert!(
        raw_lc.contains("authorization: team-key"),
        "缺鉴权头: {raw}"
    );

    // 解析复用个人版 zhipu_quota_from_body / parse_zhipu_token_tiers。
    assert!(quota.success);
    assert_eq!(quota.tiers.len(), 2);
    assert_eq!(quota.tiers[0].name, TIER_FIVE_HOUR);
    assert_eq!(quota.tiers[0].utilization, 26.0);
    assert_eq!(quota.tiers[1].name, TIER_WEEKLY_LIMIT);
    assert_eq!(quota.tiers[1].utilization, 5.0);
}

// ── 智谱个人版：没有套餐单独返回，交给用量入口改查余额（#8465）──

/// 2026-10-18 国内站无套餐按量 Key 实测原文。
const ZHIPU_NO_PLAN_BODY: &str =
    r#"{"code":500,"msg":"当前用户不存在coding plan","success":false}"#;

#[test]
fn zhipu_no_plan_body_is_told_apart_from_other_errors() {
    let no_plan: serde_json::Value = serde_json::from_str(ZHIPU_NO_PLAN_BODY).unwrap();
    match zhipu_outcome_from_body(&no_plan) {
        CodingPlanOutcome::ZhipuNoPlan(quota) => {
            // 不回落的调用方（弹窗测试）拿到的仍是原来的失败文案
            assert!(!quota.success);
            assert!(quota.error.unwrap().contains("coding plan"));
        }
        CodingPlanOutcome::Quota(_) => panic!("无套餐应单独返回"),
    }

    for body in [
        json!({ "code": 500, "msg": "The current user does not have a coding plan", "success": false }),
        json!({ "code": 500, "msg": "Coding Plan not exist", "success": false }),
    ] {
        assert!(
            matches!(
                zhipu_outcome_from_body(&body),
                CodingPlanOutcome::ZhipuNoPlan(_)
            ),
            "{body}"
        );
    }

    // 其他业务错误、提到套餐但不是「没有」、success 不是 false 都不算没套餐
    for body in [
        json!({ "code": 1001, "msg": "令牌已过期或验证不正确", "success": false }),
        json!({ "code": 500, "msg": "coding plan 查询超时", "success": false }),
        json!({ "code": 500, "msg": "当前用户不存在coding plan" }),
        json!({ "success": true, "data": { "limits": [] } }),
    ] {
        assert!(
            matches!(zhipu_outcome_from_body(&body), CodingPlanOutcome::Quota(_)),
            "{body}"
        );
    }
}

#[tokio::test]
async fn zhipu_personal_query_routes_plan_no_plan_and_auth_failure() {
    ensure_no_proxy_for_loopback();

    // 有套餐 → 套餐档位
    let plan_body = json!({
        "success": true,
        "data": {
            "level": "pro",
            "limits": [{ "type": "TOKENS_LIMIT", "unit": 3, "number": 5, "percentage": 12.0 }]
        }
    })
    .to_string();
    let (base, handle) = spawn_once_server(Some(http_response("200 OK", &plan_body)));
    let outcome = query_zhipu_at(&base, "key").await.expect("ok");
    handle.join().unwrap();
    let CodingPlanOutcome::Quota(quota) = outcome else {
        panic!("有套餐不应回落余额");
    };
    assert!(quota.success);
    assert_eq!(quota.tiers[0].name, TIER_FIVE_HOUR);
    assert_eq!(quota.tiers[0].utilization, 12.0);

    // 没有套餐（HTTP 200 + 业务错误）→ ZhipuNoPlan
    let (base, handle) = spawn_once_server(Some(http_response("200 OK", ZHIPU_NO_PLAN_BODY)));
    let outcome = query_zhipu_at(&base, "key").await.expect("ok");
    handle.join().unwrap();
    assert!(matches!(outcome, CodingPlanOutcome::ZhipuNoPlan(_)));

    // Key 无效 → 仍报鉴权失败，不回落余额
    let (base, handle) = spawn_once_server(Some(http_response(
        "401 Unauthorized",
        r#"{"error":{"code":"1000","message":"身份验证失败。"}}"#,
    )));
    let outcome = query_zhipu_at(&base, "bad").await.expect("ok");
    handle.join().unwrap();
    let CodingPlanOutcome::Quota(quota) = outcome else {
        panic!("鉴权失败不应回落余额");
    };
    assert!(!quota.success);
    assert!(matches!(quota.credential_status, CredentialStatus::Expired));
    assert!(quota.error.unwrap().contains("Authentication failed"));
}

/// 套餐地址按 host 认（含子域、端口、末尾的点），有路径要求的再看紧跟的路径；
/// 中转站路径或查询串里出现的套餐域名不算。
#[test]
fn coding_plan_is_detected_by_host_and_path() {
    for (url, expected) in [
        ("https://api.kimi.com/coding/v1", Some("kimi")),
        ("https://api.kimi.com:443/coding/v1", Some("kimi")),
        ("https://api.kimi.com./coding/v1", Some("kimi")),
        ("https://api.kimi.com/v1", None),
        ("https://relay.example.com/api.kimi.com/coding/v1", None),
        ("https://www.bigmodel.cn/api/anthropic", Some("zhipu")),
        (
            "https://relay.example.com/v1?upstream=https://open.bigmodel.cn",
            None,
        ),
        ("https://api.z.ai.relay.example.com/api/anthropic", None),
        ("https://zenmux.ai/api/anthropic", Some("zenmux")),
        ("https://zenmux.example.com/api", None),
        ("https://opencode.ai:8443/zen/go/v1", Some("opencode_go")),
        ("https://relay.example.com/opencode.ai/zen/go/v1", None),
        (
            "https://api.commandcode.ai/provider?x=1",
            Some("command_code"),
        ),
        (
            "https://relay.example.com/api.commandcode.ai/provider",
            None,
        ),
        (
            "https://ark.cn-beijing.volces.com./api/plan/v3",
            Some("volcengine"),
        ),
        (
            "https://relay.example.com/ark.cn-beijing.volces.com/api/coding",
            None,
        ),
    ] {
        assert_eq!(detect_provider_id(url), expected, "{url}");
    }
    assert_eq!(
        zhipu_quota_base("https://relay.example.com/open.bigmodel.cn/api"),
        "https://api.z.ai"
    );
}
