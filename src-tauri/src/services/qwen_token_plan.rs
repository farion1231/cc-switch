//! Qianwen AI individual Token Plan (Beijing). Protocol reference:
//! @qianwenai/qianwen-cli 1.15.0, auth login and subscription tokenplan status.
//! No browser cookies, inference keys or persisted account credentials.

use super::coding_plan::{
    detect_provider_id, parse_qwen_token_plan_tiers, qwen_access_key_fingerprint,
};
use crate::app_config::AppType;
use crate::provider::{Provider, UsageData, UsageResult};
use crate::proxy::http_client::no_redirect_for_url;
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use chrono::{DateTime, Utc};
use reqwest::{RequestBuilder, StatusCode};
use ring::rand::{SecureRandom, SystemRandom};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock, RwLockReadGuard, RwLockWriteGuard, Weak};
use std::time::Duration;
use tokio::sync::{watch, Mutex as AsyncMutex};
use tokio::time::{sleep, timeout, Instant};
use url::Url;
use uuid::Uuid;

const REGION: &str = "cn-beijing";
const SOLO: &str = "sfm_tokenplansolo_public_cn";
const SUBSCRIPTION: &str = "zeldaHttp.apikeyMgr./tokenplan/personal/api/v2/subscription";
const USAGE: &str = "zeldaHttp.apikeyMgr./tokenplan/personal/api/v2/usage";
const MAX_BODY: usize = 512 * 1024;
const REQUEST_TIMEOUT: Duration = Duration::from_secs(12);
const QUERY_TIMEOUT: Duration = Duration::from_secs(30);

struct Endpoints<'a> {
    code: &'a str,
    poll: &'a str,
    issuer: &'a str,
    gateway: &'a str,
}

const QIANWEN: Endpoints<'static> = Endpoints {
    code: "https://t.qianwenai.com/cli/device/code",
    poll: "https://t.qianwenai.com/cli/device/token",
    issuer: "https://cli.qianwenai.com/data/v2/api.json",
    gateway: "https://cs-data.qianwenai.com/cli/api.json",
};

// Only fixed error keys cross IPC. Device requests have secrets in their URLs,
// so even a reqwest error or redirect must never be logged or returned.
const INVALID: &str = "qwenInvalidResponse";
const NETWORK: &str = "qwenNetwork";
const DENIED: &str = "qwenDenied";
const SIGN_IN: &str = "qwenSignInRequired";
const EXPIRED: &str = "qwenExpired";
const CANCELLED: &str = "qwenCancelled";
const UNSUPPORTED: &str = "qwenUnsupported";
const NO_PLAN: &str = "qwenNoPlan";
const NOT_LOGGED_IN: &str = "qwenConsoleExpired";
type Result<T> = std::result::Result<T, &'static str>;

fn post(url: &str) -> Result<RequestBuilder> {
    Ok(no_redirect_for_url(url)
        .map_err(|_| NETWORK)?
        .post(url)
        .header(
            "User-Agent",
            concat!("CC-Switch/", env!("CARGO_PKG_VERSION")),
        )
        .timeout(REQUEST_TIMEOUT))
}

async fn send(request: RequestBuilder) -> Result<Value> {
    let response = request.send().await.map_err(|_| NETWORK)?;
    match response.status() {
        StatusCode::UNAUTHORIZED => return Err(SIGN_IN),
        StatusCode::FORBIDDEN => return Err(DENIED),
        StatusCode::TOO_MANY_REQUESTS | StatusCode::REQUEST_TIMEOUT => return Err(NETWORK),
        status if status.is_server_error() => return Err(NETWORK),
        status if !status.is_success() => return Err(INVALID),
        _ => {}
    }
    let bytes = bounded_body(response).await?;
    serde_json::from_slice(&bytes).map_err(|_| INVALID)
}

