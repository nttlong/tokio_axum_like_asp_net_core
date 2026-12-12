//! [`Server`]: collects route groups, dependencies and middleware, and builds the Axum router
//! through one pipeline that both [`Server::build_router`] (tests) and [`Server::run`] use.
//!
//! Pipeline, outermost first:
//! 1. framework middleware (one layer): opens the request's DI [`Scope`](crate::Scope), which is
//!    dropped when the request ends; then finalizes the response: any 4xx/5xx without a Problem
//!    Details body gets one (keeping headers such as `Allow` and `WWW-Authenticate`), and bodies
//!    are stripped from `HEAD`, `204` and `304` responses;
//! 2. body limit (if configured);
//! 3. application middleware ([`Server::layer`]); it can extract [`RequestScope`];
//! 4. routing (unknown path → `about:blank` 404 problem; wrong method → 405 with `Allow`);
//! 5. route-group middleware ([`Route::layer`]);
//! 6. generated handler adapters.

use crate::di::{Container, DiError, Injector, RequestScope};
use crate::problem::{self, PROBLEM_DOCS_PATH, PROBLEM_JSON, ProblemDetails, types};
use crate::routing::{Route, join_path};
use axum::Router;
use axum::body::Body;
use axum::extract::{DefaultBodyLimit, Request, State};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{MethodRouter, get};
use http::{Method, StatusCode, header};
use std::collections::HashMap;
use std::convert::Infallible;
use std::fmt;
use std::future::Future;
use std::pin::Pin;
use tokio::net::TcpListener;
use tower::{Layer, Service};

type RouterLayerFn = Box<dyn FnOnce(Router) -> Router + Send>;
type ShutdownSignal = Pin<Box<dyn Future<Output = ()> + Send>>;

/// The application server.
///
/// ```no_run
/// # use framework_core::prelude::*;
/// # async fn demo() -> Result<(), Box<dyn std::error::Error>> {
/// let mut server = Server::new("0.0.0.0", 8080);
/// server.use_injector(Injector::new());
/// server.add_route(Route::new("/api/users"));
/// server.run().await?;
/// # Ok(()) }
/// ```
pub struct Server {
    host: String,
    port: u16,
    injector: Injector,
    routes: Vec<Route>,
    layers: Vec<RouterLayerFn>,
    body_limit: Option<usize>,
    problem_docs: bool,
    shutdown: Option<ShutdownSignal>,
}

impl fmt::Debug for Server {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Server")
            .field("host", &self.host)
            .field("port", &self.port)
            .field("routes", &self.routes)
            .field("layers", &self.layers.len())
            .field("body_limit", &self.body_limit)
            .field("problem_docs", &self.problem_docs)
            .finish()
    }
}

impl Server {
    /// A server that will listen on `host:port` when [run](Self::run).
    pub fn new(host: impl Into<String>, port: u16) -> Self {
        Self {
            host: host.into(),
            port,
            injector: Injector::new(),
            routes: Vec::new(),
            layers: Vec::new(),
            body_limit: None,
            problem_docs: true,
            shutdown: None,
        }
    }

    /// Sets the application's dependency registrations (replacing earlier ones).
    pub fn use_injector(&mut self, injector: Injector) -> &mut Self {
        self.injector = injector;
        self
    }

    /// Adds a route group.
    pub fn add_route(&mut self, route: Route) -> &mut Self {
        self.routes.push(route);
        self
    }

    /// Adds application-wide Tower middleware. Layers added later run first (outermost).
    pub fn layer<L>(&mut self, layer: L) -> &mut Self
    where
        L: Layer<axum::routing::Route> + Clone + Send + Sync + 'static,
        L::Service: Service<Request> + Clone + Send + Sync + 'static,
        <L::Service as Service<Request>>::Response: IntoResponse + 'static,
        <L::Service as Service<Request>>::Error: Into<Infallible> + 'static,
        <L::Service as Service<Request>>::Future: Send + 'static,
    {
        self.layers
            .push(Box::new(move |router: Router| router.layer(layer)));
        self
    }

    /// Maximum accepted request body size in bytes (Axum's default is 2 MiB).
    /// Larger JSON bodies are rejected with `413 payload-too-large`.
    pub fn body_limit(&mut self, bytes: usize) -> &mut Self {
        self.body_limit = Some(bytes);
        self
    }

    /// Serve the problem type documentation pages under `/problems` (default: enabled).
    pub fn problem_docs(&mut self, enabled: bool) -> &mut Self {
        self.problem_docs = enabled;
        self
    }

    /// Future that triggers graceful shutdown. Defaults to Ctrl+C (and SIGTERM on Unix).
    pub fn shutdown_signal(
        &mut self,
        signal: impl Future<Output = ()> + Send + 'static,
    ) -> &mut Self {
        self.shutdown = Some(Box::pin(signal));
        self
    }

    /// The configured listen address.
    pub fn address(&self) -> (&str, u16) {
        (&self.host, self.port)
    }

