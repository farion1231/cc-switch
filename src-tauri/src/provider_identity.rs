//! 供应商卡片的身份：是不是官方卡、用的是哪个服务的哪个账号、界面按哪种卡画、用量配置
//! 入口和默认开关。
//!
//! 只有这里判断。额度来源解析（`services::quota::resolve`）、托盘的账号标签、供应商卡片
//! 的副标题和用量配置弹窗用的是同一份 [`CardIdentity`]：卡片经 `get_provider_cards` 命令
//! 拿到它，不再读 `meta` / `settingsConfig` / `category` 自己判断。
//! `tests::card_identity_is_decided_only_here` 会在托盘、命令层、来源解析自己读绑定账号、
//! 认官方卡、认 Copilot 卡时让构建失败。

use serde::Serialize;

use crate::app_config::AppType;
use crate::provider::usage_template::GITHUB_COPILOT as TEMPLATE_GITHUB_COPILOT;
use crate::provider::Provider;
use crate::provider_kind::ProviderKind;
use crate::services::quota::{QuotaAccountService, QuotaRuntime};

/// 界面按哪种卡画（副标题写什么）。一张卡只有一种：几条规则都对得上时取排在前面的
/// （见 [`identify`]）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum CardKind {
    /// 没有专门画法的卡：第三方、自定义，以及用客户端自己登录的官方卡
    Plain,
    /// GitHub Copilot CLI 官方卡
    CopilotCliOfficial,
    /// Copilot 反代卡（别的应用下用 GitHub Copilot 账号），且没有别的身份可写
    CopilotProxy,
    /// Codex 官方卡，跟着 Codex CLI 自己的登录
    CodexNativeLogin,
    /// Codex 官方卡，绑了授权中心的 ChatGPT 账号
    CodexAccount,
    /// 别的应用下的 Codex OAuth 卡
    #[serde(rename = "codexOAuth")]
    CodexOAuth,
    /// Grok 官方卡，绑了授权中心的 xAI 账号
    GrokAccount,
    /// xAI OAuth 卡
    #[serde(rename = "xaiOAuth")]
    XaiOAuth,
    /// WorkBuddy 官方登录卡
    WorkbuddyOfficial,
    /// CodeBuddy 官方登录卡
    CodebuddyOfficial,
    /// Kimi 官方账号卡：每张卡就是授权中心里的一个账号
    KimiOfficial,
    /// Claude 官方卡，绑了授权中心的 Claude 账号
    ClaudeAccount,
    /// Antigravity 官方卡（能切 agy 登录的平台上）：绑了号用那个号，没绑跟 agy 当前登录
    AgyOfficial,
}

impl CardKind {
    /// 副标题写账号的卡（托盘的账号标签同一口径）。其余种类即使定得出账号，副标题也写
    /// 别的（模型、网址、各自的登录说明）。
    pub fn shows_account(self) -> bool {
        matches!(
            self,
            Self::CopilotProxy
                | Self::CodexAccount
                | Self::CodexOAuth
                | Self::GrokAccount
                | Self::XaiOAuth
                | Self::ClaudeAccount
                | Self::AgyOfficial
        )
    }
}

/// 卡上的账号是怎么定的。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum AccountBinding {
    /// 卡上绑的号；这个号不在了也不换成别的号（#7267）
    Explicit,
    /// 没绑，跟授权中心这个服务的默认账号
    FollowsDefault,
    /// 没绑，跟客户端当前登录的号（Copilot CLI、agy）
    FollowsClientLogin,
}

/// 定不出账号的原因。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(
    tag = "reason",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum AccountUnresolved {
    /// 这种卡要绑账号才能用，卡上还没绑
    NotBound,
    /// 跟默认账号，但授权中心里这个服务一个账号都没有
    NoDefaultAccount,
    /// 跟客户端当前登录，客户端没登录
    ClientNotSignedIn,
    /// 跟客户端当前登录，登着的号不在授权中心
    ClientAccountNotInAuthCenter { login: String },
    /// 跟客户端当前登录，还没读到客户端登着哪个号
    ClientLoginUnknown,
}

