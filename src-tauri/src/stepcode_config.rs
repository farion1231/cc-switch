//! Adapter for Step Code's native configuration files (`models.json` and `config.toml`).
//!
//! CC Switch manages custom providers in `<configRoot>/models.json`, reads defaults/session hints
//! from `config.toml`, and updates `defaultProvider`/`defaultModel` under `<config_path>.lock`.

use crate::{
    config::{atomic_write_private, get_home_dir},
    error::AppError,
    jsonc_document::JsoncDocument,
};
use indexmap::IndexMap;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::{
    fs,
    io::{ErrorKind, Read},
    ops::Range,
    path::{Component, Path, PathBuf},
    sync::{LazyLock, Mutex},
    thread,
    time::Duration,
};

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

fn cfg_err(m: impl Into<String>) -> AppError {
    AppError::Config(m.into())
}
fn invalid_input(m: impl Into<String>) -> AppError {
    AppError::InvalidInput(m.into())
}

// --- Path resolution ---

fn paths_from_agent_dir(path: &Path) -> (PathBuf, PathBuf) {
    let a = normalize_lexical(path);
    (a.parent().map_or_else(|| a.clone(), Path::to_path_buf), a)
}

fn normalize_lexical(path: &Path) -> PathBuf {
    path.components().fold(PathBuf::new(), |mut out, part| {
        match part {
            Component::Prefix(p) => out.push(p.as_os_str()),
            Component::RootDir | Component::Normal(_) => out.push(part.as_os_str()),
            Component::ParentDir => _ = out.pop(),
            Component::CurDir => {}
        }
        out
    })
}

fn resolve_override_path(raw: &str, home: &Path, cwd: Option<&Path>) -> Result<PathBuf, AppError> {
    let exp = if raw == "~" {
        home.to_path_buf()
    } else if let Some(r) = raw.strip_prefix("~/").or_else(|| raw.strip_prefix("~\\")) {
        let mut p = home.to_path_buf();
        r.split(['/', '\\'])
            .filter(|s| !s.is_empty())
            .for_each(|s| p.push(s));
        p
    } else {
        PathBuf::from(raw)
    };
    let abs = if exp.is_absolute() {
        exp
    } else if let Some(d) = cwd {
        d.join(exp)
    } else {
        std::env::current_dir()
            .map_err(|e| cfg_err(format!("Cannot resolve Step Code path: {e}")))?
            .join(exp)
    };
    Ok(normalize_lexical(&abs))
}

fn env_override_path(var: &str) -> Result<Option<PathBuf>, AppError> {
    match std::env::var(var).ok().as_deref().map(str::trim) {
        Some(s) if !s.is_empty() => resolve_override_path(s, &get_home_dir(), None).map(Some),
        _ => Ok(None),
    }
}

fn resolve_paths(
    home: &Path,
    cfg: Option<&str>,
    agent: Option<&str>,
    cwd: Option<&Path>,
) -> Result<(PathBuf, PathBuf), AppError> {
    if let Some(raw) = agent.map(str::trim).filter(|s| !s.is_empty()) {
        return Ok(paths_from_agent_dir(&resolve_override_path(
            raw, home, cwd,
        )?));
    }
    let dir = cfg
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(".stepcode");
    let root = normalize_lexical(&home.join(dir.trim_start_matches(['/', '\\'])));
    Ok((root.clone(), root.join("agent")))
}

fn current_paths() -> Result<(PathBuf, PathBuf), AppError> {
    #[cfg(test)]
    if let Some(dir) = TEST_AGENT_DIR.lock().expect("lock test dir").clone() {
        return Ok(paths_from_agent_dir(&dir));
    }
    if let Some(root) = crate::settings::get_override_dir(&crate::app_config::AppType::StepCode) {
        let agent = root.join("agent");
        return Ok((root, agent));
    }
    let cfg = std::env::var("STEPCODE_CONFIG_DIR").ok();
    let agent = std::env::var("STEP_CODING_AGENT_DIR").ok();
    resolve_paths(&get_home_dir(), cfg.as_deref(), agent.as_deref(), None)
}

pub fn get_stepcode_config_root() -> Result<PathBuf, AppError> {
    Ok(current_paths()?.0)
}
pub fn get_stepcode_agent_dir() -> Result<PathBuf, AppError> {
    Ok(current_paths()?.1)
}
pub fn get_stepcode_models_path() -> Result<PathBuf, AppError> {
    Ok(get_stepcode_config_root()?.join("models.json"))
}
pub fn get_stepcode_config_path() -> Result<PathBuf, AppError> {
    Ok(get_stepcode_config_root()?.join("config.toml"))
}
pub fn get_stepcode_skills_dir() -> Result<PathBuf, AppError> {
    Ok(get_stepcode_agent_dir()?.join("skills"))
}
pub fn get_stepcode_prompts_file() -> Result<PathBuf, AppError> {
    Ok(get_stepcode_agent_dir()?.join("AGENTS.md"))
}
pub(crate) fn get_stepcode_auth_path() -> Result<PathBuf, AppError> {
    match env_override_path("STEPCODE_AUTH_PATH")? {
        Some(p) => Ok(p),
        None => Ok(get_stepcode_config_root()?.join("auth.json")),
    }
}
pub(crate) fn get_stepcode_login_state_path() -> Result<PathBuf, AppError> {
    if let Some(p) = env_override_path("STEPCODE_LOGIN_STATE_PATH")? {
        return Ok(p);
    }
    let auth_dir = env_override_path("STEPCODE_AUTH_PATH")?;
    let dir = match auth_dir.as_deref().and_then(Path::parent) {
        Some(parent) => parent.to_path_buf(),
        None => get_stepcode_config_root()?,
    };
    Ok(dir.join("step-login.json"))
}

