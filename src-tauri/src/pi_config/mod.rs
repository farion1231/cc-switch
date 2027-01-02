//! Thin adapter for Pi's native files.
//!
//! Pi owns account login and the active provider/model in `settings.json`.
//! CC Switch manages explicit provider entries in `models.json` and reads only
//! provider ids from `auth.json` to project `/login` channels as read-only.
//! The one write exception is [`set_pi_native_default`], which writes the two
//! default keys after the user explicitly opts in per provider.

use crate::config::{atomic_write_private, get_home_dir};
use crate::error::AppError;
use indexmap::{IndexMap, IndexSet};
use serde::{de::IgnoredAny, Deserialize, Serialize};
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex, MutexGuard};

const MAX_PI_FILE_BYTES: u64 = 1024 * 1024;
/// Revision of a file that did not exist when it was read; a file created by
/// Pi before CC Switch writes must not be overwritten.
const MISSING_REVISION: &str = "missing";
static MODELS_FILE_LOCK: LazyLock<Mutex<()>> = LazyLock::new(|| Mutex::new(()));
// Serialized separately from `models.json`: default-model syncs must not queue
// behind unrelated models.json read/modify/write cycles, and no code path ever
// holds both locks, so the two cannot deadlock.
static SETTINGS_FILE_LOCK: LazyLock<Mutex<()>> = LazyLock::new(|| Mutex::new(()));
#[cfg(test)]
static TEST_AGENT_DIR: LazyLock<Mutex<Option<PathBuf>>> = LazyLock::new(|| Mutex::new(None));

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PiNativeDefaults {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default_provider: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default_model: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session_dir: Option<String>,
}

pub(crate) fn get_pi_agent_dir() -> Result<PathBuf, AppError> {
    #[cfg(test)]
    if let Some(path) = TEST_AGENT_DIR
        .lock()
        .expect("lock Pi test directory")
        .clone()
    {
        return resolve_pi_agent_dir(Some(path), None, get_home_dir().join(".pi").join("agent"));
    }

    resolve_pi_agent_dir(
        crate::settings::get_override_dir(&crate::app_config::AppType::Pi),
        std::env::var_os("PI_CODING_AGENT_DIR"),
        get_home_dir().join(".pi").join("agent"),
    )
}

