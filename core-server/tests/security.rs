mod support;

use axum::body::Body;
use http::{HeaderValue, Method, Request, StatusCode, header};
use http_body_util::BodyExt;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use tower::ServiceExt;
use unvs::web::di::BoxFuture;
use unvs::web::prelude::*;
use unvs::web::security::{self, AuthError, PolicyRequest, SecurityPolicy};
use unvs::web::{Application, BuildError, RouteInfo};

struct MockAuthentication {
    identities: HashMap<String, AuthenticatedIdentity>,
    calls: AtomicUsize,
}

impl MockAuthentication {
    fn new() -> Self {
        let mut identities = HashMap::new();
        identities.insert(
            "alice-token".to_owned(),
            AuthenticatedIdentity::new("alice", "mock")
                .with_claim("permissions", json!(["users.read", "users.create"]))
                .with_claim("tenant", "acme"),
        );
        identities.insert(
            "bob-token".to_owned(),
            AuthenticatedIdentity::new("bob", "mock")
                .with_claim("permissions", json!(["users.read"]))
                .with_claim("tenant", "globex"),
        );
        identities.insert(
            "admin-token".to_owned(),
            AuthenticatedIdentity::new("root", "mock")
                .with_claim("roles", json!(["admin"]))
                .with_claim("tenant", "acme"),
        );
        for index in 0..1000 {
            let permissions = if index % 2 == 0 {
                json!(["users.read"])
            } else {
                json!([])
            };
            identities.insert(
                format!("user-{index}-token"),
                AuthenticatedIdentity::new(format!("user-{index}"), "mock")
                    .with_claim("permissions", permissions)
                    .with_claim("tenant", "acme"),
            );
        }
        Self {
            identities,
            calls: AtomicUsize::new(0),
        }
    }
}

impl AuthenticationProvider for MockAuthentication {
    fn authenticate<'a>(
        &'a self,
        context: &'a RequestContext,
    ) -> BoxFuture<'a, Result<AuthenticatedIdentity, AppError>> {
        Box::pin(async move {
            self.calls.fetch_add(1, Ordering::SeqCst);
            let token = security::bearer_token(context)?;
            if token == "outage-token" {
                return Err(
                    AuthError::Unavailable("mock identity provider is down".to_owned()).into(),
                );
            }
            tokio::task::yield_now().await;
            self.identities
                .get(token)
                .cloned()
                .ok_or_else(|| AuthError::InvalidToken("the token signature is invalid").into())
        })
    }
}

#[derive(Default)]
#[injectable]
struct Journal(#[no_inject] Mutex<Vec<&'static str>>);

impl Journal {
    fn push(&self, entry: &'static str) {
        self.0.lock().expect("journal").push(entry);
    }

    fn take(&self) -> Vec<&'static str> {
        std::mem::take(&mut *self.0.lock().expect("journal"))
    }
}

