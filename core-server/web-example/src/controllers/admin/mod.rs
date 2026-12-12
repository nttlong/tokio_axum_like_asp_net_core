use unvs::web::AuthError;
use unvs::web::prelude::*;
use unvs::web::security::bearer_token;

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
    /// Who am I (admin token only)
    #[route(path = "/whoami", methods = [GET])]
    pub async fn whoami(&self, user: Claims<AuthenticatedIdentity>) -> String {
        user.subject().to_owned()
    }
}
