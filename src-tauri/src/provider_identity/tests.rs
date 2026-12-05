use super::*;
use crate::services::quota::production_part;
use serde_json::{json, Value};

use AccountBinding::{Explicit, FollowsClientLogin, FollowsDefault};
use QuotaAccountService as Service;

/// 授权中心里每家都有默认账号、Copilot CLI 登着 `octo`（授权中心里是 `gh-cli`）、agy 登着
/// `agy-current`、平台能切 agy 的号。
fn signed_in() -> QuotaRuntime {
    QuotaRuntime {
        codex_default_account: Some("cx-default".into()),
        copilot_default_account: Some("gh-default".into()),
        xai_default_account: Some("xai-default".into()),
        copilot_cli_account: Some("gh-cli".into()),
        copilot_cli_login: Some("octo".into()),
        agy_current_account: Some("agy-current".into()),
        agy_can_switch: true,
        default_auto_query_minutes: None,
        qoder_native: None,
    }
}

/// 授权中心里一个账号都没有，客户端也都没登录。
fn signed_out() -> QuotaRuntime {
    QuotaRuntime {
        codex_default_account: None,
        copilot_default_account: None,
        xai_default_account: None,
        copilot_cli_account: None,
        copilot_cli_login: None,
        agy_current_account: None,
        agy_can_switch: true,
        default_auto_query_minutes: None,
        qoder_native: None,
    }
}

fn binding(auth_provider: &str, account_id: &str) -> Value {
    json!({ "source": "managed_account", "authProvider": auth_provider, "accountId": account_id })
}

fn script(template: &str) -> Value {
    json!({ "enabled": true, "language": "javascript", "code": "", "templateType": template })
}

/// 一张卡：`category`、`settingsConfig`，`meta` 里按需放 `providerType` / `authBinding` /
/// `usage_script`。
fn card(category: Option<&str>, settings: Value, meta: Value) -> Provider {
    card_with_id("card", category, settings, meta)
}

fn card_with_id(id: &str, category: Option<&str>, settings: Value, meta: Value) -> Provider {
    serde_json::from_value(json!({
        "id": id,
        "name": "Card",
        "category": category,
        "settingsConfig": settings,
        "meta": meta,
    }))
    .expect("provider fixture")
}

const OFFICIAL: Option<&str> = Some("official");
const THIRD_PARTY: Option<&str> = Some("third_party");

fn claude_relay() -> Value {
    json!({ "env": { "ANTHROPIC_BASE_URL": "https://relay.example", "ANTHROPIC_AUTH_TOKEN": "sk" } })
}

fn codex_relay() -> Value {
    json!({ "auth": { "OPENAI_API_KEY": "sk-test" }, "config": "" })
}

/// 期望的账号：(服务, 定下来的账号, 怎么定的, 定不出的原因)。
type Account = (
    Service,
    Option<&'static str>,
    AccountBinding,
    Option<AccountUnresolved>,
);

fn account_summary(
    account: &CardAccount,
) -> (
    Service,
    Option<String>,
    AccountBinding,
    Option<AccountUnresolved>,
) {
    (
        account.service,
        account.account_id.clone(),
        account.binding,
        account.unresolved.clone(),
    )
}

fn expected_account(
    account: Account,
) -> (
    Service,
    Option<String>,
    AccountBinding,
    Option<AccountUnresolved>,
) {
    (
        account.0,
        account.1.map(str::to_string),
        account.2,
        account.3,
    )
}

struct Case {
    name: &'static str,
    app: AppType,
    provider: Provider,
    runtime: QuotaRuntime,
    official: bool,
    kind: CardKind,
    account: Option<Account>,
    /// (「配置用量查询」入口, 默认查不查, 弹窗给哪些模板)
    usage: (bool, bool, UsageTemplates),
}

fn check(cases: Vec<Case>) {
    for case in cases {
        let identity = identify(&case.app, &case.provider, &case.runtime);
        assert_eq!(identity.official, case.official, "{}: official", case.name);
        assert_eq!(identity.kind, case.kind, "{}: kind", case.name);
        assert_eq!(
            identity.account.as_ref().map(account_summary),
            case.account.map(expected_account),
            "{}: account",
            case.name
        );
        assert_eq!(
            (
                identity.usage.configurable,
                identity.usage.default_enabled,
                identity.usage.templates
            ),
            case.usage,
            "{}: usage",
            case.name
        );
    }
}

use UsageTemplates::{Copilot as CopilotOnly, OfficialSubscription as OfficialOnly, Script};

#[test]
fn claude_cards() {
    let official = || json!({ "env": {} });
    check(vec![
        Case {
            name: "官方卡没绑账号：用 Claude Code 自己的登录",
            app: AppType::Claude,
            provider: card(OFFICIAL, official(), json!({})),
            runtime: signed_in(),
            official: true,
            kind: CardKind::Plain,
            account: None,
            usage: (true, false, OfficialOnly),
        },
        Case {
            name: "官方卡绑了账号：默认查，只认绑定的号",
            app: AppType::Claude,
            provider: card(
                OFFICIAL,
                official(),
                json!({ "authBinding": binding("claude_official", " acct-1 ") }),
            ),
            runtime: signed_in(),
            official: true,
            kind: CardKind::ClaudeAccount,
            account: Some((Service::Claude, Some("acct-1"), Explicit, None)),
            usage: (true, true, OfficialOnly),
        },
        Case {
            name: "没写 category、也没有自定义地址的卡同样是官方卡",
            app: AppType::Claude,
            provider: card(
                None,
                official(),
                json!({ "authBinding": binding("claude_official", "acct-1") }),
            ),
            runtime: signed_out(),
            official: true,
            kind: CardKind::ClaudeAccount,
            account: Some((Service::Claude, Some("acct-1"), Explicit, None)),
            usage: (true, true, OfficialOnly),
        },
        Case {
            name: "第三方卡上留着的 Claude 账号绑定不算",
            app: AppType::Claude,
            provider: card(
                THIRD_PARTY,
                claude_relay(),
                json!({ "authBinding": binding("claude_official", "acct-1") }),
            ),
            runtime: signed_in(),
            official: false,
            kind: CardKind::Plain,
            account: None,
            usage: (true, false, Script),
        },
        Case {
            name: "Claude Desktop 的官方卡没有可配的额度",
            app: AppType::ClaudeDesktop,
            provider: card(OFFICIAL, official(), json!({})),
            runtime: signed_in(),
            official: true,
            kind: CardKind::Plain,
            account: None,
            usage: (false, false, Script),
        },
    ]);
}

