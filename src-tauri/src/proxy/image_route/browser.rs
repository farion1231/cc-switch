//! Isolated official image-page adapter, using the saved account's real identity.
use super::*;
use base64::{
    engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD},
    Engine,
};
use futures::{SinkExt, StreamExt};
use sha2::{Digest, Sha256};
use std::{
    collections::VecDeque,
    path::PathBuf,
    process::Stdio,
    sync::{Mutex, OnceLock},
    time::{Duration, Instant},
};
use tokio::{
    net::TcpStream,
    process::{Child, Command},
};
use tokio_tungstenite::{connect_async, tungstenite::Message, MaybeTlsStream, WebSocketStream};

const PAGE: &str = include_str!("image_page.js");
const IMAGE_LIMIT: usize = 24 * 1024 * 1024;
static SINGLE: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(1);
static RESULTS: OnceLock<Mutex<VecDeque<(String, Instant, PageResult)>>> = OnceLock::new();
#[derive(Clone)]
pub(super) struct PageResult {
    pub status: StatusCode,
    pub body: Bytes,
    pub submitted: bool,
}
fn failure(status: StatusCode, message: &str, submitted: bool) -> PageResult {
    PageResult {
        status,
        submitted,
        body: Bytes::from(
            json!({"error":{"type":"account_image_error","message":message}}).to_string(),
        ),
    }
}

pub(super) async fn generate(
    token: &str,
    workspace: &str,
    route: &str,
    mime: &str,
    raw: &[u8],
    turn: &str,
) -> PageResult {
    let key = (!turn.is_empty() && turn.len() <= 200).then(|| {
        let mut hash = Sha256::new();
        for part in [
            token.as_bytes(),
            workspace.as_bytes(),
            route.as_bytes(),
            raw,
            turn.as_bytes(),
        ] {
            hash.update(part);
            hash.update([0]);
        }
        format!("{:x}", hash.finalize())
    });
    let cache = RESULTS.get_or_init(Mutex::default);
    if let Some(key) = &key {
        let mut entries = cache.lock().unwrap();
        entries.retain(|(_, until, _)| *until > Instant::now());
        if let Some((_, _, result)) = entries.iter().find(|(k, _, _)| k == key) {
            return result.clone();
        }
    }
    let Ok(permit) = SINGLE.try_acquire() else {
        return failure(
            StatusCode::CONFLICT,
            "An image request is already running.",
            false,
        );
    };
    let (token, workspace, route, mime, raw) = (
        token.to_string(),
        workspace.to_string(),
        route.to_string(),
        mime.to_string(),
        raw.to_vec(),
    );
    // Keep an accepted job alive after the local client disconnects. Requests
    // carrying the same turn ID can retrieve its cached result without resubmitting.
    tokio::spawn(async move {
        let _permit = permit;
        let result = run(&token, &workspace, &route, &mime, raw, None).await;
        if let Some(key) = key {
            let mut entries = cache.lock().unwrap();
            entries.push_back((
                key,
                Instant::now() + Duration::from_secs(600),
                result.clone(),
            ));
            while entries.len() > 2 {
                entries.pop_front();
            }
        }
        result
    })
    .await
    .unwrap_or_else(|_| {
        failure(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Image request stopped.",
            true,
        )
    })
}

