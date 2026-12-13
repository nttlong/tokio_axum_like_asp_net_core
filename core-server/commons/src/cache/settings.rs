use super::{Cache, MemoryCache};
use crate::di::BoxError;
use serde::Deserialize;
use std::sync::Arc;

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(tag = "provider", rename_all = "snake_case", deny_unknown_fields)]
pub enum CacheSettings {
    Memory,
    Redis { url: String },
    Memcached { url: String },
    Fjall { path: std::path::PathBuf },
}

impl CacheSettings {
    pub async fn connect(&self) -> Result<Arc<dyn Cache>, BoxError> {
        match self {
            CacheSettings::Memory => Ok(Arc::new(MemoryCache::new())),
            #[cfg(feature = "cache-redis")]
            CacheSettings::Redis { url } => Ok(Arc::new(super::RedisCache::connect(url).await?)),
            #[cfg(feature = "cache-memcached")]
            CacheSettings::Memcached { url } => {
                Ok(Arc::new(super::MemcachedCache::connect(url).await?))
            }
            #[cfg(feature = "cache-fjall")]
            CacheSettings::Fjall { path } => Ok(Arc::new(super::FjallCache::open(path)?)),
            #[allow(unreachable_patterns)]
            other => Err(format!(
                "cache provider {other:?} is not compiled in; enable the matching `cache-*` feature of unvs_commons"
            )
            .into()),
        }
    }
}
