//! Muse Code (Meta's terminal coding agent, `muse`) keeps one active model
//! endpoint in `<config>/muse/settings.json`, where `<config>` is
//! `$XDG_CONFIG_HOME` or `~/.config`.
//!
//! A saved CC Switch provider is the set of top-level members of that file the
//! card owns: `provider`, `model`, `model_catalog` and `endpoint_transport`.
//! Switching merges those members into the live file and leaves every other
//! member (`tui`, permissions, MCP, ...) alone.
//!
//! `endpoint_transport.auth` is `"bearer"` (Muse sends the credential stored
//! with `muse auth set` / `muse login`) or `"command"` (Muse runs
//! `bearer_command` and uses its output as the bearer token). A card that
//! carries its own API key uses `"command"` with `["printf", "%s", <key>]`.
use crate::app_config::AppType;
use crate::config::{atomic_write_private, get_home_dir};
use crate::error::AppError;
use serde_json::{json, Map, Value};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::Mutex,
};

/// Serializes the read-modify-write of `settings.json`.
static WRITE_LOCK: Mutex<()> = Mutex::new(());

/// Top-level `settings.json` members a provider card owns.
pub(crate) const MANAGED_KEYS: [&str; 4] =
    ["provider", "model", "model_catalog", "endpoint_transport"];

const SETTINGS_SCHEMA_VERSION: u64 = 1;

/// `<config>/muse` for the given `XDG_CONFIG_HOME` value and home directory.
fn config_root(xdg_config_home: Option<&str>, home: &Path) -> PathBuf {
    xdg_config_home
        .map(str::trim)
        .filter(|dir| !dir.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".config"))
        .join("muse")
}

pub(crate) fn data_dir() -> PathBuf {
    if let Some(dir) = crate::settings::get_override_dir(&AppType::Muse) {
        return dir;
    }
    config_root(
        std::env::var("XDG_CONFIG_HOME").ok().as_deref(),
        &get_home_dir(),
    )
}

pub(crate) fn config_path() -> PathBuf {
    data_dir().join("settings.json")
}

/// Read `settings.json` as a JSON object. A missing file is an empty object; a
/// file that is not a JSON object is an error, so it is never overwritten.
pub(crate) fn read_document(path: &Path) -> Result<Map<String, Value>, AppError> {
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Map::new()),
        Err(error) => return Err(AppError::io(path, error)),
    };
    if text.trim().is_empty() {
        return Ok(Map::new());
    }
    match serde_json::from_str::<Value>(&text) {
        Ok(Value::Object(map)) => Ok(map),
        _ => Err(AppError::Config(
            "Invalid Muse Code settings.json: expected a JSON object".into(),
        )),
    }
}

fn is_non_empty_string(value: &Value) -> bool {
    value.as_str().is_some_and(|text| !text.trim().is_empty())
}

/// Check a provider card before it is saved or written. A card only holds the
/// members in [`MANAGED_KEYS`]; anything else is rejected rather than dropped
/// silently.
pub(crate) fn validate_settings(settings: &Value) -> Result<(), AppError> {
    let Some(object) = settings.as_object() else {
        return Err(AppError::InvalidInput(
            "Muse Code provider settings must be a JSON object".into(),
        ));
    };
    if let Some(key) = object
        .keys()
        .find(|key| !MANAGED_KEYS.contains(&key.as_str()))
    {
        return Err(AppError::InvalidInput(format!(
            "Unsupported Muse Code provider member '{key}'. Allowed: {}",
            MANAGED_KEYS.join(", ")
        )));
    }
    for key in ["provider", "model"] {
        if object
            .get(key)
            .is_some_and(|value| !is_non_empty_string(value))
        {
            return Err(AppError::InvalidInput(format!(
                "Muse Code '{key}' must be a non-empty string"
            )));
        }
    }
    if object
        .get("model_catalog")
        .is_some_and(|value| !value.is_array())
    {
        return Err(AppError::InvalidInput(
            "Muse Code 'model_catalog' must be an array".into(),
        ));
    }
    let Some(transport) = object.get("endpoint_transport") else {
        return Ok(());
    };
    let Some(transport) = transport.as_object() else {
        return Err(AppError::InvalidInput(
            "Muse Code 'endpoint_transport' must be an object".into(),
        ));
    };
    let base_url = transport
        .get("base_url")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or_default();
    let valid_url = url::Url::parse(base_url)
        .is_ok_and(|url| matches!(url.scheme(), "http" | "https") && url.host_str().is_some());
    if !valid_url {
        return Err(AppError::InvalidInput(
            "Muse Code 'endpoint_transport.base_url' must be an http(s) URL".into(),
        ));
    }
    if transport.get("auth").is_some_and(|auth| !auth.is_string()) {
        return Err(AppError::InvalidInput(
            "Muse Code 'endpoint_transport.auth' must be a string".into(),
        ));
    }
    if let Some(command) = transport.get("bearer_command") {
        let valid_command = command.as_array().is_some_and(|argv| {
            !argv.is_empty()
                && argv.iter().all(|arg| arg.is_string())
                && is_non_empty_string(&argv[0])
        });
        if !valid_command {
            return Err(AppError::InvalidInput(
                "Muse Code 'endpoint_transport.bearer_command' must be a non-empty string array"
                    .into(),
            ));
        }
    }
    if transport.get("auth").and_then(Value::as_str) == Some("command")
        && !transport.contains_key("bearer_command")
    {
        return Err(AppError::InvalidInput(
            "Muse Code 'endpoint_transport.bearer_command' is required when auth is \"command\""
                .into(),
        ));
    }
    Ok(())
}

