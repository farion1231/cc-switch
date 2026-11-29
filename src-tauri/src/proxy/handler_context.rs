//! 请求上下文模块
//!
//! 提供请求生命周期的上下文管理，封装通用初始化逻辑

use crate::app_config::AppType;
use crate::mode::stack::StackTarget;
use crate::provider::Provider;
use crate::proxy::{
    extract_session_id,
    forwarder::RequestForwarder,
    server::ProxyState,
    types::{
        AppProxyConfig, CopilotOptimizerConfig, OptimizerConfig, PrivacyFilterConfig,
        RectifierConfig,
    },
    ProxyError,
};
use axum::http::HeaderMap;
use std::time::Instant;

/// 流式超时配置
#[derive(Debug, Clone, Copy)]
pub struct StreamingTimeoutConfig {
    /// 首字节超时（秒），0 表示禁用
    pub first_byte_timeout: u64,
    /// 静默期超时（秒），0 表示禁用
    pub idle_timeout: u64,
}

/// 请求上下文
///
/// 贯穿整个请求生命周期，包含：
/// - 计时信息
/// - 应用级代理配置（per-app）
/// - 选中的 Provider 列表（用于故障转移）
/// - 请求模型名称
/// - 日志标签
/// - Session ID（用于日志关联）
pub struct RequestContext {
    /// 请求开始时间
    pub start_time: Instant,
    /// 应用级代理配置（per-app，包含重试次数和超时配置）
    pub app_config: AppProxyConfig,
    /// 选中的 Provider（故障转移链的第一个）
    pub provider: Provider,
    /// 完整的 Provider 列表（用于故障转移）
    providers: Vec<Provider>,
    /// 请求开始时的"当前供应商"（用于判断是否需要同步 UI/托盘）
    ///
    /// 这里使用本地 settings 的设备级 current provider。
    /// 代理模式下如果实际使用的 provider 与此不一致，会触发切换以确保 UI 始终准确。
    pub current_provider_id: String,
    pub(crate) route_revision: u64,
    /// 请求中的模型名称
    pub request_model: String,
    /// 实际发往上游的模型名（路由接管/模型映射后的真值，forward 成功后回填）。
    ///
    /// usage 归因的兜底顺序：上游响应回显 → outbound_model → request_model。
    /// 不能直接用 request_model 兜底：接管场景下它是映射前的客户端别名。
    pub outbound_model: Option<String>,
    /// 日志标签（如 "Claude"、"Codex"、"Gemini"）
    pub tag: &'static str,
    /// 应用类型字符串（如 "claude"、"codex"、"gemini"）
    pub app_type_str: &'static str,
    /// 应用类型（预留，目前通过 app_type_str 使用）
    pub app_type: AppType,
    /// Session ID（从客户端请求提取或新生成）
    pub session_id: String,
    /// Session ID 是否由客户端提供。生成的 UUID 不能作为上游缓存 key，否则每个请求都会换 key。
    pub session_client_provided: bool,
    /// 整流器配置
    pub rectifier_config: RectifierConfig,
    /// 优化器配置
    pub optimizer_config: OptimizerConfig,
    /// Copilot 优化器配置
    pub copilot_optimizer_config: CopilotOptimizerConfig,
    /// 隐私过滤器配置
    pub privacy_filter_config: PrivacyFilterConfig,
    /// Stack 模型的请求（`mode::stack`）：直达 Stack 里的那一家，不读也不写任何路由状态。
    pub is_stack: bool,
    /// 统一网关请求的归属（组、模型、成员、账号）；直连请求为 None。
    pub gateway_attribution: Option<crate::proxy::usage::logger::GatewayUsageAttribution>,
}

