//! 错误类型到 HTTP 状态码的映射
//!
//! 将 ProxyError 映射到合适的 HTTP 状态码，用于日志记录和手动构建错误响应

use super::ProxyError;

/// 将 ProxyError 映射到 HTTP 状态码
///
/// 映射规则：
/// - 上游错误：直接使用上游返回的状态码
/// - 超时：504 Gateway Timeout
/// - 连接失败：502 Bad Gateway
/// - 无可用 Provider：503 Service Unavailable
/// - 重试耗尽：503 Service Unavailable
/// - 认证错误：401 Unauthorized
/// - 配置/请求错误：400 Bad Request
/// - 转换错误：422 Unprocessable Entity
/// - 请求体超限：413；上游响应体超限：502
/// - 本地服务与内部错误：500 Internal Server Error
///
/// 不用通配分支：新增 `ProxyError` 变体时编译器会要求在这里给出状态码。
pub fn map_proxy_error_to_status(error: &ProxyError) -> u16 {
    match error {
        // 服务状态错误：与 IntoResponse 保持一致
        ProxyError::AlreadyRunning => 409,
        ProxyError::NotRunning => 503,

        // 上游错误：使用实际状态码
        ProxyError::UpstreamError { status, .. } => *status,

        // 超时错误：504 Gateway Timeout
        ProxyError::Timeout(_) => 504,

        // 转发失败/连接失败：502 Bad Gateway
        ProxyError::ForwardFailed(_) => 502,

        // 无可用 Provider：503 Service Unavailable
        ProxyError::NoAvailableProvider => 503,

        // 所有供应商已熔断：503 Service Unavailable
        ProxyError::AllProvidersCircuitOpen => 503,

        // 未配置供应商：503 Service Unavailable
        ProxyError::NoProvidersConfigured => 503,

        // 重试耗尽：503 Service Unavailable
        ProxyError::MaxRetriesExceeded => 503,

        // 配置错误/无效请求：400 Bad Request
        ProxyError::ConfigError(_) | ProxyError::InvalidRequest(_) => 400,

        // 认证错误：401 Unauthorized
        ProxyError::AuthError(_) => 401,
        ProxyError::CodexQuotaProtection(_) | ProxyError::CodexOfficialLoginPaused => 403,

        // 转换错误：422 Unprocessable Entity
        ProxyError::TransformError(_) => 422,

        // 请求体超限：413；上游响应体超限：502（与 IntoResponse 保持一致）
        ProxyError::RequestBodyTooLarge(_) => 413,
        ProxyError::ResponseBodyTooLarge(_) => 502,

        // 本地服务与内部错误：500 Internal Server Error
        ProxyError::DatabaseError(_)
        | ProxyError::BindFailed(_)
        | ProxyError::StopTimeout
        | ProxyError::StopFailed(_)
        | ProxyError::Internal(_) => 500,
    }
}

