//! Adapter for Step Code's native configuration files.
//!
//! Step Code owns its active profile, login, and defaults in `<configRoot>/config.toml`.
//! CC Switch manages custom provider entries in `<configRoot>/models.json`, reads native
//! defaults/session hints from `config.toml`, and updates `defaultProvider`/`defaultModel`
//! using the same `<config_path>.lock` protocol as Step Code's `proper-lockfile`.

use crate::config::{atomic_write_private, get_home_dir};
use crate::error::AppError;
use crate::jsonc_document::JsoncDocument;
use indexmap::IndexMap;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::io::{ErrorKind, Read};
use std::ops::Range;
use std::path::{Component, Path, PathBuf};
use std::sync::{LazyLock, Mutex};
use std::time::Duration;
use std::{fs, thread};

pub(crate) const MAX_FILE_BYTES: u64 = 1024 * 1024;
pub(crate) const OFFICIAL_AUTH_PROVIDER: &str = "stepcode_oauth";
const LOCK_STALE_AFTER: Duration = Duration::from_secs(10);
static MODELS_LOCK: Mutex<()> = Mutex::new(());
static CONFIG_LOCK: Mutex<()> = Mutex::new(());
#[cfg(test)]
static TEST_AGENT_DIR: Mutex<Option<PathBuf>> = Mutex::new(None);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct StepCodeNativeDefaults {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default_provider: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default_model: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session_dir: Option<String>,
}

// --- Path resolution ---

#[derive(Debug, Clone, PartialEq, Eq)]
struct StepCodePaths {
    config_root: PathBuf,
    agent_dir: PathBuf,
}

impl StepCodePaths {
    fn from_agent_dir(path: &Path) -> Self {
        let agent_dir = normalize_lexical(path);
        let config_root = agent_dir
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| agent_dir.clone());
        Self {
            config_root,
            agent_dir,
        }
    }
}

fn normalize_lexical(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for part in path.components() {
        match part {
            Component::Prefix(p) => out.push(p.as_os_str()),
            Component::RootDir | Component::Normal(_) => out.push(part.as_os_str()),
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
        }
    }
    out
}

fn expand_tilde(home: &Path, raw: &str) -> PathBuf {
    if raw == "~" {
        return home.to_path_buf();
    }
    if let Some(rest) = raw.strip_prefix("~/").or_else(|| raw.strip_prefix("~\\")) {
        return rest
            .split(['/', '\\'])
            .filter(|s| !s.is_empty())
            .fold(home.to_path_buf(), |acc, seg| acc.join(seg));
    }
    PathBuf::from(raw)
}

fn resolve_override_path(raw: &str, home: &Path, cwd: Option<&Path>) -> Result<PathBuf, AppError> {
    let expanded = expand_tilde(home, raw);
    let abs = if expanded.is_absolute() {
        expanded
    } else {
        let base = match cwd {
            Some(dir) => dir.to_path_buf(),
            None => std::env::current_dir()
                .map_err(|e| AppError::Config(format!("Cannot resolve Step Code path: {e}")))?,
        };
        base.join(expanded)
    };
    Ok(normalize_lexical(&abs))
}

fn env_override_path(var: &str) -> Result<Option<PathBuf>, AppError> {
    let Ok(raw) = std::env::var(var) else {
        return Ok(None);
    };
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    resolve_override_path(trimmed, &get_home_dir(), None).map(Some)
}

fn resolve_paths(
    home: &Path,
    config_dir_env: Option<&str>,
    agent_dir_env: Option<&str>,
    cwd: Option<&Path>,
) -> Result<StepCodePaths, AppError> {
    if let Some(raw_agent) = agent_dir_env.map(str::trim).filter(|s| !s.is_empty()) {
        let abs = resolve_override_path(raw_agent, home, cwd)?;
        return Ok(StepCodePaths::from_agent_dir(&abs));
    }
    let dir_name = config_dir_env
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(".stepcode");
    let config_root = normalize_lexical(&home.join(dir_name.trim_start_matches(['/', '\\'])));
    let agent_dir = config_root.join("agent");
    Ok(StepCodePaths {
        config_root,
        agent_dir,
    })
}

fn current_paths() -> Result<StepCodePaths, AppError> {
    #[cfg(test)]
    if let Some(agent_dir) = TEST_AGENT_DIR.lock().expect("lock test dir").clone() {
        return Ok(StepCodePaths::from_agent_dir(&agent_dir));
    }
    let cfg = std::env::var("STEPCODE_CONFIG_DIR").ok();
    let agent = std::env::var("STEP_CODING_AGENT_DIR").ok();
    resolve_paths(&get_home_dir(), cfg.as_deref(), agent.as_deref(), None)
}

pub fn get_stepcode_config_root() -> Result<PathBuf, AppError> {
    Ok(current_paths()?.config_root)
}

pub fn get_stepcode_agent_dir() -> Result<PathBuf, AppError> {
    Ok(current_paths()?.agent_dir)
}

pub fn get_stepcode_models_path() -> Result<PathBuf, AppError> {
    Ok(get_stepcode_config_root()?.join("models.json"))
}

pub fn get_stepcode_config_path() -> Result<PathBuf, AppError> {
    Ok(get_stepcode_config_root()?.join("config.toml"))
}

pub(crate) fn get_stepcode_auth_path() -> Result<PathBuf, AppError> {
    if let Some(path) = env_override_path("STEPCODE_AUTH_PATH")? {
        return Ok(path);
    }
    Ok(get_stepcode_config_root()?.join("auth.json"))
}

pub(crate) fn get_stepcode_login_state_path() -> Result<PathBuf, AppError> {
    if let Some(path) = env_override_path("STEPCODE_LOGIN_STATE_PATH")? {
        return Ok(path);
    }
    if let Some(auth_path) = env_override_path("STEPCODE_AUTH_PATH")? {
        if let Some(parent) = auth_path.parent() {
            return Ok(parent.join("step-login.json"));
        }
    }
    Ok(get_stepcode_config_root()?.join("step-login.json"))
}

