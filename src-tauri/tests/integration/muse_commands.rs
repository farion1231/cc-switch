use cc_switch_lib::{AppType, EditorSave, Provider, ProviderService};
use serde_json::{json, Value};
use std::fs;
use std::path::PathBuf;

use crate::support::{create_test_state, ensure_test_home, reset_test_fs, test_mutex};

fn settings_path() -> PathBuf {
    ensure_test_home().join(".config/muse/settings.json")
}

fn live() -> Value {
    serde_json::from_str(&fs::read_to_string(settings_path()).unwrap()).unwrap()
}

fn relay(id: &str, key: &str) -> Provider {
    Provider::with_id(
        id.into(),
        format!("Relay {id}"),
        json!({
            "provider": "meta",
            "model": "muse-spark-1.3",
            "endpoint_transport": {
                "base_url": "https://relay.example.com/v1",
                "auth": "command",
                "bearer_command": ["printf", "%s", key]
            }
        }),
        None,
    )
}

fn official() -> Provider {
    Provider::with_id(
        "official".into(),
        "Meta".into(),
        json!({"provider": "meta"}),
        None,
    )
}

#[test]
fn the_first_provider_is_written_and_keeps_the_rest_of_settings_json() {
    let _guard = test_mutex().lock().unwrap();
    reset_test_fs();
    let state = create_test_state().unwrap();
    let path = settings_path();
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(
        &path,
        r#"{"schema_version":1,"tui":{"welcome_shown":true}}"#,
    )
    .unwrap();

    ProviderService::add(&state, AppType::Muse, relay("a", "sk-a"), true).unwrap();

    let live = live();
    assert_eq!(live["tui"]["welcome_shown"], true);
    assert_eq!(live["model"], "muse-spark-1.3");
    assert_eq!(live["endpoint_transport"]["bearer_command"][2], "sk-a");
    assert_eq!(
        ProviderService::current(&state, AppType::Muse).unwrap(),
        "a"
    );
}

#[test]
fn switching_replaces_the_endpoint_and_moves_the_current_pointer() {
    let _guard = test_mutex().lock().unwrap();
    reset_test_fs();
    let state = create_test_state().unwrap();
    ProviderService::add(&state, AppType::Muse, relay("a", "sk-a"), true).unwrap();
    ProviderService::add(&state, AppType::Muse, relay("b", "sk-b"), true).unwrap();
    // Only the first provider is applied on add.
    assert_eq!(live()["endpoint_transport"]["bearer_command"][2], "sk-a");

    ProviderService::switch(&state, AppType::Muse, "b").unwrap();
    assert_eq!(live()["endpoint_transport"]["bearer_command"][2], "sk-b");
    assert_eq!(
        ProviderService::current(&state, AppType::Muse).unwrap(),
        "b"
    );

    // A card without an endpoint hands Muse back to its own sign-in.
    ProviderService::add(&state, AppType::Muse, official(), true).unwrap();
    ProviderService::switch(&state, AppType::Muse, "official").unwrap();
    let live = live();
    assert!(live.get("endpoint_transport").is_none());
    assert!(live.get("model").is_none());
    assert_eq!(live["provider"], "meta");
    assert_eq!(live["schema_version"], 1);
}

#[test]
fn editing_rewrites_the_live_file_only_for_the_current_provider() {
    let _guard = test_mutex().lock().unwrap();
    reset_test_fs();
    let state = create_test_state().unwrap();
    ProviderService::add(&state, AppType::Muse, relay("a", "sk-a"), true).unwrap();
    ProviderService::add(&state, AppType::Muse, relay("b", "sk-b"), true).unwrap();

    ProviderService::update(&state, AppType::Muse, None, relay("b", "sk-b2")).unwrap();
    assert_eq!(live()["endpoint_transport"]["bearer_command"][2], "sk-a");

    ProviderService::update(&state, AppType::Muse, None, relay("a", "sk-a2")).unwrap();
    assert_eq!(live()["endpoint_transport"]["bearer_command"][2], "sk-a2");
}

#[cfg(unix)]
#[test]
fn the_written_file_is_private_and_the_first_write_is_backed_up() {
    use std::os::unix::fs::PermissionsExt;
    let _guard = test_mutex().lock().unwrap();
    reset_test_fs();
    let state = create_test_state().unwrap();
    let path = settings_path();
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, r#"{"schema_version":1,"model":"mine"}"#).unwrap();

    ProviderService::add(&state, AppType::Muse, relay("a", "sk-a"), true).unwrap();

    let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o600);
    let backups = ensure_test_home().join(".cc-switch/backups/live-first-write");
    let saved: Vec<String> = fs::read_dir(backups)
        .unwrap()
        .filter_map(|entry| fs::read_to_string(entry.unwrap().path()).ok())
        .collect();
    assert!(saved.iter().any(|text| text.contains("\"mine\"")));
}

