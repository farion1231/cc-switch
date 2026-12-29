//! MiMo Desktop / MiMoCode configuration management.
//!
//! MiMo Desktop and the MiMoCode engine share the same provider configuration
//! file (`mimocode.jsonc`). This module reads and writes that file, following
//! the same patterns as [`crate::mcode_config`] but adapted for the JSONC
//! format and MiMo-specific structure.
//!
//! The desktop application also stores UI preferences in a separate
//! `preferences.json` (model selection, notification toggles, etc.).

use crate::config::{atomic_write_private, get_home_dir};
use crate::error::AppError;
use crate::jsonc_document::JsoncDocument;
use indexmap::IndexMap;
use serde_json::{json, Value};
use std::{
    fs,
    path::{Path, PathBuf},
    time::Duration,
};

// ─── Paths ────────────────────────────────────────────────────────────────────

/// Global config filenames in ascending precedence (later overrides earlier).
const CONFIG_FILENAMES: [&str; 3] = ["config.json", "mimocode.json", "mimocode.jsonc"];

fn non_empty_env(name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
}

fn absolute_env_path(name: &str) -> Option<PathBuf> {
    non_empty_env(name)
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
}

fn has_any_config_file(dir: &Path) -> bool {
    CONFIG_FILENAMES.iter().any(|name| dir.join(name).is_file())
}

fn default_xdg_config_dir(xdg_config_home: Option<&Path>, home: &Path) -> PathBuf {
    if let Some(xdg) = xdg_config_home.filter(|p| p.is_absolute()) {
        xdg.join("mimocode")
    } else {
        home.join(".config").join("mimocode")
    }
}

fn resolve_config_dir_with(
    override_dir: Option<&Path>,
    mimocode_config: Option<&Path>,
    mimocode_config_dir: Option<&Path>,
    mimocode_home: Option<&Path>,
    xdg_config_home: Option<&Path>,
    local_app_data_dir: Option<&Path>,
    home: &Path,
) -> PathBuf {
    if let Some(dir) = override_dir {
        return dir.to_path_buf();
    }
    if let Some(file) = mimocode_config {
        if let Some(parent) = file.parent().filter(|p| !p.as_os_str().is_empty()) {
            return parent.to_path_buf();
        }
        return PathBuf::from(".");
    }
    if let Some(dir) = mimocode_config_dir {
        return dir.to_path_buf();
    }
    // Per official docs, MIMOCODE_HOME must be an absolute path and nests configs under `config/`.
    if let Some(mimo_home) = mimocode_home.filter(|p| p.is_absolute()) {
        return mimo_home.join("config");
    }

    let xdg_dir = default_xdg_config_dir(xdg_config_home, home);
    if has_any_config_file(&xdg_dir) {
        return xdg_dir;
    }
    // On Windows some installations use %LOCALAPPDATA%\mimocode, while active CLI/Desktop
    // installations commonly use %USERPROFILE%\.config\mimocode. Prefer whichever already holds
    // a config file, falling back to ~/.config/mimocode when neither does.
    if let Some(local_dir) = local_app_data_dir {
        if has_any_config_file(local_dir) {
            return local_dir.to_path_buf();
        }
    }
    xdg_dir
}

fn resolve_config_read_paths_with(
    override_dir: Option<&Path>,
    mimocode_config: Option<&Path>,
    mimocode_config_dir: Option<&Path>,
    mimocode_home: Option<&Path>,
    xdg_config_home: Option<&Path>,
    local_app_data_dir: Option<&Path>,
    home: &Path,
) -> Vec<PathBuf> {
    if override_dir.is_none() {
        if let Some(file) = mimocode_config {
            return if file.exists() {
                vec![file.to_path_buf()]
            } else {
                Vec::new()
            };
        }
    }
    let dir = resolve_config_dir_with(
        override_dir,
        mimocode_config,
        mimocode_config_dir,
        mimocode_home,
        xdg_config_home,
        local_app_data_dir,
        home,
    );
    CONFIG_FILENAMES
        .iter()
        .map(|name| dir.join(name))
        .filter(|path| path.is_file())
        .collect()
}