    /// Builds the fully configured router without binding a socket. Instantiates singletons and
    /// validates routes: duplicate method/path registrations, invalid prefixes and conflicting
    /// path patterns are reported as [`BuildError`]s.
    pub fn build_router(self) -> Result<Router, BuildError> {
        let Self {
            injector,
            routes,
            layers,
            body_limit,
            problem_docs,
            ..
        } = self;

        let container = injector.build();
        container
            .initialize_singletons()
            .map_err(BuildError::Dependency)?;

        let mut order: Vec<String> = Vec::new();
        let mut by_path: HashMap<String, Vec<MethodRouter>> = HashMap::new();
        let mut owners: HashMap<(Method, String), &'static str> = HashMap::new();
        for route in routes {
            validate_prefix(&route.prefix)?;
            for handler in route.handlers {
                if !handler.path().starts_with('/') {
                    return Err(BuildError::InvalidPath {
                        path: handler.path().to_owned(),
                        reason: "handler paths must start with `/`".to_owned(),
                    });
                }
                let full = join_path(&route.prefix, handler.path());
                let name = handler.name();
                for endpoint in handler.endpoints {
                    let key = (endpoint.method.clone(), full.clone());
                    if let Some(first) = owners.insert(key, name) {
                        return Err(BuildError::DuplicateRoute {
                            method: endpoint.method,
                            path: full,
                            first,
                            second: name,
                        });
                    }
                    let router = route
                        .layers
                        .iter()
                        .fold(endpoint.router, |router, layer| layer(router));
                    by_path
                        .entry(full.clone())
                        .or_insert_with(|| {
                            order.push(full.clone());
                            Vec::new()
                        })
                        .push(router);
                }
            }
        }

        // Axum panics on conflicting patterns; detect them first with the same matcher it uses.
        let mut matcher = matchit::Router::new();
        let docs_paths = [
            PROBLEM_DOCS_PATH.to_owned(),
            format!("{PROBLEM_DOCS_PATH}/{{slug}}"),
        ];
        let reserved = if problem_docs { &docs_paths[..] } else { &[] };
        for path in reserved.iter().chain(order.iter()) {
            matcher
                .insert(path.as_str(), ())
                .map_err(|e| BuildError::RouteConflict {
                    path: path.clone(),
                    reason: e.to_string(),
                })?;
        }

        let mut router = Router::new();
        for path in order {
            let merged = by_path
                .remove(&path)
                .into_iter()
                .flatten()
                .reduce(MethodRouter::merge) // methods are distinct: checked above
                .unwrap_or_else(MethodRouter::new);
            router = router.route(&path, merged);
        }
        if problem_docs {
            router = router
                .route(&docs_paths[0], get(problem::docs_index))
                .route(&docs_paths[1], get(problem::docs_page));
        }
        router = router.fallback(route_not_found);
        for layer in layers {
            router = layer(router);
        }
        if let Some(limit) = body_limit {
            router = router.layer(DefaultBodyLimit::max(limit));
        }
        // One outermost middleware opens the request scope and finalizes the response.
        Ok(router.layer(middleware::from_fn_with_state(container, pipeline)))
    }

    /// Binds `host:port` and serves until the shutdown signal, then drains in-flight requests.
    pub async fn run(self) -> Result<(), ServerError> {
        let listener = TcpListener::bind((self.host.as_str(), self.port)).await?;
        self.serve(listener).await
    }

    /// Serves on an existing listener (e.g. one bound to port 0 in tests), with graceful shutdown.
    pub async fn serve(mut self, listener: TcpListener) -> Result<(), ServerError> {
        let signal = self
            .shutdown
            .take()
            .unwrap_or_else(|| Box::pin(default_shutdown_signal()));
        let router = self.build_router()?;
        if let Ok(addr) = listener.local_addr() {
            tracing::info!(%addr, "listening");
        }
        axum::serve(listener, router)
            .with_graceful_shutdown(signal)
            .await?;
        tracing::info!("server stopped");
        Ok(())
    }
}

fn validate_prefix(prefix: &str) -> Result<(), BuildError> {
    let reason = if !(prefix.is_empty() || prefix.starts_with('/')) {
        "route prefixes must be empty or start with `/`"
    } else if prefix.contains(['{', '}']) {
        "route prefixes cannot contain path parameters; declare them in the handler path"
    } else {
        return Ok(());
    };
    Err(BuildError::InvalidPath {
        path: prefix.to_owned(),
        reason: reason.to_owned(),
    })
}

async fn default_shutdown_signal() {
    let ctrl_c = async {
        if let Err(error) = tokio::signal::ctrl_c().await {
            tracing::warn!(%error, "cannot listen for Ctrl+C; graceful shutdown on Ctrl+C disabled");
            std::future::pending::<()>().await;
        }
    };
    #[cfg(unix)]
    let terminate = async {
        match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            Ok(mut signal) => {
                signal.recv().await;
            }
            Err(_) => std::future::pending::<()>().await,
        }
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();
    tokio::select! {
        () = ctrl_c => {}
        () = terminate => {}
    }
    tracing::info!("shutdown signal received");
}

