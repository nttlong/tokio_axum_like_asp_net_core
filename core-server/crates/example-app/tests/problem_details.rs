//! AC08, the RFC 9457 release gate: every error mapping of the specification's section 9,
//! through the production router pipeline (`oneshot`, no network).

mod common;

use axum::body::Body;
use axum::http::{Method, Request, StatusCode, header};
use common::{assert_problem, build_test_router, empty, json, send};
use framework_core::prelude::*;
use framework_core::problem::types;
use serde_json::json;
use std::collections::BTreeSet;

// ---------- 400 ----------

#[tokio::test]
async fn invalid_query_is_400() {
    let app = build_test_router();
    let response = send(&app, empty(Method::GET, "/api/users/search")).await;
    let problem = assert_problem(
        &response,
        StatusCode::BAD_REQUEST,
        "/problems/invalid-query",
    );
    assert!(problem["detail"].as_str().unwrap().contains("name"));
}

#[tokio::test]
async fn malformed_json_is_400() {
    let app = build_test_router();
    let response = send(&app, json(Method::POST, "/api/users/search", r#"{"name":"#)).await;
    assert_problem(
        &response,
        StatusCode::BAD_REQUEST,
        "/problems/malformed-json",
    );
}

#[tokio::test]
async fn application_validation_is_400_with_errors_extension() {
    let app = build_test_router();
    let response = send(
        &app,
        json(Method::POST, "/api/users", r#"{"name":"","email":"nope"}"#),
    )
    .await;
    let problem = assert_problem(
        &response,
        StatusCode::BAD_REQUEST,
        "/problems/validation-error",
    );
    assert_eq!(problem["title"], "Validation failed");
    assert_eq!(
        problem["errors"],
        json!({"name": ["Name is required."], "email": ["Email must contain '@'."]})
    );
    // Extension compatibility: a consumer that only knows the standard members still parses it,
    // and a consumer that knows the extension finds it.
    let parsed: ProblemDetails = serde_json::from_slice(&response.body).unwrap();
    assert_eq!(
        parsed.extension("errors").unwrap()["name"][0],
        "Name is required."
    );
}

#[tokio::test]
async fn invalid_path_parameter_is_400_without_type_names() {
    let app = build_test_router();
    let response = send(&app, empty(Method::GET, "/api/users/abc")).await;
    let problem = assert_problem(
        &response,
        StatusCode::BAD_REQUEST,
        "/problems/invalid-path-parameter",
    );
    assert_eq!(
        problem["detail"],
        "Path parameter `id` has an invalid value."
    );
}

// ---------- 401 / 403 (authentication middleware short-circuits) ----------

fn admin_request(token: Option<&str>) -> Request<Body> {
    let mut builder = Request::builder().uri("/api/admin/stats");
    if let Some(token) = token {
        builder = builder.header(header::AUTHORIZATION, format!("Bearer {token}"));
    }
    builder.body(Body::empty()).unwrap()
}

#[tokio::test]
async fn missing_credentials_are_401_with_www_authenticate() {
    let app = build_test_router();
    for token in [None, Some("wrong-token")] {
        let response = send(&app, admin_request(token)).await;
        assert_problem(
            &response,
            StatusCode::UNAUTHORIZED,
            "/problems/authentication-required",
        );
        assert_eq!(response.headers[header::WWW_AUTHENTICATE], "Bearer");
    }
}

#[tokio::test]
async fn insufficient_permissions_are_403() {
    let app = build_test_router();
    let response = send(&app, admin_request(Some(example_app::DEMO_USER_TOKEN))).await;
    assert_problem(&response, StatusCode::FORBIDDEN, "/problems/access-denied");
}

// ---------- 404 ----------

#[tokio::test]
async fn unknown_route_is_about_blank_404() {
    let app = build_test_router();
    let response = send(&app, empty(Method::GET, "/no/such/route")).await;
    assert_problem(&response, StatusCode::NOT_FOUND, "about:blank");
}

#[tokio::test]
async fn missing_resource_is_404_resource_not_found() {
    let app = build_test_router();
    let response = send(&app, empty(Method::GET, "/api/users/424242")).await;
    let problem = assert_problem(
        &response,
        StatusCode::NOT_FOUND,
        "/problems/resource-not-found",
    );
    assert_eq!(problem["detail"], "User 424242 does not exist.");
}

// ---------- 405 ----------

#[tokio::test]
async fn wrong_method_is_405_and_keeps_allow() {
    let app = build_test_router();
    let response = send(&app, empty(Method::DELETE, "/api/users/search")).await;
    assert_problem(&response, StatusCode::METHOD_NOT_ALLOWED, "about:blank");
    let allow: BTreeSet<&str> = response.headers[header::ALLOW]
        .to_str()
        .unwrap()
        .split(',')
        .map(str::trim)
        .collect();
    assert_eq!(allow, BTreeSet::from(["GET", "HEAD", "POST"]));
}

// ---------- 409 ----------

#[tokio::test]
async fn duplicate_email_is_409() {
    let app = build_test_router();
    let body = r#"{"name":"Ann","email":"dup@x.test"}"#;
    assert_eq!(
        send(&app, json(Method::POST, "/api/users", body))
            .await
            .status,
        StatusCode::CREATED
    );
    let response = send(&app, json(Method::POST, "/api/users", body)).await;
    assert_problem(&response, StatusCode::CONFLICT, "/problems/conflict");
}

// ---------- 413 ----------

#[tokio::test]
async fn oversized_body_is_413() {
    let mut server = example_app::build_server("127.0.0.1", 0, example_app::production_injector());
    server.body_limit(64);
    let app = server.build_router().unwrap();
    let big = format!(r#"{{"name":"{}"}}"#, "x".repeat(1024));
    let response = send(&app, json(Method::POST, "/api/users/search", &big)).await;
    assert_problem(
        &response,
        StatusCode::PAYLOAD_TOO_LARGE,
        "/problems/payload-too-large",
    );

    // Within the limit the same endpoint works.
    let small = send(
        &app,
        json(Method::POST, "/api/users/search", r#"{"name":"x"}"#),
    )
    .await;
    assert_eq!(small.status, StatusCode::OK);
}

// ---------- 415 ----------

#[tokio::test]
async fn missing_or_wrong_content_type_is_415() {
    let app = build_test_router();
    let missing = Request::builder()
        .method(Method::POST)
        .uri("/api/users/search")
        .body(Body::from(r#"{"name":"Long"}"#))
        .unwrap();
    let wrong = Request::builder()
        .method(Method::POST)
        .uri("/api/users/search")
        .header(header::CONTENT_TYPE, "text/plain")
        .body(Body::from(r#"{"name":"Long"}"#))
        .unwrap();
    for request in [missing, wrong] {
        let response = send(&app, request).await;
        assert_problem(
            &response,
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "/problems/unsupported-media-type",
        );
    }
}

// ---------- 422 ----------

#[tokio::test]
async fn valid_json_with_wrong_shape_is_422() {
    let app = build_test_router();
    for body in [r#"{"name":5}"#, r#"{"nom":"Long"}"#, "[1,2]"] {
        let response = send(&app, json(Method::POST, "/api/users/search", body)).await;
        assert_problem(
            &response,
            StatusCode::UNPROCESSABLE_ENTITY,
            "/problems/incompatible-json",
        );
    }
}

// ---------- 500 ----------

#[tokio::test]
async fn request_time_di_failure_is_generic_500() {
    // No `UserService` registration: resolution fails during the request.
    let mut injector = Injector::new();
    injector.add_singleton::<example_app::services::RoleService>(
        example_app::services::RoleService::new,
    );
    injector
        .add_singleton::<example_app::services::UserStore>(example_app::services::UserStore::new);
    let app = example_app::build_server("127.0.0.1", 0, injector)
        .build_router()
        .unwrap();
    let response = send(&app, empty(Method::GET, "/api/users/search?name=Long")).await;
    let problem = assert_problem(&response, StatusCode::INTERNAL_SERVER_ERROR, "about:blank");
    assert_eq!(
        problem["detail"],
        framework_core::error::INTERNAL_ERROR_DETAIL
    );
}

#[route(path = "/explode", methods = [GET])]
async fn explode() -> Result<u8, AppError> {
    // An internal error whose message must never reach the client.
    let cause = std::io::Error::other(
        "SELECT * FROM users WHERE password='hunter2' failed at src/db.rs:42",
    );
    Err(cause)?
}

#[route(path = "/teapot", methods = [GET])]
async fn teapot() -> Result<u8, AppError> {
    let problem = ProblemDetails::new(
        "https://example.com/problems/out-of-tea",
        "Out of tea",
        StatusCode::IM_A_TEAPOT,
    )
    .with_detail("The pot is empty.")
    .with_instance("/teapot/occurrences/1")
    .with_extension("refill_eta_seconds", 30)
    .unwrap();
    Err(AppError::new(problem))
}

/// Application middleware that short-circuits with a non-problem error body.
async fn maintenance(
    request: axum::extract::Request,
    next: axum::middleware::Next,
) -> axum::response::Response {
    use axum::response::IntoResponse;
    if request.uri().path() == "/maintenance" {
        return (StatusCode::SERVICE_UNAVAILABLE, "db down: SELECT 1 failed").into_response();
    }
    next.run(request).await
}

fn extra_router() -> axum::Router {
    let mut group = Route::new("/");
    group
        .add_handler(explode_route())
        .add_handler(teapot_route());
    let mut server = Server::new("127.0.0.1", 0);
    server
        .add_route(group)
        .layer(axum::middleware::from_fn(maintenance));
    server.build_router().unwrap()
}

#[tokio::test]
async fn internal_errors_are_generic_500_without_sensitive_details() {
    let response = send(&extra_router(), empty(Method::GET, "/explode")).await;
    let problem = assert_problem(&response, StatusCode::INTERNAL_SERVER_ERROR, "about:blank");
    assert_eq!(
        problem["detail"],
        framework_core::error::INTERNAL_ERROR_DETAIL
    );
}

#[tokio::test]
async fn custom_app_errors_keep_type_instance_and_extensions() {
    let response = send(&extra_router(), empty(Method::GET, "/teapot")).await;
    let problem = assert_problem(
        &response,
        StatusCode::IM_A_TEAPOT,
        "https://example.com/problems/out-of-tea",
    );
    assert_eq!(problem["instance"], "/teapot/occurrences/1");
    assert_eq!(problem["refill_eta_seconds"], 30);
}

#[tokio::test]
async fn middleware_plain_text_errors_are_normalized() {
    let response = send(&extra_router(), empty(Method::GET, "/maintenance")).await;
    let problem = assert_problem(&response, StatusCode::SERVICE_UNAVAILABLE, "about:blank");
    assert!(problem.get("detail").is_none());
}

// ---------- HEAD ----------

#[tokio::test]
async fn head_error_responses_have_no_body() {
    let app = build_test_router();
    for uri in ["/no/such/route", "/api/users/search"] {
        let response = send(&app, empty(Method::HEAD, uri)).await;
        assert!(
            response.status.is_client_error(),
            "{uri}: {}",
            response.status
        );
        assert!(
            response.body.is_empty(),
            "{uri}: HEAD response must not carry a body"
        );
        assert_eq!(response.content_type(), "application/problem+json");
    }
}

// ---------- documentation of problem types ----------

#[tokio::test]
async fn every_framework_problem_type_resolves_to_documentation() {
    let app = build_test_router();
    let index = send(&app, empty(Method::GET, "/problems")).await;
    assert_eq!(index.status, StatusCode::OK);
    for problem_type in types::ALL {
        let page = send(&app, empty(Method::GET, &problem_type.uri())).await;
        assert_eq!(page.status, StatusCode::OK, "{}", problem_type.uri());
        assert!(page.content_type().starts_with("text/html"));
        assert!(page.text().contains(problem_type.title));
        assert!(index.text().contains(&problem_type.uri()));
    }
    let unknown = send(&app, empty(Method::GET, "/problems/does-not-exist")).await;
    assert_problem(&unknown, StatusCode::NOT_FOUND, "about:blank");
}

#[test]
fn readme_documents_every_problem_type() {
    let readme =
        std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../README.md")).unwrap();
    for problem_type in types::ALL {
        let uri = problem_type.uri();
        assert!(readme.contains(&format!("`{uri}`")), "README lacks {uri}");
        assert!(
            readme.contains(problem_type.title),
            "README lacks title of {uri}"
        );
    }
}
