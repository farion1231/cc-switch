//! 模型列表获取服务
//!
//! 通过 OpenAI 兼容的 GET /v1/models 端点获取供应商可用模型列表。
//! 主要面向第三方聚合站（硅基流动、OpenRouter 等），以及把 Anthropic
//! 协议挂在兼容子路径上的官方供应商（DeepSeek、Kimi、智谱 GLM 等）。

use crate::proxy::providers::is_origin_only_url;
use reqwest::header::{HeaderMap, HeaderName, HeaderValue, AUTHORIZATION, USER_AGENT};
use reqwest::StatusCode;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};
use std::time::{Duration, Instant};

/// 获取到的模型信息
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FetchedModel {
    pub id: String,
    pub owned_by: Option<String>,
}

/// 模型列表响应的兼容格式。
///
/// OpenAI 兼容接口和 Anthropic 接口使用 `data` 字段；Codex 远端模型目录
/// （`{base}/models`，智谱 /api/v1 即此格式）使用 `models[].slug`。
///
/// `models` 收成 `Value` 而非强类型：部分供应商会在 `data` 旁附带任意形状的
/// `models`，而 serde 反序列化的是整个结构体，强类型字段一旦对不上就会连带
/// `data` 一起解析失败（#7593）。
#[derive(Debug, Deserialize)]
struct ModelsResponse {
    data: Option<Vec<ModelEntry>>,
    models: Option<serde_json::Value>,
    msg: Option<serde_json::Value>,
    error: Option<serde_json::Value>,
    /// Anthropic 式分页：`has_more` 为 true 时用 `last_id` 取下一页。同样收成
    /// `Value`，形状不对只当没有下一页。
    has_more: Option<serde_json::Value>,
    last_id: Option<serde_json::Value>,
}

impl ModelsResponse {
    fn parse(body: &str, known_secrets: &[String]) -> Result<Self, String> {
        // serde 的类型错误可能原样带出服务端回显的凭据，只报告出错位置。
        let resp: Self = serde_json::from_str(body).map_err(|e| {
            format!(
                "Failed to parse response: line {}, column {}",
                e.line(),
                e.column()
            )
        })?;
        // 有的供应商鉴权失败仍回 HTTP 200。显式空列表和附带提示的列表仍然有效。
        if resp.data.is_some() || resp.models.is_some() {
            return Ok(resp);
        }

        let reason = [
            resp.msg.as_ref(),
            resp.error.as_ref().and_then(|e| e.get("message")),
            resp.error.as_ref(),
        ]
        .into_iter()
        .flatten()
        .filter_map(|v| v.as_str())
        .map(str::trim)
        .find(|s| !s.is_empty())
        .unwrap_or(body);
        Err(format!(
            "Model fetch failed: {}",
            redact_model_fetch_error_body(reason, known_secrets)
        ))
    }

    /// 还有下一页时返回它的游标。
    fn next_cursor(&self) -> Option<String> {
        if self.has_more.as_ref()?.as_bool() != Some(true) {
            return None;
        }
        let last_id = self.last_id.as_ref()?.as_str()?;
        (!last_id.is_empty()).then(|| last_id.to_string())
    }
}

#[derive(Debug, Deserialize)]
struct ModelEntry {
    id: String,
    owned_by: Option<String>,
    /// new-api 系中转站给每个模型标的接口类型，主类型排第一位，如
    /// `["image-generation", "gemini", "openai"]`。收成 `Value`：形状对不上时
    /// 只当没有这个字段，不连累整个响应解析失败（同 #7593）。
    #[serde(default)]
    supported_endpoint_types: Option<serde_json::Value>,
}

/// new-api 的非对话接口类型：图片、视频、向量、重排。
const NON_CHAT_ENDPOINT_TYPES: &[&str] = &[
    "image-generation",
    "openai-video",
    "embeddings",
    "jina-rerank",
];

/// 主接口类型（第一位）是图片 / 视频 / 向量 / 重排的模型选进编程客户端只会
/// 每条消息都失败（#10026），获取模型列表时直接滤掉。没有这个字段、形状不对、
/// 或主类型不认识的一律保留，不改变其他供应商的行为。
fn is_non_chat_model(entry: &ModelEntry) -> bool {
    let Some(serde_json::Value::Array(types)) = &entry.supported_endpoint_types else {
        return false;
    };
    types
        .first()
        .and_then(|t| t.as_str())
        .is_some_and(|t| NON_CHAT_ENDPOINT_TYPES.contains(&t))
}

/// `data[]` 转成选择器条目；`include_non_chat_models` 为 false 时滤掉非对话模型。
fn data_models(data: Vec<ModelEntry>, include_non_chat_models: bool) -> Vec<FetchedModel> {
    data.into_iter()
        .filter(|m| include_non_chat_models || !is_non_chat_model(m))
        .map(|m| FetchedModel {
            id: m.id,
            owned_by: m.owned_by,
        })
        .collect()
}

/// `models[]` 条目对应的模型 id：`slug` 优先，回退 OpenAI 风格的 `id`；
/// 非数组、非对象、非字符串或空串一律跳过，绝不报错。
///
/// 两者都没有时看 `name`：Google 写成 `models/<id>`，去掉前缀即可。New API 的
/// `/v1beta/models` 直接写 `<id>`、不带前缀，只有按 Gemini 协议取列表时
/// （`gemini_protocol`）才认，其他目录里的 `name` 可能只是显示名。
fn catalog_model_ids(models: Option<serde_json::Value>, gemini_protocol: bool) -> Vec<String> {
    let Some(serde_json::Value::Array(entries)) = models else {
        return Vec::new();
    };
    entries
        .iter()
        .filter_map(|m| {
            ["slug", "id"]
                .iter()
                .find_map(|k| m.get(k)?.as_str().filter(|s| !s.is_empty()))
                .or_else(|| {
                    let name = m.get("name")?.as_str()?;
                    name.strip_prefix("models/")
                        .or(gemini_protocol.then_some(name))
                        .filter(|s| !s.is_empty())
                })
        })
        .map(str::to_string)
        .collect()
}

/// 解析成功的响应转成选择器条目（按 id 排序）；有 `data` 用 `data`，否则看 `models`。
fn models_from_response(
    resp: ModelsResponse,
    api_format: Option<&str>,
    include_non_chat_models: bool,
) -> Vec<FetchedModel> {
    let mut models: Vec<FetchedModel> = if let Some(data) = resp.data {
        data_models(data, include_non_chat_models)
    } else {
        catalog_model_ids(resp.models, api_format == Some("google-generative-ai"))
            .into_iter()
            .map(|id| FetchedModel { id, owned_by: None })
            .collect()
    };
    models.sort_by(|a, b| a.id.cmp(&b.id));
    models
}

const FETCH_TIMEOUT_SECS: u64 = 15;
/// 第一页之后所有翻页请求合计的时限。
const PAGING_TIMEOUT_SECS: u64 = 15;
/// 最多翻多少页，防止上游一直回 `has_more`。
const MAX_EXTRA_PAGES: usize = 20;
/// 翻页时依次尝试的每页条数：Anthropic 最多 1000，有的服务商超过 100 就回 400，
/// 再不行就不带 `limit`，用服务商自己的默认值。
const PAGE_LIMITS: &[Option<u32>] = &[Some(1000), Some(100), None];
const MAX_REQUEST_HEADERS: usize = 64;
const MAX_HEADER_NAME_BYTES: usize = 256;
const MAX_HEADER_VALUE_BYTES: usize = 16 * 1024;

/// 限制错误详情长度，避免整页 HTML 或过长的上游消息进入提示。
const ERROR_BODY_MAX_CHARS: usize = 512;

/// 已知的「Anthropic 协议兼容子路径」后缀；按长度降序，最长前缀优先匹配。
/// baseURL 命中这些后缀时，候选列表会追加「剥离后缀再拼 /v1/models / /models」的版本。
const KNOWN_COMPAT_SUFFIXES: &[&str] = &[
    "/api/claudecode",
    "/api/anthropic",
    "/apps/anthropic",
    "/api/coding",
    "/claudecode",
    "/anthropic",
    "/step_plan",
    "/coding",
    "/claude",
];

