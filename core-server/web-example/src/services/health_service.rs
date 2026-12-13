use crate::models::health::HealthOutput;
use serde::Deserialize;
use std::time::Instant;
use unvs::commons::{Cache, CacheExt};
use unvs::web::prelude::*;

#[derive(Deserialize)]
pub struct AppSettings {
    pub name: String,
}

pub struct HealthService {
    settings: Arc<AppSettings>,
    cache: Arc<dyn Cache>,
    started: Instant,
}

#[injectable]
impl HealthService {
    pub fn new(#[config("app")] settings: Arc<AppSettings>, cache: Arc<dyn Cache>) -> Self {
        Self {
            settings,
            cache,
            started: Instant::now(),
        }
    }
}

impl HealthService {
    pub async fn check(&self) -> HealthOutput {
        let cache_ok = self.cache_round_trip().await;
        HealthOutput {
            status: if cache_ok { "ok" } else { "degraded" }.to_owned(),
            app: self.settings.name.clone(),
            uptime_secs: self.started.elapsed().as_secs(),
            cache: if cache_ok { "ok" } else { "unreachable" }.to_owned(),
        }
    }

    async fn cache_round_trip(&self) -> bool {
        let key = "health:probe";
        if self.cache.set(key, &true).await.is_err() {
            return false;
        }
        matches!(self.cache.get::<bool>(key).await, Ok(Some(true)))
    }
}
