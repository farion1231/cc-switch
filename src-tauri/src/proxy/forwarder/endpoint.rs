//! Upstream endpoint and URL rewriting for each route mode.

use super::*;

pub(super) fn split_endpoint_and_query(endpoint: &str) -> (&str, Option<&str>) {
    endpoint
        .split_once('?')
        .map_or((endpoint, None), |(path, query)| (path, Some(query)))
}

pub(super) fn strip_beta_query(query: Option<&str>) -> Option<String> {
    let filtered = query.map(|query| {
        query
            .split('&')
            .filter(|pair| !pair.is_empty() && !pair.starts_with("beta="))
            .collect::<Vec<_>>()
            .join("&")
    });

    match filtered.as_deref() {
        Some("") | None => None,
        Some(_) => filtered,
    }
}

pub(super) fn is_claude_messages_path(path: &str) -> bool {
    matches!(path, "/v1/messages" | "/claude/v1/messages")
}

pub(super) fn rewrite_codex_responses_endpoint_to_chat(endpoint: &str) -> (String, Option<String>) {
    let (_path, query) = split_endpoint_and_query(endpoint);
    let passthrough_query = query.map(ToString::to_string);
    let target_path = "/chat/completions";
    let rewritten = match passthrough_query.as_deref() {
        Some(query) if !query.is_empty() => format!("{target_path}?{query}"),
        _ => target_path.to_string(),
    };

    (rewritten, passthrough_query)
}

/// Headers a native Claude Code client never sends but the Codex/OpenAI CLI (and its
/// stainless SDK layer) do. Dropped for every Codex→Anthropic request so the upstream sees a
/// clean Anthropic client fingerprint. Centralized here so the set stays in one place and future
/// additions can't miss a code path. `key_str` is already lowercased by the http crate.
/// Whether `base_url` already ends in `endpoint_suffix` (e.g. `/v1/messages` or
/// `/chat/completions`), ignoring surrounding whitespace, any `?query`/`#fragment`, and a
/// trailing slash. Used to avoid double-appending the endpoint when a user pastes a full
/// URL but leaves the "full URL" switch off (`.../v1/messages` → `.../v1/messages/v1/messages`,
/// a non-retryable 400). `endpoint_suffix` must be lowercase.
pub(super) fn base_url_is_full_endpoint(base_url: &str, endpoint_suffix: &str) -> bool {
    let trimmed = base_url.trim();
    // Match against the path only: a `?query`/`#fragment` on a full endpoint URL must not
    // hide the suffix (`.../v1/messages?beta=true` still ends in the endpoint).
    let path = match trimmed.split_once(['?', '#']) {
        Some((head, _)) => head,
        None => trimmed,
    };
    path.trim_end_matches('/')
        .to_ascii_lowercase()
        .ends_with(endpoint_suffix)
}

/// Rewrite Codex's `/responses` (and variants) to Anthropic's `/v1/messages`, preserving the query.
pub(super) fn rewrite_codex_responses_endpoint_to_anthropic(
    endpoint: &str,
) -> (String, Option<String>) {
    let (_path, query) = split_endpoint_and_query(endpoint);
    let passthrough_query = query.map(ToString::to_string);
    let target_path = "/v1/messages";
    let rewritten = match passthrough_query.as_deref() {
        Some(query) if !query.is_empty() => format!("{target_path}?{query}"),
        _ => target_path.to_string(),
    };

    (rewritten, passthrough_query)
}

pub(super) fn rewrite_codex_endpoint_for_copilot(
    inbound_endpoint: &str,
    supported_endpoint: &str,
) -> (String, Option<String>) {
    let (inbound_path, query) = split_endpoint_and_query(inbound_endpoint);
    let passthrough_query = query.map(ToString::to_string);
    let mut target_path = supported_endpoint.trim_end_matches('/').to_string();
    if inbound_path.ends_with("/responses/compact")
        && matches!(target_path.as_str(), "/responses" | "/v1/responses")
    {
        target_path.push_str("/compact");
    }
    let rewritten = match passthrough_query.as_deref() {
        Some(query) if !query.is_empty() => format!("{target_path}?{query}"),
        _ => target_path,
    };
    (rewritten, passthrough_query)
}

