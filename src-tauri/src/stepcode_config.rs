//! Adapter for Step Code's native configuration files.
//!
//! Step Code owns its active profile, login, and defaults in `<configRoot>/config.toml`.
//! CC Switch only manages explicit custom provider entries in `<configRoot>/models.json`
//! (and reads `config.toml` for read-only default provider/model/session hints).

use crate::config::{atomic_write_private, get_home_dir};
use crate::error::AppError;
use crate::jsonc_document::JsoncDocument;
use indexmap::IndexMap;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::fs;
use std::io::Read;
use std::path::{Component, Path, PathBuf};
use std::sync::{LazyLock, Mutex};

pub(crate) const MAX_FILE_BYTES: u64 = 1024 * 1024;
static MODELS_LOCK: Mutex<()> = Mutex::new(());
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

// ============================================================================
// Path resolution
// ============================================================================

#[derive(Debug, Clone, PartialEq, Eq)]
struct StepCodePaths {
    config_root: PathBuf,
    agent_dir: PathBuf,
}

fn normalize_lexical(path: &Path) -> PathBuf {
    let mut normalized = PathBuf::new();
    for component in path.components() {
        match component {
            Component::Prefix(prefix) => normalized.push(prefix.as_os_str()),
            Component::RootDir => normalized.push(component.as_os_str()),
            Component::CurDir => {}
            Component::ParentDir => {
                if !normalized.pop() {
                    // Already at root or empty; ignore extra `..` at filesystem root.
                }
            }
            Component::Normal(part) => normalized.push(part),
        }
    }
    normalized
}

fn expand_tilde(home: &Path, raw: &str) -> PathBuf {
    if raw == "~" {
        return home.to_path_buf();
    }
    if let Some(rest) = raw.strip_prefix("~/").or_else(|| raw.strip_prefix("~\\")) {
        return rest
            .split(['/', '\\'])
            .filter(|segment| !segment.is_empty())
            .fold(home.to_path_buf(), |acc, segment| acc.join(segment));
    }
    PathBuf::from(raw)
}

fn resolve_paths(
    home: &Path,
    config_dir_env: Option<&str>,
    agent_dir_env: Option<&str>,
    cwd: Option<&Path>,
) -> Result<StepCodePaths, AppError> {
    if let Some(raw_agent) = agent_dir_env.map(str::trim).filter(|s| !s.is_empty()) {
        let expanded = expand_tilde(home, raw_agent);
        let absolute = if expanded.is_absolute() {
            expanded
        } else {
            let base = match cwd {
                Some(dir) => dir.to_path_buf(),
                None => std::env::current_dir().map_err(|error| {
                    AppError::Config(format!("Cannot resolve Step Code agent directory: {error}"))
                })?,
            };
            base.join(expanded)
        };
        let agent_dir = normalize_lexical(&absolute);
        let config_root = agent_dir
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| agent_dir.clone());
        return Ok(StepCodePaths {
            config_root,
            agent_dir,
        });
    }

    let config_dir_name = config_dir_env
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .unwrap_or(".stepcode");
    let config_root =
        normalize_lexical(&home.join(config_dir_name.trim_start_matches(['/', '\\'])));
    let agent_dir = config_root.join("agent");
    Ok(StepCodePaths {
        config_root,
        agent_dir,
    })
}

fn current_paths() -> Result<StepCodePaths, AppError> {
    #[cfg(test)]
    if let Some(agent_dir) = TEST_AGENT_DIR
        .lock()
        .expect("lock Step Code test directory")
        .clone()
    {
        let agent_dir = normalize_lexical(&agent_dir);
        let config_root = agent_dir
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| agent_dir.clone());
        return Ok(StepCodePaths {
            config_root,
            agent_dir,
        });
    }

    let config_dir = std::env::var("STEPCODE_CONFIG_DIR").ok();
    let agent_dir = std::env::var("STEP_CODING_AGENT_DIR").ok();
    resolve_paths(
        &get_home_dir(),
        config_dir.as_deref(),
        agent_dir.as_deref(),
        None,
    )
}

/// Step Code config root directory (`~/.stepcode` by default, or `dirname(STEP_CODING_AGENT_DIR)`).
pub fn get_stepcode_config_root() -> Result<PathBuf, AppError> {
    Ok(current_paths()?.config_root)
}

/// Step Code agent directory (`~/.stepcode/agent` by default, or `STEP_CODING_AGENT_DIR`).
pub fn get_stepcode_agent_dir() -> Result<PathBuf, AppError> {
    Ok(current_paths()?.agent_dir)
}