pub(super) async fn bounded_body(mut response: reqwest::Response) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| NETWORK)? {
        if bytes.len() + chunk.len() > MAX_BODY {
            return Err(INVALID);
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

fn token(value: &Value) -> Result<&str> {
    value
        .as_str()
        .filter(|s| {
            !s.is_empty()
                && s.len() <= 16384
                && s.bytes().all(|b| b.is_ascii_graphic())
                && !s.bytes().all(|b| b == b'*')
                && !matches!(
                    s.to_ascii_lowercase().as_str(),
                    "[redacted]" | "<redacted>" | "<omitted>"
                )
        })
        .ok_or(INVALID)
}

fn is_page(url: &Url, host: &str, path: &str) -> bool {
    url.scheme() == "https"
        && url.host_str() == Some(host)
        && url.path() == path
        && url.username().is_empty()
        && url.password().is_none()
        && url.port().is_none()
        && url.fragment().is_none()
}

fn verification_url(raw: &str) -> Result<Url> {
    let url = Url::parse(raw).map_err(|_| INVALID)?;
    if !is_page(&url, "account.qianwenai.com", "/sso/OIDCAuth") {
        return Err(INVALID);
    }
    let mut callback = false;
    let mut auth = false;
    for (key, value) in url.query_pairs() {
        match key.as_ref() {
            "oauth_callback" if !callback => {
                let target = Url::parse(&value).map_err(|_| INVALID)?;
                let mut params = target.query_pairs();
                if !is_page(&target, "www.qianwenai.com", "/oauth/confirm")
                    || !params
                        .next()
                        .is_some_and(|(k, v)| k == "auth_token" && !v.is_empty())
                    || params.next().is_some()
                {
                    return Err(INVALID);
                }
                callback = true;
            }
            "auth_token" if !auth && !value.is_empty() => auth = true,
            "app_type" | "lang" => {}
            _ => return Err(INVALID),
        }
    }
    (callback && auth).then_some(url).ok_or(INVALID)
}

struct Credentials {
    bearer: String,
    expires: DateTime<Utc>,
    console: Option<String>,
}

enum Poll {
    Pending,
    SlowDown,
    Complete(Credentials),
}

fn parse_poll(body: &Value) -> Result<Poll> {
    let status = body
        .pointer("/Data/Status")
        .or_else(|| body.get("status"))
        .and_then(Value::as_str)
        .ok_or(INVALID)?;
    match status.to_ascii_lowercase().as_str() {
        "authorization_pending" => Ok(Poll::Pending),
        "slow_down" => Ok(Poll::SlowDown),
        "access_denied" => Err(DENIED),
        "expired_token" => Err(EXPIRED),
        "complete" if body.get("Success").is_none_or(|ok| ok == true) => {
            let data = &body["Data"]["Credentials"];
            let bearer = data
                .get("AccessToken")
                .unwrap_or(&body["credentials"]["access_token"]);
            let expiry = data
                .get("ExpireTime")
                .unwrap_or(&body["credentials"]["expire_time"]);
            let expires = DateTime::parse_from_rfc3339(expiry.as_str().ok_or(INVALID)?)
                .map_err(|_| INVALID)?
                .with_timezone(&Utc);
            if expires <= Utc::now() {
                return Err(EXPIRED);
            }
            Ok(Poll::Complete(Credentials {
                bearer: token(bearer)?.to_owned(),
                expires,
                console: None,
            }))
        }
        _ => Err(INVALID),
    }
}

impl Endpoints<'_> {
    async fn authorize(&self, open: impl FnOnce(&str) -> bool) -> Result<Credentials> {
        let client = Uuid::new_v4().to_string();
        let mut bytes = [0_u8; 32];
        SystemRandom::new().fill(&mut bytes).map_err(|_| INVALID)?;
        let verifier = URL_SAFE_NO_PAD.encode(bytes);
        let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
        let body = send(post(self.code)?.query(&[
            ("client_id", &*client),
            ("code_challenge", &*challenge),
            ("code_challenge_method", "S256"),
        ]))
        .await?;
        let data = &body["Data"];
        if body["Success"] != true {
            return Err(DENIED);
        }
        let device = token(&data["Token"])?;
        let url = verification_url(data["VerificationUrl"].as_str().ok_or(INVALID)?)?;
        let ttl = data["ExpiresIn"]
            .as_u64()
            .filter(|v| *v > 0)
            .ok_or(INVALID)?
            .min(600);
        let mut interval = data["Interval"]
            .as_u64()
            .filter(|v| (1..=60).contains(v))
            .ok_or(INVALID)?;
        let deadline = Instant::now() + Duration::from_secs(ttl);
        if !open(url.as_str()) {
            return Err("qwenOpenFailed");
        }
        tokio::time::timeout_at(deadline, async {
            let mut transient_failures = 0;
            loop {
                sleep(Duration::from_secs(interval)).await;
                let body = match send(post(self.poll)?.query(&[
                    ("client_id", &*client),
                    ("token", device),
                    ("code_verifier", &*verifier),
                ]))
                .await
                {
                    Err(NETWORK) if transient_failures < 2 => {
                        transient_failures += 1;
                        interval += 5;
                        continue;
                    }
                    other => other?,
                };
                transient_failures = 0;
                match parse_poll(&body)? {
                    Poll::Pending => {}
                    Poll::SlowDown => interval += 5,
                    Poll::Complete(auth) => return Ok(auth),
                }
            }
        })
        .await
        .map_err(|_| EXPIRED)?
    }

    async fn issue(&self, bearer: &str) -> Result<String> {
        let response = send(post(self.issuer)?.bearer_auth(bearer).json(&json!({
            "product": "ModelStudioRegional", "action": "GenerateCLIAccessToken",
            "version": "2026-02-10", "region": REGION, "params": {}
        })))
        .await?;
        if response["code"] != "200" || response["successResponse"] != true {
            return Err(match response["code"].as_str() {
                Some("401") => SIGN_IN,
                Some("403") => DENIED,
                _ => INVALID,
            });
        }
        let derived = token(&response["data"]["cliAccessToken"])?;
        if derived == bearer {
            return Err(INVALID);
        }
        Ok(derived.to_owned())
    }

    async fn gateway(&self, api: &'static str, console: &str) -> Result<Value> {
        if !matches!(api, SUBSCRIPTION | USAGE) {
            return Err(INVALID);
        }
        let mut data = json!({"cornerstoneParam": {
            "protocol":"V2", "console":"ONE_CONSOLE", "productCode":"p_efm",
            "switchUserType":3, "consoleSite":"QIANWENAI"
        }});
        if api == SUBSCRIPTION {
            data["commodityCode"] = json!(SOLO);
        }
        let params = json!({"Api":api,"V":"1.0","Data":data}).to_string();
        let request = post(self.gateway)?
            .query(&[
                ("action", "BroadScopeAspnGateway"),
                ("product", "sfm_bailian"),
                ("api", api),
            ])
            .form(&[("params", &*params), ("region", REGION)]);
        let response = send(request.bearer_auth(console)).await.map_err(|e| {
            if e == SIGN_IN {
                NOT_LOGGED_IN
            } else {
                e
            }
        })?;
        unwrap_gateway(response)
    }

    async fn quota(&self, auth: &mut Credentials) -> Result<UsageResult> {
        loop {
            if auth.expires <= Utc::now() {
                return Err(SIGN_IN);
            }
            let cached = auth.console.is_some();
            if !cached {
                auth.console = Some(self.issue(&auth.bearer).await?);
            }
            let console = auth.console.as_deref().ok_or(INVALID)?;
            let reply = self.fetch_plan(console).await;
            if matches!(reply, Err(NOT_LOGGED_IN)) {
                auth.console = None;
                // As in the CLI, retry only when a previously cached token was rejected.
                if cached {
                    continue;
                }
                return Err(SIGN_IN);
            }
            return reply;
        }
    }

    async fn fetch_plan(&self, console: &str) -> Result<UsageResult> {
        let subscription = self.gateway(SUBSCRIPTION, console).await?;
        active_plan(&subscription, Utc::now().timestamp_millis())?;
        plan_usage(&self.gateway(USAGE, console).await?)
    }
}

fn unwrap_gateway(mut body: Value) -> Result<Value> {
    if body["code"] != "200" || body["successResponse"] != true {
        return Err(INVALID);
    }
    let gateway = &body["data"];
    if gateway["success"] == false && gateway["errorCode"] == "BailianGateway.Login.NotLogined" {
        return Err(NOT_LOGGED_IN);
    }
    if gateway["success"] != true || gateway.get("errorCode").is_some_and(|e| e != "") {
        return Err(DENIED);
    }
    let v2 = &gateway["DataV2"];
    if !v2["ret"]
        .as_array()
        .and_then(|r| r.first())
        .and_then(Value::as_str)
        .is_some_and(|s| s.starts_with("SUCCESS::"))
        || v2["data"]["success"] != true
        || v2["data"]["code"] != "SUCCESS"
    {
        return Err(INVALID);
    }
    Ok(body
        .pointer_mut("/data/DataV2/data/data")
        .map(Value::take)
        .unwrap_or(Value::Null))
}

fn active_plan(subscription: &Value, now: i64) -> Result<()> {
    if subscription.is_null() || subscription["status"] != "VALID" {
        return Err(NO_PLAN);
    }
    if subscription.get("commodityCode").is_some_and(|v| v != SOLO)
        || !subscription["startTime"]
            .as_i64()
            .is_some_and(|start| start > 0 && start <= now)
        || !subscription["endTime"]
            .as_i64()
            .is_some_and(|end| end > now && end <= 253_402_300_799_999)
        || subscription["instanceCode"]
            .as_str()
            .is_none_or(|s| s.trim().is_empty())
    {
        return Err(INVALID);
    }
    match subscription["specCode"].as_str() {
        Some("lite" | "essential" | "standard" | "pro") => Ok(()),
        _ => Err(INVALID),
    }
}

// Match the existing Token Plan percentage rows. The reset is a UTC timestamp,
// and the denominator is always 100 regardless of the subscription tier.
fn plan_usage(usage: &Value) -> Result<UsageResult> {
    let data: Vec<_> = parse_qwen_token_plan_tiers(usage)
        .into_iter()
        .map(|tier| UsageData {
            plan_name: Some(tier.name),
            pace_window: tier.pace_window,
            extra: tier.resets_at,
            total: Some(100.0),
            used: Some(tier.utilization),
            remaining: Some(100.0 - tier.utilization),
            unit: Some("%".to_owned()),
            is_valid: Some(true),
            remaining_kind: None,
            invalid_message: None,
        })
        .collect();
    if data.is_empty() {
        return Err(INVALID);
    }
    Ok(UsageResult {
        success: true,
        data: Some(data),
        error: None,
    })
}

// A login belongs to one saved provider, including its inference endpoint and
// key. The key is only hashed locally, never sent to any account API.
type Card = (AppType, String);
type Fingerprint = [u8; 32];

// Editors serialize through rollback. Native refreshes can already own the
// native/DB lock, so they advance the same counter without waiting on serial.
#[derive(Default)]
struct CardState {
    serial: Arc<AsyncMutex<()>>,
    version: AtomicU64,
}

pub(crate) struct CardGuard {
    _serial: tokio::sync::OwnedMutexGuard<()>,
    card: Arc<CardState>,
    pub(crate) version: u64,
    generation: u64,
}

impl CardGuard {
    fn current(&self, generation: u64) -> bool {
        self.generation == generation && self.version == self.card.version.load(Ordering::Acquire)
    }

    pub(crate) fn advance(&self) {
        self.card.version.fetch_add(1, Ordering::AcqRel);
    }
}

fn fingerprint(app: &AppType, provider: &Provider) -> Result<Fingerprint> {
    let (url, key) = provider.resolve_usage_credentials(app);
    credential_fingerprint(&url, &key)
}

fn credential_fingerprint(url: &str, key: &str) -> Result<Fingerprint> {
    // Explicit selection on a Beijing pay-as-you-go card shows the signed-in
    // account's plan only. Never auto-detect PAYG as a Token Plan endpoint.
    if detect_provider_id(url) != Some("qwen_token_plan")
        && !matches!(
            crate::codex_config::codex_url_host(url).as_str(),
            "maas.qianwenaiapi.com" | "cn-beijing.maas.qianwenaiapi.com" | "dashscope.aliyuncs.com"
        )
    {
        return Err(UNSUPPORTED);
    }
    Ok(Sha256::new()
        .chain_update(url.as_bytes())
        .chain_update([0])
        .chain_update(key.as_bytes())
        .finalize()
        .into())
}

struct Session {
    fingerprint: Fingerprint,
    flow: Uuid,
    // Dropping this sender cancels pending browser polling and in-flight reads.
    cancel: watch::Sender<()>,
    auth: Option<Arc<AsyncMutex<Credentials>>>,
    expires: Option<DateTime<Utc>>,
}

fn qwen_plan(script: &crate::provider::UsageScript, base_url: &str) -> bool {
    script.template_type.as_deref() == Some("token_plan")
        && script
            .coding_plan_provider
            .as_deref()
            .or_else(|| detect_provider_id(base_url))
            == Some("qwen_token_plan")
}

fn manual_credentials(script: &crate::provider::UsageScript) -> Option<(&str, &str)> {
    let ak = script.access_key_id.as_deref().unwrap_or_default().trim();
    let sk = script
        .secret_access_key
        .as_deref()
        .unwrap_or_default()
        .trim();
    // A partial pair fails validation in the signing path, never fall back to a login.
    (!ak.is_empty() || !sk.is_empty()).then_some((ak, sk))
}

pub(crate) fn browser_mode(script: &crate::provider::UsageScript, base_url: &str) -> bool {
    qwen_plan(script, base_url) && manual_credentials(script).is_none()
}

#[derive(Default)]
pub(super) struct ScriptGeneration {
    pub(super) id: u64,
    // Remember only cards invalidated in this database. A new result can
    // reach the webview before the reset event, even after the last reader
    // released the card's weakly registered revision.
    pub(super) resets: HashMap<Card, u64>,
}

// Serialize a card's provider writes with short snapshot reads. Native and
// editor saves take different locks, and OpenCode has no switch lock at all.
// A query keeps the Arc (not the lock) across I/O to detect later invalidation.
#[derive(Default)]
pub(crate) struct Sessions {
    entries: Mutex<HashMap<Card, Session>>,
    revisions: Mutex<HashMap<Card, Weak<CardState>>>,
    // Sample before reading the DB. Only hold a read guard across a short
    // synchronous publication, never while acquiring a card/DB lock or doing I/O.
    generation: RwLock<ScriptGeneration>,
}

#[derive(Clone)]
pub(crate) struct Revision<'a> {
    card: Arc<CardState>,
    sessions: &'a Sessions,
    generation: u64,
}