fn resolve_pi_agent_dir(
    settings_override: Option<PathBuf>,
    env_override: Option<std::ffi::OsString>,
    default_path: PathBuf,
) -> Result<PathBuf, AppError> {
    let (path, source) = match settings_override {
        Some(path) => (path, "Pi settings override"),
        None => match env_override {
            Some(value) if !value.is_empty() => (
                crate::settings::resolve_override_path(value.to_string_lossy().as_ref()),
                "PI_CODING_AGENT_DIR",
            ),
            _ => (default_path, "Pi default"),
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

pub(crate) fn get_pi_models_path() -> Result<PathBuf, AppError> {
    Ok(get_pi_agent_dir()?.join("models.json"))
}

pub(crate) fn get_pi_settings_path() -> Result<PathBuf, AppError> {
    Ok(get_pi_agent_dir()?.join("settings.json"))
}

pub(crate) fn get_pi_auth_path() -> Result<PathBuf, AppError> {
    Ok(get_pi_agent_dir()?.join("auth.json"))
}

pub(crate) fn read_pi_native_defaults() -> Result<PiNativeDefaults, AppError> {
    let path = get_pi_settings_path()?;
    let (document, _revision) = read_settings_document_with_revision(&path)?;
    let object = settings_object(&document, &path)?;
    Ok(PiNativeDefaults {
        default_provider: optional_string(object, "defaultProvider", &path)?,
        default_model: optional_string(object, "defaultModel", &path)?,
        session_dir: optional_string(object, "sessionDir", &path)?,
    })
}

/// Read only the non-null provider entries Pi has stored in `auth.json`.
///
/// Credential payloads remain owned by Pi and are discarded while parsing.
/// Errors intentionally omit parser details so credential text cannot leak
/// through diagnostics.
pub(crate) fn read_pi_auth_provider_ids() -> Result<IndexSet<String>, AppError> {
    let path = get_pi_auth_path()?;
    let file = match fs::File::open(&path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(IndexSet::new());
        }
        Err(error) => return Err(AppError::io(&path, error)),
    };
    let metadata = file
        .metadata()
        .map_err(|error| AppError::io(&path, error))?;
    if metadata.len() > MAX_PI_FILE_BYTES {
        return Err(AppError::InvalidInput(format!(
            "Pi auth file exceeds the 1 MiB limit: {}",
            path.display()
        )));
    }
    let mut bytes = Vec::with_capacity(metadata.len() as usize);
    file.take(MAX_PI_FILE_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| AppError::io(&path, error))?;
    if bytes.len() as u64 > MAX_PI_FILE_BYTES {
        return Err(AppError::InvalidInput(format!(
            "Pi auth file exceeds the 1 MiB limit: {}",
            path.display()
        )));
    }

    // Windows editors may save the file with a UTF-8 BOM, which serde_json rejects.
    let json = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&bytes);
    // Option<IgnoredAny> skips every credential payload without materializing
    // it, while also letting us ignore null placeholders.
    let providers: IndexMap<String, Option<IgnoredAny>> = serde_json::from_slice(json)
        .map_err(|_| AppError::Config("Pi auth must be a valid JSON object".to_string()))?;
    Ok(providers
        .into_iter()
        .filter(|(id, value)| value.is_some() && !id.trim().is_empty())
        .map(|(id, _)| id)
        .collect())
}

pub(crate) fn pi_provider_display_name(provider_id: &str) -> &str {
    match provider_id {
        "anthropic" => "Anthropic",
        "ant-ling" => "Ant Ling",
        "azure" => "Azure",
        "azure-openai-responses" => "Azure OpenAI Responses",
        "openai" => "OpenAI",
        "openai-codex" | "codex" => "OpenAI Codex",
        "deepseek" => "DeepSeek",
        "nvidia" => "NVIDIA NIM",
        "github-copilot" => "GitHub Copilot",
        "google" => "Google Gemini",
        "google-ai-ultra" => "Google AI Ultra",
        "google-vertex" => "Google Vertex",
        "amazon-bedrock" => "Amazon Bedrock",
        "mistral" => "Mistral",
        "groq" => "Groq",
        "cerebras" => "Cerebras",
        "cloudflare-ai-gateway" => "Cloudflare AI Gateway",
        "cloudflare-workers-ai" => "Cloudflare Workers AI",
        "xai" => "xAI",
        "openrouter" => "OpenRouter",
        "vercel-ai-gateway" => "Vercel AI Gateway",
        "zai" => "ZAI Coding Plan (Global)",
        "zai-coding-cn" => "ZAI Coding Plan (China)",
        "opencode" => "OpenCode Zen",
        "opencode-go" => "OpenCode Go",
        "radius" => "Radius",
        "huggingface" => "Hugging Face",
        "fireworks" => "Fireworks",
        "together" => "Together AI",
        "baseten" => "Baseten",
        "kimi-coding" => "Kimi For Coding",
        "meta" => "Meta",
        "minimax" => "MiniMax",
        "minimax-cn" => "MiniMax (China)",
        "moonshotai" => "Moonshot AI",
        "moonshotai-cn" => "Moonshot AI (China)",
        "qwen-token-plan" => "Qwen Token Plan",
        "qwen-token-plan-individual" => "Qwen Token Plan (Individual)",
        "qwen-token-plan-individual-cn" => "Qwen Token Plan (Individual, China)",
        "qwen-token-plan-cn" => "Qwen Token Plan (China)",
        "typesafe" => "TypeSafe",
        "xiaomi" => "Xiaomi MiMo",
        "xiaomi-token-plan-cn" => "Xiaomi MiMo Token Plan (China)",
        "xiaomi-token-plan-ams" => "Xiaomi MiMo Token Plan (Amsterdam)",
        "xiaomi-token-plan-sgp" => "Xiaomi MiMo Token Plan (Singapore)",
        _ => provider_id,
    }
}

/// Write Pi's explicit `defaultProvider` / `defaultModel` selection.
///
/// Only called for providers whose `meta.piDefaultModelSync` switch the user
/// turned on. Every other `settings.json` key is preserved as-is, and the write
/// is skipped when both keys already hold the requested values (so repeating a
/// sync never rewrites an unchanged file). Pi may rewrite the file itself at
/// any time, so the write is guarded by the revision read above: a change in
/// between is reported as [`AppError::Conflict`] instead of being lost.
/// Comments in a JSONC `settings.json` are not preserved, exactly like the
/// `models.json` writer.
pub(crate) fn set_pi_native_default(provider_key: &str, model_id: &str) -> Result<(), AppError> {
    if provider_key.trim().is_empty() {
        return Err(AppError::InvalidInput(
            "Pi default provider key cannot be empty".to_string(),
        ));
    }
    if model_id.trim().is_empty() {
        return Err(AppError::InvalidInput(
            "Pi default model id cannot be empty".to_string(),
        ));
    }

    let _guard = lock_settings_file();
    let path = get_pi_settings_path()?;
    let (mut document, expected_revision) = read_settings_document_with_revision(&path)?;
    let object = settings_object_mut(&mut document, &path)?;

    if nonempty_string(object.get("defaultProvider")) == Some(provider_key)
        && nonempty_string(object.get("defaultModel")) == Some(model_id)
    {
        return Ok(());
    }

    object.insert(
        "defaultProvider".to_string(),
        Value::String(provider_key.to_string()),
    );
    object.insert(
        "defaultModel".to_string(),
        Value::String(model_id.to_string()),
    );

    write_settings_document(&path, &document, &expected_revision)
}

pub(crate) fn read_pi_native_providers() -> Result<IndexMap<String, Value>, AppError> {
    let _guard = lock_models_file();
    read_pi_native_providers_locked(&get_pi_models_path()?)
}

pub(crate) fn read_pi_native_provider(provider_key: &str) -> Result<Option<Value>, AppError> {
    let _guard = lock_models_file();
    let path = get_pi_models_path()?;
    let document = read_models_document(&path)?;
    Ok(providers(&document, &path)?.get(provider_key).cloned())
}

pub(crate) fn pi_provider_exists(provider_key: &str) -> Result<bool, AppError> {
    let _guard = lock_models_file();
    let path = get_pi_models_path()?;
    let document = read_models_document(&path)?;
    Ok(providers(&document, &path)?.contains_key(provider_key))
}

pub(crate) fn insert_pi_provider(provider_key: &str, config: &Value) -> Result<bool, AppError> {
    validate_provider_node(provider_key, config)?;
    let _guard = lock_models_file();
    let path = get_pi_models_path()?;
    let (mut document, expected_revision) = read_models_document_with_revision(&path)?;
    let providers = providers_mut(&mut document, &path)?;

    match providers.get(provider_key) {
        Some(current) if current == config => return Ok(false),
        Some(_) => {
            return Err(AppError::InvalidInput(format!(
                "Pi provider key '{provider_key}' already exists in models.json"
            )))
        }
        None => {}
    }

    providers.insert(provider_key.to_string(), config.clone());
    write_models_document(&path, &document, &expected_revision)?;
    Ok(true)
}

pub(crate) fn replace_pi_provider(
    provider_key: &str,
    expected: &Value,
    replacement: &Value,
) -> Result<(), AppError> {
    validate_provider_node(provider_key, replacement)?;
    let _guard = lock_models_file();
    let path = get_pi_models_path()?;
    let (mut document, expected_revision) = read_models_document_with_revision(&path)?;
    let providers = providers_mut(&mut document, &path)?;
    let current = providers.get(provider_key).ok_or_else(|| {
        AppError::Conflict(format!(
            "Pi provider '{provider_key}' is no longer present in models.json"
        ))
    })?;
    if current != expected {
        return Err(AppError::Conflict(format!(
            "Pi provider '{provider_key}' changed outside CC Switch"
        )));
    }
    if current == replacement {
        return Ok(());
    }
    providers.insert(provider_key.to_string(), replacement.clone());
    write_models_document(&path, &document, &expected_revision)
}

pub(crate) fn replace_pi_provider_if_present(
    provider_key: &str,
    replacement: &Value,
) -> Result<Option<Value>, AppError> {
    validate_provider_node(provider_key, replacement)?;
    let _guard = lock_models_file();
    let path = get_pi_models_path()?;
    let (mut document, expected_revision) = read_models_document_with_revision(&path)?;
    let providers = providers_mut(&mut document, &path)?;
    let Some(current) = providers.get(provider_key).cloned() else {
        return Ok(None);
    };
    if current == *replacement {
        return Ok(Some(current));
    }
    providers.insert(provider_key.to_string(), replacement.clone());
    write_models_document(&path, &document, &expected_revision)?;
    Ok(Some(current))
}

pub(crate) fn remove_pi_provider(provider_key: &str) -> Result<Option<Value>, AppError> {
    remove_pi_provider_inner(provider_key, None)
}

pub(crate) fn remove_pi_provider_if_matches(
    provider_key: &str,
    expected: &Value,
) -> Result<bool, AppError> {
    remove_pi_provider_inner(provider_key, Some(expected)).map(|removed| removed.is_some())
}

fn remove_pi_provider_inner(
    provider_key: &str,
    expected: Option<&Value>,
) -> Result<Option<Value>, AppError> {
    let _guard = lock_models_file();
    let path = get_pi_models_path()?;
    let (mut document, expected_revision) = read_models_document_with_revision(&path)?;
    let providers = providers_mut(&mut document, &path)?;
    let Some(current) = providers.get(provider_key).cloned() else {
        return Ok(None);
    };
    if expected.is_some_and(|expected| current != *expected) {
        return Err(AppError::Conflict(format!(
            "Pi provider '{provider_key}' changed outside CC Switch"
        )));
    }
    providers.remove(provider_key);
    write_models_document(&path, &document, &expected_revision)?;
    Ok(Some(current))
}

pub(crate) fn restore_pi_provider_if_missing(
    provider_key: &str,
    config: &Value,
) -> Result<(), AppError> {
    let _guard = lock_models_file();
    let path = get_pi_models_path()?;
    let (mut document, expected_revision) = read_models_document_with_revision(&path)?;
    let providers = providers_mut(&mut document, &path)?;
    match providers.get(provider_key) {
        Some(current) if current == config => Ok(()),
        Some(_) => Err(AppError::Conflict(format!(
            "cannot restore Pi provider '{provider_key}' because another value now owns the key"
        ))),
        None => {
            providers.insert(provider_key.to_string(), config.clone());
            write_models_document(&path, &document, &expected_revision)
        }
    }
}

/// Validate the shape CC Switch can persist as one
/// `models.json.providers.<provider_key>` node.
///
/// Provider ownership is intentionally source-based: every explicit object in
/// `models.json.providers` is manageable, including keys also built into Pi.
/// Pi's `/login` credentials remain owned by `auth.json`; only their provider
/// ids are projected into CC Switch as read-only entries.
pub(crate) fn validate_provider_node(provider_key: &str, config: &Value) -> Result<(), AppError> {
    if provider_key.trim().is_empty() {
        return Err(AppError::InvalidInput(
            "Pi provider key cannot be empty".to_string(),
        ));
    }
    config.as_object().ok_or_else(|| {
        AppError::InvalidInput("Pi provider configuration must be an object".to_string())
    })?;
    Ok(())
}

pub(crate) fn provider_base_url(config: &Value) -> Result<String, AppError> {
    let provider = config.as_object().ok_or_else(|| {
        AppError::InvalidInput("Pi provider configuration must be an object".to_string())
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
        .ok_or_else(|| AppError::InvalidInput("Pi provider has no request URL".to_string()))
}

/// The key CC Switch's own usage queries should send for a Pi `apiKey` value.
///
/// Pi resolves `$NAME` / `${NAME}` from the environment (`$$` and `$!` are literal
/// `$` and `!`) and runs values starting with `!` as shell commands. Usage queries
/// follow the same environment rules so a reference is never sent as the key
/// itself. Commands are not run here, and a referenced variable that is unset or
/// empty makes the whole value unresolved, as in Pi; both give an empty key.
pub(crate) fn resolve_usage_api_key(value: &str) -> String {
    resolve_usage_api_key_with(value, |name| std::env::var(name).ok())
}

fn resolve_usage_api_key_with(value: &str, env: impl Fn(&str) -> Option<String>) -> String {
    if value.starts_with('!') {
        return String::new();
    }
    let is_name_start = |ch: char| ch == '_' || ch.is_ascii_alphabetic();
    let is_name_char = |ch: char| ch == '_' || ch.is_ascii_alphanumeric();
    let lookup = |name: &str| env(name).filter(|value| !value.is_empty());

    let mut resolved = String::new();
    let mut rest = value;
    while let Some(dollar) = rest.find('$') {
        resolved.push_str(&rest[..dollar]);
        let after = &rest[dollar + 1..];
        match after.chars().next() {
            Some(ch @ ('$' | '!')) => {
                resolved.push(ch);
                rest = &after[1..];
            }
            Some('{') => match after.find('}') {
                Some(end) => {
                    let name = &after[1..end];
                    let valid = name.starts_with(is_name_start) && name.chars().all(is_name_char);
                    if valid {
                        match lookup(name) {
                            Some(found) => resolved.push_str(&found),
                            None => return String::new(),
                        }
                    } else {
                        resolved.push('$');
                        resolved.push_str(&after[..=end]);
                    }
                    rest = &after[end + 1..];
                }
                None => {
                    resolved.push('$');
                    rest = after;
                }
            },
            Some(ch) if is_name_start(ch) => {
                let len = after.find(|ch| !is_name_char(ch)).unwrap_or(after.len());
                match lookup(&after[..len]) {
                    Some(found) => resolved.push_str(&found),
                    None => return String::new(),
                }
                rest = &after[len..];
            }
            _ => {
                resolved.push('$');
                rest = after;
            }
        }
    }
    resolved.push_str(rest);
    resolved
}

fn lock_models_file() -> MutexGuard<'static, ()> {
    crate::sync_utils::lock_file_operation(&MODELS_FILE_LOCK)
}

fn lock_settings_file() -> MutexGuard<'static, ()> {
    crate::sync_utils::lock_file_operation(&SETTINGS_FILE_LOCK)
}

fn read_pi_native_providers_locked(path: &Path) -> Result<IndexMap<String, Value>, AppError> {
    let document = read_models_document(path)?;
    let providers = providers(&document, path)?;
    Ok(providers
        .iter()
        .map(|(provider_key, config)| (provider_key.clone(), config.clone()))
        .collect())
}

fn read_models_document(path: &Path) -> Result<Value, AppError> {
    read_models_document_with_revision(path).map(|(document, _)| document)
}

fn read_models_document_with_revision(path: &Path) -> Result<(Value, String), AppError> {
    read_document_with_revision(path, "Pi models")
}

fn read_settings_document_with_revision(path: &Path) -> Result<(Value, String), AppError> {
    read_document_with_revision(path, "Pi settings")
}

/// Read a Pi-owned JSON/JSONC file together with the revision its bytes had.
/// `try_exists` is deliberate: an unreadable path must surface its error
/// instead of being mistaken for a missing file and then recreated.
fn read_document_with_revision(path: &Path, label: &str) -> Result<(Value, String), AppError> {
    if !path
        .try_exists()
        .map_err(|error| AppError::io(path, error))?
    {
        return Ok((Value::Object(Map::new()), MISSING_REVISION.to_string()));
    }
    let bytes = read_file_limited(path, label)?;
    let revision = revision(&bytes);
    let document = parse_json5_value(path, label, bytes)?;
    Ok((document, revision))
}

fn read_file_limited(path: &Path, label: &str) -> Result<Vec<u8>, AppError> {
    let file = fs::File::open(path).map_err(|error| AppError::io(path, error))?;
    let metadata = file.metadata().map_err(|error| AppError::io(path, error))?;
    if metadata.len() > MAX_PI_FILE_BYTES {
        return Err(AppError::InvalidInput(format!(
            "{label} file exceeds the 1 MiB limit: {}",
            path.display()
        )));
    }
    let mut bytes = Vec::with_capacity(metadata.len() as usize);
    file.take(MAX_PI_FILE_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| AppError::io(path, error))?;
    if bytes.len() as u64 > MAX_PI_FILE_BYTES {
        return Err(AppError::InvalidInput(format!(
            "{label} file exceeds the 1 MiB limit: {}",
            path.display()
        )));
    }
    Ok(bytes)
}

fn parse_json5_value(path: &Path, label: &str, bytes: Vec<u8>) -> Result<Value, AppError> {
    let source = String::from_utf8(bytes).map_err(|error| {
        AppError::Config(format!(
            "{label} file must be UTF-8 ({}): {error}",
            path.display()
        ))
    })?;
    json5::from_str(&source).map_err(|error| {
        AppError::Config(format!(
            "{label} file is not valid JSON/JSONC ({}): {error}",
            path.display()
        ))
    })
}

fn providers<'a>(document: &'a Value, path: &Path) -> Result<&'a Map<String, Value>, AppError> {
    let root = document.as_object().ok_or_else(|| {
        AppError::Config(format!(
            "Pi models root must be an object: {}",
            path.display()
        ))
    })?;
    match root.get("providers") {
        None => Ok(empty_json_object()),
        Some(Value::Object(providers)) => Ok(providers),
        Some(_) => Err(AppError::Config(format!(
            "Pi models 'providers' must be an object: {}",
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
            "Pi models root must be an object: {}",
            path.display()
        ))
    })?;
    let value = root
        .entry("providers".to_string())
        .or_insert_with(|| Value::Object(Map::new()));
    value.as_object_mut().ok_or_else(|| {
        AppError::Config(format!(
            "Pi models 'providers' must be an object: {}",
            path.display()
        ))
    })
}

