#![forbid(unsafe_code)]
#![warn(missing_docs)]
//! NATS JetStream for `scafra-messaging`.
//!
//! Add the crate to `Cargo.toml`. Nothing else in the code changes.
//!
//! | Setting | Meaning | Default |
//! |---|---|---|
//! | `nats.url` | `nats://host:4222`, or `tls://` | a container in debug builds |
//! | `nats.credentials_file` | a `.creds` file | |
//! | `nats.token` | a token | |
//! | `nats.username`, `nats.password` | a user | |
//! | `nats.ca_file` | a certificate authority to trust, as PEM | |
//! | `nats.replicas` | of streams that the application makes | 1 |
//! | `nats.max_age_days` | how long the streams keep messages; 0 is forever | 7 |
//!
//! Each topic is a stream, and each group is a durable consumer. The server
//! drops a message that the outbox sends again within two minutes.

use std::{path::PathBuf, time::Duration};

use async_nats::{
    jetstream::{
        self,
        consumer::{pull, AckPolicy, DeliverPolicy},
        context::{PublishError, PublishErrorKind},
        message::{Acker, PublishMessage},
        stream, AckKind,
    },
    Client, ConnectOptions, HeaderMap,
};
use async_trait::async_trait;
use futures_util::StreamExt;
use scafra::{
    extension::{Container, Extension},
    foundation::Secret,
    prelude::*,
};
use scafra_messaging::{
    Broker, BrokerError, Delivery, Envelope, Receipt, Subscriber, Subscription,
};
use serde::{Deserialize, Serialize};
use tokio::{
    sync::{mpsc, OnceCell},
    task::AbortHandle,
};

/// The section `nats` of the configuration.
#[derive(Debug, Clone, Serialize, Deserialize, Config)]
#[config(prefix = "nats")]
#[serde(default)]
pub struct NatsSettings {
    /// Where the servers are, separated by commas.
    pub url: Option<String>,
    /// A file with the credentials of a user.
    pub credentials_file: Option<PathBuf>,
    /// A token to sign in with.
    pub token: Option<Secret>,
    /// The user.
    pub username: Option<String>,
    /// The password.
    pub password: Option<Secret>,
    /// A certificate to trust, as PEM.
    pub ca_file: Option<PathBuf>,
    /// How many servers keep the messages.
    pub replicas: usize,
    /// How long messages are kept.
    pub max_age_days: u64,
}

impl Default for NatsSettings {
    fn default() -> Self {
        Self {
            url: None,
            credentials_file: None,
            token: None,
            username: None,
            password: None,
            ca_file: None,
            replicas: 1,
            max_age_days: 7,
        }
    }
}

/// The server gives a message to another instance when it has heard nothing for
/// this long.
const ACK_WAIT: Duration = Duration::from_secs(30);
const KEY: &str = "scafra-key";

/// Connects when the first message is sent or received.
pub struct Nats {
    settings: NatsSettings,
    extension: Extension,
    client: OnceCell<Client>,
}

impl Nats {
    fn client(&self) -> Result<&Client, BrokerError> {
        self.client
            .get()
            .ok_or_else(|| BrokerError::unavailable("there is no connection to NATS yet"))
    }

    fn jetstream(&self) -> Result<jetstream::Context, BrokerError> {
        Ok(jetstream::new(self.client()?.clone()))
    }

    async fn options(&self) -> Result<ConnectOptions, BrokerError> {
        let settings = &self.settings;
        let mut options = ConnectOptions::new()
            .name(self.extension.application())
            .connection_timeout(Duration::from_secs(5));
        if let Some(file) = &settings.credentials_file {
            options = options.credentials_file(file).await.map_err(|error| {
                BrokerError::Settings(format!("`nats.credentials_file` cannot be read: {error}"))
            })?;
        }
        if let Some(token) = &settings.token {
            options = options.token(token.expose().to_owned());
        }
        if let (Some(username), Some(password)) = (&settings.username, &settings.password) {
            options = options.user_and_password(username.clone(), password.expose().to_owned());
        }
        if let Some(file) = &settings.ca_file {
            options = options.add_root_certificates(file.clone());
        }
        Ok(options)
    }