fn native_auth() -> Option<Value> {
    let bytes = get_stepcode_auth_path()
        .ok()
        .and_then(|p| read_bytes(&p).ok().flatten());
    let raw = bytes.as_deref().and_then(|b| std::str::from_utf8(b).ok());
    serde_json::from_str(raw?.trim_start_matches('\u{feff}')).ok()
}

fn has_credential(entry: &Value, key: &str) -> bool {
    entry
        .get(key)
        .and_then(Value::as_str)
        .is_some_and(|s| !s.trim().is_empty())
}

pub(crate) fn has_native_step_login() -> bool {
    native_auth()
        .and_then(|doc| {
            let step = doc.get("step")?;
            Some(has_credential(step, "access") || has_credential(step, "key"))
        })
        .unwrap_or(false)
}

/// Only provider IDs leave this module. Credentials stay in auth.json, including
/// when a provider has temporarily been removed from models.json.
pub(crate) fn native_auth_provider_ids() -> Vec<String> {
    let Some(Value::Object(entries)) = native_auth() else {
        return Vec::new();
    };
    entries
        .into_iter()
        .filter_map(|(id, entry)| {
            if id.eq_ignore_ascii_case("step") || !is_token(&id) {
                return None;
            }
            let field = match entry.get("type")?.as_str()? {
                "api_key" => "key",
                "oauth" => "access",
                _ => return None,
            };
            has_credential(&entry, field).then_some(id)
        })
        .collect()
}

/// Official sign-in cards bind a managed `stepcode_oauth` account and never live in `models.json`.
pub(crate) fn is_official_provider(provider: &crate::provider::Provider) -> bool {
    let bound = provider.meta.as_ref().and_then(|m| m.auth_binding.as_ref());
    provider.category.as_deref() == Some("official")
        || bound.is_some_and(|b| b.auth_provider.as_deref() == Some(OFFICIAL_AUTH_PROVIDER))
}

/// Managed account ID bound to an official Step Code card, if any.
pub(crate) fn official_account_id(provider: &crate::provider::Provider) -> Option<String> {
    let raw = provider
        .meta
        .as_ref()?
        .managed_account_id_for(OFFICIAL_AUTH_PROVIDER)?;
    let id = raw.trim();
    (!id.is_empty()).then(|| id.to_string())
}

// --- Byte-level I/O ---

fn read_bytes(path: &Path) -> Result<Option<Vec<u8>>, AppError> {
    let file = match fs::File::open(path) {
        Ok(f) => f,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(AppError::io(path, e)),
    };
    let mut buf = Vec::new();
    file.take(MAX_FILE_BYTES + 1)
        .read_to_end(&mut buf)
        .map_err(|e| AppError::io(path, e))?;
    if buf.len() as u64 > MAX_FILE_BYTES {
        return Err(cfg_err("stepcode.errors.fileTooLarge"));
    }
    Ok(Some(buf))
}

pub(crate) fn ensure_private_parent(path: &Path) -> Result<(), AppError> {
    let parent = path.parent().ok_or_else(|| {
        let p = path.display();
        cfg_err(format!("Step Code configuration path has no parent: {p}"))
    })?;
    let created = !parent.exists();
    fs::create_dir_all(parent).map_err(|e| AppError::io(parent, e))?;
    #[cfg(not(unix))]
    let _ = created;
    #[cfg(unix)]
    if created {
        use std::os::unix::fs::PermissionsExt;
        let perms = fs::Permissions::from_mode(0o700);
        fs::set_permissions(parent, perms).map_err(|e| AppError::io(parent, e))?;
    }
    Ok(())
}

// --- Native config.toml ---

/// Format a TOML parse error with line/column only — never echo raw source lines
/// that could contain credentials or secrets.
pub(crate) fn sanitize_toml_error(msg: &str, span: Option<Range<usize>>, src: &str) -> String {
    let Some(r) = span else { return msg.into() };
    let mut i = r.start.min(src.len());
    while i > 0 && !src.is_char_boundary(i) {
        i -= 1;
    }
    let pre = &src[..i];
    let line = pre.bytes().filter(|&b| b == b'\n').count() + 1;
    let col = pre
        .rsplit_once('\n')
        .map_or(pre, |(_, t)| t)
        .chars()
        .count()
        + 1;
    format!("line {line}, column {col}: {msg}")
}

fn read_config_doc(path: &Path) -> Result<Option<toml_edit::DocumentMut>, AppError> {
    let Some(bytes) = read_bytes(path)? else {
        return Ok(None);
    };
    let p = path.display();
    let text = String::from_utf8(bytes)
        .map_err(|_| cfg_err(format!("Step Code config.toml must be UTF-8: {p}")))?;
    text.parse::<toml_edit::DocumentMut>()
        .map(Some)
        .map_err(|e| {
            let msg = sanitize_toml_error(e.message(), e.span(), &text);
            cfg_err(format!(
                "Step Code config.toml is not valid TOML ({p}): {msg}"
            ))
        })
}

fn toml_str(
    doc: &toml_edit::DocumentMut,
    key: &str,
    path: &Path,
) -> Result<Option<String>, AppError> {
    let Some(item) = doc.get(key) else {
        return Ok(None);
    };
    let p = path.display();
    let v = item.as_str().ok_or_else(|| {
        cfg_err(format!(
            "Step Code config.toml '{key}' must be a string: {p}"
        ))
    })?;
    Ok((!v.trim().is_empty()).then(|| v.trim().to_string()))
}