pub fn get_stepcode_skills_dir() -> Result<PathBuf, AppError> {
    Ok(get_stepcode_agent_dir()?.join("skills"))
}

pub fn get_stepcode_prompts_file() -> Result<PathBuf, AppError> {
    Ok(get_stepcode_agent_dir()?.join("AGENTS.md"))
}

/// Returns true if `<auth.json>` contains a non-empty `"step"` credential (`access` or `key`).
pub(crate) fn has_native_step_login() -> bool {
    let Ok(path) = get_stepcode_auth_path() else {
        return false;
    };
    let Ok(Some(bytes)) = read_bytes(&path) else {
        return false;
    };
    let Ok(raw) = std::str::from_utf8(&bytes) else {
        return false;
    };
    let Ok(doc) = serde_json::from_str::<Value>(raw.trim_start_matches('\u{feff}')) else {
        return false;
    };
    let Some(step) = doc.get("step").and_then(Value::as_object) else {
        return false;
    };
    ["access", "key"].iter().any(|field| {
        step.get(*field)
            .and_then(Value::as_str)
            .is_some_and(|s| !s.trim().is_empty())
    })
}

/// A Step Code official sign-in card binds a managed `stepcode_oauth` account; it never lives in
/// `models.json`.
pub(crate) fn is_official_provider(provider: &crate::provider::Provider) -> bool {
    provider.category.as_deref() == Some("official")
        || provider
            .meta
            .as_ref()
            .and_then(|meta| meta.auth_binding.as_ref())
            .is_some_and(|binding| binding.auth_provider.as_deref() == Some(OFFICIAL_AUTH_PROVIDER))
}

/// The managed account an official Step Code card is bound to, if any.
pub(crate) fn official_account_id(provider: &crate::provider::Provider) -> Option<String> {
    provider
        .meta
        .as_ref()
        .and_then(|meta| meta.managed_account_id_for(OFFICIAL_AUTH_PROVIDER))
        .map(|id| id.trim().to_string())
        .filter(|id| !id.is_empty())
}

// --- Byte-level I/O ---

fn read_bytes(path: &Path) -> Result<Option<Vec<u8>>, AppError> {
    let file = match fs::File::open(path) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(AppError::io(path, e)),
    };
    let mut bytes = Vec::new();
    file.take(MAX_FILE_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| AppError::io(path, e))?;
    if bytes.len() as u64 > MAX_FILE_BYTES {
        return Err(AppError::Config("stepcode.errors.fileTooLarge".into()));
    }
    Ok(Some(bytes))
}

fn ensure_private_parent(path: &Path) -> Result<(), AppError> {
    let parent = path.parent().ok_or_else(|| {
        AppError::Config(format!(
            "Step Code models path has no parent: {}",
            path.display()
        ))
    })?;
    let created = !parent.exists();
    fs::create_dir_all(parent).map_err(|e| AppError::io(parent, e))?;
    #[cfg(not(unix))]
    let _ = created;
    #[cfg(unix)]
    if created {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(parent, fs::Permissions::from_mode(0o700))
            .map_err(|e| AppError::io(parent, e))?;
    }
    Ok(())
}

// --- Native config.toml (read-only defaults) ---

struct ConfigToml {
    path: PathBuf,
    table: toml::Table,
}

fn byte_offset_to_line_column(text: &str, offset: usize) -> (usize, usize) {
    let mut i = offset.min(text.len());
    while i > 0 && !text.is_char_boundary(i) {
        i -= 1;
    }
    let prefix = &text[..i];
    let line = prefix.bytes().filter(|&b| b == b'\n').count() + 1;
    let col = prefix
        .rsplit_once('\n')
        .map_or(prefix, |(_, t)| t)
        .chars()
        .count()
        + 1;
    (line, col)
}

/// Format a TOML parse error with line/column only — never echo raw source lines
/// that could contain credentials or secrets.
pub(crate) fn sanitize_toml_error(
    message: &str,
    span: Option<Range<usize>>,
    source: &str,
) -> String {
    match span {
        Some(range) => {
            let (line, col) = byte_offset_to_line_column(source, range.start);
            format!("line {line}, column {col}: {message}")
        }
        None => message.to_string(),
    }
}

fn read_stepcode_config_table() -> Result<Option<ConfigToml>, AppError> {
    let path = get_stepcode_config_path()?;
    let Some(bytes) = read_bytes(&path)? else {
        return Ok(None);
    };
    let text = String::from_utf8(bytes).map_err(|_| {
        AppError::Config(format!(
            "Step Code config.toml must be UTF-8: {}",
            path.display()
        ))
    })?;
    let parsed: toml::Value = toml::from_str(&text).map_err(|err| {
        AppError::Config(format!(
            "Step Code config.toml is not valid TOML ({}): {}",
            path.display(),
            sanitize_toml_error(err.message(), err.span(), &text)
        ))
    })?;
    match parsed {
        toml::Value::Table(table) => Ok(Some(ConfigToml { path, table })),
        _ => Err(AppError::Config(format!(
            "Step Code config.toml root must be a table: {}",
            path.display()
        ))),
    }
}

pub fn read_stepcode_native_defaults() -> Result<StepCodeNativeDefaults, AppError> {
    let Some(cfg) = read_stepcode_config_table()? else {
        return Ok(StepCodeNativeDefaults::default());
    };
    Ok(StepCodeNativeDefaults {
        default_provider: optional_toml_string(&cfg.table, "defaultProvider", &cfg.path)?,
        default_model: optional_toml_string(&cfg.table, "defaultModel", &cfg.path)?,
        session_dir: optional_toml_string(&cfg.table, "sessionDir", &cfg.path)?,
    })
}

