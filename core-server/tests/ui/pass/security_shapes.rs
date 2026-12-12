use unvs::web::di::BoxFuture;
use unvs::web::security::{PolicyBinding, PolicyRequest, SecurityPolicy};
use unvs::web::{
    AppError, AuthenticatedIdentity, AuthenticationProvider, Controller, RequestContext, Server,
    auth_policy, authorize, controller, injectable, privileges, provide, route, routes,
};
use std::sync::Arc;

#[auth_policy]
pub struct BaseAuthController {
    provider: Arc<dyn AuthenticationProvider>,
}

impl BaseAuthController {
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

    fn evaluate<'a>(&'a self, request: PolicyRequest<'a>) -> BoxFuture<'a, Result<(), AppError>> {
        Box::pin(async move {
            match request.identity() {
                Some(_) => Ok(()),
                None => Err(AppError::forbidden("no tenant")),
            }
        })
    }
}

#[injectable]
pub struct UserService;

#[controller("/api/users")]
#[authorize(BaseAuthController)]
pub struct UsersController {
    service: Arc<UserService>,
}

#[routes]
impl UsersController {
    #[route(path = "/list", methods = [GET])]
    #[privileges]
    pub async fn list(&self) -> Result<Vec<String>, AppError> {
        let _ = &self.service;
        Ok(Vec::new())
    }

    #[privileges(any = CREATE | UPDATE, "audit")]
    #[route(path = "/create", methods = [POST])]
    pub async fn create(&self) -> Result<(), AppError> {
        Ok(())
    }
}

#[authorize(BaseAuthController)]
#[unvs::web::controller("/api/tenant")]
#[authorize(RequireTenant)]
pub struct TenantController;

#[routes]
impl TenantController {
    #[route(path = "/report", methods = [GET])]
    pub async fn report(&self) -> &'static str {
        "report"
    }
}

#[controller("/api/public")]
pub struct PublicController;

#[routes]
impl PublicController {
    #[route(path = "/health", methods = [GET])]
    pub async fn health(&self) -> &'static str {
        "ok"
    }
}

const _: () = assert!(<UsersController as Controller>::AUTHENTICATES);
const _: () = assert!(<TenantController as Controller>::AUTHENTICATES);
const _: () = assert!(!<PublicController as Controller>::AUTHENTICATES);

fn main() {
    let policies: Vec<PolicyBinding> = TenantController::policies();
    assert_eq!(policies.len(), 2);
    assert!(policies[0].authenticates());
    assert!(!policies[1].authenticates());
    let mut server = Server::new("127.0.0.1", 0);
    provide!(server, BaseAuthController, RequireTenant, UserService);
    server
        .add_controller::<UsersController>()
        .add_controller::<TenantController>()
        .add_controller::<PublicController>();
}
