#![forbid(unsafe_code)]

extern crate self as unvs_commons;

pub mod bus;
pub mod cache;
#[cfg(feature = "config")]
pub mod config;
#[cfg(feature = "db")]
pub mod db;
pub mod di;
#[cfg(any(feature = "cache-redis", feature = "bus-redis"))]
mod redis_support;

pub use bus::{MemoryBus, MemorySubscription, Message, MessageBus, MessageBusExt, Subscription};
#[cfg(feature = "bus-kafka")]
pub use bus::KafkaBus;
#[cfg(feature = "bus-nats")]
pub use bus::NatsBus;
#[cfg(feature = "bus-rabbitmq")]
pub use bus::RabbitMqBus;
#[cfg(feature = "bus-redis")]
pub use bus::{RedisBus, RedisStreamBus};
#[cfg(feature = "serde")]
pub use bus::BusSettings;
pub use cache::{Cache, CacheExt, MemoryCache};
#[cfg(feature = "cache-fjall")]
pub use cache::FjallCache;
#[cfg(feature = "cache-memcached")]
pub use cache::MemcachedCache;
#[cfg(feature = "cache-redis")]
pub use cache::RedisCache;
#[cfg(feature = "serde")]
pub use cache::CacheSettings;
#[cfg(feature = "config")]
pub use config::{Config, ConfigError, ConfigLoader, Secret};
#[cfg(feature = "db")]
pub use db::{Db, DbOptions, DbSettings, Provider, Session};
#[cfg(feature = "db")]
pub use dx;
pub use di::*;
