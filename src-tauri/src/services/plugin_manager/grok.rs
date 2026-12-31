//! Grok Build：`grok plugin list|install|uninstall|enable|disable|update` 和
//! `grok plugin marketplace list|add|remove|update`（实测 grok 1.0.70）。
//!
//! - 插件按名字识别，不是 `name@marketplace`。
//! - `plugin list --json` 不带启停状态。状态在 `<GROK_HOME>/config.toml` 的
//!   `[plugins] enabled / disabled` 两个数组里（CLI 的 enable / disable 只改它们），
//!   装好的插件默认启用。
//! - 安装必须带 `--trust`；`marketplace add` 不认 `--json`，成败只看退出码。
//! - 同时扫描 Grok Build Desktop（原 Cursor）的 Agent Plugins 目录（`~/.cursor/plugins/`）：
//!   `local/<name>`、`cache/<marketplace>/<plugin>/<version>` 与 `marketplaces/<name>`，
//!   与 CLI 结果合并并在纯桌面端环境免去 `PLUGIN_CLI_NOT_INSTALLED` 报错。

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use crate::services::copy_staging;
use serde_json::Value;

use super::{
    is_name_segment, read_manifest_any, resolve_cli_path, run_action, run_cli, run_json, str_field,
    PluginActionOutcome, PluginApp, PluginEntry, PluginListing, PluginMarketplace,
    CLI_NOT_INSTALLED, LIST_TIMEOUT, NETWORK_TIMEOUT, TOGGLE_TIMEOUT,
};

/// 插件清单可能放的位置：Grok 自己的、Cursor/Desktop 兼容的、Claude Code 兼容的、插件根目录。
const MANIFEST_DIRS: [&str; 4] = [".grok-plugin", ".cursor-plugin", ".claude-plugin", ""];

const MARKETPLACE_MANIFEST_PATHS: [&str; 2] = [
    ".cursor-plugin/marketplace.json",
    ".claude-plugin/marketplace.json",
];

pub(super) const DESKTOP_LOCAL_PREFIX: &str = "desktop-local:";
pub(super) const DESKTOP_CACHE_PREFIX: &str = "desktop-cache:";

const MANAGED_MARKER_FILE: &str = ".cc-switch-managed.json";
const MANAGED_SOURCE_GROK_CLI: &str = "grok-cli";

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct ManagedDesktopMirrorMarker {
    source: String,
    plugin_id: String,
    source_path: String,
    version: Option<String>,
}

pub(super) fn read_config_text() -> String {
    std::fs::read_to_string(crate::grok_config::get_grok_config_path()).unwrap_or_default()
}