/// 一张卡用的授权中心账号。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CardAccount {
    pub service: QuotaAccountService,
    /// 定下来的账号（去掉首尾空白）；定不出时为 `None`，原因见 `unresolved`
    pub account_id: Option<String>,
    pub binding: AccountBinding,
    pub unresolved: Option<AccountUnresolved>,
    /// 卡上存的绑定账号原样（界面的额度查询键用它，不去空白）；没绑为 `None`
    #[serde(skip)]
    bound_raw: Option<String>,
}

impl CardAccount {
    fn explicit(service: QuotaAccountService, bound: Bound) -> Self {
        Self {
            service,
            account_id: Some(bound.id),
            binding: AccountBinding::Explicit,
            unresolved: None,
            bound_raw: Some(bound.raw),
        }
    }

    /// 只认卡上绑的号的卡：没绑就是定不出。
    fn explicit_or_not_bound(service: QuotaAccountService, bound: Option<Bound>) -> Self {
        match bound {
            Some(bound) => Self::explicit(service, bound),
            None => Self {
                service,
                account_id: None,
                binding: AccountBinding::Explicit,
                unresolved: Some(AccountUnresolved::NotBound),
                bound_raw: None,
            },
        }
    }

    /// 绑了用绑定的号，没绑跟授权中心的默认账号。
    fn bound_or_default(
        service: QuotaAccountService,
        bound: Option<Bound>,
        default_account: &Option<String>,
    ) -> Self {
        match bound {
            Some(bound) => Self::explicit(service, bound),
            None => Self {
                service,
                account_id: default_account.clone(),
                binding: AccountBinding::FollowsDefault,
                unresolved: default_account
                    .is_none()
                    .then_some(AccountUnresolved::NoDefaultAccount),
                bound_raw: None,
            },
        }
    }

    fn follows_client_login(
        service: QuotaAccountService,
        account_id: Option<String>,
        unresolved: AccountUnresolved,
    ) -> Self {
        Self {
            service,
            unresolved: account_id.is_none().then_some(unresolved),
            account_id,
            binding: AccountBinding::FollowsClientLogin,
            bound_raw: None,
        }
    }

    /// 卡上存的绑定账号原样；没绑为 `None`。
    pub fn bound_raw(&self) -> Option<&str> {
        self.bound_raw.as_deref()
    }

    pub fn is_explicit(&self) -> bool {
        self.binding == AccountBinding::Explicit
    }
}

/// 用量配置弹窗给这张卡哪些模板。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum UsageTemplates {
    /// 只有 GitHub Copilot 额度
    Copilot,
    /// 只有官方订阅额度
    OfficialSubscription,
    /// 第三方余额、套餐、自定义脚本
    Script,
}

/// 这张卡的用量配置：入口出不出现、没存过开关时默认查不查、弹窗给哪些模板。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CardUsage {
    /// 卡片上有没有「配置用量查询」入口。恒查的卡（Copilot 反代、Codex OAuth、xAI OAuth）
    /// 和没有可配额度的官方卡没有
    pub configurable: bool,
    /// 卡上没存过用量开关时默认查不查：绑了账号的官方卡、Antigravity 官方卡默认查
    pub default_enabled: bool,
    pub templates: UsageTemplates,
}

/// 凭什么认出这张卡的用量查询打的是 GitHub Copilot 的接口。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CopilotEvidence {
    /// `meta.providerType` 写着 `github_copilot`
    Declared,
    /// 用量模板是 `github_copilot`
    UsageTemplate,
    /// 旧数据：没写类型，只有 `env.ANTHROPIC_BASE_URL` 指向 Copilot
    LegacyUrl,
}

impl CopilotEvidence {
    /// 是不是 Copilot 反代卡（副标题写 GitHub 账号、没有用量配置入口、恒查 Copilot 额度）。
    /// 只按旧地址认出的卡不算：它照普通卡画，只有开着的用量脚本查的是 Copilot 额度。
    /// Copilot CLI 自己的卡不是反代卡。
    pub fn is_proxy_card(self, app: &AppType) -> bool {
        *app != AppType::Copilot && self != Self::LegacyUrl
    }
}

