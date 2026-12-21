use std::cell::Cell;
use std::ffi::{c_char, c_int, c_void, CStr};
use std::ptr::{self, NonNull};
use std::rc::Rc;

use gtk::glib::{translate::ToGlibPtr, ObjectExt, WeakRef};
use gtk::prelude::*;
use tauri::{AppHandle, Manager, WebviewWindow};

use super::{set_wayland_glass, style, CardRect};
use crate::linux_rendering::Rendering;

const GLOBAL_KEY: &str = "cc-switch-wayland-blur-global";
const PANEL_KEY: &str = "cc-switch-wayland-blur-panel";
const BLUR_CAPABILITY: u32 = 1;
const MARSHAL_DESTROY: u32 = 1;
type Proxy = c_void;

#[repr(C)]
struct Interface {
    name: *const c_char,
    version: c_int,
    method_count: c_int,
    methods: *const Message,
    event_count: c_int,
    events: *const Message,
}

#[repr(C)]
struct Message {
    name: *const c_char,
    signature: *const c_char,
    types: *const *const Interface,
}

struct Types<const N: usize>([*const Interface; N]);

// SAFETY: All descriptor pointers reference immutable static Wayland metadata.
unsafe impl Sync for Interface {}
unsafe impl Sync for Message {}
unsafe impl<const N: usize> Sync for Types<N> {}

// Interface metadata from wayland-protocols/staging/ext-background-effect.
static MANAGER: Interface = Interface {
    name: c"ext_background_effect_manager_v1".as_ptr(),
    version: 1,
    method_count: 2,
    methods: MANAGER_REQUESTS.as_ptr(),
    event_count: 1,
    events: MANAGER_EVENTS.as_ptr(),
};
static SURFACE_EFFECT: Interface = Interface {
    name: c"ext_background_effect_surface_v1".as_ptr(),
    version: 1,
    method_count: 2,
    methods: EFFECT_REQUESTS.as_ptr(),
    event_count: 0,
    events: ptr::null(),
};
const DESTROY: Message = Message {
    name: c"destroy".as_ptr(),
    signature: c"".as_ptr(),
    types: ptr::null(),
};
static GET_EFFECT_TYPES: Types<2> = Types([&SURFACE_EFFECT, &raw const wl_surface_interface]);
static REGION_TYPES: Types<1> = Types([&raw const wl_region_interface]);
static FLAG_TYPES: Types<1> = Types([ptr::null()]);
static MANAGER_REQUESTS: [Message; 2] = [
    DESTROY,
    Message {
        name: c"get_background_effect".as_ptr(),
        signature: c"no".as_ptr(),
        types: GET_EFFECT_TYPES.0.as_ptr(),
    },
];
static MANAGER_EVENTS: [Message; 1] = [Message {
    name: c"capabilities".as_ptr(),
    signature: c"u".as_ptr(),
    types: FLAG_TYPES.0.as_ptr(),
}];
static EFFECT_REQUESTS: [Message; 2] = [
    DESTROY,
    Message {
        name: c"set_blur_region".as_ptr(),
        signature: c"?o".as_ptr(),
        types: REGION_TYPES.0.as_ptr(),
    },
];

#[link(name = "wayland-client")]
extern "C" {
    static wl_registry_interface: Interface;
    static wl_surface_interface: Interface;
    static wl_region_interface: Interface;
    fn wl_display_create_queue(display: *mut Proxy) -> *mut c_void;
    fn wl_display_roundtrip_queue(display: *mut Proxy, queue: *mut c_void) -> c_int;
    fn wl_event_queue_destroy(queue: *mut c_void);
    fn wl_proxy_create_wrapper(proxy: *mut Proxy) -> *mut Proxy;
    fn wl_proxy_wrapper_destroy(wrapper: *mut Proxy);
    fn wl_proxy_set_queue(proxy: *mut Proxy, queue: *mut c_void);
    fn wl_proxy_get_version(proxy: *mut Proxy) -> u32;
    fn wl_proxy_add_listener(
        proxy: *mut Proxy,
        listener: *const c_void,
        data: *mut c_void,
    ) -> c_int;
    fn wl_proxy_marshal_flags(
        proxy: *mut Proxy,
        opcode: u32,
        interface: *const Interface,
        version: u32,
        flags: u32,
        ...
    ) -> *mut Proxy;
}

