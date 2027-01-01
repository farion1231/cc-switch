//! 托盘菜单（v7）
//!
//! 结构：问题区（出问题才有）→ 反馈行（托盘里刚做完要重启才生效的操作）→ 打开 CC Switch →
//! 切换式和累加式应用的子菜单（`TRAY_APPS`；在「应用」页隐藏的不列，累加式应用
//! 使用 `TrayMode::Additive`）→ 轻量模式 → 打开官方网站 / 退出 CC Switch。
//! 托盘里不切模式、不启停路由服务。
//!
//! 分三层：`collect_*` 从数据库和设备状态读出快照，`build_menu_model` 把快照变成纯数据的菜单
//! 模型（单测覆盖这一层），`attach_*` 把模型挂到 Tauri 原生菜单上。

use crate::sync_utils::MutexExt;
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{LazyLock, Mutex, OnceLock};

use serde::Serialize;
use tauri::image::Image;
use tauri::menu::{
    CheckMenuItem, Menu, MenuBuilder, MenuItem, MenuItemKind, Submenu, SubmenuBuilder,
};
use tauri::tray::{MouseButton, MouseButtonState, TrayIcon, TrayIconEvent};
use tauri::{Emitter, Manager};

use crate::app_config::AppType;
use crate::error::AppError;
use crate::provider::{PaceWindow, Provider, RemainingKind};
use crate::provider_kind::ProviderKind;
use crate::services::usage_cache::UsageCache;
use crate::store::AppState;
use crate::tray_panel::{show_at_cursor, PanelTarget, OPEN_PANEL_ID};

const TEMPLATE_TYPE_OFFICIAL_SUBSCRIPTION: &str = "official_subscription";
const TEMPLATE_TYPE_GITHUB_COPILOT: &str = "github_copilot";
/// Copilot 用量结果的单位（`commands::provider` 的 `COPILOT_UNIT_PREMIUM`）：Credits（接口里仍叫 premium_interactions）。
const COPILOT_UNIT_PREMIUM: &str = "requests";

pub const TRAY_ID: &str = "cc-switch";

/// 进托盘的应用，顺序默认和侧栏一致（`APP_IDS`）；实际显示哪些、什么顺序看
/// [`shown_tray_apps`]。累加式应用没有「当前供应商」，子菜单见 [`TrayMode::Additive`]；
/// Antigravity 沿用供应商卡片切换。
pub static TRAY_APPS: std::sync::LazyLock<Vec<AppType>> =
    // 不看启用：这是候选清单，实际列哪些由 `shown_tray_apps` 按启用和显示过滤
    std::sync::LazyLock::new(|| AppType::ALL.into_iter().collect());

/// 托盘实际显示的应用：应用页里启用着、也没从侧栏隐藏的，按应用页排的顺序（`appOrder`）。
fn shown_tray_apps(settings: &crate::settings::AppSettings) -> Vec<AppType> {
    let visible_apps = settings.visible_apps.clone().unwrap_or_default();
    AppType::ordered(settings.app_order.as_deref())
        .into_iter()
        .filter(|app| {
            TRAY_APPS.contains(app) && settings.manages(app) && visible_apps.is_visible(app)
        })
        .collect()
}

/// 问题区最多几行，再多写「还有 N 个问题」。
const MAX_PROBLEM_ROWS: usize = 2;
/// 原生菜单不会自己截断，名字太长会把整个菜单撑宽。
const MAX_NAME_CHARS: usize = 32;
/// 问题区里切换失败的原因最多几个字。
const MAX_REASON_CHARS: usize = 60;
/// 额度剩余不到这个百分比算「快用完」（和前端 `quotaRules.WARN_BELOW_PERCENT` 一致）。
pub(crate) const WARN_BELOW_PERCENT: f64 = 20.0;

/// 每个应用行的子菜单句柄，额度更新时就地改标题而不是整菜单重建（整建会关掉 macOS 上
/// 正开着的菜单）。`create_tray_menu` 每次重建都整表覆盖写入。
static TRAY_SECTION_SUBMENUS: LazyLock<Mutex<HashMap<AppType, Submenu<tauri::Wry>>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

// ─── 文案 ────────────────────────────────────────────────────────────────────

/// 托盘菜单文本（九语：zh/zh-TW/en/de/ja/ko/ru/tr/pt-BR）。托盘文案不走前端的 i18n JSON；和界面同义的词照抄前端的译法。
///
/// 模板占位：`{app}` `{name}` `{port}` `{mode}` `{reason}` `{count}` `{value}` `{when}`；
/// 档名用 `{label}`，中文模板用 `{labelSp}`（档名以字母数字结尾时自动补一个空格）。
#[derive(Clone, Copy)]
pub struct TrayTexts {
    pub show_main: &'static str,
    pub open_website: &'static str,
    pub lightweight_mode: &'static str,
    pub quit: &'static str,
    /// 有应用在用路由服务时的「退出」：写明后果（客户端指回直连、路由服务停止，下次打开自动接回）。
    pub quit_stops_routing: &'static str,
    /// 自动更新已下好新版本时的菜单项：`{version}`
    pub install_update: &'static str,
    pub projects_label: &'static str,
    pub no_project_label: &'static str,
    pub header_direct: &'static str,
    pub header_route: &'static str,
    pub header_failover: &'static str,
    pub header_stack: &'static str,
    /// 聚合子菜单标题，写出默认那家：`{name}`
    pub header_stack_default: &'static str,
    /// 累加式应用的子菜单标题
    pub header_additive: &'static str,
    /// 累加式应用读不到客户端配置（这时不知道哪些已添加，不让点）
    pub additive_unavailable: &'static str,
    /// 累加式应用已添加几家：`{count}`
    pub added_count: &'static str,
    /// 面板里累加式应用已添加那一行的标记（切换式应用写「使用中」）
    pub added_label: &'static str,
    pub failover_note: &'static str,
    pub mode_route: &'static str,
    pub mode_stack: &'static str,
    pub needs_routing_suffix: &'static str,
    pub official_blocked_suffix: &'static str,
    /// 不是官方订阅、但只能直连的卡（Antigravity 没填 Key、用了自定义 CA 证书）
    pub direct_only_suffix: &'static str,
    pub open_app_page: &'static str,
    pub add_provider: &'static str,
    pub more_apps: &'static str,
    pub almost_out: &'static str,
    pub needs_attention: &'static str,
    pub problem_service_down: &'static str,
    pub problem_attach_failed: &'static str,
    pub problem_switch_failed: &'static str,
    pub problem_desktop_not_synced: &'static str,
    pub problem_more: &'static str,
    /// 出问题时托盘图标的悬停提示：`{problem}` 是问题区第一条
    pub tooltip_problem: &'static str,
    /// 反馈行（灰字）：直连切换 / Claude Desktop 切换，`{app}` `{name}`
    pub feedback_switched: &'static str,
    /// 反馈行：聚合换默认
    pub feedback_stack_default: &'static str,
    /// 反馈行：应用项目
    pub feedback_profile: &'static str,
    /// 反馈行：累加式应用添加了一家
    pub feedback_added: &'static str,
    pub tier_five_hour: &'static str,
    pub tier_weekly: &'static str,
    pub tier_fable: &'static str,
    pub tier_monthly: &'static str,
    pub tier_kimi_monthly_total: &'static str,
    pub tier_kimi_monthly_code: &'static str,
    pub tier_thirty_day: &'static str,
    pub tier_credits: &'static str,
    pub tier_gemini_pro: &'static str,
    pub tier_gemini_flash: &'static str,
    pub tier_gemini_flash_lite: &'static str,
    pub tier_premium: &'static str,
    /// Antigravity 各档（模型名不翻译，窗口照主界面 `subscription.agy*`）；Claude/GPT 共用的那组
    /// 照主界面短档名 `subscription.short.agyThirdParty*` 只写 Claude，长了面板一行放不下重置时间
    pub tier_agy_gemini_five_hour: &'static str,
    pub tier_agy_gemini_weekly: &'static str,
    pub tier_agy_third_party_five_hour: &'static str,
    pub tier_agy_third_party_weekly: &'static str,
    pub tier_agy_argon_weekly: &'static str,
    pub tier_left: &'static str,
    pub tier_used: &'static str,
    pub tier_used_up: &'static str,
    pub balance: &'static str,
    pub remaining_limit: &'static str,
    pub key_used: &'static str,
    pub plan_expired: &'static str,
    pub used_amount: &'static str,
    pub quota_failed: &'static str,
    pub quota_failed_login_expired: &'static str,
    pub quota_failed_token_refresh_pending: &'static str,
    /// Gemini CLI 对个人账号停服（重新登录也没用），见 `GEMINI_CLI_DISCONTINUED`
    pub quota_failed_gemini_cli_discontinued: &'static str,
    pub reset_on_date: &'static str,
    pub reset_at_time: &'static str,
    /// chrono 格式串：重置日期
    pub date_format: &'static str,
    /// 按档的额度写已用百分比（设置里「额度显示」选了已用）；不是文案，跟着文案一起传下去
    pub quota_used: bool,
    /// 是否展示额度时间进度提示（设置里「显示额度消耗节奏」，默认开）
    pub show_quota_pace: bool,
}

/// 将系统区域标识映射为托盘支持的语言码。
///
/// 镜像前端 `i18n/getInitialLanguage` 的判定顺序，确保首次安装
/// （`settings.language` 尚未写入）时托盘语言与界面语言一致：
/// 繁中系统（zh-TW/HK/MO/Hant）→ `zh-TW`，其余 zh → `zh`，
/// 日文 → `ja`，韩文 → `ko`，土耳其文 → `tr`，俄文 → `ru`，德文 → `de`，葡萄牙文 → `pt-BR`，英文 → `en`，其他语言回退到 `en`，
/// 区域为空时回退到 `zh`（与前端默认一致）。
fn map_locale_to_tray_language(locale: &str) -> &'static str {
    let locale = locale.to_lowercase();
    if locale == "zh" {
        "zh"
    } else if locale == "zh-tw"
        || locale.starts_with("zh-tw-")
        || locale == "zh-hk"
        || locale.starts_with("zh-hk-")
        || locale == "zh-mo"
        || locale.starts_with("zh-mo-")
        || locale == "zh-hant"
        || locale.starts_with("zh-hant-")
    {
        "zh-TW"
    } else if locale == "zh" || locale.starts_with("zh-") {
        "zh"
    } else if locale == "ja" || locale.starts_with("ja-") {
        "ja"
    } else if locale == "ko" || locale.starts_with("ko-") {
        "ko"
    } else if locale == "tr" || locale.starts_with("tr-") {
        "tr"
    } else if locale == "ru" || locale.starts_with("ru-") {
        "ru"
    } else if locale == "de" || locale.starts_with("de-") {
        "de"
    } else if locale == "pt" || locale.starts_with("pt-") {
        "pt-BR"
    } else if locale.is_empty() {
        "zh"
    } else {
        "en"
    }
}

/// 读取系统区域并映射为托盘语言码；取不到区域时回退到 `zh`。
pub(crate) fn detect_system_tray_language() -> &'static str {
    sys_locale::get_locale()
        .as_deref()
        .map(map_locale_to_tray_language)
        .unwrap_or("zh")
}