/// Step Code `models.json` path (`<configRoot>/models.json`).
pub fn get_stepcode_models_path() -> Result<PathBuf, AppError> {
    Ok(get_stepcode_config_root()?.join("models.json"))
}

/// Step Code `config.toml` path (`<configRoot>/config.toml`).
pub fn get_stepcode_config_path() -> Result<PathBuf, AppError> {
    Ok(get_stepcode_config_root()?.join("config.toml"))
}

/// Step Code skills directory (`<agentDir>/skills`).
pub fn get_stepcode_skills_dir() -> Result<PathBuf, AppError> {
    Ok(get_stepcode_agent_dir()?.join("skills"))
}

/// Step Code global prompt file (`<agentDir>/AGENTS.md`).
pub fn get_stepcode_prompts_file() -> Result<PathBuf, AppError> {
    Ok(get_stepcode_agent_dir()?.join("AGENTS.md"))
}

// ============================================================================
// Byte-level I/O
// ============================================================================

fn read_bytes(path: &Path) -> Result<Option<Vec<u8>>, AppError> {
    let file = match fs::File::open(path) {
        Ok(file) => file,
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
            "Step Code models path has no parent directory: {}",
            path.display()
        ))
    })?;
    let created = !parent.exists();
    fs::create_dir_all(parent).map_err(|source| AppError::io(parent, source))?;

    #[cfg(not(unix))]
    let _ = created;

    #[cfg(unix)]
    if created {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(parent, fs::Permissions::from_mode(0o700))
            .map_err(|source| AppError::io(parent, source))?;
    }

    Ok(())
}

// ============================================================================
// Native config.toml (read-only defaults)
// ============================================================================

fn byte_offset_to_line_column(text: &str, offset: usize) -> (usize, usize) {
    let mut boundary = offset.min(text.len());
    while boundary > 0 && !text.is_char_boundary(boundary) {
        boundary -= 1;
    }
    let prefix = &text[..boundary];
    let line = prefix.bytes().filter(|&b| b == b'\n').count() + 1;
    let column = prefix
        .rsplit_once('\n')
        .map_or(prefix, |(_, tail)| tail)
        .chars()
        .count()
        + 1;
    (line, column)
}

/// Format a TOML parse error without echoing any source lines from `config.toml`,
/// which could contain sensitive values or credentials.
fn format_sanitized_toml_error(path: &Path, text: &str, error: &toml::de::Error) -> AppError {
    let location = error.span().map(|span| {
        let (line, column) = byte_offset_to_line_column(text, span.start);
        format!(" at line {line}, column {column}")
    });
    AppError::Config(format!(
        "Step Code config.toml is not valid TOML ({}{}): {}",
        path.display(),
        location.as_deref().unwrap_or(""),
        error.message()
    ))
}

fn read_stepcode_config_table(
) -> Result<Option<(PathBuf, toml::map::Map<String, toml::Value>)>, AppError> {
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
    let parsed: toml::Value =
        toml::from_str(&text).map_err(|error| format_sanitized_toml_error(&path, &text, &error))?;
    match parsed {
        toml::Value::Table(table) => Ok(Some((path, table))),
        _ => Err(AppError::Config(format!(
            "Step Code config.toml root must be a table: {}",
            path.display()
        ))),
    }
}

/// Read read-only defaults (`defaultProvider`, `defaultModel`, `sessionDir`) from `config.toml`.
pub fn read_stepcode_native_defaults() -> Result<StepCodeNativeDefaults, AppError> {
    let Some((path, table)) = read_stepcode_config_table()? else {
        return Ok(StepCodeNativeDefaults::default());
    };

    Ok(StepCodeNativeDefaults {
        default_provider: optional_toml_string(&table, "defaultProvider", &path)?,
        default_model: optional_toml_string(&table, "defaultModel", &path)?,
        session_dir: optional_toml_string(&table, "sessionDir", &path)?,
    })
}

/// Read only `sessionDir` from `config.toml`, ignoring unrelated fields so a
/// wrong-typed `defaultProvider` or `defaultModel` never hides sessions or usage.
pub(crate) fn read_stepcode_session_dir() -> Result<Option<String>, AppError> {
    let Some((path, table)) = read_stepcode_config_table()? else {
        return Ok(None);
    };
    optional_toml_string(&table, "sessionDir", &path)
}

