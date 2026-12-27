#![forbid(unsafe_code)]
#![warn(missing_docs)]
//! Apache Kafka for `scafra-messaging`, and servers that speak its protocol,
//! such as Redpanda.
//!
//! Add the crate to `Cargo.toml`. Nothing else in the code changes.
//!
//! | Setting | Meaning | Default |
//! |---|---|---|
//! | `kafka.brokers` | `host:9092,other:9092` | a container in debug builds |
//! | `kafka.partitions` | of topics that the application makes | 3 |
//! | `kafka.replicas` | of topics that the application makes; -1 is what the server is set to | -1 |
//! | `kafka.tls` | TLS, with the feature `tls` | `false` |
//! | `kafka.ca_file` | a certificate authority to trust, as PEM | |
//! | `kafka.username`, `kafka.password` | SASL, with the feature `tls` | |
//! | `kafka.sasl_mechanism` | `PLAIN`, `SCRAM-SHA-256` or `SCRAM-SHA-512` | `SCRAM-SHA-512` |
//! | `kafka.options` | settings of librdkafka, for example `session.timeout.ms: 10000` | |
//!
//! Messages with the same key are in the same partition, chosen as the client
//! for Java does it. An instance confirms a message when all earlier ones in
//! its partition are done too, so none is lost when they are handled at the
//! same time.

mod reader;

use std::{collections::BTreeMap, future::IntoFuture, time::Duration};

use async_trait::async_trait;
use rdkafka::{
    admin::{AdminClient, AdminOptions, NewTopic, TopicReplication},
    client::DefaultClientContext,
    config::ClientConfig,
    error::KafkaError,
    message::{Header, OwnedHeaders},
    producer::{FutureProducer, FutureRecord, Producer},
    types::RDKafkaErrorCode,
};
use scafra::{
    extension::{Container, Extension},
    foundation::Secret,
    prelude::*,
};
use scafra_messaging::{Broker, BrokerError, Envelope, Subscriber, Subscription};
use serde::{Deserialize, Serialize};
use tokio::sync::OnceCell;

/// The section `kafka` of the configuration.
#[derive(Debug, Clone, Serialize, Deserialize, Config)]
#[config(prefix = "kafka")]
#[serde(default)]
pub struct KafkaSettings {
    /// The servers, separated by commas.
    pub brokers: Option<String>,
    /// How many partitions a new topic has.
    pub partitions: i32,
    /// How many servers keep a new topic.
    pub replicas: i32,
    /// Whether the connection is encrypted.
    pub tls: bool,
    /// A certificate to trust, as PEM.
    pub ca_file: Option<String>,
    /// The user.
    pub username: Option<String>,
    /// The password.
    pub password: Option<Secret>,
    /// How the user signs in, such as `SCRAM-SHA-512`.
    pub sasl_mechanism: String,
    /// Settings of librdkafka. They win over the others.
    pub options: BTreeMap<String, String>,
}

impl Default for KafkaSettings {
    fn default() -> Self {
        Self {
            brokers: None,
            partitions: 3,
            replicas: -1,
            tls: false,
            ca_file: None,
            username: None,
            password: None,
            sasl_mechanism: "SCRAM-SHA-512".to_owned(),
            options: BTreeMap::new(),
        }
    }
}

const PATIENCE: Duration = Duration::from_secs(5);

/// Connects when the first message is sent or received.
pub struct Kafka {
    settings: KafkaSettings,
    extension: Extension,
    connected: OnceCell<Connected>,
}

struct Connected {
    config: ClientConfig,
    producer: FutureProducer,
    admin: AdminClient<DefaultClientContext>,
}

