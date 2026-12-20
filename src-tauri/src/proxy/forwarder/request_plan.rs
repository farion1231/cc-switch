//! Request planning stage extracted from `forward_once`.

use super::*;

/// Fully resolved request routing and body state before protocol conversion.
pub(super) struct ForwardOncePlan<'a> {
    pub(super) app_type: &'a AppType,
    pub(super) method: &'a http::Method,
    pub(super) provider: &'a Provider,
    pub(super) headers: &'a axum::http::HeaderMap,
    pub(super) extensions: &'a Extensions,
    pub(super) adapter: &'a dyn ProviderAdapter,
    pub(super) stream_mode: Option<UpstreamStreamMode>,
    pub(super) client_streaming: bool,
    pub(super) base_url: String,
    pub(super) is_copilot: bool,
    pub(super) mapped_body: Value,
    pub(super) original_model: Option<Value>,
    pub(super) privacy_dirty: bool,
    pub(super) codex_responses_to_chat: bool,
    pub(super) codex_responses_to_anthropic: bool,
    pub(super) codex_responses_to_gemini_native: bool,
    pub(super) codex_official_auth_passthrough: bool,
    pub(super) codex_stack_request: bool,
    pub(super) quota_request: Option<(&'a str, Option<String>)>,
    pub(super) is_copilot_codex_responses: bool,
    pub(super) auto_deadline: Option<tokio::time::Instant>,
    pub(super) auto_route: Option<CopilotAutoRoute>,
    pub(super) copilot_request_context: Option<CopilotRequestContext>,
    pub(super) codex_upstream_format: Option<CodexUpstreamFormat>,
    pub(super) resolved_claude_api_format: Option<String>,
    pub(super) needs_transform: bool,
    pub(super) codex_impersonate_claude_code: bool,
    pub(super) effective_endpoint: String,
    pub(super) url: String,
    pub(super) opencode_conversation_fingerprint: Option<String>,
    pub(super) outbound_model: Option<String>,
}