impl TrayTexts {
    pub fn from_language(language: &str) -> Self {
        match language {
            "en" => Self {
                show_main: "Open CC Switch",
                open_website: "Open official website",
                lightweight_mode: "Lightweight mode",
                quit: "Quit CC Switch",
                quit_stops_routing: "Quit CC Switch (stops the routing service)",
                install_update: "Restart to update to v{version}",
                projects_label: "Projects",
                no_project_label: "No project",
                header_direct: "Direct",
                header_route: "Routing",
                header_failover: "Routing · Failover on",
                header_stack: "Aggregation · Default provider",
                header_stack_default: "Aggregation · Default: {name}",
                failover_note: "Picked from the queue automatically; change it on the app page",
                mode_route: "Routing",
                mode_stack: "Aggregation",
                needs_routing_suffix: " (needs routing)…",
                official_blocked_suffix: " (official plans don't go through routing)",
                direct_only_suffix: " (direct connection only)",
                open_app_page: "Open {app} page",
                add_provider: "Add provider…",
                more_apps: "More apps…",
                almost_out: "almost out",
                needs_attention: "needs attention",
                problem_service_down: "The routing service isn't running (port {port})",
                problem_attach_failed:
                    "{app}: {mode} couldn't reconnect at startup; back to direct",
                problem_switch_failed: "{app} didn't switch: {reason}",
                problem_desktop_not_synced: "{app} switched, but its desktop app didn't: {reason}",
                problem_more: "{count} more issues — open CC Switch to see them",
                tooltip_problem: "CC Switch · Needs attention: {problem}",
                feedback_switched: "{app} switched to {name}. Restart {app} to apply",
                feedback_stack_default:
                    "{app}'s default provider is now {name}. Restart {app} to apply",
                feedback_profile: "Applied project \u{201c}{name}\u{201d} to {app}",
                feedback_added: "Added {name} to {app}",
                header_additive: "Click one to add it to the config",
                additive_unavailable: "Can't read the config file",
                added_count: "{count} added",
                added_label: "Added",
                tier_five_hour: "5-hour",
                tier_weekly: "Weekly",
                tier_fable: "Fable",
                tier_monthly: "Monthly",
                tier_kimi_monthly_total: "Monthly total",
                tier_kimi_monthly_code: "Monthly coding",
                tier_thirty_day: "30-day",
                tier_credits: "Credits",
                tier_gemini_pro: "Pro",
                tier_gemini_flash: "Flash",
                tier_gemini_flash_lite: "Flash Lite",
                tier_premium: "Credits",
                tier_agy_gemini_five_hour: "Gemini 5-hour",
                tier_agy_gemini_weekly: "Gemini weekly",
                tier_agy_third_party_five_hour: "Claude 5-hour",
                tier_agy_third_party_weekly: "Claude weekly",
                tier_agy_argon_weekly: "Argon weekly",
                tier_left: "{label} {value}% left",
                tier_used: "{label} {value}% used",
                tier_used_up: "{label} used up",
                balance: "Balance {value}",
                remaining_limit: "Key left {value}",
                key_used: "Used {value}",
                plan_expired: "Plan expired",
                used_amount: "Used {value}",
                quota_failed: "Quota unavailable",
                quota_failed_login_expired: "Quota unavailable: sign-in expired",
                quota_failed_token_refresh_pending: "Quota unavailable: token refresh pending",
                quota_failed_gemini_cli_discontinued: "Quota unavailable: Gemini CLI no longer serves personal accounts",
                reset_on_date: "{label} quota resets {when}",
                reset_at_time: "{label} quota resets at {when}",
                date_format: "%b %-d",
                quota_used: false,
                show_quota_pace: true,
            },
            "ko" => Self {
                show_main: "CC Switch 열기",
                open_website: "공식 웹사이트 열기",
                lightweight_mode: "경량 모드",
                quit: "CC Switch 종료",
                quit_stops_routing: "CC Switch 종료 (라우팅 서비스 중지)",
                install_update: "재시작하여 v{version}(으)로 업데이트",
                projects_label: "프로젝트",
                no_project_label: "프로젝트 없음",
                header_direct: "직접 연결",
                header_route: "라우팅",
                header_failover: "라우팅 · 장애 조치 켜짐",
                header_stack: "통합 · 기본 공급자",
                header_stack_default: "통합 · 기본값: {name}",
                failover_note: "대기열에서 자동으로 선택됩니다. 앱 페이지에서 변경하세요",
                mode_route: "라우팅",
                mode_stack: "통합",
                needs_routing_suffix: " (라우팅 필요)…",
                official_blocked_suffix: " (공식 요금제는 라우팅을 사용하지 않음)",
                direct_only_suffix: " (직접 연결만 가능)",
                open_app_page: "{app} 페이지 열기",
                add_provider: "공급자 추가…",
                more_apps: "더 많은 앱…",
                almost_out: "거의 소진됨",
                needs_attention: "확인 필요",
                problem_service_down: "라우팅 서비스가 실행 중이 아닙니다 (포트 {port})",
                problem_attach_failed: "{app}: 이전 {mode} 연결에 실패하여 직접 연결로 돌아갔습니다",
                problem_switch_failed: "{app} 전환 실패: {reason}",
                problem_desktop_not_synced: "{app}은(는) 전환되었지만 데스크톱 앱은 전환되지 않음: {reason}",
                problem_more: "문제 {count}개 더 있음 — CC Switch에서 확인하세요",
                tooltip_problem: "CC Switch · 확인 필요: {problem}",
                feedback_switched: "{app}의 공급자가 {name}(으)로 전환되었습니다. 적용하려면 {app}을(를) 다시 시작하세요",
                feedback_stack_default: "{app}의 기본 공급자가 {name}(으)로 변경되었습니다. 적용하려면 {app}을(를) 다시 시작하세요",
                feedback_profile: "{app}에 {name} 프로젝트를 적용했습니다",
                feedback_added: "{name}을(를) {app}에 추가했습니다",
                header_additive: "클릭하여 설정에 추가하세요",
                additive_unavailable: "설정 파일을 읽을 수 없습니다",
                added_count: "{count}개 추가됨",
                added_label: "추가됨",
                tier_five_hour: "5시간",
                tier_weekly: "주간",
                tier_fable: "Fable",
                tier_monthly: "월간",
                tier_kimi_monthly_total: "월간 총한도",
                tier_kimi_monthly_code: "월간 코딩 한도",
                tier_thirty_day: "30일",
                tier_credits: "크레딧",
                tier_gemini_pro: "Pro",
                tier_gemini_flash: "Flash",
                tier_gemini_flash_lite: "Flash Lite",
                tier_premium: "프리미엄 요청",
                tier_agy_gemini_five_hour: "Gemini 5시간",
                tier_agy_gemini_weekly: "Gemini 주간",
                tier_agy_third_party_five_hour: "Claude 5시간",
                tier_agy_third_party_weekly: "Claude 주간",
                tier_agy_argon_weekly: "Argon 주간",
                tier_left: "{label} {value}% 남음",
                tier_used: "{label} {value}% 사용",
                tier_used_up: "{label} 소진됨",
                balance: "잔액 {value}",
                remaining_limit: "남은 한도 {value}",
                key_used: "사용됨 {value}",
                plan_expired: "요금제 만료됨",
                used_amount: "{value} 사용",
                quota_failed: "할당량 조회 실패",
                quota_failed_login_expired: "할당량 조회 실패: 로그인 만료",
                quota_failed_token_refresh_pending: "할당량 조회 실패: 토큰 갱신 대기 중",
                quota_failed_gemini_cli_discontinued: "할당량 조회 실패: Gemini CLI는 더 이상 개인 계정을 지원하지 않음",
                reset_on_date: "{when}에 {label} 할당량 초기화",
                reset_at_time: "{when}에 {label} 할당량 초기화",
                date_format: "%-m월 %-d일",
                quota_used: false,
                show_quota_pace: true,
            },
            "de" => Self {
                show_main: "CC Switch öffnen",
                open_website: "Offizielle Website öffnen",
                lightweight_mode: "Lightweight-Modus",
                quit: "CC Switch beenden",
                quit_stops_routing: "CC Switch beenden (Routing-Dienst wird gestoppt)",
                install_update: "Neu starten und auf v{version} aktualisieren",
                projects_label: "Projekte",
                no_project_label: "Kein Projekt",
                header_direct: "Direkt",
                header_route: "Routing",
                header_failover: "Routing · Failover aktiv",
                header_stack: "Aggregation · Standardanbieter",
                header_stack_default: "Aggregation · Standard: {name}",
                failover_note: "Wird automatisch aus der Warteschlange gewählt; änderbar auf der App-Seite",
                mode_route: "Routing",
                mode_stack: "Aggregation",
                needs_routing_suffix: " (benötigt Routing)…",
                official_blocked_suffix: " (offizielle Tarife laufen nicht über Routing)",
                direct_only_suffix: " (nur Direktverbindung)",
                open_app_page: "Seite von {app} öffnen",
                add_provider: "Anbieter hinzufügen…",
                more_apps: "Weitere Apps…",
                almost_out: "fast aufgebraucht",
                needs_attention: "erfordert Aufmerksamkeit",
                problem_service_down: "Der Routing-Dienst läuft nicht (Port {port})",
                problem_attach_failed:
                    "{app}: {mode} konnte beim Start nicht wieder verbunden werden; zurück auf Direkt",
                problem_switch_failed: "{app} wurde nicht umgeschaltet: {reason}",
                problem_desktop_not_synced: "{app} umgeschaltet, die Desktop-App aber nicht: {reason}",
                problem_more: "{count} weitere Probleme – zum Ansehen CC Switch öffnen",
                tooltip_problem: "CC Switch · Erfordert Aufmerksamkeit: {problem}",
                feedback_switched: "{app} auf {name} umgeschaltet. {app} neu starten, um es zu übernehmen",
                feedback_stack_default:
                    "Standardanbieter von {app} ist jetzt {name}. {app} neu starten, um es zu übernehmen",
                feedback_profile: "Projekt \u{201e}{name}\u{201c} auf {app} angewendet",
                feedback_added: "{name} zu {app} hinzugefügt",
                header_additive: "Zum Hinzufügen zur Konfiguration anklicken",
                additive_unavailable: "Konfigurationsdatei kann nicht gelesen werden",
                added_count: "{count} hinzugefügt",
                added_label: "Hinzugefügt",
                tier_five_hour: "5 Stunden",
                tier_weekly: "Woche",
                tier_fable: "Fable",
                tier_monthly: "Monat",
                tier_kimi_monthly_total: "Monat gesamt",
                tier_kimi_monthly_code: "Monat Coding",
                tier_thirty_day: "30 Tage",
                tier_credits: "Credits",
                tier_gemini_pro: "Pro",
                tier_gemini_flash: "Flash",
                tier_gemini_flash_lite: "Flash Lite",
                tier_premium: "Credits",
                tier_agy_gemini_five_hour: "Gemini 5 Stunden",
                tier_agy_gemini_weekly: "Gemini wöchentlich",
                tier_agy_third_party_five_hour: "Claude 5 Stunden",
                tier_agy_third_party_weekly: "Claude wöchentlich",
                tier_agy_argon_weekly: "Argon wöchentlich",
                tier_left: "{label}: {value} % übrig",
                tier_used: "{label}: {value} % verbraucht",
                tier_used_up: "{label}: aufgebraucht",
                balance: "Guthaben {value}",
                remaining_limit: "Restlimit {value}",
                key_used: "Verbraucht {value}",
                plan_expired: "Tarif abgelaufen",
                used_amount: "{value} verbraucht",
                quota_failed: "Kontingent unbekannt",
                quota_failed_login_expired: "Kontingent unbekannt: Anmeldung abgelaufen",
                quota_failed_token_refresh_pending: "Kontingent unbekannt: Token-Aktualisierung ausstehend",
                quota_failed_gemini_cli_discontinued: "Kontingent unbekannt: Gemini CLI unterstützt keine privaten Konten mehr",
                reset_on_date: "Kontingent {label} wird am {when} zurückgesetzt",
                reset_at_time: "Kontingent {label} wird um {when} zurückgesetzt",
                date_format: "%-d.%-m.",
                quota_used: false,
                show_quota_pace: true,
            },
            "ru" => Self {
                show_main: "Открыть CC Switch",
                open_website: "Открыть официальный сайт",
                lightweight_mode: "Облегчённый режим",
                quit: "Выйти из CC Switch",
                quit_stops_routing: "Выйти из CC Switch (служба маршрутизации остановится)",
                install_update: "Перезапустить и обновить до v{version}",
                projects_label: "Проекты",
                no_project_label: "Без проекта",
                header_direct: "Напрямую",
                header_route: "Маршрутизация",
                header_failover: "Маршрутизация · резервное переключение включено",
                header_stack: "Агрегация · провайдер по умолчанию",
                header_stack_default: "Агрегация · по умолчанию: {name}",
                failover_note: "Выбирается из очереди автоматически; изменить можно на странице приложения",
                mode_route: "Маршрутизация",
                mode_stack: "Агрегация",
                needs_routing_suffix: " (нужна маршрутизация)…",
                official_blocked_suffix: " (официальные планы не идут через маршрутизацию)",
                direct_only_suffix: " (только прямое подключение)",
                open_app_page: "Открыть страницу {app}",
                add_provider: "Добавить провайдера…",
                more_apps: "Другие приложения…",
                almost_out: "почти исчерпано",
                needs_attention: "требует внимания",
                problem_service_down: "Служба маршрутизации не запущена (порт {port})",
                problem_attach_failed: "{app}: не удалось переподключить {mode} при запуске; включено прямое подключение",
                problem_switch_failed: "{app} не переключился: {reason}",
                problem_desktop_not_synced: "{app} переключён, а настольное приложение — нет: {reason}",
                problem_more: "Ещё проблем: {count} — откройте CC Switch, чтобы посмотреть",
                tooltip_problem: "CC Switch · Требует внимания: {problem}",
                feedback_switched: "{app} переключён на {name}. Перезапустите {app}, чтобы применить",
                feedback_stack_default: "Провайдер по умолчанию для {app} теперь {name}. Перезапустите {app}, чтобы применить",
                feedback_profile: "Проект \u{00ab}{name}\u{00bb} применён к {app}",
                feedback_added: "{name} добавлен в {app}",
                header_additive: "Нажмите, чтобы добавить в конфигурацию",
                additive_unavailable: "Не удалось прочитать файл конфигурации",
                added_count: "Добавлено: {count}",
                added_label: "Добавлено",
                tier_five_hour: "5 часов",
                tier_weekly: "Неделя",
                tier_fable: "Fable",
                tier_monthly: "Месяц",
                tier_kimi_monthly_total: "Всего за месяц",
                tier_kimi_monthly_code: "Кодинг за месяц",
                tier_thirty_day: "30 дней",
                tier_credits: "Кредиты",
                tier_gemini_pro: "Pro",
                tier_gemini_flash: "Flash",
                tier_gemini_flash_lite: "Flash Lite",
                tier_premium: "Credits",
                tier_agy_gemini_five_hour: "Gemini, 5 часов",
                tier_agy_gemini_weekly: "Gemini, неделя",
                tier_agy_third_party_five_hour: "Claude, 5 часов",
                tier_agy_third_party_weekly: "Claude, неделя",
                tier_agy_argon_weekly: "Argon, неделя",
                tier_left: "{label}: осталось {value}%",
                tier_used: "{label}: использовано {value}%",
                tier_used_up: "{label}: исчерпано",
                balance: "Баланс {value}",
                remaining_limit: "Осталось {value}",
                key_used: "Потрачено {value}",
                plan_expired: "Срок плана истёк",
                used_amount: "Использовано {value}",
                quota_failed: "Квота недоступна",
                quota_failed_login_expired: "Квота недоступна: срок входа истёк",
                quota_failed_token_refresh_pending: "Квота недоступна: ожидается обновление токена",
                quota_failed_gemini_cli_discontinued: "Квота недоступна: Gemini CLI больше не обслуживает личные аккаунты",
                reset_on_date: "Квота {label} сбросится {when}",
                reset_at_time: "Квота {label} сбросится в {when}",
                date_format: "%d.%m",
                quota_used: false,
                show_quota_pace: true,
            },
            "tr" => Self {
                show_main: "CC Switch'i aç",
                open_website: "Resmî web sitesini aç",
                lightweight_mode: "Hafif mod",
                quit: "CC Switch'ten çık",
                quit_stops_routing: "CC Switch'ten çık (yönlendirme hizmeti durur)",
                install_update: "Yeniden başlat ve v{version} sürümüne güncelle",
                projects_label: "Projeler",
                no_project_label: "Proje yok",
                header_direct: "Doğrudan",
                header_route: "Yönlendirme",
                header_failover: "Yönlendirme · Yedek sağlayıcıya geçiş açık",
                header_stack: "Birleştirme · Varsayılan sağlayıcı",
                header_stack_default: "Birleştirme · Varsayılan: {name}",
                failover_note: "Kuyruktan otomatik seçilir; uygulama sayfasından değiştirebilirsiniz",
                mode_route: "Yönlendirme",
                mode_stack: "Birleştirme",
                needs_routing_suffix: " (yönlendirme gerekir)…",
                official_blocked_suffix: " (resmî abonelikler yönlendirmeyi kullanmaz)",
                direct_only_suffix: " (yalnızca doğrudan bağlantı)",
                open_app_page: "{app} sayfasını aç",
                add_provider: "Sağlayıcı ekle…",
                more_apps: "Diğer uygulamalar…",
                almost_out: "bitmek üzere",
                needs_attention: "ilgilenilmesi gerekiyor",
                problem_service_down: "Yönlendirme hizmeti çalışmıyor (port {port})",
                problem_attach_failed: "{app}: {mode} başlangıçta yeniden bağlanamadı; doğrudan bağlantıya dönüldü",
                problem_switch_failed: "{app} geçiş yapamadı: {reason}",
                problem_desktop_not_synced: "{app} geçiş yaptı, masaüstü uygulaması yapamadı: {reason}",
                problem_more: "{count} sorun daha var — görmek için CC Switch'i açın",
                tooltip_problem: "CC Switch · İlgilenilmesi gerekiyor: {problem}",
                feedback_switched: "{app}, {name} sağlayıcısına geçti. Uygulamak için {app} uygulamasını yeniden başlatın",
                feedback_stack_default: "{app} için varsayılan sağlayıcı artık {name}. Uygulamak için {app} uygulamasını yeniden başlatın",
                feedback_profile: "{name} projesi {app} uygulamasına uygulandı",
                feedback_added: "{name}, {app} uygulamasına eklendi",
                header_additive: "Yapılandırmaya eklemek için tıklayın",
                additive_unavailable: "Yapılandırma dosyası okunamıyor",
                added_count: "{count} eklendi",
                added_label: "Eklendi",
                tier_five_hour: "5 saatlik",
                tier_weekly: "Haftalık",
                tier_fable: "Fable",
                tier_monthly: "Aylık",
                tier_kimi_monthly_total: "Aylık toplam",
                tier_kimi_monthly_code: "Aylık kodlama",
                tier_thirty_day: "30 günlük",
                tier_credits: "Krediler",
                tier_gemini_pro: "Pro",
                tier_gemini_flash: "Flash",
                tier_gemini_flash_lite: "Flash Lite",
                tier_premium: "Credits",
                tier_agy_gemini_five_hour: "Gemini 5 saatlik",
                tier_agy_gemini_weekly: "Gemini haftalık",
                tier_agy_third_party_five_hour: "Claude 5 saatlik",
                tier_agy_third_party_weekly: "Claude haftalık",
                tier_agy_argon_weekly: "Argon haftalık",
                tier_left: "{label} %{value} kaldı",
                tier_used: "{label} %{value} kullanıldı",
                tier_used_up: "{label} tükendi",
                balance: "Bakiye {value}",
                remaining_limit: "Kalan limit {value}",
                key_used: "Kullanılan {value}",
                plan_expired: "Planın süresi doldu",
                used_amount: "Kullanılan: {value}",
                quota_failed: "Kota bilgisi alınamıyor",
                quota_failed_login_expired: "Kota bilgisi alınamıyor: oturumun süresi doldu",
                quota_failed_token_refresh_pending: "Kota bilgisi alınamıyor: token yenilenmesi bekleniyor",
                quota_failed_gemini_cli_discontinued: "Kota bilgisi alınamıyor: Gemini CLI artık kişisel hesapları desteklemiyor",
                reset_on_date: "{label} kotası {when} tarihinde sıfırlanır",
                reset_at_time: "{label} kotası {when} saatinde sıfırlanır",
                date_format: "%d.%m",
                quota_used: false,
                show_quota_pace: true,
            },
            "ja" => Self {
                show_main: "CC Switch を開く",
                open_website: "公式サイトを開く",
                lightweight_mode: "軽量モード",
                quit: "CC Switch を終了",
                quit_stops_routing: "CC Switch を終了（ルーティングサービスが停止します）",
                install_update: "再起動して v{version} に更新",
                projects_label: "プロジェクト",
                no_project_label: "プロジェクトを使用しない",
                header_direct: "直接接続",
                header_route: "ルーティング",
                header_failover: "ルーティング · フェイルオーバー有効",
                header_stack: "集約 · デフォルトのプロバイダー",
                header_stack_default: "集約 · デフォルト：{name}",
                failover_note: "キューの順に自動で選ばれます（変更はアプリのページで）",
                mode_route: "ルーティング",
                mode_stack: "集約",
                needs_routing_suffix: "（ルーティングが必要）…",
                official_blocked_suffix: "（公式サブスクリプションはルーティングを通りません）",
                direct_only_suffix: "（直接接続のみ）",
                open_app_page: "{app} のページを開く",
                add_provider: "プロバイダーを追加…",
                more_apps: "その他のアプリ…",
                almost_out: "残りわずか",
                needs_attention: "対応が必要",
                problem_service_down: "ルーティングサービスが動いていません（ポート {port}）",
                problem_attach_failed: "{app}：前回の{mode}に再接続できず、直接接続に戻りました",
                problem_switch_failed: "{app} を切り替えられませんでした：{reason}",
                problem_desktop_not_synced: "{app} は切り替わりましたが、デスクトップアプリは切り替わっていません：{reason}",
                problem_more:
                    "ほかに {count} 件の問題があります。CC Switch を開いて確認してください",
                tooltip_problem: "CC Switch · 対応が必要：{problem}",
                feedback_switched:
                    "{app} を {name} に切り替えました。反映するには {app} を再起動してください",
                feedback_stack_default: "{app} のデフォルトのプロバイダーを {name} に変更しました。反映するには {app} を再起動してください",
                feedback_profile: "プロジェクト「{name}」を {app} に適用しました",
                feedback_added: "{name} を {app} に追加しました",
                header_additive: "クリックして設定に追加",
                additive_unavailable: "設定ファイルを読み取れません",
                added_count: "{count} 件追加済み",
                added_label: "追加済み",
                tier_five_hour: "5時間",
                tier_weekly: "週間",
                tier_fable: "Fable",
                tier_monthly: "月間",
                tier_kimi_monthly_total: "月間合計",
                tier_kimi_monthly_code: "月間コーディング",
                tier_thirty_day: "30日間",
                tier_credits: "クレジット",
                tier_gemini_pro: "Pro",
                tier_gemini_flash: "Flash",
                tier_gemini_flash_lite: "Flash Lite",
                tier_premium: "Credits",
                tier_agy_gemini_five_hour: "Gemini 5時間",
                tier_agy_gemini_weekly: "Gemini 週間",
                tier_agy_third_party_five_hour: "Claude 5時間",
                tier_agy_third_party_weekly: "Claude 週間",
                tier_agy_argon_weekly: "Argon 週間",
                tier_left: "{label} 残り {value}%",
                tier_used: "{label} 使用済み {value}%",
                tier_used_up: "{label} 使い切り",
                balance: "残高 {value}",
                remaining_limit: "残り上限 {value}",
                key_used: "使用済み {value}",
                plan_expired: "プラン期限切れ",
                used_amount: "使用 {value}",
                quota_failed: "残量を取得できません",
                quota_failed_login_expired: "残量を取得できません：ログインの期限切れ",
                quota_failed_token_refresh_pending: "残量を取得できません：トークンの更新待ち",
                quota_failed_gemini_cli_discontinued: "残量を取得できません：Gemini CLI は個人アカウントのサポートを終了しました",
                reset_on_date: "{label}の枠は {when} にリセット",
                reset_at_time: "{label}の枠は {when} にリセット",
                date_format: "%-m月%-d日",
                quota_used: false,
                show_quota_pace: true,
            },
            "zh-TW" => Self {
                show_main: "開啟 CC Switch",
                open_website: "開啟官方網站",
                lightweight_mode: "輕量模式",
                quit: "退出 CC Switch",
                quit_stops_routing: "退出 CC Switch（路由服務會停止）",
                install_update: "重新啟動並更新到 v{version}",
                projects_label: "專案",
                no_project_label: "不使用專案",
                header_direct: "直連",
                header_route: "路由",
                header_failover: "路由 · 故障轉移開啟中",
                header_stack: "聚合 · 預設供應商",
                header_stack_default: "聚合 · 預設 {name}",
                failover_note: "依佇列自動選擇，要調整請到應用頁",
                mode_route: "路由",
                mode_stack: "聚合",
                needs_routing_suffix: "（需要路由）…",
                official_blocked_suffix: "（官方訂閱不經過路由）",
                direct_only_suffix: "（只能直連）",
                open_app_page: "開啟 {app} 頁面",
                add_provider: "新增供應商…",
                more_apps: "更多應用程式…",
                almost_out: "快用完",
                needs_attention: "需要處理",
                problem_service_down: "路由服務沒在執行（連接埠 {port}）",
                problem_attach_failed: "{app}：上次的{mode}沒能接上，已回到直連",
                problem_switch_failed: "{app} 沒切換成功：{reason}",
                problem_desktop_not_synced: "{app} 已切換，桌面版沒有跟著切換：{reason}",
                problem_more: "還有 {count} 個問題，開啟 CC Switch 查看",
                tooltip_problem: "CC Switch · 需要處理：{problem}",
                feedback_switched: "{app} 已切換到 {name}，重新啟動 {app} 後生效",
                feedback_stack_default: "{app} 的預設供應商改為 {name}，重新啟動 {app} 後生效",
                feedback_profile: "已把專案「{name}」套用到 {app}",
                feedback_added: "已把 {name} 新增至 {app}",
                header_additive: "點一家新增至設定",
                additive_unavailable: "讀不到設定檔",
                added_count: "已新增 {count} 家",
                added_label: "已新增",
                tier_five_hour: "5 小時",
                tier_weekly: "每週",
                tier_fable: "Fable",
                tier_monthly: "每月",
                tier_kimi_monthly_total: "月總額度",
                tier_kimi_monthly_code: "月程式設計額度",
                tier_thirty_day: "30 天",
                tier_credits: "額度",
                tier_gemini_pro: "Pro",
                tier_gemini_flash: "Flash",
                tier_gemini_flash_lite: "Flash Lite",
                tier_premium: "Credits",
                tier_agy_gemini_five_hour: "Gemini 5 小時",
                tier_agy_gemini_weekly: "Gemini 每週",
                tier_agy_third_party_five_hour: "Claude 5 小時",
                tier_agy_third_party_weekly: "Claude 每週",
                tier_agy_argon_weekly: "Argon 每週",
                tier_left: "{labelSp}剩餘 {value}%",
                tier_used: "{labelSp}已用 {value}%",
                tier_used_up: "{labelSp}已用完",
                balance: "餘額 {value}",
                remaining_limit: "Key 剩餘 {value}",
                key_used: "已用 {value}",
                plan_expired: "方案已過期",
                used_amount: "已使用 {value}",
                quota_failed: "額度查詢失敗",
                quota_failed_login_expired: "額度查詢失敗：登入已過期",
                quota_failed_token_refresh_pending: "額度查詢失敗：權杖待重新整理",
                quota_failed_gemini_cli_discontinued: "額度查詢失敗：Gemini CLI 已停止支援個人帳號",
                reset_on_date: "{labelSp}額度 {when}重置",
                reset_at_time: "{labelSp}額度 {when} 重置",
                date_format: "%-m 月 %-d 日",
                quota_used: false,
                show_quota_pace: true,
            },
            "pt-BR" => Self {
                show_main: "Abrir CC Switch",
                open_website: "Abrir site oficial",
                lightweight_mode: "Modo leve",
                quit: "Sair do CC Switch",
                quit_stops_routing: "Sair do CC Switch (interrompe o serviço de roteamento)",
                install_update: "Reiniciar para atualizar para v{version}",
                projects_label: "Projetos",
                no_project_label: "Nenhum projeto",
                header_direct: "Direto",
                header_route: "Roteamento",
                header_failover: "Roteamento · Failover ativado",
                header_stack: "Agregação · Provedor padrão",
                header_stack_default: "Agregação · Padrão: {name}",
                failover_note: "Escolhido automaticamente na fila; altere na página do aplicativo",
                mode_route: "Roteamento",
                mode_stack: "Agregação",
                needs_routing_suffix: " (requer roteamento)…",
                official_blocked_suffix: " (planos oficiais não passam pelo roteamento)",
                direct_only_suffix: " (somente conexão direta)",
                open_app_page: "Abrir página do {app}",
                add_provider: "Adicionar provedor…",
                more_apps: "Mais aplicativos…",
                almost_out: "quase esgotado",
                needs_attention: "requer atenção",
                problem_service_down: "O serviço de roteamento não está em execução (porta {port})",
                problem_attach_failed:
                    "{app}: não foi possível reconectar {mode} na inicialização; voltou para direto",
                problem_switch_failed: "{app} não alternou: {reason}",
                problem_desktop_not_synced:
                    "{app} alternou, mas o aplicativo desktop não: {reason}",
                problem_more: "Mais {count} problemas — abra o CC Switch para vê-los",
                tooltip_problem: "CC Switch · Requer atenção: {problem}",
                feedback_switched: "{app} alternou para {name}. Reinicie {app} para aplicar",
                feedback_stack_default:
                    "O provedor padrão de {app} agora é {name}. Reinicie {app} para aplicar",
                feedback_profile: "Projeto \u{201c}{name}\u{201d} aplicado em {app}",
                feedback_added: "{name} adicionado em {app}",
                header_additive: "Clique em um para adicioná-lo à configuração",
                additive_unavailable: "Não foi possível ler o arquivo de configuração",
                added_count: "{count} adicionado(s)",
                added_label: "Adicionados",
                tier_five_hour: "5 horas",
                tier_weekly: "Semanal",
                tier_fable: "Fable",
                tier_monthly: "Mensal",
                tier_kimi_monthly_total: "Total mensal",
                tier_kimi_monthly_code: "Programação mensal",
                tier_thirty_day: "30 dias",
                tier_credits: "Créditos",
                tier_gemini_pro: "Pro",
                tier_gemini_flash: "Flash",
                tier_gemini_flash_lite: "Flash Lite",
                tier_premium: "Créditos",
                tier_agy_gemini_five_hour: "Gemini 5 horas",
                tier_agy_gemini_weekly: "Gemini semanal",
                tier_agy_third_party_five_hour: "Claude 5 horas",
                tier_agy_third_party_weekly: "Claude semanal",
                tier_agy_argon_weekly: "Argon semanal",
                tier_left: "{label} {value}% restante",
                tier_used: "{label} {value}% usado",
                tier_used_up: "{label} esgotado",
                balance: "Saldo {value}",
                remaining_limit: "Restante da chave {value}",
                key_used: "Usado {value}",
                plan_expired: "Plano expirado",
                used_amount: "Usado {value}",
                quota_failed: "Cota indisponível",
                quota_failed_login_expired: "Cota indisponível: login expirado",
                quota_failed_token_refresh_pending: "Cota indisponível: atualização do token pendente",
                quota_failed_gemini_cli_discontinued: "Cota indisponível: o Gemini CLI não atende mais contas pessoais",
                reset_on_date: "Cota de {label} reinicia em {when}",
                reset_at_time: "Cota de {label} reinicia às {when}",
                date_format: "%d/%m",
                quota_used: false,
                show_quota_pace: true,
            },
            _ => Self {
                show_main: "打开 CC Switch",
                open_website: "打开官方网站",
                lightweight_mode: "轻量模式",
                quit: "退出 CC Switch",
                quit_stops_routing: "退出 CC Switch（路由服务会停止）",
                install_update: "重启并更新到 v{version}",
                projects_label: "项目",
                no_project_label: "不使用项目",
                header_direct: "直连",
                header_route: "路由",
                header_failover: "路由 · 故障转移开启中",
                header_stack: "聚合 · 默认供应商",
                header_stack_default: "聚合 · 默认 {name}",
                failover_note: "按队列自动选择，要调整请到应用页",
                mode_route: "路由",
                mode_stack: "聚合",
                needs_routing_suffix: "（需要路由）…",
                official_blocked_suffix: "（官方订阅不经过路由）",
                direct_only_suffix: "（只能直连）",
                open_app_page: "打开 {app} 页面",
                add_provider: "添加供应商…",
                more_apps: "更多应用…",
                almost_out: "快用完",
                needs_attention: "需要处理",
                problem_service_down: "路由服务没在运行（端口 {port}）",
                problem_attach_failed: "{app}：上次的{mode}没能接上，已回到直连",
                problem_switch_failed: "{app} 没切换成功：{reason}",
                problem_desktop_not_synced: "{app} 已切换，桌面端没有跟着切换：{reason}",
                problem_more: "还有 {count} 个问题，打开 CC Switch 查看",
                tooltip_problem: "CC Switch · 需要处理：{problem}",
                feedback_switched: "{app} 已切换到 {name}，重启 {app} 后生效",
                feedback_stack_default: "{app} 的默认供应商改为 {name}，重启 {app} 后生效",
                feedback_profile: "已把项目「{name}」用到 {app}",
                feedback_added: "已把 {name} 添加到 {app}",
                header_additive: "点一家添加到配置",
                additive_unavailable: "读不到配置文件",
                added_count: "已添加 {count} 家",
                added_label: "已添加",
                tier_five_hour: "5 小时",
                tier_weekly: "每周",
                tier_fable: "Fable",
                tier_monthly: "每月",
                tier_kimi_monthly_total: "月总额度",
                tier_kimi_monthly_code: "月编程额度",
                tier_thirty_day: "30 天",
                tier_credits: "额度",
                tier_gemini_pro: "Pro",
                tier_gemini_flash: "Flash",
                tier_gemini_flash_lite: "Flash Lite",
                tier_premium: "Credits",
                tier_agy_gemini_five_hour: "Gemini 5 小时",
                tier_agy_gemini_weekly: "Gemini 每周",
                tier_agy_third_party_five_hour: "Claude 5 小时",
                tier_agy_third_party_weekly: "Claude 每周",
                tier_agy_argon_weekly: "Argon 每周",
                tier_left: "{labelSp}剩余 {value}%",
                tier_used: "{labelSp}已用 {value}%",
                tier_used_up: "{labelSp}已用完",
                balance: "余额 {value}",
                remaining_limit: "Key 剩余 {value}",
                key_used: "已用 {value}",
                plan_expired: "套餐已过期",
                used_amount: "已使用 {value}",
                quota_failed: "额度查询失败",
                quota_failed_login_expired: "额度查询失败：登录已过期",
                quota_failed_token_refresh_pending: "额度查询失败：令牌待刷新",
                quota_failed_gemini_cli_discontinued: "额度查询失败：Gemini CLI 已停止支持个人账号",
                reset_on_date: "{labelSp}额度 {when}重置",
                reset_at_time: "{labelSp}额度 {when} 重置",
                date_format: "%-m 月 %-d 日",
                quota_used: false,
                show_quota_pace: true,
            },
        }
    }

    /// 按设置里的语言取文案；没设过语言（首次安装）时按系统区域，而不是固定简体。
    fn current() -> Self {
        let settings = crate::settings::get_settings();
        let language = match settings.language.as_deref() {
            Some(lang) => lang,
            None => detect_system_tray_language(),
        };
        Self {
            quota_used: settings.quota_shows_used(),
            show_quota_pace: settings.tray_shows_quota_pace(),
            ..Self::from_language(language)
        }
    }
}

/// 托盘用的语言：设置里的语言，没设过时按系统区域（托盘面板的文案也跟它走）。
pub(crate) fn tray_language() -> String {
    crate::settings::get_settings()
        .language
        .unwrap_or_else(|| detect_system_tray_language().to_string())
}

/// 按占位符填模板。
fn fill(template: &str, values: &[(&str, &str)]) -> String {
    let mut text = template.to_string();
    for (key, value) in values {
        text = text.replace(&format!("{{{key}}}"), value);
    }
    text
}

