
pub use unvs_macros::injectable;

pub mod container;
pub use container::{Container, ContainerBuilder, ContainerError};

use std::any::{Any, TypeId, type_name};
use std::collections::{HashMap, HashSet};
use std::error::Error;
use std::fmt;
use std::future::Future;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::task::{Context, Poll};
use std::time::Duration;

pub type BoxError = Box<dyn Error + Send + Sync + 'static>;
pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

type Erased = Arc<dyn Any + Send + Sync>;
type SyncConstruct = Arc<dyn Fn(&Resolved<'_>) -> Result<Erased, BoxError> + Send + Sync>;
type AsyncConstruct = Arc<
    dyn Fn(&Resolved<'_>) -> Result<BoxFuture<'static, Result<Erased, BoxError>>, BoxError>
        + Send
        + Sync,
>;
type HookFn = Arc<dyn Fn(&Erased) -> BoxFuture<'static, Result<(), BoxError>> + Send + Sync>;

pub const DEFAULT_HOOK_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Dependency {
    id: TypeId,
    name: &'static str,
}

impl Dependency {
    pub fn of<T: ?Sized + 'static>() -> Self {
        Self {
            id: TypeId::of::<T>(),
            name: type_name::<T>(),
        }
    }

    pub fn type_id(&self) -> TypeId {
        self.id
    }

    pub fn type_name(&self) -> &'static str {
        self.name
    }
}

pub trait Injectable: Sized + Send + Sync + 'static {
    fn dependencies() -> Vec<Dependency>;
    fn construct(resolved: &Resolved<'_>) -> Result<Self, BoxError>;

    fn register_dependencies(builder: &mut GraphBuilder) {
        let _ = builder;
    }
}

pub trait Deps: Sized + Send + Sync + 'static {
    fn dependencies() -> Vec<Dependency>;
    fn fetch(resolved: &Resolved<'_>) -> Result<Self, DiError>;
}

impl Deps for () {
    fn dependencies() -> Vec<Dependency> {
        Vec::new()
    }

    fn fetch(_: &Resolved<'_>) -> Result<Self, DiError> {
        Ok(())
    }
}

macro_rules! tuple_deps {
    ($($name:ident),+) => {
        impl<$($name: ?Sized + Send + Sync + 'static),+> Deps for ($(Arc<$name>,)+) {
            fn dependencies() -> Vec<Dependency> {
                vec![$(Dependency::of::<$name>()),+]
            }

            fn fetch(resolved: &Resolved<'_>) -> Result<Self, DiError> {
                Ok(($(resolved.get::<$name>()?,)+))
            }
        }
    };
}

tuple_deps!(A);
tuple_deps!(A, B);
tuple_deps!(A, B, C);
tuple_deps!(A, B, C, D);
tuple_deps!(A, B, C, D, E);
tuple_deps!(A, B, C, D, E, F);
tuple_deps!(A, B, C, D, E, F, G);
tuple_deps!(A, B, C, D, E, F, G, H);

pub struct Resolved<'a> {
    instances: &'a HashMap<TypeId, Erased>,
    owner: &'static str,
    counters: &'a Counters,
}

impl Resolved<'_> {
    pub fn get<T: ?Sized + Send + Sync + 'static>(&self) -> Result<Arc<T>, DiError> {
        self.counters.resolutions.fetch_add(1, Ordering::Relaxed);
        let erased = self
            .instances
            .get(&TypeId::of::<T>())
            .ok_or(DiError::Undeclared {
                type_name: type_name::<T>(),
                required_by: self.owner,
            })?;
        downcast::<T>(erased)
    }

    pub fn owner(&self) -> &'static str {
        self.owner
    }
}

fn downcast<T: ?Sized + Send + Sync + 'static>(erased: &Erased) -> Result<Arc<T>, DiError> {
    erased
        .downcast_ref::<Arc<T>>()
        .map(Arc::clone)
        .ok_or(DiError::NotRegistered {
            type_name: type_name::<T>(),
        })
}

