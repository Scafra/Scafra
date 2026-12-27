use std::collections::BTreeMap;

use scafra::prelude::*;
use serde::{Deserialize, Serialize};

use crate::MessageFormat;

/// The section `messaging` of the configuration.
#[derive(Debug, Clone, Serialize, Deserialize, Config)]
#[config(prefix = "messaging")]
#[serde(default)]
pub struct MessagingSettings {
    /// `false` starts no functions with `#[on_message]`. Messages are still
    /// sent.
    pub consume: bool,
    /// Keeps messages in this process. It is `true` in tests, and when there is
    /// no broker.
    pub memory: Option<bool>,
    /// Comes before the name of every topic, for example to separate
    /// environments that share a broker.
    pub prefix: String,
    /// How messages are written: `plain`, `cloudevents` with the attributes as
    /// headers, or `cloudevents-structured` with one JSON document. All of them
    /// can be received, whatever is chosen here.
    pub format: MessageFormat,
    /// Who sends, in a CloudEvent: an address such as `https://shop.example.com`.
    /// Without it, `/` and the name of the application.
    pub source: Option<String>,
    /// Makes topics that are missing. What is there is never changed.
    pub create_topics: bool,
    /// How often a message is tried again.
    pub retries: u32,
    /// How long to wait before the second attempt.
    pub retry_delay_ms: u64,
    /// How long a function with `once` remembers which messages it has handled.
    pub remember_days: u32,
    /// How often the outbox is read for messages that another instance left.
    pub poll_ms: u64,
    /// What is different for one function.
    pub consumers: BTreeMap<String, ConsumerSettings>,
}

/// The settings of one function with `#[on_message]`. They replace what is
/// written there.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ConsumerSettings {
    /// Whether the function gets messages.
    pub enabled: Option<bool>,
    /// How many messages it handles at the same time.
    pub concurrency: Option<usize>,
    /// How often a message is tried again.
    pub retries: Option<u32>,
    /// The group that shares the messages.
    pub group: Option<String>,
}

impl Default for MessagingSettings {
    fn default() -> Self {
        Self {
            consume: true,
            memory: None,
            prefix: String::new(),
            format: MessageFormat::Plain,
            source: None,
            create_topics: true,
            retries: 4,
            retry_delay_ms: 200,
            remember_days: 7,
            poll_ms: 1_000,
            consumers: BTreeMap::new(),
        }
    }
}
