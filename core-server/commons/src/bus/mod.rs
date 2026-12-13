mod memory;
#[cfg(feature = "bus-kafka")]
mod kafka;
#[cfg(feature = "bus-nats")]
mod nats;
#[cfg(feature = "bus-rabbitmq")]
mod rabbitmq;
#[cfg(feature = "bus-redis")]
mod redis;
#[cfg(feature = "serde")]
mod settings;
#[cfg(any(
    feature = "bus-redis",
    feature = "bus-nats",
    feature = "bus-kafka",
    feature = "bus-rabbitmq"
))]
mod stream;

#[cfg(feature = "bus-kafka")]
pub use kafka::KafkaBus;
pub use memory::{DEFAULT_CAPACITY, MemoryBus, MemorySubscription};
#[cfg(feature = "bus-nats")]
pub use nats::NatsBus;
#[cfg(feature = "bus-rabbitmq")]
pub use rabbitmq::RabbitMqBus;
#[cfg(feature = "bus-redis")]
pub use self::redis::{RedisBus, RedisStreamBus};
#[cfg(feature = "serde")]
pub use settings::BusSettings;

use crate::di::{BoxError, BoxFuture, GraphBuilder};
use std::convert::Infallible;
use std::future::Future;
use std::sync::Arc;

#[derive(Debug, Clone)]
pub struct Message {
    pub topic: Arc<str>,
    pub payload: Arc<[u8]>,
}

impl Message {
    pub fn new(topic: impl Into<Arc<str>>, payload: impl Into<Arc<[u8]>>) -> Self {
        Self {
            topic: topic.into(),
            payload: payload.into(),
        }
    }

    pub fn text(&self) -> Option<&str> {
        std::str::from_utf8(&self.payload).ok()
    }

    #[cfg(feature = "serde")]
    pub fn json<T: serde::de::DeserializeOwned>(&self) -> Result<T, BoxError> {
        Ok(serde_json::from_slice(&self.payload)?)
    }
}

pub trait Subscription: Send {
    fn topic(&self) -> &str;

    fn recv(&mut self) -> BoxFuture<'_, Option<Message>>;

    fn missed(&self) -> u64 {
        0
    }
}

pub trait MessageBus: Send + Sync {
    fn publish<'a>(&'a self, topic: &'a str, payload: Vec<u8>) -> BoxFuture<'a, Result<(), BoxError>>;

    fn subscribe<'a>(
        &'a self,
        topic: &'a str,
    ) -> BoxFuture<'a, Result<Box<dyn Subscription>, BoxError>>;
}

pub trait MessageBusExt: MessageBus {
    fn publish_str<'a>(&'a self, topic: &'a str, text: &str) -> BoxFuture<'a, Result<(), BoxError>> {
        self.publish(topic, text.as_bytes().to_vec())
    }

    #[cfg(feature = "serde")]
    fn publish_json<'a, T>(&'a self, topic: &'a str, value: &T) -> BoxFuture<'a, Result<(), BoxError>>
    where
        T: serde::Serialize + ?Sized,
    {
        match serde_json::to_vec(value) {
            Ok(bytes) => self.publish(topic, bytes),
            Err(error) => Box::pin(async move { Err(error.into()) }),
        }
    }
}

impl<B: MessageBus + ?Sized> MessageBusExt for B {}

impl GraphBuilder {
    pub fn use_bus_backend<B, Fut>(
        &mut self,
        connect: impl Fn() -> Fut + Send + Sync + 'static,
    ) -> &mut Self
    where
        B: MessageBus + 'static,
        Fut: Future<Output = Result<B, BoxError>> + Send + 'static,
    {
        self.async_factory::<B, (), BoxError, _>(move |()| connect());
        self.bind::<dyn MessageBus, B>(|bus: Arc<B>| -> Arc<dyn MessageBus> { bus })
    }

    pub fn use_memory_bus(&mut self) -> &mut Self {
        self.use_memory_bus_with_capacity(DEFAULT_CAPACITY)
    }

    pub fn use_memory_bus_with_capacity(&mut self, capacity: usize) -> &mut Self {
        self.factory::<MemoryBus, (), Infallible>(move |()| Ok(MemoryBus::with_capacity(capacity)));
        self.bind::<dyn MessageBus, MemoryBus>(|bus: Arc<MemoryBus>| -> Arc<dyn MessageBus> { bus })
    }

    #[cfg(feature = "bus-redis")]
    pub fn use_redis_bus(&mut self, url: impl Into<String>) -> &mut Self {
        let url = url.into();
        self.use_bus_backend(move || {
            let url = url.clone();
            async move { RedisBus::connect(&url).await }
        })
    }

    #[cfg(feature = "bus-redis")]
    pub fn use_redis_stream_bus(&mut self, url: impl Into<String>, max_len: Option<usize>) -> &mut Self {
        let url = url.into();
        self.use_bus_backend(move || {
            let url = url.clone();
            async move { RedisStreamBus::connect(&url, max_len).await }
        })
    }

    #[cfg(feature = "bus-nats")]
    pub fn use_nats_bus(&mut self, url: impl Into<String>) -> &mut Self {
        let url = url.into();
        self.use_bus_backend(move || {
            let url = url.clone();
            async move { NatsBus::connect(&url).await }
        })
    }

    #[cfg(feature = "bus-kafka")]
    pub fn use_kafka_bus(&mut self, brokers: Vec<String>) -> &mut Self {
        self.use_bus_backend(move || {
            let brokers = brokers.clone();
            async move { KafkaBus::connect(brokers).await }
        })
    }

    #[cfg(feature = "bus-rabbitmq")]
    pub fn use_rabbitmq_bus(&mut self, url: impl Into<String>) -> &mut Self {
        let url = url.into();
        self.use_bus_backend(move || {
            let url = url.clone();
            async move { RabbitMqBus::connect(&url).await }
        })
    }

    #[cfg(feature = "serde")]
    pub fn use_bus(&mut self, settings: BusSettings) -> &mut Self {
        let settings = Arc::new(settings);
        self.async_factory_arc::<dyn MessageBus, (), BoxError, _>(move |()| {
            let settings = Arc::clone(&settings);
            async move { settings.connect().await }
        })
    }

    #[cfg(feature = "config")]
    pub fn use_bus_from_config(&mut self, path: &str) -> &mut Self {
        let path = path.to_string();
        self.async_factory_arc::<dyn MessageBus, (Arc<crate::config::Config>,), BoxError, _>(
            move |(config,)| {
                let settings = config.get::<BusSettings>(&path);
                async move { settings?.connect().await }
            },
        )
    }
}
