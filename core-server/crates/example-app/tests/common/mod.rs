#![allow(dead_code)]

use axum::Router;
use axum::body::{Body, Bytes, to_bytes};
use axum::http::{HeaderMap, Method, Request, StatusCode, header};
use example_app::dto::{SearchUserInput, SearchUserOutput};
use example_app::services::IUserService;
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use tower::ServiceExt;
use unvs::web::prelude::*;
use unvs::web::{Application, Config};

#[derive(Debug, Default)]
pub struct MockUserService {
    calls: AtomicUsize,
}

impl MockUserService {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn calls(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }
}

#[async_trait::async_trait]
impl IUserService for MockUserService {
    async fn search(&self, input: SearchUserInput) -> SearchUserOutput {
        self.calls.fetch_add(1, Ordering::SeqCst);
        SearchUserOutput {
            id: 100,
            name: input.name,
        }
    }
}

pub struct TempDir(PathBuf);

impl TempDir {
    pub fn new(label: &str) -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let unique = format!(
            "example-app-{label}-{}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_nanos())
        );
        let path = std::env::temp_dir().join(unique);
        std::fs::create_dir_all(&path).expect("temp dir");
        Self(path)
    }

    pub fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

pub fn test_config(dir: &TempDir) -> Config {
    example_app::local_config(dir.path()).expect("test config parses")
}

pub fn test_server(dir: &TempDir) -> example_app::AppServer {
    example_app::build_server("127.0.0.1", 0, test_config(dir))
}

pub struct TestApp {
    pub app: Application,
    pub router: Router,
    pub dir: TempDir,
}

impl std::ops::Deref for TestApp {
    type Target = Router;

    fn deref(&self) -> &Router {
        &self.router
    }
}

pub async fn build_app(server: example_app::AppServer, dir: TempDir) -> TestApp {
    let app = server.build().await.expect("application builds");
    let router = app.router();
    TestApp { app, router, dir }
}

pub async fn build_test_router() -> TestApp {
    build_test_router_with_mock(Arc::new(MockUserService::new())).await
}

pub async fn build_test_router_with_mock(mock: Arc<MockUserService>) -> TestApp {
    let dir = TempDir::new("router");
    let mut server = test_server(&dir);
    server.replace(move |b| {
        b.instance::<dyn IUserService>(mock);
    });
    build_app(server, dir).await
}

pub struct TestResponse {
    pub status: StatusCode,
    pub headers: HeaderMap,
    pub body: Bytes,
}

impl TestResponse {
    pub fn content_type(&self) -> &str {
        self.headers
            .get(header::CONTENT_TYPE)
            .map(|v| v.to_str().unwrap())
            .unwrap_or("")
    }

    pub fn json(&self) -> Value {
        serde_json::from_slice(&self.body).unwrap_or_else(|e| {
            panic!(
                "body is not JSON ({e}): {}",
                String::from_utf8_lossy(&self.body)
            )
        })
    }

    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }
}

pub async fn send(app: &Router, request: Request<Body>) -> TestResponse {
    let Ok(response) = app.clone().oneshot(request).await;
    let status = response.status();
    let headers = response.headers().clone();
    let body = to_bytes(response.into_body(), 1 << 20).await.expect("body");
    TestResponse {
        status,
        headers,
        body,
    }
}

pub fn empty(method: Method, uri: &str) -> Request<Body> {
    Request::builder()
        .method(method)
        .uri(uri)
        .body(Body::empty())
        .unwrap()
}

pub fn json(method: Method, uri: &str, body: &str) -> Request<Body> {
    Request::builder()
        .method(method)
        .uri(uri)
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(body.to_owned()))
        .unwrap()
}

const SENSITIVE: &[&str] = &[
    "panicked",
    "backtrace",
    ".rs:",
    "src/",
    "src\\",
    "select ",
    "insert into",
    "password",
    "secret",
    "hunter2",
    "example_app::",
    "unvs::web::",
    "userservice",
    "i64",
    "no registration",
];

pub fn assert_problem(response: &TestResponse, status: StatusCode, problem_type: &str) -> Value {
    assert_eq!(response.status, status, "status; body: {}", response.text());
    assert_eq!(response.content_type(), "application/problem+json");

    let value = response.json();
    let object = value
        .as_object()
        .expect("Problem Details is the top-level JSON object");
    for envelope_key in [
        "error",
        "errors_envelope",
        "data",
        "success",
        "result",
        "problem",
    ] {
        assert!(
            !object.contains_key(envelope_key),
            "unexpected envelope member `{envelope_key}`"
        );
    }

    assert_eq!(value["type"], problem_type);
    assert_eq!(
        value["status"],
        status.as_u16(),
        "status member equals the HTTP status"
    );
    let title = value["title"].as_str().expect("title is a string");
    assert!(!title.is_empty());
    if problem_type == "about:blank" {
        assert_eq!(
            title,
            ProblemDetails::from_status(status).title(),
            "about:blank title is the reason phrase"
        );
    }
    assert!(
        is_uri_reference(problem_type),
        "type `{problem_type}` is a URI reference"
    );
    if let Some(instance) = value.get("instance") {
        assert!(is_uri_reference(instance.as_str().unwrap()));
    }
    if let Some(detail) = value.get("detail") {
        assert!(detail.is_string());
    }

    let parsed: ProblemDetails =
        serde_json::from_value(value.clone()).expect("parses as ProblemDetails");
    assert_eq!(parsed.status(), status);

    let lower = response.text().to_lowercase();
    for needle in SENSITIVE {
        assert!(
            !lower.contains(needle),
            "sensitive `{needle}` leaked: {}",
            response.text()
        );
    }
    value
}

pub fn is_uri_reference(value: &str) -> bool {
    !value.is_empty()
        && !value.chars().any(|c| c.is_whitespace() || c.is_control())
        && (value == "about:blank" || value.starts_with('/') || value.contains("://"))
}
