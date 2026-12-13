use crate::app_container;
use crate::controllers::auth::AuthController;
use crate::controllers::health::HealthController;
use crate::controllers::users::UsersController;
use crate::server::auth::{API_KEY_HEADER, ApiKeyAuth};
use unvs::web::prelude::*;
use unvs::web::{ApiKeyIn, SwaggerLogin};

pub fn build() -> Result<Server, Box<dyn std::error::Error>> {
    let mut server = Server::new("127.0.0.1", 8080);
    app_container::establish(&mut server)?;
    server.use_auth::<ApiKeyAuth>();
    server.add_controller::<AuthController>();
    server.add_controller::<HealthController>();
    server.add_controller::<UsersController>();
    server
        .swagger(true)
        .swagger_login(SwaggerLogin::api_key(API_KEY_HEADER, ApiKeyIn::Header))
        .swagger_login(SwaggerLogin::password("/auth/login"));
    Ok(server)
}
