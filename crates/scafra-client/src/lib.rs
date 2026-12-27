#![forbid(unsafe_code)]
#![warn(missing_docs)]
//! Clients for other HTTP services, written as a trait.
//!
//! ```ignore
//! #[http_client("payments")]
//! pub trait Payments {
//!     #[get("/payments/{id}")]
//!     async fn find(&self, id: PaymentId) -> Result<Option<Json<Payment>>, ClientError>;
//!
//!     #[post("/payments")]
//!     async fn create(&self, payment: Json<NewPayment>) -> Result<Json<Payment>, ClientError>;
//! }
//! ```
//!
//! The attributes and the types are those of a controller. Take the client as
//! `Arc<dyn Payments>`, and say in the configuration where the service is:
//!
//! ```yaml
//! clients:
//!   payments:
//!     url: https://payments.example.com
//! ```
//!
//! | Setting | Meaning | Default |
//! |---|---|---|
//! | `url` | where the service is | the one in the attribute |
//! | `timeout_ms` | limit for one attempt; there is always one | 10000 |
//! | `connect_timeout_ms` | limit for a new connection | 2000 |
//! | `retries` | how often a call that can be repeated is tried again | 2 |
//! | `retry_delay_ms` | wait before the first of them; it doubles | 100 |
//! | `circuit_failures` | failures in a row that open the circuit; 0 turns it off | 5 |
//! | `circuit_open_ms` | how long nothing is called then | 30000 |
//! | `concurrency` | calls at the same time; 0 has no limit | 100 |
//! | `bearer` | a token for every call | |
//! | `username`, `password` | Basic authentication | |
//! | `oauth.token_url`, `.client_id`, `.client_secret`, `.scope` | a token from an OAuth 2 server | |
//! | `headers` | headers for every call | |
//! | `forward_token` | sends the token of the caller of this application on | `false` |
//! | `ca_file` | a certificate authority to trust, as PEM | |
//! | `identity_file` | certificate and key of this application, as PEM | |
//! | `certificate_reload_seconds` | how often these files are looked at | 60 |
//! | `public_only` | refuses addresses inside the network | `false` |
//! | `allowed_hosts` | where a redirect may lead, besides the same host | |
//! | `max_answer_bytes` | the largest answer | 10485760 |
//!
//! Only calls that can be repeated without harm are tried again: `get`,
//! `head`, `options`, `put` and `delete`. `#[retry]` on a method says that
//! another one can be too.
//!
//! In `#[scafra::test]` nothing leaves the process. [`FakeHttp`] answers, and
//! remembers what was sent.
//!
//! `Call::stream` gives an answer in parts, for one that is long or slow.
//!
//! For an address that somebody else wrote, such as a webhook, use [`PublicWeb`].
//! It never reaches a server inside the network.

mod addresses;
mod call;
/// The client that a trait with `#[client]` uses.
pub mod client;
mod connections;
mod error;
mod fake;
/// Calls to addresses that a user chose.
pub mod public;
/// The section `clients` of the configuration.
pub mod settings;
mod token;

use scafra::{extension::Extension, prelude::*};

pub use addresses::is_public;
pub use call::{Answer, AnswerParts, Argument, Call, FromAnswer, Returned};
pub use client::{Client, Clients};
pub use error::{ClientError, Refusal};
pub use fake::{FakeHttp, Reply, SentRequest};
pub use public::{OutboundSettings, PublicWeb};
pub use reqwest::{Method, StatusCode};
pub use scafra_macros::http_client;
pub use settings::{ClientSettings, ClientsSettings, OAuthSettings};

/// Used by `#[http_client]`.
#[doc(hidden)]
pub mod __private {
    pub use async_trait::async_trait;
}

/// Used unless the application provides its own.
#[provides(default)]
pub fn clients(
    settings: Settings<ClientsSettings>,
    extension: Extension,
) -> Result<Clients, ClientError> {
    Clients::for_application(&settings, &extension)
}

/// Used unless the application provides its own.
#[provides(default)]
pub fn public_web(
    settings: Settings<OutboundSettings>,
    extension: Extension,
) -> Result<PublicWeb, ClientError> {
    PublicWeb::for_application(&settings, &extension)
}

scafra::module!();
