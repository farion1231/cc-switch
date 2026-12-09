//! Sending the prepared request upstream over the pooled reqwest client or
//! the header-case-preserving hyper path.

use super::*;

impl RequestForwarder {
    /// Send one prepared request. Streaming requests bound only the wait for
    /// response headers (first-byte timeout); the body is left to the stream
    /// processor's idle timeout.
    #[allow(clippy::too_many_arguments)]
    pub(super) async fn send_upstream(
        &self,
        url: &str,
        target_for_log: &str,
        method: &http::Method,
        headers: http::HeaderMap,
        extensions: &Extensions,
        body_bytes: Vec<u8>,
        request_is_streaming: bool,
        preserve_exact_header_case: bool,
        deadline: Option<tokio::time::Instant>,
    ) -> Result<ProxyResponse, ProxyError> {
        // 确定超时
        let timeout = if self.non_streaming_timeout.is_zero() {
            std::time::Duration::from_secs(600) // 默认 600 秒
        } else {
            self.non_streaming_timeout
        };
        let started = tokio::time::Instant::now();
        if deadline.is_some_and(|at| at <= started) {
            return Err(ProxyError::Timeout(
                "Copilot Auto request deadline elapsed".into(),
            ));
        }
        // 两条传输路径都使用首包超时等待响应头，并受 Copilot Auto 总截止时间约束。
        let effective_deadline = if request_is_streaming {
            let configured = if self.streaming_first_byte_timeout.is_zero() {
                timeout
            } else {
                self.streaming_first_byte_timeout
            };
            let header_deadline = started + configured;
            Some(
                deadline
                    .map(|at| at.min(header_deadline))
                    .unwrap_or(header_deadline),
            )
        } else {
            deadline
        };

        let send_timeout = effective_deadline
            .map(|at| at.saturating_duration_since(started))
            .unwrap_or(timeout);

        // 获取全局代理候选列表（上游是本机地址时直连，不送进代理）。
        let (proxy_clients, configured_client) =
            crate::proxy::http_client::upstream_candidates_for_url(url);
        let upstream_proxy_urls = proxy_clients
            .iter()
            .map(|(proxy_url, _)| proxy_url.as_str())
            .collect::<Vec<_>>();
        // SOCKS5 代理不支持 CONNECT 隧道，需要用 reqwest
        let is_socks_proxy = upstream_proxy_urls
            .iter()
            .any(|url| url.starts_with("socks5"));
        let has_explicit_proxy_candidates = !upstream_proxy_urls.is_empty();

        // 发送请求
        Ok(if is_socks_proxy || !preserve_exact_header_case {
            // OpenAI / Copilot / Codex 类后端不依赖原始 header 大小写；走 reqwest
            // 连接池，避免 raw TCP/TLS path 每次请求都重新握手。SOCKS5 也只能走 reqwest。
            log::debug!(
                "[Forwarder] Using pooled reqwest client (preserve_exact_header_case={preserve_exact_header_case}, socks_proxy={is_socks_proxy})"
            );
            let body = bytes::Bytes::from(body_bytes);
            // 显式代理按配置顺序尝试。未配置显式代理时客户端按「跟随系统代理」构建，而系统代理只在
            // 构建时解析一次：系统代理在运行期退出或换端口后，全局客户端还往旧端口连、
            // 立刻被拒。连接被拒就换一个按当前系统代理状态新建的候选客户端再试一次，重试
            // 成功才替换全局客户端；重试也被拒说明与系统代理无关，别的上游的连接池不受影响。
            // 重试用的是候选客户端时，记下它新建时看到的全局代际，成功后据此判断能否替换全局客户端。
            let mut candidate_generation = None;
            let mut client = configured_client;
            let mut candidate_index = 0usize;
            let response = loop {
                let mut request = client.request(method.clone(), url);
                if request_is_streaming {
                    // reqwest 的 timeout 是整请求超时；流式请求交给 response_processor
                    // 的首包/静默期超时控制，避免长流被总时长误杀。
                    // Only bound waiting for response headers here. Once headers arrive the
                    // stream owns its first-chunk and idle windows; a short total reqwest
                    // timeout would truncate otherwise healthy long completions.
                    request = request.timeout(std::time::Duration::from_secs(24 * 60 * 60));
                } else if deadline.is_some() || !self.non_streaming_timeout.is_zero() {
                    // 有总截止时间时只拿剩余时间，重试不会重新获得完整的 send_timeout
                    let total = deadline.map_or(send_timeout, |at| {
                        at.saturating_duration_since(tokio::time::Instant::now())
                    });
                    request = request.timeout(total);
                }
                for (key, value) in &headers {
                    request = request.header(key, value);
                }
                let header_deadline = if request_is_streaming {
                    Some(effective_deadline.expect("streaming requests have a header deadline"))
                } else {
                    None
                };
                let send = request.body(body.clone()).send();
                let (result, redirected) = crate::proxy::http_client::track_redirects(
                    send_awaiting_headers(send, header_deadline),
                )
                .await;
                match result {
                    Ok(response) => break Ok(response),
                    Err(SendError::FirstByteTimeout) => {
                        break Err(ProxyError::Timeout(format!(
                            "流式响应首包超时: {}s（上游未返回响应头）",
                            send_timeout.as_secs()
                        )));
                    }
                    Err(SendError::Transport(error)) => {
                        let retryable_proxy_failure = error.is_connect() && !redirected;
                        let retry_system_proxy = is_stale_system_proxy_refusal(&error, url);
                        let mapped_error = map_reqwest_send_error(error);
                        if has_explicit_proxy_candidates {
                            if !retryable_proxy_failure {
                                break Err(mapped_error);
                            }
                            candidate_index += 1;
                            let deadline_passed = effective_deadline
                                .is_some_and(|at| at <= tokio::time::Instant::now());
                            if !deadline_passed {
                                if let Some((_, next_client)) = proxy_clients.get(candidate_index) {
                                    client = next_client.clone();
                                    continue;
                                }
                            }
                            break Err(mapped_error);
                        }
                        // 截止时间已过就不再重试，保留原始连接错误
                        let deadline_passed =
                            effective_deadline.is_some_and(|at| at <= tokio::time::Instant::now());
                        let candidate = if candidate_generation.is_none()
                            && !deadline_passed
                            && retry_system_proxy
                        {
                            crate::proxy::http_client::system_proxy_candidate()
                        } else {
                            None
                        };
                        match candidate {
                            Some((fresh, seen_generation)) => {
                                client = fresh;
                                candidate_generation = Some(seen_generation);
                            }
                            None => break Err(mapped_error),
                        }
                    }
                }
            };
            let response = response?;
            if let Some(seen_generation) = candidate_generation {
                crate::proxy::http_client::adopt_system_proxy_candidate(client, seen_generation);
            }
            ProxyResponse::Reqwest(response)
        } else {
            // HTTP 代理或直连：走 hyper raw write（保持 header 大小写）
            // 如果有 HTTP 代理，hyper_client 会用 CONNECT 隧道穿过代理
            let uri: http::Uri = url.parse().map_err(|e| {
                ProxyError::ForwardFailed(format!("Invalid upstream URL ({target_for_log}): {e}"))
            })?;
            let candidates = if has_explicit_proxy_candidates {
                upstream_proxy_urls
                    .iter()
                    .map(|url| Some(*url))
                    .collect::<Vec<_>>()
            } else {
                vec![None]
            };
            let proxy_connect_timeout =
                crate::proxy::http_client::explicit_proxy_connect_timeout(candidates.len());
            let mut candidate_index = 0usize;
            let result = loop {
                let Some(proxy_url) = candidates.get(candidate_index) else {
                    break Err(ProxyError::ForwardFailed(
                        "No proxy candidate available".into(),
                    ));
                };
                let remaining = effective_deadline
                    .map(|deadline| deadline.saturating_duration_since(tokio::time::Instant::now()))
                    .unwrap_or(send_timeout);
                let send = crate::proxy::hyper_client::send_request(
                    uri.clone(),
                    target_for_log,
                    method.clone(),
                    headers.clone(),
                    extensions.clone(),
                    body_bytes.clone(),
                    remaining,
                    *proxy_url,
                    proxy_connect_timeout,
                );
                let result = if let Some(deadline) = effective_deadline {
                    tokio::time::timeout_at(deadline, send).await.map_err(|_| {
                        ProxyError::Timeout("Upstream response header deadline elapsed".into())
                    })?
                } else {
                    send.await
                };
                match result {
                    Ok(response) => break Ok(response),
                    Err(error) => {
                        if is_retryable_proxy_connect_error(&error)
                            && candidate_index + 1 < candidates.len()
                            && effective_deadline.is_none_or(|at| at > tokio::time::Instant::now())
                        {
                            candidate_index += 1;
                        } else {
                            break Err(error);
                        }
                    }
                }
            };
            result?
        })
    }
}

