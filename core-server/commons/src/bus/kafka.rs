use super::stream::StreamSubscription;
use super::{Message, MessageBus, Subscription};
use crate::di::{BoxError, BoxFuture};
use futures_util::StreamExt;
use rskafka::client::consumer::{StartOffset, StreamConsumerBuilder};
use rskafka::client::partition::{Compression, PartitionClient, UnknownTopicHandling};
use rskafka::client::{Client, ClientBuilder};
use rskafka::record::Record;
use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;
use tokio::sync::Mutex;

const PARTITION: i32 = 0;
const MAX_WAIT_MS: i32 = 500;
const CREATE_TIMEOUT_MS: i32 = 5_000;

pub struct KafkaBus {
    client: Client,
    partitions: Mutex<HashMap<String, Arc<PartitionClient>>>,
}

impl KafkaBus {
    pub async fn connect(brokers: Vec<String>) -> Result<Self, BoxError> {
        Ok(Self {
            client: ClientBuilder::new(brokers).build().await?,
            partitions: Mutex::new(HashMap::new()),
        })
    }

    async fn partition(&self, topic: &str) -> Result<Arc<PartitionClient>, BoxError> {
        let mut partitions = self.partitions.lock().await;
        if let Some(client) = partitions.get(topic) {
            return Ok(Arc::clone(client));
        }
        let known = self
            .client
            .partition_client(topic.to_string(), PARTITION, UnknownTopicHandling::Error)
            .await;
        let client = match known {
            Ok(client) => client,
            Err(_) => {
                let _ = self
                    .client
                    .controller_client()?
                    .create_topic(topic, 1, 1, CREATE_TIMEOUT_MS)
                    .await;
                self.client
                    .partition_client(topic.to_string(), PARTITION, UnknownTopicHandling::Retry)
                    .await?
            }
        };
        let client = Arc::new(client);
        partitions.insert(topic.to_string(), Arc::clone(&client));
        Ok(client)
    }
}

impl MessageBus for KafkaBus {
    fn publish<'a>(&'a self, topic: &'a str, payload: Vec<u8>) -> BoxFuture<'a, Result<(), BoxError>> {
        Box::pin(async move {
            let partition = self.partition(topic).await?;
            let record = Record {
                key: None,
                value: Some(payload),
                headers: BTreeMap::new(),
                timestamp: chrono::Utc::now(),
            };
            partition.produce(vec![record], Compression::NoCompression).await?;
            Ok(())
        })
    }

    fn subscribe<'a>(
        &'a self,
        topic: &'a str,
    ) -> BoxFuture<'a, Result<Box<dyn Subscription>, BoxError>> {
        Box::pin(async move {
            let partition = self.partition(topic).await?;
            let name: Arc<str> = Arc::from(topic);
            let stream = StreamConsumerBuilder::new(partition, StartOffset::Latest)
                .with_max_wait_ms(MAX_WAIT_MS)
                .build()
                .filter_map(move |item| {
                    let name = Arc::clone(&name);
                    async move {
                        let (record, _) = item.ok()?;
                        Some(Message::new(name, record.record.value.unwrap_or_default()))
                    }
                });
            Ok(StreamSubscription::boxed(topic, stream))
        })
    }
}
