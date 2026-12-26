//! 供应商连通性检查服务（reachability）
//!
//! 仅探测供应商 `base_url` 是否可达，**不发送真实大模型请求**：
//! - 收到任意 HTTP 响应（200/4xx/5xx）即判定"可达"（端口通、网关存活）；
//! - 仅 DNS / 连接被拒 / TLS / 超时等网络级错误判定"不可达"；
//! - 延迟 = 收到响应头的耗时（TTFB，真实往返）。
//!
//! ## 设计取舍：可达 ≠ 配置正确
//!
//! 本检查刻意不验证鉴权或模型，因此不会被第三方供应商的鉴权拦截 / 模型校验
//! 误判为"不可用"。代价是它无法告诉你鉴权对不对、模型存不存在。
//!
//! ## 与故障转移的关系（重要不变量）
//!
//! 连通性检查 **绝不** 触碰故障转移熔断器：一个返回 403/401 的供应商在本检查里
//! 算"可达"，但它对真实流量是坏的。熔断器只由 `proxy/forwarder.rs` 转发真实流量
//! 的成败驱动（被动）。两者职责分离——可达性回答"能不能到"，真实流量回答"能不能用"。

use reqwest::header::HeaderValue;
use reqwest::Client;
use serde::{Deserialize, Serialize};
use std::time::Instant;

use crate::app_config::AppType;
use crate::error::AppError;
use crate::provider::Provider;
use crate::proxy::error::NetworkErrorKind;
use crate::proxy::providers::{get_adapter, ClaudeAdapter, GeminiAdapter, ProviderAdapter};

/// Google Gemini 默认端点（agy 未配置自定义端点时使用）。
const DEFAULT_GEMINI_BASE_URL: &str = "https://generativelanguage.googleapis.com";

/// 健康状态枚举
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum HealthStatus {
    Operational,
    Degraded,
    Failed,
}

/// 连通性检查参数（固定默认值，不对用户开放）
#[derive(Debug, Clone)]
pub struct StreamCheckConfig {
    /// 单次探测超时（秒）
    pub timeout_secs: u64,
    /// 超时类失败的最大重试次数
    pub max_retries: u32,
    /// 降级阈值（毫秒）：可达但 TTFB 超过该值判定为"较慢"
    pub degraded_threshold_ms: u64,
}

impl Default for StreamCheckConfig {
    fn default() -> Self {
        // 可达性探测打的是 base_url 的小请求（仅读响应头），不等待模型生成，故超时远小于
        // 旧的真实请求检查（45s → 8s）；降级阈值沿用旧尺度 6000ms——探测 TTFB 一般远低于
        // 此，仅在确实很慢时才标"较慢"，避免把 1 秒多的正常延迟误判为降级。
        Self {
            timeout_secs: 8,
            max_retries: 1,
            degraded_threshold_ms: 6000,
        }
    }
}

/// 连通性检查结果
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StreamCheckResult {
    pub status: HealthStatus,
    pub success: bool,
    pub message: String,
    pub response_time_ms: Option<u64>,
    pub http_status: Option<u16>,
    pub tested_at: i64,
    pub retry_count: u32,
    /// 连不上时的原因分类，前端据此挑提示；连上了或不是网络错误时为空
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error_kind: Option<NetworkErrorKind>,
}

/// 一次探测没拿到 HTTP 响应
#[derive(Debug)]
struct ProbeFailure {
    message: String,
    kind: Option<NetworkErrorKind>,
}

/// 连通性检查服务
pub struct StreamCheckService;

