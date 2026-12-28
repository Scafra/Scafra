use scafra::{prelude::*, resilience::Rejected};
use serde::Deserialize;

/// Why a call has no result. The texts have no address and no content.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum ClientError {
    /// The service answered with an error.
    #[error("`{}` answered {}{}", .0.client, .0.status, code_of(.0))]
    Refused(Box<Refusal>),
    /// There was no answer within the time.
    #[error("`{0}` did not answer in time")]
    Timeout(&'static str),
    /// The other service could not be reached.
    #[error("`{client}` could not be reached")]
    Network {
        /// The name of the client.
        client: &'static str,
        /// What went wrong.
        #[source]
        source: Box<dyn std::error::Error + Send + Sync>,
    },
    /// The address, or the one that a redirect led to, is not allowed.
    #[error("`{0}` led to an address that is not allowed")]
    Address(&'static str),
    /// The circuit is open, or there are too many calls already. It is also
    /// the source, so that a function with `#[on_message]` can see it.
    #[error("{0}")]
    Rejected(#[from] Rejected),
    /// The answer cannot be read.
    #[error("the answer of `{client}` could not be read: {reason}")]
    Answer {
        /// The name of the client.
        client: &'static str,
        /// What is wrong with it.
        reason: String,
    },
    /// An argument cannot be sent.
    #[error("the call of `{client}` could not be written: {reason}")]
    Argument {
        /// The name of the client.
        client: &'static str,
        /// What is wrong with it.
        reason: String,
    },
    /// The configuration of the client is not valid.
    #[error("`clients.{client}`: {reason}")]
    Settings {
        /// The name of the client.
        client: &'static str,
        /// What is wrong with it.
        reason: String,
    },
    /// Nothing was said about this call in a test.
    #[error("the test has no answer for `{0}`; write `app.shared::<FakeHttp>().answer(...)`")]
    NoAnswer(String),
}

fn code_of(refusal: &Refusal) -> String {
    refusal
        .code
        .as_ref()
        .map_or_else(String::new, |code| format!(" ({code})"))
}

/// An answer that is not a success.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct Refusal {
    /// The name of the client.
    pub client: &'static str,
    /// The status of the answer.
    pub status: u16,
    /// The `code` of a Problem Details answer, such as `order_closed`.
    pub code: Option<String>,
    /// The `detail` of a Problem Details answer. It is written by the service,
    /// so think before you show it to somebody.
    pub detail: Option<String>,
    /// How long the service asks to be left alone, from `Retry-After` in seconds.
    pub retry_after: Option<std::time::Duration>,
    /// The body of the answer. It can hold secrets of the other service.
    pub body: axum::body::Bytes,
}

impl Refusal {
    pub(crate) fn new(
        client: &'static str,
        status: u16,
        retry_after: Option<std::time::Duration>,
        body: axum::body::Bytes,
    ) -> Self {
        #[derive(Default, Deserialize)]
        #[serde(default)]
        struct Known {
            code: Option<String>,
            detail: Option<String>,
        }
        let known = serde_json::from_slice::<Known>(&body).unwrap_or_default();
        Self {
            client,
            status,
            retry_after,
            code: known.code,
            detail: known.detail,
            body,
        }
    }
}

impl ClientError {
    /// The status of the answer, when there was one.
    pub fn status(&self) -> Option<u16> {
        match self {
            Self::Refused(refusal) => Some(refusal.status),
            _ => None,
        }
    }

    /// Whether the same call can work later.
    pub fn is_temporary(&self) -> bool {
        match self {
            Self::Refused(refusal) => matches!(refusal.status, 408 | 425 | 429 | 500 | 502..=504),
            Self::Timeout(_) | Self::Network { .. } | Self::Rejected(_) => true,
            _ => false,
        }
    }
}

impl From<ClientError> for AppError {
    /// The caller learns that another service failed, and the log says which.
    fn from(error: ClientError) -> Self {
        let status = match &error {
            ClientError::Timeout(_) => 504,
            ClientError::Rejected(_) => 503,
            ClientError::Refused(_)
            | ClientError::Network { .. }
            | ClientError::Address(_)
            | ClientError::Answer { .. } => 502,
            _ => return Self::internal(error),
        };
        tracing::error!(%error, "another service failed");
        Self::Problem(Problem::new(status, "service_unavailable"))
    }
}