#[test]
fn codex_cards() {
    let official = || json!({ "auth": {}, "config": "" });
    let bound = |account_id: &str| json!({ "authBinding": binding("codex_oauth", account_id) });
    check(vec![
        Case {
            name: "官方卡没绑账号：跟 Codex CLI 自己的登录",
            app: AppType::Codex,
            provider: card(OFFICIAL, official(), json!({})),
            runtime: signed_in(),
            official: true,
            kind: CardKind::CodexNativeLogin,
            account: None,
            usage: (true, false, OfficialOnly),
        },
        Case {
            name: "没绑账号、预设里带着 providerType 也不回落到授权中心默认账号",
            app: AppType::Codex,
            provider: card(
                OFFICIAL,
                official(),
                json!({ "providerType": "codex_oauth" }),
            ),
            runtime: signed_in(),
            official: true,
            kind: CardKind::CodexNativeLogin,
            account: None,
            usage: (true, false, OfficialOnly),
        },
        Case {
            name: "官方卡绑了账号：默认查",
            app: AppType::Codex,
            provider: card(OFFICIAL, official(), bound(" acct-1 ")),
            runtime: signed_in(),
            official: true,
            kind: CardKind::CodexAccount,
            account: Some((Service::Codex, Some("acct-1"), Explicit, None)),
            usage: (true, true, OfficialOnly),
        },
        Case {
            name: "早期没有 category 的绑号卡按身份认",
            app: AppType::Codex,
            provider: card(None, official(), bound("acct-1")),
            runtime: signed_out(),
            official: true,
            kind: CardKind::CodexAccount,
            account: Some((Service::Codex, Some("acct-1"), Explicit, None)),
            usage: (true, true, OfficialOnly),
        },
        Case {
            name: "写了 API Key 的官方 category 卡：不是 Codex CLI 登录，照普通官方卡",
            app: AppType::Codex,
            provider: card(OFFICIAL, codex_relay(), json!({})),
            runtime: signed_in(),
            official: true,
            kind: CardKind::Plain,
            account: None,
            usage: (true, false, OfficialOnly),
        },
        Case {
            name: "写了 API Key 的第三方卡",
            app: AppType::Codex,
            provider: card(THIRD_PARTY, codex_relay(), json!({})),
            runtime: signed_in(),
            official: false,
            kind: CardKind::Plain,
            account: None,
            usage: (true, false, Script),
        },
        Case {
            name: "别的应用下的 Codex OAuth 卡：绑了号",
            app: AppType::Claude,
            provider: card(
                THIRD_PARTY,
                claude_relay(),
                json!({ "providerType": "codex_oauth", "authBinding": binding("codex_oauth", "acct-2") }),
            ),
            runtime: signed_in(),
            official: false,
            kind: CardKind::CodexOAuth,
            account: Some((Service::Codex, Some("acct-2"), Explicit, None)),
            usage: (false, false, Script),
        },
        Case {
            name: "别的应用下的 Codex OAuth 卡：没绑，跟授权中心默认账号",
            app: AppType::ClaudeDesktop,
            provider: card(
                THIRD_PARTY,
                claude_relay(),
                json!({ "providerType": "codex_oauth" }),
            ),
            runtime: signed_in(),
            official: false,
            kind: CardKind::CodexOAuth,
            account: Some((Service::Codex, Some("cx-default"), FollowsDefault, None)),
            usage: (false, false, Script),
        },
        Case {
            name: "别的应用下的 Codex OAuth 卡：授权中心里一个账号都没有",
            app: AppType::Claude,
            provider: card(
                THIRD_PARTY,
                claude_relay(),
                json!({ "providerType": "codex_oauth" }),
            ),
            runtime: signed_out(),
            official: false,
            kind: CardKind::CodexOAuth,
            account: Some((
                Service::Codex,
                None,
                FollowsDefault,
                Some(AccountUnresolved::NoDefaultAccount),
            )),
            usage: (false, false, Script),
        },
    ]);
}

#[test]
fn xai_and_grok_cards() {
    let grok = |meta: Value| card(OFFICIAL, json!({ "config": "" }), meta);
    check(vec![
        Case {
            name: "Grok 官方卡没绑账号：跟 Grok CLI 自己的登录",
            app: AppType::GrokBuild,
            provider: grok(json!({})),
            runtime: signed_in(),
            official: true,
            kind: CardKind::Plain,
            account: None,
            usage: (true, false, OfficialOnly),
        },
        Case {
            name: "Grok 官方卡绑了 xAI 账号：默认查",
            app: AppType::GrokBuild,
            provider: grok(json!({ "authBinding": binding("xai_oauth", " user-1 ") })),
            runtime: signed_in(),
            official: true,
            kind: CardKind::GrokAccount,
            account: Some((Service::Xai, Some("user-1"), Explicit, None)),
            usage: (true, true, OfficialOnly),
        },
        Case {
            name: "Grok 下没写 category 的卡不按配置认官方",
            app: AppType::GrokBuild,
            provider: card(
                None,
                json!({ "config": "" }),
                json!({ "authBinding": binding("xai_oauth", "user-1") }),
            ),
            runtime: signed_in(),
            official: false,
            kind: CardKind::Plain,
            account: None,
            usage: (true, false, Script),
        },
        Case {
            name: "xAI OAuth 卡在哪个应用下都用 xAI 账号：绑了号",
            app: AppType::Codex,
            provider: card(
                THIRD_PARTY,
                codex_relay(),
                json!({ "providerType": "xai_oauth", "authBinding": binding("xai_oauth", "xai-1") }),
            ),
            runtime: signed_in(),
            official: false,
            kind: CardKind::XaiOAuth,
            account: Some((Service::Xai, Some("xai-1"), Explicit, None)),
            usage: (false, false, Script),
        },
        Case {
            name: "xAI OAuth 卡没绑：跟授权中心默认账号",
            app: AppType::Claude,
            provider: card(
                THIRD_PARTY,
                claude_relay(),
                json!({ "providerType": "xai_oauth" }),
            ),
            runtime: signed_in(),
            official: false,
            kind: CardKind::XaiOAuth,
            account: Some((Service::Xai, Some("xai-default"), FollowsDefault, None)),
            usage: (false, false, Script),
        },
        Case {
            name: "xAI OAuth 卡没绑、授权中心里没有 xAI 账号",
            app: AppType::Claude,
            provider: card(
                THIRD_PARTY,
                claude_relay(),
                json!({ "providerType": "xai_oauth" }),
            ),
            runtime: signed_out(),
            official: false,
            kind: CardKind::XaiOAuth,
            account: Some((
                Service::Xai,
                None,
                FollowsDefault,
                Some(AccountUnresolved::NoDefaultAccount),
            )),
            usage: (false, false, Script),
        },
    ]);
}

