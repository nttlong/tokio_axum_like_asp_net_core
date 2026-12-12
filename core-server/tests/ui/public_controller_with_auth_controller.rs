use unvs::web::prelude::*;

#[controller("/users")]
#[public]
struct Users;

impl AuthController for Users {
    type Claims = AuthenticatedIdentity;

    async fn authenticate(&self, _: &RequestContext) -> Result<AuthenticatedIdentity, AppError> {
        Ok(AuthenticatedIdentity::new("x", "Bearer"))
    }
}

#[routes]
impl Users {
    #[route(path = "/", methods = [GET])]
    async fn list(&self) -> &'static str {
        "ok"
    }
}

fn main() {}