pub fn read_stepcode_native_defaults() -> Result<StepCodeNativeDefaults, AppError> {
    let path = get_stepcode_config_path()?;
    match read_config_doc(&path)? {
        None => Ok(StepCodeNativeDefaults::default()),
        Some(doc) => Ok(StepCodeNativeDefaults {
            default_provider: toml_str(&doc, "defaultProvider", &path)?,
            default_model: toml_str(&doc, "defaultModel", &path)?,
            session_dir: toml_str(&doc, "sessionDir", &path)?,
        }),
    }
}

/// Read only `sessionDir` so a wrong-typed `defaultProvider`/`defaultModel` never hides sessions.
pub(crate) fn read_stepcode_session_dir() -> Result<Option<String>, AppError> {
    let path = get_stepcode_config_path()?;
    match read_config_doc(&path)? {
        None => Ok(None),
        Some(doc) => toml_str(&doc, "sessionDir", &path),
    }
}

/// Cross-process atomic directory lock (`<config_path>.lock`), aligned with Step Code's
/// `proper-lockfile` (`lockSync(path, { realpath: false })`) and `mcp/stepcode.rs`.
pub(crate) struct ConfigLock(PathBuf);
impl Drop for ConfigLock {
    fn drop(&mut self) {
        let _ = fs::remove_dir(&self.0);
    }
}

pub(crate) fn acquire_config_lock(path: &Path) -> Result<ConfigLock, AppError> {
    let mut os = path.as_os_str().to_os_string();
    os.push(".lock");
    let lock = PathBuf::from(os);
    let (mut tries, mut reclaimed) = (0usize, false);
    loop {
        match fs::create_dir(&lock) {
            Ok(()) => return Ok(ConfigLock(lock)),
            Err(e) if e.kind() == ErrorKind::AlreadyExists => {
                let m = fs::metadata(&lock).and_then(|m| m.modified()).ok();
                let stale = !reclaimed && m.and_then(|t| t.elapsed().ok()) > Some(LOCK_STALE_AFTER);
                if stale {
                    reclaimed = true;
                    match fs::remove_dir(&lock) {
                        Err(e) if e.kind() != ErrorKind::NotFound => {
                            return Err(AppError::io(&lock, e))
                        }
                        _ => continue,
                    }
                }
                tries += 1;
                if tries >= 3 {
                    let m =
                        "Step Code configuration is busy; retry after Step Code finishes saving";
                    return Err(AppError::Conflict(m.into()));
                }
                thread::sleep(Duration::from_millis(25));
            }
            Err(e) => return Err(AppError::io(&lock, e)),
        }
    }
}

fn remove_key_preserving_comments(doc: &mut toml_edit::DocumentMut, key: &str) {
    if let Some((k, _)) = doc.as_table_mut().remove_entry(key) {
        let p = k.leaf_decor().prefix().and_then(|r| r.as_str());
        if let Some(prefix) = p.filter(|s| s.contains('#')) {
            let cur = doc.as_table().decor().prefix().and_then(|r| r.as_str());
            let merged = format!("{}{prefix}", cur.unwrap_or_default());
            doc.as_table_mut().decor_mut().set_prefix(merged);
        }
    }
}

fn edit_config_toml<T>(
    create: bool,
    edit: impl FnOnce(&mut toml_edit::DocumentMut) -> bool,
    commit: impl FnOnce() -> Result<T, AppError>,
) -> Result<T, AppError> {
    let _guard = crate::sync_utils::lock_file_operation(&CONFIG_LOCK);
    let path = get_stepcode_config_path()?;
    if !create && !path.try_exists().map_err(|e| AppError::io(&path, e))? {
        return commit();
    }
    ensure_private_parent(&path)?;
    let _file_lock = acquire_config_lock(&path)?;
    let mut doc = match read_config_doc(&path)? {
        Some(doc) => doc,
        None if !create => return commit(),
        None => toml_edit::DocumentMut::new(),
    };
    if !edit(&mut doc) {
        return commit();
    }
    let text = doc.to_string();
    if text.len() as u64 > MAX_FILE_BYTES {
        return Err(cfg_err("stepcode.errors.fileTooLarge"));
    }
    crate::mcode_config::write_and_commit(
        &path,
        || atomic_write_private(&path, text.as_bytes()),
        commit,
    )
}

/// Used when the account's model list is unavailable; every official plan offers this model.
const OFFICIAL_FALLBACK_MODEL: &str = "step-3.7-flash";

/// Highest `step-<major>[.<minor>]` model, preferring the plain ID over variants such as
/// `-preview` or `-flash`. Audio and third-party models have no version there and never match.
fn newest_official_model(ids: &[String]) -> Option<&str> {
    let version = |id: &str| -> Option<(u32, u32)> {
        let number = id.strip_prefix("step-")?.split('-').next()?;
        let (major, minor) = number.split_once('.').unwrap_or((number, "0"));
        Some((major.parse().ok()?, minor.parse().ok()?))
    };
    ids.iter()
        .filter_map(|id| Some((version(id)?, std::cmp::Reverse(id.len()), id.as_str())))
        .max()
        .map(|(_, _, id)| id)
}

