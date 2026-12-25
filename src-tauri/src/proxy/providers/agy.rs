//! Antigravity 适配器。路由模式中 OpenAI Chat 可按供应商选择转换，见 agy_chat。
//!
//! agy 客户端使用两种协议，默认透传：
//! - genai（Gemini 原生）：和直连时 agy 发出去的一样，带 `Authorization: Bearer` 和
//!   `x-goog-api-key` 两个头（直连时后一个由 `live::project::agy` 写进网关的请求头）；上游是
//!   Google 自己的 API 时只带 `x-goog-api-key`（[`key_only_in_goog_header`]）；
//! - openai（Chat Completions）：只带 `Authorization: Bearer`。
//!
//! 地址按直连的规则处理：去掉末尾的 `/v1beta` 或 `/v1`，再拼 agy 请求里的 `/v1beta/...` 或
//! `/v1/...`；没填地址用 Google 自己的 Gemini API。行里用户配的请求头由转发层另外加上
//! （[`upstream_headers`]）。
//!
//! 透传时只改推理强度变体（[`rewrite_effort_variant`]）：只对用户主动选的
//! `<模型>@effort-<档位>` 生效，去掉标记、覆盖一个生成参数，不碰对话内容，没选变体的请求一个
//! 字节都不改。用量记录用的 ID 从请求的 `labels` 里读（[`session_usage_id`]），只读不改。

use serde_json::{json, Value};

use super::{AuthInfo, AuthStrategy, ProviderAdapter};
use crate::live::project::agy::{
    gateway_url, key_only_in_goog_header, row_custom_headers, row_wire_protocol,
    split_effort_marker, GOOGLE_GEMINI_API_URL, GOOG_API_KEY_HEADER, WIRE_OPENAI,
};
use crate::provider::Provider;
use crate::proxy::error::ProxyError;

pub struct AgyAdapter;

impl AgyAdapter {
    pub fn new() -> Self {
        Self
    }
}

impl Default for AgyAdapter {
    fn default() -> Self {
        Self::new()
    }
}

fn env_text<'a>(provider: &'a Provider, key: &str) -> Option<&'a str> {
    provider
        .settings_config
        .get("env")?
        .get(key)?
        .as_str()
        .map(str::trim)
        .filter(|text| !text.is_empty())
}

/// 行里用户配的请求头。路由模式下加到上游请求上，同名的盖过适配器发的（比如用户自己填的
/// `x-goog-api-key`，直连时也是用户的为准）。
pub fn upstream_headers(provider: &Provider) -> Vec<(String, String)> {
    row_custom_headers(&provider.settings_config)
}

/// agy 请求的是推理强度变体时，改写成上游认的请求：返回改过的路径（去掉 `/agy` 前缀后的）
/// 和档位，`body` 原地改；不是变体返回 `None`，什么都不动。
///
/// - genai：模型在路径里（`/v1beta/models/<模型>:<方法>`）。去掉标记；生成请求再把
///   `generationConfig.thinkingConfig.thinkingLevel` 设成档位、删掉 agy 默认带的
///   `thinkingBudget`（实测 agy 对 gemini 默认发 4000，标了思考发 1024），两个一起发上游
///   可能报错或者照预算走。`countTokens` 和取模型信息只去标记。
/// - openai：模型在 `model` 里。去掉标记，`reasoning_effort` 设成档位。
///
/// 变体的强度压过 agy 自己的 `--effort`：锁死本来就是这个意思。路径里的 `@` 可能被编码成
/// `%40`，两种都认。
pub fn rewrite_effort_variant(path: &str, body: &mut Value) -> Option<(String, &'static str)> {
    if let Some(rest) = path.strip_prefix("/v1beta/models/") {
        let (model, method) = match rest.split_once(':') {
            Some((model, method)) => (model, Some(method)),
            None => (rest, None),
        };
        let model = model.replace("%40", "@");
        let (base, level) = split_effort_marker(&model)?;
        let rewritten = match method {
            Some(method) => format!("/v1beta/models/{base}:{method}"),
            None => format!("/v1beta/models/{base}"),
        };
        if matches!(method, Some("generateContent" | "streamGenerateContent")) {
            set_thinking_level(body, level);
        }
        return Some((rewritten, level));
    }
    if path == "/v1/chat/completions" {
        let model = body.get("model")?.as_str()?;
        let (base, level) = split_effort_marker(model)?;
        let base = base.to_string();
        let object = body.as_object_mut()?;
        object.insert("model".into(), json!(base));
        object.insert("reasoning_effort".into(), json!(level));
        return Some((path.to_string(), level));
    }
    None
}

