use super::{PluginActionOutcome, PluginEntry, PluginMarketplace};
use crate::error::AppError;
use indexmap::IndexMap;
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::{
    collections::HashSet,
    fs,
    path::{Path, PathBuf},
    sync::Mutex,
};

static WRITE_LOCK: Mutex<()> = Mutex::new(());

fn plugins_dir() -> PathBuf {
    crate::joycode_config::config_dir().join("plugins")
}

fn read_json<T: DeserializeOwned + Default>(path: &Path) -> Result<T, String> {
    match fs::read(path) {
        Ok(bytes) => {
            serde_json::from_slice(&bytes).map_err(|_| format!("Invalid {}", path.display()))
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(T::default()),
        Err(error) => Err(AppError::io(path, error).to_string()),
    }
}

fn write_json(path: &Path, value: &impl Serialize) -> Result<(), String> {
    let bytes = serde_json::to_vec_pretty(value).map_err(|e| e.to_string())?;
    crate::config::atomic_write(path, &bytes).map_err(|e| e.to_string())
}

fn string(value: Option<&Value>) -> Option<String> {
    value
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(str::to_owned)
}

fn manifest_details(
    install_path: &Path,
) -> (
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
) {
    let info = super::read_manifest_any(
        install_path,
        &[".codex-plugin", ".claude-plugin", ".joycode-plugin", ""],
    );
    let version = [
        "plugin.json",
        ".codex-plugin/plugin.json",
        ".claude-plugin/plugin.json",
    ]
    .iter()
    .find_map(|name| fs::read(install_path.join(name)).ok())
    .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
    .and_then(|value| string(value.get("version")));
    (info.display_name, info.description, info.category, version)
}

#[derive(Default, Deserialize, Serialize)]
struct InstalledRegistry {
    plugins: IndexMap<String, Value>,
    #[serde(flatten)]
    fields: Map<String, Value>,
}

fn installed_registry() -> Result<InstalledRegistry, String> {
    read_json(&plugins_dir().join("installed_plugins.json"))
}

fn enabled_map() -> Result<IndexMap<String, Value>, String> {
    read_json(&plugins_dir().join("enabled_plugins.json"))
}

fn entry(id: &str, install_path: Option<&Path>, enabled: bool) -> PluginEntry {
    let (name, marketplace) = id
        .split_once('@')
        .map_or((id, ""), |(name, market)| (name, market));
    let (display_name, description, category, version) = install_path
        .map(manifest_details)
        .unwrap_or((None, None, None, None));
    PluginEntry {
        id: id.to_owned(),
        name: name.to_owned(),
        marketplace: marketplace.to_owned(),
        display_name,
        version,
        description,
        category,
        installed: install_path.is_some(),
        enabled,
        scope: install_path.map(|_| "user".to_owned()),
        project_path: None,
        manageable: true,
        removable: true,
        installable: true,
        installed_id: None,
        catalog_id: None,
        install_path: install_path.map(|path| path.to_string_lossy().into_owned()),
        updated_at: None,
    }
}

pub(super) fn list_installed() -> Result<Vec<PluginEntry>, String> {
    let enabled = enabled_map()?;
    let mut entries = Vec::new();
    for (id, value) in installed_registry()?.plugins {
        let path = value
            .as_array()
            .and_then(|items| items.first())
            .and_then(|item| string(item.get("install_path")))
            .map(PathBuf::from);
        entries.push(entry(
            &id,
            path.as_deref(),
            enabled.get(&id).and_then(Value::as_bool).unwrap_or(true),
        ));
    }
    entries.sort_by(|a, b| {
        a.display_name
            .as_deref()
            .unwrap_or(&a.name)
            .cmp(b.display_name.as_deref().unwrap_or(&b.name))
    });
    Ok(entries)
}

struct Marketplace {
    name: String,
    location: PathBuf,
    manifest: Value,
}

fn read_marketplace(name: &str, location: PathBuf) -> Option<Marketplace> {
    let manifest = [
        ".agents/plugins/marketplace.json",
        ".claude-plugin/marketplace.json",
        ".codex-plugin/marketplace.json",
        "marketplace.json",
    ]
    .iter()
    .find_map(|relative| fs::read(location.join(relative)).ok())
    .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())?;
    Some(Marketplace {
        name: name.to_owned(),
        location,
        manifest,
    })
}

