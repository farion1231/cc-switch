//! 请求转发器
//!
//! 负责将请求转发到上游Provider，支持故障转移

mod copilot;
mod diagnostics;
mod endpoint;
mod forward_exchange;
mod headers;
mod managed_auth;
mod opencode;
mod request_body;
mod request_plan;
mod response_check;
mod send;

use super::hyper_client::{ProxyResponse, MAX_RESPONSE_BODY_BYTES};
use super::{
    body_filter::filter_private_params_with_whitelist,
    content_encoding::{decompress_body_with_limit, get_content_encoding},
    error::*,
    failover_switch::FailoverSwitchManager,
    json_canonical::{canonicalize_value, short_value_hash},
    log_codes::fwd as log_fwd,
    opaque_state_rectifier::{
        carries_encrypted_agent_task, carries_opaque_state, detect_opaque_state_rejection,
        rectify_claude_responses_replay, rectify_opaque_state, unreadable_agent_task_error,
        OpaqueStateRejection,
    },
    provider_router::ProviderRouter,
    providers::{
        codex_chat_history::CodexChatHistoryStore, gemini_shadow::GeminiShadowStore, get_adapter,
        AuthInfo, AuthStrategy, ClaudeAdapter, ProviderAdapter, ProviderType,
    },
    thinking_budget_rectifier::{
        rectify_thinking_budget, rectify_thinking_disabled, should_rectify_thinking_budget,
        should_rectify_thinking_disabled,
    },
    thinking_rectifier::{
        normalize_thinking_type, rectify_anthropic_request, should_rectify_thinking_signature,
    },
    types::{
        CopilotOptimizerConfig, OptimizerConfig, PrivacyFilterConfig, ProxyStatus, RectifierConfig,
    },
    upstream_stream_mode::{self, UpstreamStreamMode, UpstreamWire},
    ProxyError,
};
use crate::commands::{CodexOAuthState, CopilotAuthState, XaiOAuthState};
use crate::provider_kind::{is_copilot_url, ProviderKind};
use crate::proxy::providers::copilot_auth::{CopilotAuthError, CopilotAuthManager};
use crate::proxy::providers::copilot_model_map::{
    transport_for, CopilotProtocol, CopilotTransport, ResolvedCopilotModel,
};
use crate::proxy::providers::xai_oauth_auth::XaiOAuthManager;
use crate::{
    app_config::AppType,
    provider::{CodexCopilotApiFormat, LocalProxyRequestOverrides, Provider},
};
use bytes::Bytes;
use copilot::*;
use diagnostics::*;
use endpoint::*;
use futures::StreamExt;
use headers::*;
use http::Extensions;
use opencode::*;
pub use request_body::ForwardBody;
use request_body::*;
use request_plan::*;
use response_check::*;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::sync::Arc;
use tauri::Manager;
use tokio::sync::RwLock;

const PROXY_AUTH_PLACEHOLDER: &str = "PROXY_MANAGED";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CodexUpstreamFormat {
    NativeResponses,
    ChatCompletions,
    Anthropic,
    GeminiNative,
}

pub struct ForwardResult {
    pub response: ProxyResponse,
    pub provider: Provider,
    pub claude_api_format: Option<String>,
    /// Wire format selected for this specific Codex Responses request.
    ///
    /// Copilot chooses this per model, so response handlers must consume this
    /// value rather than re-deriving the format from static provider metadata.
    pub codex_upstream_format: Option<CodexUpstreamFormat>,
    /// 实际发往上游的模型名（路由接管/模型映射后的真值）。
    ///
    /// usage 归因不能依赖 ctx.request_model（映射前的客户端别名）：上游响应
    /// 缺失 model 或回显别名时，接管流量会被记成 claude-* 并按其定价计费。
    pub outbound_model: Option<String>,
    /// 活跃连接 RAII guard：随响应一起流转到 response_processor / handle_claude_transform，
    /// 最终被 move 进流式 body future（或非流式响应作用域），覆盖整个响应生命周期。
    pub(crate) connection_guard: Option<ActiveConnectionGuard>,
}

pub struct ForwardError {
    pub error: ProxyError,
    pub provider: Option<Provider>,
    /// 最后一次尝试发往上游的模型名（映射之后）。错误行记这个，不记客户端别名：
    /// 路由下 Desktop 的 claude-haiku-* 实际发的是映射后的模型，记别名会被当成调错了模型。
    pub outbound_model: Option<String>,
}

/// 活跃连接 RAII guard
///
/// 构造时记录请求并把 `ProxyStatus.active_connections` +1；Drop 时优先直接 -1，
/// 锁被占用才调度异步任务，从而支持把 guard move 进流式 body future（stream
/// 自然结束时 guard 与 future 一起 drop）。
///
/// 设计动机：之前在 `forward_with_retry` 出口处同步 -1，但流式响应的 body 实际
/// 在 `create_logged_passthrough_stream` 内还会继续 yield 字节流，导致 UI 的
/// `active_connections` 计数过早归零。RAII guard 让"减量"由 Rust 类型系统驱动，
/// 不需要每条出口路径都手动调用。
pub(crate) struct ActiveConnectionGuard {
    status: Arc<RwLock<ProxyStatus>>,
}

impl ActiveConnectionGuard {
    pub(crate) async fn acquire(status: Arc<RwLock<ProxyStatus>>) -> Self {
        let last_request_at = chrono::Utc::now().to_rfc3339();
        {
            let mut s = status.write().await;
            s.active_connections = s.active_connections.saturating_add(1);
            s.total_requests = s.total_requests.saturating_add(1);
            s.last_request_at = Some(last_request_at);
        }
        Self { status }
    }
}

impl Drop for ActiveConnectionGuard {
    fn drop(&mut self) {
        if let Ok(mut status) = self.status.try_write() {
            status.active_connections = status.active_connections.saturating_sub(1);
            return;
        }
        // Drop 不能 await：把减量操作调度到 tokio runtime
        let status = self.status.clone();
        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            handle.spawn(async move {
                let mut s = status.write().await;
                s.active_connections = s.active_connections.saturating_sub(1);
            });
        }
        // 没有 runtime 时静默丢失计数（仅 UI 展示用，可接受最终一致性）
    }
}

/// The provider and client request one failover attempt sends; the attempt
/// and its rectifier retries differ only in the body.
#[derive(Clone, Copy)]
struct Attempt<'a> {
    app_type: &'a AppType,
    method: &'a http::Method,
    provider: &'a Provider,
    endpoint: &'a str,
    headers: &'a axum::http::HeaderMap,
    extensions: &'a Extensions,
    adapter: &'a dyn ProviderAdapter,
}

