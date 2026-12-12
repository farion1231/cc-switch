use crate::{error::AppError, joycode_config};
use serde::Serialize;
use serde_json::{Map, Value};
use std::{
    fs::File,
    io::{ErrorKind, Read},
    path::Path,
};

// JoyCode's auth-core uses the same limit for its shared auth.json.
const MAX_AUTH_BYTES: u64 = 1024 * 1024;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct JoyCodeIdentity {
    name: Option<String>,
    account: Option<String>,
    tenant: Option<String>,
}

fn text(value: Option<&Value>) -> Option<&str> {
    value
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

fn local_account(path: &Path) -> Result<Option<JoyCodeIdentity>, AppError> {
    let file = match File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(AppError::io(path, error)),
    };
    if !file
        .metadata()
        .map_err(|e| AppError::io(path, e))?
        .is_file()
    {
        return Err(AppError::Config("Invalid JoyCode auth.json file".into()));
    }
    let mut data = Vec::new();
    file.take(MAX_AUTH_BYTES + 1)
        .read_to_end(&mut data)
        .map_err(|e| AppError::io(path, e))?;
    if data.len() as u64 > MAX_AUTH_BYTES {
        return Err(AppError::Config("JoyCode auth.json exceeds 1 MiB".into()));
    }
    // Never include a serde type error containing the rejected value in the IPC error.
    let doc: Map<String, Value> = serde_json::from_slice(&data)
        .map_err(|_| AppError::Config("Invalid JoyCode auth.json".into()))?;
    let tokens = doc.get("tokens").and_then(Value::as_object);
    if ![
        doc.get("pt_key"),
        doc.get("OPENAI_API_KEY"),
        tokens.and_then(|t| t.get("refresh_token")),
        tokens.and_then(|t| t.get("access_token")),
    ]
    .into_iter()
    .any(|v| text(v).is_some())
    {
        return Ok(None);
    }
    let field = |keys: &[&str]| {
        keys.iter()
            .find_map(|key| text(doc.get(*key)))
            .map(str::to_owned)
    };
    Ok(Some(JoyCodeIdentity {
        name: field(&["real_name", "realName", "user_name", "userName"]),
        account: field(&["erp", "account_name", "accountName", "user_id", "userId"]),
        tenant: field(&["tenant"]),
    }))
}

#[tauri::command]
pub(crate) async fn get_joycode_account_status() -> Result<Option<JoyCodeIdentity>, String> {
    tokio::task::spawn_blocking(|| local_account(&joycode_config::config_dir().join("auth.json")))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub(crate) fn open_joycode_account(app: tauri::AppHandle) -> Result<(), String> {
    // JoyCode handles this parameter-free URI only by showing its main window.
    // Its own login gate/settings manage the account; opening it does not establish a login.
    crate::host_open::open_url(&app, "joycode-cli://auth/success")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::fs;

    #[test]
    fn joycode_account_follows_shared_file_and_only_returns_identity() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("auth.json");
        assert!(local_account(&path).unwrap().is_none());
        for credentials in [
            json!({"pt_key":"fixture-secret"}),
            json!({"OPENAI_API_KEY":"fixture-secret"}),
            json!({"tokens":{"access_token":"fixture-secret"}}),
            json!({"tokens":{"refresh_token":"fixture-secret"}}),
        ] {
            let mut doc = credentials;
            doc["realName"] = json!("Display");
            doc["account_name"] = json!("Account");
            doc["erp"] = json!(" ERP ");
            doc["tenant"] = json!("JD");
            fs::write(&path, doc.to_string()).unwrap();
            assert_eq!(
                serde_json::to_value(local_account(&path).unwrap()).unwrap(),
                json!({"name":"Display","account":"ERP","tenant":"JD"})
            );
        }
        fs::write(&path, r#"{"tokens":{"refresh_token":"  "},"erp":"old"}"#).unwrap();
        assert!(local_account(&path).unwrap().is_none());
        fs::write(&path, r#"{"pt_key":"fixture-secret"}"#).unwrap();
        assert!(local_account(&path).unwrap().is_some());
        fs::write(&path, r#""fixture-secret""#).unwrap();
        let error = local_account(&path).err().unwrap();
        assert!(!error.to_string().contains("fixture-secret"));
        fs::write(&path, vec![b' '; MAX_AUTH_BYTES as usize + 1]).unwrap();
        assert!(local_account(&path).is_err());
    }
}
