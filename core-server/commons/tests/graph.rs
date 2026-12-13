#![allow(dead_code)]

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use unvs_commons::{
    BoxError, DiError, Factory, GraphBuilder, HookPhase, Injectable, bind, injectable, provide,
};

pub trait Database: Send + Sync {
    fn name(&self) -> String;
}

#[injectable(crate = unvs_commons)]
pub struct SqliteDatabase;

impl Database for SqliteDatabase {
    fn name(&self) -> String {
        "sqlite".into()
    }
}

#[injectable(crate = unvs_commons)]
pub struct UserRepository {
    database: Arc<dyn Database>,
}

#[injectable(crate = unvs_commons)]
pub struct UserService {
    repository: Arc<UserRepository>,
}

#[injectable(crate = unvs_commons)]
pub struct Unit;

#[injectable(crate = unvs_commons)]
pub struct WithDefaults {
    unit: Arc<Unit>,
    #[no_inject]
    hits: AtomicUsize,
}

#[injectable(crate = unvs_commons)]
pub struct Tuple(Arc<Unit>, #[no_inject] u8);

#[injectable(crate = unvs_commons)]
pub struct CycleA {
    b: Arc<CycleB>,
}

#[injectable(crate = unvs_commons)]
pub struct CycleB {
    a: Arc<CycleA>,
}

pub struct NotRegistered;

#[injectable(crate = unvs_commons)]
pub struct NeedsMissing {
    missing: Arc<NotRegistered>,
}

#[injectable(crate = unvs_commons)]
pub struct DependsOnNeedsMissing {
    inner: Arc<NeedsMissing>,
}

fn app() -> GraphBuilder {
    let mut builder = GraphBuilder::new();
    provide!(builder, UserService, UserRepository, SqliteDatabase);
    bind!(builder, dyn Database => SqliteDatabase);
    builder
}

#[tokio::test]
async fn ac28_provide_registers_types_in_any_order_and_resolves_recursively() {
    let graph = app().build().await.unwrap();
    let service = graph.get::<UserService>().unwrap();
    assert_eq!(service.repository.database.name(), "sqlite");
    let order = graph.construction_order();
    let position = |needle: &str| order.iter().position(|n| n.ends_with(needle)).unwrap();
    assert!(position("SqliteDatabase") < position("dyn graph::Database"));
    assert!(position("dyn graph::Database") < position("UserRepository"));
    assert!(position("UserRepository") < position("UserService"));
    assert_eq!(graph.stats().constructions, 4);
}

#[tokio::test]
async fn ac06_identity_is_shared_in_one_build_and_independent_across_builds() {
    let builder = app();
    let first = builder.build().await.unwrap();
    let second = builder.build().await.unwrap();
    let a = first.get::<UserRepository>().unwrap();
    let b = first.get::<UserRepository>().unwrap();
    let c = second.get::<UserRepository>().unwrap();
    assert!(Arc::ptr_eq(&a, &b));
    assert!(!Arc::ptr_eq(&a, &c));
    assert!(Arc::ptr_eq(
        &first.get::<UserService>().unwrap().repository,
        &a
    ));

    let shared = Arc::new(SqliteDatabase);
    let mut builder = GraphBuilder::new();
    builder.instance::<dyn Database>(shared.clone());
    provide!(builder, UserRepository);
    let x = builder.build().await.unwrap();
    let y = builder.build().await.unwrap();
    assert!(Arc::ptr_eq(
        &x.get::<dyn Database>().unwrap(),
        &y.get::<dyn Database>().unwrap()
    ));
}

#[tokio::test]
async fn generated_constructors_accept_direct_dependencies() {
    let unit = Arc::new(Unit::new());
    let defaults = WithDefaults::new(Arc::clone(&unit));
    assert_eq!(defaults.hits.load(Ordering::Relaxed), 0);
    assert!(Arc::ptr_eq(&defaults.unit, &unit));
    let tuple = Tuple::new(unit);
    assert_eq!(tuple.1, 0);
    assert_eq!(
        WithDefaults::dependencies()
            .iter()
            .map(|d| d.type_name())
            .collect::<Vec<_>>(),
        vec![std::any::type_name::<Unit>()]
    );
    struct Fake;
    impl Database for Fake {
        fn name(&self) -> String {
            "fake".into()
        }
    }
    let repository = UserRepository::new(Arc::new(Fake));
    assert_eq!(repository.database.name(), "fake");
}

#[tokio::test]
async fn ac07_trait_bindings_instances_and_factories_work() {
    static CALLS: AtomicUsize = AtomicUsize::new(0);
    let mut builder = GraphBuilder::new();
    builder.factory::<SqliteDatabase, (), BoxError>(|()| {
        CALLS.fetch_add(1, Ordering::SeqCst);
        Ok(SqliteDatabase)
    });
    bind!(builder, dyn Database => SqliteDatabase);
    builder.instance(Arc::new(String::from("config")));
    builder.factory::<usize, (Arc<String>, Arc<dyn Database>), BoxError>(|(text, db)| {
        Ok(text.len() + db.name().len())
    });
    builder.async_factory::<u64, (Arc<usize>,), BoxError, _>(|(n,)| async move {
        tokio::task::yield_now().await;
        Ok(*n as u64 * 10)
    });
    let graph = builder.build().await.unwrap();
    assert_eq!(*graph.get::<usize>().unwrap(), 12);
    assert_eq!(*graph.get::<u64>().unwrap(), 120);
    assert_eq!(*graph.get::<String>().unwrap(), "config");
    assert_eq!(CALLS.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn ac08_missing_dependencies_report_the_chain() {
    let mut builder = GraphBuilder::new();
    provide!(builder, DependsOnNeedsMissing, NeedsMissing);
    match builder.build().await.unwrap_err() {
        DiError::Missing { type_name, chain } => {
            assert!(type_name.ends_with("NotRegistered"));
            assert_eq!(chain.len(), 3);
            assert!(chain[0].ends_with("DependsOnNeedsMissing"));
            assert!(chain[1].ends_with("NeedsMissing"));
        }
        other => panic!("unexpected {other}"),
    }
    assert!(builder.validate().is_err());
}

#[tokio::test]
async fn ac08_duplicates_are_rejected_not_overwritten() {
    let mut builder = GraphBuilder::new();
    provide!(builder, Unit, Unit);
    let error = builder.build().await.unwrap_err();
    assert!(matches!(
        error,
        DiError::Duplicate {
            registrations: 2,
            ..
        }
    ));
    assert!(error.to_string().contains("never overwritten"));
}

#[tokio::test]
async fn ac08_cycles_are_detected_before_construction() {
    let mut builder = GraphBuilder::new();
    provide!(builder, CycleA, CycleB);
    match builder.build().await.unwrap_err() {
        DiError::Cycle { path } => {
            assert_eq!(path.len(), 3);
            assert_eq!(path.first(), path.last());
        }
        other => panic!("unexpected {other}"),
    }
}

#[tokio::test]
async fn ac08_provider_failures_and_panics_are_reported_and_rolled_back() {
    let drops = Arc::new(Mutex::new(Vec::new()));
    struct Tracked(&'static str, Arc<Mutex<Vec<&'static str>>>);
    impl Drop for Tracked {
        fn drop(&mut self) {
            self.1.lock().unwrap().push(self.0);
        }
    }
    let mut builder = GraphBuilder::new();
    let d = Arc::clone(&drops);
    builder.factory::<Tracked, (), BoxError>(move |()| Ok(Tracked("first", Arc::clone(&d))));
    builder.factory::<u32, (Arc<Tracked>,), BoxError>(|_| Err("database refused".into()));
    match builder.build().await.unwrap_err() {
        DiError::ProviderFailed {
            type_name,
            chain,
            source,
        } => {
            assert_eq!(type_name, "u32");
            assert_eq!(chain, vec!["u32"]);
            assert_eq!(source.to_string(), "database refused");
        }
        other => panic!("unexpected {other}"),
    }
    assert_eq!(*drops.lock().unwrap(), vec!["first"]);

    let mut panicking = GraphBuilder::new();
    panicking.factory::<u8, (), BoxError>(|()| panic!("boom"));
    assert!(matches!(
        panicking.build().await.unwrap_err(),
        DiError::ProviderPanicked { .. }
    ));
    let mut async_panic = GraphBuilder::new();
    async_panic.async_factory::<u8, (), BoxError, _>(|()| async { panic!("async boom") });
    match async_panic.build().await.unwrap_err() {
        DiError::ProviderPanicked { message, .. } => assert_eq!(message, "async boom"),
        other => panic!("unexpected {other}"),
    }
}

#[derive(Default)]
pub struct Journal(Mutex<Vec<String>>);

impl Journal {
    fn push(&self, entry: impl Into<String>) {
        self.0.lock().unwrap().push(entry.into());
    }

    fn entries(&self) -> Vec<String> {
        self.0.lock().unwrap().clone()
    }
}

#[injectable(crate = unvs_commons)]
pub struct Pool {
    journal: Arc<Journal>,
}

#[injectable(crate = unvs_commons)]
pub struct Broker {
    pool: Arc<Pool>,
}

#[injectable(crate = unvs_commons)]
pub struct Worker {
    broker: Arc<Broker>,
}

fn lifecycle(journal: &Arc<Journal>, fail_worker: bool) -> GraphBuilder {
    let mut builder = GraphBuilder::new();
    builder.instance(Arc::clone(journal));
    provide!(builder, Worker, Broker, Pool);
    builder.on_start::<Worker, BoxError, _>(move |w| async move {
        w.broker.pool.journal.push("start worker");
        if fail_worker {
            Err("worker cannot start".into())
        } else {
            Ok(())
        }
    });
    builder.on_start::<Pool, BoxError, _>(|p| async move {
        tokio::time::sleep(Duration::from_millis(5)).await;
        p.journal.push("start pool");
        Ok(())
    });
    builder.on_start::<Broker, BoxError, _>(|b| async move {
        b.pool.journal.push("start broker");
        Ok(())
    });
    builder.on_stop::<Pool, BoxError, _>(|p| async move {
        p.journal.push("stop pool");
        Ok(())
    });
    builder.on_stop::<Worker, BoxError, _>(|w| async move {
        w.broker.pool.journal.push("stop worker");
        Ok(())
    });
    builder.on_stop::<Broker, BoxError, _>(|b| async move {
        b.pool.journal.push("stop broker");
        Ok(())
    });
    builder
}

#[tokio::test]
async fn ac09_hooks_run_in_dependency_order_and_reverse_on_shutdown() {
    let journal = Arc::new(Journal::default());
    let graph = lifecycle(&journal, false).build().await.unwrap();
    assert_eq!(
        journal.entries(),
        vec!["start pool", "start broker", "start worker"]
    );
    assert!(graph.shutdown().await.is_empty());
    assert_eq!(
        journal.entries()[3..],
        ["stop worker", "stop broker", "stop pool"]
    );
}

#[tokio::test]
async fn ac09_startup_failure_rolls_back_initialized_resources() {
    let journal = Arc::new(Journal::default());
    let error = lifecycle(&journal, true).build().await.unwrap_err();
    assert!(matches!(
        error,
        DiError::HookFailed {
            phase: HookPhase::Start,
            ..
        }
    ));
    assert_eq!(
        journal.entries(),
        vec![
            "start pool",
            "start broker",
            "start worker",
            "stop broker",
            "stop pool"
        ]
    );
}

pub struct Consumer {
    worker: Arc<Worker>,
}

#[tokio::test]
async fn construction_failure_runs_stop_hooks_of_constructed_instances_in_reverse() {
    let journal = Arc::new(Journal::default());
    let mut builder = lifecycle(&journal, false);
    builder.factory::<Consumer, (Arc<Worker>,), BoxError>(|(_worker,)| {
        Err("consumer cannot connect".into())
    });
    let error = builder.build().await.unwrap_err();
    assert!(
        matches!(&error, DiError::ProviderFailed { type_name, .. } if type_name.ends_with("Consumer")),
        "{error}"
    );
    assert_eq!(
        journal.entries(),
        vec!["stop worker", "stop broker", "stop pool"]
    );
}

#[tokio::test]
async fn hooks_time_out_instead_of_hanging() {
    let mut builder = GraphBuilder::new();
    provide!(builder, Unit);
    builder.hook_timeout(Duration::from_millis(20));
    builder.on_start::<Unit, BoxError, _>(|_| std::future::pending::<Result<(), BoxError>>());
    assert!(matches!(
        builder.build().await.unwrap_err(),
        DiError::HookTimedOut { .. }
    ));
}

#[tokio::test]
async fn ac11_explicit_factories_create_independent_short_lived_objects() {
    pub struct UnitOfWork {
        id: usize,
        unit: Arc<Unit>,
    }
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let mut builder = GraphBuilder::new();
    provide!(builder, Unit);
    builder.factory_of::<UnitOfWork, (Arc<Unit>,)>(|(unit,)| UnitOfWork {
        id: NEXT.fetch_add(1, Ordering::SeqCst),
        unit: Arc::clone(unit),
    });
    let graph = builder.build().await.unwrap();
    let factory = graph.get::<Factory<UnitOfWork>>().unwrap();
    let a = factory.create();
    let b = factory.create();
    assert_ne!(a.id, b.id);
    assert!(Arc::ptr_eq(&a.unit, &b.unit));
}

#[tokio::test]
async fn test_replacement_happens_before_build_in_any_order() {
    struct FakeDb;
    impl Database for FakeDb {
        fn name(&self) -> String {
            "fake".into()
        }
    }
    let mut builder = GraphBuilder::new();
    builder.replace(|b| {
        b.instance::<dyn Database>(Arc::new(FakeDb));
    });
    provide!(builder, UserService, UserRepository, SqliteDatabase);
    bind!(builder, dyn Database => SqliteDatabase);
    let graph = builder.build().await.unwrap();
    assert_eq!(
        graph
            .get::<UserService>()
            .unwrap()
            .repository
            .database
            .name(),
        "fake"
    );
}

#[tokio::test]
async fn graph_drops_instances_in_reverse_construction_order() {
    let drops = Arc::new(Mutex::new(Vec::new()));
    struct Tracked(&'static str, Arc<Mutex<Vec<&'static str>>>);
    impl Drop for Tracked {
        fn drop(&mut self) {
            self.1.lock().unwrap().push(self.0);
        }
    }
    struct Outer(Arc<Tracked>, Tracked);
    let mut builder = GraphBuilder::new();
    let d = Arc::clone(&drops);
    builder.factory::<Tracked, (), BoxError>(move |()| Ok(Tracked("inner", Arc::clone(&d))));
    let d = Arc::clone(&drops);
    builder.factory::<Outer, (Arc<Tracked>,), BoxError>(move |(inner,)| {
        Ok(Outer(inner, Tracked("outer", Arc::clone(&d))))
    });
    let graph = builder.build().await.unwrap();
    drop(graph);
    assert_eq!(*drops.lock().unwrap(), vec!["outer", "inner"]);
}

#[test]
fn di_works_without_any_http_stack() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap();
    let graph = runtime.block_on(app().build()).unwrap();
    assert!(graph.contains::<UserService>());
    assert!(matches!(
        graph.get::<NotRegistered>(),
        Err(DiError::NotRegistered { .. })
    ));
}
