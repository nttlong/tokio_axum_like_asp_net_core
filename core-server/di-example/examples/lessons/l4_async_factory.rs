use std::sync::Arc;
use std::time::Duration;
use unvs_commons::{BoxError, GraphBuilder};

pub struct RemoteSettings {
    pub feature_flags: Vec<&'static str>,
}

pub struct Region(pub &'static str);

pub async fn run() {
    super::title("4. async_factory");

    let mut builder = GraphBuilder::new();
    builder.instance(Arc::new(Region("ap-southeast-1")));
    builder.async_factory::<RemoteSettings, (Arc<Region>,), BoxError, _>(|(region,)| async move {
        tokio::time::sleep(Duration::from_millis(50)).await;
        println!("loaded settings for region {}", region.0);
        Ok(RemoteSettings {
            feature_flags: vec!["dark-mode", "beta-api"],
        })
    });

    let graph = builder.build().await.unwrap();
    println!("flags: {:?}", graph.get::<RemoteSettings>().unwrap().feature_flags);
}
