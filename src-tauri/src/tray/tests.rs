use super::*;
use crate::provider::{UsageData, UsageResult};
use crate::services::quota::{CopilotQuota, QuotaRaw};
use crate::services::subscription::{
    CredentialStatus, QuotaTier, SubscriptionQuota, TIER_FIVE_HOUR, TIER_GEMINI_FLASH,
    TIER_GEMINI_FLASH_LITE, TIER_GEMINI_PRO, TIER_MONTHLY, TIER_SEVEN_DAY, TIER_SEVEN_DAY_FABLE,
    TIER_SEVEN_DAY_OPUS, TIER_SEVEN_DAY_SONNET, TIER_THIRTY_DAY, TIER_WEEKLY_LIMIT,
};

fn en() -> TrayTexts {
    TrayTexts::from_language("en")
}

fn zh() -> TrayTexts {
    TrayTexts::from_language("zh")
}

fn now() -> chrono::DateTime<chrono::Local> {
    chrono::Local::now()
}

/// 授权中心里一个账号都没有时，这张卡在托盘上的来源键。
fn resolved_key(app: &AppType, provider: &Provider) -> Option<QuotaSourceKey> {
    tray_usage_key(app, provider, &QuotaRuntime::default())
}

fn usage_view(
    quota_store: &QuotaStore,
    texts: &TrayTexts,
    app: &AppType,
    provider: &Provider,
    provider_id: &str,
) -> Option<QuotaView> {
    super::usage_view(
        quota_store,
        texts,
        app,
        provider,
        provider_id,
        &QuotaRuntime::default(),
    )
}

fn account_key(service: QuotaAccountService, id: &str) -> QuotaSourceKey {
    QuotaSourceKey::account(service, id)
}

#[test]
fn an_unreadable_provider_is_left_out_of_the_tray_instead_of_breaking_it() {
    use std::sync::Arc;
    let state = AppState::new(Arc::new(crate::database::Database::memory().unwrap()));
    for id in ["good", "broken"] {
        let provider = crate::provider::Provider::with_id(
            id.into(),
            id.into(),
            serde_json::json!({"env": {}}),
            None,
        );
        state.db.save_provider(&AppType::Codex, &provider).unwrap();
    }
    state
        .db
        .conn
        .lock()
        .unwrap()
        .execute(
            "UPDATE providers SET meta = '{' WHERE app_type = 'codex' AND id = 'broken'",
            [],
        )
        .unwrap();

    let snapshot = collect_app_snapshot(
        &state,
        &en(),
        &crate::settings::AppSettings::default(),
        &AppType::Codex,
        None,
        &[],
        &TrayAccountLabels::default(),
    )
    .expect("the tray still builds");
    let ids: Vec<&str> = snapshot.providers.iter().map(|p| p.id.as_str()).collect();
    assert_eq!(ids, ["good"]);
}

#[test]
#[serial_test::serial]
fn the_tray_still_builds_when_the_provider_in_use_is_unreadable() {
    use std::sync::Arc;
    let home = tempfile::tempdir().unwrap();
    let _env = crate::test_support::EnvVars::new()
        .set("CC_SWITCH_TEST_HOME", home.path())
        .set("HOME", home.path());
    crate::settings::reload_settings().unwrap();
    let state = AppState::new(Arc::new(crate::database::Database::memory().unwrap()));
    for id in ["good", "broken"] {
        let provider = crate::provider::Provider::with_id(
            id.into(),
            id.into(),
            serde_json::json!({"env": {}}),
            None,
        );
        state.db.save_provider(&AppType::Codex, &provider).unwrap();
    }
    state
        .db
        .conn
        .lock()
        .unwrap()
        .execute(
            "UPDATE providers SET meta = '{' WHERE app_type = 'codex' AND id = 'broken'",
            [],
        )
        .unwrap();
    let snapshot = || {
        collect_app_snapshot(
            &state,
            &en(),
            &crate::settings::AppSettings::default(),
            &AppType::Codex,
            None,
            &[],
            &TrayAccountLabels::default(),
        )
        .expect("the tray still builds")
    };

    // 直连指针指着读不出来的那行：按没有当前供应商显示，其余照常列出。
    crate::settings::set_current_provider(&AppType::Codex, Some("broken")).unwrap();
    let direct = snapshot();
    assert_eq!(direct.current_id, None);
    let ids: Vec<&str> = direct.providers.iter().map(|p| p.id.as_str()).collect();
    assert_eq!(ids, ["good"]);

    // 代理路由指着它也一样。
    crate::mode::state::update(&crate::live::engine::DeviceStore::for_device(), |live| {
        let codex = live.apps.entry("codex".to_string()).or_default();
        codex.mode = Some(crate::mode::state::Mode::Proxy);
        codex.proxy_route = Some("broken".to_string());
    })
    .unwrap();
    crate::settings::set_current_provider(&AppType::Codex, Some("good")).unwrap();
    assert_eq!(snapshot().current_id, None);

    crate::settings::set_current_provider(&AppType::Codex, None).unwrap();
}

// ─── 基础 ───

#[test]
fn tray_id_is_unique_to_app() {
    assert_eq!(TRAY_ID, "cc-switch");
    assert_ne!(TRAY_ID, "main");
}

#[test]
fn tray_lists_every_app_in_sidebar_order() {
    let names: Vec<&str> = TRAY_APPS.iter().map(AppType::display_name).collect();
    assert_eq!(
        names,
        [
            "Claude Code",
            "Claude Desktop",
            "Codex",
            "Gemini CLI",
            "Grok Build",
            "OpenCode",
            "OpenClaw",
            "Hermes",
            "Pi",
            "MiniMax Code",
            "Kimi Code",
            "DeepSeek Harness",
            "Antigravity",
            "Oh My Pi",
            "Copilot CLI",
            "WorkBuddy",
            "CodeBuddy",
            "ZCode",
            "Qoder CLI",
        ]
    );
    // 新应用接进来时别再漏掉托盘。
    assert!(AppType::all().all(|app| TRAY_APPS.contains(&app)));
}

#[test]
fn apps_without_a_current_provider_are_additive() {
    assert!(has_current_provider(&AppType::Claude));
    assert!(!has_current_provider(&AppType::OpenCode));
    assert!(has_current_provider(&AppType::Agy));
}

/// 前端 `src/i18n/languages.ts` 的语言表和系统区域识别对照
/// `tests/config/languages.json`，这份文件由这里生成。改了 `settings::LANGUAGES`
/// 或 [`map_locale_to_tray_language`] 后用
/// `CC_SWITCH_UPDATE_GOLDEN=1 cargo test languages_match_shared_fixture` 重新生成。
#[test]
fn languages_match_shared_fixture() {
    const LOCALES: &[&str] = &[
        "",
        "zh",
        "zh-CN",
        "zh-SG",
        "zh-Hans",
        "zh-Hans-CN",
        "zh_CN",
        "zh-TW",
        "zh-HK",
        "zh-MO",
        "zh-Hant",
        "zh-Hant-TW",
        "zh-hant-hk",
        "zh-tw-x",
        "ja",
        "ja-JP",
        "ja_JP",
        "ko",
        "ko-KR",
        "kok",
        "tr",
        "tr-TR",
        "ru",
        "ru-RU",
        "de",
        "de-AT",
        "en",
        "en-US",
        "fr-FR",
        "es",
        "pt-BR",
    ];
    let path =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../tests/config/languages.json");
    let locale_to_language: serde_json::Map<String, serde_json::Value> = LOCALES
        .iter()
        .map(|locale| {
            (
                locale.to_string(),
                map_locale_to_tray_language(locale).into(),
            )
        })
        .collect();
    let expected = serde_json::to_string_pretty(&serde_json::json!({
        "languages": crate::settings::LANGUAGES,
        "localeToLanguage": locale_to_language,
    }))
    .unwrap()
        + "\n";
    if std::env::var_os("CC_SWITCH_UPDATE_GOLDEN").is_some() {
        std::fs::write(&path, &expected).unwrap();
    }
    let actual = std::fs::read_to_string(&path).unwrap();
    assert_eq!(
        actual, expected,
        "tests/config/languages.json 和后端语言表不一致；确认改动后用 CC_SWITCH_UPDATE_GOLDEN=1 重新生成，再同步 src/i18n/languages.ts"
    );
    for &language in crate::settings::LANGUAGES {
        assert_eq!(map_locale_to_tray_language(language), language);
    }
}

#[test]
fn locale_maps_traditional_chinese_variants_to_zh_tw() {
    for locale in [
        "zh-TW",
        "zh-HK",
        "zh-MO",
        "zh-Hant",
        "zh-Hant-TW",
        "zh-hant-hk",
    ] {
        assert_eq!(
            map_locale_to_tray_language(locale),
            "zh-TW",
            "expected {locale} -> zh-TW"
        );
    }
}

#[test]
fn locale_maps_simplified_chinese_variants_to_zh() {
    for locale in ["zh", "zh-CN", "zh-SG", "zh-Hans", "zh-Hans-CN"] {
        assert_eq!(
            map_locale_to_tray_language(locale),
            "zh",
            "expected {locale} -> zh"
        );
    }
}

#[test]
fn locale_matches_language_and_chinese_region_boundaries() {
    for locale in ["zha", "zhb-CN", "jam", "trv-TW"] {
        assert_eq!(map_locale_to_tray_language(locale), "en", "{locale}");
    }
    for locale in ["zh-TW-u-nu-hanidec", "zh-Hant-TW", "zh-HK"] {
        assert_eq!(map_locale_to_tray_language(locale), "zh-TW", "{locale}");
    }
    for locale in ["zh-hantx", "zh-hkx"] {
        assert_eq!(map_locale_to_tray_language(locale), "zh", "{locale}");
    }
}

#[test]
fn locale_maps_without_matching_other_language_subtags() {
    let cases: [(&str, &str, &[&str], &[&str]); 3] = [
        (
            "locale_maps_korean_without_matching_other_language_subtags",
            "ko",
            &["ko", "ko-KR", "ko-KP", "KO-kr"],
            &["kok", "kok-IN", "kos"],
        ),
        // 卢森尼亚语 rue、Rupuni 等以 ru 开头但不是俄语，按不支持的语言回落英文
        (
            "locale_maps_russian_without_matching_other_language_subtags",
            "ru",
            &["ru", "ru-RU", "ru-UA", "RU-ru"],
            &["rue", "rue-UA", "rup"],
        ),
        // 下索布语 dsb、Delaware 语 del 等不是德语，按不支持的语言回落英文
        (
            "locale_maps_german_without_matching_other_language_subtags",
            "de",
            &["de", "de-DE", "de-AT", "de-CH", "DE-de"],
            &["dsb", "del", "den-CA"],
        ),
    ];
    for (case, language, locales, unrelated) in cases {
        for locale in locales {
            assert_eq!(
                map_locale_to_tray_language(locale),
                language,
                "{case}: {locale}"
            );
        }
        for locale in unrelated {
            assert_eq!(
                map_locale_to_tray_language(locale),
                "en",
                "{case}: {locale}"
            );
        }
    }
}

#[test]
fn locale_maps_japanese_and_english() {
    assert_eq!(map_locale_to_tray_language("ko-KR"), "ko");
    assert_eq!(map_locale_to_tray_language("ko"), "ko");
    assert_eq!(map_locale_to_tray_language("tr-TR"), "tr");
    assert_eq!(map_locale_to_tray_language("tr"), "tr");
    assert_eq!(map_locale_to_tray_language("ja-JP"), "ja");
    assert_eq!(map_locale_to_tray_language("ja"), "ja");
    assert_eq!(map_locale_to_tray_language("en-US"), "en");
    assert_eq!(map_locale_to_tray_language("en"), "en");
}

#[test]
fn locale_unknown_falls_back_to_en() {
    // 与前端 getInitialLanguage 保持一致：认不出的语言用英文，区域为空才用默认的 zh。
    for locale in ["it-IT", "fr", "es-ES"] {
        assert_eq!(
            map_locale_to_tray_language(locale),
            "en",
            "expected {locale} -> en"
        );
    }
    assert_eq!(map_locale_to_tray_language(""), "zh");
}

#[test]
fn mode_names_follow_the_v7_terms_in_every_language() {
    let zh = zh();
    assert_eq!(
        (zh.header_direct, zh.mode_route, zh.mode_stack),
        ("直连", "路由", "聚合")
    );
    assert_eq!(zh.header_failover, "路由 · 故障转移开启中");
    let tw = TrayTexts::from_language("zh-TW");
    assert_eq!((tw.header_direct, tw.mode_stack), ("直連", "聚合"));
    let en = en();
    assert_eq!(
        (en.header_direct, en.mode_route, en.mode_stack),
        ("Direct", "Routing", "Aggregation")
    );
    let ja = TrayTexts::from_language("ja");
    assert_eq!(ja.mode_route, "ルーティング");
    for texts in [zh, tw, en, ja] {
        // 托盘不用 emoji 表达状态（Windows 菜单里彩色 emoji 会变成单色轮廓）。
        for text in [
            texts.almost_out,
            texts.needs_attention,
            texts.official_blocked_suffix,
        ] {
            assert!(text.chars().all(|c| (c as u32) < 0x1F000), "{text}");
        }
    }
}

// ─── 额度文字 ───

fn script_provider(template_type: &str, provider_type: Option<&str>) -> Provider {
    serde_json::from_value(serde_json::json!({
        "id": "script",
        "name": "Script",
        "settingsConfig": {},
        "meta": {
            "providerType": provider_type,
            "usage_script": {
                "enabled": true,
                "language": "javascript",
                "code": "",
                "templateType": template_type
            }
        }
    }))
    .unwrap()
}

/// #10106：预设新建的 Copilot 反代卡不存用量配置（入口已隐藏），卡片照样显示额度；
/// 托盘（含聚合成员）也要按 Copilot 路径取，并受「自动查询额度」开关约束。
#[test]
fn copilot_proxy_without_usage_config_still_shows_quota_in_tray() {
    let copilot: Provider = serde_json::from_value(serde_json::json!({
        "id": "copilot",
        "name": "GitHub Copilot",
        "settingsConfig": {},
        "meta": { "providerType": "github_copilot" }
    }))
    .unwrap();
    // 没绑账号的卡跟授权中心的默认 GitHub 账号，额度按那个账号存
    let runtime = QuotaRuntime {
        copilot_default_account: Some("gh-1".to_string()),
        ..Default::default()
    };
    let key = account_key(QuotaAccountService::Copilot, "gh-1");
    for app in [AppType::Codex, AppType::Claude, AppType::GrokBuild] {
        assert_eq!(tray_usage_key(&app, &copilot, &runtime), Some(key.clone()));
    }
    // 查的是官方账号接口：开了「只手动查询额度」时刷新入口不替它自动查
    assert!(queries_official_api(&AppType::Codex, &copilot, &runtime));

    // 仓库里有这个账号的 Copilot 用量时面板行 / 在用行都能读到，画的是 Credits 那一行
    let cache = QuotaStore::new();
    cache.seed(key, copilot_quota(300, 180));
    assert_eq!(
        title(super::usage_view(
            &cache,
            &zh(),
            &AppType::Codex,
            &copilot,
            "copilot",
            &runtime
        )),
        Some(("Credits 剩余 60%".to_string(), false))
    );
    // GitHub 登录过期：刷新入口在账号键下记一份带类别的失败（覆盖旧用量），这张卡在托盘上
    // 和别的账号一样写「登录已过期」，不再留着过期前的数字；没有这个账号了就不说话
    let expired = |error: &quota::QuotaFetchError| {
        let cache = QuotaStore::new();
        let key = account_key(QuotaAccountService::Copilot, "gh-1");
        cache.seed(key.clone(), copilot_quota(300, 180));
        cache.seed_fetch_error(key, error);
        super::usage_view(
            &cache,
            &zh(),
            &AppType::Codex,
            &copilot,
            "copilot",
            &runtime,
        )
    };
    assert_eq!(
        expired(&quota::QuotaFetchError::login_expired("token rejected")),
        Some(QuotaView::Failed(QuotaFailure::LoginExpired))
    );
    assert_eq!(
        expired(&quota::QuotaFetchError::no_credentials("account removed")),
        None
    );
    // 瞬时失败：上一次查到的还在展示窗口内，照常画
    assert_eq!(
        title(expired(&quota::QuotaFetchError::transient("timed out"))),
        Some(("Credits 剩余 60%".to_string(), false))
    );

    // 授权中心里一个 GitHub 账号都没有：不编账号 id，也不借按供应商存的键——没有键，托盘
    // 不替它查、也不写这一行。按供应商存的键下就算有东西，也不是这张卡的
    assert_eq!(resolved_key(&AppType::Codex, &copilot), None);
    assert!(
        quota::resolve(&AppType::Codex, &copilot, &QuotaRuntime::default())
            .expect("a Copilot proxy card always has a source")
            .request()
            .is_none()
    );
    cache.seed(
        QuotaSourceKey::provider(AppType::Codex, "copilot".to_string()),
        usage_result(
            true,
            vec![UsageData {
                plan_name: None,
                extra: None,
                is_valid: Some(true),
                invalid_message: None,
                total: None,
                used: None,
                remaining: Some(5.0),
                unit: None,
            }],
        ),
    );
    assert!(usage_view(&cache, &zh(), &AppType::Codex, &copilot, "copilot").is_none());
}

