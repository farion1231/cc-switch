//! Outbound header policy: auth checks, fingerprint stripping and local overrides.

use super::*;

pub(super) fn codex_bearer_access_token(headers: &http::HeaderMap) -> Option<&str> {
    let authorization = headers
        .get(http::header::AUTHORIZATION)?
        .to_str()
        .ok()?
        .trim();
    let mut parts = authorization.split_whitespace();
    let scheme = parts.next()?;
    let token = parts.next()?;
    if !scheme.eq_ignore_ascii_case("bearer") || token.is_empty() || parts.next().is_some() {
        return None;
    }
    Some(token)
}

pub(super) fn validate_codex_official_authorization(
    headers: &http::HeaderMap,
    provider: &Provider,
    expected_chatgpt_account_id: Option<&str>,
    managed_session_matches: Option<bool>,
) -> Result<(), ProxyError> {
    let authorization = headers
        .get(http::header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .map(str::trim);
    match authorization {
        None | Some("") => Err(ProxyError::AuthError(
            "Codex 官方登录不可用，请先在 Codex 中完成 ChatGPT 登录".to_string(),
        )),
        // 带占位 Key 的请求有两种来源：没重载配置的 Codex 进程；或切换前用第三方供应商建的
        // 旧会话（Codex 按会话记下的 provider 走休眠的 custom 表，重启也还是它）。
        Some(value) if value.contains(PROXY_AUTH_PLACEHOLDER) => Err(ProxyError::AuthError(
            "已切换到 OpenAI 官方供应商，但这个请求仍按第三方供应商的配置发出。如果这是切换前用第三方供应商创建的旧会话，它会一直沿用原供应商，重启也无效，请新建会话继续；否则请重启 Codex 以加载官方登录配置".to_string(),
        )),
        Some(_) => {
            let managed_account_id = provider
                .meta
                .as_ref()
                .and_then(|meta| meta.managed_account_id_for("codex_oauth"))
                .map(|account_id| account_id.trim().to_string())
                .filter(|account_id| !account_id.is_empty());
            if managed_account_id.is_some() {
                let request_account_id = headers
                    .get("chatgpt-account-id")
                    .and_then(|value| value.to_str().ok())
                    .map(str::trim)
                    .filter(|account_id| !account_id.is_empty());
                if request_account_id != expected_chatgpt_account_id
                    || managed_session_matches != Some(true)
                {
                    return Err(ProxyError::AuthError(
                        "当前 Codex 会话未加载所选 ChatGPT 账号，请重启 Codex 或新建会话后重试"
                            .to_string(),
                    ));
                }
            }
            Ok(())
        }
    }
}

/// Claude Code client fingerprint (used for Codex→Anthropic emulation to pass a
/// gateway's "Claude Code only" check).
pub(super) const CLAUDE_CODE_USER_AGENT: &str = "claude-cli/1.0.119 (external, cli)";

pub(super) fn is_codex_client_fingerprint_header(key_str: &str) -> bool {
    matches!(
        key_str,
        "originator"
            | "session_id"
            | "session-id"
            | "thread-id"
            | "conversation_id"
            | "chatgpt-account-id"
            | "x-client-request-id"
            | "openai-beta"
            | "openai-organization"
            | "openai-project"
            // Codex 内置 openai 的固定请求头（值是 Codex 版本号）。
            | "version"
    ) || key_str.starts_with("x-stainless-")
        || key_str.starts_with("x-codex-")
        // ChatGPT 登录态下 Codex 每个请求都带：`x-oai-attestation`（设备证明）、
        // `x-openai-fedramp`、`x-openai-account-routing-override`、`x-openai-memgen-request`、
        // `x-openai-internal-codex-responses-lite`、`x-responsesapi-include-timing-metrics`。
        || key_str.starts_with("x-oai-")
        || key_str.starts_with("x-openai-")
        || key_str.starts_with("x-responsesapi-")
}

/// Decide whether a Codex fingerprint header must be removed before the request
/// reaches an upstream.
///
/// Anthropic conversion removes the Codex client fingerprint. Otherwise, Routing
/// and Stack requests to third parties drop only ChatGPT account identity
/// ([`is_chatgpt_identity_header`]). Session and client headers stay available for
/// cache routing and protocol negotiation in both modes.
pub(super) fn should_strip_codex_client_fingerprint_header(
    key_str: &str,
    codex_responses_to_anthropic: bool,
    codex_official_auth_passthrough: bool,
    codex_unmanaged_upstream: bool,
) -> bool {
    if codex_responses_to_anthropic {
        return is_codex_client_fingerprint_header(key_str);
    }

    codex_unmanaged_upstream
        && !codex_official_auth_passthrough
        && is_chatgpt_identity_header(key_str)
}

/// 只有带着 ChatGPT 登录的内置 openai 才会发的请求头：账号、组织 / 项目、设备证明和
/// 内置 openai 的固定版本头。会话、客户端标识（`session_id`、`originator`、`x-codex-*`）
/// 任何 Codex 客户端都发，不在其中。
pub(super) fn is_chatgpt_identity_header(key_str: &str) -> bool {
    matches!(
        key_str,
        "chatgpt-account-id" | "openai-organization" | "openai-project" | "version"
    ) || key_str.starts_with("x-oai-")
        || key_str.starts_with("x-openai-")
        || key_str.starts_with("x-responsesapi-")
}

pub(super) fn build_codex_oauth_session_headers(
    session_id: &str,
) -> Vec<(http::HeaderName, http::HeaderValue)> {
    let session_id = session_id.trim();
    if session_id.is_empty() {
        return Vec::new();
    }

    let mut headers = Vec::new();
    if let Ok(value) = http::HeaderValue::from_str(session_id) {
        headers.push((http::HeaderName::from_static("session_id"), value.clone()));
        headers.push((http::HeaderName::from_static("x-client-request-id"), value));
    }

    let window_id = format!("{session_id}:0");
    if let Ok(value) = http::HeaderValue::from_str(&window_id) {
        headers.push((http::HeaderName::from_static("x-codex-window-id"), value));
    }

    headers
}

pub(super) fn reject_proxy_placeholder_for_managed_account_upstream(
    url: &str,
    headers: &http::HeaderMap,
) -> Result<(), ProxyError> {
    if !is_managed_account_upstream_url(url) || !headers_contain_proxy_placeholder(headers) {
        return Ok(());
    }

    Err(ProxyError::AuthError(
        "Managed account proxy auth was not resolved; PROXY_MANAGED must not be sent upstream"
            .to_string(),
    ))
}

pub(super) fn is_managed_account_upstream_url(url: &str) -> bool {
    let Ok(uri) = url.parse::<http::Uri>() else {
        return false;
    };

    let Some(host) = uri.host().map(str::to_ascii_lowercase) else {
        return false;
    };

    host == "githubcopilot.com"
        || host.ends_with(".githubcopilot.com")
        || (host == "chatgpt.com" && uri.path().starts_with("/backend-api/codex"))
        || (host == "api.x.ai" && uri.path().starts_with("/v1/"))
}

pub(super) fn headers_contain_proxy_placeholder(headers: &http::HeaderMap) -> bool {
    headers.values().any(|value| {
        value
            .to_str()
            .map(|value| value.contains(PROXY_AUTH_PLACEHOLDER))
            .unwrap_or(false)
    })
}

pub(super) fn should_preserve_exact_header_case(
    adapter_name: &str,
    provider: &Provider,
    resolved_claude_api_format: Option<&str>,
    is_copilot: bool,
) -> bool {
    if matches!(adapter_name, "Codex" | "Gemini") {
        return false;
    }

    if is_copilot || provider.is_codex_oauth() || provider.is_xai_oauth() {
        return false;
    }

    matches!(resolved_claude_api_format, None | Some("anthropic"))
}

#[cfg(test)]
pub(super) fn should_force_identity_encoding(
    endpoint: &str,
    body: &Value,
    headers: &axum::http::HeaderMap,
) -> bool {
    is_streaming_request(endpoint, body, headers)
}

/// Send the `http_headers` the selected Codex provider configures, as Codex itself
/// would in direct mode. The shared local provider table does not carry them, since
/// aggregation and failover pick the provider per request.
pub(super) fn apply_codex_provider_header_overrides(
    headers: &mut http::HeaderMap,
    provider: &Provider,
    official_passthrough: bool,
    is_copilot: bool,
) {
    // The client sends the route's image-tool marker with every request, whichever
    // provider (official accounts included) this one was dispatched to.
    headers.remove(crate::live::project::codex::ACTOR_AUTHORIZATION_HEADER);
    if official_passthrough {
        return;
    }
    let Some(config) = provider
        .settings_config
        .get("config")
        .and_then(Value::as_str)
    else {
        return;
    };
    let Ok(config) = config.parse::<toml::Value>() else {
        return;
    };
    let Some(configured_headers) = config
        .get("model_provider")
        .and_then(toml::Value::as_str)
        .and_then(|active| config.get("model_providers")?.get(active))
        .and_then(|active| active.get("http_headers"))
        .and_then(toml::Value::as_table)
    else {
        return;
    };
    let overrides = LocalProxyRequestOverrides {
        headers: configured_headers
            .iter()
            .filter_map(|(name, value)| Some((name.clone(), value.as_str()?.to_string())))
            .collect(),
        body: None,
    };
    apply_local_proxy_header_overrides(headers, Some(&overrides), is_copilot);
}

pub(crate) fn apply_local_proxy_header_overrides(
    headers: &mut http::HeaderMap,
    overrides: Option<&LocalProxyRequestOverrides>,
    is_copilot: bool,
) {
    if is_copilot {
        return;
    }

    let Some(header_overrides) = overrides.map(|overrides| &overrides.headers) else {
        return;
    };

    for (raw_name, raw_value) in header_overrides {
        let header_name = raw_name.trim().to_ascii_lowercase();
        if header_name.is_empty() {
            log::warn!("[LocalProxyOverrides] Ignoring header override with empty name");
            continue;
        }

        let Ok(name) = http::HeaderName::from_bytes(header_name.as_bytes()) else {
            log::warn!("[LocalProxyOverrides] Ignoring invalid header override name: {raw_name}");
            continue;
        };

        if is_protected_local_proxy_override_header(&name) {
            log::debug!(
                "[LocalProxyOverrides] Ignoring protected header override: {}",
                name.as_str()
            );
            continue;
        }

        let Ok(value) = http::HeaderValue::from_str(raw_value) else {
            log::warn!(
                "[LocalProxyOverrides] Ignoring invalid header override value for {}",
                name.as_str()
            );
            continue;
        };

        headers.insert(name, value);
    }
}

/// Antigravity 行里用户配的请求头（`gateway.customHeaders`）。直连时 agy 原样发出去，
/// 路由模式下由代理补上，同名的盖过已有的。传输类的头不让改；鉴权头里只放行
/// `x-goog-api-key`：直连时用户填了它，CC Switch 就不再写自己的，这里保持同样的结果。
pub(super) fn apply_agy_row_headers(headers: &mut http::HeaderMap, row: Vec<(String, String)>) {
    for (raw_name, raw_value) in row {
        let Ok(name) = http::HeaderName::from_bytes(raw_name.to_ascii_lowercase().as_bytes())
        else {
            log::warn!("[Agy] Ignoring invalid custom header name: {raw_name}");
            continue;
        };
        if name.as_str() != "x-goog-api-key" && is_protected_local_proxy_override_header(&name) {
            log::debug!("[Agy] Ignoring protected custom header: {}", name.as_str());
            continue;
        }
        let Ok(value) = http::HeaderValue::from_str(&raw_value) else {
            log::warn!(
                "[Agy] Ignoring invalid custom header value for {}",
                name.as_str()
            );
            continue;
        };
        headers.insert(name, value);
    }
}

pub(super) fn is_protected_local_proxy_override_header(name: &http::HeaderName) -> bool {
    matches!(
        name.as_str(),
        "host"
            | "content-length"
            | "transfer-encoding"
            | "connection"
            | "proxy-authorization"
            | "proxy-authenticate"
            | "te"
            | "trailer"
            | "upgrade"
            | "accept-encoding"
            | "content-type"
            | "authorization"
            | "x-api-key"
            | "x-goog-api-key"
            | "chatgpt-account-id"
            | "session_id"
            | "copilot-session-token"
            | "x-client-request-id"
            | "x-codex-window-id"
            | "x-forwarded-host"
            | "x-forwarded-port"
            | "x-forwarded-proto"
            | "forwarded"
            | "cf-connecting-ip"
            | "cf-ipcountry"
            | "cf-ray"
            | "cf-visitor"
            | "true-client-ip"
            | "fastly-client-ip"
            | "x-azure-clientip"
            | "x-azure-fdid"
            | "x-azure-ref"
            | "akamai-origin-hop"
            | "x-akamai-config-log-detail"
            | "x-request-id"
            | "x-correlation-id"
            | "x-trace-id"
            | "x-amzn-trace-id"
            | "x-b3-traceid"
            | "x-b3-spanid"
            | "x-b3-parentspanid"
            | "x-b3-sampled"
            | "traceparent"
            | "tracestate"
    )
}

/// The `anthropic-beta` value to send. A native Anthropic route always
/// carries the `claude-code` marker (prepended to the client's value when it is
/// missing); Codex→Anthropic gets the emulation and `[1m]` markers it needs.
pub(super) fn anthropic_beta_value(
    headers: &http::HeaderMap,
    should_send_anthropic_headers: bool,
    codex_impersonate_claude_code: bool,
    codex_anthropic_one_m: bool,
) -> Option<String> {
    if should_send_anthropic_headers {
        const CLAUDE_CODE_BETA: &str = "claude-code-20250219";
        Some(if let Some(beta) = headers.get("anthropic-beta") {
            if let Ok(beta_str) = beta.to_str() {
                if beta_str.contains(CLAUDE_CODE_BETA) {
                    beta_str.to_string()
                } else {
                    format!("{CLAUDE_CODE_BETA},{beta_str}")
                }
            } else {
                CLAUDE_CODE_BETA.to_string()
            }
        } else {
            CLAUDE_CODE_BETA.to_string()
        })
    } else if codex_impersonate_claude_code || codex_anthropic_one_m {
        // Codex→Anthropic: emulation injects the claude-code marker; a [1m]
        // model injects the context-1m marker.
        let mut betas: Vec<&str> = Vec::new();
        if codex_impersonate_claude_code {
            betas.push("claude-code-20250219");
        }
        if codex_anthropic_one_m {
            betas.push("context-1m-2025-08-07");
        }
        Some(betas.join(","))
    } else {
        None
    }
}

/// Copilot fingerprint headers. `get_auth_headers` injects them for a Copilot
/// provider, so the client's copies are dropped.
const COPILOT_FINGERPRINT_HEADERS: &[&str] = &[
    "user-agent",
    "editor-version",
    "editor-plugin-version",
    "copilot-integration-id",
    "x-github-api-version",
    "openai-intent",
    // 新增 headers
    "x-initiator",
    "x-interaction-type",
    "x-interaction-id",
    "x-vscode-user-agent-library-version",
    "x-request-id",
    "x-agent-task-id",
];

/// What `forward` decided about one outbound request that shapes its headers.
pub(super) struct OutboundHeaderPlan<'a> {
    /// Authority of the upstream URL; replaces the client's `host` in place.
    pub(super) upstream_host: Option<String>,
    pub(super) auth_headers: &'a [(http::HeaderName, http::HeaderValue)],
    pub(super) codex_official_auth_passthrough: bool,
    pub(super) codex_impersonate_claude_code: bool,
    pub(super) codex_responses_to_anthropic: bool,
    pub(super) codex_responses_to_gemini_native: bool,
    /// A Codex request whose upstream is not a managed ChatGPT account.
    pub(super) codex_unmanaged_upstream: bool,
    pub(super) force_identity_encoding: bool,
    pub(super) is_copilot: bool,
    pub(super) custom_user_agent: Option<http::HeaderValue>,
    pub(super) opencode_fallback_user_agent: Option<http::HeaderValue>,
    pub(super) anthropic_beta_value: Option<String>,
    pub(super) should_send_anthropic_headers: bool,
    pub(super) codex_oauth_session_headers: Vec<(http::HeaderName, http::HeaderValue)>,
    /// A session token resolved for this managed Copilot Auto request.
    pub(super) copilot_auto_session_token: Option<http::HeaderValue>,
}