impl Revision<'_> {
    fn version(&self) -> u64 {
        self.card.version.load(Ordering::Acquire)
    }

    pub(crate) async fn lock_owned(self) -> CardGuard {
        CardGuard {
            _serial: self.card.serial.clone().lock_owned().await,
            version: self.version(),
            card: self.card,
            generation: self.generation,
        }
    }
}

pub(crate) struct Publication<'a> {
    _card: CardGuard,
    pub(super) generation: RwLockReadGuard<'a, ScriptGeneration>,
}

// A draft may start while usage is disabled. Enabling a different auth
// method instead must revoke that draft even if the inference key is unchanged.
#[derive(PartialEq, Eq)]
pub(super) enum Binding {
    Disabled(Fingerprint),
    Browser(Fingerprint),
    Manual(Fingerprint, Fingerprint),
    Other(Fingerprint),
}

// Only signed-in and manual Qwen snapshots are account-specific here.
pub(super) fn usage_binding(app: &AppType, provider: &Provider) -> Option<Binding> {
    let script = provider.meta.as_ref()?.usage_script.as_ref()?;
    if !script.enabled || script.template_type.as_deref() != Some("token_plan") {
        return None;
    }
    binding(app, provider).filter(|b| matches!(b, Binding::Browser(_) | Binding::Manual(..)))
}