/// 这张卡的额度查询打的是不是官方账号接口（「只手动查询额度」只拦这种）。
fn queries_official_api(app: &AppType, provider: &Provider, runtime: &QuotaRuntime) -> bool {
    quota::resolve(app, provider, runtime)
        .expect("card has a quota source")
        .queries_official_api()
}

/// 开了「只手动查询额度」时刷新入口只拦查官方账号接口的请求（策略本身见 `quota::refresh`
/// 的测试）。是不是官方接口由来源解析给出：归到账号键的是，授权中心里定不出账号、回退到
/// 按供应商存的官方订阅查询也是；第三方余额 / 套餐 / 自定义脚本不是。Copilot 的额度只按
/// GitHub 账号存：定不出账号时没有键，托盘不替它查。
#[test]
fn manual_only_quota_skips_official_accounts_but_not_third_party_scripts() {
    let signed_in = QuotaRuntime {
        codex_default_account: Some("cx-1".to_string()),
        copilot_default_account: Some("gh-1".to_string()),
        xai_default_account: Some("xai-1".to_string()),
        ..Default::default()
    };
    let signed_out = QuotaRuntime::default();
    let by_provider = || Some(QuotaSourceKey::provider(AppType::Claude, "script"));

    let copilot = script_provider("github_copilot", Some("github_copilot"));
    let xai = script_provider("official_subscription", Some("xai_oauth"));
    let codex_oauth = script_provider("official_subscription", Some("codex_oauth"));
    // 中转站的卡（有自己的地址，不是官方卡）
    let relay = |template: &str| {
        let mut provider = script_provider(template, None);
        provider.settings_config =
            serde_json::json!({ "env": { "ANTHROPIC_BASE_URL": "https://relay.example" } });
        provider
    };
    // 第三方卡上存着启用的官方订阅模板
    let official_template = relay("official_subscription");
    // 自定义脚本、余额、套餐：不是官方账号
    let custom = relay("custom");
    let balance = relay("balance");
    let token_plan = relay("token_plan");
    // OAuth 卡上存的是自定义脚本：回退时跑的是脚本，不是官方接口
    let codex_oauth_custom = script_provider("custom", Some("codex_oauth"));

    // (卡, 授权中心状态, 期望的键, 查的是不是官方接口)
    let cases: Vec<(&str, &Provider, &QuotaRuntime, Option<QuotaSourceKey>, bool)> = vec![
        (
            "Copilot 卡：按账号",
            &copilot,
            &signed_in,
            Some(account_key(QuotaAccountService::Copilot, "gh-1")),
            true,
        ),
        (
            "xAI OAuth 卡：按账号",
            &xai,
            &signed_in,
            Some(account_key(QuotaAccountService::Xai, "xai-1")),
            true,
        ),
        (
            "Codex OAuth 卡：按账号",
            &codex_oauth,
            &signed_in,
            Some(account_key(QuotaAccountService::Codex, "cx-1")),
            true,
        ),
        (
            "Copilot 卡，授权中心没有账号：没有键（不查），不回退到供应商键",
            &copilot,
            &signed_out,
            None,
            true,
        ),
        (
            "xAI OAuth 卡，授权中心没有账号：回退到供应商键，仍是官方接口",
            &xai,
            &signed_out,
            by_provider(),
            true,
        ),
        (
            "Codex OAuth 卡，授权中心没有账号：回退到供应商键，仍是官方接口",
            &codex_oauth,
            &signed_out,
            by_provider(),
            true,
        ),
        (
            "第三方卡上的官方订阅模板",
            &official_template,
            &signed_out,
            by_provider(),
            true,
        ),
        (
            "Codex OAuth 卡回退时跑自定义脚本",
            &codex_oauth_custom,
            &signed_out,
            by_provider(),
            false,
        ),
        ("自定义脚本", &custom, &signed_out, by_provider(), false),
        ("余额", &balance, &signed_out, by_provider(), false),
        ("套餐", &token_plan, &signed_out, by_provider(), false),
    ];
    for (name, provider, runtime, expected_key, official) in cases {
        let source = quota::resolve(&AppType::Claude, provider, runtime).expect(name);
        assert_eq!(source.key, expected_key, "{name}");
        assert_eq!(source.queries_official_api(), official, "{name}");
        // 托盘悬停、面板补查用的就是这份请求：策略读它带的标志。没有键的来源没有请求
        let Some(request) = source.request() else {
            assert_eq!(expected_key, None, "{name}");
            continue;
        };
        assert_eq!(request.queries_official_api(), official, "{name}");
        assert_eq!(Some(request.key), expected_key, "{name}");
    }
}

fn make_quota(tool: &str, success: bool, tiers: Vec<QuotaTier>) -> SubscriptionQuota {
    SubscriptionQuota {
        failure_kind: None,
        tool: tool.to_string(),
        credential_status: CredentialStatus::Valid,
        credential_message: None,
        success,
        tiers,
        extra_usage: None,
        reset_credits: None,
        credits_balance: None,
        plan_name: None,
        error: None,
        queried_at: Some(0),
    }
}

fn tier(name: &str, utilization: f64) -> QuotaTier {
    QuotaTier {
        name: name.to_string(),
        utilization,
        resets_at: None,
        used_value_usd: None,
        max_value_usd: None,
    }
}

fn usage_data(plan_name: Option<&str>, utilization: f64) -> UsageData {
    UsageData {
        plan_name: plan_name.map(String::from),
        extra: None,
        is_valid: Some(true),
        invalid_message: None,
        total: Some(100.0),
        used: Some(utilization),
        remaining: Some(100.0 - utilization),
        unit: Some("%".to_string()),
    }
}

fn usage_result(success: bool, data: Vec<UsageData>) -> UsageResult {
    UsageResult {
        failure_kind: None,
        success,
        data: if data.is_empty() { None } else { Some(data) },
        error: None,
    }
}

/// 托盘和卡片对同一次失败的表现一致：瞬时失败时继续显示上一次成功的额度，从没成功过
/// 的按失败显示；确定性失败立即透出；没登录、令牌待刷新、登录过期各自的表现不变。
#[test]
fn transient_failures_keep_the_last_good_quota_and_definite_ones_show_at_once() {
    use crate::services::quota::QuotaFailureKind;
    use crate::services::subscription::CredentialStatus;

    let texts = TrayTexts::from_language("zh");
    let key = QuotaSourceKey::client_login(AppType::Claude);
    let view = |store: &QuotaStore| cached_usage_view(store, &texts, Some(&key));
    let failed = |status: CredentialStatus, kind: Option<QuotaFailureKind>| SubscriptionQuota {
        failure_kind: kind,
        credential_status: status,
        ..make_quota("claude", false, vec![])
    };
    let good = make_quota("claude", true, vec![tier("five_hour", 40.0)]);
    let transient = || failed(CredentialStatus::Valid, Some(QuotaFailureKind::Transient));

    // 从没成功过的瞬时失败（结果或报错）：按失败显示
    let store = QuotaStore::new();
    store.seed(key.clone(), transient());
    assert_eq!(view(&store), Some(QuotaView::Failed(QuotaFailure::Other)));
    let store = QuotaStore::new();
    store.seed_error(key.clone(), "Network error: timed out");
    assert_eq!(view(&store), Some(QuotaView::Failed(QuotaFailure::Other)));

    // 成功之后的瞬时失败（上游 5xx、网络报错）：继续显示上一次成功的额度
    let store = QuotaStore::new();
    store.seed(key.clone(), good.clone());
    let shown = view(&store);
    assert!(matches!(shown, Some(QuotaView::Lines(_))));
    store.seed(key.clone(), transient());
    assert_eq!(view(&store), shown);
    store.seed_error(key.clone(), "Network error: timed out");
    assert_eq!(view(&store), shown);

    // 确定性失败立即透出，各有各的表现
    let cases = [
        (
            CredentialStatus::Valid,
            Some(QuotaView::Failed(QuotaFailure::Other)),
        ),
        (
            CredentialStatus::Expired,
            Some(QuotaView::Failed(QuotaFailure::LoginExpired)),
        ),
        (
            CredentialStatus::RefreshPending,
            Some(QuotaView::Failed(QuotaFailure::TokenRefreshPending)),
        ),
        (CredentialStatus::NotFound, None),
        (CredentialStatus::ParseError, None),
    ];
    for (status, expected) in cases {
        let store = QuotaStore::new();
        store.seed(key.clone(), good.clone());
        store.seed(key.clone(), failed(status.clone(), None));
        assert_eq!(view(&store), expected, "{status:?}");
    }
}

/// 托盘上一份结果画成什么：放进仓库再按键读出来，和托盘实际走的是同一条路
/// （失败类别读条目上记的）。
fn shown_view(texts: &TrayTexts, raw: impl Into<QuotaRaw>) -> Option<QuotaView> {
    let store = QuotaStore::new();
    let key = QuotaSourceKey::provider(AppType::Claude, "shown");
    store.seed(key.clone(), raw);
    cached_usage_view(&store, texts, Some(&key))
}

fn format_subscription_quota(texts: &TrayTexts, quota: &SubscriptionQuota) -> Option<QuotaView> {
    shown_view(texts, quota.clone())
}

fn format_script_result(texts: &TrayTexts, result: &UsageResult) -> Option<QuotaView> {
    shown_view(texts, result.clone())
}

fn copilot_quota(entitlement: i64, remaining: i64) -> CopilotQuota {
    CopilotQuota::fetched(quota::copilot_usage_fixture(entitlement, remaining))
}

fn title(view: Option<QuotaView>) -> Option<(String, bool)> {
    view.as_ref().and_then(quota_title)
}

fn sub_title(texts: &TrayTexts, quota: &SubscriptionQuota) -> Option<String> {
    title(format_subscription_quota(texts, quota)).map(|(text, _)| text)
}

#[test]
fn subscription_quota_is_written_as_what_is_left() {
    let quota = make_quota(
        "claude",
        true,
        vec![tier(TIER_FIVE_HOUR, 31.0), tier(TIER_SEVEN_DAY, 95.0)],
    );
    assert_eq!(
        title(format_subscription_quota(&zh(), &quota)),
        Some(("5 小时剩余 69% · 每周剩余 5%".to_string(), true))
    );
    assert_eq!(
        title(format_subscription_quota(&en(), &quota)),
        Some(("5-hour 69% left · Weekly 5% left".to_string(), true))
    );
    let tw = TrayTexts::from_language("zh-TW");
    assert_eq!(
        sub_title(&tw, &quota).as_deref(),
        Some("5 小時剩餘 69% · 每週剩餘 5%")
    );
}

#[test]
fn subscription_quota_is_written_as_what_is_used_when_chosen() {
    let used = |texts: TrayTexts| TrayTexts {
        quota_used: true,
        ..texts
    };
    let quota = make_quota(
        "claude",
        true,
        vec![tier(TIER_FIVE_HOUR, 31.0), tier(TIER_SEVEN_DAY, 95.0)],
    );
    // 「快用完」仍按剩余判断
    assert_eq!(
        title(format_subscription_quota(&used(zh()), &quota)),
        Some(("5 小时已用 31% · 每周已用 95%".to_string(), true))
    );
    // 用完照旧写「已用完」
    assert_eq!(
        sub_title(
            &used(zh()),
            &make_quota("claude", true, vec![tier(TIER_FIVE_HOUR, 100.0)])
        )
        .as_deref(),
        Some("5 小时已用完")
    );
    assert_eq!(
        sub_title(
            &used(en()),
            &make_quota("gemini", true, vec![tier(TIER_GEMINI_PRO, 15.4)])
        )
        .as_deref(),
        Some("Pro 15% used")
    );
}

#[test]
fn almost_out_only_below_twenty_percent_left_and_not_when_used_up() {
    let at = |used: f64| {
        title(format_subscription_quota(
            &zh(),
            &make_quota("claude", true, vec![tier(TIER_FIVE_HOUR, used)]),
        ))
        .unwrap()
    };
    assert_eq!(at(80.0), ("5 小时剩余 20%".to_string(), false));
    assert_eq!(at(85.0), ("5 小时剩余 15%".to_string(), true));
    // 用完时额度本身写「已用完」，不再加「快用完」。
    assert_eq!(at(100.0), ("5 小时已用完".to_string(), false));
}

#[test]
fn latin_labels_get_a_space_before_the_chinese_word() {
    let quota = make_quota(
        "gemini",
        true,
        vec![tier(TIER_GEMINI_PRO, 15.0), tier(TIER_GEMINI_FLASH, 42.0)],
    );
    assert_eq!(
        sub_title(&zh(), &quota).as_deref(),
        Some("Pro 剩余 85% · Flash 剩余 58%")
    );
}

#[test]
fn title_writes_every_tier_in_original_order() {
    let quota = make_quota(
        "gemini",
        true,
        vec![
            tier(TIER_GEMINI_PRO, 5.0),
            tier(TIER_GEMINI_FLASH, 42.0),
            tier(TIER_GEMINI_FLASH_LITE, 80.0),
        ],
    );
    assert_eq!(
        sub_title(&en(), &quota).as_deref(),
        Some("Pro 95% left · Flash 58% left · Flash Lite 20% left")
    );
}

#[test]
fn fable_stays_separate_and_weekly_aliases_use_the_highest() {
    let quota = make_quota(
        "claude",
        true,
        vec![
            tier(TIER_FIVE_HOUR, 12.0),
            tier(TIER_SEVEN_DAY_OPUS, 20.0),
            tier(TIER_SEVEN_DAY_SONNET, 95.0),
            tier(TIER_SEVEN_DAY_FABLE, 30.0),
        ],
    );
    let Some(QuotaView::Lines(lines)) = format_subscription_quota(&en(), &quota) else {
        panic!("expected lines");
    };
    let texts: Vec<&str> = lines.iter().map(|line| line.text.as_str()).collect();
    assert_eq!(
        texts,
        ["5-hour 88% left", "Weekly 5% left", "Fable 70% left"]
    );
}

#[test]
fn kimi_monthly_pools_stay_separate_in_the_tray() {
    let quota = make_quota(
        "kimi_oauth",
        true,
        vec![
            tier(TIER_FIVE_HOUR, 23.0),
            tier("kimi_monthly_total", 40.0),
            tier("kimi_monthly_code", 35.0),
        ],
    );
    assert_eq!(
        sub_title(&en(), &quota).as_deref(),
        Some("5-hour 77% left · Monthly total 60% left · Monthly coding 65% left")
    );
    let result = usage_result(
        true,
        vec![
            usage_data(Some(TIER_FIVE_HOUR), 23.0),
            usage_data(Some("kimi_monthly_total"), 40.0),
            usage_data(Some("kimi_monthly_code"), 35.0),
        ],
    );
    let Some(QuotaView::Lines(lines)) = format_script_result(&zh(), &result) else {
        panic!("expected lines");
    };
    let texts: Vec<&str> = lines.iter().map(|line| line.text.as_str()).collect();
    assert_eq!(
        texts,
        ["5 小时剩余 77%", "月总额度剩余 60%", "月编程额度剩余 65%"]
    );
}

#[test]
fn monthly_and_thirty_day_windows_keep_their_own_words() {
    let codex_free = make_quota("codex", true, vec![tier(TIER_THIRTY_DAY, 85.0)]);
    assert_eq!(
        sub_title(&zh(), &codex_free).as_deref(),
        Some("30 天剩余 15%")
    );
    let volcengine = usage_result(
        true,
        vec![
            usage_data(Some(TIER_FIVE_HOUR), 25.0),
            usage_data(Some(TIER_WEEKLY_LIMIT), 30.0),
            usage_data(Some(TIER_MONTHLY), 42.0),
        ],
    );
    let Some(QuotaView::Lines(lines)) = format_script_result(&zh(), &volcengine) else {
        panic!("expected lines");
    };
    assert_eq!(lines[2].text, "每月剩余 58%");
    assert!(!lines.iter().any(|line| line.text.contains("monthly")));
}

#[test]
fn flattened_subscription_tiers_match_the_subscription_text() {
    let quota = make_quota(
        "claude",
        true,
        vec![tier(TIER_FIVE_HOUR, 12.0), tier(TIER_SEVEN_DAY, 25.0)],
    );
    let result = usage_result(
        true,
        vec![
            usage_data(Some(TIER_FIVE_HOUR), 12.0),
            usage_data(Some(TIER_SEVEN_DAY), 25.0),
        ],
    );
    assert_eq!(
        format_script_result(&en(), &result),
        format_subscription_quota(&en(), &quota)
    );
}

