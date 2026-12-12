//! Dependency-injection lifecycle and failure tests (AC09, AC10, AC11, AC12).

use framework_core::{Container, DiError, Injector};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Barrier};
use std::time::Duration;

static NEXT_ID: AtomicUsize = AtomicUsize::new(1);

#[derive(Debug)]
struct Service {
    id: usize,
}

impl Service {
    fn new() -> Self {
        Self {
            id: NEXT_ID.fetch_add(1, Ordering::SeqCst),
        }
    }
}

/// Runs `f` on a thread and fails the test instead of hanging if it does not finish.
fn within_timeout<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(f());
    });
    rx.recv_timeout(Duration::from_secs(5))
        .expect("resolution hung (possible deadlock)")
}

// ---------- AC09: singletons ----------

#[test]
fn concurrent_singleton_resolution_returns_one_instance_and_runs_factory_once() {
    let calls = Arc::new(AtomicUsize::new(0));
    let mut injector = Injector::new();
    let counter = Arc::clone(&calls);
    injector.add_singleton::<Service>(move || {
        counter.fetch_add(1, Ordering::SeqCst);
        std::thread::sleep(Duration::from_millis(20)); // widen the race window
        Service::new()
    });
    let container = injector.build();

    const THREADS: usize = 32;
    let barrier = Arc::new(Barrier::new(THREADS));
    let handles: Vec<_> = (0..THREADS)
        .map(|_| {
            let container = container.clone();
            let barrier = Arc::clone(&barrier);
            std::thread::spawn(move || {
                barrier.wait();
                container.resolve::<Service>().unwrap()
            })
        })
        .collect();
    let instances: Vec<Arc<Service>> = handles.into_iter().map(|h| h.join().unwrap()).collect();

    assert_eq!(
        calls.load(Ordering::SeqCst),
        1,
        "factory must run exactly once"
    );
    assert!(instances.iter().all(|i| Arc::ptr_eq(i, &instances[0])));
    // Scopes share the root singleton too.
    let from_scope = container.create_scope().resolve::<Service>().unwrap();
    assert!(Arc::ptr_eq(&from_scope, &instances[0]));
}

#[test]
fn failed_singleton_initialization_is_not_cached() {
    let attempts = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&attempts);
    let mut injector = Injector::new();
    injector.add_singleton_factory::<Service>(move |_| {
        if counter.fetch_add(1, Ordering::SeqCst) == 0 {
            Err("database not ready".into())
        } else {
            Ok(Arc::new(Service::new()))
        }
    });
    let container = injector.build();
    assert!(matches!(
        container.resolve::<Service>(),
        Err(DiError::Factory { .. })
    ));
    let first = container.resolve::<Service>().unwrap();
    let second = container.resolve::<Service>().unwrap();
    assert!(Arc::ptr_eq(&first, &second));
    assert_eq!(
        attempts.load(Ordering::SeqCst),
        2,
        "one failure, then one successful initialization"
    );
}

// ---------- AC10: scoped ----------

#[test]
fn scoped_is_shared_within_a_scope_and_distinct_across_scopes() {
    let mut injector = Injector::new();
    injector.add_scoped::<Service>(Service::new);
    let container = injector.build();

    let scope_a = container.create_scope();
    let a1 = scope_a.resolve::<Service>().unwrap();
    let a2 = scope_a.resolve::<Service>().unwrap();
    assert!(Arc::ptr_eq(&a1, &a2));

    let scope_b = container.create_scope();
    let b = scope_b.resolve::<Service>().unwrap();
    assert!(!Arc::ptr_eq(&a1, &b));
    assert_ne!(a1.id, b.id);
}

struct DropCounted(Arc<AtomicUsize>);

impl Drop for DropCounted {
    fn drop(&mut self) {
        self.0.fetch_add(1, Ordering::SeqCst);
    }
}