fn image_session(token: &str, workspace: &str) -> Result<Value, String> {
    let claims = token
        .split('.')
        .nth(1)
        .and_then(|s| URL_SAFE_NO_PAD.decode(s).ok())
        .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
        .ok_or("The image account needs sign-in again.")?;
    let auth = &claims["https://api.openai.com/auth"];
    let profile = &claims["https://api.openai.com/profile"];
    if auth["chatgpt_account_id"] != workspace
        || claims["exp"].as_i64().unwrap_or_default() <= chrono::Utc::now().timestamp()
    {
        return Err("The image account needs sign-in again.".into());
    }
    let user = auth["user_id"]
        .as_str()
        .or(auth["chatgpt_user_id"].as_str())
        .ok_or("The image account identity is unavailable.")?;
    Ok(
        json!({"accessToken":token,"expires":chrono::DateTime::from_timestamp(claims["exp"].as_i64().unwrap(),0).map(|d|d.to_rfc3339()),
        "user":{"id":user,"name":profile["name"],"email":profile["email"]},
        "account":{"id":workspace,"userId":auth["chatgpt_account_user_id"],"planType":auth["chatgpt_plan_type"]}}),
    )
}
fn initialize_page(html: &str, login: &Value) -> Result<String, String> {
    let re = regex::Regex::new(
        r#"(?is)(<script\b[^>]*\bid=["']client-bootstrap["'][^>]*>)(.*?)(</script>)"#,
    )
    .unwrap();
    let caps = re.captures(html).ok_or("The ChatGPT image page changed.")?;
    let mut data: Value =
        serde_json::from_str(&caps[2]).map_err(|_| "The ChatGPT image page changed.")?;
    data["authStatus"] = json!("logged_in");
    data["session"] = login.clone();
    let encoded = data
        .to_string()
        .replace('<', "\\u003c")
        .replace('\u{2028}', "\\u2028")
        .replace('\u{2029}', "\\u2029");
    let whole = caps.get(0).unwrap();
    Ok(format!(
        "{}{}{}{}{}",
        &html[..whole.start()],
        &caps[1],
        encoded,
        &caps[3],
        &html[whole.end()..]
    ))
}

struct ImageRequest {
    prompt: String,
    files: Vec<(String, Vec<u8>)>,
}
async fn parse_request(route: &str, mime: &str, raw: Vec<u8>) -> Result<ImageRequest, String> {
    let mut files = Vec::new();
    let body: Value = if mime.starts_with("multipart/form-data") {
        let boundary = multer::parse_boundary(mime).map_err(|_| "Invalid image edit.")?;
        let stream = futures::stream::once(async { Ok::<_, std::io::Error>(raw) });
        let mut form = multer::Multipart::new(stream, boundary);
        let mut body = serde_json::Map::new();
        while let Some(field) = form.next_field().await.map_err(|_| "Invalid image edit.")? {
            let name = field.name().unwrap_or_default().to_string();
            if field.file_name().is_some() {
                if !matches!(name.as_str(), "image" | "image[]") {
                    return Err("Unsupported image edit field.".into());
                }
                let kind = field
                    .content_type()
                    .map(ToString::to_string)
                    .unwrap_or_default();
                files.push((
                    kind,
                    field
                        .bytes()
                        .await
                        .map_err(|_| "Invalid reference image.")?
                        .to_vec(),
                ));
            } else {
                body.insert(
                    name,
                    json!(field.text().await.map_err(|_| "Invalid image field.")?),
                );
            }
        }
        Value::Object(body)
    } else {
        serde_json::from_slice(&raw).map_err(|_| "Invalid image request.")?
    };
    let prompt = body["prompt"]
        .as_str()
        .filter(|s| !s.trim().is_empty() && s.chars().count() <= 16000)
        .ok_or("Enter an image prompt of at most 16000 characters.")?;
    if body.get("n").is_some_and(|n| n != 1 && n != "1")
        || ["mask", "markup", "frame_count", "svg"]
            .iter()
            .any(|s| body.get(s).is_some())
    {
        return Err(
            "Account images support one image, without masks, markup, animation or SVG controls."
                .into(),
        );
    }
    if let Some(images) = body.get("images") {
        for image in images.as_array().ok_or("Invalid reference images.")? {
            let url = image["image_url"]
                .as_str()
                .ok_or("Use inline reference images.")?;
            let (kind, data) = url
                .strip_prefix("data:")
                .and_then(|s| s.split_once(";base64,"))
                .ok_or("Use inline reference images.")?;
            files.push((
                kind.into(),
                STANDARD
                    .decode(data)
                    .map_err(|_| "Invalid reference image.")?,
            ));
        }
    }
    if files.len() > 5
        || files.iter().any(|(kind, b)| {
            !matches!(
                kind.as_str(),
                "image/png" | "image/jpeg" | "image/webp" | "image/gif"
            ) || b.is_empty()
                || b.len() > IMAGE_LIMIT
        })
    {
        return Err("Use up to five reference images, each no larger than 24 MiB.".into());
    }
    if route
        .split('?')
        .next()
        .unwrap_or_default()
        .ends_with("/edits")
        && files.is_empty()
    {
        return Err("An image edit needs a reference image.".into());
    }
    Ok(ImageRequest { prompt: format!("Generate an image for the following request. Return the generated image.\n\n{prompt}{}", if body["background"] == "transparent" { "\n\nUse a transparent background." } else { "" }), files })
}