/// 脚本形状的失败按取数处给的类别显示：没登录 / 授权中心里没有这个号不说话（不多出一个
/// 「查询失败」），登录过期、令牌待刷新各说各的，其余才是笼统的失败。
#[test]
fn failed_script_results_are_shown_by_their_failure_kind() {
    let failed = |kind| UsageResult {
        failure_kind: kind,
        success: false,
        data: None,
        error: Some("boom".to_string()),
    };
    let cases = [
        (Some(QuotaFailureKind::NoCredentials), None),
        (
            Some(QuotaFailureKind::LoginExpired),
            Some(QuotaFailure::LoginExpired),
        ),
        (
            Some(QuotaFailureKind::TokenRefreshPending),
            Some(QuotaFailure::TokenRefreshPending),
        ),
        (
            Some(QuotaFailureKind::ConfigError),
            Some(QuotaFailure::Other),
        ),
        (Some(QuotaFailureKind::Transient), Some(QuotaFailure::Other)),
        (None, Some(QuotaFailure::Other)),
    ];
    for (kind, expected) in cases {
        assert_eq!(
            format_script_result(&zh(), &failed(kind)),
            expected.map(QuotaView::Failed),
            "{kind:?}"
        );
    }

    // Copilot 反代卡而授权中心里没有 GitHub 账号：取数报「没有凭据」，托盘不显示
    let store = QuotaStore::new();
    let key = QuotaSourceKey::provider(AppType::Codex, "copilot");
    store.seed_fetch_error(
        key.clone(),
        &quota::QuotaFetchError::no_credentials("no GitHub account"),
    );
    assert_eq!(cached_usage_view(&store, &zh(), Some(&key)), None);
    // 之后断网：传输报错不把「没登录」降级成查询失败
    store.seed_error(key.clone(), "Network error");
    assert_eq!(cached_usage_view(&store, &zh(), Some(&key)), None);
    // 从没查到过的卡断网：没有可信的旧值，按失败显示
    let fresh = QuotaStore::new();
    fresh.seed_error(key.clone(), "Network error");
    assert_eq!(
        cached_usage_view(&fresh, &zh(), Some(&key)),
        Some(QuotaView::Failed(QuotaFailure::Other))
    );
}

#[test]
fn balance_is_shown_and_never_warns_before_running_out() {
    let balance = |remaining: f64, total: Option<f64>| UsageData {
        plan_name: Some("CNY".to_string()),
        extra: None,
        is_valid: Some(true),
        invalid_message: None,
        total,
        used: None,
        remaining: Some(remaining),
        unit: Some("CNY".to_string()),
    };
    let one = |data| title(format_script_result(&zh(), &usage_result(true, vec![data])));
    assert_eq!(
        one(balance(82.1, None)),
        Some(("余额 82.10 CNY".to_string(), false))
    );
    assert_eq!(
        one(balance(5.0, Some(100.0))),
        Some(("余额 5.00 CNY".to_string(), false))
    );
    assert_eq!(
        one(balance(0.0, Some(100.0))),
        Some(("余额 0.00 CNY".to_string(), false))
    );
    // 欠费照写负数；-0.0 和舍入到 0 的小负数不写成 -0.00（#8812）
    assert_eq!(
        one(balance(-24.96, None)),
        Some(("余额 -24.96 CNY".to_string(), false))
    );
    assert_eq!(
        one(balance(-0.0, None)),
        Some(("余额 0.00 CNY".to_string(), false))
    );
    assert_eq!(
        one(balance(-0.004, None)),
        Some(("余额 0.00 CNY".to_string(), false))
    );

    // 面板只给还有的余额金额上绿色；用完的那行整行变色，金额不另上色
    let emphasis = |data| match format_script_result(&zh(), &usage_result(true, vec![data])) {
        Some(QuotaView::Lines(lines)) => lines[0].emphasis.clone(),
        _ => panic!("expected quota lines"),
    };
    assert_eq!(emphasis(balance(82.1, None)), Some("82.10 CNY".to_string()));
    assert_eq!(emphasis(balance(0.0, Some(100.0))), None);
}

/// 脚本结果里单位写着 `requests` 的一条是脚本自己的余额：Copilot 的额度不再以脚本形状
/// 出现（只按账号存原始用量），托盘不把它当 Credits 画。
#[test]
fn script_rows_with_a_requests_unit_are_plain_balances() {
    let requests = UsageData {
        plan_name: Some("copilot_pro".to_string()),
        extra: Some("Reset: 2026-11-01".to_string()),
        is_valid: Some(true),
        invalid_message: None,
        total: Some(300.0),
        used: Some(120.0),
        remaining: Some(180.0),
        unit: Some("requests".to_string()),
    };
    let (text, _) = title(format_script_result(
        &zh(),
        &usage_result(true, vec![requests]),
    ))
    .expect("a balance line");
    assert!(!text.contains("Credits"), "{text}");
    assert!(text.contains("180"), "{text}");
}

/// Copilot 账号键下存的是 GitHub 的原始用量：托盘就地转成 Credits 一行；补全、聊天两项
/// 托盘不画。
#[test]
fn copilot_raw_usage_shows_the_same_credits_line() {
    let account = account_key(QuotaAccountService::Copilot, "gh-1");
    let view = |texts: &TrayTexts, quota: CopilotQuota| {
        let store = QuotaStore::new();
        store.seed(account.clone(), quota);
        cached_usage_view(&store, texts, Some(&account))
    };
    for (entitlement, remaining) in [(300, 180), (300, 30), (300, 0), (1500, 1499)] {
        for texts in [zh(), en(), TrayTexts::from_language("ja")] {
            let raw = view(&texts, copilot_quota(entitlement, remaining));
            assert!(raw.is_some(), "{entitlement}/{remaining}");
            let Some(QuotaView::Lines(lines)) = raw else {
                panic!("Copilot usage should render lines");
            };
            assert_eq!(lines.len(), 1, "只有 Credits 一行");
        }
    }
    assert_eq!(
        title(view(&zh(), copilot_quota(300, 180))),
        Some(("Credits 剩余 60%".to_string(), false))
    );
    assert_eq!(
        title(view(&zh(), copilot_quota(300, 30))),
        Some(("Credits 剩余 10%".to_string(), true))
    );
    // Free 计划不含 Credits（总额 0）、接口给 -1：不显示
    assert_eq!(view(&zh(), copilot_quota(0, 0)), None);
    assert_eq!(view(&zh(), copilot_quota(-1, 0)), None);

    // 没查到：按条目上记的类别说话，和别的形状一样
    let failed = |error: quota::QuotaFetchError| {
        let store = QuotaStore::new();
        store.seed_fetch_error(account.clone(), &error);
        cached_usage_view(&store, &zh(), Some(&account))
    };
    assert_eq!(failed(quota::QuotaFetchError::no_credentials("gone")), None);
    assert_eq!(
        failed(quota::QuotaFetchError::login_expired("rejected")),
        Some(QuotaView::Failed(QuotaFailure::LoginExpired))
    );
    assert_eq!(
        failed(quota::QuotaFetchError::config("HTTP 403")),
        Some(QuotaView::Failed(QuotaFailure::Other))
    );
    // 瞬时失败：上一次查到的用量照常显示
    let store = QuotaStore::new();
    store.seed(account.clone(), copilot_quota(300, 180));
    store.seed_error(account.clone(), "timed out");
    assert_eq!(
        title(cached_usage_view(&store, &zh(), Some(&account))),
        Some(("Credits 剩余 60%".to_string(), false))
    );
}

#[test]
fn expired_plan_and_failed_queries() {
    let mut expired = usage_data(None, 10.0);
    expired.is_valid = Some(false);
    assert_eq!(
        title(format_script_result(
            &zh(),
            &usage_result(true, vec![expired])
        )),
        Some(("套餐已过期".to_string(), false))
    );

    let failed = format_script_result(&zh(), &usage_result(false, vec![]));
    assert_eq!(failed, Some(QuotaView::Failed(QuotaFailure::Other)));
    // 查询失败时标题不写额度，原因写在子菜单里。
    assert_eq!(title(failed.clone()), None);
    assert_eq!(
        quota_note(&zh(), &failed.unwrap(), now()).as_deref(),
        Some("额度查询失败")
    );

    let login =
        SubscriptionQuota::error("claude", CredentialStatus::Expired, "expired".to_string());
    let view = format_subscription_quota(&zh(), &login).unwrap();
    assert_eq!(
        quota_note(&zh(), &view, now()).as_deref(),
        Some("额度查询失败：登录已过期")
    );
    let pending = SubscriptionQuota::error(
        "claude",
        CredentialStatus::RefreshPending,
        "pending".to_string(),
    );
    let view = format_subscription_quota(&zh(), &pending).unwrap();
    assert_eq!(
        quota_note(&zh(), &view, now()).as_deref(),
        Some("额度查询失败：令牌待刷新")
    );
    // 没有凭据时不说话。
    let missing =
        SubscriptionQuota::error("claude", CredentialStatus::NotFound, "missing".to_string());
    assert_eq!(format_subscription_quota(&zh(), &missing), None);
}

#[test]
fn unknown_tiers_alone_show_nothing() {
    let quota = make_quota("claude", true, vec![tier("one_hour", 80.0)]);
    assert_eq!(format_subscription_quota(&en(), &quota), None);
}

#[test]
fn reset_note_appears_only_when_running_out() {
    let later = (now() + chrono::Duration::days(3)).to_rfc3339();
    let mut weekly = tier(TIER_SEVEN_DAY, 95.0);
    weekly.resets_at = Some(later.clone());
    let quota = make_quota("claude", true, vec![tier(TIER_FIVE_HOUR, 10.0), weekly]);
    let view = format_subscription_quota(&zh(), &quota).unwrap();
    let note = quota_note(&zh(), &view, now()).expect("note");
    assert!(note.starts_with("每周额度 "), "{note}");
    assert!(note.ends_with("日重置"), "{note}");
    let en_view = format_subscription_quota(&en(), &quota).unwrap();
    let en_note = quota_note(&en(), &en_view, now()).unwrap();
    assert!(en_note.starts_with("Weekly quota resets "), "{en_note}");

    let mut calm = tier(TIER_SEVEN_DAY, 50.0);
    calm.resets_at = Some(later);
    let calm = format_subscription_quota(&zh(), &make_quota("claude", true, vec![calm]));
    assert_eq!(quota_note(&zh(), &calm.unwrap(), now()), None);
}

// ─── 🔴 #7267：托管 Codex 账号卡按账号取额度 ───

fn codex_provider(account_id: Option<&str>, enabled: Option<bool>) -> Provider {
    serde_json::from_value(serde_json::json!({
        "id": "managed-codex",
        "name": "Managed Codex",
        "settingsConfig": {"auth": {}, "config": ""},
        "category": "official",
        "meta": {
            "authBinding": account_id.map(|id| serde_json::json!({
                "source": "managed_account",
                "authProvider": "codex_oauth",
                "accountId": id
            })),
            "usage_script": enabled.map(|enabled| serde_json::json!({
                "enabled": enabled,
                "language": "javascript",
                "code": "",
                "templateType": "official_subscription"
            }))
        }
    }))
    .unwrap()
}

#[test]
fn managed_codex_quota_stays_out_of_the_app_wide_client_login_snapshot() {
    let source = |id| resolved_key(&AppType::Codex, &codex_provider(id, Some(true)));
    assert_eq!(
        source(Some("account-1")),
        Some(account_key(QuotaAccountService::Codex, "account-1"))
    );
    assert_eq!(
        source(None),
        Some(QuotaSourceKey::client_login(AppType::Codex))
    );
}

/// 在用的是绑了号的 Antigravity 官方卡：agy 实时查到的那份同时写在账号键和客户端登录的
/// 键下，托盘重建不把客户端登录那份清掉（清了只会让没绑号的官方卡再起一次 agy）。
/// 在用的换成第三方卡时，客户端登录那份是别家留下的，照旧清掉。
#[test]
fn agy_bound_card_in_use_keeps_the_client_login_snapshot_fetch_wrote_alongside() {
    let runtime = QuotaRuntime {
        agy_can_switch: true,
        ..Default::default()
    };
    let bound: Provider = serde_json::from_value(serde_json::json!({
        "id": "agy-bound",
        "name": "Antigravity",
        "category": "official",
        "settingsConfig": {},
        "meta": {
            "authBinding": {
                "source": "managed_account",
                "authProvider": "agy_oauth",
                "accountId": "sub-a"
            },
            "usage_script": {
                "enabled": true,
                "language": "javascript",
                "code": "",
                "templateType": "official_subscription"
            }
        }
    }))
    .unwrap();
    let account = account_key(QuotaAccountService::Agy, "sub-a");
    let client_login = QuotaSourceKey::client_login(AppType::Agy);
    assert_eq!(
        tray_usage_key(&AppType::Agy, &bound, &runtime),
        Some(account.clone())
    );

    let store = QuotaStore::new();
    let quota = make_quota("agy", true, vec![tier(TIER_FIVE_HOUR, 10.0)]);
    store.seed(account.clone(), quota.clone());
    store.seed(client_login.clone(), quota);
    for _ in 0..2 {
        assert!(
            super::usage_view(&store, &en(), &AppType::Agy, &bound, &bound.id, &runtime).is_some()
        );
    }
    assert!(store.contains(&client_login));
    assert!(store.contains(&account));

    let relay: Provider = serde_json::from_value(serde_json::json!({
        "id": "agy-relay",
        "name": "Relay",
        "settingsConfig": {
            "env": { "GEMINI_API_KEY": "k", "GOOGLE_GEMINI_BASE_URL": "https://relay.example" }
        }
    }))
    .unwrap();
    super::usage_view(&store, &en(), &AppType::Agy, &relay, &relay.id, &runtime);
    assert!(!store.contains(&client_login));
}

#[test]
fn managed_codex_tray_refresh_respects_binding_and_usage_toggle() {
    for enabled in [Some(true), None] {
        let provider = codex_provider(Some("account-1"), enabled);
        assert_eq!(
            resolved_key(&AppType::Codex, &provider),
            Some(account_key(QuotaAccountService::Codex, "account-1"))
        );
    }
    let disabled = codex_provider(Some("account-1"), Some(false));
    assert_eq!(resolved_key(&AppType::Codex, &disabled), None);

    let mut fixed = codex_provider(Some("account-1"), Some(true));
    fixed.id = crate::database::CODEX_OFFICIAL_PROVIDER_ID.to_string();
    assert_eq!(
        resolved_key(&AppType::Codex, &fixed),
        Some(account_key(QuotaAccountService::Codex, "account-1"))
    );
    assert_eq!(
        resolved_key(&AppType::Codex, &codex_provider(None, Some(true))),
        Some(QuotaSourceKey::client_login(AppType::Codex))
    );
    let mut legacy = codex_provider(Some(" account-1 "), None);
    legacy.category = None;
    assert_eq!(
        resolved_key(&AppType::Codex, &legacy),
        Some(account_key(QuotaAccountService::Codex, "account-1"))
    );
}

fn claude_bound_provider(account_id: Option<&str>, enabled: Option<bool>) -> Provider {
    serde_json::from_value(serde_json::json!({
        "id": "claude-bound",
        "name": "Claude Official",
        "settingsConfig": {"env": {}},
        "category": "official",
        "meta": {
            "authBinding": account_id.map(|id| serde_json::json!({
                "source": "managed_account",
                "authProvider": "claude_official",
                "accountId": id
            })),
            "usage_script": enabled.map(|enabled| serde_json::json!({
                "enabled": enabled,
                "language": "javascript",
                "code": "",
                "templateType": "official_subscription"
            }))
        }
    }))
    .unwrap()
}

fn grok_official_provider(account_id: Option<&str>, enabled: Option<bool>) -> Provider {
    serde_json::from_value(serde_json::json!({
        "id": "grok-bound",
        "name": "Grok Official",
        "settingsConfig": {"config": ""},
        "category": "official",
        "meta": {
            "authBinding": account_id.map(|id| serde_json::json!({
                "source": "managed_account",
                "authProvider": "xai_oauth",
                "accountId": id
            })),
            "usage_script": enabled.map(|enabled| serde_json::json!({
                "enabled": enabled,
                "language": "javascript",
                "code": "",
                "templateType": "official_subscription"
            }))
        }
    }))
    .unwrap()
}

#[test]
fn grok_bound_card_tray_usage_defaults_on_and_reads_its_account() {
    for enabled in [Some(true), None] {
        assert_eq!(
            resolved_key(
                &AppType::GrokBuild,
                &grok_official_provider(Some(" user-1 "), enabled)
            ),
            Some(account_key(QuotaAccountService::Xai, "user-1"))
        );
    }
    assert_eq!(
        resolved_key(
            &AppType::GrokBuild,
            &grok_official_provider(Some("user-1"), Some(false))
        ),
        None
    );
    // 没绑账号的官方卡照旧读 Grok CLI 登录的订阅缓存
    assert_eq!(
        resolved_key(
            &AppType::GrokBuild,
            &grok_official_provider(None, Some(true))
        ),
        Some(QuotaSourceKey::client_login(AppType::GrokBuild))
    );
}

#[test]
fn grok_bound_card_tray_quota_comes_from_the_account_cache_only() {
    let cache = QuotaStore::new();
    let texts = TrayTexts::from_language("zh");
    let source = account_key(QuotaAccountService::Xai, "user-1");
    // 应用级订阅缓存里有别人的额度，也不能拿来显示
    let mut other = crate::services::subscription::SubscriptionQuota::not_found("grokbuild");
    other.success = true;
    cache.seed(QuotaSourceKey::client_login(AppType::GrokBuild), other);
    assert!(cached_usage_view(&cache, &texts, Some(&source)).is_none());
}

