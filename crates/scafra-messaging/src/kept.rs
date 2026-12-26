use std::{
    collections::VecDeque,
    sync::{Arc, Mutex, PoisonError},
};

use serde_json::{json, Value};

use crate::{message::DEAD_REASON, Envelope, Message};

/// Messages that were sent while the application is developed or tested.
///
/// ```ignore
/// let sent = app.shared::<KeptMessages>().sent::<OrderPlaced>();
/// assert_eq!(sent.len(), 1);
/// ```
#[derive(Clone, Default)]
pub struct KeptMessages(Arc<Mutex<VecDeque<Envelope>>>);

impl KeptMessages {
    const LENGTH: usize = 200;

    pub(crate) fn keep(&self, message: Envelope) {
        let mut all = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if all.len() == Self::LENGTH {
            all.pop_front();
        }
        all.push_back(message);
    }

    /// Everything that was sent, the oldest first.
    pub fn all(&self) -> Vec<Envelope> {
        let all = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        all.iter().cloned().collect()
    }

    /// The messages of one type, the oldest first. Dead letters are not among
    /// them.
    pub fn sent<M: Message>(&self) -> Vec<M> {
        self.all()
            .iter()
            .filter(|message| {
                message.topic.ends_with(M::TOPIC) && !message.headers.contains_key(DEAD_REASON)
            })
            .filter_map(|message| message.read().ok())
            .collect()
    }

    /// Messages that could not be handled.
    pub fn dead(&self) -> Vec<Envelope> {
        let mut all = self.all();
        all.retain(|message| message.headers.contains_key(DEAD_REASON));
        all
    }

    /// Forgets every message.
    pub fn clear(&self) {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
    }

    pub(crate) fn describe(&self) -> Value {
        self.all()
            .iter()
            .rev()
            .map(|message| {
                let body = serde_json::from_slice::<Value>(&message.body).unwrap_or_else(|_| {
                    Value::String(String::from_utf8_lossy(&message.body).into_owned())
                });
                json!({
                    "topic": message.topic,
                    "key": message.key,
                    "id": message.id,
                    "headers": message.headers,
                    "body": body,
                })
            })
            .collect()
    }
}
