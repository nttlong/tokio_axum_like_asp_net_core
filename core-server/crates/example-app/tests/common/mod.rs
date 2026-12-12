//! Shared test helpers: mock service, test router, request helpers, Problem Details assertions.
#![allow(dead_code)]

use axum::Router;
use axum::body::{Body, Bytes, to_bytes};
use axum::http::{HeaderMap, Method, Request, StatusCode, header};
use example_app::dto::{SearchUserInput, SearchUserOutput};
use example_app::services::IUserService;
use framework_core::prelude::*;
use serde_json::Value;
use std::sync::atomic::{AtomicUsize, Ordering};
use tower::ServiceExt;

/// Test double for [`IUserService`]: id 100, echoes the name, counts calls.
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

/// Production registrations with the trait-object service replaced by `mock`.
pub fn test_injector(mock: Arc<MockUserService>) -> Injector {
    let mut injector = example_app::production_injector();
    injector.add_instance::<dyn IUserService>(mock);
    injector
}

/// The production router pipeline with test dependencies; no listener.
pub fn build_test_router() -> Router {
    build_test_router_with_mock(Arc::new(MockUserService::new()))
}

pub fn build_test_router_with_mock(mock: Arc<MockUserService>) -> Router {
    example_app::build_server("127.0.0.1", 0, test_injector(mock))
        .build_router()
        .expect("router builds")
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
    let response = app
        .clone()
        .oneshot(request)
        .await
        .expect("router is infallible");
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

/// Strings that must never appear in an error body.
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
    "framework_core::",
    "userservice",
    "i64",
    "no registration",
];

/// Asserts an RFC 9457 response and returns its JSON.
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

    // Required members of the framework schema, and status consistency.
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
            status.canonical_reason().unwrap(),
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

    // Parses with the framework model; unknown members would be kept as extensions.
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

/// `about:blank`, an absolute `scheme:` URI, or a path reference.
pub fn is_uri_reference(value: &str) -> bool {
    !value.is_empty()
        && !value.chars().any(|c| c.is_whitespace() || c.is_control())
        && (value == "about:blank" || value.starts_with('/') || value.contains("://"))
}
