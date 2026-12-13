use crate::context::{Identity, RequestContext, RequestContextInner};
use crate::error::AppError;
use crate::privilege::{EndpointMetadata, GrantedPrivileges, PrivilegeRequirement};
use crate::problem::types;
use http::{HeaderValue, header};
use serde_json::{Map, Value};
use std::any::TypeId;
use std::fmt;
use std::future::Future;
use std::marker::PhantomData;
use std::sync::Arc;
use unvs_commons::{BoxFuture, DiError, Graph};

pub const BEARER_REALM: &str = "api";
pub const MAX_TOKEN_LENGTH: usize = 8192;

#[derive(Clone, PartialEq)]
pub struct AuthenticatedIdentity {
    subject: String,
    scheme: String,
    issuer: Option<String>,
    audiences: Vec<String>,
    expires_at: Option<u64>,
    claims: Map<String, Value>,
}

impl fmt::Debug for AuthenticatedIdentity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AuthenticatedIdentity")
            .field("subject", &self.subject)
            .field("scheme", &self.scheme)
            .field("issuer", &self.issuer)
            .field("audiences", &self.audiences)
            .field("expires_at", &self.expires_at)
            .field("claims", &self.claims.keys().collect::<Vec<_>>())
            .finish()
    }
}

impl AuthenticatedIdentity {
    pub fn new(subject: impl Into<String>, scheme: impl Into<String>) -> Self {
        Self {
            subject: subject.into(),
            scheme: scheme.into(),
            issuer: None,
            audiences: Vec::new(),
            expires_at: None,
            claims: Map::new(),
        }
    }

    #[must_use]
    pub fn with_issuer(mut self, issuer: impl Into<String>) -> Self {
        self.issuer = Some(issuer.into());
        self
    }

    #[must_use]
    pub fn with_audiences<I, S>(mut self, audiences: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.audiences = audiences.into_iter().map(Into::into).collect();
        self
    }

    #[must_use]
    pub fn with_expires_at(mut self, unix_seconds: u64) -> Self {
        self.expires_at = Some(unix_seconds);
        self
    }

    #[must_use]
    pub fn with_claims(mut self, claims: Map<String, Value>) -> Self {
        self.claims = claims;
        self
    }

    #[must_use]
    pub fn with_claim(mut self, name: impl Into<String>, value: impl Into<Value>) -> Self {
        self.claims.insert(name.into(), value.into());
        self
    }

    pub fn subject(&self) -> &str {
        &self.subject
    }

    pub fn scheme(&self) -> &str {
        &self.scheme
    }

    pub fn issuer(&self) -> Option<&str> {
        self.issuer.as_deref()
    }

    pub fn audiences(&self) -> &[String] {
        &self.audiences
    }

    pub fn expires_at(&self) -> Option<u64> {
        self.expires_at
    }

    pub fn claims(&self) -> &Map<String, Value> {
        &self.claims
    }

    pub fn claim(&self, path: &str) -> Option<&Value> {
        let mut parts = path.split('.');
        let mut current = self.claims.get(parts.next()?)?;
        for part in parts {
            current = current.as_object()?.get(part)?;
        }
        Some(current)
    }

    pub fn claim_values(&self, path: &str) -> Vec<String> {
        match self.claim(path) {
            Some(Value::String(text)) => text.split_whitespace().map(str::to_owned).collect(),
            Some(Value::Array(items)) => items
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect(),
            _ => Vec::new(),
        }
    }

