use super::*;
use crate::provider::{UsageData, UsageResult};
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

#[test]
#[serial_test::serial]
fn tray_shows_native_and_locally_bound_official_cards() {
    let _home = crate::test_support::TestHome::new();
    let state = AppState::new(std::sync::Arc::new(
        crate::database::Database::memory().unwrap(),
    ));
    for (id, account) in [
        ("native", None),
        ("local", Some("saved")),
        ("foreign", Some("missing")),
    ] {
        let mut card = claude_bound_provider(account, None);
        card.id = id.into();
        state.db.save_provider(&AppType::Claude, &card).unwrap();
    }
    let accounts = TrayAccountLabels {
        claude: HashMap::from([("saved".to_string(), "Local".to_string())]),
        ..Default::default()
    };
    let snapshot = collect_app_snapshot(
        &state,
        &en(),
        &crate::settings::AppSettings::default(),
        &AppType::Claude,
        None,
        &[],
        &accounts,
    )
    .unwrap();
    let ids: HashSet<_> = snapshot.providers.iter().map(|p| p.id.as_str()).collect();
    assert_eq!(ids, HashSet::from(["local", "native"]));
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
            "WorkBuddy Code",
            "ZCode",
            "Qoder CLI",
            "Step Code",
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
    for app in [AppType::Codex, AppType::Claude, AppType::GrokBuild] {
        assert_eq!(
            tray_usage_source(&app, &copilot),
            Some(TrayUsageSource::Script)
        );
    }
    assert!(auto_refresh_allowed(
        &TrayUsageSource::Script,
        &copilot,
        false
    ));
    assert!(!auto_refresh_allowed(
        &TrayUsageSource::Script,
        &copilot,
        true
    ));

    // 缓存里有 Copilot 结果时面板行 / 在用行都能读到
    let cache = UsageCache::new();
    cache.put_script(
        AppType::Codex,
        "copilot".to_string(),
        UsageResult {
            success: true,
            data: Some(vec![UsageData {
                plan_name: Some("copilot_pro".to_string()),
                remaining: Some(180.0),
                remaining_kind: None,
                total: Some(300.0),
                used: Some(120.0),
                unit: Some(COPILOT_UNIT_PREMIUM.to_string()),
                is_valid: Some(true),
                pace_window: Default::default(),
                invalid_message: None,
                extra: None,
                card_text: None,
            }]),
            error: None,
        },
    );
    assert!(usage_view(&cache, &zh(), &AppType::Codex, &copilot, "copilot").is_some());
}

#[test]
fn manual_only_quota_skips_official_accounts_but_not_third_party_scripts() {
    let any_provider = script_provider("balance", None);
    let official = [
        TrayUsageSource::ManagedCodex("acct".into()),
        TrayUsageSource::ClaudeAccount("acct".into()),
        TrayUsageSource::Subscription,
    ];
    for source in &official {
        assert!(auto_refresh_allowed(source, &any_provider, false));
        assert!(!auto_refresh_allowed(source, &any_provider, true));
    }

    // 脚本路径里查官方账号的：Copilot 卡、xAI OAuth（官方订阅模板）。
    let copilot = script_provider("github_copilot", Some("github_copilot"));
    let xai = script_provider("official_subscription", Some("xai_oauth"));
    for provider in [&copilot, &xai] {
        assert_eq!(
            tray_usage_source(&AppType::Claude, provider),
            Some(TrayUsageSource::Script)
        );
        assert!(auto_refresh_allowed(
            &TrayUsageSource::Script,
            provider,
            false
        ));
        assert!(!auto_refresh_allowed(
            &TrayUsageSource::Script,
            provider,
            true
        ));
    }

    // 第三方余额 / 套餐脚本不是官方账号，照常刷新。
    for template in ["balance", "token_plan", "custom"] {
        let provider = script_provider(template, None);
        assert!(auto_refresh_allowed(
            &TrayUsageSource::Script,
            &provider,
            true
        ));
    }
}

fn make_quota(tool: &str, success: bool, tiers: Vec<QuotaTier>) -> SubscriptionQuota {
    SubscriptionQuota {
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
        pace_window: Default::default(),
        max_value_usd: None,
    }
}

fn usage_data(plan_name: Option<&str>, utilization: f64) -> UsageData {
    UsageData {
        plan_name: plan_name.map(String::from),
        extra: None,
        card_text: None,
        is_valid: Some(true),
        pace_window: Default::default(),
        invalid_message: None,
        total: Some(100.0),
        used: Some(utilization),
        remaining: Some(100.0 - utilization),
        remaining_kind: None,
        unit: Some("%".to_string()),
    }
}

