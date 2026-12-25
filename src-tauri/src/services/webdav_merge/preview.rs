//! On-demand conflict previews from the exact snapshots used by the merge.

use std::sync::Mutex;

use super::*;

const MAX_PREVIEW_BYTES: usize = 16 * 1024;
const MAX_PREVIEW_LINES: usize = 400;

struct Context {
    token: String,
    conflicts: Vec<SyncConflict>,
    local: SyncSnapshot,
    remote: SyncSnapshot,
}

static CONTEXT: Mutex<Option<Context>> = Mutex::new(None);

pub(crate) fn clear() {
    *CONTEXT.lock().unwrap_or_else(|e| e.into_inner()) = None;
}

pub(crate) fn cache(result: &MergeResult, local: SyncSnapshot, remote: SyncSnapshot) {
    *CONTEXT.lock().unwrap_or_else(|e| e.into_inner()) = Some(Context {
        token: result.token.clone(),
        conflicts: result.conflicts.clone(),
        local,
        remote,
    });
}

pub(crate) fn read(token: &str, conflict_id: &str) -> Result<Value, AppError> {
    let guard = CONTEXT.lock().unwrap_or_else(|e| e.into_inner());
    let context = guard.as_ref().ok_or_else(expired)?;
    comparison(context, token, conflict_id)
}

fn expired() -> AppError {
    error("Conflict comparison expired. Run synchronization again.")
}

fn comparison(context: &Context, token: &str, conflict_id: &str) -> Result<Value, AppError> {
    let context = Some(context)
        .filter(|context| context.token == token)
        .ok_or_else(expired)?;
    let conflict = context
        .conflicts
        .iter()
        .find(|conflict| conflict.id == conflict_id)
        .ok_or_else(|| error("Unknown sync conflict"))?;
    Ok(json!({
        "local": side(&context.local, conflict)?,
        "remote": side(&context.remote, conflict)?,
    }))
}

fn text_preview(kind: &str, text: &str, already_truncated: bool) -> Value {
    let mut end = text.len().min(MAX_PREVIEW_BYTES);
    if let Some((offset, _)) = text.match_indices('\n').nth(MAX_PREVIEW_LINES - 1) {
        end = end.min(offset + 1);
    }
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    json!({ "kind": kind, "content": &text[..end], "truncated": already_truncated || end < text.len() })
}

fn value_preview(value: Option<Value>) -> Result<Value, AppError> {
    match value {
        None => Ok(text_preview("deleted", "", false)),
        Some(Value::String(text)) => Ok(text_preview("text", &text, false)),
        Some(value) => Ok(text_preview(
            "json",
            &serde_json::to_string_pretty(&value)
                .map_err(|source| AppError::JsonSerialize { source })?,
            false,
        )),
    }
}

