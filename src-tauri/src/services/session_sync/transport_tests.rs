//! A real HTTP WebDAV fixture exercises the wire format without user credentials.
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use axum::{
    body::Bytes,
    extract::State,
    http::{Method, StatusCode, Uri},
    response::IntoResponse,
    routing::any,
    Router,
};
use base64::Engine;

use super::*;
use crate::services::session_sync::crypto::SessionKey;

type Files = Arc<Mutex<BTreeMap<String, Vec<u8>>>>;

async fn webdav(
    State(files): State<Files>,
    method: Method,
    uri: Uri,
    headers: axum::http::HeaderMap,
    body: Bytes,
) -> axum::response::Response {
    let authentication = format!(
        "Basic {}",
        base64::engine::general_purpose::STANDARD.encode("test:password")
    );
    if headers.get("authorization").and_then(|v| v.to_str().ok()) != Some(&authentication) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let path = uri.path();
    let mut files = files.lock().unwrap();
    match method.as_str() {
        "MKCOL" => StatusCode::CREATED.into_response(),
        "PUT" => {
            if !path.starts_with("/no-conditions/")
                && headers.get("if-none-match").is_some_and(|v| v == "*")
                && files.contains_key(path)
            {
                return StatusCode::PRECONDITION_FAILED.into_response();
            }
            files.insert(path.to_string(), body.to_vec());
            StatusCode::CREATED.into_response()
        }
        "GET" => match files.get(path) {
            Some(bytes) => (StatusCode::OK, bytes.clone()).into_response(),
            None => StatusCode::NOT_FOUND.into_response(),
        },
        "PROPFIND" => {
            let mut xml = String::from("<d:multistatus xmlns:d=\"DAV:\">");
            for name in files.keys().filter(|name| name.starts_with(path)) {
                xml.push_str(&format!("<d:response><d:href>{name}</d:href></d:response>"));
            }
            xml.push_str("</d:multistatus>");
            (StatusCode::MULTI_STATUS, xml).into_response()
        }
        _ => StatusCode::METHOD_NOT_ALLOWED.into_response(),
    }
}

#[tokio::test]
async fn encrypted_revisions_round_trip_and_concurrent_uploads_keep_both_versions() {
    let files = Files::default();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let app = Router::new()
        .fallback(any(webdav))
        .with_state(files.clone());
    let server = tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    let settings = WebDavSyncSettings {
        base_url: format!("http://{address}"),
        username: "test".into(),
        password: "password".into(),
        ..Default::default()
    };
    let first = SessionStorage::new(settings.clone()).unwrap();
    let second = SessionStorage::new(settings).unwrap();
    let (first_salt, second_salt) = tokio::join!(first.salt(), second.salt());
    let salt = first_salt.unwrap();
    assert_eq!(salt, second_salt.unwrap());
    let key = SessionKey::derive("shared integration passphrase", &salt).unwrap();
    first.verify_key(&key).await.unwrap();
    let incorrect = SessionKey::derive("incorrect initial passphrase", &salt).unwrap();
    assert!(second.verify_key(&incorrect).await.is_err());
    let a = b"private revision one";
    let b = b"private revision two";
    let a_id = crate::services::sync_protocol::sha256_hex(a);
    let b_id = crate::services::sync_protocol::sha256_hex(b);
    let (a_result, b_result) = tokio::join!(
        first.put(&a_id, key.seal(a).unwrap()),
        second.put(&b_id, key.seal(b).unwrap())
    );
    a_result.unwrap();
    b_result.unwrap();
    let listed = first.revisions().await.unwrap();
    assert_eq!(listed.len(), 2);
    assert!(listed.contains(&a_id) && listed.contains(&b_id));
    let encrypted = second.get(&a_id).await.unwrap();
    assert!(!encrypted.windows(a.len()).any(|window| window == a));
    assert_eq!(key.open(&encrypted).unwrap(), a);
    let wrong = SessionKey::derive("incorrect integration passphrase", &salt).unwrap();
    assert!(wrong.open(&encrypted).is_err());
    // Retrying an immutable revision cannot replace its existing ciphertext.
    first.put(&a_id, key.seal(b).unwrap()).await.unwrap();
    assert_eq!(first.get(&a_id).await.unwrap(), encrypted);
    assert!(files
        .lock()
        .unwrap()
        .keys()
        .all(|path| path.contains("/sessions-v1/default/")));
    assert!(!files
        .lock()
        .unwrap()
        .keys()
        .any(|path| path.ends_with("db.sql")));
    server.abort();
}

#[tokio::test]
async fn refuses_servers_that_ignore_conditional_puts() {
    let files = Files::default();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let app = Router::new()
        .fallback(any(webdav))
        .with_state(files.clone());
    let server = tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    let storage = SessionStorage::new(WebDavSyncSettings {
        base_url: format!("http://{address}/no-conditions"),
        username: "test".into(),
        password: "password".into(),
        ..Default::default()
    })
    .unwrap();
    assert!(storage
        .salt()
        .await
        .unwrap_err()
        .contains("conditional PUT"));
    assert!(files
        .lock()
        .unwrap()
        .keys()
        .all(|name| name.ends_with("/salt")));
    server.abort();
}