fn executable() -> Result<PathBuf, String> {
    let home = dirs::home_dir().unwrap_or_default();
    let mut paths = Vec::new();
    #[cfg(target_os = "macos")]
    for root in [PathBuf::from("/Applications"), home.join("Applications")] {
        for name in ["Google Chrome", "Microsoft Edge", "Chromium"] {
            paths.push(root.join(format!("{name}.app/Contents/MacOS/{name}")));
        }
    }
    #[cfg(target_os = "linux")]
    for name in [
        "google-chrome",
        "chromium",
        "chromium-browser",
        "microsoft-edge",
    ] {
        paths.push(PathBuf::from("/usr/bin").join(name));
    }
    #[cfg(target_os = "windows")]
    for root in [
        std::env::var_os("ProgramFiles").map(PathBuf::from),
        std::env::var_os("ProgramFiles(x86)").map(PathBuf::from),
        std::env::var_os("ProgramW6432").map(PathBuf::from),
        Some(home.join("AppData/Local")),
    ]
    .into_iter()
    .flatten()
    {
        for suffix in [
            "Microsoft/Edge/Application/msedge.exe",
            "Google/Chrome/Application/chrome.exe",
        ] {
            paths.push(root.join(suffix));
        }
    }
    let _ = home;
    paths
        .into_iter()
        .find(|p| p.is_file())
        .ok_or("Install Chrome or Edge to use account image generation.".into())
}

