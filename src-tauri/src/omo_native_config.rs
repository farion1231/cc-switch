//! Adapter for the standalone OmO Native provider files.
//!
//! OmO Native keeps provider definitions in `models.json`, API-key credentials in
//! `auth.json`, and its default provider in `settings.json`. CC Switch manages the
//! first two files only; the default selection remains owned by OmO.

use crate::app_config::AppType;
use crate::config::{atomic_write_private, get_home_dir};
use crate::error::AppError;
use indexmap::IndexMap;
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex, MutexGuard};

const MAX_NATIVE_FILE_BYTES: u64 = 1024 * 1024;
const MISSING_REVISION: &str = "missing";
static NATIVE_FILES_LOCK: LazyLock<Mutex<()>> = LazyLock::new(|| Mutex::new(()));

#[cfg(test)]
static TEST_AGENT_DIR: LazyLock<Mutex<Option<PathBuf>>> = LazyLock::new(|| Mutex::new(None));

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct OmoNativeDefaults {
    pub default_provider: Option<String>,
}

pub(crate) fn get_omo_native_agent_dir() -> Result<PathBuf, AppError> {
    #[cfg(test)]
    if let Some(path) = TEST_AGENT_DIR
        .lock()
        .expect("lock OmO Native test directory")
        .clone()
    {
        return resolve_agent_dir(Some(path), None, get_home_dir().join(".omo/agent"));
    }

    resolve_agent_dir(
        crate::settings::get_override_dir(&AppType::OmoNative),
        omo_native_agent_dir_env(),
        get_home_dir().join(".omo/agent"),
    )
}

fn omo_native_agent_dir_env() -> Option<std::ffi::OsString> {
    // Never infer OmO's directory from Pi/Senpi variables: that could make
    // OmO Native operations read or write another application's config.
    std::env::var_os("OMO_CODING_AGENT_DIR").filter(|value| !value.is_empty())
}

fn resolve_agent_dir(
    settings_override: Option<PathBuf>,
    env_override: Option<std::ffi::OsString>,
    default_path: PathBuf,
) -> Result<PathBuf, AppError> {
    let (path, source) = match settings_override {
        Some(path) => (path, "OmO Native settings override"),
        None => match env_override {
            Some(value) if !value.is_empty() => (
                crate::settings::resolve_override_path(value.to_string_lossy().as_ref()),
                "OMO_CODING_AGENT_DIR",
            ),
            _ => (default_path, "OmO Native default"),
        },
    };
    if !path.is_absolute() {
        return Err(AppError::InvalidInput(format!(
            "{source} must resolve to an absolute directory: {}",
            path.display()
        )));
    }
    Ok(path)
}

pub(crate) fn get_omo_native_models_path() -> Result<PathBuf, AppError> {
    Ok(get_omo_native_agent_dir()?.join("models.json"))
}

pub(crate) fn get_omo_native_auth_path() -> Result<PathBuf, AppError> {
    Ok(get_omo_native_agent_dir()?.join("auth.json"))
}

pub(crate) fn get_omo_native_settings_path() -> Result<PathBuf, AppError> {
    let agent_dir = get_omo_native_agent_dir()?;
    let jsonc_path = agent_dir.join("settings.jsonc");
    if jsonc_path.exists() {
        return Ok(jsonc_path);
    }
    Ok(agent_dir.join("settings.json"))
}

/// Read the default provider for advisory UI only. This module never writes settings.json.
pub(crate) fn read_omo_native_defaults() -> Result<OmoNativeDefaults, AppError> {
    let path = get_omo_native_settings_path()?;
    if !path.exists() {
        return Ok(OmoNativeDefaults::default());
    }
    let document = read_document(&path, "OmO Native settings")?.value;
    let object = document.as_object().ok_or_else(|| {
        AppError::Config(format!(
            "OmO Native settings root must be an object: {}",
            path.display()
        ))
    })?;
    Ok(OmoNativeDefaults {
        default_provider: optional_string(object, "defaultProvider", &path)?,
    })
}

