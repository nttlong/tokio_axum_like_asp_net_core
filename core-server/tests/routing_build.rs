//! Router construction: duplicates, conflicts, prefixes and configuration errors (AC05, AC12).

use axum::body::Body;
use framework_core::prelude::*;
use framework_core::{BuildError, DiError};
use http::{Method, Request, StatusCode};
use tower::ServiceExt;

#[route(path = "/things", methods = [GET])]
async fn list_things() -> Vec<u32> {
    vec![1, 2]
}

#[route(path = "/things", methods = [GET, POST])]
async fn other_things() -> Vec<u32> {
    vec![3]
}

#[route(path = "/things", methods = [POST])]
async fn create_thing() -> Created<u32> {
    Created(7)
}

#[route(path = "/things/{id}", methods = [GET])]
async fn thing_by_id(id: u32) -> u32 {
    id
}

#[route(path = "/things/{name}", methods = [DELETE])]
async fn thing_by_name(name: String) {
    let _ = name;
}

#[route(path = "/", methods = [GET])]
async fn root() -> &'static str {
    "root"
}

fn server_with(groups: Vec<Route>) -> Server {
    let mut server = Server::new("127.0.0.1", 0);
    for group in groups {
        server.add_route(group);
    }
    server
}

fn group(prefix: &str, handlers: Vec<RouteHandler>) -> Route {
    let mut route = Route::new(prefix);
    for handler in handlers {
        route.add_handler(handler);
    }
    route
}

#[test]
fn duplicate_method_and_path_in_one_group_is_rejected() {
    let error = server_with(vec![group(
        "/api",
        vec![list_things_route(), other_things_route()],
    )])
    .build_router()
    .unwrap_err();
    match error {
        BuildError::DuplicateRoute {
            method,
            path,
            first,
            second,
        } => {
            assert_eq!(method, Method::GET);
            assert_eq!(path, "/api/things");
            assert_eq!((first, second), ("list_things", "other_things"));
        }
        other => panic!("unexpected error: {other}"),
    }
}

#[test]
fn duplicate_across_groups_resolving_to_the_same_path_is_rejected() {
    let error = server_with(vec![
        group("/api", vec![list_things_route()]),
        group("/api/", vec![list_things_route()]),
    ])
    .build_router()
    .unwrap_err();
    assert!(
        matches!(error, BuildError::DuplicateRoute { .. }),
        "{error}"
    );
    assert!(error.to_string().contains("GET /api/things"));
}

#[test]
fn conflicting_parameter_names_are_reported_instead_of_panicking() {
    let error = server_with(vec![group(
        "/api",
        vec![thing_by_id_route(), thing_by_name_route()],
    )])
    .build_router()
    .unwrap_err();
    assert!(matches!(error, BuildError::RouteConflict { .. }), "{error}");
}

#[test]
fn invalid_prefixes_are_rejected() {
    for prefix in ["api", "/tenants/{tenant}"] {
        let error = server_with(vec![group(prefix, vec![list_things_route()])])
            .build_router()
            .unwrap_err();
        assert!(
            matches!(error, BuildError::InvalidPath { .. }),
            "{prefix}: {error}"
        );
    }
}

#[test]
fn routes_conflicting_with_problem_docs_are_rejected_unless_docs_are_disabled() {
    #[route(path = "/problems", methods = [GET])]
    async fn my_problems() -> u8 {
        1
    }
    let error = server_with(vec![group("/", vec![my_problems_route()])])
        .build_router()
        .unwrap_err();
    assert!(matches!(error, BuildError::RouteConflict { .. }), "{error}");

    let mut server = server_with(vec![group("/", vec![my_problems_route()])]);
    server.problem_docs(false);
    assert!(server.build_router().is_ok());
}

#[test]
fn singleton_configuration_errors_fail_the_build() {
    struct NeedsMissing;
    let mut injector = Injector::new();
    injector.add_singleton_factory::<NeedsMissing>(|r| {
        r.get::<String>()?;
        Ok(Arc::new(NeedsMissing))
    });
    let mut server = server_with(vec![]);
    server.use_injector(injector);
    let error = server.build_router().unwrap_err();
    assert!(
        matches!(error, BuildError::Dependency(DiError::Missing { .. })),
        "{error}"
    );
}

async fn status_of(app: &axum::Router, method: Method, uri: &str) -> StatusCode {
    let request = Request::builder()
        .method(method)
        .uri(uri)
        .body(Body::empty())
        .unwrap();
    app.clone().oneshot(request).await.unwrap().status()
}

#[tokio::test]
async fn methods_from_different_handlers_and_groups_share_a_path() {
    let app = server_with(vec![
        group("/api", vec![list_things_route()]),
        group("/api", vec![create_thing_route()]),
        group("/", vec![root_route()]),
    ])
    .build_router()
    .unwrap();
    assert_eq!(
        status_of(&app, Method::GET, "/api/things").await,
        StatusCode::OK
    );
    assert_eq!(
        status_of(&app, Method::POST, "/api/things").await,
        StatusCode::CREATED
    );
    assert_eq!(
        status_of(&app, Method::PUT, "/api/things").await,
        StatusCode::METHOD_NOT_ALLOWED
    );
    assert_eq!(status_of(&app, Method::GET, "/").await, StatusCode::OK);
}