impl RequestContext {
    /// 创建请求上下文
    ///
    /// # Arguments
    /// * `state` - 代理服务器状态
    /// * `body` - 请求体 JSON
    /// * `headers` - 请求头（用于提取 Session ID）
    /// * `app_type` - 应用类型
    /// * `tag` - 日志标签
    /// * `app_type_str` - 应用类型字符串
    /// * `stack` - Stack 模型的目标（请求体里的 `model` 已换成上游名）
    ///
    /// # Errors
    /// 返回 `ProxyError` 如果 Provider 选择失败
    pub async fn new(
        state: &ProxyState,
        body: &serde_json::Value,
        headers: &HeaderMap,
        app_type: AppType,
        tag: &'static str,
        app_type_str: &'static str,
        stack: Option<StackTarget>,
    ) -> Result<Self, ProxyError> {
        let start_time = Instant::now();
        let route_revision = state.db.route_revision(&app_type);

        // 从数据库读取应用级代理配置（per-app）
        let mut app_config = state
            .db
            .get_proxy_config_for_app(&app_type)
            .await
            .map_err(|e| ProxyError::DatabaseError(e.to_string()))?;

        let app = app_type.clone();
        let needs_route = stack.is_none();
        let check_stack = needs_route && app_config.auto_failover_enabled;
        let (
            rectifier_config,
            optimizer_config,
            copilot_optimizer_config,
            privacy_filter_config,
            current_provider,
            stack_mode,
        ) = state
            .db
            .run_blocking(move |db| {
                Ok((
                    db.get_rectifier_config().unwrap_or_default(),
                    db.get_optimizer_config().unwrap_or_default(),
                    db.get_copilot_optimizer_config().unwrap_or_default(),
                    db.get_privacy_filter_config().unwrap_or_default(),
                    if needs_route {
                        crate::mode::current::provider_in_use(db, &app)
                            .ok()
                            .flatten()
                    } else {
                        None
                    },
                    check_stack && crate::mode::stack::stack_mode_now(&app),
                ))
            })
            .await
            .map_err(|e| ProxyError::DatabaseError(e.to_string()))?;

        // 提取 Session ID
        let session_result = extract_session_id(headers, body, app_type_str);
        let session_id = session_result.session_id;

        log::debug!(
            "[{}] Session ID: {} (from {:?}, client_provided: {})",
            tag,
            session_id,
            session_result.source,
            session_result.client_provided
        );

        let is_stack = stack.is_some();
        let (provider, providers, current_provider_id, request_model) = match stack {
            Some(target) => {
                // Stack 模型：只发往 Stack 里的那一家，不读代理路由、不经熔断器选家。按「单家、
                // 不转移」处理：换成有效副本，转发和读响应两个阶段都从这里取，超时和重试
                // 跟着关掉（见 `create_forwarder`）。
                app_config.auto_failover_enabled = false;
                log::debug!(
                    "[{}] Stacked model {} → provider {}, upstream model {}, session: {}",
                    tag,
                    target.original_model,
                    target.provider.name,
                    target.upstream_model,
                    session_id
                );
                let current_provider_id = target.provider.id.clone();
                (
                    target.provider.clone(),
                    vec![target.provider],
                    current_provider_id,
                    target.original_model,
                )
            }
            None => {
                let current_provider_id = current_provider
                    .as_ref()
                    .map(|provider| provider.id.clone())
                    .unwrap_or_default();

                // 从请求体提取模型名称
                let request_model = body
                    .get("model")
                    .and_then(|m| m.as_str())
                    .unwrap_or("unknown")
                    .to_string();

                // Stack 模式不做故障转移：只发往默认那家，和故障转移关着时一样跳过熔断器选家；
                // 队列留着，回到路由模式恢复。故障转移本来就关着时不用读模式。
                let providers = if stack_mode {
                    app_config.auto_failover_enabled = false;
                    vec![current_provider.ok_or(ProxyError::NoProvidersConfigured)?]
                } else {
                    // 使用共享的 ProviderRouter 选择 Provider（熔断器状态跨请求保持）
                    // 注意：只在这里调用一次，结果传递给 forwarder，避免重复消耗 HalfOpen 名额
                    state
                        .provider_router
                        .select_providers_with_current(
                            &app_type,
                            current_provider,
                            app_config.auto_failover_enabled,
                        )
                        .await
                        .map_err(|e| match e {
                            crate::error::AppError::AllProvidersCircuitOpen => {
                                ProxyError::AllProvidersCircuitOpen
                            }
                            crate::error::AppError::NoProvidersConfigured => {
                                ProxyError::NoProvidersConfigured
                            }
                            _ => ProxyError::DatabaseError(e.to_string()),
                        })?
                };

                let provider = providers
                    .first()
                    .cloned()
                    .ok_or(ProxyError::NoAvailableProvider)?;

                log::debug!(
                    "[{}] Provider: {}, model: {}, failover chain: {} providers, session: {}",
                    tag,
                    provider.name,
                    request_model,
                    providers.len(),
                    session_id
                );
                (provider, providers, current_provider_id, request_model)
            }
        };

        Ok(Self {
            start_time,
            app_config,
            provider,
            providers,
            current_provider_id,
            route_revision,
            request_model,
            outbound_model: None,
            tag,
            app_type_str,
            app_type,
            session_id,
            session_client_provided: session_result.client_provided,
            rectifier_config,
            optimizer_config,
            copilot_optimizer_config,
            privacy_filter_config,
            is_stack,
            gateway_attribution: None,
        })
    }