pub struct Factory<T> {
    make: Arc<dyn Fn() -> T + Send + Sync>,
}

impl<T> Clone for Factory<T> {
    fn clone(&self) -> Self {
        Self {
            make: Arc::clone(&self.make),
        }
    }
}

impl<T> fmt::Debug for Factory<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Factory")
            .field("creates", &type_name::<T>())
            .finish()
    }
}

impl<T> Factory<T> {
    pub fn new(make: impl Fn() -> T + Send + Sync + 'static) -> Self {
        Self {
            make: Arc::new(make),
        }
    }

    pub fn create(&self) -> T {
        (self.make)()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProviderKind {
    Injectable,
    Factory,
    AsyncFactory,
    Instance,
    Binding,
}

#[derive(Clone)]
enum Construct {
    Sync(SyncConstruct),
    Async(AsyncConstruct),
}

#[derive(Clone)]
struct Provider {
    id: TypeId,
    name: &'static str,
    kind: ProviderKind,
    dependencies: Vec<Dependency>,
    construct: Construct,
}

#[derive(Clone)]
struct Hook {
    target: TypeId,
    name: &'static str,
    run: HookFn,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HookPhase {
    Start,
    Stop,
}

impl fmt::Display for HookPhase {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Start => "start",
            Self::Stop => "stop",
        })
    }
}

#[derive(Debug)]
pub enum DiError {
    Missing {
        type_name: &'static str,
        chain: Vec<&'static str>,
    },
    Duplicate {
        type_name: &'static str,
        registrations: usize,
    },
    Cycle {
        path: Vec<&'static str>,
    },
    ProviderFailed {
        type_name: &'static str,
        chain: Vec<&'static str>,
        source: BoxError,
    },
    ProviderPanicked {
        type_name: &'static str,
        chain: Vec<&'static str>,
        message: String,
    },
    HookFailed {
        type_name: &'static str,
        phase: HookPhase,
        source: BoxError,
    },
    HookTimedOut {
        type_name: &'static str,
        phase: HookPhase,
        timeout: Duration,
    },
    HookPanicked {
        type_name: &'static str,
        phase: HookPhase,
        message: String,
    },
    Undeclared {
        type_name: &'static str,
        required_by: &'static str,
    },
    NotRegistered {
        type_name: &'static str,
    },
}

impl fmt::Display for DiError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let chain = |c: &[&str]| {
            if c.len() > 1 {
                format!(" (dependency chain: {})", c.join(" -> "))
            } else {
                String::new()
            }
        };
        match self {
            Self::Missing {
                type_name,
                chain: c,
            } => write!(
                f,
                "no provider registered for `{type_name}`{}; register it with provide!, a factory, an instance or bind!",
                chain(c)
            ),
            Self::Duplicate {
                type_name,
                registrations,
            } => write!(
                f,
                "`{type_name}` is registered {registrations} times; registrations are never overwritten, use `replace` in tests"
            ),
            Self::Cycle { path } => write!(f, "dependency cycle: {}", path.join(" -> ")),
            Self::ProviderFailed {
                type_name,
                chain: c,
                source,
            } => write!(f, "provider for `{type_name}` failed{}: {source}", chain(c)),
            Self::ProviderPanicked {
                type_name,
                chain: c,
                message,
            } => write!(
                f,
                "provider for `{type_name}` panicked{}: {message}",
                chain(c)
            ),
            Self::HookFailed {
                type_name,
                phase,
                source,
            } => write!(f, "{phase} hook of `{type_name}` failed: {source}"),
            Self::HookTimedOut {
                type_name,
                phase,
                timeout,
            } => write!(
                f,
                "{phase} hook of `{type_name}` timed out after {timeout:?}"
            ),
            Self::HookPanicked {
                type_name,
                phase,
                message,
            } => write!(f, "{phase} hook of `{type_name}` panicked: {message}"),
            Self::Undeclared {
                type_name,
                required_by,
            } => write!(
                f,
                "`{required_by}` resolved `{type_name}` without declaring it as a dependency"
            ),
            Self::NotRegistered { type_name } => {
                write!(f, "`{type_name}` is not part of this application graph")
            }
        }
    }
}

