//! Local, read-only Auth Center quota API.
//! See docs/codex-quota-pipe.md for the opt-in and wire format.
use crate::services::subscription::SubscriptionQuota;
use crate::AppState;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::time::Duration;
use tauri::Manager;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::windows::named_pipe::NamedPipeServer;

#[derive(Clone, Copy, PartialEq, Debug)]
enum Mode {
    Alias,
    Names,
}

fn mode(setting: Option<&str>) -> Option<Mode> {
    match setting {
        Some("1") => Some(Mode::Alias),
        Some("names") => Some(Mode::Names),
        _ => None,
    }
}

fn identify(row: &mut Value, mode: Mode, id: &str, login: &str, workspace: Option<&str>) {
    let fingerprint = format!("{:x}", Sha256::digest(format!("codex/{id}").as_bytes()));
    row["id"] = json!(&fingerprint[..24]);
    row["name"] = if mode == Mode::Names && !login.is_empty() && !login.starts_with("ChatGPT (") {
        json!(login)
    } else {
        json!(format!("Codex · {}", &fingerprint[..6]))
    };
    if mode == Mode::Names {
        row["workspace"] = json!(workspace);
    }
}

fn refresh_due(manual: bool, reauth: bool, now: i64, last: i64, tried: i64) -> bool {
    !manual && !reauth && now.saturating_sub(last) >= 300 && now.saturating_sub(tried) >= 300
}

// Allowlist only. Never serialize providers, messages, auth state or raw IDs.
fn reading(q: &SubscriptionQuota, now: i64) -> Option<Value> {
    let seen = q.queried_at? / 1000;
    if !q.success || !(-30..=900).contains(&now.checked_sub(seen)?) {
        return None;
    }
    let windows: Vec<_> = q
        .tiers
        .iter()
        .filter(|t| t.utilization.is_finite())
        .map(|t| {
            let (minutes, label) = match t.name.as_str() {
                "five_hour" => (300, ""),
                "seven_day" | "weekly_limit" => (10080, ""),
                "monthly" | "30_day" => (43200, ""),
                s if s.starts_with("seven_day_") => (10080, &s[10..]),
                s => (0, s),
            };
            json!({"used": t.utilization.clamp(0.,100.), "minutes": minutes,
            "label": label, "resets_at": t.resets_at})
        })
        .collect();
    if windows.is_empty() {
        return None;
    }
    Some(json!({"seen": seen, "windows": windows,
        "spare": q.reset_credits.as_ref().map_or(0, |r| r.expires_at.len())}))
}

async fn collect(
    app: &tauri::AppHandle,
    attempts: &mut HashMap<String, i64>,
    mode: Mode,
) -> Option<Value> {
    use crate::commands::CodexOAuthState;
    use crate::services::subscription::CredentialStatus;
    let state = app.try_state::<AppState>()?;
    let manual = crate::settings::get_settings().official_quota_manual_only;
    let manager = app.try_state::<CodexOAuthState>()?;
    // This is the Auth Center list, including accounts without provider cards.
    let status = manager.0.get_status().await;
    let mut accounts = Vec::new();
    let now = chrono::Utc::now().timestamp();
    attempts.retain(|_, at| now.saturating_sub(*at) < 300);
    let mut due = Vec::new();
    for account in status.accounts {
        let id = account.id;
        let cached = state.usage_cache.with_codex_oauth(&id, Clone::clone);
        let last = cached.as_ref().and_then(|q| q.queried_at).unwrap_or(0) / 1000;
        let tried = attempts.get(&id).copied().unwrap_or(0);
        let refresh = refresh_due(manual, account.reauth_required, now, last, tried);
        if refresh {
            attempts.insert(id.clone(), now);
            due.push(id.clone());
        }
        let mut row = if account.reauth_required {
            json!({"status":"login"})
        } else if let Some(q) = cached {
            if let Some(mut value) = reading(&q, now) {
                value["status"] = json!("ok");
                value["plan"] = json!(q.plan_name);
                value["credits"] = json!(q.credits_balance);
                value
            } else if matches!(
                q.credential_status,
                CredentialStatus::Expired | CredentialStatus::NotFound
            ) {
                json!({"status":"login"})
            } else {
                json!({"status": if manual {"manual"} else if refresh {"pending"} else {"unavailable"}})
            }
        } else {
            json!({"status": if manual {"manual"} else if refresh {"pending"} else {"unavailable"}})
        };
        identify(
            &mut row,
            mode,
            &id,
            &account.login,
            account.workspace_name.as_deref(),
        );
        row["default"] = json!(status.default_account_id.as_ref() == Some(&id));
        accounts.push(row);
    }
    // Publish the complete list before waiting for network I/O. A failed
    // account must not block the others. The manager owns all token refresh.
    if !due.is_empty() {
        let handle = app.clone();
        tauri::async_runtime::spawn(async move {
            use futures::stream::{self, StreamExt};
            stream::iter(due)
                .for_each_concurrent(3, |id| {
                    let app = handle.clone();
                    async move {
                        if crate::settings::get_settings().official_quota_manual_only {
                            return;
                        }
                        let _ = crate::commands::get_codex_oauth_quota(
                            app.clone(),
                            app.state::<AppState>(),
                            Some(id),
                            app.state::<CodexOAuthState>(),
                        )
                        .await;
                    }
                })
                .await;
        });
    }
    Some(json!({"version":1, "app":"codex", "accounts":accounts, "manual":manual}))
}

