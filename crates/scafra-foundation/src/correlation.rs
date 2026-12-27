//! Identifiers that connect a response with its log lines.

use std::{
    collections::hash_map::RandomState,
    hash::{BuildHasher, Hasher},
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, OnceLock,
    },
    time::{SystemTime, UNIX_EPOCH},
};

/// Identifies one request. The trace id is shared with other systems through
/// the W3C `traceparent` header.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Correlation {
    /// Follows the work through several services.
    pub trace_id: Arc<str>,
    /// Belongs to this request only.
    pub request_id: Arc<str>,
}

impl Correlation {
    /// Reads ids supplied by a caller or proxy and creates the missing ones.
    /// Invalid ids are ignored, so they cannot forge log lines.
    pub fn from_headers(traceparent: Option<&str>, request_id: Option<&str>) -> Self {
        let trace_id = traceparent
            .and_then(trace_id_from_parent)
            .map_or_else(random_id, Arc::from);
        let request_id = request_id
            .filter(|value| valid_request_id(value))
            .map_or_else(|| Arc::clone(&trace_id), Arc::from);
        Self {
            trace_id,
            request_id,
        }
    }
}

fn valid_request_id(value: &str) -> bool {
    (1..=128).contains(&value.len())
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
}

/// `00-<32 hex>-<16 hex>-<2 hex>`
fn trace_id_from_parent(value: &str) -> Option<&str> {
    let mut parts = value.split('-');
    let (version, trace, parent) = (parts.next()?, parts.next()?, parts.next()?);
    let hex = |text: &str, length: usize| {
        text.len() == length
            && text
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    };
    (hex(version, 2)
        && version != "ff"
        && hex(trace, 32)
        && trace.bytes().any(|byte| byte != b'0')
        && hex(parent, 16))
    .then_some(trace)
}

/// A unique id with 128 bits. It is not a secret and not a security token.
pub fn random_id() -> Arc<str> {
    static KEYS: OnceLock<(RandomState, RandomState)> = OnceLock::new();
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let keys = KEYS.get_or_init(|| (RandomState::new(), RandomState::new()));
    let counter = COUNTER.fetch_add(1, Ordering::Relaxed);
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| duration.as_nanos() as u64);
    let half = |state: &RandomState| {
        let mut hasher = state.build_hasher();
        hasher.write_u64(counter);
        hasher.write_u64(now);
        hasher.finish()
    };
    let number = u128::from(half(&keys.0)) << 64 | u128::from(half(&keys.1));
    let mut text = [0; 32];
    for (place, digit) in text.iter_mut().enumerate() {
        let value = (number >> (124 - 4 * place)) as usize & 15;
        *digit = b"0123456789abcdef"[value];
    }
    // Only digits are in it, so nothing is replaced.
    String::from_utf8_lossy(&text).into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn valid_ids_are_kept_and_invalid_ids_are_replaced() {
        let trace = "4bf92f3577b34da6a3ce929d0e0e4736";
        let correlation = Correlation::from_headers(
            Some(&format!("00-{trace}-00f067aa0ba902b7-01")),
            Some("order-42"),
        );
        assert_eq!(&*correlation.trace_id, trace);
        assert_eq!(&*correlation.request_id, "order-42");

        let forged = Correlation::from_headers(Some("00-zz-1-1"), Some("a\nERROR forged"));
        assert_eq!(forged.trace_id.len(), 32);
        assert_eq!(forged.request_id, forged.trace_id);
    }

    #[test]
    fn ids_are_unique() {
        let ids = (0..1000)
            .map(|_| random_id())
            .collect::<std::collections::HashSet<_>>();
        assert_eq!(ids.len(), 1000);
    }
}