    pub(crate) fn to_user(&self) -> Identity {
        let mut user =
            Identity::new(self.subject.clone()).with_claim("scheme", self.scheme.clone());
        if let Some(issuer) = &self.issuer {
            user = user.with_claim("iss", issuer.clone());
        }
        user
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AuthError {
    MissingCredentials,
    InvalidRequest(&'static str),
    InvalidToken(&'static str),
    InsufficientPermission(Vec<String>),
    Unavailable(String),
}

impl fmt::Display for AuthError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingCredentials => f.write_str("missing bearer credentials"),
            Self::InvalidRequest(reason) => write!(f, "malformed credentials: {reason}"),
            Self::InvalidToken(reason) => write!(f, "invalid token: {reason}"),
            Self::InsufficientPermission(missing) => {
                write!(f, "missing permissions: {}", missing.join(", "))
            }
            Self::Unavailable(reason) => write!(f, "security provider unavailable: {reason}"),
        }
    }
}

fn challenge(error: Option<(&str, &str)>, scope: Option<&str>) -> HeaderValue {
    let mut value = format!("Bearer realm=\"{BEARER_REALM}\"");
    if let Some((code, description)) = error {
        value.push_str(&format!(", error=\"{code}\""));
        if !description.is_empty() {
            value.push_str(&format!(", error_description=\"{description}\""));
        }
    }
    if let Some(scope) = scope {
        value.push_str(&format!(", scope=\"{scope}\""));
    }
    HeaderValue::from_str(&value).unwrap_or_else(|_| HeaderValue::from_static("Bearer"))
}

fn sanitize(text: &str) -> String {
    text.chars()
        .filter(|c| (' '..='~').contains(c) && *c != '"' && *c != '\\')
        .collect()
}

impl From<AuthError> for AppError {
    fn from(error: AuthError) -> Self {
        match error {
            AuthError::MissingCredentials => AppError::of_type(
                &types::AUTHENTICATION_REQUIRED,
                "Bearer credentials are required to access this resource.",
            )
            .with_header(header::WWW_AUTHENTICATE, challenge(None, None)),
            AuthError::InvalidRequest(reason) => AppError::of_type(
                &types::AUTHENTICATION_REQUIRED,
                format!("The Authorization header is malformed: {reason}."),
            )
            .with_header(
                header::WWW_AUTHENTICATE,
                challenge(Some(("invalid_request", &sanitize(reason))), None),
            ),
            AuthError::InvalidToken(reason) => AppError::of_type(
                &types::AUTHENTICATION_REQUIRED,
                format!("The access token was rejected: {reason}."),
            )
            .with_header(
                header::WWW_AUTHENTICATE,
                challenge(Some(("invalid_token", &sanitize(reason))), None),
            ),
            AuthError::InsufficientPermission(missing) => {
                let scope = sanitize(&missing.join(" "));
                AppError::of_type(
                    &types::ACCESS_DENIED,
                    format!(
                        "The caller lacks the required permission(s): {}.",
                        missing.join(", ")
                    ),
                )
                .with_header(
                    header::WWW_AUTHENTICATE,
                    challenge(Some(("insufficient_scope", "")), Some(&scope)),
                )
            }
            AuthError::Unavailable(reason) => {
                tracing::warn!(reason = %reason, "security provider unavailable; request denied");
                AppError::of_type(
                    &types::AUTHENTICATION_UNAVAILABLE,
                    "Credentials could not be verified because the identity provider is unavailable; access was denied.",
                )
            }
        }
    }
}

fn authorization(context: &RequestContextInner) -> Result<Option<(&str, &str)>, AuthError> {
    let mut values = context.headers().get_all(header::AUTHORIZATION).iter();
    let Some(value) = values.next() else {
        return Ok(None);
    };
    if values.next().is_some() {
        return Err(AuthError::InvalidRequest(
            "more than one Authorization header",
        ));
    }
    let value = value
        .to_str()
        .map_err(|_| AuthError::InvalidRequest("the header is not visible ASCII"))?;
    let (scheme, rest) = value
        .split_once(' ')
        .ok_or(AuthError::InvalidRequest("expected `<scheme> <credentials>`"))?;
    Ok(Some((scheme, rest.trim_start_matches(' '))))
}

pub fn authorization_scheme(context: &RequestContextInner) -> Option<String> {
    authorization(context)
        .ok()
        .flatten()
        .map(|(scheme, _)| scheme.to_ascii_lowercase())
}

fn base64_decode(input: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(input.len() * 3 / 4);
    let mut buffer = 0u32;
    let mut bits = 0u32;
    for byte in input.trim_end_matches('=').bytes() {
        let value = match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        };
        buffer = (buffer << 6) | u32::from(value);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push(u8::try_from((buffer >> bits) & 0xFF).ok()?);
        }
    }
    Some(out)
}