struct Cdp {
    socket: WebSocketStream<MaybeTlsStream<TcpStream>>,
    id: u64,
    session: String,
    html: String,
    login: Value,
    fixture: bool,
}
impl Cdp {
    async fn command(&mut self, method: &str, params: Value) -> Result<Value, String> {
        self.id += 1;
        let id = self.id;
        let mut request = json!({"id":id,"method":method,"params":params});
        if !self.session.is_empty() {
            request["sessionId"] = json!(self.session);
        }
        self.socket
            .send(Message::Text(request.to_string().into()))
            .await
            .map_err(|_| "The image browser stopped.")?;
        while let Some(message) = self.socket.next().await {
            let message = message.map_err(|_| "The image browser stopped.")?;
            let Message::Text(text) = message else {
                continue;
            };
            let value: Value =
                serde_json::from_str(&text).map_err(|_| "Invalid image browser response.")?;
            if value["method"] == "Fetch.requestPaused" {
                let p = &value["params"];
                let url = url::Url::parse(p["request"]["url"].as_str().unwrap_or_default()).ok();
                let path = url
                    .as_ref()
                    .filter(|u| u.origin().ascii_serialization() == "https://chatgpt.com")
                    .map(|u| u.path().trim_end_matches('/'));
                let data = if p["request"]["method"] == "GET" {
                    match path {
                        Some("/images") => Some(("text/html; charset=utf-8", self.html.clone())),
                        Some("/api/auth/session") => {
                            Some(("application/json", self.login.to_string()))
                        }
                        _ => None,
                    }
                } else {
                    None
                };
                let (method, params) = if let Some((kind, data)) = data {
                    (
                        "Fetch.fulfillRequest",
                        json!({"requestId":p["requestId"],"responseCode":200,"responseHeaders":[{"name":"Content-Type","value":kind},{"name":"Cache-Control","value":"no-store"}],"body":STANDARD.encode(data)}),
                    )
                } else if self.fixture {
                    (
                        "Fetch.failRequest",
                        json!({"requestId":p["requestId"],"errorReason":"BlockedByClient"}),
                    )
                } else {
                    ("Fetch.continueRequest", json!({"requestId":p["requestId"]}))
                };
                self.id += 1;
                self.socket.send(Message::Text(json!({"id":self.id,"method":method,"params":params,"sessionId":value["sessionId"]}).to_string().into())).await.map_err(|_| "The image browser stopped.")?;
            } else if value["id"] == id {
                if value.get("error").is_some() {
                    return Err("The image browser rejected an operation.".into());
                }
                return Ok(value["result"].clone());
            }
        }
        Err("The image browser stopped.".into())
    }
    async fn evaluate(&mut self, function: &str, arg: Value) -> Result<Value, String> {
        let tree = self.command("Page.getFrameTree", json!({})).await?;
        let frame = &tree["frameTree"]["frame"];
        if !frame["url"]
            .as_str()
            .is_some_and(|s| s.starts_with("https://chatgpt.com/"))
        {
            return Err("The image account session is unavailable.".into());
        }
        let world = self
            .command(
                "Page.createIsolatedWorld",
                json!({"frameId":frame["id"],"worldName":"cc-switch-images"}),
            )
            .await?;
        let result = self.command("Runtime.evaluate", json!({"expression":format!("{PAGE}\n{function}({arg})"),"contextId":world["executionContextId"],"awaitPromise":true,"returnByValue":true})).await?;
        if result.get("exceptionDetails").is_some() {
            return Err("The image page could not complete an operation.".into());
        }
        Ok(result["result"]["value"].clone())
    }
}