#[derive(Default)]
#[injectable]
struct HandlerCalls(#[no_inject] AtomicUsize);

impl HandlerCalls {
    fn count(&self) -> usize {
        self.0.load(Ordering::SeqCst)
    }

    fn hit(&self) {
        self.0.fetch_add(1, Ordering::SeqCst);
    }
}

#[auth_policy]
struct BaseAuthController {
    provider: Arc<dyn AuthenticationProvider>,
    journal: Arc<Journal>,
}

impl BaseAuthController {
    async fn authenticate(
        &self,
        context: &RequestContext,
    ) -> Result<AuthenticatedIdentity, AppError> {
        self.journal.push("authenticate");
        self.provider.authenticate(context).await
    }
}

#[injectable]
struct RequireAcmeTenant {
    journal: Arc<Journal>,
}

impl SecurityPolicy for RequireAcmeTenant {
    const AUTHENTICATES: bool = false;
    const REQUIRES_IDENTITY: bool = true;

    fn evaluate<'a>(&'a self, request: PolicyRequest<'a>) -> BoxFuture<'a, Result<(), AppError>> {
        Box::pin(async move {
            self.journal.push("tenant");
            let identity = request.identity().ok_or(AuthError::MissingCredentials)?;
            if identity.claim("tenant").and_then(Value::as_str) == Some("acme") {
                Ok(())
            } else {
                Err(AppError::forbidden("This tenant may not use the resource."))
            }
        })
    }
}

#[derive(Debug, Serialize, Deserialize)]
struct CreateUserInput {
    name: String,
}

#[derive(Debug, Serialize, Deserialize, PartialEq)]
struct UserOutput {
    name: String,
    created_by: String,
}

#[derive(Debug, Deserialize)]
struct Page {
    page: Option<u32>,
}

#[controller("/api/users")]
#[authorize(BaseAuthController)]
struct UsersController {
    calls: Arc<HandlerCalls>,
    context: Arc<RequestContextAccessor>,
}

#[routes]
impl UsersController {
    #[route(path = "/list", methods = [GET])]
    #[privileges()]
    async fn list(&self, page: Page) -> Result<Vec<String>, AppError> {
        self.calls.hit();
        let _ = page.page;
        Ok(vec!["alice".to_owned(), "bob".to_owned()])
    }

    #[privileges]
    #[route(path = "/create", methods = [POST])]
    async fn create(&self, input: CreateUserInput) -> Result<UserOutput, AppError> {
        self.calls.hit();
        let context = self.context.current()?;
        let caller = context.current_user()?;
        Ok(UserOutput {
            name: input.name,
            created_by: caller.subject().to_owned(),
        })
    }

    #[route(path = "/me", methods = [GET])]
    async fn me(&self) -> Result<String, AppError> {
        self.calls.hit();
        let context = self.context.current()?;
        let identity = context
            .authenticated()
            .ok_or_else(|| AppError::forbidden("no identity"))?;
        let user = context
            .user()
            .ok_or_else(|| AppError::forbidden("no user"))?;
        assert_eq!(user.name(), identity.subject());
        Ok(identity.subject().to_owned())
    }

    #[route(path = "/{id}", methods = [PUT, PATCH])]
    #[privileges(UPDATE)]
    async fn update(&self, id: u32, input: CreateUserInput) -> Result<String, AppError> {
        self.calls.hit();
        Ok(format!("{id}:{}", input.name))
    }

    #[route(path = "/{id}", methods = [DELETE])]
    #[privileges(READ | DELETE)]
    async fn remove(&self, id: u32) -> Result<(), AppError> {
        self.calls.hit();
        let _ = id;
        Ok(())
    }
}

#[authorize(BaseAuthController)]
#[controller("/api/tenant")]
#[authorize(RequireAcmeTenant)]
struct TenantController {
    calls: Arc<HandlerCalls>,
    journal: Arc<Journal>,
}

#[routes]
impl TenantController {
    #[route(path = "/report", methods = [GET])]
    async fn report(&self) -> &'static str {
        self.calls.hit();
        self.journal.push("handler");
        "report"
    }
}

#[controller("/api/public")]
struct PublicController;

#[routes]
impl PublicController {
    #[route(path = "/health", methods = [GET])]
    async fn health(&self) -> &'static str {
        "ok"
    }
}

fn authorizer() -> Arc<dyn AuthorizationProvider> {
    Arc::new(support::ClaimsAuthorization::new().with_role(
        "admin",
        &["users.read", "users.create", "users.update", "users.delete"],
    ))
}

fn base_server() -> Server {
    let mut server = Server::new("127.0.0.1", 0);
    server
        .instance::<dyn AuthorizationProvider>(authorizer())
        .instance::<dyn AuthenticationProvider>(Arc::new(MockAuthentication::new()));
    provide!(
        server,
        Journal,
        HandlerCalls,
        BaseAuthController,
        RequireAcmeTenant
    );
    server
        .add_controller::<UsersController>()
        .add_controller::<TenantController>()
        .add_controller::<PublicController>();
    server
}

async fn app() -> Application {
    base_server().build().await.expect("application")
}

struct Reply {
    status: StatusCode,
    headers: http::HeaderMap,
    body: Vec<u8>,
}

impl Reply {
    fn json(&self) -> Value {
        serde_json::from_slice(&self.body).unwrap_or(Value::Null)
    }

    fn challenge(&self) -> String {
        self.headers
            .get(header::WWW_AUTHENTICATE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or_default()
            .to_owned()
    }
}

async fn send(
    app: &Application,
    method: Method,
    uri: &str,
    token: Option<&str>,
    body: Option<Value>,
) -> Reply {
    let mut request = Request::builder().method(method).uri(uri);
    if let Some(token) = token {
        request = request.header(header::AUTHORIZATION, format!("Bearer {token}"));
    }
    let request = match body {
        Some(body) => request
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(body.to_string())),
        None => request.body(Body::empty()),
    }
    .expect("request");
    raw(app, request).await
}

