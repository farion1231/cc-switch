//! Short-lived MCP handshakes requested by the MCP page, never by app startup.
use std::{
    collections::HashMap,
    process::Stdio,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::Duration,
};

use crate::sync_utils::MutexExt;
use futures::{future::AbortHandle, future::Abortable, stream, StreamExt};
use process_wrap::tokio::{ChildWrapper, CommandWrap, KillOnDrop};
use rmcp::{
    model::{ClientConfig, Implementation},
    transport::{
        async_rw::AsyncRwTransport,
        common::client_side_sse::{BoxedSseResponse, NeverRetry},
        streamable_http_client::{
            StreamableHttpClient, StreamableHttpClientTransportConfig, StreamableHttpError,
            StreamableHttpPostResponse,
        },
        StreamableHttpClientTransport, Transport,
    },
    RoleClient, ServiceExt,
};
use serde::{Deserialize, Serialize};
use std::pin::Pin;
use std::sync::LazyLock;
use tokio::process::Command;

use crate::app_config::McpServer;

// Package launchers such as npx/uvx may need time to prepare a cold start.
const CHECK_TIMEOUT: Duration = Duration::from_secs(30);
const MAX_CONCURRENT_CHECKS: usize = 3;
// Shared across batches: rows can be tested while another batch is still running.
static CHECK_PERMITS: tokio::sync::Semaphore =
    tokio::sync::Semaphore::const_new(MAX_CONCURRENT_CHECKS);
