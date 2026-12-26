//! What a crate for a broker implements.

use async_trait::async_trait;
use scafra::core::BoxError;

use crate::Envelope;

/// Why a broker did not do what it was asked.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum BrokerError {
    /// The broker does not answer, or is not ready. The same can work later.
    #[error("the broker does not answer: {0}")]
    Unavailable(#[source] BoxError),
    /// The broker will never take this message, for example because it is too
    /// large.
    #[error("the broker refused the message: {0}")]
    Refused(#[source] BoxError),
    /// The configuration is not valid.
    #[error("{0}")]
    Settings(String),
}

impl BrokerError {
    /// The broker does not answer, so it makes sense to try again.
    pub fn unavailable(error: impl Into<BoxError>) -> Self {
        Self::Unavailable(error.into())
    }

    /// The broker said no, and will do so again.
    pub fn refused(error: impl Into<BoxError>) -> Self {
        Self::Refused(error.into())
    }
}

/// Who takes messages, and from where.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Subscription {
    /// What to listen to.
    pub topic: String,
    /// Each group gets every message once. The instances of an application
    /// share a group, and share the messages between them.
    pub group: String,
    /// How many messages this instance handles at a time.
    pub concurrency: usize,
}

/// A connection to Kafka, NATS or another broker.
///
/// A broker keeps what it has confirmed, and delivers a message again when the
/// one who took it goes away without confirming it.
#[async_trait]
pub trait Broker: Send + Sync {
    /// As in the OpenTelemetry conventions: `kafka`, `nats` or `rabbitmq`.
    fn system(&self) -> &'static str;

    /// Is called before anything else.
    async fn connect(&self) -> Result<(), BrokerError>;

    /// Makes the topic when it is missing.
    async fn create_topic(&self, topic: &str) -> Result<(), BrokerError>;

    /// Makes a topic for messages that could not be handled. They must be kept,
    /// also when nobody reads them.
    async fn create_dead_topic(&self, topic: &str) -> Result<(), BrokerError> {
        self.create_topic(topic).await
    }

    /// Remembers a group before its first member reads, so it gets everything
    /// from now on. Is called when the application starts, before it sends.
    async fn create_group(&self, _subscription: &Subscription) -> Result<(), BrokerError> {
        Ok(())
    }

    /// Sends messages in this order. There is one answer for each, when the
    /// broker has saved it.
    async fn send(&self, messages: &[Envelope]) -> Vec<Result<(), BrokerError>>;

    /// A new group begins with the oldest message that is there.
    async fn subscribe(
        &self,
        subscription: &Subscription,
    ) -> Result<Box<dyn Subscriber>, BrokerError>;

    /// Whether the broker answers.
    async fn is_healthy(&self) -> bool;

    /// Is called when nothing is sent or received any more.
    async fn close(&self) {}
}

/// One instance in a group.
#[async_trait]
pub trait Subscriber: Send {
    /// Waits for a message. The future can be dropped without losing one.
    async fn next(&mut self) -> Result<Delivery, BrokerError>;

    /// Is called when everything that was confirmed is to be saved.
    async fn close(self: Box<Self>) {}
}

/// A message that must be confirmed.
pub struct Delivery {
    /// The message.
    pub message: Envelope,
    /// Tells the broker what became of it.
    pub receipt: Box<dyn Receipt>,
}

/// Confirms a message. Dropping it means that the message was not handled, and
/// is delivered again. It can take long until one of them happens, so a broker
/// with a limit must be told that somebody works on the message.
#[async_trait]
pub trait Receipt: Send + Sync {
    /// The message was handled.
    async fn confirm(self: Box<Self>) -> Result<(), BrokerError>;
}
