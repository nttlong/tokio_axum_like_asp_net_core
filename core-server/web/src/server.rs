use crate::config::{Config, ConfigError, ConfigLoader};
use crate::context::{
    self, BodyMode, CancelOnDrop, ContextInitializer, InvalidProxy, REQUEST_ID_HEADER,
    RequestContext, RequestContextAccessor, TrustedProxies,
};
use crate::error::AppError;
use crate::openapi::{self, SwaggerSettings};
use crate::privilege::EndpointMetadata;
use crate::problem::{self, PROBLEM_DOCS_PATH, PROBLEM_JSON, ProblemDetails, types};
use crate::routing::{Controller, MethodLayerFn, RouteHandler, RouteInfo, Routes, join_path};
use crate::security::{
    AuthMiddleware,    AuthorizationProvider, EndpointSecurity, ErasedInitializer, ErasedPolicy, PolicyBinding,
    guard_request,
};
use crate::upload::{UploadRuntime, UploadScanner, UploadSettings, UploadStats};
use axum::Router;
use axum::body::Body;
use axum::extract::{FromRequestParts, MatchedPath, RawPathParams, Request, State};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{MethodRouter, get};
use http::{HeaderValue, Method, StatusCode, header};
use std::collections::HashMap;
use std::convert::Infallible;
use std::fmt;
use std::future::Future;
use std::marker::PhantomData;
use std::net::SocketAddr;
use std::path::Path;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;
use tokio::net::TcpListener;
use tower::{Layer, Service};
use unvs_commons::{BoxError, BoxFuture, Deps, DiError, Graph, GraphBuilder, Injectable};

pub const ENVIRONMENT_SETTING: &str = "server.environment";
pub const ENVIRONMENT_VARIABLE: &str = "APP_ENV";
pub const DEVELOPMENT: &str = "Development";
pub const PRODUCTION: &str = "Production";

type RouterLayerFn = Arc<dyn Fn(Router) -> Router + Send + Sync>;
type ShutdownSignal = Pin<Box<dyn Future<Output = ()> + Send>>;
struct ControllerOutput {
    name: &'static str,
    prefix: &'static str,
    handlers: Vec<RouteHandler>,
    policies: Vec<PolicyBinding>,
    public: bool,
}

type ControllerRoutes = fn(&Graph) -> Result<ControllerOutput, DiError>;

#[derive(Clone)]
struct ControllerEntry {
    register: fn(&mut GraphBuilder),
    routes: ControllerRoutes,
    endpoints: fn() -> &'static [EndpointMetadata],
}

fn register_controller<C: Controller>(builder: &mut GraphBuilder) {
    builder.provide::<C>();
}

fn controller_routes<C: Controller + Routes<T>, T>(
    graph: &Graph,
) -> Result<ControllerOutput, DiError> {
    let controller = graph.get::<C>()?;
    Ok(ControllerOutput {
        name: std::any::type_name::<C>(),
        prefix: C::PREFIX,
        handlers: <C as Routes<T>>::routes(controller),
        policies: C::auth_binding().into_iter().chain(C::policies()).collect(),
        public: C::PUBLIC,
    })
}

pub struct Group<T = ()> {
    prefix: String,
    layers: Vec<MethodLayerFn>,
    controllers: Vec<ControllerEntry>,
    _data: PhantomData<fn() -> T>,
}

impl<T> Clone for Group<T> {
    fn clone(&self) -> Self {
        Self {
            prefix: self.prefix.clone(),
            layers: self.layers.clone(),
            controllers: self.controllers.clone(),
            _data: PhantomData,
        }
    }
}

impl<T> fmt::Debug for Group<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Group")
            .field("prefix", &self.prefix)
            .field("controllers", &self.controllers.len())
            .field("layers", &self.layers.len())
            .finish()
    }
}

impl<T: Send + Sync + 'static> Group<T> {
    fn new(prefix: impl Into<String>) -> Self {
        Self {
            prefix: prefix.into(),
            layers: Vec::new(),
            controllers: Vec::new(),
            _data: PhantomData,
        }
    }

    pub fn add_controller<C: Controller + Routes<T>>(&mut self) -> &mut Self {
        self.controllers.push(ControllerEntry {
            register: register_controller::<C>,
            routes: controller_routes::<C, T>,
            endpoints: <C as Routes<T>>::endpoints,
        });
        self
    }

    pub fn layer<L>(&mut self, layer: L) -> &mut Self
    where
        L: Layer<axum::routing::Route> + Clone + Send + Sync + 'static,
        L::Service: Service<Request> + Clone + Send + Sync + 'static,
        <L::Service as Service<Request>>::Response: IntoResponse + 'static,
        <L::Service as Service<Request>>::Error: Into<Infallible> + 'static,
        <L::Service as Service<Request>>::Future: Send + 'static,
    {
        self.layers.push(Arc::new(move |router: MethodRouter| {
            router.layer(layer.clone())
        }));
        self
    }

    pub fn prefix(&self) -> &str {
        &self.prefix
    }
}

type InitializerFn = fn(&Graph) -> Result<Arc<dyn ErasedInitializer>, DiError>;
type ScannerFn = fn(&Graph) -> Result<Arc<dyn UploadScanner>, DiError>;