const PIPE: &str = r"\\.\pipe\CCSwitch.CodexQuota.v1";

fn endpoint(path: &str, first: bool) -> std::io::Result<NamedPipeServer> {
    use tokio::net::windows::named_pipe::ServerOptions;
    use windows_sys::Win32::{
        Foundation::LocalFree,
        Security::{
            Authorization::ConvertStringSecurityDescriptorToSecurityDescriptorW,
            SECURITY_ATTRIBUTES,
        },
    };
    // Owner rights only. Don't inherit the default read grant for Everyone.
    let acl: Vec<u16> = "D:P(A;;GA;;;OW)\0".encode_utf16().collect();
    // SAFETY: acl is NUL terminated. The descriptor stays valid through CreateNamedPipeW
    // and is freed on either result. The handle cannot be inherited.
    unsafe {
        let mut sd = std::ptr::null_mut();
        if ConvertStringSecurityDescriptorToSecurityDescriptorW(
            acl.as_ptr(),
            1,
            &mut sd,
            std::ptr::null_mut(),
        ) == 0
        {
            return Err(std::io::Error::last_os_error());
        }
        let mut attr = SECURITY_ATTRIBUTES {
            nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: sd,
            bInheritHandle: 0,
        };
        let result = ServerOptions::new()
            .reject_remote_clients(true)
            .first_pipe_instance(first)
            .create_with_security_attributes_raw(
                path,
                (&mut attr as *mut SECURITY_ATTRIBUTES).cast(),
            );
        LocalFree(sd);
        result
    }
}

const REQUEST: &[u8] = b"GET /v1/codex/quota\n";

async fn serve(
    pipe: &mut NamedPipeServer,
    snapshot: impl std::future::Future<Output = Option<Value>>,
) -> Option<()> {
    let mut req = [0u8; REQUEST.len()];
    pipe.read_exact(&mut req).await.ok()?;
    if req != REQUEST {
        return None;
    }
    let mut result = serde_json::to_vec(&snapshot.await?).ok()?;
    result.push(b'\n');
    pipe.write_all(&result).await.ok()?;
    // The client closes after consuming the line. Disconnecting earlier discards unread bytes.
    let _ = pipe.read(&mut [0u8; 1]).await;
    Some(())
}

