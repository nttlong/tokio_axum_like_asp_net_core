use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use unvs_commons::{Factory, GraphBuilder, injectable, provide};

#[injectable(crate = unvs_commons)]
pub struct Database;

pub struct UnitOfWork {
    pub id: usize,
    pub database: Arc<Database>,
}

static NEXT_ID: AtomicUsize = AtomicUsize::new(1);

pub async fn run() {
    super::title("5. factory_of: new object every call");

    let mut builder = GraphBuilder::new();
    provide!(builder, Database);
    builder.factory_of::<UnitOfWork, (Arc<Database>,)>(|(database,)| UnitOfWork {
        id: NEXT_ID.fetch_add(1, Ordering::SeqCst),
        database: Arc::clone(database),
    });

    let graph = builder.build().await.unwrap();
    let factory = graph.get::<Factory<UnitOfWork>>().unwrap();
    let first = factory.create();
    let second = factory.create();
    println!("ids: {} and {}", first.id, second.id);
    println!(
        "both share one Database: {}",
        Arc::ptr_eq(&first.database, &second.database)
    );
}