#[derive(Clone, PartialEq, Eq)]
pub struct BasicCredentials {
    pub username: String,
    pub password: String,
}

impl fmt::Debug for BasicCredentials {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BasicCredentials")
            .field("username", &self.username)
            .field("password", &"***")
            .finish()
    }
}

pub fn basic_credentials(context: &RequestContextInner) -> Result<BasicCredentials, AuthError> {
    let (scheme, encoded) = authorization(context)?.ok_or(AuthError::MissingCredentials)?;
    if !scheme.eq_ignore_ascii_case("basic") {
        return Err(AuthError::InvalidRequest("expected `Basic <credentials>`"));
    }
    if encoded.len() > MAX_TOKEN_LENGTH {
        return Err(AuthError::InvalidRequest("the credentials are too long"));
    }
    let decoded = base64_decode(encoded)
        .and_then(|bytes| String::from_utf8(bytes).ok())
        .ok_or(AuthError::InvalidRequest("the basic credentials are not valid base64 UTF-8"))?;
    let (username, password) = decoded
        .split_once(':')
        .ok_or(AuthError::InvalidRequest("the basic credentials have no `:`"))?;
    Ok(BasicCredentials {
        username: username.to_owned(),
        password: password.to_owned(),
    })
}

pub fn api_key<'a>(
    context: &'a RequestContextInner,
    name: &str,
    location: crate::openapi::ApiKeyIn,
) -> Option<&'a str> {
    match location {
        crate::openapi::ApiKeyIn::Header => context
            .headers()
            .get(name)
            .and_then(|v| v.to_str().ok()),
        crate::openapi::ApiKeyIn::Query => context.query_param(name),
        crate::openapi::ApiKeyIn::Cookie => context.cookie(name),
    }
    .filter(|v| !v.is_empty() && v.len() <= MAX_TOKEN_LENGTH)
}

#[derive(Debug, Clone, Default, serde::Deserialize)]
pub struct TokenRequest {
    pub grant_type: String,
    pub username: Option<String>,
    pub password: Option<crate::config::Secret>,
    pub client_id: Option<String>,
    pub client_secret: Option<crate::config::Secret>,
    pub scope: Option<String>,
    pub code: Option<String>,
    pub redirect_uri: Option<String>,
    pub code_verifier: Option<String>,
    pub refresh_token: Option<crate::config::Secret>,
}

impl TokenRequest {
    pub fn scopes(&self) -> Vec<&str> {
        self.scope
            .as_deref()
            .map(|s| s.split_whitespace().collect())
            .unwrap_or_default()
    }
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct TokenResponse {
    pub access_token: String,
    pub token_type: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expires_in: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub refresh_token: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scope: Option<String>,
}

impl TokenResponse {
    pub fn bearer(access_token: impl Into<String>) -> Self {
        Self {
            access_token: access_token.into(),
            token_type: "Bearer".to_owned(),
            expires_in: None,
            refresh_token: None,
            scope: None,
        }
    }

    #[must_use]
    pub fn expires_in(mut self, seconds: u64) -> Self {
        self.expires_in = Some(seconds);
        self
    }

