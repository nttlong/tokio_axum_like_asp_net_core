use serde::Deserialize;
use unvs::web::prelude::*;
use unvs::web::security::{api_key, bearer_token};
use unvs::web::{ApiKeyIn, AuthError};

pub const API_KEY_HEADER: &str = "X-API-Key";

#[derive(Deserialize)]
pub struct AuthSettings {
    pub api_key: String,
}

pub struct Caller;

impl IntoIdentity for Caller {
    fn identity(&self) -> AuthenticatedIdentity {
        AuthenticatedIdentity::new("api-client", "ApiKey")
    }
}

#[injectable]
pub struct ApiKeyAuth {
    #[config("auth")]
    settings: Arc<AuthSettings>,
}

impl AuthMiddleware for ApiKeyAuth {
    type Claims = Caller;

    async fn authenticate(&self, context: &RequestContext) -> Result<Caller, AppError> {
        if let Ok(token) = bearer_token(context) {
            return if token == self.settings.api_key {
                Ok(Caller)
            } else {
                Err(AuthError::InvalidToken("unknown token").into())
            };
        }
        match api_key(context, API_KEY_HEADER, ApiKeyIn::Header) {
            Some(key) if key == self.settings.api_key => Ok(Caller),
            Some(_) => Err(AuthError::InvalidToken("unknown API key").into()),
            None => Err(AuthError::MissingCredentials.into()),
        }
    }
}
