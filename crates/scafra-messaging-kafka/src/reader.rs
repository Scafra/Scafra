//! Reads one topic as a member of a group.

use std::{
    collections::{BTreeSet, HashMap, VecDeque},
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, Mutex, MutexGuard, PoisonError,
    },
    time::Duration,
};

use async_trait::async_trait;
use rdkafka::{
    config::ClientConfig,
    consumer::{BaseConsumer, CommitMode, Consumer, ConsumerContext, Rebalance, StreamConsumer},
    message::{BorrowedMessage, Headers, Message},
    ClientContext, Offset, TopicPartitionList,
};
use scafra_messaging::{BrokerError, Delivery, Envelope, Receipt, Subscriber, Subscription};
use tokio::sync::{mpsc, watch};

use crate::failed;

type Reader = StreamConsumer<Context>;

/// How far this instance is in each partition that it has.
#[derive(Default)]
struct Progress(Mutex<HashMap<i32, Partition>>);

struct Partition {
    /// A partition can go to another instance and come back.
    since: u64,
    /// Read, and not confirmed.
    open: BTreeSet<i64>,
    /// After the last one that was read.
    next: i64,
}

impl Progress {
    fn all(&self) -> MutexGuard<'_, HashMap<i32, Partition>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Answers with the visit that the message belongs to.
    fn begin(&self, partition: i32, offset: i64) -> u64 {
        static VISITS: AtomicU64 = AtomicU64::new(0);
        let mut all = self.all();
        let partition = all.entry(partition).or_insert_with(|| Partition {
            since: VISITS.fetch_add(1, Ordering::Relaxed),
            open: BTreeSet::new(),
            next: offset,
        });
        partition.open.insert(offset);
        partition.next = partition.next.max(offset + 1);
        partition.since
    }

    /// Everything before the answer is done. `None` when the partition belongs
    /// to another instance now.
    fn end(&self, partition: i32, offset: i64, since: u64) -> Option<i64> {
        let mut all = self.all();
        let partition = all.get_mut(&partition)?;
        if partition.since != since {
            return None;
        }
        partition.open.remove(&offset);
        Some(partition.open.first().copied().unwrap_or(partition.next))
    }
}

struct Context(Arc<Progress>);

impl ClientContext for Context {}

impl ConsumerContext for Context {
    fn pre_rebalance(&self, _: &BaseConsumer<Self>, rebalance: &Rebalance<'_>) {
        if let Rebalance::Assign(list) | Rebalance::Revoke(list) = rebalance {
            let mut all = self.0.all();
            for element in list.elements() {
                all.remove(&element.partition());
            }
        }
    }
}

/// Names that the producer does not know.
pub(crate) fn is_only_for_consumers(name: &str) -> bool {
    [
        "group.",
        "session.",
        "heartbeat.",
        "fetch.",
        "auto.",
        "max.poll.",
        "queued.",
        "isolation.",
        "partition.assignment.",
    ]
    .iter()
    .any(|start| name.starts_with(start))
}

pub(crate) fn open(
    config: &ClientConfig,
    subscription: &Subscription,
) -> Result<Box<dyn Subscriber>, BrokerError> {
    let mut own = ClientConfig::new();
    own.set("auto.offset.reset", "earliest")
        .set("partition.assignment.strategy", "cooperative-sticky");
    for (name, value) in config.config_map() {
        own.set(name.to_owned(), value.to_owned());
    }
    own.set("group.id", &subscription.group)
        // Offsets are stored when a message is done, and committed soon after.
        .set("enable.auto.offset.store", "false")
        .set("enable.auto.commit", "true")
        .set("auto.commit.interval.ms", "1000");
    let progress = Arc::new(Progress::default());
    let consumer: Reader = own
        .create_with_context(Context(Arc::clone(&progress)))
        .map_err(|error| BrokerError::Settings(format!("kafka: {error}")))?;
    consumer.subscribe(&[&subscription.topic]).map_err(failed)?;
    let consumer = Arc::new(consumer);
    let (sender, receiver) = mpsc::channel(1);
    let stopping = watch::Sender::new(false);
    let task = Task {
        consumer: Arc::clone(&consumer),
        progress,
        sender,
        stopping: stopping.subscribe(),
    };
    tokio::spawn(task.run());
    Ok(Box::new(Kept {
        consumer,
        receiver,
        stopping,
    }))
}

struct Kept {
    consumer: Arc<Reader>,
    receiver: mpsc::Receiver<Result<Delivery, BrokerError>>,
    stopping: watch::Sender<bool>,
}

#[async_trait]
impl Subscriber for Kept {
    async fn next(&mut self) -> Result<Delivery, BrokerError> {
        self.receiver
            .recv()
            .await
            .unwrap_or_else(|| Err(BrokerError::unavailable("the consumer stopped")))
    }

    async fn close(self: Box<Self>) {
        self.stopping.send_replace(true);
        let consumer = self.consumer;
        // Both wait for the server.
        let closed = tokio::task::spawn_blocking(move || {
            if let Err(error) = consumer.commit_consumer_state(CommitMode::Sync) {
                // Also when there is nothing to commit.
                tracing::debug!(%error, "the last offsets were not committed");
            }
            drop(consumer);
        });
        let _ = closed.await;
    }
}

