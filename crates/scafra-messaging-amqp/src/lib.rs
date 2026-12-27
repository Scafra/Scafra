#![forbid(unsafe_code)]
#![warn(missing_docs)]
//! RabbitMQ for `scafra-messaging`, and other servers that speak AMQP 0.9.1.
//!
//! Add the crate to `Cargo.toml`. Nothing else in the code changes.
//!
//! | Setting | Meaning | Default |
//! |---|---|---|
//! | `amqp.url` | `amqp://user:password@host:5672/vhost`, or `amqps://` | a container in debug builds |
//! | `amqp.queue_type` | `quorum`, or `classic` for a server without them | `quorum` |
//! | `amqp.needs_queue` | a message waits in the outbox until some group has a queue for it | `true` |
//!
//! Each topic is a fanout exchange, and each group is a durable queue. RabbitMQ
//! drops a message that no queue wants. With `amqp.needs_queue`, that is an
//! error, so the message is sent again until the first service that reads it has
//! been started. Turn it off when nobody needs to read what is sent.

use std::{sync::Mutex, time::Duration};

use async_trait::async_trait;
use futures_util::StreamExt;
use lapin::{
    options::{
        BasicAckOptions, BasicConsumeOptions, BasicPublishOptions, BasicQosOptions,
        ConfirmSelectOptions, ExchangeDeclareOptions, QueueBindOptions, QueueDeclareOptions,
    },
    types::{AMQPValue, FieldTable},
    BasicProperties, Channel, Confirmation, Connection, ConnectionProperties, Consumer,
    ExchangeKind,
};
use scafra::{
    extension::{Container, Extension},
    foundation::Secret,
    prelude::*,
};
use scafra_messaging::{
    Broker, BrokerError, Delivery, Envelope, Receipt, Subscriber, Subscription,
};
use serde::{Deserialize, Serialize};
use tokio::sync::{Mutex as AsyncMutex, OnceCell};

/// The section `amqp` of the configuration.
#[derive(Debug, Clone, Serialize, Deserialize, Config)]
#[config(prefix = "amqp")]
#[serde(default)]
pub struct AmqpSettings {
    /// Where the server is, with user and password.
    pub url: Option<Secret>,
    /// What kind of queue is made.
    pub queue_type: QueueType,
    /// Whether a message that no queue takes is an error.
    pub needs_queue: bool,
}

/// What kind of queue is made.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum QueueType {
    /// Kept by several servers.
    #[default]
    Quorum,
    /// On one server only.
    Classic,
}

impl Default for AmqpSettings {
    fn default() -> Self {
        Self {
            url: None,
            queue_type: QueueType::Quorum,
            needs_queue: true,
        }
    }
}

const KEY: &str = "scafra-key";

/// Connects when the first message is sent or received, and again when the
/// connection is lost.
pub struct Amqp {
    settings: AmqpSettings,
    extension: Extension,
    address: OnceCell<Secret>,
    in_container: bool,
    connection: AsyncMutex<Option<Arc<Connection>>>,
    sending: AsyncMutex<Option<Channel>>,
    /// For a warning that is only given once.
    warned: Mutex<Vec<String>>,
}

impl Amqp {
    async fn address(&self) -> Result<Secret, BrokerError> {
        if let Some(url) = &self.settings.url {
            return Ok(url.clone());
        }
        let service = self
            .extension
            .dev_service(|| Container::new("rabbitmq", "rabbitmq:4-alpine", 5672))
            .await
            .map_err(BrokerError::unavailable)?
            .ok_or_else(|| {
                BrokerError::Settings(
                    "set `amqp.url`, for example with the environment variable SCAFRA_AMQP_URL"
                        .to_owned(),
                )
            })?;
        Ok(Secret::new(format!(
            "amqp://guest:guest@127.0.0.1:{}/%2f",
            service.port()
        )))
    }

