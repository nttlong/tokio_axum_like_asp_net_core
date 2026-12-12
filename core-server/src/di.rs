//! Dependency injection: one root [`Container`] per application, one [`Scope`] per request.
//!
//! | Lifetime | Instances |
//! |---|---|
//! | [`Lifetime::Singleton`] | One per container; created once even under concurrent resolution. |
//! | [`Lifetime::Scoped`] | One per request scope; different requests get different instances. |
//! | [`Lifetime::Transient`] | A new instance on every resolution. |
//!
//! Services are stored and handed out as `Arc<T>`, where `T` may be a concrete type or a
//! trait object (`dyn Trait`). Registering the same type again replaces the earlier
//! registration, which is how tests substitute mocks.
//!
//! **Errors instead of panics or deadlocks.** Missing registrations, dependency cycles, scoped
//! services requested outside a scope (including from a singleton factory), failing factories
//! and panicking factories all return a [`DiError`]. Singleton initialization is serialized by
//! one container-wide lock that is held only while singleton *factories* run (never across an
//! `.await`, never while business logic runs), so a cycle can never deadlock across threads; a
//! cycle on one thread is detected from the resolution stack before any lock is taken.
//!
//! **Lifetimes.** A request scope (and the scoped instances it caches) is dropped when the
//! request finishes, fails, or is cancelled. An `Arc` that escapes the request (stored in a
//! singleton, moved into a spawned task, ...) keeps that instance alive until its last owner
//! drops it; the framework cannot and does not shorten that.

use axum::extract::FromRequestParts;
use http::request::Parts;
use std::any::{Any, TypeId, type_name};
use std::cell::RefCell;
use std::collections::HashMap;
use std::fmt;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

/// Error type factories return. Any `std::error::Error` converts into it with `?`.
pub type FactoryError = Box<dyn std::error::Error + Send + Sync + 'static>;

type Erased = Arc<dyn Any + Send + Sync>;
type ErasedFactory = Arc<dyn Fn(&Resolver<'_>) -> Result<Erased, FactoryError> + Send + Sync>;

/// How long a resolved instance lives.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lifetime {
    /// One instance per root container.
    Singleton,
    /// One instance per request scope.
    Scoped,
    /// A new instance per resolution.
    Transient,
}

/// Dependency-injection failure.
#[derive(Debug)]
pub enum DiError {
    /// No registration exists for the requested type.
    Missing {
        /// Requested type.
        type_name: &'static str,
        /// Service whose factory asked for it, if any.
        required_by: Option<&'static str>,
    },
    /// The dependency graph contains a cycle. `path` lists it, ending with the repeated type.
    Cycle {
        /// Resolution path.
        path: Vec<&'static str>,
    },
    /// A scoped service was requested where no request scope exists: from the root container,
    /// or from a singleton's factory (a singleton cannot capture a request-scoped service).
    ScopeRequired {
        /// Requested scoped type.
        type_name: &'static str,
        /// Service whose factory asked for it, if any.
        required_by: Option<&'static str>,
    },
    /// A factory returned an error.
    Factory {
        /// Type the factory builds.
        type_name: &'static str,
        /// The factory's error.
        source: FactoryError,
    },
    /// A factory panicked. The panic is caught and reported instead of unwinding into the request.
    FactoryPanicked {
        /// Type the factory builds.
        type_name: &'static str,
        /// Panic message, if it was a string.
        message: String,
    },
}

impl fmt::Display for DiError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let by = |r: &Option<&str>| {
            r.map(|r| format!(" (required by `{r}`)"))
                .unwrap_or_default()
        };
        match self {
            Self::Missing {
                type_name,
                required_by,
            } => {
                write!(f, "no registration for `{type_name}`{}", by(required_by))
            }
            Self::Cycle { path } => write!(f, "dependency cycle: {}", path.join(" -> ")),
            Self::ScopeRequired {
                type_name,
                required_by,
            } => write!(
                f,
                "scoped service `{type_name}` cannot be resolved outside a request scope{}",
                by(required_by)
            ),
            Self::Factory { type_name, source } => {
                write!(f, "factory for `{type_name}` failed: {source}")
            }
            Self::FactoryPanicked { type_name, message } => {
                write!(f, "factory for `{type_name}` panicked: {message}")
            }
        }
    }
}

impl std::error::Error for DiError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Factory { source, .. } => Some(source.as_ref()),
            _ => None,
        }
    }
}

