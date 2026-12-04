//! Track normal content size and maximization on GTK. Tao's Linux resize
//! events can include client-side decorations, but GTK takes content sizes.

use crate::sync_utils::MutexExt;
use gtk::gdk::WindowState;
use gtk::prelude::{GtkWindowExt, ObjectExt, WidgetExt};
use serde::{Deserialize, Serialize};
use std::cell::Cell;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tauri::{AppHandle, Manager, RunEvent, Window, Wry};
use tauri_plugin_window_state::{StateFlags, WindowExt};

#[derive(Clone, Copy, Deserialize, Serialize)]
struct ContentSize {
    width: i32,
    height: i32,
}

impl ContentSize {
    fn meets_minimum(self, minimum: (i32, i32)) -> bool {
        self.width >= minimum.0 && self.height >= minimum.1
    }
}

#[derive(Clone, Copy, Default, Deserialize, Serialize)]
struct Geometry {
    normal_size: Option<ContentSize>,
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

fn attach(window: Window<Wry>) {
    if window.label() != "main" {
        return;
    }
    let app = window.app_handle();
    let saved = app.state::<SavedGeometry>();
    let Some(config) = app.config().app.windows.iter().find(|w| w.label == "main") else {
        return;
    };
    let minimum = (
        config.min_width.unwrap_or(1.0).ceil() as i32,
        config.min_height.unwrap_or(1.0).ceil() as i32,
    );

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
    if let Some(size) = initial.normal_size.filter(|s| s.meets_minimum(minimum)) {
        // Override Tao's pending config resize before the first map.
        gtk_window.resize(size.width, size.height);
    }

    let geometry = Arc::clone(&saved.geometry);
    gtk_window.connect_window_state_event(move |window, event| {
        if window.is_mapped() && event.changed_mask().contains(WindowState::MAXIMIZED) {
            geometry.lock_recover().maximized =
                event.new_window_state().contains(WindowState::MAXIMIZED);
        }
        gtk::glib::Propagation::Proceed
    });

    let fit_on_allocate = Rc::new(Cell::new(true));
    let fit_on_remap = Rc::clone(&fit_on_allocate);
    gtk_window.connect_unmap(move |_| fit_on_remap.set(true));
    let maximize_on_first_map = Rc::new(Cell::new(initial.maximized));
    let geometry = Arc::clone(&saved.geometry);
    gtk_window.connect_size_allocate(move |widget, _| {
        let Some(surface) = widget.window().filter(|_| widget.is_mapped()) else {
            return;
        };
        if fit_on_allocate.replace(false) {
            let gtk_window = widget.downgrade();
            let window = window.clone();
            let maximize_on_first_map = Rc::clone(&maximize_on_first_map);
            // Wait for GTK to finish the normal allocation before fitting or
            // maximizing so the compositor has a normal size to restore.
            gtk::glib::idle_add_local_once(move || {
                if let Some(gtk_window) = gtk_window.upgrade().filter(WidgetExt::is_mapped) {
                    crate::window_fit::fit_linux_window(&window, &gtk_window);
                    if maximize_on_first_map.get() {
                        let gtk_window = gtk_window.downgrade();
                        // TODO: Replace this delay when GTK/Tao exposes a signal that
                        // the compositor accepted the normal window geometry.
                        gtk::glib::timeout_add_local_once(Duration::from_millis(150), move || {
                            if let Some(gtk_window) =
                                gtk_window.upgrade().filter(WidgetExt::is_mapped)
                            {
                                if maximize_on_first_map.replace(false) {
                                    gtk_window.maximize();
                                }
                            }
                        });
                    }
                }
            });
        }
        if !surface
            .state()
            .intersects(WindowState::MAXIMIZED | WindowState::ICONIFIED | WindowState::FULLSCREEN)
        {
            let (width, height) = widget.size();
            let size = ContentSize { width, height };
            if size.meets_minimum(minimum) {
                geometry.lock_recover().normal_size = Some(size);
            }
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