    async fn open(&self) -> Result<Client, BrokerError> {
        let (url, in_container) = match &self.settings.url {
            Some(url) => (url.clone(), false),
            None => {
                let service = self
                    .extension
                    .dev_service(container)
                    .await
                    .map_err(BrokerError::unavailable)?
                    .ok_or_else(|| {
                        BrokerError::Settings(
                            "set `nats.url`, for example `nats://nats.example.com:4222`".to_owned(),
                        )
                    })?;
                (format!("nats://127.0.0.1:{}", service.port()), true)
            }
        };
        let mut left = if in_container { 60 } else { 1 };
        loop {
            match self.options().await?.connect(url.as_str()).await {
                Ok(client) => return Ok(client),
                Err(error) => {
                    left -= 1;
                    if left == 0 {
                        return Err(BrokerError::unavailable(error));
                    }
                    tokio::time::sleep(Duration::from_millis(250)).await;
                }
            }
        }
    }
}

fn container() -> Container {
    Container::new("nats", "nats:2.12-alpine", 4222).arguments(["--jetstream"])
}

/// The names of streams and consumers have no dots.
fn plain(name: &str) -> String {
    name.replace('.', "__")
}

fn failed(error: PublishError) -> BrokerError {
    match error.kind() {
        PublishErrorKind::MaxPayloadExceeded => BrokerError::refused(error),
        _ => BrokerError::unavailable(error),
    }
}

fn outgoing(message: &Envelope) -> PublishMessage {
    let mut headers = HeaderMap::new();
    for (name, value) in message.all_headers() {
        headers.insert(name, value);
    }
    if let Some(key) = &message.key {
        // A header has no line breaks.
        headers.insert(KEY, key.replace(['\r', '\n'], " "));
    }
    PublishMessage::build()
        .headers(headers)
        .message_id(&message.id)
        .payload(message.body.clone().into())
}

#[async_trait]
impl Broker for Nats {
    fn system(&self) -> &'static str {
        "nats"
    }

    async fn connect(&self) -> Result<(), BrokerError> {
        self.client.get_or_try_init(|| self.open()).await.map(drop)
    }

    async fn create_topic(&self, topic: &str) -> Result<(), BrokerError> {
        let stream = self
            .jetstream()?
            .get_or_create_stream(stream::Config {
                name: plain(topic),
                subjects: vec![topic.to_owned()],
                max_age: Duration::from_secs(self.settings.max_age_days.saturating_mul(86_400)),
                num_replicas: self.settings.replicas.max(1),
                ..stream::Config::default()
            })
            .await
            .map_err(BrokerError::unavailable)?;
        let subjects = &stream.cached_info().config.subjects;
        if subjects.iter().any(|subject| subject == topic) {
            Ok(())
        } else {
            Err(BrokerError::Settings(format!(
                "the stream `{}` is there, and has other subjects than `{topic}`: {}",
                plain(topic),
                subjects.join(", ")
            )))
        }
    }

    async fn send(&self, messages: &[Envelope]) -> Vec<Result<(), BrokerError>> {
        let jetstream = match self.jetstream() {
            Ok(jetstream) => jetstream,
            Err(error) => {
                let text = error.to_string();
                return messages
                    .iter()
                    .map(|_| Err(BrokerError::unavailable(text.clone())))
                    .collect();
            }
        };
        let mut sending = Vec::with_capacity(messages.len());
        for message in messages {
            sending.push(
                jetstream
                    .send_publish(message.topic.clone(), outgoing(message))
                    .await,
            );
        }
        let mut results = Vec::with_capacity(messages.len());
        for sent in sending {
            results.push(match sent {
                Ok(confirmed) => confirmed.await.map(drop).map_err(failed),
                Err(error) => Err(failed(error)),
            });
        }
        results
    }

    async fn subscribe(
        &self,
        subscription: &Subscription,
    ) -> Result<Box<dyn Subscriber>, BrokerError> {
        let name = plain(&subscription.group);
        let consumer = self
            .jetstream()?
            .get_stream(plain(&subscription.topic))
            .await
            .map_err(BrokerError::unavailable)?
            .get_or_create_consumer(
                &name,
                pull::Config {
                    durable_name: Some(name.clone()),
                    ack_policy: AckPolicy::Explicit,
                    ack_wait: ACK_WAIT,
                    deliver_policy: DeliverPolicy::All,
                    filter_subject: subscription.topic.clone(),
                    ..pull::Config::default()
                },
            )
            .await
            .map_err(BrokerError::unavailable)?;
        let (sender, receiver) = mpsc::channel(subscription.concurrency.max(1));
        let batch = subscription.concurrency.max(1);
        let task = tokio::spawn(async move {
            loop {
                // Nothing is taken before there is a place for it.
                if sender.reserve_many(batch).await.is_err() {
                    return;
                }
                let result = receive(&consumer, batch, &sender).await;
                if let Err(error) = result {
                    let _ = sender.send(Err(error)).await;
                    return;
                }
            }
        });
        Ok(Box::new(Reader {
            receiver,
            _task: Stop(task.abort_handle()),
        }))
    }

    async fn is_healthy(&self) -> bool {
        self.client().is_ok_and(|client| {
            client.connection_state() == async_nats::connection::State::Connected
        })
    }

    async fn close(&self) {
        if let Ok(client) = self.client() {
            // What was confirmed last can still be on its way.
            let _ = tokio::time::timeout(Duration::from_secs(2), client.flush()).await;
        }
    }
}

