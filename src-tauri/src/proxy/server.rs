//! HTTP代理服务器
//!
//! 基于Axum的HTTP服务器，处理代理请求
//!
//! Uses a manual hyper HTTP/1.1 accept loop with `preserve_header_case(true)` so
//! that the original header-name casing from the CLI client is captured in a
//! `hyper_client::OriginalHeaderCases` extension.  This map is later forwarded to the upstream via
//! the hyper-based HTTP client, producing wire-level header casing identical to
//! a direct (non-proxied) CLI request.

use super::{
    browser_guard,
    copilot_auto_session::AutoSessionManager,
    failover_switch::FailoverSwitchManager,
    handlers,
    log_codes::srv as log_srv,
    provider_router::ProviderRouter,
    providers::{codex_chat_history::CodexChatHistoryStore, gemini_shadow::GeminiShadowStore},
    types::*,
    ProxyError,
};
use crate::database::Database;
use axum::{
    body::Body,
    extract::{DefaultBodyLimit, Request, State},
    http::StatusCode,
    middleware,
    response::{IntoResponse, Response},
    routing::{any, get, post},
    Router,
};
use hyper::body::{Body as HttpBody, Frame, SizeHint};
use hyper_util::rt::TokioIo;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};
use tokio::sync::{oneshot, RwLock, RwLockReadGuard, RwLockWriteGuard};
use tokio::task::JoinHandle;

// Stack 流量不计入路由页面统计。用独立的锁跟踪所有代理响应，更新器用写锁
// 同时判断空闲并阻止新请求，避免检查空闲后、退出清理前恰好进来一条请求。
static PROXY_REQUESTS: RwLock<()> = RwLock::const_new(());

pub(crate) fn try_pause_proxy_requests() -> Option<RwLockWriteGuard<'static, ()>> {
    PROXY_REQUESTS.try_write().ok()
}

struct TrackedProxyBody {
    body: Body,
    // 响应结束、断连或取消时，和响应体一起释放读锁。
    _in_flight: RwLockReadGuard<'static, ()>,
}

impl HttpBody for TrackedProxyBody {
    type Data = <Body as HttpBody>::Data;
    type Error = <Body as HttpBody>::Error;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Self::Data>, Self::Error>>> {
        Pin::new(&mut self.body).poll_frame(cx)
    }

    fn is_end_stream(&self) -> bool {
        self.body.is_end_stream()
    }

    fn size_hint(&self) -> SizeHint {
        self.body.size_hint()
    }
}

async fn track_proxy_request(
    State(requests): State<&'static RwLock<()>>,
    request: Request,
    next: middleware::Next,
) -> Response {
    let Ok(in_flight) = requests.try_read() else {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            "CC Switch is installing an update",
        )
            .into_response();
    };

    let (parts, body) = next.run(request).await.into_parts();
    Response::from_parts(
        parts,
        Body::new(TrackedProxyBody {
            body,
            _in_flight: in_flight,
        }),
    )
}

/// 代理服务器状态（共享）
#[derive(Clone)]
pub struct ProxyState {
    pub db: Arc<Database>,
    pub config: Arc<RwLock<ProxyConfig>>,
    pub status: Arc<RwLock<ProxyStatus>>,
    pub start_time: Arc<RwLock<Option<std::time::Instant>>>,
    /// 每个应用类型当前使用的 provider (app_type -> (provider_id, provider_name))
    pub current_providers: Arc<RwLock<std::collections::HashMap<String, (String, String)>>>,
    /// 共享的 ProviderRouter（持有熔断器状态，跨请求保持）
    pub provider_router: Arc<ProviderRouter>,
    /// Gemini Native shadow state，用于 thoughtSignature / tool call 回放
    pub gemini_shadow: Arc<GeminiShadowStore>,
    /// Codex Chat bridge history，用于恢复 previous_response_id 指向的 tool call
    pub codex_chat_history: Arc<CodexChatHistoryStore>,
    /// Copilot Auto 会话管理器，跨请求复用 /auto 选模结果与 token
    pub copilot_auto_sessions: Arc<AutoSessionManager>,
    /// AppHandle，用于发射事件和更新托盘菜单
    pub app_handle: Option<tauri::AppHandle>,
    /// 故障转移切换管理器
    pub failover_manager: Arc<FailoverSwitchManager>,
}

/// 代理HTTP服务器
pub struct ProxyServer {
    config: ProxyConfig,
    state: ProxyState,
    shutdown_tx: Arc<RwLock<Option<oneshot::Sender<()>>>>,
    /// 服务器任务句柄，用于等待服务器实际关闭
    server_handle: Arc<RwLock<Option<JoinHandle<()>>>>,
}

#[cfg(test)]
impl ProxyState {
    /// 测试用：用这个数据库、其余都是默认值的状态。
    pub(crate) fn for_test(db: Arc<Database>) -> Self {
        ProxyServer::new(ProxyConfig::default(), db, None).state
    }
}

impl ProxyServer {
    #[cfg(test)]
    pub fn new(
        config: ProxyConfig,
        db: Arc<Database>,
        app_handle: Option<tauri::AppHandle>,
    ) -> Self {
        Self::new_with_failover_state(config, db, app_handle, None)
    }

    pub(crate) fn new_with_failover_state(
        config: ProxyConfig,
        db: Arc<Database>,
        app_handle: Option<tauri::AppHandle>,
        failover_state: Option<super::failover_switch::HeadlessAppStateHandle>,
    ) -> Self {
        // 创建共享的 ProviderRouter（熔断器状态将跨所有请求保持）
        let provider_router = Arc::new(ProviderRouter::new(db.clone()));
        // 创建故障转移切换管理器（解耦桌面 AppHandle，允许无头模式下执行真实路由回写）
        let failover_manager = Arc::new(FailoverSwitchManager::with_headless_state(failover_state));

        let state = ProxyState {
            db,
            config: Arc::new(RwLock::new(config.clone())),
            status: Arc::new(RwLock::new(ProxyStatus::default())),
            start_time: Arc::new(RwLock::new(None)),
            current_providers: Arc::new(RwLock::new(std::collections::HashMap::new())),
            provider_router,
            gemini_shadow: Arc::new(GeminiShadowStore::default()),
            codex_chat_history: Arc::new(CodexChatHistoryStore::default()),
            copilot_auto_sessions: Arc::new(AutoSessionManager::default()),
            app_handle,
            failover_manager,
        };

        Self {
            config,
            state,
            shutdown_tx: Arc::new(RwLock::new(None)),
            server_handle: Arc::new(RwLock::new(None)),
        }
    }

    pub async fn start(&self) -> Result<ProxyServerInfo, ProxyError> {
        // 检查是否已在运行
        if self.shutdown_tx.read().await.is_some() {
            return Err(ProxyError::AlreadyRunning);
        }

        let addr = listen_socket_addr(&self.config.listen_address, self.config.listen_port)?;

        // 创建关闭通道
        let (shutdown_tx, shutdown_rx) = oneshot::channel();

        // 构建路由
        let app = self.build_router();

        // 绑定监听器
        let listener = tokio::net::TcpListener::bind(&addr)
            .await
            .map_err(|e| ProxyError::BindFailed(e.to_string()))?;
        let local_addr = listener
            .local_addr()
            .map_err(|e| ProxyError::BindFailed(e.to_string()))?;
        let actual_port = local_addr.port();

        log::info!("[{}] 代理服务器启动于 {local_addr}", log_srv::STARTED);

        // 更新全局代理端口，用于系统代理检测；并登记活跃监听器以阻止内部请求回打自身代理
        crate::proxy::http_client::set_proxy_port(actual_port);
        let active_listener_guard = crate::proxy::http_client::register_active_proxy_listener(
            self.config.listen_address.clone(),
            actual_port,
        );

        // 保存关闭句柄
        *self.shutdown_tx.write().await = Some(shutdown_tx);

        // 更新状态
        let mut status = self.state.status.write().await;
        status.running = true;
        status.address = self.config.listen_address.clone();
        status.port = actual_port;
        drop(status);

        // 记录启动时间
        *self.state.start_time.write().await = Some(std::time::Instant::now());

        // 启动服务器 — 使用手动 hyper HTTP/1.1 accept loop
        // 开启 preserve_header_case 以捕获客户端请求头的原始大小写
        let state = self.state.clone();
        let handle = tokio::spawn(async move {
            let _active_listener_guard = active_listener_guard;
            let mut shutdown_rx = shutdown_rx;
            loop {
                tokio::select! {
                    result = listener.accept() => {
                        let (stream, remote_addr) = match result {
                            Ok(v) => v,
                            Err(e) => {
                                log::error!("[{SRV}] accept 失败: {e}", SRV = log_srv::ACCEPT_ERR);
                                tokio::time::sleep(std::time::Duration::from_millis(50)).await;
                                continue;
                            }
                        };

                        let app = app.clone();
                        tokio::spawn(async move {
                            let conn_addrs = browser_guard::ConnectionAddrs {
                                remote: remote_addr,
                                local: stream.local_addr().ok(),
                            };

                            // Peek raw TCP bytes to capture original header casing
                            // before hyper parses (and lowercases) the header names.
                            let original_cases = {
                                let mut peek_buf = vec![0u8; 8192];
                                match stream.peek(&mut peek_buf).await {
                                    Ok(n) => {
                                        let cases = super::hyper_client::OriginalHeaderCases::from_raw_bytes(&peek_buf[..n]);
                                        log::debug!(
                                            "[ProxyServer] Peeked {} bytes, captured {} header casings",
                                            n, cases.cases.len()
                                        );
                                        cases
                                    }
                                    Err(e) => {
                                        log::debug!("[ProxyServer] peek failed (non-fatal): {e}");
                                        super::hyper_client::OriginalHeaderCases::default()
                                    }
                                }
                            };

                            // service_fn 将 axum Router（tower::Service）桥接到 hyper
                            let service = hyper::service::service_fn(move |req: hyper::Request<hyper::body::Incoming>| {
                                let mut router = app.clone();
                                let cases = original_cases.clone();
                                async move {
                                    // 将 hyper::body::Incoming 转为 axum::body::Body，保留 extensions
                                    let (mut parts, body) = req.into_parts();

                                    // Insert our own header case map alongside hyper's internal one
                                    parts.extensions.insert(cases);
                                    parts.extensions.insert(conn_addrs);

                                    let body = axum::body::Body::new(body);
                                    let axum_req = http::Request::from_parts(parts, body);
                                    <Router as tower::Service<http::Request<axum::body::Body>>>::call(&mut router, axum_req).await
                                }
                            });

                            if let Err(e) = hyper::server::conn::http1::Builder::new()
                                .preserve_header_case(true)
                                .serve_connection(TokioIo::new(stream), service)
                                .await
                            {
                                // Connection reset / broken pipe 等在代理场景下很常见，debug 级别
                                log::debug!("[{SRV}] connection error: {e}", SRV = log_srv::CONN_ERR);
                            }
                        });
                    }
                    _ = &mut shutdown_rx => {
                        break;
                    }
                }
            }

            // 服务器停止后更新状态
            state.status.write().await.running = false;
            *state.start_time.write().await = None;
        });

        // 保存服务器任务句柄
        *self.server_handle.write().await = Some(handle);

        Ok(ProxyServerInfo {
            address: self.config.listen_address.clone(),
            port: actual_port,
            started_at: chrono::Utc::now().to_rfc3339(),
        })
    }

