use unvs::web::di::BoxFuture;
use unvs::web::prelude::*;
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
struct NeedsIdentity;

impl SecurityPolicy for NeedsIdentity {
    const AUTHENTICATES: bool = false;
    const REQUIRES_IDENTITY: bool = true;

    fn evaluate<'a>(&'a self, _: PolicyRequest<'a>) -> BoxFuture<'a, Result<(), AppError>> {
        Box::pin(async { Ok(()) })
    }
}

#[controller("/users")]
#[authorize(Bearer)]
struct Users;

#[routes]
impl Users {
    #[route(path = "/", methods = [GET])]
    #[authorize(Bearer)]
    async fn list(&self) {}
}

#[controller("/open")]
struct Open;

#[routes]
impl Open {
    #[route(path = "/a", methods = [GET])]
    #[authorize(NeedsIdentity)]
    async fn identity_first(&self) {}

    #[route(path = "/c", methods = [GET])]
    #[authorize(NeedsIdentity)]
    #[privileges(READ)]
    async fn privileges_without_authentication(&self) {}
}

fn main() {}