impl RequestForwarder {
    pub(super) async fn prepare_forward_once<'a>(
        &self,
        attempt: &Attempt<'a>,
        body: Value,
        codex_upstream_format_out: &mut Option<CodexUpstreamFormat>,
        attempt_started: tokio::time::Instant,
        retry_auto: &mut bool,
    ) -> Result<ForwardOncePlan<'a>, ProxyError> {
        let Attempt {
            app_type,
            method,
            provider,
            endpoint,
            headers,
            extensions,
            adapter,
        } = *attempt;

        *codex_upstream_format_out = None;
        self.set_last_outbound_model(None);

        // 卡片选了上游流式模式（#10139、#8884）：在任何协议转换之前改 `stream`
        // （Gemini CLI 改端点），成功响应在下方还原成客户端要的形态。
        let stream_mode = UpstreamStreamMode::for_provider(provider)
            .filter(|_| upstream_stream_mode::is_conversation_endpoint(app_type, endpoint));
        let client_streaming = upstream_stream_mode::client_wants_streaming(endpoint, &body);
        let mut body = body;
        let stream_mode_endpoint;
        let endpoint: &str = match stream_mode {
            Some(mode) => {
                stream_mode_endpoint =
                    upstream_stream_mode::rewrite_request(mode, app_type, endpoint, &mut body);
                &stream_mode_endpoint
            }
            None => endpoint,
        };

        // 使用适配器提取 base_url
        let mut base_url = adapter.extract_base_url(provider)?;

        let is_full_url = provider
            .meta
            .as_ref()
            .and_then(|meta| meta.is_full_url)
            .unwrap_or(false)
            && !provider.is_codex_oauth()
            && !provider.is_xai_oauth()
            && !provider.is_github_copilot();

        // GitHub Copilot API 使用 /chat/completions（无 /v1 前缀）
        let is_copilot = is_managed_copilot_request(app_type, provider, &base_url);
        let copilot_request_is_streaming =
            is_copilot && is_streaming_request(endpoint, &body, headers);

        // Codex upstream conversion mode — computed early because the [1m]-suffix strip
        // below must be skipped on the Anthropic path (the marker has to survive to
        // catalog matching and to the transform's own strip+beta detection).
        let mut codex_responses_to_chat = matches!(app_type, AppType::Codex | AppType::GrokBuild)
            && crate::proxy::providers::should_convert_codex_responses_to_chat(provider, endpoint);
        let mut codex_responses_to_anthropic =
            matches!(app_type, AppType::Codex | AppType::GrokBuild)
                && crate::proxy::providers::should_convert_codex_responses_to_anthropic(
                    provider, endpoint,
                );
        let mut codex_responses_to_gemini_native =
            matches!(app_type, AppType::Codex | AppType::GrokBuild)
                && crate::proxy::providers::should_convert_codex_responses_to_gemini_native(
                    provider, endpoint,
                );
        let mut copilot_endpoint_override: Option<String> = None;
        let codex_official_auth_passthrough = matches!(app_type, AppType::Codex)
            && crate::proxy::providers::is_codex_official_provider(provider);
        let codex_stack_request = self.stack_request && matches!(app_type, AppType::Codex);
        let mut quota_request = None;

        if codex_official_auth_passthrough {
            // 暂停使用官方登录时 Codex 带的是占位 Key，没有官方凭据可透传：本地拒绝并说明
            // 怎么恢复，不发往上游。
            if crate::settings::codex_proxy_without_official_login() {
                return Err(ProxyError::CodexOfficialLoginPaused);
            }
            let (expected_chatgpt_account_id, managed_session_matches) = match provider
                .meta
                .as_ref()
                .and_then(|meta| meta.managed_account_id_for("codex_oauth"))
            {
                Some(local_account_id) => {
                    let app_handle = self.app_handle.as_ref().ok_or_else(|| {
                        ProxyError::AuthError("Codex OAuth 认证不可用（无 AppHandle）".to_string())
                    })?;
                    let codex_state = app_handle.state::<CodexOAuthState>();
                    let chatgpt_account_id = codex_state
                        .0
                        .chatgpt_account_id_for_account(&local_account_id)
                        .await
                        .map_err(|error| {
                            ProxyError::AuthError(format!("Codex OAuth 账号解析失败: {error}"))
                        })?;
                    let session_matches = match codex_bearer_access_token(headers) {
                        Some(access_token) => {
                            crate::codex_config::codex_live_auth_matches_managed_request(
                                &local_account_id,
                                access_token,
                            )
                            .map_err(|error| {
                                ProxyError::AuthError(format!("Codex OAuth 会话校验失败: {error}"))
                            })?
                        }
                        None => false,
                    };
                    (Some(chatgpt_account_id), Some(session_matches))
                }
                None => (None, None),
            };
            validate_codex_official_authorization(
                headers,
                provider,
                expected_chatgpt_account_id.as_deref(),
                managed_session_matches,
            )?;
            if method == http::Method::POST {
                let token = codex_bearer_access_token(headers).ok_or_else(|| {
                    ProxyError::AuthError(
                        "Codex official route requires a bearer token".to_string(),
                    )
                })?;
                let request_model = body.get("model").and_then(|value| value.as_str());
                crate::proxy::codex_quota_protection::admit(token, headers, request_model).await?;
                quota_request = Some((token, request_model.map(str::to_owned)));
            }
        }

        let original_model = body.get("model").cloned();
        let original_metadata = is_copilot.then(|| body.get("metadata").cloned()).flatten();

        // 应用模型映射（独立于格式转换）
        // Claude Desktop proxy 模式必须先把 Desktop 可见的 claude-* route
        // 映射成真实上游模型名，并且未知 route 要直接报错，不能使用默认模型兜底。
        // 聚合模型的请求已经解出了上游名，不再查映射表（查不到会报错，按档位回落会发错模型）。
        let mapped_body = if matches!(app_type, AppType::ClaudeDesktop) {
            if self.keeps_resolved_model() {
                crate::claude_desktop_config::normalize_upstream_request(body, provider)
            } else {
                crate::claude_desktop_config::map_proxy_request_model(body, provider)
                    .map_err(|e| ProxyError::InvalidRequest(e.to_string()))?
            }
        } else if self.keeps_resolved_model() {
            body
        } else {
            let (mapped_body, _original_model, _mapped_model) =
                crate::proxy::model_mapper::apply_model_mapping(body, provider);
            // Codex 行没有档位映射，客户端发的是路由那家的模型名：故障转移换到不认这个名字的
            // 那家时，换成它自己的模型。
            if self.maps_codex_failover_model(app_type, endpoint) {
                crate::proxy::model_mapper::map_codex_failover_model(mapped_body, provider)
            } else {
                mapped_body
            }
        };

        // 与 CCH 对齐：请求前不做 thinking 主动改写（仅保留兼容入口）
        let mut mapped_body = normalize_thinking_type(mapped_body);
        // 隐私过滤第一遍：必须在 Copilot 分类 / 合并和内容派生的请求 ID 之前
        self.apply_privacy_filter(app_type, &mut mapped_body, "client");
        let mut privacy_dirty = false;
        let is_copilot_codex_responses = matches!(app_type, AppType::Codex)
            && is_copilot
            && crate::proxy::providers::is_codex_responses_endpoint(endpoint);
        let is_copilot_claude_body = is_copilot && !matches!(app_type, AppType::Codex);

        // The OpenCode gateway wants a stable per-conversation session id (see the
        // injection site below). It has to be derived here: `mapped_body` is moved
        // by the format conversion further down.
        //
        // Only that upstream consumes it, and only when the client neither sent
        // `x-opencode-session` nor supplied a session id, so guard the work: the
        // digest serialises the system prompt plus the first user message, which
        // routinely carry files and images and can reach megabytes. The host check
        // uses `base_url` - none of the URL-construction branches below rewrites the
        // authority (the only one that replaces the host wholesale is Copilot's
        // dynamic endpoint, which points at GitHub, never opencode.ai).
        let base_url_host = base_url
            .parse::<http::Uri>()
            .ok()
            .and_then(|u| u.authority().map(|a| a.to_string()));
        let opencode_conversation_fingerprint = if !self.session_client_provided
            && !headers.contains_key("x-opencode-session")
            && native_session_header(headers).is_none()
            && is_opencode_upstream(base_url_host.as_deref())
        {
            conversation_fingerprint(&mapped_body)
        } else {
            None
        };

        // Grok Build exposes a stable client-side model profile in config.toml.
        // Route requests to the provider's real upstream model before applying
        // the optional Responses -> Chat/Anthropic bridge.
        if matches!(app_type, AppType::GrokBuild) {
            crate::proxy::providers::apply_codex_upstream_model(provider, &mut mapped_body);
        }

        // Classify before tool-result rewrites and before spending an Auto lookup on warmup.
        let run_copilot_optimizer = is_copilot_claude_body && self.copilot_optimizer_config.enabled;
        let classification = run_copilot_optimizer.then(|| {
            crate::proxy::copilot_optimizer::classify_request(
                &mapped_body,
                headers.contains_key("anthropic-beta"),
                self.copilot_optimizer_config.compact_detection,
                self.copilot_optimizer_config.subagent_detection,
            )
        });
        let warmup = self.copilot_optimizer_config.warmup_downgrade
            && classification.as_ref().is_some_and(|c| c.is_warmup);
        let auto_requested = is_copilot
            && !warmup
            && mapped_body
                .get("model")
                .and_then(Value::as_str)
                .map(crate::proxy::model_mapper::strip_one_m_suffix_for_upstream)
                == Some(crate::proxy::providers::copilot_auto::COPILOT_AUTO_VIRTUAL_MODEL_ID);
        let auto_deadline = (auto_requested
            && (is_copilot_codex_responses
                || is_copilot_auto_messages_endpoint(endpoint)
                || is_copilot_auto_chat_endpoint(endpoint)))
        .then(|| attempt_started + self.copilot_auto_timeout_budget(copilot_request_is_streaming));
        let auto_route = if let Some(deadline) = auto_deadline {
            let route = self
                .resolve_copilot_auto_route(attempt, &mapped_body, deadline, retry_auto)
                .await?;
            base_url.clone_from(&route.key.api_base);
            mapped_body["model"] = Value::String(route.model_id.clone());
            Some(route)
        } else {
            None
        };

        // Preserve the exact model authorized by /auto through protocol selection.
        if auto_route.is_none() {
            if is_copilot_claude_body {
                mapped_body =
                    crate::proxy::providers::copilot_model_map::apply_copilot_model_normalization(
                        mapped_body,
                    );
                self.apply_copilot_live_model_resolution(provider, &mut mapped_body)
                    .await;
            }
            // Keep the local [1M] marker until the Codex transport resolves the model.
            if is_copilot_claude_body
                || (!is_copilot_codex_responses && !codex_responses_to_anthropic)
            {
                mapped_body = crate::proxy::model_mapper::strip_one_m_suffix_for_upstream_from_body(
                    mapped_body,
                );
            }
        }

        // --- Copilot 优化器：分类 + 请求体优化（在格式转换之前执行） ---
        // 注意：确定性 ID 也在此处计算，因为 mapped_body 在格式转换时会被 move
        //
        // 执行顺序（与 copilot-api 对齐）：
        //   1. 先在原始 body 上分类（保留 tool_result 语义，避免误判为 user）
        //   2. 再清洗孤立 tool_result（防止上游 API 报错）
        //   3. 再合并 tool_result + text（减少 premium 计费）
        let copilot_request_context = if let Some(classification) = classification {
            log::debug!(
                "[Copilot] 优化器分类: initiator={}, is_warmup={}, is_compact={}, is_subagent={}",
                classification.initiator,
                classification.is_warmup,
                classification.is_compact,
                classification.is_subagent
            );

            // 2. 孤立 tool_result 清理 — 分类完成后再清洗
            //    防止上游 API 因不匹配的 tool_result 报错导致重试/重复计费
            // 3. Tool result 合并 — 将 [tool_result, text] 变为 [tool_result(含text)]
            //    之后再过滤一遍隐私，降级出来的文本先脱敏再参与下面的确定性请求 ID
            mapped_body = self.copilot_rewrite_tool_results(app_type, mapped_body);

            // 4. Warmup 小模型降级
            if warmup {
                log::info!(
                    "[Copilot] Warmup 请求降级到模型: {}",
                    self.copilot_optimizer_config.warmup_model
                );
                mapped_body["model"] =
                    serde_json::json!(&self.copilot_optimizer_config.warmup_model);
            }

            // 预计算确定性 Request ID（在 body 被 move 之前）
            // Session 提取优先级（与 session.rs extract_from_metadata 对齐）：
            //   1. metadata.user_id 中的 _session_ 后缀
            //   2. metadata.session_id（直接字段）
            //   3. raw metadata.user_id（整串 fallback）
            //   4. x-session-id header
            let metadata = original_metadata.as_ref();
            let session_id = metadata
                .and_then(|m| m.get("user_id"))
                .and_then(|v| v.as_str())
                .and_then(crate::proxy::session::parse_session_from_user_id)
                .or_else(|| {
                    metadata
                        .and_then(|m| m.get("session_id"))
                        .and_then(|v| v.as_str())
                        .filter(|s| !s.is_empty())
                        .map(|s| s.to_string())
                })
                .or_else(|| {
                    metadata
                        .and_then(|m| m.get("user_id"))
                        .and_then(|v| v.as_str())
                        .filter(|s| !s.is_empty())
                        .map(|s| s.to_string())
                })
                .or_else(|| {
                    headers
                        .get("x-session-id")
                        .and_then(|v| v.to_str().ok())
                        .filter(|s| !s.is_empty())
                        .map(|s| s.to_string())
                })
                .unwrap_or_default();
            let det_request_id = if self.copilot_optimizer_config.deterministic_request_id {
                Some(crate::proxy::copilot_optimizer::deterministic_request_id(
                    &mapped_body,
                    &session_id,
                ))
            } else {
                None
            };

            // 从 session ID 派生稳定的 interaction ID（同一主对话共享）
            let interaction_id =
                crate::proxy::copilot_optimizer::deterministic_interaction_id(&session_id);

            Some(CopilotRequestContext {
                classification,
                request_id: det_request_id,
                interaction_id,
            })
        } else {
            self.codex_copilot_request_context(is_copilot_codex_responses, &mapped_body)
        };

        // Codex always speaks Responses to the local proxy. Resolve the final
        // Copilot model after every model rewrite, then select only a protocol
        // that the model advertises. Messages is intentionally not supported
        // on the Codex bridge. Only auto mode may fall back from Responses to Chat.
        if is_copilot_codex_responses {
            let api_format = CodexCopilotApiFormat::from_meta(provider.meta.as_ref());
            let transport = if let Some(route) = &auto_route {
                route.transport.clone()
            } else {
                let resolved = self
                    .resolve_codex_copilot_model(provider, &mapped_body, api_format)
                    .await?;
                apply_codex_copilot_model(&mut mapped_body, resolved, api_format)?
            };
            copilot_endpoint_override = Some(transport.endpoint);
            codex_responses_to_chat = matches!(transport.protocol, CopilotProtocol::Chat);
            codex_responses_to_anthropic = false;
            codex_responses_to_gemini_native = false;
        }

        let codex_upstream_format = if matches!(app_type, AppType::Codex | AppType::GrokBuild)
            && crate::proxy::providers::is_codex_responses_endpoint(endpoint)
        {
            Some(if codex_responses_to_gemini_native {
                CodexUpstreamFormat::GeminiNative
            } else if codex_responses_to_anthropic {
                CodexUpstreamFormat::Anthropic
            } else if codex_responses_to_chat {
                CodexUpstreamFormat::ChatCompletions
            } else {
                CodexUpstreamFormat::NativeResponses
            })
        } else {
            None
        };
        *codex_upstream_format_out = codex_upstream_format;

        // GitHub Copilot 动态 endpoint 路由
        // 从 CopilotAuthManager 获取缓存的 API endpoint（支持企业版等非默认 endpoint）
        if is_copilot && !is_full_url && auto_route.is_none() {
            if let Some(auth) = self.copilot_auth() {
                let copilot_auth = auth.read().await;

                // 从 provider.meta 获取关联的 GitHub 账号 ID
                let account_id = provider
                    .meta
                    .as_ref()
                    .and_then(|m| m.managed_account_id_for("github_copilot"));

                let dynamic_endpoint = match &account_id {
                    Some(id) => copilot_auth.get_api_endpoint(id).await,
                    None => copilot_auth.get_default_api_endpoint().await,
                };

                // 只在动态 endpoint 与当前 base_url 不同时替换
                if dynamic_endpoint != base_url {
                    log::debug!(
                        "[Copilot] 使用动态 API endpoint: {} (原: {})",
                        dynamic_endpoint,
                        base_url
                    );
                    base_url = dynamic_endpoint;
                }
            }
        }
        let resolved_claude_api_format = if adapter.name() != "Claude" {
            None
        } else if let Some(route) = &auto_route {
            Some(
                match route.transport.protocol {
                    CopilotProtocol::Messages => "anthropic",
                    CopilotProtocol::Responses => "openai_responses",
                    CopilotProtocol::Chat => "openai_chat",
                }
                .to_string(),
            )
        } else {
            Some(
                self.resolve_claude_api_format(provider, &mapped_body, is_copilot)
                    .await,
            )
        };
        if adapter.name() == "Claude" {
            if let Some(api_format) = resolved_claude_api_format.as_deref() {
                // 主动剥离 thinking block — Copilot 的 OpenAI 兼容端点不识别该块，避免上游拒绝后
                // 由 rectifier 反应式重试（首次请求已消耗 quota）。原生 Messages 透传保留它们：
                // 工具循环里 Anthropic 会校验 thinking block。
                if run_copilot_optimizer
                    && self.copilot_optimizer_config.strip_thinking
                    && crate::proxy::providers::claude_api_format_needs_transform(api_format)
                {
                    mapped_body =
                        crate::proxy::copilot_optimizer::strip_thinking_blocks(mapped_body);
                }
                privacy_dirty |= crate::proxy::providers::normalize_anthropic_messages_for_provider(
                    &mut mapped_body,
                    provider,
                    api_format,
                );
                privacy_dirty |= self.apply_media_prevention(&mut mapped_body, provider) > 0;
            }
        }
        let needs_transform = match resolved_claude_api_format.as_deref() {
            Some(api_format) => {
                crate::proxy::providers::claude_api_format_needs_transform(api_format)
            }
            None => adapter.needs_transform(provider),
        };
        // Codex → Anthropic: Claude Code emulation is off by default and only
        // enabled when the user explicitly turns it on in the UI, so requests can
        // pass a gateway's "Claude Code only" fingerprint check (User-Agent /
        // anthropic-beta / x-app / system prompt first line). Defaulting to off
        // avoids leaking the Claude Code fingerprint and identity prompt to
        // general-purpose gateways.
        let codex_impersonate_claude_code = codex_responses_to_anthropic
            && provider
                .meta
                .as_ref()
                .and_then(|meta| meta.impersonate_claude_code)
                == Some(true);
        // Gemini Native embeds the model id in the request URL, so resolve the
        // provider's upstream model before building `effective_endpoint` and `url`.
        if codex_responses_to_gemini_native {
            if !self.keeps_resolved_model() {
                crate::proxy::providers::apply_codex_upstream_model(provider, &mut mapped_body);
            }
            if split_endpoint_and_query(endpoint).0.ends_with("/compact") {
                crate::proxy::providers::transform_codex_gemini::prepare_standalone_compaction(
                    &mut mapped_body,
                )?;
            }
        }

        let (effective_endpoint, passthrough_query) =
            if let Some(copilot_endpoint) = copilot_endpoint_override.as_deref() {
                rewrite_codex_endpoint_for_copilot(endpoint, copilot_endpoint)
            } else if codex_responses_to_chat {
                rewrite_codex_responses_endpoint_to_chat(endpoint)
            } else if codex_responses_to_anthropic {
                rewrite_codex_responses_endpoint_to_anthropic(endpoint)
            } else if codex_responses_to_gemini_native {
                rewrite_codex_responses_endpoint_to_gemini_native(endpoint, &mapped_body)
            } else if needs_transform && adapter.name() == "Claude" {
                let api_format = resolved_claude_api_format
                    .as_deref()
                    .unwrap_or_else(|| crate::proxy::providers::get_claude_api_format(provider));
                rewrite_claude_transform_endpoint(endpoint, api_format, is_copilot, &mapped_body)
            } else {
                (
                    endpoint.to_string(),
                    split_endpoint_and_query(endpoint)
                        .1
                        .map(ToString::to_string),
                )
            };

        let codex_chat_base_is_full_endpoint =
            codex_responses_to_chat && base_url_is_full_endpoint(&base_url, "/chat/completions");

        // Defensive fallback mirroring `codex_chat_base_is_full_endpoint`: if a user pastes
        // a base URL already ending in the Anthropic `/v1/messages` endpoint but leaves the
        // "full URL" switch off, treat it as a full endpoint so we don't double-append
        // `/v1/messages` (→ `.../v1/messages/v1/messages`, a non-retryable 400). Matches the
        // exact endpoint suffix, so prefixed gateways like `.../api/v1/messages` are covered.
        let codex_anthropic_base_is_full_endpoint =
            codex_responses_to_anthropic && base_url_is_full_endpoint(&base_url, "/v1/messages");

        let codex_standalone_endpoint = matches!(app_type, AppType::Codex)
            .then(|| CodexStandaloneEndpoint::from_effective_endpoint(&effective_endpoint))
            .flatten();
        let is_copilot_unversioned_endpoint = is_copilot
            && matches!(
                split_endpoint_and_query(&effective_endpoint).0,
                "/chat/completions" | "/responses" | "/responses/compact"
            );

        let url = if matches!(resolved_claude_api_format.as_deref(), Some("gemini_native"))
            || codex_responses_to_gemini_native
        {
            crate::proxy::gemini_url::resolve_gemini_native_url(
                &base_url,
                &effective_endpoint,
                is_full_url,
            )
        } else if is_full_url {
            if let Some(endpoint) = codex_standalone_endpoint {
                rewrite_codex_standalone_full_url(
                    &base_url,
                    passthrough_query.as_deref(),
                    endpoint,
                )?
            } else {
                append_query_to_full_url(&base_url, passthrough_query.as_deref())
            }
        } else if let Some(endpoint) = codex_standalone_endpoint
            .filter(|endpoint| endpoint.base_url_is_source_endpoint(&base_url))
        {
            // Same tolerance as `codex_chat_base_is_full_endpoint` below: a base URL
            // pasted as a complete endpoint with the full-URL switch off would
            // otherwise become `.../chat/completions/images/generations`.
            rewrite_codex_standalone_full_url(&base_url, passthrough_query.as_deref(), endpoint)?
        } else if codex_chat_base_is_full_endpoint || codex_anthropic_base_is_full_endpoint {
            append_query_to_full_url(&base_url, passthrough_query.as_deref())
        } else if is_copilot_unversioned_endpoint {
            build_copilot_unversioned_url(&base_url, &effective_endpoint)
        } else {
            adapter.build_url(&base_url, &effective_endpoint)
        };

        let (listen_address, listen_port) = {
            let status = self.status.read().await;
            (status.address.clone(), status.port)
        };
        crate::proxy::upstream_guard::reject_self_forwarding(&url, &listen_address, listen_port)
            .await?;

        // 记录映射后的出站模型名（此时 mapped_body 已完成接管映射 / [1m] 剥离 /
        // Copilot 归一化）。格式转换后若 body 仍带 model 字段会在下方刷新覆盖；
        // gemini_native 等模型在 URL 中的格式则保留此处的转换前真值。
        let outbound_model = mapped_body
            .get("model")
            .and_then(|m| m.as_str())
            .filter(|m| !m.is_empty())
            .map(str::to_string);
        self.set_last_outbound_model(outbound_model.clone());

        Ok(ForwardOncePlan {
            app_type,
            method,
            provider,
            headers,
            extensions,
            adapter,
            stream_mode,
            client_streaming,
            base_url,
            is_copilot,
            mapped_body,
            original_model,
            privacy_dirty,
            codex_responses_to_chat,
            codex_responses_to_anthropic,
            codex_responses_to_gemini_native,
            codex_official_auth_passthrough,
            codex_stack_request,
            quota_request,
            is_copilot_codex_responses,
            auto_deadline,
            auto_route,
            copilot_request_context,
            codex_upstream_format,
            resolved_claude_api_format,
            needs_transform,
            codex_impersonate_claude_code,
            effective_endpoint,
            url,
            opencode_conversation_fingerprint,
            outbound_model,
        })
    }
}