fn usage_result(success: bool, data: Vec<UsageData>) -> UsageResult {
    UsageResult {
        success,
        data: if data.is_empty() { None } else { Some(data) },
        error: None,
    }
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
    let Some(QuotaView::Lines { lines, .. }) = format_subscription_quota(&en(), &quota) else {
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
    let Some(QuotaView::Lines { lines, .. }) = format_script_result(&zh(), &result, 123) else {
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
    let Some(QuotaView::Lines { lines, .. }) = format_script_result(&zh(), &volcengine, 123) else {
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
        format_script_result(&en(), &result, quota.queried_at.unwrap()),
        format_subscription_quota(&en(), &quota)
    );
}

#[test]
fn card_text_overrides_script_amounts_but_keeps_warnings_and_expiry() {
    let data = |value| serde_json::from_value::<UsageData>(value).unwrap();
    let used = data(serde_json::json!({
        "planName": TIER_FIVE_HOUR, "used": 3208800, "unit": "tokens",
        "cardText": " 3.21M tokens ", "extra": "Daily usage"
    }));
    let key = data(serde_json::json!({
        "remainingKind": "keyLimit", "remaining": 2, "total": 100, "cardText": "Low"
    }));
    let view = format_script_result(&en(), &usage_result(true, vec![used, key]), 123);
    assert_eq!(
        title(view.clone()),
        Some(("3.21M tokens · Low".into(), true))
    );
    let panel = panel_quota(&en(), &view.unwrap(), now());
    assert_eq!(panel.lines[1].left, Some(2.0));
    assert!(panel.lines[1].warn);

    let balance = data(serde_json::json!({"remaining": 12, "cardText": "Today"}));
    let line = plan_line(&en(), &balance).unwrap();
    assert_eq!(line.text, "Today");
    assert_eq!(line.emphasis, None);

    let expired = data(serde_json::json!({"isValid": false, "remaining": 0, "cardText": "Today"}));
    assert_eq!(plan_line(&en(), &expired).unwrap().text, en().plan_expired);
    let blank = data(serde_json::json!({"remaining": 12, "cardText": " "}));
    assert_eq!(plan_line(&zh(), &blank).unwrap().text, "余额 12.00");
}

#[test]
fn balance_is_shown_and_never_warns_before_running_out() {
    let balance = |remaining: f64, total: Option<f64>| UsageData {
        plan_name: Some("CNY".to_string()),
        extra: None,
        card_text: None,
        is_valid: Some(true),
        pace_window: Default::default(),
        invalid_message: None,
        total,
        used: None,
        remaining: Some(remaining),
        remaining_kind: None,
        unit: Some("CNY".to_string()),
    };
    let one = |data| {
        title(format_script_result(
            &zh(),
            &usage_result(true, vec![data]),
            123,
        ))
    };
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

    // 无论正余额、零余额还是欠费，托盘面板都不画进度条（left 为 None）且始终携带金额，
    // 便于单行余额统一收进标题行右侧；零余额与欠费通过 warn 标色区分。
    let panel_line = |data| {
        let view = format_script_result(&zh(), &usage_result(true, vec![data]), 123).unwrap();
        let panel = panel_quota(&zh(), &view, now());
        panel.lines.into_iter().next().unwrap()
    };
    let positive = panel_line(balance(82.1, None));
    assert_eq!(positive.left, None);
    assert!(!positive.warn);
    assert_eq!(positive.emphasis.as_deref(), Some("82.10 CNY"));

    let zero = panel_line(balance(0.0, Some(100.0)));
    assert_eq!(zero.left, None);
    assert!(zero.warn);
    assert_eq!(zero.emphasis.as_deref(), Some("0.00 CNY"));

    let negative = panel_line(balance(-24.96, None));
    assert_eq!(negative.left, None);
    assert!(negative.warn);
    assert_eq!(negative.emphasis.as_deref(), Some("-24.96 CNY"));
}

#[test]
fn openrouter_key_limit_follows_quota_display_setting() {
    let key_limit = |remaining: f64, total: f64, used: f64| UsageData {
        plan_name: Some("OpenRouter".to_string()),
        extra: None,
        card_text: None,
        is_valid: Some(true),
        pace_window: Default::default(),
        invalid_message: None,
        total: Some(total),
        used: Some(used),
        remaining: Some(remaining),
        remaining_kind: Some(RemainingKind::KeyLimit),
        unit: Some("USD".to_string()),
    };
    assert_eq!(
        title(format_script_result(
            &en(),
            &usage_result(true, vec![key_limit(42.5, 50.0, 7.5)]),
            123
        )),
        Some(("Key left 42.50 USD".to_string(), false))
    );

    let used_texts = TrayTexts {
        quota_used: true,
        ..en()
    };
    assert_eq!(
        title(format_script_result(
            &used_texts,
            &usage_result(true, vec![key_limit(42.5, 50.0, 7.5)]),
            123
        )),
        Some(("Used 7.50 USD".to_string(), false))
    );

    let view = format_script_result(
        &used_texts,
        &usage_result(true, vec![key_limit(42.5, 50.0, 7.5)]),
        123,
    )
    .unwrap();
    let panel = panel_quota(&used_texts, &view, now());
    assert_eq!(panel.lines[0].left, Some(85.0));
    assert!(!panel.lines[0].warn);
    assert!(panel.shows_used);

    assert_eq!(
        title(format_script_result(
            &en(),
            &usage_result(true, vec![key_limit(5.0, 100.0, 95.0)]),
            123
        )),
        Some(("Key left 5.00 USD".to_string(), true))
    );

    let credits = UsageData {
        plan_name: Some("OpenRouter".to_string()),
        extra: None,
        card_text: None,
        is_valid: Some(true),
        pace_window: Default::default(),
        invalid_message: None,
        total: Some(50.0),
        used: Some(7.5),
        remaining: Some(42.5),
        remaining_kind: None,
        unit: Some("USD".to_string()),
    };
    assert_eq!(
        title(format_script_result(
            &used_texts,
            &usage_result(true, vec![credits]),
            123
        )),
        Some(("Balance 42.50 USD".to_string(), false))
    );
}

#[test]
fn openrouter_key_limit_tray_labels_use_short_card_wording() {
    let key_limit = || UsageData {
        plan_name: Some("OpenRouter".to_string()),
        extra: None,
        card_text: None,
        is_valid: Some(true),
        pace_window: Default::default(),
        invalid_message: None,
        total: Some(50.0),
        used: Some(7.5),
        remaining: Some(42.5),
        remaining_kind: Some(RemainingKind::KeyLimit),
        unit: Some("USD".to_string()),
    };
    let cases = [
        ("en", "Key left 42.50 USD", "Used 7.50 USD"),
        ("de", "Restlimit 42.50 USD", "Verbraucht 7.50 USD"),
        ("ru", "Осталось 42.50 USD", "Потрачено 7.50 USD"),
        ("zh", "Key 剩余 42.50 USD", "已用 7.50 USD"),
        ("zh-TW", "Key 剩餘 42.50 USD", "已用 7.50 USD"),
        ("ja", "残り上限 42.50 USD", "使用済み 7.50 USD"),
        ("ko", "남은 한도 42.50 USD", "사용됨 7.50 USD"),
        ("tr", "Kalan limit 42.50 USD", "Kullanılan 7.50 USD"),
    ];
    for (lang, left, used) in cases {
        let texts = TrayTexts::from_language(lang);
        assert_eq!(
            title(format_script_result(
                &texts,
                &usage_result(true, vec![key_limit()]),
                123
            ))
            .map(|(text, _)| text),
            Some(left.to_string()),
            "left label for {lang}"
        );
        let used_texts = TrayTexts {
            quota_used: true,
            ..texts
        };
        assert_eq!(
            title(format_script_result(
                &used_texts,
                &usage_result(true, vec![key_limit()]),
                123
            ))
            .map(|(text, _)| text),
            Some(used.to_string()),
            "used label for {lang}"
        );
    }
}

#[test]
fn copilot_premium_requests_use_the_card_word() {
    let copilot = |total: f64, remaining: f64| UsageData {
        plan_name: Some("copilot_pro".to_string()),
        extra: Some("Reset: 2026-11-01".to_string()),
        card_text: None,
        is_valid: Some(true),
        pace_window: Default::default(),
        invalid_message: None,
        total: Some(total),
        used: Some(total - remaining),
        remaining: Some(remaining),
        remaining_kind: None,
        unit: Some(COPILOT_UNIT_PREMIUM.to_string()),
    };
    assert_eq!(
        title(format_script_result(
            &zh(),
            &usage_result(true, vec![copilot(300.0, 180.0)]),
            123
        )),
        Some(("Credits 剩余 60%".to_string(), false))
    );
    let view =
        format_script_result(&en(), &usage_result(true, vec![copilot(300.0, 180.0)]), 123).unwrap();
    let panel = panel_quota(&en(), &view, chrono::Local::now());
    assert_eq!(panel.queried_at, Some(123));
    assert_eq!(
        panel.lines[0].resets_at.as_deref(),
        Some("2026-11-01T00:00:00+00:00")
    );
    assert_eq!(panel.lines[0].window_seconds, Some(31 * DAY_SECS));
    // Free 计划不含 Credits（总额 0）：不显示，不能写成「余额 0」
    assert_eq!(
        format_script_result(&zh(), &usage_result(true, vec![copilot(0.0, 0.0)]), 123),
        None
    );
}

#[test]
fn expired_plan_and_failed_queries() {
    let mut expired = usage_data(None, 10.0);
    expired.is_valid = Some(false);
    assert_eq!(
        title(format_script_result(
            &zh(),
            &usage_result(true, vec![expired]),
            123
        )),
        Some(("套餐已过期".to_string(), false))
    );

    let failed = format_script_result(&zh(), &usage_result(false, vec![]), 123);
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
    // Gemini CLI 对个人账号停服：写停服原因，不当成登录过期。
    let view =
        format_subscription_quota(&zh(), &SubscriptionQuota::gemini_cli_discontinued()).unwrap();
    assert_eq!(
        quota_note(&zh(), &view, now()).as_deref(),
        Some("额度查询失败：Gemini CLI 已停止支持个人账号")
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
fn managed_codex_quota_stays_out_of_the_app_wide_tray_cache() {
    let provider = |id| codex_provider(id, Some(true));
    assert!(!provider_uses_official_subscription(&provider(Some(
        "account-1"
    ))));
    assert!(provider_uses_official_subscription(&provider(None)));
}

#[test]
fn managed_codex_tray_refresh_respects_binding_and_usage_toggle() {
    for enabled in [Some(true), None] {
        let provider = codex_provider(Some("account-1"), enabled);
        assert_eq!(
            tray_usage_source(&AppType::Codex, &provider),
            Some(TrayUsageSource::ManagedCodex("account-1".to_string()))
        );
    }
    let disabled = codex_provider(Some("account-1"), Some(false));
    assert_eq!(tray_usage_source(&AppType::Codex, &disabled), None);

    let mut fixed = codex_provider(Some("account-1"), Some(true));
    fixed.id = crate::database::CODEX_OFFICIAL_PROVIDER_ID.to_string();
    assert_eq!(
        tray_usage_source(&AppType::Codex, &fixed),
        Some(TrayUsageSource::ManagedCodex("account-1".to_string()))
    );
    assert_eq!(
        tray_usage_source(&AppType::Codex, &codex_provider(None, Some(true))),
        Some(TrayUsageSource::Subscription)
    );
    let mut legacy = codex_provider(Some(" account-1 "), None);
    legacy.category = None;
    assert_eq!(
        tray_usage_source(&AppType::Codex, &legacy),
        Some(TrayUsageSource::ManagedCodex("account-1".to_string()))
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
            tray_usage_source(
                &AppType::GrokBuild,
                &grok_official_provider(Some(" user-1 "), enabled)
            ),
            Some(TrayUsageSource::XaiAccount("user-1".to_string()))
        );
    }
    assert_eq!(
        tray_usage_source(
            &AppType::GrokBuild,
            &grok_official_provider(Some("user-1"), Some(false))
        ),
        None
    );
    // 没绑账号的官方卡照旧读 Grok CLI 登录的订阅缓存
    assert_eq!(
        tray_usage_source(
            &AppType::GrokBuild,
            &grok_official_provider(None, Some(true))
        ),
        Some(TrayUsageSource::Subscription)
    );
}

#[test]
fn grok_bound_card_tray_quota_comes_from_the_account_cache_only() {
    let cache = UsageCache::new();
    let texts = TrayTexts::from_language("zh");
    let source = TrayUsageSource::XaiAccount("user-1".to_string());
    // 应用级订阅缓存里有别人的额度，也不能拿来显示
    let mut other = crate::services::subscription::SubscriptionQuota::not_found("grokbuild");
    other.success = true;
    cache.put_subscription(AppType::GrokBuild, other);
    assert!(cached_usage_view(
        &cache,
        &texts,
        &AppType::GrokBuild,
        "grok-bound",
        Some(&source)
    )
    .is_none());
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
                tray_usage_source(&app, &xai_oauth_provider(Some(" xai-1 "), enabled)),
                Some(TrayUsageSource::XaiAccount("xai-1".to_string()))
            );
        }
        assert_eq!(
            tray_usage_source(&app, &xai_oauth_provider(Some("xai-1"), Some(false))),
            None
        );
    }

    let cache = UsageCache::new();
    let source = tray_usage_source(&AppType::Codex, &xai_oauth_provider(Some("xai-1"), None));
    let view = || cached_usage_view(&cache, &en(), &AppType::Codex, "codex-xai", source.as_ref());
    assert_eq!(view(), None);
    cache.put_xai_account(
        "xai-1".to_string(),
        make_quota("xai_oauth", true, vec![tier(TIER_FIVE_HOUR, 25.0)]),
    );
    assert_eq!(
        title(view()).map(|(text, _)| text).as_deref(),
        Some("5-hour 75% left")
    );
}