fn resolve_config_write_path_with(
    override_dir: Option<&Path>,
    mimocode_config: Option<&Path>,
    mimocode_config_dir: Option<&Path>,
    mimocode_home: Option<&Path>,
    xdg_config_home: Option<&Path>,
    local_app_data_dir: Option<&Path>,
    home: &Path,
) -> PathBuf {
    if override_dir.is_none() {
        if let Some(file) = mimocode_config {
            return file.to_path_buf();
        }
    }
    let dir = resolve_config_dir_with(
        override_dir,
        mimocode_config,
        mimocode_config_dir,
        mimocode_home,
        xdg_config_home,
        local_app_data_dir,
        home,
    );
    // Write to the highest-precedence existing file so edits are not shadowed.
    CONFIG_FILENAMES
        .iter()
        .rev()
        .map(|name| dir.join(name))
        .find(|path| path.is_file())
        .unwrap_or_else(|| dir.join("mimocode.jsonc"))
}

fn windows_local_app_data_mimocode_dir() -> Option<PathBuf> {
    #[cfg(target_os = "windows")]
    {
        // Keep unit tests isolated when CC_SWITCH_TEST_HOME is set.
        if std::env::var_os("CC_SWITCH_TEST_HOME").is_some() {
            return None;
        }
        if let Some(local_app_data) = non_empty_env("LOCALAPPDATA") {
            return Some(PathBuf::from(local_app_data).join("mimocode"));
        }
        if let Some(user_profile) = non_empty_env("USERPROFILE") {
            return Some(
                PathBuf::from(user_profile)
                    .join("AppData")
                    .join("Local")
                    .join("mimocode"),
            );
        }
        None
    }
    #[cfg(not(target_os = "windows"))]
    {
        None
    }
}

struct EnvPaths {
    override_dir: Option<PathBuf>,
    mimocode_config: Option<PathBuf>,
    mimocode_config_dir: Option<PathBuf>,
    mimocode_home: Option<PathBuf>,
    xdg_config_home: Option<PathBuf>,
    local_app_data_dir: Option<PathBuf>,
    home: PathBuf,
}

impl EnvPaths {
    fn current() -> Self {
        Self {
            override_dir: crate::settings::get_override_dir(
                &crate::app_config::AppType::MimoDesktop,
            ),
            mimocode_config: non_empty_env("MIMOCODE_CONFIG").map(PathBuf::from),
            mimocode_config_dir: non_empty_env("MIMOCODE_CONFIG_DIR").map(PathBuf::from),
            mimocode_home: absolute_env_path("MIMOCODE_HOME"),
            xdg_config_home: absolute_env_path("XDG_CONFIG_HOME"),
            local_app_data_dir: windows_local_app_data_mimocode_dir(),
            home: get_home_dir(),
        }
    }
}

/// MiMo configuration directory.
///
/// Priority:
/// 1. CC Switch `mimoDesktopConfigDir` setting override
/// 2. `MIMOCODE_CONFIG` parent directory
/// 3. `MIMOCODE_CONFIG_DIR`
/// 4. `$MIMOCODE_HOME/config` (only when `MIMOCODE_HOME` is an absolute path)
/// 5. Existing config file under `$XDG_CONFIG_HOME/mimocode` / `~/.config/mimocode`
///    (preferred), then `%LOCALAPPDATA%\mimocode` on Windows, defaulting to `~/.config/mimocode`.
pub(crate) fn config_dir() -> PathBuf {
    let env = EnvPaths::current();
    resolve_config_dir_with(
        env.override_dir.as_deref(),
        env.mimocode_config.as_deref(),
        env.mimocode_config_dir.as_deref(),
        env.mimocode_home.as_deref(),
        env.xdg_config_home.as_deref(),
        env.local_app_data_dir.as_deref(),
        &env.home,
    )
}

/// Existing config files in ascending merge precedence (`config.json` < `mimocode.json` < `mimocode.jsonc`).
pub(crate) fn config_read_paths() -> Vec<PathBuf> {
    let env = EnvPaths::current();
    resolve_config_read_paths_with(
        env.override_dir.as_deref(),
        env.mimocode_config.as_deref(),
        env.mimocode_config_dir.as_deref(),
        env.mimocode_home.as_deref(),
        env.xdg_config_home.as_deref(),
        env.local_app_data_dir.as_deref(),
        &env.home,
    )
}