#[test]
fn copilot_cli_official_cards() {
    let official = || json!({ "env": { "COPILOT_MODEL": "gpt-5" } });
    let cli_not_in_auth_center = QuotaRuntime {
        copilot_cli_login: Some("octo".into()),
        ..signed_out()
    };
    check(vec![
        Case {
            name: "绑了授权中心账号：默认查",
            app: AppType::Copilot,
            provider: card(
                OFFICIAL,
                official(),
                json!({ "authBinding": binding("github_copilot", " gh-1 ") }),
            ),
            runtime: signed_in(),
            official: true,
            kind: CardKind::CopilotCliOfficial,
            account: Some((Service::Copilot, Some("gh-1"), Explicit, None)),
            usage: (true, true, CopilotOnly),
        },
        Case {
            name: "旧字段 githubAccountId 也算绑定；没写 category 按配置认官方",
            app: AppType::Copilot,
            provider: card(None, official(), json!({ "githubAccountId": "gh-old" })),
            runtime: signed_in(),
            official: true,
            kind: CardKind::CopilotCliOfficial,
            account: Some((Service::Copilot, Some("gh-old"), Explicit, None)),
            usage: (true, true, CopilotOnly),
        },
        Case {
            name: "没绑：跟 Copilot CLI 当前登录在授权中心里对应的号",
            app: AppType::Copilot,
            provider: card(OFFICIAL, official(), json!({})),
            runtime: signed_in(),
            official: true,
            kind: CardKind::CopilotCliOfficial,
            account: Some((Service::Copilot, Some("gh-cli"), FollowsClientLogin, None)),
            usage: (true, false, CopilotOnly),
        },
        Case {
            name: "没绑、CLI 登着的号不在授权中心：带上用户名",
            app: AppType::Copilot,
            provider: card(OFFICIAL, official(), json!({})),
            runtime: cli_not_in_auth_center.clone(),
            official: true,
            kind: CardKind::CopilotCliOfficial,
            account: Some((
                Service::Copilot,
                None,
                FollowsClientLogin,
                Some(AccountUnresolved::ClientAccountNotInAuthCenter {
                    login: "octo".into(),
                }),
            )),
            usage: (true, false, CopilotOnly),
        },
        Case {
            name: "没绑、CLI 没登录",
            app: AppType::Copilot,
            provider: card(OFFICIAL, official(), json!({})),
            runtime: signed_out(),
            official: true,
            kind: CardKind::CopilotCliOfficial,
            account: Some((
                Service::Copilot,
                None,
                FollowsClientLogin,
                Some(AccountUnresolved::ClientNotSignedIn),
            )),
            usage: (true, false, CopilotOnly),
        },
        Case {
            name: "绑了号：不管 CLI 登着谁",
            app: AppType::Copilot,
            provider: card(
                OFFICIAL,
                official(),
                json!({ "authBinding": binding("github_copilot", "gh-1") }),
            ),
            runtime: cli_not_in_auth_center,
            official: true,
            kind: CardKind::CopilotCliOfficial,
            account: Some((Service::Copilot, Some("gh-1"), Explicit, None)),
            usage: (true, true, CopilotOnly),
        },
        Case {
            name: "自带模型卡不是官方卡，留着的 GitHub 绑定不算",
            app: AppType::Copilot,
            provider: card(
                None,
                json!({ "provider": { "type": "openai", "baseUrl": "https://relay.example" } }),
                json!({ "authBinding": binding("github_copilot", "gh-1") }),
            ),
            runtime: signed_in(),
            official: false,
            kind: CardKind::Plain,
            account: None,
            usage: (true, false, Script),
        },
        Case {
            name: "旧形状的自带模型卡（COPILOT_PROVIDER_BASE_URL）同样不是官方卡",
            app: AppType::Copilot,
            provider: card(
                None,
                json!({ "env": { "COPILOT_PROVIDER_BASE_URL": "https://relay.example" } }),
                json!({}),
            ),
            runtime: signed_in(),
            official: false,
            kind: CardKind::Plain,
            account: None,
            usage: (true, false, Script),
        },
    ]);
}

