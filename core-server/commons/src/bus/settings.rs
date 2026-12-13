use super::{MemoryBus, MessageBus};
use crate::di::BoxError;
use serde::Deserialize;
use std::sync::Arc;

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(tag = "provider", rename_all = "snake_case", deny_unknown_fields)]
pub enum BusSettings {
    Memory {
        #[serde(default)]
        capacity: Option<usize>,
    },
    Redis {
        url: String,
    },
    RedisStreams {
        url: String,
        #[serde(default)]
        max_len: Option<usize>,
    },
    Nats {
        url: String,
    },
    Kafka {
        brokers: Vec<String>,
    },
    Rabbitmq {
        url: String,
    },
}

impl BusSettings {
    pub async fn connect(&self) -> Result<Arc<dyn MessageBus>, BoxError> {
        match self {
            BusSettings::Memory { capacity } => Ok(Arc::new(MemoryBus::with_capacity(
                capacity.unwrap_or(super::DEFAULT_CAPACITY),
            ))),
            #[cfg(feature = "bus-redis")]
            BusSettings::Redis { url } => Ok(Arc::new(super::RedisBus::connect(url).await?)),
            #[cfg(feature = "bus-redis")]
            BusSettings::RedisStreams { url, max_len } => {
                Ok(Arc::new(super::RedisStreamBus::connect(url, *max_len).await?))
            }
            #[cfg(feature = "bus-nats")]
            BusSettings::Nats { url } => Ok(Arc::new(super::NatsBus::connect(url).await?)),
            #[cfg(feature = "bus-kafka")]
            BusSettings::Kafka { brokers } => {
                Ok(Arc::new(super::KafkaBus::connect(brokers.clone()).await?))
            }
            #[cfg(feature = "bus-rabbitmq")]
            BusSettings::Rabbitmq { url } => Ok(Arc::new(super::RabbitMqBus::connect(url).await?)),
            #[allow(unreachable_patterns)]
            other => Err(format!(
                "message bus provider {other:?} is not compiled in; enable the matching `bus-*` feature of unvs_commons"
            )
            .into()),
        }
    }
}