pub struct RequestForwarder {
    /// 共享的 ProviderRouter（持有熔断器状态）
    router: Arc<ProviderRouter>,
    status: Arc<RwLock<ProxyStatus>>,
    current_providers: Arc<RwLock<std::collections::HashMap<String, (String, String)>>>,
    gemini_shadow: Arc<GeminiShadowStore>,
    codex_chat_history: Arc<CodexChatHistoryStore>,
    /// 故障转移切换管理器
    failover_manager: Arc<FailoverSwitchManager>,
    /// AppHandle，用于发射事件和更新托盘
    app_handle: Option<tauri::AppHandle>,
    /// 请求开始时的"当前供应商 ID"（用于判断是否需要同步 UI/托盘）
    current_provider_id_at_start: String,
    route_revision: Option<u64>,
    /// 代理会话 ID（用于 Gemini Native shadow replay）
    session_id: String,
    /// Session ID 是否由客户端提供；生成值不能作为上游缓存身份。
    session_client_provided: bool,
    /// 整流器配置
    rectifier_config: RectifierConfig,
    /// 优化器配置
    optimizer_config: OptimizerConfig,
    /// Copilot 优化器配置
    copilot_optimizer_config: CopilotOptimizerConfig,
    /// 非流式请求超时（秒）
    non_streaming_timeout: std::time::Duration,
    /// 流式请求响应头等待超时（秒）
    streaming_first_byte_timeout: std::time::Duration,
    /// 单个客户端请求最多尝试的 provider 数。
    ///
    /// 由 `AppProxyConfig.max_retries` (UI: "请求失败时的重试次数, 0-10") 派生：
    /// `max_attempts = max_retries + 1`，所以 max_retries=0 表示仅尝试一家、
    /// max_retries=3（默认）表示最多 4 家。loop 同时受 providers.len() 自然限制。
    max_attempts: usize,
    /// Stack 模型的请求（`mode::stack`）：挂在结构体上，整流器重试再次调用 `forward()` 时照样
    /// 生效。见 [`Self::routing_state_enabled`]。
    stack_request: bool,
    /// 这个请求走故障转移队列（故障转移开着）。Codex 换家时据此按目标家改模型名，见
    /// [`super::model_mapper::map_codex_failover_model`]。
    failover_chain: bool,
    /// 最近一次 `forward()` 定下的出站模型名，失败时随 [`ForwardError`] 交给日志。
    /// 每次 `forward()` 开头清空，映射失败等没走到出站的尝试留 None（日志回落到请求名）。
    last_outbound_model: std::sync::Mutex<Option<String>>,
    /// 隐私过滤配置。在 [`Self::forward`] 里对定稿的上游请求体执行，每次尝试都会执行。
    privacy_filter: PrivacyFilterConfig,
    #[cfg(test)]
    test_copilot_auth: Option<Arc<RwLock<CopilotAuthManager>>>,
    pub(crate) copilot_auto_sessions: Arc<super::copilot_auto_session::AutoSessionManager>,
}

impl RequestForwarder {
    /// 预防式 media 降级：发送前对 text-only 模型把图片块替换为标记。
    ///
    /// 受 `enabled && request_media_fallback` 管辖；其中"启发式模型名单预测"
    /// 再受 `request_media_heuristic` 单独管辖（显式声明 text-only 始终生效）。
    /// 返回被替换的媒体块数量（0 = 未触发或开关关闭）。
    fn apply_media_prevention(&self, body: &mut Value, provider: &Provider) -> usize {
        if !(self.rectifier_config.enabled && self.rectifier_config.request_media_fallback) {
            return 0;
        }
        let replaced_media = super::media_sanitizer::replace_images_for_text_only_model(
            body,
            provider,
            self.rectifier_config.request_media_heuristic,
        );
        if replaced_media > 0 {
            let model = body.get("model").and_then(Value::as_str).unwrap_or("");
            log::info!(
                "[Media] Replaced {replaced_media} unsupported media block(s) for provider={}, model={}",
                provider.id,
                model
            );
        }
        replaced_media
    }

    /// 反应式 media 重试判定：上游因图片输入报错后，是否应替换图片块并对同一供应商重试一次。
    ///
    /// 受 `enabled && request_media_fallback` 管辖；不涉及 `request_media_heuristic`——
    /// 这里是上游"实测"错误后的纯恢复，不是预测，故启发式开关与它无关。
    /// `provider_body = None` 只检查错误和开关，让调用方按需重建正文。
    fn media_retry_should_trigger(
        &self,
        adapter_name: &str,
        already_retried: bool,
        provider_body: Option<&Value>,
        error: &ProxyError,
    ) -> bool {
        matches!(adapter_name, "Claude" | "Codex")
            && self.rectifier_config.enabled
            && self.rectifier_config.request_media_fallback
            && !already_retried
            && super::media_sanitizer::is_unsupported_image_error(error)
            && provider_body.is_none_or(super::media_sanitizer::contains_image_blocks)
    }

    /// 反应式密文重试判定：原样转发的 Responses 上游拒绝了请求里别家签发的密文时，
    /// 返回要去掉哪些状态，对同一供应商重试一次。
    ///
    /// 转成 Chat / Anthropic 的上游收不到这些密文，不参与。受整流器总开关管辖。
    ///
    /// Claude / Claude Desktop 转 Responses 时，上游的推理条目藏在 thinking 签名里回放
    /// （#9424），请求体是 Anthropic Messages，整流用 [`rectify_claude_responses_replay`]。
    /// 这条路径不看上游格式：只有 Responses 上游会签发推理信封，也只有它会用这些措辞拒绝。
    /// `request = None` 做预判；命中后必须带实际正文再次确认。
    fn opaque_state_retry_rejection(
        &self,
        app_type: &AppType,
        provider: &Provider,
        codex_upstream_format: Option<CodexUpstreamFormat>,
        already_retried: bool,
        request: Option<&Value>,
        error: &ProxyError,
    ) -> Option<OpaqueStateRejection> {
        if already_retried {
            return None;
        }
        if matches!(app_type, AppType::Claude | AppType::ClaudeDesktop) {
            return detect_opaque_state_rejection(error, &self.rectifier_config, request, false);
        }
        if !matches!(app_type, AppType::Codex | AppType::GrokBuild)
            || codex_upstream_format != Some(CodexUpstreamFormat::NativeResponses)
        {
            return None;
        }
        let codex_third_party = matches!(app_type, AppType::Codex)
            && !super::providers::is_codex_official_provider(provider);
        detect_opaque_state_rejection(error, &self.rectifier_config, request, codex_third_party)
    }

    /// 压缩回合被原生 Responses 第三方以 400 拒绝时，去掉 `tool_choice` 的重试请求体。
    fn compaction_tool_choice_retry_body(
        &self,
        app_type: &AppType,
        provider: &Provider,
        codex_upstream_format: Option<CodexUpstreamFormat>,
        request: &Value,
        error: &ProxyError,
    ) -> Option<Value> {
        if !Self::compaction_tool_choice_retry_applicable(
            app_type,
            provider,
            codex_upstream_format,
            error,
        ) {
            return None;
        }
        super::providers::codex_compaction::compaction_retry_without_tool_choice(request)
    }

    fn compaction_tool_choice_retry_applicable(
        app_type: &AppType,
        provider: &Provider,
        codex_upstream_format: Option<CodexUpstreamFormat>,
        error: &ProxyError,
    ) -> bool {
        matches!(app_type, AppType::Codex)
            && codex_upstream_format == Some(CodexUpstreamFormat::NativeResponses)
            && !super::providers::is_codex_official_provider(provider)
            && matches!(error, ProxyError::UpstreamError { status: 400, .. })
    }

    #[allow(clippy::too_many_arguments)]
    pub fn new(
        router: Arc<ProviderRouter>,
        non_streaming_timeout: u64,
        status: Arc<RwLock<ProxyStatus>>,
        current_providers: Arc<RwLock<std::collections::HashMap<String, (String, String)>>>,
        gemini_shadow: Arc<GeminiShadowStore>,
        codex_chat_history: Arc<CodexChatHistoryStore>,
        failover_manager: Arc<FailoverSwitchManager>,
        app_handle: Option<tauri::AppHandle>,
        current_provider_id_at_start: String,
        session_id: String,
        session_client_provided: bool,
        streaming_first_byte_timeout: u64,
        _streaming_idle_timeout: u64,
        rectifier_config: RectifierConfig,
        optimizer_config: OptimizerConfig,
        copilot_optimizer_config: CopilotOptimizerConfig,
        max_retries: u32,
    ) -> Self {
        // max_retries 是「失败后重试次数」语义，attempt 上限 = retries + 1。
        // saturating_add 防止 u32::MAX + 1 溢出。
        let max_attempts = (max_retries as usize).saturating_add(1);
        Self {
            router,
            status,
            current_providers,
            gemini_shadow,
            codex_chat_history,
            failover_manager,
            app_handle,
            current_provider_id_at_start,
            route_revision: None,
            session_id,
            session_client_provided,
            rectifier_config,
            optimizer_config,
            copilot_optimizer_config,
            non_streaming_timeout: std::time::Duration::from_secs(non_streaming_timeout),
            streaming_first_byte_timeout: std::time::Duration::from_secs(
                streaming_first_byte_timeout,
            ),
            max_attempts,
            stack_request: false,
            failover_chain: false,
            last_outbound_model: std::sync::Mutex::new(None),
            privacy_filter: PrivacyFilterConfig::default(),
            #[cfg(test)]
            test_copilot_auth: None,
            copilot_auto_sessions: Arc::new(
                super::copilot_auto_session::AutoSessionManager::default(),
            ),
        }
    }