/// 中文里档名以字母数字结尾（「Pro」「每周 Opus」）时，和后面的「剩余」隔一个空格。
fn fill_label(template: &str, label: &str, extra: &[(&str, &str)]) -> String {
    let label_sp = if label.ends_with(|c: char| c.is_ascii_alphanumeric()) {
        format!("{label} ")
    } else {
        label.to_string()
    };
    let mut values = vec![("labelSp", label_sp.as_str()), ("label", label)];
    values.extend_from_slice(extra);
    fill(template, &values)
}

fn truncate_chars(text: &str, max: usize) -> String {
    let text = text.trim();
    if text.chars().count() <= max {
        return text.to_string();
    }
    let mut out: String = text.chars().take(max.saturating_sub(1)).collect();
    out.push('…');
    out
}

// ─── 额度文字（和供应商卡片同一套：按设置写剩余或已用，快用完 / 已用完才多说一句）────────────

/// 托盘里合并的档：周限额的几个别名取最高利用率，Fable 单列；月窗口里 Codex 免费版的 30 天
/// 窗口也算（#3651）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TierGroup {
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
    /// 每档各一行，同主界面卡片（曾按模型合成一行只留用得多的那档，周限就看不到了）。
    AgyGeminiFiveHour,
    AgyGeminiWeekly,
    AgyThirdPartyFiveHour,
    AgyThirdPartyWeekly,
    AgyArgon,
}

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

fn tier_label(texts: &TrayTexts, group: TierGroup, tier_name: &str) -> &'static str {
    match group {
        TierGroup::FiveHour => texts.tier_five_hour,
        TierGroup::Weekly => texts.tier_weekly,
        TierGroup::Fable => texts.tier_fable,
        TierGroup::Monthly if tier_name == crate::services::subscription::TIER_THIRTY_DAY => {
            texts.tier_thirty_day
        }
        TierGroup::Monthly => texts.tier_monthly,
        TierGroup::KimiMonthlyTotal => texts.tier_kimi_monthly_total,
        TierGroup::KimiMonthlyCode => texts.tier_kimi_monthly_code,
        TierGroup::Credits => texts.tier_credits,
        TierGroup::GeminiPro => texts.tier_gemini_pro,
        TierGroup::GeminiFlash => texts.tier_gemini_flash,
        TierGroup::GeminiFlashLite => texts.tier_gemini_flash_lite,
        TierGroup::Premium => texts.tier_premium,
        TierGroup::AgyGeminiFiveHour => texts.tier_agy_gemini_five_hour,
        TierGroup::AgyGeminiWeekly => texts.tier_agy_gemini_weekly,
        TierGroup::AgyThirdPartyFiveHour => texts.tier_agy_third_party_five_hour,
        TierGroup::AgyThirdPartyWeekly => texts.tier_agy_third_party_weekly,
        TierGroup::AgyArgon => texts.tier_agy_argon_weekly,
    }
}

/// 托盘面板专用的紧凑短档名：去重中文宽字符、让各应用与子账号的进度条垂直对齐。
fn tier_short_label(texts: &TrayTexts, group: TierGroup, tier_name: &str) -> &'static str {
    match group {
        TierGroup::FiveHour => "5h",
        TierGroup::Weekly => "7d",
        TierGroup::Fable => "Fable",
        TierGroup::Monthly if tier_name == crate::services::subscription::TIER_THIRTY_DAY => "30d",
        TierGroup::Monthly => "Mo",
        TierGroup::KimiMonthlyTotal => "Mo total",
        TierGroup::KimiMonthlyCode => "Mo code",
        TierGroup::Credits => texts.tier_credits,
        TierGroup::GeminiPro => "Pro",
        TierGroup::GeminiFlash => "Flash",
        TierGroup::GeminiFlashLite => "Lite",
        TierGroup::Premium => "Credits",
        // Antigravity 每档一行，短名带上窗口才分得清（列宽随最长短名放宽，见面板 `shortLabelWidth`）
        TierGroup::AgyGeminiFiveHour => "Gemini 5h",
        TierGroup::AgyGeminiWeekly => "Gemini 7d",
        TierGroup::AgyThirdPartyFiveHour => "Claude 5h",
        TierGroup::AgyThirdPartyWeekly => "Claude 7d",
        TierGroup::AgyArgon => "Argon 7d",
    }
}

const FIVE_HOUR_SECS: u64 = 5 * 3600;
const DAY_SECS: u64 = 24 * 3600;
const SEVEN_DAY_SECS: u64 = 7 * DAY_SECS;
const THIRTY_DAY_SECS: u64 = 30 * DAY_SECS;

/// 根据重置时间倒推上月同日，得到该自然月周期的总秒数（保留原 RFC3339 时区偏移，兼容 28–31 天及月末对齐）。
fn calendar_month_window_seconds(resets_at: &str) -> Option<u64> {
    use chrono::Datelike;
    let reset = chrono::DateTime::parse_from_rfc3339(resets_at).ok()?;
    let start = reset.checked_sub_months(chrono::Months::new(1))?;
    // 短月月末可能是上个月多个账单日顺延后的结果。
    if reset.date_naive().succ_opt()?.day() == 1 && start.date_naive().succ_opt()?.day() != 1 {
        return None;
    }
    let secs = (reset - start).num_seconds();
    (secs > 0).then_some(secs as u64)
}

/// 托盘额度档位的周期总秒数（供托盘面板绘制时间进度闸刀）；非周期档位返回 `None`。
fn tier_window_seconds(group: TierGroup, tier_name: &str, resets_at: Option<&str>) -> Option<u64> {
    match group {
        TierGroup::FiveHour | TierGroup::AgyGeminiFiveHour | TierGroup::AgyThirdPartyFiveHour => {
            Some(FIVE_HOUR_SECS)
        }
        TierGroup::Weekly
        | TierGroup::Fable
        | TierGroup::AgyGeminiWeekly
        | TierGroup::AgyThirdPartyWeekly
        | TierGroup::AgyArgon => Some(SEVEN_DAY_SECS),
        TierGroup::GeminiPro | TierGroup::GeminiFlash | TierGroup::GeminiFlashLite => {
            Some(DAY_SECS)
        }
        TierGroup::Monthly if tier_name == crate::services::subscription::TIER_THIRTY_DAY => {
            Some(THIRTY_DAY_SECS)
        }
        TierGroup::Monthly
        | TierGroup::KimiMonthlyTotal
        | TierGroup::KimiMonthlyCode
        | TierGroup::Premium => resets_at.and_then(calendar_month_window_seconds),
        TierGroup::Credits => None,
    }
}

#[derive(Debug, Clone, PartialEq)]
struct QuotaLine {
    text: String,
    /// 剩余百分比（0–100）；余额、套餐过期、纯已用等没有进度条的为空。
    left: Option<f64>,
    /// 是否处于预警 / 用完态（剩余低于 `WARN_BELOW_PERCENT`、余额 ≤ 0、或套餐已过期）。
    warn: bool,
    /// 档名（重置说明用；余额等没有档名）。
    label: Option<&'static str>,
    /// 托盘面板用的紧凑短档名（`5h`、`7d`、`30d`、`Gemini`、`Claude` 等）。
    short_label: Option<&'static str>,
    resets_at: Option<String>,
    /// 这一档的周期总秒数（用于绘制时间进度闸刀）；非周期档位为空。
    window_seconds: Option<u64>,
    /// 关键数值（余额金额，含 0 / 欠费；以及未预警时的 Key 限额金额）；其余为空。
    emphasis: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum QuotaFailure {
    /// 没有更具体的原因（脚本结果只有成功 / 失败）。
    Other,
    LoginExpired,
    /// 访问令牌过期、刷新令牌还在：客户端下次运行时自己会换新的。
    TokenRefreshPending,
    /// Gemini CLI 对个人账号停服，重新登录也没用。
    GeminiCliDiscontinued,
}

#[derive(Debug, Clone, PartialEq)]
enum QuotaView {
    Lines {
        lines: Vec<QuotaLine>,
        queried_at: Option<i64>,
        reset_credits: Option<usize>,
    },
    Failed(QuotaFailure),
}

struct TierEntry<'a> {
    pace_window: PaceWindow,
    name: &'a str,
    utilization: f64,
    resets_at: Option<String>,
}

fn tier_line(
    texts: &TrayTexts,
    label: &'static str,
    short_label: &'static str,
    utilization: f64,
    resets_at: Option<String>,
    window_seconds: Option<u64>,
) -> QuotaLine {
    let left = (100.0 - utilization).round().max(0.0);
    let text = if left <= 0.0 {
        fill_label(texts.tier_used_up, label, &[])
    } else if texts.quota_used {
        let value = format!("{}", (100.0 - left) as i64);
        fill_label(texts.tier_used, label, &[("value", value.as_str())])
    } else {
        let value = format!("{}", left as i64);
        fill_label(texts.tier_left, label, &[("value", value.as_str())])
    };
    QuotaLine {
        text,
        left: Some(left),
        warn: left < WARN_BELOW_PERCENT,
        label: Some(label),
        short_label: Some(short_label),
        resets_at,
        window_seconds,
        emphasis: None,
    }
}

/// 窗口档名仅靠离重置天数推断的服务（Grok 账单响应未提供周期总长，月额度剩 4–12 天会被归为 weekly_limit）；
/// 在接口确认真实周期起止前不下发 `window_seconds`，避免托盘面板画出误导性时间进度线。
fn is_inferred_window_tool(tool: &str) -> bool {
    matches!(tool, "grokbuild" | "xai_oauth")
}

/// 已知档位按组合并成额度行（每组取利用率最高的那档）。
fn grouped_tier_lines(texts: &TrayTexts, entries: &[TierEntry<'_>]) -> Vec<QuotaLine> {
    let mut lines = Vec::new();
    for &(group, names) in TIER_GROUPS {
        let worst = entries
            .iter()
            .filter(|entry| names.contains(&entry.name) && entry.utilization.is_finite())
            .max_by(|a, b| {
                a.utilization
                    .partial_cmp(&b.utilization)
                    .unwrap_or(std::cmp::Ordering::Equal)
            });
        if let Some(entry) = worst {
            let window_seconds = match entry.pace_window {
                PaceWindow::ByTier => {
                    tier_window_seconds(group, entry.name, entry.resets_at.as_deref())
                }
                PaceWindow::Unknown => None,
                PaceWindow::Seconds(seconds) => Some(seconds),
            };
            lines.push(tier_line(
                texts,
                tier_label(texts, group, entry.name),
                tier_short_label(texts, group, entry.name),
                entry.utilization,
                entry.resets_at.clone(),
                window_seconds,
            ));
        }
    }
    lines
}

fn is_known_tier(name: &str) -> bool {
    TIER_GROUPS.iter().any(|(_, names)| names.contains(&name))
}

fn format_subscription_quota(
    texts: &TrayTexts,
    quota: &crate::services::subscription::SubscriptionQuota,
) -> Option<QuotaView> {
    use crate::services::subscription::CredentialStatus;
    if !quota.success {
        if quota.is_gemini_cli_discontinued() {
            return Some(QuotaView::Failed(QuotaFailure::GeminiCliDiscontinued));
        }
        // 没有凭据 / 凭据读不懂时不说话（和卡片一致）。
        return match quota.credential_status {
            CredentialStatus::NotFound | CredentialStatus::ParseError => None,
            CredentialStatus::Expired => Some(QuotaView::Failed(QuotaFailure::LoginExpired)),
            CredentialStatus::RefreshPending => {
                Some(QuotaView::Failed(QuotaFailure::TokenRefreshPending))
            }
            CredentialStatus::Valid => Some(QuotaView::Failed(QuotaFailure::Other)),
        };
    }
    let entries: Vec<TierEntry<'_>> = quota
        .tiers
        .iter()
        .map(|tier| TierEntry {
            pace_window: if is_inferred_window_tool(&quota.tool) {
                PaceWindow::Unknown
            } else {
                tier.pace_window
            },
            name: tier.name.as_str(),
            utilization: tier.utilization,
            resets_at: tier.resets_at.clone(),
        })
        .collect();
    let lines = grouped_tier_lines(texts, &entries);
    (!lines.is_empty()).then_some(QuotaView::Lines {
        lines,
        queried_at: quota.queried_at,
        reset_credits: quota.reset_credits.as_ref().map(|c| c.expires_at.len()),
    })
}

fn tier_pct(data: &crate::provider::UsageData) -> Option<f64> {
    match (data.used, data.total) {
        (Some(used), Some(total)) if total > 0.0 => Some(used / total * 100.0),
        _ => None,
    }
}

/// 脚本结果里 `extra` 带的重置时间：Token Plan 是 JSON 的 `resetsAt`，官方订阅是原样的时间串。
fn resets_at_from_extra(extra: Option<&str>) -> Option<String> {
    let extra = extra?.trim();
    if extra.starts_with('{') {
        return serde_json::from_str::<serde_json::Value>(extra)
            .ok()?
            .get("resetsAt")?
            .as_str()
            .map(str::to_string);
    }
    chrono::DateTime::parse_from_rfc3339(extra)
        .ok()
        .map(|_| extra.to_string())
}

fn amount(value: f64, unit: Option<&str>) -> String {
    // `{:.2}` 会把 -0.0 和舍入到 0 的小负数写成 -0.00（DeepSeek 欠费归零时就回 "-0.00"）
    let rounded = (value * 100.0).round() / 100.0;
    let value = if rounded == 0.0 { 0.0 } else { value };
    match unit.map(str::trim).filter(|unit| !unit.is_empty()) {
        Some(unit) => format!("{value:.2} {unit}"),
        None => format!("{value:.2}"),
    }
}

/// 不认识档名的一条脚本结果（余额、Copilot、自定义脚本），照卡片 `UsageFooter.planLine`。
fn plan_line(texts: &TrayTexts, data: &crate::provider::UsageData) -> Option<QuotaLine> {
    if data.is_valid == Some(false) {
        return Some(QuotaLine {
            text: texts.plan_expired.to_string(),
            left: None,
            warn: true,
            label: None,
            short_label: None,
            resets_at: None,
            window_seconds: None,
            emphasis: None,
        });
    }
    let unit = data.unit.as_deref();
    let total = data.total.filter(|total| *total != -1.0);
    if unit == Some(COPILOT_UNIT_PREMIUM) {
        // Free 计划不含 Credits（总额 0）：不显示，别落到下面的余额分支写成「余额 0」
        let (Some(remaining), Some(total)) = (data.remaining, total) else {
            return None;
        };
        if total <= 0.0 {
            return None;
        }
        let utilization = (total - remaining) / total * 100.0;
        let reset = data
            .extra
            .as_deref()
            .and_then(|s| s.strip_prefix("Reset: "))
            .and_then(|s| {
                chrono::DateTime::parse_from_rfc3339(s)
                    .ok()
                    .map(|dt| dt.to_rfc3339())
                    .or_else(|| {
                        chrono::NaiveDate::parse_from_str(s, "%Y-%m-%d")
                            .ok()?
                            .and_hms_opt(0, 0, 0)
                            .map(|dt| dt.and_utc().to_rfc3339())
                    })
            });
        let window = reset.as_deref().and_then(calendar_month_window_seconds);
        return Some(tier_line(
            texts,
            texts.tier_premium,
            tier_short_label(texts, TierGroup::Premium, ""),
            utilization,
            reset,
            window,
        ));
    }
    if let Some(remaining) = data.remaining {
        if data.remaining_kind == Some(RemainingKind::KeyLimit) {
            let left = total.filter(|total| *total > 0.0).map(|total| {
                if remaining <= 0.0 {
                    0.0
                } else {
                    (remaining / total * 100.0).clamp(0.0, 100.0)
                }
            });
            let warn = remaining <= 0.0 || left.is_some_and(|pct| pct < WARN_BELOW_PERCENT);
            let (value, text) = if texts.quota_used {
                if let Some(used) = data.used.or_else(|| total.map(|total| total - remaining)) {
                    let value = amount(used, unit);
                    let text = fill(texts.key_used, &[("value", &value)]);
                    (value, text)
                } else {
                    let value = amount(remaining, unit);
                    let text = fill(texts.remaining_limit, &[("value", &value)]);
                    (value, text)
                }
            } else {
                let value = amount(remaining, unit);
                let text = fill(texts.remaining_limit, &[("value", &value)]);
                (value, text)
            };
            let emphasis = (!warn && left.is_some_and(|pct| pct > 0.0)).then_some(value);
            return Some(QuotaLine {
                text,
                left,
                warn,
                label: None,
                short_label: None,
                resets_at: None,
                window_seconds: None,
                emphasis,
            });
        }
        // 余额不提示「快用完」，只有用完（≤ 0）才算（和卡片 `quotaRules.balanceLine` 一致）；
        // 用完也照写金额（欠费就是负数，#8812），不画进度条，并保留金额给面板统一右置内联展示。
        let value = amount(remaining, unit);
        let text = fill(texts.balance, &[("value", &value)]);
        return Some(QuotaLine {
            text,
            left: None,
            warn: remaining <= 0.0,
            label: None,
            short_label: None,
            resets_at: None,
            window_seconds: None,
            emphasis: Some(value),
        });
    }
    data.used.map(|used| QuotaLine {
        text: fill(texts.used_amount, &[("value", &amount(used, unit))]),
        left: None,
        warn: false,
        label: None,
        short_label: None,
        resets_at: None,
        window_seconds: None,
        emphasis: None,
    })
}

fn format_script_result(
    texts: &TrayTexts,
    result: &crate::provider::UsageResult,
    queried_at: i64,
) -> Option<QuotaView> {
    if !result.success {
        return Some(QuotaView::Failed(QuotaFailure::Other));
    }
    let data = result.data.as_ref()?;
    // commands::provider 的 token_plan / official_subscription 分支把每档扁平化成一条
    // UsageData（plan_name 是档名），按档名恢复成档位；其余（余额、Copilot、自定义脚本）一条一行。
    let entries: Vec<TierEntry<'_>> = data
        .iter()
        .filter_map(|d| {
            let name = d.plan_name.as_deref()?;
            if !is_known_tier(name) {
                return None;
            }
            Some(TierEntry {
                name,
                pace_window: d.pace_window,
                utilization: tier_pct(d)?,
                resets_at: resets_at_from_extra(d.extra.as_deref()),
            })
        })
        .collect();
    let mut lines = grouped_tier_lines(texts, &entries);
    lines.extend(
        data.iter()
            .filter(|d| !d.plan_name.as_deref().is_some_and(is_known_tier))
            .filter_map(|d| plan_line(texts, d)),
    );
    (!lines.is_empty()).then_some(QuotaView::Lines {
        lines,
        queried_at: Some(queried_at),
        reset_credits: None,
    })
}

fn worst_left(lines: &[QuotaLine]) -> f64 {
    lines
        .iter()
        .filter_map(|line| line.left)
        .fold(f64::INFINITY, f64::min)
}

/// 应用行标题里的额度：`(文字, 快用完)`。每档都写（#8011：只留剩余最少的两档时，
/// 5 小时 / 周 / 月三档的 5 小时几乎总被挤掉）。查询失败时标题不写额度，原因写在子菜单里。
fn quota_title(view: &QuotaView) -> Option<(String, bool)> {
    let QuotaView::Lines { lines, .. } = view else {
        return None;
    };
    let text = lines
        .iter()
        .map(|line| line.text.as_str())
        .collect::<Vec<_>>()
        .join(" · ");
    let worst = worst_left(lines);
    // 用完时额度本身写「已用完」，不再加「快用完」。
    Some((text, worst > 0.0 && worst < WARN_BELOW_PERCENT))
}

/// 子菜单里的额度说明行：没查到写原因；快用完 / 已用完且知道重置时间时写什么时候重置。
fn quota_note(
    texts: &TrayTexts,
    view: &QuotaView,
    now: chrono::DateTime<chrono::Local>,
) -> Option<String> {
    let lines = match view {
        QuotaView::Failed(reason) => {
            return Some(
                match reason {
                    QuotaFailure::LoginExpired => texts.quota_failed_login_expired,
                    QuotaFailure::TokenRefreshPending => texts.quota_failed_token_refresh_pending,
                    QuotaFailure::GeminiCliDiscontinued => {
                        texts.quota_failed_gemini_cli_discontinued
                    }
                    QuotaFailure::Other => texts.quota_failed,
                }
                .to_string(),
            )
        }
        QuotaView::Lines { lines, .. } => lines,
    };
    let worst = lines
        .iter()
        .filter(|line| line.left.is_some_and(|left| left < WARN_BELOW_PERCENT))
        .min_by(|a, b| {
            a.left
                .unwrap()
                .partial_cmp(&b.left.unwrap())
                .unwrap_or(std::cmp::Ordering::Equal)
        })?;
    let label = worst.label?;
    let resets = chrono::DateTime::parse_from_rfc3339(worst.resets_at.as_deref()?)
        .ok()?
        .with_timezone(&chrono::Local);
    if resets <= now {
        return None;
    }
    if resets.date_naive() == now.date_naive() {
        let when = resets.format("%H:%M").to_string();
        Some(fill_label(texts.reset_at_time, label, &[("when", &when)]))
    } else {
        let when = resets.format(texts.date_format).to_string();
        Some(fill_label(texts.reset_on_date, label, &[("when", &when)]))
    }
}

fn managed_codex_account_id(provider: &Provider) -> Option<String> {
    if crate::proxy::providers::is_codex_official_provider(provider) {
        return provider
            .meta
            .as_ref()
            .and_then(|meta| meta.managed_account_id_for("codex_oauth"))
            .map(|id| id.trim().to_string())
            .filter(|id| !id.is_empty());
    }
    None
}

/// xAI OAuth 卡（Claude Code、Codex 等经路由用授权中心 xAI 账号的卡）的额度属于哪个账号：
/// 绑定的账号，没绑时同卡片（`XaiOauthQuotaFooter`）用授权中心的默认账号。卡片查到的额度由
/// `get_xai_oauth_quota` 按解析出的账号写进托盘缓存。
fn xai_oauth_account_id(provider: &Provider) -> Option<String> {
    if !provider.is_xai_oauth() {
        return None;
    }
    provider
        .meta
        .as_ref()
        .and_then(|meta| meta.managed_account_id_for("xai_oauth"))
        .map(|id| id.trim().to_string())
        .filter(|id| !id.is_empty())
        .or_else(|| {
            crate::proxy::providers::xai_oauth_auth::labels_on_disk(
                &crate::config::get_app_config_dir(),
            )
            .1
        })
}

/// Codex OAuth 卡（Claude Code、Claude Desktop 等经路由用授权中心 ChatGPT 账号的卡）的额度
/// 属于哪个账号：绑定的账号，没绑时同卡片（`CodexOauthQuotaFooter`）用授权中心的默认账号。
/// 卡片查到的额度由 `get_codex_oauth_quota` 按解析出的账号写进托盘缓存（#10548）。
fn codex_oauth_account_id(provider: &Provider) -> Option<String> {
    if !provider.is_codex_oauth() {
        return None;
    }
    trimmed_managed_account_id(provider, "codex_oauth").or_else(|| {
        crate::proxy::providers::codex_oauth_auth::labels_on_disk(
            &crate::config::get_app_config_dir(),
        )
        .1
    })
}

/// Claude 官方卡绑了授权中心的账号（同前端 ProviderCard 的 `claudeBoundAccountId`）。
fn claude_bound_account_id(app_type: &AppType, provider: &Provider) -> Option<String> {
    if *app_type != AppType::Claude || !is_official_account(app_type, provider) {
        return None;
    }
    provider
        .meta
        .as_ref()
        .and_then(|meta| meta.managed_account_id_for("claude_official"))
        .map(|id| id.trim().to_string())
        .filter(|id| !id.is_empty())
}

fn provider_uses_official_subscription(provider: &Provider) -> bool {
    // Managed Codex uses the account-scoped path in tray_usage_source instead
    // of the CLI's app-wide subscription cache.
    if managed_codex_account_id(provider).is_some() {
        return false;
    }

    provider
        .meta
        .as_ref()
        .and_then(|m| m.usage_script.as_ref())
        .map(|script| {
            script.enabled
                && script.template_type.as_deref() == Some(TEMPLATE_TYPE_OFFICIAL_SUBSCRIPTION)
        })
        .unwrap_or(false)
}

#[derive(Debug, PartialEq, Eq)]
enum TrayUsageSource {
    ManagedCodex(String),
    /// 绑了账号的 Claude 官方卡：按绑定的账号取，不读客户端默认登录的应用级缓存。
    ClaudeAccount(String),
    /// 授权中心的 xAI 账号（绑了账号的 Grok 官方卡、xAI OAuth 卡）：按账号取，不读应用级订阅缓存。
    XaiAccount(String),
    /// 绑了授权中心账号的 Antigravity 官方卡：按账号取（同前端 `AgyAccountQuotaFooter`）。
    AgyAccount(String),
    /// Kimi 官方卡：每张卡就是授权中心里的一个账号（同前端 `KimiAccountQuotaFooter`）。
    KimiAccount(String),
    /// 客户端自己登录的官方订阅：和供应商卡片读写同一份应用级订阅缓存。
    Subscription,
    Script,
}

/// Keep the tray's refresh and display paths on the same credentials and toggle.
fn tray_usage_source(app_type: &AppType, provider: &Provider) -> Option<TrayUsageSource> {
    // Antigravity 官方卡（同卡片）：没存过用量配置时默认查官方额度，和 4.0.44 托盘默认实时查
    // agy 当前登录的号一致；用户关掉了就不查。绑了号的按账号取，没绑的跟随 agy 当前登录，
    // 读应用级订阅缓存。
    if *app_type == AppType::Agy && crate::services::provider::agy_direct::is_official(provider) {
        let enabled = match provider
            .meta
            .as_ref()
            .and_then(|meta| meta.usage_script.as_ref())
        {
            None => true,
            Some(_) => provider_uses_official_subscription(provider),
        };
        if !enabled {
            return None;
        }
        return Some(match agy_bound_account_id(provider) {
            Some(account_id) => TrayUsageSource::AgyAccount(account_id),
            None => TrayUsageSource::Subscription,
        });
    }
    // Kimi 官方卡：卡片恒显示额度、没有用量查询开关，账号 id 就是供应商 id（#10958）。
    if *app_type == AppType::Kimi
        && crate::kimi_config::is_official_provider(&provider.settings_config)
    {
        return Some(TrayUsageSource::KimiAccount(provider.id.clone()));
    }
    // Copilot 反代卡（任意应用下，含聚合成员）：卡片底部恒显示 Copilot 额度，这类卡的
    // 「配置用量查询」入口也已隐藏、存不下开关（#10106），托盘同口径按 Copilot 路径查。
    if is_copilot_proxy(app_type, provider) {
        return Some(TrayUsageSource::Script);
    }
    // 绑了托管账号的卡（Codex、Claude 官方、Grok 官方、xAI / Codex OAuth）按账号取额度
    let bound = match app_type {
        // xAI OAuth 卡在哪个应用下都按 xAI 账号取（同卡片），聚合成员也一样（#9899）
        _ if provider.is_xai_oauth() => {
            xai_oauth_account_id(provider).map(TrayUsageSource::XaiAccount)
        }
        AppType::Codex => managed_codex_account_id(provider).map(TrayUsageSource::ManagedCodex),
        // 其他应用里的 Codex OAuth 卡（含聚合成员）按 ChatGPT 账号取，同卡片（#10548）
        _ if provider.is_codex_oauth() => {
            codex_oauth_account_id(provider).map(TrayUsageSource::ManagedCodex)
        }
        // Grok 官方卡绑了授权中心的 xAI 账号（同前端 ProviderCard 的 `grokBoundAccountId`）
        AppType::GrokBuild => crate::services::provider::grok_direct::bound_account(provider)
            .map(TrayUsageSource::XaiAccount),
        _ => claude_bound_account_id(app_type, provider).map(TrayUsageSource::ClaudeAccount),
    };
    if let Some(source) = bound {
        // Match ProviderCard: bound accounts query by default until the user
        // explicitly disables usage, including older saved providers.
        let enabled = provider
            .meta
            .as_ref()
            .and_then(|meta| meta.usage_script.as_ref())
            .map(|script| script.enabled)
            .unwrap_or(true);
        return enabled.then_some(source);
    }
    // Codex OAuth 卡的额度只属于授权中心的 ChatGPT 账号，卡片也没有用量查询入口：一个账号都
    // 没有时不显示，不读所在应用的客户端订阅或脚本缓存。
    if provider.is_codex_oauth() && *app_type != AppType::Codex {
        return None;
    }
    // xAI OAuth 的额度属于 SuperGrok 账号，不是所在应用的客户端登录：授权中心里一个账号都
    // 没有时退回脚本路径，不读应用级订阅缓存。
    if provider_uses_official_subscription(provider) && !provider.is_xai_oauth() {
        return Some(TrayUsageSource::Subscription);
    }
    (provider.has_usage_script_enabled()
        && (!provider.has_official_category() || provider_uses_official_subscription(provider)))
    .then_some(TrayUsageSource::Script)
}

/// 在用的那家的额度。🔴 #7267：托管 Codex 账号卡按账号取，缓存缺失时**不能**回落到应用级
/// 订阅缓存或供应商级脚本缓存。
fn usage_view(
    usage_cache: &UsageCache,
    texts: &TrayTexts,
    app_type: &AppType,
    provider: &Provider,
    provider_id: &str,
) -> Option<QuotaView> {
    // 当前脚本是否启用：禁用/删除时不再沿用旧 UsageCache 结果，
    // 并顺手 invalidate，防止后续重建继续命中过期数据。
    let source = tray_usage_source(app_type, provider);
    if !matches!(
        source,
        Some(TrayUsageSource::ManagedCodex(_) | TrayUsageSource::Subscription)
    ) {
        // 在用的不是客户端自己的订阅：应用级订阅缓存是别家留下的，不能沿用。
        usage_cache.invalidate_subscription(app_type);
    }
    if source.is_none() {
        usage_cache.invalidate_script(app_type, provider_id);
        return None;
    }
    cached_usage_view(usage_cache, texts, app_type, provider_id, source.as_ref())
}

/// 只读缓存的额度（不清缓存）：托盘面板给子面板里每一家写额度时用，
/// 不在用的那家也只看主界面卡片查过、留在缓存里的结果，不另发请求。
fn cached_usage_view(
    usage_cache: &UsageCache,
    texts: &TrayTexts,
    app_type: &AppType,
    provider_id: &str,
    source: Option<&TrayUsageSource>,
) -> Option<QuotaView> {
    let subscription = |quota: &_| format_subscription_quota(texts, quota);
    match source? {
        TrayUsageSource::ManagedCodex(id) => usage_cache.with_codex_oauth(id, subscription),
        TrayUsageSource::ClaudeAccount(id) => usage_cache.with_claude_account(id, subscription),
        TrayUsageSource::XaiAccount(id) => usage_cache.with_xai_account(id, subscription),
        TrayUsageSource::AgyAccount(id) => usage_cache.with_agy_account(id, subscription),
        TrayUsageSource::KimiAccount(id) => usage_cache.with_kimi_account(id, subscription),
        TrayUsageSource::Subscription => usage_cache.with_subscription(app_type, subscription),
        TrayUsageSource::Script => {
            usage_cache.with_script(app_type, provider_id, |result, queried_at| {
                format_script_result(texts, result, queried_at)
            })
        }
    }
    .flatten()
}

// ─── 「需要路由」判定（镜像前端 `providerNeedsRouting`）──────────────────────────────

/// 官方账号卡（同前端 `isOfficialAccount`）：Codex 早期绑定托管账号的官方卡没有 category，按身份认。
fn is_official_account(app: &AppType, provider: &Provider) -> bool {
    provider.has_official_category()
        || (*app == AppType::Codex && crate::proxy::providers::is_codex_official_provider(provider))
}

/// 官方订阅不经过路由（Codex 官方卡除外）：路由 / 聚合下不能选。
fn blocked_from_routing(app: &AppType, provider: &Provider) -> bool {
    if *app == AppType::Agy {
        return !crate::services::provider::agy_direct::can_route(provider);
    }
    is_official_account(app, provider)
        && !crate::services::provider::official_provider_supports_proxy_takeover(app, provider)
}

/// Codex / Grok Build 配置里当前供应商的 `wire_api`；TOML 读不懂时退回唯一的一条赋值。
fn codex_wire_api(config_text: &str) -> Option<String> {
    if let Ok(doc) = config_text.parse::<toml::Value>() {
        return crate::codex_config::active_provider_str(&doc, "wire_api").map(str::to_string);
    }
    let mut found = config_text.lines().filter_map(|line| {
        let (key, value) = line.split_once('=')?;
        (key.trim() == "wire_api").then(|| {
            value
                .trim()
                .trim_matches(|c| c == '"' || c == '\'')
                .to_string()
        })
    });
    let first = found.next()?;
    found.next().is_none().then_some(first)
}

/// 这家在这个应用下必须经过路由服务才能用（直连写进去也用不了）。和前端
/// `providerNeedsRouting`（`src/utils/providerCapabilities.ts`）是同一条规则，改一边要改另一边。
pub(crate) fn provider_needs_routing(app: &AppType, provider: &Provider) -> bool {
    if is_official_account(app, provider) {
        return false;
    }
    let meta = provider.meta.as_ref();
    let managed_oauth = ProviderKind::declared(provider).is_some();
    let full_url = meta.and_then(|meta| meta.is_full_url) == Some(true);
    let api_format = meta
        .and_then(|meta| meta.api_format.as_deref())
        .filter(|fmt| !fmt.is_empty());
    match app {
        AppType::ClaudeDesktop => {
            managed_oauth
                || meta
                    .and_then(|meta| meta.claude_desktop_mode.as_ref())
                    .is_some_and(|mode| *mode == crate::provider::ClaudeDesktopMode::Proxy)
        }
        AppType::Claude => {
            managed_oauth || full_url || api_format.is_some_and(|f| f != "anthropic")
        }
        AppType::Codex | AppType::GrokBuild => {
            managed_oauth
                || full_url
                || matches!(
                    api_format,
                    Some("openai_chat" | "anthropic" | "gemini_native")
                )
                || provider
                    .settings_config
                    .get("config")
                    .and_then(|config| config.as_str())
                    .and_then(codex_wire_api)
                    .is_some_and(|wire_api| {
                        crate::codex_config::is_chat_wire_api(&wire_api)
                            || crate::codex_config::is_anthropic_wire_api(&wire_api)
                            || crate::codex_config::is_gemini_native_wire_api(&wire_api)
                    })
        }
        _ => false,
    }
}

// ─── 快照 ────────────────────────────────────────────────────────────────────

/// 应用子菜单的样子。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TrayMode {
    Direct,
    Route,
    /// 路由 + 自动故障转移：子菜单只读（#6022）。
    Failover,
    Stack,
    /// 累加式应用：几家共存，勾 = 已写进配置，点一家 = 添加。
    Additive,
}