/// Read only `sessionDir` so a wrong-typed `defaultProvider`/`defaultModel` never hides sessions.
pub(crate) fn read_stepcode_session_dir() -> Result<Option<String>, AppError> {
    let Some(cfg) = read_stepcode_config_table()? else {
        return Ok(None);
    };
    optional_toml_string(&cfg.table, "sessionDir", &cfg.path)
}

fn optional_toml_string(
    table: &toml::Table,
    key: &str,
    path: &Path,
) -> Result<Option<String>, AppError> {
    match table.get(key) {
        None => Ok(None),
        Some(toml::Value::String(v)) => {
            let trimmed = v.trim();
            Ok((!trimmed.is_empty()).then(|| trimmed.to_string()))
        }
        Some(_) => Err(AppError::Config(format!(
            "Step Code config.toml '{key}' must be a string: {}",
            path.display()
        ))),
    }
}

/// Cross-process atomic directory lock (`<config_path>.lock`), aligned with Step Code's
/// `proper-lockfile` (`lockSync(path, { realpath: false })`) and `mcp/stepcode.rs`.
struct ConfigLock(PathBuf);

impl Drop for ConfigLock {
    fn drop(&mut self) {
        let _ = fs::remove_dir(&self.0);
    }
}

fn lock_path_for(path: &Path) -> PathBuf {
    let mut os = path.as_os_str().to_os_string();
    os.push(".lock");
    PathBuf::from(os)
}

fn acquire_config_lock(path: &Path) -> Result<ConfigLock, AppError> {
    let lock = lock_path_for(path);
    let (mut attempts, mut reclaimed) = (0usize, false);
    loop {
        match fs::create_dir(&lock) {
            Ok(()) => return Ok(ConfigLock(lock)),
            Err(e) if e.kind() == ErrorKind::AlreadyExists => {
                let stale = !reclaimed
                    && fs::metadata(&lock)
                        .and_then(|m| m.modified())
                        .ok()
                        .and_then(|t| t.elapsed().ok())
                        .is_some_and(|age| age > LOCK_STALE_AFTER);
                if stale {
                    reclaimed = true;
                    match fs::remove_dir(&lock) {
                        Ok(()) => {}
                        Err(e) if e.kind() == ErrorKind::NotFound => {}
                        Err(e) => return Err(AppError::io(&lock, e)),
                    }
                    continue;
                }
                attempts += 1;
                if attempts >= 3 {
                    let msg =
                        "Step Code configuration is busy; retry after Step Code finishes saving";
                    return Err(AppError::Conflict(msg.into()));
                }
                thread::sleep(Duration::from_millis(25));
            }
            Err(e) => return Err(AppError::io(&lock, e)),
        }
    }
}

fn remove_key_preserving_comments(doc: &mut toml_edit::DocumentMut, key: &str) {
    let Some((removed_key, _)) = doc.as_table_mut().remove_entry(key) else {
        return;
    };
    let Some(prefix) = removed_key
        .leaf_decor()
        .prefix()
        .and_then(|raw| raw.as_str())
    else {
        return;
    };
    if !prefix.contains('#') {
        return;
    }
    let existing = doc
        .as_table()
        .decor()
        .prefix()
        .and_then(|raw| raw.as_str())
        .unwrap_or_default()
        .to_string();
    doc.as_table_mut()
        .decor_mut()
        .set_prefix(format!("{existing}{prefix}"));
}

fn mutate_config_toml<T>(
    create_if_missing: bool,
    mutate: impl FnOnce(&mut toml_edit::DocumentMut) -> Result<(bool, T), AppError>,
) -> Result<T, AppError> {
    let _guard = crate::sync_utils::lock_file_operation(&CONFIG_LOCK);
    let path = get_stepcode_config_path()?;
    if !create_if_missing && !path.exists() {
        let mut empty = toml_edit::DocumentMut::new();
        let (_, result) = mutate(&mut empty)?;
        return Ok(result);
    }
    ensure_private_parent(&path)?;
    let _file_lock = acquire_config_lock(&path)?;
    let existing = match read_bytes(&path)? {
        Some(bytes) => Some(String::from_utf8(bytes).map_err(|_| {
            AppError::Config(format!(
                "Step Code config.toml must be UTF-8: {}",
                path.display()
            ))
        })?),
        None => None,
    };
    if !create_if_missing && existing.is_none() {
        let mut empty = toml_edit::DocumentMut::new();
        let (_, result) = mutate(&mut empty)?;
        return Ok(result);
    }
    let mut doc = match existing {
        Some(ref text) => text.parse::<toml_edit::DocumentMut>().map_err(|err| {
            AppError::Config(format!(
                "Step Code config.toml is not valid TOML ({}): {}",
                path.display(),
                sanitize_toml_error(err.message(), err.span(), text)
            ))
        })?,
        None => toml_edit::DocumentMut::new(),
    };
    let (changed, result) = mutate(&mut doc)?;
    if changed {
        let new_text = doc.to_string();
        if new_text.len() as u64 > MAX_FILE_BYTES {
            return Err(AppError::Config("stepcode.errors.fileTooLarge".into()));
        }
        atomic_write_private(&path, new_text.as_bytes())?;
    }
    Ok(result)
}

/// Update `defaultProvider` (and `defaultModel`, removing it when `None`) in `<configRoot>/config.toml`,
/// preserving comments, `[mcp_servers]`, and unrelated settings.
pub(crate) fn set_stepcode_default_model(
    provider_id: &str,
    model_id: Option<&str>,
) -> Result<(), AppError> {
    let provider_id = provider_id.trim();
    if provider_id.is_empty() || provider_id.chars().any(char::is_control) {
        return Err(AppError::InvalidInput(
            "Step Code default provider ID cannot be empty".into(),
        ));
    }
    let model_id = model_id.map(str::trim).filter(|m| !m.is_empty());
    if model_id.is_some_and(|m| m.chars().any(char::is_control)) {
        return Err(AppError::InvalidInput(
            "Step Code default model ID contains invalid characters".into(),
        ));
    }
    mutate_config_toml(true, |doc| {
        doc["defaultProvider"] = toml_edit::value(provider_id);
        match model_id {
            Some(model) => {
                doc["defaultModel"] = toml_edit::value(model);
            }
            None => remove_key_preserving_comments(doc, "defaultModel"),
        }
        Ok((true, ()))
    })
}

