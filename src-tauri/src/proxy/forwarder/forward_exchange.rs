//! Upstream exchange stage: auth/header planning, send, retries and response validation.

use super::*;

impl RequestForwarder {
    pub(super) async fn execute_forward_request<'a>(
        &self,
        request: FinalizedForwardRequest<'a>,
        retry_auto: &mut bool,
    ) -> Result<(ProxyResponse, Option<String>, Option<String>), ProxyError> {
        let FinalizedForwardRequest {
            app_type,
            method,
            provider,
            headers,
            extensions,
            adapter,
            is_copilot,
            codex_responses_to_chat,
            codex_responses_to_anthropic,
            codex_responses_to_gemini_native,
            codex_official_auth_passthrough,
            quota_request,
            auto_deadline,
            auto_route,
            copilot_request_context,
            resolved_claude_api_format,
            codex_impersonate_claude_code,
            codex_anthropic_one_m,
            url,
            opencode_conversation_fingerprint,
            outbound_model,
            filtered_body,
            request_is_streaming,
            force_identity_encoding,
            client_streaming,
            stream_mode_wire,
        } = request;

        // Codex OAuth 需要注入的 ChatGPT-Account-Id（在动态 token 获取期间填充）
        let mut codex_oauth_account_id: Option<String> = None;
        let mut should_send_codex_oauth_session_headers = false;

        // 获取认证头（提前准备，用于内联替换），同时保留仅用于日志脱敏的
        // 精确认证材料。实际日志永远不输出这些值。
        let mut log_secrets: Vec<String> = Vec::new();
        let mut auth_headers = if let Some(mut auth) = adapter.extract_auth(provider) {
            // GitHub Copilot 特殊处理：从 CopilotAuthManager 获取真实 token
            if auth.strategy == AuthStrategy::GitHubCopilot {
                let token = match &auto_route {
                    Some(route) => route.access_token.clone(),
                    None => self.copilot_access_token(provider).await?,
                };
                auth = AuthInfo::new(token, AuthStrategy::GitHubCopilot);
            }

            // Codex OAuth 特殊处理：从 CodexOAuthManager 获取真实 access_token
            if auth.strategy == AuthStrategy::CodexOAuth {
                let (token, account_id) = self.codex_oauth_access_token(provider).await?;
                auth = AuthInfo::new(token, AuthStrategy::CodexOAuth);
                should_send_codex_oauth_session_headers = true;
                codex_oauth_account_id = account_id;
            }

            // xAI OAuth: resolve a managed account token immediately before
            // sending the request.
            if auth.strategy == AuthStrategy::XaiOAuth {
                let token = self.xai_oauth_access_token(provider).await?;
                auth = AuthInfo::new(token, AuthStrategy::XaiOAuth);
            }

            for secret in std::iter::once(&auth.api_key).chain(auth.access_token.iter()) {
                if !secret.is_empty() && !log_secrets.contains(secret) {
                    log_secrets.push(secret.clone());
                }
            }

            adapter.get_auth_headers(&auth)?
        } else {
            Vec::new()
        };

        let codex_oauth_session_headers =
            if should_send_codex_oauth_session_headers && self.session_client_provided {
                build_codex_oauth_session_headers(&self.session_id)
            } else {
                Vec::new()
            };

        // 自定义 User-Agent：与 stream_check / model_fetch 共用 parse_custom_user_agent，
        // 运行时静默忽略非法值（前端在输入处给非阻断提示，不在保存时阻断）。
        // Copilot 指纹 UA 不可覆盖。
        let custom_user_agent = if is_copilot {
            None
        } else {
            provider
                .meta
                .as_ref()
                .and_then(|meta| meta.custom_user_agent_header().ok().flatten())
        };
        // Codex→Anthropic emulation: when there is no custom UA, override Codex's
        // codex_cli_rs UA with the Claude Code UA.
        let custom_user_agent = if custom_user_agent.is_none() && codex_impersonate_claude_code {
            Some(http::HeaderValue::from_static(CLAUDE_CODE_USER_AGENT))
        } else {
            custom_user_agent
        };

        // --- Copilot 优化器：动态 header 注入 ---
        if let Some(context) = copilot_request_context {
            context.apply_headers(
                &mut auth_headers,
                self.copilot_optimizer_config.request_classification,
            )?;
        }

        // 预计算上游 host 值（用于在原位替换 host header）
        let upstream_host = url
            .parse::<http::Uri>()
            .ok()
            .and_then(|u| u.authority().map(|a| a.to_string()));

        // OpenCode Go places two hard requirements on clients
        // (<https://opencode.ai/docs/go/>); satisfy both, only for its upstream.
        //
        // 1) User-Agent: a client that identifies itself is passed through
        //    untouched (Claude Code, Codex, ...). Only a request that carries no
        //    UA at all gets this fallback - the gateway sits behind Cloudflare and
        //    rejects unidentified clients (403 Access denied; a UA clears it).
        //    The fallback is therefore applied after the header loop, next to the
        //    custom UA. An explicitly configured custom UA still wins.
        let opencode_fallback_user_agent =
            if custom_user_agent.is_none() && is_opencode_upstream(upstream_host.as_deref()) {
                Some(http::HeaderValue::from_static(concat!(
                    "cc-switch/",
                    env!("CARGO_PKG_VERSION")
                )))
            } else {
                None
            };

        // 2) Session header: without `x-opencode-session` the gateway answers
        //    400 MissingSessionID. Pass it through when the client already sends
        //    one, otherwise send the most stable identity we have
        //    (`pick_opencode_session`) - a native client header, the client's
        //    session id, the conversation fingerprint, or the generated id.
        if is_opencode_upstream(upstream_host.as_deref())
            && !headers.contains_key("x-opencode-session")
        {
            let client_id = self
                .session_client_provided
                .then_some(self.session_id.as_str());
            if let Some(session) = pick_opencode_session(
                native_session_header(headers),
                client_id,
                opencode_conversation_fingerprint.as_deref(),
                &self.session_id,
            ) {
                if let Ok(value) = http::HeaderValue::from_str(&session) {
                    auth_headers.push((http::HeaderName::from_static("x-opencode-session"), value));
                }
            }
        }

        let should_send_anthropic_headers = adapter.name() == "Claude"
            && matches!(resolved_claude_api_format.as_deref(), Some("anthropic"));

        let anthropic_beta_value = anthropic_beta_value(
            headers,
            should_send_anthropic_headers,
            codex_impersonate_claude_code,
            codex_anthropic_one_m,
        );

        let mut ordered_headers = OutboundHeaderPlan {
            upstream_host,
            auth_headers: &auth_headers,
            codex_official_auth_passthrough,
            codex_impersonate_claude_code,
            codex_responses_to_anthropic,
            codex_responses_to_gemini_native,
            codex_unmanaged_upstream: matches!(app_type, AppType::Codex)
                && !provider.is_codex_oauth(),
            force_identity_encoding,
            is_copilot,
            custom_user_agent,
            opencode_fallback_user_agent,
            anthropic_beta_value,
            should_send_anthropic_headers,
            codex_oauth_session_headers,
            copilot_auto_session_token: auto_route
                .as_ref()
                .map(|route| http::HeaderValue::from_str(&route.session_token))
                .transpose()
                .map_err(|_| {
                    ProxyError::ConfigError("Invalid Copilot Auto session token".into())
                })?,
        }
        .build(headers);

        // 序列化请求体。GET/HEAD 是 idempotent/safe 方法，按 HTTP 语义不应携带 body；
        // 强行附带 JSON body 会让某些上游（如 Google Gemini 的 models.list）拒绝请求。
        let body_bytes = if matches!(method, &http::Method::GET | &http::Method::HEAD) {
            Vec::new()
        } else {
            serde_json::to_vec(&filtered_body).map_err(|e| {
                ProxyError::Internal(format!("Failed to serialize request body: {e}"))
            })?
        };

        // 确保 content-type 存在
        if !ordered_headers.contains_key(http::header::CONTENT_TYPE) {
            ordered_headers.insert(
                http::header::CONTENT_TYPE,
                http::HeaderValue::from_static("application/json"),
            );
        }

        apply_local_proxy_header_overrides(
            &mut ordered_headers,
            provider
                .meta
                .as_ref()
                .and_then(|meta| meta.local_proxy_request_overrides.as_ref()),
            is_copilot,
        );

        if matches!(app_type, AppType::Agy) {
            apply_agy_row_headers(
                &mut ordered_headers,
                crate::proxy::providers::agy::upstream_headers(provider),
            );
        }

        // 托管 OAuth 的 workspace 由账号绑定决定，覆盖客户端或本地代理配置的旧值。
        if let Some(ref account_id) = codex_oauth_account_id {
            if let Ok(value) = http::HeaderValue::from_str(account_id) {
                ordered_headers.insert("chatgpt-account-id", value);
            }
        }

        reject_proxy_placeholder_for_managed_account_upstream(&url, &ordered_headers)?;

        // 日志目标 URL 的脱敏分两种情形：
        // - 有已知密钥(log_secrets 非空)：记录脱敏后的完整 URL，剥 userinfo/query
        //   并抹掉已知密钥值，保留 host+path 便于诊断 base_url 配错路径导致的 404。
        // - 无已知密钥：凭据可能整个内嵌在 path 里且无从脱敏，只记 origin，
        //   避免默认 Info 级把形如 https://gw/<KEY>/v1 的 path 完整落盘。
        let target_for_log = if log_secrets.is_empty() {
            crate::redact_url_origin_for_log(&url)
        } else {
            crate::redact_url_for_log_with_secrets(&url, &log_secrets)
        };

        // 输出请求信息日志
        let tag = adapter.name();
        let request_model = filtered_body
            .get("model")
            .and_then(|v| v.as_str())
            .unwrap_or("<none>");
        log::info!("[{tag}] >>> 请求目标: {target_for_log} (model={request_model})");
        log::debug!(
            "[{tag}] >>> 请求体已准备: bytes={}, hash={} (content omitted)",
            body_bytes.len(),
            short_value_hash(Some(&filtered_body))
        );

        // 序列化后释放工作副本；仅在两条互斥的恢复路径上保留 `filtered_body`：
        // - Claude→Responses 带可选采样参数时，400/422 拒参可同路由去参重试一次；
        // - Codex/GrokBuild 带上游签发状态的流式请求，判流内拒绝时还要用请求体。
        let (optional_param_retry, opaque_state_request) = if adapter.name() == "Claude"
            && resolved_claude_api_format.as_deref() == Some("openai_responses")
            && (filtered_body.get("temperature").is_some() || filtered_body.get("top_p").is_some())
        {
            (Some((filtered_body, ordered_headers.clone())), None)
        } else if matches!(app_type, AppType::Codex | AppType::GrokBuild)
            && !codex_responses_to_chat
            && !codex_responses_to_anthropic
            && request_is_streaming
            && self.rectifier_config.enabled
            && carries_opaque_state(&filtered_body)
        {
            (None, Some(filtered_body))
        } else {
            (None, None)
        };

        let preserve_exact_header_case = should_preserve_exact_header_case(
            adapter.name(),
            provider,
            resolved_claude_api_format.as_deref(),
            is_copilot,
        );

        let mut response = self
            .send_upstream(
                &url,
                &target_for_log,
                method,
                ordered_headers,
                extensions,
                body_bytes,
                request_is_streaming,
                preserve_exact_header_case,
                auto_deadline,
            )
            .await?;

        // Official responses (errors included) carry the account's usage headers;
        // they feed the next request's quota check without an extra lookup.
        if let Some((token, request_model)) = &quota_request {
            crate::proxy::codex_quota_protection::observe_response(
                token,
                headers,
                request_model.as_deref(),
                response.headers(),
            );
        }

        // Some Responses gateways reject optional sampling fields; strip the
        // named field and retry the same route once before normal response handling.
        if let Some((mut retry_body, retry_headers)) = optional_param_retry {
            if matches!(response.status().as_u16(), 400 | 422) {
                let err = upstream_error(response, auto_deadline).await?;
                let field = match &err {
                    ProxyError::UpstreamError { status, body } => {
                        rejected_optional_sampling_param(*status, body.as_deref())
                    }
                    _ => None,
                }
                .filter(|field| {
                    retry_body
                        .as_object_mut()
                        .is_some_and(|object| object.remove(*field).is_some())
                });
                let Some(field) = field else {
                    return Err(err);
                };
                log::warn!(
                    "[{tag}] upstream rejected optional parameter {field}; retrying once without it"
                );
                let retry_bytes = serde_json::to_vec(&retry_body).map_err(|error| {
                    ProxyError::Internal(format!(
                        "Failed to serialize optional-parameter retry body: {error}"
                    ))
                })?;
                response = self
                    .send_upstream(
                        &url,
                        &target_for_log,
                        method,
                        retry_headers,
                        extensions,
                        retry_bytes,
                        request_is_streaming,
                        preserve_exact_header_case,
                        auto_deadline,
                    )
                    .await?;
            }
        }

        // 检查响应状态
        let status = response.status();

        if let Some(route) = &auto_route {
            if status == http::StatusCode::UNAUTHORIZED {
                if let Some(auth) = self.copilot_auth() {
                    auth.read()
                        .await
                        .invalidate_token_if_matches(&route.key.account_id, &route.access_token)
                        .await;
                }
                self.copilot_auto_sessions
                    .invalidate_if_token_matches(&route.key, &route.session_token)
                    .await;
                *retry_auto = true;
            } else if status.is_success() {
                self.copilot_auto_sessions.touch(&route.key).await;
            }
        }

        if status.is_success() {
            let mut response = self
                .validate_success_response(
                    response,
                    request_is_streaming,
                    codex_responses_to_anthropic,
                    resolved_claude_api_format.as_deref(),
                    opaque_state_request.as_ref(),
                    auto_deadline,
                )
                .await?;
            if let Some(wire) = stream_mode_wire {
                response = upstream_stream_mode::restore_client_shape(
                    response,
                    client_streaming,
                    wire,
                    Some(self.non_streaming_timeout),
                )
                .await?;
            }
            if let Some(route) = auto_route {
                if route.compaction {
                    let sessions = self.copilot_auto_sessions.clone();
                    response = response.with_success_terminal_hook(Box::new(move || {
                        Box::pin(async move {
                            sessions
                                .invalidate_if_token_matches(&route.key, &route.session_token)
                                .await;
                        })
                    }));
                }
            }
            Ok((response, resolved_claude_api_format, outbound_model))
        } else {
            Err(upstream_error(response, auto_deadline).await?)
        }
    }
}
