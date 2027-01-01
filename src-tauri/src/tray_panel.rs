//! 托盘面板：Windows 右键点托盘图标、macOS 左右键点图标时，在图标旁弹出一块玻璃面板，
//! 列出各应用和在用的供应商；Windows 左键点图标始终打开主界面。
//! 悬停 / 点一个应用，在旁边展开它的供应商子面板，可搜索、切换。
//!
//! - macOS：窗口透明，按前端回报的卡片位置在网页下面垫原生玻璃——macOS 26 用
//!   `NSGlassEffectView`（Liquid Glass），更早的系统用 `NSVisualEffectView` 的 Popover 材质。
//!   两块卡片各垫一块，中间留缝。
//! - Windows：固定透明画布，网页只为卡片绘制不透明背景，两块卡片并成两栏；
//!   原生窗口区域跟随卡片裁剪，画布其余部分透明且不拦截鼠标。
//! - Linux：从 AppIndicator 原生菜单打开面板。支持背景模糊的 Wayland 合成器使用原生模糊，
//!   其余情况使用实色画布。
//!
//! 面板只换了外观：每一行沿用原生菜单的事件 id，点击走 `tray::handle_tray_menu_event`，
//! 切换、路由、故障转移的行为和原生菜单一致。面板按需创建，失焦即隐藏。
//! 轻量模式下会销毁窗口（`release_if_lightweight`）以释放 WebView 进程，下次打开时重建。

use crate::sync_utils::MutexExt;

#[cfg(target_os = "linux")]
mod wayland_blur;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager, WebviewUrl, WebviewWindow, WebviewWindowBuilder};

use crate::store::AppState;

pub const PANEL_LABEL: &str = "tray-panel";
/// Linux 原生菜单里「打开快捷面板」的事件 id。
pub const OPEN_PANEL_ID: &str = "panel:open";
/// 点托盘图标出原生菜单还是面板。Linux 只能出原生菜单；其它平台默认出面板，
/// 设置里打开「原生托盘菜单」（`native_tray_menu`）就挂回原生菜单，不再出面板。
pub fn uses_native_menu() -> bool {
    cfg!(target_os = "linux") || crate::settings::get_settings().native_tray_menu
}

/// 弹出前发给面板：带上这次的方位，前端据此排版后回报尺寸（`tray_panel_layout`）。
const SHOW_EVENT: &str = "tray-panel-show";
#[cfg(target_os = "linux")]
const GLASS_EVENT: &str = "tray-panel-glass";
/// 收起时发给面板：让隐藏态下的用量页暂停定时轮询。
const HIDE_EVENT: &str = "tray-panel-hide";
/// 托盘状态变了（切换、额度、问题区），面板重新取数据。
const CHANGED_EVENT: &str = "tray-panel-changed";

const MAIN_WIDTH: f64 = 320.0;
const SUB_WIDTH: f64 = 300.0;
/// 面板离托盘图标的距离、离屏幕边缘至少留的距离（逻辑像素）。
const ICON_GAP: f64 = 6.0;
const SCREEN_MARGIN: f64 = 8.0;
/// 前端没在这段时间内回报尺寸时，按上次的尺寸显示；Windows 必须先完成区域裁剪。
const REVEAL_FALLBACK: Duration = Duration::from_millis(600);
/// 点托盘图标关面板时，失焦隐藏先于点击事件到达；这段时间内的点击当作「关」，不再弹出。
const BLUR_CLICK_GRACE: Duration = Duration::from_millis(300);

#[cfg(target_os = "macos")]
mod style {
    pub const LAYOUT: &str = "floating";
    pub const GLASS: &str = "native";
    pub const CARD_GAP: f64 = 8.0;
    pub const RADIUS: f64 = 14.0;
}
#[cfg(target_os = "windows")]
mod style {
    pub const LAYOUT: &str = "joined";
    pub const GLASS: &str = "frosted";
    pub const CARD_GAP: f64 = 0.0;
    pub const RADIUS: f64 = 8.0;
}
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
mod style {
    pub const LAYOUT: &str = "joined";
    pub const GLASS: &str = "frosted";
    pub const CARD_GAP: f64 = 0.0;
    pub const RADIUS: f64 = 12.0;
}

// ─── 文案 ────────────────────────────────────────────────────────────────────

/// 面板自己的文案（和托盘菜单同一语言）；随方位一起发给前端，面板不加载界面的 i18n。
/// 不跟数据走：数据要读库、可能来得晚，先显示出来的头部和底栏也要有文案。
#[derive(Debug, Clone, Copy, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PanelTexts {
    pub switch_provider: &'static str,
    pub search_placeholder: &'static str,
    pub in_use: &'static str,
    pub no_match: &'static str,
    pub open_main: &'static str,
    pub quit: &'static str,
    pub settings: &'static str,
    pub lightweight_mode: &'static str,
    pub open_panel: &'static str,
    pub config_tab: &'static str,
    pub usage_tab: &'static str,
    /// 某一档还有多久重置：`{when}` 是下面几个单位拼出的时长
    pub resets_in: &'static str,
    /// 时长单位：`{n}` 是数字；最多取两级（天+小时、小时+分），中间用 `duration_sep` 隔开
    pub duration_days: &'static str,
    pub duration_hours: &'static str,
    pub duration_minutes: &'static str,
    pub duration_sep: &'static str,
    /// 可用的额度重置次数：`{count}`
    pub reset_credits: &'static str,
    /// 额度时间进度对比提示：`{elapsed}` 时间已过百分比，`{diff}` 差值百分点
    pub pace_behind: &'static str,
    pub pace_ahead: &'static str,
    pub pace_fast: &'static str,
    pub pace_on_pace: &'static str,
}