pub(crate) fn read_omo_native_providers() -> Result<IndexMap<String, Value>, AppError> {
    let _guard = lock_native_files();
    let models_path = get_omo_native_models_path()?;
    let auth_path = get_omo_native_auth_path()?;
    let models = read_document(&models_path, "OmO Native models")?.value;
    let auth = read_document(&auth_path, "OmO Native auth")?.value;
    let native_providers = providers(&models, &models_path)?;
    let auth_map = auth_entries(&auth, &auth_path)?;

    Ok(native_providers
        .iter()
        .map(|(provider_id, config)| {
            (
                provider_id.clone(),
                provider_config_with_auth(config.clone(), auth_map.get(provider_id)),
            )
        })
        .collect())
}

pub(crate) fn install_targets(home: &Path) -> Vec<PathBuf> {
    [
        home.join(".local/bin/omo"),
        home.join(".bun/bin/omo"),
        home.join(".npm-global/bin/omo"),
        home.join(".volta/bin/omo"),
    ]
    .into_iter()
    .filter(|path| path.is_file())
    .collect()
}

pub(crate) fn read_omo_native_provider(provider_id: &str) -> Result<Option<Value>, AppError> {
    Ok(read_omo_native_providers()?.shift_remove(provider_id))
}

pub(crate) fn omo_native_provider_exists(provider_id: &str) -> Result<bool, AppError> {
    let _guard = lock_native_files();
    let path = get_omo_native_models_path()?;
    let document = read_document(&path, "OmO Native models")?.value;
    Ok(providers(&document, &path)?.contains_key(provider_id))
}

pub(crate) fn insert_omo_native_provider(
    provider_id: &str,
    config: &Value,
) -> Result<bool, AppError> {
    validate_provider_node(provider_id, config)?;
    let _guard = lock_native_files();
    let models_path = get_omo_native_models_path()?;
    let auth_path = get_omo_native_auth_path()?;
    let (mut models, models_revision) =
        read_document_with_revision(&models_path, "OmO Native models")?;
    let (mut auth, auth_revision, auth_original) =
        read_document_with_raw(&auth_path, "OmO Native auth")?;
    auth_entries(&auth, &auth_path)?;
    let mut clean_config = config.clone();
    let key = take_api_key(&mut clean_config)?;
    let native_providers = providers_mut(&mut models, &models_path)?;
    let models_changed = match native_providers.get(provider_id) {
        Some(current) if current == &clean_config => false,
        Some(_) => {
            return Err(AppError::InvalidInput(format!(
                "OmO Native provider key '{provider_id}' already exists in models.json"
            )))
        }
        None => {
            native_providers.insert(provider_id.to_string(), clean_config);
            true
        }
    };
    let auth_changed = set_api_key(&mut auth, &auth_path, provider_id, key.as_deref())?;
    if !models_changed && !auth_changed {
        return Ok(false);
    }
    write_documents(
        &models_path,
        &models,
        &models_revision,
        auth_changed.then_some((
            &auth_path,
            &auth,
            auth_revision.as_str(),
            auth_original.as_deref(),
        )),
    )?;
    Ok(models_changed)
}

pub(crate) fn replace_omo_native_provider(
    provider_id: &str,
    expected: &Value,
    replacement: &Value,
) -> Result<(), AppError> {
    validate_provider_node(provider_id, replacement)?;
    let _guard = lock_native_files();
    let models_path = get_omo_native_models_path()?;
    let auth_path = get_omo_native_auth_path()?;
    let (mut models, models_revision) =
        read_document_with_revision(&models_path, "OmO Native models")?;
    let (mut auth, auth_revision, auth_original) =
        read_document_with_raw(&auth_path, "OmO Native auth")?;
    auth_entries(&auth, &auth_path)?;
    let current_native = providers(&models, &models_path)?
        .get(provider_id)
        .cloned()
        .ok_or_else(|| {
            AppError::Conflict(format!(
                "OmO Native provider '{provider_id}' is no longer present in models.json"
            ))
        })?;
    let current = provider_config_with_auth(
        current_native,
        auth_entries(&auth, &auth_path)?.get(provider_id),
    );
    if &current != expected {
        return Err(AppError::Conflict(format!(
            "OmO Native provider '{provider_id}' changed outside CC Switch"
        )));
    }

    let mut clean_replacement = replacement.clone();
    let key = take_api_key(&mut clean_replacement)?;
    providers_mut(&mut models, &models_path)?.insert(provider_id.to_string(), clean_replacement);
    let auth_changed = set_api_key(&mut auth, &auth_path, provider_id, key.as_deref())?;
    write_documents(
        &models_path,
        &models,
        &models_revision,
        auth_changed.then_some((
            &auth_path,
            &auth,
            auth_revision.as_str(),
            auth_original.as_deref(),
        )),
    )
}

