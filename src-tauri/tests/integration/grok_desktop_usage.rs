use std::fs;

use cc_switch_lib::{get_grok_desktop_usage_status, set_grok_desktop_usage_enabled};
use serde_json::Value;

use crate::support::{ensure_test_home, reset_test_fs, test_mutex};

fn set(enabled: bool) -> Result<(), String> {
    tauri::async_runtime::block_on(set_grok_desktop_usage_enabled(enabled))
        .map_err(|e| e.to_string())
}

fn status() -> Value {
    serde_json::to_value(tauri::async_runtime::block_on(get_grok_desktop_usage_status()).unwrap())
        .unwrap()
}

#[test]
fn switch_installs_and_removes_the_desktop_usage_hook() {
    let _guard = test_mutex().lock().unwrap_or_else(|e| e.into_inner());
    reset_test_fs();
    let home = ensure_test_home();
    let hooks = home.join(".cursor/hooks.json");
    let scripts = home.join(".cc-switch/hooks");
    let script_count = || fs::read_dir(&scripts).map_or(0, |dir| dir.count());

    // 没有桌面端：默认开着，但不碰 ~/.cursor
    assert_eq!(status()["available"], false);
    assert_eq!(status()["enabled"], true);
    set(true).unwrap();
    assert!(!home.join(".cursor").exists());
    assert_eq!(script_count(), 0);

    fs::create_dir_all(home.join(".grok/build-desktop")).unwrap();
    assert_eq!(status()["available"], true);
    set(true).unwrap();
    let doc: Value = serde_json::from_str(&fs::read_to_string(&hooks).unwrap()).unwrap();
    assert_eq!(doc["version"], 1);
    let command = doc["hooks"]["stop"][0]["command"].as_str().unwrap();
    assert!(
        command.contains("cc-switch-grok-desktop-usage"),
        "{command}"
    );
    assert_eq!(script_count(), 1);

    set(false).unwrap();
    assert_eq!(status()["enabled"], false);
    assert!(!hooks.exists());
    assert_eq!(script_count(), 0);

    // 读不懂用户的文件：报错、不改文件、开关留在关
    fs::write(&hooks, "{ not json").unwrap();
    assert!(set(true).is_err());
    assert_eq!(fs::read_to_string(&hooks).unwrap(), "{ not json");
    assert_eq!(status()["enabled"], false);
    assert_eq!(status()["blocked"], true);
    assert_eq!(script_count(), 0);
}