fn binding(app: &AppType, provider: &Provider) -> Option<Binding> {
    let (url, key) = provider.resolve_usage_credentials(app);
    let fingerprint = credential_fingerprint(&url, &key).ok()?;
    let script = provider.meta.as_ref().and_then(|m| m.usage_script.as_ref());
    Some(match script.filter(|s| s.enabled) {
        Some(s) if qwen_plan(s, &url) => match manual_credentials(s) {
            Some((ak, sk)) => Binding::Manual(fingerprint, qwen_access_key_fingerprint(ak, sk)),
            None => Binding::Browser(fingerprint),
        },
        Some(_) => Binding::Other(fingerprint),
        None => Binding::Disabled(fingerprint),
    })
}

pub(crate) async fn lock_for_publish(
    revision: Revision<'_>,
    version: u64,
) -> Result<Publication<'_>> {
    let sessions = revision.sessions;
    let card = revision.lock_owned().await;
    let generation = sessions.generation();
    if card.version != version || !card.current(generation.id) {
        return Err(CANCELLED);
    }
    Ok(Publication {
        _card: card,
        generation,
    })
}

// A live write can save and then restore the same row. Defer just that card's
// synchronous DAO callbacks until the editor knows the final outcome. A write
// on a different thread, database or card still reconciles at its own commit.
tokio::task_local! {
    static EDITING: Arc<CardState>;
}