fn is_retryable_proxy_connect_error(error: &ProxyError) -> bool {
    match error {
        ProxyError::Timeout(message) => message == "Upstream proxy connection timed out",
        ProxyError::ForwardFailed(message) => {
            let message = message.to_ascii_lowercase();
            message.contains("proxy tcp connect failed")
                || message.contains("proxy tls handshake failed")
                || message.contains("proxy connect rejected")
        }
        _ => false,
    }
}

/// pooled reqwest 路径一次发送没拿到响应头
enum SendError {
    /// 流式请求在首包截止时间内没等到响应头
    FirstByteTimeout,
    /// 传输失败。保留 reqwest 原始错误，调用方据此判断要不要换客户端重试
    Transport(reqwest::Error),
}

/// 发送请求，只等响应头；响应体交给 response_processor 的首包/静默期超时控制
async fn send_awaiting_headers(
    send: impl std::future::Future<Output = Result<reqwest::Response, reqwest::Error>>,
    header_deadline: Option<tokio::time::Instant>,
) -> Result<reqwest::Response, SendError> {
    let response = match header_deadline {
        Some(deadline) => tokio::time::timeout_at(deadline, send)
            .await
            .map_err(|_| SendError::FirstByteTimeout)?,
        None => send.await,
    };
    response.map_err(SendError::Transport)
}

