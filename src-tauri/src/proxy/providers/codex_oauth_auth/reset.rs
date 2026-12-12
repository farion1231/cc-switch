//! Optional redemption runs only for explicitly enrolled ChatGPT identities.
//! Never consume from quota reads, cached counts, or a default account fallback.
use super::{CodexAccountData, CodexOAuthError, CodexOAuthManager, CodexOAuthStore};
use crate::services::subscription::{codex_reset_request, CODEX_RESET_CREDITS_URL};
use chrono::{DateTime, TimeDelta, Utc};
use serde::Deserialize;
use sha2::{Digest, Sha256};

impl CodexAccountData {
    pub(super) fn reset_binding(&self) -> Option<String> {
        let workspace = self.chatgpt_account_id.as_deref()?.trim();
        if workspace.is_empty() {
            return None;
        }
        let user =
            crate::codex_config::extract_codex_id_token_user_identity(self.id_token.as_deref()?)?;
        Some(format!(
            "{:x}",
            Sha256::digest(format!("{workspace}\0{user}"))
        ))
    }

    fn reset_enabled(&self) -> bool {
        self.auto_reset_binding.is_some() && self.auto_reset_binding == self.reset_binding()
    }
}

#[derive(Deserialize)]
struct CreditList {
    credits: Vec<Credit>,
}

#[derive(Deserialize)]
struct Credit {
    id: Option<String>,
    status: Option<String>,
    reset_type: Option<String>,
    expires_at: Option<String>,
}

impl CreditList {
    fn earliest(&self, now: DateTime<Utc>) -> Option<(DateTime<Utc>, &str)> {
        self.credits
            .iter()
            .filter_map(|credit| {
                let expires = credit
                    .expires_at
                    .as_deref()?
                    .parse::<DateTime<Utc>>()
                    .ok()?;
                let id = credit.id.as_deref()?;
                (credit.status.as_deref() == Some("available")
                    && credit.reset_type.as_deref() == Some("codex_rate_limits")
                    && !id.trim().is_empty()
                    && expires > now)
                    .then_some((expires, id))
            })
            .min()
    }

    fn due(&self, now: DateTime<Utc>) -> Option<&str> {
        self.earliest(now)
            .filter(|(expires, _)| *expires <= now + TimeDelta::hours(1))
            .map(|(_, id)| id)
    }
}

#[derive(Debug, PartialEq)]
pub(crate) enum ResetCheck {
    Skipped,
    RecheckAt(DateTime<Utc>),
    Redeemed,
}

// Reuse the same idempotency key even if a response is lost or CCS restarts.
fn request_id(binding: &str, credit_id: &str) -> String {
    let digest = Sha256::digest(format!("cc-switch:codex-reset\0{binding}\0{credit_id}"));
    let mut bytes = [0; 16];
    bytes.copy_from_slice(&digest[..16]);
    uuid::Builder::from_random_bytes(bytes)
        .into_uuid()
        .to_string()
}

#[derive(Deserialize)]
struct Redemption {
    code: String,
}

impl CodexOAuthManager {
    pub(crate) async fn auto_reset_accounts(&self) -> Vec<String> {
        self.accounts
            .read()
            .await
            .values()
            .filter(|account| account.reset_enabled())
            .map(|account| account.account_id.clone())
            .collect()
    }

    pub(crate) async fn set_auto_reset(
        &self,
        id: &str,
        enabled: bool,
    ) -> Result<(), CodexOAuthError> {
        let _lifecycle = self.lifecycle_lock.read().await;
        let lock = self.get_refresh_lock(id).await;
        let _guard = lock.lock().await;
        let _persist = self.storage_lock.lock().await;
        let mut accounts = self.accounts.read().await.clone();
        let account = accounts
            .get_mut(id)
            .ok_or_else(|| CodexOAuthError::AccountNotFound(id.to_owned()))?;
        let binding = if enabled {
            Some(account.reset_binding().ok_or_else(|| {
                CodexOAuthError::ParseError("Please sign in to ChatGPT again".into())
            })?)
        } else {
            None
        };
        account.auto_reset_binding = binding.clone();
        let store = CodexOAuthStore {
            version: 2,
            accounts,
            default_account_id: self.resolve_default_account_id().await,
        };
        let content = serde_json::to_string_pretty(&store)
            .map_err(|e| CodexOAuthError::ParseError(e.to_string()))?;
        self.write_store_atomic(&content)?;
        // Publish only after the atomic write succeeds. Other accounts may
        // have refreshed while we saved the snapshot.
        if let Some(account) = self.accounts.write().await.get_mut(id) {
            account.auto_reset_binding = binding;
        }
        Ok(())
    }

