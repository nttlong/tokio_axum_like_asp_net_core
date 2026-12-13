use super::{Message, Subscription};
use crate::di::BoxFuture;
use futures_util::{Stream, StreamExt};
use std::pin::Pin;
use std::sync::Arc;

pub(crate) struct StreamSubscription {
    topic: Arc<str>,
    stream: Pin<Box<dyn Stream<Item = Message> + Send>>,
}

impl StreamSubscription {
    pub(crate) fn boxed(
        topic: &str,
        stream: impl Stream<Item = Message> + Send + 'static,
    ) -> Box<dyn Subscription> {
        Box::new(Self {
            topic: Arc::from(topic),
            stream: Box::pin(stream),
        })
    }
}

impl Subscription for StreamSubscription {
    fn topic(&self) -> &str {
        &self.topic
    }

    fn recv(&mut self) -> BoxFuture<'_, Option<Message>> {
        Box::pin(self.stream.next())
    }
}
