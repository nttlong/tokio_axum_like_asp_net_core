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
    #[route(path = "/", methods = [GET])]
    async fn list(&self) -> &'static str {
        "ok"
    }

    #[privileges(READ)]
    async fn helper(&self) {}
}

fn main() {}