    #[must_use]
    pub fn refresh_token(mut self, token: impl Into<String>) -> Self {
        self.refresh_token = Some(token.into());
        self
    }
}

impl crate::openapi::ApiSchema for TokenRequest {
    fn schema(registry: &mut crate::openapi::SchemaRegistry) -> Value {
        let text: Option<crate::openapi::SchemaFn> = Some(<String as crate::openapi::ApiSchema>::schema);
        registry.component("TokenRequest", |registry| {
            crate::openapi::object(
                registry,
                &[
                    ("grant_type", text, true),
                    ("username", text, false),
                    ("password", text, false),
                    ("client_id", text, false),
                    ("client_secret", text, false),
                    ("scope", text, false),
                    ("code", text, false),
                    ("redirect_uri", text, false),
                    ("code_verifier", text, false),
                    ("refresh_token", text, false),
                ],
            )
        })
    }
}

impl crate::openapi::ApiSchema for TokenResponse {
    fn schema(registry: &mut crate::openapi::SchemaRegistry) -> Value {
        let text: Option<crate::openapi::SchemaFn> = Some(<String as crate::openapi::ApiSchema>::schema);
        let number: Option<crate::openapi::SchemaFn> = Some(<u64 as crate::openapi::ApiSchema>::schema);
        registry.component("TokenResponse", |registry| {
            crate::openapi::object(
                registry,
                &[
                    ("access_token", text, true),
                    ("token_type", text, true),
                    ("expires_in", number, false),
                    ("refresh_token", text, false),
                    ("scope", text, false),
                ],
            )
        })
    }
}

pub fn bearer_token(context: &RequestContextInner) -> Result<&str, AuthError> {
    let mut values = context.headers().get_all(header::AUTHORIZATION).iter();
    let Some(value) = values.next() else {
        return Err(AuthError::MissingCredentials);
    };
    if values.next().is_some() {
        return Err(AuthError::InvalidRequest(
            "more than one Authorization header",
        ));
    }
    let value = value
        .to_str()
        .map_err(|_| AuthError::InvalidRequest("the header is not visible ASCII"))?;
    let Some((scheme, rest)) = value.split_once(' ') else {
        return Err(AuthError::InvalidRequest("expected `Bearer <token>`"));
    };
    if !scheme.eq_ignore_ascii_case("bearer") {
        return Err(AuthError::InvalidRequest(
            "only the Bearer scheme is accepted",
        ));
    }
    let token = rest.trim_start_matches(' ');
    if token.is_empty() {
        return Err(AuthError::InvalidRequest("the bearer token is empty"));
    }
    if token.len() > MAX_TOKEN_LENGTH {
        return Err(AuthError::InvalidRequest("the bearer token is too long"));
    }
    let body = token.trim_end_matches('=');
    let valid = !body.is_empty()
        && body
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-._~+/".contains(&b));
    if !valid {
        return Err(AuthError::InvalidRequest(
            "the bearer token contains invalid characters",
        ));
    }
    Ok(token)
}

pub trait AuthenticationProvider: Send + Sync {
    fn authenticate<'a>(
        &'a self,
        context: &'a RequestContext,
    ) -> BoxFuture<'a, Result<AuthenticatedIdentity, AppError>>;
}

pub trait IntoIdentity {
    fn identity(&self) -> AuthenticatedIdentity;
}

impl IntoIdentity for AuthenticatedIdentity {
    fn identity(&self) -> AuthenticatedIdentity {
        self.clone()
    }
}

pub trait AuthController: Send + Sync + 'static {
    type Claims: IntoIdentity + Send + Sync + 'static;

    fn authenticate(
        &self,
        context: &RequestContext,
    ) -> impl Future<Output = Result<Self::Claims, AppError>> + Send;
}

pub struct Claims<T>(pub Arc<T>);

impl<T> Clone for Claims<T> {
    fn clone(&self) -> Self {
        Self(Arc::clone(&self.0))
    }
}

impl<T: fmt::Debug> fmt::Debug for Claims<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

impl<T> std::ops::Deref for Claims<T> {
    type Target = T;

    fn deref(&self) -> &T {
        &self.0
    }
}

impl<T, S> axum::extract::FromRequestParts<S> for Claims<T>
where
    T: Send + Sync + 'static,
    S: Send + Sync,
{
    type Rejection = AppError;

    async fn from_request_parts(
        parts: &mut http::request::Parts,
        _: &S,
    ) -> Result<Self, Self::Rejection> {
        parts
            .extensions
            .get::<RequestContext>()
            .and_then(|context| context.claims::<T>())
            .map(Claims)
            .ok_or_else(|| AuthError::MissingCredentials.into())
    }
}

struct ControllerAuth<C>(Arc<C>);

impl<C: AuthController> ErasedPolicy for ControllerAuth<C> {
    fn evaluate<'a>(&'a self, context: &'a RequestContext) -> BoxFuture<'a, Result<(), AppError>> {
        Box::pin(async move {
            let claims = self.0.authenticate(context).await?;
            if context.install_identity(claims.identity()) && context.set_claims(claims) {
                Ok(())
            } else {
                Err(AppError::internal(PolicyContractViolation(
                    "an identity is already installed for this request",
                )))
            }
        })
    }
}