fn empty_json_object() -> &'static Map<String, Value> {
    static EMPTY: LazyLock<Map<String, Value>> = LazyLock::new(Map::new);
    &EMPTY
}

fn write_models_document(
    path: &Path,
    document: &Value,
    expected_revision: &str,
) -> Result<(), AppError> {
    write_document(path, "Pi models", document, expected_revision)
}

fn write_settings_document(
    path: &Path,
    document: &Value,
    expected_revision: &str,
) -> Result<(), AppError> {
    write_document(path, "Pi settings", document, expected_revision)
}

fn write_document(
    path: &Path,
    label: &str,
    document: &Value,
    expected_revision: &str,
) -> Result<(), AppError> {
    let mut bytes =
        serde_json::to_vec_pretty(document).map_err(|source| AppError::JsonSerialize { source })?;
    bytes.push(b'\n');
    ensure_private_agent_parent(path)?;
    ensure_revision(path, label, expected_revision)?;
    atomic_write_private(path, &bytes)
}

/// Reject the write when the file no longer matches the revision that was
/// read, so an edit Pi made in the meantime is never silently lost.
fn ensure_revision(path: &Path, label: &str, expected_revision: &str) -> Result<(), AppError> {
    let actual_revision = match fs::File::open(path) {
        Ok(_) => revision(&read_file_limited(path, label)?),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => MISSING_REVISION.to_string(),
        Err(error) => return Err(AppError::io(path, error)),
    };
    if actual_revision == expected_revision {
        Ok(())
    } else {
        Err(AppError::Conflict(format!(
            "{label}.json changed outside CC Switch: {}",
            path.display()
        )))
    }
}