#[derive(Clone)]
struct Registration {
    type_name: &'static str,
    lifetime: Lifetime,
    factory: ErasedFactory,
}

/// Registration builder. Convert into a [`Container`] with [`Injector::build`]
/// (the [`Server`](crate::Server) does this when it builds the router).
#[derive(Clone, Default)]
pub struct Injector {
    registrations: HashMap<TypeId, Registration>,
}

impl fmt::Debug for Injector {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut names: Vec<_> = self
            .registrations
            .values()
            .map(|r| (r.type_name, r.lifetime))
            .collect();
        names.sort_unstable_by_key(|(name, _)| *name);
        f.debug_struct("Injector")
            .field("registrations", &names)
            .finish()
    }
}

macro_rules! simple_registration {
    ($(#[$doc:meta])* $name:ident, $factory_name:ident) => {
        $(#[$doc])*
        pub fn $name<T: Send + Sync + 'static>(
            &mut self,
            factory: impl Fn() -> T + Send + Sync + 'static,
        ) -> &mut Self {
            self.$factory_name::<T>(move |_| Ok(Arc::new(factory())))
        }
    };
}

macro_rules! factory_registration {
    ($(#[$doc:meta])* $name:ident, $lifetime:expr) => {
        $(#[$doc])*
        ///
        /// The factory receives a [`Resolver`] for constructor injection and may fail; use it
        /// for trait objects: `add_…_factory::<dyn Trait>(|r| Ok(Arc::new(Impl::new(r.get()?))))`.
        pub fn $name<T: ?Sized + Send + Sync + 'static>(
            &mut self,
            factory: impl Fn(&Resolver<'_>) -> Result<Arc<T>, FactoryError> + Send + Sync + 'static,
        ) -> &mut Self {
            self.register::<T>($lifetime, factory)
        }
    };
}

impl Injector {
    /// An empty injector.
    pub fn new() -> Self {
        Self::default()
    }

    simple_registration!(
        /// Registers a singleton built by a zero-argument factory.
        add_singleton,
        add_singleton_factory
    );
    simple_registration!(
        /// Registers a request-scoped service built by a zero-argument factory.
        add_scoped,
        add_scoped_factory
    );
    simple_registration!(
        /// Registers a transient service built by a zero-argument factory.
        add_transient,
        add_transient_factory
    );
    factory_registration!(
        /// Registers a singleton built by a factory with access to other services.
        add_singleton_factory,
        Lifetime::Singleton
    );
    factory_registration!(
        /// Registers a request-scoped service built by a factory with access to other services.
        add_scoped_factory,
        Lifetime::Scoped
    );
    factory_registration!(
        /// Registers a transient service built by a factory with access to other services.
        add_transient_factory,
        Lifetime::Transient
    );

    /// Registers an existing instance as a singleton (handy for tests and pre-built clients).
    pub fn add_instance<T: ?Sized + Send + Sync + 'static>(
        &mut self,
        instance: Arc<T>,
    ) -> &mut Self {
        self.register::<T>(Lifetime::Singleton, move |_| Ok(Arc::clone(&instance)))
    }

    /// `true` if `T` is registered.
    pub fn contains<T: ?Sized + 'static>(&self) -> bool {
        self.registrations.contains_key(&TypeId::of::<T>())
    }

    /// The lifetime `T` is registered with.
    pub fn lifetime_of<T: ?Sized + 'static>(&self) -> Option<Lifetime> {
        self.registrations
            .get(&TypeId::of::<T>())
            .map(|r| r.lifetime)
    }

    fn register<T: ?Sized + Send + Sync + 'static>(
        &mut self,
        lifetime: Lifetime,
        factory: impl Fn(&Resolver<'_>) -> Result<Arc<T>, FactoryError> + Send + Sync + 'static,
    ) -> &mut Self {
        let factory: ErasedFactory = Arc::new(move |resolver| {
            let instance: Arc<T> = factory(resolver)?;
            Ok(Arc::new(instance) as Erased)
        });
        self.registrations.insert(
            TypeId::of::<T>(),
            Registration {
                type_name: type_name::<T>(),
                lifetime,
                factory,
            },
        );
        self
    }

    /// Freezes the registrations into a root container.
    pub fn build(self) -> Container {
        let entries = self
            .registrations
            .into_iter()
            .map(|(id, registration)| {
                (
                    id,
                    Entry {
                        registration,
                        singleton: OnceLock::new(),
                    },
                )
            })
            .collect();
        Container {
            inner: Arc::new(ContainerInner {
                entries,
                singleton_init: Mutex::new(()),
            }),
        }
    }
}