/// Make the official account the default. `available` lists the account's models, empty if
/// unknown. Step Code needs `defaultProvider` and `defaultModel` together: when the model is
/// missing or not offered to the account, it silently uses the first model it can find, which
/// may belong to a custom provider. So always write a model, keeping a usable current choice.
pub(crate) fn set_stepcode_official_default(available: &[String]) -> Result<(), AppError> {
    edit_config_toml(
        true,
        |doc| {
            let current = |key: &str| doc.get(key).and_then(|i| i.as_str()).map(str::trim);
            let keep = current("defaultModel").is_some_and(|model| {
                let base = model.split(':').next().unwrap_or(model);
                let official =
                    current("defaultProvider") == Some("step") || is_builtin_model(model);
                !base.is_empty()
                    && official
                    && (available.is_empty() || available.iter().any(|id| id == base))
            });
            doc["defaultProvider"] = toml_edit::value("step");
            if !keep {
                let model = newest_official_model(available).unwrap_or(OFFICIAL_FALLBACK_MODEL);
                doc["defaultModel"] = toml_edit::value(model);
            }
            true
        },
        || Ok(()),
    )
}

/// Update `defaultProvider` (and `defaultModel`, removing it when `None`) in `<configRoot>/config.toml`,
/// preserving comments, `[mcp_servers]`, and unrelated settings.
pub(crate) fn set_stepcode_default_model(
    provider_id: &str,
    model_id: Option<&str>,
) -> Result<(), AppError> {
    let pid = provider_id.trim();
    if pid.is_empty() || pid.chars().any(char::is_control) {
        return Err(invalid_input(
            "Step Code default provider ID cannot be empty",
        ));
    }
    let mid = model_id.map(str::trim).filter(|m| !m.is_empty());
    if mid.is_some_and(|m| m.chars().any(char::is_control)) {
        return Err(invalid_input(
            "Step Code default model ID contains invalid characters",
        ));
    }
    edit_config_toml(
        true,
        |doc| {
            doc["defaultProvider"] = toml_edit::value(pid);
            match mid {
                Some(m) => doc["defaultModel"] = toml_edit::value(m),
                None => remove_key_preserving_comments(doc, "defaultModel"),
            }
            true
        },
        || Ok(()),
    )
}

/// Hold the TOML lock across the models.json write and DB commit. An edit can
/// only invalidate a model that was actually present in the previous live entry.
fn reconcile_default_and_commit<T>(
    id: &str,
    old: Option<&Value>,
    new: Option<&Value>,
    commit: impl FnOnce() -> Result<T, AppError>,
) -> Result<T, AppError> {
    if let Some(next) = new {
        if old.is_none_or(|prev| prev.get("models") == next.get("models")) {
            return commit();
        }
    }
    edit_config_toml(
        false,
        |doc| {
            let current = |key: &str| doc.get(key).and_then(|i| i.as_str()).map(str::trim);
            if current("defaultProvider") != Some(id) {
                return false;
            }
            if let (Some(prev), Some(next)) = (old, new) {
                let Some(model) = current("defaultModel") else {
                    return false;
                };
                if !model_ids(prev).any(|m| m == model) || model_ids(next).any(|m| m == model) {
                    return false;
                }
                if let Some(replacement) = first_custom_model_id(next) {
                    doc["defaultModel"] = toml_edit::value(replacement);
                    return true;
                }
            }
            remove_key_preserving_comments(doc, "defaultProvider");
            remove_key_preserving_comments(doc, "defaultModel");
            true
        },
        commit,
    )
}

// --- Providers (models.json) ---

/// Step-Code's withStepDefaults (packages/coding-agent/src/step/defaults.ts)
/// routes these bare IDs to the built-in account even with a custom defaultProvider.
pub(crate) fn is_builtin_model(id: &str) -> bool {
    let id = id.trim().to_ascii_lowercase();
    let base = match id.rsplit_once(':') {
        Some((base, "off" | "minimal" | "low" | "medium" | "high" | "xhigh" | "max")) => base,
        _ => id.as_str(),
    };
    matches!(
        base,
        "step-5-preview"
            | "step-3.7-flash"
            | "step-3.5-flash-2603"
            | "step-3.5-flash"
            | "step-router-v1"
    )
}

pub(crate) fn model_ids(config: &Value) -> impl Iterator<Item = &str> {
    config["models"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|model| model["id"].as_str())
        .map(str::trim)
        .filter(|id| !id.is_empty())
}

pub(crate) fn first_custom_model_id(config: &Value) -> Option<&str> {
    model_ids(config).find(|id| !is_builtin_model(id))
}

fn bad_json() -> AppError {
    cfg_err("stepcode.errors.invalidJson")
}
fn bad_provider() -> AppError {
    cfg_err("stepcode.errors.invalidProvider")
}
fn ensure(cond: bool) -> Result<(), AppError> {
    cond.then_some(()).ok_or_else(bad_provider)
}

fn decode_models_source(bytes: Option<&[u8]>) -> Result<Option<&str>, AppError> {
    let Some(bytes) = bytes else { return Ok(None) };
    let src = std::str::from_utf8(bytes)
        .map_err(|_| bad_json())?
        .trim_start_matches('\u{feff}');
    Ok((!src.trim().is_empty()).then_some(src))
}

fn providers(doc: &Value) -> Result<&Map<String, Value>, AppError> {
    static EMPTY: LazyLock<Map<String, Value>> = LazyLock::new(Map::new);
    match doc.as_object().ok_or_else(bad_json)?.get("providers") {
        None | Some(Value::Null) => Ok(&EMPTY),
        Some(Value::Object(map)) => Ok(map),
        Some(_) => Err(bad_json()),
    }
}