fn revision(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn ensure_private_agent_parent(path: &Path) -> Result<(), AppError> {
    let parent = path.parent().ok_or_else(|| {
        AppError::Config(format!(
            "Pi agent file path has no parent directory: {}",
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

fn optional_string(
    object: &Map<String, Value>,
    key: &str,
    path: &Path,
) -> Result<Option<String>, AppError> {
    match object.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(value)) => Ok(Some(value.clone())),
        Some(_) => Err(AppError::Config(format!(
            "Pi settings '{key}' must be a string: {}",
            path.display()
        ))),
    }
}

fn settings_object<'a>(
    document: &'a Value,
    path: &Path,
) -> Result<&'a Map<String, Value>, AppError> {
    document.as_object().ok_or_else(|| {
        AppError::Config(format!(
            "Pi settings root must be an object: {}",
            path.display()
        ))
    })
}

fn settings_object_mut<'a>(
    document: &'a mut Value,
    path: &Path,
) -> Result<&'a mut Map<String, Value>, AppError> {
    document.as_object_mut().ok_or_else(|| {
        AppError::Config(format!(
            "Pi settings root must be an object: {}",
            path.display()
        ))
    })
}

fn nonempty_string(value: Option<&Value>) -> Option<&str> {
    value
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
}

#[cfg(test)]
pub(crate) mod test_support {
    use std::path::{Path, PathBuf};

