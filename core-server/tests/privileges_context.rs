mod support;

use axum::body::Body;
use http::{Method, Request, StatusCode, header};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use tower::ServiceExt;
use unvs::web::di::BoxFuture;
use unvs::web::prelude::*;
use unvs::web::security::{self, AuthError, PolicyRequest, SecurityPolicy};
use unvs::web::{Application, BuildError, EndpointMetadata, PrivilegeMatch, RequestContextInner};

struct MockAuthentication {
    identities: HashMap<String, AuthenticatedIdentity>,
}

impl MockAuthentication {
    fn new() -> Self {
        let mut identities = HashMap::new();
        let mut add = |token: &str, subject: &str, tenant: i64, permissions: Value| {
            identities.insert(
                token.to_owned(),
                AuthenticatedIdentity::new(subject, "mock")
                    .with_claim("permissions", permissions)
                    .with_claim("tenant", tenant.to_string())
                    .with_claim("views", json!(["sales", "ops"])),
            );
        };
        add("reader", "reader", 1, json!(["reports.read"]));
        add(
            "creator",
            "creator",
            1,
            json!(["reports.read", "reports.create"]),
        );
        add("writer", "writer", 1, json!(["reports.write"]));
        add("admin", "admin", 2, json!(["reports.*"]));
        add("global-reader", "global", 3, json!(["*.read"]));
        add(
            "auditor",
            "auditor",
            1,
            json!(["reports.read", "audit:export"]),
        );
        add("nobody", "nobody", 1, json!([]));
        for index in 0..1000 {
            let permissions = if index % 3 == 0 {
                json!(["reports.read"])
            } else {
                json!([])
            };
            add(
                &format!("user-{index}"),
                &format!("user-{index}"),
                index,
                permissions,
            );
        }
        Self { identities }
    }
}

impl AuthenticationProvider for MockAuthentication {
    fn authenticate<'a>(
        &'a self,
        context: &'a RequestContext,
    ) -> BoxFuture<'a, Result<AuthenticatedIdentity, AppError>> {
        Box::pin(async move {
            let token = security::bearer_token(context)?;
            tokio::task::yield_now().await;
            self.identities
                .get(token)
                .cloned()
                .ok_or_else(|| AuthError::InvalidToken("unknown token").into())
        })
    }
}

#[auth_policy]
struct Bearer {
    provider: Arc<dyn AuthenticationProvider>,
}

impl Bearer {
    async fn authenticate(
        &self,
        context: &RequestContext,
    ) -> Result<AuthenticatedIdentity, AppError> {
        self.provider.authenticate(context).await
    }
}

pub struct AppRequestData {
    pub tenant_id: i64,
    pub view_id: Option<String>,
    pub subject: String,
}

#[derive(Default)]
#[injectable]
pub struct AppInitializer(#[no_inject] AtomicUsize);

impl ContextInitializer<AppRequestData> for AppInitializer {
    fn initialize<'a>(
        &'a self,
        context: &'a RequestContext,
    ) -> BoxFuture<'a, Result<AppRequestData, AppError>> {
        Box::pin(async move {
            self.0.fetch_add(1, Ordering::SeqCst);
            if context.header("x-fail-init").is_some() {
                return Err(AppError::from_status(StatusCode::SERVICE_UNAVAILABLE));
            }
            let identity = context.authenticated();
            let tenant_id = identity
                .and_then(|i| i.claim("tenant"))
                .and_then(Value::as_str)
                .and_then(|t| t.parse().ok())
                .unwrap_or(0);
            Ok(AppRequestData {
                tenant_id,
                view_id: context.header("x-view-id").map(str::to_owned),
                subject: identity.map(|i| i.subject().to_owned()).unwrap_or_default(),
            })
        })
    }
}

#[injectable]
pub struct RequireViewAccess;

impl SecurityPolicy for RequireViewAccess {
    const AUTHENTICATES: bool = false;
    const REQUIRES_IDENTITY: bool = true;

