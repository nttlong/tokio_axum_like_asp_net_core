use serde::Deserialize;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;
use unvs_commons::{
    BoxError, Cache, CacheExt, Config, Graph, GraphBuilder, MessageBus, MessageBusExt, injectable,
    provide,
};

#[derive(Debug, Deserialize)]
pub struct AppConfigInfo {
    pub bind: String,
    pub port: u16,
}

#[injectable(crate = unvs_commons)]
pub struct Database {
    settings: Arc<AppConfigInfo>,
    #[no_inject]
    queries: AtomicU64,
}

impl Database {
    pub fn find_user(&self, id: u32) -> String {
        self.queries.fetch_add(1, Ordering::Relaxed);
        format!("user-{id}@{}:{}", self.settings.bind, self.settings.port)
    }

    pub fn queries(&self) -> u64 {
        self.queries.load(Ordering::Relaxed)
    }
}

#[injectable(crate = unvs_commons)]
pub struct AppContainer {
    pub config: Arc<AppConfigInfo>,
    pub db: Arc<Database>,
    pub cache: Arc<dyn Cache>,
    pub bus: Arc<dyn MessageBus>,
}

impl AppContainer {
    pub async fn create(config_path: &str) -> Result<(Graph, Arc<AppContainer>), BoxError> {
        let mut builder = GraphBuilder::new();
        builder
            .use_config(Config::<AppConfigInfo>::new(config_path)?)
            .use_memory_cache()
            .use_memory_bus();
        provide!(builder, Database, AppContainer);
        let graph = builder.build().await?;
        let app = graph.get::<AppContainer>()?;
        Ok((graph, app))
    }

    pub async fn user_name(&self, id: u32) -> Result<String, BoxError> {
        let key = format!("user:{id}");
        if let Some(cached) = self.cache.get_string(&key).await? {
            return Ok(format!("{cached} (cache)"));
        }
        let name = self.db.find_user(id);
        self.cache
            .set_string(&key, &name, Some(Duration::from_secs(60)))
            .await?;
        self.bus.publish_str("users.loaded", &key).await?;
        Ok(format!("{name} (db)"))
    }
}

pub async fn run() {
    super::title("11. AppContainer: one struct holding every service");

    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/config.yaml");
    let (_graph, app) = match AppContainer::create(path).await {
        Ok(created) => created,
        Err(error) => {
            println!("startup failed: {error}");
            return;
        }
    };

    println!("config: {}:{}", app.config.bind, app.config.port);

    let mut events = app.bus.subscribe("users.loaded").await.unwrap();

    println!("{}", app.user_name(7).await.unwrap());
    println!("{}", app.user_name(7).await.unwrap());
    println!("db queries: {}", app.db.queries());

    let event = events.recv().await.unwrap();
    println!("bus event: {}", event.text().unwrap_or("<binary>"));

    app.cache.set_string("greeting", "xin chao", None).await.unwrap();
    println!(
        "cache greeting = {:?}",
        app.cache.get_string("greeting").await.unwrap()
    );
}
