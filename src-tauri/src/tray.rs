//! 托盘菜单（v7）
//!
//! 结构：问题区（出问题才有）→ 反馈行（托盘里刚做完要重启才生效的操作）→ 打开 CC Switch →
//! 切换式应用的子菜单（Claude Code、Claude Desktop、Codex、Gemini CLI、Grok Build；在「应用」页
//! 隐藏的不列）→ 轻量模式 → 打开官方网站 / 退出 CC Switch。累加式应用（OpenCode / OpenClaw /
//! Hermes / Pi / MiniMax Code）不进托盘；托盘里不切模式、不启停路由服务。
//!
//! 分三层：`collect_*` 从数据库和设备状态读出快照，`build_menu_model` 把快照变成纯数据的菜单
//! 模型（单测覆盖这一层），`attach_*` 把模型挂到 Tauri 原生菜单上。

use crate::sync_utils::MutexExt;
use std::collections::HashMap;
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
use crate::provider::Provider;
use crate::provider_kind::ProviderKind;
use crate::services::usage_cache::UsageCache;
use crate::store::AppState;

const TEMPLATE_TYPE_OFFICIAL_SUBSCRIPTION: &str = "official_subscription";
const TEMPLATE_TYPE_GITHUB_COPILOT: &str = "github_copilot";
/// Copilot 用量结果的单位（`commands::provider` 的 `COPILOT_UNIT_PREMIUM`）：Credits（接口里仍叫 premium_interactions）。
const COPILOT_UNIT_PREMIUM: &str = "requests";

pub const TRAY_ID: &str = "cc-switch";

/// 进托盘的应用，顺序和侧栏一致。累加式应用没有「当前供应商」，不进托盘。
pub const TRAY_APPS: [AppType; 5] = [
    AppType::Claude,
    AppType::ClaudeDesktop,
    AppType::Codex,
    AppType::Gemini,
    AppType::GrokBuild,
];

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

/// 托盘菜单文本（四语）。托盘文案不走前端的 i18n JSON；和界面同义的词照抄前端的译法。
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
    pub failover_note: &'static str,
    pub mode_route: &'static str,
    pub mode_stack: &'static str,
    pub needs_routing_suffix: &'static str,
    pub official_blocked_suffix: &'static str,
    pub open_app_page: &'static str,
    pub add_provider: &'static str,
    pub almost_out: &'static str,
    pub needs_attention: &'static str,
    pub problem_service_down: &'static str,
    pub problem_attach_failed: &'static str,
    pub problem_switch_failed: &'static str,
    pub problem_more: &'static str,
    /// 出问题时托盘图标的悬停提示：`{problem}` 是问题区第一条
    pub tooltip_problem: &'static str,
    /// 反馈行（灰字）：直连切换 / Claude Desktop 切换，`{app}` `{name}`
    pub feedback_switched: &'static str,
    /// 反馈行：聚合换默认
    pub feedback_stack_default: &'static str,
    /// 反馈行：应用项目
    pub feedback_profile: &'static str,
    /// 反馈行：托盘里切了 Antigravity 账号、agy 正开着（开着的仍用原账号），`{app}` `{name}`
    pub feedback_account_switched: &'static str,
    /// 官方账号区（Antigravity）子菜单的标题
    pub header_accounts: &'static str,
    /// 官方账号区最下面：去授权中心
    pub manage_accounts: &'static str,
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
    pub tier_left: &'static str,
    pub tier_used: &'static str,
    pub tier_used_up: &'static str,
    pub balance: &'static str,
    pub plan_expired: &'static str,
    pub used_amount: &'static str,
    pub quota_failed: &'static str,
    pub quota_failed_login_expired: &'static str,
    pub quota_failed_token_refresh_pending: &'static str,
    pub reset_on_date: &'static str,
    pub reset_at_time: &'static str,
    /// chrono 格式串：重置日期
    pub date_format: &'static str,
    /// 按档的额度写已用百分比（设置里「额度显示」选了已用）；不是文案，跟着文案一起传下去
    pub quota_used: bool,
}

/// 将系统区域标识映射为托盘支持的语言码。
///
/// 镜像前端 `i18n/getInitialLanguage` 的判定顺序，确保首次安装
/// （`settings.language` 尚未写入）时托盘语言与界面语言一致：
/// 繁中系统（zh-TW/HK/MO/Hant）→ `zh-TW`，其余 zh → `zh`，
/// 日文 → `ja`，韩文 → `ko`，土耳其文 → `tr`，俄文 → `ru`，德文 → `de`，英文 → `en`，其他语言回退到 `en`，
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
    } else if locale.is_empty() {
        "zh"
    } else {
        "en"
    }
}