    fn evaluate<'a>(&'a self, request: PolicyRequest<'a>) -> BoxFuture<'a, Result<(), AppError>> {
        Box::pin(async move {
            let data = request
                .data::<AppRequestData>()
                .ok_or_else(|| AppError::internal(std::io::Error::other("no request data")))?;
            let Some(view) = data.data().view_id.as_deref() else {
                return Ok(());
            };
            let allowed = request
                .identity()
                .and_then(|i| i.claim("views"))
                .and_then(Value::as_array)
                .is_some_and(|views| views.iter().any(|v| v == view));
            if allowed {
                Ok(())
            } else {
                Err(AppError::forbidden(format!("no access to view `{view}`")))
            }
        })
    }
}

#[injectable]
pub struct ReportService {
    accessor: Arc<RequestContextAccessor<AppRequestData>>,
}

impl ReportService {
    async fn describe(&self) -> Result<String, AppError> {
        let context = self.accessor.current()?;
        tokio::task::yield_now().await;
        Ok(format!(
            "{}@{}",
            context.data().subject,
            context.data().tenant_id
        ))
    }
}

#[controller("/api/reports")]
#[authorize(Bearer)]
#[authorize(RequireViewAccess)]
pub struct ReportsController {
    service: Arc<ReportService>,
}

#[routes]
impl ReportsController {
    #[route(path = "/", methods = [GET])]
    #[privileges]
    pub async fn list_reports(&self, ctx: RequestContext<AppRequestData>) -> Value {
        json!({
            "tenant": ctx.data().tenant_id,
            "view": ctx.data().view_id,
            "controller": ctx.controller_name(),
            "handler": ctx.handler_name(),
        })
    }

    #[route(path = "/", methods = [POST])]
    #[privileges]
    pub async fn create_report(&self) -> &'static str {
        "created"
    }

    #[route(path = "/{id}", methods = [PUT])]
    #[privileges(CREATE | UPDATE)]
    pub async fn upsert(&self, id: u32) -> String {
        id.to_string()
    }

    #[route(path = "/{id}", methods = [DELETE])]
    #[privileges(WRITE)]
    pub async fn purge(&self, id: u32) -> String {
        id.to_string()
    }

    #[route(path = "/export", methods = [GET])]
    #[privileges(READ, "audit:export")]
    pub async fn audit_export(&self) -> &'static str {
        "exported"
    }

    #[route(path = "/peek", methods = [GET])]
    #[privileges(any = READ | EXPORT, "audit:export")]
    pub async fn peek(&self) -> &'static str {
        "peek"
    }

    #[route(path = "/me", methods = [GET])]
    #[privileges(READ)]
    pub async fn me(&self, ctx: RequestContext<AppRequestData>) -> Result<Value, AppError> {
        let described = self.service.describe().await?;
        let endpoint = ctx.endpoint().expect("endpoint");
        Ok(json!({
            "described": described,
            "subject": ctx.current_user()?.subject(),
            "endpoint": endpoint as *const EndpointMetadata as usize,
            "granted": ctx.granted_privileges().map(|g| g.flags().to_string()),
        }))
    }
}

fn server_with(authorizer: support::ClaimsAuthorization) -> Server<AppRequestData> {
    let mut server = Server::<AppRequestData>::new("127.0.0.1", 0);
    server
        .instance::<dyn AuthorizationProvider>(Arc::new(authorizer))
        .instance::<dyn AuthenticationProvider>(Arc::new(MockAuthentication::new()))
        .context_initializer::<AppInitializer>();
    provide!(server, Bearer, RequireViewAccess, ReportService);
    server.add_controller::<ReportsController>();
    server
}

async fn app() -> Application {
    server_with(support::ClaimsAuthorization::new())
        .build()
        .await
        .expect("application")
}