fn xai_oauth_provider(account_id: Option<&str>, enabled: Option<bool>) -> Provider {
    serde_json::from_value(serde_json::json!({
        "id": "codex-xai",
        "name": "xAI (Grok) OAuth",
        "settingsConfig": {"auth": {}, "config": ""},
        "category": "third_party",
        "meta": {
            "providerType": "xai_oauth",
            "authBinding": account_id.map(|id| serde_json::json!({
                "source": "managed_account",
                "authProvider": "xai_oauth",
                "accountId": id
            })),
            "usage_script": enabled.map(|enabled| serde_json::json!({
                "enabled": enabled,
                "language": "javascript",
                "code": "",
                "templateType": "official_subscription"
            }))
        }
    }))
    .unwrap()
}

/// #9899：Codex（含聚合成员）里的 xAI OAuth 卡，托盘按它的 xAI 账号读卡片查到的额度，
/// 不再要求另开用量脚本。
#[test]
fn xai_oauth_card_tray_quota_reads_its_account_cache() {
    for app in [AppType::Codex, AppType::Claude] {
        for enabled in [None, Some(true)] {
            assert_eq!(
                resolved_key(&app, &xai_oauth_provider(Some(" xai-1 "), enabled)),
                Some(account_key(QuotaAccountService::Xai, "xai-1"))
            );
        }
        // xAI OAuth 卡没有用量开关（「配置用量查询」入口已隐藏），卡片恒显示额度；旧数据里
        // 存着的 enabled=false 不再让托盘和卡片各说各的
        assert_eq!(
            resolved_key(&app, &xai_oauth_provider(Some("xai-1"), Some(false))),
            Some(account_key(QuotaAccountService::Xai, "xai-1"))
        );
    }

    let cache = QuotaStore::new();
    let source = resolved_key(&AppType::Codex, &xai_oauth_provider(Some("xai-1"), None));
    let view = || cached_usage_view(&cache, &en(), source.as_ref());
    assert_eq!(view(), None);
    cache.seed(
        QuotaSourceKey::account(QuotaAccountService::Xai, "xai-1"),
        make_quota("xai_oauth", true, vec![tier(TIER_FIVE_HOUR, 25.0)]),
    );
    assert_eq!(
        title(view()).map(|(text, _)| text).as_deref(),
        Some("5-hour 75% left")
    );
}

#[test]
fn grok_official_card_hint_shows_only_its_bound_account() {
    let accounts = TrayAccountLabels {
        xai: HashMap::from([
            ("xai-default".to_string(), "default@x.ai".to_string()),
            ("user-1".to_string(), "bound@x.ai".to_string()),
        ]),
        quota: QuotaRuntime {
            xai_default_account: Some("xai-default".to_string()),
            ..Default::default()
        },
        ..Default::default()
    };
    let with_site = |mut provider: Provider| {
        provider.website_url = Some("https://x.ai/grok".to_string());
        provider
    };

    let mut bound = with_site(grok_official_provider(Some(" user-1 "), None));
    assert_eq!(
        provider_hint(&AppType::GrokBuild, &bound, &accounts).as_deref(),
        Some("bound@x.ai")
    );
    bound.notes = Some("Personal".to_string());
    assert_eq!(
        provider_hint(&AppType::GrokBuild, &bound, &accounts).as_deref(),
        Some("Personal")
    );

    // 绑定的账号已删除、或没绑账号（跟随 Grok CLI 登录）：不回落授权中心默认账号
    for provider in [
        grok_official_provider(Some("deleted"), None),
        grok_official_provider(None, None),
    ] {
        assert_eq!(
            provider_hint(&AppType::GrokBuild, &with_site(provider), &accounts).as_deref(),
            Some("x.ai")
        );
    }
}

#[test]
fn claude_bound_card_hint_shows_account_unless_noted() {
    let accounts = TrayAccountLabels {
        claude: HashMap::from([("acct-1".to_string(), "me@example.com".to_string())]),
        ..Default::default()
    };
    let mut provider = claude_bound_provider(Some("acct-1"), None);
    provider.website_url = Some("https://www.anthropic.com".to_string());
    assert_eq!(
        provider_hint(&AppType::Claude, &provider, &accounts).as_deref(),
        Some("me@example.com")
    );

    provider.notes = Some("Work".to_string());
    assert_eq!(
        provider_hint(&AppType::Claude, &provider, &accounts).as_deref(),
        Some("Work")
    );

    // 账号不在这台电脑上：退回官网域名
    let mut missing = claude_bound_provider(Some("acct-2"), None);
    missing.website_url = Some("https://www.anthropic.com".to_string());
    assert_eq!(
        provider_hint(&AppType::Claude, &missing, &accounts).as_deref(),
        Some("www.anthropic.com")
    );
}

#[test]
fn managed_oauth_card_hints_show_account_instead_of_website() {
    let accounts = TrayAccountLabels {
        codex: HashMap::from([
            (
                "codex-default".to_string(),
                "default@openai.test".to_string(),
            ),
            ("codex-work".to_string(), "work@openai.test".to_string()),
        ]),
        copilot: HashMap::from([
            ("gh-1".to_string(), "octocat".to_string()),
            ("gh-2".to_string(), "hubot".to_string()),
        ]),
        xai: HashMap::from([
            ("xai-1".to_string(), "grok@x.ai".to_string()),
            ("xai-2".to_string(), "work@x.ai".to_string()),
        ]),
        quota: QuotaRuntime {
            codex_default_account: Some("codex-default".to_string()),
            copilot_default_account: Some("gh-1".to_string()),
            xai_default_account: Some("xai-1".to_string()),
            ..Default::default()
        },
        ..Default::default()
    };

    // Codex 官方卡：绑了托管账号就显示账号，缺失不回落默认账号，手动备注优先
    let mut codex_bound = codex_provider(Some("codex-work"), None);
    codex_bound.website_url = Some("https://chatgpt.com/codex".to_string());
    assert_eq!(
        provider_hint(&AppType::Codex, &codex_bound, &accounts).as_deref(),
        Some("work@openai.test")
    );
    codex_bound.notes = Some("Personal".to_string());
    assert_eq!(
        provider_hint(&AppType::Codex, &codex_bound, &accounts).as_deref(),
        Some("Personal")
    );

    let mut codex_missing = codex_provider(Some("deleted"), None);
    codex_missing.website_url = Some("https://chatgpt.com/codex".to_string());
    assert_eq!(
        provider_hint(&AppType::Codex, &codex_missing, &accounts).as_deref(),
        Some("chatgpt.com")
    );

    // Codex 官方卡未绑账号（CLI 原生登录），即便 preset 带 providerType=codex_oauth 也不回落默认托管账号
    let mut codex_native = codex_provider(None, None);
    codex_native.website_url = Some("https://chatgpt.com/codex".to_string());
    codex_native.meta.as_mut().unwrap().provider_type = Some("codex_oauth".to_string());
    assert_eq!(
        provider_hint(&AppType::Codex, &codex_native, &accounts).as_deref(),
        Some("chatgpt.com")
    );

    // Claude / Claude Desktop 里的 Codex OAuth 反代卡：绑定用绑定账号，未绑定回落默认账号，缺失不回落
    let codex_proxy = |account_id: Option<&str>| -> Provider {
        serde_json::from_value(serde_json::json!({
            "id": "claude-codex",
            "name": "Codex",
            "websiteUrl": "https://openai.com/chatgpt/pricing",
            "settingsConfig": {
                "env": { "ANTHROPIC_BASE_URL": "https://chatgpt.com/backend-api/codex" }
            },
            "meta": {
                "providerType": "codex_oauth",
                "authBinding": account_id.map(|id| serde_json::json!({
                    "source": "managed_account",
                    "authProvider": "codex_oauth",
                    "accountId": id
                }))
            }
        }))
        .unwrap()
    };
    assert_eq!(
        provider_hint(&AppType::Claude, &codex_proxy(None), &accounts).as_deref(),
        Some("default@openai.test")
    );
    assert_eq!(
        provider_hint(
            &AppType::ClaudeDesktop,
            &codex_proxy(Some("codex-work")),
            &accounts
        )
        .as_deref(),
        Some("work@openai.test")
    );
    assert_eq!(
        provider_hint(&AppType::Claude, &codex_proxy(Some("deleted")), &accounts).as_deref(),
        Some("openai.com")
    );

    // GitHub Copilot 反代卡：支持未绑定默认、authBinding、旧 githubAccountId 与旧 templateType
    let copilot_proxy = |meta: serde_json::Value| -> Provider {
        serde_json::from_value(serde_json::json!({
            "id": "claude-copilot",
            "name": "GitHub Copilot",
            "websiteUrl": "https://github.com/features/copilot",
            "settingsConfig": { "env": {} },
            "meta": meta
        }))
        .unwrap()
    };
    assert_eq!(
        provider_hint(
            &AppType::Claude,
            &copilot_proxy(serde_json::json!({ "providerType": "github_copilot" })),
            &accounts
        )
        .as_deref(),
        Some("octocat")
    );
    assert_eq!(
        provider_hint(
            &AppType::Codex,
            &copilot_proxy(serde_json::json!({
                "providerType": "github_copilot",
                "authBinding": {
                    "source": "managed_account",
                    "authProvider": "github_copilot",
                    "accountId": "gh-2"
                }
            })),
            &accounts
        )
        .as_deref(),
        Some("hubot")
    );
    assert_eq!(
        provider_hint(
            &AppType::Claude,
            &copilot_proxy(serde_json::json!({
                "usage_script": {
                    "enabled": true,
                    "language": "javascript",
                    "code": "",
                    "templateType": "github_copilot"
                },
                "githubAccountId": "gh-2"
            })),
            &accounts
        )
        .as_deref(),
        Some("hubot")
    );
    assert_eq!(
        provider_hint(
            &AppType::Claude,
            &copilot_proxy(serde_json::json!({
                "providerType": "github_copilot",
                "authBinding": {
                    "source": "managed_account",
                    "authProvider": "github_copilot",
                    "accountId": "deleted"
                }
            })),
            &accounts
        )
        .as_deref(),
        Some("github.com")
    );

    // xAI OAuth 反代卡
    let xai_proxy = |account_id: Option<&str>| -> Provider {
        serde_json::from_value(serde_json::json!({
            "id": "claude-xai",
            "name": "xAI (Grok)",
            "websiteUrl": "https://x.ai/grok",
            "settingsConfig": { "env": {} },
            "meta": {
                "providerType": "xai_oauth",
                "authBinding": account_id.map(|id| serde_json::json!({
                    "source": "managed_account",
                    "authProvider": "xai_oauth",
                    "accountId": id
                }))
            }
        }))
        .unwrap()
    };
    assert_eq!(
        provider_hint(&AppType::Claude, &xai_proxy(None), &accounts).as_deref(),
        Some("grok@x.ai")
    );
    assert_eq!(
        provider_hint(&AppType::GrokBuild, &xai_proxy(Some("xai-2")), &accounts).as_deref(),
        Some("work@x.ai")
    );
    assert_eq!(
        provider_hint(&AppType::Claude, &xai_proxy(Some("deleted")), &accounts).as_deref(),
        Some("x.ai")
    );
}

#[test]
fn tray_account_labels_load_from_disk_reads_all_managed_stores() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("codex_oauth_auth.json"),
        serde_json::json!({
            "version": 2,
            "default_account_id": "cx-1",
            "accounts": {
                "cx-1": {
                    "account_id": "cx-1",
                    "email": "alice@openai.test",
                    "refresh_token": "rt",
                    "authenticated_at": 100
                },
                "cx-2": {
                    "account_id": "cx-2",
                    "chatgpt_account_id": "ws-2",
                    "refresh_token": "rt2",
                    "authenticated_at": 200
                }
            }
        })
        .to_string(),
    )
    .unwrap();
    std::fs::write(
        dir.path().join("copilot_auth.json"),
        serde_json::json!({
            "version": 3,
            "default_account_id": "42",
            "accounts": {
                "42": {
                    "github_token": "ghu_x",
                    "user": { "login": "octocat", "id": 42 },
                    "authenticated_at": 100,
                    "github_domain": "github.com"
                }
            }
        })
        .to_string(),
    )
    .unwrap();
    std::fs::write(
        dir.path().join("xai_oauth_auth.json"),
        serde_json::json!({
            "version": 1,
            "accounts": {
                "x1": {
                    "account_id": "x1",
                    "login": "grok@x.ai",
                    "refresh_token": "rt",
                    "authenticated_at": 100
                }
            }
        })
        .to_string(),
    )
    .unwrap();

    let loaded = TrayAccountLabels::load_from_disk(dir.path());
    let default_label = |labels: &HashMap<String, String>, default: &Option<String>| {
        labels.get(default.as_deref()?).cloned()
    };
    assert_eq!(
        default_label(&loaded.codex, &loaded.quota.codex_default_account).as_deref(),
        Some("alice@openai.test")
    );
    assert_eq!(
        loaded.codex.get("cx-2").map(String::as_str),
        Some("ChatGPT (ws-2)")
    );
    assert_eq!(
        default_label(&loaded.copilot, &loaded.quota.copilot_default_account).as_deref(),
        Some("octocat")
    );
    assert_eq!(
        default_label(&loaded.xai, &loaded.quota.xai_default_account).as_deref(),
        Some("grok@x.ai")
    );
}

#[test]
fn claude_bound_card_tray_usage_defaults_on_and_reads_its_account() {
    // 卡片在没保存开关时默认查额度：托盘也要显示，不然两边各说各的
    for enabled in [Some(true), None] {
        assert_eq!(
            resolved_key(
                &AppType::Claude,
                &claude_bound_provider(Some(" acct-1 "), enabled)
            ),
            Some(account_key(QuotaAccountService::Claude, "acct-1"))
        );
    }
    assert_eq!(
        resolved_key(
            &AppType::Claude,
            &claude_bound_provider(Some("acct-1"), Some(false))
        ),
        None
    );
    // 没绑账号的官方卡照旧：开了官方订阅模板才查，读默认登录
    assert_eq!(
        resolved_key(&AppType::Claude, &claude_bound_provider(None, None)),
        None
    );
    assert_eq!(
        resolved_key(&AppType::Claude, &claude_bound_provider(None, Some(true))),
        Some(QuotaSourceKey::client_login(AppType::Claude))
    );

    // 只读这个号的快照，不回落到默认登录的应用级缓存
    let cache = QuotaStore::new();
    let texts = en();
    let provider = claude_bound_provider(Some("acct-1"), None);
    let label = || {
        title(usage_view(
            &cache,
            &texts,
            &AppType::Claude,
            &provider,
            &provider.id,
        ))
        .map(|(text, _)| text)
    };
    cache.seed(
        QuotaSourceKey::client_login(AppType::Claude),
        make_quota("claude", true, vec![tier(TIER_FIVE_HOUR, 99.0)]),
    );
    assert_eq!(label(), None);
    cache.seed(
        QuotaSourceKey::account(QuotaAccountService::Claude, "acct-1"),
        make_quota("claude", true, vec![tier(TIER_FIVE_HOUR, 25.0)]),
    );
    assert_eq!(label().as_deref(), Some("5-hour 75% left"));
}

#[test]
#[serial_test::serial]
fn managed_account_changes_invalidate_native_menu_status() {
    let _home = crate::test_support::TestHome::new();
    let state = AppState::new(std::sync::Arc::new(
        crate::database::Database::memory().unwrap(),
    ));
    let data_dir = crate::config::get_app_config_dir();
    std::fs::create_dir_all(&data_dir).unwrap();
    let path = data_dir.join("copilot_auth.json");
    let mut store = serde_json::json!({
        "version": 3,
        "default_account_id": "1",
        "accounts": {
            "1": {
                "github_token": "test-token-1",
                "user": { "login": "personal", "id": 1 },
                "authenticated_at": 100
            },
            "2": {
                "github_token": "test-token-2",
                "user": { "login": "work", "id": 2 },
                "authenticated_at": 200
            }
        }
    });
    for (id, account_id) in [("default", None), ("bound", Some("2"))] {
        let provider: Provider = serde_json::from_value(serde_json::json!({
            "id": id,
            "name": "GitHub Copilot",
            "websiteUrl": "https://github.com/features/copilot",
            "settingsConfig": { "env": {} },
            "meta": {
                "providerType": "github_copilot",
                "authBinding": account_id.map(|account_id| serde_json::json!({
                    "source": "managed_account",
                    "authProvider": "github_copilot",
                    "accountId": account_id
                }))
            }
        }))
        .unwrap();
        state.db.save_provider(&AppType::Claude, &provider).unwrap();
    }
    let read_status = |store: &serde_json::Value| {
        std::fs::write(&path, store.to_string()).unwrap();
        let (snapshots, mut status) = collect_status(&state, &en()).unwrap();
        // Other tray tests exercise transient feedback concurrently.
        status.feedback = None;
        let claude = snapshots
            .into_iter()
            .find(|snapshot| snapshot.app == AppType::Claude)
            .unwrap();
        let hints: HashMap<_, _> = claude
            .providers
            .into_iter()
            .map(|provider| (provider.id, provider.hint))
            .collect();
        (status, hints)
    };

    let (initial, hints) = read_status(&store);
    assert_eq!(hints["default"].as_deref(), Some("personal"));
    assert_eq!(hints["bound"].as_deref(), Some("work"));
    assert_eq!(
        initial,
        read_status(&store).0,
        "unchanged labels stay stable"
    );

    store["default_account_id"] = serde_json::json!("2");
    let (switched, hints) = read_status(&store);
    assert_eq!(hints["default"].as_deref(), Some("work"));
    assert_ne!(
        initial, switched,
        "changing the default must rebuild the menu"
    );

    store["accounts"].as_object_mut().unwrap().remove("2");
    let (removed, hints) = read_status(&store);
    assert_eq!(hints["default"].as_deref(), Some("personal"));
    assert_eq!(hints["bound"].as_deref(), Some("github.com"));
    assert_ne!(
        switched, removed,
        "removing a bound account must rebuild the menu"
    );

    store["accounts"] = serde_json::json!({});
    let (logged_out, hints) = read_status(&store);
    assert_eq!(hints["default"].as_deref(), Some("github.com"));
    assert_ne!(
        removed, logged_out,
        "logging out must remove account labels"
    );
}

