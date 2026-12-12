use unvs::web::AuthError;
use unvs::web::prelude::*;
use unvs::web::security::bearer_token;

pub struct UserClaim {
    pub username: String,
    pub role: String,
}

impl IntoIdentity for UserClaim {
    fn identity(&self) -> AuthenticatedIdentity {
        AuthenticatedIdentity::new(&self.username, "Bearer").with_claim("role", self.role.clone())
    }
}

#[injectable]
pub struct ApiAuth;

impl AuthMiddleware for ApiAuth {
    type Claims = UserClaim;

    async fn authenticate(&self, context: &RequestContext) -> Result<UserClaim, AppError> {
        let token = bearer_token(context)?;
        if token != "demo-token" {
            return Err(AuthError::InvalidToken("unknown token").into());
        }
        Ok(UserClaim {
            username: "demo-user".to_owned(),
            role: "admin".to_owned(),
        })
    }
}

#[dto(input)]
pub struct HelloInput {
    pub name: String,
}

#[dto(output)]
pub struct HelloOutput {
    pub message: String,
}

#[controller("/api")]
pub struct HelloController;

#[routes]
impl HelloController {
    #[route(path = "/hello", methods = [GET])]
    pub async fn hello(&self, input: HelloInput, user: Claims<UserClaim>) -> HelloOutput {
        HelloOutput {
            message: format!("Hello {}, from {} ({})", input.name, user.username, user.role),
        }
    }

    #[route(path = "/ping", methods = [GET])]
    #[public]
    pub async fn ping(&self) -> &'static str {
        "pong"
    }
}

#[controller("/admin")]
pub struct AdminController;

impl AuthController for AdminController {
    type Claims = AuthenticatedIdentity;

    async fn authenticate(&self, context: &RequestContext) -> Result<AuthenticatedIdentity, AppError> {
        let token = bearer_token(context)?;
        if token != "admin-token" {
            return Err(AuthError::InvalidToken("not an admin token").into());
        }
        Ok(AuthenticatedIdentity::new("root", "Bearer"))
    }
}

#[routes]
impl AdminController {
    #[route(path = "/whoami", methods = [GET])]
    pub async fn whoami(&self, user: Claims<AuthenticatedIdentity>) -> String {
        user.subject().to_owned()
    }
}

#[controller("/health")]
#[public]
pub struct HealthController;

#[routes]
impl HealthController {
    #[route(path = "/", methods = [GET])]
    pub async fn health(&self) -> &'static str {
        "ok"
    }
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut server = Server::new("0.0.0.0", 8080);
    server.use_auth::<ApiAuth>();
    server.add_controller::<HelloController>();
    server.add_controller::<AdminController>();
    server.add_controller::<HealthController>();
    server.run_async().await?;
    Ok(())
}
