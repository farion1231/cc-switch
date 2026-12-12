//! Restore Linux main-window content geometry and track normal size in CSS pixels.
//! GTK takes content sizes, whereas Tao resize events can include decorations.

use crate::sync_utils::MutexExt;
use gtk::gdk::{self, Geometry as GdkGeometry, WindowHints, WindowState};
use gtk::prelude::{GtkWindowExt, MonitorExt, ObjectExt, WidgetExt};
use serde::{Deserialize, Serialize};
use std::cell::Cell;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tauri::{AppHandle, Manager, RunEvent, Window, Wry};
use tauri_plugin_window_state::{StateFlags, WindowExt};

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
struct ContentSize {
    width: i32,
    height: i32,
}

impl ContentSize {
    fn new(width: i32, height: i32) -> Self {
        Self { width, height }
    }

    fn at_least(self, minimum: Self) -> bool {
        self.width >= minimum.width && self.height >= minimum.height
    }

    fn scaled(self, factor: f64) -> Self {
        Self::new(
            (f64::from(self.width) * factor).round() as i32,
            (f64::from(self.height) * factor).round() as i32,
        )
    }

    fn capped(self, available: Self) -> Self {
        Self::new(
            self.width.min(available.width),
            self.height.min(available.height),
        )
    }
}

#[derive(Clone, Copy, Default, Deserialize, Serialize)]
struct Geometry {
    // The previous format stored GTK logical units. Treat those values as
    // layout dimensions, so an old 1000×650 window keeps that layout.
    #[serde(alias = "normal_size")]
    normal_size_css: Option<ContentSize>,
    maximized: bool,
}

struct SavedGeometry {
    path: PathBuf,
    geometry: Arc<Mutex<Geometry>>,
}

pub(crate) fn init() -> tauri::plugin::TauriPlugin<Wry> {
    tauri::plugin::Builder::new("linux-window-geometry")
        .setup(|app, _| {
            let directory = app.path().app_config_dir()?;
            let path = directory.join(".linux-window-geometry.json");
            app.manage(SavedGeometry {
                geometry: Arc::new(Mutex::new(read_geometry(&path, &directory))),
                path,
            });
            Ok(())
        })
        .on_window_ready(attach)
        .on_event(|app, event| {
            if matches!(event, RunEvent::Exit) {
                save(app);
            }
        })
        .build()
}

fn read_geometry(path: &Path, directory: &Path) -> Geometry {
    match std::fs::read(path) {
        Ok(bytes) => match serde_json::from_slice(&bytes) {
            Ok(geometry) => return geometry,
            Err(error) => log::warn!("Failed to parse Linux window geometry: {error}"),
        },
        Err(error) if error.kind() == ErrorKind::NotFound => {}
        Err(error) => log::warn!("Failed to read Linux window geometry: {error}"),
    }

    // Legacy width and height can already contain several rounds of
    // decoration growth. Use the configured normal size on the first launch.
    let maximized = std::fs::read(directory.join(".window-state.json"))
        .ok()
        .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
        .and_then(|state| state.pointer("/main/maximized")?.as_bool())
        .unwrap_or_default();
    Geometry {
        maximized,
        ..Geometry::default()
    }
}

fn css_to_gtk_factor(dpi: f64) -> f64 {
    // WebKitGTK applies GTK's font DPI / 96 as page zoom, in addition to
    // the surface scale that GTK and WebKit already share.
    let factor = dpi / 96.0;
    if factor.is_finite() && factor > 0.0 && (factor - 1.0).abs() > 0.02 {
        factor
    } else {
        1.0
    }
}

fn is_normal(surface: &gdk::Window) -> bool {
    !surface
        .state()
        .intersects(WindowState::MAXIMIZED | WindowState::ICONIFIED | WindowState::FULLSCREEN)
}

pub(crate) fn layout_scale(window: &gtk::ApplicationWindow) -> f64 {
    css_to_gtk_factor(WidgetExt::screen(window).map_or(-1.0, |screen| screen.resolution()))
}