impl Error for DiError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::ProviderFailed { source, .. } | Self::HookFailed { source, .. } => {
                Some(source.as_ref())
            }
            _ => None,
        }
    }
}

#[derive(Clone)]
pub struct GraphBuilder {
    providers: Vec<Provider>,
    replacements: Vec<Provider>,
    autos: Vec<Provider>,
    start_hooks: Vec<Hook>,
    stop_hooks: Vec<Hook>,
    hook_timeout: Duration,
}

impl Default for GraphBuilder {
    fn default() -> Self {
        Self {
            providers: Vec::new(),
            replacements: Vec::new(),
            autos: Vec::new(),
            start_hooks: Vec::new(),
            stop_hooks: Vec::new(),
            hook_timeout: DEFAULT_HOOK_TIMEOUT,
        }
    }
}

impl fmt::Debug for GraphBuilder {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("GraphBuilder")
            .field(
                "providers",
                &self.providers.iter().map(|p| p.name).collect::<Vec<_>>(),
            )
            .field(
                "replacements",
                &self.replacements.iter().map(|p| p.name).collect::<Vec<_>>(),
            )
            .field(
                "autos",
                &self.autos.iter().map(|p| p.name).collect::<Vec<_>>(),
            )
            .field("start_hooks", &self.start_hooks.len())
            .field("stop_hooks", &self.stop_hooks.len())
            .finish()
    }
}

fn into_box<E: Into<BoxError>>(error: E) -> BoxError {
    error.into()
}

impl GraphBuilder {
    pub fn new() -> Self {
        Self::default()
    }

    fn push(&mut self, provider: Provider) -> &mut Self {
        self.providers.push(provider);
        self
    }

    fn injectable_provider<T: Injectable>() -> Provider {
        Provider {
            id: TypeId::of::<T>(),
            name: type_name::<T>(),
            kind: ProviderKind::Injectable,
            dependencies: T::dependencies(),
            construct: Construct::Sync(Arc::new(|resolved| {
                Ok(Arc::new(Arc::new(T::construct(resolved)?)) as Erased)
            })),
        }
    }

    pub fn provide<T: Injectable>(&mut self) -> &mut Self {
        self.push(Self::injectable_provider::<T>());
        T::register_dependencies(self);
        self
    }

    fn knows(&self, id: TypeId) -> bool {
        self.providers
            .iter()
            .chain(self.replacements.iter())
            .chain(self.autos.iter())
            .any(|p| p.id == id)
    }

    pub fn provide_auto<T: Injectable>(&mut self) -> &mut Self {
        if !self.knows(TypeId::of::<T>()) {
            self.autos.push(Self::injectable_provider::<T>());
            T::register_dependencies(self);
        }
        self
    }

