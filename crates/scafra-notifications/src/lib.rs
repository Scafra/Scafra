#![forbid(unsafe_code)]
#![warn(missing_docs)]
//! One message to a user, by mail, in an inbox, to a webhook and live.
//!
//! ```ignore
//! #[derive(Serialize)]
//! pub struct OrderShipped {
//!     number: u64,
//! }
//!
//! impl Notification for OrderShipped {
//!     const NAME: &'static str = "order_shipped";
//!
//!     fn ways(&self, ways: Ways) -> Ways {
//!         ways.inbox().live().webhook().mail(|address| {
//!             Mail::to(address)
//!                 .subject(format!("Order {} is on its way", self.number))
//!                 .text("It arrives tomorrow.")
//!         })
//!     }
//! }
//!
//! let to = Recipient::user(&user).mail(&customer.email).webhook(&hook.url, &hook.secret);
//! notifications.send(&to, &OrderShipped { number: 7 }).await?;
//! ```
//!
//! The recipient decides too: without [`Recipient::mail`], nothing is mailed.
//!
//! - In a transaction, everything is saved with it, and nothing is sent after a
//!   rollback.
//! - Mail and webhooks are jobs in the durable queue. Each is tried again by
//!   itself, so a webhook that is down does not send the mail twice. They are
//!   sent at least once.
//! - The inbox is the table `scafra_notifications`. Read it with
//!   [`Notifications::inbox`].
//! - `live`, with the feature of the same name, tells open pages through
//!   `scafra-channels`: the event has the name of the notification, on the
//!   channel `me`.
//! - Webhooks are signed as [Standard Webhooks](https://www.standardwebhooks.com)
//!   says, so receivers can use a library that exists. They never reach the
//!   network of the application: see `scafra_client::PublicWeb`.
//!
//! A waiting job has the mail, or the address and secret of the webhook, in the
//! table `scafra_queue` until it is sent.

mod inbox;
mod webhook;

use std::sync::Arc;

use scafra::{
    data::{DefaultDriver, Driver},
    extension::Extension,
    jobs::{QueueSpec, QueuedJob},
    prelude::*,
    queue::JobQueue,
};
use scafra_client::PublicWeb;
use scafra_mail::{Mail, Mailer};
use serde::{Deserialize, Serialize};

pub use inbox::StoredNotification;
pub use webhook::{sign, Webhook};

/// A message that users get.
pub trait Notification: Serialize + Send + Sync {
    /// Such as `order_shipped`. It is saved, so do not change it.
    const NAME: &'static str;

    /// How it is sent. The value itself, as JSON, is what the inbox, the
    /// webhook and live pages get.
    fn ways(&self, ways: Ways) -> Ways;
}

/// How a notification is sent.
#[derive(Debug, Default)]
pub struct Ways {
    address: Option<String>,
    mail: Option<Mail>,
    inbox: bool,
    webhook: bool,
    #[cfg(feature = "live")]
    live: bool,
}

impl Ways {
    /// Mails it, when the recipient has an address.
    pub fn mail(mut self, write: impl FnOnce(&str) -> Mail) -> Self {
        self.mail = self.address.as_deref().map(write);
        self
    }

    /// Keeps it until the user has read it.
    pub fn inbox(mut self) -> Self {
        self.inbox = true;
        self
    }

    /// Calls the webhook of the recipient, if there is one.
    pub fn webhook(mut self) -> Self {
        self.webhook = true;
        self
    }

    /// Tells the pages that the user has open.
    #[cfg(feature = "live")]
    pub fn live(mut self) -> Self {
        self.live = true;
        self
    }
}

/// Who gets a notification, and where.
#[derive(Clone)]
pub struct Recipient {
    user: CurrentUser,
    mail: Option<String>,
    webhook: Option<(String, Secret)>,
}

impl std::fmt::Debug for Recipient {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.debug_struct("Recipient").finish_non_exhaustive()
    }
}

impl Recipient {
    /// The name and the tenant of the user are those that they sign in with.
    /// `CurrentUser::new("ada")` is a user who is not here now.
    pub fn user(user: &CurrentUser) -> Self {
        Self {
            user: user.clone(),
            mail: None,
            webhook: None,
        }
    }

    /// The address for mail.
    pub fn mail(mut self, address: impl Into<String>) -> Self {
        self.mail = Some(address.into());
        self
    }

    /// `secret` signs the calls. It begins with `whsec_` and is base64 after
    /// that, or is any text of at least 24 bytes.
    pub fn webhook(mut self, url: impl Into<String>, secret: impl Into<String>) -> Self {
        self.webhook = Some((url.into(), Secret::new(secret.into())));
        self
    }
}

