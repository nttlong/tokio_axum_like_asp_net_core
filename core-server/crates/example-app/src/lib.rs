#![forbid(unsafe_code)]

pub mod context;
pub mod controllers;
pub mod dto;
pub mod security;
pub mod services;

use axum::extract::Request;
use axum::http::{HeaderValue, header};
use axum::middleware::Next;
use axum::response::Response;
use context::{AppContextInitializer, AppRequestData, ViewAccessPolicy};
use controllers::{
    AdminController, DiagnosticsController, DocumentController, FileController, OrderController,
    SecureUsersController, UserController,
};
use security::{BaseAuthController, DemoAuthSettings, DemoTokenAuthentication, RoleAuthorization};
use services::{
    AuditService, FileService, GreetService, IUserService, OrderService, OrderValidator,
    UserService, UserStore,
};
use unvs::web::auth::{AuthDecision, AuthLayer};
use unvs::web::prelude::*;
use unvs::web::{Config, ConfigError, Identity, bind, provide};

pub const DEMO_ADMIN_TOKEN: &str = "demo-admin-token";
pub const DEMO_USER_TOKEN: &str = "demo-user-token";
pub const DEMO_WRITER_TOKEN: &str = "demo-writer-token";
pub const DEMO_READER_TOKEN: &str = "demo-reader-token";

pub fn local_config(data_dir: &std::path::Path) -> Result<Config, ConfigError> {
    let dir = data_dir.display().to_string().replace('\'', "''");
    Config::from_yaml(&format!(
        "files:
  root: '{dir}/files'
auth:
  tokens:
    {DEMO_WRITER_TOKEN}:
      subject: carol
      roles: [admin]
      tenant: acme
      views: [finance]
    {DEMO_READER_TOKEN}:
      subject: dave
      roles: [reader]
      tenant: acme
  roles:
    admin: [users.read, users.create, documents.read, documents.create]
    reader: [users.read, documents.read]
"
    ))
}

pub type AppServer = Server<AppRequestData>;

pub fn configure(server: &mut AppServer) {
    provide!(
        server,
        OrderService,
        GreetService,
        UserService,
        UserStore,
        AuditService,
        OrderValidator,
        BaseAuthController,
        ViewAccessPolicy
    );
    server.context_initializer::<AppContextInitializer>();
    server
        .factory::<FileService, (Arc<Config>,), ConfigError>(|(config,)| {
            let root: String = config.get_or("files.root", "./data/files".to_owned())?;
            Ok(FileService::new(root))
        })
        .factory_arc::<dyn AuthenticationProvider, (Arc<Config>,), ConfigError>(|(config,)| {
            let settings = DemoAuthSettings::from_config(&config)?;
            Ok(Arc::new(DemoTokenAuthentication::new(&settings)))
        })
        .factory_arc::<dyn AuthorizationProvider, (Arc<Config>,), ConfigError>(|(config,)| {
            let settings = DemoAuthSettings::from_config(&config)?;
            Ok(Arc::new(RoleAuthorization::new(&settings)))
        });
    bind!(server, dyn IUserService => UserService);
    server
        .add_controller::<UserController>()
        .add_controller::<DiagnosticsController>()
        .add_controller::<OrderController>()
        .add_controller::<FileController>()
        .add_controller::<SecureUsersController>()
        .add_controller::<DocumentController>();
    server
        .group("/api")
        .add_controller::<AdminController>()
        .layer(admin_auth_layer());
    server.layer(axum::middleware::from_fn(security_headers));
}

pub fn build_server(host: &str, port: u16, config: Config) -> AppServer {
    let mut server = AppServer::new(host, port);
    server.use_config(config);
    configure(&mut server);
    server
}

pub fn admin_auth_layer() -> AuthLayer {
    AuthLayer::new("Bearer", |parts| {
        let token = parts
            .headers
            .get(header::AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.strip_prefix("Bearer "));
        match token {
            Some(DEMO_ADMIN_TOKEN) => {
                AuthDecision::Authenticated(Identity::new("admin").with_claim("role", "admin"))
            }
            Some(DEMO_USER_TOKEN) => AuthDecision::Forbidden,
            _ => AuthDecision::Unauthenticated,
        }
    })
}

pub async fn security_headers(request: Request, next: Next) -> Response {
    let mut response = next.run(request).await;
    response.headers_mut().insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    response
}