    /// 网关请求的上下文：供应商与上游模型已经由两级规划固定。
    ///
    /// 摘要是「单家、已解析模型、不走旧路由状态」：执行器只负责把这一次尝试发出去，
    /// 失败转移由网关计划决定。超时取组策略，不再读应用级重试次数。
    #[allow(clippy::too_many_arguments)]
    pub async fn new_gateway(
        state: &ProxyState,
        app_type: AppType,
        tag: &'static str,
        app_type_str: &'static str,
        provider: Provider,
        request_model: String,
        session_id: String,
        session_client_provided: bool,
        first_token_timeout_ms: u64,
        idle_timeout_ms: u64,
        total_timeout_ms: u64,
    ) -> Result<Self, ProxyError> {
        let (rectifier_config, optimizer_config, copilot_optimizer_config, privacy_filter_config) =
            state
                .db
                .run_blocking(|db| {
                    Ok((
                        db.get_rectifier_config().unwrap_or_default(),
                        db.get_optimizer_config().unwrap_or_default(),
                        db.get_copilot_optimizer_config().unwrap_or_default(),
                        db.get_privacy_filter_config().unwrap_or_default(),
                    ))
                })
                .await
                .map_err(|e| ProxyError::DatabaseError(e.to_string()))?;
        let mut app_config = state
            .db
            .get_proxy_config_for_app(&app_type)
            .await
            .map_err(|e| ProxyError::DatabaseError(e.to_string()))?;
        // 超时是秒；策略是毫秒。向上取整，避免 1ms 被截成 0 而关掉超时。
        app_config.streaming_first_byte_timeout =
            first_token_timeout_ms.div_ceil(1000).max(1) as u32;
        app_config.streaming_idle_timeout = idle_timeout_ms.div_ceil(1000).max(1) as u32;
        app_config.non_streaming_timeout = total_timeout_ms.div_ceil(1000).max(1) as u32;
        app_config.max_retries = 0;
        app_config.auto_failover_enabled = true;
        let provider_id = provider.id.clone();
        log::debug!(
            "[{tag}] 网关尝试: provider={}, model={}, session={session_id}",
            provider_id,
            request_model
        );
        let provider = provider;
        let providers = vec![provider.clone()];
        Ok(Self {
            start_time: Instant::now(),
            app_config,
            provider,
            providers,
            current_provider_id: provider_id,
            route_revision: 0,
            request_model,
            outbound_model: None,
            tag,
            app_type_str,
            app_type,
            session_id,
            session_client_provided,
            rectifier_config,
            optimizer_config,
            copilot_optimizer_config,
            privacy_filter_config,
            is_stack: true,
            gateway_attribution: None,
        })
    }

    /// 从 URI 提取模型名称（Gemini 专用）
    ///
    /// Gemini API 的模型名称在 URI 中，格式如：
    /// `/v1beta/models/gemini-pro:generateContent`
    pub fn with_model_from_uri(mut self, uri: &axum::http::Uri) -> Self {
        // 用 path() 而不是 path_and_query()：模型名必须从路径段中解析，
        // 否则 GET /v1beta/models/<id>?key=... 会把 query 拼到 request_model 上。
        let endpoint = uri.path();

        self.request_model =
            extract_gemini_model_from_path(endpoint).unwrap_or_else(|| "unknown".to_string());

        self
    }

    /// 创建 RequestForwarder
    ///
    /// 使用共享的 ProviderRouter，确保熔断器状态跨请求保持
    ///
    /// 配置生效规则：
    /// - 故障转移开启：超时配置正常生效（0 表示禁用超时）
    /// - 故障转移关闭：超时配置不生效（全部传入 0）
    pub fn create_forwarder(&self, state: &ProxyState) -> RequestForwarder {
        let (non_streaming_timeout, first_byte_timeout, idle_timeout) =
            if self.app_config.auto_failover_enabled {
                // 故障转移开启：使用配置的值（0 = 禁用超时）
                (
                    self.app_config.non_streaming_timeout as u64,
                    self.app_config.streaming_first_byte_timeout as u64,
                    self.app_config.streaming_idle_timeout as u64,
                )
            } else {
                // 故障转移关闭：不启用超时配置
                log::debug!(
                    "[{}] Failover disabled, timeout configs are bypassed",
                    self.tag
                );
                (0, 0, 0)
            };

        // 故障转移关闭时强制 max_retries=0（仅尝试 1 个 provider），与「不超时 + 不切换」语义一致。
        let max_retries = if self.app_config.auto_failover_enabled {
            self.app_config.max_retries
        } else {
            0
        };

        RequestForwarder::new(
            state.provider_router.clone(),
            non_streaming_timeout,
            state.status.clone(),
            state.current_providers.clone(),
            state.gemini_shadow.clone(),
            state.codex_chat_history.clone(),
            state.failover_manager.clone(),
            state.app_handle.clone(),
            self.current_provider_id.clone(),
            self.session_id.clone(),
            self.session_client_provided,
            first_byte_timeout,
            idle_timeout,
            self.rectifier_config.clone(),
            self.optimizer_config.clone(),
            self.copilot_optimizer_config.clone(),
            max_retries,
        )
        .stack_request(self.is_stack)
        .failover_chain(self.app_config.auto_failover_enabled)
        .route_revision(self.route_revision)
        .privacy_filter(self.privacy_filter_config.clone())
        .copilot_auto_sessions(state.copilot_auto_sessions.clone())
    }