/// #10958：托盘展开的供应商列表里，每张 Kimi 官方卡显示它自己那个账号查到的额度；
/// 应用那一行照旧只写已添加几家。
#[test]
fn kimi_official_cards_show_their_own_account_quota_in_the_panel_list() {
    let card = |id: &str, node: serde_json::Value| {
        let mut row = provider(
            serde_json::json!({}),
            serde_json::json!({ "provider": node }),
        );
        row.id = id.to_string();
        (id.to_string(), row)
    };
    let official = |key: &str| {
        serde_json::json!({
            "type": "kimi",
            "oauth": { "storage": "file", "key": key }
        })
    };
    let rows: indexmap::IndexMap<String, Provider> = [
        card("managed:kimi-code", official("oauth/kimi-code")),
        card("kimi-code-ccs-b", official("oauth/kimi-code-ccs-b")),
        card(
            "relay",
            serde_json::json!({ "type": "kimi", "api_key": "test" }),
        ),
    ]
    .into_iter()
    .collect();
    assert_eq!(
        tray_usage_source(&AppType::Kimi, &rows["managed:kimi-code"]),
        Some(TrayUsageSource::KimiAccount(
            "managed:kimi-code".to_string()
        ))
    );
    assert_eq!(tray_usage_source(&AppType::Kimi, &rows["relay"]), None);

    let mut snapshot = snapshot(
        AppType::Kimi,
        TrayMode::Additive,
        rows.values()
            .map(|row| provider_entry(&AppType::Kimi, row, &TrayAccountLabels::default()))
            .collect(),
    );
    snapshot.current_id = None;
    snapshot.added = Some(vec!["managed:kimi-code".to_string()]);

    let cache = UsageCache::new();
    let quotas = || -> Vec<Option<Vec<String>>> {
        panel_rows(&cache, &en(), &snapshot, &rows, chrono::Local::now())
            .1
            .into_iter()
            .filter_map(|row| row.provider)
            .map(|row| {
                row.quota
                    .map(|quota| quota.lines.into_iter().map(|line| line.text).collect())
            })
            .collect()
    };
    assert_eq!(quotas(), vec![None, None, None]);

    cache.put_kimi_account(
        "managed:kimi-code".to_string(),
        make_quota("kimi_oauth", true, vec![tier(TIER_FIVE_HOUR, 25.0)]),
    );
    let shown = quotas();
    assert_eq!(shown[0].as_ref().map(Vec::len), Some(1));
    assert!(shown[0].as_ref().unwrap()[0].contains("75%"), "{shown:?}");
    assert_eq!(shown[1..], [None, None]);
    assert_eq!(app_row_title(&en(), &snapshot), "Kimi Code · 1 added");

    // 登录或移除账号后，同一个 id 可能换了人
    cache.invalidate_kimi_accounts();
    assert_eq!(quotas(), vec![None, None, None]);
}