    async fn connection(&self) -> Result<Arc<Connection>, BrokerError> {
        let mut current = self.connection.lock().await;
        if let Some(connection) = current
            .as_ref()
            .filter(|connection| connection.status().connected())
        {
            return Ok(Arc::clone(connection));
        }
        let address = self.address.get_or_try_init(|| self.address()).await?;
        let name = self.extension.application();
        let properties = || ConnectionProperties::default().with_connection_name(name.into());
        let mut left = if self.in_container { 120 } else { 1 };
        let connection = loop {
            let opening = Connection::connect(address.expose(), properties());
            let opened = tokio::time::timeout(Duration::from_secs(10), opening).await;
            // The errors do not have the address, which has a password.
            let error = match opened {
                Ok(Ok(connection)) => break Arc::new(connection),
                Ok(Err(error)) => error.to_string(),
                Err(_) => "no answer".to_owned(),
            };
            left -= 1;
            if left == 0 {
                return Err(BrokerError::unavailable(error));
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
        };
        *current = Some(Arc::clone(&connection));
        Ok(connection)
    }

    async fn channel(&self) -> Result<Channel, BrokerError> {
        self.connection()
            .await?
            .create_channel()
            .await
            .map_err(BrokerError::unavailable)
    }

    /// The channel that messages are sent on, one batch at a time.
    async fn channel_for_sending(
        &self,
        current: &mut Option<Channel>,
    ) -> Result<Channel, BrokerError> {
        if let Some(channel) = current
            .as_ref()
            .filter(|channel| channel.status().connected())
        {
            return Ok(channel.clone());
        }
        let channel = self.channel().await?;
        channel
            .confirm_select(ConfirmSelectOptions::default())
            .await
            .map_err(BrokerError::unavailable)?;
        *current = Some(channel.clone());
        Ok(channel)
    }

    async fn declare_topic(&self, channel: &Channel, topic: &str) -> Result<(), BrokerError> {
        let options = ExchangeDeclareOptions {
            durable: true,
            ..ExchangeDeclareOptions::default()
        };
        channel
            .exchange_declare(
                topic.into(),
                ExchangeKind::Fanout,
                options,
                FieldTable::default(),
            )
            .await
            .map_err(BrokerError::unavailable)
    }

    async fn declare_queue(
        &self,
        channel: &Channel,
        queue: &str,
        topic: &str,
    ) -> Result<(), BrokerError> {
        let mut arguments = FieldTable::default();
        if self.settings.queue_type == QueueType::Quorum {
            let text = |text: &str| AMQPValue::LongString(text.into());
            arguments.insert("x-queue-type".into(), text("quorum"));
            // Since version 4 the server drops a message after 20 deliveries.
            arguments.insert("x-delivery-limit".into(), AMQPValue::LongInt(-1));
        }
        let options = QueueDeclareOptions {
            durable: true,
            ..QueueDeclareOptions::default()
        };
        channel
            .queue_declare(queue.into(), options, arguments)
            .await
            .map_err(BrokerError::unavailable)?;
        channel
            .queue_bind(
                queue.into(),
                topic.into(),
                "".into(),
                QueueBindOptions::default(),
                FieldTable::default(),
            )
            .await
            .map_err(BrokerError::unavailable)
    }

    fn answer(&self, topic: &str, confirmation: Confirmation) -> Result<(), BrokerError> {
        match confirmation {
            Confirmation::Ack(None) => Ok(()),
            Confirmation::Ack(Some(_)) => {
                let mut warned = scafra_lock(&self.warned);
                if !warned.iter().any(|known| known == topic) {
                    warned.push(topic.to_owned());
                    tracing::warn!(
                        topic,
                        "no queue takes these messages yet; they wait until a service reads them, or until `amqp.needs_queue` is `false`"
                    );
                }
                Err(BrokerError::unavailable(format!(
                    "no service has a queue for `{topic}` yet"
                )))
            }
            Confirmation::Nack(_) => Err(BrokerError::unavailable("RabbitMQ could not save it")),
            Confirmation::NotRequested => {
                Err(BrokerError::unavailable("RabbitMQ does not confirm"))
            }
        }
    }
}

fn scafra_lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn properties(message: &Envelope) -> BasicProperties {
    let mut headers = FieldTable::default();
    let text = |text: &str| AMQPValue::LongString(text.into());
    for (name, value) in message.all_headers() {
        headers.insert(name.into(), text(value));
    }
    if let Some(key) = &message.key {
        headers.insert(KEY.into(), text(key));
    }
    let content_type = message
        .headers
        .get("content-type")
        .map_or("application/json", String::as_str);
    BasicProperties::default()
        // Saved on the disk.
        .with_delivery_mode(2)
        .with_content_type(content_type.into())
        .with_message_id(message.id.as_str().into())
        .with_headers(headers)
}

#[async_trait]
impl Broker for Amqp {
    fn system(&self) -> &'static str {
        "rabbitmq"
    }

    async fn connect(&self) -> Result<(), BrokerError> {
        self.connection().await.map(drop)
    }

    async fn create_topic(&self, topic: &str) -> Result<(), BrokerError> {
        let channel = self.channel().await?;
        self.declare_topic(&channel, topic).await
    }

    async fn create_dead_topic(&self, topic: &str) -> Result<(), BrokerError> {
        let channel = self.channel().await?;
        self.declare_topic(&channel, topic).await?;
        self.declare_queue(&channel, topic, topic).await
    }

    async fn create_group(&self, subscription: &Subscription) -> Result<(), BrokerError> {
        let Subscription { topic, group, .. } = subscription;
        let channel = self.channel().await?;
        self.declare_topic(&channel, topic).await?;
        self.declare_queue(&channel, &format!("{topic}.{group}"), topic)
            .await
    }

