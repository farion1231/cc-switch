//! JoyCode Desktop reads this registry on change. Card IDs namespace its custom routes.
use std::{
    collections::HashSet,
    fs,
    path::{Path, PathBuf},
};

use indexmap::IndexMap;
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use serde_json::{json, Map, Value};
use url::Url;

use crate::{app_config::AppType, config, error::AppError, provider::Provider};

const PREFIX: &str = "cc-switch-";
const MAX_BYTES: usize = 1024 * 1024;

pub fn config_dir() -> PathBuf {
    crate::settings::get_override_dir(&AppType::JoyCode)
        .or_else(|| {
            std::env::var_os("JOYCODE_HOME")
                .filter(|p| !p.is_empty())
                .map(PathBuf::from)
        })
        .unwrap_or_else(|| config::get_home_dir().join(".joycode"))
}

pub fn registry_path() -> PathBuf {
    config_dir().join("model-providers.json")
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum Protocol {
    Responses,
    OpenaiChat,
    Anthropic,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Card {
    protocol: Protocol,
    request_url: Url,
    api_key: String,
    models: Vec<String>,
}

impl Card {
    pub fn parse(provider: &Provider) -> Result<Self, AppError> {
        let card = Self::deserialize(&provider.settings_config).map_err(|_| {
            AppError::InvalidInput("Invalid JoyCode URL, API key, protocol or model list".into())
        })?;
        let url = &card.request_url;
        let endpoint = url.path().trim_start_matches('/');
        if !matches!(url.scheme(), "http" | "https")
            || url.host().is_none()
            || !url.username().is_empty()
            || url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
            || endpoint.is_empty()
            || endpoint.len() > 1024
            || !valid_relative_endpoint(endpoint)
            || url.origin().ascii_serialization().len() > 2048
        {
            return Err(AppError::InvalidInput("JoyCode requires a full HTTP(S) request URL with a path, without credentials, query or fragment".into()));
        }
        let key = format!("{PREFIX}{}", provider.id);
        if provider.id.is_empty()
            || key.encode_utf16().count() > 128
            || provider.name.trim().is_empty()
            || provider.name.encode_utf16().count() > 256
            || card.api_key.trim().is_empty()
            || card.api_key.encode_utf16().count() > 4096
        {
            return Err(AppError::InvalidInput(
                "Invalid JoyCode provider ID, name or API key".into(),
            ));
        }
        let mut seen = HashSet::new();
        if card.models.is_empty()
            || card.models.iter().any(|m| {
                m.trim().is_empty()
                    || m.trim() != m
                    || model_id(&key, m).encode_utf16().count() > 256
                    || !seen.insert(m)
            })
        {
            return Err(AppError::InvalidInput(
                "JoyCode needs distinct, non-empty model IDs within the 256-character route limit"
                    .into(),
            ));
        }
        Ok(card)
    }

    pub fn publish(self, provider: &Provider) -> Result<(), AppError> {
        let path = registry_path();
        let mut registry = Registry::read(&path)?;
        registry.set(provider, self)?;
        registry.save(&path)
    }
}

// JoyCode resolves an endpoint relative to the provider origin and decodes each path segment.
fn valid_relative_endpoint(endpoint: &str) -> bool {
    if endpoint.is_empty() || endpoint.starts_with('/') || endpoint.contains(['\\', '?', '#']) {
        return false;
    }
    if let Some((scheme, _)) = endpoint.split_once(':') {
        if scheme.starts_with(|c: char| c.is_ascii_alphabetic())
            && scheme
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"+.-".contains(&b))
        {
            return false;
        }
    }
    let mut bytes = endpoint.bytes();
    let mut decoded = Vec::with_capacity(endpoint.len());
    while let Some(byte) = bytes.next() {
        if byte == b'%' {
            let mut hex = || bytes.next().and_then(|b| char::from(b).to_digit(16));
            let (Some(high), Some(low)) = (hex(), hex()) else {
                return false;
            };
            decoded.push((high * 16 + low) as u8);
        } else {
            decoded.push(byte);
        }
    }
    std::str::from_utf8(&decoded).is_ok()
        && !endpoint.split('/').any(|segment| {
            matches!(
                segment.to_ascii_lowercase().replace("%2e", ".").as_str(),
                "." | ".."
            )
        })
}

fn model_id(key: &str, upstream: &str) -> String {
    format!("custom/{key}/{upstream}")
}

#[derive(Serialize, Deserialize)]
struct RegistryFile<P, M> {
    version: u32,
    providers: IndexMap<String, P>,
    models: Vec<M>,
    #[serde(flatten)]
    extra: Map<String, Value>,
}

type Registry = RegistryFile<Value, Value>;

impl<P: DeserializeOwned, M: DeserializeOwned> RegistryFile<P, M> {
    fn read(path: &Path) -> Result<Self, AppError> {
        match fs::symlink_metadata(path) {
            Ok(meta) if !meta.is_file() || meta.len() > MAX_BYTES as u64 => {
                return Err(AppError::Config(
                    "JoyCode requires a regular registry file of at most 1 MiB".into(),
                ));
            }
            Ok(_) => {}
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                return Ok(Self {
                    version: 1,
                    providers: IndexMap::new(),
                    models: vec![],
                    extra: Map::new(),
                });
            }
            Err(err) => return Err(AppError::io(path, err)),
        };
        let data = fs::read(path).map_err(|e| AppError::io(path, e))?;
        let registry: Self = serde_json::from_slice(&data).map_err(|e| AppError::json(path, e))?;
        if registry.version != 1 {
            return Err(AppError::Config(
                "Unsupported JoyCode registry version".into(),
            ));
        }
        Ok(registry)
    }
}