    pub fn copilot_auto_sessions(
        mut self,
        sessions: Arc<super::copilot_auto_session::AutoSessionManager>,
    ) -> Self {
        self.copilot_auto_sessions = sessions;
        self
    }

    fn copilot_auto_timeout_budget(&self, streaming: bool) -> std::time::Duration {
        let configured = if streaming && !self.streaming_first_byte_timeout.is_zero() {
            self.streaming_first_byte_timeout
        } else {
            self.non_streaming_timeout
        };
        if configured.is_zero() {
            std::time::Duration::from_secs(600)
        } else {
            configured
        }
    }

    /// 设置隐私过滤配置
    pub fn privacy_filter(mut self, config: PrivacyFilterConfig) -> Self {
        self.privacy_filter = config;
        self
    }

    fn prepare_provider_body(&self, body: &mut Value, provider: &Provider) {
        if self.optimizer_config.enabled && is_bedrock_provider(provider) {
            if self.optimizer_config.thinking_optimizer {
                super::thinking_optimizer::optimize(body, &self.optimizer_config);
            }
            if self.optimizer_config.cache_injection {
                super::cache_injector::inject(body, &self.optimizer_config);
            }
        }
    }

    /// 隐私过滤：开关打开时脱敏请求体。[`Self::forward`] 每次尝试都会调用：
    ///
    /// 1. `client`：模型映射之后、主要的协议转换和 Copilot 分类 / 合并之前，请求体还是客户端
    ///    格式，分得清用户文本和工具结果（Copilot 会把用户文本并进 tool_result）。更早的
    ///    Bedrock 预处理、MiMo 历史整理、分类器重试检查只在本地读写，不外发内容。
    /// 2. `copilot`（只有 Copilot 优化器运行时）：孤儿 tool_result 降级成文本、tool_result 合并
    ///    之后，确定性请求 ID 之前，让降级出来的文本也先过滤再参与哈希。
    /// 3. `override`（只有供应商配置了本地 body 覆写时）：合并前过滤覆写的临时副本，见
    ///    [`Self::privacy_filtered_overrides`]。
    /// 4. `upstream`（正文在 client / copilot 过滤后被改写时）：所有变换（格式转换、历史回填、压缩摘要回放、本地 body 覆写）之后、
    ///    日志哈希和序列化之前，兜住代理自己补进请求的内容。转换会把孤儿工具结果降级成用户
    ///    文本，这些内容在这一遍按用户文本过滤（宁可多脱敏）。
    ///
    /// 内容派生的标识（OpenCode 会话指纹、Copilot 确定性请求 ID）仍是对已过滤正文算 SHA-256。
    /// 替换结果与原文相同的命中不改写、不计数。占位符跟随界面语言（没设过语言时按系统区域，
    /// 与托盘一致）。
    fn apply_privacy_filter(&self, app_type: &AppType, body: &mut Value, stage: &str) {
        if !self.privacy_filter.enabled {
            return;
        }
        let language = crate::tray::tray_language();
        let placeholders = super::privacy_filter::Placeholders::for_language(&language);
        let count = super::privacy_filter::redact_request_body(
            body,
            placeholders,
            self.privacy_filter.filter_tool_results,
        );
        if count > 0 {
            log::info!(
                "[{}] Privacy filter redacted {} item(s) in {} body, session: {}",
                app_type.as_str(),
                count,
                stage,
                self.session_id
            );
        }
    }

    /// Copilot 优化的第 2、3 步：清洗孤立 tool_result（降级成文本）、合并 tool_result 与文本，
    /// 然后对结果再过滤一遍隐私，降级出来的文本在参与确定性请求 ID 之前就已经脱敏。
    fn copilot_rewrite_tool_results(&self, app_type: &AppType, body: Value) -> Value {
        let (mut body, mut changed) =
            super::copilot_optimizer::sanitize_orphan_tool_results_with_changes(body);
        if self.copilot_optimizer_config.tool_result_merging {
            let merged = super::copilot_optimizer::merge_tool_results_with_changes(body);
            body = merged.0;
            changed |= merged.1;
        }
        if changed {
            self.apply_privacy_filter(app_type, &mut body, "copilot");
        }
        body
    }

    /// 本地 body 覆写是在客户端那一遍之后才合并进请求体的内容，合并前先过滤一份临时副本。
    /// 持久化的供应商配置不改；只用到 body，headers 不参与合并。
    fn privacy_filtered_overrides(
        &self,
        app_type: &AppType,
        overrides: &LocalProxyRequestOverrides,
    ) -> LocalProxyRequestOverrides {
        let mut body = overrides.body.clone();
        if let Some(body) = body.as_mut() {
            self.apply_privacy_filter(app_type, body, "override");
        }
        LocalProxyRequestOverrides {
            headers: Default::default(),
            body,
        }
    }

    fn set_last_outbound_model(&self, model: Option<String>) {
        if let Ok(mut slot) = self.last_outbound_model.lock() {
            *slot = model;
        }
    }

    fn last_outbound_model(&self) -> Option<String> {
        self.last_outbound_model
            .lock()
            .ok()
            .and_then(|slot| slot.clone())
    }

    /// 标记为 Stack 模型的请求。
    pub fn stack_request(mut self, stack_request: bool) -> Self {
        self.stack_request = stack_request;
        self
    }

    /// 这个请求走故障转移队列（故障转移开着）。
    pub fn failover_chain(mut self, failover_chain: bool) -> Self {
        self.failover_chain = failover_chain;
        self
    }

    pub(crate) fn route_revision(mut self, route_revision: u64) -> Self {
        self.route_revision = Some(route_revision);
        self
    }

    /// 故障转移换家时按目标家改 Codex 模型名，只对对话请求。图片、搜索这些独立接口带的是
    /// 图片 / 搜索模型，不在目标家的文本模型目录里，换成它的文本模型就发错了。
    fn maps_codex_failover_model(&self, app_type: &AppType, endpoint: &str) -> bool {
        self.failover_chain
            && matches!(app_type, AppType::Codex)
            && CodexStandaloneEndpoint::from_effective_endpoint(endpoint).is_none()
    }

    /// 这个请求读写路由状态吗：熔断器（许可、结果、健康度）、「正在使用」、代理统计
    /// （总数、成功率、故障转移次数、最近错误、活跃连接）、故障转移切换。Stack 模型的请求
    /// 和普通路由完全分开，一律不碰；只有用量日志照常按供应商记。以后新增路由状态也先问它。
    fn routing_state_enabled(&self) -> bool {
        !self.stack_request
    }

    /// 请求体里的模型名已经是这家的上游名（Stack 模型的请求）：不按角色映射、不换成行里配置
    /// 的模型。以后新增模型改写也先问它。
    fn keeps_resolved_model(&self) -> bool {
        self.stack_request
    }

