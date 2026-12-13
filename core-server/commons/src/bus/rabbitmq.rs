use super::stream::StreamSubscription;
use super::{Message, MessageBus, Subscription};
use crate::di::{BoxError, BoxFuture};
use futures_util::StreamExt;
use lapin::options::{
    BasicConsumeOptions, BasicPublishOptions, ExchangeDeclareOptions, QueueBindOptions,
    QueueDeclareOptions,
};
use lapin::types::FieldTable;
use lapin::{BasicProperties, Channel, Connection, ConnectionProperties, ExchangeKind};
use std::collections::HashSet;
use std::sync::Arc;
use tokio::sync::Mutex;

pub struct RabbitMqBus {
    connection: Connection,
    channel: Channel,
    declared: Mutex<HashSet<String>>,
}

impl RabbitMqBus {
    pub async fn connect(url: &str) -> Result<Self, BoxError> {
        let connection = Connection::connect(url, ConnectionProperties::default()).await?;
        let channel = connection.create_channel().await?;
        Ok(Self {
            connection,
            channel,
            declared: Mutex::new(HashSet::new()),
        })
    }

    async fn declare(channel: &Channel, topic: &str) -> Result<(), BoxError> {
        channel
            .exchange_declare(
                topic.into(),
                ExchangeKind::Fanout,
                ExchangeDeclareOptions::default(),
                FieldTable::default(),
            )
            .await?;
        Ok(())
    }

    async fn ensure_exchange(&self, topic: &str) -> Result<(), BoxError> {
        let mut declared = self.declared.lock().await;
        if !declared.contains(topic) {
            Self::declare(&self.channel, topic).await?;
            declared.insert(topic.to_string());
        }
        Ok(())
    }
}

impl MessageBus for RabbitMqBus {
    fn publish<'a>(&'a self, topic: &'a str, payload: Vec<u8>) -> BoxFuture<'a, Result<(), BoxError>> {
        Box::pin(async move {
            self.ensure_exchange(topic).await?;
            self.channel
                .basic_publish(
                    topic.into(),
                    "".into(),
                    BasicPublishOptions::default(),
                    &payload,
                    BasicProperties::default(),
                )
                .await?
                .await?;
            Ok(())
        })
    }

    fn subscribe<'a>(
        &'a self,
        topic: &'a str,
    ) -> BoxFuture<'a, Result<Box<dyn Subscription>, BoxError>> {
        Box::pin(async move {
            let channel = self.connection.create_channel().await?;
            Self::declare(&channel, topic).await?;
            let queue = channel
                .queue_declare(
                    "".into(),
                    QueueDeclareOptions {
                        exclusive: true,
                        auto_delete: true,
                        ..QueueDeclareOptions::default()
                    },
                    FieldTable::default(),
                )
                .await?;
            channel
                .queue_bind(
                    queue.name().clone(),
                    topic.into(),
                    "".into(),
                    QueueBindOptions::default(),
                    FieldTable::default(),
                )
                .await?;
            let consumer = channel
                .basic_consume(
                    queue.name().clone(),
                    "".into(),
                    BasicConsumeOptions {
                        no_ack: true,
                        ..BasicConsumeOptions::default()
                    },
                    FieldTable::default(),
                )
                .await?;
            let name: Arc<str> = Arc::from(topic);
            let stream = consumer.filter_map(move |delivery| {
                let name = Arc::clone(&name);
                let _keep = &channel;
                async move { delivery.ok().map(|d| Message::new(name, d.data)) }
            });
            Ok(StreamSubscription::boxed(topic, stream))
        })
    }
}
