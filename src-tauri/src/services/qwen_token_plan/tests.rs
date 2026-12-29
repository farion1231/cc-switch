use super::*;
use axum::{
    extract::{Query, State},
    http::HeaderMap,
    response::Redirect,
    routing::post as route,
    Form, Json, Router,
};
use std::sync::atomic::{AtomicUsize, Ordering};

mod updates;

const PAGE: &str = "https://account.qianwenai.com/sso/OIDCAuth?app_type=cli&lang=zh&auth_token=example&oauth_callback=https%3A%2F%2Fwww.qianwenai.com%2Foauth%2Fconfirm%3Fauth_token%3Dexample";
const PLAN_HOST: &str = "https://token-plan.maas.qianwenaiapi.com/apps/anthropic";

fn provider(url: &str, key: &str) -> Provider {
    Provider::with_id(
        "example".into(),
        "Plan".into(),
        json!({
            "env":{"ANTHROPIC_BASE_URL": url,"ANTHROPIC_AUTH_TOKEN":key}
        }),
        None,
    )
}

#[test]
fn login_url_and_nested_callback_are_both_restricted() {
    assert!(verification_url(PAGE).is_ok());
    for url in [
        PAGE.replace("https:", "http:"),
        PAGE.replace("account.", "user@account."),
        PAGE.replace(".com/sso", ".com:8080/sso"),
        PAGE.replace(".com/sso", ".com.example.org/sso"),
        PAGE.replace("OIDCAuth", "other"),
        PAGE.replace("www.", "untrusted."),
        PAGE.replace("confirm", "redirect"),
        format!("{PAGE}&oauth_callback=https://example.org"),
        format!("{PAGE}%26redirect%3Dhttps://example.org"),
        format!("{PAGE}#extra"),
    ] {
        assert!(verification_url(&url).is_err());
    }
}

#[test]
fn poll_accepts_both_response_formats_and_fails_closed() {
    for (status, expected) in [
        ("access_denied", DENIED),
        ("expired_token", EXPIRED),
        ("other", INVALID),
        ("complete", INVALID),
    ] {
        assert_eq!(
            parse_poll(&json!({"Data":{"Status":status}})).err(),
            Some(expected)
        );
    }
    assert!(matches!(
        parse_poll(&json!({"status":"slow_down"})),
        Ok(Poll::SlowDown)
    ));
    assert!(matches!(
        parse_poll(&json!({"Data":{"Status":"authorization_pending"}})),
        Ok(Poll::Pending)
    ));
    let mut lower = json!({"status":"complete","credentials":{"access_token":"test-root","expire_time":"2099-01-01T00:00:00Z"}});
    assert!(matches!(parse_poll(&lower), Ok(Poll::Complete(_))));
    lower["Success"] = json!(false);
    assert_eq!(parse_poll(&lower).err(), Some(INVALID));
    lower["Success"] = json!(true);
    lower["credentials"]["expire_time"] = json!("2001-01-01T00:00:00Z");
    assert_eq!(parse_poll(&lower).err(), Some(EXPIRED));
    for bad in ["", "invalid key", "line\nbreak", "****", "[redacted]"] {
        assert!(token(&json!(bad)).is_err());
    }
}

fn envelope(data: Value) -> Value {
    json!({"code":"200", "successResponse":true, "data":{"success":true, "errorCode":"",
        "DataV2":{"ret":["SUCCESS::ok"],"data":{"code":"SUCCESS","success":true,"data":data}}}})
}

fn plan() -> Value {
    json!({"status":"VALID","instanceCode":"mock-account-id","specCode":"essential",
           "commodityCode": SOLO, "startTime":1_600_000_000_000_i64, "endTime":4_000_000_000_000_i64})
}

#[test]
fn checks_all_envelopes_and_period_before_using_quota() {
    for path in [
        "/code",
        "/successResponse",
        "/data/errorCode",
        "/data/success",
        "/data/DataV2/ret/0",
        "/data/DataV2/data/success",
        "/data/DataV2/data/code",
    ] {
        let mut body = envelope(plan());
        *body.pointer_mut(path).unwrap() = json!("bad");
        assert!(unwrap_gateway(body).is_err(), "{path}");
    }
    let now = 1_800_000_000_000;
    assert_eq!(active_plan(&plan(), now), Ok(()));
    for (field, value) in [
        ("status", json!("INVALID")),
        ("instanceCode", json!("")),
        ("specCode", json!("unknown")),
        ("commodityCode", json!("team")),
        ("startTime", json!(now + 1)),
        ("endTime", json!(now)),
    ] {
        let mut p = plan();
        p[field] = value;
        assert!(active_plan(&p, now).is_err());
    }
    assert_eq!(active_plan(&Value::Null, now), Err(NO_PLAN));
}