    pub(crate) struct TestAgentDir {
        _dir: Option<tempfile::TempDir>,
        previous: Option<PathBuf>,
    }

    impl TestAgentDir {
        pub(crate) fn new() -> Self {
            let dir = tempfile::tempdir().expect("create Pi test directory");
            let agent_dir = dir.path().join("agent");
            Self::set(agent_dir, Some(dir))
        }

        pub(crate) fn at(agent_dir: &Path) -> Self {
            Self::set(agent_dir.to_path_buf(), None)
        }

        fn set(agent_dir: PathBuf, dir: Option<tempfile::TempDir>) -> Self {
            let previous = super::TEST_AGENT_DIR
                .lock()
                .expect("lock Pi test directory")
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
                .expect("lock Pi test directory") = self.previous.take();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use serial_test::serial;

    fn provider() -> Value {
        json!({
            "name": "Example",
            "baseUrl": "https://api.example.com/v1",
            "api": "openai-completions",
            "apiKey": "secret",
            "models": [{"id": "example-model"}]
        })
    }

    #[test]
    fn usage_api_key_resolves_pi_environment_references() {
        let env = |name: &str| match name {
            "KEY" => Some("sk-env".to_string()),
            "PART" => Some("abc".to_string()),
            "EMPTY" => Some(String::new()),
            _ => None,
        };
        let resolve = |value: &str| resolve_usage_api_key_with(value, env);

        assert_eq!(resolve("sk-literal"), "sk-literal");
        assert_eq!(resolve("$KEY"), "sk-env");
        assert_eq!(resolve("${KEY}"), "sk-env");
        assert_eq!(resolve("pre-${PART}-$PART.x"), "pre-abc-abc.x");
        assert_eq!(resolve("a$$b$!c"), "a$b!c");
        assert_eq!(resolve("cost$5 ${1X} ${open"), "cost$5 ${1X} ${open");
        // Unset or empty variables leave the value unresolved, as in Pi.
        assert_eq!(resolve("$MISSING"), "");
        assert_eq!(resolve("${EMPTY}"), "");
        assert_eq!(resolve("$KEY-$MISSING"), "");
        // Commands are Pi's to run, never sent as the key.
        assert_eq!(resolve("!security find-generic-password -w"), "");
        assert_eq!(resolve(""), "");
    }

    #[test]
    fn provider_node_accepts_unknown_native_fields() {
        let mut value = provider();
        value["sdkOption"] = json!({"timeout": 30});
        value["models"][0]["compat"] = json!({"supportsDeveloperRole": true});
        validate_provider_node("cc-switch-example", &value).expect("valid provider");
    }

    #[test]
    fn provider_node_ownership_depends_on_models_json_membership() {
        let mut oauth = provider();
        oauth["oauth"] = json!("anthropic");
        validate_provider_node("cc-switch-example", &oauth)
            .expect("an explicit models.json node stays manageable");
        validate_provider_node("anthropic", &json!({}))
            .expect("a built-in provider key may be explicitly configured");
        assert!(validate_provider_node("", &json!({})).is_err());
        assert!(validate_provider_node("anthropic", &json!("invalid")).is_err());
    }

    #[test]
    fn relative_agent_directory_is_rejected() {
        let error = resolve_pi_agent_dir(
            None,
            Some("relative/pi-agent".into()),
            PathBuf::from("default"),
        )
        .expect_err("relative Pi directory must be rejected");
        assert!(error.to_string().contains("absolute directory"));
    }

    #[test]
    fn settings_directory_precedes_the_environment() {
        let temp = tempfile::tempdir().expect("tempdir");
        let settings_dir = temp.path().join("settings-agent");
        let env_dir = temp.path().join("env-agent");

        assert_eq!(
            resolve_pi_agent_dir(
                Some(settings_dir.clone()),
                Some(env_dir.into_os_string()),
                temp.path().join("default-agent"),
            )
            .expect("resolve Pi directory"),
            settings_dir
        );
    }

    #[test]
    #[serial]
    fn auth_provider_ids_skip_blank_and_null_entries_without_keeping_credentials() {
        let _agent = test_support::TestAgentDir::new();
        let path = get_pi_auth_path().expect("auth path");
        fs::create_dir_all(path.parent().expect("agent directory"))
            .expect("create agent directory");
        fs::write(
            &path,
            r#"{
                "deepseek": {"type":"api_key","key":"sk-secret"},
                "": {"key":"sk-empty-id"},
                "   ": {"key":"sk-blank-id"},
                "placeholder": null,
                "future-provider": {"oauth":{"access_token":"secret-token"}}
            }"#,
        )
        .expect("write auth");

        assert_eq!(
            read_pi_auth_provider_ids()
                .expect("read provider ids")
                .into_iter()
                .collect::<Vec<_>>(),
            vec!["deepseek", "future-provider"]
        );

        fs::remove_file(path).expect("remove auth");
        assert!(read_pi_auth_provider_ids()
            .expect("missing auth is empty")
            .is_empty());
    }