    pub fn auto_with<T: ?Sized + 'static>(
        &mut self,
        register: impl FnOnce(&mut GraphBuilder),
    ) -> &mut Self {
        if self.knows(TypeId::of::<T>()) {
            return self;
        }
        let mut scratch = GraphBuilder::new();
        register(&mut scratch);
        for provider in scratch.providers.into_iter().chain(scratch.autos) {
            if !self.knows(provider.id) {
                self.autos.push(provider);
            }
        }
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
        self.factory_arc::<T, D, E>(move |deps| factory(deps).map(Arc::new))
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
        self.push(Provider {
            id: TypeId::of::<T>(),
            name: type_name::<T>(),
            kind: ProviderKind::Factory,
            dependencies: D::dependencies(),
            construct: Construct::Sync(Arc::new(move |resolved| {
                let deps = D::fetch(resolved)?;
                let instance = factory(deps).map_err(into_box)?;
                Ok(Arc::new(instance) as Erased)
            })),
        })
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
        self.async_factory_arc::<T, D, E, _>(move |deps| {
            let future = factory(deps);
            async move { future.await.map(Arc::new) }
        })
    }

    pub fn async_factory_arc<T, D, E, Fut>(
        &mut self,
        factory: impl Fn(D) -> Fut + Send + Sync + 'static,
    ) -> &mut Self
    where
        T: ?Sized + Send + Sync + 'static,
        D: Deps,
        E: Into<BoxError>,
        Fut: Future<Output = Result<Arc<T>, E>> + Send + 'static,
    {
        self.push(Provider {
            id: TypeId::of::<T>(),
            name: type_name::<T>(),
            kind: ProviderKind::AsyncFactory,
            dependencies: D::dependencies(),
            construct: Construct::Async(Arc::new(move |resolved| {
                let deps = D::fetch(resolved)?;
                let future = factory(deps);
                Ok(Box::pin(async move {
                    let instance = future.await.map_err(into_box)?;
                    Ok(Arc::new(instance) as Erased)
                }) as BoxFuture<'static, _>)
            })),
        })
    }

    pub fn instance<T: ?Sized + Send + Sync + 'static>(&mut self, instance: Arc<T>) -> &mut Self {
        self.push(Provider {
            id: TypeId::of::<T>(),
            name: type_name::<T>(),
            kind: ProviderKind::Instance,
            dependencies: Vec::new(),
            construct: Construct::Sync(Arc::new(move |_| {
                Ok(Arc::new(Arc::clone(&instance)) as Erased)
            })),
        })
    }

    pub fn bind<T, I>(&mut self, convert: fn(Arc<I>) -> Arc<T>) -> &mut Self
    where
        T: ?Sized + Send + Sync + 'static,
        I: ?Sized + Send + Sync + 'static,
    {
        self.push(Provider {
            id: TypeId::of::<T>(),
            name: type_name::<T>(),
            kind: ProviderKind::Binding,
            dependencies: vec![Dependency::of::<I>()],
            construct: Construct::Sync(Arc::new(move |resolved| {
                Ok(Arc::new(convert(resolved.get::<I>()?)) as Erased)
            })),
        })
    }

    pub fn factory_of<T, D>(&mut self, make: impl Fn(&D) -> T + Send + Sync + 'static) -> &mut Self
    where
        T: 'static,
        D: Deps,
    {
        let make = Arc::new(make);
        self.factory::<Factory<T>, D, DiError>(move |deps| {
            let make = Arc::clone(&make);
            Ok(Factory::new(move || make(&deps)))
        })
    }

    pub fn replace(&mut self, register: impl FnOnce(&mut GraphBuilder)) -> &mut Self {
        let mut scratch = GraphBuilder::new();
        register(&mut scratch);
        self.replacements.extend(scratch.providers);
        self.start_hooks.extend(scratch.start_hooks);
        self.stop_hooks.extend(scratch.stop_hooks);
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
        let hook = make_hook::<T, E, Fut>(hook);
        self.start_hooks.push(hook);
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
        let hook = make_hook::<T, E, Fut>(hook);
        self.stop_hooks.push(hook);
        self
    }

    pub fn hook_timeout(&mut self, timeout: Duration) -> &mut Self {
        self.hook_timeout = timeout;
        self
    }

    pub fn contains<T: ?Sized + 'static>(&self) -> bool {
        let id = TypeId::of::<T>();
        self.providers
            .iter()
            .chain(self.replacements.iter())
            .any(|p| p.id == id)
    }

    pub fn is_required<T: ?Sized + 'static>(&self) -> bool {
        let id = TypeId::of::<T>();
        self.providers
            .iter()
            .chain(self.replacements.iter())
            .any(|p| p.dependencies.iter().any(|d| d.id == id))
    }

    pub fn registrations(&self) -> Vec<(&'static str, ProviderKind)> {
        self.providers
            .iter()
            .chain(self.replacements.iter())
            .map(|p| (p.name, p.kind))
            .collect()
    }

    pub fn validate(&self) -> Result<Vec<&'static str>, DiError> {
        let plan = self.plan()?;
        Ok(plan.order.iter().map(|&i| plan.providers[i].name).collect())
    }

    fn plan(&self) -> Result<Plan, DiError> {
        let mut providers: Vec<Provider> = Vec::new();
        let mut counts: HashMap<TypeId, usize> = HashMap::new();
        for provider in &self.providers {
            *counts.entry(provider.id).or_default() += 1;
        }
        let mut sorted_dupes: Vec<&Provider> = self
            .providers
            .iter()
            .filter(|p| counts[&p.id] > 1)
            .collect();
        sorted_dupes.sort_by_key(|p| p.name);
        let replaced: HashSet<TypeId> = self.replacements.iter().map(|p| p.id).collect();
        if let Some(dupe) = sorted_dupes.iter().find(|p| !replaced.contains(&p.id)) {
            return Err(DiError::Duplicate {
                type_name: dupe.name,
                registrations: counts[&dupe.id],
            });
        }
        let mut index: HashMap<TypeId, usize> = HashMap::new();
        for provider in self.providers.iter().filter(|p| !replaced.contains(&p.id)) {
            index.insert(provider.id, providers.len());
            providers.push(provider.clone());
        }
        for provider in &self.replacements {
            match index.get(&provider.id) {
                Some(&i) => providers[i] = provider.clone(),
                None => {
                    index.insert(provider.id, providers.len());
                    providers.push(provider.clone());
                }
            }
        }
        for provider in &self.autos {
            if !index.contains_key(&provider.id) {
                index.insert(provider.id, providers.len());
                providers.push(provider.clone());
            }
        }

        let mut state = vec![Visit::New; providers.len()];
        let mut order = Vec::with_capacity(providers.len());
        let mut via: Vec<Vec<&'static str>> = vec![Vec::new(); providers.len()];
        for root in 0..providers.len() {
            if state[root] == Visit::New {
                let mut stack = Vec::new();
                visit(
                    root, &providers, &index, &mut state, &mut order, &mut via, &mut stack,
                )?;
            }
        }
        Ok(Plan {
            providers,
            order,
            via,
        })
    }

    pub async fn build(&self) -> Result<Graph, DiError> {
        let plan = self.plan()?;
        let counters = Arc::new(Counters::default());
        let mut instances: HashMap<TypeId, Erased> = HashMap::new();
        let mut ordered: Vec<Slot> = Vec::with_capacity(plan.order.len());
        for &i in &plan.order {
            let provider = &plan.providers[i];
            let outcome = {
                let resolved = Resolved {
                    instances: &instances,
                    owner: provider.name,
                    counters: &counters,
                };
                run_provider(provider, &resolved).await
            };
            let chain = || {
                let mut chain = plan.via[i].clone();
                chain.push(provider.name);
                chain
            };
            let instance = match outcome {
                Ok(instance) => instance,
                Err(failure) => {
                    let error = match failure {
                        Failure::Error(source) => match source.downcast::<DiError>() {
                            Ok(di) => *di,
                            Err(source) => DiError::ProviderFailed {
                                type_name: provider.name,
                                chain: chain(),
                                source,
                            },
                        },
                        Failure::Panic(message) => DiError::ProviderPanicked {
                            type_name: provider.name,
                            chain: chain(),
                            message,
                        },
                    };
                    let partial = self.assemble(instances, ordered, counters);
                    let _ = partial.shutdown().await;
                    return Err(error);
                }
            };
            counters.constructions.fetch_add(1, Ordering::Relaxed);
            instances.insert(provider.id, Arc::clone(&instance));
            ordered.push(Slot {
                id: provider.id,
                name: provider.name,
                instance,
            });
        }

        let graph = self.assemble(instances, ordered, counters);
        let position = positions(&graph.ordered);
        let mut start = Vec::new();
        for hook in &self.start_hooks {
            if let Some(&p) = position.get(&hook.target) {
                start.push((p, hook.clone()));
            }
        }
        start.sort_by_key(|(p, _)| *p);
        let mut pending: HashMap<usize, usize> = HashMap::new();
        for (p, _) in &start {
            *pending.entry(*p).or_default() += 1;
        }
        for (p, hook) in start {
            let instance = Arc::clone(&graph.ordered[p].instance);
            if let Err(error) =
                run_hook(&hook, &instance, HookPhase::Start, graph.hook_timeout).await
            {
                let mut graph = graph;
                graph.stop_where(|q| !pending.contains_key(&q)).await;
                return Err(error);
            }
            if let Some(left) = pending.get_mut(&p) {
                *left -= 1;
                if *left == 0 {
                    pending.remove(&p);
                }
            }
        }
        Ok(graph)
    }

    fn assemble(
        &self,
        instances: HashMap<TypeId, Erased>,
        ordered: Vec<Slot>,
        counters: Arc<Counters>,
    ) -> Graph {
        let position = positions(&ordered);
        let mut stop = Vec::new();
        for hook in &self.stop_hooks {
            if let Some(&p) = position.get(&hook.target) {
                stop.push((p, hook.clone()));
            }
        }
        stop.sort_by_key(|(p, _)| *p);
        Graph {
            instances,
            ordered,
            stop_hooks: stop,
            counters,
            hook_timeout: self.hook_timeout,
        }
    }
}

