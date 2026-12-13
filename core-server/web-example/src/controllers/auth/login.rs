use super::auth::AuthController;
use super::me::MeOutput;
use unvs::web::prelude::*;
use unvs::web::security::{TokenRequest, TokenResponse};

const DEMO_USERNAME: &str = "admin";
const DEMO_PASSWORD: &str = "admin";

#[routes]
impl AuthController {
    #[route(path = "/login", methods = [POST], input = form)]
    #[public]
    pub async fn login(&self, input: TokenRequest) -> Result<TokenResponse, AppError> {
        let accepted = input.grant_type == "password"
            && input.username.as_deref() == Some(DEMO_USERNAME)
            && input.password.as_ref().map(|p| p.expose()) == Some(DEMO_PASSWORD);
        if !accepted {
            return Err(AppError::unauthorized("Bearer", "wrong username or password"));
        }
        Ok(TokenResponse::bearer(self.settings.api_key.clone()).expires_in(3600))
    }

    #[route(path = "/me", methods = [GET])]
    pub async fn me(&self) -> Result<MeOutput, AppError> {
        Ok(MeOutput {
            username: DEMO_USERNAME.to_owned(),
        })
    }
}