/// 这张卡和 GitHub Copilot 的关系，认 Copilot 卡的唯一一处。`None` 表示无关。
pub fn copilot_evidence(app: &AppType, provider: &Provider) -> Option<CopilotEvidence> {
    let proxied = *app != AppType::Copilot;
    if proxied && ProviderKind::declared(provider) == Some(ProviderKind::GitHubCopilot) {
        return Some(CopilotEvidence::Declared);
    }
    let template = provider
        .meta
        .as_ref()
        .and_then(|meta| meta.usage_script.as_ref())
        .and_then(|script| script.template_type.as_deref());
    if template == Some(TEMPLATE_GITHUB_COPILOT) {
        return Some(CopilotEvidence::UsageTemplate);
    }
    (proxied && ProviderKind::of(provider) == Some(ProviderKind::GitHubCopilot))
        .then_some(CopilotEvidence::LegacyUrl)
}

/// 一张供应商卡的身份。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CardIdentity {
    /// 官方卡：直连官方、用客户端自己的登录或授权中心的官方账号
    pub official: bool,
    pub kind: CardKind,
    /// 这张卡用的授权中心账号；不用授权中心账号的卡为 `None`
    pub account: Option<CardAccount>,
    /// 副标题上 `account` 读不到（且不是卡上绑的号）时改写的账号：用量模板还留着 Copilot
    /// 的旧卡才有（xAI OAuth 卡先写 GitHub 账号再退到 xAI 账号；没绑号的 Antigravity
    /// 官方卡读不到 agy 登录时退到 GitHub 账号）
    pub subtitle_fallback: Option<CardAccount>,
    pub usage: CardUsage,
    #[serde(skip)]
    copilot: Option<CopilotEvidence>,
    /// 这张卡按 Copilot 反代卡查额度时用的 GitHub 账号；不是反代卡为 `None`。副标题写的
    /// 可以是另一种账号（见 [`identify`]）
    #[serde(skip)]
    copilot_proxy_account: Option<CardAccount>,
    /// 不是反代卡、用量查询查的却是 Copilot 额度的卡（见 [`Self::copilot_usage_account`]）
    /// 用的 GitHub 账号
    #[serde(skip)]
    copilot_usage_account: Option<CardAccount>,
    /// 卡上的 category 标的是官方（预设或保存逻辑写的）。和 `official` 不同：那个还按
    /// 配置认（没有自定义地址 / API Key 也算）
    #[serde(skip)]
    declared_official: bool,
}

impl CardIdentity {
    /// 这张卡的用量查询查的是不是 GitHub Copilot 的额度（不跑脚本）。
    pub fn script_path_queries_copilot(&self) -> bool {
        self.copilot.is_some()
    }

    /// 用量查询查的是 Copilot 额度、又不是反代卡也不是 Copilot CLI 官方卡的卡（只按旧地址
    /// 认出来的卡；Copilot CLI 下用量模板还留着 Copilot 的自带模型卡）查的 GitHub 账号：
    /// 卡上绑的那个，没绑跟授权中心的默认账号。这种卡照普通卡画、有用量开关，开着才查。
    /// 别的卡为 `None`。
    pub fn copilot_usage_account(&self) -> Option<&CardAccount> {
        self.copilot_usage_account.as_ref()
    }

    /// 这张卡是 Copilot 反代卡（声明了类型，或用量模板是 Copilot）时查额度用的 GitHub
    /// 账号：这种卡恒查 Copilot 额度，不管副标题按哪种卡写。
    pub fn copilot_proxy_account(&self) -> Option<&CardAccount> {
        self.copilot_proxy_account.as_ref()
    }

    /// 卡上的 category 标的是官方。额度来源解析在授权中心里定不出账号、沿用脚本查询路径
    /// 时看它（标了官方的卡只有开着官方订阅模板才走脚本路径），不自己读卡上的 category。
    pub fn declared_official(&self) -> bool {
        self.declared_official
    }

    /// `kind` 这种卡的账号；别的种类为 `None`。
    pub fn account_of(&self, kind: CardKind) -> Option<&CardAccount> {
        (self.kind == kind)
            .then_some(self.account.as_ref())
            .flatten()
    }
}

/// 卡上绑定的授权中心账号。
struct Bound {
    /// 去掉首尾空白
    id: String,
    /// 卡上存的原样
    raw: String,
}