type SavedRow = std::result::Result<Option<Provider>, crate::error::AppError>;

fn observed(cache: &super::UsageCache, card: &Card, state: &Arc<CardState>) -> bool {
    Arc::strong_count(state) > 1
        || cache.qwen.session_fingerprint(card).is_some()
        || cache.with_script(&card.0, &card.1, |_, _| ()).is_some()
}

// Standalone writes (including universal children and native list refreshes)
// already own the DB connection. Never wait for an editor or take another
// connection here. The row readers run only for cards with live usage state.
pub(crate) fn observe_write(
    cache: Arc<super::UsageCache>,
    card: Card,
) -> Option<impl FnOnce(SavedRow, SavedRow)> {
    let state = cache.qwen.revision(&card).card;
    if EDITING
        .try_with(|active| Arc::ptr_eq(active, &state))
        .unwrap_or(false)
        || !observed(&cache, &card, &state)
    {
        return None;
    }
    Some(move |previous, saved| reconcile(&cache, &card, &state, previous, saved))
}

pub(super) fn with_provider_change<T>(
    state: &crate::store::AppState,
    card: Card,
    change: impl FnOnce() -> T,
) -> T {
    let cache = &state.usage_cache;
    let revision = cache.qwen.revision(&card);
    let _serial = futures::executor::block_on(revision.card.serial.lock());
    // No existing session, cached result or in-flight query to reconcile.
    // Keep the lock so a first login still waits for the stable row.
    if !observed(cache, &card, &revision.card) {
        return EDITING.sync_scope(revision.card.clone(), change);
    }
    // Usage reads the saved row, even if a pending live operation still needs
    // recovery. Errors can restore the old row or leave the new one in place.
    let read = || state.db.get_provider_by_id(&card.1, &card.0);
    let previous = read();
    let result = EDITING.sync_scope(revision.card.clone(), change);
    reconcile(cache, &card, &revision.card, previous, read());
    result
}

