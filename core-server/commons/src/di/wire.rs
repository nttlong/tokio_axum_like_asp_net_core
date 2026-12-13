use super::{BoxError, DiError, Graph, GraphBuilder, Injectable};
use crate::config::Config;
use std::ops::Deref;
use std::sync::Arc;

pub struct Wired<T> {
    graph: Graph,
    value: Arc<T>,
}

impl<T> Wired<T> {
    pub fn graph(&self) -> &Graph {
        &self.graph
    }

    pub fn shared(&self) -> Arc<T> {
        Arc::clone(&self.value)
    }

    pub async fn shutdown(self) -> Vec<DiError> {
        drop(self.value);
        self.graph.shutdown().await
    }
}

impl<T> Deref for Wired<T> {
    type Target = T;

    fn deref(&self) -> &T {
        &self.value
    }
}

pub async fn wire<T: Injectable>() -> Result<Wired<T>, BoxError> {
    wire_with::<T>(|_| {}).await
}

pub async fn wire_with<T: Injectable>(
    configure: impl FnOnce(&mut GraphBuilder),
) -> Result<Wired<T>, BoxError> {
    let config = Config::locate("config.yaml")?;
    let keys = config.keys("");
    let mut builder = GraphBuilder::new();
    if keys.iter().any(|k| k == "cache") {
        builder.use_cache_from_config("cache");
    }
    if keys.iter().any(|k| k == "bus") {
        builder.use_bus_from_config("bus");
    }
    builder.use_config(config);
    configure(&mut builder);
    builder.provide::<T>();
    let graph = builder.build().await?;
    let value = graph.get::<T>()?;
    Ok(Wired { graph, value })
}