impl PanelTexts {
    pub fn from_language(language: &str) -> Self {
        match language {
            "en" => Self {
                switch_provider: "Switch provider",
                search_placeholder: "Search providers…",
                in_use: "In use",
                no_match: "No matching providers",
                open_main: "Open main window",
                quit: "Quit",
                settings: "Settings",
                lightweight_mode: "Lightweight mode",
                open_panel: "Open quick panel",
                config_tab: "Configuration",
                usage_tab: "Usage",
                resets_in: "Resets in {when}",
                duration_days: "{n}d",
                duration_hours: "{n}h",
                duration_minutes: "{n}m",
                duration_sep: " ",
                reset_credits: "{count} resets available",
                pace_behind: "{elapsed}% elapsed ({diff}% under pace)",
                pace_ahead: "{elapsed}% elapsed ({diff}% over pace)",
                pace_fast: "{elapsed}% elapsed ({diff}% over pace, rapid)",
                pace_on_pace: "{elapsed}% elapsed (on pace)",
            },
            "tr" => Self {
                switch_provider: "Sağlayıcı değiştir",
                search_placeholder: "Sağlayıcı ara…",
                in_use: "Kullanımda",
                no_match: "Eşleşen sağlayıcı yok",
                open_main: "Ana pencereyi aç",
                quit: "Çık",
                settings: "Ayarlar",
                lightweight_mode: "Hafif mod",
                open_panel: "Hızlı paneli aç",
                config_tab: "Yapılandırma",
                usage_tab: "Kullanım",
                resets_in: "{when} içinde sıfırlanır",
                duration_days: "{n} g",
                duration_hours: "{n} sa",
                duration_minutes: "{n} dk",
                duration_sep: " ",
                reset_credits: "{count} sıfırlama hakkı var",
                pace_behind: "Sürenin %{elapsed}'i geçti (temponun %{diff} altında)",
                pace_ahead: "Sürenin %{elapsed}'i geçti (temponun %{diff} üstünde)",
                pace_fast: "Sürenin %{elapsed}'i geçti (temponun %{diff} üstünde, çok hızlı)",
                pace_on_pace: "Sürenin %{elapsed}'i geçti (tempoda)",
            },
            "de" => Self {
                switch_provider: "Anbieter wechseln",
                search_placeholder: "Anbieter suchen…",
                in_use: "Aktiv",
                no_match: "Keine passenden Anbieter",
                open_main: "Hauptfenster öffnen",
                quit: "Beenden",
                settings: "Optionen",
                lightweight_mode: "Lightweight-Modus",
                open_panel: "Schnellpanel öffnen",
                config_tab: "Konfiguration",
                usage_tab: "Nutzung",
                resets_in: "Zurückgesetzt in {when}",
                duration_days: "{n} T.",
                duration_hours: "{n} Std.",
                duration_minutes: "{n} Min.",
                duration_sep: " ",
                reset_credits: "{count} Zurücksetzungen verfügbar",
                pace_behind: "{elapsed}% der Zeit vergangen ({diff}% unter Tempo)",
                pace_ahead: "{elapsed}% der Zeit vergangen ({diff}% über Tempo)",
                pace_fast: "{elapsed}% der Zeit vergangen ({diff}% über Tempo, sehr schnell)",
                pace_on_pace: "{elapsed}% der Zeit vergangen (im Tempo)",
            },
            "ru" => Self {
                switch_provider: "Сменить провайдера",
                search_placeholder: "Поиск провайдеров…",
                in_use: "Используется",
                no_match: "Нет подходящих провайдеров",
                open_main: "Открыть главное окно",
                quit: "Выйти",
                settings: "Настройки",
                lightweight_mode: "Облегчённый режим",
                open_panel: "Открыть быструю панель",
                config_tab: "Конфигурация",
                usage_tab: "Использование",
                resets_in: "Сброс через {when}",
                duration_days: "{n} д",
                duration_hours: "{n} ч",
                duration_minutes: "{n} мин",
                duration_sep: " ",
                reset_credits: "Доступно сбросов: {count}",
                pace_behind: "Прошло {elapsed}% времени (ниже темпа на {diff}%)",
                pace_ahead: "Прошло {elapsed}% времени (выше темпа на {diff}%)",
                pace_fast: "Прошло {elapsed}% времени (выше темпа на {diff}%, очень быстро)",
                pace_on_pace: "Прошло {elapsed}% времени (в темпе)",
            },
            "ko" => Self {
                switch_provider: "공급자 전환",
                search_placeholder: "공급자 검색…",
                in_use: "사용 중",
                no_match: "일치하는 공급자 없음",
                open_main: "메인 창 열기",
                quit: "종료",
                settings: "설정",
                lightweight_mode: "경량 모드",
                open_panel: "빠른 패널 열기",
                config_tab: "설정",
                usage_tab: "사용량",
                resets_in: "{when} 후 초기화",
                duration_days: "{n}일",
                duration_hours: "{n}시간",
                duration_minutes: "{n}분",
                duration_sep: " ",
                reset_credits: "초기화 {count}회 가능",
                pace_behind: "시간 경과 {elapsed}% (페이스보다 {diff}% 여유)",
                pace_ahead: "시간 경과 {elapsed}% (페이스보다 {diff}% 초과)",
                pace_fast: "시간 경과 {elapsed}% (페이스보다 {diff}% 초과, 과속)",
                pace_on_pace: "시간 경과 {elapsed}% (페이스와 일치)",
            },
            "ja" => Self {
                switch_provider: "プロバイダーを切り替え",
                search_placeholder: "プロバイダーを検索…",
                in_use: "使用中",
                no_match: "一致するプロバイダーはありません",
                open_main: "メインウィンドウを開く",
                quit: "終了",
                settings: "設定",
                lightweight_mode: "軽量モード",
                open_panel: "クイックパネルを開く",
                config_tab: "構成",
                usage_tab: "使用量",
                resets_in: "{when}後にリセット",
                duration_days: "{n}日",
                duration_hours: "{n}時間",
                duration_minutes: "{n}分",
                duration_sep: "",
                reset_credits: "リセット可能 {count} 回",
                pace_behind: "時間経過 {elapsed}%（ペースより {diff}% 余裕）",
                pace_ahead: "時間経過 {elapsed}%（ペースより {diff}% 超過）",
                pace_fast: "時間経過 {elapsed}%（ペースより {diff}% 超過・急消費）",
                pace_on_pace: "時間経過 {elapsed}%（ペース通り）",
            },
            "zh-TW" => Self {
                switch_provider: "切換供應商",
                search_placeholder: "搜尋供應商…",
                in_use: "使用中",
                no_match: "沒有符合的供應商",
                open_main: "開啟主視窗",
                quit: "結束",
                settings: "設定",
                lightweight_mode: "輕量模式",
                open_panel: "開啟快捷面板",
                config_tab: "配置",
                usage_tab: "用量",
                resets_in: "{when}後重置",
                duration_days: "{n}天",
                duration_hours: "{n}小時",
                duration_minutes: "{n}分",
                duration_sep: "",
                reset_credits: "可重置 {count} 次",
                pace_behind: "時間進度 {elapsed}%（低於進度 {diff}%）",
                pace_ahead: "時間進度 {elapsed}%（超出進度 {diff}%）",
                pace_fast: "時間進度 {elapsed}%（超出進度 {diff}%，消耗極快）",
                pace_on_pace: "時間進度 {elapsed}%（與進度持平）",
            },
            "pt-BR" => Self {
                switch_provider: "Alternar provedor",
                search_placeholder: "Pesquisar provedores…",
                in_use: "Em uso",
                no_match: "Nenhum provedor correspondente",
                open_main: "Abrir janela principal",
                quit: "Sair",
                settings: "Configurações",
                lightweight_mode: "Modo leve",
                open_panel: "Abrir painel rápido",
                config_tab: "Configuração",
                usage_tab: "Uso",
                resets_in: "Redefine em {when}",
                duration_days: "{n}d",
                duration_hours: "{n}h",
                duration_minutes: "{n}min",
                duration_sep: " ",
                reset_credits: "{count} redefinições disponíveis",
                pace_behind: "{elapsed}% decorrido ({diff}% abaixo do ritmo)",
                pace_ahead: "{elapsed}% decorrido ({diff}% acima do ritmo)",
                pace_fast: "{elapsed}% decorrido ({diff}% acima do ritmo, muito rápido)",
                pace_on_pace: "{elapsed}% decorrido (no ritmo)",
            },
            _ => Self {
                switch_provider: "切换供应商",
                search_placeholder: "搜索供应商…",
                in_use: "使用中",
                no_match: "没有匹配的供应商",
                open_main: "打开主窗口",
                quit: "退出",
                settings: "设置",
                lightweight_mode: "轻量模式",
                open_panel: "打开快捷面板",
                config_tab: "配置",
                usage_tab: "用量",
                resets_in: "{when}后重置",
                duration_days: "{n}天",
                duration_hours: "{n}小时",
                duration_minutes: "{n}分",
                duration_sep: "",
                reset_credits: "可重置 {count} 次",
                pace_behind: "时间进度 {elapsed}%（低于进度 {diff}%）",
                pace_ahead: "时间进度 {elapsed}%（超出进度 {diff}%）",
                pace_fast: "时间进度 {elapsed}%（超出进度 {diff}%，消耗极快）",
                pace_on_pace: "时间进度 {elapsed}%（与进度持平）",
            },
        }
    }

    pub fn current() -> Self {
        Self::from_language(&crate::tray::tray_language())
    }
}

// ─── 方位 ────────────────────────────────────────────────────────────────────

/// 随本次弹出传递，窗口冷启动补取方位时也能定位到同一入口。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum PanelTarget {
    /// 跳过原生菜单中已有直达入口的已配置应用。
    MoreApps(usize),
    AddProvider,
}

/// 这次弹出的方位和文案，发给前端排版。坐标都是逻辑像素。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PanelPlacement {
    /// 每次弹出加一；前端回报尺寸时带回来，过期的回报不用。
    pub seq: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target: Option<PanelTarget>,
    /// 窗口平台；Windows 使用固定画布配合原生窗口区域，避免展开子面板时调整 WebView 大小。
    pub platform: &'static str,
    /// 图标所在显示器的 DPI 缩放；前端据此区分屏幕逻辑像素和 WebView CSS 像素。
    pub scale_factor: f64,
    /// 子面板在主面板的哪一边：`left` / `right`
    pub side: &'static str,
    /// 主面板哪条边贴着图标：`top`（向下弹出）/ `bottom`（向上弹出）
    pub edge: &'static str,
    /// 工作区上下边界，相对贴图标那条边的纵坐标（向上为负）。
    pub bounds_top: f64,
    pub bounds_bottom: f64,
    pub main_width: f64,
    pub sub_width: f64,
    pub gap: f64,
    pub radius: f64,
    /// `floating`：两块卡片分开、子面板对齐到行；`joined`：并成两栏（整窗一块背景的平台）
    pub layout: &'static str,
    /// `native`：背后有系统玻璃，网页只叠一层淡色；`frosted`：系统没有可用的玻璃材质，
    /// 网页自己画兼容的毛玻璃（半透明底色 + 高光描边）
    pub glass: &'static str,
    pub texts: PanelTexts,
}

