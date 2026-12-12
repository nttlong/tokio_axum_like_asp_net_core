use axum::body::Body;
use http::{Method, Request, StatusCode};
use std::sync::atomic::{AtomicUsize, Ordering};
use tower::ServiceExt;
use unvs::web::prelude::*;
use unvs::web::{BuildError, DiError};

#[controller("/api")]
struct ListController;

#[routes]
impl ListController {
    #[route(path = "/things", methods = [GET])]
    async fn list_things(&self) -> Vec<u32> {
        vec![1, 2]
    }
}

#[controller("/api")]
struct OtherController;

#[routes]
impl OtherController {
    #[route(path = "/things", methods = [GET, POST])]
    async fn other_things(&self) -> Vec<u32> {
        vec![3]
    }
}

#[controller("/api/")]
struct SlashController;

#[routes]
impl SlashController {
    #[route(path = "/things", methods = [GET])]
    async fn list_again(&self) -> Vec<u32> {
        vec![4]
    }
}

#[controller("/api")]
struct CreateController;

#[routes]
impl CreateController {
    #[route(path = "/things", methods = [POST])]
    async fn create_thing(&self) -> Created<u32> {
        Created(7)
    }
}

#[controller("/api")]
struct ByIdController;

#[routes]
impl ByIdController {
    #[route(path = "/things/{id}", methods = [GET])]
    async fn thing_by_id(&self, id: u32) -> u32 {
        id
    }
}

#[controller("/api")]
struct ByNameController;

#[routes]
impl ByNameController {
    #[route(path = "/things/{name}", methods = [DELETE])]
    async fn thing_by_name(&self, name: String) {
        let _ = name;
    }
}

#[controller("")]
struct RootController;

#[routes]
impl RootController {
    #[route(path = "/", methods = [GET])]
    async fn root(&self) -> String {
        "root".to_owned()
    }
}

#[controller("")]
struct ProblemsController;

#[routes]
impl ProblemsController {
    #[route(path = "/problems", methods = [GET])]
    async fn my_problems(&self) -> u8 {
        1
    }
}

#[tokio::test]
async fn duplicate_method_and_path_across_controllers_is_rejected() {
    let mut server = Server::new("127.0.0.1", 0);
    server
        .add_controller::<ListController>()
        .add_controller::<OtherController>();
    let Err(error) = server.build_router().await else {
        panic!("expected an error");
    };
    match error {
        BuildError::DuplicateRoute {
            method,
            path,
            first,
            second,
        } => {
            assert_eq!(method, Method::GET);
            assert_eq!(path, "/api/things");
            assert!(first.contains("list_things"), "{first}");
            assert!(second.contains("other_things"), "{second}");
        }
        other => panic!("unexpected error: {other}"),
    }
}

#[tokio::test]
async fn prefixes_resolving_to_the_same_path_are_duplicates() {
    let mut server = Server::new("127.0.0.1", 0);
    server
        .add_controller::<ListController>()
        .add_controller::<SlashController>();
    let Err(error) = server.build_router().await else {
        panic!("expected an error");
    };
    assert!(
        matches!(error, BuildError::DuplicateRoute { .. }),
        "{error}"
    );
    assert!(error.to_string().contains("GET /api/things"));
}

#[tokio::test]
async fn registering_a_controller_twice_is_a_duplicate_registration() {
    let mut server = Server::new("127.0.0.1", 0);
    server
        .add_controller::<ListController>()
        .add_controller::<ListController>();
    let Err(error) = server.build_router().await else {
        panic!("expected an error");
    };
    assert!(
        matches!(error, BuildError::Dependency(DiError::Duplicate { .. })),
        "{error}"
    );
}

#[tokio::test]
async fn conflicting_parameter_names_are_reported_instead_of_panicking() {
    let mut server = Server::new("127.0.0.1", 0);
    server
        .add_controller::<ByIdController>()
        .add_controller::<ByNameController>();
    let Err(error) = server.build_router().await else {
        panic!("expected an error");
    };
    assert!(matches!(error, BuildError::RouteConflict { .. }), "{error}");
}

#[tokio::test]
async fn invalid_group_prefixes_are_rejected() {
    for prefix in ["api", "/tenants/{tenant}"] {
        let mut server = Server::new("127.0.0.1", 0);
        server.group(prefix).add_controller::<ListController>();
        let Err(error) = server.build_router().await else {
            panic!("expected an error");
        };
        assert!(
            matches!(error, BuildError::InvalidPath { .. }),
            "{prefix}: {error}"
        );
    }
}

#[tokio::test]
async fn routes_conflicting_with_problem_docs_are_rejected_unless_docs_are_disabled() {
    let mut server = Server::new("127.0.0.1", 0);
    server.add_controller::<ProblemsController>();
    let Err(error) = server.build_router().await else {
        panic!("expected an error");
    };
    assert!(matches!(error, BuildError::RouteConflict { .. }), "{error}");

    server.problem_docs(false);
    assert!(server.build_router().await.is_ok());
}

struct NeedsMissing;

#[tokio::test]
async fn missing_dependencies_fail_the_build() {
    let mut server = Server::new("127.0.0.1", 0);
    server.factory::<NeedsMissing, (Arc<String>,), std::convert::Infallible>(|_| Ok(NeedsMissing));
    let Err(error) = server.build_router().await else {
        panic!("expected an error");
    };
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
    let Ok(response) = app.clone().oneshot(request).await;
    response.status()
}

#[tokio::test]
async fn methods_from_different_controllers_and_groups_share_a_path() {
    let mut server = Server::new("127.0.0.1", 0);
    server
        .add_controller::<ListController>()
        .add_controller::<RootController>();
    server.group("").add_controller::<CreateController>();
    let app = server.build_router().await.unwrap();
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

static BUILDS: AtomicUsize = AtomicUsize::new(0);

pub struct Counted;

#[tokio::test]
async fn every_build_owns_an_independent_graph() {
    let mut server = Server::new("127.0.0.1", 0);
    server.factory::<Counted, (), std::convert::Infallible>(|()| {
        BUILDS.fetch_add(1, Ordering::SeqCst);
        Ok(Counted)
    });
    let first = server.build().await.unwrap();
    let second = server.build().await.unwrap();
    assert_eq!(BUILDS.load(Ordering::SeqCst), 2);
    let a = first.graph().get::<Counted>().unwrap();
    let b = second.graph().get::<Counted>().unwrap();
    assert!(!Arc::ptr_eq(&a, &b));
    assert!(Arc::ptr_eq(&a, &first.graph().get::<Counted>().unwrap()));
}

#[test]
fn server_and_application_futures_are_send() {
    fn assert_send<T: Send>(_: &T) {}
    fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<Server>();
    assert_send_sync::<unvs::web::Application>();
    let server = Server::new("127.0.0.1", 0);
    assert_send(&server.build());
    assert_send(&Server::new("127.0.0.1", 0).run_async());
}
