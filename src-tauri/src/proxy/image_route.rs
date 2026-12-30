//! Pin each image request to one destination without changing the text route.
use super::{
    forwarder::{has_codex_login, PROXY_AUTH_PLACEHOLDER},
    providers::{
        codex_provider_uses_anthropic, codex_provider_uses_gemini_native,
        is_codex_official_provider, AuthStrategy, CodexAdapter, ProviderAdapter,
    },
    server::ProxyState,
    ProxyError,
};
use crate::{
    app_config::AppType,
    mode::stack::StackTarget,
    provider::{AuthBindingSource, Provider},
};
use axum::http::{header, HeaderMap};
use bytes::Bytes;
use serde_json::Value;

#[derive(Clone)]
pub(super) struct Multipart(pub Bytes);

pub(super) fn is_multipart(headers: &HeaderMap) -> bool {
    headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.split(';').next())
        .is_some_and(|mime| mime.trim().eq_ignore_ascii_case("multipart/form-data"))
}

// Keep binary parts untouched. The forwarder needs the text fields for
// quota, usage and privacy checks before sending the original form.
pub(super) async fn form_fields(headers: &HeaderMap, bytes: &Bytes) -> Result<Value, ProxyError> {
    let invalid = || ProxyError::InvalidRequest("Invalid image form".into());
    let mime = headers[header::CONTENT_TYPE]
        .to_str()
        .map_err(|_| invalid())?;
    let boundary = multer::parse_boundary(mime).map_err(|_| invalid())?;
    let stream = futures::stream::once(std::future::ready(Ok::<_, std::io::Error>(bytes.clone())));
    let mut form = multer::Multipart::new(stream, boundary);
    let mut body = serde_json::json!({});
    while let Some(field) = form.next_field().await.map_err(|_| invalid())? {
        let Some(name @ ("model" | "prompt" | "stream")) = field.name() else {
            continue;
        };
        if body.get(name).is_some() {
            return Err(invalid());
        }
        let name = name.to_owned();
        let bytes = field.bytes().await.map_err(|_| invalid())?;
        let text = std::str::from_utf8(&bytes).map_err(|_| invalid())?;
        body[&name] = if name == "stream" {
            Value::Bool(text == "true")
        } else {
            Value::from(text)
        };
    }
    Ok(body)
}

// The adapter's legacy TOML fallback scans for any base_url, including
// inactive tables. Only accept the address selected by the current card.
fn has_current_api_url(provider: &Provider) -> bool {
    let Ok(url) = CodexAdapter.extract_base_url(provider) else {
        return false;
    };
    if url.trim().is_empty() {
        return false;
    }
    let settings = &provider.settings_config;
    if settings["base_url"].is_string() || settings["baseURL"].is_string() {
        return true;
    }
    let Some(config) = settings["config"].as_str() else {
        return true;
    };
    let Ok(doc) = config.parse::<toml::Value>() else {
        return false;
    };
    crate::codex_config::active_provider_str(&doc, "base_url")
        .or_else(
            || match doc.get("model_provider").and_then(toml::Value::as_str) {
                None | Some("openai") => doc.get("openai_base_url")?.as_str(),
                _ => None,
            },
        )
        .is_some_and(|active| active.trim_end_matches('/') == url)
}

/// Whether the current Codex card can serve Images with its own API credential.
fn supports_image_api(provider: &Provider) -> bool {
    !is_codex_official_provider(provider)
        && !provider.uses_managed_account_auth()
        && provider
            .meta
            .as_ref()
            .and_then(|meta| meta.auth_binding.as_ref())
            .is_none_or(|binding| binding.source != AuthBindingSource::ManagedAccount)
        && !codex_provider_uses_anthropic(provider)
        && !codex_provider_uses_gemini_native(provider)
        && has_current_api_url(provider)
        && CodexAdapter.extract_auth(provider).is_some_and(|auth| {
            auth.strategy == AuthStrategy::Bearer && !auth.api_key.contains(PROXY_AUTH_PLACEHOLDER)
        })
}