/// Calls Kafka all the time, also while every message is being handled. A
/// member of a group that does not is taken out of it.
struct Task {
    consumer: Arc<Reader>,
    progress: Arc<Progress>,
    sender: mpsc::Sender<Result<Delivery, BrokerError>>,
    stopping: watch::Receiver<bool>,
}

impl Task {
    async fn run(mut self) {
        let mut stopping = self.stopping.clone();
        tokio::select! {
            () = self.read() => {}
            _ = stopping.wait_for(|stopping| *stopping) => {}
        }
        self.stopping.mark_unchanged();
    }

    async fn read(&self) {
        let mut waiting = VecDeque::new();
        loop {
            match self.consumer.recv().await {
                Ok(message) => waiting.push_back(self.delivery(&message)),
                Err(error) => {
                    if let rdkafka::error::KafkaError::Global(code) = &error {
                        if *code == rdkafka::types::RDKafkaErrorCode::Fatal {
                            let _ = self.sender.send(Err(failed(error))).await;
                            return;
                        }
                    }
                    // The client connects again by itself.
                    tracing::warn!(%error, "Kafka has a problem");
                    continue;
                }
            }
            if !self.hand_over(&mut waiting).await {
                return;
            }
        }
    }

    /// `false` when nobody listens any more.
    async fn hand_over(&self, waiting: &mut VecDeque<Delivery>) -> bool {
        let mut paused = false;
        while !waiting.is_empty() {
            let place = if paused {
                tokio::select! {
                    place = self.sender.reserve() => Some(place),
                    message = self.consumer.recv() => {
                        // From a partition that came in the meantime.
                        if let Ok(message) = message {
                            waiting.push_back(self.delivery(&message));
                            self.pause(true);
                        }
                        None
                    }
                }
            } else {
                let place = self.sender.reserve();
                let place = tokio::time::timeout(Duration::from_secs(1), place).await;
                if place.is_err() {
                    paused = true;
                    self.pause(true);
                }
                place.ok()
            };
            match place {
                Some(Ok(place)) => {
                    if let Some(delivery) = waiting.pop_front() {
                        place.send(Ok(delivery));
                    }
                }
                Some(Err(_)) => return false,
                None => {}
            }
        }
        if paused {
            self.pause(false);
        }
        true
    }

    fn pause(&self, on: bool) {
        let result = self.consumer.assignment().and_then(|assignment| {
            if on {
                self.consumer.pause(&assignment)
            } else {
                self.consumer.resume(&assignment)
            }
        });
        if let Err(error) = result {
            tracing::warn!(%error, "Kafka could not be asked to wait");
        }
    }

    fn delivery(&self, message: &BorrowedMessage<'_>) -> Delivery {
        let (partition, offset) = (message.partition(), message.offset());
        let since = self.progress.begin(partition, offset);
        let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).into_owned();
        let headers = message.headers().into_iter().flat_map(|headers| {
            headers
                .iter()
                .filter_map(|header| Some((header.key.to_owned(), text(header.value?))))
        });
        let topic = message.topic();
        Delivery {
            message: Envelope::arrived(
                topic,
                message.key().map(text),
                headers,
                message.payload().unwrap_or_default().to_vec(),
                || format!("{topic}/{partition}/{offset}"),
            ),
            receipt: Box::new(Read {
                consumer: Arc::downgrade(&self.consumer),
                progress: Arc::clone(&self.progress),
                topic: topic.to_owned(),
                partition,
                offset,
                since,
            }),
        }
    }
}

struct Read {
    consumer: std::sync::Weak<Reader>,
    progress: Arc<Progress>,
    topic: String,
    partition: i32,
    offset: i64,
    since: u64,
}

#[async_trait]
impl Receipt for Read {
    async fn confirm(self: Box<Self>) -> Result<(), BrokerError> {
        let gone = || BrokerError::unavailable("another instance has the partition now");
        let next = self
            .progress
            .end(self.partition, self.offset, self.since)
            .ok_or_else(gone)?;
        let consumer = self.consumer.upgrade().ok_or_else(gone)?;
        let mut list = TopicPartitionList::new();
        list.add_partition_offset(&self.topic, self.partition, Offset::Offset(next))
            .map_err(failed)?;
        consumer.store_offsets(&list).map_err(failed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_offset_is_done_when_all_before_it_are() {
        let progress = Progress::default();
        let visit = progress.begin(0, 10);
        assert_eq!(progress.begin(0, 11), visit);
        progress.begin(0, 13);
        assert_eq!(progress.end(0, 11, visit), Some(10));
        assert_eq!(progress.end(0, 10, visit), Some(13));
        assert_eq!(progress.end(0, 13, visit), Some(14));

        // The partition was away, and begins again where it was committed.
        progress.all().remove(&0);
        let again = progress.begin(0, 13);
        assert_eq!(progress.end(0, 13, visit), None);
        assert_eq!(progress.end(0, 13, again), Some(14));
    }
}