/// 读取系统区域并映射为托盘语言码；取不到区域时回退到 `zh`。
fn detect_system_tray_language() -> &'static str {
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
                open_app_page: "Open {app} page",
                add_provider: "Add provider…",
                almost_out: "almost out",
                needs_attention: "needs attention",
                problem_service_down: "The routing service isn't running (port {port})",
                problem_attach_failed:
                    "{app}: {mode} couldn't reconnect at startup; back to direct",
                problem_switch_failed: "{app} didn't switch: {reason}",
                problem_more: "{count} more issues — open CC Switch to see them",
                tooltip_problem: "CC Switch · Needs attention: {problem}",
                feedback_switched: "{app} switched to {name}. Restart {app} to apply",
                feedback_stack_default:
                    "{app}'s default provider is now {name}. Restart {app} to apply",
                feedback_profile: "Applied project \u{201c}{name}\u{201d} to {app}",
                feedback_account_switched: "{app} signed in as {name}. Restart open {app} sessions to apply",
                header_accounts: "Official accounts",
                manage_accounts: "Manage accounts…",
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
                tier_left: "{label} {value}% left",
                tier_used: "{label} {value}% used",
                tier_used_up: "{label} used up",
                balance: "Balance {value}",
                plan_expired: "Plan expired",
                used_amount: "Used {value}",
                quota_failed: "Quota unavailable",
                quota_failed_login_expired: "Quota unavailable: sign-in expired",
                quota_failed_token_refresh_pending: "Quota unavailable: token refresh pending",
                reset_on_date: "{label} quota resets {when}",
                reset_at_time: "{label} quota resets at {when}",
                date_format: "%b %-d",
                quota_used: false,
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
                open_app_page: "{app} 페이지 열기",
                add_provider: "공급자 추가…",
                almost_out: "거의 소진됨",
                needs_attention: "확인 필요",
                problem_service_down: "라우팅 서비스가 실행 중이 아닙니다 (포트 {port})",
                problem_attach_failed: "{app}: 이전 {mode} 연결에 실패하여 직접 연결로 돌아갔습니다",
                problem_switch_failed: "{app} 전환 실패: {reason}",
                problem_more: "문제 {count}개 더 있음 — CC Switch에서 확인하세요",
                tooltip_problem: "CC Switch · 확인 필요: {problem}",
                feedback_switched: "{app}의 공급자가 {name}(으)로 전환되었습니다. 적용하려면 {app}을(를) 다시 시작하세요",
                feedback_stack_default: "{app}의 기본 공급자가 {name}(으)로 변경되었습니다. 적용하려면 {app}을(를) 다시 시작하세요",
                feedback_profile: "{app}에 {name} 프로젝트를 적용했습니다",
                feedback_account_switched: "{app} 계정이 {name}(으)로 전환되었습니다. 열려 있는 {app}은(는) 다시 시작해야 적용됩니다",
                header_accounts: "공식 계정",
                manage_accounts: "계정 관리…",
                tier_five_hour: "5시간",
                tier_weekly: "주간",
                tier_fable: "Fable",
                tier_monthly: "월간",
                tier_kimi_monthly_total: "월간 총 사용량",
                tier_kimi_monthly_code: "월간 코딩",
                tier_thirty_day: "30일",
                tier_credits: "크레딧",
                tier_gemini_pro: "Pro",
                tier_gemini_flash: "Flash",
                tier_gemini_flash_lite: "Flash Lite",
                tier_premium: "프리미엄 요청",
                tier_left: "{label} {value}% 남음",
                tier_used: "{label} {value}% 사용",
                tier_used_up: "{label} 소진됨",
                balance: "잔액 {value}",
                plan_expired: "요금제 만료됨",
                used_amount: "{value} 사용",
                quota_failed: "할당량 조회 실패",
                quota_failed_login_expired: "할당량 조회 실패: 로그인 만료",
                quota_failed_token_refresh_pending: "할당량 조회 실패: 토큰 갱신 대기 중",
                reset_on_date: "{when}에 {label} 할당량 초기화",
                reset_at_time: "{when}에 {label} 할당량 초기화",
                date_format: "%-m월 %-d일",
                quota_used: false,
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
                open_app_page: "Seite von {app} öffnen",
                add_provider: "Anbieter hinzufügen…",
                almost_out: "fast aufgebraucht",
                needs_attention: "erfordert Aufmerksamkeit",
                problem_service_down: "Der Routing-Dienst läuft nicht (Port {port})",
                problem_attach_failed:
                    "{app}: {mode} konnte beim Start nicht wieder verbunden werden; zurück auf Direkt",
                problem_switch_failed: "{app} wurde nicht umgeschaltet: {reason}",
                problem_more: "{count} weitere Probleme – zum Ansehen CC Switch öffnen",
                tooltip_problem: "CC Switch · Erfordert Aufmerksamkeit: {problem}",
                feedback_switched: "{app} auf {name} umgeschaltet. {app} neu starten, um es zu übernehmen",
                feedback_stack_default:
                    "Standardanbieter von {app} ist jetzt {name}. {app} neu starten, um es zu übernehmen",
                feedback_profile: "Projekt \u{201e}{name}\u{201c} auf {app} angewendet",
                feedback_account_switched: "{app} ist jetzt als {name} angemeldet. Laufende {app}-Sitzungen neu starten, um es zu übernehmen",
                header_accounts: "Offizielle Konten",
                manage_accounts: "Konten verwalten…",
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
                tier_left: "{label}: {value} % übrig",
                tier_used: "{label}: {value} % verbraucht",
                tier_used_up: "{label}: aufgebraucht",
                balance: "Guthaben {value}",
                plan_expired: "Tarif abgelaufen",
                used_amount: "{value} verbraucht",
                quota_failed: "Kontingent unbekannt",
                quota_failed_login_expired: "Kontingent unbekannt: Anmeldung abgelaufen",
                quota_failed_token_refresh_pending: "Kontingent unbekannt: Token-Aktualisierung ausstehend",
                reset_on_date: "Kontingent {label} wird am {when} zurückgesetzt",
                reset_at_time: "Kontingent {label} wird um {when} zurückgesetzt",
                date_format: "%-d.%-m.",
                quota_used: false,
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
                open_app_page: "Открыть страницу {app}",
                add_provider: "Добавить провайдера…",
                almost_out: "почти исчерпано",
                needs_attention: "требует внимания",
                problem_service_down: "Служба маршрутизации не запущена (порт {port})",
                problem_attach_failed: "{app}: не удалось переподключить {mode} при запуске; включено прямое подключение",
                problem_switch_failed: "{app} не переключился: {reason}",
                problem_more: "Ещё проблем: {count} — откройте CC Switch, чтобы посмотреть",
                tooltip_problem: "CC Switch · Требует внимания: {problem}",
                feedback_switched: "{app} переключён на {name}. Перезапустите {app}, чтобы применить",
                feedback_stack_default: "Провайдер по умолчанию для {app} теперь {name}. Перезапустите {app}, чтобы применить",
                feedback_profile: "Проект \u{00ab}{name}\u{00bb} применён к {app}",
                feedback_account_switched: "{app} теперь использует аккаунт {name}. Перезапустите открытые сеансы {app}, чтобы применить",
                header_accounts: "Официальные аккаунты",
                manage_accounts: "Управление аккаунтами…",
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
                tier_left: "{label}: осталось {value}%",
                tier_used: "{label}: использовано {value}%",
                tier_used_up: "{label}: исчерпано",
                balance: "Баланс {value}",
                plan_expired: "Срок плана истёк",
                used_amount: "Использовано {value}",
                quota_failed: "Квота недоступна",
                quota_failed_login_expired: "Квота недоступна: срок входа истёк",
                quota_failed_token_refresh_pending: "Квота недоступна: ожидается обновление токена",
                reset_on_date: "Квота {label} сбросится {when}",
                reset_at_time: "Квота {label} сбросится в {when}",
                date_format: "%d.%m",
                quota_used: false,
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
                open_app_page: "{app} sayfasını aç",
                add_provider: "Sağlayıcı ekle…",
                almost_out: "bitmek üzere",
                needs_attention: "ilgilenilmesi gerekiyor",
                problem_service_down: "Yönlendirme hizmeti çalışmıyor (port {port})",
                problem_attach_failed: "{app}: {mode} başlangıçta yeniden bağlanamadı; doğrudan bağlantıya dönüldü",
                problem_switch_failed: "{app} geçiş yapamadı: {reason}",
                problem_more: "{count} sorun daha var — görmek için CC Switch'i açın",
                tooltip_problem: "CC Switch · İlgilenilmesi gerekiyor: {problem}",
                feedback_switched: "{app}, {name} sağlayıcısına geçti. Uygulamak için {app} uygulamasını yeniden başlatın",
                feedback_stack_default: "{app} için varsayılan sağlayıcı artık {name}. Uygulamak için {app} uygulamasını yeniden başlatın",
                feedback_profile: "{name} projesi {app} uygulamasına uygulandı",
                feedback_account_switched: "{app} artık {name} hesabını kullanıyor. Uygulamak için açık {app} oturumlarını yeniden başlatın",
                header_accounts: "Resmî hesaplar",
                manage_accounts: "Hesapları yönet…",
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
                tier_left: "{label} %{value} kaldı",
                tier_used: "{label} %{value} kullanıldı",
                tier_used_up: "{label} tükendi",
                balance: "Bakiye {value}",
                plan_expired: "Planın süresi doldu",
                used_amount: "Kullanılan: {value}",
                quota_failed: "Kota bilgisi alınamıyor",
                quota_failed_login_expired: "Kota bilgisi alınamıyor: oturumun süresi doldu",
                quota_failed_token_refresh_pending: "Kota bilgisi alınamıyor: token yenilenmesi bekleniyor",
                reset_on_date: "{label} kotası {when} tarihinde sıfırlanır",
                reset_at_time: "{label} kotası {when} saatinde sıfırlanır",
                date_format: "%d.%m",
                quota_used: false,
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
                open_app_page: "{app} のページを開く",
                add_provider: "プロバイダーを追加…",
                almost_out: "残りわずか",
                needs_attention: "対応が必要",
                problem_service_down: "ルーティングサービスが動いていません（ポート {port}）",
                problem_attach_failed: "{app}：前回の{mode}に再接続できず、直接接続に戻りました",
                problem_switch_failed: "{app} を切り替えられませんでした：{reason}",
                problem_more:
                    "ほかに {count} 件の問題があります。CC Switch を開いて確認してください",
                tooltip_problem: "CC Switch · 対応が必要：{problem}",
                feedback_switched:
                    "{app} を {name} に切り替えました。反映するには {app} を再起動してください",
                feedback_stack_default: "{app} のデフォルトのプロバイダーを {name} に変更しました。反映するには {app} を再起動してください",
                feedback_profile: "プロジェクト「{name}」を {app} に適用しました",
                feedback_account_switched: "{app} のアカウントを {name} に切り替えました。開いている {app} は再起動すると反映されます",
                header_accounts: "公式アカウント",
                manage_accounts: "アカウントを管理…",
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
                tier_left: "{label} 残り {value}%",
                tier_used: "{label} 使用済み {value}%",
                tier_used_up: "{label} 使い切り",
                balance: "残高 {value}",
                plan_expired: "プラン期限切れ",
                used_amount: "使用 {value}",
                quota_failed: "残量を取得できません",
                quota_failed_login_expired: "残量を取得できません：ログインの期限切れ",
                quota_failed_token_refresh_pending: "残量を取得できません：トークンの更新待ち",
                reset_on_date: "{label}の枠は {when} にリセット",
                reset_at_time: "{label}の枠は {when} にリセット",
                date_format: "%-m月%-d日",
                quota_used: false,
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
                open_app_page: "開啟 {app} 頁面",
                add_provider: "新增供應商…",
                almost_out: "快用完",
                needs_attention: "需要處理",
                problem_service_down: "路由服務沒在執行（連接埠 {port}）",
                problem_attach_failed: "{app}：上次的{mode}沒能接上，已回到直連",
                problem_switch_failed: "{app} 沒切換成功：{reason}",
                problem_more: "還有 {count} 個問題，開啟 CC Switch 查看",
                tooltip_problem: "CC Switch · 需要處理：{problem}",
                feedback_switched: "{app} 已切換到 {name}，重新啟動 {app} 後生效",
                feedback_stack_default: "{app} 的預設供應商改為 {name}，重新啟動 {app} 後生效",
                feedback_profile: "已把專案「{name}」套用到 {app}",
                feedback_account_switched: "{app} 已切換到帳號 {name}，已開啟的 {app} 重新啟動後生效",
                header_accounts: "官方帳號",
                manage_accounts: "管理帳號…",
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
                tier_left: "{labelSp}剩餘 {value}%",
                tier_used: "{labelSp}已用 {value}%",
                tier_used_up: "{labelSp}已用完",
                balance: "餘額 {value}",
                plan_expired: "方案已過期",
                used_amount: "已使用 {value}",
                quota_failed: "額度查詢失敗",
                quota_failed_login_expired: "額度查詢失敗：登入已過期",
                quota_failed_token_refresh_pending: "額度查詢失敗：權杖待重新整理",
                reset_on_date: "{labelSp}額度 {when}重置",
                reset_at_time: "{labelSp}額度 {when} 重置",
                date_format: "%-m 月 %-d 日",
                quota_used: false,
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
                open_app_page: "打开 {app} 页面",
                add_provider: "添加供应商…",
                almost_out: "快用完",
                needs_attention: "需要处理",
                problem_service_down: "路由服务没在运行（端口 {port}）",
                problem_attach_failed: "{app}：上次的{mode}没能接上，已回到直连",
                problem_switch_failed: "{app} 没切换成功：{reason}",
                problem_more: "还有 {count} 个问题，打开 CC Switch 查看",
                tooltip_problem: "CC Switch · 需要处理：{problem}",
                feedback_switched: "{app} 已切换到 {name}，重启 {app} 后生效",
                feedback_stack_default: "{app} 的默认供应商改为 {name}，重启 {app} 后生效",
                feedback_profile: "已把项目「{name}」用到 {app}",
                feedback_account_switched: "{app} 已切换到账号 {name}，已打开的 {app} 重启后生效",
                header_accounts: "官方账号",
                manage_accounts: "管理账号…",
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
                tier_left: "{labelSp}剩余 {value}%",
                tier_used: "{labelSp}已用 {value}%",
                tier_used_up: "{labelSp}已用完",
                balance: "余额 {value}",
                plan_expired: "套餐已过期",
                used_amount: "已使用 {value}",
                quota_failed: "额度查询失败",
                quota_failed_login_expired: "额度查询失败：登录已过期",
                quota_failed_token_refresh_pending: "额度查询失败：令牌待刷新",
                reset_on_date: "{labelSp}额度 {when}重置",
                reset_at_time: "{labelSp}额度 {when} 重置",
                date_format: "%-m 月 %-d 日",
                quota_used: false,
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
    /// Antigravity：Gemini 一组（5 小时 + 每周）、Claude 和 GPT 共用一组、Pro 档另有 Argon 每周
    AgyGemini,
    AgyThirdParty,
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
            TierGroup::AgyGemini,
            &[
                crate::services::subscription_agy::TIER_AGY_GEMINI_FIVE_HOUR,
                crate::services::subscription_agy::TIER_AGY_GEMINI_WEEKLY,
            ],
        ),
        (
            TierGroup::AgyThirdParty,
            &[
                crate::services::subscription_agy::TIER_AGY_THIRD_PARTY_FIVE_HOUR,
                crate::services::subscription_agy::TIER_AGY_THIRD_PARTY_WEEKLY,
            ],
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
        // 模型名，不翻译（同前端 `subscription.agyGemini` 等）
        TierGroup::AgyGemini => "Gemini",
        TierGroup::AgyThirdParty => "Claude/GPT",
        TierGroup::AgyArgon => "Argon",
    }
}

