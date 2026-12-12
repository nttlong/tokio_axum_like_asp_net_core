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
    #[privileges(READS)]
    async fn a(&self) {}

    #[route(path = "/b", methods = [GET])]
    #[privileges(READ | READ)]
    async fn b(&self) {}

    #[route(path = "/c", methods = [GET])]
    #[privileges(WRITE | CREATE)]
    async fn c(&self) {}

    #[route(path = "/d", methods = [GET])]
    #[privileges("restart server")]
    async fn d(&self) {}

    #[route(path = "/e", methods = [GET])]
    #[privileges(any = )]
    async fn e(&self) {}

    #[route(path = "/f", methods = [GET])]
    #[privileges(READ, UPDATE)]
    async fn f(&self) {}

    #[route(path = "/g", methods = [GET])]
    #[privileges(most = READ)]
    async fn g(&self) {}

    #[route(path = "/h", methods = [GET])]
    #[privileges("restart", "restart")]
    async fn h(&self) {}

    #[route(path = "/i", methods = [GET])]
    #[privileges(READ)]
    #[privileges(UPDATE)]
    async fn i(&self) {}

    #[route(path = "/j", methods = [GET])]
    #[privileges(read)]
    async fn j(&self) {}
}

fn main() {}
