//! Keeps the AppImage's GTK input method off XIM, which freezes WebKitGTK as soon as an
//! editable element gets focus (#7746).
//!
//! linuxdeploy-plugin-gtk points GTK at a bundled `immodules.cache` that has no fcitx or
//! ibus entry. GTK resolves the input method in this order: `GTK_IM_MODULE`, the
//! `gtk-im-module` setting, then the locale, and XIM is the locale default for Chinese,
//! Japanese and Korean. The two functions below cover the first step and the last one.

use std::env;
use std::ffi::CStr;
use std::fs;
use std::path::Path;

use gtk::prelude::GtkSettingsExt;

const HOST_CACHES: [&str; 4] = [
    "/usr/lib/x86_64-linux-gnu/gtk-3.0/3.0.0/immodules.cache",
    "/usr/lib/aarch64-linux-gnu/gtk-3.0/3.0.0/immodules.cache",
    "/usr/lib64/gtk-3.0/3.0.0/immodules.cache",
    "/usr/lib/gtk-3.0/3.0.0/immodules.cache",
];

/// GTK's built-in context; it needs no module.
const SIMPLE: &str = "gtk-im-context-simple";

fn is_appimage() -> bool {
    env::var_os("APPIMAGE").is_some()
}

fn cache_contains(cache: &str, module: &str) -> bool {
    cache.lines().any(|line| {
        line.split_whitespace()
            .any(|token| token.trim_matches('"') == module)
    })
}

fn first_existing<'a>(paths: &[&'a str]) -> Option<&'a str> {
    paths.iter().copied().find(|path| Path::new(path).is_file())
}

/// Uses the host's module cache when the bundled one lacks the module the user selected
/// with `GTK_IM_MODULE`. Must run before GTK starts.
pub(crate) fn use_host_module_cache() {
    if !is_appimage() {
        return;
    }
    let (Some(module), Some(bundled)) = (
        env::var_os("GTK_IM_MODULE"),
        env::var_os("GTK_IM_MODULE_FILE"),
    ) else {
        return;
    };
    let module = module.to_string_lossy();
    if fs::read_to_string(bundled).is_ok_and(|cache| cache_contains(&cache, &module)) {
        return;
    }
    if let Some(host) = first_existing(&HOST_CACHES) {
        // GTK_EXE_PREFIX makes an unset GTK_IM_MODULE_FILE resolve back to the bundled
        // cache, so point GTK at a host cache explicitly.
        env::set_var("GTK_IM_MODULE_FILE", host);
    }
}

/// Falls back to GTK's built-in context where the locale would select XIM. This goes
/// through the in-process setting because an environment variable would leak into the
/// terminals we open. `GTK_IM_MODULE=xim` still selects XIM. Must run after GTK starts.
pub(crate) fn avoid_xim_locale_default() {
    if !is_appimage() {
        return;
    }
    // SAFETY: a null locale only queries the current value, and the result is copied
    // before anything else can change it.
    let locale = unsafe {
        let value = libc::setlocale(libc::LC_CTYPE, std::ptr::null());
        if value.is_null() {
            return;
        }
        CStr::from_ptr(value).to_string_lossy().into_owned()
    };
    if !defaults_to_xim(&locale) {
        return;
    }
    if let Some(settings) = gtk::Settings::default() {
        let current = settings.gtk_im_module();
        settings.set_gtk_im_module(Some(&with_simple_fallback(current.as_deref())));
    }
}

fn defaults_to_xim(locale: &str) -> bool {
    ["zh", "ja", "ko"]
        .iter()
        .any(|language| locale.starts_with(language))
}

/// The setting is a colon-separated preference list, so the user's choice stays first.
fn with_simple_fallback(current: Option<&str>) -> String {
    match current {
        Some(current) if !current.is_empty() => format!("{current}:{SIMPLE}"),
        _ => SIMPLE.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_input_method_module_in_cache() {
        let cache = r#""/usr/lib/gtk/immodules/im-fcitx5.so" "fcitx5" "Fcitx5""#;
        assert!(cache_contains(cache, "fcitx5"));
        assert!(!cache_contains(cache, "ibus"));
    }

    #[test]
    fn selects_the_first_existing_host_cache() {
        let dir = tempfile::tempdir().unwrap();
        let host = dir.path().join("immodules.cache");
        fs::write(&host, "fcitx5").unwrap();
        let missing = dir.path().join("missing.cache");
        let (missing, host) = (missing.to_str().unwrap(), host.to_str().unwrap());

        assert_eq!(first_existing(&[missing, host]), Some(host));
        assert_eq!(first_existing(&[missing]), None);
    }

    #[test]
    fn replaces_xim_only_for_locales_that_default_to_it() {
        for locale in ["zh_CN.UTF-8", "zh_TW", "ja_JP.UTF-8", "ko_KR.UTF-8"] {
            assert!(defaults_to_xim(locale), "{locale}");
        }
        for locale in ["C", "en_US.UTF-8", "pt_BR.UTF-8", "tr_TR.UTF-8"] {
            assert!(!defaults_to_xim(locale), "{locale}");
        }
    }

    #[test]
    fn keeps_the_users_input_method_setting_first() {
        assert_eq!(with_simple_fallback(None), SIMPLE);
        assert_eq!(with_simple_fallback(Some("")), SIMPLE);
        assert_eq!(
            with_simple_fallback(Some("ibus")),
            "ibus:gtk-im-context-simple"
        );
    }
}
