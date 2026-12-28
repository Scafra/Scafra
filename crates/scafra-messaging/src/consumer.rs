//! Calls a function for each message in a topic.

use std::{
    collections::{HashMap, VecDeque},
    hash::{BuildHasher, BuildHasherDefault, DefaultHasher},
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        Arc, Mutex,
    },
    time::{Duration, Instant},
};

use scafra::{
    core::{BoxError, HookFuture},
    foundation::tracecontext,
    resilience::Rejected,
};
use serde::Serialize;
use tokio::{
    sync::{mpsc, OwnedSemaphorePermit, Semaphore},
    task::JoinSet,
};
use tracing::Instrument;

use crate::{
    message::RECEIVED,
    messages::{lock, Messages},
    Delivery, Envelope, Message, MessagingSettings, Receipt, Received, Subscription, Unusable,
};

/// Used by generated code.
#[doc(hidden)]
#[derive(Debug, Clone, Copy)]
pub struct Function {
    pub name: &'static str,
    pub group: Option<&'static str>,
    pub concurrency: usize,
    pub retries: Option<u32>,
    pub once: bool,
}

/// What a function with `#[on_message]` does.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ConsumerReport {
    /// The name of the function.
    pub name: &'static str,
    /// What it listens to.
    pub topic: String,
    /// Those with the same group share the messages.
    pub group: String,
    /// Whether the configuration lets it run.
    pub enabled: bool,
    /// Whether the broker sends messages now.
    pub connected: bool,
    /// How many messages it handles at the same time.
    pub concurrency: usize,
    /// How many it handles now.
    pub running: usize,
    /// How many it has handled.
    pub handled: u64,
    /// Calls that failed, also when the next one did not.
    pub failures: u64,
    /// Messages that were given up.
    pub dead: u64,
    /// Why a message was not handled the last time.
    pub last_error: Option<String>,
}

type Work = Box<dyn Fn(&Envelope) -> Result<HookFuture, serde_json::Error> + Send + Sync>;

pub(crate) struct Consumer {
    pub(crate) name: &'static str,
    pub(crate) subscription: Subscription,
    retries: u32,
    delay: Duration,
    /// `messaging.circuit_wait`, `circuit_wait_max_ms` and
    /// `circuit_wait_limit_ms`.
    circuit_wait: bool,
    longest_circuit_wait: Duration,
    circuit_wait_limit: Option<Duration>,
    /// How many may wait for a circuit beside the lanes.
    circuit_waiting: usize,
    #[cfg_attr(not(feature = "outbox"), allow(dead_code))]
    once: bool,
    on: AtomicBool,
    work: Work,
    report: Mutex<ConsumerReport>,
}

/// The group that shares the messages of a function.
pub(crate) fn group(
    settings: &MessagingSettings,
    application: &str,
    name: &str,
    written: Option<&str>,
) -> String {
    let own = settings.consumers.get(name);
    let group = own
        .and_then(|own| own.group.clone())
        .or(written.map(str::to_owned))
        .unwrap_or_else(|| format!("{application}.{name}"));
    format!("{}{group}", settings.prefix)
}