static BATCHES: LazyLock<std::sync::Mutex<HashMap<String, AbortHandle>>> =
    LazyLock::new(Default::default);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum ConnectivityStatus {
    Connected,
    /// The endpoint answered 401: reachable, but it wants the client's own
    /// (often OAuth) sign-in, which CC Switch neither has nor reads.
    AuthRequired,
    Failed,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectivityResult {
    pub server_id: String,
    pub status: ConnectivityStatus,
}

#[derive(Deserialize)]
struct ConnectionSpec {
    #[serde(rename = "type")]
    transport: Option<String>,
    command: Option<String>,
    #[serde(default)]
    args: Vec<String>,
    #[serde(default)]
    env: HashMap<String, String>,
    cwd: Option<String>,
    url: Option<String>,
    #[serde(default)]
    headers: HashMap<String, String>,
}

pub fn start_checks(
    servers: Vec<McpServer>,
    on_result: impl Fn(ConnectivityResult) -> bool + Send + 'static,
) -> String {
    let id = uuid::Uuid::new_v4().to_string();
    let (abort, registration) = AbortHandle::new_pair();
    BATCHES.lock_recover().insert(id.clone(), abort);
    let batch_id = id.clone();
    tauri::async_runtime::spawn(async move {
        let checks = async move {
            let mut results = stream::iter(servers.into_iter().map(|server| async move {
                // Queueing here keeps the wait out of the per-server CHECK_TIMEOUT.
                let _permit = CHECK_PERMITS.acquire().await;
                ConnectivityResult {
                    server_id: server.id,
                    status: check_server(server.server, CHECK_TIMEOUT).await,
                }
            }))
            .buffer_unordered(MAX_CONCURRENT_CHECKS);
            while let Some(result) = results.next().await {
                if !on_result(result) {
                    break; // The page/channel has gone away; drop queued checks too.
                }
            }
        };
        let _ = Abortable::new(checks, registration).await;
        BATCHES.lock_recover().remove(&batch_id);
    });
    id
}

pub fn cancel_checks(batch_id: &str) {
    if let Some(abort) = BATCHES.lock_recover().remove(batch_id) {
        abort.abort();
    }
}

async fn check_server(value: serde_json::Value, timeout: Duration) -> ConnectivityStatus {
    // Do not return/log transport errors: URLs, headers and process arguments may
    // contain credentials. The UI only needs the coarse status.
    let unauthorized = Arc::new(AtomicBool::new(false));
    match tokio::time::timeout(timeout, connect(value, unauthorized.clone())).await {
        Ok(Ok(())) => ConnectivityStatus::Connected,
        _ if unauthorized.load(Ordering::Relaxed) => ConnectivityStatus::AuthRequired,
        _ => ConnectivityStatus::Failed,
    }
}

async fn connect(
    value: serde_json::Value,
    unauthorized: Arc<AtomicBool>,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let spec: ConnectionSpec = serde_json::from_value(value)?;
    let transport = spec.transport.as_deref().unwrap_or_else(|| {
        if spec.url.is_some() && spec.command.is_none() {
            "http"
        } else {
            "stdio"
        }
    });
    match transport {
        "stdio" => {
            let program = spec
                .command
                .as_deref()
                .filter(|s| !s.trim().is_empty())
                .ok_or("Missing MCP command")?;
            #[cfg(not(windows))]
            let mut command = Command::new(program);
            #[cfg(windows)]
            let mut command = Command::new(resolve_windows_command(program, &spec));
            #[cfg(not(target_os = "windows"))]
            if !spec.env.contains_key("PATH") {
                // GUI launches can inherit only launchd's minimal PATH. The
                // login-shell PATH is resolved once per process, off the executor.
                let login_path =
                    tokio::task::spawn_blocking(crate::commands::cached_login_shell_path)
                        .await
                        .ok()
                        .flatten();
                let inherited = std::env::var("PATH").unwrap_or_default();
                apply_login_shell_path(&mut command, login_path.as_deref(), &inherited);
            }
            // 设置里的全局代理也给检测拉起的服务（npx / uvx 首次运行要下载包）；配置里
            // 自己写了代理的以配置为准，整组不加，免得大小写两套变量指向不同代理。
            let configures_proxy = spec.env.keys().any(|key| {
                ["HTTP_PROXY", "HTTPS_PROXY", "ALL_PROXY"]
                    .iter()
                    .any(|name| key.eq_ignore_ascii_case(name))
            });
            if !configures_proxy {
                if let Some(url) = crate::proxy::http_client::get_current_proxy_url() {
                    let set_by_config = |key: &str| {
                        std::env::var_os(key).is_some()
                            || spec.env.keys().any(|name| name.eq_ignore_ascii_case(key))
                    };
                    command.envs(crate::services::claude_account::login::global_proxy_env(
                        &url,
                        false,
                        set_by_config,
                    ));
                }
            }
            command
                .args(&spec.args)
                .envs(&spec.env)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::null());
            if let Some(cwd) = spec.cwd.as_deref().filter(|s| !s.is_empty()) {
                command.current_dir(cwd);
            }
            let mut command = CommandWrap::from(command);
            command.wrap(KillOnDrop);
            // Kill the entire process tree, including children of npx/uvx.
            #[cfg(unix)]
            command.wrap(process_wrap::tokio::ProcessGroup::leader());
            #[cfg(windows)]
            {
                let mut flags = process_wrap::tokio::CreationFlags(Default::default());
                flags.0 .0 = 0x08000000; // CREATE_NO_WINDOW
                command.wrap(flags).wrap(process_wrap::tokio::JobObject);
            }
            let mut process = ProbeProcess(Some(command.spawn()?));
            let child = process.0.as_mut().unwrap();
            let stdout = child.stdout().take().ok_or("Missing MCP stdout")?;
            let stdin = child.stdin().take().ok_or("Missing MCP stdin")?;
            let result = handshake(AsyncRwTransport::new_client(stdout, stdin)).await;
            drop(process);
            result
        }
        "http" | "sse" => {
            let url = spec.url.as_deref().ok_or("Missing MCP URL")?;
            let mut headers = reqwest::header::HeaderMap::new();
            for (name, value) in &spec.headers {
                headers.insert(
                    reqwest::header::HeaderName::from_bytes(name.as_bytes())?,
                    reqwest::header::HeaderValue::from_str(value)?,
                );
            }
            let client = crate::proxy::http_client::build_for_url(
                reqwest::Client::builder()
                    .default_headers(headers)
                    .connect_timeout(CHECK_TIMEOUT)
                    .timeout(CHECK_TIMEOUT)
                    .redirect(reqwest::redirect::Policy::none()),
                url,
            )?;
            if transport == "sse" {
                legacy_sse_handshake(client, url, unauthorized).await
            } else {
                let mut config = StreamableHttpClientTransportConfig::with_uri(url);
                config.retry_config = Arc::new(NeverRetry::default());
                let transport = StreamableHttpClientTransport::with_client(
                    UnauthorizedAwareClient {
                        client,
                        unauthorized,
                    },
                    config,
                );
                handshake(transport).await
            }
        }
        _ => Err("Unsupported MCP transport".into()),
    }
}

/// Inject before configured env so a server's explicit PATH always wins.
#[cfg(not(target_os = "windows"))]
fn apply_login_shell_path(command: &mut Command, login_path: Option<&str>, inherited: &str) {
    if let Some(login_path) = login_path {
        command.env(
            "PATH",
            crate::commands::merge_path_segments(login_path, inherited),
        );
    }
}

/// Always terminate the process group/job, even after a successful handshake.
/// A launcher can exit cleanly while its server child is still running.
struct ProbeProcess(Option<Box<dyn ChildWrapper>>);

impl Drop for ProbeProcess {
    fn drop(&mut self) {
        if let Some(mut child) = self.0.take() {
            let _ = child.start_kill();
            tokio::spawn(async move {
                let _ = child.wait().await;
            });
        }
    }
}