#[test]
fn copilot_proxy_cards_and_how_they_are_recognised() {
    let declared = |meta: Value| card(THIRD_PARTY, claude_relay(), meta);
    let legacy_url = || json!({ "env": { "ANTHROPIC_BASE_URL": "https://api.githubcopilot.com" } });
    check(vec![
        Case {
            name: "声明了类型、绑了号",
            app: AppType::Claude,
            provider: declared(
                json!({ "providerType": "github_copilot", "authBinding": binding("github_copilot", "gh-1") }),
            ),
            runtime: signed_in(),
            official: false,
            kind: CardKind::CopilotProxy,
            account: Some((Service::Copilot, Some("gh-1"), Explicit, None)),
            usage: (false, false, CopilotOnly),
        },
        Case {
            name: "声明了类型、没绑：跟授权中心默认账号",
            app: AppType::Codex,
            provider: card(
                THIRD_PARTY,
                codex_relay(),
                json!({ "providerType": "github_copilot" }),
            ),
            runtime: signed_in(),
            official: false,
            kind: CardKind::CopilotProxy,
            account: Some((Service::Copilot, Some("gh-default"), FollowsDefault, None)),
            usage: (false, false, CopilotOnly),
        },
        Case {
            name: "声明了类型、授权中心里一个 GitHub 账号都没有",
            app: AppType::Claude,
            provider: declared(json!({ "providerType": "github_copilot" })),
            runtime: signed_out(),
            official: false,
            kind: CardKind::CopilotProxy,
            account: Some((
                Service::Copilot,
                None,
                FollowsDefault,
                Some(AccountUnresolved::NoDefaultAccount),
            )),
            usage: (false, false, CopilotOnly),
        },
        Case {
            name: "只有用量模板是 github_copilot 的卡也算，旧字段 githubAccountId 算绑定",
            app: AppType::GrokBuild,
            provider: card(
                THIRD_PARTY,
                json!({ "config": "" }),
                json!({ "usage_script": script("github_copilot"), "githubAccountId": "gh-2" }),
            ),
            runtime: signed_in(),
            official: false,
            kind: CardKind::CopilotProxy,
            account: Some((Service::Copilot, Some("gh-2"), Explicit, None)),
            usage: (false, false, CopilotOnly),
        },
        Case {
            name: "只按旧地址认出的卡：照普通卡画，不写 GitHub 账号，入口照常",
            app: AppType::Claude,
            provider: card(
                THIRD_PARTY,
                legacy_url(),
                json!({ "githubAccountId": "gh-2" }),
            ),
            runtime: signed_in(),
            official: false,
            kind: CardKind::Plain,
            account: None,
            usage: (true, false, Script),
        },
        Case {
            name: "Copilot CLI 自己的自带模型卡存着 Copilot 模板：不是反代卡",
            app: AppType::Copilot,
            provider: card(
                None,
                json!({ "provider": { "type": "openai", "baseUrl": "https://relay.example" } }),
                json!({ "usage_script": script("github_copilot") }),
            ),
            runtime: signed_in(),
            official: false,
            kind: CardKind::Plain,
            account: None,
            usage: (true, false, Script),
        },
    ]);

    let evidence = |app: AppType, provider: &Provider| copilot_evidence(&app, provider);
    assert_eq!(
        evidence(
            AppType::Claude,
            &declared(json!({ "providerType": "github_copilot" }))
        ),
        Some(CopilotEvidence::Declared)
    );
    assert_eq!(
        evidence(
            AppType::Claude,
            &declared(json!({ "usage_script": script("github_copilot") }))
        ),
        Some(CopilotEvidence::UsageTemplate)
    );
    let legacy = card(THIRD_PARTY, legacy_url(), json!({}));
    assert_eq!(
        evidence(AppType::Claude, &legacy),
        Some(CopilotEvidence::LegacyUrl)
    );
    // 只按旧地址认出的卡：用量脚本的查询路径仍查 Copilot 额度，但卡不按反代卡画
    assert!(identify(&AppType::Claude, &legacy, &signed_in()).script_path_queries_copilot());
    assert!(!CopilotEvidence::LegacyUrl.is_proxy_card(&AppType::Claude));
    // Copilot CLI 下声明的类型、旧地址都不算，只有用量模板说明脚本路径查的是 Copilot
    assert_eq!(
        evidence(
            AppType::Copilot,
            &declared(json!({ "providerType": "github_copilot" }))
        ),
        None
    );
    assert_eq!(evidence(AppType::Copilot, &legacy), None);
    assert_eq!(
        evidence(
            AppType::Claude,
            &declared(json!({ "providerType": "codex_oauth" }))
        ),
        None
    );
}

/// 类型或绑定已经是别的、用量模板还留着 Copilot 的旧卡：副标题写它实际用的那种账号，
/// 额度仍按 Copilot 反代卡查 GitHub 账号的，也没有用量配置入口。
#[test]
fn stale_copilot_template_keeps_the_subtitle_on_the_declared_account() {
    let stale = || script("github_copilot");
    let codebuddy = crate::codebuddy_config::OFFICIAL_AUTH_PROVIDER;
    // (名字, 应用, 卡, 副标题按哪种卡写, 副标题的账号)
    let cases: Vec<(&str, AppType, Provider, CardKind, Option<Account>)> = vec![
        (
            "别的应用下的 Codex OAuth 卡",
            AppType::Claude,
            card(
                THIRD_PARTY,
                claude_relay(),
                json!({ "providerType": "codex_oauth", "authBinding": binding("codex_oauth", "cx-1"), "usage_script": stale() }),
            ),
            CardKind::CodexOAuth,
            Some((Service::Codex, Some("cx-1"), Explicit, None)),
        ),
        (
            "别的应用下没绑号的 Codex OAuth 卡",
            AppType::Claude,
            card(
                THIRD_PARTY,
                claude_relay(),
                json!({ "providerType": "codex_oauth", "usage_script": stale() }),
            ),
            CardKind::CodexOAuth,
            Some((Service::Codex, Some("cx-default"), FollowsDefault, None)),
        ),
        (
            "绑了号的 Codex 官方卡",
            AppType::Codex,
            card(
                OFFICIAL,
                json!({ "auth": {}, "config": "" }),
                json!({ "authBinding": binding("codex_oauth", "cx-1"), "usage_script": stale() }),
            ),
            CardKind::CodexAccount,
            Some((Service::Codex, Some("cx-1"), Explicit, None)),
        ),
        (
            "跟 Codex CLI 登录的 Codex 官方卡",
            AppType::Codex,
            card(
                OFFICIAL,
                json!({ "auth": {}, "config": "" }),
                json!({ "usage_script": stale() }),
            ),
            CardKind::CodexNativeLogin,
            None,
        ),
        (
            "绑了号的 Claude 官方卡",
            AppType::Claude,
            card(
                OFFICIAL,
                json!({ "env": {} }),
                json!({ "authBinding": binding("claude_official", "acct-1"), "usage_script": stale() }),
            ),
            CardKind::ClaudeAccount,
            Some((Service::Claude, Some("acct-1"), Explicit, None)),
        ),
        (
            "绑了号的 Grok 官方卡",
            AppType::GrokBuild,
            card(
                OFFICIAL,
                json!({ "config": "" }),
                json!({ "authBinding": binding("xai_oauth", "user-1"), "usage_script": stale() }),
            ),
            CardKind::GrokAccount,
            Some((Service::Xai, Some("user-1"), Explicit, None)),
        ),
        (
            "WorkBuddy 官方登录卡",
            AppType::WorkBuddy,
            card(
                OFFICIAL,
                json!({}),
                json!({ "authBinding": binding("workbuddy_account", "wb-1"), "usage_script": stale() }),
            ),
            CardKind::WorkbuddyOfficial,
            Some((Service::Workbuddy, Some("wb-1"), Explicit, None)),
        ),
        (
            "CodeBuddy 官方登录卡",
            AppType::Codebuddy,
            card(
                OFFICIAL,
                json!({}),
                json!({ "authBinding": binding(codebuddy, "u1"), "usage_script": stale() }),
            ),
            CardKind::CodebuddyOfficial,
            Some((Service::Codebuddy, Some("u1"), Explicit, None)),
        ),
        (
            "绑了号的 Antigravity 官方卡",
            AppType::Agy,
            card(
                OFFICIAL,
                json!({ "env": {} }),
                json!({ "authBinding": binding("agy_oauth", "agy-1"), "usage_script": stale() }),
            ),
            CardKind::AgyOfficial,
            Some((Service::Agy, Some("agy-1"), Explicit, None)),
        ),
    ];
    for (name, app, provider, kind, account) in cases {
        let identity = identify(&app, &provider, &signed_in());
        assert_eq!(identity.kind, kind, "{name}: kind");
        assert_eq!(
            identity.account.as_ref().map(account_summary),
            account.map(expected_account),
            "{name}: account"
        );
        // 额度仍是 Copilot 的：跟授权中心的默认 GitHub 账号
        assert_eq!(
            identity.copilot_proxy_account().map(account_summary),
            Some((
                Service::Copilot,
                Some("gh-default".to_string()),
                FollowsDefault,
                None
            )),
            "{name}: copilot account"
        );
        assert!(!identity.usage.configurable, "{name}: usage entry");
        assert_eq!(identity.usage.templates, CopilotOnly, "{name}: templates");
        // 只有读不到 agy 登录的 Antigravity 官方卡会退到 GitHub 账号，别的不换
        assert_eq!(
            identity.subtitle_fallback.is_some(),
            kind == CardKind::AgyOfficial,
            "{name}: fallback"
        );
    }
}

