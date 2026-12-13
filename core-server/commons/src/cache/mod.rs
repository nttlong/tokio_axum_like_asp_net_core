mod memory;
#[cfg(feature = "cache-fjall")]
mod fjall;
#[cfg(feature = "cache-memcached")]
mod memcached;
#[cfg(feature = "cache-redis")]
mod redis;
#[cfg(feature = "serde")]
mod settings;

pub use memory::MemoryCache;
#[cfg(feature = "cache-fjall")]
pub use self::fjall::FjallCache;
#[cfg(feature = "cache-memcached")]
pub use memcached::MemcachedCache;
#[cfg(feature = "cache-redis")]
pub use self::redis::RedisCache;
#[cfg(feature = "serde")]
pub use settings::CacheSettings;

use crate::di::{BoxError, BoxFuture, GraphBuilder};
use std::convert::Infallible;
use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

pub trait Cache: Send + Sync {
    fn get_bytes<'a>(&'a self, key: &'a str) -> BoxFuture<'a, Result<Option<Vec<u8>>, BoxError>>;

    fn set_bytes<'a>(
        &'a self,
        key: &'a str,
        value: Vec<u8>,
        ttl: Option<Duration>,
    ) -> BoxFuture<'a, Result<(), BoxError>>;

    fn remove<'a>(&'a self, key: &'a str) -> BoxFuture<'a, Result<bool, BoxError>>;
}

pub trait CacheExt: Cache {
    fn get_string<'a>(&'a self, key: &'a str) -> BoxFuture<'a, Result<Option<String>, BoxError>> {
        Box::pin(async move {
            match self.get_bytes(key).await? {
                Some(bytes) => Ok(Some(String::from_utf8(bytes)?)),
                None => Ok(None),
            }
        })
    }

    fn set_string<'a>(
        &'a self,
        key: &'a str,
        value: &str,
        ttl: Option<Duration>,
    ) -> BoxFuture<'a, Result<(), BoxError>> {
        self.set_bytes(key, value.as_bytes().to_vec(), ttl)
    }

    #[cfg(feature = "serde")]
    fn get<'a, T>(&'a self, key: &'a str) -> BoxFuture<'a, Result<Option<T>, BoxError>>
    where
        T: serde::de::DeserializeOwned + Send + 'a,
    {
        Box::pin(async move {
            match self.get_bytes(key).await? {
                Some(bytes) => Ok(Some(serde_json::from_slice(&bytes)?)),
                None => Ok(None),
            }
        })
    }

    #[cfg(feature = "serde")]
    fn set<'a, T>(&'a self, key: &'a str, value: &T) -> BoxFuture<'a, Result<(), BoxError>>
    where
        T: serde::Serialize + ?Sized,
    {
        self.set_with_ttl(key, value, None)
    }

    #[cfg(feature = "serde")]
    fn set_with_ttl<'a, T>(
        &'a self,
        key: &'a str,
        value: &T,
        ttl: Option<Duration>,
    ) -> BoxFuture<'a, Result<(), BoxError>>
    where
        T: serde::Serialize + ?Sized,
    {
        match serde_json::to_vec(value) {
            Ok(bytes) => self.set_bytes(key, bytes, ttl),
            Err(error) => Box::pin(async move { Err(error.into()) }),
        }
    }
}

impl<C: Cache + ?Sized> CacheExt for C {}

impl GraphBuilder {
    pub fn use_cache_backend<C, Fut>(
        &mut self,
        connect: impl Fn() -> Fut + Send + Sync + 'static,
    ) -> &mut Self
    where
        C: Cache + 'static,
        Fut: Future<Output = Result<C, BoxError>> + Send + 'static,
    {
        self.async_factory::<C, (), BoxError, _>(move |()| connect());
        self.bind::<dyn Cache, C>(|cache: Arc<C>| -> Arc<dyn Cache> { cache })
    }

    pub fn use_memory_cache(&mut self) -> &mut Self {
        self.factory::<MemoryCache, (), Infallible>(|()| Ok(MemoryCache::new()));
        self.bind::<dyn Cache, MemoryCache>(|cache: Arc<MemoryCache>| -> Arc<dyn Cache> { cache })
    }

    #[cfg(feature = "cache-redis")]
    pub fn use_redis_cache(&mut self, url: impl Into<String>) -> &mut Self {
        let url = url.into();
        self.use_cache_backend(move || {
            let url = url.clone();
            async move { RedisCache::connect(&url).await }
        })
    }

    #[cfg(feature = "cache-memcached")]
    pub fn use_memcached_cache(&mut self, url: impl Into<String>) -> &mut Self {
        let url = url.into();
        self.use_cache_backend(move || {
            let url = url.clone();
            async move { MemcachedCache::connect(&url).await }
        })
    }

    #[cfg(feature = "cache-fjall")]
    pub fn use_fjall_cache(&mut self, path: impl Into<std::path::PathBuf>) -> &mut Self {
        let path = path.into();
        self.use_cache_backend(move || {
            let opened = FjallCache::open(&path);
            async move { opened }
        })
    }

    #[cfg(feature = "serde")]
    pub fn use_cache(&mut self, settings: CacheSettings) -> &mut Self {
        let settings = Arc::new(settings);
        self.async_factory_arc::<dyn Cache, (), BoxError, _>(move |()| {
            let settings = Arc::clone(&settings);
            async move { settings.connect().await }
        })
    }

    #[cfg(feature = "config")]
    pub fn use_cache_from_config(&mut self, path: &str) -> &mut Self {
        let path = path.to_string();
        self.async_factory_arc::<dyn Cache, (Arc<crate::config::Config>,), BoxError, _>(
            move |(config,)| {
                let settings = config.get::<CacheSettings>(&path);
                async move { settings?.connect().await }
            },
        )
    }
}