const LONGEST_DELAY: Duration = Duration::from_secs(60);
/// Whether the function did not run its call because a circuit is open: the
/// error or one of its sources is `Rejected::CircuitOpen`, as with
/// `ClientError::Rejected` of `scafra-client`. An error of your own that wraps
/// it with `#[error(transparent)]` hides it.
fn is_circuit_open(error: &(dyn std::error::Error + 'static)) -> bool {
    let mut next = Some(error);
    while let Some(error) = next {
        if matches!(error.downcast_ref(), Some(Rejected::CircuitOpen { .. })) {
            return true;
        }
        next = error.source();
    }
    false
}

/// A message that waits for a circuit, and where it stopped.
struct Paused {
    message: Arc<Envelope>,
    receipt: Box<dyn Receipt>,
    attempt: u32,
    /// How often it has waited.
    waits: u32,
    /// When it began to wait for circuits.
    waiting_since: Option<Instant>,
}

impl Consumer {
    pub(crate) fn new<M: Message>(
        function: Function,
        settings: &MessagingSettings,
        application: &str,
        work: impl Fn(Arc<M>) -> HookFuture + Send + Sync + 'static,
    ) -> Self {
        let own = settings.consumers.get(function.name);
        let subscription = Subscription {
            topic: format!("{}{}", settings.prefix, M::TOPIC),
            group: group(settings, application, function.name, function.group),
            concurrency: own
                .and_then(|own| own.concurrency)
                .unwrap_or(function.concurrency)
                .max(1),
        };
        let circuit_waiting = settings
            .circuit_waiting
            .unwrap_or(subscription.concurrency.saturating_mul(2));
        let report = Mutex::new(ConsumerReport {
            name: function.name,
            topic: subscription.topic.clone(),
            group: subscription.group.clone(),
            enabled: settings.consume,
            connected: false,
            concurrency: subscription.concurrency,
            running: 0,
            handled: 0,
            failures: 0,
            dead: 0,
            last_error: None,
        });
        Self {
            name: function.name,
            subscription,
            retries: own
                .and_then(|own| own.retries)
                .or(function.retries)
                .unwrap_or(settings.retries),
            delay: Duration::from_millis(settings.retry_delay_ms),
            circuit_wait: settings.circuit_wait,
            longest_circuit_wait: Duration::from_millis(settings.circuit_wait_max_ms),
            circuit_wait_limit: (settings.circuit_wait_limit_ms > 0)
                .then(|| Duration::from_millis(settings.circuit_wait_limit_ms)),
            circuit_waiting,
            once: function.once,
            on: AtomicBool::new(true),
            work: Box::new(move |message| Ok(work(Arc::new(message.read()?)))),
            report,
        }
    }

    pub(crate) fn turn_off(&self) {
        self.on.store(false, Ordering::Relaxed);
        self.update(|report| report.enabled = false);
    }

    pub(crate) fn is_on(&self) -> bool {
        self.on.load(Ordering::Relaxed)
    }

    pub(crate) fn report(&self) -> ConsumerReport {
        lock(&self.report).clone()
    }

    pub(crate) fn dead_topic(&self) -> String {
        let Subscription { topic, group, .. } = &self.subscription;
        format!("{topic}.{group}.dead")
    }

    fn update(&self, change: impl FnOnce(&mut ConsumerReport)) {
        change(&mut lock(&self.report));
    }

    /// Receives until the application stops.
    pub(crate) async fn follow(self: Arc<Self>, messages: &Messages) {
        let lanes = Lanes::start(&self, messages);
        let mut wait = Duration::from_millis(500);
        while !messages.is_stopping() {
            let result = self.receive(messages, &lanes, &mut wait).await;
            self.update(|report| report.connected = false);
            if let Err(error) = result {
                tracing::warn!(consumer = self.name, %error, ?wait, "no messages are received");
                self.update(|report| report.last_error = Some(error.to_string()));
            }
            if !messages.pause(wait).await {
                break;
            }
            wait = (wait * 2).min(Duration::from_secs(30));
        }
        lanes.finish().await;
    }

    async fn receive(
        &self,
        messages: &Messages,
        lanes: &Lanes,
        wait: &mut Duration,
    ) -> Result<(), crate::BrokerError> {
        let subscriber = async {
            messages
                .create_topic(&self.subscription.topic, false)
                .await?;
            messages.0.broker.subscribe(&self.subscription).await
        };
        let mut subscriber = tokio::select! {
            subscriber = subscriber => subscriber?,
            () = messages.stopped() => return Ok(()),
        };
        self.update(|report| {
            report.connected = true;
            report.last_error = None;
        });
        let result = loop {
            let place = tokio::select! {
                biased;
                () = messages.stopped() => break Ok(()),
                place = Arc::clone(&lanes.places).acquire_owned() => place,
            };
            let Ok(place) = place else { break Ok(()) };
            let delivery = tokio::select! {
                biased;
                () = messages.stopped() => break Ok(()),
                delivery = subscriber.next() => delivery,
            };
            match delivery {
                Ok(delivery) => {
                    *wait = Duration::from_millis(500);
                    lanes.add(delivery, place);
                }
                Err(error) => break Err(error),
            }
        };
        // What was confirmed last must be saved, or it is delivered again.
        lanes.idle(messages.is_stopping()).await;
        subscriber.close().await;
        result
    }

    /// Handles one message until it is done, given up, or time to stop. With
    /// `may_wait_aside`, a message whose function found a circuit open is
    /// given back to wait elsewhere, so the lane goes on with other keys.
    async fn handle(
        self: &Arc<Self>,
        delivery: Delivery,
        messages: &Messages,
        may_wait_aside: bool,
    ) -> Option<Paused> {
        let Delivery { message, receipt } = delivery;
        let paused = Paused {
            message: Arc::new(message),
            receipt,
            attempt: 1,
            waits: 0,
            waiting_since: None,
        };
        self.go_on(paused, messages, may_wait_aside).await
    }

    async fn go_on(
        self: &Arc<Self>,
        paused: Paused,
        messages: &Messages,
        may_wait_aside: bool,
    ) -> Option<Paused> {
        let Paused {
            message,
            receipt,
            mut attempt,
            mut waits,
            mut waiting_since,
        } = paused;
        self.update(|report| report.running += 1);
        let _running = Running(self);
        // It was put aside: it waits before it asks again.
        if waiting_since.is_some() && !self.wait_for_circuit(&mut waits, &message, messages).await {
            return None;
        }
        let reason = loop {
            let Err(error) = self.attempt(&message, attempt, messages).await else {
                break None;
            };
            let text = error.to_string();
            if self.may_wait_for(&*error, &mut waiting_since) {
                // The other service was not called, so the attempt does not
                // count. The circuit lets a call through when its time is up.
                self.update(|report| report.last_error = Some(text.clone()));
                if may_wait_aside {
                    return Some(Paused {
                        message,
                        receipt,
                        attempt,
                        waits,
                        waiting_since,
                    });
                }
                if !self.wait_for_circuit(&mut waits, &message, messages).await {
                    return None;
                }
                continue;
            }
            let hopeless = error.is::<Unusable>() || error.is::<serde_json::Error>();
            self.update(|report| {
                report.failures += 1;
                report.last_error = Some(text.clone());
            });
            if hopeless || attempt > self.retries {
                break Some(text);
            }
            let delay = self.delay_after(attempt);
            tracing::warn!(
                consumer = self.name, message = %message.id, attempt, ?delay, error = %text,
                "a message could not be handled, and is tried again"
            );
            attempt += 1;
            if !messages.0.in_test && !messages.pause(delay).await {
                return None;
            }
            if messages.is_stopping() {
                return None;
            }
        };
        if let Some(reason) = reason {
            let letter = messages.dead_letter(self, &message, attempt, &reason);
            if !self.bury(letter, messages).await {
                return None;
            }
        }
        match receipt.confirm().await {
            #[cfg(feature = "outbox")]
            Ok(()) => messages.handled(&message, &self.subscription.group).await,
            #[cfg(not(feature = "outbox"))]
            Ok(()) => {}
            Err(error) => tracing::warn!(
                consumer = self.name, message = %message.id, %error,
                "a message was handled, but the broker does not know, and sends it again"
            ),
        }
        self.update(|report| report.handled += 1);
        None
    }

    /// Waits before a message asks an open circuit again. `false` when it is
    /// time to stop.
    async fn wait_for_circuit(
        &self,
        waits: &mut u32,
        message: &Envelope,
        messages: &Messages,
    ) -> bool {
        *waits = waits.saturating_add(1);
        // Never a loop without a pause, whatever the configuration says.
        let delay = self
            .delay_after(*waits)
            .min(self.longest_circuit_wait)
            .max(Duration::from_millis(10));
        tracing::debug!(
            consumer = self.name, message = %message.id, ?delay,
            "a message waits until a circuit lets calls through again"
        );
        messages.pause(delay).await
    }

    /// Whether the error is an open circuit that the message waits for.
    fn may_wait_for(
        &self,
        error: &(dyn std::error::Error + 'static),
        waiting_since: &mut Option<Instant>,
    ) -> bool {
        if !self.circuit_wait || !is_circuit_open(error) {
            return false;
        }
        let since = *waiting_since.get_or_insert_with(Instant::now);
        self.circuit_wait_limit
            .is_none_or(|limit| since.elapsed() < limit)
    }

    fn delay_after(&self, attempt: u32) -> Duration {
        self.delay
            .saturating_mul(2_u32.saturating_pow(attempt - 1))
            .min(LONGEST_DELAY)
    }

    /// Saves a message that could not be handled. It is not confirmed before.
    /// `false` when it is time to stop.
    async fn bury(&self, letter: Envelope, messages: &Messages) -> bool {
        let mut attempt = 1;
        loop {
            let result = match messages.create_topic(&letter.topic, true).await {
                Ok(()) => messages
                    .deliver(std::slice::from_ref(&letter))
                    .await
                    .into_iter()
                    .collect::<Result<(), _>>(),
                Err(error) => Err(error),
            };
            match result {
                Ok(()) => break,
                Err(error) => {
                    tracing::error!(consumer = self.name, %error, "a dead letter could not be sent");
                    if !messages.pause(self.delay_after(attempt)).await {
                        return false;
                    }
                    attempt = attempt.saturating_add(1);
                }
            }
        }
        tracing::error!(
            consumer = self.name, message = %letter.id, topic = %letter.topic,
            reason = letter.headers.get(crate::message::DEAD_REASON).map(String::as_str),
            "a message could not be handled, and is a dead letter now"
        );
        self.update(|report| report.dead += 1);
        true
    }

    async fn attempt(
        self: &Arc<Self>,
        message: &Arc<Envelope>,
        attempt: u32,
        messages: &Messages,
    ) -> Result<(), BoxError> {
        let topic = &self.subscription.topic;
        let log = tracing::info_span!("message", consumer = self.name, message.id = %message.id);
        let trace = tracing::trace_span!(
            target: "scafra::trace",
            "process",
            otel.name = %format_args!("process {topic}"),
            otel.kind = "consumer",
            otel.status_code = tracing::field::Empty,
            messaging.system = messages.0.broker.system(),
            messaging.operation.name = "process",
            messaging.operation.type = "process",
            messaging.destination.name = %topic,
            messaging.consumer.group.name = %self.subscription.group,
            messaging.message.id = %message.id,
            error.type = tracing::field::Empty,
        );
        let header = |name: &str| message.headers.get(name).map(String::as_str);
        tracecontext::continue_trace(&trace, header("traceparent"), header("tracestate"));
        let started = Instant::now();
        let received = Received {
            id: message.id.clone(),
            topic: message.topic.clone(),
            key: message.key.clone(),
            headers: message.headers.clone(),
            attempt,
        };
        let (consumer, inside, message) = (Arc::clone(self), messages.clone(), Arc::clone(message));
        let work = async move {
            let work = consumer.call(&message, &inside);
            inside.0.scope.run(RECEIVED.scope(received, work)).await
        };
        // A task of its own, so a panic is an error like others.
        let mut task = AbortOnDrop(tokio::spawn(
            work.instrument(trace.clone()).instrument(log.clone()),
        ));
        let result = match (&mut task.0).await {
            Ok(result) => result,
            Err(error) if error.is_panic() => Err("the function panicked".into()),
            Err(_) => Err("the function was cancelled".into()),
        };
        let outcome = if result.is_ok() { "ok" } else { "error" };
        if result.is_err() {
            trace.record("otel.status_code", "error");
            trace.record("error.type", "message_failed");
        }
        let labels = [
            ("messaging.destination.name", topic.as_str()),
            (
                "messaging.consumer.group.name",
                self.subscription.group.as_str(),
            ),
            ("outcome", outcome),
        ];
        messages.0.handled.add(1, &labels);
        messages.0.duration.record(started.elapsed(), &labels);
        result
    }

    async fn call(
        &self,
        message: &Envelope,
        #[cfg_attr(not(feature = "outbox"), allow(unused_variables))] messages: &Messages,
    ) -> Result<(), BoxError> {
        let work = (self.work)(message)?;
        #[cfg(feature = "outbox")]
        if let (true, Some(store)) = (self.once, &messages.0.store) {
            return scafra::data::unit_of_work(async {
                let group = &self.subscription.group;
                if store.is_new(group, &message.id, &messages.0.clock).await? {
                    work.await
                } else {
                    tracing::debug!("the message was handled before");
                    Ok(())
                }
            })
            .await;
        }
        work.await
    }
}

struct Running<'a>(&'a Consumer);

impl Drop for Running<'_> {
    fn drop(&mut self) {
        self.0.update(|report| report.running -= 1);
    }
}