fn remove_omo_native_provider_inner(
    provider_id: &str,
    expected: Option<&Value>,
) -> Result<Option<Value>, AppError> {
    let _guard = lock_native_files();
    let models_path = get_omo_native_models_path()?;
    let auth_path = get_omo_native_auth_path()?;
    let (mut models, models_revision) =
        read_document_with_revision(&models_path, "OmO Native models")?;
    let (mut auth, auth_revision, auth_original) =
        read_document_with_raw(&auth_path, "OmO Native auth")?;
    let Some(current_native) = providers(&models, &models_path)?.get(provider_id).cloned() else {
        return Ok(None);
    };
    let auth_entry = auth_entries(&auth, &auth_path)?.get(provider_id);
    let removed = provider_config_with_auth(current_native, auth_entry);
    if expected.is_some_and(|expected| expected != &removed) {
        return Err(AppError::Conflict(format!(
            "OmO Native provider '{provider_id}' changed outside CC Switch"
        )));
    }
    providers_mut(&mut models, &models_path)?.remove(provider_id);
    let auth_changed = remove_api_key_entry(&mut auth, &auth_path, provider_id)?;
    write_documents(
        &models_path,
        &models,
        &models_revision,
        auth_changed.then_some((
            &auth_path,
            &auth,
            auth_revision.as_str(),
            auth_original.as_deref(),
        )),
    )?;
    Ok(Some(removed))
}

pub(crate) fn remove_omo_native_provider(provider_id: &str) -> Result<Option<Value>, AppError> {
    remove_omo_native_provider_inner(provider_id, None)
}

pub(crate) fn remove_omo_native_provider_if_matches(
    provider_id: &str,
    expected: &Value,
) -> Result<bool, AppError> {
    remove_omo_native_provider_inner(provider_id, Some(expected)).map(|removed| removed.is_some())
}

pub(crate) fn restore_omo_native_provider_if_missing(
    provider_id: &str,
    config: &Value,
) -> Result<(), AppError> {
    validate_provider_node(provider_id, config)?;
    let _guard = lock_native_files();
    let models_path = get_omo_native_models_path()?;
    let auth_path = get_omo_native_auth_path()?;
    let (mut models, models_revision) =
        read_document_with_revision(&models_path, "OmO Native models")?;
    let (mut auth, auth_revision, auth_original) =
        read_document_with_raw(&auth_path, "OmO Native auth")?;
    let auth_map = auth_entries(&auth, &auth_path)?;
    if let Some(current) = providers(&models, &models_path)?.get(provider_id) {
        let current = provider_config_with_auth(current.clone(), auth_map.get(provider_id));
        return if &current == config {
            Ok(())
        } else {
            Err(AppError::Conflict(format!(
                "cannot restore OmO Native provider '{provider_id}' because another value now owns the key"
            )))
        };
    }
    let mut clean_config = config.clone();
    let key = take_api_key(&mut clean_config)?;
    if key.as_deref().is_some_and(|expected_key| {
        api_key(auth_map.get(provider_id)).is_some_and(|current_key| current_key != expected_key)
    }) {
        return Err(AppError::Conflict(format!(
            "cannot restore OmO Native provider '{provider_id}' because its auth entry changed"
        )));
    }
    providers_mut(&mut models, &models_path)?.insert(provider_id.to_string(), clean_config);
    let auth_changed = set_api_key(&mut auth, &auth_path, provider_id, key.as_deref())?;
    write_documents(
        &models_path,
        &models,
        &models_revision,
        auth_changed.then_some((
            &auth_path,
            &auth,
            auth_revision.as_str(),
            auth_original.as_deref(),
        )),
    )
}