pub(super) fn build_copilot_unversioned_url(base_url: &str, endpoint: &str) -> String {
    format!(
        "{}/{}",
        base_url.trim_end_matches('/'),
        endpoint.trim_start_matches('/')
    )
}

pub(super) fn rewrite_claude_transform_endpoint(
    endpoint: &str,
    api_format: &str,
    is_copilot: bool,
    body: &Value,
) -> (String, Option<String>) {
    let (path, query) = split_endpoint_and_query(endpoint);
    let passthrough_query = if is_claude_messages_path(path) {
        strip_beta_query(query)
    } else {
        query.map(ToString::to_string)
    };

    if !is_claude_messages_path(path) {
        return (endpoint.to_string(), passthrough_query);
    }

    if api_format == "gemini_native" {
        let model = crate::proxy::providers::transform_gemini::extract_gemini_model(body)
            .unwrap_or("unknown");
        // Accept both bare ids (`gemini-2.5-pro`) and the resource-name
        // form (`models/gemini-2.5-pro`) that Gemini SDKs emit. See
        // `normalize_gemini_model_id` for rationale.
        let model = crate::proxy::gemini_url::normalize_gemini_model_id(model);
        let is_stream = body
            .get("stream")
            .and_then(|value| value.as_bool())
            .unwrap_or(false);
        let target_path = if is_stream {
            format!("/v1beta/models/{model}:streamGenerateContent")
        } else {
            format!("/v1beta/models/{model}:generateContent")
        };

        let rewritten_query = merge_query_params(
            passthrough_query.as_deref(),
            if is_stream { Some("alt=sse") } else { None },
        );

        let rewritten = match rewritten_query.as_deref() {
            Some(query) if !query.is_empty() => format!("{target_path}?{query}"),
            _ => target_path,
        };

        return (rewritten, rewritten_query);
    }

    let target_path = if is_copilot && api_format == "openai_responses" {
        "/v1/responses"
    } else if is_copilot {
        "/chat/completions"
    } else if api_format == "openai_responses" {
        "/v1/responses"
    } else {
        "/v1/chat/completions"
    };

    let rewritten = match passthrough_query.as_deref() {
        Some(query) if !query.is_empty() => format!("{target_path}?{query}"),
        _ => target_path.to_string(),
    };

    (rewritten, passthrough_query)
}

pub(super) fn merge_query_params(
    base_query: Option<&str>,
    extra_param: Option<&str>,
) -> Option<String> {
    let mut params: Vec<String> = base_query
        .into_iter()
        .flat_map(|query| query.split('&'))
        .filter(|pair| !pair.is_empty())
        .filter(|pair| !pair.starts_with("alt="))
        .map(ToString::to_string)
        .collect();

    if let Some(extra_param) = extra_param {
        params.push(extra_param.to_string());
    }

    if params.is_empty() {
        None
    } else {
        Some(params.join("&"))
    }
}

pub(super) fn append_query_to_full_url(base_url: &str, query: Option<&str>) -> String {
    match query {
        Some(query) if !query.is_empty() => {
            if base_url.contains('?') {
                format!("{base_url}&{query}")
            } else {
                format!("{base_url}?{query}")
            }
        }
        _ => base_url.to_string(),
    }
}

#[derive(Clone, Copy)]
pub(super) enum CodexStandaloneEndpoint {
    AlphaSearch,
    ImagesGenerations,
    ImagesEdits,
}

impl CodexStandaloneEndpoint {
    pub(super) fn from_effective_endpoint(endpoint: &str) -> Option<Self> {
        match split_endpoint_and_query(endpoint).0 {
            "/alpha/search" => Some(Self::AlphaSearch),
            "/images/generations" => Some(Self::ImagesGenerations),
            "/images/edits" => Some(Self::ImagesEdits),
            _ => None,
        }
    }