    async fn reset_target(&self, id: &str) -> Option<(String, String)> {
        let accounts = self.accounts.read().await;
        let account = accounts.get(id)?;
        if !account.reset_enabled() {
            return None;
        }
        Some((
            account.auto_reset_binding.clone()?,
            account.chatgpt_account_id.clone()?,
        ))
    }

    pub(crate) async fn redeem_expiring_credit(
        &self,
        id: &str,
    ) -> Result<ResetCheck, &'static str> {
        let client = crate::proxy::http_client::no_redirect().map_err(|_| "client unavailable")?;
        self.check_reset(id, &client, CODEX_RESET_CREDITS_URL, || {
            !crate::settings::get_settings().official_quota_manual_only
        })
        .await
    }

    async fn check_reset(
        &self,
        id: &str,
        client: &reqwest::Client,
        url: &str,
        can_query: impl Fn() -> bool,
    ) -> Result<ResetCheck, &'static str> {
        let Some(target) = self.reset_target(id).await else {
            return Ok(ResetCheck::Skipped);
        };
        if !can_query() {
            return Ok(ResetCheck::Skipped);
        }
        let token = self
            .get_valid_token_for_account(id)
            .await
            .map_err(|_| "login unavailable")?;
        if !can_query() || self.reset_target(id).await.as_ref() != Some(&target) {
            return Ok(ResetCheck::Skipped);
        }
        let (binding, workspace) = &target;
        let credits = codex_reset_request(client.get(url), &token, Some(workspace))
            .send()
            .await
            .and_then(reqwest::Response::error_for_status)
            .map_err(|_| "credit lookup failed")?
            .json::<CreditList>()
            .await
            .map_err(|_| "invalid credit list")?;
        // A saved deadline only defers polling. Always fetch fresh eligibility
        // when the hour arrives, even after sleep or a clock adjustment.
        let now = Utc::now();
        let refresh = now + TimeDelta::minutes(15);
        let Some((expires, _)) = credits.earliest(now) else {
            return Ok(ResetCheck::RecheckAt(refresh));
        };
        let due_at = expires - TimeDelta::hours(1);
        if due_at > now {
            return Ok(ResetCheck::RecheckAt(refresh.min(due_at)));
        }

        // A toggle, removal or re-login may have raced the GET. Serialize only
        // the final decision and POST with account changes, never the lookup.
        let _lifecycle = self.lifecycle_lock.read().await;
        let lock = self.get_refresh_lock(id).await;
        let _guard = lock.lock().await;
        if !can_query() || self.reset_target(id).await.as_ref() != Some(&target) {
            return Ok(ResetCheck::Skipped);
        }
        let Some(credit_id) = credits.due(Utc::now()) else {
            return Ok(ResetCheck::Skipped);
        };
        let result = codex_reset_request(
            client.post(format!("{url}/consume")),
            &token,
            Some(workspace),
        )
        .json(&serde_json::json!({
            "credit_id": credit_id,
            "redeem_request_id": request_id(binding, credit_id),
        }))
        .send()
        .await
        .and_then(reqwest::Response::error_for_status)
        .map_err(|_| "redemption failed")?
        .json::<Redemption>()
        .await
        .map_err(|_| "invalid redemption result")?;
        match result.code.as_str() {
            "reset" => Ok(ResetCheck::Redeemed),
            "already_redeemed" | "nothing_to_reset" | "no_credit" => Ok(ResetCheck::Skipped),
            _ => Err("unknown redemption result"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{
        http::HeaderMap,
        routing::{get, post},
        Json, Router,
    };
    use serde_json::{json, Value};

    fn credit(id: &str, expires: DateTime<Utc>) -> Value {
        json!({"id": id, "expires_at": expires, "status": "available", "reset_type": "codex_rate_limits"})
    }

    #[test]
    fn final_hour_only() {
        let now = Utc::now();
        let at = |seconds| credit("one", now + TimeDelta::seconds(seconds));
        let list: CreditList = serde_json::from_value(json!({"credits":[at(3600)]})).unwrap();
        assert_eq!(list.due(now), Some("one"));
        let mut invalid = vec![at(3601), at(0), at(-1)];
        for (key, value) in [
            ("status", json!("redeemed")),
            ("reset_type", json!("other")),
            ("expires_at", Value::Null),
            ("expires_at", json!("unknown")),
            ("id", json!(" ")),
        ] {
            let mut row = at(10);
            row[key] = value;
            invalid.push(row);
        }
        let list: CreditList = serde_json::from_value(json!({"credits": invalid})).unwrap();
        assert_eq!(list.due(now), None);
        assert_ne!(request_id("a", "one"), request_id("b", "one"));
        assert_ne!(request_id("a", "one"), request_id("a", "two"));
    }

    #[tokio::test]
    async fn consent_is_local_persistent_and_bound_to_the_user_and_workspace() {
        let dir = tempfile::tempdir().unwrap();
        let manager = CodexOAuthManager::new(dir.path().to_owned());
        manager
            .add_test_account_with_user_identity("a", "fake", "user")
            .await
            .unwrap();
        manager
            .add_test_account_with_user_identity("b", "fake", "another")
            .await
            .unwrap();
        assert!(manager.auto_reset_accounts().await.is_empty());
        manager.set_auto_reset("a", true).await.unwrap();
        let reloaded = CodexOAuthManager::new(dir.path().to_owned());
        assert_eq!(reloaded.auto_reset_accounts().await, ["a"]);
        let mut record = reloaded.accounts.read().await["a"].clone();
        record.chatgpt_account_id = Some("other".into());
        assert!(!record.reset_enabled());
        record.chatgpt_account_id = Some("a".into());
        record.id_token = Some(crate::codex_config::test_codex_id_token("other"));
        assert!(!record.reset_enabled());
        reloaded.set_auto_reset("a", false).await.unwrap();
        assert!(CodexOAuthManager::new(dir.path().to_owned())
            .auto_reset_accounts()
            .await
            .is_empty());
    }

    #[tokio::test]
    async fn mock_redeems_only_the_earliest_credit_and_reuses_the_key_on_retry() {
        let dir = tempfile::tempdir().unwrap();
        let manager = CodexOAuthManager::new(dir.path().to_owned());
        let token = crate::codex_config::test_codex_id_token("user");
        manager
            .add_test_account_with_workspace_and_access_token(
                "local",
                "workspace",
                "fake",
                Some(&token),
            )
            .await
            .unwrap();
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let router = Router::new()
            .route(
                "/credits",
                get(|| async {
                    let now = Utc::now();
                    Json(json!({"credits": [
                        credit("later", now + TimeDelta::minutes(50)),
                        credit("soon", now + TimeDelta::minutes(10))
                    ]}))
                }),
            )
            .route(
                "/credits/consume",
                post(
                    move |headers: HeaderMap, Json(body): Json<Value>| async move {
                        tx.send((headers, body)).unwrap();
                        Json(json!({"code":"reset","windows_reset":2}))
                    },
                ),
            );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/credits", listener.local_addr().unwrap());
        let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        assert_eq!(
            manager
                .check_reset("local", &client, &url, || true)
                .await
                .unwrap(),
            ResetCheck::Skipped
        );
        manager.set_auto_reset("local", true).await.unwrap();
        let calls = std::cell::Cell::new(0);
        assert_eq!(
            manager
                .check_reset("local", &client, &url, || {
                    calls.set(calls.get() + 1);
                    calls.get() < 3
                })
                .await
                .unwrap(),
            ResetCheck::Skipped
        );
        assert!(rx.try_recv().is_err());
        for _ in 0..2 {
            assert_eq!(
                manager
                    .check_reset("local", &client, &url, || true)
                    .await
                    .unwrap(),
                ResetCheck::Redeemed
            );
        }
        let (headers, first) = rx.try_recv().unwrap();
        assert_eq!(headers["chatgpt-account-id"], "workspace");
        assert_eq!(headers["authorization"], "Bearer fake");
        assert_eq!(first["credit_id"], "soon");
        assert!(uuid::Uuid::parse_str(first["redeem_request_id"].as_str().unwrap()).is_ok());
        assert_eq!(first, rx.try_recv().unwrap().1);
        assert!(rx.try_recv().is_err());
        server.abort();
    }
}
