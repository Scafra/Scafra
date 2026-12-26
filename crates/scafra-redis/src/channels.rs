//! Live messages of `scafra-channels` for every instance.

use std::time::Duration;

use futures_util::StreamExt;
use redis::AsyncCommands;
use scafra::{extension::Extension, prelude::*};
use scafra_channels::{Channels, Letter, Relay};
use serde::{Deserialize, Serialize};
use tokio::sync::mpsc;

use crate::Redis;

/// Messages wait here while the server is slow. More are dropped, because old
/// news helps nobody.
const WAITING: usize = 10_000;

/// Passes messages on. The application uses it when `redis.channels` is `true`.
#[derive(Debug, Clone)]
pub struct SharedChannels {
    waiting: mpsc::Sender<Letter>,
    topic: String,
}

#[derive(Serialize, Deserialize)]
struct Sent {
    /// The instance, which does not need its own message.
    from: String,
    letter: Letter,
}

impl Relay for SharedChannels {
    fn pass_on(&self, letter: &Letter) {
        if self.waiting.try_send(letter.clone()).is_err() {
            tracing::warn!("a live message did not reach the other instances");
        }
    }
}

impl SharedChannels {
    /// Connects `channels` to those of every instance that uses the same
    /// `topic`. The work ends when the last clone of `channels` is gone.
    pub fn connect(redis: Redis, channels: &Channels, topic: impl Into<String>) -> Self {
        let topic = topic.into();
        let (waiting, letters) = mpsc::channel(WAITING);
        let relay = Self {
            waiting,
            topic: topic.clone(),
        };
        let from = crate::instance_name();
        if channels.relay_with(relay.clone()) {
            tokio::spawn(send(redis.clone(), topic.clone(), from.clone(), letters));
            tokio::spawn(receive(redis, topic, from, channels.clone()));
        }
        relay
    }

    /// Where the instances meet.
    pub fn topic(&self) -> &str {
        &self.topic
    }
}

async fn send(redis: Redis, topic: String, from: String, mut letters: mpsc::Receiver<Letter>) {
    while let Some(letter) = letters.recv().await {
        let from = from.clone();
        let Ok(text) = serde_json::to_string(&Sent { from, letter }) else {
            continue;
        };
        let sent = redis.connection().publish::<_, _, ()>(&topic, text).await;
        if let Err(error) = sent {
            tracing::warn!(%error, "a live message did not reach the other instances");
        }
    }
}

async fn receive(redis: Redis, topic: String, from: String, channels: Channels) {
    let mut wait = Duration::from_millis(100);
    loop {
        match listen(&redis, &topic, &from, &channels).await {
            // The connection has worked, so the next one probably does.
            Ok(()) => wait = Duration::from_millis(100),
            Err(error) => tracing::warn!(%error, "live messages of other instances are missed"),
        }
        tokio::time::sleep(wait).await;
        wait = (wait * 2).min(Duration::from_secs(10));
    }
}

async fn listen(
    redis: &Redis,
    topic: &str,
    from: &str,
    channels: &Channels,
) -> Result<(), redis::RedisError> {
    let mut messages = redis.client.get_async_pubsub().await?;
    messages.subscribe(topic).await?;
    let mut messages = messages.into_on_message();
    while let Some(message) = messages.next().await {
        match serde_json::from_slice::<Sent>(message.get_payload_bytes()) {
            Ok(sent) if sent.from != from => channels.deliver(sent.letter),
            Ok(_) => {}
            Err(error) => tracing::warn!(%error, "a live message of another version was dropped"),
        }
    }
    Ok(())
}

/// Shares the messages of the channels when `redis.channels` is true.
#[provides(keep, when = "redis.channels")]
pub fn shared_channels(redis: Redis, channels: Channels, extension: Extension) -> SharedChannels {
    let topic = match extension.test_name() {
        // Topics are the same in every database of the server.
        Some(test) => format!("{}:channels:{test}", extension.application()),
        None => format!("{}:channels", extension.application()),
    };
    SharedChannels::connect(redis, &channels, topic)
}