pub trait AuthMiddleware: Send + Sync + 'static {
    type Claims: IntoIdentity + Send + Sync + 'static;

    fn authenticate(
        &self,
        context: &RequestContext,
    ) -> impl Future<Output = Result<Self::Claims, AppError>> + Send;
}

struct MiddlewareAuth<A>(Arc<A>);

impl<A: AuthMiddleware> ErasedPolicy for MiddlewareAuth<A> {
    fn evaluate<'a>(&'a self, context: &'a RequestContext) -> BoxFuture<'a, Result<(), AppError>> {
        Box::pin(async move {
            let claims = self.0.authenticate(context).await?;
            if context.install_identity(claims.identity()) && context.set_claims(claims) {
                Ok(())
            } else {
                Err(AppError::internal(PolicyContractViolation(
                    "an identity is already installed for this request",
                )))
            }
        })
    }
}

fn resolve_middleware_auth<A: AuthMiddleware>(
    graph: &Graph,
) -> Result<Arc<dyn ErasedPolicy>, DiError> {
    let middleware = graph.get::<A>()?;
    Ok(Arc::new(MiddlewareAuth(middleware)))
}

fn resolve_controller_auth<C: AuthController>(
    graph: &Graph,
) -> Result<Arc<dyn ErasedPolicy>, DiError> {
    let controller = graph.get::<C>()?;
    Ok(Arc::new(ControllerAuth(controller)))
}

#[doc(hidden)]
pub mod __auth_probe {
    use super::{AuthController, PhantomData, PolicyBinding};

    pub struct Probe<T>(PhantomData<T>);

    impl<T: AuthController> Probe<T> {
        pub const IS_AUTH: bool = true;

        pub fn binding() -> Option<PolicyBinding> {
            Some(PolicyBinding::controller::<T>())
        }
    }

    pub trait Fallback {
        const IS_AUTH: bool = false;

        fn binding() -> Option<PolicyBinding> {
            None
        }
    }

    impl<T> Fallback for Probe<T> {}
}

pub struct AuthorizationRequest<'a> {
    pub identity: &'a AuthenticatedIdentity,
    pub endpoint: &'static EndpointMetadata,
    pub requirement: Option<&'static PrivilegeRequirement>,
    pub context: &'a RequestContextInner,
}

impl fmt::Debug for AuthorizationRequest<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AuthorizationRequest")
            .field("subject", &self.identity.subject())
            .field("endpoint", &self.endpoint.handler)
            .field("requirement", &self.requirement)
            .finish()
    }
}

pub trait AuthorizationProvider: Send + Sync {
    fn authorize<'a>(
        &'a self,
        request: AuthorizationRequest<'a>,
    ) -> BoxFuture<'a, Result<GrantedPrivileges, AppError>>;

    fn requires_privileges(&self) -> bool {
        false
    }
}

#[derive(Clone, Copy)]
pub struct PolicyRequest<'a> {
    context: &'a RequestContext,
    may_authenticate: bool,
}

impl fmt::Debug for PolicyRequest<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PolicyRequest")
            .field("request_id", &self.context.request_id())
            .field("endpoint", &self.context.handler_name())
            .field("required", &self.required_privileges())
            .finish()
    }
}

impl<'a> PolicyRequest<'a> {
    pub fn context(&self) -> &'a RequestContext {
        self.context
    }

    pub fn endpoint(&self) -> Option<&'static EndpointMetadata> {
        self.context.endpoint()
    }

    pub fn required_privileges(&self) -> Option<&'static PrivilegeRequirement> {
        self.context.required_privileges()
    }

    pub fn identity(&self) -> Option<&'a AuthenticatedIdentity> {
        self.context.authenticated()
    }

    pub fn data<T: Send + Sync + 'static>(&self) -> Option<RequestContext<T>> {
        self.context.typed::<T>()
    }

    pub fn install_identity(&self, identity: AuthenticatedIdentity) -> Result<(), AppError> {
        if !self.may_authenticate {
            return Err(AppError::internal(PolicyContractViolation(
                "only policies with AUTHENTICATES = true may install an identity",
            )));
        }
        if !self.context.install_identity(identity) {
            return Err(AppError::internal(PolicyContractViolation(
                "an identity is already installed for this request",
            )));
        }
        Ok(())
    }
}

