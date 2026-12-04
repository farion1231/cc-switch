//! Images use saved ChatGPT accounts, independently of the text route.
mod browser;
#[cfg(test)]
mod tests;

use super::{
    handler_context::RequestContext,
    hyper_client::ProxyResponse,
    providers::{codex_provider_uses_anthropic, CodexAdapter, ProviderAdapter},
    server::ProxyState,
    ProxyError,
};
use crate::{
    app_config::AppType, commands::CodexOAuthState, mode::stack::StackTarget, provider::Provider,
};
use axum::{
    body::Body,
    http::{Extensions, HeaderMap, Method, StatusCode},
    response::Response,
};
use bytes::Bytes;
use serde_json::{json, Value};
use tauri::Manager;

fn api_eligible(provider: &Provider) -> bool {
    !provider.uses_managed_account_auth()
        && !super::providers::is_codex_official_provider(provider)
        && !codex_provider_uses_anthropic(provider)
        && CodexAdapter.extract_auth(provider).is_some()
}

fn api_candidates(state: &ProxyState) -> Result<Vec<Provider>, ProxyError> {
    let current = crate::mode::current::provider_in_use(&state.db, &AppType::Codex)
        .map_err(|e| ProxyError::DatabaseError(e.to_string()))?;
    let mut providers: Vec<_> = state
        .db
        .get_all_providers(&AppType::Codex)
        .map_err(|e| ProxyError::DatabaseError(e.to_string()))?
        .into_values()
        .filter(api_eligible)
        .collect();
    providers.sort_by_key(|p| {
        (
            Some(&p.id) != current.as_ref().map(|p| &p.id),
            p.sort_index.unwrap_or(usize::MAX),
            p.id.clone(),
        )
    });
    Ok(providers)
}

/// Retry only rejected requests. Policy refusals and exhausted quota must not
/// launch the page adapter; an accepted or ambiguous generation is never replayed.
fn page_fallback(status: StatusCode, body: &[u8]) -> bool {
    if !matches!(status.as_u16(), 400 | 403 | 404 | 405 | 501) {
        return false;
    }
    let text = String::from_utf8_lossy(body).to_lowercase();
    if [
        "policy",
        "safety",
        "moderation",
        "content_filter",
        "refusal",
        "quota",
        "limit",
        "credits",
    ]
    .iter()
    .any(|s| text.contains(s))
    {
        return false;
    }
    matches!(status.as_u16(), 404 | 405 | 501)
        || text.contains("image_generation_not_supported")
        || text.contains("image_generation_unavailable")
        || text.contains("unsupported_plan")
        || text.contains("plan_not_supported")
        || status == StatusCode::FORBIDDEN
}

fn next_candidate(status: StatusCode, body: &[u8]) -> bool {
    let text = String::from_utf8_lossy(body).to_lowercase();
    ![
        "policy",
        "safety",
        "moderation",
        "content_filter",
        "refusal",
    ]
    .iter()
    .any(|s| text.contains(s))
        && (matches!(status.as_u16(), 401 | 402 | 429) || page_fallback(status, body))
}

async fn finish(
    state: &ProxyState,
    provider: Provider,
    headers: &HeaderMap,
    body: &Value,
    response: ProxyResponse,
) -> Result<Response, ProxyError> {
    let model = body
        .get("model")
        .and_then(Value::as_str)
        .unwrap_or("chatgpt-account")
        .to_string();
    let ctx = RequestContext::new(
        state,
        body,
        headers,
        AppType::Codex,
        "Codex",
        "codex",
        Some(StackTarget {
            provider,
            original_model: model.clone(),
            upstream_model: model,
        }),
    )
    .await?;
    super::response_processor::process_response(
        response,
        &ctx,
        state,
        &super::handler_config::CODEX_PARSER_CONFIG,
        false,
        None,
    )
    .await
}