fn apply_startup_size(
    window: &gtk::ApplicationWindow,
    preferred: ContentSize,
    minimum: ContentSize,
    factor: f64,
    mapped: bool,
) {
    let display = WidgetExt::display(window);
    let surface = window.window().filter(|_| mapped);
    if surface.as_ref().is_some_and(|surface| !is_normal(surface)) {
        return;
    }
    let work = surface
        .as_ref()
        .and_then(|surface| display.monitor_at_window(surface))
        .map(|monitor| monitor.workarea())
        .filter(|work| work.width() > 0 && work.height() > 0);
    let current = window.size();
    let frame = surface.as_ref().map(gdk::Window::frame_extents);
    let limit = ContentSize::new(i32::MAX, i32::MAX);
    let available = match work.as_ref() {
        Some(work) => {
            let extra_width = frame.as_ref().map_or(0, |f| (f.width() - current.0).max(0));
            let extra_height = frame
                .as_ref()
                .map_or(0, |f| (f.height() - current.1).max(0));
            ContentSize::new(
                (work.width() - extra_width).max(1),
                (work.height() - extra_height).max(1),
            )
        }
        // Before Wayland's output-enter event, GTK cannot tell us where the
        // compositor will place the window. Start with a size that can be
        // mapped on any output, then fit to the selected one. Leave room
        // for decorations so X11 does not auto-maximize it at map time.
        None => (0..display.n_monitors())
            .filter_map(|index| display.monitor(index))
            .map(|monitor| monitor.workarea())
            .filter(|work| work.width() > 0 && work.height() > 0)
            .fold(limit, |size, work| {
                const FRAME_MARGIN: i32 = 32;
                size.capped(ContentSize::new(
                    (work.width() - FRAME_MARGIN).max(1),
                    (work.height() - FRAME_MARGIN).max(1),
                ))
            }),
    };
    let (target, min) = startup_sizes(preferred, minimum, factor, available);
    let hints = GdkGeometry::new(
        min.width,
        min.height,
        0,
        0,
        0,
        0,
        0,
        0,
        0.0,
        0.0,
        gdk::Gravity::Center,
    );
    window.set_geometry_hints(None::<&gtk::Widget>, Some(&hints), WindowHints::MIN_SIZE);
    if !mapped || current != (target.width, target.height) {
        window.resize(target.width, target.height);
    }

    // On X11 GTK can also keep a previously saved origin inside the
    // selected work area. Wayland placement belongs to the compositor.
    if display.type_().name() == "GdkX11Display" {
        if let (Some(work), Some(frame)) = (work, frame) {
            let max_x = work.x() + (available.width - target.width).max(0);
            let max_y = work.y() + (available.height - target.height).max(0);
            let dx = frame.x().clamp(work.x(), max_x) - frame.x();
            let dy = frame.y().clamp(work.y(), max_y) - frame.y();
            if dx != 0 || dy != 0 {
                let (x, y) = window.position();
                window.move_(x + dx, y + dy);
            }
        }
    }
}

fn startup_sizes(
    preferred: ContentSize,
    minimum: ContentSize,
    factor: f64,
    available: ContentSize,
) -> (ContentSize, ContentSize) {
    // Round the minimum up so that a window at the resize limit has at
    // least the configured CSS viewport, including at fractional scales.
    let to_min = |dimension| (f64::from(dimension) * factor).ceil().max(1.0) as i32;
    let min = ContentSize::new(to_min(minimum.width), to_min(minimum.height)).capped(available);
    let scaled = preferred.scaled(factor);
    let size = ContentSize::new(scaled.width.max(min.width), scaled.height.max(min.height));
    (size.capped(available), min)
}

fn record_normal_size(
    window: &gtk::ApplicationWindow,
    geometry: &Mutex<Geometry>,
    minimum: ContentSize,
) {
    let Some(surface) = window.window().filter(|_| window.is_mapped()) else {
        return;
    };
    if is_normal(&surface) {
        let (width, height) = window.size();
        let size = ContentSize::new(width, height).scaled(1.0 / layout_scale(window));
        if size.at_least(minimum) {
            geometry.lock_recover().normal_size_css = Some(size);
        }
    }
}

fn restore_maximized(window: &gtk::ApplicationWindow, pending: &Rc<Cell<bool>>) {
    if !pending.get() {
        return;
    }
    let window = window.downgrade();
    let pending = Rc::clone(pending);
    // Give the compositor a normal geometry to restore.
    gtk::glib::timeout_add_local_once(Duration::from_millis(150), move || {
        if let Some(window) = window.upgrade().filter(WidgetExt::is_mapped) {
            if pending.replace(false) {
                window.maximize();
            }
        }
    });
}

