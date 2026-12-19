use super::*;
use crate::database::Database;
use crate::provider::Provider;
use http_body_util::BodyExt;
use std::sync::{Arc, Mutex};

const GEMINI: &str = r#"{"models":[{"name":"gemini-a","displayName":"gemini-a","supportedGenerationMethods":null}],"nextPageToken":null}"#;
const OPENAI: &str = r#"{"object":"list","data":[{"id":"gemini-a"},{"object":"model"}]}"#;
const ERROR: &str = r#"{"error":{"message":"The model '' does not exist"}}"#;

/// 默认那家的上游对一个地址的回答。
#[derive(Clone, Copy)]
enum Answer {
    Plain(u16, &'static str),
    Gzip(&'static str),
    Hang,
}

impl Answer {
    async fn respond(self) -> axum::response::Response {
        match self {
            Answer::Plain(status, body) => {
                (StatusCode::from_u16(status).unwrap(), body).into_response()
            }
            Answer::Gzip(body) => {
                let mut encoder =
                    flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
                std::io::Write::write_all(&mut encoder, body.as_bytes()).unwrap();
                (
                    [(http::header::CONTENT_ENCODING, "gzip")],
                    encoder.finish().unwrap(),
                )
                    .into_response()
            }
            Answer::Hang => std::future::pending().await,
        }
    }
}

/// 取一次列表（成员只有 `ccs-b--m`），返回模型名和上游收到的请求。
async fn list(v1beta: Answer, v1: Answer) -> (Vec<String>, Vec<String>) {
    let _ = rustls::crypto::ring::default_provider().install_default();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = seen.clone();
    let app = axum::Router::new().fallback(move |uri: axum::http::Uri| {
        log.lock().unwrap().push(uri.to_string());
        async move {
            match uri.path() {
                "/v1beta/models" => v1beta.respond().await,
                "/v1/models" => v1.respond().await,
                _ => StatusCode::NOT_FOUND.into_response(),
            }
        }
    });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

    let state = ProxyState::for_test(Arc::new(Database::memory().unwrap()));
    let provider = Provider::with_id(
        "a".into(),
        "A".into(),
        json!({"env": {"GEMINI_API_KEY": "k", "GOOGLE_GEMINI_BASE_URL": format!("http://{addr}")}}),
        None,
    );
    let mut headers = axum::http::HeaderMap::new();
    headers.insert("accept-encoding", "gzip".parse().unwrap());
    // 直接指定默认那家，不用搭聚合模式的设备状态
    let target = crate::mode::stack::StackTarget {
        provider,
        upstream_model: String::new(),
        original_model: String::new(),
    };
    let ctx = RequestContext::new(
        &state,
        &Value::Null,
        &headers,
        AppType::Agy,
        "Antigravity",
        "agy",
        Some(target),
    )
    .await
    .unwrap();
    let response = agy_upstream_model_list_with(
        &state,
        ctx,
        "/v1beta/models?pageSize=1000",
        headers,
        http::Extensions::new(),
        vec![json!({"name": "models/ccs-b--m"})],
    )
    .await
    .unwrap();
    server.abort();

    assert_eq!(response.status(), StatusCode::OK);
    assert!(!response
        .headers()
        .contains_key(http::header::CONTENT_ENCODING));
    let body = response.into_body().collect().await.unwrap().to_bytes();
    let body: Value = serde_json::from_slice(&body).expect("agy gets plain JSON");
    let names = body["models"]
        .as_array()
        .unwrap()
        .iter()
        .map(|model| model["name"].as_str().unwrap().to_string())
        .collect();
    let seen = seen.lock().unwrap().clone();
    (names, seen)
}

const V1BETA: &str = "/v1beta/models?pageSize=1000";

#[tokio::test]
async fn a_gzipped_upstream_list_is_decoded_before_members_are_appended() {
    for answer in [Answer::Plain(200, GEMINI), Answer::Gzip(GEMINI)] {
        let (names, seen) = list(answer, Answer::Plain(200, ERROR)).await;
        assert_eq!(names, ["gemini-a", "models/ccs-b--m"]);
        assert_eq!(seen, [V1BETA]);
    }
}

#[tokio::test]
async fn the_openai_list_is_used_when_the_gemini_one_is_not_available() {
    // 和 agy 直连时一样：404、空列表、读不懂都再问 /v1/models
    for v1beta in [
        Answer::Plain(404, ERROR),
        Answer::Plain(200, r#"{"models":[]}"#),
        Answer::Plain(200, "<html></html>"),
    ] {
        let (names, seen) = list(v1beta, Answer::Gzip(OPENAI)).await;
        assert_eq!(names, ["models/gemini-a", "models/ccs-b--m"]);
        assert_eq!(seen, [V1BETA, "/v1/models"]);
    }
    // /v1beta/models 直接回 OpenAI 的形状也认，不用再问
    let (names, seen) = list(Answer::Plain(200, OPENAI), Answer::Plain(404, ERROR)).await;
    assert_eq!(names, ["models/gemini-a", "models/ccs-b--m"]);
    assert_eq!(seen, [V1BETA]);
}

#[tokio::test]
async fn members_stay_listed_when_the_default_provider_has_no_usable_list() {
    for answer in [
        Answer::Plain(401, ERROR),
        Answer::Plain(502, ERROR),
        Answer::Plain(200, ERROR),
        Answer::Plain(200, "<html></html>"),
    ] {
        let (names, seen) = list(answer, answer).await;
        assert_eq!(names, ["models/ccs-b--m"]);
        assert_eq!(seen, [V1BETA, "/v1/models"]);
    }
}

/// 时钟暂停：空等时自动快进，不真等 10 秒。
#[tokio::test(start_paused = true)]
async fn members_are_returned_before_agy_gives_up_on_a_hanging_upstream() {
    let started = tokio::time::Instant::now();
    let (names, _) = list(Answer::Hang, Answer::Hang).await;
    assert_eq!(names, ["models/ccs-b--m"]);
    assert!(
        started.elapsed() < std::time::Duration::from_secs(15),
        "agy waits 15 seconds in total, took {:?}",
        started.elapsed()
    );
}