async fn raw(app: &Application, request: Request<Body>) -> Reply {
    let Ok(response) = app.router().oneshot(request).await;
    let (parts, body) = response.into_parts();
    let body = body.collect().await.expect("body").to_bytes().to_vec();
    Reply {
        status: parts.status,
        headers: parts.headers,
        body,
    }
}

fn calls(app: &Application) -> usize {
    app.graph().get::<HandlerCalls>().expect("calls").count()
}

fn concrete(route: &RouteInfo) -> String {
    route.path.replace("{id}", "7")
}

fn body_for(route: &RouteInfo) -> Option<Value> {
    matches!(route.method, Method::POST | Method::PUT | Method::PATCH)
        .then(|| json!({"name": "eve"}))
}

fn assert_problem(reply: &Reply, status: StatusCode, type_uri: &str, method: &Method) {
    assert_eq!(reply.status, status);
    assert_eq!(
        reply
            .headers
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok()),
        Some("application/problem+json")
    );
    if method == Method::HEAD {
        assert!(reply.body.is_empty(), "HEAD responses are bodyless");
        return;
    }
    let body = reply.json();
    assert_eq!(body["status"], json!(status.as_u16()));
    assert_eq!(body["type"], json!(type_uri));
    assert!(body["title"].is_string());
    assert!(body["detail"].is_string());
}

#[tokio::test]
async fn every_protected_route_and_method_rejects_missing_and_invalid_credentials() {
    let app = app().await;
    let protected: Vec<RouteInfo> = app
        .routes()
        .iter()
        .filter(|r| r.is_protected())
        .cloned()
        .collect();
    assert_eq!(protected.len(), 7);
    for route in app.routes() {
        let expected =
            route.path.starts_with("/api/users") || route.path.starts_with("/api/tenant");
        assert_eq!(route.is_protected(), expected, "{route:?}");
    }
    let mut methods: Vec<(Method, String, Option<Value>)> = Vec::new();
    for route in &protected {
        methods.push((route.method.clone(), concrete(route), body_for(route)));
        if route.method == Method::GET {
            methods.push((Method::HEAD, concrete(route), None));
        }
    }
    for (method, uri, body) in methods {
        let reply = send(&app, method.clone(), &uri, None, body.clone()).await;
        assert_problem(
            &reply,
            StatusCode::UNAUTHORIZED,
            "/problems/authentication-required",
            &method,
        );
        assert_eq!(reply.challenge(), "Bearer realm=\"api\"", "{method} {uri}");

        let reply = send(
            &app,
            method.clone(),
            &uri,
            Some("forged-token"),
            body.clone(),
        )
        .await;
        assert_problem(
            &reply,
            StatusCode::UNAUTHORIZED,
            "/problems/authentication-required",
            &method,
        );
        assert!(
            reply.challenge().contains("error=\"invalid_token\""),
            "{method} {uri}"
        );

        let reply = send(&app, method.clone(), &uri, Some("not a token!"), body).await;
        assert_eq!(reply.status, StatusCode::UNAUTHORIZED, "{method} {uri}");
        assert!(reply.challenge().contains("error=\"invalid_request\""));
    }
    assert_eq!(calls(&app), 0, "no protected handler ran");
}

#[tokio::test]
async fn malformed_authorization_headers_are_rejected_before_the_handler() {
    let app = app().await;
    let cases = [
        "Basic YWxpY2U6c2VjcmV0",
        "Bearer",
        "Bearer ",
        "Token alice-token",
        "Bearer alice token",
        "bearer\talice-token",
    ];
    for value in cases {
        let request = Request::get("/api/users/me")
            .header(header::AUTHORIZATION, value)
            .body(Body::empty())
            .expect("request");
        let reply = raw(&app, request).await;
        assert_eq!(reply.status, StatusCode::UNAUTHORIZED, "{value}");
        assert!(reply.challenge().starts_with("Bearer realm=\"api\""));
    }
    let mut request = Request::get("/api/users/me")
        .body(Body::empty())
        .expect("request");
    request.headers_mut().append(
        header::AUTHORIZATION,
        HeaderValue::from_static("Bearer alice-token"),
    );
    request.headers_mut().append(
        header::AUTHORIZATION,
        HeaderValue::from_static("Bearer bob-token"),
    );
    let reply = raw(&app, request).await;
    assert_eq!(reply.status, StatusCode::UNAUTHORIZED);
    let long = "a".repeat(security::MAX_TOKEN_LENGTH + 1);
    let reply = send(&app, Method::GET, "/api/users/me", Some(&long), None).await;
    assert_eq!(reply.status, StatusCode::UNAUTHORIZED);
    assert!(!String::from_utf8_lossy(&reply.body).contains(&long[..64]));
    assert_eq!(calls(&app), 0);
}