impl StreamCheckService {
    /// 执行连通性检查（仅对超时类失败重试）。
    ///
    /// `base_url_override`：用于 Copilot 等需要从 OAuth 管理器动态解析端点的供应商，
    /// 由命令层预先解析后传入；其余供应商传 `None`，由本服务从 `settings_config` 提取。
    pub async fn check_with_retry(
        app_type: &AppType,
        provider: &Provider,
        config: &StreamCheckConfig,
        base_url_override: Option<String>,
    ) -> Result<StreamCheckResult, AppError> {
        let mut last_result: Option<StreamCheckResult> = None;
        for attempt in 0..=config.max_retries {
            let start = Instant::now();
            let result =
                Self::check_once(app_type, provider, config, base_url_override.clone(), start)
                    .await?;

            if result.success {
                return Ok(StreamCheckResult {
                    retry_count: attempt,
                    ..result
                });
            }

            // 仅超时 / abort 类网络抖动值得重试；连接被拒、DNS 失败等立即返回。
            if Self::should_retry(&result) && attempt < config.max_retries {
                last_result = Some(result);
                continue;
            }
            return Ok(StreamCheckResult {
                retry_count: attempt,
                ..result
            });
        }

        Ok(last_result.unwrap_or_else(|| StreamCheckResult {
            status: HealthStatus::Failed,
            success: false,
            message: "Check failed".to_string(),
            response_time_ms: None,
            http_status: None,
            tested_at: chrono::Utc::now().timestamp(),
            retry_count: config.max_retries,
            error_kind: None,
        }))
    }

    /// 单次连通性探测。
    async fn check_once(
        app_type: &AppType,
        provider: &Provider,
        config: &StreamCheckConfig,
        base_url_override: Option<String>,
        start: Instant,
    ) -> Result<StreamCheckResult, AppError> {
        let base_url = match base_url_override {
            Some(b) => b,
            None => Self::resolve_base_url(app_type, provider)?,
        };

        // 探测不跟随重定向：3xx 本身就是 HTTP 响应，已证明可达。跟随反而会被
        // `/v1` ↔ `/v1/` 互跳之类的服务端配置拖进重定向循环，误判为不可达（#5747）。
        let client =
            crate::proxy::http_client::no_redirect_for_url(&base_url).map_err(AppError::Message)?;
        let timeout = std::time::Duration::from_secs(config.timeout_secs);
        let ua = Self::custom_user_agent(provider);

        let result = Self::probe_reachability(&client, &base_url, timeout, ua).await;
        let response_time = start.elapsed().as_millis() as u64;
        Ok(Self::build_result(
            result,
            response_time,
            config.degraded_threshold_ms,
        ))
    }