/// 将 ProxyError 转换为用户友好的错误消息
pub fn get_error_message(error: &ProxyError) -> String {
    match error {
        ProxyError::UpstreamError { status, body } => {
            // 上游没给内容时要明说，否则用户会以为是 CC Switch 把错误内容吞了（#6895）
            let body = body
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or("上游未返回错误内容");
            format!("上游错误 ({status}): {body}")
        }
        ProxyError::Timeout(msg) => format!("请求超时: {msg}"),
        ProxyError::ForwardFailed(msg) => format!("转发失败: {msg}"),
        ProxyError::NoAvailableProvider => "无可用 Provider".to_string(),
        ProxyError::AllProvidersCircuitOpen => "所有供应商已熔断，无可用渠道".to_string(),
        ProxyError::NoProvidersConfigured => "未配置供应商".to_string(),
        ProxyError::MaxRetriesExceeded => "所有 Provider 都失败，重试耗尽".to_string(),
        ProxyError::DatabaseError(msg) => format!("数据库错误: {msg}"),
        ProxyError::TransformError(msg) => format!("请求/响应转换错误: {msg}"),
        _ => error.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_map_upstream_error() {
        let error = ProxyError::UpstreamError {
            status: 401,
            body: Some("Unauthorized".to_string()),
        };
        assert_eq!(map_proxy_error_to_status(&error), 401);
    }

    #[test]
    fn test_map_timeout_error() {
        let error = ProxyError::Timeout("Request timeout".to_string());
        assert_eq!(map_proxy_error_to_status(&error), 504);
    }

    #[test]
    fn test_map_connection_error() {
        let error = ProxyError::ForwardFailed("Connection refused".to_string());
        assert_eq!(map_proxy_error_to_status(&error), 502);
    }

    #[test]
    fn test_map_no_provider_error() {
        let error = ProxyError::NoAvailableProvider;
        assert_eq!(map_proxy_error_to_status(&error), 503);
    }

    #[test]
    fn test_map_status_matches_proxy_error_response_semantics() {
        assert_eq!(
            map_proxy_error_to_status(&ProxyError::CodexQuotaProtection("protected".to_string())),
            403
        );
        assert_eq!(
            map_proxy_error_to_status(&ProxyError::CodexOfficialLoginPaused),
            403
        );
        assert_eq!(
            map_proxy_error_to_status(&ProxyError::AuthError("bad token".to_string())),
            401
        );
        assert_eq!(
            map_proxy_error_to_status(&ProxyError::ConfigError("bad config".to_string())),
            400
        );
        assert_eq!(
            map_proxy_error_to_status(&ProxyError::InvalidRequest("bad request".to_string())),
            400
        );
        assert_eq!(
            map_proxy_error_to_status(&ProxyError::TransformError("bad transform".to_string())),
            422
        );
    }

    #[test]
    fn test_get_error_message() {
        let error = ProxyError::UpstreamError {
            status: 500,
            body: Some("Internal Server Error".to_string()),
        };
        let msg = get_error_message(&error);
        assert!(msg.contains("上游错误"));
        assert!(msg.contains("500"));
        assert!(msg.contains("Internal Server Error"));
    }

    #[test]
    fn test_get_error_message_empty_body() {
        let error_empty = ProxyError::UpstreamError {
            status: 502,
            body: Some("   ".to_string()),
        };
        assert_eq!(
            get_error_message(&error_empty),
            "上游错误 (502): 上游未返回错误内容"
        );

        let error_none = ProxyError::UpstreamError {
            status: 502,
            body: None,
        };
        assert_eq!(
            get_error_message(&error_none),
            "上游错误 (502): 上游未返回错误内容"
        );
    }

    /// 手动构建错误响应（Codex 转发失败、日志）用的状态码必须和 `IntoResponse` 一致
    #[test]
    fn test_map_status_matches_into_response_for_every_variant() {
        use axum::response::IntoResponse;

        let errors = vec![
            ProxyError::RequestBodyTooLarge(1024),
            ProxyError::ResponseBodyTooLarge(1024),
            ProxyError::AlreadyRunning,
            ProxyError::NotRunning,
            ProxyError::BindFailed("bind".to_string()),
            ProxyError::StopTimeout,
            ProxyError::StopFailed("stop".to_string()),
            ProxyError::ForwardFailed("forward".to_string()),
            ProxyError::NoAvailableProvider,
            ProxyError::AllProvidersCircuitOpen,
            ProxyError::NoProvidersConfigured,
            ProxyError::UpstreamError {
                status: 429,
                body: None,
            },
            ProxyError::MaxRetriesExceeded,
            ProxyError::DatabaseError("db".to_string()),
            ProxyError::ConfigError("config".to_string()),
            ProxyError::TransformError("transform".to_string()),
            ProxyError::InvalidRequest("request".to_string()),
            ProxyError::Timeout("timeout".to_string()),
            ProxyError::AuthError("auth".to_string()),
            ProxyError::CodexQuotaProtection("quota".to_string()),
            ProxyError::CodexOfficialLoginPaused,
            ProxyError::Internal("internal".to_string()),
        ];

        for error in errors {
            let label = format!("{error:?}");
            let mapped = map_proxy_error_to_status(&error);
            let response = error.into_response().status().as_u16();
            assert_eq!(mapped, response, "status mismatch for {label}");
        }
    }
}
