use crate::server::auth::{DEMO_TOKEN, check_password};
use unvs::web::AuthError;
use unvs::web::prelude::*;
use unvs::web::security::{TokenRequest, TokenResponse};

#[controller("/auth")]
#[public]
pub struct TokenController;

#[routes]
impl TokenController {
    /// Sign in and get an access token (OAuth2 password or client credentials grant)
    #[route(path = "/token", methods = [POST], input = form)]
    pub async fn token(&self, request: TokenRequest) -> Result<TokenResponse, AppError> {
        let accepted = match request.grant_type.as_str() {
            "password" => match (&request.username, &request.password) {
                (Some(username), Some(password)) => check_password(username, password.expose()),
                _ => false,
            },
            "client_credentials" => {
                request.client_id.as_deref() == Some("swagger-ui")
                    && request.client_secret.as_ref().map(|s| s.expose()) == Some("swagger-secret")
            }
            _ => false,
        };
        if !accepted {
            return Err(AuthError::InvalidToken("wrong username, password or client secret").into());
        }
        Ok(TokenResponse::bearer(DEMO_TOKEN).expires_in(3600))
    }
}