    async fn record_success_result(
        &self,
        provider_id: &str,
        app_type: &AppType,
        used_half_open_permit: bool,
    ) {
        // 名额本身由这次尝试的 HalfOpenPermitGuard 归还，这里只记结果，所以传 false。
        if used_half_open_permit {
            if let Err(e) = self
                .router
                .record_result(provider_id, app_type, false, true, None)
                .await
            {
                log::warn!(
                    "[{app_type}] 记录 Provider 成功结果失败: provider_id={provider_id}, error={e}"
                );
            }
            return;
        }

        let router = self.router.clone();
        let provider_id = provider_id.to_string();
        let app_type = app_type.clone();
        tokio::spawn(async move {
            if let Err(e) = router
                .record_result(&provider_id, &app_type, false, true, None)
                .await
            {
                log::warn!(
                    "[{app_type}] 异步记录 Provider 成功结果失败: provider_id={provider_id}, error={e}"
                );
            }
        });
    }

    /// 整流（thinking signature 或 budget）重试失败后的统一收尾。
    ///
    /// `None` 表示已记录熔断器、累积 `last_error`/`last_provider`，
    /// 调用方应 `continue` 让下一家 provider 继续故障转移；
    /// `Some(ForwardError)` 表示是客户端错误，没有 provider 能修复，
    /// 调用方应直接 `return` 把错误返回给客户端。
    async fn handle_rectifier_retry_failure(
        &self,
        retry_err: ProxyError,
        provider: &Provider,
        app_type: &AppType,
        rectifier_label: &str,
        last_error: &mut Option<ProxyError>,
        last_provider: &mut Option<Provider>,
    ) -> Option<ForwardError> {
        // Provider 错误：本家上游/网络确实出问题，下一家 provider 可能可用 → 继续故障转移。
        // 客户端错误：整流后请求仍违法，下一家也修不好 → 直接返回。
        let is_provider_error = match &retry_err {
            ProxyError::Timeout(_) | ProxyError::ForwardFailed(_) => true,
            ProxyError::UpstreamError { status, .. } => *status >= 500,
            _ => false,
        };

        if is_provider_error {
            self.record_provider_failure(
                provider,
                app_type,
                &retry_err,
                format!(
                    "Provider {} {rectifier_label}重试失败: {}",
                    provider.name, retry_err
                ),
            )
            .await;
            *last_error = Some(retry_err);
            *last_provider = Some(provider.clone());
            return None;
        }

        Some(self.finish_neutral_failure(retry_err, provider).await)
    }

    // 一次尝试和一个客户端请求的收尾记账（熔断器、「正在使用」、代理统计、故障转移切换）
    // 都经下面这几个方法，不在重试循环里直接写。

    /// 开始尝试一家：界面上显示正在尝试哪家。
    async fn note_attempt(&self, provider: &Provider) {
        if !self.routing_state_enabled() {
            return;
        }
        let mut status = self.status.write().await;
        status.current_provider = Some(provider.name.clone());
        status.current_provider_id = Some(provider.id.clone());
    }

    /// 请求成功：记熔断器成功，更新「正在使用」和成功统计。实际用的不是请求开始时那家，
    /// 就计一次故障转移，并异步把当前供应商切过去（同步 UI/托盘）。
    async fn finish_success(
        &self,
        provider: &Provider,
        app_type: &AppType,
        used_half_open_permit: bool,
        (response, claude_api_format, outbound_model): (
            ProxyResponse,
            Option<String>,
            Option<String>,
        ),
        codex_upstream_format: Option<CodexUpstreamFormat>,
    ) -> ForwardResult {
        let result = ForwardResult {
            response,
            provider: provider.clone(),
            claude_api_format,
            codex_upstream_format,
            outbound_model,
            connection_guard: None,
        };
        if !self.routing_state_enabled() {
            return result;
        }

        // 普通闭合熔断状态异步记录，避免阻塞流式首包返回；
        // HalfOpen 探测仍同步等待，保证熔断状态在归还名额前就转回 Closed。
        self.record_success_result(&provider.id, app_type, used_half_open_permit)
            .await;

        {
            let mut current_providers = self.current_providers.write().await;
            if self
                .route_revision
                .is_none_or(|revision| revision == self.router.route_revision(app_type))
            {
                current_providers.insert(
                    app_type.to_string(),
                    (provider.id.clone(), provider.name.clone()),
                );
            }
        }

        {
            let mut status = self.status.write().await;
            status.success_requests += 1;
            status.last_error = None;
            if self.current_provider_id_at_start.as_str() != provider.id.as_str() {
                status.failover_count += 1;

                if let Some(revision) = self.route_revision.filter(|_| self.failover_chain) {
                    let fm = self.failover_manager.clone();
                    let ah = self.app_handle.clone();
                    let pid = provider.id.clone();
                    let pname = provider.name.clone();
                    let at = app_type.to_string();
                    tokio::spawn(async move {
                        let _ = fm
                            .try_switch(ah.as_ref(), &at, &pid, &pname, revision)
                            .await;
                    });
                }
            }
            refresh_success_rate(&mut status);
        }

        result
    }

    /// 这家本身出了问题（下一家可能可用）：记熔断器失败，更新最近错误。调用方接着试下一家。
    async fn record_provider_failure(
        &self,
        provider: &Provider,
        app_type: &AppType,
        error: &ProxyError,
        last_error: String,
    ) {
        if !self.routing_state_enabled() {
            return;
        }
        let _ = self
            .router
            .record_result(
                &provider.id,
                app_type,
                false,
                false,
                Some(error.to_string()),
            )
            .await;
        self.status.write().await.last_error = Some(last_error);
    }

    /// 不计入熔断的失败（客户端错误、整流后仍被拒）：不记熔断器，这个请求记为失败。
    /// 占用的 HalfOpen 名额随这次尝试的 guard 归还。
    async fn finish_neutral_failure(&self, error: ProxyError, provider: &Provider) -> ForwardError {
        if self.routing_state_enabled() {
            self.record_failed_request(error.to_string()).await;
        }
        ForwardError {
            error,
            provider: Some(provider.clone()),
            outbound_model: self.last_outbound_model(),
        }
    }

    /// 这个客户端请求最终失败：失败数加一，记下错误，重算成功率。
    async fn record_failed_request(&self, last_error: String) {
        if !self.routing_state_enabled() {
            return;
        }
        let mut status = self.status.write().await;
        status.failed_requests += 1;
        status.last_error = Some(last_error);
        refresh_success_rate(&mut status);
    }

    /// 转发请求（带故障转移）
    ///
    /// 这是 thin wrapper：在客户端请求维度记一次 `total_requests` / 调整
    /// `active_connections` / 刷新 `last_request_at`，无论 inner 走哪条出口路径，
    /// 出口处都会把 `active_connections` 回收。Per-attempt 维度（成功/失败/熔断
    /// 等）仍由 inner 内自行更新 `success_requests` / `failed_requests`。
    #[allow(clippy::too_many_arguments)]
    pub async fn forward_with_retry(
        &self,
        app_type: &AppType,
        method: http::Method,
        endpoint: &str,
        body: ForwardBody,
        headers: axum::http::HeaderMap,
        extensions: Extensions,
        providers: &[Provider],
    ) -> Result<ForwardResult, ForwardError> {
        if !self.routing_state_enabled() {
            return self
                .forward_with_retry_inner(
                    app_type, method, endpoint, body, headers, extensions, providers,
                )
                .await;
        }
        let guard = ActiveConnectionGuard::acquire(self.status.clone()).await;
        let result = self
            .forward_with_retry_inner(
                app_type, method, endpoint, body, headers, extensions, providers,
            )
            .await;
        // 把 guard 注入到 Ok 结果，让它随响应一起流转到 response_processor，
        // 在流式 body 的 future 内才真正 drop。
        // Err 路径：guard 在函数 scope 内随返回值落地时自动 drop。
        result.map(|mut fr| {
            fr.connection_guard = Some(guard);
            fr
        })
    }