#[test]
fn managed_codex_tray_uses_bound_account_after_switch_or_rebind() {
    let cache = QuotaStore::new();
    let texts = en();
    let first = codex_provider(Some("account-1"), Some(true));
    let mut second = codex_provider(Some("account-2"), Some(true));
    second.id = "second-provider".to_string();
    let label = |provider: &Provider| {
        title(usage_view(
            &cache,
            &texts,
            &AppType::Codex,
            provider,
            &provider.id,
        ))
        .map(|(text, _)| text)
    };
    cache.seed(
        QuotaSourceKey::client_login(AppType::Codex),
        make_quota("codex", true, vec![tier(TIER_FIVE_HOUR, 99.0)]),
    );
    cache.seed(
        QuotaSourceKey::provider(AppType::Codex, first.id.clone()),
        usage_result(true, vec![usage_data(Some(TIER_FIVE_HOUR), 99.0)]),
    );
    // Neither CLI nor stale provider-scoped data may fill an account miss.
    assert_eq!(label(&first), None);
    cache.seed(
        QuotaSourceKey::account(QuotaAccountService::Codex, "account-1"),
        make_quota("codex_oauth", true, vec![tier(TIER_FIVE_HOUR, 12.0)]),
    );
    assert_eq!(label(&first).as_deref(), Some("5-hour 88% left"));
    assert_eq!(label(&second), None);
    cache.seed(
        QuotaSourceKey::account(QuotaAccountService::Codex, "account-2"),
        make_quota("codex_oauth", true, vec![tier(TIER_FIVE_HOUR, 25.0)]),
    );
    assert_eq!(label(&second).as_deref(), Some("5-hour 75% left"));
    // Rebinding the same provider must select the new account's snapshot.
    second.id = first.id.clone();
    assert_eq!(label(&second).as_deref(), Some("5-hour 75% left"));
    // A late response for the previous account cannot overwrite this label.
    cache.seed(
        QuotaSourceKey::account(QuotaAccountService::Codex, "account-1"),
        make_quota("codex_oauth", true, vec![tier(TIER_FIVE_HOUR, 40.0)]),
    );
    assert_eq!(label(&second).as_deref(), Some("5-hour 75% left"));
    assert_eq!(label(&first).as_deref(), Some("5-hour 60% left"));

    let disabled = codex_provider(Some("account-2"), Some(false));
    assert_eq!(label(&disabled), None);
    assert_eq!(label(&second).as_deref(), Some("5-hour 75% left"));
    cache.seed(
        QuotaSourceKey::account(QuotaAccountService::Codex, "account-2"),
        SubscriptionQuota::error(
            "codex_oauth",
            CredentialStatus::Expired,
            "expired".to_string(),
        ),
    );
    assert_eq!(label(&second), None);
    assert_eq!(
        usage_view(&cache, &texts, &AppType::Codex, &second, &second.id),
        Some(QuotaView::Failed(QuotaFailure::LoginExpired))
    );
    assert_eq!(label(&first).as_deref(), Some("5-hour 60% left"));
}

#[test]
fn native_codex_tray_still_uses_cli_subscription() {
    let cache = QuotaStore::new();
    let mut native = codex_provider(None, Some(true));
    native.id = crate::database::CODEX_OFFICIAL_PROVIDER_ID.to_string();
    cache.seed(
        QuotaSourceKey::account(QuotaAccountService::Codex, "account-1"),
        make_quota("codex_oauth", true, vec![tier(TIER_FIVE_HOUR, 12.0)]),
    );
    cache.seed(
        QuotaSourceKey::client_login(AppType::Codex),
        make_quota("codex", true, vec![tier(TIER_FIVE_HOUR, 25.0)]),
    );
    assert_eq!(
        title(usage_view(
            &cache,
            &en(),
            &AppType::Codex,
            &native,
            &native.id
        ))
        .map(|(text, _)| text)
        .as_deref(),
        Some("5-hour 75% left")
    );
}

#[test]
fn cli_subscription_tray_reads_the_cache_the_card_writes() {
    let cache = QuotaStore::new();
    let native = codex_provider(None, Some(true));
    assert_eq!(
        resolved_key(&AppType::Claude, &native),
        Some(QuotaSourceKey::client_login(AppType::Claude))
    );
    let view = || usage_view(&cache, &en(), &AppType::Claude, &native, &native.id);

    // 脚本缓存里的同供应商结果不能盖住订阅缓存。
    cache.seed(
        QuotaSourceKey::provider(AppType::Claude, native.id.clone()),
        usage_result(true, vec![usage_data(Some(TIER_FIVE_HOUR), 99.0)]),
    );
    assert_eq!(view(), None);
    cache.seed(
        QuotaSourceKey::client_login(AppType::Claude),
        SubscriptionQuota::error(
            "claude",
            CredentialStatus::RefreshPending,
            "pending".to_string(),
        ),
    );
    assert_eq!(
        view(),
        Some(QuotaView::Failed(QuotaFailure::TokenRefreshPending))
    );
    cache.seed(
        QuotaSourceKey::client_login(AppType::Claude),
        make_quota("claude", true, vec![tier(TIER_FIVE_HOUR, 25.0)]),
    );
    assert_eq!(
        title(view()).map(|(text, _)| text).as_deref(),
        Some("5-hour 75% left")
    );

    // xAI OAuth 的额度属于 SuperGrok 账号：不沿用应用级订阅缓存（没绑账号时按授权中心的
    // 默认账号取，一个账号都没有时退回脚本路径，取决于本机，这里不断言是哪一种）。
    let mut xai = codex_provider(None, Some(true));
    xai.id = "xai".to_string();
    xai.meta.as_mut().unwrap().provider_type = Some("xai_oauth".to_string());
    assert_ne!(
        resolved_key(&AppType::Claude, &xai),
        Some(QuotaSourceKey::client_login(AppType::Claude))
    );
    assert_eq!(
        title(usage_view(&cache, &en(), &AppType::Claude, &xai, "xai")),
        None
    );
}

#[test]
fn codex_wire_api_falls_back_to_a_single_assignment_when_toml_is_broken() {
    assert_eq!(
        codex_wire_api("wire_api = \"chat\"\nbroken = [").as_deref(),
        Some("chat")
    );
    assert_eq!(
        codex_wire_api("wire_api = \"chat\"\nwire_api = \"responses\"\nx = ["),
        None
    );
}

// ─── 菜单模型 ───

fn entry(id: &str, name: &str) -> ProviderEntry {
    ProviderEntry {
        id: id.to_string(),
        name: name.to_string(),
        hint: None,
        needs_routing: false,
        official: false,
        blocked_from_routing: false,
        opens_app: false,
    }
}

fn snapshot(app: AppType, mode: TrayMode, providers: Vec<ProviderEntry>) -> AppSnapshot {
    AppSnapshot {
        app,
        mode,
        current_id: providers.first().map(|p| p.id.clone()),
        providers,
        queue: Vec::new(),
        stack_members: Vec::new(),
        added: None,
        quota: None,
        service_down: false,
        needs_attention: false,
        profiles: None,
    }
}

fn model(problems: &[TrayProblem], apps: &[AppSnapshot]) -> Vec<TrayEntry> {
    let status = MenuStatus {
        problems: problems.to_vec(),
        ..Default::default()
    };
    build_menu_model(&zh(), &status, apps, false, now())
}

fn text_of(entry: &TrayEntry) -> String {
    match entry {
        TrayEntry::Item { text, .. }
        | TrayEntry::Check { text, .. }
        | TrayEntry::Submenu { text, .. } => text.clone(),
        TrayEntry::Separator => "---".to_string(),
    }
}

fn texts_of(entries: &[TrayEntry]) -> Vec<String> {
    entries.iter().map(text_of).collect()
}

#[test]
fn downloaded_update_adds_install_item_right_below_open_main() {
    let status = MenuStatus {
        update_ready: Some("4.1.0".to_string()),
        ..Default::default()
    };
    let entries = build_menu_model(&zh(), &status, &[], false, now());
    let texts = texts_of(&entries);
    assert_eq!(texts[0], "打开 CC Switch");
    assert_eq!(texts[1], "重启并更新到 v4.1.0");
    assert!(matches!(
        &entries[1],
        TrayEntry::Item { id, .. } if id == INSTALL_UPDATE_ID
    ));

    let without = build_menu_model(&zh(), &MenuStatus::default(), &[], false, now());
    assert!(!without
        .iter()
        .any(|entry| matches!(entry, TrayEntry::Item { id, .. } if id == INSTALL_UPDATE_ID)));
}

fn children_of(menu: &[TrayEntry], app: &AppType) -> Vec<TrayEntry> {
    menu.iter()
        .find_map(|entry| match entry {
            TrayEntry::Submenu {
                app: Some(a),
                children,
                ..
            } if a == app => Some(children.clone()),
            _ => None,
        })
        .expect("submenu")
}

#[test]
fn top_level_order_is_open_apps_lightweight_website_quit() {
    let apps = [
        snapshot(
            AppType::Claude,
            TrayMode::Direct,
            vec![entry("kimi", "Kimi For Coding")],
        ),
        snapshot(AppType::GrokBuild, TrayMode::Direct, vec![]),
    ];
    let menu = model(&[], &apps);
    assert_eq!(
        texts_of(&menu),
        [
            "打开 CC Switch",
            "---",
            "Claude Code · Kimi For Coding",
            "Grok Build · 添加供应商…",
            "---",
            "轻量模式",
            "---",
            "打开官方网站",
            "退出 CC Switch",
        ]
    );
    assert!(matches!(&menu[3], TrayEntry::Item { id, .. } if id == "nav:add:grokbuild"));
    assert!(matches!(&menu[8], TrayEntry::Item { id, .. } if id == "quit"));
}

#[test]
fn direct_submenu_sends_needs_routing_providers_to_the_app_page() {
    let mut copilot = entry("copilot", "GitHub Copilot");
    copilot.needs_routing = true;
    let app = snapshot(
        AppType::Claude,
        TrayMode::Direct,
        vec![entry("kimi", "Kimi For Coding"), copilot],
    );
    let children = children_of(&model(&[], &[app]), &AppType::Claude);
    assert_eq!(
        texts_of(&children),
        [
            "直连",
            "Kimi For Coding",
            "GitHub Copilot（需要路由）…",
            "---",
            "打开 Claude Code 页面"
        ]
    );
    assert!(matches!(
        &children[0],
        TrayEntry::Item { enabled: false, .. }
    ));
    assert!(matches!(
        &children[1],
        TrayEntry::Check { id, checked: true, enabled: true, .. } if id == "prov:claude:kimi"
    ));
    assert!(matches!(
        &children[2],
        TrayEntry::Item { id, enabled: true, .. } if id == "nav:needs:claude:copilot"
    ));
    assert!(matches!(&children[4], TrayEntry::Item { id, .. } if id == "nav:app:claude"));
}

#[test]
fn agy_direct_submenu_has_the_direct_header() {
    let app = snapshot(
        AppType::Agy,
        TrayMode::Direct,
        vec![
            entry("google", "Google Official"),
            entry("packy", "PackyCode"),
        ],
    );
    let children = children_of(&model(&[], &[app]), &AppType::Agy);
    assert_eq!(
        texts_of(&children),
        [
            "直连",
            "Google Official",
            "PackyCode",
            "---",
            "打开 Antigravity 页面"
        ]
    );
}

/// 路由模式下官方卡写「官方订阅不经过路由」，只能直连的第三方卡写「只能直连」。
#[test]
fn agy_route_submenu_explains_why_cards_cannot_route() {
    let mut official = entry("google", "Google Official");
    official.official = true;
    official.blocked_from_routing = true;
    let mut custom_ca = entry("ca", "Corp Gateway");
    custom_ca.blocked_from_routing = true;
    let app = snapshot(
        AppType::Agy,
        TrayMode::Route,
        vec![entry("packy", "PackyCode"), official, custom_ca],
    );
    let children = children_of(&model(&[], &[app]), &AppType::Agy);
    let texts = texts_of(&children);
    assert!(
        texts.contains(&"Google Official（官方订阅不经过路由）".to_string()),
        "{texts:?}"
    );
    assert!(
        texts.contains(&"Corp Gateway（只能直连）".to_string()),
        "{texts:?}"
    );
}

#[test]
fn route_submenu_disables_official_plans_with_the_reason() {
    let mut official = entry("xai", "xAI Official");
    official.official = true;
    official.blocked_from_routing = true;
    let app = snapshot(
        AppType::GrokBuild,
        TrayMode::Route,
        vec![entry("or", "OpenRouter"), official],
    );
    let menu = model(&[], &[app]);
    assert_eq!(text_of(&menu[2]), "Grok Build · 路由 · OpenRouter");
    let children = children_of(&menu, &AppType::GrokBuild);
    assert_eq!(text_of(&children[0]), "路由");
    assert!(
        matches!(&children[2], TrayEntry::Item { enabled: false, text, .. }
        if text == "xAI Official（官方订阅不经过路由）")
    );
}

#[test]
fn failover_submenu_is_read_only_and_lists_only_the_queue() {
    let mut app = snapshot(
        AppType::Claude,
        TrayMode::Failover,
        vec![
            entry("a", "DeepSeek"),
            entry("b", "智谱 GLM Coding Plan"),
            entry("c", "OpenRouter"),
        ],
    );
    app.queue = vec!["a".to_string(), "b".to_string()];
    let children = children_of(&model(&[], &[app]), &AppType::Claude);
    assert_eq!(
        texts_of(&children),
        [
            "路由 · 故障转移开启中",
            "按队列自动选择，要调整请到应用页",
            "1. DeepSeek",
            "2. 智谱 GLM Coding Plan",
            "---",
            "打开 Claude Code 页面"
        ]
    );
    for row in &children[1..4] {
        assert!(
            matches!(
                row,
                TrayEntry::Item { enabled: false, .. } | TrayEntry::Check { enabled: false, .. }
            ),
            "{row:?}"
        );
    }
    assert!(matches!(
        &children[2],
        TrayEntry::Check { checked: true, .. }
    ));
}

#[test]
fn stack_submenu_lists_members_and_the_codex_official_card() {
    let mut official = entry("official", "OpenAI Official");
    official.official = true;
    let mut app = snapshot(
        AppType::Codex,
        TrayMode::Stack,
        vec![
            entry("deepseek", "DeepSeek"),
            entry("kimi", "Kimi For Coding"),
            entry("other", "Not In Stack"),
            official,
        ],
    );
    app.stack_members = vec!["deepseek".to_string(), "kimi".to_string()];
    let menu = model(&[], &[app]);
    assert_eq!(text_of(&menu[2]), "Codex · 聚合 · DeepSeek");
    let children = children_of(&menu, &AppType::Codex);
    assert_eq!(
        texts_of(&children),
        [
            "聚合 · 默认 DeepSeek",
            "DeepSeek",
            "Kimi For Coding",
            "OpenAI Official",
            "---",
            "打开 Codex 页面"
        ]
    );
}

#[test]
fn desktop_uses_the_same_mode_rows_as_the_routing_apps() {
    let mut mapping = entry("kimi", "Kimi For Coding");
    mapping.needs_routing = true;
    let mut official = entry("official", "Claude Desktop Official");
    official.official = true;
    official.blocked_from_routing = true;
    let direct = snapshot(
        AppType::ClaudeDesktop,
        TrayMode::Direct,
        vec![mapping.clone(), official.clone()],
    );
    let children = children_of(&model(&[], &[direct]), &AppType::ClaudeDesktop);
    // 直连下要经路由的卡点了去应用页弹「需要路由」，不直接切。
    assert!(
        matches!(&children[1], TrayEntry::Item { id, .. } if id == "nav:needs:claude-desktop:kimi")
    );

    let mut routed = snapshot(
        AppType::ClaudeDesktop,
        TrayMode::Route,
        vec![mapping, official],
    );
    routed.current_id = Some("kimi".to_string());
    let menu = model(&[], &[routed]);
    assert_eq!(text_of(&menu[2]), "Claude Desktop · 路由 · Kimi For Coding");
    let children = children_of(&menu, &AppType::ClaudeDesktop);
    assert!(
        matches!(&children[1], TrayEntry::Check { id, checked: true, .. } if id == "prov:claude-desktop:kimi")
    );
}