fn optional_toml_string(
    table: &toml::map::Map<String, toml::Value>,
    key: &str,
    path: &Path,
) -> Result<Option<String>, AppError> {
    match table.get(key) {
        None => Ok(None),
        Some(toml::Value::String(value)) => {
            let trimmed = value.trim();
            Ok((!trimmed.is_empty()).then(|| trimmed.to_string()))
        }
        Some(_) => Err(AppError::Config(format!(
            "Step Code config.toml '{key}' must be a string: {}",
            path.display()
        ))),
    }
}

// ============================================================================
// Providers (models.json)
// ============================================================================

enum ParsedModelsDocument {
    New(Value),
    Existing(JsoncDocument),
}

fn parse_models_document(bytes: Option<&[u8]>) -> Result<Value, AppError> {
    let Some(bytes) = bytes else {
        return Ok(Value::Object(Map::new()));
    };
    let raw = std::str::from_utf8(bytes)
        .map_err(|_| AppError::Config("stepcode.errors.invalidJson".into()))?;
    let source = raw.trim_start_matches('\u{feff}');
    if source.trim().is_empty() {
        return Ok(Value::Object(Map::new()));
    }
    let document: Value = json5::from_str(source)
        .map_err(|_| AppError::Config("stepcode.errors.invalidJson".into()))?;
    if !document.is_object() {
        return Err(AppError::Config("stepcode.errors.invalidJson".into()));
    }
    Ok(document)
}

fn parse_models_for_edit(bytes: Option<&[u8]>) -> Result<ParsedModelsDocument, AppError> {
    let Some(bytes) = bytes else {
        return Ok(ParsedModelsDocument::New(Value::Object(Map::new())));
    };
    let raw = std::str::from_utf8(bytes)
        .map_err(|_| AppError::Config("stepcode.errors.invalidJson".into()))?;
    let source = raw.trim_start_matches('\u{feff}');
    if source.trim().is_empty() {
        return Ok(ParsedModelsDocument::New(Value::Object(Map::new())));
    }
    let doc = JsoncDocument::parse(source)
        .map_err(|_| AppError::Config("stepcode.errors.invalidJson".into()))?;
    Ok(ParsedModelsDocument::Existing(doc))
}

fn providers(document: &Value) -> Result<&Map<String, Value>, AppError> {
    let root = document
        .as_object()
        .ok_or_else(|| AppError::Config("stepcode.errors.invalidJson".into()))?;
    match root.get("providers") {
        None | Some(Value::Null) => Ok(empty_json_object()),
        Some(Value::Object(map)) => Ok(map),
        Some(_) => Err(AppError::Config("stepcode.errors.invalidJson".into())),
    }
}

fn providers_mut(document: &mut Value) -> Result<&mut Map<String, Value>, AppError> {
    let root = document
        .as_object_mut()
        .ok_or_else(|| AppError::Config("stepcode.errors.invalidJson".into()))?;
    let entry = root
        .entry("providers".to_string())
        .or_insert_with(|| Value::Object(Map::new()));
    if entry.is_null() {
        *entry = Value::Object(Map::new());
    }
    entry
        .as_object_mut()
        .ok_or_else(|| AppError::Config("stepcode.errors.invalidJson".into()))
}

fn empty_json_object() -> &'static Map<String, Value> {
    static EMPTY: LazyLock<Map<String, Value>> = LazyLock::new(Map::new);
    &EMPTY
}

pub(crate) fn get_providers() -> Result<IndexMap<String, Value>, AppError> {
    let _guard = crate::sync_utils::lock_file_operation(&MODELS_LOCK);
    let path = get_stepcode_models_path()?;
    let bytes = read_bytes(&path)?;
    let document = parse_models_document(bytes.as_deref())?;
    let map = providers(&document)?;
    Ok(map.iter().map(|(k, v)| (k.clone(), v.clone())).collect())
}

pub(crate) fn provider_exists(id: &str) -> Result<bool, AppError> {
    Ok(get_providers()?.contains_key(id))
}

fn invalid_provider() -> AppError {
    AppError::Config("stepcode.errors.invalidProvider".into())
}

fn check_type(node: &Value, keys: &[&str], check: impl Fn(&Value) -> bool) -> Result<(), AppError> {
    for key in keys {
        if node.get(key).is_some_and(|v| !check(v)) {
            return Err(invalid_provider());
        }
    }
    Ok(())
}

fn string_map(v: &Value) -> bool {
    v.as_object()
        .is_some_and(|m| m.values().all(Value::is_string))
}