    /// 实际转发逻辑（不包含客户端维度的入口/出口计数）
    ///
    /// # Arguments
    /// * `app_type` - 应用类型
    /// * `method` - 客户端请求的 HTTP 方法（透传给上游，支持 GET/POST 等）
    /// * `endpoint` - API 端点
    /// * `body` - 请求体
    /// * `headers` - 请求头
    /// * `providers` - 已选择的 Provider 列表（由 RequestContext 提供，避免重复调用 select_providers）
    #[allow(clippy::too_many_arguments)]
    async fn forward_with_retry_inner(
        &self,
        app_type: &AppType,
        method: http::Method,
        endpoint: &str,
        mut body: ForwardBody,
        headers: axum::http::HeaderMap,
        extensions: Extensions,
        providers: &[Provider],
    ) -> Result<ForwardResult, ForwardError> {
        if matches!(app_type, AppType::Claude | AppType::ClaudeDesktop)
            && super::classifier_guard::classifier_retry_loop(body.initial())
        {
            let error = ProxyError::InvalidRequest(
                super::classifier_guard::CLASSIFIER_LOOP_MESSAGE.to_string(),
            );
            self.record_failed_request(error.to_string()).await;
            return Err(ForwardError {
                error,
                provider: providers.first().cloned(),
                outbound_model: None,
            });
        }
        // 获取适配器
        let adapter = get_adapter(app_type).ok_or_else(|| ForwardError {
            error: ProxyError::ConfigError(format!(
                "{} does not support proxy routing",
                app_type.as_str()
            )),
            provider: None,
            outbound_model: None,
        })?;
        let app_type_str = app_type.as_str();

        if providers.is_empty() {
            return Err(ForwardError {
                error: ProxyError::NoAvailableProvider,
                provider: None,
                outbound_model: None,
            });
        }

        let mut last_error = None;
        let mut last_provider = None;
        let mut attempted_providers = 0usize;

        // 单 Provider 场景下跳过熔断器检查（故障转移关闭时）；Stack 模型的请求不碰熔断器。
        let bypass_circuit_breaker = providers.len() == 1 || !self.routing_state_enabled();

        // 依次尝试每个供应商
        for provider in providers.iter() {
            // 整流器重试标记：每个 provider 独立持有，避免标记跨 provider 短路故障转移
            // —— 首家 provider 整流后被 5xx/timeout 击落时，下家仍能用整流后的请求体走整流流程
            let mut rectifier_retried = false;
            let mut budget_rectifier_retried = false;
            let mut media_rectifier_retried = false;
            let mut opaque_rectifier_retried = false;

            // 上限检查：尊重用户在 AppProxyConfig.max_retries 上配置的「重试次数」。
            // 放在熔断器 allow 检查之前，避免在已经超限时还占用 HalfOpen 探测名额。
            if attempted_providers >= self.max_attempts {
                log::warn!(
                    "[{app_type_str}] 已达最大尝试次数上限 ({}/{}), 停止故障转移",
                    attempted_providers,
                    self.max_attempts
                );
                break;
            }

            // 发起请求前先获取熔断器放行许可（HalfOpen 会占用探测名额）
            // 单 Provider 场景下跳过此检查，避免熔断器阻塞所有请求
            // 占用了 HalfOpen 名额时，`_half_open_permit` 一直持有到这次尝试结束（continue /
            // return，或客户端断开把整个 future 丢掉），drop 时归还名额。
            let (allowed, used_half_open_permit, _half_open_permit) = if bypass_circuit_breaker {
                (true, false, None)
            } else {
                let permit = self
                    .router
                    .allow_provider_request(&provider.id, app_type)
                    .await;
                (permit.allowed, permit.used_half_open_permit, Some(permit))
            };

            if !allowed {
                // 熔断器没放行（Open 未到恢复时间，或 HalfOpen 的探测名额被占用）：
                // 这家没有发出请求，留一行日志，和「试了但失败」区分开。
                log::info!(
                    "[{app_type_str}] [{}] Provider {} ({}) 熔断器未放行，跳过",
                    log_fwd::CIRCUIT_SKIPPED,
                    provider.name,
                    provider.id
                );
                continue;
            }

            let mut provider_body = body.next().map_err(|error| ForwardError {
                error,
                provider: Some(provider.clone()),
                outbound_model: None,
            })?;
            self.prepare_provider_body(&mut provider_body, provider);

            attempted_providers += 1;

            // 更新状态中的当前 Provider 信息（per-attempt 维度的标识）
            //
            // total_requests / last_request_at / active_connections 已由
            // forward_with_retry wrapper 在客户端请求维度统一处理，这里只刷
            // 新「正在尝试哪个 provider」的展示字段。
            self.note_attempt(provider).await;
            let attempt = Attempt {
                app_type,
                method: &method,
                provider,
                endpoint,
                headers: &headers,
                extensions: &extensions,
                adapter: adapter.as_ref(),
            };

            // 转发请求（每个 Provider 只尝试一次，重试由客户端控制）
            let mut attempted_codex_upstream_format = None;
            match self
                .forward(
                    &attempt,
                    provider_body,
                    Some(&body),
                    &mut attempted_codex_upstream_format,
                )
                .await
            {
                Ok(forwarded) => {
                    return Ok(self
                        .finish_success(
                            provider,
                            app_type,
                            used_half_open_permit,
                            forwarded,
                            attempted_codex_upstream_format,
                        )
                        .await);
                }
                Err(mut e) => {
                    // Reconstruct at most once, and only after an error-only rectifier
                    // check matches. Ordinary failures replay on the next provider only.
                    let mut provider_body = RetryBody::new(self, &body, provider);
                    let replay_error = |error| ForwardError {
                        error,
                        provider: Some(provider.clone()),
                        outbound_model: None,
                    };

                    // 检测是否需要触发整流器（上游为 Anthropic Messages 的供应商）
                    let provider_type =
                        matches!(app_type, AppType::Claude | AppType::ClaudeDesktop)
                            .then(|| ClaudeAdapter::new().provider_type(provider));
                    let is_anthropic_provider = uses_anthropic_rectifiers(provider_type);
                    // OpenRouter 的 /v1/messages 同样是 Anthropic Messages 透传：
                    // budget/disabled 整流（关键词匹配 + 可整流才重试）一并放行，
                    // 签名整流仍只走 uses_anthropic_rectifiers 的原门控。
                    let thinking_rectifier_provider = thinking_rectifiers_allowed(provider_type);
                    let mut signature_rectifier_non_retryable_client_error = false;

                    if self.media_retry_should_trigger(
                        adapter.name(),
                        media_rectifier_retried,
                        None,
                        &e,
                    ) && super::media_sanitizer::contains_image_blocks(
                        provider_body.get().map_err(replay_error)?,
                    ) {
                        let mut media_body = provider_body.get().map_err(replay_error)?.clone();
                        let replaced_images =
                            super::media_sanitizer::replace_image_blocks_with_marker(
                                &mut media_body,
                            );

                        if replaced_images > 0 {
                            let _ = std::mem::replace(&mut media_rectifier_retried, true);
                            let model = media_body
                                .get("model")
                                .and_then(Value::as_str)
                                .unwrap_or("");
                            log::info!(
                                "[{app_type_str}] [Media] Upstream rejected image input; retrying provider={} model={} with {replaced_images} image block(s) replaced by {}",
                                provider.id,
                                model,
                                super::media_sanitizer::UNSUPPORTED_IMAGE_MARKER
                            );

                            let mut media_retry_codex_upstream_format = None;
                            match self
                                .forward(
                                    &attempt,
                                    media_body,
                                    None,
                                    &mut media_retry_codex_upstream_format,
                                )
                                .await
                            {
                                Ok(forwarded) => {
                                    log::info!(
                                        "[{app_type_str}] [Media] Unsupported-image retry succeeded"
                                    );
                                    return Ok(self
                                        .finish_success(
                                            provider,
                                            app_type,
                                            used_half_open_permit,
                                            forwarded,
                                            media_retry_codex_upstream_format,
                                        )
                                        .await);
                                }
                                Err(retry_err) => {
                                    log::warn!(
                                        "[{app_type_str}] [Media] Unsupported-image retry still failed: {retry_err}"
                                    );
                                    if let Some(err) = self
                                        .handle_rectifier_retry_failure(
                                            retry_err,
                                            provider,
                                            app_type,
                                            "media 降级",
                                            &mut last_error,
                                            &mut last_provider,
                                        )
                                        .await
                                    {
                                        return Err(err);
                                    }
                                    continue;
                                }
                            }
                        }
                    }

                    // 压缩回合被原生 Responses 第三方拒绝：有的上游不收 `tool_choice: "none"`
                    // （见 `compaction_retry_without_tool_choice`），去掉它对同一家重试一次。
                    let compaction_body = if Self::compaction_tool_choice_retry_applicable(
                        app_type,
                        provider,
                        attempted_codex_upstream_format,
                        &e,
                    ) {
                        self.compaction_tool_choice_retry_body(
                            app_type,
                            provider,
                            attempted_codex_upstream_format,
                            provider_body.get().map_err(replay_error)?,
                            &e,
                        )
                    } else {
                        None
                    };
                    if let Some(retry_body) = compaction_body {
                        log::info!(
                            "[{app_type_str}] [RECT-030] provider={} 拒绝了压缩请求，去掉 tool_choice 后重试一次",
                            provider.id
                        );
                        let mut retry_codex_upstream_format = None;
                        match self
                            .forward(&attempt, retry_body, None, &mut retry_codex_upstream_format)
                            .await
                        {
                            Ok(forwarded) => {
                                log::info!("[{app_type_str}] [RECT-031] 压缩重试成功");
                                return Ok(self
                                    .finish_success(
                                        provider,
                                        app_type,
                                        used_half_open_permit,
                                        forwarded,
                                        retry_codex_upstream_format,
                                    )
                                    .await);
                            }
                            // 重试仍失败：按这次的错误走常规分类。
                            Err(retry_err) => {
                                log::warn!(
                                    "[{app_type_str}] [RECT-032] 压缩重试仍失败: {retry_err}"
                                );
                                e = retry_err;
                            }
                        }
                    }

                    let opaque_rejection = if self
                        .opaque_state_retry_rejection(
                            app_type,
                            provider,
                            attempted_codex_upstream_format,
                            opaque_rectifier_retried,
                            None,
                            &e,
                        )
                        .is_some()
                    {
                        self.opaque_state_retry_rejection(
                            app_type,
                            provider,
                            attempted_codex_upstream_format,
                            opaque_rectifier_retried,
                            Some(provider_body.get().map_err(replay_error)?),
                            &e,
                        )
                    } else {
                        None
                    };
                    if let Some(rejection) = opaque_rejection {
                        // 这一轮是派给子 agent 的加密任务：整流不动它（见
                        // `opaque_state_rectifier`），去掉别家的状态后仍被拒，就是任务本身解不开。
                        let agent_task = carries_encrypted_agent_task(
                            provider_body.get().map_err(replay_error)?,
                        );
                        let mut opaque_body = provider_body.get().map_err(replay_error)?.clone();
                        let rectified =
                            if matches!(app_type, AppType::Claude | AppType::ClaudeDesktop) {
                                rectify_claude_responses_replay(&mut opaque_body, rejection)
                            } else {
                                rectify_opaque_state(&mut opaque_body, rejection)
                            };
                        if !rectified.applied && agent_task {
                            log::warn!(
                                "[{app_type_str}] [RECT-023] provider={} 解不开子 agent 任务的密文（主、子 agent 不在同一家），不重试",
                                provider.id
                            );
                            return Err(self
                                .finish_neutral_failure(unreadable_agent_task_error(), provider)
                                .await);
                        }
                        if rectified.applied {
                            let _ = std::mem::replace(&mut opaque_rectifier_retried, true);
                            log::info!(
                                "[{app_type_str}] [RECT-020] 上游拒绝了请求里别家签发的状态，去掉 {} 个推理条目、{} 个加密片段、{} 个别家 id，换掉 {} 个压缩条目后对 provider={} 重试一次",
                                rectified.removed_reasoning_items,
                                rectified.replaced_encrypted_parts,
                                rectified.removed_foreign_ids,
                                rectified.replaced_compaction_items,
                                provider.id
                            );

                            let mut opaque_retry_codex_upstream_format = None;
                            match self
                                .forward(
                                    &attempt,
                                    // Retain this rare retry body for rejection classification.
                                    opaque_body.clone(),
                                    None,
                                    &mut opaque_retry_codex_upstream_format,
                                )
                                .await
                            {
                                Ok(forwarded) => {
                                    log::info!("[{app_type_str}] [RECT-021] 密文整流重试成功");
                                    return Ok(self
                                        .finish_success(
                                            provider,
                                            app_type,
                                            used_half_open_permit,
                                            forwarded,
                                            opaque_retry_codex_upstream_format,
                                        )
                                        .await);
                                }
                                // 重试仍失败：按这次的错误走常规分类，和没整流过一样
                                // 决定是否计入熔断、是否换下一家。
                                Err(retry_err) => {
                                    log::warn!(
                                        "[{app_type_str}] [RECT-022] 密文整流重试仍失败: {retry_err}"
                                    );
                                    if agent_task
                                        && self
                                            .opaque_state_retry_rejection(
                                                app_type,
                                                provider,
                                                opaque_retry_codex_upstream_format,
                                                false,
                                                Some(&opaque_body),
                                                &retry_err,
                                            )
                                            .is_some()
                                    {
                                        log::warn!(
                                            "[{app_type_str}] [RECT-023] provider={} 解不开子 agent 任务的密文（主、子 agent 不在同一家），不再重试",
                                            provider.id
                                        );
                                        return Err(self
                                            .finish_neutral_failure(
                                                unreadable_agent_task_error(),
                                                provider,
                                            )
                                            .await);
                                    }
                                    e = retry_err;
                                }
                            }
                        }
                    }

                    // 密文整流已经去掉推理块重试过一次：签名整流的「invalid request」兜底
                    // 拿的还是没整流的请求体，再命中就会发第三次（#9424），这里不再叠加。
                    if is_anthropic_provider && !opaque_rectifier_retried {
                        let error_message = extract_error_message(&e);
                        if should_rectify_thinking_signature(
                            error_message.as_deref(),
                            &self.rectifier_config,
                        ) {
                            // 已经重试过：直接返回错误（不可重试客户端错误）
                            if rectifier_retried {
                                log::warn!("[{app_type_str}] [RECT-005] 整流器已触发过，不再重试");
                                // 不记录熔断器，这是客户端兼容性问题
                                return Err(self.finish_neutral_failure(e, provider).await);
                            }

                            // 首次触发：整流请求体
                            let rectified = rectify_anthropic_request(
                                provider_body.get().map_err(replay_error)?,
                            );

                            // 整流未生效：继续尝试 budget 整流路径，避免误判后短路
                            if !rectified.applied {
                                log::warn!(
                                    "[{app_type_str}] [RECT-006] thinking 签名整流器触发但无可整流内容，继续检查 budget；若 budget 也未命中则按客户端错误返回"
                                );
                                signature_rectifier_non_retryable_client_error = true;
                            } else {
                                log::info!(
                                    "[{}] [RECT-001] thinking 签名整流器触发, 移除 {} thinking blocks, {} redacted_thinking blocks, {} signature fields",
                                    app_type_str,
                                    rectified.removed_thinking_blocks,
                                    rectified.removed_redacted_thinking_blocks,
                                    rectified.removed_signature_fields
                                );

                                // 标记已重试（当前逻辑下重试后必定 return，保留标记以备将来扩展）
                                let _ = std::mem::replace(&mut rectifier_retried, true);

                                // 使用同一供应商重试（不计入熔断器）
                                let mut signature_retry_codex_upstream_format = None;
                                match self
                                    .forward(
                                        &attempt,
                                        std::mem::take(provider_body.get().map_err(replay_error)?),
                                        None,
                                        &mut signature_retry_codex_upstream_format,
                                    )
                                    .await
                                {
                                    Ok(forwarded) => {
                                        log::info!("[{app_type_str}] [RECT-002] 整流重试成功");
                                        return Ok(self
                                            .finish_success(
                                                provider,
                                                app_type,
                                                used_half_open_permit,
                                                forwarded,
                                                signature_retry_codex_upstream_format,
                                            )
                                            .await);
                                    }
                                    Err(retry_err) => {
                                        log::warn!(
                                            "[{app_type_str}] [RECT-003] 整流重试仍失败: {retry_err}"
                                        );
                                        if let Some(err) = self
                                            .handle_rectifier_retry_failure(
                                                retry_err,
                                                provider,
                                                app_type,
                                                "整流",
                                                &mut last_error,
                                                &mut last_provider,
                                            )
                                            .await
                                        {
                                            return Err(err);
                                        }
                                        continue;
                                    }
                                }
                            }
                        }
                    }

                    // 检测是否需要触发 budget 整流器（上游为 Anthropic Messages 的供应商，
                    // 以及透传该协议的 OpenRouter）；
                    // 上游拒绝关思考（#8887、#9671）也走这条重试路径
                    if thinking_rectifier_provider {
                        let error_message = extract_error_message(&e);
                        let budget_hit = should_rectify_thinking_budget(
                            error_message.as_deref(),
                            &self.rectifier_config,
                        );
                        let disabled_hit = !budget_hit
                            && should_rectify_thinking_disabled(
                                error_message.as_deref(),
                                &self.rectifier_config,
                            );
                        if budget_hit || disabled_hit {
                            // 已经重试过：直接返回错误（不可重试客户端错误）
                            if budget_rectifier_retried {
                                log::warn!(
                                    "[{app_type_str}] [RECT-013] budget 整流器已触发过，不再重试"
                                );
                                return Err(self.finish_neutral_failure(e, provider).await);
                            }

                            let budget_rectified = if budget_hit {
                                rectify_thinking_budget(provider_body.get().map_err(replay_error)?)
                            } else {
                                rectify_thinking_disabled(
                                    provider_body.get().map_err(replay_error)?,
                                )
                            };
                            if !budget_rectified.applied {
                                log::warn!(
                                    "[{app_type_str}] [RECT-014] budget 整流器触发但无可整流内容，不做无意义重试"
                                );
                                return Err(self.finish_neutral_failure(e, provider).await);
                            }

                            log::info!(
                                "[{}] [RECT-010] thinking {} 整流器触发, before={:?}, after={:?}",
                                app_type_str,
                                if budget_hit { "budget" } else { "disabled" },
                                budget_rectified.before,
                                budget_rectified.after
                            );

                            let _ = std::mem::replace(&mut budget_rectifier_retried, true);

                            // 使用同一供应商重试（不计入熔断器）
                            let mut budget_retry_codex_upstream_format = None;
                            match self
                                .forward(
                                    &attempt,
                                    std::mem::take(provider_body.get().map_err(replay_error)?),
                                    None,
                                    &mut budget_retry_codex_upstream_format,
                                )
                                .await
                            {
                                Ok(forwarded) => {
                                    log::info!("[{app_type_str}] [RECT-011] budget 整流重试成功");
                                    return Ok(self
                                        .finish_success(
                                            provider,
                                            app_type,
                                            used_half_open_permit,
                                            forwarded,
                                            budget_retry_codex_upstream_format,
                                        )
                                        .await);
                                }
                                Err(retry_err) => {
                                    log::warn!(
                                        "[{app_type_str}] [RECT-012] budget 整流重试仍失败: {retry_err}"
                                    );
                                    if let Some(err) = self
                                        .handle_rectifier_retry_failure(
                                            retry_err,
                                            provider,
                                            app_type,
                                            "budget 整流",
                                            &mut last_error,
                                            &mut last_provider,
                                        )
                                        .await
                                    {
                                        return Err(err);
                                    }
                                    continue;
                                }
                            }
                        }
                    }

                    if signature_rectifier_non_retryable_client_error {
                        return Err(self.finish_neutral_failure(e, provider).await);
                    }

                    // 先分类错误，决定是否计入 provider 健康度
                    // —— NonRetryable 是客户端层错误，无论换哪家 provider 都会被拒绝，
                    //    不应污染熔断器和数据库健康度（与 finish_neutral_failure 同语义）。
                    let category = self.categorize_proxy_error(&e, provider);

                    match category {
                        ErrorCategory::Retryable => {
                            // 可重试：真正的 provider 故障 → 记录失败并更新熔断器/DB 健康度
                            self.record_provider_failure(
                                provider,
                                app_type,
                                &e,
                                format!("Provider {} 失败: {}", provider.name, e),
                            )
                            .await;

                            let (log_code, log_message) = build_retryable_failure_log(
                                &provider.name,
                                attempted_providers,
                                providers.len(),
                                &e,
                            );
                            log::warn!("[{app_type_str}] [{log_code}] {log_message}");

                            last_error = Some(e);
                            last_provider = Some(provider.clone());
                            // 继续尝试下一个供应商
                            continue;
                        }
                        ErrorCategory::NonRetryable => {
                            // 不可重试：客户端层错误 → 不污染健康度，仅释放 HalfOpen permit
                            return Err(self.finish_neutral_failure(e, provider).await);
                        }
                    }
                }
            }
        }

        if attempted_providers == 0 {
            // providers 列表非空，但全部被熔断器拒绝（典型：HalfOpen 探测名额被占用）
            self.record_failed_request("所有供应商暂时不可用（熔断器限制）".to_string())
                .await;
            return Err(ForwardError {
                error: ProxyError::NoAvailableProvider,
                provider: None,
                outbound_model: None,
            });
        }

        // 所有供应商都失败了
        self.record_failed_request("所有供应商都失败".to_string())
            .await;

        if let Some((log_code, log_message)) =
            build_terminal_failure_log(attempted_providers, providers.len(), last_error.as_ref())
        {
            log::warn!("[{app_type_str}] [{log_code}] {log_message}");
        }

        Err(ForwardError {
            error: last_error.unwrap_or(ProxyError::MaxRetriesExceeded),
            provider: last_provider,
            outbound_model: self.last_outbound_model(),
        })
    }