/// xAI OAuth 卡上留着 Copilot 用量模板：副标题先写 GitHub 账号，读不到时退到 xAI 账号。
#[test]
fn stale_copilot_template_on_an_xai_oauth_card_writes_github_first() {
    let provider = card(
        THIRD_PARTY,
        claude_relay(),
        json!({
            "providerType": "xai_oauth",
            "authBinding": binding("xai_oauth", "xai-1"),
            "usage_script": script("github_copilot"),
        }),
    );
    let identity = identify(&AppType::Claude, &provider, &signed_out());
    assert_eq!(identity.kind, CardKind::CopilotProxy);
    assert_eq!(
        identity.account.as_ref().map(account_summary),
        Some((
            Service::Copilot,
            None,
            FollowsDefault,
            Some(AccountUnresolved::NoDefaultAccount)
        ))
    );
    assert_eq!(identity.account.as_ref(), identity.copilot_proxy_account());
    assert_eq!(
        identity.subtitle_fallback.as_ref().map(account_summary),
        Some((Service::Xai, Some("xai-1".to_string()), Explicit, None))
    );
    assert!(!identity.usage.configurable);

    // 没有残留模板的卡没有这个回退，也不按 Copilot 查额度
    let plain = card(
        THIRD_PARTY,
        claude_relay(),
        json!({ "providerType": "xai_oauth" }),
    );
    let identity = identify(&AppType::Claude, &plain, &signed_in());
    assert_eq!(identity.subtitle_fallback, None);
    assert_eq!(identity.copilot_proxy_account(), None);
}

/// 不是反代卡、用量查询却查 Copilot 额度的卡（只按旧地址认出来的；Copilot CLI 下用量模板
/// 还留着 Copilot 的自带模型卡）：身份照普通卡（副标题、用量入口、模板集都不变），另外
/// 说明它查哪个 GitHub 账号——卡上绑的，没绑跟授权中心的默认账号。空白的绑定不换成默认
/// 账号。反代卡、Copilot CLI 官方卡、和 Copilot 无关的卡没有这一项。
#[test]
fn copilot_usage_account_of_non_proxy_cards() {
    let legacy = |meta: Value| {
        card(
            THIRD_PARTY,
            json!({ "env": { "ANTHROPIC_BASE_URL": "https://api.githubcopilot.com" } }),
            meta,
        )
    };
    let byok = |meta: Value| {
        card(
            None,
            json!({ "provider": { "type": "openai", "baseUrl": "https://relay.example" } }),
            meta,
        )
    };
    let usage_account = |app: AppType, provider: &Provider, runtime: &QuotaRuntime| {
        let identity = identify(&app, provider, runtime);
        // 这种卡照普通卡画
        if identity.copilot_usage_account().is_some() {
            assert_eq!(identity.kind, CardKind::Plain);
            assert_eq!(identity.account, None);
            assert_eq!(identity.copilot_proxy_account(), None);
            assert!(identity.script_path_queries_copilot());
            assert!(identity.usage.configurable);
            assert_eq!(identity.usage.templates, Script);
        }
        identity.copilot_usage_account().map(|account| {
            (
                account_summary(account),
                account.bound_raw().map(str::to_string),
            )
        })
    };
    let default = |id: Option<&str>| {
        Some((
            (
                Service::Copilot,
                id.map(str::to_string),
                FollowsDefault,
                id.is_none().then_some(AccountUnresolved::NoDefaultAccount),
            ),
            None,
        ))
    };
    let bound = |id: &str, raw: &str| {
        Some((
            (Service::Copilot, Some(id.to_string()), Explicit, None),
            Some(raw.to_string()),
        ))
    };

    // 只按旧地址认出来的卡
    assert_eq!(
        usage_account(AppType::Claude, &legacy(json!({})), &signed_in()),
        default(Some("gh-default"))
    );
    assert_eq!(
        usage_account(AppType::Claude, &legacy(json!({})), &signed_out()),
        default(None)
    );
    for meta in [
        json!({ "githubAccountId": " gh-old " }),
        json!({ "authBinding": binding("github_copilot", " gh-old ") }),
    ] {
        for runtime in [signed_in(), signed_out()] {
            assert_eq!(
                usage_account(AppType::Claude, &legacy(meta.clone()), &runtime),
                bound("gh-old", " gh-old ")
            );
        }
    }
    // 空白的绑定：不换成默认账号，定不出账号
    assert_eq!(
        usage_account(
            AppType::Claude,
            &legacy(json!({ "githubAccountId": "  " })),
            &signed_in()
        ),
        Some((
            (
                Service::Copilot,
                None,
                Explicit,
                Some(AccountUnresolved::NotBound)
            ),
            Some("  ".to_string())
        ))
    );

    // Copilot CLI 下用量模板还留着 Copilot 的自带模型卡
    let stale = byok(json!({ "usage_script": script("github_copilot") }));
    assert_eq!(
        usage_account(AppType::Copilot, &stale, &signed_in()),
        default(Some("gh-default"))
    );
    assert_eq!(
        usage_account(AppType::Copilot, &stale, &signed_out()),
        default(None)
    );

    // 没有这一项的卡：反代卡（另有 `copilot_proxy_account`）、Copilot CLI 官方卡、无关的卡
    let proxy = card(
        THIRD_PARTY,
        claude_relay(),
        json!({ "providerType": "github_copilot" }),
    );
    let template_proxy = card(
        THIRD_PARTY,
        claude_relay(),
        json!({ "usage_script": script("github_copilot") }),
    );
    let cli_official = card(
        OFFICIAL,
        json!({ "env": { "COPILOT_MODEL": "gpt-5" } }),
        json!({ "usage_script": script("github_copilot") }),
    );
    let unrelated = card(THIRD_PARTY, claude_relay(), json!({}));
    for (app, provider) in [
        (AppType::Claude, &proxy),
        (AppType::Claude, &template_proxy),
        (AppType::Copilot, &cli_official),
        (
            AppType::Copilot,
            &byok(json!({ "usage_script": script("custom") })),
        ),
        (AppType::Claude, &unrelated),
    ] {
        assert_eq!(usage_account(app, provider, &signed_in()), None);
    }
}