    pub(super) fn path(self) -> &'static str {
        match self {
            Self::AlphaSearch => "/alpha/search",
            Self::ImagesGenerations => "/images/generations",
            Self::ImagesEdits => "/images/edits",
        }
    }

    pub(super) fn label(self) -> &'static str {
        match self {
            Self::AlphaSearch => "Codex Alpha Search",
            Self::ImagesGenerations => "Codex Images generations",
            Self::ImagesEdits => "Codex Images edits",
        }
    }

    pub(super) fn full_url_hint(self) -> &'static str {
        match self {
            Self::AlphaSearch => "/responses",
            Self::ImagesGenerations | Self::ImagesEdits => {
                "/responses, /chat/completions, /images/generations, or /images/edits"
            }
        }
    }

    /// Full-URL suffixes that unambiguously locate this endpoint's sibling.
    ///
    /// Order matters: a longer suffix must precede any suffix it ends with
    /// (`/responses/compact` before `/responses`), otherwise the shorter one
    /// wins and the rewrite keeps a stray `/compact` segment.
    pub(super) fn source_suffixes(self) -> &'static [&'static str] {
        match self {
            Self::AlphaSearch => &["/responses/compact", "/responses"],
            // Both Images routes live next to each other, so a full URL pasted
            // for either one is a valid source for the other.
            Self::ImagesGenerations | Self::ImagesEdits => &[
                "/images/generations",
                "/images/edits",
                "/chat/completions",
                "/responses/compact",
                "/responses",
            ],
        }
    }

    pub(super) fn source_suffix(self, parsed_path: &str) -> Option<&'static str> {
        // Match the case-insensitive pasted-endpoint check. Only normalize for
        // matching; the rewrite keeps the original URL prefix and query intact.
        let parsed_path = parsed_path.to_ascii_lowercase();
        self.source_suffixes()
            .iter()
            .copied()
            .find(|suffix| parsed_path.ends_with(suffix))
    }

    /// Whether a base URL (full-URL switch off) already ends in one of this
    /// endpoint's source suffixes, i.e. was pasted as a complete endpoint URL.
    pub(super) fn base_url_is_source_endpoint(self, base_url: &str) -> bool {
        self.source_suffixes()
            .iter()
            .any(|suffix| base_url_is_full_endpoint(base_url, suffix))
    }
}

/// Derive Codex standalone sibling endpoints from a provider configured with a
/// complete Codex-compatible API URL.
///
/// Full-URL mode normally means "use this exact URL". That is correct for the
/// request type it was configured for, but standalone Codex protocols cannot be
/// posted to chat/responses endpoints. Only rewrite URL shapes whose sibling
/// endpoint is unambiguous; opaque full URLs fail closed instead of leaking the
/// payload to an unrelated route.
pub(super) fn rewrite_codex_standalone_full_url(
    base_url: &str,
    request_query: Option<&str>,
    endpoint: CodexStandaloneEndpoint,
) -> Result<String, ProxyError> {
    let trimmed = base_url.trim();
    let parsed = url::Url::parse(trimmed).map_err(|_| {
        ProxyError::ConfigError(format!("{} requires a valid full URL", endpoint.label()))
    })?;

    // Fragments are never sent in HTTP requests. Drop one before splitting the
    // query so an accidental fragment cannot move the incoming query behind `#`.
    let without_fragment = trimmed
        .split_once('#')
        .map_or(trimmed, |(head, _fragment)| head);
    let (url_without_query, base_query) = without_fragment
        .split_once('?')
        .map_or((without_fragment, None), |(head, query)| {
            (head, Some(query))
        });
    let url_without_query = url_without_query.trim_end_matches('/');

    let parsed_path = parsed.path().trim_end_matches('/').to_string();
    let suffix = endpoint.source_suffix(&parsed_path).ok_or_else(|| {
        ProxyError::ConfigError(format!(
            "{} cannot derive {} from an opaque full URL; use a base URL or a full URL ending in {}",
            endpoint.label(),
            endpoint.path(),
            endpoint.full_url_hint()
        ))
    })?;

    let prefix_len = url_without_query
        .len()
        .checked_sub(suffix.len())
        .ok_or_else(|| ProxyError::ConfigError("Invalid Codex full URL".to_string()))?;
    let mut rewritten = format!("{}{}", &url_without_query[..prefix_len], endpoint.path());

    let request_query = request_query.filter(|query| !query.is_empty());
    let base_query = base_query.filter(|query| !query.is_empty());
    match (base_query, request_query) {
        (Some(base), Some(request)) => rewritten.push_str(&format!("?{base}&{request}")),
        (Some(base), None) => rewritten.push_str(&format!("?{base}")),
        (None, Some(request)) => rewritten.push_str(&format!("?{request}")),
        (None, None) => {}
    }

    Ok(rewritten)
}