#[derive(Debug, Clone, PartialEq)]
struct ProviderEntry {
    id: String,
    name: String,
    /// 同名时补在名字后面的区分词（备注或网址）。
    hint: Option<String>,
    /// `hint` 里的 ChatGPT workspace 名称，只有同一邮箱登录了多个 workspace 时才有：
    /// 面板宽度不够时优先留它。
    workspace: Option<String>,
    needs_routing: bool,
    official: bool,
    blocked_from_routing: bool,
    /// 启动卡 / 官方登录卡要到应用页操作，不能写进累加式模型配置。
    opens_app: bool,
}

#[derive(Debug, Clone, PartialEq)]
struct ProfileSection {
    scope: &'static str,
    /// (id, 名字)
    items: Vec<(String, String)>,
    current: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
struct AppSnapshot {
    app: AppType,
    mode: TrayMode,
    /// 按供应商页的顺序（sort_index → created_at → name）。
    providers: Vec<ProviderEntry>,
    /// 在用的那家（`provider_for(InUse)`）。
    current_id: Option<String>,
    /// 故障转移队列（按优先级）。
    queue: Vec<String>,
    /// 聚合名单。
    stack_members: Vec<String>,
    /// 累加式应用已写进配置的那几家；读不到配置时为 `None`。
    added: Option<Vec<String>>,
    quota: Option<QuotaView>,
    /// 路由服务该在跑却没在跑。
    service_down: bool,
    needs_attention: bool,
    profiles: Option<ProfileSection>,
}

impl AppSnapshot {
    fn current(&self) -> Option<&ProviderEntry> {
        let id = self.current_id.as_deref()?;
        self.providers.iter().find(|p| p.id == id)
    }

    /// 在用那家要补在名字后面的 workspace 名称；没有同名的卡时名字已经分得清，不补。
    fn current_workspace(&self) -> Option<&str> {
        let current = self.current()?;
        let workspace = current.workspace.as_deref()?;
        self.providers
            .iter()
            .any(|p| p.id != current.id && p.name.trim() == current.name.trim())
            .then_some(workspace)
    }