impl Kafka {
    fn config(&self, brokers: &str) -> Result<ClientConfig, BrokerError> {
        let settings = &self.settings;
        let mut config = ClientConfig::new();
        config
            .set("bootstrap.servers", brokers)
            .set("client.id", self.extension.application());
        let protocol = match (settings.tls, settings.username.is_some()) {
            (false, false) => "plaintext",
            (true, false) => "ssl",
            (false, true) => "sasl_plaintext",
            (true, true) => "sasl_ssl",
        };
        if protocol != "plaintext" && !cfg!(feature = "tls") {
            return Err(BrokerError::Settings(
                "`kafka.tls` and `kafka.username` need the feature `tls` of `scafra-messaging-kafka`"
                    .to_owned(),
            ));
        }
        config.set("security.protocol", protocol);
        if let Some(file) = &settings.ca_file {
            config.set("ssl.ca.location", file);
        }
        if let (Some(username), Some(password)) = (&settings.username, &settings.password) {
            config
                .set("sasl.mechanism", &settings.sasl_mechanism)
                .set("sasl.username", username)
                .set("sasl.password", password.expose());
        }
        for (name, value) in &settings.options {
            config.set(name, value);
        }
        Ok(config)
    }

    fn connected(&self) -> Result<&Connected, BrokerError> {
        self.connected
            .get()
            .ok_or_else(|| BrokerError::unavailable("there is no connection to Kafka yet"))
    }

    /// Kafka says when it is ready by answering.
    async fn answers(producer: &FutureProducer) -> Result<(), BrokerError> {
        let producer = producer.clone();
        tokio::task::spawn_blocking(move || producer.client().fetch_metadata(None, PATIENCE))
            .await
            .map_err(BrokerError::unavailable)?
            .map(drop)
            .map_err(BrokerError::unavailable)
    }