fn marketplaces() -> Result<Vec<Marketplace>, String> {
    let mut result = Vec::new();
    for (name, value) in read_json::<Value>(&plugins_dir().join("known_marketplaces.json"))?
        .as_object()
        .cloned()
        .unwrap_or_default()
    {
        if let Some(location) = string(value.get("install_location")) {
            if let Some(market) = read_marketplace(&name, PathBuf::from(location)) {
                result.push(market);
            }
        }
    }
    let built_in = crate::joycode_config::config_dir().join("cli-public-marketplace");
    if let Some(market) = read_marketplace("joycode-curated", built_in) {
        if !result.iter().any(|m| m.name == market.name) {
            result.push(market);
        }
    }
    Ok(result)
}

fn source_path(market: &Marketplace, source: &Value) -> Option<PathBuf> {
    let raw = match source {
        Value::String(path) => path,
        Value::Object(value) if value.get("source").and_then(Value::as_str) == Some("local") => {
            value.get("path")?.as_str()?
        }
        _ => return None,
    };
    let candidate = market.location.join(raw);
    let root = market.location.canonicalize().ok()?;
    let path = candidate.canonicalize().ok()?;
    (path.starts_with(&root) && path.is_dir()).then_some(path)
}

fn catalog_entry(market: &Marketplace, value: &Value) -> Option<PluginEntry> {
    let name = string(value.get("name"))?;
    let id = format!("{name}@{}", market.name);
    let source = value.get("source")?;
    let policy = value
        .get("policy")
        .and_then(|p| p.get("installation"))
        .and_then(Value::as_str);
    if matches!(policy, Some("NOT_AVAILABLE" | "UNAVAILABLE")) {
        return None;
    }
    let path = source_path(market, source);
    let mut entry = entry(&id, None, false);
    entry.installable = path.is_some();
    if let Some(path) = path {
        let (display_name, description, category, version) = manifest_details(&path);
        entry.display_name = display_name;
        entry.description = description;
        entry.category = category;
        entry.version = version;
    } else {
        entry.description = string(value.get("description"));
        entry.category = string(value.get("category"));
    }
    Some(entry)
}

pub(super) fn list_catalog() -> Result<Vec<PluginEntry>, String> {
    let installed = installed_registry()?.plugins;
    let mut entries = Vec::new();
    for market in marketplaces()? {
        for plugin in market
            .manifest
            .get("plugins")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            if let Some(mut item) = catalog_entry(&market, plugin) {
                if installed.contains_key(&item.id) {
                    item.installable = false;
                }
                entries.push(item);
            }
        }
    }
    entries.sort_by(|a, b| {
        a.name
            .cmp(&b.name)
            .then_with(|| a.marketplace.cmp(&b.marketplace))
    });
    Ok(entries)
}

pub(super) fn list_marketplaces() -> Vec<PluginMarketplace> {
    marketplaces()
        .unwrap_or_default()
        .into_iter()
        .map(|market| PluginMarketplace {
            name: market.name,
            source: string(
                market
                    .manifest
                    .get("metadata")
                    .and_then(|m| m.get("sourceRepository")),
            ),
            location: Some(market.location.to_string_lossy().into_owned()),
            removable: false,
        })
        .collect()
}

fn copy_tree(
    root: &Path,
    source: &Path,
    target: &Path,
    ancestors: &mut HashSet<PathBuf>,
) -> Result<(), String> {
    if !ancestors.insert(source.to_path_buf()) {
        return Err(format!(
            "Cyclic plugin directory link: {}",
            source.display()
        ));
    }
    fs::create_dir_all(target).map_err(|e| e.to_string())?;
    for entry in fs::read_dir(source).map_err(|e| e.to_string())? {
        let entry = entry.map_err(|e| e.to_string())?;
        let name = entry.file_name();
        if name == ".git" {
            continue;
        }
        let from = entry.path().canonicalize().map_err(|e| e.to_string())?;
        if !from.starts_with(root) {
            return Err(format!(
                "Plugin entry points outside its source: {}",
                entry.path().display()
            ));
        }
        let to = target.join(name);
        if from.is_dir() {
            copy_tree(root, &from, &to, ancestors)?;
        } else {
            fs::copy(&from, &to).map_err(|e| e.to_string())?;
        }
    }
    ancestors.remove(source);
    Ok(())
}