pub(super) fn is_streaming_request(
    endpoint: &str,
    body: &Value,
    headers: &axum::http::HeaderMap,
) -> bool {
    if body
        .get("stream")
        .and_then(|value| value.as_bool())
        .unwrap_or(false)
    {
        return true;
    }

    if endpoint.contains("streamGenerateContent") || endpoint.contains("alt=sse") {
        return true;
    }

    headers
        .get(axum::http::header::ACCEPT)
        .and_then(|value| value.to_str().ok())
        .map(|accept| accept.contains("text/event-stream"))
        .unwrap_or(false)
}

/// 已知完整 API 端点后缀（长后缀在前）。普通 base URL 模式（`is_full_url == false`）下，
/// 用户若把完整生成或计数端点粘贴进 `ANTHROPIC_BASE_URL`（如 `#6292`），先从路径尾部剥离，
/// 再拼接 `/v1/messages/count_tokens`，防止拼出双重端点路径。
const COUNT_TOKENS_PASTED_ENDPOINT_SUFFIXES: &[&str] = &[
    "/claude-desktop/v1/messages/count_tokens",
    "/claude/v1/messages/count_tokens",
    "/v1/messages/count_tokens",
    "/messages/count_tokens",
    "/claude-desktop/v1/messages",
    "/claude/v1/messages",
    "/v1/messages",
    "/v1/chat/completions",
    "/chat/completions",
    "/v1/responses/compact",
    "/responses/compact",
    "/v1/responses",
    "/responses",
];

fn combine_url_queries(base_query: Option<&str>, request_query: Option<&str>) -> Option<String> {
    let base_query = base_query.filter(|query| !query.is_empty());
    let request_query = request_query.filter(|query| !query.is_empty());
    match (base_query, request_query) {
        (Some(base), Some(request)) => Some(format!("{base}&{request}")),
        (Some(base), None) => Some(base.to_string()),
        (None, Some(request)) => Some(request.to_string()),
        (None, None) => None,
    }
}

/// 判断端点是否为 Anthropic `count_tokens` 探测接口。该接口必须纯透传，
/// 不参与消息格式转换与任何请求体内容改写。
pub(super) fn is_count_tokens_endpoint(endpoint: &str) -> bool {
    let (path, _) = split_endpoint_and_query(endpoint);
    matches!(
        path,
        "/v1/messages/count_tokens"
            | "/claude/v1/messages/count_tokens"
            | "/claude-desktop/v1/messages/count_tokens"
    ) || path.ends_with("/messages/count_tokens")
}