/// Path to the shared provider/MCP configuration file used for writes.
pub(crate) fn config_path() -> PathBuf {
    let env = EnvPaths::current();
    resolve_config_write_path_with(
        env.override_dir.as_deref(),
        env.mimocode_config.as_deref(),
        env.mimocode_config_dir.as_deref(),
        env.mimocode_home.as_deref(),
        env.xdg_config_home.as_deref(),
        env.local_app_data_dir.as_deref(),
        &env.home,
    )
}

/// Path to the desktop application's preferences file.
#[allow(dead_code)]
pub(crate) fn preferences_path() -> PathBuf {
    let base = dirs::config_dir()
        .or_else(|| dirs::home_dir().map(|h| h.join(".config")))
        .unwrap_or_else(|| get_home_dir().join(".config"));
    base.join("Xiaomi MiMo").join("preferences.json")
}

// ─── Reading ──────────────────────────────────────────────────────────────────

/// Parse a JSONC source string into a [`Value`].
///
/// Uses `json5` which accepts comments and trailing commas — the same engine
/// [`crate::jsonc_document::JsoncDocument`] uses for format-preserving edits.
#[allow(dead_code)]
fn read_jsonc(path: &Path) -> Result<Value, AppError> {
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Ok(json!({}));
        }
        Err(e) => return Err(AppError::io(path, e)),
    };
    if text.trim().is_empty() {
        return Ok(json!({}));
    }
    let value: Value = json5::from_str(&text)
        .map_err(|e| AppError::Config(format!("Failed to parse MiMo JSONC config: {e}")))?;
    if !value.is_object() {
        return Err(AppError::Config(
            "MiMo configuration root must be a JSON object".into(),
        ));
    }
    Ok(value)
}

#[allow(dead_code)]
fn read_json(path: &Path) -> Result<Value, AppError> {
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Ok(json!({}));
        }
        Err(e) => return Err(AppError::io(path, e)),
    };
    if text.trim().is_empty() {
        return Ok(json!({}));
    }
    let value: Value = serde_json::from_str(&text)
        .map_err(|e| AppError::Config(format!("Failed to parse MiMo preferences: {e}")))?;
    Ok(value)
}

/// Deep-merge JSON objects so higher-precedence config files override lower ones.
fn deep_merge_json(base: &mut Value, overlay: Value) {
    match (base, overlay) {
        (Value::Object(base_map), Value::Object(overlay_map)) => {
            for (key, value) in overlay_map {
                match base_map.get_mut(&key) {
                    Some(existing) if existing.is_object() && value.is_object() => {
                        deep_merge_json(existing, value);
                    }
                    _ => {
                        base_map.insert(key, value);
                    }
                }
            }
        }
        (base_slot, overlay_value) => {
            *base_slot = overlay_value;
        }
    }
}

/// Read and merge all existing global MiMo config files in precedence order.
pub(crate) fn read_merged_config() -> Result<Value, AppError> {
    let paths = config_read_paths();
    read_merged_config_from_paths(&paths)
}

fn read_merged_config_from_paths(paths: &[PathBuf]) -> Result<Value, AppError> {
    let mut merged = json!({});
    for path in paths {
        let value = read_jsonc(path)?;
        deep_merge_json(&mut merged, value);
    }
    Ok(merged)
}

// ─── Provider CRUD ────────────────────────────────────────────────────────────

/// Returns the merged `provider` map across global MiMo config files, or an empty map.
pub(crate) fn get_providers() -> Result<IndexMap<String, Value>, AppError> {
    let document = read_merged_config()?;
    match document.get("provider") {
        None | Some(Value::Null) => Ok(IndexMap::new()),
        Some(value) => {
            let providers: IndexMap<String, Value> = serde_json::from_value(value.clone())
                .map_err(|_| AppError::Config("Invalid MiMo provider configuration".into()))?;
            Ok(providers)
        }
    }
}