extern "C" {
    fn gdk_wayland_display_get_wl_display(display: *mut gtk::gdk::ffi::GdkDisplay) -> *mut Proxy;
    fn gdk_wayland_display_get_wl_compositor(display: *mut gtk::gdk::ffi::GdkDisplay)
        -> *mut Proxy;
    fn gdk_wayland_window_get_wl_surface(window: *mut gtk::gdk::ffi::GdkWindow) -> *mut Proxy;
}

#[repr(C)]
struct RegistryListener {
    global: unsafe extern "C" fn(*mut c_void, *mut Proxy, u32, *const c_char, u32),
    remove: unsafe extern "C" fn(*mut c_void, *mut Proxy, u32),
}

#[repr(C)]
struct ManagerListener {
    capabilities: unsafe extern "C" fn(*mut c_void, *mut Proxy, u32),
}

static REGISTRY_LISTENER: RegistryListener = RegistryListener {
    global: registry_global,
    remove: registry_remove,
};
static MANAGER_LISTENER: ManagerListener = ManagerListener { capabilities };

#[derive(Default)]
struct BlurGlobal {
    manager: Cell<Option<(u32, NonNull<Proxy>)>>,
    can_blur: Cell<bool>,
    panel: WeakRef<gtk::ApplicationWindow>,
}

impl BlurGlobal {
    fn manager(&self) -> Option<NonNull<Proxy>> {
        self.manager
            .get()
            .and_then(|(_, manager)| self.can_blur.get().then_some(manager))
    }

    fn set_capability(&self, can_blur: bool) {
        if self.can_blur.replace(can_blur) == can_blur {
            return;
        }
        // Reapply the cached bounds on recovery even if the layout is unchanged.
        if let Some(widget) = self.panel.upgrade().filter(|widget| widget.is_mapped()) {
            // SAFETY: The live widget owns the state installed by attach().
            if let Some(panel) = unsafe { widget.data::<Rc<PanelBlur>>(PANEL_KEY) } {
                unsafe { panel.as_ref() }.sync(&widget);
            }
        }
    }

    fn discover(display: &gtk::gdk::Display) -> Option<Box<Self>> {
        let global = Box::new(Self::default());
        // SAFETY: Only called for a live Wayland GdkDisplay on the GTK thread.
        // The private queue keeps the initial round trips from dispatching GTK
        // events reentrantly. The registry and its listener survive on GDK's
        // connection until it closes.
        unsafe {
            let connection = gdk_wayland_display_get_wl_display(display.to_glib_none().0);
            let queue = NonNull::new(wl_display_create_queue(connection))?;
            let registry = NonNull::new(wl_proxy_create_wrapper(connection)).and_then(|wrapper| {
                let wrapper = wrapper.as_ptr();
                wl_proxy_set_queue(wrapper, queue.as_ptr());
                let registry = wl_proxy_marshal_flags(
                    wrapper,
                    1,
                    &wl_registry_interface,
                    wl_proxy_get_version(wrapper),
                    0,
                    ptr::null_mut::<Proxy>(),
                );
                wl_proxy_wrapper_destroy(wrapper);
                NonNull::new(registry)
            });
            if let Some(registry) = registry {
                let data = ptr::from_ref(global.as_ref()).cast_mut().cast();
                let registry = registry.as_ptr();
                wl_proxy_add_listener(registry, ptr::from_ref(&REGISTRY_LISTENER).cast(), data);
                if wl_display_roundtrip_queue(connection, queue.as_ptr()) >= 0
                    && global.manager.get().is_some()
                {
                    wl_display_roundtrip_queue(connection, queue.as_ptr());
                }
                // GTK dispatches future capability changes on the default queue.
                wl_proxy_set_queue(registry, ptr::null_mut());
                if let Some((_, manager)) = global.manager.get() {
                    wl_proxy_set_queue(manager.as_ptr(), ptr::null_mut());
                }
            }
            wl_event_queue_destroy(queue.as_ptr());
            registry?;
        }
        Some(global)
    }

    fn for_display(display: &gtk::gdk::Display) -> Option<NonNull<Self>> {
        if display.is_closed() || display.type_().name() != "GdkWaylandDisplay" {
            return None;
        }
        // SAFETY: This private key always stores the listener state. Its address
        // is stable for the life of the GdkDisplay that dispatches its events.
        unsafe {
            if display.data::<Box<BlurGlobal>>(GLOBAL_KEY).is_none() {
                display.set_data(GLOBAL_KEY, Self::discover(display)?);
            }
            let global = display.data::<Box<BlurGlobal>>(GLOBAL_KEY)?.as_ref();
            Some(NonNull::from(global.as_ref()))
        }
    }
}