    #[test]
    #[serial]
    fn auth_provider_ids_accept_a_utf8_bom() {
        let _agent = test_support::TestAgentDir::new();
        let path = get_pi_auth_path().expect("auth path");
        fs::create_dir_all(path.parent().expect("agent directory"))
            .expect("create agent directory");
        fs::write(&path, "\u{feff}{\"deepseek\":{\"type\":\"api_key\"}}").expect("write auth");

        assert!(read_pi_auth_provider_ids()
            .expect("read provider ids")
            .contains("deepseek"));
    }

    #[test]
    #[serial]
    fn invalid_auth_error_does_not_include_credential_text() {
        let _agent = test_support::TestAgentDir::new();
        let path = get_pi_auth_path().expect("auth path");
        fs::create_dir_all(path.parent().expect("agent directory"))
            .expect("create agent directory");
        fs::write(&path, r#"{"deepseek":{"key":"sk-do-not-leak":}}"#).expect("write invalid auth");

        let error = read_pi_auth_provider_ids().expect_err("invalid auth must fail");
        assert!(error
            .to_string()
            .contains("Pi auth must be a valid JSON object"));
        assert!(!error.to_string().contains("sk-do-not-leak"));
    }

    #[test]
    #[serial]
    fn duplicate_provider_key_is_validation_not_a_write_conflict() {
        let _agent = test_support::TestAgentDir::new();
        insert_pi_provider("duplicate", &provider()).expect("insert provider");
        let mut replacement = provider();
        replacement["name"] = json!("Other");

        let error = insert_pi_provider("duplicate", &replacement)
            .expect_err("duplicate provider key must be rejected");
        assert!(matches!(error, AppError::InvalidInput(_)));
    }

    #[cfg(unix)]
    #[test]
    #[serial]
    fn newly_created_models_file_and_agent_directory_are_private() {
        use std::os::unix::fs::PermissionsExt;

        let _agent = test_support::TestAgentDir::new();
        insert_pi_provider("cc-switch-private", &provider()).expect("write private models file");

        let path = get_pi_models_path().expect("models path");
        let file_mode = fs::metadata(&path)
            .expect("models metadata")
            .permissions()
            .mode()
            & 0o777;
        let directory_mode = fs::metadata(path.parent().expect("agent directory"))
            .expect("agent directory metadata")
            .permissions()
            .mode()
            & 0o777;

        assert_eq!(file_mode, 0o600);
        assert_eq!(directory_mode, 0o700);
    }

    #[test]
    #[serial]
    fn stale_models_revision_does_not_overwrite_an_external_edit() {
        let _agent = test_support::TestAgentDir::new();
        let path = get_pi_models_path().expect("models path");
        ensure_private_agent_parent(&path).expect("create agent directory");
        fs::write(&path, r#"{"providers":{"external":{"models":[]}}}"#)
            .expect("write initial models");
        let (_, stale_revision) =
            read_models_document_with_revision(&path).expect("read models revision");

        let external = r#"{"providers":{"external":{"models":[]},"pi-added":{"models":[]}}}"#;
        fs::write(&path, external).expect("edit models externally");

        let replacement = json!({"providers": {"cc-switch": provider()}});
        let error = write_models_document(&path, &replacement, &stale_revision)
            .expect_err("stale write must fail");
        assert!(matches!(error, AppError::Conflict(_)));
        assert_eq!(
            fs::read_to_string(path).expect("read external models"),
            external
        );
    }

    fn read_settings_document() -> Value {
        let path = get_pi_settings_path().expect("settings path");
        serde_json::from_str(&fs::read_to_string(path).expect("read settings"))
            .expect("settings must be JSON")
    }

    #[test]
    #[serial]
    fn set_pi_native_default_creates_a_private_settings_file_when_missing() {
        let _agent = test_support::TestAgentDir::new();

        set_pi_native_default("cc-switch-test", "model-a").expect("create settings");

        assert_eq!(
            read_settings_document(),
            json!({"defaultProvider": "cc-switch-test", "defaultModel": "model-a"})
        );
        let defaults = read_pi_native_defaults().expect("read defaults");
        assert_eq!(defaults.default_provider.as_deref(), Some("cc-switch-test"));
        assert_eq!(defaults.default_model.as_deref(), Some("model-a"));

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let path = get_pi_settings_path().expect("settings path");
            assert_eq!(
                fs::metadata(&path)
                    .expect("settings metadata")
                    .permissions()
                    .mode()
                    & 0o777,
                0o600
            );
            assert_eq!(
                fs::metadata(path.parent().expect("agent directory"))
                    .expect("agent directory metadata")
                    .permissions()
                    .mode()
                    & 0o777,
                0o700
            );
        }
    }

    #[test]
    #[serial]
    fn set_pi_native_default_preserves_every_other_key() {
        let _agent = test_support::TestAgentDir::new();
        let path = get_pi_settings_path().expect("settings path");
        ensure_private_agent_parent(&path).expect("create agent directory");
        // JSONC input, as written by Pi: comments and unquoted keys must parse.
        fs::write(
            &path,
            r#"{
  // Pi keeps its own settings here
  theme: "dark",
  "sessionDir": "/tmp/pi-sessions",
  defaultProvider: "anthropic",
  defaultModel: "claude-opus-4-6",
  nested: { "keep": [1, 2, 3] },
}"#,
        )
        .expect("write settings");

        set_pi_native_default("cc-switch-test", "model-b").expect("override default");

        assert_eq!(
            read_settings_document(),
            json!({
                "theme": "dark",
                "sessionDir": "/tmp/pi-sessions",
                "defaultProvider": "cc-switch-test",
                "defaultModel": "model-b",
                "nested": { "keep": [1, 2, 3] },
            })
        );
    }

