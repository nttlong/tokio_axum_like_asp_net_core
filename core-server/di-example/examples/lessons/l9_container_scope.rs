use std::sync::Arc;
use unvs_commons::{Container, ContainerError};

pub struct AppName(pub &'static str);

pub struct RequestId(pub u64);

pub fn run() {
    super::title("9. Container + scope (per request)");

    let mut root = Container::builder();
    root.register(Arc::new(AppName("shop"))).unwrap();
    let root = root.build();

    for id in [101, 102] {
        let mut scope = root.scope();
        scope.register(Arc::new(RequestId(id))).unwrap();
        let request = scope.build();
        println!(
            "app={} request={}",
            request.resolve::<AppName>().unwrap().0,
            request.resolve::<RequestId>().unwrap().0
        );
    }

    match root.resolve::<RequestId>() {
        Err(ContainerError::NotRegistered { .. }) => {
            println!("root does not see RequestId of child scopes")
        }
        other => println!("unexpected: {:?}", other.map(|r| r.0)),
    }
}