async fn handshake<T: Transport<RoleClient> + 'static>(
    transport: T,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let client = ClientConfig::new(
        Default::default(),
        Implementation::new("cc-switch-connectivity", env!("CARGO_PKG_VERSION")),
    );
    // serve performs initialize + notifications/initialized. No tools are called.
    let service = client.serve(transport).await?;
    // A drop guard also closes the transport if the page leaves or we time out.
    let _ = service.cancel().await;
    Ok(())
}

fn is_unauthorized(error: &reqwest::Error) -> bool {
    error.status() == Some(reqwest::StatusCode::UNAUTHORIZED)
}

/// Remembers a 401 so the result can say "sign-in required" instead of
/// "connection failed": the server answered, it just wants the client's login.
#[derive(Clone)]
struct UnauthorizedAwareClient {
    client: reqwest::Client,
    unauthorized: Arc<AtomicBool>,
}

impl UnauthorizedAwareClient {
    fn note<T>(
        &self,
        result: Result<T, StreamableHttpError<reqwest::Error>>,
    ) -> Result<T, StreamableHttpError<reqwest::Error>> {
        if let Err(StreamableHttpError::AuthRequired(_)) = &result {
            self.unauthorized.store(true, Ordering::Relaxed);
        } else if let Err(StreamableHttpError::Client(error)) = &result {
            if is_unauthorized(error) {
                self.unauthorized.store(true, Ordering::Relaxed);
            }
        }
        result
    }
}

impl StreamableHttpClient for UnauthorizedAwareClient {
    type Error = reqwest::Error;

    async fn post_message(
        &self,
        uri: Arc<str>,
        message: rmcp::model::ClientJsonRpcMessage,
        session_id: Option<Arc<str>>,
        auth_header: Option<String>,
        custom_headers: HashMap<http::HeaderName, http::HeaderValue>,
    ) -> Result<StreamableHttpPostResponse, StreamableHttpError<Self::Error>> {
        self.note(
            StreamableHttpClient::post_message(
                &self.client,
                uri,
                message,
                session_id,
                auth_header,
                custom_headers,
            )
            .await,
        )
    }

    async fn delete_session(
        &self,
        uri: Arc<str>,
        session_id: Arc<str>,
        auth_header: Option<String>,
        custom_headers: HashMap<http::HeaderName, http::HeaderValue>,
    ) -> Result<(), StreamableHttpError<Self::Error>> {
        StreamableHttpClient::delete_session(
            &self.client,
            uri,
            session_id,
            auth_header,
            custom_headers,
        )
        .await
    }

    async fn get_stream(
        &self,
        uri: Arc<str>,
        session_id: Option<Arc<str>>,
        last_event_id: Option<String>,
        auth_header: Option<String>,
        custom_headers: HashMap<http::HeaderName, http::HeaderValue>,
    ) -> Result<BoxedSseResponse, StreamableHttpError<Self::Error>> {
        self.note(
            StreamableHttpClient::get_stream(
                &self.client,
                uri,
                session_id,
                last_event_id,
                auth_header,
                custom_headers,
            )
            .await,
        )
    }
}

type ConnectivityError = Box<dyn std::error::Error + Send + Sync>;

#[derive(Debug)]
struct SseEvent {
    event: Option<String>,
    data: String,
}

#[derive(Default)]
struct SseEventParser {
    buffer: Vec<u8>,
    event: Option<String>,
    data: Vec<String>,
}

impl SseEventParser {
    fn feed(&mut self, bytes: &[u8]) {
        self.buffer.extend_from_slice(bytes);
    }

    fn next_event(&mut self) -> Result<Option<SseEvent>, std::str::Utf8Error> {
        loop {
            let Some(line_end) = self.buffer.iter().position(|byte| *byte == b'\n') else {
                return Ok(None);
            };
            let mut line: Vec<u8> = self.buffer.drain(..=line_end).collect();
            line.pop();
            if line.last() == Some(&b'\r') {
                line.pop();
            }
            if line.is_empty() {
                if self.event.is_none() && self.data.is_empty() {
                    continue;
                }
                return Ok(Some(SseEvent {
                    event: self.event.take(),
                    data: std::mem::take(&mut self.data).join("\n"),
                }));
            }
            if line[0] == b':' {
                continue;
            }
            let line = std::str::from_utf8(&line)?;
            let (field, value) = line.split_once(':').unwrap_or((line, ""));
            let value = value.strip_prefix(' ').unwrap_or(value);
            match field {
                "event" => self.event = Some(value.to_string()),
                "data" => self.data.push(value.to_string()),
                _ => {}
            }
        }
    }
}

