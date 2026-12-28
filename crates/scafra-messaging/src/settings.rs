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
    /// Without a broker, with the outbox: how many messages may be in memory
    /// before every function has handled them. They stay in the outbox until
    /// then. At most 9000.
    pub memory_held: usize,
    /// Without a broker, with the outbox: how long the instance that has
    /// messages in memory keeps the right to send. After a crash, the next
    /// start waits so long. It is renewed five times as often. At least 500.
    pub memory_lease_ms: u64,
    /// A message whose function found a circuit open, as with
    /// `ClientError::Rejected` (an error whose sources contain
    /// `Rejected::CircuitOpen`), waits until the circuit lets a call through,
    /// beside the others, so other keys go on. The function runs again each
    /// time it asks. `false` counts it as an attempt.
    pub circuit_wait: bool,
    /// The longest pause before such a message asks the circuit again. The
    /// pauses begin with `retry_delay_ms` and double.
    pub circuit_wait_max_ms: u64,
    /// After so long waiting for circuits, an open circuit counts as an
    /// attempt again. 0 waits as long as it takes.
    pub circuit_wait_limit_ms: u64,
    /// How many messages of one function may wait for a circuit beside the
    /// others. Without it, twice its `concurrency`. More wait in their lane.
    pub circuit_waiting: Option<usize>,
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
            memory_held: 1_000,
            memory_lease_ms: 5_000,
            circuit_wait: true,
            circuit_wait_max_ms: 5_000,
            circuit_wait_limit_ms: 0,
            circuit_waiting: None,
            consumers: BTreeMap::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_settings_have_safe_defaults_and_can_be_changed() {
        let settings = MessagingSettings::default();
        assert_eq!(
            (settings.memory_held, settings.memory_lease_ms),
            (1_000, 5_000)
        );
        assert!(settings.circuit_wait);
        assert_eq!(settings.circuit_wait_max_ms, 5_000);
        assert_eq!(settings.circuit_wait_limit_ms, 0);
        assert_eq!(settings.circuit_waiting, None);

        let written = serde_json::json!({
            "memory_held": 50,
            "memory_lease_ms": 2000,
            "circuit_wait": false,
            "circuit_wait_max_ms": 100,
            "circuit_wait_limit_ms": 60000,
            "circuit_waiting": 3,
        });
        let settings: MessagingSettings = serde_json::from_value(written).unwrap();
        assert_eq!(
            (settings.memory_held, settings.memory_lease_ms),
            (50, 2_000)
        );
        assert!(!settings.circuit_wait);
        assert_eq!(settings.circuit_wait_max_ms, 100);
        assert_eq!(settings.circuit_wait_limit_ms, 60_000);
        assert_eq!(settings.circuit_waiting, Some(3));
        // What 2.0.1 wrote is still read.
        let old: MessagingSettings =
            serde_json::from_value(serde_json::json!({"retries": 2})).unwrap();
        assert_eq!(
            (old.retries, old.memory_held, old.circuit_wait),
            (2, 1_000, true)
        );
    }
}