fn positions(ordered: &[Slot]) -> HashMap<TypeId, usize> {
    ordered.iter().enumerate().map(|(i, s)| (s.id, i)).collect()
}

fn make_hook<T, E, Fut>(hook: impl Fn(Arc<T>) -> Fut + Send + Sync + 'static) -> Hook
where
    T: ?Sized + Send + Sync + 'static,
    E: Into<BoxError>,
    Fut: Future<Output = Result<(), E>> + Send + 'static,
{
    Hook {
        target: TypeId::of::<T>(),
        name: type_name::<T>(),
        run: Arc::new(move |erased| match downcast::<T>(erased) {
            Ok(instance) => {
                let future = hook(instance);
                Box::pin(async move { future.await.map_err(into_box) })
            }
            Err(error) => Box::pin(async move { Err(Box::new(error) as BoxError) }),
        }),
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Visit {
    New,
    Active,
    Done,
}

struct Plan {
    providers: Vec<Provider>,
    order: Vec<usize>,
    via: Vec<Vec<&'static str>>,
}

fn visit(
    node: usize,
    providers: &[Provider],
    index: &HashMap<TypeId, usize>,
    state: &mut [Visit],
    order: &mut Vec<usize>,
    via: &mut [Vec<&'static str>],
    stack: &mut Vec<usize>,
) -> Result<(), DiError> {
    state[node] = Visit::Active;
    via[node] = stack.iter().map(|&i| providers[i].name).collect();
    stack.push(node);
    for dependency in &providers[node].dependencies {
        let Some(&next) = index.get(&dependency.id) else {
            let mut chain: Vec<_> = stack.iter().map(|&i| providers[i].name).collect();
            chain.push(dependency.name);
            return Err(DiError::Missing {
                type_name: dependency.name,
                chain,
            });
        };
        match state[next] {
            Visit::Done => {}
            Visit::Active => {
                let start = stack.iter().position(|&i| i == next).unwrap_or(0);
                let mut path: Vec<_> = stack[start..].iter().map(|&i| providers[i].name).collect();
                path.push(providers[next].name);
                return Err(DiError::Cycle { path });
            }
            Visit::New => visit(next, providers, index, state, order, via, stack)?,
        }
    }
    stack.pop();
    state[node] = Visit::Done;
    order.push(node);
    Ok(())
}

enum Failure {
    Error(BoxError),
    Panic(String),
}

fn panic_message(panic: &(dyn Any + Send)) -> String {
    panic
        .downcast_ref::<&str>()
        .map(|s| (*s).to_owned())
        .or_else(|| panic.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "non-string panic payload".to_owned())
}

async fn run_provider(provider: &Provider, resolved: &Resolved<'_>) -> Result<Erased, Failure> {
    match &provider.construct {
        Construct::Sync(construct) => {
            match catch_unwind(AssertUnwindSafe(|| construct(resolved))) {
                Ok(result) => result.map_err(Failure::Error),
                Err(panic) => Err(Failure::Panic(panic_message(panic.as_ref()))),
            }
        }
        Construct::Async(construct) => {
            let future = match catch_unwind(AssertUnwindSafe(|| construct(resolved))) {
                Ok(Ok(future)) => future,
                Ok(Err(error)) => return Err(Failure::Error(error)),
                Err(panic) => return Err(Failure::Panic(panic_message(panic.as_ref()))),
            };
            match (CatchUnwind { inner: future }).await {
                Ok(result) => result.map_err(Failure::Error),
                Err(message) => Err(Failure::Panic(message)),
            }
        }
    }
}

struct CatchUnwind<F> {
    inner: F,
}

impl<T, F: Future<Output = T> + Unpin> Future for CatchUnwind<F> {
    type Output = Result<T, String>;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let inner = &mut self.inner;
        match catch_unwind(AssertUnwindSafe(|| Pin::new(&mut *inner).poll(cx))) {
            Ok(Poll::Ready(value)) => Poll::Ready(Ok(value)),
            Ok(Poll::Pending) => Poll::Pending,
            Err(panic) => Poll::Ready(Err(panic_message(panic.as_ref()))),
        }
    }
}

async fn run_hook(
    hook: &Hook,
    instance: &Erased,
    phase: HookPhase,
    timeout: Duration,
) -> Result<(), DiError> {
    let future = match catch_unwind(AssertUnwindSafe(|| (hook.run)(instance))) {
        Ok(future) => future,
        Err(panic) => {
            return Err(DiError::HookPanicked {
                type_name: hook.name,
                phase,
                message: panic_message(panic.as_ref()),
            });
        }
    };
    match tokio::time::timeout(timeout, CatchUnwind { inner: future }).await {
        Ok(Ok(Ok(()))) => Ok(()),
        Ok(Ok(Err(source))) => Err(DiError::HookFailed {
            type_name: hook.name,
            phase,
            source,
        }),
        Ok(Err(message)) => Err(DiError::HookPanicked {
            type_name: hook.name,
            phase,
            message,
        }),
        Err(_) => Err(DiError::HookTimedOut {
            type_name: hook.name,
            phase,
            timeout,
        }),
    }
}

struct Slot {
    id: TypeId,
    name: &'static str,
    instance: Erased,
}

#[derive(Debug, Default)]
struct Counters {
    constructions: AtomicU64,
    resolutions: AtomicU64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct GraphStats {
    pub constructions: u64,
    pub resolutions: u64,
}

pub struct Graph {
    instances: HashMap<TypeId, Erased>,
    ordered: Vec<Slot>,
    stop_hooks: Vec<(usize, Hook)>,
    counters: Arc<Counters>,
    hook_timeout: Duration,
}

impl fmt::Debug for Graph {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Graph")
            .field("order", &self.construction_order())
            .field("stats", &self.stats())
            .finish()
    }
}

impl Graph {
    pub fn get<T: ?Sized + Send + Sync + 'static>(&self) -> Result<Arc<T>, DiError> {
        self.counters.resolutions.fetch_add(1, Ordering::Relaxed);
        let erased = self
            .instances
            .get(&TypeId::of::<T>())
            .ok_or(DiError::NotRegistered {
                type_name: type_name::<T>(),
            })?;
        downcast::<T>(erased)
    }

    pub fn contains<T: ?Sized + 'static>(&self) -> bool {
        self.instances.contains_key(&TypeId::of::<T>())
    }

    pub fn stats(&self) -> GraphStats {
        GraphStats {
            constructions: self.counters.constructions.load(Ordering::Relaxed),
            resolutions: self.counters.resolutions.load(Ordering::Relaxed),
        }
    }

    pub fn construction_order(&self) -> Vec<&'static str> {
        self.ordered.iter().map(|s| s.name).collect()
    }

    async fn stop_where(&mut self, include: impl Fn(usize) -> bool) -> Vec<DiError> {
        let mut errors = Vec::new();
        let hooks: Vec<(usize, Hook)> = self
            .stop_hooks
            .iter()
            .filter(|(p, _)| include(*p))
            .cloned()
            .collect();
        for (p, hook) in hooks.into_iter().rev() {
            let instance = Arc::clone(&self.ordered[p].instance);
            if let Err(error) = run_hook(&hook, &instance, HookPhase::Stop, self.hook_timeout).await
            {
                errors.push(error);
            }
        }
        errors
    }

    pub async fn shutdown(mut self) -> Vec<DiError> {
        self.stop_where(|_| true).await
    }
}

