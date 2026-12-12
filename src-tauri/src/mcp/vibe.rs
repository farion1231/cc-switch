use crate::app_config::{McpApps, McpServer};
use crate::error::AppError;
use crate::store::AppState;
use crate::vibe_config;
use serde::Serialize;
use serde_json::{json, Value};
use std::path::Path;
use toml_edit::{ArrayOfTables, DocumentMut, Item, Table, TableLike};

fn invalid(message: &str) -> AppError {
    AppError::InvalidInput(format!("Vibe MCP: {message}"))
}
fn read(path: &Path) -> Result<String, AppError> {
    String::from_utf8(vibe_config::read_bytes(path)?.unwrap_or_default())
        .map_err(|_| invalid("config.toml must be UTF-8"))
}

// Vibe uses the normalized name as its tool prefix. Keep the raw spelling in
// both stores so editing or removing one server cannot claim another.
fn normalized_name(raw: &str) -> Result<String, AppError> {
    let mapped: String = raw
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' {
                c
            } else {
                '_'
            }
        })
        .collect();
    let key: String = mapped.trim_matches(['_', '-']).chars().take(256).collect();
    if key.is_empty() {
        return Err(invalid("server name must contain an ASCII letter or digit"));
    }
    Ok(key)
}

fn names(rows: &[Value]) -> Result<std::collections::HashMap<String, &str>, AppError> {
    let mut names = std::collections::HashMap::new();
    for row in rows {
        let raw = row["name"]
            .as_str()
            .ok_or_else(|| invalid("missing server name"))?;
        if names.insert(normalized_name(raw)?, raw).is_some() {
            return Err(invalid(
                "multiple server names normalize to the same Vibe tool prefix",
            ));
        }
    }
    Ok(names)
}
fn native_rows(doc: &str) -> Result<Vec<Value>, AppError> {
    let tree: toml::Table = toml::from_str(doc).map_err(|_| invalid("invalid config.toml"))?;
    tree.get("mcp_servers")
        .map(|rows| {
            serde_json::to_value(rows)
                .ok()
                .and_then(|v| v.as_array().cloned())
                .ok_or_else(|| invalid("expected an array of servers"))
        })
        .unwrap_or_else(|| Ok(vec![]))
}
fn valid_spec(spec: &Value) -> Result<(), AppError> {
    super::validation::validate_server_spec(spec)?;
    if spec
        .get("args")
        .is_some_and(|v| !v.as_array().is_some_and(|a| a.iter().all(Value::is_string)))
        || ["env", "headers"].iter().any(|k| {
            spec.get(k).is_some_and(|v| {
                !v.as_object()
                    .is_some_and(|o| o.values().all(Value::is_string))
            })
        })
        || spec.get("cwd").is_some_and(|v| !v.is_string())
    {
        return Err(invalid(
            "args must be strings, env and headers must be string maps, and cwd must be a path",
        ));
    }
    Ok(())
}
fn comparable(spec: &Value) -> Value {
    let mut spec = spec.clone();
    if spec.get("type").is_none() {
        spec["type"] = json!("stdio");
    }
    if let Some(obj) = spec.as_object_mut() {
        obj.retain(|k, v| {
            matches!(
                k.as_str(),
                "type" | "command" | "args" | "env" | "cwd" | "url" | "headers"
            ) && !(v.as_object().is_some_and(|o| o.is_empty())
                || v.as_array().is_some_and(|a| a.is_empty()))
        });
    }
    spec
}
fn portable(native: &Value) -> Result<Value, AppError> {
    if native.get("disabled") == Some(&json!(true)) {
        return Err(invalid("disabled in Vibe"));
    }
    let mut spec = json!({});
    let fields: &[&str] = match native["transport"].as_str() {
        Some("stdio") => {
            spec["type"] = json!("stdio");
            &["command", "args", "env", "cwd"]
        }
        Some("http" | "streamable-http") => {
            spec["type"] = json!("http");
            if native
                .get("api_key_env")
                .and_then(Value::as_str)
                .is_some_and(|s| !s.is_empty())
            {
                return Err(invalid("native credential reference"));
            }
            if let Some(auth) = native.get("auth") {
                if auth["type"] == "oauth"
                    || auth
                        .get("api_key_env")
                        .and_then(Value::as_str)
                        .is_some_and(|s| !s.is_empty())
                {
                    return Err(invalid("native authentication must remain in Vibe"));
                }
                if let Some(headers) = auth.get("headers") {
                    spec["headers"] = headers.clone();
                }
            }
            &["url", "headers"]
        }
        _ => return Err(invalid("unknown transport")),
    };
    for key in fields {
        if let Some(value) = native.get(key) {
            spec[key] = value.clone();
        }
    }
    if let Some(argv) = spec.get("command").and_then(Value::as_array).cloned() {
        let mut words = argv.into_iter();
        spec["command"] = words
            .next()
            .ok_or_else(|| invalid("empty native command"))?;
        let args: Vec<_> = words
            .chain(spec["args"].as_array().into_iter().flatten().cloned())
            .collect();
        if !args.is_empty() {
            spec["args"] = json!(args);
        }
    } else if spec["command"]
        .as_str()
        .is_some_and(|s| s.contains(char::is_whitespace))
    {
        // Vibe applies platform-dependent shell word splitting to a string command.
        return Err(invalid(
            "import a multiword native command in argv array form",
        ));
    }
    valid_spec(&spec)?;
    Ok(spec)
}
fn fill(row: &mut dyn TableLike, id: &str, spec: &Value) -> Result<(), AppError> {
    valid_spec(spec)?;
    let transport = match spec.get("type").and_then(Value::as_str).unwrap_or("stdio") {
        "stdio" => "stdio",
        "http" if row.get("transport").and_then(Item::as_str) == Some("http") => "http",
        "http" => "streamable-http",
        "sse" => return Err(invalid(
            "Mistral Vibe does not support legacy SSE. Choose a Streamable HTTP endpoint or stdio.",
        )),
        _ => return Err(invalid("unknown transport")),
    };
    // Preserve native policy, timeouts and auth references. Never silently replace OAuth with static credentials.
    let set = |row: &mut dyn TableLike, k: &str, v: &Value| -> Result<(), AppError> {
        let value = v
            .serialize(toml_edit::ser::ValueSerializer::new())
            .map_err(|_| invalid("field is not representable as TOML"))?;
        row.insert(k, Item::Value(value));
        Ok(())
    };
    set(row, "name", &json!(id))?;
    set(row, "transport", &json!(transport))?;
    for key in ["command", "args", "env", "cwd", "url", "headers"] {
        row.remove(key);
    }
    if transport == "stdio" {
        for key in ["auth", "api_key_env", "api_key_header", "api_key_format"] {
            row.remove(key);
        }
    }
    for key in if transport == "stdio" {
        &["command", "args", "env", "cwd"][..]
    } else {
        &["url"][..]
    } {
        if let Some(value) = spec.get(key) {
            if *key == "command" {
                // An array is a literal argv prefix in Vibe, even for paths containing spaces.
                set(row, key, &json!([value]))?;
            } else {
                set(row, key, value)?;
            }
        }
    }
    if transport != "stdio" {
        if let Some(auth) = row.get_mut("auth") {
            let auth = auth
                .as_table_like_mut()
                .ok_or_else(|| invalid("invalid native auth table"))?;
            if auth.get("type").and_then(Item::as_str) == Some("oauth") {
                return Err(invalid("native OAuth entry must be edited in Vibe"));
            }
            auth.remove("headers");
            if let Some(headers) = spec.get("headers") {
                set(auth, "headers", headers)?;
            }
        } else if let Some(headers) = spec.get("headers") {
            set(row, "headers", headers)?;
        }
    }
    Ok(())
}
fn edit_server(
    old: &str,
    id: &str,
    spec: Option<&Value>,
    previously_managed: bool,
) -> Result<String, AppError> {
    let rows = native_rows(old)?;
    let mut indices = rows
        .iter()
        .enumerate()
        .filter(|(_, v)| v["name"].as_str() == Some(id))
        .map(|(i, _)| i);
    let index = indices.next();
    if indices.next().is_some() {
        return Err(invalid("duplicate server name"));
    }
    if spec.is_none() && (!previously_managed || index.is_none()) {
        return Ok(old.into());
    }
    if let Some(other) = names(&rows)?.get(&normalized_name(id)?) {
        if *other != id {
            return Err(invalid(
                "this name normalizes to an existing Vibe server name",
            ));
        }
    }
    if let Some(i) = index {
        if let Some(target) = spec {
            let native = portable(&rows[i])?;
            if !previously_managed && comparable(&native) != comparable(target) {
                return Err(invalid("a different native server already uses this name; import it or choose another name"));
            }
        } else if portable(&rows[i]).is_err() {
            // The user may have disabled it or switched it to native auth since import.
            return Ok(old.into());
        }
    }
    let mut doc = old
        .parse::<DocumentMut>()
        .map_err(|_| invalid("invalid config.toml"))?;
    if !doc.contains_key("mcp_servers") {
        doc["mcp_servers"] = Item::ArrayOfTables(ArrayOfTables::new());
    }
    let item = &mut doc["mcp_servers"];
    if let Some(a) = item.as_array_of_tables_mut() {
        match (index, spec) {
            (Some(i), Some(s)) => {
                fill(a.get_mut(i).ok_or_else(|| invalid("invalid index"))?, id, s)?
            }
            (None, Some(s)) => {
                let mut row = Table::new();
                fill(&mut row, id, s)?;
                a.push(row);
            }
            (Some(i), None) => {
                a.remove(i);
            }
            _ => {}
        }
    } else if let Some(a) = item.as_array_mut() {
        match (index, spec) {
            (Some(i), Some(s)) => fill(
                a.get_mut(i)
                    .and_then(|v| v.as_inline_table_mut())
                    .ok_or_else(|| invalid("invalid server table"))?,
                id,
                s,
            )?,
            (None, Some(s)) => {
                let mut row = toml_edit::InlineTable::new();
                fill(&mut row, id, s)?;
                a.push(row);
            }
            (Some(i), None) => {
                a.remove(i);
            }
            _ => {}
        }
    } else {
        return Err(invalid("invalid mcp_servers array"));
    }
    Ok(doc.to_string())
}