/// 连接失败是否值得换一个按当前系统代理状态新建的客户端重试
///
/// 系统代理在运行期退出或换端口后，按旧状态构建的客户端往旧端口建连接，会立刻被拒。
/// 其余连不上的原因（超时、DNS、TLS、被防火墙拦截）换个客户端也一样，重试只会把
/// failover 前的等待拖长。本机上游走的是直连客户端，与系统代理无关。
pub(super) fn is_stale_system_proxy_refusal(error: &reqwest::Error, url: &str) -> bool {
    use crate::proxy::error::{classify_reqwest_error, NetworkErrorKind};

    classify_reqwest_error(error) == NetworkErrorKind::Refused
        && !crate::proxy::http_client::is_loopback_url(url)
}

#[cfg(test)]
mod proxy_connect_fallback_tests {
    use super::is_retryable_proxy_connect_error;
    use crate::proxy::ProxyError;

    #[test]
    fn retries_only_errors_from_connecting_to_the_explicit_proxy() {
        for message in [
            "Proxy TCP connect failed: connection refused",
            "Proxy TLS handshake failed: invalid certificate",
            "Proxy CONNECT rejected: HTTP/1.1 403 Forbidden",
        ] {
            assert!(is_retryable_proxy_connect_error(
                &ProxyError::ForwardFailed(message.into())
            ));
        }

        assert!(is_retryable_proxy_connect_error(&ProxyError::Timeout(
            "Upstream proxy connection timed out".into()
        )));

        for error in [
            ProxyError::ForwardFailed("TLS handshake failed with upstream".into()),
            ProxyError::ForwardFailed("Failed to read response body".into()),
            ProxyError::Timeout("upstream request timed out".into()),
            ProxyError::Timeout("流式响应首包超时".into()),
            ProxyError::AuthError("Proxy authentication required".into()),
        ] {
            assert!(!is_retryable_proxy_connect_error(&error));
        }
    }
}
