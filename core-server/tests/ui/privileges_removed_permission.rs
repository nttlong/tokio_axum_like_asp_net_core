use unvs::web::prelude::*;

#[auth_policy]
struct Bearer {
    provider: Arc<dyn AuthenticationProvider>,
}

impl Bearer {
    async fn authenticate(&self, context: &RequestContext) -> Result<AuthenticatedIdentity, AppError> {
        self.provider.authenticate(context).await
    }
}

#[controller("/users")]
#[authorize(Bearer)]
struct Users;

#[routes]
impl Users {
    #[route(path = "/a", methods = [GET])]
    #[permission("users.read")]
    async fn a(&self) {}
}

fn main() {}