fn side(snapshot: &SyncSnapshot, conflict: &SyncConflict) -> Result<Value, AppError> {
    if let Some(path) = conflict.entity.strip_prefix("files/") {
        let Some(meta) = snapshot.document.files.get(path) else {
            return value_preview(None);
        };
        let mut archive = zip::ZipArchive::new(Cursor::new(&snapshot.skills_zip))
            .map_err(|e| error(format!("Invalid Skills ZIP: {e}")))?;
        let mut entry = archive
            .by_name(path)
            .map_err(|e| error(format!("Read Skills ZIP entry failed: {e}")))?;
        let size = entry.size();
        let mut bytes = Vec::new();
        entry
            .by_ref()
            .take(MAX_PREVIEW_BYTES as u64 + 1)
            .read_to_end(&mut bytes)
            .map_err(|e| error(format!("Read Skills preview failed: {e}")))?;
        let text = match std::str::from_utf8(&bytes) {
            Ok(text) => Some(text),
            Err(e) if e.error_len().is_none() && size > bytes.len() as u64 => {
                std::str::from_utf8(&bytes[..e.valid_up_to()]).ok()
            }
            Err(_) => None,
        };
        let mut preview = if let Some(text) = text.filter(|text| !text.contains('\0')) {
            text_preview("text", text, size > text.len() as u64)
        } else {
            text_preview(
                "binary",
                &serde_json::to_string_pretty(&json!({
                    "bytes": size, "sha256": meta.sha256, "mode": meta.mode,
                }))
                .map_err(|source| AppError::JsonSerialize { source })?,
                false,
            )
        };
        preview["size"] = json!(size);
        preview["mode"] = json!(format!("{:04o}", meta.mode));
        return Ok(preview);
    }
    if let Some(hash) = conflict.entity.strip_prefix("skills/directory/") {
        let bundle = snapshot.document.entities["skills"]
            .values()
            .find_map(|row| {
                let directory = row["directory"].as_str()?.to_lowercase();
                if &sha256_hex(directory.as_bytes())[..12] != hash {
                    return None;
                }
                let files = snapshot
                    .document
                    .files
                    .iter()
                    .filter(|(path, _)| skill_file_in_directory(path, &directory))
                    .collect::<BTreeMap<_, _>>();
                Some(json!({ "skill": row, "files": files }))
            });
        return value_preview(bundle);
    }
    let (table, key) = conflict
        .entity
        .split_once('/')
        .ok_or_else(|| error("Invalid conflict identity"))?;
    let row = snapshot.document.entities.get(table).and_then(|rows| {
        if table == "provider_endpoints" {
            rows.iter()
                .find(|(identity, _)| {
                    &sha256_hex(entity_path(table, identity).as_bytes())[..12] == key
                })
                .map(|(_, row)| row)
        } else {
            rows.get(key)
        }
    });
    let Some(row) = row else {
        return value_preview(None);
    };
    let mut value = conflict
        .field
        .as_ref()
        .and_then(|field| row.get(field))
        .unwrap_or(row)
        .clone();
    if conflict.field.as_deref() == Some("files") && table == "skills" {
        if let Some(directory) = row["directory"].as_str() {
            let files = snapshot
                .document
                .files
                .iter()
                .filter(|(path, _)| skill_file_in_directory(path, &directory.to_lowercase()))
                .collect::<BTreeMap<_, _>>();
            value = json!({ "skill": row, "files": files });
        }
    } else if conflict.field.as_deref() == Some("endpoints") && table == "providers" {
        let endpoints = snapshot.document.entities["provider_endpoints"]
            .values()
            .filter(|endpoint| {
                endpoint["provider_id"] == row["id"] && endpoint["app_type"] == row["app_type"]
            })
            .map(|endpoint| {
                json!({
                    "urlId": &sha256_hex(endpoint["url"].as_str().unwrap_or("").as_bytes())[..12],
                    "added_at": endpoint["added_at"],
                })
            })
            .collect::<Vec<_>>();
        value = json!({ "provider": row, "endpoints": endpoints });
    }
    // Endpoint URLs may carry credentials in their identity, keep that identity private in previews too.
    if table == "provider_endpoints" {
        if let Some(object) = value.as_object_mut() {
            object.insert("url".into(), json!("[redacted]"));
        } else if conflict.field.as_deref() == Some("url") {
            value = json!("[redacted]");
        }
    }
    value_preview(Some(value))
}

#[cfg(test)]
mod tests {
    use super::super::tests::{document, prompt, snapshot};
    use super::*;

    #[test]
    fn preview_reads_both_fields_and_distinguishes_deletion_from_null() {
        let base = document(&["one"]);
        let mut local = base.clone();
        let mut remote = base.clone();
        prompt(&mut local, "one")["content"] = json!("local text");
        prompt(&mut remote, "one")["content"] = json!("remote text");
        let result = merge_documents(Some(&base), &local, &remote, None).unwrap();
        let local = snapshot(local, &[]);
        let remote = snapshot(remote, &[]);
        assert_eq!(
            side(&local, &result.conflicts[0]).unwrap()["content"],
            "local text"
        );
        assert_eq!(
            side(&remote, &result.conflicts[0]).unwrap()["content"],
            "remote text"
        );
        let deleted = snapshot(document(&[]), &[]);
        assert_eq!(
            side(&deleted, &result.conflicts[0]).unwrap()["kind"],
            "deleted"
        );
        assert_eq!(value_preview(Some(Value::Null)).unwrap()["content"], "null");
    }