async fn receive(
    consumer: &jetstream::consumer::Consumer<pull::Config>,
    batch: usize,
    sender: &mpsc::Sender<Result<Delivery, BrokerError>>,
) -> Result<(), BrokerError> {
    let mut messages = consumer
        .batch()
        .max_messages(batch)
        .expires(Duration::from_secs(20))
        .messages()
        .await
        .map_err(BrokerError::unavailable)?;
    while let Some(message) = messages.next().await {
        let message = message.map_err(BrokerError::Unavailable)?;
        if sender.send(Ok(delivery(message))).await.is_err() {
            return Ok(());
        }
    }
    Ok(())
}

fn delivery(message: jetstream::Message) -> Delivery {
    let place = message.info().ok().map(|info| {
        let (stream, number) = (info.stream, info.stream_sequence);
        format!("{stream}/{number}")
    });
    let (message, acker) = message.split();
    let mut headers = message
        .headers
        .iter()
        .flat_map(HeaderMap::iter)
        .filter_map(|(name, values)| Some((name.to_string(), values.last()?.to_string())))
        .filter(|(name, _)| !name.starts_with("Nats-"))
        .collect::<Vec<_>>();
    let key = headers
        .iter()
        .position(|(name, _)| name == KEY)
        .map(|index| headers.swap_remove(index).1);
    Delivery {
        message: Envelope::arrived(
            message.subject.as_str(),
            key,
            headers,
            message.payload.to_vec(),
            || place.unwrap_or_default(),
        ),
        receipt: Box::new(Taken::new(acker)),
    }
}

struct Reader {
    receiver: mpsc::Receiver<Result<Delivery, BrokerError>>,
    _task: Stop,
}

struct Stop(AbortHandle);

impl Drop for Stop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

#[async_trait]
impl Subscriber for Reader {
    async fn next(&mut self) -> Result<Delivery, BrokerError> {
        self.receiver
            .recv()
            .await
            .unwrap_or_else(|| Err(BrokerError::unavailable("the consumer stopped")))
    }
}

/// Tells the server that somebody works on the message, until it is done.
struct Taken {
    acker: Option<Arc<Acker>>,
    _alive: Stop,
}

impl Taken {
    fn new(acker: Acker) -> Self {
        let acker = Arc::new(acker);
        let working = Arc::clone(&acker);
        let alive = tokio::spawn(async move {
            loop {
                tokio::time::sleep(ACK_WAIT / 3).await;
                if let Err(error) = working.ack_with(AckKind::Progress).await {
                    tracing::debug!(%error, "NATS does not know that a message is being handled");
                }
            }
        });
        Self {
            acker: Some(acker),
            _alive: Stop(alive.abort_handle()),
        }
    }
}

#[async_trait]
impl Receipt for Taken {
    async fn confirm(mut self: Box<Self>) -> Result<(), BrokerError> {
        match self.acker.take() {
            // The server answers, so it is certain.
            Some(acker) => acker.double_ack().await.map_err(BrokerError::Unavailable),
            None => Ok(()),
        }
    }
}

impl Drop for Taken {
    /// Another instance gets the message at once, and not when the time is up.
    fn drop(&mut self) {
        if let (Some(acker), Ok(runtime)) =
            (self.acker.take(), tokio::runtime::Handle::try_current())
        {
            runtime.spawn(async move {
                let _ = acker.ack_with(AckKind::Nak(None)).await;
            });
        }
    }
}

/// Used unless the application provides its own.
#[provides(default)]
pub fn nats(settings: Settings<NatsSettings>, extension: Extension) -> Arc<dyn Broker> {
    Arc::new(Nats {
        settings: NatsSettings::clone(&settings),
        extension,
        client: OnceCell::new(),
    })
}

scafra::module!();
