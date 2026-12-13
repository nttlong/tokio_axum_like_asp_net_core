use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use unvs_commons::{GraphBuilder, injectable, provide};

#[injectable(crate = unvs_commons)]
pub struct Logger;

impl Logger {
    pub fn log(&self, message: &str) {
        println!("[log] {message}");
    }
}

#[injectable(crate = unvs_commons)]
pub struct UserRepository {
    logger: Arc<Logger>,
    #[no_inject]
    queries: AtomicUsize,
}

impl UserRepository {
    pub fn find(&self, id: u32) -> String {
        self.queries.fetch_add(1, Ordering::Relaxed);
        self.logger.log(&format!("find user {id}"));
        format!("user-{id}")
    }
}

#[injectable(crate = unvs_commons)]
pub struct UserService {
    repository: Arc<UserRepository>,
    logger: Arc<Logger>,
}

impl UserService {
    pub fn greet(&self, id: u32) -> String {
        let name = self.repository.find(id);
        self.logger.log("greet");
        format!("Hello, {name}")
    }
}

pub async fn run() {
    super::title("1. #[injectable] + provide!");

    let mut builder = GraphBuilder::new();
    provide!(builder, UserService, UserRepository, Logger);

    println!("validate order: {:?}", builder.validate().unwrap());

    let graph = builder.build().await.unwrap();
    let service = graph.get::<UserService>().unwrap();
    println!("{}", service.greet(7));

    let a = graph.get::<Logger>().unwrap();
    let b = graph.get::<Logger>().unwrap();
    println!("Logger is singleton in a graph: {}", Arc::ptr_eq(&a, &b));
    println!(
        "UserService shares the same Logger: {}",
        Arc::ptr_eq(&service.logger, &a)
    );
    println!(
        "queries counted: {}",
        graph.get::<UserRepository>().unwrap().queries.load(Ordering::Relaxed)
    );

    let manual = UserService::new(
        Arc::new(UserRepository::new(Arc::new(Logger::new()))),
        Arc::new(Logger::new()),
    );
    println!("built by hand without a graph: {}", manual.greet(1));

    println!("construction order: {:?}", graph.construction_order());
}