pub(crate) fn validate_provider_node(provider_id: &str, config: &Value) -> Result<(), AppError> {
    if provider_id.trim().is_empty() {
        return Err(AppError::InvalidInput(
            "OmO Native provider key cannot be empty".to_string(),
        ));
    }
    let object = config.as_object().ok_or_else(|| {
        AppError::InvalidInput("OmO Native provider configuration must be an object".to_string())
    })?;
    if object
        .get("apiKey")
        .is_some_and(|key| !key.is_string() && !key.is_null())
    {
        return Err(AppError::InvalidInput(
            "OmO Native provider apiKey must be a string".to_string(),
        ));
    }
    Ok(())
}

pub(crate) fn provider_base_url(config: &Value) -> Result<String, AppError> {
    let provider = config.as_object().ok_or_else(|| {
        AppError::InvalidInput("OmO Native provider configuration must be an object".to_string())
    })?;
    nonempty_string(provider.get("baseUrl"))
        .or_else(|| {
            provider
                .get("models")
                .and_then(Value::as_array)
                .and_then(|models| {
                    models
                        .iter()
                        .find_map(|model| nonempty_string(model.get("baseUrl")))
                })
        })
        .map(str::to_string)
        .ok_or_else(|| AppError::InvalidInput("OmO Native provider has no request URL".into()))
}

fn take_api_key(provider: &mut Value) -> Result<Option<String>, AppError> {
    let Some(object) = provider.as_object_mut() else {
        return Err(AppError::InvalidInput(
            "OmO Native provider configuration must be an object".to_string(),
        ));
    };
    match object.remove("apiKey") {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(key)) if key.trim().is_empty() => Ok(None),
        Some(Value::String(key)) => Ok(Some(key)),
        Some(_) => Err(AppError::InvalidInput(
            "OmO Native provider apiKey must be a string".to_string(),
        )),
    }
}

fn api_key(auth_entry: Option<&Value>) -> Option<&str> {
    let entry = auth_entry?.as_object()?;
    (entry.get("type")?.as_str()? == "api_key")
        .then(|| entry.get("key").and_then(Value::as_str))
        .flatten()
}

/// Return the same provider view to the database and editor that OmO resolves:
/// API-key auth lives in auth.json, and takes precedence over legacy models.json
/// keys. A non-API-key auth entry must never expose a stale legacy apiKey.
fn provider_config_with_auth(mut provider: Value, auth_entry: Option<&Value>) -> Value {
    if let Some(key) = api_key(auth_entry) {
        if let Some(object) = provider.as_object_mut() {
            object.insert("apiKey".to_string(), Value::String(key.to_string()));
        }
    } else if auth_entry.is_some() {
        if let Some(object) = provider.as_object_mut() {
            object.remove("apiKey");
        }
    }
    provider
}

/// Set only OmO's `api_key` auth entry. OAuth or future auth entries are never replaced.
fn set_api_key(
    auth: &mut Value,
    path: &Path,
    provider_id: &str,
    key: Option<&str>,
) -> Result<bool, AppError> {
    let Some(key) = key else {
        return remove_api_key_entry(auth, path, provider_id);
    };
    let entries = auth_entries_mut(auth, path)?;
    match entries.get_mut(provider_id) {
        Some(entry) => {
            let object = entry.as_object_mut().ok_or_else(|| {
                AppError::Conflict(format!(
                    "OmO Native auth entry '{provider_id}' is not an API-key credential"
                ))
            })?;
            match object.get("type").and_then(Value::as_str) {
                Some("api_key") => {
                    if object.get("key").and_then(Value::as_str) == Some(key) {
                        return Ok(false);
                    }
                    object.insert("key".to_string(), Value::String(key.to_string()));
                    Ok(true)
                }
                _ => Err(AppError::Conflict(format!(
                    "OmO Native auth entry '{provider_id}' is owned by another auth method"
                ))),
            }
        }
        None => {
            entries.insert(
                provider_id.to_string(),
                serde_json::json!({ "type": "api_key", "key": key }),
            );
            Ok(true)
        }
    }
}