/// 请求里客户端选的模型 id：genai 在路径里（`/v1beta/models/<id>[:<方法>]`，`%40` 还原成
/// `@`），openai 在请求体的 `model` 里。别的请求（取模型列表等）没有。
pub fn request_model_id(path: &str, body: &Value) -> Option<String> {
    if let Some(rest) = path.strip_prefix("/v1beta/models/") {
        let model = rest.split_once(':').map_or(rest, |(model, _)| model);
        return (!model.is_empty()).then(|| model.replace("%40", "@"));
    }
    if path == "/v1/chat/completions" {
        return body.get("model")?.as_str().map(str::to_string);
    }
    None
}

/// 把请求里的模型换成 `model`（聚合模型解出来的上游名）：genai 返回改写后的路径，openai
/// 改请求体的 `model`、路径不变。
pub fn replace_request_model(path: &str, body: &mut Value, model: &str) -> String {
    if let Some(rest) = path.strip_prefix("/v1beta/models/") {
        return match rest.split_once(':') {
            Some((_, method)) => format!("/v1beta/models/{model}:{method}"),
            None => format!("/v1beta/models/{model}"),
        };
    }
    if let Some(object) = body.as_object_mut() {
        object.insert("model".into(), json!(model));
    }
    path.to_string()
}

/// 路径最后一段是不是版本段（`v1`、`v4`、`v1beta` 这种 `v` 开头、数字打头的段）。
fn is_version_segment(seg: &str) -> bool {
    match seg.strip_prefix('v') {
        // `v` 后必须数字打头，其余数字或小写字母（v1、v4、v1beta）。
        Some(d) => {
            !d.is_empty()
                && d.as_bytes()[0].is_ascii_digit()
                && d.bytes()
                    .all(|b| b.is_ascii_digit() || b.is_ascii_lowercase())
        }
        None => false,
    }
}

/// base 地址末尾的版本段，如 `https://x.test/api/coding/paas/v4` 的 `v4`。
fn trailing_version_segment(path: &str) -> Option<&str> {
    let last = path.rsplit('/').next()?;
    is_version_segment(last).then_some(last)
}

/// endpoint 首段是版本段时，返回 `(版本段, 其余路径)`，如 `/v1/chat/completions` →
/// `("v1", "chat/completions")`。
fn split_version_prefix(endpoint: &str) -> Option<(&str, &str)> {
    let (seg, rest) = endpoint.trim_start_matches('/').split_once('/')?;
    is_version_segment(seg).then_some((seg, rest))
}

/// genai 生成请求对应的会话日志 ID：`agy:<会话>:<步骤>`，和
/// `services::session_usage_agy` 导入时用的一样，代理和导入才不会各记一份。
///
/// agy 在请求体的 `labels` 里带 `cascade_id`（就是会话 ID）和 `last_step_index`，这一轮回复
/// 在会话日志里的步骤号是 `last_step_index + 1`（实测 agy 1.5.20：0→1、3→4、6→7）。`labels`
/// 是 agy 发给上游的私有字段，这里只读，照常原样转发。缺字段或不是生成请求返回 `None`。
pub fn session_usage_id(path: &str, body: &Value) -> Option<String> {
    let method = path.strip_prefix("/v1beta/models/")?.rsplit_once(':')?.1;
    if !matches!(method, "generateContent" | "streamGenerateContent") {
        return None;
    }
    let labels = body.get("labels")?;
    let session = labels
        .get("cascade_id")?
        .as_str()
        .map(str::trim)
        .filter(|id| !id.is_empty() && !id.contains(':'))?;
    let last = labels.get("last_step_index")?;
    let last = last
        .as_u64()
        .or_else(|| last.as_str().and_then(|text| text.trim().parse().ok()))?;
    Some(format!("agy:{session}:{}", last.checked_add(1)?))
}

/// genai 的 `thinkingLevel` 支持 LOW / MEDIUM / HIGH / XHIGH；`max` 不发布，手写的压到 HIGH。
fn set_thinking_level(body: &mut Value, level: &str) {
    let level = match level {
        "low" => "LOW",
        "medium" => "MEDIUM",
        "xhigh" => "XHIGH",
        _ => "HIGH",
    };
    let Some(object) = body.as_object_mut() else {
        return;
    };
    let config = object
        .entry("generationConfig")
        .or_insert_with(|| json!({}));
    if !config.is_object() {
        *config = json!({});
    }
    let thinking = config
        .as_object_mut()
        .expect("generationConfig is an object")
        .entry("thinkingConfig")
        .or_insert_with(|| json!({}));
    if !thinking.is_object() {
        *thinking = json!({});
    }
    let thinking = thinking
        .as_object_mut()
        .expect("thinkingConfig is an object");
    thinking.remove("thinkingBudget");
    thinking.insert("thinkingLevel".into(), json!(level));
}