#[test]
fn returns_only_normalized_percentages_and_reset_timestamps() {
    let usage = json!({
        "per1WeekPercentage":0.5, "per1MonthPercentage":0.912345,
        "per1MonthResetTime":1_893_456_000_000_i64,
        "remainingCredits":42, "totalCredits":9000
    });
    let data = plan_usage(&usage).unwrap().data.unwrap();
    assert_eq!(data.len(), 2);
    assert_eq!(data[0].unit.as_deref(), Some("%"));
    assert_eq!(data[0].total, Some(100.0));
    assert_eq!(data[0].used, Some(50.0));
    assert_eq!(data[0].extra, None);
    assert!(data[1]
        .extra
        .as_deref()
        .unwrap()
        .starts_with("2030-01-01T00:00:00"));
    assert!((data[1].remaining.unwrap() - 8.7655).abs() < 1e-8);
    assert!(plan_usage(&json!({"per1MonthPercentage":1.2})).is_err());
    assert!(plan_usage(&Value::Null).is_err());
}

#[test]
fn payg_is_explicit_and_does_not_change_auto_detection() {
    for url in [
        "https://cn-beijing.maas.qianwenaiapi.com/compatible-mode/v1",
        "https://maas.qianwenaiapi.com/apps/anthropic",
        "https://dashscope.aliyuncs.com/compatible-mode/v1",
    ] {
        assert_eq!(detect_provider_id(url), None);
        assert!(fingerprint(&AppType::Claude, &provider(url, "test")).is_ok());
    }
    for url in [
        "https://token-plan.maas.qianwenaiapi.com.example.org",
        "https://token-plan.maas.qwencloudapi.com",
        "https://example.org",
    ] {
        assert_eq!(
            fingerprint(&AppType::Claude, &provider(url, "test")),
            Err(UNSUPPORTED)
        );
    }
}

#[derive(Default)]
struct Calls {
    device: Mutex<HashMap<String, String>>,
    issued: AtomicUsize,
    requests: AtomicUsize,
    usage: AtomicUsize,
}

type Params = HashMap<String, String>;

async fn init(State(calls): State<Arc<Calls>>, Query(params): Query<Params>) -> Json<Value> {
    assert_eq!(params["code_challenge_method"], "S256");
    assert_eq!(params.len(), 3);
    *calls.device.lock().unwrap() = params;
    Json(
        json!({"Success":true, "Data":{"VerificationUrl":PAGE, "Token":"mock-device","Interval":1,"ExpiresIn":15}}),
    )
}

async fn poll(State(calls): State<Arc<Calls>>, Query(params): Query<Params>) -> Json<Value> {
    let init = calls.device.lock().unwrap();
    assert_eq!(params["client_id"], init["client_id"]);
    assert_eq!(params["token"], "mock-device");
    assert_eq!(
        URL_SAFE_NO_PAD.encode(Sha256::digest(params["code_verifier"].as_bytes())),
        init["code_challenge"]
    );
    Json(
        json!({"Success":true, "Data":{"Status":"complete", "Credentials":{
        "AccessToken":"mock-root","ExpireTime":"2099-01-01T00:00:00Z","User":{"Id":"mock-user"}}}}),
    )
}