#[test]
fn scoped_instances_are_released_with_their_scope() {
    let drops = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&drops);
    let mut injector = Injector::new();
    injector.add_scoped::<DropCounted>(move || DropCounted(Arc::clone(&counter)));
    let container = injector.build();

    let scope = container.create_scope();
    let instance = scope.resolve::<DropCounted>().unwrap();
    drop(instance);
    assert_eq!(drops.load(Ordering::SeqCst), 0, "still owned by the scope");
    drop(scope);
    assert_eq!(drops.load(Ordering::SeqCst), 1, "released with the scope");
}

#[test]
fn escaped_arc_extends_lifetime_until_last_owner_drops() {
    let drops = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&drops);
    let mut injector = Injector::new();
    injector.add_scoped::<DropCounted>(move || DropCounted(Arc::clone(&counter)));
    let container = injector.build();

    let scope = container.create_scope();
    let escaped = scope.resolve::<DropCounted>().unwrap();
    drop(scope);
    assert_eq!(
        drops.load(Ordering::SeqCst),
        0,
        "the escaped Arc keeps it alive"
    );
    drop(escaped);
    assert_eq!(drops.load(Ordering::SeqCst), 1);
}

#[test]
fn scoped_service_cannot_be_resolved_from_root_or_captured_by_singleton() {
    #[derive(Debug)]
    struct Captive(#[allow(dead_code)] Arc<Service>);
    let mut injector = Injector::new();
    injector.add_scoped::<Service>(Service::new);
    injector.add_singleton_factory::<Captive>(|r| Ok(Arc::new(Captive(r.get::<Service>()?))));
    let container = injector.build();

    assert!(matches!(
        container.resolve::<Service>(),
        Err(DiError::ScopeRequired { .. })
    ));
    // Even inside a request scope, a singleton's factory does not see that scope.
    let error = container.create_scope().resolve::<Captive>().unwrap_err();
    match error {
        DiError::ScopeRequired {
            type_name,
            required_by,
        } => {
            assert!(type_name.ends_with("Service"));
            assert!(required_by.unwrap().ends_with("Captive"));
        }
        other => panic!("unexpected error: {other}"),
    }
}

// ---------- AC11: transient ----------

#[test]
fn transient_returns_a_new_instance_every_time() {
    let mut injector = Injector::new();
    injector.add_transient::<Service>(Service::new);
    let container = injector.build();
    let scope = container.create_scope();
    let a = scope.resolve::<Service>().unwrap();
    let b = scope.resolve::<Service>().unwrap();
    let c = container.resolve::<Service>().unwrap();
    assert!(!Arc::ptr_eq(&a, &b));
    assert!(!Arc::ptr_eq(&b, &c));
    assert_ne!(a.id, b.id);
}

// ---------- constructor injection, trait objects, test overrides ----------

trait Greeter: Send + Sync {
    fn greet(&self) -> String;
}

struct English;
impl Greeter for English {
    fn greet(&self) -> String {
        "hello".into()
    }
}

struct Fake;
impl Greeter for Fake {
    fn greet(&self) -> String {
        "fake".into()
    }
}

struct Consumer {
    greeter: Arc<dyn Greeter>,
}

#[test]
fn trait_objects_constructor_injection_and_overrides() {
    let mut injector = Injector::new();
    injector.add_singleton_factory::<dyn Greeter>(|_| Ok(Arc::new(English)));
    injector.add_scoped_factory::<Consumer>(|r| {
        Ok(Arc::new(Consumer {
            greeter: r.get::<dyn Greeter>()?,
        }))
    });
    let container = injector.clone().build();
    let consumer = container.create_scope().resolve::<Consumer>().unwrap();
    assert_eq!(consumer.greeter.greet(), "hello");

    // A test-specific registration replaces the production one.
    injector.add_instance::<dyn Greeter>(Arc::new(Fake));
    let consumer = injector
        .build()
        .create_scope()
        .resolve::<Consumer>()
        .unwrap();
    assert_eq!(consumer.greeter.greet(), "fake");
}

// ---------- AC12: failures ----------

#[test]
fn missing_registration_reports_type_and_requester() {
    let mut injector = Injector::new();
    injector.add_transient_factory::<Consumer>(|r| {
        Ok(Arc::new(Consumer {
            greeter: r.get::<dyn Greeter>()?,
        }))
    });
    let error = injector.build().resolve::<Consumer>().unwrap_err();
    match &error {
        DiError::Missing {
            type_name,
            required_by,
        } => {
            assert!(type_name.contains("Greeter"));
            assert!(required_by.unwrap().ends_with("Consumer"));
        }
        other => panic!("unexpected error: {other}"),
    }
    assert!(error.to_string().starts_with("no registration for"));
}

#[derive(Debug)]
struct CycleA;
#[derive(Debug)]
struct CycleB;

fn cyclic_injector(lifetime_singleton: bool) -> Injector {
    let mut injector = Injector::new();
    if lifetime_singleton {
        injector.add_singleton_factory::<CycleA>(|r| {
            r.get::<CycleB>()?;
            Ok(Arc::new(CycleA))
        });
        injector.add_singleton_factory::<CycleB>(|r| {
            r.get::<CycleA>()?;
            Ok(Arc::new(CycleB))
        });
    } else {
        injector.add_scoped_factory::<CycleA>(|r| {
            r.get::<CycleB>()?;
            Ok(Arc::new(CycleA))
        });
        injector.add_transient_factory::<CycleB>(|r| {
            r.get::<CycleA>()?;
            Ok(Arc::new(CycleB))
        });
    }
    injector
}

#[test]
fn cycles_are_detected_with_their_path() {
    let container = cyclic_injector(false).build();
    let error = within_timeout(move || container.create_scope().resolve::<CycleA>().unwrap_err());
    match error {
        DiError::Cycle { path } => {
            let short: Vec<_> = path
                .iter()
                .map(|p| p.rsplit("::").next().unwrap())
                .collect();
            assert_eq!(short, ["CycleA", "CycleB", "CycleA"]);
        }
        other => panic!("unexpected error: {other}"),
    }
}

#[test]
fn singleton_cycles_resolved_concurrently_do_not_deadlock() {
    let container: Container = cyclic_injector(true).build();
    let handles: Vec<_> = (0..8)
        .map(|i| {
            let container = container.clone();
            std::thread::spawn(move || {
                if i % 2 == 0 {
                    container.resolve::<CycleA>().map(|_| ())
                } else {
                    container.resolve::<CycleB>().map(|_| ())
                }
            })
        })
        .collect();
    let results = within_timeout(move || {
        handles
            .into_iter()
            .map(|h| h.join().unwrap())
            .collect::<Vec<_>>()
    });
    assert!(
        results
            .iter()
            .all(|r| matches!(r, Err(DiError::Cycle { .. })))
    );
}

#[test]
fn factory_errors_keep_their_source() {
    let mut injector = Injector::new();
    injector.add_scoped_factory::<Service>(|_| {
        Err(std::io::Error::new(std::io::ErrorKind::ConnectionRefused, "refused").into())
    });
    let error = injector
        .build()
        .create_scope()
        .resolve::<Service>()
        .unwrap_err();
    assert!(matches!(error, DiError::Factory { .. }));
    let source = std::error::Error::source(&error).expect("source");
    assert_eq!(source.to_string(), "refused");
}

#[test]
fn panicking_factory_becomes_an_error() {
    let mut injector = Injector::new();
    injector.add_transient::<Service>(|| panic!("boom"));
    let container = injector.build();
    let error = container.resolve::<Service>().unwrap_err();
    match error {
        DiError::FactoryPanicked { message, .. } => assert_eq!(message, "boom"),
        other => panic!("unexpected error: {other}"),
    }
    // The container is still usable afterwards.
    assert!(matches!(
        container.resolve::<Service>(),
        Err(DiError::FactoryPanicked { .. })
    ));
}

#[test]
fn initialize_singletons_surfaces_configuration_errors() {
    let mut injector = Injector::new();
    injector.add_singleton_factory::<Consumer>(|r| {
        Ok(Arc::new(Consumer {
            greeter: r.get::<dyn Greeter>()?,
        }))
    });
    assert!(matches!(
        injector.build().initialize_singletons(),
        Err(DiError::Missing { .. })
    ));
}

impl std::fmt::Debug for Consumer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Consumer")
    }
}