fn attach(window: Window<Wry>) {
    if window.label() != "main" {
        return;
    }
    let app = window.app_handle();
    let saved = app.state::<SavedGeometry>();
    let Some(config) = app.config().app.windows.iter().find(|w| w.label == "main") else {
        return;
    };
    let minimum = ContentSize::new(
        config.min_width.unwrap_or(1.0).ceil() as i32,
        config.min_height.unwrap_or(1.0).ceil() as i32,
    );
    let default = ContentSize::new(config.width.ceil() as i32, config.height.ceil() as i32);

    let gtk_window = match window.gtk_window() {
        Ok(gtk_window) => gtk_window,
        Err(error) => {
            log::warn!("Failed to obtain GTK main window: {error}");
            return;
        }
    };

    if let Err(error) = window.restore_state(StateFlags::POSITION) {
        log::warn!("Failed to restore Linux window position: {error}");
    }
    let initial = *saved.geometry.lock_recover();
    let preferred = initial
        .normal_size_css
        .filter(|size| size.at_least(minimum))
        .unwrap_or(default);
    apply_startup_size(
        &gtk_window,
        preferred,
        minimum,
        layout_scale(&gtk_window),
        false,
    );

    let geometry = Arc::clone(&saved.geometry);
    gtk_window.connect_window_state_event(move |window, event| {
        if window.is_mapped() && event.changed_mask().contains(WindowState::MAXIMIZED) {
            geometry.lock_recover().maximized =
                event.new_window_state().contains(WindowState::MAXIMIZED);
        }
        gtk::glib::Propagation::Proceed
    });

    let initial_fit_pending = Rc::new(Cell::new(true));
    let maximize_pending = Rc::new(Cell::new(initial.maximized));
    let initial_fit_on_map = Rc::clone(&initial_fit_pending);
    let maximize_on_map = Rc::clone(&maximize_pending);
    let geometry = Arc::clone(&saved.geometry);
    gtk_window.connect_map(move |widget| {
        if !initial_fit_on_map.get() {
            return;
        }
        let window = widget.downgrade();
        let initial_fit_on_map = Rc::clone(&initial_fit_on_map);
        let maximize_on_map = Rc::clone(&maximize_on_map);
        let geometry = Arc::clone(&geometry);
        // Mapping can precede Wayland's output-enter event or X11's WM
        // placement. An unchanged X11 window need not allocate again.
        gtk::glib::timeout_add_local_once(Duration::from_millis(100), move || {
            let Some(window) = window.upgrade().filter(WidgetExt::is_mapped) else {
                return;
            };
            if initial_fit_on_map.replace(false) {
                apply_startup_size(&window, preferred, minimum, layout_scale(&window), true);
                record_normal_size(&window, &geometry, minimum);
                restore_maximized(&window, &maximize_on_map);
            }
        });
    });

    let fit_on_allocate = Rc::new(Cell::new(false));
    let fit_on_remap = Rc::clone(&fit_on_allocate);
    gtk_window.connect_unmap(move |_| fit_on_remap.set(true));
    let geometry = Arc::clone(&saved.geometry);
    let record_queued = Rc::new(Cell::new(false));
    gtk_window.connect_size_allocate(move |widget, _| {
        if !widget.is_mapped() || initial_fit_pending.get() {
            return;
        }
        if fit_on_allocate.replace(false) {
            let gtk_window = widget.downgrade();
            let window = window.clone();
            let maximize_pending = Rc::clone(&maximize_pending);
            gtk::glib::idle_add_local_once(move || {
                if let Some(gtk_window) = gtk_window.upgrade().filter(WidgetExt::is_mapped) {
                    crate::window_fit::fit_linux_window(&window, &gtk_window);
                    restore_maximized(&gtk_window, &maximize_pending);
                }
            });
        }
        if !record_queued.replace(true) {
            let window = widget.downgrade();
            let geometry = Arc::clone(&geometry);
            let record_queued = Rc::clone(&record_queued);
            // gtk_window_get_size can still return the previous configure
            // while GTK emits size-allocate.
            gtk::glib::idle_add_local_once(move || {
                record_queued.set(false);
                if let Some(window) = window.upgrade() {
                    record_normal_size(&window, &geometry, minimum);
                }
            });
        }
    });
}

pub(crate) fn save(app: &AppHandle) {
    let saved = app.state::<SavedGeometry>();
    let geometry = saved.geometry.lock_recover();
    match serde_json::to_vec(&*geometry) {
        Ok(bytes) => {
            if let Err(error) = crate::config::atomic_write(&saved.path, &bytes) {
                log::warn!("Failed to save Linux window geometry: {error}");
            }
        }
        Err(error) => log::warn!("Failed to encode Linux window geometry: {error}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DEFAULT: ContentSize = ContentSize {
        width: 1000,
        height: 650,
    };
    const MIN: ContentSize = ContentSize {
        width: 900,
        height: 600,
    };
    const LARGE: ContentSize = ContentSize {
        width: 2560,
        height: 1600,
    };

    #[test]
    fn startup_size_preserves_layout_at_fractional_dpi() {
        for (dpi, width, height, min_width, min_height) in [
            (96.0, 1000, 650, 900, 600),
            (120.0, 1250, 813, 1125, 750),
            (168.0, 1750, 1138, 1575, 1050),
        ] {
            let factor = css_to_gtk_factor(dpi);
            let (size, min) = startup_sizes(DEFAULT, MIN, factor, LARGE);
            assert_eq!(size, ContentSize::new(width, height));
            assert_eq!(min, ContentSize::new(min_width, min_height));
            assert_eq!(size.scaled(1.0 / factor), DEFAULT);
        }
        assert_eq!(css_to_gtk_factor(-1.0), 1.0);
        assert_eq!(css_to_gtk_factor(f64::NAN), 1.0);
    }

    #[test]
    fn work_area_caps_both_saved_size_and_minimum() {
        let saved = ContentSize::new(1400, 800);
        let available = ContentSize::new(1280, 710);
        assert_eq!(
            startup_sizes(saved, MIN, 1.75, available),
            (available, available),
        );
        assert_eq!(
            startup_sizes(saved, MIN, 1.25, LARGE).0,
            ContentSize::new(1750, 1000),
        );
    }

    #[test]
    fn saved_geometry_accepts_previous_format() {
        let old: Geometry =
            serde_json::from_str(r#"{"normal_size":{"width":1100,"height":700},"maximized":true}"#)
                .unwrap();
        assert_eq!(old.normal_size_css, Some(ContentSize::new(1100, 700)));
        assert!(old.maximized);
        let encoded = serde_json::to_value(old).unwrap();
        assert_eq!(encoded["normal_size_css"]["width"], 1100);
    }
}