async fn route_not_found() -> Response {
    ProblemDetails::from_status(StatusCode::NOT_FOUND)
        .with_detail("No route matches the requested path.")
        .into_response()
}

/// Opens the request's DI scope (dropped with the request, also on error or cancellation) and
/// finalizes the response: Problem Details for bodyless/foreign errors, no body where HTTP
/// forbids one.
async fn pipeline(
    State(container): State<Container>,
    mut request: Request,
    next: Next,
) -> Response {
    let is_head = request.method() == Method::HEAD;
    request
        .extensions_mut()
        .insert(RequestScope::new(container.create_scope()));
    let response = ensure_problem_body(next.run(request).await);
    let status = response.status();
    if is_head || status == StatusCode::NO_CONTENT || status == StatusCode::NOT_MODIFIED {
        let (mut parts, _) = response.into_parts();
        if !is_head {
            parts.headers.remove(header::CONTENT_LENGTH);
        }
        return Response::from_parts(parts, Body::empty());
    }
    response
}

/// Replaces the body of any error response that is not already Problem Details (e.g. Axum's
/// empty 405, or a plain-text rejection from third-party middleware). Headers are preserved.
fn ensure_problem_body(response: Response) -> Response {
    let status = response.status();
    if !(status.is_client_error() || status.is_server_error()) {
        return response;
    }
    let is_problem = response
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.starts_with(PROBLEM_JSON));
    if is_problem {
        return response;
    }
    let problem = match status {
        StatusCode::METHOD_NOT_ALLOWED => ProblemDetails::from_status(status).with_detail(
            "The request method is not supported by this resource; see the Allow header.",
        ),
        StatusCode::NOT_FOUND => {
            ProblemDetails::from_status(status).with_detail("The requested resource was not found.")
        }
        StatusCode::UNAUTHORIZED => ProblemDetails::from_type(&types::AUTHENTICATION_REQUIRED),
        StatusCode::FORBIDDEN => ProblemDetails::from_type(&types::ACCESS_DENIED),
        StatusCode::PAYLOAD_TOO_LARGE => ProblemDetails::from_type(&types::PAYLOAD_TOO_LARGE),
        StatusCode::UNSUPPORTED_MEDIA_TYPE => {
            ProblemDetails::from_type(&types::UNSUPPORTED_MEDIA_TYPE)
        }
        _ => ProblemDetails::from_status(status),
    };
    let (mut parts, _) = response.into_parts();
    let (problem_parts, body) = problem.into_response().into_parts();
    parts.headers.remove(header::CONTENT_LENGTH);
    parts.headers.remove(header::CONTENT_ENCODING);
    if let Some(content_type) = problem_parts.headers.get(header::CONTENT_TYPE) {
        parts
            .headers
            .insert(header::CONTENT_TYPE, content_type.clone());
    }
    Response::from_parts(parts, body)
}

/// Router construction failure.
#[derive(Debug)]
pub enum BuildError {
    /// A prefix or handler path is malformed.
    InvalidPath {
        /// The offending path.
        path: String,
        /// Why it is invalid.
        reason: String,
    },
    /// Two handlers registered the same method on the same path.
    DuplicateRoute {
        /// HTTP method.
        method: Method,
        /// Full path.
        path: String,
        /// Handler registered first.
        first: &'static str,
        /// Handler registered second.
        second: &'static str,
    },
    /// Two path patterns conflict (e.g. `/users/{id}` and `/users/{name}`).
    RouteConflict {
        /// The pattern that could not be added.
        path: String,
        /// Matcher explanation.
        reason: String,
    },
    /// A singleton could not be created (missing dependency, cycle, factory failure).
    Dependency(DiError),
}

impl fmt::Display for BuildError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidPath { path, reason } => {
                write!(f, "invalid route path `{path}`: {reason}")
            }
            Self::DuplicateRoute {
                method,
                path,
                first,
                second,
            } => write!(
                f,
                "duplicate route {method} {path}: registered by `{first}` and again by `{second}`"
            ),
            Self::RouteConflict { path, reason } => write!(f, "route `{path}` conflicts: {reason}"),
            Self::Dependency(error) => write!(f, "dependency configuration error: {error}"),
        }
    }
}

impl std::error::Error for BuildError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Dependency(error) => Some(error),
            _ => None,
        }
    }
}

/// Failure to start or run the server.
#[derive(Debug)]
pub enum ServerError {
    /// The router could not be built.
    Build(BuildError),
    /// Binding or serving failed.
    Io(std::io::Error),
}

impl fmt::Display for ServerError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Build(error) => error.fmt(f),
            Self::Io(error) => write!(f, "server I/O error: {error}"),
        }
    }
}

impl std::error::Error for ServerError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Build(error) => Some(error),
            Self::Io(error) => Some(error),
        }
    }
}

impl From<BuildError> for ServerError {
    fn from(error: BuildError) -> Self {
        Self::Build(error)
    }
}

impl From<std::io::Error> for ServerError {
    fn from(error: std::io::Error) -> Self {
        Self::Io(error)
    }
}