#[derive(Debug, Clone)]
struct Anchor {
    /// 主面板左边、贴图标那条边的屏幕坐标（逻辑像素）。
    x: f64,
    y: f64,
    /// 所在显示器的缩放（Windows / Linux 换回物理像素用）。
    scale: f64,
    placement: PanelPlacement,
}

#[derive(Debug, Clone, Copy)]
struct Area {
    left: f64,
    top: f64,
    right: f64,
    bottom: f64,
}

static ANCHOR: Mutex<Option<Anchor>> = Mutex::new(None);
static SEQ: AtomicU64 = AtomicU64::new(0);
/// 已经要弹出、还在等前端回报尺寸。
static PENDING_REVEAL: AtomicBool = AtomicBool::new(false);
static LAST_BLUR_HIDE: Mutex<Option<Instant>> = Mutex::new(None);
/// 上次套给窗口的深浅色（内层 `None` = 跟随系统），变了才重设。
static APPLIED_DARK: Mutex<Option<Option<bool>>> = Mutex::new(None);
/// 这次弹出里上次摆的窗口位置和大小；没变就不动窗口，只挪玻璃（展开子面板不跳）。
static APPLIED_FRAME: Mutex<Option<Frame>> = Mutex::new(None);

/// 主面板放在图标旁边：水平居中于图标、不出工作区；图标在屏幕下半（Windows 任务栏）时向上弹出。
/// 子面板默认向右展开，右边放不下就向左。`icon` 和 `work` 是同一显示器上的逻辑坐标。
fn place(
    icon: (f64, f64, f64, f64),
    work: Area,
    seq: u64,
    scale_factor: f64,
    texts: PanelTexts,
) -> (f64, f64, PanelPlacement) {
    let (ix, iy, iw, ih) = icon;
    let gap = style::CARD_GAP;
    let available_width = (work.right - work.left - SCREEN_MARGIN * 2.0 - gap).max(1.0);
    let width_scale = (available_width / (MAIN_WIDTH + SUB_WIDTH)).min(1.0);
    let main_width = MAIN_WIDTH * width_scale;
    let sub_width = SUB_WIDTH * width_scale;
    let min_x = work.left + SCREEN_MARGIN;
    let max_x = (work.right - SCREEN_MARGIN - main_width).max(min_x);
    let mut x = (ix + iw / 2.0 - main_width / 2.0).clamp(min_x, max_x);

    let upward = iy + ih / 2.0 > (work.top + work.bottom) / 2.0;
    let (edge, y) = if upward {
        ("bottom", (iy - ICON_GAP).min(work.bottom))
    } else {
        ("top", (iy + ih + ICON_GAP).max(work.top))
    };

    let room_right = work.right - SCREEN_MARGIN - (x + main_width + gap);
    let room_left = x - gap - (work.left + SCREEN_MARGIN);
    let side = if room_right >= sub_width || room_right >= room_left {
        "right"
    } else {
        "left"
    };

    // 两栏都要留在当前显示器内；高缩放的小屏幕上按可用宽度收窄。
    x = if side == "left" {
        x.max(min_x + sub_width + gap)
    } else {
        x.min(work.right - SCREEN_MARGIN - main_width - gap - sub_width)
    };

    let placement = PanelPlacement {
        seq,
        target: None,
        platform: std::env::consts::OS,
        scale_factor,
        side,
        edge,
        bounds_top: work.top + SCREEN_MARGIN - y,
        bounds_bottom: work.bottom - SCREEN_MARGIN - y,
        main_width,
        sub_width,
        gap,
        radius: style::RADIUS,
        layout: style::LAYOUT,
        glass: style::GLASS,
        texts,
    };
    (x, y, placement)
}

/// 找出点（物理像素）所在的显示器，返回它的工作区（逻辑像素）和缩放。
fn monitor_at(app: &AppHandle, _window: &WebviewWindow, px: f64, py: f64) -> Option<(Area, f64)> {
    let monitors = app.available_monitors().ok()?;
    #[cfg(target_os = "linux")]
    let layout_scale = _window
        .gtk_window()
        .ok()
        .map(|window| crate::linux_window_geometry::layout_scale(&window))
        .unwrap_or(1.0);
    #[cfg(not(target_os = "linux"))]
    let layout_scale = 1.0;
    let to_area = |m: &tauri::Monitor| {
        let scale = m.scale_factor() * layout_scale;
        let work = m.work_area();
        let area = Area {
            left: work.position.x as f64 / scale,
            top: work.position.y as f64 / scale,
            right: (work.position.x as f64 + work.size.width as f64) / scale,
            bottom: (work.position.y as f64 + work.size.height as f64) / scale,
        };
        (area, scale)
    };
    monitors
        .iter()
        .find(|m| {
            let (pos, size) = (m.position(), m.size());
            px >= pos.x as f64
                && px < pos.x as f64 + size.width as f64
                && py >= pos.y as f64
                && py < pos.y as f64 + size.height as f64
        })
        .or_else(|| monitors.first())
        .map(to_area)
        .or_else(|| app.primary_monitor().ok().flatten().as_ref().map(to_area))
}

// ─── 窗口 ────────────────────────────────────────────────────────────────────

fn panel_window(app: &AppHandle) -> Option<WebviewWindow> {
    app.get_webview_window(PANEL_LABEL)
}

fn ensure_window(app: &AppHandle) -> Option<WebviewWindow> {
    if let Some(window) = panel_window(app) {
        return Some(window);
    }
    match create_window(app) {
        Ok(window) => Some(window),
        Err(e) => {
            log::error!("[TrayPanel] 创建面板窗口失败: {e}");
            None
        }
    }
}

fn create_window(app: &AppHandle) -> tauri::Result<WebviewWindow> {
    // 新窗口还没套过深浅色（轻量模式下面板收起即销毁，会反复新建）。
    *APPLIED_DARK.lock_recover() = None;
    #[cfg(target_os = "linux")]
    let transparent = wayland_blur::supports_blur(app);
    #[cfg(not(target_os = "linux"))]
    let transparent = !cfg!(target_os = "linux");
    // GTK/X11 can keep a mapped, non-resizable window at its old width even
    // after gtk_window_resize. Detect the GTK backend so XWayland takes this
    // path even when the desktop session itself is Wayland.
    #[cfg(target_os = "linux")]
    let resizable = gtk::gdk::Display::default().is_some_and(|display| {
        use gtk::prelude::ObjectExt;
        display.type_().name() == "GdkX11Display"
    });
    #[cfg(not(target_os = "linux"))]
    let resizable = false;
    let window =
        WebviewWindowBuilder::new(app, PANEL_LABEL, WebviewUrl::App("tray-panel.html".into()))
            .title("CC Switch")
            .inner_size(MAIN_WIDTH, 420.0)
            .resizable(resizable)
            .maximizable(false)
            .minimizable(false)
            .decorations(false)
            .transparent(transparent)
            // Windows 使用固定透明画布，整窗系统阴影会暴露画布的外框。
            .shadow(!cfg!(target_os = "windows"))
            .always_on_top(true)
            .skip_taskbar(true)
            .visible_on_all_workspaces(true)
            .visible(false)
            .focused(false)
            .build()?;
    platform::init(&window);
    #[cfg(target_os = "linux")]
    if transparent {
        wayland_blur::attach(&window);
    }

    let handle = window.clone();
    window.on_window_event(move |event| match event {
        tauri::WindowEvent::Focused(false) if handle.is_visible().unwrap_or(false) => {
            hide_window(&handle, HideReason::Blur);
        }
        tauri::WindowEvent::CloseRequested { api, .. } => {
            api.prevent_close();
            hide_window(&handle, HideReason::Dismiss);
        }
        _ => {}
    });
    Ok(window)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum HideReason {
    Blur,
    Dismiss,
    Action,
}

fn hide_window(window: &WebviewWindow, reason: HideReason) {
    PENDING_REVEAL.store(false, Ordering::Release);
    #[cfg(target_os = "macos")]
    {
        let target = window.clone();
        let _ = window.run_on_main_thread(move || platform::hide(&target, reason));
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = window.hide();
        did_hide(window, reason);
    }
}

fn did_hide(window: &WebviewWindow, reason: HideReason) {
    if reason == HideReason::Blur {
        *LAST_BLUR_HIDE.lock_recover() = Some(Instant::now());
    }
    let _ = window.emit_to(PANEL_LABEL, HIDE_EVENT, ());
    // 面板里已经显示过反馈行了，下次弹出不再显示。
    crate::tray::mark_feedback_seen();
    release_if_lightweight(window.app_handle());
}

/// 轻量模式要释放全部 WebView（Windows 上只要还剩一个，WebView2 进程就都留着）：
/// 面板收起后销毁，下次点托盘再新建。先挪出当前调用栈、再回主线程销毁，不在面板自己的
/// 事件回调或命令里同步拆掉它；回到主线程时再确认一次仍是收起状态，期间又弹出就留着。
pub fn release_if_lightweight(app: &AppHandle) {
    if !crate::lightweight::is_lightweight_mode() || panel_window(app).is_none() {
        return;
    }
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let handle = app.clone();
        let _ = app.run_on_main_thread(move || {
            let Some(window) = panel_window(&handle) else {
                return;
            };
            if !crate::lightweight::is_lightweight_mode()
                || PENDING_REVEAL.load(Ordering::Acquire)
                || window.is_visible().unwrap_or(false)
            {
                return;
            }
            if let Err(e) = window.destroy() {
                log::warn!("[TrayPanel] 轻量模式下销毁面板窗口失败: {e}");
            }
        });
    });
}