fn is_nonempty_trimmed_token(v: &Value) -> bool {
    v.as_str().is_some_and(|s| {
        !s.is_empty() && s.trim() == s && !s.chars().any(|c| c.is_control() || c.is_whitespace())
    })
}

fn is_positive_int(v: &Value) -> bool {
    v.as_u64().is_some_and(|n| n >= 1)
}

fn is_finite_number(v: &Value) -> bool {
    v.as_f64().is_some_and(f64::is_finite)
}

fn is_input_list(v: &Value) -> bool {
    v.as_array().is_some_and(|a| {
        a.iter()
            .all(|item| matches!(item.as_str(), Some("text" | "image")))
    })
}

fn is_thinking_level_map(v: &Value) -> bool {
    v.as_object()
        .is_some_and(|m| m.values().all(|val| val.is_string() || val.is_null()))
}

fn check_cost(cost: &Value, require_all: bool) -> Result<(), AppError> {
    if !cost.is_object() {
        return Err(invalid_provider());
    }
    for key in ["input", "output", "cacheRead", "cacheWrite"] {
        let valid = if require_all {
            cost.get(key).is_some_and(is_finite_number)
        } else {
            cost.get(key).is_none_or(is_finite_number)
        };
        if !valid {
            return Err(invalid_provider());
        }
    }
    Ok(())
}

fn check_common(node: &Value) -> Result<(), AppError> {
    if !node.is_object() {
        return Err(invalid_provider());
    }
    check_type(node, &["baseUrl", "apiKey"], |v| {
        v.as_str().is_some_and(|s| !s.is_empty())
    })?;
    check_type(node, &["api"], is_nonempty_trimmed_token)?;
    check_type(node, &["headers"], string_map)?;
    Ok(())
}

fn check_model_fields(node: &Value, require_full_cost: bool) -> Result<(), AppError> {
    check_type(node, &["name"], Value::is_string)?;
    check_type(node, &["reasoning"], Value::is_boolean)?;
    check_type(node, &["input"], is_input_list)?;
    check_type(node, &["contextWindow", "maxTokens"], is_positive_int)?;
    check_type(node, &["headers"], string_map)?;
    check_type(node, &["compat", "samplingParams"], Value::is_object)?;
    check_type(node, &["thinkingLevelMap"], is_thinking_level_map)?;
    if let Some(cost) = node.get("cost") {
        check_cost(cost, require_full_cost)?;
    }
    Ok(())
}

/// Validate a Step Code `models.json` provider key and configuration node.
///
/// Rejects the reserved `"step"` key (case-insensitive): Step Code's
/// `normalizeStepModel()` forces provider `"step"` to `openai-completions` and the
/// active Step profile URL, so custom providers cannot safely reuse it.
pub(crate) fn validate_provider(id: &str, config: &Value) -> Result<(), AppError> {
    if id.is_empty() || id.trim() != id || id.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err(invalid_provider());
    }
    if id.eq_ignore_ascii_case("step") {
        return Err(AppError::InvalidInput(
            "stepcode.errors.reservedStepKey".into(),
        ));
    }
    check_common(config)?;
    check_type(config, &["name"], Value::is_string)?;
    check_type(config, &["authHeader"], Value::is_boolean)?;
    check_type(config, &["compat"], Value::is_object)?;

    if let Some(models_val) = config.get("models") {
        let models = models_val.as_array().ok_or_else(invalid_provider)?;
        let provider_has_base_url = config.get("baseUrl").is_some();
        for model in models {
            check_common(model)?;
            if model
                .get("id")
                .and_then(Value::as_str)
                .is_none_or(|model_id| model_id.is_empty())
            {
                return Err(invalid_provider());
            }
            if !provider_has_base_url && model.get("baseUrl").is_none() {
                return Err(invalid_provider());
            }
            check_model_fields(model, true)?;
        }
    }

    if let Some(overrides_val) = config.get("modelOverrides") {
        let overrides = overrides_val.as_object().ok_or_else(invalid_provider)?;
        for (model_id, override_node) in overrides {
            if model_id.trim().is_empty() || !override_node.is_object() {
                return Err(invalid_provider());
            }
            check_model_fields(override_node, false)?;
        }
    }

    Ok(())
}