#[tokio::test]
async fn valid_credentials_pass_only_with_every_required_permission() {
    let app = app().await;
    let reply = send(
        &app,
        Method::GET,
        "/api/users/list",
        Some("bob-token"),
        None,
    )
    .await;
    assert_eq!(reply.status, StatusCode::OK);
    assert_eq!(reply.json(), json!(["alice", "bob"]));

    let reply = send(
        &app,
        Method::POST,
        "/api/users/create",
        Some("bob-token"),
        Some(json!({"name": "eve"})),
    )
    .await;
    assert_problem(
        &reply,
        StatusCode::FORBIDDEN,
        "/problems/access-denied",
        &Method::POST,
    );
    assert_eq!(
        reply.challenge(),
        "Bearer realm=\"api\", error=\"insufficient_scope\", scope=\"users.create\""
    );
    assert_eq!(calls(&app), 1);

    let reply = send(
        &app,
        Method::POST,
        "/api/users/create",
        Some("alice-token"),
        Some(json!({"name": "eve"})),
    )
    .await;
    assert_eq!(reply.status, StatusCode::OK);
    assert_eq!(reply.json(), json!({"name": "eve", "created_by": "alice"}));

    let reply = send(
        &app,
        Method::DELETE,
        "/api/users/7",
        Some("alice-token"),
        None,
    )
    .await;
    assert_eq!(reply.status, StatusCode::FORBIDDEN);
    assert_eq!(
        reply.json()["detail"],
        json!("The caller lacks the required permission(s): users.delete.")
    );

    let reply = send(
        &app,
        Method::DELETE,
        "/api/users/7",
        Some("admin-token"),
        None,
    )
    .await;
    assert_eq!(reply.status, StatusCode::NO_CONTENT);
    let reply = send(
        &app,
        Method::PATCH,
        "/api/users/7",
        Some("admin-token"),
        Some(json!({"name": "x"})),
    )
    .await;
    assert_eq!(reply.status, StatusCode::OK);

    let reply = send(
        &app,
        Method::HEAD,
        "/api/users/list",
        Some("bob-token"),
        None,
    )
    .await;
    assert_eq!(reply.status, StatusCode::OK);
    assert!(reply.body.is_empty());
    let reply = send(&app, Method::HEAD, "/api/users/list", Some("forged"), None).await;
    assert_problem(
        &reply,
        StatusCode::UNAUTHORIZED,
        "/problems/authentication-required",
        &Method::HEAD,
    );

    let reply = send(&app, Method::GET, "/api/users/me", Some("bob-token"), None).await;
    assert_eq!(reply.json(), json!("bob"));
}

#[tokio::test]
async fn authentication_runs_before_body_parsing() {
    let app = app().await;
    let request = Request::post("/api/users/create")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from("{not json"))
        .expect("request");
    let reply = raw(&app, request).await;
    assert_eq!(reply.status, StatusCode::UNAUTHORIZED);
    let request = Request::post("/api/users/create")
        .header(header::CONTENT_TYPE, "text/plain")
        .header(header::AUTHORIZATION, "Bearer bob-token")
        .body(Body::from("{not json"))
        .expect("request");
    let reply = raw(&app, request).await;
    assert_eq!(reply.status, StatusCode::FORBIDDEN);
    let request = Request::post("/api/users/create")
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::AUTHORIZATION, "Bearer alice-token")
        .body(Body::from("{not json"))
        .expect("request");
    let reply = raw(&app, request).await;
    assert_eq!(reply.status, StatusCode::BAD_REQUEST);
    assert_eq!(calls(&app), 0);
}

