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

#[authorize(Bearer)]
#[routes]
impl Bearer {
    #[route(path = "/", methods = [GET])]
    async fn list(&self) -> &'static str {
        "ok"
    }
}

fn main() {}