impl Registry {
    fn save(&self, path: &Path) -> Result<(), AppError> {
        let data =
            serde_json::to_vec_pretty(self).map_err(|source| AppError::JsonSerialize { source })?;
        if data.len() > MAX_BYTES {
            return Err(AppError::Config(
                "JoyCode model-providers.json exceeds 1 MiB".into(),
            ));
        }
        config::atomic_write_private(path, &data)
    }

    fn set(&mut self, provider: &Provider, card: Card) -> Result<(), AppError> {
        let key = format!("{PREFIX}{}", provider.id);
        if self.providers.contains_key(&key) && !self.models.iter().any(|m| owns_model(m, &key)) {
            return Err(AppError::Conflict(format!(
                "Existing JoyCode provider {key} has no CC Switch models"
            )));
        }
        let node = self
            .providers
            .entry(key.clone())
            .or_insert_with(|| json!({}));
        let fields = node
            .as_object_mut()
            .ok_or_else(|| AppError::Config("Invalid JoyCode provider record".into()))?;
        fields.insert("name".into(), json!(provider.name));
        fields.insert(
            "base_url".into(),
            json!(card.request_url.origin().ascii_serialization()),
        );
        fields.insert("api_key".into(), json!(card.api_key));

        let desired: HashSet<_> = card.models.iter().map(|m| model_id(&key, m)).collect();
        let mut written = HashSet::new();
        let endpoint = card.request_url.path().trim_start_matches('/');
        for model in &mut self.models {
            if let Some(id) = model["id"].as_str().filter(|id| desired.contains(*id)) {
                if !owns_model(model, &key) || !written.insert(id.to_owned()) {
                    return Err(AppError::Conflict(format!(
                        "JoyCode model ID already in use: {id}"
                    )));
                }
                // Keep native enablement, capabilities, description and custom label on edits.
                model["protocol"] = json!(card.protocol);
                model["endpoint"] = json!(endpoint);
            }
        }
        self.models.retain(|m| {
            !owns_model(m, &key) || m["id"].as_str().is_some_and(|id| desired.contains(id))
        });
        for upstream in card.models {
            let id = model_id(&key, &upstream);
            if !written.contains(&id) {
                self.models.push(json!({
                    "id": id, "provider": key, "model": upstream, "label": upstream,
                    "protocol": card.protocol, "endpoint": endpoint, "enabled": true,
                    "capabilities": {"input_modalities": ["text"]}
                }));
            }
        }
        Ok(())
    }
}

