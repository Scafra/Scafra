#![forbid(unsafe_code)]
#![warn(missing_docs)]
//! Messages between services.
//!
//! ```ignore
//! #[derive(Serialize, Deserialize, Message)]
//! #[message("orders.placed", key = id)]
//! pub struct OrderPlaced { pub id: OrderId, pub total: Money }
//!
//! // In one service. The message is saved with the order, or not at all.
//! #[transactional]
//! pub async fn place(&self, order: NewOrder) -> Result<Order, DataError> {
//!     let order = self.orders.insert(order.into()).await?;
//!     self.messages.send(&OrderPlaced::from(&order)).await?;
//!     Ok(order)
//! }
//!
//! // In another one.
//! #[on_message(concurrency = 4, retries = 5, once)]
//! async fn reserve(order: &OrderPlaced, stock: Arc<dyn Stock>) -> Result<(), DataError> { ... }
//! ```
//!
//! The same code runs with every broker. Choose one by adding its crate:
//! `scafra-messaging-kafka`, `scafra-messaging-nats` or
//! `scafra-messaging-amqp`. Without one, and in `#[scafra::test]`, messages stay
//! in the memory of the process.
//!
//! What you can rely on:
//!
//! - **Nothing is lost.** With the feature `outbox`, a message is a row in the
//!   database until the broker has confirmed it. A function that takes messages
//!   confirms one when it has returned `Ok`, and never before.
//!   Without a broker, the broker in memory forgets its messages when the
//!   process stops, so the row stays until every function in the process has
//!   returned `Ok` or given the message up; the next start sends what is left.
//!   Dead letters stay in memory too.
//! - **A message can come twice**, when a process stops at the wrong moment.
//!   `once` makes the function handle it once: the id of the message is saved in
//!   the same transaction as what the function does.
//!   Without a broker, a message that comes again after a restart comes to
//!   every function, also to those that had finished it.
//! - **Messages with the same key are handled in the order they came in**, also
//!   with `concurrency`.
//! - **A message that always fails does not stop the others.** After `retries`
//!   it goes to a topic of its own, `<topic>.<group>.dead`, with the reason in
//!   its headers.
//!
//! With the feature `asyncapi`, `scafra asyncapi export` writes a document with
//! every topic, the messages in it and the functions that receive them. Types
//! need `#[derive(Schema)]` for their fields to be there. A message without a
//! function is one that this application sends, or that a library brings.
//!
//! | Setting | Meaning | Default |
//! |---|---|---|
//! | `messaging.memory` | keeps messages in the process | in tests, and without a broker |
//! | `messaging.prefix` | comes before the name of every topic | |
//! | `messaging.format` | how messages are written: `plain`, `cloudevents` or `cloudevents-structured`; all of them can be received | `plain` |
//! | `messaging.source` | who sends, in a CloudEvent | `/` and the name of the application |
//! | `messaging.create_topics` | makes missing topics | `true` |
//! | `messaging.retries` | how often a function that failed is called again | 4 |
//! | `messaging.retry_delay_ms` | wait before the first of them; it doubles | 200 |
//! | `messaging.remember_days` | how long `once` remembers a message | 7 |
//! | `messaging.poll_ms` | how often the outbox is read when nothing is sent | 1000 |
//! | `messaging.memory_held` | without a broker: messages in memory that are not handled everywhere yet; at most 9000 | 1000 |
//! | `messaging.memory_lease_ms` | without a broker: how long the instance with messages in memory keeps the right to send; at least 500 | 5000 |
//! | `messaging.circuit_wait` | a message that found a circuit open waits beside the others instead of using an attempt | `true` |
//! | `messaging.circuit_wait_max_ms` | the longest pause before it asks the circuit again | 5000 |
//! | `messaging.circuit_wait_limit_ms` | after so long, an open circuit uses attempts again; 0 waits as long as it takes | 0 |
//! | `messaging.circuit_waiting` | messages of one function that may wait beside the others | twice the `concurrency` |
//! | `messaging.consumers.<name>` | `enabled`, `concurrency`, `retries` and `group` of one function | |