pub(super) fn set_enabled(id: &str, enabled: bool) -> Result<bool, String> {
    let _guard = WRITE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    if !installed_registry()?.plugins.contains_key(id) {
        return Err(format!("JoyCode plugin {id} is not installed"));
    }
    let mut map = enabled_map()?;
    if map.get(id).and_then(Value::as_bool) == Some(enabled) {
        return Ok(false);
    }
    map.insert(id.to_owned(), json!(enabled));
    write_json(&plugins_dir().join("enabled_plugins.json"), &map)?;
    Ok(true)
}

pub(super) fn install(id: &str) -> Result<PluginActionOutcome, String> {
    install_from_marketplace(id, false)
}

pub(super) fn update(id: &str) -> Result<PluginActionOutcome, String> {
    install_from_marketplace(id, true)
}

fn install_from_marketplace(
    id: &str,
    require_installed: bool,
) -> Result<PluginActionOutcome, String> {
    let _guard = WRITE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let (name, market_name) = id.split_once('@').ok_or("Invalid plugin id")?;
    let market = marketplaces()?
        .into_iter()
        .find(|m| m.name == market_name)
        .ok_or("Unknown JoyCode marketplace")?;
    let plugin = market
        .manifest
        .get("plugins")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .find(|p| p.get("name").and_then(Value::as_str) == Some(name))
        .ok_or("Unknown JoyCode plugin")?;
    let source = source_path(
        &market,
        plugin.get("source").ok_or("Plugin has no local source")?,
    )
    .ok_or("This JoyCode plugin source is not available locally")?;
    let target = plugins_dir()
        .join("cache")
        .join(market_name)
        .join(name)
        .join("latest");
    let parent = target.parent().ok_or("Invalid plugin cache path")?;
    fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    let staging = tempfile::tempdir_in(parent).map_err(|e| e.to_string())?;
    copy_tree(&source, &source, staging.path(), &mut HashSet::new())?;
    let mut registry = installed_registry()?;
    let is_new = !registry.plugins.contains_key(id);
    if require_installed && is_new {
        return Err("JoyCode plugin is not installed".into());
    }
    let previous_flags = is_new
        .then(enabled_map)
        .transpose()?
        .filter(|flags| flags.get(id) != Some(&Value::Bool(true)));
    let backup = parent.join(format!(".backup-{}", std::process::id()));
    if backup.exists() {
        fs::remove_dir_all(&backup).map_err(|e| e.to_string())?;
    }
    if target.exists() {
        fs::rename(&target, &backup).map_err(|e| e.to_string())?;
    }
    if let Err(error) = fs::rename(staging.path(), &target) {
        if backup.exists() {
            let _ = fs::rename(&backup, &target);
        }
        return Err(error.to_string());
    }
    let now = chrono::Utc::now().to_rfc3339();
    let path = plugins_dir().join("installed_plugins.json");
    registry.fields.entry("version").or_insert_with(|| json!(1));
    registry.plugins.insert(
        id.to_owned(),
        json!([{
            "scope": "user", "install_path": target, "version": "latest",
            "installed_at": now, "last_updated": now
        }]),
    );
    let publish = || {
        let Some(previous) = previous_flags else {
            return write_json(&path, &registry);
        };
        let enabled_path = plugins_dir().join("enabled_plugins.json");
        let mut enabled = previous.clone();
        enabled.insert(id.to_owned(), Value::Bool(true));
        write_json(&enabled_path, &enabled)?;
        write_json(&path, &registry).or_else(|error| {
            write_json(&enabled_path, &previous).map_err(|restore| {
                format!("{error}; restoring plugin settings failed: {restore}")
            })?;
            Err(error)
        })
    };
    if let Err(error) = publish() {
        fs::rename(&target, staging.path()).map_err(|e| format!("{error}; {e}"))?;
        if backup.exists() {
            fs::rename(&backup, &target).map_err(|e| format!("{error}; {e}"))?;
        }
        return Err(error);
    }
    if backup.exists() {
        fs::remove_dir_all(backup).map_err(|e| e.to_string())?;
    }
    Ok(PluginActionOutcome {
        changed: true,
        ..Default::default()
    })
}

