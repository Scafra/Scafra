use std::{
    collections::{BTreeMap, HashMap},
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};

use async_trait::async_trait;
use tokio::sync::watch;

use crate::{
    broker::{Delivery, Receipt, Subscriber, Subscription},
    Broker, BrokerError, Envelope,
};

/// Keeps messages in the process, for tests and for a start without a broker.
/// They are gone when it stops. With the outbox, a message stays in the
/// database until every function with `#[on_message]` has handled it, and the
/// next start sends it again.
#[derive(Clone, Default)]
pub struct MemoryBroker(Arc<Shared>);

struct Shared {
    topics: Mutex<HashMap<String, Topic>>,
    changed: watch::Sender<u64>,
}

impl Default for Shared {
    fn default() -> Self {
        Self {
            topics: Mutex::default(),
            changed: watch::Sender::new(0),
        }
    }
}

#[derive(Default)]
struct Topic {
    /// The number of messages that are gone from the beginning.
    first: usize,
    messages: std::collections::VecDeque<Envelope>,
    groups: HashMap<String, Group>,
}

#[derive(Default)]
struct Group {
    next: usize,
    /// Taken, and not confirmed yet.
    taken: BTreeMap<usize, Envelope>,
    /// Given back.
    again: BTreeMap<usize, Envelope>,
}

/// Older messages are dropped, because nothing else limits the memory.
pub(crate) const LENGTH: usize = 10_000;

impl Shared {
    fn topics(&self) -> MutexGuard<'_, HashMap<String, Topic>> {
        self.topics.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn change<T>(&self, work: impl FnOnce(&mut HashMap<String, Topic>) -> T) -> T {
        let result = work(&mut self.topics());
        self.changed
            .send_modify(|version| *version = version.wrapping_add(1));
        result
    }
}

impl MemoryBroker {
    /// Whether every group has handled everything.
    pub(crate) fn is_idle(&self) -> bool {
        self.0.topics().values().all(|topic| {
            let end = topic.first + topic.messages.len();
            topic
                .groups
                .values()
                .all(|group| group.next >= end && group.taken.is_empty() && group.again.is_empty())
        })
    }

    pub(crate) fn changes(&self) -> watch::Receiver<u64> {
        self.0.changed.subscribe()
    }
}

#[async_trait]
impl Broker for MemoryBroker {
    fn system(&self) -> &'static str {
        "memory"
    }

    async fn connect(&self) -> Result<(), BrokerError> {
        Ok(())
    }

    async fn create_topic(&self, _topic: &str) -> Result<(), BrokerError> {
        Ok(())
    }

    async fn send(&self, messages: &[Envelope]) -> Vec<Result<(), BrokerError>> {
        self.0.change(|topics| {
            for message in messages {
                let topic = topics.entry(message.topic.clone()).or_default();
                if topic.messages.len() == LENGTH {
                    topic.messages.pop_front();
                    topic.first += 1;
                }
                topic.messages.push_back(message.clone());
            }
        });
        messages.iter().map(|_| Ok(())).collect()
    }

    async fn subscribe(
        &self,
        subscription: &Subscription,
    ) -> Result<Box<dyn Subscriber>, BrokerError> {
        self.0.change(|topics| {
            let topic = topics.entry(subscription.topic.clone()).or_default();
            topic.groups.entry(subscription.group.clone()).or_default();
        });
        Ok(Box::new(Reader {
            shared: Arc::clone(&self.0),
            changed: self.0.changed.subscribe(),
            subscription: subscription.clone(),
        }))
    }

    async fn is_healthy(&self) -> bool {
        true
    }
}

struct Reader {
    shared: Arc<Shared>,
    changed: watch::Receiver<u64>,
    subscription: Subscription,
}

impl Reader {
    fn take(&self) -> Option<Delivery> {
        let mut topics = self.shared.topics();
        let topic = topics.get_mut(&self.subscription.topic)?;
        let group = topic.groups.get_mut(&self.subscription.group)?;
        let (place, message) = match group.again.pop_first() {
            Some(found) => found,
            None => {
                let place = group.next.max(topic.first);
                let message = topic.messages.get(place - topic.first)?.clone();
                group.next = place + 1;
                (place, message)
            }
        };
        group.taken.insert(place, message.clone());
        Some(Delivery {
            message,
            receipt: Box::new(Taken {
                shared: Arc::clone(&self.shared),
                subscription: self.subscription.clone(),
                place,
                confirmed: false,
            }),
        })
    }
}

#[async_trait]
impl Subscriber for Reader {
    async fn next(&mut self) -> Result<Delivery, BrokerError> {
        loop {
            self.changed.mark_unchanged();
            if let Some(delivery) = self.take() {
                return Ok(delivery);
            }
            // The sender lives as long as `self`.
            let _ = self.changed.changed().await;
        }
    }
}

struct Taken {
    shared: Arc<Shared>,
    subscription: Subscription,
    place: usize,
    confirmed: bool,
}

impl Taken {
    fn end(&self) {
        self.shared.change(|topics| {
            let group = topics
                .get_mut(&self.subscription.topic)
                .and_then(|topic| topic.groups.get_mut(&self.subscription.group));
            if let Some(group) = group {
                if let Some(message) = group.taken.remove(&self.place) {
                    if !self.confirmed {
                        group.again.insert(self.place, message);
                    }
                }
            }
        });
    }
}

#[async_trait]
impl Receipt for Taken {
    async fn confirm(mut self: Box<Self>) -> Result<(), BrokerError> {
        self.confirmed = true;
        Ok(())
    }
}

impl Drop for Taken {
    fn drop(&mut self) {
        self.end();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn subscription(group: &str) -> Subscription {
        Subscription {
            topic: "t".into(),
            group: group.into(),
            concurrency: 1,
        }
    }

    #[tokio::test]
    async fn a_message_is_delivered_again_until_it_is_confirmed() {
        let broker = MemoryBroker::default();
        broker.send(&[Envelope::new("t", b"1".to_vec())]).await;
        broker.send(&[Envelope::new("t", b"2".to_vec())]).await;
        let mut first = broker.subscribe(&subscription("a")).await.unwrap();
        let one = first.next().await.unwrap();
        let two = first.next().await.unwrap();
        assert_eq!(
            (&one.message.body[..], &two.message.body[..]),
            (&b"1"[..], &b"2"[..])
        );
        drop(one);
        two.receipt.confirm().await.unwrap();
        assert!(!broker.is_idle());
        let again = first.next().await.unwrap();
        assert_eq!(again.message.body, b"1");
        again.receipt.confirm().await.unwrap();
        assert!(broker.is_idle());

        // Another group gets all of them.
        let mut other = broker.subscribe(&subscription("b")).await.unwrap();
        assert_eq!(other.next().await.unwrap().message.body, b"1");
    }
}