    /// 转发单个请求（使用适配器）
    ///
    /// 成功时返回 `(response, claude_api_format, outbound_model)`，其中
    /// `outbound_model` 是最终发往上游的模型名（所有映射/改写之后）。
    /// `codex_upstream_format_out` 记下这次实际选中的 Codex 上游格式：成功时交给
    /// `finish_success`，失败时给整流判断用（Copilot 按模型逐次选协议，不能从静态配置推）。
    async fn forward(
        &self,
        attempt: &Attempt<'_>,
        body: Value,
        original_body: Option<&ForwardBody>,
        codex_upstream_format_out: &mut Option<CodexUpstreamFormat>,
    ) -> Result<(ProxyResponse, Option<String>, Option<String>), ProxyError> {
        let started = tokio::time::Instant::now();
        // A rectified body cannot be recovered from the original wire bytes.
        // Keep it only on Copilot paths, which can retry after a 401.
        let rectified_replay = (original_body.is_none()
            && attempt
                .adapter
                .extract_base_url(attempt.provider)
                .is_ok_and(|url| {
                    is_managed_copilot_request(attempt.app_type, attempt.provider, &url)
                }))
        .then(|| body.clone());
        let mut retry_auto = false;
        let result = self
            .forward_once(
                attempt,
                body,
                codex_upstream_format_out,
                started,
                &mut retry_auto,
            )
            .await;
        if retry_auto {
            let body = if let Some(original) = original_body {
                let mut replay = original.replay()?;
                self.prepare_provider_body(&mut replay, attempt.provider);
                replay
            } else {
                rectified_replay.ok_or_else(|| {
                    ProxyError::Internal("Missing rectified Copilot retry body".into())
                })?
            };
            log::info!("[Copilot/Auto] Upstream returned 401, retrying with a fresh route");
            self.forward_once(
                attempt,
                body,
                codex_upstream_format_out,
                started,
                &mut false,
            )
            .await
        } else {
            result
        }
    }

