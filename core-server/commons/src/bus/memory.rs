use super::{Message, MessageBus, Subscription};
use crate::di::{BoxError, BoxFuture};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use tokio::sync::broadcast;
use tokio::sync::broadcast::error::RecvError;

pub const DEFAULT_CAPACITY: usize = 1024;

pub struct MemoryBus {
    capacity: usize,
    topics: Mutex<HashMap<Arc<str>, broadcast::Sender<Message>>>,
}

impl Default for MemoryBus {
    fn default() -> Self {
        Self::with_capacity(DEFAULT_CAPACITY)
    }
}

impl MemoryBus {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_capacity(capacity: usize) -> Self {
        Self {
            capacity: capacity.max(1),
            topics: Mutex::new(HashMap::new()),
        }
    }

    pub fn subscribe_memory(&self, topic: &str) -> MemorySubscription {
        let mut topics = self.topics.lock().unwrap_or_else(|p| p.into_inner());
        let sender = match topics.get(topic) {
            Some(sender) => sender.clone(),
            None => {
                let (sender, _) = broadcast::channel(self.capacity);
                topics.insert(Arc::from(topic), sender.clone());
                sender
            }
        };
        MemorySubscription {
            topic: Arc::from(topic),
            receiver: sender.subscribe(),
            missed: 0,
        }
    }

    pub fn subscribers(&self, topic: &str) -> usize {
        let topics = self.topics.lock().unwrap_or_else(|p| p.into_inner());
        topics.get(topic).map_or(0, |s| s.receiver_count())
    }

    pub fn deliver(&self, topic: &str, payload: Vec<u8>) -> usize {
        let topics = self.topics.lock().unwrap_or_else(|p| p.into_inner());
        let Some((name, sender)) = topics.get_key_value(topic) else {
            return 0;
        };
        sender
            .send(Message::new(Arc::clone(name), payload))
            .unwrap_or(0)
    }
}

impl MessageBus for MemoryBus {
    fn publish<'a>(&'a self, topic: &'a str, payload: Vec<u8>) -> BoxFuture<'a, Result<(), BoxError>> {
        self.deliver(topic, payload);
        Box::pin(async { Ok(()) })
    }

    fn subscribe<'a>(
        &'a self,
        topic: &'a str,
    ) -> BoxFuture<'a, Result<Box<dyn Subscription>, BoxError>> {
        let subscription: Box<dyn Subscription> = Box::new(self.subscribe_memory(topic));
        Box::pin(async move { Ok(subscription) })
    }
}

pub struct MemorySubscription {
    topic: Arc<str>,
    receiver: broadcast::Receiver<Message>,
    missed: u64,
}

impl MemorySubscription {
    pub async fn next(&mut self) -> Option<Message> {
        loop {
            match self.receiver.recv().await {
                Ok(message) => return Some(message),
                Err(RecvError::Lagged(count)) => self.missed += count,
                Err(RecvError::Closed) => return None,
            }
        }
    }
}

impl Subscription for MemorySubscription {
    fn topic(&self) -> &str {
        &self.topic
    }

    fn recv(&mut self) -> BoxFuture<'_, Option<Message>> {
        Box::pin(self.next())
    }

    fn missed(&self) -> u64 {
        self.missed
    }
}