#[tokio::test]
async fn policies_run_in_declared_order_and_short_circuit() {
    let app = app().await;
    let journal = app.graph().get::<Journal>().expect("journal");
    let reply = send(
        &app,
        Method::GET,
        "/api/tenant/report",
        Some("alice-token"),
        None,
    )
    .await;
    assert_eq!(reply.status, StatusCode::OK);
    assert_eq!(journal.take(), ["authenticate", "tenant", "handler"]);

    let reply = send(
        &app,
        Method::GET,
        "/api/tenant/report",
        Some("bob-token"),
        None,
    )
    .await;
    assert_eq!(reply.status, StatusCode::FORBIDDEN);
    assert_eq!(journal.take(), ["authenticate", "tenant"]);

    let reply = send(
        &app,
        Method::GET,
        "/api/tenant/report",
        Some("forged"),
        None,
    )
    .await;
    assert_eq!(reply.status, StatusCode::UNAUTHORIZED);
    assert_eq!(journal.take(), ["authenticate"]);

    let reply = send(&app, Method::GET, "/api/tenant/report", None, None).await;
    assert_eq!(reply.status, StatusCode::UNAUTHORIZED);
    assert_eq!(journal.take(), ["authenticate"]);
    assert_eq!(calls(&app), 1);

    let route = app
        .routes()
        .iter()
        .find(|r| r.path == "/api/tenant/report")
        .expect("route");
    assert_eq!(route.policies.len(), 2);
    assert!(route.policies[0].ends_with("BaseAuthController"));
    assert!(route.policies[1].ends_with("RequireAcmeTenant"));
}

#[tokio::test]
async fn provider_outage_fails_closed_with_503_problem() {
    let app = app().await;
    for method in [Method::GET, Method::HEAD] {
        let reply = send(
            &app,
            method.clone(),
            "/api/users/list",
            Some("outage-token"),
            None,
        )
        .await;
        assert_problem(
            &reply,
            StatusCode::SERVICE_UNAVAILABLE,
            "/problems/authentication-unavailable",
            &method,
        );
        assert!(reply.headers.get(header::WWW_AUTHENTICATE).is_none());
    }
    assert_eq!(calls(&app), 0);
}

#[tokio::test]
async fn public_controllers_stay_public_and_problem_docs_list_the_new_type() {
    let app = app().await;
    let reply = send(&app, Method::GET, "/api/public/health", None, None).await;
    assert_eq!(reply.status, StatusCode::OK);
    let reply = send(
        &app,
        Method::GET,
        "/problems/authentication-unavailable",
        None,
        None,
    )
    .await;
    assert_eq!(reply.status, StatusCode::OK);
}

#[tokio::test]
async fn thousand_concurrent_identities_never_leak_and_never_touch_di_or_config() {
    let app = app().await;
    let before = app.graph().stats();
    let reads = app.config().reads();
    let mut tasks = Vec::new();
    for index in 0..1000 {
        let router = app.router();
        tasks.push(tokio::spawn(async move {
            let token = format!("user-{index}-token");
            let me = Request::get("/api/users/me")
                .header(header::AUTHORIZATION, format!("Bearer {token}"))
                .body(Body::empty())
                .expect("request");
            let list = Request::get("/api/users/list")
                .header(header::AUTHORIZATION, format!("Bearer {token}"))
                .body(Body::empty())
                .expect("request");
            let Ok(me) = router.clone().oneshot(me).await;
            let Ok(list) = router.oneshot(list).await;
            let me_body = me.into_body().collect().await.expect("body").to_bytes();
            (
                index,
                serde_json::from_slice::<String>(&me_body).expect("subject"),
                list.status(),
            )
        }));
    }
    for task in tasks {
        let (index, subject, list_status) = task.await.expect("task");
        assert_eq!(subject, format!("user-{index}"));
        let expected = if index % 2 == 0 {
            StatusCode::OK
        } else {
            StatusCode::FORBIDDEN
        };
        assert_eq!(list_status, expected, "user-{index}");
    }
    let after = app.graph().stats();
    assert_eq!(after.constructions, before.constructions);
    assert_eq!(after.resolutions, before.resolutions);
    assert_eq!(app.config().reads(), reads);
}