    async fn forward_once(
        &self,
        attempt: &Attempt<'_>,
        body: Value,
        codex_upstream_format_out: &mut Option<CodexUpstreamFormat>,
        attempt_started: tokio::time::Instant,
        retry_auto: &mut bool,
    ) -> Result<(ProxyResponse, Option<String>, Option<String>), ProxyError> {
        let plan = self
            .prepare_forward_once(
                attempt,
                body,
                codex_upstream_format_out,
                attempt_started,
                retry_auto,
            )
            .await?;
        let request = self.finalize_forward_request(plan).await?;
        self.execute_forward_request(request, retry_auto).await
    }

    fn categorize_proxy_error(&self, error: &ProxyError, provider: &Provider) -> ErrorCategory {
        // Authentication belongs to the Codex client for an official route.
        // Every retry would reuse the selected account's inbound Authorization
        // header against another card, so no official-route error may fail over.
        if super::providers::is_codex_official_provider(provider) {
            return ErrorCategory::NonRetryable;
        }

        // xAI OAuth mirrors the same rule for token acquisition: a local
        // AuthError means the managed account needs re-login. Failing over
        // would silently move the conversation off the selected Grok account
        // and poison the provider's health state for an account-level issue.
        if provider.is_xai_oauth() && matches!(error, ProxyError::AuthError(_)) {
            return ErrorCategory::NonRetryable;
        }

        match error {
            // 网络和上游错误：都应该尝试下一个供应商
            ProxyError::Timeout(_) => ErrorCategory::Retryable,
            ProxyError::ForwardFailed(_) => ErrorCategory::Retryable,
            // 上游 HTTP 错误：按状态码分桶。
            //
            // 客户端请求自身有问题的状态码无论换哪个 provider 都会被拒绝，
            // 继续轮询只会放大错误率、污染熔断器健康度、浪费配额：
            //   400 Bad Request / 422 Unprocessable Entity   ← 请求体格式或语义错误
            //   405 Method Not Allowed / 406 Not Acceptable  ← 方法或 Accept 错误
            //   413 Payload Too Large / 414 URI Too Long     ← 客户端构造超限
            //   415 Unsupported Media Type                    ← Content-Type 错误
            //   501 Not Implemented                           ← 上游协议确实不支持
            //
            // 其他 4xx（401/403/404/408/409/429/451 等）和全部 5xx 都保留
            // Retryable —— 换一家 provider 可能持有不同的 key、配额、地域或模型映射。
            ProxyError::UpstreamError { status, .. } => match *status {
                400 | 405 | 406 | 413 | 414 | 415 | 422 | 501 => ErrorCategory::NonRetryable,
                _ => ErrorCategory::Retryable,
            },
            // Provider 级配置/转换问题：换一个 Provider 可能就能成功
            ProxyError::ConfigError(_) => ErrorCategory::Retryable,
            ProxyError::TransformError(_) => ErrorCategory::Retryable,
            ProxyError::AuthError(_) => ErrorCategory::Retryable,
            // 无可用供应商：所有供应商都试过了，无法重试
            ProxyError::NoAvailableProvider => ErrorCategory::NonRetryable,
            // 其他错误（数据库/内部错误等）：不是换供应商能解决的问题
            _ => ErrorCategory::NonRetryable,
        }
    }
}