    #[test]
    fn preview_bounds_utf8_text_and_shows_binary_metadata() {
        let long = "中".repeat(MAX_PREVIEW_BYTES);
        let text = text_preview("text", &long, false);
        assert!(text["truncated"].as_bool().unwrap());
        assert!(text["content"].as_str().unwrap().len() <= MAX_PREVIEW_BYTES);
        let lines = text_preview("text", &"line\n".repeat(MAX_PREVIEW_LINES + 1), false);
        assert!(lines["truncated"].as_bool().unwrap());
        assert_eq!(
            lines["content"].as_str().unwrap().lines().count(),
            MAX_PREVIEW_LINES
        );
        let base = snapshot(document(&[]), &[("demo/a", b"base")]);
        let local = snapshot(document(&[]), &[("demo/a", b"\0local")]);
        let remote = snapshot(document(&[]), &[("demo/a", b"remote")]);
        let result = merge_documents(
            Some(&base.document),
            &local.document,
            &remote.document,
            None,
        )
        .unwrap();
        let preview = side(&local, &result.conflicts[0]).unwrap();
        assert_eq!(preview["kind"], "binary");
        assert_eq!(preview["size"], 6);
        assert_eq!(preview["mode"], "0644");
        assert!(preview["content"]
            .as_str()
            .unwrap()
            .contains(&sha256_hex(b"\0local")));
        assert_eq!(
            side(&remote, &result.conflicts[0]).unwrap()["content"],
            "remote"
        );
    }

    #[test]
    fn preview_rejects_expired_tokens_and_unknown_conflicts() {
        let base = document(&["one"]);
        let mut local = base.clone();
        let mut remote = base.clone();
        prompt(&mut local, "one")["content"] = json!("local");
        prompt(&mut remote, "one")["content"] = json!("remote");
        let result = merge_documents(Some(&base), &local, &remote, None).unwrap();
        let context = Context {
            token: result.token.clone(),
            conflicts: result.conflicts,
            local: snapshot(local, &[]),
            remote: snapshot(remote, &[]),
        };
        let id = &context.conflicts[0].id;
        assert!(comparison(&context, "outdated", id).is_err());
        assert!(comparison(&context, &result.token, "unknown").is_err());
        let value = comparison(&context, &result.token, id).unwrap();
        assert_eq!(value["local"]["content"], "local");
        assert_eq!(value["remote"]["content"], "remote");
    }

    #[test]
    fn preview_redacts_endpoint_urls_and_handles_large_utf8_files() {
        let mut doc = document(&[]);
        let endpoint = json!({"provider_id":"p","app_type":"claude","url":"https://user:secret@example.test/?key=credential","added_at":1});
        let key = row_key(&TABLES[1], &endpoint).unwrap();
        doc.entities
            .get_mut("provider_endpoints")
            .unwrap()
            .insert(key.clone(), endpoint);
        let conflict = SyncConflict {
            id: "test".into(),
            entity: format!(
                "provider_endpoints/{}",
                &sha256_hex(entity_path("provider_endpoints", &key).as_bytes())[..12]
            ),
            field: None,
            kind: "remote_deleted".into(),
        };
        let large_text = "中".repeat(MAX_PREVIEW_BYTES);
        let local = snapshot(doc, &[("demo/a", large_text.as_bytes())]);
        let value = side(&local, &conflict).unwrap().to_string();
        for secret in ["secret", "credential", "example.test"] {
            assert!(!value.contains(secret));
        }
        assert!(value.contains("[redacted]"));
        let file = SyncConflict {
            entity: "files/demo/a".into(),
            ..conflict
        };
        let value = side(&local, &file).unwrap();
        assert_eq!(value["kind"], "text");
        assert_eq!(value["mode"], "0644");
        assert_eq!(value["truncated"], true);
        assert!(value["content"].as_str().unwrap().len() <= MAX_PREVIEW_BYTES);
    }
}