/// Checks whether a provider key exists in the live config.
pub(crate) fn provider_key_exists(id: &str) -> Result<bool, AppError> {
    let document = read_merged_config()?;
    Ok(document
        .get("provider")
        .and_then(Value::as_object)
        .is_some_and(|providers| providers.contains_key(id)))
}

/// Validates a MiMo provider configuration value.
pub(crate) fn validate_provider(id: &str, config: &Value) -> Result<(), AppError> {
    if id.is_empty()
        || id
            .chars()
            .any(|c| !c.is_ascii_alphanumeric() && !matches!(c, '-' | '_'))
    {
        return Err(AppError::InvalidInput(
            "MiMo provider key must contain letters, digits, '-' or '_'".into(),
        ));
    }
    let base_url = config
        .pointer("/options/baseURL")
        .and_then(Value::as_str)
        .unwrap_or_default();
    if !url::Url::parse(base_url)
        .is_ok_and(|url| matches!(url.scheme(), "http" | "https") && url.host_str().is_some())
    {
        return Err(AppError::InvalidInput(
            "Enter a valid MiMo endpoint URL".into(),
        ));
    }
    if config
        .pointer("/options/apiKey")
        .and_then(Value::as_str)
        .is_none_or(|key| key.trim().is_empty())
    {
        return Err(AppError::InvalidInput("Enter an API key".into()));
    }
    if config
        .get("models")
        .and_then(Value::as_object)
        .is_none_or(|models| models.is_empty() || models.keys().any(|id| id.trim().is_empty()))
    {
        return Err(AppError::InvalidInput("Add at least one MiMo model".into()));
    }
    Ok(())
}

// ─── Locking ──────────────────────────────────────────────────────────────────

/// Directory-based lock (same approach as [`crate::mcode_config::ConfigLock`]).
struct ConfigLock(PathBuf);
impl Drop for ConfigLock {
    fn drop(&mut self) {
        let _ = fs::remove_dir(&self.0);
    }
}

fn acquire_lock(path: &Path) -> Result<ConfigLock, AppError> {
    let lock_path = PathBuf::from(format!("{}.lock", path.display()));
    if let Err(error) = fs::create_dir(&lock_path) {
        if error.kind() != std::io::ErrorKind::AlreadyExists {
            return Err(AppError::io(&lock_path, error));
        }
        let stale = fs::metadata(&lock_path)
            .and_then(|metadata| metadata.modified())
            .ok()
            .and_then(|mtime| mtime.elapsed().ok())
            .is_some_and(|age| age > Duration::from_secs(10));
        if !stale {
            return Err(AppError::Conflict(
                "MiMo configuration is busy; retry after MiMo finishes saving".into(),
            ));
        }
        fs::remove_dir(&lock_path).map_err(|e| AppError::io(&lock_path, e))?;
        fs::create_dir(&lock_path).map_err(|e| AppError::io(&lock_path, e))?;
    }
    Ok(ConfigLock(lock_path))
}

fn write_section_entry(
    path: &Path,
    section: &str,
    id: &str,
    entry_value: Option<Value>,
    create_only: bool,
) -> Result<(), AppError> {
    fs::create_dir_all(path.parent().expect("MiMo configuration directory"))
        .map_err(|e| AppError::Message(format!("Cannot create MiMo directory: {e}")))?;
    let canonical = if path.exists() {
        fs::canonicalize(path).map_err(|e| AppError::Message(e.to_string()))?
    } else {
        path.to_path_buf()
    };
    let _lock = acquire_lock(&canonical)?;

    // Read existing source (if any) for format-preserving edits.
    let existing_source = match fs::read_to_string(&canonical) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(AppError::io(&canonical, e)),
    };

    let mut document = if existing_source.trim().is_empty() {
        // No existing file: start from a minimal JSONC document.
        JsoncDocument::parse("{\n}\n")
            .map_err(|e| AppError::Config(format!("Failed to parse empty MiMo config: {e}")))?
    } else {
        JsoncDocument::parse(&existing_source)
            .map_err(|e| AppError::Config(format!("Failed to parse MiMo JSONC config: {e}")))?
    };

    // Apply the change to the semantic value.
    let mut desired = document.value().clone();
    let root = desired
        .as_object_mut()
        .ok_or_else(|| AppError::Config("MiMo configuration root must be an object".into()))?;
    if let Some(value) = entry_value {
        let entry = root
            .entry(section.to_string())
            .or_insert_with(|| Value::Object(serde_json::Map::new()));
        let map = entry
            .as_object_mut()
            .ok_or_else(|| AppError::Config(format!("Invalid MiMo '{section}' configuration")))?;
        if create_only && map.contains_key(id) {
            return Err(AppError::InvalidInput(format!(
                "MiMo {section} key '{id}' already exists"
            )));
        }
        map.insert(id.to_string(), value);
    } else {
        let Some(section_obj) = root.get_mut(section).and_then(Value::as_object_mut) else {
            return Ok(());
        };
        if section_obj.remove(id).is_none() {
            return Ok(());
        }
    }

    let changed = document
        .apply(&desired)
        .map_err(|e| AppError::Config(format!("Failed to apply MiMo config change: {e}")))?;
    if !changed {
        return Ok(());
    }

    let source = document
        .validated_source()
        .map_err(|e| AppError::Config(format!("Failed to serialize MiMo config: {e}")))?;
    atomic_write_private(path, source.as_bytes())
}