fn remove_api_key_entry(
    auth: &mut Value,
    path: &Path,
    provider_id: &str,
) -> Result<bool, AppError> {
    let entries = auth_entries_mut(auth, path)?;
    if entries
        .get(provider_id)
        .and_then(Value::as_object)
        .and_then(|entry| entry.get("type"))
        .and_then(Value::as_str)
        == Some("api_key")
    {
        entries.remove(provider_id);
        Ok(true)
    } else {
        Ok(false)
    }
}

fn auth_entries<'a>(document: &'a Value, path: &Path) -> Result<&'a Map<String, Value>, AppError> {
    document.as_object().ok_or_else(|| {
        AppError::Config(format!(
            "OmO Native auth root must be an object: {}",
            path.display()
        ))
    })
}

fn auth_entries_mut<'a>(
    document: &'a mut Value,
    path: &Path,
) -> Result<&'a mut Map<String, Value>, AppError> {
    document.as_object_mut().ok_or_else(|| {
        AppError::Config(format!(
            "OmO Native auth root must be an object: {}",
            path.display()
        ))
    })
}

fn providers<'a>(document: &'a Value, path: &Path) -> Result<&'a Map<String, Value>, AppError> {
    let root = document.as_object().ok_or_else(|| {
        AppError::Config(format!(
            "OmO Native models root must be an object: {}",
            path.display()
        ))
    })?;
    match root.get("providers") {
        None => Ok(empty_object()),
        Some(Value::Object(providers)) => Ok(providers),
        Some(_) => Err(AppError::Config(format!(
            "OmO Native models 'providers' must be an object: {}",
            path.display()
        ))),
    }
}

fn providers_mut<'a>(
    document: &'a mut Value,
    path: &Path,
) -> Result<&'a mut Map<String, Value>, AppError> {
    let root = document.as_object_mut().ok_or_else(|| {
        AppError::Config(format!(
            "OmO Native models root must be an object: {}",
            path.display()
        ))
    })?;
    root.entry("providers".to_string())
        .or_insert_with(|| Value::Object(Map::new()))
        .as_object_mut()
        .ok_or_else(|| {
            AppError::Config(format!(
                "OmO Native models 'providers' must be an object: {}",
                path.display()
            ))
        })
}

fn empty_object() -> &'static Map<String, Value> {
    static EMPTY: LazyLock<Map<String, Value>> = LazyLock::new(Map::new);
    &EMPTY
}

struct ReadDocument {
    value: Value,
    revision: String,
    raw: Option<Vec<u8>>,
}

fn read_document_with_revision(path: &Path, label: &str) -> Result<(Value, String), AppError> {
    let document = read_document(path, label)?;
    Ok((document.value, document.revision))
}

fn read_document_with_raw(
    path: &Path,
    label: &str,
) -> Result<(Value, String, Option<Vec<u8>>), AppError> {
    let document = read_document(path, label)?;
    Ok((document.value, document.revision, document.raw))
}

fn read_document(path: &Path, label: &str) -> Result<ReadDocument, AppError> {
    let raw = match read_file(path, label) {
        Ok(raw) => raw,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(ReadDocument {
                value: Value::Object(Map::new()),
                revision: MISSING_REVISION.to_string(),
                raw: None,
            });
        }
        Err(error) => return Err(AppError::io(path, error)),
    };
    let revision = revision(&raw);
    let source = String::from_utf8(raw.clone()).map_err(|error| {
        AppError::Config(format!(
            "{label} file must be UTF-8 ({}): {error}",
            path.display()
        ))
    })?;
    let value = json5::from_str(&source).map_err(|error| {
        AppError::Config(format!(
            "{label} file is not valid JSON/JSONC ({}): {error}",
            path.display()
        ))
    })?;
    Ok(ReadDocument {
        value,
        revision,
        raw: Some(raw),
    })
}

fn read_file(path: &Path, label: &str) -> std::io::Result<Vec<u8>> {
    let file = fs::File::open(path)?;
    let metadata = file.metadata()?;
    if metadata.len() > MAX_NATIVE_FILE_BYTES {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!("{label} file exceeds the 1 MiB limit"),
        ));
    }
    let mut bytes = Vec::with_capacity(metadata.len() as usize);
    file.take(MAX_NATIVE_FILE_BYTES + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_NATIVE_FILE_BYTES {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!("{label} file exceeds the 1 MiB limit"),
        ));
    }
    Ok(bytes)
}

