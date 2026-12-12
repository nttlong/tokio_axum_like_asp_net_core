mod common;

use common::MockUserService;
use example_app::controllers::{DiagnosticsController, UserController};
use example_app::dto::{HelloInput, SearchUserInput};
use example_app::services::{AuditService, GreetService, IUserService, UserStore};
use unvs::web::prelude::*;
use unvs::web::{ContextError, RequestContext, RequestContextAccessor};

fn controller(users: Arc<dyn IUserService>) -> UserController {
    UserController::new(
        Arc::new(GreetService::new()),
        users,
        Arc::new(UserStore::new()),
        Arc::new(RequestContextAccessor::new()),
    )
}

#[tokio::test]
async fn hello_direct() {
    let controller = controller(Arc::new(MockUserService::new()));
    let result = controller
        .hello(HelloInput {
            name: "John".into(),
        })
        .await;
    assert_eq!(result.message, "Hello John");
}

#[tokio::test]
async fn trait_mock_replaces_the_user_service() {
    let mock = Arc::new(MockUserService::new());
    let controller = controller(mock.clone());
    let output = controller
        .search(SearchUserInput {
            name: "Long".into(),
        })
        .await;
    assert_eq!(output.id, 100);
    assert_eq!(output.name, "Long");
    assert_eq!(mock.calls(), 1);
}

#[tokio::test]
async fn context_dependent_methods_fail_with_a_typed_error_outside_a_request() {
    let controller = controller(Arc::new(MockUserService::new()));
    let Err(error) = controller.url().await else {
        panic!("no request context");
    };
    assert_eq!(
        error.status(),
        axum::http::StatusCode::INTERNAL_SERVER_ERROR
    );

    let audit = AuditService::new(Arc::new(RequestContextAccessor::new()));
    assert_eq!(audit.record(), Err(ContextError::Unavailable));
}

#[tokio::test]
async fn test_context_scope_drives_context_dependent_code() {
    let accessor = Arc::new(RequestContextAccessor::new());
    let audit = Arc::new(AuditService::new(Arc::clone(&accessor)));
    let diagnostics = DiagnosticsController::new(Arc::clone(&audit), Arc::clone(&accessor));
    let context = RequestContext::builder()
        .method(axum::http::Method::POST)
        .uri("/api/diagnostics/request?x=1")
        .request_id("test-1")
        .json_body(r#"{"a":1}"#)
        .route("/api/diagnostics/request")
        .build()
        .unwrap();
    let info =
        RequestContextAccessor::scope(context.clone(), async { diagnostics.request_info().await })
            .await
            .unwrap();
    assert_eq!(info.request_id, "test-1");
    assert_eq!(info.relative_url, "/api/diagnostics/request?x=1");
    assert_eq!(info.body_bytes, 7);
    assert_eq!(info.audit, "test-1 POST /api/diagnostics/request?x=1");

    let record = RequestContextAccessor::sync_scope(context, || audit.record()).unwrap();
    assert!(record.starts_with("test-1 "));
}

#[tokio::test]
async fn services_are_plain_values_without_a_container() {
    let store = UserStore::new();
    let user = store.create("A".into(), "a@x.test".into()).unwrap();
    assert_eq!(store.get(user.id), Some(user));
    assert_eq!(GreetService::new().greet("B"), "Hello B");
}
