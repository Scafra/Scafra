#![forbid(unsafe_code)]
#![warn(missing_docs)]
//! Live messages to the users who may see them.
//!
//! ```ignore
//! /// Who may follow an order.
//! #[service]
//! pub struct OrderChannel {
//!     orders: Arc<Orders>,
//! }
//!
//! #[async_trait]
//! impl ChannelRule for OrderChannel {
//!     fn pattern(&self) -> &str {
//!         "orders/{id}"
//!     }
//!
//!     async fn allows(&self, user: Option<&CurrentUser>, channel: &Channel) -> Result<bool> {
//!         let order = self.orders.find(channel.parse("id")?).await?;
//!         Ok(user.and_then(CurrentUser::name) == Some(&order.customer))
//!     }
//! }
//!
//! // Anywhere else. It is sent when the transaction is saved.
//! channels.send("orders/7", "shipped", &shipped).await?;
//! channels.send_to(&user, "reminder", &reminder).await?;
//! ```
//!
//! A browser needs no library:
//!
//! ```js
//! const live = new EventSource("/channels?follow=me&follow=orders/7");
//! live.addEventListener("message", (message) => {
//!     const { channel, event, data } = JSON.parse(message.data);
//! });
//! ```
//!
//! The same address is also a web socket, which can follow more channels later:
//! send `{"follow": "orders/7"}` or `{"leave": "orders/7"}`.
//!
//! - A channel that no [`ChannelRule`] knows cannot be followed.
//! - `me` is the channel of the user who asks. Nobody can follow that of
//!   another user, and users with the same name in two tenants have each their
//!   own.
//! - Nobody can send through the address. Use a route for that.
//! - A client that is too slow, or has been away, does not get what it missed.
//!   The event `missed` says so. Read the current state from a route when the
//!   connection opens, and then.
//! - A connection ends after `channels.max_age_seconds`, so a user who has
//!   signed out is gone by then. Browsers connect again by themselves.
//!
//! Several instances share their messages with `scafra-redis`, the feature
//! `channels` and `redis.channels: true`.

pub mod hub;
pub mod names;
pub mod routes;

use scafra::prelude::*;
use serde::{Deserialize, Serialize};

pub use async_trait::async_trait;
pub use hub::{ChannelError, Channels, Letter, Relay};
pub use names::{Channel, ChannelRule};

/// The section `channels` of the configuration.
#[derive(Debug, Clone, Serialize, Deserialize, Config)]
#[config(prefix = "channels")]
#[serde(default)]
pub struct ChannelSettings {
    /// A connection is closed after this time, and the client opens a new one.
    pub max_age_seconds: u64,
    /// How many channels one connection can follow.
    pub max_followed: usize,
}

impl Default for ChannelSettings {
    fn default() -> Self {
        Self {
            max_age_seconds: 900,
            max_followed: 50,
        }
    }
}

/// Used unless the application provides its own.
#[provides(default, keep)]
pub fn channels() -> Channels {
    Channels::new()
}

scafra::module!();
