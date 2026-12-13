use super::stream::StreamSubscription;
use super::{Message, MessageBus, Subscription};
use crate::di::{BoxError, BoxFuture};
use futures_util::StreamExt;

#[derive(Clone)]
pub struct NatsBus {
    client: async_nats::Client,
}

impl NatsBus {
    pub async fn connect(url: &str) -> Result<Self, BoxError> {
        Ok(Self {
            client: async_nats::connect(url).await?,
        })
    }

    pub fn from_client(client: async_nats::Client) -> Self {
        Self { client }
    }

    pub fn client(&self) -> &async_nats::Client {
        &self.client
    }
}

impl MessageBus for NatsBus {
    fn publish<'a>(&'a self, topic: &'a str, payload: Vec<u8>) -> BoxFuture<'a, Result<(), BoxError>> {
        Box::pin(async move {
            self.client.publish(topic.to_string(), payload.into()).await?;
            Ok(())
        })
    }

    fn subscribe<'a>(
        &'a self,
        topic: &'a str,
    ) -> BoxFuture<'a, Result<Box<dyn Subscription>, BoxError>> {
        Box::pin(async move {
            let subscriber = self.client.subscribe(topic.to_string()).await?;
            let stream = subscriber
                .map(|message| Message::new(message.subject.as_str(), message.payload.to_vec()));
            Ok(StreamSubscription::boxed(topic, stream))
        })
    }
}