/// Request body after protocol conversion and compatibility normalization, ready for auth/header planning and sending.
pub(super) struct FinalizedForwardRequest<'a> {
    pub(super) app_type: &'a AppType,
    pub(super) method: &'a http::Method,
    pub(super) provider: &'a Provider,
    pub(super) headers: &'a axum::http::HeaderMap,
    pub(super) extensions: &'a Extensions,
    pub(super) adapter: &'a dyn ProviderAdapter,
    pub(super) is_copilot: bool,
    pub(super) codex_responses_to_chat: bool,
    pub(super) codex_responses_to_anthropic: bool,
    pub(super) codex_responses_to_gemini_native: bool,
    pub(super) codex_official_auth_passthrough: bool,
    pub(super) quota_request: Option<(&'a str, Option<String>)>,
    pub(super) auto_deadline: Option<tokio::time::Instant>,
    pub(super) auto_route: Option<CopilotAutoRoute>,
    pub(super) copilot_request_context: Option<CopilotRequestContext>,
    pub(super) resolved_claude_api_format: Option<String>,
    pub(super) codex_impersonate_claude_code: bool,
    pub(super) codex_anthropic_one_m: bool,
    pub(super) url: String,
    pub(super) opencode_conversation_fingerprint: Option<String>,
    pub(super) outbound_model: Option<String>,
    pub(super) filtered_body: Value,
    pub(super) request_is_streaming: bool,
    pub(super) force_identity_encoding: bool,
    pub(super) client_streaming: bool,
    pub(super) stream_mode_wire: Option<UpstreamWire>,
}

