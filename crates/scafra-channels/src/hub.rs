//! Who follows what in this instance.

use std::{
    collections::HashMap,
    sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError},
};

use scafra::{extension::after_commit, prelude::*};
use serde::{Deserialize, Serialize};
use tokio::sync::broadcast;

use crate::names;

/// What a client can be behind before it misses something.
const WAITING: usize = 64;

/// Why a message was not sent.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum ChannelError {
    /// Such as an empty one, or one with a line break.
    #[error("`{0}` cannot be the name of a channel")]
    Name(String),
    /// A channel has no name, or one that cannot be used.
    #[error("a user without a name has no channel")]
    NoName,
    /// The value cannot be written as JSON.
    #[error("the message cannot be JSON: {0}")]
    Message(#[from] serde_json::Error),
}

impl From<ChannelError> for AppError {
    fn from(error: ChannelError) -> Self {
        Self::internal(error)
    }
}

/// A message on its way.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Letter {
    /// Where it is sent.
    pub channel: String,
    /// What kind of message it is.
    pub event: String,
    /// JSON.
    pub data: String,
}

/// Carries messages to other instances. `scafra-redis` has one.
pub trait Relay: Send + Sync {
    /// Must not wait. The message does not come back through
    /// [`Channels::deliver`] in this instance.
    fn pass_on(&self, letter: &Letter);
}

#[derive(Default)]
struct Inner {
    followed: Mutex<HashMap<String, broadcast::Sender<Arc<Letter>>>>,
    relay: OnceLock<Box<dyn Relay>>,
}

/// Sends messages to those who follow a channel. Clones are the same.
#[derive(Clone, Default)]
pub struct Channels(Arc<Inner>);

impl std::fmt::Debug for Channels {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.debug_struct("Channels").finish_non_exhaustive()
    }
}

impl Channels {
    /// Channels in this process only.
    pub fn new() -> Self {
        Self::default()
    }

    /// Sends to everybody who follows the channel now. In a transaction it is
    /// sent after the commit, and not at all after a rollback.
    pub async fn send<T: Serialize>(
        &self,
        channel: &str,
        event: &str,
        value: &T,
    ) -> Result<(), ChannelError> {
        if !names::is_valid(channel) {
            return Err(ChannelError::Name(channel.to_owned()));
        }
        self.post(channel.to_owned(), event, value).await
    }

    /// Sends to one user, who follows `me`. The tenant of the user counts too.
    pub async fn send_to<T: Serialize>(
        &self,
        user: &CurrentUser,
        event: &str,
        value: &T,
    ) -> Result<(), ChannelError> {
        let channel = names::of_user(user).ok_or(ChannelError::NoName)?;
        self.post(channel, event, value).await
    }

    async fn post<T: Serialize>(
        &self,
        channel: String,
        event: &str,
        value: &T,
    ) -> Result<(), ChannelError> {
        let letter = Letter {
            channel,
            event: event.to_owned(),
            data: serde_json::to_string(value)?,
        };
        let channels = self.clone();
        after_commit(async move {
            if let Some(relay) = channels.0.relay.get() {
                relay.pass_on(&letter);
            }
            channels.deliver(letter);
        })
        .await;
        Ok(())
    }

    /// How many connections of this instance follow the channel.
    pub fn followers(&self, channel: &str) -> usize {
        self.followed()
            .get(channel)
            .map_or(0, broadcast::Sender::receiver_count)
    }

    /// For a [`Relay`]: gives a message to the connections of this instance.
    pub fn deliver(&self, letter: Letter) {
        if let Some(sender) = self.followed().get(&letter.channel) {
            let _ = sender.send(Arc::new(letter));
        }
    }

    /// `false` when there is one already.
    pub fn relay_with(&self, relay: impl Relay + 'static) -> bool {
        self.0.relay.set(Box::new(relay)).is_ok()
    }

    fn followed(&self) -> MutexGuard<'_, HashMap<String, broadcast::Sender<Arc<Letter>>>> {
        let followed = &self.0.followed;
        followed.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn follow(&self, channel: String) -> Following {
        let receiver = self
            .followed()
            .entry(channel.clone())
            .or_insert_with(|| broadcast::channel(WAITING).0)
            .subscribe();
        Following {
            receiver: Some(receiver),
            channel,
            channels: self.clone(),
        }
    }
}

/// Ends when it is dropped.
pub(crate) struct Following {
    receiver: Option<broadcast::Receiver<Arc<Letter>>>,
    channel: String,
    channels: Channels,
}

impl Following {
    /// `None` when something was missed.
    pub(crate) async fn next(&mut self) -> Option<Arc<Letter>> {
        match &mut self.receiver {
            Some(receiver) => receiver.recv().await.ok(),
            None => None,
        }
    }
}

impl Drop for Following {
    fn drop(&mut self) {
        let mut followed = self.channels.followed();
        self.receiver = None;
        let last = |sender: &broadcast::Sender<_>| sender.receiver_count() == 0;
        if followed.get(&self.channel).is_some_and(last) {
            followed.remove(&self.channel);
        }
    }
}