#[test]
fn a_provider_with_an_unusable_endpoint_is_rejected_before_anything_is_written() {
    let _guard = test_mutex().lock().unwrap();
    reset_test_fs();
    let state = create_test_state().unwrap();
    let mut bad = relay("bad", "sk");
    bad.settings_config["endpoint_transport"]["base_url"] = json!("not a url");
    assert!(ProviderService::add(&state, AppType::Muse, bad, true).is_err());
    assert!(!settings_path().exists());
    assert!(state
        .db
        .get_provider_by_id("bad", &AppType::Muse)
        .unwrap()
        .is_none());
}

#[test]
fn switching_refuses_an_unreadable_settings_file_and_leaves_the_pointer_alone() {
    let _guard = test_mutex().lock().unwrap();
    reset_test_fs();
    let state = create_test_state().unwrap();
    ProviderService::add(&state, AppType::Muse, relay("a", "sk-a"), true).unwrap();
    ProviderService::add(&state, AppType::Muse, relay("b", "sk-b"), true).unwrap();
    fs::write(settings_path(), "{not json").unwrap();

    assert!(ProviderService::switch(&state, AppType::Muse, "b").is_err());
    assert_eq!(fs::read_to_string(settings_path()).unwrap(), "{not json");
    assert_eq!(
        ProviderService::current(&state, AppType::Muse).unwrap(),
        "a"
    );
}

#[test]
fn the_live_configuration_is_imported_once_as_default() {
    let _guard = test_mutex().lock().unwrap();
    reset_test_fs();
    let state = create_test_state().unwrap();
    // A fresh install has nothing to import.
    assert!(!ProviderService::import_default_config(&state, AppType::Muse).unwrap());

    let path = settings_path();
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(
        &path,
        r#"{"schema_version":1,"tui":{},"provider":"meta","model":"m",
            "endpoint_transport":{"base_url":"https://relay.example.com/v1","auth":"bearer"}}"#,
    )
    .unwrap();
    assert!(ProviderService::import_default_config(&state, AppType::Muse).unwrap());
    assert!(!ProviderService::import_default_config(&state, AppType::Muse).unwrap());

    let imported = state
        .db
        .get_provider_by_id("default", &AppType::Muse)
        .unwrap()
        .unwrap();
    assert_eq!(imported.category.as_deref(), Some("custom"));
    assert_eq!(imported.settings_config["model"], "m");
    assert!(imported.settings_config.get("tui").is_none());
    assert_eq!(
        ProviderService::current(&state, AppType::Muse).unwrap(),
        "default"
    );
}

#[test]
fn the_editor_shows_the_whole_file_and_saves_global_settings_to_live() {
    let _guard = test_mutex().lock().unwrap();
    reset_test_fs();
    let state = create_test_state().unwrap();
    let path = settings_path();
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, r#"{"schema_version":1,"tui":{"theme":"dark"}}"#).unwrap();
    ProviderService::add(&state, AppType::Muse, relay("a", "sk-a"), true).unwrap();
    ProviderService::add(&state, AppType::Muse, relay("b", "sk-b"), true).unwrap();

    // Editing the card that is not in use: the view is the file after switching to it.
    let row = relay("b", "sk-b");
    let view =
        ProviderService::editor_view(&state, AppType::Muse, &row.settings_config, None).unwrap();
    assert_eq!(view.settings["tui"]["theme"], "dark");
    assert_eq!(
        view.settings["endpoint_transport"]["bearer_command"][2],
        "sk-b"
    );

    let mut edited = relay("b", "sk-b2");
    let mut settings = view.settings.clone();
    settings["tui"]["theme"] = json!("light");
    settings["endpoint_transport"]["bearer_command"][2] = json!("sk-b2");
    edited.settings_config = settings;
    let save: EditorSave =
        serde_json::from_value(json!({"base": view.settings, "onConflict": "refuse"})).unwrap();
    ProviderService::update_from_editor(&state, AppType::Muse, None, edited, Some(save)).unwrap();

    // Global settings reach the live file; the other card's key fields do not.
    let live = live();
    assert_eq!(live["tui"]["theme"], "light");
    assert_eq!(live["endpoint_transport"]["bearer_command"][2], "sk-a");
    // The row holds only the members it owns.
    let saved = state
        .db
        .get_provider_by_id("b", &AppType::Muse)
        .unwrap()
        .unwrap();
    assert_eq!(
        saved.settings_config["endpoint_transport"]["bearer_command"][2],
        "sk-b2"
    );
    assert!(saved.settings_config.get("tui").is_none());
}
