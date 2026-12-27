use std::{
    collections::BTreeMap,
    sync::atomic::{AtomicU64, Ordering},
};

use serde::{de::DeserializeOwned, Deserialize, Serialize};

/// A type that other services can receive. `#[derive(Message)]` writes it.
pub trait Message: Serialize + DeserializeOwned + Send + Sync + 'static {
    /// Where it is sent, such as `orders.placed`.
    const TOPIC: &'static str;

    /// Messages with the same key are handled in the order they were sent.
    fn key(&self) -> Option<String> {
        None
    }
}

/// A message on its way: the text, and what is needed to deliver it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Envelope {
    /// The same each time this message is delivered.
    pub id: String,
    /// Where it is sent.
    pub topic: String,
    /// Messages with the same key keep their order.
    pub key: Option<String>,
    /// Names in small letters. Those that begin with `scafra-` belong to Scafra.
    pub headers: BTreeMap<String, String>,
    /// The content, normally JSON.
    pub body: Vec<u8>,
}

/// The id of a message, for brokers that have no place of their own for it.
pub(crate) const ID: &str = "scafra-id";
/// Why a message is in a topic that ends with `.dead`.
pub(crate) const DEAD_REASON: &str = "scafra-dead-reason";

impl Envelope {
    /// A message with JSON in it.
    pub fn new(topic: impl Into<String>, body: Vec<u8>) -> Self {
        Self {
            id: new_id(),
            topic: topic.into(),
            key: None,
            headers: BTreeMap::from([("content-type".to_owned(), "application/json".to_owned())]),
            body,
        }
    }

    /// Packs a message.
    pub fn of<M: Message>(message: &M) -> Result<Self, serde_json::Error> {
        Ok(Self {
            key: message.key(),
            ..Self::new(M::TOPIC, serde_json::to_vec(message)?)
        })
    }

    /// Unpacks the message.
    pub fn read<M: Message>(&self) -> Result<M, serde_json::Error> {
        serde_json::from_slice(&self.body)
    }

    /// The headers with the id among them, as a broker sends them.
    pub fn all_headers(&self) -> impl Iterator<Item = (&str, &str)> {
        std::iter::once((ID, self.id.as_str())).chain(
            self.headers
                .iter()
                .map(|(name, value)| (name.as_str(), value.as_str())),
        )
    }

    /// What a broker received, also when it is a CloudEvent. `place` identifies the message there, and is the
    /// id of a message that another program sent without one.
    pub fn arrived(
        topic: impl Into<String>,
        key: Option<String>,
        headers: impl IntoIterator<Item = (String, String)>,
        body: Vec<u8>,
        place: impl FnOnce() -> String,
    ) -> Self {
        let mut headers = headers
            .into_iter()
            .map(|(name, value)| (name.to_ascii_lowercase(), value))
            .collect::<BTreeMap<_, _>>();
        let own = headers.remove(ID);
        let mut message = Self {
            id: own.clone().unwrap_or_default(),
            topic: topic.into(),
            key,
            headers,
            body,
        };
        crate::cloud_events::unpack(&mut message);
        if own.is_none() {
            message.id = crate::cloud_events::id(&message).unwrap_or_else(place);
        }
        message
    }
}

/// Sorted by time, and different in every process.
fn new_id() -> String {
    use std::hash::{BuildHasher, RandomState};
    static NEXT: AtomicU64 = AtomicU64::new(0);
    static PROCESS: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    // Keys of the operating system, 64 bits of them.
    let process = PROCESS.get_or_init(|| RandomState::new().hash_one(std::process::id()));
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis();
    let number = NEXT.fetch_add(1, Ordering::Relaxed);
    format!("{now:012x}-{process:016x}-{number:x}")
}

/// About the message that is being handled. See [`received`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Received {
    /// The same when a message comes twice.
    pub id: String,
    /// Where it was sent.
    pub topic: String,
    /// Its key.
    pub key: Option<String>,
    /// What was sent beside the content.
    pub headers: BTreeMap<String, String>,
    /// 1 the first time.
    pub attempt: u32,
}

tokio::task_local! {
    pub(crate) static RECEIVED: Received;
}

/// The message that the running function handles. `None` outside a function
/// with `#[on_message]`.
pub fn received() -> Option<Received> {
    RECEIVED.try_with(Clone::clone).ok()
}

/// Return it from a function with `#[on_message]` when trying again cannot
/// help. The message goes to the dead letters at once.
#[derive(Debug, Clone, thiserror::Error)]
#[error("{0}")]
pub struct Unusable(pub String);

impl Unusable {
    /// A message that no attempt will make right.
    pub fn new(reason: impl Into<String>) -> Self {
        Self(reason.into())
    }
}