struct AbortOnDrop<T>(tokio::task::JoinHandle<T>);

impl<T> Drop for AbortOnDrop<T> {
    fn drop(&mut self) {
        self.0.abort();
    }
}

type Work1 = (Delivery, OwnedSemaphorePermit);

/// Messages with the same key wait for each other, and others do not.
struct Lanes {
    lanes: Vec<(mpsc::UnboundedSender<Work1>, Arc<AtomicUsize>)>,
    /// Limits how many messages are taken from the broker.
    places: Arc<Semaphore>,
    all: usize,
    tasks: Vec<AbortOnDrop<()>>,
    aside: Arc<Aside>,
}

/// Messages that wait for an open circuit beside the lanes, so that the lanes
/// go on with other keys.
struct Aside {
    /// The key of each message that waits, and the messages with the same key
    /// that came after it. They keep their places.
    keys: Mutex<HashMap<String, VecDeque<Work1>>>,
    /// How many messages may wait here. They give their places back.
    room: Arc<Semaphore>,
    all: usize,
    tasks: Mutex<JoinSet<()>>,
}

impl Aside {
    /// `None` when the message waits behind one with the same key.
    fn behind(&self, work: Work1) -> Option<Work1> {
        let Some(key) = &work.0.message.key else {
            return Some(work);
        };
        match lock(&self.keys).get_mut(key) {
            Some(queue) => {
                // It gives its place back when there is room, so the lanes
                // take other messages meanwhile.
                let (delivery, place) = work;
                let permit = match Arc::clone(&self.room).try_acquire_owned() {
                    Ok(room) => room,
                    Err(_) => place,
                };
                queue.push_back((delivery, permit));
                None
            }
            None => Some(work),
        }
    }