    pub async fn stop(&self) -> Result<(), ProxyError> {
        // 1. 发送关闭信号
        if let Some(tx) = self.shutdown_tx.write().await.take() {
            let _ = tx.send(());
        } else {
            return Err(ProxyError::NotRunning);
        }

        // 2. 等待服务器任务结束（带 5 秒超时保护）
        if let Some(handle) = self.server_handle.write().await.take() {
            match tokio::time::timeout(std::time::Duration::from_secs(5), handle).await {
                Ok(Ok(())) => {
                    log::info!("[{}] 代理服务器已完全停止", log_srv::STOPPED);
                    Ok(())
                }
                Ok(Err(e)) => {
                    log::warn!("[{}] 代理服务器任务异常终止: {e}", log_srv::TASK_ERROR);
                    Err(ProxyError::StopFailed(e.to_string()))
                }
                Err(_) => {
                    log::warn!(
                        "[{}] 代理服务器停止超时（5秒），强制继续",
                        log_srv::STOP_TIMEOUT
                    );
                    Err(ProxyError::StopTimeout)
                }
            }
        } else {
            Ok(())
        }
    }

    pub async fn get_status(&self) -> ProxyStatus {
        let mut status = self.state.status.read().await.clone();

        // 计算运行时间
        if let Some(start) = *self.state.start_time.read().await {
            status.uptime_seconds = start.elapsed().as_secs();
        }

        // 从 current_providers HashMap 获取每个应用类型当前正在使用的 provider
        let current_providers = self.state.current_providers.read().await;
        status.active_targets = current_providers
            .iter()
            .map(|(app_type, (provider_id, provider_name))| ActiveTarget {
                app_type: app_type.clone(),
                provider_id: provider_id.clone(),
                provider_name: provider_name.clone(),
            })
            .collect();

        status
    }

    /// 更新某个应用类型当前“目标供应商”（用于 UI 展示 active_targets）
    ///
    /// 注意：这不代表该供应商一定已经处理过请求，而是用于“热切换/启用故障转移立即切 P1”
    /// 等场景下，让 UI 能立刻反映最新目标。
    pub async fn set_active_target(&self, app_type: &str, provider_id: &str, provider_name: &str) {
        let mut current_providers = self.state.current_providers.write().await;
        current_providers.insert(
            app_type.to_string(),
            (provider_id.to_string(), provider_name.to_string()),
        );
    }

    fn build_router(&self) -> Router {
        Router::new()
            // Claude API (支持带前缀和不带前缀两种格式)
            .route("/v1/messages", post(handlers::handle_messages))
            .route("/claude/v1/messages", post(handlers::handle_messages))
            // Claude Desktop 3P 本地 gateway（独立 provider namespace）
            .route(
                "/claude-desktop/v1/models",
                get(handlers::handle_claude_desktop_models),
            )
            .route(
                "/claude-desktop/v1/messages",
                post(handlers::handle_claude_desktop_messages),
            )
            // OpenAI Chat Completions API (Codex CLI，支持带前缀和不带前缀)
            .route("/chat/completions", post(handlers::handle_chat_completions))
            .route(
                "/v1/chat/completions",
                post(handlers::handle_chat_completions),
            )
            .route(
                "/v1/v1/chat/completions",
                post(handlers::handle_chat_completions),
            )
            .route(
                "/codex/v1/chat/completions",
                post(handlers::handle_chat_completions),
            )
            // OpenAI Models API (Codex CLI reachability check)
            .route("/models", get(handlers::handle_models))
            .route("/v1/models", get(handlers::handle_models))
            // OpenAI Responses API (Codex CLI，支持带前缀和不带前缀)。GET 是 WebSocket
            // 握手：Codex 内置的 openai（代理的官方路由）会先试 WebSocket。
            .route(
                "/responses",
                post(handlers::handle_responses).get(handlers::handle_responses_websocket),
            )
            .route(
                "/v1/responses",
                post(handlers::handle_responses).get(handlers::handle_responses_websocket),
            )
            .route(
                "/v1/v1/responses",
                post(handlers::handle_responses).get(handlers::handle_responses_websocket),
            )
            .route(
                "/codex/v1/responses",
                post(handlers::handle_responses).get(handlers::handle_responses_websocket),
            )
            // Grok Build uses the Responses protocol but has an independent
            // provider namespace and failover queue.
            .route(
                "/grokbuild/v1/responses",
                post(handlers::handle_grokbuild_responses),
            )
            // OpenAI Responses Compact API (Codex CLI 远程压缩，透传)
            .route(
                "/responses/compact",
                post(handlers::handle_responses_compact),
            )
            .route(
                "/v1/responses/compact",
                post(handlers::handle_responses_compact),
            )
            .route(
                "/v1/v1/responses/compact",
                post(handlers::handle_responses_compact),
            )
            .route(
                "/codex/v1/responses/compact",
                post(handlers::handle_responses_compact),
            )
            .route(
                "/grokbuild/v1/responses/compact",
                post(handlers::handle_grokbuild_responses_compact),
            )
            // Codex standalone Alpha Search API. All local aliases normalize to
            // the selected provider's canonical sibling `/alpha/search` route.
            .route("/alpha/search", post(handlers::handle_alpha_search))
            .route("/v1/alpha/search", post(handlers::handle_alpha_search))
            .route("/v1/v1/alpha/search", post(handlers::handle_alpha_search))
            .route(
                "/codex/v1/alpha/search",
                post(handlers::handle_alpha_search),
            )
            // Codex built-in ImageGen still calls the legacy OpenAI Images API.
            .route(
                "/images/generations",
                post(handlers::handle_images_generations),
            )
            .route(
                "/v1/images/generations",
                post(handlers::handle_images_generations),
            )
            .route(
                "/v1/v1/images/generations",
                post(handlers::handle_images_generations),
            )
            .route(
                "/codex/v1/images/generations",
                post(handlers::handle_images_generations),
            )
            // Codex ImageGen posts to `/images/edits` when it references existing images.
            .route("/images/edits", post(handlers::handle_images_edits))
            .route("/v1/images/edits", post(handlers::handle_images_edits))
            .route("/v1/v1/images/edits", post(handlers::handle_images_edits))
            .route(
                "/codex/v1/images/edits",
                post(handlers::handle_images_edits),
            )
            // Gemini API (支持带前缀和不带前缀)
            //
            // 用 `any(..)` 覆盖所有 HTTP 方法：除了 POST `:generateContent` /
            // `:streamGenerateContent` / `:countTokens` 之外，Gemini SDK / CLI 还会发
            // GET `/models`、GET `/models/<id>` 等只读端点。如果只挂 POST，这些 GET
            // 请求会在路由层 404，绕过本地代理的统计、整流和故障转移。
            .route("/v1beta/*path", any(handlers::handle_gemini))
            .route("/gemini/v1beta/*path", any(handlers::handle_gemini))
            // Gemini 的 GA 版本也叫 /v1，给原 SDK 留一条出口
            .route("/gemini/v1/*path", any(handlers::handle_gemini))
            // Antigravity 路由模式：网关地址指向 `<代理>/agy`，genai 走 `/v1beta/...`，
            // openai 走 `/v1/...`，供应商和 Gemini CLI 各管各的。
            .route("/agy/v1beta/*path", any(handlers::handle_agy))
            .route("/agy/v1/*path", any(handlers::handle_agy))
            .route_layer(middleware::from_fn_with_state(
                &PROXY_REQUESTS,
                track_proxy_request,
            ))
            // 状态查询不通过代理转发，自动安装时仍可查询。
            .route("/health", get(handlers::health_check))
            .route("/status", get(handlers::get_status))
            // 提高默认请求体大小限制（避免 413 Payload Too Large）
            .layer(DefaultBodyLimit::max(handlers::MAX_REQUEST_BODY_BYTES))
            // 拒绝网页发来的请求（最外层，读请求体之前）：见 browser_guard
            .layer(middleware::from_fn_with_state(
                self.state.clone(),
                browser_guard::reject_browser_requests,
            ))
            .with_state(self.state.clone())
    }

    /// 在不重启服务的情况下更新运行时配置
    pub async fn apply_runtime_config(&self, config: &ProxyConfig) {
        *self.state.config.write().await = config.clone();
    }

    pub async fn update_circuit_breaker_config_for_app(
        &self,
        app_type: &crate::app_config::AppType,
        config: super::circuit_breaker::CircuitBreakerConfig,
    ) {
        self.state
            .provider_router
            .update_app_configs(app_type, config)
            .await;
    }

    pub async fn forget_circuit_breakers(
        &self,
        app_type: &crate::app_config::AppType,
        provider_id: Option<&str>,
    ) {
        self.state
            .provider_router
            .forget(app_type, provider_id)
            .await;
    }

    #[cfg(test)]
    pub(crate) fn provider_router(&self) -> Arc<ProviderRouter> {
        self.state.provider_router.clone()
    }
}