pub fn hide_panel(app: &AppHandle) {
    if let Some(window) = panel_window(app) {
        hide_window(&window, HideReason::Dismiss);
    }
}

fn reveal(window: &WebviewWindow) {
    if !PENDING_REVEAL.swap(false, Ordering::AcqRel) {
        return;
    }
    #[cfg(target_os = "macos")]
    platform::reveal(window);
    #[cfg(not(target_os = "macos"))]
    {
        let _ = window.show();
        let _ = window.set_focus();
    }
}

/// 在 `icon`（物理像素的图标矩形）旁弹出面板。
fn show_at(
    app: &AppHandle,
    window: &WebviewWindow,
    icon: (f64, f64, f64, f64),
    target: Option<PanelTarget>,
) {
    let (px, py, pw, ph) = icon;
    let Some((work, scale)) = monitor_at(app, window, px + pw / 2.0, py + ph / 2.0) else {
        log::warn!("[TrayPanel] 找不到图标所在的显示器");
        return;
    };
    let seq = SEQ.fetch_add(1, Ordering::AcqRel) + 1;
    let (x, y, mut placement) = place(
        (px / scale, py / scale, pw / scale, ph / scale),
        work,
        seq,
        scale,
        PanelTexts::current(),
    );
    placement.target = target;
    *ANCHOR.lock_recover() = Some(Anchor {
        x,
        y,
        scale,
        placement: placement.clone(),
    });
    PENDING_REVEAL.store(true, Ordering::Release);
    *APPLIED_FRAME.lock_recover() = None;
    let _ = window.emit_to(PANEL_LABEL, SHOW_EVENT, placement);

    let fallback = window.clone();
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(REVEAL_FALLBACK).await;
        if SEQ.load(Ordering::Acquire) == seq && PENDING_REVEAL.load(Ordering::Acquire) {
            if cfg!(target_os = "windows") {
                // 固定画布尚未排版和裁剪时不能显示，避免露出尚未准备好的窗口。
                log::debug!("[TrayPanel] 等待 Windows 面板区域就绪");
                return;
            }
            log::debug!("[TrayPanel] 前端没回报尺寸，直接显示");
            reveal(&fallback);
        }
    });

    // 额度在弹出时顺带刷新：在用的那家（内部 10 秒防抖），以及子面板里其余开了自动查询、
    // 缓存里还没有或已过期的脚本供应商；查完经 `notify_changed` 更新面板。
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        crate::tray::refresh_all_usage_in_tray(&app).await;
        crate::tray::refresh_panel_provider_usage(&app).await;
    });
}

#[cfg(target_os = "linux")]
fn set_wayland_glass(app: &AppHandle, enabled: bool) {
    #[derive(Clone, Serialize)]
    struct GlassUpdate {
        seq: u64,
        glass: &'static str,
    }

    let glass = if enabled {
        "wayland-blur"
    } else {
        style::GLASS
    };
    let update = {
        let mut anchor = ANCHOR.lock_recover();
        let Some(anchor) = anchor.as_mut() else {
            return;
        };
        if anchor.placement.glass == glass {
            return;
        }
        anchor.placement.glass = glass;
        GlassUpdate {
            seq: anchor.placement.seq,
            glass,
        }
    };
    let _ = app.emit_to(PANEL_LABEL, GLASS_EVENT, update);
}

/// 点托盘图标：开着就关，关着就在图标旁弹出。`rect` 是点击事件带的图标矩形。
pub fn toggle(app: &AppHandle, rect: &tauri::Rect) {
    if let Some(window) = panel_window(app) {
        if window.is_visible().unwrap_or(false) {
            hide_window(&window, HideReason::Dismiss);
            return;
        }
    }
    let just_blurred = LAST_BLUR_HIDE
        .lock_recover()
        .take()
        .is_some_and(|at| at.elapsed() < BLUR_CLICK_GRACE);
    if just_blurred {
        return;
    }
    // 判断完「关」再建窗口：轻量模式下失焦收起时面板已销毁，这次点击只是关，不新建。
    let Some(window) = ensure_window(app) else {
        return;
    };
    // 托盘矩形本来就是物理像素；万一是逻辑的，按 1 倍算也只是位置略偏。
    let pos = rect.position.to_physical::<f64>(1.0);
    let size = rect.size.to_physical::<f64>(1.0);
    show_at(app, &window, (pos.x, pos.y, size.width, size.height), None);
}

/// Linux 原生菜单里的「打开快捷面板」：没有图标位置，弹在鼠标旁边
/// （Wayland 下窗口位置由合成器决定）。
pub fn show_at_cursor(app: &AppHandle, target: Option<PanelTarget>) {
    let Some(window) = ensure_window(app) else {
        return;
    };
    let (x, y) = app
        .cursor_position()
        .map(|p| (p.x, p.y))
        .unwrap_or((0.0, 0.0));
    show_at(app, &window, (x, y, 1.0, 1.0), target);
}

/// 两次「状态变了」通知之间至少隔这么久：弹出时各家额度陆续查完，每家都会通知一次。
const CHANGED_THROTTLE: Duration = Duration::from_millis(250);

/// 上次通知的时间，以及是否已经约好了一次补发。
static CHANGED_STATE: Mutex<(Option<Instant>, bool)> = Mutex::new((None, false));

fn is_panel_active(app: &AppHandle) -> bool {
    let Some(window) = panel_window(app) else {
        return false;
    };
    PENDING_REVEAL.load(Ordering::Acquire) || window.is_visible().unwrap_or(false)
}

/// 托盘状态变了：开着的面板重新取数据。隔得够久就立即通知（点了切换要马上看到勾），
/// 否则约在窗口结束时补发一次，一串额度结果只让面板重取一两次。
/// 面板收起时不发事件，避免唤醒隐藏的 WebView 并反复查询数据库（下次弹出时会主动重取）。
pub fn notify_changed(app: &AppHandle) {
    if !is_panel_active(app) {
        return;
    }
    let wait = {
        let mut state = CHANGED_STATE.lock_recover();
        if state.1 {
            return;
        }
        let now = Instant::now();
        match state.0.map(|last| now.duration_since(last)) {
            Some(elapsed) if elapsed < CHANGED_THROTTLE => {
                state.1 = true;
                CHANGED_THROTTLE - elapsed
            }
            _ => {
                state.0 = Some(now);
                Duration::ZERO
            }
        }
    };
    if wait.is_zero() {
        let _ = app.emit_to(PANEL_LABEL, CHANGED_EVENT, ());
        return;
    }
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(wait).await;
        *CHANGED_STATE.lock_recover() = (Some(Instant::now()), false);
        if is_panel_active(&app) {
            let _ = app.emit_to(PANEL_LABEL, CHANGED_EVENT, ());
        }
    });
}

// ─── 平台：玻璃和摆放 ─────────────────────────────────────────────────────────

/// 卡片在窗口里的位置（逻辑像素，左上角为原点）。
#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "camelCase")]
// 各平台按卡片位置摆放模糊区域或裁剪窗口。
#[cfg_attr(
    not(any(target_os = "macos", target_os = "windows", target_os = "linux")),
    allow(dead_code)
)]
pub struct CardRect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

/// 窗口在屏幕上的位置和大小（逻辑像素）。
#[derive(Debug, Clone, Copy, PartialEq)]
struct Frame {
    x: f64,
    y: f64,
    width: f64,
    height: f64,
}

#[cfg(target_os = "macos")]
mod platform {
    use std::cell::RefCell;
    use std::ptr::NonNull;