/// 选了上游流式模式的对话请求实际发出的协议，决定成功响应怎么还原。
fn stream_mode_wire(
    app_type: &AppType,
    resolved_claude_api_format: Option<&str>,
    codex_upstream_format: Option<CodexUpstreamFormat>,
    effective_endpoint: &str,
) -> Option<UpstreamWire> {
    if let Some(api_format) = resolved_claude_api_format {
        return UpstreamWire::from_claude_api_format(api_format);
    }
    if let Some(format) = codex_upstream_format {
        return Some(match format {
            CodexUpstreamFormat::NativeResponses => UpstreamWire::OpenAiResponses,
            CodexUpstreamFormat::ChatCompletions => UpstreamWire::OpenAiChat,
            CodexUpstreamFormat::Anthropic => UpstreamWire::AnthropicMessages,
            CodexUpstreamFormat::GeminiNative => UpstreamWire::GeminiNative,
        });
    }
    match app_type {
        AppType::Gemini => Some(UpstreamWire::GeminiNative),
        AppType::Codex | AppType::GrokBuild
            if split_endpoint_and_query(effective_endpoint)
                .0
                .ends_with("/chat/completions") =>
        {
            Some(UpstreamWire::OpenAiChat)
        }
        _ => None,
    }
}

/// 检测 Provider 是否为 Bedrock（通过 CLAUDE_CODE_USE_BEDROCK 环境变量判断）
fn is_bedrock_provider(provider: &Provider) -> bool {
    provider
        .settings_config
        .get("env")
        .and_then(|e| e.get("CLAUDE_CODE_USE_BEDROCK"))
        .and_then(|v| v.as_str())
        .map(|v| v == "1")
        .unwrap_or(false)
}

fn refresh_success_rate(status: &mut ProxyStatus) {
    if status.total_requests > 0 {
        status.success_rate =
            (status.success_requests as f32 / status.total_requests as f32) * 100.0;
    }
}

/// Providers whose errors can come from an Anthropic Messages endpoint and therefore
/// need the thinking signature / budget rectifiers. GitHub Copilot passes Anthropic
/// models through to its native `/v1/messages`, where history replayed from another
/// provider or from the Responses bridge fails signature validation; errors from its
/// Chat / Responses bridges never match the rectifier keywords.
fn uses_anthropic_rectifiers(provider_type: Option<ProviderType>) -> bool {
    matches!(
        provider_type,
        Some(ProviderType::Claude | ProviderType::ClaudeAuth | ProviderType::GitHubCopilot)
    )
}

/// budget/disabled 整流的供应商门控：除签名整流的原门控外，额外放行 OpenRouter。
/// OpenRouter 以 Anthropic Messages 透传 `/v1/messages`，其常开思考模型拒绝
/// `thinking: disabled`（如返回 "Reasoning is mandatory … cannot be disabled"），
/// 与原生 Anthropic 供应商走同一条关键词匹配 + 可整流才重试的路径。
fn thinking_rectifiers_allowed(provider_type: Option<ProviderType>) -> bool {
    uses_anthropic_rectifiers(provider_type) || provider_type == Some(ProviderType::OpenRouter)
}

#[cfg(test)]
mod tests;