fn owns_model(model: &Value, key: &str) -> bool {
    model["provider"] == key
        && model["model"]
            .as_str()
            .is_some_and(|m| model["id"] == model_id(key, m))
}

pub fn live_ids() -> Result<HashSet<String>, AppError> {
    let registry = Registry::read(&registry_path())?;
    Ok(registry
        .models
        .iter()
        .filter_map(|m| {
            let key = m["provider"].as_str()?;
            let id = key.strip_prefix(PREFIX)?;
            (registry.providers.contains_key(key) && owns_model(m, key)).then(|| id.to_owned())
        })
        .collect())
}

#[derive(Deserialize, Serialize)]
struct ModelRoute {
    id: String,
    model: String,
    label: String,
    protocol: Protocol,
    #[serde(skip_serializing)]
    endpoint: String,
}

#[derive(Deserialize)]
struct ConfiguredModel {
    #[serde(flatten)]
    route: ModelRoute,
    provider: String,
    enabled: Option<bool>,
}

#[derive(Deserialize)]
struct CatalogModel {
    #[serde(flatten)]
    route: ModelRoute,
    catalog_id: String,
}

#[derive(Deserialize)]
struct NativeProvider {
    name: String,
    base_url: Url,
    #[serde(default)]
    catalog_models: Vec<CatalogModel>,
    #[serde(default)]
    enabled_models: Vec<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct NativeModel {
    #[serde(flatten)]
    route: ModelRoute,
    provider_name: String,
    enabled: bool,
    #[serde(skip)]
    request_url: Url,
}

impl NativeProvider {
    fn model(&self, route: ModelRoute, enabled: bool) -> Result<NativeModel, AppError> {
        let invalid = || {
            AppError::Config(format!(
                "Invalid JoyCode request URL for model {}",
                route.id
            ))
        };
        let mut base = self.base_url.clone();
        if !matches!(base.scheme(), "https" | "http")
            || !base.username().is_empty()
            || base.password().is_some()
            || base.query().is_some()
            || base.fragment().is_some()
            || !valid_relative_endpoint(&route.endpoint)
        {
            return Err(invalid());
        }
        if !base.path().ends_with('/') {
            base.path_segments_mut().map_err(|_| invalid())?.push("");
        }
        let request_url = base.join(&route.endpoint).map_err(|_| invalid())?;
        if request_url.origin() != base.origin() || !request_url.path().starts_with(base.path()) {
            return Err(invalid());
        }
        Ok(NativeModel {
            route,
            provider_name: self.name.clone(),
            enabled,
            request_url,
        })
    }
}

pub(crate) fn native_models(saved_cards: &HashSet<String>) -> Result<Vec<NativeModel>, AppError> {
    let registry = RegistryFile::<NativeProvider, ConfiguredModel>::read(&registry_path())?;
    let mut result = Vec::new();
    let mut seen = HashSet::new();
    for item in registry.models {
        let route = item.route;
        seen.insert(route.id.clone());
        if item
            .provider
            .strip_prefix(PREFIX)
            .is_some_and(|id| saved_cards.contains(id))
            && route.id == model_id(&item.provider, &route.model)
        {
            continue;
        }
        let provider = registry.providers.get(&item.provider).ok_or_else(|| {
            AppError::Config(format!("Missing JoyCode provider for model {}", route.id))
        })?;
        result.push(provider.model(route, item.enabled.unwrap_or(true))?);
    }
    // JoyCode publishes selected catalog entries in enabled_models order. Explicit routes take precedence.
    for (_, mut provider) in registry.providers {
        let mut catalog: IndexMap<_, _> = std::mem::take(&mut provider.catalog_models)
            .into_iter()
            .map(|item| (item.catalog_id, item.route))
            .collect();
        for id in &provider.enabled_models {
            if let Some(route) = catalog.swap_remove(id) {
                if seen.insert(route.id.clone()) {
                    result.push(provider.model(route, true)?);
                }
            }
        }
    }
    Ok(result)
}

impl NativeModel {
    pub(crate) fn probe_url(models: Vec<Self>, id: &str) -> Result<Url, AppError> {
        models
            .into_iter()
            .find(|m| m.route.id == id)
            .map(|m| m.request_url)
            .ok_or_else(|| AppError::InvalidInput(format!("JoyCode model {id} no longer exists")))
    }
}

pub fn read_registry() -> Result<Value, AppError> {
    serde_json::to_value(Registry::read(&registry_path())?)
        .map_err(|source| AppError::JsonSerialize { source })
}

pub fn remove(id: &str) -> Result<(), AppError> {
    let path = registry_path();
    let mut registry = Registry::read(&path)?;
    let key = format!("{PREFIX}{id}");
    if !registry.providers.contains_key(&key)
        || !registry.models.iter().any(|m| owns_model(m, &key))
    {
        return Ok(());
    }
    if registry
        .models
        .iter()
        .any(|m| m["provider"] == key && !owns_model(m, &key))
    {
        return Err(AppError::Conflict(
            "A JoyCode model added outside CC Switch still uses this provider".into(),
        ));
    }
    registry.models.retain(|m| !owns_model(m, &key));
    registry.providers.shift_remove(&key);
    registry.save(&path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        database::Database,
        services::ProviderService,
        store::AppState,
        test_support::{EnvVars, TestHome},
    };
    use std::sync::Arc;

    #[test]
    #[serial_test::serial]
    fn joycode_native_models_keep_registry_identity_enablement_and_catalog_order() {
        let home = TestHome::new();
        let _env = EnvVars::new().set("JOYCODE_HOME", home.path());
        let mut registry: Value =
            serde_json::from_str(include_str!("../../tests/config/joycodeRegistry.json")).unwrap();
        let provider = &mut registry["providers"]["preset"];
        *provider = json!({"base_url":"https://example.test/v1/", "name":"Preset", "api_key":"fixture",
            "enabled_models":["missing","b","a","collision"]});
        let route = |id: &str| {
            json!({"catalog_id":id,"id":format!("preset/{id}"),"label":id,
            "model":"same-upstream","protocol":"responses","endpoint":"responses","capabilities":{"input_modalities":["text"]}})
        };
        provider["catalog_models"] = json!([
            route("a"),
            route("b"),
            route("unselected"),
            route("collision")
        ]);
        registry["models"]
            .as_array_mut()
            .unwrap()
            .push(json!({"id":"preset/collision",
            "label":"Native", "model":"same-upstream", "provider":"preset","protocol":"anthropic",
            "endpoint":"messages", "enabled":false,"capabilities":{"input_modalities":["text"]}}));
        fs::write(registry_path(), registry.to_string()).unwrap();
        let models = native_models(&HashSet::from(["sample".to_owned()])).unwrap();
        assert_eq!(
            models
                .iter()
                .map(|m| m.route.id.as_str())
                .collect::<Vec<_>>(),
            ["preset/collision", "preset/b", "preset/a"]
        );
        assert!(!models[0].enabled);
        assert_eq!(
            models[0].request_url.as_str(),
            "https://example.test/v1/messages"
        );
        assert!(models[1].enabled);
        assert_eq!(
            models[1].request_url.as_str(),
            "https://example.test/v1/responses"
        );
        // A registry from another CC Switch installation has no matching local card.
        assert_eq!(native_models(&HashSet::new()).unwrap().len(), 5);
        for endpoint in [
            "../elsewhere",
            "%2e%2e/elsewhere",
            "//example.test/x",
            "https://elsewhere.test/x",
        ] {
            registry["models"][2]["endpoint"] = json!(endpoint);
            fs::write(registry_path(), registry.to_string()).unwrap();
            assert!(native_models(&HashSet::new()).is_err());
        }
    }

    #[test]
    #[serial_test::serial]
    fn joycode_provider_lifecycle_preserves_native_entries() {
        let home = TestHome::new();
        let _env = EnvVars::new().set("JOYCODE_HOME", home.path().join("joycode"));
        let path = registry_path();
        assert_eq!(path, home.path().join("joycode/model-providers.json"));
        let state = AppState::new(Arc::new(Database::memory().unwrap()));
        let app = AppType::JoyCode;
        let mut card = Provider::with_id(
            "sample".into(),
            "Sample".into(),
            json!({
                "protocol": "responses", "requestUrl": "https://api.example.test/v1/responses",
                "apiKey": "fixture-key", "models": ["alpha", "beta"]
            }),
            None,
        );
        ProviderService::add(&state, app.clone(), card.clone(), false).unwrap();
        assert!(!path.exists());
        ProviderService::switch(&state, app.clone(), &card.id).unwrap();
        let mut registry = read_registry().unwrap();
        let expected: Value =
            serde_json::from_str(include_str!("../../tests/config/joycodeRegistry.json")).unwrap();
        assert_eq!(registry, expected);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                fs::metadata(&path).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
        let mut foreign = registry["models"][0].clone();
        foreign["id"] = json!("native-model");
        foreign["provider"] = json!("native");
        registry["providers"]["native"] = json!({"name":"Native","api_key":"native-key","base_url":"https://native.example.test"});
        registry["models"]
            .as_array_mut()
            .unwrap()
            .push(foreign.clone());
        registry["models"][0]["enabled"] = json!(false);
        registry["models"][0]["capabilities"]["context_window"] = json!(32768);
        fs::write(&path, registry.to_string()).unwrap();

        for (protocol, endpoint) in [
            ("openai_chat", "v1/chat/completions"),
            ("anthropic", "v1/messages"),
        ] {
            card.settings_config["protocol"] = json!(protocol);
            card.settings_config["requestUrl"] =
                json!(format!("https://other.example.test/{endpoint}"));
            card.settings_config["models"] = json!(["alpha", "gamma"]);
            ProviderService::update(&state, app.clone(), None, card.clone()).unwrap();
            let live = read_registry().unwrap();
            assert_eq!(live["models"][0]["enabled"], false);
            assert_eq!(live["models"][0]["capabilities"]["context_window"], 32768);
            assert_eq!(live["models"][0]["protocol"], protocol);
            assert_eq!(live["models"][0]["endpoint"], endpoint);
            assert_eq!(live["models"][1], foreign);
            assert_eq!(live["models"][2]["model"], "gamma");
            assert_eq!(live["models"].as_array().unwrap().len(), 3);
        }
        let before = read_registry().unwrap();
        let mut conflicting = before.clone();
        conflicting["models"][1]["id"] = json!("custom/cc-switch-sample/collision");
        fs::write(&path, conflicting.to_string()).unwrap();
        let mut edit = card.clone();
        edit.settings_config["models"] = json!(["collision"]);
        assert!(ProviderService::update(&state, app.clone(), None, edit).is_err());
        assert_eq!(
            state
                .db
                .get_provider_by_id(&card.id, &app)
                .unwrap()
                .unwrap()
                .settings_config,
            card.settings_config
        );
        assert_eq!(read_registry().unwrap(), conflicting);
        fs::write(&path, before.to_string()).unwrap();
        let mut sibling = card.clone();
        sibling.id = "sibling".into();
        ProviderService::add(&state, app.clone(), sibling.clone(), true).unwrap();
        assert_eq!(live_ids().unwrap().len(), 2);
        ProviderService::delete(&state, app.clone(), &sibling.id).unwrap();
        assert_eq!(read_registry().unwrap(), before);
        ProviderService::remove_from_live_config(&state, app.clone(), &card.id).unwrap();
        assert_eq!(read_registry().unwrap()["models"], json!([foreign]));
        assert!(ProviderService::list(&state, app.clone())
            .unwrap()
            .contains_key(&card.id));
        let broken = r#"{"version":2,"providers":{},"models":[]}"#;
        fs::write(&path, broken).unwrap();
        card.id = "another".into();
        assert!(ProviderService::add(&state, app.clone(), card.clone(), true).is_err());
        assert!(state
            .db
            .get_provider_by_id(&card.id, &app)
            .unwrap()
            .is_none());
        assert_eq!(fs::read_to_string(path).unwrap(), broken);
    }
}