/// Clear `defaultProvider` and `defaultModel` from `config.toml` only when `defaultProvider`
/// matches `provider_id`. Never creates `config.toml` or touches unrelated defaults.
pub(crate) fn clear_stepcode_default_if_matches(provider_id: &str) -> Result<bool, AppError> {
    let target = provider_id.trim();
    if target.is_empty() {
        return Ok(false);
    }
    mutate_config_toml(false, |doc| {
        let matches = doc
            .get("defaultProvider")
            .and_then(|item| item.as_str())
            .map(str::trim)
            == Some(target);
        if !matches {
            return Ok((false, false));
        }
        remove_key_preserving_comments(doc, "defaultProvider");
        remove_key_preserving_comments(doc, "defaultModel");
        Ok((true, true))
    })
}

// --- Providers (models.json) ---

enum ParsedModelsDocument {
    New(Value),
    Existing(JsoncDocument),
}

fn invalid_json() -> AppError {
    AppError::Config("stepcode.errors.invalidJson".into())
}

fn invalid_provider() -> AppError {
    AppError::Config("stepcode.errors.invalidProvider".into())
}

fn decode_models_source(bytes: Option<&[u8]>) -> Result<Option<&str>, AppError> {
    let Some(bytes) = bytes else { return Ok(None) };
    let raw = std::str::from_utf8(bytes).map_err(|_| invalid_json())?;
    let source = raw.trim_start_matches('\u{feff}');
    Ok((!source.trim().is_empty()).then_some(source))
}

fn parse_models_document(bytes: Option<&[u8]>) -> Result<Value, AppError> {
    let Some(src) = decode_models_source(bytes)? else {
        return Ok(Value::Object(Map::new()));
    };
    let doc: Value = json5::from_str(src).map_err(|_| invalid_json())?;
    if doc.is_object() {
        Ok(doc)
    } else {
        Err(invalid_json())
    }
}

fn parse_models_for_edit(bytes: Option<&[u8]>) -> Result<ParsedModelsDocument, AppError> {
    let Some(src) = decode_models_source(bytes)? else {
        return Ok(ParsedModelsDocument::New(Value::Object(Map::new())));
    };
    Ok(ParsedModelsDocument::Existing(
        JsoncDocument::parse(src).map_err(|_| invalid_json())?,
    ))
}

fn providers(document: &Value) -> Result<&Map<String, Value>, AppError> {
    static EMPTY: LazyLock<Map<String, Value>> = LazyLock::new(Map::new);
    let root = document.as_object().ok_or_else(invalid_json)?;
    match root.get("providers") {
        None | Some(Value::Null) => Ok(&EMPTY),
        Some(Value::Object(map)) => Ok(map),
        Some(_) => Err(invalid_json()),
    }
}

fn providers_mut(document: &mut Value) -> Result<&mut Map<String, Value>, AppError> {
    let root = document.as_object_mut().ok_or_else(invalid_json)?;
    let entry = root
        .entry("providers".to_string())
        .or_insert_with(|| Value::Object(Map::new()));
    if entry.is_null() {
        *entry = Value::Object(Map::new());
    }
    entry.as_object_mut().ok_or_else(invalid_json)
}

pub(crate) fn get_providers() -> Result<IndexMap<String, Value>, AppError> {
    let _guard = crate::sync_utils::lock_file_operation(&MODELS_LOCK);
    let bytes = read_bytes(&get_stepcode_models_path()?)?;
    let doc = parse_models_document(bytes.as_deref())?;
    Ok(providers(&doc)?
        .iter()
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect())
}

pub(crate) fn provider_exists(id: &str) -> Result<bool, AppError> {
    Ok(get_providers()?.contains_key(id))
}

fn check_type(node: &Value, keys: &[&str], check: impl Fn(&Value) -> bool) -> Result<(), AppError> {
    for key in keys {
        if node.get(key).is_some_and(|v| !check(v)) {
            return Err(invalid_provider());
        }
    }
    Ok(())
}

fn is_valid_token(s: &str) -> bool {
    !s.is_empty() && !s.chars().any(|c| c.is_control() || c.is_whitespace())
}

fn is_nonempty_str(v: &Value) -> bool {
    v.as_str().is_some_and(|s| !s.is_empty())
}

fn string_map(v: &Value) -> bool {
    v.as_object()
        .is_some_and(|m| m.values().all(Value::is_string))
}

fn check_cost(cost: &Value, require_all: bool) -> Result<(), AppError> {
    let is_finite = |v: &Value| v.as_f64().is_some_and(f64::is_finite);
    if !cost.is_object() {
        return Err(invalid_provider());
    }
    for key in ["input", "output", "cacheRead", "cacheWrite"] {
        let ok = match cost.get(key) {
            Some(v) => is_finite(v),
            None => !require_all,
        };
        if !ok {
            return Err(invalid_provider());
        }
    }
    Ok(())
}