unsafe extern "C" fn registry_global(
    data: *mut c_void,
    registry: *mut Proxy,
    name: u32,
    interface: *const c_char,
    version: u32,
) {
    let global = &*data.cast::<BlurGlobal>();
    if version < 1
        || global.manager.get().is_some()
        || CStr::from_ptr(interface) != c"ext_background_effect_manager_v1"
    {
        return;
    }
    let manager = wl_proxy_marshal_flags(
        registry,
        0,
        &MANAGER,
        1,
        0,
        name,
        MANAGER.name,
        1_u32,
        ptr::null_mut::<Proxy>(),
    );
    if let Some(manager) = NonNull::new(manager) {
        wl_proxy_add_listener(
            manager.as_ptr(),
            ptr::from_ref(&MANAGER_LISTENER).cast(),
            data,
        );
        global.manager.set(Some((name, manager)));
    }
}

unsafe extern "C" fn registry_remove(data: *mut c_void, _: *mut Proxy, name: u32) {
    let global = &*data.cast::<BlurGlobal>();
    if let Some((_, manager)) = global.manager.get().filter(|&(id, _)| id == name) {
        global.manager.set(None);
        destroy(manager);
        global.set_capability(false);
    }
}

unsafe extern "C" fn capabilities(data: *mut c_void, _: *mut Proxy, flags: u32) {
    (&*data.cast::<BlurGlobal>()).set_capability(flags & BLUR_CAPABILITY != 0);
}