fn plugin_list(config: &toml::Table, key: &str) -> Vec<String> {
    config
        .get("plugins")
        .and_then(|plugins| plugins.get(key))
        .and_then(toml::Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(|item| item.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

/// 数组里的一项是插件名，或 `<scope>/<hash>/<name>` 形式的完整 id。
fn names_plugin(item: &str, name: &str) -> bool {
    item == name || item.rsplit_once('/').is_some_and(|(_, last)| last == name)
}

/// 没被 `disabled` 点名，或被 `enabled` 强制打开。配置读不了时按默认（启用）算。
pub(super) fn is_enabled(config_text: &str, name: &str) -> bool {
    let Ok(config) = config_text.parse::<toml::Table>() else {
        return true;
    };
    let listed = |key: &str| {
        plugin_list(&config, key)
            .iter()
            .any(|item| names_plugin(item, name))
    };
    !listed("disabled") || listed("enabled")
}

fn parse_entry(item: &Value, config_text: &str, wsl_root: Option<&Path>) -> Option<PluginEntry> {
    let name = str_field(item, "name")?;
    let installed = str_field(item, "status").as_deref() == Some("installed");
    let path = installed.then(|| str_field(item, "path")).flatten();
    let manifest = path
        .as_deref()
        .and_then(|p| resolve_cli_path(p, wsl_root))
        .map(|p| read_manifest_any(&p, &MANIFEST_DIRS))
        .unwrap_or_default();
    Some(PluginEntry {
        id: name.clone(),
        marketplace: str_field(item, "marketplace").unwrap_or_default(),
        display_name: manifest.display_name,
        version: str_field(item, "version"),
        description: str_field(item, "description").or(manifest.description),
        category: manifest.category,
        installed,
        enabled: installed && is_enabled(config_text, &name),
        scope: None,
        project_path: None,
        manageable: true,
        removable: true,
        installable: true,
        installed_id: None,
        catalog_id: None,
        install_path: path,
        updated_at: None,
        name,
    })
}

/// `plugin list --json [--available]`：一个数组，每项的 `status` 是 `installed` 或 `available`。
pub(super) fn parse_listing(
    value: &Value,
    config_text: &str,
    wsl_root: Option<&Path>,
) -> PluginListing {
    let entries: Vec<PluginEntry> = value
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter_map(|item| parse_entry(item, config_text, wsl_root))
                .collect()
        })
        .unwrap_or_default();
    let (installed, mut available): (Vec<_>, Vec<_>) =
        entries.into_iter().partition(|entry| entry.installed);
    available.retain(|a| !installed.iter().any(|i| i.id == a.id));
    PluginListing {
        installed,
        available,
    }
}

/// `plugin marketplace list --json`：`[{name, kind, source: {path | url | repo | git}}]`。
pub(super) fn parse_marketplaces(value: &Value) -> Vec<PluginMarketplace> {
    value
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter_map(|item| {
                    let name = str_field(item, "name")?;
                    let source_obj = item.get("source");
                    let source = source_obj.and_then(|s| {
                        s.as_str().map(str::to_string).or_else(|| {
                            ["url", "repo", "git", "path"]
                                .iter()
                                .find_map(|key| str_field(s, key))
                        })
                    });
                    Some(PluginMarketplace {
                        name,
                        location: source_obj.and_then(|s| str_field(s, "path")),
                        source,
                        removable: true,
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

/// `plugin update <name>` 每更新一项打印 `<id>: updated (<旧版本> -> <新版本>)`；版本都没变
/// 就算已是最新。看不出来时按有更新算。
pub(super) fn update_changed(stdout: &str) -> bool {
    let pairs: Vec<(String, String)> = stdout
        .lines()
        .filter_map(|line| {
            let inner = line.trim().strip_suffix(')')?;
            let inner = &inner[inner.rfind('(')? + 1..];
            let (from, to) = inner.split_once(" -> ")?;
            Some((from.trim().to_string(), to.trim().to_string()))
        })
        .collect();
    if pairs.is_empty() {
        let lower = stdout.to_ascii_lowercase();
        return !(lower.contains("up to date") || lower.contains("no update"));
    }
    pairs.iter().any(|(from, to)| from != to)
}

// ───────────────────────────── Desktop Agent Plugins (~/.cursor/plugins) ─────────────────────────────

pub(super) fn is_desktop_local_id(id: &str) -> Option<&str> {
    id.strip_prefix(DESKTOP_LOCAL_PREFIX)
        .filter(|name| is_name_segment(name))
}

pub(super) fn is_desktop_cache_id(id: &str) -> bool {
    id.starts_with(DESKTOP_CACHE_PREFIX)
}

pub(super) fn validate_installed_id(id: &str) -> Result<(), String> {
    if is_desktop_local_id(id).is_some() {
        return Ok(());
    }
    if let Some(rest) = id.strip_prefix(DESKTOP_CACHE_PREFIX) {
        if let Some((marketplace, plugin)) = rest.split_once('/') {
            if is_name_segment(marketplace) && is_name_segment(plugin) {
                return Ok(());
            }
        }
        return Err(format!("Invalid plugin id: {id}"));
    }
    if is_name_segment(id) {
        Ok(())
    } else {
        Err(format!("Invalid plugin id: {id}"))
    }
}

#[derive(Default)]
struct DesktopPluginManifest {
    name: Option<String>,
    display_name: Option<String>,
    version: Option<String>,
    description: Option<String>,
    category: Option<String>,
}

fn read_desktop_manifest(dir: &Path) -> DesktopPluginManifest {
    for manifest_dir in MANIFEST_DIRS {
        let path = if manifest_dir.is_empty() {
            dir.join("plugin.json")
        } else {
            dir.join(manifest_dir).join("plugin.json")
        };
        let Ok(raw) = std::fs::read_to_string(&path) else {
            continue;
        };
        let trimmed = raw.trim_start_matches('\u{feff}');
        let Ok(value) = serde_json::from_str::<Value>(trimmed) else {
            continue;
        };
        let interface = value.get("interface").cloned().unwrap_or(Value::Null);
        return DesktopPluginManifest {
            name: str_field(&value, "name"),
            display_name: str_field(&value, "displayName")
                .or_else(|| str_field(&interface, "displayName")),
            version: str_field(&value, "version"),
            description: str_field(&value, "description")
                .or_else(|| str_field(&interface, "shortDescription")),
            category: str_field(&value, "category").or_else(|| str_field(&interface, "category")),
        };
    }
    DesktopPluginManifest::default()
}

fn has_desktop_manifest(dir: &Path) -> bool {
    MANIFEST_DIRS.iter().any(|manifest_dir| {
        if manifest_dir.is_empty() {
            dir.join("plugin.json").is_file()
        } else {
            dir.join(manifest_dir).join("plugin.json").is_file()
        }
    })
}

fn is_safe_local_plugin_dir(local_root: &Path, candidate: &Path) -> bool {
    let Ok(meta) = candidate.symlink_metadata() else {
        return false;
    };
    if meta.file_type().is_symlink() {
        let Ok(canon_root) = local_root.canonicalize() else {
            return false;
        };
        let Ok(canon_target) = candidate.canonicalize() else {
            return false;
        };
        if !canon_target.starts_with(&canon_root) {
            return false;
        }
    }
    candidate.is_dir()
}

fn child_dirs(dir: &Path) -> Vec<(String, PathBuf)> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut dirs: Vec<(String, PathBuf)> = entries
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().to_string_lossy().to_string();
            if name.starts_with('.') {
                return None;
            }
            Some((name, entry.path()))
        })
        .collect();
    dirs.sort_by(|a, b| a.0.cmp(&b.0));
    dirs
}

pub(super) fn scan_desktop_installed_in(plugins_root: &Path) -> Vec<PluginEntry> {
    scan_desktop_installed_excluding(plugins_root, &HashSet::new())
}

fn scan_desktop_installed_excluding(
    plugins_root: &Path,
    cli_ids: &HashSet<String>,
) -> Vec<PluginEntry> {
    let mut out = Vec::new();

    let local_root = plugins_root.join("local");
    for (dir_name, path) in child_dirs(&local_root) {
        if !is_name_segment(&dir_name) || !is_safe_local_plugin_dir(&local_root, &path) {
            continue;
        }
        if cli_ids.contains(&dir_name) {
            continue;
        }
        let manifest = read_desktop_manifest(&path);
        let entry_name = manifest.name.unwrap_or_else(|| dir_name.clone());
        let display_name = manifest.display_name.filter(|d| d != &entry_name);
        out.push(PluginEntry {
            id: format!("{DESKTOP_LOCAL_PREFIX}{dir_name}"),
            name: entry_name,
            marketplace: "desktop-local".to_string(),
            display_name,
            version: manifest.version,
            description: manifest.description,
            category: manifest.category,
            installed: true,
            enabled: true,
            scope: None,
            project_path: None,
            manageable: false,
            removable: true,
            installable: false,
            installed_id: None,
            catalog_id: None,
            install_path: Some(path.to_string_lossy().to_string()),
            updated_at: None,
        });
    }

    let cache_root = plugins_root.join("cache");
    for (marketplace, market_path) in child_dirs(&cache_root) {
        if !is_name_segment(&marketplace) || !market_path.is_dir() {
            continue;
        }
        for (plugin_dir, plugin_path) in child_dirs(&market_path) {
            if !is_name_segment(&plugin_dir) || !plugin_path.is_dir() {
                continue;
            }
            let versions: Vec<(String, PathBuf)> = child_dirs(&plugin_path)
                .into_iter()
                .filter(|(_, version_path)| {
                    version_path.is_dir()
                        && (version_path.join(".cache-complete").is_file()
                            || has_desktop_manifest(version_path))
                })
                .collect();
            let Some((version_dir, version_path)) = versions.into_iter().last() else {
                continue;
            };
            let manifest = read_desktop_manifest(&version_path);
            let entry_name = manifest.name.unwrap_or_else(|| plugin_dir.clone());
            let display_name = manifest.display_name.filter(|d| d != &entry_name);
            out.push(PluginEntry {
                id: format!("{DESKTOP_CACHE_PREFIX}{marketplace}/{plugin_dir}"),
                name: entry_name,
                marketplace: marketplace.clone(),
                display_name,
                version: manifest.version.or(Some(version_dir)),
                description: manifest.description,
                category: manifest.category,
                installed: true,
                enabled: true,
                scope: None,
                project_path: None,
                manageable: false,
                removable: false,
                installable: false,
                installed_id: None,
                catalog_id: None,
                install_path: Some(version_path.to_string_lossy().to_string()),
                updated_at: None,
            });
        }
    }

    out.sort_by(|a, b| {
        a.name
            .to_lowercase()
            .cmp(&b.name.to_lowercase())
            .then_with(|| a.id.cmp(&b.id))
    });
    out
}

pub(super) fn scan_desktop_marketplaces_in(
    plugins_root: &Path,
) -> (Vec<PluginMarketplace>, Vec<PluginEntry>) {
    let mut marketplaces = Vec::new();
    let mut catalog = Vec::new();
    let markets_root = plugins_root.join("marketplaces");

    for (dir_name, market_path) in child_dirs(&markets_root) {
        if !is_name_segment(&dir_name) || !market_path.is_dir() {
            continue;
        }
        let value = MARKETPLACE_MANIFEST_PATHS.iter().find_map(|rel| {
            let text = std::fs::read_to_string(market_path.join(rel)).ok()?;
            serde_json::from_str::<Value>(text.trim_start_matches('\u{feff}')).ok()
        });
        let market_name = value
            .as_ref()
            .and_then(|v| str_field(v, "name"))
            .filter(|n| is_name_segment(n))
            .unwrap_or_else(|| dir_name.clone());

        marketplaces.push(PluginMarketplace {
            name: market_name.clone(),
            source: None,
            location: Some(market_path.to_string_lossy().to_string()),
            removable: false,
        });

        let Some(items) = value
            .as_ref()
            .and_then(|v| v.get("plugins"))
            .and_then(Value::as_array)
        else {
            continue;
        };

        for item in items {
            let Some(name) = str_field(item, "name").filter(|n| is_name_segment(n)) else {
                continue;
            };
            let display_name = str_field(item, "displayName").filter(|d| d != &name);
            catalog.push(PluginEntry {
                id: name.clone(),
                name,
                marketplace: market_name.clone(),
                display_name,
                version: str_field(item, "version"),
                description: str_field(item, "description"),
                category: str_field(item, "category"),
                installed: false,
                enabled: false,
                scope: None,
                project_path: None,
                manageable: false,
                removable: false,
                installable: false,
                installed_id: None,
                catalog_id: None,
                install_path: None,
                updated_at: None,
            });
        }
    }

    (marketplaces, catalog)
}

pub(super) fn remove_desktop_local_in(
    plugins_root: &Path,
    name: &str,
) -> Result<PluginActionOutcome, String> {
    if !is_name_segment(name) {
        return Err(format!("Invalid desktop plugin name: {name}"));
    }
    let local_root = plugins_root.join("local");
    let target = local_root.join(name);
    let meta = match target.symlink_metadata() {
        Ok(meta) => meta,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            return Ok(PluginActionOutcome {
                changed: false,
                ..Default::default()
            });
        }
        Err(err) => return Err(format!("Failed to inspect {}: {err}", target.display())),
    };

    if meta.file_type().is_symlink() {
        #[cfg(windows)]
        let res = std::fs::remove_dir(&target).or_else(|_| std::fs::remove_file(&target));
        #[cfg(not(windows))]
        let res = std::fs::remove_file(&target);
        res.map_err(|err| format!("Failed to remove {}: {err}", target.display()))?;
    } else if meta.is_dir() {
        let canon_root = local_root
            .canonicalize()
            .map_err(|err| format!("Failed to resolve {}: {err}", local_root.display()))?;
        let canon_target = target
            .canonicalize()
            .map_err(|err| format!("Failed to resolve {}: {err}", target.display()))?;
        if !canon_target.starts_with(&canon_root) || canon_target == canon_root {
            return Err(format!(
                "Refusing to remove path outside {}: {}",
                canon_root.display(),
                canon_target.display()
            ));
        }
        std::fs::remove_dir_all(&target)
            .map_err(|err| format!("Failed to remove {}: {err}", target.display()))?;
    } else {
        std::fs::remove_file(&target)
            .map_err(|err| format!("Failed to remove {}: {err}", target.display()))?;
    }

    Ok(PluginActionOutcome {
        changed: true,
        ..Default::default()
    })
}

fn read_managed_marker(dir: &Path) -> Option<ManagedDesktopMirrorMarker> {
    let marker_path = dir.join(MANAGED_MARKER_FILE);
    if !dir.symlink_metadata().ok()?.is_dir() || !marker_path.symlink_metadata().ok()?.is_file() {
        return None;
    }
    let text = std::fs::read_to_string(marker_path).ok()?;
    let marker = serde_json::from_str::<ManagedDesktopMirrorMarker>(&text).ok()?;
    (marker.source == MANAGED_SOURCE_GROK_CLI).then_some(marker)
}

fn copy_dir_no_git(src: &Path, dst: &Path) -> Result<(), String> {
    std::fs::create_dir_all(dst)
        .map_err(|err| format!("Failed to create directory {}: {err}", dst.display()))?;
    let entries = std::fs::read_dir(src)
        .map_err(|err| format!("Failed to read directory {}: {err}", src.display()))?;
    for entry in entries {
        let entry =
            entry.map_err(|err| format!("Failed to read entry in {}: {err}", src.display()))?;
        let name = entry.file_name();
        if name.to_string_lossy() == ".git" {
            continue;
        }
        let file_type = entry
            .file_type()
            .map_err(|err| format!("Failed to inspect {}: {err}", entry.path().display()))?;
        if file_type.is_symlink() {
            continue;
        }
        let target = dst.join(&name);
        if file_type.is_dir() {
            copy_dir_no_git(&entry.path(), &target)?;
        } else if file_type.is_file() {
            std::fs::copy(entry.path(), &target).map_err(|err| {
                format!(
                    "Failed to copy {} -> {}: {err}",
                    entry.path().display(),
                    target.display()
                )
            })?;
        }
    }
    Ok(())
}

fn ensure_desktop_manifest_compat(stage: &Path) -> Result<(), String> {
    let desktop_manifest_exists = [".cursor-plugin", ".claude-plugin", ""].iter().any(|dir| {
        if dir.is_empty() {
            stage.join("plugin.json").is_file()
        } else {
            stage.join(dir).join("plugin.json").is_file()
        }
    });
    if desktop_manifest_exists {
        return Ok(());
    }
    let grok_manifest = stage.join(".grok-plugin").join("plugin.json");
    if grok_manifest.is_file() {
        let cursor_dir = stage.join(".cursor-plugin");
        std::fs::create_dir_all(&cursor_dir)
            .map_err(|err| format!("Failed to create {}: {err}", cursor_dir.display()))?;
        std::fs::copy(&grok_manifest, cursor_dir.join("plugin.json")).map_err(|err| {
            format!(
                "Failed to copy manifest into {}: {err}",
                cursor_dir.display()
            )
        })?;
    }
    Ok(())
}

pub(super) fn mirror_cli_plugin_to_desktop_in(
    plugins_root: &Path,
    plugin_id: &str,
    source_dir: &Path,
    version: Option<&str>,
) -> Result<bool, String> {
    if !is_name_segment(plugin_id) {
        return Err(format!("Invalid desktop plugin name: {plugin_id}"));
    }
    if !source_dir.is_dir() {
        return Err(format!(
            "CLI plugin source directory missing: {}",
            source_dir.display()
        ));
    }

    let local_root = plugins_root.join("local");
    let dest = local_root.join(plugin_id);
    let manual = || {
        dest.symlink_metadata().is_ok()
            && read_managed_marker(&dest).is_none_or(|marker| marker.plugin_id != plugin_id)
    };
    if manual() {
        log::warn!(
            "Skipping Desktop plugin mirror for '{plugin_id}': {} already exists as a manual plugin",
            dest.display()
        );
        return Ok(false);
    }

    std::fs::create_dir_all(&local_root)
        .map_err(|err| format!("Failed to create {}: {err}", local_root.display()))?;

    // A CLI install path may itself be an alias for the Desktop plugin tree.
    // Creating a stage inside the source would make the copy include itself.
    let source = source_dir.canonicalize().map_err(|err| err.to_string())?;
    let local = local_root.canonicalize().map_err(|err| err.to_string())?;
    if local.starts_with(&source) || source.starts_with(local.join(plugin_id)) {
        return Err(format!(
            "Desktop plugin mirror overlaps its source: {}",
            source_dir.display()
        ));
    }
    let staging = copy_staging::create(&local_root)
        .map_err(|err| format!("Failed to stage Desktop plugin '{plugin_id}': {err}"))?;
    let stage = staging.path().join("new");

    copy_dir_no_git(source_dir, &stage)?;
    ensure_desktop_manifest_compat(&stage)?;

    let marker = ManagedDesktopMirrorMarker {
        source: MANAGED_SOURCE_GROK_CLI.to_string(),
        plugin_id: plugin_id.to_string(),
        source_path: source_dir.to_string_lossy().to_string(),
        version: version.map(str::to_string),
    };
    let marker_json = serde_json::to_vec_pretty(&marker)
        .map_err(|err| format!("Failed to serialize desktop mirror marker: {err}"))?;
    std::fs::write(stage.join(MANAGED_MARKER_FILE), marker_json).map_err(|err| {
        format!(
            "Failed to write {}: {err}",
            stage.join(MANAGED_MARKER_FILE).display()
        )
    })?;

    // A manual plugin may have appeared while the CLI tree was being copied.
    if manual() {
        return Ok(false);
    }
    copy_staging::replace(staging, &dest).map_err(|err| {
        format!(
            "Failed to place desktop plugin mirror {} -> {}: {err}",
            stage.display(),
            dest.display()
        )
    })?;
    Ok(true)
}

pub(super) fn remove_managed_desktop_mirror_in(
    plugins_root: &Path,
    plugin_id: &str,
) -> Result<bool, String> {
    if !is_name_segment(plugin_id) {
        return Err(format!("Invalid desktop plugin name: {plugin_id}"));
    }
    let dest = plugins_root.join("local").join(plugin_id);
    if read_managed_marker(&dest).is_none_or(|marker| marker.plugin_id != plugin_id) {
        return Ok(false);
    }
    remove_desktop_local_in(plugins_root, plugin_id).map(|outcome| outcome.changed)
}

pub(super) fn reconcile_desktop_mirrors_in(
    plugins_root: &Path,
    cli_entries: &[PluginEntry],
    wsl_root: Option<&Path>,
    force_refresh_id: Option<&str>,
) {
    let mut enabled_map: HashMap<String, (PathBuf, Option<String>)> = HashMap::new();
    for entry in cli_entries {
        if !(entry.installed && entry.enabled && is_name_segment(&entry.id)) {
            continue;
        }
        let Some(raw_path) = entry.install_path.as_deref() else {
            continue;
        };
        let Some(resolved) = resolve_cli_path(raw_path, wsl_root) else {
            continue;
        };
        if resolved.is_dir() {
            enabled_map.insert(entry.id.clone(), (resolved, entry.version.clone()));
        }
    }

    let local_root = plugins_root.join("local");
    copy_staging::cleanup(&local_root, |prefix, candidate| {
        let Some(plugin_id) = prefix
            .strip_prefix(".cc-switch-stage-")
            .filter(|id| is_name_segment(id))
        else {
            return false;
        };
        let is_empty =
            std::fs::read_dir(candidate).is_ok_and(|mut entries| entries.next().is_none());
        is_empty
            || read_managed_marker(candidate).is_some_and(|marker| marker.plugin_id == plugin_id)
            || enabled_map.get(plugin_id).is_some_and(|(source_dir, _)| {
                copy_staging::is_partial_copy_of(candidate, source_dir)
            })
    });
    for (dir_name, path) in child_dirs(&local_root) {
        let Some(marker) = read_managed_marker(&path) else {
            continue;
        };
        if dir_name == marker.plugin_id && !enabled_map.contains_key(&marker.plugin_id) {
            if let Err(err) = remove_managed_desktop_mirror_in(plugins_root, &dir_name) {
                log::warn!("Failed to remove stale Desktop plugin mirror '{dir_name}': {err}");
            }
        }
    }

    for (id, (source_dir, version)) in enabled_map {
        let dest = local_root.join(&id);
        let source_str = source_dir.to_string_lossy();
        let up_to_date = force_refresh_id != Some(id.as_str())
            && read_managed_marker(&dest).is_some_and(|marker| {
                marker.plugin_id == id
                    && marker.source_path == source_str
                    && marker.version == version
            })
            && has_desktop_manifest(&dest);
        if up_to_date {
            continue;
        }
        if let Err(err) =
            mirror_cli_plugin_to_desktop_in(plugins_root, &id, &source_dir, version.as_deref())
        {
            log::warn!("Failed to mirror Grok CLI plugin '{id}' to Desktop: {err}");
        }
    }
}

fn sync_desktop_mirrors_from_cli(force_refresh_id: Option<&str>) {
    if !desktop_present() {
        return;
    }
    let Ok(listing) = super::run_list(PluginApp::Grok, false) else {
        return;
    };
    let wsl_root = super::wsl_root_for_app(PluginApp::Grok);
    reconcile_desktop_mirrors_in(
        &crate::grok_desktop::cursor_plugins_dir(),
        &listing.installed,
        wsl_root.as_deref(),
        force_refresh_id,
    );
}

fn desktop_present() -> bool {
    crate::grok_desktop::is_desktop_detected()
}

fn merge_entries_by_id(primary: &mut Vec<PluginEntry>, extra: Vec<PluginEntry>) {
    let mut seen: HashSet<String> = primary.iter().map(|entry| entry.id.clone()).collect();
    for entry in extra {
        if seen.insert(entry.id.clone()) {
            primary.push(entry);
        }
    }
}

pub(super) fn list_installed() -> Result<Vec<PluginEntry>, String> {
    let plugins_root = crate::grok_desktop::cursor_plugins_dir();
    match super::run_list(PluginApp::Grok, false).map(|listing| listing.installed) {
        Ok(mut cli_entries) => {
            if desktop_present() {
                let cli_ids: HashSet<String> =
                    cli_entries.iter().map(|entry| entry.id.clone()).collect();
                let desktop_plugins = scan_desktop_installed_excluding(&plugins_root, &cli_ids);
                merge_entries_by_id(&mut cli_entries, desktop_plugins);
            }
            Ok(cli_entries)
        }
        Err(err) if err == CLI_NOT_INSTALLED && desktop_present() => {
            Ok(scan_desktop_installed_in(&plugins_root))
        }
        Err(err) => Err(err),
    }
}

pub(super) fn list_catalog() -> Result<Vec<PluginEntry>, String> {
    let (_, desktop_catalog) =
        scan_desktop_marketplaces_in(&crate::grok_desktop::cursor_plugins_dir());
    match super::run_list(PluginApp::Grok, true).map(super::catalog_from_listing) {
        Ok(mut cli_catalog) => {
            merge_entries_by_id(&mut cli_catalog, desktop_catalog);
            Ok(cli_catalog)
        }
        Err(err) if err == CLI_NOT_INSTALLED && desktop_present() => Ok(desktop_catalog),
        Err(err) => Err(err),
    }
}

pub(super) fn list_marketplaces() -> Result<Vec<PluginMarketplace>, String> {
    let (desktop_markets, _) =
        scan_desktop_marketplaces_in(&crate::grok_desktop::cursor_plugins_dir());
    match run_json(
        PluginApp::Grok,
        &["plugin", "marketplace", "list", "--json"],
        LIST_TIMEOUT,
    )
    .map(|value| parse_marketplaces(&value))
    {
        Ok(mut cli_markets) => {
            let mut seen: HashSet<String> = cli_markets
                .iter()
                .map(|market| market.name.clone())
                .collect();
            for market in desktop_markets {
                if seen.insert(market.name.clone()) {
                    cli_markets.push(market);
                }
            }
            Ok(cli_markets)
        }
        Err(err) if err == CLI_NOT_INSTALLED && desktop_present() => Ok(desktop_markets),
        Err(err) => Err(err),
    }
}

pub(super) fn install_plugin(id: &str) -> Result<PluginActionOutcome, String> {
    let outcome = run_action(
        PluginApp::Grok,
        &["plugin", "install", id, "--trust"],
        NETWORK_TIMEOUT,
    )?;
    sync_desktop_mirrors_from_cli(Some(id));
    Ok(outcome)
}

pub(super) fn uninstall_plugin(id: &str) -> Result<PluginActionOutcome, String> {
    if let Some(name) = is_desktop_local_id(id) {
        return remove_desktop_local_in(&crate::grok_desktop::cursor_plugins_dir(), name);
    }
    if is_desktop_cache_id(id) {
        return Err(
            "Desktop marketplace plugins must be uninstalled inside Grok Build Desktop".to_string(),
        );
    }
    let outcome = run_action(
        PluginApp::Grok,
        &["plugin", "uninstall", id, "--confirm"],
        TOGGLE_TIMEOUT,
    )?;
    if desktop_present() {
        if let Err(err) =
            remove_managed_desktop_mirror_in(&crate::grok_desktop::cursor_plugins_dir(), id)
        {
            log::warn!("Failed to remove Desktop mirror for Grok CLI plugin '{id}': {err}");
        }
    }
    Ok(outcome)
}

pub(super) fn set_plugin_enabled(id: &str, enabled: bool) -> Result<PluginActionOutcome, String> {
    if is_desktop_local_id(id).is_some() || is_desktop_cache_id(id) {
        return Err("Desktop agent plugins cannot be toggled via CLI".to_string());
    }
    let verb = if enabled { "enable" } else { "disable" };
    let outcome = run_action(PluginApp::Grok, &["plugin", verb, id], TOGGLE_TIMEOUT)?;
    if desktop_present() {
        if enabled {
            sync_desktop_mirrors_from_cli(Some(id));
        } else if let Err(err) =
            remove_managed_desktop_mirror_in(&crate::grok_desktop::cursor_plugins_dir(), id)
        {
            log::warn!("Failed to remove Desktop mirror for disabled plugin '{id}': {err}");
        }
    }
    Ok(outcome)
}

pub(super) fn update_plugin(id: &str) -> Result<PluginActionOutcome, String> {
    if is_desktop_local_id(id).is_some() {
        return Ok(PluginActionOutcome {
            changed: false,
            ..Default::default()
        });
    }
    if is_desktop_cache_id(id) {
        return Err(
            "Desktop marketplace plugins are updated inside Grok Build Desktop".to_string(),
        );
    }
    let out = run_cli(PluginApp::Grok, &["plugin", "update", id], NETWORK_TIMEOUT)?;
    if !out.success {
        return Err(super::failure_detail(&out));
    }
    sync_desktop_mirrors_from_cli(Some(id));
    Ok(PluginActionOutcome {
        changed: update_changed(&out.stdout),
        ..Default::default()
    })
}

pub(super) fn remove_marketplace(name: &str) -> Result<PluginActionOutcome, String> {
    let outcome = run_action(
        PluginApp::Grok,
        &["plugin", "marketplace", "remove", name],
        TOGGLE_TIMEOUT,
    )?;
    sync_desktop_mirrors_from_cli(None);
    Ok(outcome)
}

pub(super) fn refresh_marketplaces() -> Result<PluginActionOutcome, String> {
    let markets = list_marketplaces()?;
    let cli_markets: Vec<PluginMarketplace> = markets.into_iter().filter(|m| m.removable).collect();
    if cli_markets.is_empty() {
        if desktop_present() {
            return Ok(PluginActionOutcome {
                changed: true,
                ..Default::default()
            });
        }
        return Ok(PluginActionOutcome {
            changed: false,
            ..Default::default()
        });
    }
    let failures: Vec<String> = cli_markets
        .iter()
        .filter_map(|market| {
            run_action(
                PluginApp::Grok,
                &["plugin", "marketplace", "update", &market.name],
                NETWORK_TIMEOUT,
            )
            .err()
            .map(|e| format!("{}: {e}", market.name))
        })
        .collect();
    if failures.is_empty() {
        Ok(PluginActionOutcome {
            changed: true,
            ..Default::default()
        })
    } else {
        Err(failures.join("\n"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// 实测 `grok plugin list --json --available` 的输出（字段原样）。
    fn listing_fixture(path: &str) -> Value {
        json!([
            {
                "status": "installed",
                "name": "hello",
                "repo_key": "c--mkt-plugins-hello-0bb4609f",
                "version": "0.1.0",
                "path": path,
                "source": "C:\\mkt\\plugins\\hello",
                "marketplace": "mkt"
            },
            {
                "status": "available",
                "name": "other",
                "version": "0.2.0",
                "description": "Says hello",
                "marketplace": "mkt",
                "skill_count": 1,
                "has_hooks": false,
                "has_agents": false,
                "has_mcp": false
            }
        ])
    }

    #[test]
    fn listing_reads_status_manifest_and_config_toggle() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join(".claude-plugin")).unwrap();
        std::fs::write(
            dir.path().join(".claude-plugin/plugin.json"),
            r#"{"name":"hello","description":"Says hello from manifest"}"#,
        )
        .unwrap();
        let value = listing_fixture(&dir.path().to_string_lossy());

        let listing = parse_listing(&value, "", None);
        assert_eq!(listing.installed.len(), 1);
        let hello = &listing.installed[0];
        assert_eq!(hello.id, "hello");
        assert_eq!(hello.marketplace, "mkt");
        assert!(hello.installed && hello.enabled && hello.removable);
        assert_eq!(
            hello.description.as_deref(),
            Some("Says hello from manifest")
        );
        assert_eq!(listing.available.len(), 1);
        assert_eq!(listing.available[0].id, "other");
        assert!(!listing.available[0].installed);
        assert_eq!(
            listing.available[0].description.as_deref(),
            Some("Says hello")
        );

        // CLI 停用后写的就是这个样子
        let disabled = "[plugins]\nenabled = []\ndisabled = [\"hello\"]\n";
        assert!(!parse_listing(&value, disabled, None).installed[0].enabled);
    }

    #[test]
    fn toggle_state_matches_names_and_full_ids() {
        assert!(is_enabled("", "a"));
        assert!(is_enabled("not [valid", "a"));
        assert!(!is_enabled("[plugins]\ndisabled = [\"a\"]", "a"));
        assert!(!is_enabled(
            "[plugins]\ndisabled = [\"user/a1b2c3d4/a\"]",
            "a"
        ));
        assert!(is_enabled("[plugins]\ndisabled = [\"user/x/ab\"]", "a"));
        assert!(is_enabled(
            "[plugins]\ndisabled = [\"a\"]\nenabled = [\"a\"]",
            "a"
        ));
    }

    #[test]
    fn marketplaces_read_local_and_git_sources() {
        let value = json!([
            { "name": "mkt", "kind": "local", "source": { "path": "C:\\mkt" } },
            { "name": "team", "kind": "git", "source": { "url": "https://x/y.git" } }
        ]);
        let markets = parse_marketplaces(&value);
        assert_eq!(markets.len(), 2);
        assert_eq!(markets[0].source.as_deref(), Some("C:\\mkt"));
        assert_eq!(markets[0].location.as_deref(), Some("C:\\mkt"));
        assert_eq!(markets[1].source.as_deref(), Some("https://x/y.git"));
        assert!(markets.iter().all(|m| m.removable));
    }

    #[test]
    fn update_output_tells_whether_anything_changed() {
        // 实测输出
        assert!(!update_changed(
            "c--mkt-plugins-hello-0bb4609f: updated (0.1.0 -> 0.1.0)\n"
        ));
        assert!(update_changed("x: updated (0.1.0 -> 0.2.0)\n"));
        assert!(!update_changed("All plugins are up to date.\n"));
        assert!(update_changed("Updated hello\n"));
    }

    #[test]
    fn listing_reads_manifest_from_wsl_linux_path() {
        let fake_wsl = tempfile::tempdir().unwrap();
        let plugin_dir = fake_wsl.path().join("home/me/.grok/plugins/hello");
        std::fs::create_dir_all(plugin_dir.join(".grok-plugin")).unwrap();
        std::fs::write(
            plugin_dir.join(".grok-plugin/plugin.json"),
            r#"{"name":"hello","description":"From WSL Grok"}"#,
        )
        .unwrap();
        let value = listing_fixture("/home/me/.grok/plugins/hello");
        let listing = parse_listing(&value, "", Some(fake_wsl.path()));
        assert_eq!(
            listing.installed[0].description.as_deref(),
            Some("From WSL Grok")
        );
    }

    #[test]
    fn desktop_local_and_cache_plugins_are_scanned_with_manifests() {
        let root = tempfile::tempdir().unwrap();
        let local_plugin = root.path().join("local/my-local/.cursor-plugin");
        std::fs::create_dir_all(&local_plugin).unwrap();
        std::fs::write(
            local_plugin.join("plugin.json"),
            "\u{feff}{\"name\":\"my-local\",\"displayName\":\"My Local Plugin\",\"version\":\"0.5.0\",\"description\":\"Local helper\"}",
        )
        .unwrap();
        std::fs::create_dir_all(root.path().join("local/.hidden")).unwrap();
        std::fs::write(
            root.path().join("local/.hidden/plugin.json"),
            r#"{"name":"hidden"}"#,
        )
        .unwrap();

        for ver in ["1.0.0", "1.2.0"] {
            let ver_dir = root
                .path()
                .join(format!("cache/official/code-review/{ver}/.cursor-plugin"));
            std::fs::create_dir_all(&ver_dir).unwrap();
            std::fs::write(
                root.path()
                    .join(format!("cache/official/code-review/{ver}/.cache-complete")),
                "",
            )
            .unwrap();
            std::fs::write(
                ver_dir.join("plugin.json"),
                format!(
                    r#"{{"name":"code-review","version":"{ver}","description":"Review {ver}"}}"#
                ),
            )
            .unwrap();
        }

        let entries = scan_desktop_installed_in(root.path());
        assert_eq!(entries.len(), 2);

        let cache_entry = entries
            .iter()
            .find(|e| e.id == "desktop-cache:official/code-review")
            .unwrap();
        assert_eq!(cache_entry.version.as_deref(), Some("1.2.0"));
        assert_eq!(cache_entry.marketplace, "official");
        assert!(cache_entry.installed && cache_entry.enabled);
        assert!(!cache_entry.manageable && !cache_entry.removable);

        let local_entry = entries
            .iter()
            .find(|e| e.id == "desktop-local:my-local")
            .unwrap();
        assert_eq!(local_entry.display_name.as_deref(), Some("My Local Plugin"));
        assert_eq!(local_entry.description.as_deref(), Some("Local helper"));
        assert!(!local_entry.manageable && local_entry.removable && local_entry.enabled);
    }

    #[test]
    fn desktop_marketplaces_and_catalog_skip_dot_files() {
        let root = tempfile::tempdir().unwrap();
        let markets = root.path().join("marketplaces");
        std::fs::create_dir_all(&markets).unwrap();
        std::fs::write(markets.join(".comms-plugin-blocks.v1.json"), "{}").unwrap();
        let team_meta = markets.join("team/.cursor-plugin");
        std::fs::create_dir_all(&team_meta).unwrap();
        std::fs::write(
            team_meta.join("marketplace.json"),
            r#"{"name":"team","plugins":[{"name":"alpha","version":"1.0.0","description":"First"},{"name":"beta"}]}"#,
        )
        .unwrap();

        let (found_markets, catalog) = scan_desktop_marketplaces_in(root.path());
        assert_eq!(found_markets.len(), 1);
        assert_eq!(found_markets[0].name, "team");
        assert!(!found_markets[0].removable);
        assert_eq!(catalog.len(), 2);
        assert!(catalog.iter().all(|c| !c.installable && !c.installed));
    }

    #[test]
    fn remove_desktop_local_removes_directory_and_rejects_traversal() {
        let root = tempfile::tempdir().unwrap();
        let plugin_dir = root.path().join("local/my-local");
        std::fs::create_dir_all(&plugin_dir).unwrap();
        std::fs::write(plugin_dir.join("plugin.json"), "{}").unwrap();

        let first = remove_desktop_local_in(root.path(), "my-local").unwrap();
        assert!(first.changed);
        assert!(!plugin_dir.exists());

        let second = remove_desktop_local_in(root.path(), "my-local").unwrap();
        assert!(!second.changed);

        assert!(remove_desktop_local_in(root.path(), "../outside").is_err());
        assert!(remove_desktop_local_in(root.path(), "a/b").is_err());
    }

    #[test]
    fn validate_installed_id_accepts_cli_and_desktop_ids() {
        assert!(validate_installed_id("hello").is_ok());
        assert!(validate_installed_id("desktop-local:my-local").is_ok());
        assert!(validate_installed_id("desktop-cache:official/code-review").is_ok());
        assert!(validate_installed_id("desktop-local:../etc").is_err());
        assert!(validate_installed_id("desktop-local:").is_err());
        assert!(validate_installed_id("-flag").is_err());
    }

    fn make_cli_entry(id: &str, path: &Path, version: &str, enabled: bool) -> PluginEntry {
        PluginEntry {
            id: id.to_string(),
            name: id.to_string(),
            marketplace: "xAI Official".to_string(),
            display_name: None,
            version: Some(version.to_string()),
            description: None,
            category: None,
            installed: true,
            enabled,
            scope: None,
            project_path: None,
            manageable: true,
            removable: true,
            installable: true,
            installed_id: None,
            catalog_id: None,
            install_path: Some(path.to_string_lossy().to_string()),
            updated_at: None,
        }
    }

    #[test]
    fn mirror_refuses_to_stage_inside_its_source() {
        let root = tempfile::tempdir().unwrap();
        let error =
            mirror_cli_plugin_to_desktop_in(root.path(), "demo", root.path(), None).unwrap_err();
        assert!(error.contains("overlaps"));
        assert_eq!(
            std::fs::read_dir(root.path().join("local"))
                .unwrap()
                .count(),
            0
        );
    }

    #[test]
    fn a_renamed_mirror_is_no_longer_owned_by_its_old_marker() {
        let root = tempfile::tempdir().unwrap();
        let cli = root.path().join("cli");
        std::fs::create_dir(&cli).unwrap();
        mirror_cli_plugin_to_desktop_in(root.path(), "old", &cli, None).unwrap();
        let manual = root.path().join("local/new");
        std::fs::rename(root.path().join("local/old"), &manual).unwrap();
        std::fs::write(manual.join("notes"), "manual").unwrap();
        let entries = scan_desktop_installed_excluding(root.path(), &HashSet::from(["old".into()]));
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].id, "desktop-local:new");
        assert!(!remove_managed_desktop_mirror_in(root.path(), "new").unwrap());
        reconcile_desktop_mirrors_in(root.path(), &[], None, None);
        assert_eq!(
            std::fs::read_to_string(manual.join("notes")).unwrap(),
            "manual"
        );
    }

    #[test]
    fn reconcile_removes_interrupted_mirror_stages_only() {
        let root = tempfile::tempdir().unwrap();
        let local = root.path().join("local");
        let nonce = (std::time::UNIX_EPOCH.elapsed().unwrap()
            - std::time::Duration::from_secs(48 * 3600))
        .as_nanos();
        let abandoned = local.join(format!(".cc-switch-stage-demo-plugin-4194303-{nonce}"));
        let unowned_non_empty = local.join(format!(".cc-switch-stage-user-plugin-4194303-{nonce}"));
        let active = local.join(format!(
            ".cc-switch-stage-demo-plugin-{}-{nonce}",
            std::process::id()
        ));
        let other = local.join(format!(".demo-plugin.tmp-4194303-{nonce}"));
        for dir in [&abandoned, &unowned_non_empty, &active, &other] {
            std::fs::create_dir_all(dir).unwrap();
        }
        std::fs::write(unowned_non_empty.join("notes.txt"), "user data").unwrap();
        reconcile_desktop_mirrors_in(root.path(), &[], None, None);
        assert!(!abandoned.exists());
        assert!(unowned_non_empty.join("notes.txt").is_file());
        assert!(active.is_dir());
        assert!(other.is_dir());
    }

    #[test]
    #[cfg(unix)]
    fn a_link_to_a_managed_marker_does_not_make_a_manual_plugin_replaceable() {
        let root = tempfile::tempdir().unwrap();
        let cli = root.path().join("cli");
        let manual = root.path().join("local/demo");
        std::fs::create_dir_all(&manual).unwrap();
        std::fs::create_dir(&cli).unwrap();
        std::fs::write(manual.join("notes"), "manual").unwrap();
        mirror_cli_plugin_to_desktop_in(root.path(), "other", &cli, None).unwrap();
        std::os::unix::fs::symlink(
            root.path().join("local/other").join(MANAGED_MARKER_FILE),
            manual.join(MANAGED_MARKER_FILE),
        )
        .unwrap();
        reconcile_desktop_mirrors_in(root.path(), &[], None, None);
        assert_eq!(
            std::fs::read_to_string(manual.join("notes")).unwrap(),
            "manual"
        );
    }

    #[test]
    fn reconcile_mirrors_enabled_cli_plugin_skips_git_and_deduplicates_desktop_scan() {
        let src_root = tempfile::tempdir().unwrap();
        let src_plugin = src_root.path().join("chrome-devtools-mcp-2df60288");
        std::fs::create_dir_all(src_plugin.join(".cursor-plugin")).unwrap();
        std::fs::create_dir_all(src_plugin.join("skills/a")).unwrap();
        std::fs::create_dir_all(src_plugin.join(".git/objects")).unwrap();
        std::fs::write(
            src_plugin.join(".cursor-plugin/plugin.json"),
            r#"{"name":"devtools-for-agents","version":"1.15.0","description":"DevTools"}"#,
        )
        .unwrap();
        std::fs::write(src_plugin.join("skills/a/SKILL.md"), "# Demo").unwrap();
        std::fs::write(src_plugin.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();

        let desktop_root = tempfile::tempdir().unwrap();
        let cli_entries = vec![make_cli_entry(
            "chrome-devtools-mcp",
            &src_plugin,
            "1.15.0",
            true,
        )];

        reconcile_desktop_mirrors_in(desktop_root.path(), &cli_entries, None, None);

        let mirror_dir = desktop_root.path().join("local/chrome-devtools-mcp");
        assert!(mirror_dir.join(".cursor-plugin/plugin.json").is_file());
        assert!(mirror_dir.join("skills/a/SKILL.md").is_file());
        assert!(mirror_dir.join(MANAGED_MARKER_FILE).is_file());
        assert!(!mirror_dir.join(".git").exists(), ".git must not be copied");

        let cli_ids: HashSet<String> = ["chrome-devtools-mcp".to_string()].into_iter().collect();
        assert!(
            scan_desktop_installed_excluding(desktop_root.path(), &cli_ids).is_empty(),
            "mirrored CLI plugin must not appear twice"
        );
        let standalone_scan = scan_desktop_installed_in(desktop_root.path());
        assert_eq!(standalone_scan.len(), 1);
        assert_eq!(standalone_scan[0].id, "desktop-local:chrome-devtools-mcp");
        assert_eq!(standalone_scan[0].name, "devtools-for-agents");
    }

    #[test]
    fn reconcile_synthesizes_cursor_manifest_from_grok_manifest_when_missing() {
        let src_root = tempfile::tempdir().unwrap();
        let src_plugin = src_root.path().join("grok-only");
        std::fs::create_dir_all(src_plugin.join(".grok-plugin")).unwrap();
        std::fs::write(
            src_plugin.join(".grok-plugin/plugin.json"),
            r#"{"name":"grok-only","version":"0.1.0","description":"Grok only"}"#,
        )
        .unwrap();

        let desktop_root = tempfile::tempdir().unwrap();
        let cli_entries = vec![make_cli_entry("grok-only", &src_plugin, "0.1.0", true)];
        reconcile_desktop_mirrors_in(desktop_root.path(), &cli_entries, None, None);

        let cursor_manifest = desktop_root
            .path()
            .join("local/grok-only/.cursor-plugin/plugin.json");
        assert!(cursor_manifest.is_file());
        assert_eq!(
            std::fs::read_to_string(&cursor_manifest).unwrap(),
            r#"{"name":"grok-only","version":"0.1.0","description":"Grok only"}"#
        );
    }

    #[test]
    fn reconcile_removes_disabled_or_uninstalled_mirrors_without_touching_manual_local_plugins() {
        let src_root = tempfile::tempdir().unwrap();
        let cli_src = src_root.path().join("cli-plugin");
        let collision_src = src_root.path().join("collision");
        for dir in [&cli_src, &collision_src] {
            std::fs::create_dir_all(dir).unwrap();
            std::fs::write(dir.join("plugin.json"), r#"{"name":"p","version":"1.0.0"}"#).unwrap();
        }

        let desktop_root = tempfile::tempdir().unwrap();
        let manual_dir = desktop_root.path().join("local/manual-plugin");
        let collision_manual_dir = desktop_root.path().join("local/collision");
        for dir in [&manual_dir, &collision_manual_dir] {
            std::fs::create_dir_all(dir).unwrap();
            std::fs::write(dir.join("plugin.json"), r#"{"name":"manual"}"#).unwrap();
        }

        // Enabled CLI plugin gets mirrored; same-named manual local plugin is never overwritten
        let enabled_entries = vec![
            make_cli_entry("cli-plugin", &cli_src, "1.0.0", true),
            make_cli_entry("collision", &collision_src, "1.0.0", true),
        ];
        reconcile_desktop_mirrors_in(desktop_root.path(), &enabled_entries, None, None);

        assert!(desktop_root.path().join("local/cli-plugin").is_dir());
        assert!(read_managed_marker(&desktop_root.path().join("local/cli-plugin")).is_some());
        assert!(read_managed_marker(&collision_manual_dir).is_none());
        assert_eq!(
            std::fs::read_to_string(collision_manual_dir.join("plugin.json")).unwrap(),
            r#"{"name":"manual"}"#
        );

        // Disable cli-plugin & drop collision -> managed mirror removed, both manual plugins stay
        let disabled_entries = vec![make_cli_entry("cli-plugin", &cli_src, "1.0.0", false)];
        reconcile_desktop_mirrors_in(desktop_root.path(), &disabled_entries, None, None);

        assert!(!desktop_root.path().join("local/cli-plugin").exists());
        assert!(manual_dir.join("plugin.json").is_file());
        assert!(collision_manual_dir.join("plugin.json").is_file());
    }
}