pub(crate) fn sync_and_commit<T>(
    id: &str,
    spec: Option<&Value>,
    previously_managed: bool,
    commit: impl FnOnce() -> Result<T, AppError>,
) -> Result<T, AppError> {
    vibe_config::edit_config(
        &vibe_config::config_dir().join("config.toml"),
        |old| edit_server(old, id, spec, previously_managed),
        commit,
    )
}
pub fn sync(id: &str, spec: Option<&Value>) -> Result<(), AppError> {
    sync_and_commit(id, spec, true, || Ok(()))
}

fn import_rows() -> Result<Vec<Value>, AppError> {
    let rows = native_rows(&read(&vibe_config::config_dir().join("config.toml"))?)?;
    names(&rows)?;
    Ok(rows)
}

pub(crate) fn discover_ids() -> Result<Vec<String>, AppError> {
    let _guard = vibe_config::config_write_guard()?;
    Ok(import_rows()?
        .iter()
        .filter(|row| portable(row).is_ok())
        .filter_map(|row| row["name"].as_str().map(str::to_owned))
        .collect())
}

pub(crate) fn import(
    state: &AppState,
    selection: super::ImportSelection<'_>,
) -> Result<usize, AppError> {
    let _guard = vibe_config::config_write_guard()?;
    let rows = import_rows()?;
    let (existing, unreadable) = state
        .db
        .get_mcp_server_rows()?
        .into_readable_and_unreadable_ids();
    let mut count = 0;
    let mut skipped = 0;
    for row in &rows {
        let id = row["name"].as_str().expect("validated by names");
        if super::outside_selection(selection, id) || unreadable.iter().any(|name| name == id) {
            continue;
        }
        let Ok(spec) = portable(row) else {
            skipped += 1;
            continue;
        };
        let mut server = match existing.get(id) {
            Some(s) if comparable(&s.server) == comparable(&spec) => s.clone(),
            Some(_) => {
                skipped += 1;
                continue;
            }
            None => {
                count += 1;
                McpServer {
                    id: id.into(),
                    name: id.into(),
                    server: spec,
                    apps: McpApps::default(),
                    description: None,
                    homepage: None,
                    docs: None,
                    tags: vec![],
                }
            }
        };
        server.apps.vibe = true;
        state.db.save_mcp_server(&server)?;
    }
    if skipped > 0 {
        return Err(invalid(&format!("Imported {count}; {skipped} disabled, conflicting or native-only entries were left in Vibe.")));
    }
    Ok(count)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn sync_file(path: &Path, id: &str, spec: Option<&Value>) -> Result<(), AppError> {
        vibe_config::edit_config(path, |old| edit_server(old, id, spec, true), || Ok(()))
    }

    #[test]
    fn vibe_unlink_preserves_servers_changed_to_native_only_since_import() {
        for entry in [
            "transport='http'\nurl='https://example.test'\nauth={type='oauth'}",
            "transport='stdio'\ncommand='manual'\ndisabled=true",
        ] {
            let original = format!("[[mcp_servers]]\nname='native'\n{entry}\n");
            assert_eq!(
                edit_server(&original, "native", None, true).unwrap(),
                original
            );
        }
    }
    #[test]
    fn vibe_transport_roundtrip_preserves_other_config_and_native_policy() {
        for source in [
            "# keep\nactive_model = 'a'\n",
            "# keep\nactive_model = 'a'\nmcp_servers = []\n",
        ] {
            let d = tempfile::tempdir().unwrap();
            let p = d.path().join("config.toml");
            fs::write(&p, source).unwrap();
            let spec =
                json!({"type":"http","url":"https://example.test/mcp","headers":{"X-Test":"stub"}});
            sync_file(&p, "cc", Some(&spec)).unwrap();
            let text = read(&p).unwrap();
            assert!(text.starts_with("# keep\nactive_model = 'a'"));
            let rows = native_rows(&text).unwrap();
            assert_eq!(rows[0]["transport"], "streamable-http");
            assert_eq!(portable(&rows[0]).unwrap(), spec);
            let alias = text.replace("streamable-http", "http");
            fs::write(&p, &alias).unwrap();
            assert_eq!(portable(&native_rows(&alias).unwrap()[0]).unwrap(), spec);
            sync_file(&p, "cc", Some(&spec)).unwrap();
            assert_eq!(read(&p).unwrap(), alias);
            assert!(sync_file(
                &p,
                "cc",
                Some(&json!({"type":"sse","url":"https://example.test/mcp"}))
            )
            .unwrap_err()
            .to_string()
            .contains("legacy SSE"));
            assert_eq!(read(&p).unwrap(), alias);
            sync_file(&p, "cc", None).unwrap();
            assert!(native_rows(&read(&p).unwrap()).unwrap().is_empty());
        }
    }
    #[test]
    fn vibe_stdio_roundtrips_a_literal_executable_path_and_refuses_invalid_args() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("config.toml");
        let spec = json!({"type":"stdio","command":"C:\\Program Files\\example.exe","args":["a b"],"env":{"X":"y"}});
        sync_file(&path, "tools", Some(&spec)).unwrap();
        let text = read(&path).unwrap();
        let rows = native_rows(&text).unwrap();
        assert_eq!(rows[0]["command"], json!([spec["command"]]));
        assert_eq!(portable(&rows[0]).unwrap(), spec);
        assert!(sync_file(
            &path,
            "tools",
            Some(&json!({"command":"x","args":"invalid"}))
        )
        .is_err());
        assert_eq!(read(&path).unwrap(), text);
    }
    #[test]
    #[serial_test::serial]
    fn vibe_mcp_requires_ownership_before_replacing_a_native_server() {
        let _home = crate::test_support::TempUserHome::new();
        let path = crate::vibe_config::config_dir().join("config.toml");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let original = "[[mcp_servers]]\nname='native'\ntransport='stdio'\ncommand='manual'\n";
        fs::write(&path, original).unwrap();
        let spec = json!({"command":"managed"});
        assert!(sync_and_commit("native", Some(&spec), false, || Ok(())).is_err());
        sync_and_commit("native", None, false, || Ok(())).unwrap();
        assert_eq!(read(&path).unwrap(), original);
        assert!(
            sync_and_commit("native", Some(&spec), true, || Err::<(), _>(invalid(
                "database unavailable"
            )))
            .is_err()
        );
        assert_eq!(read(&path).unwrap(), original);
    }
    #[test]
    fn vibe_normalized_names_cannot_shadow_another_server_or_be_empty() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("config.toml");
        let spec = json!({"command":"echo"});
        sync_file(&path, "a.b", Some(&spec)).unwrap();
        let original = read(&path).unwrap();
        for id in ["a_b", "__--", "中文"] {
            assert!(sync_file(&path, id, Some(&spec)).is_err());
            assert_eq!(read(&path).unwrap(), original);
        }
        assert!(names(&[json!({"name":"a.b"}), json!({"name":"a_b"})]).is_err());
        assert_eq!(normalized_name(&"a".repeat(270)).unwrap().len(), 256);
        sync_file(&path, "a_b", None).unwrap();
        assert_eq!(read(&path).unwrap(), original);
        sync_file(&path, "a.b", None).unwrap();
    }

    #[test]
    fn vibe_changing_transport_clears_legacy_static_auth_fields() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("config.toml");
        fs::write(&path, "[[mcp_servers]]\nname='m'\ntransport='http'\nurl='https://example.test'\napi_key_header='X-Test'\napi_key_format='Bearer {token}'\n").unwrap();
        sync_file(&path, "m", Some(&json!({"command":"echo"}))).unwrap();
        let row = &native_rows(&read(&path).unwrap()).unwrap()[0];
        for k in [
            "url",
            "auth",
            "headers",
            "api_key_header",
            "api_key_format",
            "api_key_env",
        ] {
            assert!(row.get(k).is_none());
        }
    }

    #[cfg(windows)]
    #[test]
    #[serial_test::serial]
    fn vibe_mcp_retries_short_windows_locks_and_never_commits_through_a_persistent_lock() {
        use std::os::windows::fs::OpenOptionsExt;
        use std::time::Duration;
        let _home = crate::test_support::TempUserHome::new();
        let path = crate::vibe_config::config_dir().join("config.toml");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, "# original\n").unwrap();
        let lock = || {
            fs::OpenOptions::new()
                .read(true)
                .share_mode(0)
                .open(&path)
                .unwrap()
        };
        let held = lock();
        let release = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(45));
            drop(held);
        });
        sync_and_commit("m", Some(&json!({"command":"echo"})), true, || Ok(())).unwrap();
        release.join().unwrap();
        let before = fs::read(&path).unwrap();
        let held = lock();
        let failed = sync_and_commit("m", None, true, || -> Result<(), AppError> {
            panic!("database commit while file locked")
        });
        assert!(failed.is_err());
        drop(held);
        assert_eq!(fs::read(&path).unwrap(), before);
    }
}