#[derive(Debug)]
struct PolicyContractViolation(&'static str);

impl fmt::Display for PolicyContractViolation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "security policy contract violation: {}", self.0)
    }
}

impl std::error::Error for PolicyContractViolation {}

#[diagnostic::on_unimplemented(
    message = "`{Self}` is not a security policy",
    label = "not a security policy",
    note = "mark the struct `#[auth_policy]` for authentication, or implement `unvs::web::security::SecurityPolicy` for a custom authorization policy"
)]
pub trait SecurityPolicy: Send + Sync + 'static {
    const AUTHENTICATES: bool;
    const REQUIRES_IDENTITY: bool;

    fn evaluate<'a>(&'a self, request: PolicyRequest<'a>) -> BoxFuture<'a, Result<(), AppError>>;
}

pub async fn run_policy<P: SecurityPolicy>(
    policy: &P,
    context: &RequestContext,
) -> Result<(), AppError> {
    if P::REQUIRES_IDENTITY && context.authenticated().is_none() {
        return Err(AuthError::MissingCredentials.into());
    }
    policy
        .evaluate(PolicyRequest {
            context,
            may_authenticate: P::AUTHENTICATES,
        })
        .await
}

pub(crate) trait ErasedPolicy: Send + Sync {
    fn evaluate<'a>(&'a self, context: &'a RequestContext) -> BoxFuture<'a, Result<(), AppError>>;
}

struct Erased<P>(Arc<P>);

impl<P: SecurityPolicy> ErasedPolicy for Erased<P> {
    fn evaluate<'a>(&'a self, context: &'a RequestContext) -> BoxFuture<'a, Result<(), AppError>> {
        if P::REQUIRES_IDENTITY && context.authenticated().is_none() {
            return Box::pin(std::future::ready(
                Err(AuthError::MissingCredentials.into()),
            ));
        }
        self.0.evaluate(PolicyRequest {
            context,
            may_authenticate: P::AUTHENTICATES,
        })
    }
}

type ResolvePolicy = fn(&Graph) -> Result<Arc<dyn ErasedPolicy>, DiError>;

#[derive(Clone)]
pub struct PolicyBinding {
    name: &'static str,
    id: TypeId,
    authenticates: bool,
    requires_identity: bool,
    resolve: ResolvePolicy,
}

impl fmt::Debug for PolicyBinding {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PolicyBinding")
            .field("name", &self.name)
            .field("authenticates", &self.authenticates)
            .finish()
    }
}

fn resolve_policy<P: SecurityPolicy>(graph: &Graph) -> Result<Arc<dyn ErasedPolicy>, DiError> {
    let policy = graph.get::<P>()?;
    Ok(Arc::new(Erased(policy)))
}

impl PolicyBinding {
    pub fn of<P: SecurityPolicy>() -> Self {
        Self {
            name: std::any::type_name::<P>(),
            id: TypeId::of::<P>(),
            authenticates: P::AUTHENTICATES,
            requires_identity: P::REQUIRES_IDENTITY,
            resolve: resolve_policy::<P>,
        }
    }

    pub fn middleware<A: AuthMiddleware>() -> Self {
        Self {
            name: std::any::type_name::<A>(),
            id: TypeId::of::<A>(),
            authenticates: true,
            requires_identity: false,
            resolve: resolve_middleware_auth::<A>,
        }
    }

    pub fn requires_identity(&self) -> bool {
        self.requires_identity
    }

    pub fn controller<C: AuthController>() -> Self {
        Self {
            name: std::any::type_name::<C>(),
            id: TypeId::of::<C>(),
            authenticates: true,
            requires_identity: false,
            resolve: resolve_controller_auth::<C>,
        }
    }

    pub fn name(&self) -> &'static str {
        self.name
    }

    pub fn authenticates(&self) -> bool {
        self.authenticates
    }

    pub(crate) fn type_id(&self) -> TypeId {
        self.id
    }

    pub(crate) fn resolve(&self, graph: &Graph) -> Result<Arc<dyn ErasedPolicy>, DiError> {
        (self.resolve)(graph)
    }
}