fn providers_mut(doc: &mut Value) -> Result<&mut Map<String, Value>, AppError> {
    let root = doc.as_object_mut().ok_or_else(bad_json)?;
    let entry = root
        .entry("providers".to_string())
        .or_insert_with(|| Value::Object(Map::new()));
    if entry.is_null() {
        *entry = Value::Object(Map::new());
    }
    entry.as_object_mut().ok_or_else(bad_json)
}

pub(crate) fn get_providers() -> Result<IndexMap<String, Value>, AppError> {
    let _guard = crate::sync_utils::lock_file_operation(&MODELS_LOCK);
    let bytes = read_bytes(&get_stepcode_models_path()?)?;
    let doc = match decode_models_source(bytes.as_deref())? {
        None => Value::Object(Map::new()),
        Some(src) => {
            let v: Value = json5::from_str(src).map_err(|_| bad_json())?;
            v.is_object().then_some(v).ok_or_else(bad_json)?
        }
    };
    Ok(providers(&doc)?
        .iter()
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect())
}

pub(crate) fn provider_exists(id: &str) -> Result<bool, AppError> {
    Ok(get_providers()?.contains_key(id))
}

fn check_type(node: &Value, keys: &[&str], ok: impl Fn(&Value) -> bool) -> Result<(), AppError> {
    keys.iter()
        .try_for_each(|k| ensure(node.get(k).is_none_or(&ok)))
}
fn is_token(s: &str) -> bool {
    !s.is_empty() && !s.chars().any(|c| c.is_control() || c.is_whitespace())
}
fn is_nonempty(v: &Value) -> bool {
    v.as_str().is_some_and(|s| !s.is_empty())
}

fn check_common(node: &Value, with_ep: bool) -> Result<(), AppError> {
    ensure(node.is_object())?;
    if with_ep {
        check_type(node, &["baseUrl", "apiKey"], is_nonempty)?;
        check_type(node, &["api"], |v| v.as_str().is_some_and(is_token))?;
    }
    check_type(node, &["name"], Value::is_string)?;
    check_type(node, &["compat"], Value::is_object)?;
    let str_map = |v: &Value| {
        v.as_object()
            .is_some_and(|m| m.values().all(Value::is_string))
    };
    check_type(node, &["headers"], str_map)
}

fn validate_model_fields(node: &Value, req_id: bool) -> Result<(), AppError> {
    check_common(node, req_id)?;
    if req_id {
        ensure(node.get("id").is_some_and(is_nonempty))?;
    }
    check_type(node, &["reasoning"], Value::is_boolean)?;
    check_type(node, &["samplingParams"], Value::is_object)?;
    check_type(node, &["contextWindow", "maxTokens"], |v| {
        v.as_u64().is_some_and(|n| n >= 1)
    })?;
    let inputs = |v: &Value| {
        v.as_array().is_some_and(|a| {
            a.iter()
                .all(|x| matches!(x.as_str(), Some("text" | "image")))
        })
    };
    let levels = |v: &Value| {
        v.as_object()
            .is_some_and(|m| m.values().all(|x| x.is_string() || x.is_null()))
    };
    check_type(node, &["input"], inputs)?;
    check_type(node, &["thinkingLevelMap"], levels)?;
    if let Some(cost) = node.get("cost") {
        ensure(cost.is_object())?;
        for k in ["input", "output", "cacheRead", "cacheWrite"] {
            let ok = cost
                .get(k)
                .map_or(!req_id, |v| v.as_f64().is_some_and(f64::is_finite));
            ensure(ok)?;
        }
    }
    Ok(())
}

/// Validate a Step Code `models.json` provider key and node.
/// Rejects reserved `"step"` (case-insensitive), which Step Code forces to the active profile.
pub(crate) fn validate_provider(id: &str, config: &Value) -> Result<(), AppError> {
    ensure(is_token(id))?;
    if id.eq_ignore_ascii_case("step") {
        return Err(invalid_input("stepcode.errors.reservedStepKey"));
    }
    check_common(config, true)?;
    check_type(config, &["authHeader"], Value::is_boolean)?;
    if let Some(models) = config.get("models") {
        let has_url = config.get("baseUrl").is_some();
        for model in models.as_array().ok_or_else(bad_provider)? {
            validate_model_fields(model, true)?;
            ensure(has_url || model.get("baseUrl").is_some())?;
        }
    }
    if let Some(overrides) = config.get("modelOverrides") {
        for (mid, node) in overrides.as_object().ok_or_else(bad_provider)? {
            ensure(!mid.trim().is_empty())?;
            validate_model_fields(node, false)?;
        }
    }
    Ok(())
}

pub(crate) fn provider_base_url(config: &Value) -> Result<String, AppError> {
    fn nonempty(v: Option<&Value>) -> Option<&str> {
        v.and_then(Value::as_str).filter(|s| !s.is_empty())
    }
    let obj = config.as_object().ok_or_else(bad_provider)?;
    let url = nonempty(obj.get("baseUrl")).or_else(|| {
        obj.get("models")?
            .as_array()?
            .iter()
            .find_map(|m| nonempty(m.get("baseUrl")))
    });
    url.map(str::to_string)
        .ok_or_else(|| invalid_input("Step Code provider has no request URL"))
}

#[derive(Clone, Copy)]
pub(crate) enum Change<'a> {
    Insert,
    /// Replace live entry only if present; when `Some(baseline)` is given, reject external drift.
    ReplaceIfPresent(Option<&'a Value>),
    Remove,
}

