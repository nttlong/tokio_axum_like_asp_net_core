//! Business handlers. Each is a plain `async fn` that unit tests can call directly; `#[route]`
//! adds the matching `*_route()` registration function.

use crate::dto::{
    AdminStats, CreateUserInput, PatchUserInput, SearchUserInput, SearchUserOutput,
    UpdateUserInput, User,
};
use crate::services::{IUserService, RoleService, StoreError, UserService, UserStore};
use framework_core::prelude::*;

/// `GET /search?name=…` and `POST /search` with a JSON body; both call this function.
#[route(path = "/search", methods = [GET, POST], inject = [UserService, RoleService])]
pub async fn search(
    input: SearchUserInput,
    user_service: Arc<UserService>,
    role_service: Arc<RoleService>,
) -> SearchUserOutput {
    let _ = role_service;
    user_service.search(input).await
}

/// Same contract as [`search`], depending on a trait object so tests can inject a mock.
#[route(path = "/search", methods = [GET, POST], inject = [IUserService])]
pub async fn search_mockable(
    input: SearchUserInput,
    user_service: Arc<dyn IUserService>,
) -> SearchUserOutput {
    user_service.search(input).await
}

/// `GET /{id}`: one user, or `404 resource-not-found`.
#[route(path = "/{id}", methods = [GET], inject = [UserStore])]
pub async fn get_user(id: i64, store: Arc<UserStore>) -> Result<User, AppError> {
    store.get(id).ok_or_else(|| not_found(id))
}

/// `POST /`: creates a user. `201` on success, `400 validation-error`, or `409 conflict`.
#[route(path = "/", methods = [POST], inject = [UserStore])]
pub async fn create_user(
    input: CreateUserInput,
    store: Arc<UserStore>,
) -> Result<Created<User>, AppError> {
    validate(Some(&input.name), Some(&input.email))?;
    store
        .create(input.name, input.email)
        .map(Created)
        .map_err(store_error)
}

/// `PUT /{id}`: replaces a user.
#[route(path = "/{id}", methods = [PUT], inject = [UserStore])]
pub async fn update_user(
    id: i64,
    input: UpdateUserInput,
    store: Arc<UserStore>,
) -> Result<User, AppError> {
    validate(Some(&input.name), Some(&input.email))?;
    store
        .update(id, Some(input.name), Some(input.email))
        .map_err(|e| match e {
            StoreError::NotFound => not_found(id),
            other => store_error(other),
        })
}

/// `PATCH /{id}`: changes only the fields present in the body.
#[route(path = "/{id}", methods = [PATCH], inject = [UserStore])]
pub async fn patch_user(
    id: i64,
    input: PatchUserInput,
    store: Arc<UserStore>,
) -> Result<User, AppError> {
    validate(input.name.as_ref(), input.email.as_ref())?;
    store
        .update(id, input.name, input.email)
        .map_err(|e| match e {
            StoreError::NotFound => not_found(id),
            other => store_error(other),
        })
}

/// `DELETE /{id}`: `204 No Content`, or `404`.
#[route(path = "/{id}", methods = [DELETE], inject = [UserStore])]
pub async fn delete_user(id: i64, store: Arc<UserStore>) -> Result<(), AppError> {
    if store.delete(id) {
        Ok(())
    } else {
        Err(not_found(id))
    }
}

/// `GET /stats` in the authenticated admin group.
#[route(path = "/stats", methods = [GET], inject = [UserStore])]
pub async fn admin_stats(store: Arc<UserStore>) -> AdminStats {
    AdminStats {
        users: store.count(),
    }
}

fn validate(name: Option<&String>, email: Option<&String>) -> Result<(), AppError> {
    let mut errors = ValidationErrors::new();
    if let Some(name) = name {
        if name.trim().is_empty() {
            errors.add("name", "Name is required.");
        } else if name.chars().count() > 100 {
            errors.add("name", "Name must be at most 100 characters.");
        }
    }
    if let Some(email) = email {
        if email.trim().is_empty() {
            errors.add("email", "Email is required.");
        } else if !email.contains('@') {
            errors.add("email", "Email must contain '@'.");
        }
    }
    errors.into_result()
}

fn not_found(id: i64) -> AppError {
    AppError::not_found(format!("User {id} does not exist."))
}

fn store_error(error: StoreError) -> AppError {
    match error {
        StoreError::DuplicateEmail => AppError::conflict("A user with this email already exists."),
        StoreError::NotFound => AppError::not_found("The user does not exist."),
    }
}