#[derive(Debug, Clone, PartialEq)]
struct QuotaLine {
    text: String,
    /// 剩余百分比；余额没有总额时是 `INFINITY`，套餐过期是负数。
    left: f64,
    /// 档名（重置说明用；余额等没有档名）。
    label: Option<&'static str>,
    resets_at: Option<String>,
    /// 要上色的那段数值（还有余额时的金额，照卡片 `balanceLine` 的 `emphasis`）；其余为空。
    emphasis: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum QuotaFailure {
    /// 没有更具体的原因（脚本结果只有成功 / 失败）。
    Other,
    LoginExpired,
    /// 访问令牌过期、刷新令牌还在：客户端下次运行时自己会换新的。
    TokenRefreshPending,
}

#[derive(Debug, Clone, PartialEq)]
enum QuotaView {
    Lines(Vec<QuotaLine>),
    Failed(QuotaFailure),
}

struct TierEntry<'a> {
    name: &'a str,
    utilization: f64,
    resets_at: Option<String>,
}

fn tier_line(
    texts: &TrayTexts,
    label: &'static str,
    utilization: f64,
    resets_at: Option<String>,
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
        left,
        label: Some(label),
        resets_at,
        emphasis: None,
    }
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
            lines.push(tier_line(
                texts,
                tier_label(texts, group, entry.name),
                entry.utilization,
                entry.resets_at.clone(),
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
            name: tier.name.as_str(),
            utilization: tier.utilization,
            resets_at: tier.resets_at.clone(),
        })
        .collect();
    let lines = grouped_tier_lines(texts, &entries);
    (!lines.is_empty()).then_some(QuotaView::Lines(lines))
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
            left: -1.0,
            label: None,
            resets_at: None,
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
        return Some(tier_line(texts, texts.tier_premium, utilization, None));
    }
    if let Some(remaining) = data.remaining {
        // 余额不提示「快用完」，只有用完才算（和卡片 `quotaRules.balanceLine` 一致）；
        // 用完也照写金额（欠费就是负数，#8812），整行变色、金额不另上绿色
        let left = if remaining <= 0.0 { 0.0 } else { f64::INFINITY };
        let value = amount(remaining, unit);
        let text = fill(texts.balance, &[("value", &value)]);
        let emphasis = (remaining > 0.0).then_some(value);
        return Some(QuotaLine {
            text,
            left,
            label: None,
            resets_at: None,
            emphasis,
        });
    }
    data.used.map(|used| QuotaLine {
        text: fill(texts.used_amount, &[("value", &amount(used, unit))]),
        left: f64::INFINITY,
        label: None,
        resets_at: None,
        emphasis: None,
    })
}