/// 监听地址 + 端口拼成 SocketAddr。不能拼字符串再 parse：裸 IPv6（`::1`）拼出来是
/// `::1:15721`，`SocketAddr` 只认 `[::1]:15721`（#9743）。方括号写法也收；`localhost`
/// 是旧库可能留下的值，按 IPv4 回环处理（设置页保存时也是这么改写的）。
fn listen_socket_addr(listen_address: &str, port: u16) -> Result<SocketAddr, ProxyError> {
    let host = listen_address.trim();
    let host = host
        .strip_prefix('[')
        .and_then(|h| h.strip_suffix(']'))
        .unwrap_or(host);
    let ip = if host.eq_ignore_ascii_case("localhost") {
        IpAddr::V4(Ipv4Addr::LOCALHOST)
    } else {
        host.parse::<IpAddr>()
            .map_err(|e| ProxyError::BindFailed(format!("无效的地址: {e}")))?
    };
    Ok(SocketAddr::new(ip, port))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app_config::AppType;
    use crate::provider::{Provider, ProviderMeta};
    use crate::AppError;
    use axum::http::{header, HeaderMap, StatusCode};
    use serde_json::{json, Value};
    use tokio::sync::Mutex;

    #[derive(Debug)]
    struct CapturedRequest {
        path_and_query: String,
        authorization: Option<String>,
        body: Value,
    }

    #[tokio::test]
    async fn update_waits_until_proxy_stream_finishes() {
        use bytes::Bytes;
        use futures::{stream, StreamExt};
        use std::convert::Infallible;
        use std::time::Duration;
        use tokio::sync::Notify;

        static REQUESTS: RwLock<()> = RwLock::const_new(());
        let finish_stream = Arc::new(Notify::new());
        let app = Router::new()
            .route("/v1/models", get(|| async { "models" }))
            .route(
                "/v1/responses",
                post({
                    let finish_stream = finish_stream.clone();
                    move || async move {
                        let first = stream::once(async {
                            Ok::<_, Infallible>(Bytes::from_static(b"first"))
                        });
                        let last = stream::once(async move {
                            finish_stream.notified().await;
                            Ok::<_, Infallible>(Bytes::from_static(b"last"))
                        });
                        Body::from_stream(first.chain(last))
                    }
                }),
            )
            .route_layer(middleware::from_fn_with_state(
                &REQUESTS,
                track_proxy_request,
            ));
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .expect("bind test listener");
        let url = format!("http://{}/v1/responses", listener.local_addr().unwrap());
        let models_url = format!("http://{}/v1/models", listener.local_addr().unwrap());
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let client = reqwest::Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(5))
            .build()
            .unwrap();

        let models = client.get(&models_url).send().await.unwrap();
        assert_eq!(models.content_length(), Some(6));
        assert_eq!(models.text().await.unwrap(), "models");

        let mut response = client.post(&url).send().await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(
            response.chunk().await.unwrap(),
            Some(Bytes::from_static(b"first"))
        );
        assert!(
            REQUESTS.try_write().is_err(),
            "reading the first chunk must not release the request guard"
        );

        finish_stream.notify_one();
        assert_eq!(response.bytes().await.unwrap(), "last");
        let update = tokio::time::timeout(Duration::from_secs(5), REQUESTS.write())
            .await
            .expect("the finished stream releases its request guard");
        let rejected = client.post(&url).send().await.unwrap();
        assert_eq!(rejected.status(), StatusCode::SERVICE_UNAVAILABLE);
        drop(update);

        // A disconnected client must also release its guard, even if the upstream stream is pending.
        let response = client.post(&url).send().await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        assert!(REQUESTS.try_write().is_err());
        drop(response);
        let _update = tokio::time::timeout(Duration::from_secs(5), REQUESTS.write())
            .await
            .expect("a disconnected client releases its request guard");
        server.abort();
    }

    /// Windows 上监听 socket 不能被子进程继承：从 CC Switch 拉起的终端、CLI 一旦继承它，
    /// 退出后端口仍被占着，下次启动报 os error 10048（#8552）。mio 1.2.1 起才带
    /// WSA_FLAG_NO_HANDLE_INHERIT，这里防止 Cargo.lock 退回旧版本。
    #[cfg(windows)]
    #[tokio::test]
    async fn listener_socket_is_not_inheritable_on_windows() {
        use std::os::windows::io::AsRawSocket;
        use windows_sys::Win32::Foundation::{GetHandleInformation, HANDLE, HANDLE_FLAG_INHERIT};

        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .expect("bind listener");
        let mut flags = 0u32;
        let ok = unsafe { GetHandleInformation(listener.as_raw_socket() as HANDLE, &mut flags) };
        assert_ne!(ok, 0, "GetHandleInformation failed");
        assert_eq!(
            flags & HANDLE_FLAG_INHERIT,
            0,
            "listener socket is inheritable"
        );
    }

    #[test]
    fn listen_address_accepts_bare_and_bracketed_ipv6() {
        for (input, expected) in [
            ("127.0.0.1", "127.0.0.1:15721"),
            ("0.0.0.0", "0.0.0.0:15721"),
            ("::1", "[::1]:15721"),
            ("[::1]", "[::1]:15721"),
            ("::", "[::]:15721"),
            (" ::1 ", "[::1]:15721"),
            ("localhost", "127.0.0.1:15721"),
        ] {
            let addr = listen_socket_addr(input, 15721).expect(input);
            assert_eq!(addr.to_string(), expected, "{input}");
        }
        for input in ["", "not-an-ip", "[::1", "::1:15721", "999.0.0.1"] {
            assert!(listen_socket_addr(input, 15721).is_err(), "{input}");
        }
    }

    /// IPv6 回环上能起服务；本机没有 IPv6 时跳过。
    #[tokio::test]
    async fn proxy_starts_on_ipv6_loopback() {
        if std::net::TcpListener::bind("[::1]:0").is_err() {
            return;
        }
        let db = Arc::new(Database::memory().expect("memory database"));
        let proxy = ProxyServer::new(
            ProxyConfig {
                listen_address: "::1".to_string(),
                listen_port: 0,
                ..ProxyConfig::default()
            },
            db,
            None,
        );
        let info = proxy.start().await.expect("start proxy on ::1");
        assert_ne!(info.port, 0);
        std::net::TcpStream::connect(("::1", info.port)).expect("connect to [::1]");
        proxy.stop().await.expect("stop test proxy");
    }

    /// Codex 内置的 openai 先用 WebSocket 连 Responses：握手回 426 它才立刻改走 HTTP。
    #[tokio::test]
    async fn responses_websocket_handshake_is_answered_with_upgrade_required() {
        let db = Arc::new(Database::memory().expect("memory database"));
        let proxy = ProxyServer::new(
            ProxyConfig {
                listen_port: 0,
                ..ProxyConfig::default()
            },
            db,
            None,
        );
        let proxy_info = proxy.start().await.expect("start test proxy");
        let client = reqwest::Client::new();
        for path in [
            "/responses",
            "/v1/responses",
            "/v1/v1/responses",
            "/codex/v1/responses",
        ] {
            let response = client
                .get(format!("http://127.0.0.1:{}{path}", proxy_info.port))
                .header(header::CONNECTION, "Upgrade")
                .header(header::UPGRADE, "websocket")
                .header("sec-websocket-version", "13")
                .header("sec-websocket-key", "dGhlIHNhbXBsZSBub25jZQ==")
                .send()
                .await
                .expect("websocket handshake");
            assert_eq!(response.status(), StatusCode::UPGRADE_REQUIRED, "{path}");
        }
        proxy.stop().await.expect("stop test proxy");
    }

    /// 网页发来的请求（no-cors POST、WebSocket、DNS rebinding）在读请求体之前就被拒绝。
    #[tokio::test]
    async fn browser_originated_requests_are_rejected() {
        let db = Arc::new(Database::memory().expect("memory database"));
        let proxy = ProxyServer::new(
            ProxyConfig {
                listen_port: 0,
                ..ProxyConfig::default()
            },
            db,
            None,
        );
        let info = proxy.start().await.expect("start test proxy");
        let base = format!("http://127.0.0.1:{}", info.port);
        let client = reqwest::Client::builder().no_proxy().build().unwrap();

        let no_cors_post = client
            .post(format!("{base}/v1/messages"))
            .header(header::ORIGIN, "https://evil.example")
            .header(header::CONTENT_TYPE, "text/plain")
            .body(r#"{"model":"x","max_tokens":1,"messages":[]}"#)
            .send()
            .await
            .unwrap();
        assert_eq!(no_cors_post.status(), StatusCode::FORBIDDEN);

        let websocket = client
            .get(format!("{base}/v1/responses"))
            .header(header::ORIGIN, "https://evil.example")
            .header(header::CONNECTION, "Upgrade")
            .header(header::UPGRADE, "websocket")
            .header("sec-websocket-version", "13")
            .header("sec-websocket-key", "dGhlIHNhbXBsZSBub25jZQ==")
            .send()
            .await
            .unwrap();
        assert_eq!(websocket.status(), StatusCode::FORBIDDEN);

        let rebinding = client
            .get(format!("{base}/status"))
            .header(header::HOST, format!("rebind.evil.example:{}", info.port))
            .send()
            .await
            .unwrap();
        assert_eq!(rebinding.status(), StatusCode::FORBIDDEN);

        let cli = client.get(format!("{base}/health")).send().await.unwrap();
        assert_eq!(cli.status(), StatusCode::OK);

        // Claude Desktop 由网关 token 把关，带 Origin 也交给它自己的鉴权（401 而非 403）
        let desktop = client
            .get(format!("{base}/claude-desktop/v1/models"))
            .header(header::ORIGIN, "app://claude")
            .send()
            .await
            .unwrap();
        assert_eq!(desktop.status(), StatusCode::UNAUTHORIZED);

        proxy.stop().await.expect("stop test proxy");
    }

    /// 即使代理监听在 0.0.0.0，来自本机回环的 DNS 重绑定请求仍必须被 Host 规则拦截。
    #[tokio::test]
    async fn wildcard_listener_still_rejects_loopback_dns_rebinding() {
        let db = Arc::new(Database::memory().expect("memory database"));
        let proxy = ProxyServer::new(
            ProxyConfig {
                listen_address: "0.0.0.0".to_string(),
                listen_port: 0,
                ..ProxyConfig::default()
            },
            db,
            None,
        );
        let info = proxy.start().await.expect("start wildcard proxy");
        let client = reqwest::Client::builder().no_proxy().build().unwrap();

        let rebinding = client
            .get(format!("http://127.0.0.1:{}/status", info.port))
            .header(header::HOST, format!("rebind.evil.example:{}", info.port))
            .send()
            .await
            .unwrap();
        assert_eq!(
            rebinding.status(),
            StatusCode::FORBIDDEN,
            "0.0.0.0 listener must still reject DNS rebinding Host headers from loopback peers"
        );

        let local_cli = client
            .get(format!("http://127.0.0.1:{}/health", info.port))
            .send()
            .await
            .unwrap();
        assert_eq!(local_cli.status(), StatusCode::OK);

        // Reuse the pooled keep-alive connection from the same reqwest::Client to verify
        // ConnectionAddrs remains attached across subsequent requests on the same TCP stream.
        let keep_alive_rebinding = client
            .get(format!("http://127.0.0.1:{}/status", info.port))
            .header(header::HOST, format!("rebind.evil.example:{}", info.port))
            .send()
            .await
            .unwrap();
        assert_eq!(
            keep_alive_rebinding.status(),
            StatusCode::FORBIDDEN,
            "keep-alive connection reuse on 0.0.0.0 listener must still reject DNS rebinding Host headers"
        );

        proxy.stop().await.expect("stop wildcard proxy");
    }

    /// Regression for #3787: a provider accidentally pointing at the proxy must
    /// fail before it creates another request, even with a dynamically bound port.
    #[tokio::test]
    async fn codex_upstream_self_forwarding_is_rejected() {
        let db = Arc::new(Database::memory().expect("memory database"));
        let proxy = ProxyServer::new(
            ProxyConfig {
                listen_port: 0,
                ..ProxyConfig::default()
            },
            db.clone(),
            None,
        );
        let info = proxy.start().await.expect("start proxy");
        let client = reqwest::Client::builder()
            .no_proxy()
            .timeout(std::time::Duration::from_secs(2))
            .build()
            .unwrap();
        let loopback = std::net::Ipv4Addr::LOCALHOST.to_string();
        for (host, full_url, stream) in
            [(loopback.as_str(), false, true), ("localhost", true, false)]
        {
            let mut provider = Provider::with_id(
                "self-forwarding".to_string(),
                "Self forwarding".to_string(),
                json!({
                    "base_url": format!("http://{host}:{}/v1{}", info.port, if full_url { "/responses" } else { "" }),
                    "auth": {"OPENAI_API_KEY": "upstream-secret"},
                }),
                None,
            );
            provider.meta = Some(ProviderMeta {
                is_full_url: Some(full_url),
                ..ProviderMeta::default()
            });
            db.save_provider(&AppType::Codex, &provider).unwrap();
            db.set_current_provider(&AppType::Codex, &provider.id)
                .unwrap();
            let before = proxy.get_status().await.total_requests;
            let request = client
                .post(format!(
                    "http://{}:{}/v1/responses",
                    info.address, info.port
                ))
                .json(&json!({
                    "model": "gpt-5",
                    "stream": stream,
                    "input": [{"role": "user", "content": "x".repeat(256 * 1024)}],
                }));
            // Bound the regression itself if the guard is ever removed: stop
            // after eight internal requests instead of letting the loop grow.
            let response = tokio::select! {
                response = request.send() => response.expect("send request"),
                _ = async {
                    while proxy.get_status().await.total_requests < before + 8 {
                        tokio::time::sleep(std::time::Duration::from_millis(1)).await;
                    }
                } => {
                    proxy.stop().await.unwrap();
                    panic!("provider request looped back into the proxy");
                }
            };
            assert_eq!(response.status(), StatusCode::BAD_REQUEST);
            let error: Value = response.json().await.unwrap();
            assert!(error.to_string().contains("own proxy listener"), "{error}");
            assert_eq!(proxy.get_status().await.total_requests, before + 1);
            tokio::time::timeout(std::time::Duration::from_secs(1), async {
                while proxy.get_status().await.active_connections != 0 {
                    tokio::task::yield_now().await;
                }
            })
            .await
            .expect("rejected request releases its connection");
        }
        proxy.stop().await.unwrap();
    }

    /// A base URL pasted as a complete endpoint with the full-URL switch left off
    /// must derive the sibling standalone endpoint instead of having the
    /// standalone path appended to it.
    #[tokio::test]
    async fn codex_standalone_endpoints_derive_from_pasted_full_base_url() {
        let captured = Arc::new(Mutex::new(Vec::<CapturedRequest>::new()));
        let capture_handler = {
            let captured = captured.clone();
            move |request: axum::extract::Request| {
                let captured = captured.clone();
                async move {
                    let (parts, _body) = request.into_parts();
                    captured.lock().await.push(CapturedRequest {
                        path_and_query: parts
                            .uri
                            .path_and_query()
                            .map(|value| value.as_str().to_string())
                            .unwrap_or_else(|| parts.uri.path().to_string()),
                        authorization: parts
                            .headers
                            .get(header::AUTHORIZATION)
                            .and_then(|value| value.to_str().ok())
                            .map(ToString::to_string),
                        body: Value::Null,
                    });

                    (
                        StatusCode::OK,
                        [(header::CONTENT_TYPE, "application/json")],
                        r#"{"created":1,"data":[{"b64_json":"aW1hZ2U="}],"usage":{"input_tokens":7,"output_tokens":11,"total_tokens":18}}"#,
                    )
                }
            }
        };
        let mock_app = Router::new()
            .route("/v1/images/generations", post(capture_handler.clone()))
            .route("/v1/images/edits", post(capture_handler.clone()))
            .route("/Gateway/v1/images/edits", post(capture_handler.clone()))
            .route("/v1/alpha/search", post(capture_handler));
        let mock_listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .expect("bind mock upstream");
        let mock_addr = mock_listener.local_addr().expect("mock upstream address");
        let mock_handle = tokio::spawn(async move {
            axum::serve(mock_listener, mock_app)
                .await
                .expect("serve mock upstream");
        });

        let db = Arc::new(Database::memory().expect("memory database"));
        let proxy = ProxyServer::new(
            ProxyConfig {
                listen_port: 0,
                ..ProxyConfig::default()
            },
            db.clone(),
            None,
        );
        let proxy_info = proxy.start().await.expect("start test proxy");
        let client = reqwest::Client::new();

        let cases = [
            (
                "pasted-mixed-case-chat-completions",
                format!("http://{mock_addr}/v1/Chat/Completions?api-version=CaseValue"),
                "/v1/images/edits",
                "/v1/images/edits?api-version=CaseValue&client_version=0.145.0",
            ),
            (
                "pasted-mixed-case-images-generations",
                format!("http://{mock_addr}/Gateway/v1/Images/Generations/?api-version=CaseValue#fragment"),
                "/v1/images/edits",
                "/Gateway/v1/images/edits?api-version=CaseValue&client_version=0.145.0",
            ),
            (
                "pasted-mixed-case-images-edits",
                format!("http://{mock_addr}/v1/Images/Edits/"),
                "/v1/images/generations",
                "/v1/images/generations?client_version=0.145.0",
            ),
            (
                "pasted-mixed-case-responses-compact",
                format!("http://{mock_addr}/v1/Responses/Compact/"),
                "/v1/alpha/search",
                "/v1/alpha/search?client_version=0.145.0",
            ),
            (
                "pasted-chat-completions",
                format!("http://{mock_addr}/v1/chat/completions"),
                "/v1/images/generations",
                "/v1/images/generations?client_version=0.145.0",
            ),
            (
                "pasted-chat-completions",
                format!("http://{mock_addr}/v1/chat/completions"),
                "/v1/images/edits",
                "/v1/images/edits?client_version=0.145.0",
            ),
            (
                "pasted-images-generations",
                format!("http://{mock_addr}/v1/images/generations?api-version=test"),
                "/v1/images/edits",
                "/v1/images/edits?api-version=test&client_version=0.145.0",
            ),
            (
                "pasted-responses",
                format!("http://{mock_addr}/v1/responses"),
                "/v1/alpha/search",
                "/v1/alpha/search?client_version=0.145.0",
            ),
        ];

        for (provider_id, base_url, local_path, expected_upstream) in cases {
            let provider = Provider::with_id(
                provider_id.to_string(),
                provider_id.to_string(),
                json!({
                    "base_url": base_url,
                    "auth": {"OPENAI_API_KEY": "upstream-secret"}
                }),
                None,
            );
            db.save_provider(&AppType::Codex, &provider)
                .expect("save pasted base URL provider");
            db.set_current_provider(&AppType::Codex, &provider.id)
                .expect("select pasted base URL provider");

            let response = client
                .post(format!(
                    "http://127.0.0.1:{}{local_path}?client_version=0.145.0",
                    proxy_info.port
                ))
                .header(header::AUTHORIZATION, "Bearer client-secret")
                .json(&json!({"model": "gpt-image-1", "prompt": "pasted base URL"}))
                .send()
                .await
                .expect("send images request");

            assert_eq!(
                response.status(),
                StatusCode::OK,
                "{local_path} via {base_url}"
            );
            let request = captured
                .lock()
                .await
                .pop()
                .expect("upstream request captured");
            assert_eq!(
                request.path_and_query, expected_upstream,
                "{local_path} via {base_url}"
            );
            assert_eq!(
                request.authorization.as_deref(),
                Some("Bearer upstream-secret")
            );
        }

        proxy.stop().await.expect("stop test proxy");
        mock_handle.abort();
    }

    /// Codex 对第三方原生 Responses 上游发起 V2 压缩（`/responses`，input 末尾是
    /// `compaction_trigger`）时，上游只回普通消息，代理要补上 Codex 必需的 compaction 条目。
    /// `/responses/compact` 是另一套接口，同样的请求体原样透传，不补条目。
    #[tokio::test]
    async fn codex_compaction_item_is_added_on_responses_but_not_on_compact() {
        const UPSTREAM_SSE: &str = "event: response.output_item.done\n\
data: {\"type\":\"response.output_item.done\",\"output_index\":0,\"item\":{\"type\":\"message\",\"id\":\"msg_1\",\"role\":\"assistant\",\"content\":[{\"type\":\"output_text\",\"text\":\"summary so far\"}]}}\n\n\
event: response.completed\n\
data: {\"type\":\"response.completed\",\"response\":{\"id\":\"resp_1\",\"status\":\"completed\",\"output\":[]}}\n\n";
        let paths = Arc::new(Mutex::new(Vec::<String>::new()));
        let handler = {
            let paths = paths.clone();
            move |request: axum::extract::Request| {
                let paths = paths.clone();
                async move {
                    paths.lock().await.push(request.uri().path().to_string());
                    (
                        StatusCode::OK,
                        [(header::CONTENT_TYPE, "text/event-stream")],
                        UPSTREAM_SSE,
                    )
                }
            }
        };
        let mock_app = Router::new()
            .route("/v1/responses", post(handler.clone()))
            .route("/v1/responses/compact", post(handler));
        let mock_listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .expect("bind mock upstream");
        let mock_addr = mock_listener.local_addr().expect("mock upstream address");
        let mock_handle = tokio::spawn(async move {
            axum::serve(mock_listener, mock_app)
                .await
                .expect("serve mock upstream");
        });

        let db = Arc::new(Database::memory().expect("memory database"));
        let provider = Provider::with_id(
            "relay".to_string(),
            "Relay".to_string(),
            json!({
                "base_url": format!("http://{mock_addr}/v1"),
                "auth": {"OPENAI_API_KEY": "upstream-secret"}
            }),
            None,
        );
        db.save_provider(&AppType::Codex, &provider)
            .expect("save provider");
        db.set_current_provider(&AppType::Codex, &provider.id)
            .expect("select provider");
        let proxy = ProxyServer::new(
            ProxyConfig {
                listen_port: 0,
                ..ProxyConfig::default()
            },
            db,
            None,
        );
        let proxy_info = proxy.start().await.expect("start test proxy");
        let client = reqwest::Client::new();
        let compaction_body = json!({
            "model": "gpt-5",
            "stream": true,
            "input": [
                {"type": "message", "role": "user", "content": [{"type": "input_text", "text": "hi"}]},
                {"type": "compaction_trigger"}
            ]
        });

        let mut bodies = Vec::new();
        for path in ["/v1/responses", "/v1/responses/compact"] {
            let response = client
                .post(format!("http://127.0.0.1:{}{path}", proxy_info.port))
                .json(&compaction_body)
                .send()
                .await
                .expect("send compaction request");
            assert_eq!(response.status(), StatusCode::OK, "{path}");
            bodies.push(response.text().await.expect("read response body"));
        }
        assert_eq!(
            *paths.lock().await,
            vec![
                "/v1/responses".to_string(),
                "/v1/responses/compact".to_string()
            ]
        );

        let compaction_items = |body: &str| {
            body.split("\n\n")
                .filter_map(|block| {
                    block
                        .lines()
                        .find_map(|line| line.strip_prefix("data: "))
                        .and_then(|data| serde_json::from_str::<Value>(data).ok())
                })
                .filter(|event| {
                    event["type"] == "response.output_item.done"
                        && event["item"]["type"] == "compaction"
                })
                .count()
        };
        assert_eq!(compaction_items(&bodies[0]), 1, "{}", bodies[0]);
        assert!(
            bodies[0].contains("ccswitch-compaction-v1:"),
            "{}",
            bodies[0]
        );
        assert_eq!(compaction_items(&bodies[1]), 0, "{}", bodies[1]);
        assert!(bodies[1].contains("summary so far"), "{}", bodies[1]);

        proxy.stop().await.expect("stop test proxy");
        mock_handle.abort();
    }

    #[tokio::test]
    async fn codex_images_generation_aliases_forward_and_record_usage() {
        let captured = Arc::new(Mutex::new(Vec::<CapturedRequest>::new()));
        let mock_app = Router::new().route(
            "/v1/images/generations",
            post({
                let captured = captured.clone();
                move |request: axum::extract::Request| {
                    let captured = captured.clone();
                    async move {
                        let (parts, body) = request.into_parts();
                        let body = axum::body::to_bytes(body, 1024 * 1024)
                            .await
                            .expect("read mock request body");
                        captured.lock().await.push(CapturedRequest {
                            path_and_query: parts
                                .uri
                                .path_and_query()
                                .map(|value| value.as_str().to_string())
                                .unwrap_or_else(|| parts.uri.path().to_string()),
                            authorization: parts
                                .headers
                                .get(header::AUTHORIZATION)
                                .and_then(|value| value.to_str().ok())
                                .map(ToString::to_string),
                            body: serde_json::from_slice(&body).expect("parse mock request body"),
                        });

                        (
                            StatusCode::OK,
                            [(header::CONTENT_TYPE, "application/json")],
                            r#"{"created":1,"data":[{"b64_json":"aW1hZ2U="}],"usage":{"input_tokens":7,"output_tokens":11,"total_tokens":18}}"#,
                        )
                    }
                }
            }),
        );
        let mock_listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .expect("bind mock upstream");
        let mock_addr = mock_listener.local_addr().expect("mock upstream address");
        let mock_handle = tokio::spawn(async move {
            axum::serve(mock_listener, mock_app)
                .await
                .expect("serve mock upstream");
        });

        let db = Arc::new(Database::memory().expect("memory database"));
        let provider = Provider::with_id(
            "images-api-upstream".to_string(),
            "Images API Upstream".to_string(),
            json!({
                "base_url": format!("http://{mock_addr}/v1"),
                "auth": {"OPENAI_API_KEY": "upstream-secret"}
            }),
            None,
        );
        db.save_provider(&AppType::Codex, &provider)
            .expect("save test provider");
        db.set_current_provider(&AppType::Codex, &provider.id)
            .expect("select test provider");

        let proxy = ProxyServer::new(
            ProxyConfig {
                listen_port: 0,
                enable_logging: true,
                ..ProxyConfig::default()
            },
            db.clone(),
            None,
        );
        let proxy_info = proxy.start().await.expect("start test proxy");
        let client = reqwest::Client::new();
        let aliases = [
            "/images/generations",
            "/v1/images/generations",
            "/v1/v1/images/generations",
            "/codex/v1/images/generations",
        ];

        for (index, path) in aliases.iter().enumerate() {
            let response = client
                .post(format!(
                    "http://127.0.0.1:{}{}?client_version=0.145.0",
                    proxy_info.port, path
                ))
                .header(header::AUTHORIZATION, "Bearer client-secret")
                .json(&json!({
                    "model": "gpt-image-1",
                    "prompt": format!("image generation alias {index}")
                }))
                .send()
                .await
                .expect("send images request");

            assert_eq!(response.status(), StatusCode::OK, "alias {path}");
            assert_eq!(
                response.text().await.expect("read proxy response"),
                r#"{"created":1,"data":[{"b64_json":"aW1hZ2U="}],"usage":{"input_tokens":7,"output_tokens":11,"total_tokens":18}}"#,
                "alias {path}"
            );
        }

        let (log_count, input_tokens, output_tokens): (i64, i64, i64) =
            tokio::time::timeout(std::time::Duration::from_secs(2), async {
                loop {
                    let totals = {
                        let conn = crate::database::lock_conn!(db.conn);
                        match conn.query_row(
                            "SELECT COUNT(*), COALESCE(SUM(input_tokens), 0), COALESCE(SUM(output_tokens), 0)
                             FROM proxy_request_logs WHERE provider_id = ?1",
                            ["images-api-upstream"],
                            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                        ) {
                            Ok(totals) => totals,
                            Err(error) => panic!("query images usage logs: {error}"),
                        }
                    };

                    if totals.0 == aliases.len() as i64 {
                        break Ok::<_, AppError>(totals);
                    }
                    tokio::time::sleep(std::time::Duration::from_millis(10)).await;
                }
            })
            .await
            .expect("images usage logs were not recorded")
            .expect("read images usage logs");
        assert_eq!(log_count, aliases.len() as i64);
        assert_eq!(input_tokens, 7 * aliases.len() as i64);
        assert_eq!(output_tokens, 11 * aliases.len() as i64);

        let mut full_url_provider = Provider::with_id(
            "images-api-full-url".to_string(),
            "Images API Full URL".to_string(),
            json!({
                "base_url": format!("http://{mock_addr}/v1/responses?api-version=test"),
                "auth": {"OPENAI_API_KEY": "full-url-secret"}
            }),
            None,
        );
        full_url_provider.meta = Some(ProviderMeta {
            is_full_url: Some(true),
            ..ProviderMeta::default()
        });
        db.save_provider(&AppType::Codex, &full_url_provider)
            .expect("save full URL images provider");
        db.set_current_provider(&AppType::Codex, &full_url_provider.id)
            .expect("select full URL images provider");

        let response = client
            .post(format!(
                "http://127.0.0.1:{}/v1/images/generations?client_version=0.145.0",
                proxy_info.port
            ))
            .header(header::AUTHORIZATION, "Bearer client-secret")
            .json(&json!({
                "model": "gpt-image-1",
                "prompt": "image generation full URL"
            }))
            .send()
            .await
            .expect("send full URL images request");

        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(
            response.text().await.expect("read full URL image response"),
            r#"{"created":1,"data":[{"b64_json":"aW1hZ2U="}],"usage":{"input_tokens":7,"output_tokens":11,"total_tokens":18}}"#
        );

        let captured = captured.lock().await;
        assert_eq!(captured.len(), aliases.len() + 1);
        for (index, request) in captured.iter().take(aliases.len()).enumerate() {
            assert_eq!(
                request.path_and_query,
                "/v1/images/generations?client_version=0.145.0"
            );
            assert_eq!(
                request.authorization.as_deref(),
                Some("Bearer upstream-secret")
            );
            assert_eq!(request.body["model"], "gpt-image-1");
            assert_eq!(
                request.body["prompt"],
                format!("image generation alias {index}")
            );
        }

        let full_url_request = captured.last().expect("full URL image request captured");
        assert_eq!(
            full_url_request.path_and_query,
            "/v1/images/generations?api-version=test&client_version=0.145.0"
        );
        assert_eq!(
            full_url_request.authorization.as_deref(),
            Some("Bearer full-url-secret")
        );
        assert_eq!(full_url_request.body["model"], "gpt-image-1");
        assert_eq!(full_url_request.body["prompt"], "image generation full URL");

        proxy.stop().await.expect("stop test proxy");
        mock_handle.abort();
    }

    #[tokio::test]
    async fn codex_images_edit_aliases_forward_and_record_usage() {
        // Real Images API responses carry `input_tokens_details` with text/image
        // splits; the shared Codex usage parser must tolerate them.
        const UPSTREAM_BODY: &str = r#"{"created":1,"data":[{"b64_json":"ZWRpdA=="}],"usage":{"input_tokens":13,"output_tokens":17,"total_tokens":30,"input_tokens_details":{"text_tokens":5,"image_tokens":8}}}"#;
        const IMAGE_DATA_URL: &str = "data:image/png;base64,Zm9v";

        let captured = Arc::new(Mutex::new(Vec::<CapturedRequest>::new()));
        let mock_app = Router::new().route(
            "/v1/images/edits",
            post({
                let captured = captured.clone();
                move |request: axum::extract::Request| {
                    let captured = captured.clone();
                    async move {
                        let (parts, body) = request.into_parts();
                        let body = axum::body::to_bytes(body, 1024 * 1024)
                            .await
                            .expect("read mock request body");
                        captured.lock().await.push(CapturedRequest {
                            path_and_query: parts
                                .uri
                                .path_and_query()
                                .map(|value| value.as_str().to_string())
                                .unwrap_or_else(|| parts.uri.path().to_string()),
                            authorization: parts
                                .headers
                                .get(header::AUTHORIZATION)
                                .and_then(|value| value.to_str().ok())
                                .map(ToString::to_string),
                            body: serde_json::from_slice(&body).expect("parse mock request body"),
                        });

                        (
                            StatusCode::OK,
                            [(header::CONTENT_TYPE, "application/json")],
                            UPSTREAM_BODY,
                        )
                    }
                }
            }),
        );
        let mock_listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .expect("bind mock upstream");
        let mock_addr = mock_listener.local_addr().expect("mock upstream address");
        let mock_handle = tokio::spawn(async move {
            axum::serve(mock_listener, mock_app)
                .await
                .expect("serve mock upstream");
        });

        let db = Arc::new(Database::memory().expect("memory database"));
        let provider = Provider::with_id(
            "images-edit-upstream".to_string(),
            "Images Edit Upstream".to_string(),
            json!({
                "base_url": format!("http://{mock_addr}/v1"),
                "auth": {"OPENAI_API_KEY": "upstream-secret"}
            }),
            None,
        );
        db.save_provider(&AppType::Codex, &provider)
            .expect("save test provider");
        db.set_current_provider(&AppType::Codex, &provider.id)
            .expect("select test provider");

        let proxy = ProxyServer::new(
            ProxyConfig {
                listen_port: 0,
                enable_logging: true,
                ..ProxyConfig::default()
            },
            db.clone(),
            None,
        );
        let proxy_info = proxy.start().await.expect("start test proxy");
        let client = reqwest::Client::new();
        let aliases = [
            "/images/edits",
            "/v1/images/edits",
            "/v1/v1/images/edits",
            "/codex/v1/images/edits",
        ];

        for (index, path) in aliases.iter().enumerate() {
            let response = client
                .post(format!(
                    "http://127.0.0.1:{}{}?client_version=0.145.0",
                    proxy_info.port, path
                ))
                .header(header::AUTHORIZATION, "Bearer client-secret")
                .json(&json!({
                    "model": "gpt-image-2",
                    "prompt": format!("image edit alias {index}"),
                    "images": [{"image_url": IMAGE_DATA_URL}]
                }))
                .send()
                .await
                .expect("send images edit request");

            assert_eq!(response.status(), StatusCode::OK, "alias {path}");
            assert_eq!(
                response.text().await.expect("read proxy response"),
                UPSTREAM_BODY,
                "alias {path}"
            );
        }

        let (log_count, input_tokens, output_tokens): (i64, i64, i64) =
            tokio::time::timeout(std::time::Duration::from_secs(2), async {
                loop {
                    let totals = {
                        let conn = crate::database::lock_conn!(db.conn);
                        match conn.query_row(
                            "SELECT COUNT(*), COALESCE(SUM(input_tokens), 0), COALESCE(SUM(output_tokens), 0)
                             FROM proxy_request_logs WHERE provider_id = ?1",
                            ["images-edit-upstream"],
                            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                        ) {
                            Ok(totals) => totals,
                            Err(error) => panic!("query images edit usage logs: {error}"),
                        }
                    };

                    if totals.0 == aliases.len() as i64 {
                        break Ok::<_, AppError>(totals);
                    }
                    tokio::time::sleep(std::time::Duration::from_millis(10)).await;
                }
            })
            .await
            .expect("images edit usage logs were not recorded")
            .expect("read images edit usage logs");
        assert_eq!(log_count, aliases.len() as i64);
        assert_eq!(input_tokens, 13 * aliases.len() as i64);
        assert_eq!(output_tokens, 17 * aliases.len() as i64);

        // A full URL pasted for the sibling generations route must derive
        // `/images/edits` instead of posting edit payloads to generations.
        let mut full_url_provider = Provider::with_id(
            "images-edit-full-url".to_string(),
            "Images Edit Full URL".to_string(),
            json!({
                "base_url": format!("http://{mock_addr}/v1/images/generations?api-version=test"),
                "auth": {"OPENAI_API_KEY": "full-url-secret"}
            }),
            None,
        );
        full_url_provider.meta = Some(ProviderMeta {
            is_full_url: Some(true),
            ..ProviderMeta::default()
        });
        db.save_provider(&AppType::Codex, &full_url_provider)
            .expect("save full URL images edit provider");
        db.set_current_provider(&AppType::Codex, &full_url_provider.id)
            .expect("select full URL images edit provider");

        let response = client
            .post(format!(
                "http://127.0.0.1:{}/v1/images/edits?client_version=0.145.0",
                proxy_info.port
            ))
            .header(header::AUTHORIZATION, "Bearer client-secret")
            .json(&json!({
                "model": "gpt-image-2",
                "prompt": "image edit full URL",
                "images": [{"image_url": IMAGE_DATA_URL}]
            }))
            .send()
            .await
            .expect("send full URL images edit request");

        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(
            response
                .text()
                .await
                .expect("read full URL image edit response"),
            UPSTREAM_BODY
        );

        let captured = captured.lock().await;
        assert_eq!(captured.len(), aliases.len() + 1);
        for (index, request) in captured.iter().take(aliases.len()).enumerate() {
            assert_eq!(
                request.path_and_query,
                "/v1/images/edits?client_version=0.145.0"
            );
            assert_eq!(
                request.authorization.as_deref(),
                Some("Bearer upstream-secret")
            );
            assert_eq!(request.body["model"], "gpt-image-2");
            assert_eq!(request.body["prompt"], format!("image edit alias {index}"));
            assert_eq!(request.body["images"][0]["image_url"], IMAGE_DATA_URL);
        }

        let full_url_request = captured
            .last()
            .expect("full URL image edit request captured");
        assert_eq!(
            full_url_request.path_and_query,
            "/v1/images/edits?api-version=test&client_version=0.145.0"
        );
        assert_eq!(
            full_url_request.authorization.as_deref(),
            Some("Bearer full-url-secret")
        );
        assert_eq!(full_url_request.body["model"], "gpt-image-2");
        assert_eq!(full_url_request.body["prompt"], "image edit full URL");
        assert_eq!(
            full_url_request.body["images"][0]["image_url"],
            IMAGE_DATA_URL
        );

        proxy.stop().await.expect("stop test proxy");
        mock_handle.abort();
    }

    #[tokio::test]
    async fn alpha_search_routes_forward_to_canonical_upstream() {
        if !crate::sync_utils::in_isolated_process(
            "proxy::server::tests::alpha_search_routes_forward_to_canonical_upstream",
        ) {
            return;
        }
        let captured = Arc::new(Mutex::new(Vec::<CapturedRequest>::new()));
        let mock_app = Router::new().route(
            "/*path",
            post({
                let captured = captured.clone();
                move |request: axum::extract::Request| {
                    let captured = captured.clone();
                    async move {
                        let (parts, body) = request.into_parts();
                        let body = axum::body::to_bytes(body, 1024 * 1024)
                            .await
                            .expect("read mock request body");
                        captured.lock().await.push(CapturedRequest {
                            path_and_query: parts
                                .uri
                                .path_and_query()
                                .map(|value| value.as_str().to_string())
                                .unwrap_or_else(|| parts.uri.path().to_string()),
                            authorization: parts
                                .headers
                                .get(header::AUTHORIZATION)
                                .and_then(|value| value.to_str().ok())
                                .map(ToString::to_string),
                            body: serde_json::from_slice(&body).expect("parse mock request body"),
                        });

                        if parts.uri.path() == "/other/v1/alpha/search" {
                            return (
                                StatusCode::NOT_FOUND,
                                HeaderMap::new(),
                                r#"{"error":{"message":"Search endpoint unavailable"}}"#,
                            );
                        }

                        let mut headers = HeaderMap::new();
                        headers.insert(
                            header::CONTENT_TYPE,
                            "application/json".parse().expect("content type"),
                        );
                        headers.insert(
                            "x-upstream-request-id",
                            "search-1".parse().expect("request id"),
                        );
                        (
                            StatusCode::ACCEPTED,
                            headers,
                            r#"{"encrypted_output":"ciphertext"}"#,
                        )
                    }
                }
            }),
        );
        let mock_listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .expect("bind mock upstream");
        let mock_addr = mock_listener.local_addr().expect("mock upstream address");
        let mock_handle = tokio::spawn(async move {
            axum::serve(mock_listener, mock_app)
                .await
                .expect("serve mock upstream");
        });

        let db = Arc::new(Database::memory().expect("memory database"));
        let provider = Provider::with_id(
            "alpha-search-upstream".to_string(),
            "Alpha Search Upstream".to_string(),
            json!({
                "base_url": format!("http://{mock_addr}/v1"),
                "auth": {"OPENAI_API_KEY": "upstream-secret"}
            }),
            None,
        );
        db.save_provider(&AppType::Codex, &provider)
            .expect("save test provider");
        db.set_current_provider(&AppType::Codex, &provider.id)
            .expect("select test provider");

        let proxy = ProxyServer::new(
            ProxyConfig {
                listen_port: 0,
                enable_logging: false,
                ..ProxyConfig::default()
            },
            db.clone(),
            None,
        );
        let proxy_info = proxy.start().await.expect("start test proxy");
        let client = reqwest::Client::new();
        let aliases = [
            "/alpha/search",
            "/v1/alpha/search",
            "/v1/v1/alpha/search",
            "/codex/v1/alpha/search",
        ];

        for (index, path) in aliases.iter().enumerate() {
            let response = client
                .post(format!(
                    "http://127.0.0.1:{}{}?client_version=0.144.6",
                    proxy_info.port, path
                ))
                .header(header::AUTHORIZATION, "Bearer client-secret")
                .json(&json!({
                    "id": format!("search-{index}"),
                    "model": "gpt-5.6-sol",
                    "commands": {"search_query": [{"q": "test"}]}
                }))
                .send()
                .await
                .expect("send alpha search request");

            assert_eq!(response.status(), StatusCode::ACCEPTED, "alias {path}");
            assert_eq!(
                response
                    .headers()
                    .get("x-upstream-request-id")
                    .and_then(|value| value.to_str().ok()),
                Some("search-1"),
                "alias {path}"
            );
            assert_eq!(
                response.text().await.expect("read proxy response"),
                r#"{"encrypted_output":"ciphertext"}"#,
                "alias {path}"
            );
        }

        // Full-URL providers were the known flaw in the original PR: without a
        // sibling-endpoint rewrite, this request would be posted back to
        // `/v1/responses` instead of `/v1/alpha/search`.
        let mut full_url_provider = Provider::with_id(
            "alpha-search-full-url".to_string(),
            "Alpha Search Full URL".to_string(),
            json!({
                "base_url": format!("http://{mock_addr}/v1/responses?api-version=test"),
                "auth": {"OPENAI_API_KEY": "full-url-secret"}
            }),
            None,
        );
        full_url_provider.meta = Some(ProviderMeta {
            is_full_url: Some(true),
            ..ProviderMeta::default()
        });
        db.save_provider(&AppType::Codex, &full_url_provider)
            .expect("save full URL provider");
        db.set_current_provider(&AppType::Codex, &full_url_provider.id)
            .expect("select full URL provider");

        let response = client
            .post(format!(
                "http://127.0.0.1:{}/v1/alpha/search?client_version=0.144.6",
                proxy_info.port
            ))
            .header(header::AUTHORIZATION, "Bearer client-secret")
            .json(&json!({
                "id": "search-full-url",
                "model": "gpt-5.6-sol",
                "commands": {"search_query": [{"q": "full URL"}]}
            }))
            .send()
            .await
            .expect("send full URL alpha search request");
        assert_eq!(response.status(), StatusCode::ACCEPTED);
        assert_eq!(
            response.text().await.expect("read full URL response"),
            r#"{"encrypted_output":"ciphertext"}"#
        );

        use crate::live::engine::DeviceStore;
        use crate::mode::state::{self, Mode};

        for (id, base_path, secret) in [
            ("agentbridge", "/v1", "bridge-secret"),
            ("other", "/other/v1", "other-secret"),
        ] {
            let provider = Provider::with_id(
                id.to_string(),
                id.to_string(),
                json!({
                    "base_url": format!("http://{mock_addr}{base_path}"),
                    "auth": {"OPENAI_API_KEY": secret}
                }),
                None,
            );
            db.save_provider(&AppType::Codex, &provider)
                .expect("save Stack provider");
        }
        state::update(&DeviceStore::for_device(), |live| {
            let codex = live.apps.entry("codex".to_string()).or_default();
            codex.mode = Some(Mode::Proxy);
            codex.proxy_route = Some(provider.id.clone());
            codex.stack.enabled = true;
            for id in ["agentbridge", "other"] {
                codex.stack.members.push(id.to_string());
                codex.stack.keys.insert(id.to_string(), id.to_string());
            }
        })
        .expect("enable test Stack");

        let stack_cases = [
            (
                "ccs-agentbridge/gpt-6.2-sol",
                "gpt-6.2-sol",
                "/v1/alpha/search",
                "bridge-secret",
                StatusCode::ACCEPTED,
            ),
            (
                "ccs-other/other-model",
                "other-model",
                "/other/v1/alpha/search",
                "other-secret",
                StatusCode::NOT_FOUND,
            ),
            (
                "gpt-5.6-sol",
                "gpt-5.6-sol",
                "/v1/alpha/search",
                "upstream-secret",
                StatusCode::ACCEPTED,
            ),
        ];
        for (model, _, _, _, expected_status) in stack_cases {
            let response = client
                .post(format!(
                    "http://127.0.0.1:{}/v1/alpha/search",
                    proxy_info.port
                ))
                .header(header::AUTHORIZATION, "Bearer client-secret")
                .json(&json!({"model": model, "commands": {"search_query": [{"q": "test"}]}}))
                .send()
                .await
                .expect("send Stack alpha search request");
            assert_eq!(response.status(), expected_status, "model {model}");
        }

        proxy.stop().await.expect("stop test proxy");
        mock_handle.abort();

        let captured = captured.lock().await;
        assert_eq!(captured.len(), aliases.len() + 1 + stack_cases.len());
        for (request, (_, model, path, secret, _)) in
            captured[aliases.len() + 1..].iter().zip(stack_cases)
        {
            assert_eq!(request.path_and_query, path);
            assert_eq!(
                request.authorization.as_deref(),
                Some(format!("Bearer {secret}").as_str())
            );
            assert_eq!(request.body["model"], model);
        }
        for (index, request) in captured.iter().take(aliases.len()).enumerate() {
            assert_eq!(
                request.path_and_query,
                "/v1/alpha/search?client_version=0.144.6"
            );
            assert_eq!(
                request.authorization.as_deref(),
                Some("Bearer upstream-secret")
            );
            assert_eq!(request.body["id"], format!("search-{index}"));
            assert_eq!(request.body["model"], "gpt-5.6-sol");
            assert_eq!(request.body["commands"]["search_query"][0]["q"], "test");
        }

        let full_url_request = &captured[aliases.len()];
        assert_eq!(
            full_url_request.path_and_query,
            "/v1/alpha/search?api-version=test&client_version=0.144.6"
        );
        assert_eq!(
            full_url_request.authorization.as_deref(),
            Some("Bearer full-url-secret")
        );
        assert_eq!(full_url_request.body["id"], "search-full-url");
        assert_eq!(
            full_url_request.body["commands"]["search_query"][0]["q"],
            "full URL"
        );
    }

    /// Claude Code Auto Mode 的服务端免费分类器要求网关原样透传请求体 `safeguards`
    /// 与响应体 `safeguard_results`（Issue #7721，文档：
    /// https://code.claude.com/docs/en/auto-mode-classifier-billing）。
    /// 非 Anthropic Messages 格式的转换路径不在此列：字段在转换目标里没有对应物。
    ///
    /// 假 key 一律使用 `<REDACTED>` 占位，不复制真实凭证。
    fn safeguards_test_body() -> Value {
        json!({
            "model": "claude-sonnet-4-5",
            "max_tokens": 64,
            "safeguards": [{"type": "bash", "command": "echo hi"}],
            "messages": [{"role": "user", "content": "hi"}]
        })
    }

    async fn start_mock_anthropic_upstream(
        captured: Arc<Mutex<Vec<CapturedRequest>>>,
        response_content_type: &'static str,
        response_body: &'static str,
    ) -> (SocketAddr, JoinHandle<()>) {
        let mock_app = Router::new().route(
            "/v1/messages",
            post(move |request: axum::extract::Request| {
                let captured = captured.clone();
                async move {
                    let (parts, body) = request.into_parts();
                    let body = axum::body::to_bytes(body, 1024 * 1024)
                        .await
                        .expect("read mock request body");
                    captured.lock().await.push(CapturedRequest {
                        path_and_query: parts
                            .uri
                            .path_and_query()
                            .map(|value| value.as_str().to_string())
                            .unwrap_or_else(|| parts.uri.path().to_string()),
                        authorization: None,
                        body: serde_json::from_slice(&body).unwrap_or(Value::Null),
                    });
                    (
                        StatusCode::OK,
                        [(header::CONTENT_TYPE, response_content_type)],
                        response_body,
                    )
                }
            }),
        );
        let mock_listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .expect("bind mock upstream");
        let mock_addr = mock_listener.local_addr().expect("mock upstream address");
        let mock_handle = tokio::spawn(async move {
            axum::serve(mock_listener, mock_app)
                .await
                .expect("serve mock upstream");
        });
        (mock_addr, mock_handle)
    }

    async fn start_proxy_with_claude_provider(
        base_url: String,
    ) -> (Arc<Database>, u16, ProxyServer) {
        let db = Arc::new(Database::memory().expect("memory database"));
        let provider = Provider::with_id(
            "claude-native".to_string(),
            "claude-native".to_string(),
            json!({
                "base_url": base_url,
                "auth": {"ANTHROPIC_API_KEY": "<REDACTED>"}
            }),
            None,
        );
        db.save_provider(&AppType::Claude, &provider)
            .expect("save claude provider");
        db.set_current_provider(&AppType::Claude, &provider.id)
            .expect("select claude provider");
        let proxy = ProxyServer::new(
            ProxyConfig {
                listen_port: 0,
                ..ProxyConfig::default()
            },
            db.clone(),
            None,
        );
        let proxy_info = proxy.start().await.expect("start test proxy");
        (db, proxy_info.port, proxy)
    }

    /// 非 Anthropic 格式转换会把请求体重建成另一种 wire format，`safeguards`
    /// 在转换目标里没有对应物，不参与本单的透传验收。
    #[tokio::test]
    async fn claude_native_non_streaming_passthrough_keeps_safeguards_fields() {
        let captured = Arc::new(Mutex::new(Vec::<CapturedRequest>::new()));
        let upstream_body = r#"{
            "id": "msg_test",
            "type": "message",
            "role": "assistant",
            "model": "claude-sonnet-4-5",
            "content": [{"type": "text", "text": "ok"}],
            "stop_reason": "end_turn",
            "usage": {"input_tokens": 1, "output_tokens": 1},
            "safeguard_results": [{"type": "bash", "verdict": "allow"}]
        }"#;
        let (mock_addr, mock_handle) =
            start_mock_anthropic_upstream(captured.clone(), "application/json", upstream_body)
                .await;
        let (_db, port, proxy) =
            start_proxy_with_claude_provider(format!("http://{mock_addr}")).await;
        let client = reqwest::Client::new();

        let mut request_body = safeguards_test_body();
        request_body["stream"] = Value::Bool(false);
        let response = client
            .post(format!("http://127.0.0.1:{port}/v1/messages"))
            .json(&request_body)
            .send()
            .await
            .expect("send claude messages request");

        assert_eq!(response.status(), StatusCode::OK);
        let response_body: Value = response.json().await.expect("parse proxy response");
        assert_eq!(
            response_body.get("safeguard_results"),
            Some(&json!([{"type": "bash", "verdict": "allow"}])),
            "响应体必须原样携带 safeguard_results"
        );

        let request = captured
            .lock()
            .await
            .pop()
            .expect("upstream request captured");
        assert_eq!(
            request.body.get("safeguards"),
            request_body.get("safeguards"),
            "上游收到的请求体必须原样携带 safeguards"
        );

        proxy.stop().await.expect("stop test proxy");
        mock_handle.abort();
    }

    #[tokio::test]
    async fn claude_native_streaming_passthrough_keeps_safeguard_results() {
        let captured = Arc::new(Mutex::new(Vec::<CapturedRequest>::new()));
        let upstream_sse = "event: message_start\n\
data: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_test\",\"type\":\"message\",\"role\":\"assistant\",\"model\":\"claude-sonnet-4-5\",\"content\":[],\"usage\":{\"input_tokens\":1,\"output_tokens\":1}},\"safeguard_results\":[{\"type\":\"bash\",\"verdict\":\"allow\"}]}\n\
\n\
event: message_stop\n\
data: {\"type\":\"message_stop\"}\n\
\n";
        let (mock_addr, mock_handle) =
            start_mock_anthropic_upstream(captured.clone(), "text/event-stream", upstream_sse)
                .await;
        let (_db, port, proxy) =
            start_proxy_with_claude_provider(format!("http://{mock_addr}")).await;
        let client = reqwest::Client::new();

        let mut request_body = safeguards_test_body();
        request_body["stream"] = Value::Bool(true);
        let response = client
            .post(format!("http://127.0.0.1:{port}/v1/messages"))
            .json(&request_body)
            .send()
            .await
            .expect("send claude streaming request");

        assert_eq!(response.status(), StatusCode::OK);
        let streamed = response.text().await.expect("read streamed body");
        assert!(
            streamed.contains("safeguard_results"),
            "流式响应必须原样透传 safeguard_results，实际收到: {streamed}"
        );
        assert!(
            streamed.contains("\"verdict\":\"allow\""),
            "safeguard_results 内容不得被改写，实际收到: {streamed}"
        );

        let request = captured
            .lock()
            .await
            .pop()
            .expect("upstream request captured");
        assert_eq!(
            request.body.get("safeguards"),
            request_body.get("safeguards"),
            "上游收到的流式请求体必须原样携带 safeguards"
        );

        proxy.stop().await.expect("stop test proxy");
        mock_handle.abort();
    }

    fn parse_responses_sse_events(raw: &str) -> Vec<Value> {
        raw.split("\n\n")
            .filter_map(|b| {
                let d: Vec<&str> = b.lines().filter_map(|l| l.strip_prefix("data: ")).collect();
                let s = (!d.is_empty()).then(|| d.join("\n"))?;
                (s.trim() != "[DONE]").then(|| serde_json::from_str(&s).unwrap())
            })
            .collect()
    }

    fn mock_gemini_turn_payload(
        stream: bool,
        id: &str,
        thought: &str,
        part: Value,
        (prompt, cached, out, thoughts): (u64, u64, u64, u64),
    ) -> (StatusCode, [(header::HeaderName, &'static str); 1], String) {
        let usage = json!({
            "promptTokenCount": prompt, "cachedContentTokenCount": cached,
            "candidatesTokenCount": out, "thoughtsTokenCount": thoughts,
            "totalTokenCount": prompt + out + thoughts
        });
        let tp = json!({ "thought": true, "text": thought });
        if stream {
            let f1 = json!({ "responseId": id, "modelVersion": "gemini-3-pro", "candidates": [{ "content": { "role": "model", "parts": [tp] } }] });
            let f2 = json!({ "candidates": [{ "content": { "role": "model", "parts": [part] }, "finishReason": "STOP" }] });
            let f3 = json!({ "candidates": [], "usageMetadata": usage });
            let sse = format!("data: {f1}\n\ndata: {f2}\n\ndata: {f3}\n\n");
            let ct = [(header::CONTENT_TYPE, "text/event-stream")];
            return (StatusCode::OK, ct, sse);
        }
        let body = json!({
            "responseId": id, "modelVersion": "gemini-3-pro", "usageMetadata": usage,
            "candidates": [{ "content": { "role": "model", "parts": [tp, part] }, "finishReason": "STOP" }]
        });
        let ct = [(header::CONTENT_TYPE, "application/json")];
        (StatusCode::OK, ct, body.to_string())
    }

    async fn handle_mock_gemini_turn(
        req: axum::extract::Request,
        captured: Arc<Mutex<Vec<Value>>>,
        stream: bool,
    ) -> (StatusCode, [(header::HeaderName, &'static str); 1], String) {
        let explicit_ids = !stream;
        let exp = match stream {
            true => "/v1beta/models/gemini-3-pro:streamGenerateContent?alt=sse",
            false => "/v1beta/models/gemini-3-pro:generateContent",
        };
        let (parts, bytes) = req.into_parts();
        assert_eq!(parts.uri.path_and_query().map(|p| p.as_str()), Some(exp));
        assert_eq!(
            parts.headers["x-goog-api-key"],
            "test-gemini-native-api-key"
        );
        assert!(!parts.headers.contains_key(header::AUTHORIZATION));

        let raw = axum::body::to_bytes(bytes, 1 << 20).await.unwrap();
        let body: Value = serde_json::from_slice(&raw).unwrap();
        let decls = body["tools"][0]["functionDeclarations"].as_array().unwrap();
        assert!(decls.len() <= 5, "unsearched deferred tools leaked");

        let mut guard = captured.lock().await;
        let turn = guard.len();
        guard.push(body.clone());
        drop(guard);

        let call = |name: &str, args: Value, id: &str, sig: &str| {
            let mut fc = json!({ "name": name, "args": args });
            if explicit_ids {
                fc["id"] = json!(id);
            }
            json!({ "functionCall": fc, "thoughtSignature": sig })
        };
        let (id, thought, part, usage) = match turn {
            0 => {
                let q = json!({ "query": "github", "limit": 5 });
                let p = call("tool_search", q, "gem_c1", "sig-t1");
                ("g1", "Searching MCP tools.", p, (12000, 0, 24, 18))
            }
            1 => {
                let mut ns = decls.iter().filter_map(|d| d["name"].as_str());
                let long = ns.find(|n| n.starts_with("mcp__enterprise"));
                let name = long
                    .filter(|_| explicit_ids)
                    .unwrap_or("mcp__github__get_issue");
                let args = json!({ "repo": "farion1231/cc-switch", "number": 10951 });
                let p = call(name, args, "gem_c2", "sig-t2");
                ("g2", "Calling GitHub MCP tool.", p, (12400, 11800, 28, 16))
            }
            _ => {
                let txt = "Issue #10951 is resolved.";
                let p = json!({ "text": txt, "thoughtSignature": "sig-t3" });
                ("g3", "Summarizing #10951.", p, (12900, 12350, 32, 14))
            }
        };
        mock_gemini_turn_payload(stream, id, thought, part, usage)
    }

    fn verify_gemini_multiturn_requests(reqs: &[Value], explicit_ids: bool, mcp_payload: &str) {
        assert_eq!(reqs.len(), 3);
        let (r1, r2, r3) = (&reqs[0], &reqs[1], &reqs[2]);
        let d1 = r1["tools"][0]["functionDeclarations"].as_array().unwrap();
        assert_eq!(d1.len(), 3);
        for d in d1 {
            assert!(!d["name"].as_str().unwrap().starts_with("mcp__"));
        }

        let d2 = r2["tools"][0]["functionDeclarations"].as_array().unwrap();
        assert_eq!(d2.len(), 5);
        for d in d2 {
            let n = d["name"].as_str().unwrap();
            assert!(n.len() <= 64 && !n.contains("unsearched_"), "bad decl: {n}");
        }
        let find_d = |p: &str| -> &Value {
            let mut it = d2.iter();
            it.find(|d| d["name"].as_str().unwrap().starts_with(p))
                .unwrap()
        };
        let short_p = &find_d("mcp__github__get_issue")["parametersJsonSchema"];
        assert_eq!(short_p["additionalProperties"], json!(false));
        assert_eq!(short_p["required"], json!(["repo", "number"]));
        let long_d = find_d("mcp__enterprise");
        assert_eq!(long_d["parameters"]["type"], "object");
        let long_name = long_d["name"].as_str();
        let gem_mcp = long_name
            .filter(|_| explicit_ids)
            .unwrap_or("mcp__github__get_issue");

        assert_eq!(r2["systemInstruction"], r1["systemInstruction"]);
        assert_eq!(r2["contents"][0], r1["contents"][0]);
        assert_eq!(r3["tools"], r2["tools"]);
        assert_eq!(r3["systemInstruction"], r2["systemInstruction"]);
        let c2 = r2["contents"].as_array().unwrap();
        let c3 = r3["contents"].as_array().unwrap();
        assert_eq!(c3[..3], c2[..3]);

        let check_pair = |c: &[Value], idx: usize, name: &str, sig: &str, id: Option<&str>| {
            let mut parts = c[idx]["parts"].as_array().unwrap().iter();
            let fc = parts.find(|p| p.get("functionCall").is_some()).unwrap();
            assert_eq!(fc["functionCall"]["name"], name);
            assert_eq!(fc["thoughtSignature"], sig);
            assert_eq!(fc["functionCall"].get("id").and_then(Value::as_str), id);
            let fr = &c[idx + 1]["parts"][0]["functionResponse"];
            assert_eq!(fr["name"], name);
            assert_eq!(fr.get("id").and_then(Value::as_str), id);
        };
        let (id1, id2) = (
            explicit_ids.then_some("gem_c1"),
            explicit_ids.then_some("gem_c2"),
        );
        check_pair(c2, 1, "tool_search", "sig-t1", id1);
        let t1_res = &c2[2]["parts"][0]["functionResponse"]["response"]["content"];
        assert_eq!(t1_res.as_array().map(Vec::len), Some(2));
        check_pair(c3, 3, gem_mcp, "sig-t2", id2);
        let t2_res = &c3[4]["parts"][0]["functionResponse"]["response"]["content"];
        assert_eq!(t2_res, mcp_payload);
    }

    async fn send_responses_turn(
        client: &reqwest::Client,
        url: &str,
        stream: bool,
        tools: &Value,
        input: Vec<Value>,
    ) -> (Vec<Value>, Value) {
        let body = json!({ "model": "gemini-3-pro", "stream": stream, "instructions": "You are Codex.", "tools": tools, "input": input });
        let mut req = client.post(url).json(&body);
        req = req.header(header::AUTHORIZATION, "Bearer local-tok");
        req = req.header("session_id", "019483b2-7c90-7e11-a245-9f8172635410");
        let resp = req.send().await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        if !stream {
            return (Vec::new(), resp.json().await.unwrap());
        }
        let events = parse_responses_sse_events(&resp.text().await.unwrap());
        for (i, ev) in events.iter().enumerate() {
            assert_eq!(ev["sequence_number"].as_u64(), Some(i as u64));
        }
        let mut it = events.iter();
        let done = it.find(|e| e["type"] == "response.completed").unwrap()["response"].clone();
        (events, done)
    }

    async fn run_codex_gemini_native_tool_search_three_turn_scenario(stream: bool) {
        use crate::codex_config::{codex_single_model_catalog, CodexCatalogToolProfile};
        use crate::proxy::providers::resolve_codex_catalog_tool_profile;
        use crate::proxy::providers::transform_gemini::is_synthesized_tool_call_id;

        let explicit_ids = !stream;
        const LONG_NS: &str = "mcp__enterprise_github_connector_gateway";
        const LONG_TOOL: &str = "fetch_issue_timeline_and_linked_pull_requests";

        let fn_t = |n: &str, p: Value| json!({ "type": "function", "name": n, "parameters": p });
        let ns_g = |ns: &str, t: Value| json!({ "type": "namespace", "name": ns, "tools": [t] });
        let empty = json!({ "type": "object", "properties": {} });
        let props = json!({ "repo": { "type": "string" }, "number": { "type": "integer" } });

        let t_sh = fn_t("shell_command", empty.clone());
        let t_pl = fn_t("update_plan", empty.clone());
        let core_tools = json!([t_sh, t_pl, { "type": "tool_search" }]);
        let strict_p = json!({ "type": "object", "properties": props, "required": ["repo", "number"], "additionalProperties": false });
        let plain_p =
            json!({ "type": "object", "properties": props, "required": ["repo", "number"] });
        let deferred_mcp = [
            ns_g("mcp__github", fn_t("get_issue", strict_p)),
            ns_g(LONG_NS, fn_t(LONG_TOOL, plain_p)),
            ns_g("mcp__slack", fn_t("unsearched_post_message", empty.clone())),
            ns_g("mcp__linear", fn_t("unsearched_list_issues", empty)),
        ];

        let captured = Arc::new(Mutex::new(Vec::<Value>::new()));
        let c_ref = captured.clone();
        let route = post(move |r| handle_mock_gemini_turn(r, c_ref.clone(), stream));
        let mock_app = Router::new().route("/v1beta/models/*m", route);
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .unwrap();
        let mock_addr = listener.local_addr().unwrap();
        let mock_handle =
            tokio::spawn(async move { axum::serve(listener, mock_app).await.unwrap() });

        let db = Arc::new(Database::memory().unwrap());
        let cfg = json!({ "apiFormat": "gemini_native", "base_url": format!("http://{mock_addr}"), "auth": { "OPENAI_API_KEY": "test-gemini-native-api-key" } });
        let provider = Provider::with_id("codex-gem".into(), "Codex Gemini".into(), cfg, None);
        let profile = resolve_codex_catalog_tool_profile(&provider);
        assert_eq!(profile, CodexCatalogToolProfile::GeminiNative);
        let cat = codex_single_model_catalog("gemini-3-pro", "", profile).unwrap();
        assert_eq!(cat["models"][0]["supports_search_tool"], json!(true));
        db.save_provider(&AppType::Codex, &provider).unwrap();
        db.set_current_provider(&AppType::Codex, &provider.id)
            .unwrap();

        let p_cfg = ProxyConfig {
            listen_port: 0,
            ..Default::default()
        };
        let proxy = ProxyServer::new(p_cfg, db, None);
        let port = proxy.start().await.unwrap().port;
        let url = format!("http://127.0.0.1:{port}/v1/responses");
        let client = reqwest::Client::new();
        let item_of = |r: &Value, ty: &str| -> Value {
            let arr = r["output"].as_array().unwrap();
            arr.iter().find(|i| i["type"] == ty).unwrap().clone()
        };
        let ev_delta = |evs: &[Value], ty: &str| -> String {
            let ds = evs.iter().filter(|e| e["type"] == ty);
            ds.filter_map(|e| e["delta"].as_str()).collect()
        };
        let cached = |r: &Value| r["usage"]["input_tokens_details"]["cached_tokens"].as_u64();
        let rs_ty = "response.reasoning_summary_text.delta";
        let txt_ty = "response.output_text.delta";
        let arg_ty = "response.function_call_arguments.delta";

        // Turn 1 (Search): withhold deferred MCP tools; advertise tool_search.
        let user_msg = json!({ "type": "message", "role": "user", "content": [{ "type": "input_text", "text": "Check #10951 via GitHub MCP." }] });
        let t1_in = vec![user_msg.clone()];
        let (t1_ev, t1_resp) = send_responses_turn(&client, &url, stream, &core_tools, t1_in).await;
        if stream {
            assert_eq!(ev_delta(&t1_ev, rs_ty), "Searching MCP tools.");
            assert_eq!(ev_delta(&t1_ev, txt_ty), "");
        }
        let t1_rs = item_of(&t1_resp, "reasoning");
        let sc = item_of(&t1_resp, "tool_search_call");
        assert_eq!(sc["execution"], "client");
        assert_eq!(sc["arguments"], json!({ "query": "github", "limit": 5 }));
        let search_id = sc["call_id"].as_str().unwrap().to_string();
        assert_eq!(is_synthesized_tool_call_id(&search_id), !explicit_ids);

        // Turn 2 (Load & Call): load matching GitHub MCP namespaces; slack/linear stay deferred.
        let q = sc["arguments"]["query"].as_str().unwrap();
        let mcp_it = deferred_mcp.iter().cloned();
        let found: Vec<_> = mcp_it
            .filter(|ns| ns["name"].as_str().unwrap().contains(q))
            .collect();
        assert_eq!(found.len(), 2);
        let s_out = json!({ "type": "tool_search_output", "call_id": search_id, "status": "completed", "execution": "client", "tools": found });
        let t2_in = vec![user_msg.clone(), t1_rs.clone(), sc.clone(), s_out.clone()];
        let (t2_ev, t2_resp) = send_responses_turn(&client, &url, stream, &core_tools, t2_in).await;
        assert_eq!(cached(&t2_resp), Some(11800));
        let (exp_ns, exp_tool) = match explicit_ids {
            true => (LONG_NS, LONG_TOOL),
            false => ("mcp__github", "get_issue"),
        };
        if stream {
            assert_eq!(ev_delta(&t2_ev, rs_ty), "Calling GitHub MCP tool.");
            assert!(ev_delta(&t2_ev, arg_ty).contains("10951"));
            let has_done = t2_ev.iter().any(|e| {
                e["type"] == "response.output_item.done"
                    && e["item"]["namespace"] == exp_ns
                    && e["item"]["name"] == exp_tool
            });
            assert!(has_done);
        }
        let t2_rs = item_of(&t2_resp, "reasoning");
        let mc = item_of(&t2_resp, "function_call");
        assert_eq!(mc["namespace"], exp_ns);
        assert_eq!(mc["name"], exp_tool);
        let mcp_args: Value = serde_json::from_str(mc["arguments"].as_str().unwrap()).unwrap();
        let exp_args = json!({ "repo": "farion1231/cc-switch", "number": 10951 });
        assert_eq!(mcp_args, exp_args);
        let mcp_id = mc["call_id"].as_str().unwrap().to_string();
        assert_ne!(mcp_id, search_id);
        assert_eq!(is_synthesized_tool_call_id(&mcp_id), !explicit_ids);

        // Turn 3 (Invoke Result -> Final Reply): pair functionResponse and return final answer.
        let mcp_res = r#"{"number":10951,"state":"closed"}"#;
        let m_out = json!({ "type": "function_call_output", "call_id": mcp_id, "output": mcp_res });
        let t3_in = vec![user_msg, t1_rs, sc, s_out, t2_rs, mc, m_out];
        let (t3_ev, t3_resp) = send_responses_turn(&client, &url, stream, &core_tools, t3_in).await;
        assert_eq!(cached(&t3_resp), Some(12350));
        let (msg, final_txt) = (item_of(&t3_resp, "message"), "Issue #10951 is resolved.");
        assert_eq!(msg["content"][0]["text"], final_txt);
        if stream {
            assert_eq!(ev_delta(&t3_ev, txt_ty), final_txt);
        }

        verify_gemini_multiturn_requests(&captured.lock().await, explicit_ids, mcp_res);
        proxy.stop().await.unwrap();
        mock_handle.abort();
    }

    /// 端到端回归：Codex → Gemini Native 三轮「搜索 → 加载工具 → 调用」（#10951 / #10955）。
    #[tokio::test]
    async fn codex_gemini_native_tool_search_load_and_invoke_multiturn_roundtrip() {
        run_codex_gemini_native_tool_search_three_turn_scenario(true).await;
        run_codex_gemini_native_tool_search_three_turn_scenario(false).await;
    }
}