impl OutboundHeaderPlan<'_> {
    /// The outbound headers in the client's order: managed headers replace the
    /// client's copy in place, and the ones the client did not send are appended.
    pub(super) fn build(self, headers: &http::HeaderMap) -> http::HeaderMap {
        let mut ordered_headers = http::HeaderMap::new();
        let mut saw_auth = false;
        let mut saw_accept_encoding = false;
        let mut saw_accept = false;
        let mut saw_user_agent = false;
        let mut saw_anthropic_beta = false;
        let mut saw_anthropic_version = false;

        for (key, value) in headers {
            let key_str = key.as_str();

            if self.is_copilot && key_str == "copilot-session-token" {
                continue;
            }

            // --- host — 原位替换为上游 host（保持客户端原始位置） ---
            if key_str.eq_ignore_ascii_case("host") {
                if let Some(ref host_val) = self.upstream_host {
                    if let Ok(hv) = http::HeaderValue::from_str(host_val) {
                        ordered_headers.append(key.clone(), hv);
                    }
                }
                continue;
            }

            // --- 连接 / 追踪 / CDN 类 — 无条件跳过 ---
            if matches!(
                key_str,
                "content-length"
                    | "transfer-encoding"
                    | "x-forwarded-host"
                    | "x-forwarded-port"
                    | "x-forwarded-proto"
                    | "forwarded"
                    | "cf-connecting-ip"
                    | "cf-ipcountry"
                    | "cf-ray"
                    | "cf-visitor"
                    | "true-client-ip"
                    | "fastly-client-ip"
                    | "x-azure-clientip"
                    | "x-azure-fdid"
                    | "x-azure-ref"
                    | "akamai-origin-hop"
                    | "x-akamai-config-log-detail"
                    | "x-request-id"
                    | "x-correlation-id"
                    | "x-trace-id"
                    | "x-amzn-trace-id"
                    | "x-b3-traceid"
                    | "x-b3-spanid"
                    | "x-b3-parentspanid"
                    | "x-b3-sampled"
                    | "traceparent"
                    | "tracestate"
            ) {
                continue;
            }

            // --- 认证类 — 用 adapter 提供的认证头替换（在原始位置） ---
            if key_str.eq_ignore_ascii_case("authorization")
                || key_str.eq_ignore_ascii_case("x-api-key")
                || key_str.eq_ignore_ascii_case("x-goog-api-key")
            {
                // Codex official account cards deliberately keep credentials
                // out of provider storage. `requires_openai_auth = true` makes
                // Codex send the active ChatGPT authorization, which must reach
                // the official upstream unchanged. Other credential headers
                // are still discarded.
                if self.codex_official_auth_passthrough
                    && key_str.eq_ignore_ascii_case("authorization")
                {
                    saw_auth = true;
                    ordered_headers.append(key.clone(), value.clone());
                    continue;
                }
                if !saw_auth {
                    saw_auth = true;
                    for (ah_name, ah_value) in self.auth_headers {
                        ordered_headers.append(ah_name.clone(), ah_value.clone());
                    }
                }
                continue;
            }

            // --- x-app — during Codex→Anthropic emulation, `cli` is injected uniformly below ---
            if self.codex_impersonate_claude_code && key_str.eq_ignore_ascii_case("x-app") {
                continue;
            }

            // Anthropic conversion drops the Codex fingerprint; Routing and Stack
            // requests to other third-party upstreams drop only ChatGPT account
            // identity, preserving session headers used for cache affinity.
            if should_strip_codex_client_fingerprint_header(
                key_str,
                self.codex_responses_to_anthropic || self.codex_responses_to_gemini_native,
                self.codex_official_auth_passthrough,
                self.codex_unmanaged_upstream,
            ) {
                continue;
            }

            // --- accept — force application/json on the Codex→Anthropic path ---
            // The Codex CLI sends `Accept: text/event-stream`, whereas a native
            // Anthropic client sends `application/json` (streaming is driven by
            // the body's stream:true). Strict Anthropic gateways return 406 Not
            // Acceptable for an event-stream Accept, so normalize it here.
            if self.codex_responses_to_anthropic && key_str.eq_ignore_ascii_case("accept") {
                if !saw_accept {
                    saw_accept = true;
                    ordered_headers.append(
                        http::header::ACCEPT,
                        http::HeaderValue::from_static("application/json"),
                    );
                }
                continue;
            }

            // --- accept-encoding — transform / SSE 路径强制 identity，其余保留原值 ---
            if key_str.eq_ignore_ascii_case("accept-encoding") {
                if !saw_accept_encoding {
                    saw_accept_encoding = true;
                    if self.force_identity_encoding {
                        ordered_headers.append(
                            http::header::ACCEPT_ENCODING,
                            http::HeaderValue::from_static("identity"),
                        );
                    } else {
                        ordered_headers.append(key.clone(), value.clone());
                    }
                }
                continue;
            }

            // --- user-agent: provider-level override for local proxy routing ---
            if !self.is_copilot && key_str.eq_ignore_ascii_case("user-agent") {
                if !saw_user_agent {
                    saw_user_agent = true;
                    if let Some(ref ua) = self.custom_user_agent {
                        ordered_headers.append(http::header::USER_AGENT, ua.clone());
                    } else {
                        ordered_headers.append(key.clone(), value.clone());
                    }
                }
                continue;
            }

            // --- anthropic-beta — 用重建值替换（确保含 claude-code 标记） ---
            if key_str.eq_ignore_ascii_case("anthropic-beta") {
                if !saw_anthropic_beta {
                    saw_anthropic_beta = true;
                    if let Some(ref beta_val) = self.anthropic_beta_value {
                        if let Ok(hv) = http::HeaderValue::from_str(beta_val) {
                            ordered_headers.append("anthropic-beta", hv);
                        }
                    }
                }
                continue;
            }

            // --- anthropic-version — 透传客户端值 ---
            if key_str.eq_ignore_ascii_case("anthropic-version") {
                if self.should_send_anthropic_headers {
                    saw_anthropic_version = true;
                    ordered_headers.append(key.clone(), value.clone());
                }
                continue;
            }

            // --- Copilot 指纹头 — 跳过（由 auth_headers 提供） ---
            if self.is_copilot
                && COPILOT_FINGERPRINT_HEADERS
                    .iter()
                    .any(|h| key_str.eq_ignore_ascii_case(h))
            {
                continue;
            }

            // --- 默认：透传 ---
            ordered_headers.append(key.clone(), value.clone());
        }

        if let Some(token) = self.copilot_auto_session_token {
            ordered_headers.insert("copilot-session-token", token);
        }

        // 如果原始请求中没有认证头，在末尾追加
        if !saw_auth && !self.auth_headers.is_empty() {
            for (ah_name, ah_value) in self.auth_headers {
                ordered_headers.append(ah_name.clone(), ah_value.clone());
            }
        }

        // transform / SSE 路径在缺失时补 identity；普通透传不主动补 accept-encoding
        if !saw_accept_encoding && self.force_identity_encoding {
            ordered_headers.append(
                http::header::ACCEPT_ENCODING,
                http::HeaderValue::from_static("identity"),
            );
        }

        // On the Codex→Anthropic path, add application/json when Accept is missing (matching a native Anthropic client).
        if self.codex_responses_to_anthropic && !saw_accept {
            ordered_headers.append(
                http::header::ACCEPT,
                http::HeaderValue::from_static("application/json"),
            );
        }

        // Codex→Anthropic emulation: inject Claude Code's x-app: cli
        if self.codex_impersonate_claude_code {
            ordered_headers.append("x-app", http::HeaderValue::from_static("cli"));
        }

        if !saw_user_agent {
            if let Some(ua) = self
                .custom_user_agent
                .as_ref()
                .or(self.opencode_fallback_user_agent.as_ref())
            {
                ordered_headers.append(http::header::USER_AGENT, ua.clone());
            }
        }

        // 如果原始请求中没有 anthropic-beta 且有值需要添加，追加
        if !saw_anthropic_beta {
            if let Some(ref beta_val) = self.anthropic_beta_value {
                if let Ok(hv) = http::HeaderValue::from_str(beta_val) {
                    ordered_headers.append("anthropic-beta", hv);
                }
            }
        }

        // anthropic-version: add the default only when it is missing.
        // The Codex→Anthropic path also needs this header. Note this is independent
        // of anthropic-beta: the Claude Code-specific beta is only sent when
        // impersonation is on (handled above); on the plain Codex→Anthropic path
        // (impersonation off) anthropic-version is still required but no beta is sent.
        if (self.should_send_anthropic_headers || self.codex_responses_to_anthropic)
            && !saw_anthropic_version
        {
            ordered_headers.append(
                "anthropic-version",
                http::HeaderValue::from_static("2023-06-01"),
            );
        }

        // Codex OAuth 反代尽量对齐官方 Codex CLI 的会话路由信号。
        // 只发送客户端提供的 session_id；生成的 UUID 每次不同，反而会破坏前缀缓存。
        for (name, value) in self.codex_oauth_session_headers {
            ordered_headers.insert(name, value);
        }

        ordered_headers
    }
}