struct Reply {
    status: StatusCode,
    body: Vec<u8>,
}

impl Reply {
    fn json(&self) -> Value {
        serde_json::from_slice(&self.body).unwrap_or(Value::Null)
    }
}

async fn send(
    app: &Application,
    method: Method,
    uri: &str,
    token: &str,
    headers: &[(&str, &str)],
) -> Reply {
    let mut request = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::AUTHORIZATION, format!("Bearer {token}"));
    for (name, value) in headers {
        request = request.header(*name, *value);
    }
    let Ok(response) = app
        .router()
        .oneshot(request.body(Body::empty()).expect("request"))
        .await;
    let (parts, body) = response.into_parts();
    Reply {
        status: parts.status,
        body: body.collect().await.expect("body").to_bytes().to_vec(),
    }
}

#[tokio::test]
async fn inferred_combined_and_custom_privileges_are_enforced() {
    let app = app().await;
    let cases: &[(Method, &str, &str, StatusCode)] = &[
        (Method::GET, "/api/reports", "reader", StatusCode::OK),
        (Method::GET, "/api/reports", "nobody", StatusCode::FORBIDDEN),
        (Method::GET, "/api/reports", "global-reader", StatusCode::OK),
        (
            Method::POST,
            "/api/reports",
            "reader",
            StatusCode::FORBIDDEN,
        ),
        (Method::POST, "/api/reports", "creator", StatusCode::OK),
        (Method::POST, "/api/reports", "writer", StatusCode::OK),
        (
            Method::PUT,
            "/api/reports/1",
            "creator",
            StatusCode::FORBIDDEN,
        ),
        (Method::PUT, "/api/reports/1", "writer", StatusCode::OK),
        (Method::PUT, "/api/reports/1", "admin", StatusCode::OK),
        (
            Method::DELETE,
            "/api/reports/1",
            "creator",
            StatusCode::FORBIDDEN,
        ),
        (Method::DELETE, "/api/reports/1", "writer", StatusCode::OK),
        (
            Method::GET,
            "/api/reports/export",
            "reader",
            StatusCode::FORBIDDEN,
        ),
        (
            Method::GET,
            "/api/reports/export",
            "auditor",
            StatusCode::OK,
        ),
        (
            Method::GET,
            "/api/reports/export",
            "admin",
            StatusCode::FORBIDDEN,
        ),
        (Method::GET, "/api/reports/peek", "reader", StatusCode::OK),
        (Method::GET, "/api/reports/peek", "admin", StatusCode::OK),
        (
            Method::GET,
            "/api/reports/peek",
            "nobody",
            StatusCode::FORBIDDEN,
        ),
        (
            Method::GET,
            "/api/reports/peek",
            "invalid",
            StatusCode::UNAUTHORIZED,
        ),
    ];
    for (method, uri, token, status) in cases {
        let reply = send(&app, method.clone(), uri, token, &[]).await;
        assert_eq!(reply.status, *status, "{method} {uri} as {token}");
    }
    let reply = send(&app, Method::PUT, "/api/reports/1", "creator", &[]).await;
    let detail = reply.json()["detail"]
        .as_str()
        .unwrap_or_default()
        .to_owned();
    assert!(detail.contains("reports.update"), "{detail}");
    assert!(!detail.contains("reports.create"), "{detail}");
    let reply = send(&app, Method::GET, "/api/reports/export", "admin", &[]).await;
    let detail = reply.json()["detail"]
        .as_str()
        .unwrap_or_default()
        .to_owned();
    assert!(detail.contains("audit:export"), "{detail}");
}