fn write_documents(
    models_path: &Path,
    models: &Value,
    expected_models_revision: &str,
    auth: Option<(&Path, &Value, &str, Option<&[u8]>)>,
) -> Result<(), AppError> {
    let models_bytes = serialize_document(models)?;
    let auth_bytes = auth
        .map(|(_, document, _, _)| serialize_document(document))
        .transpose()?;
    ensure_private_parent(models_path)?;
    if let Some((auth_path, _, expected_auth_revision, _)) = auth {
        ensure_revision(auth_path, expected_auth_revision, "OmO Native auth")?;
    }
    ensure_revision(models_path, expected_models_revision, "OmO Native models")?;

    if let (Some((auth_path, _, expected_auth_revision, auth_original)), Some(auth_bytes)) =
        (auth, auth_bytes.as_deref())
    {
        if revision(auth_bytes) != expected_auth_revision {
            ensure_private_parent(auth_path)?;
            atomic_write_private(auth_path, auth_bytes)?;
        }
        let auth_revision_after_write = revision(auth_bytes);
        if let Err(models_error) = atomic_write_private(models_path, &models_bytes) {
            if revision(auth_bytes) != expected_auth_revision {
                if let Err(rollback_error) =
                    rollback_auth(auth_path, auth_original, &auth_revision_after_write)
                {
                    return Err(AppError::Config(format!(
                        "failed to write OmO Native models: {models_error}; auth rollback failed: {rollback_error}"
                    )));
                }
            }
            return Err(models_error);
        }
        return Ok(());
    }

    atomic_write_private(models_path, &models_bytes)
}

fn serialize_document(document: &Value) -> Result<Vec<u8>, AppError> {
    let mut bytes =
        serde_json::to_vec_pretty(document).map_err(|source| AppError::JsonSerialize { source })?;
    bytes.push(b'\n');
    Ok(bytes)
}

fn rollback_auth(path: &Path, old: Option<&[u8]>, our_revision: &str) -> Result<(), AppError> {
    ensure_revision(path, our_revision, "OmO Native auth rollback")?;
    match old {
        Some(bytes) => atomic_write_private(path, bytes),
        None => match fs::remove_file(crate::config::resolve_symlink_target(path)) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(AppError::io(path, error)),
        },
    }
}

fn ensure_revision(path: &Path, expected: &str, label: &str) -> Result<(), AppError> {
    let actual = match read_file(path, label) {
        Ok(bytes) => revision(&bytes),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => MISSING_REVISION.to_string(),
        Err(error) => return Err(AppError::io(path, error)),
    };
    if actual == expected {
        Ok(())
    } else {
        Err(AppError::Conflict(format!(
            "{label} changed outside CC Switch: {}",
            path.display()
        )))
    }
}

fn ensure_private_parent(path: &Path) -> Result<(), AppError> {
    let parent = path.parent().ok_or_else(|| {
        AppError::Config(format!(
            "OmO Native configuration path has no parent directory: {}",
            path.display()
        ))
    })?;
    #[cfg(unix)]
    let created = !parent.exists();
    fs::create_dir_all(parent).map_err(|source| AppError::io(parent, source))?;

    #[cfg(unix)]
    if created {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(parent, fs::Permissions::from_mode(0o700))
            .map_err(|source| AppError::io(parent, source))?;
    }
    Ok(())
}

fn revision(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn optional_string(
    object: &Map<String, Value>,
    key: &str,
    path: &Path,
) -> Result<Option<String>, AppError> {
    match object.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(value)) => Ok(Some(value.clone())),
        Some(_) => Err(AppError::Config(format!(
            "OmO Native settings '{key}' must be a string: {}",
            path.display()
        ))),
    }
}

fn nonempty_string(value: Option<&Value>) -> Option<&str> {
    value
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
}

fn lock_native_files() -> MutexGuard<'static, ()> {
    crate::sync_utils::lock_file_operation(&NATIVE_FILES_LOCK)
}

#[cfg(test)]
pub(crate) mod test_support {
    use super::TEST_AGENT_DIR;
    use std::path::PathBuf;