#[test]
fn service_down_shows_the_problem_row_and_needs_attention_instead_of_quota() {
    let mut mapping = entry("kimi", "Kimi For Coding");
    mapping.needs_routing = true;
    let mut desktop = snapshot(AppType::ClaudeDesktop, TrayMode::Route, vec![mapping]);
    desktop.service_down = true;
    // 每周已用 20%
    desktop.quota = Some(QuotaView::Lines(vec![percent_line(
        &zh(),
        zh().tier_weekly,
        "7d",
        80.0,
        None,
    )]));
    let mut apps = [desktop];
    let problems = [TrayProblem::ServiceDown { port: 15721 }];
    mark_attention(&mut apps, &problems);
    let menu = model(&problems, &apps);
    assert_eq!(text_of(&menu[0]), "路由服务没在运行（端口 15721）");
    assert!(
        matches!(&menu[0], TrayEntry::Item { id, enabled: true, .. } if id == "nav:settings:routing")
    );
    assert_eq!(text_of(&menu[1]), "---");
    assert_eq!(text_of(&menu[2]), "打开 CC Switch");
    assert_eq!(
        text_of(&menu[4]),
        "Claude Desktop · 路由 · Kimi For Coding · 需要处理"
    );
    // 子菜单和其他路由应用一样以模式标题开头，服务没在跑由顶部问题区说。
    let children = children_of(&menu, &AppType::ClaudeDesktop);
    assert_eq!(text_of(&children[0]), "路由");
}

#[test]
fn problem_area_keeps_two_rows_then_says_how_many_more() {
    let problems = [
        TrayProblem::ServiceDown { port: 15721 },
        TrayProblem::AttachFailed {
            app: AppType::Claude,
            stack: false,
        },
        TrayProblem::SwitchFailed {
            app: AppType::Codex,
            reason: "config.toml 格式有误".to_string(),
        },
    ];
    let menu = model(&problems, &[]);
    assert_eq!(
        texts_of(&menu[..4]),
        [
            "路由服务没在运行（端口 15721）",
            "Claude Code：上次的路由没能接上，已回到直连",
            "还有 1 个问题，打开 CC Switch 查看",
            "---"
        ]
    );
    let switch = model(&problems[2..], &[]);
    assert_eq!(
        text_of(&switch[0]),
        "Codex 没切换成功：config.toml 格式有误"
    );
    assert!(matches!(&switch[0], TrayEntry::Item { id, .. } if id == "nav:app:codex:failed"));
}

#[test]
fn quota_title_and_almost_out_suffix_on_the_app_row() {
    let mut app = snapshot(
        AppType::Claude,
        TrayMode::Direct,
        vec![entry("official", "Claude Official")],
    );
    let quota = make_quota(
        "claude",
        true,
        vec![tier(TIER_FIVE_HOUR, 31.0), tier(TIER_SEVEN_DAY, 95.0)],
    );
    app.quota = format_subscription_quota(&zh(), &quota);
    assert_eq!(
        app_row_title(&zh(), &app),
        "Claude Code · Claude Official · 5 小时剩余 69% · 每周剩余 5% · 快用完"
    );
}

#[test]
fn app_row_title_writes_every_tier_including_the_roomy_five_hour_one() {
    // #8011：火山三档里 5 小时剩得最多，只留剩余最少两档时它总被挤掉。
    let mut app = snapshot(
        AppType::Claude,
        TrayMode::Direct,
        vec![entry("volc", "火山方舟")],
    );
    let volcengine = usage_result(
        true,
        vec![
            usage_data(Some(TIER_FIVE_HOUR), 10.0),
            usage_data(Some(TIER_WEEKLY_LIMIT), 60.0),
            usage_data(Some(TIER_MONTHLY), 70.0),
        ],
    );
    app.quota = format_script_result(&zh(), &volcengine);
    assert_eq!(
        app_row_title(&zh(), &app),
        "Claude Code · 火山方舟 · 5 小时剩余 90% · 每周剩余 40% · 每月剩余 30%"
    );
}

#[test]
fn projects_live_inside_the_app_submenu() {
    let mut app = snapshot(
        AppType::Codex,
        TrayMode::Direct,
        vec![entry("deepseek", "DeepSeek")],
    );
    app.profiles = Some(ProfileSection {
        scope: "codex",
        items: vec![
            ("p1".to_string(), "个人项目".to_string()),
            ("p2".to_string(), "公司项目".to_string()),
        ],
        current: Some("p2".to_string()),
    });
    let children = children_of(&model(&[], &[app]), &AppType::Codex);
    assert_eq!(
        texts_of(&children),
        [
            "直连",
            "DeepSeek",
            "---",
            "项目",
            "不使用项目",
            "个人项目",
            "公司项目",
            "---",
            "打开 Codex 页面"
        ]
    );
    assert!(
        matches!(&children[4], TrayEntry::Check { id, checked: false, .. } if id == "profile_none_codex")
    );
    assert!(
        matches!(&children[6], TrayEntry::Check { id, checked: true, .. } if id == "profile_codex_p2")
    );
}

#[test]
fn long_and_duplicate_names_stay_readable() {
    let long = "An Extremely Long Provider Name That Keeps Going On";
    let mut first = entry("a", "OpenAI Official");
    first.hint = Some("me@example.com".to_string());
    let second = entry("b", "OpenAI Official");
    let third = entry("c", long);
    let names = display_names(&[&first, &second, &third]);
    assert_eq!(names[0], "OpenAI Official · me@example.com");
    assert_eq!(names[1], "OpenAI Official #2");
    assert_eq!(names[2].chars().count(), MAX_NAME_CHARS);
    assert!(names[2].ends_with('…'));
}

#[test]
fn lightweight_mode_is_a_check_item() {
    let menu = build_menu_model(&en(), &MenuStatus::default(), &[], true, now());
    assert!(menu.iter().any(|entry| matches!(entry,
        TrayEntry::Check { id, checked: true, text, .. }
            if id == "lightweight_mode" && text == "Lightweight mode")));
}

#[test]
fn stack_header_falls_back_to_the_generic_word_without_a_default() {
    let mut app = snapshot(
        AppType::Claude,
        TrayMode::Stack,
        vec![entry("deepseek", "DeepSeek")],
    );
    app.current_id = None;
    app.stack_members = vec!["deepseek".to_string()];
    let children = children_of(&model(&[], &[app.clone()]), &AppType::Claude);
    assert_eq!(text_of(&children[0]), "聚合 · 默认供应商");
    app.current_id = Some("deepseek".to_string());
    let menu = build_menu_model(&en(), &MenuStatus::default(), &[app], false, now());
    let children = children_of(&menu, &AppType::Claude);
    assert_eq!(text_of(&children[0]), "Aggregation · Default: DeepSeek");
}

#[test]
fn quit_says_the_routing_service_stops_only_while_it_is_in_use() {
    let quit_text = |texts: &TrayTexts, routing: bool| {
        let status = MenuStatus {
            routing_in_use: routing,
            ..Default::default()
        };
        let menu = build_menu_model(texts, &status, &[], false, now());
        match menu.last() {
            Some(TrayEntry::Item { id, text, .. }) if id == "quit" => text.clone(),
            other => panic!("last entry is not quit: {other:?}"),
        }
    };
    assert_eq!(quit_text(&zh(), false), "退出 CC Switch");
    assert_eq!(quit_text(&zh(), true), "退出 CC Switch（路由服务会停止）");
    assert_eq!(
        quit_text(&en(), true),
        "Quit CC Switch (stops the routing service)"
    );
    for &language in crate::settings::LANGUAGES {
        let texts = TrayTexts::from_language(language);
        assert_ne!(texts.quit, texts.quit_stops_routing, "{language}");
        assert!(
            texts.quit_stops_routing.starts_with(texts.quit),
            "{language}"
        );
        assert!(texts.header_stack_default.contains("{name}"), "{language}");
        assert!(texts.tooltip_problem.contains("{problem}"), "{language}");
        for template in [
            texts.feedback_switched,
            texts.feedback_stack_default,
            texts.feedback_profile,
        ] {
            assert!(
                template.contains("{app}") && template.contains("{name}"),
                "{language}: {template}"
            );
        }
    }
}

#[test]
fn tooltip_names_the_first_problem_and_is_plain_otherwise() {
    assert_eq!(tray_tooltip(&zh(), &[]), "CC Switch");
    let problems = [
        TrayProblem::ServiceDown { port: 15721 },
        TrayProblem::SwitchFailed {
            app: AppType::Codex,
            reason: "boom".to_string(),
        },
    ];
    assert_eq!(
        tray_tooltip(&zh(), &problems),
        "CC Switch · 需要处理：路由服务没在运行（端口 15721）"
    );
    let long = [TrayProblem::SwitchFailed {
        app: AppType::Codex,
        reason: "x".repeat(500),
    }];
    assert!(tray_tooltip(&en(), &long).chars().count() <= MAX_TOOLTIP_CHARS);
}

#[test]
fn problem_dot_sits_bottom_right_with_a_clear_ring() {
    let size = 72u32;
    let pixel = |image: &Image<'_>, x: u32, y: u32| {
        let i = ((y * size + x) * 4) as usize;
        image.rgba()[i..i + 4].to_vec()
    };
    // 整张图都是不透明白色，方便看哪里被挖掉、哪里画了点。
    let base = Image::new_owned(vec![255; (size * size * 4) as usize], size, size);

    let colored = icon_with_problem_dot(&base, false);
    let dot_center = size - (size as f32 * DOT_RING_RADIUS) as u32;
    assert_eq!(
        pixel(&colored, dot_center, dot_center),
        vec![0xF7, 0x63, 0x0C, 255]
    );
    // 圆点和圈之间是透明的。
    let ring = dot_center - (size as f32 * (DOT_RADIUS + DOT_RING_RADIUS) / 2.0) as u32;
    assert_eq!(pixel(&colored, ring, dot_center)[3], 0);
    // 左上角不动。
    assert_eq!(pixel(&colored, 2, 2), vec![255, 255, 255, 255]);

    let template = icon_with_problem_dot(&base, true);
    assert_eq!(pixel(&template, dot_center, dot_center), vec![0, 0, 0, 255]);
    assert_eq!(pixel(&template, 2, 2), vec![255, 255, 255, 255]);

    // 尺寸对不上的图原样返回，不越界。
    let broken = Image::new_owned(vec![1, 2, 3], 4, 4);
    assert_eq!(icon_with_problem_dot(&broken, false).rgba(), &[1, 2, 3]);
}

#[test]
fn feedback_only_for_switches_that_need_a_client_restart() {
    let name = || "DeepSeek".to_string();
    for app in [AppType::Codex, AppType::Gemini, AppType::GrokBuild] {
        assert_eq!(
            switch_feedback(&app, TrayMode::Direct, name()),
            Some(TrayFeedback::Switched {
                app: app.clone(),
                name: name()
            })
        );
        // 路由 / 故障转移换一家立即生效。
        assert_eq!(switch_feedback(&app, TrayMode::Route, name()), None);
        assert_eq!(switch_feedback(&app, TrayMode::Failover, name()), None);
    }
    assert_eq!(
        switch_feedback(&AppType::Claude, TrayMode::Direct, name()),
        None
    );
    // Desktop 只在启动时读配置：直连、路由换一家都要重启。
    for mode in [TrayMode::Direct, TrayMode::Route] {
        assert!(matches!(
            switch_feedback(&AppType::ClaudeDesktop, mode, name()),
            Some(TrayFeedback::Switched { .. })
        ));
    }
    for app in [AppType::Claude, AppType::Codex] {
        assert!(matches!(
            switch_feedback(&app, TrayMode::Stack, name()),
            Some(TrayFeedback::StackDefault { .. })
        ));
    }
}

#[test]
fn feedback_row_is_a_grey_line_after_the_problems() {
    let status = MenuStatus {
        problems: vec![TrayProblem::ServiceDown { port: 15721 }],
        feedback: Some(TrayFeedback::Switched {
            app: AppType::Codex,
            name: "DeepSeek".to_string(),
        }),
        routing_in_use: false,
        update_ready: None,
        ..Default::default()
    };
    let menu = build_menu_model(&zh(), &status, &[], false, now());
    assert_eq!(
        texts_of(&menu[..4]),
        [
            "路由服务没在运行（端口 15721）",
            "Codex 已切换到 DeepSeek，重启 Codex 后生效",
            "---",
            "打开 CC Switch",
        ]
    );
    assert!(matches!(&menu[1], TrayEntry::Item { enabled: false, .. }));

    let only_feedback = MenuStatus {
        feedback: Some(TrayFeedback::StackDefault {
            app: AppType::Codex,
            name: "Kimi For Coding".to_string(),
        }),
        ..Default::default()
    };
    let menu = build_menu_model(&zh(), &only_feedback, &[], false, now());
    assert_eq!(
        texts_of(&menu[..3]),
        [
            "Codex 的默认供应商改为 Kimi For Coding，重启 Codex 后生效",
            "---",
            "打开 CC Switch",
        ]
    );
    assert_eq!(
        feedback_text(
            &zh(),
            &TrayFeedback::ProfileApplied {
                app: AppType::Claude,
                name: "公司项目".to_string()
            }
        ),
        "已把项目「公司项目」用到 Claude Code"
    );
    assert_eq!(
        feedback_text(
            &en(),
            &TrayFeedback::Switched {
                app: AppType::ClaudeDesktop,
                name: "DeepSeek".to_string()
            }
        ),
        "Claude Desktop switched to DeepSeek. Restart Claude Desktop to apply"
    );
}

#[test]
fn feedback_goes_away_after_the_panel_showed_it_or_two_minutes() {
    let record = |at: std::time::Instant| {
        *FEEDBACK.lock_recover() = Some(FeedbackRecord {
            feedback: TrayFeedback::Switched {
                app: AppType::Codex,
                name: "DeepSeek".to_string(),
            },
            at,
            seen: false,
        });
    };
    record(std::time::Instant::now());
    assert!(current_feedback().is_some());
    // 面板收起 = 这次面板里已经显示过。
    mark_feedback_seen();
    assert!(current_feedback().is_none());
    assert!(FEEDBACK.lock_recover().is_none());

    if let Some(at) = std::time::Instant::now().checked_sub(FEEDBACK_TTL) {
        record(at);
        assert!(current_feedback().is_none());
    }
}

// ─── 托盘 → 主界面 ───

#[test]
fn nav_ids_parse_into_navigation_requests() {
    assert_eq!(
        parse_nav_id("nav:needs:claude:pkg:with:colons"),
        Some(TrayNavigation {
            app: Some("claude".to_string()),
            intent: Some("needsRoute".to_string()),
            provider_id: Some("pkg:with:colons".to_string()),
            ..Default::default()
        })
    );
    assert_eq!(
        parse_nav_id("nav:app:claude-desktop:quota"),
        Some(TrayNavigation {
            app: Some("claude-desktop".to_string()),
            ..Default::default()
        })
    );
    assert_eq!(
        parse_nav_id("nav:add:grokbuild"),
        Some(TrayNavigation {
            app: Some("grokbuild".to_string()),
            intent: Some("add".to_string()),
            ..Default::default()
        })
    );
    assert_eq!(
        parse_nav_id("nav:settings:routing"),
        Some(TrayNavigation {
            section: Some("routing".to_string()),
            ..Default::default()
        })
    );
    assert_eq!(parse_nav_id("nav:main"), Some(TrayNavigation::default()));
    assert_eq!(parse_nav_id("nav:needs:claude"), None);
    assert_eq!(parse_nav_id("nav:app:nope"), None);
    assert_eq!(parse_nav_id("prov:claude:x"), None);
    let json = serde_json::to_value(parse_nav_id("nav:needs:codex:p1").unwrap()).unwrap();
    assert_eq!(
        json,
        serde_json::json!({"app": "codex", "intent": "needsRoute", "providerId": "p1"})
    );
}

#[test]
fn problems_drop_attach_failures_once_the_app_routes_again() {
    ATTACH_FAILURES.lock_recover().clear();
    SWITCH_FAILURES.lock_recover().clear();
    ATTACH_FAILURES
        .lock_recover()
        .push((AppType::Claude, false));
    record_switch_failure(&AppType::Codex, "boom".to_string());
    let visible = [(AppType::Claude, true), (AppType::Codex, true)];
    assert_eq!(collect_problems(None, &visible).len(), 2);
    // Claude Code 重新进入路由：「退回直连」的问题行消失。
    let rerouted = [(AppType::Claude, false), (AppType::Codex, true)];
    assert_eq!(
        collect_problems(Some(15721), &rerouted),
        [
            TrayProblem::ServiceDown { port: 15721 },
            TrayProblem::SwitchFailed {
                app: AppType::Codex,
                reason: "boom".to_string()
            }
        ]
    );
    assert!(clear_app_problems(&AppType::Codex));
    assert!(!clear_app_problems(&AppType::Codex));
    assert!(collect_problems(None, &rerouted).is_empty());
}

