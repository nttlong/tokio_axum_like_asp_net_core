//! Runnable example: `cargo run -p example-app`, then
//! `curl "http://localhost:8080/api/users/search?name=Long"`.
//! Set `HOST` / `PORT` to change the listen address. Ctrl+C shuts down gracefully.

use example_app::handlers::{
    create_user_route, delete_user_route, get_user_route, patch_user_route, search_route,
    update_user_route,
};
use example_app::services::{RoleService, UserService};
use framework_core::prelude::*;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()),
        )
        .init();

    // Start from the production registrations; the two lines below show the explicit API
    // (re-registering a type replaces the earlier registration).
    let mut injector = example_app::production_injector();
    injector.add_scoped::<UserService>(UserService::new);
    injector.add_singleton::<RoleService>(RoleService::new);

    let host = std::env::var("HOST").unwrap_or_else(|_| "0.0.0.0".to_owned());
    let port = std::env::var("PORT")
        .ok()
        .and_then(|p| p.parse().ok())
        .unwrap_or(8080);

    let mut server = Server::new(host, port);
    server.use_injector(injector);

    let mut route = Route::new("/api/users");
    route
        .add_handler(search_route())
        .add_handler(create_user_route())
        .add_handler(get_user_route())
        .add_handler(update_user_route())
        .add_handler(patch_user_route())
        .add_handler(delete_user_route());
    server.add_route(route);

    let mut users_v2 = Route::new("/api/v2/users");
    users_v2.add_handler(example_app::handlers::search_mockable_route());
    server.add_route(users_v2);

    let mut admin = Route::new("/api/admin");
    admin
        .add_handler(example_app::handlers::admin_stats_route())
        .layer(example_app::admin_auth_layer());
    server.add_route(admin);
    server.layer(axum::middleware::from_fn(example_app::security_headers));

    server.run().await?;
    Ok(())
}