    /// Lets the message wait in a task of its own, and then those behind it.
    fn wait(
        self: &Arc<Self>,
        paused: Paused,
        room: OwnedSemaphorePermit,
        consumer: &Arc<Consumer>,
        messages: &Messages,
    ) {
        let key = paused.message.key.clone();
        if let Some(key) = &key {
            // Before the lane takes the next message.
            lock(&self.keys).insert(key.clone(), VecDeque::new());
        }
        let (aside, consumer, messages) =
            (Arc::clone(self), Arc::clone(consumer), messages.clone());
        let work = async move {
            let _room = room;
            consumer.go_on(paused, &messages, false).await;
            let Some(key) = key else { return };
            while let Some((delivery, place)) = aside.next_after(&key) {
                if !messages.is_stopping() {
                    consumer.handle(delivery, &messages, false).await;
                }
                drop(place);
            }
        };
        let mut tasks = lock(&self.tasks);
        while tasks.try_join_next().is_some() {}
        tasks.spawn(work);
    }

    /// The next message with the key, or `None` when the key no longer waits.
    fn next_after(&self, key: &str) -> Option<Work1> {
        let mut keys = lock(&self.keys);
        let next = keys.get_mut(key).and_then(VecDeque::pop_front);
        if next.is_none() {
            keys.remove(key);
        }
        next
    }
}