struct Entry {
    registration: Registration,
    singleton: OnceLock<Erased>,
}

struct ContainerInner {
    entries: HashMap<TypeId, Entry>,
    singleton_init: Mutex<()>,
}

/// The application's root container. Cheap to clone (shared).
#[derive(Clone)]
pub struct Container {
    inner: Arc<ContainerInner>,
}

impl fmt::Debug for Container {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Container")
            .field("registrations", &self.inner.entries.len())
            .finish()
    }
}

impl Container {
    /// Resolves `T` from the root (singletons and transients; scoped services need a [`Scope`]).
    pub fn resolve<T: ?Sized + Send + Sync + 'static>(&self) -> Result<Arc<T>, DiError> {
        let state = RefCell::new(ResolveState::default());
        Resolver {
            container: &self.inner,
            scope: None,
            state: &state,
        }
        .get::<T>()
    }

    /// Opens a new request scope.
    pub fn create_scope(&self) -> Scope {
        Scope {
            container: self.clone(),
            instances: Mutex::new(HashMap::new()),
        }
    }

    /// Instantiates every singleton now, reporting the first failure. The server calls this when
    /// building the router, so misconfiguration surfaces at startup rather than on a request.
    pub fn initialize_singletons(&self) -> Result<(), DiError> {
        let mut singletons: Vec<_> = self
            .inner
            .entries
            .iter()
            .filter(|(_, e)| e.registration.lifetime == Lifetime::Singleton)
            .map(|(id, e)| (*id, e.registration.type_name))
            .collect();
        singletons.sort_unstable_by_key(|(_, name)| *name);
        for (id, name) in singletons {
            let state = RefCell::new(ResolveState::default());
            Resolver {
                container: &self.inner,
                scope: None,
                state: &state,
            }
            .resolve_erased(id, name)?;
        }
        Ok(())
    }
}

/// One request's scope: caches scoped instances until it is dropped.
pub struct Scope {
    container: Container,
    instances: Mutex<HashMap<TypeId, Erased>>,
}

impl fmt::Debug for Scope {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Scope")
            .field("cached", &self.cached_count())
            .finish()
    }
}

impl Scope {
    /// Resolves `T` within this scope.
    pub fn resolve<T: ?Sized + Send + Sync + 'static>(&self) -> Result<Arc<T>, DiError> {
        let state = RefCell::new(ResolveState::default());
        Resolver {
            container: &self.container.inner,
            scope: Some(self),
            state: &state,
        }
        .get::<T>()
    }

    /// Number of scoped instances created in this scope so far.
    pub fn cached_count(&self) -> usize {
        self.lock().len()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<TypeId, Erased>> {
        // The map is only read or inserted into under the lock, so it is consistent even if a
        // thread panicked while holding it.
        self.instances
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }
}

#[derive(Default)]
struct ResolveState {
    stack: Vec<(TypeId, &'static str)>,
    holds_singleton_lock: bool,
}

/// Passed to factories for constructor injection: `resolver.get::<Dependency>()?`.
pub struct Resolver<'a> {
    container: &'a ContainerInner,
    scope: Option<&'a Scope>,
    state: &'a RefCell<ResolveState>,
}