    #[test]
    #[serial]
    fn set_pi_native_default_is_a_no_op_when_the_default_already_matches() {
        let _agent = test_support::TestAgentDir::new();
        let path = get_pi_settings_path().expect("settings path");
        ensure_private_agent_parent(&path).expect("create agent directory");
        // Deliberately not pretty-printed: a rewrite would change the bytes.
        let original =
            r#"{"defaultProvider":"cc-switch-test","defaultModel":"model-a","theme":"dark"}"#;
        fs::write(&path, original).expect("write settings");

        set_pi_native_default("cc-switch-test", "model-a").expect("matching default");

        assert_eq!(fs::read_to_string(&path).expect("read settings"), original);

        set_pi_native_default("cc-switch-test", "model-b").expect("changed default");
        assert_ne!(fs::read_to_string(&path).expect("read settings"), original);
    }

    #[test]
    #[serial]
    fn stale_settings_revision_does_not_overwrite_an_external_edit() {
        let _agent = test_support::TestAgentDir::new();
        let path = get_pi_settings_path().expect("settings path");
        ensure_private_agent_parent(&path).expect("create agent directory");
        fs::write(
            &path,
            r#"{"defaultProvider":"anthropic","defaultModel":"claude-opus-4-6"}"#,
        )
        .expect("write initial settings");
        let (mut document, stale_revision) =
            read_settings_document_with_revision(&path).expect("read settings revision");
        document["defaultProvider"] = json!("cc-switch-test");
        document["defaultModel"] = json!("model-a");

        // Pi rewrote its own settings after CC Switch read them.
        let external = r#"{"defaultProvider":"openai","defaultModel":"gpt","theme":"light"}"#;
        fs::write(&path, external).expect("edit settings externally");

        let error = write_settings_document(&path, &document, &stale_revision)
            .expect_err("stale write must fail");
        assert!(matches!(error, AppError::Conflict(_)));
        assert_eq!(
            fs::read_to_string(&path).expect("read external settings"),
            external
        );
    }