    /// 解析供应商 `base_url`。
    ///
    /// 连通性探测只需打到 base（origin 或用户配置的 base 路径）即可——任何 HTTP
    /// 响应都证明端口可达，因此无需像旧的真实请求检查那样解析具体 API 路径
    /// （`/v1/messages` vs `/chat/completions` vs `:streamGenerateContent`）。
    ///
    /// 官方供应商（`category == "official"`）base_url 故意留空（走客户端默认/OAuth 端点），
    /// 没有 cc-switch 能可靠探测的目标——这类供应商的连通检测按钮在前端已隐藏
    /// （见 `ProviderCard.tsx`），故此处对其提取失败直接报错即可，不做官方端点回退。
    fn resolve_base_url(app_type: &AppType, provider: &Provider) -> Result<String, AppError> {
        if provider.has_official_category() {
            return Err(AppError::Message(
                "Official providers do not expose a reachability-check target".to_string(),
            ));
        }

        match app_type {
            // 累加模式应用的 settings_config 结构与 Claude/Codex/Gemini 不同，
            // 不走 adapter，直接按各自约定提取 base_url。
            AppType::OpenCode => Self::resolve_opencode_base_url(provider),
            AppType::OpenClaw => Self::extract_openclaw_base_url(provider),
            AppType::Hermes => Self::extract_hermes_base_url(provider),
            AppType::Pi => crate::pi_config::provider_base_url(&provider.settings_config),
            AppType::Omp => crate::omp_config::provider_base_url(&provider.settings_config),
            AppType::ZCode => provider
                .settings_config
                .get("options")
                .and_then(|o| o.get("baseURL"))
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|s| s.trim_end_matches('/').to_string())
                .ok_or_else(|| {
                    AppError::Message("ZCode provider is missing options.baseURL".into())
                }),
            // Qoder 的卡片就是 settings.json 里 providers 的一条（顶层 baseUrl）
            AppType::Qoder => provider
                .settings_config
                .get("baseUrl")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|s| s.trim_end_matches('/').to_string())
                .ok_or_else(|| AppError::Message("Qoder provider is missing baseUrl".into())),
            AppType::CLink => {
                let kind = provider
                    .settings_config
                    .get("provider")
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                let explicit = provider
                    .settings_config
                    .get("baseUrl")
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(|s| s.trim_end_matches('/').to_string());
                if let Some(url) = explicit {
                    Ok(url)
                } else {
                    match kind {
                        "openai" => Ok("https://api.openai.com/v1".to_string()),
                        "anthropic" => Ok("https://api.anthropic.com".to_string()),
                        "gemini" => {
                            Ok("https://generativelanguage.googleapis.com/v1beta".to_string())
                        }
                        "deepseek" => Ok("https://api.deepseek.com".to_string()),
                        "openrouter" => Ok("https://openrouter.ai/api/v1".to_string()),
                        "qwen" => Ok(
                            "https://dashscope-intl.aliyuncs.com/compatible-mode/v1".to_string()
                        ),
                        "qwen-cn" => {
                            Ok("https://dashscope.aliyuncs.com/compatible-mode/v1".to_string())
                        }
                        "mimo" => Ok("https://api.xiaomimimo.com/v1".to_string()),
                        _ => Err(AppError::Message(
                            "C-LINK provider does not have a checkable baseUrl".into(),
                        )),
                    }
                }
            }
            AppType::ClaudeDesktop => ClaudeAdapter::new()
                .extract_base_url(provider)
                .map_err(|e| AppError::Message(format!("Failed to extract base_url: {e}"))),
            // agy 的 settings 与 Gemini 同形（env.GOOGLE_GEMINI_BASE_URL），借用 Gemini
            // adapter 提取；未配置端点时 agy 自身走 Google 默认端点，这里保持一致。
            AppType::Agy => {
                if crate::services::provider::agy_direct::is_official(provider) {
                    return Err(AppError::Message(
                        "Official providers do not expose a reachability-check target".to_string(),
                    ));
                }
                Ok(GeminiAdapter::new()
                    .extract_base_url(provider)
                    .ok()
                    .filter(|url| !url.trim().is_empty())
                    .unwrap_or_else(|| DEFAULT_GEMINI_BASE_URL.to_string()))
            }
            AppType::Copilot => {
                if crate::services::provider::copilot_direct::is_official(provider) {
                    return Err(AppError::Message(
                        "Official providers do not expose a reachability-check target".to_string(),
                    ));
                }
                provider
                    .settings_config
                    .pointer("/provider/baseUrl")
                    .and_then(serde_json::Value::as_str)
                    .map(str::trim)
                    .filter(|url| !url.is_empty())
                    .map(str::to_string)
                    .ok_or_else(|| {
                        AppError::Message(
                            "The bring-your-own-model endpoint (provider.baseUrl) is empty"
                                .to_string(),
                        )
                    })
            }
            _ => get_adapter(app_type)
                .ok_or_else(|| {
                    AppError::InvalidInput(format!(
                        "{} does not support proxy adapters",
                        app_type.as_str()
                    ))
                })?
                .extract_base_url(provider)
                .map_err(|e| AppError::Message(format!("Failed to extract base_url: {e}"))),
        }
    }

    /// 轻量可达性探测：GET `base_url`，收到任意 HTTP 响应即可达。
    ///
    /// - `send()` 在收到响应头时即返回，故计时天然是 TTFB；不读 body。
    /// - reqwest 对任何 HTTP 状态码都返回 `Ok`，只有网络级错误进 `Err`——
    ///   这正是"任何响应都算可达、只有连不上才算失败"的语义。
    /// - `client` 必须不跟随重定向，否则重定向循环会在 `send()` 阶段变成 `Err`，
    ///   把一个明明返回了 3xx 的供应商判为不可达。
    async fn probe_reachability(
        client: &Client,
        base_url: &str,
        timeout: std::time::Duration,
        custom_ua: Option<HeaderValue>,
    ) -> Result<u16, ProbeFailure> {
        let url = base_url.trim();
        if url.is_empty() {
            return Err(ProbeFailure {
                message: "base_url 为空".to_string(),
                kind: None,
            });
        }

        let mut req = client
            .get(url)
            .timeout(timeout)
            .header("accept", "*/*")
            .header("accept-encoding", "identity");
        // 复用供应商自定义 UA（部分网关按 UA 白名单放行），与转发路径口径一致。
        if let Some(ua) = custom_ua {
            req = req.header("user-agent", ua);
        }

        match req.send().await {
            Ok(resp) => Ok(resp.status().as_u16()),
            Err(e) => Err(Self::map_request_error(e)),
        }
    }

    /// 将探测原始结果包装成 `StreamCheckResult`。
    fn build_result(
        result: Result<u16, ProbeFailure>,
        response_time: u64,
        degraded_threshold_ms: u64,
    ) -> StreamCheckResult {
        let tested_at = chrono::Utc::now().timestamp();
        match result {
            Ok(status) => StreamCheckResult {
                status: Self::determine_status(response_time, degraded_threshold_ms),
                success: true,
                message: "Reachable".to_string(),
                response_time_ms: Some(response_time),
                http_status: Some(status),
                tested_at,
                retry_count: 0,
                error_kind: None,
            },
            Err(failure) => StreamCheckResult {
                status: HealthStatus::Failed,
                success: false,
                message: failure.message,
                response_time_ms: Some(response_time),
                http_status: None,
                tested_at,
                retry_count: 0,
                error_kind: failure.kind,
            },
        }
    }

    fn determine_status(latency_ms: u64, threshold: u64) -> HealthStatus {
        if latency_ms <= threshold {
            HealthStatus::Operational
        } else {
            HealthStatus::Degraded
        }
    }

    fn should_retry(result: &StreamCheckResult) -> bool {
        result.error_kind == Some(NetworkErrorKind::Timeout)
            || Self::is_timeout_message(&result.message)
    }

    fn is_timeout_message(msg: &str) -> bool {
        let lower = msg.to_lowercase();
        lower.contains("timeout") || lower.contains("abort") || lower.contains("timed out")
    }

    /// 消息带上原因链（「error sending request」本身看不出是被拦、被拒还是解析失败），
    /// 并去掉 URL（查询参数里可能有 Key）。
    fn map_request_error(e: reqwest::Error) -> ProbeFailure {
        let kind = crate::proxy::error::classify_reqwest_error(&e);
        let message = if e.is_timeout() {
            "Request timeout".to_string()
        } else if e.is_connect() {
            format!(
                "Connection failed: {}",
                crate::proxy::error::describe_reqwest_error(e)
            )
        } else {
            crate::proxy::error::describe_reqwest_error(e)
        };
        ProbeFailure {
            message,
            kind: Some(kind),
        }
    }

    /// Provider 级自定义 User-Agent（`meta.customUserAgent`），与转发路径共用单一口径：
    /// trim、空串视为未设置、非法值静默忽略（返回 `None`）。
    fn custom_user_agent(provider: &Provider) -> Option<HeaderValue> {
        provider
            .meta
            .as_ref()
            .and_then(|meta| meta.custom_user_agent_header().ok().flatten())
    }

    // ===== 各应用 base_url 提取（settings_config 结构互不相同）=====

    /// OpenClaw: `{ baseUrl, apiKey, api, ... }`（camelCase）
    fn extract_openclaw_base_url(provider: &Provider) -> Result<String, AppError> {
        provider
            .settings_config
            .get("baseUrl")
            .and_then(|v| v.as_str())
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                AppError::localized(
                    "openclaw_base_url_missing",
                    "OpenClaw 供应商缺少 baseUrl",
                    "OpenClaw provider is missing `baseUrl`",
                )
            })
    }

    /// Hermes: `{ base_url, api_key, api_mode }`（snake_case）
    fn extract_hermes_base_url(provider: &Provider) -> Result<String, AppError> {
        provider
            .settings_config
            .get("base_url")
            .and_then(|v| v.as_str())
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                AppError::localized(
                    "hermes_base_url_missing",
                    "Hermes 供应商缺少 base_url",
                    "Hermes provider is missing `base_url`",
                )
            })
    }

    /// OpenCode V1: `{ npm, options: { baseURL, apiKey }, ... }`；
    /// V2（原生）: `{ package, settings: { baseURL, apiKey }, ... }`（#8969）。
    ///
    /// 按 `meta.opencodeConfigFormat`（缺省按内容推断）先读本格式的字段，取不到再读
    /// 另一种格式的同名字段。用户未显式填地址时，按 SDK 包回退到包自带默认端点；
    /// openai-compatible 这类包没有默认端点，必须显式填。
    fn resolve_opencode_base_url(provider: &Provider) -> Result<String, AppError> {
        use crate::provider::OpenCodeConfigFormat;

        let settings = &provider.settings_config;
        let format =
            crate::opencode_config::provider_format(settings, provider.opencode_config_format());
        let (url_pointers, package_pointers) = match format {
            OpenCodeConfigFormat::V2 => (
                ["/settings/baseURL", "/options/baseURL"],
                ["/package", "/npm"],
            ),
            OpenCodeConfigFormat::V1 => (
                ["/options/baseURL", "/settings/baseURL"],
                ["/npm", "/package"],
            ),
        };
        let first_str = |pointers: [&str; 2]| {
            pointers.into_iter().find_map(|pointer| {
                settings
                    .pointer(pointer)
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
            })
        };

        if let Some(explicit) = first_str(url_pointers) {
            return Ok(explicit.to_string());
        }

        let fallback = match first_str(package_pointers) {
            Some(
                "@ai-sdk/openai"
                | "@opencode/ai/providers/openai"
                | "@opencode/ai/providers/openai/chat"
                | "@opencode/ai/providers/openai/responses",
            ) => Some("https://api.openai.com/v1"),
            Some("@ai-sdk/anthropic" | "@opencode/ai/providers/anthropic") => {
                Some("https://api.anthropic.com")
            }
            Some("@ai-sdk/google" | "@opencode/ai/providers/google") => {
                Some(DEFAULT_GEMINI_BASE_URL)
            }
            _ => None,
        };

        fallback.map(|s| s.to_string()).ok_or_else(|| {
            AppError::localized(
                "opencode_base_url_missing",
                "OpenCode 供应商缺少 baseURL（V1 为 options.baseURL，V2 为 settings.baseURL），且当前 SDK 包没有默认端点",
                "OpenCode provider is missing a base URL (`options.baseURL` in V1, `settings.baseURL` in V2) and the SDK package has no default endpoint",
            )
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_provider(settings_config: serde_json::Value) -> Provider {
        Provider::with_id(
            "test".to_string(),
            "Test".to_string(),
            settings_config,
            None,
        )
    }

    #[test]
    fn test_default_config_uses_reachability_friendly_values() {
        let config = StreamCheckConfig::default();
        assert_eq!(config.timeout_secs, 8);
        assert_eq!(config.max_retries, 1);
        // 降级阈值沿用旧尺度，避免把 1 秒多的正常延迟误判为"较慢"
        assert_eq!(config.degraded_threshold_ms, 6000);
    }

    #[test]
    fn test_determine_status() {
        assert_eq!(
            StreamCheckService::determine_status(1000, 1500),
            HealthStatus::Operational
        );
        assert_eq!(
            StreamCheckService::determine_status(1500, 1500),
            HealthStatus::Operational
        );
        assert_eq!(
            StreamCheckService::determine_status(1501, 1500),
            HealthStatus::Degraded
        );
    }

    #[test]
    fn test_should_retry_only_on_timeout_like_errors() {
        assert!(StreamCheckService::is_timeout_message("Request timeout"));
        assert!(StreamCheckService::is_timeout_message("request timed out"));
        assert!(StreamCheckService::is_timeout_message("connection abort"));
        // 连接被拒 / DNS 失败不重试
        assert!(!StreamCheckService::is_timeout_message(
            "Connection failed: dns error"
        ));
        assert!(!StreamCheckService::is_timeout_message("Reachable"));
    }

    #[test]
    fn test_should_retry_os_timeout_with_localized_text() {
        // 中文 Windows 上连接超时的系统文本不含 timeout 字样，靠分类重试
        let r = StreamCheckService::build_result(
            Err(ProbeFailure {
                message: "Connection failed: 由于连接方在一段时间后没有正确答复".to_string(),
                kind: Some(NetworkErrorKind::Timeout),
            }),
            8000,
            1500,
        );
        assert!(StreamCheckService::should_retry(&r));
    }

    #[test]
    fn test_build_result_any_http_status_is_reachable() {
        // 任何 HTTP 状态码都算可达（success=true）
        for status in [200u16, 401, 403, 404, 429, 500, 503] {
            let r = StreamCheckService::build_result(Ok(status), 100, 1500);
            assert!(r.success, "status {status} should be reachable");
            assert_eq!(r.status, HealthStatus::Operational);
            assert_eq!(r.http_status, Some(status));
        }
    }

    #[test]
    fn test_build_result_network_error_is_unreachable() {
        let r = StreamCheckService::build_result(
            Err(ProbeFailure {
                message: "Connection failed: refused".to_string(),
                kind: Some(NetworkErrorKind::Refused),
            }),
            5,
            1500,
        );
        assert!(!r.success);
        assert_eq!(r.status, HealthStatus::Failed);
        assert!(r.http_status.is_none());
        assert_eq!(r.error_kind, Some(NetworkErrorKind::Refused));
    }

    #[test]
    fn test_build_result_slow_response_is_degraded() {
        let r = StreamCheckService::build_result(Ok(200), 3000, 1500);
        assert!(r.success);
        assert_eq!(r.status, HealthStatus::Degraded);
    }

    #[test]
    fn test_resolve_opencode_base_url_explicit_wins() {
        let p = make_provider(serde_json::json!({
            "npm": "@ai-sdk/openai",
            "options": { "baseURL": "https://proxy.local/v1", "apiKey": "k" },
            "models": {},
        }));
        let resolved = StreamCheckService::resolve_opencode_base_url(&p).unwrap();
        assert_eq!(resolved, "https://proxy.local/v1");
    }

    #[test]
    fn test_resolve_opencode_base_url_falls_back_for_known_npm() {
        let p = make_provider(serde_json::json!({
            "npm": "@ai-sdk/anthropic",
            "options": { "apiKey": "k" },
            "models": {},
        }));
        let resolved = StreamCheckService::resolve_opencode_base_url(&p).unwrap();
        assert_eq!(resolved, "https://api.anthropic.com");
    }

    #[test]
    fn test_resolve_opencode_base_url_errors_for_openai_compatible_without_url() {
        let p = make_provider(serde_json::json!({
            "npm": "@ai-sdk/openai-compatible",
            "options": { "apiKey": "k" },
            "models": {},
        }));
        let result = StreamCheckService::resolve_opencode_base_url(&p);
        assert!(result.is_err());
    }

    fn make_v2_provider(settings_config: serde_json::Value) -> Provider {
        let mut p = make_provider(settings_config);
        p.meta = Some(crate::provider::ProviderMeta {
            opencode_config_format: Some(crate::provider::OpenCodeConfigFormat::V2),
            ..Default::default()
        });
        p
    }

    #[test]
    fn test_resolve_opencode_base_url_reads_v2_settings() {
        // #8969：V2 原生声明的地址在 settings.baseURL
        let p = make_v2_provider(serde_json::json!({
            "name": "SGLang",
            "package": "@opencode/ai/providers/openai-compatible",
            "settings": { "baseURL": "http://10.0.0.1/v1", "apiKey": "EMPTY" },
            "models": { "m": { "modelID": "m" } },
        }));
        assert_eq!(
            StreamCheckService::resolve_opencode_base_url(&p).unwrap(),
            "http://10.0.0.1/v1"
        );

        // 未标注格式时按内容推断为 V2
        let inferred = make_provider(p.settings_config.clone());
        assert_eq!(
            StreamCheckService::resolve_opencode_base_url(&inferred).unwrap(),
            "http://10.0.0.1/v1"
        );
    }

    #[test]
    fn test_resolve_opencode_base_url_v2_package_defaults() {
        let p = make_v2_provider(serde_json::json!({
            "package": "@opencode/ai/providers/anthropic",
            "settings": { "apiKey": "k" },
        }));
        assert_eq!(
            StreamCheckService::resolve_opencode_base_url(&p).unwrap(),
            "https://api.anthropic.com"
        );

        let p = make_v2_provider(serde_json::json!({
            "package": "@opencode/ai/providers/openai/responses",
        }));
        assert_eq!(
            StreamCheckService::resolve_opencode_base_url(&p).unwrap(),
            "https://api.openai.com/v1"
        );

        let p = make_v2_provider(serde_json::json!({
            "package": "@opencode/ai/providers/openai-compatible",
            "settings": { "apiKey": "k" },
        }));
        assert!(StreamCheckService::resolve_opencode_base_url(&p).is_err());
    }

    #[test]
    fn test_resolve_opencode_base_url_v2_falls_back_to_v1_options() {
        let p = make_v2_provider(serde_json::json!({
            "package": "@opencode/ai/providers/openai-compatible",
            "options": { "baseURL": "https://legacy.example/v1" },
        }));
        assert_eq!(
            StreamCheckService::resolve_opencode_base_url(&p).unwrap(),
            "https://legacy.example/v1"
        );
    }

    #[test]
    fn test_extract_openclaw_base_url_missing_errors() {
        let p = make_provider(serde_json::json!({ "apiKey": "k", "api": "openai-completions" }));
        assert!(StreamCheckService::extract_openclaw_base_url(&p).is_err());

        let p2 = make_provider(serde_json::json!({ "baseUrl": "https://api.deepseek.com/v1" }));
        assert_eq!(
            StreamCheckService::extract_openclaw_base_url(&p2).unwrap(),
            "https://api.deepseek.com/v1"
        );
    }

    #[test]
    fn test_resolve_base_url_uses_explicit_url_or_errors_when_missing() {
        // 有显式 base_url → 直接用
        let p = make_provider(
            serde_json::json!({ "env": { "ANTHROPIC_BASE_URL": "https://relay.example/v1" } }),
        );
        assert_eq!(
            StreamCheckService::resolve_base_url(&AppType::Claude, &p).unwrap(),
            "https://relay.example/v1"
        );

        // 缺 base_url（官方留空 / 用户忘填）→ 报错。官方供应商的检测按钮在前端已隐藏，
        // 不会走到这里；不做官方端点回退（避免给忘填地址的第三方误显绿灯）。
        let empty = make_provider(serde_json::json!({ "env": {} }));
        assert!(StreamCheckService::resolve_base_url(&AppType::Claude, &empty).is_err());

        let mut official = make_provider(serde_json::json!({ "auth": {}, "config": "" }));
        official.id = crate::database::CODEX_OFFICIAL_PROVIDER_ID.to_string();
        official.category = Some("official".to_string());
        assert!(StreamCheckService::resolve_base_url(&AppType::Codex, &official).is_err());
    }

    #[test]
    fn test_resolve_base_url_agy_uses_gemini_env_and_google_default() {
        let custom = make_provider(
            serde_json::json!({ "env": { "GEMINI_API_KEY": "k", "GOOGLE_GEMINI_BASE_URL": "https://relay.example/" } }),
        );
        assert_eq!(
            StreamCheckService::resolve_base_url(&AppType::Agy, &custom).unwrap(),
            "https://relay.example"
        );

        let unset = make_provider(serde_json::json!({ "env": { "GEMINI_API_KEY": "k" } }));
        assert_eq!(
            StreamCheckService::resolve_base_url(&AppType::Agy, &unset).unwrap(),
            DEFAULT_GEMINI_BASE_URL
        );

        let mut official = make_provider(serde_json::json!({ "env": {} }));
        official.category = Some("official".to_string());
        assert!(StreamCheckService::resolve_base_url(&AppType::Agy, &official).is_err());
    }

    #[test]
    fn test_resolve_base_url_copilot_uses_byok_endpoint_only() {
        let custom = make_provider(serde_json::json!({
            "provider": { "baseUrl": "https://relay.example/v1" },
            "models": [{ "id": "gpt-5.4" }]
        }));
        assert_eq!(
            StreamCheckService::resolve_base_url(&AppType::Copilot, &custom).unwrap(),
            "https://relay.example/v1"
        );
        let login = make_provider(serde_json::json!({ "env": { "COPILOT_MODEL": "auto" } }));
        assert!(StreamCheckService::resolve_base_url(&AppType::Copilot, &login).is_err());

        let qoder = make_provider(serde_json::json!({
            "baseUrl": "https://api.example.com/v1/",
            "apiKey": "${KEY}"
        }));
        assert_eq!(
            StreamCheckService::resolve_base_url(&AppType::Qoder, &qoder).unwrap(),
            "https://api.example.com/v1"
        );
    }

    #[tokio::test]
    async fn test_agy_reachability_check_end_to_end() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                let mut buf = [0u8; 1024];
                let _ = socket.read(&mut buf).await;
                let _ = socket
                    .write_all(
                        b"HTTP/1.1 404 Not Found\r\ncontent-length: 0\r\nconnection: close\r\n\r\n",
                    )
                    .await;
            }
        });
        let provider = make_provider(serde_json::json!({
            "env": { "GEMINI_API_KEY": "k", "GOOGLE_GEMINI_BASE_URL": format!("http://{addr}") }
        }));
        let result = StreamCheckService::check_with_retry(
            &AppType::Agy,
            &provider,
            &StreamCheckConfig::default(),
            None,
        )
        .await
        .unwrap();
        assert!(result.success, "{}", result.message);
        assert_eq!(result.http_status, Some(404));
    }

    /// 回归 #5747：网关 `/v1` ↔ `/v1/` 互相 301。探测若跟随重定向会撞上限报错、
    /// 误判不可达；收到第一个 3xx 就应判为可达。
    #[tokio::test]
    async fn test_redirect_loop_is_reachable() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                let mut buf = [0u8; 1024];
                let n = socket.read(&mut buf).await.unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]);
                let target = if req.starts_with("GET /v1/ ") {
                    "/v1"
                } else {
                    "/v1/"
                };
                let resp = format!(
                    "HTTP/1.1 301 Moved Permanently\r\nlocation: http://{addr}{target}\r\ncontent-length: 0\r\nconnection: close\r\n\r\n"
                );
                let _ = socket.write_all(resp.as_bytes()).await;
            }
        });
        let provider = make_provider(serde_json::json!({
            "env": { "ANTHROPIC_BASE_URL": format!("http://{addr}/v1") }
        }));
        let result = StreamCheckService::check_with_retry(
            &AppType::Claude,
            &provider,
            &StreamCheckConfig::default(),
            None,
        )
        .await
        .unwrap();
        assert!(result.success, "{}", result.message);
        assert_eq!(result.http_status, Some(301));
    }
}