/// 获取供应商的可用模型列表
///
/// 使用 OpenAI 兼容的 GET /v1/models 端点，按候选列表顺序尝试。
/// `include_non_chat_models` 为 true 时不滤图片 / 视频 / 向量模型（WorkBuddy 能用
/// 第三方生图模型，#10129）。
#[allow(clippy::too_many_arguments)]
pub async fn fetch_models(
    base_url: &str,
    api_key: &str,
    is_full_url: bool,
    models_url_override: Option<&str>,
    user_agent: Option<HeaderValue>,
    api_format: Option<&str>,
    request_headers: Option<&BTreeMap<String, String>>,
    include_non_chat_models: bool,
    proxy_url: Option<&str>,
) -> Result<Vec<FetchedModel>, String> {
    let candidates = if api_format == Some("google-generative-ai")
        && models_url_override.is_none()
        && !is_full_url
    {
        let base = base_url.trim_end_matches('/');
        let base = base
            .strip_suffix("/v1beta")
            .or_else(|| base.strip_suffix("/v1"))
            .unwrap_or(base);
        // 默认每页只回 50 个（Gemini / Gemma / Imagen / Veo 加起来早已超出），
        // 这里不翻页，直接要最大页。
        vec![format!("{base}/v1beta/models?pageSize=1000")]
    } else {
        build_models_url_candidates(base_url, is_full_url, models_url_override)?
    };
    let headers =
        build_model_fetch_headers(api_key, api_format, user_agent.as_ref(), request_headers)?;
    let mut last_err: Option<String> = None;
    let mut known_secrets = vec![api_key.trim().to_owned()];
    if let Some(request_headers) = request_headers {
        for (name, value) in request_headers {
            let value = value.trim();
            known_secrets.push(value.to_owned());
            // Pi / OpenCode 支持只用请求头鉴权，上游报错常省去 Bearer、Token 等前缀。
            if name.trim().eq_ignore_ascii_case(AUTHORIZATION.as_str()) {
                if let Some((_, token)) = value.split_once(char::is_whitespace) {
                    known_secrets.push(token.trim().to_owned());
                }
            }
        }
        // 短密钥若包含在长凭据中，先替换短密钥会暴露长凭据的剩余部分。
        known_secrets.sort_unstable_by_key(|value| std::cmp::Reverse(value.len()));
    }

    for url in &candidates {
        log::debug!(
            "[ModelFetch] Trying endpoint: {}",
            crate::url_for_log_with_secrets(url, &known_secrets)
        );
        // 重定向到其他主机时，reqwest 不会剥掉供应商自定义的凭据头。
        let client = if request_headers.is_some_and(|headers| !headers.is_empty()) {
            crate::proxy::http_client::no_redirect_for_provider(url, proxy_url)?
        } else {
            crate::proxy::http_client::get_for_provider(url, proxy_url)?
        };
        let request = client
            .get(url)
            .headers(headers.clone())
            .timeout(Duration::from_secs(FETCH_TIMEOUT_SECS));
        let response = match request.send().await {
            Ok(r) => r,
            Err(e) => {
                return Err(format!("Request failed: {}", e.without_url()));
            }
        };

        let status = response.status();
        let body = response
            .text()
            .await
            .map_err(|e| format!("Failed to read response: {}", e.without_url()));
        if status.is_success() {
            let mut resp = ModelsResponse::parse(&body?, &known_secrets)?;

            if let Some(cursor) = resp.next_cursor() {
                if let Some(data) = resp.data.as_mut() {
                    append_remaining_pages(&client, url, &headers, cursor, data, &known_secrets)
                        .await;
                }
            }

            return Ok(models_from_response(
                resp,
                api_format,
                include_non_chat_models,
            ));
        }

        let reason = match body {
            Ok(body) => redact_model_fetch_error_body(&body, &known_secrets),
            Err(error) => error,
        };
        let error = format!("HTTP {status}: {reason}");
        if status == StatusCode::NOT_FOUND || status == StatusCode::METHOD_NOT_ALLOWED {
            last_err = Some(error);
            continue;
        }

        return Err(error);
    }

    Err(format!(
        "All candidates failed: {}",
        last_err.unwrap_or_else(|| "no candidates".to_string())
    ))
}

/// 第一页说还有更多时，把后面的页接到 `data` 后面（Anthropic 默认每页只有 20 个）。
///
/// 第一页的请求保持原样，不分页的供应商不受影响。中途失败就保留已拿到的部分：
/// 列表不全也比整个报错有用。
async fn append_remaining_pages(
    client: &reqwest::Client,
    url: &str,
    headers: &HeaderMap,
    mut cursor: String,
    data: &mut Vec<ModelEntry>,
    known_secrets: &[String],
) {
    let deadline = Instant::now() + Duration::from_secs(PAGING_TIMEOUT_SECS);
    let mut seen: HashSet<String> = data.iter().map(|m| m.id.clone()).collect();
    let mut limits = PAGE_LIMITS.iter().copied();
    let mut limit = limits.next().flatten();

    for _ in 0..MAX_EXTRA_PAGES {
        let page = loop {
            match fetch_page(
                client,
                url,
                headers,
                &cursor,
                limit,
                deadline,
                known_secrets,
            )
            .await
            {
                Ok(page) => break page,
                Err(PageError::Rejected(status)) => {
                    if let Some(smaller) = limits.next() {
                        limit = smaller;
                        continue;
                    }
                    return warn_incomplete(url, known_secrets, &format!("HTTP {status}"));
                }
                Err(PageError::Failed(reason)) => {
                    return warn_incomplete(url, known_secrets, &reason);
                }
            }
        };

        let next = page.next_cursor();
        let before = data.len();
        data.extend(
            page.data
                .unwrap_or_default()
                .into_iter()
                .filter(|m| seen.insert(m.id.clone())),
        );
        match next {
            None => return,
            // 上游不认 `after_id`、反复回同一页时，不会有新模型
            Some(_) if data.len() == before => {
                return warn_incomplete(url, known_secrets, "page returned no new models");
            }
            Some(next) => cursor = next,
        }
    }
    warn_incomplete(url, known_secrets, "too many pages");
}

fn warn_incomplete(url: &str, known_secrets: &[String], reason: &str) {
    log::warn!(
        "[ModelFetch] Model list from {} may be incomplete: {}",
        crate::url_for_log_with_secrets(url, known_secrets),
        crate::redact_known_secrets_strict(reason, known_secrets)
    );
}

enum PageError {
    /// 400 / 422：多半是不接受这个 `limit`，值得换小一点再试。
    Rejected(StatusCode),
    Failed(String),
}

async fn fetch_page(
    client: &reqwest::Client,
    url: &str,
    headers: &HeaderMap,
    after_id: &str,
    limit: Option<u32>,
    deadline: Instant,
    known_secrets: &[String],
) -> Result<ModelsResponse, PageError> {
    let page_url =
        build_page_url(url, after_id, limit).map_err(|e| PageError::Failed(e.to_string()))?;
    let response = client
        .get(page_url)
        .headers(headers.clone())
        .timeout(deadline.saturating_duration_since(Instant::now()))
        .send()
        .await
        .map_err(|e| PageError::Failed(e.without_url().to_string()))?;
    match response.status() {
        status if status.is_success() => {
            let body = response
                .text()
                .await
                .map_err(|e| PageError::Failed(e.without_url().to_string()))?;
            ModelsResponse::parse(&body, known_secrets).map_err(PageError::Failed)
        }
        status @ (StatusCode::BAD_REQUEST | StatusCode::UNPROCESSABLE_ENTITY) => {
            Err(PageError::Rejected(status))
        }
        status => Err(PageError::Failed(format!("HTTP {status}"))),
    }
}

/// 在模型列表地址上加分页参数，保留原有的查询参数（如 `?type=chat`）。
fn build_page_url(
    url: &str,
    after_id: &str,
    limit: Option<u32>,
) -> Result<url::Url, url::ParseError> {
    let mut page_url = url::Url::parse(url)?;
    let kept: Vec<(String, String)> = page_url
        .query_pairs()
        .into_owned()
        .filter(|(k, _)| k != "after_id" && k != "limit")
        .collect();
    {
        let mut query = page_url.query_pairs_mut();
        query.clear().extend_pairs(kept);
        query.append_pair("after_id", after_id);
        if let Some(limit) = limit {
            query.append_pair("limit", &limit.to_string());
        }
    }
    Ok(page_url)
}