/// Provider-level custom `User-Agent` for local proxy forwarding.
pub(crate) fn provider_custom_user_agent(provider: &Provider) -> Option<http::HeaderValue> {
    provider
        .meta
        .as_ref()
        .and_then(|meta| meta.custom_user_agent_header().ok().flatten())
}

/// Inputs for the native Claude Code provider header pipeline.
pub(crate) struct NativeClaudeHeaderParams<'a> {
    pub(crate) headers: &'a http::HeaderMap,
    pub(crate) provider: &'a Provider,
    pub(crate) upstream_host: Option<&'a str>,
    pub(crate) auth_headers: &'a [(http::HeaderName, http::HeaderValue)],
    pub(crate) api_format: &'a str,
    pub(crate) opencode_fingerprint: Option<&'a str>,
    pub(crate) opencode_client_session: Option<&'a str>,
    pub(crate) opencode_fallback_session: &'a str,
    pub(crate) force_identity_encoding: bool,
    pub(crate) strip_safeguards_beta: bool,
}

/// Build outbound headers for a Claude provider request sent on behalf of a
/// Claude Code / Claude Desktop client. Shared by normal forwarding and the
/// safeguards classifier so provider-specific auth, user agent, beta headers,
/// OpenCode session affinity and local overrides behave identically.
pub(crate) fn build_native_claude_provider_headers(
    params: NativeClaudeHeaderParams<'_>,
) -> http::HeaderMap {
    let custom_user_agent = provider_custom_user_agent(params.provider);
    let opencode_fallback_user_agent =
        if custom_user_agent.is_none() && is_opencode_upstream(params.upstream_host) {
            Some(http::HeaderValue::from_static(concat!(
                "cc-switch/",
                env!("CARGO_PKG_VERSION")
            )))
        } else {
            None
        };

    let mut auth_headers = params.auth_headers.to_vec();
    if is_opencode_upstream(params.upstream_host)
        && !params.headers.contains_key("x-opencode-session")
    {
        if let Some(session) = pick_gateway_session(
            native_session_header(params.headers),
            params.opencode_client_session,
            params.opencode_fingerprint,
            params.opencode_fallback_session,
        ) {
            if let Ok(value) = http::HeaderValue::from_str(&session) {
                auth_headers.push((http::HeaderName::from_static("x-opencode-session"), value));
            }
        }
    }

    let should_send_anthropic_headers = params.api_format == "anthropic";
    let anthropic_beta_value =
        anthropic_beta_value(params.headers, should_send_anthropic_headers, false, false);
    let mut ordered_headers = OutboundHeaderPlan {
        upstream_host: params.upstream_host.map(ToString::to_string),
        auth_headers: &auth_headers,
        codex_official_auth_passthrough: false,
        codex_impersonate_claude_code: false,
        codex_responses_to_anthropic: false,
        codex_responses_to_gemini_native: false,
        codex_unmanaged_upstream: false,
        force_identity_encoding: params.force_identity_encoding,
        is_copilot: false,
        custom_user_agent,
        opencode_fallback_user_agent,
        anthropic_beta_value,
        should_send_anthropic_headers,
        codex_oauth_session_headers: Vec::new(),
        copilot_auto_session_token: None,
    }
    .build(params.headers);
    if params.strip_safeguards_beta {
        crate::proxy::safeguards::strip_safeguards_beta(&mut ordered_headers);
    }
    ordered_headers
}
