use serde::Deserialize;
use std::sync::Arc;
use std::time::Duration;
use unvs_commons::{
    Cache, CacheExt, Config, GraphBuilder, MessageBus, MessageBusExt, injectable, provide,
};

#[derive(Debug, Deserialize)]
pub struct AppConfigInfo {
    pub bind: String,
    pub port: u16,
}

#[injectable(crate = unvs_commons)]
pub struct OrderService {
    settings: Arc<AppConfigInfo>,
    cache: Arc<dyn Cache>,
    bus: Arc<dyn MessageBus>,
}

impl OrderService {
    pub async fn place(&self, id: u32) -> Result<(), unvs_commons::BoxError> {
        let key = format!("order:{id}");
        self.cache
            .set_string(&key, "placed", Some(Duration::from_secs(60)))
            .await?;
        self.bus.publish_str("orders", &key).await?;
        Ok(())
    }
}

pub async fn run() {
    super::title("10. commons: config + cache + message bus");

    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/config.yaml");
    let config = match Config::load(path) {
        Ok(config) => config,
        Err(error) => {
            println!("cannot load config: {error}");
            return;
        }
    };

    let mut builder = GraphBuilder::new();
    builder
        .use_config(config)
        .config_section::<AppConfigInfo>("")
        .use_memory_cache()
        .use_memory_bus();
    provide!(builder, OrderService);
    let graph = builder.build().await.unwrap();

    let service = graph.get::<OrderService>().unwrap();
    println!(
        "config: bind={} port={}",
        service.settings.bind, service.settings.port
    );

    let bus = graph.get::<dyn MessageBus>().unwrap();
    let mut orders = bus.subscribe("orders").await.unwrap();
    service.place(42).await.unwrap();

    let message = orders.recv().await.unwrap();
    println!("bus got: {}", message.text().unwrap_or("<binary>"));

    let cache = graph.get::<dyn Cache>().unwrap();
    println!(
        "cache order:42 = {:?}",
        cache.get_string("order:42").await.unwrap()
    );
}