    use objc2::rc::Retained;
    use objc2::runtime::{AnyClass, AnyObject, NSObjectProtocol, ProtocolObject};
    use objc2::{msg_send, sel, MainThreadMarker};
    use objc2_app_kit::{
        NSAppearance, NSAppearanceCustomization, NSAppearanceNameAqua, NSAppearanceNameDarkAqua,
        NSApplication, NSApplicationDidBecomeActiveNotification, NSBackingStoreType, NSColor,
        NSGlassEffectView, NSGlassEffectViewStyle, NSPanel, NSRunningApplication, NSScreen, NSView,
        NSVisualEffectBlendingMode, NSVisualEffectMaterial, NSVisualEffectState,
        NSVisualEffectView, NSWindow, NSWindowCollectionBehavior, NSWindowOrderingMode,
        NSWindowStyleMask,
    };
    use objc2_foundation::{NSNotification, NSNotificationCenter, NSPoint, NSRect, NSSize};
    use tauri::WebviewWindow;

    use super::{style, CardRect, Frame, HideReason};

    thread_local! {
        /// 垫在网页下面的玻璃，一块卡片一块（只在主线程上碰）。
        static GLASS: RefCell<Vec<Retained<NSView>>> = const { RefCell::new(Vec::new()) };
    }

    // An ordinary WebView window with FullScreenAuxiliary can still be ordered
    // on the desktop behind another app's fullscreen Space (#9582). A child of
    // a nonactivating panel follows its Space without reparenting the WebView.
    struct PanelSession {
        anchor: Option<Retained<NSPanel>>,
        previous: Option<Retained<NSRunningApplication>>,
        _activation: Option<ActivationObserver>,
    }

    struct ActivationObserver(Retained<ProtocolObject<dyn NSObjectProtocol>>);

    impl Drop for ActivationObserver {
        fn drop(&mut self) {
            // SAFETY: this is the token returned by the default notification center.
            unsafe { NSNotificationCenter::defaultCenter().removeObserver(self.0.as_ref()) }
        }
    }

    // set_focus() returns before the app is active. When activation completes,
    // AppKit can hand key status to the main window on another display, leaving
    // the panel without Esc or a blur event to dismiss it.
    fn take_key_on_activation(
        app: &NSApplication,
        window: &WebviewWindow,
    ) -> Option<ActivationObserver> {
        if app.isActive() {
            return None;
        }
        let target = window.clone();
        let block = block2::RcBlock::new(move |_: NonNull<NSNotification>| {
            if let Some(panel) = ns_window(&target) {
                if panel.isVisible() && !panel.isKeyWindow() {
                    panel.makeKeyWindow();
                }
            }
        });
        // SAFETY: AppKit posts this on the main thread; the center copies the block.
        let observer = unsafe {
            NSNotificationCenter::defaultCenter().addObserverForName_object_queue_usingBlock(
                Some(NSApplicationDidBecomeActiveNotification),
                None,
                None,
                &block,
            )
        };
        Some(ActivationObserver(observer))
    }

    impl PanelSession {
        fn remove_anchor(self) {
            if let Some(anchor) = self.anchor {
                // This private panel only ever hosts the tray WebView. It may
                // belong to a previous window after a lightweight-mode rebuild.
                if let Some(child) = anchor
                    .childWindows()
                    .and_then(|windows| windows.firstObject())
                {
                    anchor.removeChildWindow(&child);
                }
                anchor.orderOut(None);
            }
        }
    }

    // The transparent shadow margin can extend onto a neighboring display.
    // Center the 1pt anchor inside the panel instead of using the frame corner.
    fn anchor_frame(frame: NSRect) -> NSRect {
        NSRect::new(
            NSPoint::new(
                frame.origin.x + (frame.size.width - 1.0) / 2.0,
                frame.origin.y + (frame.size.height - 1.0) / 2.0,
            ),
            NSSize::new(1.0, 1.0),
        )
    }

    thread_local! {
        static SESSION: RefCell<Option<PanelSession>> = const { RefCell::new(None) };
        static HIDING: RefCell<()> = const { RefCell::new(()) };
    }

    pub fn reveal(window: &WebviewWindow) {
        let target = window.clone();
        let _ = window.run_on_main_thread(move || {
            let Some(mtm) = MainThreadMarker::new() else {
                return;
            };
            // Detach a stale parent before checking parentWindow or the Space.
            // Release the RefCell borrow before calling back into AppKit.
            if let Some(old) = SESSION.take() {
                old.remove_anchor();
            }
            // The panel also takes focus when it already belongs to the active Space.
            let previous = crate::macos_tray_window::frontmost_other_app();
            let activation =
                take_key_on_activation(&NSApplication::sharedApplication(mtm), &target);
            if let Some(child) = ns_window(&target) {
                if child.parentWindow().is_none() && !child.isOnActiveSpace() {
                    let panel = NSPanel::initWithContentRect_styleMask_backing_defer(
                        mtm.alloc(),
                        anchor_frame(child.frame()),
                        NSWindowStyleMask::NonactivatingPanel,
                        NSBackingStoreType::Buffered,
                        false,
                    );
                    panel.setOpaque(false);
                    panel.setBackgroundColor(Some(&NSColor::clearColor()));
                    panel.setHasShadow(false);
                    panel.setIgnoresMouseEvents(true);
                    panel.setLevel(child.level());
                    panel.setCollectionBehavior(
                        NSWindowCollectionBehavior::CanJoinAllSpaces
                            | NSWindowCollectionBehavior::FullScreenAuxiliary,
                    );
                    panel.orderFrontRegardless();
                    // SAFETY: both windows are live on the main thread, the child
                    // has no parent and the newly allocated panel has no children.
                    unsafe { panel.addChildWindow_ordered(child, NSWindowOrderingMode::Above) };
                    SESSION.set(Some(PanelSession {
                        anchor: Some(panel),
                        previous,
                        _activation: activation,
                    }));
                    // Tauri show() calls makeKeyAndOrderFront. On first use this
                    // can switch Spaces before the child has joined its parent.
                    child.orderFrontRegardless();
                    let focus = block2::RcBlock::new(move || {
                        if ns_window(&target).is_some_and(|w| w.isVisible() && w.isOnActiveSpace())
                        {
                            let _ = target.set_focus();
                        }
                    });
                    // SAFETY: the queue copies the block, which owns the window handle.
                    unsafe {
                        objc2_foundation::NSOperationQueue::mainQueue()
                            .addOperationWithBlock(&focus)
                    };
                    return;
                }
            }
            SESSION.set(Some(PanelSession {
                anchor: None,
                previous,
                _activation: activation,
            }));
            if target.show().is_ok() {
                let _ = target.set_focus();
            } else {
                SESSION.set(None);
            }
        });
    }

    fn restore_focus(session: &PanelSession) {
        let Some(mtm) = MainThreadMarker::new() else {
            return;
        };
        let app = NSApplication::sharedApplication(mtm);
        if !app.isActive() {
            return;
        }
        if let Some(previous) = &session.previous {
            if !crate::macos_tray_window::return_focus(&app, previous) {
                app.deactivate();
            }
        } else if session.anchor.is_some() {
            // Only a cross-Space dismissal needs this fallback. On our own
            // desktop the main window may have been key before the panel.
            app.deactivate();
        }
    }

    // Activating another app can synchronously deliver Focused(false) before
    // orderOut returns. Only the outer dismissal owns the blur timer and event.
    fn dismiss_once(dismiss: impl FnOnce()) {
        HIDING.with(|state| {
            let Ok(_guard) = state.try_borrow_mut() else {
                return;
            };
            dismiss();
        });
    }

    pub(super) fn hide(window: &WebviewWindow, reason: HideReason) {
        dismiss_once(|| {
            if let Some(session) = SESSION.take() {
                if let Some(child) = ns_window(window) {
                    if reason == HideReason::Dismiss && child.isKeyWindow() {
                        restore_focus(&session);
                    }
                    child.orderOut(None);
                }
                session.remove_anchor();
            } else {
                let _ = window.hide();
            }
            super::did_hide(window, reason);
        });
    }

    #[test]
    fn anchor_stays_centered_when_shadow_overlaps_a_display_edge() {
        for (x, y) in [(-8.0, -8.0), (-1448.0, 0.0), (1432.0, -908.0)] {
            let frame = NSRect::new(NSPoint::new(x, y), NSSize::new(400.0, 600.0));
            let anchor = anchor_frame(frame);
            assert_eq!(anchor.size, NSSize::new(1.0, 1.0));
            assert_eq!(anchor.origin, NSPoint::new(x + 199.5, y + 299.5));
        }
    }