#[test]
fn google_cards() {
    let official = || json!({ "env": {}, "config": {} });
    let cannot_switch = QuotaRuntime {
        agy_can_switch: false,
        ..signed_in()
    };
    let bound = || {
        card(
            OFFICIAL,
            official(),
            json!({ "authBinding": binding("agy_oauth", "acct-1") }),
        )
    };
    check(vec![
        Case {
            name: "Antigravity 官方卡绑了号：没存过用量配置时默认查",
            app: AppType::Agy,
            provider: bound(),
            runtime: signed_in(),
            official: true,
            kind: CardKind::AgyOfficial,
            account: Some((Service::Agy, Some("acct-1"), Explicit, None)),
            usage: (true, true, OfficialOnly),
        },
        Case {
            name: "Antigravity 官方卡没绑：跟 agy 当前登录",
            app: AppType::Agy,
            provider: card(OFFICIAL, official(), json!({})),
            runtime: signed_in(),
            official: true,
            kind: CardKind::AgyOfficial,
            account: Some((Service::Agy, Some("agy-current"), FollowsClientLogin, None)),
            usage: (true, true, OfficialOnly),
        },
        Case {
            name: "Antigravity 官方卡没绑、还没读到 agy 登着谁",
            app: AppType::Agy,
            provider: card(None, official(), json!({})),
            runtime: signed_out(),
            official: true,
            kind: CardKind::AgyOfficial,
            account: Some((
                Service::Agy,
                None,
                FollowsClientLogin,
                Some(AccountUnresolved::ClientLoginUnknown),
            )),
            usage: (true, true, OfficialOnly),
        },
        Case {
            name: "不能切号的平台上绑定不生效",
            app: AppType::Agy,
            provider: bound(),
            runtime: cannot_switch,
            official: true,
            kind: CardKind::Plain,
            account: None,
            usage: (true, true, OfficialOnly),
        },
        Case {
            name: "写了网关 Key 的卡不是官方卡",
            app: AppType::Agy,
            provider: card(
                None,
                json!({ "env": { "GEMINI_API_KEY": "sk", "GOOGLE_GEMINI_BASE_URL": "https://gw.example" } }),
                json!({ "authBinding": binding("agy_oauth", "acct-1") }),
            ),
            runtime: signed_in(),
            official: false,
            kind: CardKind::Plain,
            account: None,
            usage: (true, false, Script),
        },
        Case {
            name: "Gemini 的 Google 登录卡（没有 Key 和地址）",
            app: AppType::Gemini,
            provider: card(None, json!({ "env": {} }), json!({})),
            runtime: signed_in(),
            official: true,
            kind: CardKind::Plain,
            account: None,
            usage: (true, false, OfficialOnly),
        },
    ]);
}

#[test]
fn managed_login_cards_of_workbuddy_codebuddy_and_kimi() {
    let codebuddy = crate::codebuddy_config::OFFICIAL_AUTH_PROVIDER;
    check(vec![
        Case {
            name: "WorkBuddy 官方登录卡",
            app: AppType::WorkBuddy,
            provider: card(
                OFFICIAL,
                json!({}),
                json!({ "authBinding": binding("workbuddy_account", " wb-1 ") }),
            ),
            runtime: signed_in(),
            official: true,
            kind: CardKind::WorkbuddyOfficial,
            account: Some((Service::Workbuddy, Some("wb-1"), Explicit, None)),
            usage: (false, false, Script),
        },
        Case {
            name: "WorkBuddy 官方登录卡还没绑账号",
            app: AppType::WorkBuddy,
            provider: card(OFFICIAL, json!({}), json!({})),
            runtime: signed_in(),
            official: true,
            kind: CardKind::WorkbuddyOfficial,
            account: Some((
                Service::Workbuddy,
                None,
                Explicit,
                Some(AccountUnresolved::NotBound),
            )),
            usage: (false, false, Script),
        },
        Case {
            name: "WorkBuddy 自带模型卡",
            app: AppType::WorkBuddy,
            provider: card(None, json!({}), json!({})),
            runtime: signed_in(),
            official: false,
            kind: CardKind::Plain,
            account: None,
            usage: (true, false, Script),
        },
        Case {
            name: "CodeBuddy 官方登录卡",
            app: AppType::Codebuddy,
            provider: card(
                OFFICIAL,
                json!({}),
                json!({ "authBinding": binding(codebuddy, "u1") }),
            ),
            runtime: signed_in(),
            official: true,
            kind: CardKind::CodebuddyOfficial,
            account: Some((Service::Codebuddy, Some("u1"), Explicit, None)),
            usage: (false, false, Script),
        },
        Case {
            name: "CodeBuddy 官方登录卡还没绑账号",
            app: AppType::Codebuddy,
            provider: card(OFFICIAL, json!({}), json!({})),
            runtime: signed_in(),
            official: true,
            kind: CardKind::CodebuddyOfficial,
            account: Some((
                Service::Codebuddy,
                None,
                Explicit,
                Some(AccountUnresolved::NotBound),
            )),
            usage: (false, false, Script),
        },
        Case {
            name: "Kimi 官方账号卡：账号就是供应商 id，不看 category",
            app: AppType::Kimi,
            provider: card_with_id(
                "kimi-acct",
                None,
                json!({ "provider": { "type": "kimi", "oauth": { "storage": "file", "key": "oauth/kimi-code" } } }),
                json!({}),
            ),
            runtime: signed_in(),
            official: true,
            kind: CardKind::KimiOfficial,
            account: Some((Service::Kimi, Some("kimi-acct"), Explicit, None)),
            usage: (false, false, Script),
        },
        Case {
            name: "Kimi 的第三方卡：写了 official category 也不算",
            app: AppType::Kimi,
            provider: card(
                OFFICIAL,
                json!({ "provider": { "type": "openai", "base_url": "https://relay.example" } }),
                json!({}),
            ),
            runtime: signed_in(),
            official: false,
            kind: CardKind::Plain,
            account: None,
            usage: (true, false, Script),
        },
        Case {
            name: "不按配置认官方的应用：没写 category 就不是官方卡",
            app: AppType::OpenCode,
            provider: card(None, json!({}), json!({})),
            runtime: signed_in(),
            official: false,
            kind: CardKind::Plain,
            account: None,
            usage: (true, false, Script),
        },
    ]);
}