pub(super) async fn handle(
    state: &ProxyState,
    method: Method,
    endpoint: &str,
    headers: HeaderMap,
    extensions: Extensions,
    raw: Bytes,
) -> Result<Response, ProxyError> {
    let mut headers = headers;
    headers.remove("x-openai-actor-authorization");
    let mime = headers
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("application/json");
    let multipart = mime.starts_with("multipart/form-data");
    let body: Value = if multipart {
        json!({})
    } else {
        serde_json::from_slice::<Value>(&raw)
            .map_err(|e| ProxyError::InvalidRequest(e.to_string()))?
    };
    if !body.is_object() {
        return Err(ProxyError::InvalidRequest(
            "Images request must be a JSON object".into(),
        ));
    }
    let mut last = None;
    if !crate::settings::codex_proxy_without_official_login() {
        if let Some(manager) = state
            .app_handle
            .as_ref()
            .and_then(|app| app.try_state::<CodexOAuthState>())
            .map(|s| s.0.clone())
        {
            for account in manager
                .list_accounts()
                .await
                .into_iter()
                .filter(|a| !a.reauth_required)
            {
                let Ok(token) = manager.get_valid_token_for_account(&account.id).await else {
                    continue;
                };
                let Ok(workspace) = manager.chatgpt_account_id_for_account(&account.id).await
                else {
                    continue;
                };
                let provider = Provider::with_id(
                    format!("chatgpt-image:{}", account.id),
                    account.login,
                    json!({}),
                    None,
                );
                let mut result = None;
                for prefix in ["codex", "wham"] {
                    let url = format!("https://chatgpt.com/backend-api/{prefix}{endpoint}");
                    let mut request = super::http_client::no_redirect()
                        .map_err(ProxyError::ConfigError)?
                        .request(method.clone(), url)
                        .bearer_auth(&token)
                        .header("chatgpt-account-id", &workspace)
                        .header("content-type", mime)
                        .header("accept", "application/json")
                        .body(raw.clone());
                    for name in [
                        "originator",
                        "user-agent",
                        "x-codex-image-turn-id",
                        "x-codex-turn-metadata",
                    ] {
                        if let Some(value) = headers.get(name) {
                            request = request.header(name, value);
                        }
                    }
                    let response = request
                        .send()
                        .await
                        .map_err(|_| ProxyError::Internal("Image account request failed".into()))?;
                    let status = response.status();
                    if status.is_success() {
                        return finish(
                            state,
                            provider,
                            &headers,
                            &body,
                            ProxyResponse::Reqwest(response),
                        )
                        .await;
                    }
                    let (_, _, bytes) = super::response_processor::read_decoded_body(
                        ProxyResponse::Reqwest(response),
                        "Codex images",
                        std::time::Duration::from_secs(120),
                    )
                    .await?;
                    let fallback = page_fallback(status, &bytes);
                    result = Some((status, bytes));
                    if !fallback {
                        break;
                    }
                }
                let (status, bytes) = result.expect("account endpoint was attempted");
                if page_fallback(status, &bytes) {
                    let turn = headers
                        .get("x-codex-image-turn-id")
                        .and_then(|v| v.to_str().ok())
                        .unwrap_or_default();
                    let page =
                        browser::generate(&token, &workspace, endpoint, mime, &raw, turn).await;
                    if page.status.is_success()
                        || page.submitted
                        || !next_candidate(page.status, &page.body)
                    {
                        return finish(
                            state,
                            provider,
                            &headers,
                            &body,
                            ProxyResponse::buffered(page.status, json_headers(), page.body),
                        )
                        .await;
                    }
                    last = Some((page.status, page.body));
                } else {
                    if !next_candidate(status, &bytes) {
                        return finish(
                            state,
                            provider,
                            &headers,
                            &body,
                            ProxyResponse::buffered(status, json_headers(), bytes),
                        )
                        .await;
                    }
                    last = Some((status, bytes));
                }
            }
        }
    }
    // API providers retain the existing authentication, URL rewriting and usage
    // path. A fixed target keeps image errors out of the text circuit breaker.
    for provider in api_candidates(state)? {
        if multipart {
            let adapter = CodexAdapter;
            let url = super::forwarder::standalone_image_url(&provider, endpoint)?;
            let (address, port) = {
                let status = state.status.read().await;
                (status.address.clone(), status.port)
            };
            super::upstream_guard::reject_self_forwarding(&url, &address, port).await?;
            let auth = adapter.extract_auth(&provider).ok_or_else(|| {
                ProxyError::AuthError("Image provider credentials are missing".into())
            })?;
            let mut request = super::http_client::get_for_url(&url)
                .request(method.clone(), &url)
                .header("content-type", mime)
                .body(raw.clone());
            for (name, value) in adapter.get_auth_headers(&auth)? {
                request = request.header(name, value);
            }
            let response = request
                .send()
                .await
                .map_err(|_| ProxyError::Internal("Image edit request failed".into()))?;
            if response.status().is_success() {
                return finish(
                    state,
                    provider,
                    &headers,
                    &body,
                    ProxyResponse::Reqwest(response),
                )
                .await;
            }
            let status = response.status();
            let (_, _, bytes) = super::response_processor::read_decoded_body(
                ProxyResponse::Reqwest(response),
                "Codex images",
                std::time::Duration::from_secs(120),
            )
            .await?;
            if !next_candidate(status, &bytes) {
                return finish(
                    state,
                    provider,
                    &headers,
                    &body,
                    ProxyResponse::buffered(status, json_headers(), bytes),
                )
                .await;
            }
            last = Some((status, bytes));
            continue;
        }
        let model = body
            .get("model")
            .and_then(Value::as_str)
            .unwrap_or("unknown")
            .to_string();
        let ctx = RequestContext::new(
            state,
            &body,
            &headers,
            AppType::Codex,
            "Codex",
            "codex",
            Some(StackTarget {
                provider,
                original_model: model.clone(),
                upstream_model: model,
            }),
        )
        .await?;
        match ctx
            .create_forwarder(state)
            .forward_with_retry(
                &AppType::Codex,
                method.clone(),
                endpoint,
                super::forwarder::ForwardBody::from_parsed(body.clone(), raw.clone()),
                headers.clone(),
                extensions.clone(),
                ctx.get_providers(),
            )
            .await
        {
            Ok(result) => {
                return super::response_processor::process_response(
                    result.response,
                    &ctx,
                    state,
                    &super::handler_config::CODEX_PARSER_CONFIG,
                    false,
                    result.connection_guard,
                )
                .await
            }
            Err(err) => match err.error {
                ProxyError::UpstreamError { status, ref body }
                    if StatusCode::from_u16(status).is_ok_and(|status| {
                        next_candidate(status, body.as_deref().unwrap_or_default().as_bytes())
                    }) =>
                {
                    last = Some((
                        StatusCode::from_u16(status).unwrap(),
                        Bytes::from(body.clone().unwrap_or_default()),
                    ));
                }
                error => return Err(error),
            },
        }
    }
    let (status, bytes) = last.unwrap_or((StatusCode::SERVICE_UNAVAILABLE, Bytes::from_static(br#"{"error":{"message":"Add a ChatGPT account or an OpenAI-compatible image provider to use images."}}"#)));
    Response::builder()
        .status(status)
        .header("content-type", "application/json")
        .body(Body::from(bytes))
        .map_err(|e| ProxyError::Internal(e.to_string()))
}
fn json_headers() -> HeaderMap {
    let mut headers = HeaderMap::new();
    headers.insert(
        "content-type",
        http::HeaderValue::from_static("application/json"),
    );
    headers
}