    #[test]
    fn synchronous_blur_does_not_dismiss_twice_or_block_the_next_click() {
        let mut events = Vec::new();
        dismiss_once(|| {
            dismiss_once(|| events.push("blur"));
            events.push("escape");
        });
        dismiss_once(|| events.push("next"));
        assert_eq!(events, ["escape", "next"]);
    }

    /// 不用系统窗口阴影：透明窗口的阴影按两块卡片的形状算，向下偏移、连成一片，
    /// macOS 26 上还会描一圈深色边。阴影由网页给每块卡片画（窗口四周留了边距）。
    pub fn init(window: &WebviewWindow) {
        let _ = window.set_shadow(false);
        let target = window.clone();
        let _ = window.run_on_main_thread(move || {
            // 轻量模式下面板会销毁重建：旧窗口的玻璃挂在已销毁的视图上，丢掉，按新窗口重新垫。
            GLASS.with(|glass| glass.borrow_mut().clear());
            // `visible_on_all_workspaces` 只加 CanJoinAllSpaces，进不了别的应用的全屏 Space：
            // 在全屏应用里点托盘图标，面板会显示在别的桌面上、看不见（#9331）。
            if let Some(ns_window) = ns_window(&target) {
                ns_window.setCollectionBehavior(
                    ns_window.collectionBehavior()
                        | NSWindowCollectionBehavior::FullScreenAuxiliary,
                );
            }
        });
    }

    fn ns_window(window: &WebviewWindow) -> Option<&NSWindow> {
        let ptr = window.ns_window().ok()?;
        // SAFETY: 指针来自 tao，窗口存活期间有效；只在主线程上借用，不持有。
        Some(unsafe { &*ptr.cast::<NSWindow>() })
    }

    /// 网页透明，玻璃铺在网页下面：系统有 `NSGlassEffectView`（macOS 26+）就用它，否则用
    /// Popover 材质的毛玻璃。
    fn make_glass(mtm: MainThreadMarker) -> Retained<NSView> {
        if AnyClass::get(c"NSGlassEffectView").is_some() {
            let glass = NSGlassEffectView::initWithFrame(mtm.alloc(), NSRect::ZERO);
            glass.setStyle(NSGlassEffectViewStyle::Regular);
            glass.setCornerRadius(style::RADIUS);
            return Retained::into_super(glass);
        }
        let effect = NSVisualEffectView::initWithFrame(mtm.alloc(), NSRect::ZERO);
        effect.setMaterial(NSVisualEffectMaterial::Popover);
        effect.setBlendingMode(NSVisualEffectBlendingMode::BehindWindow);
        // 失焦也保持毛玻璃（失焦就会隐藏，但避免弹出瞬间闪灰）
        effect.setState(NSVisualEffectState::Active);
        // 和 window-vibrancy 一样用 `setCornerRadius:`；没有这个方法时退回图层圆角。
        if effect.respondsToSelector(sel!(setCornerRadius:)) {
            // SAFETY: 上面确认过能响应，参数是 CGFloat。
            unsafe {
                let _: () = msg_send![&*effect, setCornerRadius: style::RADIUS];
            }
        } else {
            effect.setWantsLayer(true);
            // SAFETY: setWantsLayer 之后 layer 是 CALayer；只设圆角和裁切。
            unsafe {
                let layer: *mut AnyObject = msg_send![&*effect, layer];
                if !layer.is_null() {
                    let _: () = msg_send![layer, setCornerRadius: style::RADIUS];
                    let _: () = msg_send![layer, setMasksToBounds: true];
                }
            }
        }
        Retained::into_super(effect)
    }

    /// 摆好窗口（`frame` 为空 = 窗口不动）和每块玻璃，在同一个主线程回合里做完。
    pub fn apply(window: &WebviewWindow, frame: Option<Frame>, _scale: f64, cards: Vec<CardRect>) {
        let target = window.clone();
        let _ = window.run_on_main_thread(move || {
            let Some(mtm) = MainThreadMarker::new() else {
                return;
            };
            let Some(ns_window) = ns_window(&target) else {
                return;
            };
            if let Some(frame) = frame {
                // AppKit 屏幕坐标的原点在主屏左下角。
                let primary_height = NSScreen::screens(mtm)
                    .firstObject()
                    .map_or(0.0, |screen| screen.frame().size.height);
                ns_window.setFrame_display(
                    NSRect::new(
                        NSPoint::new(frame.x, primary_height - frame.y - frame.height),
                        NSSize::new(frame.width, frame.height),
                    ),
                    true,
                );
            }
            let Some(content) = ns_window.contentView() else {
                return;
            };
            let height = content.bounds().size.height;
            let flipped = content.isFlipped();
            GLASS.with(|glass| {
                let mut glass = glass.borrow_mut();
                while glass.len() < cards.len() {
                    let view = make_glass(mtm);
                    // 放在所有子视图（WKWebView）下面
                    content.addSubview_positioned_relativeTo(
                        &view,
                        NSWindowOrderingMode::Below,
                        None,
                    );
                    glass.push(view);
                }
                for (index, view) in glass.iter().enumerate() {
                    match cards.get(index) {
                        Some(card) => {
                            let y = if flipped {
                                card.y
                            } else {
                                height - card.y - card.height
                            };
                            view.setFrame(NSRect::new(
                                NSPoint::new(card.x, y),
                                NSSize::new(card.width, card.height),
                            ));
                            if view.isHidden() {
                                // 刚出现的玻璃（展开子面板）跟着网页一起淡入
                                view.setAlphaValue(0.0);
                                view.setHidden(false);
                                // SAFETY: animator 是 NSView 的动画代理，setAlphaValue: 参数是 CGFloat。
                                unsafe {
                                    let animator: *mut AnyObject = msg_send![&**view, animator];
                                    if !animator.is_null() {
                                        let _: () = msg_send![animator, setAlphaValue: 1.0_f64];
                                    }
                                }
                            }
                        }
                        None => view.setHidden(true),
                    }
                }
            });
        });
    }

    /// 只改面板窗口的深浅色（`set_theme` 在 macOS 上改的是整个应用）；`None` 跟随系统。
    pub fn set_dark(window: &WebviewWindow, dark: Option<bool>) {
        let target = window.clone();
        let _ = window.run_on_main_thread(move || {
            let Some(ns_window) = ns_window(&target) else {
                return;
            };
            let appearance = dark.and_then(|dark| {
                // SAFETY: 系统常量，进程内一直有效。
                let name = unsafe {
                    if dark {
                        NSAppearanceNameDarkAqua
                    } else {
                        NSAppearanceNameAqua
                    }
                };
                NSAppearance::appearanceNamed(name)
            });
            ns_window.setAppearance(appearance.as_deref());
        });
    }
}