impl Drop for Graph {
    fn drop(&mut self) {
        self.instances.clear();
        while let Some(slot) = self.ordered.pop() {
            drop(slot);
        }
    }
}

#[macro_export]
macro_rules! provide {
    ($target:expr, $($service:ty),+ $(,)?) => {{
        $( $target.provide::<$service>(); )+
    }};
}

#[macro_export]
macro_rules! bind {
    ($target:expr, $abstraction:ty => $implementation:ty) => {{
        $target.bind::<$abstraction, $implementation>(
            |instance: ::std::sync::Arc<$implementation>| -> ::std::sync::Arc<$abstraction> {
                instance
            },
        );
    }};
}

pub use crate::{bind, provide};

#[cfg(feature = "config")]
mod wire;
#[cfg(feature = "config")]
pub use wire::{Wired, wire, wire_with};

#[doc(hidden)]
pub mod __auto {
    use super::{GraphBuilder, Injectable};
    use std::marker::PhantomData;

    pub struct Probe<T: ?Sized>(PhantomData<fn() -> Box<T>>);

    impl<T: ?Sized> Probe<T> {
        pub const fn new() -> Self {
            Self(PhantomData)
        }
    }

    pub trait ViaInjectable {
        fn register(&self, builder: &mut GraphBuilder);
    }

