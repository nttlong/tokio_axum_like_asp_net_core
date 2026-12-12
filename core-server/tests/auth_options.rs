mod support;

use axum::body::Body;
use http::{Request, StatusCode, header};
use http_body_util::BodyExt;
use std::sync::atomic::{AtomicUsize, Ordering};
use tower::ServiceExt;
use unvs::web::di::BoxFuture;
use unvs::web::prelude::*;
use unvs::web::security::{AuthError, PolicyRequest, SecurityPolicy, bearer_token};
use unvs::web::{Application, BuildError};

pub struct UserClaim {
    pub username: String,
    pub role: String,
}

impl IntoIdentity for UserClaim {
    fn identity(&self) -> AuthenticatedIdentity {
        AuthenticatedIdentity::new(&self.username, "Bearer")
            .with_claim("roles", serde_json::json!([self.role]))
    }
}

#[injectable]
pub struct Calls {
    #[no_inject]
    count: AtomicUsize,
}

#[injectable]
pub struct ApiAuth {
    calls: Arc<Calls>,
}

impl AuthMiddleware for ApiAuth {
    type Claims = UserClaim;

    async fn authenticate(&self, context: &RequestContext) -> Result<UserClaim, AppError> {
        self.calls.count.fetch_add(1, Ordering::SeqCst);
        match bearer_token(context)? {
            "user-token" => Ok(UserClaim {
                username: "ann".to_owned(),
                role: "admin".to_owned(),
            }),
            _ => Err(AuthError::InvalidToken("unknown token").into()),
        }
    }
}

#[controller("/api")]
pub struct Api;

#[routes]
impl Api {
    #[route(path = "/me", methods = [GET, POST])]
    async fn me(&self, user: Claims<UserClaim>) -> String {
        format!("{}:{}", user.username, user.role)
    }

    #[route(path = "/ping", methods = [GET])]
    #[public]
    async fn ping(&self) -> &'static str {
        "pong"
    }

    #[route(path = "/users", methods = [GET])]
    #[privileges(READ)]
    async fn read_users(&self) -> &'static str {
        "users"
    }
}

#[controller("/health")]
#[public]
pub struct Health;

#[routes]
impl Health {
    #[route(path = "/", methods = [GET])]
    async fn health(&self) -> &'static str {
        "ok"
    }
}

#[controller("/admin")]
pub struct Admin;

impl AuthController for Admin {
    type Claims = AuthenticatedIdentity;

    async fn authenticate(
        &self,
        context: &RequestContext,
    ) -> Result<AuthenticatedIdentity, AppError> {
        match bearer_token(context)? {
            "admin-token" => Ok(AuthenticatedIdentity::new("root", "Bearer")),
            _ => Err(AuthError::InvalidToken("not an admin token").into()),
        }
    }
}

#[routes]
impl Admin {
    #[route(path = "/whoami", methods = [GET])]
    async fn whoami(&self, user: Claims<AuthenticatedIdentity>) -> String {
        user.subject().to_owned()
    }

    #[route(path = "/open", methods = [GET])]
    #[public]
    async fn open(&self) -> &'static str {
        "open"
    }
}

fn server() -> Server {
    let mut server = Server::new("127.0.0.1", 0);
    server.instance::<dyn AuthorizationProvider>(Arc::new(
        support::ClaimsAuthorization::new().with_role("admin", &["api.read"]),
    ));
    provide!(server, Calls);
    server.use_auth::<ApiAuth>();
    server
        .add_controller::<Api>()
        .add_controller::<Health>()
        .add_controller::<Admin>();
    server
}

async fn get(app: &Application, method: &str, uri: &str, token: Option<&str>) -> (StatusCode, String) {
    let mut request = Request::builder().method(method).uri(uri);
    if let Some(token) = token {
        request = request.header(header::AUTHORIZATION, format!("Bearer {token}"));
    }
    let request = if method == "POST" {
        request
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from("{not json"))
    } else {
        request.body(Body::empty())
    }
    .expect("request");
    let Ok(response) = app.router().oneshot(request).await;
    let status = response.status();
    let body = response.into_body().collect().await.expect("body").to_bytes();
    (status, String::from_utf8_lossy(&body).into_owned())
}

fn auth_calls(app: &Application) -> usize {
    app.graph().get::<Calls>().expect("calls").count.load(Ordering::SeqCst)
}

#[tokio::test]
async fn middleware_protects_every_handler_and_passes_claims() {
    let app = server().build().await.expect("app");
    assert_eq!(get(&app, "GET", "/api/me", None).await.0, StatusCode::UNAUTHORIZED);
    assert_eq!(
        get(&app, "GET", "/api/me", Some("wrong")).await.0,
        StatusCode::UNAUTHORIZED
    );
    let (status, body) = get(&app, "GET", "/api/me", Some("user-token")).await;
    assert_eq!(status, StatusCode::OK);
    assert!(body.contains("ann:admin"), "{body}");
}

