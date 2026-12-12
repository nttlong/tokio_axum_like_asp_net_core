use unvs::web::prelude::*;
use unvs::web::security::{api_key, authorization_scheme, basic_credentials, bearer_token};
use unvs::web::{ApiKeyIn, AuthError};

pub const DEMO_USER: &str = "root";
pub const DEMO_PASSWORD: &str = "root";
pub const DEMO_TOKEN: &str = "demo-token";
pub const DEMO_API_KEY: &str = "demo-key";
pub const API_KEY_HEADER: &str = "X-API-Key";

pub struct UserClaim {
    pub username: String,
    pub role: String,
}

impl IntoIdentity for UserClaim {
    fn identity(&self) -> AuthenticatedIdentity {
        AuthenticatedIdentity::new(&self.username, "Bearer").with_claim("role", self.role.clone())
    }
}

fn demo_user() -> UserClaim {
    UserClaim {
        username: DEMO_USER.to_owned(),
        role: "admin".to_owned(),
    }
}

pub fn check_password(username: &str, password: &str) -> bool {
    username == DEMO_USER && password == DEMO_PASSWORD
}

#[injectable]
pub struct ApiAuth;

impl AuthMiddleware for ApiAuth {
    type Claims = UserClaim;

    async fn authenticate(&self, context: &RequestContext) -> Result<UserClaim, AppError> {
        match authorization_scheme(context).as_deref() {
            Some("basic") => {
                let credentials = basic_credentials(context)?;
                if !check_password(&credentials.username, &credentials.password) {
                    return Err(AuthError::InvalidToken("wrong username or password").into());
                }
                Ok(demo_user())
            }
            Some(_) => {
                if bearer_token(context)? != DEMO_TOKEN {
                    return Err(AuthError::InvalidToken("unknown token").into());
                }
                Ok(demo_user())
            }
            None => match api_key(context, API_KEY_HEADER, ApiKeyIn::Header) {
                Some(DEMO_API_KEY) => Ok(demo_user()),
                Some(_) => Err(AuthError::InvalidToken("unknown API key").into()),
                None => Err(AuthError::MissingCredentials.into()),
            },
        }
    }
}