#[cfg(target_os = "windows")]
mod platform {
    use tauri::WebviewWindow;
    use windows_sys::Win32::Foundation::{HWND, POINT, RECT};
    use windows_sys::Win32::Graphics::Gdi::{
        ClientToScreen, CreateRoundRectRgn, DeleteObject, SetWindowRgn,
    };
    use windows_sys::Win32::UI::HiDpi::GetDpiForWindow;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetClientRect, GetWindowRect, SetWindowPos, SWP_NOACTIVATE, SWP_NOZORDER,
    };

    use super::{style, CardRect, Frame};

    /// 整窗 Acrylic 的合成背景不遵循 SetWindowRgn，会把预留画布涂成灰色；
    /// Windows 在网页卡片内绘制背景，画布本身保持透明。
    pub fn init(_window: &WebviewWindow) {}

    /// 前端回报的是客户区尺寸；带阴影的无边框窗口仍有非客户区，需补回四边，
    /// 否则 WebView 的右侧和底部会被裁切。坐标也按客户区原点换算，保持卡片贴住图标。
    fn outer_rect(frame: Frame, scale: f64, outer: RECT, client: RECT, origin: POINT) -> RECT {
        let left = origin.x - outer.left;
        let top = origin.y - outer.top;
        let right = outer.right - origin.x - (client.right - client.left);
        let bottom = outer.bottom - origin.y - (client.bottom - client.top);
        let x = (frame.x * scale).round() as i32;
        let y = (frame.y * scale).round() as i32;
        RECT {
            left: x - left,
            top: y - top,
            right: x + (frame.width * scale).round() as i32 + right,
            bottom: y + (frame.height * scale).round() as i32 + bottom,
        }
    }

    fn set_client_frame(hwnd: HWND, frame: Frame, scale: f64) {
        let mut outer = RECT::default();
        let mut client = RECT::default();
        let mut origin = POINT::default();
        // SAFETY: 只在窗口存活时由主线程调用；传入的矩形和坐标指针均有效。
        unsafe {
            if GetWindowRect(hwnd, &mut outer) == 0
                || GetClientRect(hwnd, &mut client) == 0
                || ClientToScreen(hwnd, &mut origin) == 0
            {
                log::warn!("[TrayPanel] 读取 Windows 窗口边距失败");
                return;
            }
            let rect = outer_rect(frame, scale, outer, client, origin);
            SetWindowPos(
                hwnd,
                std::ptr::null_mut(),
                rect.left,
                rect.top,
                rect.right - rect.left,
                rect.bottom - rect.top,
                SWP_NOZORDER | SWP_NOACTIVATE,
            );
        }
    }

    fn card_bounds(cards: &[CardRect]) -> Option<Frame> {
        let first = cards.first()?;
        let mut left = first.x;
        let mut top = first.y;
        let mut right = first.x + first.width;
        let mut bottom = first.y + first.height;
        for card in &cards[1..] {
            left = left.min(card.x);
            top = top.min(card.y);
            right = right.max(card.x + card.width);
            bottom = bottom.max(card.y + card.height);
        }
        Some(Frame {
            x: left,
            y: top,
            width: right - left,
            height: bottom - top,
        })
    }

    /// 裁掉固定画布中没有卡片的部分，避免不可见的区域拦截鼠标。
    /// 展开子面板只改 region，不改变 HWND / WebView 尺寸，避免 DWM 重用旧尺寸的画面造成闪烁。
    fn set_card_region(hwnd: HWND, scale: f64, cards: &[CardRect]) -> bool {
        let Some(bounds) = card_bounds(cards) else {
            return false;
        };
        let mut outer = RECT::default();
        let mut origin = POINT::default();
        // SAFETY: 主线程上的存活窗口；region 成功交给系统后由系统管理，失败时自行释放。
        unsafe {
            if GetWindowRect(hwnd, &mut outer) == 0 || ClientToScreen(hwnd, &mut origin) == 0 {
                return false;
            }
            let x = origin.x - outer.left;
            let y = origin.y - outer.top;
            let diameter = (style::RADIUS * 2.0 * scale).round() as i32;
            let region = CreateRoundRectRgn(
                x + (bounds.x * scale).round() as i32,
                y + (bounds.y * scale).round() as i32,
                x + ((bounds.x + bounds.width) * scale).round() as i32 + 1,
                y + ((bounds.y + bounds.height) * scale).round() as i32 + 1,
                diameter,
                diameter,
            );
            if region.is_null() {
                log::warn!("[TrayPanel] 创建 Windows 面板区域失败");
                false
            } else if SetWindowRgn(hwnd, region, 1) == 0 {
                DeleteObject(region);
                log::warn!("[TrayPanel] 设置 Windows 面板区域失败");
                false
            } else {
                true
            }
        }
    }

    /// 首次弹出时一次设好位置和客户区大小，之后只更新卡片的原生可见区域。
    pub fn apply(window: &WebviewWindow, frame: Option<Frame>, scale: f64, cards: Vec<CardRect>) {
        let target = window.clone();
        let _ = window.run_on_main_thread(move || {
            let Ok(hwnd) = target.hwnd() else {
                return;
            };
            if let Some(frame) = frame {
                // SAFETY: hwnd 来自 tao，窗口存活。
                unsafe {
                    let dpi = GetDpiForWindow(hwnd.0 as _);
                    set_client_frame(hwnd.0 as _, frame, scale);
                    // 跨到不同缩放的显示器时，WM_DPICHANGED 会改变非客户区；按新的边距再校准。
                    if GetDpiForWindow(hwnd.0 as _) != dpi {
                        set_client_frame(hwnd.0 as _, frame, scale);
                    }
                }
            }
            if set_card_region(hwnd.0 as _, scale, &cards) {
                // 先裁剪、再显示；不能在排队的主线程任务执行前露出整个预留画布。
                super::reveal(&target);
            }
        });
    }

    pub fn set_dark(window: &WebviewWindow, dark: Option<bool>) {
        let _ = window.set_theme(dark.map(|dark| {
            if dark {
                tauri::Theme::Dark
            } else {
                tauri::Theme::Light
            }
        }));
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn only_the_visible_cards_belong_to_the_window_region() {
            let main = CardRect {
                x: 300.0,
                y: 433.0,
                width: 320.0,
                height: 327.0,
            };
            let sub = CardRect {
                x: 0.0,
                width: 300.0,
                ..main
            };
            assert_eq!(card_bounds(&[]), None);
            assert_eq!(
                card_bounds(&[main]),
                Some(Frame {
                    x: 300.0,
                    y: 433.0,
                    width: 320.0,
                    height: 327.0,
                })
            );
            assert_eq!(
                card_bounds(&[main, sub]),
                Some(Frame {
                    x: 0.0,
                    y: 433.0,
                    width: 620.0,
                    height: 327.0,
                })
            );
        }

        #[test]
        fn shadow_borders_do_not_clip_the_webview() {
            // 实际观察到的 Windows 窗口：外框 620×327，客户区仅 604×318。
            let rect = outer_rect(
                Frame {
                    x: 1755.0,
                    y: 1002.0,
                    width: 620.0,
                    height: 327.0,
                },
                1.0,
                RECT {
                    left: 1755,
                    top: 1002,
                    right: 2375,
                    bottom: 1329,
                },
                RECT {
                    left: 0,
                    top: 0,
                    right: 604,
                    bottom: 318,
                },
                POINT { x: 1763, y: 1003 },
            );
            assert_eq!((rect.left, rect.top), (1747, 1001));
            assert_eq!((rect.right, rect.bottom), (2383, 1337));
            assert_eq!(rect.right - rect.left - 16, 620);
            assert_eq!(rect.bottom - rect.top - 9, 327);
        }

        #[test]
        fn scaled_submenu_expansion_keeps_the_client_right_and_bottom_fixed() {
            // 左侧的副屏可以有负坐标；125% / 150% 下也应按客户区锚定，不能把边框重复缩放。
            for (scale, border) in [(1.25, 10), (1.5, 12)] {
                let outer = RECT {
                    left: -1000,
                    top: 100,
                    right: 0,
                    bottom: 800,
                };
                let client = RECT {
                    left: 0,
                    top: 0,
                    right: 1000 - border * 2,
                    bottom: 699 - border,
                };
                let origin = POINT {
                    x: -1000 + border,
                    y: 101,
                };
                let collapsed = outer_rect(
                    Frame {
                        x: -500.0,
                        y: 373.0,
                        width: 320.0,
                        height: 327.0,
                    },
                    scale,
                    outer,
                    client,
                    origin,
                );
                let expanded = outer_rect(
                    Frame {
                        x: -800.0,
                        y: 300.0,
                        width: 620.0,
                        height: 400.0,
                    },
                    scale,
                    outer,
                    client,
                    origin,
                );
                assert_eq!(collapsed.right, expanded.right);
                // 高度分别取整后可相差一个物理像素。
                assert!((collapsed.bottom - expanded.bottom).abs() <= 1);
                assert_eq!(
                    expanded.right - expanded.left - border * 2,
                    (620.0 * scale) as i32
                );
                assert_eq!(
                    expanded.bottom - expanded.top - border - 1,
                    (400.0 * scale) as i32
                );
            }
        }
    }
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
mod platform {
    use tauri::{PhysicalPosition, PhysicalSize, WebviewWindow};

    use super::{CardRect, Frame};

    pub fn init(_window: &WebviewWindow) {}

    pub fn apply(window: &WebviewWindow, frame: Option<Frame>, scale: f64, _cards: Vec<CardRect>) {
        #[cfg(target_os = "linux")]
        {
            let layout_scale = window
                .gtk_window()
                .ok()
                .map(|window| crate::linux_window_geometry::layout_scale(&window))
                .unwrap_or(1.0);
            let blur_cards: Vec<_> = _cards
                .iter()
                .map(|card| CardRect {
                    x: card.x * layout_scale,
                    y: card.y * layout_scale,
                    width: card.width * layout_scale,
                    height: card.height * layout_scale,
                })
                .collect();
            super::wayland_blur::apply(window, &blur_cards);
        }
        let Some(frame) = frame else {
            return;
        };
        let _ = window.set_size(PhysicalSize::new(
            (frame.width * scale).round() as u32,
            (frame.height * scale).round() as u32,
        ));
        let _ = window.set_position(PhysicalPosition::new(
            (frame.x * scale).round() as i32,
            (frame.y * scale).round() as i32,
        ));
    }