fn cache_path(id: &str, record: &Value) -> Option<PathBuf> {
    let (_name, market) = id.split_once('@')?;
    let path = PathBuf::from(string(Some(
        record.as_array()?.first()?.get("install_path")?,
    ))?);
    let root = plugins_dir()
        .join("cache")
        .join(market)
        .canonicalize()
        .ok()?;
    let path = path.canonicalize().ok()?;
    if !path.starts_with(&root) {
        return None;
    }
    if path.file_name().and_then(|name| name.to_str()) == Some("latest") {
        return path
            .parent()
            .filter(|parent| parent.starts_with(root))
            .map(Path::to_path_buf);
    }
    Some(path)
}

pub(super) fn uninstall(id: &str) -> Result<PluginActionOutcome, String> {
    let _guard = WRITE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut registry = installed_registry()?;
    let record = registry
        .plugins
        .shift_remove(id)
        .ok_or("JoyCode plugin is not installed")?;
    let remove_path = cache_path(id, &record);
    let mut enabled = enabled_map()?;
    write_json(&plugins_dir().join("installed_plugins.json"), &registry)?;
    if enabled.shift_remove(id).is_some() {
        write_json(&plugins_dir().join("enabled_plugins.json"), &enabled)?;
    }
    if let Some(path) = remove_path {
        fs::remove_dir_all(path).map_err(|e| e.to_string())?;
    }
    Ok(PluginActionOutcome {
        changed: true,
        ..Default::default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{EnvVars, TestHome};

    fn create_marketplace(home: &Path) -> PathBuf {
        let marketplace = home.join("cli-public-marketplace");
        let source = marketplace.join("plugins/demo");
        fs::create_dir_all(source.join(".codex-plugin")).unwrap();
        fs::write(
            source.join(".codex-plugin/plugin.json"),
            r#"{"name":"demo","version":"1.0.0","description":"Demo plugin"}"#,
        )
        .unwrap();
        fs::create_dir_all(marketplace.join(".agents/plugins")).unwrap();
        fs::write(marketplace.join(".agents/plugins/marketplace.json"), serde_json::to_string(&json!({
            "name":"joycode-curated", "plugins":[{"name":"demo","source":{"source":"local","path":"./plugins/demo"}}]
        })).unwrap()).unwrap();
        source
    }

    #[test]
    #[serial_test::serial]
    fn joycode_plugins_install_toggle_update_and_uninstall_from_local_marketplace() {
        let home = TestHome::new();
        let _env = EnvVars::new().set("JOYCODE_HOME", home.path());
        let source = create_marketplace(home.path());
        let catalog = list_catalog().unwrap();
        assert_eq!(catalog.len(), 1);
        assert_eq!(
            (catalog[0].id.as_str(), catalog[0].installable),
            ("demo@joycode-curated", true)
        );
        assert_eq!(catalog[0].version.as_deref(), Some("1.0.0"));
        assert!(list_installed().unwrap().is_empty());

        assert!(install("demo@joycode-curated").unwrap().changed);
        let installed = list_installed().unwrap();
        assert_eq!(installed.len(), 1);
        assert_eq!(installed[0].description.as_deref(), Some("Demo plugin"));
        assert!(installed[0].enabled);
        assert!(set_enabled("demo@joycode-curated", false).unwrap());
        assert!(!list_installed().unwrap()[0].enabled);
        fs::write(
            source.join(".codex-plugin/plugin.json"),
            r#"{"name":"demo","version":"2.0.0"}"#,
        )
        .unwrap();
        assert!(update("demo@joycode-curated").unwrap().changed);
        assert_eq!(
            list_installed().unwrap()[0].version.as_deref(),
            Some("2.0.0")
        );
        assert!(!list_installed().unwrap()[0].enabled);
        install("demo@joycode-curated").unwrap();
        assert!(!list_installed().unwrap()[0].enabled);
        set_enabled("demo@joycode-curated", true).unwrap();
        update("demo@joycode-curated").unwrap();
        assert!(list_installed().unwrap()[0].enabled);
        let enabled_file = plugins_dir().join("enabled_plugins.json");
        fs::remove_file(&enabled_file).unwrap();
        update("demo@joycode-curated").unwrap();
        assert!(list_installed().unwrap()[0].enabled);
        assert!(!enabled_file.exists());

        assert!(uninstall("demo@joycode-curated").unwrap().changed);
        assert!(list_installed().unwrap().is_empty());
        assert!(!plugins_dir().join("cache/joycode-curated/demo").exists());
        assert!(!enabled_map().unwrap().contains_key("demo@joycode-curated"));
        assert!(update("demo@joycode-curated").is_err());
        assert!(list_installed().unwrap().is_empty());
    }

    #[test]
    #[serial_test::serial]
    fn invalid_installed_registry_preserves_cached_plugin_and_user_files() {
        let home = TestHome::new();
        let _env = EnvVars::new().set("JOYCODE_HOME", home.path());
        let source = create_marketplace(home.path());
        let id = "demo@joycode-curated";
        let registry = plugins_dir().join("installed_plugins.json");
        let enabled = plugins_dir().join("enabled_plugins.json");
        let cached = plugins_dir().join("cache/joycode-curated/demo/latest/payload");
        let other = json!([{"scope":"project","futureField":42}]);
        fs::create_dir_all(plugins_dir()).unwrap();
        write_json(
            &registry,
            &json!({"plugins":{"other@market":other}, "owner":"fixture"}),
        )
        .unwrap();
        fs::write(source.join("payload"), "installed").unwrap();
        install(id).unwrap();
        let valid: Value = read_json(&registry).unwrap();
        assert_eq!(valid["owner"], "fixture");
        assert_eq!(valid["plugins"]["other@market"], other);
        set_enabled(id, false).unwrap();
        let before = fs::read(&enabled).unwrap();
        fs::write(source.join("payload"), "new version").unwrap();

        for raw in [
            "[{}]",
            "null",
            "{}",
            r#"{"version":1}"#,
            r#"{"plugins":[]}"#,
            r#"{"plugins":null}"#,
            "{",
        ] {
            fs::write(&registry, raw).unwrap();
            for action in [install, update, uninstall] {
                let error = action(id).unwrap_err();
                assert!(error.contains("installed_plugins.json"), "{error}");
                assert_eq!(fs::read(&registry).unwrap(), raw.as_bytes());
                assert_eq!(fs::read(&cached).unwrap(), b"installed");
                assert_eq!(fs::read(&enabled).unwrap(), before);
            }
            assert!(list_installed().is_err());
        }
        write_json(&registry, &valid).unwrap();
        update(id).unwrap();
        assert_eq!(fs::read(&cached).unwrap(), b"new version");
        assert_eq!(fs::read(&enabled).unwrap(), before);
    }

    #[cfg(unix)]
    #[test]
    #[serial_test::serial]
    fn joycode_plugin_update_follows_only_links_within_its_source() {
        use std::os::unix::fs::symlink;

        let home = TestHome::new();
        let _env = EnvVars::new().set("JOYCODE_HOME", home.path());
        let source = create_marketplace(home.path());
        let assets = source.join("assets");
        fs::create_dir(&assets).unwrap();
        fs::write(assets.join("label"), "original").unwrap();
        symlink("assets", source.join("alias")).unwrap();
        symlink("assets/label", source.join("label")).unwrap();
        let id = "demo@joycode-curated";
        install(id).unwrap();
        set_enabled(id, false).unwrap();

        let cache = plugins_dir().join("cache/joycode-curated/demo");
        let installed = cache.join("latest");
        assert_eq!(
            fs::read(installed.join("alias/label")).unwrap(),
            b"original"
        );
        assert_eq!(fs::read(installed.join("label")).unwrap(), b"original");

        fs::write(assets.join("label"), "updated").unwrap();
        let other = home.path().join("other");
        fs::create_dir(&other).unwrap();
        fs::write(other.join("fixture"), "fixture").unwrap();
        let link = assets.join("link");
        let records = installed_registry().unwrap().plugins;
        for target in [
            other.join("fixture"),
            other.clone(),
            source.clone(),
            other.join("missing"),
        ] {
            symlink(target, &link).unwrap();
            assert!(update(id).is_err());
            assert_eq!(installed_registry().unwrap().plugins, records);
            assert_eq!(enabled_map().unwrap()[id], false);
            assert_eq!(
                fs::read(installed.join("assets/label")).unwrap(),
                b"original"
            );
            assert_eq!(fs::read_dir(&cache).unwrap().count(), 1);
            fs::remove_file(&link).unwrap();
        }
    }
}
