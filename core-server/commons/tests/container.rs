use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use unvs_commons::{Container, ContainerBuilder, ContainerError};

trait Repository: Send + Sync {
    fn read(&self) -> &'static str;
}

struct MemoryRepository;

impl Repository for MemoryRepository {
    fn read(&self) -> &'static str {
        "customer"
    }
}

struct Settings {
    name: &'static str,
}

#[test]
fn singleton_is_shared_and_sibling_scopes_stay_separate() {
    let mut builder = ContainerBuilder::new();
    let original = Arc::new(AtomicUsize::new(10));
    builder.register(original.clone()).unwrap();
    assert!(matches!(
        builder.register(Arc::new(AtomicUsize::new(20))),
        Err(ContainerError::Duplicate { .. })
    ));
    let root = builder.build();
    assert!(Arc::ptr_eq(
        &root.resolve::<AtomicUsize>().unwrap(),
        &original
    ));

    let mut first = root.scope();
    first.register(Arc::new(AtomicUsize::new(30))).unwrap();
    let first = first.build();
    let second = root.scope().build();
    assert_eq!(
        first
            .resolve::<AtomicUsize>()
            .unwrap()
            .load(Ordering::SeqCst),
        30
    );
    assert_eq!(
        second
            .resolve::<AtomicUsize>()
            .unwrap()
            .load(Ordering::SeqCst),
        10
    );
    assert!(matches!(
        root.resolve::<String>(),
        Err(ContainerError::NotRegistered { .. })
    ));
}

#[test]
fn trait_objects_resolve_from_a_child_scope_with_parent_services() {
    let mut root = Container::builder();
    root.register(Arc::new(Settings { name: "app" })).unwrap();
    let root = root.build();

    let mut scope = root.scope();
    scope
        .register::<dyn Repository>(Arc::new(MemoryRepository))
        .unwrap();
    let scope = scope.build();

    assert_eq!(
        scope.resolve::<dyn Repository>().unwrap().read(),
        "customer"
    );
    assert_eq!(scope.resolve::<Settings>().unwrap().name, "app");
    assert!(scope.contains::<Settings>());
    assert!(!root.contains::<dyn Repository>());
}