/// 卡上绑的号原样留着（界面的额度查询键用它），定下来的账号去掉首尾空白；空白的当没绑。
#[test]
fn bound_account_keeps_the_stored_text_next_to_the_trimmed_id() {
    let provider = card(
        THIRD_PARTY,
        claude_relay(),
        json!({ "providerType": "xai_oauth", "authBinding": binding("xai_oauth", " xai-1 ") }),
    );
    let identity = identify(&AppType::Claude, &provider, &signed_in());
    let account = identity.account.expect("xai account");
    assert_eq!(account.account_id.as_deref(), Some("xai-1"));
    assert_eq!(account.bound_raw(), Some(" xai-1 "));

    let blank = card(
        THIRD_PARTY,
        claude_relay(),
        json!({ "providerType": "xai_oauth", "authBinding": binding("xai_oauth", "   ") }),
    );
    let account = identify(&AppType::Claude, &blank, &signed_in())
        .account
        .expect("xai account");
    assert_eq!(account.binding, FollowsDefault);
    assert_eq!(account.account_id.as_deref(), Some("xai-default"));
    assert_eq!(account.bound_raw(), None);
}

#[test]
fn identity_serializes_for_the_provider_card() {
    let bound = card(
        OFFICIAL,
        json!({ "env": {} }),
        json!({ "authBinding": binding("claude_official", " acct-1 ") }),
    );
    assert_eq!(
        serde_json::to_value(identify(&AppType::Claude, &bound, &signed_in())).unwrap(),
        json!({
            "official": true,
            "kind": "claudeAccount",
            "account": {
                "service": "claude",
                "accountId": "acct-1",
                "binding": "explicit",
                "unresolved": null,
            },
            "subtitleFallback": null,
            "usage": {
                "configurable": true,
                "defaultEnabled": true,
                "templates": "officialSubscription",
            },
        })
    );

    let cli = card(OFFICIAL, json!({ "env": {} }), json!({}));
    let runtime = QuotaRuntime {
        copilot_cli_login: Some("octo".into()),
        ..signed_out()
    };
    assert_eq!(
        serde_json::to_value(identify(&AppType::Copilot, &cli, &runtime).account).unwrap(),
        json!({
            "service": "copilot",
            "accountId": null,
            "binding": "followsClientLogin",
            "unresolved": { "reason": "clientAccountNotInAuthCenter", "login": "octo" },
        })
    );
    for (kind, name) in [
        (CardKind::Plain, "plain"),
        (CardKind::CopilotCliOfficial, "copilotCliOfficial"),
        (CardKind::CopilotProxy, "copilotProxy"),
        (CardKind::CodexNativeLogin, "codexNativeLogin"),
        (CardKind::CodexAccount, "codexAccount"),
        (CardKind::CodexOAuth, "codexOAuth"),
        (CardKind::GrokAccount, "grokAccount"),
        (CardKind::XaiOAuth, "xaiOAuth"),
        (CardKind::WorkbuddyOfficial, "workbuddyOfficial"),
        (CardKind::CodebuddyOfficial, "codebuddyOfficial"),
        (CardKind::KimiOfficial, "kimiOfficial"),
        (CardKind::ClaudeAccount, "claudeAccount"),
        (CardKind::AgyOfficial, "agyOfficial"),
    ] {
        assert_eq!(serde_json::to_value(kind).unwrap(), json!(name));
    }
}

/// 路由用的「官方账号卡」和卡片的「官方卡」不是一个口径：没写 category、也没有自定义地址
/// 的 Claude 卡是官方卡，但照常经路由。
/// Qoder CLI（累加式，没有账号额度）：官方账号卡是官方卡、没有用量配置入口，托盘点了跳
/// 应用页（换号要经授权中心）；自带模型卡照普通第三方卡，有用量配置入口。
#[test]
fn qoder_cards() {
    let app = AppType::Qoder;
    for runtime in [signed_in(), signed_out()] {
        let official = card(OFFICIAL, json!({}), json!({}));
        let identity = identify(&app, &official, &runtime);
        assert!(identity.official);
        assert_eq!(identity.kind, CardKind::Plain);
        assert!(identity.account.is_none());
        assert!(!identity.usage.configurable);
        assert!(opens_app_page(&app, &official));

        let relay = card(
            THIRD_PARTY,
            json!({ "baseUrl": "https://relay.example/v1", "apiKey": "sk" }),
            json!({ "usage_script": script("balance") }),
        );
        let identity = identify(&app, &relay, &runtime);
        assert!(!identity.official);
        assert_eq!(identity.kind, CardKind::Plain);
        assert!(identity.usage.configurable);
        assert_eq!(identity.usage.templates, UsageTemplates::Script);
        assert!(!opens_app_page(&app, &relay));
    }
}

#[test]
fn official_account_for_routing_is_narrower_than_official_card() {
    let no_category = card(None, json!({ "env": {} }), json!({}));
    assert!(is_official_card(&AppType::Claude, &no_category));
    assert!(!is_official_account(&AppType::Claude, &no_category));

    let official = card(OFFICIAL, json!({ "env": {} }), json!({}));
    assert!(is_official_account(&AppType::Claude, &official));

    // Codex 早期绑定托管账号的官方卡没有 category
    let codex_bound = card(
        None,
        json!({ "auth": {}, "config": "" }),
        json!({ "authBinding": binding("codex_oauth", "acct-1") }),
    );
    assert!(is_official_account(&AppType::Codex, &codex_bound));
}

// ─── 护栏：身份只在这里判断 ──────────────────────────────────────────────────────

