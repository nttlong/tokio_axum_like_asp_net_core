//! The two applications under test. Both expose `GET /api/users/search?name=…` and
//! `POST /api/users/search` with the same DTOs, the same singleton service and the same JSON
//! response, so the only difference is raw Axum versus the framework pipeline.

#![forbid(unsafe_code)]

use axum::extract::{Query, State};
use axum::routing::get;
use axum::{Json, Router};
use framework_core::prelude::*;
use serde::{Deserialize, Serialize};

/// Shared input DTO.
#[derive(Debug, Clone, Deserialize)]
pub struct SearchUserInput {
    /// Name to search for.
    pub name: String,
}

/// Shared output DTO.
#[derive(Debug, Clone, Serialize)]
pub struct SearchUserOutput {
    /// Always 100.
    pub id: i64,
    /// Echoed name.
    pub name: String,
}

/// Shared service (registered as a singleton in both apps).
#[derive(Debug, Default)]
pub struct UserService;

impl UserService {
    /// Sample search: id 100, echoes the name.
    pub async fn search(&self, input: SearchUserInput) -> SearchUserOutput {
        SearchUserOutput {
            id: 100,
            name: input.name,
        }
    }
}

// ---------- raw Axum ----------

/// Raw business function used by the raw-Axum app.
pub async fn raw_search(service: &UserService, input: SearchUserInput) -> SearchUserOutput {
    service.search(input).await
}

async fn raw_get(
    State(service): State<Arc<UserService>>,
    Query(input): Query<SearchUserInput>,
) -> Json<SearchUserOutput> {
    Json(raw_search(&service, input).await)
}

async fn raw_post(
    State(service): State<Arc<UserService>>,
    Json(input): Json<SearchUserInput>,
) -> Json<SearchUserOutput> {
    Json(raw_search(&service, input).await)
}

/// The raw Axum router.
pub fn raw_router() -> Router {
    Router::new()
        .route("/api/users/search", get(raw_get).post(raw_post))
        .with_state(Arc::new(UserService))
}

// ---------- framework ----------

/// Framework handler (also called directly by the direct-handler benchmark).
#[route(path = "/search", methods = [GET, POST], inject = [UserService])]
pub async fn framework_search(
    input: SearchUserInput,
    service: Arc<UserService>,
) -> SearchUserOutput {
    service.search(input).await
}

/// The framework router, built by the production pipeline.
pub fn framework_router() -> Router {
    let mut injector = Injector::new();
    injector.add_singleton::<UserService>(UserService::default);
    let mut users = Route::new("/api/users");
    users.add_handler(framework_search_route());
    let mut server = Server::new("127.0.0.1", 0);
    server
        .use_injector(injector)
        .add_route(users)
        .problem_docs(false);
    server.build_router().expect("framework router builds")
}