    async fn send(&self, messages: &[Envelope]) -> Vec<Result<(), BrokerError>> {
        let mut sending = self.sending.lock().await;
        let channel = match self.channel_for_sending(&mut sending).await {
            Ok(channel) => channel,
            Err(error) => {
                let text = error.to_string();
                return messages
                    .iter()
                    .map(|_| Err(BrokerError::unavailable(text.clone())))
                    .collect();
            }
        };
        let options = BasicPublishOptions {
            mandatory: self.settings.needs_queue,
            ..BasicPublishOptions::default()
        };
        let mut sent = Vec::with_capacity(messages.len());
        for message in messages {
            sent.push(
                channel
                    .basic_publish(
                        message.topic.as_str().into(),
                        "".into(),
                        options,
                        &message.body,
                        properties(message),
                    )
                    .await,
            );
        }
        let mut results = Vec::with_capacity(messages.len());
        for (message, sent) in messages.iter().zip(sent) {
            results.push(match sent {
                Ok(confirmed) => match confirmed.await {
                    Ok(confirmation) => self.answer(&message.topic, confirmation),
                    Err(error) => Err(BrokerError::unavailable(error)),
                },
                Err(error) => Err(BrokerError::unavailable(error)),
            });
        }
        results
    }

    async fn subscribe(
        &self,
        subscription: &Subscription,
    ) -> Result<Box<dyn Subscriber>, BrokerError> {
        let Subscription {
            topic,
            group,
            concurrency,
        } = subscription;
        let channel = self.channel().await?;
        self.declare_topic(&channel, topic).await?;
        let queue = format!("{topic}.{group}");
        self.declare_queue(&channel, &queue, topic).await?;
        let prefetch = u16::try_from(concurrency.saturating_mul(2)).unwrap_or(u16::MAX);
        channel
            .basic_qos(prefetch, BasicQosOptions::default())
            .await
            .map_err(BrokerError::unavailable)?;
        let messages = channel
            .basic_consume(
                queue.into(),
                "".into(),
                BasicConsumeOptions::default(),
                FieldTable::default(),
            )
            .await
            .map_err(BrokerError::unavailable)?;
        Ok(Box::new(Reader {
            topic: topic.clone(),
            channel,
            messages,
        }))
    }

    async fn is_healthy(&self) -> bool {
        self.connection
            .lock()
            .await
            .as_ref()
            .is_some_and(|connection| connection.status().connected())
    }

    async fn close(&self) {
        if let Some(connection) = self.connection.lock().await.take() {
            let closing = connection.close(200, "the application stops".into());
            let _ = tokio::time::timeout(Duration::from_secs(2), closing).await;
        }
    }
}

struct Reader {
    topic: String,
    channel: Channel,
    messages: Consumer,
}

#[async_trait]
impl Subscriber for Reader {
    async fn next(&mut self) -> Result<Delivery, BrokerError> {
        match self.messages.next().await {
            Some(Ok(message)) => Ok(delivery(&self.topic, message)),
            Some(Err(error)) => Err(BrokerError::unavailable(error)),
            None => Err(BrokerError::unavailable("the connection was closed")),
        }
    }

    /// The server gives what was not confirmed to another instance.
    async fn close(self: Box<Self>) {
        let _ = self
            .channel
            .close(200, "the application stops".into())
            .await;
    }
}

fn delivery(topic: &str, mut message: lapin::message::Delivery) -> Delivery {
    let mut headers = message
        .properties
        .headers()
        .iter()
        .flat_map(|table| table.inner())
        .filter_map(|(name, value)| {
            let value = match value {
                AMQPValue::LongString(text) => {
                    String::from_utf8_lossy(text.as_bytes()).into_owned()
                }
                AMQPValue::ShortString(text) => text.to_string(),
                _ => return None,
            };
            Some((name.to_string(), value))
        })
        .collect::<Vec<_>>();
    let key = headers
        .iter()
        .position(|(name, _)| name == KEY)
        .map(|index| headers.swap_remove(index).1);
    let id = message
        .properties
        .message_id()
        .as_ref()
        .map(ToString::to_string);
    let topic = topic.to_owned();
    let body = std::mem::take(&mut message.data);
    // Without an id, nothing can tell whether two deliveries are the same
    // message, and it is better to handle one twice than not at all.
    let id = id.unwrap_or_else(|| Envelope::new("", Vec::new()).id);
    Delivery {
        message: Envelope::arrived(topic, key, headers, body, || id),
        receipt: Box::new(Taken(message)),
    }
}

struct Taken(lapin::message::Delivery);

#[async_trait]
impl Receipt for Taken {
    async fn confirm(self: Box<Self>) -> Result<(), BrokerError> {
        self.0
            .ack(BasicAckOptions::default())
            .await
            .map(drop)
            .map_err(BrokerError::unavailable)
    }
}

/// Used unless the application provides its own.
#[provides(default)]
pub fn amqp(settings: Settings<AmqpSettings>, extension: Extension) -> Arc<dyn Broker> {
    Arc::new(Amqp {
        in_container: settings.url.is_none(),
        settings: AmqpSettings::clone(&settings),
        extension,
        address: OnceCell::new(),
        connection: AsyncMutex::default(),
        sending: AsyncMutex::default(),
        warned: Mutex::default(),
    })
}

scafra::module!();