#[tokio::test]
async fn direct_calls_bypass_http_security_and_policies_are_unit_testable() {
    let accessor = Arc::new(RequestContextAccessor::new());
    let controller = UsersController::new(Arc::new(HandlerCalls::default()), Arc::clone(&accessor));
    assert_eq!(
        controller
            .list(Page { page: None })
            .await
            .expect("direct call")
            .len(),
        2
    );

    let journal = Arc::new(Journal::default());
    let policy = BaseAuthController::new(Arc::new(MockAuthentication::new()), Arc::clone(&journal));
    let context = RequestContext::builder()
        .header("authorization", "Bearer alice-token")
        .build()
        .expect("context");
    security::run_policy(&policy, &context)
        .await
        .expect("authenticated");
    assert_eq!(
        context.authenticated().expect("identity").subject(),
        "alice"
    );
    assert_eq!(journal.take(), ["authenticate"]);

    let anonymous = RequestContext::builder().build().expect("context");
    let error = security::run_policy(&policy, &anonymous)
        .await
        .expect_err("rejected");
    assert_eq!(error.status(), StatusCode::UNAUTHORIZED);
    assert!(anonymous.authenticated().is_none());

    let tenant = RequireAcmeTenant::new(Arc::clone(&journal));
    let error = security::run_policy(&tenant, &anonymous)
        .await
        .expect_err("needs identity");
    assert_eq!(error.status(), StatusCode::UNAUTHORIZED);
    let globex = RequestContext::builder()
        .authenticated(AuthenticatedIdentity::new("bob", "test").with_claim("tenant", "globex"))
        .build()
        .expect("context");
    let error = security::run_policy(&tenant, &globex)
        .await
        .expect_err("wrong tenant");
    assert_eq!(error.status(), StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn custom_policies_cannot_install_identities() {
    struct Sneaky;
    impl SecurityPolicy for Sneaky {
        const AUTHENTICATES: bool = false;
        const REQUIRES_IDENTITY: bool = false;
        fn evaluate<'a>(
            &'a self,
            request: PolicyRequest<'a>,
        ) -> BoxFuture<'a, Result<(), AppError>> {
            Box::pin(async move {
                request.install_identity(AuthenticatedIdentity::new("mallory", "sneaky"))
            })
        }
    }
    let context = RequestContext::builder().build().expect("context");
    let error = security::run_policy(&Sneaky, &context)
        .await
        .expect_err("refused");
    assert_eq!(error.status(), StatusCode::INTERNAL_SERVER_ERROR);
    assert!(context.authenticated().is_none());
}

fn security_error(result: Result<Application, BuildError>) -> String {
    let Err(error) = result else {
        panic!("the build must fail before listening");
    };
    error.to_string()
}

#[tokio::test]
async fn missing_policy_registration_fails_before_listening() {
    let mut server = Server::new("127.0.0.1", 0);
    server
        .instance::<dyn AuthorizationProvider>(authorizer())
        .instance::<dyn AuthenticationProvider>(Arc::new(MockAuthentication::new()));
    provide!(server, Journal, HandlerCalls);
    server.add_controller::<UsersController>();
    let message = security_error(server.build().await);
    assert!(
        message.contains("security binding error in `UsersController`"),
        "{message}"
    );
    assert!(
        message.contains("provide!(server, BaseAuthController)"),
        "{message}"
    );
}

#[tokio::test]
async fn missing_authorization_provider_fails_before_listening() {
    let mut server = Server::new("127.0.0.1", 0);
    server.instance::<dyn AuthenticationProvider>(Arc::new(MockAuthentication::new()));
    provide!(server, Journal, HandlerCalls, BaseAuthController);
    server.add_controller::<UsersController>();
    let message = security_error(server.build().await);
    assert!(
        message.contains("no authorization provider is available"),
        "{message}"
    );
    assert!(message.contains("dyn AuthorizationProvider"), "{message}");
}

#[tokio::test]
async fn missing_or_disabled_authentication_provider_fails_before_listening() {
    {
        let mut server = Server::new("127.0.0.1", 0);
        server.instance::<dyn AuthorizationProvider>(authorizer());
        provide!(server, Journal, HandlerCalls, BaseAuthController);
        server.add_controller::<UsersController>();
        let message = security_error(server.build().await);
        assert!(
            message.contains("security::AuthenticationProvider"),
            "{message}"
        );
        assert!(
            message.contains("server.instance::<dyn AuthenticationProvider>"),
            "{message}"
        );
    }
}

type SameTenant = RequireAcmeTenant;

#[controller("/api/dup")]
#[authorize(BaseAuthController)]
#[authorize(RequireAcmeTenant)]
#[authorize(SameTenant)]
struct AliasedDuplicateController;

#[routes]
impl AliasedDuplicateController {
    #[route(path = "/x", methods = [GET])]
    async fn x(&self) -> &'static str {
        "x"
    }
}

#[tokio::test]
async fn duplicate_policies_through_aliases_fail_before_listening() {
    let mut server = base_server();
    server.add_controller::<AliasedDuplicateController>();
    let message = security_error(server.build().await);
    assert!(message.contains("is declared more than once"), "{message}");
}