    async fn open(&self) -> Result<Connected, BrokerError> {
        let (brokers, in_container) = match &self.settings.brokers {
            Some(brokers) => (brokers.clone(), false),
            None => {
                let service = self
                    .extension
                    .dev_service(container)
                    .await
                    .map_err(BrokerError::unavailable)?
                    .ok_or_else(|| {
                        BrokerError::Settings(
                            "set `kafka.brokers`, for example `kafka.example.com:9092`".to_owned(),
                        )
                    })?;
                (format!("127.0.0.1:{}", service.port()), true)
            }
        };
        let config = self.config(&brokers)?;
        let wrong = |error: KafkaError| BrokerError::Settings(format!("kafka: {error}"));
        let mut for_sending = ClientConfig::new();
        for_sending
            .set("enable.idempotence", "true")
            // Shorter than the outbox waits.
            .set("message.timeout.ms", "15000")
            .set("linger.ms", "2")
            .set("partitioner", "murmur2_random");
        for (name, value) in config.config_map() {
            // Settings for consumers are only a warning in the log here.
            if !reader::is_only_for_consumers(name) {
                for_sending.set(name.to_owned(), value.to_owned());
            }
        }
        let producer = for_sending.create::<FutureProducer>().map_err(wrong)?;
        let mut left = if in_container { 12 } else { 1 };
        while let Err(error) = Self::answers(&producer).await {
            left -= 1;
            if left == 0 {
                return Err(error);
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
        let admin = for_sending
            .create::<AdminClient<DefaultClientContext>>()
            .map_err(wrong)?;
        Ok(Connected {
            config,
            producer,
            admin,
        })
    }
}

/// A server without a JVM, which is ready in a second.
fn container() -> Container {
    Container::new("kafka", "apache/kafka-native:4.1.0", 9092)
        .known_port()
        .environment("KAFKA_NODE_ID", "1")
        .environment("KAFKA_PROCESS_ROLES", "broker,controller")
        .environment("KAFKA_LISTENERS", "PLAINTEXT://:9092,CONTROLLER://:9093")
        .environment("KAFKA_ADVERTISED_LISTENERS", "PLAINTEXT://127.0.0.1:{port}")
        .environment("KAFKA_CONTROLLER_LISTENER_NAMES", "CONTROLLER")
        .environment(
            "KAFKA_LISTENER_SECURITY_PROTOCOL_MAP",
            "PLAINTEXT:PLAINTEXT,CONTROLLER:PLAINTEXT",
        )
        .environment("KAFKA_CONTROLLER_QUORUM_VOTERS", "1@localhost:9093")
        .environment("KAFKA_OFFSETS_TOPIC_REPLICATION_FACTOR", "1")
        .environment("KAFKA_TRANSACTION_STATE_LOG_REPLICATION_FACTOR", "1")
        .environment("KAFKA_TRANSACTION_STATE_LOG_MIN_ISR", "1")
        .environment("KAFKA_GROUP_INITIAL_REBALANCE_DELAY_MS", "0")
        .environment("KAFKA_AUTO_CREATE_TOPICS_ENABLE", "false")
}

fn failed(error: KafkaError) -> BrokerError {
    match error.rdkafka_error_code() {
        Some(
            RDKafkaErrorCode::MessageSizeTooLarge
            | RDKafkaErrorCode::InvalidMessage
            | RDKafkaErrorCode::InvalidMessageSize
            | RDKafkaErrorCode::InvalidRecord,
        ) => BrokerError::refused(error),
        _ => BrokerError::unavailable(error),
    }
}

#[async_trait]
impl Broker for Kafka {
    fn system(&self) -> &'static str {
        "kafka"
    }

    async fn connect(&self) -> Result<(), BrokerError> {
        self.connected
            .get_or_try_init(|| self.open())
            .await
            .map(drop)
    }

    async fn create_topic(&self, topic: &str) -> Result<(), BrokerError> {
        let new = NewTopic::new(
            topic,
            self.settings.partitions.max(1),
            TopicReplication::Fixed(self.settings.replicas),
        );
        let options = AdminOptions::new().operation_timeout(Some(PATIENCE));
        let results = self
            .connected()?
            .admin
            .create_topics([&new], &options)
            .await
            .map_err(failed)?;
        for result in results {
            match result {
                Ok(_) | Err((_, RDKafkaErrorCode::TopicAlreadyExists)) => {}
                Err((topic, code)) => {
                    return Err(BrokerError::unavailable(format!(
                        "the topic `{topic}` could not be made: {code}"
                    )));
                }
            }
        }
        Ok(())
    }

    async fn send(&self, messages: &[Envelope]) -> Vec<Result<(), BrokerError>> {
        let producer = match self.connected() {
            Ok(connected) => &connected.producer,
            Err(error) => {
                let text = error.to_string();
                return messages
                    .iter()
                    .map(|_| Err(BrokerError::unavailable(text.clone())))
                    .collect();
            }
        };
        let sending = messages
            .iter()
            .map(|message| {
                let headers =
                    message
                        .all_headers()
                        .fold(OwnedHeaders::new(), |headers, (key, value)| {
                            headers.insert(Header {
                                key,
                                value: Some(value),
                            })
                        });
                let mut record = FutureRecord::<str, [u8]>::to(&message.topic)
                    .payload(&message.body)
                    .headers(headers);
                if let Some(key) = &message.key {
                    record = record.key(key);
                }
                producer.send_result(record).map_err(|(error, _)| error)
            })
            .collect::<Vec<_>>();
        let mut results = Vec::with_capacity(messages.len());
        for sent in sending {
            results.push(match sent {
                Ok(delivery) => match delivery.into_future().await {
                    Ok(Ok(_)) => Ok(()),
                    Ok(Err((error, _))) => Err(failed(error)),
                    Err(error) => Err(BrokerError::unavailable(error)),
                },
                Err(error) => Err(failed(error)),
            });
        }
        results
    }

    async fn subscribe(
        &self,
        subscription: &Subscription,
    ) -> Result<Box<dyn Subscriber>, BrokerError> {
        let connected = self.connected()?;
        reader::open(&connected.config, subscription)
    }

    async fn is_healthy(&self) -> bool {
        match self.connected() {
            Ok(connected) => Self::answers(&connected.producer).await.is_ok(),
            Err(_) => false,
        }
    }
}

/// Used unless the application provides its own.
#[provides(default)]
pub fn kafka(settings: Settings<KafkaSettings>, extension: Extension) -> Arc<dyn Broker> {
    Arc::new(Kafka {
        settings: KafkaSettings::clone(&settings),
        extension,
        connected: OnceCell::new(),
    })
}

scafra::module!();