pub struct Server<Ctx = ()> {
    host: String,
    port: u16,
    di: GraphBuilder,
    config: Option<Arc<Config>>,
    groups: Vec<Group<Ctx>>,
    layers: Vec<RouterLayerFn>,
    body_limit: Option<usize>,
    trusted_proxies: TrustedProxies,
    problem_docs: bool,
    shutdown: std::sync::Mutex<Option<ShutdownSignal>>,
    shutdown_timeout: Duration,
    initializer: Option<(&'static str, InitializerFn)>,
    auth: Option<PolicyBinding>,
    upload_settings: UploadSettings,
    upload_scanner: Option<(&'static str, ScannerFn)>,
    environment: Option<String>,
    swagger: SwaggerSettings,
    _data: PhantomData<fn() -> Ctx>,
}

impl<Ctx> fmt::Debug for Server<Ctx> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Server")
            .field("host", &self.host)
            .field("port", &self.port)
            .field("di", &self.di)
            .field("groups", &self.groups)
            .field("layers", &self.layers.len())
            .field("body_limit", &self.body_limit)
            .field("problem_docs", &self.problem_docs)
            .finish_non_exhaustive()
    }
}

pub struct Application {
    router: Router,
    routes: Vec<RouteInfo>,
    uploads: Option<Arc<UploadRuntime>>,
    graph: Graph,
    config: Arc<Config>,
    environment: String,
    problem_docs: bool,
    swagger: Option<String>,
}

impl fmt::Debug for Application {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Application")
            .field("graph", &self.graph)
            .finish_non_exhaustive()
    }
}

impl Application {
    pub fn router(&self) -> Router {
        self.router.clone()
    }

    pub fn routes(&self) -> &[RouteInfo] {
        &self.routes
    }

    pub fn upload_stats(&self) -> UploadStats {
        self.uploads.as_ref().map(|u| u.stats()).unwrap_or_default()
    }

    pub fn endpoints(&self) -> Vec<&'static EndpointMetadata> {
        let mut seen: Vec<&'static EndpointMetadata> = Vec::new();
        for endpoint in self.routes.iter().filter_map(|r| r.endpoint) {
            if !seen.iter().any(|e| std::ptr::eq(*e, endpoint)) {
                seen.push(endpoint);
            }
        }
        seen
    }

    pub fn graph(&self) -> &Graph {
        &self.graph
    }

    pub fn config(&self) -> &Arc<Config> {
        &self.config
    }

    pub fn environment(&self) -> &str {
        &self.environment
    }

    pub fn is_development(&self) -> bool {
        self.environment.eq_ignore_ascii_case(DEVELOPMENT)
    }

    pub fn swagger_path(&self) -> Option<&str> {
        self.swagger.as_deref()
    }

    pub fn into_router(self) -> Router {
        self.router
    }

    pub async fn shutdown(self) -> Vec<DiError> {
        let Self { router, graph, .. } = self;
        drop(router);
        graph.shutdown().await
    }
}

impl Server {
    pub fn new(host: impl Into<String>, port: u16) -> Self {
        Self::create(host.into(), port)
    }
}

pub trait ContextServer: Sized {
    fn new(host: impl Into<String>, port: u16) -> Self;
}

impl<Ctx: Send + Sync + 'static> ContextServer for Server<Ctx> {
    fn new(host: impl Into<String>, port: u16) -> Self {
        Self::create(host.into(), port)
    }
}

struct InitializerAdapter<I, T>(Arc<I>, PhantomData<fn() -> T>);

impl<I, T> ErasedInitializer for InitializerAdapter<I, T>
where
    I: ContextInitializer<T>,
    T: Send + Sync + 'static,
{
    fn initialize<'a>(
        &'a self,
        context: &'a RequestContext,
    ) -> BoxFuture<'a, Result<(), AppError>> {
        Box::pin(async move {
            let data = self.0.initialize(context).await?;
            if context.set_data(data) {
                Ok(())
            } else {
                Err(AppError::internal(std::io::Error::other(
                    "request context data was already initialized",
                )))
            }
        })
    }
}

fn resolve_scanner<S: UploadScanner + Injectable>(
    graph: &Graph,
) -> Result<Arc<dyn UploadScanner>, DiError> {
    let scanner: Arc<dyn UploadScanner> = graph.get::<S>()?;
    Ok(scanner)
}

fn resolve_initializer<I, T>(graph: &Graph) -> Result<Arc<dyn ErasedInitializer>, DiError>
where
    I: ContextInitializer<T> + Injectable,
    T: Send + Sync + 'static,
{
    let initializer = graph.get::<I>()?;
    Ok(Arc::new(InitializerAdapter::<I, T>(
        initializer,
        PhantomData,
    )))
}