impl RequestForwarder {
    pub(super) async fn finalize_forward_request<'a>(
        &self,
        plan: ForwardOncePlan<'a>,
    ) -> Result<FinalizedForwardRequest<'a>, ProxyError> {
        let ForwardOncePlan {
            app_type,
            method,
            provider,
            headers,
            extensions,
            adapter,
            stream_mode,
            client_streaming,
            base_url,
            is_copilot,
            mapped_body,
            original_model,
            mut privacy_dirty,
            codex_responses_to_chat,
            codex_responses_to_anthropic,
            codex_responses_to_gemini_native,
            codex_official_auth_passthrough,
            codex_stack_request,
            quota_request,
            is_copilot_codex_responses,
            auto_deadline,
            auto_route,
            copilot_request_context,
            codex_upstream_format,
            resolved_claude_api_format,
            needs_transform,
            codex_impersonate_claude_code,
            effective_endpoint,
            url,
            opencode_conversation_fingerprint,
            mut outbound_model,
        } = plan;

        // Codex→Anthropic: when the model name carries the [1m] marker, strip the
        // suffix and add the context-1m beta header.
        let mut codex_anthropic_one_m = false;

        // 转换请求体（如果需要）
        privacy_dirty |= codex_responses_to_chat
            || codex_responses_to_anthropic
            || codex_responses_to_gemini_native
            || needs_transform;
        let mut request_body = if codex_responses_to_chat {
            let mut mapped_body = mapped_body;
            let explicit_prompt_cache_key = mapped_body
                .get("prompt_cache_key")
                .and_then(|value| value.as_str())
                .map(ToString::to_string);
            let restored = self
                .codex_chat_history
                .enrich_request(
                    &mut mapped_body,
                    self.session_client_provided
                        .then_some(self.session_id.as_str()),
                )
                .await;
            if restored > 0 {
                log::debug!(
                    "[Codex] Restored or enriched {restored} cached function call item(s) for Chat upstream"
                );
            }
            if !self.keeps_resolved_model() && !is_copilot_codex_responses {
                crate::proxy::providers::apply_codex_chat_upstream_model(
                    provider,
                    &mut mapped_body,
                );
            }
            let reasoning_config = crate::proxy::providers::resolve_codex_chat_reasoning_config(
                provider,
                &mapped_body,
            );
            // Mistral 的 Chat 端点对未知字段是 `extra_forbidden`：assistant 历史里带
            // reasoning_content 会整条 422。该字段只是 DeepSeek / Kimi 经第三方网关时的兼容
            // 约定，按端点契约优先于模型名；Claude → Chat 路径用的是同一个判断。
            let preserve_reasoning_content = !crate::proxy::providers::is_mistral_api(&base_url);
            let mut chat_body = crate::proxy::providers::transform_codex_chat::responses_to_chat_completions_with_reasoning(
                mapped_body,
                reasoning_config.as_ref(),
                preserve_reasoning_content,
            )?;
            let signature_fallbacks =
                crate::proxy::providers::codex_chat_common::fill_gemini_thought_signature_fallback(
                    &mut chat_body,
                );
            // Gemini 经 Chat 网关时工具参数落到只认字符串 enum 的旧字段，布尔 enum 会让整轮 400
            // （#9168 / #10032）。只对 Gemini 模型改写，其他模型的工具定义逐字节不变。
            let gemini_schema_tools =
                crate::proxy::providers::transform_codex_chat_gemini_schema::adapt_chat_tools_for_gemini(
                    &mut chat_body,
                );
            if gemini_schema_tools > 0 {
                log::debug!(
                    "[Codex] Dropped non-string enums from {gemini_schema_tools} tool schema(s) for a Gemini model"
                );
            }
            if signature_fallbacks > 0 {
                log::debug!(
                    "[Codex] Filled {signature_fallbacks} missing Gemini thought signature(s) with the skip placeholder"
                );
            }
            crate::proxy::providers::inject_codex_chat_prompt_cache_key(
                provider,
                &mut chat_body,
                explicit_prompt_cache_key.as_deref(),
                self.session_client_provided
                    .then_some(self.session_id.as_str()),
            );
            chat_body
        } else if codex_responses_to_anthropic {
            let mut mapped_body = mapped_body;
            if !self.keeps_resolved_model() {
                crate::proxy::providers::apply_codex_upstream_model(provider, &mut mapped_body);
            }
            // Per-provider output ceiling override. Codex does not forward its
            // `model_max_output_tokens` in the request body, so honor the value
            // configured on the provider here — it takes precedence over any
            // request-supplied `max_output_tokens` and over the default below.
            // Injecting it into the body (rather than overriding after transform)
            // lets the thinking-budget clamp size its headroom against the real
            // ceiling too. Kept per-provider to avoid a global large default that
            // would 400 on low-output-ceiling gateways.
            if let Some(max_out) = provider
                .meta
                .as_ref()
                .and_then(|meta| meta.max_output_tokens)
                .filter(|v| *v > 0)
            {
                mapped_body["max_output_tokens"] = Value::from(max_out);
            }
            // Anthropic requires max_tokens, and Codex never sends max_output_tokens,
            // so this default applies to every request without a provider override.
            let mut anthropic_body =
                crate::proxy::providers::transform_codex_anthropic::responses_request_to_anthropic(
                    mapped_body,
                    crate::proxy::providers::transform_codex_anthropic::DEFAULT_CODEX_ANTHROPIC_MAX_TOKENS,
                )?;
            // Handle the 1M-context marker [1m]: strip the model-name suffix (the
            // gateway doesn't recognize it) and set the flag so the beta header is
            // added. apply_codex_upstream_model may have just written back a model
            // name carrying [1m] from the provider config, so strip it once more on
            // the final body here.
            if let Some(model) = anthropic_body.get("model").and_then(|v| v.as_str()) {
                let stripped = crate::proxy::model_mapper::strip_one_m_suffix_for_upstream(model);
                if stripped != model {
                    codex_anthropic_one_m = true;
                    anthropic_body["model"] = Value::String(stripped.to_string());
                }
            }
            if codex_impersonate_claude_code {
                prepend_claude_code_system_prompt(&mut anthropic_body);
            }
            // Enable Anthropic prompt caching (no beta header required). Reuse the
            // configured TTL rather than silently forcing 5m on this conversion path.
            // otherwise system/tools/history are re-sent at full price every round,
            // inflating cost and first-token latency. The injector handles the
            // string→array `system` conversion and the new-breakpoint budget.
            crate::proxy::cache_injector::inject(
                &mut anthropic_body,
                &codex_anthropic_cache_config(&self.optimizer_config),
            );
            anthropic_body
        } else if codex_responses_to_gemini_native {
            crate::proxy::providers::transform_codex_gemini::responses_request_to_gemini_with_shadow(
                mapped_body,
                Some(self.gemini_shadow.as_ref()),
                Some(&provider.id),
                self.session_client_provided
                    .then_some(self.session_id.as_str()),
            )?
        } else if needs_transform {
            if adapter.name() == "Claude" {
                let api_format = resolved_claude_api_format
                    .as_deref()
                    .unwrap_or_else(|| crate::proxy::providers::get_claude_api_format(provider));
                let mut mapped_body = mapped_body;
                // 映射后的模型名不再带「省略 thinking 仍默认开思考」的语义（5.x 的
                // Fable / Mythos / Opus / Sonnet），按客户端原模型补成显式 adaptive，
                // effort 换算才不会当成关闭。
                if matches!(
                    api_format,
                    "openai_chat" | "openai_responses" | "gemini_native"
                ) {
                    crate::proxy::providers::transform::make_default_adaptive_thinking_explicit(
                        &mut mapped_body,
                        original_model.as_ref().and_then(|m| m.as_str()),
                    );
                }
                crate::proxy::providers::transform_claude_request_for_api_format(
                    mapped_body,
                    provider,
                    api_format,
                    self.session_client_provided
                        .then_some(self.session_id.as_str()),
                    Some(self.gemini_shadow.as_ref()),
                )?
            } else {
                adapter.transform_request(mapped_body, provider)?
            }
        } else {
            mapped_body
        };

        // Codex 远程压缩，以及同一线程里别家回合留下的状态（见 `codex_compaction`）。
        // Chat / Anthropic 转换在转换器里处理；这里管原样转发的两种上游：官方清掉
        // CC Switch 产出、官方一定会拒的条目，原生 Responses 第三方把压缩触发和
        // CC Switch 包装的压缩摘要改成普通消息。看不出来源的密文原样发出，被拒后由
        // `opaque_state_rectifier` 处理。请求里没有这些条目时逐字节不变。
        if matches!(app_type, AppType::Codex)
            && !codex_responses_to_chat
            && !codex_responses_to_anthropic
            && !codex_responses_to_gemini_native
        {
            if codex_official_auth_passthrough {
                if crate::proxy::providers::codex_compaction::scrub_ccswitch_state_for_official(
                    &mut request_body,
                ) {
                    privacy_dirty = true;
                    log::debug!(
                        "[Codex] Scrubbed third-party turn state before the official upstream (provider={})",
                        provider.id
                    );
                }
            } else if crate::proxy::providers::codex_compaction::prepare_native_third_party_request(
                &mut request_body,
            ) {
                privacy_dirty = true;
                log::debug!(
                    "[Codex] Rewrote compaction items for a native Responses upstream (provider={})",
                    provider.id
                );
            }

            // Kimi 会在工具调用后再吐一条空助手消息，下一轮又拒收这段历史；DeepSeek 同样
            // 拒收，别家留在同一线程里的这种排列续到它就会中（见
            // `transform_codex_responses_kimi_history`）。只对这几家上游、只在出现这种排列
            // 时改写。
            if !codex_official_auth_passthrough
                && crate::proxy::providers::transform_codex_responses_kimi_history::upstream_rejects_messages_inside_tool_calls(
                    &base_url,
                )
                && crate::proxy::providers::transform_codex_responses_kimi_history::repair_tool_history(
                    &mut request_body,
                )
            {
                log::debug!(
                    "[Codex] Reordered assistant messages inside tool-call groups (provider={})",
                    provider.id
                );
            }
            if !codex_official_auth_passthrough
                && crate::proxy::providers::transform_codex_responses_reorder::normalize_tool_output_grouping(
                    &mut request_body,
                )
            {
                log::debug!(
                    "[Codex] Regrouped tool outputs with their call batch for a native Responses upstream (provider={})",
                    provider.id
                );
            }

            // 原生 Responses 直连：历史里的 `function_call.arguments` 是模型产出的原始字符串。
            // 模型偶尔会在一个参数对象里重复写同一个键（实测 `_web_run` 的 `time` 两次），
            // 宽松解析（Codex / serde_json）取后值照常执行，但严格校验的上游（火山方舟实测）
            // 会以 `input[189].arguments ... duplicate field "time"` 拒掉整条请求；这条历史
            // 每轮都重放，线程从此不可用。只合并真正含重复键的条目，其余字节不变。
            //
            // 不按厂商收窄：Chat / Anthropic 转换路径对**所有**上游都会 canonical 化
            // `arguments`（见 `transform_codex_chat::responses_function_call_to_chat_tool_call`），
            // 原生透传只是补齐同一层规范化；按域名判断反而会漏掉中转站、BytePlus 和自定义域名。
            // 官方上游不参与：OpenAI 接受重复键，保持请求逐字节原样。
            if !codex_official_auth_passthrough {
                let repaired =
                    crate::proxy::providers::codex_responses_arguments::dedupe_duplicate_argument_keys(
                        &mut request_body,
                    );
                if repaired > 0 {
                    privacy_dirty = true;
                    log::debug!(
                        "[Codex] Merged repeated JSON keys in {repaired} replayed function_call argument object(s) (provider={})",
                        provider.id
                    );
                }
            }
        }

        // Native Responses passthrough to xAI, directly or via Copilot/Grok.
        // One gate so rebase conflicts stay here plus the isolate file, not
        // scattered across sanitizers. Flatten namespaces first; then apply
        // xAI request rewrites (schema, agent_message, unknown models).
        if matches!(app_type, AppType::Codex | AppType::GrokBuild)
            && !codex_responses_to_chat
            && !codex_responses_to_anthropic
            && !codex_responses_to_gemini_native
            && (!provider.is_github_copilot() || is_copilot_codex_responses)
        {
            privacy_dirty |= apply_native_responses_request_compat(
                provider,
                &mut request_body,
                self.keeps_resolved_model(),
            )?;
        }

        // Codex 以为在跟内置 openai 说话时才发的字段（ChatGPT 后端私有）：第三方与本地原生
        // Responses 网关收到会整条 400（#9042），去掉后和 Codex 对自定义表发的一样。
        if should_strip_codex_openai_only_fields(
            app_type,
            provider,
            codex_responses_to_chat,
            codex_responses_to_anthropic,
            codex_responses_to_gemini_native,
        ) && crate::proxy::providers::strip_codex_openai_only_request_fields(&mut request_body)
        {
            log::debug!(
                "[Codex] Dropped OpenAI-only request fields for a third-party upstream (provider={})",
                provider.id
            );
        }

        // Stack 请求发往禁用或拒收托管 `web_search` 的原生 Responses 上游时，去掉这个工具，
        // 和 Chat、Anthropic 转换丢掉托管工具是同一件事。仅检查 Stack 成员的配置和兼容性规则；
        // 路由请求和其他 Stack 请求逐字节不变。
        if codex_stack_request
            && !codex_responses_to_chat
            && !codex_responses_to_anthropic
            && !codex_responses_to_gemini_native
        {
            let request_model = request_body
                .get("model")
                .and_then(|model| model.as_str())
                .map(str::to_string);
            if crate::proxy::providers::codex_stack_upstream_rejects_web_search(
                provider,
                request_model.as_deref(),
            ) && crate::proxy::providers::strip_codex_hosted_web_search(&mut request_body)
            {
                log::debug!(
                    "[Codex] Dropped hosted web_search for a stacked model (provider={})",
                    provider.id
                );
            }
        }

        // Moonshot / Kimi Chat Completions reject `$ref` nodes that carry sibling
        // keywords, which Codex Desktop's built-in tool schemas do (#6867). Move
        // each such `$ref` into `allOf` for that upstream only; every other
        // provider keeps byte-identical tool schemas (prompt-cache prefix intact).
        if codex_responses_to_chat
            && crate::proxy::providers::transform_codex_chat_moonshot_schema::upstream_requires_ref_sibling_all_of(
                &base_url,
            )
        {
            let rewritten =
                crate::proxy::providers::transform_codex_chat_moonshot_schema::wrap_ref_siblings_in_chat_tools(
                    &mut request_body,
                );
            if rewritten > 0 {
                log::debug!(
                    "[Codex] Moved `$ref` siblings into allOf for {rewritten} tool schema(s) (Moonshot upstream, provider={})",
                    provider.id
                );
            }
        }

        if matches!(app_type, AppType::Codex | AppType::GrokBuild) {
            privacy_dirty |= self.apply_media_prevention(&mut request_body, provider) > 0;
        }

        // 过滤私有参数（以 `_` 开头的字段），防止内部信息泄露到上游
        // 默认使用空白名单，过滤所有 _ 前缀字段
        let mut filtered_body = request_body;
        if !is_copilot {
            if let Some(overrides) = provider
                .meta
                .as_ref()
                .and_then(|meta| meta.local_proxy_request_overrides.as_ref())
            {
                let redacted_overrides;
                let overrides = if self.privacy_filter.enabled && overrides.body.is_some() {
                    redacted_overrides = self.privacy_filtered_overrides(app_type, overrides);
                    &redacted_overrides
                } else {
                    overrides
                };
                privacy_dirty |= apply_local_proxy_body_overrides(&mut filtered_body, overrides);
            }
        }
        // 请求体到这里定稿；之后只读不改（日志哈希、序列化）
        let mut filtered_body = prepare_upstream_request_body(filtered_body);
        if privacy_dirty {
            self.apply_privacy_filter(app_type, &mut filtered_body, "upstream");
        }
        // 出站 body 定稿后刷新真值（覆盖 Codex chat 上游模型覆写、转换层模型改写）
        if let Some(m) = filtered_body
            .get("model")
            .and_then(|m| m.as_str())
            .filter(|m| !m.is_empty())
        {
            outbound_model = Some(m.to_string());
        }
        self.set_last_outbound_model(outbound_model.clone());
        log_prompt_cache_trace(
            app_type,
            provider,
            &effective_endpoint,
            resolved_claude_api_format.as_deref(),
            &filtered_body,
            self.session_client_provided,
        );
        // 选了模式时以它为准：客户端的 `Accept: text/event-stream` 头会原样带给
        // 上游，不能让它把强制非流式的请求又算成流式（超时按流式首包算）。
        let request_is_streaming = match stream_mode {
            Some(mode) => mode.upstream_streaming(),
            None => is_streaming_request(&effective_endpoint, &filtered_body, headers),
        };
        // 还原响应要读正文，压缩过的上游响应省得再解一遍。
        let force_identity_encoding = needs_transform
            || codex_responses_to_chat
            || codex_responses_to_anthropic
            || codex_responses_to_gemini_native
            || request_is_streaming
            || stream_mode.is_some();
        let stream_mode_wire = stream_mode.and_then(|_| {
            stream_mode_wire(
                app_type,
                resolved_claude_api_format.as_deref(),
                codex_upstream_format,
                &effective_endpoint,
            )
        });

        Ok(FinalizedForwardRequest {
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
        })
    }
}
