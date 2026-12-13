use std::sync::Arc;
use unvs_commons::{BoxError, GraphBuilder};

pub struct Config {
    pub database_url: String,
    pub pool_size: usize,
}

pub struct Pool {
    pub url: String,
    pub size: usize,
}

pub async fn run() {
    super::title("3. instance + factory");

    let mut builder = GraphBuilder::new();
    builder.instance(Arc::new(Config {
        database_url: "sqlite://app.db".into(),
        pool_size: 4,
    }));
    builder.factory::<Pool, (Arc<Config>,), BoxError>(|(config,)| {
        if config.pool_size == 0 {
            return Err("pool_size must be > 0".into());
        }
        Ok(Pool {
            url: config.database_url.clone(),
            size: config.pool_size,
        })
    });

    let graph = builder.build().await.unwrap();
    let pool = graph.get::<Pool>().unwrap();
    println!("pool url={} size={}", pool.url, pool.size);
}
