//! Calls a function for each message in a topic.

use std::{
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
};
use serde::Serialize;
use tokio::sync::{mpsc, OwnedSemaphorePermit, Semaphore};
use tracing::Instrument;

use crate::{
    message::RECEIVED,
    messages::{lock, Messages},
    Delivery, Envelope, Message, MessagingSettings, Received, Subscription, Unusable,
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
        lanes.idle().await;
        subscriber.close().await;
        result
    }

    /// Handles one message until it is done, given up, or time to stop.
    async fn handle(self: &Arc<Self>, delivery: Delivery, messages: &Messages) {
        let Delivery { message, receipt } = delivery;
        let message = Arc::new(message);
        self.update(|report| report.running += 1);
        let _running = Running(self);
        let mut attempt = 1;
        let reason = loop {
            let Err(error) = self.attempt(&message, attempt, messages).await else {
                break None;
            };
            let text = error.to_string();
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
                return;
            }
            if messages.is_stopping() {
                return;
            }
        };
        if let Some(reason) = reason {
            let letter = messages.dead_letter(self, &message, attempt, &reason);
            if !self.bury(letter, messages).await {
                return;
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
}

impl Lanes {
    fn start(consumer: &Arc<Consumer>, messages: &Messages) -> Self {
        let count = consumer.subscription.concurrency;
        let mut tasks = Vec::with_capacity(count);
        let lanes = (0..count)
            .map(|_| {
                let (sender, mut receiver) = mpsc::unbounded_channel::<Work1>();
                let waiting = Arc::new(AtomicUsize::new(0));
                let (consumer, messages) = (Arc::clone(consumer), messages.clone());
                let left = Arc::clone(&waiting);
                tasks.push(AbortOnDrop(tokio::spawn(async move {
                    while let Some((delivery, place)) = receiver.recv().await {
                        // What nobody has begun with is for the next instance.
                        if !messages.is_stopping() {
                            consumer.handle(delivery, &messages).await;
                        }
                        left.fetch_sub(1, Ordering::Relaxed);
                        drop(place);
                    }
                })));
                (sender, waiting)
            })
            .collect();
        // One waits for each that is handled, so there is no pause between.
        let all = count.saturating_mul(2).min(Semaphore::MAX_PERMITS);
        Self {
            lanes,
            places: Arc::new(Semaphore::new(all)),
            all,
            tasks,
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

    async fn idle(&self) {
        let _ = self
            .places
            .acquire_many(u32::try_from(self.all).unwrap_or(u32::MAX))
            .await;
    }

    async fn finish(self) {
        drop(self.lanes);
        for mut task in self.tasks {
            let _ = (&mut task.0).await;
        }
    }
}