fn additive(added: Option<Vec<&str>>) -> AppSnapshot {
    let mut snapshot = snapshot(
        AppType::OpenCode,
        TrayMode::Additive,
        vec![entry("a", "Alpha"), entry("b", "Beta")],
    );
    snapshot.current_id = None;
    snapshot.added = added.map(|ids| ids.into_iter().map(str::to_string).collect());
    snapshot
}

fn provider(meta: serde_json::Value, settings: serde_json::Value) -> Provider {
    let mut provider = Provider::with_id("test".into(), "Test".into(), settings, None);
    provider.meta = Some(serde_json::from_value(meta).unwrap());
    provider
}

#[test]
fn managed_flag_decides_what_is_added_for_apps_without_a_live_read() {
    let db = crate::database::Database::memory().unwrap();
    let row = |id: &str, managed: serde_json::Value| {
        let mut row = provider(
            serde_json::json!({ "liveConfigManaged": managed }),
            serde_json::json!({}),
        );
        row.id = id.to_string();
        (id.to_string(), row)
    };
    let rows: indexmap::IndexMap<String, Provider> = [
        row("in", serde_json::json!(true)),
        row("out", serde_json::json!(false)),
    ]
    .into_iter()
    .collect();

    for app in [
        AppType::Mcode,
        AppType::Kimi,
        AppType::Dsh,
        AppType::WorkBuddy,
        AppType::Codebuddy,
    ] {
        assert_eq!(
            added_provider_ids(&db, &app, &rows),
            Some(vec!["in".to_string()]),
            "{app:?}"
        );
    }
}

#[test]
fn additive_rows_check_what_is_added_and_click_to_add() {
    let snapshot = additive(Some(vec!["a"]));
    assert_eq!(app_row_title(&zh(), &snapshot), "OpenCode · 已添加 1 家");
    assert_eq!(
        provider_rows(&zh(), &snapshot),
        vec![
            TrayEntry::check("prov:opencode:a", "Alpha", true, true),
            TrayEntry::check("prov:opencode:b", "Beta", true, false),
        ]
    );
    assert_eq!(
        switch_feedback(&AppType::OpenCode, TrayMode::Additive, "Beta".into()),
        Some(TrayFeedback::Added {
            app: AppType::OpenCode,
            name: "Beta".into()
        })
    );
}

#[test]
fn additive_rows_cannot_be_clicked_when_the_config_is_unreadable() {
    let snapshot = additive(None);
    assert_eq!(app_row_title(&zh(), &snapshot), "OpenCode · 读不到配置文件");
    assert_eq!(
        provider_rows(&zh(), &snapshot),
        vec![
            TrayEntry::label("info:opencode:blocked:a", "Alpha"),
            TrayEntry::label("info:opencode:blocked:b", "Beta"),
        ]
    );
}

#[test]
fn official_cards_in_additive_apps_open_the_app_and_are_not_counted_as_models() {
    let db = crate::database::Database::memory().unwrap();
    for app in [AppType::Copilot, AppType::WorkBuddy, AppType::Codebuddy] {
        let mut official = provider(
            serde_json::json!({"liveConfigManaged": true}),
            serde_json::json!({}),
        );
        official.id = "login".into();
        official.name = "Official".into();
        official.category = Some("official".into());
        let rows = [(official.id.clone(), official.clone())]
            .into_iter()
            .collect();
        assert_eq!(added_provider_ids(&db, &app, &rows), Some(vec![]));
        let login = provider_entry(&app, &official, &TrayAccountLabels::default());
        let mut snapshot = snapshot(
            app.clone(),
            TrayMode::Additive,
            vec![login, entry("custom", "Custom")],
        );
        snapshot.added = Some(vec!["custom".into()]);
        let rows = provider_rows(&en(), &snapshot);
        let card_id = format!("nav:app:{app}:card:login");
        assert_eq!(rows[0], TrayEntry::item(card_id.clone(), "Official"));
        assert_eq!(
            parse_nav_id(&card_id),
            Some(TrayNavigation {
                app: Some(app.as_str().to_string()),
                ..Default::default()
            })
        );
        assert_eq!(row_provider_id(&card_id, app.as_str()), Some("login"));
        assert_eq!(
            rows[1],
            TrayEntry::check(format!("prov:{app}:custom"), "Custom", true, true)
        );
        snapshot.added = None;
        assert_eq!(provider_rows(&en(), &snapshot)[0], rows[0]);
    }
    // Legacy Copilot login cards need no explicit official category.
    assert!(provider_identity::opens_app_page(
        &AppType::Copilot,
        &provider(serde_json::json!({}), serde_json::json!({}))
    ));
    assert!(!provider_identity::opens_app_page(
        &AppType::Copilot,
        &provider(
            serde_json::json!({}),
            serde_json::json!({"provider": {"type": "openai", "baseUrl": "https://example.com"}, "models": []}),
        )
    ));
}

struct AdditiveTrayFixture {
    previous_settings: crate::settings::AppSettings,
    _env: crate::test_support::EnvVars,
    state: AppState,
    config: std::path::PathBuf,
    _home: tempfile::TempDir,
}

impl AdditiveTrayFixture {
    fn new() -> Self {
        let home = tempfile::tempdir().unwrap();
        let env = crate::test_support::EnvVars::new().set("CC_SWITCH_TEST_HOME", home.path());
        let previous_settings = crate::settings::get_settings();
        let directory = home.path().join("opencode");
        std::fs::create_dir_all(&directory).unwrap();
        crate::settings::update_settings(crate::settings::AppSettings {
            opencode_config_dir: Some(directory.to_string_lossy().into_owned()),
            ..Default::default()
        })
        .unwrap();
        Self {
            previous_settings,
            _env: env,
            state: AppState::new(std::sync::Arc::new(
                crate::database::Database::memory().unwrap(),
            )),
            config: directory.join("opencode.json"),
            _home: home,
        }
    }

    fn save(&self, id: &str, category: Option<&str>) {
        let mut row = Provider::with_id(
            id.into(),
            id.into(),
            serde_json::json!({
                "npm": "@ai-sdk/openai-compatible", "models": {"test": {"name": "Test"}}
            }),
            None,
        );
        row.category = category.map(str::to_string);
        self.state
            .db
            .save_provider(&AppType::OpenCode, &row)
            .unwrap();
    }

    fn break_row(&self, id: &str) {
        self.state
            .db
            .conn
            .lock()
            .unwrap()
            .execute(
                "UPDATE providers SET meta = '{' WHERE app_type = 'opencode' AND id = ?1",
                [id],
            )
            .unwrap();
    }
}

impl Drop for AdditiveTrayFixture {
    fn drop(&mut self) {
        crate::settings::update_settings(self.previous_settings.clone()).unwrap();
    }
}

#[test]
#[serial_test::serial]
fn all_apps_include_antigravity_once_with_its_selected_provider_card() {
    let fixture = AdditiveTrayFixture::new();
    for id in ["other", "selected"] {
        let provider = Provider::with_id(
            id.into(),
            id.into(),
            serde_json::json!({"env": {}, "config": {}}),
            None,
        );
        fixture
            .state
            .db
            .save_provider(&AppType::Agy, &provider)
            .unwrap();
    }
    crate::settings::set_current_provider(&AppType::Agy, Some("selected")).unwrap();

    let model = collect_panel_model(&fixture.state).unwrap();
    let apps: Vec<&str> = model.apps.iter().map(|app| app.app.as_str()).collect();
    let expected: Vec<&str> = TRAY_APPS.iter().map(AppType::as_str).collect();
    assert_eq!(apps, expected);
    let agy = model.apps.iter().find(|app| app.app == "agy").unwrap();
    assert_eq!(agy.current.as_deref(), Some("selected"));
    let texts = TrayTexts::current();
    assert_eq!(agy.mode, texts.header_direct);
    assert_eq!(agy.header.as_deref(), Some(texts.header_direct));
    let selected = agy
        .rows
        .iter()
        .find(|row| row.id == "prov:agy:selected")
        .unwrap();
    assert!(selected.enabled && selected.checked);
    let other = agy
        .rows
        .iter()
        .find(|row| row.id == "prov:agy:other")
        .unwrap();
    assert!(other.enabled && !other.checked);
}

#[test]
#[serial_test::serial]
fn tray_adds_readable_providers_even_when_another_row_is_broken_and_never_removes() {
    let fixture = AdditiveTrayFixture::new();
    fixture.save("good", None);
    fixture.save("broken", None);
    fixture.break_row("broken");
    assert!(matches!(
        add_provider_from_tray(&fixture.state, &AppType::OpenCode, "good").unwrap(),
        ClickOutcome::Switched {
            mode: TrayMode::Additive,
            ..
        }
    ));
    assert!(crate::opencode_config::get_providers()
        .unwrap()
        .contains_key("good"));
    let saved = std::fs::read(&fixture.config).unwrap();
    assert!(matches!(
        add_provider_from_tray(&fixture.state, &AppType::OpenCode, "good").unwrap(),
        ClickOutcome::Unchanged
    ));
    assert_eq!(std::fs::read(&fixture.config).unwrap(), saved);
    assert!(add_provider_from_tray(&fixture.state, &AppType::OpenCode, "broken").is_err());
}

#[test]
#[serial_test::serial]
fn tray_add_does_not_overwrite_an_unreadable_live_config() {
    let fixture = AdditiveTrayFixture::new();
    fixture.save("good", None);
    std::fs::write(&fixture.config, "{broken").unwrap();
    assert!(matches!(
        add_provider_from_tray(&fixture.state, &AppType::OpenCode, "good").unwrap(),
        ClickOutcome::Unchanged
    ));
    assert_eq!(std::fs::read_to_string(&fixture.config).unwrap(), "{broken");
}

