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

#[auth_policy]
struct Other {
    provider: Arc<dyn AuthenticationProvider>,
}

impl Other {
    async fn authenticate(&self, context: &RequestContext) -> Result<AuthenticatedIdentity, AppError> {
        self.provider.authenticate(context).await
    }
}

#[controller("/users")]
#[authorize(Bearer)]
#[authorize(Other)]
struct Users;

#[routes]
impl Users {
    #[route(path = "/", methods = [GET])]
    async fn list(&self) -> &'static str {
        "ok"
    }
}

fn main() {}
