//! AppKit can track a status menu on the main window's Space even when the
//! click came from another application's fullscreen Space (#9582).
use std::{cell::Cell, ptr::NonNull, rc::Rc};

use block2::RcBlock;
use objc2::{rc::Retained, MainThreadMarker};
use objc2_app_kit::{
    NSApplication, NSApplicationActivationPolicy as Policy, NSMenuDidBeginTrackingNotification,
    NSMenuDidEndTrackingNotification, NSWindow, NSWindowStyleMask,
};
use objc2_foundation::{NSNotification, NSNotificationCenter, NSOperationQueue};
use tauri::{tray::TrayIcon, Manager};

// Keep the original NSStatusItem and its menu observers across visibility changes.
pub fn sync_visibility(tray: &TrayIcon) {
    let app = tray.app_handle().clone();
    if let Err(error) = tray.with_inner_tray_icon(move |tray| {
        if let Some(item) = tray.ns_status_item() {
            let visible = crate::settings::get_settings().show_in_tray;
            if item.isVisible() == visible {
                return;
            }
            if !visible {
                crate::tray::apply_tray_policy(&app, true);
            }
            item.setVisible(visible);
        }
    }) {
        log::warn!("更新菜单栏图标可见性失败: {error}");
    }
}

/// Install once for the lifetime of the status item. The menu itself is rebuilt
/// on refresh, so match it at the start and remember its identity until the end.
pub fn install(tray: &TrayIcon) {
    let app = tray.app_handle().clone();
    if let Err(error) = tray.with_inner_tray_icon(move |tray| {
        let Some(item) = tray.ns_status_item() else {
            return;
        };
        let tracking = Rc::new(Cell::new(None));
        // SAFETY: linked AppKit notification constants.
        let names = unsafe {
            [
                NSMenuDidBeginTrackingNotification,
                NSMenuDidEndTrackingNotification,
            ]
        };
        for (index, name) in names.into_iter().enumerate() {
            let item = item.clone();
            let app = app.clone();
            let tracking = tracking.clone();
            let block = RcBlock::new(move |note: NonNull<NSNotification>| {
                let Some(mtm) = MainThreadMarker::new() else {
                    return;
                };
                // SAFETY: the notification is valid for the callback duration.
                let Some(object) = (unsafe { note.as_ref() }).object() else {
                    return;
                };
                let id = Retained::as_ptr(&object) as usize;
                let native = NSApplication::sharedApplication(mtm);
                if index == 1 {
                    if tracking.get() == Some(id) {
                        tracking.set(None);
                        if native.activationPolicy() == Policy::Accessory
                            && app.get_webview_window("main").is_some_and(|w| {
                                // Cmd-H hides the application without minimizing its window.
                                native.isHidden()
                                    || w.is_visible().unwrap_or(false)
                                    || w.is_minimized().unwrap_or(false)
                            })
                        {
                            restore_regular_policy(&native);
                        }
                    }
                    return;
                }
                if tracking.get().is_some()
                    || item
                        .menu(mtm)
                        .is_none_or(|menu| Retained::as_ptr(&menu) as usize != id)
                    || native.activationPolicy() != Policy::Regular
                {
                    return;
                }
                let Some(main) = app.get_webview_window("main") else {
                    return;
                };
                let Ok(ptr) = main.ns_window() else {
                    return;
                };
                // SAFETY: Tauri owns the main window; the main queue runs this callback.
                let window = unsafe { &*ptr.cast::<NSWindow>() };
                // Changing policy can tear down our own fullscreen Space.
                if !window.isOnActiveSpace()
                    && !window.styleMask().contains(NSWindowStyleMask::FullScreen)
                    && native.setActivationPolicy(Policy::Accessory)
                {
                    tracking.set(Some(id));
                }
            });
            // SAFETY: the default center retains both blocks for the app lifetime.
            unsafe {
                NSNotificationCenter::defaultCenter().addObserverForName_object_queue_usingBlock(
                    Some(name),
                    None,
                    Some(&NSOperationQueue::mainQueue()),
                    &block,
                );
            }
        }
    }) {
        log::warn!("Could not observe macOS tray menu tracking: {error}");
    }
}

// Restoring the Dock icon can asynchronously activate our desktop. Preserve
// the app in front at dismissal, including a switch made while tracking.
fn restore_regular_policy(native: &NSApplication) {
    let front = crate::macos_tray_window::frontmost_other_app();
    if native.setActivationPolicy(Policy::Regular) {
        if let Some(front) = front {
            crate::macos_tray_window::return_focus(native, &front);
        }
    }
}
