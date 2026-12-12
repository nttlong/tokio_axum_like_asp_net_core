use crate::controllers::admin::AdminController;
use crate::controllers::health::HealthController;
use crate::controllers::hello::HelloController;
use crate::controllers::login::LoginController;
use crate::controllers::token::TokenController;
use crate::server::auth::{API_KEY_HEADER, ApiAuth};
use unvs::web::prelude::*;
use unvs::web::{ApiKeyIn, SwaggerLogin};

pub fn build() -> Server {
    let mut server = Server::new("127.0.0.1", 8080);
    server.use_auth::<ApiAuth>();
    server.add_controller::<LoginController>();
    server.add_controller::<TokenController>();
    server.add_controller::<HelloController>();
    server.add_controller::<AdminController>();
    server.add_controller::<HealthController>();
    server
        .swagger(true)
        .swagger_login(SwaggerLogin::password("/auth/token"))
        .swagger_login(SwaggerLogin::client_credentials("/auth/token"))
        .swagger_login(SwaggerLogin::bearer())
        .swagger_login(SwaggerLogin::basic())
        .swagger_login(SwaggerLogin::api_key(API_KEY_HEADER, ApiKeyIn::Header))
        .swagger_client_id("swagger-ui");
    server
}
