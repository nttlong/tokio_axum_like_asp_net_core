#![forbid(unsafe_code)]

use axum::extract::{Query, State};
use axum::routing::get;
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use unvs::web::di::BoxFuture;
use unvs::web::prelude::*;

#[derive(Debug, Clone, Deserialize)]
pub struct SearchUserInput {
    pub name: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct SearchUserOutput {
    pub id: i64,
    pub name: String,
}

#[injectable]
pub struct UserService;

impl UserService {
    pub async fn search(&self, input: SearchUserInput) -> SearchUserOutput {
        SearchUserOutput {
            id: 100,
            name: input.name,
        }
    }
}

#[async_trait::async_trait]
pub trait UserSearch: Send + Sync {
    async fn search(&self, input: SearchUserInput) -> SearchUserOutput;
}

#[async_trait::async_trait]
impl UserSearch for UserService {
    async fn search(&self, input: SearchUserInput) -> SearchUserOutput {
        UserService::search(self, input).await
    }
}

pub trait UserLookup: Send + Sync {
    fn lookup(&self, input: SearchUserInput) -> SearchUserOutput;
}

impl UserLookup for UserService {
    fn lookup(&self, input: SearchUserInput) -> SearchUserOutput {
        SearchUserOutput {
            id: 100,
            name: input.name,
        }
    }
}

pub trait UserSearchBoxed: Send + Sync {
    fn search_boxed(&self, input: SearchUserInput) -> BoxFuture<'_, SearchUserOutput>;
}

impl UserSearchBoxed for UserService {
    fn search_boxed(&self, input: SearchUserInput) -> BoxFuture<'_, SearchUserOutput> {
        Box::pin(UserService::search(self, input))
    }
}

pub async fn raw_search(service: &UserService, input: SearchUserInput) -> SearchUserOutput {
    service.search(input).await
}

async fn raw_get(
    State(service): State<Arc<UserService>>,
    Query(input): Query<SearchUserInput>,
) -> Json<SearchUserOutput> {
    Json(raw_search(&service, input).await)
}

async fn raw_post(
    State(service): State<Arc<UserService>>,
    Json(input): Json<SearchUserInput>,
) -> Json<SearchUserOutput> {
    Json(raw_search(&service, input).await)
}

pub fn raw_router() -> Router {
    Router::new()
        .route("/api/users/search", get(raw_get).post(raw_post))
        .with_state(Arc::new(UserService))
}

#[controller("/api/users")]
pub struct SearchController {
    service: Arc<UserService>,
}

#[routes]
impl SearchController {
    #[route(path = "/search", methods = [GET, POST])]
    pub async fn search(&self, input: SearchUserInput) -> SearchUserOutput {
        self.service.search(input).await
    }
}

pub fn framework_server() -> Server {
    let mut server = Server::new("127.0.0.1", 0);
    provide!(server, UserService);
    server
        .add_controller::<SearchController>()
        .problem_docs(false);
    server
}

pub async fn framework_router() -> Router {
    framework_server()
        .build_router()
        .await
        .expect("framework router builds")
}

pub fn framework_controller() -> Arc<SearchController> {
    Arc::new(SearchController::new(Arc::new(UserService::new())))
}

pub mod security {
    use super::{SearchUserInput, SearchUserOutput, UserService};
    use std::collections::HashMap;
    use unvs::web::di::BoxFuture;
    use unvs::web::prelude::*;
    use unvs::web::security::AuthorizationRequest;
    use unvs::web::security::{AuthError, bearer_token};
    use unvs::web::{Application, BuildError, GrantedPrivileges};

    #[auth_policy]
    pub struct BenchAuth {
        provider: Arc<dyn AuthenticationProvider>,
    }

    impl BenchAuth {
        pub async fn authenticate(
            &self,
            context: &RequestContext,
        ) -> Result<AuthenticatedIdentity, AppError> {
            self.provider.authenticate(context).await
        }
    }

    #[controller("/api/open")]
    pub struct OpenController {
        service: Arc<UserService>,
    }

    #[routes]
    impl OpenController {
        #[route(path = "/search", methods = [GET])]
        pub async fn search(&self, input: SearchUserInput) -> SearchUserOutput {
            self.service.search(input).await
        }
    }

    #[controller("/api/secure")]
    #[authorize(BenchAuth)]
    pub struct SecureController {
        service: Arc<UserService>,
    }

    #[routes]
    impl SecureController {
        #[route(path = "/search", methods = [GET])]
        #[privileges(READ)]
        pub async fn search(&self, input: SearchUserInput) -> SearchUserOutput {
            self.service.search(input).await
        }
    }

    pub struct LookupAuthentication {
        identities: HashMap<String, AuthenticatedIdentity>,
    }

    pub const LOOKUP_TOKEN: &str = "bench-lookup-token";

    impl Default for LookupAuthentication {
        fn default() -> Self {
            let identity = AuthenticatedIdentity::new("bench", "lookup")
                .with_claim("permissions", serde_json::json!(["users.read"]));
            Self {
                identities: HashMap::from([(LOOKUP_TOKEN.to_owned(), identity)]),
            }
        }
    }

    impl AuthenticationProvider for LookupAuthentication {
        fn authenticate<'a>(
            &'a self,
            context: &'a RequestContext,
        ) -> BoxFuture<'a, Result<AuthenticatedIdentity, AppError>> {
            let result = bearer_token(context)
                .and_then(|token| {
                    self.identities
                        .get(token)
                        .cloned()
                        .ok_or(AuthError::InvalidToken("unknown token"))
                })
                .map_err(AppError::from);
            Box::pin(std::future::ready(result))
        }
    }

    pub struct ReadOnlyAuthorization;

    impl AuthorizationProvider for ReadOnlyAuthorization {
        fn authorize<'a>(
            &'a self,
            _: AuthorizationRequest<'a>,
        ) -> BoxFuture<'a, Result<GrantedPrivileges, AppError>> {
            Box::pin(std::future::ready(Ok(GrantedPrivileges::new(
                PrivilegeFlags::READ,
            ))))
        }
    }

    fn server() -> Server {
        let mut server = Server::new("127.0.0.1", 0);
        server.instance::<dyn AuthorizationProvider>(Arc::new(ReadOnlyAuthorization));
        provide!(server, UserService, BenchAuth);
        server
            .add_controller::<OpenController>()
            .add_controller::<SecureController>()
            .problem_docs(false);
        server
    }

    pub async fn lookup_app() -> Result<Application, BuildError> {
        let mut server = server();
        server.instance::<dyn AuthenticationProvider>(Arc::new(LookupAuthentication::default()));
        server.build().await
    }
}
