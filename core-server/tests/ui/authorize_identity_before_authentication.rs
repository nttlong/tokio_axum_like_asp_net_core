use unvs::web::prelude::*;
use unvs::web::di::BoxFuture;
use unvs::web::security::{PolicyRequest, SecurityPolicy};

#[auth_policy]
struct Bearer {
    provider: Arc<dyn AuthenticationProvider>,
}

impl Bearer {
    async fn authenticate(&self, context: &RequestContext) -> Result<AuthenticatedIdentity, AppError> {
        self.provider.authenticate(context).await
    }
}

#[injectable]
struct Tenant;

impl SecurityPolicy for Tenant {
    const AUTHENTICATES: bool = false;
    const REQUIRES_IDENTITY: bool = true;

    fn evaluate<'a>(&'a self, _: PolicyRequest<'a>) -> BoxFuture<'a, Result<(), AppError>> {
        Box::pin(async { Ok(()) })
    }
}

#[controller("/users")]
#[authorize(Tenant)]
#[authorize(Bearer)]
struct Users;

#[routes]
impl Users {
    #[route(path = "/", methods = [GET])]
    async fn list(&self) -> &'static str {
        "ok"
    }
}

fn main() {}