#[tokio::test]
async fn endpoint_catalog_matches_the_context_metadata() {
    let app = app().await;
    let endpoints = app.endpoints();
    assert_eq!(endpoints.len(), 7);
    let catalog = <ReportsController as Routes<AppRequestData>>::endpoints();
    assert_eq!(catalog.len(), 7);
    let list = endpoints
        .iter()
        .find(|e| e.handler == "list_reports")
        .expect("list");
    assert_eq!(list.controller, "ReportsController");
    assert_eq!(list.resource, "reports");
    assert_eq!(list.methods, &["GET"]);
    let requirement = list.privileges.as_ref().expect("requirement");
    assert!(requirement.inferred);
    assert_eq!(requirement.flags, PrivilegeFlags::READ);
    let peek = endpoints
        .iter()
        .find(|e| e.handler == "peek")
        .expect("peek");
    let requirement = peek.privileges.as_ref().expect("requirement");
    assert_eq!(requirement.mode, PrivilegeMatch::Any);
    assert_eq!(
        requirement.flags,
        PrivilegeFlags::READ | PrivilegeFlags::EXPORT
    );
    assert_eq!(requirement.custom, &["audit:export"]);
    let purge = endpoints
        .iter()
        .find(|e| e.handler == "purge")
        .expect("purge");
    assert_eq!(
        purge.privileges.as_ref().expect("requirement").flags,
        PrivilegeFlags::WRITE
    );
    let me = endpoints.iter().find(|e| e.handler == "me").expect("me");
    assert!(catalog.iter().any(|e| std::ptr::eq(e, *me)));
    let reply = send(&app, Method::GET, "/api/reports/me", "reader", &[]).await;
    assert_eq!(reply.status, StatusCode::OK);
    let body = reply.json();
    assert_eq!(
        body["endpoint"],
        json!(*me as *const EndpointMetadata as usize)
    );
    assert_eq!(body["subject"], "reader");
    assert_eq!(body["described"], "reader@1");
    assert_eq!(body["granted"], "READ");
    let reply = send(&app, Method::GET, "/api/reports", "admin", &[]).await;
    assert_eq!(reply.json()["controller"], "ReportsController");
    assert_eq!(reply.json()["handler"], "list_reports");
    let routes = app.routes();
    let route = routes
        .iter()
        .find(|r| r.path == "/api/reports/{id}" && r.method == Method::DELETE)
        .expect("route");
    assert!(std::ptr::eq(route.endpoint.expect("endpoint"), *purge));
}

#[tokio::test]
async fn typed_context_data_reaches_handlers_policies_and_services() {
    let app = app().await;
    let reply = send(
        &app,
        Method::GET,
        "/api/reports",
        "admin",
        &[("x-view-id", "sales")],
    )
    .await;
    assert_eq!(reply.status, StatusCode::OK);
    assert_eq!(reply.json()["tenant"], 2);
    assert_eq!(reply.json()["view"], "sales");
    let reply = send(
        &app,
        Method::GET,
        "/api/reports",
        "admin",
        &[("x-view-id", "finance")],
    )
    .await;
    assert_eq!(reply.status, StatusCode::FORBIDDEN);
    assert!(
        reply.json()["detail"]
            .as_str()
            .unwrap_or_default()
            .contains("finance")
    );
}