impl Lanes {
    fn start(consumer: &Arc<Consumer>, messages: &Messages) -> Self {
        let count = consumer.subscription.concurrency;
        // One waits for each that is handled, so there is no pause between.
        let all = count.saturating_mul(2).min(Semaphore::MAX_PERMITS);
        let room = consumer
            .circuit_waiting
            .min(Semaphore::MAX_PERMITS)
            .min(u32::MAX as usize);
        let aside = Arc::new(Aside {
            keys: Mutex::default(),
            room: Arc::new(Semaphore::new(room)),
            all: room,
            tasks: Mutex::default(),
        });
        let mut tasks = Vec::with_capacity(count);
        let lanes = (0..count)
            .map(|_| {
                let (sender, mut receiver) = mpsc::unbounded_channel::<Work1>();
                let waiting = Arc::new(AtomicUsize::new(0));
                let (consumer, messages) = (Arc::clone(consumer), messages.clone());
                let (left, aside) = (Arc::clone(&waiting), Arc::clone(&aside));
                tasks.push(AbortOnDrop(tokio::spawn(async move {
                    while let Some(work) = receiver.recv().await {
                        // What nobody has begun with is for the next instance.
                        if !messages.is_stopping() {
                            if let Some((delivery, place)) = aside.behind(work) {
                                let may = aside.room.available_permits() > 0;
                                let paused = consumer.handle(delivery, &messages, may).await;
                                if let Some(paused) = paused {
                                    match Arc::clone(&aside.room).try_acquire_owned() {
                                        Ok(room) => aside.wait(paused, room, &consumer, &messages),
                                        // Another lane took the room: it waits here.
                                        Err(_) => {
                                            consumer.go_on(paused, &messages, false).await;
                                        }
                                    }
                                }
                                drop(place);
                            }
                        }
                        left.fetch_sub(1, Ordering::Relaxed);
                    }
                })));
                (sender, waiting)
            })
            .collect();
        Self {
            lanes,
            places: Arc::new(Semaphore::new(all)),
            all,
            tasks,
            aside,
        }
    }