#[test]
#[serial_test::serial]
fn omo_membership_uses_its_category_and_ignores_unreadable_rows() {
    let fixture = AdditiveTrayFixture::new();
    fixture.save("model", None);
    fixture.save("omo", Some("omo"));
    fixture.save("broken", Some("omo-slim"));
    fixture
        .state
        .db
        .set_omo_provider_current(&AppType::OpenCode, "broken", "omo-slim")
        .unwrap();
    fixture.break_row("broken");
    std::fs::write(&fixture.config, r#"{"provider":{"model":{},"omo":{}}}"#).unwrap();
    let rows = fixture
        .state
        .db
        .get_provider_rows(&AppType::OpenCode)
        .unwrap()
        .readable;
    assert_eq!(
        added_provider_ids(&fixture.state.db, &AppType::OpenCode, &rows),
        Some(vec!["model".into()])
    );
    fixture
        .state
        .db
        .set_omo_provider_current(&AppType::OpenCode, "omo", "omo")
        .unwrap();
    let ids = added_provider_ids(&fixture.state.db, &AppType::OpenCode, &rows).unwrap();
    assert_eq!(ids.len(), 2);
    assert!(ids.contains(&"model".into()));
    assert!(ids.contains(&"omo".into()));
}

#[test]
#[serial_test::serial]
fn external_membership_changes_invalidate_the_native_menu_status() {
    let fixture = AdditiveTrayFixture::new();
    fixture.save("model", None);
    std::fs::write(&fixture.config, r#"{"provider":{"model":{}}}"#).unwrap();
    let (_, before) = collect_status(&fixture.state, &en()).unwrap();
    assert_eq!(
        collect_status(&fixture.state, &en()).unwrap().1,
        before,
        "unchanged configs must not keep rebuilding an open menu"
    );
    std::fs::write(&fixture.config, "{}").unwrap();
    let (_, removed) = collect_status(&fixture.state, &en()).unwrap();
    assert_ne!(before, removed);
    std::fs::write(&fixture.config, "{broken").unwrap();
    let (_, unreadable) = collect_status(&fixture.state, &en()).unwrap();
    assert_ne!(removed, unreadable);
    std::fs::write(&fixture.config, "{}").unwrap();
    assert_eq!(collect_status(&fixture.state, &en()).unwrap().1, removed);
}

struct ZCodeTrayFixture {
    previous_settings: crate::settings::AppSettings,
    _env: crate::test_support::EnvVars,
    db: crate::database::Database,
    config: std::path::PathBuf,
    _home: tempfile::TempDir,
}

impl ZCodeTrayFixture {
    fn new() -> Self {
        let home = tempfile::tempdir().unwrap();
        let env = crate::test_support::EnvVars::new().set("CC_SWITCH_TEST_HOME", home.path());
        let previous_settings = crate::settings::get_settings();
        let zcode_dir = home.path().join("zcode");
        let v2_dir = zcode_dir.join("v2");
        std::fs::create_dir_all(&v2_dir).unwrap();
        crate::settings::update_settings(crate::settings::AppSettings {
            zcode_config_dir: Some(zcode_dir.to_string_lossy().into_owned()),
            ..Default::default()
        })
        .unwrap();
        Self {
            previous_settings,
            _env: env,
            db: crate::database::Database::memory().unwrap(),
            config: v2_dir.join("provider_config.json"),
            _home: home,
        }
    }
}

impl Drop for ZCodeTrayFixture {
    fn drop(&mut self) {
        crate::settings::update_settings(self.previous_settings.clone()).unwrap();
    }
}

#[test]
#[serial_test::serial]
fn zcode_membership_reads_live_config_and_disables_when_unreadable() {
    let fixture = ZCodeTrayFixture::new();
    let mut rows = indexmap::IndexMap::new();
    for id in ["z1", "z2"] {
        let mut row = provider(serde_json::json!({}), serde_json::json!({}));
        row.id = id.to_string();
        rows.insert(id.to_string(), row);
    }

    assert_eq!(
        added_provider_ids(&fixture.db, &AppType::ZCode, &rows),
        Some(vec![])
    );

    std::fs::write(
        &fixture.config,
        r#"{"config":{"providerConfigRules":{"providerRules":[{"providerId":"z1","config":{}},{"providerId":"external","config":{}}]}}}"#,
    )
    .unwrap();
    assert_eq!(
        added_provider_ids(&fixture.db, &AppType::ZCode, &rows),
        Some(vec!["z1".to_string()])
    );

    std::fs::write(&fixture.config, "{broken").unwrap();
    assert_eq!(
        added_provider_ids(&fixture.db, &AppType::ZCode, &rows),
        None
    );
}

// ─── Antigravity ───

fn agy_official_provider(account_id: Option<&str>, enabled: Option<bool>) -> Provider {
    serde_json::from_value(serde_json::json!({
        "id": "agy-official",
        "name": "Google Official",
        "settingsConfig": {"env": {}, "config": {}},
        "category": "official",
        "websiteUrl": "https://antigravity.google",
        "meta": {
            "authBinding": account_id.map(|id| serde_json::json!({
                "source": "managed_account",
                "authProvider": "agy_oauth",
                "accountId": id
            })),
            "usage_script": enabled.map(|enabled| serde_json::json!({
                "enabled": enabled,
                "language": "javascript",
                "code": "",
                "templateType": "official_subscription"
            }))
        }
    }))
    .unwrap()
}

#[test]
fn agy_official_card_hint_shows_only_its_bound_account() {
    let accounts = TrayAccountLabels {
        agy: HashMap::from([("acct-1".to_string(), "me@gmail.test".to_string())]),
        ..Default::default()
    };
    assert_eq!(
        provider_hint(
            &AppType::Agy,
            &agy_official_provider(Some("acct-1"), None),
            &accounts
        )
        .as_deref(),
        Some("me@gmail.test")
    );
    // 没绑号的跟随 agy 当前登录，绑的号不在本机：都退回官网域名
    for provider in [
        agy_official_provider(None, None),
        agy_official_provider(Some("gone"), None),
    ] {
        assert_eq!(
            provider_hint(&AppType::Agy, &provider, &accounts).as_deref(),
            Some("antigravity.google")
        );
    }
}

#[test]
fn agy_official_card_quota_defaults_on_and_reads_that_account() {
    // 没存过用量配置的官方卡默认查（自动导入的 default 卡就是这样，4.0.45 起托盘因此一家都不显示）
    assert_eq!(
        resolved_key(&AppType::Agy, &agy_official_provider(Some("acct-1"), None)),
        Some(QuotaSourceKey::account(QuotaAccountService::Agy, "acct-1"))
    );
    assert_eq!(
        resolved_key(&AppType::Agy, &agy_official_provider(None, None)),
        Some(QuotaSourceKey::client_login(AppType::Agy))
    );
    // 用户关掉的不查
    assert_eq!(
        resolved_key(&AppType::Agy, &agy_official_provider(None, Some(false))),
        None
    );
    assert_eq!(
        resolved_key(
            &AppType::Agy,
            &agy_official_provider(Some("acct-1"), Some(false))
        ),
        None
    );
    assert_eq!(
        resolved_key(
            &AppType::Agy,
            &agy_official_provider(Some("acct-1"), Some(true))
        ),
        Some(account_key(QuotaAccountService::Agy, "acct-1"))
    );
    // 没绑号的官方卡读 agy 当前登录的应用级订阅缓存
    assert_eq!(
        resolved_key(&AppType::Agy, &agy_official_provider(None, Some(true))),
        Some(QuotaSourceKey::client_login(AppType::Agy))
    );
}

#[test]
fn agy_switch_feedback_says_the_desktop_app_needs_a_restart() {
    let feedback =
        switch_feedback(&AppType::Agy, TrayMode::Direct, "Relay".to_string()).expect("feedback");
    assert_eq!(
        feedback_text(&zh(), &feedback),
        "Antigravity 已切换到 Relay，重启 Antigravity 后生效"
    );
}

#[test]
fn agy_quota_shows_every_window_including_the_weekly_limits() {
    use crate::services::subscription_agy as agy;
    let quota = make_quota(
        "agy",
        true,
        vec![
            tier(agy::TIER_AGY_GEMINI_FIVE_HOUR, 10.0),
            tier(agy::TIER_AGY_GEMINI_WEEKLY, 60.0),
            tier(agy::TIER_AGY_GEMINI_ARGON_WEEKLY, 0.0),
            tier(agy::TIER_AGY_THIRD_PARTY_FIVE_HOUR, 95.0),
            tier(agy::TIER_AGY_THIRD_PARTY_WEEKLY, 30.0),
        ],
    );
    let (text, almost_out) = title(format_subscription_quota(&en(), &quota)).expect("lines");
    // 每档各一行：周限不再被同模型的 5 小时档挤掉
    assert_eq!(
        text,
        "Gemini 5-hour 90% left · Gemini weekly 40% left · Claude 5-hour 5% left · \
         Claude weekly 70% left · Argon weekly 100% left"
    );
    assert!(almost_out);
    let (text, _) = title(format_subscription_quota(&zh(), &quota)).expect("lines");
    assert!(text.contains("Gemini 每周"), "{text}");
    assert!(text.contains("Claude 每周"), "{text}");
}

#[test]
fn shown_tray_apps_follow_app_page_order_and_visibility() {
    let settings = crate::settings::AppSettings {
        app_order: Some(
            ["opencode", "agy", "codex", "claude"]
                .map(String::from)
                .to_vec(),
        ),
        visible_apps: Some(crate::settings::VisibleApps {
            claude_desktop: false,
            ..Default::default()
        }),
        ..Default::default()
    };
    // 全部应用（含累加式）都按 appOrder 进托盘；Claude Desktop 被隐藏；没排过的应用
    // 跟在默认顺序里它们前一个应用之后
    assert_eq!(
        shown_tray_apps(&settings),
        vec![
            AppType::OpenCode,
            AppType::OpenClaw,
            AppType::Hermes,
            AppType::Pi,
            AppType::Mcode,
            AppType::Kimi,
            AppType::Dsh,
            AppType::Agy,
            AppType::Omp,
            AppType::Copilot,
            AppType::WorkBuddy,
            AppType::Codebuddy,
            AppType::ZCode,
            AppType::Qoder,
            AppType::Codex,
            AppType::Gemini,
            AppType::GrokBuild,
            AppType::Claude,
        ]
    );
    assert_eq!(
        shown_tray_apps(&crate::settings::AppSettings::default()),
        TRAY_APPS.to_vec()
    );
}

#[test]
fn indicator_update_skips_initial_default_tooltip_and_tracks_problem_transitions() {
    let mut applied: Option<(bool, String)> = None;

    // 启动首轮无问题：TrayIconBuilder 已设默认提示，不重复调用 set_icon / set_tooltip
    assert_eq!(
        plan_indicator_update(&mut applied, false, DEFAULT_TRAY_TOOLTIP.to_string(), true),
        (false, false)
    );
    assert_eq!(applied, Some((false, DEFAULT_TRAY_TOOLTIP.to_string())));

    // 同一状态再次同步：完全跳过
    assert_eq!(
        plan_indicator_update(&mut applied, false, DEFAULT_TRAY_TOOLTIP.to_string(), true),
        (false, false)
    );

    // 出现问题：图标和提示都需要更新
    let problem_tip = "CC Switch · 需要处理：路由服务没在运行".to_string();
    assert_eq!(
        plan_indicator_update(&mut applied, true, problem_tip.clone(), true),
        (true, true)
    );
    assert_eq!(applied, Some((true, problem_tip.clone())));

    // 问题恢复：图标和提示都需要恢复
    assert_eq!(
        plan_indicator_update(&mut applied, false, DEFAULT_TRAY_TOOLTIP.to_string(), true),
        (true, true)
    );

    // macOS 禁用提示时只更新图标圆点
    let mut mac_applied: Option<(bool, String)> = None;
    assert_eq!(
        plan_indicator_update(&mut mac_applied, false, String::new(), false),
        (false, false)
    );
    assert_eq!(
        plan_indicator_update(&mut mac_applied, true, String::new(), false),
        (true, false)
    );
}

/// 账号标签读的是卡片的身份（`provider_identity::identify`），和主界面卡片副标题同一份。
/// 这几种卡最容易两边各说各的。
#[test]
fn account_hints_follow_the_card_identity() {
    let accounts = TrayAccountLabels {
        claude: HashMap::from([("acct-1".to_string(), "me@example.com".to_string())]),
        copilot: HashMap::from([("gh-1".to_string(), "octocat".to_string())]),
        xai: HashMap::from([("xai-1".to_string(), "grok@x.ai".to_string())]),
        agy: HashMap::from([("agy-1".to_string(), "me@gmail.test".to_string())]),
        quota: QuotaRuntime {
            copilot_default_account: Some("gh-1".to_string()),
            agy_current_account: Some("agy-1".to_string()),
            agy_can_switch: true,
            ..Default::default()
        },
        ..Default::default()
    };
    let card = |value: serde_json::Value| -> Provider { serde_json::from_value(value).unwrap() };

    // 只按旧地址认出的卡（没写 providerType、没有 Copilot 用量模板）：卡片写网址，托盘也写
    let legacy_url = card(serde_json::json!({
        "id": "legacy-copilot",
        "name": "Copilot",
        "websiteUrl": "https://github.com/features/copilot",
        "settingsConfig": { "env": { "ANTHROPIC_BASE_URL": "https://api.githubcopilot.com" } },
    }));
    assert_eq!(
        provider_hint(&AppType::Claude, &legacy_url, &accounts).as_deref(),
        Some("github.com")
    );

    // 没绑号的 Antigravity 官方卡跟 agy 当前登录：托盘手头只有上一次读到的登录，不写它
    assert_eq!(
        provider_hint(&AppType::Agy, &agy_official_provider(None, None), &accounts).as_deref(),
        Some("antigravity.google")
    );
    // 绑了号的照写
    assert_eq!(
        provider_hint(
            &AppType::Agy,
            &agy_official_provider(Some("agy-1"), None),
            &accounts
        )
        .as_deref(),
        Some("me@gmail.test")
    );

    // 用量模板还留着 Copilot 的 Codex OAuth 旧卡：写它实际用的 ChatGPT 账号，读不到也不
    // 换成 GitHub 账号
    let codex_stale = |account_id: &str| {
        card(serde_json::json!({
            "id": "claude-codex",
            "name": "Codex",
            "websiteUrl": "https://openai.com/chatgpt/pricing",
            "settingsConfig": { "env": { "ANTHROPIC_BASE_URL": "https://chatgpt.com/backend-api/codex" } },
            "meta": {
                "providerType": "codex_oauth",
                "authBinding": {
                    "source": "managed_account",
                    "authProvider": "codex_oauth",
                    "accountId": account_id
                },
                "usage_script": {
                    "enabled": true,
                    "language": "javascript",
                    "code": "",
                    "templateType": "github_copilot"
                }
            },
        }))
    };
    let with_codex = TrayAccountLabels {
        codex: HashMap::from([("cx-1".to_string(), "work@openai.test".to_string())]),
        copilot: HashMap::from([("gh-1".to_string(), "octocat".to_string())]),
        quota: QuotaRuntime {
            copilot_default_account: Some("gh-1".to_string()),
            ..Default::default()
        },
        ..Default::default()
    };
    assert_eq!(
        provider_hint(&AppType::Claude, &codex_stale("cx-1"), &with_codex).as_deref(),
        Some("work@openai.test")
    );
    assert_eq!(
        provider_hint(&AppType::Claude, &codex_stale("deleted"), &with_codex).as_deref(),
        Some("openai.com")
    );

    // 没写 category、也没有自定义地址的 Claude 卡是官方卡：绑的号照写
    let claude_no_category = card(serde_json::json!({
        "id": "claude-bound",
        "name": "Claude",
        "websiteUrl": "https://www.anthropic.com",
        "settingsConfig": { "env": {} },
        "meta": { "authBinding": {
            "source": "managed_account",
            "authProvider": "claude_official",
            "accountId": "acct-1"
        } },
    }));
    assert_eq!(
        provider_hint(&AppType::Claude, &claude_no_category, &accounts).as_deref(),
        Some("me@example.com")
    );

    // 用量模板还留着 Copilot 的 xAI OAuth 旧卡：先写 GitHub 账号，读不到时退到 xAI 账号
    let stale_template = card(serde_json::json!({
        "id": "claude-xai",
        "name": "xAI (Grok)",
        "websiteUrl": "https://x.ai/grok",
        "settingsConfig": { "env": { "ANTHROPIC_BASE_URL": "https://relay.example" } },
        "meta": {
            "providerType": "xai_oauth",
            "authBinding": {
                "source": "managed_account",
                "authProvider": "xai_oauth",
                "accountId": "xai-1"
            },
            "usage_script": {
                "enabled": true,
                "language": "javascript",
                "code": "",
                "templateType": "github_copilot"
            }
        },
    }));
    assert_eq!(
        provider_hint(&AppType::Claude, &stale_template, &accounts).as_deref(),
        Some("octocat")
    );
    let no_github = TrayAccountLabels {
        copilot: HashMap::new(),
        quota: QuotaRuntime::default(),
        ..accounts
    };
    assert_eq!(
        provider_hint(&AppType::Claude, &stale_template, &no_github).as_deref(),
        Some("grok@x.ai")
    );
}

#[test]
fn panel_quota_emits_short_labels_and_distinguishes_monthly_and_kimi_tiers() {
    use crate::services::subscription as s;
    use crate::services::subscription_agy as agy;

    let now = chrono::Local::now();

    let monthly_quota = make_quota(
        "test",
        true,
        vec![
            tier(s::TIER_FIVE_HOUR, 10.0),
            tier(s::TIER_WEEKLY_LIMIT, 20.0),
            tier(s::TIER_MONTHLY, 30.0),
            tier(s::TIER_KIMI_MONTHLY_TOTAL, 40.0),
            tier(s::TIER_KIMI_MONTHLY_CODE, 50.0),
            tier(s::TIER_CREDITS, 60.0),
        ],
    );

    let en_view = format_subscription_quota(&en(), &monthly_quota).expect("en lines");
    let en_panel = panel_quota(&en(), &en_view, now, Some(2));
    let en_labels: Vec<_> = en_panel
        .lines
        .iter()
        .map(|line| line.short_label.as_deref())
        .collect();
    assert_eq!(
        en_labels,
        vec![
            Some("5h"),
            Some("7d"),
            Some("Mo"),
            Some("Mo total"),
            Some("Mo code"),
            Some("Credits"),
        ]
    );
    assert_eq!(en_panel.reset_credits, Some(2));
    assert!(!en_panel.shows_used);

    // 滚动 30 天窗口与自然月区分
    let thirty_day_quota = make_quota("codex", true, vec![tier(s::TIER_THIRTY_DAY, 25.0)]);
    let thirty_en = panel_quota(
        &en(),
        &format_subscription_quota(&en(), &thirty_day_quota).expect("30d en"),
        now,
        None,
    );
    assert_eq!(thirty_en.lines[0].short_label.as_deref(), Some("30d"));

    // Antigravity & Gemini 模型短名
    let model_quota = make_quota(
        "agy",
        true,
        vec![
            tier(s::TIER_GEMINI_PRO, 10.0),
            tier(s::TIER_GEMINI_FLASH, 20.0),
            tier(s::TIER_GEMINI_FLASH_LITE, 30.0),
            tier(agy::TIER_AGY_GEMINI_FIVE_HOUR, 15.0),
            tier(agy::TIER_AGY_GEMINI_WEEKLY, 5.0),
            tier(agy::TIER_AGY_THIRD_PARTY_FIVE_HOUR, 25.0),
            tier(agy::TIER_AGY_THIRD_PARTY_WEEKLY, 45.0),
            tier(agy::TIER_AGY_GEMINI_ARGON_WEEKLY, 35.0),
        ],
    );
    let model_panel = panel_quota(
        &zh(),
        &format_subscription_quota(&zh(), &model_quota).expect("models"),
        now,
        None,
    );
    let model_labels: Vec<_> = model_panel
        .lines
        .iter()
        .map(|line| line.short_label.as_deref())
        .collect();
    assert_eq!(
        model_labels,
        vec![
            Some("Pro"),
            Some("Flash"),
            Some("Lite"),
            Some("Gemini 5h"),
            Some("Gemini 7d"),
            Some("Claude 5h"),
            Some("Claude 7d"),
            Some("Argon 7d"),
        ]
    );

    // 余额行没有 short_label
    let balance = format_script_result(
        &zh(),
        &usage_result(
            true,
            vec![crate::provider::UsageData {
                plan_name: None,
                extra: None,
                is_valid: None,
                invalid_message: None,
                total: None,
                used: None,
                remaining: Some(4.2),
                unit: Some("CNY".to_string()),
            }],
        ),
    )
    .expect("balance");
    let balance_panel = panel_quota(&zh(), &balance, now, None);
    assert_eq!(balance_panel.lines[0].short_label, None);
}

#[test]
fn panel_quota_serializes_shows_used_only_when_enabled() {
    use crate::services::subscription as s;

    let now = chrono::Local::now();
    let quota = make_quota("claude", true, vec![tier(s::TIER_FIVE_HOUR, 35.0)]);

    let left_texts = en();
    let left_view = format_subscription_quota(&left_texts, &quota).expect("left");
    let left_json = serde_json::to_value(panel_quota(&left_texts, &left_view, now, None)).unwrap();
    assert!(left_json.get("showsUsed").is_none());
    assert_eq!(left_json["lines"][0]["shortLabel"], "5h");

    let used_texts = TrayTexts {
        quota_used: true,
        ..en()
    };
    let used_view = format_subscription_quota(&used_texts, &quota).expect("used");
    let used_json = serde_json::to_value(panel_quota(&used_texts, &used_view, now, None)).unwrap();
    assert_eq!(used_json["showsUsed"], serde_json::json!(true));
    assert_eq!(used_json["lines"][0]["shortLabel"], "5h");
}

/// CodeBuddy / WorkBuddy 的额度托盘不画：查到了不画，没查到（瞬时失败、确定性失败）也不写
/// 「额度查询失败」——不然这两个应用的行上只会出现失败、永远不出现额度。
#[test]
fn codebuddy_and_workbuddy_quota_is_never_written_in_the_tray_even_when_it_failed() {
    use crate::services::quota::QuotaFetchError;
    use crate::services::workbuddy_account::WorkBuddyQuota;

    let texts = zh();
    for service in [
        QuotaAccountService::Codebuddy,
        QuotaAccountService::Workbuddy,
    ] {
        let key = account_key(service, "acct");
        for error in [
            QuotaFetchError::transient("timed out"),
            QuotaFetchError::config("boom"),
            QuotaFetchError::login_expired("expired"),
        ] {
            let store = QuotaStore::new();
            store.seed_fetch_error(key.clone(), &error);
            let presentation = quota::view_for_key(&store, &key).expect("entry");
            assert_eq!(
                presentation.status,
                QuotaViewStatus::Failed,
                "{service:?} {error:?}：展示模型照常说失败"
            );
            assert_eq!(
                cached_usage_view(&store, &texts, Some(&key)),
                None,
                "{service:?} {error:?}"
            );
        }
    }

    // 查到了同样不画
    let store = QuotaStore::new();
    let key = account_key(QuotaAccountService::Workbuddy, "acct");
    store.seed(
        key.clone(),
        WorkBuddyQuota {
            snapshot: Some(
                serde_json::from_value(serde_json::json!({
                    "total": 10.0, "remaining": 4.0, "used": 6.0, "queriedAt": 1
                }))
                .expect("snapshot fixture"),
            ),
            current: true,
            unavailable: None,
            error: None,
        },
    );
    assert_eq!(cached_usage_view(&store, &texts, Some(&key)), None);

    // 别的形状的瞬时失败照旧按失败写
    let store = QuotaStore::new();
    let key = account_key(QuotaAccountService::Codex, "acct");
    store.seed_error(key.clone(), "timed out");
    assert_eq!(
        cached_usage_view(&store, &texts, Some(&key)),
        Some(QuotaView::Failed(QuotaFailure::Other))
    );
}