fn reconcile(
    cache: &super::UsageCache,
    card: &Card,
    state: &CardState,
    previous: SavedRow,
    saved: SavedRow,
) {
    let identity = |p: &Provider| binding(&card.0, p);
    let previous = previous.map(|row| row.as_ref().and_then(identity));
    let Ok(saved) = saved else { return };
    let after = saved.as_ref().and_then(identity);
    let changed = match previous {
        Ok(before) if before == after => false,
        Ok(Some(Binding::Browser(_) | Binding::Manual(..))) => true,
        Ok(_) => {
            matches!(after, Some(Binding::Browser(_) | Binding::Manual(..)))
                || cache.qwen.session_fingerprint(card).is_some()
        }
        // Unreadable rows can still be deleted. Only confirmed absence is conclusive.
        Err(_) => saved.is_none(),
    };
    if changed {
        // Exclude concurrent publication, but supersede only this card.
        let mut generation = cache
            .qwen
            .generation
            .write()
            .unwrap_or_else(|e| e.into_inner());
        state.version.fetch_add(1, Ordering::AcqRel);
        cache.invalidate_script(&card.0, &card.1);
        cache.qwen.invalidate_changed(card, after);
        let sequence = cache.next_script_sequence();
        generation.resets.insert(card.clone(), sequence);
        crate::usage_events::notify_script_invalidated(&card.0, &card.1, generation.id, sequence);
    }
}

