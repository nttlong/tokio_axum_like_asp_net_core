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

#[controller("/open")]
struct Open;

#[routes]
impl Open {
    #[route(path = "/b", methods = [GET])]
    #[authorize(Bearer)]
    #[authorize(Bearer)]
    async fn twice(&self) {}

    #[authorize(Bearer)]
    async fn not_a_route(&self) {}
}

fn main() {}