impl ProviderAdapter for AgyAdapter {
    fn name(&self) -> &'static str {
        "Antigravity"
    }

    fn extract_base_url(&self, provider: &Provider) -> Result<String, ProxyError> {
        Ok(gateway_url(
            env_text(provider, "GOOGLE_GEMINI_BASE_URL").unwrap_or(GOOGLE_GEMINI_API_URL),
        ))
    }

    fn extract_auth(&self, provider: &Provider) -> Option<AuthInfo> {
        let key = env_text(provider, "GEMINI_API_KEY")?.to_string();
        let protocol = row_wire_protocol(&provider.settings_config);
        let strategy = if protocol == WIRE_OPENAI {
            AuthStrategy::Bearer
        } else if key_only_in_goog_header(protocol, &self.extract_base_url(provider).ok()?) {
            AuthStrategy::Google
        } else {
            AuthStrategy::GoogleWithBearer
        };
        Some(AuthInfo::new(key, strategy))
    }

    fn build_url(&self, base_url: &str, endpoint: &str) -> String {
        let base = base_url.trim_end_matches('/');
        let endpoint = endpoint.trim_start_matches('/');
        // base 已带版本段（如智谱 coding 的 /v4）时复用它的版本，丢掉 endpoint 首段的
        // 版本段：固定拼 `/v1/chat/completions` 会产出 `/v4/v1/chat/completions`
        // 这类双版本路径，上游 404。`gateway_url` 只去重 `/v1beta`/`/v1`，其他版本段
        // 全靠这里兜底。
        if trailing_version_segment(base).is_some() {
            if let Some((_, rest)) = split_version_prefix(endpoint) {
                return format!("{base}/{rest}");
            }
        }
        format!("{base}/{endpoint}")
    }

    fn get_auth_headers(
        &self,
        auth: &AuthInfo,
    ) -> Result<Vec<(http::HeaderName, http::HeaderValue)>, ProxyError> {
        use super::adapter::auth_header_value as hv;
        let mut headers = Vec::new();
        if auth.strategy == AuthStrategy::Anthropic {
            return Ok(vec![
                (
                    http::HeaderName::from_static("x-api-key"),
                    hv(&auth.api_key)?,
                ),
                (
                    http::HeaderName::from_static("anthropic-version"),
                    hv("2023-06-01")?,
                ),
            ]);
        }
        if auth.strategy != AuthStrategy::Google {
            headers.push((
                http::header::AUTHORIZATION,
                hv(&format!("Bearer {}", auth.api_key))?,
            ));
        }
        if matches!(
            auth.strategy,
            AuthStrategy::Google | AuthStrategy::GoogleWithBearer
        ) {
            headers.push((
                http::HeaderName::from_static(GOOG_API_KEY_HEADER),
                hv(&auth.api_key)?,
            ));
        }
        Ok(headers)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn the_requested_model_is_read_and_replaced_where_each_protocol_carries_it() {
        let mut body = json!({"contents": []});
        let path = "/v1beta/models/ccs-rc--gemini-3.5-flash%40high:streamGenerateContent";
        assert_eq!(
            request_model_id(path, &body).as_deref(),
            Some("ccs-rc--gemini-3.5-flash@high")
        );
        assert_eq!(
            replace_request_model(path, &mut body, "gemini-3.5-flash@high"),
            "/v1beta/models/gemini-3.5-flash@high:streamGenerateContent"
        );
        assert_eq!(body, json!({"contents": []}), "genai bodies are untouched");
        assert_eq!(request_model_id("/v1beta/models", &body), None);

        let mut body = json!({"model": "ccs-ds--deepseek-flash", "messages": []});
        let path = "/v1/chat/completions";
        assert_eq!(
            request_model_id(path, &body).as_deref(),
            Some("ccs-ds--deepseek-flash")
        );
        assert_eq!(
            replace_request_model(path, &mut body, "deepseek-flash"),
            path
        );
        assert_eq!(body["model"], "deepseek-flash");
    }

    fn row(settings: serde_json::Value) -> Provider {
        Provider::with_id("relay".into(), "Relay".into(), settings, None)
    }

    fn header_names(provider: &Provider) -> Vec<String> {
        let adapter = AgyAdapter::new();
        let auth = adapter.extract_auth(provider).unwrap();
        adapter
            .get_auth_headers(&auth)
            .unwrap()
            .into_iter()
            .map(|(name, _)| name.to_string())
            .collect()
    }

    #[test]
    fn urls_follow_the_direct_gateway_rules() {
        let adapter = AgyAdapter::new();
        let relay = row(json!({"env": {"GEMINI_API_KEY": "k",
            "GOOGLE_GEMINI_BASE_URL": "https://relay.test/v1beta/"}}));
        let base = adapter.extract_base_url(&relay).unwrap();
        assert_eq!(
            adapter.build_url(&base, "/v1beta/models/m:streamGenerateContent?alt=sse"),
            "https://relay.test/v1beta/models/m:streamGenerateContent?alt=sse"
        );
        let deepseek = row(json!({"env": {"GEMINI_API_KEY": "k",
            "GOOGLE_GEMINI_BASE_URL": "https://api.deepseek.com/v1"},
            "gateway": {"wireProtocol": "openai"}}));
        let base = adapter.extract_base_url(&deepseek).unwrap();
        assert_eq!(
            adapter.build_url(&base, "/v1/chat/completions"),
            "https://api.deepseek.com/v1/chat/completions"
        );
        let google = row(json!({"env": {"GEMINI_API_KEY": "k"}}));
        assert_eq!(
            adapter.extract_base_url(&google).unwrap(),
            GOOGLE_GEMINI_API_URL
        );
    }

    #[test]
    fn build_url_reuses_the_base_version_segment() {
        let adapter = AgyAdapter::new();
        // bigmodel coding 端点只有 /v4：请求地址带 /v4 时复用它，拼成 /v4/chat/completions
        // 而不是 /v4/v1/chat/completions（后者 404）。
        assert_eq!(
            adapter.build_url(
                "https://open.bigmodel.cn/api/coding/paas/v4",
                "/v1/chat/completions"
            ),
            "https://open.bigmodel.cn/api/coding/paas/v4/chat/completions"
        );
        // genai 版本段同理去重。
        assert_eq!(
            adapter.build_url(
                "https://relay.test/v1beta",
                "/v1beta/models/m:streamGenerateContent?alt=sse"
            ),
            "https://relay.test/v1beta/models/m:streamGenerateContent?alt=sse"
        );
        // base 没带版本段时维持原有行为。
        assert_eq!(
            adapter.build_url("https://api.deepseek.com", "/v1/chat/completions"),
            "https://api.deepseek.com/v1/chat/completions"
        );
        // endpoint 首段不是版本段时整段保留。
        assert_eq!(
            adapter.build_url(
                "https://open.bigmodel.cn/api/coding/paas/v4",
                "/chat/completions"
            ),
            "https://open.bigmodel.cn/api/coding/paas/v4/chat/completions"
        );
    }

    #[test]
    fn key_headers_follow_the_protocol_and_the_upstream() {
        let names = |url: &str, protocol: &str| {
            header_names(&row(json!({
                "env": {"GEMINI_API_KEY": "k", "GOOGLE_GEMINI_BASE_URL": url},
                "gateway": {"wireProtocol": protocol},
            })))
        };
        assert_eq!(
            names("https://relay.test/v1beta", "genai"),
            ["authorization", "x-goog-api-key"]
        );
        // Google 自己的 API 收到 Bearer 就按 OAuth 校验，带着正确的 x-goog-api-key 也 401（#10365）。
        for url in ["", "https://generativelanguage.googleapis.com/v1beta"] {
            assert_eq!(names(url, "genai"), ["x-goog-api-key"], "{url}");
        }
        for url in ["", "https://relay.test/v1"] {
            assert_eq!(names(url, "openai"), ["authorization"], "{url}");
        }
        assert!(AgyAdapter::new()
            .extract_auth(&row(json!({"env": {"GEMINI_API_KEY": " "}})))
            .is_none());
    }

    #[test]
    fn genai_variants_drop_the_marker_and_lock_the_thinking_level() {
        let mut body = json!({"contents": [{"parts": [{"text": "hi"}]}],
            "generationConfig": {"temperature": 1,
                "thinkingConfig": {"thinkingBudget": 4000, "includeThoughts": true}}});
        let original_contents = body["contents"].clone();
        let (path, level) = rewrite_effort_variant(
            "/v1beta/models/gemini-4-argon%40effort-high:streamGenerateContent",
            &mut body,
        )
        .unwrap();
        assert_eq!(path, "/v1beta/models/gemini-4-argon:streamGenerateContent");
        assert_eq!(level, "high");
        assert_eq!(
            body["generationConfig"],
            json!({"temperature": 1,
                "thinkingConfig": {"includeThoughts": true, "thinkingLevel": "HIGH"}})
        );
        assert_eq!(body["contents"], original_contents, "对话内容不动");

        // 没有 generationConfig 时补上；xhigh 发 XHIGH，未发布的 max 压到 HIGH；countTokens 只去标记。
        let mut bare = json!({});
        rewrite_effort_variant("/v1beta/models/m@low:generateContent", &mut bare).unwrap();
        assert_eq!(
            bare,
            json!({"generationConfig": {"thinkingConfig": {"thinkingLevel": "LOW"}}})
        );
        let mut xhigh = json!({});
        let (path, level) = rewrite_effort_variant(
            "/v1beta/models/gemini-4-neon@effort-xhigh:streamGenerateContent",
            &mut xhigh,
        )
        .unwrap();
        assert_eq!(path, "/v1beta/models/gemini-4-neon:streamGenerateContent");
        assert_eq!(level, "xhigh");
        assert_eq!(
            xhigh,
            json!({"generationConfig": {"thinkingConfig": {"thinkingLevel": "XHIGH"}}})
        );
        let mut max = json!({});
        rewrite_effort_variant("/v1beta/models/m@effort-max:generateContent", &mut max).unwrap();
        assert_eq!(
            max,
            json!({"generationConfig": {"thinkingConfig": {"thinkingLevel": "HIGH"}}})
        );
        let mut count = json!({"contents": []});
        let (path, _) =
            rewrite_effort_variant("/v1beta/models/m@low:countTokens", &mut count).unwrap();
        assert_eq!(path, "/v1beta/models/m:countTokens");
        assert_eq!(count, json!({"contents": []}));
    }

    #[test]
    fn openai_variants_set_reasoning_effort() {
        let mut body = json!({"model": "deepseek-v4@effort-max", "reasoning_effort": "low",
            "messages": [{"role": "user", "content": "hi"}]});
        let (path, level) = rewrite_effort_variant("/v1/chat/completions", &mut body).unwrap();
        assert_eq!((path.as_str(), level), ("/v1/chat/completions", "max"));
        assert_eq!(body["model"], "deepseek-v4");
        assert_eq!(body["reasoning_effort"], "max");
    }

    #[test]
    fn requests_without_a_variant_are_left_alone() {
        for (path, body) in [
            (
                "/v1beta/models/gemini-4-argon:streamGenerateContent",
                json!({"a": 1}),
            ),
            (
                "/v1beta/models/claude-sonnet-4@20250514:generateContent",
                json!({"a": 1}),
            ),
            ("/v1beta/models", Value::Null),
            (
                "/v1/chat/completions",
                json!({"model": "deepseek-v4", "reasoning_effort": "high"}),
            ),
            ("/v1/models", Value::Null),
        ] {
            let mut copy = body.clone();
            assert!(rewrite_effort_variant(path, &mut copy).is_none(), "{path}");
            assert_eq!(copy, body);
        }
    }

    #[test]
    fn genai_generations_carry_the_session_log_usage_id() {
        let body = json!({"contents": [], "labels": {
            "cascade_id": "5e302f18-142f-491b-9631-874f351b0405",
            "last_step_index": "3", "client": "antigravity-cli"}});
        let path = "/v1beta/models/gemini-3.5-flash:streamGenerateContent";
        assert_eq!(
            session_usage_id(path, &body).as_deref(),
            Some("agy:5e302f18-142f-491b-9631-874f351b0405:4")
        );
        assert_eq!(
            session_usage_id(
                "/v1beta/models/m:generateContent",
                &json!({"labels": {"cascade_id": "c", "last_step_index": 0}})
            )
            .as_deref(),
            Some("agy:c:1")
        );
        // countTokens 不是一轮回复；缺字段、步骤号不是数字都不拼。
        assert!(session_usage_id("/v1beta/models/m:countTokens", &body).is_none());
        for labels in [
            json!({"last_step_index": "3"}),
            json!({"cascade_id": " ", "last_step_index": "3"}),
            json!({"cascade_id": "c", "last_step_index": "x"}),
            json!({"cascade_id": "c"}),
        ] {
            assert!(session_usage_id(path, &json!({"labels": labels})).is_none());
        }
        assert!(session_usage_id(path, &json!({})).is_none());
        assert!(session_usage_id("/v1/chat/completions", &body).is_none());
    }

    #[test]
    fn user_headers_are_trimmed_and_blank_ones_dropped() {
        let relay = row(json!({"env": {"GEMINI_API_KEY": "k"},
            "gateway": {"customHeaders": {" X-Team ": " 1 ", "x-empty": " ", "": "v"}}}));
        assert_eq!(
            upstream_headers(&relay),
            [("X-Team".to_string(), "1".to_string())]
        );
    }
}