/// Merge a provider card into a settings document: members the card has are
/// replaced, managed members it lacks are removed, everything else is kept.
fn merge_provider(document: &mut Map<String, Value>, settings: &Value) {
    let card = settings.as_object();
    for key in MANAGED_KEYS {
        match card.and_then(|card| card.get(key)) {
            Some(value) => {
                document.insert(key.to_string(), value.clone());
            }
            None => {
                document.remove(key);
            }
        }
    }
    document
        .entry("schema_version")
        .or_insert_with(|| json!(SETTINGS_SCHEMA_VERSION));
}

pub(crate) fn write_provider_to(path: &Path, settings: &Value) -> Result<(), AppError> {
    validate_settings(settings)?;
    let _guard = WRITE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut document = read_document(path)?;
    merge_provider(&mut document, settings);
    let mut text = serde_json::to_string_pretty(&Value::Object(document)).map_err(|error| {
        AppError::Config(format!("Cannot serialize Muse Code settings: {error}"))
    })?;
    text.push('\n');
    // The card may carry an API key: keep the file private like `muse auth`.
    atomic_write_private(path, text.as_bytes())
}

/// Write a provider card into the live `settings.json`.
pub(crate) fn write_provider(settings: &Value) -> Result<(), AppError> {
    write_provider_to(&config_path(), settings)
}

/// The managed members currently in `settings.json`, as a provider card.
pub(crate) fn read_provider_from(path: &Path) -> Result<Value, AppError> {
    let document = read_document(path)?;
    let card: Map<String, Value> = MANAGED_KEYS
        .iter()
        .filter_map(|key| {
            document
                .get(*key)
                .map(|value| ((*key).to_string(), value.clone()))
        })
        .collect();
    Ok(Value::Object(card))
}

pub(crate) fn read_live_settings() -> Result<Value, AppError> {
    read_provider_from(&config_path())
}

/// Whether the live file has anything worth importing as a provider.
pub(crate) fn has_managed_content(settings: &Value) -> bool {
    settings.as_object().is_some_and(|card| !card.is_empty())
}

/// `endpoint_transport.base_url` of a provider card, without a trailing slash.
pub(crate) fn provider_base_url(settings: &Value) -> Option<String> {
    settings
        .pointer("/endpoint_transport/base_url")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|url| !url.is_empty())
        .map(|url| url.trim_end_matches('/').to_string())
}