/// 读卡上绑定的账号、认 Copilot 卡：托盘、命令层、额度模块都不能自己做。
const FORBIDDEN_ACCOUNT_RULES: &[&str] = &[
    "managed_account_id_for(",
    ".auth_binding",
    "github_account_id",
    "is_github_copilot()",
    "is_copilot_url(",
    "ProviderKind::of(",
    "is_codex_oauth()",
    "is_xai_oauth()",
    "fn is_official_card(",
    "fn is_copilot_proxy(",
    // 各应用切换逻辑里“这张卡绑了哪个号 / 是不是官方登录”的函数：切换用得着，拿来认卡
    // 就是另一份身份判断
    "grok_direct::bound_account(",
    "agy_direct::bound_account_id(",
    "is_codex_official_provider(",
];
/// 认官方卡：托盘、命令层、额度模块都不能自己比 category。
const FORBIDDEN_CATEGORY_RULES: &[&str] = &[
    "has_official_category()",
    "is_official_category(",
    "== Some(\"official\")",
    "fn is_official_account(",
];
/// 托盘和命令层（相对 `src/`）。
const DISPLAY_SCOPES: &[&str] = &["tray.rs", "tray_panel.rs", "commands/"];
/// 额度模块：两类写法同样都查。「账号定不出时沿用脚本路径」要知道卡的 category 标没标
/// 官方，问身份（`CardIdentity::declared_official`），不自己读卡。
const QUOTA_SCOPE: &str = "services/quota/";
/// 有意留下的读取：(文件, 写法, 原因)。
const ALLOWED: &[(&str, &str, &str)] = &[
    (
        "commands/stream_check.rs",
        "is_github_copilot()",
        "连通性检测替这次请求取 Copilot 令牌，和代理转发同一口径（含旧地址），不是卡片的身份",
    ),
    (
        "commands/stream_check.rs",
        "managed_account_id_for(",
        "同上：这次请求用哪个 GitHub 账号的令牌",
    ),
];

fn identity_rule_violation(relative: &str, line: &str) -> Option<&'static str> {
    let in_display = DISPLAY_SCOPES
        .iter()
        .any(|scope| relative == *scope || relative.starts_with(scope));
    let in_quota = relative.starts_with(QUOTA_SCOPE);
    if !in_display && !in_quota {
        return None;
    }
    FORBIDDEN_ACCOUNT_RULES
        .iter()
        .chain(FORBIDDEN_CATEGORY_RULES)
        .find(|pattern| line.contains(*pattern))
        .filter(|pattern| {
            !ALLOWED
                .iter()
                .any(|(file, allowed, _)| *file == relative && allowed == *pattern)
        })
        .copied()
}

#[test]
fn identity_rule_patterns_catch_a_private_identity_decision() {
    let caught_anywhere = [
        "        .and_then(|meta| meta.managed_account_id_for(\"codex_oauth\"))",
        "    let bound = provider.meta.as_ref()?.auth_binding.as_ref()?;",
        "    provider.is_github_copilot()",
        "    if provider_kind::is_copilot_url(url) {",
        "    } else if provider.is_codex_oauth() {",
        "fn is_copilot_proxy(app: &AppType, provider: &Provider) -> bool {",
        "        if let Some(id) = crate::services::provider::grok_direct::bound_account(provider) {",
        "    crate::services::provider::agy_direct::bound_account_id(provider)",
        "    if crate::proxy::providers::is_codex_official_provider(provider) {",
    ];
    for line in caught_anywhere {
        for file in [
            "tray.rs",
            "commands/provider.rs",
            "services/quota/source.rs",
        ] {
            assert!(
                identity_rule_violation(file, line).is_some(),
                "{file}: {line}"
            );
        }
        // 切换、代理转发等别处照常读卡上的字段
        assert_eq!(
            identity_rule_violation("services/provider/grok_direct.rs", line),
            None,
            "{line}"
        );
    }
    let category_rules = [
        "    provider.has_official_category()",
        "    if provider.category.as_deref() == Some(\"official\") {",
        "fn is_official_account(app: &AppType, provider: &Provider) -> bool {",
    ];
    for line in category_rules {
        for file in [
            "tray.rs",
            "commands/provider.rs",
            "services/quota/source.rs",
        ] {
            assert!(
                identity_rule_violation(file, line).is_some(),
                "{file}: {line}"
            );
        }
        assert_eq!(
            identity_rule_violation("services/provider/grok_direct.rs", line),
            None,
            "{line}"
        );
    }
    // 额度模块问身份要这件事，不算自己读卡
    assert_eq!(
        identity_rule_violation(
            "services/quota/source.rs",
            "            && (!identity.declared_official()"
        ),
        None
    );
    let allowed = [
        "    let identity = provider_identity::identify(app, provider, &accounts.quota);",
        "        official: provider_identity::is_official_account(app, provider),",
        "    let managed_oauth = ProviderKind::declared(provider).is_some();",
        "        official.category = Some(\"official\".to_string());",
        "            auth_binding: Some(AuthBinding {",
    ];
    for line in allowed {
        assert_eq!(identity_rule_violation("tray.rs", line), None, "{line}");
        assert_eq!(
            identity_rule_violation("commands/failover.rs", line),
            None,
            "{line}"
        );
    }
    assert_eq!(
        identity_rule_violation(
            "commands/stream_check.rs",
            "    let is_copilot = provider.is_github_copilot();"
        ),
        None
    );
    assert!(identity_rule_violation(
        "commands/stream_check.rs",
        "    provider.has_official_category()"
    )
    .is_some());
}

fn rust_files(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
    for entry in std::fs::read_dir(dir).expect("read src dir") {
        let path = entry.expect("dir entry").path();
        if path.is_dir() {
            rust_files(&path, out);
        } else if path.extension().is_some_and(|ext| ext == "rs") {
            out.push(path);
        }
    }
}

#[test]
fn card_identity_is_decided_only_here() {
    let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = Vec::new();
    rust_files(&src, &mut files);
    files.sort();

    let mut violations = Vec::new();
    for path in files {
        // `tests.rs` 是 `#[cfg(test)]` 子模块，整个文件都是测试代码
        if path.file_name().is_some_and(|name| name == "tests.rs") {
            continue;
        }
        let relative = path
            .strip_prefix(&src)
            .unwrap_or(&path)
            .display()
            .to_string()
            .replace('\\', "/");
        let source = std::fs::read_to_string(&path).expect("read source");
        for (index, line) in production_part(&source).lines().enumerate() {
            if let Some(pattern) = identity_rule_violation(&relative, line) {
                violations.push(format!("src/{relative}:{}: `{pattern}`", index + 1));
            }
        }
    }

    assert!(
        violations.is_empty(),
        "card identity decided outside src/provider_identity.rs:\n  {}\n\
         Ask provider_identity::identify(app, provider, &QuotaRuntime) whose card it is \
         (official, kind, account, usage); do not read authBinding, compare category or \
         recognise Copilot cards again in the tray, the commands or the quota module.",
        violations.join("\n  ")
    );
    for (file, pattern, reason) in ALLOWED {
        assert!(!reason.trim().is_empty(), "{file}: `{pattern}` 没写原因");
        let source = std::fs::read_to_string(src.join(file)).expect("read allowed file");
        assert!(
            production_part(&source).contains(pattern),
            "{file} no longer contains `{pattern}`: drop it from ALLOWED"
        );
    }
}