#[tokio::test]
async fn initializer_failures_fail_closed_before_the_handler() {
    let app = app().await;
    let initializer = app.graph().get::<AppInitializer>().expect("initializer");
    let before = initializer.0.load(Ordering::SeqCst);
    let reply = send(&app, Method::GET, "/api/reports", "invalid", &[]).await;
    assert_eq!(reply.status, StatusCode::UNAUTHORIZED);
    assert_eq!(initializer.0.load(Ordering::SeqCst), before);
    let reply = send(
        &app,
        Method::GET,
        "/api/reports",
        "admin",
        &[("x-fail-init", "1")],
    )
    .await;
    assert_eq!(reply.status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(initializer.0.load(Ordering::SeqCst), before + 1);
}

#[tokio::test]
async fn thousand_concurrent_requests_keep_identity_data_and_privileges_apart() {
    let app = app().await;
    let before = app.graph().stats();
    let reads = app.config().reads();
    let mut tasks = Vec::new();
    for index in 0..1000 {
        let router = app.router();
        tasks.push(tokio::spawn(async move {
            let request = Request::get("/api/reports/me")
                .header(header::AUTHORIZATION, format!("Bearer user-{index}"))
                .body(Body::empty())
                .expect("request");
            let Ok(response) = router.oneshot(request).await;
            let status = response.status();
            let body = response
                .into_body()
                .collect()
                .await
                .expect("body")
                .to_bytes();
            (
                index,
                status,
                serde_json::from_slice::<Value>(&body).unwrap_or(Value::Null),
            )
        }));
    }
    for task in tasks {
        let (index, status, body) = task.await.expect("task");
        if index % 3 == 0 {
            assert_eq!(status, StatusCode::OK, "user-{index}");
            assert_eq!(body["subject"], format!("user-{index}"));
            assert_eq!(body["described"], format!("user-{index}@{index}"));
            assert_eq!(body["granted"], "READ");
        } else {
            assert_eq!(status, StatusCode::FORBIDDEN, "user-{index}");
        }
    }
    let after = app.graph().stats();
    assert_eq!(after.constructions, before.constructions);
    assert_eq!(after.resolutions, before.resolutions);
    assert_eq!(app.config().reads(), reads);
}

#[tokio::test]
async fn direct_handles_and_accessors_share_one_request_state() {
    struct NoDefault {
        value: u32,
    }
    let context = RequestContext::builder()
        .data(NoDefault { value: 41 })
        .build()
        .expect("context");
    let accessor = RequestContextAccessor::<NoDefault>::typed();
    assert!(!accessor.is_available());
    let base = context.base();
    let seen = RequestContextAccessor::scope(base.clone(), async {
        let current = accessor.current().expect("current");
        assert!(current.same_request(&context));
        let spawned = accessor
            .spawn(async {
                RequestContextAccessor::<NoDefault>::typed()
                    .current()
                    .map(|c| c.data().value + 1)
            })
            .expect("spawn");
        spawned.await.expect("join").expect("context in task")
    })
    .await;
    assert_eq!(seen, 42);
    assert!(context.typed::<String>().is_none());
    let inner: &RequestContextInner = &context;
    assert!(inner.has_data());
}

#[tokio::test]
async fn build_fails_before_listening_on_inconsistent_security() {
    let mut server = Server::<AppRequestData>::new("127.0.0.1", 0);
    server
        .instance::<dyn AuthorizationProvider>(Arc::new(support::ClaimsAuthorization::new()))
        .instance::<dyn AuthenticationProvider>(Arc::new(MockAuthentication::new()));
    provide!(server, Bearer, RequireViewAccess, ReportService);
    server.add_controller::<ReportsController>();
    match server.build().await {
        Err(BuildError::Context { reason }) => assert!(reason.contains("initializer"), "{reason}"),
        Err(other) => panic!("unexpected error: {other}"),
        Ok(_) => panic!("missing initializer must fail the build"),
    }

    #[controller("/api/loose")]
    #[authorize(Bearer)]
    pub struct LooseController;

    #[routes]
    impl LooseController {
        #[route(path = "/", methods = [GET])]
        pub async fn open(&self) -> &'static str {
            "open"
        }
    }

    let mut server = server_with(support::ClaimsAuthorization::new().requiring_privileges());
    server.add_controller::<LooseController>();
    match server.build().await {
        Err(BuildError::Security { controller, reason }) => {
            assert_eq!(controller, "LooseController");
            assert!(reason.contains("`open`"), "{reason}");
        }
        Err(other) => panic!("unexpected error: {other}"),
        Ok(_) => panic!("require_privileges must reject endpoints without #[privileges]"),
    }
    let mut server = server_with(support::ClaimsAuthorization::new());
    server.add_controller::<LooseController>();
    assert!(server.build().await.is_ok());
}