fn select(
    current: Option<Provider>,
    headers: &HeaderMap,
    paused: bool,
) -> Result<Provider, ProxyError> {
    // Never validate one identity and forward a second one.
    if headers.get_all(header::AUTHORIZATION).iter().count() > 1
        || headers.get_all("chatgpt-account-id").iter().count() > 1
    {
        return Err(ProxyError::InvalidRequest(
            "Ambiguous Codex identity".into(),
        ));
    }
    let signed_in = headers
        .get("chatgpt-account-id")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| !v.trim().is_empty())
        && has_codex_login(headers);
    match current.ok_or(ProxyError::NoAvailableProvider)? {
        // Keep the current binding for the forwarder's live-session check.
        provider if is_codex_official_provider(&provider) => {
            if paused {
                return Err(ProxyError::CodexOfficialLoginPaused);
            }
            Ok(provider)
        }
        // The saved seed card may be bound to someone else. Use its built-in
        // definition only, with the credentials from this request.
        _ if !paused && signed_in => {
            let seed = crate::database::official_seed_for_app(&AppType::Codex)
                .ok_or(ProxyError::NoAvailableProvider)?;
            Ok(Provider::with_id(
                seed.id.into(),
                seed.name.into(),
                serde_json::from_str(seed.settings_config_json)
                    .map_err(|e| ProxyError::ConfigError(e.to_string()))?,
                None,
            ))
        }
        provider if supports_image_api(&provider) => Ok(provider),
        _ => Err(ProxyError::NoAvailableProvider),
    }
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
    let provider = select(
        current,
        headers,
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
    use crate::provider::{AuthBinding, LocalProxyRequestOverrides, ProviderMeta};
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
        let mut headers = HeaderMap::new();
        headers.insert("chatgpt-account-id", "workspace".parse().unwrap());
        for value in ["Bearer PROXY_MANAGED", "Basic token", "Bearer a b"] {
            headers.insert(header::AUTHORIZATION, value.parse().unwrap());
            assert_eq!(select(Some(api()), &headers, false).unwrap().id, "text");
        }
        headers.insert(header::AUTHORIZATION, "Bearer native".parse().unwrap());
        let selected = select(Some(api()), &headers, false).unwrap();
        assert!(is_codex_official_provider(&selected));
        assert!(!supports_image_api(&selected));
        assert!(supports_image_api(&api()));
        assert_eq!(
            CodexAdapter.extract_base_url(&selected).unwrap(),
            super::super::providers::CHATGPT_CODEX_BASE_URL
        );
        assert!(select(None, &headers, false).is_err());
        assert_eq!(select(Some(api()), &headers, true).unwrap().id, "text");
        assert!(select(None, &headers, true).is_err());
        headers.remove("chatgpt-account-id");
        assert_eq!(select(Some(api()), &headers, false).unwrap().id, "text");
        headers.append(header::AUTHORIZATION, "Bearer other".parse().unwrap());
        assert!(select(Some(api()), &headers, false).is_err());
    }

    #[test]
    fn selected_official_account_keeps_its_binding_and_honors_pause() {
        let mut headers = HeaderMap::new();
        headers.insert("chatgpt-account-id", "workspace".parse().unwrap());
        headers.insert(header::AUTHORIZATION, "Bearer native".parse().unwrap());
        let mut card = select(Some(api()), &headers, false).unwrap();
        card.id = "bound".into();
        card.meta = Some(ProviderMeta {
            auth_binding: Some(AuthBinding {
                source: AuthBindingSource::ManagedAccount,
                auth_provider: Some("codex_oauth".into()),
                account_id: Some("local".into()),
            }),
            ..Default::default()
        });
        assert_eq!(
            select(Some(card.clone()), &headers, false).unwrap().id,
            "bound"
        );
        assert!(matches!(
            select(Some(card), &headers, true),
            Err(ProxyError::CodexOfficialLoginPaused)
        ));
    }

    #[test]
    fn unsupported_text_routes_never_select_an_unrelated_provider() {
        let headers = HeaderMap::new();
        for kind in ["github_copilot", "xai_oauth", "codex_oauth"] {
            let mut p = api();
            p.meta = Some(ProviderMeta {
                provider_type: Some(kind.into()),
                ..Default::default()
            });
            assert!(select(Some(p), &headers, false).is_err(), "{kind}");
        }
        for format in ["anthropic", "gemini_native", "google-generative-ai"] {
            let mut p = api();
            p.settings_config["config"] = json!(format!("wire_api = \"{format}\""));
            assert!(select(Some(p), &headers, false).is_err(), "{format}");
        }
        let mut placeholder = api();
        placeholder.settings_config["auth"]["OPENAI_API_KEY"] = json!("PROXY_MANAGED");
        assert!(select(Some(placeholder), &headers, false).is_err());
        let mut p = api();
        let config = "model_provider = 'current'\n[model_providers.other]\n\
                      base_url = 'https://other.example'";
        p.settings_config = json!({"auth": {"OPENAI_API_KEY": "test"}, "config": config});
        assert!(select(Some(p.clone()), &headers, false).is_err());
        p.settings_config["config"] = json!(config.replace("providers.other", "providers.current"));
        assert_eq!(select(Some(p), &headers, false).unwrap().id, "text");
        assert!(select(None, &headers, false).is_err());
    }

    #[tokio::test]
    async fn image_requests_preserve_content_and_never_leak_identity_or_replay() {
        use axum::{
            body::Body,
            extract::State,
            http::{Request, StatusCode, Uri},
            routing::post,
            Router,
        };
        use std::sync::Arc;
        let calls = Arc::new(tokio::sync::Mutex::new(Vec::new()));
        let server = Router::new().route(
            "/v1/images/edits",
            post({
                let calls = calls.clone();
                move |uri: Uri, headers: HeaderMap, bytes: Bytes| async move {
                    calls.lock().await.push((headers, bytes));
                    let status = match uri.query() {
                        Some("redirect") => StatusCode::TEMPORARY_REDIRECT,
                        Some("quota") => StatusCode::TOO_MANY_REQUESTS,
                        _ => StatusCode::UNSUPPORTED_MEDIA_TYPE,
                    };
                    (
                        status,
                        [(header::LOCATION, "/v1/images/edits")],
                        "unsupported image input",
                    )
                }
            }),
        );
        let server = server.route(
            "/v1/images/generations",
            post({
                let calls = calls.clone();
                move |headers: HeaderMap, bytes: Bytes| async move {
                    calls.lock().await.push((headers, bytes));
                    axum::Json(json!({"data":[{"b64_json":"aW1hZ2U="}]}))
                }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/v1", listener.local_addr().unwrap());
        let server = tokio::spawn(async move { axum::serve(listener, server).await.unwrap() });
        let db = Arc::new(crate::database::Database::memory().unwrap());
        let mut p = api();
        p.settings_config["base_url"] = json!(url);
        p.settings_config["config"] = json!("model_provider = 'active'\n[model_providers.active.http_headers]\nx-tenant = 'team-a'\n[model_providers.other.http_headers]\nx-other = 'private'");
        p.in_failover_queue = true;
        p.meta = Some(ProviderMeta {
            custom_user_agent: Some("relay-image".into()),
            local_proxy_request_overrides: Some(LocalProxyRequestOverrides {
                headers: [("x-app-name".into(), "relay".into())].into(),
                body: Some(json!({"model":"text-model","temperature":0.5})),
            }),
            ..Default::default()
        });
        db.save_provider(&AppType::Codex, &p).unwrap();
        db.set_current_provider(&AppType::Codex, &p.id).unwrap();
        p.id = "other".into();
        db.save_provider(&AppType::Codex, &p).unwrap();
        let mut config = db.get_proxy_config_for_app(&AppType::Codex).await.unwrap();
        config.auto_failover_enabled = true;
        db.update_proxy_config_for_app(config).await.unwrap();
        let state = ProxyState::for_test(db.clone());
        let form = b"--abc\r\nContent-Disposition: form-data; name=\"model\"\r\n\r\ngpt-image\r\n\
                     --abc\r\nContent-Disposition: form-data; name=\"prompt\"\r\n\r\nalice@example.com\r\n\
                     --abc\r\nContent-Disposition: form-data; name=\"image\"; \
                     filename=\"a.png\"\r\n\r\n\x89PNG\r\n--abc--\r\n";
        let mime = "Multipart/Form-Data; boundary=\"abc\"";
        let json = json!({
            "model": "image[1m]", "prompt": "edit",
            "input": [{"role":"user","content":[{"type":"input_image","image_url":"data:abc"}]}]
        });
        let upload = || Body::from(form.as_slice());
        let unsupported = StatusCode::UNSUPPORTED_MEDIA_TYPE;
        for (query, content_type, body, status) in [
            ("", mime, upload(), unsupported),
            (
                "",
                "application/json",
                Body::from(json.to_string()),
                unsupported,
            ),
            ("?quota", mime, upload(), StatusCode::TOO_MANY_REQUESTS),
            ("?redirect", mime, upload(), StatusCode::TEMPORARY_REDIRECT),
        ] {
            let request = Request::post(format!("/v1/images/edits{query}"))
                .header(header::CONTENT_TYPE, content_type)
                .header(header::AUTHORIZATION, "Bearer PROXY_MANAGED")
                .header("chatgpt-account-id", "stale")
                .header("x-openai-actor-authorization", "local-image-extension")
                .header("x-codex-turn-metadata", "private")
                .header("x-oai-attestation", "private")
                .header(header::COOKIE, "private")
                .body(body)
                .unwrap();
            let response =
                super::super::handlers::handle_images_edits(State(state.clone()), request)
                    .await
                    .unwrap();
            assert_eq!(response.status(), status);
        }
        db.set_privacy_filter_config(&crate::proxy::types::PrivacyFilterConfig {
            enabled: true,
            ..Default::default()
        })
        .unwrap();
        let request = Request::post("/v1/images/edits")
            .header(header::CONTENT_TYPE, mime)
            .body(upload())
            .unwrap();
        let response = super::super::handlers::handle_images_edits(State(state.clone()), request)
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);

        let request = Request::post("/v1/images/generations")
            .header(header::CONTENT_TYPE, "application/json")
            .header(header::ACCEPT_ENCODING, "gzip")
            .body(Body::from(
                json!({"model":"gpt-image", "prompt":"alice@example.com", "stream":true})
                    .to_string(),
            ))
            .unwrap();
        let response =
            super::super::handlers::handle_images_generations(State(state.clone()), request)
                .await
                .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let result = axum::body::to_bytes(response.into_body(), 1024)
            .await
            .unwrap();
        assert_eq!(
            serde_json::from_slice::<Value>(&result).unwrap()["data"][0]["b64_json"],
            "aW1hZ2U="
        );
        let calls = calls.lock().await;
        assert_eq!(calls.len(), 5);
        let generated = serde_json::from_slice::<Value>(&calls[4].1).unwrap();
        assert_eq!(generated["model"], "gpt-image");
        assert_ne!(generated["prompt"], "alice@example.com");
        assert_eq!(calls[4].0[header::ACCEPT_ENCODING], "identity");
        assert_eq!(calls[0].0[header::CONTENT_TYPE], mime);
        assert_eq!(calls[0].1.as_ref(), form.as_slice());
        assert_eq!(serde_json::from_slice::<Value>(&calls[1].1).unwrap(), json);
        for (headers, _) in calls.iter() {
            assert_eq!(headers[header::AUTHORIZATION], "Bearer test");
            assert_eq!(headers[header::USER_AGENT], "relay-image");
            assert_eq!(headers["x-app-name"], "relay");
            assert_eq!(headers["x-tenant"], "team-a");
            assert!(!headers.contains_key("x-other"));
            for name in [
                "chatgpt-account-id",
                "x-openai-actor-authorization",
                "x-oai-attestation",
                "x-codex-turn-metadata",
                "cookie",
            ] {
                assert!(!headers.contains_key(name), "{name}");
            }
        }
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