pub(crate) trait ErasedInitializer: Send + Sync {
    fn initialize<'a>(&'a self, context: &'a RequestContext)
    -> BoxFuture<'a, Result<(), AppError>>;
}

pub(crate) struct EndpointSecurity {
    pub(crate) policies: Arc<[Arc<dyn ErasedPolicy>]>,
    pub(crate) authentication_end: usize,
    pub(crate) requirement: Option<&'static PrivilegeRequirement>,
    pub(crate) authorizer: Option<Arc<dyn AuthorizationProvider>>,
}

pub(crate) async fn guard_request(
    security: Option<&EndpointSecurity>,
    initializer: Option<&dyn ErasedInitializer>,
    context: &RequestContext,
) -> Result<(), AppError> {
    let (before, after) = match security {
        Some(security) => security.policies.split_at(security.authentication_end),
        None => (&[][..], &[][..]),
    };
    for policy in before {
        policy.evaluate(context).await?;
    }
    if let Some(initializer) = initializer {
        initializer.initialize(context).await?;
    }
    for policy in after {
        policy.evaluate(context).await?;
    }
    let Some(security) = security else {
        return Ok(());
    };
    let Some(authorizer) = &security.authorizer else {
        if security.requirement.is_some() {
            return Err(
                AuthError::Unavailable("no authorization provider is bound".to_owned()).into(),
            );
        }
        return Ok(());
    };
    let Some(identity) = context.authenticated() else {
        return Err(AuthError::MissingCredentials.into());
    };
    let Some(endpoint) = context.endpoint() else {
        return Err(AppError::internal(PolicyContractViolation(
            "a protected endpoint has no endpoint metadata",
        )));
    };
    let granted = authorizer
        .authorize(AuthorizationRequest {
            identity,
            endpoint,
            requirement: security.requirement,
            context,
        })
        .await?;
    let decision = match security.requirement {
        Some(requirement) if !requirement.is_satisfied_by(&granted) => Err(
            AuthError::InsufficientPermission(requirement.missing(endpoint.resource, &granted)),
        ),
        _ => Ok(()),
    };
    context.set_granted(granted);
    decision.map_err(AppError::from)
}

#[doc(hidden)]
pub mod __private {
    const fn authenticates_after(policies: &[(bool, bool)], index: usize) -> bool {
        let mut next = index + 1;
        while next < policies.len() {
            if policies[next].0 {
                return true;
            }
            next += 1;
        }
        false
    }

    pub const fn check_policies(controller_authenticates: bool, policies: &[(bool, bool)]) {
        let mut authenticated = controller_authenticates;
        let mut index = 0;
        while index < policies.len() {
            let (authenticates, requires_identity) = policies[index];
            if requires_identity && !authenticated && authenticates_after(policies, index) {
                panic!(
                    "`#[authorize]` order: a policy that needs an identity comes before any authentication policy; list the `#[auth_policy]` first"
                );
            }
            if authenticates {
                if authenticated {
                    panic!(
                        "`#[authorize]`: a controller may declare only one authentication policy (implementing `AuthController` counts as one)"
                    );
                }
                authenticated = true;
            }
            index += 1;
        }
    }

    pub const fn check_route_policies(
        controller_authenticates: bool,
        policies: &[(bool, bool)],
        requires_authentication: bool,
    ) {
        let _ = requires_authentication;
        let mut authenticated = controller_authenticates;
        let mut index = 0;
        while index < policies.len() {
            let (authenticates, requires_identity) = policies[index];
            if requires_identity && !authenticated && authenticates_after(policies, index) {
                panic!(
                    "`#[authorize]` on a route: a policy that needs an identity runs before any authentication policy; authenticate on the controller or list the `#[auth_policy]` first"
                );
            }
            if authenticates {
                if authenticated {
                    panic!(
                        "`#[authorize]` on a route: the route already has an authentication policy (from its controller or an earlier attribute); a route may have only one"
                    );
                }
                authenticated = true;
            }
            index += 1;
        }
    }
}