fn codex_oauth_proxy_provider(account_id: Option<&str>, enabled: Option<bool>) -> Provider {
    let mut provider = xai_oauth_provider(None, enabled);
    provider.id = "claude-codex".to_string();
    let meta = provider.meta.as_mut().unwrap();
    meta.provider_type = Some("codex_oauth".to_string());
    meta.auth_binding = account_id.map(|id| crate::provider::AuthBinding {
        source: crate::provider::AuthBindingSource::ManagedAccount,
        auth_provider: Some("codex_oauth".to_string()),
        account_id: Some(id.to_string()),
    });
    provider
}

/// #10548：Claude Desktop / Claude Code（含聚合成员）里的 Codex OAuth 卡，托盘按它的
/// ChatGPT 账号读卡片查到的额度：绑定的账号，没绑时跟随授权中心默认账号；一个账号都
/// 没有时不读所在应用的客户端订阅缓存。
#[test]
#[serial_test::serial]
fn codex_oauth_card_tray_quota_follows_its_account() {
    let _home = crate::test_support::TestHome::new();
    let dir = crate::config::get_app_config_dir();
    std::fs::create_dir_all(&dir).unwrap();
    let select_default = |id: &str| {
        let account = |id: &str| serde_json::json!({"account_id": id, "refresh_token": "rt", "authenticated_at": 1});
        let store = serde_json::json!({
            "version": 2,
            "default_account_id": id,
            "accounts": {"one": account("one"), "two": account("two")}
        });
        std::fs::write(dir.join("codex_oauth_auth.json"), store.to_string()).unwrap();
    };
    let managed = |id: &str| Some(TrayUsageSource::ManagedCodex(id.to_string()));

    // 授权中心没有账号：不回落到应用级订阅缓存
    for app in [AppType::ClaudeDesktop, AppType::Claude] {
        assert_eq!(
            tray_usage_source(&app, &codex_oauth_proxy_provider(None, Some(true))),
            None
        );
    }

    select_default("one");
    for app in [AppType::ClaudeDesktop, AppType::Claude] {
        for enabled in [None, Some(true)] {
            assert_eq!(
                tray_usage_source(&app, &codex_oauth_proxy_provider(None, enabled)),
                managed("one")
            );
            assert_eq!(
                tray_usage_source(&app, &codex_oauth_proxy_provider(Some(" two "), enabled)),
                managed("two")
            );
        }
        assert_eq!(
            tray_usage_source(&app, &codex_oauth_proxy_provider(None, Some(false))),
            None
        );
    }
    // Codex 自己的卡照旧：没绑托管账号的官方卡读客户端订阅
    assert_eq!(
        tray_usage_source(&AppType::Codex, &codex_provider(None, Some(true))),
        Some(TrayUsageSource::Subscription)
    );

    let cache = UsageCache::new();
    cache.put_codex_oauth(
        "one".to_string(),
        make_quota(
            "codex_oauth",
            true,
            vec![tier(TIER_FIVE_HOUR, 20.0), tier(TIER_SEVEN_DAY, 35.0)],
        ),
    );
    let app = AppType::ClaudeDesktop;
    let view = || {
        let source = tray_usage_source(&app, &codex_oauth_proxy_provider(None, None));
        cached_usage_view(&cache, &en(), &app, "claude-codex", source.as_ref())
    };
    let Some(QuotaView::Lines { lines, .. }) = view() else {
        panic!("missing Codex OAuth quota");
    };
    assert_eq!(
        lines
            .iter()
            .map(|line| (line.short_label, line.left))
            .collect::<Vec<_>>(),
        vec![(Some("5h"), Some(80.0)), (Some("7d"), Some(65.0))]
    );

    // 换了默认账号：不沿用上一个号的额度
    select_default("two");
    assert_eq!(view(), None);
}