    /// 获取 Provider 列表（用于故障转移）
    ///
    /// 返回在创建上下文时已选择的 providers，避免重复调用 select_providers()
    pub fn get_providers(&self) -> &[Provider] {
        &self.providers
    }

    /// 计算请求延迟（毫秒）
    #[inline]
    pub fn latency_ms(&self) -> u64 {
        self.start_time.elapsed().as_millis() as u64
    }

    /// 获取流式超时配置
    ///
    /// 配置生效规则：
    /// - 故障转移开启：返回配置的值（0 表示禁用超时检查）
    /// - 故障转移关闭：返回 0（禁用超时检查）
    #[inline]
    pub fn streaming_timeout_config(&self) -> StreamingTimeoutConfig {
        if self.app_config.auto_failover_enabled {
            // 故障转移开启：使用配置的值（0 = 禁用超时）
            StreamingTimeoutConfig {
                first_byte_timeout: self.app_config.streaming_first_byte_timeout as u64,
                idle_timeout: self.app_config.streaming_idle_timeout as u64,
            }
        } else {
            // 故障转移关闭：禁用流式超时检查
            StreamingTimeoutConfig {
                first_byte_timeout: 0,
                idle_timeout: 0,
            }
        }
    }
}

/// Pull the Gemini model name out of an API path.
///
/// Accepts forms like `/v1beta/models/gemini-pro:generateContent`,
/// `/v1/models/gemini-1.5-flash`, `gemini/v1beta/models/<model>:streamGenerateContent`.
/// Returns `None` when no `models/<name>` segment is present.
pub fn extract_gemini_model_from_path(endpoint: &str) -> Option<String> {
    let segments: Vec<&str> = endpoint.split('/').collect();
    segments
        .iter()
        .position(|s| *s == "models")
        .and_then(|i| segments.get(i + 1).copied())
        // 防御性裁剪：即便调用方传入带 ? 或 :action 的字符串，也只保留 model id 本身
        .map(|s| s.split('?').next().unwrap_or(s))
        .map(|s| s.split(':').next().unwrap_or(s))
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string())
}

#[cfg(test)]
mod tests {
    use super::extract_gemini_model_from_path;

    #[test]
    fn extract_model_from_gemini_paths() {
        for (case, path, model) in [
            (
                "extract_model_with_action",
                "/v1beta/models/gemini-pro:generateContent",
                "gemini-pro",
            ),
            (
                "extract_model_with_dotted_version",
                "/v1beta/models/gemini-1.5-flash:streamGenerateContent",
                "gemini-1.5-flash",
            ),
            (
                "extract_model_without_action",
                "/v1/models/gemini-1.5-pro",
                "gemini-1.5-pro",
            ),
            (
                "extract_model_with_proxy_prefix",
                "/gemini/v1beta/models/gemini-2.0-flash:countTokens",
                "gemini-2.0-flash",
            ),
            (
                "extract_model_with_query_string",
                "/v1beta/models/gemini-pro:generateContent?key=abc",
                "gemini-pro",
            ),
            // GET /v1beta/models/<id>?key=... 无 action verb，仅靠 ':' 拆分会把 query 带进 model 名。
            // 修复后应该把 query 剥掉。
            (
                "extract_model_get_with_query_only",
                "/v1beta/models/gemini-pro?key=abc",
                "gemini-pro",
            ),
            (
                "extract_model_get_with_proxy_prefix_and_query",
                "/gemini/v1beta/models/gemini-2.0-flash?key=abc",
                "gemini-2.0-flash",
            ),
        ] {
            assert_eq!(
                extract_gemini_model_from_path(path).as_deref(),
                Some(model),
                "{case}"
            );
        }
    }

    #[test]
    fn extract_model_missing_segment() {
        assert_eq!(extract_gemini_model_from_path("/v1beta/operations"), None);
    }

    #[test]
    fn extract_model_trailing_models_segment() {
        // `/v1beta/models` (list endpoint) has no following segment → None.
        assert_eq!(extract_gemini_model_from_path("/v1beta/models"), None);
    }
}