fn redact_model_fetch_error_body(body: &str, known_secrets: &[String]) -> String {
    truncate_body(crate::redact_known_secrets_strict(body, known_secrets))
}

fn build_model_fetch_headers(
    api_key: &str,
    api_format: Option<&str>,
    user_agent: Option<&HeaderValue>,
    request_headers: Option<&BTreeMap<String, String>>,
) -> Result<HeaderMap, String> {
    let custom_count = request_headers.map_or(0, BTreeMap::len);
    if api_key.is_empty() && custom_count == 0 {
        return Err("API Key or request headers are required to fetch models".to_string());
    }
    if custom_count > MAX_REQUEST_HEADERS {
        return Err(format!(
            "Too many model-fetch request headers (maximum {MAX_REQUEST_HEADERS})"
        ));
    }

    let mut headers = HeaderMap::new();
    if !api_key.is_empty() {
        let (name, value) = match api_format {
            Some("anthropic-messages") => (
                HeaderName::from_static("x-api-key"),
                HeaderValue::from_str(api_key)
                    .map_err(|error| format!("Invalid API Key header value: {error}"))?,
            ),
            Some("google-generative-ai") => (
                HeaderName::from_static("x-goog-api-key"),
                HeaderValue::from_str(api_key)
                    .map_err(|error| format!("Invalid API Key header value: {error}"))?,
            ),
            _ => (
                AUTHORIZATION,
                HeaderValue::from_str(&format!("Bearer {api_key}"))
                    .map_err(|error| format!("Invalid API Key header value: {error}"))?,
            ),
        };
        headers.insert(name, value);
    }
    // Anthropic 的 /v1/models 缺版本头会直接 400（#3738）
    if api_format == Some("anthropic-messages") {
        headers.insert(
            HeaderName::from_static("anthropic-version"),
            HeaderValue::from_static("2023-06-01"),
        );
    }

    if let Some(user_agent) = user_agent {
        headers.insert(USER_AGENT, user_agent.clone());
    }

    if let Some(request_headers) = request_headers {
        for (raw_name, raw_value) in request_headers {
            let name = raw_name.trim();
            if name.is_empty() || name.len() > MAX_HEADER_NAME_BYTES {
                return Err(format!("Invalid model-fetch header name: {raw_name}"));
            }
            if raw_value.len() > MAX_HEADER_VALUE_BYTES {
                return Err(format!("Model-fetch header value is too large: {name}"));
            }
            let name = HeaderName::from_bytes(name.as_bytes())
                .map_err(|error| format!("Invalid model-fetch header name {name}: {error}"))?;
            let value = HeaderValue::from_str(raw_value)
                .map_err(|error| format!("Invalid model-fetch header value for {name}: {error}"))?;
            headers.insert(name, value);
        }
    }

    // 兜底 User-Agent：reqwest 默认不发 UA，而前置 Cloudflare/WAF 的端点对
    // 无 UA 请求一律 403，且会被前端误读成「API Key 无效」（#7427）。
    // 供应商自定义 UA 与请求头里的 UA 都在上面 insert 过，优先级高于兜底。
    headers
        .entry(USER_AGENT)
        .or_insert_with(|| HeaderValue::from_static("cc-switch"));

    Ok(headers)
}

/// 构造「模型列表端点」的候选 URL 列表
///
/// 候选顺序：
/// 1. `models_url_override` 非空 → 只返回它
/// 2. baseURL 拼 `/v1/models`；若已以版本段 `/v{N}` 结尾（`/v1`、智谱
///    `/api/coding/paas/v4` 等），版本号已在路径里，改拼 `/models`
/// 3. 版本段非 `/v1`（如 `/v4`）时再追加 `/v1/models` 作为兜底次候选
/// 4. 若 baseURL 命中 [`KNOWN_COMPAT_SUFFIXES`]，剥离后缀再拼 `/v1/models`、`/models`；
///    否则 baseURL 带自定义路径（如 `https://host/openai`）时追加 `{base}/models`
///
/// 结果已去重且保持首次出现顺序。
pub fn build_models_url_candidates(
    base_url: &str,
    is_full_url: bool,
    models_url_override: Option<&str>,
) -> Result<Vec<String>, String> {
    if let Some(raw) = models_url_override {
        let trimmed = raw.trim();
        if !trimmed.is_empty() {
            return Ok(vec![trimmed.to_string()]);
        }
    }

    let trimmed = base_url.trim().trim_end_matches('/');
    if trimmed.is_empty() {
        return Err("Base URL is empty".to_string());
    }

    let mut candidates: Vec<String> = Vec::new();

    if is_full_url {
        if let Some(idx) = trimmed.find("/v1/") {
            candidates.push(format!("{}/v1/models", &trimmed[..idx]));
        } else if let Some(idx) = trimmed.rfind('/') {
            let root = &trimmed[..idx];
            if root.contains("://") && root.len() > root.find("://").unwrap() + 3 {
                candidates.push(format!("{root}/v1/models"));
            }
        }
        if candidates.is_empty() {
            return Err("Cannot derive models endpoint from full URL".to_string());
        }
        return Ok(candidates);
    }

    // baseURL 已以版本段 /v{N} 结尾时（如 `/v1`、智谱 `/api/coding/paas/v4`），
    // OpenAI 惯例的模型端点是 `{base}/models`，不能再补 `/v1`
    // （否则 .../coding/paas/v4/v1/models → 404）。
    if ends_with_version_segment(trimmed) {
        candidates.push(format!("{trimmed}/models"));
        // 版本段非 /v1 时，保留旧的 /v1/models 作为兜底次候选（正确路径已在前）。
        if !trimmed.ends_with("/v1") {
            candidates.push(format!("{trimmed}/v1/models"));
        }
    } else {
        candidates.push(format!("{trimmed}/v1/models"));
    }

    if let Some(stripped) = strip_compat_suffix(trimmed) {
        let root = stripped.trim_end_matches('/');
        if !root.is_empty() && root.contains("://") {
            candidates.push(format!("{root}/v1/models"));
            candidates.push(format!("{root}/models"));
            // 阿里云百炼 / 千问 Token Plan：`/apps/anthropic` 入口不提供 /v1/models，
            // 模型列表只在 OpenAI 兼容路径 `/compatible-mode/v1/models` 下。
            if trimmed.ends_with("/apps/anthropic") {
                candidates.push(format!("{root}/compatible-mode/v1/models"));
            }
        }
    } else if !is_origin_only_url(trimmed) {
        // 自定义路径前缀：Codex 直连和本地路由都直接拼 `{base}/responses` 等、不补
        // `/v1`，模型列表也可能就在 `{base}/models`（#11155）。纯域名不试：那里的
        // `/models` 多半是网页。
        candidates.push(format!("{trimmed}/models"));
    }

    // 候选最多 4 条，线性去重即可，不值得上 HashSet。
    let mut unique: Vec<String> = Vec::with_capacity(candidates.len());
    for url in candidates {
        if !unique.iter().any(|u| u == &url) {
            unique.push(url);
        }
    }

    Ok(unique)
}

/// 截断响应体到 [`ERROR_BODY_MAX_CHARS`] 字符，避免 HTML 404 页占用错误串。
fn truncate_body(body: String) -> String {
    if body.chars().count() <= ERROR_BODY_MAX_CHARS {
        body
    } else {
        let mut s: String = body.chars().take(ERROR_BODY_MAX_CHARS).collect();
        s.push('…');
        s
    }
}

/// 若 baseURL 以任一已知兼容子路径结尾，返回剥离后的剩余部分；否则 `None`。
///
/// 依赖 [`KNOWN_COMPAT_SUFFIXES`] 按长度降序排列，确保最长前缀优先命中
/// （否则 `/anthropic` 会提前匹配掉 `/api/anthropic` 的场景）。
fn strip_compat_suffix(base_url: &str) -> Option<&str> {
    for suffix in KNOWN_COMPAT_SUFFIXES {
        if base_url.ends_with(*suffix) {
            return Some(&base_url[..base_url.len() - suffix.len()]);
        }
    }
    None
}

/// 判断 baseURL 是否以 OpenAI 风格的版本段 `/v{N}` 结尾（`N` 为一个或多个数字），
/// 例如 `/v1`、`.../paas/v4`。这类 URL 版本号已在路径中，模型端点应为
/// `{base}/models`，不能再补 `/v1`（智谱 Coding Plan 即 `.../coding/paas/v4`）。
fn ends_with_version_segment(url: &str) -> bool {
    let last = url.rsplit('/').next().unwrap_or("");
    last.strip_prefix('v')
        .is_some_and(|digits| !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()))
}

