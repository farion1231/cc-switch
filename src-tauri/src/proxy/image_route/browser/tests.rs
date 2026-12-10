use super::*;
fn token(plan: &str) -> String {
    let claims = json!({"exp":chrono::Utc::now().timestamp()+3600,"https://api.openai.com/auth":{"chatgpt_account_id":"workspace","user_id":"person","chatgpt_plan_type":plan}});
    format!(
        "fixture.{}.fixture",
        URL_SAFE_NO_PAD.encode(claims.to_string())
    )
}
#[test]
fn preserves_real_plan_and_checks_identity() {
    for plan in ["free", "plus", "pro"] {
        let login = image_session(&token(plan), "workspace").unwrap();
        assert_eq!(login["account"]["planType"], plan);
        let html = initialize_page(
            r#"<script id="client-bootstrap" type="application/json">{"extra":1}</script>"#,
            &login,
        )
        .unwrap();
        assert!(html.contains("logged_in"));
        assert!(html.contains("\"extra\":1"));
    }
    assert!(image_session(&token("free"), "other").is_err());
    assert!(initialize_page("<html>changed</html>", &json!({})).is_err());
    let html = initialize_page(
        r#"<script id="client-bootstrap">{}</script>"#,
        &json!({"name":"</script>"}),
    )
    .unwrap();
    assert_eq!(html.matches("</script>").count(), 1);
}
#[tokio::test]
async fn validates_edits_and_does_not_fetch_remote_reference_urls() {
    let data = parse_request("/images/edits", "application/json", json!({"prompt":"bird","background":"transparent","images":[{"image_url":"data:image/png;base64,aW1hZ2U="}]}).to_string().into()).await.unwrap();
    assert!(data.prompt.contains("transparent"));
    assert_eq!(data.files[0].1, b"image");
    for body in [
        json!({"prompt":""}),
        json!({"prompt":"x","n":2}),
        json!({"prompt":"x","images":[{"image_url":"https://private.example/secret"}]}),
        json!({"prompt":"x","mask":"mask"}),
    ] {
        assert!(parse_request(
            "/images/generations",
            "application/json",
            body.to_string().into()
        )
        .await
        .is_err());
    }
    assert!(parse_request(
        "/images/edits",
        "application/json",
        br#"{"prompt":"x"}"#.to_vec()
    )
    .await
    .is_err());
    assert!(!allowed_image("https://chatgpt.com.evil.invalid/image.png"));
}
#[tokio::test]
#[ignore = "requires local Chrome or Edge; uses an isolated fixture, no account or network"]
async fn isolated_browser_generates_and_uploads_references() {
    let html = r#"<!doctype html><script id="client-bootstrap" type="application/json">{}</script><textarea id="prompt-textarea"></textarea><input type="file" multiple accept="image/*"><button data-testid="send-button">Send</button><script>document.querySelector('button').onclick=()=>{const t=document.createElement('div');t.setAttribute('data-message-author-role','assistant');const i=new Image();i.src='data:image/svg+xml,'+encodeURIComponent('<svg xmlns="http://www.w3.org/2000/svg" width="256" height="256"><rect width="256" height="256" fill="blue"/></svg>');t.append(i);document.body.append(t)}</script>"#;
    let result = run(
        &token("free"),
        "workspace",
        "/images/edits",
        "application/json",
        json!({"prompt":"a bird","images":[{"image_url":"data:image/png;base64,aW1hZ2U="}]})
            .to_string()
            .into(),
        Some(html.into()),
    )
    .await;
    assert_eq!(
        result.status,
        StatusCode::OK,
        "{}",
        String::from_utf8_lossy(&result.body)
    );
    assert!(result.submitted);
    let body: Value = serde_json::from_slice(&result.body).unwrap();
    assert!(!body["data"][0]["b64_json"].as_str().unwrap().is_empty());
}

#[tokio::test]
async fn multipart_edit_preserves_reference_bytes_above_default_axum_limit() {
    let bytes = vec![b'x'; 3 * 1024 * 1024];
    let mut raw = b"--fixture\r\nContent-Disposition: form-data; name=\"prompt\"\r\n\r\nedit a bird\r\n--fixture\r\nContent-Disposition: form-data; name=\"image\"; filename=\"ref.png\"\r\nContent-Type: image/png\r\n\r\n".to_vec();
    raw.extend_from_slice(&bytes);
    raw.extend_from_slice(b"\r\n--fixture--\r\n");
    let request = parse_request(
        "/images/edits",
        "multipart/form-data; boundary=fixture",
        raw,
    )
    .await
    .unwrap();
    assert_eq!(request.files[0].1, bytes);
}