    #[test]
    #[serial]
    fn settings_created_by_pi_after_a_missing_read_are_not_overwritten() {
        let _agent = test_support::TestAgentDir::new();
        let path = get_pi_settings_path().expect("settings path");
        let (mut document, missing_revision) =
            read_settings_document_with_revision(&path).expect("read missing settings");
        assert_eq!(missing_revision, MISSING_REVISION);
        document["defaultProvider"] = json!("cc-switch-test");
        document["defaultModel"] = json!("model-a");

        ensure_private_agent_parent(&path).expect("create agent directory");
        let external = r#"{"theme":"dark"}"#;
        fs::write(&path, external).expect("Pi creates its settings");

        let error = write_settings_document(&path, &document, &missing_revision)
            .expect_err("a file created in the meantime must not be replaced");
        assert!(matches!(error, AppError::Conflict(_)));
        assert_eq!(
            fs::read_to_string(&path).expect("read external settings"),
            external
        );
    }

    #[test]
    #[serial]
    fn set_pi_native_default_rejects_invalid_input_and_a_non_object_root() {
        let _agent = test_support::TestAgentDir::new();
        assert!(matches!(
            set_pi_native_default("  ", "model-a"),
            Err(AppError::InvalidInput(_))
        ));
        assert!(matches!(
            set_pi_native_default("cc-switch-test", ""),
            Err(AppError::InvalidInput(_))
        ));
        assert!(!get_pi_settings_path().expect("settings path").exists());

        let path = get_pi_settings_path().expect("settings path");
        ensure_private_agent_parent(&path).expect("create agent directory");
        fs::write(&path, r#"[1, 2]"#).expect("write settings");
        assert!(matches!(
            set_pi_native_default("cc-switch-test", "model-a"),
            Err(AppError::Config(_))
        ));
        assert_eq!(
            fs::read_to_string(&path).expect("read settings"),
            r#"[1, 2]"#
        );
    }
}