unsafe fn destroy(proxy: NonNull<Proxy>) {
    let proxy = proxy.as_ptr();
    wl_proxy_marshal_flags(
        proxy,
        0,
        ptr::null(),
        wl_proxy_get_version(proxy),
        MARSHAL_DESTROY,
    );
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Bounds {
    x: i32,
    y: i32,
    width: i32,
    height: i32,
}

impl Bounds {
    fn from_cards(cards: &[CardRect]) -> Option<Self> {
        let mut bounds = None::<(f64, f64, f64, f64)>;
        for card in cards.iter().take(2) {
            let right = card.x + card.width;
            let bottom = card.y + card.height;
            if card.width <= 0.0
                || card.height <= 0.0
                || [card.x, card.y, right, bottom]
                    .iter()
                    .any(|value| !(0.0..=32767.0).contains(value))
            {
                continue;
            }
            bounds = Some(match bounds {
                None => (card.x, card.y, right, bottom),
                Some((x, y, r, b)) => (x.min(card.x), y.min(card.y), r.max(right), b.max(bottom)),
            });
        }
        // The joined Linux layout covers one contiguous rectangle.
        bounds.map(|(x, y, right, bottom)| {
            let x = x.floor() as i32;
            let y = y.floor() as i32;
            Self {
                x,
                y,
                width: right.ceil() as i32 - x,
                height: bottom.ceil() as i32 - y,
            }
        })
    }

    fn rounded(self, mut add: impl FnMut(i32, i32, i32, i32)) {
        let radius = (style::RADIUS as i32).min(self.width.min(self.height) / 2);
        let diameter = 2 * radius;
        if self.height > diameter {
            add(self.x, self.y + radius, self.width, self.height - diameter);
        }
        for row in 0..radius {
            let dy = diameter - 2 * row - 1;
            let inset = (0..radius)
                .find(|&inset| {
                    let dx = diameter - 2 * inset - 1;
                    dx * dx + dy * dy <= diameter * diameter
                })
                .unwrap_or(radius);
            let width = self.width - 2 * inset;
            if width > 0 {
                add(self.x + inset, self.y + row, width, 1);
                add(self.x + inset, self.y + self.height - 1 - row, width, 1);
            }
        }
    }
}

struct PanelBlur {
    app: AppHandle,
    effect: Cell<Option<NonNull<Proxy>>>,
    bounds: Cell<Option<Bounds>>,
}

impl PanelBlur {
    fn sync(&self, widget: &gtk::ApplicationWindow) {
        if widget.is_mapped() {
            set_wayland_glass(&self.app, self.apply(widget));
        }
    }

    fn apply(&self, widget: &gtk::ApplicationWindow) -> bool {
        let Some(window) = widget.window() else {
            return false;
        };
        let display = gtk::prelude::WidgetExt::display(widget);
        // SAFETY: The display owns the listener state while we use it.
        let Some(manager) = BlurGlobal::for_display(&display)
            .and_then(|global| unsafe { global.as_ref() }.manager())
        else {
            return false;
        };
        let bounds = self.bounds.get();
        // SAFETY: GTK owns the currently mapped wl_surface. Requests are sent on
        // its thread and the effect is released synchronously when GTK unmaps it.
        unsafe {
            let surface = gdk_wayland_window_get_wl_surface(window.to_glib_none().0);
            if surface.is_null() {
                return false;
            }
            let effect = self.effect.get().or_else(|| {
                let effect = NonNull::new(wl_proxy_marshal_flags(
                    manager.as_ptr(),
                    1,
                    &SURFACE_EFFECT,
                    1,
                    0,
                    ptr::null_mut::<Proxy>(),
                    surface,
                ));
                self.effect.set(effect);
                effect
            });
            let Some(effect) = effect else { return false };
            let mut region = None;
            if let Some(bounds) = bounds {
                let compositor = gdk_wayland_display_get_wl_compositor(display.to_glib_none().0);
                let version = wl_proxy_get_version(compositor);
                region = NonNull::new(wl_proxy_marshal_flags(
                    compositor,
                    1,
                    &wl_region_interface,
                    version,
                    0,
                    ptr::null_mut::<Proxy>(),
                ));
                let Some(region) = region else { return false };
                bounds.rounded(|x, y, width, height| {
                    wl_proxy_marshal_flags(
                        region.as_ptr(),
                        1,
                        ptr::null(),
                        1,
                        0,
                        x,
                        y,
                        width,
                        height,
                    );
                });
            }
            wl_proxy_marshal_flags(
                effect.as_ptr(),
                1,
                ptr::null(),
                1,
                0,
                region.map_or(ptr::null_mut(), NonNull::as_ptr),
            );
            if let Some(region) = region {
                destroy(region);
            }
        }
        // The region is double-buffered; GTK commits the surface on redraw.
        widget.queue_draw();
        bounds.is_some()
    }

    fn unmap(&self, widget: &gtk::ApplicationWindow) {
        // SAFETY: The protocol permits destroying the effect after its surface
        // is gone. GTK3 destroys and recreates the wl_surface around each hide.
        if let Some(effect) = self
            .effect
            .take()
            .filter(|_| !gtk::prelude::WidgetExt::display(widget).is_closed())
        {
            unsafe { destroy(effect) };
        }
    }
}

pub(super) fn supports_blur(app: &AppHandle) -> bool {
    gtk::is_initialized_main_thread()
        && gtk::gdk::Display::default().is_some_and(|display| {
            display.default_screen().rgba_visual().is_some()
                && BlurGlobal::for_display(&display)
                    // SAFETY: The display owns the listener state while we use it.
                    .is_some_and(|global| unsafe { global.as_ref() }.manager().is_some())
        })
        && app
            .try_state::<Rendering>()
            .is_some_and(|rendering| rendering.supports_transparent_windows())
}

pub(super) fn attach(window: &WebviewWindow) {
    if !gtk::is_initialized_main_thread() {
        return;
    }
    let Ok(widget) = window.gtk_window() else {
        return;
    };
    let display = gtk::prelude::WidgetExt::display(&widget);
    let Some(global) = BlurGlobal::for_display(&display) else {
        return;
    };
    let panel = Rc::new(PanelBlur {
        app: window.app_handle().clone(),
        effect: Cell::default(),
        bounds: Cell::default(),
    });
    // SAFETY: The display owns the listener state. This private key is only
    // used for the blur state on this widget.
    unsafe {
        global.as_ref().panel.set(Some(&widget));
        widget.set_data(PANEL_KEY, panel.clone());
    }
    let on_map = panel.clone();
    widget.connect_map(move |widget| on_map.sync(widget));
    let on_unmap = panel.clone();
    widget.connect_unmap(move |widget| on_unmap.unmap(widget));
    widget.connect_destroy(move |widget| panel.unmap(widget));
}

pub(super) fn apply(window: &WebviewWindow, cards: &[CardRect]) {
    if !gtk::is_initialized_main_thread() {
        return;
    }
    let Ok(widget) = window.gtk_window() else {
        return;
    };
    // SAFETY: The widget owns its blur state for the duration of this call.
    if let Some(panel) = unsafe { widget.data::<Rc<PanelBlur>>(PANEL_KEY) } {
        let panel = unsafe { panel.as_ref() };
        let bounds = Bounds::from_cards(cards);
        if panel.bounds.replace(bounds) != bounds {
            panel.sync(&widget);
        }
    }
}