    pub(crate) struct TestAgentDir {
        previous: Option<PathBuf>,
    }

    impl TestAgentDir {
        pub(crate) fn new() -> Self {
            let path = std::env::temp_dir().join(format!(
                "cc-switch-omo-native-test-{}",
                uuid::Uuid::new_v4()
            ));
            let mut slot = TEST_AGENT_DIR
                .lock()
                .expect("lock OmO Native test directory");
            let previous = slot.replace(path.clone());
            std::fs::create_dir_all(&path).expect("create OmO Native test directory");
            Self { previous }
        }
    }

    impl Drop for TestAgentDir {
        fn drop(&mut self) {
            let mut slot = TEST_AGENT_DIR
                .lock()
                .expect("lock OmO Native test directory");
            if let Some(path) = slot.as_ref() {
                let _ = std::fs::remove_dir_all(path);
            }
            *slot = self.previous.take();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    #[serial_test::serial]
    fn provider_api_keys_are_split_and_other_auth_entries_are_preserved() {
        let _agent_dir = test_support::TestAgentDir::new();
        let models_path = get_omo_native_models_path().unwrap();
        let auth_path = get_omo_native_auth_path().unwrap();
        let settings_path = get_omo_native_agent_dir().unwrap().join("settings.jsonc");
        fs::write(
            &models_path,
            br#"{
              "$schema": "https://example.invalid/models.schema.json",
              "disabledProviders": ["builtin"],
              "providers": {}
            }"#,
        )
        .unwrap();
        fs::write(
            &auth_path,
            br#"{"oauth-account":{"type":"oauth","access":"keep-me"}}"#,
        )
        .unwrap();
        let settings_bytes: &[u8] = br#"{ // OmO Native settings remain user-managed.
              "defaultProvider":"gateway",
              "defaultModel":"gateway/model-a"
            }"#;
        fs::write(&settings_path, settings_bytes).unwrap();
        assert_eq!(get_omo_native_settings_path().unwrap(), settings_path);

        let provider = json!({
            "name": "Example Gateway",
            "baseUrl": "https://gateway.example/v1",
            "api": "openai-completions",
            "apiKey": "secret-key",
            "models": [{ "id": "model-a", "name": "Model A" }]
        });
        assert!(insert_omo_native_provider("gateway", &provider).unwrap());

        let models: Value = json5::from_str(&fs::read_to_string(&models_path).unwrap()).unwrap();
        assert_eq!(models["disabledProviders"], json!(["builtin"]));
        assert_eq!(
            models["providers"]["gateway"]["baseUrl"],
            "https://gateway.example/v1"
        );
        assert!(models["providers"]["gateway"].get("apiKey").is_none());

        let auth: Value = json5::from_str(&fs::read_to_string(&auth_path).unwrap()).unwrap();
        assert_eq!(auth["oauth-account"]["access"], "keep-me");
        assert_eq!(auth["gateway"]["type"], "api_key");
        assert_eq!(auth["gateway"]["key"], "secret-key");
        assert_eq!(
            read_omo_native_defaults()
                .unwrap()
                .default_provider
                .as_deref(),
            Some("gateway")
        );
        assert_eq!(
            read_omo_native_provider("gateway").unwrap(),
            Some(provider.clone())
        );

