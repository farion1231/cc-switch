use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

use tauri::Manager;

static LIGHTWEIGHT_MODE: AtomicBool = AtomicBool::new(false);

/// 自动进入轻量模式的倒计时代数：每次重新开始或取消都会递增，
/// 旧的计时任务醒来后发现代数对不上就自行退出。
static AUTO_LIGHTWEIGHT_GENERATION: AtomicU64 = AtomicU64::new(0);

/// 主窗口隐藏到托盘后开始自动轻量模式倒计时（Clash Verge Rev 的「自动进入轻量模式」）。
/// 未开启、已在轻量模式或没有主窗口时不做任何事；重复调用会重新计时。
pub fn arm_auto_lightweight_timer(app: &tauri::AppHandle) {
    let settings = crate::settings::get_settings();
    if !settings.auto_lightweight_mode || is_lightweight_mode() {
        return;
    }
    let minutes =
        crate::settings::clamp_auto_lightweight_minutes(settings.auto_lightweight_minutes);
    let delay = Duration::from_secs(u64::from(minutes) * 60);
    let generation = AUTO_LIGHTWEIGHT_GENERATION.fetch_add(1, Ordering::AcqRel) + 1;
    let app = app.clone();
    log::info!("自动轻量模式：主窗口隐藏，{minutes} 分钟后进入轻量模式");
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(delay).await;
        if AUTO_LIGHTWEIGHT_GENERATION.load(Ordering::Acquire) != generation {
            return;
        }
        if is_lightweight_mode() {
            return;
        }
        // 倒计时期间主窗口被重新显示（例如由 Dock 唤回但焦点事件没送到）就不再进入。
        if main_window_showing(&app) {
            log::debug!("自动轻量模式：主窗口已重新显示，取消进入");
            return;
        }
        log::info!("自动轻量模式：倒计时结束，进入轻量模式");
        if let Err(e) = enter_lightweight_mode(&app) {
            log::error!("自动进入轻量模式失败: {e}");
        }
    });
}

fn is_main_window_showing(window: &tauri::WebviewWindow) -> bool {
    window.is_visible().unwrap_or(true) && !window.is_minimized().unwrap_or(false)
}

fn main_window_showing(app: &tauri::AppHandle) -> bool {
    app.get_webview_window("main")
        .is_some_and(|window| is_main_window_showing(&window))
}

/// 取消尚未到期的自动轻量模式倒计时。
pub fn disarm_auto_lightweight_timer() {
    AUTO_LIGHTWEIGHT_GENERATION.fetch_add(1, Ordering::AcqRel);
}

/// 设置保存后同步计时器：关闭开关立刻取消；开启且主窗口当前不可见则重新开始计时。
pub fn sync_auto_lightweight_timer(app: &tauri::AppHandle) {
    disarm_auto_lightweight_timer();
    if is_lightweight_mode() {
        return;
    }
    if !crate::settings::get_settings().auto_lightweight_mode {
        return;
    }
    let hidden = app
        .get_webview_window("main")
        .is_some_and(|window| !is_main_window_showing(&window));
    if hidden {
        arm_auto_lightweight_timer(app);
    }
}

pub fn enter_lightweight_mode(app: &tauri::AppHandle) -> Result<(), String> {
    disarm_auto_lightweight_timer();
    #[cfg(target_os = "windows")]
    {
        if let Some(window) = app.get_webview_window("main") {
            let _ = window.set_skip_taskbar(true);
        }
    }
    #[cfg(target_os = "macos")]
    {
        crate::tray::apply_tray_policy(app, false);
    }

    if let Some(window) = app.get_webview_window("main") {
        crate::save_window_state_before_exit(app);
        window
            .destroy()
            .map_err(|e| format!("销毁主窗口失败: {e}"))?;
    }
    // else: already in lightweight mode or window not found, just set the flag

    LIGHTWEIGHT_MODE.store(true, Ordering::Release);
    crate::session_manager::cache::global().set_enabled(false);
    crate::session_manager::search::release_idle_connection();
    crate::session_manager::providers::agy::clear_trajectory_cache();
    crate::services::session_usage_codex::clear_codex_replay_caches();
    persist_lightweight_mode(true);
    // 托盘面板也是一个 WebView：收着的当场释放，开着的（在面板里点的轻量模式）收起时释放。
    crate::tray_panel::release_if_lightweight(app);
    crate::tray::refresh_tray_menu(app);
    if let Some(state) = app.try_state::<crate::store::AppState>() {
        state.db.shrink_memory();
    }
    log::info!("进入轻量模式");
    Ok(())
}

pub fn exit_lightweight_mode(app: &tauri::AppHandle) -> Result<(), String> {
    use tauri::WebviewWindowBuilder;

    disarm_auto_lightweight_timer();
    if let Some(window) = app.get_webview_window("main") {
        crate::tray::reveal_main_window(&window, "lightweight-exit");
    } else {
        let window_config = app
            .config()
            .app
            .windows
            .iter()
            .find(|w| w.label == "main")
            .ok_or("主窗口配置未找到")?;

        let builder = WebviewWindowBuilder::from_config(app, window_config)
            .map_err(|e| format!("加载主窗口配置失败: {e}"))?;
        // Create the main window as a regular app. An accessory window created
        // over another app's fullscreen Space can be stranded there on activation.
        #[cfg(target_os = "macos")]
        crate::tray::apply_tray_policy(app, true);
        let window = builder.build().map_err(|e| {
            #[cfg(target_os = "macos")]
            crate::tray::apply_tray_policy(app, false);
            format!("创建主窗口失败: {e}")
        })?;
        crate::tray::reveal_main_window(&window, "lightweight-recreated");
    }

    LIGHTWEIGHT_MODE.store(false, Ordering::Release);
    crate::session_manager::cache::global().set_enabled(true);
    persist_lightweight_mode(false);
    crate::tray::refresh_tray_menu(app);
    log::info!("退出轻量模式");
    Ok(())
}

/// 记进 settings.json，下次启动按它恢复；写失败只记日志，不影响这次切换。
fn persist_lightweight_mode(enabled: bool) {
    if let Err(e) = crate::settings::set_lightweight_mode(enabled) {
        log::warn!("保存轻量模式状态失败: {e}");
    }
}

pub fn is_lightweight_mode() -> bool {
    LIGHTWEIGHT_MODE.load(Ordering::Acquire)
}
