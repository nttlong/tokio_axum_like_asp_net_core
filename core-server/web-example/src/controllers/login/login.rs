use crate::server::auth::{DEMO_TOKEN, check_password};
use unvs::web::AuthError;
use unvs::web::prelude::*;

#[dto(input)]
pub struct LoginInput {
    pub username: String,
    pub password: String,
}

#[dto(output)]
pub struct LoginOutput {
    pub token: String,
    pub refresh_token: String,
}

#[controller("/auth")]
#[public]
pub struct LoginController;

#[routes]
impl LoginController {
    /// Login
    #[route(path = "/login", methods = [POST])]
    pub async fn login(&self, input: LoginInput) -> Result<LoginOutput, AppError> {
        if !check_password(&input.username, &input.password) {
            return Err(AuthError::InvalidToken("wrong username or password").into());
        }
        Ok(LoginOutput {
            token: DEMO_TOKEN.to_owned(),
            refresh_token: format!("refresh-{}", input.username),
        })
    }
}