/// Codex「从上游地址拉取模型列表」的探测结果。
///
/// 探测请求使用 `{base}/models?format=codex&client_version=<本机 CLI 版本>`。
/// 只有 `models[]` 每条都带上游目录正文里的共有字段才算支持。
/// Codex 本地补上的 `base_instructions` 等不要求。普通模型列表算不支持。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum CodexRemoteCatalogProbe {
    Supported,
    Unsupported,
    AuthFailed,
    Unreachable,
}

/// 只看状态码就能定的结果：5xx 是暂时连不上，401 / 403 是鉴权失败。
fn classify_codex_remote_catalog_status(status: StatusCode) -> Option<CodexRemoteCatalogProbe> {
    if status.is_server_error() {
        Some(CodexRemoteCatalogProbe::Unreachable)
    } else if status == StatusCode::UNAUTHORIZED || status == StatusCode::FORBIDDEN {
        Some(CodexRemoteCatalogProbe::AuthFailed)
    } else {
        None
    }
}

fn classify_codex_remote_catalog_response(
    status: StatusCode,
    body: &str,
) -> CodexRemoteCatalogProbe {
    if let Some(result) = classify_codex_remote_catalog_status(status) {
        return result;
    }
    if body.contains("API_KEY_INVALID") || body.contains("未提供令牌") {
        return CodexRemoteCatalogProbe::AuthFailed;
    }
    if !status.is_success() {
        return CodexRemoteCatalogProbe::Unsupported;
    }
    let Ok(value) = serde_json::from_str::<serde_json::Value>(body) else {
        return CodexRemoteCatalogProbe::Unsupported;
    };
    if value.get("models").is_some_and(is_codex_catalog_models) {
        CodexRemoteCatalogProbe::Supported
    } else {
        CodexRemoteCatalogProbe::Unsupported
    }
}

fn is_codex_catalog_models(value: &serde_json::Value) -> bool {
    let Some(entries) = value.as_array() else {
        return false;
    };
    !entries.is_empty() && entries.iter().all(is_codex_catalog_model)
}

fn is_codex_catalog_model(value: &serde_json::Value) -> bool {
    let Some(model) = value.as_object() else {
        return false;
    };
    nonempty_str(model, "slug")
        && nonempty_str(model, "display_name")
        && nonempty_str(model, "shell_type")
        && nonempty_str(model, "visibility")
        && is_bool(model, "supported_in_api")
        && is_bool(model, "support_verbosity")
        && is_bool(model, "include_apps_usage_instructions")
        && is_number(model, "priority")
        && is_number(model, "context_window")
        && is_number(model, "max_context_window")
        && reasoning_levels(model.get("supported_reasoning_levels"))
        && truncation_policy(model.get("truncation_policy"))
        && string_array(model.get("experimental_supported_tools"))
        && string_array(model.get("input_modalities"))
        && model_messages(model.get("model_messages"))
}

fn nonempty_str(object: &serde_json::Map<String, serde_json::Value>, key: &str) -> bool {
    object
        .get(key)
        .and_then(|value| value.as_str())
        .is_some_and(|text| !text.is_empty())
}

fn is_bool(object: &serde_json::Map<String, serde_json::Value>, key: &str) -> bool {
    object.get(key).is_some_and(serde_json::Value::is_boolean)
}

fn is_number(object: &serde_json::Map<String, serde_json::Value>, key: &str) -> bool {
    object.get(key).is_some_and(serde_json::Value::is_number)
}

fn string_array(value: Option<&serde_json::Value>) -> bool {
    value
        .and_then(|value| value.as_array())
        .is_some_and(|items| items.iter().all(|item| item.as_str().is_some()))
}

fn reasoning_levels(value: Option<&serde_json::Value>) -> bool {
    let Some(items) = value.and_then(|value| value.as_array()) else {
        return false;
    };
    items.iter().all(|item| {
        let Some(level) = item.as_object() else {
            return false;
        };
        nonempty_str(level, "effort") && nonempty_str(level, "description")
    })
}

fn truncation_policy(value: Option<&serde_json::Value>) -> bool {
    let Some(policy) = value.and_then(|value| value.as_object()) else {
        return false;
    };
    nonempty_str(policy, "mode") && is_number(policy, "limit")
}

fn model_messages(value: Option<&serde_json::Value>) -> bool {
    let Some(messages) = value.and_then(|value| value.as_object()) else {
        return false;
    };
    nonempty_str(messages, "instructions_template")
}

/// 探测上游是否提供 Codex 能直接使用的模型目录。连不上时不把结果当成「不支持」。
///
/// 请求头对齐本机 Codex 拉 `/models` 时的身份：`Authorization: Bearer`、
/// `originator: codex_cli_rs`、`User-Agent: codex_cli_rs/<version>`。
pub async fn probe_codex_remote_model_catalog(
    url: &str,
    api_key: &str,
    client_version: &str,
) -> CodexRemoteCatalogProbe {
    let Ok(headers) = codex_catalog_probe_headers(api_key, client_version) else {
        return CodexRemoteCatalogProbe::AuthFailed;
    };
    let response = match crate::proxy::http_client::get_for_url(url)
        .get(url)
        .headers(headers)
        .timeout(Duration::from_secs(FETCH_TIMEOUT_SECS))
        .send()
        .await
    {
        Ok(response) => response,
        Err(error) => {
            // 地址上的查询参数可能带令牌，日志里不留 URL。
            log::debug!(
                "[ModelFetch] Codex catalog probe failed: {}",
                error.without_url()
            );
            return CodexRemoteCatalogProbe::Unreachable;
        }
    };
    let status = response.status();
    // 状态码已经说明结果的，不必等正文（正文读到一半断了也不该把 401 当成连不上）。
    if let Some(result) = classify_codex_remote_catalog_status(status) {
        return result;
    }
    let body = match response.text().await {
        Ok(body) => body,
        Err(error) => {
            log::debug!(
                "[ModelFetch] Codex catalog probe could not read response: {}",
                error.without_url()
            );
            return CodexRemoteCatalogProbe::Unreachable;
        }
    };
    classify_codex_remote_catalog_response(status, &body)
}

/// Codex CLI 拉模型列表时带的身份头。`client_version` 在 URL 上，不在头里。
fn codex_catalog_probe_headers(api_key: &str, client_version: &str) -> Result<HeaderMap, ()> {
    if api_key.is_empty() {
        return Err(());
    }
    let Ok(authorization) = HeaderValue::from_str(&format!("Bearer {api_key}")) else {
        return Err(());
    };
    let user_agent = codex_probe_user_agent(client_version);
    let Ok(user_agent) = HeaderValue::from_str(&user_agent) else {
        return Err(());
    };
    let mut headers = HeaderMap::new();
    headers.insert(AUTHORIZATION, authorization);
    headers.insert(
        HeaderName::from_static("originator"),
        HeaderValue::from_static("codex_cli_rs"),
    );
    headers.insert(USER_AGENT, user_agent);
    Ok(headers)
}