fn validate_model_fields(node: &Value, require_id: bool) -> Result<(), AppError> {
    if !node.is_object() {
        return Err(invalid_provider());
    }
    if require_id {
        if !node.get("id").is_some_and(is_nonempty_str) {
            return Err(invalid_provider());
        }
        check_type(node, &["baseUrl", "apiKey"], is_nonempty_str)?;
        check_type(node, &["api"], |v| v.as_str().is_some_and(is_valid_token))?;
    }
    check_type(node, &["name"], Value::is_string)?;
    check_type(node, &["reasoning"], Value::is_boolean)?;
    check_type(node, &["input"], |v| {
        v.as_array().is_some_and(|a| {
            a.iter()
                .all(|x| matches!(x.as_str(), Some("text" | "image")))
        })
    })?;
    check_type(node, &["contextWindow", "maxTokens"], |v| {
        v.as_u64().is_some_and(|n| n >= 1)
    })?;
    check_type(node, &["headers"], string_map)?;
    check_type(node, &["compat", "samplingParams"], Value::is_object)?;
    check_type(node, &["thinkingLevelMap"], |v| {
        v.as_object()
            .is_some_and(|m| m.values().all(|x| x.is_string() || x.is_null()))
    })?;
    if let Some(cost) = node.get("cost") {
        check_cost(cost, require_id)?;
    }
    Ok(())
}

/// Validate a Step Code `models.json` provider key and node.
/// Rejects reserved `"step"` (case-insensitive), which Step Code forces to the active profile.
pub(crate) fn validate_provider(id: &str, config: &Value) -> Result<(), AppError> {
    if !is_valid_token(id) {
        return Err(invalid_provider());
    }
    if id.eq_ignore_ascii_case("step") {
        return Err(AppError::InvalidInput(
            "stepcode.errors.reservedStepKey".into(),
        ));
    }
    if !config.is_object() {
        return Err(invalid_provider());
    }
    check_type(config, &["baseUrl", "apiKey"], is_nonempty_str)?;
    check_type(config, &["api"], |v| v.as_str().is_some_and(is_valid_token))?;
    check_type(config, &["headers"], string_map)?;
    check_type(config, &["name"], Value::is_string)?;
    check_type(config, &["authHeader"], Value::is_boolean)?;
    check_type(config, &["compat"], Value::is_object)?;

    if let Some(models) = config.get("models") {
        let has_base_url = config.get("baseUrl").is_some();
        for model in models.as_array().ok_or_else(invalid_provider)? {
            validate_model_fields(model, true)?;
            if !has_base_url && model.get("baseUrl").is_none() {
                return Err(invalid_provider());
            }
        }
    }
    if let Some(overrides) = config.get("modelOverrides") {
        for (model_id, node) in overrides.as_object().ok_or_else(invalid_provider)? {
            if model_id.trim().is_empty() {
                return Err(invalid_provider());
            }
            validate_model_fields(node, false)?;
        }
    }
    Ok(())
}

pub(crate) fn provider_base_url(config: &Value) -> Result<String, AppError> {
    fn nonempty(v: Option<&Value>) -> Option<&str> {
        v.and_then(Value::as_str).filter(|s| !s.is_empty())
    }
    let provider = config.as_object().ok_or_else(invalid_provider)?;
    nonempty(provider.get("baseUrl"))
        .or_else(|| {
            provider
                .get("models")
                .and_then(Value::as_array)
                .and_then(|ms| ms.iter().find_map(|m| nonempty(m.get("baseUrl"))))
        })
        .map(str::to_string)
        .ok_or_else(|| AppError::InvalidInput("Step Code provider has no request URL".to_string()))
}

#[derive(Clone, Copy)]
pub(crate) enum Change<'a> {
    Insert,
    /// Replace live entry only if present; when `Some(baseline)` is given, reject external drift.
    ReplaceIfPresent(Option<&'a Value>),
    Remove,
}

/// Apply one provider mutation to `models.json` and commit the DB in the same critical section,
/// rolling back the file if the commit fails or panics.
pub(crate) fn change_and_commit<T>(
    id: &str,
    config: Option<&Value>,
    change: Change<'_>,
    commit: impl FnOnce(Option<Value>) -> Result<T, AppError>,
) -> Result<T, AppError> {
    let _guard = crate::sync_utils::lock_file_operation(&MODELS_LOCK);
    let path = get_stepcode_models_path()?;
    let before = read_bytes(&path)?;
    let parsed = parse_models_for_edit(before.as_deref())?;
    let mut desired = match &parsed {
        ParsedModelsDocument::New(v) => v.clone(),
        ParsedModelsDocument::Existing(doc) => doc.value().clone(),
    };
    let old = providers(&desired)?.get(id).cloned();

    match change {
        Change::Insert if old.is_some() => {
            return Err(AppError::Config("stepcode.errors.duplicateProvider".into()));
        }
        Change::ReplaceIfPresent(_) | Change::Remove if old.is_none() => return commit(None),
        Change::ReplaceIfPresent(Some(expected))
            if old
                .as_ref()
                .is_some_and(|live| live != expected && config != Some(live)) =>
        {
            return Err(AppError::Conflict("stepcode.errors.externalChange".into()));
        }
        _ => {}
    }

    if let Some(value) = config {
        validate_provider(id, value)?;
        providers_mut(&mut desired)?.insert(id.to_string(), value.clone());
    } else {
        providers_mut(&mut desired)?.remove(id);
    }

    let after = match parsed {
        ParsedModelsDocument::New(_) => {
            let mut bytes = serde_json::to_vec_pretty(&desired)
                .map_err(|source| AppError::JsonSerialize { source })?;
            bytes.push(b'\n');
            bytes
        }
        ParsedModelsDocument::Existing(mut doc) => {
            doc.apply(&desired).map_err(|_| invalid_json())?;
            doc.validated_source()
                .map_err(|_| invalid_json())?
                .into_bytes()
        }
    };
    if after.len() as u64 > MAX_FILE_BYTES {
        return Err(AppError::Config("stepcode.errors.fileTooLarge".into()));
    }

    crate::mcode_config::write_and_commit(
        &path,
        || {
            if read_bytes(&path)? != before {
                return Err(AppError::Conflict("stepcode.errors.externalChange".into()));
            }
            if before.as_deref() == Some(after.as_slice()) {
                return Ok(());
            }
            ensure_private_parent(&path)?;
            atomic_write_private(&path, &after)
        },
        || commit(old),
    )
}