    /// GTK 的主题是整个应用的，面板只靠网页自己的配色。
    pub fn set_dark(_window: &WebviewWindow, _dark: Option<bool>) {}
}

// ─── 命令 ──────────────────────────────────────────────────────────────────────

/// 收集要读库和设备文件，一次几十毫秒。同步命令跑在主线程上，弹出后那一串额度刷新
/// 会接连卡住主线程，悬停、展开子面板都跟着掉帧；挪到阻塞线程池上做。
/// 启动期的会话用量导入会按文件整事务占着库，这里一等就是好几秒到一分钟：前端不会一直
/// 等它，先按方位把面板显示出来（热开用上次的内容），数据到了再填。
#[tauri::command]
pub async fn tray_panel_state(app: AppHandle) -> Result<crate::tray::PanelModel, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        crate::tray::collect_panel_model(state.inner()).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

/// 面板挂载时取一次：第一次弹出时窗口是新建的，`tray-panel-show` 可能早于前端开始监听。
/// 页面加载慢于 `REVEAL_FALLBACK` 时窗口已经按兜底显示出来（待显示标记已清），这时也要
/// 返回这次的方位，否则面板一直是空的。
#[tauri::command]
pub fn tray_panel_placement(app: AppHandle) -> Option<PanelPlacement> {
    let visible = panel_window(&app).is_some_and(|window| window.is_visible().unwrap_or(false));
    if !PENDING_REVEAL.load(Ordering::Acquire) && !visible {
        return None;
    }
    ANCHOR
        .lock_recover()
        .as_ref()
        .map(|anchor| anchor.placement.clone())
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PanelLayout {
    pub seq: u64,
    pub width: f64,
    pub height: f64,
    /// 主面板左边在窗口里的横坐标。
    pub offset_x: f64,
    /// 窗口顶边相对贴图标那条边的纵坐标。
    pub offset_y: f64,
    pub cards: Vec<CardRect>,
    /// 界面主题：深 / 浅；跟随系统时为空。
    pub dark: Option<bool>,
}

/// 前端排好版后回报尺寸：摆好窗口和玻璃；这次弹出还没显示的话随即显示。
#[tauri::command]
pub fn tray_panel_layout(app: AppHandle, layout: PanelLayout) {
    let Some(anchor) = ANCHOR.lock_recover().clone() else {
        return;
    };
    if layout.seq != anchor.placement.seq || layout.width <= 0.0 || layout.height <= 0.0 {
        return;
    }
    let Some(window) = panel_window(&app) else {
        return;
    };
    {
        let mut applied = APPLIED_DARK.lock_recover();
        if *applied != Some(layout.dark) {
            *applied = Some(layout.dark);
            platform::set_dark(&window, layout.dark);
        }
    }
    let frame = Frame {
        x: anchor.x - layout.offset_x,
        y: anchor.y + layout.offset_y,
        width: layout.width,
        height: layout.height,
    };
    let move_window = {
        let mut applied = APPLIED_FRAME.lock_recover();
        let changed = *applied != Some(frame);
        *applied = Some(frame);
        changed
    };
    platform::apply(
        &window,
        move_window.then_some(frame),
        anchor.scale,
        layout.cards,
    );
    #[cfg(not(target_os = "windows"))]
    reveal(&window);
}

#[tauri::command]
pub fn tray_panel_hide(app: AppHandle) {
    hide_panel(&app);
}

/// 面板里点了一行：按原生菜单的事件 id 处理。切换供应商、项目、轻量模式之后面板留着
/// （看得到勾移到哪家），其余（打开页面、退出）先收起面板。
///
/// 必须是 async 命令：轻量模式下打开主窗口要新建窗口，Windows 上在同步命令里
/// `WebviewWindowBuilder::build()` 会死锁（WebView2 限制）。原生菜单的事件回调没有这个问题。
#[tauri::command]
pub async fn tray_panel_action(app: AppHandle, id: String) {
    let stays_open =
        id.starts_with("prov:") || id.starts_with("profile_") || id == "lightweight_mode";
    if !stays_open {
        if let Some(window) = panel_window(&app) {
            hide_window(&window, HideReason::Action);
        }
    }
    crate::tray::handle_tray_menu_event(&app, &id);
}

#[cfg(test)]
mod tests {
    use super::*;

    const WORK: Area = Area {
        left: 0.0,
        top: 25.0,
        right: 1440.0,
        bottom: 900.0,
    };

    #[test]
    fn menu_bar_icon_opens_downward_and_flips_submenu_left_near_the_right_edge() {
        let (x, y, placement) = place(
            (1300.0, 0.0, 22.0, 24.0),
            WORK,
            1,
            1.0,
            PanelTexts::from_language("en"),
        );
        assert_eq!(placement.edge, "top");
        assert_eq!(y, 24.0 + ICON_GAP);
        assert_eq!(x, WORK.right - SCREEN_MARGIN - MAIN_WIDTH);
        assert_eq!(placement.side, "left");
    }

    #[test]
    fn icon_on_the_left_expands_submenu_to_the_right() {
        let (x, _, placement) = place(
            (200.0, 0.0, 22.0, 24.0),
            WORK,
            1,
            1.0,
            PanelTexts::from_language("en"),
        );
        assert_eq!(x, 200.0 + 11.0 - MAIN_WIDTH / 2.0);
        assert_eq!(placement.side, "right");
    }

    #[test]
    fn brazilian_portuguese_has_its_own_panel_texts() {
        let texts = PanelTexts::from_language("pt-BR");
        assert_eq!(texts.switch_provider, "Alternar provedor");
        assert_eq!(texts.usage_tab, "Uso");
        assert_eq!(texts.open_panel, "Abrir painel rápido");
        assert_ne!(texts.quit, PanelTexts::from_language("zh").quit);
    }

    #[test]
    fn placement_carries_the_panel_texts_in_the_shape_the_frontend_reads() {
        let (_, _, placement) = place(
            (200.0, 0.0, 22.0, 24.0),
            WORK,
            1,
            1.0,
            PanelTexts::from_language("en"),
        );
        let json = serde_json::to_value(&placement).unwrap();
        assert_eq!(json["texts"]["quit"], "Quit");
        assert_eq!(json["texts"]["openMain"], "Open main window");
        assert_eq!(json["texts"]["lightweightMode"], "Lightweight mode");
    }

    #[test]
    fn bottom_taskbar_icon_opens_upward() {
        let work = Area {
            left: 0.0,
            top: 0.0,
            right: 1920.0,
            bottom: 1032.0,
        };
        let (_, y, placement) = place(
            (1700.0, 1040.0, 24.0, 40.0),
            work,
            1,
            1.0,
            PanelTexts::from_language("en"),
        );
        assert_eq!(placement.edge, "bottom");
        assert_eq!(y, work.bottom);
        assert_eq!(placement.bounds_top, SCREEN_MARGIN - y);
    }

    #[test]
    fn both_columns_fit_scaled_work_areas_including_negative_monitor_coordinates() {
        for (width, height) in [(1280.0, 720.0), (1366.0, 768.0), (2560.0, 1440.0)] {
            for scale in [1.0, 1.25, 1.5, 2.0, 2.5, 3.0] {
                for physical_left in [0.0, -width] {
                    let work = Area {
                        left: physical_left / scale,
                        top: 0.0,
                        right: (physical_left + width) / scale,
                        bottom: (height - 48.0) / scale,
                    };
                    // 左侧、居中及右侧图标均须为主 / 子面板预留足够的宽度。
                    for fraction in [0.1, 0.5, 0.95] {
                        let (x, y, p) = place(
                            (
                                work.left + (work.right - work.left) * fraction,
                                height / scale - 40.0 / scale,
                                24.0 / scale,
                                40.0 / scale,
                            ),
                            work,
                            1,
                            scale,
                            PanelTexts::from_language("en"),
                        );
                        let (left, right) = if p.side == "left" {
                            (x - p.gap - p.sub_width, x + p.main_width)
                        } else {
                            (x, x + p.main_width + p.gap + p.sub_width)
                        };
                        assert!(left >= work.left + SCREEN_MARGIN - 0.001);
                        assert!(right <= work.right - SCREEN_MARGIN + 0.001);
                        assert!(y <= work.bottom);
                        assert_eq!(p.scale_factor, scale);
                    }
                }
            }
        }
    }
}