pub(crate) fn start(app: tauri::AppHandle) {
    let Some(mode) = mode(std::env::var("CC_SWITCH_CODEX_QUOTA_PIPE").ok().as_deref()) else {
        return;
    };
    tauri::async_runtime::spawn(async move {
        let Ok(mut pipe) = endpoint(PIPE, true) else {
            log::warn!("Local Codex quota pipe unavailable");
            return;
        };
        let mut attempts = HashMap::new();
        while pipe.connect().await.is_ok() {
            // Keep the name reserved while rotating handles. A timed-out read on the
            // previous instance must never consume bytes from the next client.
            let Ok(next) = endpoint(PIPE, false) else {
                break;
            };
            let request = serve(&mut pipe, collect(&app, &mut attempts, mode));
            let _ = tokio::time::timeout(Duration::from_secs(3), request).await;
            pipe = next;
        }
        log::warn!("Local Codex quota pipe stopped");
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explicit_opt_in_and_no_implicit_names() {
        assert_eq!(mode(None), None);
        assert_eq!(mode(Some("true")), None);
        let mut row = json!({});
        identify(
            &mut row,
            mode(Some("1")).unwrap(),
            "raw-id",
            "demo@example.org",
            Some("Demo Team"),
        );
        let id = row["id"].clone();
        assert_eq!(id.as_str().unwrap().len(), 24);
        assert_eq!(row.as_object().unwrap().len(), 2);
        assert!(row["name"].as_str().unwrap().starts_with("Codex · "));
        for secret in ["raw-id", "demo@example.org", "Demo Team"] {
            assert!(!row.to_string().contains(secret));
        }
        identify(
            &mut row,
            mode(Some("names")).unwrap(),
            "raw-id",
            "demo@example.org",
            Some("Demo Team"),
        );
        assert_eq!(row["id"], id);
        assert_eq!(row["name"], "demo@example.org");
        assert_eq!(row["workspace"], "Demo Team");
    }

    #[test]
    fn respects_manual_login_and_retry_limits() {
        assert!(!refresh_due(true, false, 1000, 0, 0));
        assert!(!refresh_due(false, true, 1000, 0, 0));
        assert!(!refresh_due(false, false, 1000, 701, 0));
        assert!(!refresh_due(false, false, 1000, 0, 701));
        assert!(refresh_due(false, false, 1000, 700, 700));
    }

    #[test]
    fn only_fresh_display_fields() {
        let mut q: SubscriptionQuota = serde_json::from_value(json!({
            "tool":"codex_oauth","credentialStatus":"valid","credentialMessage":"hidden",
            "success":true,"error":"hidden","queriedAt":1000000,
            "tiers":[{"name":"five_hour","utilization":115.0},{"name":"seven_day","utilization":25.0}]
        })).unwrap();
        let result = reading(&q, 1001).unwrap();
        assert_eq!(result["seen"], 1000);
        assert_eq!(result["windows"][0]["used"], 100.0);
        assert_eq!(result["windows"][1]["minutes"], 10080);
        assert!(!result.to_string().contains("hidden"));
        assert!(reading(&q, 1901).is_none());
        q.success = false;
        assert!(reading(&q, 1001).is_none());
    }

    #[tokio::test]
    async fn rejects_unknown_commands_then_serves_one_json_line() {
        use tokio::io::AsyncBufReadExt;
        use tokio::io::BufReader;
        use tokio::net::windows::named_pipe::ClientOptions;
        let name = format!(r"\\.\pipe\cc-switch-quota-test-{}", std::process::id());
        let mut server = endpoint(&name, true).unwrap();
        assert!(endpoint(&name, true).is_err());
        let run = async {
            let mut bad = ClientOptions::new().open(&name).unwrap();
            server.connect().await.unwrap();
            bad.write_all(&[b'!'; REQUEST.len()]).await.unwrap();
            assert!(serve(&mut server, async { panic!("unexpected query") })
                .await
                .is_none());
            let next = endpoint(&name, false).unwrap();
            drop(bad);
            server = next;
            let mut client = ClientOptions::new().open(&name).unwrap();
            server.connect().await.unwrap();
            let data = json!({"version":1,"app":"codex","accounts":[],"manual":true});
            let read = async move {
                client.write_all(REQUEST).await.unwrap();
                let mut line = String::new();
                BufReader::new(client).read_line(&mut line).await.unwrap();
                assert!(line.ends_with('\n'));
                serde_json::from_str::<Value>(&line).unwrap()
            };
            let (sent, got) = tokio::join!(serve(&mut server, async { Some(data.clone()) }), read);
            assert_eq!(sent, Some(()));
            assert_eq!(got, data);
        };
        tokio::time::timeout(Duration::from_secs(5), run)
            .await
            .unwrap();
    }
}
