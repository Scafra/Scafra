//! Sends messages, and starts the functions that receive them.

use std::{
    collections::{BTreeMap, HashSet},
    convert::Infallible,
    future::Future,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::Duration,
};

use scafra::{
    core::{AsyncResource, BoxError, HookFuture},
    extension::{Extension, Scope},
    foundation::{
        metrics::{Counter, Histogram},
        tracecontext, ShutdownPolicy, ShutdownReason,
    },
    prelude::*,
    reports::Report,
};
use serde_json::json;
use tokio::{
    sync::{watch, OnceCell},
    task::JoinSet,
};
use tracing::Instrument;

#[cfg(feature = "outbox")]
use crate::outbox::Store;
use crate::{
    consumer::{Consumer, ConsumerReport, Function},
    Broker, BrokerError, Envelope, KeptMessages, MemoryBroker, Message, MessageFormat,
    MessagingSettings,
};

/// Why a message was not sent.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum SendError {
    /// The broker did not take it.
    #[error(transparent)]
    Broker(#[from] BrokerError),
    /// The message cannot be written as JSON.
    #[error("the message could not be written: {0}")]
    Content(#[from] serde_json::Error),
    /// Without the outbox, a message about something that is undone later would
    /// be sent anyway.
    #[error("a message in a transaction needs the feature `outbox` of `scafra-messaging`")]
    InTransaction,
    /// The application has no broker.
    #[error("there is no broker; add `scafra-messaging-kafka` or another one, or set `messaging.memory: true` if losing messages is fine")]
    NoBroker,
    /// The message could not be saved beside the rest of the work.
    #[cfg(feature = "outbox")]
    #[error(transparent)]
    Database(#[from] scafra::DataError),
}

#[cfg(feature = "outbox")]
impl From<SendError> for scafra::DataError {
    fn from(error: SendError) -> Self {
        match error {
            SendError::Database(error) => error,
            error => Self::Other(error.into()),
        }
    }
}

#[cfg(feature = "web")]
impl From<SendError> for scafra::AppError {
    fn from(error: SendError) -> Self {
        match error {
            #[cfg(feature = "outbox")]
            SendError::Database(error) => error.into(),
            error => Self::internal(error),
        }
    }
}

/// Sends messages to other services. Clones are the same.
#[derive(Clone)]
pub struct Messages(pub(crate) Arc<State>);

pub(crate) struct State {
    pub(crate) broker: Arc<dyn Broker>,
    pub(crate) memory: Option<MemoryBroker>,
    connected: OnceCell<()>,
    pub(crate) settings: MessagingSettings,
    application: &'static str,
    pub(crate) scope: Scope,
    pub(crate) in_test: bool,
    kept: Option<KeptMessages>,
    /// Topics that are there.
    topics: tokio::sync::Mutex<HashSet<String>>,
    pub(crate) consumers: Mutex<Vec<Arc<Consumer>>>,
    problems: Mutex<Vec<String>>,
    running: Mutex<JoinSet<()>>,
    pub(crate) stopping: watch::Sender<bool>,
    sent: Counter,
    pub(crate) handled: Counter,
    pub(crate) duration: Histogram,
    pub(crate) clock: Clock,
    #[cfg(feature = "outbox")]
    pub(crate) store: Option<Store>,
}

impl std::fmt::Debug for Messages {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Messages")
            .field("broker", &self.0.broker.system())
            .finish_non_exhaustive()
    }
}

pub(crate) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Messages {
    pub(crate) fn for_application(
        settings: &MessagingSettings,
        broker: Option<Arc<dyn Broker>>,
        #[cfg(feature = "outbox")] store: Option<Store>,
        clock: Clock,
        extension: &Extension,
    ) -> Result<Self, SendError> {
        let in_memory = settings
            .memory
            .unwrap_or(extension.is_test() || (broker.is_none() && !extension.is_production()));
        let memory = in_memory.then(MemoryBroker::default);
        let broker = match &memory {
            Some(memory) => Arc::new(memory.clone()),
            None => broker.ok_or(SendError::NoBroker)?,
        };
        let mut settings = settings.clone();
        if let (false, Some(test)) = (in_memory, extension.test_name()) {
            // Tests share the broker.
            settings.prefix.insert_str(0, &format!("{test}."));
        }
        let kept = (!extension.is_production()).then(|| extension.shared::<KeptMessages>());
        let metrics = extension.metrics();
        let messages = Self(Arc::new(State {
            broker,
            memory,
            connected: OnceCell::new(),
            settings,
            application: extension.application(),
            scope: extension.scope(),
            in_test: extension.is_test(),
            kept,
            topics: tokio::sync::Mutex::default(),
            consumers: Mutex::default(),
            problems: Mutex::default(),
            running: Mutex::new(JoinSet::new()),
            stopping: watch::Sender::new(false),
            sent: metrics.counter(
                "messaging.client.sent.messages",
                "Messages given to the broker.",
            ),
            handled: metrics.counter(
                "messaging.client.consumed.messages",
                "Messages that a function was called with.",
            ),
            duration: metrics.histogram(
                "messaging.process.duration",
                "Time that a function with `#[on_message]` takes.",
            ),
            clock,
            #[cfg(feature = "outbox")]
            store,
        }));
        messages.join(extension);
        Ok(messages)
    }

    /// Becomes a part of the application: reports, health, start and tests.
    fn join(&self, extension: &Extension) {
        let read = self.clone();
        let report = Report::new("messages", "Messages", move || {
            let messages = read.clone();
            async move { messages.describe().await }
        });
        #[cfg(feature = "outbox")]
        let report = {
            let again = self.clone();
            report.action("retry", "Send refused messages again", move |_| {
                let messages = again.clone();
                async move {
                    let count = messages.retry_refused().await.map_err(|e| e.to_string())?;
                    Ok(json!({ "again": count }))
                }
            })
        };
        extension.report(report);
        if let Some(kept) = &self.0.kept {
            let (read, clear) = (kept.clone(), kept.clone());
            extension.report(
                Report::new("sent-messages", "Sent messages", move || {
                    let value = read.describe();
                    async move { value }
                })
                .action("clear", "Remove all", move |_| {
                    clear.clear();
                    async { Ok(json!({})) }
                })
                .only_for_development(),
            );
        }
        // With an outbox, everything but the messages works without the broker.
        #[cfg(not(feature = "outbox"))]
        if self.0.memory.is_none() {
            let broker = Arc::clone(&self.0.broker);
            extension.health_check("messages", move || {
                let broker = Arc::clone(&broker);
                async move { broker.is_healthy().await }
            });
        }
        let checked = self.clone();
        extension.before_start("messages", async move { checked.prepare().await });
        let started = self.clone();
        extension.when_ready("messages", async move {
            started.start();
            Ok(())
        });
        if extension.is_test() {
            // `app.shared::<Messages>()`
            extension.share(self.clone());
        }
        let settled = self.clone();
        extension.settles_with(move || {
            let messages = settled.clone();
            async move { messages.settle().await }
        });
    }

    /// Sends one message.
    ///
    /// With the outbox it is saved in the database: with the transaction that
    /// is open now, or at once. It is sent a moment later, and as often as it
    /// takes. Without the outbox, this waits until the broker has saved it.
    pub async fn send<M: Message>(&self, message: &M) -> Result<(), SendError> {
        self.send_envelope(Envelope::of(message)?).await
    }

    /// Sends a message that has headers of its own, or no type.
    pub async fn send_envelope(&self, mut message: Envelope) -> Result<(), SendError> {
        if self.0.settings.format != MessageFormat::Plain {
            let own = format!("/{}", self.0.application);
            let source = self.0.settings.source.as_deref().unwrap_or(&own);
            let kind = message.topic.clone();
            crate::cloud_events::label(&mut message, source, &kind, self.0.clock.unix_millis());
        }
        message.topic = format!("{}{}", self.0.settings.prefix, message.topic);
        let topic = message.topic.clone();
        let span = tracing::trace_span!(
            target: "scafra::trace",
            "send",
            otel.name = %format_args!("send {topic}"),
            otel.kind = "producer",
            otel.status_code = tracing::field::Empty,
            messaging.system = self.0.broker.system(),
            messaging.operation.name = "send",
            messaging.operation.type = "send",
            messaging.destination.name = %topic,
            messaging.message.id = %message.id,
        );
        let result = async {
            if let Some(parent) = tracecontext::traceparent() {
                message.headers.insert("traceparent".to_owned(), parent);
            }
            self.save_or_send(message).await
        }
        .instrument(span.clone())
        .await;
        if result.is_err() {
            span.record("otel.status_code", "error");
        }
        result
    }

    async fn save_or_send(&self, message: Envelope) -> Result<(), SendError> {
        #[cfg(feature = "outbox")]
        if let Some(store) = &self.0.store {
            store.save(&message, &self.0.clock).await?;
            let store = store.clone();
            scafra::extension::after_commit(async move { store.wake() }).await;
            return Ok(());
        }
        if scafra::extension::in_transaction() {
            return Err(SendError::InTransaction);
        }
        self.deliver(std::slice::from_ref(&message))
            .await
            .into_iter()
            .collect::<Result<(), _>>()
            .map_err(SendError::Broker)
    }

    /// Connects, and prepares the server for the functions of this application.
    async fn connect(&self) -> Result<(), BrokerError> {
        let open = || async {
            self.0.broker.connect().await?;
            let consumers = lock(&self.0.consumers).clone();
            if self.0.settings.create_topics {
                for consumer in consumers.iter().filter(|consumer| consumer.is_on()) {
                    let subscription = &consumer.subscription;
                    self.0.broker.create_topic(&subscription.topic).await?;
                    self.0.broker.create_group(subscription).await?;
                }
            }
            Ok(())
        };
        self.0.connected.get_or_try_init(open).await.map(|_| ())
    }

    pub(crate) async fn create_topic(&self, topic: &str, dead: bool) -> Result<(), BrokerError> {
        self.connect().await?;
        let mut topics = self.0.topics.lock().await;
        if topics.contains(topic) {
            return Ok(());
        }
        if self.0.settings.create_topics {
            if dead {
                self.0.broker.create_dead_topic(topic).await?;
            } else {
                self.0.broker.create_topic(topic).await?;
            }
        }
        topics.insert(topic.to_owned());
        Ok(())
    }

    /// Gives messages to the broker, and waits until it has saved them.
    pub(crate) async fn deliver(&self, messages: &[Envelope]) -> Vec<Result<(), BrokerError>> {
        for topic in messages
            .iter()
            .map(|message| message.topic.as_str())
            .collect::<HashSet<_>>()
        {
            if let Err(error) = self.create_topic(topic, topic.ends_with(".dead")).await {
                let text = error.to_string();
                return messages
                    .iter()
                    .map(|_| Err(BrokerError::unavailable(text.clone())))
                    .collect();
            }
        }
        let format = self.0.settings.format;
        let results = if format == MessageFormat::Plain || self.0.memory.is_some() {
            self.0.broker.send(messages).await
        } else {
            let system = self.0.broker.system();
            let pack = |message| crate::cloud_events::pack(message, format, system);
            let packed = messages.iter().map(pack).collect::<Vec<_>>();
            self.0.broker.send(&packed).await
        };
        for (message, result) in messages.iter().zip(&results) {
            let outcome = if result.is_ok() { "ok" } else { "error" };
            self.0.sent.add(
                1,
                &[
                    ("messaging.destination.name", message.topic.as_str()),
                    ("outcome", outcome),
                ],
            );
            if let (Ok(()), Some(kept)) = (result, &self.0.kept) {
                kept.keep(message.clone());
            }
        }
        results
    }

    /// Adds a function with `#[on_message]`.
    #[doc(hidden)]
    pub fn register<M: Message>(
        &self,
        function: Function,
        work: impl Fn(Arc<M>) -> HookFuture + Send + Sync + 'static,
    ) {
        let name = function.name;
        let settings = self.0.settings.consumers.get(name);
        let consumer = Arc::new(Consumer::new::<M>(
            function,
            &self.0.settings,
            self.0.application,
            work,
        ));
        let mut consumers = lock(&self.0.consumers);
        for other in consumers.iter() {
            if other.name == name {
                lock(&self.0.problems).push(format!(
                    "two functions with `#[on_message]` are named `{name}`; give one of them another name with `name = \"...\"`"
                ));
            } else if other.subscription.group == consumer.subscription.group
                && other.subscription.topic == consumer.subscription.topic
            {
                lock(&self.0.problems).push(format!(
                    "`{}` and `{name}` are in the same group for `{}`, so each would only get some of the messages",
                    other.name, other.subscription.topic
                ));
            }
        }
        if settings.and_then(|settings| settings.enabled) == Some(false) {
            tracing::info!(consumer = name, "the configuration turned a consumer off");
            consumer.turn_off();
        }
        consumers.push(consumer);
    }

    /// What each function with `#[on_message]` has done.
    pub fn consumers(&self) -> Vec<ConsumerReport> {
        lock(&self.0.consumers)
            .iter()
            .map(|consumer| consumer.report())
            .collect()
    }

    async fn describe(&self) -> serde_json::Value {
        #[cfg(feature = "outbox")]
        let outbox = match &self.0.store {
            Some(store) => store.describe().await,
            None => json!(null),
        };
        #[cfg(not(feature = "outbox"))]
        let outbox = json!(null);
        json!({
            "broker": self.0.broker.system(),
            "consumers": self.consumers(),
            "outbox": outbox,
        })
    }

    /// Checks the configuration, and connects when it can.
    async fn prepare(&self) -> Result<(), BoxError> {
        let mut problems = std::mem::take(&mut *lock(&self.0.problems));
        let names = lock(&self.0.consumers)
            .iter()
            .map(|consumer| consumer.name)
            .collect::<Vec<_>>();
        for name in self.0.settings.consumers.keys() {
            if !names.contains(&name.as_str()) {
                problems.push(format!(
                    "messaging.consumers.{name}: there is no such function; the functions are {}",
                    names.join(", ")
                ));
            }
        }
        #[cfg(feature = "outbox")]
        {
            let settings = &self.0.settings;
            if !(1..=crate::outbox::MOST_HELD).contains(&settings.memory_held) {
                problems.push(format!(
                    "messaging.memory_held: write a number from 1 to {}",
                    crate::outbox::MOST_HELD
                ));
            }
            if settings.memory_lease_ms < crate::outbox::LEAST_MEMORY_LEASE_MS {
                problems.push(format!(
                    "messaging.memory_lease_ms: write at least {}",
                    crate::outbox::LEAST_MEMORY_LEASE_MS
                ));
            }
        }
        if let Some(source) = &self.0.settings.source {
            if source.is_empty() || !source.bytes().all(|byte| byte.is_ascii_graphic()) {
                problems.push(
                    "messaging.source: write an address such as `https://shop.example.com`"
                        .to_owned(),
                );
            }
        }
        if !problems.is_empty() {
            return Err(problems.join("; ").into());
        }
        match self.connect().await {
            Ok(()) => Ok(()),
            Err(error @ BrokerError::Settings(_)) => Err(error.into()),
            Err(error) => {
                tracing::warn!(%error, "no messages are sent or received yet");
                Ok(())
            }
        }
    }

    fn start(&self) {
        #[cfg(feature = "outbox")]
        {
            let messages = self.clone();
            self.spawn(async move { messages.empty_outbox().await });
        }
        if !self.0.settings.consume {
            return;
        }
        let consumers = lock(&self.0.consumers).clone();
        for consumer in consumers.into_iter().filter(|consumer| consumer.is_on()) {
            let messages = self.clone();
            self.spawn(async move { consumer.follow(&messages).await });
        }
    }

    fn spawn(&self, work: impl Future<Output = ()> + Send + 'static) {
        let mut running = lock(&self.0.running);
        if !*self.0.stopping.borrow() {
            running.spawn(work);
        }
    }

    pub(crate) fn is_stopping(&self) -> bool {
        *self.0.stopping.borrow()
    }

    pub(crate) async fn stopped(&self) {
        // The sender lives as long as `self`.
        let _ = self
            .0
            .stopping
            .subscribe()
            .wait_for(|stopping| *stopping)
            .await;
    }

    /// `false` when it is time to stop.
    pub(crate) async fn pause(&self, time: Duration) -> bool {
        tokio::select! {
            () = tokio::time::sleep(time) => true,
            () = self.stopped() => false,
        }
    }

    /// For tests: waits until all messages are sent and, in memory, handled.
    /// `true` when there was something to wait for.
    async fn settle(&self) -> bool {
        const STEP: Duration = Duration::from_millis(5);
        let mut waited = false;
        while !self.is_settled().await {
            waited = true;
            match self.0.memory.as_ref().map(MemoryBroker::changes) {
                Some(mut changes) => {
                    let _ = tokio::time::timeout(STEP, changes.changed()).await;
                }
                None => tokio::time::sleep(STEP).await,
            }
        }
        waited
    }

    async fn is_settled(&self) -> bool {
        #[cfg(feature = "outbox")]
        if let Some(store) = &self.0.store {
            if store.waiting().await.unwrap_or(0) > 0 {
                return false;
            }
        }
        let handled = self.0.memory.as_ref().is_none_or(MemoryBroker::is_idle);
        handled
            && self
                .consumers()
                .iter()
                .all(|consumer| consumer.running == 0)
    }

    /// A group is done with a message, and has confirmed it.
    #[cfg(feature = "outbox")]
    pub(crate) async fn handled(&self, message: &Envelope, group: &str) {
        if let (Some(_), Some(store)) = (&self.0.memory, &self.0.store) {
            store.handled(&message.id, group).await;
        }
    }

    /// The headers of a message, for a dead letter.
    pub(crate) fn dead_letter(
        &self,
        consumer: &Consumer,
        message: &Envelope,
        attempts: u32,
        reason: &str,
    ) -> Envelope {
        let mut headers: BTreeMap<_, _> = message.headers.clone();
        for (name, value) in [
            (crate::message::DEAD_REASON, one_line(reason)),
            ("scafra-dead-topic", message.topic.clone()),
            ("scafra-dead-consumer", consumer.name.to_owned()),
            ("scafra-dead-attempts", attempts.to_string()),
        ] {
            headers.insert(name.to_owned(), value);
        }
        Envelope {
            topic: consumer.dead_topic(),
            headers,
            ..message.clone()
        }
    }
}

/// A header holds one line, and brokers limit its length.
fn one_line(text: &str) -> String {
    text.chars()
        .map(|letter| if letter.is_control() { ' ' } else { letter })
        .take(500)
        .collect()
}

impl AsyncResource for Messages {
    type ShutdownError = Infallible;

    fn request_shutdown(&self, _reason: ShutdownReason) {
        let _running = lock(&self.0.running);
        self.0.stopping.send_replace(true);
    }

    /// Functions that have begun may finish. What they did not finish was not
    /// confirmed, and is delivered to another instance.
    async fn shutdown(
        &self,
        reason: ShutdownReason,
        policy: ShutdownPolicy,
    ) -> Result<(), Infallible> {
        self.request_shutdown(reason);
        let mut running = std::mem::take(&mut *lock(&self.0.running));
        let finished = async { while running.join_next().await.is_some() {} };
        if tokio::time::timeout(policy.grace_period(), finished)
            .await
            .is_err()
        {
            tracing::warn!("messages were still being handled, and will be delivered again");
            running.shutdown().await;
        }
        #[cfg(feature = "outbox")]
        if let (Some(_), Some(store)) = (&self.0.memory, &self.0.store) {
            let closed = tokio::time::timeout(Duration::from_secs(2), store.close()).await;
            if !matches!(closed, Ok(Ok(()))) {
                tracing::warn!("the outbox could not be tidied up; the next start sends again what was handled");
            }
        }
        self.0.broker.close().await;
        Ok(())
    }
}
