use unvs::web::di::BoxFuture;
use unvs::web::prelude::*;
use unvs::web::security::{PolicyRequest, SecurityPolicy};

#[auth_policy]
pub struct Bearer {
    provider: Arc<dyn AuthenticationProvider>,
}

impl Bearer {
    pub async fn authenticate(
        &self,
        context: &RequestContext,
    ) -> Result<AuthenticatedIdentity, AppError> {
        self.provider.authenticate(context).await
    }
}

#[injectable]
pub struct RequireTenant;

impl SecurityPolicy for RequireTenant {
    const AUTHENTICATES: bool = false;
    const REQUIRES_IDENTITY: bool = true;

    fn evaluate<'a>(&'a self, _: PolicyRequest<'a>) -> BoxFuture<'a, Result<(), AppError>> {
        Box::pin(async { Ok(()) })
    }
}

#[controller("/api/articles")]
pub struct ArticlesController;

#[routes]
impl ArticlesController {
    #[route(path = "/", methods = [GET])]
    pub async fn list_articles(&self) -> &'static str {
        "public"
    }

    #[route(path = "/", methods = [POST])]
    #[authorize(Bearer)]
    #[privileges]
    pub async fn create_article(&self) -> &'static str {
        "created"
    }

    #[route(path = "/drafts", methods = [GET])]
    #[authorize(Bearer)]
    #[authorize(RequireTenant)]
    pub async fn drafts(&self) -> &'static str {
        "drafts"
    }
}

#[controller("/api/admin")]
#[authorize(Bearer)]
pub struct AdminController;

#[routes]
impl AdminController {
    #[route(path = "/report", methods = [GET])]
    #[authorize(RequireTenant)]
    #[privileges(EXPORT)]
    pub async fn export_report(&self) -> &'static str {
        "report"
    }
}

const _: () = assert!(!<ArticlesController as Controller>::AUTHENTICATES);

fn main() {
    let mut server = Server::new("127.0.0.1", 0);
    provide!(server, Bearer, RequireTenant);
    server
        .add_controller::<ArticlesController>()
        .add_controller::<AdminController>();
}
