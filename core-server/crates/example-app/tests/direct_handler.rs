//! AC06: business handlers called directly with a mock: no server, router or listener.

mod common;

use common::MockUserService;
use example_app::dto::{CreateUserInput, SearchUserInput};
use example_app::handlers::{create_user, get_user, search, search_mockable};
use example_app::services::{RoleService, UserService, UserStore};
use framework_core::prelude::*;

#[tokio::test]
async fn test_search_direct() {
    let service = Arc::new(MockUserService::new());
    let result = search_mockable(
        SearchUserInput {
            name: "Long".into(),
        },
        service.clone(),
    )
    .await;
    assert_eq!(result.id, 100);
    assert_eq!(result.name, "Long");
    assert_eq!(service.calls(), 1);
}

#[tokio::test]
async fn concrete_handler_is_callable_directly() {
    let result = search(
        SearchUserInput {
            name: "Long".into(),
        },
        Arc::new(UserService::new()),
        Arc::new(RoleService::new()),
    )
    .await;
    assert_eq!((result.id, result.name.as_str()), (100, "Long"));
}

#[tokio::test]
async fn result_handlers_return_app_errors_directly() {
    let store = Arc::new(UserStore::new());
    let invalid = create_user(
        CreateUserInput {
            name: " ".into(),
            email: "nope".into(),
        },
        store.clone(),
    )
    .await;
    let error = invalid.unwrap_err();
    assert_eq!(error.status(), axum::http::StatusCode::BAD_REQUEST);
    assert_eq!(error.problem().problem_type(), "/problems/validation-error");

    let Created(user) = create_user(
        CreateUserInput {
            name: "Ann".into(),
            email: "ann@x.test".into(),
        },
        store.clone(),
    )
    .await
    .unwrap();
    assert_eq!(get_user(user.id, store.clone()).await.unwrap(), user);
    assert_eq!(
        get_user(999, store).await.unwrap_err().status(),
        axum::http::StatusCode::NOT_FOUND
    );
}
