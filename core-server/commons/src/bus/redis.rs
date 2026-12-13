use super::stream::StreamSubscription;
use super::{Message, MessageBus, Subscription};
use crate::di::{BoxError, BoxFuture};
use futures_util::StreamExt;
use redis::AsyncCommands;
use redis::aio::{ConnectionManager, MultiplexedConnection};
use redis::streams::{StreamMaxlen, StreamReadOptions, StreamReadReply};
use std::collections::VecDeque;
use std::sync::Arc;
use std::time::Duration;

const PAYLOAD_FIELD: &str = "payload";
const BLOCK_MS: usize = 5_000;
const BATCH: usize = 100;
const RETRY: Duration = Duration::from_secs(1);

pub struct RedisBus {
    client: redis::Client,
    connection: ConnectionManager,
}

impl RedisBus {
    pub async fn connect(url: &str) -> Result<Self, BoxError> {
        let (client, connection) = crate::redis_support::connect(url).await?;
        Ok(Self { client, connection })
    }
}

impl MessageBus for RedisBus {
    fn publish<'a>(&'a self, topic: &'a str, payload: Vec<u8>) -> BoxFuture<'a, Result<(), BoxError>> {
        let mut connection = self.connection.clone();
        Box::pin(async move {
            connection.publish::<_, _, usize>(topic, payload).await?;
            Ok(())
        })
    }

    fn subscribe<'a>(
        &'a self,
        topic: &'a str,
    ) -> BoxFuture<'a, Result<Box<dyn Subscription>, BoxError>> {
        Box::pin(async move {
            let mut pubsub = self.client.get_async_pubsub().await?;
            pubsub.subscribe(topic).await?;
            let stream = pubsub.into_on_message().map(|message| {
                Message::new(message.get_channel_name(), message.get_payload_bytes())
            });
            Ok(StreamSubscription::boxed(topic, stream))
        })
    }
}

pub struct RedisStreamBus {
    client: redis::Client,
    connection: ConnectionManager,
    max_len: Option<usize>,
}

impl RedisStreamBus {
    pub async fn connect(url: &str, max_len: Option<usize>) -> Result<Self, BoxError> {
        let (client, connection) = crate::redis_support::connect(url).await?;
        Ok(Self {
            client,
            connection,
            max_len,
        })
    }
}

struct StreamCursor {
    connection: MultiplexedConnection,
    topic: Arc<str>,
    last_id: String,
    buffer: VecDeque<Message>,
}

impl StreamCursor {
    async fn next(mut self) -> Option<(Message, Self)> {
        loop {
            if let Some(message) = self.buffer.pop_front() {
                return Some((message, self));
            }
            let options = StreamReadOptions::default().block(BLOCK_MS).count(BATCH);
            let reply: Result<Option<StreamReadReply>, _> = self
                .connection
                .xread_options(&[&*self.topic], &[&self.last_id], &options)
                .await;
            match reply {
                Ok(Some(reply)) => {
                    for entry in reply.keys.into_iter().flat_map(|key| key.ids) {
                        let payload: Vec<u8> = entry.get(PAYLOAD_FIELD).unwrap_or_default();
                        self.last_id = entry.id;
                        self.buffer
                            .push_back(Message::new(Arc::clone(&self.topic), payload));
                    }
                }
                Ok(None) => {}
                Err(_) => tokio::time::sleep(RETRY).await,
            }
        }
    }
}

impl MessageBus for RedisStreamBus {
    fn publish<'a>(&'a self, topic: &'a str, payload: Vec<u8>) -> BoxFuture<'a, Result<(), BoxError>> {
        let mut connection = self.connection.clone();
        let max_len = self.max_len;
        Box::pin(async move {
            let items = [(PAYLOAD_FIELD, payload)];
            match max_len {
                Some(len) => {
                    connection
                        .xadd_maxlen::<_, _, _, _, Option<String>>(
                            topic,
                            StreamMaxlen::Approx(len),
                            "*",
                            &items,
                        )
                        .await?;
                }
                None => {
                    connection
                        .xadd::<_, _, _, _, Option<String>>(topic, "*", &items)
                        .await?;
                }
            }
            Ok(())
        })
    }

    fn subscribe<'a>(
        &'a self,
        topic: &'a str,
    ) -> BoxFuture<'a, Result<Box<dyn Subscription>, BoxError>> {
        Box::pin(async move {
            let connection = self.client.get_multiplexed_async_connection().await?;
            let cursor = StreamCursor {
                connection,
                topic: Arc::from(topic),
                last_id: "$".to_string(),
                buffer: VecDeque::new(),
            };
            let stream = futures_util::stream::unfold(cursor, StreamCursor::next);
            Ok(StreamSubscription::boxed(topic, stream))
        })
    }
}