#[cfg(feature = "asyncapi")]
#[doc(hidden)]
#[allow(missing_docs)]
pub mod asyncapi;
pub mod broker;
mod cloud_events;
mod consumer;
mod kept;
mod memory;
mod message;
pub mod messages;
#[cfg(feature = "outbox")]
mod outbox;
/// The section `messaging` of the configuration.
pub mod settings;

use scafra::{extension::Extension, prelude::*};

pub use broker::{Broker, BrokerError, Delivery, Receipt, Subscriber, Subscription};
pub use cloud_events::MessageFormat;
pub use consumer::ConsumerReport;
pub use kept::KeptMessages;
pub use memory::MemoryBroker;
pub use message::{received, Envelope, Message, Received, Unusable};
pub use messages::{Messages, SendError};
#[cfg(feature = "outbox")]
pub use outbox::{INBOX, OUTBOX};
pub use scafra_macros::{on_message, Message};
pub use settings::{ConsumerSettings, MessagingSettings};

/// Used by `#[on_message(once)]`.
#[cfg(feature = "outbox")]
#[doc(hidden)]
#[macro_export]
macro_rules! __require_outbox {
    () => {};
}
/// Used by `#[on_message(once)]`.
#[cfg(not(feature = "outbox"))]
#[doc(hidden)]
#[macro_export]
macro_rules! __require_outbox {
    () => {
        compile_error!(
            "`once` saves which messages were handled in the database; select the feature `outbox` of `scafra-messaging`"
        );
    };
}

/// Used by `#[derive(Message)]`.
#[cfg(feature = "asyncapi")]
#[doc(hidden)]
#[macro_export]
macro_rules! __describe_message {
    ($message:ty, $name:literal, $text:literal) => {
        const _: () = {
            use $crate::asyncapi::{inventory, Known as _, MessageRecord, Probe, Unknown as _};
            inventory::submit! {
                MessageRecord {
                    topic: <$message as $crate::Message>::TOPIC,
                    name: $name,
                    text: $text,
                    schema: |generator| {
                        #[allow(clippy::needless_borrow)]
                        (&Probe::<$message>::new()).schema(generator)
                    },
                }
            }
        };
    };
}
/// Used by `#[derive(Message)]`.
#[cfg(not(feature = "asyncapi"))]
#[doc(hidden)]
#[macro_export]
macro_rules! __describe_message {
    ($($unused:tt)*) => {};
}

/// Used by `#[on_message]`.
#[cfg(feature = "asyncapi")]
#[doc(hidden)]
#[macro_export]
macro_rules! __describe_listener {
    ($message:ty, $name:expr, $group:expr, $text:literal) => {
        $crate::asyncapi::inventory::submit! {
            $crate::asyncapi::ListenerRecord {
                name: $name,
                topic: <$message as $crate::Message>::TOPIC,
                group: $group,
                text: $text,
            }
        }
    };
}
/// Used by `#[on_message]`.
#[cfg(not(feature = "asyncapi"))]
#[doc(hidden)]
#[macro_export]
macro_rules! __describe_listener {
    ($($unused:tt)*) => {};
}

/// Used by the attributes.
#[doc(hidden)]
pub mod __private {
    pub use crate::consumer::Function;
}

/// Used unless the application provides its own.
#[cfg(feature = "outbox")]
#[provides(default, keep)]
pub async fn messages(
    settings: Settings<MessagingSettings>,
    broker: Option<Arc<dyn Broker>>,
    database: Db,
    clock: Clock,
    extension: Extension,
) -> Result<Messages, SendError> {
    let store = outbox::Store::open(database, &extension, settings.memory_held).await?;
    Messages::for_application(&settings, broker, Some(store), clock, &extension)
}

/// Used unless the application provides its own.
#[cfg(not(feature = "outbox"))]
#[provides(default, keep)]
pub async fn messages(
    settings: Settings<MessagingSettings>,
    broker: Option<Arc<dyn Broker>>,
    clock: Clock,
    extension: Extension,
) -> Result<Messages, SendError> {
    Messages::for_application(&settings, broker, clock, &extension)
}

scafra::module!();