fn format_script_result(
    texts: &TrayTexts,
    result: &crate::provider::UsageResult,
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
    (!lines.is_empty()).then_some(QuotaView::Lines(lines))
}

fn worst_left(lines: &[QuotaLine]) -> f64 {
    lines
        .iter()
        .map(|line| line.left)
        .fold(f64::INFINITY, f64::min)
}

/// 应用行标题里的额度：`(文字, 快用完)`。每档都写（#8011：只留剩余最少的两档时，
/// 5 小时 / 周 / 月三档的 5 小时几乎总被挤掉）。查询失败时标题不写额度，原因写在子菜单里。
fn quota_title(view: &QuotaView) -> Option<(String, bool)> {
    let QuotaView::Lines(lines) = view else {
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
                    QuotaFailure::Other => texts.quota_failed,
                }
                .to_string(),
            )
        }
        QuotaView::Lines(lines) => lines,
    };
    let worst = lines
        .iter()
        .filter(|line| line.left < WARN_BELOW_PERCENT)
        .min_by(|a, b| {
            a.left
                .partial_cmp(&b.left)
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
    /// 客户端自己登录的官方订阅：和供应商卡片读写同一份应用级订阅缓存。
    Subscription,
    Script,
}

/// Keep the tray's refresh and display paths on the same credentials and toggle.
fn tray_usage_source(app_type: &AppType, provider: &Provider) -> Option<TrayUsageSource> {
    // 绑了托管账号的卡（Codex、Claude 官方、Grok 官方、xAI OAuth）按账号取额度
    let bound = match app_type {
        // xAI OAuth 卡在哪个应用下都按 xAI 账号取（同卡片），聚合成员也一样（#9899）
        _ if provider.is_xai_oauth() => {
            xai_oauth_account_id(provider).map(TrayUsageSource::XaiAccount)
        }
        AppType::Codex => managed_codex_account_id(provider).map(TrayUsageSource::ManagedCodex),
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
    if let Some(TrayUsageSource::ManagedCodex(account_id)) = source {
        // No fallback: a missing account snapshot must not display another
        // account's quota from a provider cache or the CLI subscription cache.
        return usage_cache
            .with_codex_oauth(account_id, |quota| format_subscription_quota(texts, quota))
            .flatten();
    }
    if let Some(TrayUsageSource::ClaudeAccount(account_id)) = source {
        // 同上：没查到这个号就不显示，不回落到默认登录的应用级缓存。
        return usage_cache
            .with_claude_account(account_id, |quota| format_subscription_quota(texts, quota))
            .flatten();
    }
    if let Some(TrayUsageSource::XaiAccount(account_id)) = source {
        // 同上：没查到这个号就不显示，不回落到 Grok CLI 登录的应用级缓存。
        return usage_cache
            .with_xai_account(account_id, |quota| format_subscription_quota(texts, quota))
            .flatten();
    }
    if source == Some(&TrayUsageSource::Subscription) {
        // 只读订阅缓存：卡片查到的和托盘悬停查到的都写在这里，两边不会各说各的。
        return usage_cache
            .with_subscription(app_type, |quota| format_subscription_quota(texts, quota))
            .flatten();
    }
    source?;
    // 脚本缓存（Copilot/coding_plan/balance/自定义脚本），借用访问避免克隆整条 UsageResult。
    usage_cache
        .with_script(app_type, provider_id, |result| {
            format_script_result(texts, result)
        })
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
                || matches!(api_format, Some("openai_chat" | "anthropic"))
                || provider
                    .settings_config
                    .get("config")
                    .and_then(|config| config.as_str())
                    .and_then(codex_wire_api)
                    .is_some_and(|wire_api| {
                        crate::codex_config::is_chat_wire_api(&wire_api)
                            || crate::codex_config::is_anthropic_wire_api(&wire_api)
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
}

#[derive(Debug, Clone, PartialEq)]
struct ProviderEntry {
    id: String,
    name: String,
    /// 同名时补在名字后面的区分词（备注或网址）。
    hint: Option<String>,
    needs_routing: bool,
    official: bool,
    blocked_from_routing: bool,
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

    /// 这个应用现在靠路由服务：路由 / 聚合中。
    fn uses_service(&self) -> bool {
        match self.mode {
            TrayMode::Route | TrayMode::Failover | TrayMode::Stack => true,
            TrayMode::Direct => false,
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
}

impl TrayAccountLabels {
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
        }
    }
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

fn provider_entry(
    app: &AppType,
    provider: &Provider,
    accounts: &TrayAccountLabels,
) -> ProviderEntry {
    ProviderEntry {
        id: provider.id.clone(),
        name: provider.name.clone(),
        hint: provider_hint(app, provider, accounts),
        needs_routing: provider_needs_routing(app, provider),
        official: is_official_account(app, provider),
        blocked_from_routing: blocked_from_routing(app, provider),
    }
}

fn tray_mode(app_state: &AppState, app: &AppType) -> TrayMode {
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
    let providers: Vec<ProviderEntry> = sort_providers(&rows)
        .into_iter()
        .map(|(_, provider)| provider_entry(app, provider, accounts))
        .collect();
    // 代理模式下是代理路由到的那家（含故障转移切过去的）。
    let current_id = crate::mode::current::provider_for(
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
    });
    let mode = tray_mode(app_state, app);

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
        quota,
        service_down: false,
        needs_attention: false,
        profiles,
    };
    snapshot.service_down = service_running == Some(false) && snapshot.uses_service();
    Ok(snapshot)
}

// ─── Antigravity 官方账号 ─────────────────────────────────────────────────────

/// Antigravity 在托盘里列的是授权中心的官方账号，不是供应商卡片（它的卡片只能「打开终端」）：
/// 勾着的是 agy 现在登着的号，点一个号就把 agy 的全局登录切过去（和授权中心的切号同一个操作）；
/// 每个号的额度用它自己的令牌查，不用先切号。没有收录账号时这一节不出现。
fn is_account_section(app: &AppType) -> bool {
    *app == AppType::Agy
}

fn agy_quota_view(
    usage_cache: &UsageCache,
    texts: &TrayTexts,
    account_id: &str,
) -> Option<QuotaView> {
    usage_cache
        .with_agy_account(account_id, |quota| format_subscription_quota(texts, quota))
        .flatten()
}

/// 账号表 → 应用快照。`quota_of` 取某个号的额度（单测里不经缓存）。
fn agy_snapshot(
    status: Option<crate::services::agy_account::AgyAccountStatus>,
    quota_of: impl Fn(&str) -> Option<QuotaView>,
) -> Option<AppSnapshot> {
    let status = status.filter(|status| status.supported && !status.accounts.is_empty())?;
    let current_id = status
        .current_account_id
        .filter(|id| status.accounts.iter().any(|account| account.id == *id));
    let providers = status
        .accounts
        .iter()
        .map(|account| ProviderEntry {
            id: account.id.clone(),
            name: account.label(),
            hint: None,
            needs_routing: false,
            official: true,
            blocked_from_routing: false,
        })
        .collect();
    let quota = current_id.as_deref().and_then(&quota_of);
    Some(AppSnapshot {
        app: AppType::Agy,
        mode: TrayMode::Direct,
        providers,
        current_id,
        queue: Vec::new(),
        stack_members: Vec::new(),
        quota,
        service_down: false,
        needs_attention: false,
        profiles: None,
    })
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
    let mut failures = SWITCH_FAILURES.lock_recover();
    failures.retain(|failure| failure.app != *app);
    failures.push(SwitchFailure {
        app: app.clone(),
        reason,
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
                problems.push(TrayProblem::SwitchFailed {
                    app: failure.app.clone(),
                    reason: failure.reason.clone(),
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
    /// Codex / Gemini CLI / Grok Build 直连切换，或 Claude Desktop 切换。
    Switched { app: AppType, name: String },
    /// 聚合换默认：发布给客户端的模型列表跟着变。
    StackDefault { app: AppType, name: String },
    /// 应用项目：同时改了供应商、MCP、Skills、提示词。
    ProfileApplied { app: AppType, name: String },
    /// 切了官方账号、客户端正开着：开着的还用原账号。
    AccountSwitched { app: AppType, name: String },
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
        TrayMode::Direct | TrayMode::Route | TrayMode::Stack if *app == AppType::ClaudeDesktop => {
            Some(TrayFeedback::Switched {
                app: app.clone(),
                name,
            })
        }
        TrayMode::Direct
            if matches!(app, AppType::Codex | AppType::Gemini | AppType::GrokBuild) =>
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
        TrayFeedback::AccountSwitched { app, name } => (texts.feedback_account_switched, app, name),
    };
    fill(
        template,
        &[
            ("app", app.display_name()),
            ("name", &truncate_chars(name, MAX_NAME_CHARS)),
        ],
    )
}

/// 菜单上会自己过时的那部分：问题区、反馈行、账号副标题、「退出」写不写后果。
#[derive(Debug, Clone, Default, PartialEq)]
struct MenuStatus {
    problems: Vec<TrayProblem>,
    feedback: Option<TrayFeedback>,
    routing_in_use: bool,
    /// 自动更新已下好、待安装的版本。
    update_ready: Option<String>,
    /// 授权中心切号或代理令牌失效也会改变副标题，不能只比较路由状态。
    provider_hints: Vec<(AppType, String, Option<String>)>,
    /// agy 现在登着的号：在授权中心或 agy 里换了号，勾要跟着挪。
    agy_current: Option<String>,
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
    }
}

/// 托盘 / 面板里「重启并更新」的事件 id。
const INSTALL_UPDATE_ID: &str = "app_update:install";
/// 打开授权中心（官方账号在那里添加、删除）。
const AUTH_PAGE_NAV_ID: &str = "nav:page:auth";

fn problem_id(problem: &TrayProblem) -> String {
    match problem {
        TrayProblem::ServiceDown { .. } => "nav:settings:routing".to_string(),
        TrayProblem::AttachFailed { app, .. } => format!("nav:app:{}:attach", app.as_str()),
        // 账号区切号失败：原因（登录失效、钥匙串写不进去）要到授权中心处理
        TrayProblem::SwitchFailed { app, .. } if is_account_section(app) => {
            AUTH_PAGE_NAV_ID.to_string()
        }
        TrayProblem::SwitchFailed { app, .. } => format!("nav:app:{}:failed", app.as_str()),
    }
}

/// 应用行标题：`<应用全称> · [模式词 · ]<在用供应商>[ · <额度>][ · 快用完][ · 需要处理]`。
fn app_row_title(texts: &TrayTexts, snapshot: &AppSnapshot) -> String {
    let mut parts: Vec<String> = vec![snapshot.app.display_name().to_string()];
    let current = snapshot.current();
    let mode_word = match snapshot.mode {
        TrayMode::Route | TrayMode::Failover => Some(texts.mode_route),
        TrayMode::Stack => Some(texts.mode_stack),
        TrayMode::Direct => None,
    };
    if let Some(word) = mode_word {
        parts.push(word.to_string());
    }
    if let Some(provider) = current {
        parts.push(truncate_chars(&provider.name, MAX_NAME_CHARS));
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
                            format!("{name}{}", texts.official_blocked_suffix),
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
    }
}

fn app_children(
    texts: &TrayTexts,
    snapshot: &AppSnapshot,
    now: chrono::DateTime<chrono::Local>,
) -> Vec<TrayEntry> {
    let app = snapshot.app.as_str();
    let mut children = Vec::new();

    let header = match snapshot.mode {
        TrayMode::Direct if is_account_section(&snapshot.app) => {
            Some(texts.header_accounts.to_string())
        }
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
    if is_account_section(&snapshot.app) {
        // 账号在授权中心添加、删除
        children.push(TrayEntry::item(AUTH_PAGE_NAV_ID, texts.manage_accounts));
    } else {
        children.push(TrayEntry::item(
            format!("nav:app:{app}"),
            fill(texts.open_app_page, &[("app", snapshot.app.display_name())]),
        ));
    }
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

    if !apps.is_empty() {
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
    let visible_apps = settings.visible_apps.clone().unwrap_or_default();
    let running = service_running(app_state);
    let profiles = if settings.show_profile_switcher {
        app_state.db.get_all_profiles()?
    } else {
        Vec::new()
    };

    let accounts = TrayAccountLabels::load_from_disk(&crate::config::get_app_config_dir());
    let mut snapshots = Vec::new();
    for app in TRAY_APPS.iter().filter(|app| visible_apps.is_visible(app)) {
        snapshots.push(collect_app_snapshot(
            app_state, texts, &settings, app, running, &profiles, &accounts,
        )?);
    }
    if visible_apps.is_visible(&AppType::Agy) {
        let status = crate::services::agy_account::last_known_status();
        snapshots.extend(agy_snapshot(status, |id| {
            agy_quota_view(&app_state.usage_cache, texts, id)
        }));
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
        agy_current: snapshots
            .iter()
            .find(|snapshot| is_account_section(&snapshot.app))
            .and_then(|snapshot| snapshot.current_id.clone()),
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
    /// 直连 / 路由 / 聚合。
    pub mode: &'static str,
    /// 同一模式的机器可读值（`direct` / `route` / `stack`），面板按它给模式名上主题色。
    pub mode_kind: &'static str,
    /// 子面板标题下的说明（「路由 · 故障转移开启中」等）。
    pub header: Option<String>,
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
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PanelQuotaLine {
    pub text: String,
    /// 剩余百分比（0–100）；余额这种没有总额的为空，不画进度条。
    pub left: Option<f64>,
    pub warn: bool,
    /// 这一档什么时候重置（ISO 8601），前端按本地时间写。
    pub resets_at: Option<String>,
    /// `text` 里要上绿色的那段数值（还有余额时的金额）；其余为空。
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
    pub icon: Option<String>,
    pub icon_color: Option<String>,
    pub quota: Option<PanelQuota>,
}

fn panel_quota(
    texts: &TrayTexts,
    view: &QuotaView,
    now: chrono::DateTime<chrono::Local>,
    reset_credits: Option<usize>,
) -> PanelQuota {
    match view {
        QuotaView::Lines(lines) => PanelQuota {
            lines: lines
                .iter()
                .map(|line| PanelQuotaLine {
                    text: line.text.clone(),
                    left: line.left.is_finite().then(|| line.left.clamp(0.0, 100.0)),
                    warn: line.left < WARN_BELOW_PERCENT,
                    resets_at: line.resets_at.clone(),
                    emphasis: line.emphasis.clone(),
                })
                .collect(),
            note: None,
            reset_credits,
        },
        QuotaView::Failed(_) => PanelQuota {
            lines: Vec::new(),
            note: quota_note(texts, view, now),
            reset_credits: None,
        },
    }
}

/// 缓存里 ChatGPT 订阅（客户端登录或托管 Codex 账号）还能用几次额度重置。
fn cached_reset_credits(
    usage_cache: &UsageCache,
    app_type: &AppType,
    source: Option<&TrayUsageSource>,
) -> Option<usize> {
    let count = |quota: &crate::services::subscription::SubscriptionQuota| {
        quota
            .reset_credits
            .as_ref()
            .map(|credits| credits.expires_at.len())
    };
    match source? {
        TrayUsageSource::ManagedCodex(account_id) => {
            usage_cache.with_codex_oauth(account_id, count).flatten()
        }
        TrayUsageSource::Subscription => usage_cache.with_subscription(app_type, count).flatten(),
        TrayUsageSource::ClaudeAccount(_)
        | TrayUsageSource::XaiAccount(_)
        | TrayUsageSource::Script => None,
    }
}

/// 菜单 id 里带的供应商 id：`prov:<应用>:<id>`、`nav:needs:<应用>:<id>`、`info:<应用>:blocked:<id>`。
fn row_provider_id<'a>(id: &'a str, app: &str) -> Option<&'a str> {
    id.strip_prefix(&format!("prov:{app}:"))
        .or_else(|| id.strip_prefix(&format!("nav:needs:{app}:")))
        .or_else(|| id.strip_prefix(&format!("info:{app}:blocked:")))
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
                if is_account_section(&snapshot.app) {
                    let account = snapshot.providers.iter().find(|p| p.id == provider_id)?;
                    return Some(PanelProvider {
                        name: account.name.clone(),
                        hint: None,
                        icon: Some("google".to_string()),
                        icon_color: None,
                        quota: agy_quota_view(usage_cache, texts, provider_id)
                            .map(|view| panel_quota(texts, &view, now, None)),
                    });
                }
                let provider = rows.get(provider_id)?;
                let source = tray_usage_source(&snapshot.app, provider);
                Some(PanelProvider {
                    name: provider.name.clone(),
                    hint: snapshot
                        .providers
                        .iter()
                        .find(|entry| entry.id == provider_id)
                        .and_then(|entry| entry.hint.clone()),
                    icon: provider.icon.clone(),
                    icon_color: provider.icon_color.clone(),
                    quota: cached_usage_view(
                        usage_cache,
                        texts,
                        &snapshot.app,
                        provider_id,
                        source.as_ref(),
                    )
                    .map(|view| {
                        let credits =
                            cached_reset_credits(usage_cache, &snapshot.app, source.as_ref());
                        panel_quota(texts, &view, now, credits)
                    }),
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
        let accounts = is_account_section(&snapshot.app);
        // 账号区的行是授权中心的账号，不读供应商表
        let providers = if accounts {
            indexmap::IndexMap::new()
        } else {
            app_state.db.get_provider_rows(&snapshot.app)?.readable
        };
        let (header, rows) = panel_rows(&app_state.usage_cache, &texts, snapshot, &providers, now);
        let credits = snapshot
            .current_id
            .as_deref()
            .and_then(|id| providers.get(id))
            .and_then(|provider| {
                let source = tray_usage_source(&snapshot.app, provider);
                cached_reset_credits(&app_state.usage_cache, &snapshot.app, source.as_ref())
            });
        let quota = snapshot
            .quota
            .as_ref()
            .map(|view| panel_quota(&texts, view, now, credits));
        apps.push(PanelApp {
            app: app.to_string(),
            name: snapshot.app.display_name(),
            current: snapshot.current().map(|p| p.name.clone()),
            mode: match snapshot.mode {
                TrayMode::Direct if accounts => texts.header_accounts,
                TrayMode::Direct => texts.header_direct,
                TrayMode::Route | TrayMode::Failover => texts.mode_route,
                TrayMode::Stack => texts.mode_stack,
            },
            mode_kind: match snapshot.mode {
                TrayMode::Direct => "direct",
                TrayMode::Route | TrayMode::Failover => "route",
                TrayMode::Stack => "stack",
            },
            header,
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

/// 悬停提示：平时 `CC Switch`，出问题时 `CC Switch · 需要处理：<问题区第一条>`。额度不算问题。
fn tray_tooltip(texts: &TrayTexts, problems: &[TrayProblem]) -> String {
    match problems.first() {
        None => "CC Switch".to_string(),
        Some(problem) => truncate_chars(
            &fill(
                texts.tooltip_problem,
                &[("problem", &problem_text(texts, problem))],
            ),
            MAX_TOOLTIP_CHARS,
        ),
    }
}

/// 现在托盘上的（有没有圆点，悬停提示）；`None` = 托盘图标还没建好，还是建图标时的样子。
static APPLIED_INDICATOR: Mutex<Option<(bool, String)>> = Mutex::new(None);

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
    let icon_changed = {
        let mut applied = APPLIED_INDICATOR.lock_recover();
        if applied.as_ref() == Some(&(has_dot, tooltip.clone())) {
            return;
        }
        let changed = applied.as_ref().map_or(has_dot, |(dot, _)| *dot != has_dot);
        *applied = Some((has_dot, tooltip.clone()));
        changed
    };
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
    if TRAY_TOOLTIP_ENABLED {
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

/// 悬停到托盘图标时：账号副标题、问题区或反馈行变了就重建菜单。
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
    /// 全局页面（`auth`：授权中心）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub page: Option<String>,
}

impl TrayNavigation {
    fn is_empty(&self) -> bool {
        self.app.is_none() && self.section.is_none() && self.page.is_none()
    }
}

/// 等主界面来取的导航：轻量模式下窗口是新建的，事件发出去时前端可能还没开始监听。
static PENDING_NAVIGATION: Mutex<Option<TrayNavigation>> = Mutex::new(None);

/// 解析 `nav:…` 菜单 id：`nav:main`、`nav:settings:<分组>`、`nav:app:<应用>[:…]`、
/// `nav:add:<应用>`、`nav:needs:<应用>:<供应商 id>`、`nav:page:auth`。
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
        "page" if target == Some("auth") => TrayNavigation {
            page: Some("auth".to_string()),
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
    if navigation.page.as_deref() == Some("auth") {
        // 账号区切号失败的问题行指向授权中心
        clear_app_problems(&AppType::Agy);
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
    if is_account_section(&app_type) {
        handle_agy_account_click(app, provider_id.to_string());
        return true;
    }
    log::info!("托盘切换 {} 到 {provider_id}", app_type.display_name());
    let app_handle = app.clone();
    let provider_id = provider_id.to_string();
    tauri::async_runtime::spawn_blocking(move || {
        match handle_provider_click(&app_handle, &app_type, &provider_id) {
            Ok(ClickOutcome::Switched { mode, name }) => {
                clear_app_problems(&app_type);
                if let Some(feedback) = switch_feedback(&app_type, mode, name) {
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

/// 点了一个 Antigravity 账号：把 agy 的全局登录切过去（和授权中心切号同一个操作）。
/// agy 正开着时说一句：开着的 agy 还用原账号，续期时还可能把原账号写回去。
fn handle_agy_account_click(app: &tauri::AppHandle, account_id: String) {
    log::info!("托盘切换 Antigravity 账号到 {account_id}");
    let app_handle = app.clone();
    tauri::async_runtime::spawn(async move {
        let Some(state) = app_handle.try_state::<crate::commands::AgyAccountState>() else {
            return;
        };
        let manager = std::sync::Arc::clone(&state.0);
        let before = crate::services::agy_account::last_known_status();
        let previous_id = before
            .as_ref()
            .and_then(|status| status.current_account_id.clone());
        let was_current = previous_id.as_deref() == Some(account_id.as_str());
        let name = before
            .as_ref()
            .and_then(|status| {
                status
                    .accounts
                    .iter()
                    .find(|account| account.id == account_id)
            })
            .map(|account| account.label())
            .unwrap_or_else(|| account_id.clone());
        match manager.switch_to(&account_id).await {
            Ok(()) => {
                clear_app_problems(&AppType::Agy);
                if let Some(prev_id) = previous_id.as_deref().filter(|id| *id != account_id) {
                    restore_inactive_agy_account_quota(&app_handle, &manager, prev_id).await;
                }
                let running = !was_current
                    && tokio::task::spawn_blocking(crate::services::agy_account::agy_running)
                        .await
                        .unwrap_or(false);
                if running {
                    record_feedback(
                        &app_handle,
                        TrayFeedback::AccountSwitched {
                            app: AppType::Agy,
                            name,
                        },
                    );
                }
            }
            Err(e) => {
                log::error!("托盘切换 Antigravity 账号失败: {e}");
                record_switch_failure(&AppType::Agy, e.to_string());
            }
        }
        // 打勾项点了会自己翻转勾选：成功、没动、失败都要按实际状态重建。
        let app = app_handle.clone();
        let _ = tauri::async_runtime::spawn_blocking(move || refresh_tray_menu(&app)).await;
    });
}

enum ClickOutcome {
    /// 切过去了；`mode` 是点击时的模式，决定要不要出反馈行。
    Switched { mode: TrayMode, name: String },
    /// 已经在用 / 故障转移开着（只读）：什么都不做。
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
    let current = crate::mode::current::provider_for(
        &state.db,
        app_type,
        crate::mode::current::Purpose::InUse,
    )?;
    if current.as_deref() == Some(provider_id) {
        return Ok(ClickOutcome::Unchanged);
    }
    let mode = tray_mode(state, app_type);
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
    crate::services::ProviderService::switch(state, app_type.clone(), provider_id)?;
    Ok(ClickOutcome::Switched {
        mode,
        name: provider.name,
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
    if let Err(e) = app.emit("proxy-flags-changed", event_data.clone()) {
        log::error!("发射 proxy-flags-changed 事件失败: {e}");
    }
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
        crate::tray_panel::OPEN_PANEL_ID => crate::tray_panel::show_at_cursor(app),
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
/// 未保存开关时与卡片一致默认启用。Antigravity 账号区另算：在用的号在允许
/// 自动查询时按 `AGY_TRAY_QUOTA_REUSE` 问 agy，其余的号（以及关掉「自动查询
/// 额度」时的在用号）只读最后一次查到的（`refresh_agy_accounts`）。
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
    let visible_apps = settings.visible_apps.unwrap_or_default();
    let official_manual_only = settings.official_quota_manual_only;

    let mut usage_futures = Vec::new();

    for app_type in TRAY_APPS.iter() {
        if !visible_apps.is_visible(app_type) {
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
                    TrayUsageSource::Subscription => {
                        crate::commands::get_subscription_quota(app_clone, state, app_str)
                            .await
                            .map(|_| ())
                    }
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

    let agy = async {
        if visible_apps.is_visible(&AppType::Agy) {
            refresh_agy_accounts(app, official_manual_only).await;
        }
    };
    futures::join!(join_all(usage_futures), agy);
}

/// 托盘替 agy 当前登录的号查额度时，这么久内查过就不再起 agy（`/usage` 要启动 agy，七八秒）。
const AGY_TRAY_QUOTA_REUSE: std::time::Duration = std::time::Duration::from_secs(5 * 60);

/// 托盘刷新单个 Antigravity 账号额度时要走哪一路。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AgyTrayQuotaAction {
    /// 只读本地保存的最后一次额度（不拉起 agy，不发请求）。
    CachedOnly,
    /// 当前登着的号且允许自动查询：问 agy 的 `/usage`（按 `AGY_TRAY_QUOTA_REUSE` 复用）。
    Live,
}

/// 决定托盘刷新某个 Antigravity 账号时的动作：
/// `requires_reauth` 的账号返回 `None` 跳过；「自动查询额度」关着或不是当前登录的号一律只读已保存快照。
fn agy_tray_quota_action(
    account: &crate::services::agy_account::AgyAccount,
    current_account_id: Option<&str>,
    official_manual_only: bool,
) -> Option<AgyTrayQuotaAction> {
    if account.requires_reauth {
        return None;
    }
    let is_current = current_account_id == Some(account.id.as_str());
    Some(if !official_manual_only && is_current {
        AgyTrayQuotaAction::Live
    } else {
        AgyTrayQuotaAction::CachedOnly
    })
}

/// 本地保存的 `last_quota` 要不要补进进程内的托盘缓存：
/// 只回填成功快照；缓存为空、只有无时间戳的占位失败（如 `NotFound`），或保存的快照更新时
/// 才写入。非当前登录的账号不能再实时查询，缓存里若还留着切走前的失败结果，一律回退到
/// 最后一次成功快照；当前登录账号（手动模式）仍保留更新的失败状态，避免悬停托盘把刚手动
/// 刷出的失败盖掉。
fn should_hydrate_agy_cached_quota(
    usage_cache: &UsageCache,
    account_id: &str,
    saved: &crate::services::subscription::SubscriptionQuota,
    is_current: bool,
) -> bool {
    if !saved.success {
        return false;
    }
    usage_cache
        .with_agy_account(account_id, |existing| {
            saved.queried_at > existing.queried_at
                || (!existing.success && (!is_current || existing.queried_at.is_none()))
        })
        .unwrap_or(true)
}

/// 把本地保存的 `last_quota` 同步进托盘缓存，返回缓存是否发生可见变化。
/// 非当前账号若从未成功保存过快照（`saved` 为空或非成功），且缓存里还留着切走前的失败结果，
/// 则清掉该失败项，避免托盘一直卡在失败态。
fn sync_agy_cached_quota(
    usage_cache: &UsageCache,
    account_id: String,
    saved: Option<crate::services::subscription::SubscriptionQuota>,
    is_current: bool,
) -> bool {
    use crate::services::subscription::CredentialStatus;

    match saved {
        Some(quota) if quota.success => {
            if should_hydrate_agy_cached_quota(usage_cache, &account_id, &quota, is_current) {
                usage_cache.put_agy_account(account_id, quota);
                return true;
            }
            false
        }
        _ if !is_current => {
            let stale_failure = usage_cache
                .with_agy_account(&account_id, |existing| {
                    !existing.success
                        && !matches!(
                            existing.credential_status,
                            CredentialStatus::NotFound | CredentialStatus::ParseError
                        )
                })
                .unwrap_or(false);
            if stale_failure {
                usage_cache.invalidate_agy_account(&account_id);
                return true;
            }
            false
        }
        _ => false,
    }
}

/// 切走 Antigravity 账号后，若原账号在托盘缓存里还留着失败状态，立刻回退到它最后一次成功的
/// 本地快照（从未成功过则清掉失败态），返回缓存是否变化。
pub(crate) async fn restore_inactive_agy_account_quota(
    app: &tauri::AppHandle,
    manager: &crate::services::agy_account::AgyAccountManager,
    account_id: &str,
) -> bool {
    let Some(app_state) = app.try_state::<AppState>() else {
        return false;
    };
    let has_failure = app_state
        .usage_cache
        .with_agy_account(account_id, |existing| !existing.success)
        .unwrap_or(false);
    if !has_failure {
        return false;
    }
    let saved = manager.last_quota(account_id).await;
    sync_agy_cached_quota(&app_state.usage_cache, account_id.to_string(), saved, false)
}

/// 按账号表刷新托盘的 Antigravity 额度缓存：
/// `requires_reauth` 的账号跳过；非当前登录或关掉「自动查询额度」时只读 `read_saved` 补进
/// `usage_cache`；允许自动查询的当前登录账号调 `query_live`。每条写入后立刻调 `on_updated`，
/// 避免慢速 `/usage` 拖慢其他账号本地快照的展示。
async fn refresh_agy_account_quotas<RS, RSFut, QL, QLFut>(
    usage_cache: &UsageCache,
    status: crate::services::agy_account::AgyAccountStatus,
    official_manual_only: bool,
    read_saved: RS,
    query_live: QL,
    on_updated: impl Fn(),
) where
    RS: Fn(String) -> RSFut,
    RSFut: std::future::Future<Output = Option<crate::services::subscription::SubscriptionQuota>>,
    QL: Fn(String) -> QLFut,
    QLFut: std::future::Future<
        Output = Result<crate::services::subscription::SubscriptionQuota, String>,
    >,
{
    use futures::future::join_all;

    let current_account_id = status.current_account_id.as_deref();
    let read_saved = &read_saved;
    let query_live = &query_live;
    let on_updated = &on_updated;
    let queries = status.accounts.into_iter().filter_map(|account| {
        let action = agy_tray_quota_action(&account, current_account_id, official_manual_only)?;
        let is_current = current_account_id == Some(account.id.as_str());
        let account_id = account.id;
        Some(async move {
            match action {
                AgyTrayQuotaAction::CachedOnly => {
                    let saved = read_saved(account_id.clone()).await;
                    if sync_agy_cached_quota(usage_cache, account_id, saved, is_current) {
                        on_updated();
                    }
                }
                AgyTrayQuotaAction::Live => match query_live(account_id.clone()).await {
                    Ok(quota) => {
                        usage_cache.put_agy_account(account_id, quota);
                        on_updated();
                    }
                    Err(e) => {
                        log::debug!("[Tray] 刷新 Antigravity 账号 {account_id} 额度失败: {e}")
                    }
                },
            }
        })
    });
    join_all(queries).await;
}

/// 托盘的 Antigravity 账号区：先读一次钥匙串（agy 现在登着哪个号、有没有收进新号），
/// 再取每个号的额度：在用的号在允许自动查询时问 agy 的 `/usage`，别的号以及关掉
/// 「自动查询额度」时只读本地保存的最后一次结果（不起 agy、不发请求），需要重新登录的号跳过。
/// 没收录过账号时什么都不做，不碰钥匙串。
async fn refresh_agy_accounts(app: &tauri::AppHandle, official_manual_only: bool) {
    if !crate::services::agy_account::keychain::supported()
        || crate::services::agy_account::last_known_status()
            .is_none_or(|status| status.accounts.is_empty())
    {
        return;
    }
    let Some(state) = app.try_state::<crate::commands::AgyAccountState>() else {
        return;
    };
    let manager = std::sync::Arc::clone(&state.0);
    let status = match manager.status().await {
        Ok(status) => status,
        Err(e) => {
            log::debug!("[Tray] 读取 Antigravity 账号失败: {e}");
            return;
        }
    };
    // 在 agy 里或授权中心换过号：勾跟着挪（状态没变就不重建）
    schedule_tray_status_check(app);

    let Some(app_state) = app.try_state::<AppState>() else {
        return;
    };
    refresh_agy_account_quotas(
        &app_state.usage_cache,
        status,
        official_manual_only,
        |account_id| {
            let manager = std::sync::Arc::clone(&manager);
            async move { manager.last_quota(&account_id).await }
        },
        |account_id| {
            let manager = std::sync::Arc::clone(&manager);
            async move {
                crate::commands::agy_quota(&manager, Some(&account_id), AGY_TRAY_QUOTA_REUSE).await
            }
        },
        || schedule_tray_refresh(app),
    )
    .await;
}

/// 这一路额度查询打的是不是官方账号的接口。托管 Codex、Claude 账号、客户端订阅都是；
/// 脚本路径里 GitHub Copilot 卡（查 Copilot 账号用量）和官方订阅模板（xAI OAuth 查
/// SuperGrok 账号额度）也是，其余脚本是第三方余额 / 套餐查询。
fn queries_official_account(source: &TrayUsageSource, provider: &Provider) -> bool {
    match source {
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
    let visible_apps = settings.visible_apps.unwrap_or_default();
    let official_manual_only = settings.official_quota_manual_only;
    let mut due = Vec::new();
    for app_type in TRAY_APPS.iter().filter(|app| visible_apps.is_visible(app)) {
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
                .unwrap_or(0);
            if interval_minutes == 0 {
                continue;
            }
            let interval = std::time::Duration::from_secs(interval_minutes * 60);
            let cached = app_state
                .usage_cache
                .with_script(app_type, id, |_| ())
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