#[cfg(test)]
pub mod test_support {
    use std::path::{Path, PathBuf};

    pub struct TestAgentDir {
        _dir: Option<tempfile::TempDir>,
        previous: Option<PathBuf>,
    }

    impl Default for TestAgentDir {
        fn default() -> Self {
            Self::new()
        }
    }

    impl TestAgentDir {
        pub fn new() -> Self {
            let dir = tempfile::tempdir().expect("create Step Code test dir");
            let agent = dir.path().join("agent");
            std::fs::create_dir_all(&agent).expect("create Step Code agent dir");
            Self::set(agent, Some(dir))
        }

        pub fn at(agent_dir: &Path) -> Self {
            Self::set(agent_dir.to_path_buf(), None)
        }

        fn set(agent_dir: PathBuf, dir: Option<tempfile::TempDir>) -> Self {
            let prev = super::TEST_AGENT_DIR
                .lock()
                .expect("lock test dir")
                .replace(agent_dir);
            Self {
                _dir: dir,
                previous: prev,
            }
        }
    }

    impl Drop for TestAgentDir {
        fn drop(&mut self) {
            *super::TEST_AGENT_DIR.lock().expect("lock test dir") = self.previous.take();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use serial_test::serial;

    fn sample() -> Value {
        json!({
            "baseUrl": "https://api.example.com/v1", "apiKey": "sk-test",
            "api": "openai-completions", "models": [{"id": "model-a"}]
        })
    }

    fn commit(id: &str, cfg: Option<&Value>, ch: Change<'_>) -> Result<Option<Value>, AppError> {
        change_and_commit(id, cfg, ch, Ok)
    }

    fn fail_commit(id: &str, cfg: Option<&Value>, ch: Change<'_>) -> Result<(), AppError> {
        change_and_commit(id, cfg, ch, |_| Err(AppError::Database("fail".into())))
    }

    fn live() -> IndexMap<String, Value> {
        get_providers().unwrap()
    }

    #[test]
    fn path_resolution_handles_defaults_config_dir_and_agent_dir() {
        let (home, cwd) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let (h, c) = (home.path(), cwd.path());
        let custom_agent = h.join("override-root/my-agent");
        let check = |cfg, agent, root: PathBuf, ag: PathBuf| {
            let got = resolve_paths(h, cfg, agent, Some(c)).unwrap();
            assert_eq!((got.config_root, got.agent_dir), (root, ag));
        };
        check(None, None, h.join(".stepcode"), h.join(".stepcode/agent"));
        check(Some(".c"), None, h.join(".c"), h.join(".c/agent"));
        check(Some("/.s"), None, h.join(".s"), h.join(".s/agent"));
        check(
            Some(".x"),
            custom_agent.to_str(),
            h.join("override-root"),
            custom_agent.clone(),
        );
        check(None, Some("sub/../rel"), c.to_path_buf(), c.join("rel"));
        check(
            None,
            Some("~/alt/agent"),
            h.join("alt"),
            h.join("alt/agent"),
        );
        #[cfg(unix)]
        check(None, Some("/"), PathBuf::from("/"), PathBuf::from("/"));
    }

    #[test]
    fn validates_provider_and_rejects_reserved_step_key() {
        for reserved in ["step", "STEP", "Step", "sTeP"] {
            let err = validate_provider(reserved, &sample()).unwrap_err();
            assert!(
                matches!(err, AppError::InvalidInput(ref m) if m == "stepcode.errors.reservedStepKey")
            );
        }
        for key in ["", "   ", " pad", "has space", "line\nbreak"] {
            assert!(validate_provider(key, &sample()).is_err());
        }
        for api in [
            "openai-completions",
            "openai-responses",
            "anthropic-messages",
            "google-generative-ai",
            "bedrock-converse-stream",
        ] {
            let mut p = sample();
            p["api"] = json!(api);
            validate_provider("custom", &p).expect(api);
        }
        for bad in [json!(""), json!("   "), json!("has space"), json!(123)] {
            let (mut p, mut m) = (sample(), sample());
            p["api"] = bad.clone();
            m["models"][0]["api"] = bad;
            assert!(validate_provider("custom", &p).is_err());
            assert!(validate_provider("custom", &m).is_err());
        }
        for (k, v) in [
            ("id", json!("")),
            ("input", json!(["audio"])),
            ("contextWindow", json!(0)),
            ("contextWindow", json!(0.5)),
            ("maxTokens", json!(-1)),
            ("maxTokens", json!(12.5)),
            ("cost", json!({"input": 1})),
            ("headers", json!({"X": 1})),
            ("compat", json!("bad")),
            ("samplingParams", json!([])),
            ("thinkingLevelMap", json!({"high": 123})),
        ] {
            let mut p = sample();
            p["models"][0][k] = v;
            assert!(validate_provider("custom", &p).is_err(), "{k}");
        }
        let no_url = json!({"api": "openai-completions", "models": [{"id": "a"}]});
        let model_url = json!({"api": "openai-completions", "models": [{"id": "a", "baseUrl": "https://m.example/v1"}]});
        assert!(validate_provider("p", &no_url).is_err());
        validate_provider("p", &model_url).unwrap();

        for node in [
            json!({"baseUrl": "https://relay.example/v1", "futureField": {"keep": true}}),
            json!({"headers": {"X-Custom": "1"}}),
            json!({"modelOverrides": {"deepseek-chat": {
                "name": "DeepSeek", "reasoning": true, "input": ["text", "image"],
                "cost": {"input": 0.5}, "contextWindow": 128000, "maxTokens": 8192,
                "headers": {"X": "1"}, "compat": {"supportsStore": false},
                "samplingParams": {"temperature": 0.7},
                "thinkingLevelMap": {"high": "high", "low": null}, "future": true
            }}}),
        ] {
            validate_provider("deepseek", &node).unwrap();
        }
        for bad in [
            json!([]),
            json!("bad"),
            json!({"": {"contextWindow": 1024}}),
            json!({"m": "bad"}),
            json!({"m": {"contextWindow": 0.5}}),
            json!({"m": {"maxTokens": 0}}),
            json!({"m": {"input": ["audio"]}}),
            json!({"m": {"cost": {"input": "bad"}}}),
            json!({"m": {"headers": {"X": 1}}}),
            json!({"m": {"thinkingLevelMap": {"high": 1}}}),
        ] {
            let cfg = json!({"baseUrl": "https://r.example", "modelOverrides": bad});
            assert!(validate_provider("ds", &cfg).is_err());
        }
    }

    #[test]
    #[serial]
    fn reads_models_json_with_comments_and_trailing_commas() {
        let _agent = test_support::TestAgentDir::new();
        let raw = "{\n // comment\n \"providers\": {\"ds\": {\"baseUrl\": \"https://api.deepseek.com/v1\", \"apiKey\": \"sk-ds\", // inline\n \"api\": \"openai-completions\", \"models\": [{\"id\": \"ds-chat\",},],},},}";
        fs::write(get_stepcode_models_path().unwrap(), raw).unwrap();
        assert_eq!(
            live()["ds"]["baseUrl"],
            json!("https://api.deepseek.com/v1")
        );
    }

    #[test]
    #[serial]
    fn add_replace_remove_and_rollback_on_commit_failure() {
        let _agent = test_support::TestAgentDir::new();
        let path = get_stepcode_models_path().unwrap();
        let base = sample();

        assert!(commit("relay", Some(&base), Change::Insert)
            .unwrap()
            .is_none());
        assert!(provider_exists("relay").unwrap());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                fs::metadata(&path).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
        let dup = commit("relay", Some(&base), Change::Insert);
        assert!(
            matches!(dup, Err(AppError::Config(ref k)) if k == "stepcode.errors.duplicateProvider")
        );

        let mut updated = base.clone();
        updated["apiKey"] = json!("sk-updated");
        let old = commit(
            "relay",
            Some(&updated),
            Change::ReplaceIfPresent(Some(&base)),
        )
        .unwrap();
        assert_eq!(old.unwrap()["apiKey"], json!("sk-test"));
        assert_eq!(live()["relay"]["apiKey"], json!("sk-updated"));

        let mut stale = base.clone();
        stale["models"][0]["id"] = json!("model-stale");
        let conflict = commit("relay", Some(&stale), Change::ReplaceIfPresent(Some(&base)));
        assert!(
            matches!(conflict, Err(AppError::Conflict(ref k)) if k == "stepcode.errors.externalChange")
        );

        let snap = fs::read(&path).unwrap();
        assert!(fail_commit("relay", None, Change::Remove).is_err());
        assert_eq!(fs::read(&path).unwrap(), snap);

        let removed = commit("relay", None, Change::Remove).unwrap();
        assert_eq!(removed.unwrap()["apiKey"], json!("sk-updated"));
        assert!(!provider_exists("relay").unwrap());

        fs::remove_file(&path).unwrap();
        assert!(fail_commit("fresh", Some(&base), Change::Insert).is_err());
        assert!(!path.exists());
    }

    #[test]
    #[serial]
    fn preserves_comments_and_sibling_formatting_on_insert_replace_remove() {
        let _agent = test_support::TestAgentDir::new();
        let path = get_stepcode_models_path().unwrap();
        let sib = r#"    "sibling": { "baseUrl": "https://sibling.example/v1", "api": "openai-completions" }"#;
        let check = || {
            let t = fs::read_to_string(&path).unwrap();
            assert!(t.contains("// Top comment") && t.contains("// Sibling") && t.contains(sib));
        };
        let doc =
            format!("{{\n  // Top comment\n  \"providers\": {{\n    // Sibling\n{sib}\n  }}\n}}\n");
        fs::write(&path, doc).unwrap();

        let base = sample();
        commit("relay", Some(&base), Change::Insert).unwrap();
        check();
        assert!(live().contains_key("relay"));

        let mut upd = base.clone();
        upd["apiKey"] = json!("sk-replaced");
        commit("relay", Some(&upd), Change::ReplaceIfPresent(Some(&base))).unwrap();
        check();
        assert_eq!(live()["relay"]["apiKey"], json!("sk-replaced"));

        commit("relay", None, Change::Remove).unwrap();
        check();
        assert!(!live().contains_key("relay") && live().contains_key("sibling"));
    }

    #[test]
    #[serial]
    fn reads_config_toml_native_defaults() {
        let _agent = test_support::TestAgentDir::new();
        assert_eq!(
            read_stepcode_native_defaults().unwrap(),
            StepCodeNativeDefaults::default()
        );
        assert_eq!(read_stepcode_session_dir().unwrap(), None);

        let cfg = get_stepcode_config_path().unwrap();
        let good = "defaultProvider = \"ds\"\ndefaultModel = \"ds-r\"\nsessionDir = \"/tmp/s\"\n";
        fs::write(&cfg, good).unwrap();
        let d = read_stepcode_native_defaults().unwrap();
        assert_eq!(d.default_provider.as_deref(), Some("ds"));
        assert_eq!(d.default_model.as_deref(), Some("ds-r"));
        assert_eq!(d.session_dir.as_deref(), Some("/tmp/s"));
        assert_eq!(
            read_stepcode_session_dir().unwrap().as_deref(),
            Some("/tmp/s")
        );

        // Wrong-typed defaultProvider fails full defaults, but sessionDir stays isolated
        let bad_type = "defaultProvider = 123\ndefaultModel = false\nsessionDir = \"/tmp/s\"\n";
        fs::write(&cfg, bad_type).unwrap();
        assert!(read_stepcode_native_defaults().is_err());
        assert_eq!(
            read_stepcode_session_dir().unwrap().as_deref(),
            Some("/tmp/s")
        );

        // Malformed TOML must never leak secrets from offending source lines
        let secret = "sk-stepcode-super-secret-do-not-leak-987654";
        let broken = format!("defaultProvider = \"ok\"\napiKey = \"{secret}\" = broken\n");
        fs::write(&cfg, broken).unwrap();
        for err in [
            read_stepcode_native_defaults().unwrap_err().to_string(),
            read_stepcode_session_dir().unwrap_err().to_string(),
        ] {
            assert!(!err.contains(secret) && err.contains("line 2"));
        }
        assert_eq!(
            sanitize_toml_error("bad syntax", None, "ignored"),
            "bad syntax"
        );
    }

    #[test]
    #[serial]
    fn set_and_clear_default_model_preserves_comments_and_mcp_servers() {
        let _agent = test_support::TestAgentDir::new();
        let cfg = get_stepcode_config_path().unwrap();
        let initial = "#:schema https://stepcode.example/schema.json\n# Keep comment\nsessionDir = \"/tmp/s\"\n\n[mcp_servers.fs]\ncommand = \"npx\"\n";
        fs::write(&cfg, initial).unwrap();

        assert!(set_stepcode_default_model("   ", Some("m")).is_err());

        set_stepcode_default_model("deepseek", Some("deepseek-chat")).unwrap();
        let text = fs::read_to_string(&cfg).unwrap();
        assert!(text.contains("#:schema https://stepcode.example/schema.json"));
        assert!(text.contains("# Keep comment"));
        assert!(text.contains("sessionDir = \"/tmp/s\""));
        assert!(text.contains("[mcp_servers.fs]"));
        let d = read_stepcode_native_defaults().unwrap();
        assert_eq!(d.default_provider.as_deref(), Some("deepseek"));
        assert_eq!(d.default_model.as_deref(), Some("deepseek-chat"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                fs::metadata(&cfg).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }

        // Switching to built-in "step" with None removes stale custom defaultModel
        set_stepcode_default_model("step", None).unwrap();
        let text = fs::read_to_string(&cfg).unwrap();
        assert!(text.contains("#:schema https://stepcode.example/schema.json"));
        assert!(text.contains("[mcp_servers.fs]"));
        assert!(!text.contains("defaultModel"));
        let d = read_stepcode_native_defaults().unwrap();
        assert_eq!(d.default_provider.as_deref(), Some("step"));
        assert_eq!(d.default_model, None);

        // Clearing mismatched provider is a no-op; clearing matching provider removes both keys
        assert!(!clear_stepcode_default_if_matches("deepseek").unwrap());
        set_stepcode_default_model("deepseek", Some("deepseek-r1")).unwrap();
        assert!(clear_stepcode_default_if_matches("deepseek").unwrap());
        let after = fs::read_to_string(&cfg).unwrap();
        assert!(after.contains("#:schema https://stepcode.example/schema.json"));
        assert!(after.contains("[mcp_servers.fs]"));
        let d = read_stepcode_native_defaults().unwrap();
        assert_eq!(d.default_provider, None);
        assert_eq!(d.default_model, None);
    }

    #[test]
    #[serial]
    fn has_native_step_login_and_auth_paths_and_official_card_helpers() {
        let _clean = crate::test_support::EnvVars::new()
            .remove("STEPCODE_AUTH_PATH")
            .remove("STEPCODE_LOGIN_STATE_PATH");
        let _agent = test_support::TestAgentDir::new();
        let root = get_stepcode_config_root().unwrap();
        assert_eq!(get_stepcode_auth_path().unwrap(), root.join("auth.json"));
        assert_eq!(
            get_stepcode_login_state_path().unwrap(),
            root.join("step-login.json")
        );
        assert!(!has_native_step_login());

        let auth = get_stepcode_auth_path().unwrap();
        fs::write(&auth, "not json").unwrap();
        assert!(!has_native_step_login());
        fs::write(&auth, r#"{"step":{"access":"  ","key":""}}"#).unwrap();
        assert!(!has_native_step_login());
        fs::write(&auth, r#"{"step":{"type":"oauth","access":"tok-1"}}"#).unwrap();
        assert!(has_native_step_login());
        fs::write(&auth, r#"{"step":{"type":"api_key","key":"sk-1"}}"#).unwrap();
        assert!(has_native_step_login());

        // Env overrides for auth and login state paths
        let custom_dir = tempfile::tempdir().unwrap();
        let custom_auth = custom_dir.path().join("custom-auth.json");
        let custom_login = custom_dir.path().join("other/login.json");
        {
            let _env = crate::test_support::EnvVars::new().set("STEPCODE_AUTH_PATH", &custom_auth);
            assert_eq!(get_stepcode_auth_path().unwrap(), custom_auth);
            assert_eq!(
                get_stepcode_login_state_path().unwrap(),
                custom_dir.path().join("step-login.json")
            );
            let _login_env =
                crate::test_support::EnvVars::new().set("STEPCODE_LOGIN_STATE_PATH", &custom_login);
            assert_eq!(get_stepcode_login_state_path().unwrap(), custom_login);
        }

        // Official card helpers
        use crate::provider::Provider;
        let mut card = Provider::with_id("off-1".into(), "Step".into(), json!({}), None);
        assert!(!is_official_provider(&card));
        assert_eq!(official_account_id(&card), None);
        card.category = Some("official".into());
        assert!(is_official_provider(&card));
        card.category = Some("custom".into());
        card.meta = Some(
            serde_json::from_value(json!({"authBinding": {
                "source": "managed_account",
                "authProvider": "stepcode_oauth",
                "accountId": " acc-1 "
            }}))
            .unwrap(),
        );
        assert!(is_official_provider(&card));
        assert_eq!(official_account_id(&card).as_deref(), Some("acc-1"));
    }
}