async fn next_sse_event<S>(
    mut stream: Pin<&mut S>,
    parser: &mut SseEventParser,
) -> Result<SseEvent, ConnectivityError>
where
    S: futures::Stream<Item = Result<bytes::Bytes, reqwest::Error>>,
{
    loop {
        if let Some(event) = parser.next_event()? {
            return Ok(event);
        }
        let chunk = stream
            .next()
            .await
            .ok_or("MCP SSE stream closed before handshake completed")??;
        parser.feed(&chunk);
    }
}

fn note_response_status(response: &reqwest::Response, unauthorized: &AtomicBool) {
    if response.status() == reqwest::StatusCode::UNAUTHORIZED {
        unauthorized.store(true, Ordering::Relaxed);
    }
}

/// Minimal legacy HTTP+SSE handshake retained after rmcp 3 removed its SSE transport.
///
/// The endpoint event may point at a different origin. Validate it against the original
/// URL before issuing any POST so configured credentials never leave their origin.
async fn legacy_sse_handshake(
    client: reqwest::Client,
    url: &str,
    unauthorized: Arc<AtomicBool>,
) -> Result<(), ConnectivityError> {
    use reqwest::header::ACCEPT;

    let base_url = reqwest::Url::parse(url)?;
    let response = client
        .get(base_url.clone())
        .header(ACCEPT, "text/event-stream")
        .send()
        .await?;
    note_response_status(&response, &unauthorized);
    if !response.status().is_success() {
        return Err(format!("MCP SSE endpoint returned HTTP {}", response.status()).into());
    }

    let mut stream = Box::pin(response.bytes_stream());
    let mut parser = SseEventParser::default();
    let endpoint = loop {
        let event = next_sse_event(stream.as_mut(), &mut parser).await?;
        if event.event.as_deref() == Some("endpoint") {
            break base_url.join(event.data.trim())?;
        }
    };
    if endpoint.origin() != base_url.origin() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "Cross-origin MCP message endpoint",
        )
        .into());
    }

    let initialize = serde_json::json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize",
        "params": {
            "protocolVersion": "2025-03-26",
            "capabilities": {},
            "clientInfo": {
                "name": "cc-switch-connectivity",
                "version": env!("CARGO_PKG_VERSION"),
            }
        }
    });
    let response = client
        .post(endpoint.clone())
        .header(ACCEPT, "application/json, text/event-stream")
        .json(&initialize)
        .send()
        .await?;
    note_response_status(&response, &unauthorized);
    if !response.status().is_success() {
        return Err(format!("MCP SSE initialize returned HTTP {}", response.status()).into());
    }
    let _ = response.bytes().await?;

    let initialize_response = loop {
        let event = next_sse_event(stream.as_mut(), &mut parser).await?;
        if event.event.as_deref().unwrap_or("message") != "message" {
            continue;
        }
        let value: serde_json::Value = serde_json::from_str(&event.data)?;
        if value.get("id") == Some(&serde_json::json!(1)) {
            break value;
        }
    };
    if initialize_response.get("error").is_some() || initialize_response.get("result").is_none() {
        return Err("MCP SSE initialize did not return a result".into());
    }

    let notification = serde_json::json!({
        "jsonrpc": "2.0",
        "method": "notifications/initialized",
        "params": {}
    });
    let response = client
        .post(endpoint)
        .header(ACCEPT, "application/json, text/event-stream")
        .json(&notification)
        .send()
        .await?;
    note_response_status(&response, &unauthorized);
    if !response.status().is_success() {
        return Err(format!(
            "MCP SSE initialized notification returned HTTP {}",
            response.status()
        )
        .into());
    }
    // Consume the tiny accepted response so the request is complete before dropping the stream.
    let response = response.error_for_status()?;
    let _ = response.bytes().await?;
    Ok(())
}

#[cfg(windows)]
fn resolve_windows_command(program: &str, spec: &ConnectionSpec) -> std::path::PathBuf {
    use std::path::PathBuf;
    let path = PathBuf::from(program);
    if path.extension().is_some() {
        return path;
    }
    let path_env = spec
        .env
        .iter()
        .find(|(key, _)| key.eq_ignore_ascii_case("PATH"))
        .map(|(_, value)| std::ffi::OsString::from(value))
        .or_else(|| std::env::var_os("PATH"))
        .unwrap_or_default();
    let directories = if path.components().count() > 1 {
        vec![PathBuf::new()]
    } else {
        std::env::split_paths(&path_env).collect()
    };
    for directory in directories {
        for extension in ["exe", "cmd", "bat", "com"] {
            let candidate = directory.join(&path).with_extension(extension);
            if candidate.is_file() {
                return candidate;
            }
        }
    }
    path
}

#[cfg(test)]
mod tests;