fn paths_containing_section_entry(paths: &[PathBuf], section: &str, id: &str) -> Vec<PathBuf> {
    let mut matched = Vec::new();
    for path in paths {
        if let Ok(value) = read_jsonc(path) {
            if value
                .get(section)
                .and_then(Value::as_object)
                .is_some_and(|map| map.contains_key(id))
            {
                matched.push(path.clone());
            }
        }
    }
    matched
}

fn remove_section_entry_from_paths(
    paths: &[PathBuf],
    section: &str,
    id: &str,
) -> Result<(), AppError> {
    let mut last_err = None;
    for path in paths.iter().rev() {
        let contains = read_jsonc(path).ok().is_some_and(|value| {
            value
                .get(section)
                .and_then(Value::as_object)
                .is_some_and(|map| map.contains_key(id))
        });
        if contains {
            if let Err(err) = write_section_entry(path, section, id, None, false) {
                last_err = Some(err);
            }
        }
    }
    if let Some(err) = last_err {
        return Err(err);
    }
    Ok(())
}

pub(crate) fn set_provider(id: &str, config: Value) -> Result<(), AppError> {
    validate_provider(id, &config)?;
    write_section_entry(&config_path(), "provider", id, Some(config), false)
}

pub(crate) fn add_provider(id: &str, config: Value) -> Result<(), AppError> {
    validate_provider(id, &config)?;
    if provider_key_exists(id)? {
        return Err(AppError::InvalidInput(format!(
            "MiMo provider key '{id}' already exists"
        )));
    }
    write_section_entry(&config_path(), "provider", id, Some(config), true)
}

pub(crate) fn remove_provider(id: &str) -> Result<(), AppError> {
    let paths = config_read_paths();
    if paths.is_empty() {
        return Ok(());
    }
    remove_section_entry_from_paths(&paths, "provider", id)
}

// ─── MCP CRUD ─────────────────────────────────────────────────────────────────

/// Returns the merged `mcp` map across global MiMo config files, or an empty map.
pub(crate) fn get_mcp_servers() -> Result<IndexMap<String, Value>, AppError> {
    let document = read_merged_config()?;
    match document.get("mcp") {
        None | Some(Value::Null) => Ok(IndexMap::new()),
        Some(value) => {
            let servers: IndexMap<String, Value> = serde_json::from_value(value.clone())
                .map_err(|_| AppError::Config("Invalid MiMo MCP configuration".into()))?;
            Ok(servers)
        }
    }
}

/// Writes or removes a single MCP entry in MiMo config files.
pub(crate) fn set_mcp_server(id: &str, native_spec: Option<Value>) -> Result<(), AppError> {
    match native_spec {
        Some(spec) => write_section_entry(&config_path(), "mcp", id, Some(spec), false),
        None => {
            let paths = config_read_paths();
            if paths.is_empty() {
                return Ok(());
            }
            remove_section_entry_from_paths(&paths, "mcp", id)
        }
    }
}