/// The API key a card carries in `bearer_command` (`["printf", "%s", <key>]`).
/// Cards that use Muse's stored login have none.
pub(crate) fn provider_api_key(settings: &Value) -> Option<String> {
    let argv = settings
        .pointer("/endpoint_transport/bearer_command")?
        .as_array()?;
    let program = argv.first()?.as_str()?;
    let name = Path::new(program).file_stem()?.to_str()?;
    if !name.eq_ignore_ascii_case("printf") || argv.len() != 3 || argv[1].as_str()? != "%s" {
        return None;
    }
    argv[2]
        .as_str()
        .map(str::trim)
        .filter(|key| !key.is_empty())
        .map(str::to_string)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_settings(content: Option<&str>) -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("muse").join("settings.json");
        if let Some(content) = content {
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, content).unwrap();
        }
        (dir, path)
    }

    fn card() -> Value {
        json!({
            "provider": "meta",
            "model": "muse-spark-1.3",
            "endpoint_transport": {
                "base_url": "https://relay.example.com/v1",
                "auth": "command",
                "bearer_command": ["printf", "%s", "sk-test"]
            }
        })
    }

    #[test]
    fn config_root_prefers_xdg_and_falls_back_to_home() {
        let home = Path::new("/home/u");
        assert_eq!(config_root(Some("/xdg"), home), PathBuf::from("/xdg/muse"));
        assert_eq!(
            config_root(Some("  "), home),
            PathBuf::from("/home/u/.config/muse")
        );
        assert_eq!(
            config_root(None, home),
            PathBuf::from("/home/u/.config/muse")
        );
    }

    #[test]
    fn writing_a_card_keeps_unmanaged_members_and_drops_stale_managed_ones() {
        let (_dir, path) = temp_settings(Some(
            r#"{"schema_version":1,"tui":{"welcome_shown":true},"model_catalog":[{"model_id":"old"}],"model":"old"}"#,
        ));
        write_provider_to(&path, &card()).unwrap();
        let written: Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(written["tui"]["welcome_shown"], true);
        assert_eq!(written["model"], "muse-spark-1.3");
        assert_eq!(
            written["endpoint_transport"]["base_url"],
            "https://relay.example.com/v1"
        );
        assert!(written.get("model_catalog").is_none());
        assert_eq!(written["schema_version"], 1);
    }

    #[test]
    fn writing_creates_the_file_with_a_schema_version() {
        let (_dir, path) = temp_settings(None);
        write_provider_to(&path, &json!({"model": "muse-spark-1.3"})).unwrap();
        let written: Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(
            written,
            json!({"schema_version": 1, "model": "muse-spark-1.3"})
        );
    }

    #[cfg(unix)]
    #[test]
    fn the_live_file_is_private() {
        use std::os::unix::fs::PermissionsExt;
        let (_dir, path) = temp_settings(None);
        write_provider_to(&path, &card()).unwrap();
        let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
    }

    #[test]
    fn an_unreadable_live_file_is_never_overwritten() {
        let (_dir, path) = temp_settings(Some("{not json"));
        assert!(write_provider_to(&path, &card()).is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), "{not json");
        let (_dir, path) = temp_settings(Some("[1]"));
        assert!(write_provider_to(&path, &card()).is_err());
    }

    #[test]
    fn reading_returns_only_the_managed_members() {
        let (_dir, path) = temp_settings(Some(
            r#"{"schema_version":1,"tui":{},"model":"m","endpoint_transport":{"base_url":"https://a.example/v1","auth":"bearer"}}"#,
        ));
        let read = read_provider_from(&path).unwrap();
        assert_eq!(
            read,
            json!({"model": "m", "endpoint_transport": {"base_url": "https://a.example/v1", "auth": "bearer"}})
        );
        let (_dir, missing) = temp_settings(None);
        assert_eq!(read_provider_from(&missing).unwrap(), json!({}));
        assert!(!has_managed_content(&json!({})));
    }

    #[test]
    fn validation_rejects_malformed_cards() {
        assert!(validate_settings(&card()).is_ok());
        assert!(validate_settings(&json!({})).is_ok());
        for bad in [
            json!([]),
            json!({"tui": {}}),
            json!({"model": ""}),
            json!({"provider": 3}),
            json!({"model_catalog": {}}),
            json!({"endpoint_transport": "https://a.example"}),
            json!({"endpoint_transport": {}}),
            json!({"endpoint_transport": {"base_url": "ftp://a.example"}}),
            json!({"endpoint_transport": {"base_url": "not a url"}}),
            json!({"endpoint_transport": {"base_url": "https://a.example", "auth": "command"}}),
            json!({"endpoint_transport": {"base_url": "https://a.example", "bearer_command": []}}),
            json!({"endpoint_transport": {"base_url": "https://a.example", "bearer_command": ["printf", 1]}}),
        ] {
            assert!(validate_settings(&bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn credentials_come_from_the_printf_bearer_command_only() {
        assert_eq!(provider_api_key(&card()).as_deref(), Some("sk-test"));
        assert_eq!(
            provider_base_url(
                &json!({"endpoint_transport": {"base_url": " https://a.example/v1/ "}})
            )
            .as_deref(),
            Some("https://a.example/v1")
        );
        for other in [
            json!({"endpoint_transport": {"base_url": "https://a.example", "auth": "bearer"}}),
            json!({"endpoint_transport": {"bearer_command": ["pass", "show", "muse"]}}),
            json!({"endpoint_transport": {"bearer_command": ["printf", "%s", " "]}}),
            json!({}),
        ] {
            assert_eq!(provider_api_key(&other), None, "{other}");
        }
        assert_eq!(
            provider_api_key(
                &json!({"endpoint_transport": {"bearer_command": ["/usr/bin/printf", "%s", "k"]}})
            )
            .as_deref(),
            Some("k")
        );
    }
}
