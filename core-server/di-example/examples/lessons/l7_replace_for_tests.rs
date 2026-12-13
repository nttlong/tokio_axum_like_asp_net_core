use std::sync::Arc;
use unvs_commons::{GraphBuilder, bind, injectable, provide};

pub trait Clock: Send + Sync {
    fn now(&self) -> String;
}

#[injectable(crate = unvs_commons)]
pub struct SystemClock;

impl Clock for SystemClock {
    fn now(&self) -> String {
        format!("unix {}s", std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs())
    }
}

pub struct FixedClock;

impl Clock for FixedClock {
    fn now(&self) -> String {
        "2026-01-01T00:00:00Z".into()
    }
}

#[injectable(crate = unvs_commons)]
pub struct Report {
    clock: Arc<dyn Clock>,
}

fn app() -> GraphBuilder {
    let mut builder = GraphBuilder::new();
    provide!(builder, Report, SystemClock);
    bind!(builder, dyn Clock => SystemClock);
    builder
}

pub async fn run() {
    super::title("7. replace: swap a dependency (tests/mocks)");

    let real = app().build().await.unwrap();
    println!("real clock : {}", real.get::<Report>().unwrap().clock.now());

    let mut builder = app();
    builder.replace(|b| {
        b.instance::<dyn Clock>(Arc::new(FixedClock));
    });
    let fake = builder.build().await.unwrap();
    println!("fixed clock: {}", fake.get::<Report>().unwrap().clock.now());
}