/// Writes or removes an MCP entry and commits the database change atomically,
/// rolling back all touched config files if `commit` fails.
pub(crate) fn sync_mcp_and_commit<T>(
    id: &str,
    native_spec: Option<Value>,
    commit: impl FnOnce() -> Result<T, AppError>,
) -> Result<T, AppError> {
    let target_paths = match native_spec {
        Some(_) => vec![config_path()],
        None => paths_containing_section_entry(&config_read_paths(), "mcp", id),
    };
    if target_paths.is_empty() {
        return commit();
    }
    write_and_commit_paths(
        &target_paths,
        || match native_spec {
            Some(spec) => write_section_entry(&target_paths[0], "mcp", id, Some(spec), false),
            None => remove_section_entry_from_paths(&target_paths, "mcp", id),
        },
        commit,
    )
}

// ─── Preferences ──────────────────────────────────────────────────────────────

/// Returns the parsed `preferences.json`, or an empty object.
#[allow(dead_code)]
pub(crate) fn get_preferences() -> Result<Value, AppError> {
    read_json(&preferences_path())
}

/// Atomically writes `preferences.json`.
#[allow(dead_code)]
pub(crate) fn set_preferences(preferences: &Value) -> Result<(), AppError> {
    let path = preferences_path();
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| AppError::Message(format!("Cannot create MiMo preferences dir: {e}")))?;
    }
    let json = serde_json::to_string_pretty(preferences)
        .map_err(|_| AppError::Config("Cannot serialize MiMo preferences".into()))?;
    atomic_write_private(&path, json.as_bytes())
}

/// Returns the currently selected model string (e.g. `"quickapi/dots3-note-prev"`).
#[allow(dead_code)]
pub(crate) fn current_model() -> Result<String, AppError> {
    let prefs = get_preferences()?;
    Ok(prefs
        .get("model")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string())
}

/// Sets the currently selected model string in `preferences.json`.
#[allow(dead_code)]
pub(crate) fn set_current_model(model: &str) -> Result<(), AppError> {
    let mut prefs = get_preferences()?;
    if let Some(obj) = prefs.as_object_mut() {
        obj.insert("model".to_string(), Value::String(model.to_string()));
    }
    set_preferences(&prefs)
}

/// Returns the notification settings object from `preferences.json`.
#[allow(dead_code)]
pub(crate) fn get_task_notifications() -> Result<Value, AppError> {
    let prefs = get_preferences()?;
    Ok(prefs.get("taskNotifications").cloned().unwrap_or_else(|| {
        json!({
            "completion": "unfocused",
            "permission": true,
            "question": true,
            "failure": true,
        })
    }))
}

/// Sets the notification settings object in `preferences.json`.
#[allow(dead_code)]
pub(crate) fn set_task_notifications(notifications: &Value) -> Result<(), AppError> {
    let mut prefs = get_preferences()?;
    if let Some(obj) = prefs.as_object_mut() {
        obj.insert("taskNotifications".to_string(), notifications.clone());
    }
    set_preferences(&prefs)
}

// ─── Atomic write + commit ────────────────────────────────────────────────────