/// Why a notification was not sent.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum NotificationError {
    /// A webhook or an inbox needs a user with a name.
    #[error("an inbox needs a user with a name")]
    NoName,
    /// The secret for webhooks is missing or too short.
    #[error("the secret of a webhook needs at least 24 bytes")]
    Secret,
    /// The notification cannot be written as JSON.
    #[error("the notification cannot be JSON: {0}")]
    Content(#[from] serde_json::Error),
    /// The inbox could not be written.
    #[error(transparent)]
    Data(#[from] DataError),
    /// The live channel did not take it.
    #[cfg(feature = "live")]
    #[error(transparent)]
    Live(#[from] scafra_channels::ChannelError),
}

impl From<NotificationError> for AppError {
    fn from(error: NotificationError) -> Self {
        match error {
            NotificationError::Data(error) => error.into(),
            other => Self::internal(other),
        }
    }
}

#[derive(Serialize, Deserialize)]
struct SendMail(Mail);

impl QueuedJob for SendMail {
    const NAME: &'static str = "scafra_notification_mail";
}

/// Sends notifications, and reads the inbox of a user.
pub struct Notifications<D: Driver = DefaultDriver> {
    database: Db<D>,
    queue: JobQueue,
    clock: Clock,
    #[cfg(feature = "live")]
    channels: scafra_channels::Channels,
}

impl<D: Driver> Clone for Notifications<D> {
    fn clone(&self) -> Self {
        Self {
            database: self.database.clone(),
            queue: self.queue.clone(),
            clock: self.clock.clone(),
            #[cfg(feature = "live")]
            channels: self.channels.clone(),
        }
    }
}

impl<D: Driver> std::fmt::Debug for Notifications<D> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Notifications")
            .finish_non_exhaustive()
    }
}

impl<D: Driver> Notifications<D> {
    /// Sends it in each of its ways that the recipient has.
    pub async fn send<N: Notification>(
        &self,
        to: &Recipient,
        notification: &N,
    ) -> Result<(), NotificationError> {
        let ways = notification.ways(Ways {
            address: to.mail.clone(),
            ..Ways::default()
        });
        let data = serde_json::to_value(notification)?;
        let id = uuid::Uuid::new_v4().to_string();
        let hook = match &to.webhook {
            Some((url, secret)) if ways.webhook => {
                let time = self.clock.unix_millis() / 1000;
                Some(Webhook::new::<N>(url, secret, &id, time, &data)?)
            }
            _ => None,
        };
        // All of it or none of it, also when the caller has no transaction.
        let save = async {
            if ways.inbox {
                self.keep(&id, to, N::NAME, &data).await?;
            }
            if let Some(mail) = ways.mail {
                self.queue.add(&SendMail(mail)).await?;
            }
            if let Some(hook) = hook {
                self.queue.add(&hook).await?;
            }
            Ok::<_, NotificationError>(())
        };
        scafra::data::unit_of_work(save).await?;
        #[cfg(feature = "live")]
        if ways.live {
            self.channels.send_to(&to.user, N::NAME, &data).await?;
        }
        Ok(())
    }
}

impl<D: Driver> AsyncResource for Notifications<D> {
    type ShutdownError = std::convert::Infallible;

    async fn shutdown(
        &self,
        _reason: ShutdownReason,
        _policy: ShutdownPolicy,
    ) -> Result<(), Self::ShutdownError> {
        Ok(())
    }
}

/// Used by the application, and `keep` because it also sends what waits.
#[provides(keep)]
pub async fn notifications(
    database: Db,
    queue: JobQueue,
    clock: Clock,
    mailer: Mailer,
    web: PublicWeb,
    #[cfg(feature = "live")] channels: scafra_channels::Channels,
    extension: Extension,
) -> Result<Notifications, DataError> {
    extension
        .table(&database, "scafra_notifications", inbox::TABLE)
        .await?;
    queue.register(QueueSpec::default(), move |job: Arc<SendMail>| {
        let mailer = mailer.clone();
        Box::pin(async move { Ok(mailer.send(job.0.clone()).await?) })
    });
    let signer = clock.clone();
    queue.register(QueueSpec::default(), move |hook: Arc<Webhook>| {
        let (web, clock) = (web.clone(), signer.clone());
        Box::pin(async move { hook.call(&web, clock.unix_millis() / 1000).await })
    });
    Ok(Notifications {
        database,
        queue,
        clock,
        #[cfg(feature = "live")]
        channels,
    })
}

scafra::module!();