/// 卡上绑定的授权中心账号；空白的当没绑。
fn bound(provider: &Provider, auth_provider: &str) -> Option<Bound> {
    let raw = provider
        .meta
        .as_ref()?
        .managed_account_id_for(auth_provider)?;
    let id = raw.trim().to_string();
    (!id.is_empty()).then_some(Bound { id, raw })
}

/// 配置里这一项没填：不存在、`null`、空白字符串。
fn blank(settings: &serde_json::Value, pointer: &str) -> bool {
    match settings.pointer(pointer) {
        None | Some(serde_json::Value::Null) => true,
        Some(serde_json::Value::String(text)) => text.trim().is_empty(),
        Some(serde_json::Value::Bool(flag)) => !flag,
        Some(serde_json::Value::Number(number)) => number.as_f64() == Some(0.0),
        Some(_) => false,
    }
}

/// 官方卡：直连官方、用客户端自己的登录或授权中心的官方账号，没有自定义地址 / API Key。
/// 这是供应商卡片的口径（显示官方额度还是脚本额度、用量配置给哪些模板），和各应用切换时
/// 用的 `*_direct::is_official`、路由用的 [`is_official_account`] 不完全相同。
pub(crate) fn is_official_card(app: &AppType, provider: &Provider) -> bool {
    let settings = &provider.settings_config;
    if *app == AppType::Kimi {
        return crate::kimi_config::is_official_provider(settings);
    }
    if provider.has_official_category() {
        return true;
    }
    match app {
        AppType::Copilot => {
            // 有 `provider` 节点是自带模型卡；旧形状按 `COPILOT_PROVIDER_BASE_URL` 认
            !crate::copilot_config::is_byok_settings(settings)
                && settings
                    .pointer("/env/COPILOT_PROVIDER_BASE_URL")
                    .and_then(|value| value.as_str())
                    .is_none_or(|url| url.trim().is_empty())
        }
        AppType::Claude => blank(settings, "/env/ANTHROPIC_BASE_URL"),
        AppType::Codex => {
            // 没有 API Key、也没有 bearer token：用 Codex CLI 自带的登录
            let bearer_token = settings
                .get("config")
                .and_then(|config| config.as_str())
                .and_then(crate::codex_config::extract_codex_experimental_bearer_token);
            bearer_token.is_none() && blank(settings, "/auth/OPENAI_API_KEY")
        }
        AppType::Gemini | AppType::Agy => {
            blank(settings, "/env/GEMINI_API_KEY") && blank(settings, "/env/GOOGLE_GEMINI_BASE_URL")
        }
        _ => false,
    }
}

/// 官方账号卡（路由的口径，同前端 `isOfficialAccount`）：官方订阅不经过路由。Codex 早期
/// 绑定托管账号的官方卡没有 category，按身份认。
pub(crate) fn is_official_account(app: &AppType, provider: &Provider) -> bool {
    provider.has_official_category()
        || (*app == AppType::Codex && crate::proxy::providers::is_codex_official_provider(provider))
}

/// 累加式应用里要到应用页操作的卡（启动卡、官方登录卡）：它们不是一份模型配置，托盘不能
/// 把它「添加」进客户端的配置，点了只跳到应用页。
pub(crate) fn opens_app_page(app: &AppType, provider: &Provider) -> bool {
    match app {
        AppType::Copilot => {
            provider.has_official_category()
                || !crate::copilot_config::is_byok_settings(&provider.settings_config)
        }
        AppType::WorkBuddy => crate::workbuddy_config::is_official_provider(provider),
        AppType::Codebuddy => crate::codebuddy_config::is_official_provider(provider),
        // Qoder 官方账号卡：换号要经授权中心，点了跳到应用页
        AppType::Qoder => crate::services::provider::qoder::is_official(provider),
        _ => false,
    }
}