/// Callers hold their feature lock across the native write and database commit.
fn write_and_commit_paths<T>(
    paths: &[PathBuf],
    write: impl FnOnce() -> Result<(), AppError>,
    commit: impl FnOnce() -> Result<T, AppError>,
) -> Result<T, AppError> {
    let mut backups: Vec<(PathBuf, Option<Vec<u8>>)> = Vec::with_capacity(paths.len());
    for path in paths {
        let previous = match fs::read(path) {
            Ok(bytes) => Some(bytes),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
            Err(error) => return Err(AppError::io(path, error)),
        };
        backups.push((path.clone(), previous));
    }
    write()?;
    match commit() {
        Ok(result) => Ok(result),
        Err(error) => {
            for (path, previous) in backups.into_iter().rev() {
                let rollback = match previous {
                    Some(bytes) => atomic_write_private(&path, &bytes),
                    None => fs::remove_file(&path).map_err(|error| AppError::io(&path, error)),
                };
                if let Err(rollback_error) = rollback {
                    return Err(AppError::Message(format!(
                        "Config update failed ({error}); restoring {} also failed: {rollback_error}",
                        path.display()
                    )));
                }
            }
            Err(error)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn config_dir_uses_xdg_home() {
        let dir = resolve_config_dir_with(
            None,
            None,
            None,
            None,
            None,
            None,
            Path::new("/tmp/test-home"),
        );
        assert_eq!(
            dir,
            Path::new("/tmp/test-home").join(".config").join("mimocode")
        );
    }

    #[test]
    fn config_dir_priority_matches_docs_and_prefers_existing_xdg_on_windows() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("home");
        let xdg_dir = home.join(".config").join("mimocode");
        let local_dir = tmp.path().join("local").join("mimocode");
        let mimo_home = tmp.path().join("mimo-home");
        let custom_dir = tmp.path().join("custom-dir");
        let custom_file = custom_dir.join("custom.jsonc");
        let override_dir = tmp.path().join("override-dir");

        fs::create_dir_all(&xdg_dir).unwrap();
        fs::create_dir_all(&local_dir).unwrap();

        // Neither has a config file -> defaults to ~/.config/mimocode.
        assert_eq!(
            resolve_config_dir_with(None, None, None, None, None, Some(&local_dir), &home),
            xdg_dir
        );

        // Only LOCALAPPDATA has a config file -> falls back to LOCALAPPDATA.
        fs::write(local_dir.join("mimocode.jsonc"), "{}").unwrap();
        assert_eq!(
            resolve_config_dir_with(None, None, None, None, None, Some(&local_dir), &home),
            local_dir
        );

        // Both have a config file -> ~/.config/mimocode wins (matches real Windows CLI/Desktop).
        fs::write(xdg_dir.join("mimocode.jsonc"), "{}").unwrap();
        assert_eq!(
            resolve_config_dir_with(None, None, None, None, None, Some(&local_dir), &home),
            xdg_dir
        );

        // MIMOCODE_HOME nests configs under `config/` and ignores relative paths.
        assert_eq!(
            resolve_config_dir_with(
                None,
                None,
                None,
                Some(Path::new("relative/path")),
                None,
                Some(&local_dir),
                &home,
            ),
            xdg_dir
        );
        assert_eq!(
            resolve_config_dir_with(
                None,
                None,
                None,
                Some(&mimo_home),
                None,
                Some(&local_dir),
                &home,
            ),
            mimo_home.join("config")
        );

        // MIMOCODE_CONFIG_DIR > MIMOCODE_HOME.
        assert_eq!(
            resolve_config_dir_with(
                None,
                None,
                Some(&custom_dir),
                Some(&mimo_home),
                None,
                Some(&local_dir),
                &home,
            ),
            custom_dir
        );

        // MIMOCODE_CONFIG > MIMOCODE_CONFIG_DIR.
        assert_eq!(
            resolve_config_write_path_with(
                None,
                Some(&custom_file),
                Some(&custom_dir),
                Some(&mimo_home),
                None,
                Some(&local_dir),
                &home,
            ),
            custom_file
        );

        // CC Switch override > all env vars.
        assert_eq!(
            resolve_config_dir_with(
                Some(&override_dir),
                Some(&custom_file),
                Some(&custom_dir),
                Some(&mimo_home),
                None,
                Some(&local_dir),
                &home,
            ),
            override_dir
        );
    }

    #[test]
    fn merged_config_respects_file_precedence_and_preserves_jsonc_comments() {
        let tmp = tempfile::tempdir().unwrap();
        let config_json = tmp.path().join("config.json");
        let mimocode_json = tmp.path().join("mimocode.json");
        let mimocode_jsonc = tmp.path().join("mimocode.jsonc");

        fs::write(
            &config_json,
            r#"{"provider":{"a":{"options":{"baseURL":"https://old.example/v1","apiKey":"k1"},"models":{"m1":{}}}},"mcp":{"from_base":{"type":"remote","url":"https://base.example/mcp","enabled":true}}}"#,
        )
        .unwrap();
        fs::write(
            &mimocode_json,
            r#"{"provider":{"a":{"options":{"baseURL":"https://mid.example/v1"}},"b":{"options":{"baseURL":"https://b.example/v1","apiKey":"k2"},"models":{"m2":{}}}}}"#,
        )
        .unwrap();
        fs::write(
            &mimocode_jsonc,
            r#"{
  // User comment preserved
  "$schema": "https://mimo.xiaomi.com/mimocode/config.json",
  "provider": {
    "a": { "options": { "baseURL": "https://final.example/v1" } },
  },
}"#,
        )
        .unwrap();

        let paths = resolve_config_read_paths_with(
            Some(tmp.path()),
            None,
            None,
            None,
            None,
            None,
            tmp.path(),
        );
        assert_eq!(
            paths,
            vec![
                config_json.clone(),
                mimocode_json.clone(),
                mimocode_jsonc.clone()
            ]
        );

        let merged = read_merged_config_from_paths(&paths).unwrap();
        assert_eq!(
            merged["provider"]["a"]["options"]["baseURL"],
            "https://final.example/v1"
        );
        assert_eq!(merged["provider"]["a"]["options"]["apiKey"], "k1");
        assert_eq!(
            merged["provider"]["b"]["options"]["baseURL"],
            "https://b.example/v1"
        );
        assert_eq!(
            merged["mcp"]["from_base"]["url"],
            "https://base.example/mcp"
        );

        // Write MCP entry to highest-precedence JSONC while preserving comments.
        let write_path = resolve_config_write_path_with(
            Some(tmp.path()),
            None,
            None,
            None,
            None,
            None,
            tmp.path(),
        );
        assert_eq!(write_path, mimocode_jsonc);
        write_section_entry(
            &write_path,
            "mcp",
            "added",
            Some(json!({"type":"remote","url":"https://added.example/mcp","enabled":true})),
            false,
        )
        .unwrap();
        let raw = fs::read_to_string(&write_path).unwrap();
        assert!(raw.contains("// User comment preserved"));
        assert!(raw.contains("added.example/mcp"));

        // Removing an entry defined in a lower-precedence file clears it from that file too.
        remove_section_entry_from_paths(&paths, "mcp", "from_base").unwrap();
        let merged_after = read_merged_config_from_paths(&paths).unwrap();
        assert!(merged_after
            .get("mcp")
            .and_then(|m| m.get("from_base"))
            .is_none());
        assert_eq!(
            merged_after["mcp"]["added"]["url"],
            "https://added.example/mcp"
        );
    }

    #[test]
    fn write_and_commit_paths_rolls_back_on_error() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("mimocode.jsonc");
        fs::write(&path, "{\n  // original\n}\n").unwrap();

        let err: Result<(), AppError> = write_and_commit_paths(
            std::slice::from_ref(&path),
            || {
                write_section_entry(
                    &path,
                    "mcp",
                    "tmp",
                    Some(json!({"type":"remote","url":"https://x.example","enabled":true})),
                    false,
                )
            },
            || Err(AppError::Database("boom".into())),
        );
        assert!(err.is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), "{\n  // original\n}\n");
    }

    #[test]
    fn validate_provider_rejects_empty_key() {
        assert!(validate_provider(
            "",
            &json!({"options":{"baseURL":"https://x.com","apiKey":"k"},"models":{"m":{}}})
        )
        .is_err());
    }

    #[test]
    fn validate_provider_rejects_bad_url() {
        assert!(validate_provider(
            "ok",
            &json!({"options":{"baseURL":"ftp://x.com","apiKey":"k"},"models":{"m":{}}})
        )
        .is_err());
    }

    #[test]
    fn validate_provider_rejects_missing_key() {
        assert!(validate_provider(
            "ok",
            &json!({"options":{"baseURL":"https://x.com"},"models":{"m":{}}})
        )
        .is_err());
    }

    #[test]
    fn validate_provider_rejects_no_models() {
        assert!(validate_provider(
            "ok",
            &json!({"options":{"baseURL":"https://x.com","apiKey":"k"},"models":{}})
        )
        .is_err());
    }

    #[test]
    fn validate_provider_accepts_valid_config() {
        assert!(validate_provider(
            "ok",
            &json!({"options":{"baseURL":"https://x.com","apiKey":"k"},"models":{"m":{}}})
        )
        .is_ok());
    }
}
