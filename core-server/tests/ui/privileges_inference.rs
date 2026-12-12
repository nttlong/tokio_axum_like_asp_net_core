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
    #[route(path = "/profile", methods = [GET])]
    #[privileges()]
    async fn profile(&self) {}

    #[route(path = "/save", methods = [POST])]
    #[privileges()]
    async fn create_or_update(&self) {}

    #[route(path = "/report", methods = [GET])]
    #[privileges]
    async fn get_export(&self) {}

    #[route(path = "/listing", methods = [GET])]
    #[privileges()]
    async fn listing(&self) {}
}

fn main() {}