impl<Ctx: Send + Sync + 'static> Server<Ctx> {
    fn create(host: String, port: u16) -> Self {
        Self {
            host,
            port,
            di: GraphBuilder::new(),
            config: None,
            groups: vec![Group::new("")],
            layers: Vec::new(),
            body_limit: None,
            trusted_proxies: TrustedProxies::new(),
            problem_docs: true,
            shutdown: std::sync::Mutex::new(None),
            shutdown_timeout: Duration::from_secs(30),
            initializer: None,
            auth: None,
            upload_settings: UploadSettings::default(),
            upload_scanner: None,
            environment: None,
            swagger: SwaggerSettings::default(),
            _data: PhantomData,
        }
    }

    pub fn upload_settings(&mut self, settings: UploadSettings) -> &mut Self {
        self.upload_settings = settings;
        self
    }

    pub fn upload_scanner<S>(&mut self) -> &mut Self
    where
        S: UploadScanner + Injectable,
    {
        if !self.di.contains::<S>() {
            self.di.provide::<S>();
        }
        self.upload_scanner = Some((std::any::type_name::<S>(), resolve_scanner::<S>));
        self
    }

    pub fn use_auth<A>(&mut self) -> &mut Self
    where
        A: AuthMiddleware + Injectable,
    {
        if !self.di.contains::<A>() {
            self.di.provide::<A>();
        }
        self.auth = Some(PolicyBinding::middleware::<A>());
        self
    }

    pub fn context_initializer<I>(&mut self) -> &mut Self
    where
        I: ContextInitializer<Ctx> + Injectable,
    {
        if !self.di.contains::<I>() {
            self.di.provide::<I>();
        }
        self.initializer = Some((std::any::type_name::<I>(), resolve_initializer::<I, Ctx>));
        self
    }

    pub fn endpoint_catalog(&self) -> Vec<&'static EndpointMetadata> {
        self.groups
            .iter()
            .flat_map(|g| g.controllers.iter())
            .flat_map(|c| (c.endpoints)().iter())
            .collect()
    }

    pub fn load_config(&mut self, path: impl AsRef<Path>) -> Result<&mut Self, ConfigError> {
        let config = ConfigLoader::new().file(path.as_ref()).load()?;
        self.config = Some(Arc::new(config));
        Ok(self)
    }

    pub fn use_config(&mut self, config: Config) -> &mut Self {
        self.config = Some(Arc::new(config));
        self
    }

    pub fn config(&self) -> Option<&Arc<Config>> {
        self.config.as_ref()
    }

    pub fn di(&mut self) -> &mut GraphBuilder {
        &mut self.di
    }

    pub fn provide<T: Injectable>(&mut self) -> &mut Self {
        self.di.provide::<T>();
        self
    }

    pub fn factory<T, D, E>(
        &mut self,
        factory: impl Fn(D) -> Result<T, E> + Send + Sync + 'static,
    ) -> &mut Self
    where
        T: Send + Sync + 'static,
        D: Deps,
        E: Into<BoxError>,
    {
        self.di.factory::<T, D, E>(factory);
        self
    }

    pub fn factory_arc<T, D, E>(
        &mut self,
        factory: impl Fn(D) -> Result<Arc<T>, E> + Send + Sync + 'static,
    ) -> &mut Self
    where
        T: ?Sized + Send + Sync + 'static,
        D: Deps,
        E: Into<BoxError>,
    {
        self.di.factory_arc::<T, D, E>(factory);
        self
    }

    pub fn async_factory<T, D, E, Fut>(
        &mut self,
        factory: impl Fn(D) -> Fut + Send + Sync + 'static,
    ) -> &mut Self
    where
        T: Send + Sync + 'static,
        D: Deps,
        E: Into<BoxError>,
        Fut: Future<Output = Result<T, E>> + Send + 'static,
    {
        self.di.async_factory::<T, D, E, Fut>(factory);
        self
    }

    pub fn instance<T: ?Sized + Send + Sync + 'static>(&mut self, instance: Arc<T>) -> &mut Self {
        self.di.instance(instance);
        self
    }

    pub fn bind<T, I>(&mut self, convert: fn(Arc<I>) -> Arc<T>) -> &mut Self
    where
        T: ?Sized + Send + Sync + 'static,
        I: ?Sized + Send + Sync + 'static,
    {
        self.di.bind::<T, I>(convert);
        self
    }

    pub fn factory_of<T, D>(&mut self, make: impl Fn(&D) -> T + Send + Sync + 'static) -> &mut Self
    where
        T: 'static,
        D: Deps,
    {
        self.di.factory_of::<T, D>(make);
        self
    }

    pub fn replace(&mut self, register: impl FnOnce(&mut GraphBuilder)) -> &mut Self {
        self.di.replace(register);
        self
    }

    pub fn use_memory_cache(&mut self) -> &mut Self {
        self.di.use_memory_cache();
        self
    }

    pub fn use_cache(&mut self, settings: unvs_commons::CacheSettings) -> &mut Self {
        self.di.use_cache(settings);
        self
    }

    pub fn use_cache_from_config(&mut self, path: &str) -> &mut Self {
        self.di.use_cache_from_config(path);
        self
    }

    pub fn use_cache_backend<C, Fut>(
        &mut self,
        connect: impl Fn() -> Fut + Send + Sync + 'static,
    ) -> &mut Self
    where
        C: unvs_commons::Cache + 'static,
        Fut: Future<Output = Result<C, BoxError>> + Send + 'static,
    {
        self.di.use_cache_backend(connect);
        self
    }

    #[cfg(feature = "db")]
    pub fn use_db(&mut self, url: impl Into<String>) -> &mut Self {
        self.di.use_db(url);
        self
    }

    #[cfg(feature = "db")]
    pub fn use_db_from_config(&mut self, path: &str) -> &mut Self {
        self.di.use_db_from_config(path);
        self
    }

    pub fn use_memory_bus(&mut self) -> &mut Self {
        self.di.use_memory_bus();
        self
    }

    pub fn use_bus(&mut self, settings: unvs_commons::BusSettings) -> &mut Self {
        self.di.use_bus(settings);
        self
    }

    pub fn use_bus_from_config(&mut self, path: &str) -> &mut Self {
        self.di.use_bus_from_config(path);
        self
    }

    pub fn use_bus_backend<B, Fut>(
        &mut self,
        connect: impl Fn() -> Fut + Send + Sync + 'static,
    ) -> &mut Self
    where
        B: unvs_commons::MessageBus + 'static,
        Fut: Future<Output = Result<B, BoxError>> + Send + 'static,
    {
        self.di.use_bus_backend(connect);
        self
    }

    pub fn on_start<T, E, Fut>(
        &mut self,
        hook: impl Fn(Arc<T>) -> Fut + Send + Sync + 'static,
    ) -> &mut Self
    where
        T: ?Sized + Send + Sync + 'static,
        E: Into<BoxError>,
        Fut: Future<Output = Result<(), E>> + Send + 'static,
    {
        self.di.on_start::<T, E, Fut>(hook);
        self
    }

    pub fn on_stop<T, E, Fut>(
        &mut self,
        hook: impl Fn(Arc<T>) -> Fut + Send + Sync + 'static,
    ) -> &mut Self
    where
        T: ?Sized + Send + Sync + 'static,
        E: Into<BoxError>,
        Fut: Future<Output = Result<(), E>> + Send + 'static,
    {
        self.di.on_stop::<T, E, Fut>(hook);
        self
    }

    pub fn add_controller<C: Controller + Routes<Ctx>>(&mut self) -> &mut Self {
        self.groups[0].add_controller::<C>();
        self
    }

    pub fn group(&mut self, prefix: impl Into<String>) -> &mut Group<Ctx> {
        self.groups.push(Group::new(prefix));
        let last = self.groups.len() - 1;
        &mut self.groups[last]
    }

    pub fn layer<L>(&mut self, layer: L) -> &mut Self
    where
        L: Layer<axum::routing::Route> + Clone + Send + Sync + 'static,
        L::Service: Service<Request> + Clone + Send + Sync + 'static,
        <L::Service as Service<Request>>::Response: IntoResponse + 'static,
        <L::Service as Service<Request>>::Error: Into<Infallible> + 'static,
        <L::Service as Service<Request>>::Future: Send + 'static,
    {
        self.layers
            .push(Arc::new(move |router: Router| router.layer(layer.clone())));
        self
    }

    pub fn body_limit(&mut self, bytes: usize) -> &mut Self {
        self.body_limit = Some(bytes);
        self
    }

    pub fn trusted_proxies<I, S>(&mut self, proxies: I) -> Result<&mut Self, InvalidProxy>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        let parsed = TrustedProxies::parse(proxies)?;
        for net in parsed.nets() {
            self.trusted_proxies.push(*net);
        }
        Ok(self)
    }

    pub fn problem_docs(&mut self, enabled: bool) -> &mut Self {
        self.problem_docs = enabled;
        self
    }

    pub fn shutdown_signal(
        &mut self,
        signal: impl Future<Output = ()> + Send + 'static,
    ) -> &mut Self {
        *self
            .shutdown
            .get_mut()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(Box::pin(signal));
        self
    }

    pub fn shutdown_timeout(&mut self, timeout: Duration) -> &mut Self {
        self.shutdown_timeout = timeout;
        self.di.hook_timeout(timeout);
        self
    }

    pub fn environment(&mut self, name: impl Into<String>) -> &mut Self {
        self.environment = Some(name.into());
        self
    }

    pub fn swagger(&mut self, enabled: bool) -> &mut Self {
        self.swagger.enabled = Some(enabled);
        self
    }

    pub fn swagger_login(&mut self, login: openapi::SwaggerLogin) -> &mut Self {
        self.swagger.logins.push(login);
        self
    }

    pub fn swagger_client_id(&mut self, client_id: impl Into<String>) -> &mut Self {
        self.swagger.client_id = Some(client_id.into());
        self
    }

    pub fn swagger_settings(&mut self, settings: SwaggerSettings) -> &mut Self {
        self.swagger = settings;
        self
    }

    pub fn address(&self) -> (&str, u16) {
        (&self.host, self.port)
    }

    pub async fn build(&self) -> Result<Application, BuildError> {
        let mut di = self.di.clone();
        if !di.contains::<RequestContextAccessor>() {
            di.instance(Arc::new(RequestContextAccessor::new()));
        }
        if !di.contains::<RequestContextAccessor<Ctx>>() {
            di.instance(Arc::new(RequestContextAccessor::<Ctx>::typed()));
        }
        let unit = std::any::TypeId::of::<Ctx>() == std::any::TypeId::of::<()>();
        if !unit && self.initializer.is_none() {
            return Err(BuildError::Context {
                reason: format!(
                    "`Server<{data}>` needs a context initializer that builds `{data}` for every request: implement `ContextInitializer<{data}>` for an injectable type and call `server.context_initializer::<YourInitializer>()`",
                    data = std::any::type_name::<Ctx>()
                ),
            });
        }
        for group in &self.groups {
            validate_prefix(&group.prefix)?;
            for controller in &group.controllers {
                (controller.register)(&mut di);
            }
        }
        let config = self
            .config
            .clone()
            .unwrap_or_else(|| Arc::new(Config::empty()));
        if !di.contains::<Config>() {
            di.instance(Arc::clone(&config));
        }
        let environment = self.resolve_environment(&config);
        let swagger = self
            .swagger
            .enabled
            .unwrap_or_else(|| environment.eq_ignore_ascii_case(DEVELOPMENT));
        let graph = di.build().await.map_err(BuildError::Dependency)?;
        let (router, routes, uploads) = match self.assemble(&graph, swagger) {
            Ok(assembled) => assembled,
            Err(error) => {
                let failures = graph.shutdown().await;
                for failure in failures {
                    tracing::error!(error = %failure, "rollback after a failed build");
                }
                return Err(error);
            }
        };
        Ok(Application {
            router,
            routes,
            uploads,
            graph,
            config,
            environment,
            problem_docs: self.problem_docs,
            swagger: swagger.then(|| self.swagger.ui_path.clone()),
        })
    }

    fn resolve_environment(&self, config: &Config) -> String {
        self.environment
            .clone()
            .or_else(|| config.get_opt::<String>(ENVIRONMENT_SETTING).ok().flatten())
            .or_else(|| std::env::var(ENVIRONMENT_VARIABLE).ok())
            .map(|name| name.trim().to_owned())
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| {
                if cfg!(debug_assertions) {
                    DEVELOPMENT.to_owned()
                } else {
                    PRODUCTION.to_owned()
                }
            })
    }

    pub async fn build_router(&self) -> Result<Router, BuildError> {
        Ok(self.build().await?.into_router())
    }

    #[allow(clippy::type_complexity)]
    fn assemble(
        &self,
        graph: &Graph,
        swagger: bool,
    ) -> Result<(Router, Vec<RouteInfo>, Option<Arc<UploadRuntime>>), BuildError> {
        let limit = self.body_limit.unwrap_or(context::DEFAULT_BODY_LIMIT);
        let mut uploads: Option<Arc<UploadRuntime>> = None;
        let initializer = match self.initializer {
            Some((name, resolve)) => Some(resolve(graph).map_err(|error| BuildError::Context {
                reason: format!("the context initializer `{name}` cannot be resolved ({error})"),
            })?),
            None => None,
        };
        let mut order: Vec<String> = Vec::new();
        let mut by_path: HashMap<String, Vec<MethodRouter>> = HashMap::new();
        let mut owners: HashMap<(Method, String), String> = HashMap::new();
        let mut routes: Vec<RouteInfo> = Vec::new();
        let mut authorizer: Option<Option<Arc<dyn AuthorizationProvider>>> = None;
        for group in &self.groups {
            for controller in &group.controllers {
                let ControllerOutput {
                    name: controller_name,
                    prefix,
                    handlers,
                    policies: bindings,
                    public: controller_public,
                } = (controller.routes)(graph).map_err(BuildError::Dependency)?;
                validate_prefix(prefix)?;
                let group_prefix = join_path(&group.prefix, prefix);
                let controller_policies = resolve_policies(graph, controller_name, &bindings)?;
                let security_error = |reason: String| BuildError::Security {
                    controller: short_name(controller_name).to_owned(),
                    reason,
                };
                for mut handler in handlers {
                    let route_bindings = std::mem::take(&mut handler.policies);
                    let mut combined: Vec<PolicyBinding> = if handler.public {
                        route_bindings.clone()
                    } else {
                        bindings.iter().chain(&route_bindings).cloned().collect()
                    };
                    let mut inherited = !handler.public && route_bindings.is_empty();
                    if let Some(global) = &self.auth
                        && !handler.public
                        && !controller_public
                        && !combined.iter().any(PolicyBinding::authenticates)
                    {
                        combined.insert(0, global.clone());
                        inherited = false;
                    }
                    let mut authenticated = false;
                    for binding in &combined {
                        if binding.requires_identity() && !authenticated {
                            return Err(security_error(format!(
                                "`{}`: policy `{}` needs an authenticated caller, but no authentication runs before it; implement `AuthController`, add an `#[auth_policy]`, or call `server.use_auth::<YourAuth>()`",
                                handler.name(),
                                short_name(binding.name())
                            )));
                        }
                        authenticated |= binding.authenticates();
                    }
                    let policies = if inherited {
                        Arc::clone(&controller_policies)
                    } else {
                        resolve_policies(graph, controller_name, &combined)?
                    };
                    let policy_names: Vec<&'static str> =
                        combined.iter().map(PolicyBinding::name).collect();
                    let authentication_end = combined
                        .iter()
                        .position(PolicyBinding::authenticates)
                        .map_or(0, |index| index + 1);
                    let authenticates = authentication_end > 0;
                    if !handler.path().starts_with('/') {
                        return Err(BuildError::InvalidPath {
                            path: handler.path().to_owned(),
                            reason: "handler paths must start with `/`".to_owned(),
                        });
                    }
                    let full = join_path(&group_prefix, handler.path());
                    let name = format!("{}::{}", short_name(controller_name), handler.name());
                    let mode = handler.body_mode;
                    let upload = if handler.upload {
                        Some(self.upload_runtime(graph, &mut uploads)?)
                    } else {
                        None
                    };
                    let endpoint_limit = upload.as_ref().map_or(limit, |u| {
                        usize::try_from(u.settings.max_request_size).unwrap_or(usize::MAX)
                    });
                    let endpoint = handler.endpoint;
                    let requirement = handler.privileges();
                    if requirement.is_some() && !authenticates {
                        return Err(security_error(format!(
                            "`{}` requires privileges but nothing authenticates it; implement `AuthController` for the controller, add an `#[auth_policy]`, or call `server.use_auth::<YourAuth>()` (and remove `#[public]`)",
                            handler.name()
                        )));
                    }
                    if requirement.is_some() || authenticates {
                        let bound = authorizer
                            .get_or_insert_with(|| graph.get::<dyn AuthorizationProvider>().ok());
                        match (requirement, bound) {
                            (Some(_), None) => {
                                let error = graph
                                    .get::<dyn AuthorizationProvider>()
                                    .err()
                                    .map_or_else(String::new, |e| e.to_string());
                                return Err(security_error(format!(
                                    "`{}` requires privileges, but no authorization provider is available ({error}); bind one, e.g. `server.instance::<dyn AuthorizationProvider>(Arc::new(MyAuthorizer))`",
                                    handler.name()
                                )));
                            }
                            (None, Some(provider)) if provider.requires_privileges() => {
                                return Err(security_error(format!(
                                    "`{}` is protected but declares no privilege requirement, and the authorization provider requires one; add `#[privileges(...)]` (or `#[privileges()]` to infer it from the handler name)",
                                    handler.name()
                                )));
                            }
                            _ => {}
                        }
                    }
                    if (requirement.is_some() || !policies.is_empty()) && endpoint.is_none() {
                        return Err(security_error(format!(
                            "`{}` is protected but has no endpoint metadata; register it through `#[routes]`",
                            handler.name()
                        )));
                    }
                    let security = (!policies.is_empty() || requirement.is_some()).then(|| {
                        Arc::new(EndpointSecurity {
                            policies: Arc::clone(&policies),
                            authentication_end,
                            requirement,
                            authorizer: requirement.and_then(|_| authorizer.clone().flatten()),
                        })
                    });
                    for endpoint_router in handler.endpoints {
                        routes.push(RouteInfo {
                            method: endpoint_router.method.clone(),
                            path: full.clone(),
                            handler: name.clone(),
                            policies: policy_names.clone(),
                            privileges: requirement.copied(),
                            endpoint,
                        });
                        let key = (endpoint_router.method.clone(), full.clone());
                        if let Some(first) = owners.insert(key, name.clone()) {
                            return Err(BuildError::DuplicateRoute {
                                method: endpoint_router.method,
                                path: full,
                                first,
                                second: name,
                            });
                        }
                        let prepared =
                            endpoint_router.router.layer(middleware::from_fn_with_state(
                                EndpointConfig {
                                    mode,
                                    limit: endpoint_limit,
                                    upload: upload.clone(),
                                    endpoint,
                                    security: security.clone(),
                                    initializer: initializer.clone(),
                                },
                                prepare_endpoint,
                            ));
                        let router = group
                            .layers
                            .iter()
                            .fold(prepared, |router, layer| layer(router));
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
        }

        let mut matcher = matchit::Router::new();
        let docs_paths = [
            PROBLEM_DOCS_PATH.to_owned(),
            format!("{PROBLEM_DOCS_PATH}/{{slug}}"),
        ];
        let reserved = if self.problem_docs {
            &docs_paths[..]
        } else {
            &[]
        };
        let swagger_paths = if swagger {
            for path in [&self.swagger.openapi_path, &self.swagger.ui_path] {
                if !path.starts_with('/') {
                    return Err(BuildError::InvalidPath {
                        path: path.clone(),
                        reason: "swagger paths must start with `/`".to_owned(),
                    });
                }
            }
            vec![
                self.swagger.openapi_path.clone(),
                self.swagger.ui_path.clone(),
                self.swagger.redirect_path(),
            ]
        } else {
            Vec::new()
        };
        for path in reserved.iter().chain(swagger_paths.iter()).chain(order.iter()) {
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
                .reduce(MethodRouter::merge)
                .unwrap_or_else(MethodRouter::new);
            router = router.route(&path, merged);
        }
        if self.problem_docs {
            router = router
                .route(&docs_paths[0], get(problem::docs_index))
                .route(&docs_paths[1], get(problem::docs_page));
        }
        if swagger {
            let document = Arc::new(openapi::generate(&self.swagger, &routes).to_string());
            let page = Arc::new(openapi::swagger_html(&self.swagger));
            router = router
                .route(
                    &self.swagger.openapi_path,
                    get(move || {
                        let document = Arc::clone(&document);
                        async move {
                            (
                                [(header::CONTENT_TYPE, "application/json")],
                                document.as_str().to_owned(),
                            )
                        }
                    }),
                )
                .route(
                    &self.swagger.ui_path,
                    get(move || {
                        let page = Arc::clone(&page);
                        async move { axum::response::Html(page.as_str().to_owned()) }
                    }),
                )
                .route(
                    &self.swagger.redirect_path(),
                    get(|| async { axum::response::Html(openapi::oauth2_redirect_html()) }),
                );
        }
        router = router.fallback(route_not_found);
        for layer in &self.layers {
            router = layer(router);
        }
        if let Some(limit) = self.body_limit {
            router = router.layer(axum::extract::DefaultBodyLimit::max(limit));
        }
        let declared_limit = uploads.as_ref().map_or(limit, |u| {
            limit.max(usize::try_from(u.settings.max_request_size).unwrap_or(usize::MAX))
        });
        let state = Arc::new(PipelineState {
            trusted_proxies: self.trusted_proxies.clone(),
            limit,
            declared_limit,
        });
        Ok((
            router.layer(middleware::from_fn_with_state(state, pipeline)),
            routes,
            uploads,
        ))
    }

    fn upload_runtime(
        &self,
        graph: &Graph,
        slot: &mut Option<Arc<UploadRuntime>>,
    ) -> Result<Arc<UploadRuntime>, BuildError> {
        if let Some(runtime) = slot {
            return Ok(Arc::clone(runtime));
        }
        let scanner = match self.upload_scanner {
            Some((name, resolve)) => Some(resolve(graph).map_err(|error| BuildError::Upload {
                reason: format!("the upload scanner `{name}` cannot be resolved ({error})"),
            })?),
            None => None,
        };
        let settings = self.upload_settings.clone();
        std::fs::create_dir_all(&settings.temp_dir).map_err(|error| BuildError::Upload {
            reason: format!(
                "the temporary upload directory `{}` cannot be created ({error})",
                settings.temp_dir.display()
            ),
        })?;
        let runtime = Arc::new(UploadRuntime::new(settings, scanner));
        *slot = Some(Arc::clone(&runtime));
        Ok(runtime)
    }

    pub async fn run_async(self) -> Result<(), ServerError> {
        let listener = TcpListener::bind((self.host.as_str(), self.port)).await?;
        self.serve(listener).await
    }

    pub fn run(self) -> Result<(), ServerError> {
        if tokio::runtime::Handle::try_current().is_ok() {
            return Err(ServerError::NestedRuntime);
        }
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .map_err(ServerError::Io)?;
        runtime.block_on(self.run_async())
    }

    pub async fn serve(mut self, listener: TcpListener) -> Result<(), ServerError> {
        let signal = self
            .shutdown
            .get_mut()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take()
            .unwrap_or_else(|| Box::pin(default_shutdown_signal()));
        let application = self.build().await?;
        if let Ok(addr) = listener.local_addr() {
            let url = browse_url(addr);
            tracing::info!(%addr, %url, environment = application.environment(), "listening");
            print_banner(&application, &url);
        }
        let served = axum::serve(
            listener,
            application
                .router()
                .into_make_service_with_connect_info::<SocketAddr>(),
        )
        .with_graceful_shutdown(signal)
        .await;
        let failures = application.shutdown().await;
        served?;
        tracing::info!("server stopped");
        if failures.is_empty() {
            Ok(())
        } else {
            Err(ServerError::Shutdown(failures))
        }
    }
}

fn browse_url(addr: SocketAddr) -> String {
    let ip = addr.ip();
    if ip.is_unspecified() || ip.is_loopback() {
        format!("http://localhost:{}", addr.port())
    } else {
        format!("http://{addr}")
    }
}

fn print_banner(application: &Application, url: &str) {
    use std::io::Write;
    let mut out = std::io::stdout().lock();
    let _ = writeln!(out, "Now listening on: {url}");
    if !application.is_development() {
        let _ = out.flush();
        return;
    }
    let _ = writeln!(out, "Hosting environment: {}", application.environment());
    if let Some(path) = application.swagger_path() {
        let _ = writeln!(out, "Swagger UI: {url}{path}");
    }
    if application.problem_docs {
        let _ = writeln!(out, "Problem docs: {url}{PROBLEM_DOCS_PATH}");
    }
    let _ = writeln!(out, "Press Ctrl+C to shut down.");
    let _ = out.flush();
}

fn short_name(type_name: &str) -> &str {
    type_name.rsplit("::").next().unwrap_or(type_name)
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

struct PipelineState {
    trusted_proxies: TrustedProxies,
    limit: usize,
    declared_limit: usize,
}

#[derive(Clone)]
struct EndpointConfig {
    mode: BodyMode,
    limit: usize,
    endpoint: Option<&'static EndpointMetadata>,
    security: Option<Arc<EndpointSecurity>>,
    initializer: Option<Arc<dyn ErasedInitializer>>,
    upload: Option<Arc<UploadRuntime>>,
}

fn resolve_policies(
    graph: &Graph,
    controller: &'static str,
    bindings: &[PolicyBinding],
) -> Result<Arc<[Arc<dyn ErasedPolicy>]>, BuildError> {
    let mut seen = std::collections::HashSet::new();
    let mut policies = Vec::with_capacity(bindings.len());
    for binding in bindings {
        if !seen.insert(binding.type_id()) {
            return Err(BuildError::Security {
                controller: short_name(controller).to_owned(),
                reason: format!("policy `{}` is declared more than once", binding.name()),
            });
        }
        let policy = binding.resolve(graph).map_err(|error| BuildError::Security {
            controller: short_name(controller).to_owned(),
            reason: format!(
                "policy `{}` cannot be resolved ({error}); register it with `provide!(server, {})`",
                binding.name(),
                short_name(binding.name())
            ),
        })?;
        policies.push(policy);
    }
    Ok(policies.into())
}

async fn pipeline(
    State(state): State<Arc<PipelineState>>,
    mut request: Request,
    next: Next,
) -> Response {
    let is_head = request.method() == Method::HEAD;
    let context = RequestContext::from_request(
        request.method(),
        request.uri(),
        request.version(),
        request.headers(),
        request.extensions(),
        &state.trusted_proxies,
        state.limit,
    );
    let declared_too_large = request
        .headers()
        .get(header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.trim().parse::<u64>().ok())
        .is_some_and(|len| len > state.declared_limit as u64);
    let response = if declared_too_large {
        context::content_too_large(context.path()).into_response()
    } else {
        request.extensions_mut().insert(context.clone());
        let guard = CancelOnDrop::new(&context);
        let response = RequestContextAccessor::scope(context.clone(), next.run(request)).await;
        guard.disarm();
        response
    };
    let mut response = ensure_problem_body(response, context.path());
    if !response.headers().contains_key(REQUEST_ID_HEADER)
        && let Ok(value) = HeaderValue::from_str(context.request_id())
    {
        response.headers_mut().insert(REQUEST_ID_HEADER, value);
    }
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

async fn prepare_endpoint(
    State(config): State<EndpointConfig>,
    request: Request,
    next: Next,
) -> Response {
    let Some(context) = RequestContext::from_extensions(request.extensions()) else {
        if config.security.is_some() || config.initializer.is_some() {
            return AppError::internal(std::io::Error::other(
                "protected endpoint reached without a request context",
            ))
            .into_response();
        }
        return next.run(request).await;
    };
    let (mut parts, body) = request.into_parts();
    let pattern = parts
        .extensions
        .get::<MatchedPath>()
        .map(|m| m.as_str().to_owned());
    let params = match RawPathParams::from_request_parts(&mut parts, &()).await {
        Ok(raw) => raw
            .iter()
            .map(|(k, v)| (k.to_owned(), v.to_owned()))
            .collect(),
        Err(_) => Vec::new(),
    };
    context.set_route(pattern, params);
    if let Some(endpoint) = config.endpoint {
        context.set_endpoint(endpoint);
    }
    if (config.security.is_some() || config.initializer.is_some())
        && let Err(error) = guard_request(
            config.security.as_deref(),
            config.initializer.as_deref(),
            &context,
        )
        .await
    {
        return error.into_response();
    }
    let declared = parts
        .headers
        .get(header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.trim().parse::<u64>().ok());
    if declared.is_some_and(|len| len > config.limit as u64) {
        return context::content_too_large(context.path()).into_response();
    }
    if let Some(upload) = &config.upload {
        parts.extensions.insert(Arc::clone(upload));
    }
    let body = match config.mode {
        BodyMode::Buffered => match context::buffer_body(body, config.limit).await {
            Ok(bytes) => {
                context.set_buffered(bytes.clone());
                Body::from(bytes)
            }
            Err(error) => return context::body_read_error(&error, context.path()).into_response(),
        },
        BodyMode::Streaming => {
            context.set_stream(context::limited(body, config.limit));
            Body::empty()
        }
    };
    next.run(Request::from_parts(parts, body)).await
}

fn ensure_problem_body(response: Response, instance: &str) -> Response {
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
        StatusCode::PAYLOAD_TOO_LARGE => context::content_too_large(instance),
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

#[derive(Debug)]
pub enum BuildError {
    InvalidPath {
        path: String,
        reason: String,
    },
    DuplicateRoute {
        method: Method,
        path: String,
        first: String,
        second: String,
    },
    RouteConflict {
        path: String,
        reason: String,
    },
    Dependency(DiError),
    Config(ConfigError),
    Security {
        controller: String,
        reason: String,
    },
    Context {
        reason: String,
    },
    Upload {
        reason: String,
    },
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
            Self::Dependency(error) => {
                write!(f, "dependency graph error: {error}")?;
                if let DiError::Missing { type_name, .. } = error
                    && let Some(section) = contract_section(type_name)
                {
                    write!(
                        f,
                        "; `{type_name}` is implemented by your application: bind it with `{section}`"
                    )?;
                }
                Ok(())
            }
            Self::Config(error) => write!(f, "configuration error: {error}"),
            Self::Security { controller, reason } => {
                write!(f, "security binding error in `{controller}`: {reason}")
            }
            Self::Context { reason } => write!(f, "request context error: {reason}"),
            Self::Upload { reason } => write!(f, "upload configuration error: {reason}"),
        }
    }
}

impl std::error::Error for BuildError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Dependency(error) => Some(error),
            Self::Config(error) => Some(error),
            _ => None,
        }
    }
}

#[derive(Debug)]
pub enum ServerError {
    Build(BuildError),
    Io(std::io::Error),
    NestedRuntime,
    Shutdown(Vec<DiError>),
}

impl fmt::Display for ServerError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Build(error) => error.fmt(f),
            Self::Io(error) => write!(f, "server I/O error: {error}"),
            Self::NestedRuntime => f.write_str(
                "Server::run() was called inside a Tokio runtime; use `server.run_async().await` there",
            ),
            Self::Shutdown(errors) => write!(
                f,
                "shutdown hooks failed: {}",
                errors
                    .iter()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>()
                    .join("; ")
            ),
        }
    }
}

impl std::error::Error for ServerError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Build(error) => Some(error),
            Self::Io(error) => Some(error),
            _ => None,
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

fn contract_section(type_name: &str) -> Option<&'static str> {
    let path = type_name.strip_prefix("dyn ")?;
    match path.strip_prefix("unvs_web::security::")? {
        "AuthenticationProvider" => {
            Some("server.instance::<dyn AuthenticationProvider>(Arc::new(MyAuthentication))")
        }
        "AuthorizationProvider" => {
            Some("server.instance::<dyn AuthorizationProvider>(Arc::new(MyAuthorization))")
        }
        _ => None,
    }
}