async fn issue(
    State(calls): State<Arc<Calls>>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Json<Value> {
    assert_eq!(headers["authorization"], "Bearer mock-root");
    assert_eq!(
        body,
        json!({"action":"GenerateCLIAccessToken","product":"ModelStudioRegional","region":"cn-beijing","version":"2026-02-10","params":{}})
    );
    calls.issued.fetch_add(1, Ordering::SeqCst);
    Json(json!({"successResponse":true,"code":"200","data":{"cliAccessToken":"mock-derived"}}))
}

async fn gateway(
    State(calls): State<Arc<Calls>>,
    Query(query): Query<Params>,
    headers: HeaderMap,
    Form(form): Form<Params>,
) -> Json<Value> {
    assert_eq!(query["action"], "BroadScopeAspnGateway");
    assert_eq!(query["product"], "sfm_bailian");
    assert_eq!(form["region"], "cn-beijing");
    let params: Value = serde_json::from_str(&form["params"]).unwrap();
    assert_eq!(params["Api"], query["api"]);
    assert_eq!(
        params["Data"]["cornerstoneParam"]["consoleSite"],
        "QIANWENAI"
    );
    calls.requests.fetch_add(1, Ordering::SeqCst);
    assert!(matches!(query["api"].as_str(), SUBSCRIPTION | USAGE));
    if headers["authorization"] == "Bearer rejected" {
        return Json(
            json!({"successResponse":true, "code":"200","data":{"success":false,"errorCode":"BailianGateway.Login.NotLogined"}}),
        );
    }
    assert_eq!(headers["authorization"], "Bearer mock-derived");
    Json(envelope(match query["api"].as_str() {
        SUBSCRIPTION => {
            assert_eq!(params["Data"]["commodityCode"], SOLO);
            plan()
        }
        USAGE => {
            calls.usage.fetch_add(1, Ordering::SeqCst);
            json!({"per1MonthPercentage":0.74, "per1MonthResetTime":1_893_456_000_000_i64})
        }
        _ => panic!("Unexpected API"),
    }))
}

#[tokio::test]
async fn device_to_card_isolated_and_cancelable() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let calls = Arc::new(Calls::default());
    let app = Router::new()
        .route("/code", route(init))
        .route("/poll", route(poll))
        .route("/issuer", route(issue))
        .route("/gateway", route(gateway))
        .route(
            "/redirect",
            route(|| async { Redirect::temporary("/issuer") }),
        )
        .route("/large", route(|| async { "x".repeat(MAX_BODY + 1) }))
        .route(
            "/invalid",
            route(|| async { "<html>private-response</html>" }),
        )
        .route("/denied", route(|| async { StatusCode::FORBIDDEN }))
        .route("/expired", route(|| async { StatusCode::UNAUTHORIZED }))
        .with_state(calls.clone());
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let endpoints = Endpoints {
        code: &format!("{base}/code"),
        poll: &format!("{base}/poll"),
        issuer: &format!("{base}/issuer"),
        gateway: &format!("{base}/gateway"),
    };
    for (path, expected) in [
        ("redirect", INVALID),
        ("large", INVALID),
        ("invalid", INVALID),
        ("denied", DENIED),
    ] {
        assert_eq!(
            send(post(&format!("{base}/{path}?token=mock-private")).unwrap()).await,
            Err(expected)
        );
    }
    let cache = super::super::usage_cache::UsageCache::new();
    let sessions = &cache.qwen;
    let p = provider(PLAN_HOST, "inference-key");
    let card = (AppType::Claude, p.id.clone());
    let flow = Uuid::new_v4();
    let revision = sessions.revision(&card);
    let login = async |id| {
        sessions
            .login_at(
                &endpoints,
                &card,
                &p,
                id,
                revision.clone().lock_owned().await,
                |url| url == PAGE,
            )
            .await
    };
    let (cancelled, ()) = tokio::join!(login(flow), async {
        tokio::task::yield_now().await;
        assert!(sessions.remove(&card, Some(flow)));
    });
    assert_eq!(cancelled, Err(CANCELLED));
    login(Uuid::new_v4()).await.unwrap();
    assert!(!sessions.remove(&card, Some(flow)));
    assert!(sessions.connected(&card, &p));
    assert!(!sessions.connected(&(AppType::Codex, p.id.clone()), &p));
    assert!(!sessions.connected(&(AppType::Claude, "other".into()), &p));
    let query = async || {
        sessions
            .query_at(&endpoints, &card, &p, revision.clone().lock_owned().await)
            .await
    };
    let (a, b) = tokio::join!(query(), query());
    assert!(b.unwrap().success);
    assert_eq!(calls.issued.load(Ordering::SeqCst), 1);
    assert_eq!(calls.usage.load(Ordering::SeqCst), 2);
    let serialized = serde_json::to_string(&a.unwrap()).unwrap();
    // Exactly one subscription and one usage read per query, no catalog.
    assert_eq!(calls.requests.load(Ordering::SeqCst), 4);
    assert!(!serialized.contains("Credits") && !serialized.contains("planLabel"));
    assert!(!serialized.contains("mock-") && !serialized.contains("inference-key"));
    let auth = sessions
        .current(&card, &p, None, |s| s.auth.clone().unwrap())
        .unwrap();
    auth.lock().await.console = Some("rejected".into());
    assert!(query().await.unwrap().success);
    assert_eq!(calls.issued.load(Ordering::SeqCst), 2);
    let expired = Endpoints {
        gateway: &format!("{base}/expired"),
        ..endpoints
    };
    assert_eq!(
        sessions
            .query_at(&expired, &card, &p, revision.clone().lock_owned().await)
            .await
            .unwrap_err(),
        SIGN_IN
    );
    assert_eq!(calls.issued.load(Ordering::SeqCst), 3);
    assert!(!sessions.connected(&card, &p));
    login(Uuid::new_v4()).await.unwrap();
    assert!(!sessions.connected(&card, &provider(PLAN_HOST, "rotated")));
    assert!(!sessions.connected(&card, &p));
    login(Uuid::new_v4()).await.unwrap();
    cache.invalidate_all();
    assert!(!sessions.connected(&card, &p));
    server.abort();
}
