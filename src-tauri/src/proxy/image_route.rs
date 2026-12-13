//! Pin each image request to one destination without changing the text route.
use super::{
    providers::{
        codex_provider_uses_anthropic, is_codex_official_provider, CodexAdapter, ProviderAdapter,
    },
    server::ProxyState,
    ProxyError,
};
use crate::{app_config::AppType, mode::stack::StackTarget, provider::Provider};
use axum::http::{header, HeaderMap};
use bytes::Bytes;
use serde_json::Value;

#[derive(Clone)]
pub(super) struct Multipart(pub Bytes);

pub(super) fn is_multipart(headers: &HeaderMap) -> bool {
    headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| {
            v.split(';')
                .next()
                .unwrap_or_default()
                .trim()
                .eq_ignore_ascii_case("multipart/form-data")
        })
}

fn select(
    current: Option<Provider>,
    signed_in: bool,
    paused: bool,
) -> Result<Provider, ProxyError> {
    let provider = current.ok_or(ProxyError::NoAvailableProvider)?;
    if is_codex_official_provider(&provider) {
        return Ok(provider);
    }
    if signed_in && !paused {
        // The Codex client already chose the account. The official forwarder
        // validates its authorization and enforces quota protection.
        let seed = crate::database::official_seed_for_app(&AppType::Codex)
            .ok_or(ProxyError::NoAvailableProvider)?;
        return Ok(Provider::with_id(
            seed.id.into(),
            seed.name.into(),
            serde_json::from_str(seed.settings_config_json)
                .map_err(|e| ProxyError::ConfigError(e.to_string()))?,
            None,
        ));
    }
    if provider.uses_managed_account_auth()
        || codex_provider_uses_anthropic(&provider)
        || CodexAdapter.extract_auth(&provider).is_none()
        || CodexAdapter.extract_base_url(&provider).is_err()
    {
        return Err(ProxyError::NoAvailableProvider);
    }
    Ok(provider)
}

pub(super) async fn target(
    state: &ProxyState,
    headers: &HeaderMap,
    body: &Value,
) -> Result<StackTarget, ProxyError> {
    if !body.is_object() {
        return Err(ProxyError::InvalidRequest(
            "Expected an image request object".into(),
        ));
    }
    let current = state
        .db
        .run_blocking(|db| crate::mode::current::provider_in_use(db, &AppType::Codex))
        .await
        .map_err(|e| ProxyError::DatabaseError(e.to_string()))?;
    let signed_in = headers
        .get("chatgpt-account-id")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| !v.trim().is_empty());
    let provider = select(
        current,
        signed_in,
        crate::settings::codex_proxy_without_official_login(),
    )?;
    let model = body
        .get("model")
        .and_then(Value::as_str)
        .unwrap_or("unknown")
        .to_owned();
    Ok(StackTarget {
        provider,
        original_model: model.clone(),
        upstream_model: model,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::provider::ProviderMeta;
    use serde_json::json;

    fn api() -> Provider {
        Provider::with_id(
            "text".into(),
            "Relay".into(),
            json!({"base_url":"https://relay.example/v1","auth":{"OPENAI_API_KEY":"test"}}),
            None,
        )
    }

    #[test]
    fn native_login_routes_only_images_to_the_official_endpoint() {
        let selected = select(Some(api()), true, false).unwrap();
        assert!(is_codex_official_provider(&selected));
        assert_eq!(
            CodexAdapter.extract_base_url(&selected).unwrap(),
            super::super::providers::CHATGPT_CODEX_BASE_URL
        );
        assert_eq!(select(Some(api()), true, true).unwrap().id, "text");
        assert_eq!(select(Some(api()), false, false).unwrap().id, "text");
    }

    #[test]
    fn unsupported_text_routes_never_select_an_unrelated_provider() {
        for kind in ["github_copilot", "xai_oauth", "codex_oauth", "anthropic"] {
            let mut p = api();
            p.meta = Some(ProviderMeta {
                provider_type: Some(kind.into()),
                api_format: (kind == "anthropic").then(|| kind.into()),
                ..Default::default()
            });
            assert!(select(Some(p), false, false).is_err(), "{kind}");
        }
    }

    #[tokio::test]
    async fn rejected_edit_is_sent_once_with_the_original_form_and_no_local_marker() {
        use axum::{
            body::Body,
            extract::State,
            http::{Request, StatusCode},
            routing::post,
            Router,
        };
        use std::sync::Arc;
        let calls = Arc::new(tokio::sync::Mutex::new(Vec::new()));
        let server = Router::new().route(
            "/v1/images/edits",
            post({
                let calls = calls.clone();
                move |headers: HeaderMap, bytes: Bytes| async move {
                    calls.lock().await.push((headers, bytes));
                    (StatusCode::TOO_MANY_REQUESTS, "quota")
                }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/v1", listener.local_addr().unwrap());
        let server = tokio::spawn(async move { axum::serve(listener, server).await.unwrap() });
        let db = Arc::new(crate::database::Database::memory().unwrap());
        let mut p = api();
        p.settings_config["base_url"] = json!(url);
        db.save_provider(&AppType::Codex, &p).unwrap();
        db.set_current_provider(&AppType::Codex, &p.id).unwrap();
        p.id = "other".into();
        db.save_provider(&AppType::Codex, &p).unwrap();
        let mut config = db.get_proxy_config_for_app(&AppType::Codex).await.unwrap();
        config.auto_failover_enabled = true;
        db.update_proxy_config_for_app(config).await.unwrap();
        let state = ProxyState::for_test(db.clone());
        let form = b"--abc\r\nContent-Disposition: form-data; name=\"image\"; filename=\"a.png\"\r\n\r\n\x89PNG\r\n--abc--\r\n";
        let mime = "multipart/form-data; boundary=abc";
        let request = Request::post("/v1/images/edits")
            .header(header::CONTENT_TYPE, mime)
            .header("x-openai-actor-authorization", "local-image-extension")
            .body(Body::from(form.as_slice()))
            .unwrap();
        let response = super::super::handlers::handle_images_edits(State(state.clone()), request)
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::TOO_MANY_REQUESTS);
        let calls = calls.lock().await;
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].0[header::CONTENT_TYPE], mime);
        assert!(!calls[0].0.contains_key("x-openai-actor-authorization"));
        assert_eq!(calls[0].1.as_ref(), form.as_slice());
        assert!(state.current_providers.read().await.is_empty());
        assert_eq!(
            crate::mode::current::provider_in_use(&db, &AppType::Codex)
                .unwrap()
                .unwrap()
                .id,
            "text"
        );
        server.abort();
    }
}