    fn add(&self, delivery: Delivery, place: OwnedSemaphorePermit) {
        let lane = match &delivery.message.key {
            Some(key) => {
                let hash = BuildHasherDefault::<DefaultHasher>::default().hash_one(key);
                self.lanes.get((hash % self.lanes.len() as u64) as usize)
            }
            None => self
                .lanes
                .iter()
                .min_by_key(|(_, waiting)| waiting.load(Ordering::Relaxed)),
        };
        if let Some((sender, waiting)) = lane {
            waiting.fetch_add(1, Ordering::Relaxed);
            // A lane ends after its sender. If it panicked, the message comes
            // again.
            let _ = sender.send((delivery, place));
        }
    }

    /// Waits until the messages in the lanes are done. When the application
    /// stops, also those aside, which stop waiting then. Otherwise they may
    /// wait for a circuit long after the connection to the broker is back.
    async fn idle(&self, stopping: bool) {
        let _ = self
            .places
            .acquire_many(u32::try_from(self.all).unwrap_or(u32::MAX))
            .await;
        if stopping {
            let _ = self
                .aside
                .room
                .acquire_many(u32::try_from(self.aside.all).unwrap_or(u32::MAX))
                .await;
        }
    }

    async fn finish(self) {
        drop(self.lanes);
        for mut task in self.tasks {
            let _ = (&mut task.0).await;
        }
        let mut aside = std::mem::take(&mut *lock(&self.aside.tasks));
        while aside.join_next().await.is_some() {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Debug, thiserror::Error)]
    enum Shown {
        #[error("{0}")]
        Rejected(#[from] Rejected),
    }

    #[derive(Debug, thiserror::Error)]
    enum Hidden {
        #[error(transparent)]
        Rejected(#[from] Rejected),
    }

    #[test]
    fn an_open_circuit_is_seen_in_the_sources() {
        let open = Rejected::CircuitOpen { name: "stock" };
        let check = |error: BoxError| is_circuit_open(&*error);
        assert!(check(Box::new(open)));
        assert!(check(Box::new(Shown::from(open))));
        assert!(!check(Box::new(Hidden::from(open))));
        assert!(!check(Box::new(Rejected::Busy { name: "stock" })));
        assert!(!check("the shelf is broken".into()));
    }
}