/// 这张卡的身份。
///
/// `kind` / `account` 说的是副标题写什么。几条规则都对得上的卡按下面的先后取一种：
/// 1. Copilot CLI 官方卡；
/// 2. Codex 下的官方卡（绑了号 / 跟 Codex CLI 登录）；
/// 3. 绑了 xAI 账号的 Grok 官方卡；
/// 4. 别的应用下的 Codex OAuth 卡；
/// 5. xAI OAuth 卡；
/// 6. WorkBuddy、CodeBuddy 的官方登录卡；
/// 7. 绑了账号的 Claude 官方卡；
/// 8. 能切号的平台上的 Antigravity 官方卡；
/// 9. Copilot 反代卡；
/// 10. Kimi 官方账号卡。
///
/// Copilot 反代卡（声明了类型，或用量模板是 Copilot）恒查 Copilot 额度，和副标题分开算：
/// 类型已经改成别的、用量模板还留着 Copilot 的旧卡，副标题写它实际用的那种账号（第 2–8
/// 条），额度仍是 GitHub 账号的（[`CardIdentity::copilot_proxy_account`]）。其中 xAI OAuth
/// 卡例外：副标题先写 GitHub 账号，读不到才写 xAI 账号。
pub fn identify(app: &AppType, provider: &Provider, runtime: &QuotaRuntime) -> CardIdentity {
    use QuotaAccountService as Service;

    let official = is_official_card(app, provider);
    let declared = ProviderKind::declared(provider);
    let copilot = copilot_evidence(app, provider);
    let copilot_proxy = copilot.is_some_and(|evidence| evidence.is_proxy_card(app));
    let cli_official = *app == AppType::Copilot && official;
    let grok_bound = (*app == AppType::GrokBuild && official)
        .then(|| bound(provider, "xai_oauth"))
        .flatten();
    let has_grok_binding = grok_bound.is_some();

    // 按 Copilot 反代卡查额度时用的 GitHub 账号
    let copilot_proxy_account = copilot_proxy.then(|| {
        CardAccount::bound_or_default(
            Service::Copilot,
            bound(provider, "github_copilot"),
            &runtime.copilot_default_account,
        )
    });

    // 不是反代卡、用量查询却查 Copilot 额度的卡用的 GitHub 账号。卡上存着绑定就只认它：
    // 空白的绑定也不换成默认账号（原来按它查、查不到，现在是定不出账号）
    let copilot_usage_account = (copilot.is_some() && !copilot_proxy && !cli_official).then(|| {
        let raw = provider
            .meta
            .as_ref()
            .and_then(|meta| meta.managed_account_id_for(TEMPLATE_GITHUB_COPILOT));
        match raw {
            Some(raw) if raw.trim().is_empty() => CardAccount {
                service: Service::Copilot,
                account_id: None,
                binding: AccountBinding::Explicit,
                unresolved: Some(AccountUnresolved::NotBound),
                bound_raw: Some(raw),
            },
            _ => CardAccount::bound_or_default(
                Service::Copilot,
                bound(provider, TEMPLATE_GITHUB_COPILOT),
                &runtime.copilot_default_account,
            ),
        }
    });

    let mut subtitle_fallback = None;
    let (kind, account) = if cli_official {
        // 绑了授权中心账号就用它，没绑跟 Copilot CLI 当前登录在授权中心里对应的号
        let account = match bound(provider, "github_copilot") {
            Some(bound) => CardAccount::explicit(Service::Copilot, bound),
            None => CardAccount::follows_client_login(
                Service::Copilot,
                runtime.copilot_cli_account.clone(),
                match &runtime.copilot_cli_login {
                    Some(login) => AccountUnresolved::ClientAccountNotInAuthCenter {
                        login: login.clone(),
                    },
                    None => AccountUnresolved::ClientNotSignedIn,
                },
            ),
        };
        (CardKind::CopilotCliOfficial, Some(account))
    } else if *app == AppType::Codex
        && crate::proxy::providers::is_codex_official_provider(provider)
    {
        // 没绑的是 Codex CLI 自己的登录，不回落到授权中心的默认账号（预设里同样带着
        // `providerType: codex_oauth`）
        match bound(provider, "codex_oauth") {
            Some(bound) => (
                CardKind::CodexAccount,
                Some(CardAccount::explicit(Service::Codex, bound)),
            ),
            None => (CardKind::CodexNativeLogin, None),
        }
    } else if let Some(bound) = grok_bound {
        (
            CardKind::GrokAccount,
            Some(CardAccount::explicit(Service::Xai, bound)),
        )
    } else if *app != AppType::Codex && declared == Some(ProviderKind::CodexOAuth) {
        (
            CardKind::CodexOAuth,
            Some(CardAccount::bound_or_default(
                Service::Codex,
                bound(provider, "codex_oauth"),
                &runtime.codex_default_account,
            )),
        )
    } else if declared == Some(ProviderKind::XaiOAuth) {
        let xai = CardAccount::bound_or_default(
            Service::Xai,
            bound(provider, "xai_oauth"),
            &runtime.xai_default_account,
        );
        match copilot_proxy_account.clone() {
            // 用量模板还留着 Copilot 的 xAI OAuth 旧卡：先写 GitHub 账号，读不到退到 xAI 账号
            Some(copilot) => {
                subtitle_fallback = Some(xai);
                (CardKind::CopilotProxy, Some(copilot))
            }
            None => (CardKind::XaiOAuth, Some(xai)),
        }
    } else if *app == AppType::WorkBuddy && provider.has_official_category() {
        (
            CardKind::WorkbuddyOfficial,
            Some(CardAccount::explicit_or_not_bound(
                Service::Workbuddy,
                bound(provider, "workbuddy_account"),
            )),
        )
    } else if *app == AppType::Codebuddy && provider.has_official_category() {
        (
            CardKind::CodebuddyOfficial,
            Some(CardAccount::explicit_or_not_bound(
                Service::Codebuddy,
                bound(provider, crate::codebuddy_config::OFFICIAL_AUTH_PROVIDER),
            )),
        )
    } else if let Some(bound) = (*app == AppType::Claude && official)
        .then(|| bound(provider, "claude_official"))
        .flatten()
    {
        (
            CardKind::ClaudeAccount,
            Some(CardAccount::explicit(Service::Claude, bound)),
        )
    } else if *app == AppType::Agy && official && runtime.agy_can_switch {
        // 没绑的跟 agy 当前登录；不能切号的平台上绑定不生效，照普通官方卡
        let account = match bound(provider, "agy_oauth") {
            Some(bound) => CardAccount::explicit(Service::Agy, bound),
            None => CardAccount::follows_client_login(
                Service::Agy,
                runtime.agy_current_account.clone(),
                AccountUnresolved::ClientLoginUnknown,
            ),
        };
        subtitle_fallback = copilot_proxy_account.clone();
        (CardKind::AgyOfficial, Some(account))
    } else if let Some(copilot) = copilot_proxy_account.clone() {
        (CardKind::CopilotProxy, Some(copilot))
    } else if *app == AppType::Kimi && official {
        // 每张 Kimi 官方卡就是授权中心里的一个账号：账号 id 就是供应商 id
        (
            CardKind::KimiOfficial,
            Some(CardAccount {
                service: Service::Kimi,
                account_id: Some(provider.id.clone()),
                binding: AccountBinding::Explicit,
                unresolved: None,
                bound_raw: Some(provider.id.clone()),
            }),
        )
    } else {
        (CardKind::Plain, None)
    };

    let official_subscription = official && app.spec().official_subscription;
    let usage = CardUsage {
        // 没有可配额度的官方卡、恒查的卡不给入口
        configurable: !((official && !official_subscription && !cli_official)
            || copilot_proxy
            || (*app != AppType::Codex && declared == Some(ProviderKind::CodexOAuth))
            || (declared == Some(ProviderKind::XaiOAuth) && !has_grok_binding)),
        default_enabled: match kind {
            CardKind::CopilotCliOfficial => account.as_ref().is_some_and(CardAccount::is_explicit),
            CardKind::CodexAccount | CardKind::GrokAccount | CardKind::ClaudeAccount => true,
            // Antigravity 官方卡不论绑没绑号都默认查官方额度（同 `quota::resolve`）
            _ => *app == AppType::Agy && official_subscription,
        },
        templates: if cli_official || copilot_proxy {
            UsageTemplates::Copilot
        } else if official_subscription {
            UsageTemplates::OfficialSubscription
        } else {
            UsageTemplates::Script
        },
    };

    CardIdentity {
        official,
        kind,
        account,
        subtitle_fallback,
        usage,
        copilot,
        copilot_proxy_account,
        copilot_usage_account,
        declared_official: provider.has_official_category(),
    }
}

#[cfg(test)]
mod tests;
