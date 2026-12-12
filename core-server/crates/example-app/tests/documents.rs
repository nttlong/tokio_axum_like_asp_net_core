mod common;

use axum::body::{Body, to_bytes};
use axum::http::{Request, StatusCode, header};
use common::{TempDir, build_app, test_server};
use serde_json::{Value, json};
use tower::ServiceExt;

const BOUNDARY: &str = "example-boundary-41b7";

fn token(name: &str) -> String {
    match name {
        "writer" => example_app::DEMO_WRITER_TOKEN.to_owned(),
        _ => example_app::DEMO_READER_TOKEN.to_owned(),
    }
}

fn upload_body(file_name: &str, content_type: &str, data: &[u8]) -> Vec<u8> {
    let mut body = format!(
        "--{BOUNDARY}\r\nContent-Disposition: form-data; name=\"metadata\"\r\nContent-Type: application/json\r\n\r\n{{\"title\":\"Plan\",\"tags\":[\"q4\"]}}\r\n--{BOUNDARY}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"{file_name}\"\r\nContent-Type: {content_type}\r\n\r\n"
    )
    .into_bytes();
    body.extend_from_slice(data);
    body.extend_from_slice(format!("\r\n--{BOUNDARY}--\r\n").as_bytes());
    body
}

async fn call(
    router: &axum::Router,
    request: Request<Body>,
) -> (StatusCode, axum::http::HeaderMap, Vec<u8>) {
    let response = router.clone().oneshot(request).await.expect("response");
    let status = response.status();
    let headers = response.headers().clone();
    let body = to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("body");
    (status, headers, body.to_vec())
}

fn upload(token: &str, extra: &[(&str, &str)], body: Vec<u8>) -> Request<Body> {
    let mut request = Request::post("/api/documents")
        .header(header::AUTHORIZATION, format!("Bearer {token}"))
        .header(
            header::CONTENT_TYPE,
            format!("multipart/form-data; boundary={BOUNDARY}"),
        );
    for (name, value) in extra {
        request = request.header(*name, *value);
    }
    request.body(Body::from(body)).expect("request")
}

fn get(uri: &str, token: &str, extra: &[(&str, &str)]) -> Request<Body> {
    let mut request = Request::get(uri).header(header::AUTHORIZATION, format!("Bearer {token}"));
    for (name, value) in extra {
        request = request.header(*name, *value);
    }
    request.body(Body::empty()).expect("request")
}

#[tokio::test]
async fn documents_upload_download_and_enforce_tenant_view_and_privileges() {
    let dir = TempDir::new("documents");
    let app = build_app(test_server(&dir), dir).await;
    let router = app.router.clone();
    let writer = token("writer");
    let reader = token("reader");
    let content: Vec<u8> = (0..10_000u32).map(|i| (i % 97) as u8 + b' ').collect();

    let (status, _, body) = call(
        &router,
        upload(
            &writer,
            &[("x-view-id", "finance")],
            upload_body("../../plan.txt", "text/plain", &content),
        ),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "{}",
        String::from_utf8_lossy(&body)
    );
    let created: Value = serde_json::from_slice(&body).expect("json");
    assert_eq!(created["name"], "plan.txt");
    assert_eq!(created["title"], "Plan");
    assert_eq!(created["size"], 10_000);
    assert_eq!(created["tenant"], "acme");
    assert_eq!(created["uploaded_by"], "carol");

    let (status, _, _) = call(
        &router,
        upload(&reader, &[], upload_body("other.txt", "text/plain", b"x")),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _, _) = call(
        &router,
        upload(
            &writer,
            &[("x-view-id", "hr")],
            upload_body("hr.txt", "text/plain", b"x"),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let (status, _, _) = call(
        &router,
        get("/api/documents/hr.txt", &reader, &[("x-view-id", "hr")]),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _, _) = call(
        &router,
        upload(
            &writer,
            &[("x-tenant-id", "globex")],
            upload_body("t.txt", "text/plain", b"x"),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _, _) = call(
        &router,
        upload(
            &writer,
            &[],
            upload_body("evil.exe", "application/x-msdownload", b"MZ"),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::UNSUPPORTED_MEDIA_TYPE);

    let (status, headers, body) = call(&router, get("/api/documents/plan.txt", &reader, &[])).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body, content);
    assert!(
        headers[header::CONTENT_DISPOSITION]
            .to_str()
            .unwrap()
            .starts_with("attachment; filename=\"plan.txt\"")
    );
    let (status, headers, body) = call(
        &router,
        get(
            "/api/documents/plan.txt",
            &reader,
            &[("range", "bytes=100-199")],
        ),
    )
    .await;
    assert_eq!(status, StatusCode::PARTIAL_CONTENT);
    assert_eq!(body, &content[100..200]);
    assert_eq!(headers[header::CONTENT_RANGE], "bytes 100-199/10000");
    let (status, headers, _) = call(
        &router,
        get("/api/documents/plan.txt/preview", &reader, &[]),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        headers[header::CONTENT_DISPOSITION]
            .to_str()
            .unwrap()
            .starts_with("inline;")
    );
    let (status, _, _) = call(&router, get("/api/documents/missing.txt", &reader, &[])).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _, _) = call(&router, get("/api/documents/plan.txt", "garbage", &[])).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let (status, _, body) = call(&router, get("/api/secure/users/me", &reader, &[])).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        serde_json::from_slice::<Value>(&body).unwrap(),
        json!("dave@acme")
    );
    assert_eq!(app.app.upload_stats(), unvs::web::UploadStats::default());
}