/// 解析 `count_tokens` 透传目标 URL，严格分离路径与查询参数：
///
/// - **Full URL 模式（`is_full_url == true`）**：仅当路径明确以 `/v1/messages`（含网关前缀如
///   `/api/v1/messages`、`/claude/v1/messages`）或 `/messages/count_tokens` 结尾时才推导或保留
///   计数路径；对于 `/v1/responses?api-version=1`、`/v1/chat/completions` 等无法安全推导计数端点
///   的 full URL 直接返回 `ProxyError::ConfigError`（fail-closed），避免将计数路径拼进查询参数
///   而误命中生成接口。
/// - **普通 Base URL 模式（`is_full_url == false`）**：先剥离 `#fragment` 并拆分 `base_url` 与
///   `endpoint` 的路径和查询参数；在路径上剥离误粘贴的完整端点后缀、完成拼接与 `/v1/v1` 去重
///   （同时绕开 `ClaudeAdapter::build_url` 对 xAI / Codex OAuth 硬改 `/responses` 的特判），最后合并查询参数。
pub(super) fn resolve_count_tokens_url(
    base_url: &str,
    endpoint: &str,
    is_full_url: bool,
) -> Result<String, ProxyError> {
    let trimmed = base_url.trim();
    let parsed = url::Url::parse(trimmed).map_err(|_| {
        ProxyError::ConfigError("Claude count_tokens requires a valid upstream URL".to_string())
    })?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err(ProxyError::ConfigError(
            "Claude count_tokens requires an http or https upstream URL".to_string(),
        ));
    }

    // HTTP 请求不发送 `#fragment`；先去掉再拆分查询参数，防止 fragment 吞掉追加的 query。
    let without_fragment = trimmed.split_once('#').map_or(trimmed, |(head, _)| head);
    let (url_without_query, base_query) = without_fragment
        .split_once('?')
        .map_or((without_fragment, None), |(head, query)| {
            (head, Some(query))
        });

    let endpoint_without_fragment = endpoint.split_once('#').map_or(endpoint, |(head, _)| head);
    let (endpoint_path, request_query) = split_endpoint_and_query(endpoint_without_fragment);

    // 直接在原始未归一化的 `url_without_query` 上拆出 `(origin, raw_path)` 并做 1:1 ASCII 小写匹配，
    // 避免 `Url::parse` 折叠 `/.` 或 `/..` 后导致 `parsed.path()` 与原始字符串长度不一致而切偏字节。
    let origin_len = url_without_query
        .find("://")
        .and_then(|scheme_end| {
            let rest = &url_without_query[scheme_end + 3..];
            rest.find('/').map(|slash| scheme_end + 3 + slash)
        })
        .unwrap_or(url_without_query.len());
    let (origin, raw_path) = url_without_query.split_at(origin_len);
    let raw_path = raw_path.trim_end_matches('/');
    let lower_raw_path = raw_path.to_ascii_lowercase();

    let mut resolved = if is_full_url {
        if lower_raw_path.ends_with("/messages/count_tokens") {
            let prefix_len = raw_path.len() - "/messages/count_tokens".len();
            format!("{origin}{}/messages/count_tokens", &raw_path[..prefix_len])
        } else if lower_raw_path.ends_with("/v1/messages") {
            let prefix_len = raw_path.len() - "/v1/messages".len();
            format!(
                "{origin}{}/v1/messages/count_tokens",
                &raw_path[..prefix_len]
            )
        } else {
            return Err(ProxyError::ConfigError(
                "Claude count_tokens cannot derive /v1/messages/count_tokens from an opaque full URL; use a base URL or a full URL ending in /v1/messages or /v1/messages/count_tokens"
                    .to_string(),
            ));
        }
    } else {
        let base_path = match COUNT_TOKENS_PASTED_ENDPOINT_SUFFIXES
            .iter()
            .copied()
            .find(|suffix| lower_raw_path.ends_with(suffix))
        {
            Some(suffix) => raw_path[..raw_path.len() - suffix.len()].trim_end_matches('/'),
            None => raw_path,
        };

        // 仅在路径部分拼接并去重 `/v1/v1`，不影响 origin 与后续合并的查询参数。
        let mut joined_path = format!(
            "{}/{}",
            base_path.trim_end_matches('/'),
            endpoint_path.trim_start_matches('/')
        );
        while joined_path.contains("/v1/v1") {
            joined_path = joined_path.replace("/v1/v1", "/v1");
        }
        format!("{origin}{joined_path}")
    };

    if let Some(query) = combine_url_queries(base_query, request_query) {
        resolved.push('?');
        resolved.push_str(&query);
    }

    Ok(resolved)
}