    impl<T: Injectable> ViaInjectable for &&Probe<T> {
        fn register(&self, builder: &mut GraphBuilder) {
            builder.provide_auto::<T>();
        }
    }

    pub trait ViaKnown {
        fn register(&self, builder: &mut GraphBuilder);
    }

    impl ViaKnown for &Probe<dyn crate::cache::Cache> {
        fn register(&self, builder: &mut GraphBuilder) {
            builder.auto_with::<dyn crate::cache::Cache>(|b| {
                b.use_memory_cache();
            });
        }
    }

    impl ViaKnown for &Probe<dyn crate::bus::MessageBus> {
        fn register(&self, builder: &mut GraphBuilder) {
            builder.auto_with::<dyn crate::bus::MessageBus>(|b| {
                b.use_memory_bus();
            });
        }
    }

    #[cfg(feature = "config")]
    impl<T> ViaKnown for &Probe<crate::config::Config<T>>
    where
        T: serde::de::DeserializeOwned + Send + Sync + 'static,
    {
        fn register(&self, builder: &mut GraphBuilder) {
            builder.auto_config_root::<T>();
        }
    }

    #[cfg(all(feature = "db", feature = "config"))]
    impl ViaKnown for &Probe<dx::Db> {
        fn register(&self, builder: &mut GraphBuilder) {
            builder.auto_with::<dx::Db>(|b| {
                b.use_db_from_config("db");
            });
        }
    }

    pub trait ViaNothing {
        fn register(&self, builder: &mut GraphBuilder);
    }

    impl<T: ?Sized> ViaNothing for Probe<T> {
        fn register(&self, _: &mut GraphBuilder) {}
    }
}
