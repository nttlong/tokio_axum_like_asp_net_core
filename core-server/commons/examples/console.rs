use serde::Deserialize;
use std::sync::Arc;
use unvs_commons::{Cache, CacheExt, Config, GraphBuilder, MessageBus, MessageBusExt, injectable, provide};

#[derive(Deserialize)]
struct ServerSettings {
    bind: String,
    port: u16,
}

#[injectable(crate = unvs_commons)]
struct Worker {
    settings: Arc<ServerSettings>,
    cache: Arc<dyn Cache>,
    bus: Arc<dyn MessageBus>,
}

#[tokio::main]
async fn main() -> Result<(), unvs_commons::BoxError> {
    let mut builder = GraphBuilder::new();
    builder
        .use_config(Config::load("config.yaml")?)
        .config_section::<ServerSettings>("server")
        .use_memory_cache()
        .use_memory_bus();
    provide!(builder, Worker);
    let graph = builder.build().await?;

    let worker = graph.get::<Worker>()?;
    let mut events = worker.bus.subscribe("events").await?;
    worker.cache.set_string("last", "started", None).await?;
    worker.bus.publish_str("events", "started").await?;
    let message = events.recv().await;
    println!("{}:{} got {:?}", worker.settings.bind, worker.settings.port, message.as_ref().and_then(|m| m.text()));
    Ok(())
}
