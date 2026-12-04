use super::*;
use crate::{database::Database, provider::ProviderMeta};
use std::sync::Arc;

#[test]
fn image_rejections_do_not_bypass_policy_or_quota() {
    for status in [400, 403, 404, 405, 501] {
        for reason in [
            "content_policy_violation",
            "safety",
            "image_generation_limit_reached",
            "insufficient_quota",
        ] {
            assert!(!page_fallback(
                StatusCode::from_u16(status).unwrap(),
                reason.as_bytes()
            ));
        }
    }
    assert!(page_fallback(StatusCode::NOT_FOUND, b"not found"));
    assert!(page_fallback(
        StatusCode::FORBIDDEN,
        b"image_generation_not_supported"
    ));
    assert!(!page_fallback(StatusCode::UNAUTHORIZED, b"invalid_token"));
    assert!(!page_fallback(StatusCode::TOO_MANY_REQUESTS, b"quota"));
    assert!(!next_candidate(
        StatusCode::INTERNAL_SERVER_ERROR,
        b"uncertain"
    ));
}

#[tokio::test]
async fn automatically_uses_an_image_api_without_changing_text_routing() {
    let capture = Arc::new(tokio::sync::Mutex::new(Vec::new()));
    let app = axum::Router::new().route(
        "/v1/images/generations",
        axum::routing::post({
            let capture = capture.clone();
            move |headers: HeaderMap, axum::Json(body): axum::Json<Value>| {
                let capture = capture.clone();
                async move {
                    capture.lock().await.push((headers, body));
                    axum::Json(json!({"created":1,"data":[{"b64_json":"aW1hZ2U="}]}))
                }
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    let db = Arc::new(Database::memory().unwrap());
    let mut text = Provider::with_id(
        "text".into(),
        "Text".into(),
        json!({"base_url":"http://127.0.0.1:1/v1","auth":{"OPENAI_API_KEY":"text-key"}}),
        None,
    );
    text.meta = Some(ProviderMeta {
        api_format: Some("anthropic".into()),
        ..Default::default()
    });
    let image = Provider::with_id(
        "image".into(),
        "Image".into(),
        json!({"base_url":format!("http://{address}/v1"),"auth":{"OPENAI_API_KEY":"image-key"}}),
        None,
    );
    db.save_provider(&AppType::Codex, &text).unwrap();
    db.save_provider(&AppType::Codex, &image).unwrap();
    db.set_current_provider(&AppType::Codex, "text").unwrap();
    let mut config = db.get_proxy_config_for_app(&AppType::Codex).await.unwrap();
    config.auto_failover_enabled = true;
    db.update_proxy_config_for_app(config).await.unwrap();
    let state = ProxyState::for_test(db.clone());
    assert_eq!(
        api_candidates(&state)
            .unwrap()
            .iter()
            .map(|p| p.id.as_str())
            .collect::<Vec<_>>(),
        ["image"]
    );
    let body = json!({"model":"gpt-image-2","prompt":"a wave","images":[{"image_url":"data:image/png;base64,eA=="}]});
    let mut headers = HeaderMap::new();
    headers.insert(
        "x-openai-actor-authorization",
        http::HeaderValue::from_static("local-image-extension"),
    );
    let result = handle(
        &state,
        Method::POST,
        "/images/generations",
        headers,
        Extensions::new(),
        Bytes::from(body.to_string()),
    )
    .await
    .unwrap();
    assert_eq!(result.status(), StatusCode::OK);
    let calls = capture.lock().await;
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].0["authorization"], "Bearer image-key");
    assert_eq!(calls[0].1, body);
    assert!(!calls[0].0.contains_key("x-openai-actor-authorization"));
    assert_eq!(
        crate::mode::current::provider_in_use(&db, &AppType::Codex)
            .unwrap()
            .unwrap()
            .id,
        "text"
    );
    assert!(state.current_providers.read().await.is_empty());
    assert!(
        db.get_proxy_config_for_app(&AppType::Codex)
            .await
            .unwrap()
            .auto_failover_enabled
    );
    server.abort();
}

#[test]
fn excludes_unsupported_managed_and_anthropic_providers() {
    for kind in ["github_copilot", "xai_oauth", "codex_oauth"] {
        let mut p = Provider::with_id(
            "p".into(),
            "P".into(),
            json!({"auth":{"OPENAI_API_KEY":"key"}}),
            None,
        );
        p.meta = Some(ProviderMeta {
            provider_type: Some(kind.into()),
            ..Default::default()
        });
        assert!(!api_eligible(&p));
    }
}
