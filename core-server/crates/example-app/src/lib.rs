//! Example application built on `framework-core`: user search (GET + POST on one handler),
//! a small user CRUD API, a mockable trait-object service and an authenticated admin group.

#![forbid(unsafe_code)]

pub mod dto;
pub mod handlers;
pub mod services;

use axum::extract::Request;
use axum::http::{HeaderValue, header};
use axum::middleware::Next;
use axum::response::Response;
use framework_core::auth::{AuthDecision, AuthLayer};
use framework_core::prelude::*;
use services::{IUserService, RoleService, UserService, UserStore};

/// Demo bearer token accepted by the admin group. Demo only: real deployments plug in a
/// proper credential check.
pub const DEMO_ADMIN_TOKEN: &str = "demo-admin-token";
/// Demo bearer token that authenticates but is not allowed into the admin group (403).
pub const DEMO_USER_TOKEN: &str = "demo-user-token";

/// Production dependency registrations.
pub fn production_injector() -> Injector {
    let mut injector = Injector::new();
    injector.add_scoped::<UserService>(UserService::new);
    injector.add_singleton::<RoleService>(RoleService::new);
    injector.add_singleton::<UserStore>(UserStore::new);
    // Trait-object registration built from another registration (constructor injection).
    injector.add_scoped_factory::<dyn IUserService>(|resolver| {
        let service: Arc<dyn IUserService> = resolver.get::<UserService>()?;
        Ok(service)
    });
    injector
}

/// Registers the application's route groups and middleware on `server`.
pub fn configure(server: &mut Server) {
    let mut users = Route::new("/api/users");
    users
        .add_handler(handlers::search_route())
        .add_handler(handlers::create_user_route())
        .add_handler(handlers::get_user_route())
        .add_handler(handlers::update_user_route())
        .add_handler(handlers::patch_user_route())
        .add_handler(handlers::delete_user_route());

    let mut users_v2 = Route::new("/api/v2/users");
    users_v2.add_handler(handlers::search_mockable_route());

    let mut admin = Route::new("/api/admin");
    admin
        .add_handler(handlers::admin_stats_route())
        .layer(admin_auth_layer());

    server
        .add_route(users)
        .add_route(users_v2)
        .add_route(admin)
        .layer(axum::middleware::from_fn(security_headers));
}

/// A server for `host:port` with the given registrations and the application's routes.
pub fn build_server(host: &str, port: u16, injector: Injector) -> Server {
    let mut server = Server::new(host, port);
    server.use_injector(injector);
    configure(&mut server);
    server
}

/// Route-group middleware: bearer-token check for `/api/admin`.
pub fn admin_auth_layer() -> AuthLayer {
    AuthLayer::new("Bearer", |parts| {
        let token = parts
            .headers
            .get(header::AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.strip_prefix("Bearer "));
        match token {
            Some(DEMO_ADMIN_TOKEN) => AuthDecision::Allow,
            Some(DEMO_USER_TOKEN) => AuthDecision::Forbidden,
            _ => AuthDecision::Unauthenticated,
        }
    })
}

/// Application-level middleware: adds `X-Content-Type-Options: nosniff` to every response.
pub async fn security_headers(request: Request, next: Next) -> Response {
    let mut response = next.run(request).await;
    response.headers_mut().insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    response
}