async fn start(directory: &std::path::Path) -> Result<(Child, String), String> {
    let mut command = Command::new(executable()?);
    command
        .args([
            "--headless=new",
            "--disable-gpu",
            "--no-first-run",
            "--no-default-browser-check",
            "--disable-background-networking",
            "--disable-sync",
            "--disable-extensions",
            "--remote-debugging-port=0",
            "--remote-debugging-address=127.0.0.1",
        ])
        .arg(format!("--user-data-dir={}", directory.display()))
        .arg("about:blank")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    if let (Some(proxy), _) = super::super::http_client::upstream_for_url("https://chatgpt.com") {
        command.arg(format!("--proxy-server={proxy}"));
    }
    command.env_remove("__COMPAT_LAYER");
    #[cfg(target_os = "windows")]
    command.creation_flags(0x08000000);
    let mut child = command
        .spawn()
        .map_err(|_| "Could not start the image browser.")?;
    for _ in 0..100 {
        if let Ok(port_file) = tokio::fs::read_to_string(directory.join("DevToolsActivePort")).await
        {
            let mut lines = port_file.lines();
            if let (Some(port), Some(path)) = (
                lines.next().and_then(|s| s.parse::<u16>().ok()),
                lines.next(),
            ) {
                return Ok((child, format!("ws://127.0.0.1:{port}{path}")));
            }
        }
        if child
            .try_wait()
            .map_err(|_| "Image browser stopped.")?
            .is_some()
        {
            return Err("Image browser stopped.".into());
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let _ = child.kill().await;
    Err("The image browser did not start in time.".into())
}

async fn run(
    token: &str,
    workspace: &str,
    route: &str,
    mime: &str,
    raw: Vec<u8>,
    fixture: Option<String>,
) -> PageResult {
    let data = match parse_request(route, mime, raw).await {
        Ok(d) => d,
        Err(e) => return failure(StatusCode::BAD_REQUEST, &e, false),
    };
    let login = match image_session(token, workspace) {
        Ok(v) => v,
        Err(e) => return failure(StatusCode::UNAUTHORIZED, &e, false),
    };
    let html = if let Some(html) = &fixture {
        html.clone()
    } else {
        let result = async {
            let response = super::super::http_client::no_redirect()?
                .get("https://chatgpt.com/images/")
                .timeout(Duration::from_secs(20))
                .send()
                .await
                .map_err(|_| "The image page is unavailable.")?;
            if !response.status().is_success()
                || response
                    .content_length()
                    .is_some_and(|n| n > 4 * 1024 * 1024)
            {
                return Err("The image page is unavailable.".to_string());
            }
            let mut html = Vec::new();
            let mut stream = response.bytes_stream();
            while let Some(bytes) = stream.next().await {
                let bytes = bytes.map_err(|_| "The image page is unavailable.")?;
                if html.len() + bytes.len() > 4 * 1024 * 1024 {
                    return Err("The image page is too large.".into());
                }
                html.extend_from_slice(&bytes);
            }
            String::from_utf8(html).map_err(|_| "The image page is invalid.".into())
        }
        .await;
        match result {
            Ok(html) => html,
            Err(e) => return failure(StatusCode::SERVICE_UNAVAILABLE, &e, false),
        }
    };
    let html = match initialize_page(&html, &login) {
        Ok(html) => html,
        Err(e) => return failure(StatusCode::SERVICE_UNAVAILABLE, &e, false),
    };
    let directory = match tempfile::tempdir() {
        Ok(d) => d,
        Err(_) => {
            return failure(
                StatusCode::INTERNAL_SERVER_ERROR,
                "Could not create an image workspace.",
                false,
            )
        }
    };
    let (mut child, address) = match start(&directory.path().join("profile")).await {
        Ok(p) => p,
        Err(e) => return failure(StatusCode::SERVICE_UNAVAILABLE, &e, false),
    };
    let mut submitted = false;
    let operation = async {
        let (socket, _) = connect_async(&address)
            .await
            .map_err(|_| "Could not connect to the image browser.")?;
        let mut cdp = Cdp {
            socket,
            id: 0,
            session: String::new(),
            html,
            login,
            fixture: fixture.is_some(),
        };
        let target = cdp
            .command("Target.createTarget", json!({"url":"about:blank"}))
            .await?;
        let session = cdp
            .command(
                "Target.attachToTarget",
                json!({"targetId":target["targetId"],"flatten":true}),
            )
            .await?;
        cdp.session = session["sessionId"]
            .as_str()
            .ok_or("Image page could not be opened.")?
            .to_string();
        cdp.command("Page.enable", json!({})).await?;
        cdp.command(
            "Fetch.enable",
            json!({"patterns":[{"urlPattern":"https://chatgpt.com/*","requestStage":"Request"}]}),
        )
        .await?;
        cdp.command(
            "Page.navigate",
            json!({"url":"https://chatgpt.com/images/"}),
        )
        .await?;
        let initial = Instant::now() + Duration::from_secs(30);
        let page = loop {
            let page = cdp.evaluate("inspectImagePage", Value::Null).await?;
            if page["verification"] == true || page["login"] == true {
                return Ok(failure(
                    StatusCode::FORBIDDEN,
                    "The saved account could not authorize image generation.",
                    false,
                ));
            }
            if page["quota"] == true {
                return Ok(failure(
                    StatusCode::TOO_MANY_REQUESTS,
                    "ChatGPT account image quota is exhausted.",
                    false,
                ));
            }
            if page["composer"] == true {
                break page;
            }
            if Instant::now() > initial {
                return Err(String::from("The image page did not become ready."));
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
        };
        let prior: Vec<_> = page["images"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|v| v["url"].as_str().map(str::to_string))
            .collect();
        if !data.files.is_empty() {
            let mut files = Vec::new();
            for (index, (kind, bytes)) in data.files.iter().enumerate() {
                let extension = match kind.as_str() {
                    "image/jpeg" => "jpg",
                    "image/webp" => "webp",
                    "image/gif" => "gif",
                    _ => "png",
                };
                let path = directory
                    .path()
                    .join(format!("reference-{index}.{extension}"));
                tokio::fs::write(&path, bytes)
                    .await
                    .map_err(|_| "Could not prepare reference image.")?;
                files.push(path);
            }
            let document = cdp.command("DOM.getDocument", json!({})).await?;
            let node = cdp.command("DOM.querySelector", json!({"nodeId":document["root"]["nodeId"],"selector":"input[type=file][multiple], input[type=file][accept*=image]"})).await?;
            if node["nodeId"] == 0 {
                return Err(String::from("The image upload control changed."));
            }
            cdp.command(
                "DOM.setFileInputFiles",
                json!({"nodeId":node["nodeId"],"files":files}),
            )
            .await?;
        }
        if cdp.evaluate("focusImageComposer", Value::Null).await? != true {
            return Err(String::from("The image composer changed."));
        }
        cdp.command("Input.insertText", json!({"text":data.prompt}))
            .await?;
        for _ in 0..60 {
            // Mark uncertainty before invoking the click. Never retry a click
            // when the page navigates before its acknowledgement arrives.
            submitted = true;
            if cdp.evaluate("submitImageComposer", Value::Null).await? == true {
                break;
            }
            submitted = false;
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
        if !submitted {
            return Err(String::from("The image request could not be submitted."));
        }
        loop {
            let page = cdp.evaluate("inspectImagePage", Value::Null).await?;
            if page["login"] == true || page["verification"] == true {
                return Err(String::from("Image account authorization changed."));
            }
            if page["quota"] == true {
                return Ok(failure(
                    StatusCode::TOO_MANY_REQUESTS,
                    "ChatGPT account image quota is exhausted.",
                    true,
                ));
            }
            if page["busy"] != true {
                if let Some(url) = page["images"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|v| v["url"].as_str())
                    .find(|url| !prior.iter().any(|s| s == url) && allowed_image(url))
                {
                    let encoded = cdp
                        .evaluate("readGeneratedImage", json!({"url":url,"limit":IMAGE_LIMIT}))
                        .await?;
                    let encoded = encoded
                        .as_str()
                        .filter(|s| !s.is_empty() && s.len() <= IMAGE_LIMIT.div_ceil(3) * 4)
                        .ok_or("Invalid generated image.")?;
                    return Ok(PageResult { status:StatusCode::OK, submitted:true, body:Bytes::from(json!({"created":chrono::Utc::now().timestamp(),"data":[{"b64_json":encoded}],"model":"chatgpt-account"}).to_string()) });
                }
            }
            tokio::time::sleep(Duration::from_millis(1000)).await;
        }
    };
    let result = tokio::time::timeout(Duration::from_secs(600), operation).await;
    let _ = child.kill().await;
    let _ = child.wait().await;
    match result {
        Ok(Ok(result)) => result,
        Ok(Err(message)) => failure(StatusCode::BAD_GATEWAY, &message, submitted),
        Err(_) => failure(
            StatusCode::GATEWAY_TIMEOUT,
            "Image generation timed out.",
            submitted,
        ),
    }
}
fn allowed_image(url: &str) -> bool {
    url.starts_with("blob:https://chatgpt.com/")
        || url.starts_with("data:image/")
        || url::Url::parse(url).ok().is_some_and(|u| {
            u.scheme() == "https"
                && u.host_str()
                    .is_some_and(|h| h == "chatgpt.com" || h.ends_with(".oaiusercontent.com"))
        })
}
#[cfg(test)]
mod tests;