    /// 这个应用现在靠路由服务：路由 / 聚合中。
    fn uses_service(&self) -> bool {
        match self.mode {
            TrayMode::Route | TrayMode::Failover | TrayMode::Stack => true,
            TrayMode::Direct | TrayMode::Additive => false,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
enum TrayProblem {
    /// 路由服务没在跑，但有应用在用它。
    ServiceDown { port: u16 },
    /// 启动时没能接上路由 / 聚合，已退回直连。
    AttachFailed { app: AppType, stack: bool },
    /// 托盘里的切换没成功。
    SwitchFailed { app: AppType, reason: String },
    /// 切换成功了，但这个应用的桌面端没跟上（Grok Build Desktop）。
    DesktopNotSynced { app: AppType, reason: String },
}

/// 对供应商列表排序：sort_index → created_at → name
fn sort_providers(providers: &indexmap::IndexMap<String, Provider>) -> Vec<(&String, &Provider)> {
    let mut sorted: Vec<_> = providers.iter().collect();
    sorted.sort_by(|(_, a), (_, b)| {
        match (a.sort_index, b.sort_index) {
            (Some(idx_a), Some(idx_b)) => return idx_a.cmp(&idx_b),
            (Some(_), None) => return std::cmp::Ordering::Less,
            (None, Some(_)) => return std::cmp::Ordering::Greater,
            _ => {}
        }

        match (a.created_at, b.created_at) {
            (Some(time_a), Some(time_b)) => return time_a.cmp(&time_b),
            (Some(_), None) => return std::cmp::Ordering::Greater,
            (None, Some(_)) => return std::cmp::Ordering::Less,
            _ => {}
        }

        a.name.cmp(&b.name)
    });
    sorted
}

#[derive(Debug, Default)]
struct ManagedAccountLabels {
    labels: HashMap<String, String>,
    default_id: Option<String>,
}

impl ManagedAccountLabels {
    fn from_parts((labels, default_id): (HashMap<String, String>, Option<String>)) -> Self {
        Self { labels, default_id }
    }

    /// 查显式绑定的账号；未显式绑定且允许回落时用默认账号。
    /// 显式绑定的账号不存在时不回落默认账号，避免错标成别人的账号。
    fn resolve(&self, bound_id: Option<&str>, allow_default: bool) -> Option<&str> {
        let target = match bound_id {
            Some(id) => Some(id),
            None if allow_default => self.default_id.as_deref(),
            None => None,
        }?;
        self.labels
            .get(target)
            .map(String::as_str)
            .map(str::trim)
            .filter(|label| !label.is_empty())
    }
}

#[derive(Debug, Default)]
struct TrayAccountLabels {
    claude: HashMap<String, String>,
    codex: ManagedAccountLabels,
    copilot: ManagedAccountLabels,
    xai: ManagedAccountLabels,
    /// 授权中心的 Antigravity 账号（内存里最后一次读到的账号表，不碰钥匙串）
    agy: HashMap<String, String>,
    workbuddy: HashSet<String>,
    codebuddy: HashSet<String>,
    stepcode: HashSet<String>,
}

impl TrayAccountLabels {
    fn contains(&self, app: &AppType, id: &str) -> bool {
        match app {
            AppType::Claude => self.claude.contains_key(id),
            AppType::Codex => self.codex.labels.contains_key(id),
            AppType::GrokBuild => self.xai.labels.contains_key(id),
            AppType::Agy => self.agy.contains_key(id),
            AppType::Copilot => self.copilot.labels.contains_key(id),
            AppType::WorkBuddy => self.workbuddy.contains(id),
            AppType::Codebuddy => self.codebuddy.contains(id),
            AppType::StepCode => self.stepcode.contains(id),
            _ => false,
        }
    }

    fn load_from_disk(data_dir: &std::path::Path) -> Self {
        Self {
            claude: crate::services::claude_account::labels_on_disk(data_dir),
            codex: ManagedAccountLabels::from_parts(
                crate::proxy::providers::codex_oauth_auth::labels_on_disk(data_dir),
            ),
            copilot: ManagedAccountLabels::from_parts(
                crate::proxy::providers::copilot_auth::labels_on_disk(data_dir),
            ),
            xai: ManagedAccountLabels::from_parts(
                crate::proxy::providers::xai_oauth_auth::labels_on_disk(data_dir),
            ),
            workbuddy: crate::services::workbuddy_account::account_ids_on_disk(data_dir),
            codebuddy: crate::services::codebuddy_account::account_ids_on_disk(data_dir),
            stepcode: crate::services::stepcode_account::account_ids_on_disk(data_dir),
            agy: crate::services::agy_account::last_known_status()
                .map(|status| {
                    status
                        .accounts
                        .iter()
                        .map(|account| (account.id.clone(), account.label()))
                        .collect()
                })
                .unwrap_or_default(),
        }
    }
}

/// Antigravity 官方卡绑定的授权中心账号；不能切号的平台上没有（同前端 `canSwitchAgyAccount`）。
fn agy_bound_account_id(provider: &Provider) -> Option<String> {
    crate::services::provider::agy_direct::bound_account_id(provider)
        .map(|id| id.trim().to_string())
        .filter(|_| crate::services::agy_account::keychain::supported())
}

fn trimmed_managed_account_id(provider: &Provider, auth_provider: &str) -> Option<String> {
    provider
        .meta
        .as_ref()
        .and_then(|meta| meta.managed_account_id_for(auth_provider))
        .map(|id| id.trim().to_string())
        .filter(|id| !id.is_empty())
}

fn is_copilot_proxy(app: &AppType, provider: &Provider) -> bool {
    if *app == AppType::Copilot {
        return false;
    }
    provider.is_github_copilot()
        || provider
            .meta
            .as_ref()
            .and_then(|meta| meta.usage_script.as_ref())
            .and_then(|script| script.template_type.as_deref())
            == Some(TEMPLATE_TYPE_GITHUB_COPILOT)
}

/// 绑定或默认使用的官方托管账号显示名（同主界面卡片副标题口径）。
fn provider_account_label(
    app: &AppType,
    provider: &Provider,
    accounts: &TrayAccountLabels,
) -> Option<String> {
    if let Some(id) = claude_bound_account_id(app, provider) {
        return accounts
            .claude
            .get(&id)
            .map(String::as_str)
            .map(str::trim)
            .filter(|label| !label.is_empty())
            .map(str::to_string);
    }
    if *app == AppType::Codex {
        // Codex 官方卡仅在显式绑定托管账号时显示该账号；未绑定的是 Codex CLI 原生登录，
        // 不能回落到授权中心默认账号（预设里 providerType 同样带 codex_oauth）。
        if let Some(id) = managed_codex_account_id(provider) {
            return accounts.codex.resolve(Some(&id), false).map(str::to_string);
        }
    } else if provider.is_codex_oauth() {
        let bound = trimmed_managed_account_id(provider, "codex_oauth");
        return accounts
            .codex
            .resolve(bound.as_deref(), true)
            .map(str::to_string);
    }
    if *app == AppType::GrokBuild {
        // Grok 官方卡只在绑了授权中心 xAI 账号时显示该账号；未绑定的跟随 Grok CLI 自己的登录，
        // 不回落授权中心默认账号（同前端 GrokBoundAccountLine）。
        if let Some(id) = crate::services::provider::grok_direct::bound_account(provider) {
            return accounts.xai.resolve(Some(&id), false).map(str::to_string);
        }
    }
    if *app == AppType::Agy {
        // 只在绑了号时显示该号；没绑的跟随 agy 当前登录，不猜是哪个号
        if let Some(id) = agy_bound_account_id(provider) {
            return accounts.agy.get(&id).cloned();
        }
    }
    if is_copilot_proxy(app, provider) {
        let bound = trimmed_managed_account_id(provider, "github_copilot");
        return accounts
            .copilot
            .resolve(bound.as_deref(), true)
            .map(str::to_string);
    }
    if provider.is_xai_oauth() {
        let bound = trimmed_managed_account_id(provider, "xai_oauth");
        return accounts
            .xai
            .resolve(bound.as_deref(), true)
            .map(str::to_string);
    }
    None
}

/// 副标题：备注 > 托管官方账号（同主界面卡片） > 官网域名。
fn provider_hint(
    app: &AppType,
    provider: &Provider,
    accounts: &TrayAccountLabels,
) -> Option<String> {
    if let Some(notes) = provider
        .notes
        .as_deref()
        .and_then(|notes| notes.lines().next())
        .map(str::trim)
        .filter(|notes| !notes.is_empty())
    {
        return Some(truncate_chars(notes, 24));
    }
    if let Some(label) = provider_account_label(app, provider, accounts) {
        return Some(label);
    }
    let url = provider.website_url.as_deref()?.trim();
    let host = url
        .split_once("://")
        .map_or(url, |(_, rest)| rest)
        .split(['/', '?', '#'])
        .next()?
        .trim();
    (!host.is_empty()).then(|| host.to_string())
}

/// 把「邮箱 · workspace 名称」形式的提示（`codex_oauth_auth::labels_on_disk`）拆开；
/// 其他提示（备注、网址、只有邮箱的账号）返回 `None`。
fn split_workspace<'a>(hint: &'a str, accounts: &TrayAccountLabels) -> Option<(&'a str, &'a str)> {
    let parts = hint.split_once(" · ")?;
    accounts
        .codex
        .labels
        .values()
        .any(|label| label.trim() == hint)
        .then_some(parts)
}

fn provider_entry(
    app: &AppType,
    provider: &Provider,
    accounts: &TrayAccountLabels,
) -> ProviderEntry {
    let mut hint = provider_hint(app, provider, accounts);
    let mut workspace = None;
    if let Some((email, name)) = hint
        .as_deref()
        .and_then(|hint| split_workspace(hint, accounts))
    {
        workspace = Some(name.to_string());
        // 卡片名里已经有邮箱时只补 workspace 名称（同主界面卡片副标题）
        if provider.name.contains(email) {
            hint = workspace.clone();
        }
    }
    ProviderEntry {
        id: provider.id.clone(),
        name: provider.name.clone(),
        hint,
        workspace,
        needs_routing: provider_needs_routing(app, provider),
        official: is_official_account(app, provider),
        blocked_from_routing: blocked_from_routing(app, provider),
        opens_app: provider_opens_app(app, provider),
    }
}

fn provider_opens_app(app: &AppType, provider: &Provider) -> bool {
    match app {
        AppType::Copilot => {
            provider.has_official_category()
                || !crate::copilot_config::is_byok_settings(&provider.settings_config)
        }
        AppType::WorkBuddy => crate::workbuddy_config::is_official_provider(provider),
        AppType::Codebuddy => crate::codebuddy_config::is_official_provider(provider),
        // Qoder 官方账号卡：换号要经授权中心，点了跳到应用页
        AppType::Qoder => crate::services::provider::qoder::is_official(provider),
        AppType::StepCode => crate::stepcode_config::is_official_provider(provider),
        _ => false,
    }
}

/// 累加式应用没有唯一「在用的那家」。
fn has_current_provider(app: &AppType) -> bool {
    !app.spec().additive
}

/// 累加式应用已写进配置的那几家，和主界面 `isInConfig` 同一口径（OMO / OMO Slim 看当前启用的
/// 那家）。读不到客户端配置时为 `None`，不让一份坏配置把整个托盘带崩。
fn added_provider_ids(
    db: &crate::database::Database,
    app: &AppType,
    rows: &indexmap::IndexMap<String, Provider>,
) -> Option<Vec<String>> {
    let live = match app {
        AppType::OpenCode => crate::opencode_config::get_providers().and_then(|providers| {
            let mut ids = Vec::new();
            for (id, provider) in rows {
                let added = match provider.category.as_deref() {
                    Some(category @ ("omo" | "omo-slim")) => {
                        db.is_omo_provider_current(app, id, category)?
                    }
                    _ => providers.contains_key(id),
                };
                if added {
                    ids.push(id.clone());
                }
            }
            Ok(ids)
        }),
        AppType::OpenClaw => crate::openclaw_config::get_providers()
            .map(|providers| providers.keys().cloned().collect()),
        AppType::Hermes => crate::hermes_config::get_providers()
            .map(|providers| providers.keys().cloned().collect()),
        AppType::Pi => crate::pi_config::read_pi_native_providers()
            .map(|providers| providers.keys().cloned().collect()),
        AppType::Omp => {
            crate::omp_config::get_providers().map(|providers| providers.keys().cloned().collect())
        }
        AppType::StepCode => crate::stepcode_config::get_providers()
            .map(|providers| providers.keys().cloned().collect()),
        AppType::ZCode => crate::zcode_config::get_providers()
            .map(|providers| providers.keys().cloned().collect()),
        // 两个版本共用卡片，按当前版本的 settings.json 现算
        AppType::Qoder => crate::qoder_models::providers(crate::qoder_config::current_edition())
            .map(|providers| providers.keys().cloned().collect()),
        // 两个版本共用卡片，按当前版本的 models.json 现算（官方登录卡不走 models.json）
        AppType::WorkBuddy => crate::workbuddy_config::get_providers().map(|providers| {
            rows.iter()
                .filter(|(id, provider)| {
                    !crate::workbuddy_config::is_official_provider(provider)
                        && providers.contains_key(*id)
                })
                .map(|(id, _)| id.clone())
                .collect()
        }),
        // 原生配置应用：标记跟着写入一起提交，不用读客户端文件。
        _ => Ok(rows
            .values()
            .filter(|provider| {
                provider
                    .meta
                    .as_ref()
                    .and_then(|meta| meta.live_config_managed)
                    == Some(true)
            })
            .map(|provider| provider.id.clone())
            .collect()),
    };
    match live {
        // 配置里可能有没导入的；官方登录卡不作为模型写入，也不计入已添加数量。
        Ok(ids) => Some(
            ids.into_iter()
                .filter(|id| {
                    rows.get(id)
                        .is_some_and(|row| !provider_opens_app(app, row))
                })
                .collect(),
        ),
        Err(e) => {
            // 每次悬停托盘都会读，不打 warn。
            log::debug!("[Tray] 读取{}配置失败: {e}", app.display_name());
            None
        }
    }
}

fn tray_mode(app_state: &AppState, app: &AppType) -> TrayMode {
    if app.spec().additive {
        return TrayMode::Additive;
    }
    if !crate::mode::current::is_proxy(app) {
        return TrayMode::Direct;
    }
    if crate::mode::stack::stack_mode_now(app) {
        return TrayMode::Stack;
    }
    let (_, auto_failover) = app_state.db.get_proxy_flags_sync(app);
    if auto_failover {
        TrayMode::Failover
    } else {
        TrayMode::Route
    }
}

fn collect_app_snapshot(
    app_state: &AppState,
    texts: &TrayTexts,
    settings: &crate::settings::AppSettings,
    app: &AppType,
    service_running: Option<bool>,
    profiles: &[crate::database::Profile],
    accounts: &TrayAccountLabels,
) -> Result<AppSnapshot, AppError> {
    // 读不出来的行不进托盘（没有能切换的内容），也不拖垮整个菜单。
    let rows = app_state.db.get_provider_rows(app)?.readable;
    // 另一个版本收录的 Qoder 账号卡不显示（同主界面）
    let mut rows = if *app == AppType::Qoder {
        crate::services::provider::qoder::without_hidden_accounts(rows)
    } else {
        rows
    };
    crate::services::provider::official_account_cards::retain_local_accounts(
        &mut rows,
        app,
        |id| accounts.contains(app, id),
    );
    let providers: Vec<ProviderEntry> = sort_providers(&rows)
        .into_iter()
        .map(|(_, provider)| provider_entry(app, provider, accounts))
        .collect();
    // 代理模式下是代理路由到的那家（含故障转移切过去的）。
    let current_id = if has_current_provider(app) {
        crate::mode::current::provider_for(
            &app_state.db,
            app,
            crate::mode::current::Purpose::InUse,
        )?
        .filter(|id| {
            let readable = rows.contains_key(id);
            if !readable {
                log::warn!(
                    "{} 正在用的 {id} 读不出来，托盘按没有当前供应商显示",
                    app.as_str()
                );
            }
            readable
        })
    } else {
        None
    };
    let mode = tray_mode(app_state, app);
    let added = if mode == TrayMode::Additive {
        added_provider_ids(&app_state.db, app, &rows)
    } else {
        None
    };

    let queue = if mode == TrayMode::Failover {
        app_state
            .db
            .get_failover_queue(app)?
            .into_iter()
            .map(|item| item.provider_id)
            .filter(|id| rows.contains_key(id))
            .collect()
    } else {
        Vec::new()
    };
    let stack_members = if mode == TrayMode::Stack {
        crate::mode::state::stack(
            &crate::live::engine::DeviceStore::for_device(),
            app.as_str(),
        )?
        .members
    } else {
        Vec::new()
    };

    let quota = current_id.as_deref().and_then(|id| {
        let provider = rows.get(id)?;
        usage_view(&app_state.usage_cache, texts, app, provider, id)
    });

    let profiles = crate::services::profile::ProfileScope::for_app(app)
        .filter(|_| settings.show_profile_switcher && !profiles.is_empty())
        .map(|scope| -> Result<ProfileSection, AppError> {
            Ok(ProfileSection {
                scope: scope.as_str(),
                items: profiles
                    .iter()
                    .map(|profile| (profile.id.clone(), profile.name.clone()))
                    .collect(),
                current: app_state
                    .db
                    .get_current_profile_id(scope.as_str())?
                    .filter(|id| !id.is_empty()),
            })
        })
        .transpose()?;

    let mut snapshot = AppSnapshot {
        app: app.clone(),
        mode,
        providers,
        current_id,
        queue,
        stack_members,
        added,
        quota,
        service_down: false,
        needs_attention: false,
        profiles,
    };
    snapshot.service_down = service_running == Some(false) && snapshot.uses_service();
    Ok(snapshot)
}

// ─── 问题区的状态 ─────────────────────────────────────────────────────────────

/// 启动流程（接上路由、拉起 Desktop 映射服务）走完之前不报「路由服务没在跑」：那时它本来就还没起来。
static STARTUP_SETTLED: AtomicBool = AtomicBool::new(false);
/// 启动时没能接上、已退回直连的应用（托盘自己留一份，界面照样取走它的那份）。
static ATTACH_FAILURES: Mutex<Vec<(AppType, bool)>> = Mutex::new(Vec::new());

/// 托盘里切换失败的应用。规格 5.5：处理掉才消失（同一应用之后切换成功、或打开过它的页面），
/// 不按时间过期。
struct SwitchFailure {
    app: AppType,
    reason: String,
    /// 应用本身切过去了，只是桌面端没跟上
    desktop_only: bool,
}

static SWITCH_FAILURES: Mutex<Vec<SwitchFailure>> = Mutex::new(Vec::new());
/// 上一次建菜单时菜单上会自己过时的那部分，悬停图标 / 路由服务启停时比一下，变了才重建。
static LAST_STATUS: LazyLock<Mutex<MenuStatus>> =
    LazyLock::new(|| Mutex::new(MenuStatus::default()));

/// 启动流程走完：记下启动时退回直连的应用，重建一次菜单。
pub fn mark_startup_settled(app: &tauri::AppHandle) {
    {
        let mut failures = ATTACH_FAILURES.lock_recover();
        for failure in crate::mode::controller::startup_attach_failures_snapshot() {
            if let Ok(app_type) = failure.app_type.parse::<AppType>() {
                if !failures.iter().any(|(existing, _)| *existing == app_type) {
                    failures.push((app_type, failure.stack));
                }
            }
        }
    }
    STARTUP_SETTLED.store(true, Ordering::Release);
    refresh_tray_menu(app);
}

/// 清掉某个应用的问题行，返回有没有清掉东西。
fn clear_app_problems(app: &AppType) -> bool {
    let mut attach = ATTACH_FAILURES.lock_recover();
    let mut switch = SWITCH_FAILURES.lock_recover();
    let before = attach.len() + switch.len();
    attach.retain(|(existing, _)| existing != app);
    switch.retain(|failure| failure.app != *app);
    attach.len() + switch.len() != before
}

/// 主界面打开了某个应用的页面：这个应用的问题行算处理过了（规格 5.5「打开过对应页面」）。
#[tauri::command]
pub fn tray_app_page_seen(app: tauri::AppHandle, app_type: String) {
    let Ok(app_type) = app_type.parse::<AppType>() else {
        return;
    };
    if clear_app_problems(&app_type) {
        schedule_tray_status_check(&app);
    }
}

fn record_switch_failure(app: &AppType, reason: String) {
    push_switch_failure(app, reason, false);
}

fn push_switch_failure(app: &AppType, reason: String, desktop_only: bool) {
    let mut failures = SWITCH_FAILURES.lock_recover();
    failures.retain(|failure| failure.app != *app);
    failures.push(SwitchFailure {
        app: app.clone(),
        reason,
        desktop_only,
    });
}

fn service_running(app_state: &AppState) -> Option<bool> {
    if !STARTUP_SETTLED.load(Ordering::Acquire) {
        return None;
    }
    app_state.proxy_service.running_now()
}

/// 问题列表。`modes` 是可见应用现在的模式（重新进入路由的应用不再报「退回直连」）。
fn collect_problems(
    service_down_port: Option<u16>,
    visible: &[(AppType, bool)],
) -> Vec<TrayProblem> {
    let mut problems = Vec::new();
    if let Some(port) = service_down_port {
        problems.push(TrayProblem::ServiceDown { port });
    }
    {
        let mut failures = ATTACH_FAILURES.lock_recover();
        // 已经重新进入路由 / 聚合的应用不再报。
        failures.retain(|(app, _)| {
            visible
                .iter()
                .find(|(visible_app, _)| visible_app == app)
                .is_none_or(|(_, direct)| *direct)
        });
        for (app, stack) in failures.iter() {
            if visible.iter().any(|(visible_app, _)| visible_app == app) {
                problems.push(TrayProblem::AttachFailed {
                    app: app.clone(),
                    stack: *stack,
                });
            }
        }
    }
    {
        let failures = SWITCH_FAILURES.lock_recover();
        for failure in failures.iter() {
            if visible.iter().any(|(app, _)| *app == failure.app) {
                let app = failure.app.clone();
                let reason = failure.reason.clone();
                problems.push(if failure.desktop_only {
                    TrayProblem::DesktopNotSynced { app, reason }
                } else {
                    TrayProblem::SwitchFailed { app, reason }
                });
            }
        }
    }
    problems
}

/// 受影响的应用行尾写「需要处理」（这时不写额度，保持短）。
fn mark_attention(snapshots: &mut [AppSnapshot], problems: &[TrayProblem]) {
    for snapshot in snapshots.iter_mut() {
        snapshot.needs_attention = snapshot.service_down
            || problems.iter().any(|problem| {
                matches!(problem, TrayProblem::AttachFailed { app, .. } if *app == snapshot.app)
            });
    }
}

// ─── 反馈行 ───────────────────────────────────────────────────────────────────

/// 反馈行显示多久（Linux 没有点击事件，只按时间）。
const FEEDBACK_TTL: std::time::Duration = std::time::Duration::from_secs(2 * 60);

/// 托盘里做完一个要重启才生效（或应用了项目）的操作后，下次打开菜单时最上面那行灰字。
/// 存结构不存文字：语言改了照样按新语言写。
#[derive(Debug, Clone, PartialEq)]
enum TrayFeedback {
    /// Codex / Gemini CLI / Grok Build / Antigravity 直连切换，或 Claude Desktop 切换。
    Switched { app: AppType, name: String },
    /// 聚合换默认：发布给客户端的模型列表跟着变。
    StackDefault { app: AppType, name: String },
    /// 应用项目：同时改了供应商、MCP、Skills、提示词。
    ProfileApplied { app: AppType, name: String },
    /// 累加式应用添加了一家。
    Added { app: AppType, name: String },
}

struct FeedbackRecord {
    feedback: TrayFeedback,
    at: std::time::Instant,
    /// 已经在打开的菜单里显示过一次（点过托盘图标）。
    seen: bool,
}

static FEEDBACK: Mutex<Option<FeedbackRecord>> = Mutex::new(None);

/// 切换成功后要不要说一句：客户端只在启动时读配置的才说；Claude Code 直连、路由 / 故障转移
/// 换一家立即生效，不说。Claude Desktop 换一家都要重启 Desktop（路由那家的模型列表写在配置
/// 里，聚合换默认也一样）。
fn switch_feedback(app: &AppType, mode: TrayMode, name: String) -> Option<TrayFeedback> {
    match mode {
        TrayMode::Additive => Some(TrayFeedback::Added {
            app: app.clone(),
            name,
        }),
        TrayMode::Direct | TrayMode::Route | TrayMode::Stack if *app == AppType::ClaudeDesktop => {
            Some(TrayFeedback::Switched {
                app: app.clone(),
                name,
            })
        }
        TrayMode::Direct
            if matches!(
                app,
                AppType::Codex | AppType::Gemini | AppType::GrokBuild | AppType::Agy
            ) =>
        {
            Some(TrayFeedback::Switched {
                app: app.clone(),
                name,
            })
        }
        TrayMode::Stack => Some(TrayFeedback::StackDefault {
            app: app.clone(),
            name,
        }),
        _ => None,
    }
}

/// 记下最近一次托盘操作的结果（覆盖上一条）。调用方随后会重建菜单。
fn record_feedback(app: &tauri::AppHandle, feedback: TrayFeedback) {
    *FEEDBACK.lock_recover() = Some(FeedbackRecord {
        feedback,
        at: std::time::Instant::now(),
        seen: false,
    });
    // Linux 没有悬停 / 点击事件，到点了自己重建一次把它拿掉。其它平台在悬停图标时就会重建，
    // 不在这里定时重建，免得把正开着的菜单关掉。
    #[cfg(target_os = "linux")]
    {
        let app = app.clone();
        std::thread::spawn(move || {
            std::thread::sleep(FEEDBACK_TTL + std::time::Duration::from_secs(1));
            refresh_tray_if_status_changed(&app);
        });
    }
    #[cfg(not(target_os = "linux"))]
    let _ = app;
}

/// 现在该显示的反馈：没过期、也还没在打开的菜单里显示过。
fn current_feedback() -> Option<TrayFeedback> {
    let mut record = FEEDBACK.lock_recover();
    if record
        .as_ref()
        .is_some_and(|r| r.seen || r.at.elapsed() >= FEEDBACK_TTL)
    {
        *record = None;
    }
    record.as_ref().map(|r| r.feedback.clone())
}

/// 托盘面板收起：面板里已经显示过反馈行了，下次弹出时不再显示。
pub fn mark_feedback_seen() {
    if let Some(record) = FEEDBACK.lock_recover().as_mut() {
        record.seen = true;
    }
}

fn feedback_text(texts: &TrayTexts, feedback: &TrayFeedback) -> String {
    let (template, app, name) = match feedback {
        TrayFeedback::Switched { app, name } => (texts.feedback_switched, app, name),
        TrayFeedback::StackDefault { app, name } => (texts.feedback_stack_default, app, name),
        TrayFeedback::ProfileApplied { app, name } => (texts.feedback_profile, app, name),
        TrayFeedback::Added { app, name } => (texts.feedback_added, app, name),
    };
    fill(
        template,
        &[
            ("app", app.display_name()),
            ("name", &truncate_chars(name, MAX_NAME_CHARS)),
        ],
    )
}

/// 菜单上会自己过时的那部分：问题区、反馈行、账号副标题、累加式配置、「退出」写不写后果。
#[derive(Debug, Clone, Default, PartialEq)]
struct MenuStatus {
    problems: Vec<TrayProblem>,
    feedback: Option<TrayFeedback>,
    routing_in_use: bool,
    /// 自动更新已下好、待安装的版本。
    update_ready: Option<String>,
    /// 授权中心切号或代理令牌失效也会改变副标题，不能只比较路由状态。
    provider_hints: Vec<(AppType, String, Option<String>)>,
    /// 客户端在外部添加 / 移除供应商或配置损坏时，原生菜单的勾选和可点击状态要更新。
    additive_membership: Vec<(AppType, Option<Vec<String>>)>,
}

// ─── 菜单模型（纯数据）────────────────────────────────────────────────────────

#[derive(Debug, Clone, PartialEq)]
enum TrayEntry {
    Item {
        id: String,
        text: String,
        enabled: bool,
    },
    Check {
        id: String,
        text: String,
        enabled: bool,
        checked: bool,
    },
    Submenu {
        id: String,
        text: String,
        /// 应用行：额度更新时按它就地改标题。
        app: Option<AppType>,
        children: Vec<TrayEntry>,
    },
    Separator,
}

impl TrayEntry {
    fn item(id: impl Into<String>, text: impl Into<String>) -> Self {
        Self::Item {
            id: id.into(),
            text: text.into(),
            enabled: true,
        }
    }

    fn label(id: impl Into<String>, text: impl Into<String>) -> Self {
        Self::Item {
            id: id.into(),
            text: text.into(),
            enabled: false,
        }
    }

    fn check(id: impl Into<String>, text: impl Into<String>, enabled: bool, checked: bool) -> Self {
        Self::Check {
            id: id.into(),
            text: text.into(),
            enabled,
            checked,
        }
    }
}

fn provider_id_for(app: &AppType, provider_id: &str) -> String {
    format!("prov:{}:{provider_id}", app.as_str())
}

fn problem_text(texts: &TrayTexts, problem: &TrayProblem) -> String {
    match problem {
        TrayProblem::ServiceDown { port } => {
            fill(texts.problem_service_down, &[("port", &port.to_string())])
        }
        TrayProblem::AttachFailed { app, stack } => fill(
            texts.problem_attach_failed,
            &[
                ("app", app.display_name()),
                (
                    "mode",
                    if *stack {
                        texts.mode_stack
                    } else {
                        texts.mode_route
                    },
                ),
            ],
        ),
        TrayProblem::SwitchFailed { app, reason } => fill(
            texts.problem_switch_failed,
            &[
                ("app", app.display_name()),
                ("reason", &truncate_chars(reason, MAX_REASON_CHARS)),
            ],
        ),
        TrayProblem::DesktopNotSynced { app, reason } => fill(
            texts.problem_desktop_not_synced,
            &[
                ("app", app.display_name()),
                ("reason", &truncate_chars(reason, MAX_REASON_CHARS)),
            ],
        ),
    }
}

/// 托盘 / 面板里「重启并更新」的事件 id。
const INSTALL_UPDATE_ID: &str = "app_update:install";
fn problem_id(problem: &TrayProblem) -> String {
    match problem {
        TrayProblem::ServiceDown { .. } => "nav:settings:routing".to_string(),
        TrayProblem::AttachFailed { app, .. } => format!("nav:app:{}:attach", app.as_str()),
        TrayProblem::SwitchFailed { app, .. } => format!("nav:app:{}:failed", app.as_str()),
        TrayProblem::DesktopNotSynced { app, .. } => format!("nav:app:{}:desktop", app.as_str()),
    }
}

/// 累加式应用行上写什么：已添加几家（或读不到配置）。
fn membership_summary(texts: &TrayTexts, snapshot: &AppSnapshot) -> Option<String> {
    match snapshot.mode {
        TrayMode::Additive => Some(match &snapshot.added {
            Some(added) => fill(texts.added_count, &[("count", &added.len().to_string())]),
            None => texts.additive_unavailable.to_string(),
        }),
        _ => None,
    }
}

/// 应用行标题：`<应用全称> · [模式词 · ]<在用供应商>[ · <额度>][ · 快用完][ · 需要处理]`；
/// 累加式应用是 `<应用全称> · <已添加几家>`。
fn app_row_title(texts: &TrayTexts, snapshot: &AppSnapshot) -> String {
    let mut parts: Vec<String> = vec![snapshot.app.display_name().to_string()];
    let current = snapshot.current();
    let mode_word = match snapshot.mode {
        TrayMode::Route | TrayMode::Failover => Some(texts.mode_route),
        TrayMode::Stack => Some(texts.mode_stack),
        TrayMode::Direct | TrayMode::Additive => None,
    };
    if let Some(word) = mode_word {
        parts.push(word.to_string());
    }
    parts.extend(membership_summary(texts, snapshot));
    if let Some(provider) = current {
        parts.push(truncate_chars(&provider.name, MAX_NAME_CHARS));
    }
    if let Some(workspace) = snapshot.current_workspace() {
        parts.push(truncate_chars(workspace, MAX_NAME_CHARS));
    }
    if snapshot.needs_attention {
        parts.push(texts.needs_attention.to_string());
    } else if let Some((quota, almost_out)) = snapshot.quota.as_ref().and_then(quota_title) {
        if !quota.is_empty() {
            parts.push(quota);
        }
        if almost_out {
            parts.push(texts.almost_out.to_string());
        }
    }
    parts.join(" · ")
}

/// 列出来的几家的显示名：截断，同名的补备注 / 网址，再不行补序号。
fn display_names(providers: &[&ProviderEntry]) -> Vec<String> {
    providers
        .iter()
        .enumerate()
        .map(|(index, provider)| {
            let name = truncate_chars(&provider.name, MAX_NAME_CHARS);
            let same: Vec<usize> = providers
                .iter()
                .enumerate()
                .filter(|(_, other)| other.name.trim() == provider.name.trim())
                .map(|(i, _)| i)
                .collect();
            if same.len() < 2 {
                return name;
            }
            match provider.hint.as_deref() {
                Some(hint) => format!("{name} · {hint}"),
                None => {
                    let ordinal = same.iter().position(|i| *i == index).unwrap_or(0) + 1;
                    format!("{name} #{ordinal}")
                }
            }
        })
        .collect()
}

fn provider_rows(texts: &TrayTexts, snapshot: &AppSnapshot) -> Vec<TrayEntry> {
    let app = &snapshot.app;
    let current = snapshot.current_id.as_deref();
    let is_current = |p: &ProviderEntry| current == Some(p.id.as_str());
    match snapshot.mode {
        TrayMode::Direct => {
            let listed: Vec<&ProviderEntry> = snapshot.providers.iter().collect();
            let names = display_names(&listed);
            listed
                .iter()
                .zip(names)
                .map(|(p, name)| {
                    if p.needs_routing {
                        // 直连下不能直接切：打开应用页，弹和主界面同一个「需要路由」对话框。
                        TrayEntry::item(
                            format!("nav:needs:{}:{}", app.as_str(), p.id),
                            format!("{name}{}", texts.needs_routing_suffix),
                        )
                    } else {
                        TrayEntry::check(provider_id_for(app, &p.id), name, true, is_current(p))
                    }
                })
                .collect()
        }
        TrayMode::Route => {
            let listed: Vec<&ProviderEntry> = snapshot.providers.iter().collect();
            let names = display_names(&listed);
            listed
                .iter()
                .zip(names)
                .map(|(p, name)| {
                    if p.blocked_from_routing {
                        TrayEntry::label(
                            format!("info:{}:blocked:{}", app.as_str(), p.id),
                            format!(
                                "{name}{}",
                                if p.official {
                                    texts.official_blocked_suffix
                                } else {
                                    texts.direct_only_suffix
                                }
                            ),
                        )
                    } else {
                        TrayEntry::check(provider_id_for(app, &p.id), name, true, is_current(p))
                    }
                })
                .collect()
        }
        TrayMode::Failover => {
            // 只读：只列队列，勾 = 现在路由到的那家；托盘不再悄悄关掉故障转移（#6022）。
            let listed: Vec<&ProviderEntry> = snapshot
                .queue
                .iter()
                .filter_map(|id| snapshot.providers.iter().find(|p| p.id == *id))
                .collect();
            let names = display_names(&listed);
            let mut rows = vec![TrayEntry::label(
                format!("info:{}:failover", app.as_str()),
                texts.failover_note,
            )];
            rows.extend(
                listed
                    .iter()
                    .zip(names)
                    .enumerate()
                    .map(|(index, (p, name))| {
                        TrayEntry::check(
                            provider_id_for(app, &p.id),
                            format!("{}. {name}", index + 1),
                            false,
                            is_current(p),
                        )
                    }),
            );
            rows
        }
        TrayMode::Stack => {
            // 只列名单里的成员和能做默认的官方卡（Codex 官方卡不能加入聚合，但能做默认）；点一家 = 设为默认。
            let listed: Vec<&ProviderEntry> = snapshot
                .providers
                .iter()
                .filter(|p| {
                    is_current(p)
                        || (!p.blocked_from_routing
                            && (snapshot.stack_members.contains(&p.id) || p.official))
                })
                .collect();
            let names = display_names(&listed);
            listed
                .iter()
                .zip(names)
                .map(|(p, name)| {
                    TrayEntry::check(provider_id_for(app, &p.id), name, true, is_current(p))
                })
                .collect()
        }
        TrayMode::Additive => {
            let listed: Vec<&ProviderEntry> = snapshot.providers.iter().collect();
            let names = display_names(&listed);
            listed
                .iter()
                .zip(names)
                .map(|(p, name)| match &snapshot.added {
                    _ if p.opens_app => {
                        TrayEntry::item(format!("nav:app:{}:card:{}", app.as_str(), p.id), name)
                    }
                    Some(added) => TrayEntry::check(
                        provider_id_for(app, &p.id),
                        name,
                        true,
                        added.contains(&p.id),
                    ),
                    // 不知道哪些已添加：同主界面读不到 Pi 配置时，一律不能改。
                    None => {
                        TrayEntry::label(format!("info:{}:blocked:{}", app.as_str(), p.id), name)
                    }
                })
                .collect()
        }
    }
}

/// 除了直连还有别的模式可选。没有路由模式的应用、或者路由功能关着时，写「直连」没有信息量。
fn has_modes(app: &AppType) -> bool {
    app.spec().route_mode && crate::scope::Feature::Routing.enabled()
}

fn app_children(
    texts: &TrayTexts,
    snapshot: &AppSnapshot,
    now: chrono::DateTime<chrono::Local>,
) -> Vec<TrayEntry> {
    let app = snapshot.app.as_str();
    let mut children = Vec::new();

    let header = match snapshot.mode {
        TrayMode::Direct if !has_modes(&snapshot.app) => None,
        TrayMode::Direct => Some(texts.header_direct.to_string()),
        TrayMode::Route => Some(texts.header_route.to_string()),
        TrayMode::Failover => Some(texts.header_failover.to_string()),
        // 聚合：标题写出默认那家（勾着的就是它）；还没有默认时退回泛称。
        TrayMode::Stack => Some(match snapshot.current() {
            Some(current) => fill(
                texts.header_stack_default,
                &[("name", &truncate_chars(&current.name, MAX_NAME_CHARS))],
            ),
            None => texts.header_stack.to_string(),
        }),
        TrayMode::Additive if snapshot.added.is_none() => {
            Some(texts.additive_unavailable.to_string())
        }
        TrayMode::Additive => Some(texts.header_additive.to_string()),
    };
    if let Some(header) = header {
        children.push(TrayEntry::label(format!("info:{app}:header"), header));
    }
    children.extend(provider_rows(texts, snapshot));

    // 额度说明行：可点（打开应用页），文字才是正常对比度。
    if let Some(note) = snapshot
        .quota
        .as_ref()
        .and_then(|quota| quota_note(texts, quota, now))
    {
        children.push(TrayEntry::item(format!("nav:app:{app}:quota"), note));
    }

    if let Some(profiles) = &snapshot.profiles {
        children.push(TrayEntry::Separator);
        children.push(TrayEntry::label(
            format!("info:{app}:projects"),
            texts.projects_label,
        ));
        children.push(TrayEntry::check(
            format!("profile_none_{}", profiles.scope),
            texts.no_project_label,
            true,
            profiles.current.is_none(),
        ));
        for (id, name) in &profiles.items {
            children.push(TrayEntry::check(
                format!("profile_{}_{id}", profiles.scope),
                truncate_chars(name, MAX_NAME_CHARS),
                true,
                profiles.current.as_deref() == Some(id.as_str()),
            ));
        }
    }

    children.push(TrayEntry::Separator);
    children.push(TrayEntry::item(
        format!("nav:app:{app}"),
        fill(texts.open_app_page, &[("app", snapshot.app.display_name())]),
    ));
    children
}

fn app_entry(
    texts: &TrayTexts,
    snapshot: &AppSnapshot,
    now: chrono::DateTime<chrono::Local>,
) -> TrayEntry {
    let app = snapshot.app.as_str();
    if snapshot.providers.is_empty() {
        return TrayEntry::item(
            format!("nav:add:{app}"),
            format!("{} · {}", snapshot.app.display_name(), texts.add_provider),
        );
    }
    TrayEntry::Submenu {
        id: format!("submenu_{app}"),
        text: app_row_title(texts, snapshot),
        app: Some(snapshot.app.clone()),
        children: app_children(texts, snapshot, now),
    }
}

// GNOME 的 AppIndicator 菜单过高会裁掉底部的「退出」。只给已配置的应用
// 留直达入口，其余操作交给可滚动的快捷面板。
const DIRECT_APP_LIMIT: usize = 8;
const MORE_APPS_ID: &str = "panel:more";
const ADD_PROVIDER_ID: &str = "panel:add";

fn build_menu_model(
    texts: &TrayTexts,
    status: &MenuStatus,
    apps: &[AppSnapshot],
    lightweight: bool,
    now: chrono::DateTime<chrono::Local>,
) -> Vec<TrayEntry> {
    let mut menu = Vec::new();
    let problems = &status.problems;

    if !problems.is_empty() {
        for problem in problems.iter().take(MAX_PROBLEM_ROWS) {
            menu.push(TrayEntry::item(
                problem_id(problem),
                problem_text(texts, problem),
            ));
        }
        if problems.len() > MAX_PROBLEM_ROWS {
            let count = (problems.len() - MAX_PROBLEM_ROWS).to_string();
            menu.push(TrayEntry::item(
                "nav:main",
                fill(texts.problem_more, &[("count", &count)]),
            ));
        }
    }
    // 反馈行：灰字、不可点，只说一句结果（文案同主界面 toast）。
    if let Some(feedback) = &status.feedback {
        menu.push(TrayEntry::label(
            "info:feedback",
            feedback_text(texts, feedback),
        ));
    }
    if !problems.is_empty() || status.feedback.is_some() {
        menu.push(TrayEntry::Separator);
    }

    // 窗口找不回来时托盘是唯一入口，「打开 CC Switch」一直放在最上面。
    menu.push(TrayEntry::item("show_main", texts.show_main));
    if let Some(version) = &status.update_ready {
        menu.push(TrayEntry::item(
            INSTALL_UPDATE_ID,
            fill(texts.install_update, &[("version", version)]),
        ));
    }
    menu.push(TrayEntry::Separator);

    if cfg!(target_os = "linux") {
        let mut configured = 0;
        for app in apps.iter().filter(|app| !app.providers.is_empty()) {
            if configured < DIRECT_APP_LIMIT {
                menu.push(app_entry(texts, app, now));
            }
            configured += 1;
        }
        if configured > DIRECT_APP_LIMIT {
            menu.push(TrayEntry::item(MORE_APPS_ID, texts.more_apps));
        }
        if configured > 0 {
            menu.push(TrayEntry::Separator);
        }
        if configured < apps.len() {
            menu.push(TrayEntry::item(ADD_PROVIDER_ID, texts.add_provider));
            menu.push(TrayEntry::Separator);
        }
    } else if !apps.is_empty() {
        menu.extend(apps.iter().map(|snapshot| app_entry(texts, snapshot, now)));
        menu.push(TrayEntry::Separator);
    }

    menu.push(TrayEntry::check(
        "lightweight_mode",
        texts.lightweight_mode,
        true,
        lightweight,
    ));
    menu.push(TrayEntry::Separator);
    menu.push(TrayEntry::item("open_website", texts.open_website));
    // 不换成系统自带的 quit：它不经过 app.exit(0) 的退出流程，客户端指回直连、停服务只能在
    // RunEvent::Exit 里限时补做（见 lib.rs 的 cleanup_before_system_exit）。
    // 有应用在用路由服务时把这个后果写在「退出」上（后果不进说明，写在按钮文字里）。
    menu.push(TrayEntry::item(
        "quit",
        if status.routing_in_use {
            texts.quit_stops_routing
        } else {
            texts.quit
        },
    ));
    menu
}

// ─── 读状态 → 模型 ─────────────────────────────────────────────────────────────

struct TrayModel {
    entries: Vec<TrayEntry>,
    status: MenuStatus,
}

fn collect_snapshots(
    app_state: &AppState,
    texts: &TrayTexts,
) -> Result<(Vec<AppSnapshot>, Vec<TrayProblem>), AppError> {
    let settings = crate::settings::get_settings();
    let running = service_running(app_state);
    let profiles = if settings.show_profile_switcher {
        app_state.db.get_all_profiles()?
    } else {
        Vec::new()
    };

    let accounts = TrayAccountLabels::load_from_disk(&crate::config::get_app_config_dir());
    let mut snapshots = Vec::new();
    for app in &shown_tray_apps(&settings) {
        snapshots.push(collect_app_snapshot(
            app_state, texts, &settings, app, running, &profiles, &accounts,
        )?);
    }

    let port = snapshots
        .iter()
        .any(|snapshot| snapshot.service_down)
        .then(|| app_state.db.get_proxy_client_endpoint_sync().1);
    let visible: Vec<(AppType, bool)> = snapshots
        .iter()
        .map(|snapshot| (snapshot.app.clone(), snapshot.mode == TrayMode::Direct))
        .collect();
    let problems = collect_problems(port, &visible);
    mark_attention(&mut snapshots, &problems);
    Ok((snapshots, problems))
}

fn collect_status(
    app_state: &AppState,
    texts: &TrayTexts,
) -> Result<(Vec<AppSnapshot>, MenuStatus), AppError> {
    let (snapshots, problems) = collect_snapshots(app_state, texts)?;
    let status = MenuStatus {
        problems,
        feedback: current_feedback(),
        routing_in_use: routing_in_use(app_state),
        update_ready: crate::app_update::ready().map(|ready| ready.version),
        provider_hints: snapshots
            .iter()
            .flat_map(|snapshot| {
                snapshot.providers.iter().map(|provider| {
                    (
                        snapshot.app.clone(),
                        provider.id.clone(),
                        provider.hint.clone(),
                    )
                })
            })
            .collect(),
        additive_membership: snapshots
            .iter()
            .filter(|snapshot| snapshot.mode == TrayMode::Additive)
            .map(|snapshot| (snapshot.app.clone(), snapshot.added.clone()))
            .collect(),
    };
    Ok((snapshots, status))
}

fn collect_model(app_state: &AppState, texts: &TrayTexts) -> Result<TrayModel, AppError> {
    let (snapshots, status) = collect_status(app_state, texts)?;
    let entries = build_menu_model(
        texts,
        &status,
        &snapshots,
        crate::lightweight::is_lightweight_mode(),
        chrono::Local::now(),
    );
    Ok(TrayModel { entries, status })
}

/// 退出会让它们断开的情况：路由服务在跑，且有应用在路由 / 聚合模式（含 Claude Desktop；和
/// `controller::stop_server_if_unused` 的「在用」同一口径，隐藏的应用也算）。
pub(crate) fn routing_in_use(app_state: &AppState) -> bool {
    app_state.proxy_service.running_now() == Some(true) && crate::mode::current::any_proxy()
}

// ─── 模型 → 托盘面板 ───────────────────────────────────────────────────────────

/// 托盘面板（`tray_panel`）要的数据。文字都在这里按托盘语言写好；每一行带原生菜单的事件 id，
/// 点击回到 `handle_tray_menu_event`，行为和原生菜单一致。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PanelModel {
    /// 自动更新已下好新版本：点了重启安装。
    pub update: Option<PanelLink>,
    pub problems: Vec<PanelLink>,
    pub feedback: Option<String>,
    pub apps: Vec<PanelApp>,
    pub lightweight: bool,
    /// 有应用在用路由服务时「退出」的后果，写在退出按钮的提示里。
    pub quit_hint: Option<String>,
    /// 用量统计功能开着（设置 → 通用）。关着时面板不显示「用量」页。
    pub usage_enabled: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PanelLink {
    pub id: String,
    pub text: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PanelApp {
    pub app: String,
    pub name: &'static str,
    /// 在用那家的名字。
    pub current: Option<String>,
    /// 同名的卡里在用的是哪个 ChatGPT workspace。
    pub current_workspace: Option<String>,
    /// 直连 / 路由 / 聚合；累加式应用写已添加几家，没有路由模式的应用为空串。
    pub mode: String,
    /// 同一模式的机器可读值（`direct` / `route` / `stack`），面板按它给模式名上主题色。
    pub mode_kind: &'static str,
    /// 子面板标题下的说明（「路由 · 故障转移开启中」等）。
    pub header: Option<String>,
    /// 勾着的那行写什么；为空时写「使用中」。
    pub checked_text: Option<&'static str>,
    pub attention: Option<&'static str>,
    pub quota: Option<PanelQuota>,
    /// 还没有供应商：点这一行去添加。
    pub add_id: Option<String>,
    pub add_text: String,
    pub rows: Vec<PanelRow>,
}

/// 应用行下面的额度：每档一行（文字照托盘菜单），加一条说明（没查到的原因 / 快用完时何时重置）。
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PanelQuota {
    pub lines: Vec<PanelQuotaLine>,
    /// 没查到时的原因（每档的重置时间写在各自的行上，不再写进说明）。
    pub note: Option<String>,
    /// ChatGPT 订阅（Codex）可用的额度重置次数；没有这项数据时为空。
    pub reset_credits: Option<usize>,
    /// 百分比是否按「已用」展示（同设置 `quota_shows_used`）。
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub shows_used: bool,
    /// 是否隐藏时间进度提示（同设置 `show_quota_pace == false`）；默认显示时不序列化。
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub hide_pace: bool,
    /// 这份额度快照的查询时间戳（Unix 毫秒），前端用它固定已过时间避免旧数据漂移。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub queried_at: Option<i64>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PanelQuotaLine {
    pub text: String,
    /// 托盘面板专用的紧凑短档名（如 `5h`、`7d`、`30d`、`Gemini`、`Claude`）。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub short_label: Option<String>,
    /// 剩余百分比（0–100）；余额这种没有总额的为空，不画进度条。
    pub left: Option<f64>,
    pub warn: bool,
    /// 这一档什么时候重置（ISO 8601），前端按本地时间写。
    pub resets_at: Option<String>,
    /// 这一档的周期总秒数（供前端绘制时间进度闸刀）；非周期档位为空。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub window_seconds: Option<u64>,
    /// `text` 里要突出的数值（余额金额，含 0 / 欠费；以及未预警时的 Key 限额金额）；其余为空。
    pub emphasis: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PanelRow {
    /// `provider` / `check` / `item` / `label` / `separator`
    pub kind: &'static str,
    pub id: String,
    pub text: String,
    pub enabled: bool,
    pub checked: bool,
    pub provider: Option<PanelProvider>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PanelProvider {
    pub name: String,
    pub hint: Option<String>,
    pub workspace: Option<String>,
    pub icon: Option<String>,
    pub icon_color: Option<String>,
    pub quota: Option<PanelQuota>,
}

fn panel_quota(
    texts: &TrayTexts,
    view: &QuotaView,
    now: chrono::DateTime<chrono::Local>,
) -> PanelQuota {
    match view {
        QuotaView::Lines {
            lines,
            queried_at,
            reset_credits,
        } => PanelQuota {
            lines: lines
                .iter()
                .map(|line| PanelQuotaLine {
                    text: line.text.clone(),
                    short_label: line.short_label.map(str::to_string),
                    left: line.left.map(|left| left.clamp(0.0, 100.0)),
                    warn: line.warn,
                    resets_at: line.resets_at.clone(),
                    window_seconds: line.window_seconds,
                    emphasis: line.emphasis.clone(),
                })
                .collect(),
            note: None,
            reset_credits: *reset_credits,
            shows_used: texts.quota_used,
            hide_pace: !texts.show_quota_pace,
            queried_at: *queried_at,
        },
        QuotaView::Failed(_) => PanelQuota {
            lines: Vec::new(),
            note: quota_note(texts, view, now),
            reset_credits: None,
            shows_used: texts.quota_used,
            hide_pace: !texts.show_quota_pace,
            queried_at: None,
        },
    }
}

/// 菜单 id 里带的供应商 id：`prov:<应用>:<id>`、`nav:needs:<应用>:<id>`、`info:<应用>:blocked:<id>`、
/// `nav:app:<应用>:card:<id>`。
fn row_provider_id<'a>(id: &'a str, app: &str) -> Option<&'a str> {
    id.strip_prefix(&format!("prov:{app}:"))
        .or_else(|| id.strip_prefix(&format!("nav:needs:{app}:")))
        .or_else(|| id.strip_prefix(&format!("info:{app}:blocked:")))
        .or_else(|| id.strip_prefix(&format!("nav:app:{app}:card:")))
        .filter(|id| !id.is_empty())
}

fn panel_rows(
    usage_cache: &UsageCache,
    texts: &TrayTexts,
    snapshot: &AppSnapshot,
    rows: &indexmap::IndexMap<String, Provider>,
    now: chrono::DateTime<chrono::Local>,
) -> (Option<String>, Vec<PanelRow>) {
    let app = snapshot.app.as_str();
    let header_id = format!("info:{app}:header");
    let children = app_children(texts, snapshot, now);
    let mut header = None;
    let rows = children
        .into_iter()
        .filter_map(|entry| {
            let (id, text, enabled, checked) = match entry {
                TrayEntry::Separator => {
                    return Some(PanelRow {
                        kind: "separator",
                        id: String::new(),
                        text: String::new(),
                        enabled: false,
                        checked: false,
                        provider: None,
                    })
                }
                TrayEntry::Submenu { .. } => return None,
                TrayEntry::Item { id, text, enabled } => (id, text, enabled, false),
                TrayEntry::Check {
                    id,
                    text,
                    enabled,
                    checked,
                } => (id, text, enabled, checked),
            };
            if id == header_id {
                header = Some(text);
                return None;
            }
            let provider = row_provider_id(&id, app).and_then(|provider_id| {
                let provider = rows.get(provider_id)?;
                let source = tray_usage_source(&snapshot.app, provider);
                let entry = snapshot
                    .providers
                    .iter()
                    .find(|entry| entry.id == provider_id);
                Some(PanelProvider {
                    name: provider.name.clone(),
                    hint: entry.and_then(|entry| entry.hint.clone()),
                    workspace: entry.and_then(|entry| entry.workspace.clone()),
                    icon: provider.icon.clone(),
                    icon_color: provider.icon_color.clone(),
                    quota: cached_usage_view(
                        usage_cache,
                        texts,
                        &snapshot.app,
                        provider_id,
                        source.as_ref(),
                    )
                    .map(|view| panel_quota(texts, &view, now)),
                })
            });
            let kind = if provider.is_some() {
                "provider"
            } else if id.starts_with("profile_") {
                "check"
            } else if enabled {
                "item"
            } else {
                "label"
            };
            Some(PanelRow {
                kind,
                id,
                text,
                enabled,
                checked,
                provider,
            })
        })
        .collect();
    (header, rows)
}

pub(crate) fn collect_panel_model(app_state: &AppState) -> Result<PanelModel, AppError> {
    let texts = TrayTexts::current();
    let (snapshots, status) = collect_status(app_state, &texts)?;
    let now = chrono::Local::now();

    let mut apps = Vec::with_capacity(snapshots.len());
    for snapshot in &snapshots {
        let app = snapshot.app.as_str();
        let providers = app_state.db.get_provider_rows(&snapshot.app)?.readable;
        let (header, rows) = panel_rows(&app_state.usage_cache, &texts, snapshot, &providers, now);
        let quota = snapshot
            .quota
            .as_ref()
            .map(|view| panel_quota(&texts, view, now));
        apps.push(PanelApp {
            app: app.to_string(),
            name: snapshot.app.display_name(),
            current: snapshot.current().map(|p| p.name.clone()),
            current_workspace: snapshot.current_workspace().map(str::to_string),
            mode: membership_summary(&texts, snapshot).unwrap_or_else(|| {
                match snapshot.mode {
                    TrayMode::Direct if !has_modes(&snapshot.app) => "",
                    TrayMode::Route | TrayMode::Failover => texts.mode_route,
                    TrayMode::Stack => texts.mode_stack,
                    _ => texts.header_direct,
                }
                .to_string()
            }),
            mode_kind: match snapshot.mode {
                TrayMode::Direct | TrayMode::Additive => "direct",
                TrayMode::Route | TrayMode::Failover => "route",
                TrayMode::Stack => "stack",
            },
            header,
            checked_text: (snapshot.mode == TrayMode::Additive).then_some(texts.added_label),
            attention: snapshot.needs_attention.then_some(texts.needs_attention),
            quota,
            add_id: snapshot
                .providers
                .is_empty()
                .then(|| format!("nav:add:{app}")),
            add_text: texts.add_provider.to_string(),
            rows,
        });
    }

    Ok(PanelModel {
        update: status.update_ready.as_ref().map(|version| PanelLink {
            id: INSTALL_UPDATE_ID.to_string(),
            text: fill(texts.install_update, &[("version", version)]),
        }),
        problems: status
            .problems
            .iter()
            .map(|problem| PanelLink {
                id: problem_id(problem),
                text: problem_text(&texts, problem),
            })
            .collect(),
        feedback: status
            .feedback
            .as_ref()
            .map(|feedback| feedback_text(&texts, feedback)),
        apps,
        lightweight: crate::lightweight::is_lightweight_mode(),
        quit_hint: status
            .routing_in_use
            .then(|| texts.quit_stops_routing.to_string()),
        usage_enabled: crate::scope::Feature::Usage.enabled(),
    })
}

// ─── 模型 → Tauri 菜单 ─────────────────────────────────────────────────────────

fn menu_error(e: impl std::fmt::Display) -> AppError {
    AppError::Message(format!("创建托盘菜单失败: {e}"))
}

fn attach_entry(
    app: &tauri::AppHandle,
    entry: &TrayEntry,
    handles: &mut HashMap<AppType, Submenu<tauri::Wry>>,
) -> Result<Option<MenuItemKind<tauri::Wry>>, AppError> {
    Ok(Some(match entry {
        TrayEntry::Separator => return Ok(None),
        TrayEntry::Item { id, text, enabled } => MenuItemKind::MenuItem(
            MenuItem::with_id(app, id.as_str(), text, *enabled, None::<&str>)
                .map_err(menu_error)?,
        ),
        TrayEntry::Check {
            id,
            text,
            enabled,
            checked,
        } => MenuItemKind::Check(
            CheckMenuItem::with_id(app, id.as_str(), text, *enabled, *checked, None::<&str>)
                .map_err(menu_error)?,
        ),
        TrayEntry::Submenu {
            id,
            text,
            app: app_type,
            children,
        } => {
            let mut builder = SubmenuBuilder::with_id(app, id.as_str(), text);
            for child in children {
                builder = match attach_entry(app, child, handles)? {
                    Some(item) => builder.item(&item),
                    None => builder.separator(),
                };
            }
            let submenu = builder.build().map_err(menu_error)?;
            if let Some(app_type) = app_type {
                handles.insert(app_type.clone(), submenu.clone());
            }
            MenuItemKind::Submenu(submenu)
        }
    }))
}

/// 创建动态托盘菜单
pub fn create_tray_menu(
    app: &tauri::AppHandle,
    app_state: &AppState,
) -> Result<Menu<tauri::Wry>, AppError> {
    let texts = TrayTexts::current();
    let model = collect_model(app_state, &texts)?;

    let mut handles = HashMap::new();
    let mut builder = MenuBuilder::new(app);
    // Linux 点图标只能出原生菜单，最上面放一项打开托盘面板。
    #[cfg(target_os = "linux")]
    {
        let texts = crate::tray_panel::PanelTexts::current();
        let item = MenuItem::with_id(
            app,
            crate::tray_panel::OPEN_PANEL_ID,
            texts.open_panel,
            true,
            None::<&str>,
        )
        .map_err(menu_error)?;
        builder = builder.item(&item).separator();
    }
    for entry in &model.entries {
        builder = match attach_entry(app, entry, &mut handles)? {
            Some(item) => builder.item(&item),
            None => builder.separator(),
        };
    }
    let menu = builder.build().map_err(menu_error)?;
    #[cfg(target_os = "windows")]
    crate::tray_compat::remember_native_menu(&menu);

    *TRAY_SECTION_SUBMENUS.lock_recover() = handles;
    update_problem_indicator(app, &texts, &model.status.problems);
    *LAST_STATUS.lock_recover() = model.status;
    Ok(menu)
}

/// 不挂原生菜单的平台（点图标出托盘面板）：只更新图标圆点、悬停提示和状态记账。
pub fn sync_tray_status(app: &tauri::AppHandle, app_state: &AppState) -> Result<(), AppError> {
    let texts = TrayTexts::current();
    let (_, status) = collect_status(app_state, &texts)?;
    update_problem_indicator(app, &texts, &status.problems);
    *LAST_STATUS.lock_recover() = status;
    Ok(())
}

// ─── 图标圆点和悬停提示 ───────────────────────────────────────────────────────

/// 悬停提示最多几个字（Windows 的提示缓冲区是 128 个 UTF-16 单元，超了会被截掉结尾的 0）。
const MAX_TOOLTIP_CHARS: usize = 100;
/// 圆点颜色（彩色图标用，同画板 `--sys-dot`）。
const PROBLEM_DOT_RGB: [u8; 3] = [0xF7, 0x63, 0x0C];
/// 圆点半径、连同外圈透明边的半径（占图标边长的比例，照画板 24px 图标上 3.3 / 5.1 的圆）。
const DOT_RADIUS: f32 = 0.15;
const DOT_RING_RADIUS: f32 = 0.21;

/// 托盘平时的图标和它是不是 macOS 模板图：macOS 用单色模板图（跟随菜单栏深浅色），读不到时
/// 和其它平台一样用应用图标。读一次缓存起来，出问题 / 恢复时在它上面加减圆点。
pub fn base_tray_icon(app: &tauri::AppHandle) -> Option<(Image<'static>, bool)> {
    static BASE: OnceLock<Option<(Image<'static>, bool)>> = OnceLock::new();
    BASE.get_or_init(|| {
        #[cfg(target_os = "macos")]
        {
            const ICON_BYTES: &[u8] =
                include_bytes!("../icons/tray/macos/statusbar_template_3x.png");
            match Image::from_bytes(ICON_BYTES) {
                Ok(icon) => return Some((icon, true)),
                Err(err) => {
                    log::warn!("Failed to load macOS tray icon: {err}");
                    log::warn!("Falling back to default window icon for tray");
                }
            }
        }
        match app.default_window_icon() {
            Some(icon) => Some((icon.clone().to_owned(), false)),
            None => {
                log::warn!("Failed to get default window icon for tray");
                None
            }
        }
    })
    .clone()
}

/// 出问题时的图标：右下角一个实心圆点，圆点外挖一圈透明边和图形隔开。模板图只看不透明度，
/// 圆点画成黑色、由系统按菜单栏深浅色着色（单色，靠形状区分）；彩色图画橙点。
fn icon_with_problem_dot(icon: &Image<'_>, template: bool) -> Image<'static> {
    let (width, height) = (icon.width(), icon.height());
    let mut rgba = icon.rgba().to_vec();
    if width == 0 || height == 0 || rgba.len() != (width as usize) * (height as usize) * 4 {
        return Image::new_owned(rgba, width, height);
    }
    let size = width.min(height) as f32;
    let dot_radius = size * DOT_RADIUS;
    let ring_radius = size * DOT_RING_RADIUS;
    let (cx, cy) = (width as f32 - ring_radius, height as f32 - ring_radius);
    let color = if template { [0, 0, 0] } else { PROBLEM_DOT_RGB };
    let x0 = (cx - ring_radius - 1.0).max(0.0) as u32;
    let y0 = (cy - ring_radius - 1.0).max(0.0) as u32;
    for y in y0..height {
        for x in x0..width {
            let (dx, dy) = (x as f32 + 0.5 - cx, y as f32 + 0.5 - cy);
            let distance = (dx * dx + dy * dy).sqrt();
            // 边缘各留半个像素做抗锯齿。
            let cut = (ring_radius + 0.5 - distance).clamp(0.0, 1.0);
            if cut <= 0.0 {
                continue;
            }
            let i = ((y * width + x) * 4) as usize;
            let fill = (dot_radius + 0.5 - distance).clamp(0.0, 1.0);
            if fill > 0.0 {
                // 圆点（含边缘）整个落在透明圈里，底下原本的像素已经挖掉了。
                rgba[i..i + 3].copy_from_slice(&color);
                rgba[i + 3] = (255.0 * fill).round() as u8;
            } else {
                rgba[i + 3] = (f32::from(rgba[i + 3]) * (1.0 - cut)).round() as u8;
            }
        }
    }
    Image::new_owned(rgba, width, height)
}

/// 托盘图标要不要设悬停提示。macOS 不设：提示框有时会卡在屏幕上，鼠标移开也不收起，之后还会
/// 出现在鼠标停留的别处，只有退出应用才消失。macOS 上出问题时照样有图标圆点，点开面板能看到问题区。
pub const TRAY_TOOLTIP_ENABLED: bool = cfg!(not(target_os = "macos"));

/// 托盘默认悬停提示（构建托盘时已设置；无问题时与之相同，启动首轮无需再调 `set_tooltip`）。
pub const DEFAULT_TRAY_TOOLTIP: &str = "CC Switch";

/// 悬停提示：平时 `CC Switch`，出问题时 `CC Switch · 需要处理：<问题区第一条>`。额度不算问题。
fn tray_tooltip(texts: &TrayTexts, problems: &[TrayProblem]) -> String {
    match problems.first() {
        None => DEFAULT_TRAY_TOOLTIP.to_string(),
        Some(problem) => truncate_chars(
            &fill(
                texts.tooltip_problem,
                &[("problem", &problem_text(texts, problem))],
            ),
            MAX_TOOLTIP_CHARS,
        ),
    }
}

/// 现在托盘上的（有没有圆点，悬停提示）；`None` = 托盘图标还是建图标时的样子（无圆点、默认提示）。
static APPLIED_INDICATOR: Mutex<Option<(bool, String)>> = Mutex::new(None);

fn plan_indicator_update(
    applied: &mut Option<(bool, String)>,
    has_dot: bool,
    tooltip: String,
    tooltip_enabled: bool,
) -> (bool, bool) {
    let (prev_dot, prev_tip) = match applied.as_ref() {
        Some((dot, tip)) => (*dot, tip.as_str()),
        None => (
            false,
            if tooltip_enabled {
                DEFAULT_TRAY_TOOLTIP
            } else {
                ""
            },
        ),
    };
    if applied.is_some() && prev_dot == has_dot && prev_tip == tooltip {
        return (false, false);
    }
    let icon_changed = prev_dot != has_dot;
    let tooltip_changed = tooltip_enabled && prev_tip != tooltip;
    *applied = Some((has_dot, tooltip));
    (icon_changed, tooltip_changed)
}

/// 问题区有内容时托盘图标加圆点、悬停提示写第一条问题（macOS 不设提示，见
/// `TRAY_TOOLTIP_ENABLED`）；问题都消失后换回原图标和提示。只在变了时才动（Linux 每次换图标
/// 都要写临时文件）。
fn update_problem_indicator(app: &tauri::AppHandle, texts: &TrayTexts, problems: &[TrayProblem]) {
    // 启动时第一次建菜单那会儿托盘图标还没建，等下一次重建。
    let Some(tray) = app.tray_by_id(TRAY_ID) else {
        return;
    };
    let has_dot = !problems.is_empty();
    let tooltip = if TRAY_TOOLTIP_ENABLED {
        tray_tooltip(texts, problems)
    } else {
        String::new()
    };
    // 只在锁里比对和记账：换图标要回主线程执行，不能拿着锁等。
    let (icon_changed, tooltip_changed) = {
        let mut applied = APPLIED_INDICATOR.lock_recover();
        plan_indicator_update(&mut applied, has_dot, tooltip.clone(), TRAY_TOOLTIP_ENABLED)
    };
    if !icon_changed && !tooltip_changed {
        return;
    }
    if icon_changed {
        if let Some((base, template)) = base_tray_icon(app) {
            let icon = if has_dot {
                icon_with_problem_dot(&base, template)
            } else {
                base
            };
            if let Err(e) = tray.set_icon(Some(icon)) {
                log::warn!("[Tray] 更新托盘图标失败: {e}");
            }
            // macOS 上 set_icon 会把模板标记清掉，要再设一次，否则深色菜单栏里是黑图标。
            if template {
                if let Err(e) = tray.set_icon_as_template(true) {
                    log::warn!("[Tray] 恢复模板图标标记失败: {e}");
                }
            }
        }
    }
    // Linux（AppIndicator）不显示悬停提示，设了也无害。
    if tooltip_changed {
        if let Err(e) = tray.set_tooltip(Some(&tooltip)) {
            log::warn!("[Tray] 更新托盘悬停提示失败: {e}");
        }
    }
}

/// 就地更新各应用行的标题（额度变化时走这条），避免 `set_menu` 关掉用户正开着的菜单。
/// 句柄由上一次 `create_tray_menu` 填充；为空（从未构建过菜单）时无事发生。
fn update_tray_usage_labels(app: &tauri::AppHandle) {
    // Linux（AppIndicator）上 `Submenu::set_text` 不稳，标题会变空（#3385）：一律整菜单重建。
    #[cfg(target_os = "linux")]
    {
        refresh_tray_menu(app);
    }
    #[cfg(not(target_os = "linux"))]
    {
        crate::tray_panel::notify_changed(app);
        // 出面板时托盘上没挂原生菜单，没有标题要改
        if !crate::tray_panel::uses_native_menu() {
            return;
        }
        let Some(app_state) = app.try_state::<AppState>() else {
            return;
        };
        let texts = TrayTexts::current();
        let Ok((snapshots, _)) = collect_snapshots(app_state.inner(), &texts) else {
            return;
        };
        // 先拷出句柄再改标题：`set_text` 要回主线程执行，不能拿着锁等。
        let handles = TRAY_SECTION_SUBMENUS.lock_recover().clone();
        for snapshot in &snapshots {
            let Some(submenu) = handles.get(&snapshot.app) else {
                continue;
            };
            if let Err(e) = submenu.set_text(app_row_title(&texts, snapshot)) {
                log::debug!(
                    "[Tray] 更新{}子菜单标题失败: {e}",
                    snapshot.app.display_name()
                );
            }
        }
    }
}

pub fn refresh_tray_menu(app: &tauri::AppHandle) {
    if let Some(state) = app.try_state::<AppState>() {
        if crate::tray_panel::uses_native_menu() {
            match create_tray_menu(app, state.inner()) {
                Ok(new_menu) => {
                    if let Some(tray) = app.tray_by_id(TRAY_ID) {
                        if let Err(e) = tray.set_menu(Some(new_menu)) {
                            log::error!("刷新托盘菜单失败: {e}");
                        }
                    }
                }
                Err(e) => log::error!("创建托盘菜单失败: {e}"),
            }
        } else if let Err(e) = sync_tray_status(app, state.inner()) {
            log::error!("更新托盘状态失败: {e}");
        }
    }
    crate::tray_panel::notify_changed(app);
}

/// 设置里切换了原生托盘菜单 / 托盘面板：当场换掉托盘的点击行为，不用重启。
/// 换成原生菜单时挂上重建的菜单、收起面板；换成面板时摘掉菜单（`refresh_tray_menu` 只更新图标状态）。
pub fn apply_tray_style(app: &tauri::AppHandle) {
    let native = crate::tray_panel::uses_native_menu();
    if let Some(tray) = app.tray_by_id(TRAY_ID) {
        if native {
            crate::tray_panel::hide_panel(app);
        } else {
            if let Err(e) = tray.set_menu(None::<Menu<tauri::Wry>>) {
                log::error!("摘掉托盘菜单失败: {e}");
            }
            // 菜单没了，旧句柄不再更新标题。
            TRAY_SECTION_SUBMENUS.lock_recover().clear();
        }
        if let Err(e) = tray.set_show_menu_on_left_click(native_menu_on_left_click(native)) {
            log::warn!("设置托盘左键行为失败: {e}");
        }
    }
    refresh_tray_menu(app);
}

/// 托盘图标的鼠标事件。Windows 第三方托盘下 `tray_compat` 补发的点击也走这里。
pub fn handle_tray_icon_event(tray: &TrayIcon, event: TrayIconEvent) {
    if let TrayIconEvent::Click {
        button: button @ (MouseButton::Left | MouseButton::Right),
        button_state: MouseButtonState::Up,
        rect,
        ..
    } = &event
    {
        if cfg!(target_os = "windows") && *button == MouseButton::Left {
            crate::tray_panel::hide_panel(tray.app_handle());
            show_main_window(tray.app_handle());
        } else if !crate::tray_panel::uses_native_menu() {
            crate::tray_panel::toggle(tray.app_handle(), rect);
            return;
        } else {
            // 弹出的菜单里已经有反馈行了：算显示过，下次悬停重建时拿掉。
            mark_feedback_seen();
        }
    }
    match &event {
        // 鼠标悬停/点击到托盘图标时，后台异步刷新用量缓存，
        // 让用户下一次（或快速打开菜单的那一刻）看到较新的数字。
        // refresh_all_usage_in_tray 内部有 10 秒防抖。
        TrayIconEvent::Enter { .. } | TrayIconEvent::Click { .. } => {
            let app = tray.app_handle().clone();
            // 悬停时菜单还没打开：问题区该出现 / 消失了就趁这时重建。
            if matches!(event, TrayIconEvent::Enter { .. }) {
                refresh_tray_if_problems_changed(&app);
            }
            tauri::async_runtime::spawn(async move {
                refresh_all_usage_in_tray(&app).await;
            });
        }
        _ => log::debug!("unhandled event {event:?}"),
    }
}

/// 左键是否直接出原生菜单：用面板时不出；Windows 的习惯是左键打开主界面、右键出菜单。
pub fn native_menu_on_left_click(native: bool) -> bool {
    native && cfg!(not(target_os = "windows"))
}

/// 悬停到托盘图标时：账号副标题、累加式配置、问题区或反馈行变了就重建菜单。
/// 只在变了时重建，菜单还没打开，不会被关掉。
pub fn refresh_tray_if_problems_changed(app: &tauri::AppHandle) {
    static LAST_CHECK: Mutex<Option<std::time::Instant>> = Mutex::new(None);
    {
        let mut last = LAST_CHECK.lock_recover();
        if last.is_some_and(|at| at.elapsed() < std::time::Duration::from_secs(1)) {
            return;
        }
        *last = Some(std::time::Instant::now());
    }
    schedule_tray_status_check(app);
}

/// 账号或路由状态变化之后：副标题、圆点、问题区、「退出」的后果可能要跟着变。在后台线程比对，
/// 变了才重建（调用方可能在异步任务里，也可能正等着主线程）。
pub fn schedule_tray_status_check(app: &tauri::AppHandle) {
    let app = app.clone();
    tauri::async_runtime::spawn_blocking(move || refresh_tray_if_status_changed(&app));
}

fn refresh_tray_if_status_changed(app: &tauri::AppHandle) {
    let Some(state) = app.try_state::<AppState>() else {
        return;
    };
    let texts = TrayTexts::current();
    let Ok((_, status)) = collect_status(state.inner(), &texts) else {
        return;
    };
    if *LAST_STATUS.lock_recover() != status {
        refresh_tray_menu(app);
    }
}

// ─── 点击 ────────────────────────────────────────────────────────────────────

/// 托盘让主界面去的地方（`tray-navigate` 事件 + `take_tray_navigation` 命令）。
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TrayNavigation {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub app: Option<String>,
    /// 设置分组（`routing`）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub section: Option<String>,
    /// `needsRoute`：弹「需要路由」对话框；`add`：开始添加供应商
    #[serde(skip_serializing_if = "Option::is_none")]
    pub intent: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub provider_id: Option<String>,
}

impl TrayNavigation {
    fn is_empty(&self) -> bool {
        self.app.is_none() && self.section.is_none()
    }
}

/// 等主界面来取的导航：轻量模式下窗口是新建的，事件发出去时前端可能还没开始监听。
static PENDING_NAVIGATION: Mutex<Option<TrayNavigation>> = Mutex::new(None);

/// 解析 `nav:…` 菜单 id：`nav:main`、`nav:settings:<分组>`、`nav:app:<应用>[:…]`、
/// `nav:add:<应用>`、`nav:needs:<应用>:<供应商 id>`。
fn parse_nav_id(id: &str) -> Option<TrayNavigation> {
    let rest = id.strip_prefix("nav:")?;
    let mut parts = rest.splitn(3, ':');
    let kind = parts.next()?;
    let target = parts.next();
    let tail = parts.next();
    let app = |value: &str| {
        value
            .parse::<AppType>()
            .ok()
            .map(|app| app.as_str().to_string())
    };
    Some(match kind {
        "main" => TrayNavigation::default(),
        "settings" => TrayNavigation {
            section: Some(target?.to_string()),
            ..Default::default()
        },
        "app" => TrayNavigation {
            app: Some(app(target?)?),
            ..Default::default()
        },
        "add" => TrayNavigation {
            app: Some(app(target?)?),
            intent: Some("add".to_string()),
            ..Default::default()
        },
        "needs" => TrayNavigation {
            app: Some(app(target?)?),
            intent: Some("needsRoute".to_string()),
            provider_id: Some(tail.filter(|id| !id.is_empty())?.to_string()),
            ..Default::default()
        },
        _ => return None,
    })
}

/// 主界面取走托盘留下的导航（取一次就清空）。
#[tauri::command]
pub fn take_tray_navigation() -> Option<TrayNavigation> {
    PENDING_NAVIGATION.lock_recover().take()
}

fn navigate(app: &tauri::AppHandle, navigation: TrayNavigation) {
    if let Some(app_type) = navigation
        .app
        .as_deref()
        .and_then(|value| value.parse::<AppType>().ok())
    {
        // 打开过对应页面，这个应用的问题行就算看过了。
        clear_app_problems(&app_type);
    }
    let pending = !navigation.is_empty();
    if pending {
        *PENDING_NAVIGATION.lock_recover() = Some(navigation);
    }
    show_main_window(app);
    if pending {
        if let Err(e) = app.emit("tray-navigate", ()) {
            log::error!("发射 tray-navigate 事件失败: {e}");
        }
    }
    refresh_tray_menu(app);
}

pub(crate) fn hide_main_to_tray(window: &tauri::Window) -> bool {
    // 隐藏后读到的几何不可信（macOS 会报 1×1），退出时也不再保存隐藏的主窗口，
    // 所以趁还可见先落盘一次（#7562）。
    crate::save_window_state_before_exit(window.app_handle());
    if let Err(err) = window.hide() {
        log::warn!("主窗口隐藏失败: {err}");
        return false;
    }
    // An already-unfocused window may emit no blur/resize.
    let _ = window.emit("main-window-visibility-changed", ());
    #[cfg(target_os = "windows")]
    let _ = window.set_skip_taskbar(true);
    #[cfg(target_os = "macos")]
    apply_tray_policy(window.app_handle(), false);
    log::info!("关闭请求已处理：最小化到托盘");
    true
}

#[cfg(target_os = "macos")]
pub(crate) fn reveal_main_window(window: &tauri::WebviewWindow, _source: &'static str) {
    crate::macos_tray_window::show(window);
}

#[cfg(not(target_os = "macos"))]
pub(crate) fn reveal_main_window(window: &tauri::WebviewWindow, _source: &'static str) {
    // 从托盘或静默启动唤回时，同时恢复 Windows 任务栏图标。
    #[cfg(target_os = "windows")]
    let _ = window.set_skip_taskbar(false);
    let _ = window.unminimize();
    #[cfg(not(target_os = "linux"))]
    crate::window_fit::fit_to_work_area(window);
    let _ = window.show();
    let _ = window.set_focus();
    #[cfg(target_os = "linux")]
    crate::linux_fix::nudge_main_window(window.clone(), _source);
}

/// 显示并聚焦主窗口；轻量模式下重建窗口。
pub fn show_main_window(app: &tauri::AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        reveal_main_window(&window, "tray-show-main");
    } else if crate::lightweight::is_lightweight_mode() {
        if let Err(e) = crate::lightweight::exit_lightweight_mode(app) {
            log::error!("退出轻量模式重建窗口失败: {e}");
        }
    }
}

/// 处理项目 Profile 托盘事件，返回是否已处理
///
/// 事件 id 形如 `profile_<scope>_<uuid>`（同一项目在各应用子菜单里各有一项，
/// 应用时只作用于该分组）；`profile_none_<scope>` 表示某分组"不使用项目"
/// （只清该分组标记，不动配置）。
pub fn handle_profile_tray_event(app: &tauri::AppHandle, event_id: &str) -> bool {
    let Some(suffix) = event_id.strip_prefix("profile_") else {
        return false;
    };

    if let Some(scope_str) = suffix.strip_prefix("none_") {
        let Ok(scope) = crate::services::profile::ProfileScope::parse(scope_str) else {
            log::error!("未知的项目分组托盘事件: {event_id}");
            return true;
        };
        // 与窗口里的项目命令同一把锁，否则窗口里 apply 收尾写指针会把这里的清除盖掉。
        let app_handle = app.clone();
        tauri::async_runtime::spawn_blocking(move || {
            let _serial = crate::commands::PROFILE_LOCK.blocking_lock();
            if let Some(app_state) = app_handle.try_state::<AppState>() {
                if let Err(e) = app_state.db.set_current_profile_id(scope.as_str(), None) {
                    log::error!("清除当前项目失败: {e}");
                }
            }
            // 通知主窗口刷新（profileId=null 表示该分组已清除当前项目）
            if let Err(e) = app_handle.emit(
                "profile-applied",
                serde_json::json!({ "profileId": null, "scope": scope.as_str() }),
            ) {
                log::error!("发射 profile-applied 事件失败: {e}");
            }
            refresh_tray_menu(&app_handle);
        });
        return true;
    }

    // scope 是固定枚举字符串（不含下划线），uuid 只含连字符，首个下划线即分界
    let Some((scope_str, profile_id)) = suffix.split_once('_') else {
        log::error!("无法解析项目托盘事件: {event_id}");
        return true;
    };
    let Ok(scope) = crate::services::profile::ProfileScope::parse(scope_str) else {
        log::error!("未知的项目分组托盘事件: {event_id}");
        return true;
    };

    log::info!("应用项目: {profile_id}（{scope_str} 组）");
    let app_handle = app.clone();
    let profile_id = profile_id.to_string();
    tauri::async_runtime::spawn_blocking(move || {
        let _serial = crate::commands::PROFILE_LOCK.blocking_lock();
        let Some(app_state) = app_handle.try_state::<AppState>() else {
            return;
        };
        match crate::services::profile::ProfileService::apply(app_state.inner(), &profile_id, scope)
        {
            Ok(warnings) => {
                for warning in &warnings {
                    log::warn!("[Profile] 应用项目 {profile_id} 警告: {warning}");
                }
                for app_type in scope.apps() {
                    clear_app_problems(app_type);
                }
                // 应用项目会同时改供应商、MCP、Skills、提示词，值得说一声。
                let profile_name = app_state
                    .db
                    .get_profile(&profile_id)
                    .ok()
                    .flatten()
                    .map(|profile| profile.name);
                if let (Some(name), Some(app_type)) = (profile_name, scope.apps().first()) {
                    record_feedback(
                        &app_handle,
                        TrayFeedback::ProfileApplied {
                            app: app_type.clone(),
                            name,
                        },
                    );
                }
                crate::commands::emit_profile_apply_events(
                    &app_handle,
                    app_state.inner(),
                    &profile_id,
                    scope,
                );
            }
            Err(e) => {
                log::error!("应用项目 {profile_id} 失败: {e}");
                if let Some(app_type) = scope.apps().first() {
                    record_switch_failure(app_type, e.to_string());
                }
                refresh_tray_menu(&app_handle);
            }
        }
    });
    true
}

/// 处理供应商托盘事件（`prov:<应用>:<供应商 id>`）
pub fn handle_provider_tray_event(app: &tauri::AppHandle, event_id: &str) -> bool {
    let Some(rest) = event_id.strip_prefix("prov:") else {
        return false;
    };
    let Some((app_str, provider_id)) = rest.split_once(':') else {
        log::warn!("无法解析供应商托盘事件: {event_id}");
        return true;
    };
    let Ok(app_type) = app_str.parse::<AppType>() else {
        log::warn!("未知应用的供应商托盘事件: {event_id}");
        return true;
    };
    log::info!("托盘切换 {} 到 {provider_id}", app_type.display_name());
    let app_handle = app.clone();
    let provider_id = provider_id.to_string();
    tauri::async_runtime::spawn_blocking(move || {
        match handle_provider_click(&app_handle, &app_type, &provider_id) {
            Ok(ClickOutcome::Switched {
                mode,
                name,
                desktop,
            }) => {
                clear_app_problems(&app_type);
                let restart_desktop = desktop.as_ref().is_some_and(|n| n.restart_only());
                if let Some(reason) = desktop
                    .filter(|notice| !notice.restart_only())
                    .and_then(|notice| notice.detail)
                {
                    push_switch_failure(&app_type, reason, true);
                }
                // 路由模式下切换不用重启 CLI，但桌面端照样要重启才生效
                let feedback = if restart_desktop {
                    Some(TrayFeedback::Switched {
                        app: app_type.clone(),
                        name,
                    })
                } else {
                    switch_feedback(&app_type, mode, name)
                };
                if let Some(feedback) = feedback {
                    record_feedback(&app_handle, feedback);
                }
                emit_switched(&app_handle, &app_type, &provider_id);
            }
            Ok(ClickOutcome::NeedsRoute) => {
                navigate(
                    &app_handle,
                    TrayNavigation {
                        app: Some(app_type.as_str().to_string()),
                        intent: Some("needsRoute".to_string()),
                        provider_id: Some(provider_id.clone()),
                        ..Default::default()
                    },
                );
                return;
            }
            Ok(ClickOutcome::Unchanged) => {}
            Err(e) => {
                log::error!("托盘切换{}失败: {e}", app_type.display_name());
                record_switch_failure(&app_type, e.to_string());
            }
        }
        // 打勾项点了会自己翻转勾选：成功、没动、失败都要按实际状态重建。
        refresh_tray_menu(&app_handle);
    });
    true
}

enum ClickOutcome {
    /// 切过去了；`mode` 是点击时的模式，决定要不要出反馈行。
    Switched {
        mode: TrayMode,
        name: String,
        /// Grok Build Desktop 没跟上、或要重启
        desktop: Option<crate::services::grokbuild_desktop_account::DesktopSyncNotice>,
    },
    /// 已经在用 / 已添加 / 故障转移开着（只读）：什么都不做。
    Unchanged,
    /// 直连下点了需要路由的那家：不直接切。
    NeedsRoute,
}

/// 点一家供应商：切换照旧走 `ProviderService::switch`（里面先拿切换锁再看模式）。不再先关掉
/// 自动故障转移（#6022）；点已勾着的那家不再写一次客户端文件。
fn handle_provider_click(
    app: &tauri::AppHandle,
    app_type: &AppType,
    provider_id: &str,
) -> Result<ClickOutcome, AppError> {
    let Some(app_state) = app.try_state::<AppState>() else {
        return Ok(ClickOutcome::Unchanged);
    };
    let state = app_state.inner();
    let mode = tray_mode(state, app_type);
    if mode == TrayMode::Additive {
        return add_provider_from_tray(state, app_type, provider_id);
    }
    let current = crate::mode::current::provider_for(
        &state.db,
        app_type,
        crate::mode::current::Purpose::InUse,
    )?;
    if current.as_deref() == Some(provider_id) {
        return Ok(ClickOutcome::Unchanged);
    }
    if mode == TrayMode::Failover {
        log::info!(
            "{} 的故障转移开着，托盘只读，不切换",
            app_type.display_name()
        );
        return Ok(ClickOutcome::Unchanged);
    }
    let provider = state
        .db
        .get_provider_by_id(provider_id, app_type)?
        .ok_or_else(|| AppError::Message(format!("供应商 {provider_id} 不存在")))?;
    if mode == TrayMode::Direct && provider_needs_routing(app_type, &provider) {
        return Ok(ClickOutcome::NeedsRoute);
    }
    let mut desktop = None;
    if *app_type == AppType::Agy {
        // 绑了号的官方卡先把 agy 的登录切过去（同主界面切换）
        let accounts = app.state::<crate::commands::AgyAccountState>();
        crate::services::provider::agy_direct::switch_with_login(state, &accounts.0, provider_id)?;
    } else {
        // 路由模式下的官方卡不动桌面端（同主界面切换）
        let sync_desktop = *app_type == AppType::GrokBuild
            && !(crate::mode::current::is_proxy(app_type) && provider.has_official_category());
        crate::services::ProviderService::switch(state, app_type.clone(), provider_id)?;
        if sync_desktop {
            desktop = crate::commands::sync_grok_desktop(app, |accounts| {
                crate::services::grokbuild_desktop_account::sync_after_switch(&provider, accounts)
            });
        }
    }
    Ok(ClickOutcome::Switched {
        mode,
        name: provider.name,
        desktop,
    })
}

/// 累加式应用点一家：和主界面的「添加 / 启用」同一条路（Kimi 的添加不改默认模型，其他走
/// `switch`）。托盘只加不减：移除要确认，默认那家还不能移除，这些都留在主界面。
fn add_provider_from_tray(
    state: &AppState,
    app_type: &AppType,
    provider_id: &str,
) -> Result<ClickOutcome, AppError> {
    let provider_rows = state.db.get_provider_rows(app_type)?;
    let rows = &provider_rows.readable;
    let provider = provider_rows
        .get(provider_id)?
        .ok_or_else(|| AppError::Message(format!("供应商 {provider_id} 不存在")))?;
    if provider_opens_app(app_type, provider) {
        return Ok(ClickOutcome::Unchanged);
    }
    let addable = added_provider_ids(&state.db, app_type, rows)
        .is_some_and(|added| !added.iter().any(|id| id == provider_id));
    if !addable {
        return Ok(ClickOutcome::Unchanged);
    }
    if matches!(app_type, AppType::Kimi | AppType::Copilot) {
        crate::services::ProviderService::add_to_live_config(state, app_type.clone(), provider_id)?;
    } else {
        crate::services::ProviderService::switch(state, app_type.clone(), provider_id)?;
    }
    Ok(ClickOutcome::Switched {
        mode: TrayMode::Additive,
        name: provider.name.clone(),
        desktop: None,
    })
}

fn emit_switched(app: &tauri::AppHandle, app_type: &AppType, provider_id: &str) {
    let proxy_enabled = crate::mode::current::is_proxy(app_type);
    let auto_failover = app
        .try_state::<AppState>()
        .map(|state| state.db.get_proxy_flags_sync(app_type).1)
        .unwrap_or(false);
    let event_data = serde_json::json!({
        "appType": app_type.as_str(),
        "proxyEnabled": proxy_enabled,
        "autoFailoverEnabled": auto_failover,
        "providerId": provider_id
    });
    if let Err(e) = app.emit("provider-switched", event_data) {
        log::error!("发射 provider-switched 事件失败: {e}");
    }
}

#[cfg(target_os = "macos")]
pub fn apply_tray_policy(app: &tauri::AppHandle, dock_visible: bool) {
    use tauri::ActivationPolicy;

    let desired_policy = if dock_visible {
        ActivationPolicy::Regular
    } else {
        ActivationPolicy::Accessory
    };

    if let Err(err) = app.set_dock_visibility(dock_visible) {
        log::warn!("设置 Dock 显示状态失败: {err}");
    }

    if let Err(err) = app.set_activation_policy(desired_policy) {
        log::warn!("设置激活策略失败: {err}");
    }
}

/// 处理托盘菜单事件
pub fn handle_tray_menu_event(app: &tauri::AppHandle, event_id: &str) {
    log::info!("处理托盘菜单事件: {event_id}");

    match event_id {
        "show_main" => show_main_window(app),
        INSTALL_UPDATE_ID => {
            // 弹窗或关于页已经在装了：这次点击什么都不做
            if crate::app_update::is_installing() {
                return;
            }
            let app = app.clone();
            tauri::async_runtime::spawn(async move {
                if let Err(e) = crate::commands::install_update_and_restart(app.clone()).await {
                    log::error!("托盘安装更新失败: {e}");
                    // 失败原因只有主界面能说清：打开关于页，用户在那里重试会看到报错
                    navigate(
                        &app,
                        TrayNavigation {
                            section: Some("about".to_string()),
                            ..Default::default()
                        },
                    );
                }
            });
        }
        "open_website" => {
            if let Err(e) = crate::host_open::open_url(app, "https://ccswitch.io") {
                log::error!("打开官方网站失败: {e}");
            }
        }
        "lightweight_mode" => {
            if crate::lightweight::is_lightweight_mode() {
                if let Err(e) = crate::lightweight::exit_lightweight_mode(app) {
                    log::error!("退出轻量模式失败: {e}");
                }
            } else if let Err(e) = crate::lightweight::enter_lightweight_mode(app) {
                log::error!("进入轻量模式失败: {e}");
            }
        }
        "quit" => {
            log::info!("退出应用");
            app.exit(0);
        }
        OPEN_PANEL_ID => show_at_cursor(app, None),
        MORE_APPS_ID => show_at_cursor(app, Some(PanelTarget::MoreApps(DIRECT_APP_LIMIT))),
        ADD_PROVIDER_ID => show_at_cursor(app, Some(PanelTarget::AddProvider)),
        _ => {
            if let Some(navigation) = parse_nav_id(event_id) {
                navigate(app, navigation);
                return;
            }
            if handle_profile_tray_event(app, event_id) {
                return;
            }
            if handle_provider_tray_event(app, event_id) {
                return;
            }
            log::warn!("未处理的菜单事件: {event_id}");
        }
    }
}

// ─── 额度刷新 ─────────────────────────────────────────────────────────────────

static LAST_TRAY_USAGE_REFRESH: Mutex<Option<std::time::Instant>> = Mutex::new(None);
const MIN_TRAY_USAGE_REFRESH_INTERVAL: std::time::Duration = std::time::Duration::from_secs(10);

/// 合并多次快速触发的"usage 标题软更新"：批量刷新期间多个 usage 命令
/// 同时成功时，只会产生一次就地 `set_text` 批量调用。走软更新而不是
/// `refresh_tray_menu` 整建，避免用户打开中的菜单被 macOS 系统关闭。
static TRAY_REBUILD_SCHEDULED: AtomicBool = AtomicBool::new(false);

pub fn schedule_tray_refresh(app: &tauri::AppHandle) {
    if TRAY_REBUILD_SCHEDULED.swap(true, Ordering::AcqRel) {
        return;
    }
    let app = app.clone();
    tauri::async_runtime::spawn_blocking(move || {
        // 50ms 合窗：让同一轮 React Query / 托盘批量刷新触发的多个写入
        // 共享一次标题更新。
        std::thread::sleep(std::time::Duration::from_millis(50));
        TRAY_REBUILD_SCHEDULED.store(false, Ordering::Release);
        update_tray_usage_labels(&app);
    });
}

/// 并行刷新每个可见应用"在用的那家"的用量；成功 / 失败结果都通过各
/// command 的 write-through 逻辑写入 `UsageCache`，单次标题更新由
/// `schedule_tray_refresh` 做合并。内部 10 秒节流防止鼠标悬停反复进出时
/// 雪崩请求；互斥锁被毒化时以上次状态为准继续推进，不会永久阻塞。
///
/// 刷新面与 `usage_view` 的展示面严格对齐 —— 每次悬停最多发
/// `TRAY_APPS.len()` 个用量查询；按供应商用量开关查询，Codex 托管账号
/// 未保存开关时与卡片一致默认启用。Antigravity 绑号的官方卡按 `AGY_TRAY_QUOTA_REUSE`
/// 问 agy（只有 agy 现在登着的号会真的查，别的号读最后一次查到的）。
pub(crate) async fn refresh_all_usage_in_tray(app: &tauri::AppHandle) {
    use crate::commands::CopilotAuthState;
    use futures::future::join_all;

    {
        let mut guard = LAST_TRAY_USAGE_REFRESH.lock_recover();
        let now = std::time::Instant::now();
        if let Some(last) = *guard {
            if now.duration_since(last) < MIN_TRAY_USAGE_REFRESH_INTERVAL {
                return;
            }
        }
        *guard = Some(now);
    }

    let Some(app_state) = app.try_state::<AppState>() else {
        return;
    };

    // 与 `create_tray_menu` 保持一致：用户隐藏的 app 不参与外部 API 查询，
    // 避免在未使用的 app 上浪费请求、撞 rate limit 或反复触发鉴权失败日志。
    let settings = crate::settings::get_settings();
    let official_manual_only = settings.official_quota_manual_only;

    let mut usage_futures = Vec::new();

    for app_type in &shown_tray_apps(&settings) {
        if !has_current_provider(app_type) {
            continue;
        }

        let app_type_str = app_type.as_str();
        let log_name = app_type.display_name();

        // 解析在用的那家；未设置 / 出错都静默跳过，与 create_tray_menu 的行为保持一致。
        let current_id = match crate::mode::current::provider_for(
            &app_state.db,
            app_type,
            crate::mode::current::Purpose::InUse,
        ) {
            Ok(Some(id)) => id,
            Ok(None) => continue,
            Err(e) => {
                log::warn!("[Tray] 读取{log_name}当前供应商失败: {e}");
                continue;
            }
        };
        // 只需当前 provider —— by-id 查询避免把整个 app 的 provider 列表加载
        // 进内存（每次悬停的热路径）。
        let current = match app_state.db.get_provider_by_id(&current_id, app_type) {
            Ok(Some(p)) => p,
            Ok(None) => continue,
            Err(e) => {
                log::warn!("[Tray] 读取{log_name}当前供应商失败: {e}");
                continue;
            }
        };

        if let Some(source) = tray_usage_source(app_type, &current)
            .filter(|source| auto_refresh_allowed(source, &current, official_manual_only))
        {
            let app_clone = app.clone();
            let state = app.state::<AppState>();
            let copilot_state = app.state::<CopilotAuthState>();
            let xai_state = app.state::<crate::commands::XaiOAuthState>();
            let provider_id = current_id.clone();
            let app_str = app_type_str.to_string();
            usage_futures.push(async move {
                let result = match source {
                    TrayUsageSource::ManagedCodex(account_id) => {
                        let codex_state = app.state::<crate::commands::CodexOAuthState>();
                        crate::commands::get_codex_oauth_quota(
                            app_clone,
                            state,
                            Some(account_id),
                            codex_state,
                        )
                        .await
                        .map(|_| ())
                    }
                    TrayUsageSource::ClaudeAccount(account_id) => {
                        crate::commands::get_claude_account_quota(app_clone, state, account_id)
                            .await
                            .map(|_| ())
                    }
                    TrayUsageSource::XaiAccount(account_id) => {
                        // 托盘不显示套餐，不多问那一次
                        crate::commands::query_and_cache_xai_account(
                            &app_clone,
                            &state,
                            &xai_state,
                            Some(account_id),
                            false,
                        )
                        .await
                        .map(|_| ())
                    }
                    TrayUsageSource::AgyAccount(account_id) => {
                        // 只有 agy 现在登着的号会真的起 agy 查；别的号读切走前最后一次的
                        let accounts = app.state::<crate::commands::AgyAccountState>();
                        match crate::commands::agy_quota(
                            &accounts.0,
                            Some(&account_id),
                            AGY_TRAY_QUOTA_REUSE,
                            false,
                        )
                        .await
                        {
                            Ok(quota) => {
                                crate::commands::remember_account_quota(
                                    &app_clone,
                                    state.inner(),
                                    account_id,
                                    &quota,
                                );
                                Ok(())
                            }
                            Err(e) => Err(e),
                        }
                    }
                    // 累加式应用没有「在用的那家」，走不到这里；展开列表只读主界面查过的结果
                    TrayUsageSource::KimiAccount(_) => Ok(()),
                    TrayUsageSource::Subscription => crate::commands::get_subscription_quota(
                        app_clone, state, app_str, None, None,
                    )
                    .await
                    .map(|_| ()),
                    TrayUsageSource::Script => crate::commands::queryProviderUsage(
                        app_clone,
                        state,
                        copilot_state,
                        xai_state,
                        provider_id.clone(),
                        app_str,
                    )
                    .await
                    .map(|_| ()),
                };
                if let Err(e) = result {
                    log::debug!("[Tray] 刷新{log_name}供应商 {provider_id} 用量失败: {e}");
                }
            });
        }
    }

    join_all(usage_futures).await;
}

/// 托盘替 agy 当前登录的号查额度时，这么久内查过就不再起 agy（`/usage` 要启动 agy，七八秒）。
const AGY_TRAY_QUOTA_REUSE: std::time::Duration = std::time::Duration::from_secs(5 * 60);

/// 这一路额度查询打的是不是官方账号的接口。托管 Codex、Claude 账号、客户端订阅都是；
/// 脚本路径里 GitHub Copilot 卡（查 Copilot 账号用量）和官方订阅模板（xAI OAuth 查
/// SuperGrok 账号额度）也是，其余脚本是第三方余额 / 套餐查询。
fn queries_official_account(source: &TrayUsageSource, provider: &Provider) -> bool {
    match source {
        // 没存用量配置的 Copilot 反代卡也查 Copilot 账号（tray_usage_source 只按卡认）
        TrayUsageSource::Script if provider.is_github_copilot() => true,
        TrayUsageSource::Script => provider
            .meta
            .as_ref()
            .and_then(|meta| meta.usage_script.as_ref())
            .and_then(|script| script.template_type.as_deref())
            .is_some_and(|template| {
                template == TEMPLATE_TYPE_GITHUB_COPILOT
                    || template == TEMPLATE_TYPE_OFFICIAL_SUBSCRIPTION
            }),
        _ => true,
    }
}

/// 托盘自己发起的额度查询（悬停、面板弹出）能不能查这一家。「自动查询额度」关着时
/// 不替官方账号查（托盘照常显示上次的缓存）；第三方余额脚本不是官方账号，照常刷新。
fn auto_refresh_allowed(
    source: &TrayUsageSource,
    provider: &Provider,
    official_manual_only: bool,
) -> bool {
    !official_manual_only || !queries_official_account(source, provider)
}

/// 没存用量配置的 Copilot 反代卡，面板替它补查的间隔（同卡片 `useCopilotQuota` 的轮询间隔）。
const COPILOT_PANEL_QUERY_MINUTES: u64 = 5;

/// 托盘面板发起过的脚本额度查询：(应用, 供应商 id) → 上次查询时间。
static PANEL_SCRIPT_QUERIES: LazyLock<Mutex<HashMap<(AppType, String), std::time::Instant>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

/// 托盘面板弹出时：子面板里每一家都写额度，不在用的那几家也要有数据。开了自动查询的脚本
/// 供应商（余额、套餐），缓存里还没有、或距面板上次替它查已超过它自己的自动查询间隔，就在
/// 后台补查一次——和主界面供应商卡片是同一个查询，结果写进 `UsageCache` 后面板跟着刷新。
/// 自动查询间隔为 0（关掉了）的不查；在用的那家由 `refresh_all_usage_in_tray` 负责。
pub(crate) async fn refresh_panel_provider_usage(app: &tauri::AppHandle) {
    use crate::commands::CopilotAuthState;
    use futures::future::join_all;

    let Some(app_state) = app.try_state::<AppState>() else {
        return;
    };
    let settings = crate::settings::get_settings();
    let official_manual_only = settings.official_quota_manual_only;
    let mut due = Vec::new();
    for app_type in &shown_tray_apps(&settings) {
        let rows = match app_state.db.get_provider_rows(app_type) {
            Ok(rows) => rows.readable,
            Err(e) => {
                log::warn!("[Tray] 读取{}供应商失败: {e}", app_type.display_name());
                continue;
            }
        };
        for (id, provider) in &rows {
            if !tray_usage_source(app_type, provider).is_some_and(|source| {
                source == TrayUsageSource::Script
                    && auto_refresh_allowed(&source, provider, official_manual_only)
            }) {
                continue;
            }
            let interval_minutes = provider
                .meta
                .as_ref()
                .and_then(|meta| meta.usage_script.as_ref())
                .and_then(|script| script.auto_query_interval)
                // Copilot 反代卡没有用量查询配置（入口已隐藏）：照卡片额度的 5 分钟间隔补查
                .or_else(|| {
                    is_copilot_proxy(app_type, provider).then_some(COPILOT_PANEL_QUERY_MINUTES)
                })
                .unwrap_or(0);
            if interval_minutes == 0 {
                continue;
            }
            let interval = std::time::Duration::from_secs(interval_minutes * 60);
            let cached = app_state
                .usage_cache
                .with_script(app_type, id, |_, _| ())
                .is_some();
            let key = (app_type.clone(), id.clone());
            let mut queried = PANEL_SCRIPT_QUERIES.lock_recover();
            let is_due = match queried.get(&key) {
                Some(at) => at.elapsed() >= interval,
                // 主界面已经查过（缓存里有）：从现在起算间隔
                None => !cached,
            };
            if is_due || !queried.contains_key(&key) {
                queried.insert(key, std::time::Instant::now());
            }
            if is_due {
                due.push((app_type.clone(), id.clone()));
            }
        }
    }

    let queries = due.into_iter().map(|(app_type, provider_id)| {
        let app = app.clone();
        async move {
            let result = crate::commands::queryProviderUsage(
                app.clone(),
                app.state::<AppState>(),
                app.state::<CopilotAuthState>(),
                app.state::<crate::commands::XaiOAuthState>(),
                provider_id.clone(),
                app_type.as_str().to_string(),
            )
            .await;
            if let Err(e) = result {
                log::debug!(
                    "[Tray] 刷新{}供应商 {provider_id} 用量失败: {e}",
                    app_type.display_name()
                );
            }
        }
    });
    join_all(queries).await;
}

#[cfg(test)]
mod tests;