impl Sessions {
    fn session_fingerprint(&self, card: &Card) -> Option<Fingerprint> {
        self.entries.lock().ok()?.get(card).map(|s| s.fingerprint)
    }

    // The tray can hold an older or still tentative row. It must neither
    // display a different identity's result nor evict the committed one.
    pub(crate) fn matches_snapshot(&self, app: &AppType, provider: &Provider) -> bool {
        self.session_fingerprint(&(app.clone(), provider.id.clone()))
            .is_none_or(|fp| {
                // A draft login can coexist with a saved manual plan. The tray
                // still checks the full AccessKey binding in with_provider_script.
                matches!(binding(app, provider),
                    Some(Binding::Browser(owner) | Binding::Manual(owner, _)) if owner == fp)
            })
    }

    fn generation(&self) -> RwLockReadGuard<'_, ScriptGeneration> {
        self.generation.read().unwrap_or_else(|e| e.into_inner())
    }

    pub(crate) fn revision(&self, card: &Card) -> Revision<'_> {
        let generation = self.generation().id;
        let mut revisions = self.revisions.lock().unwrap_or_else(|e| e.into_inner());
        revisions.retain(|_, r| r.strong_count() > 0);
        let slot = revisions.entry(card.clone()).or_default();
        let card = slot.upgrade().unwrap_or_else(|| {
            let revision = Arc::new(CardState::default());
            *slot = Arc::downgrade(&revision);
            revision
        });
        Revision {
            card,
            sessions: self,
            generation,
        }
    }

    pub(crate) async fn saved_provider(
        &self,
        db: &crate::database::Database,
        card: &Card,
    ) -> Result<(Provider, CardGuard)> {
        let guard = self.revision(card).lock_owned().await;
        let provider = db
            .get_provider_by_id_uncached(&card.1, &card.0)
            .ok()
            .flatten()
            .ok_or(UNSUPPORTED)?;
        if !guard.current(self.generation().id) {
            return Err(CANCELLED);
        }
        Ok((provider, guard))
    }

    // Keep the card locks: a save may still be in progress. The write guard
    // orders the cache flush and reset event with all script publications.
    pub(super) fn clear(&self) -> RwLockWriteGuard<'_, ScriptGeneration> {
        let mut generation = self.generation.write().unwrap_or_else(|e| e.into_inner());
        generation.id += 1;
        generation.resets.clear();
        self.entries
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
        generation
    }

    pub fn remove(&self, card: &Card, flow: Option<Uuid>) -> bool {
        self.entries.lock().is_ok_and(|mut entries| {
            if entries
                .get(card)
                .is_some_and(|s| flow.is_none_or(|id| id == s.flow))
            {
                entries.remove(card);
                return true;
            }
            false
        })
    }

    fn current<T>(
        &self,
        card: &Card,
        provider: &Provider,
        flow: Option<Uuid>,
        read: impl FnOnce(&Session) -> T,
    ) -> Result<T> {
        let mut entries = self.entries.lock().map_err(|_| INVALID)?;
        let session = entries.get(card).ok_or(SIGN_IN)?;
        // An old response must never compare its snapshot to a newer login.
        if flow.is_some_and(|id| id != session.flow) {
            return Err(CANCELLED);
        }
        if fingerprint(&card.0, provider) != Ok(session.fingerprint)
            || session.expires.is_some_and(|t| t <= Utc::now())
        {
            entries.remove(card);
            return Err(SIGN_IN);
        }
        Ok(read(session))
    }

    fn invalidate_changed(&self, card: &Card, binding: Option<Binding>) {
        if let Ok(mut entries) = self.entries.lock() {
            // Keep a matching draft login when first enabling browser usage.
            if entries
                .get(card)
                .is_some_and(|s| binding != Some(Binding::Browser(s.fingerprint)))
            {
                entries.remove(card);
            }
        }
    }

    pub fn connected(&self, card: &Card, provider: &Provider) -> bool {
        self.current(card, provider, None, |s| s.auth.is_some())
            .unwrap_or(false)
    }

    pub fn connected_flow(&self, card: &Card, provider: &Provider, flow: Uuid) -> bool {
        self.current(card, provider, Some(flow), |s| s.auth.is_some())
            .unwrap_or(false)
    }

    pub async fn login(
        &self,
        card: &Card,
        provider: &Provider,
        flow: Uuid,
        guard: CardGuard,
        open: impl FnOnce(&str) -> bool,
    ) -> Result<()> {
        self.login_at(&QIANWEN, card, provider, flow, guard, open)
            .await
    }

    async fn login_at(
        &self,
        endpoints: &Endpoints<'_>,
        card: &Card,
        provider: &Provider,
        flow: Uuid,
        guard: CardGuard,
        open: impl FnOnce(&str) -> bool,
    ) -> Result<()> {
        let fingerprint = fingerprint(&card.0, provider)?;
        let (cancel, mut rx) = watch::channel(());
        {
            let generation = self.generation();
            if !guard.current(generation.id) {
                return Err(CANCELLED);
            }
            self.entries.lock().map_err(|_| INVALID)?.insert(
                card.clone(),
                Session {
                    flow,
                    fingerprint,
                    cancel,
                    auth: None,
                    expires: None,
                },
            );
            guard.advance();
        }
        drop(guard);
        let auth = tokio::select! {
            biased;
            _ = rx.changed() => return Err(CANCELLED),
            result = endpoints.authorize(open) => result,
        };
        let mut entries = self.entries.lock().map_err(|_| INVALID)?;
        let session = entries
            .get_mut(card)
            .filter(|s| s.flow == flow)
            .ok_or(CANCELLED)?;
        match auth {
            Ok(credentials) => {
                session.expires = Some(credentials.expires);
                session.auth = Some(Arc::new(AsyncMutex::new(credentials)));
                Ok(())
            }
            Err(e) => {
                entries.remove(card);
                Err(e)
            }
        }
    }

    pub async fn query(
        &self,
        card: &Card,
        provider: &Provider,
        guard: CardGuard,
    ) -> Result<UsageResult> {
        self.query_at(&QIANWEN, card, provider, guard).await
    }

    async fn query_at(
        &self,
        endpoints: &Endpoints<'_>,
        card: &Card,
        provider: &Provider,
        guard: CardGuard,
    ) -> Result<UsageResult> {
        let (flow, auth, mut cancel) = self.current(card, provider, None, |s| {
            (s.flow, s.auth.clone(), s.cancel.subscribe())
        })?;
        drop(guard);
        let auth = auth.ok_or(SIGN_IN)?;
        let response = tokio::select! {
            biased;
            _ = cancel.changed() => return Err(CANCELLED),
            result = timeout(QUERY_TIMEOUT, async {
                let mut auth = auth.lock().await;
                endpoints.quota(&mut auth).await
            }) => result.map_err(|_| NETWORK)?,
        };
        if matches!(response, Err(SIGN_IN)) {
            self.remove(card, Some(flow));
        } else {
            self.current(card, provider, Some(flow), |_| ())?;
        }
        response
    }
}

#[cfg(test)]
mod tests;