#[test]
fn grok_official_card_hint_shows_only_its_bound_account() {
    let accounts = TrayAccountLabels {
        xai: ManagedAccountLabels::from_parts((
            HashMap::from([
                ("xai-default".to_string(), "default@x.ai".to_string()),
                ("user-1".to_string(), "bound@x.ai".to_string()),
            ]),
            Some("xai-default".to_string()),
        )),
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
        codex: ManagedAccountLabels::from_parts((
            HashMap::from([
                (
                    "codex-default".to_string(),
                    "default@openai.test".to_string(),
                ),
                ("codex-work".to_string(), "work@openai.test".to_string()),
            ]),
            Some("codex-default".to_string()),
        )),
        copilot: ManagedAccountLabels::from_parts((
            HashMap::from([
                ("gh-1".to_string(), "octocat".to_string()),
                ("gh-2".to_string(), "hubot".to_string()),
            ]),
            Some("gh-1".to_string()),
        )),
        xai: ManagedAccountLabels::from_parts((
            HashMap::from([
                ("xai-1".to_string(), "grok@x.ai".to_string()),
                ("xai-2".to_string(), "work@x.ai".to_string()),
            ]),
            Some("xai-1".to_string()),
        )),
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
    assert_eq!(loaded.codex.resolve(None, true), Some("alice@openai.test"));
    assert_eq!(
        loaded.codex.resolve(Some("cx-2"), false),
        Some("ChatGPT (ws-2)")
    );
    assert_eq!(loaded.copilot.resolve(None, true), Some("octocat"));
    assert_eq!(loaded.xai.resolve(None, true), Some("grok@x.ai"));
}

#[test]
fn claude_bound_card_tray_usage_defaults_on_and_reads_its_account() {
    // 卡片在没保存开关时默认查额度：托盘也要显示，不然两边各说各的
    for enabled in [Some(true), None] {
        assert_eq!(
            tray_usage_source(
                &AppType::Claude,
                &claude_bound_provider(Some(" acct-1 "), enabled)
            ),
            Some(TrayUsageSource::ClaudeAccount("acct-1".to_string()))
        );
    }
    assert_eq!(
        tray_usage_source(
            &AppType::Claude,
            &claude_bound_provider(Some("acct-1"), Some(false))
        ),
        None
    );
    // 没绑账号的官方卡照旧：开了官方订阅模板才查，读默认登录
    assert_eq!(
        tray_usage_source(&AppType::Claude, &claude_bound_provider(None, None)),
        None
    );
    assert_eq!(
        tray_usage_source(&AppType::Claude, &claude_bound_provider(None, Some(true))),
        Some(TrayUsageSource::Subscription)
    );

    // 只读这个号的快照，不回落到默认登录的应用级缓存
    let cache = UsageCache::new();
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
    cache.put_subscription(
        AppType::Claude,
        make_quota("claude", true, vec![tier(TIER_FIVE_HOUR, 99.0)]),
    );
    assert_eq!(label(), None);
    cache.put_claude_account(
        "acct-1".to_string(),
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
    let cache = UsageCache::new();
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
    cache.put_subscription(
        AppType::Codex,
        make_quota("codex", true, vec![tier(TIER_FIVE_HOUR, 99.0)]),
    );
    cache.put_script(
        AppType::Codex,
        first.id.clone(),
        usage_result(true, vec![usage_data(Some(TIER_FIVE_HOUR), 99.0)]),
    );
    // Neither CLI nor stale provider-scoped data may fill an account miss.
    assert_eq!(label(&first), None);
    cache.put_codex_oauth(
        "account-1".to_string(),
        make_quota("codex_oauth", true, vec![tier(TIER_FIVE_HOUR, 12.0)]),
    );
    assert_eq!(label(&first).as_deref(), Some("5-hour 88% left"));
    assert_eq!(label(&second), None);
    cache.put_codex_oauth(
        "account-2".to_string(),
        make_quota("codex_oauth", true, vec![tier(TIER_FIVE_HOUR, 25.0)]),
    );
    assert_eq!(label(&second).as_deref(), Some("5-hour 75% left"));
    // Rebinding the same provider must select the new account's snapshot.
    second.id = first.id.clone();
    assert_eq!(label(&second).as_deref(), Some("5-hour 75% left"));
    // A late response for the previous account cannot overwrite this label.
    cache.put_codex_oauth(
        "account-1".to_string(),
        make_quota("codex_oauth", true, vec![tier(TIER_FIVE_HOUR, 40.0)]),
    );
    assert_eq!(label(&second).as_deref(), Some("5-hour 75% left"));
    assert_eq!(label(&first).as_deref(), Some("5-hour 60% left"));

    let disabled = codex_provider(Some("account-2"), Some(false));
    assert_eq!(label(&disabled), None);
    assert_eq!(label(&second).as_deref(), Some("5-hour 75% left"));
    cache.put_codex_oauth(
        "account-2".to_string(),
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
    let cache = UsageCache::new();
    let mut native = codex_provider(None, Some(true));
    native.id = crate::database::CODEX_OFFICIAL_PROVIDER_ID.to_string();
    cache.put_codex_oauth(
        "account-1".to_string(),
        make_quota("codex_oauth", true, vec![tier(TIER_FIVE_HOUR, 12.0)]),
    );
    cache.put_subscription(
        AppType::Codex,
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
    let cache = UsageCache::new();
    let native = codex_provider(None, Some(true));
    assert_eq!(
        tray_usage_source(&AppType::Claude, &native),
        Some(TrayUsageSource::Subscription)
    );
    let view = || usage_view(&cache, &en(), &AppType::Claude, &native, &native.id);

    // 脚本缓存里的同供应商结果不能盖住订阅缓存。
    cache.put_script(
        AppType::Claude,
        native.id.clone(),
        usage_result(true, vec![usage_data(Some(TIER_FIVE_HOUR), 99.0)]),
    );
    assert_eq!(view(), None);
    cache.put_subscription(
        AppType::Claude,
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
    cache.put_subscription(
        AppType::Claude,
        make_quota("claude", true, vec![tier(TIER_FIVE_HOUR, 25.0)]),
    );
    assert_eq!(
        title(view()).map(|(text, _)| text).as_deref(),
        Some("5-hour 75% left")
    );

    // xAI OAuth 的额度属于 SuperGrok 账号：不沿用应用级订阅缓存（没绑账号时按授权中心的
    // 默认账号取，一个账号都没有时退回脚本路径，取决于本机，这里不断言是哪一种）。
    let mut xai = codex_provider(None, Some(true));
    xai.meta.as_mut().unwrap().provider_type = Some("xai_oauth".to_string());
    assert_ne!(
        tray_usage_source(&AppType::Claude, &xai),
        Some(TrayUsageSource::Subscription)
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
        workspace: None,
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
    desktop.quota = Some(QuotaView::Lines {
        queried_at: None,
        reset_credits: None,
        lines: vec![tier_line(
            &zh(),
            zh().tier_weekly,
            "7d",
            20.0,
            None,
            Some(SEVEN_DAY_SECS),
        )],
    });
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
    app.quota = format_script_result(&zh(), &volcengine, 123);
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

/// #11023：同一邮箱的两个 workspace 靠名称区分，卡片名里带着邮箱时也要看得到。
#[test]
fn same_email_workspaces_are_told_apart() {
    let accounts = TrayAccountLabels {
        codex: ManagedAccountLabels::from_parts((
            HashMap::from([
                ("acme".to_string(), "me@example.com · Acme".to_string()),
                ("beta".to_string(), "me@example.com · Beta".to_string()),
                ("solo".to_string(), "solo@example.com".to_string()),
            ]),
            None,
        )),
        ..Default::default()
    };
    let card = |account: &str, name: &str, notes: Option<&str>| {
        let mut provider = codex_provider(Some(account), None);
        provider.id = account.to_string();
        provider.name = name.to_string();
        provider.notes = notes.map(str::to_string);
        provider_entry(&AppType::Codex, &provider, &accounts)
    };

    let with_email = "OpenAI Official (me@example.com)";
    let mut app = snapshot(
        AppType::Codex,
        TrayMode::Direct,
        vec![
            card("acme", with_email, None),
            card("beta", with_email, None),
        ],
    );
    assert_eq!(
        display_names(&app.providers.iter().collect::<Vec<_>>()),
        [
            "OpenAI Official (me@example.com) · Acme",
            "OpenAI Official (me@example.com) · Beta",
        ]
    );
    assert_eq!(app.current_workspace(), Some("Acme"));
    assert_eq!(
        app_row_title(&en(), &app),
        "Codex · OpenAI Official (me@example.com) · Acme"
    );

    // 名字里没有邮箱：提示保留邮箱
    let plain = card("acme", "OpenAI Official", None);
    assert_eq!(plain.hint.as_deref(), Some("me@example.com · Acme"));
    assert_eq!(plain.workspace.as_deref(), Some("Acme"));

    // 名字已经分得清时，在用那家不补名称
    app.providers[1].name = "Beta team".to_string();
    assert_eq!(app.current_workspace(), None);

    // 邮箱没重复的账号、用户自己写的备注照旧
    let solo = card("solo", "OpenAI Official (solo@example.com)", None);
    assert_eq!(solo.hint.as_deref(), Some("solo@example.com"));
    assert_eq!(solo.workspace, None);
    let noted = card("acme", with_email, Some("me@example.com · mine"));
    assert_eq!(noted.hint.as_deref(), Some("me@example.com · mine"));
    assert_eq!(noted.workspace, None);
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
    // 只是桌面端没跟上：单独一种，不写成「没切换成功」。
    push_switch_failure(&AppType::Codex, "own keys".to_string(), true);
    assert_eq!(
        collect_problems(None, &rerouted),
        [TrayProblem::DesktopNotSynced {
            app: AppType::Codex,
            reason: "own keys".to_string()
        }]
    );
    assert!(clear_app_problems(&AppType::Codex));
    assert!(!clear_app_problems(&AppType::Codex));
    assert!(collect_problems(None, &rerouted).is_empty());
}

#[test]
fn a_desktop_that_did_not_follow_the_switch_gets_its_own_row() {
    let problem = TrayProblem::DesktopNotSynced {
        app: AppType::GrokBuild,
        reason: "own keys".to_string(),
    };
    for lang in ["zh", "zh-TW", "en", "de", "ja", "ko", "tr", "ru", "pt-BR"] {
        let text = problem_text(&TrayTexts::from_language(lang), &problem);
        assert!(
            text.contains("Grok Build") && text.contains("own keys"),
            "{text}"
        );
        assert!(!text.contains('{'), "{text}");
    }
    let nav = parse_nav_id(&problem_id(&problem)).unwrap();
    assert_eq!(nav.app.as_deref(), Some("grokbuild"));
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
    assert!(provider_opens_app(
        &AppType::Copilot,
        &provider(serde_json::json!({}), serde_json::json!({}))
    ));
    assert!(!provider_opens_app(
        &AppType::Copilot,
        &provider(
            serde_json::json!({}),
            serde_json::json!({"provider": {"type": "openai", "baseUrl": "https://example.com"}, "models": []}),
        )
    ));
}

#[test]
#[serial_test::serial]
fn stepcode_official_card_opens_app_instead_of_adding_a_model() {
    let _agent = crate::stepcode_config::test_support::TestAgentDir::new();
    let state = AppState::new(std::sync::Arc::new(
        crate::database::Database::memory().unwrap(),
    ));
    let mut official = provider(serde_json::json!({}), serde_json::json!({}));
    official.id = "step-login".into();
    official.name = "Step Plan".into();
    official.category = Some("official".into());
    let app = AppType::StepCode;
    state.db.save_provider(&app, &official).unwrap();

    let mut snapshot = snapshot(
        app.clone(),
        TrayMode::Additive,
        vec![provider_entry(
            &app,
            &official,
            &TrayAccountLabels::default(),
        )],
    );
    snapshot.added = Some(vec![]);
    assert_eq!(
        provider_rows(&en(), &snapshot),
        vec![TrayEntry::item(
            "nav:app:stepcode:card:step-login",
            "Step Plan"
        )]
    );
    assert!(matches!(
        add_provider_from_tray(&state, &app, &official.id).unwrap(),
        ClickOutcome::Unchanged
    ));
}

#[test]
#[serial_test::serial]
fn stepcode_bound_official_cards_follow_local_accounts_in_tray_snapshot() {
    let home = tempfile::tempdir().unwrap();
    let _env = crate::test_support::EnvVars::new()
        .set("CC_SWITCH_TEST_HOME", home.path())
        .set("HOME", home.path());
    let _agent = crate::stepcode_config::test_support::TestAgentDir::new();
    let state = AppState::new(std::sync::Arc::new(
        crate::database::Database::memory().unwrap(),
    ));
    let app = AppType::StepCode;
    let bound_card = |id: &str, account_id: &str| {
        let mut card = provider(serde_json::json!({}), serde_json::json!({}));
        card.id = id.into();
        card.name = format!("Step Plan ({account_id})");
        card.category = Some("official".into());
        card.meta = Some(crate::provider::ProviderMeta {
            auth_binding: Some(crate::provider::AuthBinding {
                source: crate::provider::AuthBindingSource::ManagedAccount,
                auth_provider: Some("stepcode_oauth".into()),
                account_id: Some(account_id.into()),
            }),
            ..Default::default()
        });
        card
    };
    state
        .db
        .save_provider(&app, &bound_card("step-saved", "acct-saved"))
        .unwrap();
    state
        .db
        .save_provider(&app, &bound_card("step-missing", "acct-missing"))
        .unwrap();

    let data_dir = crate::config::get_app_config_dir();
    std::fs::create_dir_all(&data_dir).unwrap();
    std::fs::write(
        data_dir.join("stepcode_accounts.json"),
        serde_json::json!({
            "version": 1,
            "accounts": {
                "acct-saved": {
                    "id": "acct-saved",
                    "profile": "step_plan",
                    "login": "saved@step.test",
                    "auth_entry": {"type": "oauth"},
                    "authenticated_at": 100
                }
            }
        })
        .to_string(),
    )
    .unwrap();

    let accounts = TrayAccountLabels::load_from_disk(&data_dir);
    assert!(accounts.contains(&app, "acct-saved"));
    assert!(!accounts.contains(&app, "acct-missing"));

    let snapshot = collect_app_snapshot(
        &state,
        &en(),
        &crate::settings::AppSettings::default(),
        &app,
        None,
        &[],
        &accounts,
    )
    .unwrap();
    let ids: Vec<_> = snapshot.providers.iter().map(|p| p.id.as_str()).collect();
    assert_eq!(ids, vec!["step-saved"]);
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

#[test]
#[serial_test::serial]
fn workbuddy_membership_reads_current_editions_models_json_and_excludes_official() {
    let home = crate::test_support::TestHome::new();
    let prev = crate::settings::get_settings();
    let db = crate::database::Database::memory().unwrap();

    let mut rows = indexmap::IndexMap::new();
    for (id, managed) in [("wb-cn", false), ("wb-ai", true)] {
        let mut row = provider(
            serde_json::json!({ "liveConfigManaged": managed }),
            serde_json::json!({}),
        );
        row.id = id.to_string();
        rows.insert(id.to_string(), row);
    }
    let mut official = provider(
        serde_json::json!({ "liveConfigManaged": true }),
        serde_json::json!({}),
    );
    official.id = "wb-official".into();
    official.category = Some("official".into());
    rows.insert("wb-official".into(), official);

    let cn_models = home.path().join(".workbuddy/models.json");
    let ai_models = home.path().join(".workbuddy-ai/models.json");
    std::fs::create_dir_all(cn_models.parent().unwrap()).unwrap();
    std::fs::create_dir_all(ai_models.parent().unwrap()).unwrap();
    std::fs::write(
        &cn_models,
        serde_json::json!({
            "models": [{ "id": "m-cn", "ccSwitchProviderId": "wb-cn", "url": "https://a.test" }]
        })
        .to_string(),
    )
    .unwrap();
    std::fs::write(
        &ai_models,
        serde_json::json!({
            "models": [{ "id": "m-ai", "ccSwitchProviderId": "wb-ai", "url": "https://b.test" }]
        })
        .to_string(),
    )
    .unwrap();

    crate::settings::update_settings(crate::settings::AppSettings {
        workbuddy_edition: Some(crate::workbuddy_config::WorkBuddyEdition::Cn),
        ..Default::default()
    })
    .unwrap();
    assert_eq!(
        added_provider_ids(&db, &AppType::WorkBuddy, &rows),
        Some(vec!["wb-cn".to_string()])
    );

    crate::settings::update_settings(crate::settings::AppSettings {
        workbuddy_edition: Some(crate::workbuddy_config::WorkBuddyEdition::Global),
        ..Default::default()
    })
    .unwrap();
    assert_eq!(
        added_provider_ids(&db, &AppType::WorkBuddy, &rows),
        Some(vec!["wb-ai".to_string()])
    );

    std::fs::write(&ai_models, "{broken").unwrap();
    assert_eq!(added_provider_ids(&db, &AppType::WorkBuddy, &rows), None);

    crate::settings::update_settings(prev).unwrap();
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
        tray_usage_source(&AppType::Agy, &agy_official_provider(Some("acct-1"), None)),
        Some(TrayUsageSource::AgyAccount("acct-1".to_string()))
    );
    assert_eq!(
        tray_usage_source(&AppType::Agy, &agy_official_provider(None, None)),
        Some(TrayUsageSource::Subscription)
    );
    // 用户关掉的不查
    assert_eq!(
        tray_usage_source(&AppType::Agy, &agy_official_provider(None, Some(false))),
        None
    );
    assert_eq!(
        tray_usage_source(
            &AppType::Agy,
            &agy_official_provider(Some("acct-1"), Some(false))
        ),
        None
    );
    assert_eq!(
        tray_usage_source(
            &AppType::Agy,
            &agy_official_provider(Some("acct-1"), Some(true))
        ),
        Some(TrayUsageSource::AgyAccount("acct-1".to_string()))
    );
    // 没绑号的官方卡读 agy 当前登录的应用级订阅缓存
    assert_eq!(
        tray_usage_source(&AppType::Agy, &agy_official_provider(None, Some(true))),
        Some(TrayUsageSource::Subscription)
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
            AppType::StepCode,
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
fn shown_tray_apps_skip_apps_that_are_not_managed() {
    let settings = crate::settings::AppSettings {
        managed_apps: Some(["gemini", "codex", "claude"].map(String::from).to_vec()),
        visible_apps: Some(crate::settings::VisibleApps {
            gemini: false,
            ..Default::default()
        }),
        ..Default::default()
    };
    // 只列启用着、也没从侧栏隐藏的；名单的书写顺序不影响排序
    assert_eq!(
        shown_tray_apps(&settings),
        vec![AppType::Claude, AppType::Codex]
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

#[test]
fn panel_quota_emits_short_labels_and_distinguishes_monthly_and_kimi_tiers() {
    use crate::services::subscription as s;
    use crate::services::subscription_agy as agy;

    let now = chrono::Local::now();

    let mut monthly_quota = make_quota(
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

    monthly_quota.reset_credits = Some(s::ResetCredits {
        expires_at: vec![None, None],
    });
    let en_view = format_subscription_quota(&en(), &monthly_quota).expect("en lines");
    let en_panel = panel_quota(&en(), &en_view, now);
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
    let balance = plan_line(
        &zh(),
        &crate::provider::UsageData {
            plan_name: None,
            extra: None,
            card_text: None,
            is_valid: None,
            pace_window: Default::default(),
            invalid_message: None,
            total: None,
            used: None,
            remaining: Some(4.2),
            remaining_kind: None,
            unit: Some("CNY".to_string()),
        },
    )
    .expect("balance");
    let balance_panel = panel_quota(
        &zh(),
        &QuotaView::Lines {
            lines: vec![balance],
            queried_at: None,
            reset_credits: None,
        },
        now,
    );
    assert_eq!(balance_panel.lines[0].short_label, None);
}

#[test]
fn panel_quota_serializes_shows_used_only_when_enabled() {
    use crate::services::subscription as s;

    let now = chrono::Local::now();
    let mut quota = make_quota("claude", true, vec![tier(s::TIER_FIVE_HOUR, 35.0)]);
    quota.queried_at = None;

    let left_texts = en();
    let left_view = format_subscription_quota(&left_texts, &quota).expect("left");
    let left_json = serde_json::to_value(panel_quota(&left_texts, &left_view, now)).unwrap();
    assert!(left_json.get("showsUsed").is_none());
    assert!(left_json.get("hidePace").is_none());
    assert!(left_json.get("queriedAt").is_none());
    assert_eq!(left_json["lines"][0]["shortLabel"], "5h");

    let used_texts = TrayTexts {
        quota_used: true,
        show_quota_pace: false,
        ..en()
    };
    quota.queried_at = Some(1_700_000_000_000);
    let used_view = format_subscription_quota(&used_texts, &quota).expect("used");
    let used_json = serde_json::to_value(panel_quota(&used_texts, &used_view, now)).unwrap();
    assert_eq!(used_json["showsUsed"], serde_json::json!(true));
    assert_eq!(used_json["hidePace"], serde_json::json!(true));
    assert_eq!(
        used_json["queriedAt"],
        serde_json::json!(1_700_000_000_000_i64)
    );
    assert_eq!(used_json["lines"][0]["shortLabel"], "5h");
    assert_eq!(
        used_json["lines"][0]["windowSeconds"],
        serde_json::json!(18000)
    );
}

#[test]
fn panel_quota_emits_window_seconds_for_periodic_tiers_only() {
    use crate::services::subscription as s;
    use crate::services::subscription_agy as agy;

    let now = chrono::Local::now();

    let quota = make_quota(
        "test",
        true,
        vec![
            tier(agy::TIER_AGY_GEMINI_FIVE_HOUR, 5.0),
            tier(agy::TIER_AGY_GEMINI_WEEKLY, 24.0),
            tier(s::TIER_THIRTY_DAY, 10.0),
            tier(s::TIER_CREDITS, 40.0),
        ],
    );

    let view = format_subscription_quota(&en(), &quota).expect("lines");
    let panel = panel_quota(&en(), &view, now);
    let windows: Vec<_> = panel
        .lines
        .iter()
        .map(|line| (line.short_label.as_deref(), line.window_seconds))
        .collect();
    assert_eq!(
        windows,
        vec![
            (Some("30d"), Some(30 * 86_400)),
            (Some("Credits"), None),
            (Some("Gemini 5h"), Some(5 * 3600)),
            (Some("Gemini 7d"), Some(7 * 86_400)),
        ]
    );

    // 自然月周期按当月实际天数换算（12 月 31 天）
    let mut dec_monthly = tier(s::TIER_MONTHLY, 25.0);
    dec_monthly.resets_at = Some("2027-01-01T00:00:00Z".to_string());
    let dec_quota = make_quota("test", true, vec![dec_monthly]);
    let dec_panel = panel_quota(
        &en(),
        &format_subscription_quota(&en(), &dec_quota).expect("monthly"),
        now,
    );
    assert_eq!(dec_panel.lines[0].window_seconds, Some(31 * 86_400));

    // 带时区偏移的自然月重置时间保留原时区日期（+08:00 的 3 月 1 日倒推一个月为 28 天而非 31 天）
    let mut tz_monthly = tier(s::TIER_MONTHLY, 25.0);
    tz_monthly.resets_at = Some("2026-03-01T00:00:00+08:00".to_string());
    let tz_quota = make_quota("test", true, vec![tz_monthly]);
    let tz_panel = panel_quota(
        &en(),
        &format_subscription_quota(&en(), &tz_quota).expect("tz monthly"),
        now,
    );
    assert_eq!(tz_panel.lines[0].window_seconds, Some(28 * 86_400));

    // 无重置时间时自然月不推算 window_seconds，序列化时省略字段
    let no_reset_monthly = make_quota("test", true, vec![tier(s::TIER_MONTHLY, 10.0)]);
    let no_reset_json = serde_json::to_value(panel_quota(
        &en(),
        &format_subscription_quota(&en(), &no_reset_monthly).expect("monthly no reset"),
        now,
    ))
    .unwrap();
    assert!(no_reset_json["lines"][0].get("windowSeconds").is_none());
}

#[test]
fn panel_quota_omits_window_seconds_for_grok_inferred_windows_without_affecting_others() {
    use crate::services::subscription as s;

    let now = chrono::Local::now();
    let mut weekly = tier(s::TIER_WEEKLY_LIMIT, 20.0);
    weekly.resets_at = Some("2027-01-01T00:00:00Z".to_string());
    let mut monthly = tier(s::TIER_MONTHLY, 30.0);
    monthly.resets_at = Some("2027-01-01T00:00:00Z".to_string());

    // Grok 的 weekly_limit / monthly 是靠离重置天数推断的，托盘不下发 window_seconds
    for tool in ["grokbuild", "xai_oauth"] {
        let grok_quota = make_quota(tool, true, vec![weekly.clone(), monthly.clone()]);
        let view = format_subscription_quota(&en(), &grok_quota).expect("grok lines");
        let panel = panel_quota(&en(), &view, now);
        assert_eq!(panel.lines.len(), 2);
        assert!(
            panel.lines.iter().all(|line| line.window_seconds.is_none()),
            "expected no window_seconds for inferred Grok tool {tool}"
        );
    }

    // 其他来源（如 coding_plan）同样叫 weekly_limit / monthly，必须照常下发 window_seconds
    let other_quota = make_quota("coding_plan", true, vec![weekly, monthly]);
    let other_view = format_subscription_quota(&en(), &other_quota).expect("coding_plan lines");
    let other_panel = panel_quota(&en(), &other_view, now);
    let windows: Vec<_> = other_panel
        .lines
        .iter()
        .map(|line| (line.short_label.as_deref(), line.window_seconds))
        .collect();
    assert_eq!(
        windows,
        vec![
            (Some("7d"), Some(7 * 86_400)),
            (Some("Mo"), Some(31 * 86_400)),
        ]
    );
}

#[test]
fn token_plan_pace_uses_the_window_from_the_same_script_snapshot() {
    let cache = UsageCache::new();
    let mut monthly = usage_data(Some(TIER_MONTHLY), 9.0);
    monthly.extra = Some("2027-02-28T00:00:00Z".into());
    monthly.pace_window = PaceWindow::Seconds(28 * DAY_SECS);
    let mut weekly = usage_data(Some(TIER_WEEKLY_LIMIT), 60.0);
    weekly.extra = Some("2027-02-01T04:00:00Z".into());
    weekly.pace_window = PaceWindow::Unknown;
    let five_hour = usage_data(Some(TIER_FIVE_HOUR), 25.0);
    cache.put_script(
        AppType::GrokBuild,
        "kimi".into(),
        usage_result(true, vec![monthly, weekly, five_hour]),
    );
    let view = cached_usage_view(
        &cache,
        &en(),
        &AppType::GrokBuild,
        "kimi",
        Some(&TrayUsageSource::Script),
    )
    .unwrap();
    let timestamp = cache.with_script(&AppType::GrokBuild, "kimi", |_, ts| ts);
    cache.invalidate_script(&AppType::GrokBuild, "kimi");
    let panel = panel_quota(&en(), &view, chrono::Local::now());
    assert_eq!(panel.queried_at, timestamp);
    assert_eq!(
        panel
            .lines
            .iter()
            .map(|line| line.window_seconds)
            .collect::<Vec<_>>(),
        vec![Some(FIVE_HOUR_SECS), None, Some(28 * DAY_SECS)]
    );
    assert_eq!(calendar_month_window_seconds("2027-02-28T00:00:00Z"), None);
}