        assert_eq!(
            remove_omo_native_provider("gateway").unwrap(),
            Some(provider)
        );
        let auth: Value = json5::from_str(&fs::read_to_string(&auth_path).unwrap()).unwrap();
        assert_eq!(auth["oauth-account"]["access"], "keep-me");
        assert!(auth.get("gateway").is_none());
        assert_eq!(fs::read(&settings_path).unwrap().as_slice(), settings_bytes);
    }
    #[test]
    #[serial_test::serial]
    fn legacy_models_api_key_is_ignored_when_oauth_owns_the_provider() {
        let _agent_dir = test_support::TestAgentDir::new();
        let models_path = get_omo_native_models_path().unwrap();
        let auth_path = get_omo_native_auth_path().unwrap();
        let native = json!({
            "name": "Legacy Gateway",
            "baseUrl": "https://gateway.example/v1",
            "api": "openai-completions",
            "apiKey": "stale-legacy-key",
            "models": [{ "id": "model-a", "name": "Model A" }]
        });
        fs::write(
            &models_path,
            json!({ "providers": { "gateway": native } }).to_string(),
        )
        .unwrap();
        let oauth = json!({ "gateway": { "type": "oauth", "access": "keep-me" } });
        fs::write(&auth_path, oauth.to_string()).unwrap();

        let current = read_omo_native_provider("gateway")
            .unwrap()
            .expect("provider");
        assert!(current.get("apiKey").is_none());
        let mut replacement = current.clone();
        replacement["name"] = json!("Updated Gateway");
        replace_omo_native_provider("gateway", &current, &replacement).unwrap();

        let models: Value = json5::from_str(&fs::read_to_string(&models_path).unwrap()).unwrap();
        assert_eq!(models["providers"]["gateway"]["name"], "Updated Gateway");
        assert!(models["providers"]["gateway"].get("apiKey").is_none());
        let auth: Value = json5::from_str(&fs::read_to_string(&auth_path).unwrap()).unwrap();
        assert_eq!(auth["gateway"], oauth["gateway"]);
    }

    #[test]
    #[serial_test::serial]
    fn removing_legacy_api_key_provider_keeps_its_oauth_auth_entry() {
        let _agent_dir = test_support::TestAgentDir::new();
        let models_path = get_omo_native_models_path().unwrap();
        let auth_path = get_omo_native_auth_path().unwrap();
        let native = json!({
            "name": "Legacy Gateway",
            "baseUrl": "https://gateway.example/v1",
            "api": "openai-completions",
            "apiKey": "stale-legacy-key",
            "models": [{ "id": "model-a", "name": "Model A" }]
        });
        fs::write(
            &models_path,
            json!({ "providers": { "gateway": native } }).to_string(),
        )
        .unwrap();
        let oauth = json!({ "gateway": { "type": "oauth", "access": "keep-me" } });
        fs::write(&auth_path, oauth.to_string()).unwrap();

        let current = read_omo_native_provider("gateway")
            .unwrap()
            .expect("provider");
        assert!(current.get("apiKey").is_none());
        assert!(remove_omo_native_provider_if_matches("gateway", &current).unwrap());

        let models: Value = json5::from_str(&fs::read_to_string(&models_path).unwrap()).unwrap();
        assert!(models["providers"].get("gateway").is_none());
        let auth: Value = json5::from_str(&fs::read_to_string(&auth_path).unwrap()).unwrap();
        assert_eq!(auth["gateway"], oauth["gateway"]);
    }

    #[test]
    #[serial_test::serial]
    fn omitting_api_key_from_an_edit_clears_api_key_auth_but_preserves_other_entries() {
        let _agent_dir = test_support::TestAgentDir::new();
        let models_path = get_omo_native_models_path().unwrap();
        let auth_path = get_omo_native_auth_path().unwrap();
        let native = json!({
            "name": "Gateway",
            "baseUrl": "https://gateway.example/v1",
            "api": "openai-completions",
            "models": [{ "id": "model-a", "name": "Model A" }]
        });
        fs::write(
            &models_path,
            json!({ "providers": { "gateway": native } }).to_string(),
        )
        .unwrap();
        let auth = json!({
            "gateway": { "type": "api_key", "key": "clear-me" },
            "oauth-account": { "type": "oauth", "access": "keep-me" }
        });
        fs::write(&auth_path, auth.to_string()).unwrap();

        let current = read_omo_native_provider("gateway")
            .unwrap()
            .expect("provider");
        assert_eq!(current["apiKey"], "clear-me");
        let mut replacement = current.clone();
        replacement.as_object_mut().unwrap().remove("apiKey");
        replace_omo_native_provider("gateway", &current, &replacement).unwrap();

        let updated_auth: Value =
            json5::from_str(&fs::read_to_string(&auth_path).unwrap()).unwrap();
        assert!(updated_auth.get("gateway").is_none());
        assert_eq!(updated_auth["oauth-account"]["access"], "keep-me");
        assert!(read_omo_native_provider("gateway")
            .unwrap()
            .unwrap()
            .get("apiKey")
            .is_none());
    }
}