#[tokio::test]
async fn middleware_runs_before_the_body_is_parsed() {
    let app = server().build().await.expect("app");
    assert_eq!(get(&app, "POST", "/api/me", None).await.0, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn public_routes_and_controllers_skip_the_middleware() {
    let app = server().build().await.expect("app");
    assert_eq!(get(&app, "GET", "/api/ping", None).await, (StatusCode::OK, "\"pong\"".to_owned()));
    assert_eq!(get(&app, "GET", "/health", None).await.0, StatusCode::OK);
    assert_eq!(get(&app, "GET", "/admin/open", None).await.0, StatusCode::OK);
    assert_eq!(auth_calls(&app), 0);
    let protected: Vec<String> = app
        .routes()
        .iter()
        .filter(|r| r.is_protected())
        .map(|r| r.path.clone())
        .collect();
    assert!(protected.contains(&"/api/me".to_owned()));
    assert!(!protected.iter().any(|p| p == "/api/ping" || p == "/health" || p == "/admin/open"));
}

#[tokio::test]
async fn controller_authentication_replaces_the_middleware() {
    let app = server().build().await.expect("app");
    assert_eq!(
        get(&app, "GET", "/admin/whoami", Some("user-token")).await.0,
        StatusCode::UNAUTHORIZED
    );
    let (status, body) = get(&app, "GET", "/admin/whoami", Some("admin-token")).await;
    assert_eq!(status, StatusCode::OK);
    assert!(body.contains("root"), "{body}");
    assert_eq!(auth_calls(&app), 0);
}

#[tokio::test]
async fn privileges_work_behind_the_middleware() {
    let app = server().build().await.expect("app");
    assert_eq!(
        get(&app, "GET", "/api/users", None).await.0,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        get(&app, "GET", "/api/users", Some("user-token")).await.0,
        StatusCode::OK
    );
}

fn build_error(result: Result<Application, BuildError>) -> String {
    match result {
        Ok(_) => panic!("the build must fail"),
        Err(error) => error.to_string(),
    }
}

#[tokio::test]
async fn privileges_without_any_authentication_fail_the_build() {
    let mut server = Server::new("127.0.0.1", 0);
    server.instance::<dyn AuthorizationProvider>(Arc::new(support::ClaimsAuthorization::new()));
    server.add_controller::<Api>();
    let message = build_error(server.build().await);
    assert!(message.contains("`read_users` requires privileges but nothing authenticates it"), "{message}");
}

#[injectable]
pub struct NeedsIdentity;

impl SecurityPolicy for NeedsIdentity {
    const AUTHENTICATES: bool = false;
    const REQUIRES_IDENTITY: bool = true;

    fn evaluate<'a>(&'a self, _: PolicyRequest<'a>) -> BoxFuture<'a, Result<(), AppError>> {
        Box::pin(async { Ok(()) })
    }
}

#[controller("/tenant")]
#[authorize(NeedsIdentity)]
pub struct Tenant;

#[routes]
impl Tenant {
    #[route(path = "/", methods = [GET])]
    async fn get(&self) -> &'static str {
        "tenant"
    }
}

#[tokio::test]
async fn identity_policies_need_authentication_before_them() {
    let mut server = Server::new("127.0.0.1", 0);
    provide!(server, NeedsIdentity);
    server.add_controller::<Tenant>();
    let message = build_error(server.build().await);
    assert!(message.contains("needs an authenticated caller"), "{message}");

    let mut server = Server::new("127.0.0.1", 0);
    provide!(server, NeedsIdentity, Calls);
    server.use_auth::<ApiAuth>();
    server.add_controller::<Tenant>();
    let app = server.build().await.expect("the middleware authenticates first");
    assert_eq!(get(&app, "GET", "/tenant", None).await.0, StatusCode::UNAUTHORIZED);
    assert_eq!(
        get(&app, "GET", "/tenant", Some("user-token")).await.0,
        StatusCode::OK
    );
}

#[controller("/oauth")]
#[public]
pub struct TokenEndpoint;

#[routes]
impl TokenEndpoint {
    #[route(path = "/token", methods = [POST], input = form)]
    async fn token(
        &self,
        request: unvs::web::security::TokenRequest,
    ) -> Result<unvs::web::security::TokenResponse, AppError> {
        let ok = request.grant_type == "password"
            && request.username.as_deref() == Some("ann")
            && request.password.as_ref().map(|p| p.expose()) == Some("pw");
        if ok {
            Ok(unvs::web::security::TokenResponse::bearer("user-token").expires_in(60))
        } else {
            Err(AuthError::InvalidToken("bad credentials").into())
        }
    }
}

#[controller("/multi")]
pub struct Multi;

#[routes]
impl Multi {
    #[route(path = "/", methods = [GET])]
    async fn get(&self, context: RequestContext) -> String {
        use unvs::web::security::{api_key, basic_credentials};
        if let Ok(basic) = basic_credentials(&context) {
            return format!("basic:{}:{}", basic.username, basic.password);
        }
        api_key(&context, "X-API-Key", unvs::web::ApiKeyIn::Header)
            .or_else(|| api_key(&context, "key", unvs::web::ApiKeyIn::Query))
            .or_else(|| api_key(&context, "sid", unvs::web::ApiKeyIn::Cookie))
            .map_or_else(|| "none".to_owned(), |k| format!("key:{k}"))
    }
}

async fn call(app: &Application, request: Request<Body>) -> (StatusCode, String) {
    let Ok(response) = app.router().oneshot(request).await;
    let status = response.status();
    let body = response.into_body().collect().await.expect("body").to_bytes();
    (status, String::from_utf8_lossy(&body).into_owned())
}

#[tokio::test]
async fn form_token_endpoint_issues_tokens_and_rejects_json() {
    let mut server = Server::new("127.0.0.1", 0);
    server.add_controller::<TokenEndpoint>();
    let app = server.build().await.expect("app");
    let form = |body: &str| {
        Request::post("/oauth/token")
            .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
            .body(Body::from(body.to_owned()))
            .expect("request")
    };
    let (status, body) = call(&app, form("grant_type=password&username=ann&password=pw")).await;
    assert_eq!(status, StatusCode::OK);
    assert!(body.contains("\"access_token\":\"user-token\""), "{body}");
    assert!(body.contains("\"token_type\":\"Bearer\""), "{body}");
    assert_eq!(
        call(&app, form("grant_type=password&username=ann&password=x")).await.0,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(call(&app, form("username=ann")).await.0, StatusCode::BAD_REQUEST);
    let json = Request::post("/oauth/token")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from("{}"))
        .expect("request");
    assert_eq!(call(&app, json).await.0, StatusCode::UNSUPPORTED_MEDIA_TYPE);
}

#[tokio::test]
async fn credential_helpers_read_basic_and_api_keys() {
    let mut server = Server::new("127.0.0.1", 0);
    server.add_controller::<Multi>();
    let app = server.build().await.expect("app");
    let get = |name: &str, value: &str, uri: &str| {
        let mut request = Request::get(uri);
        if !name.is_empty() {
            request = request.header(name, value);
        }
        request.body(Body::empty()).expect("request")
    };
    assert_eq!(
        call(&app, get("authorization", "Basic YW5uOnB3OndpdGg6Y29sb25z", "/multi")).await.1,
        "\"basic:ann:pw:with:colons\""
    );
    assert_eq!(call(&app, get("x-api-key", "k1", "/multi")).await.1, "\"key:k1\"");
    assert_eq!(call(&app, get("", "", "/multi?key=k2")).await.1, "\"key:k2\"");
    assert_eq!(call(&app, get("cookie", "sid=k3", "/multi")).await.1, "\"key:k3\"");
    assert_eq!(call(&app, get("authorization", "Basic !!!", "/multi")).await.1, "\"none\"");
}

#[tokio::test]
async fn swagger_declares_every_configured_login() {
    use unvs::web::{ApiKeyIn, SwaggerLogin};
    let mut server = server();
    server
        .swagger(true)
        .swagger_login(SwaggerLogin::password("/oauth/token").scope("read", "Read data"))
        .swagger_login(SwaggerLogin::client_credentials("/oauth/token"))
        .swagger_login(SwaggerLogin::authorization_code("https://idp/authorize", "https://idp/token"))
        .swagger_login(SwaggerLogin::openid_connect("https://idp/.well-known/openid-configuration"))
        .swagger_login(SwaggerLogin::jwt())
        .swagger_login(SwaggerLogin::basic())
        .swagger_login(SwaggerLogin::api_key("X-API-Key", ApiKeyIn::Header))
        .swagger_login(SwaggerLogin::api_key("sid", ApiKeyIn::Cookie));
    let app = server.build().await.expect("app");
    let (status, body) = call(&app, Request::get("/openapi.json").body(Body::empty()).expect("request")).await;
    assert_eq!(status, StatusCode::OK);
    let doc: serde_json::Value = serde_json::from_str(&body).expect("json");
    let schemes = doc["components"]["securitySchemes"].as_object().expect("schemes");
    assert_eq!(schemes.len(), 8);
    assert_eq!(schemes["oauth2Password"]["flows"]["password"]["tokenUrl"], "/oauth/token");
    assert_eq!(schemes["oauth2Password"]["flows"]["password"]["scopes"]["read"], "Read data");
    assert_eq!(
        schemes["oauth2AuthorizationCode"]["flows"]["authorizationCode"]["authorizationUrl"],
        "https://idp/authorize"
    );
    assert_eq!(schemes["bearerAuth"]["bearerFormat"], "JWT");
    assert_eq!(schemes["apiKey_cookie_sid"]["in"], "cookie");
    let me = &doc["paths"]["/api/me"]["get"]["security"];
    assert_eq!(me.as_array().expect("security").len(), 8);
    assert_eq!(me[0]["oauth2Password"][0], "read");
    assert!(doc["paths"]["/api/ping"]["get"].get("security").is_none());
    let (status, page) = call(&app, Request::get("/swagger").body(Body::empty()).expect("request")).await;
    assert_eq!(status, StatusCode::OK);
    assert!(page.contains("usePkceWithAuthorizationCodeGrant: true"), "{page}");
    let redirect = call(&app, Request::get("/swagger/oauth2-redirect.html").body(Body::empty()).expect("request")).await;
    assert_eq!(redirect.0, StatusCode::OK);
}