impl Resolver<'_> {
    /// Resolves a dependency with the same rules as the caller's context.
    pub fn get<T: ?Sized + Send + Sync + 'static>(&self) -> Result<Arc<T>, DiError> {
        let erased = self.resolve_erased(TypeId::of::<T>(), type_name::<T>())?;
        match erased.downcast_ref::<Arc<T>>() {
            Some(instance) => Ok(Arc::clone(instance)),
            // Registrations are keyed by `TypeId::of::<T>()` and always store an `Arc<T>`.
            None => Err(DiError::Factory {
                type_name: type_name::<T>(),
                source: "registered instance has an unexpected type".into(),
            }),
        }
    }

    fn current(&self) -> Option<&'static str> {
        self.state.borrow().stack.last().map(|(_, name)| *name)
    }

    fn resolve_erased(&self, id: TypeId, name: &'static str) -> Result<Erased, DiError> {
        let Some(entry) = self.container.entries.get(&id) else {
            return Err(DiError::Missing {
                type_name: name,
                required_by: self.current(),
            });
        };
        {
            let state = self.state.borrow();
            if state.stack.iter().any(|(seen, _)| *seen == id) {
                let mut path: Vec<_> = state.stack.iter().map(|(_, n)| *n).collect();
                path.push(name);
                return Err(DiError::Cycle { path });
            }
        }
        match entry.registration.lifetime {
            Lifetime::Transient => self.run_factory(entry, id, self.scope),
            Lifetime::Scoped => {
                let Some(scope) = self.scope else {
                    return Err(DiError::ScopeRequired {
                        type_name: name,
                        required_by: self.current(),
                    });
                };
                if let Some(existing) = scope.lock().get(&id) {
                    return Ok(Arc::clone(existing));
                }
                // The scope lock is not held while the factory runs: the factory may resolve
                // other scoped services. Requests resolve sequentially, so the first insert wins.
                let created = self.run_factory(entry, id, Some(scope))?;
                Ok(Arc::clone(scope.lock().entry(id).or_insert(created)))
            }
            Lifetime::Singleton => {
                if let Some(existing) = entry.singleton.get() {
                    return Ok(Arc::clone(existing));
                }
                if self.state.borrow().holds_singleton_lock {
                    return self.create_singleton(entry, id);
                }
                let _guard = self
                    .container
                    .singleton_init
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner);
                if let Some(existing) = entry.singleton.get() {
                    return Ok(Arc::clone(existing));
                }
                self.state.borrow_mut().holds_singleton_lock = true;
                let result = self.create_singleton(entry, id);
                self.state.borrow_mut().holds_singleton_lock = false;
                result
            }
        }
    }

    fn create_singleton(&self, entry: &Entry, id: TypeId) -> Result<Erased, DiError> {
        // Singleton factories never see the request scope: a singleton must not capture a
        // request-scoped service.
        let created = self.run_factory(entry, id, None)?;
        Ok(Arc::clone(entry.singleton.get_or_init(|| created)))
    }

    fn run_factory(
        &self,
        entry: &Entry,
        id: TypeId,
        scope: Option<&Scope>,
    ) -> Result<Erased, DiError> {
        let name = entry.registration.type_name;
        self.state.borrow_mut().stack.push((id, name));
        let child = Resolver {
            container: self.container,
            scope,
            state: self.state,
        };
        let outcome = catch_unwind(AssertUnwindSafe(|| (entry.registration.factory)(&child)));
        self.state.borrow_mut().stack.pop();
        match outcome {
            Ok(Ok(instance)) => Ok(instance),
            Ok(Err(error)) => match error.downcast::<DiError>() {
                // A nested resolution failure keeps its precise kind (missing, cycle, ...).
                Ok(nested) => Err(*nested),
                Err(source) => Err(DiError::Factory {
                    type_name: name,
                    source,
                }),
            },
            Err(panic) => {
                let message = panic
                    .downcast_ref::<&str>()
                    .map(|s| (*s).to_owned())
                    .or_else(|| panic.downcast_ref::<String>().cloned())
                    .unwrap_or_else(|| "non-string panic payload".to_owned());
                Err(DiError::FactoryPanicked {
                    type_name: name,
                    message,
                })
            }
        }
    }
}

/// The current request's [`Scope`], inserted by the server pipeline for every request.
/// Handlers declared with `#[route]` use it implicitly; middleware can extract it too.
#[derive(Clone, Debug)]
pub struct RequestScope(Arc<Scope>);

impl RequestScope {
    /// Wraps a scope (used by the server pipeline).
    pub fn new(scope: Scope) -> Self {
        Self(Arc::new(scope))
    }

    /// Resolves `T` within the request scope.
    pub fn resolve<T: ?Sized + Send + Sync + 'static>(&self) -> Result<Arc<T>, DiError> {
        self.0.resolve::<T>()
    }

    /// The underlying scope.
    pub fn scope(&self) -> &Scope {
        &self.0
    }
}

impl<S: Send + Sync> FromRequestParts<S> for RequestScope {
    type Rejection = crate::AppError;

    async fn from_request_parts(parts: &mut Parts, _state: &S) -> Result<Self, Self::Rejection> {
        parts
            .extensions
            .get::<RequestScope>()
            .cloned()
            .ok_or_else(|| {
                crate::AppError::internal(
                    "no request scope: the router was not built by framework_core::Server",
                )
            })
    }
}