fn codex_probe_user_agent(client_version: &str) -> String {
    let arch = match std::env::consts::ARCH {
        "aarch64" => "arm64",
        other => other,
    };
    let os = match std::env::consts::OS {
        "macos" => "Mac OS",
        "windows" => "Windows",
        "linux" => "Linux",
        other => other,
    };
    format!("codex_cli_rs/{client_version} ({os}; {arch})")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn model_fetch_sends_custom_headers_only_to_the_configured_endpoint() {
        let app = axum::Router::new().route(
            "/gemini/v1beta/models",
            axum::routing::get(|headers: HeaderMap| async move {
                assert_eq!(headers["x-tenant-key"], "tenant-secret");
                assert_eq!(headers["x-goog-api-key"], "test-key");
                axum::response::Redirect::temporary("/login")
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let headers = BTreeMap::from([("X-Tenant-Key".into(), "tenant-secret".into())]);
        let result = fetch_models(
            &format!("http://{addr}/gemini"),
            "test-key",
            false,
            None,
            None,
            Some("google-generative-ai"),
            Some(&headers),
            false,
            None,
        )
        .await;
        server.abort();
        assert!(result.unwrap_err().starts_with("HTTP 307"));
    }

    #[tokio::test]
    async fn paged_model_list_does_not_redirect_custom_headers() {
        use axum::{http::Uri, response::IntoResponse, response::Redirect, routing::get, Json};
        let app = axum::Router::new()
            .route(
                "/v1/models",
                get(|uri: Uri, headers: HeaderMap| async move {
                    assert_eq!(headers["x-tenant-key"], "tenant-secret");
                    if uri.query().is_some() {
                        return Redirect::temporary("/login").into_response();
                    }
                    Json(serde_json::json!({
                        "data": [{"id": "first"}], "has_more": true, "last_id": "first"
                    }))
                    .into_response()
                }),
            )
            .route(
                "/login",
                get(|| async { Json(serde_json::json!({"data": [{"id": "redirected"}]})) }),
            );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let headers = BTreeMap::from([("X-Tenant-Key".into(), "tenant-secret".into())]);
        let models = fetch_models(
            &base,
            "key",
            false,
            None,
            None,
            None,
            Some(&headers),
            false,
            None,
        )
        .await
        .unwrap();
        server.abort();
        assert_eq!(models.len(), 1);
        assert_eq!(models[0].id, "first");
    }

    fn codex_catalog_body(model: &str) -> String {
        format!(r#"{{"models":[{model}]}}"#)
    }

    /// 上游 `/models` 正文里每条模型都有的字段。不含 Codex 本地补上的项。
    fn codex_catalog_model(reasoning: &str) -> String {
        format!(
            r#"{{
                "slug":"gpt-6.2-sol",
                "display_name":"GPT-6.2 Sol",
                "shell_type":"shell_command",
                "visibility":"list",
                "supported_in_api":true,
                "support_verbosity":false,
                "include_apps_usage_instructions":true,
                "priority":1,
                "context_window":500000,
                "max_context_window":500000,
                "supported_reasoning_levels":{reasoning},
                "truncation_policy":{{"mode":"tokens","limit":10000}},
                "experimental_supported_tools":[],
                "input_modalities":["text","image"],
                "model_messages":{{"instructions_template":"You are Codex"}}
            }}"#
        )
    }

    #[test]
    fn codex_remote_catalog_probe_requires_the_captured_catalog_shape() {
        let model = codex_catalog_model(r#"[{"effort":"low","description":"Fast responses"}]"#);
        assert_eq!(
            classify_codex_remote_catalog_response(StatusCode::OK, &codex_catalog_body(&model)),
            CodexRemoteCatalogProbe::Supported
        );
        // 推理档位可以为空，也不要求 Codex 本地补上的字段。
        let sparse = codex_catalog_model("[]");
        assert_eq!(
            classify_codex_remote_catalog_response(StatusCode::OK, &codex_catalog_body(&sparse)),
            CodexRemoteCatalogProbe::Supported
        );
        // 普通 /models 不是这份目录。
        assert_eq!(
            classify_codex_remote_catalog_response(
                StatusCode::OK,
                r#"{"data":[{"id":"gpt-5.4"}]}"#
            ),
            CodexRemoteCatalogProbe::Unsupported
        );
        assert_eq!(
            classify_codex_remote_catalog_response(
                StatusCode::OK,
                r#"{"models":[{"slug":"glm-4.7"}]}"#
            ),
            CodexRemoteCatalogProbe::Unsupported
        );
        assert_eq!(
            classify_codex_remote_catalog_response(
                StatusCode::OK,
                r#"{"models":[{"slug":"gpt-5.4","visibility":"list"}]}"#
            ),
            CodexRemoteCatalogProbe::Unsupported
        );
        let mut missing_policy: serde_json::Value =
            serde_json::from_str(&codex_catalog_body(&model)).unwrap();
        missing_policy["models"][0]
            .as_object_mut()
            .unwrap()
            .remove("truncation_policy");
        assert_eq!(
            classify_codex_remote_catalog_response(StatusCode::OK, &missing_policy.to_string()),
            CodexRemoteCatalogProbe::Unsupported
        );
        assert_eq!(
            classify_codex_remote_catalog_response(StatusCode::OK, r#"{"models":[]}"#),
            CodexRemoteCatalogProbe::Unsupported
        );
        assert_eq!(
            classify_codex_remote_catalog_response(
                StatusCode::OK,
                r#"{"error":{"message":"missing"}}"#
            ),
            CodexRemoteCatalogProbe::Unsupported
        );
        assert_eq!(
            classify_codex_remote_catalog_response(StatusCode::NOT_FOUND, "missing"),
            CodexRemoteCatalogProbe::Unsupported
        );
        assert_eq!(
            classify_codex_remote_catalog_response(StatusCode::BAD_GATEWAY, "API_KEY_INVALID"),
            CodexRemoteCatalogProbe::Unreachable
        );
        // 401 / 403 / 5xx 不看正文就能定（正文读不完也一样）。
        assert_eq!(
            classify_codex_remote_catalog_status(StatusCode::FORBIDDEN),
            Some(CodexRemoteCatalogProbe::AuthFailed)
        );
        assert_eq!(classify_codex_remote_catalog_status(StatusCode::OK), None);
        assert_eq!(
            classify_codex_remote_catalog_response(StatusCode::UNAUTHORIZED, "nope"),
            CodexRemoteCatalogProbe::AuthFailed
        );
        assert_eq!(
            classify_codex_remote_catalog_response(
                StatusCode::UNAUTHORIZED,
                r#"{"error":{"code":"","message":"未提供令牌 (request id: x)","type":"packy_api_error"}}"#
            ),
            CodexRemoteCatalogProbe::AuthFailed
        );
    }

    #[test]
    fn model_fetch_headers_follow_pi_api_format() {
        let anthropic =
            build_model_fetch_headers("anthropic-key", Some("anthropic-messages"), None, None)
                .unwrap();
        assert_eq!(anthropic["x-api-key"], "anthropic-key");
        assert_eq!(anthropic["anthropic-version"], "2023-06-01");
        assert!(!anthropic.contains_key(AUTHORIZATION));

        let google =
            build_model_fetch_headers("google-key", Some("google-generative-ai"), None, None)
                .unwrap();
        assert_eq!(google["x-goog-api-key"], "google-key");
        assert!(!google.contains_key(AUTHORIZATION));

        let openai =
            build_model_fetch_headers("openai-key", Some("openai-responses"), None, None).unwrap();
        assert_eq!(openai[AUTHORIZATION], "Bearer openai-key");
    }

    #[test]
    fn model_fetch_headers_default_user_agent_when_unset() {
        // #7427：无 User-Agent 的请求会被前置 Cloudflare/WAF 的端点一律 403，
        // 且被前端误读成「API Key 无效」。未配置任何 UA 时补默认值。
        let headers = build_model_fetch_headers("key", None, None, None).unwrap();
        assert_eq!(headers[USER_AGENT], "cc-switch");

        // 纯请求头鉴权（无 api_key）同样要带默认 UA。
        let header_only = BTreeMap::from([("Authorization".to_string(), "Token x".to_string())]);
        let headers = build_model_fetch_headers("", None, None, Some(&header_only)).unwrap();
        assert_eq!(headers[USER_AGENT], "cc-switch");
    }

    #[test]
    fn model_fetch_headers_keep_explicit_user_agent_priority() {
        // 供应商自定义 UA 优先于默认值；请求头里的 UA 优先于两者。
        let custom = HeaderValue::from_str("my-agent/1.0").unwrap();
        let headers = build_model_fetch_headers("key", None, Some(&custom), None).unwrap();
        assert_eq!(headers[USER_AGENT], "my-agent/1.0");

        let request_headers =
            BTreeMap::from([("User-Agent".to_string(), "header-agent/2.0".to_string())]);
        let headers =
            build_model_fetch_headers("key", None, Some(&custom), Some(&request_headers)).unwrap();
        assert_eq!(headers[USER_AGENT], "header-agent/2.0");
    }

    #[test]
    fn model_fetch_headers_allow_validated_header_only_auth_and_overrides() {
        let custom = BTreeMap::from([
            ("Authorization".to_string(), "Token literal".to_string()),
            ("X-Tenant".to_string(), "tenant-a".to_string()),
        ]);
        let headers =
            build_model_fetch_headers("", Some("openai-completions"), None, Some(&custom)).unwrap();
        assert_eq!(headers[AUTHORIZATION], "Token literal");
        assert_eq!(headers["x-tenant"], "tenant-a");

        let override_default =
            BTreeMap::from([("x-api-key".to_string(), "header-managed-key".to_string())]);
        let headers = build_model_fetch_headers(
            "provider-key",
            Some("anthropic-messages"),
            None,
            Some(&override_default),
        )
        .unwrap();
        assert_eq!(headers["x-api-key"], "header-managed-key");
    }

    #[test]
    fn model_fetch_headers_reject_invalid_or_missing_credentials() {
        assert!(build_model_fetch_headers("", None, None, None).is_err());
        let invalid = BTreeMap::from([("bad header".to_string(), "literal-value".to_string())]);
        assert!(build_model_fetch_headers("", None, None, Some(&invalid)).is_err());
    }

    #[test]
    fn model_fetch_error_body_redacts_known_header_credentials() {
        let secrets = vec![
            "short".to_string(),
            "Bearer literal-header-secret".to_string(),
        ];
        let body =
            redact_model_fetch_error_body("invalid short / Bearer literal-header-secret", &secrets);
        assert_eq!(body, "invalid [REDACTED] / [REDACTED]");
    }

    #[test]
    fn model_fetch_surfaces_provider_errors_without_leaking_credentials() {
        let secrets = vec!["key1".to_string(), "tenant-secret".to_string()];
        for (body, reason) in [
            (
                r#"{"code":1001,"success":false,"msg":"无效密钥 key1"}"#,
                "无效密钥 [REDACTED]",
            ),
            (
                r#"{"msg":" ","error":{"message":"invalid tenant-secret"}}"#,
                "invalid [REDACTED]",
            ),
            (r#"{"error":"permission denied"}"#, "permission denied"),
            (
                r#"{"code":1001,"detail":"key1"}"#,
                r#"{"code":1001,"detail":"[REDACTED]"}"#,
            ),
        ] {
            assert_eq!(
                ModelsResponse::parse(body, &secrets).unwrap_err(),
                format!("Model fetch failed: {reason}")
            );
        }
        let malformed = ModelsResponse::parse(r#"{"data":"tenant-secret"}"#, &secrets).unwrap_err();
        assert!(malformed.starts_with("Failed to parse response:"));
        assert!(!malformed.contains("tenant-secret"));
        let long = "错".repeat(ERROR_BODY_MAX_CHARS);
        let body = serde_json::json!({"msg": format!("{long}尾")}).to_string();
        assert_eq!(
            ModelsResponse::parse(&body, &[]).unwrap_err(),
            format!("Model fetch failed: {long}…")
        );
    }

    #[test]
    fn model_fetch_accepts_lists_with_unrelated_error_fields() {
        for body in [
            r#"{"data":[],"msg":"ok","error":false}"#,
            r#"{"models":[],"msg":{"count":0}}"#,
            r#"{"data":[{"id":"chat"}],"error":[1,2]}"#,
        ] {
            ModelsResponse::parse(body, &[]).unwrap();
        }
    }

    #[tokio::test]
    async fn model_fetch_redacts_bare_tokens_echoed_from_custom_authorization() {
        use axum::{routing::get, Json, Router};
        let app = Router::new()
            .route(
                "/models",
                get(|| async {
                    Json(serde_json::json!({"error":{"message":"invalid tenant-secret"}}))
                }),
            )
            .route(
                "/denied",
                get(|| async { (StatusCode::UNAUTHORIZED, "invalid xy") }),
            );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        for (path, key, authorization, expected) in [
            (
                "models",
                "",
                "bEaReR   tenant-secret",
                "Model fetch failed: invalid [REDACTED]",
            ),
            (
                "models",
                "secret",
                "Bearer tenant-secret",
                "Model fetch failed: invalid [REDACTED]",
            ),
            (
                "denied",
                "",
                "Token xy",
                "HTTP 401 Unauthorized: invalid [REDACTED]",
            ),
        ] {
            let headers = BTreeMap::from([("aUtHoRiZaTiOn".into(), authorization.into())]);
            let url = format!("{base}/{path}");
            let result = fetch_models(
                &base,
                key,
                false,
                Some(&url),
                None,
                None,
                Some(&headers),
                false,
                None,
            )
            .await;
            assert_eq!(result.unwrap_err(), expected);
        }
        server.abort();
    }

    #[test]
    fn test_candidates_plain_root() {
        let c = build_models_url_candidates("https://api.siliconflow.cn", false, None).unwrap();
        assert_eq!(c, vec!["https://api.siliconflow.cn/v1/models"]);
    }

    #[test]
    fn test_candidates_trailing_slash() {
        let c = build_models_url_candidates("https://api.example.com/", false, None).unwrap();
        assert_eq!(c, vec!["https://api.example.com/v1/models"]);
    }

    #[test]
    fn test_candidates_with_v1() {
        let c = build_models_url_candidates("https://api.example.com/v1", false, None).unwrap();
        assert_eq!(c, vec!["https://api.example.com/v1/models"]);
    }

    #[test]
    fn test_candidates_zhipu_coding_paas_v4() {
        // 智谱 Coding Plan 端点以 /v4 版本段结尾：模型端点是 {base}/models，
        // 正确路径必须排在 .../v4/v1/models（404）之前。
        let c =
            build_models_url_candidates("https://open.bigmodel.cn/api/coding/paas/v4", false, None)
                .unwrap();
        assert_eq!(
            c,
            vec![
                "https://open.bigmodel.cn/api/coding/paas/v4/models",
                "https://open.bigmodel.cn/api/coding/paas/v4/v1/models",
            ]
        );
    }

    #[test]
    fn test_candidates_zai_coding_paas_v4() {
        let c = build_models_url_candidates("https://api.z.ai/api/coding/paas/v4", false, None)
            .unwrap();
        assert_eq!(
            c,
            vec![
                "https://api.z.ai/api/coding/paas/v4/models",
                "https://api.z.ai/api/coding/paas/v4/v1/models",
            ]
        );
    }

    #[test]
    fn test_ends_with_version_segment() {
        assert!(ends_with_version_segment("https://x.com/v1"));
        assert!(ends_with_version_segment(
            "https://open.bigmodel.cn/api/coding/paas/v4"
        ));
        assert!(ends_with_version_segment("https://x.com/v10"));
        assert!(!ends_with_version_segment("https://x.com/api"));
        assert!(!ends_with_version_segment("https://x.com/vX"));
        assert!(!ends_with_version_segment("https://x.com/models"));
        assert!(!ends_with_version_segment("https://api.siliconflow.cn"));
    }

    #[test]
    fn test_candidates_full_url() {
        let c = build_models_url_candidates(
            "https://proxy.example.com/v1/chat/completions",
            true,
            None,
        )
        .unwrap();
        assert_eq!(c, vec!["https://proxy.example.com/v1/models"]);
    }

    #[test]
    fn test_candidates_empty() {
        assert!(build_models_url_candidates("", false, None).is_err());
    }

    #[test]
    fn test_candidates_override_returns_single() {
        let c = build_models_url_candidates(
            "https://api.deepseek.com/anthropic",
            false,
            Some("https://api.deepseek.com/models"),
        )
        .unwrap();
        assert_eq!(c, vec!["https://api.deepseek.com/models"]);
    }

    #[test]
    fn test_candidates_override_empty_falls_through() {
        let c =
            build_models_url_candidates("https://api.siliconflow.cn", false, Some("   ")).unwrap();
        assert_eq!(c, vec!["https://api.siliconflow.cn/v1/models"]);
    }

    #[test]
    fn test_candidates_deepseek_strip_anthropic() {
        let c =
            build_models_url_candidates("https://api.deepseek.com/anthropic", false, None).unwrap();
        assert_eq!(
            c,
            vec![
                "https://api.deepseek.com/anthropic/v1/models",
                "https://api.deepseek.com/v1/models",
                "https://api.deepseek.com/models",
            ]
        );
    }

    #[test]
    fn test_candidates_zhipu_strip_api_anthropic() {
        let c = build_models_url_candidates("https://open.bigmodel.cn/api/anthropic", false, None)
            .unwrap();
        assert_eq!(
            c,
            vec![
                "https://open.bigmodel.cn/api/anthropic/v1/models",
                "https://open.bigmodel.cn/v1/models",
                "https://open.bigmodel.cn/models",
            ]
        );
    }

    #[test]
    fn test_candidates_bailian_strip_apps_anthropic() {
        let c = build_models_url_candidates(
            "https://dashscope.aliyuncs.com/apps/anthropic",
            false,
            None,
        )
        .unwrap();
        assert_eq!(
            c,
            vec![
                "https://dashscope.aliyuncs.com/apps/anthropic/v1/models",
                "https://dashscope.aliyuncs.com/v1/models",
                "https://dashscope.aliyuncs.com/models",
                "https://dashscope.aliyuncs.com/compatible-mode/v1/models",
            ]
        );
    }

    #[test]
    fn test_candidates_qianwen_token_plan_compatible_mode() {
        let c = build_models_url_candidates(
            "https://token-plan.maas.qianwenaiapi.com/apps/anthropic/",
            false,
            None,
        )
        .unwrap();
        assert_eq!(
            c.last().map(String::as_str),
            Some("https://token-plan.maas.qianwenaiapi.com/compatible-mode/v1/models")
        );
    }

    #[test]
    fn test_candidates_plain_anthropic_suffix_skips_compatible_mode() {
        let c =
            build_models_url_candidates("https://api.example.com/anthropic", false, None).unwrap();
        assert!(!c.iter().any(|u| u.contains("compatible-mode")));
    }

    #[test]
    fn test_candidates_stepfun_strip_step_plan() {
        let c =
            build_models_url_candidates("https://api.stepfun.com/step_plan", false, None).unwrap();
        assert_eq!(
            c,
            vec![
                "https://api.stepfun.com/step_plan/v1/models",
                "https://api.stepfun.com/v1/models",
                "https://api.stepfun.com/models",
            ]
        );
    }

    #[test]
    fn test_candidates_doubao_strip_api_coding() {
        let c = build_models_url_candidates(
            "https://ark.cn-beijing.volces.com/api/coding",
            false,
            None,
        )
        .unwrap();
        assert_eq!(
            c,
            vec![
                "https://ark.cn-beijing.volces.com/api/coding/v1/models",
                "https://ark.cn-beijing.volces.com/v1/models",
                "https://ark.cn-beijing.volces.com/models",
            ]
        );
    }

    #[test]
    fn test_candidates_rightcode_strip_claude() {
        let c = build_models_url_candidates("https://www.right.codes/claude", false, None).unwrap();
        assert_eq!(
            c,
            vec![
                "https://www.right.codes/claude/v1/models",
                "https://www.right.codes/v1/models",
                "https://www.right.codes/models",
            ]
        );
    }

    #[test]
    fn test_candidates_longer_suffix_wins() {
        // baseURL 以 /api/anthropic 结尾时，应剥离整个 /api/anthropic，
        // 而不是只剥离 /anthropic（那样会得到残缺的 https://.../api 根）。
        let c = build_models_url_candidates("https://api.z.ai/api/anthropic", false, None).unwrap();
        assert_eq!(
            c,
            vec![
                "https://api.z.ai/api/anthropic/v1/models",
                "https://api.z.ai/v1/models",
                "https://api.z.ai/models",
            ]
        );
    }

    #[test]
    fn test_candidates_no_suffix_no_strip() {
        let c = build_models_url_candidates("https://openrouter.ai/api", false, None).unwrap();
        assert_eq!(
            c,
            vec![
                "https://openrouter.ai/api/v1/models",
                "https://openrouter.ai/api/models",
            ]
        );
    }

    #[tokio::test]
    async fn custom_path_base_falls_back_to_models_without_v1() {
        use axum::{routing::get, Json, Router};
        let list = |id: &'static str| {
            get(move || async move { Json(serde_json::json!({"data": [{"id": id}]})) })
        };
        let app = Router::new()
            .route("/openai/models", list("gateway-model"))
            // 两个地址都有时仍以 /v1/models 为准
            .route("/both/v1/models", list("v1-model"))
            .route("/both/models", list("other-model"));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

        for path in ["/openai", "/openai/"] {
            assert_eq!(
                fetch_ids(&format!("{base}{path}"), None).await,
                ["gateway-model"]
            );
        }
        assert_eq!(fetch_ids(&format!("{base}/both"), None).await, ["v1-model"]);
    }

    #[test]
    fn test_candidates_deduplicate() {
        // 虚构 case：baseURL 就是 "scheme://host"，剥不出子路径，应只有一个候选。
        let c = build_models_url_candidates("https://host.example.com", false, None).unwrap();
        assert_eq!(c.len(), 1);
    }

    #[test]
    fn test_parse_response() {
        let json = r#"{"object":"list","data":[{"id":"gpt-4","object":"model","owned_by":"openai"},{"id":"claude-3-sonnet","object":"model","owned_by":"anthropic"}]}"#;
        let resp: ModelsResponse = serde_json::from_str(json).unwrap();
        let data = resp.data.unwrap();
        assert_eq!(data.len(), 2);
        assert_eq!(data[0].id, "gpt-4");
        assert_eq!(data[0].owned_by.as_deref(), Some("openai"));
        assert_eq!(data[1].id, "claude-3-sonnet");
    }

    #[test]
    fn test_parse_response_no_owned_by() {
        let json = r#"{"object":"list","data":[{"id":"my-model","object":"model"}]}"#;
        let resp: ModelsResponse = serde_json::from_str(json).unwrap();
        let data = resp.data.unwrap();
        assert_eq!(data[0].id, "my-model");
        assert!(data[0].owned_by.is_none());
    }

    #[test]
    fn test_non_chat_models_filtered_by_endpoint_types() {
        // #10026：new-api 系中转站用 supported_endpoint_types 标主接口类型。
        let json = r#"{"data":[
            {"id":"deepseek-flash","supported_endpoint_types":["openai"]},
            {"id":"gemini-nano-banana-2.1","supported_endpoint_types":["image-generation","gemini","openai"]},
            {"id":"dreamina-seedance-2-5-260628","supported_endpoint_types":["openai-video"]},
            {"id":"text-embedding-3-small","supported_endpoint_types":["embeddings"]},
            {"id":"claude-sonnet","supported_endpoint_types":["anthropic","openai"]},
            {"id":"plain-model"},
            {"id":"empty-types","supported_endpoint_types":[]},
            {"id":"odd-shape","supported_endpoint_types":"image-generation"}
        ]}"#;
        let ids = |include: bool| -> Vec<String> {
            let resp: ModelsResponse = serde_json::from_str(json).unwrap();
            data_models(resp.data.unwrap(), include)
                .into_iter()
                .map(|m| m.id)
                .collect()
        };
        assert_eq!(
            ids(false),
            vec![
                "deepseek-flash",
                "claude-sonnet",
                "plain-model",
                "empty-types",
                "odd-shape"
            ]
        );
        // #10129：WorkBuddy 要用第三方生图模型，选择保留时一个不滤。
        assert_eq!(ids(true).len(), 8);
        assert!(ids(true).contains(&"gemini-nano-banana-2.1".to_string()));
    }

    #[test]
    fn test_parse_response_empty_data() {
        let json = r#"{"object":"list","data":[]}"#;
        let resp: ModelsResponse = serde_json::from_str(json).unwrap();
        assert!(resp.data.unwrap().is_empty());
    }

    #[test]
    fn test_parse_response_with_non_zhipu_models_field() {
        // 回归 #7593：部分供应商的 /models 响应在标准 `data` 之外还附带顶层
        // `models` 字段（条目为 OpenAI 风格的 {id, ...}，无 slug）。整个响应
        // 的反序列化不应因此失败。
        let json = r#"{
            "data": [
                {"id": "model-a", "name": "model-a", "max_tokens": 32000, "context_window": 400000},
                {"id": "model-b", "name": "model-b", "max_tokens": 32000, "context_window": 1000000}
            ],
            "models": [
                {"id": "model-a", "name": "model-a", "max_tokens": 32000, "context_window": 400000},
                {"id": "model-b", "name": "model-b", "max_tokens": 32000, "context_window": 1000000}
            ],
            "success": true
        }"#;
        let resp: ModelsResponse = serde_json::from_str(json).unwrap();
        let data = resp.data.unwrap();
        assert_eq!(data.len(), 2);
        assert_eq!(data[0].id, "model-a");
        assert_eq!(data[1].id, "model-b");
    }

    #[test]
    fn agy_google_model_catalog_keeps_other_protocol_ids() {
        let models = catalog_model_ids(
            Some(serde_json::json!([
                {"name":"models/gemini-test"}, {"id":"models/custom-id"},
                {"slug":"slug","name":"models/ignored"}, {"name":"Display name"}
            ])),
            false,
        );
        assert_eq!(models, ["gemini-test", "models/custom-id", "slug"]);
    }

    #[test]
    fn gemini_protocol_accepts_new_api_names_without_models_prefix() {
        // New API 的 GET /v1beta/models：name 不带 models/ 前缀，其余字段多为 null
        let json = r#"{"models": [
            {"name": "gemini-b", "baseModelId": null, "displayName": "gemini-b",
             "supportedGenerationMethods": null},
            {"name": "models/gemini-a", "displayName": "Gemini A"},
            {"name": "models/"}, {"name": ""}, {"name": null}
        ], "nextPageToken": null}"#;
        let ids = |api_format| {
            let resp: ModelsResponse = serde_json::from_str(json).unwrap();
            models_from_response(resp, api_format, false)
                .into_iter()
                .map(|m| m.id)
                .collect::<Vec<_>>()
        };
        assert_eq!(ids(Some("google-generative-ai")), ["gemini-a", "gemini-b"]);
        // 其他协议不变：没有前缀的 name 可能只是显示名
        assert_eq!(ids(None), ["gemini-a"]);
    }

    #[test]
    fn test_catalog_model_ids_slug_then_id() {
        // `models` 条目解析：slug 优先，回退 id，两者皆缺时跳过。
        let json = r#"{"models": [
            {"slug": "glm-4.7"},
            {"id": "openai-shaped"},
            {"name": "neither-slug-nor-id"},
            {}
        ]}"#;
        let resp: ModelsResponse = serde_json::from_str(json).unwrap();
        let ids = catalog_model_ids(resp.models, false);
        assert_eq!(
            ids,
            vec!["glm-4.7".to_string(), "openai-shaped".to_string()]
        );
    }

    #[test]
    fn test_parse_response_tolerates_any_models_shape() {
        // #7593：data 合法时，任意形状的 models 都不能让整体解析失败
        for models in [
            r#"["a","b"]"#,
            r#"{"count":1}"#,
            "2",
            r#"[{"slug":"glm","id":123}]"#,
            r#"[{"slug":1}]"#,
        ] {
            let json = format!(r#"{{"data":[{{"id":"model-a"}}],"models":{models}}}"#);
            let resp: ModelsResponse = serde_json::from_str(&json).unwrap();
            assert_eq!(resp.data.unwrap()[0].id, "model-a");
        }
        // 无 data 时：非字符串 id 跳过，slug 照常可用
        let resp: ModelsResponse =
            serde_json::from_str(r#"{"models":[{"slug":"glm","id":123}]}"#).unwrap();
        assert_eq!(
            catalog_model_ids(resp.models, false),
            vec!["glm".to_string()]
        );
    }

    /// 起一个分页的模型列表接口：`total` 个模型，默认每页 20 个，`limit` 超过
    /// `max_limit` 回 400。返回地址和收到的查询串。
    async fn spawn_paged_server(
        total: usize,
        max_limit: usize,
        fail_after_first: bool,
        ignore_cursor: bool,
    ) -> (String, std::sync::Arc<std::sync::Mutex<Vec<String>>>) {
        use axum::{extract::Query, extract::RawQuery, http::StatusCode, routing::get, Json};
        use std::collections::HashMap;

        let queries = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let log = queries.clone();
        let app = axum::Router::new().route(
            "/v1/models",
            get(
                move |RawQuery(raw): RawQuery, Query(q): Query<HashMap<String, String>>| async move {
                    log.lock().unwrap().push(raw.unwrap_or_default());
                    let after = q.get("after_id");
                    if after.is_some() && fail_after_first {
                        return (StatusCode::BAD_GATEWAY, Json(serde_json::json!({})));
                    }
                    let limit = q.get("limit").map_or(20, |l| l.parse().unwrap());
                    if limit > max_limit {
                        return (StatusCode::BAD_REQUEST, Json(serde_json::json!({})));
                    }
                    let start = match after {
                        Some(id) if !ignore_cursor => {
                            id.trim_start_matches("model-").parse::<usize>().unwrap() + 1
                        }
                        _ => 0,
                    };
                    let end = (start + limit).min(total);
                    let data: Vec<_> = (start..end)
                        .map(|i| serde_json::json!({"id": format!("model-{i:03}")}))
                        .collect();
                    let body = serde_json::json!({
                        "data": data,
                        "has_more": end < total,
                        "last_id": format!("model-{:03}", end - 1),
                    });
                    (StatusCode::OK, Json(body))
                },
            ),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        (base, queries)
    }

    async fn fetch_ids(base: &str, models_url: Option<&str>) -> Vec<String> {
        fetch_models(
            base, "key", false, models_url, None, None, None, false, None,
        )
        .await
        .unwrap()
        .into_iter()
        .map(|m| m.id)
        .collect()
    }

    #[tokio::test]
    async fn paged_model_list_is_read_to_the_end() {
        let (base, queries) = spawn_paged_server(91, 1000, false, false).await;
        let ids = fetch_ids(&base, None).await;
        assert_eq!(ids.len(), 91);
        assert_eq!(ids.last().unwrap(), "model-090");
        // 第一页不带任何分页参数
        assert_eq!(
            *queries.lock().unwrap(),
            ["", "after_id=model-019&limit=1000"]
        );
    }

    #[tokio::test]
    async fn paged_model_list_steps_down_to_an_accepted_limit() {
        let (base, queries) = spawn_paged_server(250, 100, false, false).await;
        assert_eq!(fetch_ids(&base, None).await.len(), 250);
        // 被拒一次后沿用能用的条数，不再每页都试 1000
        assert_eq!(
            *queries.lock().unwrap(),
            [
                "",
                "after_id=model-019&limit=1000",
                "after_id=model-019&limit=100",
                "after_id=model-119&limit=100",
                "after_id=model-219&limit=100",
            ]
        );

        // 100 也不收时用服务商自己的默认条数
        let (base, _) = spawn_paged_server(70, 20, false, false).await;
        assert_eq!(fetch_ids(&base, None).await.len(), 70);
    }

    #[tokio::test]
    async fn paged_model_list_keeps_first_page_when_later_pages_fail() {
        let (base, _) = spawn_paged_server(91, 1000, true, false).await;
        assert_eq!(fetch_ids(&base, None).await.len(), 20);
    }

    #[tokio::test]
    async fn paged_model_list_stops_when_cursor_is_ignored() {
        let (base, queries) = spawn_paged_server(91, 50, false, true).await;
        // 每页都从头开始：没有新模型就停，也不出现重复项
        assert_eq!(fetch_ids(&base, None).await.len(), 20);
        assert!(queries.lock().unwrap().len() <= 4);
    }

    #[tokio::test]
    async fn paged_model_list_keeps_existing_query() {
        let (base, queries) = spawn_paged_server(30, 1000, false, false).await;
        let models_url = format!("{base}/v1/models?type=chat");
        assert_eq!(fetch_ids(&base, Some(&models_url)).await.len(), 30);
        assert_eq!(
            *queries.lock().unwrap(),
            ["type=chat", "type=chat&after_id=model-019&limit=1000"]
        );
    }

    #[test]
    fn next_cursor_tolerates_odd_shapes() {
        let cursor = |extra: &str| {
            serde_json::from_str::<ModelsResponse>(&format!(r#"{{"data":[{{"id":"a"}}]{extra}}}"#))
                .unwrap()
                .next_cursor()
        };
        assert_eq!(
            cursor(r#","has_more":true,"last_id":"a""#).as_deref(),
            Some("a")
        );
        for extra in [
            "",
            r#","has_more":false,"last_id":"a""#,
            r#","has_more":true"#,
            r#","has_more":true,"last_id":null"#,
            r#","has_more":true,"last_id":"""#,
            r#","has_more":true,"last_id":7"#,
            r#","has_more":"yes","last_id":"a""#,
        ] {
            assert_eq!(cursor(extra), None, "{extra}");
        }
    }
}