/// Lock models first, then defaults. Roll back both files on a failed or panicking DB write.
pub(crate) fn change_and_commit<T>(
    id: &str,
    config: Option<&Value>,
    change: Change<'_>,
    commit: impl FnOnce(Option<&Value>) -> Result<T, AppError>,
) -> Result<T, AppError> {
    let _guard = crate::sync_utils::lock_file_operation(&MODELS_LOCK);
    let path = get_stepcode_models_path()?;
    let before = read_bytes(&path)?;
    let existing = decode_models_source(before.as_deref())?
        .map(|s| JsoncDocument::parse(s).map_err(|_| bad_json()))
        .transpose()?;
    let mut desired = match &existing {
        Some(d) => d.value().clone(),
        None => Value::Object(Map::new()),
    };
    let old = providers(&desired)?.get(id).cloned();

    match change {
        Change::Insert if old.is_some() => {
            return Err(cfg_err("stepcode.errors.duplicateProvider"))
        }
        Change::ReplaceIfPresent(_) if old.is_none() => return commit(None),
        Change::Remove if old.is_none() => {
            return reconcile_default_and_commit(id, None, None, || commit(None));
        }
        Change::ReplaceIfPresent(Some(exp))
            if old
                .as_ref()
                .is_some_and(|live| live != exp && config != Some(live)) =>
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

    let after = match existing {
        None => {
            let mut b = serde_json::to_vec_pretty(&desired)
                .map_err(|source| AppError::JsonSerialize { source })?;
            b.push(b'\n');
            b
        }
        Some(mut doc) => {
            doc.apply(&desired).map_err(|_| bad_json())?;
            doc.validated_source().map_err(|_| bad_json())?.into_bytes()
        }
    };
    if after.len() as u64 > MAX_FILE_BYTES {
        return Err(cfg_err("stepcode.errors.fileTooLarge"));
    }

    reconcile_default_and_commit(id, old.as_ref(), config, || {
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
            || commit(old.as_ref()),
        )
    })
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
        fn set(agent_dir: PathBuf, _dir: Option<tempfile::TempDir>) -> Self {
            let mut lock = super::TEST_AGENT_DIR.lock().expect("lock test dir");
            Self {
                _dir,
                previous: lock.replace(agent_dir),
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
    use crate::test_support::EnvVars;
    use serde_json::json;
    use serial_test::serial;

    fn j(s: &str) -> Value {
        serde_json::from_str(s).unwrap()
    }
    fn w(p: &Path, s: &str) {
        fs::write(p, s).unwrap();
    }
    fn sample() -> Value {
        let s = r#"{"baseUrl":"https://api.example.com/v1","apiKey":"sk-test","api":"openai-completions","models":[{"id":"model-a"}]}"#;
        j(s)
    }
    fn assert_mode_600(path: &Path) {
        #[cfg(not(unix))]
        let _ = path;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert!(fs::metadata(path).unwrap().permissions().mode() & 0o777 == 0o600);
        }
    }
    fn assert_defs(p: Option<&str>, m: Option<&str>) {
        let d = read_stepcode_native_defaults().unwrap();
        assert!(d.default_provider.as_deref() == p && d.default_model.as_deref() == m);
    }

    #[test]
    fn path_resolution_handles_defaults_config_dir_and_agent_dir() {
        let (home, cwd) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let (h, c) = (home.path(), cwd.path());
        let p = |s: &str| h.join(s);
        let cust = p("override-root/my-agent");
        let chk = |cfg, ag, r, a| assert!(resolve_paths(h, cfg, ag, Some(c)).unwrap() == (r, a));
        chk(None, None, p(".stepcode"), p(".stepcode/agent"));
        chk(Some(".c"), None, p(".c"), p(".c/agent"));
        chk(Some("/.s"), None, p(".s"), p(".s/agent"));
        chk(Some(".x"), cust.to_str(), p("override-root"), cust.clone());
        chk(None, Some("sub/../rel"), c.to_path_buf(), c.join("rel"));
        chk(None, Some("~/alt/agent"), p("alt"), p("alt/agent"));
        #[cfg(unix)]
        chk(None, Some("/"), PathBuf::from("/"), PathBuf::from("/"));
    }

    #[test]
    fn validates_provider_and_rejects_reserved_step_key() {
        let ok = |k, v: &Value| validate_provider(k, v).is_ok();
        let bad_key = |r| {
            let e = validate_provider(r, &sample()).unwrap_err();
            matches!(e, AppError::InvalidInput(m) if m == "stepcode.errors.reservedStepKey")
        };
        assert!(["step", "STEP", "Step", "sTeP"].into_iter().all(bad_key));
        assert!(["", "   ", " pad", "has space", "line\nbreak"]
            .into_iter()
            .all(|k| !ok(k, &sample())));
        let apis = "openai-completions|openai-responses|anthropic-messages|google-generative-ai|bedrock-converse-stream";
        for api in apis.split('|') {
            let mut p = sample();
            p["api"] = json!(api);
            validate_provider("custom", &p).expect(api);
        }
        for bad in j(r#"["","   ","has space",123]"#).as_array().unwrap() {
            let (mut p, mut m) = (sample(), sample());
            (p["api"], m["models"][0]["api"]) = (bad.clone(), bad.clone());
            assert!(!ok("custom", &p) && !ok("custom", &m));
        }
        let bad_m = r#"[["id",""],["input",["audio"]],["contextWindow",0],["contextWindow",0.5],["maxTokens",-1],["maxTokens",12.5],["cost",{"input":1}],["headers",{"X":1}],["compat","bad"],["samplingParams",[]],["thinkingLevelMap",{"high":123}]]"#;
        for pair in j(bad_m).as_array().unwrap() {
            let mut p = sample();
            p["models"][0][pair[0].as_str().unwrap()] = pair[1].clone();
            assert!(!ok("custom", &p), "{pair}");
        }
        let no_url = j(r#"{"api":"openai-completions","models":[{"id":"a"}]}"#);
        let m_url = j(
            r#"{"api":"openai-completions","models":[{"id":"a","baseUrl":"https://m.example/v1"}]}"#,
        );
        assert!(!ok("p", &no_url) && ok("p", &m_url));

        let valid_ov = [
            r#"{"baseUrl":"https://relay.example/v1","futureField":{"keep":true}}"#,
            r#"{"headers":{"X-Custom":"1"}}"#,
            r#"{"modelOverrides":{"deepseek-chat":{"name":"DeepSeek","reasoning":true,"input":["text","image"],"cost":{"input":0.5},"contextWindow":128000,"maxTokens":8192,"headers":{"X":"1"},"compat":{"supportsStore":false},"samplingParams":{"temperature":0.7},"thinkingLevelMap":{"high":"high","low":null},"future":true}}}"#,
        ];
        assert!(valid_ov.into_iter().all(|r| ok("deepseek", &j(r))));
        let bad_ov = r#"[[],"bad",{"":{"contextWindow":1024}},{"m":"bad"},{"m":{"contextWindow":0.5}},{"m":{"maxTokens":0}},{"m":{"input":["audio"]}},{"m":{"cost":{"input":"bad"}}},{"m":{"headers":{"X":1}}},{"m":{"thinkingLevelMap":{"high":1}}}]"#;
        for bad in j(bad_ov).as_array().unwrap() {
            let cfg = json!({"baseUrl": "https://r.example", "modelOverrides": bad});
            assert!(!ok("ds", &cfg));
        }
    }

    #[test]
    #[serial]
    fn models_json_jsonc_mutations_and_rollback() {
        let _agent = test_support::TestAgentDir::new();
        let (path, base) = (get_stepcode_models_path().unwrap(), sample());
        let live = || get_providers().unwrap();
        let run = |id, cfg, ch| change_and_commit(id, cfg, ch, |old| Ok(old.cloned()));
        let fail = |id, cfg, ch| {
            change_and_commit(id, cfg, ch, |_| {
                Err::<(), _>(AppError::Database("fail".into()))
            })
        };

        w(&path, "{\n // c\n \"providers\": {\"ds\": {\"baseUrl\": \"https://api.deepseek.com/v1\", \"apiKey\": \"sk-ds\", // i\n \"api\": \"openai-completions\", \"models\": [{\"id\": \"ds-chat\",},],},},}");
        assert!(live()["ds"]["baseUrl"] == "https://api.deepseek.com/v1");
        fs::remove_file(&path).unwrap();

        let ins = run("relay", Some(&base), Change::Insert).unwrap();
        assert!(ins.is_none() && provider_exists("relay").unwrap());
        assert_mode_600(&path);
        let dup = run("relay", Some(&base), Change::Insert).unwrap_err();
        assert!(matches!(dup, AppError::Config(k) if k == "stepcode.errors.duplicateProvider"));

        let (mut upd, mut stale) = (base.clone(), base.clone());
        (upd["apiKey"], stale["models"][0]["id"]) = (json!("sk-updated"), json!("model-stale"));
        let rep = Change::ReplaceIfPresent(Some(&base));
        let old = run("relay", Some(&upd), rep).unwrap().unwrap();
        assert!(old["apiKey"] == "sk-test" && live()["relay"]["apiKey"] == "sk-updated");
        let conflict = run("relay", Some(&stale), rep).unwrap_err();
        assert!(matches!(conflict, AppError::Conflict(k) if k == "stepcode.errors.externalChange"));

        let snap = fs::read(&path).unwrap();
        assert!(fail("relay", None, Change::Remove).is_err() && fs::read(&path).unwrap() == snap);
        assert!(run("relay", None, Change::Remove).unwrap().unwrap()["apiKey"] == "sk-updated");
        assert!(!provider_exists("relay").unwrap());
        fs::remove_file(&path).unwrap();
        assert!(fail("fresh", Some(&base), Change::Insert).is_err() && !path.exists());

        let sib = r#"    "sibling": { "baseUrl": "https://sibling.example/v1", "api": "openai-completions" }"#;
        let doc = format!("{{\n  // Top\n  \"providers\": {{\n    // Sib\n{sib}\n  }}\n}}\n");
        w(&path, &doc);
        let check = || {
            let t = fs::read_to_string(&path).unwrap();
            assert!(t.contains("// Top") && t.contains("// Sib") && t.contains(sib));
        };
        for (cfg, ch) in [
            (Some(&base), Change::Insert),
            (Some(&upd), rep),
            (None, Change::Remove),
        ] {
            run("relay", cfg, ch).unwrap();
            check();
        }
        assert!(!live().contains_key("relay") && live().contains_key("sibling"));
    }

    #[test]
    #[serial]
    fn config_toml_defaults_isolation_sanitization_and_locked_edits() {
        let _agent = test_support::TestAgentDir::new();
        let cfg = get_stepcode_config_path().unwrap();
        let defs = read_stepcode_native_defaults;
        let sd = || read_stepcode_session_dir().unwrap();
        let set = set_stepcode_default_model;
        let clr = |id| reconcile_default_and_commit(id, None, None, || Ok(()));

        assert!(defs().unwrap() == StepCodeNativeDefaults::default() && sd().is_none());
        w(
            &cfg,
            "defaultProvider = \"ds\"\ndefaultModel = \"ds-r\"\nsessionDir = \"/tmp/s\"\n",
        );
        assert_defs(Some("ds"), Some("ds-r"));
        let d = defs().unwrap();
        assert!(d.session_dir.as_deref() == Some("/tmp/s") && sd().as_deref() == Some("/tmp/s"));

        w(
            &cfg,
            "defaultProvider = 123\ndefaultModel = false\nsessionDir = \"/tmp/s\"\n",
        );
        assert!(defs().is_err() && sd().as_deref() == Some("/tmp/s"));

        let sec = "sk-stepcode-super-secret-do-not-leak-987654";
        w(
            &cfg,
            &format!("defaultProvider = \"ok\"\napiKey = \"{sec}\" = broken\n"),
        );
        let (e1, e2) = (
            defs().unwrap_err().to_string(),
            read_stepcode_session_dir().unwrap_err().to_string(),
        );
        assert!(
            !e1.contains(sec)
                && e1.contains("line 2")
                && !e2.contains(sec)
                && e2.contains("line 2")
        );
        assert!(sanitize_toml_error("bad syntax", None, "ignored") == "bad syntax");

        let tpl = "#:schema https://stepcode.example/schema.json\n# Keep\nsessionDir = \"/tmp/s\"\n\n[mcp_servers.fs]\ncommand = \"npx\"\n";
        w(&cfg, tpl);
        let kept = || {
            let t = fs::read_to_string(&cfg).unwrap();
            assert!(
                t.contains("#:schema https://stepcode.example/schema.json")
                    && t.contains("[mcp_servers.fs]")
            );
            t
        };
        assert!(set("   ", Some("m")).is_err());
        set("deepseek", Some("deepseek-chat")).unwrap();
        let text = kept();
        assert!(text.contains("# Keep") && text.contains("sessionDir = \"/tmp/s\""));
        assert_defs(Some("deepseek"), Some("deepseek-chat"));
        assert_mode_600(&cfg);

        let official = |ids: &[&str]| {
            let ids: Vec<String> = ids.iter().map(|id| id.to_string()).collect();
            set_stepcode_official_default(&ids).unwrap();
            kept();
        };
        // Unknown models: fall back, but never leave the default without a model.
        official(&[]);
        assert_defs(Some("step"), Some("step-3.7-flash"));
        // A model the account offers is kept, also when a newer one exists.
        official(&["step-5", "step-3.7-flash"]);
        assert_defs(Some("step"), Some("step-3.7-flash"));
        // Otherwise pick the newest official model the account offers.
        set("deepseek", Some("deepseek-chat")).unwrap();
        let plan = [
            "step-3.7-flash",
            "stepaudio-2.5-chat",
            "step-audio-r1.5",
            "deepseek-v9",
            "step-5-preview",
            "step-5",
        ];
        official(&plan);
        assert_defs(Some("step"), Some("step-5"));
        official(&["step-3.5-flash", "step-3.7-flash"]);
        assert_defs(Some("step"), Some("step-3.7-flash"));
        set("step", Some("step-5")).unwrap();
        official(&[]);
        assert_defs(Some("step"), Some("step-5"));

        clr("deepseek").unwrap();
        assert_defs(Some("step"), Some("step-5"));
        set("deepseek", Some("deepseek-r1")).unwrap();
        clr("deepseek").unwrap();
        kept();
        assert_defs(None, None);
    }

    #[test]
    #[serial]
    fn has_native_step_login_and_auth_paths_and_official_card_helpers() {
        let _clean = EnvVars::new()
            .remove("STEPCODE_AUTH_PATH")
            .remove("STEPCODE_LOGIN_STATE_PATH");
        let _agent = test_support::TestAgentDir::new();
        let (ap, lp) = (get_stepcode_auth_path, get_stepcode_login_state_path);
        let root = get_stepcode_config_root().unwrap();
        assert!(ap().unwrap() == root.join("auth.json"));
        assert!(lp().unwrap() == root.join("step-login.json") && !has_native_step_login());

        let auth = ap().unwrap();
        for (raw, expected) in [
            ("not json", false),
            (r#"{"step":{"access":"  ","key":""}}"#, false),
            (r#"{"step":{"type":"oauth","access":"tok-1"}}"#, true),
            (r#"{"step":{"type":"api_key","key":"sk-1"}}"#, true),
        ] {
            w(&auth, raw);
            assert_eq!(has_native_step_login(), expected);
        }

        let dir = tempfile::tempdir().unwrap();
        let (ca, cl) = (
            dir.path().join("custom-auth.json"),
            dir.path().join("other/login.json"),
        );
        {
            let _e1 = EnvVars::new().set("STEPCODE_AUTH_PATH", &ca);
            assert!(ap().unwrap() == ca && lp().unwrap() == dir.path().join("step-login.json"));
            let _e2 = EnvVars::new().set("STEPCODE_LOGIN_STATE_PATH", &cl);
            assert!(lp().unwrap() == cl);
        }

        let mut card =
            crate::provider::Provider::with_id("off-1".into(), "Step".into(), json!({}), None);
        assert!(!is_official_provider(&card) && official_account_id(&card).is_none());
        card.category = Some("official".into());
        assert!(is_official_provider(&card));
        card.category = Some("custom".into());
        let raw = r#"{"authBinding":{"source":"managed_account","authProvider":"stepcode_oauth","accountId":" acc-1 "}}"#;
        card.meta = Some(serde_json::from_value(j(raw)).unwrap());
        assert!(is_official_provider(&card));
        assert!(official_account_id(&card).as_deref() == Some("acc-1"));
    }
}