pub(crate) fn provider_base_url(config: &Value) -> Result<String, AppError> {
    fn nonempty(value: Option<&Value>) -> Option<&str> {
        value.and_then(Value::as_str).filter(|s| !s.is_empty())
    }
    let provider = config.as_object().ok_or_else(invalid_provider)?;
    nonempty(provider.get("baseUrl"))
        .or_else(|| {
            provider
                .get("models")
                .and_then(Value::as_array)
                .and_then(|models| {
                    models
                        .iter()
                        .find_map(|model| nonempty(model.get("baseUrl")))
                })
        })
        .map(str::to_string)
        .ok_or_else(|| AppError::InvalidInput("Step Code provider has no request URL".to_string()))
}

#[derive(Clone, Copy)]
pub(crate) enum Change<'a> {
    Insert,
    /// Replace an existing live entry only if present. When `Some(baseline)` is
    /// provided, refuse with `stepcode.errors.externalChange` if the live entry
    /// diverged from `baseline` outside CC Switch.
    ReplaceIfPresent(Option<&'a Value>),
    Remove,
}

/// Apply one provider mutation to `models.json` and commit the database in the same
/// critical section, rolling back the file if the commit fails or panics.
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
        ParsedModelsDocument::New(value) => value.clone(),
        ParsedModelsDocument::Existing(doc) => doc.value().clone(),
    };
    let old = providers(&desired)?.get(id).cloned();

    match change {
        Change::Insert if old.is_some() => {
            return Err(AppError::Config("stepcode.errors.duplicateProvider".into()));
        }
        Change::ReplaceIfPresent(_) | Change::Remove if old.is_none() => return commit(None),
        Change::ReplaceIfPresent(Some(expected)) => {
            if let Some(live) = old.as_ref() {
                if live != expected && config != Some(live) {
                    return Err(AppError::Conflict("stepcode.errors.externalChange".into()));
                }
            }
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
            doc.apply(&desired)
                .map_err(|_| AppError::Config("stepcode.errors.invalidJson".into()))?;
            doc.validated_source()
                .map_err(|_| AppError::Config("stepcode.errors.invalidJson".into()))?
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
            let dir = tempfile::tempdir().expect("create Step Code test directory");
            let agent_dir = dir.path().join("agent");
            std::fs::create_dir_all(&agent_dir).expect("create Step Code agent directory");
            Self::set(agent_dir, Some(dir))
        }

        pub fn at(agent_dir: &Path) -> Self {
            Self::set(agent_dir.to_path_buf(), None)
        }

        fn set(agent_dir: PathBuf, dir: Option<tempfile::TempDir>) -> Self {
            let previous = super::TEST_AGENT_DIR
                .lock()
                .expect("lock Step Code test directory")
                .replace(agent_dir);
            Self {
                _dir: dir,
                previous,
            }
        }
    }

    impl Drop for TestAgentDir {
        fn drop(&mut self) {
            *super::TEST_AGENT_DIR
                .lock()
                .expect("lock Step Code test directory") = self.previous.take();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use serial_test::serial;

    fn sample_provider() -> Value {
        json!({
            "baseUrl": "https://api.example.com/v1",
            "apiKey": "sk-test",
            "api": "openai-completions",
            "models": [{"id": "model-a"}]
        })
    }

    #[test]
    fn path_resolution_handles_defaults_config_dir_and_agent_dir() {
        let home = tempfile::tempdir().expect("home");
        let cwd = tempfile::tempdir().expect("cwd");

        // Default: <home>/.stepcode and <home>/.stepcode/agent
        let default_paths = resolve_paths(home.path(), None, None, Some(cwd.path())).unwrap();
        assert_eq!(default_paths.config_root, home.path().join(".stepcode"));
        assert_eq!(
            default_paths.agent_dir,
            home.path().join(".stepcode").join("agent")
        );

        // STEPCODE_CONFIG_DIR overrides directory name under $HOME
        let custom_dir =
            resolve_paths(home.path(), Some(".custom-step"), None, Some(cwd.path())).unwrap();
        assert_eq!(custom_dir.config_root, home.path().join(".custom-step"));
        assert_eq!(
            custom_dir.agent_dir,
            home.path().join(".custom-step").join("agent")
        );

        // Leading slash in STEPCODE_CONFIG_DIR still joins under $HOME
        let slash_dir =
            resolve_paths(home.path(), Some("/.slash-step"), None, Some(cwd.path())).unwrap();
        assert_eq!(slash_dir.config_root, home.path().join(".slash-step"));

        // STEP_CODING_AGENT_DIR overrides agentDir and derives configRoot via dirname(resolve(...))
        let explicit_agent = home.path().join("override-root").join("my-agent");
        let from_agent = resolve_paths(
            home.path(),
            Some(".ignored"),
            Some(explicit_agent.to_str().unwrap()),
            Some(cwd.path()),
        )
        .unwrap();
        assert_eq!(from_agent.agent_dir, explicit_agent);
        assert_eq!(from_agent.config_root, home.path().join("override-root"));

        // Relative STEP_CODING_AGENT_DIR resolves against cwd
        let relative = resolve_paths(
            home.path(),
            None,
            Some("sub/../rel-agent"),
            Some(cwd.path()),
        )
        .unwrap();
        assert_eq!(relative.agent_dir, cwd.path().join("rel-agent"));
        assert_eq!(relative.config_root, cwd.path().to_path_buf());

        // Tilde expansion in STEP_CODING_AGENT_DIR
        let tilde = resolve_paths(
            home.path(),
            None,
            Some("~/step-alt/agent"),
            Some(cwd.path()),
        )
        .unwrap();
        assert_eq!(tilde.agent_dir, home.path().join("step-alt").join("agent"));
        assert_eq!(tilde.config_root, home.path().join("step-alt"));

        // Filesystem root fallback: configRoot falls back to dir itself
        #[cfg(unix)]
        {
            let root = resolve_paths(home.path(), None, Some("/"), Some(cwd.path())).unwrap();
            assert_eq!(root.agent_dir, PathBuf::from("/"));
            assert_eq!(root.config_root, PathBuf::from("/"));
        }
    }

    #[test]
    fn validates_provider_and_rejects_reserved_step_key() {
        // Case-insensitive rejection of reserved "step" key
        for reserved in ["step", "STEP", "Step", "sTeP"] {
            let err = validate_provider(reserved, &sample_provider()).unwrap_err();
            assert!(
                matches!(err, AppError::InvalidInput(ref msg) if msg == "stepcode.errors.reservedStepKey"),
                "expected reservedStepKey for '{reserved}', got: {err:?}"
            );
        }

        // Invalid keys
        for bad_key in ["", "   ", " padded", "has space", "line\nbreak"] {
            assert!(
                validate_provider(bad_key, &sample_provider()).is_err(),
                "expected invalid key: {bad_key:?}"
            );
        }

        // Valid API values (including google-generative-ai and future upstream dialects)
        for api in [
            "openai-completions",
            "openai-responses",
            "anthropic-messages",
            "google-generative-ai",
            "bedrock-converse-stream",
        ] {
            let mut p = sample_provider();
            p["api"] = json!(api);
            validate_provider("custom-provider", &p).expect(api);
        }

        // Invalid API values (empty, whitespace, non-string) on provider or model
        for bad_api_val in [json!(""), json!("   "), json!("has space"), json!(123)] {
            let mut bad_api = sample_provider();
            bad_api["api"] = bad_api_val.clone();
            assert!(validate_provider("custom-provider", &bad_api).is_err());

            let mut bad_model_api = sample_provider();
            bad_model_api["models"][0]["api"] = bad_api_val;
            assert!(validate_provider("custom-provider", &bad_model_api).is_err());
        }

        // Empty model id, invalid cost, invalid input, non-positive/fractional limits
        for (key, value) in [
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
            let mut invalid = sample_provider();
            invalid["models"][0][key] = value;
            assert!(
                validate_provider("custom-provider", &invalid).is_err(),
                "{key}"
            );
        }

        // Non-empty models requires baseUrl on provider or on each model
        let no_base_url = json!({
            "api": "openai-completions",
            "models": [{"id": "model-a"}]
        });
        assert!(validate_provider("custom-provider", &no_base_url).is_err());

        let model_base_url = json!({
            "api": "openai-completions",
            "models": [{"id": "model-a", "baseUrl": "https://model.example.com/v1"}]
        });
        validate_provider("custom-provider", &model_base_url).expect("model-level baseUrl");

        // Override-only nodes without apiKey and unknown native fields remain valid
        for override_node in [
            json!({
                "baseUrl": "https://relay.example.com/v1",
                "futureField": {"keep": true}
            }),
            json!({
                "headers": {"X-Custom": "1"}
            }),
            json!({
                "modelOverrides": {
                    "deepseek-chat": {
                        "name": "DeepSeek Chat",
                        "reasoning": true,
                        "input": ["text", "image"],
                        "cost": {"input": 0.5},
                        "contextWindow": 128000,
                        "maxTokens": 8192,
                        "headers": {"X-Model": "1"},
                        "compat": {"supportsStore": false},
                        "samplingParams": {"temperature": 0.7},
                        "thinkingLevelMap": {"high": "high", "low": null},
                        "futureOverrideField": {"keep": true}
                    }
                }
            }),
        ] {
            validate_provider("deepseek", &override_node).expect("override node");
        }

        // Invalid modelOverrides shapes and field types
        for bad_overrides in [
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
            let mut invalid = json!({"baseUrl": "https://relay.example.com/v1"});
            invalid["modelOverrides"] = bad_overrides;
            assert!(validate_provider("deepseek", &invalid).is_err());
        }
    }

    #[test]
    #[serial]
    fn reads_models_json_with_comments_and_trailing_commas() {
        let _agent = test_support::TestAgentDir::new();
        let path = get_stepcode_models_path().unwrap();
        fs::write(
            &path,
            r#"{
                // Step Code custom providers
                "providers": {
                    "deepseek": {
                        "baseUrl": "https://api.deepseek.com/v1",
                        "apiKey": "sk-ds", // inline comment
                        "api": "openai-completions",
                        "models": [
                            { "id": "deepseek-chat", },
                        ],
                    },
                },
            }"#,
        )
        .unwrap();

        let providers = get_providers().expect("read JSONC models.json");
        assert_eq!(providers.len(), 1);
        assert_eq!(
            providers["deepseek"]["baseUrl"],
            json!("https://api.deepseek.com/v1")
        );
    }

    #[test]
    #[serial]
    fn add_replace_remove_and_rollback_on_commit_failure() {
        let _agent = test_support::TestAgentDir::new();
        let path = get_stepcode_models_path().unwrap();

        // Add
        change_and_commit("relay", Some(&sample_provider()), Change::Insert, |old| {
            assert!(old.is_none());
            Ok(())
        })
        .expect("insert provider");
        assert!(provider_exists("relay").unwrap());

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }

        // Duplicate insert fails
        let dup = change_and_commit(
            "relay",
            Some(&sample_provider()),
            Change::Insert,
            |_| Ok(()),
        );
        assert!(
            matches!(dup, Err(AppError::Config(ref k)) if k == "stepcode.errors.duplicateProvider")
        );

        // Replace
        let mut updated = sample_provider();
        updated["apiKey"] = json!("sk-updated");
        change_and_commit(
            "relay",
            Some(&updated),
            Change::ReplaceIfPresent(Some(&sample_provider())),
            |old| {
                assert_eq!(old.unwrap()["apiKey"], json!("sk-test"));
                Ok(())
            },
        )
        .expect("replace provider");
        assert_eq!(
            get_providers().unwrap()["relay"]["apiKey"],
            json!("sk-updated")
        );

        // Stale baseline rejects overwrite with externalChange
        let mut stale_attempt = sample_provider();
        stale_attempt["models"][0]["id"] = json!("model-stale");
        let conflict = change_and_commit(
            "relay",
            Some(&stale_attempt),
            Change::ReplaceIfPresent(Some(&sample_provider())),
            |_| Ok(()),
        );
        assert!(
            matches!(conflict, Err(AppError::Conflict(ref k)) if k == "stepcode.errors.externalChange")
        );
        assert_eq!(
            get_providers().unwrap()["relay"]["apiKey"],
            json!("sk-updated")
        );

        // Rollback on commit failure preserves previous bytes
        let before_failed_remove = fs::read(&path).unwrap();
        let err: Result<(), AppError> = change_and_commit("relay", None, Change::Remove, |_| {
            Err(AppError::Database("simulated db failure".into()))
        });
        assert!(err.is_err());
        assert_eq!(fs::read(&path).unwrap(), before_failed_remove);
        assert!(provider_exists("relay").unwrap());

        // Remove succeeds
        change_and_commit("relay", None, Change::Remove, |old| {
            assert_eq!(old.unwrap()["apiKey"], json!("sk-updated"));
            Ok(())
        })
        .expect("remove provider");
        assert!(!provider_exists("relay").unwrap());

        // Rollback on failed first insert removes newly created file
        fs::remove_file(&path).unwrap();
        let err: Result<(), AppError> =
            change_and_commit("fresh", Some(&sample_provider()), Change::Insert, |_| {
                Err(AppError::Database("db failed".into()))
            });
        assert!(err.is_err());
        assert!(!path.exists());
    }

    #[test]
    #[serial]
    fn preserves_comments_and_sibling_formatting_on_insert_replace_remove() {
        let _agent = test_support::TestAgentDir::new();
        let path = get_stepcode_models_path().unwrap();
        let sibling_line = r#"    "sibling": { "baseUrl": "https://sibling.example/v1", "api": "openai-completions" }"#;
        let original = format!(
            "{{\n  // Top-level Step Code models comment\n  \"providers\": {{\n    // Keep sibling formatting verbatim\n{sibling_line}\n  }}\n}}\n"
        );
        fs::write(&path, &original).unwrap();

        // Insert
        change_and_commit(
            "relay",
            Some(&sample_provider()),
            Change::Insert,
            |_| Ok(()),
        )
        .expect("insert relay");
        let after_insert = fs::read_to_string(&path).unwrap();
        assert!(after_insert.contains("// Top-level Step Code models comment"));
        assert!(after_insert.contains("// Keep sibling formatting verbatim"));
        assert!(after_insert.contains(sibling_line));
        assert!(get_providers().unwrap().contains_key("relay"));

        // Replace
        let mut updated = sample_provider();
        updated["apiKey"] = json!("sk-replaced");
        change_and_commit(
            "relay",
            Some(&updated),
            Change::ReplaceIfPresent(Some(&sample_provider())),
            |_| Ok(()),
        )
        .expect("replace relay");
        let after_replace = fs::read_to_string(&path).unwrap();
        assert!(after_replace.contains("// Top-level Step Code models comment"));
        assert!(after_replace.contains("// Keep sibling formatting verbatim"));
        assert!(after_replace.contains(sibling_line));
        assert_eq!(
            get_providers().unwrap()["relay"]["apiKey"],
            json!("sk-replaced")
        );

        // Remove
        change_and_commit("relay", None, Change::Remove, |_| Ok(())).expect("remove relay");
        let after_remove = fs::read_to_string(&path).unwrap();
        assert!(after_remove.contains("// Top-level Step Code models comment"));
        assert!(after_remove.contains("// Keep sibling formatting verbatim"));
        assert!(after_remove.contains(sibling_line));
        assert!(!get_providers().unwrap().contains_key("relay"));
        assert!(get_providers().unwrap().contains_key("sibling"));
    }

    #[test]
    #[serial]
    fn reads_config_toml_native_defaults() {
        let _agent = test_support::TestAgentDir::new();

        // Missing file returns empty defaults
        assert_eq!(
            read_stepcode_native_defaults().unwrap(),
            StepCodeNativeDefaults::default()
        );
        assert_eq!(read_stepcode_session_dir().unwrap(), None);

        let config_path = get_stepcode_config_path().unwrap();
        fs::write(
            &config_path,
            r#"
defaultProvider = "deepseek"
defaultModel = "deepseek-reasoner"
sessionDir = "/tmp/step-sessions"
"#,
        )
        .unwrap();

        let defaults = read_stepcode_native_defaults().unwrap();
        assert_eq!(defaults.default_provider.as_deref(), Some("deepseek"));
        assert_eq!(defaults.default_model.as_deref(), Some("deepseek-reasoner"));
        assert_eq!(defaults.session_dir.as_deref(), Some("/tmp/step-sessions"));
        assert_eq!(
            read_stepcode_session_dir().unwrap().as_deref(),
            Some("/tmp/step-sessions")
        );

        // Invalid type for defaultProvider returns error for full defaults,
        // but read_stepcode_session_dir stays isolated and still returns sessionDir.
        fs::write(
            &config_path,
            "defaultProvider = 123\ndefaultModel = false\nsessionDir = \"/tmp/step-sessions\"\n",
        )
        .unwrap();
        assert!(read_stepcode_native_defaults().is_err());
        assert_eq!(
            read_stepcode_session_dir().unwrap().as_deref(),
            Some("/tmp/step-sessions")
        );

        // Malformed TOML must never leak secrets from offending source lines in errors
        let secret = "sk-stepcode-super-secret-do-not-leak-987654";
        fs::write(
            &config_path,
            format!("defaultProvider = \"ok\"\napiKey = \"{secret}\" = broken\n"),
        )
        .unwrap();
        let defaults_err = read_stepcode_native_defaults().unwrap_err().to_string();
        assert!(!defaults_err.contains(secret));
        assert!(defaults_err.contains("line 2"));
        let session_err = read_stepcode_session_dir().unwrap_err().to_string();
        assert!(!session_err.contains(secret));
        assert!(session_err.contains("line 2"));
    }
}
